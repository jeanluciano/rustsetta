//! Cirq native JSON circuit emitter.
//!
//! Converts a [`CircuitIr`] (produced by `rustsetta-ir`) into the JSON object graph that
//! `cirq.read_json(json_text=...)` consumes, using the O(1) causal frontier scheduler to
//! pack operations into `Moment` slices while respecting measurement-feedforward causality.

use crate::cirq_obj;
use crate::gates::{map_atomic_gate, pow_gate};
use crate::json::{arr, b, f, i, s};
use crate::scheduler::{schedule_block, CausalScheduler, ScheduledOp};
use rustsetta_ir::{
    CircuitIr, ClbitId, ControlPolarity, Duration, GateModifiers, Instruction, ParamExpr,
    QubitId,
};
use serde_json::Value;

/// Errors that can occur while emitting a Cirq circuit.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CirqEmitError {
    /// A gate name is not a recognized atomic standard gate and cannot be serialized.
    #[error("gate '{name}' is not a recognized atomic standard gate; Cirq cannot represent unknown hardware gates in v0.1")]
    UnknownGate { name: String },
    /// A `dt`-unit duration cannot be expressed in Cirq's picosecond-only `Duration`.
    #[error("duration '{value}{unit}' uses hardware-dependent 'dt' units, which Cirq cannot represent (only SI units map to picoseconds)")]
    DtDuration { value: f64, unit: String },
    /// A symbolic duration cannot be converted to a concrete picosecond value.
    #[error("duration value is symbolic and cannot be serialized to a concrete picosecond count")]
    SymbolicDuration,
    /// A gate modifier (e.g. `pow(k)`) cannot be applied to the target gate in a way
    /// Cirq can represent. Emitting the un-modified gate would produce a wrong unitary,
    /// so emission is refused instead.
    #[error("{reason}")]
    UnsupportedModifier { reason: String },
    /// The emitted JSON object graph failed to serialize to a string.
    #[error("failed to serialize circuit JSON: {reason}")]
    Serialization { reason: String },
    /// A construct that parses and lowers but has no Cirq representation yet.
    #[error("construct '{construct}' is not supported by the Cirq emitter: {reason}")]
    UnsupportedConstruct { construct: String, reason: String },
}
/// Emits a [`CircuitIr`] as a Cirq native JSON string.
pub fn emit_circuit_json(ir: &CircuitIr) -> Result<String, CirqEmitError> {
    let value = emit_circuit_value(ir)?;
    serde_json::to_string(&value)
        .map_err(|e| CirqEmitError::Serialization { reason: e.to_string() })
}

/// Emits a [`CircuitIr`] as a Cirq native JSON [`Value`].
pub fn emit_circuit_value(ir: &CircuitIr) -> Result<Value, CirqEmitError> {
    let moments = schedule(ir);
    let mut moment_jsons = Vec::with_capacity(moments.len());
    for ops in &moments {
        let mut op_jsons = emit_moment(ops, ir)?;
        // The circuit's accumulated global phase is emitted as a zero-qubit
        // GlobalPhaseGate in the first moment (Cirq has no circuit-level phase field).
        // `global_phase_op` already returns None for a zero phase.
        if moment_jsons.is_empty() {
            if let Some(phase_op) = global_phase_op(&ir.global_phase) {
                op_jsons.push(phase_op);
            }
        }
        moment_jsons.push(cirq_obj! {
            "cirq_type" => s("Moment"),
            "operations" => arr(op_jsons),
        });
    }
    // If there were no moments but a global phase exists, emit a single moment for it.
    if moment_jsons.is_empty() {
        if let Some(phase_op) = global_phase_op(&ir.global_phase) {
            moment_jsons.push(cirq_obj! {
                "cirq_type" => s("Moment"),
                "operations" => arr(vec![phase_op]),
            });
        }
    }
    Ok(cirq_obj! {
        "cirq_type" => s("Circuit"),
        "moments" => arr(moment_jsons),
    })
}

/// Builds a zero-qubit GlobalPhaseGate operation for a non-zero global phase, or `None`.
fn global_phase_op(phase: &ParamExpr) -> Option<Value> {
    let x = phase.as_const()?;
    if x == 0.0 {
        return None;
    }
    Some(global_phase_gate_op(x))
}

/// Builds a zero-qubit GlobalPhaseGate operation with coefficient `e^{i·angle}`.
fn global_phase_gate_op(angle: f64) -> Value {
    let coefficient = cirq_obj! {
        "cirq_type" => s("complex"),
        "real" => f(angle.cos()),
        "imag" => f(angle.sin()),
    };
    cirq_obj! {
        "cirq_type" => s("GateOperation"),
        "gate" => cirq_obj! {
            "cirq_type" => s("GlobalPhaseGate"),
            "coefficient" => coefficient,
        },
        "qubits" => arr(vec![]),
    }
}

/// Runs the causal scheduler over the circuit.
fn schedule(ir: &CircuitIr) -> Vec<Vec<ScheduledOp>> {
    let mut scheduler = CausalScheduler::new(ir.num_qubits, ir.num_clbits);
    let mut moments = schedule_block(&mut scheduler, &ir.instructions);
    let target = moments.len().max(scheduler.num_moments());
    moments.resize_with(target, Vec::new);
    moments
}

/// Emits all operations in a single moment, flattening any compensation wrappers.
fn emit_moment(ops: &[ScheduledOp], ir: &CircuitIr) -> Result<Vec<Value>, CirqEmitError> {
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        emit_instruction_into(&op.instruction, ir, &mut out)?;
    }
    Ok(out)
}

/// Emits a single IR instruction, appending zero or more operation JSONs to `out`.
///
/// Appending (rather than returning one op) lets controlled-U phase compensation ops be
/// emitted as separate operations in the same moment.
fn emit_instruction_into(
    instr: &Instruction,
    ir: &CircuitIr,
    out: &mut Vec<Value>,
) -> Result<(), CirqEmitError> {
    match instr {
        Instruction::Gate {
            name,
            params,
            qubits,
            modifiers,
            ..
        } => emit_gate_into(name, params, qubits, modifiers, out)?,
        Instruction::Measure {
            qubit, clbit, ..
        } => {
            out.push(emit_measure(*qubit, *clbit, ir));
        }
        Instruction::Reset { qubit, .. } => {
            out.push(emit_reset(*qubit));
        }
        Instruction::Barrier { qubits, .. } => {
            out.push(emit_barrier(qubits));
        }
        Instruction::Delay {
            duration, qubits, ..
        } => {
            out.push(emit_delay(duration, qubits)?);
        }
        Instruction::IfElse {
            condition,
            then_body,
            else_body,
            ..
        } => {
            out.push(emit_if_else(condition, then_body, else_body, ir)?);
        }
        Instruction::While { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "while".to_string(),
                reason: "while loops are not representable in Cirq v0.1".to_string(),
            });
        }
        Instruction::Switch { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "switch".to_string(),
                reason: "switch statements are not representable in Cirq v0.1".to_string(),
            });
        }
        Instruction::DefcalStub { .. } => {
            // defcal stubs are calibration metadata with no unitary semantics; emit nothing.
        }
        Instruction::Nop { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "nop".to_string(),
                reason: "no-op nodes have no Cirq representation".to_string(),
            });
        }
        Instruction::Box { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "box".to_string(),
                reason: "box containers are not representable in Cirq v0.1".to_string(),
            });
        }
        Instruction::End { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "end".to_string(),
                reason: "end statements have no Cirq representation".to_string(),
            });
        }
        Instruction::Output { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "output".to_string(),
                reason: "output declarations have no Cirq representation".to_string(),
            });
        }
        Instruction::DefcalGrammar { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "defcalgrammar".to_string(),
                reason: "defcal grammar is not representable in Cirq v0.1".to_string(),
            });
        }
        Instruction::CalBlock { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "calblock".to_string(),
                reason: "calibration blocks have no Cirq representation".to_string(),
            });
        }
        Instruction::PulseDefcal { .. } => {
            return Err(CirqEmitError::UnsupportedConstruct {
                construct: "pulsedecal".to_string(),
                reason: "pulse defcals are not representable in Cirq v0.1".to_string(),
            });
        }
    }
    Ok(())
}

/// Emits a gate instruction (with controls and modifiers) into `out`.
fn emit_gate_into(
    name: &str,
    params: &[ParamExpr],
    qubits: &[QubitId],
    modifiers: &GateModifiers,
    out: &mut Vec<Value>,
) -> Result<(), CirqEmitError> {
    let mapped = map_atomic_gate(name, params, modifiers)
        .ok_or_else(|| CirqEmitError::UnknownGate {
            name: name.to_string(),
        })?
        .map_err(|reason| CirqEmitError::UnsupportedModifier { reason })?;

    // The IR lays out control wires first (from `ctrl @`/`negctrl @` modifiers), then any
    // inherent-control gate's control wire, then targets. `mapped.controls` carries the
    // combined polarity list; its length is the number of leading control wires.
    let n_ctrl = mapped.controls.len();
    if qubits.len() < n_ctrl {
        return Err(CirqEmitError::UnknownGate {
            name: format!("{name} (expected {n_ctrl} control qubit(s), got {})", qubits.len()),
        });
    }
    let (controls, targets) = qubits.split_at(n_ctrl);
    let target_qubits: Vec<Value> = targets.iter().map(|&q| line_qubit(q)).collect();

    let op = if mapped.controls.is_empty() {
        gate_operation(mapped.gate, &target_qubits)
    } else {
        controlled_operation(mapped.gate, controls, &mapped.controls, &target_qubits)
    };

    // Gates that need extra ops on control wire 0 (controlled-U phase compensation, or the
    // `cu` gate's γ phase) cannot share a Cirq moment with the controlled gate: both touch
    // wire 0, and Cirq rejects overlapping operations in one moment. Wrap the whole emission
    // in a nested `CircuitOperation` whose inner moments place each op group separately.
    if !mapped.pre_control_ops.is_empty() || mapped.cu_gamma.is_some() {
        let mut inner_moments: Vec<Value> = Vec::new();

        // Moment 0: the cu gate's γ phase p(γ) on control wire 0.
        if let Some(gamma) = mapped.cu_gamma {
            let z = pow_gate("ZPowGate", gamma / std::f64::consts::PI, 0.0);
            inner_moments.push(moment_json(vec![gate_operation(z, &[line_qubit(controls[0])])]));
        }

        // Moment 1..: each pre-control compensation op on control wire 0, one per moment.
        for comp in &mapped.pre_control_ops {
            inner_moments.push(moment_json(vec![gate_operation(
                comp.clone(),
                &[line_qubit(controls[0])],
            )]));
        }

        // Final moment: the (controlled) gate itself.
        inner_moments.push(moment_json(vec![op]));

        let frozen = cirq_obj! {
            "cirq_type" => s("FrozenCircuit"),
            "moments" => arr(inner_moments),
        };
        out.push(circuit_operation(frozen));
        return Ok(());
    }

    // Uncontrolled-U global-phase compensation: PhasedXZGate = e^{iθ/2} U, so emit a
    // 0-qubit GlobalPhaseGate(e^{-iθ/2}) to recover the exact OpenQASM U unitary. A
    // 0-qubit op never overlaps with the gate, so it shares the moment safely.
    if let Some(angle) = mapped.global_phase_compensation {
        out.push(global_phase_gate_op(angle));
    }
    out.push(op);
    Ok(())
}

/// Builds a `Moment` JSON object wrapping a list of operation JSONs.
fn moment_json(ops: Vec<Value>) -> Value {
    cirq_obj! {
        "cirq_type" => s("Moment"),
        "operations" => arr(ops),
    }
}

/// Builds a `ControlledOperation` JSON wrapping a base gate with explicit control wires
/// and per-control polarities.
fn controlled_operation(
    gate: Value,
    controls: &[QubitId],
    polarities: &[ControlPolarity],
    targets: &[Value],
) -> Value {
    let control_qubits: Vec<Value> = controls.iter().map(|&q| line_qubit(q)).collect();
    let control_values: Vec<Value> = polarities
        .iter()
        .map(|p| match p {
            ControlPolarity::Pos => arr(vec![i(1)]),
            ControlPolarity::Neg => arr(vec![i(0)]),
        })
        .collect();
    cirq_obj! {
        "cirq_type" => s("ControlledOperation"),
        "controls" => arr(control_qubits),
        "control_values" => cirq_obj! {
            "cirq_type" => s("ProductOfSums"),
            "data" => arr(control_values),
        },
        "sub_operation" => gate_operation(gate, targets),
    }
}

/// Emits a measurement instruction.
fn emit_measure(qubit: QubitId, clbit: Option<ClbitId>, ir: &CircuitIr) -> Value {
    let key = match clbit {
        Some(c) => clbit_key(c, ir),
        None => String::new(),
    };
    let gate = cirq_obj! {
        "cirq_type" => s("MeasurementGate"),
        "num_qubits" => i(1),
        "key" => s(key),
        "invert_mask" => arr(vec![]),
    };
    gate_operation(gate, &[line_qubit(qubit)])
}

/// Emits a reset instruction.
fn emit_reset(qubit: QubitId) -> Value {
    let gate = cirq_obj! {
        "cirq_type" => s("ResetChannel"),
        "dimension" => i(2),
    };
    gate_operation(gate, &[line_qubit(qubit)])
}

/// Emits a barrier instruction as a tagged operation.
fn emit_barrier(qubits: &[QubitId]) -> Value {
    // Cirq 1.x removed the standalone Barrier op; the canonical replacement is a
    // TaggedOperation wrapping an identity gate, tagged "barrier".
    let num_qubits = qubits.len().max(1);
    let qubit_jsons: Vec<Value> = if qubits.is_empty() {
        vec![line_qubit(0)]
    } else {
        qubits.iter().map(|&q| line_qubit(q)).collect()
    };
    let sub = gate_operation(
        cirq_obj! {"cirq_type" => s("IdentityGate"), "num_qubits" => i(num_qubits as i64)},
        &qubit_jsons,
    );
    cirq_obj! {
        "cirq_type" => s("TaggedOperation"),
        "sub_operation" => sub,
        "tags" => arr(vec![s("barrier")]),
    }
}

/// Emits a delay instruction as a WaitGate.
fn emit_delay(duration: &Duration, qubits: &[QubitId]) -> Result<Value, CirqEmitError> {
    let picos = duration_to_picos(duration)?;
    let gate = cirq_obj! {
        "cirq_type" => s("WaitGate"),
        "duration" => cirq_obj! {
            "cirq_type" => s("Duration"),
            "picos" => i(picos),
        },
    };
    Ok(gate_operation(
        gate,
        &qubits.iter().map(|&q| line_qubit(q)).collect::<Vec<_>>(),
    ))
}

/// Converts a [`Duration`] to picoseconds, rejecting `dt` and symbolic values.
fn duration_to_picos(duration: &Duration) -> Result<i64, CirqEmitError> {
    let value = duration
        .value
        .as_const()
        .ok_or(CirqEmitError::SymbolicDuration)?;
    match duration.unit.picos_multiplier() {
        Some(mult) => Ok((value * mult).round() as i64),
        None => Err(CirqEmitError::DtDuration {
            value,
            unit: duration.unit.as_str().to_string(),
        }),
    }
}

/// Emits an IfElse instruction as a ClassicallyControlledOperation.
///
/// When both branches are present, each is wrapped in its own
/// `ClassicallyControlledOperation` guarded by the condition and its negation
/// respectively, so the two branches are mutually exclusive at runtime. Nesting
/// both bodies into a single unguarded sub-circuit (as an earlier revision did)
/// would run them sequentially, which is wrong.
fn emit_if_else(
    condition: &rustsetta_ir::ClassicalCondition,
    then_body: &[Instruction],
    else_body: &[Instruction],
    ir: &CircuitIr,
) -> Result<Value, CirqEmitError> {
    let conditions = emit_condition(condition, ir)?;

    // Then-only: a single classically controlled operation over the then body.
    if else_body.is_empty() {
        let sub_moments =
            schedule_block(&mut CausalScheduler::new(ir.num_qubits, ir.num_clbits), then_body);
        let body_json = emit_body_moments(&sub_moments, ir)?;
        let circuit_op = circuit_operation(body_json);
        return Ok(cirq_obj! {
            "cirq_type" => s("ClassicallyControlledOperation"),
            "conditions" => arr(conditions),
            "sub_operation" => circuit_op,
        });
    }

    // If/else: two classically controlled operations over complementary conditions,
    // placed in one sub-circuit. Exactly one branch runs depending on the measurement.
    let negated = negate_condition(condition, ir)?;
    let then_op = classically_controlled_op(&conditions, then_body, ir)?;
    let else_op = classically_controlled_op(&negated, else_body, ir)?;

    // Represent the two guarded branches as two moments, each holding one controlled op.
    // We build the sub-circuit JSON directly rather than via the scheduler, because the
    // scheduler works on IR instructions, not on already-emitted operation JSON.
    let mut moment_jsons = Vec::new();
    moment_jsons.push(cirq_obj! {
        "cirq_type" => s("Moment"),
        "operations" => arr(vec![then_op]),
    });
    moment_jsons.push(cirq_obj! {
        "cirq_type" => s("Moment"),
        "operations" => arr(vec![else_op]),
    });
    let body_json = cirq_obj! {
        "cirq_type" => s("FrozenCircuit"),
        "moments" => arr(moment_jsons),
    };

    // The two guarded branches ARE the sub-circuit; no outer wrapper is needed
    // because each branch already carries its own complementary condition.
    Ok(circuit_operation(body_json))
}

/// Wraps a branch body in a `ClassicallyControlledOperation` guarded by `conditions`.
fn classically_controlled_op(
    conditions: &[Value],
    body: &[Instruction],
    ir: &CircuitIr,
) -> Result<Value, CirqEmitError> {
    let sub_moments = schedule_block(&mut CausalScheduler::new(ir.num_qubits, ir.num_clbits), body);
    let body_json = emit_body_moments(&sub_moments, ir)?;
    let circuit_op = circuit_operation(body_json);
    Ok(cirq_obj! {
        "cirq_type" => s("ClassicallyControlledOperation"),
        "conditions" => arr(conditions.to_vec()),
        "sub_operation" => circuit_op,
    })
}

/// Returns the Cirq condition JSON for the logical negation of `condition`.
fn negate_condition(
    condition: &rustsetta_ir::ClassicalCondition,
    ir: &CircuitIr,
) -> Result<Vec<Value>, CirqEmitError> {
    use rustsetta_ir::ClassicalCondition;
    match condition {
        ClassicalCondition::BitEq { clbit, expected } => Ok(emit_condition(
            &ClassicalCondition::BitEq { clbit: *clbit, expected: !*expected },
            ir,
)?),
        // A negated multi-bit register equality is not expressible as a single Cirq
        // condition. The lowerer rejects `!=` on multi-bit registers (E006), so a
        // negated RegEq should not reach the emitter; return the positive condition's
        // negation per-bit only when the register is a single bit, else empty (never runs).
        ClassicalCondition::RegEq { clbits, expected, .. } if clbits.len() == 1 => {
            let bit = (expected & 1) == 0;
            Ok(emit_condition(
                &ClassicalCondition::BitEq { clbit: clbits[0], expected: bit },
                ir,
            )?)
        }
        ClassicalCondition::RegEq { .. } => Ok(Vec::new()),
        ClassicalCondition::Not(x) => emit_condition(x, ir),
        ClassicalCondition::And(..) => Err(CirqEmitError::UnsupportedConstruct {
            construct: "not".into(),
            reason: "negated conjunction requires disjunction (De Morgan), which Cirq cannot express".into(),
        }),
        ClassicalCondition::Or(a, b) => {
            let mut v = emit_condition(&ClassicalCondition::Not(a.clone()), ir)?;
            v.extend(emit_condition(&ClassicalCondition::Not(b.clone()), ir)?);
            Ok(v)
        }
        ClassicalCondition::IntCmp { .. } => Err(CirqEmitError::UnsupportedConstruct {
            construct: "int_cmp".into(),
            reason: "integer comparison conditions require runtime classical evaluation".into(),
        }),
    }
}

/// Emits a [`rustsetta_ir::ClassicalCondition`] as a list of Cirq condition JSON objects.
fn emit_condition(
    condition: &rustsetta_ir::ClassicalCondition,
    ir: &CircuitIr,
) -> Result<Vec<Value>, CirqEmitError> {
    use rustsetta_ir::ClassicalCondition;
    match condition {
        ClassicalCondition::BitEq { clbit, expected } => {
            let key = clbit_key(*clbit, ir);
            if *expected {
                Ok(vec![cirq_obj! {
                    "cirq_type" => s("KeyCondition"),
                    "key" => measurement_key(&key),
                    "index" => i(-1),
                }])
            } else {
                // bit != 1  <=>  (bit & 1) != 1
                Ok(vec![cirq_obj! {
                    "cirq_type" => s("BitMaskKeyCondition"),
                    "key" => measurement_key(&key),
                    "index" => i(-1),
                    "target_value" => i(1),
                    "equal_target" => b(false),
                    "bitmask" => i(1),
                }])
            }
        }
        ClassicalCondition::RegEq { clbits, expected, .. } => {
            // Register equality: conjunction of per-bit equalities over the measured bits.
            Ok(clbits
                .iter()
                .enumerate()
                .map(|(bit_index, &clbit)| {
                    let key = clbit_key(clbit, ir);
                    let bit_value = (expected >> bit_index) & 1;
                    cirq_obj! {
                        "cirq_type" => s("BitMaskKeyCondition"),
                        "key" => measurement_key(&key),
                        "index" => i(-1),
                        "target_value" => i(bit_value as i64),
                        "equal_target" => b(true),
                        "bitmask" => i(1),
                    }
                })
                .collect())
        }
        ClassicalCondition::And(a, b) => {
            let mut v = emit_condition(a, ir)?;
            v.extend(emit_condition(b, ir)?);
            Ok(v)
        }
        ClassicalCondition::Not(x) => match x.as_ref() {
            ClassicalCondition::BitEq { clbit, expected } => Ok(emit_condition(
                &ClassicalCondition::BitEq { clbit: *clbit, expected: !*expected },
                ir,
            )?),
            ClassicalCondition::RegEq { .. } => Err(CirqEmitError::UnsupportedConstruct {
                construct: "not".into(),
                reason: "negated multi-bit register equality".into(),
            }),
            ClassicalCondition::Not(inner) => emit_condition(inner, ir),
            ClassicalCondition::Or(a, b) => {
                let mut v = emit_condition(&ClassicalCondition::Not(a.clone()), ir)?;
                v.extend(emit_condition(&ClassicalCondition::Not(b.clone()), ir)?);
                Ok(v)
            }
            ClassicalCondition::And(..) => Err(CirqEmitError::UnsupportedConstruct {
                construct: "not".into(),
                reason: "negated conjunction requires disjunction (De Morgan), which Cirq cannot express".into(),
            }),
            ClassicalCondition::IntCmp { .. } => Err(CirqEmitError::UnsupportedConstruct {
                construct: "int_cmp".into(),
                reason: "integer comparison conditions require runtime classical evaluation".into(),
            }),
        },
        ClassicalCondition::Or(..) => Err(CirqEmitError::UnsupportedConstruct {
            construct: "or".into(),
            reason: "Cirq classically-controlled operations are conjunctions only".into(),
        }),
        ClassicalCondition::IntCmp { .. } => Err(CirqEmitError::UnsupportedConstruct {
            construct: "int_cmp".into(),
            reason: "integer comparison conditions require runtime classical evaluation".into(),
        }),
    }
}

/// Emits a list of moments as a FrozenCircuit JSON object.
fn emit_body_moments(moments: &[Vec<ScheduledOp>], ir: &CircuitIr) -> Result<Value, CirqEmitError> {
    let mut moment_jsons = Vec::with_capacity(moments.len());
    for ops in moments {
        let op_jsons = emit_moment(ops, ir)?;
        moment_jsons.push(cirq_obj! {
            "cirq_type" => s("Moment"),
            "operations" => arr(op_jsons),
        });
    }
    Ok(cirq_obj! {
        "cirq_type" => s("FrozenCircuit"),
        "moments" => arr(moment_jsons),
    })
}

/// Wraps a FrozenCircuit in a CircuitOperation with the standard VAL indirection.
fn circuit_operation(frozen_circuit: Value) -> Value {
    cirq_obj! {
        "cirq_type" => s("CircuitOperation"),
        "circuit" => cirq_obj! {
            "cirq_type" => s("VAL"),
            "key" => i(0),
            "val" => frozen_circuit,
        },
        "repetitions" => i(1),
        "qubit_map" => arr(vec![]),
        "measurement_key_map" => cirq_obj! {},
        "param_resolver" => cirq_obj! {
            "cirq_type" => s("ParamResolver"),
            "param_dict" => arr(vec![]),
        },
        "repetition_ids" => Value::Null,
        "use_repetition_ids" => b(false),
        "parent_path" => arr(vec![]),
    }
}

/// Builds a GateOperation JSON wrapping a gate and its qubits.
fn gate_operation(gate: Value, qubits: &[Value]) -> Value {
    cirq_obj! {
        "cirq_type" => s("GateOperation"),
        "gate" => gate,
        "qubits" => arr(qubits.to_vec()),
    }
}

/// Builds a LineQubit JSON object.
fn line_qubit(q: QubitId) -> Value {
    cirq_obj! {
        "cirq_type" => s("LineQubit"),
        "x" => i(q as i64),
    }
}

/// Builds a MeasurementKey JSON object.
fn measurement_key(name: &str) -> Value {
    cirq_obj! {
        "cirq_type" => s("MeasurementKey"),
        "name" => s(name),
        "path" => arr(vec![]),
    }
}

/// Computes the measurement key name for a classical bit.
///
/// For a register of length 1, the key is the register name; otherwise `name[index]`.
fn clbit_key(clbit: ClbitId, ir: &CircuitIr) -> String {
    for reg in &ir.cregs {
        if clbit >= reg.start && clbit < reg.start + reg.len {
            return if reg.len == 1 {
                reg.name.clone()
            } else {
                format!("{}[{}]", reg.name, clbit - reg.start)
            };
        }
    }
    format!("${clbit}")
}
