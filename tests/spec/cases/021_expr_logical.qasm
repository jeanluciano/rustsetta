// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
const bool a = true && false;
const bool b = true || false;
const bool c = !true;
qubit[1] q;
h q[0];
