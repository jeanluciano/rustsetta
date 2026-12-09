// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
const bool t = 1 < 2;
const bool u = 2 <= 2;
const bool v = 3 > 2;
const bool w = 3 >= 3;
const bool x = 1 == 1;
const bool y = 1 != 2;
qubit[1] q;
h q[0];
