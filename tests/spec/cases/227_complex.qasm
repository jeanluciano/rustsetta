// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
complex z;
complex w = 1.0;
qubit[1] q;
h q[0];