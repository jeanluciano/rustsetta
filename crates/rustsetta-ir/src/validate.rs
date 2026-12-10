use crate::diag::Diagnostic;
use crate::ir::{CircuitIr, Instruction, QubitId};
use rustsetta_syntax::SourceMap;
use std::collections::HashSet;

/// Validates static qubit linearity (no-cloning) and qubit/clbit wire bounds across all blocks.
pub fn validate_circuit(ir: &CircuitIr, source_map: &SourceMap) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    validate_block(&ir.instructions, ir.num_qubits, ir.num_clbits, source_map, &mut diags);
    diags
}

fn validate_block(
    instrs: &[Instruction],
    num_qubits: u32,
    num_clbits: u32,
    source_map: &SourceMap,
    diags: &mut Vec<Diagnostic>,
) {
    let mut seen: HashSet<QubitId> = HashSet::new();
    for instr in instrs {
        match instr {
            Instruction::Gate {
                name, qubits, span, ..
            } => {
                seen.clear();
                for &q in qubits {
                    if q >= num_qubits {
                        diags.push(Diagnostic::error(
                            "E003",
                            format!("qubit index {q} out of bounds (circuit has {num_qubits} qubits)"),
                            *span,
                            source_map,
                            None,
                        ));
                    } else if !seen.insert(q) {
                        diags.push(Diagnostic::error(
                            "E002",
                            format!(
                                "qubit aliasing violation in gate '{name}': physical/virtual qubit {q} used multiple times"
                            ),
                            *span,
                            source_map,
                            Some("OpenQASM 3.0 forbids passing the same qubit wire more than once to a single gate call.".into()),
                        ));
                    }
                }
            }
            Instruction::Measure {
                qubit, clbit, span
            } => {
                if *qubit >= num_qubits {
                    diags.push(Diagnostic::error(
                        "E003",
                        format!("measured qubit {qubit} out of bounds (circuit has {num_qubits} qubits)"),
                        *span,
                        source_map,
                        None,
                    ));
                }
                if let Some(c) = clbit {
                    if *c >= num_clbits {
                        diags.push(Diagnostic::error(
                            "E003",
                            format!("target classical bit {c} out of bounds (circuit has {num_clbits} classical bits)"),
                            *span,
                            source_map,
                            None,
                        ));
                    }
                }
            }
            Instruction::Reset { qubit, span } => {
                if *qubit >= num_qubits {
                    diags.push(Diagnostic::error(
                        "E003",
                        format!("reset qubit {qubit} out of bounds (circuit has {num_qubits} qubits)"),
                        *span,
                        source_map,
                        None,
                    ));
                }
            }
            Instruction::Barrier { qubits, span } | Instruction::Delay { qubits, span, .. } | Instruction::DefcalStub { qubits, span, .. } => {
                for &q in qubits {
                    if q >= num_qubits {
                        diags.push(Diagnostic::error(
                            "E003",
                            format!("qubit {q} out of bounds (circuit has {num_qubits} qubits)"),
                            *span,
                            source_map,
                            None,
                        ));
                    }
                }
            }
            Instruction::IfElse {
                condition,
                then_body,
                else_body,
                span,
            } => {
                for c in condition.referenced_clbits() {
                    if c >= num_clbits {
                        diags.push(Diagnostic::error(
                            "E003",
                            format!("condition classical bit {c} out of bounds (circuit has {num_clbits} classical bits)"),
                            *span,
                            source_map,
                            None,
                        ));
                    }
                }
                validate_block(then_body, num_qubits, num_clbits, source_map, diags);
                validate_block(else_body, num_qubits, num_clbits, source_map, diags);
            }
            Instruction::While {
                condition,
                body,
                span,
            } => {
                for c in condition.referenced_clbits() {
                    if c >= num_clbits {
                        diags.push(Diagnostic::error(
                            "E003",
                            format!("condition classical bit {c} out of bounds (circuit has {num_clbits} classical bits)"),
                            *span,
                            source_map,
                            None,
                        ));
                    }
                }
                validate_block(body, num_qubits, num_clbits, source_map, diags);
            }
            Instruction::Switch {
                selector,
                cases,
                default,
                span,
            } => {
                for c in selector.referenced_clbits() {
                    if c >= num_clbits {
                        diags.push(Diagnostic::error(
                            "E003",
                            format!("selector classical bit {c} out of bounds (circuit has {num_clbits} classical bits)"),
                            *span,
                            source_map,
                            None,
                        ));
                    }
                }
                for case in cases {
                    validate_block(&case.body, num_qubits, num_clbits, source_map, diags);
                }
                if let Some(d) = default {
                    validate_block(d, num_qubits, num_clbits, source_map, diags);
                }
            }
            Instruction::Box { body, .. } => {
                validate_block(body, num_qubits, num_clbits, source_map, diags);
            }
            // Nop/End/Output/DefcalGrammar/CalBlock/PulseDefcal carry no
            // qubit/clbit references to bounds-check.
            Instruction::Nop { .. }
            | Instruction::End { .. }
            | Instruction::Output { .. }
            | Instruction::DefcalGrammar { .. }
            | Instruction::CalBlock { .. }
            | Instruction::PulseDefcal { .. } => {}
        }
    }
}
