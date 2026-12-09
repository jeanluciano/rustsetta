// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] a;
qubit[2] b;
let c = a ++ b;
h c[0];
