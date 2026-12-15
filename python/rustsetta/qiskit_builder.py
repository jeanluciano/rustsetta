"""Qiskit circuit builder: hydrates the rustsetta IR dict into a ``QuantumCircuit``.

Unlike the Cirq path (which round-trips through Cirq's own JSON resolver), the Qiskit
builder walks the structured IR dict produced by :func:`rustsetta.compile` and rebuilds
named ``QuantumRegister`` / ``ClassicalRegister`` layouts, symbolic ``Parameter``
expressions, ``ctrl_state``-aware controlled gates, and ``IfElseOp`` dynamic control flow.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any, Dict, List, Optional

from . import compile as rustsetta_compile

if TYPE_CHECKING:  # pragma: no cover
    import qiskit

# OpenQASM standard gate name -> Qiskit QuantumCircuit method name.
# Gates not listed here are appended via the generic library-gate path.
_DIRECT_GATES = {
    "h": "h",
    "x": "x",
    "y": "y",
    "z": "z",
    "s": "s",
    "sdg": "sdg",
    "t": "t",
    "tdg": "tdg",
    "sx": "sx",
    "sxdg": "sxdg",
    "id": "id",
    "rx": "rx",
    "ry": "ry",
    "rz": "rz",
    "p": "p",
    "u1": "p",
    "u2": "u2",
    "u3": "u3",
    "u": "u",
    "cx": "cx",
    "CX": "cx",
    "cy": "cy",
    "cz": "cz",
    "ch": "ch",
    "swap": "swap",
    "iswap": "iswap",
    "ccx": "ccx",
    "cswap": "cswap",
    "cp": "cp",
    "crx": "crx",
    "cry": "cry",
    "crz": "crz",
    "cu": "cu",
}


def build_qiskit_circuit(qasm: str) -> "qiskit.QuantumCircuit":
    """Build a ``qiskit.QuantumCircuit`` from OpenQASM 3.0 source.

    Args:
        qasm: OpenQASM 3.0 source text.

    Returns:
        A ``qiskit.QuantumCircuit`` with named registers matching the OpenQASM declarations.

    Raises:
        ImportError: If ``qiskit`` is not installed.
        rustsetta.QasmError: If compilation fails.
    """
    try:
        import qiskit  # noqa: F401
        from qiskit import QuantumCircuit, QuantumRegister, ClassicalRegister
        from qiskit.circuit import Parameter
    except ImportError as e:  # pragma: no cover
        raise ImportError(
            "build_qiskit_circuit requires qiskit. Install with: pip install qiskit"
        ) from e

    ir = rustsetta_compile(qasm)
    return _build_from_ir(ir, QuantumCircuit, QuantumRegister, ClassicalRegister, Parameter)


def _build_from_ir(
    ir: Dict[str, Any],
    QuantumCircuit,
    QuantumRegister,
    ClassicalRegister,
    Parameter,
) -> "qiskit.QuantumCircuit":
    """Rebuilds a ``QuantumCircuit`` from a rustsetta IR dict.

    Steps: (1) hydrate named ``QuantumRegister``/``ClassicalRegister`` layouts,
    (2) bind ``input`` parameters to qiskit ``Parameter`` objects, (3) set the global
    phase, (4) emit each instruction via :func:`_emit_instruction`. The qiskit classes
    are passed in (rather than imported) so this stays import-light and testable.
    """
    # 1. Hydrate named quantum / classical registers.
    qregs = [QuantumRegister(r["len"], r["name"]) for r in ir["qregs"]]
    cregs = [ClassicalRegister(r["len"], r["name"]) for r in ir["cregs"]]
    qc = QuantumCircuit(*qregs, *cregs)

    # 2. Map input parameters to qiskit Parameter objects.
    params: Dict[str, Any] = {}
    for p in ir["input_params"]:
        params[p["name"]] = Parameter(p["name"])

    # 3. Resolve global phase.
    phase = _param_expr_to_qiskit(ir["global_phase"], params, Parameter)
    if phase is not None:
        qc.global_phase = phase

    # 4. Emit instructions.
    for instr in ir["instructions"]:
        _emit_instruction(qc, instr, params, Parameter)

    return qc


def _param_expr_to_qiskit(expr: Dict[str, Any], params: Dict[str, Any], Parameter):
    """Converts a rustsetta ParamExpr dict to a qiskit ParameterExpression or float.

    The IR dict schema (produced by ``rustsetta._native``) uses:
    ``{"kind": "const", "value": f}``, ``{"kind": "symbol", "name": s}``,
    ``{"kind": "neg", "expr": e}``, ``{"kind": "add"|"sub"|"mul"|"div", "left": e, "right": e}``,
    ``{"kind": "pow", "base": e, "exp": e}``.
    """
    kind = expr["kind"]
    if kind == "const":
        return expr["value"]
    if kind == "symbol":
        return params.get(expr["name"], Parameter(expr["name"]))
    if kind == "neg":
        return -_param_expr_to_qiskit(expr["expr"], params, Parameter)
    if kind == "add":
        return _param_expr_to_qiskit(expr["left"], params, Parameter) + _param_expr_to_qiskit(
            expr["right"], params, Parameter
        )
    if kind == "sub":
        return _param_expr_to_qiskit(expr["left"], params, Parameter) - _param_expr_to_qiskit(
            expr["right"], params, Parameter
        )
    if kind == "mul":
        return _param_expr_to_qiskit(expr["left"], params, Parameter) * _param_expr_to_qiskit(
            expr["right"], params, Parameter
        )
    if kind == "div":
        return _param_expr_to_qiskit(expr["left"], params, Parameter) / _param_expr_to_qiskit(
            expr["right"], params, Parameter
        )
    if kind == "pow":
        return _param_expr_to_qiskit(expr["base"], params, Parameter) ** _param_expr_to_qiskit(
            expr["exp"], params, Parameter
        )
    raise ValueError(f"unsupported ParamExpr kind: {kind}")


def _emit_instruction(qc, instr: Dict[str, Any], params: Dict[str, Any], Parameter) -> None:
    """Emits a single IR instruction into the ``QuantumCircuit``.

    Dispatches on ``instr["op"]``: ``gate`` → :func:`_emit_gate`; ``measure``/``reset``
    → ``qc.measure``/``qc.reset`` (a measurement with no classical target is routed to a
    throwaway ``_discard`` register); ``barrier`` → ``qc.barrier``; ``delay`` →
    `qc.delay`; `if_else` → :func:`_emit_if_else`. Raises ``QasmError`` for
    unsupported IR constructs (``while``, ``switch``, OpenPulse calibrations) and
    ``ValueError`` for unknown ops.
    """
    op = instr["op"]

    if op == "gate":
        _emit_gate(qc, instr, params, Parameter)
    elif op == "measure":
        qubit = _resolve_qubit(qc, instr["qubit"])
        if instr["clbit"] is not None:
            clbit = _resolve_clbit(qc, instr["clbit"])
            qc.measure(qubit, clbit)
        else:
            qc.measure(qubit, qc.add_register(ClassicalRegister(1, "_discard"))[0])
    elif op == "reset":
        qc.reset(_resolve_qubit(qc, instr["qubit"]))
    elif op == "barrier":
        qubits = [_resolve_qubit(qc, q) for q in instr["qubits"]]
        qc.barrier(*qubits)
    elif op == "delay":
        # Qiskit represents delay via QuantumCircuit.delay; symbolic durations cannot be
        # expressed as a concrete qiskit delay, so they are rejected rather than silently
        # emitted as a zero-length delay.
        from . import QasmError

        qubits = [_resolve_qubit(qc, q) for q in instr["qubits"]]
        duration = instr["duration"]
        if duration["kind"] != "const":
            raise QasmError(
                "symbolic delay cannot be emitted to Qiskit (only constant durations are supported)"
            )
        dt_value = duration["value"]
        qc.delay(int(dt_value), *qubits, unit=instr["unit"] if instr["unit"] != "dt" else "dt")
    elif op == "if_else":
        _emit_if_else(qc, instr, params, Parameter)
    elif op in ("defcalgrammar", "calblock", "pulse_defcal"):
        from . import QasmError

        raise QasmError(
            f"'{op}' is not supported by the Qiskit builder: "
            "OpenPulse/calibration constructs require a pulse-capable backend"
        )
    elif op in ("while", "switch"):
        from . import QasmError

        raise QasmError(
            f"'{op}' control flow is not representable in the Qiskit builder "
            "(dynamic classical control flow requires runtime evaluation)"
        )
    else:
        raise ValueError(f"unsupported instruction op: {op}")


def _emit_gate(qc, instr: Dict[str, Any], params: Dict[str, Any], Parameter) -> None:
    """Emits a gate instruction, applying modifiers and controls.

    The IR lays out ``qubits`` as ``controls + targets`` (the first ``len(controls)``
    entries are control wires). Builds the base gate via :func:`_make_gate`, wraps it in
    a ``ctrl_state``-aware ``ControlledGate`` when controls are present, then applies
    ``adjoint`` (``.inverse()``) and a constant ``power`` (``.power(k)``).
    """
    name = instr["name"]
    qubits = [_resolve_qubit(qc, q) for q in instr["qubits"]]
    n_controls = len(instr["controls"])
    control_qubits = qubits[:n_controls]
    target_qubits = qubits[n_controls:]

    gate_params = [_param_expr_to_qiskit(p, params, Parameter) for p in instr["params"]]

    # Resolve the base gate instruction.
    base = _make_gate(qc, name, gate_params, target_qubits, Parameter)

    # Apply controls via ctrl_state-aware ControlledGate wrapping.
    if n_controls > 0:
        base = _apply_controls(base, control_qubits, instr["controls"], Parameter)

    # Apply adjoint and power modifiers.
    if instr.get("adjoint"):
        base = base.inverse()
    power = instr.get("power")
    if power is not None:
        if power["kind"] != "const":
            from . import QasmError

            raise QasmError(
                "symbolic power modifier cannot be emitted to Qiskit (only constant powers are supported)"
            )
        if power["value"] != 1.0:
            base = base.power(power["value"])

    qc.append(base, control_qubits + target_qubits)


def _make_gate(qc, name: str, gate_params: List[Any], target_qubits, Parameter):
    """Constructs the base (un-controlled) gate instruction for an OpenQASM gate name.

    Maps standard gate names to ``qiskit.circuit.library`` gate classes; unknown names
    fall back to invoking the corresponding ``QuantumCircuit`` method on a scratch
    circuit and extracting the resulting operation. Raises ``ValueError`` for names that
    resolve to nothing.
    """
    from qiskit.circuit.library import (
        RXGate, RYGate, RZGate, PhaseGate, UGate, XGate, YGate, ZGate,
        HGate, SGate, SdgGate, TGate, TdgGate, SXGate, SXdgGate, IGate,
        CXGate, CYGate, CZGate, CHGate, SwapGate, iSwapGate, CCXGate, CSwapGate,
    )

    single = target_qubits[0] if len(target_qubits) == 1 else None

    if name in ("rx",):
        return RXGate(*gate_params)
    if name in ("ry",):
        return RYGate(*gate_params)
    if name in ("rz",):
        return RZGate(*gate_params)
    if name in ("p", "u1"):
        return PhaseGate(*gate_params)
    if name in ("u", "u3"):
        return UGate(*gate_params)
    if name == "u2":
        return UGate(3.141592653589793 / 2, gate_params[0], gate_params[1])
    if name in ("x",):
        return XGate()
    if name in ("y",):
        return YGate()
    if name in ("z",):
        return ZGate()
    if name in ("h",):
        return HGate()
    if name in ("s",):
        return SGate()
    if name in ("sdg",):
        return SdgGate()
    if name in ("t",):
        return TGate()
    if name in ("tdg",):
        return TdgGate()
    if name in ("sx",):
        return SXGate()
    if name in ("sxdg",):
        return SXdgGate()
    if name in ("id",):
        return IGate()
    if name in ("cx", "CX"):
        return CXGate()
    if name in ("cy",):
        return CYGate()
    if name in ("cz",):
        return CZGate()
    if name in ("ch",):
        return CHGate()
    if name in ("swap",):
        return SwapGate()
    if name in ("iswap",):
        return iSwapGate()
    if name in ("ccx",):
        return CCXGate()
    if name in ("cswap",):
        return CSwapGate()

    # Fallback: generic gate by name via QuantumCircuit's gate factory.
    method = getattr(qc, _DIRECT_GATES.get(name, name), None)
    if method is not None and callable(method):
        # Build a temporary instruction by invoking the bound gate method on a scratch circuit.
        from qiskit import QuantumCircuit as _QC

        scratch = _QC(len(target_qubits))
        getattr(scratch, name)(*gate_params, *target_qubits)
        if scratch.data:
            return scratch.data[0].operation
    raise ValueError(f"unsupported gate name: {name}")


def _apply_controls(base, control_qubits, controls: List[str], Parameter):
    """Wraps a base gate in a ``ctrl_state``-aware ``ControlledGate``.

    ``controls`` is the IR's polarity list (``"pos"``/``"neg"`` per control wire). A
    set bit in ``ctrl_state`` means the corresponding control is positive (|1>); a clear
    bit means negative (|0>), matching OpenQASM ``ctrl @`` / ``negctrl @``.
    """
    from qiskit.circuit import ControlledGate

    n = len(control_qubits)
    # ctrl_state bitmask: bit i set means control i is positive (|1>); clear means negative.
    ctrl_state = 0
    for i, pol in enumerate(controls):
        if pol == "pos":
            ctrl_state |= 1 << i
    return ControlledGate(
        base.name,
        base.num_qubits + n,
        list(base.params),
        ctrl_state=ctrl_state,
        base_gate=base,
    )


def _resolve_creg(qc, reg_name: str, cond: Dict[str, Any]):
    """Looks up a named ClassicalRegister on ``qc``, raising QasmError if missing."""
    from . import QasmError

    reg = next((r for r in qc.cregs if r.name == reg_name), None)
    if reg is None:
        raise QasmError(
            f"if/else references unknown classical register '{reg_name}' (condition {cond})"
        )
    return reg


def _condition_to_expr(qc, cond: Dict[str, Any]):
    """Lowers an IR ClassicalCondition dict into a Qiskit classical ``expr.Expr``."""
    from qiskit.circuit.classical import expr

    from . import QasmError

    kind = cond["kind"]
    if kind == "bit_eq":
        lifted = expr.lift(_resolve_clbit(qc, cond["clbit"]))
        return lifted if cond["expected"] else expr.logic_not(lifted)
    if kind == "reg_eq":
        reg = _resolve_creg(qc, cond["reg_name"], cond)
        return expr.equal(expr.lift(reg), int(cond["expected"]))
    if kind == "not":
        return expr.logic_not(_condition_to_expr(qc, cond["cond"]))
    if kind == "and":
        left, right = cond["conds"]
        return expr.logic_and(_condition_to_expr(qc, left), _condition_to_expr(qc, right))
    if kind == "or":
        left, right = cond["conds"]
        return expr.logic_or(_condition_to_expr(qc, left), _condition_to_expr(qc, right))
    raise QasmError(
        f"unsupported if/else condition kind '{kind}' in Qiskit builder "
        "(only bit_eq, reg_eq, not, and, and or are supported)"
    )


def _emit_if_else(qc, instr: Dict[str, Any], params: Dict[str, Any], Parameter) -> None:
    """Emits an IfElse instruction as a qiskit ``IfElseOp`` with classical controls.

    Builds the ``then``/``else`` bodies as sub-circuits (:func:`_build_body`), resolves
    the IR condition to either a tuple condition (``(clbit, expected)`` /
    ``(register, expected)``) or a Qiskit classical ``expr.Expr`` (for ``not``/``and``/
    ``or`` trees), and appends the conditional op. Construction failures propagate as
    :class:`~rustsetta.QasmError` rather than silently running both bodies.
    """
    from qiskit.circuit import IfElseOp

    from . import QasmError

    cond = instr["condition"]
    # Build then/else bodies as sub-circuits.
    then_qc = _build_body(qc, instr["then_body"], params, Parameter)
    else_qc = _build_body(qc, instr["else_body"], params, Parameter) if instr["else_body"] else None

    kind = cond["kind"]
    if kind == "bit_eq":
        clbit = _resolve_clbit(qc, cond["clbit"])
        qiskit_cond = (clbit, 1 if cond["expected"] else 0)
    elif kind == "reg_eq":
        reg = _resolve_creg(qc, cond["reg_name"], cond)
        qiskit_cond = (reg, cond["expected"])
    elif kind in ("not", "and", "or"):
        qiskit_cond = _condition_to_expr(qc, cond)
    else:
        raise QasmError(
            f"unsupported if/else condition kind '{kind}' in Qiskit builder "
            "(only bit_eq, reg_eq, not, and, and or are supported)"
        )

    try:
        op = IfElseOp(qiskit_cond, then_qc, else_qc)
        qc.append(op, qc.qubits, qc.clbits)
    except Exception as e:
        raise QasmError(
            f"failed to construct if/else instruction for condition {cond}: {e}"
        ) from e


def _build_body(qc, body: List[Dict[str, Any]], params: Dict[str, Any], Parameter):
    """Builds a sub-QuantumCircuit for an IfElse branch preserving register names."""
    from qiskit import QuantumCircuit

    if qc.qregs or qc.cregs:
        sub = QuantumCircuit(*qc.qregs, *qc.cregs)
        # Preserve any unnamed wires if present alongside named registers.
        if len(sub.qubits) != len(qc.qubits) or len(sub.clbits) != len(qc.clbits):
            sub = QuantumCircuit(len(qc.qubits), len(qc.clbits))
    else:
        sub = QuantumCircuit(len(qc.qubits), len(qc.clbits))
    for instr in body:
        _emit_instruction(sub, instr, params, Parameter)
    return sub


def _resolve_qubit(qc, qubit_id: int):
    """Resolves a global qubit id to a qiskit Qubit."""
    return qc.qubits[qubit_id]


def _resolve_clbit(qc, clbit_id: int):
    """Resolves a global clbit id to a qiskit Clbit."""
    return qc.clbits[clbit_id]
