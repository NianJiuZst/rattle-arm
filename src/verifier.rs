use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ast::BinOp;
use crate::mir::*;
use crate::solver::{Formula, ProofResult, Term, is_contradictory, prove};
use crate::span::{DiagStage, Diagnostic, Span};

#[derive(Debug, Clone, Default)]
pub struct FnVerifySummary {
    pub name: String,
    pub is_total: bool,
    pub obligations_proved: usize,
    pub bounds_checks_eliminated: usize,
    pub div_checks_eliminated: usize,
    pub unsafe_blocks: usize,
    pub trusted_assumptions: Vec<String>,
    pub ffi_calls: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct VerificationReport {
    pub functions: Vec<FnVerifySummary>,
    pub total_obligations_proved: usize,
    pub total_bounds_eliminated: usize,
    pub total_div_eliminated: usize,
}

impl VerificationReport {
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Verification succeeded: {} proof obligations discharged, {} bounds checks eliminated, {} div-by-zero checks eliminated\n",
            self.total_obligations_proved,
            self.total_bounds_eliminated,
            self.total_div_eliminated
        ));
        for f in &self.functions {
            let total_tag = if f.is_total { " [total]" } else { "" };
            out.push_str(&format!(
                "  fn {}{}: {} obligations proved, {} bounds checks eliminated, {} div checks eliminated\n",
                f.name,
                total_tag,
                f.obligations_proved,
                f.bounds_checks_eliminated,
                f.div_checks_eliminated
            ));
            if !f.name.starts_with("std::") && f.unsafe_blocks > 0 {
                out.push_str(&format!("    ! unsafe block(s): {}\n", f.unsafe_blocks));
            }
            for assume in &f.trusted_assumptions {
                out.push_str(&format!("    ! trusted assumption (unsafe): {assume}\n"));
            }
            for ffi in &f.ffi_calls {
                out.push_str(&format!(
                    "    ! FFI call (extern \"C\", trusted ABI): {ffi}\n"
                ));
            }
        }
        out
    }
}

/// Verifies all functions in `program` and marks proved bounds/division checks directly in MIR.
pub fn verify_program(program: &mut MirProgram) -> Result<VerificationReport, Diagnostic> {
    let (sccs, fn_scc) = crate::typeck::compute_call_sccs(&program.functions);
    let scc_sizes: Vec<usize> = sccs.iter().map(Vec::len).collect();
    let mut report = VerificationReport::default();
    let mut proved_checks: HashSet<CheckId> = HashSet::new();

    for fid in 0..program.functions.len() {
        let mut verifier = FnVerifier::new(program, fid, &fn_scc, &scc_sizes);
        let summary = verifier.verify()?;
        proved_checks.extend(verifier.proved_checks);
        report.total_obligations_proved += summary.obligations_proved;
        report.total_bounds_eliminated += summary.bounds_checks_eliminated;
        report.total_div_eliminated += summary.div_checks_eliminated;
        report.functions.push(summary);
    }

    // Write back verification verdicts onto MIR nodes so CFG lowering eliminates runtime checks
    for func in &mut program.functions {
        mark_block_proved(&mut func.body, &proved_checks);
    }

    Ok(report)
}

fn mark_block_proved(block: &mut MirBlock, proved: &HashSet<CheckId>) {
    for stmt in &mut block.stmts {
        mark_stmt_proved(stmt, proved);
    }
    if let Some(tail) = &mut block.tail {
        mark_expr_proved(tail, proved);
    }
}

fn mark_stmt_proved(stmt: &mut MirStmt, proved: &HashSet<CheckId>) {
    match stmt {
        MirStmt::Let { init, .. } => mark_expr_proved(init, proved),
        MirStmt::Assign { place, value, .. } => {
            mark_place_proved(place, proved);
            mark_expr_proved(value, proved);
        }
        MirStmt::Return { value, .. } => {
            if let Some(v) = value {
                mark_expr_proved(v, proved);
            }
        }
        MirStmt::Break { .. } | MirStmt::Continue { .. } => {}
        MirStmt::While {
            cond, body, step, ..
        } => {
            mark_expr_proved(cond, proved);
            mark_block_proved(body, proved);
            if let Some(s) = step {
                mark_block_proved(s, proved);
            }
        }
        MirStmt::Assert { .. } | MirStmt::Assume { .. } => {}
        MirStmt::Expr(e) => mark_expr_proved(e, proved),
    }
}

fn mark_place_proved(place: &mut MirPlace, proved: &HashSet<CheckId>) {
    match &mut place.kind {
        MirPlaceKind::Local(_) => {}
        MirPlaceKind::Deref(e) => mark_expr_proved(e, proved),
        MirPlaceKind::Field { base, .. } => mark_place_proved(base, proved),
        MirPlaceKind::Index {
            base,
            index,
            check_id,
            bounds_proved,
        } => {
            mark_place_proved(base, proved);
            mark_expr_proved(index, proved);
            if proved.contains(check_id) {
                *bounds_proved = true;
            }
        }
    }
}

fn mark_expr_proved(expr: &mut MirExpr, proved: &HashSet<CheckId>) {
    match &mut expr.kind {
        MirExprKind::Binary {
            lhs,
            rhs,
            div_check_id,
            div_proved,
            ..
        } => {
            mark_expr_proved(lhs, proved);
            mark_expr_proved(rhs, proved);
            if let Some(cid) = div_check_id
                && proved.contains(cid)
            {
                *div_proved = true;
            }
        }
        MirExprKind::Unary { expr: inner, .. }
        | MirExprKind::Cast { expr: inner, .. }
        | MirExprKind::Deref(inner)
        | MirExprKind::Field { base: inner, .. }
        | MirExprKind::Len(inner)
        | MirExprKind::Old(inner)
        | MirExprKind::HeapAlloc { count: inner, .. }
        | MirExprKind::HeapFree { ptr: inner }
        | MirExprKind::HeapIsNull { ptr: inner }
        | MirExprKind::StrPtr(inner) => mark_expr_proved(inner, proved),
        MirExprKind::HeapRealloc {
            ptr,
            new_count: other,
            ..
        }
        | MirExprKind::HeapRead {
            ptr, index: other, ..
        }
        | MirExprKind::StrFromRaw { ptr, len: other } => {
            mark_expr_proved(ptr, proved);
            mark_expr_proved(other, proved);
        }
        MirExprKind::HeapWrite {
            ptr, index, value, ..
        } => {
            mark_expr_proved(ptr, proved);
            mark_expr_proved(index, proved);
            mark_expr_proved(value, proved);
        }
        MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
            mark_place_proved(place, proved)
        }
        MirExprKind::SubSlice {
            base,
            start,
            end,
            check_id,
            bounds_proved,
        } => {
            mark_expr_proved(base, proved);
            mark_expr_proved(start, proved);
            mark_expr_proved(end, proved);
            if proved.contains(check_id) {
                *bounds_proved = true;
            }
        }
        MirExprKind::Index {
            base,
            index,
            check_id,
            bounds_proved,
        } => {
            mark_expr_proved(base, proved);
            mark_expr_proved(index, proved);
            if proved.contains(check_id) {
                *bounds_proved = true;
            }
        }
        MirExprKind::ArrayLit(xs) | MirExprKind::StructLit { fields: xs, .. } => {
            for x in xs {
                mark_expr_proved(x, proved);
            }
        }
        MirExprKind::ArrayRepeat { elem, .. } => mark_expr_proved(elem, proved),
        MirExprKind::EnumLit { payload, .. } => {
            if let Some(p) = payload {
                mark_expr_proved(p, proved);
            }
        }
        MirExprKind::Call { args, .. }
        | MirExprKind::ExternCall { args, .. }
        | MirExprKind::BuiltinCall { args, .. } => {
            for a in args {
                mark_expr_proved(a, proved);
            }
        }
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            mark_expr_proved(cond, proved);
            mark_block_proved(then_block, proved);
            if let Some(e) = else_expr {
                mark_expr_proved(e, proved);
            }
        }
        MirExprKind::Match { scrutinee, arms } => {
            mark_expr_proved(scrutinee, proved);
            for arm in arms {
                mark_expr_proved(&mut arm.body, proved);
            }
        }
        MirExprKind::Forall {
            start, end, body, ..
        } => {
            mark_expr_proved(start, proved);
            mark_expr_proved(end, proved);
            mark_expr_proved(body, proved);
        }
        MirExprKind::Block(b) => mark_block_proved(b, proved),
        MirExprKind::IntLit(_)
        | MirExprKind::UsizeLit(_)
        | MirExprKind::FloatLit(_)
        | MirExprKind::BoolLit(_)
        | MirExprKind::StrLit(_)
        | MirExprKind::Unit
        | MirExprKind::Local(_)
        | MirExprKind::HeapNull { .. }
        | MirExprKind::ResultVal => {}
    }
}

/// Symbolic value tracked during Hoare-logic verification.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SymVal {
    Int(Term),
    Float(String),
    HeapPtr(Term),
    Bool(Formula),
    Container {
        arr: Term,
        len: Term,
    },
    Struct(Vec<SymVal>),
    Enum {
        enum_id: EnumId,
        tag: Term,
        payload: Box<SymVal>,
    },
    /// Reference pointing to a known local, a sub-place rooted at a local, or an opaque reference parameter.
    RefLocal(LocalId),
    RefSubPlace {
        root: LocalId,
        target: Box<SymVal>,
    },
    RefParam {
        name: String,
        target: Box<SymVal>,
    },
    Unit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Next,
    Return,
    Break,
    Continue,
}

struct LoopVerifyCtx<'a> {
    cond: &'a MirExpr,
    invariants: &'a [MirContract],
    decreases: &'a [MirContract],
    step: Option<&'a MirBlock>,
    measures_before: Vec<(Term, Span)>,
    break_states: Vec<SymState>,
}

impl SymVal {
    fn as_int(&self) -> Term {
        match self {
            SymVal::Int(t) | SymVal::HeapPtr(t) => t.clone(),
            SymVal::Float(name) => Term::var(name.as_str()),
            SymVal::Bool(f) => Term::Ite(
                Box::new(f.clone()),
                Box::new(Term::Const(1)),
                Box::new(Term::Const(0)),
            ),
            _ => Term::var("__opaque"),
        }
    }

    fn as_bool(&self) -> Formula {
        match self {
            SymVal::Bool(f) => f.clone(),
            SymVal::Int(t) | SymVal::HeapPtr(t) => Formula::Ne(t.clone(), Term::Const(0)),
            _ => Formula::True,
        }
    }
}

#[derive(Debug, Clone)]
struct SymState {
    locals: HashMap<LocalId, SymVal>,
    path: Vec<Formula>,
}

struct FnVerifier<'a> {
    program: &'a MirProgram,
    func: &'a MirFn,
    fn_scc: &'a [usize],
    scc_sizes: &'a [usize],
    summary: FnVerifySummary,
    proved_checks: HashSet<CheckId>,
    fresh_counter: usize,
    entry_state: SymState,
    entry_decreases: Vec<Term>,
    loop_stack: Vec<LoopVerifyCtx<'a>>,
}

impl<'a> FnVerifier<'a> {
    fn new(
        program: &'a MirProgram,
        fid: FnId,
        fn_scc: &'a [usize],
        scc_sizes: &'a [usize],
    ) -> Self {
        let func = &program.functions[fid];
        Self {
            program,
            func,
            fn_scc,
            scc_sizes,
            summary: FnVerifySummary {
                name: func.name.clone(),
                is_total: func.is_total,
                unsafe_blocks: count_unsafe_blocks_block(&func.body),
                ..Default::default()
            },
            proved_checks: HashSet::new(),
            fresh_counter: 0,
            entry_state: SymState {
                locals: HashMap::new(),
                path: Vec::new(),
            },
            entry_decreases: Vec::new(),
            loop_stack: Vec::new(),
        }
    }

    fn fresh_name(&mut self, prefix: &str) -> String {
        let id = self.fresh_counter;
        self.fresh_counter += 1;
        format!("{prefix}#{id}")
    }

    fn fresh_sym_val(&mut self, base_name: &str, ty: &Ty, path: &mut Vec<Formula>) -> SymVal {
        match ty {
            Ty::I64 | Ty::Usize | Ty::U8 | Ty::U32 | Ty::I32 => {
                let t = Term::var(base_name);
                push_int_bounds(&t, ty, path);
                SymVal::Int(t)
            }
            Ty::F64 => SymVal::Float(base_name.to_string()),
            Ty::HeapPtr(_) => SymVal::HeapPtr(Term::var(base_name)),
            Ty::Bool => {
                let t = Term::var(base_name);
                path.push(Formula::ge(t.clone(), Term::Const(0)));
                path.push(Formula::Le(t.clone(), Term::Const(1)));
                SymVal::Bool(Formula::Ne(t, Term::Const(0)))
            }
            Ty::Unit => SymVal::Unit,
            Ty::Str => {
                let len = Term::var(format!("len({base_name})"));
                push_int_bounds(&len, &Ty::Usize, path);
                SymVal::Container {
                    arr: Term::var(format!("{base_name}_data")),
                    len,
                }
            }
            Ty::Array(_, n) => SymVal::Container {
                arr: Term::var(base_name),
                len: Term::Const(*n as i128),
            },
            Ty::SliceRef { .. } => {
                let len = Term::var(format!("len({base_name})"));
                push_int_bounds(&len, &Ty::Usize, path);
                SymVal::Container {
                    arr: Term::var(base_name),
                    len,
                }
            }
            Ty::Ref { inner, .. } => {
                let inner_val = self.fresh_sym_val(&format!("*{base_name}"), inner, path);
                SymVal::RefParam {
                    name: base_name.to_string(),
                    target: Box::new(inner_val),
                }
            }
            Ty::Struct(sid) => {
                let fields_meta = self.program.structs[*sid].fields.clone();
                let mut fields = Vec::with_capacity(fields_meta.len());
                for f in fields_meta {
                    fields.push(self.fresh_sym_val(
                        &format!("{base_name}.{}", f.name),
                        &f.ty,
                        path,
                    ));
                }
                SymVal::Struct(fields)
            }
            Ty::Enum(eid) => {
                let en = self.program.enums[*eid].clone();
                let tag = Term::var(format!("{base_name}.tag"));
                path.push(Formula::ge(tag.clone(), Term::Const(0)));
                path.push(Formula::lt(
                    tag.clone(),
                    Term::Const(en.variants.len() as i128),
                ));

                let payload_tys: Vec<&Ty> = en
                    .variants
                    .iter()
                    .filter_map(|v| v.payload.as_ref())
                    .collect();
                let payload = if let Some(&first_ty) = payload_tys.first()
                    && payload_tys.iter().all(|t| *t == first_ty)
                {
                    let mut p_invs = Vec::new();
                    let pv =
                        self.fresh_sym_val(&format!("{base_name}.payload"), first_ty, &mut p_invs);
                    if !p_invs.is_empty() {
                        let has_payload = Formula::or(
                            en.variants
                                .iter()
                                .filter(|v| v.payload.is_some())
                                .map(|v| Formula::Eq(tag.clone(), Term::Const(v.tag as i128)))
                                .collect(),
                        );
                        path.push(Formula::implies(has_payload, Formula::and(p_invs)));
                    }
                    pv
                } else if payload_tys.is_empty() {
                    SymVal::Unit
                } else {
                    SymVal::Int(Term::var(format!("{base_name}.payload")))
                };
                SymVal::Enum {
                    enum_id: *eid,
                    tag,
                    payload: Box::new(payload),
                }
            }
        }
    }

    fn verify(&mut self) -> Result<FnVerifySummary, Diagnostic> {
        let mut state = SymState {
            locals: HashMap::new(),
            path: Vec::new(),
        };

        // Initialize parameter symbolic values
        for &pid in &self.func.params {
            let decl = &self.func.locals[pid];
            let val = self.fresh_sym_val(&decl.name, &decl.ty, &mut state.path);
            state.locals.insert(pid, val);
        }

        // Assume preconditions (`requires`)
        for req in &self.func.requires {
            let f = self.eval_spec_bool(&req.expr, &state, None)?;
            state.path.push(f);
        }

        self.entry_state = state.clone();

        // Evaluate entry termination measure if function has `decreases`
        for dec in &self.func.decreases {
            let m = self.eval_spec_int(&dec.expr, &state, None)?;
            self.prove_obligation(
                &state.path,
                &Formula::ge(m.clone(), Term::Const(0)),
                dec.span,
                "function decreases measure must be non-negative on entry",
            )?;
            self.entry_decreases.push(m);
        }

        // Verify body
        let (tail_val, flow) = self.verify_block(&self.func.body, &mut state)?;
        if flow == Flow::Next {
            self.verify_ensures(&state, tail_val.as_ref(), self.func.body.span)?;
        }

        Ok(self.summary.clone())
    }

    fn prove_obligation(
        &mut self,
        assumptions: &[Formula],
        goal: &Formula,
        span: Span,
        description: &str,
    ) -> Result<(), Diagnostic> {
        match prove(assumptions, goal) {
            ProofResult::Proved => {
                self.summary.obligations_proved += 1;
                Ok(())
            }
            ProofResult::Counterexample(ce) => Err(Diagnostic::new(
                DiagStage::Verifier,
                Some(span),
                format!("verification failed in '{}': {description}", self.func.name),
            )
            .with_note(format!("unproved goal: {goal}"))
            .with_note(format!("counterexample / state: {ce}"))),
        }
    }

    fn verify_ensures(
        &mut self,
        state: &SymState,
        ret_val: Option<&SymVal>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if is_contradictory(&state.path) {
            return Ok(());
        }
        for ens in &self.func.ensures {
            let goal = self.eval_spec_bool(&ens.expr, state, ret_val)?;
            self.prove_obligation(
                &state.path,
                &goal,
                ens.span.merge(span),
                "postcondition ('ensures') could not be proved",
            )?;
        }
        Ok(())
    }

    /// Returns `(optional tail value, control flow)`.
    fn verify_block(
        &mut self,
        block: &'a MirBlock,
        state: &mut SymState,
    ) -> Result<(Option<SymVal>, Flow), Diagnostic> {
        for stmt in &block.stmts {
            let flow = self.verify_stmt(stmt, state)?;
            if flow != Flow::Next {
                return Ok((None, flow));
            }
        }
        if let Some(tail) = &block.tail {
            let (v, flow) = self.verify_expr(tail, state)?;
            return Ok((Some(v), flow));
        }
        Ok((Some(SymVal::Unit), Flow::Next))
    }

    fn verify_loop_step_end(
        &mut self,
        cond: &'a MirExpr,
        invariants: &'a [MirContract],
        decreases: &'a [MirContract],
        step: Option<&'a MirBlock>,
        measures_before: &[(Term, Span)],
        state: &mut SymState,
    ) -> Result<(), Diagnostic> {
        if is_contradictory(&state.path) {
            return Ok(());
        }
        if let Some(step_block) = step {
            let (_, step_flow) = self.verify_block(step_block, state)?;
            if step_flow != Flow::Next || is_contradictory(&state.path) {
                return Ok(());
            }
        }
        for inv in invariants {
            let f = self.eval_spec_bool(&inv.expr, state, None)?;
            self.prove_obligation(
                &state.path,
                &f,
                inv.span,
                "loop invariant is not preserved by loop body",
            )?;
        }
        if !decreases.is_empty() {
            // Evaluate the runtime loop condition with fixed-width wrapping semantics
            // (never `eval_spec_bool` over unbounded `Z`) so a wrapping condition like
            // `x + 1 < x` cannot falsely look unsatisfiable at end-of-iteration.
            let mut cond_state = state.clone();
            let saved_summary = self.summary.clone();
            let (cond_val, cond_flow) = self.verify_expr(cond, &mut cond_state)?;
            self.summary = saved_summary;
            let cond_after = if cond_flow == Flow::Next {
                cond_val.as_bool()
            } else {
                Formula::False
            };
            for (dec, (m_before, _)) in decreases.iter().zip(measures_before) {
                let m_after = self.eval_spec_int(&dec.expr, state, None)?;
                self.prove_obligation(
                    &state.path,
                    &Formula::lt(m_after.clone(), m_before.clone()),
                    dec.span,
                    "loop decreases measure does not strictly decrease",
                )?;
                self.prove_obligation(
                    &cond_state.path,
                    &Formula::implies(cond_after.clone(), Formula::ge(m_after, Term::Const(0))),
                    dec.span,
                    "loop decreases measure may become negative after iteration",
                )?;
            }
        }
        Ok(())
    }

    fn verify_stmt(&mut self, stmt: &'a MirStmt, state: &mut SymState) -> Result<Flow, Diagnostic> {
        match stmt {
            MirStmt::Let { local, init, .. } => {
                let (val, flow) = self.verify_expr(init, state)?;
                if flow != Flow::Next {
                    return Ok(flow);
                }
                self.inject_type_invariants(&val, &self.func.locals[*local].ty, &mut state.path);
                state.locals.insert(*local, val);
                Ok(Flow::Next)
            }
            MirStmt::Assign { place, value, .. } => {
                let (val, flow) = self.verify_expr(value, state)?;
                if flow != Flow::Next {
                    return Ok(flow);
                }
                self.assign_place(place, val, state)
            }
            MirStmt::Return { value, span } => {
                let ret_val = if let Some(e) = value {
                    let (v, flow) = self.verify_expr(e, state)?;
                    if flow != Flow::Next {
                        return Ok(flow);
                    }
                    Some(v)
                } else {
                    Some(SymVal::Unit)
                };
                self.verify_ensures(state, ret_val.as_ref(), *span)?;
                Ok(Flow::Return)
            }
            MirStmt::Break { .. } => {
                if !is_contradictory(&state.path)
                    && let Some(ctx) = self.loop_stack.last_mut()
                {
                    ctx.break_states.push(state.clone());
                }
                Ok(Flow::Break)
            }
            MirStmt::Continue { .. } => {
                if let Some(ctx) = self.loop_stack.last() {
                    let cond = ctx.cond;
                    let invariants = ctx.invariants;
                    let decreases = ctx.decreases;
                    let step = ctx.step;
                    let measures_before = ctx.measures_before.clone();
                    self.verify_loop_step_end(
                        cond,
                        invariants,
                        decreases,
                        step,
                        &measures_before,
                        state,
                    )?;
                }
                Ok(Flow::Continue)
            }
            MirStmt::Assert { cond, span } => {
                let goal = self.eval_spec_bool(cond, state, None)?;
                self.prove_obligation(&state.path, &goal, *span, "assertion could not be proved")?;
                state.path.push(goal);
                Ok(Flow::Next)
            }
            MirStmt::Assume { cond, .. } => {
                let f = self.eval_spec_bool(cond, state, None)?;
                self.summary.trusted_assumptions.push(f.to_string());
                state.path.push(f);
                Ok(Flow::Next)
            }
            MirStmt::While {
                cond,
                invariants,
                decreases,
                body,
                step,
                span,
            } => {
                // 1. Base case: prove all invariants hold on loop entry
                for inv in invariants {
                    let f = self.eval_spec_bool(&inv.expr, state, None)?;
                    self.prove_obligation(
                        &state.path,
                        &f,
                        inv.span,
                        "loop invariant does not hold on loop entry",
                    )?;
                }

                // 2. Collect variables modified inside the loop condition, body, and step
                let mut modified = BTreeSet::new();
                collect_modified_locals_expr(cond, &mut modified);
                collect_modified_locals_block(body, &mut modified);
                if let Some(step_block) = step {
                    collect_modified_locals_block(step_block, &mut modified);
                }
                // Follow any `&mut` references (including those stored inside structs/enums or
                // `RefSubPlace` wrappers) whose pointee may be mutated through `*r` or a call.
                let mut ref_seeds = modified.clone();
                let mut array_mut_roots = BTreeSet::new();
                self.collect_mut_ref_uses_expr(cond, &mut ref_seeds, &mut array_mut_roots);
                self.collect_mut_ref_uses_block(body, &mut ref_seeds, &mut array_mut_roots);
                if let Some(step_block) = step {
                    self.collect_mut_ref_uses_block(
                        step_block,
                        &mut ref_seeds,
                        &mut array_mut_roots,
                    );
                }
                for lid in array_mut_roots {
                    if self
                        .func
                        .locals
                        .get(lid)
                        .is_some_and(|d| !self.ty_contains_mut_ref(&d.ty))
                    {
                        modified.insert(lid);
                    } else {
                        ref_seeds.insert(lid);
                    }
                }
                let mut visited_refs = BTreeSet::new();
                let mut worklist: Vec<LocalId> = ref_seeds.into_iter().collect();
                while let Some(lid) = worklist.pop() {
                    if !visited_refs.insert(lid) {
                        continue;
                    }
                    if let Some(val) = state.locals.get(&lid) {
                        let mut targets = Vec::new();
                        let mut has_nested_ref_param = false;
                        collect_reachable_ref_targets(val, &mut targets, &mut has_nested_ref_param);
                        if has_nested_ref_param {
                            modified.insert(lid);
                        }
                        for target in targets {
                            if modified.insert(target) {
                                worklist.push(target);
                            }
                        }
                    }
                }

                // 3. Inductive step: havoc modified locals while preserving container lengths & type bounds
                let mut loop_state = state.clone();
                self.havoc_locals(&modified, &mut loop_state);

                // Assume invariants
                for inv in invariants {
                    let f = self.eval_spec_bool(&inv.expr, &loop_state, None)?;
                    loop_state.path.push(f);
                }

                // Evaluate loop condition under loop_state (runtime wrapping semantics)
                let (cond_val, cond_flow) = self.verify_expr(cond, &mut loop_state)?;
                if cond_flow != Flow::Next {
                    return Ok(cond_flow);
                }
                let cond_f = cond_val.as_bool();
                // Snapshot post-cond state BEFORE assuming `cond_f` so normal loop exit
                // negates the exact runtime condition (including wrapping narrowing) rather
                // than re-evaluating `cond` in unbounded mathematical Z.
                let mut exit_state = loop_state.clone();
                loop_state.path.push(cond_f.clone());

                // Termination measure before body
                let mut measures_before = Vec::new();
                for dec in decreases {
                    let m = self.eval_spec_int(&dec.expr, &loop_state, None)?;
                    self.prove_obligation(
                        &loop_state.path,
                        &Formula::ge(m.clone(), Term::Const(0)),
                        dec.span,
                        "loop decreases measure may become negative",
                    )?;
                    measures_before.push((m, dec.span));
                }

                // Verify body with active loop context for `break` and `continue`
                self.loop_stack.push(LoopVerifyCtx {
                    cond,
                    invariants,
                    decreases,
                    step: step.as_ref(),
                    measures_before: measures_before.clone(),
                    break_states: Vec::new(),
                });
                let body_res = self.verify_block(body, &mut loop_state);
                let mut ctx = self.loop_stack.pop().expect("loop context pushed");
                let (_, body_flow) = body_res?;

                if body_flow == Flow::Next {
                    self.verify_loop_step_end(
                        cond,
                        invariants,
                        decreases,
                        step.as_ref(),
                        &measures_before,
                        &mut loop_state,
                    )?;
                }

                // 4. Exit state: if no reachable `break`, assume `!cond`; otherwise merge
                //    reachable normal exit (`exit_tag == 0`) with `break` states (`exit_tag == 1..=k`)
                //    using a single fresh selector, falling back to havoc if `k > 8`.
                const MAX_MERGED_BREAKS: usize = 8;
                if ctx.break_states.is_empty() {
                    exit_state.path.push(Formula::not(cond_f));
                } else if ctx.break_states.len() <= MAX_MERGED_BREAKS {
                    let base_path_len = exit_state.path.len();
                    let not_cond = Formula::not(cond_f);
                    let mut normal_check = exit_state.path.clone();
                    normal_check.push(not_cond.clone());
                    let normal_reachable = !is_contradictory(&normal_check);

                    if !normal_reachable && ctx.break_states.len() == 1 {
                        exit_state = ctx.break_states.pop().expect("len == 1");
                    } else {
                        let tag_var = Term::var(self.fresh_name("exit_tag"));
                        let lo = if normal_reachable { 0 } else { 1 };
                        let hi = ctx.break_states.len() as i128;
                        exit_state
                            .path
                            .push(Formula::ge(tag_var.clone(), Term::Const(lo)));
                        exit_state
                            .path
                            .push(Formula::Le(tag_var.clone(), Term::Const(hi)));
                        if normal_reachable {
                            exit_state.path.push(Formula::implies(
                                Formula::Eq(tag_var.clone(), Term::Const(0)),
                                not_cond,
                            ));
                        }
                        for (idx, bs) in ctx.break_states.iter().enumerate() {
                            if bs.path.len() > base_path_len {
                                let delta = Formula::and(bs.path[base_path_len..].to_vec());
                                exit_state.path.push(Formula::implies(
                                    Formula::Eq(tag_var.clone(), Term::Const((idx + 1) as i128)),
                                    delta,
                                ));
                            }
                        }

                        let exit_keys: Vec<LocalId> = exit_state.locals.keys().copied().collect();
                        for lid in exit_keys {
                            let exit_val = exit_state.locals[&lid].clone();
                            let all_same = ctx
                                .break_states
                                .iter()
                                .all(|bs| bs.locals.get(&lid) == Some(&exit_val));
                            if all_same {
                                continue;
                            }
                            let all_present = ctx
                                .break_states
                                .iter()
                                .all(|bs| bs.locals.contains_key(&lid));
                            let merged = if all_present {
                                if normal_reachable {
                                    let mut acc = Some(exit_val);
                                    for (idx, bs) in ctx.break_states.iter().enumerate() {
                                        let sel = Formula::Eq(
                                            tag_var.clone(),
                                            Term::Const((idx + 1) as i128),
                                        );
                                        acc = acc.and_then(|prev| {
                                            merge_sym_val(&sel, &bs.locals[&lid], &prev)
                                        });
                                    }
                                    acc
                                } else {
                                    let mut acc = Some(ctx.break_states[0].locals[&lid].clone());
                                    for (idx, bs) in ctx.break_states.iter().enumerate().skip(1) {
                                        let sel = Formula::Eq(
                                            tag_var.clone(),
                                            Term::Const((idx + 1) as i128),
                                        );
                                        acc = acc.and_then(|prev| {
                                            merge_sym_val(&sel, &bs.locals[&lid], &prev)
                                        });
                                    }
                                    acc
                                }
                            } else {
                                None
                            };
                            if let Some(val) = merged {
                                exit_state.locals.insert(lid, val);
                            } else {
                                let mut single = BTreeSet::new();
                                single.insert(lid);
                                self.havoc_locals(&single, &mut exit_state);
                            }
                        }
                    }
                } else {
                    let mut differing = BTreeSet::new();
                    for bs in &ctx.break_states {
                        for (&lid, exit_val) in &exit_state.locals {
                            if bs.locals.get(&lid) != Some(exit_val) {
                                differing.insert(lid);
                            }
                        }
                    }
                    if !differing.is_empty() {
                        self.havoc_locals(&differing, &mut exit_state);
                    }
                }
                let _ = span;
                *state = exit_state;
                Ok(Flow::Next)
            }
            MirStmt::Expr(e) => {
                let (_, flow) = self.verify_expr(e, state)?;
                Ok(flow)
            }
        }
    }

    fn havoc_locals(&mut self, modified: &BTreeSet<LocalId>, state: &mut SymState) {
        for &lid in modified {
            let decl = self.func.locals[lid].clone();
            let old_val = state.locals.get(&lid).cloned();
            let fresh_tag = self.fresh_name(&decl.name);
            let mut new_val = self.fresh_sym_val(&fresh_tag, &decl.ty, &mut state.path);

            // Preserve slice/array lengths when elements are mutated in place (e.g. `arr[i] = v`)
            if let (Some(SymVal::Container { len: old_len, .. }), SymVal::Container { arr, .. }) =
                (&old_val, &new_val)
                && matches!(decl.ty, Ty::Array(..) | Ty::SliceRef { .. })
            {
                new_val = SymVal::Container {
                    arr: arr.clone(),
                    len: old_len.clone(),
                };
            }
            // Keep reference target identity for `&mut` parameters while havocing pointee content
            if let Some(SymVal::RefParam { name, .. }) = &old_val
                && let Ty::Ref { inner, .. } = &decl.ty
            {
                let inner_tag = self.fresh_name(&format!("*{name}"));
                let target = self.fresh_sym_val(&inner_tag, inner, &mut state.path);
                new_val = SymVal::RefParam {
                    name: name.clone(),
                    target: Box::new(target),
                };
            }
            if let Some(SymVal::RefSubPlace { root, .. }) = &old_val
                && let Ty::Ref { inner, .. } = &decl.ty
            {
                let inner_tag = self.fresh_name(&format!("*sub_{}", decl.name));
                let target = self.fresh_sym_val(&inner_tag, inner, &mut state.path);
                new_val = SymVal::RefSubPlace {
                    root: *root,
                    target: Box::new(target),
                };
            }
            if let Some(SymVal::RefLocal(target_id)) = old_val {
                // Keep RefLocal binding intact; target local itself is havoced if in modified
                new_val = SymVal::RefLocal(target_id);
            }

            state.locals.insert(lid, new_val);
        }
    }

    fn inject_type_invariants(&self, val: &SymVal, ty: &Ty, path: &mut Vec<Formula>) {
        match (val, ty) {
            (SymVal::Int(t), Ty::I64 | Ty::Usize | Ty::U8 | Ty::U32 | Ty::I32) => {
                push_int_bounds(t, ty, path);
            }
            (SymVal::Enum { tag, .. }, Ty::Enum(eid)) => {
                let n = self.program.enums[*eid].variants.len() as i128;
                push_unique(path, Formula::ge(tag.clone(), Term::Const(0)));
                push_unique(path, Formula::lt(tag.clone(), Term::Const(n)));
            }
            _ => {}
        }
    }

    fn narrow_int_result(&mut self, val: SymVal, ty: &Ty, path: &mut Vec<Formula>) -> SymVal {
        let Some((lo, hi)) = int_width_bounds(ty) else {
            return val;
        };
        let SymVal::Int(t) = val else {
            return val;
        };
        if let Term::Const(c) = t {
            return SymVal::Int(Term::Const(wrap_int_const(c, ty)));
        }
        let in_range = Formula::and(vec![
            Formula::ge(t.clone(), Term::Const(lo)),
            Formula::Le(t.clone(), Term::Const(hi)),
        ]);
        if matches!(prove(path, &in_range), ProofResult::Proved) {
            SymVal::Int(t)
        } else {
            let fresh = Term::var(self.fresh_name("narrow"));
            push_int_bounds(&fresh, ty, path);
            SymVal::Int(fresh)
        }
    }

    fn resolve_call_arg_val(&self, val: &SymVal, state: &SymState) -> SymVal {
        match val {
            SymVal::RefLocal(lid) => SymVal::RefParam {
                name: self.func.locals[*lid].name.clone(),
                target: Box::new(
                    state
                        .locals
                        .get(lid)
                        .cloned()
                        .unwrap_or(SymVal::Int(Term::var("__ref"))),
                ),
            },
            SymVal::RefSubPlace { root, target } => SymVal::RefParam {
                name: self.func.locals[*root].name.clone(),
                target: target.clone(),
            },
            other => other.clone(),
        }
    }

    fn havoc_ref_root(&mut self, root: LocalId, state: &mut SymState) {
        let mut to_havoc = BTreeSet::new();
        let mut stack = vec![root];
        while let Some(lid) = stack.pop() {
            if !to_havoc.insert(lid) {
                continue;
            }
            match state.locals.get(&lid) {
                Some(SymVal::RefLocal(target)) => stack.push(*target),
                Some(SymVal::RefSubPlace { root: outer, .. }) => stack.push(*outer),
                _ => {}
            }
        }
        self.havoc_locals(&to_havoc, state);
    }

    fn update_ref_target_in_expr(expr: &MirExpr, new_ref: SymVal, state: &mut SymState) {
        match &expr.kind {
            MirExprKind::Local(lid) => {
                state.locals.insert(*lid, new_ref);
            }
            MirExprKind::Field {
                base, field_idx, ..
            } => {
                let mut path = vec![*field_idx];
                let mut cur = base.as_ref();
                while let MirExprKind::Field {
                    base: inner,
                    field_idx: fi,
                    ..
                } = &cur.kind
                {
                    path.push(*fi);
                    cur = inner.as_ref();
                }
                if let MirExprKind::Local(mut root_lid) = cur.kind {
                    while let Some(SymVal::RefLocal(next)) = state.locals.get(&root_lid) {
                        root_lid = *next;
                    }
                    if let Some(root_val) = state.locals.get_mut(&root_lid) {
                        let mut slot = root_val;
                        for &fi in path.iter().rev() {
                            slot = match slot {
                                SymVal::Struct(fields) => match fields.get_mut(fi) {
                                    Some(f) => f,
                                    None => return,
                                },
                                SymVal::RefParam { target, .. }
                                | SymVal::RefSubPlace { target, .. } => match target.as_mut() {
                                    SymVal::Struct(fields) => match fields.get_mut(fi) {
                                        Some(f) => f,
                                        None => return,
                                    },
                                    _ => return,
                                },
                                _ => return,
                            };
                        }
                        *slot = new_ref;
                    }
                }
            }
            _ => {}
        }
    }

    fn peek_expr_sym_val(&self, expr: &MirExpr, state: &SymState) -> Option<SymVal> {
        match &expr.kind {
            MirExprKind::Local(lid) => state.locals.get(lid).cloned(),
            MirExprKind::Field {
                base, field_idx, ..
            } => {
                let bv = self.peek_expr_sym_val(base, state)?;
                let derefed = self.deref_sym_val(&bv, state);
                match derefed {
                    SymVal::Struct(fields) => fields.get(*field_idx).cloned(),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn resolve_place_root_local(&self, place: &MirPlace, state: &SymState) -> Option<LocalId> {
        match &place.kind {
            MirPlaceKind::Local(lid) => Some(*lid),
            MirPlaceKind::Field { base, .. } | MirPlaceKind::Index { base, .. } => {
                self.resolve_place_root_local(base, state)
            }
            MirPlaceKind::Deref(expr) => self.resolve_expr_root_local(expr, state),
        }
    }

    fn resolve_expr_root_local(&self, expr: &MirExpr, state: &SymState) -> Option<LocalId> {
        match &expr.kind {
            MirExprKind::Local(lid) => match state.locals.get(lid) {
                Some(SymVal::RefLocal(target)) => Some(*target),
                Some(SymVal::RefSubPlace { root, .. }) => Some(*root),
                _ => Some(*lid),
            },
            MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
                self.resolve_place_root_local(place, state)
            }
            MirExprKind::SubSlice { base, .. } => self.resolve_expr_root_local(base, state),
            MirExprKind::Field {
                base, field_idx, ..
            } => {
                if let Some(SymVal::Struct(fields)) = self
                    .peek_expr_sym_val(base, state)
                    .map(|v| self.deref_sym_val(&v, state))
                {
                    match fields.get(*field_idx) {
                        Some(SymVal::RefLocal(target)) => return Some(*target),
                        Some(SymVal::RefSubPlace { root, .. }) => return Some(*root),
                        _ => {}
                    }
                }
                self.resolve_expr_root_local(base, state)
            }
            _ => None,
        }
    }

    fn collect_mut_ref_uses_block(
        &self,
        block: &MirBlock,
        out: &mut BTreeSet<LocalId>,
        array_mut_out: &mut BTreeSet<LocalId>,
    ) {
        for stmt in &block.stmts {
            match stmt {
                MirStmt::Let { init, .. } => {
                    if self.ty_contains_mut_ref(&init.ty) {
                        collect_referenced_locals_expr(init, out);
                    }
                    self.collect_mut_ref_uses_expr(init, out, array_mut_out);
                }
                MirStmt::Assign { place, value, .. } => {
                    if let Some(deref_e) = outermost_deref_expr(&place.kind) {
                        collect_referenced_locals_expr(deref_e, out);
                    }
                    self.collect_mut_ref_uses_place(place, out, array_mut_out);
                    if self.ty_contains_mut_ref(&value.ty) {
                        collect_referenced_locals_expr(value, out);
                    }
                    self.collect_mut_ref_uses_expr(value, out, array_mut_out);
                }
                MirStmt::Expr(e) => self.collect_mut_ref_uses_expr(e, out, array_mut_out),
                MirStmt::Return { value, .. } => {
                    if let Some(v) = value {
                        self.collect_mut_ref_uses_expr(v, out, array_mut_out);
                    }
                }
                MirStmt::While {
                    cond, body, step, ..
                } => {
                    self.collect_mut_ref_uses_expr(cond, out, array_mut_out);
                    self.collect_mut_ref_uses_block(body, out, array_mut_out);
                    if let Some(s) = step {
                        self.collect_mut_ref_uses_block(s, out, array_mut_out);
                    }
                }
                MirStmt::Break { .. }
                | MirStmt::Continue { .. }
                | MirStmt::Assert { .. }
                | MirStmt::Assume { .. } => {}
            }
        }
        if let Some(t) = &block.tail {
            self.collect_mut_ref_uses_expr(t, out, array_mut_out);
        }
    }

    fn collect_mut_ref_uses_place(
        &self,
        place: &MirPlace,
        out: &mut BTreeSet<LocalId>,
        array_mut_out: &mut BTreeSet<LocalId>,
    ) {
        match &place.kind {
            MirPlaceKind::Local(_) => {}
            MirPlaceKind::Deref(e) => self.collect_mut_ref_uses_expr(e, out, array_mut_out),
            MirPlaceKind::Field { base, .. } => {
                self.collect_mut_ref_uses_place(base, out, array_mut_out);
            }
            MirPlaceKind::Index { base, index, .. } => {
                self.collect_mut_ref_uses_place(base, out, array_mut_out);
                self.collect_mut_ref_uses_expr(index, out, array_mut_out);
            }
        }
    }

    fn collect_mut_ref_uses_expr(
        &self,
        expr: &MirExpr,
        out: &mut BTreeSet<LocalId>,
        array_mut_out: &mut BTreeSet<LocalId>,
    ) {
        match &expr.kind {
            MirExprKind::Call { args, .. } | MirExprKind::ExternCall { args, .. } => {
                for a in args {
                    if self.ty_contains_mut_ref(&a.ty) {
                        collect_referenced_locals_expr(a, out);
                    }
                    self.collect_mut_ref_uses_expr(a, out, array_mut_out);
                }
            }
            MirExprKind::If {
                cond,
                then_block,
                else_expr,
            } => {
                self.collect_mut_ref_uses_expr(cond, out, array_mut_out);
                self.collect_mut_ref_uses_block(then_block, out, array_mut_out);
                if let Some(e) = else_expr {
                    self.collect_mut_ref_uses_expr(e, out, array_mut_out);
                }
            }
            MirExprKind::Block(b) => self.collect_mut_ref_uses_block(b, out, array_mut_out),
            MirExprKind::Match { scrutinee, arms } => {
                if self.ty_contains_mut_ref(&scrutinee.ty) {
                    collect_referenced_locals_expr(scrutinee, out);
                }
                self.collect_mut_ref_uses_expr(scrutinee, out, array_mut_out);
                for arm in arms {
                    self.collect_mut_ref_uses_expr(&arm.body, out, array_mut_out);
                }
            }
            MirExprKind::StructLit { fields, .. } => {
                for f in fields {
                    if self.ty_contains_mut_ref(&f.ty) {
                        collect_referenced_locals_expr(f, out);
                    }
                    self.collect_mut_ref_uses_expr(f, out, array_mut_out);
                }
            }
            MirExprKind::EnumLit {
                payload: Some(p), ..
            } => {
                if self.ty_contains_mut_ref(&p.ty) {
                    collect_referenced_locals_expr(p, out);
                }
                self.collect_mut_ref_uses_expr(p, out, array_mut_out);
            }
            MirExprKind::AddrOf { place, mutable } => {
                if *mutable || self.ty_contains_mut_ref(&place.ty) {
                    collect_referenced_locals_place(place, out);
                } else {
                    self.collect_mut_ref_uses_place(place, out, array_mut_out);
                }
            }
            MirExprKind::ArrayToSlice { place, .. } => {
                if self.ty_contains_mut_ref(&place.ty) {
                    collect_referenced_locals_place(place, out);
                } else {
                    self.collect_mut_ref_uses_place(place, out, array_mut_out);
                }
            }
            MirExprKind::BuiltinCall { args, .. } => {
                for a in args {
                    self.collect_mut_ref_uses_expr(a, out, array_mut_out);
                }
            }
            MirExprKind::ArrayLit(args) => {
                for a in args {
                    if self.ty_contains_mut_ref(&a.ty) {
                        collect_referenced_locals_expr(a, array_mut_out);
                    }
                    self.collect_mut_ref_uses_expr(a, out, array_mut_out);
                }
            }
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
                self.collect_mut_ref_uses_expr(lhs, out, array_mut_out);
                self.collect_mut_ref_uses_expr(rhs, out, array_mut_out);
            }
            MirExprKind::ArrayRepeat { elem: inner, .. } => {
                if self.ty_contains_mut_ref(&inner.ty) {
                    collect_referenced_locals_expr(inner, array_mut_out);
                }
                self.collect_mut_ref_uses_expr(inner, out, array_mut_out);
            }
            MirExprKind::Unary { expr: inner, .. }
            | MirExprKind::Cast { expr: inner, .. }
            | MirExprKind::Deref(inner)
            | MirExprKind::Field { base: inner, .. }
            | MirExprKind::Len(inner)
            | MirExprKind::Old(inner)
            | MirExprKind::HeapAlloc { count: inner, .. }
            | MirExprKind::HeapFree { ptr: inner }
            | MirExprKind::HeapIsNull { ptr: inner }
            | MirExprKind::StrPtr(inner) => {
                self.collect_mut_ref_uses_expr(inner, out, array_mut_out);
            }
            MirExprKind::HeapWrite {
                ptr, index, value, ..
            } => {
                self.collect_mut_ref_uses_expr(ptr, out, array_mut_out);
                self.collect_mut_ref_uses_expr(index, out, array_mut_out);
                self.collect_mut_ref_uses_expr(value, out, array_mut_out);
            }
            MirExprKind::SubSlice {
                base, start, end, ..
            } => {
                self.collect_mut_ref_uses_expr(base, out, array_mut_out);
                self.collect_mut_ref_uses_expr(start, out, array_mut_out);
                self.collect_mut_ref_uses_expr(end, out, array_mut_out);
            }
            _ => {}
        }
    }

    fn ty_contains_mut_ref(&self, ty: &Ty) -> bool {
        let mut seen_structs = HashSet::new();
        let mut seen_enums = HashSet::new();
        self.ty_contains_mut_ref_inner(ty, &mut seen_structs, &mut seen_enums)
    }

    fn ty_contains_mut_ref_inner(
        &self,
        ty: &Ty,
        seen_structs: &mut HashSet<StructId>,
        seen_enums: &mut HashSet<EnumId>,
    ) -> bool {
        match ty {
            Ty::Ref { mutable: true, .. } | Ty::SliceRef { mutable: true, .. } => true,
            // An immutable ref/slice to a type containing `&mut` still permits writing through `*s.r`.
            Ty::Ref {
                inner,
                mutable: false,
            } => self.ty_contains_mut_ref_inner(inner, seen_structs, seen_enums),
            Ty::SliceRef {
                elem,
                mutable: false,
            } => self.ty_contains_mut_ref_inner(elem, seen_structs, seen_enums),
            Ty::Array(elem, _) => self.ty_contains_mut_ref_inner(elem, seen_structs, seen_enums),
            Ty::Struct(sid) => {
                if !seen_structs.insert(*sid) {
                    return false;
                }
                self.program.structs[*sid]
                    .fields
                    .iter()
                    .any(|f| self.ty_contains_mut_ref_inner(&f.ty, seen_structs, seen_enums))
            }
            Ty::Enum(eid) => {
                if !seen_enums.insert(*eid) {
                    return false;
                }
                self.program.enums[*eid].variants.iter().any(|v| {
                    v.payload.as_ref().is_some_and(|p| {
                        self.ty_contains_mut_ref_inner(p, seen_structs, seen_enums)
                    })
                })
            }
            _ => false,
        }
    }

    fn havoc_nested_mut_targets_in_arg(
        &mut self,
        arg_expr: &MirExpr,
        arg_val: &SymVal,
        pty: &Ty,
        deref_outer: bool,
        state: &mut SymState,
    ) {
        if !self.ty_contains_mut_ref(pty) {
            return;
        }
        let inspected = if deref_outer && matches!(pty, Ty::Ref { .. }) {
            self.deref_sym_val(arg_val, state)
        } else {
            arg_val.clone()
        };
        let mut to_havoc = BTreeSet::new();
        let mut stack = Vec::new();
        let mut has_nested_ref_param = false;
        collect_reachable_ref_targets(&inspected, &mut stack, &mut has_nested_ref_param);
        let mut visited_refs = BTreeSet::new();
        while let Some(lid) = stack.pop() {
            if !visited_refs.insert(lid) {
                continue;
            }
            if let Some(target_val) = state.locals.get(&lid) {
                collect_reachable_ref_targets(target_val, &mut stack, &mut has_nested_ref_param);
            }
            to_havoc.insert(lid);
        }
        if has_nested_ref_param {
            let mut roots = BTreeSet::new();
            collect_expr_root_local(arg_expr, &mut roots);
            to_havoc.extend(roots);
        }
        if !to_havoc.is_empty() {
            self.havoc_locals(&to_havoc, state);
        }
    }

    fn bind_ref_for_aggregate(expr: &MirExpr, val: SymVal) -> SymVal {
        match (&expr.kind, val) {
            (MirExprKind::Local(lid), SymVal::RefParam { target, .. }) => {
                SymVal::RefSubPlace { root: *lid, target }
            }
            (_, other) => other,
        }
    }

    fn havoc_mut_ref_arg(
        &mut self,
        arg_expr: &'a MirExpr,
        arg_val: &SymVal,
        new_target: SymVal,
        state: &mut SymState,
    ) -> Result<(), Diagnostic> {
        match &arg_expr.kind {
            MirExprKind::AddrOf { place, .. } => {
                let _ = self.assign_place(place, new_target, state)?;
            }
            MirExprKind::Local(lid) => match arg_val {
                SymVal::RefLocal(target_lid) => {
                    state.locals.insert(*target_lid, new_target);
                }
                SymVal::RefSubPlace { root, .. } => {
                    self.havoc_ref_root(*root, state);
                    state.locals.insert(
                        *lid,
                        SymVal::RefSubPlace {
                            root: *root,
                            target: Box::new(new_target),
                        },
                    );
                }
                SymVal::RefParam { name, .. } => {
                    state.locals.insert(
                        *lid,
                        SymVal::RefParam {
                            name: name.clone(),
                            target: Box::new(new_target),
                        },
                    );
                }
                _ => {}
            },
            _ => match arg_val {
                SymVal::RefLocal(lid) => {
                    state.locals.insert(*lid, new_target);
                }
                SymVal::RefSubPlace { root, .. } => {
                    self.havoc_ref_root(*root, state);
                    Self::update_ref_target_in_expr(
                        arg_expr,
                        SymVal::RefSubPlace {
                            root: *root,
                            target: Box::new(new_target),
                        },
                        state,
                    );
                }
                _ => {}
            },
        }
        Ok(())
    }

    fn coerce_enum_payload(
        &mut self,
        payload: &SymVal,
        ty: &Ty,
        base_name: &str,
        path: &mut Vec<Formula>,
    ) -> SymVal {
        match (payload, ty) {
            (SymVal::Int(_), t) if t.is_int() => payload.clone(),
            (SymVal::Float(_), Ty::F64)
            | (SymVal::HeapPtr(_), Ty::HeapPtr(_))
            | (SymVal::Bool(_), Ty::Bool)
            | (SymVal::Container { .. }, Ty::Array(..) | Ty::SliceRef { .. } | Ty::Str)
            | (SymVal::Struct(_), Ty::Struct(_))
            | (SymVal::Enum { .. }, Ty::Enum(_))
            | (
                SymVal::RefLocal(_) | SymVal::RefSubPlace { .. } | SymVal::RefParam { .. },
                Ty::Ref { .. },
            )
            | (SymVal::Unit, Ty::Unit) => payload.clone(),
            (SymVal::Int(t), Ty::Bool) => SymVal::Bool(Formula::Ne(t.clone(), Term::Const(0))),
            (SymVal::Bool(_), t) if t.is_int() => SymVal::Int(payload.as_int()),
            _ => {
                let fresh = self.fresh_name(base_name);
                self.fresh_sym_val(&fresh, ty, path)
            }
        }
    }

    fn assign_place(
        &mut self,
        place: &'a MirPlace,
        val: SymVal,
        state: &mut SymState,
    ) -> Result<Flow, Diagnostic> {
        match &place.kind {
            MirPlaceKind::Local(lid) => {
                self.inject_type_invariants(&val, &place.ty, &mut state.path);
                state.locals.insert(*lid, val);
                Ok(Flow::Next)
            }
            MirPlaceKind::Deref(ptr_expr) => {
                let (ptr_val, flow) = self.verify_expr(ptr_expr, state)?;
                if flow != Flow::Next {
                    return Ok(flow);
                }
                match ptr_val {
                    SymVal::RefLocal(target_lid) => {
                        state.locals.insert(target_lid, val);
                    }
                    SymVal::RefSubPlace { root, .. } => {
                        self.havoc_ref_root(root, state);
                        Self::update_ref_target_in_expr(
                            ptr_expr,
                            SymVal::RefSubPlace {
                                root,
                                target: Box::new(val),
                            },
                            state,
                        );
                    }
                    SymVal::RefParam { name, .. } => {
                        Self::update_ref_target_in_expr(
                            ptr_expr,
                            SymVal::RefParam {
                                name,
                                target: Box::new(val),
                            },
                            state,
                        );
                    }
                    _ => {}
                }
                Ok(Flow::Next)
            }
            MirPlaceKind::Field {
                base, field_idx, ..
            } => {
                let (cur_base, flow) = self.read_place(base, state)?;
                if flow != Flow::Next {
                    return Ok(flow);
                }
                match cur_base {
                    SymVal::Struct(mut fields) => {
                        fields[*field_idx] = val;
                        self.assign_place(base, SymVal::Struct(fields), state)
                    }
                    SymVal::RefLocal(target_lid) => {
                        if let Some(SymVal::Struct(mut fields)) =
                            state.locals.get(&target_lid).cloned()
                        {
                            fields[*field_idx] = val;
                            state.locals.insert(target_lid, SymVal::Struct(fields));
                        }
                        Ok(Flow::Next)
                    }
                    SymVal::RefSubPlace { root, target } => {
                        if let SymVal::Struct(mut fields) = *target {
                            fields[*field_idx] = val;
                            self.havoc_ref_root(root, state);
                            return self.assign_place(
                                base,
                                SymVal::RefSubPlace {
                                    root,
                                    target: Box::new(SymVal::Struct(fields)),
                                },
                                state,
                            );
                        }
                        self.havoc_ref_root(root, state);
                        Ok(Flow::Next)
                    }
                    SymVal::RefParam { name, target } => {
                        if let SymVal::Struct(mut fields) = *target {
                            fields[*field_idx] = val;
                            return self.assign_place(
                                base,
                                SymVal::RefParam {
                                    name,
                                    target: Box::new(SymVal::Struct(fields)),
                                },
                                state,
                            );
                        }
                        Ok(Flow::Next)
                    }
                    _ => Ok(Flow::Next),
                }
            }
            MirPlaceKind::Index {
                base,
                index,
                check_id,
                ..
            } => {
                let (idx_val, idx_flow) = self.verify_expr(index, state)?;
                if idx_flow != Flow::Next {
                    return Ok(idx_flow);
                }
                let idx_term = idx_val.as_int();
                let (container, base_flow) = self.read_place(base, state)?;
                if base_flow != Flow::Next {
                    return Ok(base_flow);
                }
                let (arr_term, len_term) = self.extract_container(&container, state);

                // Prove `0 <= idx < len`
                self.prove_bounds(
                    &state.path,
                    &idx_term,
                    &len_term,
                    *check_id,
                    place.span,
                    "indexed write out of bounds",
                )?;

                let new_arr = Term::Store(
                    Box::new(arr_term),
                    Box::new(idx_term),
                    Box::new(val.as_int()),
                );
                let updated = SymVal::Container {
                    arr: new_arr,
                    len: len_term,
                };
                self.assign_place(base, updated, state)
            }
        }
    }

    fn read_place(
        &mut self,
        place: &'a MirPlace,
        state: &mut SymState,
    ) -> Result<(SymVal, Flow), Diagnostic> {
        match &place.kind {
            MirPlaceKind::Local(lid) => Ok((
                state
                    .locals
                    .get(lid)
                    .cloned()
                    .unwrap_or_else(|| SymVal::Int(Term::var(&self.func.locals[*lid].name))),
                Flow::Next,
            )),
            MirPlaceKind::Deref(ptr_expr) => {
                let (ptr_val, flow) = self.verify_expr(ptr_expr, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                Ok((self.deref_sym_val(&ptr_val, state), Flow::Next))
            }
            MirPlaceKind::Field {
                base, field_idx, ..
            } => {
                let (bv, flow) = self.read_place(base, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                let derefed = match bv {
                    SymVal::RefLocal(_) | SymVal::RefSubPlace { .. } | SymVal::RefParam { .. } => {
                        self.deref_sym_val(&bv, state)
                    }
                    other => other,
                };
                match derefed {
                    SymVal::Struct(fields) => Ok((fields[*field_idx].clone(), Flow::Next)),
                    _ => {
                        let tag = self.fresh_name("field_opaque");
                        Ok((SymVal::Int(Term::var(tag)), Flow::Next))
                    }
                }
            }
            MirPlaceKind::Index {
                base,
                index,
                check_id,
                ..
            } => {
                let (container, bflow) = self.read_place(base, state)?;
                if bflow != Flow::Next {
                    return Ok((SymVal::Unit, bflow));
                }
                let (idx_val, iflow) = self.verify_expr(index, state)?;
                if iflow != Flow::Next {
                    return Ok((SymVal::Unit, iflow));
                }
                let idx_term = idx_val.as_int();
                let (arr_term, len_term) = self.extract_container(&container, state);
                self.prove_bounds(
                    &state.path,
                    &idx_term,
                    &len_term,
                    *check_id,
                    place.span,
                    "array/slice index out of bounds",
                )?;
                let sel = Term::Select(Box::new(arr_term), Box::new(idx_term));
                Ok((
                    self.term_to_symval(sel, &place.ty, &mut state.path),
                    Flow::Next,
                ))
            }
        }
    }

    fn deref_sym_val(&self, val: &SymVal, state: &SymState) -> SymVal {
        match val {
            SymVal::RefLocal(lid) => state
                .locals
                .get(lid)
                .cloned()
                .unwrap_or(SymVal::Int(Term::var("__deref"))),
            SymVal::RefSubPlace { target, .. } | SymVal::RefParam { target, .. } => {
                (**target).clone()
            }
            other => other.clone(),
        }
    }

    fn extract_container(&self, val: &SymVal, state: &SymState) -> (Term, Term) {
        match val {
            SymVal::Container { arr, len } => (arr.clone(), len.clone()),
            SymVal::RefLocal(_) | SymVal::RefSubPlace { .. } | SymVal::RefParam { .. } => {
                let inner = self.deref_sym_val(val, state);
                self.extract_container(&inner, state)
            }
            _ => (Term::var("__arr"), Term::var("__len")),
        }
    }

    fn term_to_symval(&self, t: Term, ty: &Ty, path: &mut Vec<Formula>) -> SymVal {
        match ty {
            Ty::Bool => SymVal::Bool(Formula::Ne(t, Term::Const(0))),
            Ty::F64 => SymVal::Float(t.to_string()),
            Ty::HeapPtr(_) => SymVal::HeapPtr(t),
            Ty::Unit => SymVal::Unit,
            _ => {
                if ty.is_int() {
                    push_int_bounds(&t, ty, path);
                }
                SymVal::Int(t)
            }
        }
    }

    fn prove_bounds(
        &mut self,
        path: &[Formula],
        idx: &Term,
        len: &Term,
        check_id: CheckId,
        span: Span,
        msg: &str,
    ) -> Result<(), Diagnostic> {
        let goal = Formula::and(vec![
            Formula::ge(idx.clone(), Term::Const(0)),
            Formula::lt(idx.clone(), len.clone()),
        ]);
        self.prove_obligation(path, &goal, span, msg)?;
        if self.proved_checks.insert(check_id) {
            self.summary.bounds_checks_eliminated += 1;
        }
        Ok(())
    }

    fn verify_short_circuit(
        &mut self,
        lhs: &'a MirExpr,
        rhs: &'a MirExpr,
        is_and: bool,
        state: &mut SymState,
    ) -> Result<(SymVal, Flow), Diagnostic> {
        let (lv, lflow) = self.verify_expr(lhs, state)?;
        if lflow != Flow::Next {
            return Ok((SymVal::Unit, lflow));
        }
        let lf = lv.as_bool();
        let branch_cond = if is_and {
            lf.clone()
        } else {
            Formula::not(lf.clone())
        };
        let short_val = SymVal::Bool(bool_formula(!is_and));

        let base_path_len = state.path.len();
        let mut rhs_state = state.clone();
        rhs_state.path.push(branch_cond.clone());
        if is_contradictory(&rhs_state.path) {
            return Ok((short_val, Flow::Next));
        }

        let mut short_check = state.path.clone();
        short_check.push(Formula::not(branch_cond.clone()));
        let short_reachable = !is_contradictory(&short_check);

        let (rv, rflow) = self.verify_expr(rhs, &mut rhs_state)?;
        if !short_reachable {
            *state = rhs_state;
            return Ok((rv, rflow));
        }
        if rflow != Flow::Next {
            state.path.push(Formula::not(branch_cond));
            return Ok((short_val, Flow::Next));
        }

        if rhs_state.path.len() > base_path_len + 1 {
            let new_rhs = Formula::and(rhs_state.path[base_path_len + 1..].to_vec());
            state
                .path
                .push(Formula::implies(branch_cond.clone(), new_rhs));
        }
        let keys: Vec<LocalId> = state.locals.keys().copied().collect();
        for lid in keys {
            if let (Some(lv_loc), Some(rv_loc)) =
                (state.locals.get(&lid).cloned(), rhs_state.locals.get(&lid))
            {
                if &lv_loc == rv_loc {
                    continue;
                }
                let merged = merge_sym_val(&branch_cond, rv_loc, &lv_loc).unwrap_or_else(|| {
                    let tag = self.fresh_name(&format!("sc_merge_{}", self.func.locals[lid].name));
                    let ty = self.func.locals[lid].ty.clone();
                    self.fresh_sym_val(&tag, &ty, &mut state.path)
                });
                state.locals.insert(lid, merged);
            }
        }
        let combined = if is_and {
            Formula::and(vec![lf, rv.as_bool()])
        } else {
            Formula::or(vec![lf, rv.as_bool()])
        };
        Ok((SymVal::Bool(combined), Flow::Next))
    }

    fn verify_expr(
        &mut self,
        expr: &'a MirExpr,
        state: &mut SymState,
    ) -> Result<(SymVal, Flow), Diagnostic> {
        match &expr.kind {
            MirExprKind::IntLit(v) => Ok((SymVal::Int(Term::Const(*v as i128)), Flow::Next)),
            MirExprKind::UsizeLit(v) => Ok((SymVal::Int(Term::Const(*v as i128)), Flow::Next)),
            MirExprKind::FloatLit(v) => Ok((SymVal::Float(format_concrete_f64(*v)), Flow::Next)),
            MirExprKind::BoolLit(b) => Ok((
                SymVal::Bool(if *b { Formula::True } else { Formula::False }),
                Flow::Next,
            )),
            MirExprKind::StrLit(s) => Ok((
                SymVal::Container {
                    arr: Term::var(format!("\"str_{}\"", s.len())),
                    len: Term::Const(s.len() as i128),
                },
                Flow::Next,
            )),
            MirExprKind::Unit => Ok((SymVal::Unit, Flow::Next)),
            MirExprKind::Local(lid) => {
                let val = state
                    .locals
                    .get(lid)
                    .cloned()
                    .unwrap_or_else(|| SymVal::Int(Term::var(&self.func.locals[*lid].name)));
                Ok((val, Flow::Next))
            }
            MirExprKind::Binary {
                op,
                lhs,
                rhs,
                div_check_id,
                ..
            } => {
                if *op == BinOp::And {
                    return self.verify_short_circuit(lhs, rhs, true, state);
                }
                if *op == BinOp::Or {
                    return self.verify_short_circuit(lhs, rhs, false, state);
                }

                let (lv, lflow) = self.verify_expr(lhs, state)?;
                if lflow != Flow::Next {
                    return Ok((SymVal::Unit, lflow));
                }
                let (rv, rflow) = self.verify_expr(rhs, state)?;
                if rflow != Flow::Next {
                    return Ok((SymVal::Unit, rflow));
                }

                let is_float = lhs.ty.is_float() || rhs.ty.is_float();
                if matches!(op, BinOp::Div | BinOp::Rem) && !is_float {
                    let denom = rv.as_int();
                    self.prove_obligation(
                        &state.path,
                        &Formula::Ne(denom, Term::Const(0)),
                        expr.span,
                        "division or remainder by zero could not be ruled out",
                    )?;
                    if let Some(cid) = div_check_id
                        && self.proved_checks.insert(*cid)
                    {
                        self.summary.div_checks_eliminated += 1;
                    }
                }

                let mut res = self.combine_binary(*op, lv, rv);
                if !is_float
                    && expr.ty.is_int()
                    && matches!(
                        op,
                        BinOp::Add
                            | BinOp::Sub
                            | BinOp::Mul
                            | BinOp::Div
                            | BinOp::Rem
                            | BinOp::BitAnd
                            | BinOp::BitOr
                            | BinOp::BitXor
                            | BinOp::Shl
                            | BinOp::Shr
                    )
                {
                    res = self.narrow_int_result(res, &expr.ty, &mut state.path);
                }
                Ok((res, Flow::Next))
            }
            MirExprKind::Unary { op, expr: inner } => {
                let (v, flow) = self.verify_expr(inner, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                let res = match op {
                    MirUnaryOp::Neg => {
                        if let SymVal::Float(ref s) = v {
                            if let Some(f) = parse_concrete_f64(s) {
                                SymVal::Float(format_concrete_f64(-f))
                            } else {
                                SymVal::Float(self.fresh_name("fneg"))
                            }
                        } else {
                            let neg = SymVal::Int(Term::neg(v.as_int()));
                            self.narrow_int_result(neg, &expr.ty, &mut state.path)
                        }
                    }
                    MirUnaryOp::Not => SymVal::Bool(Formula::not(v.as_bool())),
                };
                Ok((res, Flow::Next))
            }
            MirExprKind::Cast {
                expr: inner,
                from,
                to,
            } => {
                let (v, flow) = self.verify_expr(inner, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                if from == to {
                    return Ok((v, Flow::Next));
                }
                if *to == Ty::F64 {
                    return Ok((SymVal::Float(self.fresh_name("cast_f64")), Flow::Next));
                }
                if *from == Ty::F64 {
                    let res = if *to == Ty::Bool {
                        SymVal::Bool(Formula::Ne(
                            Term::var(self.fresh_name("fcmp")),
                            Term::Const(0),
                        ))
                    } else {
                        let tag = self.fresh_name("cast_from_f64");
                        self.fresh_sym_val(&tag, to, &mut state.path)
                    };
                    return Ok((res, Flow::Next));
                }
                if matches!(to, Ty::HeapPtr(_)) {
                    return Ok((SymVal::HeapPtr(v.as_int()), Flow::Next));
                }
                if *to == Ty::Bool {
                    return Ok((SymVal::Bool(v.as_bool()), Flow::Next));
                }
                let t = v.as_int();
                if from.is_signed() && to.is_int() && !to.is_signed() {
                    self.prove_obligation(
                        &state.path,
                        &Formula::ge(t.clone(), Term::Const(0)),
                        expr.span,
                        &format!(
                            "cast from {} to {} requires a provably non-negative value",
                            from.display(&self.program.structs, &self.program.enums),
                            to.display(&self.program.structs, &self.program.enums)
                        ),
                    )?;
                }
                let narrowed = self.narrow_int_result(SymVal::Int(t), to, &mut state.path);
                Ok((narrowed, Flow::Next))
            }
            MirExprKind::Deref(inner) => {
                let (v, flow) = self.verify_expr(inner, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                Ok((self.deref_sym_val(&v, state), Flow::Next))
            }
            MirExprKind::AddrOf { place, mutable } => {
                if let MirPlaceKind::Local(lid) = place.kind {
                    Ok((SymVal::RefLocal(lid), Flow::Next))
                } else if let MirPlaceKind::Deref(inner) = &place.kind {
                    let (ptr_val, flow) = self.verify_expr(inner, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                    let resolved = match ptr_val {
                        SymVal::RefLocal(target_lid) => SymVal::RefLocal(target_lid),
                        SymVal::RefSubPlace { root, target } => {
                            SymVal::RefSubPlace { root, target }
                        }
                        SymVal::RefParam { name, target } => {
                            if *mutable
                                && let Some(root) = self.resolve_expr_root_local(inner, state)
                            {
                                SymVal::RefSubPlace { root, target }
                            } else {
                                SymVal::RefParam { name, target }
                            }
                        }
                        other => {
                            let inner_v = self.deref_sym_val(&other, state);
                            SymVal::RefParam {
                                name: self.fresh_name("ref"),
                                target: Box::new(inner_v),
                            }
                        }
                    };
                    Ok((resolved, Flow::Next))
                } else {
                    let (v, flow) = self.read_place(place, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                    let ref_val = if *mutable
                        && let Some(root) = self.resolve_place_root_local(place, state)
                    {
                        SymVal::RefSubPlace {
                            root,
                            target: Box::new(v),
                        }
                    } else {
                        SymVal::RefParam {
                            name: self.fresh_name("ref"),
                            target: Box::new(v),
                        }
                    };
                    Ok((ref_val, Flow::Next))
                }
            }
            MirExprKind::ArrayToSlice { place, len, .. } => {
                let (v, flow) = self.read_place(place, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                let (arr, _) = self.extract_container(&v, state);
                Ok((
                    SymVal::Container {
                        arr,
                        len: Term::Const(*len as i128),
                    },
                    Flow::Next,
                ))
            }
            MirExprKind::SubSlice {
                base,
                start,
                end,
                check_id,
                ..
            } => {
                let (bv, f1) = self.verify_expr(base, state)?;
                if f1 != Flow::Next {
                    return Ok((SymVal::Unit, f1));
                }
                let (sv, f2) = self.verify_expr(start, state)?;
                if f2 != Flow::Next {
                    return Ok((SymVal::Unit, f2));
                }
                let (ev, f3) = self.verify_expr(end, state)?;
                if f3 != Flow::Next {
                    return Ok((SymVal::Unit, f3));
                }
                let (arr_t, len_t) = self.extract_container(&bv, state);
                let s_t = sv.as_int();
                let e_t = ev.as_int();
                let goal = Formula::and(vec![
                    Formula::ge(s_t.clone(), Term::Const(0)),
                    Formula::Le(s_t.clone(), e_t.clone()),
                    Formula::Le(e_t.clone(), len_t),
                ]);
                self.prove_obligation(
                    &state.path,
                    &goal,
                    expr.span,
                    "sub-slice bounds '0 <= start <= end <= len' could not be proved",
                )?;
                if self.proved_checks.insert(*check_id) {
                    self.summary.bounds_checks_eliminated += 1;
                }
                let sub_arr = Term::Uninterp("subslice".to_string(), vec![arr_t, s_t.clone()]);
                Ok((
                    SymVal::Container {
                        arr: sub_arr,
                        len: Term::sub(e_t, s_t),
                    },
                    Flow::Next,
                ))
            }
            MirExprKind::Field {
                base, field_idx, ..
            } => {
                let (bv, flow) = self.verify_expr(base, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                let derefed = match bv {
                    SymVal::RefLocal(_) | SymVal::RefSubPlace { .. } | SymVal::RefParam { .. } => {
                        self.deref_sym_val(&bv, state)
                    }
                    other => other,
                };
                match derefed {
                    SymVal::Struct(fields) => Ok((fields[*field_idx].clone(), Flow::Next)),
                    _ => Ok((SymVal::Int(Term::var(self.fresh_name("field"))), Flow::Next)),
                }
            }
            MirExprKind::Index {
                base,
                index,
                check_id,
                ..
            } => {
                let (bv, f1) = self.verify_expr(base, state)?;
                if f1 != Flow::Next {
                    return Ok((SymVal::Unit, f1));
                }
                let (iv, f2) = self.verify_expr(index, state)?;
                if f2 != Flow::Next {
                    return Ok((SymVal::Unit, f2));
                }
                let (arr_t, len_t) = self.extract_container(&bv, state);
                let idx_t = iv.as_int();
                self.prove_bounds(
                    &state.path,
                    &idx_t,
                    &len_t,
                    *check_id,
                    expr.span,
                    "array/slice index out of bounds",
                )?;
                let sel = Term::Select(Box::new(arr_t), Box::new(idx_t));
                Ok((
                    self.term_to_symval(sel, &expr.ty, &mut state.path),
                    Flow::Next,
                ))
            }
            MirExprKind::Len(inner) => {
                let (v, flow) = self.verify_expr(inner, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                let (_, len_t) = self.extract_container(&v, state);
                Ok((SymVal::Int(len_t), Flow::Next))
            }
            MirExprKind::ArrayLit(elems) => {
                let mut arr = Term::var(self.fresh_name("arr_lit"));
                for (i, e) in elems.iter().enumerate() {
                    let (v, flow) = self.verify_expr(e, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                    // Array containers cannot preserve per-element `RefLocal` identity, so
                    // conservatively havoc any mutable-ref targets stored in elements directly
                    // (without dereferencing a direct `&mut T` element into its pointee value).
                    self.havoc_nested_mut_targets_in_arg(e, &v, &e.ty, false, state);
                    arr = Term::Store(
                        Box::new(arr),
                        Box::new(Term::Const(i as i128)),
                        Box::new(v.as_int()),
                    );
                }
                Ok((
                    SymVal::Container {
                        arr,
                        len: Term::Const(elems.len() as i128),
                    },
                    Flow::Next,
                ))
            }
            MirExprKind::ArrayRepeat { elem, count } => {
                let (v, flow) = self.verify_expr(elem, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                self.havoc_nested_mut_targets_in_arg(elem, &v, &elem.ty, false, state);
                let mut arr = Term::var(self.fresh_name("arr_rep"));
                if *count <= 16 {
                    let vt = v.as_int();
                    for i in 0..*count {
                        arr = Term::Store(
                            Box::new(arr),
                            Box::new(Term::Const(i as i128)),
                            Box::new(vt.clone()),
                        );
                    }
                }
                Ok((
                    SymVal::Container {
                        arr,
                        len: Term::Const(*count as i128),
                    },
                    Flow::Next,
                ))
            }
            MirExprKind::StructLit { fields, .. } => {
                let mut vals = Vec::with_capacity(fields.len());
                for f in fields {
                    let (v, flow) = self.verify_expr(f, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                    vals.push(Self::bind_ref_for_aggregate(f, v));
                }
                Ok((SymVal::Struct(vals), Flow::Next))
            }
            MirExprKind::EnumLit {
                enum_id,
                tag,
                payload,
            } => {
                let payload_val = if let Some(p) = payload {
                    let (pv, flow) = self.verify_expr(p, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                    Self::bind_ref_for_aggregate(p, pv)
                } else {
                    SymVal::Unit
                };
                Ok((
                    SymVal::Enum {
                        enum_id: *enum_id,
                        tag: Term::Const(*tag as i128),
                        payload: Box::new(payload_val),
                    },
                    Flow::Next,
                ))
            }
            MirExprKind::Call { callee, args } => {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    let (v, flow) = self.verify_expr(a, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                    arg_vals.push(v);
                }

                let callee_fn = &self.program.functions[*callee];

                // Build callee's pre-call symbolic environment
                let mut callee_pre_state = SymState {
                    locals: HashMap::new(),
                    path: state.path.clone(),
                };
                for (&pid, val) in callee_fn.params.iter().zip(&arg_vals) {
                    // Resolve RefLocal into RefParam carrying current pointee value so callee specs read it cleanly
                    let bound_val = self.resolve_call_arg_val(val, state);
                    callee_pre_state.locals.insert(pid, bound_val);
                }

                // 1. Check recursive termination measure across self- and mutual-SCC call edges
                let my_scc = self.fn_scc[self.func.id];
                let in_same_cycle = *callee == self.func.id
                    || (self.fn_scc[*callee] == my_scc && self.scc_sizes[my_scc] > 1);
                if in_same_cycle && !self.entry_decreases.is_empty() {
                    if callee_fn.decreases.len() != self.entry_decreases.len() {
                        return Err(Diagnostic::new(
                            DiagStage::Verifier,
                            Some(expr.span),
                            format!(
                                "recursive call from '{}' to '{}' has mismatched 'decreases' clause count ({} vs {})",
                                self.func.name,
                                callee_fn.name,
                                self.entry_decreases.len(),
                                callee_fn.decreases.len()
                            ),
                        ));
                    }
                    for (dec, entry_m) in callee_fn
                        .decreases
                        .iter()
                        .zip(&self.entry_decreases.clone())
                    {
                        let rec_m = eval_spec_int_with_fn(
                            self.program,
                            callee_fn,
                            &dec.expr,
                            &callee_pre_state,
                            &callee_pre_state,
                            None,
                        )?;
                        self.prove_obligation(
                            &state.path,
                            &Formula::and(vec![
                                Formula::ge(rec_m.clone(), Term::Const(0)),
                                Formula::lt(rec_m, entry_m.clone()),
                            ]),
                            expr.span,
                            "recursive call decreases measure does not strictly decrease",
                        )?;
                    }
                }

                // 2. Prove all `requires` clauses of callee
                for req in &callee_fn.requires {
                    let req_f = eval_spec_bool_with_fn(
                        self.program,
                        callee_fn,
                        &req.expr,
                        &callee_pre_state,
                        &callee_pre_state,
                        None,
                    )?;
                    self.prove_obligation(
                        &state.path,
                        &req_f,
                        expr.span,
                        &format!(
                            "precondition ('requires') of '{}' not satisfied",
                            callee_fn.name
                        ),
                    )?;
                }

                // 3. Havoc any mutably borrowed arguments and create fresh return value
                let mut callee_post_state = callee_pre_state.clone();
                for ((&pid, arg_expr), arg_val) in callee_fn.params.iter().zip(args).zip(&arg_vals)
                {
                    let pty = &callee_fn.locals[pid].ty;
                    match pty {
                        Ty::Ref {
                            inner,
                            mutable: true,
                        } => {
                            if self.ty_contains_mut_ref(inner) {
                                self.havoc_nested_mut_targets_in_arg(
                                    arg_expr, arg_val, pty, true, state,
                                );
                            }
                            let tag =
                                self.fresh_name(&format!("out_{}", callee_fn.locals[pid].name));
                            let new_target = self.fresh_sym_val(&tag, inner, &mut state.path);
                            self.havoc_mut_ref_arg(arg_expr, arg_val, new_target.clone(), state)?;
                            callee_post_state.locals.insert(
                                pid,
                                SymVal::RefParam {
                                    name: tag,
                                    target: Box::new(new_target),
                                },
                            );
                        }
                        Ty::SliceRef { mutable: true, .. } => {
                            // Mutating slice elements preserves length; also havoc any underlying root container
                            let (_, arg_len) = self.extract_container(arg_val, state);
                            let new_arr = Term::var(self.fresh_name("mut_slice"));
                            let updated = SymVal::Container {
                                arr: new_arr,
                                len: arg_len,
                            };
                            let mut roots = BTreeSet::new();
                            collect_expr_root_local(arg_expr, &mut roots);
                            for root_lid in roots {
                                if let Some(root_val) = state.locals.get(&root_lid).cloned() {
                                    let (_, root_len) = self.extract_container(&root_val, state);
                                    if matches!(
                                        self.func.locals[root_lid].ty,
                                        Ty::Array(..) | Ty::SliceRef { .. }
                                    ) {
                                        let root_updated = if matches!(
                                            arg_expr.kind,
                                            MirExprKind::SubSlice { .. }
                                        ) {
                                            SymVal::Container {
                                                arr: Term::var(self.fresh_name("mut_root_arr")),
                                                len: root_len,
                                            }
                                        } else {
                                            updated.clone()
                                        };
                                        state.locals.insert(root_lid, root_updated);
                                    }
                                }
                            }
                            callee_post_state.locals.insert(pid, updated);
                        }
                        _ => {
                            self.havoc_nested_mut_targets_in_arg(
                                arg_expr, arg_val, pty, true, state,
                            );
                        }
                    }
                }

                let ret_tag =
                    self.fresh_name(&format!("ret_{}", callee_fn.name.replace("::", "_")));
                let ret_val = self.fresh_sym_val(&ret_tag, &callee_fn.ret_ty, &mut state.path);

                // 4. Assume callee's `ensures` clauses as post-call facts
                for ens in &callee_fn.ensures {
                    let ens_f = eval_spec_bool_with_fn(
                        self.program,
                        callee_fn,
                        &ens.expr,
                        &callee_post_state,
                        &callee_pre_state,
                        Some(&ret_val),
                    )?;
                    push_simplified_fact(&mut state.path, ens_f);
                }

                Ok((ret_val, Flow::Next))
            }
            MirExprKind::ExternCall { extern_id, args } => {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    let (v, flow) = self.verify_expr(a, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                    arg_vals.push(v);
                }

                let ext = &self.program.extern_fns[*extern_id];
                if !self.summary.ffi_calls.contains(&ext.name) {
                    self.summary.ffi_calls.push(ext.name.clone());
                }

                let mut ext_pre_state = SymState {
                    locals: HashMap::new(),
                    path: state.path.clone(),
                };
                for (i, val) in arg_vals.iter().enumerate() {
                    ext_pre_state
                        .locals
                        .insert(i, self.resolve_call_arg_val(val, state));
                }

                for req in &ext.requires {
                    let req_f = eval_spec_bool_with_scope(
                        self.program,
                        SpecScope::Extern(ext),
                        &req.expr,
                        &ext_pre_state,
                        &ext_pre_state,
                        None,
                    )?;
                    self.prove_obligation(
                        &state.path,
                        &req_f,
                        expr.span,
                        &format!(
                            "precondition ('requires') of extern fn '{}' not satisfied",
                            ext.name
                        ),
                    )?;
                }

                let mut ext_post_state = ext_pre_state.clone();
                for ((i, (_, pty)), (arg_expr, arg_val)) in ext
                    .params
                    .iter()
                    .enumerate()
                    .zip(args.iter().zip(&arg_vals))
                {
                    if let Ty::Ref {
                        inner,
                        mutable: true,
                    } = pty
                    {
                        if self.ty_contains_mut_ref(inner) {
                            self.havoc_nested_mut_targets_in_arg(
                                arg_expr, arg_val, pty, true, state,
                            );
                        }
                        let tag = self.fresh_name(&format!("ext_out_{i}"));
                        let new_target = self.fresh_sym_val(&tag, inner, &mut state.path);
                        self.havoc_mut_ref_arg(arg_expr, arg_val, new_target.clone(), state)?;
                        ext_post_state.locals.insert(
                            i,
                            SymVal::RefParam {
                                name: tag,
                                target: Box::new(new_target),
                            },
                        );
                    } else {
                        self.havoc_nested_mut_targets_in_arg(arg_expr, arg_val, pty, true, state);
                    }
                }

                let ret_tag = self.fresh_name(&format!("ext_ret_{}", ext.name.replace("::", "_")));
                let ret_val = self.fresh_sym_val(&ret_tag, &ext.ret_ty, &mut state.path);

                for ens in &ext.ensures {
                    let ens_f = eval_spec_bool_with_scope(
                        self.program,
                        SpecScope::Extern(ext),
                        &ens.expr,
                        &ext_post_state,
                        &ext_pre_state,
                        Some(&ret_val),
                    )?;
                    if !ext.name.starts_with("std::") {
                        let entry = format!("extern fn {} ensures: {ens_f}", ext.name);
                        if !self.summary.trusted_assumptions.contains(&entry) {
                            self.summary.trusted_assumptions.push(entry);
                        }
                    }
                    push_simplified_fact(&mut state.path, ens_f);
                }

                Ok((ret_val, Flow::Next))
            }
            MirExprKind::HeapAlloc { count, .. } => {
                let (_, flow) = self.verify_expr(count, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                Ok((
                    SymVal::HeapPtr(Term::var(self.fresh_name("heap_alloc"))),
                    Flow::Next,
                ))
            }
            MirExprKind::HeapRealloc { ptr, new_count, .. } => {
                let (_, f1) = self.verify_expr(ptr, state)?;
                if f1 != Flow::Next {
                    return Ok((SymVal::Unit, f1));
                }
                let (_, f2) = self.verify_expr(new_count, state)?;
                if f2 != Flow::Next {
                    return Ok((SymVal::Unit, f2));
                }
                Ok((
                    SymVal::HeapPtr(Term::var(self.fresh_name("heap_realloc"))),
                    Flow::Next,
                ))
            }
            MirExprKind::HeapFree { ptr } => {
                let (_, flow) = self.verify_expr(ptr, state)?;
                Ok((SymVal::Unit, flow))
            }
            MirExprKind::HeapRead {
                ptr,
                index,
                elem_ty,
            } => {
                let (_, f1) = self.verify_expr(ptr, state)?;
                if f1 != Flow::Next {
                    return Ok((SymVal::Unit, f1));
                }
                let (_, f2) = self.verify_expr(index, state)?;
                if f2 != Flow::Next {
                    return Ok((SymVal::Unit, f2));
                }
                let tag = self.fresh_name("heap_read");
                let val = self.fresh_sym_val(&tag, elem_ty, &mut state.path);
                Ok((val, Flow::Next))
            }
            MirExprKind::HeapWrite {
                ptr, index, value, ..
            } => {
                let (_, f1) = self.verify_expr(ptr, state)?;
                if f1 != Flow::Next {
                    return Ok((SymVal::Unit, f1));
                }
                let (_, f2) = self.verify_expr(index, state)?;
                if f2 != Flow::Next {
                    return Ok((SymVal::Unit, f2));
                }
                let (_, f3) = self.verify_expr(value, state)?;
                Ok((SymVal::Unit, f3))
            }
            MirExprKind::HeapNull { .. } => Ok((SymVal::HeapPtr(Term::Const(0)), Flow::Next)),
            MirExprKind::HeapIsNull { ptr } => {
                let (pv, flow) = self.verify_expr(ptr, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                Ok((
                    SymVal::Bool(Formula::Eq(pv.as_int(), Term::Const(0))),
                    Flow::Next,
                ))
            }
            MirExprKind::StrPtr(inner) => {
                let (_, flow) = self.verify_expr(inner, state)?;
                if flow != Flow::Next {
                    return Ok((SymVal::Unit, flow));
                }
                Ok((
                    SymVal::HeapPtr(Term::var(self.fresh_name("str_ptr"))),
                    Flow::Next,
                ))
            }
            MirExprKind::StrFromRaw { ptr, len } => {
                let (_, f1) = self.verify_expr(ptr, state)?;
                if f1 != Flow::Next {
                    return Ok((SymVal::Unit, f1));
                }
                let (lv, f2) = self.verify_expr(len, state)?;
                if f2 != Flow::Next {
                    return Ok((SymVal::Unit, f2));
                }
                Ok((
                    SymVal::Container {
                        arr: Term::var(self.fresh_name("raw_str")),
                        len: lv.as_int(),
                    },
                    Flow::Next,
                ))
            }
            MirExprKind::BuiltinCall { args, .. } => {
                for a in args {
                    let (_, flow) = self.verify_expr(a, state)?;
                    if flow != Flow::Next {
                        return Ok((SymVal::Unit, flow));
                    }
                }
                Ok((SymVal::Unit, Flow::Next))
            }
            MirExprKind::If {
                cond,
                then_block,
                else_expr,
            } => {
                let (cv, cflow) = self.verify_expr(cond, state)?;
                if cflow != Flow::Next {
                    return Ok((SymVal::Unit, cflow));
                }
                let cf = cv.as_bool();

                let base_path_len = state.path.len();

                let mut then_state = state.clone();
                then_state.path.push(cf.clone());
                let then_reachable = !is_contradictory(&then_state.path);
                let (then_val, then_flow) = if then_reachable {
                    self.verify_block(then_block, &mut then_state)?
                } else {
                    (Some(SymVal::Unit), Flow::Return)
                };

                let mut else_state = state.clone();
                else_state.path.push(Formula::not(cf.clone()));
                let else_reachable = !is_contradictory(&else_state.path);
                let (else_val, else_flow) = if else_reachable {
                    if let Some(eb) = else_expr {
                        let (v, f) = self.verify_expr(eb, &mut else_state)?;
                        (Some(v), f)
                    } else {
                        (Some(SymVal::Unit), Flow::Next)
                    }
                } else {
                    (Some(SymVal::Unit), Flow::Return)
                };

                match (then_flow, else_flow) {
                    (Flow::Next, Flow::Next) => {
                        // Guard any new facts learned inside each branch by the branch condition
                        if then_state.path.len() > base_path_len + 1 {
                            let new_then =
                                Formula::and(then_state.path[base_path_len + 1..].to_vec());
                            state.path.push(Formula::implies(cf.clone(), new_then));
                        }
                        if else_state.path.len() > base_path_len + 1 {
                            let new_else =
                                Formula::and(else_state.path[base_path_len + 1..].to_vec());
                            state
                                .path
                                .push(Formula::implies(Formula::not(cf.clone()), new_else));
                        }

                        // Merge both reachable states via ITE
                        let all_keys: BTreeSet<LocalId> = then_state
                            .locals
                            .keys()
                            .chain(else_state.locals.keys())
                            .copied()
                            .collect();
                        for lid in all_keys {
                            if let (Some(tv), Some(ev)) =
                                (then_state.locals.get(&lid), else_state.locals.get(&lid))
                            {
                                let merged = merge_sym_val(&cf, tv, ev).unwrap_or_else(|| {
                                    let tag = self.fresh_name(&format!(
                                        "merge_{}",
                                        self.func.locals[lid].name
                                    ));
                                    let ty = self.func.locals[lid].ty.clone();
                                    self.fresh_sym_val(&tag, &ty, &mut state.path)
                                });
                                state.locals.insert(lid, merged);
                            }
                        }
                        let merged_res = match (then_val, else_val) {
                            (Some(tv), Some(ev)) => {
                                merge_sym_val(&cf, &tv, &ev).unwrap_or_else(|| {
                                    let tag = self.fresh_name("if_merge");
                                    self.fresh_sym_val(&tag, &expr.ty, &mut state.path)
                                })
                            }
                            _ => SymVal::Unit,
                        };
                        Ok((merged_res, Flow::Next))
                    }
                    (_, Flow::Next) => {
                        *state = else_state;
                        Ok((else_val.unwrap_or(SymVal::Unit), Flow::Next))
                    }
                    (Flow::Next, _) => {
                        *state = then_state;
                        Ok((then_val.unwrap_or(SymVal::Unit), Flow::Next))
                    }
                    (tf, ef) => {
                        let combined = if tf == ef { tf } else { Flow::Return };
                        Ok((SymVal::Unit, combined))
                    }
                }
            }
            MirExprKind::Match { scrutinee, arms } => {
                let (scrut_val, sflow) = self.verify_expr(scrutinee, state)?;
                if sflow != Flow::Next {
                    return Ok((SymVal::Unit, sflow));
                }

                let mut prior_negations: Vec<Formula> = Vec::new();
                let mut live_arms: Vec<(Formula, SymVal, SymState, usize)> = Vec::new();
                let mut exit_flows: Vec<Flow> = Vec::new();

                for arm in arms {
                    let pat_cond = pattern_match_formula(&arm.pattern, &scrut_val);
                    let mut cond_parts = prior_negations.clone();
                    if pat_cond != Formula::True {
                        cond_parts.push(pat_cond.clone());
                    }
                    let arm_cond = Formula::and(cond_parts);
                    prior_negations.push(Formula::not(pat_cond));

                    let mut arm_state = state.clone();
                    arm_state.path.push(arm_cond.clone());
                    if is_contradictory(&arm_state.path) {
                        continue;
                    }
                    let arm_path_start = arm_state.path.len();

                    if let MirPattern::Variant {
                        binding: Some(lid), ..
                    } = arm.pattern
                    {
                        let decl = self.func.locals[lid].clone();
                        let bound_val = match &scrut_val {
                            SymVal::Enum { payload, .. } => self.coerce_enum_payload(
                                payload,
                                &decl.ty,
                                &decl.name,
                                &mut arm_state.path,
                            ),
                            _ => {
                                let fresh = self.fresh_name(&decl.name);
                                self.fresh_sym_val(&fresh, &decl.ty, &mut arm_state.path)
                            }
                        };
                        self.inject_type_invariants(&bound_val, &decl.ty, &mut arm_state.path);
                        arm_state.locals.insert(lid, bound_val);
                    }

                    let (arm_val, arm_flow) = self.verify_expr(&arm.body, &mut arm_state)?;
                    if arm_flow == Flow::Next {
                        live_arms.push((arm_cond, arm_val, arm_state, arm_path_start));
                    } else {
                        exit_flows.push(arm_flow);
                    }
                }

                if live_arms.is_empty() {
                    let flow = if let Some(&first) = exit_flows.first()
                        && exit_flows.iter().all(|&f| f == first)
                    {
                        first
                    } else {
                        Flow::Return
                    };
                    return Ok((SymVal::Unit, flow));
                }

                if live_arms.len() == 1 {
                    let (_, val, arm_state, _) = live_arms.into_iter().next().unwrap();
                    *state = arm_state;
                    return Ok((val, Flow::Next));
                }

                if live_arms.len() < arms.len() {
                    let live_cond =
                        Formula::or(live_arms.iter().map(|(c, _, _, _)| c.clone()).collect());
                    if live_cond != Formula::True {
                        state.path.push(live_cond);
                    }
                }

                for (arm_cond, _, arm_state, path_start) in &live_arms {
                    if arm_state.path.len() > *path_start {
                        let learned = Formula::and(arm_state.path[*path_start..].to_vec());
                        if learned != Formula::True {
                            state.path.push(Formula::implies(arm_cond.clone(), learned));
                        }
                    }
                }

                let common_keys: Vec<LocalId> = state
                    .locals
                    .keys()
                    .copied()
                    .filter(|lid| {
                        live_arms
                            .iter()
                            .all(|(_, _, st, _)| st.locals.contains_key(lid))
                    })
                    .collect();
                for lid in common_keys {
                    let mut merged = Some(live_arms.last().unwrap().2.locals[&lid].clone());
                    for (arm_cond, _, arm_state, _) in live_arms[..live_arms.len() - 1].iter().rev()
                    {
                        merged = merged
                            .and_then(|acc| merge_sym_val(arm_cond, &arm_state.locals[&lid], &acc));
                    }
                    let final_val = merged.unwrap_or_else(|| {
                        let tag = self.fresh_name(&format!("merge_{}", self.func.locals[lid].name));
                        let ty = self.func.locals[lid].ty.clone();
                        self.fresh_sym_val(&tag, &ty, &mut state.path)
                    });
                    state.locals.insert(lid, final_val);
                }

                let mut merged_val = Some(live_arms.last().unwrap().1.clone());
                for (arm_cond, arm_val, _, _) in live_arms[..live_arms.len() - 1].iter().rev() {
                    merged_val = merged_val.and_then(|acc| merge_sym_val(arm_cond, arm_val, &acc));
                }
                let final_res = merged_val.unwrap_or_else(|| {
                    let tag = self.fresh_name("match_merge");
                    self.fresh_sym_val(&tag, &expr.ty, &mut state.path)
                });
                Ok((final_res, Flow::Next))
            }
            MirExprKind::Block(b) => {
                let (v, flow) = self.verify_block(b, state)?;
                Ok((v.unwrap_or(SymVal::Unit), flow))
            }
            MirExprKind::ResultVal | MirExprKind::Old(_) | MirExprKind::Forall { .. } => {
                unreachable!("contract-only node in executable expr")
            }
        }
    }

    fn combine_binary(&mut self, op: BinOp, lv: SymVal, rv: SymVal) -> SymVal {
        if matches!((&lv, &rv), (SymVal::Float(_), _) | (_, SymVal::Float(_))) {
            if let Some(folded) = eval_f64_binary(op, &lv, &rv) {
                return folded;
            }
            return match op {
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    f64_cmp_symbolic(op, &lv, &rv)
                }
                _ => SymVal::Float(self.fresh_name("fop")),
            };
        }
        match op {
            BinOp::Add => SymVal::Int(Term::add(lv.as_int(), rv.as_int())),
            BinOp::Sub => SymVal::Int(Term::sub(lv.as_int(), rv.as_int())),
            BinOp::Mul => SymVal::Int(Term::mul(lv.as_int(), rv.as_int())),
            BinOp::Div => SymVal::Int(Term::div(lv.as_int(), rv.as_int())),
            BinOp::Rem => SymVal::Int(Term::rem(lv.as_int(), rv.as_int())),
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => SymVal::Int(
                Term::Uninterp(op.as_str().to_string(), vec![lv.as_int(), rv.as_int()]),
            ),
            BinOp::Eq => match (&lv, &rv) {
                (SymVal::Bool(a), SymVal::Bool(b)) => SymVal::Bool(Formula::or(vec![
                    Formula::and(vec![a.clone(), b.clone()]),
                    Formula::and(vec![Formula::not(a.clone()), Formula::not(b.clone())]),
                ])),
                _ => SymVal::Bool(Formula::Eq(lv.as_int(), rv.as_int())),
            },
            BinOp::Ne => match (&lv, &rv) {
                (SymVal::Bool(a), SymVal::Bool(b)) => SymVal::Bool(Formula::or(vec![
                    Formula::and(vec![a.clone(), Formula::not(b.clone())]),
                    Formula::and(vec![Formula::not(a.clone()), b.clone()]),
                ])),
                _ => SymVal::Bool(Formula::Ne(lv.as_int(), rv.as_int())),
            },
            BinOp::Lt => SymVal::Bool(Formula::lt(lv.as_int(), rv.as_int())),
            BinOp::Le => SymVal::Bool(Formula::Le(lv.as_int(), rv.as_int())),
            BinOp::Gt => SymVal::Bool(Formula::gt(lv.as_int(), rv.as_int())),
            BinOp::Ge => SymVal::Bool(Formula::ge(lv.as_int(), rv.as_int())),
            BinOp::And => SymVal::Bool(Formula::and(vec![lv.as_bool(), rv.as_bool()])),
            BinOp::Or => SymVal::Bool(Formula::or(vec![lv.as_bool(), rv.as_bool()])),
            BinOp::Implies => SymVal::Bool(Formula::implies(lv.as_bool(), rv.as_bool())),
        }
    }

    fn eval_spec_bool(
        &self,
        expr: &MirExpr,
        state: &SymState,
        ret_val: Option<&SymVal>,
    ) -> Result<Formula, Diagnostic> {
        eval_spec_bool_with_fn(
            self.program,
            self.func,
            expr,
            state,
            &self.entry_state,
            ret_val,
        )
    }

    fn eval_spec_int(
        &self,
        expr: &MirExpr,
        state: &SymState,
        ret_val: Option<&SymVal>,
    ) -> Result<Term, Diagnostic> {
        eval_spec_int_with_fn(
            self.program,
            self.func,
            expr,
            state,
            &self.entry_state,
            ret_val,
        )
    }
}

#[derive(Clone, Copy)]
enum SpecScope<'a> {
    Fn(&'a MirFn),
    Extern(&'a MirExternFn),
}

impl<'a> SpecScope<'a> {
    fn local_name(self, lid: LocalId) -> &'a str {
        match self {
            SpecScope::Fn(f) => &f.locals[lid].name,
            SpecScope::Extern(e) => &e.params[lid].0,
        }
    }
}

fn eval_spec_bool_with_fn(
    program: &MirProgram,
    func: &MirFn,
    expr: &MirExpr,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
) -> Result<Formula, Diagnostic> {
    eval_spec_bool_with_scope(
        program,
        SpecScope::Fn(func),
        expr,
        state,
        entry_state,
        ret_val,
    )
}

fn eval_spec_bool_with_scope(
    program: &MirProgram,
    scope: SpecScope<'_>,
    expr: &MirExpr,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
) -> Result<Formula, Diagnostic> {
    let val = eval_spec_val(program, scope, expr, state, entry_state, ret_val)?;
    Ok(val.as_bool())
}

fn eval_spec_int_with_fn(
    program: &MirProgram,
    func: &MirFn,
    expr: &MirExpr,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
) -> Result<Term, Diagnostic> {
    let val = eval_spec_val(
        program,
        SpecScope::Fn(func),
        expr,
        state,
        entry_state,
        ret_val,
    )?;
    Ok(val.as_int())
}

fn eval_spec_val(
    program: &MirProgram,
    scope: SpecScope<'_>,
    expr: &MirExpr,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
) -> Result<SymVal, Diagnostic> {
    eval_spec_val_inner(program, scope, expr, state, entry_state, ret_val, 0)
}

const MAX_SPEC_CALL_DEPTH: usize = 8;

fn is_pure_spec_expr(expr: &MirExpr) -> bool {
    match &expr.kind {
        MirExprKind::IntLit(_)
        | MirExprKind::UsizeLit(_)
        | MirExprKind::FloatLit(_)
        | MirExprKind::BoolLit(_)
        | MirExprKind::Unit
        | MirExprKind::HeapNull { .. }
        | MirExprKind::Local(_) => true,
        MirExprKind::HeapIsNull { ptr }
        | MirExprKind::Deref(ptr)
        | MirExprKind::Field { base: ptr, .. }
        | MirExprKind::Len(ptr) => is_pure_spec_expr(ptr),
        MirExprKind::Index { base, index, .. } => {
            is_pure_spec_expr(base) && is_pure_spec_expr(index)
        }
        MirExprKind::AddrOf { place, .. } => is_pure_spec_place(place),
        MirExprKind::Unary { op, expr: inner } => {
            matches!(op, MirUnaryOp::Not) && is_pure_spec_expr(inner)
        }
        MirExprKind::Binary { op, lhs, rhs, .. } => {
            matches!(
                op,
                BinOp::Eq
                    | BinOp::Ne
                    | BinOp::Lt
                    | BinOp::Le
                    | BinOp::Gt
                    | BinOp::Ge
                    | BinOp::And
                    | BinOp::Or
                    | BinOp::Implies
            ) && is_pure_spec_expr(lhs)
                && is_pure_spec_expr(rhs)
        }
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            is_pure_spec_expr(cond)
                && then_block.stmts.is_empty()
                && then_block
                    .tail
                    .as_ref()
                    .is_none_or(|t| is_pure_spec_expr(t))
                && else_expr.as_ref().is_none_or(|e| is_pure_spec_expr(e))
        }
        MirExprKind::EnumLit { payload, .. } => {
            payload.as_ref().is_none_or(|p| is_pure_spec_expr(p))
        }
        MirExprKind::Match { scrutinee, arms } => {
            is_pure_spec_expr(scrutinee) && arms.iter().all(|a| is_pure_spec_expr(&a.body))
        }
        MirExprKind::Block(b) => {
            b.stmts.is_empty() && b.tail.as_ref().is_none_or(|t| is_pure_spec_expr(t))
        }
        MirExprKind::Call { args, .. } => args.iter().all(is_pure_spec_expr),
        MirExprKind::Forall {
            start, end, body, ..
        } => is_pure_spec_expr(start) && is_pure_spec_expr(end) && is_pure_spec_expr(body),
        _ => false,
    }
}

fn is_pure_spec_place(place: &MirPlace) -> bool {
    match &place.kind {
        MirPlaceKind::Local(_) => true,
        MirPlaceKind::Deref(e) => is_pure_spec_expr(e),
        MirPlaceKind::Field { base, .. } => is_pure_spec_place(base),
        MirPlaceKind::Index { base, index, .. } => {
            is_pure_spec_place(base) && is_pure_spec_expr(index)
        }
    }
}

fn eval_spec_place(
    program: &MirProgram,
    scope: SpecScope<'_>,
    place: &MirPlace,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
    depth: usize,
) -> Result<SymVal, Diagnostic> {
    match &place.kind {
        MirPlaceKind::Local(lid) => Ok(state
            .locals
            .get(lid)
            .cloned()
            .unwrap_or_else(|| SymVal::Int(Term::var(scope.local_name(*lid))))),
        MirPlaceKind::Deref(inner) => {
            let v = eval_spec_val_inner(program, scope, inner, state, entry_state, ret_val, depth)?;
            resolve_spec_ref(v, state, place.span)
        }
        MirPlaceKind::Field {
            base, field_idx, ..
        } => {
            let bv = eval_spec_place(program, scope, base, state, entry_state, ret_val, depth)?;
            let resolved = resolve_spec_ref(bv, state, place.span)?;
            match resolved {
                SymVal::Struct(fields) => Ok(fields[*field_idx].clone()),
                _ => Err(Diagnostic::new(
                    DiagStage::Verifier,
                    Some(place.span),
                    "unsupported field access on symbolic value inside specification/contract",
                )),
            }
        }
        MirPlaceKind::Index { base, index, .. } => {
            let bv = eval_spec_place(program, scope, base, state, entry_state, ret_val, depth)?;
            let iv =
                eval_spec_val_inner(program, scope, index, state, entry_state, ret_val, depth)?;
            let arr = extract_container_arr(&bv, state, place.span)?;
            let sel = Term::Select(Box::new(arr), Box::new(iv.as_int()));
            Ok(match place.ty {
                Ty::Bool => SymVal::Bool(Formula::Ne(sel, Term::Const(0))),
                Ty::F64 => SymVal::Float(sel.to_string()),
                Ty::HeapPtr(_) => SymVal::HeapPtr(sel),
                _ => SymVal::Int(sel),
            })
        }
    }
}

fn resolve_spec_ref(v: SymVal, state: &SymState, span: Span) -> Result<SymVal, Diagnostic> {
    match v {
        SymVal::RefLocal(lid) => state.locals.get(&lid).cloned().ok_or_else(|| {
            Diagnostic::new(
                DiagStage::Verifier,
                Some(span),
                "unresolved local reference inside specification/contract",
            )
        }),
        SymVal::RefSubPlace { target, .. } | SymVal::RefParam { target, .. } => Ok(*target),
        other => Ok(other),
    }
}

fn eval_spec_val_inner(
    program: &MirProgram,
    scope: SpecScope<'_>,
    expr: &MirExpr,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
    depth: usize,
) -> Result<SymVal, Diagnostic> {
    match &expr.kind {
        MirExprKind::IntLit(v) => Ok(SymVal::Int(Term::Const(*v as i128))),
        MirExprKind::UsizeLit(v) => Ok(SymVal::Int(Term::Const(*v as i128))),
        MirExprKind::FloatLit(v) => Ok(SymVal::Float(format_concrete_f64(*v))),
        MirExprKind::BoolLit(b) => Ok(SymVal::Bool(if *b {
            Formula::True
        } else {
            Formula::False
        })),
        MirExprKind::Unit => Ok(SymVal::Unit),
        MirExprKind::HeapNull { .. } => Ok(SymVal::HeapPtr(Term::Const(0))),
        MirExprKind::HeapIsNull { ptr } => {
            let pv = eval_spec_val_inner(program, scope, ptr, state, entry_state, ret_val, depth)?;
            Ok(SymVal::Bool(Formula::Eq(pv.as_int(), Term::Const(0))))
        }
        MirExprKind::ResultVal => Ok(ret_val
            .cloned()
            .unwrap_or_else(|| SymVal::Int(Term::var("result")))),
        MirExprKind::Old(inner) => eval_spec_val_inner(
            program,
            scope,
            inner,
            entry_state,
            entry_state,
            ret_val,
            depth,
        ),
        MirExprKind::Local(lid) => Ok(state
            .locals
            .get(lid)
            .cloned()
            .unwrap_or_else(|| SymVal::Int(Term::var(scope.local_name(*lid))))),
        MirExprKind::Cast {
            expr: inner,
            from,
            to,
        } => {
            let v = eval_spec_val_inner(program, scope, inner, state, entry_state, ret_val, depth)?;
            if *to == Ty::F64 {
                return Ok(SymVal::Float(format!("cast_f64_{}", v.as_int())));
            }
            if *from == Ty::F64 {
                let t = Term::Uninterp("cast_from_f64".to_string(), vec![v.as_int()]);
                return Ok(if *to == Ty::Bool {
                    SymVal::Bool(Formula::Ne(t, Term::Const(0)))
                } else {
                    SymVal::Int(t)
                });
            }
            if *to == Ty::Bool {
                return Ok(SymVal::Bool(v.as_bool()));
            }
            if from == to {
                return Ok(v);
            }
            if matches!(to, Ty::HeapPtr(_)) {
                return Ok(SymVal::HeapPtr(v.as_int()));
            }
            if let SymVal::Int(Term::Const(c)) = v {
                return Ok(SymVal::Int(Term::Const(wrap_int_const(c, to))));
            }
            if cast_always_preserves_value(from, to) {
                return Ok(v);
            }
            let t = v.as_int();
            if let Some((lo, hi)) = int_width_bounds(to) {
                let in_range = Formula::and(vec![
                    Formula::ge(t.clone(), Term::Const(lo)),
                    Formula::Le(t.clone(), Term::Const(hi)),
                ]);
                if matches!(prove(&state.path, &in_range), ProofResult::Proved) {
                    return Ok(SymVal::Int(t));
                }
            }
            Ok(SymVal::Int(Term::Uninterp(
                format!("cast_{}", int_ty_tag(to)),
                vec![t],
            )))
        }
        MirExprKind::Unary { op, expr: inner } => {
            let v = eval_spec_val_inner(program, scope, inner, state, entry_state, ret_val, depth)?;
            Ok(match op {
                MirUnaryOp::Neg => {
                    if let SymVal::Float(ref s) = v {
                        if let Some(f) = parse_concrete_f64(s) {
                            SymVal::Float(format_concrete_f64(-f))
                        } else {
                            SymVal::Float(format!("fneg_{s}"))
                        }
                    } else {
                        SymVal::Int(Term::neg(v.as_int()))
                    }
                }
                MirUnaryOp::Not => SymVal::Bool(Formula::not(v.as_bool())),
            })
        }
        MirExprKind::Binary { op, lhs, rhs, .. } => {
            let lv = eval_spec_val_inner(program, scope, lhs, state, entry_state, ret_val, depth)?;
            let rv = eval_spec_val_inner(program, scope, rhs, state, entry_state, ret_val, depth)?;
            if matches!((&lv, &rv), (SymVal::Float(_), _) | (_, SymVal::Float(_))) {
                if let Some(folded) = eval_f64_binary(*op, &lv, &rv) {
                    return Ok(folded);
                }
                return Ok(match op {
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        f64_cmp_symbolic(*op, &lv, &rv)
                    }
                    _ => SymVal::Float(format!(
                        "fop_{}_{}_{}",
                        op.as_str(),
                        lv.as_int(),
                        rv.as_int()
                    )),
                });
            }
            Ok(match op {
                BinOp::Add => SymVal::Int(Term::add(lv.as_int(), rv.as_int())),
                BinOp::Sub => SymVal::Int(Term::sub(lv.as_int(), rv.as_int())),
                BinOp::Mul => SymVal::Int(Term::mul(lv.as_int(), rv.as_int())),
                BinOp::Div => SymVal::Int(Term::div(lv.as_int(), rv.as_int())),
                BinOp::Rem => SymVal::Int(Term::rem(lv.as_int(), rv.as_int())),
                BinOp::Eq => match (&lv, &rv) {
                    (SymVal::Bool(a), SymVal::Bool(b)) => SymVal::Bool(Formula::or(vec![
                        Formula::and(vec![a.clone(), b.clone()]),
                        Formula::and(vec![Formula::not(a.clone()), Formula::not(b.clone())]),
                    ])),
                    _ => SymVal::Bool(Formula::Eq(lv.as_int(), rv.as_int())),
                },
                BinOp::Ne => match (&lv, &rv) {
                    (SymVal::Bool(a), SymVal::Bool(b)) => SymVal::Bool(Formula::or(vec![
                        Formula::and(vec![a.clone(), Formula::not(b.clone())]),
                        Formula::and(vec![Formula::not(a.clone()), b.clone()]),
                    ])),
                    _ => SymVal::Bool(Formula::Ne(lv.as_int(), rv.as_int())),
                },
                BinOp::Lt => SymVal::Bool(Formula::lt(lv.as_int(), rv.as_int())),
                BinOp::Le => SymVal::Bool(Formula::Le(lv.as_int(), rv.as_int())),
                BinOp::Gt => SymVal::Bool(Formula::gt(lv.as_int(), rv.as_int())),
                BinOp::Ge => SymVal::Bool(Formula::ge(lv.as_int(), rv.as_int())),
                BinOp::And => SymVal::Bool(Formula::and(vec![lv.as_bool(), rv.as_bool()])),
                BinOp::Or => SymVal::Bool(Formula::or(vec![lv.as_bool(), rv.as_bool()])),
                BinOp::Implies => SymVal::Bool(Formula::implies(lv.as_bool(), rv.as_bool())),
                _ => SymVal::Int(Term::Uninterp(
                    op.as_str().to_string(),
                    vec![lv.as_int(), rv.as_int()],
                )),
            })
        }
        MirExprKind::Deref(inner) => {
            let v = eval_spec_val_inner(program, scope, inner, state, entry_state, ret_val, depth)?;
            resolve_spec_ref(v, state, expr.span)
        }
        MirExprKind::AddrOf { place, .. } => {
            eval_spec_place(program, scope, place, state, entry_state, ret_val, depth)
        }
        MirExprKind::Field {
            base, field_idx, ..
        } => {
            let bv = eval_spec_val_inner(program, scope, base, state, entry_state, ret_val, depth)?;
            let resolved = resolve_spec_ref(bv, state, expr.span)?;
            match resolved {
                SymVal::Struct(fields) => Ok(fields[*field_idx].clone()),
                _ => Err(Diagnostic::new(
                    DiagStage::Verifier,
                    Some(expr.span),
                    "unsupported field access on symbolic value inside specification/contract",
                )),
            }
        }
        MirExprKind::Len(inner) => {
            let v = eval_spec_val_inner(program, scope, inner, state, entry_state, ret_val, depth)?;
            let len = extract_container_len(&v, state, expr.span)?;
            Ok(SymVal::Int(len))
        }
        MirExprKind::Index { base, index, .. } => {
            let bv = eval_spec_val_inner(program, scope, base, state, entry_state, ret_val, depth)?;
            let iv =
                eval_spec_val_inner(program, scope, index, state, entry_state, ret_val, depth)?;
            let arr = extract_container_arr(&bv, state, expr.span)?;
            let sel = Term::Select(Box::new(arr), Box::new(iv.as_int()));
            if expr.ty == Ty::Bool {
                Ok(SymVal::Bool(Formula::Ne(sel, Term::Const(0))))
            } else if expr.ty == Ty::F64 {
                Ok(SymVal::Float(sel.to_string()))
            } else if matches!(expr.ty, Ty::HeapPtr(_)) {
                Ok(SymVal::HeapPtr(sel))
            } else {
                Ok(SymVal::Int(sel))
            }
        }
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            let c = eval_spec_val_inner(program, scope, cond, state, entry_state, ret_val, depth)?
                .as_bool();
            let tv = if let Some(t) = &then_block.tail {
                eval_spec_val_inner(program, scope, t, state, entry_state, ret_val, depth)?
            } else {
                SymVal::Unit
            };
            let ev = if let Some(e) = else_expr {
                eval_spec_val_inner(program, scope, e, state, entry_state, ret_val, depth)?
            } else {
                SymVal::Unit
            };
            merge_sym_val(&c, &tv, &ev).ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::Verifier,
                    Some(expr.span),
                    "mismatched symbolic values across 'if' branches inside specification",
                )
            })
        }
        MirExprKind::EnumLit {
            enum_id,
            tag,
            payload,
        } => {
            let pv = if let Some(p) = payload {
                eval_spec_val_inner(program, scope, p, state, entry_state, ret_val, depth)?
            } else {
                SymVal::Unit
            };
            Ok(SymVal::Enum {
                enum_id: *enum_id,
                tag: Term::Const(*tag as i128),
                payload: Box::new(pv),
            })
        }
        MirExprKind::Match { scrutinee, arms } => {
            let sv = eval_spec_val_inner(
                program,
                scope,
                scrutinee,
                state,
                entry_state,
                ret_val,
                depth,
            )?;
            let mut prior_neg = Vec::new();
            let mut arm_vals = Vec::with_capacity(arms.len());
            for arm in arms {
                let pat_cond = pattern_match_formula(&arm.pattern, &sv);
                let mut parts = prior_neg.clone();
                if pat_cond != Formula::True {
                    parts.push(pat_cond.clone());
                }
                let arm_cond = Formula::and(parts);
                prior_neg.push(Formula::not(pat_cond));

                let mut arm_state = state.clone();
                if let MirPattern::Variant {
                    binding: Some(lid), ..
                } = arm.pattern
                {
                    let bound = match &sv {
                        SymVal::Enum { payload, .. }
                            if !matches!(payload.as_ref(), SymVal::Unit) =>
                        {
                            (**payload).clone()
                        }
                        _ => SymVal::Int(Term::var(scope.local_name(lid))),
                    };
                    arm_state.locals.insert(lid, bound);
                }
                let av = eval_spec_val_inner(
                    program,
                    scope,
                    &arm.body,
                    &arm_state,
                    entry_state,
                    ret_val,
                    depth,
                )?;
                arm_vals.push((arm_cond, av));
            }
            if arm_vals.is_empty() {
                return Ok(SymVal::Unit);
            }
            let mut merged = arm_vals.last().unwrap().1.clone();
            for (cond_i, val_i) in arm_vals[..arm_vals.len() - 1].iter().rev() {
                merged = merge_sym_val(cond_i, val_i, &merged).ok_or_else(|| {
                    Diagnostic::new(
                        DiagStage::Verifier,
                        Some(expr.span),
                        "mismatched symbolic values across 'match' arms inside specification",
                    )
                })?;
            }
            Ok(merged)
        }
        MirExprKind::Forall {
            var,
            start,
            end,
            body,
        } => {
            let lo =
                eval_spec_val_inner(program, scope, start, state, entry_state, ret_val, depth)?
                    .as_int();
            let hi = eval_spec_val_inner(program, scope, end, state, entry_state, ret_val, depth)?
                .as_int();
            let qname = format!("{}_q{}", scope.local_name(*var), var);
            let qvar = SymVal::Int(Term::var(qname.clone()));
            let mut inner_state = state.clone();
            inner_state.locals.insert(*var, qvar.clone());
            let mut inner_entry = entry_state.clone();
            inner_entry.locals.insert(*var, qvar);
            let body_f = eval_spec_val_inner(
                program,
                scope,
                body,
                &inner_state,
                &inner_entry,
                ret_val,
                depth,
            )?
            .as_bool();
            Ok(SymVal::Bool(Formula::Forall {
                var: qname,
                lo,
                hi,
                body: Box::new(body_f),
            }))
        }
        MirExprKind::Block(b) => {
            if let Some(t) = &b.tail {
                eval_spec_val_inner(program, scope, t, state, entry_state, ret_val, depth)
            } else {
                Ok(SymVal::Unit)
            }
        }
        MirExprKind::Call { callee, args } => {
            let callee_fn = &program.functions[*callee];
            if depth >= MAX_SPEC_CALL_DEPTH {
                return Err(Diagnostic::new(
                    DiagStage::Verifier,
                    Some(expr.span),
                    format!(
                        "specification call '{}' exceeded maximum nesting depth ({MAX_SPEC_CALL_DEPTH})",
                        callee_fn.name
                    ),
                ));
            }
            let has_mut_param = callee_fn.params.iter().any(|&pid| {
                matches!(
                    callee_fn.locals[pid].ty,
                    Ty::Ref { mutable: true, .. } | Ty::SliceRef { mutable: true, .. }
                )
            });
            if has_mut_param
                || callee_fn.ret_ty == Ty::Unit
                || !callee_fn.requires.is_empty()
                || !callee_fn.body.stmts.is_empty()
            {
                return Err(Diagnostic::new(
                    DiagStage::Verifier,
                    Some(expr.span),
                    format!(
                        "cannot evaluate call to '{}' inside specification/contract (only pure single-expression functions without 'requires', '&mut' params, or statements are supported)",
                        callee_fn.name
                    ),
                ));
            }
            let Some(tail) = &callee_fn.body.tail else {
                return Err(Diagnostic::new(
                    DiagStage::Verifier,
                    Some(expr.span),
                    format!(
                        "cannot evaluate call to '{}' inside specification/contract (missing pure return expression)",
                        callee_fn.name
                    ),
                ));
            };
            if !is_pure_spec_expr(tail) {
                return Err(Diagnostic::new(
                    DiagStage::Verifier,
                    Some(expr.span),
                    format!(
                        "cannot evaluate call to '{}' inside specification/contract (body contains impure operations or wrapping arithmetic)",
                        callee_fn.name
                    ),
                ));
            }
            let mut callee_state = SymState {
                locals: HashMap::new(),
                path: state.path.clone(),
            };
            for (&pid, arg) in callee_fn.params.iter().zip(args) {
                let raw_v =
                    eval_spec_val_inner(program, scope, arg, state, entry_state, ret_val, depth)?;
                // Dereference RefLocal in the caller's state before entering callee_fn's LocalId space.
                let bound_v = resolve_spec_ref(raw_v, state, arg.span)?;
                callee_state.locals.insert(pid, bound_v);
            }
            eval_spec_val_inner(
                program,
                SpecScope::Fn(callee_fn),
                tail,
                &callee_state,
                &callee_state,
                None,
                depth + 1,
            )
        }
        _ => Err(Diagnostic::new(
            DiagStage::Verifier,
            Some(expr.span),
            "unsupported expression inside specification/contract",
        )),
    }
}

fn extract_container_arr(v: &SymVal, state: &SymState, span: Span) -> Result<Term, Diagnostic> {
    match v {
        SymVal::Container { arr, .. } => Ok(arr.clone()),
        SymVal::RefLocal(lid) => {
            let inner = state.locals.get(lid).ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::Verifier,
                    Some(span),
                    "unresolved local reference inside specification/contract",
                )
            })?;
            extract_container_arr(inner, state, span)
        }
        SymVal::RefSubPlace { target, .. } | SymVal::RefParam { target, .. } => {
            extract_container_arr(target, state, span)
        }
        _ => Err(Diagnostic::new(
            DiagStage::Verifier,
            Some(span),
            "expected container value inside specification/contract",
        )),
    }
}

fn extract_container_len(v: &SymVal, state: &SymState, span: Span) -> Result<Term, Diagnostic> {
    match v {
        SymVal::Container { len, .. } => Ok(len.clone()),
        SymVal::RefLocal(lid) => {
            let inner = state.locals.get(lid).ok_or_else(|| {
                Diagnostic::new(
                    DiagStage::Verifier,
                    Some(span),
                    "unresolved local reference inside specification/contract",
                )
            })?;
            extract_container_len(inner, state, span)
        }
        SymVal::RefSubPlace { target, .. } | SymVal::RefParam { target, .. } => {
            extract_container_len(target, state, span)
        }
        _ => Err(Diagnostic::new(
            DiagStage::Verifier,
            Some(span),
            "expected container value inside specification/contract",
        )),
    }
}

fn format_concrete_f64(v: f64) -> String {
    format!("f64_{:016x}", v.to_bits())
}

fn parse_concrete_f64(s: &str) -> Option<f64> {
    let hex = s.strip_prefix("f64_")?;
    if hex.len() != 16 {
        return None;
    }
    u64::from_str_radix(hex, 16).ok().map(f64::from_bits)
}

fn bool_formula(b: bool) -> Formula {
    if b { Formula::True } else { Formula::False }
}

fn eval_f64_binary(op: BinOp, lv: &SymVal, rv: &SymVal) -> Option<SymVal> {
    let (SymVal::Float(ls), SymVal::Float(rs)) = (lv, rv) else {
        return None;
    };
    let (Some(a), Some(b)) = (parse_concrete_f64(ls), parse_concrete_f64(rs)) else {
        return None;
    };
    Some(match op {
        BinOp::Add => SymVal::Float(format_concrete_f64(a + b)),
        BinOp::Sub => SymVal::Float(format_concrete_f64(a - b)),
        BinOp::Mul => SymVal::Float(format_concrete_f64(a * b)),
        BinOp::Div => SymVal::Float(format_concrete_f64(a / b)),
        BinOp::Rem => SymVal::Float(format_concrete_f64(a % b)),
        BinOp::Eq => SymVal::Bool(bool_formula(a == b)),
        BinOp::Ne => SymVal::Bool(bool_formula(a != b)),
        BinOp::Lt => SymVal::Bool(bool_formula(a < b)),
        BinOp::Le => SymVal::Bool(bool_formula(a <= b)),
        BinOp::Gt => SymVal::Bool(bool_formula(a > b)),
        BinOp::Ge => SymVal::Bool(bool_formula(a >= b)),
        _ => return None,
    })
}

fn f64_cmp_symbolic(op: BinOp, lv: &SymVal, rv: &SymVal) -> SymVal {
    SymVal::Bool(Formula::Ne(
        Term::Uninterp(
            format!("fcmp_{}", op.as_str()),
            vec![lv.as_int(), rv.as_int()],
        ),
        Term::Const(0),
    ))
}

fn int_width_bounds(ty: &Ty) -> Option<(i128, i128)> {
    match ty {
        Ty::U8 => Some((0, 255)),
        Ty::U32 => Some((0, u32::MAX as i128)),
        Ty::I32 => Some((i32::MIN as i128, i32::MAX as i128)),
        Ty::Usize => Some((0, u64::MAX as i128)),
        Ty::I64 => Some((i64::MIN as i128, i64::MAX as i128)),
        _ => None,
    }
}

fn int_ty_tag(ty: &Ty) -> &'static str {
    match ty {
        Ty::U8 => "u8",
        Ty::U32 => "u32",
        Ty::I32 => "i32",
        Ty::Usize => "usize",
        Ty::I64 => "i64",
        _ => "int",
    }
}

fn cast_always_preserves_value(from: &Ty, to: &Ty) -> bool {
    if from == to {
        return true;
    }
    matches!((from, to), (Ty::Bool, t) if t.is_int())
        || matches!(
            (from, to),
            (Ty::U8, Ty::U32 | Ty::Usize | Ty::I32 | Ty::I64)
                | (Ty::U32, Ty::Usize | Ty::I64)
                | (Ty::I32, Ty::I64)
        )
}

fn wrap_int_const(val: i128, ty: &Ty) -> i128 {
    match ty {
        Ty::U8 => (val as u8) as i128,
        Ty::U32 => (val as u32) as i128,
        Ty::I32 => (val as i32) as i128,
        Ty::Usize => (val as u64) as i128,
        Ty::I64 => (val as i64) as i128,
        _ => val,
    }
}

fn push_unique(path: &mut Vec<Formula>, f: Formula) {
    if !path.contains(&f) {
        path.push(f);
    }
}

/// Simplifies postcondition facts via sound Modus Ponens so resolved implications
/// (e.g. `Vec::push`'s `old(self.len) < u64::MAX ==> self.len == old(self.len) + 1`)
/// do not accumulate as disjunctions and blow up the solver's DNF case-split budget.
fn push_simplified_fact(path: &mut Vec<Formula>, f: Formula) {
    match f {
        Formula::True => {}
        Formula::And(items) => {
            for item in items {
                push_simplified_fact(path, item);
            }
        }
        Formula::Implies(cond, concl) => {
            if matches!(prove(path, &cond), ProofResult::Proved) {
                push_simplified_fact(path, *concl);
            } else if matches!(
                prove(path, &Formula::not((*cond).clone())),
                ProofResult::Proved
            ) {
                // Antecedent is contradictory; implication is vacuously true.
            } else {
                push_unique(path, Formula::Implies(cond, concl));
            }
        }
        other => push_unique(path, other),
    }
}

fn push_int_bounds(t: &Term, ty: &Ty, path: &mut Vec<Formula>) {
    if matches!(t, Term::Const(_)) {
        return;
    }
    if let Some((lo, hi)) = int_width_bounds(ty) {
        push_unique(path, Formula::ge(t.clone(), Term::Const(lo)));
        push_unique(path, Formula::Le(t.clone(), Term::Const(hi)));
    }
}

fn merge_sym_val(cond: &Formula, then_v: &SymVal, else_v: &SymVal) -> Option<SymVal> {
    match (then_v, else_v) {
        (SymVal::Unit, SymVal::Unit) => Some(SymVal::Unit),
        (SymVal::Int(a), SymVal::Int(b)) => Some(if a == b {
            SymVal::Int(a.clone())
        } else {
            SymVal::Int(Term::Ite(
                Box::new(cond.clone()),
                Box::new(a.clone()),
                Box::new(b.clone()),
            ))
        }),
        (SymVal::Float(a), SymVal::Float(b)) => Some(if a == b {
            SymVal::Float(a.clone())
        } else {
            let key = format!("{cond}|{a}|{b}");
            SymVal::Float(format!("f64_ite_{}", crate::cert::fnv1a64_hex(&key)))
        }),
        (SymVal::HeapPtr(a), SymVal::HeapPtr(b)) => Some(if a == b {
            SymVal::HeapPtr(a.clone())
        } else {
            SymVal::HeapPtr(Term::Ite(
                Box::new(cond.clone()),
                Box::new(a.clone()),
                Box::new(b.clone()),
            ))
        }),
        (SymVal::Bool(a), SymVal::Bool(b)) => Some(if a == b {
            SymVal::Bool(a.clone())
        } else {
            SymVal::Bool(Formula::or(vec![
                Formula::and(vec![cond.clone(), a.clone()]),
                Formula::and(vec![Formula::not(cond.clone()), b.clone()]),
            ]))
        }),
        (SymVal::Container { arr: a1, len: l1 }, SymVal::Container { arr: a2, len: l2 }) => {
            Some(SymVal::Container {
                arr: if a1 == a2 {
                    a1.clone()
                } else {
                    Term::Ite(
                        Box::new(cond.clone()),
                        Box::new(a1.clone()),
                        Box::new(a2.clone()),
                    )
                },
                len: if l1 == l2 {
                    l1.clone()
                } else {
                    Term::Ite(
                        Box::new(cond.clone()),
                        Box::new(l1.clone()),
                        Box::new(l2.clone()),
                    )
                },
            })
        }
        (SymVal::Struct(fs1), SymVal::Struct(fs2)) if fs1.len() == fs2.len() => {
            let mut merged = Vec::with_capacity(fs1.len());
            for (a, b) in fs1.iter().zip(fs2) {
                merged.push(merge_sym_val(cond, a, b)?);
            }
            Some(SymVal::Struct(merged))
        }
        (
            SymVal::Enum {
                enum_id: e1,
                tag: t1,
                payload: p1,
            },
            SymVal::Enum {
                enum_id: e2,
                tag: t2,
                payload: p2,
            },
        ) if e1 == e2 => {
            let payload = match (p1.as_ref(), p2.as_ref()) {
                (SymVal::Unit, other) | (other, SymVal::Unit) => other.clone(),
                (a, b) => merge_sym_val(cond, a, b)?,
            };
            Some(SymVal::Enum {
                enum_id: *e1,
                tag: if t1 == t2 {
                    t1.clone()
                } else {
                    Term::Ite(
                        Box::new(cond.clone()),
                        Box::new(t1.clone()),
                        Box::new(t2.clone()),
                    )
                },
                payload: Box::new(payload),
            })
        }
        (SymVal::RefLocal(a), SymVal::RefLocal(b)) if a == b => Some(SymVal::RefLocal(*a)),
        (
            SymVal::RefSubPlace {
                root: r1,
                target: t1,
            },
            SymVal::RefSubPlace {
                root: r2,
                target: t2,
            },
        ) if r1 == r2 => Some(SymVal::RefSubPlace {
            root: *r1,
            target: Box::new(merge_sym_val(cond, t1, t2)?),
        }),
        (
            SymVal::RefParam {
                name: n1,
                target: t1,
            },
            SymVal::RefParam {
                name: n2,
                target: t2,
            },
        ) if n1 == n2 => Some(SymVal::RefParam {
            name: n1.clone(),
            target: Box::new(merge_sym_val(cond, t1, t2)?),
        }),
        (
            SymVal::Unit
            | SymVal::Int(_)
            | SymVal::Float(_)
            | SymVal::HeapPtr(_)
            | SymVal::Bool(_)
            | SymVal::Container { .. }
            | SymVal::Struct(_)
            | SymVal::Enum { .. }
            | SymVal::RefLocal(_)
            | SymVal::RefSubPlace { .. }
            | SymVal::RefParam { .. },
            _,
        ) => None,
    }
}

fn pattern_match_formula(pattern: &MirPattern, scrut: &SymVal) -> Formula {
    match pattern {
        MirPattern::Wildcard => Formula::True,
        MirPattern::IntLit(v) => Formula::Eq(scrut.as_int(), Term::Const(*v as i128)),
        MirPattern::UsizeLit(v) => Formula::Eq(scrut.as_int(), Term::Const(*v as i128)),
        MirPattern::BoolLit(b) => {
            if *b {
                scrut.as_bool()
            } else {
                Formula::not(scrut.as_bool())
            }
        }
        MirPattern::Variant { tag, .. } => {
            let tag_term = match scrut {
                SymVal::Enum { tag: t, .. } => t.clone(),
                _ => scrut.as_int(),
            };
            Formula::Eq(tag_term, Term::Const(*tag as i128))
        }
    }
}

fn collect_modified_locals_block(block: &MirBlock, out: &mut BTreeSet<LocalId>) {
    for stmt in &block.stmts {
        match stmt {
            MirStmt::Let { local, init, .. } => {
                out.insert(*local);
                collect_modified_locals_expr(init, out);
            }
            MirStmt::Assign { place, value, .. } => {
                if outermost_deref_expr(&place.kind).is_none() {
                    collect_place_root(place, out);
                }
                collect_modified_locals_place(place, out);
                collect_modified_locals_expr(value, out);
            }
            MirStmt::While {
                cond, body, step, ..
            } => {
                collect_modified_locals_expr(cond, out);
                collect_modified_locals_block(body, out);
                if let Some(s) = step {
                    collect_modified_locals_block(s, out);
                }
            }
            MirStmt::Return { value, .. } => {
                if let Some(v) = value {
                    collect_modified_locals_expr(v, out);
                }
            }
            MirStmt::Expr(e) => collect_modified_locals_expr(e, out),
            MirStmt::Break { .. }
            | MirStmt::Continue { .. }
            | MirStmt::Assert { .. }
            | MirStmt::Assume { .. } => {}
        }
    }
    if let Some(t) = &block.tail {
        collect_modified_locals_expr(t, out);
    }
}

fn collect_modified_locals_place(place: &MirPlace, out: &mut BTreeSet<LocalId>) {
    match &place.kind {
        MirPlaceKind::Local(_) => {}
        MirPlaceKind::Deref(e) => collect_modified_locals_expr(e, out),
        MirPlaceKind::Field { base, .. } => collect_modified_locals_place(base, out),
        MirPlaceKind::Index { base, index, .. } => {
            collect_modified_locals_place(base, out);
            collect_modified_locals_expr(index, out);
        }
    }
}

fn collect_modified_locals_expr(expr: &MirExpr, out: &mut BTreeSet<LocalId>) {
    match &expr.kind {
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            collect_modified_locals_expr(cond, out);
            collect_modified_locals_block(then_block, out);
            if let Some(e) = else_expr {
                collect_modified_locals_expr(e, out);
            }
        }
        MirExprKind::Block(b) => collect_modified_locals_block(b, out),
        MirExprKind::Call { args, .. } | MirExprKind::ExternCall { args, .. } => {
            for a in args {
                if matches!(
                    a.ty,
                    Ty::Ref { mutable: true, .. } | Ty::SliceRef { mutable: true, .. }
                ) {
                    collect_expr_root_local(a, out);
                }
                collect_modified_locals_expr(a, out);
            }
        }
        MirExprKind::BuiltinCall { args, .. } | MirExprKind::ArrayLit(args) => {
            for a in args {
                collect_modified_locals_expr(a, out);
            }
        }
        MirExprKind::StructLit { fields, .. } => {
            for f in fields {
                collect_modified_locals_expr(f, out);
            }
        }
        MirExprKind::EnumLit { payload, .. } => {
            if let Some(p) = payload {
                collect_modified_locals_expr(p, out);
            }
        }
        MirExprKind::Match { scrutinee, arms } => {
            collect_modified_locals_expr(scrutinee, out);
            for arm in arms {
                if let MirPattern::Variant {
                    binding: Some(lid), ..
                } = arm.pattern
                {
                    out.insert(lid);
                }
                collect_modified_locals_expr(&arm.body, out);
            }
        }
        MirExprKind::Forall {
            start, end, body, ..
        } => {
            collect_modified_locals_expr(start, out);
            collect_modified_locals_expr(end, out);
            collect_modified_locals_expr(body, out);
        }
        MirExprKind::Binary { lhs, rhs, .. } => {
            collect_modified_locals_expr(lhs, out);
            collect_modified_locals_expr(rhs, out);
        }
        MirExprKind::Unary { expr: inner, .. }
        | MirExprKind::Cast { expr: inner, .. }
        | MirExprKind::Deref(inner)
        | MirExprKind::Field { base: inner, .. }
        | MirExprKind::Len(inner)
        | MirExprKind::ArrayRepeat { elem: inner, .. }
        | MirExprKind::Old(inner)
        | MirExprKind::HeapAlloc { count: inner, .. }
        | MirExprKind::HeapFree { ptr: inner }
        | MirExprKind::HeapIsNull { ptr: inner }
        | MirExprKind::StrPtr(inner) => collect_modified_locals_expr(inner, out),
        MirExprKind::Index { base, index, .. }
        | MirExprKind::HeapRealloc {
            ptr: base,
            new_count: index,
            ..
        }
        | MirExprKind::HeapRead {
            ptr: base, index, ..
        }
        | MirExprKind::StrFromRaw {
            ptr: base,
            len: index,
        } => {
            collect_modified_locals_expr(base, out);
            collect_modified_locals_expr(index, out);
        }
        MirExprKind::HeapWrite {
            ptr, index, value, ..
        } => {
            collect_modified_locals_expr(ptr, out);
            collect_modified_locals_expr(index, out);
            collect_modified_locals_expr(value, out);
        }
        MirExprKind::SubSlice {
            base, start, end, ..
        } => {
            collect_modified_locals_expr(base, out);
            collect_modified_locals_expr(start, out);
            collect_modified_locals_expr(end, out);
        }
        MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
            collect_modified_locals_place(place, out);
        }
        MirExprKind::IntLit(_)
        | MirExprKind::UsizeLit(_)
        | MirExprKind::FloatLit(_)
        | MirExprKind::BoolLit(_)
        | MirExprKind::StrLit(_)
        | MirExprKind::Unit
        | MirExprKind::Local(_)
        | MirExprKind::HeapNull { .. }
        | MirExprKind::ResultVal => {}
    }
}

fn collect_place_root(place: &MirPlace, out: &mut BTreeSet<LocalId>) {
    match &place.kind {
        MirPlaceKind::Local(lid) => {
            out.insert(*lid);
        }
        MirPlaceKind::Field { base, .. } | MirPlaceKind::Index { base, .. } => {
            collect_place_root(base, out)
        }
        MirPlaceKind::Deref(e) => collect_expr_root_local(e, out),
    }
}

fn count_unsafe_blocks_block(block: &MirBlock) -> usize {
    let mut n = usize::from(block.is_unsafe);
    for stmt in &block.stmts {
        match stmt {
            MirStmt::Let { init, .. } | MirStmt::Expr(init) => {
                n += count_unsafe_blocks_expr(init);
            }
            MirStmt::Assign { place, value, .. } => {
                n += count_unsafe_blocks_place(place);
                n += count_unsafe_blocks_expr(value);
            }
            MirStmt::Return { value: Some(v), .. } => n += count_unsafe_blocks_expr(v),
            MirStmt::While {
                cond, body, step, ..
            } => {
                n += count_unsafe_blocks_expr(cond);
                n += count_unsafe_blocks_block(body);
                if let Some(s) = step {
                    n += count_unsafe_blocks_block(s);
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
        n += count_unsafe_blocks_expr(t);
    }
    n
}

fn count_unsafe_blocks_place(place: &MirPlace) -> usize {
    match &place.kind {
        MirPlaceKind::Local(_) => 0,
        MirPlaceKind::Deref(e) => count_unsafe_blocks_expr(e),
        MirPlaceKind::Field { base, .. } => count_unsafe_blocks_place(base),
        MirPlaceKind::Index { base, index, .. } => {
            count_unsafe_blocks_place(base) + count_unsafe_blocks_expr(index)
        }
    }
}

fn count_unsafe_blocks_expr(expr: &MirExpr) -> usize {
    match &expr.kind {
        MirExprKind::Block(b) => count_unsafe_blocks_block(b),
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            count_unsafe_blocks_expr(cond)
                + count_unsafe_blocks_block(then_block)
                + else_expr.as_deref().map_or(0, count_unsafe_blocks_expr)
        }
        MirExprKind::Match { scrutinee, arms } => {
            count_unsafe_blocks_expr(scrutinee)
                + arms
                    .iter()
                    .map(|a| count_unsafe_blocks_expr(&a.body))
                    .sum::<usize>()
        }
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
            count_unsafe_blocks_expr(lhs) + count_unsafe_blocks_expr(rhs)
        }
        MirExprKind::Unary { expr: inner, .. }
        | MirExprKind::Cast { expr: inner, .. }
        | MirExprKind::Deref(inner)
        | MirExprKind::Field { base: inner, .. }
        | MirExprKind::Len(inner)
        | MirExprKind::ArrayRepeat { elem: inner, .. }
        | MirExprKind::Old(inner)
        | MirExprKind::HeapAlloc { count: inner, .. }
        | MirExprKind::HeapFree { ptr: inner }
        | MirExprKind::HeapIsNull { ptr: inner }
        | MirExprKind::StrPtr(inner) => count_unsafe_blocks_expr(inner),
        MirExprKind::HeapWrite {
            ptr, index, value, ..
        } => {
            count_unsafe_blocks_expr(ptr)
                + count_unsafe_blocks_expr(index)
                + count_unsafe_blocks_expr(value)
        }
        MirExprKind::SubSlice {
            base, start, end, ..
        } => {
            count_unsafe_blocks_expr(base)
                + count_unsafe_blocks_expr(start)
                + count_unsafe_blocks_expr(end)
        }
        MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
            count_unsafe_blocks_place(place)
        }
        MirExprKind::Call { args, .. }
        | MirExprKind::ExternCall { args, .. }
        | MirExprKind::BuiltinCall { args, .. }
        | MirExprKind::ArrayLit(args) => args.iter().map(count_unsafe_blocks_expr).sum(),
        MirExprKind::StructLit { fields, .. } => fields.iter().map(count_unsafe_blocks_expr).sum(),
        MirExprKind::EnumLit {
            payload: Some(p), ..
        } => count_unsafe_blocks_expr(p),
        _ => 0,
    }
}

fn collect_expr_root_local(expr: &MirExpr, out: &mut BTreeSet<LocalId>) {
    match &expr.kind {
        MirExprKind::Local(lid) => {
            out.insert(*lid);
        }
        MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
            collect_place_root(place, out)
        }
        MirExprKind::SubSlice { base, .. }
        | MirExprKind::Field { base, .. }
        | MirExprKind::Deref(base)
        | MirExprKind::Index { base, .. } => collect_expr_root_local(base, out),
        _ => {}
    }
}

fn collect_reachable_ref_targets(
    val: &SymVal,
    targets: &mut Vec<LocalId>,
    has_nested_ref_param: &mut bool,
) {
    match val {
        SymVal::RefLocal(lid) => targets.push(*lid),
        SymVal::RefSubPlace { root, target } => {
            targets.push(*root);
            *has_nested_ref_param = true;
            collect_reachable_ref_targets(target, targets, has_nested_ref_param);
        }
        SymVal::RefParam { target, .. } => {
            *has_nested_ref_param = true;
            collect_reachable_ref_targets(target, targets, has_nested_ref_param);
        }
        SymVal::Struct(fields) => {
            for f in fields {
                collect_reachable_ref_targets(f, targets, has_nested_ref_param);
            }
        }
        SymVal::Enum { payload, .. } => {
            collect_reachable_ref_targets(payload, targets, has_nested_ref_param);
        }
        _ => {}
    }
}

fn outermost_deref_expr(kind: &MirPlaceKind) -> Option<&MirExpr> {
    match kind {
        MirPlaceKind::Local(_) => None,
        MirPlaceKind::Deref(e) => Some(e),
        MirPlaceKind::Field { base, .. } | MirPlaceKind::Index { base, .. } => {
            outermost_deref_expr(&base.kind)
        }
    }
}

fn collect_referenced_locals_block(block: &MirBlock, out: &mut BTreeSet<LocalId>) {
    for stmt in &block.stmts {
        match stmt {
            MirStmt::Let { init, .. } | MirStmt::Expr(init) => {
                collect_referenced_locals_expr(init, out);
            }
            MirStmt::Assign { place, value, .. } => {
                collect_referenced_locals_place(place, out);
                collect_referenced_locals_expr(value, out);
            }
            MirStmt::Return { value, .. } => {
                if let Some(v) = value {
                    collect_referenced_locals_expr(v, out);
                }
            }
            MirStmt::While {
                cond, body, step, ..
            } => {
                collect_referenced_locals_expr(cond, out);
                collect_referenced_locals_block(body, out);
                if let Some(s) = step {
                    collect_referenced_locals_block(s, out);
                }
            }
            MirStmt::Break { .. }
            | MirStmt::Continue { .. }
            | MirStmt::Assert { .. }
            | MirStmt::Assume { .. } => {}
        }
    }
    if let Some(t) = &block.tail {
        collect_referenced_locals_expr(t, out);
    }
}

fn collect_referenced_locals_place(place: &MirPlace, out: &mut BTreeSet<LocalId>) {
    match &place.kind {
        MirPlaceKind::Local(lid) => {
            out.insert(*lid);
        }
        MirPlaceKind::Deref(e) => collect_referenced_locals_expr(e, out),
        MirPlaceKind::Field { base, .. } => collect_referenced_locals_place(base, out),
        MirPlaceKind::Index { base, index, .. } => {
            collect_referenced_locals_place(base, out);
            collect_referenced_locals_expr(index, out);
        }
    }
}

fn collect_referenced_locals_expr(expr: &MirExpr, out: &mut BTreeSet<LocalId>) {
    match &expr.kind {
        MirExprKind::Local(lid) => {
            out.insert(*lid);
        }
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            collect_referenced_locals_expr(cond, out);
            collect_referenced_locals_block(then_block, out);
            if let Some(e) = else_expr {
                collect_referenced_locals_expr(e, out);
            }
        }
        MirExprKind::Block(b) => collect_referenced_locals_block(b, out),
        MirExprKind::Call { args, .. }
        | MirExprKind::ExternCall { args, .. }
        | MirExprKind::BuiltinCall { args, .. }
        | MirExprKind::ArrayLit(args) => {
            for a in args {
                collect_referenced_locals_expr(a, out);
            }
        }
        MirExprKind::StructLit { fields, .. } => {
            for f in fields {
                collect_referenced_locals_expr(f, out);
            }
        }
        MirExprKind::EnumLit {
            payload: Some(p), ..
        } => {
            collect_referenced_locals_expr(p, out);
        }
        MirExprKind::Match { scrutinee, arms } => {
            collect_referenced_locals_expr(scrutinee, out);
            for arm in arms {
                collect_referenced_locals_expr(&arm.body, out);
            }
        }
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
            collect_referenced_locals_expr(lhs, out);
            collect_referenced_locals_expr(rhs, out);
        }
        MirExprKind::Unary { expr: inner, .. }
        | MirExprKind::Cast { expr: inner, .. }
        | MirExprKind::Deref(inner)
        | MirExprKind::Field { base: inner, .. }
        | MirExprKind::Len(inner)
        | MirExprKind::ArrayRepeat { elem: inner, .. }
        | MirExprKind::Old(inner)
        | MirExprKind::HeapAlloc { count: inner, .. }
        | MirExprKind::HeapFree { ptr: inner }
        | MirExprKind::HeapIsNull { ptr: inner }
        | MirExprKind::StrPtr(inner) => collect_referenced_locals_expr(inner, out),
        MirExprKind::HeapWrite {
            ptr, index, value, ..
        } => {
            collect_referenced_locals_expr(ptr, out);
            collect_referenced_locals_expr(index, out);
            collect_referenced_locals_expr(value, out);
        }
        MirExprKind::SubSlice {
            base, start, end, ..
        } => {
            collect_referenced_locals_expr(base, out);
            collect_referenced_locals_expr(start, out);
            collect_referenced_locals_expr(end, out);
        }
        MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
            collect_referenced_locals_place(place, out);
        }
        _ => {}
    }
}
