// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
array[float[64], 4] angles = {0.5, 1.0, 1.5, 2.0};
qubit[2] q;
rz(angles[0]) q[0];
rx(angles[3]) q[1];
