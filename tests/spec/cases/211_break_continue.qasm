// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[4] q;
for int i in [0:3] {
    if (i == 1) {
        break;
    }
    h q[i];
}
