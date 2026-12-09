// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
def apply_h(qubit q) {
    h q;
}
qubit[1] r;
apply_h(r[0]);
