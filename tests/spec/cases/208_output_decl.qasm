// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
output float[64] theta;
qubit[1] q;
rx(theta) q[0];
