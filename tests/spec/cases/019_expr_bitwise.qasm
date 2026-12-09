// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
const int a = 5 & 3;
const int b = 5 | 3;
const int c = 5 ^ 3;
const int d = 5 << 1;
const int e = 5 >> 1;
qubit[1] q;
h q[0];
