// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
bit c;
c = measure q[0];
while (c == 0) {
    h q[0];
    c = measure q[0];
}
