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

    #[test]
    fn folds_1d_and_2d_arrays_and_indexing_into_gate_angles() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            const int N = 2;
            array[float[64], N] angles = {pi / 2, pi / 4};
            array[float[64], 2, 2] grid = {{0.25, 0.5}, {0.75, 1.0}};
            array[float[64], 2] row0 = grid[0];
            array[int[32], 3] zeros;
            array[int[32], 0] empty = {};
            qubit[2] q;
            rz(angles[0]) q[0];
            rx(grid[1][0]) q[0];
            ry(grid[1, 1]) q[1];
            rz(row0[1]) q[1];
            if (zeros[2] == 0) { x q[0]; }
            if (sizeof(grid) == 2 && sizeof(grid, 1) == 2 && sizeof(empty) == 0) { h q[1]; }
        "#;
        let ir = compile_qasm3(src).expect("compile-time arrays should lower cleanly");
        let gates: Vec<(&str, Option<f64>)> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Gate { name, params, .. } => {
                    Some((name.as_str(), params.first().and_then(|p| p.as_const())))
                }
                _ => None,
            })
            .collect();
        assert_eq!(gates.len(), 6);
        assert_eq!(gates[0].0, "rz");
        assert!((gates[0].1.unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert_eq!(gates[1].0, "rx");
        assert!((gates[1].1.unwrap() - 0.75).abs() < 1e-12);
        assert_eq!(gates[2].0, "ry");
        assert!((gates[2].1.unwrap() - 1.0).abs() < 1e-12);
        assert_eq!(gates[3].0, "rz");
        assert!((gates[3].1.unwrap() - 0.5).abs() < 1e-12);
        assert_eq!(gates[4].0, "x");
        assert_eq!(gates[5].0, "h");
    }

    #[test]
    fn supports_array_slicing_for_iteration_and_output() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            array[int[32], 4] idxs = {0, 1, 2, 3};
            array[int[32], 2] sub = idxs[1:2];
            qubit[4] q;
            for int i in sub {
                h q[i];
            }
            output array[int[32], 2] sub;
        "#;
        let ir = compile_qasm3(src).expect("array slicing and for-in-array should lower cleanly");
        let h_qubits: Vec<u32> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Gate { name, qubits, .. } if name == "h" => Some(qubits[0]),
                _ => None,
            })
            .collect();
        assert_eq!(h_qubits, vec![1, 2]);
        let out = ir.instructions.iter().find_map(|i| match i {
            Instruction::Output { name, value, .. } => Some((name.as_str(), value)),
            _ => None,
        });
        assert_eq!(
            out,
            Some(("sub", &ConstVal::Array(vec![ConstVal::Int(1), ConstVal::Int(2)])))
        );
    }

    #[test]
    fn supports_def_with_array_ref_and_dim_eq_params() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            def apply_row(readonly array[float[64], #dim=2] m, qubit q) {
                if (sizeof(m, 0) == 2 && sizeof(m, 1) == 2) {
                    rz(m[1, 0]) q;
                }
            }
            def noop_refs(readonly array[int[32], 2] a, mutable array[int[32], 2] b) {}
            array[float[64], 2, 2] angles = {{0.1, 0.2}, {0.3, 0.4}};
            array[int[32], 2] v = {1, 2};
            qubit[1] q;
            apply_row(angles, q[0]);
            noop_refs(v, v);
        "#;
        let ir = compile_qasm3(src).expect("def with arrayReferenceType params should lower");
        let rz_angles: Vec<f64> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Gate { name, params, .. } if name == "rz" => params[0].as_const(),
                _ => None,
            })
            .collect();
        assert_eq!(rz_angles.len(), 1);
        assert!((rz_angles[0] - 0.3).abs() < 1e-12);
    }

    #[test]
    fn rejects_array_mutation_and_whole_array_reassignment_with_e006() {
        let indexed_mut = r#"
            OPENQASM 3.0;
            array[int[32], 3] a = {1, 2, 3};
            a[1] = 5;
        "#;
        let errs = compile_qasm3(indexed_mut).unwrap_err();
        assert_eq!(errs[0].code, "E006");
        assert!(errs[0].message.contains("array mutation"));

        let whole_mut = r#"
            OPENQASM 3.0;
            array[int[32], 3] a = {1, 2, 3};
            a = {4, 5, 6};
        "#;
        let errs = compile_qasm3(whole_mut).unwrap_err();
        assert_eq!(errs[0].code, "E006");
        assert!(errs[0].message.contains("array mutation"));

        let def_mut = r#"
            OPENQASM 3.0;
            def mutate(mutable array[int[32], 2] a) { a[0] = 9; }
            array[int[32], 2] v = {1, 2};
            mutate(v);
        "#;
        let errs = compile_qasm3(def_mut).unwrap_err();
        assert_eq!(errs[0].code, "E006");
        assert!(errs[0].message.contains("array mutation"));
    }

    #[test]
    fn rejects_array_oob_negative_dim_and_shape_mismatch() {
        let oob = r#"
            OPENQASM 3.0;
            array[int[32], 2] a = {1, 2};
            int x = a[2];
        "#;
        assert_eq!(compile_qasm3(oob).unwrap_err()[0].code, "E003");

        let neg_dim = r#"
            OPENQASM 3.0;
            array[int[32], -1] a;
        "#;
        assert_eq!(compile_qasm3(neg_dim).unwrap_err()[0].code, "E003");

        let mismatch = r#"
            OPENQASM 3.0;
            array[int[32], 3] a = {1, 2};
        "#;
        assert_eq!(compile_qasm3(mismatch).unwrap_err()[0].code, "E004");

        let extra_nesting = r#"
            OPENQASM 3.0;
            array[int[32], 2] a = {{1}, {2}};
        "#;
        assert_eq!(compile_qasm3(extra_nesting).unwrap_err()[0].code, "E004");

        let elem_type_mismatch = r#"
            OPENQASM 3.0;
            array[int[32], 2] a = {true, false};
        "#;
        let errs = compile_qasm3(elem_type_mismatch).unwrap_err();
        assert_eq!(errs[0].code, "E004");
        assert!(errs[0].message.contains("element type mismatch"));

        let huge_uninit = r#"
            OPENQASM 3.0;
            array[int[32], 1000000000] a;
        "#;
        assert_eq!(compile_qasm3(huge_uninit).unwrap_err()[0].code, "E007");
    }

    #[test]
    fn lowers_stretch_declarations_linear_arithmetic_and_delays() {
        let src = r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            stretch a;
            stretch b;
            stretch c = a + b;
            stretch d = 2 * a - b / 2;
            duration start = -0.5 * durationof({ x $0; delay[20ns] $0; }) + a;
            qubit[2] q;
            delay[a] q[0];
            delay[2 * a] q[0];
            delay[a / 2] q[0];
            delay[c] q[1];
            delay[d] q[1];
            delay[start] q[0];
        "#;
        let ir = compile_qasm3(src).expect("stretch linear timing should compile");
        let delays: Vec<&Duration> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Delay { duration, .. } => Some(duration),
                _ => None,
            })
            .collect();
        assert_eq!(delays.len(), 6);
        assert_eq!(delays[0].value, ParamExpr::Symbol("a".into()));
        assert_eq!(
            delays[1].value,
            ParamExpr::Mul(
                Box::new(ParamExpr::Const(2.0)),
                Box::new(ParamExpr::Symbol("a".into()))
            )
        );
        assert_eq!(
            delays[2].value,
            ParamExpr::Div(
                Box::new(ParamExpr::Symbol("a".into())),
                Box::new(ParamExpr::Const(2.0))
            )
        );
        assert_eq!(
            delays[5].value,
            ParamExpr::Add(
                Box::new(ParamExpr::Const(-10.0)),
                Box::new(ParamExpr::Symbol("a".into()))
            )
        );
        // Outer circuit must only have the 2 declared qubits, not mutated by $0 inside durationof.
        assert_eq!(ir.num_qubits, 2);
    }

    #[test]
    fn lowers_durationof_si_loops_boxes_and_stretch_without_include() {
        let src = r#"
            OPENQASM 3.0;
            stretch s;
            duration d_si = durationof({
                x $5;
                delay[10ns] $5;
                delay[2us] $5;
                box {
                    for int i in [0:2] {
                        delay[5ns] $5;
                    }
                }
            });
            duration d_sym = durationof({
                delay[10ns] $0;
                delay[s] $0;
            });
            duration stride = 1us;
            qubit[1] q;
            delay[d_si] q[0];
            delay[d_sym] q[0];
            delay[3 * stride] q[0];
            delay[10dt + 20dt] q[0];
        "#;
        let ir = compile_qasm3(src).expect("durationof should lower without stdgates include");
        // Hardware qubit $5 inside durationof must NOT expand outer num_qubits.
        assert_eq!(ir.num_qubits, 1);
        let delays: Vec<&Duration> = ir
            .instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Delay { duration, .. } => Some(duration),
                _ => None,
            })
            .collect();
        assert_eq!(delays.len(), 4);
        assert_eq!(delays[0].unit, TimeUnit::Ns);
        assert!((delays[0].value.as_const().unwrap() - 2025.0).abs() < 1e-9);
        assert_eq!(
            delays[1].value,
            ParamExpr::Add(
                Box::new(ParamExpr::Const(10.0)),
                Box::new(ParamExpr::Symbol("s".into()))
            )
        );
        assert_eq!(delays[2].unit, TimeUnit::Ns);
        assert!((delays[2].value.as_const().unwrap() - 3000.0).abs() < 1e-9);
        assert_eq!(delays[3].unit, TimeUnit::Dt);
        assert!((delays[3].value.as_const().unwrap() - 30.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_invalid_timing_and_nonlinear_stretch_ops_with_e006() {
        let dt_in_durationof = r#"
            OPENQASM 3.0;
            duration d = durationof({ delay[50dt] $0; });
        "#;
        let errs = compile_qasm3(dt_in_durationof).unwrap_err();
        assert_eq!(errs[0].code, "E006");
        assert!(errs[0].message.contains("dt"));

        let dt_in_duration_var = r#"
            OPENQASM 3.0;
            duration d = 50dt;
        "#;
        assert_eq!(compile_qasm3(dt_in_duration_var).unwrap_err()[0].code, "E006");

        let mixed_dt_si = r#"
            OPENQASM 3.0;
            qubit[1] q;
            delay[10dt + 10ns] q[0];
        "#;
        assert_eq!(compile_qasm3(mixed_dt_si).unwrap_err()[0].code, "E006");

        for bad_expr in [
            "duration d = a * b;",
            "duration d = a / b;",
            "duration d = 1 / a;",
            "duration d = 10ns / a;",
            "duration d = a ** 2;",
            "stretch c = a / 0;",
        ] {
            let src = format!("OPENQASM 3.0;\nstretch a;\nstretch b;\n{bad_expr}\n");
            let errs = compile_qasm3(&src)
                .unwrap_err_or_else_msg(bad_expr);
            assert_eq!(errs[0].code, "E006", "expected E006 for `{bad_expr}`, got {:?}", errs);
        }

        // Direct non-linear ops inside delay[...]
        for bad_delay in [
            "delay[a * b] q[0];",
            "delay[1 / a] q[0];",
            "delay[a / 0] q[0];",
            "delay[a ** 2] q[0];",
        ] {
            let src = format!("OPENQASM 3.0;\nstretch a;\nstretch b;\nqubit[1] q;\n{bad_delay}\n");
            let errs = compile_qasm3(&src).unwrap_err();
            assert_eq!(errs[0].code, "E006", "expected E006 for `{bad_delay}`, got {:?}", errs);
        }

        // Cannot initialize stretch with a concrete duration or declare const stretch
        let bad_init = "OPENQASM 3.0;\nstretch s = 100ns;\n";
        assert_eq!(compile_qasm3(bad_init).unwrap_err()[0].code, "E004");

        let const_stretch = "OPENQASM 3.0;\nstretch a;\nconst stretch b = a;\n";
        assert_eq!(compile_qasm3(const_stretch).unwrap_err()[0].code, "E004");

        // Stretch must not leak into gate rotation angles
        let stretch_as_angle = "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nstretch g;\nqubit[1] q;\nrz(g) q[0];\n";
        assert_eq!(compile_qasm3(stretch_as_angle).unwrap_err()[0].code, "E004");
    }

    trait ExpectErrMsg<E> {
        fn unwrap_err_or_else_msg(self, ctx: &str) -> E;
    }
    impl<T: std::fmt::Debug, E> ExpectErrMsg<E> for Result<T, E> {
        fn unwrap_err_or_else_msg(self, ctx: &str) -> E {
            match self {
                Ok(v) => panic!("expected error for `{ctx}`, but compiled cleanly: {v:?}"),
                Err(e) => e,
            }
        }
    }

    #[test]
    fn compiles_official_alignment_example() {
        let src = include_str!("../../../tests/spec/examples/alignment.qasm");
        let ir = compile_qasm3(src).expect("alignment.qasm should compile cleanly");
        assert_eq!(ir.num_qubits, 3);
        let delay_count = ir
            .instructions
            .iter()
            .filter(|i| matches!(i, Instruction::Delay { .. }))
            .count();
        assert_eq!(delay_count, 2);
    }

    #[test]
    fn compiles_official_defcal_example() {
        let src = include_str!("../../../tests/spec/examples/defcal.qasm");
        let ir = compile_qasm3(src).expect("defcal.qasm should compile cleanly");
        assert_eq!(ir.num_qubits, 2);
        assert!(matches!(
            &ir.instructions[0],
            Instruction::DefcalGrammar { grammar, .. } if grammar == "openpulse"
        ));
        let defcals: Vec<_> = ir
            .instructions
            .iter()
            .filter(|i| matches!(i, Instruction::PulseDefcal { .. }))
            .collect();
        assert_eq!(defcals.len(), 6);

        // `defcal rz(angle[20] theta) q` uses a generic qubit operand (no concrete QubitId)
        assert!(matches!(
            defcals[2],
            Instruction::PulseDefcal { name, qubits, params, return_ty: None, body, .. }
                if name == "rz"
                    && qubits.is_empty()
                    && params == &vec!["angle[20] theta".to_string()]
                    && body == &vec!["shift_phase drive(q), -theta;".to_string()]
        ));

        // `defcal measure $0 -> bit` captures return_ty and body lines
        assert!(matches!(
            defcals[3],
            Instruction::PulseDefcal { name, qubits, return_ty: Some(rt), body, .. }
                if name == "measure" && qubits == &vec![0] && rt == "bit" && body.len() == 6
        ));

        // `defcal zx90_ix $0, $1` strips inline comments from body
        assert!(matches!(
            defcals[4],
            Instruction::PulseDefcal { name, qubits, body, .. }
                if name == "zx90_ix"
                    && qubits == &vec![0, 1]
                    && body.len() == 1
                    && !body[0].contains("uses a non-default")
        ));
    }

    #[test]
    fn pulse_defcal_touches_qubits_for_linter_and_registers_gate() {
        let src = r#"
            OPENQASM 3.0;
            defcalgrammar "openpulse";
            cal { frame d0 = newframe($0); }
            qubit[1] q;
            defcal custom_pulse q[0] { play d0, gaussian(...); }
            custom_pulse q[0];
        "#;
        let report = lint_source(src, None);
        assert!(
            !report.has_errors(),
            "unexpected lint errors: {:?}",
            report.diagnostics
        );
        assert!(
            !report.diagnostics.iter().any(|d| d.code == "W002"),
            "calibrated qubit should not trigger W002: {:?}",
            report.diagnostics
        );
    }
}
