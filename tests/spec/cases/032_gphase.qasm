// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
gphase(pi / 2);
h q[0];
