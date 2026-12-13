// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
duration d = durationof({ x $0; delay[10ns] $0; delay[2us] $0; });
qubit[1] q;
delay[d] q[0];
