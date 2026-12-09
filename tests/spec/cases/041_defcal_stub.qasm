// expect: parse
OPENQASM 3.0;
defcal rx(0.5) $0 { }
qubit[1] q;
rx(0.5) $0;
