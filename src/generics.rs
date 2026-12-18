//! AST monomorphization pass for generic structs, enums, impl blocks, and functions.
//!
//! Runs after module resolution (`crate::module::resolve_program`) and before typechecking
//! (`crate::typeck::check_and_lower`). Every user-defined generic definition is specialized
//! to concrete monomorphized AST items on demand via a worklist fixed-point loop, and all
//! uninstantiated generic templates are stripped from the resulting `Program`.
//!
//! Built-in parameterized primitive `HeapPtr<T>` and built-in generic heap intrinsics
//! (`heap_alloc`, `heap_realloc`, `heap_free`, `heap_read`, `heap_write`, `heap_null`,
//! `heap_is_null`) have their type arguments monomorphized and are preserved in the AST
//! for `typeck`.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::ast::*;
use crate::span::{DiagStage, Diagnostic, Span};

const MAX_INSTANTIATIONS: usize = 2048;
const MAX_TYPE_DEPTH: usize = 32;

/// Monomorphizes all generic structs, enums, impl blocks, and functions in a
/// module-resolved `Program` into concrete AST items.
pub fn monomorphize(program: &Program) -> Result<Program, Diagnostic> {
    if !program_needs_monomorphization(program) {
        return Ok(program.clone());
    }

    let mut mono = Monomorphizer::new();
    mono.run(program)
}

/// Deterministic type-argument mangling helper.
///
/// Examples:
/// - `mangle_name("Option", &[i64])` -> `"Option__i64"`
/// - `mangle_name("Pair", &[i64, bool])` -> `"Pair__i64__bool"`
/// - `mangle_name("Vec", &[Option__i64])` -> `"Vec__Option__i64"`
pub fn mangle_name(base: &str, args: &[TypeExpr]) -> String {
    if args.is_empty() {
        return base.to_string();
    }
    let mut out = base.to_string();
    for arg in args {
        out.push_str("__");
        out.push_str(&mangle_type(arg));
    }
    out
}

/// Deterministic mangling of a single `TypeExpr` for use in mangled symbol names.
pub fn mangle_type(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeExprKind::Unit => "unit".to_string(),
        TypeExprKind::Named(name) => name.replace("::", "__"),
        TypeExprKind::Generic(name, args) => {
            if name == "HeapPtr" && args.len() == 1 {
                format!("heapptr_{}", mangle_type(&args[0]))
            } else {
                let mut out = name.replace("::", "__");
                for arg in args {
                    out.push_str("__");
                    out.push_str(&mangle_type(arg));
                }
                out
            }
        }
        TypeExprKind::Ref { inner, mutable } => {
            if *mutable {
                format!("mutref_{}", mangle_type(inner))
            } else {
                format!("ref_{}", mangle_type(inner))
            }
        }
        TypeExprKind::SliceRef { elem, mutable } => {
            if *mutable {
                format!("mutslice_{}", mangle_type(elem))
            } else {
                format!("slice_{}", mangle_type(elem))
            }
        }
        TypeExprKind::Array(elem, len) => {
            let len_str = match len {
                ArrayLen::Lit(n) => n.to_string(),
                ArrayLen::Const(c) => c.replace("::", "__"),
            };
            format!("arr{len_str}_{}", mangle_type(elem))
        }
    }
}

fn is_heap_builtin(name: &str) -> bool {
    matches!(
        name,
        "heap_alloc"
            | "heap_realloc"
            | "heap_free"
            | "heap_read"
            | "heap_write"
            | "heap_null"
            | "heap_is_null"
    )
}

fn type_depth(ty: &TypeExpr) -> usize {
    match &ty.kind {
        TypeExprKind::Unit | TypeExprKind::Named(_) => 1,
        TypeExprKind::Generic(_, args) => 1 + args.iter().map(type_depth).max().unwrap_or(0),
        TypeExprKind::Array(elem, _)
        | TypeExprKind::Ref { inner: elem, .. }
        | TypeExprKind::SliceRef { elem, .. } => 1 + type_depth(elem),
    }
}

fn type_expr_eq(a: &TypeExpr, b: &TypeExpr) -> bool {
    match (&a.kind, &b.kind) {
        (TypeExprKind::Unit, TypeExprKind::Unit) => true,
        (TypeExprKind::Named(x), TypeExprKind::Named(y)) => x == y,
        (TypeExprKind::Generic(xn, xa), TypeExprKind::Generic(yn, ya)) => {
            xn == yn
                && xa.len() == ya.len()
                && xa.iter().zip(ya.iter()).all(|(l, r)| type_expr_eq(l, r))
        }
        (TypeExprKind::Array(ae, al), TypeExprKind::Array(be, bl)) => {
            let len_eq = match (al, bl) {
                (ArrayLen::Lit(x), ArrayLen::Lit(y)) => x == y,
                (ArrayLen::Const(x), ArrayLen::Const(y)) => x == y,
                _ => false,
            };
            len_eq && type_expr_eq(ae, be)
        }
        (
            TypeExprKind::Ref {
                inner: a,
                mutable: am,
            },
            TypeExprKind::Ref {
                inner: b,
                mutable: bm,
            },
        ) => am == bm && type_expr_eq(a, b),
        (
            TypeExprKind::SliceRef {
                elem: a,
                mutable: am,
            },
            TypeExprKind::SliceRef {
                elem: b,
                mutable: bm,
            },
        ) => am == bm && type_expr_eq(a, b),
        _ => false,
    }
}

fn unit_type(span: Span) -> TypeExpr {
    TypeExpr {
        kind: TypeExprKind::Unit,
        span,
    }
}

fn named_type(name: &str, span: Span) -> TypeExpr {
    TypeExpr {
        kind: TypeExprKind::Named(name.to_string()),
        span,
    }
}

/// Fast-path scan: returns `false` if the program has no generic definitions and no
/// non-`HeapPtr` generic usages (allowing zero-overhead cloning on non-generic programs).
fn program_needs_monomorphization(program: &Program) -> bool {
    for item in &program.items {
        match item {
            Item::Struct(s) => {
                if !s.type_params.is_empty() || s.fields.iter().any(|f| ty_has_user_generic(&f.ty))
                {
                    return true;
                }
            }
            Item::Enum(e) => {
                if !e.type_params.is_empty()
                    || e.variants
                        .iter()
                        .any(|v| v.payload.as_ref().is_some_and(ty_has_user_generic))
                {
                    return true;
                }
            }
            Item::Impl(imp) => {
                if !imp.type_params.is_empty()
                    || !imp.type_args.is_empty()
                    || imp.methods.iter().any(fn_has_user_generic)
                {
                    return true;
                }
            }
            Item::Function(f) => {
                if fn_has_user_generic(f) {
                    return true;
                }
            }
            Item::Const(c) => {
                if ty_has_user_generic(&c.ty) || expr_has_user_generic(&c.value) {
                    return true;
                }
            }
            Item::ExternBlock(eb) => {
                for f in &eb.fns {
                    if f.params.iter().any(|p| ty_has_user_generic(&p.ty))
                        || f.ret_ty.as_ref().is_some_and(ty_has_user_generic)
                        || contracts_have_user_generic(&f.contracts)
                    {
                        return true;
                    }
                }
            }
            Item::Mod(_) | Item::Use(_) => {}
        }
    }
    false
}

fn fn_has_user_generic(f: &FnDef) -> bool {
    !f.type_params.is_empty()
        || f.params.iter().any(|p| ty_has_user_generic(&p.ty))
        || f.ret_ty.as_ref().is_some_and(ty_has_user_generic)
        || contracts_have_user_generic(&f.contracts)
        || block_has_user_generic(&f.body)
}

fn contracts_have_user_generic(c: &FnContracts) -> bool {
    c.requires
        .iter()
        .chain(&c.ensures)
        .chain(&c.decreases)
        .any(|cl| expr_has_user_generic(&cl.expr))
}

fn ty_has_user_generic(ty: &TypeExpr) -> bool {
    match &ty.kind {
        TypeExprKind::Unit | TypeExprKind::Named(_) => false,
        TypeExprKind::Generic(name, args) => {
            if name == "HeapPtr" {
                args.len() != 1 || args.iter().any(ty_has_user_generic)
            } else {
                true
            }
        }
        TypeExprKind::Array(inner, _)
        | TypeExprKind::Ref { inner, .. }
        | TypeExprKind::SliceRef { elem: inner, .. } => ty_has_user_generic(inner),
    }
}

fn block_has_user_generic(b: &Block) -> bool {
    b.stmts.iter().any(stmt_has_user_generic)
        || b.tail.as_deref().is_some_and(expr_has_user_generic)
}

fn stmt_has_user_generic(s: &Stmt) -> bool {
    match &s.kind {
        StmtKind::Let { ty, init, .. } => {
            ty.as_ref().is_some_and(ty_has_user_generic) || expr_has_user_generic(init)
        }
        StmtKind::Assign { target, value, .. } => {
            expr_has_user_generic(target) || expr_has_user_generic(value)
        }
        StmtKind::Return(e) => e.as_ref().is_some_and(expr_has_user_generic),
        StmtKind::Break | StmtKind::Continue => false,
        StmtKind::While {
            cond,
            invariants,
            decreases,
            body,
        } => {
            expr_has_user_generic(cond)
                || invariants
                    .iter()
                    .chain(decreases)
                    .any(|c| expr_has_user_generic(&c.expr))
                || block_has_user_generic(body)
        }
        StmtKind::For {
            start,
            end,
            invariants,
            body,
            ..
        } => {
            expr_has_user_generic(start)
                || expr_has_user_generic(end)
                || invariants.iter().any(|c| expr_has_user_generic(&c.expr))
                || block_has_user_generic(body)
        }
        StmtKind::Assert(e) | StmtKind::Assume(e) | StmtKind::Expr(e) => expr_has_user_generic(e),
    }
}

fn expr_has_user_generic(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::IntLit(_)
        | ExprKind::ByteLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StrLit(_)
        | ExprKind::UnitLit
        | ExprKind::Ident(_) => false,
        ExprKind::Binary { lhs, rhs, .. } => {
            expr_has_user_generic(lhs) || expr_has_user_generic(rhs)
        }
        ExprKind::Unary { expr, .. } | ExprKind::Old(expr) => expr_has_user_generic(expr),
        ExprKind::Cast { expr, ty } => expr_has_user_generic(expr) || ty_has_user_generic(ty),
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => {
            let ta_generic = if is_heap_builtin(callee) {
                type_args.iter().any(ty_has_user_generic)
            } else {
                !type_args.is_empty()
            };
            ta_generic || args.iter().any(expr_has_user_generic)
        }
        ExprKind::AssocCall { .. } | ExprKind::EnumUnit { .. } => true,
        ExprKind::MethodCall {
            receiver,
            type_args,
            args,
            ..
        } => {
            !type_args.is_empty()
                || expr_has_user_generic(receiver)
                || args.iter().any(expr_has_user_generic)
        }
        ExprKind::Field { base, .. } => expr_has_user_generic(base),
        ExprKind::Index { base, index } => {
            expr_has_user_generic(base) || expr_has_user_generic(index)
        }
        ExprKind::Slice { base, start, end } => {
            expr_has_user_generic(base)
                || start.as_deref().is_some_and(expr_has_user_generic)
                || end.as_deref().is_some_and(expr_has_user_generic)
        }
        ExprKind::ArrayLit(xs) => xs.iter().any(expr_has_user_generic),
        ExprKind::ArrayRepeat { elem, .. } => expr_has_user_generic(elem),
        ExprKind::StructLit {
            type_args, fields, ..
        } => !type_args.is_empty() || fields.iter().any(|(_, v, _)| expr_has_user_generic(v)),
        ExprKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            expr_has_user_generic(cond)
                || block_has_user_generic(then_block)
                || else_branch.as_deref().is_some_and(expr_has_user_generic)
        }
        ExprKind::Match { scrutinee, arms } => {
            expr_has_user_generic(scrutinee)
                || arms.iter().any(|arm| {
                    let pat_generic = matches!(
                        &arm.pattern.kind,
                        PatternKind::Variant { enum_type_args, .. } if !enum_type_args.is_empty()
                    );
                    pat_generic || expr_has_user_generic(&arm.body)
                })
        }
        ExprKind::Block(b) => block_has_user_generic(b),
        ExprKind::Forall {
            start, end, body, ..
        } => {
            expr_has_user_generic(start)
                || expr_has_user_generic(end)
                || expr_has_user_generic(body)
        }
    }
}

#[derive(Clone, Copy)]
struct RewriteCtx<'a> {
    subst: &'a HashMap<String, TypeExpr>,
    locals: &'a HashMap<String, TypeExpr>,
    fn_ret_ty: &'a TypeExpr,
}

impl<'a> RewriteCtx<'a> {
    fn with_locals<'b>(&'b self, locals: &'b HashMap<String, TypeExpr>) -> RewriteCtx<'b>
    where
        'a: 'b,
    {
        RewriteCtx {
            subst: self.subst,
            locals,
            fn_ret_ty: self.fn_ret_ty,
        }
    }
}

enum WorkItem {
    Impl {
        target_mangled: String,
        impl_block: ImplBlock,
        subst: HashMap<String, TypeExpr>,
    },
    Fn {
        template_name: String,
        mangled_name: String,
        subst: HashMap<String, TypeExpr>,
    },
    Method {
        target_mangled: String,
        method_template: Box<FnDef>,
        mangled_method_name: String,
        subst: HashMap<String, TypeExpr>,
    },
}

struct Monomorphizer {
    // Generic templates
    generic_structs: HashMap<String, StructDef>,
    generic_enums: HashMap<String, EnumDef>,
    generic_fns: HashMap<String, FnDef>,
    generic_impls: HashMap<String, Vec<ImplBlock>>,
    concrete_impl_generic_methods: HashMap<(String, String), FnDef>,

    // Concrete type & signature environment (non-generic + instantiated)
    const_types: HashMap<String, TypeExpr>,
    concrete_structs: HashMap<String, StructDef>,
    concrete_enums: HashMap<String, EnumDef>,
    concrete_fn_sigs: HashMap<String, (Vec<TypeExpr>, TypeExpr)>,
    /// Maps mangled concrete type name -> `(generic_base_name, concrete_type_args)`.
    reverse_generic_map: HashMap<String, (String, Vec<TypeExpr>)>,

    // Instantiation deduplication & worklist
    instantiated_types: HashSet<String>,
    instantiated_fns: HashSet<String>,
    instantiated_methods: HashSet<(String, String)>,
    total_instantiations: usize,
    worklist: VecDeque<WorkItem>,

    // Concrete output buckets
    out_consts: Vec<Item>,
    out_externs: Vec<Item>,
    out_structs: Vec<Item>,
    out_enums: Vec<Item>,
    out_impls: Vec<Item>,
    out_fns: Vec<Item>,
}

impl Monomorphizer {
    fn new() -> Self {
        Self {
            generic_structs: HashMap::new(),
            generic_enums: HashMap::new(),
            generic_fns: HashMap::new(),
            generic_impls: HashMap::new(),
            concrete_impl_generic_methods: HashMap::new(),
            const_types: HashMap::new(),
            concrete_structs: HashMap::new(),
            concrete_enums: HashMap::new(),
            concrete_fn_sigs: HashMap::new(),
            reverse_generic_map: HashMap::new(),
            instantiated_types: HashSet::new(),
            instantiated_fns: HashSet::new(),
            instantiated_methods: HashSet::new(),
            total_instantiations: 0,
            worklist: VecDeque::new(),
            out_consts: Vec::new(),
            out_externs: Vec::new(),
            out_structs: Vec::new(),
            out_enums: Vec::new(),
            out_impls: Vec::new(),
            out_fns: Vec::new(),
        }
    }

    fn run(&mut self, program: &Program) -> Result<Program, Diagnostic> {
        let mut root_consts = Vec::new();
        let mut root_externs = Vec::new();
        let mut root_structs = Vec::new();
        let mut root_enums = Vec::new();
        let mut root_impls = Vec::new();
        let mut root_fns = Vec::new();

        // Phase 1: Partition generic templates from concrete root items.
        for item in &program.items {
            match item {
                Item::Const(c) => root_consts.push(c.clone()),
                Item::ExternBlock(eb) => root_externs.push(eb.clone()),
                Item::Struct(s) => {
                    if s.type_params.is_empty() {
                        root_structs.push(s.clone());
                    } else {
                        self.generic_structs.insert(s.name.clone(), s.clone());
                    }
                }
                Item::Enum(e) => {
                    if e.type_params.is_empty() {
                        root_enums.push(e.clone());
                    } else {
                        self.generic_enums.insert(e.name.clone(), e.clone());
                    }
                }
                Item::Impl(imp) => {
                    if imp.type_params.is_empty() && imp.type_args.is_empty() {
                        let mut concrete_methods = Vec::new();
                        for m in &imp.methods {
                            if m.type_params.is_empty() {
                                concrete_methods.push(m.clone());
                            } else {
                                self.concrete_impl_generic_methods
                                    .insert((imp.target.clone(), m.name.clone()), m.clone());
                            }
                        }
                        if !concrete_methods.is_empty() {
                            root_impls.push(ImplBlock {
                                type_params: Vec::new(),
                                target: imp.target.clone(),
                                type_args: Vec::new(),
                                methods: concrete_methods,
                                span: imp.span,
                            });
                        }
                    } else {
                        self.generic_impls
                            .entry(imp.target.clone())
                            .or_default()
                            .push(imp.clone());
                    }
                }
                Item::Function(f) => {
                    if f.type_params.is_empty() {
                        root_fns.push(f.clone());
                    } else {
                        self.generic_fns.insert(f.name.clone(), f.clone());
                    }
                }
                Item::Mod(_) | Item::Use(_) => {}
            }
        }

        let empty_subst = HashMap::new();

        // Phase 2: Pre-monomorphize signatures of all non-generic root items so every
        // struct field, enum payload, and function/method signature is visible during body lowering.
        let mut mono_root_consts = Vec::with_capacity(root_consts.len());
        for c in root_consts {
            let ty = self.monomorphize_type(&c.ty, &empty_subst)?;
            self.const_types.insert(c.name.clone(), ty.clone());
            mono_root_consts.push((c, ty));
        }

        for s in root_structs {
            let mut fields = Vec::with_capacity(s.fields.len());
            for f in &s.fields {
                fields.push(FieldDef {
                    is_pub: f.is_pub,
                    name: f.name.clone(),
                    ty: self.monomorphize_type(&f.ty, &empty_subst)?,
                    span: f.span,
                });
            }
            let concrete = StructDef {
                is_pub: s.is_pub,
                name: s.name.clone(),
                def_module: s.def_module.clone(),
                type_params: Vec::new(),
                fields,
                span: s.span,
            };
            self.concrete_structs
                .insert(concrete.name.clone(), concrete.clone());
            self.out_structs.push(Item::Struct(concrete));
        }

        for e in root_enums {
            let mut variants = Vec::with_capacity(e.variants.len());
            for v in &e.variants {
                variants.push(VariantDef {
                    name: v.name.clone(),
                    payload: match &v.payload {
                        Some(t) => Some(self.monomorphize_type(t, &empty_subst)?),
                        None => None,
                    },
                    span: v.span,
                });
            }
            let concrete = EnumDef {
                is_pub: e.is_pub,
                name: e.name.clone(),
                type_params: Vec::new(),
                variants,
                span: e.span,
            };
            self.concrete_enums
                .insert(concrete.name.clone(), concrete.clone());
            self.out_enums.push(Item::Enum(concrete));
        }

        let mut prepared_externs = Vec::with_capacity(root_externs.len());
        for eb in root_externs {
            let mut fns = Vec::with_capacity(eb.fns.len());
            for f in eb.fns {
                let mut params = Vec::with_capacity(f.params.len());
                let mut param_tys = Vec::with_capacity(f.params.len());
                for p in &f.params {
                    let pty = self.monomorphize_type(&p.ty, &empty_subst)?;
                    param_tys.push(pty.clone());
                    params.push(Param {
                        name: p.name.clone(),
                        mutable: p.mutable,
                        ty: pty,
                        span: p.span,
                    });
                }
                let ret_ty = match &f.ret_ty {
                    Some(t) => Some(self.monomorphize_type(t, &empty_subst)?),
                    None => None,
                };
                let eff_ret = ret_ty.clone().unwrap_or_else(|| unit_type(f.span));
                self.concrete_fn_sigs
                    .insert(f.name.clone(), (param_tys, eff_ret));
                fns.push((f, params, ret_ty));
            }
            prepared_externs.push((eb.abi, eb.span, fns));
        }

        let mut prepared_impls = Vec::with_capacity(root_impls.len());
        for imp in root_impls {
            let mut methods = Vec::with_capacity(imp.methods.len());
            for m in imp.methods {
                let (params, ret_ty) =
                    self.prepare_fn_sig(&format!("{}::{}", imp.target, m.name), &m, &empty_subst)?;
                methods.push((m, params, ret_ty));
            }
            prepared_impls.push((imp.target, imp.span, methods));
        }

        let mut prepared_fns = Vec::with_capacity(root_fns.len());
        for f in root_fns {
            let (params, ret_ty) = self.prepare_fn_sig(&f.name, &f, &empty_subst)?;
            prepared_fns.push((f, params, ret_ty));
        }

        // Phase 3: Rewrite bodies & contracts of all non-generic root items.
        for (c, ty) in mono_root_consts {
            let locals = HashMap::new();
            let ctx = RewriteCtx {
                subst: &empty_subst,
                locals: &locals,
                fn_ret_ty: &ty,
            };
            let value = self.rewrite_expr(&c.value, ctx, Some(&ty))?;
            self.out_consts.push(Item::Const(ConstDef {
                is_pub: c.is_pub,
                name: c.name,
                ty,
                value,
                span: c.span,
            }));
        }

        for (abi, span, fns) in prepared_externs {
            let mut out_ext_fns = Vec::with_capacity(fns.len());
            for (f, params, ret_ty) in fns {
                let mut locals = HashMap::new();
                for p in &params {
                    locals.insert(p.name.clone(), p.ty.clone());
                }
                let eff_ret = ret_ty.clone().unwrap_or_else(|| unit_type(f.span));
                let ctx = RewriteCtx {
                    subst: &empty_subst,
                    locals: &locals,
                    fn_ret_ty: &eff_ret,
                };
                let contracts = self.rewrite_contracts(&f.contracts, ctx)?;
                out_ext_fns.push(ExternFnDecl {
                    is_pub: f.is_pub,
                    name: f.name,
                    link_name: f.link_name,
                    params,
                    ret_ty,
                    contracts,
                    span: f.span,
                });
            }
            self.out_externs.push(Item::ExternBlock(ExternBlock {
                abi,
                fns: out_ext_fns,
                span,
            }));
        }

        for (target, span, methods) in prepared_impls {
            let mut out_methods = Vec::with_capacity(methods.len());
            for (m, params, ret_ty) in methods {
                out_methods.push(self.rewrite_fn_with_sig(
                    &m,
                    m.name.clone(),
                    params,
                    ret_ty,
                    &empty_subst,
                )?);
            }
            self.out_impls.push(Item::Impl(ImplBlock {
                type_params: Vec::new(),
                target,
                type_args: Vec::new(),
                methods: out_methods,
                span,
            }));
        }

        for (f, params, ret_ty) in prepared_fns {
            let rewritten =
                self.rewrite_fn_with_sig(&f, f.name.clone(), params, ret_ty, &empty_subst)?;
            self.out_fns.push(Item::Function(rewritten));
        }

        // Phase 4: Drain worklist to fixed point.
        while let Some(item) = self.worklist.pop_front() {
            match item {
                WorkItem::Impl {
                    target_mangled,
                    impl_block,
                    subst,
                } => {
                    let mut methods = Vec::new();
                    for m in &impl_block.methods {
                        if !m.type_params.is_empty() {
                            continue;
                        }
                        let (params, ret_ty) = self.prepare_fn_sig(
                            &format!("{target_mangled}::{}", m.name),
                            m,
                            &subst,
                        )?;
                        methods.push(self.rewrite_fn_with_sig(
                            m,
                            m.name.clone(),
                            params,
                            ret_ty,
                            &subst,
                        )?);
                    }
                    if !methods.is_empty() {
                        self.out_impls.push(Item::Impl(ImplBlock {
                            type_params: Vec::new(),
                            target: target_mangled,
                            type_args: Vec::new(),
                            methods,
                            span: impl_block.span,
                        }));
                    }
                }
                WorkItem::Fn {
                    template_name,
                    mangled_name,
                    subst,
                } => {
                    let template = self.generic_fns[&template_name].clone();
                    let (params, ret_ty) = self.prepare_fn_sig(&mangled_name, &template, &subst)?;
                    let rewritten =
                        self.rewrite_fn_with_sig(&template, mangled_name, params, ret_ty, &subst)?;
                    self.out_fns.push(Item::Function(rewritten));
                }
                WorkItem::Method {
                    target_mangled,
                    method_template,
                    mangled_method_name,
                    subst,
                } => {
                    let qname = format!("{target_mangled}::{mangled_method_name}");
                    let (params, ret_ty) = self.prepare_fn_sig(&qname, &method_template, &subst)?;
                    let rewritten = self.rewrite_fn_with_sig(
                        &method_template,
                        mangled_method_name,
                        params,
                        ret_ty,
                        &subst,
                    )?;
                    self.out_impls.push(Item::Impl(ImplBlock {
                        type_params: Vec::new(),
                        target: target_mangled,
                        type_args: Vec::new(),
                        methods: vec![rewritten],
                        span: method_template.span,
                    }));
                }
            }
        }

        // Phase 5: Assemble output program in deterministic order.
        let mut items = Vec::with_capacity(
            self.out_consts.len()
                + self.out_externs.len()
                + self.out_structs.len()
                + self.out_enums.len()
                + self.out_impls.len()
                + self.out_fns.len(),
        );
        items.append(&mut self.out_consts);
        items.append(&mut self.out_externs);
        items.append(&mut self.out_structs);
        items.append(&mut self.out_enums);
        items.append(&mut self.out_impls);
        items.append(&mut self.out_fns);

        Ok(Program { items })
    }

    fn bump_instantiation_budget(&mut self, what: &str, span: Span) -> Result<(), Diagnostic> {
        self.total_instantiations += 1;
        if self.total_instantiations > MAX_INSTANTIATIONS {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!(
                    "generic instantiation limit ({MAX_INSTANTIATIONS}) exceeded while instantiating '{what}' (possible infinite generic recursion)"
                ),
            ));
        }
        Ok(())
    }

    fn check_args_depth(args: &[TypeExpr], what: &str, span: Span) -> Result<(), Diagnostic> {
        for arg in args {
            if type_depth(arg) > MAX_TYPE_DEPTH {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "generic type nesting depth ({MAX_TYPE_DEPTH}) exceeded while instantiating '{what}' (possible infinite generic recursion)"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Substitutes `subst` into `ty` and instantiates any user generic types encountered.
    fn monomorphize_type(
        &mut self,
        ty: &TypeExpr,
        subst: &HashMap<String, TypeExpr>,
    ) -> Result<TypeExpr, Diagnostic> {
        let substituted = substitute_type(ty, subst);
        self.monomorphize_substituted_type(&substituted)
    }

    fn monomorphize_substituted_type(&mut self, ty: &TypeExpr) -> Result<TypeExpr, Diagnostic> {
        match &ty.kind {
            TypeExprKind::Unit => Ok(ty.clone()),
            TypeExprKind::Named(name) => {
                if self.generic_structs.contains_key(name) || self.generic_enums.contains_key(name)
                {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(ty.span),
                        format!("generic type '{name}' requires type arguments"),
                    ));
                }
                Ok(ty.clone())
            }
            TypeExprKind::Generic(name, args) => {
                let mut mono_args = Vec::with_capacity(args.len());
                for a in args {
                    mono_args.push(self.monomorphize_substituted_type(a)?);
                }
                if name == "HeapPtr" {
                    if mono_args.len() != 1 {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(ty.span),
                            format!(
                                "HeapPtr expects exactly 1 type argument, found {}",
                                mono_args.len()
                            ),
                        ));
                    }
                    return Ok(TypeExpr {
                        kind: TypeExprKind::Generic("HeapPtr".to_string(), mono_args),
                        span: ty.span,
                    });
                }
                let mangled = self.request_type(name, &mono_args, ty.span)?;
                Ok(TypeExpr {
                    kind: TypeExprKind::Named(mangled),
                    span: ty.span,
                })
            }
            TypeExprKind::Array(elem, len) => Ok(TypeExpr {
                kind: TypeExprKind::Array(
                    Box::new(self.monomorphize_substituted_type(elem)?),
                    len.clone(),
                ),
                span: ty.span,
            }),
            TypeExprKind::Ref { inner, mutable } => Ok(TypeExpr {
                kind: TypeExprKind::Ref {
                    inner: Box::new(self.monomorphize_substituted_type(inner)?),
                    mutable: *mutable,
                },
                span: ty.span,
            }),
            TypeExprKind::SliceRef { elem, mutable } => Ok(TypeExpr {
                kind: TypeExprKind::SliceRef {
                    elem: Box::new(self.monomorphize_substituted_type(elem)?),
                    mutable: *mutable,
                },
                span: ty.span,
            }),
        }
    }

    fn request_type(
        &mut self,
        base_name: &str,
        concrete_args: &[TypeExpr],
        span: Span,
    ) -> Result<String, Diagnostic> {
        let mut mono_args = Vec::with_capacity(concrete_args.len());
        for a in concrete_args {
            mono_args.push(self.monomorphize_substituted_type(a)?);
        }

        let mangled = mangle_name(base_name, &mono_args);
        Self::check_args_depth(&mono_args, &mangled, span)?;

        if self.instantiated_types.contains(&mangled) {
            return Ok(mangled);
        }

        if let Some(template) = self.generic_structs.get(base_name).cloned() {
            if template.type_params.len() != mono_args.len() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "struct '{base_name}' expects {} type argument(s), found {}",
                        template.type_params.len(),
                        mono_args.len()
                    ),
                ));
            }
            self.bump_instantiation_budget(&mangled, span)?;
            self.instantiated_types.insert(mangled.clone());
            self.reverse_generic_map
                .insert(mangled.clone(), (base_name.to_string(), mono_args.clone()));

            let subst = build_subst(&template.type_params, &mono_args);
            let mut fields = Vec::with_capacity(template.fields.len());
            for f in &template.fields {
                fields.push(FieldDef {
                    is_pub: f.is_pub,
                    name: f.name.clone(),
                    ty: self.monomorphize_type(&f.ty, &subst)?,
                    span: f.span,
                });
            }
            let concrete = StructDef {
                is_pub: template.is_pub,
                name: mangled.clone(),
                def_module: template.def_module.clone(),
                type_params: Vec::new(),
                fields,
                span: template.span,
            };
            self.concrete_structs
                .insert(mangled.clone(), concrete.clone());
            self.out_structs.push(Item::Struct(concrete));
            self.schedule_matching_impls(base_name, &mangled, &mono_args)?;
            return Ok(mangled);
        }

        if let Some(template) = self.generic_enums.get(base_name).cloned() {
            if template.type_params.len() != mono_args.len() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "enum '{base_name}' expects {} type argument(s), found {}",
                        template.type_params.len(),
                        mono_args.len()
                    ),
                ));
            }
            self.bump_instantiation_budget(&mangled, span)?;
            self.instantiated_types.insert(mangled.clone());
            self.reverse_generic_map
                .insert(mangled.clone(), (base_name.to_string(), mono_args.clone()));

            let subst = build_subst(&template.type_params, &mono_args);
            let mut variants = Vec::with_capacity(template.variants.len());
            for v in &template.variants {
                variants.push(VariantDef {
                    name: v.name.clone(),
                    payload: match &v.payload {
                        Some(t) => Some(self.monomorphize_type(t, &subst)?),
                        None => None,
                    },
                    span: v.span,
                });
            }
            let concrete = EnumDef {
                is_pub: template.is_pub,
                name: mangled.clone(),
                type_params: Vec::new(),
                variants,
                span: template.span,
            };
            self.concrete_enums
                .insert(mangled.clone(), concrete.clone());
            self.out_enums.push(Item::Enum(concrete));
            self.schedule_matching_impls(base_name, &mangled, &mono_args)?;
            return Ok(mangled);
        }

        if self.concrete_structs.contains_key(base_name)
            || self.concrete_enums.contains_key(base_name)
        {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("type '{base_name}' is not generic and does not accept type arguments"),
            ));
        }

        Err(Diagnostic::new(
            DiagStage::TypeCheck,
            Some(span),
            format!("unknown generic type '{base_name}'"),
        ))
    }

    fn schedule_matching_impls(
        &mut self,
        base_name: &str,
        target_mangled: &str,
        mono_args: &[TypeExpr],
    ) -> Result<(), Diagnostic> {
        let Some(impls) = self.generic_impls.get(base_name).cloned() else {
            return Ok(());
        };
        for imp in impls {
            if let Some(subst) = self.match_impl_header(&imp, mono_args) {
                for m in &imp.methods {
                    if m.type_params.is_empty() {
                        let qname = format!("{target_mangled}::{}", m.name);
                        let _ = self.prepare_fn_sig(&qname, m, &subst)?;
                    }
                }
                self.worklist.push_back(WorkItem::Impl {
                    target_mangled: target_mangled.to_string(),
                    impl_block: imp,
                    subst,
                });
            }
        }
        Ok(())
    }

    fn match_impl_header(
        &self,
        imp: &ImplBlock,
        concrete_args: &[TypeExpr],
    ) -> Option<HashMap<String, TypeExpr>> {
        if imp.type_args.len() != concrete_args.len() {
            return None;
        }
        let mut bindings = HashMap::new();
        for (pat, conc) in imp.type_args.iter().zip(concrete_args.iter()) {
            if !self.unify_type(pat, conc, &imp.type_params, &mut bindings) {
                return None;
            }
        }
        if imp.type_params.iter().all(|tp| bindings.contains_key(tp)) {
            Some(bindings)
        } else {
            None
        }
    }

    fn request_fn(
        &mut self,
        template_name: &str,
        concrete_args: &[TypeExpr],
        span: Span,
    ) -> Result<String, Diagnostic> {
        let mut mono_args = Vec::with_capacity(concrete_args.len());
        for a in concrete_args {
            mono_args.push(self.monomorphize_substituted_type(a)?);
        }

        let template = self
            .generic_fns
            .get(template_name)
            .cloned()
            .ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("unknown generic function '{template_name}'"),
                )
            })?;
        if template.type_params.len() != mono_args.len() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!(
                    "function '{template_name}' expects {} type argument(s), found {}",
                    template.type_params.len(),
                    mono_args.len()
                ),
            ));
        }

        let mangled = mangle_name(template_name, &mono_args);
        Self::check_args_depth(&mono_args, &mangled, span)?;

        if self.instantiated_fns.contains(&mangled) {
            return Ok(mangled);
        }

        self.bump_instantiation_budget(&mangled, span)?;
        self.instantiated_fns.insert(mangled.clone());
        let subst = build_subst(&template.type_params, &mono_args);
        let _ = self.prepare_fn_sig(&mangled, &template, &subst)?;
        self.worklist.push_back(WorkItem::Fn {
            template_name: template_name.to_string(),
            mangled_name: mangled.clone(),
            subst,
        });
        Ok(mangled)
    }

    fn find_generic_method_template(
        &self,
        target_mangled: &str,
        method_name: &str,
    ) -> Option<(FnDef, HashMap<String, TypeExpr>)> {
        if let Some(m) = self
            .concrete_impl_generic_methods
            .get(&(target_mangled.to_string(), method_name.to_string()))
        {
            return Some((m.clone(), HashMap::new()));
        }
        let (base, concrete_args) = self.reverse_generic_map.get(target_mangled)?;
        let impls = self.generic_impls.get(base)?;
        for imp in impls {
            if let Some(impl_subst) = self.match_impl_header(imp, concrete_args) {
                for m in &imp.methods {
                    if m.name == method_name && !m.type_params.is_empty() {
                        return Some((m.clone(), impl_subst));
                    }
                }
            }
        }
        None
    }

    fn request_method(
        &mut self,
        target_mangled: &str,
        method_name: &str,
        method_args: &[TypeExpr],
        span: Span,
    ) -> Result<String, Diagnostic> {
        let mut mono_args = Vec::with_capacity(method_args.len());
        for a in method_args {
            mono_args.push(self.monomorphize_substituted_type(a)?);
        }
        let (template, mut subst) = self
            .find_generic_method_template(target_mangled, method_name)
            .ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "method '{target_mangled}::{method_name}' does not accept generic type arguments"
                    ),
                )
            })?;
        if template.type_params.len() != mono_args.len() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!(
                    "method '{target_mangled}::{method_name}' expects {} type argument(s), found {}",
                    template.type_params.len(),
                    mono_args.len()
                ),
            ));
        }

        let mangled_method = mangle_name(method_name, &mono_args);
        let full_label = format!("{target_mangled}::{mangled_method}");
        Self::check_args_depth(&mono_args, &full_label, span)?;

        let key = (target_mangled.to_string(), mangled_method.clone());
        if self.instantiated_methods.contains(&key) {
            return Ok(mangled_method);
        }

        self.bump_instantiation_budget(&full_label, span)?;
        self.instantiated_methods.insert(key);
        for (tp, arg) in template.type_params.iter().zip(mono_args.iter()) {
            subst.insert(tp.clone(), arg.clone());
        }
        let _ = self.prepare_fn_sig(&full_label, &template, &subst)?;
        self.worklist.push_back(WorkItem::Method {
            target_mangled: target_mangled.to_string(),
            method_template: Box::new(template),
            mangled_method_name: mangled_method.clone(),
            subst,
        });
        Ok(mangled_method)
    }

    fn prepare_fn_sig(
        &mut self,
        qname: &str,
        f: &FnDef,
        subst: &HashMap<String, TypeExpr>,
    ) -> Result<(Vec<Param>, Option<TypeExpr>), Diagnostic> {
        let mut params = Vec::with_capacity(f.params.len());
        let mut param_tys = Vec::with_capacity(f.params.len());
        for p in &f.params {
            let pty = self.monomorphize_type(&p.ty, subst)?;
            param_tys.push(pty.clone());
            params.push(Param {
                name: p.name.clone(),
                mutable: p.mutable,
                ty: pty,
                span: p.span,
            });
        }
        let ret_ty = match &f.ret_ty {
            Some(t) => Some(self.monomorphize_type(t, subst)?),
            None => None,
        };
        let eff_ret = ret_ty.clone().unwrap_or_else(|| unit_type(f.span));
        self.concrete_fn_sigs
            .insert(qname.to_string(), (param_tys, eff_ret));
        Ok((params, ret_ty))
    }

    fn rewrite_fn_with_sig(
        &mut self,
        f: &FnDef,
        name: String,
        params: Vec<Param>,
        ret_ty: Option<TypeExpr>,
        subst: &HashMap<String, TypeExpr>,
    ) -> Result<FnDef, Diagnostic> {
        let mut locals = HashMap::new();
        for p in &params {
            locals.insert(p.name.clone(), p.ty.clone());
        }
        let eff_ret = ret_ty.clone().unwrap_or_else(|| unit_type(f.span));
        let ctx = RewriteCtx {
            subst,
            locals: &locals,
            fn_ret_ty: &eff_ret,
        };
        let contracts = self.rewrite_contracts(&f.contracts, ctx)?;
        let body = self.rewrite_block(&f.body, ctx, Some(&eff_ret))?;
        Ok(FnDef {
            is_pub: f.is_pub,
            name,
            def_module: f.def_module.clone(),
            type_params: Vec::new(),
            is_total: f.is_total,
            is_test: f.is_test,
            params,
            ret_ty,
            contracts,
            body,
            span: f.span,
        })
    }

    fn rewrite_contracts(
        &mut self,
        c: &FnContracts,
        ctx: RewriteCtx<'_>,
    ) -> Result<FnContracts, Diagnostic> {
        let mut ensures_locals = ctx.locals.clone();
        ensures_locals.insert("result".to_string(), ctx.fn_ret_ty.clone());
        let ensures_ctx = ctx.with_locals(&ensures_locals);
        Ok(FnContracts {
            requires: self.rewrite_clauses(&c.requires, ctx)?,
            ensures: self.rewrite_clauses(&c.ensures, ensures_ctx)?,
            decreases: self.rewrite_clauses(&c.decreases, ctx)?,
        })
    }

    fn rewrite_clauses(
        &mut self,
        clauses: &[ContractClause],
        ctx: RewriteCtx<'_>,
    ) -> Result<Vec<ContractClause>, Diagnostic> {
        let mut out = Vec::with_capacity(clauses.len());
        for cl in clauses {
            out.push(ContractClause {
                expr: self.rewrite_expr(&cl.expr, ctx, None)?,
                span: cl.span,
            });
        }
        Ok(out)
    }

    fn rewrite_block(
        &mut self,
        b: &Block,
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
    ) -> Result<Block, Diagnostic> {
        let mut locals = ctx.locals.clone();
        let mut stmts = Vec::with_capacity(b.stmts.len());
        for s in &b.stmts {
            stmts.push(self.rewrite_stmt(s, ctx.subst, &mut locals, ctx.fn_ret_ty)?);
        }
        let tail_ctx = ctx.with_locals(&locals);
        let tail = match &b.tail {
            Some(t) => Some(Box::new(self.rewrite_expr(t, tail_ctx, expected)?)),
            None => None,
        };
        Ok(Block {
            stmts,
            tail,
            is_unsafe: b.is_unsafe,
            span: b.span,
        })
    }

    fn rewrite_stmt(
        &mut self,
        s: &Stmt,
        subst: &HashMap<String, TypeExpr>,
        locals: &mut HashMap<String, TypeExpr>,
        fn_ret_ty: &TypeExpr,
    ) -> Result<Stmt, Diagnostic> {
        let kind = match &s.kind {
            StmtKind::Let {
                name,
                mutable,
                ty,
                init,
            } => {
                let mono_ty = match ty {
                    Some(t) => Some(self.monomorphize_type(t, subst)?),
                    None => None,
                };
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                let rinit = self.rewrite_expr(init, ctx, mono_ty.as_ref())?;
                if let Some(ref t) = mono_ty {
                    locals.insert(name.clone(), t.clone());
                } else if let Some(inferred) = self.infer_expr_type(&rinit, locals) {
                    locals.insert(name.clone(), inferred);
                }
                StmtKind::Let {
                    name: name.clone(),
                    mutable: *mutable,
                    ty: mono_ty,
                    init: rinit,
                }
            }
            StmtKind::Assign { target, op, value } => {
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                let rtarget = self.rewrite_expr(target, ctx, None)?;
                let target_ty = self.infer_expr_type(&rtarget, locals);
                let rvalue = self.rewrite_expr(value, ctx, target_ty.as_ref())?;
                StmtKind::Assign {
                    target: rtarget,
                    op: *op,
                    value: rvalue,
                }
            }
            StmtKind::Return(opt) => {
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                StmtKind::Return(match opt {
                    Some(e) => Some(self.rewrite_expr(e, ctx, Some(fn_ret_ty))?),
                    None => None,
                })
            }
            StmtKind::Break => StmtKind::Break,
            StmtKind::Continue => StmtKind::Continue,
            StmtKind::While {
                cond,
                invariants,
                decreases,
                body,
            } => {
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                StmtKind::While {
                    cond: self.rewrite_expr(cond, ctx, Some(&named_type("bool", cond.span)))?,
                    invariants: self.rewrite_clauses(invariants, ctx)?,
                    decreases: self.rewrite_clauses(decreases, ctx)?,
                    body: self.rewrite_block(body, ctx, None)?,
                }
            }
            StmtKind::For {
                var,
                start,
                end,
                invariants,
                body,
            } => {
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                let rstart = self.rewrite_expr(start, ctx, None)?;
                let rend = self.rewrite_expr(end, ctx, None)?;
                let iter_ty = if !matches!(rstart.kind, ExprKind::IntLit(_))
                    && let Some(t) = self.infer_expr_type(&rstart, locals)
                {
                    t
                } else if !matches!(rend.kind, ExprKind::IntLit(_))
                    && let Some(t) = self.infer_expr_type(&rend, locals)
                {
                    t
                } else {
                    named_type("usize", s.span)
                };
                let mut inner_locals = locals.clone();
                inner_locals.insert(var.clone(), iter_ty);
                let inner_ctx = RewriteCtx {
                    subst,
                    locals: &inner_locals,
                    fn_ret_ty,
                };
                StmtKind::For {
                    var: var.clone(),
                    start: rstart,
                    end: rend,
                    invariants: self.rewrite_clauses(invariants, inner_ctx)?,
                    body: self.rewrite_block(body, inner_ctx, None)?,
                }
            }
            StmtKind::Assert(e) => {
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                StmtKind::Assert(self.rewrite_expr(e, ctx, None)?)
            }
            StmtKind::Assume(e) => {
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                StmtKind::Assume(self.rewrite_expr(e, ctx, None)?)
            }
            StmtKind::Expr(e) => {
                let ctx = RewriteCtx {
                    subst,
                    locals,
                    fn_ret_ty,
                };
                StmtKind::Expr(self.rewrite_expr(e, ctx, None)?)
            }
        };
        Ok(Stmt { kind, span: s.span })
    }

    fn rewrite_expr(
        &mut self,
        e: &Expr,
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
    ) -> Result<Expr, Diagnostic> {
        let kind = match &e.kind {
            ExprKind::IntLit(v) => ExprKind::IntLit(*v),
            ExprKind::ByteLit(b) => ExprKind::ByteLit(*b),
            ExprKind::FloatLit(v) => ExprKind::FloatLit(*v),
            ExprKind::BoolLit(b) => ExprKind::BoolLit(*b),
            ExprKind::StrLit(s) => ExprKind::StrLit(s.clone()),
            ExprKind::UnitLit => ExprKind::UnitLit,
            ExprKind::Ident(name) => {
                if let Some((enum_base, variant)) = name.rsplit_once("::")
                    && self.generic_enums.contains_key(enum_base)
                {
                    let mangled_enum =
                        self.infer_generic_enum_from_expected(enum_base, expected, e.span)?;
                    ExprKind::Ident(format!("{mangled_enum}::{variant}"))
                } else {
                    ExprKind::Ident(name.clone())
                }
            }
            ExprKind::EnumUnit {
                enum_name,
                type_args,
                variant,
            } => {
                let mono_args = self.monomorphize_type_list(type_args, ctx.subst)?;
                let mangled_enum = self.request_type(enum_name, &mono_args, e.span)?;
                ExprKind::Ident(format!("{mangled_enum}::{variant}"))
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if self.is_untyped_generic_enum_unit(lhs) {
                    let rrhs = self.rewrite_expr(rhs, ctx, None)?;
                    let rhs_ty = self.infer_expr_type(&rrhs, ctx.locals);
                    let rlhs = self.rewrite_expr(lhs, ctx, rhs_ty.as_ref())?;
                    ExprKind::Binary {
                        op: *op,
                        lhs: Box::new(rlhs),
                        rhs: Box::new(rrhs),
                    }
                } else {
                    let rlhs = self.rewrite_expr(lhs, ctx, None)?;
                    let lhs_ty = if matches!(op, BinOp::Eq | BinOp::Ne) {
                        self.infer_expr_type(&rlhs, ctx.locals)
                    } else {
                        None
                    };
                    let rrhs = self.rewrite_expr(rhs, ctx, lhs_ty.as_ref())?;
                    ExprKind::Binary {
                        op: *op,
                        lhs: Box::new(rlhs),
                        rhs: Box::new(rrhs),
                    }
                }
            }
            ExprKind::Unary { op, expr } => {
                let inner_exp = match (op, expected.map(|t| &t.kind)) {
                    (UnaryOp::Ref | UnaryOp::RefMut, Some(TypeExprKind::Ref { inner, .. })) => {
                        Some(inner.as_ref())
                    }
                    (UnaryOp::Ref | UnaryOp::RefMut, Some(TypeExprKind::SliceRef { .. }))
                        if matches!(
                            expr.kind,
                            ExprKind::ArrayLit(_) | ExprKind::ArrayRepeat { .. }
                        ) =>
                    {
                        expected
                    }
                    _ => None,
                };
                ExprKind::Unary {
                    op: *op,
                    expr: Box::new(self.rewrite_expr(expr, ctx, inner_exp)?),
                }
            }
            ExprKind::Cast { expr, ty } => {
                let mono_ty = self.monomorphize_type(ty, ctx.subst)?;
                ExprKind::Cast {
                    expr: Box::new(self.rewrite_expr(expr, ctx, None)?),
                    ty: mono_ty,
                }
            }
            ExprKind::AssocCall {
                type_name,
                type_args,
                member,
                method_type_args,
                args,
            } => {
                let mono_targs = self.monomorphize_type_list(type_args, ctx.subst)?;
                let mangled_type = self.request_type(type_name, &mono_targs, e.span)?;

                if let Some(en) = self.concrete_enums.get(&mangled_type).cloned()
                    && let Some(variant) = en.variants.iter().find(|v| v.name == *member)
                {
                    if !method_type_args.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(e.span),
                            format!(
                                "enum variant '{type_name}::{member}' does not accept method type arguments"
                            ),
                        ));
                    }
                    let mut rargs = Vec::with_capacity(args.len());
                    for (i, a) in args.iter().enumerate() {
                        let aexp = if i == 0 {
                            variant.payload.as_ref()
                        } else {
                            None
                        };
                        rargs.push(self.rewrite_expr(a, ctx, aexp)?);
                    }
                    ExprKind::Call {
                        callee: format!("{mangled_type}::{member}"),
                        type_args: Vec::new(),
                        args: rargs,
                    }
                } else if !method_type_args.is_empty()
                    || self
                        .find_generic_method_template(&mangled_type, member)
                        .is_some()
                {
                    let (mangled_method, rargs) = self.rewrite_generic_method_call(
                        (&mangled_type, member, false),
                        method_type_args,
                        args,
                        ctx,
                        expected,
                        e.span,
                    )?;
                    ExprKind::Call {
                        callee: format!("{mangled_type}::{mangled_method}"),
                        type_args: Vec::new(),
                        args: rargs,
                    }
                } else {
                    let callee = format!("{mangled_type}::{member}");
                    let rargs = self.rewrite_args_with_sig(&callee, args, false, ctx)?;
                    ExprKind::Call {
                        callee,
                        type_args: Vec::new(),
                        args: rargs,
                    }
                }
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => self.rewrite_call(callee, type_args, args, ctx, expected, e.span)?,
            ExprKind::MethodCall {
                receiver,
                method,
                type_args,
                args,
            } => {
                let rrecv = self.rewrite_expr(receiver, ctx, None)?;
                let target_name = self
                    .infer_expr_type(&rrecv, ctx.locals)
                    .and_then(|t| peel_ref_target(&t));

                if let Some(ref target) = target_name
                    && (!type_args.is_empty()
                        || self.find_generic_method_template(target, method).is_some())
                {
                    let (mangled_method, rargs) = self.rewrite_generic_method_call(
                        (target, method, true),
                        type_args,
                        args,
                        ctx,
                        expected,
                        e.span,
                    )?;
                    ExprKind::MethodCall {
                        receiver: Box::new(rrecv),
                        method: mangled_method,
                        type_args: Vec::new(),
                        args: rargs,
                    }
                } else {
                    if !type_args.is_empty() {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(e.span),
                            format!(
                                "method '{method}' does not accept generic type arguments (or receiver type is unknown)"
                            ),
                        ));
                    }
                    let rargs = if let Some(ref target) = target_name {
                        let qname = format!("{target}::{method}");
                        self.rewrite_args_with_sig(&qname, args, true, ctx)?
                    } else {
                        let mut out = Vec::with_capacity(args.len());
                        for a in args {
                            out.push(self.rewrite_expr(a, ctx, None)?);
                        }
                        out
                    };
                    ExprKind::MethodCall {
                        receiver: Box::new(rrecv),
                        method: method.clone(),
                        type_args: Vec::new(),
                        args: rargs,
                    }
                }
            }
            ExprKind::Field { base, field } => ExprKind::Field {
                base: Box::new(self.rewrite_expr(base, ctx, None)?),
                field: field.clone(),
            },
            ExprKind::Index { base, index } => ExprKind::Index {
                base: Box::new(self.rewrite_expr(base, ctx, None)?),
                index: Box::new(self.rewrite_expr(
                    index,
                    ctx,
                    Some(&named_type("usize", index.span)),
                )?),
            },
            ExprKind::Slice { base, start, end } => ExprKind::Slice {
                base: Box::new(self.rewrite_expr(base, ctx, None)?),
                start: match start {
                    Some(s) => Some(Box::new(self.rewrite_expr(
                        s,
                        ctx,
                        Some(&named_type("usize", s.span)),
                    )?)),
                    None => None,
                },
                end: match end {
                    Some(x) => Some(Box::new(self.rewrite_expr(
                        x,
                        ctx,
                        Some(&named_type("usize", x.span)),
                    )?)),
                    None => None,
                },
            },
            ExprKind::ArrayLit(xs) => {
                let elem_exp = expected.and_then(|t| match &t.kind {
                    TypeExprKind::Array(elem, _) | TypeExprKind::SliceRef { elem, .. } => {
                        Some(elem.as_ref())
                    }
                    _ => None,
                });
                let mut rxs = Vec::with_capacity(xs.len());
                for x in xs {
                    rxs.push(self.rewrite_expr(x, ctx, elem_exp)?);
                }
                ExprKind::ArrayLit(rxs)
            }
            ExprKind::ArrayRepeat { elem, count } => {
                let elem_exp = expected.and_then(|t| match &t.kind {
                    TypeExprKind::Array(el, _) | TypeExprKind::SliceRef { elem: el, .. } => {
                        Some(el.as_ref())
                    }
                    _ => None,
                });
                ExprKind::ArrayRepeat {
                    elem: Box::new(self.rewrite_expr(elem, ctx, elem_exp)?),
                    count: count.clone(),
                }
            }
            ExprKind::StructLit {
                name,
                type_args,
                fields,
            } => self.rewrite_struct_lit(name, type_args, fields, ctx, expected, e.span)?,
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let rcond = self.rewrite_expr(cond, ctx, Some(&named_type("bool", cond.span)))?;
                let rthen = self.rewrite_block(then_block, ctx, expected)?;
                let relse = match else_branch {
                    Some(eb) => Some(Box::new(self.rewrite_expr(eb, ctx, expected)?)),
                    None => None,
                };
                ExprKind::If {
                    cond: Box::new(rcond),
                    then_block: rthen,
                    else_branch: relse,
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let rscrut = self.rewrite_expr(scrutinee, ctx, None)?;
                let scrut_ty = self.infer_expr_type(&rscrut, ctx.locals);
                let mut rarms = Vec::with_capacity(arms.len());
                for arm in arms {
                    let mut arm_locals = ctx.locals.clone();
                    let pat = self.rewrite_pattern(
                        &arm.pattern,
                        ctx.subst,
                        scrut_ty.as_ref(),
                        &mut arm_locals,
                    )?;
                    let arm_ctx = ctx.with_locals(&arm_locals);
                    let rbody = self.rewrite_expr(&arm.body, arm_ctx, expected)?;
                    rarms.push(MatchArm {
                        pattern: pat,
                        body: rbody,
                        span: arm.span,
                    });
                }
                ExprKind::Match {
                    scrutinee: Box::new(rscrut),
                    arms: rarms,
                }
            }
            ExprKind::Block(b) => ExprKind::Block(self.rewrite_block(b, ctx, expected)?),
            ExprKind::Old(inner) => {
                ExprKind::Old(Box::new(self.rewrite_expr(inner, ctx, expected)?))
            }
            ExprKind::Forall {
                var,
                start,
                end,
                body,
            } => {
                let rstart = self.rewrite_expr(start, ctx, None)?;
                let rend = self.rewrite_expr(end, ctx, None)?;
                let mut q_locals = ctx.locals.clone();
                q_locals.insert(var.clone(), named_type("usize", e.span));
                let q_ctx = ctx.with_locals(&q_locals);
                let rbody = self.rewrite_expr(body, q_ctx, Some(&named_type("bool", body.span)))?;
                ExprKind::Forall {
                    var: var.clone(),
                    start: Box::new(rstart),
                    end: Box::new(rend),
                    body: Box::new(rbody),
                }
            }
        };
        Ok(Expr { kind, span: e.span })
    }

    fn rewrite_call(
        &mut self,
        callee: &str,
        type_args: &[TypeExpr],
        args: &[Expr],
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
        span: Span,
    ) -> Result<ExprKind, Diagnostic> {
        // 1. Built-in generic heap intrinsics: monomorphize type_args and keep Call intact for typeck.
        if is_heap_builtin(callee) {
            let mut mono_args = self.monomorphize_type_list(type_args, ctx.subst)?;
            let mut rargs = Vec::with_capacity(args.len());
            for (idx, a) in args.iter().enumerate() {
                let arg_exp = if callee == "heap_write" && idx == 2 {
                    mono_args.first()
                } else {
                    None
                };
                rargs.push(self.rewrite_expr(a, ctx, arg_exp)?);
                if idx == 0
                    && mono_args.is_empty()
                    && let Some(TypeExpr {
                        kind: TypeExprKind::Generic(name, ptr_args),
                        ..
                    }) = self.infer_expr_type(&rargs[0], ctx.locals)
                    && name == "HeapPtr"
                    && ptr_args.len() == 1
                {
                    mono_args = ptr_args;
                }
            }
            return Ok(ExprKind::Call {
                callee: callee.to_string(),
                type_args: mono_args,
                args: rargs,
            });
        }

        // 2. User generic standalone function: `foo::<T>(args)` or inferred `foo(args)`.
        if let Some(template) = self.generic_fns.get(callee).cloned() {
            let (mono_targs, pre_rewritten_args) = if !type_args.is_empty() {
                (self.monomorphize_type_list(type_args, ctx.subst)?, None)
            } else {
                let param_pats: Vec<TypeExpr> =
                    template.params.iter().map(|p| p.ty.clone()).collect();
                let ret_pat = template
                    .ret_ty
                    .clone()
                    .unwrap_or_else(|| unit_type(template.span));
                self.infer_call_type_args(
                    (callee, &template.type_params, &param_pats, &ret_pat),
                    args,
                    ctx,
                    expected,
                    span,
                )?
            };
            let mangled = self.request_fn(callee, &mono_targs, span)?;
            let rargs = match pre_rewritten_args {
                Some(ra) => ra,
                None => self.rewrite_args_with_sig(&mangled, args, false, ctx)?,
            };
            return Ok(ExprKind::Call {
                callee: mangled,
                type_args: Vec::new(),
                args: rargs,
            });
        }

        // 3. Path calls `Base::member(...)`:
        if let Some((base, member)) = callee.rsplit_once("::") {
            // 3a. Unqualified generic enum variant constructor: `Option::Some(v)`
            if let Some(en_template) = self.generic_enums.get(base).cloned() {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        format!(
                            "specify generic enum type arguments on '{base}' (e.g. '{base}::<T>::{member}(...)')"
                        ),
                    ));
                }
                if let Some(variant) = en_template.variants.iter().find(|v| v.name == member) {
                    let (mono_targs, pre_args) = self.infer_generic_enum_ctor_args(
                        &en_template,
                        variant,
                        args,
                        ctx,
                        expected,
                        span,
                    )?;
                    let mangled_enum = self.request_type(base, &mono_targs, span)?;
                    let payload_exp = self
                        .concrete_enums
                        .get(&mangled_enum)
                        .and_then(|e| e.variants.iter().find(|v| v.name == member))
                        .and_then(|v| v.payload.clone());
                    let rargs = match pre_args {
                        Some(ra) => ra,
                        None => {
                            let mut out = Vec::with_capacity(args.len());
                            for (i, a) in args.iter().enumerate() {
                                let exp = if i == 0 { payload_exp.as_ref() } else { None };
                                out.push(self.rewrite_expr(a, ctx, exp)?);
                            }
                            out
                        }
                    };
                    return Ok(ExprKind::Call {
                        callee: format!("{mangled_enum}::{member}"),
                        type_args: Vec::new(),
                        args: rargs,
                    });
                }
            }

            // 3b. Unqualified generic type static method: e.g. `let v: Vec<i64> = Vec::new();`
            if self.generic_structs.contains_key(base) || self.generic_enums.contains_key(base) {
                if let Some(mangled_type) =
                    self.try_infer_generic_static_call_target(base, member, args, ctx, expected)?
                {
                    if !type_args.is_empty()
                        || self
                            .find_generic_method_template(&mangled_type, member)
                            .is_some()
                    {
                        let (mangled_method, rargs) = self.rewrite_generic_method_call(
                            (&mangled_type, member, false),
                            type_args,
                            args,
                            ctx,
                            expected,
                            span,
                        )?;
                        return Ok(ExprKind::Call {
                            callee: format!("{mangled_type}::{mangled_method}"),
                            type_args: Vec::new(),
                            args: rargs,
                        });
                    }
                    let full = format!("{mangled_type}::{member}");
                    let rargs = self.rewrite_args_with_sig(&full, args, false, ctx)?;
                    return Ok(ExprKind::Call {
                        callee: full,
                        type_args: Vec::new(),
                        args: rargs,
                    });
                }
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot infer type arguments for '{base}::{member}'; specify explicitly as '{base}::<...>::{member}(...)'"
                    ),
                ));
            }

            // 3c. Generic associated method on a concrete type: `Foo::make::<i64>(x)`
            if self.find_generic_method_template(base, member).is_some() {
                let (mangled_method, rargs) = self.rewrite_generic_method_call(
                    (base, member, false),
                    type_args,
                    args,
                    ctx,
                    expected,
                    span,
                )?;
                return Ok(ExprKind::Call {
                    callee: format!("{base}::{mangled_method}"),
                    type_args: Vec::new(),
                    args: rargs,
                });
            }
        }

        // 4. Concrete function / non-generic enum constructor / builtin.
        if !type_args.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("function '{callee}' does not accept generic type arguments"),
            ));
        }

        let rargs = self.rewrite_args_with_sig(callee, args, false, ctx)?;
        Ok(ExprKind::Call {
            callee: callee.to_string(),
            type_args: Vec::new(),
            args: rargs,
        })
    }

    fn rewrite_generic_method_call(
        &mut self,
        target_info: (&str, &str, bool),
        explicit_type_args: &[TypeExpr],
        args: &[Expr],
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
        span: Span,
    ) -> Result<(String, Vec<Expr>), Diagnostic> {
        let (target_mangled, method_name, skip_self) = target_info;
        let (template, impl_subst) = self
            .find_generic_method_template(target_mangled, method_name)
            .ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "method '{target_mangled}::{method_name}' does not accept generic type arguments"
                    ),
                )
            })?;

        let (mono_margs, pre_args) = if !explicit_type_args.is_empty() {
            (
                self.monomorphize_type_list(explicit_type_args, ctx.subst)?,
                None,
            )
        } else {
            let skip = usize::from(skip_self);
            let param_pats: Vec<TypeExpr> = template
                .params
                .iter()
                .skip(skip)
                .map(|p| substitute_type(&p.ty, &impl_subst))
                .collect();
            let ret_pat = template
                .ret_ty
                .as_ref()
                .map(|t| substitute_type(t, &impl_subst))
                .unwrap_or_else(|| unit_type(template.span));
            let label = format!("{target_mangled}::{method_name}");
            self.infer_call_type_args(
                (&label, &template.type_params, &param_pats, &ret_pat),
                args,
                ctx,
                expected,
                span,
            )?
        };

        let mangled_method = self.request_method(target_mangled, method_name, &mono_margs, span)?;
        let qname = format!("{target_mangled}::{mangled_method}");
        let rargs = match pre_args {
            Some(ra) => ra,
            None => self.rewrite_args_with_sig(&qname, args, skip_self, ctx)?,
        };
        Ok((mangled_method, rargs))
    }

    fn rewrite_struct_lit(
        &mut self,
        name: &str,
        type_args: &[TypeExpr],
        fields: &[(String, Expr, Span)],
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
        span: Span,
    ) -> Result<ExprKind, Diagnostic> {
        if let Some(template) = self.generic_structs.get(name).cloned() {
            let (mangled, pre_fields) = if !type_args.is_empty() {
                let mono_args = self.monomorphize_type_list(type_args, ctx.subst)?;
                (self.request_type(name, &mono_args, span)?, None)
            } else if let Some(expected_args) = self.extract_expected_generic_args(name, expected) {
                (self.request_type(name, &expected_args, span)?, None)
            } else {
                // Pass 1: non-mutating pre-inference across fields (so clear fields bind `T`
                // before rewriting ambiguous fields like `Option::None`).
                let mut bindings = HashMap::new();
                for (fname, fval, _) in fields {
                    if let Some(field_def) = template.fields.iter().find(|f| f.name == *fname)
                        && let Some(val_ty) = self.infer_raw_expr_type(fval, ctx.subst, ctx.locals)
                    {
                        self.unify_type(
                            &field_def.ty,
                            &val_ty,
                            &template.type_params,
                            &mut bindings,
                        );
                    }
                }
                if template
                    .type_params
                    .iter()
                    .all(|tp| bindings.contains_key(tp))
                {
                    let inferred: Vec<TypeExpr> = template
                        .type_params
                        .iter()
                        .map(|tp| bindings[tp].clone())
                        .collect();
                    (self.request_type(name, &inferred, span)?, None)
                } else {
                    // Pass 2 fallback: rewrite fields first to resolve nested generic calls.
                    let mut rewritten_fields = Vec::with_capacity(fields.len());
                    for (fname, fval, fsp) in fields {
                        let rfval = self.rewrite_expr(fval, ctx, None)?;
                        if let Some(field_def) = template.fields.iter().find(|f| f.name == *fname)
                            && let Some(val_ty) = self.infer_expr_type(&rfval, ctx.locals)
                        {
                            self.unify_type(
                                &field_def.ty,
                                &val_ty,
                                &template.type_params,
                                &mut bindings,
                            );
                        }
                        rewritten_fields.push((fname.clone(), rfval, *fsp));
                    }
                    let mut inferred_args = Vec::with_capacity(template.type_params.len());
                    for tp in &template.type_params {
                        let ty = bindings.get(tp).cloned().ok_or_else(|| {
                            Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(span),
                                format!(
                                    "cannot infer type argument '{tp}' for struct '{name}'; specify explicitly as '{name}::<...> {{ ... }}'"
                                ),
                            )
                        })?;
                        inferred_args.push(ty);
                    }
                    let mangled = self.request_type(name, &inferred_args, span)?;
                    (mangled, Some(rewritten_fields))
                }
            };

            let rfields = match pre_fields {
                Some(rf) => rf,
                None => {
                    let field_tys: HashMap<String, TypeExpr> = self
                        .concrete_structs
                        .get(&mangled)
                        .map(|s| {
                            s.fields
                                .iter()
                                .map(|f| (f.name.clone(), f.ty.clone()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut out = Vec::with_capacity(fields.len());
                    for (fname, fval, fsp) in fields {
                        let fexp = field_tys.get(fname);
                        out.push((fname.clone(), self.rewrite_expr(fval, ctx, fexp)?, *fsp));
                    }
                    out
                }
            };
            return Ok(ExprKind::StructLit {
                name: mangled,
                type_args: Vec::new(),
                fields: rfields,
            });
        }

        if !type_args.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("struct '{name}' is not generic and does not accept type arguments"),
            ));
        }

        let field_tys: HashMap<String, TypeExpr> = self
            .concrete_structs
            .get(name)
            .map(|s| {
                s.fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut rfields = Vec::with_capacity(fields.len());
        for (fname, fval, fsp) in fields {
            let fexp = field_tys.get(fname);
            rfields.push((fname.clone(), self.rewrite_expr(fval, ctx, fexp)?, *fsp));
        }
        Ok(ExprKind::StructLit {
            name: name.to_string(),
            type_args: Vec::new(),
            fields: rfields,
        })
    }

    fn rewrite_pattern(
        &mut self,
        pat: &Pattern,
        subst: &HashMap<String, TypeExpr>,
        scrutinee_ty: Option<&TypeExpr>,
        arm_locals: &mut HashMap<String, TypeExpr>,
    ) -> Result<Pattern, Diagnostic> {
        let kind = match &pat.kind {
            PatternKind::Wildcard => PatternKind::Wildcard,
            PatternKind::IntLit(v) => PatternKind::IntLit(*v),
            PatternKind::ByteLit(b) => PatternKind::ByteLit(*b),
            PatternKind::BoolLit(b) => PatternKind::BoolLit(*b),
            PatternKind::Variant {
                enum_name,
                enum_type_args,
                variant,
                binding,
            } => {
                let resolved_enum = if !enum_type_args.is_empty() {
                    let Some(en) = enum_name else {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(pat.span),
                            "generic type arguments in pattern require an enum name",
                        ));
                    };
                    let mono_args = self.monomorphize_type_list(enum_type_args, subst)?;
                    Some(self.request_type(en, &mono_args, pat.span)?)
                } else if let Some(en) = enum_name {
                    if self.generic_enums.contains_key(en) {
                        if let Some(TypeExpr {
                            kind: TypeExprKind::Named(mangled),
                            ..
                        }) = scrutinee_ty
                            && self
                                .reverse_generic_map
                                .get(mangled)
                                .is_some_and(|(base, _)| base == en)
                        {
                            Some(mangled.clone())
                        } else if scrutinee_ty.is_none()
                            && self.generic_enums[en]
                                .variants
                                .iter()
                                .any(|v| v.name == *variant)
                        {
                            None
                        } else {
                            Some(en.clone())
                        }
                    } else {
                        Some(en.clone())
                    }
                } else {
                    None
                };

                if let Some(bname) = binding {
                    let concrete_enum_name = resolved_enum.as_deref().or_else(|| {
                        scrutinee_ty.and_then(|t| match &t.kind {
                            TypeExprKind::Named(n) => Some(n.as_str()),
                            _ => None,
                        })
                    });
                    if let Some(ename) = concrete_enum_name
                        && let Some(edef) = self.concrete_enums.get(ename)
                        && let Some(vdef) = edef.variants.iter().find(|v| v.name == *variant)
                        && let Some(ref pty) = vdef.payload
                    {
                        arm_locals.insert(bname.clone(), pty.clone());
                    }
                }

                PatternKind::Variant {
                    enum_name: resolved_enum,
                    enum_type_args: Vec::new(),
                    variant: variant.clone(),
                    binding: binding.clone(),
                }
            }
        };
        Ok(Pattern {
            kind,
            span: pat.span,
        })
    }

    fn rewrite_args_with_sig(
        &mut self,
        qname: &str,
        args: &[Expr],
        skip_self: bool,
        ctx: RewriteCtx<'_>,
    ) -> Result<Vec<Expr>, Diagnostic> {
        let param_tys = self.concrete_fn_sigs.get(qname).map(|(p, _)| p.clone());
        let skip = usize::from(skip_self);
        let mut rargs = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let exp = param_tys.as_ref().and_then(|ps| ps.get(i + skip));
            rargs.push(self.rewrite_expr(a, ctx, exp)?);
        }
        Ok(rargs)
    }

    fn monomorphize_type_list(
        &mut self,
        types: &[TypeExpr],
        subst: &HashMap<String, TypeExpr>,
    ) -> Result<Vec<TypeExpr>, Diagnostic> {
        let mut out = Vec::with_capacity(types.len());
        for t in types {
            out.push(self.monomorphize_type(t, subst)?);
        }
        Ok(out)
    }

    fn extract_expected_generic_args(
        &self,
        base_name: &str,
        expected: Option<&TypeExpr>,
    ) -> Option<Vec<TypeExpr>> {
        let exp = expected?;
        match &exp.kind {
            TypeExprKind::Generic(name, args) if name == base_name => Some(args.clone()),
            TypeExprKind::Named(mangled) => self
                .reverse_generic_map
                .get(mangled)
                .filter(|(base, _)| base == base_name)
                .map(|(_, args)| args.clone()),
            _ => None,
        }
    }

    fn infer_generic_enum_from_expected(
        &mut self,
        enum_base: &str,
        expected: Option<&TypeExpr>,
        span: Span,
    ) -> Result<String, Diagnostic> {
        if let Some(args) = self.extract_expected_generic_args(enum_base, expected) {
            return self.request_type(enum_base, &args, span);
        }
        Err(Diagnostic::new(
            DiagStage::TypeCheck,
            Some(span),
            format!(
                "cannot infer type arguments for generic enum '{enum_base}'; specify explicitly as '{enum_base}::<...>::Variant' or add a type annotation"
            ),
        ))
    }

    fn is_untyped_generic_enum_unit(&self, expr: &Expr) -> bool {
        if let ExprKind::Ident(name) = &expr.kind
            && let Some((base, _)) = name.rsplit_once("::")
        {
            return self.generic_enums.contains_key(base);
        }
        false
    }

    fn infer_generic_enum_ctor_args(
        &mut self,
        en_template: &EnumDef,
        variant: &VariantDef,
        args: &[Expr],
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
        span: Span,
    ) -> Result<(Vec<TypeExpr>, Option<Vec<Expr>>), Diagnostic> {
        if let Some(exp_args) = self.extract_expected_generic_args(&en_template.name, expected) {
            return Ok((exp_args, None));
        }

        let mut bindings = HashMap::new();
        let mut rewritten = Vec::with_capacity(args.len());
        for a in args {
            rewritten.push(self.rewrite_expr(a, ctx, None)?);
        }
        if let (Some(payload_ty), Some(arg0)) = (&variant.payload, rewritten.first())
            && let Some(arg_ty) = self.infer_expr_type(arg0, ctx.locals)
        {
            self.unify_type(payload_ty, &arg_ty, &en_template.type_params, &mut bindings);
        }
        let mut mono_args = Vec::with_capacity(en_template.type_params.len());
        for tp in &en_template.type_params {
            let ty = bindings.get(tp).cloned().ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot infer type argument '{tp}' for enum '{}::{}'; specify explicitly as '{}::<...>::{}(...)'",
                        en_template.name, variant.name, en_template.name, variant.name
                    ),
                )
            })?;
            mono_args.push(ty);
        }
        Ok((mono_args, Some(rewritten)))
    }

    fn try_infer_generic_static_call_target(
        &mut self,
        base: &str,
        member: &str,
        args: &[Expr],
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
    ) -> Result<Option<String>, Diagnostic> {
        if let Some(exp_args) = self.extract_expected_generic_args(base, expected) {
            let mangled = self.request_type(base, &exp_args, expected.unwrap().span)?;
            return Ok(Some(mangled));
        }
        let Some(impls) = self.generic_impls.get(base).cloned() else {
            return Ok(None);
        };
        for imp in impls {
            if let Some(m) = imp.methods.iter().find(|m| m.name == member) {
                let mut bindings = HashMap::new();
                if let Some(exp) = expected
                    && let Some(ref ret) = m.ret_ty
                {
                    self.unify_type(ret, exp, &imp.type_params, &mut bindings);
                }
                for (p, a) in m.params.iter().zip(args.iter()) {
                    if let Some(aty) = self.infer_raw_expr_type(a, ctx.subst, ctx.locals) {
                        self.unify_type(&p.ty, &aty, &imp.type_params, &mut bindings);
                    }
                }
                if imp.type_params.iter().all(|tp| bindings.contains_key(tp)) {
                    let mut target_args = Vec::with_capacity(imp.type_args.len());
                    for ta in &imp.type_args {
                        target_args.push(self.monomorphize_type(ta, &bindings)?);
                    }
                    let mangled = self.request_type(base, &target_args, imp.span)?;
                    return Ok(Some(mangled));
                }
            }
        }
        Ok(None)
    }

    fn infer_call_type_args(
        &mut self,
        sig: (&str, &[String], &[TypeExpr], &TypeExpr),
        args: &[Expr],
        ctx: RewriteCtx<'_>,
        expected: Option<&TypeExpr>,
        span: Span,
    ) -> Result<(Vec<TypeExpr>, Option<Vec<Expr>>), Diagnostic> {
        let (fn_label, type_params, param_pats, ret_pat) = sig;
        let mut bindings = HashMap::new();

        // 1. Unify return type with expected type first (preserves e.g. `usize` vs `i64` literals).
        if let Some(exp) = expected {
            self.unify_type(ret_pat, exp, type_params, &mut bindings);
        }

        // 2. Unify parameter patterns with non-mutating raw expression types.
        for (pat, arg) in param_pats.iter().zip(args.iter()) {
            if let Some(aty) = self.infer_raw_expr_type(arg, ctx.subst, ctx.locals) {
                self.unify_type(pat, &aty, type_params, &mut bindings);
            }
        }

        if type_params.iter().all(|tp| bindings.contains_key(tp)) {
            let resolved = type_params.iter().map(|tp| bindings[tp].clone()).collect();
            return Ok((resolved, None));
        }

        // 3. Fallback: rewrite arguments first (handles nested inferred generic calls like `id(id(1))`).
        let mut rewritten = Vec::with_capacity(args.len());
        for arg in args {
            rewritten.push(self.rewrite_expr(arg, ctx, None)?);
        }
        for (pat, rarg) in param_pats.iter().zip(rewritten.iter()) {
            if let Some(aty) = self.infer_expr_type(rarg, ctx.locals) {
                self.unify_type(pat, &aty, type_params, &mut bindings);
            }
        }

        let mut resolved = Vec::with_capacity(type_params.len());
        for tp in type_params {
            let ty = bindings.get(tp).cloned().ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!(
                        "cannot infer type argument '{tp}' for '{fn_label}'; specify explicitly using turbofish '{fn_label}::<...>(...)'"
                    ),
                )
            })?;
            resolved.push(ty);
        }
        Ok((resolved, Some(rewritten)))
    }

    fn unify_type(
        &self,
        pattern: &TypeExpr,
        concrete: &TypeExpr,
        type_params: &[String],
        bindings: &mut HashMap<String, TypeExpr>,
    ) -> bool {
        match &pattern.kind {
            TypeExprKind::Named(pname) if type_params.contains(pname) => {
                if let Some(existing) = bindings.get(pname) {
                    type_expr_eq(existing, concrete)
                } else {
                    bindings.insert(pname.clone(), concrete.clone());
                    true
                }
            }
            TypeExprKind::Unit => matches!(concrete.kind, TypeExprKind::Unit),
            TypeExprKind::Named(pname) => match &concrete.kind {
                TypeExprKind::Named(cname) => pname == cname,
                _ => false,
            },
            TypeExprKind::Generic(pname, pargs) => match &concrete.kind {
                TypeExprKind::Generic(cname, cargs)
                    if pname == cname && pargs.len() == cargs.len() =>
                {
                    pargs
                        .iter()
                        .zip(cargs.iter())
                        .all(|(p, c)| self.unify_type(p, c, type_params, bindings))
                }
                TypeExprKind::Named(mangled) => {
                    if let Some((cname, cargs)) = self.reverse_generic_map.get(mangled)
                        && pname == cname
                        && pargs.len() == cargs.len()
                    {
                        pargs
                            .iter()
                            .zip(cargs.iter())
                            .all(|(p, c)| self.unify_type(p, c, type_params, bindings))
                    } else {
                        false
                    }
                }
                _ => false,
            },
            TypeExprKind::Ref {
                inner: p,
                mutable: pm,
            } => match &concrete.kind {
                TypeExprKind::Ref {
                    inner: c,
                    mutable: cm,
                } if !*pm || *cm => self.unify_type(p, c, type_params, bindings),
                _ => false,
            },
            TypeExprKind::SliceRef {
                elem: p,
                mutable: pm,
            } => match &concrete.kind {
                TypeExprKind::SliceRef {
                    elem: c,
                    mutable: cm,
                } if !*pm || *cm => self.unify_type(p, c, type_params, bindings),
                // Allow `&[T; N]` / `&mut [T; N]` coercing to `&[T]` / `&mut [T]`
                TypeExprKind::Ref { inner, mutable: cm } if !*pm || *cm => match &inner.kind {
                    TypeExprKind::Array(c, _) => self.unify_type(p, c, type_params, bindings),
                    _ => false,
                },
                _ => false,
            },
            TypeExprKind::Array(pe, pl) => match &concrete.kind {
                TypeExprKind::Array(ce, cl) => {
                    let len_ok = match (pl, cl) {
                        (ArrayLen::Lit(a), ArrayLen::Lit(b)) => a == b,
                        (ArrayLen::Const(a), ArrayLen::Const(b)) => a == b,
                        _ => true,
                    };
                    len_ok && self.unify_type(pe, ce, type_params, bindings)
                }
                _ => false,
            },
        }
    }

    fn infer_expr_type(&self, expr: &Expr, locals: &HashMap<String, TypeExpr>) -> Option<TypeExpr> {
        self.infer_raw_expr_type(expr, &HashMap::new(), locals)
    }

    fn infer_raw_expr_type(
        &self,
        expr: &Expr,
        subst: &HashMap<String, TypeExpr>,
        locals: &HashMap<String, TypeExpr>,
    ) -> Option<TypeExpr> {
        match &expr.kind {
            ExprKind::IntLit(_) => Some(named_type("i64", expr.span)),
            ExprKind::ByteLit(_) => Some(named_type("u8", expr.span)),
            ExprKind::FloatLit(_) => Some(named_type("f64", expr.span)),
            ExprKind::BoolLit(_) => Some(named_type("bool", expr.span)),
            ExprKind::StrLit(_) => Some(named_type("str", expr.span)),
            ExprKind::UnitLit => Some(unit_type(expr.span)),
            ExprKind::Ident(name) => {
                if let Some(t) = locals.get(name) {
                    return Some(t.clone());
                }
                if let Some(t) = self.const_types.get(name) {
                    return Some(t.clone());
                }
                if let Some((ename, _)) = name.rsplit_once("::")
                    && self.concrete_enums.contains_key(ename)
                {
                    return Some(named_type(ename, expr.span));
                }
                None
            }
            ExprKind::EnumUnit {
                enum_name,
                type_args,
                ..
            } => {
                let sargs: Vec<TypeExpr> = type_args
                    .iter()
                    .map(|t| substitute_type(t, subst))
                    .collect();
                Some(named_type(&mangle_name(enum_name, &sargs), expr.span))
            }
            ExprKind::Cast { ty, .. } => {
                let st = substitute_type(ty, subst);
                Some(self.mangle_type_if_known(&st))
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => self.infer_raw_expr_type(inner, subst, locals),
                UnaryOp::Not => Some(named_type("bool", expr.span)),
                UnaryOp::Deref => match self.infer_raw_expr_type(inner, subst, locals)?.kind {
                    TypeExprKind::Ref { inner, .. } => Some(*inner),
                    _ => None,
                },
                UnaryOp::Ref | UnaryOp::RefMut => {
                    let mutable = *op == UnaryOp::RefMut;
                    if let ExprKind::Slice { base, .. } = &inner.kind {
                        let elem = self.infer_index_elem_type(base, subst, locals)?;
                        return Some(TypeExpr {
                            kind: TypeExprKind::SliceRef {
                                elem: Box::new(elem),
                                mutable,
                            },
                            span: expr.span,
                        });
                    }
                    let it = self.infer_raw_expr_type(inner, subst, locals)?;
                    Some(TypeExpr {
                        kind: TypeExprKind::Ref {
                            inner: Box::new(it),
                            mutable,
                        },
                        span: expr.span,
                    })
                }
            },
            ExprKind::Binary { op, lhs, .. } => match op {
                BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::And
                | BinOp::Or
                | BinOp::Implies => Some(named_type("bool", expr.span)),
                _ => self.infer_raw_expr_type(lhs, subst, locals),
            },
            ExprKind::Field { base, field } => {
                let bty = self.infer_raw_expr_type(base, subst, locals)?;
                let target = peel_ref_target(&bty)?;
                let sdef = self.concrete_structs.get(&target)?;
                sdef.fields
                    .iter()
                    .find(|f| f.name == *field)
                    .map(|f| f.ty.clone())
            }
            ExprKind::Index { base, .. } => self.infer_index_elem_type(base, subst, locals),
            ExprKind::Slice { base, .. } => {
                let elem = self.infer_index_elem_type(base, subst, locals)?;
                Some(TypeExpr {
                    kind: TypeExprKind::SliceRef {
                        elem: Box::new(elem),
                        mutable: false,
                    },
                    span: expr.span,
                })
            }
            ExprKind::ArrayLit(xs) => {
                let first = self.infer_raw_expr_type(xs.first()?, subst, locals)?;
                Some(TypeExpr {
                    kind: TypeExprKind::Array(Box::new(first), ArrayLen::Lit(xs.len())),
                    span: expr.span,
                })
            }
            ExprKind::ArrayRepeat { elem, count } => {
                let et = self.infer_raw_expr_type(elem, subst, locals)?;
                Some(TypeExpr {
                    kind: TypeExprKind::Array(Box::new(et), count.clone()),
                    span: expr.span,
                })
            }
            ExprKind::StructLit {
                name, type_args, ..
            } => {
                if !type_args.is_empty() {
                    let sargs: Vec<TypeExpr> = type_args
                        .iter()
                        .map(|t| substitute_type(t, subst))
                        .collect();
                    Some(named_type(&mangle_name(name, &sargs), expr.span))
                } else if self.concrete_structs.contains_key(name) {
                    Some(named_type(name, expr.span))
                } else {
                    None
                }
            }
            ExprKind::Call {
                callee, type_args, ..
            } => {
                if callee == "len" {
                    return Some(named_type("usize", expr.span));
                }
                if callee == "str_ptr" {
                    return Some(TypeExpr {
                        kind: TypeExprKind::Generic(
                            "HeapPtr".to_string(),
                            vec![named_type("u8", expr.span)],
                        ),
                        span: expr.span,
                    });
                }
                if callee == "str_from_raw" {
                    return Some(named_type("str", expr.span));
                }
                if is_heap_builtin(callee) {
                    return match callee.as_str() {
                        "heap_alloc" | "heap_realloc" | "heap_null" if type_args.len() == 1 => {
                            let arg =
                                self.mangle_type_if_known(&substitute_type(&type_args[0], subst));
                            Some(TypeExpr {
                                kind: TypeExprKind::Generic("HeapPtr".to_string(), vec![arg]),
                                span: expr.span,
                            })
                        }
                        "heap_read" if type_args.len() == 1 => {
                            Some(self.mangle_type_if_known(&substitute_type(&type_args[0], subst)))
                        }
                        "heap_is_null" => Some(named_type("bool", expr.span)),
                        "heap_free" | "heap_write" => Some(unit_type(expr.span)),
                        _ => None,
                    };
                }
                if let Some((ename, _)) = callee.rsplit_once("::")
                    && self.concrete_enums.contains_key(ename)
                {
                    return Some(named_type(ename, expr.span));
                }
                if let Some((_, ret)) = self.concrete_fn_sigs.get(callee) {
                    return Some(ret.clone());
                }
                if !type_args.is_empty()
                    && let Some(template) = self.generic_fns.get(callee)
                    && template.type_params.len() == type_args.len()
                {
                    let sargs: Vec<TypeExpr> = type_args
                        .iter()
                        .map(|t| self.mangle_type_if_known(&substitute_type(t, subst)))
                        .collect();
                    let fn_subst = build_subst(&template.type_params, &sargs);
                    let ret = template
                        .ret_ty
                        .as_ref()
                        .map(|t| self.mangle_type_if_known(&substitute_type(t, &fn_subst)))
                        .unwrap_or_else(|| unit_type(expr.span));
                    return Some(ret);
                }
                None
            }
            ExprKind::AssocCall {
                type_name,
                type_args,
                member,
                ..
            } => {
                let sargs: Vec<TypeExpr> = type_args
                    .iter()
                    .map(|t| self.mangle_type_if_known(&substitute_type(t, subst)))
                    .collect();
                let mangled = mangle_name(type_name, &sargs);
                if self.generic_enums.contains_key(type_name)
                    && self.generic_enums[type_name]
                        .variants
                        .iter()
                        .any(|v| v.name == *member)
                {
                    return Some(named_type(&mangled, expr.span));
                }
                let qname = format!("{mangled}::{member}");
                self.concrete_fn_sigs.get(&qname).map(|(_, r)| r.clone())
            }
            ExprKind::MethodCall {
                receiver, method, ..
            } => {
                let rty = self.infer_raw_expr_type(receiver, subst, locals)?;
                let target = peel_ref_target(&rty)?;
                let qname = format!("{target}::{method}");
                self.concrete_fn_sigs.get(&qname).map(|(_, r)| r.clone())
            }
            ExprKind::If {
                then_block,
                else_branch,
                ..
            } => then_block
                .tail
                .as_deref()
                .and_then(|t| self.infer_raw_expr_type(t, subst, locals))
                .or_else(|| {
                    else_branch
                        .as_deref()
                        .and_then(|eb| self.infer_raw_expr_type(eb, subst, locals))
                }),
            ExprKind::Match { arms, .. } => arms
                .first()
                .and_then(|a| self.infer_raw_expr_type(&a.body, subst, locals)),
            ExprKind::Block(b) => match &b.tail {
                Some(t) => self.infer_raw_expr_type(t, subst, locals),
                None => Some(unit_type(expr.span)),
            },
            ExprKind::Old(inner) => self.infer_raw_expr_type(inner, subst, locals),
            ExprKind::Forall { .. } => Some(named_type("bool", expr.span)),
        }
    }

    fn infer_index_elem_type(
        &self,
        base: &Expr,
        subst: &HashMap<String, TypeExpr>,
        locals: &HashMap<String, TypeExpr>,
    ) -> Option<TypeExpr> {
        let mut ty = self.infer_raw_expr_type(base, subst, locals)?;
        loop {
            match ty.kind {
                TypeExprKind::Array(elem, _) | TypeExprKind::SliceRef { elem, .. } => {
                    return Some(*elem);
                }
                TypeExprKind::Ref { inner, .. } => ty = *inner,
                _ => return None,
            }
        }
    }

    fn mangle_type_if_known(&self, ty: &TypeExpr) -> TypeExpr {
        match &ty.kind {
            TypeExprKind::Generic(name, args) if name != "HeapPtr" => {
                let margs: Vec<TypeExpr> =
                    args.iter().map(|a| self.mangle_type_if_known(a)).collect();
                named_type(&mangle_name(name, &margs), ty.span)
            }
            TypeExprKind::Generic(name, args) => TypeExpr {
                kind: TypeExprKind::Generic(
                    name.clone(),
                    args.iter().map(|a| self.mangle_type_if_known(a)).collect(),
                ),
                span: ty.span,
            },
            TypeExprKind::Array(elem, len) => TypeExpr {
                kind: TypeExprKind::Array(Box::new(self.mangle_type_if_known(elem)), len.clone()),
                span: ty.span,
            },
            TypeExprKind::Ref { inner, mutable } => TypeExpr {
                kind: TypeExprKind::Ref {
                    inner: Box::new(self.mangle_type_if_known(inner)),
                    mutable: *mutable,
                },
                span: ty.span,
            },
            TypeExprKind::SliceRef { elem, mutable } => TypeExpr {
                kind: TypeExprKind::SliceRef {
                    elem: Box::new(self.mangle_type_if_known(elem)),
                    mutable: *mutable,
                },
                span: ty.span,
            },
            _ => ty.clone(),
        }
    }
}

fn build_subst(params: &[String], args: &[TypeExpr]) -> HashMap<String, TypeExpr> {
    params
        .iter()
        .zip(args.iter())
        .map(|(p, a)| (p.clone(), a.clone()))
        .collect()
}

fn substitute_type(ty: &TypeExpr, subst: &HashMap<String, TypeExpr>) -> TypeExpr {
    if subst.is_empty() {
        return ty.clone();
    }
    match &ty.kind {
        TypeExprKind::Unit => ty.clone(),
        TypeExprKind::Named(name) => {
            if let Some(replacement) = subst.get(name) {
                let mut cloned = replacement.clone();
                cloned.span = ty.span;
                cloned
            } else {
                ty.clone()
            }
        }
        TypeExprKind::Generic(name, args) => TypeExpr {
            kind: TypeExprKind::Generic(
                name.clone(),
                args.iter().map(|a| substitute_type(a, subst)).collect(),
            ),
            span: ty.span,
        },
        TypeExprKind::Array(elem, len) => TypeExpr {
            kind: TypeExprKind::Array(Box::new(substitute_type(elem, subst)), len.clone()),
            span: ty.span,
        },
        TypeExprKind::Ref { inner, mutable } => TypeExpr {
            kind: TypeExprKind::Ref {
                inner: Box::new(substitute_type(inner, subst)),
                mutable: *mutable,
            },
            span: ty.span,
        },
        TypeExprKind::SliceRef { elem, mutable } => TypeExpr {
            kind: TypeExprKind::SliceRef {
                elem: Box::new(substitute_type(elem, subst)),
                mutable: *mutable,
            },
            span: ty.span,
        },
    }
}

fn peel_ref_target(ty: &TypeExpr) -> Option<String> {
    match &ty.kind {
        TypeExprKind::Named(n) => Some(n.clone()),
        TypeExprKind::Ref { inner, .. } => peel_ref_target(inner),
        _ => None,
    }
}
