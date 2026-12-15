// expect: parse
OPENQASM 3.0;
defcalgrammar "openpulse";
cal {
    // pulse frame setup
    frame d0 = newframe($0);
}
defcal x $0 {
    play d0, gaussian(100ns, 0.2, 20ns);
}
x $0;
