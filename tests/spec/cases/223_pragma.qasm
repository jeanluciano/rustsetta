// expect: parse
OPENQASM 3.0;
#pragma rustsetta.phase1 test
include "stdgates.inc";
qubit[1] q;
h q[0];
