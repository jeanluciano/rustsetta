// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[4] a;
qubit[4] b;
cx a, b;
