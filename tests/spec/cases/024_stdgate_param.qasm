// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
rx(0.5) q[0];
ry(0.5) q[0];
rz(0.5) q[0];
p(0.5) q[0];
u1(0.5) q[0];
phase(0.5) q[0];
u2(0.5, 0.7) q[0];
u3(0.5, 0.7, 0.9) q[0];
U(0.5, 0.7, 0.9) q[0];
