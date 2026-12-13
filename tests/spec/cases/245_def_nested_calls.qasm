// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
def f(qubit q) { h q; }
def g(qubit q) { f(q); }
qubit[1] q;
g(q[0]);
