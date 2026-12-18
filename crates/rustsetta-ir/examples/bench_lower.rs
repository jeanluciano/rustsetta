//! Micro-benchmark for `rustsetta-ir` lowering, validation, and linting passes.
//!
//! Run in release mode (with glibc trim/mmap thresholds raised to avoid
//! per-iteration kernel page-fault noise):
//!
//! ```bash
//! cargo build --release -p rustsetta-ir --example bench_lower
//! MALLOC_TRIM_THRESHOLD_=-1 MALLOC_MMAP_THRESHOLD_=16777216 ./target/release/examples/bench_lower
//! ```

use rustsetta_ir::{
    lint_neutral_atom, lint_source, lower_parsed_source, validate_circuit, CircuitIr,
    ClassicalCondition, CompileLimits, ConstVal, GateModifiers, Instruction, NeutralAtomConfig,
    ParamExpr,
};
use rustsetta_syntax::parse_qasm3_source;
use std::fmt::Write;
use std::hint::black_box;
use std::mem::size_of;
use std::time::{Duration, Instant};

const WARMUP_ITERS: usize = 3;
const BENCH_ITERS: usize = 20;

/// 1. Wide register (`qubit[2000]`) + 10,000 gates — stresses register indexing
///    and single-qubit gate operand resolution (Stage 1.2 + Stage 2.1).
fn gen_wide_reg() -> String {
    let mut src = String::with_capacity(200_000);
    src.push_str("OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[2000] q;\nbit[2000] c;\n");
    for i in 0..3_333 {
        let a = i % 2000;
        let b = (i + 1) % 2000;
        let _ = writeln!(src, "h q[{a}];");
        let _ = writeln!(src, "cx q[{a}], q[{b}];");
        let _ = writeln!(src, "rz(pi / 4) q[{a}];");
    }
    src.push_str("c[0] = measure q[0];\n");
    src
}

/// 2. Repeated user `gate` inlining with angle math — stresses AST cloning on
///    every call, `ParamExpr` boxing, and `for`-loop scoping (Stage 1.2 + 2.2 + 2.3).
fn gen_user_gate() -> String {
    r#"
OPENQASM 3.0;
include "stdgates.inc";
gate ent(theta) a, b {
    rx(theta / 2) a;
    cx a, b;
    rz(-theta) b;
}
qubit[16] q;
bit[16] c;
for int i in [0:1999] {
    ent(pi / 4 + 0.001 * i) q[i % 16], q[(i + 1) % 16];
}
"#
    .to_string()
}

/// 3. Tight `for`-loop unroll with live classical register — stresses
///    per-iteration `clbit_env` / `clbit_const_env` HashMap cloning (Stage 2.3).
fn gen_for_loop() -> String {
    r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[16] q;
bit[16] c = "1010101010101010";
for int i in [0:4999] {
    rz(pi / 8) q[i % 16];
}
"#
    .to_string()
}

fn bench(label: &str, mut f: impl FnMut()) {
    for _ in 0..WARMUP_ITERS {
        f();
    }
    let mut samples = Vec::with_capacity(BENCH_ITERS);
    for _ in 0..BENCH_ITERS {
        let start = Instant::now();
        f();
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    let min = samples[0].as_secs_f64() * 1_000.0;
    let median = samples[samples.len() / 2].as_secs_f64() * 1_000.0;
    let mean = (samples.iter().sum::<Duration>() / samples.len() as u32).as_secs_f64() * 1_000.0;
    println!("{label:<22} min={min:>7.2} ms  median={median:>7.2} ms  mean={mean:>7.2} ms");
}

fn main() {
    println!("=== rustsetta-ir type sizes ===");
    println!("size_of::<ParamExpr>()          = {} bytes", size_of::<ParamExpr>());
    println!("size_of::<GateModifiers>()      = {} bytes", size_of::<GateModifiers>());
    println!("size_of::<ConstVal>()           = {} bytes", size_of::<ConstVal>());
    println!("size_of::<ClassicalCondition>() = {} bytes", size_of::<ClassicalCondition>());
    println!("size_of::<Instruction>()        = {} bytes", size_of::<Instruction>());
    println!("size_of::<CircuitIr>()          = {} bytes\n", size_of::<CircuitIr>());

    // Pre-parse inputs so lowering benchmarks isolate `rustsetta-ir` from `rustsetta-syntax`.
    let wide_src = gen_wide_reg();
    let wide_parsed = parse_qasm3_source(&wide_src);
    let user_gate_src = gen_user_gate();
    let user_gate_parsed = parse_qasm3_source(&user_gate_src);
    let for_loop_src = gen_for_loop();
    let for_loop_parsed = parse_qasm3_source(&for_loop_src);

    let limits = CompileLimits::default();
    let wide_ir = lower_parsed_source(&wide_parsed, limits).expect("wide_reg should lower");
    let basis = vec!["h".to_string(), "cx".to_string(), "rz".to_string()];
    let na_cfg = NeutralAtomConfig {
        atom_positions_um: (0..2000).map(|i| ((i % 50) as f64 * 4.0, (i / 50) as f64 * 4.0)).collect(),
        blockade_radius_um: 10.0,
        max_idle_ns: 50_000.0,
    };

    println!(
        "=== rustsetta-ir benchmark ({BENCH_ITERS} iters after {WARMUP_ITERS} warmup, wide_reg={} instrs) ===\n",
        wide_ir.instructions.len()
    );

    bench("lower: wide_reg", || {
        let ir = lower_parsed_source(black_box(&wide_parsed), limits).unwrap();
        black_box(ir);
    });
    bench("lower: user_gate", || {
        let ir = lower_parsed_source(black_box(&user_gate_parsed), limits).unwrap();
        black_box(ir);
    });
    bench("lower: for_loop", || {
        let ir = lower_parsed_source(black_box(&for_loop_parsed), limits).unwrap();
        black_box(ir);
    });
    bench("pass: validate", || {
        let d = validate_circuit(black_box(&wide_ir), &wide_parsed.source_map);
        black_box(d);
    });
    bench("pass: neutral_atom", || {
        let d = lint_neutral_atom(&wide_parsed.source_map, black_box(&wide_ir), &na_cfg);
        black_box(d);
    });
    bench("e2e: lint_source", || {
        let r = lint_source(black_box(&wide_src), Some(&basis));
        black_box(r);
    });
}
