// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
negctrl @ x q[0], q[1];
