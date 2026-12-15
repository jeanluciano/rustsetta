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


def test_feedforward_teleportation_agrees_cirq_and_aer():
    """Quantum teleportation with mid-circuit measurement + if/else agrees across Cirq and Aer."""
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[3] q;
        bit[3] c;
        // Prepare |1> on q[0] so teleported q[2] must deterministically measure 1.
        x q[0];
        h q[1];
        cx q[1], q[2];
        cx q[0], q[1];
        h q[0];
        c[0] = measure q[0];
        c[1] = measure q[1];
        if (c[1] == 1) { x q[2]; }
        if (c[0] == 1) { z q[2]; }
        c[2] = measure q[2];
    """
    cirq_circ = rustsetta.build_cirq_circuit(qasm)
    cirq_res = cirq.Simulator().run(cirq_circ, repetitions=50)
    assert np.all(cirq_res.measurements["c[2]"] == 1)

    qc = rustsetta.build_qiskit_circuit(qasm)
    aer_sim = qiskit_aer.AerSimulator()
    counts = aer_sim.run(qc, shots=50).result().get_counts()
    # Qiskit bitstrings are little-endian (c[2] is the leftmost bit).
    assert sum(counts.values()) == 50
    assert all(bits[0] == "1" for bits in counts), f"unexpected Aer teleportation counts: {counts}"


def test_symbolic_parameter_agreement_cirq_and_qiskit():
    """Symbolic input parameters bound after emission produce matching probabilities."""
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        input float[64] theta;
        qubit[2] q;
        rx(theta) q[0];
        cx q[0], q[1];
        rz(theta / 2) q[1];
    """
    theta_val = 0.85

    cirq_circ = cirq.resolve_parameters(rustsetta.build_cirq_circuit(qasm), {"theta": theta_val})
    u_cirq = cirq.unitary(cirq_circ)
    psi_cirq = u_cirq @ np.eye(4, dtype=complex)[:, 0]
    p_cirq = np.abs(psi_cirq) ** 2

    qc = rustsetta.build_qiskit_circuit(qasm).assign_parameters({"theta": theta_val})
    # Reverse Qiskit little-endian qubit ordering to match Cirq's big-endian basis order.
    sv_qiskit = Statevector(qc).data
    p_qiskit = np.abs(sv_qiskit) ** 2
    p_qiskit_be = np.array([p_qiskit[0], p_qiskit[2], p_qiskit[1], p_qiskit[3]])

    assert np.allclose(p_cirq, p_qiskit_be, atol=1e-9), (p_cirq, p_qiskit_be)


@pytest.mark.parametrize(
    "prep,cond,expect_flip",
    [
        ("", "!c[0]", True),
        ("x q[0];", "!c[0]", False),
        ("x q[0]; x q[1];", "c[0] && c[1]", True),
        ("x q[0];", "c[0] && c[1]", False),
        ("x q[1];", "c[0] || c[1]", True),
        ("", "c[0] || c[1]", False),
        ("x q[0];", "!(c[0] && c[1])", True),
        ("x q[0]; x q[1];", "!(c[0] && c[1])", False),
        ("x q[1];", "(c == 2) || c[0]", True),
        ("", "(c == 2) || c[0]", False),
    ],
)
def test_qiskit_compound_conditions_simulate_on_aer(prep, cond, expect_flip):
    """Qiskit IfElseOp with Not/And/Or conditions executes accurately on AerSimulator."""
    qasm = f"""
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[3] q;
        bit[2] c;
        bit[1] out;
        {prep}
        c[0] = measure q[0];
        c[1] = measure q[1];
        if ({cond}) {{ x q[2]; }}
        out[0] = measure q[2];
    """
    qc = rustsetta.build_qiskit_circuit(qasm)
    counts = qiskit_aer.AerSimulator().run(qc, shots=20).result().get_counts()
    expected_out = "1" if expect_flip else "0"
    # Qiskit counts format multiple cregs space-separated: "<out> <c>".
    assert all(bits.split()[0] == expected_out for bits in counts), (prep, cond, counts)


def test_qiskit_nested_if_reg_eq_simulates_on_aer():
    """Nested if/else referencing a named ClassicalRegister executes accurately on Aer."""
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[3] q;
        bit[2] c;
        bit[1] out;
        x q[0];
        x q[1];
        c[0] = measure q[0];
        c[1] = measure q[1];
        if (c[0]) {
            if (c == 3) {
                x q[2];
            }
        }
        out[0] = measure q[2];
    """
    qc = rustsetta.build_qiskit_circuit(qasm)
    counts = qiskit_aer.AerSimulator().run(qc, shots=20).result().get_counts()
    assert all(bits.split()[0] == "1" for bits in counts), counts
