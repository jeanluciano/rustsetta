// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
bit[4] c = "1010";
int x = int(c);
float y = float(3);
bool b = bool(1);
angle a = angle(0.5);
h q[0];