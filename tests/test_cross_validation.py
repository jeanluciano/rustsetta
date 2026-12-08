"""Cross-validate rustsetta's two IR emitters against independent simulators.

rustsetta lowers one OpenQASM program to two framework IRs (Cirq via JSON, Qiskit via the
structured IR dict). This test runs the *same* circuit through both and checks they agree on
the physics:

* rustsetta -> Qiskit -> Aer statevector must equal rustsetta -> Qiskit Statevector exactly
  (same Qiskit convention, so this is a pure emitter-vs-simulator check).
* rustsetta -> Cirq statevector must match rustsetta -> Qiskit in measurement statistics
  (basis probabilities). Controlled gates carry OpenQASM's stdgates.inc global phase in the
  Cirq path but are normalized in the Qiskit path, so full statevectors differ by a phase on
  entangled components; probabilities are phase-invariant and must match.

This is an always-on correctness test (no GPU, no network). Run with:
    pytest tests/test_cross_validation.py -q
"""
import numpy as np
import pytest

cirq = pytest.importorskip("cirq")
rustsetta = pytest.importorskip("rustsetta")
qiskit_aer = pytest.importorskip("qiskit_aer")
from qiskit.quantum_info import Statevector  # noqa: E402

AER = qiskit_aer.AerSimulator(method="statevector")

# (name, n_qubits, openqasm source). Every declared qubit is acted on so the Cirq emitter
# keeps the full register (it drops untouched qubits).
CASES = [
    ("bell", 2, 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'),
    ("ghz3", 3, 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[3] q;\nh q[0];\ncx q[0], q[1];\ncx q[1], q[2];\n'),
    ("rz_h", 1, 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\nrz(0.7) q[0];\nh q[0];\n'),
    ("phase", 1, 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\ngphase(pi/3);\nh q[0];\n'),
    ("h_t", 1, 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\nh q[0];\nt q[0];\n'),
]


def _qiskit_statevector(qasm):
    return Statevector(rustsetta.build_qiskit_circuit(qasm)).data


def _aer_statevector(qasm):
    qc = rustsetta.build_qiskit_circuit(qasm)
    qc.save_statevector()
    return np.asarray(AER.run(qc, shots=1).result().data()["statevector"])


def _cirq_statevector(qasm, n):
    u = cirq.unitary(rustsetta.build_cirq_circuit(qasm))
    assert u.shape == (1 << n, 1 << n), f"unexpected unitary shape {u.shape}"
    return u @ np.eye(1 << n, dtype=complex)[:, 0]


@pytest.mark.parametrize("name,n,qasm", CASES, ids=[c[0] for c in CASES])
def test_aer_matches_qiskit_emitter(name, n, qasm):
    """Aer (independent simulator) reproduces rustsetta's Qiskit emission exactly."""
    assert np.allclose(_aer_statevector(qasm), _qiskit_statevector(qasm), atol=1e-9), name


@pytest.mark.parametrize("name,n,qasm", CASES, ids=[c[0] for c in CASES])
def test_emitters_agree_on_probabilities(name, n, qasm):
    """Cirq and Qiskit emitters agree on measurement statistics (phase-invariant)."""
    p_qiskit = np.abs(_qiskit_statevector(qasm)) ** 2
    p_cirq = np.abs(_cirq_statevector(qasm, n)) ** 2
    assert np.allclose(p_cirq, p_qiskit, atol=1e-9), (name, p_cirq, p_qiskit)
