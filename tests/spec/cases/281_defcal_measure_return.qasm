// expect: parse
OPENQASM 3.0;
defcalgrammar "openpulse";
defcal measure $0 -> bit {
    play measure($0), flat_top_gaussian(...);
    return threshold(iq, 1234);
}
defcal reset $0 {
    play drive($0), reset_pulse();
}
