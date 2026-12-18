use crate::span::Span;

#[derive(Debug, Clone)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Mod(ModDecl),
    Use(UseDecl),
    Const(ConstDef),
    Struct(StructDef),
    Enum(EnumDef),
    Impl(ImplBlock),
    Function(FnDef),
    ExternBlock(ExternBlock),
}

#[derive(Debug, Clone)]
pub struct ExternBlock {
    pub abi: String,
    pub fns: Vec<ExternFnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ExternFnDecl {
    pub is_pub: bool,
    pub name: String,
    /// Raw C ABI link symbol name (kept unprefixed even when `name` is module-qualified).
    pub link_name: String,
    pub params: Vec<Param>,
    pub ret_ty: Option<TypeExpr>,
    pub contracts: FnContracts,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ModDecl {
    pub is_pub: bool,
    pub name: String,
    pub inline_items: Option<Vec<Item>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct UseDecl {
    pub path: Vec<String>,
    pub alias: Option<String>,
    /// Non-empty for grouped imports such as `use std::option::{Option, Result as R, *};`.
    pub group: Vec<UseItem>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct UseItem {
    pub name: String,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstDef {
    pub is_pub: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub is_pub: bool,
    pub name: String,
    pub def_module: String,
    pub type_params: Vec<String>,
    pub fields: Vec<FieldDef>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldDef {
    pub is_pub: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub variants: Vec<VariantDef>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub payload: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ImplBlock {
    pub type_params: Vec<String>,
    pub target: String,
    pub type_args: Vec<TypeExpr>,
    pub methods: Vec<FnDef>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDef {
    pub is_pub: bool,
    pub name: String,
    pub def_module: String,
    pub type_params: Vec<String>,
    pub is_total: bool,
    pub is_test: bool,
    pub params: Vec<Param>,
    pub ret_ty: Option<TypeExpr>,
    pub contracts: FnContracts,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, Default)]
pub struct FnContracts {
    pub requires: Vec<ContractClause>,
    pub ensures: Vec<ContractClause>,
    pub decreases: Vec<ContractClause>,
}

#[derive(Debug, Clone)]
pub struct ContractClause {
    pub expr: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub mutable: bool,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypeExprKind {
    Named(String),
    Generic(String, Vec<TypeExpr>),
    Unit,
    Array(Box<TypeExpr>, ArrayLen),
    Ref { inner: Box<TypeExpr>, mutable: bool },
    SliceRef { elem: Box<TypeExpr>, mutable: bool },
}

#[derive(Debug, Clone)]
pub enum ArrayLen {
    Lit(usize),
    Const(String),
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub is_unsafe: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Let {
        name: String,
        mutable: bool,
        ty: Option<TypeExpr>,
        init: Expr,
    },
    Assign {
        target: Expr,
        op: Option<BinOp>,
        value: Expr,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    While {
        cond: Expr,
        invariants: Vec<ContractClause>,
        decreases: Vec<ContractClause>,
        body: Block,
    },
    For {
        var: String,
        start: Expr,
        end: Expr,
        invariants: Vec<ContractClause>,
        body: Block,
    },
    Assert(Expr),
    Assume(Expr),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum PatternKind {
    Wildcard,
    IntLit(i128),
    ByteLit(u8),
    BoolLit(bool),
    Variant {
        enum_name: Option<String>,
        enum_type_args: Vec<TypeExpr>,
        variant: String,
        binding: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    IntLit(i128),
    ByteLit(u8),
    FloatLit(f64),
    BoolLit(bool),
    StrLit(String),
    UnitLit,
    Ident(String),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    Call {
        callee: String,
        type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    /// Generic type associated call: `Vec::<i64>::new()`, `Option::<i64>::Some(42)`,
    /// `Vec<i64>::new()`, `Vec::<i64>::convert::<bool>(x)`.
    AssocCall {
        type_name: String,
        type_args: Vec<TypeExpr>,
        member: String,
        method_type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    /// Generic unit enum variant: `Option::<i64>::None`, `Option<i64>::None`.
    EnumUnit {
        enum_name: String,
        type_args: Vec<TypeExpr>,
        variant: String,
    },
    MethodCall {
        receiver: Box<Expr>,
        method: String,
        type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    Field {
        base: Box<Expr>,
        field: String,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Slice {
        base: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
    },
    ArrayLit(Vec<Expr>),
    ArrayRepeat {
        elem: Box<Expr>,
        count: ArrayLen,
    },
    StructLit {
        name: String,
        type_args: Vec<TypeExpr>,
        fields: Vec<(String, Expr, Span)>,
    },
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Block(Block),
    Old(Box<Expr>),
    Forall {
        var: String,
        start: Box<Expr>,
        end: Box<Expr>,
        body: Box<Expr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Implies,
}

impl BinOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
            BinOp::Implies => "==>",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    Deref,
    Ref,
    RefMut,
}
