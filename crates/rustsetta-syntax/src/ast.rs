use crate::span::SourceSpan;
use crate::token::TimeUnitSuffix;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub version: Option<VersionHeader>,
    pub stmts: Vec<Stmt>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionHeader {
    pub version: String,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ident {
    pub name: String,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScalarType {
    Qubit,
    Bit,
    Int,
    Uint,
    Float,
    Angle,
    Bool,
    Duration,
    Stretch,
    Complex,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeSpec {
    pub scalar: ScalarType,
    pub designator: Option<Expr>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrayType {
    pub elem: TypeSpec,
    pub dims: Vec<Expr>,
    pub readonly: bool,
    pub dim_eq: Option<Expr>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IoType {
    Scalar(TypeSpec),
    Array(ArrayType),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClassicalInit {
    Expr(Expr),
    Measure(GateOperand),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AssignRhs {
    Expr(Expr),
    Measure(GateOperand),
    /// Augmented assignment `x op= rhs;` (grammar `assignmentStatement`).
    Compound(CompoundOp, Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum CompoundOp {
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Stmt {
    Include {
        path: String,
        span: SourceSpan,
    },
    QuantumDecl {
        ty: TypeSpec,
        name: Ident,
        span: SourceSpan,
    },
    ClassicalDecl {
        is_const: bool,
        ty: TypeSpec,
        name: Ident,
        init: Option<ClassicalInit>,
        span: SourceSpan,
    },
    ArrayDecl {
        ty: ArrayType,
        name: Ident,
        init: Option<Expr>,
        span: SourceSpan,
    },
    InputDecl {
        ty: IoType,
        name: Ident,
        span: SourceSpan,
    },
    AliasDecl {
        name: Ident,
        value: AliasExpr,
        span: SourceSpan,
    },
    GateDecl {
        name: Ident,
        params: Vec<Ident>,
        qubits: Vec<Ident>,
        body: Vec<Stmt>,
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
        name: Ident,
        params: Vec<String>,
        qubits: Vec<GateOperand>,
        return_type: Option<String>,
        body: Vec<String>,
        span: SourceSpan,
    },
    GateCall {
        modifiers: Vec<ModifierNode>,
        name: Ident,
        params: Vec<Expr>,
        qubits: Vec<GateOperand>,
        span: SourceSpan,
    },
    Gphase {
        modifiers: Vec<ModifierNode>,
        angle: Expr,
        span: SourceSpan,
    },
    Measure {
        qubit: GateOperand,
        target: Option<IndexedTarget>,
        span: SourceSpan,
    },
    Assign {
        target: IndexedTarget,
        value: AssignRhs,
        span: SourceSpan,
    },
    Reset {
        operand: GateOperand,
        span: SourceSpan,
    },
    Barrier {
        operands: Vec<GateOperand>,
        span: SourceSpan,
    },
    Delay {
        duration: Expr,
        operands: Vec<GateOperand>,
        span: SourceSpan,
    },
    If {
        condition: Expr,
        then_body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
        span: SourceSpan,
    },
    For {
        var_ty: TypeSpec,
        var_name: Ident,
        iterable: ForIterable,
        body: Vec<Stmt>,
        span: SourceSpan,
    },
    While {
        condition: Expr,
        body: Vec<Stmt>,
        span: SourceSpan,
    },
    Switch {
        selector: Expr,
        cases: Vec<SwitchCaseStmt>,
        default: Option<Vec<Stmt>>,
        span: SourceSpan,
    },
    End {
        span: SourceSpan,
    },
    Nop {
        operands: Vec<GateOperand>,
        span: SourceSpan,
    },
    Box {
        label: Option<Expr>,
        body: Vec<Stmt>,
        span: SourceSpan,
    },
    Break {
        span: SourceSpan,
    },
    Continue {
        span: SourceSpan,
    },
    OutputDecl {
        ty: IoType,
        name: Ident,
        span: SourceSpan,
    },
    Def {
        name: Ident,
        params: Vec<DefParameter>,
        return_type: Option<TypeSpec>,
        body: Vec<Stmt>,
        span: SourceSpan,
    },
    Return {
        value: Option<ReturnExpr>,
        span: SourceSpan,
    },
    Extern {
        name: Ident,
        args: Vec<ExternArgument>,
        return_type: Option<TypeSpec>,
        span: SourceSpan,
    },
    Unsupported {
        construct: String,
        span: SourceSpan,
    },
}

impl Stmt {
    pub fn span(&self) -> SourceSpan {
        match self {
            Self::Include { span, .. }
            | Self::QuantumDecl { span, .. }
            | Self::ClassicalDecl { span, .. }
            | Self::ArrayDecl { span, .. }
            | Self::InputDecl { span, .. }
            | Self::AliasDecl { span, .. }
            | Self::GateDecl { span, .. }
            | Self::DefcalGrammar { span, .. }
            | Self::CalBlock { span, .. }
            | Self::PulseDefcal { span, .. }
            | Self::GateCall { span, .. }
            | Self::Gphase { span, .. }
            | Self::Measure { span, .. }
            | Self::Assign { span, .. }
            | Self::Reset { span, .. }
            | Self::Barrier { span, .. }
            | Self::Delay { span, .. }
            | Self::If { span, .. }
            | Self::For { span, .. }
            | Self::While { span, .. }
            | Self::Switch { span, .. }
            | Self::End { span, .. }
            | Self::Nop { span, .. }
            | Self::Box { span, .. }
            | Self::Break { span, .. }
            | Self::Continue { span, .. }
            | Self::OutputDecl { span, .. }
            | Self::Return { span, .. }
            | Self::Def { span, .. }
            | Self::Extern { span, .. } => *span,

            Self::Unsupported { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModifierNode {
    pub kind: ModifierKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ModifierKind {
    Inv,
    Pow(Expr),
    Ctrl(Option<Expr>),
    NegCtrl(Option<Expr>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum GateOperand {
    Indexed {
        name: Ident,
        indices: Vec<IndexItem>,
        span: SourceSpan,
    },
    Hardware {
        id: u32,
        span: SourceSpan,
    },
}

impl GateOperand {
    pub fn span(&self) -> SourceSpan {
        match self {
            Self::Indexed { span, .. } | Self::Hardware { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexedTarget {
    pub name: Ident,
    pub indices: Vec<IndexItem>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IndexItem {
    Single(Expr),
    Range(RangeExpr),
    Set(Vec<Expr>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeExpr {
    pub start: Option<Expr>,
    pub step: Option<Expr>,
    pub stop: Option<Expr>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AliasExpr {
    pub terms: Vec<GateOperand>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ReturnExpr {
    Expr(Expr),
    Measure(GateOperand),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ForIterable {
    Range(RangeExpr),
    Set(Vec<Expr>),
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwitchCaseStmt {
    pub values: Vec<Expr>,
    pub body: Vec<Stmt>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DefParameterType {
    Scalar(TypeSpec),
    Qubit(TypeSpec),
    CregLike { name: Ident, span: SourceSpan },
    ArrayRef(ArrayType),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DefParameter {
    pub ty: DefParameterType,
    pub name: Ident,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExternArgument {
    Scalar(TypeSpec),
    Creg {
        name: Option<Ident>,
        span: SourceSpan,
    },
    ArrayRef {
        ty: ArrayType,
        span: SourceSpan,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnaryOp {
    Neg,
    Pos,
    LogNot,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    LogAnd,
    LogOr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Expr {
    IntLit {
        value: i64,
        span: SourceSpan,
    },
    FloatLit {
        value: f64,
        span: SourceSpan,
    },
    BoolLit {
        value: bool,
        span: SourceSpan,
    },
    StringLit {
        value: String,
        span: SourceSpan,
    },
    DurationLit {
        value: f64,
        unit: TimeUnitSuffix,
        span: SourceSpan,
    },
    Ident(Ident),
    Index {
        target: Box<Expr>,
        index: Box<IndexItem>,
        span: SourceSpan,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
        span: SourceSpan,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        span: SourceSpan,
    },
    Call {
        callee: Ident,
        args: Vec<Expr>,
        span: SourceSpan,
    },
    QuantumCall {
        name: Ident,
        args: Vec<Expr>,
        qubits: Vec<GateOperand>,
        span: SourceSpan,
    },
    Cast {
        ty: Box<TypeSpec>,
        designator: Option<Box<Expr>>,
        operand: Box<Expr>,
        span: SourceSpan,
    },
    ArrayLiteral {
        elems: Vec<Expr>,
        span: SourceSpan,
    },
    DurationOf {
        body: Vec<Stmt>,
        span: SourceSpan,
    },
}

impl Expr {
    pub fn span(&self) -> SourceSpan {
        match self {
            Self::IntLit { span, .. }
            | Self::FloatLit { span, .. }
            | Self::BoolLit { span, .. }
            | Self::StringLit { span, .. }
            | Self::DurationLit { span, .. }
            | Self::Index { span, .. }
            | Self::Unary { span, .. }
            | Self::Binary { span, .. }
            | Self::Cast { span, .. }
            | Self::Call { span, .. }
            | Self::QuantumCall { span, .. }
            | Self::ArrayLiteral { span, .. }
            | Self::DurationOf { span, .. } => *span,
            Self::Ident(id) => id.span,
        }
    }
}
