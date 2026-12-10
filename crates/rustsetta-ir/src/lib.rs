#![forbid(unsafe_code)]

pub mod diag;
pub mod ir;
pub mod lint;
pub mod lower;
pub mod neutral_atom;
pub mod scalar_kernel;
pub mod validate;

pub use diag::{Diagnostic, LintReport, Severity};
pub use ir::{
    CircuitIr, ClassicalCondition, ClbitId, CompileLimits, ConstVal, ControlPolarity, Duration,
    GateModifiers, InputParamDecl, Instruction, IntCmpOp, ParamExpr, QubitId, RegisterDecl,
    SwitchCase, TimeUnit,
};
pub use scalar_kernel::{
    ScalarBinOp, ScalarCastTarget, ScalarError, ScalarUnaryOp, ScalarVal,
};
pub use neutral_atom::{lint_neutral_atom, NeutralAtomConfig};
pub use lint::{lint_source, lint_source_with_limits};
pub use lower::{atomic_stdgate_arity, compile_qasm3, compile_qasm3_with_limits, lower_parsed_source};
pub use validate::validate_circuit;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowers_bell_state_and_catches_aliasing() {
        let valid = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[2] c;
            h q[0];
            cx q[0], q[1];
            c = measure q;
        "#;
        let ir = compile_qasm3(valid).expect("Bell state should lower cleanly");
        assert_eq!(ir.num_qubits, 2);
        assert_eq!(ir.num_clbits, 2);
        assert_eq!(ir.instructions.len(), 4);

        let aliased = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            let a = q[0];
            cx a, q[0];
        "#;
        let errs = compile_qasm3(aliased).unwrap_err();
        assert_eq!(errs[0].code, "E002");
    }

    #[test]
    fn rejects_negative_array_index_instead_of_saturating_to_zero() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[3] q;
            for int i in [0:1] {
                h q[i - 1];
            }
        "#;
        let errs = compile_qasm3(src).unwrap_err();
        assert_eq!(errs[0].code, "E003");
        assert!(errs[0].message.contains("-1"));
    }

    #[test]
    fn rejects_mismatched_register_broadcast_without_panicking() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] a;
            qubit[3] b;
            cx a, b;
        "#;
        let errs = compile_qasm3(src).unwrap_err();
        assert_eq!(errs[0].code, "E005");
    }

    #[test]
    fn lowers_modifiers_and_gphase_on_user_defined_gate() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";

            gate my_seq(theta) a, b {
                gphase(-theta / 2);
                h a;
                rz(theta) b;
            }

            qubit[3] q;
            ctrl @ inv @ my_seq(pi / 2) q[0], q[1], q[2];
        "#;
        let ir = compile_qasm3(src).expect("ctrl @ inv @ user gate should lower cleanly");
        // Reversed order: controlled inv-rz on (q[0], q[2]), controlled inv-h on (q[0], q[1]),
        // plus promoted controlled gphase (+pi/4) -> `p(pi/4) q[0]`!
        assert_eq!(ir.instructions.len(), 3);
        match (&ir.instructions[0], &ir.instructions[1], &ir.instructions[2]) {
            (
                Instruction::Gate { name: g0, qubits: q0, modifiers: m0, .. },
                Instruction::Gate { name: g1, qubits: q1, modifiers: m1, .. },
                Instruction::Gate { name: g2, qubits: q2, params: p2, .. },
            ) => {
                assert_eq!(g0, "rz");
                assert_eq!(q0, &[0, 2]);
                assert!(m0.adjoint);
                assert_eq!(m0.controls, vec![ControlPolarity::Pos]);

                assert_eq!(g1, "h");
                assert_eq!(q1, &[0, 1]);
                assert!(m1.adjoint);
                assert_eq!(m1.controls, vec![ControlPolarity::Pos]);

                assert_eq!(g2, "p");
                assert_eq!(q2, &[0]);
                assert!((p2[0].as_const().unwrap() - std::f64::consts::FRAC_PI_4).abs() < 1e-12);
            }
            other => panic!("unexpected lowered instructions: {other:?}"),
        }
    }

    #[test]
    fn enforces_compile_limits_against_runaway_unrolling() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            for int i in [0:5000] {
                h q[0];
            }
        "#;
        let limits = CompileLimits {
            max_loop_iterations: 100,
            ..CompileLimits::default()
        };
        let errs = compile_qasm3_with_limits(src, limits).unwrap_err();
        assert_eq!(errs[0].code, "E007");
    }

    #[test]
    fn linter_recurses_into_ifelse_and_deduplicates_loop_warnings() {
        let src = r#"OPENQASM 3.0;
include "stdgates.inc";
qubit[3] q;
bit[1] c;
h q[0];
c[0] = measure q[0];
if (c[0] == 1) {
    for int i in [0:4] {
        rx(pi / 4) q[1];
    }
    c[0] = measure q[1];
}
"#;
        let report = lint_source(src, Some(&["h".into(), "cx".into(), "rz".into()]));
        assert!(!report.has_errors());
        let w001: Vec<_> = report.diagnostics.iter().filter(|d| d.code == "W001").collect();
        // Deduplicated to 1 warning despite 5 loop iterations, and found inside `if`!
        assert_eq!(w001.len(), 1);
        assert_eq!(w001[0].location.line, 9);

        // q[1] WAS used and measured inside `if`, so only q[2] should trigger W002 and zero H001!
        let w002: Vec<_> = report.diagnostics.iter().filter(|d| d.code == "W002").collect();
        assert_eq!(w002.len(), 1);
        assert!(w002[0].message.contains("q[2]"));
        assert!(!report.diagnostics.iter().any(|d| d.code == "H001"));
    }

    #[test]
    fn folds_bitstring_initialized_bits_in_if_conditions() {
        // `bit[4] c = "1010";` — little-endian: index 0 = LSB = rightmost char = '0'.
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            bit[4] c = "1010";
            if (c[0]) { x q; }
            if (c[3]) { x q; }
        "#;
        let ir = compile_qasm3(src).expect("bitstring init should lower cleanly");
        // c[0] = LSB = '0' -> folded away; c[3] = MSB = '1' -> x q emitted.
        let gates: Vec<_> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Gate { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(gates, vec!["x"]);
    }

    #[test]
    fn folds_single_bit_bool_initializer() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            bit[1] c = true;
            if (c) { x q; }
        "#;
        let ir = compile_qasm3(src).expect("bool bit init should lower cleanly");
        let gates: Vec<_> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Gate { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(gates, vec!["x"]);

        // False initializer folds the branch away entirely.
        let src_false = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            bit[1] c = false;
            if (c) { x q; }
        "#;
        let ir_false = compile_qasm3(src_false).expect("false bit init should lower cleanly");
        assert!(ir_false
            .instructions
            .iter()
            .all(|i| !matches!(i, Instruction::Gate { .. })));
    }

    #[test]
    fn rejects_bitstring_width_mismatch() {
        let src = r#"
            OPENQASM 3.0;
            qubit[1] q;
            bit[4] c = "101";
        "#;
        let errs = compile_qasm3(src).unwrap_err();
        assert_eq!(errs[0].code, "E004");
        assert!(errs[0].message.contains("does not match register width"));
    }

    #[test]
    fn allows_zero_width_registers() {
        let ir = compile_qasm3("OPENQASM 3.0;\nqubit[0] q;\n").expect("qubit[0] should compile");
        assert_eq!(ir.num_qubits, 0);
        let ir2 = compile_qasm3("OPENQASM 3.0;\nbit[0] c;\n").expect("bit[0] should compile");
        assert_eq!(ir2.num_clbits, 0);
    }

    #[test]
    fn rejects_negative_register_width() {
        let errs = compile_qasm3("OPENQASM 3.0;\nqubit[-1] q;\n").unwrap_err();
        assert_eq!(errs[0].code, "E003");
        assert!(errs[0].message.contains("non-negative"));
    }

    #[test]
    fn folds_int_cast_of_bitstring() {
        // `int x = int(c);` folds the bitstring constant; a following
        // `if (x == 10)` folds statically (no IfElse emitted).
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            bit[4] c = "1010";
            int x = int(c);
            if (x == 10) { x q[0]; }
        "#;
        let ir = compile_qasm3(src).expect("int cast of bitstring should compile");
        assert!(!ir
            .instructions
            .iter()
            .any(|i| matches!(i, Instruction::IfElse { .. })));
        assert!(ir
            .instructions
            .iter()
            .any(|i| matches!(i, Instruction::Gate { name, .. } if name == "x")));
    }

    #[test]
    fn lowers_intcmp_register_condition() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[2] c;
            c = measure q;
            if (int[2](c) == 1) { x q[0]; }
        "#;
        let ir = compile_qasm3(src).expect("int[2](c) == 1 should compile");
        let conds: Vec<_> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::IfElse { condition, .. } => Some(condition),
                _ => None,
            })
            .collect();
        assert_eq!(conds.len(), 1, "expected exactly one IfElse");
        assert!(matches!(conds[0], ClassicalCondition::RegEq { .. }));
    }

    #[test]
    fn lowers_intcmp_lt_as_int_cmp() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[2] c;
            c = measure q;
            if (c < 3) { x q[0]; }
        "#;
        let ir = compile_qasm3(src).expect("c < 3 should compile to IntCmp");
        let conds: Vec<_> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::IfElse { condition, .. } => Some(condition),
                _ => None,
            })
            .collect();
        assert_eq!(conds.len(), 1, "expected exactly one IfElse");
        match &conds[0] {
            ClassicalCondition::IntCmp { op, .. } => {
                assert_eq!(*op, IntCmpOp::Lt);
            }
            other => panic!("expected IntCmp, got {other:?}"),
        }
    }

    #[test]
    fn lowers_and_condition() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[2] c;
            c = measure q;
            if (c[0] && c[1]) { x q[0]; }
        "#;
        let ir = compile_qasm3(src).expect("c[0] && c[1] should compile to And");
        let conds: Vec<_> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::IfElse { condition, .. } => Some(condition),
                _ => None,
            })
            .collect();
        assert_eq!(conds.len(), 1, "expected exactly one IfElse");
        assert!(matches!(conds[0], ClassicalCondition::And(..)));
    }

    #[test]
    fn folds_bit_target_const_assign() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            bit[2] c;
            c[0] = 1;
            if (c[0]) { x q[0]; }
        "#;
        let ir = compile_qasm3(src).expect("bit-target const assign should fold");
        assert!(ir
            .instructions
            .iter()
            .any(|i| matches!(i, Instruction::Gate { name, .. } if name == "x")));
        assert!(!ir
            .instructions
            .iter()
            .any(|i| matches!(i, Instruction::IfElse { .. })));
    }
}
