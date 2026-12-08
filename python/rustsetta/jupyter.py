"""IPython cell magic for inline OpenQASM 3.0.

Usage in a Jupyter notebook::

    %load_ext rustsetta.jupyter

    %%qasm3
    OPENQASM 3.0;
    include "stdgates.inc";
    qubit[2] q;
    h q[0];
    cx q[0], q[1];

The magic lints the cell, and on success renders the circuit with the requested
backend (``qiskit`` by default, or ``cirq``). Diagnostics are printed with exact
``(line, col)`` caret annotations before any exception is raised.
"""

from __future__ import annotations

from typing import Optional

from . import lint


def _register_magics(shell) -> None:
    """Registers the ``%%qasm3`` / ``%qasm3`` line magic with an IPython shell."""

    def qasm3_magic(line: str, cell: str) -> None:
        """%%qasm3 [--backend=cirq|qiskit] [--show]

        Lints and renders an OpenQASM 3.0 cell.
        """
        backend = "qiskit"
        show = True
        for token in (line or "").split():
            if token.startswith("--backend="):
                backend = token.split("=", 1)[1]
            elif token == "--no-show":
                show = False

        report = lint(cell)
        if report["rendered"]:
            print(report["rendered"])
        if report["has_errors"]:
            raise ValueError("OpenQASM 3.0 cell failed pre-flight validation")

        if not show:
            return

        if backend == "cirq":
            from .cirq_builder import build_cirq_circuit

            print(build_cirq_circuit(cell))
        else:
            from .qiskit_builder import build_qiskit_circuit

            print(build_qiskit_circuit(cell))

    shell.register_magic_function(qasm3_magic, magic_name="qasm3", magic_kind="cell")


def load_ipython_extension(ipython) -> None:
    """IPython extension entry point."""
    _register_magics(ipython)


def unload_ipython_extension(ipython) -> None:  # pragma: no cover
    """IPython extension unload hook (no-op; magics are process-global)."""
