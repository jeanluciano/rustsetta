// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qreg q[2];
creg c[2];
h q[0];
measure q[0] -> c[0];
