// expect: parse
OPENQASM 3.0;
def f(int a, qubit q) { }
qubit[1] q;
f(1) q[0];
