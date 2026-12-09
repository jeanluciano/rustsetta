// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
c = measure q;
if (c[0] && c[1]) { x q[0]; } else { y q[1]; }