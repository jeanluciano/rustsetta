// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
rx(pi) q[0];
ry(tau / 2) q[0];
rz(euler) q[0];
rx(π / 2) q[0];
