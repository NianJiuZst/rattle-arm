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
struct FnSig {
    id: FnId,
    name: String,
    symbol: String,
    is_total: bool,
    params: Vec<(String, bool, Ty, Span)>,
    ret_ty: Ty,
    span: Span,
}

pub fn check_and_lower(program: &Program) -> Result<MirProgram, Diagnostic> {
    let mut checker = TypeChecker::new();
    checker.run(program)
}

struct TypeChecker {
    struct_ids: HashMap<String, StructId>,
    structs: Vec<MirStruct>,
    fn_ids: HashMap<String, FnId>,
    fn_sigs: Vec<FnSig>,
    next_check_id: CheckId,
}

impl TypeChecker {
    fn new() -> Self {
        Self {
            struct_ids: HashMap::new(),
            structs: Vec::new(),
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
        // Pass 1: register struct names
        for item in &program.items {
            if let Item::Struct(s) = item {
                if self.struct_ids.contains_key(&s.name) {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(s.span),
                        format!("duplicate struct definition '{}'", s.name),
                    ));
                }
                let id = self.structs.len();
                self.struct_ids.insert(s.name.clone(), id);
                self.structs.push(MirStruct {
                    name: s.name.clone(),
                    fields: Vec::new(),
                    total_slots: 0,
                    span: s.span,
                });
            }
        }

        // Pass 1b: resolve struct field types
        let mut raw_fields: Vec<Vec<(String, Ty, Span)>> = vec![Vec::new(); self.structs.len()];
        for item in &program.items {
            if let Item::Struct(s) = item {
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
                    raw_fields[sid].push((f.name.clone(), fty, f.span));
                }
            }
        }

        // Check for cyclic value containment in structs and compute slot layouts
        let mut state = vec![0u8; self.structs.len()]; // 0=unvisited, 1=visiting, 2=done
        for sid in 0..self.structs.len() {
            self.compute_struct_layout(sid, &raw_fields, &mut state)?;
        }

        // Pass 2: collect all function & impl method signatures
        let mut fn_items: Vec<(FnId, &FnDef)> = Vec::new();
        for item in &program.items {
            match item {
                Item::Struct(_) => {}
                Item::Function(f) => {
                    let id = self.register_fn_sig(&f.name, f)?;
                    fn_items.push((id, f));
                }
                Item::Impl(imp) => {
                    if !self.struct_ids.contains_key(&imp.target) {
                        return Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(imp.span),
                            format!("impl target struct '{}' is not defined", imp.target),
                        ));
                    }
                    for m in &imp.methods {
                        let qname = format!("{}::{}", imp.target, m.name);
                        let id = self.register_fn_sig(&qname, m)?;
                        fn_items.push((id, m));
                    }
                }
            }
        }

        // Pass 3: check every function body and contracts
        let mut mir_fns = Vec::with_capacity(fn_items.len());
        let mut main_fn = None;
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
            let mir_fn = self.check_fn(&sig, fdef)?;
            mir_fns.push(mir_fn);
        }

        Ok(MirProgram {
            structs: self.structs.clone(),
            functions: mir_fns,
            main_fn,
            next_check_id: self.next_check_id,
        })
    }

    fn compute_struct_layout(
        &mut self,
        sid: StructId,
        raw_fields: &[Vec<(String, Ty, Span)>],
        state: &mut [u8],
    ) -> Result<(), Diagnostic> {
        if state[sid] == 2 {
            return Ok(());
        }
        if state[sid] == 1 {
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                Some(self.structs[sid].span),
                format!(
                    "recursive struct '{}' has infinite size",
                    self.structs[sid].name
                ),
            ));
        }
        state[sid] = 1;

        for (_, fty, _) in &raw_fields[sid] {
            self.visit_embedded_structs(fty, raw_fields, state)?;
        }

        let mut offset = 0usize;
        let mut fields = Vec::new();
        for (fname, fty, _) in &raw_fields[sid] {
            let slots = fty.slots(&self.structs);
            fields.push(MirField {
                name: fname.clone(),
                ty: fty.clone(),
                slot_offset: offset,
            });
            offset += slots;
        }
        self.structs[sid].fields = fields;
        self.structs[sid].total_slots = offset;
        state[sid] = 2;
        Ok(())
    }

    fn visit_embedded_structs(
        &mut self,
        ty: &Ty,
        raw_fields: &[Vec<(String, Ty, Span)>],
        state: &mut [u8],
    ) -> Result<(), Diagnostic> {
        match ty {
            Ty::Struct(inner_id) => self.compute_struct_layout(*inner_id, raw_fields, state),
            Ty::Array(elem, _) => self.visit_embedded_structs(elem, raw_fields, state),
            _ => Ok(()),
        }
    }

    fn register_fn_sig(&mut self, full_name: &str, f: &FnDef) -> Result<FnId, Diagnostic> {
        if self.fn_ids.contains_key(full_name) {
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
            params,
            ret_ty,
            span: f.span,
        });
        Ok(id)
    }

    fn resolve_type(&self, ty: &TypeExpr) -> Result<Ty, Diagnostic> {
        match &ty.kind {
            TypeExprKind::Unit => Ok(Ty::Unit),
            TypeExprKind::Named(name) => match name.as_str() {
                "i64" => Ok(Ty::I64),
                "usize" => Ok(Ty::Usize),
                "bool" => Ok(Ty::Bool),
                "str" => Ok(Ty::Str),
                _ => {
                    if let Some(&sid) = self.struct_ids.get(name) {
                        Ok(Ty::Struct(sid))
                    } else {
                        Err(Diagnostic::new(
                            DiagStage::TypeCheck,
                            Some(ty.span),
                            format!("unknown type '{name}'"),
                        ))
                    }
                }
            },
            TypeExprKind::Array(elem, len) => {
                if *len == 0 {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(ty.span),
                        "zero-length arrays are not supported",
                    ));
                }
                let ety = self.resolve_type(elem)?;
                Ok(Ty::Array(Box::new(ety), *len))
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
            is_total: sig.is_total,
            has_fn_decreases: !fdef.contracts.decreases.is_empty(),
            ret_ty: sig.ret_ty.clone(),
            locals: Vec::new(),
            scopes: vec![HashMap::new()],
            in_unsafe: false,
            found_self_recursion: false,
        };

        let mut param_ids = Vec::with_capacity(sig.params.len());
        for (pname, pmut, pty, pspan) in &sig.params {
            let lid = fn_ctx.declare_local(pname, pty.clone(), *pmut, *pspan);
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
                        expr.ty.display(&fn_ctx.tc.structs)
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
    is_total: bool,
    has_fn_decreases: bool,
    ret_ty: Ty,
    locals: Vec<LocalDecl>,
    scopes: Vec<HashMap<String, LocalId>>,
    in_unsafe: bool,
    found_self_recursion: bool,
}

impl<'a> FnChecker<'a> {
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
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
                    expected.display(&self.tc.structs),
                    found.display(&self.tc.structs)
                ),
            ))
        }
    }

    /// Returns `(MirBlock, result_ty, guaranteed_return)`.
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

        for stmt in &block.stmts {
            let (mstmt, returns) = self.check_stmt(stmt, mode)?;
            if returns {
                always_returns = true;
            }
            stmts.push(mstmt);
        }

        let (tail, ty, tail_returns) = if let Some(texpr) = &block.tail {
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
                let lid = self.declare_local(name, final_ty, *mutable, stmt.span);
                Ok((
                    MirStmt::Let {
                        local: lid,
                        init: init_mir,
                        span: stmt.span,
                    },
                    false,
                ))
            }
            StmtKind::Assign { target, value } => {
                let (place, is_mut) = self.check_place(target, mode)?;
                if !is_mut {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(target.span),
                        "cannot assign to immutable place (declare with 'let mut' or use '&mut')",
                    ));
                }
                let val_mir = self.check_expr(value, Some(&place.ty), mode)?;
                self.expect_ty(
                    &val_mir.ty,
                    &place.ty,
                    value.span,
                    "assignment type mismatch",
                )?;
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

                let (body_mir, body_ty, _) = self.check_block(body, Some(&Ty::Unit), mode)?;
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
                        span: stmt.span,
                    },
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

    /// Resolves an assignable/addressable place expression and whether it is mutable.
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
                            other.display(&self.tc.structs)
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
                                other.display(&self.tc.structs)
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
                            format!("cannot index type {}", other.display(&self.tc.structs)),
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
                let lid = self.lookup_local(name).ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!("undefined variable '{name}'"),
                    )
                })?;
                let ty = self.locals[lid].ty.clone();
                Ok(MirExpr {
                    kind: MirExprKind::Local(lid),
                    ty,
                    span: expr.span,
                })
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
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    // Handle `-9223372036854775808` (i64::MIN) directly
                    if let ExprKind::IntLit(v) = inner.kind
                        && let Ok(iv) = i64::try_from(-v)
                    {
                        return Ok(MirExpr {
                            kind: MirExprKind::IntLit(iv),
                            ty: Ty::I64,
                            span: expr.span,
                        });
                    }
                    let me = self.check_expr(inner, Some(&Ty::I64), mode)?;
                    if mode.is_spec() && me.ty == Ty::Usize {
                        let casted = MirExpr {
                            kind: MirExprKind::Cast {
                                expr: Box::new(me),
                                from: Ty::Usize,
                                to: Ty::I64,
                            },
                            ty: Ty::I64,
                            span: inner.span,
                        };
                        return Ok(MirExpr {
                            kind: MirExprKind::Unary {
                                op: MirUnaryOp::Neg,
                                expr: Box::new(casted),
                            },
                            ty: Ty::I64,
                            span: expr.span,
                        });
                    }
                    self.expect_ty(&me.ty, &Ty::I64, inner.span, "unary '-' requires i64")?;
                    Ok(MirExpr {
                        kind: MirExprKind::Unary {
                            op: MirUnaryOp::Neg,
                            expr: Box::new(me),
                        },
                        ty: Ty::I64,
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
                                other.display(&self.tc.structs)
                            ),
                        )),
                    }
                }
                UnaryOp::Ref | UnaryOp::RefMut => {
                    let want_mut = *op == UnaryOp::RefMut;
                    // Sub-slice borrow: `&a[lo..hi]` or `&mut a[lo..hi]`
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

                    // Coerce `&[T; N]` / `&mut [T; N]` -> `&[T]` / `&mut [T]` when expected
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
                        // Also allow reborrowing `&mut [T]` as `&[T]`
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
                        if is_ord && !l.ty.is_int() {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!(
                                    "ordering comparison '{}' requires integer operands, found {}",
                                    op.as_str(),
                                    l.ty.display(&self.tc.structs)
                                ),
                            ));
                        }
                        if !is_ord && !(l.ty.is_int() || l.ty == Ty::Bool) {
                            return Err(Diagnostic::new(
                                DiagStage::TypeCheck,
                                Some(expr.span),
                                format!(
                                    "equality comparison '{}' requires integer or bool operands, found {}",
                                    op.as_str(),
                                    l.ty.display(&self.tc.structs)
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
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Rem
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
                                    "arithmetic/bitwise operator '{}' requires integer operands, found {}",
                                    op.as_str(),
                                    l.ty.display(&self.tc.structs)
                                ),
                            ));
                        }
                        let ty = l.ty.clone();
                        let div_check_id = if matches!(op, BinOp::Div | BinOp::Rem) {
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
                let valid = (me.ty.is_int() && to.is_int()) || (me.ty == Ty::Bool && to.is_int());
                if !valid {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(expr.span),
                        format!(
                            "unsupported cast from {} to {}",
                            me.ty.display(&self.tc.structs),
                            to.display(&self.tc.structs)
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
            ExprKind::Call { callee, args } => self.check_call(callee, args, expr.span, mode),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => self.check_method_call(receiver, method, args, expr.span, mode),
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
                                other.display(&self.tc.structs)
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
                            format!("cannot index type {}", other.display(&self.tc.structs)),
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
                let exp_elem = match expected {
                    Some(Ty::Array(et, _)) => Some(et.as_ref()),
                    _ => None,
                };
                let me = self.check_expr(elem, exp_elem, mode)?;
                let ety = me.ty.clone();
                Ok(MirExpr {
                    kind: MirExprKind::ArrayRepeat {
                        elem: Box::new(me),
                        count: *count,
                    },
                    ty: Ty::Array(Box::new(ety), *count),
                    span: expr.span,
                })
            }
            ExprKind::StructLit { name, fields } => {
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
                for ef in &expected_fields {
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
                let (tb, tty, t_ret) = self.check_block(then_block, expected, mode)?;
                if let Some(eb) = else_branch {
                    let e_mir = self.check_expr(eb, expected.or(Some(&tty)), mode)?;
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

    fn check_subslice(
        &mut self,
        base: &Expr,
        start: Option<&Expr>,
        end: Option<&Expr>,
        want_mut: bool,
        span: Span,
        mode: EvalMode,
    ) -> Result<MirExpr, Diagnostic> {
        // Resolve base (may be local array place or slice expression)
        let (base_mir, elem_ty, is_base_mut) = match self.check_place(base, mode) {
            Ok((place, pmut)) => match &place.ty {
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
            },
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

        let (mut l, mut r) = if lhs_is_lit && !rhs_is_lit {
            let r = self.check_expr(rhs, hint, mode)?;
            let l = self.check_expr(lhs, Some(&r.ty), mode)?;
            (l, r)
        } else {
            let l = self.check_expr(lhs, hint, mode)?;
            let r = self.check_expr(rhs, Some(&l.ty), mode)?;
            (l, r)
        };

        if l.ty != r.ty {
            // In specification expressions, seamlessly widen usize/i64 comparisons/arithmetic into math ints (I64)
            if mode.is_spec() && l.ty.is_int() && r.ty.is_int() {
                if l.ty == Ty::Usize {
                    let sp = l.span;
                    l = MirExpr {
                        kind: MirExprKind::Cast {
                            expr: Box::new(l),
                            from: Ty::Usize,
                            to: Ty::I64,
                        },
                        ty: Ty::I64,
                        span: sp,
                    };
                }
                if r.ty == Ty::Usize {
                    let sp = r.span;
                    r = MirExpr {
                        kind: MirExprKind::Cast {
                            expr: Box::new(r),
                            from: Ty::Usize,
                            to: Ty::I64,
                        },
                        ty: Ty::I64,
                        span: sp,
                    };
                }
            } else {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(lhs.span.merge(rhs.span)),
                    format!(
                        "binary operand type mismatch: {} vs {}",
                        l.ty.display(&self.tc.structs),
                        r.ty.display(&self.tc.structs)
                    ),
                ));
            }
        }
        Ok((l, r))
    }

    fn check_call(
        &mut self,
        callee: &str,
        args: &[Expr],
        span: Span,
        mode: EvalMode,
    ) -> Result<MirExpr, Diagnostic> {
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
                        arg.ty.display(&self.tc.structs)
                    ),
                ));
            }
            return Ok(MirExpr {
                kind: MirExprKind::Len(Box::new(arg)),
                ty: Ty::Usize,
                span,
            });
        }

        // Builtin print functions
        let builtin = match callee {
            "print_i64" => Some((Builtin::PrintI64, Ty::I64)),
            "println_i64" => Some((Builtin::PrintlnI64, Ty::I64)),
            "print_usize" => Some((Builtin::PrintUsize, Ty::Usize)),
            "println_usize" => Some((Builtin::PrintlnUsize, Ty::Usize)),
            "print_bool" => Some((Builtin::PrintBool, Ty::Bool)),
            "println_bool" => Some((Builtin::PrintlnBool, Ty::Bool)),
            "print_str" => Some((Builtin::PrintStr, Ty::Str)),
            "println_str" => Some((Builtin::PrintlnStr, Ty::Str)),
            _ => None,
        };
        if let Some((b, exp_ty)) = builtin {
            if mode.is_spec() {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(span),
                    format!("cannot call I/O builtin '{callee}' inside a contract"),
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
            // Allow passing `&mut T` / `&mut [T]` where `&T` / `&[T]` is expected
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
        let struct_id = match &recv_mir.ty {
            Ty::Struct(sid) => *sid,
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Struct(sid) => *sid,
                _ => {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(receiver.span),
                        "method call on reference to non-struct",
                    ));
                }
            },
            other => {
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    Some(receiver.span),
                    format!(
                        "type {} has no method '{method}'",
                        other.display(&self.tc.structs)
                    ),
                ));
            }
        };

        let sname = self.tc.structs[struct_id].name.clone();
        let qname = format!("{sname}::{method}");
        let fid = *self.tc.fn_ids.get(&qname).ok_or_else(|| {
            Diagnostic::new(
                DiagStage::TypeCheck,
                Some(span),
                format!("struct '{sname}' has no method '{method}'"),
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

        // Adapt receiver to expected `self` parameter (`self`, `&self`, `&mut self`)
        let self_ty = &sig.params[0].2;
        let first_arg = match (self_ty, &recv_mir.ty) {
            (
                Ty::Ref {
                    mutable: want_mut, ..
                },
                Ty::Struct(_),
            ) => {
                let (place, is_mut) = self.check_place(receiver, mode)?;
                if *want_mut && !is_mut {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(receiver.span),
                        format!("method '{qname}' requires '&mut self', but receiver is immutable"),
                    ));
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
            (Ty::Struct(_), Ty::Ref { .. }) => MirExpr {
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

    /// Prevents aliasing a mutable borrow with another borrow of the same local in a single call.
    fn check_call_borrow_aliasing(
        &self,
        args: &[MirExpr],
        call_span: Span,
    ) -> Result<(), Diagnostic> {
        let mut borrows: Vec<(LocalId, bool, Span)> = Vec::new();
        for arg in args {
            if let Some((lid, is_mut)) = Self::borrowed_root_local(arg) {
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
                borrows.push((lid, is_mut, arg.span));
            }
        }
        Ok(())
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
        _ => false,
    }
}
