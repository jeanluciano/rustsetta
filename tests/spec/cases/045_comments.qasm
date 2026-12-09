// expect: parse
OPENQASM 3.0;
// line comment
/* block
   comment */
include "stdgates.inc";
qubit[1] q;
h q[0]; // trailing
