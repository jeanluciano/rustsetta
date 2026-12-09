// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
reset q;
reset q[0];
