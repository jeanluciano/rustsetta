// expect: parse
OPENQASM 3.0;
#pragma rustsetta.test example
include "stdgates.inc";
qubit[1] q;
h q[0];
