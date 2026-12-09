"""Unitary-exact pinning tests for the virtual ``stdgates.inc``.

These tests are the regression pin for the two stdgates bugs fixed in this change:

* ``crz`` was missing from the virtual include (now defined as ``ctrl @ rz``).
* ``u2``/``u3`` carried the wrong global phase (``gphase(-(φ+λ)/2)`` instead of
  the spec's ``gphase(-(φ+λ+π/2)/2)`` / ``gphase(-(φ+λ+θ)/2)``), so ``u2`` did not
  equal ``u3(π/2, φ, λ)`` and ``u3`` did not equal ``U`` exactly.

Conventions baked into the expected unitaries (verified against rustsetta's Cirq
emitter, ``crates/rustsetta-cirq/src/gates.rs``):

* ``cirq.unitary`` uses a **big-endian** basis: for ``n`` qubits the index is
  ``q_0·2^{n-1} + q_1·2^{n-2} + … + q_{n-1}``, i.e. qubit 0 is the MOST significant.
  rustsetta maps OpenQASM ``q[i]`` to Cirq wire ``i`` (identity), so ``q[0]`` is the MSB.
* stdgates carry baked-in global phases: ``x = e^{-iπ/2} X``, ``h = e^{-iπ/4} U(π/2,0,π)``,
  ``rx(θ) = cos(θ/2) I − i sin(θ/2) X`` (standard RX), ``ry(θ)`` standard RY,
  ``rz(λ) = diag(e^{-iλ/2}, e^{iλ/2})``, ``p(λ) = diag(1, e^{iλ})``,
  ``s = diag(1, i)``, ``t = diag(1, e^{iπ/4})``, ``sx = sqrt(X)``, ``sxdg = sqrt(X)†``,
  ``cz = diag(1,1,1,-1)``, ``swap`` = pure permutation, ``y = e^{-iπ/2} U(π,π/2,π/2)``.
* Comparisons are exact (``atol=1e-9``), not merely equivalent up to global phase.
"""

from __future__ import annotations

import numpy as np
import pytest

cirq = pytest.importorskip("cirq")
rustsetta = pytest.importorskip("rustsetta")

PI = np.pi


def _u(theta: float, phi: float, lam: float) -> np.ndarray:
    """The OpenQASM 3 universal gate ``U(θ, φ, λ)`` unitary."""
    return np.array(
        [
            [np.cos(theta / 2), -np.exp(1j * lam) * np.sin(theta / 2)],
            [np.exp(1j * phi) * np.sin(theta / 2), np.exp(1j * (phi + lam)) * np.cos(theta / 2)],
        ],
        dtype=complex,
    )


def _x() -> np.ndarray:
    # x = e^{-iπ/2} X
    return np.exp(-1j * PI / 2) * np.array([[0, 1], [1, 0]], dtype=complex)


def _y() -> np.ndarray:
    # y = e^{-iπ/2} U(π, π/2, π/2)
    return np.exp(-1j * PI / 2) * _u(PI, PI / 2, PI / 2)


def _h() -> np.ndarray:
    # h = e^{-iπ/4} U(π/2, 0, π)
    return np.exp(-1j * PI / 4) * _u(PI / 2, 0, PI)


def _sqrt_x() -> np.ndarray:
    # sx = sqrt(X) = (I - iX)/sqrt(2)
    return (np.eye(2, dtype=complex) - 1j * np.array([[0, 1], [1, 0]], dtype=complex)) / np.sqrt(2)


def _rx(theta: float) -> np.ndarray:
    # rx(θ) = cos(θ/2) I − i sin(θ/2) X  (standard RX; rustsetta emits XPowGate(θ/π, -0.5))
    return np.array(
        [[np.cos(theta / 2), -1j * np.sin(theta / 2)], [-1j * np.sin(theta / 2), np.cos(theta / 2)]],
        dtype=complex,
    )


def _ry(theta: float) -> np.ndarray:
    # ry(θ) = cos(θ/2) I + sin(θ/2) X? No: standard RY = [[cos, -sin],[sin, cos]]
    return np.array(
        [[np.cos(theta / 2), -np.sin(theta / 2)], [np.sin(theta / 2), np.cos(theta / 2)]],
        dtype=complex,
    )


def _rz(lam: float) -> np.ndarray:
    # rz(λ) = diag(e^{-iλ/2}, e^{iλ/2})
    return np.diag([np.exp(-1j * lam / 2), np.exp(1j * lam / 2)]).astype(complex)


def _p(lam: float) -> np.ndarray:
    # p(λ) = diag(1, e^{iλ})
    return np.diag([1, np.exp(1j * lam)]).astype(complex)


def _s() -> np.ndarray:
    return np.diag([1, 1j]).astype(complex)


def _t() -> np.ndarray:
    return np.diag([1, np.exp(1j * PI / 4)]).astype(complex)


def _unitary(qasm: str) -> np.ndarray:
    return cirq.unitary(rustsetta.build_cirq_circuit(qasm))


def _header(n: int) -> str:
    return f'OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[{n}] q;\n'


def _ctrl_target(block: np.ndarray) -> np.ndarray:
    """Build ctrl @ block with control = q[0] (MSB), target = q[1] (LSB), big-endian |q0 q1>.

    In the big-endian 2-qubit basis index = q0·2 + q1, control q0 = MSB. The controlled
    block acts on the target (q1) when q0 = 1, i.e. on indices 2 and 3.
    """
    m = np.eye(4, dtype=complex)
    m[2:4, 2:4] = block
    return m


# ---------------------------------------------------------------------------
# Single-qubit gates: exact unitary (including baked-in global phase)
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    "gate_call,expected",
    [
        ("h q[0];", _h()),
        ("x q[0];", _x()),
        ("y q[0];", _y()),
        ("z q[0];", np.diag([1, -1]).astype(complex)),
        ("s q[0];", _s()),
        ("sdg q[0];", _s().conj().T),
        ("t q[0];", _t()),
        ("tdg q[0];", _t().conj().T),
        ("sx q[0];", _sqrt_x()),
        ("sxdg q[0];", _sqrt_x().conj().T),
        ("id q[0];", np.eye(2, dtype=complex)),
    ],
)
def test_single_qubit_gate_unitary(gate_call, expected):
    got = _unitary(_header(1) + gate_call)
    assert np.allclose(got, expected, atol=1e-9), gate_call


@pytest.mark.parametrize("theta", [0.5, 1.2, PI / 3])
def test_rx_unitary(theta):
    got = _unitary(_header(1) + f"rx({theta}) q[0];")
    assert np.allclose(got, _rx(theta), atol=1e-9)


@pytest.mark.parametrize("theta", [0.5, 1.2, PI / 3])
def test_ry_unitary(theta):
    got = _unitary(_header(1) + f"ry({theta}) q[0];")
    assert np.allclose(got, _ry(theta), atol=1e-9)


@pytest.mark.parametrize("lam", [0.5, 1.2, PI / 3])
def test_rz_unitary(lam):
    got = _unitary(_header(1) + f"rz({lam}) q[0];")
    assert np.allclose(got, _rz(lam), atol=1e-9)


@pytest.mark.parametrize("lam", [0.5, 1.2, PI / 3])
def test_p_unitary(lam):
    got = _unitary(_header(1) + f"p({lam}) q[0];")
    assert np.allclose(got, _p(lam), atol=1e-9)


@pytest.mark.parametrize("lam", [0.5, 1.2])
def test_u1_unitary(lam):
    # u1(λ) = p(λ) = diag(1, e^{iλ})
    got = _unitary(_header(1) + f"u1({lam}) q[0];")
    assert np.allclose(got, _p(lam), atol=1e-9)


@pytest.mark.parametrize("lam", [0.5, 1.2])
def test_phase_unitary(lam):
    got = _unitary(_header(1) + f"phase({lam}) q[0];")
    assert np.allclose(got, _p(lam), atol=1e-9)


# ---------------------------------------------------------------------------
# u2 / u3: the spec global-phase fix (u2 == u3(π/2,φ,λ), u3 == U exactly)
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("phi,lam", [(0.3, 0.7), (1.1, -0.4), (PI / 4, PI / 3)])
def test_u2_equals_u_half_pi(phi, lam):
    # u2(φ,λ) must equal U(π/2, φ, λ) EXACTLY (spec: u2 ≡ u3(π/2,φ,λ) ≡ U(π/2,φ,λ)).
    got = _unitary(_header(1) + f"u2({phi}, {lam}) q[0];")
    assert np.allclose(got, _u(PI / 2, phi, lam), atol=1e-9), (phi, lam, got)


@pytest.mark.parametrize("th,phi,lam", [(0.5, 0.7, 0.9), (1.3, -0.2, 0.6), (PI / 3, PI / 4, PI / 5)])
def test_u3_equals_u_exact(th, phi, lam):
    # u3(θ,φ,λ) must equal U(θ, φ, λ) EXACTLY (spec: u3 differs from U by e^{-i(θ+φ+λ)/2}).
    got = _unitary(_header(1) + f"u3({th}, {phi}, {lam}) q[0];")
    assert np.allclose(got, _u(th, phi, lam), atol=1e-9), (th, phi, lam, got)


def test_u2_u3_u_consistency():
    # u2(φ,λ) == u3(π/2, φ, λ) == U(π/2,φ,λ), all identical.
    phi, lam = 0.6, 1.0
    u2 = _unitary(_header(1) + f"u2({phi}, {lam}) q[0];")
    u3 = _unitary(_header(1) + f"u3({PI / 2}, {phi}, {lam}) q[0];")
    U = _unitary(_header(1) + f"U({PI / 2}, {phi}, {lam}) q[0];")
    assert np.allclose(u2, u3, atol=1e-9)
    assert np.allclose(u3, U, atol=1e-9)


@pytest.mark.parametrize("th,phi,lam", [(0.5, 0.7, 0.9), (1.3, -0.2, 0.6)])
def test_u_unitary(th, phi, lam):
    got = _unitary(_header(1) + f"U({th}, {phi}, {lam}) q[0];")
    assert np.allclose(got, _u(th, phi, lam), atol=1e-9)


# ---------------------------------------------------------------------------
# crz: the missing-gate fix (ctrl @ rz, exact)
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("theta", [0.5, 1.2, PI / 3])
def test_crz_unitary(theta):
    # crz(θ) q[0], q[1]: q[0]=control (MSB), q[1]=target (LSB). rz = diag(e^{-iθ/2}, e^{iθ/2}).
    expected = _ctrl_target(_rz(theta))
    got = _unitary(_header(2) + f"crz({theta}) q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9), (theta, got, expected)


# ---------------------------------------------------------------------------
# Two-qubit controlled gates: exact unitary under rustsetta's wire convention
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("theta", [0.5, 1.2])
def test_crx_unitary(theta):
    expected = _ctrl_target(_rx(theta))
    got = _unitary(_header(2) + f"crx({theta}) q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9), (theta, got, expected)


@pytest.mark.parametrize("theta", [0.5, 1.2])
def test_cry_unitary(theta):
    expected = _ctrl_target(_ry(theta))
    got = _unitary(_header(2) + f"cry({theta}) q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9), (theta, got, expected)


@pytest.mark.parametrize("lam", [0.5, 1.2])
def test_cp_unitary(lam):
    # cp(λ) = ctrl @ p(λ): p = diag(1, e^{iλ}) on target when control=1.
    expected = _ctrl_target(_p(lam))
    got = _unitary(_header(2) + f"cp({lam}) q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9), (lam, got, expected)


@pytest.mark.parametrize("lam", [0.5, 1.2])
def test_cphase_unitary(lam):
    expected = _ctrl_target(_p(lam))
    got = _unitary(_header(2) + f"cphase({lam}) q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9), (lam, got, expected)


def test_cx_unitary():
    expected = _ctrl_target(_x())
    got = _unitary(_header(2) + "cx q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9)


def test_cy_unitary():
    expected = _ctrl_target(_y())
    got = _unitary(_header(2) + "cy q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9)


def test_cz_unitary():
    # cz = ctrl @ z = diag(1, 1, 1, -1) (z has gs=0, no extra phase)
    expected = np.diag([1, 1, 1, -1]).astype(complex)
    got = _unitary(_header(2) + "cz q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9)


def test_ch_unitary():
    expected = _ctrl_target(_h())
    got = _unitary(_header(2) + "ch q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9)


def test_swap_unitary():
    # swap = pure permutation |01> <-> |10> (the three cx phases cancel).
    expected = np.array([[1, 0, 0, 0], [0, 0, 1, 0], [0, 1, 0, 0], [0, 0, 0, 1]], dtype=complex)
    got = _unitary(_header(2) + "swap q[0], q[1];")
    assert np.allclose(got, expected, atol=1e-9), got


def test_ccx_unitary():
    # ccx = ctrl(2) @ x: controls q[0],q[1] (wires 0,1 = MSB,mid), target q[2] (wire 2 = LSB).
    # Big-endian index = q0·4 + q1·2 + q2. Flip q2 (LSB) when q0==1 and q1==1.
    x_phase = np.exp(-1j * PI / 2)
    expected = np.zeros((8, 8), dtype=complex)
    for q0 in (0, 1):
        for q1 in (0, 1):
            for q2 in (0, 1):
                idx = q0 * 4 + q1 * 2 + q2
                if q0 == 1 and q1 == 1:
                    expected[idx, idx ^ 1] = x_phase
                else:
                    expected[idx, idx] = 1
    got = _unitary(_header(3) + "ccx q[0], q[1], q[2];")
    assert np.allclose(got, expected, atol=1e-9), got


def test_cswap_unitary():
    # cswap q[0], q[1], q[2]: control q[0] (wire 0 = MSB), swap q[1] (wire 1) and q[2] (wire 2 = LSB).
    # Big-endian index = q0·4 + q1·2 + q2. Swap q1,q2 when q0==1.
    expected = np.zeros((8, 8), dtype=complex)
    for q0 in (0, 1):
        for q1 in (0, 1):
            for q2 in (0, 1):
                idx = q0 * 4 + q1 * 2 + q2
                if q0 == 1:
                    expected[idx, q0 * 4 + q2 * 2 + q1] = 1
                else:
                    expected[idx, idx] = 1
    got = _unitary(_header(3) + "cswap q[0], q[1], q[2];")
    assert np.allclose(got, expected, atol=1e-9), got
