// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
cx q[0], q[1];
CX q[0], q[1];
cy q[0], q[1];
cz q[0], q[1];
ch q[0], q[1];
swap q[0], q[1];
cp(0.5) q[0], q[1];
cphase(0.5) q[0], q[1];
crx(0.5) q[0], q[1];
cry(0.5) q[0], q[1];
crz(0.5) q[0], q[1];
cu(0.5, 0.7, 0.9, 1.1) q[0], q[1];
