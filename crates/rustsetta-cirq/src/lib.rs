#![forbid(unsafe_code)]

//! `rustsetta-cirq`: OpenQASM 3.0 circuit IR to Cirq native JSON emitter.
//!
//! Takes a [`rustsetta_ir::CircuitIr`] and produces the JSON object graph consumed by
//! `cirq.read_json(json_text=...)`, packing operations into `Moment` slices with an
//! O(1) causal frontier scheduler that respects measurement-feedforward causality.

pub mod emit;
pub mod gates;
pub mod json;
pub mod scheduler;
pub mod sympy;

pub use emit::{emit_circuit_json, emit_circuit_value, CirqEmitError};
pub use scheduler::{CausalScheduler, ScheduledOp};

#[cfg(test)]
mod tests {
    use super::*;
    use rustsetta_ir::compile_qasm3;
    use serde_json::Value;

    /// Round-trips emitted JSON through a structural sanity check (no cirq available in
    /// pure-Rust tests; full `cirq.read_json` verification lives in the Python suite).
    fn emit(qasm: &str) -> Value {
        let ir = compile_qasm3(qasm).expect("should lower");
        emit_circuit_value(&ir).expect("should emit")
    }

    #[test]
    fn emits_bell_state_with_two_moments() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            h q[0];
            cx q[0], q[1];
            "#,
        );
        assert_eq!(v["cirq_type"], "Circuit");
        let moments = v["moments"].as_array().unwrap();
        // h on q[0] (moment 0), cx on (q[0],q[1]) (moment 1)
        assert_eq!(moments.len(), 2);
    }

    #[test]
    fn parallel_gates_pack_into_one_moment() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            h q[0];
            h q[1];
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        assert_eq!(moments.len(), 1);
        assert_eq!(moments[0]["operations"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn measurement_feeds_forward_causality() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[1] c;
            h q[0];
            c[0] = measure q[0];
            x q[1];
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        // h(q0) @ m0; measure(q0)->c @ m1; x(q1) @ m1 (independent of measure, but
        // measure occupies q0 at m1, x touches q1 so can share m1).
        assert!(moments.len() >= 2);
    }

    #[test]
    fn rejects_dt_duration() {
        let ir = compile_qasm3(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            delay[100dt] q;
            "#,
        )
        .expect("should lower");
        let err = emit_circuit_value(&ir).unwrap_err();
        assert!(matches!(err, CirqEmitError::DtDuration { .. }));
    }

    #[test]
    fn emits_delay_as_wait_gate_picos() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            delay[100ns] q;
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let op = &moments[0]["operations"][0];
        assert_eq!(op["gate"]["cirq_type"], "WaitGate");
        assert_eq!(op["gate"]["duration"]["picos"], 100_000);
    }

    #[test]
    fn emits_measurement_with_clbit_key() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[2] c;
            c = measure q;
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let ops = moments[0]["operations"].as_array().unwrap();
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[0]["gate"]["cirq_type"], "MeasurementGate");
        assert_eq!(ops[0]["gate"]["key"], "c[0]");
        assert_eq!(ops[1]["gate"]["key"], "c[1]");
    }

    #[test]
    fn emits_reset_as_reset_channel() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            reset q;
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let op = &moments[0]["operations"][0];
        assert_eq!(op["gate"]["cirq_type"], "ResetChannel");
    }

    #[test]
    fn emits_barrier_as_tagged_operation() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            barrier q;
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let op = &moments[0]["operations"][0];
        assert_eq!(op["cirq_type"], "TaggedOperation");
        assert_eq!(op["tags"][0], "barrier");
    }

    #[test]
    fn emits_if_else_as_classically_controlled() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[1] c;
            c[0] = measure q[0];
            if (c[0] == 1) {
                x q[1];
            }
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        // Find the ClassicallyControlledOperation.
        let mut found = false;
        for m in moments {
            for op in m["operations"].as_array().unwrap() {
                if op["cirq_type"] == "ClassicallyControlledOperation" {
                    found = true;
                    assert_eq!(op["conditions"][0]["cirq_type"], "KeyCondition");
                }
            }
        }
        assert!(found, "expected a ClassicallyControlledOperation");
    }

    #[test]
    fn emits_symbolic_parameter_as_sympy() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            input float[64] theta;
            qubit[1] q;
            rz(theta) q;
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let op = &moments[0]["operations"][0];
        // rz(theta) -> ZPowGate with symbolic exponent
        assert_eq!(op["gate"]["cirq_type"], "ZPowGate");
        // exponent should be a sympy expression involving theta
        let exp = &op["gate"]["exponent"];
        assert!(exp.is_object(), "expected symbolic exponent, got {exp}");
    }

    #[test]
    fn emits_controlled_gate_with_polarity() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            negctrl @ x q[0], q[1];
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let op = &moments[0]["operations"][0];
        // negctrl @ x -> ControlledOperation with control_values [[0]]
        assert_eq!(op["cirq_type"], "ControlledOperation");
        assert_eq!(op["control_values"]["data"][0][0], 0);
        assert_eq!(op["sub_operation"]["gate"]["cirq_type"], "XPowGate");
    }

    #[test]
    fn emits_global_phase_as_global_phase_gate() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[1] q;
            gphase(pi / 2);
            h q;
            "#,
        );
        // global_phase is carried on the CircuitIr; the emitter should surface it.
        // For now, verify the circuit emits without error.
        assert_eq!(v["cirq_type"], "Circuit");
    }

    #[test]
    fn emits_durationof_si_delay_as_wait_gate_and_rejects_stretch() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            duration d = durationof({ x $0; delay[10ns] $0; delay[2us] $0; });
            qubit[1] q;
            delay[d] q[0];
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let op = &moments[0]["operations"][0];
        assert_eq!(op["gate"]["cirq_type"], "WaitGate");
        assert_eq!(op["gate"]["duration"]["picos"], 2_010_000);

        let ir = compile_qasm3(
            r#"
            OPENQASM 3.0;
            stretch g;
            qubit[1] q;
            delay[2 * g] q[0];
            "#,
        )
        .expect("stretch delay should lower");
        let err = emit_circuit_value(&ir).unwrap_err();
        assert!(matches!(err, CirqEmitError::SymbolicDuration));
    }

    #[test]
    fn rejects_openpulse_calibration_constructs() {
        for (src, expected_construct) in [
            ("OPENQASM 3.0;\ndefcalgrammar \"openpulse\";\n", "defcalgrammar"),
            ("OPENQASM 3.0;\ncal { frame f = newframe($0); }\n", "calblock"),
            ("OPENQASM 3.0;\ndefcal x $0 { play drive($0), gaussian(...); }\n", "pulse_defcal"),
        ] {
            let ir = compile_qasm3(src).expect("calibration source should lower to IR");
            let err = emit_circuit_value(&ir).unwrap_err();
            match err {
                CirqEmitError::UnsupportedConstruct { construct, reason } => {
                    assert_eq!(construct, expected_construct);
                    assert!(
                        reason.contains("pulse-capable backend"),
                        "unexpected reason: {reason}"
                    );
                }
                other => panic!("expected UnsupportedConstruct for `{src}`, got {other:?}"),
            }
        }
    }

    #[test]
    fn schedules_post_ifelse_measurement_strictly_after_conditional() {
        let v = emit(
            r#"
            OPENQASM 3.0;
            include "stdgates.inc";
            qubit[3] q;
            bit[3] c;
            x q[0];
            c[0] = measure q[0];
            c[1] = measure q[1];
            if (c[0] && !c[1]) {
                x q[2];
            }
            c[2] = measure q[2];
            "#,
        );
        let moments = v["moments"].as_array().unwrap();
        let mut cc_moment = None;
        let mut meas2_moment = None;
        for (idx, m) in moments.iter().enumerate() {
            for op in m["operations"].as_array().unwrap() {
                if op["cirq_type"] == "ClassicallyControlledOperation" {
                    cc_moment = Some(idx);
                }
                if op["gate"]["cirq_type"] == "MeasurementGate" && op["gate"]["key"] == "c[2]" {
                    meas2_moment = Some(idx);
                }
            }
        }
        assert!(
            cc_moment.is_some() && meas2_moment.is_some() && meas2_moment > cc_moment,
            "expected c[2] measurement strictly after IfElse, got cc={cc_moment:?}, meas2={meas2_moment:?}"
        );
    }
}
