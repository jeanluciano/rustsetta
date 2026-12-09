// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
int x = 1;
x += 2;
qubit[1] q;
h q[0];
