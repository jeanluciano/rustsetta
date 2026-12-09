// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
output int x;
output angle y;
h q[0];
