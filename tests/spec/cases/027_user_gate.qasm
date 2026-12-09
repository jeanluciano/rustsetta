// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
gate mygate(a, b) c, d {
    h c;
    cx c, d;
}
qubit[2] q;
mygate(0.5, 0.7) q[0], q[1];
