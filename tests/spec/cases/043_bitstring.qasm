// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
bit[4] b = "1010";
qubit[1] q;
h q[0];
