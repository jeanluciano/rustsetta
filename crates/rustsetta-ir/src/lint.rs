use crate::diag::{Diagnostic, LintReport};
use crate::ir::{CircuitIr, CompileLimits, Instruction, QubitId};
use crate::lower::lower_parsed_source;
use rustsetta_syntax::{parse_qasm3_source, SourceMap, SourceSpan};
use std::collections::HashSet;

pub fn lint_source(source: &str, basis_gates: Option<&[String]>) -> LintReport {
    lint_source_with_limits(source, basis_gates, CompileLimits::default())
}

pub fn lint_source_with_limits(
    source: &str,
    basis_gates: Option<&[String]>,
    limits: CompileLimits,
) -> LintReport {
    let parsed = parse_qasm3_source(source);
    let ir = match lower_parsed_source(&parsed, limits) {
        Ok(ir) => ir,
        Err(errors) => {
            let rendered = format_diagnostics(&errors, &parsed.source_map);
            return LintReport {
                diagnostics: errors,
                rendered,
            };
        }
    };

    let mut diags = Vec::new();
    let mut seen_keys: HashSet<(&'static str, SourceSpan)> = HashSet::new();
    let mut touched_qubits: HashSet<QubitId> = HashSet::new();
    let mut measured_qubits: HashSet<QubitId> = HashSet::new();

    lint_block(
        &ir.instructions,
        basis_gates,
        &parsed.source_map,
        &mut touched_qubits,
        &mut measured_qubits,
        &mut seen_keys,
        &mut diags,
    );

    for q in 0..ir.num_qubits {
        let decl_span = ir
            .qubit_decl_spans
            .get(q as usize)
            .copied()
            .unwrap_or_default();
        let q_label = format_qubit_name(&ir, q);

        if !touched_qubits.contains(&q) {
            diags.push(Diagnostic::warning(
                "W002",
                format!("Qubit {q_label} is declared but never used"),
                decl_span,
                &parsed.source_map,
                Some("Remove unused qubits to reduce simulation or QPU width.".into()),
            ));
        } else if !measured_qubits.contains(&q) {
            diags.push(Diagnostic::hint_diag(
                "H001",
                format!("Qubit {q_label} is operated on but never measured"),
                decl_span,
                &parsed.source_map,
                None,
            ));
        }
    }

    let rendered = format_diagnostics(&diags, &parsed.source_map);
    LintReport {
        diagnostics: diags,
        rendered,
    }
}

#[allow(clippy::too_many_arguments)]
// `seen_keys` deduplicates W001 warnings by `(code, span)`, so a loop-unrolled
// body yields one actionable warning rather than N duplicates. The trade-off:
// two genuinely different non-basis gates landing on the exact same source span
// (e.g. two inlined gates from one `ctrl @ g` call site) collapse to a single
// warning. That is acceptable for a lint pass — the span still points at the
// offending source location.
fn lint_block(
    instrs: &[Instruction],
    basis_gates: Option<&[String]>,
    source_map: &SourceMap,
    touched_qubits: &mut HashSet<QubitId>,
    measured_qubits: &mut HashSet<QubitId>,
    seen_keys: &mut HashSet<(&'static str, SourceSpan)>,
    diags: &mut Vec<Diagnostic>,
) {
    for instr in instrs {
        match instr {
            Instruction::Gate {
                name, qubits, span, ..
            } => {
                touched_qubits.extend(qubits.iter().copied());
                if let Some(allowed) = basis_gates {
                    if !allowed.iter().any(|g| g.eq_ignore_ascii_case(name))
                        && seen_keys.insert(("W001", *span))
                    {
                        diags.push(Diagnostic::warning(
                            "W001",
                            format!("Gate '{name}' is outside target hardware basis set"),
                            *span,
                            source_map,
                            Some(format!("Decompose '{name}' into: {}", allowed.join(", "))),
                        ));
                    }
                }
            }
            Instruction::Measure { qubit, .. } => {
                touched_qubits.insert(*qubit);
                measured_qubits.insert(*qubit);
            }
            Instruction::Reset { qubit, .. } => {
                touched_qubits.insert(*qubit);
            }
            Instruction::Delay { qubits, .. } | Instruction::DefcalStub { qubits, .. } => {
                touched_qubits.extend(qubits.iter().copied());
            }
            Instruction::Barrier { .. } => {}
            Instruction::Box { body, .. } => {
                lint_block(
                    body,
                    basis_gates,
                    source_map,
                    touched_qubits,
                    measured_qubits,
                    seen_keys,
                    diags,
                );
            }
            Instruction::Nop { .. }
            | Instruction::End { .. }
            | Instruction::Output { .. }
            | Instruction::DefcalGrammar { .. }
            | Instruction::CalBlock { .. }
            | Instruction::PulseDefcal { .. } => {}
            Instruction::IfElse {
                then_body,
                else_body,
                ..
            } => {
                lint_block(
                    then_body,
                    basis_gates,
                    source_map,
                    touched_qubits,
                    measured_qubits,
                    seen_keys,
                    diags,
                );
                lint_block(
                    else_body,
                    basis_gates,
                    source_map,
                    touched_qubits,
                    measured_qubits,
                    seen_keys,
                    diags,
                );
            }
            Instruction::While { body, .. } => {
                lint_block(
                    body,
                    basis_gates,
                    source_map,
                    touched_qubits,
                    measured_qubits,
                    seen_keys,
                    diags,
                );
            }
            Instruction::Switch { cases, default, .. } => {
                for case in cases {
                    lint_block(
                        &case.body,
                        basis_gates,
                        source_map,
                        touched_qubits,
                        measured_qubits,
                        seen_keys,
                        diags,
                    );
                }
                if let Some(d) = default {
                    lint_block(
                        d,
                        basis_gates,
                        source_map,
                        touched_qubits,
                        measured_qubits,
                        seen_keys,
                        diags,
                    );
                }
            }
        }
    }
}

fn format_qubit_name(ir: &CircuitIr, q: QubitId) -> String {
    for reg in &ir.qregs {
        if q >= reg.start && q < reg.start + reg.len {
            return if reg.len == 1 {
                reg.name.clone()
            } else {
                format!("{}[{}]", reg.name, q - reg.start)
            };
        }
    }
    format!("${q}")
}

fn format_diagnostics(diags: &[Diagnostic], source_map: &SourceMap) -> String {
    diags
        .iter()
        .map(|d| d.render(source_map))
        .collect::<Vec<_>>()
        .join("\n")
}
