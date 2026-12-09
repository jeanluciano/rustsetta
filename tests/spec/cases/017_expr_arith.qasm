// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
rx(1 + 2 * 3 - 4 / 2) q[0];
rz((1 + 2) * 3) q[0];
