// expect: rustsetta-only
OPENQASM 3.0;
include "stdgates.inc";
gate loop a { loop a; }
qubit[1] q;
loop q[0];
