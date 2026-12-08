"""rustsetta: Pure-Rust OpenQASM 3.0 parser, pre-flight linter, and IR bridge.

Public API:
    lint(qasm, basis_gates=None)          -> LintReport (dict)
    compile(qasm)                         -> circuit IR dict
    to_cirq_json(qasm)                    -> Cirq native JSON string
    build_cirq_circuit(qasm)              -> cirq.Circuit
    build_qiskit_circuit(qasm)            -> qiskit.QuantumCircuit

The heavy lifting (lexing, parsing, semantic lowering, modifier algebra, qubit-linearity
validation, and Cirq JSON emission) lives in the Rust core (`rustsetta._native`). The
framework builders in ``cirq_builder`` / ``qiskit_builder`` are lazy-imported so that
 neither ``cirq`` nor ``qiskit`` is required unless you actually call them.
"""

from __future__ import annotations

from typing import Any, Dict, List, Optional

from . import _native


__all__ = [
    "lint",
    "compile",
    "compile_ir",
    "to_cirq_json",
    "to_stim",
    "lint_neutral_atom",
    "build_cirq_circuit",
    "build_qiskit_circuit",
    "QasmError",
]

__version__ = "0.1.0"


class QasmError(ValueError):
    """Raised when OpenQASM 3.0 source fails to compile or emit."""


def lint(
    qasm: str,
    basis_gates: Optional[List[str]] = None,
) -> Dict[str, Any]:
    """Run static pre-flight analysis on OpenQASM 3.0 source.

    Args:
        qasm: OpenQASM 3.0 source text.
        basis_gates: Optional target hardware basis-gate set; gates outside it raise W001.

    Returns:
        A dict with ``diagnostics`` (list of per-diagnostic dicts with ``code``,
        ``severity``, ``message``, ``line``, ``col``, ``hint``), ``rendered``
        (caret-annotated multi-line string), and ``has_errors`` (bool).
    """
    return _native.lint(qasm, basis_gates)


def compile(qasm: str) -> Dict[str, Any]:
    """Lower OpenQASM 3.0 source to a serializable circuit IR dictionary.

    Raises:
        QasmError: If compilation fails (syntax, linearity, bounds, resource limits).
    """
    try:
        return _native.compile(qasm).to_dict()
    except ValueError as e:
        raise QasmError(str(e)) from e


def to_cirq_json(qasm: str) -> str:
    """Lower OpenQASM 3.0 source and emit Cirq native JSON in one step.

    Raises:
        QasmError: If compilation or Cirq emission fails.
    """
    try:
        return _native.to_cirq_json(qasm)
    except ValueError as e:
        raise QasmError(str(e)) from e

def compile_ir(qasm: str):
    """Lower OpenQASM 3.0 source to a [`_native.CircuitIr`] wrapper with method access.

    Returns a [`_native.CircuitIr`] object that exposes `.to_dict()`, `.to_stim()`,
    and `.lint_neutral_atom()` methods.

    Raises:
        QasmError: If compilation fails.
    """
    try:
        return _native.compile(qasm)
    except ValueError as e:
        raise QasmError(str(e)) from e


def to_stim(qasm: str, allow_non_clifford_toffoli: bool = False) -> str:
    """Lower OpenQASM 3.0 source and emit a Stim ASCII circuit string.

    Args:
        qasm: OpenQASM 3.0 source text.
        allow_non_clifford_toffoli: Reserved for future Toffoli decomposer (currently unused).

    Returns:
        Stim ASCII circuit text suitable for `stim.Circuit(text)`.

    Raises:
        QasmError: If compilation or Stim emission fails (non-Clifford gates,
            symbolic parameters, or classical branching).
    """
    try:
        return compile_ir(qasm).to_stim(allow_non_clifford_toffoli)
    except ValueError as e:
        raise QasmError(str(e)) from e


def lint_neutral_atom(
    qasm: str,
    atom_positions: List[tuple],
    blockade_radius_um: float,
    max_idle_ns: float,
) -> List[Dict[str, Any]]:
    """Lint a circuit against neutral-atom hardware constraints.

    Args:
        qasm: OpenQASM 3.0 source text.
        atom_positions: List of (x, y) positions in micrometers, indexed by qubit ID.
        blockade_radius_um: Maximum allowed distance between entangled atoms (Rydberg blockade radius) in µm.
        max_idle_ns: Maximum allowed idle time per qubit in nanoseconds (T2* budget).

    Returns:
        List of diagnostic dicts with `code`, `severity`, `message`, `line`, `col`, `hint`.

    Raises:
        QasmError: If compilation fails.
    """
    return compile_ir(qasm).lint_neutral_atom(
        atom_positions, blockade_radius_um, max_idle_ns
    )


def build_cirq_circuit(qasm: str):
    """Build a ``cirq.Circuit`` from OpenQASM 3.0 source.

    Requires ``cirq-core`` to be installed.
    """
    from .cirq_builder import build_cirq_circuit as _build

    return _build(qasm)


def build_qiskit_circuit(qasm: str):
    """Build a ``qiskit.QuantumCircuit`` from OpenQASM 3.0 source.

    Requires ``qiskit`` to be installed.
    """
    from .qiskit_builder import build_qiskit_circuit as _build

    return _build(qasm)
