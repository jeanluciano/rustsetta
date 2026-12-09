// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
h q[0];
nop q[0], q[1];
