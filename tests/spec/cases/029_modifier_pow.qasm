// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
pow(0.5) @ x q[0];
pow(2) @ s q[0];
