use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::mir::*;
use crate::span::{DiagStage, Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    Code,
    Requires,
    Ensures,
    LoopContract,
    AssertAssume,
}

impl EvalMode {
    fn is_spec(self) -> bool {
        self != EvalMode::Code
    }
}

#[derive(Debug, Clone)]
enum ConstVal {
    I64(i64),
    I32(i32),
    Usize(u64),
    U32(u32),
    U8(u8),
    F64(f64),
    Bool(bool),
}

#[derive(Debug, Clone)]
struct ActiveBorrow {
    target: LocalId,
    holder: LocalId,
    mutable: bool,
    scope_depth: usize,
    span: Span,
}

#[derive(Debug, Clone)]
struct FnSig {
    id: FnId,
    name: String,
    symbol: String,
    is_total: bool,
    is_test: bool,
    params: Vec<(String, bool, Ty, Span)>,
    ret_ty: Ty,
    span: Span,
}

pub fn check_and_lower(program: &Program) -> Result<MirProgram, Diagnostic> {
    let mut checker = TypeChecker::new();
    checker.run(program)
}

struct TypeChecker {
    consts: HashMap<String, ConstVal>,
    struct_ids: HashMap<String, StructId>,
    structs: Vec<MirStruct>,
    enum_ids: HashMap<String, EnumId>,
    enums: Vec<MirEnum>,
    extern_ids: HashMap<String, ExternFnId>,
    extern_fns: Vec<MirExternFn>,
    fn_ids: HashMap<String, FnId>,
    fn_sigs: Vec<FnSig>,
    next_check_id: CheckId,
}

impl TypeChecker {
    fn new() -> Self {
        Self {
            consts: HashMap::new(),
            struct_ids: HashMap::new(),
            structs: Vec::new(),
            enum_ids: HashMap::new(),
            enums: Vec::new(),
            extern_ids: HashMap::new(),
            extern_fns: Vec::new(),
            fn_ids: HashMap::new(),
            fn_sigs: Vec::new(),
            next_check_id: 0,
        }
    }

    fn alloc_check_id(&mut self) -> CheckId {
        let id = self.next_check_id;
        self.next_check_id += 1;
        id
    }

    fn run(&mut self, program: &Program) -> Result<MirProgram, Diagnostic> {
        // Pass 0: evaluate compile-time constants (needed for `[T; CONST]` array sizes)
        for item in &program.items {
            if let Item::Const(c) = item {
                if self.consts.contains_key(&c.name) {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(c.span),
                        format!("duplicate const definition '{}'", c.name),
                    ));
                }
                let ty = self.resolve_primitive_const_type(&c.ty)?;
                let val = self.eval_const_expr(&c.value, &ty)?;
                self.consts.insert(c.name.clone(), val);
            }
        }

        // Pass 1: register struct and enum names
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if !s.type_params.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(s.span),
                            format!("unmonomorphized generic struct '{}'", s.name),
                        ));
                    }
                    if self.struct_ids.contains_key(&s.name) || self.enum_ids.contains_key(&s.name)
                    {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(s.span),
                            format!("duplicate type definition '{}'", s.name),
                        ));
                    }
                    let id = self.structs.len();
                    self.struct_ids.insert(s.name.clone(), id);
                    self.structs.push(MirStruct {
                        name: s.name.clone(),
                        def_module: s.def_module.clone(),
                        fields: Vec::new(),
                        total_slots: 0,
                        span: s.span,
                    });
                }
                Item::Enum(e) => {
                    if !e.type_params.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(e.span),
                            format!("unmonomorphized generic enum '{}'", e.name),
                        ));
                    }
                    if self.struct_ids.contains_key(&e.name) || self.enum_ids.contains_key(&e.name)
                    {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(e.span),
                            format!("duplicate type definition '{}'", e.name),
                        ));
                    }
                    if e.variants.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(e.span),
                            format!("enum '{}' must have at least one variant", e.name),
                        ));
                    }
                    let id = self.enums.len();
                    self.enum_ids.insert(e.name.clone(), id);
                    self.enums.push(MirEnum {
                        name: e.name.clone(),
                        variants: Vec::new(),
                        total_slots: 1,
                        span: e.span,
                    });
                }
                _ => {}
            }
        }

        // Pass 1b: resolve struct field types & enum variant payloads
        let mut raw_fields: Vec<Vec<(bool, String, Ty, Span)>> =
            vec![Vec::new(); self.structs.len()];
        let mut raw_variants: Vec<Vec<(String, Option<Ty>, Span)>> =
            vec![Vec::new(); self.enums.len()];

        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    let sid = self.struct_ids[&s.name];
                    let mut seen = HashSet::new();
                    for f in &s.fields {
                        if !seen.insert(f.name.clone()) {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(f.span),
                                format!("duplicate field '{}' in struct '{}'", f.name, s.name),
                            ));
                        }
                        let fty = self.resolve_type(&f.ty)?;
                        raw_fields[sid].push((f.is_pub, f.name.clone(), fty, f.span));
                    }
                }
                Item::Enum(e) => {
                    let eid = self.enum_ids[&e.name];
                    let mut seen = HashSet::new();
                    for v in &e.variants {
                        if !seen.insert(v.name.clone()) {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(v.span),
                                format!("duplicate variant '{}' in enum '{}'", v.name, e.name),
                            ));
                        }
                        let pty = match &v.payload {
                            Some(t) => Some(self.resolve_type(t)?),
                            None => None,
                        };
                        raw_variants[eid].push((v.name.clone(), pty, v.span));
                    }
                }
                _ => {}
            }
        }

        // Compute layouts & detect recursive value containment across structs and enums
        let mut s_state = vec![0u8; self.structs.len()];
        let mut e_state = vec![0u8; self.enums.len()];
        for sid in 0..self.structs.len() {
            self.compute_struct_layout(
                sid,
                &raw_fields,
                &raw_variants,
                &mut s_state,
                &mut e_state,
            )?;
        }
        for eid in 0..self.enums.len() {
            self.compute_enum_layout(eid, &raw_fields, &raw_variants, &mut s_state, &mut e_state)?;
        }

        // Pass 2: collect all function, impl method, and extern "C" signatures
        let mut fn_items: Vec<(FnId, &FnDef)> = Vec::new();
        let mut extern_items: Vec<(ExternFnId, &ExternFnDecl)> = Vec::new();
        for item in &program.items {
            match item {
                Item::Function(f) => {
                    if !f.type_params.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(f.span),
                            format!("unmonomorphized generic function '{}'", f.name),
                        ));
                    }
                    let id = self.register_fn_sig(&f.name, f)?;
                    fn_items.push((id, f));
                }
                Item::Impl(imp) => {
                    if !imp.type_params.is_empty() || !imp.type_args.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(imp.span),
                            format!("unmonomorphized generic impl for '{}'", imp.target),
                        ));
                    }
                    if !self.struct_ids.contains_key(&imp.target)
                        && !self.enum_ids.contains_key(&imp.target)
                    {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(imp.span),
                            format!("impl target type '{}' is not defined", imp.target),
                        ));
                    }
                    for m in &imp.methods {
                        if !m.type_params.is_empty() {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(m.span),
                                format!(
                                    "unmonomorphized generic method '{}::{}'",
                                    imp.target, m.name
                                ),
                            ));
                        }
                        let qname = format!("{}::{}", imp.target, m.name);
                        let id = self.register_fn_sig(&qname, m)?;
                        fn_items.push((id, m));
                    }
                }
                Item::ExternBlock(eb) => {
                    if eb.abi != "C" {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(eb.span),
                            format!(
                                "unsupported extern ABI '{}' (only \"C\" is supported)",
                                eb.abi
                            ),
                        ));
                    }
                    for ext in &eb.fns {
                        let id = self.register_extern_sig(ext)?;
                        extern_items.push((id, ext));
                    }
                }
                _ => {}
            }
        }

        // Check extern "C" contracts with parameter indices matching `Local(0..params.len())`.
        for (eid, edecl) in extern_items {
            self.check_extern_contracts(eid, edecl)?;
        }

        // Pass 3: check every function body and contracts
        let mut mir_fns = Vec::with_capacity(fn_items.len());
        let mut main_fn = None;
        let mut test_fns = Vec::new();

        for (fid, fdef) in fn_items {
            let sig = self.fn_sigs[fid].clone();
            if sig.name == "main" {
                if !sig.params.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(sig.span),
                        "main function must take no parameters",
                    ));
                }
                if sig.ret_ty != Ty::Unit && sig.ret_ty != Ty::I64 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(sig.span),
                        "main function must return () or i64",
                    ));
                }
                main_fn = Some(fid);
            }
            if sig.is_test {
                if !sig.params.is_empty() || sig.ret_ty != Ty::Unit {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(sig.span),
                        format!(
                            "#[test] function '{}' must take no parameters and return ()",
                            sig.name
                        ),
                    ));
                }
                test_fns.push(fid);
            }
            let mir_fn = self.check_fn(&sig, fdef)?;
            mir_fns.push(mir_fn);
        }

        // Pass 4: enforce #[total] termination soundness across the whole call graph
        // (reject non-#[total] callees, require matching `decreases` on all recursive SCCs).
        check_total_call_graph(&mir_fns)?;

        Ok(MirProgram {
            structs: self.structs.clone(),
            enums: self.enums.clone(),
            extern_fns: self.extern_fns.clone(),
            functions: mir_fns,
            main_fn,
            test_fns,
            next_check_id: self.next_check_id,
        })
    }

    fn resolve_primitive_const_type(&self, ty: &TypeExpr) -> Result<Ty, Diagnostic> {
        match &ty.kind {
            TypeExprKind::Named(n) if n == "i64" => Ok(Ty::I64),
            TypeExprKind::Named(n) if n == "i32" => Ok(Ty::I32),
            TypeExprKind::Named(n) if n == "usize" => Ok(Ty::Usize),
            TypeExprKind::Named(n) if n == "u32" => Ok(Ty::U32),
            TypeExprKind::Named(n) if n == "u8" => Ok(Ty::U8),
            TypeExprKind::Named(n) if n == "f64" => Ok(Ty::F64),
            TypeExprKind::Named(n) if n == "bool" => Ok(Ty::Bool),
            _ => Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(ty.span),
                "const items must have type i64, i32, usize, u32, u8, f64, or bool",
            )),
        }
    }

    fn eval_const_expr(&self, expr: &Expr, expected: &Ty) -> Result<ConstVal, Diagnostic> {
        match (&expr.kind, expected) {
            (ExprKind::IntLit(v), Ty::I64) => i64::try_from(*v).map(ConstVal::I64).map_err(|_| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(expr.span),
                    "i64 const out of range",
                )
            }),
            (ExprKind::IntLit(v), Ty::I32) => i32::try_from(*v).map(ConstVal::I32).map_err(|_| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(expr.span),
                    "i32 const out of range",
                )
            }),
            (ExprKind::IntLit(v), Ty::Usize) => {
                u64::try_from(*v).map(ConstVal::Usize).map_err(|_| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "usize const out of range",
                    )
                })
            }
            (ExprKind::IntLit(v), Ty::U32) => u32::try_from(*v).map(ConstVal::U32).map_err(|_| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(expr.span),
                    "u32 const out of range",
                )
            }),
            (ExprKind::IntLit(v), Ty::U8) => u8::try_from(*v).map(ConstVal::U8).map_err(|_| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(expr.span),
                    "u8 const out of range",
                )
            }),
            (ExprKind::ByteLit(b), Ty::U8) => Ok(ConstVal::U8(*b)),
            (ExprKind::FloatLit(v), Ty::F64) => Ok(ConstVal::F64(*v)),
            (ExprKind::BoolLit(b), Ty::Bool) => Ok(ConstVal::Bool(*b)),
            (ExprKind::Ident(name), _) => {
                let cv = self.consts.get(name).ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("unknown constant '{name}' in const expression"),
                    )
                })?;
                let matches = matches!(
                    (cv, expected),
                    (ConstVal::I64(_), Ty::I64)
                        | (ConstVal::I32(_), Ty::I32)
                        | (ConstVal::Usize(_), Ty::Usize)
                        | (ConstVal::U32(_), Ty::U32)
                        | (ConstVal::U8(_), Ty::U8)
                        | (ConstVal::F64(_), Ty::F64)
                        | (ConstVal::Bool(_), Ty::Bool)
                );
                if !matches {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("constant '{name}' type mismatch"),
                    ));
                }
                Ok(cv.clone())
            }
            (
                ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: inner,
                },
                Ty::I64,
            ) => {
                if let ExprKind::IntLit(v) = inner.kind
                    && let Ok(iv) = i64::try_from(-v)
                {
                    return Ok(ConstVal::I64(iv));
                }
                if let ConstVal::I64(v) = self.eval_const_expr(inner, &Ty::I64)? {
                    v.checked_neg().map(ConstVal::I64).ok_or_else(|| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            "overflowing i64 const negation",
                        )
                    })
                } else {
                    unreachable!()
                }
            }
            (
                ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: inner,
                },
                Ty::I32,
            ) => {
                if let ExprKind::IntLit(v) = inner.kind
                    && let Ok(iv) = i32::try_from(-v)
                {
                    return Ok(ConstVal::I32(iv));
                }
                if let ConstVal::I32(v) = self.eval_const_expr(inner, &Ty::I32)? {
                    v.checked_neg().map(ConstVal::I32).ok_or_else(|| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            "overflowing i32 const negation",
                        )
                    })
                } else {
                    unreachable!()
                }
            }
            (
                ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: inner,
                },
                Ty::F64,
            ) => {
                if let ConstVal::F64(v) = self.eval_const_expr(inner, &Ty::F64)? {
                    Ok(ConstVal::F64(-v))
                } else {
                    unreachable!()
                }
            }
            (
                ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: inner,
                },
                Ty::Bool,
            ) => {
                if let ConstVal::Bool(b) = self.eval_const_expr(inner, &Ty::Bool)? {
                    Ok(ConstVal::Bool(!b))
                } else {
                    unreachable!()
                }
            }
            (ExprKind::Binary { op, lhs, rhs }, Ty::I64) => {
                let ConstVal::I64(a) = self.eval_const_expr(lhs, &Ty::I64)? else {
                    unreachable!()
                };
                let ConstVal::I64(b) = self.eval_const_expr(rhs, &Ty::I64)? else {
                    unreachable!()
                };
                let r = match op {
                    BinOp::Add => a.checked_add(b),
                    BinOp::Sub => a.checked_sub(b),
                    BinOp::Mul => a.checked_mul(b),
                    BinOp::Div if b != 0 => a.checked_div(b),
                    BinOp::Rem if b != 0 => a.checked_rem(b),
                    _ => None,
                }
                .ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "invalid or overflowing i64 const expression",
                    )
                })?;
                Ok(ConstVal::I64(r))
            }
            (ExprKind::Binary { op, lhs, rhs }, Ty::I32) => {
                let ConstVal::I32(a) = self.eval_const_expr(lhs, &Ty::I32)? else {
                    unreachable!()
                };
                let ConstVal::I32(b) = self.eval_const_expr(rhs, &Ty::I32)? else {
                    unreachable!()
                };
                let r = match op {
                    BinOp::Add => a.checked_add(b),
                    BinOp::Sub => a.checked_sub(b),
                    BinOp::Mul => a.checked_mul(b),
                    BinOp::Div if b != 0 => a.checked_div(b),
                    BinOp::Rem if b != 0 => a.checked_rem(b),
                    _ => None,
                }
                .ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "invalid or overflowing i32 const expression",
                    )
                })?;
                Ok(ConstVal::I32(r))
            }
            (ExprKind::Binary { op, lhs, rhs }, Ty::U32) => {
                let ConstVal::U32(a) = self.eval_const_expr(lhs, &Ty::U32)? else {
                    unreachable!()
                };
                let ConstVal::U32(b) = self.eval_const_expr(rhs, &Ty::U32)? else {
                    unreachable!()
                };
                let r = match op {
                    BinOp::Add => a.checked_add(b),
                    BinOp::Sub => a.checked_sub(b),
                    BinOp::Mul => a.checked_mul(b),
                    BinOp::Div if b != 0 => a.checked_div(b),
                    BinOp::Rem if b != 0 => a.checked_rem(b),
                    _ => None,
                }
                .ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "invalid or overflowing u32 const expression",
                    )
                })?;
                Ok(ConstVal::U32(r))
            }
            (ExprKind::Binary { op, lhs, rhs }, Ty::U8) => {
                let ConstVal::U8(a) = self.eval_const_expr(lhs, &Ty::U8)? else {
                    unreachable!()
                };
                let ConstVal::U8(b) = self.eval_const_expr(rhs, &Ty::U8)? else {
                    unreachable!()
                };
                let r = match op {
                    BinOp::Add => a.checked_add(b),
                    BinOp::Sub => a.checked_sub(b),
                    BinOp::Mul => a.checked_mul(b),
                    BinOp::Div if b != 0 => a.checked_div(b),
                    BinOp::Rem if b != 0 => a.checked_rem(b),
                    _ => None,
                }
                .ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "invalid or overflowing u8 const expression",
                    )
                })?;
                Ok(ConstVal::U8(r))
            }
            (ExprKind::Binary { op, lhs, rhs }, Ty::F64) => {
                let ConstVal::F64(a) = self.eval_const_expr(lhs, &Ty::F64)? else {
                    unreachable!()
                };
                let ConstVal::F64(b) = self.eval_const_expr(rhs, &Ty::F64)? else {
                    unreachable!()
                };
                let r = match op {
                    BinOp::Add => a + b,
                    BinOp::Sub => a - b,
                    BinOp::Mul => a * b,
                    BinOp::Div => a / b,
                    _ => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            "unsupported f64 const operator",
                        ));
                    }
                };
                Ok(ConstVal::F64(r))
            }
            (ExprKind::Binary { op, lhs, rhs }, Ty::Bool) => {
                let ConstVal::Bool(a) = self.eval_const_expr(lhs, &Ty::Bool)? else {
                    unreachable!()
                };
                let ConstVal::Bool(b) = self.eval_const_expr(rhs, &Ty::Bool)? else {
                    unreachable!()
                };
                let r = match op {
                    BinOp::And => a && b,
                    BinOp::Or => a || b,
                    BinOp::Eq => a == b,
                    BinOp::Ne => a != b,
                    _ => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            "unsupported bool const operator",
                        ));
                    }
                };
                Ok(ConstVal::Bool(r))
            }
            (ExprKind::Binary { op, lhs, rhs }, Ty::Usize) => {
                let ConstVal::Usize(a) = self.eval_const_expr(lhs, &Ty::Usize)? else {
                    unreachable!()
                };
                let ConstVal::Usize(b) = self.eval_const_expr(rhs, &Ty::Usize)? else {
                    unreachable!()
                };
                let r = match op {
                    BinOp::Add => a.checked_add(b),
                    BinOp::Sub => a.checked_sub(b),
                    BinOp::Mul => a.checked_mul(b),
                    BinOp::Div if b != 0 => a.checked_div(b),
                    BinOp::Rem if b != 0 => a.checked_rem(b),
                    _ => None,
                }
                .ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "invalid or overflowing usize const expression",
                    )
                })?;
                Ok(ConstVal::Usize(r))
            }
            _ => Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(expr.span),
                "unsupported constant initializer expression",
            )),
        }
    }

    fn resolve_array_len(&self, alen: &ArrayLen, span: Span) -> Result<usize, Diagnostic> {
        match alen {
            ArrayLen::Lit(n) => {
                if *n == 0 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "zero-length arrays are not supported",
                    ));
                }
                Ok(*n)
            }
            ArrayLen::Const(name) => match self.consts.get(name) {
                Some(ConstVal::Usize(v)) if *v > 0 => usize::try_from(*v).map_err(|_| {
                    Diagnostic::new(DiagStage::TypeCheck, Some(span), "array length too large")
                }),
                Some(ConstVal::U32(v)) if *v > 0 => Ok(*v as usize),
                Some(ConstVal::U8(v)) if *v > 0 => Ok(*v as usize),
                Some(ConstVal::I64(v)) if *v > 0 => usize::try_from(*v).map_err(|_| {
                    Diagnostic::new(DiagStage::TypeCheck, Some(span), "array length too large")
                }),
                Some(ConstVal::I32(v)) if *v > 0 => Ok(*v as usize),
                Some(_) => Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("constant '{name}' must be a positive integer for array length"),
                )),
                None => Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("unknown constant '{name}' in array length"),
                )),
            },
        }
    }

    fn compute_struct_layout(
        &mut self,
        sid: StructId,
        raw_fields: &[Vec<(bool, String, Ty, Span)>],
        raw_variants: &[Vec<(String, Option<Ty>, Span)>],
        s_state: &mut [u8],
        e_state: &mut [u8],
    ) -> Result<(), Diagnostic> {
        if s_state[sid] == 2 {
            return Ok(());
        }
        if s_state[sid] == 1 {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(self.structs[sid].span),
                format!(
                    "recursive struct '{}' has infinite size",
                    self.structs[sid].name
                ),
            ));
        }
        s_state[sid] = 1;

        for (_, _, fty, _) in &raw_fields[sid] {
            self.visit_embedded_types(fty, raw_fields, raw_variants, s_state, e_state)?;
        }

        let mut offset = 0usize;
        let mut fields = Vec::new();
        for (is_pub, fname, fty, _) in &raw_fields[sid] {
            let slots = fty.slots(&self.structs, &self.enums);
            fields.push(MirField {
                is_pub: *is_pub,
                name: fname.clone(),
                ty: fty.clone(),
                slot_offset: offset,
            });
            offset += slots;
        }
        self.structs[sid].fields = fields;
        self.structs[sid].total_slots = offset;
        s_state[sid] = 2;
        Ok(())
    }

    fn compute_enum_layout(
        &mut self,
        eid: EnumId,
        raw_fields: &[Vec<(bool, String, Ty, Span)>],
        raw_variants: &[Vec<(String, Option<Ty>, Span)>],
        s_state: &mut [u8],
        e_state: &mut [u8],
    ) -> Result<(), Diagnostic> {
        if e_state[eid] == 2 {
            return Ok(());
        }
        if e_state[eid] == 1 {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(self.enums[eid].span),
                format!(
                    "recursive enum '{}' has infinite size",
                    self.enums[eid].name
                ),
            ));
        }
        e_state[eid] = 1;

        for (_, opt_pty, _) in &raw_variants[eid] {
            if let Some(pty) = opt_pty {
                self.visit_embedded_types(pty, raw_fields, raw_variants, s_state, e_state)?;
            }
        }

        let mut max_payload = 0usize;
        let mut variants = Vec::new();
        for (tag, (vname, opt_pty, _)) in raw_variants[eid].iter().enumerate() {
            if let Some(pty) = opt_pty {
                max_payload = max_payload.max(pty.slots(&self.structs, &self.enums));
            }
            variants.push(MirVariant {
                name: vname.clone(),
                tag,
                payload: opt_pty.clone(),
            });
        }
        self.enums[eid].variants = variants;
        self.enums[eid].total_slots = 1 + max_payload;
        e_state[eid] = 2;
        Ok(())
    }

    fn visit_embedded_types(
        &mut self,
        ty: &Ty,
        raw_fields: &[Vec<(bool, String, Ty, Span)>],
        raw_variants: &[Vec<(String, Option<Ty>, Span)>],
        s_state: &mut [u8],
        e_state: &mut [u8],
    ) -> Result<(), Diagnostic> {
        match ty {
            Ty::Struct(inner_id) => {
                self.compute_struct_layout(*inner_id, raw_fields, raw_variants, s_state, e_state)
            }
            Ty::Enum(inner_id) => {
                self.compute_enum_layout(*inner_id, raw_fields, raw_variants, s_state, e_state)
            }
            Ty::Array(elem, _) => {
                self.visit_embedded_types(elem, raw_fields, raw_variants, s_state, e_state)
            }
            _ => Ok(()),
        }
    }

    fn register_fn_sig(&mut self, full_name: &str, f: &FnDef) -> Result<FnId, Diagnostic> {
        if self.fn_ids.contains_key(full_name) || self.extern_ids.contains_key(full_name) {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(f.span),
                format!("duplicate function definition '{full_name}'"),
            ));
        }
        let mut params = Vec::with_capacity(f.params.len());
        let mut seen = HashSet::new();
        for p in &f.params {
            if !seen.insert(p.name.clone()) {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(p.span),
                    format!("duplicate parameter '{}' in function '{full_name}'", p.name),
                ));
            }
            let pty = self.resolve_type(&p.ty)?;
            params.push((p.name.clone(), p.mutable, pty, p.span));
        }
        let ret_ty = match &f.ret_ty {
            Some(t) => self.resolve_type(t)?,
            None => Ty::Unit,
        };
        let id = self.fn_sigs.len();
        let symbol = format!("rt_fn_{}", full_name.replace("::", "__"));
        self.fn_ids.insert(full_name.to_string(), id);
        self.fn_sigs.push(FnSig {
            id,
            name: full_name.to_string(),
            symbol,
            is_total: f.is_total,
            is_test: f.is_test,
            params,
            ret_ty,
            span: f.span,
        });
        Ok(id)
    }

    fn register_extern_sig(&mut self, f: &ExternFnDecl) -> Result<ExternFnId, Diagnostic> {
        if self.extern_ids.contains_key(&f.name) || self.fn_ids.contains_key(&f.name) {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(f.span),
                format!("duplicate extern function definition '{}'", f.name),
            ));
        }
        if !f.contracts.decreases.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(f.span),
                format!(
                    "extern \"C\" function '{}' cannot specify a 'decreases' clause",
                    f.name
                ),
            ));
        }
        let mut params = Vec::with_capacity(f.params.len());
        let mut seen = HashSet::new();
        for p in &f.params {
            if !seen.insert(p.name.clone()) {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(p.span),
                    format!(
                        "duplicate parameter '{}' in extern function '{}'",
                        p.name, f.name
                    ),
                ));
            }
            let pty = self.resolve_type(&p.ty)?;
            if CArgKind::from_ty(&pty).is_none() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(p.span),
                    format!(
                        "unsupported extern \"C\" parameter type {} (use scalar, &T, &mut T, or HeapPtr<T>; pass str as str_ptr(s) and len(s))",
                        pty.display(&self.structs, &self.enums)
                    ),
                ));
            }
            params.push((p.name.clone(), pty));
        }
        let ret_ty = match &f.ret_ty {
            Some(t) => self.resolve_type(t)?,
            None => Ty::Unit,
        };
        if CRetKind::from_ty(&ret_ty).is_none() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(f.span),
                format!(
                    "unsupported extern \"C\" return type {}",
                    ret_ty.display(&self.structs, &self.enums)
                ),
            ));
        }
        let id = self.extern_fns.len();
        self.extern_ids.insert(f.name.clone(), id);
        self.extern_fns.push(MirExternFn {
            id,
            name: f.name.clone(),
            c_symbol: f.link_name.clone(),
            params,
            ret_ty,
            requires: Vec::new(),
            ensures: Vec::new(),
            span: f.span,
        });
        Ok(id)
    }

    fn ty_may_contain_borrow(&self, ty: &Ty) -> bool {
        let mut seen_structs = HashSet::new();
        let mut seen_enums = HashSet::new();
        self.ty_may_contain_borrow_inner(ty, &mut seen_structs, &mut seen_enums)
    }

    fn ty_may_contain_borrow_inner(
        &self,
        ty: &Ty,
        seen_structs: &mut HashSet<StructId>,
        seen_enums: &mut HashSet<EnumId>,
    ) -> bool {
        match ty {
            Ty::Ref { .. } | Ty::SliceRef { .. } | Ty::Str => true,
            Ty::Array(elem, _) => self.ty_may_contain_borrow_inner(elem, seen_structs, seen_enums),
            Ty::Struct(sid) => {
                if !seen_structs.insert(*sid) {
                    return false;
                }
                self.structs[*sid]
                    .fields
                    .iter()
                    .any(|f| self.ty_may_contain_borrow_inner(&f.ty, seen_structs, seen_enums))
            }
            Ty::Enum(eid) => {
                if !seen_enums.insert(*eid) {
                    return false;
                }
                self.enums[*eid].variants.iter().any(|v| {
                    v.payload.as_ref().is_some_and(|p| {
                        self.ty_may_contain_borrow_inner(p, seen_structs, seen_enums)
                    })
                })
            }
            _ => false,
        }
    }

    fn check_extern_contracts(
        &mut self,
        eid: ExternFnId,
        edecl: &ExternFnDecl,
    ) -> Result<(), Diagnostic> {
        if edecl.contracts.requires.is_empty() && edecl.contracts.ensures.is_empty() {
            return Ok(());
        }
        let params = self.extern_fns[eid].params.clone();
        let ret_ty = self.extern_fns[eid].ret_ty.clone();
        let name = self.extern_fns[eid].name.clone();
        let def_module = name
            .rsplit_once("::")
            .map(|(m, _)| m.to_string())
            .unwrap_or_default();
        let mut fn_ctx = FnChecker {
            tc: self,
            cur_fn_id: usize::MAX,
            cur_fn_name: name,
            cur_def_module: def_module,
            is_total: false,
            has_fn_decreases: false,
            ret_ty,
            locals: Vec::new(),
            local_decl_depths: Vec::new(),
            scopes: vec![HashMap::new()],
            local_origins: HashMap::new(),
            active_borrows: Vec::new(),
            outer_live: HashSet::new(),
            in_unsafe: false,
            loop_depth: 0,
            found_self_recursion: false,
        };
        for (pname, pty) in params {
            fn_ctx.declare_local(&pname, pty, false, edecl.span);
        }
        let mut requires = Vec::new();
        for c in &edecl.contracts.requires {
            let expr = fn_ctx.check_expr(&c.expr, Some(&Ty::Bool), EvalMode::Requires)?;
            fn_ctx.expect_ty(&expr.ty, &Ty::Bool, c.span, "requires clause must be bool")?;
            requires.push(MirContract { expr, span: c.span });
        }
        let mut ensures = Vec::new();
        for c in &edecl.contracts.ensures {
            let expr = fn_ctx.check_expr(&c.expr, Some(&Ty::Bool), EvalMode::Ensures)?;
            fn_ctx.expect_ty(&expr.ty, &Ty::Bool, c.span, "ensures clause must be bool")?;
            ensures.push(MirContract { expr, span: c.span });
        }
        self.extern_fns[eid].requires = requires;
        self.extern_fns[eid].ensures = ensures;
        Ok(())
    }

    fn resolve_type(&self, ty: &TypeExpr) -> Result<Ty, Diagnostic> {
        match &ty.kind {
            TypeExprKind::Unit => Ok(Ty::Unit),
            TypeExprKind::Named(name) => match name.as_str() {
                "i64" => Ok(Ty::I64),
                "i32" => Ok(Ty::I32),
                "usize" => Ok(Ty::Usize),
                "u32" => Ok(Ty::U32),
                "u8" => Ok(Ty::U8),
                "f64" => Ok(Ty::F64),
                "bool" => Ok(Ty::Bool),
                "str" => Ok(Ty::Str),
                _ => {
                    if let Some(&sid) = self.struct_ids.get(name) {
                        Ok(Ty::Struct(sid))
                    } else if let Some(&eid) = self.enum_ids.get(name) {
                        Ok(Ty::Enum(eid))
                    } else {
                        Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(ty.span),
                            format!("unknown type '{name}'"),
                        ))
                    }
                }
            },
            TypeExprKind::Generic(name, args) => {
                if name == "HeapPtr" && args.len() == 1 {
                    let inner = self.resolve_type(&args[0])?;
                    Ok(Ty::HeapPtr(Box::new(inner)))
                } else if name == "HeapPtr" {
                    Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(ty.span),
                        format!("HeapPtr expects 1 type argument, found {}", args.len()),
                    ))
                } else {
                    Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(ty.span),
                        format!("unmonomorphized generic type '{name}'"),
                    ))
                }
            }
            TypeExprKind::Array(elem, alen) => {
                let len = self.resolve_array_len(alen, ty.span)?;
                let ety = self.resolve_type(elem)?;
                Ok(Ty::Array(Box::new(ety), len))
            }
            TypeExprKind::Ref { inner, mutable } => {
                let ity = self.resolve_type(inner)?;
                Ok(Ty::Ref {
                    inner: Box::new(ity),
                    mutable: *mutable,
                })
            }
            TypeExprKind::SliceRef { elem, mutable } => {
                let ety = self.resolve_type(elem)?;
                Ok(Ty::SliceRef {
                    elem: Box::new(ety),
                    mutable: *mutable,
                })
            }
        }
    }

    fn check_fn(&mut self, sig: &FnSig, fdef: &FnDef) -> Result<MirFn, Diagnostic> {
        let mut fn_ctx = FnChecker {
            tc: self,
            cur_fn_id: sig.id,
            cur_fn_name: sig.name.clone(),
            cur_def_module: fdef.def_module.clone(),
            is_total: sig.is_total,
            has_fn_decreases: !fdef.contracts.decreases.is_empty(),
            ret_ty: sig.ret_ty.clone(),
            locals: Vec::new(),
            local_decl_depths: Vec::new(),
            scopes: vec![HashMap::new()],
            local_origins: HashMap::new(),
            active_borrows: Vec::new(),
            outer_live: HashSet::new(),
            in_unsafe: false,
            loop_depth: 0,
            found_self_recursion: false,
        };

        let mut param_ids = Vec::with_capacity(sig.params.len());
        for (pname, pmut, pty, pspan) in &sig.params {
            let lid = fn_ctx.declare_local(pname, pty.clone(), *pmut, *pspan);
            if fn_ctx.tc.ty_may_contain_borrow(pty) {
                // Input reference/slice/str parameters (and structs/enums containing them)
                // outlive this frame and may be reborrowed or returned safely.
                fn_ctx.local_origins.insert(lid, Vec::new());
            }
            param_ids.push(lid);
        }

        let mut requires = Vec::new();
        for c in &fdef.contracts.requires {
            let expr = fn_ctx.check_expr(&c.expr, Some(&Ty::Bool), EvalMode::Requires)?;
            fn_ctx.expect_ty(&expr.ty, &Ty::Bool, c.span, "requires clause must be bool")?;
            requires.push(MirContract { expr, span: c.span });
        }

        let mut ensures = Vec::new();
        for c in &fdef.contracts.ensures {
            let expr = fn_ctx.check_expr(&c.expr, Some(&Ty::Bool), EvalMode::Ensures)?;
            fn_ctx.expect_ty(&expr.ty, &Ty::Bool, c.span, "ensures clause must be bool")?;
            ensures.push(MirContract { expr, span: c.span });
        }

        let mut decreases = Vec::new();
        for c in &fdef.contracts.decreases {
            let expr = fn_ctx.check_expr(&c.expr, Some(&Ty::I64), EvalMode::Requires)?;
            if !expr.ty.is_int() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(c.span),
                    format!(
                        "decreases measure must be an integer (i64 or usize), found {}",
                        expr.ty.display(&fn_ctx.tc.structs, &fn_ctx.tc.enums)
                    ),
                ));
            }
            decreases.push(MirContract { expr, span: c.span });
        }

        let (body, body_ty, always_returns) =
            fn_ctx.check_block(&fdef.body, Some(&sig.ret_ty), EvalMode::Code)?;
        if !always_returns {
            fn_ctx.expect_ty(
                &body_ty,
                &sig.ret_ty,
                fdef.body.span,
                &format!("mismatched return type in function '{}'", sig.name),
            )?;
            if fn_ctx.tc.ty_may_contain_borrow(&sig.ret_ty)
                && let Some(tail) = &body.tail
            {
                fn_ctx.check_no_dangling_return(tail, tail.span)?;
            }
        }

        if sig.is_total && fn_ctx.found_self_recursion && decreases.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(sig.span),
                format!(
                    "recursive #[total] function '{}' must specify a 'decreases {{ ... }}' termination measure",
                    sig.name
                ),
            ));
        }

        Ok(MirFn {
            id: sig.id,
            name: sig.name.clone(),
            symbol: sig.symbol.clone(),
            is_total: sig.is_total,
            is_test: sig.is_test,
            params: param_ids,
            ret_ty: sig.ret_ty.clone(),
            locals: fn_ctx.locals,
            requires,
            ensures,
            decreases,
            body,
            span: sig.span,
        })
    }
}

struct FnChecker<'a> {
    tc: &'a mut TypeChecker,
    cur_fn_id: FnId,
    cur_fn_name: String,
    cur_def_module: String,
    is_total: bool,
    has_fn_decreases: bool,
    ret_ty: Ty,
    locals: Vec<LocalDecl>,
    /// Declaration scope depth for each local, indexed by `LocalId`.
    local_decl_depths: Vec<usize>,
    scopes: Vec<HashMap<String, LocalId>>,
    /// For locals of ref/slice type, the set of stack-frame locals they may point into.
    /// An empty entry represents an external/parameter borrow that is safe to return.
    local_origins: HashMap<LocalId, Vec<LocalId>>,
    /// Lexical borrows bound via `let r = &x;`, `let w = Wrap { r: &x };`, `let v = s.as_str();`, etc.
    active_borrows: Vec<ActiveBorrow>,
    /// Identifier names referenced after the current block (for NLL last-use borrow release).
    outer_live: HashSet<String>,
    in_unsafe: bool,
    loop_depth: usize,
    found_self_recursion: bool,
}

impl<'a> FnChecker<'a> {
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        let depth = self.scopes.len();
        self.active_borrows.retain(|b| b.scope_depth < depth);
    }

    fn cur_scope_depth(&self) -> usize {
        self.scopes.len().saturating_sub(1)
    }

    fn release_dead_borrows(&mut self, live: &HashSet<String>) {
        self.active_borrows
            .retain(|b| live.contains(&self.locals[b.holder].name));
    }

    fn merge_branch_borrows(&mut self, base: &[ActiveBorrow], branches: Vec<Vec<ActiveBorrow>>) {
        let mut merged = base.to_vec();
        for branch in branches {
            for b in branch {
                let exists = merged.iter().any(|m| {
                    m.holder == b.holder && m.target == b.target && m.mutable == b.mutable
                });
                if !exists {
                    merged.push(b);
                }
            }
        }
        self.active_borrows = merged;
    }

    fn check_borrow_conflict(
        &self,
        target: LocalId,
        want_mut: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for b in &self.active_borrows {
            if b.target == target && (want_mut || b.mutable) {
                let target_name = &self.locals[target].name;
                let holder_name = &self.locals[b.holder].name;
                let req = if want_mut { "mutably" } else { "immutably" };
                let held = if b.mutable { "mutably" } else { "already" };
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot {req} borrow '{target_name}' while it is {held} borrowed by '{holder_name}'"
                    ),
                )
                .with_note(format!(
                    "active borrow '{holder_name}' declared at span {}..{}",
                    b.span.start, b.span.end
                )));
            }
        }
        Ok(())
    }

    fn check_assign_borrow_conflict(&self, place: &MirPlace, span: Span) -> Result<(), Diagnostic> {
        let Some(target) = Self::direct_root_local_of_place(place) else {
            return Ok(());
        };
        for b in &self.active_borrows {
            if b.target == target {
                let target_name = &self.locals[target].name;
                let holder_name = &self.locals[b.holder].name;
                let held = if b.mutable { "mutably" } else { "immutably" };
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot assign to '{target_name}' while it is {held} borrowed by '{holder_name}'"
                    ),
                )
                .with_note(format!(
                    "active borrow '{holder_name}' declared at span {}..{}",
                    b.span.start, b.span.end
                )));
            }
        }
        Ok(())
    }

    fn direct_root_local_of_place(place: &MirPlace) -> Option<LocalId> {
        Self::root_local_of_place(place)
    }

    fn direct_borrowed_local(expr: &MirExpr) -> Option<(LocalId, bool)> {
        match &expr.kind {
            MirExprKind::AddrOf { place, mutable } => {
                Self::root_local_of_place(place).map(|id| (id, *mutable))
            }
            MirExprKind::ArrayToSlice { place, mutable, .. } => {
                Self::root_local_of_place(place).map(|id| (id, *mutable))
            }
            MirExprKind::SubSlice { base, .. } => {
                let is_mut = matches!(expr.ty, Ty::SliceRef { mutable: true, .. });
                Self::direct_borrowed_local(base).map(|(id, _)| (id, is_mut))
            }
            _ => None,
        }
    }

    fn push_unique_borrow_pair(out: &mut Vec<(LocalId, bool)>, pair: (LocalId, bool)) {
        if !out.contains(&pair) {
            out.push(pair);
        }
    }

    fn collect_active_borrow_targets(&self, expr: &MirExpr, out: &mut Vec<(LocalId, bool)>) {
        match &expr.kind {
            MirExprKind::AddrOf { .. }
            | MirExprKind::ArrayToSlice { .. }
            | MirExprKind::SubSlice { .. } => {
                if let Some((id, is_mut)) = Self::direct_borrowed_local(expr) {
                    Self::push_unique_borrow_pair(out, (id, is_mut));
                    // Propagate through reborrows (e.g. `&mut *p` / `&mut *w.r`) so writes to
                    // the original root remain blocked while the derived borrow is live.
                    let mut idx = out.len().saturating_sub(1);
                    while idx < out.len() {
                        let (cur_id, cur_mut) = out[idx];
                        idx += 1;
                        for b in &self.active_borrows {
                            if b.holder == cur_id {
                                Self::push_unique_borrow_pair(out, (b.target, cur_mut));
                            }
                        }
                    }
                }
            }
            MirExprKind::Local(src_lid) => {
                for b in &self.active_borrows {
                    if b.holder == *src_lid {
                        Self::push_unique_borrow_pair(out, (b.target, b.mutable));
                    }
                }
            }
            MirExprKind::Field { base, .. } | MirExprKind::Deref(base) => {
                if self.tc.ty_may_contain_borrow(&expr.ty) {
                    self.collect_active_borrow_targets(base, out);
                }
            }
            MirExprKind::StructLit { fields, .. } => {
                for f in fields {
                    if self.tc.ty_may_contain_borrow(&f.ty) {
                        self.collect_active_borrow_targets(f, out);
                    }
                }
            }
            MirExprKind::EnumLit {
                payload: Some(p), ..
            } => {
                if self.tc.ty_may_contain_borrow(&p.ty) {
                    self.collect_active_borrow_targets(p, out);
                }
            }
            MirExprKind::ArrayLit(elems) => {
                for e in elems {
                    if self.tc.ty_may_contain_borrow(&e.ty) {
                        self.collect_active_borrow_targets(e, out);
                    }
                }
            }
            MirExprKind::ArrayRepeat { elem, .. } => {
                if self.tc.ty_may_contain_borrow(&elem.ty) {
                    self.collect_active_borrow_targets(elem, out);
                }
            }
            MirExprKind::Block(b) => {
                if let Some(tail) = &b.tail {
                    self.collect_active_borrow_targets(tail, out);
                }
            }
            MirExprKind::If {
                then_block,
                else_expr,
                ..
            } => {
                if let Some(tail) = &then_block.tail {
                    self.collect_active_borrow_targets(tail, out);
                }
                if let Some(eb) = else_expr {
                    self.collect_active_borrow_targets(eb, out);
                }
            }
            MirExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.collect_active_borrow_targets(&arm.body, out);
                }
            }
            MirExprKind::Call { args, .. } | MirExprKind::ExternCall { args, .. }
                if self.tc.ty_may_contain_borrow(&expr.ty) =>
            {
                for arg in args {
                    if self.tc.ty_may_contain_borrow(&arg.ty) {
                        if let MirExprKind::Local(src_lid) = arg.kind
                            && matches!(arg.ty, Ty::Ref { .. } | Ty::SliceRef { .. })
                        {
                            let is_mut = matches!(
                                arg.ty,
                                Ty::Ref { mutable: true, .. } | Ty::SliceRef { mutable: true, .. }
                            );
                            Self::push_unique_borrow_pair(out, (src_lid, is_mut));
                        }
                        self.collect_active_borrow_targets(arg, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn push_active_borrows(&mut self, holder: LocalId, targets: Vec<(LocalId, bool)>, span: Span) {
        let holder_depth = self.local_decl_depths[holder];
        for (target, mutable) in targets {
            let exists = self
                .active_borrows
                .iter()
                .any(|b| b.holder == holder && b.target == target && b.mutable == mutable);
            if !exists {
                self.active_borrows.push(ActiveBorrow {
                    target,
                    holder,
                    mutable,
                    scope_depth: holder_depth,
                    span,
                });
            }
        }
    }

    fn collect_ref_origins(&self, expr: &MirExpr, out: &mut Vec<LocalId>) {
        match &expr.kind {
            MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
                self.collect_place_ref_origins(place, out);
            }
            MirExprKind::SubSlice { base, .. } => {
                self.collect_ref_origins(base, out);
            }
            MirExprKind::Local(lid) => {
                if let Some(origins) = self.local_origins.get(lid) {
                    for &orig in origins {
                        if !out.contains(&orig) {
                            out.push(orig);
                        }
                    }
                } else if !self.tc.ty_may_contain_borrow(&self.locals[*lid].ty)
                    && !out.contains(lid)
                {
                    out.push(*lid);
                }
            }
            MirExprKind::Field { base, .. } | MirExprKind::Deref(base) => {
                if self.tc.ty_may_contain_borrow(&expr.ty) {
                    self.collect_ref_origins(base, out);
                }
            }
            MirExprKind::StructLit { fields, .. } => {
                for f in fields {
                    if self.tc.ty_may_contain_borrow(&f.ty) {
                        self.collect_ref_origins(f, out);
                    }
                }
            }
            MirExprKind::EnumLit {
                payload: Some(p), ..
            } => {
                if self.tc.ty_may_contain_borrow(&p.ty) {
                    self.collect_ref_origins(p, out);
                }
            }
            MirExprKind::ArrayLit(elems) => {
                for e in elems {
                    if self.tc.ty_may_contain_borrow(&e.ty) {
                        self.collect_ref_origins(e, out);
                    }
                }
            }
            MirExprKind::ArrayRepeat { elem, .. } => {
                if self.tc.ty_may_contain_borrow(&elem.ty) {
                    self.collect_ref_origins(elem, out);
                }
            }
            MirExprKind::Block(b) => {
                if let Some(tail) = &b.tail {
                    self.collect_ref_origins(tail, out);
                }
            }
            MirExprKind::If {
                then_block,
                else_expr,
                ..
            } => {
                if let Some(tail) = &then_block.tail {
                    self.collect_ref_origins(tail, out);
                }
                if let Some(eb) = else_expr {
                    self.collect_ref_origins(eb, out);
                }
            }
            MirExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.collect_ref_origins(&arm.body, out);
                }
            }
            MirExprKind::Call { args, .. } | MirExprKind::ExternCall { args, .. }
                if self.tc.ty_may_contain_borrow(&expr.ty) =>
            {
                for arg in args {
                    if self.tc.ty_may_contain_borrow(&arg.ty) {
                        self.collect_ref_origins(arg, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_place_ref_origins(&self, place: &MirPlace, out: &mut Vec<LocalId>) {
        match &place.kind {
            MirPlaceKind::Local(lid) => {
                if self.tc.ty_may_contain_borrow(&self.locals[*lid].ty) {
                    if let Some(origins) = self.local_origins.get(lid) {
                        for &orig in origins {
                            if !out.contains(&orig) {
                                out.push(orig);
                            }
                        }
                    }
                } else if !out.contains(lid) {
                    out.push(*lid);
                }
            }
            MirPlaceKind::Field { base, .. } | MirPlaceKind::Index { base, .. } => {
                self.collect_place_ref_origins(base, out);
            }
            MirPlaceKind::Deref(inner) => {
                self.collect_ref_origins(inner, out);
            }
        }
    }

    fn check_no_dangling_return(&self, expr: &MirExpr, span: Span) -> Result<(), Diagnostic> {
        let mut origins = Vec::new();
        self.collect_ref_origins(expr, &mut origins);
        if let Some(&lid) = origins.first() {
            let name = &self.locals[lid].name;
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("cannot return reference to local variable '{name}' (dangling reference)"),
            ));
        }
        Ok(())
    }

    fn declare_local(&mut self, name: &str, ty: Ty, mutable: bool, span: Span) -> LocalId {
        let id = self.locals.len();
        self.locals.push(LocalDecl {
            id,
            name: name.to_string(),
            ty,
            mutable,
            span,
        });
        self.local_decl_depths.push(self.cur_scope_depth());
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_string(), id);
        }
        id
    }

    fn lookup_local(&self, name: &str) -> Option<LocalId> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.get(name) {
                return Some(id);
            }
        }
        None
    }

    fn expect_ty(
        &self,
        found: &Ty,
        expected: &Ty,
        span: Span,
        ctx: &str,
    ) -> Result<(), Diagnostic> {
        if found == expected {
            Ok(())
        } else {
            Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!(
                    "{ctx}: expected {}, found {}",
                    expected.display(&self.tc.structs, &self.tc.enums),
                    found.display(&self.tc.structs, &self.tc.enums)
                ),
            ))
        }
    }

    fn check_block(
        &mut self,
        block: &Block,
        expected: Option<&Ty>,
        mode: EvalMode,
    ) -> Result<(MirBlock, Ty, bool), Diagnostic> {
        self.push_scope();
        let prev_unsafe = self.in_unsafe;
        if block.is_unsafe {
            self.in_unsafe = true;
        }

        let mut stmts = Vec::with_capacity(block.stmts.len());
        let mut always_returns = false;
        let saved_outer = self.outer_live.clone();

        for (idx, stmt) in block.stmts.iter().enumerate() {
            if !mode.is_spec() && !self.active_borrows.is_empty() {
                let mut live = saved_outer.clone();
                collect_idents_stmt(stmt, &mut live);
                for rem in &block.stmts[idx + 1..] {
                    collect_idents_stmt(rem, &mut live);
                }
                if let Some(texpr) = &block.tail {
                    collect_idents_expr(texpr, &mut live);
                }
                self.release_dead_borrows(&live);
            }
            let mut next_outer = saved_outer.clone();
            for rem in &block.stmts[idx + 1..] {
                collect_idents_stmt(rem, &mut next_outer);
            }
            if let Some(texpr) = &block.tail {
                collect_idents_expr(texpr, &mut next_outer);
            }
            self.outer_live = next_outer;
            let (mstmt, returns) = self.check_stmt(stmt, mode)?;
            if returns {
                always_returns = true;
            }
            stmts.push(mstmt);
        }

        self.outer_live = saved_outer;
        let (tail, ty, tail_returns) = if let Some(texpr) = &block.tail {
            if !mode.is_spec() && !self.active_borrows.is_empty() {
                let mut live = self.outer_live.clone();
                collect_idents_expr(texpr, &mut live);
                self.release_dead_borrows(&live);
            }
            let me = self.check_expr(texpr, expected, mode)?;
            let ret = expr_always_returns(&me);
            let t = me.ty.clone();
            (Some(Box::new(me)), t, ret)
        } else {
            (None, Ty::Unit, false)
        };

        self.in_unsafe = prev_unsafe;
        self.pop_scope();

        Ok((
            MirBlock {
                stmts,
                tail,
                is_unsafe: block.is_unsafe,
                span: block.span,
            },
            ty,
            always_returns || tail_returns,
        ))
    }

    fn check_stmt(&mut self, stmt: &Stmt, mode: EvalMode) -> Result<(MirStmt, bool), Diagnostic> {
        match &stmt.kind {
            StmtKind::Let {
                name,
                mutable,
                ty,
                init,
            } => {
                let annotated = match ty {
                    Some(te) => Some(self.tc.resolve_type(te)?),
                    None => None,
                };
                let init_mir = self.check_expr(init, annotated.as_ref(), mode)?;
                if let Some(ref exp) = annotated {
                    self.expect_ty(
                        &init_mir.ty,
                        exp,
                        init.span,
                        &format!("type mismatch in 'let {name}'"),
                    )?;
                }
                let final_ty = annotated.unwrap_or_else(|| init_mir.ty.clone());
                let tracks_borrow = self.tc.ty_may_contain_borrow(&final_ty);
                let origins = if tracks_borrow {
                    let mut o = Vec::new();
                    self.collect_ref_origins(&init_mir, &mut o);
                    Some(o)
                } else {
                    None
                };
                let borrow_targets = if tracks_borrow && !mode.is_spec() {
                    let mut t = Vec::new();
                    self.collect_active_borrow_targets(&init_mir, &mut t);
                    t
                } else {
                    Vec::new()
                };
                let lid = self.declare_local(name, final_ty, *mutable, stmt.span);
                if let Some(o) = origins {
                    self.local_origins.insert(lid, o);
                }
                self.push_active_borrows(lid, borrow_targets, stmt.span);
                Ok((
                    MirStmt::Let {
                        local: lid,
                        init: init_mir,
                        span: stmt.span,
                    },
                    false,
                ))
            }
            StmtKind::Assign { target, op, value } => {
                let (place, is_mut) = self.check_place(target, mode)?;
                if !is_mut {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(target.span),
                        "cannot assign to immutable place (declare with 'let mut' or use '&mut')",
                    ));
                }
                if !mode.is_spec() {
                    self.check_assign_borrow_conflict(&place, stmt.span)?;
                }
                let val_mir = if let Some(bin_op) = op {
                    let is_float_op = place.ty.is_float()
                        && matches!(bin_op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div);
                    if !place.ty.is_int() && !is_float_op {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(stmt.span),
                            format!(
                                "compound assignment '{}=' requires numeric place, found {}",
                                bin_op.as_str(),
                                place.ty.display(&self.tc.structs, &self.tc.enums)
                            ),
                        ));
                    }
                    let rhs_mir = self.check_expr(value, Some(&place.ty), mode)?;
                    self.expect_ty(
                        &rhs_mir.ty,
                        &place.ty,
                        value.span,
                        "compound assignment type mismatch",
                    )?;
                    let lhs_read = self.place_to_expr(&place);
                    let div_check_id =
                        if !place.ty.is_float() && matches!(bin_op, BinOp::Div | BinOp::Rem) {
                            Some(self.tc.alloc_check_id())
                        } else {
                            None
                        };
                    MirExpr {
                        kind: MirExprKind::Binary {
                            op: *bin_op,
                            lhs: Box::new(lhs_read),
                            rhs: Box::new(rhs_mir),
                            div_check_id,
                            div_proved: place.ty.is_float(),
                        },
                        ty: place.ty.clone(),
                        span: stmt.span,
                    }
                } else {
                    let v = self.check_expr(value, Some(&place.ty), mode)?;
                    self.expect_ty(&v.ty, &place.ty, value.span, "assignment type mismatch")?;
                    v
                };
                if !mode.is_spec()
                    && let MirPlaceKind::Local(lid) = place.kind
                    && self.tc.ty_may_contain_borrow(&place.ty)
                {
                    let mut new_origins = Vec::new();
                    self.collect_ref_origins(&val_mir, &mut new_origins);
                    let entry = self.local_origins.entry(lid).or_default();
                    for o in new_origins {
                        if !entry.contains(&o) {
                            entry.push(o);
                        }
                    }
                    let mut new_targets = Vec::new();
                    self.collect_active_borrow_targets(&val_mir, &mut new_targets);
                    let holder_depth = self.local_decl_depths[lid];
                    if self.cur_scope_depth() == holder_depth {
                        self.active_borrows.retain(|b| b.holder != lid);
                    }
                    self.push_active_borrows(lid, new_targets, stmt.span);
                }
                Ok((
                    MirStmt::Assign {
                        place,
                        value: val_mir,
                        span: stmt.span,
                    },
                    false,
                ))
            }
            StmtKind::Return(opt_val) => {
                let expected = self.ret_ty.clone();
                let val_mir = if let Some(expr) = opt_val {
                    let me = self.check_expr(expr, Some(&expected), mode)?;
                    self.expect_ty(&me.ty, &expected, expr.span, "return value type mismatch")?;
                    if self.tc.ty_may_contain_borrow(&expected) {
                        self.check_no_dangling_return(&me, expr.span)?;
                    }
                    Some(me)
                } else {
                    self.expect_ty(&Ty::Unit, &expected, stmt.span, "missing return value")?;
                    None
                };
                Ok((
                    MirStmt::Return {
                        value: val_mir,
                        span: stmt.span,
                    },
                    true,
                ))
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(stmt.span),
                        "'break' is only valid inside a loop",
                    ));
                }
                Ok((MirStmt::Break { span: stmt.span }, false))
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(stmt.span),
                        "'continue' is only valid inside a loop",
                    ));
                }
                Ok((MirStmt::Continue { span: stmt.span }, false))
            }
            StmtKind::While {
                cond,
                invariants,
                decreases,
                body,
            } => {
                if self.is_total && decreases.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(stmt.span),
                        format!(
                            "while loop inside #[total] function '{}' must specify a 'decreases {{ ... }}' measure",
                            self.cur_fn_name
                        ),
                    ));
                }
                let cond_mir = self.check_expr(cond, Some(&Ty::Bool), mode)?;
                self.expect_ty(
                    &cond_mir.ty,
                    &Ty::Bool,
                    cond.span,
                    "while condition must be bool",
                )?;

                let mut mir_invs = Vec::new();
                for inv in invariants {
                    let e = self.check_expr(&inv.expr, Some(&Ty::Bool), EvalMode::LoopContract)?;
                    self.expect_ty(&e.ty, &Ty::Bool, inv.span, "loop invariant must be bool")?;
                    mir_invs.push(MirContract {
                        expr: e,
                        span: inv.span,
                    });
                }

                let mut mir_decs = Vec::new();
                for dec in decreases {
                    let e = self.check_expr(&dec.expr, Some(&Ty::I64), EvalMode::LoopContract)?;
                    if !e.ty.is_int() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(dec.span),
                            "loop decreases expression must be an integer (i64 or usize)",
                        ));
                    }
                    mir_decs.push(MirContract {
                        expr: e,
                        span: dec.span,
                    });
                }

                let saved_outer = self.outer_live.clone();
                if !mode.is_spec() {
                    let mut loop_live = saved_outer.clone();
                    collect_idents_expr(cond, &mut loop_live);
                    for inv in invariants {
                        collect_idents_expr(&inv.expr, &mut loop_live);
                    }
                    for dec in decreases {
                        collect_idents_expr(&dec.expr, &mut loop_live);
                    }
                    collect_idents_block(body, &mut loop_live);
                    self.outer_live = loop_live;
                }
                self.loop_depth += 1;
                let res = self.check_block(body, Some(&Ty::Unit), mode);
                self.loop_depth -= 1;
                self.outer_live = saved_outer;
                let (body_mir, body_ty, _) = res?;
                self.expect_ty(
                    &body_ty,
                    &Ty::Unit,
                    body.span,
                    "while body must evaluate to ()",
                )?;

                Ok((
                    MirStmt::While {
                        cond: cond_mir,
                        invariants: mir_invs,
                        decreases: mir_decs,
                        body: body_mir,
                        step: None,
                        span: stmt.span,
                    },
                    false,
                ))
            }
            StmtKind::For {
                var,
                start,
                end,
                invariants,
                body,
            } => {
                // Infer range integer type (prefer `usize`, matching array/slice indices)
                let (start_mir, end_mir) =
                    self.check_binary_pair(start, end, Some(&Ty::Usize), mode)?;
                if !start_mir.ty.is_int() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(start.span.merge(end.span)),
                        "for-loop range bounds must be integers (usize or i64)",
                    ));
                }
                let iter_ty = start_mir.ty.clone();

                self.push_scope();
                let start_lid = self.declare_local(
                    &format!("__for_start_{var}"),
                    iter_ty.clone(),
                    false,
                    start.span,
                );
                let end_lid = self.declare_local(
                    &format!("__for_end_{var}"),
                    iter_ty.clone(),
                    false,
                    end.span,
                );
                let var_lid = self.declare_local(var, iter_ty.clone(), true, stmt.span);

                let local_expr = |lid: LocalId, ty: &Ty, sp: Span| MirExpr {
                    kind: MirExprKind::Local(lid),
                    ty: ty.clone(),
                    span: sp,
                };
                let one_lit = if iter_ty.is_signed() {
                    MirExpr {
                        kind: MirExprKind::IntLit(1),
                        ty: iter_ty.clone(),
                        span: stmt.span,
                    }
                } else {
                    MirExpr {
                        kind: MirExprKind::UsizeLit(1),
                        ty: iter_ty.clone(),
                        span: stmt.span,
                    }
                };

                // Automatic built-in range invariant: `start <= var && var <= end`
                let auto_inv = MirContract {
                    expr: MirExpr {
                        kind: MirExprKind::Binary {
                            op: BinOp::And,
                            lhs: Box::new(MirExpr {
                                kind: MirExprKind::Binary {
                                    op: BinOp::Le,
                                    lhs: Box::new(local_expr(start_lid, &iter_ty, stmt.span)),
                                    rhs: Box::new(local_expr(var_lid, &iter_ty, stmt.span)),
                                    div_check_id: None,
                                    div_proved: true,
                                },
                                ty: Ty::Bool,
                                span: stmt.span,
                            }),
                            rhs: Box::new(MirExpr {
                                kind: MirExprKind::Binary {
                                    op: BinOp::Le,
                                    lhs: Box::new(local_expr(var_lid, &iter_ty, stmt.span)),
                                    rhs: Box::new(local_expr(end_lid, &iter_ty, stmt.span)),
                                    div_check_id: None,
                                    div_proved: true,
                                },
                                ty: Ty::Bool,
                                span: stmt.span,
                            }),
                            div_check_id: None,
                            div_proved: true,
                        },
                        ty: Ty::Bool,
                        span: stmt.span,
                    },
                    span: stmt.span,
                };

                let mut mir_invs = vec![auto_inv];
                for inv in invariants {
                    let e = self.check_expr(&inv.expr, Some(&Ty::Bool), EvalMode::LoopContract)?;
                    self.expect_ty(
                        &e.ty,
                        &Ty::Bool,
                        inv.span,
                        "for-loop invariant must be bool",
                    )?;
                    mir_invs.push(MirContract {
                        expr: e,
                        span: inv.span,
                    });
                }

                // Automatic termination measure: `end - var`
                let auto_dec = MirContract {
                    expr: MirExpr {
                        kind: MirExprKind::Binary {
                            op: BinOp::Sub,
                            lhs: Box::new(local_expr(end_lid, &iter_ty, stmt.span)),
                            rhs: Box::new(local_expr(var_lid, &iter_ty, stmt.span)),
                            div_check_id: None,
                            div_proved: true,
                        },
                        ty: iter_ty.clone(),
                        span: stmt.span,
                    },
                    span: stmt.span,
                };

                let saved_outer = self.outer_live.clone();
                if !mode.is_spec() {
                    let mut loop_live = saved_outer.clone();
                    collect_idents_expr(start, &mut loop_live);
                    collect_idents_expr(end, &mut loop_live);
                    for inv in invariants {
                        collect_idents_expr(&inv.expr, &mut loop_live);
                    }
                    collect_idents_block(body, &mut loop_live);
                    self.outer_live = loop_live;
                }
                self.loop_depth += 1;
                let res = self.check_block(body, Some(&Ty::Unit), mode);
                self.loop_depth -= 1;
                self.outer_live = saved_outer;
                let (body_mir, body_ty, _) = res?;
                self.expect_ty(
                    &body_ty,
                    &Ty::Unit,
                    body.span,
                    "for body must evaluate to ()",
                )?;
                self.pop_scope();

                // Step block: `var = var + 1;` (executed on both normal fallthrough AND `continue`)
                let step_block = MirBlock {
                    stmts: vec![MirStmt::Assign {
                        place: MirPlace {
                            kind: MirPlaceKind::Local(var_lid),
                            ty: iter_ty.clone(),
                            span: stmt.span,
                        },
                        value: MirExpr {
                            kind: MirExprKind::Binary {
                                op: BinOp::Add,
                                lhs: Box::new(local_expr(var_lid, &iter_ty, stmt.span)),
                                rhs: Box::new(one_lit),
                                div_check_id: None,
                                div_proved: true,
                            },
                            ty: iter_ty.clone(),
                            span: stmt.span,
                        },
                        span: stmt.span,
                    }],
                    tail: None,
                    is_unsafe: false,
                    span: stmt.span,
                };

                let cond_lt = MirExpr {
                    kind: MirExprKind::Binary {
                        op: BinOp::Lt,
                        lhs: Box::new(local_expr(var_lid, &iter_ty, stmt.span)),
                        rhs: Box::new(local_expr(end_lid, &iter_ty, stmt.span)),
                        div_check_id: None,
                        div_proved: true,
                    },
                    ty: Ty::Bool,
                    span: stmt.span,
                };

                let guard_lt = MirExpr {
                    kind: MirExprKind::Binary {
                        op: BinOp::Lt,
                        lhs: Box::new(local_expr(start_lid, &iter_ty, stmt.span)),
                        rhs: Box::new(local_expr(end_lid, &iter_ty, stmt.span)),
                        div_check_id: None,
                        div_proved: true,
                    },
                    ty: Ty::Bool,
                    span: stmt.span,
                };

                // Guard with `if __for_start < __for_end` so empty/inverted ranges skip cleanly
                let desugared_block = MirBlock {
                    stmts: vec![
                        MirStmt::Let {
                            local: start_lid,
                            init: start_mir,
                            span: start.span,
                        },
                        MirStmt::Let {
                            local: end_lid,
                            init: end_mir,
                            span: end.span,
                        },
                        MirStmt::Expr(MirExpr {
                            kind: MirExprKind::If {
                                cond: Box::new(guard_lt),
                                then_block: MirBlock {
                                    stmts: vec![
                                        MirStmt::Let {
                                            local: var_lid,
                                            init: local_expr(start_lid, &iter_ty, stmt.span),
                                            span: stmt.span,
                                        },
                                        MirStmt::While {
                                            cond: cond_lt,
                                            invariants: mir_invs,
                                            decreases: vec![auto_dec],
                                            body: body_mir,
                                            step: Some(step_block),
                                            span: stmt.span,
                                        },
                                    ],
                                    tail: None,
                                    is_unsafe: false,
                                    span: stmt.span,
                                },
                                else_expr: None,
                            },
                            ty: Ty::Unit,
                            span: stmt.span,
                        }),
                    ],
                    tail: None,
                    is_unsafe: false,
                    span: stmt.span,
                };

                Ok((
                    MirStmt::Expr(MirExpr {
                        kind: MirExprKind::Block(desugared_block),
                        ty: Ty::Unit,
                        span: stmt.span,
                    }),
                    false,
                ))
            }
            StmtKind::Assert(expr) => {
                let e = self.check_expr(expr, Some(&Ty::Bool), EvalMode::AssertAssume)?;
                self.expect_ty(&e.ty, &Ty::Bool, expr.span, "assert condition must be bool")?;
                Ok((
                    MirStmt::Assert {
                        cond: e,
                        span: stmt.span,
                    },
                    false,
                ))
            }
            StmtKind::Assume(expr) => {
                if !self.in_unsafe {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(stmt.span),
                        "'assume { ... }' is only allowed inside an 'unsafe { ... }' block",
                    ));
                }
                let e = self.check_expr(expr, Some(&Ty::Bool), EvalMode::AssertAssume)?;
                self.expect_ty(&e.ty, &Ty::Bool, expr.span, "assume condition must be bool")?;
                Ok((
                    MirStmt::Assume {
                        cond: e,
                        span: stmt.span,
                    },
                    false,
                ))
            }
            StmtKind::Expr(expr) => {
                let e = self.check_expr(expr, None, mode)?;
                let returns = expr_always_returns(&e);
                Ok((MirStmt::Expr(e), returns))
            }
        }
    }

    fn place_to_expr(&mut self, place: &MirPlace) -> MirExpr {
        match &place.kind {
            MirPlaceKind::Local(lid) => MirExpr {
                kind: MirExprKind::Local(*lid),
                ty: place.ty.clone(),
                span: place.span,
            },
            MirPlaceKind::Deref(e) => MirExpr {
                kind: MirExprKind::Deref(e.clone()),
                ty: place.ty.clone(),
                span: place.span,
            },
            MirPlaceKind::Field {
                base,
                field_idx,
                field_slot_offset,
            } => MirExpr {
                kind: MirExprKind::Field {
                    base: Box::new(self.place_to_expr(base)),
                    field_idx: *field_idx,
                    field_slot_offset: *field_slot_offset,
                },
                ty: place.ty.clone(),
                span: place.span,
            },
            MirPlaceKind::Index { base, index, .. } => {
                let cid = self.tc.alloc_check_id();
                MirExpr {
                    kind: MirExprKind::Index {
                        base: Box::new(self.place_to_expr(base)),
                        index: index.clone(),
                        check_id: cid,
                        bounds_proved: false,
                    },
                    ty: place.ty.clone(),
                    span: place.span,
                }
            }
        }
    }

    fn check_place(&mut self, expr: &Expr, mode: EvalMode) -> Result<(MirPlace, bool), Diagnostic> {
        match &expr.kind {
            ExprKind::Ident(name) => {
                let lid = self.lookup_local(name).ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("undefined variable '{name}'"),
                    )
                })?;
                let decl = &self.locals[lid];
                Ok((
                    MirPlace {
                        kind: MirPlaceKind::Local(lid),
                        ty: decl.ty.clone(),
                        span: expr.span,
                    },
                    decl.mutable,
                ))
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => {
                let ptr = self.check_expr(inner, None, mode)?;
                match ptr.ty.clone() {
                    Ty::Ref {
                        inner: ity,
                        mutable,
                    } => Ok((
                        MirPlace {
                            kind: MirPlaceKind::Deref(Box::new(ptr)),
                            ty: *ity,
                            span: expr.span,
                        },
                        mutable,
                    )),
                    other => Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!(
                            "cannot dereference non-reference type {}",
                            other.display(&self.tc.structs, &self.tc.enums)
                        ),
                    )),
                }
            }
            ExprKind::Field { base, field } => {
                let (base_place, base_mut) = self.check_place(base, mode)?;
                let (struct_id, eff_mut) = match &base_place.ty {
                    Ty::Struct(sid) => (*sid, base_mut),
                    Ty::Ref { inner, mutable } => match inner.as_ref() {
                        Ty::Struct(sid) => (*sid, *mutable),
                        _ => {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                "field access on reference to non-struct",
                            ));
                        }
                    },
                    other => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!(
                                "cannot access field '{field}' on type {}",
                                other.display(&self.tc.structs, &self.tc.enums)
                            ),
                        ));
                    }
                };
                let (fidx, foff, fty) = {
                    let st = &self.tc.structs[struct_id];
                    let pos = st
                        .fields
                        .iter()
                        .position(|f| f.name == *field)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!("struct '{}' has no field '{field}'", st.name),
                            )
                        })?;
                    (pos, st.fields[pos].slot_offset, st.fields[pos].ty.clone())
                };
                self.check_field_visibility(struct_id, fidx, expr.span)?;
                Ok((
                    MirPlace {
                        kind: MirPlaceKind::Field {
                            base: Box::new(base_place),
                            field_idx: fidx,
                            field_slot_offset: foff,
                        },
                        ty: fty,
                        span: expr.span,
                    },
                    eff_mut,
                ))
            }
            ExprKind::Index { base, index } => {
                let (base_place, base_mut) = self.check_place(base, mode)?;
                let (elem_ty, eff_mut) = match &base_place.ty {
                    Ty::Array(et, _) => (et.as_ref().clone(), base_mut),
                    Ty::SliceRef { elem, mutable } => (elem.as_ref().clone(), *mutable),
                    Ty::Ref { inner, mutable } => match inner.as_ref() {
                        Ty::Array(et, _) => (et.as_ref().clone(), *mutable),
                        _ => {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                "cannot index reference to non-array",
                            ));
                        }
                    },
                    other => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!(
                                "cannot index type {}",
                                other.display(&self.tc.structs, &self.tc.enums)
                            ),
                        ));
                    }
                };
                let idx_mir = self.check_expr(index, Some(&Ty::Usize), mode)?;
                self.expect_ty(
                    &idx_mir.ty,
                    &Ty::Usize,
                    index.span,
                    "index expression must have type usize",
                )?;
                let check_id = self.tc.alloc_check_id();
                Ok((
                    MirPlace {
                        kind: MirPlaceKind::Index {
                            base: Box::new(base_place),
                            index: Box::new(idx_mir),
                            check_id,
                            bounds_proved: false,
                        },
                        ty: elem_ty,
                        span: expr.span,
                    },
                    eff_mut,
                ))
            }
            _ => Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(expr.span),
                "expression is not an addressable place",
            )),
        }
    }

    fn resolve_enum_variant_path(&self, path: &str) -> Option<(EnumId, usize)> {
        let (enum_name, var_name) = path.rsplit_once("::")?;
        let &eid = self.tc.enum_ids.get(enum_name)?;
        let tag = self.tc.enums[eid]
            .variants
            .iter()
            .position(|v| v.name == var_name)?;
        Some((eid, tag))
    }

    fn check_expr(
        &mut self,
        expr: &Expr,
        expected: Option<&Ty>,
        mode: EvalMode,
    ) -> Result<MirExpr, Diagnostic> {
        match &expr.kind {
            ExprKind::IntLit(v) => match expected {
                Some(Ty::Usize) => {
                    let uv = u64::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!("integer literal {v} does not fit in usize"),
                        )
                    })?;
                    Ok(MirExpr {
                        kind: MirExprKind::UsizeLit(uv),
                        ty: Ty::Usize,
                        span: expr.span,
                    })
                }
                Some(Ty::U32) => {
                    let uv = u32::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!("integer literal {v} does not fit in u32"),
                        )
                    })?;
                    Ok(MirExpr {
                        kind: MirExprKind::UsizeLit(u64::from(uv)),
                        ty: Ty::U32,
                        span: expr.span,
                    })
                }
                Some(Ty::U8) => {
                    let uv = u8::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!("integer literal {v} does not fit in u8"),
                        )
                    })?;
                    Ok(MirExpr {
                        kind: MirExprKind::UsizeLit(u64::from(uv)),
                        ty: Ty::U8,
                        span: expr.span,
                    })
                }
                Some(Ty::I32) => {
                    let iv = i32::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!("integer literal {v} does not fit in i32"),
                        )
                    })?;
                    Ok(MirExpr {
                        kind: MirExprKind::IntLit(i64::from(iv)),
                        ty: Ty::I32,
                        span: expr.span,
                    })
                }
                _ => {
                    let iv = i64::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!("integer literal {v} does not fit in i64"),
                        )
                    })?;
                    Ok(MirExpr {
                        kind: MirExprKind::IntLit(iv),
                        ty: Ty::I64,
                        span: expr.span,
                    })
                }
            },
            ExprKind::ByteLit(b) => Ok(MirExpr {
                kind: MirExprKind::UsizeLit(u64::from(*b)),
                ty: Ty::U8,
                span: expr.span,
            }),
            ExprKind::FloatLit(v) => Ok(MirExpr {
                kind: MirExprKind::FloatLit(*v),
                ty: Ty::F64,
                span: expr.span,
            }),
            ExprKind::BoolLit(b) => Ok(MirExpr {
                kind: MirExprKind::BoolLit(*b),
                ty: Ty::Bool,
                span: expr.span,
            }),
            ExprKind::StrLit(s) => Ok(MirExpr {
                kind: MirExprKind::StrLit(s.clone()),
                ty: Ty::Str,
                span: expr.span,
            }),
            ExprKind::UnitLit => Ok(MirExpr {
                kind: MirExprKind::Unit,
                ty: Ty::Unit,
                span: expr.span,
            }),
            ExprKind::Ident(name) => {
                if name == "result" && mode == EvalMode::Ensures {
                    return Ok(MirExpr {
                        kind: MirExprKind::ResultVal,
                        ty: self.ret_ty.clone(),
                        span: expr.span,
                    });
                }
                if let Some(lid) = self.lookup_local(name) {
                    let ty = self.locals[lid].ty.clone();
                    return Ok(MirExpr {
                        kind: MirExprKind::Local(lid),
                        ty,
                        span: expr.span,
                    });
                }
                if let Some(cv) = self.tc.consts.get(name) {
                    return Ok(match cv {
                        ConstVal::I64(v) => MirExpr {
                            kind: MirExprKind::IntLit(*v),
                            ty: Ty::I64,
                            span: expr.span,
                        },
                        ConstVal::I32(v) => MirExpr {
                            kind: MirExprKind::IntLit(i64::from(*v)),
                            ty: Ty::I32,
                            span: expr.span,
                        },
                        ConstVal::Usize(v) => MirExpr {
                            kind: MirExprKind::UsizeLit(*v),
                            ty: Ty::Usize,
                            span: expr.span,
                        },
                        ConstVal::U32(v) => MirExpr {
                            kind: MirExprKind::UsizeLit(u64::from(*v)),
                            ty: Ty::U32,
                            span: expr.span,
                        },
                        ConstVal::U8(v) => MirExpr {
                            kind: MirExprKind::UsizeLit(u64::from(*v)),
                            ty: Ty::U8,
                            span: expr.span,
                        },
                        ConstVal::F64(v) => MirExpr {
                            kind: MirExprKind::FloatLit(*v),
                            ty: Ty::F64,
                            span: expr.span,
                        },
                        ConstVal::Bool(b) => MirExpr {
                            kind: MirExprKind::BoolLit(*b),
                            ty: Ty::Bool,
                            span: expr.span,
                        },
                    });
                }
                if let Some((eid, tag)) = self.resolve_enum_variant_path(name) {
                    let variant = &self.tc.enums[eid].variants[tag];
                    if variant.payload.is_some() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!(
                                "enum variant '{name}' requires a payload argument (call as '{name}(...)')"
                            ),
                        ));
                    }
                    return Ok(MirExpr {
                        kind: MirExprKind::EnumLit {
                            enum_id: eid,
                            tag,
                            payload: None,
                        },
                        ty: Ty::Enum(eid),
                        span: expr.span,
                    });
                }
                Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(expr.span),
                    format!("undefined variable or item '{name}'"),
                ))
            }
            ExprKind::Old(inner) => {
                if mode != EvalMode::Ensures {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "'old(...)' is only valid inside 'ensures { ... }' clauses",
                    ));
                }
                let me = self.check_expr(inner, expected, EvalMode::Requires)?;
                let ty = me.ty.clone();
                Ok(MirExpr {
                    kind: MirExprKind::Old(Box::new(me)),
                    ty,
                    span: expr.span,
                })
            }
            ExprKind::Forall {
                var,
                start,
                end,
                body,
            } => {
                if !mode.is_spec() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "'forall(...)' quantifiers are only valid in contracts, invariants, assert, and assume",
                    ));
                }
                let (s_mir, e_mir) = self.check_binary_pair(start, end, Some(&Ty::Usize), mode)?;
                if !s_mir.ty.is_int() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(start.span.merge(end.span)),
                        "forall range bounds must be integers",
                    ));
                }
                self.push_scope();
                let var_lid = self.declare_local(var, s_mir.ty.clone(), false, expr.span);
                let body_mir = self.check_expr(body, Some(&Ty::Bool), mode)?;
                self.expect_ty(
                    &body_mir.ty,
                    &Ty::Bool,
                    body.span,
                    "forall body must have type bool",
                )?;
                self.pop_scope();
                Ok(MirExpr {
                    kind: MirExprKind::Forall {
                        var: var_lid,
                        start: Box::new(s_mir),
                        end: Box::new(e_mir),
                        body: Box::new(body_mir),
                    },
                    ty: Ty::Bool,
                    span: expr.span,
                })
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    if let ExprKind::FloatLit(v) = inner.kind {
                        return Ok(MirExpr {
                            kind: MirExprKind::FloatLit(-v),
                            ty: Ty::F64,
                            span: expr.span,
                        });
                    }
                    if let ExprKind::IntLit(v) = inner.kind {
                        if expected == Some(&Ty::I32)
                            && let Ok(iv) = i32::try_from(-v)
                        {
                            return Ok(MirExpr {
                                kind: MirExprKind::IntLit(i64::from(iv)),
                                ty: Ty::I32,
                                span: expr.span,
                            });
                        }
                        if let Ok(iv) = i64::try_from(-v) {
                            return Ok(MirExpr {
                                kind: MirExprKind::IntLit(iv),
                                ty: Ty::I64,
                                span: expr.span,
                            });
                        }
                    }
                    let hint = expected
                        .filter(|t| matches!(t, Ty::I64 | Ty::I32 | Ty::F64))
                        .unwrap_or(&Ty::I64);
                    let me = self.check_expr(inner, Some(hint), mode)?;
                    if mode.is_spec() && me.ty == Ty::Usize {
                        // Specification arithmetic evaluates in mathematical Z, so negating a
                        // `usize` does not perform a truncating runtime cast to `i64`.
                        return Ok(MirExpr {
                            kind: MirExprKind::Unary {
                                op: MirUnaryOp::Neg,
                                expr: Box::new(me),
                            },
                            ty: Ty::I64,
                            span: expr.span,
                        });
                    }
                    if !matches!(me.ty, Ty::I64 | Ty::I32 | Ty::F64) {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(inner.span),
                            format!(
                                "unary '-' requires i64, i32, or f64, found {}",
                                me.ty.display(&self.tc.structs, &self.tc.enums)
                            ),
                        ));
                    }
                    let ty = me.ty.clone();
                    Ok(MirExpr {
                        kind: MirExprKind::Unary {
                            op: MirUnaryOp::Neg,
                            expr: Box::new(me),
                        },
                        ty,
                        span: expr.span,
                    })
                }
                UnaryOp::Not => {
                    let me = self.check_expr(inner, Some(&Ty::Bool), mode)?;
                    self.expect_ty(&me.ty, &Ty::Bool, inner.span, "unary '!' requires bool")?;
                    Ok(MirExpr {
                        kind: MirExprKind::Unary {
                            op: MirUnaryOp::Not,
                            expr: Box::new(me),
                        },
                        ty: Ty::Bool,
                        span: expr.span,
                    })
                }
                UnaryOp::Deref => {
                    let me = self.check_expr(inner, None, mode)?;
                    match me.ty.clone() {
                        Ty::Ref { inner: ity, .. } => Ok(MirExpr {
                            kind: MirExprKind::Deref(Box::new(me)),
                            ty: *ity,
                            span: expr.span,
                        }),
                        other => Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!(
                                "cannot dereference non-reference type {}",
                                other.display(&self.tc.structs, &self.tc.enums)
                            ),
                        )),
                    }
                }
                UnaryOp::Ref | UnaryOp::RefMut => {
                    let want_mut = *op == UnaryOp::RefMut;
                    if let ExprKind::Slice { base, start, end } = &inner.kind {
                        return self.check_subslice(
                            base,
                            start.as_deref(),
                            end.as_deref(),
                            want_mut,
                            expr.span,
                            mode,
                        );
                    }

                    let (place, place_mut) = self.check_place(inner, mode)?;
                    if want_mut && !place_mut {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            "cannot mutably borrow an immutable place",
                        ));
                    }
                    if !mode.is_spec()
                        && let Some(target) = Self::direct_root_local_of_place(&place)
                    {
                        self.check_borrow_conflict(target, want_mut, expr.span)?;
                    }

                    if let Some(Ty::SliceRef {
                        elem: exp_elem,
                        mutable: exp_mut,
                    }) = expected
                    {
                        if *exp_mut && !want_mut {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                "expected mutable slice '&mut [...]', found immutable borrow '&'",
                            ));
                        }
                        if let Ty::Array(arr_elem, arr_len) = &place.ty
                            && arr_elem == exp_elem
                        {
                            let len = *arr_len;
                            return Ok(MirExpr {
                                kind: MirExprKind::ArrayToSlice {
                                    place,
                                    len,
                                    mutable: *exp_mut,
                                },
                                ty: Ty::SliceRef {
                                    elem: exp_elem.clone(),
                                    mutable: *exp_mut,
                                },
                                span: expr.span,
                            });
                        }
                        if let Ty::SliceRef {
                            elem: s_elem,
                            mutable: s_mut,
                        } = &place.ty
                            && s_elem == exp_elem
                            && (!*exp_mut || *s_mut)
                        {
                            let base_e = self.check_expr(inner, None, mode)?;
                            return Ok(MirExpr {
                                kind: base_e.kind,
                                ty: Ty::SliceRef {
                                    elem: exp_elem.clone(),
                                    mutable: *exp_mut,
                                },
                                span: expr.span,
                            });
                        }
                    }

                    let inner_ty = place.ty.clone();
                    Ok(MirExpr {
                        kind: MirExprKind::AddrOf {
                            place,
                            mutable: want_mut,
                        },
                        ty: Ty::Ref {
                            inner: Box::new(inner_ty),
                            mutable: want_mut,
                        },
                        span: expr.span,
                    })
                }
            },
            ExprKind::Binary { op, lhs, rhs } => {
                if *op == BinOp::Implies && !mode.is_spec() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        "'==>' implication operator is only valid in contracts, assert, and assume",
                    ));
                }
                match op {
                    BinOp::And | BinOp::Or | BinOp::Implies => {
                        let l = self.check_expr(lhs, Some(&Ty::Bool), mode)?;
                        let r = self.check_expr(rhs, Some(&Ty::Bool), mode)?;
                        self.expect_ty(
                            &l.ty,
                            &Ty::Bool,
                            lhs.span,
                            "boolean operator requires bool",
                        )?;
                        self.expect_ty(
                            &r.ty,
                            &Ty::Bool,
                            rhs.span,
                            "boolean operator requires bool",
                        )?;
                        Ok(MirExpr {
                            kind: MirExprKind::Binary {
                                op: *op,
                                lhs: Box::new(l),
                                rhs: Box::new(r),
                                div_check_id: None,
                                div_proved: true,
                            },
                            ty: Ty::Bool,
                            span: expr.span,
                        })
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let (l, r) = self.check_binary_pair(lhs, rhs, None, mode)?;
                        let is_ord = !matches!(op, BinOp::Eq | BinOp::Ne);
                        if is_ord && !l.ty.is_numeric() {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!(
                                    "ordering comparison '{}' requires numeric operands, found {}",
                                    op.as_str(),
                                    l.ty.display(&self.tc.structs, &self.tc.enums)
                                ),
                            ));
                        }
                        if !is_ord
                            && !(l.ty.is_numeric()
                                || l.ty == Ty::Bool
                                || matches!(l.ty, Ty::HeapPtr(_)))
                        {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!(
                                    "equality comparison '{}' requires numeric, bool, or HeapPtr operands, found {}",
                                    op.as_str(),
                                    l.ty.display(&self.tc.structs, &self.tc.enums)
                                ),
                            ));
                        }
                        Ok(MirExpr {
                            kind: MirExprKind::Binary {
                                op: *op,
                                lhs: Box::new(l),
                                rhs: Box::new(r),
                                div_check_id: None,
                                div_proved: true,
                            },
                            ty: Ty::Bool,
                            span: expr.span,
                        })
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                        let hint = expected.filter(|t| t.is_numeric());
                        let (l, r) = self.check_binary_pair(lhs, rhs, hint, mode)?;
                        if !l.ty.is_numeric() {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!(
                                    "arithmetic operator '{}' requires numeric operands, found {}",
                                    op.as_str(),
                                    l.ty.display(&self.tc.structs, &self.tc.enums)
                                ),
                            ));
                        }
                        let ty = l.ty.clone();
                        let div_check_id = if !ty.is_float() && *op == BinOp::Div {
                            Some(self.tc.alloc_check_id())
                        } else {
                            None
                        };
                        Ok(MirExpr {
                            kind: MirExprKind::Binary {
                                op: *op,
                                lhs: Box::new(l),
                                rhs: Box::new(r),
                                div_check_id,
                                div_proved: ty.is_float(),
                            },
                            ty,
                            span: expr.span,
                        })
                    }
                    BinOp::Rem
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor
                    | BinOp::Shl
                    | BinOp::Shr => {
                        let hint = expected.filter(|t| t.is_int());
                        let (l, r) = self.check_binary_pair(lhs, rhs, hint, mode)?;
                        if !l.ty.is_int() {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!(
                                    "integer/bitwise operator '{}' requires integer operands, found {}",
                                    op.as_str(),
                                    l.ty.display(&self.tc.structs, &self.tc.enums)
                                ),
                            ));
                        }
                        let ty = l.ty.clone();
                        let div_check_id = if *op == BinOp::Rem {
                            Some(self.tc.alloc_check_id())
                        } else {
                            None
                        };
                        Ok(MirExpr {
                            kind: MirExprKind::Binary {
                                op: *op,
                                lhs: Box::new(l),
                                rhs: Box::new(r),
                                div_check_id,
                                div_proved: false,
                            },
                            ty,
                            span: expr.span,
                        })
                    }
                }
            }
            ExprKind::Cast { expr: inner, ty } => {
                let to = self.tc.resolve_type(ty)?;
                let me = self.check_expr(inner, None, mode)?;
                let valid = (me.ty.is_int() && to.is_int())
                    || (me.ty == Ty::Bool && (to.is_int() || to.is_float()))
                    || (me.ty.is_int() && to.is_float())
                    || (me.ty.is_float() && to.is_int())
                    || (me.ty.is_float() && to.is_float());
                if !valid {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!(
                            "unsupported cast from {} to {}",
                            me.ty.display(&self.tc.structs, &self.tc.enums),
                            to.display(&self.tc.structs, &self.tc.enums)
                        ),
                    ));
                }
                let from = me.ty.clone();
                Ok(MirExpr {
                    kind: MirExprKind::Cast {
                        expr: Box::new(me),
                        from,
                        to: to.clone(),
                    },
                    ty: to,
                    span: expr.span,
                })
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => self.check_call(callee, type_args, args, expr.span, mode),
            ExprKind::AssocCall {
                type_name,
                type_args,
                member,
                method_type_args,
                args,
            } => {
                if !type_args.is_empty() || !method_type_args.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("unmonomorphized generic associated call '{type_name}::{member}'"),
                    ));
                }
                let qname = format!("{type_name}::{member}");
                self.check_call(&qname, &[], args, expr.span, mode)
            }
            ExprKind::EnumUnit {
                enum_name,
                type_args,
                variant,
            } => {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("unmonomorphized generic enum variant '{enum_name}::{variant}'"),
                    ));
                }
                let qname = format!("{enum_name}::{variant}");
                let (eid, tag) = self.resolve_enum_variant_path(&qname).ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("unknown enum variant '{qname}'"),
                    )
                })?;
                if self.tc.enums[eid].variants[tag].payload.is_some() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!(
                            "enum variant '{qname}' requires a payload argument (call as '{qname}(...)')"
                        ),
                    ));
                }
                Ok(MirExpr {
                    kind: MirExprKind::EnumLit {
                        enum_id: eid,
                        tag,
                        payload: None,
                    },
                    ty: Ty::Enum(eid),
                    span: expr.span,
                })
            }
            ExprKind::MethodCall {
                receiver,
                method,
                type_args,
                args,
            } => {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("unmonomorphized generic method call '.{method}'"),
                    ));
                }
                self.check_method_call(receiver, method, args, expr.span, mode)
            }
            ExprKind::Field { base, field } => {
                let base_mir = self.check_expr(base, None, mode)?;
                let struct_id = match &base_mir.ty {
                    Ty::Struct(sid) => *sid,
                    Ty::Ref { inner, .. } => match inner.as_ref() {
                        Ty::Struct(sid) => *sid,
                        _ => {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                "field access on reference to non-struct",
                            ));
                        }
                    },
                    other => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!(
                                "cannot access field '{field}' on type {}",
                                other.display(&self.tc.structs, &self.tc.enums)
                            ),
                        ));
                    }
                };
                let (fidx, foff, fty) = {
                    let st = &self.tc.structs[struct_id];
                    let pos = st
                        .fields
                        .iter()
                        .position(|f| f.name == *field)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!("struct '{}' has no field '{field}'", st.name),
                            )
                        })?;
                    (pos, st.fields[pos].slot_offset, st.fields[pos].ty.clone())
                };
                self.check_field_visibility(struct_id, fidx, expr.span)?;
                Ok(MirExpr {
                    kind: MirExprKind::Field {
                        base: Box::new(base_mir),
                        field_idx: fidx,
                        field_slot_offset: foff,
                    },
                    ty: fty,
                    span: expr.span,
                })
            }
            ExprKind::Index { base, index } => {
                let base_mir = self.check_expr(base, None, mode)?;
                let elem_ty = match &base_mir.ty {
                    Ty::Array(et, _) => et.as_ref().clone(),
                    Ty::SliceRef { elem, .. } => elem.as_ref().clone(),
                    Ty::Ref { inner, .. } => match inner.as_ref() {
                        Ty::Array(et, _) => et.as_ref().clone(),
                        _ => {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                "cannot index reference to non-array",
                            ));
                        }
                    },
                    other => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!(
                                "cannot index type {}",
                                other.display(&self.tc.structs, &self.tc.enums)
                            ),
                        ));
                    }
                };
                let idx_mir = self.check_expr(index, Some(&Ty::Usize), mode)?;
                if !(mode.is_spec() && idx_mir.ty.is_int()) {
                    self.expect_ty(
                        &idx_mir.ty,
                        &Ty::Usize,
                        index.span,
                        "array/slice index must have type usize",
                    )?;
                }
                let check_id = self.tc.alloc_check_id();
                Ok(MirExpr {
                    kind: MirExprKind::Index {
                        base: Box::new(base_mir),
                        index: Box::new(idx_mir),
                        check_id,
                        bounds_proved: false,
                    },
                    ty: elem_ty,
                    span: expr.span,
                })
            }
            ExprKind::Slice { .. } => Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(expr.span),
                "slice expressions must be borrowed with '&' or '&mut', e.g. '&arr[lo..hi]'",
            )),
            ExprKind::ArrayLit(elems) => {
                let exp_elem = match expected {
                    Some(Ty::Array(et, _)) => Some(et.as_ref()),
                    _ => None,
                };
                let first = self.check_expr(&elems[0], exp_elem, mode)?;
                let ety = first.ty.clone();
                let mut mir_elems = Vec::with_capacity(elems.len());
                mir_elems.push(first);
                for elem in &elems[1..] {
                    let me = self.check_expr(elem, Some(&ety), mode)?;
                    self.expect_ty(&me.ty, &ety, elem.span, "array element type mismatch")?;
                    mir_elems.push(me);
                }
                let len = mir_elems.len();
                Ok(MirExpr {
                    kind: MirExprKind::ArrayLit(mir_elems),
                    ty: Ty::Array(Box::new(ety), len),
                    span: expr.span,
                })
            }
            ExprKind::ArrayRepeat { elem, count } => {
                let len = self.tc.resolve_array_len(count, expr.span)?;
                let exp_elem = match expected {
                    Some(Ty::Array(et, _)) => Some(et.as_ref()),
                    _ => None,
                };
                let me = self.check_expr(elem, exp_elem, mode)?;
                let ety = me.ty.clone();
                Ok(MirExpr {
                    kind: MirExprKind::ArrayRepeat {
                        elem: Box::new(me),
                        count: len,
                    },
                    ty: Ty::Array(Box::new(ety), len),
                    span: expr.span,
                })
            }
            ExprKind::StructLit {
                name,
                type_args,
                fields,
            } => {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("unmonomorphized generic struct literal '{name}'"),
                    ));
                }
                let sid = *self.tc.struct_ids.get(name).ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("unknown struct '{name}'"),
                    )
                })?;
                let expected_fields = self.tc.structs[sid].fields.clone();
                let mut provided: HashMap<String, (&Expr, Span)> = HashMap::new();
                for (fname, fexpr, fspan) in fields {
                    if provided.insert(fname.clone(), (fexpr, *fspan)).is_some() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(*fspan),
                            format!("duplicate field '{fname}' in struct literal '{name}'"),
                        ));
                    }
                }
                let mut ordered = Vec::with_capacity(expected_fields.len());
                for (fidx, ef) in expected_fields.iter().enumerate() {
                    self.check_field_visibility(sid, fidx, expr.span)?;
                    let (fexpr, fspan) = provided.remove(&ef.name).ok_or_else(|| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(expr.span),
                            format!("missing field '{}' in struct literal '{name}'", ef.name),
                        )
                    })?;
                    let me = self.check_expr(fexpr, Some(&ef.ty), mode)?;
                    self.expect_ty(
                        &me.ty,
                        &ef.ty,
                        fspan,
                        &format!("field '{}' type mismatch in '{name}'", ef.name),
                    )?;
                    ordered.push(me);
                }
                if let Some((extra, (_, esp))) = provided.into_iter().next() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(esp),
                        format!("unknown field '{extra}' in struct '{name}'"),
                    ));
                }
                Ok(MirExpr {
                    kind: MirExprKind::StructLit {
                        struct_id: sid,
                        fields: ordered,
                    },
                    ty: Ty::Struct(sid),
                    span: expr.span,
                })
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let cond_mir = self.check_expr(cond, Some(&Ty::Bool), mode)?;
                self.expect_ty(
                    &cond_mir.ty,
                    &Ty::Bool,
                    cond.span,
                    "if condition must be bool",
                )?;
                let saved_borrows = self.active_borrows.clone();
                let (tb, tty, t_ret) = self.check_block(then_block, expected, mode)?;
                let then_borrows = std::mem::take(&mut self.active_borrows);
                if let Some(eb) = else_branch {
                    self.active_borrows = saved_borrows.clone();
                    let e_mir = self.check_expr(eb, expected.or(Some(&tty)), mode)?;
                    let else_borrows = std::mem::take(&mut self.active_borrows);
                    self.merge_branch_borrows(&saved_borrows, vec![then_borrows, else_borrows]);
                    let e_ret = expr_always_returns(&e_mir);
                    let ety = e_mir.ty.clone();
                    let final_ty = if t_ret && e_ret {
                        expected.cloned().unwrap_or(Ty::Unit)
                    } else if t_ret {
                        ety
                    } else if e_ret {
                        tty
                    } else {
                        self.expect_ty(&ety, &tty, eb.span, "if/else branch type mismatch")?;
                        tty
                    };
                    Ok(MirExpr {
                        kind: MirExprKind::If {
                            cond: Box::new(cond_mir),
                            then_block: tb,
                            else_expr: Some(Box::new(e_mir)),
                        },
                        ty: final_ty,
                        span: expr.span,
                    })
                } else {
                    self.merge_branch_borrows(&saved_borrows, vec![then_borrows]);
                    if !t_ret {
                        self.expect_ty(
                            &tty,
                            &Ty::Unit,
                            then_block.span,
                            "if without else must evaluate to ()",
                        )?;
                    }
                    Ok(MirExpr {
                        kind: MirExprKind::If {
                            cond: Box::new(cond_mir),
                            then_block: tb,
                            else_expr: None,
                        },
                        ty: Ty::Unit,
                        span: expr.span,
                    })
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, expected, expr.span, mode)
            }
            ExprKind::Block(b) => {
                let (mb, ty, _) = self.check_block(b, expected, mode)?;
                Ok(MirExpr {
                    kind: MirExprKind::Block(mb),
                    ty,
                    span: expr.span,
                })
            }
        }
    }

    fn check_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        expected: Option<&Ty>,
        span: Span,
        mode: EvalMode,
    ) -> Result<MirExpr, Diagnostic> {
        let scrut_mir = self.check_expr(scrutinee, None, mode)?;
        let scrut_ty = scrut_mir.ty.clone();

        let mut covered_variants: HashSet<usize> = HashSet::new();
        let mut covered_true = false;
        let mut covered_false = false;
        let mut has_wildcard = false;

        let mut mir_arms = Vec::with_capacity(arms.len());
        let mut inferred_ty: Option<Ty> = expected.cloned();
        let saved_borrows = self.active_borrows.clone();
        let mut arm_borrows = Vec::with_capacity(arms.len());

        for arm in arms {
            self.active_borrows = saved_borrows.clone();
            self.push_scope();
            let mir_pat = match (&arm.pattern.kind, &scrut_ty) {
                (PatternKind::Wildcard, _) => {
                    has_wildcard = true;
                    MirPattern::Wildcard
                }
                (PatternKind::BoolLit(b), Ty::Bool) => {
                    if *b {
                        covered_true = true;
                    } else {
                        covered_false = true;
                    }
                    MirPattern::BoolLit(*b)
                }
                (PatternKind::IntLit(v), Ty::I64) => {
                    let iv = i64::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            "pattern integer out of i64 range",
                        )
                    })?;
                    MirPattern::IntLit(iv)
                }
                (PatternKind::IntLit(v), Ty::I32) => {
                    let iv = i32::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            "pattern integer out of i32 range",
                        )
                    })?;
                    MirPattern::IntLit(i64::from(iv))
                }
                (PatternKind::IntLit(v), Ty::Usize) => {
                    let uv = u64::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            "pattern integer out of usize range",
                        )
                    })?;
                    MirPattern::UsizeLit(uv)
                }
                (PatternKind::IntLit(v), Ty::U32) => {
                    let uv = u32::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            "pattern integer out of u32 range",
                        )
                    })?;
                    MirPattern::UsizeLit(u64::from(uv))
                }
                (PatternKind::IntLit(v), Ty::U8) => {
                    let uv = u8::try_from(*v).map_err(|_| {
                        Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            "pattern integer out of u8 range",
                        )
                    })?;
                    MirPattern::UsizeLit(u64::from(uv))
                }
                (PatternKind::ByteLit(b), Ty::U8) => MirPattern::UsizeLit(u64::from(*b)),
                (
                    PatternKind::Variant {
                        enum_name,
                        enum_type_args,
                        variant,
                        binding,
                    },
                    Ty::Enum(eid),
                ) => {
                    if !enum_type_args.is_empty() {
                        self.pop_scope();
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            format!("unmonomorphized generic enum pattern for variant '{variant}'"),
                        ));
                    }
                    let en = self.tc.enums[*eid].clone();
                    if let Some(en_name) = enum_name
                        && en_name != &en.name
                    {
                        self.pop_scope();
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            format!(
                                "match pattern enum '{en_name}' does not match scrutinee enum '{}'",
                                en.name
                            ),
                        ));
                    }
                    let Some(tag) = en.variants.iter().position(|v| v.name == *variant) else {
                        self.pop_scope();
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            format!("enum '{}' has no variant '{variant}'", en.name),
                        ));
                    };
                    if !covered_variants.insert(tag) {
                        self.pop_scope();
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(arm.pattern.span),
                            format!("duplicate match arm for variant '{}::{variant}'", en.name),
                        ));
                    }
                    let mir_binding = match (&en.variants[tag].payload, binding) {
                        (Some(pty), Some(bname)) => {
                            let lid =
                                self.declare_local(bname, pty.clone(), false, arm.pattern.span);
                            Some(lid)
                        }
                        (None, None) => None,
                        (Some(_), None) => {
                            self.pop_scope();
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(arm.pattern.span),
                                format!(
                                    "variant '{}::{variant}' carries a payload; bind it as '{variant}(x)'",
                                    en.name
                                ),
                            ));
                        }
                        (None, Some(_)) => {
                            self.pop_scope();
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(arm.pattern.span),
                                format!("unit variant '{}::{variant}' takes no payload", en.name),
                            ));
                        }
                    };
                    MirPattern::Variant {
                        enum_id: *eid,
                        tag,
                        binding: mir_binding,
                    }
                }
                _ => {
                    self.pop_scope();
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(arm.pattern.span),
                        format!(
                            "pattern does not match scrutinee type {}",
                            scrut_ty.display(&self.tc.structs, &self.tc.enums)
                        ),
                    ));
                }
            };

            let body_mir = self.check_expr(&arm.body, inferred_ty.as_ref(), mode)?;
            let arm_ret = expr_always_returns(&body_mir);
            self.pop_scope();
            arm_borrows.push(std::mem::take(&mut self.active_borrows));

            if !arm_ret {
                if let Some(ref exp) = inferred_ty {
                    self.expect_ty(&body_mir.ty, exp, arm.body.span, "match arm type mismatch")?;
                } else {
                    inferred_ty = Some(body_mir.ty.clone());
                }
            }

            mir_arms.push(MirMatchArm {
                pattern: mir_pat,
                body: body_mir,
                span: arm.span,
            });
        }

        // Exhaustiveness check
        self.merge_branch_borrows(&saved_borrows, arm_borrows);
        match &scrut_ty {
            Ty::Enum(eid) => {
                if !has_wildcard {
                    let missing: Vec<&str> = self.tc.enums[*eid]
                        .variants
                        .iter()
                        .filter(|v| !covered_variants.contains(&v.tag))
                        .map(|v| v.name.as_str())
                        .collect();
                    if !missing.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(span),
                            format!(
                                "non-exhaustive match on enum '{}': missing variant(s): {}",
                                self.tc.enums[*eid].name,
                                missing.join(", ")
                            ),
                        ));
                    }
                }
            }
            Ty::Bool => {
                if !has_wildcard && !(covered_true && covered_false) {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "non-exhaustive match on bool: cover both 'true' and 'false' or add '_'",
                    ));
                }
            }
            Ty::I64 | Ty::I32 | Ty::Usize | Ty::U32 | Ty::U8 => {
                if !has_wildcard {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "non-exhaustive match on integer: a wildcard '_' arm is required",
                    ));
                }
            }
            other => {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot match on type {} (supported: enum, bool, integers)",
                        other.display(&self.tc.structs, &self.tc.enums)
                    ),
                ));
            }
        }

        Ok(MirExpr {
            kind: MirExprKind::Match {
                scrutinee: Box::new(scrut_mir),
                arms: mir_arms,
            },
            ty: inferred_ty.unwrap_or(Ty::Unit),
            span,
        })
    }

    fn check_subslice(
        &mut self,
        base: &Expr,
        start: Option<&Expr>,
        end: Option<&Expr>,
        want_mut: bool,
        span: Span,
        mode: EvalMode,
    ) -> Result<MirExpr, Diagnostic> {
        let (base_mir, elem_ty, is_base_mut) = match self.check_place(base, mode) {
            Ok((place, pmut)) => {
                if !mode.is_spec()
                    && let Some(target) = Self::direct_root_local_of_place(&place)
                {
                    self.check_borrow_conflict(target, want_mut, span)?;
                }
                match &place.ty {
                    Ty::Array(et, arr_len) => {
                        let et = et.as_ref().clone();
                        let len = *arr_len;
                        let slice_mir = MirExpr {
                            kind: MirExprKind::ArrayToSlice {
                                place,
                                len,
                                mutable: want_mut,
                            },
                            ty: Ty::SliceRef {
                                elem: Box::new(et.clone()),
                                mutable: want_mut,
                            },
                            span: base.span,
                        };
                        (slice_mir, et, pmut)
                    }
                    Ty::SliceRef { elem, mutable } => {
                        let et = elem.as_ref().clone();
                        let m = *mutable;
                        let me = self.check_expr(base, None, mode)?;
                        (me, et, m)
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(base.span),
                            "cannot slice non-array/non-slice value",
                        ));
                    }
                }
            }
            Err(_) => {
                let me = self.check_expr(base, None, mode)?;
                match &me.ty {
                    Ty::SliceRef { elem, mutable } => {
                        let et = elem.as_ref().clone();
                        let m = *mutable;
                        (me, et, m)
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(base.span),
                            "cannot slice non-array/non-slice value",
                        ));
                    }
                }
            }
        };

        if want_mut && !is_base_mut {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                "cannot create mutable sub-slice '&mut [...]' from immutable container",
            ));
        }

        let start_mir = match start {
            Some(s) => {
                let e = self.check_expr(s, Some(&Ty::Usize), mode)?;
                self.expect_ty(&e.ty, &Ty::Usize, s.span, "slice start bound must be usize")?;
                e
            }
            None => MirExpr {
                kind: MirExprKind::UsizeLit(0),
                ty: Ty::Usize,
                span,
            },
        };

        let end_mir = match end {
            Some(e_expr) => {
                let e = self.check_expr(e_expr, Some(&Ty::Usize), mode)?;
                self.expect_ty(
                    &e.ty,
                    &Ty::Usize,
                    e_expr.span,
                    "slice end bound must be usize",
                )?;
                e
            }
            None => MirExpr {
                kind: MirExprKind::Len(Box::new(base_mir.clone())),
                ty: Ty::Usize,
                span,
            },
        };

        let check_id = self.tc.alloc_check_id();
        Ok(MirExpr {
            kind: MirExprKind::SubSlice {
                base: Box::new(base_mir),
                start: Box::new(start_mir),
                end: Box::new(end_mir),
                check_id,
                bounds_proved: false,
            },
            ty: Ty::SliceRef {
                elem: Box::new(elem_ty),
                mutable: want_mut,
            },
            span,
        })
    }

    fn check_binary_pair(
        &mut self,
        lhs: &Expr,
        rhs: &Expr,
        hint: Option<&Ty>,
        mode: EvalMode,
    ) -> Result<(MirExpr, MirExpr), Diagnostic> {
        let lhs_is_lit = matches!(lhs.kind, ExprKind::IntLit(_));
        let rhs_is_lit = matches!(rhs.kind, ExprKind::IntLit(_));

        let (l, r) = if lhs_is_lit && !rhs_is_lit {
            let r = self.check_expr(rhs, hint, mode)?;
            let l = self.check_expr(lhs, Some(&r.ty), mode)?;
            (l, r)
        } else {
            let l = self.check_expr(lhs, hint, mode)?;
            let r = self.check_expr(rhs, Some(&l.ty), mode)?;
            (l, r)
        };

        if l.ty != r.ty {
            if mode.is_spec() && l.ty.is_int() && r.ty.is_int() {
                // Specification arithmetic/comparisons evaluate in mathematical Z; keep
                // operands uncast so e.g. `usize` values >= 2^63 never silently wrap as `i64`.
            } else {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(lhs.span.merge(rhs.span)),
                    format!(
                        "binary operand type mismatch: {} vs {}",
                        l.ty.display(&self.tc.structs, &self.tc.enums),
                        r.ty.display(&self.tc.structs, &self.tc.enums)
                    ),
                ));
            }
        }
        Ok((l, r))
    }

    fn require_unsafe_intrinsic(
        &self,
        callee: &str,
        span: Span,
        mode: EvalMode,
    ) -> Result<(), Diagnostic> {
        if mode.is_spec() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("cannot call '{callee}' inside a contract"),
            ));
        }
        if !self.in_unsafe {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("calling '{callee}' requires an 'unsafe {{ ... }}' block"),
            ));
        }
        Ok(())
    }

    fn resolve_heap_ptr_elem(
        &self,
        callee: &str,
        explicit: Option<&Ty>,
        ptr_ty: &Ty,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        let Ty::HeapPtr(inner) = ptr_ty else {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!(
                    "'{callee}' expects HeapPtr<T>, found {}",
                    ptr_ty.display(&self.tc.structs, &self.tc.enums)
                ),
            ));
        };
        if let Some(exp) = explicit {
            self.expect_ty(
                inner,
                exp,
                span,
                &format!("element type mismatch in '{callee}'"),
            )?;
        }
        Ok(inner.as_ref().clone())
    }

    fn check_heap_or_str_intrinsic(
        &mut self,
        callee: &str,
        type_args: &[TypeExpr],
        args: &[Expr],
        span: Span,
        mode: EvalMode,
    ) -> Result<Option<MirExpr>, Diagnostic> {
        let res = match callee {
            "heap_alloc" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if type_args.len() != 1 || args.len() != 1 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "heap_alloc::<T>(count) expects 1 type arg and 1 value arg",
                    ));
                }
                let elem_ty = self.tc.resolve_type(&type_args[0])?;
                let count = self.check_expr(&args[0], Some(&Ty::Usize), mode)?;
                self.expect_ty(&count.ty, &Ty::Usize, args[0].span, "heap_alloc count")?;
                MirExpr {
                    kind: MirExprKind::HeapAlloc {
                        elem_ty: elem_ty.clone(),
                        count: Box::new(count),
                    },
                    ty: Ty::HeapPtr(Box::new(elem_ty)),
                    span,
                }
            }
            "heap_realloc" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if type_args.len() > 1 || args.len() != 2 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "heap_realloc::<T>(ptr, new_count) expects at most 1 type arg and 2 value args",
                    ));
                }
                let explicit = if type_args.len() == 1 {
                    Some(self.tc.resolve_type(&type_args[0])?)
                } else {
                    None
                };
                let ptr_hint = explicit.clone().map(|t| Ty::HeapPtr(Box::new(t)));
                let ptr = self.check_expr(&args[0], ptr_hint.as_ref(), mode)?;
                let elem_ty =
                    self.resolve_heap_ptr_elem(callee, explicit.as_ref(), &ptr.ty, args[0].span)?;
                let new_count = self.check_expr(&args[1], Some(&Ty::Usize), mode)?;
                self.expect_ty(
                    &new_count.ty,
                    &Ty::Usize,
                    args[1].span,
                    "heap_realloc new_count",
                )?;
                MirExpr {
                    kind: MirExprKind::HeapRealloc {
                        ptr: Box::new(ptr),
                        elem_ty: elem_ty.clone(),
                        new_count: Box::new(new_count),
                    },
                    ty: Ty::HeapPtr(Box::new(elem_ty)),
                    span,
                }
            }
            "heap_free" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if type_args.len() > 1 || args.len() != 1 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "heap_free::<T>(ptr) expects at most 1 type arg and 1 value arg",
                    ));
                }
                let explicit = if type_args.len() == 1 {
                    Some(self.tc.resolve_type(&type_args[0])?)
                } else {
                    None
                };
                let ptr_hint = explicit.clone().map(|t| Ty::HeapPtr(Box::new(t)));
                let ptr = self.check_expr(&args[0], ptr_hint.as_ref(), mode)?;
                self.resolve_heap_ptr_elem(callee, explicit.as_ref(), &ptr.ty, args[0].span)?;
                MirExpr {
                    kind: MirExprKind::HeapFree { ptr: Box::new(ptr) },
                    ty: Ty::Unit,
                    span,
                }
            }
            "heap_read" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if type_args.len() > 1 || args.len() != 2 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "heap_read::<T>(ptr, index) expects at most 1 type arg and 2 value args",
                    ));
                }
                let explicit = if type_args.len() == 1 {
                    Some(self.tc.resolve_type(&type_args[0])?)
                } else {
                    None
                };
                let ptr_hint = explicit.clone().map(|t| Ty::HeapPtr(Box::new(t)));
                let ptr = self.check_expr(&args[0], ptr_hint.as_ref(), mode)?;
                let elem_ty =
                    self.resolve_heap_ptr_elem(callee, explicit.as_ref(), &ptr.ty, args[0].span)?;
                let index = self.check_expr(&args[1], Some(&Ty::Usize), mode)?;
                self.expect_ty(&index.ty, &Ty::Usize, args[1].span, "heap_read index")?;
                MirExpr {
                    kind: MirExprKind::HeapRead {
                        ptr: Box::new(ptr),
                        index: Box::new(index),
                        elem_ty: elem_ty.clone(),
                    },
                    ty: elem_ty,
                    span,
                }
            }
            "heap_write" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if type_args.len() > 1 || args.len() != 3 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "heap_write::<T>(ptr, index, value) expects at most 1 type arg and 3 value args",
                    ));
                }
                let explicit = if type_args.len() == 1 {
                    Some(self.tc.resolve_type(&type_args[0])?)
                } else {
                    None
                };
                let ptr_hint = explicit.clone().map(|t| Ty::HeapPtr(Box::new(t)));
                let ptr = self.check_expr(&args[0], ptr_hint.as_ref(), mode)?;
                let elem_ty =
                    self.resolve_heap_ptr_elem(callee, explicit.as_ref(), &ptr.ty, args[0].span)?;
                let index = self.check_expr(&args[1], Some(&Ty::Usize), mode)?;
                self.expect_ty(&index.ty, &Ty::Usize, args[1].span, "heap_write index")?;
                let value = self.check_expr(&args[2], Some(&elem_ty), mode)?;
                self.expect_ty(&value.ty, &elem_ty, args[2].span, "heap_write value")?;
                MirExpr {
                    kind: MirExprKind::HeapWrite {
                        ptr: Box::new(ptr),
                        index: Box::new(index),
                        value: Box::new(value),
                        elem_ty,
                    },
                    ty: Ty::Unit,
                    span,
                }
            }
            "heap_null" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if type_args.len() != 1 || !args.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "heap_null::<T>() expects 1 type arg and 0 value args",
                    ));
                }
                let elem_ty = self.tc.resolve_type(&type_args[0])?;
                MirExpr {
                    kind: MirExprKind::HeapNull {
                        elem_ty: elem_ty.clone(),
                    },
                    ty: Ty::HeapPtr(Box::new(elem_ty)),
                    span,
                }
            }
            "heap_is_null" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if type_args.len() > 1 || args.len() != 1 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "heap_is_null::<T>(ptr) expects at most 1 type arg and 1 value arg",
                    ));
                }
                let explicit = if type_args.len() == 1 {
                    Some(self.tc.resolve_type(&type_args[0])?)
                } else {
                    None
                };
                let ptr_hint = explicit.clone().map(|t| Ty::HeapPtr(Box::new(t)));
                let ptr = self.check_expr(&args[0], ptr_hint.as_ref(), mode)?;
                self.resolve_heap_ptr_elem(callee, explicit.as_ref(), &ptr.ty, args[0].span)?;
                MirExpr {
                    kind: MirExprKind::HeapIsNull { ptr: Box::new(ptr) },
                    ty: Ty::Bool,
                    span,
                }
            }
            "str_ptr" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if !type_args.is_empty() || args.len() != 1 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "str_ptr(s) expects 0 type args and 1 str argument",
                    ));
                }
                let s = self.check_expr(&args[0], Some(&Ty::Str), mode)?;
                self.expect_ty(&s.ty, &Ty::Str, args[0].span, "str_ptr argument")?;
                MirExpr {
                    kind: MirExprKind::StrPtr(Box::new(s)),
                    ty: Ty::HeapPtr(Box::new(Ty::U8)),
                    span,
                }
            }
            "str_from_raw" => {
                self.require_unsafe_intrinsic(callee, span, mode)?;
                if !type_args.is_empty() || args.len() != 2 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        "str_from_raw(ptr, len) expects 0 type args and 2 arguments (HeapPtr<u8>, usize)",
                    ));
                }
                let ptr_ty = Ty::HeapPtr(Box::new(Ty::U8));
                let ptr = self.check_expr(&args[0], Some(&ptr_ty), mode)?;
                self.expect_ty(&ptr.ty, &ptr_ty, args[0].span, "str_from_raw ptr")?;
                let len = self.check_expr(&args[1], Some(&Ty::Usize), mode)?;
                self.expect_ty(&len.ty, &Ty::Usize, args[1].span, "str_from_raw len")?;
                MirExpr {
                    kind: MirExprKind::StrFromRaw {
                        ptr: Box::new(ptr),
                        len: Box::new(len),
                    },
                    ty: Ty::Str,
                    span,
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(res))
    }

    fn check_call(
        &mut self,
        callee: &str,
        type_args: &[TypeExpr],
        args: &[Expr],
        span: Span,
        mode: EvalMode,
    ) -> Result<MirExpr, Diagnostic> {
        // Heap & raw string intrinsics (may carry explicit `::<T>` type argument)
        if let Some(mir) = self.check_heap_or_str_intrinsic(callee, type_args, args, span, mode)? {
            return Ok(mir);
        }

        if !type_args.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("unmonomorphized generic call '{callee}'"),
            ));
        }

        // Check enum variant constructor: `EnumName::Variant(payload)`
        if let Some((eid, tag)) = self.resolve_enum_variant_path(callee) {
            let expected_payload = self.tc.enums[eid].variants[tag].payload.clone();
            match expected_payload {
                Some(pty) => {
                    if args.len() != 1 {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(span),
                            format!(
                                "enum variant '{callee}' expects 1 payload argument, found {}",
                                args.len()
                            ),
                        ));
                    }
                    let arg_mir = self.check_expr(&args[0], Some(&pty), mode)?;
                    let coerced = self.coerce_ref_mutability(arg_mir, &pty);
                    self.expect_ty(
                        &coerced.ty,
                        &pty,
                        args[0].span,
                        &format!("payload mismatch for '{callee}'"),
                    )?;
                    return Ok(MirExpr {
                        kind: MirExprKind::EnumLit {
                            enum_id: eid,
                            tag,
                            payload: Some(Box::new(coerced)),
                        },
                        ty: Ty::Enum(eid),
                        span,
                    });
                }
                None => {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        format!("unit enum variant '{callee}' takes no arguments"),
                    ));
                }
            }
        }

        // Builtin `len(x)`
        if callee == "len" {
            if args.len() != 1 {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("len() expects 1 argument, found {}", args.len()),
                ));
            }
            let arg = self.check_expr(&args[0], None, mode)?;
            let valid = matches!(&arg.ty, Ty::Array(_, _) | Ty::SliceRef { .. } | Ty::Str)
                || matches!(&arg.ty, Ty::Ref { inner, .. } if matches!(inner.as_ref(), Ty::Array(_, _)));
            if !valid {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(args[0].span),
                    format!(
                        "len() expects array, slice, or str, found {}",
                        arg.ty.display(&self.tc.structs, &self.tc.enums)
                    ),
                ));
            }
            return Ok(MirExpr {
                kind: MirExprKind::Len(Box::new(arg)),
                ty: Ty::Usize,
                span,
            });
        }

        // Builtin print & test assertion intrinsics
        let builtin_1 = match callee {
            "print_i64" => Some((Builtin::PrintI64, Ty::I64)),
            "println_i64" => Some((Builtin::PrintlnI64, Ty::I64)),
            "print_usize" => Some((Builtin::PrintUsize, Ty::Usize)),
            "println_usize" => Some((Builtin::PrintlnUsize, Ty::Usize)),
            "print_f64" => Some((Builtin::PrintF64, Ty::F64)),
            "println_f64" => Some((Builtin::PrintlnF64, Ty::F64)),
            "print_bool" => Some((Builtin::PrintBool, Ty::Bool)),
            "println_bool" => Some((Builtin::PrintlnBool, Ty::Bool)),
            "print_str" => Some((Builtin::PrintStr, Ty::Str)),
            "println_str" => Some((Builtin::PrintlnStr, Ty::Str)),
            "runtime_assert" => Some((Builtin::RuntimeAssert, Ty::Bool)),
            _ => None,
        };
        if let Some((b, exp_ty)) = builtin_1 {
            if mode.is_spec() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("cannot call runtime builtin '{callee}' inside a contract"),
                ));
            }
            if args.len() != 1 {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("'{callee}' expects 1 argument, found {}", args.len()),
                ));
            }
            let arg = self.check_expr(&args[0], Some(&exp_ty), mode)?;
            self.expect_ty(
                &arg.ty,
                &exp_ty,
                args[0].span,
                &format!("argument to '{callee}'"),
            )?;
            return Ok(MirExpr {
                kind: MirExprKind::BuiltinCall {
                    builtin: b,
                    args: vec![arg],
                },
                ty: Ty::Unit,
                span,
            });
        }

        let builtin_2 = match callee {
            "assert_eq_i64" => Some((Builtin::AssertEqI64, Ty::I64)),
            "assert_eq_usize" => Some((Builtin::AssertEqUsize, Ty::Usize)),
            "assert_eq_bool" => Some((Builtin::AssertEqBool, Ty::Bool)),
            _ => None,
        };
        if let Some((b, exp_ty)) = builtin_2 {
            if mode.is_spec() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("cannot call runtime builtin '{callee}' inside a contract"),
                ));
            }
            if args.len() != 2 {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("'{callee}' expects 2 arguments, found {}", args.len()),
                ));
            }
            let a = self.check_expr(&args[0], Some(&exp_ty), mode)?;
            let b_arg = self.check_expr(&args[1], Some(&exp_ty), mode)?;
            self.expect_ty(
                &a.ty,
                &exp_ty,
                args[0].span,
                &format!("first arg to '{callee}'"),
            )?;
            self.expect_ty(
                &b_arg.ty,
                &exp_ty,
                args[1].span,
                &format!("second arg to '{callee}'"),
            )?;
            return Ok(MirExpr {
                kind: MirExprKind::BuiltinCall {
                    builtin: b,
                    args: vec![a, b_arg],
                },
                ty: Ty::Unit,
                span,
            });
        }

        if callee == "assert_approx_f64" {
            if mode.is_spec() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    "cannot call runtime builtin 'assert_approx_f64' inside a contract",
                ));
            }
            if args.len() != 3 {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "'assert_approx_f64' expects 3 arguments (a, b, eps), found {}",
                        args.len()
                    ),
                ));
            }
            let a = self.check_expr(&args[0], Some(&Ty::F64), mode)?;
            let b = self.check_expr(&args[1], Some(&Ty::F64), mode)?;
            let eps = self.check_expr(&args[2], Some(&Ty::F64), mode)?;
            self.expect_ty(
                &a.ty,
                &Ty::F64,
                args[0].span,
                "first arg to 'assert_approx_f64'",
            )?;
            self.expect_ty(
                &b.ty,
                &Ty::F64,
                args[1].span,
                "second arg to 'assert_approx_f64'",
            )?;
            self.expect_ty(
                &eps.ty,
                &Ty::F64,
                args[2].span,
                "third arg to 'assert_approx_f64'",
            )?;
            return Ok(MirExpr {
                kind: MirExprKind::BuiltinCall {
                    builtin: Builtin::AssertApproxF64,
                    args: vec![a, b, eps],
                },
                ty: Ty::Unit,
                span,
            });
        }

        // Check `extern "C"` declarations
        if let Some(&extern_id) = self.tc.extern_ids.get(callee) {
            self.require_unsafe_intrinsic(callee, span, mode)?;
            let ext = self.tc.extern_fns[extern_id].clone();
            if args.len() != ext.params.len() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "extern function '{}' expects {} argument(s), found {}",
                        ext.name,
                        ext.params.len(),
                        args.len()
                    ),
                ));
            }
            let mut mir_args = Vec::with_capacity(args.len());
            for (arg, (_, pty)) in args.iter().zip(&ext.params) {
                let me = self.check_expr(arg, Some(pty), mode)?;
                let coerced = self.coerce_ref_mutability(me, pty);
                self.expect_ty(
                    &coerced.ty,
                    pty,
                    arg.span,
                    &format!("argument mismatch calling extern '{}'", ext.name),
                )?;
                mir_args.push(coerced);
            }
            self.check_call_borrow_aliasing(&mir_args, span)?;
            return Ok(MirExpr {
                kind: MirExprKind::ExternCall {
                    extern_id,
                    args: mir_args,
                },
                ty: ext.ret_ty,
                span,
            });
        }

        let fid = *self.tc.fn_ids.get(callee).ok_or_else(|| {
            Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("undefined function '{callee}'"),
            )
        })?;
        let sig = self.tc.fn_sigs[fid].clone();
        if args.len() != sig.params.len() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!(
                    "function '{}' expects {} argument(s), found {}",
                    sig.name,
                    sig.params.len(),
                    args.len()
                ),
            ));
        }

        if mode.is_spec() {
            if sig.ret_ty == Ty::Unit {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot call unit-returning function '{}' inside a contract",
                        sig.name
                    ),
                ));
            }
            if sig.params.iter().any(|(_, _, pty, _)| {
                matches!(
                    pty,
                    Ty::Ref { mutable: true, .. } | Ty::SliceRef { mutable: true, .. }
                )
            }) {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot call function '{}' taking '&mut' parameter inside a contract",
                        sig.name
                    ),
                ));
            }
        }

        if fid == self.cur_fn_id && !mode.is_spec() {
            self.found_self_recursion = true;
            if self.is_total && !self.has_fn_decreases {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "recursive call in #[total] function '{}' requires a 'decreases {{ ... }}' clause on the function",
                        self.cur_fn_name
                    ),
                ));
            }
        }

        let mut mir_args = Vec::with_capacity(args.len());
        for (arg, (_, _, pty, _)) in args.iter().zip(&sig.params) {
            let me = self.check_expr(arg, Some(pty), mode)?;
            let coerced = self.coerce_ref_mutability(me, pty);
            self.expect_ty(
                &coerced.ty,
                pty,
                arg.span,
                &format!("argument mismatch calling '{}'", sig.name),
            )?;
            mir_args.push(coerced);
        }

        self.check_call_borrow_aliasing(&mir_args, span)?;

        Ok(MirExpr {
            kind: MirExprKind::Call {
                callee: fid,
                args: mir_args,
            },
            ty: sig.ret_ty,
            span,
        })
    }

    fn check_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        args: &[Expr],
        span: Span,
        mode: EvalMode,
    ) -> Result<MirExpr, Diagnostic> {
        let recv_mir = self.check_expr(receiver, None, mode)?;
        let type_name = match &recv_mir.ty {
            Ty::Struct(sid) => self.tc.structs[*sid].name.clone(),
            Ty::Enum(eid) => self.tc.enums[*eid].name.clone(),
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Struct(sid) => self.tc.structs[*sid].name.clone(),
                Ty::Enum(eid) => self.tc.enums[*eid].name.clone(),
                _ => {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(receiver.span),
                        "method call on reference to non-struct/non-enum",
                    ));
                }
            },
            other => {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(receiver.span),
                    format!(
                        "type {} has no method '{method}'",
                        other.display(&self.tc.structs, &self.tc.enums)
                    ),
                ));
            }
        };

        let qname = format!("{type_name}::{method}");
        let fid = *self.tc.fn_ids.get(&qname).ok_or_else(|| {
            Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("type '{type_name}' has no method '{method}'"),
            )
        })?;
        let sig = self.tc.fn_sigs[fid].clone();
        if sig.params.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("associated function '{qname}' takes no 'self' receiver"),
            ));
        }
        if args.len() + 1 != sig.params.len() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!(
                    "method '{qname}' expects {} argument(s), found {}",
                    sig.params.len() - 1,
                    args.len()
                ),
            ));
        }

        if mode.is_spec() {
            if sig.ret_ty == Ty::Unit {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("cannot call unit-returning method '{qname}' inside a contract"),
                ));
            }
            if sig.params.iter().any(|(_, _, pty, _)| {
                matches!(
                    pty,
                    Ty::Ref { mutable: true, .. } | Ty::SliceRef { mutable: true, .. }
                )
            }) {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot call method '{qname}' taking '&mut' parameter inside a contract"
                    ),
                ));
            }
        }

        let self_ty = &sig.params[0].2;
        let first_arg = match (self_ty, &recv_mir.ty) {
            (Ty::Ref { mutable: false, .. }, Ty::Struct(_) | Ty::Enum(_)) if mode.is_spec() => {
                recv_mir
            }
            (
                Ty::Ref {
                    mutable: want_mut, ..
                },
                Ty::Struct(_) | Ty::Enum(_),
            ) => {
                let (place, is_mut) = self.check_place(receiver, mode)?;
                if *want_mut && !is_mut {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(receiver.span),
                        format!("method '{qname}' requires '&mut self', but receiver is immutable"),
                    ));
                }
                if !mode.is_spec()
                    && let Some(target) = Self::direct_root_local_of_place(&place)
                {
                    self.check_borrow_conflict(target, *want_mut, receiver.span)?;
                }
                MirExpr {
                    kind: MirExprKind::AddrOf {
                        place,
                        mutable: *want_mut,
                    },
                    ty: self_ty.clone(),
                    span: receiver.span,
                }
            }
            (Ty::Ref { mutable: true, .. }, Ty::Ref { mutable: false, .. }) => {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(receiver.span),
                    format!("method '{qname}' requires '&mut self', but receiver is '&'"),
                ));
            }
            (Ty::Ref { mutable: false, .. }, Ty::Ref { mutable: true, .. }) => MirExpr {
                kind: recv_mir.kind,
                ty: self_ty.clone(),
                span: recv_mir.span,
            },
            (Ty::Struct(_) | Ty::Enum(_), Ty::Ref { .. }) => MirExpr {
                kind: MirExprKind::Deref(Box::new(recv_mir)),
                ty: self_ty.clone(),
                span: receiver.span,
            },
            _ => recv_mir,
        };

        let mut mir_args = Vec::with_capacity(args.len() + 1);
        mir_args.push(first_arg);
        for (arg, (_, _, pty, _)) in args.iter().zip(&sig.params[1..]) {
            let me = self.check_expr(arg, Some(pty), mode)?;
            let coerced = self.coerce_ref_mutability(me, pty);
            self.expect_ty(
                &coerced.ty,
                pty,
                arg.span,
                &format!("argument mismatch calling '{qname}'"),
            )?;
            mir_args.push(coerced);
        }

        self.check_call_borrow_aliasing(&mir_args, span)?;

        Ok(MirExpr {
            kind: MirExprKind::Call {
                callee: fid,
                args: mir_args,
            },
            ty: sig.ret_ty,
            span,
        })
    }

    fn check_field_visibility(
        &self,
        struct_id: StructId,
        field_idx: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let st = &self.tc.structs[struct_id];
        let f = &st.fields[field_idx];
        if !f.is_pub && self.cur_def_module != st.def_module {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("field '{}' of struct '{}' is private", f.name, st.name),
            ));
        }
        Ok(())
    }

    fn coerce_ref_mutability(&self, expr: MirExpr, expected: &Ty) -> MirExpr {
        match (&expr.ty, expected) {
            (
                Ty::Ref {
                    inner: a,
                    mutable: true,
                },
                Ty::Ref {
                    inner: b,
                    mutable: false,
                },
            ) if a == b => MirExpr {
                ty: expected.clone(),
                ..expr
            },
            (
                Ty::SliceRef {
                    elem: a,
                    mutable: true,
                },
                Ty::SliceRef {
                    elem: b,
                    mutable: false,
                },
            ) if a == b => MirExpr {
                ty: expected.clone(),
                ..expr
            },
            _ => expr,
        }
    }

    fn check_call_borrow_aliasing(
        &self,
        args: &[MirExpr],
        call_span: Span,
    ) -> Result<(), Diagnostic> {
        let mut borrows: Vec<(LocalId, bool, Span)> = Vec::new();
        for arg in args {
            let mut arg_roots: Vec<(LocalId, bool)> = Vec::new();
            self.collect_expr_borrowed_roots(arg, &mut arg_roots);
            // Transitively expand active borrow holders so e.g. `swap_bad(p, r)`
            // (where `r = &mut *p`) and `f(&mut p.a, &mut q.a)` detect aliasing on `p`.
            let mut idx = 0;
            while idx < arg_roots.len() {
                let (lid, is_mut) = arg_roots[idx];
                idx += 1;
                for b in &self.active_borrows {
                    if b.holder == lid {
                        Self::push_unique_borrow_pair(
                            &mut arg_roots,
                            (b.target, is_mut || b.mutable),
                        );
                    }
                }
            }
            for &(lid, is_mut) in &arg_roots {
                for &(prev_lid, prev_mut, prev_span) in &borrows {
                    if prev_lid == lid && (is_mut || prev_mut) {
                        let name = &self.locals[lid].name;
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(call_span),
                            format!(
                                "borrow conflict: '{name}' is borrowed mutably and simultaneously aliased in this call"
                            ),
                        )
                        .with_note(format!(
                            "conflicting borrows of '{name}' at spans {}..{} and {}..{}",
                            prev_span.start, prev_span.end, arg.span.start, arg.span.end
                        )));
                    }
                }
            }
            for (lid, is_mut) in arg_roots {
                borrows.push((lid, is_mut, arg.span));
            }
        }
        Ok(())
    }

    fn collect_expr_borrowed_roots(&self, expr: &MirExpr, out: &mut Vec<(LocalId, bool)>) {
        match &expr.kind {
            MirExprKind::AddrOf { place, mutable } => {
                if let Some(id) = Self::root_local_of_place(place) {
                    Self::push_unique_borrow_pair(out, (id, *mutable));
                }
            }
            MirExprKind::ArrayToSlice { place, mutable, .. } => {
                if let Some(id) = Self::root_local_of_place(place) {
                    Self::push_unique_borrow_pair(out, (id, *mutable));
                }
            }
            MirExprKind::SubSlice { base, .. } => {
                let is_mut = matches!(expr.ty, Ty::SliceRef { mutable: true, .. });
                let mut inner = Vec::new();
                self.collect_expr_borrowed_roots(base, &mut inner);
                for (id, _) in inner {
                    Self::push_unique_borrow_pair(out, (id, is_mut));
                }
            }
            MirExprKind::Local(lid) => {
                if self.tc.ty_may_contain_borrow(&expr.ty) {
                    let is_mut = matches!(
                        expr.ty,
                        Ty::Ref { mutable: true, .. } | Ty::SliceRef { mutable: true, .. }
                    );
                    Self::push_unique_borrow_pair(out, (*lid, is_mut));
                }
            }
            MirExprKind::Field { base, .. } | MirExprKind::Deref(base) => {
                if self.tc.ty_may_contain_borrow(&expr.ty) {
                    self.collect_expr_borrowed_roots(base, out);
                }
            }
            MirExprKind::StructLit { fields, .. } => {
                for f in fields {
                    if self.tc.ty_may_contain_borrow(&f.ty) {
                        self.collect_expr_borrowed_roots(f, out);
                    }
                }
            }
            MirExprKind::EnumLit {
                payload: Some(p), ..
            } => {
                if self.tc.ty_may_contain_borrow(&p.ty) {
                    self.collect_expr_borrowed_roots(p, out);
                }
            }
            MirExprKind::Block(b) => {
                if let Some(tail) = &b.tail {
                    self.collect_expr_borrowed_roots(tail, out);
                }
            }
            MirExprKind::If {
                then_block,
                else_expr,
                ..
            } => {
                if let Some(tail) = &then_block.tail {
                    self.collect_expr_borrowed_roots(tail, out);
                }
                if let Some(eb) = else_expr {
                    self.collect_expr_borrowed_roots(eb, out);
                }
            }
            MirExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.collect_expr_borrowed_roots(&arm.body, out);
                }
            }
            MirExprKind::Call { args, .. } | MirExprKind::ExternCall { args, .. }
                if self.tc.ty_may_contain_borrow(&expr.ty) =>
            {
                for a in args {
                    if self.tc.ty_may_contain_borrow(&a.ty) {
                        self.collect_expr_borrowed_roots(a, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn borrowed_root_local(expr: &MirExpr) -> Option<(LocalId, bool)> {
        match &expr.kind {
            MirExprKind::AddrOf { place, mutable } => {
                Self::root_local_of_place(place).map(|id| (id, *mutable))
            }
            MirExprKind::ArrayToSlice { place, mutable, .. } => {
                Self::root_local_of_place(place).map(|id| (id, *mutable))
            }
            MirExprKind::SubSlice { base, .. } => {
                let is_mut = matches!(expr.ty, Ty::SliceRef { mutable: true, .. });
                Self::borrowed_root_local(base).map(|(id, _)| (id, is_mut))
            }
            MirExprKind::Field { base, .. } | MirExprKind::Deref(base) => {
                Self::borrowed_root_local(base)
            }
            MirExprKind::Local(lid) => match expr.ty {
                Ty::Ref { mutable, .. } | Ty::SliceRef { mutable, .. } => Some((*lid, mutable)),
                _ => None,
            },
            _ => None,
        }
    }

    fn root_local_of_place(place: &MirPlace) -> Option<LocalId> {
        match &place.kind {
            MirPlaceKind::Local(lid) => Some(*lid),
            MirPlaceKind::Field { base, .. } | MirPlaceKind::Index { base, .. } => {
                Self::root_local_of_place(base)
            }
            MirPlaceKind::Deref(expr) => Self::borrowed_root_local(expr).map(|(id, _)| id),
        }
    }
}

fn collect_idents_block(block: &Block, out: &mut HashSet<String>) {
    for stmt in &block.stmts {
        collect_idents_stmt(stmt, out);
    }
    if let Some(t) = &block.tail {
        collect_idents_expr(t, out);
    }
}

fn collect_idents_stmt(stmt: &Stmt, out: &mut HashSet<String>) {
    match &stmt.kind {
        StmtKind::Let { init, .. } => collect_idents_expr(init, out),
        StmtKind::Assign { target, value, .. } => {
            collect_idents_expr(target, out);
            collect_idents_expr(value, out);
        }
        StmtKind::Return(Some(e))
        | StmtKind::Assert(e)
        | StmtKind::Assume(e)
        | StmtKind::Expr(e) => collect_idents_expr(e, out),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        StmtKind::While {
            cond,
            invariants,
            decreases,
            body,
        } => {
            collect_idents_expr(cond, out);
            for inv in invariants {
                collect_idents_expr(&inv.expr, out);
            }
            for dec in decreases {
                collect_idents_expr(&dec.expr, out);
            }
            collect_idents_block(body, out);
        }
        StmtKind::For {
            start,
            end,
            invariants,
            body,
            ..
        } => {
            collect_idents_expr(start, out);
            collect_idents_expr(end, out);
            for inv in invariants {
                collect_idents_expr(&inv.expr, out);
            }
            collect_idents_block(body, out);
        }
    }
}

fn collect_idents_expr(expr: &Expr, out: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Ident(name) => {
            out.insert(name.clone());
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_idents_expr(lhs, out);
            collect_idents_expr(rhs, out);
        }
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Cast { expr: inner, .. }
        | ExprKind::Field { base: inner, .. }
        | ExprKind::ArrayRepeat { elem: inner, .. }
        | ExprKind::Old(inner) => collect_idents_expr(inner, out),
        ExprKind::Call { args, .. }
        | ExprKind::AssocCall { args, .. }
        | ExprKind::ArrayLit(args) => {
            for a in args {
                collect_idents_expr(a, out);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            collect_idents_expr(receiver, out);
            for a in args {
                collect_idents_expr(a, out);
            }
        }
        ExprKind::Index { base, index } => {
            collect_idents_expr(base, out);
            collect_idents_expr(index, out);
        }
        ExprKind::Slice { base, start, end } => {
            collect_idents_expr(base, out);
            if let Some(s) = start {
                collect_idents_expr(s, out);
            }
            if let Some(e) = end {
                collect_idents_expr(e, out);
            }
        }
        ExprKind::StructLit { fields, .. } => {
            for (_, fexpr, _) in fields {
                collect_idents_expr(fexpr, out);
            }
        }
        ExprKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            collect_idents_expr(cond, out);
            collect_idents_block(then_block, out);
            if let Some(eb) = else_branch {
                collect_idents_expr(eb, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_idents_expr(scrutinee, out);
            for arm in arms {
                collect_idents_expr(&arm.body, out);
            }
        }
        ExprKind::Block(b) => collect_idents_block(b, out),
        ExprKind::Forall {
            start, end, body, ..
        } => {
            collect_idents_expr(start, out);
            collect_idents_expr(end, out);
            collect_idents_expr(body, out);
        }
        ExprKind::IntLit(_)
        | ExprKind::ByteLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StrLit(_)
        | ExprKind::UnitLit
        | ExprKind::EnumUnit { .. } => {}
    }
}

fn block_always_returns(block: &MirBlock) -> bool {
    for stmt in &block.stmts {
        match stmt {
            MirStmt::Return { .. } => return true,
            MirStmt::Expr(e) if expr_always_returns(e) => return true,
            _ => {}
        }
    }
    block.tail.as_deref().is_some_and(expr_always_returns)
}

fn expr_always_returns(expr: &MirExpr) -> bool {
    match &expr.kind {
        MirExprKind::Block(b) => block_always_returns(b),
        MirExprKind::If {
            then_block,
            else_expr: Some(eb),
            ..
        } => block_always_returns(then_block) && expr_always_returns(eb),
        MirExprKind::Match { arms, .. } => {
            !arms.is_empty() && arms.iter().all(|a| expr_always_returns(&a.body))
        }
        _ => false,
    }
}

fn check_total_call_graph(functions: &[MirFn]) -> Result<(), Diagnostic> {
    let edges: Vec<Vec<(FnId, Span)>> = functions
        .iter()
        .map(|f| {
            let mut calls = Vec::new();
            collect_body_calls_block(&f.body, &mut calls);
            calls
        })
        .collect();

    for (fid, func) in functions.iter().enumerate() {
        if !func.is_total {
            continue;
        }
        for &(callee, span) in &edges[fid] {
            if !functions[callee].is_total {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "#[total] function '{}' cannot call non-#[total] function '{}'",
                        func.name, functions[callee].name
                    ),
                ));
            }
        }
    }

    let (sccs, _) = compute_call_sccs(functions);
    for scc in &sccs {
        let is_cycle = scc.len() > 1 || edges[scc[0]].iter().any(|&(c, _)| c == scc[0]);
        if !is_cycle || !scc.iter().any(|&fid| functions[fid].is_total) {
            continue;
        }
        let first_fid = scc[0];
        let expected_arity = functions[first_fid].decreases.len();
        for &fid in scc {
            let func = &functions[fid];
            if func.decreases.is_empty() {
                let kind = if scc.len() > 1 {
                    "mutually recursive"
                } else {
                    "recursive"
                };
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(func.span),
                    format!(
                        "{kind} #[total] function '{}' must specify a 'decreases {{ ... }}' termination measure",
                        func.name
                    ),
                ));
            }
            if func.decreases.len() != expected_arity {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(func.span),
                    format!(
                        "mutually recursive #[total] functions '{}' and '{}' must have the same number of 'decreases' clauses ({} vs {})",
                        functions[first_fid].name,
                        func.name,
                        expected_arity,
                        func.decreases.len()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Computes strongly connected components of the executable call graph using Tarjan's algorithm.
/// Returns `(sccs, fn_to_scc_id)`.
pub(crate) fn compute_call_sccs(functions: &[MirFn]) -> (Vec<Vec<FnId>>, Vec<usize>) {
    struct Tarjan {
        edges: Vec<Vec<FnId>>,
        next_index: usize,
        indices: Vec<Option<usize>>,
        lowlinks: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<FnId>,
        sccs: Vec<Vec<FnId>>,
        fn_scc: Vec<usize>,
    }

    impl Tarjan {
        fn visit(&mut self, v: FnId) {
            let idx = self.next_index;
            self.next_index += 1;
            self.indices[v] = Some(idx);
            self.lowlinks[v] = idx;
            self.stack.push(v);
            self.on_stack[v] = true;

            for i in 0..self.edges[v].len() {
                let w = self.edges[v][i];
                if self.indices[w].is_none() {
                    self.visit(w);
                    self.lowlinks[v] = self.lowlinks[v].min(self.lowlinks[w]);
                } else if self.on_stack[w] {
                    self.lowlinks[v] = self.lowlinks[v].min(self.indices[w].unwrap());
                }
            }

            if self.lowlinks[v] == idx {
                let scc_id = self.sccs.len();
                let mut comp = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    self.fn_scc[w] = scc_id;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                self.sccs.push(comp);
            }
        }
    }

    let n = functions.len();
    let edges: Vec<Vec<FnId>> = functions
        .iter()
        .map(|f| {
            let mut calls = Vec::new();
            collect_body_calls_block(&f.body, &mut calls);
            let mut ids = Vec::with_capacity(calls.len());
            for (cid, _) in calls {
                if !ids.contains(&cid) {
                    ids.push(cid);
                }
            }
            ids
        })
        .collect();

    let mut t = Tarjan {
        edges,
        next_index: 0,
        indices: vec![None; n],
        lowlinks: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        sccs: Vec::new(),
        fn_scc: vec![0; n],
    };
    for v in 0..n {
        if t.indices[v].is_none() {
            t.visit(v);
        }
    }
    (t.sccs, t.fn_scc)
}

fn collect_body_calls_block(block: &MirBlock, out: &mut Vec<(FnId, Span)>) {
    for stmt in &block.stmts {
        match stmt {
            MirStmt::Let { init, .. } | MirStmt::Expr(init) => collect_body_calls_expr(init, out),
            MirStmt::Assign { place, value, .. } => {
                collect_body_calls_place(place, out);
                collect_body_calls_expr(value, out);
            }
            MirStmt::Return { value: Some(v), .. } => collect_body_calls_expr(v, out),
            MirStmt::While {
                cond, body, step, ..
            } => {
                collect_body_calls_expr(cond, out);
                collect_body_calls_block(body, out);
                if let Some(s) = step {
                    collect_body_calls_block(s, out);
                }
            }
            MirStmt::Return { value: None, .. }
            | MirStmt::Break { .. }
            | MirStmt::Continue { .. }
            | MirStmt::Assert { .. }
            | MirStmt::Assume { .. } => {}
        }
    }
    if let Some(t) = &block.tail {
        collect_body_calls_expr(t, out);
    }
}

fn collect_body_calls_place(place: &MirPlace, out: &mut Vec<(FnId, Span)>) {
    match &place.kind {
        MirPlaceKind::Local(_) => {}
        MirPlaceKind::Deref(e) => collect_body_calls_expr(e, out),
        MirPlaceKind::Field { base, .. } => collect_body_calls_place(base, out),
        MirPlaceKind::Index { base, index, .. } => {
            collect_body_calls_place(base, out);
            collect_body_calls_expr(index, out);
        }
    }
}

fn collect_body_calls_expr(expr: &MirExpr, out: &mut Vec<(FnId, Span)>) {
    match &expr.kind {
        MirExprKind::Call { callee, args } => {
            out.push((*callee, expr.span));
            for a in args {
                collect_body_calls_expr(a, out);
            }
        }
        MirExprKind::ExternCall { args, .. }
        | MirExprKind::BuiltinCall { args, .. }
        | MirExprKind::ArrayLit(args) => {
            for a in args {
                collect_body_calls_expr(a, out);
            }
        }
        MirExprKind::StructLit { fields, .. } => {
            for f in fields {
                collect_body_calls_expr(f, out);
            }
        }
        MirExprKind::EnumLit {
            payload: Some(p), ..
        } => collect_body_calls_expr(p, out),
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            collect_body_calls_expr(cond, out);
            collect_body_calls_block(then_block, out);
            if let Some(e) = else_expr {
                collect_body_calls_expr(e, out);
            }
        }
        MirExprKind::Match { scrutinee, arms } => {
            collect_body_calls_expr(scrutinee, out);
            for arm in arms {
                collect_body_calls_expr(&arm.body, out);
            }
        }
        MirExprKind::Block(b) => collect_body_calls_block(b, out),
        MirExprKind::Binary { lhs, rhs, .. }
        | MirExprKind::Index {
            base: lhs,
            index: rhs,
            ..
        }
        | MirExprKind::HeapRealloc {
            ptr: lhs,
            new_count: rhs,
            ..
        }
        | MirExprKind::HeapRead {
            ptr: lhs,
            index: rhs,
            ..
        }
        | MirExprKind::StrFromRaw { ptr: lhs, len: rhs } => {
            collect_body_calls_expr(lhs, out);
            collect_body_calls_expr(rhs, out);
        }
        MirExprKind::Unary { expr: inner, .. }
        | MirExprKind::Cast { expr: inner, .. }
        | MirExprKind::Deref(inner)
        | MirExprKind::Field { base: inner, .. }
        | MirExprKind::Len(inner)
        | MirExprKind::ArrayRepeat { elem: inner, .. }
        | MirExprKind::HeapAlloc { count: inner, .. }
        | MirExprKind::HeapFree { ptr: inner }
        | MirExprKind::HeapIsNull { ptr: inner }
        | MirExprKind::StrPtr(inner) => collect_body_calls_expr(inner, out),
        MirExprKind::HeapWrite {
            ptr, index, value, ..
        } => {
            collect_body_calls_expr(ptr, out);
            collect_body_calls_expr(index, out);
            collect_body_calls_expr(value, out);
        }
        MirExprKind::SubSlice {
            base, start, end, ..
        } => {
            collect_body_calls_expr(base, out);
            collect_body_calls_expr(start, out);
            collect_body_calls_expr(end, out);
        }
        MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
            collect_body_calls_place(place, out);
        }
        _ => {}
    }
}
