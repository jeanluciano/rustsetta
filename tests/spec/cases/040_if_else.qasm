// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
bit c;
c = measure q[0];
if (c == 1) {
    x q[0];
} else {
    y q[0];
}
