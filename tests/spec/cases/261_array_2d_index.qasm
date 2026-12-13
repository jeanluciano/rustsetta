// expect: parse
OPENQASM 3.0;
include "stdgates.inc";
array[float[64], 2, 2] grid = {{0.25, 0.5}, {0.75, 1.0}};
array[float[64], 2] row0 = grid[0];
qubit[2] q;
rz(grid[0][1]) q[0];
rx(grid[1, 0]) q[1];
ry(row0[0]) q[0];
