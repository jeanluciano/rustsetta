// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
c = measure q;
switch (int(c)) {
    case 0 { x q[0]; }
    case 1, 2 { y q[1]; }
    default { z q; }
}