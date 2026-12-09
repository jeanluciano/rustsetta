// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c = "01";
if (c[0] && c[1]) { x q[0]; }
if (!c[0]) { y q[1]; }