// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
delay[100ns] q;
delay[50dt] q[0];
