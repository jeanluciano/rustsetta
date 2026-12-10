// expect: rustsetta-only
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
bit n;
n = measure q[0];
for int i in [0:n] {
    h q[0];
}