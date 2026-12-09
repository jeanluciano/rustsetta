// expect: rustsetta-only
OPENQASM 3.0;
include "stdgates.inc";
array[int, 3] a = [1, 2, 3];
qubit[1] q;
h q[0];
