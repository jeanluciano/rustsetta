// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
stretch a;
stretch b;
duration d = 2 * a + b / 2 - 10ns;
qubit[1] q;
delay[d] q[0];
