//! Emits a Cirq JSON circuit from an OpenQASM 3.0 source string (argv[1] or stdin).
use rustsetta_ir::compile_qasm3;
use rustsetta_cirq::emit_circuit_json;
use std::io::Read;
fn main() {
    let src = if let Some(path) = std::env::args().nth(1) {
        std::fs::read_to_string(path).expect("read file")
    } else {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).expect("read stdin");
        buf
    };
    let ir = compile_qasm3(&src).expect("lower");
    let json = emit_circuit_json(&ir).expect("emit");
    println!("{json}");
}
