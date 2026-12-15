//! O(1) causal frontier moment scheduler.
//!
//! Instead of scanning backwards across `Vec<HashSet<QubitId>>`, the scheduler maintains
//! two watermark arrays (`qubit_frontier`, `clbit_frontier`) recording the earliest moment
//! index at which each wire is still free. Placing an operation is a max over its wires'
//! frontiers; updating is a single pass over the operation's wires.

use rustsetta_ir::{ClbitId, Instruction, QubitId};

/// A scheduled operation.
#[derive(Debug, Clone)]
pub struct ScheduledOp {
    /// The IR instruction.
    pub instruction: Instruction,
}

/// O(1) causal frontier scheduler that packs IR instructions into Cirq `Moment` slices.
#[derive(Debug, Clone)]
pub struct CausalScheduler {
    /// Earliest free moment per qubit.
    qubit_frontier: Vec<usize>,
    /// Earliest free moment per classical bit.
    clbit_frontier: Vec<usize>,
    /// Number of moments emitted so far.
    num_moments: usize,
}

impl CausalScheduler {
    /// Creates a scheduler sized for the circuit's wire counts.
    pub fn new(num_qubits: u32, num_clbits: u32) -> Self {
        Self {
            qubit_frontier: vec![0; num_qubits as usize],
            clbit_frontier: vec![0; num_clbits as usize],
            num_moments: 0,
        }
    }

    /// Number of moments scheduled so far.
    pub fn num_moments(&self) -> usize {
        self.num_moments
    }

    /// Computes the causal moment index for an operation touching `qubits` and `clbits`.
    pub fn compute_moment(&self, qubits: &[QubitId], clbits: &[ClbitId]) -> usize {
        let mut m = 0usize;
        for &q in qubits {
            m = m.max(self.qubit_frontier.get(q as usize).copied().unwrap_or(0));
        }
        for &c in clbits {
            m = m.max(self.clbit_frontier.get(c as usize).copied().unwrap_or(0));
        }
        m
    }

    /// Places an operation at its causal moment and advances the wire frontiers.
    ///
    /// Returns the moment index the operation was placed in.
    pub fn place(&mut self, qubits: &[QubitId], clbits: &[ClbitId]) -> usize {
        let m = self.compute_moment(qubits, clbits);
        for &q in qubits {
            if let Some(slot) = self.qubit_frontier.get_mut(q as usize) {
                *slot = (*slot).max(m + 1);
            }
        }
        for &c in clbits {
            if let Some(slot) = self.clbit_frontier.get_mut(c as usize) {
                *slot = (*slot).max(m + 1);
            }
        }
        self.num_moments = self.num_moments.max(m + 1);
        m
    }

    /// Schedules a barrier on `qubits`: aligns all listed wires to the maximum frontier
    /// without consuming a new moment index.
    pub fn align_barrier(&mut self, qubits: &[QubitId]) -> usize {
        if qubits.is_empty() {
            return self.num_moments.saturating_sub(1);
        }
        let max_frontier = qubits
            .iter()
            .map(|&q| self.qubit_frontier.get(q as usize).copied().unwrap_or(0))
            .max()
            .unwrap_or(0);
        for &q in qubits {
            if let Some(slot) = self.qubit_frontier.get_mut(q as usize) {
                *slot = max_frontier;
            }
        }
        // The barrier occupies the aligned moment; ensure num_moments reflects it.
        self.num_moments = self.num_moments.max(max_frontier + 1);
        max_frontier
    }

    fn advance_qubit(&mut self, q: QubitId, m: usize) {
        if let Some(slot) = self.qubit_frontier.get_mut(q as usize) {
            *slot = (*slot).max(m + 1);
        }
    }
}

/// Schedules a block of instructions, returning moments relative to the block's base (0).
pub fn schedule_block(
    scheduler: &mut CausalScheduler,
    instrs: &[Instruction],
) -> Vec<Vec<ScheduledOp>> {
    let mut moments: Vec<Vec<ScheduledOp>> = Vec::new();

    for instruction in instrs {
        match instruction {
            Instruction::Gate {
                qubits, modifiers, ..
            } => {
                let n_ctrl = modifiers.controls.len();
                let (controls, targets) = qubits.split_at(n_ctrl);
                let m = scheduler.place(targets, &[]);
                push_op(&mut moments, m, instruction.clone());
                for &c in controls {
                    scheduler.advance_qubit(c, m);
                }
            }
            Instruction::Measure {
                qubit, clbit, ..
            } => {
                let clbits: &[ClbitId] = match clbit {
                    Some(c) => std::slice::from_ref(c),
                    None => &[],
                };
                let m = scheduler.place(&[*qubit], clbits);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::Reset { qubit, .. } => {
                let m = scheduler.place(&[*qubit], &[]);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::Barrier { qubits, .. } => {
                let m = scheduler.align_barrier(qubits);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::Delay { qubits, .. } => {
                let m = scheduler.place(qubits, &[]);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::IfElse {
                condition,
                then_body,
                else_body,
                ..
            } => {
                let mut qubits = Vec::new();
                let mut clbits = condition.referenced_clbits();
                collect_block_wires(then_body, &mut qubits, &mut clbits);
                collect_block_wires(else_body, &mut qubits, &mut clbits);
                // Wait for both condition measurements and any prior operations on branch
                // wires, then advance every touched wire past moment `m` so later ops
                // (like measuring a branch-modified qubit) never overtake the IfElse.
                let m = scheduler.place(&qubits, &clbits);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::While {
                condition, body, ..
            } => {
                let mut qubits = Vec::new();
                let mut clbits = condition.referenced_clbits();
                collect_block_wires(body, &mut qubits, &mut clbits);
                let m = scheduler.place(&qubits, &clbits);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::Switch {
                selector,
                cases,
                default,
                ..
            } => {
                let mut qubits = Vec::new();
                let mut clbits = selector.referenced_clbits();
                for case in cases {
                    collect_block_wires(&case.body, &mut qubits, &mut clbits);
                }
                if let Some(d) = default {
                    collect_block_wires(d, &mut qubits, &mut clbits);
                }
                let m = scheduler.place(&qubits, &clbits);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::PulseDefcal { qubits, .. } => {
                let m = scheduler.place(qubits, &[]);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::DefcalGrammar { .. } | Instruction::CalBlock { .. } => {
                let m = scheduler.num_moments().saturating_sub(1);
                push_op(&mut moments, m, instruction.clone());
            }
            Instruction::Box { body, .. } => {
                // Recurse for wire-frontier causality; the box container itself
                // pushes no op (its inner ops are scheduled individually).
                schedule_block(scheduler, body);
            }
            Instruction::Nop { .. }
            | Instruction::End { .. }
            | Instruction::Output { .. } => {}
        }
    }

    moments
}

fn collect_block_wires(
    instrs: &[Instruction],
    qubits: &mut Vec<QubitId>,
    clbits: &mut Vec<ClbitId>,
) {
    for instr in instrs {
        match instr {
            Instruction::Gate { qubits: qs, .. }
            | Instruction::Barrier { qubits: qs, .. }
            | Instruction::Delay { qubits: qs, .. }
            | Instruction::PulseDefcal { qubits: qs, .. } => {
                qubits.extend_from_slice(qs);
            }
            Instruction::Measure { qubit, clbit, .. } => {
                qubits.push(*qubit);
                if let Some(c) = clbit {
                    clbits.push(*c);
                }
            }
            Instruction::Reset { qubit, .. } => {
                qubits.push(*qubit);
            }
            Instruction::IfElse {
                condition,
                then_body,
                else_body,
                ..
            } => {
                clbits.extend(condition.referenced_clbits());
                collect_block_wires(then_body, qubits, clbits);
                collect_block_wires(else_body, qubits, clbits);
            }
            Instruction::While {
                condition, body, ..
            } => {
                clbits.extend(condition.referenced_clbits());
                collect_block_wires(body, qubits, clbits);
            }
            Instruction::Switch {
                selector,
                cases,
                default,
                ..
            } => {
                clbits.extend(selector.referenced_clbits());
                for case in cases {
                    collect_block_wires(&case.body, qubits, clbits);
                }
                if let Some(d) = default {
                    collect_block_wires(d, qubits, clbits);
                }
            }
            Instruction::Box { body, .. } => {
                collect_block_wires(body, qubits, clbits);
            }
            Instruction::Nop { .. }
            | Instruction::End { .. }
            | Instruction::Output { .. }
            | Instruction::DefcalGrammar { .. }
            | Instruction::CalBlock { .. } => {}
        }
    }
}

fn push_op(moments: &mut Vec<Vec<ScheduledOp>>, m: usize, instruction: Instruction) {
    if moments.len() <= m {
        moments.resize_with(m + 1, Vec::new);
    }
    moments[m].push(ScheduledOp { instruction });
}

