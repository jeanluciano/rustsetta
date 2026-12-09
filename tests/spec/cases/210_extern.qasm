// expect: rustsetta-only
OPENQASM 3.0;
include "stdgates.inc";
extern my_extern(int a) -> int;
qubit[1] q;
h q[0];
