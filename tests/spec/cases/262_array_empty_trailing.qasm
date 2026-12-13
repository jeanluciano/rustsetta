// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
array[int[32], 0] empty = {};
array[int[32], 2] trailing = {1, 2,};
qubit[1] q;
if (sizeof(empty) == 0 && trailing[1] == 2) {
    h q[0];
}
