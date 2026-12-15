"""End-to-end tests for the rustsetta Python package.

Covers: lint diagnostics, IR compilation, Cirq JSON emission, cross-framework
circuit building (Cirq + Qiskit), unitary equivalence, and error paths.
"""

import numpy as np
import pytest

import rustsetta


# ---------------------------------------------------------------------------
# Lint
# ---------------------------------------------------------------------------

def test_lint_clean_circuit_has_no_errors():
    report = rustsetta.lint(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'
    )
    assert not report["has_errors"]


def test_lint_catches_qubit_aliasing():
    report = rustsetta.lint(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nlet a = q[0];\ncx a, q[0];\n'
    )
    assert report["has_errors"]
    codes = [d["code"] for d in report["diagnostics"]]
    assert "E002" in codes


def test_lint_catches_broadcast_mismatch():
    report = rustsetta.lint(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] a;\nqubit[3] b;\ncx a, b;\n'
    )
    assert report["has_errors"]
    codes = [d["code"] for d in report["diagnostics"]]
    assert "E005" in codes


def test_lint_basis_gate_warning():
    report = rustsetta.lint(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\nh q;\n',
        basis_gates=["cx", "rz"],
    )
    codes = [d["code"] for d in report["diagnostics"]]
    assert "W001" in codes


def test_lint_syntax_error():
    report = rustsetta.lint("OPENQASM 3.0;\nqubit[2] q;\nh q[0\n")
    assert report["has_errors"]
    codes = [d["code"] for d in report["diagnostics"]]
    assert "E001" in codes


# ---------------------------------------------------------------------------
# Compile -> IR
# ---------------------------------------------------------------------------

def test_compile_bell_state():
    ir = rustsetta.compile(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'
    )
    assert ir["num_qubits"] == 2
    assert len(ir["instructions"]) == 2
    assert ir["qregs"][0]["name"] == "q"


def test_compile_rejects_negative_index():
    with pytest.raises(rustsetta.QasmError):
        rustsetta.compile(
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[3] q;\nh q[-1];\n'
        )


def test_compile_input_params():
    ir = rustsetta.compile(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\ninput float[64] theta;\nqubit[1] q;\nrz(theta) q;\n'
    )
    assert len(ir["input_params"]) == 1
    assert ir["input_params"][0]["name"] == "theta"


# ---------------------------------------------------------------------------
# Cirq JSON emission
# ---------------------------------------------------------------------------

def test_to_cirq_json_structure():
    import json

    text = rustsetta.to_cirq_json(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'
    )
    parsed = json.loads(text)
    assert parsed["cirq_type"] == "Circuit"
    assert len(parsed["moments"]) == 2


def test_to_cirq_json_rejects_dt():
    with pytest.raises(rustsetta.QasmError):
        rustsetta.to_cirq_json(
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\ndelay[100dt] q;\n'
        )


# ---------------------------------------------------------------------------
# Cirq builder + unitary equivalence
# ---------------------------------------------------------------------------

def _cirq_unitary(qasm):
    import cirq

    circ = rustsetta.build_cirq_circuit(qasm)
    return cirq.unitary(circ)


@pytest.mark.parametrize(
    "qasm,expected",
    [
        (
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\nh q;\n',
            np.array([[1, 1], [1, -1]], dtype=complex) / np.sqrt(2),
        ),
        (
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\nx q;\n',
            np.array([[0, 1], [1, 0]], dtype=complex),
        ),
        (
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\nz q;\n',
            np.array([[1, 0], [0, -1]], dtype=complex),
        ),
        (
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\ncx q[0], q[1];\n',
            # OpenQASM cx = ctrl @ x where x = e^{-iπ/2} X, so the controlled block
            # carries a -i phase (not a global phase: the diagonal stays +1).
            np.array(
                [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 0, -1j], [0, 0, -1j, 0]],
                dtype=complex,
            ),
        ),
    ],
)
def test_cirq_unitary_equivalence(qasm, expected):
    # Compare up to global phase (OpenQASM stdgates carry baked-in phases).
    got = _cirq_unitary(qasm)
    assert _unitaries_equal_up_to_phase(got, expected)


def _unitaries_equal_up_to_phase(a, b, tol=1e-9):
    """True if a == e^{iθ} b for some global phase θ."""
    # Find the first nonzero entry of b to extract the phase.
    idx = np.argmax(np.abs(b.flatten()))
    if abs(b.flatten()[idx]) < tol:
        return np.allclose(a, b, atol=tol)
    phase = a.flatten()[idx] / b.flatten()[idx]
    return np.allclose(a, phase * b, atol=tol)


def test_cirq_bell_statevector():
    import cirq

    circ = rustsetta.build_cirq_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'
    )
    sv = circ.final_state_vector if hasattr(circ, "final_state_vector") else None
    # Use the simulator for the statevector.
    result = cirq.Simulator().simulate(circ)
    state = result.final_state_vector
    # Bell state: |00> and |11> components equal in magnitude.
    assert abs(abs(state[0]) - abs(state[3])) < 1e-9
    assert abs(state[1]) < 1e-9 and abs(state[2]) < 1e-9


# ---------------------------------------------------------------------------
# Qiskit builder
# ---------------------------------------------------------------------------

def test_qiskit_builder_registers():
    qc = rustsetta.build_qiskit_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[1] c;\nh q[0];\nc[0] = measure q[0];\n'
    )
    assert qc.num_qubits == 2
    assert qc.num_clbits == 1
    assert qc.qregs[0].name == "q"
    assert qc.cregs[0].name == "c"


def test_qiskit_builder_symbolic():
    qc = rustsetta.build_qiskit_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\ninput float[64] theta;\nqubit[1] q;\nrz(theta) q;\n'
    )
    param_names = {p.name for p in qc.parameters}
    assert "theta" in param_names


def test_qiskit_builder_modifiers():
    qc = rustsetta.build_qiskit_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\ninv @ h q[0];\npow(2) @ rx(0.6) q[1];\n'
    )
    # Should build without error and contain the gates.
    assert qc.num_qubits == 2
    op_names = {inst.operation.name for inst in qc.data}
    assert len(op_names) >= 2



def test_qiskit_builder_if_else():
    qc = rustsetta.build_qiskit_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\nbit[1] c;\nc = measure q;\nif (c) { x q; } else { y q; }\n'
    )
    # The conditional must be a single if_else instruction, NOT both bodies composed
    # unconditionally (the old lossy fallback ran both).
    top_ops = [inst.operation.name for inst in qc.data]
    assert "if_else" in top_ops
    assert "x" not in top_ops and "y" not in top_ops


def test_qiskit_builder_if_else_register_condition():
    qc = rustsetta.build_qiskit_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[2] c;\nc = measure q;\nif (c == 2) { x q[0]; }\n'
    )
    assert any(inst.operation.name == "if_else" for inst in qc.data)


def test_qiskit_circuit_simulates():
    from qiskit.quantum_info import Statevector

    qc = rustsetta.build_qiskit_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'
    )
    sv = Statevector.from_instruction(qc)
    state = sv.data
    assert abs(abs(state[0]) - abs(state[3])) < 1e-9
    assert abs(state[1]) < 1e-9 and abs(state[2]) < 1e-9


# ---------------------------------------------------------------------------
# Cross-framework consistency
# ---------------------------------------------------------------------------

def test_cirq_and_qiskit_agree_on_bell():
    import cirq
    from qiskit.quantum_info import Statevector

    qasm = 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'

    cirq_circ = rustsetta.build_cirq_circuit(qasm)
    cirq_state = cirq.Simulator().simulate(cirq_circ).final_state_vector

    qc = rustsetta.build_qiskit_circuit(qasm)
    qiskit_state = Statevector.from_instruction(qc).data

    # Both should be Bell states: compare magnitudes (ordering differs: cirq big-endian,
    # qiskit little-endian). Cast to float64 to avoid float32/float64 mismatch.
    cirq_mags = sorted(round(float(abs(x)), 6) for x in cirq_state)
    qiskit_mags = sorted(round(float(abs(x)), 6) for x in qiskit_state)
    assert cirq_mags == qiskit_mags


# ---------------------------------------------------------------------------
# Stim + neutral atom
# ---------------------------------------------------------------------------

def test_to_stim_bell():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        h q[0];
        cx q[0], q[1];
    """
    text = rustsetta.to_stim(qasm)
    assert "H 0" in text
    assert "CX 0 1" in text


def test_to_stim_fuses_mr():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[3] q;
        bit[1] s;
        h q[2];
        s[0] = measure q[2];
        reset q[2];
    """
    text = rustsetta.to_stim(qasm)
    assert "MR 2" in text


def test_to_stim_rejects_toffoli():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[3] q;
        ccx q[0], q[1], q[2];
    """
    with pytest.raises(rustsetta.QasmError):
        rustsetta.to_stim(qasm)
    # The dead allow_non_clifford_toffoli flag was removed cleanly.
    with pytest.raises(TypeError):
        rustsetta.to_stim(qasm, allow_non_clifford_toffoli=True)


def test_to_stim_roundtrips_stim():
    import stim

    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[3] q;
        bit[2] s;
        h q[2];
        cz q[0], q[2];
        cz q[1], q[2];
        h q[2];
        s[0] = measure q[2];
        reset q[2];
    """
    text = rustsetta.to_stim(qasm)
    # Must parse without error.
    c = stim.Circuit(text)
    # Sample a few shots to verify it's executable.
    s = c.compile_sampler().sample(shots=5)
    assert s.shape == (5, 1)


def test_neutral_atom_blockade():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[3] q;
        bit[1] s;
        h q[0];
        cz q[0], q[2];
        s[0] = measure q[0];
    """
    # q[0]=(0,0), q[2]=(5,0): distance 5 µm. With radius 4 µm, this should flag NA001.
    diags = rustsetta.lint_neutral_atom(
        qasm,
        atom_positions=[(0.0, 0.0), (0.0, 0.0), (5.0, 0.0)],
        blockade_radius_um=4.0,
        max_idle_ns=50000.0,
    )
    codes = [d["code"] for d in diags]
    assert "NA001" in codes, f"expected NA001 for 5µm > 4µm radius, got {codes}"


def test_neutral_atom_idle():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        bit[1] s;
        h q[0];
        delay[60000ns] q[1];
        s[0] = measure q[0];
    """
    diags = rustsetta.lint_neutral_atom(
        qasm,
        atom_positions=[(0.0, 0.0), (0.0, 0.0)],
        blockade_radius_um=10.0,
        max_idle_ns=50000.0,
    )
    codes = [d["code"] for d in diags]
    assert "NA002" in codes, f"expected NA002 for 60µs > 50µs budget, got {codes}"


def test_neutral_atom_symbolic_warn():
    qasm = """
        OPENQASM 3.0;
        input float d;
        include "stdgates.inc";
        qubit[1] q;
        delay[d * 1ns] q[0];
    """
    diags = rustsetta.lint_neutral_atom(
        qasm,
        atom_positions=[(0.0, 0.0)],
        blockade_radius_um=10.0,
        max_idle_ns=50000.0,
    )
    assert len(diags) == 1
    assert diags[0]["code"] == "NA002"
    assert "symbolic" in diags[0]["message"]


def test_compile_still_returns_dict():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        h q[0];
        cx q[0], q[1];
    """
    ir = rustsetta.compile(qasm)
    assert isinstance(ir, dict)
    assert ir["num_qubits"] == 2


def test_qiskit_builder_symbolic_expression():
    """Regression: symbolic ParamExpr trees (add/sub/mul/div/neg/pow) must build.

    The IR dict schema uses left/right/expr/base/exp keys; a mismatch here once
    raised KeyError: 'lhs'.
    """
    qc = rustsetta.build_qiskit_circuit(
        """
        OPENQASM 3.0;
        include "stdgates.inc";
        input float[64] theta;
        qubit[1] q;
        rz(theta + 0.5) q;
        rx(theta * 2) q;
        ry(-theta) q;
        """
    )
    param_names = {p.name for p in qc.parameters}
    assert "theta" in param_names


def test_qiskit_builder_delay():
    """Regression: delay instructions carry their duration under the 'duration' key."""
    qc = rustsetta.build_qiskit_circuit(
        """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[1] q;
        delay[100ns] q;
        """
    )
    assert qc.num_qubits == 1
    op_names = {inst.operation.name for inst in qc.data}
    assert "delay" in op_names


def test_circuit_ir_wrapper_methods():
    """compile_ir() returns a CircuitIr wrapper exposing to_dict/to_stim/lint_neutral_atom."""
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        h q[0];
        cx q[0], q[1];
    """
    ir = rustsetta.compile_ir(qasm)
    assert isinstance(ir.to_dict(), dict)
    assert "H 0" in ir.to_stim()
    diags = ir.lint_neutral_atom(
        atom_positions=[(0.0, 0.0), (14.0, 0.0)],
        blockade_radius_um=10.0,
        max_idle_ns=50000.0,
    )
    assert isinstance(diags, list)


# ---------------------------------------------------------------------------
# Phase 2: classical runtime conditions (And/Or/Not/IntCmp)
# ---------------------------------------------------------------------------


def test_cirq_and_condition_conjunction():
    import cirq

    circ = rustsetta.build_cirq_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[2] c;\nc = measure q;\nif (c[0] && c[1]) { x q[0]; }\n'
    )
    ops = [op for moment in circ for op in moment.operations]
    controlled = [op for op in ops if isinstance(op, cirq.ClassicallyControlledOperation)]
    assert len(controlled) == 1
    assert len(controlled[0].classical_controls) == 2


def test_cirq_rejects_or_condition():
    with pytest.raises(rustsetta.QasmError, match="or"):
        rustsetta.to_cirq_json(
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[2] c;\nc = measure q;\nif (c[0] || c[1]) { x q[0]; }\n'
        )


def test_cirq_rejects_intcmp_condition():
    with pytest.raises(rustsetta.QasmError, match="int_cmp"):
        rustsetta.to_cirq_json(
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[2] c;\nc = measure q;\nif (c < 3) { x q[0]; }\n'
        )


def test_qiskit_supports_boolean_conditions_and_rejects_intcmp():
    for cond in ["!c[0]", "c[0] && c[1]", "c[0] || c[1]", "!(c[0] && c[1])", "(c == 2) || c[0]"]:
        qc = rustsetta.build_qiskit_circuit(
            f'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[2] c;\nc = measure q;\nif ({cond}) {{ x q[0]; }}\n'
        )
        assert any(inst.operation.name == "if_else" for inst in qc.data), cond

    # Nested if/else referencing a named classical register must preserve cregs.
    nested = rustsetta.build_qiskit_circuit(
        'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[2] c;\nc = measure q;\n'
        'if (c[0]) { if (c == 3) { x q[1]; } }\n'
    )
    assert any(inst.operation.name == "if_else" for inst in nested.data)

    # Relational IntCmp remains rejected cleanly with QasmError.
    with pytest.raises(rustsetta.QasmError):
        rustsetta.build_qiskit_circuit(
            'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nbit[2] c;\nc = measure q;\nif (c < 3) { x q[0]; }\n'
        )


# ---------------------------------------------------------------------------
# Phase 2: compile-time arrays & ConstVal::Array
# ---------------------------------------------------------------------------


def test_compile_time_arrays_lower_and_emit_to_backends():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        array[float[64], 2, 2] angles = {{pi / 2, pi / 4}, {pi / 8, pi}};
        qubit[2] q;
        rz(angles[0][0]) q[0];
        rx(angles[1, 1]) q[1];
    """
    ir = rustsetta.compile(qasm)
    assert len(ir["instructions"]) == 2
    assert ir["instructions"][0]["name"] == "rz"
    assert ir["instructions"][1]["name"] == "rx"

    circ = rustsetta.build_cirq_circuit(qasm)
    assert len(list(circ.all_operations())) == 2

    qc = rustsetta.build_qiskit_circuit(qasm)
    assert len(qc.data) == 2


def test_output_array_serializes_const_val_array():
    qasm = """
        OPENQASM 3.0;
        array[int[32], 2] a = {1, 2};
        output array[int[32], 2] a;
    """
    ir = rustsetta.compile(qasm)
    assert ir["instructions"] == [
        {
            "op": "output",
            "name": "a",
            "value": {
                "kind": "array",
                "items": [
                    {"kind": "int", "value": 1},
                    {"kind": "int", "value": 2},
                ],
            },
        }
    ]


def test_arrays_example_parses_cleanly_and_defers_on_mutation():
    from pathlib import Path

    src = (Path(__file__).parent / "spec/examples/arrays.qasm").read_text()
    with pytest.raises(rustsetta.QasmError) as exc_info:
        rustsetta.compile(src)
    msg = str(exc_info.value)
    assert "E001" not in msg, f"unexpected syntax error in arrays.qasm: {msg}"
    assert "E006" in msg
    assert "array mutation" in msg


# ---------------------------------------------------------------------------
# Hardware timing: stretch, durationof, and timing expressions
# ---------------------------------------------------------------------------


def test_durationof_si_lowers_and_emits_across_backends():
    qasm = """
        OPENQASM 3.0;
        duration d = durationof({ x $0; delay[10ns] $0; delay[2us] $0; });
        qubit[1] q;
        delay[d] q[0];
    """
    ir = rustsetta.compile(qasm)
    assert ir["num_qubits"] == 1
    assert ir["instructions"] == [
        {
            "op": "delay",
            "duration": {"kind": "const", "value": 2010.0},
            "unit": "ns",
            "qubits": [0],
        }
    ]

    circ = rustsetta.build_cirq_circuit(qasm)
    ops = list(circ.all_operations())
    assert len(ops) == 1
    assert ops[0].gate.duration.total_picos() == 2_010_000

    qc = rustsetta.build_qiskit_circuit(qasm)
    assert len(qc.data) == 1
    assert qc.data[0].operation.name == "delay"

    stim_text = rustsetta.to_stim(qasm)
    assert "TICK" in stim_text


def test_stretch_delays_lower_emit_stim_and_reject_cirq_qiskit():
    qasm = """
        OPENQASM 3.0;
        include "stdgates.inc";
        stretch g;
        qubit[1] q;
        delay[g] q[0];
        delay[2 * g] q[0];
        delay[g / 2] q[0];
    """
    ir = rustsetta.compile(qasm)
    delays = [i for i in ir["instructions"] if i["op"] == "delay"]
    assert len(delays) == 3
    assert delays[0]["duration"] == {"kind": "symbol", "name": "g"}
    assert delays[1]["duration"]["kind"] == "mul"
    assert delays[2]["duration"]["kind"] == "div"

    # Stim emits TICK for delays
    stim_text = rustsetta.to_stim(qasm)
    assert stim_text.count("TICK") == 3

    # Cirq and Qiskit reject symbolic stretch delays cleanly
    with pytest.raises((rustsetta.QasmError, ValueError)):
        rustsetta.to_cirq_json(qasm)
    with pytest.raises(rustsetta.QasmError, match="symbolic delay"):
        rustsetta.build_qiskit_circuit(qasm)


def test_timing_errors_report_e006():
    for qasm in [
        "OPENQASM 3.0; duration d = durationof({ delay[50dt] $0; });",
        "OPENQASM 3.0; stretch a; stretch b; duration d = a * b;",
        "OPENQASM 3.0; stretch a; duration d = 1 / a;",
        "OPENQASM 3.0; stretch a; stretch b = a / 0;",
        "OPENQASM 3.0; qubit[1] q; delay[10dt + 10ns] q[0];",
    ]:
        with pytest.raises(rustsetta.QasmError) as exc_info:
            rustsetta.compile(qasm)
        assert "E006" in str(exc_info.value), f"expected E006 for {qasm!r}, got {exc_info.value}"


def test_alignment_example_compiles_cleanly():
    from pathlib import Path

    src = (Path(__file__).parent / "spec/examples/alignment.qasm").read_text()
    ir = rustsetta.compile(src)
    assert ir["num_qubits"] == 3
    delays = [i for i in ir["instructions"] if i["op"] == "delay"]
    assert len(delays) == 2


# ---------------------------------------------------------------------------
# OpenPulse calibrations: defcalgrammar, cal, and pulse_defcal
# ---------------------------------------------------------------------------


def test_defcal_example_compiles_with_full_metadata():
    from pathlib import Path

    src = (Path(__file__).parent / "spec/examples/defcal.qasm").read_text()
    ir = rustsetta.compile(src)
    assert ir["num_qubits"] == 2
    assert ir["instructions"][0] == {"op": "defcalgrammar", "grammar": "openpulse"}
    defcals = [i for i in ir["instructions"] if i["op"] == "pulse_defcal"]
    assert len(defcals) == 6
    rz_defcal = next(d for d in defcals if d["name"] == "rz")
    assert rz_defcal["params"] == ["angle[20] theta"]
    assert rz_defcal["qubits"] == []
    assert rz_defcal["return_ty"] is None
    meas_defcal = next(d for d in defcals if d["name"] == "measure")
    assert meas_defcal["qubits"] == [0]
    assert meas_defcal["return_ty"] == "bit"
    assert len(meas_defcal["body"]) == 6


def test_t1_example_parses_calibrations_without_syntax_error():
    from pathlib import Path

    src = (Path(__file__).parent / "spec/examples/t1.qasm").read_text()
    with pytest.raises(rustsetta.QasmError) as exc_info:
        rustsetta.compile(src)
    msg = str(exc_info.value)
    assert "E001" not in msg, f"unexpected syntax error in t1.qasm: {msg}"
    assert "c0" in msg


@pytest.mark.parametrize(
    "qasm",
    [
        'OPENQASM 3.0;\ndefcalgrammar "openpulse";\n',
        "OPENQASM 3.0;\ncal { frame f = newframe($0); }\n",
        "OPENQASM 3.0;\ndefcal x $0 { play drive($0), gaussian(...); }\n",
    ],
)
def test_emitters_reject_openpulse_calibrations(qasm):
    with pytest.raises(rustsetta.QasmError, match="pulse-capable backend"):
        rustsetta.to_cirq_json(qasm)
    with pytest.raises(rustsetta.QasmError, match="pulse-capable backend"):
        rustsetta.to_stim(qasm)
    with pytest.raises(rustsetta.QasmError, match="pulse-capable backend"):
        rustsetta.build_qiskit_circuit(qasm)



