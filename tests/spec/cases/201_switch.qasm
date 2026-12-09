// expect: rustsetta-only
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
bit[2] c;
c = measure q[0];
switch (c) {
    case 0 { h q[0]; }
    default { x q[0]; }
}
