// expect: parse
OPENQASM 3.0;
defcalgrammar "openpulse";
cal {
    /* nested braces and string literal */
    frame f = newframe($0, "cr1");
    { inner_pulse(); }
}
