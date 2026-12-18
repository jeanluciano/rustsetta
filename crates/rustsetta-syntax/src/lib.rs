#![forbid(unsafe_code)]

pub mod ast;
pub mod lexer;
pub mod parser;
pub mod span;
pub mod stdgates;
pub mod token;

pub use ast::Program;
pub use span::{FileId, LineColSpan, SourceFile, SourceMap, SourceSpan};
pub use stdgates::{VirtualIncludeResolver, STDGATES_INC};
pub use token::{SyntaxError, TimeUnitSuffix, Token, TokenKind};

/// Parsed OpenQASM 3.0 compilation unit with resolved virtual includes and source map.
#[derive(Debug, Clone)]
pub struct ParsedSource {
    pub program: Program,
    /// Virtual/included programs mapped by `(include_path, FileId, Program)`.
    pub includes: Vec<(String, FileId, Program)>,
    pub source_map: SourceMap,
    pub errors: Vec<SyntaxError>,
}

/// Parses an OpenQASM 3.0 source string and resolves `include` statements in memory.
pub fn parse_qasm3_source(source: &str) -> ParsedSource {
    parse_qasm3_with_includes(source, &VirtualIncludeResolver::default())
}

pub fn parse_qasm3_with_includes(
    source: &str,
    resolver: &VirtualIncludeResolver,
) -> ParsedSource {
    let mut source_map = SourceMap::new_with_root("<input>", source);
    let (program, mut errors) = parser::parse_file(FileId::ROOT, source);

    let mut includes = Vec::new();
    for stmt in &program.stmts {
        if let ast::Stmt::Include { path, span } = stmt {
            if includes.iter().any(|(p, _, _)| p == path) {
                continue;
            }
            if let Some(inc_src) = resolver.resolve(path) {
                let file_id = source_map.add_file(path.clone(), inc_src);
                let (inc_prog, inc_errs) = parser::parse_file(file_id, inc_src);
                errors.extend(inc_errs);
                includes.push((path.clone(), file_id, inc_prog));
            } else {
                errors.push(SyntaxError {
                    message: format!("cannot resolve include file '{path}'"),
                    span: *span,
                    hint: Some("Built-in virtual includes: \"stdgates.inc\".".to_string()),
                });
            }
        }
    }

    ParsedSource {
        program,
        includes,
        source_map,
        errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stdgates_without_errors() {
        let parsed = parse_qasm3_source(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[2] c;
            h q[0];
            ctrl @ inv @ pow(0.5) @ rx(π / 4) q[0], q[1];
            delay[100ns] q;
            c = measure q;
            "#,
        );
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        assert_eq!(parsed.includes.len(), 1);
        assert_eq!(parsed.program.stmts.len(), 7);
    }

    #[test]
    fn recovers_multiple_syntax_errors_in_one_pass() {
        let bad = r#"
            OPENQASM 3.0;
            qubit[2] q;
            rx(0.5 q[0];
            h q[0];
            cx q[0] q[1];
            reset q[1];
        "#;
        let parsed = parse_qasm3_source(bad);
        assert!(parsed.errors.len() >= 2, "expected >=2 recovered errors, got {:?}", parsed.errors);
        // Statements after recovered errors (`h q[0];` and `reset q[1];`) still parsed!
        assert!(parsed
            .program
            .stmts
            .iter()
            .any(|s| matches!(s, ast::Stmt::Reset { .. })));
    }

    #[test]
    fn accepts_trailing_commas_in_operand_and_param_lists() {
        let src = r#"
            OPENQASM 3.0;
            qubit[2] q;
            cx q[0], q[1],;
            cu(0.5,0.7,0.9,1.1,) q[0], q[1],;
            barrier q[0], q[1],;
            delay[10ns] q[0], q[1],;
            gate myg(a, b,) c, d, { h c; rx(a) d; }
            myg(0.1, 0.2) q[0], q[1],;
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
    }

    #[test]
    fn utf8_column_resolution_handles_unicode_math_symbols() {
        let src = "OPENQASM 3.0;\nrz(π + τ + ℇ) $0;\n";
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        if let ast::Stmt::GateCall { qubits, .. } = &parsed.program.stmts[0] {
            let lc = parsed.source_map.resolve_span(qubits[0].span());
            assert_eq!(lc.line, 2);
            // `rz(π + τ + ℇ) ` is 14 Unicode scalar characters, so `$0` starts at column 15
            assert_eq!(lc.col, 15);
        } else {
            panic!("expected GateCall");
        }
    }

    #[test]
    fn parses_complex_decl_and_cast_expressions() {
        let src = r#"
            OPENQASM 3.0;
            int x = int(3);
            float y = float(1);
            bool b = bool(0);
            angle a = angle(0.5);
            bit[4] c = "1010";
            int z = int[4](c);
            complex w;
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        // x = int(3): a Cast whose type is Int
        let has_int_cast = parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ClassicalDecl { init: Some(ast::ClassicalInit::Expr(ast::Expr::Cast { ty, .. })), .. }
                if ty.scalar == ast::ScalarType::Int
        ));
        assert!(has_int_cast, "expected int(3) cast");
        // z = int[4](c): a Cast with a designator
        let has_wide_int_cast = parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ClassicalDecl {
                init: Some(ast::ClassicalInit::Expr(ast::Expr::Cast { designator: Some(_), .. })),
                ..
            }
        ));
        assert!(has_wide_int_cast, "expected int[4](c) cast with designator");
        // complex w; parses as a ClassicalDecl with ScalarType::Complex
        assert!(parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ClassicalDecl { ty, .. } if ty.scalar == ast::ScalarType::Complex
        )));
        // float/angle casts
        assert!(parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ClassicalDecl { init: Some(ast::ClassicalInit::Expr(ast::Expr::Cast { ty, .. })), .. }
                if ty.scalar == ast::ScalarType::Float
        )));
        assert!(parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ClassicalDecl { init: Some(ast::ClassicalInit::Expr(ast::Expr::Cast { ty, .. })), .. }
                if ty.scalar == ast::ScalarType::Angle
        )));
    }

    #[test]
    fn parses_while_with_braced_and_single_stmt_body() {
        let braced = r#"
            OPENQASM 3.0;
            qubit[1] q;
            bit c;
            c = measure q[0];
            while (c == 0) { h q[0]; c = measure q[0]; }
        "#;
        let parsed = parse_qasm3_source(braced);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        assert!(parsed.program.stmts.iter().any(|s| matches!(s, ast::Stmt::While { .. })));

        let single = r#"
            OPENQASM 3.0;
            qubit[1] q;
            bit c;
            c = measure q[0];
            while (c) h q[0];
        "#;
        let parsed = parse_qasm3_source(single);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        assert!(parsed.program.stmts.iter().any(|s| matches!(s, ast::Stmt::While { .. })));
    }

    #[test]
    fn parses_switch_with_multi_value_case_and_default() {
        let src = r#"
            OPENQASM 3.0;
            qubit[2] q;
            bit[2] c;
            c = measure q;
            switch (int(c)) {
                case 0 { x q[0]; }
                case 1, 2 { y q[1]; }
                default { z q; }
            }
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        let switch = parsed.program.stmts.iter().find_map(|s| match s {
            ast::Stmt::Switch { cases, default, .. } => Some((cases, default)),
            _ => None,
        });
        let (cases, default) = switch.expect("expected a Switch statement");
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[1].values.len(), 2, "case 1, 2 should have two values");
        assert!(default.is_some(), "switch should have a default branch");
    }

    #[test]
    fn rejects_duplicate_default_in_switch() {
        let src = r#"
            OPENQASM 3.0;
            qubit[2] q;
            bit[2] c;
            c = measure q;
            switch (int(c)) {
                case 0 { x q[0]; }
                default { y q[0]; }
                default { z q[1]; }
            }
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(!parsed.errors.is_empty(), "duplicate default should be a syntax error");
    }

    #[test]
    fn rejects_case_after_default_in_switch() {
        let src = r#"
            OPENQASM 3.0;
            qubit[2] q;
            bit[2] c;
            c = measure q;
            switch (int(c)) {
                default { y q[0]; }
                case 0 { x q[0]; }
            }
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(
            parsed.errors.iter().any(|e| e.message.contains("'case' statement after 'default'")),
            "case after default should be rejected, got: {:?}",
            parsed.errors
        );
    }

    #[test]
    fn parses_def_return_and_extern_declarations() {
        let src = r#"
            OPENQASM 3.0;
            def f(qubit q) { h q; }
            def g(int a, qubit q) { return measure q; }
            def h() -> int { return 1; }
            qubit[1] q;
            f(q[0]);
            f q;
            g(1) q[0];
            int x = h();
            extern vote(bit[32]) -> bit;
            extern get_parameter(uint[16]);
            return;
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        // def with one qubit param
        assert!(parsed.program.stmts.iter().any(|s| matches!(s,
            ast::Stmt::Def { params, .. } if params.len() == 1
                && matches!(params[0].ty, ast::DefParameterType::Qubit(_))
        )));
        // def with scalar + qubit params and a measure return
        assert!(parsed.program.stmts.iter().any(|s| matches!(s,
            ast::Stmt::Def { params, return_type: None, body, .. } if params.len() == 2
                && matches!(body[..], [ast::Stmt::Return { value: Some(ast::ReturnExpr::Measure(_)), .. }])
        )));
        // def with return signature
        assert!(parsed.program.stmts.iter().any(|s| matches!(s,
            ast::Stmt::Def { return_type: Some(_), .. }
        )));
        // paren-only def call: GateCall with no qubit operands
        assert!(parsed.program.stmts.iter().any(|s| matches!(s,
            ast::Stmt::GateCall { qubits, .. } if qubits.is_empty()
        )));
        // extern declaration with a return signature
        assert!(parsed.program.stmts.iter().any(|s| matches!(s,
            ast::Stmt::Extern { return_type: Some(_), .. }
        )));
        // extern declaration without a return signature
        assert!(parsed.program.stmts.iter().any(|s| matches!(s,
            ast::Stmt::Extern { return_type: None, .. }
        )));
        // bare return statement
        assert!(parsed.program.stmts.iter().any(|s| matches!(s,
            ast::Stmt::Return { value: None, .. }
        )));
    }

    #[test]
    fn parses_quantum_call_expressions() {
        let src = r#"
            OPENQASM 3.0;
            qubit[2] q;
            def f(qubit q) -> bit { return h q; }
            f(q[0]);
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        // `return h q;` inside the def parses as ReturnExpr::Expr(Expr::QuantumCall)
        let found = parsed.program.stmts.iter().any(|s| match s {
            ast::Stmt::Def { body, .. } => body.iter().any(|b| matches!(b,
                ast::Stmt::Return { value: Some(ast::ReturnExpr::Expr(ast::Expr::QuantumCall { qubits, .. })), .. }
                    if qubits.len() == 1
            )),
            _ => false,
        });
        assert!(found, "expected Expr::QuantumCall in return position");
    }

    #[test]
    fn parses_def_with_creg_like_register_param() {
        let src = r#"
            OPENQASM 3.0;
            def f(creg c, qreg q) { }
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        let def = parsed.program.stmts.iter().find_map(|s| match s {
            ast::Stmt::Def { params, .. } => Some(params),
            _ => None,
        });
        let params = def.expect("expected a Def statement");
        assert_eq!(params.len(), 2);
        assert!(matches!(params[0].ty, ast::DefParameterType::CregLike { .. }));
        assert!(matches!(params[1].ty, ast::DefParameterType::CregLike { .. }));
    }

    #[test]
    fn parses_array_declarations_literals_and_indexing() {
        let src = r#"
            OPENQASM 3.0;
            array[int[8], 16] my_ints;
            array[float[64], 8, 4] my_doubles;
            array[uint[32], 4] a = {5, 6, 7, 8,};
            array[float[32], 2, 2] grid = {{0.5, 1.0}, {-0.4, 0.7}};
            array[int, 0] empty = {};
            int x = grid[0][1];
            float y = grid[1, 0];
            grid[1, 0] = -0.45;
            output array[uint[32], 4] a;
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        let array_decls: Vec<_> = parsed
            .program
            .stmts
            .iter()
            .filter(|s| matches!(s, ast::Stmt::ArrayDecl { .. }))
            .collect();
        assert_eq!(array_decls.len(), 5);
        assert!(parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ArrayDecl {
                init: Some(ast::Expr::ArrayLiteral { elems, .. }),
                ..
            } if elems.is_empty()
        )));
        assert!(parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::OutputDecl {
                ty: ast::IoType::Array(_),
                ..
            }
        )));
    }

    #[test]
    fn parses_array_reference_types_in_def_and_extern() {
        let src = r#"
            OPENQASM 3.0;
            def copy_3(readonly array[uint[8], 3] in_arr, mutable array[uint[8], 3] out_arr) {}
            def nd(readonly array[int[32], #dim=3] m) {}
            extern process(readonly array[float[64], #dim=2], mutable array[int, 4]);
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);

        let defs: Vec<_> = parsed
            .program
            .stmts
            .iter()
            .filter_map(|s| match s {
                ast::Stmt::Def { params, .. } => Some(params),
                _ => None,
            })
            .collect();
        assert_eq!(defs.len(), 2);
        assert!(matches!(
            &defs[0][0].ty,
            ast::DefParameterType::ArrayRef(ty) if ty.readonly && ty.dims.len() == 1 && ty.dim_eq.is_none()
        ));
        assert!(matches!(
            &defs[0][1].ty,
            ast::DefParameterType::ArrayRef(ty) if !ty.readonly && ty.dims.len() == 1
        ));
        assert!(matches!(
            &defs[1][0].ty,
            ast::DefParameterType::ArrayRef(ty) if ty.readonly && ty.dim_eq.is_some()
        ));

        let ext = parsed
            .program
            .stmts
            .iter()
            .find_map(|s| match s {
                ast::Stmt::Extern { args, .. } => Some(args),
                _ => None,
            })
            .expect("expected Extern statement");
        assert_eq!(ext.len(), 2);
        assert!(matches!(&ext[0], ast::ExternArgument::ArrayRef { ty, .. } if ty.dim_eq.is_some()));
        assert!(matches!(&ext[1], ast::ExternArgument::ArrayRef { ty, .. } if !ty.readonly));
    }

    #[test]
    fn rejects_invalid_hash_tokens_while_accepting_dim() {
        let bad = "OPENQASM 3.0;\n#dimension\n";
        let parsed = parse_qasm3_source(bad);
        assert!(
            parsed.errors.iter().any(|e| e.message.contains("unexpected character '#'")),
            "expected unexpected '#' error, got {:?}",
            parsed.errors
        );
    }

    #[test]
    fn parses_stretch_and_durationof_expressions() {
        let src = r#"
            OPENQASM 3.0;
            stretch g;
            stretch h = 2 * g;
            duration d = -0.5 * durationof({ x $0; delay[10ns] $0; }) + g;
            duration d2 = duration(g);
            stretch s2 = stretch(g);
            def pad(stretch s, qubit q) { delay[s] q; }
            extern calibrate(stretch);
        "#;
        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        assert!(parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ClassicalDecl {
                ty: ast::TypeSpec { scalar: ast::ScalarType::Stretch, .. },
                init: None,
                ..
            }
        )));
        assert!(parsed.program.stmts.iter().any(|s| matches!(
            s,
            ast::Stmt::ClassicalDecl {
                ty: ast::TypeSpec { scalar: ast::ScalarType::Duration, .. },
                init: Some(ast::ClassicalInit::Expr(ast::Expr::Binary { .. })),
                ..
            }
        )));
    }

    #[test]
    fn rejects_durationof_without_parens() {
        let bad = "OPENQASM 3.0;\nduration d = durationof { x $0; };\n";
        let parsed = parse_qasm3_source(bad);
        assert!(
            !parsed.errors.is_empty(),
            "durationof without parentheses should fail syntax check"
        );
    }

    #[test]
    fn parses_defcalgrammar_cal_and_pulse_defcal() {
        let src = r#"
            defcalgrammar "openpulse";
            cal {
                // line comment with } inside
                /* block comment with } inside */
                frame f = newframe($0, "ch}");
                { nested_pulse(); }
            }
            defcal rz(angle[20] theta) q {
                shift_phase drive(q), -theta;
            }
            defcal measure $0 -> bit {
                play measure($0), flat_top_gaussian(...);
                return threshold(iq, 1234);
            }
            defcal reset $0 {}
            defcal delay[10ns] $0 {}
        "#;
        // Note: `defcal delay` with standard signature (`defcal delay(duration d) $0 {}`):
        let src = src.replace("defcal delay[10ns] $0 {}", "defcal delay(duration d) $0 {}");
        let parsed = parse_qasm3_source(&src);
        assert!(parsed.errors.is_empty(), "unexpected errors: {:?}", parsed.errors);
        assert_eq!(parsed.program.stmts.len(), 6);

        assert!(matches!(
            &parsed.program.stmts[0],
            ast::Stmt::DefcalGrammar { grammar, .. } if grammar == "openpulse"
        ));
        assert!(matches!(
            &parsed.program.stmts[1],
            ast::Stmt::CalBlock { text, .. }
                if text.contains("newframe($0, \"ch}\")")
                    && text.contains("{ nested_pulse(); }")
                    && !text.contains("line comment")
                    && !text.contains("block comment")
        ));
        assert!(matches!(
            &parsed.program.stmts[2],
            ast::Stmt::PulseDefcal { name, params, return_type: None, body, .. }
                if name.name == "rz"
                    && params == &vec!["angle[20] theta".to_string()]
                    && body == &vec!["shift_phase drive(q), -theta;".to_string()]
        ));
        assert!(matches!(
            &parsed.program.stmts[3],
            ast::Stmt::PulseDefcal { name, params, return_type: Some(rt), body, .. }
                if name.name == "measure"
                    && params.is_empty()
                    && rt == "bit"
                    && body.len() == 2
        ));
        assert!(matches!(
            &parsed.program.stmts[4],
            ast::Stmt::PulseDefcal { name, body, .. }
                if name.name == "reset" && body.is_empty()
        ));
        assert!(matches!(
            &parsed.program.stmts[5],
            ast::Stmt::PulseDefcal { name, params, .. }
                if name.name == "delay" && params == &vec!["duration d".to_string()]
        ));
    }

    #[test]
    fn reports_unterminated_calibration_block() {
        let bad = "OPENQASM 3.0;\ncal { frame f = newframe($0);\n";
        let parsed = parse_qasm3_source(bad);
        assert!(
            parsed
                .errors
                .iter()
                .any(|e| e.message.contains("unterminated calibration block")),
            "expected unterminated calibration block error, got {:?}",
            parsed.errors
        );
    }

    #[test]
    fn lazy_literal_parsing_and_token_layout_invariants() {
        assert!(std::mem::size_of::<TokenKind>() <= 2);
        assert_eq!(std::mem::size_of::<Token>(), 16);

        let src = r#"
            OPENQASM 3.0;
            const int h = 0x1_F;
            const int b = 0b1010_0101;
            const int o = 0o7_7;
            const int d = 1_000;
            const float f = 1_2.5e-1;
            delay[1.5e2ns] $42;
            delay[10µs] $0;
            bit[4] s = "1010";
        "#;
        let (toks, lex_errs) = lexer::lex_source(FileId::ROOT, src);
        assert!(lex_errs.is_empty(), "unexpected lex errors: {lex_errs:?}");
        assert!(toks.iter().any(|t| t.kind == TokenKind::Ident && t.text(src) == "h"));

        let parsed = parse_qasm3_source(src);
        assert!(parsed.errors.is_empty(), "unexpected parse errors: {:?}", parsed.errors);

        let overflow = parse_qasm3_source("OPENQASM 3.0;\nconst int x = 999999999999999999999999;\n");
        assert!(overflow.errors.iter().any(|e| e.message.contains("overflows 64-bit")));

        let hw_overflow = parse_qasm3_source("OPENQASM 3.0;\nx $99999999999;\n");
        assert!(hw_overflow.errors.iter().any(|e| e.message.contains("overflows u32")));
    }
}
