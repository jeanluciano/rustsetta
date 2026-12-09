use std::collections::HashMap;

/// Official OpenQASM 3.0 `stdgates.inc` standard library definitions.
pub const STDGATES_INC: &str = r#"
// OpenQASM 3.0 standard gate library
gate p(λ) a { ctrl @ gphase(λ) a; }
gate x a { U(π, 0, π) a; gphase(-π/2); }
gate y a { U(π, π/2, π/2) a; gphase(-π/2); }
gate z a { p(π) a; }
gate h a { U(π/2, 0, π) a; gphase(-π/4); }
gate s a { pow(0.5) @ z a; }
gate sdg a { inv @ pow(0.5) @ z a; }
gate t a { pow(0.5) @ s a; }
gate tdg a { inv @ pow(0.5) @ s a; }
gate sx a { pow(0.5) @ x a; }
gate sxdg a { inv @ pow(0.5) @ x a; }
gate rx(θ) a { U(θ, -π/2, π/2) a; gphase(-θ/2); }
gate ry(θ) a { U(θ, 0, 0) a; gphase(-θ/2); }
gate rz(λ) a { gphase(-λ/2); U(0, 0, λ) a; }
gate cx c, t { ctrl @ x c, t; }
gate CX c, t { ctrl @ U(π, 0, π) c, t; gphase(-π/2); }
gate cy c, t { ctrl @ y c, t; }
gate cz c, t { ctrl @ z c, t; }
gate cp(λ) c, t { ctrl @ p(λ) c, t; }
gate crx(θ) c, t { ctrl @ rx(θ) c, t; }
gate cry(θ) c, t { ctrl @ ry(θ) c, t; }
gate crz(θ) c, t { ctrl @ rz(θ) c, t; }
gate ch c, t { ctrl @ h c, t; }
gate cu(θ, φ, λ, γ) c, t { p(γ) c; ctrl @ U(θ, φ, λ) c, t; }
gate swap a, b { cx a, b; cx b, a; cx a, b; }
gate ccx c, t, d { ctrl @ ctrl @ x c, t, d; }
gate cswap c, t, d { ctrl @ swap c, t, d; }
gate u2(φ, λ) a { gphase(-(φ+λ+π/2)/2); U(π/2, φ, λ) a; }
gate u3(θ, φ, λ) a { gphase(-(φ+λ+θ)/2); U(θ, φ, λ) a; }
gate u1(λ) a { p(λ) a; }
gate phase(λ) a { p(λ) a; }
gate cphase(λ) c, t { cp(λ) c, t; }
gate u(θ, φ, λ) a { U(θ, φ, λ) a; }
gate id a { U(0, 0, 0) a; }
gate iswap a, b { s a; s b; h a; cx a, b; cx b, a; h b; }
"#;

/// In-memory include table so `include "stdgates.inc";` works anywhere without filesystem I/O.
#[derive(Debug, Clone)]
pub struct VirtualIncludeResolver {
    files: HashMap<String, String>,
}

impl Default for VirtualIncludeResolver {
    fn default() -> Self {
        let mut files = HashMap::new();
        files.insert("stdgates.inc".to_string(), STDGATES_INC.to_string());
        Self { files }
    }
}

impl VirtualIncludeResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, name: impl Into<String>, contents: impl Into<String>) {
        self.files.insert(name.into(), contents.into());
    }

    pub fn resolve(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }
}
