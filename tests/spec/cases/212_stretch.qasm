// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
stretch s = 100ns;
qubit[1] q;
h q[0];
