"""Type stubs for the rustsetta._native PyO3 extension module."""

from typing import Any, Dict, List, Optional

def lint(
    source: str,
    basis_gates: Optional[List[str]] = ...,
) -> Dict[str, Any]:
    """Run static pre-flight analysis on OpenQASM 3.0 source.

    Returns a dict with ``diagnostics``, ``rendered``, and ``has_errors``.
    """
    ...

def lint_with_limits(
    source: str,
    basis_gates: Optional[List[str]] = ...,
    max_qubits: int = ...,
    max_clbits: int = ...,
    max_instructions: int = ...,
    max_loop_iterations: int = ...,
    max_inline_depth: int = ...,
    allow_undeclared_gates: bool = ...,
) -> Dict[str, Any]:
    """Run static lint analysis with custom compile limits."""
    ...

def compile(
    source: str,
    allow_undeclared_gates: bool = ...,
) -> "CircuitIr":
    """Lower OpenQASM 3.0 source to a ``CircuitIr`` wrapper.

    Call ``.to_dict()`` on the result for the legacy dict shape, or use the
    ``.to_stim()`` / ``.lint_neutral_atom()`` methods directly.
    """
    ...

def to_cirq_json(
    source: str,
    allow_undeclared_gates: bool = ...,
) -> str:
    """Lower OpenQASM 3.0 source and emit Cirq native JSON in one step."""

class CircuitIr:
    """Python wrapper around a lowered CircuitIr with method access."""

    def to_dict(self) -> Dict[str, Any]:
        """Returns the circuit IR as a Python dict."""
        ...

    def to_stim(self, allow_non_clifford_toffoli: bool = ...) -> str:
        """Emits the circuit as a Stim ASCII circuit string.

        Raises ValueError if the circuit contains non-Clifford gates, symbolic
        parameters, or classical branching that Stim cannot represent.
        """
        ...

    def lint_neutral_atom(
        self,
        atom_positions: List[tuple],
        blockade_radius_um: float,
        max_idle_ns: float,
    ) -> List[Dict[str, Any]]:
        """Lints the circuit against neutral-atom hardware constraints.

        Returns a list of diagnostic dicts with `code`, `severity`, `message`,
        `line`, `col`, `hint`.
        """
        ...

def compile_ir(source: str) -> CircuitIr:
    """Lower OpenQASM 3.0 source to a CircuitIr wrapper."""
    ...

def to_stim(source: str, allow_non_clifford_toffoli: bool = ...) -> str:
    """Lower OpenQASM 3.0 source and emit a Stim ASCII circuit string."""
    ...

def lint_neutral_atom(
    source: str,
    atom_positions: List[tuple],
    blockade_radius_um: float,
    max_idle_ns: float,
) -> List[Dict[str, Any]]:
    """Lint a circuit against neutral-atom hardware constraints."""
    ...
