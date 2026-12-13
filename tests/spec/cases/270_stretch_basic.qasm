// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
stretch g;
qubit[2] q;
delay[g] q[0];
delay[2 * g] q[0];
delay[g / 2] q[1];
