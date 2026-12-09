// expect: rustsetta-only
OPENQASM 3.0;
include "nonexistent.inc";
qubit[1] q;
h q[0];
