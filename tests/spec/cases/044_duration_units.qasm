// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
delay[1ns] q[0];
delay[1us] q[0];
delay[1µs] q[0];
delay[1ms] q[0];
delay[1s] q[0];
