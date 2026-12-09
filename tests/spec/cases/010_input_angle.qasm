// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
input angle theta;
qubit[1] q;
rz(theta) q[0];
