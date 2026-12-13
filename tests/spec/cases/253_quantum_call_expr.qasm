// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
def f(qubit q) -> bit { h q; return measure q; }
qubit[1] q;
f(q[0]);
