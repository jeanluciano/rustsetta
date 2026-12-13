# rustsetta

A fast, zero-`unsafe` **OpenQASM 3.0** compiler front-end, static linter, and quantum IR
bridge — written in pure Rust and exposed to Python via a lightweight `PyO3` extension.

`rustsetta` lexes, parses, semantically lowers, validates, and serializes OpenQASM 3.0
circuits without depending on Qiskit, Cirq, or any parser-generator. The same core powers
a standalone Rust crate family, a dependency-free Python linter, and unitary-exact
exporters for **Cirq**, **Stim**, and **Qiskit**.

- **Version:** 0.1.0 · **License:** MIT · **Rust edition:** 2021 · **Python:** ≥ 3.10
- **Zero mandatory Python runtime dependencies** — `cirq`, `qiskit`, and `stim` are optional
  and lazy-imported only when you call the corresponding builder.

Full parity & coverage detail: [`docs/openqasm3_parity.md`](docs/openqasm3_parity.md) and [`docs/grammar_coverage.md`](docs/grammar_coverage.md).

---

## Quick start

### Rust

```toml
[dependencies]
rustsetta-ir = { git = "https://github.com/jeanluciano/rustsetta" }
```

```rust
use rustsetta_ir::compile_qasm3;

fn main() {
    let ir = match compile_qasm3(r#"
        OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        h q[0];
        cx q[0], q[1];
    "#) {
        Ok(ir) => ir,
        Err(diags) => {
            for d in &diags {
                eprintln!("[{}] {}", d.code, d.message);
            }
            std::process::exit(1);
        }
    };
    println!("{} qubits, {} instructions", ir.num_qubits, ir.instructions.len());
}
```

```python
import rustsetta

# Pre-flight lint (no framework dependencies)
report = rustsetta.lint(open("circuit.qasm").read(), basis_gates=["cx", "rz", "h"])
print(report["rendered"])          # caret-annotated diagnostics
assert not report["has_errors"]

# Build a Cirq circuit (requires cirq-core)
import cirq
circ = rustsetta.build_cirq_circuit(qasm)

# Build a Qiskit circuit (requires qiskit)
qc = rustsetta.build_qiskit_circuit(qasm)

# Emit a Stim circuit for stabilizer sampling (requires stim)
import stim
text = rustsetta.to_stim(qasm)     # Clifford-only
sampler = stim.Circuit(text).compile_sampler()
```

---

## Public Python API

| Function | Returns | Notes |
|---|---|---|
| `lint(qasm, basis_gates=None)` | `{diagnostics, rendered, has_errors}` | Static pre-flight analysis; caret diagnostics. |
| `compile(qasm)` | IR `dict` | Lower to a serializable circuit IR. |
| `compile_ir(qasm)` | `CircuitIr` wrapper | `.to_dict()` / `.to_stim()` / `.lint_neutral_atom()`. |
| `to_cirq_json(qasm)` | Cirq native JSON `str` | For `cirq.read_json(json_text=...)`. |
| `to_stim(qasm, allow_non_clifford_toffoli=False)` | Stim ASCII `str` | Clifford-only; for `stim.Circuit(text)`. |
| `lint_neutral_atom(qasm, atom_positions, blockade_radius_um, max_idle_ns)` | list of diagnostics | Rydberg-blockade + idle-time checks. |
| `build_cirq_circuit(qasm)` | `cirq.Circuit` | Lazy-imports `cirq`. |
| `build_qiskit_circuit(qasm)` | `qiskit.QuantumCircuit` | Lazy-imports `qiskit`. |

Errors raise `rustsetta.QasmError` (a `ValueError` subclass).

### Jupyter magic

```python
%load_ext rustsetta.jupyter

%%qasm3 --backend=cirq
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
h q[0];
cx q[0], q[1];
```

The `%%qasm3` cell magic lints the cell and renders the circuit with the chosen backend
(`qiskit` by default, or `cirq`).

---

## OpenQASM 3.0 support (v0.1)

### Supported

| Category | Constructs |
|---|---|
| **Header & includes** | `OPENQASM 3.0;` / `OPENQASM 3;`, `include "stdgates.inc";` (virtual, in-memory) |
| **Quantum declarations** | `qubit q;`, `qubit[N] q;`, physical qubits `$0`, `$1` (auto-expand width) |
| **Classical & symbolic** | `bit c;`, `bit[N] c;`, `complex z;` / `complex[4] z;`, `const int/float/angle/bool x = ...;`, `input float[64]/angle theta;`, compile-time `array[T, n, ...]` (`readonly`/`mutable`, `#dim=`, nested `{...}` literals, `a[i][j]` / `a[i, j]`, `sizeof`), casts `int(x)`/`uint(x)`/`float(x)`/`angle(x)`/`bool(x)`/`bit(x)`/`complex(x)` |
| **Indexing & aliases** | `q[i]`, `q[a:b]`, `q[a:step:b]`, `q[{0, 2}]`, `q1 ++ q2`, `let alias = ...;` |
| **Expressions** | arithmetic, comparisons, bitwise ops, compound boolean conditions `&&`/`||`/`!`, relational comparisons `<`/`<=`/`>`/`>=` over measured bits, `pi`/`π`, `tau`/`τ`, `euler`/`ℇ`, `sin`/`cos`/`tan`/`asin`/`acos`/`atan`/`exp`/`ln`/`sqrt` |
| **Gates & broadcasts** | stdgates, user-defined `gate name(params) qubits { ... }`, register broadcasting, unknown hardware gates |
| **Subroutines** | `def f(params) -> T { ... }` with scope-isolated inlining, `return expr;` / `return measure q;`, `extern f(types);` declarations (calls pass through as opaque gates, rejected by emitters per policy D8), `quantumCallExpression` (`h q`, `rz(pi/2) q`) |
| **Modifiers & phase** | `inv @`, `pow(k) @`, `ctrl @`, `ctrl(n) @`, `negctrl @`, `negctrl(n) @`, `gphase(theta);` |
| **Non-unitary & timing** | `c = measure q;`, `measure q -> c;`, `reset q;`, `barrier [qubit...];`, `delay[100ns] q;`, `delay[50dt] q;`, `stretch` declarations & linear timing arithmetic (`+`, `-`, scalar `*`/`/`), `duration` arithmetic, `durationof({ ... })` (SI units + symbolic stretches) |
| **Control flow** | compile-time `for <type> i in [a:b]` / `[a:s:b]` / `{...}`, real-time `if (cond) { ... } else { ... }`, `end;`, `nop`, `box { ... }`, `output <type> <name>;`, `#pragma`/`@annotation` directives, `qreg`/`creg` desugaring, `defcal` stubs |
| **Classical runtime** | bit-target const assignment `c[i] = 1;`, measured-bit reads in `if` conditions (`ClbitRead`/`ClbitSliceRead`), `IntCmp` relational conditions, `And`/`Or`/`Not` condition trees |

`while` and `switch` are *grammar-`ir-supported`*: they parse and lower to IR
(`Instruction::While` / `Instruction::Switch`), but every emitter rejects them (see
Deferred below). They are therefore listed under Deferred, not here.

### Deferred (explicit diagnostics)

- Runtime-dependent `while` loops and measurement-bounded `for` loops are *parsed and
  lowered to IR* (`Instruction::While`/`Instruction::Switch`), but the Cirq, Stim, and
  Qiskit emitters reject them with a named error (dynamic classical control flow needs
  runtime evaluation; lands in a later phase). Measurement-bounded `for` range bounds
  report a dedicated `E006`.
- `break`/`continue` statements (recognized; `E006` outside a loop, and inside a loop
  they report `E006` "not representable in the current IR" — they stay deferred)
- `nop`/`box`/`end`/`output`/`defcalgrammar`/`cal`/pulsedecal IR nodes (lower to IR, but the Cirq and Stim emitters reject them with `UnsupportedConstruct`; they are grammar-`ir-supported`, not syntax-deferred)
- Arbitrary runtime classical bit arithmetic
- Full OpenPulse `cal` / `defcalgrammar` waveform lowering (captured as opaque `DefcalStub`)
- OpenQASM 2.0 compatibility mode and `IR -> OpenQASM` pretty-printing (planned v0.2)
- `def` return values used inside larger expressions (`int x = f() + 1;`) — deferred `E006`
- `def` with `creg`/`qreg` arguments — deferred `E006` (compile-time `readonly`/`mutable array[...]` references are supported)
- Runtime array mutation (`a[i] = ...;`, `a = ...;`) — deferred `E006` (arrays are compile-time constants)
- `extern` with quantum arguments — rejected `E006`/`E001` (no quantum ABI in CircuitIr)
- `durationof({ ... })` over hardware-dependent `dt` delays, mixing `dt` and SI units in duration arithmetic, and non-linear `stretch` operations (`a * b`, `1 / a`, `a ** 2`) — rejected `E006`

### Specification parity

A full feature-parity matrix against the [OpenQASM 3.0 language
specification](https://openqasm.com/language/index.html) and the
[official ANTLR grammar](https://openqasm.com/grammar/index.html) — including a
generated grammar-rule coverage table, a reference-parser cross-check corpus, and an
official-examples parity snapshot — lives in [`docs/openqasm3_parity.md`](docs/openqasm3_parity.md).

---

## Development

```bash
# Reproducible toolchain (NixOS)
nix develop

# Or use the system toolchain + a venv
python -m venv .venv && . .venv/bin/activate
pip install maturin cirq-core qiskit stim pytest

# Rust core (no libpython link)
cargo test                       # default-members: syntax + ir + cirq
cargo test --workspace           # everything incl. py + emit-stim

# Python extension + tests
PYO3_PYTHON=.venv/bin/python maturin develop
pytest tests/ -q -m "not notebooks"
python tests/verify_cirq_roundtrip.py
.venv/bin/python tools/gen_coverage.py --check
```

 Notebook chapters under `notebook/` interleave rustsetta examples and are executed as tests with
 nbval: `pip install nbval ipykernel`, then `pytest -m notebooks` (exclude with `-m "not notebooks"`).
 The `notebook/` tree is local/untracked by default, so the harness skips it when absent.

---

## License

MIT — see [`LICENSE`](LICENSE) for details.