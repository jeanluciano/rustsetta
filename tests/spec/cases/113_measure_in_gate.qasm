// expect: reject
OPENQASM 3.0;
include "stdgates.inc";
gate bad a { measure a; }
qubit[1] q;
bad q[0];
