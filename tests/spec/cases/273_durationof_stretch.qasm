// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
stretch s;
duration d = durationof({ delay[10ns] $0; delay[s] $0; });
qubit[1] q;
delay[d] q[0];
