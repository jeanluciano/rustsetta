use rustsetta_syntax::{SourceSpan, TimeUnitSuffix};
use serde::{Deserialize, Serialize};

pub type QubitId = u32;
pub type ClbitId = u32;

/// Resource caps guarding loop unrolling and recursive gate inlining against OOM / DoS inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileLimits {
    pub max_qubits: u32,
    pub max_clbits: u32,
    pub max_instructions: usize,
    pub max_loop_iterations: usize,
    pub max_inline_depth: usize,
    pub allow_undeclared_gates: bool,
}

impl Default for CompileLimits {
    fn default() -> Self {
        Self {
            max_qubits: 65_536,
            max_clbits: 65_536,
            max_instructions: 1_000_000,
            max_loop_iterations: 100_000,
            max_inline_depth: 64,
            allow_undeclared_gates: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterDecl {
    pub name: String,
    pub start: u32,
    pub len: u32,
    pub decl_span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputParamDecl {
    pub name: String,
    pub scalar_type: String,
    pub decl_span: SourceSpan,
}

/// Algebraic expression tree for quantum gate angles and durations.
/// Constant subtrees are folded eagerly while symbolic `input` parameters are preserved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ParamExpr {
    Const(f64),
    Symbol(String),
    Neg(Box<ParamExpr>),
    Add(Box<ParamExpr>, Box<ParamExpr>),
    Sub(Box<ParamExpr>, Box<ParamExpr>),
    Mul(Box<ParamExpr>, Box<ParamExpr>),
    Div(Box<ParamExpr>, Box<ParamExpr>),
    Pow(Box<ParamExpr>, Box<ParamExpr>),
}

impl Default for ParamExpr {
    fn default() -> Self {
        Self::Const(0.0)
    }
}

impl ParamExpr {
    pub fn zero() -> Self {
        Self::Const(0.0)
    }

    pub fn one() -> Self {
        Self::Const(1.0)
    }

    pub fn as_const(&self) -> Option<f64> {
        match self {
            Self::Const(v) => Some(*v),
            _ => None,
        }
    }

    pub fn is_zero(&self) -> bool {
        matches!(self, Self::Const(v) if *v == 0.0)
    }

    /// True when this is a constant equal to 1 within a documented tolerance.
    ///
    /// Angles are built from expressions like `pi / 2`, whose floating-point
    /// rounding error is ~1e-16, so an `f64::EPSILON` (2.2e-16) threshold is too
    /// tight to ever match a computed value. Use a tolerance an order of magnitude
    /// larger; exact `Const(1.0)` still matches.
    pub fn is_one(&self) -> bool {
        const ONE_TOLERANCE: f64 = 1e-12;
        matches!(self, Self::Const(v) if (*v - 1.0).abs() < ONE_TOLERANCE)
    }

    pub fn scale(self, factor: f64) -> Self {
        Self::Mul(Box::new(self), Box::new(Self::Const(factor))).simplify()
    }

    pub fn negate(self) -> Self {
        Self::Neg(Box::new(self)).simplify()
    }

    pub fn simplify(self) -> Self {
        match self {
            Self::Neg(inner) => match inner.simplify() {
                Self::Const(c) => Self::Const(if c == 0.0 { 0.0 } else { -c }),
                Self::Neg(double) => *double,
                other => Self::Neg(Box::new(other)),
            },
            Self::Add(a, b) => Self::add(a.simplify(), b.simplify()),
            Self::Sub(a, b) => Self::substract(a.simplify(), b.simplify()),
            Self::Mul(a, b) => Self::multiply(a.simplify(), b.simplify()),
            Self::Div(a, b) => Self::divide(a.simplify(), b.simplify()),
            Self::Pow(a, b) => Self::pow(a.simplify(), b.simplify()),
            other => other,
        }
    }
    pub fn add(lhs: Self, rhs: Self) -> ParamExpr {
        match (lhs, rhs) {
            (Self::Const(x), Self::Const(y)) => Self::Const(x + y),
            (lhs, rhs) if lhs.is_zero() => rhs,
            (lhs, rhs) if rhs.is_zero() => lhs,
            (lhs, rhs) => Self::Add(Box::new(lhs), Box::new(rhs)),
        }
    }
    pub fn substract(lhs: Self, rhs: Self) -> ParamExpr {
        match (lhs, rhs) {
            (Self::Const(x), Self::Const(y)) => Self::Const(x - y),
            (lhs, rhs) if rhs.is_zero() => lhs,
            (lhs, rhs) if lhs.is_zero() => Self::Neg(Box::new(rhs)).simplify(),
            (lhs, rhs) => Self::Sub(Box::new(lhs), Box::new(rhs)),
        }
    }
    pub fn multiply(lhs: Self, rhs: Self) -> ParamExpr {
        match (lhs, rhs) {
            (Self::Const(x), Self::Const(y)) => Self::Const(x * y),
            (lhs, rhs) if lhs.is_zero() || rhs.is_zero() => Self::Const(0.0),
            (lhs, rhs) if lhs.is_one() => rhs,
            (lhs, rhs) if rhs.is_one() => lhs,
            (Self::Const(c), rhs) if (c + 1.0).abs() < f64::EPSILON => rhs.negate(),
            (lhs, Self::Const(c)) if (c + 1.0).abs() < f64::EPSILON => lhs.negate(),
            (lhs, rhs) => Self::Mul(Box::new(lhs), Box::new(rhs)),
        }
    }
    pub fn divide(lhs: Self, rhs: Self) -> ParamExpr {
        match (lhs, rhs) {
            (Self::Const(x), Self::Const(y)) if y != 0.0 => Self::Const(x / y),
            (lhs, _) if lhs.is_zero() => Self::Const(0.0),
            (lhs, rhs) if rhs.is_one() => lhs,
            (lhs, rhs) => Self::Div(Box::new(lhs), Box::new(rhs)),
        }
    }
    pub fn pow(lhs: Self, rhs: Self) -> ParamExpr {
        match (lhs, rhs) {
            (Self::Const(x), Self::Const(y)) => Self::Const(x.powf(y)),
            (_, rhs) if rhs.is_zero() => Self::Const(1.0),
            (lhs, rhs) if rhs.is_one() => lhs,
            (lhs, rhs) => Self::Pow(Box::new(lhs), Box::new(rhs)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlPolarity {
    /// Positive control (`|1><1|`, OpenQASM 3 `ctrl @`).
    Pos,
    /// Negative control (`|0><0|`, OpenQASM 3 `negctrl @`).
    Neg,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateModifiers {
    pub adjoint: bool,
    pub power: ParamExpr,
    /// Ordered control polarities corresponding 1:1 to the leading control `QubitId`s.
    pub controls: Vec<ControlPolarity>,
}

impl Default for GateModifiers {
    fn default() -> Self {
        Self {
            adjoint: false,
            power: ParamExpr::one(),
            controls: Vec::new(),
        }
    }
}

impl GateModifiers {
    pub fn is_identity_modifier(&self) -> bool {
        !self.adjoint && self.power.is_one() && self.controls.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeUnit {
    Dt,
    Ps,
    Ns,
    Us,
    Ms,
    S,
}

impl From<TimeUnitSuffix> for TimeUnit {
    fn from(s: TimeUnitSuffix) -> Self {
        match s {
            TimeUnitSuffix::Dt => Self::Dt,
            TimeUnitSuffix::Ps => Self::Ps,
            TimeUnitSuffix::Ns => Self::Ns,
            TimeUnitSuffix::Us => Self::Us,
            TimeUnitSuffix::Ms => Self::Ms,
            TimeUnitSuffix::S => Self::S,
        }
    }
}

impl TimeUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dt => "dt",
            Self::Ps => "ps",
            Self::Ns => "ns",
            Self::Us => "us",
            Self::Ms => "ms",
            Self::S => "s",
        }
    }

    /// Picoseconds per unit for SI time units (`None` for hardware-dependent `dt`).
    pub fn picos_multiplier(self) -> Option<f64> {
        match self {
            Self::Dt => None,
            Self::Ps => Some(1.0),
            Self::Ns => Some(1_000.0),
            Self::Us => Some(1_000_000.0),
            Self::Ms => Some(1_000_000_000.0),
            Self::S => Some(1_000_000_000_000.0),
        }
    }
    pub fn ns_multiplier(self) -> Option<f64> {
        self.picos_multiplier().map(|pico| pico * 1e-3)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Duration {
    pub value: ParamExpr,
    pub unit: TimeUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum IntCmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClassicalCondition {
    BitEq {
        clbit: ClbitId,
        expected: bool,
    },
    RegEq {
        reg_name: String,
        clbits: Vec<ClbitId>,
        expected: u64,
    },
    Not(Box<ClassicalCondition>),
    And(Box<ClassicalCondition>, Box<ClassicalCondition>),
    Or(Box<ClassicalCondition>, Box<ClassicalCondition>),
    IntCmp {
        lhs: Box<ConstVal>,
        op: IntCmpOp,
        rhs: Box<ConstVal>,
    },
}

impl ClassicalCondition {
    pub fn referenced_clbits(&self) -> Vec<ClbitId> {
        match self {
            Self::BitEq { clbit, .. } => vec![*clbit],
            Self::RegEq { clbits, .. } => clbits.clone(),
            Self::Not(c) => c.referenced_clbits(),
            Self::And(a, b) | Self::Or(a, b) => {
                [a.referenced_clbits(), b.referenced_clbits()].concat()
            }
            Self::IntCmp { lhs, rhs, .. } => [lhs.clbits(), rhs.clbits()].concat(),
        }
    }
}

/// A compile-time constant value, relocated here from `lower.rs` so the IR can
/// name it in `Instruction::Output` and downstream crates can deserialize it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ConstVal {
    Int(i64),
    Float(f64),
    Bool(bool),
    /// Bitstring literal (e.g. `"1010"`), tracked with its declared width.
    BitString {
        value: u64,
        width: u32,
    },
    Uint(u64),
    Angle(f64),
    Bit(bool),
    Duration(ParamExpr),
    Stretch(ParamExpr),
    Complex(f64, f64),
    /// Read of a single measured classical bit (runtime value; folds only via
    /// `clbit_const_env`).
    ClbitRead(ClbitId),
    /// Read of a multi-bit classical register (runtime value).
    ClbitSliceRead {
        clbits: Vec<ClbitId>,
    },
    /// Compile-time constant array (1D or nested multi-dimensional).
    Array(Vec<ConstVal>),
}

impl ConstVal {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(i) => Some(*i as f64),
            Self::Uint(u) => Some(*u as f64),
            Self::Float(f) => Some(*f),
            Self::Angle(a) => Some(*a),
            Self::Bool(_)
            | Self::BitString { .. }
            | Self::Bit(_)
            | Self::Duration(_)
            | Self::Stretch(_)
            | Self::Complex(..)
            | Self::ClbitRead(_)
            | Self::ClbitSliceRead { .. }
            | Self::Array(_) => None,
        }
    }

    /// Maps the scalar-capable `ConstVal` variants onto `ScalarVal`.
    /// `Duration`/`Stretch`/`ClbitRead`/`ClbitSliceRead` have no scalar
    /// representation (they stay `None` so `scalar_kernel.rs` stays Copy/zero-alloc).
    #[inline]
    pub fn as_scalar(&self) -> Option<crate::scalar_kernel::ScalarVal> {
        use crate::scalar_kernel::ScalarVal;
        match self {
            ConstVal::Int(v) => Some(ScalarVal::Int(*v)),
            ConstVal::Float(v) => Some(ScalarVal::Float(*v)),
            ConstVal::Bool(v) => Some(ScalarVal::Bool(*v)),
            ConstVal::BitString { value, width } => Some(ScalarVal::BitString {
                value: *value,
                width: *width,
            }),
            ConstVal::Uint(v) => Some(ScalarVal::Uint(*v)),
            ConstVal::Angle(v) => Some(ScalarVal::Angle(*v)),
            ConstVal::Bit(v) => Some(ScalarVal::Bit(*v)),
            ConstVal::Complex(re, im) => Some(ScalarVal::Complex(*re, *im)),
            ConstVal::Duration(_)
            | ConstVal::Stretch(_)
            | ConstVal::ClbitRead(_)
            | ConstVal::ClbitSliceRead { .. }
            | ConstVal::Array(_) => None,
        }
    }

    /// Classical bits referenced by a runtime value read (`ClbitRead`/`ClbitSliceRead`).
    pub fn clbits(&self) -> Vec<ClbitId> {
        match self {
            Self::ClbitRead(c) => vec![*c],
            Self::ClbitSliceRead { clbits } => clbits.clone(),
            _ => vec![],
        }
    }
}

pub fn const_variant_name(v: &ConstVal) -> &'static str {
    match v {
        ConstVal::Int(_) => "integer",
        ConstVal::Float(_) => "floating-point",
        ConstVal::Bool(_) => "boolean",
        ConstVal::BitString { .. } => "bitstring",
        ConstVal::Uint(_) => "unsigned integer",
        ConstVal::Angle(_) => "angle",
        ConstVal::Bit(_) => "bit",
        ConstVal::Duration(_) => "duration",
        ConstVal::Stretch(_) => "stretch",
        ConstVal::Complex(..) => "complex",
        ConstVal::ClbitRead(_) | ConstVal::ClbitSliceRead { .. } => "runtime classical bit",
        ConstVal::Array(_) => "array",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Instruction {
    Gate {
        name: String,
        params: Vec<ParamExpr>,
        /// Leading `modifiers.controls.len()` entries are control wires; remaining entries are target wires.
        qubits: Vec<QubitId>,
        modifiers: GateModifiers,
        span: SourceSpan,
    },
    Measure {
        qubit: QubitId,
        clbit: Option<ClbitId>,
        span: SourceSpan,
    },
    Reset {
        qubit: QubitId,
        span: SourceSpan,
    },
    Barrier {
        qubits: Vec<QubitId>,
        span: SourceSpan,
    },
    Delay {
        duration: Duration,
        qubits: Vec<QubitId>,
        span: SourceSpan,
    },
    IfElse {
        condition: ClassicalCondition,
        then_body: Vec<Instruction>,
        else_body: Vec<Instruction>,
        span: SourceSpan,
    },
    While {
        condition: ClassicalCondition,
        body: Vec<Instruction>,
        span: SourceSpan,
    },
    Switch {
        selector: ClassicalCondition,
        cases: Vec<SwitchCase>,
        default: Option<Vec<Instruction>>,
        span: SourceSpan,
    },
    Nop {
        span: SourceSpan,
    },
    Box {
        body: Vec<Instruction>,
        span: SourceSpan,
    },
    End {
        span: SourceSpan,
    },
    Output {
        name: String,
        value: ConstVal,
        span: SourceSpan,
    },
    DefcalGrammar {
        grammar: String,
        span: SourceSpan,
    },
    CalBlock {
        text: String,
        span: SourceSpan,
    },
    PulseDefcal {
        name: String,
        qubits: Vec<QubitId>,
        params: Vec<String>,
        return_ty: Option<String>,
        body: Vec<String>,
        span: SourceSpan,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwitchCase {
    pub values: Vec<ConstVal>,
    pub body: Vec<Instruction>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CircuitIr {
    pub num_qubits: u32,
    pub num_clbits: u32,
    pub qregs: Vec<RegisterDecl>,
    pub cregs: Vec<RegisterDecl>,
    pub input_params: Vec<InputParamDecl>,
    pub qubit_decl_spans: Vec<SourceSpan>,
    pub global_phase: ParamExpr,
    pub instructions: Vec<Instruction>,
}
