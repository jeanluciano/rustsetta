#!/usr/bin/env python3
"""Round-trips rustsetta-cirq emitted JSON through cirq.read_json and verifies
unitaries against OpenQASM reference semantics.

Usage: python3 tests/verify_cirq_roundtrip.py
Requires: the rustsetta-cirq example binary built (cargo build -p rustsetta-cirq --examples),
          and cirq installed in the active Python environment.
"""
import json
import subprocess
import sys
import tempfile
import os

import numpy as np
import cirq

EMIT_BIN = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "target", "debug", "examples", "emit_qasm",
)


def emit(qasm: str) -> dict:
    """Runs the rustsetta emitter and returns the parsed Cirq JSON."""
    with tempfile.NamedTemporaryFile("w", suffix=".qasm", delete=False) as f:
        f.write(qasm)
        path = f.name
    try:
        out = subprocess.run([EMIT_BIN, path], capture_output=True, text=True, check=True)
        return json.loads(out.stdout)
    finally:
        os.unlink(path)


def read_cirq(cirq_json: dict) -> cirq.Circuit:
    return cirq.read_json(json_text=json.dumps(cirq_json))


def unitary_of(circuit: cirq.Circuit) -> np.ndarray:
    return cirq.unitary(circuit)


def check(name: str, got: np.ndarray, expected: np.ndarray, tol: float = 1e-9):
    ok = np.allclose(got, expected, atol=tol)
    status = "PASS" if ok else "FAIL"
    print(f"  [{status}] {name}")
    if not ok:
        print(f"    got:\n{np.round(got, 4)}")
        print(f"    expected:\n{np.round(expected, 4)}")
    return ok


def main() -> int:
    if not os.path.exists(EMIT_BIN):
        print(f"emitter binary not found: {EMIT_BIN}", file=sys.stderr)
        print("Run: cargo build -p rustsetta-cirq --examples", file=sys.stderr)
        return 2

    all_ok = True
    PI = np.pi

    # --- Reference unitaries (OpenQASM semantics with stdgates.inc global phases) ---
    def U(th, ph, lam):
        return np.exp(1j * (ph + lam) / 2) * (
            cirq.unitary(cirq.rz(ph)) @ cirq.unitary(cirq.ry(th)) @ cirq.unitary(cirq.rz(lam))
        )

    print("== Single-qubit gates (unitary exactness incl. global phase) ==")
    cases_1q = {
        "h q;": (np.exp(-1j * PI / 4) * U(PI / 2, 0, PI), 1),
        "x q;": (np.exp(-1j * PI / 2) * U(PI, 0, PI), 1),
        "y q;": (np.exp(-1j * PI / 2) * U(PI, PI / 2, PI / 2), 1),
        "z q;": (np.diag([1, np.exp(1j * PI)]), 1),
        "s q;": (np.diag([1, np.exp(1j * PI / 2)]), 1),
        "sdg q;": (np.diag([1, np.exp(-1j * PI / 2)]), 1),
        "t q;": (np.diag([1, np.exp(1j * PI / 4)]), 1),
        "tdg q;": (np.diag([1, np.exp(-1j * PI / 4)]), 1),
        "sx q;": (cirq.unitary(cirq.XPowGate(exponent=0.5, global_shift=-0.5)), 1),
        "sxdg q;": (cirq.unitary(cirq.XPowGate(exponent=-0.5, global_shift=-0.5)), 1),
        "rx(0.6) q;": (cirq.unitary(cirq.rx(0.6)), 1),
        "ry(0.6) q;": (cirq.unitary(cirq.ry(0.6)), 1),
        "rz(0.6) q;": (cirq.unitary(cirq.rz(0.6)), 1),
        "p(0.6) q;": (np.diag([1, np.exp(1j * 0.6)]), 1),
        "u1(0.6) q;": (np.diag([1, np.exp(1j * 0.6)]), 1),
        "u(0.3,0.7,1.1) q;": (U(0.3, 0.7, 1.1), 1),
        "u2(0.3,0.7) q;": (U(PI / 2, 0.3, 0.7), 1),
        "u3(0.3,0.7,1.1) q;": (U(0.3, 0.7, 1.1), 1),
    }
    for body, (expected, nq) in cases_1q.items():
        qasm = f'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[{nq}] q;\n{body}\n'
        try:
            circ = read_cirq(emit(qasm))
            got = unitary_of(circ)
            all_ok &= check(body.strip(), got, expected)
        except Exception as e:
            print(f"  [FAIL] {body.strip()}: {e}")
            all_ok = False

    print("== Two- and three-qubit gates ==")
    cases_2q = {
        "cx q[0], q[1];": (cirq.unitary(cirq.ControlledGate(cirq.XPowGate(exponent=1, global_shift=-0.5))), 2),
        "cy q[0], q[1];": (cirq.unitary(cirq.ControlledGate(cirq.YPowGate(exponent=1, global_shift=-0.5))), 2),
        "cz q[0], q[1];": (cirq.unitary(cirq.CZPowGate(exponent=1, global_shift=0.0)), 2),
        "ch q[0], q[1];": (cirq.unitary(cirq.ControlledGate(cirq.HPowGate(exponent=1, global_shift=-0.25))), 2),
        "swap q[0], q[1];": (cirq.unitary(cirq.SWAP), 2),
        "iswap q[0], q[1];": (cirq.unitary(cirq.ISWAP), 2),
        "cp(0.6) q[0], q[1];": (cirq.unitary(cirq.ControlledGate(cirq.ZPowGate(exponent=0.6 / PI, global_shift=0.0))), 2),
        "crz(0.6) q[0], q[1];": (cirq.unitary(cirq.ControlledGate(cirq.ZPowGate(exponent=0.6 / PI, global_shift=-0.5))), 2),
        "crx(0.6) q[0], q[1];": (cirq.unitary(cirq.ControlledGate(cirq.XPowGate(exponent=0.6 / PI, global_shift=-0.5))), 2),
        "cry(0.6) q[0], q[1];": (cirq.unitary(cirq.ControlledGate(cirq.YPowGate(exponent=0.6 / PI, global_shift=-0.5))), 2),
        # cu(θ,φ,λ,γ) = p(γ) on control ⊗ I, then ctrl@U(θ,φ,λ) on (control, target).
        "cu(0.5,0.7,0.9,1.1) q[0], q[1];": (
            np.kron(np.diag([1, np.exp(1j * 1.1)]), np.eye(2))
            @ cirq.unitary(cirq.ControlledGate(cirq.MatrixGate(U(0.5, 0.7, 0.9)))),
            2,
        ),
        "ccx q[0], q[1], q[2];": (
            cirq.unitary(
                cirq.ControlledGate(
                    cirq.XPowGate(exponent=1, global_shift=-0.5),
                    control_values=[[1], [1]],
                )
            ),
            3,
        ),
        "cswap q[0], q[1], q[2];": (
            cirq.unitary(cirq.ControlledGate(cirq.SWAP)),
            3,
        ),
    }
    for body, (expected, nq) in cases_2q.items():
        qasm = f'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[{nq}] q;\n{body}\n'
        try:
            circ = read_cirq(emit(qasm))
            got = unitary_of(circ)
            all_ok &= check(body.strip(), got, expected)
        except Exception as e:
            print(f"  [FAIL] {body.strip()}: {e}")
            all_ok = False

    print("== Modifiers: inv, pow, ctrl, negctrl ==")
    mod_cases = {
        "inv @ h q;": (np.conj((np.exp(-1j * PI / 4) * U(PI / 2, 0, PI)).T), 1),
        "inv @ rx(0.6) q;": (np.conj(cirq.unitary(cirq.rx(0.6)).T), 1),
        "pow(2) @ rx(0.6) q;": (cirq.unitary(cirq.rx(1.2)), 1),
        "pow(0.5) @ z q;": (np.diag([1, np.exp(1j * PI / 2)]), 1),
        # OpenQASM ctrl @ x uses stdgates.inc x = XPow(1, gs=-0.5), NOT cirq.CX.
        "ctrl @ x q[0], q[1];": (
            cirq.unitary(cirq.ControlledGate(cirq.XPowGate(exponent=1, global_shift=-0.5))),
            2,
        ),
        "negctrl @ x q[0], q[1];": (
            cirq.unitary(
                cirq.ControlledGate(
                    cirq.XPowGate(exponent=1, global_shift=-0.5), control_values=[[0]]
                )
            ),
            2,
        ),
        "ctrl(2) @ x q[0], q[1], q[2];": (
            cirq.unitary(
                cirq.ControlledGate(
                    cirq.XPowGate(exponent=1, global_shift=-0.5),
                    control_values=[[1], [1]],
                )
            ),
            3,
        ),
        "negctrl(2) @ x q[0], q[1], q[2];": (
            cirq.unitary(
                cirq.ControlledGate(
                    cirq.XPowGate(exponent=1, global_shift=-0.5),
                    control_values=[[0], [0]],
                )
            ),
            3,
        ),
        "ctrl @ negctrl @ x q[0], q[1], q[2];": (
            cirq.unitary(
                cirq.ControlledGate(
                    cirq.XPowGate(exponent=1, global_shift=-0.5),
                    control_values=[[1], [0]],
                )
            ),
            3,
        ),
        "ctrl @ u(0.3, 0.7, 1.1) q[0], q[1];": (
            cirq.unitary(cirq.ControlledGate(cirq.MatrixGate(U(0.3, 0.7, 1.1)))),
            2,
        ),
    }
    for body, (expected, nq) in mod_cases.items():
        qasm = f'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[{nq}] q;\n{body}\n'
        try:
            circ = read_cirq(emit(qasm))
            got = unitary_of(circ)
            all_ok &= check(body.strip(), got, expected)
        except Exception as e:
            print(f"  [FAIL] {body.strip()}: {e}")
            all_ok = False

    print("== Bell state structure (2 moments) ==")
    qasm = 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n'
    try:
        circ = read_cirq(emit(qasm))
        n_moments = len(circ)
        ok = n_moments == 2
        print(f"  [{'PASS' if ok else 'FAIL'}] bell state has 2 moments (got {n_moments})")
        all_ok &= ok
        # Verify the unitary exactly matches the OpenQASM reference: h = e^{-iπ/4}U(π/2,0,π),
        # cx = ctrl @ x where x = e^{-iπ/2}U(π,0,π). The x global phase lands on the controlled
        # block, producing a relative (not global) phase between |00> and |11>.
        got = unitary_of(circ)
        h_ref = np.exp(-1j * PI / 4) * U(PI / 2, 0, PI)
        x_ref = cirq.unitary(cirq.XPowGate(exponent=1, global_shift=-0.5))
        cx_ref = cirq.unitary(cirq.ControlledGate(cirq.XPowGate(exponent=1, global_shift=-0.5)))
        # Full 2-qubit unitary: (I ⊗ h) then cx, in cirq's |q1 q0> ordering (q0 = control).
        # h acts on q0, cx on (q0, q1). Build via cirq to avoid ordering mistakes.
        q0, q1 = cirq.LineQubit.range(2)
        ref_circ = cirq.Circuit(
            cirq.HPowGate(exponent=1, global_shift=-0.25)(q0),
            cirq.ControlledGate(cirq.XPowGate(exponent=1, global_shift=-0.5))(q0, q1),
        )
        ref = cirq.unitary(ref_circ)
        ok = np.allclose(got, ref, atol=1e-9)
        print(f"  [{'PASS' if ok else 'FAIL'}] bell state unitary matches OpenQASM reference")
        all_ok &= ok
    except Exception as e:
        print(f"  [FAIL] bell state: {e}")
        all_ok = False

    print("== Measurement + feedforward (IfElse) ==")
    qasm = '''OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[1] c;
x q[0];
c[0] = measure q[0];
if (c[0] == 1) {
    x q[1];
}
'''
    try:
        circ = read_cirq(emit(qasm))
        # Should have a measurement and a classically controlled op
        has_meas = any(
            isinstance(op.gate, cirq.MeasurementGate)
            for m in circ for op in m.operations
        )
        has_cc = any(
            isinstance(op, cirq.ClassicallyControlledOperation)
            for m in circ for op in m.operations
        )
        ok = has_meas and has_cc
        print(f"  [{'PASS' if ok else 'FAIL'}] measurement + classically controlled op present")
        all_ok &= ok
    except Exception as e:
        print(f"  [FAIL] ifelse: {e}")
        all_ok = False

    print("== Symbolic parameter (rz(theta)) ==")
    qasm = '''OPENQASM 3.0;
include "stdgates.inc";
input float[64] theta;
qubit[1] q;
rz(theta) q;
'''
    try:
        circ = read_cirq(emit(qasm))
        op = list(circ.all_operations())[0]
        import sympy
        theta = sympy.Symbol("theta")
        ok = op.gate.exponent == theta / sympy.pi and op.gate.global_shift == -0.5
        print(f"  [{'PASS' if ok else 'FAIL'}] rz(theta) -> ZPowGate(theta/pi, gs=-0.5), got {op.gate.exponent}")
        all_ok &= ok
    except Exception as e:
        print(f"  [FAIL] symbolic: {e}")
        all_ok = False

    print("== Delay (WaitGate picos) ==")
    qasm = 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\ndelay[100ns] q;\n'
    try:
        circ = read_cirq(emit(qasm))
        op = list(circ.all_operations())[0]
        ok = op.gate.duration.total_picos() == 100_000
        print(f"  [{'PASS' if ok else 'FAIL'}] delay[100ns] -> WaitGate(100000 ps), got {op.gate.duration}")
        all_ok &= ok
    except Exception as e:
        print(f"  [FAIL] delay: {e}")
        all_ok = False

    print("== Global phase ==")
    qasm = 'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[1] q;\ngphase(pi/2);\n'
    try:
        circ = read_cirq(emit(qasm))
        # GlobalPhaseGate with coefficient e^{i pi/2} = i
        ops = [op for m in circ for op in m.operations]
        has_gphase = any(
            isinstance(op.gate, cirq.GlobalPhaseGate) for op in ops if hasattr(op, "gate")
        )
        print(f"  [{'PASS' if has_gphase else 'FAIL'}] gphase(pi/2) -> GlobalPhaseGate")
        all_ok &= has_gphase
    except Exception as e:
        print(f"  [FAIL] gphase: {e}")
        all_ok = False

    print("== Symbolic ctrl @ rx(theta) ==")
    qasm = '''OPENQASM 3.0;
include "stdgates.inc";
input float[64] theta;
qubit[2] q;
ctrl @ rx(theta) q[0], q[1];
'''
    try:
        circ = read_cirq(emit(qasm))
        resolved = cirq.resolve_parameters(circ, {"theta": 0.7})
        got = unitary_of(resolved)
        expected = cirq.unitary(cirq.ControlledGate(cirq.rx(0.7)))
        all_ok &= check("ctrl @ rx(theta=0.7)", got, expected)
    except Exception as e:
        print(f"  [FAIL] symbolic ctrl @ rx: {e}")
        all_ok = False

    print("== IfElse branches, And/Not conditions, and nested IfElse ==")
    sim = cirq.Simulator()
    try:
        # Both branches mutually exclusive: when q[0]=0 -> else flips q[1] (y), when q[0]=1 -> then leaves q[1]=0.
        qasm_else = '''OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
c[0] = measure q[0];
if (c[0] == 1) {
    id q[1];
} else {
    x q[1];
}
c[1] = measure q[1];
'''
        res_else = sim.run(read_cirq(emit(qasm_else)), repetitions=10)
        ok_else = bool(np.all(res_else.measurements["c[1]"] == 1))
        print(f"  [{'PASS' if ok_else else 'FAIL'}] if/else executes else-branch exclusively when c[0]==0")
        all_ok &= ok_else

        # And + Not condition: c[0]==1 && !c[1]
        qasm_and_not = '''OPENQASM 3.0;
include "stdgates.inc";
qubit[3] q;
bit[3] c;
x q[0];
c[0] = measure q[0];
c[1] = measure q[1];
if (c[0] && !c[1]) {
    x q[2];
}
c[2] = measure q[2];
'''
        res_an = sim.run(read_cirq(emit(qasm_and_not)), repetitions=10)
        ok_an = bool(np.all(res_an.measurements["c[2]"] == 1))
        print(f"  [{'PASS' if ok_an else 'FAIL'}] if (c[0] && !c[1]) flips q[2]")
        all_ok &= ok_an

        # Nested IfElse: if (c[0]) { if (c[1]) { x q[2]; } }
        qasm_nested = '''OPENQASM 3.0;
include "stdgates.inc";
qubit[3] q;
bit[3] c;
x q[0];
x q[1];
c[0] = measure q[0];
c[1] = measure q[1];
if (c[0]) {
    if (c[1]) {
        x q[2];
    }
}
c[2] = measure q[2];
'''
        res_nested = sim.run(read_cirq(emit(qasm_nested)), repetitions=10)
        ok_nested = bool(np.all(res_nested.measurements["c[2]"] == 1))
        print(f"  [{'PASS' if ok_nested else 'FAIL'}] nested if/else flips q[2]")
        all_ok &= ok_nested
    except Exception as e:
        print(f"  [FAIL] ifelse conditions/nesting: {e}")
        all_ok = False

    print("== Compile-time def + array + durationof end-to-end ==")
    qasm_combo = '''OPENQASM 3.0;
include "stdgates.inc";
def rot_pair(readonly array[float[64], 2] angs, qubit a) {
    rx(angs[0]) a;
    rz(angs[1]) a;
}
array[float[64], 2] params = {0.5, 0.8};
duration d = durationof({ delay[50ns] $0; });
qubit[1] q;
rot_pair(params, q[0]);
delay[d] q[0];
'''
    try:
        circ = read_cirq(emit(qasm_combo))
        ops = list(circ.all_operations())
        ok_combo = (
            len(ops) == 3
            and isinstance(ops[2].gate, cirq.WaitGate)
            and ops[2].gate.duration.total_picos() == 50_000
        )
        print(f"  [{'PASS' if ok_combo else 'FAIL'}] def + array + durationof -> 3 Cirq ops incl. WaitGate(50ns)")
        all_ok &= ok_combo
    except Exception as e:
        print(f"  [FAIL] def+array+durationof: {e}")
        all_ok = False

    print()
    if all_ok:
        print("ALL CHECKS PASSED")
        return 0
    else:
        print("SOME CHECKS FAILED")
        return 1


if __name__ == "__main__":
    sys.exit(main())
