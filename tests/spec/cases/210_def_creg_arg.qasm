// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
def f(creg c) { }
qubit[1] q;
f(q[0]);
