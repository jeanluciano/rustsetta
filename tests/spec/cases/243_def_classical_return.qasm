// expect: parse
OPENQASM 3.0;
def f(int a) -> int { return a + 1; }
int x = f(2);
