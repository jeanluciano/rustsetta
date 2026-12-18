use crate::diag::Diagnostic;
use crate::ir::*;
use crate::scalar_kernel::{eval_cast, ScalarCastTarget, ScalarError, ScalarVal};
use crate::validate::validate_circuit;
use rustsetta_syntax::ast::{
    self, ArrayType, AssignRhs, BinaryOp, ClassicalInit, CompoundOp, Expr, ForIterable,
    GateOperand, Ident, IndexItem, IndexedTarget, IoType, ModifierKind, ModifierNode, RangeExpr,
    ScalarType, Stmt, TypeSpec, UnaryOp,
};
use rustsetta_syntax::{parse_qasm3_source, ParsedSource, SourceMap, SourceSpan};
use std::collections::{HashMap, HashSet};

/// Standard gates preserved as atomic IR operations rather than decomposing down to `U` and `CX`.
/// Returns `(num_params, num_target_qubits)`.
pub fn atomic_stdgate_arity(name: &str) -> Option<(usize, usize)> {
    let arity = match name {
        "U" | "u" | "u3" => (3, 1),
        "u2" => (2, 1),
        "u1" | "p" | "phase" | "rx" | "ry" | "rz" => (1, 1),
        "id" | "x" | "y" | "z" | "h" | "s" | "sdg" | "t" | "tdg" | "sx" | "sxdg" => (0, 1),
        "cx" | "CX" | "cy" | "cz" | "ch" | "swap" | "iswap" => (0, 2),
        "cp" | "cphase" | "crx" | "cry" | "crz" => (1, 2),
        "cu" => (4, 2),
        "ccx" | "cswap" => (0, 3),
        _ => return None,
    };
    Some(arity)
}

#[derive(Debug, Clone)]
struct UserGateDecl {
    params: Vec<String>,
    qubits: Vec<String>,
    body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
struct UserDefDecl {
    /// Single ordered parameter list (def calls pass args positionally).
    params: Vec<ast::DefParameter>,
    return_type: Option<ast::TypeSpec>,
    body: Vec<ast::Stmt>,
}

/// The value a `def` returns, consumed by the decl/assign RHS interception.
#[derive(Debug, Clone)]
enum ReturnBinding {
    /// `return measure q;` — the measured clbits (Measure already emitted).
    Clbit(Vec<ClbitId>),
    /// `return <expr>;` — a folded compile-time value.
    Const(ConstVal),
}

pub fn compile_qasm3(source: &str) -> Result<CircuitIr, Vec<Diagnostic>> {
    compile_qasm3_with_limits(source, CompileLimits::default())
}

pub fn compile_qasm3_with_limits(
    source: &str,
    limits: CompileLimits,
) -> Result<CircuitIr, Vec<Diagnostic>> {
    let parsed = parse_qasm3_source(source);
    lower_parsed_source(&parsed, limits)
}

pub fn lower_parsed_source(
    parsed: &ParsedSource,
    limits: CompileLimits,
) -> Result<CircuitIr, Vec<Diagnostic>> {
    if !parsed.errors.is_empty() {
        let diags = parsed
            .errors
            .iter()
            .map(|e| {
                Diagnostic::error(
                    "E001",
                    e.message.clone(),
                    e.span,
                    &parsed.source_map,
                    e.hint.clone(),
                )
            })
            .collect();
        return Err(diags);
    }

    let mut lowerer = Lowerer::new(&parsed.source_map, limits);

    // Pre-load virtual included gate declarations (e.g. `stdgates.inc`)
    let included_map: HashMap<&str, &ast::Program> = parsed
        .includes
        .iter()
        .map(|(path, _, prog)| (path.as_str(), prog))
        .collect();

    let mut instructions = Vec::new();
    for stmt in &parsed.program.stmts {
        if let Stmt::Include { path, .. } = stmt {
            if let Some(inc_prog) = included_map.get(path.as_str()) {
                for inc_stmt in &inc_prog.stmts {
                    if let Err(diag) = lowerer.lower_stmt(inc_stmt, &mut instructions) {
                        return Err(vec![diag]);
                    }
                }
            }
            continue;
        }
        if let Err(diag) = lowerer.lower_stmt(stmt, &mut instructions) {
            return Err(vec![diag]);
        }
    }

    let ir = CircuitIr {
        num_qubits: lowerer.num_qubits,
        num_clbits: lowerer.num_clbits,
        qregs: lowerer.qregs,
        cregs: lowerer.cregs,
        input_params: lowerer.input_params,
        qubit_decl_spans: lowerer.qubit_decl_spans,
        global_phase: lowerer.global_phase.simplify(),
        instructions,
    };

    let val_diags = validate_circuit(&ir, &parsed.source_map);
    if !val_diags.is_empty() {
        return Err(val_diags);
    }

    Ok(ir)
}

struct Lowerer<'a> {
    source_map: &'a SourceMap,
    limits: CompileLimits,
    num_qubits: u32,
    num_clbits: u32,
    qregs: Vec<RegisterDecl>,
    cregs: Vec<RegisterDecl>,
    input_params: Vec<InputParamDecl>,
    qubit_decl_spans: Vec<SourceSpan>,
    global_phase: ParamExpr,

    qubit_env: HashMap<String, Vec<QubitId>>,
    clbit_env: HashMap<String, Vec<ClbitId>>,
    /// Compile-time constant values of individual classical bits, populated by
    /// bitstring initializers (`bit[4] c = "1010";`). Removed on measurement so a
    /// later `if` on the same bit does not fold against a stale constant.
    clbit_const_env: HashMap<ClbitId, bool>,
    const_env: HashMap<String, ConstVal>,
    param_env: HashMap<String, ParamExpr>,
    input_names: HashSet<String>,

    /// Declared atomic gate signatures `(num_params, num_qubits)` (`U` is always built-in).
    declared_atomic_gates: HashMap<String, Option<(usize, usize)>>,
    user_gates: HashMap<String, UserGateDecl>,
    user_defs: HashMap<String, UserDefDecl>,
    call_stack: Vec<String>,
    /// Return value of the most recently inlined `def` call, set by
    /// `inline_def_call` and consumed by the decl/assign RHS interception.
    last_def_return: Option<ReturnBinding>,
    total_emitted_instructions: usize,
    in_gate_body: bool,
    /// True while lowering a `def` body. Permits measure/if/while/switch/return and
    /// local `bit` declarations; forbids local `qubit` declarations and `input`.
    in_def_body: bool,
    /// Nesting depth of classical control-flow loops (`while`/`switch`/`for`).
    /// `break`/`continue` use this to distinguish "outside a loop" from
    /// "inside a loop but not representable in the IR".
    loop_depth: usize,
}

impl<'a> Lowerer<'a> {
    fn new(source_map: &'a SourceMap, limits: CompileLimits) -> Self {
        let mut declared_atomic_gates = HashMap::new();
        // OpenQASM 3.0 built-in universal gate `U(θ, φ, λ) q` is available without includes
        declared_atomic_gates.insert("U".to_string(), Some((3, 1)));

        Self {
            source_map,
            limits,
            num_qubits: 0,
            num_clbits: 0,
            qregs: Vec::new(),
            cregs: Vec::new(),
            input_params: Vec::new(),
            qubit_decl_spans: Vec::new(),
            global_phase: ParamExpr::zero(),
            qubit_env: HashMap::new(),
            clbit_env: HashMap::new(),
            clbit_const_env: HashMap::new(),
            const_env: HashMap::new(),
            param_env: HashMap::new(),
            input_names: HashSet::new(),
            declared_atomic_gates,
            user_gates: HashMap::new(),
            user_defs: HashMap::new(),
            call_stack: Vec::new(),
            last_def_return: None,
            total_emitted_instructions: 0,
            in_gate_body: false,
            in_def_body: false,
            loop_depth: 0,
        }
    }

    fn err(
        &self,
        code: &'static str,
        msg: impl Into<String>,
        span: SourceSpan,
        hint: Option<String>,
    ) -> Diagnostic {
        Diagnostic::error(code, msg, span, self.source_map, hint)
    }

    fn push_instr(
        &mut self,
        out: &mut Vec<Instruction>,
        instr: Instruction,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        self.total_emitted_instructions += 1;
        if self.total_emitted_instructions > self.limits.max_instructions {
            return Err(self.err(
                "E007",
                format!(
                    "instruction count exceeded CompileLimits::max_instructions ({})",
                    self.limits.max_instructions
                ),
                span,
                Some("Reduce loop bounds or increase CompileLimits::max_instructions.".into()),
            ));
        }
        out.push(instr);
        Ok(())
    }

    fn ensure_hardware_qubit(
        &mut self,
        hw_id: u32,
        span: SourceSpan,
    ) -> Result<QubitId, Diagnostic> {
        let needed = hw_id.checked_add(1).ok_or_else(|| {
            self.err(
                "E003",
                format!("hardware qubit ${hw_id} overflows u32"),
                span,
                None,
            )
        })?;
        if needed > self.limits.max_qubits {
            return Err(self.err(
                "E007",
                format!(
                    "hardware qubit ${hw_id} exceeds max_qubits ({})",
                    self.limits.max_qubits
                ),
                span,
                None,
            ));
        }
        if needed > self.num_qubits {
            let extra = (needed - self.num_qubits) as usize;
            self.qubit_decl_spans
                .extend(std::iter::repeat(span).take(extra));
            self.num_qubits = needed;
        }
        Ok(hw_id)
    }

    fn lower_stmt(&mut self, stmt: &Stmt, out: &mut Vec<Instruction>) -> Result<(), Diagnostic> {
        match stmt {
            Stmt::Include { .. } => Ok(()),

            Stmt::QuantumDecl { ty, name, span } => {
                if self.in_gate_body || self.in_def_body {
                    return Err(self.err(
                        "E006",
                        "cannot declare qubits inside a 'def' or 'gate' definition",
                        *span,
                        None,
                    ));
                }
                if self.qubit_env.contains_key(&name.name) {
                    return Err(self.err(
                        "E004",
                        format!("duplicate quantum register or alias '{}'", name.name),
                        name.span,
                        None,
                    ));
                }
                let len = self.resolve_decl_width(ty, "qubit")?;
                let new_total = self
                    .num_qubits
                    .checked_add(len)
                    .ok_or_else(|| self.err("E007", "total qubit count overflowed", *span, None))?;
                if new_total > self.limits.max_qubits {
                    return Err(self.err(
                        "E007",
                        format!(
                            "circuit qubit count {new_total} exceeds max_qubits ({})",
                            self.limits.max_qubits
                        ),
                        *span,
                        None,
                    ));
                }

                let start = self.num_qubits;
                self.num_qubits = new_total;
                let wires: Vec<QubitId> = (start..start + len).collect();
                self.qubit_decl_spans
                    .extend(std::iter::repeat(*span).take(len as usize));
                self.qregs.push(RegisterDecl {
                    name: name.name.clone(),
                    start,
                    len,
                    decl_span: *span,
                });
                self.qubit_env.insert(name.name.clone(), wires);
                Ok(())
            }

            Stmt::ClassicalDecl {
                is_const,
                ty,
                name,
                init,
                span,
            } => self.lower_classical_decl(*is_const, ty, name, init.as_ref(), *span, out),

            Stmt::ArrayDecl {
                ty,
                name,
                init,
                span,
            } => self.lower_array_decl(ty, name, init.as_ref(), *span),

            Stmt::InputDecl { ty, name, span } => {
                if self.in_gate_body || self.in_def_body {
                    return Err(self.err(
                        "E006",
                        "'input' declarations are only valid at global scope",
                        *span,
                        None,
                    ));
                }
                let ty = match ty {
                    IoType::Scalar(s) => s,
                    IoType::Array(arr_ty) => {
                        return Err(self.err(
                            "E006",
                            "unsupported 'input' array parameter",
                            arr_ty.span,
                            Some(
                                "Use scalar 'input float[64] theta;' or 'input angle theta;'."
                                    .into(),
                            ),
                        ));
                    }
                };
                if !matches!(
                    ty.scalar,
                    ScalarType::Float | ScalarType::Angle | ScalarType::Int | ScalarType::Uint
                ) {
                    return Err(self.err(
                        "E006",
                        format!("unsupported 'input' parameter type {:?}", ty.scalar),
                        ty.span,
                        Some("Use 'input float[64] theta;' or 'input angle theta;'.".into()),
                    ));
                }
                let scalar_type = format!("{:?}", ty.scalar).to_lowercase();
                self.input_names.insert(name.name.clone());
                self.param_env
                    .insert(name.name.clone(), ParamExpr::Symbol(name.name.clone()));
                self.input_params.push(InputParamDecl {
                    name: name.name.clone(),
                    scalar_type,
                    decl_span: *span,
                });
                Ok(())
            }

            Stmt::AliasDecl { name, value, span } => {
                let mut aliased = Vec::new();
                for term in &value.terms {
                    aliased.extend(self.resolve_gate_operand(term)?);
                }
                if aliased.is_empty() {
                    return Err(self.err(
                        "E003",
                        format!("alias '{}' resolved to 0 qubits", name.name),
                        *span,
                        None,
                    ));
                }
                self.qubit_env.insert(name.name.clone(), aliased);
                Ok(())
            }

            Stmt::GateDecl {
                name,
                params,
                qubits,
                body,
                ..
            } => {
                // Redefining a reserved atomic/standard gate name with a different
                // signature would silently shadow the built-in and make later calls
                // ill-formed, so reject it (mirrors the std-library guidance that an
                // implementation must not let user gates clash with library gates).
                if let Some((exp_params, exp_targets)) = atomic_stdgate_arity(&name.name) {
                    if params.len() != exp_params || qubits.len() != exp_targets {
                        return Err(self.err(
                            "E004",
                            format!(
                                "gate '{}' redefines the standard gate '{}' with a different signature ({} param(s), {} qubit(s)); expected {} param(s), {} qubit(s)",
                                name.name, name.name, params.len(), qubits.len(), exp_params, exp_targets
                            ),
                            name.span,
                            Some("Rename the gate or match the standard library signature.".into()),
                        ));
                    }
                    self.declared_atomic_gates
                        .insert(name.name.clone(), Some((exp_params, exp_targets)));
                } else {
                    self.user_gates.insert(
                        name.name.clone(),
                        UserGateDecl {
                            params: params.iter().map(|p| p.name.clone()).collect(),
                            qubits: qubits.iter().map(|q| q.name.clone()).collect(),
                            body: body.clone(),
                        },
                    );
                }
                Ok(())
            }

            Stmt::Def {
                name,
                params,
                return_type,
                body,
                ..
            } => {
                // Reject redefining a standard gate name with a different signature.
                if let Some((exp_params, _exp_targets)) = atomic_stdgate_arity(&name.name) {
                    if params.len() != exp_params {
                        return Err(self.err(
                            "E004",
                            format!(
                                "def '{}' redefines the standard gate '{}' with a different signature",
                                name.name, name.name
                            ),
                            name.span,
                            Some("Rename the def or match the standard library signature.".into()),
                        ));
                    }
                }
                self.user_defs.insert(
                    name.name.clone(),
                    UserDefDecl {
                        params: params.clone(),
                        return_type: return_type.clone(),
                        body: body.clone(),
                    },
                );
                Ok(())
            }

            Stmt::Return { value, span } => {
                if !self.in_def_body && !self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "'return' outside a 'def' subroutine",
                        *span,
                        None,
                    ));
                }
                // The returned value is consumed by inline_def_call during the AST walk
                // (Step 6c), not here. This arm only handles `return` statements that reach
                // the generic lowerer (e.g. nested inside control flow within a def body),
                // emitting the __return__ sentinel so the inliner can truncate there.
                let _ = value;
                self.push_instr(
                    out,
                    Instruction::Gate {
                        name: "__return__".to_string(),
                        params: vec![],
                        qubits: vec![],
                        modifiers: GateModifiers::default(),
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::Extern { name, args, .. } => {
                // Reject extern with a quantum argument (CircuitIr has no quantum ABI).
                // (Unreachable from the parser today — `qubit` is not in parse_extern_arg's
                // scalar list — but keep the guard for grammar completeness.)
                for arg in args {
                    if let ast::ExternArgument::Scalar(ty) = arg {
                        if ty.scalar == ast::ScalarType::Qubit {
                            return Err(self.err(
                                "E006",
                                "extern declarations cannot take quantum arguments",
                                ty.span,
                                None,
                            ));
                        }
                    }
                    // `ExternArgument::ArrayRef` is accepted as an opaque extern signature;
                    // calls pass through as Instruction::Gate and are rejected by emitters (D8).
                }
                // Register as an opaque gate with unknown arity (None); calls pass through
                // as Instruction::Gate and are rejected by emitters per policy D8.
                self.declared_atomic_gates.insert(name.name.clone(), None);
                Ok(())
            }

            Stmt::DefcalGrammar { grammar, span } => self.push_instr(
                out,
                Instruction::DefcalGrammar {
                    grammar: grammar.clone(),
                    span: *span,
                },
                *span,
            ),

            Stmt::CalBlock { text, span } => self.push_instr(
                out,
                Instruction::CalBlock {
                    text: text.clone(),
                    span: *span,
                },
                *span,
            ),

            Stmt::PulseDefcal {
                name,
                params,
                qubits,
                return_type,
                body,
                span,
            } => {
                let mut resolved_qubits = Vec::new();
                for op in qubits {
                    match op {
                        GateOperand::Indexed {
                            name: qname,
                            indices,
                            ..
                        } if indices.is_empty() && !self.qubit_env.contains_key(&qname.name) => {
                            // Generic wildcard qubit parameter (e.g. `defcal x q { ... }`).
                        }
                        _ => {
                            resolved_qubits.extend(self.resolve_gate_operand(op)?);
                        }
                    }
                }
                if !matches!(name.name.as_str(), "measure" | "reset" | "delay") {
                    self.declared_atomic_gates
                        .entry(name.name.clone())
                        .or_insert(None);
                }
                self.push_instr(
                    out,
                    Instruction::PulseDefcal {
                        name: name.name.clone(),
                        qubits: resolved_qubits,
                        params: params.clone(),
                        return_ty: return_type.clone(),
                        body: body.clone(),
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::Gphase {
                modifiers,
                angle,
                span,
            } => {
                let mods = self.extract_modifiers(modifiers)?;
                if !mods.controls.is_empty() {
                    return Err(self.err(
                        "E004",
                        "controlled 'gphase' requires control qubit operands",
                        *span,
                        None,
                    ));
                }
                let mut phase = self.eval_param_expr(angle)?;
                phase = ParamExpr::Mul(Box::new(phase), Box::new(mods.power)).simplify();
                if mods.adjoint {
                    phase = phase.negate();
                }
                self.global_phase = ParamExpr::add(std::mem::take(&mut self.global_phase), phase);
                Ok(())
            }

            Stmt::GateCall {
                modifiers,
                name,
                params,
                qubits,
                span,
            } => self.lower_gate_call(modifiers, name, params, qubits, *span, out),

            Stmt::Measure {
                qubit,
                target,
                span,
            } => {
                if self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "'measure' is not permitted inside a unitary 'gate' body",
                        *span,
                        None,
                    ));
                }
                let qs = self.resolve_gate_operand(qubit)?;
                if let Some(tgt) = target {
                    let cs = self.resolve_clbit_target(tgt)?;
                    self.emit_measurements(&qs, Some(&cs), *span, out)
                } else {
                    self.emit_measurements(&qs, None, *span, out)
                }
            }

            Stmt::Assign {
                target,
                value,
                span,
            } => match value {
                AssignRhs::Measure(op) => {
                    if self.in_gate_body {
                        return Err(self.err(
                            "E006",
                            "'measure' is not permitted inside a unitary 'gate' body",
                            *span,
                            None,
                        ));
                    }
                    let qs = self.resolve_gate_operand(op)?;
                    let cs = self.resolve_clbit_target(target)?;
                    self.emit_measurements(&qs, Some(&cs), *span, out)
                }
                AssignRhs::Expr(expr) => {
                    // A top-level `Expr::Call` naming a `def` subroutine is routed through
                    // lower_gate_call (the def arm inlines the body and sets
                    // `last_def_return`); the binding is folded into the target below.
                    if let Expr::Call { callee, args, .. } = expr {
                        if self.user_defs.contains_key(&callee.name) {
                            self.lower_gate_call(&[], callee, args, &[], *span, out)?;
                            let binding = self.last_def_return.take();
                            if let Some(b) = binding {
                                return self.fold_def_return_to_assign_target(target, b, *span);
                            }
                            return Ok(());
                        }
                        // An `extern` declaration call passes through as an opaque
                        // gate instruction (policy D8: emitters reject it by name).
                        // Its return value has no compile-time representation, so a
                        // scalar target is bound to the type's zero value.
                        if matches!(self.declared_atomic_gates.get(&callee.name), Some(None)) {
                            self.lower_gate_call(&[], callee, args, &[], *span, out)?;
                            if !self.clbit_env.contains_key(&target.name.name) {
                                self.const_env
                                    .insert(target.name.name.clone(), ConstVal::Int(0));
                            }
                            return Ok(());
                        }
                    }
                    if self.clbit_env.contains_key(&target.name.name) {
                        // Bit-target assignment (const subset): fold the value
                        // into `clbit_const_env` over the selected wires.
                        let wires = self.resolve_clbit_target(target)?;
                        let val = self.eval_runtime_value(expr)?;
                        match val {
                            ConstVal::ClbitRead(_) | ConstVal::ClbitSliceRead { .. } => Err(self
                                .err(
                                    "E006",
                                    "runtime classical assignment requires a measurement source",
                                    *span,
                                    Some(
                                        "Use 'c = measure q;' to copy measurement results.".into(),
                                    ),
                                )),
                            ConstVal::BitString { value, width } => {
                                if width != wires.len() as u32 {
                                    return Err(self.err(
                                        "E004",
                                        format!(
                                            "bitstring width {width} does not match target width {}",
                                            wires.len()
                                        ),
                                        *span,
                                        None,
                                    ));
                                }
                                for (i, w) in wires.iter().enumerate() {
                                    let bit = ((value >> i) & 1) != 0;
                                    self.clbit_const_env.insert(*w, bit);
                                }
                                Ok(())
                            }
                            ConstVal::Bool(b) | ConstVal::Bit(b) if wires.len() == 1 => {
                                self.clbit_const_env.insert(wires[0], b);
                                Ok(())
                            }
                            ConstVal::Int(i) => {
                                let bits = i as u64;
                                for (idx, w) in wires.iter().enumerate() {
                                    let bit = ((bits >> idx) & 1) != 0;
                                    self.clbit_const_env.insert(*w, bit);
                                }
                                Ok(())
                            }
                            ConstVal::Uint(u) => {
                                for (idx, w) in wires.iter().enumerate() {
                                    let bit = ((u >> idx) & 1) != 0;
                                    self.clbit_const_env.insert(*w, bit);
                                }
                                Ok(())
                            }
                            other => Err(self.err(
                                "E004",
                                format!(
                                    "cannot assign a {} value to a classical bit register",
                                    const_variant_name(&other)
                                ),
                                *span,
                                None,
                            )),
                        }
                    } else {
                        if matches!(
                            self.const_env.get(&target.name.name),
                            Some(ConstVal::Array(_))
                        ) {
                            return Err(self.err(
                                "E006",
                                "runtime array mutation is not representable in the current IR",
                                *span,
                                None,
                            ));
                        }
                        if !target.indices.is_empty() {
                            return Err(self.err(
                                "E006",
                                "indexed assignment targets require a classical bit register",
                                *span,
                                Some(
                                    "Use compile-time 'const' variables or 'c = measure q;'."
                                        .into(),
                                ),
                            ));
                        }
                        let val = self.eval_const_val(expr)?;
                        let f = val.as_f64();
                        self.const_env.insert(target.name.name.clone(), val);
                        if let Some(f) = f {
                            self.param_env
                                .insert(target.name.name.clone(), ParamExpr::Const(f));
                        } else {
                            self.param_env.remove(&target.name.name);
                        }
                        Ok(())
                    }
                }

                AssignRhs::Compound(op, rhs) => {
                    // Augmented assignment: fold `target op= rhs` at compile time
                    // (const subset D2). Runtime-bit operands defer.
                    if self.clbit_env.contains_key(&target.name.name) {
                        // Bit target: only constant RHS folds; runtime reads defer.
                        let wires = self.resolve_clbit_target(target)?;
                        let rhs_val = self.eval_runtime_value(rhs)?;
                        match rhs_val {
                            ConstVal::ClbitRead(_) | ConstVal::ClbitSliceRead { .. } => Err(self
                                .err(
                                "E006",
                                "compound assignment with a runtime measurement source is deferred",
                                *span,
                                Some("Use 'c = measure q;' to copy measurement results.".into()),
                            )),
                            other => {
                                let cur =
                                    self.eval_runtime_value(&Expr::Ident(target.name.clone()))?;
                                match (cur, other) {
                                    (ConstVal::Int(a), ConstVal::Int(b)) => {
                                        let r = apply_compound_i64(*op, a, b).ok_or_else(|| {
                                            self.err("E006", "integer compound-assignment overflow", *span, None)
                                        })?;
                                        let bits = r as u64;
                                        for (idx, w) in wires.iter().enumerate() {
                                            let bit = ((bits >> idx) & 1) != 0;
                                            self.clbit_const_env.insert(*w, bit);
                                        }
                                        Ok(())
                                    }
                                    (ConstVal::Bool(a), ConstVal::Bool(b)) => {
                                        if wires.len() != 1 {
                                            return Err(self.err(
                                                "E004",
                                                "boolean compound assignment requires a single-bit target",
                                                *span,
                                                None,
                                            ));
                                        }
                                        let r = apply_compound_bool(*op, a, b);
                                        self.clbit_const_env.insert(wires[0], r);
                                        Ok(())
                                    }
                                    (ConstVal::Bit(a), ConstVal::Bit(b)) => {
                                        if wires.len() != 1 {
                                            return Err(self.err(
                                                "E004",
                                                "bit compound assignment requires a single-bit target",
                                                *span,
                                                None,
                                            ));
                                        }
                                        let r = apply_compound_bool(*op, a, b);
                                        self.clbit_const_env.insert(wires[0], r);
                                        Ok(())
                                    }
                                    (ConstVal::Int(a), ConstVal::Bool(b)) => {
                                        let r = apply_compound_i64(*op, a, i64::from(b)).ok_or_else(|| {
                                            self.err("E006", "integer compound-assignment overflow", *span, None)
                                        })?;
                                        let bits = r as u64;
                                        for (idx, w) in wires.iter().enumerate() {
                                            let bit = ((bits >> idx) & 1) != 0;
                                            self.clbit_const_env.insert(*w, bit);
                                        }
                                        Ok(())
                                    }
                                    (ConstVal::Bit(a), ConstVal::Int(b)) => {
                                        let r = apply_compound_bool(*op, a, b != 0);
                                        if wires.len() != 1 {
                                            return Err(self.err(
                                                "E004",
                                                "bit compound assignment requires a single-bit target",
                                                *span,
                                                None,
                                            ));
                                        }
                                        self.clbit_const_env.insert(wires[0], r);
                                        Ok(())
                                    }
                                    (_, other) => Err(self.err(
                                        "E004",
                                        format!(
                                            "cannot compound-assign a {} value to a classical bit register",
                                            const_variant_name(&other)
                                        ),
                                        *span,
                                        None,
                                    )),
                                }
                            }
                        }
                    } else {
                        // Scalar target: fold in const_env/param_env.
                        if matches!(
                            self.const_env.get(&target.name.name),
                            Some(ConstVal::Array(_))
                        ) {
                            return Err(self.err(
                                "E006",
                                "runtime array mutation is not representable in the current IR",
                                *span,
                                None,
                            ));
                        }
                        if !target.indices.is_empty() {
                            return Err(self.err(
                                "E006",
                                "indexed compound-assignment targets are deferred",
                                *span,
                                None,
                            ));
                        }
                        let cur = self.eval_const_val(&Expr::Ident(target.name.clone()))?;
                        let rhs_val = self.eval_const_val(rhs)?;
                        let folded = match (cur, rhs_val) {
                            (ConstVal::Int(a), ConstVal::Int(b)) => apply_compound_i64(*op, a, b)
                                .map(ConstVal::Int)
                                .ok_or_else(|| {
                                    self.err(
                                        "E006",
                                        "integer compound-assignment overflow",
                                        *span,
                                        None,
                                    )
                                })?,
                            (a, b) if a.as_f64().is_some() && b.as_f64().is_some() => {
                                let x = a.as_f64().unwrap();
                                let y = b.as_f64().unwrap();
                                let r = match op {
                                    ast::CompoundOp::Plus => x + y,
                                    ast::CompoundOp::Minus => x - y,
                                    ast::CompoundOp::Star => x * y,
                                    ast::CompoundOp::Slash => {
                                        if y == 0.0 {
                                            return Err(self.err("E006", "division by zero", *span, None));
                                        }
                                        x / y
                                    }
                                    ast::CompoundOp::Percent => {
                                        if y == 0.0 {
                                            return Err(self.err("E006", "modulo by zero", *span, None));
                                        }
                                        x % y
                                    }
                                    ast::CompoundOp::Pow => x.powf(y),
                                    _ => {
                                        return Err(self.err(
                                            "E004",
                                            format!("unsupported compound-assignment operator {op:?} for float values"),
                                            *span,
                                            None,
                                        ))
                                    }
                                };
                                ConstVal::Float(r)
                            }
                            (cur, other) => {
                                return Err(self.err(
                                    "E004",
                                    format!(
                                        "cannot compound-assign a {} value onto a {}",
                                        const_variant_name(&other),
                                        const_variant_name(&cur)
                                    ),
                                    *span,
                                    None,
                                ))
                            }
                        };
                        let f = folded.as_f64();
                        self.const_env.insert(target.name.name.clone(), folded);
                        if let Some(f) = f {
                            self.param_env
                                .insert(target.name.name.clone(), ParamExpr::Const(f));
                        }
                        Ok(())
                    }
                }
            },

            Stmt::Reset { operand, span } => {
                if self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "'reset' is not permitted inside a unitary 'gate' body",
                        *span,
                        None,
                    ));
                }
                for q in self.resolve_gate_operand(operand)? {
                    self.push_instr(
                        out,
                        Instruction::Reset {
                            qubit: q,
                            span: *span,
                        },
                        *span,
                    )?;
                }
                Ok(())
            }

            Stmt::Barrier { operands, span } => {
                let qubits = if operands.is_empty() {
                    (0..self.num_qubits).collect()
                } else {
                    let mut qs = Vec::new();
                    for op in operands {
                        qs.extend(self.resolve_gate_operand(op)?);
                    }
                    qs
                };
                self.push_instr(
                    out,
                    Instruction::Barrier {
                        qubits,
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::Delay {
                duration,
                operands,
                span,
            } => {
                if self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "'delay' is not permitted inside a unitary 'gate' body",
                        *span,
                        None,
                    ));
                }
                let dur = self.eval_duration_expr(duration)?;
                let qubits = if operands.is_empty() {
                    (0..self.num_qubits).collect()
                } else {
                    let mut qs = Vec::new();
                    for op in operands {
                        qs.extend(self.resolve_gate_operand(op)?);
                    }
                    qs
                };
                self.push_instr(
                    out,
                    Instruction::Delay {
                        duration: dur,
                        qubits,
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::If {
                condition,
                then_body,
                else_body,
                span,
            } => {
                if self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "classical 'if' branching is not permitted inside a unitary 'gate' body",
                        *span,
                        None,
                    ));
                }
                // If condition is purely compile-time constant, fold branch statically!
                if let Ok(ConstVal::Bool(b)) = self.eval_const_val(condition) {
                    if b {
                        for s in then_body {
                            self.lower_stmt(s, out)?;
                        }
                    } else if let Some(eb) = else_body {
                        for s in eb {
                            self.lower_stmt(s, out)?;
                        }
                    }
                    return Ok(());
                }

                let cond = self.resolve_classical_condition(condition)?;
                let mut lowered_then = Vec::new();
                for s in then_body {
                    self.lower_stmt(s, &mut lowered_then)?;
                }
                let mut lowered_else = Vec::new();
                if let Some(eb) = else_body {
                    for s in eb {
                        self.lower_stmt(s, &mut lowered_else)?;
                    }
                }
                self.push_instr(
                    out,
                    Instruction::IfElse {
                        condition: cond,
                        then_body: lowered_then,
                        else_body: lowered_else,
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::While {
                condition,
                body,
                span,
            } => {
                if self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "classical 'while' loop is not permitted inside a unitary 'gate' body",
                        *span,
                        None,
                    ));
                }
                let cond = self.resolve_classical_condition(condition)?;
                let mut lowered = Vec::new();
                let saved_depth = self.loop_depth;
                self.loop_depth += 1;
                let lower_res = (|| {
                    for s in body {
                        self.lower_stmt(s, &mut lowered)?;
                    }
                    Ok(())
                })();
                self.loop_depth = saved_depth;
                lower_res?;
                self.push_instr(
                    out,
                    Instruction::While {
                        condition: cond,
                        body: lowered,
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::Switch {
                selector,
                cases,
                default,
                span,
            } => {
                if self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "classical 'switch' statement is not permitted inside a unitary 'gate' body",
                        *span,
                        None,
                    ));
                }
                // Selector is encoded as an `IntCmp{Eq, Int(0)}` placeholder
                // canonicalized through `canonicalize_intcmp`. Emitters reject
                // `Switch` regardless (policy D8), so the placeholder `rhs` is
                // never semantically consumed; the shape only needs to be
                // representable and carry `referenced_clbits` for validation.
                let selector_val = self.eval_runtime_value(selector)?;
                let selector_cond = ClassicalCondition::IntCmp {
                    lhs: Box::new(selector_val),
                    op: IntCmpOp::Eq,
                    rhs: Box::new(ConstVal::Int(0)),
                };
                let selector_cond = self
                    .canonicalize_intcmp(selector_cond.clone())
                    .unwrap_or(selector_cond);

                let saved_depth = self.loop_depth;
                self.loop_depth += 1;

                let lower_res = (|| {
                    let mut lowered_cases = Vec::new();
                    for case in cases {
                        let mut values = Vec::new();
                        for v in &case.values {
                            values.push(self.eval_const_val(v)?);
                        }
                        let mut body = Vec::new();
                        for s in &case.body {
                            self.lower_stmt(s, &mut body)?;
                        }
                        lowered_cases.push(SwitchCase {
                            values,
                            body,
                            span: case.span,
                        });
                    }
                    let mut lowered_default = None;
                    if let Some(db) = default {
                        let mut body = Vec::new();
                        for s in db {
                            self.lower_stmt(s, &mut body)?;
                        }
                        lowered_default = Some(body);
                    }
                    Ok((lowered_cases, lowered_default))
                })();
                self.loop_depth = saved_depth;
                let (lowered_cases, lowered_default) = lower_res?;

                self.push_instr(
                    out,
                    Instruction::Switch {
                        selector: selector_cond,
                        cases: lowered_cases,
                        default: lowered_default,
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::For {
                var_name,
                iterable,
                body,
                span,
                ..
            } => self.lower_for_stmt(var_name, iterable, body, *span, out),

            Stmt::End { span } => self.push_instr(out, Instruction::End { span: *span }, *span),

            Stmt::Nop { span, .. } => {
                // Nop operands are parsed but unused in the IR (Phase 1): the
                // node exists for completeness/lint visibility.
                self.push_instr(out, Instruction::Nop { span: *span }, *span)
            }

            Stmt::Box { body, span, .. } => {
                let mut inner = Vec::new();
                for s in body {
                    self.lower_stmt(s, &mut inner)?;
                }
                self.push_instr(
                    out,
                    Instruction::Box {
                        body: inner,
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::OutputDecl { name, span, .. } => {
                // Fill from any const/folded value bound to the output name at
                // declaration time; unbound names keep the placeholder. The
                // ioDeclarationStatement grammar has no initializer.
                let value = self
                    .const_env
                    .get(&name.name)
                    .cloned()
                    .unwrap_or(ConstVal::Int(0));
                self.push_instr(
                    out,
                    Instruction::Output {
                        name: name.name.clone(),
                        value,
                        span: *span,
                    },
                    *span,
                )
            }

            Stmt::Break { span } | Stmt::Continue { span } => {
                let msg = if self.loop_depth == 0 {
                    "break/continue outside a loop"
                } else {
                    "break/continue inside while/switch is not representable in the current IR"
                };
                Err(self.err("E006", msg, *span, None))
            }

            Stmt::Unsupported { construct, span } => Err(self.err(
                "E006",
                format!("OpenQASM 3.0 '{construct}' construct is deferred beyond v0.1"),
                *span,
                None,
            )),
        }
    }

    fn lower_classical_decl(
        &mut self,
        is_const: bool,
        ty: &TypeSpec,
        name: &Ident,
        init: Option<&ClassicalInit>,
        span: SourceSpan,
        out: &mut Vec<Instruction>,
    ) -> Result<(), Diagnostic> {
        match ty.scalar {
            ScalarType::Bit if !is_const => {
                if self.in_gate_body {
                    return Err(self.err(
                        "E006",
                        "cannot declare classical bit registers inside a 'gate' body",
                        span,
                        None,
                    ));
                }
                if self.clbit_env.contains_key(&name.name) {
                    return Err(self.err(
                        "E004",
                        format!("duplicate classical register '{}'", name.name),
                        name.span,
                        None,
                    ));
                }
                let len = self.resolve_decl_width(ty, "bit")?;
                let new_total = self.num_clbits.checked_add(len).ok_or_else(|| {
                    self.err("E007", "total classical bit count overflowed", span, None)
                })?;
                if new_total > self.limits.max_clbits {
                    return Err(self.err(
                        "E007",
                        format!(
                            "classical bit count {new_total} exceeds max_clbits ({})",
                            self.limits.max_clbits
                        ),
                        span,
                        None,
                    ));
                }

                let start = self.num_clbits;
                self.num_clbits = new_total;
                let wires: Vec<ClbitId> = (start..start + len).collect();
                self.cregs.push(RegisterDecl {
                    name: name.name.clone(),
                    start,
                    len,
                    decl_span: span,
                });
                self.clbit_env.insert(name.name.clone(), wires.clone());

                if let Some(ClassicalInit::Measure(op)) = init {
                    let qs = self.resolve_gate_operand(op)?;
                    self.emit_measurements(&qs, Some(&wires), span, out)?;
                } else if let Some(ClassicalInit::Expr(expr)) = init {
                    // A top-level `Expr::Call` naming a `def` subroutine is routed through
                    // lower_gate_call; the binding is folded into the LHS below.
                    if let Expr::Call { callee, args, .. } = expr {
                        if self.user_defs.contains_key(&callee.name) {
                            self.lower_gate_call(&[], callee, args, &[], span, out)?;
                            let binding = self.last_def_return.take();
                            if let Some(b) = binding {
                                return self.fold_def_return_to_decl_lhs(name, len, b, span);
                            }
                            return Ok(());
                        }
                        // An `extern` declaration call passes through as an opaque
                        // gate instruction (policy D8); the LHS stays unbound.
                        if matches!(self.declared_atomic_gates.get(&callee.name), Some(None)) {
                            self.lower_gate_call(&[], callee, args, &[], span, out)?;
                            return Ok(());
                        }
                    }
                    let val = self.eval_const_val(expr)?;
                    match val {
                        ConstVal::BitString { value, width } => {
                            if width != len {
                                return Err(self.err(
                                    "E004",
                                    format!(
                                        "bitstring width {width} does not match register width {len}"
                                    ),
                                    span,
                                    None,
                                ));
                            }
                            // Little-endian: rightmost char = index 0 = LSB.
                            for i in 0..len {
                                let bit = ((value >> i) & 1) != 0;
                                self.clbit_const_env.insert(wires[i as usize], bit);
                            }
                        }
                        ConstVal::Bool(b) if len == 1 => {
                            self.clbit_const_env.insert(wires[0], b);
                        }
                        ConstVal::Bit(b) if len == 1 => {
                            self.clbit_const_env.insert(wires[0], b);
                        }
                        other => {
                            return Err(self.err(
                                "E004",
                                format!(
                                    "cannot initialize a bit register with a {} value",
                                    const_variant_name(&other)
                                ),
                                span,
                                None,
                            ));
                        }
                    }
                }
                Ok(())
            }
            _ => {
                if is_const && ty.scalar == ScalarType::Stretch {
                    return Err(self.err(
                        "E004",
                        format!(
                            "'stretch' variable '{}' cannot be declared 'const'",
                            name.name
                        ),
                        span,
                        None,
                    ));
                }
                if let Some(init_val) = init {
                    match init_val {
                        ClassicalInit::Expr(expr) => {
                            // A top-level `Expr::Call` naming a `def` subroutine is routed
                            // through lower_gate_call; the binding is folded into the LHS.
                            if let Expr::Call { callee, args, .. } = expr {
                                if self.user_defs.contains_key(&callee.name) {
                                    self.lower_gate_call(&[], callee, args, &[], span, out)?;
                                    let binding = self.last_def_return.take();
                                    if let Some(b) = binding {
                                        return self.fold_def_return_to_decl_lhs(name, 0, b, span);
                                    }
                                    return Ok(());
                                }
                                // An `extern` declaration call passes through as an
                                // opaque gate instruction (policy D8); its return value
                                // has no compile-time representation, so bind the LHS to
                                // the type's zero value to keep later reads resolvable.
                                if matches!(
                                    self.declared_atomic_gates.get(&callee.name),
                                    Some(None)
                                ) {
                                    self.lower_gate_call(&[], callee, args, &[], span, out)?;
                                    let default = match ty.scalar {
                                        ScalarType::Bool => ConstVal::Bool(false),
                                        ScalarType::Bit => ConstVal::Bit(false),
                                        ScalarType::Int | ScalarType::Uint | ScalarType::Float
                                        | ScalarType::Angle => ConstVal::Int(0),
                                        ScalarType::Duration => ConstVal::Duration(ParamExpr::zero()),
                                        ScalarType::Stretch => {
                                            ConstVal::Stretch(ParamExpr::Symbol(name.name.clone()))
                                        }
                                        ScalarType::Complex => ConstVal::Float(0.0),
                                        ScalarType::Qubit => ConstVal::Int(0),
                                    };
                                    self.const_env.insert(name.name.clone(), default);
                                    self.param_env.remove(&name.name);
                                    return Ok(());
                                }
                            }
                            let raw_val = self.eval_const_val(expr)?;
                            let val = match ty.scalar {
                                ScalarType::Stretch => match raw_val {
                                    ConstVal::Stretch(_) => raw_val,
                                    other => {
                                        return Err(self.err(
                                            "E004",
                                            format!(
                                                "cannot initialize 'stretch' variable '{}' with a {} value",
                                                name.name,
                                                const_variant_name(&other)
                                            ),
                                            span,
                                            None,
                                        ));
                                    }
                                },
                                ScalarType::Duration => match raw_val {
                                    ConstVal::Duration(_) => raw_val,
                                    ConstVal::Stretch(p) => ConstVal::Duration(p),
                                    other => {
                                        return Err(self.err(
                                            "E004",
                                            format!(
                                                "cannot initialize 'duration' variable '{}' with a {} value",
                                                name.name,
                                                const_variant_name(&other)
                                            ),
                                            span,
                                            None,
                                        ));
                                    }
                                },
                                _ => raw_val,
                            };
                            let f = val.as_f64();
                            self.const_env.insert(name.name.clone(), val);
                            if let Some(f) = f {
                                self.param_env
                                    .insert(name.name.clone(), ParamExpr::Const(f));
                            } else {
                                self.param_env.remove(&name.name);
                            }
                            Ok(())
                        }
                        ClassicalInit::Measure(_) => Err(self.err(
                            "E004",
                            "measurement result can only initialize a 'bit' or 'bit[N]' declaration",
                            span,
                            None,
                        )),
                    }
                } else if is_const {
                    Err(self.err(
                        "E004",
                        format!(
                            "'const' declaration '{}' requires an initializer",
                            name.name
                        ),
                        span,
                        None,
                    ))
                } else {
                    // Uninitialized non-const scalar: bind a default so later reads
                    // (e.g. `while(~success)` in msd.qasm) resolve. OpenQASM 3 leaves
                    // the value undefined; rustsetta picks the type's zero value (or an
                    // opaque symbolic `ParamExpr::Symbol` for `stretch`).
                    let default = match ty.scalar {
                        ScalarType::Bool => ConstVal::Bool(false),
                        ScalarType::Bit => ConstVal::Bit(false),
                        ScalarType::Int
                        | ScalarType::Uint
                        | ScalarType::Float
                        | ScalarType::Angle => ConstVal::Int(0),
                        ScalarType::Duration => ConstVal::Duration(ParamExpr::zero()),
                        ScalarType::Stretch => {
                            ConstVal::Stretch(ParamExpr::Symbol(name.name.clone()))
                        }
                        ScalarType::Complex => ConstVal::Float(0.0),
                        ScalarType::Qubit => {
                            return Err(self.err(
                                "E004",
                                "qubit declarations require a quantum scope",
                                span,
                                None,
                            ))
                        }
                    };
                    self.const_env.insert(name.name.clone(), default);
                    self.param_env.remove(&name.name);
                    Ok(())
                }
            }
        }
    }

    fn lower_array_decl(
        &mut self,
        ty: &ArrayType,
        name: &Ident,
        init: Option<&Expr>,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        if self.in_gate_body {
            return Err(self.err(
                "E006",
                "cannot declare arrays inside a 'gate' body",
                span,
                None,
            ));
        }
        if ty.elem.scalar == ScalarType::Qubit {
            return Err(self.err(
                "E004",
                "array element type cannot be 'qubit'",
                ty.elem.span,
                None,
            ));
        }

        let val = if let Some(dim_expr) = &ty.dim_eq {
            let rank = self.eval_const_i64(dim_expr, "array rank (#dim)")?;
            if rank < 0 {
                return Err(self.err(
                    "E003",
                    format!("array rank (#dim) must be non-negative, got {rank}"),
                    dim_expr.span(),
                    None,
                ));
            }
            let Some(init_expr) = init else {
                return Err(self.err(
                    "E004",
                    format!(
                        "array '{}' declared with '#dim=' requires an initializer",
                        name.name
                    ),
                    span,
                    None,
                ));
            };
            let v = self.eval_const_val(init_expr)?;
            self.validate_array_rank(&v, rank as usize, ty.elem.scalar, init_expr.span())?;
            v
        } else {
            let dims = self.eval_array_dims(&ty.dims)?;
            if let Some(init_expr) = init {
                let v = self.eval_const_val(init_expr)?;
                self.validate_array_shape(&v, &dims, ty.elem.scalar, init_expr.span())?;
                v
            } else {
                let default_elem = self.default_array_elem(&ty.elem, span)?;
                build_zero_array(&dims, &default_elem)
            }
        };

        self.const_env.insert(name.name.clone(), val);
        self.param_env.remove(&name.name);
        Ok(())
    }

    fn eval_array_dims(&self, dim_exprs: &[Expr]) -> Result<Vec<usize>, Diagnostic> {
        let mut dims = Vec::with_capacity(dim_exprs.len());
        let mut total: usize = 1;
        for d_expr in dim_exprs {
            let d = self.eval_const_i64(d_expr, "array dimension")?;
            if d < 0 {
                return Err(self.err(
                    "E003",
                    format!("array dimension must be non-negative, got {d}"),
                    d_expr.span(),
                    None,
                ));
            }
            let d_usize = usize::try_from(d).map_err(|_| {
                self.err(
                    "E007",
                    format!("array dimension {d} overflows platform usize"),
                    d_expr.span(),
                    None,
                )
            })?;
            total = total.checked_mul(d_usize).ok_or_else(|| {
                self.err(
                    "E007",
                    "array total element count overflowed",
                    d_expr.span(),
                    None,
                )
            })?;
            if total > self.limits.max_instructions {
                return Err(self.err(
                    "E007",
                    format!(
                        "array total element count {total} exceeds CompileLimits::max_instructions ({})",
                        self.limits.max_instructions
                    ),
                    d_expr.span(),
                    None,
                ));
            }
            dims.push(d_usize);
        }
        Ok(dims)
    }

    fn default_array_elem(&self, ty: &TypeSpec, span: SourceSpan) -> Result<ConstVal, Diagnostic> {
        match ty.scalar {
            ScalarType::Int => Ok(ConstVal::Int(0)),
            ScalarType::Uint => Ok(ConstVal::Uint(0)),
            ScalarType::Float => Ok(ConstVal::Float(0.0)),
            ScalarType::Angle => Ok(ConstVal::Angle(0.0)),
            ScalarType::Bool => Ok(ConstVal::Bool(false)),
            ScalarType::Bit => {
                if ty.designator.is_some() {
                    let width = self.resolve_decl_width(ty, "bit")?;
                    if width > 64 {
                        return Err(self.err(
                            "E007",
                            format!("bit width {width} exceeds 64-bit constant limit"),
                            span,
                            None,
                        ));
                    }
                    if width == 1 {
                        Ok(ConstVal::Bit(false))
                    } else {
                        Ok(ConstVal::BitString { value: 0, width })
                    }
                } else {
                    Ok(ConstVal::Bit(false))
                }
            }
            ScalarType::Complex => Ok(ConstVal::Complex(0.0, 0.0)),
            ScalarType::Duration => Ok(ConstVal::Duration(ParamExpr::zero())),
            ScalarType::Stretch => Err(self.err(
                "E004",
                "array element type cannot be 'stretch'",
                ty.span,
                None,
            )),
            ScalarType::Qubit => Err(self.err(
                "E004",
                "array element type cannot be 'qubit'",
                ty.span,
                None,
            )),
        }
    }

    fn validate_array_elem_type(
        &self,
        val: &ConstVal,
        elem_ty: ScalarType,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        let ok = match elem_ty {
            ScalarType::Int => matches!(val, ConstVal::Int(_) | ConstVal::Uint(_)),
            ScalarType::Uint => {
                matches!(val, ConstVal::Uint(_)) || matches!(val, ConstVal::Int(i) if *i >= 0)
            }
            ScalarType::Float | ScalarType::Angle => {
                matches!(
                    val,
                    ConstVal::Float(_) | ConstVal::Angle(_) | ConstVal::Int(_) | ConstVal::Uint(_)
                )
            }
            ScalarType::Bool => matches!(val, ConstVal::Bool(_) | ConstVal::Bit(_)),
            ScalarType::Bit => matches!(
                val,
                ConstVal::Bit(_)
                    | ConstVal::Bool(_)
                    | ConstVal::BitString { .. }
                    | ConstVal::Int(0 | 1)
                    | ConstVal::Uint(0 | 1)
            ),
            ScalarType::Complex => matches!(
                val,
                ConstVal::Complex(..)
                    | ConstVal::Float(_)
                    | ConstVal::Angle(_)
                    | ConstVal::Int(_)
                    | ConstVal::Uint(_)
            ),
            ScalarType::Duration => matches!(val, ConstVal::Duration(_)),
            ScalarType::Stretch | ScalarType::Qubit => false,
        };
        if !ok {
            return Err(self.err(
                "E004",
                format!(
                    "array element type mismatch: expected {:?}, found {}",
                    elem_ty,
                    const_variant_name(val)
                ),
                span,
                None,
            ));
        }
        Ok(())
    }

    fn validate_array_shape(
        &self,
        val: &ConstVal,
        dims: &[usize],
        elem_ty: ScalarType,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        let Some((&expected, rest)) = dims.split_first() else {
            if matches!(val, ConstVal::Array(_)) {
                return Err(self.err(
                    "E004",
                    "array initializer has more dimensions than declared",
                    span,
                    None,
                ));
            }
            return self.validate_array_elem_type(val, elem_ty, span);
        };
        match val {
            ConstVal::Array(items) => {
                if items.len() != expected {
                    return Err(self.err(
                        "E004",
                        format!(
                            "array initializer length {} does not match declared dimension {}",
                            items.len(),
                            expected
                        ),
                        span,
                        None,
                    ));
                }
                for item in items {
                    self.validate_array_shape(item, rest, elem_ty, span)?;
                }
                Ok(())
            }
            other => Err(self.err(
                "E004",
                format!(
                    "expected array of length {expected}, found {}",
                    const_variant_name(other)
                ),
                span,
                None,
            )),
        }
    }

    fn validate_array_rank(
        &self,
        val: &ConstVal,
        expected_rank: usize,
        elem_ty: ScalarType,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        if expected_rank == 0 {
            if matches!(val, ConstVal::Array(_)) {
                return Err(self.err(
                    "E004",
                    "array nesting depth exceeds declared '#dim'",
                    span,
                    None,
                ));
            }
            return self.validate_array_elem_type(val, elem_ty, span);
        }
        match val {
            ConstVal::Array(items) => {
                for item in items {
                    self.validate_array_rank(item, expected_rank - 1, elem_ty, span)?;
                }
                Ok(())
            }
            other => Err(self.err(
                "E004",
                format!(
                    "expected array with {expected_rank} remaining dimension(s), found {}",
                    const_variant_name(other)
                ),
                span,
                None,
            )),
        }
    }

    fn validate_array_arg(
        &self,
        val: &ConstVal,
        arr_ty: &ArrayType,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        if !matches!(val, ConstVal::Array(_)) {
            return Err(self.err(
                "E004",
                format!("expected array argument, found {}", const_variant_name(val)),
                span,
                None,
            ));
        }
        if let Some(dim_expr) = &arr_ty.dim_eq {
            let rank = self.eval_const_i64(dim_expr, "array rank (#dim)")?;
            if rank < 0 {
                return Err(self.err(
                    "E003",
                    format!("array rank (#dim) must be non-negative, got {rank}"),
                    dim_expr.span(),
                    None,
                ));
            }
            self.validate_array_rank(val, rank as usize, arr_ty.elem.scalar, span)
        } else {
            let dims = self.eval_array_dims(&arr_ty.dims)?;
            self.validate_array_shape(val, &dims, arr_ty.elem.scalar, span)
        }
    }

    /// Folds a `def` return binding into a declaration LHS.
    /// - `ReturnBinding::Const(val)`: inserts into `const_env` (and `param_env`
    ///   when the value folds to a float).
    /// - `ReturnBinding::Clbit(wires)`: the def's `return measure q;` already
    ///   emitted `Measure` instructions targeting freshly-allocated clbits; bind
    ///   those wires to the LHS name so later reads resolve to the measured bits.
    ///   Known Phase 1 limitation: the LHS's own allocated wires become unused.
    fn fold_def_return_to_decl_lhs(
        &mut self,
        name: &Ident,
        lhs_len: u32,
        binding: ReturnBinding,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        match binding {
            ReturnBinding::Const(val) => {
                let f = val.as_f64();
                self.const_env.insert(name.name.clone(), val);
                if let Some(f) = f {
                    self.param_env
                        .insert(name.name.clone(), ParamExpr::Const(f));
                }
                Ok(())
            }
            ReturnBinding::Clbit(wires) => {
                if wires.len() != lhs_len as usize {
                    return Err(self.err(
                        "E004",
                        format!(
                            "def returned {} classical bits but '{}' is declared with width {}",
                            wires.len(),
                            name.name,
                            lhs_len
                        ),
                        span,
                        None,
                    ));
                }
                // The measured wires become the LHS register; the LHS's own
                // allocated wires are unused but valid (Phase 1 limitation).
                self.clbit_env.insert(name.name.clone(), wires);
                Ok(())
            }
        }
    }

    /// Folds a `def` return binding into an assignment target.
    /// - `ReturnBinding::Const(val)`: inserts into `const_env` (and `param_env`
    ///   when the value folds to a float).
    /// - `ReturnBinding::Clbit(wires)`: binds the measured wires to the target
    ///   name in `clbit_env` (no `clbit_const_env` — a runtime measurement is
    ///   not a constant).
    fn fold_def_return_to_assign_target(
        &mut self,
        target: &IndexedTarget,
        binding: ReturnBinding,
        span: SourceSpan,
    ) -> Result<(), Diagnostic> {
        match binding {
            ReturnBinding::Const(val) => {
                if matches!(
                    self.const_env.get(&target.name.name),
                    Some(ConstVal::Array(_))
                ) {
                    return Err(self.err(
                        "E006",
                        "runtime array mutation is not representable in the current IR",
                        span,
                        None,
                    ));
                }
                if !target.indices.is_empty() {
                    return Err(self.err(
                        "E006",
                        "indexed assignment targets require a classical bit register",
                        span,
                        Some("Use compile-time 'const' variables or 'c = measure q;'.".into()),
                    ));
                }
                let f = val.as_f64();
                self.const_env.insert(target.name.name.clone(), val);
                if let Some(f) = f {
                    self.param_env
                        .insert(target.name.name.clone(), ParamExpr::Const(f));
                }
                Ok(())
            }
            ReturnBinding::Clbit(wires) => {
                if !target.indices.is_empty() {
                    return Err(self.err(
                        "E006",
                        "indexed assignment targets require a classical bit register",
                        span,
                        Some("Use compile-time 'const' variables or 'c = measure q;'.".into()),
                    ));
                }
                let lhs_wires = self.resolve_clbit_target(target)?;
                if wires.len() != lhs_wires.len() {
                    return Err(self.err(
                        "E004",
                        format!(
                            "def returned {} classical bits but '{}' is declared with width {}",
                            wires.len(),
                            target.name.name,
                            lhs_wires.len()
                        ),
                        span,
                        None,
                    ));
                }
                self.clbit_env.insert(target.name.name.clone(), wires);
                Ok(())
            }
        }
    }

    fn resolve_decl_width(&self, ty: &TypeSpec, label: &str) -> Result<u32, Diagnostic> {
        let Some(expr) = &ty.designator else {
            return Ok(1);
        };
        let n = self.eval_const_i64(expr, &format!("{label} register size"))?;
        if n < 0 {
            return Err(self.err(
                "E003",
                format!("{label} register width must be non-negative, got {n}"),
                expr.span(),
                None,
            ));
        }
        u32::try_from(n).map_err(|_| {
            self.err(
                "E007",
                format!("{label} register width {n} overflows u32"),
                expr.span(),
                None,
            )
        })
    }

    fn emit_measurements(
        &mut self,
        qubits: &[QubitId],
        clbits: Option<&[ClbitId]>,
        span: SourceSpan,
        out: &mut Vec<Instruction>,
    ) -> Result<(), Diagnostic> {
        if let Some(cs) = clbits {
            if qubits.len() != cs.len() {
                return Err(self.err(
                    "E005",
                    format!(
                        "measurement broadcast mismatch: {} qubits measured into {} classical bits",
                        qubits.len(),
                        cs.len()
                    ),
                    span,
                    None,
                ));
            }
            for (&q, &c) in qubits.iter().zip(cs.iter()) {
                self.push_instr(
                    out,
                    Instruction::Measure {
                        qubit: q,
                        clbit: Some(c),
                        span,
                    },
                    span,
                )?;
                // Measured bits are no longer compile-time constants.
                self.clbit_const_env.remove(&c);
            }
        } else {
            for &q in qubits {
                self.push_instr(
                    out,
                    Instruction::Measure {
                        qubit: q,
                        clbit: None,
                        span,
                    },
                    span,
                )?;
            }
        }
        Ok(())
    }

    fn lower_for_stmt(
        &mut self,
        var_name: &Ident,
        iterable: &ForIterable,
        body: &[Stmt],
        span: SourceSpan,
        out: &mut Vec<Instruction>,
    ) -> Result<(), Diagnostic> {
        let values = self.eval_for_iterable(iterable, span)?;
        let prev_const = self.const_env.get(&var_name.name).cloned();
        let prev_param = self.param_env.get(&var_name.name).cloned();

        let saved_depth = self.loop_depth;
        self.loop_depth += 1;
        // Per-iteration classical scope isolation: a `bit`/`creg` declared inside
        // the loop body must not collide with the previous iteration's binding
        // (each unrolled iteration re-declares it). Snapshot the classical name
        // bindings before the loop and restore them after every iteration, so
        // body-declared names are fresh each time while outer names stay bound.
        // The wires stay live in the emitted instructions; only the name bindings
        // are reset. (`num_clbits` keeps growing, so each iteration's fresh
        // declarations get distinct wires.)
        let saved_clbits = self.clbit_env.clone();
        let saved_clbit_consts = self.clbit_const_env.clone();
        let lower_res = (|| {
            for val in values {
                let f = val.as_f64();
                self.const_env.insert(var_name.name.clone(), val);
                if let Some(f) = f {
                    self.param_env
                        .insert(var_name.name.clone(), ParamExpr::Const(f));
                }
                let body_res = (|| {
                    for s in body {
                        self.lower_stmt(s, out)?;
                    }
                    Ok(())
                })();
                self.clbit_env = saved_clbits.clone();
                self.clbit_const_env = saved_clbit_consts.clone();
                body_res?;
            }
            Ok(())
        })();
        self.loop_depth = saved_depth;
        lower_res?;

        match prev_const {
            Some(old) => {
                self.const_env.insert(var_name.name.clone(), old);
            }
            None => {
                self.const_env.remove(&var_name.name);
            }
        }
        match prev_param {
            Some(old) => {
                self.param_env.insert(var_name.name.clone(), old);
            }
            None => {
                self.param_env.remove(&var_name.name);
            }
        }
        Ok(())
    }

    /// True if `expr` references any classical bit declared in `clbit_env` (a
    /// measurement target or classical register), so it cannot fold to a
    /// compile-time constant. Walks Ident/Index/Cast/Unary/Binary; anything else
    /// (literals, calls) is treated as constant.
    fn expr_references_clbit(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Ident(id) => self.clbit_env.contains_key(&id.name),
            Expr::Index { target, .. } => self.expr_references_clbit(target),
            Expr::Cast { operand, .. } => self.expr_references_clbit(operand),
            Expr::Unary { operand, .. } => self.expr_references_clbit(operand),
            Expr::Binary { lhs, rhs, .. } => {
                self.expr_references_clbit(lhs) || self.expr_references_clbit(rhs)
            }
            _ => false,
        }
    }

    fn eval_for_iterable(
        &self,
        iterable: &ForIterable,
        span: SourceSpan,
    ) -> Result<Vec<ConstVal>, Diagnostic> {
        match iterable {
            ForIterable::Range(range) => {
                // A range bound fed by a measurement (a clbit read, directly or
                // nested inside an expression like `int(c) + 1`) cannot be folded
                // at compile time; report the specific diagnostic rather than a
                // generic "unbound constant identifier" / "mismatched operand types".
                let check_bound = |this: &Self, e: &Expr| -> Result<(), Diagnostic> {
                    if this.expr_references_clbit(e) {
                        return Err(this.err(
                            "E006",
                            "measurement-bounded for loops require runtime classical evaluation",
                            range.span,
                            None,
                        ));
                    }
                    match this.eval_runtime_value(e) {
                        Ok(ConstVal::ClbitRead(_)) | Ok(ConstVal::ClbitSliceRead { .. }) => {
                            Err(this.err(
                                "E006",
                                "measurement-bounded for loops require runtime classical evaluation",
                                range.span,
                                None,
                            ))
                        }
                        Ok(_) => Ok(()),
                        Err(e) => Err(e),
                    }
                };
                let start = match &range.start {
                    Some(e) => {
                        check_bound(self, e)?;
                        self.eval_const_i64(e, "for-loop range start")?
                    }
                    None => 0,
                };
                let step = match &range.step {
                    Some(e) => {
                        check_bound(self, e)?;
                        self.eval_const_i64(e, "for-loop range step")?
                    }
                    None => 1,
                };
                let stop_expr = range.stop.as_ref().ok_or_else(|| {
                    self.err(
                        "E006",
                        "for-loop range requires an explicit stop bound",
                        range.span,
                        None,
                    )
                })?;
                check_bound(self, stop_expr)?;
                let stop = self.eval_const_i64(stop_expr, "for-loop range stop")?;

                if step == 0 {
                    return Err(self.err(
                        "E006",
                        "for-loop range step cannot be 0",
                        range.span,
                        None,
                    ));
                }

                let mut vals = Vec::new();
                let mut cur = start;
                if step > 0 {
                    while cur <= stop {
                        if vals.len() >= self.limits.max_loop_iterations {
                            return Err(self.err(
                                "E007",
                                format!(
                                    "for-loop exceeded max_loop_iterations ({})",
                                    self.limits.max_loop_iterations
                                ),
                                range.span,
                                None,
                            ));
                        }
                        vals.push(ConstVal::Int(cur));
                        match cur.checked_add(step) {
                            Some(next) => cur = next,
                            None => break,
                        }
                    }
                } else {
                    while cur >= stop {
                        if vals.len() >= self.limits.max_loop_iterations {
                            return Err(self.err(
                                "E007",
                                format!(
                                    "for-loop exceeded max_loop_iterations ({})",
                                    self.limits.max_loop_iterations
                                ),
                                range.span,
                                None,
                            ));
                        }
                        vals.push(ConstVal::Int(cur));
                        match cur.checked_add(step) {
                            Some(next) => cur = next,
                            None => break,
                        }
                    }
                }
                Ok(vals)
            }
            ForIterable::Set(items) => {
                if items.len() > self.limits.max_loop_iterations {
                    return Err(self.err(
                        "E007",
                        format!(
                            "set literal length {} exceeds max_loop_iterations ({})",
                            items.len(),
                            self.limits.max_loop_iterations
                        ),
                        span,
                        None,
                    ));
                }
                items.iter().map(|e| self.eval_const_val(e)).collect()
            }
            ForIterable::Expr(e) => {
                if let Ok(ConstVal::Array(items)) = self.eval_const_val(e) {
                    if items.len() > self.limits.max_loop_iterations {
                        return Err(self.err(
                            "E007",
                            format!(
                                "array length {} exceeds max_loop_iterations ({})",
                                items.len(),
                                self.limits.max_loop_iterations
                            ),
                            span,
                            None,
                        ));
                    }
                    return Ok(items);
                }
                Err(self.err(
                    "E006",
                    "for-loop iterable must be a range '[start:stop]', discrete set '{...}', or compile-time array",
                    e.span(),
                    None,
                ))
            }
        }
    }

    // -------------------------------------------------------------------------
    // Gate Calls & Complete Modifier Algebra
    // -------------------------------------------------------------------------

    fn extract_modifiers(&self, mod_nodes: &[ModifierNode]) -> Result<GateModifiers, Diagnostic> {
        let mut mods = GateModifiers::default();
        // Evaluate right-to-left (inside-out) so controls prepend in exact outer->inner wire order.
        for node in mod_nodes.iter().rev() {
            match &node.kind {
                ModifierKind::Inv => {
                    mods.adjoint = !mods.adjoint;
                }
                ModifierKind::Pow(expr) => {
                    let k = self.eval_param_expr(expr)?;
                    mods.power = ParamExpr::Mul(Box::new(mods.power), Box::new(k)).simplify();
                }
                ModifierKind::Ctrl(opt_e) => {
                    let count = self.eval_ctrl_count(opt_e.as_ref(), node.span)?;
                    let mut prefix = vec![ControlPolarity::Pos; count];
                    prefix.extend(mods.controls);
                    mods.controls = prefix;
                }
                ModifierKind::NegCtrl(opt_e) => {
                    let count = self.eval_ctrl_count(opt_e.as_ref(), node.span)?;
                    let mut prefix = vec![ControlPolarity::Neg; count];
                    prefix.extend(mods.controls);
                    mods.controls = prefix;
                }
            }
        }
        Ok(mods)
    }

    fn eval_ctrl_count(
        &self,
        opt_expr: Option<&Expr>,
        span: SourceSpan,
    ) -> Result<usize, Diagnostic> {
        let Some(expr) = opt_expr else {
            return Ok(1);
        };
        let n = self.eval_const_i64(expr, "control modifier count")?;
        if n <= 0 {
            return Err(self.err(
                "E006",
                format!("control modifier count must be a positive integer, got {n}"),
                span,
                None,
            ));
        }
        if n as usize > self.limits.max_qubits as usize {
            return Err(self.err(
                "E007",
                format!("control count {n} exceeds max_qubits"),
                span,
                None,
            ));
        }
        Ok(n as usize)
    }

    fn lower_gate_call(
        &mut self,
        mod_nodes: &[ModifierNode],
        name: &Ident,
        param_exprs: &[Expr],
        qubit_ops: &[GateOperand],
        span: SourceSpan,
        out: &mut Vec<Instruction>,
    ) -> Result<(), Diagnostic> {
        // A call naming a user `def` subroutine (paren-only form `f(args);` or
        // gate-style `f q;` / `Ty(a) q, b;`) inlines the def body. This arm runs
        // BEFORE extract_modifiers so a gate-style def call with modifiers is
        // rejected cleanly rather than failing modifier evaluation first.
        if let Some(decl) = self.user_defs.get(&name.name).cloned() {
            if !mod_nodes.is_empty() {
                return Err(self.err(
                    "E006",
                    format!(
                        "gate modifiers on subroutine call '{}' are not supported",
                        name.name
                    ),
                    span,
                    None,
                ));
            }
            let total_args = param_exprs.len() + qubit_ops.len();
            if total_args != decl.params.len() {
                return Err(self.err(
                    "E004",
                    format!(
                        "subroutine '{}' expects {} argument(s), got {}",
                        name.name,
                        decl.params.len(),
                        total_args
                    ),
                    span,
                    None,
                ));
            }
            if self.call_stack.contains(&name.name) {
                return Err(self.err(
                    "E006",
                    format!("recursive subroutine call detected for '{}'", name.name),
                    span,
                    None,
                ));
            }
            if self.call_stack.len() >= self.limits.max_inline_depth {
                return Err(self.err(
                    "E007",
                    format!(
                        "subroutine inlining depth exceeded max_inline_depth ({})",
                        self.limits.max_inline_depth
                    ),
                    span,
                    None,
                ));
            }
            self.call_stack.push(name.name.clone());
            let res =
                (|| self.inline_def_call(&name.name, &decl, param_exprs, qubit_ops, span, out))();
            self.call_stack.pop();
            return res;
        }

        // An `extern` declaration call passes through as an opaque gate instruction
        // (policy D8: emitters reject it by name). Arguments are not interpreted as
        // gate parameters in Phase 1 — a classical argument (e.g. `vote(c)`) has no
        // `ParamExpr` representation, and the emitter rejects the gate regardless.
        if matches!(
            self.declared_atomic_gates.get(&name.name),
            Some(None) // opaque extern/defcal gate, no known signature
        ) {
            let mods = self.extract_modifiers(mod_nodes)?;
            let broadcast_calls = self.resolve_broadcast_operands(qubit_ops, span)?;
            for qubits in broadcast_calls {
                self.push_instr(
                    out,
                    Instruction::Gate {
                        name: name.name.clone(),
                        params: vec![],
                        qubits,
                        modifiers: mods.clone(),
                        span,
                    },
                    span,
                )?;
            }
            return Ok(());
        }

        let mods = self.extract_modifiers(mod_nodes)?;
        let params: Vec<ParamExpr> = param_exprs
            .iter()
            .map(|p| self.eval_param_expr(p))
            .collect::<Result<_, _>>()?;
        let broadcast_calls = self.resolve_broadcast_operands(qubit_ops, span)?;

        // Special internal `__gphase__` produced by `ctrl @ gphase(λ) a;`
        if name.name == "__gphase__" {
            if params.len() != 1 {
                return Err(self.err("E004", "gphase expects 1 angle parameter", span, None));
            }
            let mut angle =
                ParamExpr::Mul(Box::new(params[0].clone()), Box::new(mods.power)).simplify();
            if mods.adjoint {
                angle = angle.negate();
            }
            for call_qubits in broadcast_calls {
                if call_qubits.len() != mods.controls.len() {
                    return Err(self.err(
                        "E004",
                        format!(
                            "controlled gphase expected {} control qubits, got {}",
                            mods.controls.len(),
                            call_qubits.len()
                        ),
                        span,
                        None,
                    ));
                }
                self.emit_promoted_gphase(&angle, &call_qubits, &mods.controls, span, out)?;
            }
            return Ok(());
        }

        // 1. User-defined composite `gate` declaration -> recursive inlining with modifier algebra
        if let Some(decl) = self.user_gates.get(&name.name).cloned() {
            if params.len() != decl.params.len() {
                return Err(self.err(
                    "E004",
                    format!(
                        "gate '{}' expects {} angle parameter(s), got {}",
                        name.name,
                        decl.params.len(),
                        params.len()
                    ),
                    span,
                    None,
                ));
            }
            let expected_qubits = mods.controls.len() + decl.qubits.len();
            for call_qubits in &broadcast_calls {
                if call_qubits.len() != expected_qubits {
                    return Err(self.err(
                        "E004",
                        format!(
                            "gate '{}' (with {} control(s)) expects {} qubit operand(s), got {}",
                            name.name,
                            mods.controls.len(),
                            expected_qubits,
                            call_qubits.len()
                        ),
                        span,
                        None,
                    ));
                }
            }

            if self.call_stack.contains(&name.name) {
                return Err(self.err(
                    "E006",
                    format!("recursive gate call detected for '{}'", name.name),
                    span,
                    None,
                ));
            }
            if self.call_stack.len() >= self.limits.max_inline_depth {
                return Err(self.err(
                    "E007",
                    format!(
                        "gate inlining depth exceeded max_inline_depth ({})",
                        self.limits.max_inline_depth
                    ),
                    span,
                    None,
                ));
            }

            self.call_stack.push(name.name.clone());
            let res = (|| {
                for call_qubits in broadcast_calls {
                    self.inline_user_gate(
                        &name.name,
                        &decl,
                        &params,
                        &call_qubits,
                        &mods,
                        span,
                        out,
                    )?;
                }
                Ok(())
            })();
            self.call_stack.pop();
            return res;
        }

        // 2. Atomic standard gate or calibrated/custom opaque gate
        if let Some(opt_arity) = self.declared_atomic_gates.get(&name.name).copied() {
            if let Some((exp_params, exp_targets)) = opt_arity {
                if params.len() != exp_params {
                    return Err(self.err(
                        "E004",
                        format!(
                            "gate '{}' expects {exp_params} parameter(s), got {}",
                            name.name,
                            params.len()
                        ),
                        span,
                        None,
                    ));
                }
                let exp_qubits = mods.controls.len() + exp_targets;
                for call_qubits in &broadcast_calls {
                    if call_qubits.len() != exp_qubits {
                        return Err(self.err(
                            "E004",
                            format!(
                                "gate '{}' (with {} control(s)) expects {exp_qubits} qubit(s), got {}",
                                name.name,
                                mods.controls.len(),
                                call_qubits.len()
                            ),
                            span,
                            None,
                        ));
                    }
                }
            }
        } else if !self.limits.allow_undeclared_gates {
            let hint = if atomic_stdgate_arity(&name.name).is_some() {
                Some("Add 'include \"stdgates.inc\";' at the top of the program.".to_string())
            } else {
                Some(
                    "Declare the gate with 'gate', add a 'defcal', or enable CompileLimits::allow_undeclared_gates."
                        .to_string(),
                )
            };
            return Err(self.err(
                "E004",
                format!("unknown gate '{}'", name.name),
                name.span,
                hint,
            ));
        }

        for qubits in broadcast_calls {
            self.push_instr(
                out,
                Instruction::Gate {
                    name: name.name.clone(),
                    params: params.clone(),
                    qubits,
                    modifiers: mods.clone(),
                    span,
                },
                span,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn inline_user_gate(
        &mut self,
        gate_name: &str,
        decl: &UserGateDecl,
        actual_params: &[ParamExpr],
        all_qubits: &[QubitId],
        mods: &GateModifiers,
        call_span: SourceSpan,
        out: &mut Vec<Instruction>,
    ) -> Result<(), Diagnostic> {
        // Check `pow(k)` on composite user gate: must be an exact integer constant
        let power_int: i64 = match mods.power.as_const() {
            Some(f) if f.fract() == 0.0 && f >= (i64::MIN as f64) && f <= (i64::MAX as f64) => {
                f as i64
            }
            _ => {
                return Err(self.err(
                    "E006",
                    format!(
                        "fractional or symbolic 'pow()' modifier on composite user-defined gate '{gate_name}' cannot be unrolled statically"
                    ),
                    call_span,
                    Some("Apply fractional/symbolic 'pow()' directly to standard basis gates.".into()),
                ));
            }
        };

        if power_int == 0 {
            return Ok(());
        }

        let reps = power_int.unsigned_abs() as usize;
        if reps > self.limits.max_loop_iterations {
            return Err(self.err(
                "E007",
                format!(
                    "pow({power_int}) unrolling on gate '{gate_name}' exceeds max_loop_iterations ({})",
                    self.limits.max_loop_iterations
                ),
                call_span,
                None,
            ));
        }
        let effective_adjoint = if power_int < 0 {
            !mods.adjoint
        } else {
            mods.adjoint
        };

        let num_ctrls = mods.controls.len();
        let (ctrl_qubits, target_qubits) = all_qubits.split_at(num_ctrls);

        // Snapshot caller scopes by moving the live maps out (O(1), no deep clone);
        // fresh empty maps take their place for the gate body.
        let saved_qubits = std::mem::take(&mut self.qubit_env);
        let saved_params = std::mem::take(&mut self.param_env);
        let saved_consts = std::mem::take(&mut self.const_env);
        let saved_gphase = self.global_phase.clone();
        let saved_in_gate = self.in_gate_body;
        let saved_loop_depth = self.loop_depth;
        self.qubit_env = HashMap::new();
        self.param_env = HashMap::new();
        self.const_env = HashMap::new();
        for (formal_q, &actual_q) in decl.qubits.iter().zip(target_qubits.iter()) {
            self.qubit_env.insert(formal_q.clone(), vec![actual_q]);
        }
        for (formal_p, actual_p) in decl.params.iter().zip(actual_params.iter()) {
            self.param_env.insert(formal_p.clone(), actual_p.clone());
            if let Some(c) = actual_p.as_const() {
                self.const_env.insert(formal_p.clone(), ConstVal::Float(c));
            } else {
                self.const_env.remove(formal_p);
            }
        }
        self.global_phase = ParamExpr::zero();
        self.in_gate_body = true;
        self.loop_depth = 0;

        let mut body_instrs = Vec::new();
        let lower_res = (|| {
            for _ in 0..reps {
                for s in &decl.body {
                    self.lower_stmt(s, &mut body_instrs)?;
                }
            }
            Ok(())
        })();

        let mut local_gphase = self.global_phase.clone();

        // Restore caller scopes immediately
        self.qubit_env = saved_qubits;
        self.param_env = saved_params;
        self.const_env = saved_consts;
        self.global_phase = saved_gphase;
        self.in_gate_body = saved_in_gate;
        self.loop_depth = saved_loop_depth;

        lower_res?;

        // Apply `inv @`: reverse instruction order and invert every inner gate + gphase
        if effective_adjoint {
            local_gphase = local_gphase.negate();
            invert_instruction_sequence(&mut body_instrs);
        }

        // Stamp call-site span on inlined instructions whose span came from an included file
        for instr in &mut body_instrs {
            stamp_call_span_if_included(instr, call_span);
        }

        // Apply `ctrl @` / `negctrl @`: prepend control wires & promote `local_gphase`
        if !mods.controls.is_empty() {
            for instr in &mut body_instrs {
                if let Instruction::Gate {
                    qubits, modifiers, ..
                } = instr
                {
                    let mut new_qs = ctrl_qubits.to_vec();
                    new_qs.append(qubits);
                    *qubits = new_qs;

                    let mut new_ctrls = mods.controls.clone();
                    new_ctrls.append(&mut modifiers.controls);
                    modifiers.controls = new_ctrls;
                }
            }
            if !local_gphase.is_zero() {
                self.emit_promoted_gphase(
                    &local_gphase,
                    ctrl_qubits,
                    &mods.controls,
                    call_span,
                    &mut body_instrs,
                )?;
            }
        } else if !local_gphase.is_zero() {
            self.global_phase = ParamExpr::add(std::mem::take(&mut local_gphase), local_gphase);
        }

        out.extend(body_instrs);
        Ok(())
    }

    /// Inlines a `def` subroutine call: pre-resolves arguments against the caller's
    /// scope, snapshots the caller scopes (scope isolation), lowers the body with
    /// top-level `return` interception, then restores the caller scopes.
    fn inline_def_call(
        &mut self,
        def_name: &str,
        decl: &UserDefDecl,
        param_exprs: &[Expr],
        qubit_ops: &[GateOperand],
        call_span: SourceSpan,
        out: &mut Vec<Instruction>,
    ) -> Result<(), Diagnostic> {
        // 1. Pre-resolve every actual argument against the CALLER's scope, before
        //    the scopes are taken away. Walk decl.params positionally; each formal
        //    consumes the next available actual from the correct source:
        //    - a `Qubit` formal pulls the next `qubit_ops` entry (gate-style form
        //      `Ty(1) q[0], b;`) if any remain, else the next `param_exprs` entry
        //      (paren form `f(1, q[0]);`).
        //    - a `Scalar` formal pulls the next `param_exprs` entry.
        //    The count check in the caller guarantees the sources are exhausted exactly.
        let mut pre_bound_qubits: Vec<(String, Vec<QubitId>)> = Vec::new();
        let mut pre_bound_scalars: Vec<(String, ConstVal)> = Vec::new();
        let mut pi = 0usize; // index into param_exprs
        let mut qi = 0usize; // index into qubit_ops
        for formal in &decl.params {
            match &formal.ty {
                ast::DefParameterType::Qubit(_) => {
                    let qs = if qi < qubit_ops.len() {
                        let op = &qubit_ops[qi];
                        qi += 1;
                        self.resolve_gate_operand(op)?
                    } else {
                        let e = &param_exprs[pi];
                        pi += 1;
                        self.resolve_qubit_arg_expr(e)?
                    };
                    pre_bound_qubits.push((formal.name.name.clone(), qs));
                }
                ast::DefParameterType::Scalar(_) => {
                    let e = &param_exprs[pi];
                    pi += 1;
                    let val = self.eval_runtime_value(e)?;
                    pre_bound_scalars.push((formal.name.name.clone(), val));
                }
                ast::DefParameterType::CregLike { span, .. } => {
                    return Err(self.err(
                        "E006",
                        "creg/qreg subroutine arguments are deferred",
                        *span,
                        None,
                    ));
                }
                ast::DefParameterType::ArrayRef(arr_ty) => {
                    let e = &param_exprs[pi];
                    pi += 1;
                    let val = self.eval_const_val(e)?;
                    self.validate_array_arg(&val, arr_ty, e.span())?;
                    pre_bound_scalars.push((formal.name.name.clone(), val));
                }
            }
        }

        // 2. Snapshot caller scopes (std::mem::take, O(1)) — mirrors inline_user_gate.
        let saved_qubits = std::mem::take(&mut self.qubit_env);
        let saved_params = std::mem::take(&mut self.param_env);
        let saved_consts = std::mem::take(&mut self.const_env);
        let saved_clbits = std::mem::take(&mut self.clbit_env);
        let saved_clbit_consts = std::mem::take(&mut self.clbit_const_env);
        let saved_gphase = self.global_phase.clone();
        let saved_in_gate = self.in_gate_body;
        let saved_in_def = self.in_def_body;
        let saved_loop_depth = self.loop_depth;

        self.qubit_env = HashMap::new();
        self.param_env = HashMap::new();
        self.const_env = HashMap::new();
        self.clbit_env = HashMap::new();
        self.clbit_const_env = HashMap::new();
        self.global_phase = ParamExpr::zero();
        self.loop_depth = 0;
        self.in_def_body = true; // all defs: permits measure/if/while/return + local bit

        // 3. Bind pre-resolved values into the fresh scopes.
        for (name, qs) in pre_bound_qubits {
            self.qubit_env.insert(name, qs);
        }
        for (name, val) in pre_bound_scalars {
            if let Some(f) = val.as_f64() {
                self.param_env.insert(name.clone(), ParamExpr::Const(f));
            }
            self.const_env.insert(name, val);
        }

        // 4. Lower the body, intercepting top-level `return` (Step 6c).
        let mut body_instrs = Vec::new();
        let mut return_binding: Option<ReturnBinding> = None;
        let mut saw_return = false;
        let lower_res = (|| {
            for stmt in &decl.body {
                if let ast::Stmt::Return { value, span } = stmt {
                    saw_return = true;
                    return_binding =
                        Some(self.eval_return_value(value.as_ref(), *span, &mut body_instrs)?);
                    return Ok(()); // truncate: stop after the first return
                }
                self.lower_stmt(stmt, &mut body_instrs)?;
            }
            Ok(())
        })();

        let local_gphase = self.global_phase.clone();

        // 5. Restore caller scopes immediately (before propagating errors).
        self.qubit_env = saved_qubits;
        self.param_env = saved_params;
        self.const_env = saved_consts;
        self.clbit_env = saved_clbits;
        self.clbit_const_env = saved_clbit_consts;
        self.global_phase = saved_gphase;
        self.in_gate_body = saved_in_gate;
        self.in_def_body = saved_in_def;
        self.loop_depth = saved_loop_depth;

        lower_res?;

        // 6. Truncate at any __return__ sentinel that survived into the instruction
        // stream (a `return` nested inside if/while/for within the def body — out of
        // Phase 1's specially-handled top-level path).
        if let Some(pos) = body_instrs
            .iter()
            .position(|i| matches!(i, Instruction::Gate { name, .. } if name == "__return__"))
        {
            body_instrs.truncate(pos);
        }

        // 7. Enforce return diagnostics.
        if decl.return_type.is_some() && !saw_return {
            return Err(self.err(
                "E006",
                format!("def '{def_name}' declares a return type but never returns"),
                call_span,
                None,
            ));
        }
        if decl.return_type.is_none() {
            if let Some(ReturnBinding::Const(_)) = return_binding {
                return Err(self.err(
                    "E006",
                    "'return' with a value in a void 'def'",
                    call_span,
                    None,
                ));
            }
        }

        // 8. Stamp call-site spans on inlined instructions from included files.
        for instr in &mut body_instrs {
            stamp_call_span_if_included(instr, call_span);
        }

        // 9. Fold local gphase into the caller (defs have no ctrl, so just add).
        if !local_gphase.is_zero() {
            self.global_phase = ParamExpr::add(std::mem::take(&mut self.global_phase), local_gphase)
        }

        out.extend(body_instrs);

        // 10. Hand the binding to the caller (decl/assign RHS interception).
        self.last_def_return = return_binding;
        Ok(())
    }

    /// Evaluate a `return` expression in the def's isolated scope, emitting any
    /// Measure into `body_instrs`. Returns the binding for the caller.
    fn eval_return_value(
        &mut self,
        value: Option<&ast::ReturnExpr>,
        span: SourceSpan,
        body_instrs: &mut Vec<Instruction>,
    ) -> Result<ReturnBinding, Diagnostic> {
        match value {
            None => Ok(ReturnBinding::Const(ConstVal::Int(0))), // bare `return;`
            Some(ast::ReturnExpr::Measure(op)) => {
                let qs = self.resolve_gate_operand(op)?;
                // Allocate fresh clbits for the measurement result.
                let start = self.num_clbits;
                self.num_clbits += qs.len() as u32;
                let wires: Vec<ClbitId> = (start..start + qs.len() as u32).collect();
                self.emit_measurements(&qs, Some(&wires), span, body_instrs)?;
                Ok(ReturnBinding::Clbit(wires))
            }
            Some(ast::ReturnExpr::Expr(expr)) => {
                // `return <expr>;` or `return h q;` (Expr::QuantumCall).
                // A quantum call in return position evaluates the gate (emitting it)
                // and yields nothing meaningful as a value — defer.
                if let Expr::QuantumCall { .. } = expr {
                    return Err(self.err(
                        "E006",
                        "quantum call in return position is deferred",
                        expr.span(),
                        None,
                    ));
                }
                let val = self.eval_runtime_value(expr)?;
                Ok(ReturnBinding::Const(val))
            }
        }
    }

    /// Resolve a qubit actual-argument `Expr` (paren-form def call) to wire ids.
    /// Mirrors `resolve_gate_operand` but starts from an `Expr`.
    fn resolve_qubit_arg_expr(&self, expr: &Expr) -> Result<Vec<QubitId>, Diagnostic> {
        match expr {
            Expr::Ident(id) => self.qubit_env.get(&id.name).cloned().ok_or_else(|| {
                self.err(
                    "E004",
                    format!("unbound qubit register or alias '{}'", id.name),
                    id.span,
                    None,
                )
            }),
            Expr::Index {
                target,
                index,
                span,
            } => {
                let base = self.resolve_qubit_arg_expr(target)?;
                self.select_elements(&base, index, *span, "qubit")
            }
            other => Err(self.err(
                "E004",
                "expected a qubit register or index in a subroutine qubit argument",
                other.span(),
                None,
            )),
        }
    }

    /// Promotes a `gphase(α)` accumulated inside a controlled composite gate onto the control wires.
    fn emit_promoted_gphase(
        &mut self,
        angle: &ParamExpr,
        ctrl_qubits: &[QubitId],
        polarities: &[ControlPolarity],
        span: SourceSpan,
        out: &mut Vec<Instruction>,
    ) -> Result<(), Diagnostic> {
        if angle.is_zero() || ctrl_qubits.is_empty() {
            return Ok(());
        }
        let last_idx = ctrl_qubits.len() - 1;
        let target_q = ctrl_qubits[last_idx];
        let target_pol = polarities[last_idx];
        let leading_ctrls = polarities[..last_idx].to_vec();

        if target_pol == ControlPolarity::Neg {
            self.push_instr(
                out,
                Instruction::Gate {
                    name: "x".to_string(),
                    params: vec![],
                    qubits: vec![target_q],
                    modifiers: GateModifiers::default(),
                    span,
                },
                span,
            )?;
        }

        self.push_instr(
            out,
            Instruction::Gate {
                name: "p".to_string(),
                params: vec![angle.clone()],
                qubits: ctrl_qubits.to_vec(),
                modifiers: GateModifiers {
                    adjoint: false,
                    power: ParamExpr::one(),
                    controls: leading_ctrls,
                },
                span,
            },
            span,
        )?;

        if target_pol == ControlPolarity::Neg {
            self.push_instr(
                out,
                Instruction::Gate {
                    name: "x".to_string(),
                    params: vec![],
                    qubits: vec![target_q],
                    modifiers: GateModifiers::default(),
                    span,
                },
                span,
            )?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Operand, Slice & Broadcast Resolution
    // -------------------------------------------------------------------------

    fn resolve_broadcast_operands(
        &mut self,
        ops: &[GateOperand],
        span: SourceSpan,
    ) -> Result<Vec<Vec<QubitId>>, Diagnostic> {
        let mut resolved = Vec::with_capacity(ops.len());
        for op in ops {
            resolved.push(self.resolve_gate_operand(op)?);
        }

        // Fast path: every operand is a single qubit (the common case), so there is
        // nothing to broadcast — skip the per-index allocation entirely.
        if resolved.iter().all(|qs| qs.len() == 1) {
            return Ok(vec![resolved.iter().map(|qs| qs[0]).collect()]);
        }

        let mut broadcast_len = 1usize;
        for qs in &resolved {
            if qs.len() != 1 {
                if broadcast_len == 1 {
                    broadcast_len = qs.len();
                } else if qs.len() != broadcast_len {
                    return Err(self.err(
                        "E005",
                        format!(
                            "register broadcast length mismatch: cannot broadcast lengths {broadcast_len} and {}",
                            qs.len()
                        ),
                        span,
                        Some("All non-scalar qubit operands in a gate call must have the same length.".into()),
                    ));
                }
            }
        }

        let mut calls = Vec::with_capacity(broadcast_len);
        for i in 0..broadcast_len {
            let mut args = Vec::with_capacity(resolved.len());
            for qs in &resolved {
                args.push(if qs.len() == 1 { qs[0] } else { qs[i] });
            }
            calls.push(args);
        }
        Ok(calls)
    }

    fn resolve_gate_operand(&mut self, op: &GateOperand) -> Result<Vec<QubitId>, Diagnostic> {
        match op {
            GateOperand::Hardware { id, span } => {
                let q = self.ensure_hardware_qubit(*id, *span)?;
                Ok(vec![q])
            }
            GateOperand::Indexed {
                name,
                indices,
                span,
            } => {
                let base = self.qubit_env.get(&name.name).cloned().ok_or_else(|| {
                    self.err(
                        "E004",
                        format!("unbound qubit register or alias '{}'", name.name),
                        name.span,
                        None,
                    )
                })?;
                let mut current = base;
                for idx_item in indices {
                    current = self.select_elements(&current, idx_item, *span, "qubit")?;
                }
                Ok(current)
            }
        }
    }

    fn resolve_clbit_target(&self, target: &IndexedTarget) -> Result<Vec<ClbitId>, Diagnostic> {
        let base = self
            .clbit_env
            .get(&target.name.name)
            .cloned()
            .ok_or_else(|| {
                self.err(
                    "E004",
                    format!("unbound classical bit register '{}'", target.name.name),
                    target.name.span,
                    None,
                )
            })?;
        let mut current = base;
        for idx_item in &target.indices {
            current = self.select_elements(&current, idx_item, target.span, "classical bit")?;
        }
        Ok(current)
    }

    fn select_elements<T: Clone>(
        &self,
        elems: &[T],
        item: &IndexItem,
        span: SourceSpan,
        kind_label: &str,
    ) -> Result<Vec<T>, Diagnostic> {
        let len_i64 = elems.len() as i64;
        let container_label = if kind_label == "array" {
            "array"
        } else {
            "register"
        };
        match item {
            IndexItem::Single(expr) => {
                let idx = self.eval_const_i64(expr, &format!("{kind_label} index"))?;
                if idx < 0 || idx >= len_i64 {
                    return Err(self.err(
                        "E003",
                        format!(
                            "{kind_label} index {idx} out of bounds for {container_label} of length {}",
                            elems.len()
                        ),
                        expr.span(),
                        None,
                    ));
                }
                Ok(vec![elems[idx as usize].clone()])
            }
            IndexItem::Range(RangeExpr {
                start,
                step,
                stop,
                span: rspan,
            }) => {
                let step_val = match step {
                    Some(e) => self.eval_const_i64(e, "slice step")?,
                    None => 1,
                };
                if step_val == 0 {
                    return Err(self.err("E006", "slice step cannot be 0", *rspan, None));
                }
                let start_val = match start {
                    Some(e) => self.eval_const_i64(e, "slice start")?,
                    None => {
                        if step_val > 0 {
                            0
                        } else {
                            len_i64 - 1
                        }
                    }
                };
                let stop_val = match stop {
                    Some(e) => self.eval_const_i64(e, "slice stop")?,
                    None => {
                        if step_val > 0 {
                            len_i64 - 1
                        } else {
                            0
                        }
                    }
                };

                let mut out = Vec::new();
                let mut cur = start_val;
                if step_val > 0 {
                    while cur <= stop_val {
                        if cur < 0 || cur >= len_i64 {
                            return Err(self.err(
                                "E003",
                                format!(
                                    "{kind_label} slice index {cur} out of bounds for {container_label} of length {}",
                                    elems.len()
                                ),
                                *rspan,
                                None,
                            ));
                        }
                        out.push(elems[cur as usize].clone());
                        cur += step_val;
                    }
                } else {
                    while cur >= stop_val {
                        if cur < 0 || cur >= len_i64 {
                            return Err(self.err(
                                "E003",
                                format!(
                                    "{kind_label} slice index {cur} out of bounds for {container_label} of length {}",
                                    elems.len()
                                ),
                                *rspan,
                                None,
                            ));
                        }
                        out.push(elems[cur as usize].clone());
                        cur += step_val;
                    }
                }
                if out.is_empty() {
                    return Err(self.err(
                        "E003",
                        format!("{kind_label} slice selected 0 elements"),
                        span,
                        None,
                    ));
                }
                Ok(out)
            }
            IndexItem::Set(items) => {
                let mut out = Vec::with_capacity(items.len());
                for e in items {
                    let idx = self.eval_const_i64(e, &format!("{kind_label} set index"))?;
                    if idx < 0 || idx >= len_i64 {
                        return Err(self.err(
                            "E003",
                            format!(
                                "{kind_label} set index {idx} out of bounds for {container_label} of length {}",
                                elems.len()
                            ),
                            e.span(),
                            None,
                        ));
                    }
                    out.push(elems[idx as usize].clone());
                }
                Ok(out)
            }
        }
    }

    // -------------------------------------------------------------------------
    // Classical Conditions (`if (...)`)
    // -------------------------------------------------------------------------

    fn resolve_classical_condition(&self, cond: &Expr) -> Result<ClassicalCondition, Diagnostic> {
        // A condition that folds to a pure compile-time constant (no clbits) is
        // representable as an `IntCmp` over constants — e.g. `while(~success)` with
        // `success` an uninitialized `bool` defaulting to `false`. Fold before the
        // clbit-extraction paths, which would reject a non-clbit identifier.
        if !self.looks_like_clbit_expr(cond) {
            if let Ok(val) = self.eval_runtime_value(cond) {
                if !matches!(
                    val,
                    ConstVal::ClbitRead(_) | ConstVal::ClbitSliceRead { .. }
                ) {
                    return Ok(ClassicalCondition::IntCmp {
                        lhs: Box::new(val.clone()),
                        op: IntCmpOp::Eq,
                        rhs: Box::new(val),
                    });
                }
            }
        }
        match cond {
            // `if (!c[0])`
            Expr::Unary {
                op: UnaryOp::LogNot | UnaryOp::BitNot,
                operand,
                ..
            } => {
                let inner = self.resolve_classical_condition(operand)?;
                match inner {
                    ClassicalCondition::BitEq { clbit, expected } => Ok(ClassicalCondition::BitEq {
                        clbit,
                        expected: !expected,
                    }),
                    ClassicalCondition::RegEq {
                        clbits, expected, ..
                    } if clbits.len() == 1 && expected <= 1 => Ok(ClassicalCondition::BitEq {
                        clbit: clbits[0],
                        expected: expected == 0,
                    }),
                    // New condition kinds (And/Or/Not/IntCmp) wrap in `Not`;
                    // legacy multi-bit RegEq keeps the Phase 1 E006 deferral.
                    inner @ (ClassicalCondition::Not(_)
                    | ClassicalCondition::And(..)
                    | ClassicalCondition::Or(..)
                    | ClassicalCondition::IntCmp { .. }) => Ok(ClassicalCondition::Not(Box::new(inner))),
                    _ => Err(self.err(
                        "E006",
                        "negated multi-bit register condition requires explicit equality 'c == val'",
                        cond.span(),
                        None,
                    )),
                }
            }

            // `if (c[0] && c[1])` / `if (c[0] || c[1])`
            Expr::Binary {
                op: op @ (BinaryOp::LogAnd | BinaryOp::LogOr),
                lhs,
                rhs,
                ..
            } => {
                let a = self.resolve_classical_condition(lhs)?;
                let b = self.resolve_classical_condition(rhs)?;
                Ok(if *op == BinaryOp::LogAnd {
                    ClassicalCondition::And(Box::new(a), Box::new(b))
                } else {
                    ClassicalCondition::Or(Box::new(a), Box::new(b))
                })
            }

            // `if (c < 3)` / `if (c >= 2)` — runtime comparison over values.
            Expr::Binary {
                op: op @ (BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge),
                lhs,
                rhs,
                span,
            } => {
                if !self.looks_like_clbit_expr(lhs) && !self.looks_like_clbit_expr(rhs) {
                    return Err(self.err(
                        "E004",
                        "expected classical bit or register in 'if' condition",
                        *span,
                        None,
                    ));
                }
                let lhs_val = self.eval_runtime_value(lhs)?;
                let rhs_val = self.eval_runtime_value(rhs)?;
                let cmp = ClassicalCondition::IntCmp {
                    lhs: Box::new(lhs_val),
                    op: Self::map_cmp_op(*op),
                    rhs: Box::new(rhs_val),
                };
                Ok(self.canonicalize_intcmp(cmp.clone()).unwrap_or(cmp))
            }

            // `if (c[0] == 1)`, `if (c[0] != 0)`, `if (c == 3)`
            Expr::Binary {
                op: op @ (BinaryOp::Eq | BinaryOp::Ne),
                lhs,
                rhs,
                span,
            } => {
                let (clbit_side, val_side) = if self.looks_like_clbit_expr(lhs) {
                    (lhs.as_ref(), rhs.as_ref())
                } else if self.looks_like_clbit_expr(rhs) {
                    (rhs.as_ref(), lhs.as_ref())
                } else {
                    return Err(self.err(
                        "E004",
                        "expected classical bit or register in 'if' condition",
                        *span,
                        None,
                    ));
                };

                let (reg_name, clbits) = self.extract_clbits_from_expr(clbit_side)?;
                let rhs_const = self.eval_const_val(val_side)?;
                let rhs_int = match rhs_const {
                    ConstVal::Int(i) => i,
                    ConstVal::Bool(b) => i64::from(b),
                    ConstVal::BitString { .. } => {
                        return Err(self.err(
                            "E004",
                            "cannot compare classical bit register against a bitstring literal",
                            val_side.span(),
                            None,
                        ))
                    }
                    ConstVal::Float(_) => {
                        return Err(self.err(
                            "E004",
                            "cannot compare classical bit register against a floating-point number",
                            val_side.span(),
                            None,
                        ))
                    }
                    ConstVal::Uint(u) => match i64::try_from(u) {
                        Ok(i) => i,
                        Err(_) => {
                            return Err(self.err(
                                "E004",
                                "unsigned integer comparison value overflows i64",
                                val_side.span(),
                                None,
                            ))
                        }
                    },
                    ConstVal::Bit(b) => i64::from(b),
                    ConstVal::Angle(_)
                    | ConstVal::Complex(..)
                    | ConstVal::Duration(_)
                    | ConstVal::Stretch(_)
                    | ConstVal::Array(_) => {
                        return Err(self.err(
                            "E004",
                            format!(
                                "cannot compare classical bit register against a {} value",
                                const_variant_name(&rhs_const)
                            ),
                            val_side.span(),
                            None,
                        ))
                    }
                    ConstVal::ClbitRead(_) | ConstVal::ClbitSliceRead { .. } => {
                        return Err(self.err(
                            "E006",
                            "comparing two runtime classical values requires the Phase 3 runtime evaluator",
                            val_side.span(),
                            None,
                        ))
                    }
                };

                if rhs_int < 0 {
                    return Err(self.err(
                        "E004",
                        format!(
                            "classical register comparison value cannot be negative ({rhs_int})"
                        ),
                        val_side.span(),
                        None,
                    ));
                }

                if clbits.len() == 1 {
                    if rhs_int > 1 {
                        return Err(self.err(
                            "E004",
                            format!("single bit cannot equal {rhs_int} (expected 0 or 1)"),
                            val_side.span(),
                            None,
                        ));
                    }
                    let mut expected = rhs_int == 1;
                    if *op == BinaryOp::Ne {
                        expected = !expected;
                    }
                    Ok(ClassicalCondition::BitEq {
                        clbit: clbits[0],
                        expected,
                    })
                } else {
                    if *op == BinaryOp::Ne {
                        return Err(self.err(
                            "E006",
                            "multi-bit register '!=' condition is not supported in v0.1; use '==' with else",
                            *span,
                            None,
                        ));
                    }
                    Ok(ClassicalCondition::RegEq {
                        reg_name,
                        clbits,
                        expected: rhs_int as u64,
                    })
                }
            }

            // Bare `if (c[0])` or `if (single_bit_c)`
            _ => {
                // A cast in the bare-condition position over a non-classical
                // register (e.g. `if (bool(a_in[i]))` with `a_in` a uint) stays
                // deferred rather than erroring — mirrors the pre-Phase-2 E006
                // deferral for constructs the runtime evaluator cannot yet fold.
                if matches!(cond, Expr::Cast { .. }) && !self.looks_like_clbit_expr(cond) {
                    return Err(self.err(
                        "E006",
                        "cast over a non-classical register in an 'if' condition requires the Phase 3 runtime evaluator",
                        cond.span(),
                        None,
                    ));
                }
                let (reg_name, clbits) = self.extract_clbits_from_expr(cond)?;
                if clbits.len() == 1 {
                    Ok(ClassicalCondition::BitEq {
                        clbit: clbits[0],
                        expected: true,
                    })
                } else {
                    Err(self.err(
                        "E004",
                        format!(
                            "multi-bit register '{reg_name}' (length {}) in 'if' requires an explicit comparison such as 'if ({reg_name} == 1)'",
                            clbits.len()
                        ),
                        cond.span(),
                        None,
                    ))
                }
            }
        }
    }

    fn looks_like_clbit_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Ident(id) => self.clbit_env.contains_key(&id.name),
            Expr::Index { target, .. } => self.looks_like_clbit_expr(target),
            Expr::Cast { operand, .. } => self.looks_like_clbit_expr(operand),
            _ => false,
        }
    }

    /// Maps a relational binary operator onto its [`IntCmpOp`].
    fn map_cmp_op(op: BinaryOp) -> IntCmpOp {
        match op {
            BinaryOp::Lt => IntCmpOp::Lt,
            BinaryOp::Le => IntCmpOp::Le,
            BinaryOp::Gt => IntCmpOp::Gt,
            BinaryOp::Ge => IntCmpOp::Ge,
            _ => unreachable!("map_cmp_op is only called for Lt/Le/Gt/Ge"),
        }
    }

    /// Canonicalizes `ClbitRead/ClbitSliceRead` comparisons against constants into
    /// the existing `BitEq`/`RegEq` condition shapes so downstream emitters keep
    /// their well-tested paths. Returns `None` for shapes that stay `IntCmp`.
    fn canonicalize_intcmp(&self, cmp: ClassicalCondition) -> Option<ClassicalCondition> {
        let ClassicalCondition::IntCmp { lhs, op, rhs } = &cmp else {
            return None;
        };
        // Only Eq/Ne comparisons canonicalize into BitEq/RegEq; relational
        // operators (Lt/Le/Gt/Ge) stay IntCmp by contract.
        if !matches!(op, IntCmpOp::Eq | IntCmpOp::Ne) {
            return None;
        }
        let flip = |b: bool| match op {
            IntCmpOp::Eq => b,
            IntCmpOp::Ne => !b,
            _ => b,
        };
        match (lhs.as_ref(), rhs.as_ref()) {
            (ConstVal::ClbitRead(c), ConstVal::Int(n)) if (0..=1).contains(n) => {
                Some(ClassicalCondition::BitEq {
                    clbit: *c,
                    expected: flip(*n == 1),
                })
            }
            (ConstVal::ClbitRead(c), ConstVal::Uint(n)) if *n <= 1 => {
                Some(ClassicalCondition::BitEq {
                    clbit: *c,
                    expected: flip(*n == 1),
                })
            }
            (ConstVal::ClbitRead(c), ConstVal::Bool(b)) => Some(ClassicalCondition::BitEq {
                clbit: *c,
                expected: flip(*b),
            }),
            (ConstVal::ClbitSliceRead { clbits }, ConstVal::Int(n)) if *n >= 0 => {
                let reg_name = self.reg_name_for_clbit(clbits[0])?;
                Some(ClassicalCondition::RegEq {
                    reg_name,
                    clbits: clbits.clone(),
                    expected: *n as u64,
                })
            }
            _ => None,
        }
    }

    /// Finds the classical register containing `clbit` (mirrors `clbit_key` in the
    /// Cirq emitter's register lookup).
    fn reg_name_for_clbit(&self, clbit: ClbitId) -> Option<String> {
        self.cregs
            .iter()
            .find(|reg| clbit >= reg.start && clbit < reg.start + reg.len)
            .map(|reg| reg.name.clone())
    }

    fn extract_clbits_from_expr(&self, expr: &Expr) -> Result<(String, Vec<ClbitId>), Diagnostic> {
        match expr {
            Expr::Ident(id) => {
                let clbits = self.clbit_env.get(&id.name).cloned().ok_or_else(|| {
                    self.err(
                        "E004",
                        format!("unbound classical bit register '{}' in condition", id.name),
                        id.span,
                        None,
                    )
                })?;
                Ok((id.name.clone(), clbits))
            }
            Expr::Index {
                target,
                index,
                span,
            } => {
                let (name, base) = self.extract_clbits_from_expr(target)?;
                let sub = self.select_elements(&base, index, *span, "classical bit")?;
                Ok((name, sub))
            }
            Expr::Cast { operand, .. } => self.extract_clbits_from_expr(operand),
            _ => Err(self.err(
                "E006",
                "unsupported classical condition expression",
                expr.span(),
                Some("Use 'if (c[0])', 'if (c[0] == 0)', or 'if (c == 3)'.".into()),
            )),
        }
    }

    // -------------------------------------------------------------------------
    // Expression Evaluators (`ConstVal` vs `ParamExpr` vs `Duration`)
    // -------------------------------------------------------------------------

    fn eval_const_i64(&self, expr: &Expr, purpose: &str) -> Result<i64, Diagnostic> {
        let evaluated = self.eval_const_val(expr)?;
        match evaluated {
            ConstVal::Int(i) => Ok(i),
            ConstVal::Float(f) => Err(self.err(
                "E003",
                format!("{purpose} must be an integer constant, found float {f}"),
                expr.span(),
                None,
            )),
            ConstVal::Bool(b) => Err(self.err(
                "E003",
                format!("{purpose} must be an integer constant, found boolean {b}"),
                expr.span(),
                None,
            )),
            ConstVal::BitString { .. } => Err(self.err(
                "E003",
                format!("{purpose} must be an integer constant, found bitstring"),
                expr.span(),
                None,
            )),
            ConstVal::Uint(u) => i64::try_from(u).map_err(|_| {
                self.err(
                    "E003",
                    format!("{purpose} unsigned integer {u} overflows i64"),
                    expr.span(),
                    None,
                )
            }),
            ConstVal::Angle(_)
            | ConstVal::Bit(_)
            | ConstVal::Complex(..)
            | ConstVal::Duration(_)
            | ConstVal::Stretch(_)
            | ConstVal::Array(_) => Err(self.err(
                "E003",
                format!(
                    "{purpose} must be an integer constant, found {}",
                    const_variant_name(&evaluated)
                ),
                expr.span(),
                None,
            )),
            ConstVal::ClbitRead(_) | ConstVal::ClbitSliceRead { .. } => Err(self.err(
                "E006",
                "a runtime classical value cannot be used where a compile-time constant is required",
                expr.span(),
                None,
            )),
        }
    }

    /// Strict compile-time evaluator (no runtime classical values).
    fn eval_const_val(&self, expr: &Expr) -> Result<ConstVal, Diagnostic> {
        self.eval_val(expr, false)
    }

    /// Runtime evaluator: may yield `ClbitRead`/`ClbitSliceRead` for measured
    /// bits whose constant fold is unavailable.
    fn eval_runtime_value(&self, expr: &Expr) -> Result<ConstVal, Diagnostic> {
        self.eval_val(expr, true)
    }

    fn cast_target_for(scalar: ScalarType) -> Option<ScalarCastTarget> {
        match scalar {
            ScalarType::Int => Some(ScalarCastTarget::Int),
            ScalarType::Uint => Some(ScalarCastTarget::Uint),
            ScalarType::Float => Some(ScalarCastTarget::Float),
            ScalarType::Angle => Some(ScalarCastTarget::Angle),
            ScalarType::Bool => Some(ScalarCastTarget::Bool),
            ScalarType::Bit => Some(ScalarCastTarget::Bit),
            ScalarType::Complex => Some(ScalarCastTarget::Complex),
            ScalarType::Duration | ScalarType::Stretch | ScalarType::Qubit => None,
        }
    }

    fn scalar_to_const(sv: ScalarVal) -> ConstVal {
        match sv {
            ScalarVal::Int(v) => ConstVal::Int(v),
            ScalarVal::Uint(v) => ConstVal::Uint(v),
            ScalarVal::Float(v) => ConstVal::Float(v),
            ScalarVal::Angle(v) => ConstVal::Angle(v),
            ScalarVal::Bool(v) => ConstVal::Bool(v),
            ScalarVal::Bit(v) => ConstVal::Bit(v),
            ScalarVal::BitString { value, width } => ConstVal::BitString { value, width },
            ScalarVal::Complex(re, im) => ConstVal::Complex(re, im),
        }
    }

    fn scalar_err_to_diag(&self, e: ScalarError, span: SourceSpan) -> Diagnostic {
        let msg = match e {
            ScalarError::WidthExceeds64 => "width exceeds 64-bit limit",
            ScalarError::WidthMismatch => "bitstring width mismatch",
            ScalarError::IndexOutOfBounds => "index out of bounds",
            ScalarError::DivideByZero
            | ScalarError::IntegerOverflow
            | ScalarError::ShiftOutOfRange => "integer operation out of range in scalar cast",
            ScalarError::InvalidCast | ScalarError::TypeMismatch | ScalarError::NonFiniteFloat => {
                "invalid scalar cast"
            }
        };
        self.err("E004", msg, span, None)
    }

    fn eval_val(&self, expr: &Expr, allow_runtime: bool) -> Result<ConstVal, Diagnostic> {
        match expr {
            Expr::IntLit { value, .. } => Ok(ConstVal::Int(*value)),
            Expr::FloatLit { value, .. } => Ok(ConstVal::Float(*value)),
            Expr::BoolLit { value, .. } => Ok(ConstVal::Bool(*value)),
            Expr::DurationLit { value, unit, span } => match TimeUnit::from(*unit).ns_multiplier() {
                Some(mult) => Ok(ConstVal::Duration(ParamExpr::Const(*value * mult))),
                None => Err(self.err(
                    "E006",
                    "hardware-dependent 'dt' duration cannot be evaluated as a compile-time SI duration",
                    *span,
                    None,
                )),
            },
            Expr::DurationOf { body, span } => self.eval_duration_of(body, *span),
            Expr::Ident(id) => {
                if let Some(val) = self.const_env.get(&id.name) {
                    return Ok(val.clone());
                }
                // Fold a constant-initialized register: single bit → Bool;
                // multi-bit → little-endian BitString. Otherwise, under
                // `allow_runtime`, yield a runtime read (ClbitRead/ClbitSliceRead).
                if let Some(wires) = self.clbit_env.get(&id.name) {
                    let all_const = wires.iter().all(|w| self.clbit_const_env.contains_key(w));
                    if all_const && !wires.is_empty() {
                        if wires.len() == 1 {
                            if let Some(&b) = self.clbit_const_env.get(&wires[0]) {
                                return Ok(ConstVal::Bool(b));
                            }
                        } else {
                            let mut value = 0u64;
                            for (i, w) in wires.iter().enumerate() {
                                if let Some(&b) = self.clbit_const_env.get(w) {
                                    if b {
                                        value |= 1u64 << i;
                                    }
                                }
                            }
                            return Ok(ConstVal::BitString {
                                value,
                                width: wires.len() as u32,
                            });
                        }
                    }
                    if allow_runtime {
                        if wires.len() == 1 {
                            return Ok(ConstVal::ClbitRead(wires[0]));
                        }
                        return Ok(ConstVal::ClbitSliceRead { clbits: wires.clone() });
                    }
                }
                match id.name.as_str() {
                    "pi" | "π" => Ok(ConstVal::Float(std::f64::consts::PI)),
                    "tau" | "τ" => Ok(ConstVal::Float(std::f64::consts::TAU)),
                    "euler" | "ℇ" => Ok(ConstVal::Float(std::f64::consts::E)),
                    other if self.input_names.contains(other) => Err(self.err(
                        "E006",
                        format!(
                            "symbolic 'input' parameter '{other}' cannot be used where a compile-time constant is required"
                        ),
                        id.span,
                        None,
                    )),
                    other => Err(self.err(
                        "E004",
                        format!("unbound constant identifier '{other}'"),
                        id.span,
                        None,
                    )),
                }
            }
            Expr::Unary { op, operand, span } => {
                let v = self.eval_val(operand, allow_runtime)?;
                match (op, v) {
                    (UnaryOp::Pos, x) => Ok(x),
                    (UnaryOp::Neg, ConstVal::Int(i)) => Ok(ConstVal::Int(-i)),
                    (UnaryOp::Neg, ConstVal::Float(f)) => Ok(ConstVal::Float(-f)),
                    (UnaryOp::Neg, ConstVal::Duration(p)) => Ok(ConstVal::Duration(p.negate())),
                    (UnaryOp::Neg, ConstVal::Stretch(p)) => Ok(ConstVal::Stretch(p.negate())),
                    (UnaryOp::LogNot, ConstVal::Bool(b)) => Ok(ConstVal::Bool(!b)),
                    (UnaryOp::BitNot, ConstVal::Int(i)) => Ok(ConstVal::Int(!i)),
                    _ => Err(self.err(
                        "E004",
                        format!("invalid unary operator {op:?} for operand"),
                        *span,
                        None,
                    )),
                }
            }
            Expr::Binary { op, lhs, rhs, span } => {
                let l = self.eval_val(lhs, allow_runtime)?;
                let r = self.eval_val(rhs, allow_runtime)?;
                match (l, r) {
                    (ConstVal::Int(a), ConstVal::Int(b)) => match op {
                        BinaryOp::Add => a.checked_add(b).map(ConstVal::Int).ok_or_else(|| {
                            self.err("E006", format!("integer overflow in constant expression: {a} + {b}"), *span, None)
                        }),
                        BinaryOp::Sub => a.checked_sub(b).map(ConstVal::Int).ok_or_else(|| {
                            self.err("E006", format!("integer overflow in constant expression: {a} - {b}"), *span, None)
                        }),
                        BinaryOp::Mul => a.checked_mul(b).map(ConstVal::Int).ok_or_else(|| {
                            self.err("E006", format!("integer overflow in constant expression: {a} * {b}"), *span, None)
                        }),
                        BinaryOp::Div => {
                            if b == 0 {
                                Err(self.err("E006", "division by zero", *span, None))
                            } else {
                                Ok(ConstVal::Int(a / b))
                            }
                        }
                        BinaryOp::Rem => {
                            if b == 0 {
                                Err(self.err("E006", "modulo by zero", *span, None))
                            } else {
                                Ok(ConstVal::Int(a % b))
                            }
                        }
                        BinaryOp::Pow => {
                            if b < 0 {
                                Ok(ConstVal::Float((a as f64).powi(b as i32)))
                            } else {
                                let exp = u32::try_from(b).map_err(|_| {
                                    self.err("E006", format!("integer power exponent {b} too large for constant folding"), *span, None)
                                })?;
                                a.checked_pow(exp).map(ConstVal::Int).ok_or_else(|| {
                                    self.err("E006", format!("integer overflow in constant expression: {a} ** {b}"), *span, None)
                                })
                            }
                        }
                        BinaryOp::BitAnd => Ok(ConstVal::Int(a & b)),
                        BinaryOp::BitOr => Ok(ConstVal::Int(a | b)),
                        BinaryOp::BitXor => Ok(ConstVal::Int(a ^ b)),
                        BinaryOp::Shl => {
                            let shift = u32::try_from(b).map_err(|_| {
                                self.err("E006", format!("shift amount {b} out of range for constant folding"), *span, None)
                            })?;
                            a.checked_shl(shift).map(ConstVal::Int).ok_or_else(|| {
                                self.err("E006", format!("integer overflow in constant expression: {a} << {b}"), *span, None)
                            })
                        }
                        BinaryOp::Shr => {
                            let shift = u32::try_from(b).map_err(|_| {
                                self.err("E006", format!("shift amount {b} out of range for constant folding"), *span, None)
                            })?;
                            Ok(ConstVal::Int(a.checked_shr(shift).unwrap_or(0)))
                        }
                        BinaryOp::Eq => Ok(ConstVal::Bool(a == b)),
                        BinaryOp::Ne => Ok(ConstVal::Bool(a != b)),
                        BinaryOp::Lt => Ok(ConstVal::Bool(a < b)),
                        BinaryOp::Le => Ok(ConstVal::Bool(a <= b)),
                        BinaryOp::Gt => Ok(ConstVal::Bool(a > b)),
                        BinaryOp::Ge => Ok(ConstVal::Bool(a >= b)),
                        _ => Err(self.err("E004", "invalid integer binary operator", *span, None)),
                    },
                    (a, b) if a.as_f64().is_some() && b.as_f64().is_some() => {
                        let x = a.as_f64().unwrap();
                        let y = b.as_f64().unwrap();
                        match op {
                            BinaryOp::Add => Ok(ConstVal::Float(x + y)),
                            BinaryOp::Sub => Ok(ConstVal::Float(x - y)),
                            BinaryOp::Mul => Ok(ConstVal::Float(x * y)),
                            BinaryOp::Div => {
                                if y == 0.0 {
                                    Err(self.err("E006", "division by zero", *span, None))
                                } else {
                                    Ok(ConstVal::Float(x / y))
                                }
                            }
                            BinaryOp::Pow => Ok(ConstVal::Float(x.powf(y))),
                            BinaryOp::Eq => Ok(ConstVal::Bool((x - y).abs() < f64::EPSILON)),
                            BinaryOp::Ne => Ok(ConstVal::Bool((x - y).abs() >= f64::EPSILON)),
                            BinaryOp::Lt => Ok(ConstVal::Bool(x < y)),
                            BinaryOp::Le => Ok(ConstVal::Bool(x <= y)),
                            BinaryOp::Gt => Ok(ConstVal::Bool(x > y)),
                            BinaryOp::Ge => Ok(ConstVal::Bool(x >= y)),
                            _ => Err(self.err("E004", "invalid float binary operator", *span, None)),
                        }
                    }
                    (ConstVal::Bool(a), ConstVal::Bool(b)) => match op {
                        BinaryOp::LogAnd => Ok(ConstVal::Bool(a && b)),
                        BinaryOp::LogOr => Ok(ConstVal::Bool(a || b)),
                        BinaryOp::Eq => Ok(ConstVal::Bool(a == b)),
                        BinaryOp::Ne => Ok(ConstVal::Bool(a != b)),
                        _ => Err(self.err("E004", "invalid boolean binary operator", *span, None)),
                    },
                    (ConstVal::Stretch(a), ConstVal::Stretch(b)) => match op {
                        BinaryOp::Add => Ok(ConstVal::Stretch(
                            ParamExpr::Add(Box::new(a), Box::new(b)).simplify(),
                        )),
                        BinaryOp::Sub => Ok(ConstVal::Stretch(
                            ParamExpr::Sub(Box::new(a), Box::new(b)).simplify(),
                        )),
                        _ => Err(self.err(
                            "E006",
                            format!("unsupported non-linear stretch operation {op:?} (only addition, subtraction, and scalar scaling are supported)"),
                            *span,
                            None,
                        )),
                    },
                    (ConstVal::Stretch(s), rhs) if rhs.as_f64().is_some() => {
                        let k = rhs.as_f64().unwrap();
                        match op {
                            BinaryOp::Mul => Ok(ConstVal::Stretch(
                                ParamExpr::Mul(Box::new(s), Box::new(ParamExpr::Const(k))).simplify(),
                            )),
                            BinaryOp::Div => {
                                if k == 0.0 {
                                    Err(self.err("E006", "division by zero in stretch expression", *span, None))
                                } else {
                                    Ok(ConstVal::Stretch(
                                        ParamExpr::Div(Box::new(s), Box::new(ParamExpr::Const(k))).simplify(),
                                    ))
                                }
                            }
                            _ => Err(self.err(
                                "E006",
                                format!("unsupported stretch operation {op:?} with scalar operand"),
                                *span,
                                None,
                            )),
                        }
                    }
                    (lhs, ConstVal::Stretch(s)) if lhs.as_f64().is_some() => {
                        let k = lhs.as_f64().unwrap();
                        match op {
                            BinaryOp::Mul => Ok(ConstVal::Stretch(
                                ParamExpr::Mul(Box::new(ParamExpr::Const(k)), Box::new(s)).simplify(),
                            )),
                            _ => Err(self.err(
                                "E006",
                                format!("unsupported non-linear stretch operation {op:?} with scalar operand"),
                                *span,
                                None,
                            )),
                        }
                    }
                    (ConstVal::Duration(a), ConstVal::Duration(b)) => match op {
                        BinaryOp::Add => Ok(ConstVal::Duration(
                            ParamExpr::Add(Box::new(a), Box::new(b)).simplify(),
                        )),
                        BinaryOp::Sub => Ok(ConstVal::Duration(
                            ParamExpr::Sub(Box::new(a), Box::new(b)).simplify(),
                        )),
                        BinaryOp::Div => match (a.as_const(), b.as_const()) {
                            (Some(x), Some(y)) => {
                                if y == 0.0 {
                                    Err(self.err("E006", "division by zero in duration expression", *span, None))
                                } else {
                                    Ok(ConstVal::Float(x / y))
                                }
                            }
                            _ => Err(self.err("E006", "cannot divide symbolic durations", *span, None)),
                        },
                        _ => Err(self.err(
                            "E006",
                            format!("unsupported duration operation {op:?}"),
                            *span,
                            None,
                        )),
                    },
                    (ConstVal::Duration(d), rhs) if rhs.as_f64().is_some() => {
                        let k = rhs.as_f64().unwrap();
                        match op {
                            BinaryOp::Mul => Ok(ConstVal::Duration(
                                ParamExpr::Mul(Box::new(d), Box::new(ParamExpr::Const(k))).simplify(),
                            )),
                            BinaryOp::Div => {
                                if k == 0.0 {
                                    Err(self.err("E006", "division by zero in duration expression", *span, None))
                                } else {
                                    Ok(ConstVal::Duration(
                                        ParamExpr::Div(Box::new(d), Box::new(ParamExpr::Const(k))).simplify(),
                                    ))
                                }
                            }
                            _ => Err(self.err(
                                "E006",
                                format!("unsupported duration operation {op:?} with scalar operand"),
                                *span,
                                None,
                            )),
                        }
                    }
                    (lhs, ConstVal::Duration(d)) if lhs.as_f64().is_some() => {
                        let k = lhs.as_f64().unwrap();
                        match op {
                            BinaryOp::Mul => Ok(ConstVal::Duration(
                                ParamExpr::Mul(Box::new(ParamExpr::Const(k)), Box::new(d)).simplify(),
                            )),
                            _ => Err(self.err(
                                "E006",
                                format!("unsupported duration operation {op:?} with scalar operand"),
                                *span,
                                None,
                            )),
                        }
                    }
                    (ConstVal::Duration(a), ConstVal::Stretch(b))
                    | (ConstVal::Stretch(a), ConstVal::Duration(b)) => match op {
                        BinaryOp::Add => Ok(ConstVal::Duration(
                            ParamExpr::Add(Box::new(a), Box::new(b)).simplify(),
                        )),
                        BinaryOp::Sub => Ok(ConstVal::Duration(
                            ParamExpr::Sub(Box::new(a), Box::new(b)).simplify(),
                        )),
                        _ => Err(self.err(
                            "E006",
                            format!("unsupported non-linear duration/stretch operation {op:?}"),
                            *span,
                            None,
                        )),
                    },
                    (ConstVal::Stretch(_), _)
                    | (_, ConstVal::Stretch(_))
                    | (ConstVal::Duration(_), _)
                    | (_, ConstVal::Duration(_)) => Err(self.err(
                        "E006",
                        format!("unsupported timing binary operation {op:?}"),
                        *span,
                        None,
                    )),
                    _ => Err(self.err(
                        "E004",
                        "mismatched operand types in binary expression",
                        *span,
                        None,
                    )),
                }
            }
            Expr::Call { callee, args, span } => {
                // A `def` subroutine call inside a larger expression (not a top-level
                // decl/assign RHS, which is intercepted earlier) is deferred.
                if self.user_defs.contains_key(&callee.name) {
                    return Err(self.err(
                        "E006",
                        "def return values in expressions require call-as-expression, deferred",
                        *span,
                        None,
                    ));
                }
                if callee.name == "sizeof" {
                    return self.eval_sizeof(args, *span);
                }
                let val = self.eval_math_intrinsic(&callee.name, args, *span)?;
                Ok(ConstVal::Float(val))
            }
            Expr::ArrayLiteral { elems, .. } => {
                let mut items = Vec::with_capacity(elems.len());
                for e in elems {
                    items.push(self.eval_val(e, allow_runtime)?);
                }
                Ok(ConstVal::Array(items))
            }
            Expr::QuantumCall { span, .. } => Err(self.err(
                "E006",
                "quantum call in expression position is deferred",
                *span,
                None,
            )),
            Expr::StringLit { value, span } => {
                // Bitstring literal: strip `_` separators, validate 0/1 only.
                let cleaned: String = value.chars().filter(|&c| c != '_').collect();
                if cleaned.is_empty() || !cleaned.chars().all(|c| c == '0' || c == '1') {
                    return Err(self.err(
                        "E004",
                        "bitstring literal must contain only 0 and 1",
                        *span,
                        None,
                    ));
                }
                let width = cleaned.len() as u32;
                if width > 64 {
                    return Err(self.err(
                        "E007",
                        format!("bitstring width {width} exceeds 64-bit constant limit"),
                        *span,
                        None,
                    ));
                }
                let value = u64::from_str_radix(&cleaned, 2)
                    .map_err(|_| self.err("E004", "invalid bitstring literal", *span, None))?;
                Ok(ConstVal::BitString { value, width })
            }
            Expr::Index {
                target,
                index,
                span,
            } => {
                // Fold a single-bit index into a constant when the bit's value is known.
                if let (Expr::Ident(id), IndexItem::Single(idx_expr)) =
                    (target.as_ref(), index.as_ref())
                {
                    if let Some(wires) = self.clbit_env.get(&id.name) {
                        let idx = self.eval_const_i64(idx_expr, "classical bit index")?;
                        if idx < 0 || idx >= wires.len() as i64 {
                            return Err(self.err(
                                "E003",
                                format!(
                                    "classical bit index {idx} out of bounds for register of length {}",
                                    wires.len()
                                ),
                                idx_expr.span(),
                                None,
                            ));
                        }
                        return match self.clbit_const_env.get(&wires[idx as usize]) {
                            Some(&b) => Ok(ConstVal::Bool(b)),
                            None => {
                                if allow_runtime {
                                    return Ok(ConstVal::ClbitRead(wires[idx as usize]));
                                }
                                Err(self.err(
                                    "E006",
                                    "classical bit is not a compile-time constant",
                                    *span,
                                    None,
                                ))
                            }
                        };
                    }
                }
                // Compile-time array indexing (handles chained `a[i][j]` and desugared `a[i, j]`).
                let base = self.eval_val(target, allow_runtime)?;
                match base {
                    ConstVal::Array(elems) => {
                        let selected = self.select_elements(&elems, index, *span, "array")?;
                        match index.as_ref() {
                            IndexItem::Single(_) => Ok(selected.into_iter().next().unwrap()),
                            IndexItem::Range(_) | IndexItem::Set(_) => Ok(ConstVal::Array(selected)),
                        }
                    }
                    other => Err(self.err(
                        "E004",
                        format!("cannot index a {} value", const_variant_name(&other)),
                        *span,
                        None,
                    )),
                }
            }
            Expr::Cast {
                ty,
                operand,
                span,
                ..
            } => {
                let val = self.eval_val(operand, allow_runtime)?;
                if allow_runtime
                    && matches!(val, ConstVal::ClbitRead(_) | ConstVal::ClbitSliceRead { .. })
                {
                    // Pass runtime reads through untouched so `int[4](c) == 1`
                    // reaches `resolve_classical_condition` for canonicalization.
                    return Ok(val);
                }
                match (ty.scalar, &val) {
                    (ScalarType::Duration, ConstVal::Duration(p) | ConstVal::Stretch(p)) => {
                        return Ok(ConstVal::Duration(p.clone()));
                    }
                    (ScalarType::Stretch, ConstVal::Stretch(p)) => {
                        return Ok(ConstVal::Stretch(p.clone()));
                    }
                    _ => {}
                }
                let scalar = val.as_scalar().ok_or_else(|| {
                    self.err(
                        "E006",
                        "cannot cast a runtime/classical value to a scalar",
                        operand.span(),
                        None,
                    )
                })?;
                let target = Self::cast_target_for(ty.scalar).ok_or_else(|| {
                    self.err(
                        "E006",
                        format!("unsupported cast target {:?}", ty.scalar),
                        *span,
                        None,
                    )
                })?;
                let result =
                    eval_cast(scalar, target).map_err(|e| self.scalar_err_to_diag(e, *span))?;
                Ok(Self::scalar_to_const(result))
            }
        }
    }

    fn eval_param_expr(&self, expr: &Expr) -> Result<ParamExpr, Diagnostic> {
        let raw = match expr {
            Expr::IntLit { value, .. } => ParamExpr::Const(*value as f64),
            Expr::FloatLit { value, .. } => ParamExpr::Const(*value),
            Expr::Ident(id) => {
                if let Some(bound) = self.param_env.get(&id.name) {
                    bound.clone()
                } else if let Some(cv) = self.const_env.get(&id.name).and_then(|c| c.as_f64()) {
                    ParamExpr::Const(cv)
                } else if self.input_names.contains(&id.name) {
                    ParamExpr::Symbol(id.name.clone())
                } else {
                    match id.name.as_str() {
                        "pi" | "π" => ParamExpr::Const(std::f64::consts::PI),
                        "tau" | "τ" => ParamExpr::Const(std::f64::consts::TAU),
                        "euler" | "ℇ" => ParamExpr::Const(std::f64::consts::E),
                        other => {
                            return Err(self.err(
                                "E004",
                                format!("unbound gate parameter '{other}'"),
                                id.span,
                                None,
                            ))
                        }
                    }
                }
            }
            Expr::Unary { op, operand, span } => {
                let inner = self.eval_param_expr(operand)?;
                match op {
                    UnaryOp::Pos => inner,
                    UnaryOp::Neg => ParamExpr::Neg(Box::new(inner)),
                    _ => {
                        return Err(self.err(
                            "E004",
                            format!("unsupported unary operator {op:?} in angle expression"),
                            *span,
                            None,
                        ))
                    }
                }
            }
            Expr::Binary { op, lhs, rhs, span } => {
                // Note: if both operands are integer constants with integer division (e.g. `1 / 2` in angle context),
                // OpenQASM 3 angle expressions use real floating-point division (`pi / 2`, `1 / 2` inside float/angle params).
                let l = Box::new(self.eval_param_expr(lhs)?);
                let r = Box::new(self.eval_param_expr(rhs)?);
                match op {
                    BinaryOp::Add => ParamExpr::Add(l, r),
                    BinaryOp::Sub => ParamExpr::Sub(l, r),
                    BinaryOp::Mul => ParamExpr::Mul(l, r),
                    BinaryOp::Div => {
                        if r.is_zero() {
                            return Err(self.err(
                                "E006",
                                "division by zero in parameter expression",
                                *span,
                                None,
                            ));
                        }
                        ParamExpr::Div(l, r)
                    }
                    BinaryOp::Pow => ParamExpr::Pow(l, r),
                    _ => {
                        return Err(self.err(
                            "E006",
                            format!("unsupported operator {op:?} in angle parameter expression"),
                            *span,
                            None,
                        ))
                    }
                }
            }
            Expr::Call { callee, args, span } => {
                // A `def` subroutine call inside a parameter expression is deferred.
                if self.user_defs.contains_key(&callee.name) {
                    return Err(self.err(
                        "E006",
                        "def return values in expressions require call-as-expression, deferred",
                        *span,
                        None,
                    ));
                }
                if callee.name == "sizeof" {
                    let val = self.eval_sizeof(args, *span)?;
                    return Ok(ParamExpr::Const(val.as_f64().unwrap()));
                }
                let val = self.eval_math_intrinsic(&callee.name, args, *span)?;
                ParamExpr::Const(val)
            }
            Expr::Index { span, .. } => {
                let val = self.eval_const_val(expr)?;
                match val.as_f64() {
                    Some(f) => ParamExpr::Const(f),
                    None => {
                        return Err(self.err(
                            "E004",
                            format!(
                                "indexed {} value cannot be used as a gate parameter",
                                const_variant_name(&val)
                            ),
                            *span,
                            None,
                        ))
                    }
                }
            }
            Expr::QuantumCall { span, .. } => {
                return Err(self.err(
                    "E006",
                    "quantum call in expression position is deferred",
                    *span,
                    None,
                ))
            }
            Expr::Cast {
                ty, operand, span, ..
            } => {
                let val = self.eval_const_val(operand)?;
                let scalar = val.as_scalar().ok_or_else(|| {
                    self.err(
                        "E006",
                        "cannot cast a runtime/classical value to a scalar",
                        operand.span(),
                        None,
                    )
                })?;
                let target = Self::cast_target_for(ty.scalar).ok_or_else(|| {
                    self.err(
                        "E006",
                        format!("unsupported cast target {:?}", ty.scalar),
                        *span,
                        None,
                    )
                })?;
                let result =
                    eval_cast(scalar, target).map_err(|e| self.scalar_err_to_diag(e, *span))?;
                let folded = Self::scalar_to_const(result);
                return match folded.as_f64() {
                    Some(f) => Ok(ParamExpr::Const(f)),
                    None => Err(self.err(
                        "E004",
                        format!(
                            "cast result {} cannot be used as a gate parameter",
                            const_variant_name(&folded)
                        ),
                        *span,
                        None,
                    )),
                };
            }
            other => {
                return Err(self.err(
                    "E006",
                    "unsupported parameter expression",
                    other.span(),
                    None,
                ))
            }
        };
        Ok(raw.simplify())
    }

    fn eval_sizeof(&self, args: &[Expr], span: SourceSpan) -> Result<ConstVal, Diagnostic> {
        if args.is_empty() || args.len() > 2 {
            return Err(self.err(
                "E004",
                format!("sizeof expects 1 or 2 arguments, got {}", args.len()),
                span,
                None,
            ));
        }
        let arr = self.eval_const_val(&args[0])?;
        let dim = if args.len() == 2 {
            self.eval_const_i64(&args[1], "sizeof dimension")?
        } else {
            0
        };
        if dim < 0 {
            return Err(self.err(
                "E003",
                format!("sizeof dimension must be non-negative, got {dim}"),
                args[1].span(),
                None,
            ));
        }
        let target_dim = dim as usize;
        let mut cur = &arr;
        for step in 0..=target_dim {
            match cur {
                ConstVal::Array(items) => {
                    if step == target_dim {
                        return Ok(ConstVal::Int(items.len() as i64));
                    }
                    if let Some(first) = items.first() {
                        cur = first;
                    } else {
                        return Err(self.err(
                            "E003",
                            format!("sizeof dimension {dim} cannot be determined for empty array"),
                            span,
                            None,
                        ));
                    }
                }
                other => {
                    if step == 0 {
                        return Err(self.err(
                            "E004",
                            format!(
                                "sizeof expects an array argument, found {}",
                                const_variant_name(other)
                            ),
                            args[0].span(),
                            None,
                        ));
                    }
                    return Err(self.err(
                        "E003",
                        format!("sizeof dimension {dim} exceeds array dimensionality"),
                        span,
                        None,
                    ));
                }
            }
        }
        unreachable!()
    }

    fn eval_math_intrinsic(
        &self,
        name: &str,
        args: &[Expr],
        span: SourceSpan,
    ) -> Result<f64, Diagnostic> {
        if args.len() != 1 {
            return Err(self.err(
                "E004",
                format!(
                    "math function '{name}' expects 1 argument, got {}",
                    args.len()
                ),
                span,
                None,
            ));
        }
        let arg = self.eval_param_expr(&args[0])?;
        let Some(x) = arg.as_const() else {
            return Err(self.err(
                "E006",
                format!("math intrinsic '{name}' currently requires a constant argument"),
                span,
                None,
            ));
        };
        let res = match name {
            "sin" => x.sin(),
            "cos" => x.cos(),
            "tan" => x.tan(),
            "asin" | "arcsin" => {
                if !(-1.0..=1.0).contains(&x) {
                    return Err(self.err(
                        "E006",
                        format!("'{name}' argument {x} is outside the domain [-1, 1]"),
                        span,
                        None,
                    ));
                }
                x.asin()
            }
            "acos" | "arccos" => {
                if !(-1.0..=1.0).contains(&x) {
                    return Err(self.err(
                        "E006",
                        format!("'{name}' argument {x} is outside the domain [-1, 1]"),
                        span,
                        None,
                    ));
                }
                x.acos()
            }
            "atan" | "arctan" => x.atan(),
            "exp" => x.exp(),
            "ln" | "log" => {
                if x <= 0.0 {
                    return Err(self.err(
                        "E006",
                        format!("'{name}' argument {x} must be positive"),
                        span,
                        None,
                    ));
                }
                x.ln()
            }
            "sqrt" => {
                if x < 0.0 {
                    return Err(self.err(
                        "E006",
                        format!("'{name}' of a negative value ({x}) requires complex support, which is deferred beyond v0.1"),
                        span,
                        Some("Use a non-negative argument or bind the value to a non-negative constant.".into()),
                    ));
                }
                x.sqrt()
            }
            _ => return Err(self.err("E004", format!("unknown function '{name}'"), span, None)),
        };
        if !res.is_finite() {
            return Err(self.err(
                "E006",
                format!("math function '{name}' produced a non-finite result ({res})"),
                span,
                None,
            ));
        }
        Ok(res)
    }

    fn eval_duration_of(&self, body: &[Stmt], span: SourceSpan) -> Result<ConstVal, Diagnostic> {
        let mut scratch_limits = self.limits;
        scratch_limits.allow_undeclared_gates = true;
        let mut scratch = Lowerer::new(self.source_map, scratch_limits);
        scratch.declared_atomic_gates = self.declared_atomic_gates.clone();
        scratch.user_gates = self.user_gates.clone();
        scratch.user_defs = self.user_defs.clone();
        scratch.call_stack = self.call_stack.clone();
        scratch.num_qubits = self.num_qubits;
        scratch.qubit_decl_spans = self.qubit_decl_spans.clone();
        scratch.qubit_env = self.qubit_env.clone();
        scratch.num_clbits = self.num_clbits;
        scratch.clbit_env = self.clbit_env.clone();
        scratch.clbit_const_env = self.clbit_const_env.clone();
        scratch.const_env = self.const_env.clone();
        scratch.param_env = self.param_env.clone();
        scratch.input_names = self.input_names.clone();

        let mut instrs = Vec::new();
        for stmt in body {
            scratch.lower_stmt(stmt, &mut instrs)?;
        }

        let total = self.sum_instruction_delays(&instrs, span)?;
        Ok(ConstVal::Duration(total.simplify()))
    }

    fn sum_instruction_delays(
        &self,
        instrs: &[Instruction],
        _fallback_span: SourceSpan,
    ) -> Result<ParamExpr, Diagnostic> {
        let mut total = ParamExpr::zero();
        for instr in instrs {
            match instr {
                Instruction::Delay { duration, span, .. } => {
                    let Some(mult) = duration.unit.ns_multiplier() else {
                        return Err(self.err(
                            "E006",
                            "durationof over dt is hardware-dependent",
                            *span,
                            None,
                        ));
                    };
                    let term = if (mult - 1.0).abs() < f64::EPSILON {
                        duration.value.clone()
                    } else {
                        ParamExpr::Mul(
                            Box::new(duration.value.clone()),
                            Box::new(ParamExpr::Const(mult)),
                        )
                        .simplify()
                    };
                    total = ParamExpr::Add(Box::new(total), Box::new(term)).simplify();
                }
                Instruction::Box { body, span } => {
                    let sub = self.sum_instruction_delays(body, *span)?;
                    total = ParamExpr::Add(Box::new(total), Box::new(sub)).simplify();
                }
                Instruction::IfElse { span, .. }
                | Instruction::While { span, .. }
                | Instruction::Switch { span, .. } => {
                    return Err(self.err(
                        "E006",
                        "durationof over dynamic control flow is not statically determinable",
                        *span,
                        None,
                    ));
                }
                _ => {}
            }
        }
        Ok(total)
    }

    fn eval_duration_expr(&self, expr: &Expr) -> Result<Duration, Diagnostic> {
        Ok(self.eval_duration_inner(expr)?.into_duration())
    }

    fn eval_duration_inner(&self, expr: &Expr) -> Result<EvalDuration, Diagnostic> {
        match expr {
            Expr::DurationLit { value, unit, .. } => Ok(EvalDuration::Concrete(Duration {
                value: ParamExpr::Const(*value),
                unit: (*unit).into(),
            })),
            Expr::DurationOf { body, span } => {
                let ConstVal::Duration(p) = self.eval_duration_of(body, *span)? else {
                    unreachable!("eval_duration_of always returns ConstVal::Duration");
                };
                Ok(EvalDuration::Concrete(Duration {
                    value: p,
                    unit: TimeUnit::Ns,
                }))
            }
            Expr::Ident(id) => match self.const_env.get(&id.name) {
                Some(ConstVal::Duration(p)) => Ok(EvalDuration::Concrete(Duration {
                    value: p.clone(),
                    unit: TimeUnit::Ns,
                })),
                Some(ConstVal::Stretch(p)) => Ok(EvalDuration::Stretch(p.clone())),
                Some(other) => Err(self.err(
                    "E004",
                    format!(
                        "expected duration or stretch for '{}', found {}",
                        id.name,
                        const_variant_name(other)
                    ),
                    id.span,
                    None,
                )),
                None => Err(self.err(
                    "E004",
                    format!("unbound duration or stretch identifier '{}'", id.name),
                    id.span,
                    None,
                )),
            },
            Expr::Index { span, .. } => {
                let val = self.eval_const_val(expr)?;
                match val {
                    ConstVal::Duration(p) => Ok(EvalDuration::Concrete(Duration {
                        value: p,
                        unit: TimeUnit::Ns,
                    })),
                    ConstVal::Stretch(p) => Ok(EvalDuration::Stretch(p)),
                    other => Err(self.err(
                        "E004",
                        format!(
                            "indexed {} value cannot be used as a duration",
                            const_variant_name(&other)
                        ),
                        *span,
                        None,
                    )),
                }
            }
            Expr::Unary { op, operand, span } => {
                let inner = self.eval_duration_inner(operand)?;
                match op {
                    UnaryOp::Pos => Ok(inner),
                    UnaryOp::Neg => Ok(match inner {
                        EvalDuration::Concrete(d) => EvalDuration::Concrete(Duration {
                            value: d.value.negate(),
                            unit: d.unit,
                        }),
                        EvalDuration::Stretch(p) => EvalDuration::Stretch(p.negate()),
                    }),
                    _ => Err(self.err(
                        "E004",
                        format!("unsupported unary operator {op:?} in duration expression"),
                        *span,
                        None,
                    )),
                }
            }
            Expr::Cast {
                ty, operand, span, ..
            } => match ty.scalar {
                ScalarType::Duration => {
                    let inner = self.eval_duration_inner(operand)?;
                    Ok(EvalDuration::Concrete(inner.into_duration()))
                }
                ScalarType::Stretch => match self.eval_duration_inner(operand)? {
                    EvalDuration::Stretch(p) => Ok(EvalDuration::Stretch(p)),
                    EvalDuration::Concrete(_) => Err(self.err(
                        "E006",
                        "cannot cast a concrete duration to 'stretch'",
                        *span,
                        None,
                    )),
                },
                _ => Err(self.err(
                    "E004",
                    format!("cannot use cast to {:?} as a duration", ty.scalar),
                    *span,
                    None,
                )),
            },
            Expr::Binary { op, lhs, rhs, span } => match op {
                BinaryOp::Add | BinaryOp::Sub => {
                    let l = self.eval_duration_inner(lhs)?;
                    let r = self.eval_duration_inner(rhs)?;
                    let combine = |a: ParamExpr, b: ParamExpr| match op {
                        BinaryOp::Add => ParamExpr::Add(Box::new(a), Box::new(b)).simplify(),
                        BinaryOp::Sub => ParamExpr::Sub(Box::new(a), Box::new(b)).simplify(),
                        _ => unreachable!(),
                    };
                    match (l, r) {
                        (EvalDuration::Stretch(a), EvalDuration::Stretch(b)) => {
                            Ok(EvalDuration::Stretch(combine(a, b)))
                        }
                        (EvalDuration::Stretch(a), EvalDuration::Concrete(d)) => {
                            Ok(EvalDuration::Concrete(Duration {
                                value: combine(a, d.value),
                                unit: d.unit,
                            }))
                        }
                        (EvalDuration::Concrete(d), EvalDuration::Stretch(b)) => {
                            Ok(EvalDuration::Concrete(Duration {
                                value: combine(d.value, b),
                                unit: d.unit,
                            }))
                        }
                        (EvalDuration::Concrete(a), EvalDuration::Concrete(b)) => {
                            if a.unit == b.unit {
                                Ok(EvalDuration::Concrete(Duration {
                                    value: combine(a.value, b.value),
                                    unit: a.unit,
                                }))
                            } else if let (Some(ma), Some(mb)) =
                                (a.unit.ns_multiplier(), b.unit.ns_multiplier())
                            {
                                let a_ns = ParamExpr::Mul(
                                    Box::new(a.value),
                                    Box::new(ParamExpr::Const(ma)),
                                )
                                .simplify();
                                let b_ns = ParamExpr::Mul(
                                    Box::new(b.value),
                                    Box::new(ParamExpr::Const(mb)),
                                )
                                .simplify();
                                Ok(EvalDuration::Concrete(Duration {
                                    value: combine(a_ns, b_ns),
                                    unit: TimeUnit::Ns,
                                }))
                            } else {
                                Err(self.err(
                                    "E006",
                                    "cannot mix hardware-dependent 'dt' and SI time units in duration expression",
                                    *span,
                                    None,
                                ))
                            }
                        }
                    }
                }
                BinaryOp::Mul => {
                    let lhs_dur = self.eval_duration_inner(lhs);
                    let rhs_dur = self.eval_duration_inner(rhs);
                    match (lhs_dur, rhs_dur) {
                        (Ok(_), Ok(_)) => Err(self.err(
                            "E006",
                            "cannot multiply two duration/stretch values (non-linear timing operation)",
                            *span,
                            None,
                        )),
                        (Ok(dur), Err(_)) => {
                            let scale = self.eval_param_expr(rhs)?;
                            Ok(scale_eval_duration(dur, scale, false))
                        }
                        (Err(_), Ok(dur)) => {
                            let scale = self.eval_param_expr(lhs)?;
                            Ok(scale_eval_duration(dur, scale, true))
                        }
                        (Err(e_l), Err(e_r)) => {
                            if self.eval_param_expr(lhs).is_ok() {
                                Err(e_r)
                            } else {
                                Err(e_l)
                            }
                        }
                    }
                }
                BinaryOp::Div => {
                    if self.eval_duration_inner(rhs).is_ok() {
                        return Err(self.err(
                            "E006",
                            "cannot divide by a duration or stretch in a delay expression",
                            *span,
                            None,
                        ));
                    }
                    let dur = self.eval_duration_inner(lhs)?;
                    let scale = self.eval_param_expr(rhs)?;
                    if scale.is_zero() {
                        return Err(self.err("E006", "division by zero in duration", *span, None));
                    }
                    Ok(match dur {
                        EvalDuration::Concrete(d) => EvalDuration::Concrete(Duration {
                            value: ParamExpr::Div(Box::new(d.value), Box::new(scale)).simplify(),
                            unit: d.unit,
                        }),
                        EvalDuration::Stretch(p) => EvalDuration::Stretch(
                            ParamExpr::Div(Box::new(p), Box::new(scale)).simplify(),
                        ),
                    })
                }
                _ => Err(self.err(
                    "E006",
                    format!("unsupported operator {op:?} in duration expression"),
                    *span,
                    None,
                )),
            },
            other => Err(self.err(
                "E004",
                "expected duration with explicit time unit (e.g. '100ns' or '50dt')",
                other.span(),
                None,
            )),
        }
    }
}

/// Result of evaluating a timing expression inside `delay[...]`.
///
/// `Stretch` stays unit-polymorphic during composition (so both `10ns + g` and
/// `10dt + g` work while `10dt + 10ns` is still rejected), and resolves to
/// `TimeUnit::Ns` at the boundary so `durationof({ delay[s] $0; })` preserves
/// the symbolic term instead of tripping the `TimeUnit::Dt` guard.
enum EvalDuration {
    Concrete(Duration),
    Stretch(ParamExpr),
}

impl EvalDuration {
    fn into_duration(self) -> Duration {
        match self {
            Self::Concrete(d) => d,
            Self::Stretch(p) => Duration {
                value: p,
                unit: TimeUnit::Ns,
            },
        }
    }
}

fn scale_eval_duration(dur: EvalDuration, scale: ParamExpr, scale_first: bool) -> EvalDuration {
    let mul = |a: ParamExpr, b: ParamExpr| {
        if scale_first {
            ParamExpr::Mul(Box::new(b), Box::new(a)).simplify()
        } else {
            ParamExpr::Mul(Box::new(a), Box::new(b)).simplify()
        }
    };
    match dur {
        EvalDuration::Concrete(d) => EvalDuration::Concrete(Duration {
            value: mul(d.value, scale),
            unit: d.unit,
        }),
        EvalDuration::Stretch(p) => EvalDuration::Stretch(mul(p, scale)),
    }
}

/// Nanoseconds per unit for SI time units (`None` for hardware-dependent `dt`).
fn si_unit_to_ns(unit: TimeUnit) -> Option<f64> {
    match unit {
        TimeUnit::Dt => None,
        TimeUnit::Ps => Some(1e-3),
        TimeUnit::Ns => Some(1.0),
        TimeUnit::Us => Some(1e3),
        TimeUnit::Ms => Some(1e6),
        TimeUnit::S => Some(1e9),
    }
}

fn build_zero_array(dims: &[usize], default_elem: &ConstVal) -> ConstVal {
    let Some((&first, rest)) = dims.split_first() else {
        return default_elem.clone();
    };
    let inner = build_zero_array(rest, default_elem);
    ConstVal::Array(vec![inner; first])
}

fn invert_instruction_sequence(instrs: &mut [Instruction]) {
    instrs.reverse();
    for instr in instrs {
        if let Instruction::Gate { modifiers, .. } = instr {
            modifiers.adjoint = !modifiers.adjoint;
        }
    }
}

fn stamp_call_span_if_included(instr: &mut Instruction, call_span: SourceSpan) {
    match instr {
        Instruction::Gate { span, .. }
        | Instruction::Measure { span, .. }
        | Instruction::Reset { span, .. }
        | Instruction::Barrier { span, .. }
        | Instruction::Delay { span, .. }
        | Instruction::Nop { span, .. }
        | Instruction::End { span, .. }
        | Instruction::Output { span, .. }
        | Instruction::DefcalGrammar { span, .. }
        | Instruction::CalBlock { span, .. }
        | Instruction::PulseDefcal { span, .. } => {
            if span.file_id.0 != 0 {
                *span = call_span;
            }
        }
        Instruction::IfElse {
            then_body,
            else_body,
            span,
            ..
        } => {
            if span.file_id.0 != 0 {
                *span = call_span;
            }
            for s in then_body {
                stamp_call_span_if_included(s, call_span);
            }
            for s in else_body {
                stamp_call_span_if_included(s, call_span);
            }
        }
        Instruction::Box { body, span, .. } => {
            if span.file_id.0 != 0 {
                *span = call_span;
            }
            for s in body {
                stamp_call_span_if_included(s, call_span);
            }
        }
        Instruction::While { body, span, .. } => {
            if span.file_id.0 != 0 {
                *span = call_span;
            }
            for s in body {
                stamp_call_span_if_included(s, call_span);
            }
        }
        Instruction::Switch {
            cases,
            default,
            span,
            ..
        } => {
            if span.file_id.0 != 0 {
                *span = call_span;
            }
            for c in cases.iter_mut() {
                for s in c.body.iter_mut() {
                    stamp_call_span_if_included(s, call_span);
                }
            }
            if let Some(d) = default {
                for s in d.iter_mut() {
                    stamp_call_span_if_included(s, call_span);
                }
            }
        }
    }
}

/// Integer semantics of a compound-assignment operator (checked; `None` on overflow).
fn apply_compound_i64(op: CompoundOp, a: i64, b: i64) -> Option<i64> {
    match op {
        CompoundOp::Plus => a.checked_add(b),
        CompoundOp::Minus => a.checked_sub(b),
        CompoundOp::Star => a.checked_mul(b),
        CompoundOp::Slash => {
            if b == 0 {
                None
            } else {
                Some(a / b)
            }
        }
        CompoundOp::Percent => {
            if b == 0 {
                None
            } else {
                Some(a % b)
            }
        }
        CompoundOp::Pow => {
            if b < 0 {
                None
            } else {
                let exp = u32::try_from(b).ok()?;
                a.checked_pow(exp)
            }
        }
        CompoundOp::BitAnd => Some(a & b),
        CompoundOp::BitOr => Some(a | b),
        CompoundOp::BitXor => Some(a ^ b),
        CompoundOp::Shl => {
            let shift = u32::try_from(b).ok()?;
            a.checked_shl(shift)
        }
        CompoundOp::Shr => {
            let shift = u32::try_from(b).ok()?;
            Some(a.checked_shr(shift).unwrap_or(0))
        }
    }
}

/// Boolean semantics of a compound-assignment operator over two bits.
fn apply_compound_bool(op: CompoundOp, a: bool, b: bool) -> bool {
    match op {
        CompoundOp::BitAnd => a && b,
        CompoundOp::BitOr => a || b,
        CompoundOp::BitXor => a ^ b,
        _ => a, // non-boolean ops on bits are rejected before reaching here
    }
}
