// expect: rustsetta-only
OPENQASM 3.0;
def f(qubit q) { f(q); }
qubit[1] q;
f(q[0]);
