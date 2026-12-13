//! PyO3 extension module exposing `rustsetta` to Python.
//!
//! This crate is the thin FFI boundary between the pure-Rust compiler core
//! (`rustsetta-syntax` → `rustsetta-ir` → `rustsetta-cirq` / `rustsetta-emit-stim`) and
//! Python. It performs **no** parsing or analysis itself; it lowers OpenQASM 3.0 source
//! with the IR crate and marshals results into plain Python objects (dicts / lists /
//! strings) so the public `rustsetta` package can stay dependency-free.
//!
//! # Public surface (re-exported through `rustsetta.__init__`)
//!
//! | Python function            | Native entry        | Returns |
//! |----------------------------|---------------------|---------|
//! | `rustsetta.lint(...)`      | `lint`              | dict: `diagnostics`, `rendered`, `has_errors` |
//! | `rustsetta.compile(...)`   | `compile`           | `CircuitIr` wrapper (`.to_dict()` for a dict) |
//! | `rustsetta.to_cirq_json(...)` | `to_cirq_json`   | Cirq native JSON string |
//! | `CircuitIr.to_stim(...)`   | `CircuitIr.to_stim` | Stim ASCII circuit string |
//! | `CircuitIr.lint_neutral_atom(...)` | `CircuitIr.lint_neutral_atom` | list of diagnostic dicts |
//!
//! (The native entries are private `#[pyfunction]`/`#[pyclass]` items; they are reached
//! from Python only through the `rustsetta` package, never imported directly.)
//!
//! # IR dict schema
//!
//! `CircuitIr.to_dict()` (and the legacy `compile()` dict) serializes a [`CircuitIr`]
//! as JSON-compatible dicts. The shapes consumed by `python/rustsetta/qiskit_builder.py`:
//!
//! * **ParamExpr**: `{"kind": "const", "value": f}` · `{"kind": "symbol", "name": s}` ·
//!   `{"kind": "neg", "expr": e}` · `{"kind": "add"|"sub"|"mul"|"div", "left": e, "right": e}` ·
//!   `{"kind": "pow", "base": e, "exp": e}`
//! * **Instruction**: `{"op": "gate"|"measure"|"reset"|"barrier"|"delay"|"if_else"|"defcal_stub", ...}`
//!   (gate carries `name`, `params`, `qubits`, `adjoint`, `power`, `controls`; delay
//!   carries `duration` (a ParamExpr) and `unit`).
//! * **CircuitIr**: `num_qubits`, `num_clbits`, `qregs`, `cregs`, `input_params`,
//!   `global_phase`, `instructions`.

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use rustsetta_cirq::emit_circuit_json;
use rustsetta_emit_stim::{to_stim_circuit_with, StimEmitOptions};
use rustsetta_ir::{
    compile_qasm3_with_limits, lint_neutral_atom, lint_source, lint_source_with_limits,
    CircuitIr, CompileLimits, Diagnostic, Instruction, LintReport, NeutralAtomConfig, ParamExpr,
};
use rustsetta_syntax::{parse_qasm3_source, SourceMap};
use serde_json::Value;

/// Builds a Python dict from a [`Diagnostic`].
///
/// Shape: `{"code", "severity", "message", "line", "col", "hint"}` where `hint` is
/// `None` when the diagnostic carries no remediation advice.
fn diagnostic_to_py(py: Python<'_>, diag: &Diagnostic) -> PyResult<Py<PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("code", &diag.code)?;
    dict.set_item("severity", diag.severity.as_str())?;
    dict.set_item("message", &diag.message)?;
    dict.set_item("line", diag.location.line)?;
    dict.set_item("col", diag.location.col)?;
    dict.set_item("hint", diag.hint.as_deref())?;
    Ok(dict.into())
}

/// Builds a Python dict from a [`LintReport`].
///
/// Shape: `{"diagnostics": [diag, ...], "rendered": str, "has_errors": bool}` where
/// `rendered` is the caret-annotated multi-line diagnostic text.
fn lint_report_to_py(py: Python<'_>, report: &LintReport) -> PyResult<Py<PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("has_errors", report.has_errors())?;
    dict.set_item("rendered", &report.rendered)?;
    let diags = PyList::empty(py);
    for d in &report.diagnostics {
        diags.append(diagnostic_to_py(py, d)?)?;
    }
    dict.set_item("diagnostics", diags)?;
    Ok(dict.into())
}

/// Builds a Python dict from a [`ParamExpr`].
///
/// Recursive tagged-union encoding (see the [module docs](self) for the full schema):
/// `const`→`{kind, value}`, `symbol`→`{kind, name}`, `neg`→`{kind, expr}`,
/// binary→`{kind, left, right}`, `pow`→`{kind, base, exp}`.
fn param_expr_to_py(expr: &ParamExpr) -> Value {
    match expr {
        ParamExpr::Const(v) => serde_json::json!({"kind": "const", "value": v}),
        ParamExpr::Symbol(s) => serde_json::json!({"kind": "symbol", "name": s}),
        ParamExpr::Neg(e) => serde_json::json!({"kind": "neg", "expr": param_expr_to_py(e)}),
        ParamExpr::Add(a, b) => serde_json::json!({"kind": "add", "left": param_expr_to_py(a), "right": param_expr_to_py(b)}),
        ParamExpr::Sub(a, b) => serde_json::json!({"kind": "sub", "left": param_expr_to_py(a), "right": param_expr_to_py(b)}),
        ParamExpr::Mul(a, b) => serde_json::json!({"kind": "mul", "left": param_expr_to_py(a), "right": param_expr_to_py(b)}),
        ParamExpr::Div(a, b) => serde_json::json!({"kind": "div", "left": param_expr_to_py(a), "right": param_expr_to_py(b)}),
        ParamExpr::Pow(a, b) => serde_json::json!({"kind": "pow", "base": param_expr_to_py(a), "exp": param_expr_to_py(b)}),
    }
}

/// Builds a Python dict from a [`ConstVal`].
///
/// Tagged by `"kind"`: `int`/`float`/`bool` carry `value`; `bitstring` carries
/// `value` and `width`.
fn const_val_to_py(value: &rustsetta_ir::ConstVal) -> Value {
    match value {
        rustsetta_ir::ConstVal::Int(v) => serde_json::json!({"kind": "int", "value": v}),
        rustsetta_ir::ConstVal::Float(v) => serde_json::json!({"kind": "float", "value": v}),
        rustsetta_ir::ConstVal::Bool(v) => serde_json::json!({"kind": "bool", "value": v}),
        rustsetta_ir::ConstVal::BitString { value, width } => serde_json::json!({"kind": "bitstring", "value": value, "width": width}),
        rustsetta_ir::ConstVal::Uint(v) => serde_json::json!({"kind": "uint", "value": v}),
        rustsetta_ir::ConstVal::Angle(v) => serde_json::json!({"kind": "angle", "value": v}),
        rustsetta_ir::ConstVal::Bit(v) => serde_json::json!({"kind": "bit", "value": v}),
        rustsetta_ir::ConstVal::Duration(p) => serde_json::json!({"kind": "duration", "value": param_expr_to_py(p)}),
        rustsetta_ir::ConstVal::Stretch(p) => serde_json::json!({"kind": "stretch", "value": param_expr_to_py(p)}),
        rustsetta_ir::ConstVal::Complex(re, im) => serde_json::json!({"kind": "complex", "re": re, "im": im}),
        rustsetta_ir::ConstVal::ClbitRead(id) => serde_json::json!({"kind": "clbit_read", "clbit": id}),
        rustsetta_ir::ConstVal::ClbitSliceRead { clbits } => serde_json::json!({"kind": "clbit_slice_read", "clbits": clbits}),
        rustsetta_ir::ConstVal::Array(items) => serde_json::json!({
            "kind": "array",
            "items": items.iter().map(const_val_to_py).collect::<Vec<_>>(),
        }),
    }
}

fn int_cmp_op_str(op: rustsetta_ir::IntCmpOp) -> &'static str {
    match op {
        rustsetta_ir::IntCmpOp::Eq => "eq",
        rustsetta_ir::IntCmpOp::Ne => "ne",
        rustsetta_ir::IntCmpOp::Lt => "lt",
        rustsetta_ir::IntCmpOp::Le => "le",
        rustsetta_ir::IntCmpOp::Gt => "gt",
        rustsetta_ir::IntCmpOp::Ge => "ge",
    }
}

/// Builds a Python dict from a [`rustsetta_ir::ClassicalCondition`].
fn condition_to_py(cond: &rustsetta_ir::ClassicalCondition) -> Value {
    match cond {
        rustsetta_ir::ClassicalCondition::BitEq { clbit, expected } => {
            serde_json::json!({"kind": "bit_eq", "clbit": clbit, "expected": expected})
        }
        rustsetta_ir::ClassicalCondition::RegEq { reg_name, clbits, expected } => {
            serde_json::json!({"kind": "reg_eq", "reg_name": reg_name, "clbits": clbits, "expected": expected})
        }
        rustsetta_ir::ClassicalCondition::Not(c) => {
            serde_json::json!({"kind": "not", "cond": condition_to_py(c)})
        }
        rustsetta_ir::ClassicalCondition::And(a, b) => serde_json::json!({
            "kind": "and",
            "conds": [condition_to_py(a), condition_to_py(b)],
        }),
        rustsetta_ir::ClassicalCondition::Or(a, b) => serde_json::json!({
            "kind": "or",
            "conds": [condition_to_py(a), condition_to_py(b)],
        }),
        rustsetta_ir::ClassicalCondition::IntCmp { lhs, op, rhs } => serde_json::json!({
            "kind": "int_cmp",
            "op": int_cmp_op_str(*op),
            "lhs": const_val_to_py(lhs),
            "rhs": const_val_to_py(rhs),
        }),
    }
}

/// Builds a Python dict from an [`Instruction`].
///
/// Tagged by `"op"` (`gate`/`measure`/`reset`/`barrier`/`delay`/`if_else`/`defcal_stub`).
/// Gate instructions carry `name`, `params` (list of ParamExpr dicts), `qubits`,
/// `adjoint`, `power` (ParamExpr), and `controls` (list of `"pos"`/`"neg"`). Delay
/// instructions carry `duration` (ParamExpr) and `unit`. `IfElse` nests `then_body` /
/// `else_body` recursively.
fn instruction_to_py(instr: &Instruction) -> Value {
    match instr {
        Instruction::Gate { name, params, qubits, modifiers, .. } => serde_json::json!({
            "op": "gate",
            "name": name,
            "params": params.iter().map(param_expr_to_py).collect::<Vec<_>>(),
            "qubits": qubits,
            "adjoint": modifiers.adjoint,
            "power": param_expr_to_py(&modifiers.power),
            "controls": modifiers.controls.iter().map(|c| match c {
                rustsetta_ir::ControlPolarity::Pos => "pos",
                rustsetta_ir::ControlPolarity::Neg => "neg",
            }).collect::<Vec<_>>(),
        }),
        Instruction::Measure { qubit, clbit, .. } => serde_json::json!({
            "op": "measure",
            "qubit": qubit,
            "clbit": clbit,
        }),
        Instruction::Reset { qubit, .. } => serde_json::json!({
            "op": "reset",
            "qubit": qubit,
        }),
        Instruction::Barrier { qubits, .. } => serde_json::json!({
            "op": "barrier",
            "qubits": qubits,
        }),
        Instruction::Delay { duration, qubits, .. } => serde_json::json!({
            "op": "delay",
            "duration": param_expr_to_py(&duration.value),
            "unit": duration.unit.as_str(),
            "qubits": qubits,
        }),
        Instruction::IfElse { condition, then_body, else_body, .. } => serde_json::json!({
            "op": "if_else",
            "condition": condition_to_py(condition),
            "then_body": then_body.iter().map(instruction_to_py).collect::<Vec<_>>(),
            "else_body": else_body.iter().map(instruction_to_py).collect::<Vec<_>>(),
        }),
        Instruction::While { condition, body, .. } => serde_json::json!({
            "op": "while",
            "condition": condition_to_py(condition),
            "body": body.iter().map(instruction_to_py).collect::<Vec<_>>(),
        }),
        Instruction::Switch { selector, cases, default, .. } => serde_json::json!({
            "op": "switch",
            "selector": condition_to_py(selector),
            "cases": cases.iter().map(|c| serde_json::json!({
                "values": c.values.iter().map(const_val_to_py).collect::<Vec<_>>(),
                "body": c.body.iter().map(instruction_to_py).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "default": default.as_ref().map(|d| d.iter().map(instruction_to_py).collect::<Vec<_>>()),
        }),
        Instruction::DefcalStub { name, qubits, .. } => serde_json::json!({
            "op": "defcal_stub",
            "name": name,
            "qubits": qubits,
        }),
        Instruction::Nop { .. } => serde_json::json!({
            "op": "nop",
        }),
        Instruction::Box { body, .. } => serde_json::json!({
            "op": "box",
            "body": body.iter().map(instruction_to_py).collect::<Vec<_>>(),
        }),
        Instruction::End { .. } => serde_json::json!({
            "op": "end",
        }),
        Instruction::Output { name, value, .. } => serde_json::json!({
            "op": "output",
            "name": name,
            "value": const_val_to_py(value),
        }),
        Instruction::DefcalGrammar { grammar, .. } => serde_json::json!({
            "op": "defcalgrammar",
            "grammar": grammar,
        }),
        Instruction::CalBlock { text, .. } => serde_json::json!({
            "op": "calblock",
            "text": text,
        }),
        Instruction::PulseDefcal { name, qubits, block, .. } => serde_json::json!({
            "op": "pulsedecal",
            "name": name,
            "qubits": qubits,
            "block": block,
        }),
    }
}

/// Builds a Python dict from a [`CircuitIr`].
///
/// Top-level keys: `num_qubits`, `num_clbits`, `qregs`, `cregs`, `input_params`,
/// `global_phase` (ParamExpr), and `instructions` (list of instruction dicts).
/// Registers are `{"name", "start", "len"}`; input params are `{"name", "scalar_type"}`.
fn circuit_ir_to_py(ir: &CircuitIr) -> Value {
    serde_json::json!({
        "num_qubits": ir.num_qubits,
        "num_clbits": ir.num_clbits,
        "qregs": ir.qregs.iter().map(|r| serde_json::json!({
            "name": r.name, "start": r.start, "len": r.len,
        })).collect::<Vec<_>>(),
        "cregs": ir.cregs.iter().map(|r| serde_json::json!({
            "name": r.name, "start": r.start, "len": r.len,
        })).collect::<Vec<_>>(),
        "input_params": ir.input_params.iter().map(|p| serde_json::json!({
            "name": p.name, "scalar_type": p.scalar_type,
        })).collect::<Vec<_>>(),
        "global_phase": param_expr_to_py(&ir.global_phase),
        "instructions": ir.instructions.iter().map(instruction_to_py).collect::<Vec<_>>(),
    })
}

/// Python wrapper around a lowered [`CircuitIr`], returned by [`compile`].
///
/// Holds the IR plus the original source text (needed to resolve spans for
/// neutral-atom diagnostics) and exposes three methods:
///
/// * [`to_dict`](Self::to_dict) — serialize to a plain Python dict (the legacy
///   `compile()` return shape, consumed by the Qiskit builder).
/// * [`to_stim`](Self::to_stim) — emit a Stim ASCII circuit string.
/// * [`lint_neutral_atom`](Self::lint_neutral_atom) — run neutral-atom hardware checks.
///
/// The public `rustsetta.compile_ir(qasm)` returns this object; `rustsetta.compile(qasm)`
/// calls `.to_dict()` on it for backwards compatibility.
#[pyclass(name = "CircuitIr", module = "_native")]
#[derive(Clone)]
struct PyCircuitIr {
    /// The lowered canonical IR.
    ir: CircuitIr,
    /// Source map for the parsed program, used to resolve spans in neutral-atom linting.
    source_map: SourceMap,
}

#[pymethods]
impl PyCircuitIr {
    /// Returns the circuit IR as a Python dict.
    ///
    /// The dict has the same shape as the legacy `compile()` return value:
    /// `num_qubits`, `num_clbits`, `qregs`, `cregs`, `input_params`, `global_phase`,
    /// and `instructions` (see the [module docs](self) for the per-node schema).
    ///
    /// # Errors
    ///
    /// [`PyRuntimeError`] if JSON serialization or dict extraction fails (should not
    /// occur for a well-formed IR).
    fn to_dict(&self, py: Python<'_>) -> PyResult<Py<PyDict>> {
        let value = circuit_ir_to_py(&self.ir);
        let json_str = serde_json::to_string(&value)
            .map_err(|e| PyRuntimeError::new_err(format!("IR serialization failed: {e}")))?;
        let loaded = py
            .import("json")
            .and_then(|m| m.call_method1("loads", (json_str,)))
            .map_err(|e| PyRuntimeError::new_err(format!("dict conversion failed: {e}")))?;
        let py_value: Py<PyDict> = loaded
            .extract()
            .map_err(|e| PyRuntimeError::new_err(format!("dict extraction failed: {e}")))?;
        Ok(py_value)
    }

    /// Emits the circuit as a Stim ASCII circuit string.
    ///
    /// The result is suitable for `stim.Circuit(text)`. Only Clifford circuits can be
    /// emitted; `measure`+`reset` on the same qubit fuse into Stim's `MR`, and
    /// `barrier`/`delay` become `TICK`.
    ///
    /// # Arguments
    ///
    /// * `allow_non_clifford_toffoli` — reserved for a future Toffoli decomposer;
    ///   currently unused (Toffoli-family gates are always rejected).
    ///
    /// # Errors
    ///
    /// [`PyValueError`] if the circuit contains non-Clifford gates, symbolic
    /// parameters, or classical branching that Stim cannot represent.
    #[pyo3(signature = (allow_non_clifford_toffoli = false))]
    fn to_stim(&self, allow_non_clifford_toffoli: bool) -> PyResult<String> {
        let opts = StimEmitOptions {
            allow_non_clifford_toffoli,
        };
        to_stim_circuit_with(&self.ir, &opts)
            .map_err(|e| PyValueError::new_err(e.to_string()))
    }

    /// Lints the circuit against neutral-atom hardware constraints.
    ///
    /// Returns a list of diagnostic dicts, each with `code` (`"NA001"`/`"NA002"`),
    /// `severity`, `message`, `line`, `col`, and `hint`. Warnings only — never errors.
    ///
    /// # Arguments
    ///
    /// * `atom_positions` — list of `(x, y)` tweezer coordinates in µm, indexed by
    ///   qubit id. An empty list disables Rydberg-blockade (NA001) checking.
    /// * `blockade_radius_um` — Rydberg blockade radius in µm (NA001 threshold).
    /// * `max_idle_ns` — per-qubit idle-time budget in ns (NA002 threshold).
    #[pyo3(signature = (atom_positions, blockade_radius_um, max_idle_ns))]
    fn lint_neutral_atom(
        &self,
        py: Python<'_>,
        atom_positions: Vec<(f64, f64)>,
        blockade_radius_um: f64,
        max_idle_ns: f64,
    ) -> PyResult<Py<PyList>> {
        let cfg = NeutralAtomConfig {
            atom_positions_um: atom_positions,
            blockade_radius_um,
            max_idle_ns,
        };
        let diags = lint_neutral_atom(&self.source_map, &self.ir, &cfg);
        let list = PyList::empty(py);
        for d in &diags {
            list.append(diagnostic_to_py(py, d)?)?;
        }
        Ok(list.into())
    }
}

/// Runs static lint analysis on OpenQASM 3.0 source.
///
/// Returns a dict with `diagnostics` (list of per-diagnostic dicts), `rendered`
/// (caret-annotated multi-line string), and `has_errors` (bool).
#[pyfunction]
#[pyo3(signature = (source, basis_gates = None))]
fn lint(source: &str, basis_gates: Option<Vec<String>>) -> PyResult<Py<PyDict>> {
    Python::attach(|py| {
        let report = match basis_gates {
            Some(gates) => lint_source(source, Some(&gates)),
            None => lint_source(source, None),
        };
        lint_report_to_py(py, &report)
    })
}

/// Runs static lint analysis with custom compile limits.
#[pyfunction]
#[pyo3(signature = (source, basis_gates = None, max_qubits = 65536, max_clbits = 65536, max_instructions = 1000000, max_loop_iterations = 100000, max_inline_depth = 64, allow_undeclared_gates = false))]
#[allow(clippy::too_many_arguments)]
fn lint_with_limits(
    source: &str,
    basis_gates: Option<Vec<String>>,
    max_qubits: u32,
    max_clbits: u32,
    max_instructions: usize,
    max_loop_iterations: usize,
    max_inline_depth: usize,
    allow_undeclared_gates: bool,
) -> PyResult<Py<PyDict>> {
    Python::attach(|py| {
        let limits = CompileLimits {
            max_qubits,
            max_clbits,
            max_instructions,
            max_loop_iterations,
            max_inline_depth,
            allow_undeclared_gates,
        };
        let report = match basis_gates {
            Some(gates) => lint_source_with_limits(source, Some(&gates), limits),
            None => lint_source_with_limits(source, None, limits),
        };
        lint_report_to_py(py, &report)
    })
}

/// Lowers OpenQASM 3.0 source to a [`PyCircuitIr`] wrapper.
///
/// Raises [`PyValueError`] with a list of diagnostic dicts on failure.
#[pyfunction]
#[pyo3(signature = (source, allow_undeclared_gates = false))]
fn compile(source: &str, allow_undeclared_gates: bool) -> PyResult<Py<PyCircuitIr>> {
    let limits = CompileLimits {
        allow_undeclared_gates,
        ..CompileLimits::default()
    };
    let parsed = parse_qasm3_source(source);
    let ir = rustsetta_ir::lower_parsed_source(&parsed, limits)
        .map_err(|diags| PyValueError::new_err(render_diagnostics(&diags)))?;
    Python::attach(|py| {
        Ok(PyCircuitIr {
            ir,
            source_map: parsed.source_map,
        }
        .into_pyobject(py)?
        .into())
    })
}

/// Lowers OpenQASM 3.0 source and emits Cirq native JSON in one step.
///
/// Raises [`PyValueError`] on compilation or emission failure.
#[pyfunction]
#[pyo3(signature = (source, allow_undeclared_gates = false))]
fn to_cirq_json(source: &str, allow_undeclared_gates: bool) -> PyResult<String> {
    let limits = CompileLimits {
        allow_undeclared_gates,
        ..CompileLimits::default()
    };
    let ir = compile_qasm3_with_limits(source, limits)
        .map_err(|diags| PyValueError::new_err(render_diagnostics(&diags)))?;
    emit_circuit_json(&ir).map_err(|e| PyValueError::new_err(format!("Cirq emission failed: {e}")))
}

/// Renders diagnostics as a multi-line string for error messages.
fn render_diagnostics(diags: &[Diagnostic]) -> String {
    diags
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The `rustsetta._native` PyO3 module.
#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyCircuitIr>()?;
    m.add_function(wrap_pyfunction!(lint, m)?)?;
    m.add_function(wrap_pyfunction!(lint_with_limits, m)?)?;
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add_function(wrap_pyfunction!(to_cirq_json, m)?)?;
    Ok(())
}