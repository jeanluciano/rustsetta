"""Cirq circuit builder: wraps ``rustsetta.to_cirq_json`` + ``cirq.read_json``."""

from __future__ import annotations

from typing import TYPE_CHECKING

from . import to_cirq_json

if TYPE_CHECKING:  # pragma: no cover
    import cirq


def build_cirq_circuit(qasm: str) -> "cirq.Circuit":
    """Build a ``cirq.Circuit`` from OpenQASM 3.0 source.

    Lowers the source through the Rust core to Cirq native JSON, then hydrates it
    with ``cirq.read_json``. Measurement-feedforward causality and the O(1) moment
    scheduler are handled in Rust; this function only performs the final JSON decode.

    Args:
        qasm: OpenQASM 3.0 source text.

    Returns:
        A ``cirq.Circuit`` equivalent to the OpenQASM input.

    Raises:
        ImportError: If ``cirq-core`` is not installed.
        rustsetta.QasmError: If compilation or emission fails.
    """
    try:
        import cirq
    except ImportError as e:  # pragma: no cover
        raise ImportError(
            "build_cirq_circuit requires cirq-core. Install with: pip install cirq-core"
        ) from e

    json_text = to_cirq_json(qasm)
    return cirq.read_json(json_text=json_text)
