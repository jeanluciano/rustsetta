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

---

## Why rustsetta

Multi-framework quantum workflows (e.g. Infleqtion's `client-superstaq`) ingest circuits
along two paths:

1. **Framework-native serialization** — `qiskit-superstaq` serializes `QuantumCircuit` via
   QPY; `cirq-superstaq` serializes `cirq.Circuit` via Cirq's native JSON.
2. **Raw OpenQASM ingestion** — thin clients submit raw OpenQASM strings, deferring syntax
   checking, qubit-linearity checks, and lowering to a cloud API — or forcing local users to
   install heavyweight frameworks (`qiskit` + `qiskit-qasm3-import`) just to lint a string.

`rustsetta` fills the gap by doing **all** lexing, parsing, semantic lowering, static
analysis, and target serialization in pure Rust:

- **Zero-dependency pre-flight validation & linting** — `rustsetta.lint(qasm, basis_gates=...)`
  checks syntax, static qubit linearity (no-cloning), register bounds, broadcast widths, and
  hardware basis-gate compliance in microseconds, with exact `(line, col)` caret diagnostics —
  no Qiskit or Cirq import required.
- **Self-contained Rust frontend** — `rustsetta-syntax` owns its UTF-8 lexer, recursive-descent
  + Pratt expression parser, error recovery, and in-memory virtual `stdgates.inc` resolution.
- **Single-pass target lowering** — emit Cirq native JSON (with an O(1) causal moment scheduler),
  Stim ASCII circuits (for stabilizer threshold sampling), or hydrate a named-register Qiskit
  `QuantumCircuit` with symbolic parameters and `ctrl_state`-aware controlled gates.
- **Neutral-atom hardware linting** — Rydberg-blockade distance and idle-time (T2*) budget
  checks for neutral-atom QPUs (Sqale-like), plus a Stim emitter for qLDPC / syndrome-extraction
  workflows.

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
(`cirq` by default, or `qiskit`).

---

## Workspace architecture

```text
rustsetta/
├── Cargo.toml                      # Workspace root (default-members = pure-Rust core)
├── pyproject.toml                  # Maturin PEP 517 config (abi3-py310, zero hard deps)
├── devenv.nix / flake.nix          # Reproducible NixOS shell (Rust + Python + manylinux libs)
├── crates/
│   ├── rustsetta-syntax/           # Lexer, Pratt/RD parser, SourceMap, virtual stdgates.inc
│   ├── rustsetta-ir/               # Lowerer, modifier algebra, validator, linter,
│   │   └── neutral_atom.rs         #   neutral-atom timing/connectivity lint pass
│   ├── rustsetta-cirq/             # O(1) causal moment scheduler & Cirq JSON serializer
│   ├── rustsetta-emit-stim/        # Clifford CircuitIr -> Stim ASCII emitter
│   └── rustsetta-py/               # PyO3 cdylib extension (rustsetta._native)
├── python/rustsetta/
│   ├── __init__.py                 # Public Python API
│   ├── _native.pyi                 # Static type stubs
│   ├── cirq_builder.py             # cirq.read_json wrapper
│   ├── qiskit_builder.py           # Named-register QuantumCircuit builder
│   └── jupyter.py                  # %%qasm3 IPython cell magic
└── tests/
    ├── test_rustsetta.py           # End-to-end Python, unitary & simulation tests
    └── verify_cirq_roundtrip.py    # 38 unitary checks through real cirq.read_json
```

`Cargo.toml` sets `default-members = ["rustsetta-syntax", "rustsetta-ir", "rustsetta-cirq"]`
so `cargo test` compiles and tests the compiler core in seconds without linking `libpython`,
while `maturin develop` builds `rustsetta-py`.

### Crate dependency graph

```
rustsetta-syntax  ──►  rustsetta-ir  ──┬──►  rustsetta-cirq
   (leaf)              (canonical IR)   ├──►  rustsetta-emit-stim
                                        └──►  rustsetta-py  ──►  python/rustsetta
```

---

## OpenQASM 3.0 support (v0.1)

### Supported

| Category | Constructs |
|---|---|
| **Header & includes** | `OPENQASM 3.0;` / `OPENQASM 3;`, `include "stdgates.inc";` (virtual, in-memory) |
| **Quantum declarations** | `qubit q;`, `qubit[N] q;`, physical qubits `$0`, `$1` (auto-expand width) |
| **Classical & symbolic** | `bit c;`, `bit[N] c;`, `const int/float/angle/bool x = ...;`, `input float[64]/angle theta;` |
| **Indexing & aliases** | `q[i]`, `q[a:b]`, `q[a:step:b]`, `q[{0, 2}]`, `q1 ++ q2`, `let alias = ...;` |
| **Expressions** | arithmetic, comparisons, bitwise ops, `pi`/`π`, `tau`/`τ`, `euler`/`ℇ`, `sin`/`cos`/`tan`/`asin`/`acos`/`atan`/`exp`/`ln`/`sqrt` |
| **Gates & broadcasts** | stdgates, user-defined `gate name(params) qubits { ... }`, register broadcasting, unknown hardware gates |
| **Modifiers & phase** | `inv @`, `pow(k) @`, `ctrl @`, `ctrl(n) @`, `negctrl @`, `negctrl(n) @`, `gphase(theta);` |
| **Non-unitary & timing** | `c = measure q;`, `measure q -> c;`, `reset q;`, `barrier [qubit...];`, `delay[100ns] q;`, `delay[50dt] q;` |
| **Control flow** | compile-time `for <type> i in [a:b]` / `[a:s:b]` / `{...}`, real-time `if (cond) { ... } else { ... }`, `defcal` stubs |

### Deferred (explicit diagnostics)

- Runtime-dependent `while` loops and measurement-bounded `for` loops
- `switch` / `case` and classical `def` subroutines with quantum arguments
- `nop`, `box`, `break`, `continue` statements (recognized, deferred with `E006`)
- Arbitrary runtime classical bit arithmetic
- Full OpenPulse `cal` / `defcalgrammar` waveform lowering (captured as opaque `DefcalStub`)
- OpenQASM 2.0 compatibility mode and `IR -> OpenQASM` pretty-printing (planned v0.2)

### Specification parity

A full feature-parity matrix against the [OpenQASM 3.0 language
specification](https://openqasm.com/language/index.html) and the
[official ANTLR grammar](https://openqasm.com/grammar/index.html) — including a
generated grammar-rule coverage table, a reference-parser cross-check corpus, and an
official-examples parity snapshot — lives in [`docs/openqasm3_parity.md`](docs/openqasm3_parity.md).

---

## Diagnostic codes

| Code | Severity | Meaning |
|---|---|---|
| `E001` | Error | Syntax error (recovered or fatal) |
| `E002` | Error | Qubit aliasing / no-cloning violation |
| `E003` | Error | Register or qubit/clbit index out of bounds (incl. negative/non-integer) |
| `E004` | Error | Unbound identifier, unknown include, or type mismatch |
| `E005` | Error | Register broadcast length mismatch |
| `E006` | Error | Unsupported construct or non-constant compile-time expression |
| `E007` | Error | Resource limit exceeded (`CompileLimits`) |
| `W001` | Warning | Gate outside target hardware `basis_gates` set |
| `W002` | Warning | Declared qubit never operated on or measured |
| `H001` | Hint | Qubit operated on but never measured |
| `NA001` | Warning | Neutral-atom: gate spans beyond Rydberg blockade radius |
| `NA002` | Warning | Neutral-atom: idle time exceeds T2* budget (or symbolic delay) |

Diagnostics from unrolled loops or repeated gate expansions are deduplicated by
`(code, span)`, so a 1,000-iteration loop yields one actionable warning.

---

## Design highlights

### Canonical IR (`rustsetta-ir`)

A serde-serializable `CircuitIr` with `Instruction` variants for gates (carrying
`GateModifiers { adjoint, power, controls }`), measurements, resets, barriers, delays,
`IfElse` (with `ClassicalCondition`), and `defcal` stubs. `ParamExpr` is an algebraic
expression tree that eagerly folds constant subtrees while preserving `input` symbols.
`CompileLimits` caps qubits, clbits, instructions, loop iterations, and inline depth to
protect against runaway unrolling (DoS).

### Modifier algebra

Modifiers apply right-to-left (`ctrl @ inv @ pow(0.5) @ g`). On atomic gates they fold into
`GateModifiers`; on user-defined gates, `pow(k)` unrolls the body `|k|` times, `inv @`
reverses and inverts it, and `ctrl`/`negctrl` prepend control wires and promote any inner
`gphase` into a physical phase operation.

### O(1) causal moment scheduler (`rustsetta-cirq`)

Instead of scanning backwards across `Vec<HashSet<QubitId>>`, the scheduler maintains
`qubit_frontier` / `clbit_frontier` watermark arrays. Each operation is placed at
`max(frontier[wires])` and advances those frontiers by one, packing disjoint operations into
`Moment` slices while respecting measurement-feedforward causality. Barriers align wires
without emitting empty moments.

### Unitary-exact Cirq emission

OpenQASM `stdgates.inc` gates carry baked-in global phases (e.g. `h = e^{-iπ/4} U`,
`x = e^{-iπ/2} U`), which `rustsetta-cirq` encodes via Cirq's `global_shift` so emitted
circuits are unitarily exact, not merely equivalent up to global phase. `U(θ,φ,λ)` maps to
Cirq's `PhasedXZGate` with an `e^{iθ/2}` compensation (a `ZPowGate` on the control wire for
`ctrl @ U`, a `GlobalPhaseGate` when uncontrolled). All mappings are verified numerically
against `cirq.unitary` (see `tests/verify_cirq_roundtrip.py`).

### Stim emitter (`rustsetta-emit-stim`)

Lowers Clifford-only circuits to Stim's line-oriented ASCII format. `measure` + `reset` on
the same qubit fuse into `MR` (the idiomatic syndrome-readout primitive); `barrier`/`delay`
become `TICK`. Rotation angles that are exact multiples of `π/2` snap to `S`/`S_DAG`/
`SQRT_X(_DAG)`/Pauli gates. Non-Clifford gates, symbolic parameters, Toffoli-family gates,
and classical branching are rejected with actionable errors.

### Neutral-atom lint (`rustsetta-ir::neutral_atom`)

Checks two neutral-atom hardware constraints: **Rydberg blockade** (NA001 — multi-qubit gates
spanning farther than the blockade radius need atom shuttling first) and **idle-time budget**
(NA002 — accumulated delay beyond the T2* budget; symbolic delays warn as unbounded). `dt`-unit
delays are intentionally not linted (hardware-dependent, no universal nanosecond value).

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
pytest tests/test_rustsetta.py
python tests/verify_cirq_roundtrip.py
```

 Notebook chapters under `notebook/` interleave rustsetta examples and are executed as tests with
 nbval: `pip install nbval ipykernel`, then `pytest -m notebooks` (exclude with `-m "not notebooks"`).
 The `notebook/` tree is local/untracked by default, so the harness skips it when absent.

---

## Roadmap

- **v0.2** — OpenQASM 2.0 compatibility mode (`OPENQASM 2.0;`, virtual `qelib1.inc`,
  `qreg`/`creg`) and a `CircuitIr -> OpenQASM 3.0` canonical formatter/decomposer.
- **v0.3** — First-class Superstaq hardware gate catalog (`acecr`, `zzswap`, `parallel`, `dd`)
  with `cirq_superstaq.serialization.SUPERSTAQ_RESOLVER` JSON tags and coupling-map
  connectivity lint passes (`W003`).


---

## License

MIT — see [`LICENSE`](LICENSE) for details.

---

## About

`rustsetta` started as a **learning project** — a way to explore compiler front-end design
(lexing, Pratt parsing, semantic lowering), quantum IR construction, and the FFI boundaries
between Rust and the quantum-software ecosystem (Cirq, Qiskit, Stim). It grew into a
full-featured OpenQASM 3.0 toolchain along the way, but its roots are educational: every
design decision here was also a chance to learn how a real compiler and quantum IR bridge fit
together.
