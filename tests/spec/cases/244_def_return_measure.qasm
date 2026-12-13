// expect: parse
OPENQASM 3.0;
def f(qubit q) -> bit { return measure q; }
qubit[1] q;
bit b = f(q[0]);
