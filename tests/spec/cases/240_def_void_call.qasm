// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
def f(qubit q) { h q; }
qubit[1] q;
f(q[0]);
