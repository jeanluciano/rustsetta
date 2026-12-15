//! Stim ASCII circuit emitter for Clifford-only [`CircuitIr`]s.
//!
//! # Overview
//!
//! [Stim](https://github.com/quantumlib/stim) is a fast stabilizer-circuit simulator
//! whose circuit format is a simple line-oriented ASCII DSL:
//!
//! ```text
//! H 0          # Hadamard on qubit 0
//! CX 0 1       # CNOT: control 0, target 1
//! MR 0         # measure qubit 0 into a detector, then reset it
//! TICK         # barrier / time step (separates QEC syndrome rounds)
//! DETECTOR rec[-1] rec[-2]   # XOR of the last two measurement results
//! ```
//!
//! This crate lowers a [`CircuitIr`] (produced by `rustsetta-ir`) directly into that
//! format, so an OpenQASM 3.0 syndrome-extraction circuit can be fed straight into
//! `stim.Circuit(text)` for threshold sampling — no Qiskit/Cirq dependency required.
//!
//! # Clifford-only guarantee
//!
//! Stim's native gate set is the Clifford group (plus measurement/reset). This emitter
//! therefore **rejects** anything outside that group:
//! * non-Clifford rotations (e.g. `rz(0.3)`, `t`),
//! * symbolic / unbound parameters,
//! * residual `ctrl @` modifiers on gates that are not already 2-qubit,
//! * 3-qubit Toffoli-family gates (`ccx`/`cswap`/`ccz`) — Stim lacks these primitives
//!   and this crate does not decompose them (see [`StimEmitOptions`]),
//! * classical branching (`IfElse`) — Stim uses Pauli feedback / `MR` instead.
//!
//! Clifford rotations *are* accepted when their angle is an exact multiple of π/2:
//! `rz(π/2)` → `S`, `rx(π)` → `X`, `inv @ rz(π/2)` → `S_DAG`, and so on. The angle is
//! normalized and snapped to the nearest Clifford multiple before emission.
//!
//! # Modifier handling
//!
//! `inv @` and `pow(k) @` are folded into the emitted instruction:
//! * for rotation gates, both collapse into a single signed angle before classification;
//! * for discrete gates, `adjoint` selects the `_DAG` mnemonic and a fractional power
//!   is re-expressed as the corresponding rotation gate.
//!
//! # Example
//!
//! ```
//! use rustsetta_emit_stim::to_stim_circuit;
//! use rustsetta_ir::compile_qasm3;
//!
//! let ir = compile_qasm3(
//!     r#"
//!     OPENQASM 3.0;
//!     include "stdgates.inc";
//!     qubit[2] q;
//!     h q[0];
//!     cx q[0], q[1];
//!     "#,
//! ).unwrap();
//! let text = to_stim_circuit(&ir).unwrap();
//! assert!(text.contains("H 0"));
//! assert!(text.contains("CX 0 1"));
//! ```

use rustsetta_ir::{CircuitIr, GateModifiers, Instruction, ParamExpr};
use std::f64::consts::PI;
use std::fmt::Write;

/// Errors produced when a [`CircuitIr`] cannot be represented in Stim.
///
/// Each variant names the specific reason emission was refused, so callers (and the
/// Python `rustsetta.to_stim` wrapper) can surface an actionable message.
#[derive(Debug, thiserror::Error)]
pub enum StimEmitError {
    /// The gate is outside the Clifford group (e.g. `t`, `rz(0.3)`, `ccx`), or a
    /// residual `ctrl @` modifier could not be folded into a 2-qubit primitive.
    #[error("non-Clifford gate '{0}' cannot be represented in Stim")]
    NonCliffordGate(String),
    /// A gate angle or `pow(k)` modifier is symbolic / unbound. Stim circuits must be
    /// fully concrete; bind the parameter before emitting.
    #[error("symbolic parameter in gate '{0}' must be bound before Stim emission")]
    SymbolicParam(String),
    /// The circuit contains classical branching (`IfElse`). Stim expresses feedback via
    /// Pauli operators and `MR`, not arbitrary control flow.
    #[error("Stim does not support arbitrary classical branching (IfElse); use Pauli feedback or MR")]
    UnsupportedControlFlow,
    /// An underlying `std::fmt::Write` failure (should not occur for `String` output).
    #[error("formatting error: {0}")]
    Fmt(#[from] std::fmt::Error),
    /// A construct that parses and lowers but has no Stim representation.
    #[error("construct '{0}' is not supported by the Stim emitter")]
    UnsupportedConstruct(String),
}

/// Options controlling Stim emission behaviour.
#[derive(Debug, Clone, Copy)]
pub struct StimEmitOptions {
    /// Reserved for a future Toffoli decomposer.
    ///
    /// Currently both branches reject `ccx`/`cswap`/`ccz`: Stim lacks these
    /// primitives and this emitter does not decompose them. When a decomposer
    /// is added, this flag gates whether it runs.
    pub allow_non_clifford_toffoli: bool,
}

impl Default for StimEmitOptions {
    fn default() -> Self {
        Self {
            allow_non_clifford_toffoli: false,
        }
    }
}

/// Lowers a Clifford-only [`CircuitIr`] to a Stim ASCII circuit string.
///
/// Uses [`StimEmitOptions::default`] (rejects Toffoli-family gates).
///
/// # Errors
///
/// Returns [`StimEmitError::NonCliffordGate`] for any gate outside the Clifford group,
/// [`StimEmitError::SymbolicParam`] for unbound parameters, and
/// [`StimEmitError::UnsupportedControlFlow`] for classical branching.
pub fn to_stim_circuit(ir: &CircuitIr) -> Result<String, StimEmitError> {
    to_stim_circuit_with(ir, &StimEmitOptions::default())
}

/// Lowers a Clifford-only [`CircuitIr`] to a Stim ASCII circuit string with custom options.
///
/// Emits one instruction per line in Stim's format. `measure` immediately followed by
/// `reset` on the same qubit is fused into Stim's `MR` (measure-and-reset), the
/// idiomatic syndrome-readout primitive. `barrier` and `delay` both become `TICK`.
///
/// # Errors
///
/// See [`to_stim_circuit`].
pub fn to_stim_circuit_with(
    ir: &CircuitIr,
    opts: &StimEmitOptions,
) -> Result<String, StimEmitError> {
    let instrs = &ir.instructions;
    let mut out = String::new();
    let mut i = 0;

    while i < instrs.len() {
        match &instrs[i] {
            Instruction::Measure { qubit, .. } => {
                // Peephole: measure immediately followed by reset on the same qubit
                // fuses to Stim's MR instruction.
                if let Some(Instruction::Reset { qubit: qr, .. }) = instrs.get(i + 1) {
                    if qubit == qr {
                        writeln!(out, "MR {qubit}")?;
                        i += 2;
                        continue;
                    }
                }
                writeln!(out, "M {qubit}")?;
                i += 1;
            }
            Instruction::Reset { qubit, .. } => {
                writeln!(out, "R {qubit}")?;
                i += 1;
            }
            Instruction::Barrier { .. } => {
                writeln!(out, "TICK")?;
                i += 1;
            }
            Instruction::Delay { .. } => {
                // A delay is a wait; TICK is Stim's barrier/wait marker.
                writeln!(out, "TICK")?;
                i += 1;
            }
            Instruction::Gate {
                name,
                params,
                qubits,
                modifiers,
                ..
            } => {
                emit_clifford_gate(name, params, qubits, modifiers, opts, &mut out)?;
                i += 1;
            }
            Instruction::IfElse { .. } => return Err(StimEmitError::UnsupportedControlFlow),
            Instruction::While { .. } => {
                return Err(StimEmitError::UnsupportedConstruct("while".to_string()))
            }
            Instruction::Switch { .. } => {
                return Err(StimEmitError::UnsupportedConstruct("switch".to_string()))
            }
            Instruction::Nop { .. } => {
                return Err(StimEmitError::UnsupportedConstruct("nop".to_string()))
            }
            Instruction::Box { .. } => {
                return Err(StimEmitError::UnsupportedConstruct("box".to_string()))
            }
            Instruction::End { .. } => {
                return Err(StimEmitError::UnsupportedConstruct("end".to_string()))
            }
            Instruction::Output { .. } => {
                return Err(StimEmitError::UnsupportedConstruct("output".to_string()))
            }
            Instruction::DefcalGrammar { .. } => {
                return Err(StimEmitError::UnsupportedConstruct(
                    "defcalgrammar (OpenPulse/calibration constructs require a pulse-capable backend)".to_string(),
                ))
            }
            Instruction::CalBlock { .. } => {
                return Err(StimEmitError::UnsupportedConstruct(
                    "calblock (OpenPulse/calibration constructs require a pulse-capable backend)".to_string(),
                ))
            }
            Instruction::PulseDefcal { .. } => {
                return Err(StimEmitError::UnsupportedConstruct(
                    "pulse_defcal (OpenPulse/calibration constructs require a pulse-capable backend)".to_string(),
                ))
            }
        }
    }

    Ok(out)
}

/// Emits a single [`Instruction::Gate`] as a Stim instruction, applying modifiers.
///
/// # Modifier folding
///
/// * **controls** — a residual `ctrl @` / `negctrl @` on a gate that is not already a
///   2-qubit primitive is rejected (Stim has no general controlled-Clifford instruction).
/// * **angle** — taken from `params[0]`; must be a concrete constant, else
///   [`StimEmitError::SymbolicParam`].
/// * **power** — `pow(0)` is the identity (emits nothing); a symbolic power is rejected.
/// * **rotation gates** (`rx`/`ry`/`rz`/`p`/`u1`) — power and adjoint fold into one
///   signed angle, which is then snapped to the nearest Clifford mnemonic.
/// * **discrete gates** (`x`/`y`/`z`/`h`/`s`/`sdg`/`sx`/`sxdg`/`cx`/`cy`/`cz`/`swap`/`iswap`)
///   — `adjoint` selects the `_DAG` mnemonic; a fractional power re-expresses the gate
///   as the corresponding rotation (e.g. `pow(0.5) @ z` → `S`).
///
/// # Errors
///
/// [`StimEmitError::NonCliffordGate`] for unsupported gates / controls, and
/// [`StimEmitError::SymbolicParam`] for unbound angles or powers.
fn emit_clifford_gate(
    name: &str,
    params: &[ParamExpr],
    qubits: &[u32],
    modifiers: &GateModifiers,
    opts: &StimEmitOptions,
    out: &mut String,
) -> Result<(), StimEmitError> {
    // Controlled Cliffords (e.g. `ctrl @ x`) are already atomic `cx` in the IR.
    // A residual `ctrl @` on a non-2q gate is not representable in Stim.
    if !modifiers.controls.is_empty() {
        return Err(StimEmitError::NonCliffordGate(format!("ctrl @ {name}")));
    }

    // Resolve the gate angle from the first parameter, if any.
    let angle = match params.first() {
        None => None,
        Some(ParamExpr::Const(v)) => Some(*v),
        Some(_) => return Err(StimEmitError::SymbolicParam(name.to_string())),
    };

    // Resolve the power modifier.
    let power_factor = modifiers.power.as_const();
    if !modifiers.power.is_one() && power_factor.is_none() {
        return Err(StimEmitError::SymbolicParam(name.to_string()));
    }
    if power_factor == Some(0.0) {
        // pow(0) is the identity; emit nothing.
        return Ok(());
    }

    let is_rotation = matches!(name, "rx" | "ry" | "rz" | "p" | "u1");

    if is_rotation {
        // Fold power and adjoint into a single signed angle.
        let signed = power_factor.unwrap_or(1.0)
            * (if modifiers.adjoint {
                -angle.unwrap_or(0.0)
            } else {
                angle.unwrap_or(0.0)
            });
        let op = match name {
            "rx" => classify_clifford_rot("SQRT_X", "X", signed, name)?,
            "ry" => classify_clifford_rot("SQRT_Y", "Y", signed, name)?,
            // rz, p, u1 are all Z-rotations up to convention.
            _ => classify_clifford_rot("S", "Z", signed, name)?,
        };
        writeln!(out, "{} {}", op, qubits.iter().map(u32::to_string).collect::<Vec<_>>().join(" "))?;
        return Ok(());
    }

    // Discrete gates with fractional powers become rotation gates.
    // pow(p) @ z = rz(2πp), pow(p) @ x = rx(2πp), pow(p) @ y = ry(2πp).
    let frac_power = power_factor.unwrap_or(1.0);
    // Tolerance matches `ParamExpr::is_one` (1e-12) so `pow(1.0) @ z` folds to the
    // discrete `Z` rather than a rotation; `f64::EPSILON` was too tight for computed values.
    if (frac_power - 1.0).abs() > 1e-12 {
        let (sqrt_gate, pauli_gate) = match name {
            "z" => ("S", "Z"),
            "x" => ("SQRT_X", "X"),
            "y" => ("SQRT_Y", "Y"),
            _ => return Err(StimEmitError::NonCliffordGate(name.to_string())),
        };
        let signed = PI * frac_power * (if modifiers.adjoint { -1.0 } else { 1.0 });
        let op = classify_clifford_rot(sqrt_gate, pauli_gate, signed, name)?;
        writeln!(out, "{} {}", op, qubits.iter().map(u32::to_string).collect::<Vec<_>>().join(" "))?;
        return Ok(());
    }
        let adj = modifiers.adjoint;
        let op = match name {
            "id" => "I",
            "x" => "X",
            "y" => "Y",
            "z" => "Z",
            "h" => "H",
            "s" => {
                if adj {
                    "S_DAG"
                } else {
                    "S"
                }
            }
            "sdg" => {
                if adj {
                    "S"
                } else {
                    "S_DAG"
                }
            }
            "sx" => {
                if adj {
                    "SQRT_X_DAG"
                } else {
                    "SQRT_X"
                }
            }
            "sxdg" => {
                if adj {
                    "SQRT_X"
                } else {
                    "SQRT_X_DAG"
                }
            }
            "cx" | "cnot" => "CX",
            "cy" => "CY",
            "cz" => "CZ",
            "swap" => "SWAP",
            "iswap" => {
                if adj {
                    "ISWAP_DAG"
                } else {
                    "ISWAP"
                }
            }
            // Stim lacks these primitives and we do not decompose them.
            // `allow_non_clifford_toffoli` is reserved for a future decomposer.
            "ccx" | "cswap" | "ccz" => {
                let _ = opts; // reserved; both branches reject for now
                return Err(StimEmitError::NonCliffordGate(name.to_string()));
            }
            _ => return Err(StimEmitError::NonCliffordGate(name.to_string())),
        };
        writeln!(out, "{} {}", op, qubits.iter().map(u32::to_string).collect::<Vec<_>>().join(" "))?;

    Ok(())
}

/// Classifies a signed rotation angle into a Clifford gate mnemonic.
///
/// A rotation `R_P(θ) = exp(-iθP/2)` is Clifford exactly when `θ` is a multiple of
/// `π/2`. This helper normalizes `signed` into `[-π, π)` and snaps it to the nearest
/// Clifford angle (within [`EPS`]), returning the corresponding Stim instruction:
///
/// | normalized angle | returned mnemonic        |
/// |------------------|--------------------------|
/// | `0`              | `I` (identity)           |
/// | `+π/2`           | `sqrt_gate` (e.g. `S`)   |
/// | `-π/2`           | dag of `sqrt_gate`       |
/// | `±π`             | `pauli_gate` (e.g. `Z`)  |
/// | otherwise        | [`StimEmitError::NonCliffordGate`] |
///
/// # Arguments
///
/// * `sqrt_gate` — mnemonic for the `±π/2` (square-root) rotation, e.g. `"S"` for Z.
/// * `pauli_gate` — mnemonic for the `±π` rotation, e.g. `"Z"` for Z.
/// * `signed` — the rotation angle in radians, with power/adjoint already folded in.
/// * `raw_name` — original gate name, used only to build the error message.
fn classify_clifford_rot(
    sqrt_gate: &'static str,
    pauli_gate: &'static str,
    signed: f64,
    raw_name: &str,
) -> Result<&'static str, StimEmitError> {
    const EPS: f64 = 1e-7;
    // Normalize to [-π, π).
    let norm = (signed + PI).rem_euclid(2.0 * PI) - PI;

    if norm.abs() < EPS {
        return Ok("I");
    }
    if (norm - PI / 2.0).abs() < EPS {
        return Ok(sqrt_gate);
    }
    if (norm + PI / 2.0).abs() < EPS {
        // Dag variant.
        return Ok(match sqrt_gate {
            "SQRT_X" => "SQRT_X_DAG",
            "SQRT_Y" => "SQRT_Y_DAG",
            "S" => "S_DAG",
            _ => unreachable!("classify_clifford_rot called with unknown sqrt_gate"),
        });
    }
    if (norm.abs() - PI).abs() < EPS {
        return Ok(pauli_gate);
    }

    Err(StimEmitError::NonCliffordGate(format!(
        "{raw_name}({signed})"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustsetta_ir::compile_qasm3;

    fn compile(src: &str) -> CircuitIr {
        compile_qasm3(src).expect("test circuit should lower cleanly")
    }

    #[test]
    fn emits_bell_circuit() {
        let ir = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            h q[0];
            cx q[0], q[1];
            "#,
        );
        let text = to_stim_circuit(&ir).expect("Bell circuit should emit");
        assert!(text.contains("H 0"), "got: {text}");
        assert!(text.contains("CX 0 1"), "got: {text}");
    }

    #[test]
    fn fuses_measure_reset() {
        let ir = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            bit[1] s;
            s[0] = measure q[0];
            reset q[0];
            "#,
        );
        let text = to_stim_circuit(&ir).expect("measure+reset should emit");
        assert!(text.contains("MR 0"), "got: {text}");
    }

    #[test]
    fn rejects_toffoli_by_default() {
        let ir = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[3] q;
            ccx q[0], q[1], q[2];
            "#,
        );
        let err = to_stim_circuit(&ir).unwrap_err();
        assert!(
            matches!(err, StimEmitError::NonCliffordGate(_)),
            "expected NonCliffordGate, got: {err:?}"
        );
        // Even with the flag set, we still reject (no decomposer yet).
        let opts = StimEmitOptions {
            allow_non_clifford_toffoli: true,
        };
        let err2 = to_stim_circuit_with(&ir, &opts).unwrap_err();
        assert!(
            matches!(err2, StimEmitError::NonCliffordGate(_)),
            "expected NonCliffordGate even with flag, got: {err2:?}"
        );
    }

    #[test]
    fn rejects_non_clifford_rotation() {
        let ir = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            rz(0.3) q[0];
            "#,
        );
        let err = to_stim_circuit(&ir).unwrap_err();
        assert!(
            matches!(err, StimEmitError::NonCliffordGate(_)),
            "expected NonCliffordGate, got: {err:?}"
        );
    }

    #[test]
    fn accepts_clifford_rotation() {
        let ir = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            rz(pi / 2) q[0];
            "#,
        );
        let text = to_stim_circuit(&ir).expect("rz(pi/2) should emit");
        assert!(text.contains("S 0"), "got: {text}");

        let ir2 = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            inv @ rz(pi / 2) q[0];
            "#,
        );
        let text2 = to_stim_circuit(&ir2).expect("inv @ rz(pi/2) should emit");
        assert!(text2.contains("S_DAG 0"), "got: {text2}");
    }

    #[test]
    fn power_modifier_folds() {
        let ir = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            pow(0.5) @ z q[0];
            "#,
        );
        let text = to_stim_circuit(&ir).expect("pow(0.5) @ z should emit");
        assert!(text.contains("S 0"), "got: {text}");

        let ir2 = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            pow(2) @ rx(pi / 2) q[0];
            "#,
        );
        let text2 = to_stim_circuit(&ir2).expect("pow(2) @ rx(pi/2) should emit");
        assert!(text2.contains("X 0"), "got: {text2}");

        // pow(1.0) is "one" within the 1e-12 tolerance -> discrete Z, not a rotation.
        let ir3 = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            pow(1.0) @ z q[0];
            "#,
        );
        let text3 = to_stim_circuit(&ir3).expect("pow(1.0) @ z should emit");
        assert!(text3.contains("Z 0"), "got: {text3}");
        assert!(!text3.contains("RZ"), "pow(1.0) should fold to discrete Z, got: {text3}");
    }

    #[test]
    fn barrier_is_tick() {
        let ir = compile(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            h q[0];
            barrier q;
            "#,
        );
        let text = to_stim_circuit(&ir).expect("barrier should emit");
        assert!(text.contains("TICK"), "got: {text}");
    }

    #[test]
    fn rejects_openpulse_calibration_constructs() {
        for (src, needle) in [
            ("OPENQASM 3.0;\ndefcalgrammar \"openpulse\";\n", "defcalgrammar"),
            ("OPENQASM 3.0;\ncal { frame f = newframe($0); }\n", "calblock"),
            ("OPENQASM 3.0;\ndefcal x $0 { play drive($0), gaussian(...); }\n", "pulse_defcal"),
        ] {
            let ir = compile(src);
            let err = to_stim_circuit(&ir).unwrap_err();
            match err {
                StimEmitError::UnsupportedConstruct(msg) => {
                    assert!(msg.contains(needle), "expected {needle} in {msg}");
                    assert!(
                        msg.contains("pulse-capable backend"),
                        "expected actionable hint in {msg}"
                    );
                }
                other => panic!("expected UnsupportedConstruct for `{src}`, got {other:?}"),
            }
        }
    }
}