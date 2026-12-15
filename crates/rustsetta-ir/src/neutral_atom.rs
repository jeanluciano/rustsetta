//! Neutral-atom hardware lint: Rydberg-blockade distance and idle-time (T2*) budget checks.
//!
//! # Motivation
//!
//! Neutral-atom QPUs (Infleqtion Sqale-like) trap atoms in 2D optical-tweezer arrays and
//! entangle them via the Rydberg blockade. Three hardware constraints differ from
//! superconducting compilers and are checked here:
//!
//! 1. **Rydberg blockade radius** — two-qubit entangling gates (`cz`, `ccz`, `rzz`, …)
//!    require the two atoms to sit within a physical blockade radius. A gate whose
//!    operands are farther apart than [`NeutralAtomConfig::blockade_radius_um`] cannot
//!    be executed directly; it needs an atom-shuttling / rearrangement pass first.
//!    Reported as **NA001**.
//! 2. **Coherence / idle-time budget** — qubits sitting idle while neighbours undergo
//!    long `Delay` blocks or mid-circuit measurement accumulate T2* dephasing. Idle time
//!    beyond [`NeutralAtomConfig::max_idle_ns`] is flagged (hint: insert XY4/CPMG
//!    dynamical decoupling). Reported as **NA002**.
//! 3. **Native multi-qubit gates** — neutral atoms execute `ccz`/`ccx` in a single
//!    Rydberg pulse, so manually decomposing them is an anti-pattern. (Detection of
//!    manual decompositions is a future pass; this module currently flags distance and
//!    idle time.)
//!
//! # Scope
//!
//! Only **top-level** instructions are scanned. Nested `IfElse` bodies are deferred
//! (v0.1 scope); `Barrier`/`IfElse`/`PulseDefcal` contribute no idle time. `delay`
//! durations in `dt` units are intentionally **not** linted (hardware-dependent, no
//! universal nanosecond value), and symbolic durations produce an "unbounded" NA002.
//!
//! Diagnostics are deduplicated by `(code, span)` so a loop-unrolled body yields one
//! actionable warning rather than N duplicates (mirrors `crate::lint`).

use crate::diag::Diagnostic;
use crate::ir::{CircuitIr, Instruction, QubitId, TimeUnit};
use rustsetta_syntax::{SourceMap, SourceSpan};
use std::collections::{HashMap, HashSet};

/// Configuration for neutral-atom hardware constraints.
///
/// Build one per target QPU and pass it to [`lint_neutral_atom`]. An empty
/// [`atom_positions_um`](Self::atom_positions_um) disables blockade (NA001) checking,
/// which is useful when only the idle-time budget matters.
#[derive(Debug, Clone)]
pub struct NeutralAtomConfig {
    /// Atom positions in micrometers, indexed by `QubitId` (i.e. `atom_positions_um[q]`
    /// is the `(x, y)` tweezer coordinate of qubit `q`). Empty vec disables blockade
    /// checking.
    pub atom_positions_um: Vec<(f64, f64)>,
    /// Maximum allowed distance between two atoms sharing an entangling gate
    /// (Rydberg blockade radius) in µm. Gates spanning farther than this raise NA001.
    pub blockade_radius_um: f64,
    /// Maximum allowed accumulated idle time per qubit in nanoseconds (T2* budget).
    /// Exceeding this raises NA002.
    pub max_idle_ns: f64,
}

/// Lints a [`CircuitIr`] against neutral-atom hardware constraints.
///
/// Returns warnings (never errors) for:
/// - **NA001**: a multi-qubit gate whose operands exceed the Rydberg blockade radius.
/// - **NA002**: idle time exceeding the T2* budget, or a symbolic (unbound) delay
///   duration whose idle time cannot be bounded.
///
/// Diagnostics are deduplicated by `(code, span)`. Only top-level instructions are
/// scanned; nested `IfElse` bodies are deferred (see the [module docs](self)).
///
/// # Arguments
///
/// * `source_map` — the [`SourceMap`] the IR was compiled with, used to resolve
///   instruction spans into `(line, col)` locations for the returned [`Diagnostic`]s.
///   Passing the compilation's own map (rather than rebuilding one from source text)
///   keeps locations correct when the program used `include` files.
/// * `ir` — lowered circuit IR (from `rustsetta_ir::compile_qasm3` or similar).
/// * `cfg` — hardware configuration (atom positions, blockade radius, idle budget).
pub fn lint_neutral_atom(
    source_map: &SourceMap,
    ir: &CircuitIr,
    cfg: &NeutralAtomConfig,
) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let mut seen_keys: HashSet<(&'static str, SourceSpan)> = HashSet::new();
    let mut idle_ns: HashMap<QubitId, f64> = HashMap::new();

    // Top-level instructions only; nested IfElse bodies are deferred (v0.1 scope).
    for instr in &ir.instructions {
        match instr {
            Instruction::Gate {
                name, qubits, span, ..
            } => {
                // Any gate resets idle time for its qubits.
                for &q in qubits {
                    idle_ns.insert(q, 0.0);
                }

                // Check Rydberg blockade for multi-qubit gates.
                if qubits.len() >= 2 && !cfg.atom_positions_um.is_empty() {
                    for i in 0..qubits.len() {
                        for j in (i + 1)..qubits.len() {
                            let (q1, q2) = (qubits[i], qubits[j]);
                            if let (Some(&(x1, y1)), Some(&(x2, y2))) = (
                                cfg.atom_positions_um.get(q1 as usize),
                                cfg.atom_positions_um.get(q2 as usize),
                            ) {
                                let dist = ((x1 - x2).powi(2) + (y1 - y2).powi(2)).sqrt();
                                if dist > cfg.blockade_radius_um {
                                    let key = ("NA001", *span);
                                    if seen_keys.insert(key) {
                                        diags.push(Diagnostic::warning(
                                            "NA001",
                                            format!(
                                                "Gate '{name}' between q[{q1}] and q[{q2}] spans {dist:.2} µm (exceeds {:.2} µm Rydberg blockade radius)",
                                                cfg.blockade_radius_um
                                            ),
                                            *span,
                                            &source_map,
                                            Some("Insert an optical-tweezer atom shuttling move or SWAP chain before entangling.".into()),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Instruction::Delay {
                duration, qubits, span, ..
            } => {
                for &q in qubits {
                    match duration.value.as_const() {
                        Some(ns_per_unit) => {
                            // Convert to nanoseconds.
                            if let Some(mult) = unit_multiplier_ns(duration.unit) {
                                let ns = ns_per_unit * mult;
                                let acc = idle_ns.entry(q).or_insert(0.0);
                                *acc += ns;
                                if *acc > cfg.max_idle_ns {
                                    let key = ("NA002", *span);
                                    if seen_keys.insert(key) {
                                        diags.push(Diagnostic::warning(
                                            "NA002",
                                            format!(
                                                "Qubit q[{q}] has accumulated {acc:.0} ns of idle time (exceeds {:.0} ns T2* budget)",
                                                cfg.max_idle_ns
                                            ),
                                            *span,
                                            &source_map,
                                            Some("Insert XY4/CPMG dynamical decoupling pulses during long wait windows.".into()),
                                        ));
                                    }
                                }
                            }
                            // Dt unit: intentionally not linted (hardware-dependent, cannot bound).
                        }
                        None => {
                            // Symbolic delay: unbounded, cannot check.
                            let key = ("NA002", *span);
                            if seen_keys.insert(key) {
                                diags.push(Diagnostic::warning(
                                    "NA002",
                                    format!(
                                        "Qubit q[{q}] has a symbolic delay duration; idle time is unbounded and cannot be checked against the {:.0} ns T2* budget",
                                        cfg.max_idle_ns
                                    ),
                                    *span,
                                    &source_map,
                                    Some("Bind the delay to a constant (e.g. delay[100*1ns]) or verify idle time manually.".into()),
                                ));
                            }
                        }
                    }
                }
            }
            Instruction::Measure { qubit, .. } | Instruction::Reset { qubit, .. } => {
                idle_ns.insert(*qubit, 0.0);
            }
            // Barrier, IfElse, PulseDefcal, CalBlock, DefcalGrammar: no idle contribution.
            // Barrier resets nothing (not an echo); IfElse bodies deferred.
            _ => {}
        }
    }

    diags
}

/// Converts a [`TimeUnit`] to nanoseconds per unit.
///
/// Returns `None` for `Dt` (hardware-dependent, no universal ns value).
fn unit_multiplier_ns(unit: TimeUnit) -> Option<f64> {
    match unit {
        TimeUnit::Dt => None,
        TimeUnit::Ps => Some(1e-6),
        TimeUnit::Ns => Some(1.0),
        TimeUnit::Us => Some(1e3),
        TimeUnit::Ms => Some(1e6),
        TimeUnit::S => Some(1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_qasm3;

    #[test]
    fn flags_blockade_violation() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            cz q[0], q[1];
        "#;
        let ir = compile_qasm3(src).unwrap();
        let cfg = NeutralAtomConfig {
            atom_positions_um: vec![(0.0, 0.0), (14.0, 0.0)],
            blockade_radius_um: 10.0,
            max_idle_ns: 50000.0,
        };
        let parsed = rustsetta_syntax::parse_qasm3_source(src);
        let diags = lint_neutral_atom(&parsed.source_map, &ir, &cfg);
        assert_eq!(diags.len(), 1, "expected 1 NA001, got {:?}", diags);
        assert_eq!(diags[0].code, "NA001");
    }

    #[test]
    fn passes_within_blockade() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            cz q[0], q[1];
        "#;
        let ir = compile_qasm3(src).unwrap();
        let cfg = NeutralAtomConfig {
            atom_positions_um: vec![(0.0, 0.0), (5.0, 0.0)],
            blockade_radius_um: 10.0,
            max_idle_ns: 50000.0,
        };
        let parsed = rustsetta_syntax::parse_qasm3_source(src);
        let diags = lint_neutral_atom(&parsed.source_map, &ir, &cfg);
        assert!(diags.is_empty(), "expected no warnings, got {:?}", diags);
    }

    #[test]
    fn flags_idle_budget() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            delay[60000ns] q[0];
        "#;
        let ir = compile_qasm3(src).unwrap();
        let cfg = NeutralAtomConfig {
            atom_positions_um: vec![(0.0, 0.0)],
            blockade_radius_um: 10.0,
            max_idle_ns: 50000.0,
        };
        let parsed = rustsetta_syntax::parse_qasm3_source(src);
        let diags = lint_neutral_atom(&parsed.source_map, &ir, &cfg);
        assert_eq!(diags.len(), 1, "expected 1 NA002, got {:?}", diags);
        assert_eq!(diags[0].code, "NA002");
    }

    #[test]
    fn warns_symbolic_delay() {
        let src = r#"
            OPENQASM 3.0;
            input float d;
            include "stdgates.inc";
            qubit[1] q;
            delay[d * 1ns] q[0];
        "#;
        let ir = compile_qasm3(src).unwrap();
        let cfg = NeutralAtomConfig {
            atom_positions_um: vec![(0.0, 0.0)],
            blockade_radius_um: 10.0,
            max_idle_ns: 50000.0,
        };
        let parsed = rustsetta_syntax::parse_qasm3_source(src);
        let diags = lint_neutral_atom(&parsed.source_map, &ir, &cfg);
        assert_eq!(diags.len(), 1, "expected 1 NA002, got {:?}", diags);
        assert_eq!(diags[0].code, "NA002");
        assert!(diags[0].message.contains("symbolic"));
    }

    #[test]
    fn dt_delay_not_linted() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            delay[50dt] q[0];
        "#;
        let ir = compile_qasm3(src).unwrap();
        let cfg = NeutralAtomConfig {
            atom_positions_um: vec![(0.0, 0.0)],
            blockade_radius_um: 10.0,
            max_idle_ns: 50000.0,
        };
        let parsed = rustsetta_syntax::parse_qasm3_source(src);
        let diags = lint_neutral_atom(&parsed.source_map, &ir, &cfg);
        assert!(diags.is_empty(), "dt delay should not be linted, got {:?}", diags);
    }
}