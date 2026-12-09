//! Emits a Cirq JSON circuit from an OpenQASM 3.0 source string (argv[1] or stdin).
use rustsetta_ir::compile_qasm3;
use rustsetta_cirq::emit_circuit_json;
use std::io::Read;

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let src = if let Some(path) = std::env::args().nth(1) {
        std::fs::read_to_string(path)?
    } else {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        buf
    };
    let ir = compile_qasm3(&src).map_err(|diags| {
        let rendered: Vec<String> = diags.iter().map(|d| d.to_string()).collect();
        rendered.join("\n")
    })?;
    let json = emit_circuit_json(&ir)?;
    println!("{json}");
    Ok(())
}
