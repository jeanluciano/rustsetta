// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
def apply_elem(readonly array[float[64], #dim=2] m, qubit q) {
    if (sizeof(m, 0) == 2 && sizeof(m, 1) == 2) {
        rz(m[1, 1]) q;
    }
}
def noop_refs(readonly array[int[32], 2] a, mutable array[int[32], 2] b) {}
array[float[64], 2, 2] grid = {{0.1, 0.2}, {0.3, 0.4}};
array[int[32], 2] vals = {1, 2};
qubit[1] q;
apply_elem(grid, q[0]);
noop_refs(vals, vals);
