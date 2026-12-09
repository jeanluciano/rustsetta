// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
box [2] {
    h q[0];
    cx q[0], q[1];
}
