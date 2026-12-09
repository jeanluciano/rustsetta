//! Mapping of IR atomic gates (with modifiers) onto Cirq gate JSON objects.
//!
//! Conventions verified numerically against `cirq.unitary`:
//! * OpenQASM standard gates carry baked-in global phases from `stdgates.inc`
//!   (e.g. `h = e^{-iπ/4} U(π/2,0,π)`, `x = e^{-iπ/2} U(π,0,π)`). These are encoded
//!   via Cirq's `global_shift` so emitted circuits are unitarily exact, not just
//!   equivalent up to global phase.
//! * `rx(θ)`, `ry(θ)`, `rz(λ)` -> `XPowGate`/`YPowGate`/`ZPowGate` with
//!   `exponent = angle/π`, `global_shift = -0.5` (R_P(θ) = e^{-iθP/2}).
//! * `p(λ)`, `u1(λ)` -> `ZPowGate` with `exponent = λ/π`, `global_shift = 0.0`.
//! * `U(θ,φ,λ)` -> `PhasedXZGate(x=θ/π, z=(φ+λ)/π, a=0.5-λ/π)`, which equals
//!   `e^{iθ/2} U(θ,φ,λ)`. The `e^{iθ/2}` factor is compensated when the gate carries
//!   controls (a `ZPowGate(-θ/2π)` on the control wire, or a `GlobalPhaseGate` when
//!   uncontrolled).
//! * Modifier algebra on pow gates `G(e, gs)`:
//!   - power k:   `G(e, gs)^k = G(k·e, gs)`   (scale exponent, keep global_shift)
//!   - adjoint:   `G(e, gs)† = G(-e, gs)`     (negate exponent, keep global_shift)
//! * Controls are recorded as polarities and built by the emitter as a `ControlledOperation`.

use crate::cirq_obj;
use crate::json::{arr, f, i, s};
use rustsetta_ir::{ControlPolarity, GateModifiers, ParamExpr};
use serde_json::Value;
pub struct MappedGate {
    /// The base Cirq gate JSON (after adjoint/power, BEFORE any control wrapping).
    pub gate: Value,
    /// Control polarities to apply (inherent to the gate, e.g. `ch`, plus any from IR
    /// `ctrl @`/`negctrl @` modifiers). The emitter builds a `ControlledOperation` when
    /// non-empty, else a plain `GateOperation`.
    pub controls: Vec<ControlPolarity>,
    /// Extra gate JSON objects to emit on control wire 0 before the (controlled) gate
    /// (e.g. controlled-U phase compensation `ZPowGate(-θ/2π, gs=0)`).
    pub pre_control_ops: Vec<Value>,
    /// A global-phase factor `e^{i·angle}` to emit as a 0-qubit GlobalPhaseGate before the
    /// gate, for the *uncontrolled* U-family case where PhasedXZGate = e^{iθ/2} U must be
    /// compensated with e^{-iθ/2} to recover the exact OpenQASM U unitary. `None` when no
    /// compensation is needed.
    pub global_phase_compensation: Option<f64>,
    /// The `cu` gate's relative-phase parameter γ (the 4th parameter), which OpenQASM
    /// defines as `p(γ)` on the control wire. Carried through so the emitter can place it
    /// in its own moment, avoiding a wire-0 overlap with the controlled gate. `None` when
    /// the gate is not `cu` or γ is absent/zero.
    pub cu_gamma: Option<f64>,
}

/// Maps an IR gate name + parameters + modifiers to Cirq gate JSON.
///
/// Returns `None` if the gate name is not a recognized atomic standard gate.
/// Returns `Err(reason)` if a modifier (e.g. `pow(k)`) cannot be applied to the
/// mapped gate in a way that preserves the unitary; the caller must refuse emission
/// rather than silently drop the modifier.
pub fn map_atomic_gate(
    name: &str,
    params: &[ParamExpr],
    modifiers: &GateModifiers,
) -> Option<Result<MappedGate, String>> {
    let (base, inherent_controls, cu_gamma) = map_base_gate(name, params)?;
    Some(apply_modifiers(base, params, modifiers, name, inherent_controls, cu_gamma))
}

/// Maps the un-modified base gate (no adjoint/power/modifier controls) to a Cirq gate JSON
/// together with any *inherent* control polarities the gate carries (e.g. `ch`, `cp`, `crx`).
///
/// Rotation gates (`rx`, `ry`, `rz`, `p`, `u1`, `cp`, `crx`, `cry`, `crz`) accept symbolic
/// angles, producing sympy exponents. The universal gate `U`/`u2`/`cu` requires constant
/// parameters (PhasedXZGate has no symbolic form).
fn map_base_gate(name: &str, params: &[ParamExpr]) -> Option<(Value, Vec<ControlPolarity>, Option<f64>)> {
    let p0 = |idx: usize| params.get(idx).and_then(|e| e.as_const());
    let pi = std::f64::consts::PI;
    let pos = || vec![ControlPolarity::Pos];

    // Helper: build a pow gate whose exponent is angle/π (numeric or symbolic).
    let rot = |cirq_type: &str, idx: usize, global_shift: f64| -> Option<Value> {
        let angle = params.get(idx)?;
        let exponent = angle_to_cirq_exponent(angle)?;
        Some(pow_gate_dyn(cirq_type, exponent, global_shift))
    };

    match name {
        // Universal single-qubit gate U(θ,φ,λ) and aliases (require constant params).
        "U" | "u" | "u3" => {
            let (th, ph, lam) = (p0(0)?, p0(1)?, p0(2)?);
            Some((phased_xz(th, ph, lam), vec![], None))
        }
        "u2" => {
            // u2(φ,λ) = U(π/2, φ, λ)
            let (ph, lam) = (p0(0)?, p0(1)?);
            Some((phased_xz(pi / 2.0, ph, lam), vec![], None))
        }
        // Single-parameter rotations (symbolic angles allowed).
        "rx" => rot("XPowGate", 0, -0.5).map(|g| (g, vec![], None)),
        "ry" => rot("YPowGate", 0, -0.5).map(|g| (g, vec![], None)),
        "rz" => rot("ZPowGate", 0, -0.5).map(|g| (g, vec![], None)),
        "p" | "u1" | "phase" => rot("ZPowGate", 0, 0.0).map(|g| (g, vec![], None)),
        // Pauli and Clifford single-qubit gates (with stdgates.inc global phases).
        "id" => Some((
            cirq_obj! {"cirq_type" => s("IdentityGate"), "num_qubits" => i(1)},
            vec![],
            None,
        )),
        // x = e^{-iπ/2} U(π,0,π) = XPowGate(exponent=1, global_shift=-0.5)
        "x" => Some((pow_gate("XPowGate", 1.0, -0.5), vec![], None)),
        "y" => Some((pow_gate("YPowGate", 1.0, -0.5), vec![], None)),
        "z" => Some((pow_gate("ZPowGate", 1.0, 0.0), vec![], None)),
        "h" => Some((pow_gate("HPowGate", 1.0, -0.25), vec![], None)),
        "s" => Some((pow_gate("ZPowGate", 0.5, 0.0), vec![], None)),
        "sdg" => Some((pow_gate("ZPowGate", -0.5, 0.0), vec![], None)),
        "t" => Some((pow_gate("ZPowGate", 0.25, 0.0), vec![], None)),
        "tdg" => Some((pow_gate("ZPowGate", -0.25, 0.0), vec![], None)),
        "sx" => Some((pow_gate("XPowGate", 0.5, -0.5), vec![], None)),
        "sxdg" => Some((pow_gate("XPowGate", -0.5, -0.5), vec![], None)),
        // Two-qubit gates. OpenQASM stdgates.inc defines cx/cy/ch/ccx as `ctrl @ <pauli>`,
        // so they inherit the underlying Pauli's global phase (x/y: gs=-0.5, h: gs=-0.25).
        // cz = ctrl @ z where z has gs=0, matching cirq's CZPowGate(1, gs=0).
        "cx" | "CX" => Some((pow_gate("XPowGate", 1.0, -0.5), pos(), None)),
        "cy" => Some((pow_gate("YPowGate", 1.0, -0.5), pos(), None)),
        "cz" => Some((pow_gate("CZPowGate", 1.0, 0.0), vec![], None)),
        "swap" => Some((pow_gate("SwapPowGate", 1.0, 0.0), vec![], None)),
        "iswap" => Some((pow_gate("ISwapPowGate", 1.0, 0.0), vec![], None)),
        // Inherently controlled gates: base gate + one positive control.
        "ch" => Some((pow_gate("HPowGate", 1.0, -0.25), pos(), None)),
        "cp" | "cphase" | "crz" => {
            // cp(λ) = CPhase (gs=0); crz(λ) = CRZ (gs=-0.5).
            let angle = params.first()?;
            let exponent = angle_to_cirq_exponent(angle)?;
            let gs = if name == "cp" || name == "cphase" { 0.0 } else { -0.5 };
            Some((pow_gate_dyn("ZPowGate", exponent, gs), pos(), None))
        }
        "crx" => {
            let angle = params.first()?;
            let exponent = angle_to_cirq_exponent(angle)?;
            Some((pow_gate_dyn("XPowGate", exponent, -0.5), pos(), None))
        }
        "cry" => {
            let angle = params.first()?;
            let exponent = angle_to_cirq_exponent(angle)?;
            Some((pow_gate_dyn("YPowGate", exponent, -0.5), pos(), None))
        }
        "cu" => {
            // cu(θ,φ,λ,γ) = p(γ) on control + ctrl @ U(θ,φ,λ) on (control, target).
            // The p(γ) is emitted by the caller in its own moment; here we build the
            // controlled-U base and carry γ through so the emitter can place it safely.
            let (th, ph, lam) = (p0(0)?, p0(1)?, p0(2)?);
            let gamma = p0(3).filter(|g| *g != 0.0);
            Some((phased_xz(th, ph, lam), pos(), gamma))
        }
        "ccx" => Some((pow_gate("XPowGate", 1.0, -0.5), vec![ControlPolarity::Pos, ControlPolarity::Pos], None)),
        "cswap" => Some((cirq_obj! {"cirq_type" => s("CSwapGate")}, vec![], None)),
        _ => None,
    }
}

/// Converts an angle [`ParamExpr`] to a Cirq exponent JSON value representing `angle / π`.
///
/// Constant angles fold to a plain JSON float; symbolic angles produce a `sympy.Mul` of the
/// symbol and `π^-1`. Returns `None` only if the expression cannot be represented.
fn angle_to_cirq_exponent(angle: &ParamExpr) -> Option<Value> {
    use crate::sympy::{param_expr_to_sympy, sympy_int, sympy_nary};
    // Constant angle: fold to a plain float exponent.
    if let Some(c) = angle.as_const() {
        return Some(f(c / std::f64::consts::PI));
    }
    // Symbolic angle: angle * π^-1
    let pi_inv = cirq_obj! {
        "cirq_type" => s("sympy.Pow"),
        "args" => arr(vec![
            cirq_obj! {"cirq_type" => s("sympy.pi")},
            sympy_int(-1),
        ]),
    };
    let angle_sympy = param_expr_to_sympy(angle);
    Some(sympy_nary("sympy.Mul", vec![angle_sympy, pi_inv]))
}

/// Builds a pow gate whose exponent is a pre-serialized sympy/numeric JSON value.
fn pow_gate_dyn(cirq_type: &str, exponent: Value, global_shift: f64) -> Value {
    cirq_obj! {
        "cirq_type" => s(cirq_type),
        "exponent" => exponent,
        "global_shift" => f(global_shift),
    }
}

/// Applies adjoint and power modifiers to a base gate JSON, and records control polarities
/// (inherent + modifier) so the emitter can build a `ControlledOperation`.
///
/// Returns `Err(reason)` when a `pow(k)` modifier cannot be applied to the mapped gate
/// (e.g. symbolic exponent, or a gate with no `exponent` field such as `IdentityGate` or
/// `CSwapGate`). Silently dropping the modifier would emit a different unitary, so the
/// caller must refuse emission instead.
fn apply_modifiers(
    base: Value,
    params: &[ParamExpr],
    modifiers: &GateModifiers,
    name: &str,
    inherent_controls: Vec<ControlPolarity>,
    cu_gamma: Option<f64>,
) -> Result<MappedGate, String> {
    let mut gate = base;
    let mut pre_control_ops = Vec::new();
    let mut global_phase_compensation = None;

    // Power: G(e, gs)^k = G(k·e, gs) — scale exponent, keep global_shift.
    if !modifiers.power.is_one() {
        match scale_pow_gate(&gate, &modifiers.power) {
            Some(scaled) => gate = scaled,
            None => {
                return Err(format!(
                    "pow({}) cannot be applied to gate '{name}'",
                    describe_param(&modifiers.power)
                ));
            }
        }
    }

    // Adjoint: G(e, gs)† = G(-e, gs) — negate exponent, keep global_shift.
    if modifiers.adjoint {
        gate = invert_gate(&gate);
    }

    // PhasedXZGate = e^{iθ/2} U(θ,φ,λ). To recover the exact OpenQASM U unitary we must
    // cancel the spurious e^{iθ/2}:
    //   * controlled U: emit ZPowGate(-θ/2π, gs=0) = diag(1, e^{-iθ/2}) on the control wire
    //     (applies e^{-iθ/2} only when control=1, exactly what ctrl@U needs);
    //   * uncontrolled U: emit a 0-qubit GlobalPhaseGate(e^{-iθ/2}) (a true global phase).
    // For the adjoint the gate is now U(-θ,-λ,-φ) = e^{-iθ/2}·PhasedXZ(-θ/π,-(φ+λ)/π,0.5+φ/π),
    // so the compensating phase flips sign to e^{+iθ/2}.
    if is_phased_xz(&gate) {
        if let Some(th) = u_param(params, name) {
            let sign = if modifiers.adjoint { 1.0 } else { -1.0 };
            let has_controls = !inherent_controls.is_empty() || !modifiers.controls.is_empty();
            if has_controls {
                let comp = pow_gate("ZPowGate", sign * th / (2.0 * std::f64::consts::PI), 0.0);
                pre_control_ops.push(comp);
            } else {
                global_phase_compensation = Some(sign * th / 2.0);
            }
        }
    }

    // Combine inherent controls (first) with modifier controls (after).
    let mut controls = inherent_controls;
    controls.extend(modifiers.controls.iter().copied());

    Ok(MappedGate {
        gate,
        controls,
        pre_control_ops,
        global_phase_compensation,
        cu_gamma,
    })
}

/// Renders a [`ParamExpr`] for an error message.
fn describe_param(expr: &ParamExpr) -> String {
    match expr {
        ParamExpr::Const(c) => format!("{c}"),
        ParamExpr::Symbol(s) => s.clone(),
        _ => "<symbolic>".to_string(),
    }
}

fn is_phased_xz(gate: &Value) -> bool {
    gate.get("cirq_type").and_then(|v| v.as_str()) == Some("PhasedXZGate")
}

fn u_param(params: &[ParamExpr], name: &str) -> Option<f64> {
    match name {
        "U" | "u" | "u3" | "cu" => params.first().and_then(|e| e.as_const()),
        "u2" => Some(std::f64::consts::PI / 2.0),
        _ => None,
    }
}

fn phased_xz(th: f64, ph: f64, lam: f64) -> Value {
    let pi = std::f64::consts::PI;
    cirq_obj! {
        "cirq_type" => s("PhasedXZGate"),
        "axis_phase_exponent" => f(0.5 - lam / pi),
        "x_exponent" => f(th / pi),
        "z_exponent" => f((ph + lam) / pi),
    }
}

pub fn pow_gate(cirq_type: &str, exponent: f64, global_shift: f64) -> Value {
    cirq_obj! {
        "cirq_type" => s(cirq_type),
        "exponent" => f(exponent),
        "global_shift" => f(global_shift),
    }
}

/// Scales a pow gate's exponent by a constant factor, keeping global_shift unchanged.
fn scale_pow_gate(gate: &Value, factor: &ParamExpr) -> Option<Value> {
    let factor = factor.as_const()?;
    let cirq_type = gate.get("cirq_type")?.as_str()?;
    let exponent = gate.get("exponent")?.as_f64()?;
    let global_shift = gate.get("global_shift")?.as_f64().unwrap_or(0.0);
    Some(cirq_obj! {
        "cirq_type" => s(cirq_type),
        "exponent" => f(exponent * factor),
        "global_shift" => f(global_shift),
    })
}

/// Inverts a pow gate: negate the exponent, keeping global_shift unchanged.
/// `G(e, gs)† = G(-e, gs)`.
fn invert_gate(gate: &Value) -> Value {
    let Some(cirq_type) = gate.get("cirq_type").and_then(|v| v.as_str()) else {
        return gate.clone();
    };
    match cirq_type {
        "XPowGate" | "YPowGate" | "ZPowGate" | "HPowGate" | "CXPowGate" | "CZPowGate"
        | "CYPowGate" | "SwapPowGate" | "ISwapPowGate" | "CCXPowGate" => {
            let exponent = gate.get("exponent").and_then(|v| v.as_f64()).unwrap_or(1.0);
            let global_shift = gate.get("global_shift").and_then(|v| v.as_f64()).unwrap_or(0.0);
            cirq_obj! {
                "cirq_type" => s(cirq_type),
                "exponent" => f(-exponent),
                "global_shift" => f(global_shift),
            }
        }
        "PhasedXZGate" => {
            // U(θ,φ,λ)^† = U(-θ,-λ,-φ). The stored exponents are
            // x = θ/π, z = (φ+λ)/π, a = 0.5 - λ/π, so θ = x·π, λ = (0.5-a)·π,
            // φ = (z+a-0.5)·π. The adjoint U(-θ,-λ,-φ) re-encodes as
            // PhasedXZ(x'=-x, z'=-z, a'=z+a); calling `phased_xz` with the
            // negated angles (θ,φ,λ) -> (-θ,-λ,-φ) produces exactly that.
            let x = gate.get("x_exponent").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let z = gate.get("z_exponent").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let a = gate.get("axis_phase_exponent").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let pi = std::f64::consts::PI;
            let th = x * pi;
            let lam = (0.5 - a) * pi;
            let ph = (z + a - 0.5) * pi;
            phased_xz(-th, -lam, -ph)
        }
        "IdentityGate" | "CSwapGate" => gate.clone(),
        _ => gate.clone(),
    }
}
