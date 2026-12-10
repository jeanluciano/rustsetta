// expect: rustsetta-only
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
bit[2] c;
c = measure q;
switch (int(c)) {
    case 0 {
        h q[0];
        continue;
    }
    default { x q[0]; }
}