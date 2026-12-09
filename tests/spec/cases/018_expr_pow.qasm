// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
rx(2 ** 3) q[0];
rx(2 ** 3 ** 2) q[0];
