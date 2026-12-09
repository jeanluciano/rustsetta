// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
const int n = 4;
qubit[n] q;
h q[0];
