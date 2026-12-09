// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
inv @ s q[0];
inv @ h q[0];
