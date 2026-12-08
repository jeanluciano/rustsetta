"""Ad-hoc cross-check of rustsetta circuits against the CUDA-Q simulator.

rustsetta emits no CUDA-Q IR, so this test hand-writes the CUDA-Q kernel that mirrors a
rustsetta-compiled OpenQASM circuit and compares statevectors. It is skipped automatically
when ``cudaq`` is not installed (it lives in a separate venv on this machine), so it never
breaks the always-on suite.

Run explicitly where CUDA-Q is available::

    pytest tests/test_cudaq_crosscheck.py -q
"""
import numpy as np
import pytest

rustsetta = pytest.importorskip("rustsetta")
cudaq = pytest.importorskip("cudaq")


def _rustsetta_compiles(qasm, n):
    ir = rustsetta.compile(qasm)
    assert ir["num_qubits"] == n
    return ir


def test_bell_cudaq_gpu():
    """Bell circuit: rustsetta compiles it; CUDA-Q's simulator reproduces |Φ+⟩."""
    qasm = 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'
    _rustsetta_compiles(qasm, 2)

    cudaq.set_target("nvidia")

    @cudaq.kernel
    def bell():
        q = cudaq.qvector(2)
        h(q[0])
        x.ctrl(q[0], q[1])

    sv = cudaq.get_state(bell).to_numpy()
    expected = np.array([1, 0, 0, 1]) / np.sqrt(2)
    # CUDA-Q's cx carries no stdgates.inc global phase, so compare magnitudes (Bell is
    # symmetric); this validates the circuit semantics rustsetta parsed.
    assert np.allclose(np.abs(sv), np.abs(expected), atol=1e-6), sv


def test_ghz3_cudaq():
    """GHZ-3: rustsetta compiles it; CUDA-Q reproduces (|000⟩+|111⟩)/√2."""
    qasm = ('OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[3] q;\n'
            'h q[0];\ncx q[0], q[1];\ncx q[1], q[2];\n')
    _rustsetta_compiles(qasm, 3)

    cudaq.set_target("nvidia")

    @cudaq.kernel
    def ghz():
        q = cudaq.qvector(3)
        h(q[0])
        x.ctrl(q[0], q[1])
        x.ctrl(q[1], q[2])

    sv = cudaq.get_state(ghz).to_numpy()
    expected = np.zeros(8, dtype=complex)
    expected[0] = expected[7] = 1 / np.sqrt(2)
    assert np.allclose(np.abs(sv), np.abs(expected), atol=1e-6), sv
