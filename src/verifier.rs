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
    pub trusted_assumptions: Vec<String>,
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
                "  fn {}{}: {} obligations proved, {} bounds checks eliminated\n",
                f.name, total_tag, f.obligations_proved, f.bounds_checks_eliminated
            ));
            for assume in &f.trusted_assumptions {
                out.push_str(&format!("    ! trusted assumption (unsafe): {assume}\n"));
            }
        }
        out
    }
}

/// Verifies all functions in `program` and marks proved bounds/division checks directly in MIR.
pub fn verify_program(program: &mut MirProgram) -> Result<VerificationReport, Diagnostic> {
    let mut report = VerificationReport::default();
    let mut proved_checks: HashSet<CheckId> = HashSet::new();

    for fid in 0..program.functions.len() {
        let mut verifier = FnVerifier::new(program, fid);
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
        MirStmt::While { cond, body, .. } => {
            mark_expr_proved(cond, proved);
            mark_block_proved(body, proved);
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
        | MirExprKind::Old(inner) => mark_expr_proved(inner, proved),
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
        MirExprKind::Call { args, .. } | MirExprKind::BuiltinCall { args, .. } => {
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
        MirExprKind::Block(b) => mark_block_proved(b, proved),
        MirExprKind::IntLit(_)
        | MirExprKind::UsizeLit(_)
        | MirExprKind::BoolLit(_)
        | MirExprKind::StrLit(_)
        | MirExprKind::Unit
        | MirExprKind::Local(_)
        | MirExprKind::ResultVal => {}
    }
}

/// Symbolic value tracked during Hoare-logic verification.
#[derive(Debug, Clone)]
enum SymVal {
    Int(Term),
    Bool(Formula),
    Container {
        arr: Term,
        len: Term,
    },
    Struct(Vec<SymVal>),
    /// Reference pointing to a known local, or an opaque reference parameter.
    RefLocal(LocalId),
    RefParam {
        name: String,
        target: Box<SymVal>,
    },
    Unit,
}

impl SymVal {
    fn as_int(&self) -> Term {
        match self {
            SymVal::Int(t) => t.clone(),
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
            SymVal::Int(t) => Formula::Ne(t.clone(), Term::Const(0)),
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
    summary: FnVerifySummary,
    proved_checks: HashSet<CheckId>,
    fresh_counter: usize,
    entry_state: SymState,
    entry_decreases: Vec<Term>,
}

impl<'a> FnVerifier<'a> {
    fn new(program: &'a MirProgram, fid: FnId) -> Self {
        let func = &program.functions[fid];
        Self {
            program,
            func,
            summary: FnVerifySummary {
                name: func.name.clone(),
                is_total: func.is_total,
                ..Default::default()
            },
            proved_checks: HashSet::new(),
            fresh_counter: 0,
            entry_state: SymState {
                locals: HashMap::new(),
                path: Vec::new(),
            },
            entry_decreases: Vec::new(),
        }
    }

    fn fresh_name(&mut self, prefix: &str) -> String {
        let id = self.fresh_counter;
        self.fresh_counter += 1;
        format!("{prefix}#{id}")
    }

    fn fresh_sym_val(&mut self, base_name: &str, ty: &Ty, path: &mut Vec<Formula>) -> SymVal {
        match ty {
            Ty::I64 => SymVal::Int(Term::var(base_name)),
            Ty::Usize => {
                let t = Term::var(base_name);
                path.push(Formula::ge(t.clone(), Term::Const(0)));
                SymVal::Int(t)
            }
            Ty::Bool => {
                let t = Term::var(base_name);
                path.push(Formula::ge(t.clone(), Term::Const(0)));
                path.push(Formula::Le(t.clone(), Term::Const(1)));
                SymVal::Bool(Formula::Ne(t, Term::Const(0)))
            }
            Ty::Unit => SymVal::Unit,
            Ty::Str => {
                let len = Term::var(format!("len({base_name})"));
                path.push(Formula::ge(len.clone(), Term::Const(0)));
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
                path.push(Formula::ge(len.clone(), Term::Const(0)));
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
        let (tail_val, terminated) = self.verify_block(&self.func.body, &mut state)?;
        if !terminated {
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

    /// Returns `(optional tail value, whether path unconditionally returned)`.
    fn verify_block(
        &mut self,
        block: &MirBlock,
        state: &mut SymState,
    ) -> Result<(Option<SymVal>, bool), Diagnostic> {
        for stmt in &block.stmts {
            if self.verify_stmt(stmt, state)? {
                return Ok((None, true));
            }
        }
        if let Some(tail) = &block.tail {
            let (v, term) = self.verify_expr(tail, state)?;
            return Ok((Some(v), term));
        }
        Ok((Some(SymVal::Unit), false))
    }

    fn verify_stmt(&mut self, stmt: &MirStmt, state: &mut SymState) -> Result<bool, Diagnostic> {
        match stmt {
            MirStmt::Let { local, init, .. } => {
                let (val, term) = self.verify_expr(init, state)?;
                if term {
                    return Ok(true);
                }
                self.inject_type_invariants(&val, &self.func.locals[*local].ty, &mut state.path);
                state.locals.insert(*local, val);
                Ok(false)
            }
            MirStmt::Assign { place, value, .. } => {
                let (val, term) = self.verify_expr(value, state)?;
                if term {
                    return Ok(true);
                }
                self.assign_place(place, val, state)?;
                Ok(false)
            }
            MirStmt::Return { value, span } => {
                let ret_val = if let Some(e) = value {
                    let (v, term) = self.verify_expr(e, state)?;
                    if term {
                        return Ok(true);
                    }
                    Some(v)
                } else {
                    Some(SymVal::Unit)
                };
                self.verify_ensures(state, ret_val.as_ref(), *span)?;
                Ok(true)
            }
            MirStmt::Assert { cond, span } => {
                let goal = self.eval_spec_bool(cond, state, None)?;
                self.prove_obligation(&state.path, &goal, *span, "assertion could not be proved")?;
                state.path.push(goal);
                Ok(false)
            }
            MirStmt::Assume { cond, .. } => {
                let f = self.eval_spec_bool(cond, state, None)?;
                self.summary.trusted_assumptions.push(f.to_string());
                state.path.push(f);
                Ok(false)
            }
            MirStmt::While {
                cond,
                invariants,
                decreases,
                body,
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

                // 2. Collect variables modified inside the loop body (and condition)
                let mut modified = BTreeSet::new();
                collect_modified_locals_expr(cond, &mut modified);
                collect_modified_locals_block(body, &mut modified);
                // Follow any local mutable references whose pointee may be mutated through `*r`
                let extra_targets: Vec<LocalId> = modified
                    .iter()
                    .filter_map(|lid| match state.locals.get(lid) {
                        Some(SymVal::RefLocal(target)) => Some(*target),
                        _ => None,
                    })
                    .collect();
                modified.extend(extra_targets);

                // 3. Inductive step: havoc modified locals while preserving container lengths & type bounds
                let mut loop_state = state.clone();
                self.havoc_locals(&modified, &mut loop_state);

                // Assume invariants
                for inv in invariants {
                    let f = self.eval_spec_bool(&inv.expr, &loop_state, None)?;
                    loop_state.path.push(f);
                }

                // Snapshot post-havoc state (with invariants) for after-loop exit
                let mut exit_state = loop_state.clone();

                // Evaluate loop condition under loop_state
                let (cond_val, _) = self.verify_expr(cond, &mut loop_state)?;
                let cond_f = cond_val.as_bool();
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

                // Verify body
                let (_, body_returned) = self.verify_block(body, &mut loop_state)?;
                if !body_returned && !is_contradictory(&loop_state.path) {
                    // Prove invariants are preserved
                    for inv in invariants {
                        let f = self.eval_spec_bool(&inv.expr, &loop_state, None)?;
                        self.prove_obligation(
                            &loop_state.path,
                            &f,
                            inv.span,
                            "loop invariant is not preserved by loop body",
                        )?;
                    }
                    // Prove decreases strictly drops while remaining >= 0
                    for (dec, (m_before, _)) in decreases.iter().zip(&measures_before) {
                        let m_after = self.eval_spec_int(&dec.expr, &loop_state, None)?;
                        self.prove_obligation(
                            &loop_state.path,
                            &Formula::lt(m_after.clone(), m_before.clone()),
                            dec.span,
                            "loop decreases measure does not strictly decrease",
                        )?;
                        self.prove_obligation(
                            &loop_state.path,
                            &Formula::ge(m_after, Term::Const(0)),
                            dec.span,
                            "loop decreases measure may become negative after iteration",
                        )?;
                    }
                }

                // 4. Exit state: invariants && !cond
                let exit_cond = self.eval_spec_bool(cond, &exit_state, None)?;
                exit_state.path.push(Formula::not(exit_cond));
                let _ = span;
                *state = exit_state;
                Ok(false)
            }
            MirStmt::Expr(e) => {
                let (_, term) = self.verify_expr(e, state)?;
                Ok(term)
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
            if let Some(SymVal::RefLocal(target_id)) = old_val {
                // Keep RefLocal binding intact; target local itself is havoced if in modified
                new_val = SymVal::RefLocal(target_id);
            }

            state.locals.insert(lid, new_val);
        }
    }

    fn inject_type_invariants(&self, val: &SymVal, ty: &Ty, path: &mut Vec<Formula>) {
        if *ty == Ty::Usize {
            path.push(Formula::ge(val.as_int(), Term::Const(0)));
        }
    }

    fn assign_place(
        &mut self,
        place: &MirPlace,
        val: SymVal,
        state: &mut SymState,
    ) -> Result<(), Diagnostic> {
        match &place.kind {
            MirPlaceKind::Local(lid) => {
                self.inject_type_invariants(&val, &place.ty, &mut state.path);
                state.locals.insert(*lid, val);
                Ok(())
            }
            MirPlaceKind::Deref(ptr_expr) => {
                let (ptr_val, _) = self.verify_expr(ptr_expr, state)?;
                match ptr_val {
                    SymVal::RefLocal(target_lid) => {
                        state.locals.insert(target_lid, val);
                    }
                    SymVal::RefParam { name, .. } => {
                        // Update parameter's pointee inside state if directly named
                        if let MirExprKind::Local(lid) = ptr_expr.kind {
                            state.locals.insert(
                                lid,
                                SymVal::RefParam {
                                    name,
                                    target: Box::new(val),
                                },
                            );
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            MirPlaceKind::Field {
                base, field_idx, ..
            } => {
                let cur_base = self.read_place(base, state)?;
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
                        Ok(())
                    }
                    SymVal::RefParam { name, target } => {
                        if let SymVal::Struct(mut fields) = *target {
                            fields[*field_idx] = val;
                            self.assign_place(
                                base,
                                SymVal::RefParam {
                                    name,
                                    target: Box::new(SymVal::Struct(fields)),
                                },
                                state,
                            )?;
                        }
                        Ok(())
                    }
                    _ => Ok(()),
                }
            }
            MirPlaceKind::Index {
                base,
                index,
                check_id,
                ..
            } => {
                let (idx_val, _) = self.verify_expr(index, state)?;
                let idx_term = idx_val.as_int();
                let container = self.read_place(base, state)?;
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

    fn read_place(&mut self, place: &MirPlace, state: &mut SymState) -> Result<SymVal, Diagnostic> {
        match &place.kind {
            MirPlaceKind::Local(lid) => Ok(state
                .locals
                .get(lid)
                .cloned()
                .unwrap_or_else(|| SymVal::Int(Term::var(&self.func.locals[*lid].name)))),
            MirPlaceKind::Deref(ptr_expr) => {
                let (ptr_val, _) = self.verify_expr(ptr_expr, state)?;
                Ok(self.deref_sym_val(&ptr_val, state))
            }
            MirPlaceKind::Field {
                base, field_idx, ..
            } => {
                let bv = self.read_place(base, state)?;
                let derefed = match bv {
                    SymVal::RefLocal(_) | SymVal::RefParam { .. } => self.deref_sym_val(&bv, state),
                    other => other,
                };
                match derefed {
                    SymVal::Struct(fields) => Ok(fields[*field_idx].clone()),
                    _ => Ok(SymVal::Int(Term::var("__field"))),
                }
            }
            MirPlaceKind::Index {
                base,
                index,
                check_id,
                ..
            } => {
                let container = self.read_place(base, state)?;
                let (idx_val, _) = self.verify_expr(index, state)?;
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
                Ok(self.term_to_symval(sel, &place.ty))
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
            SymVal::RefParam { target, .. } => (**target).clone(),
            other => other.clone(),
        }
    }

    fn extract_container(&self, val: &SymVal, state: &SymState) -> (Term, Term) {
        match val {
            SymVal::Container { arr, len } => (arr.clone(), len.clone()),
            SymVal::RefLocal(_) | SymVal::RefParam { .. } => {
                let inner = self.deref_sym_val(val, state);
                self.extract_container(&inner, state)
            }
            _ => (Term::var("__arr"), Term::var("__len")),
        }
    }

    fn term_to_symval(&self, t: Term, ty: &Ty) -> SymVal {
        match ty {
            Ty::Bool => SymVal::Bool(Formula::Ne(t, Term::Const(0))),
            Ty::Unit => SymVal::Unit,
            _ => SymVal::Int(t),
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

    fn verify_expr(
        &mut self,
        expr: &MirExpr,
        state: &mut SymState,
    ) -> Result<(SymVal, bool), Diagnostic> {
        match &expr.kind {
            MirExprKind::IntLit(v) => Ok((SymVal::Int(Term::Const(*v as i128)), false)),
            MirExprKind::UsizeLit(v) => Ok((SymVal::Int(Term::Const(*v as i128)), false)),
            MirExprKind::BoolLit(b) => Ok((
                SymVal::Bool(if *b { Formula::True } else { Formula::False }),
                false,
            )),
            MirExprKind::StrLit(s) => Ok((
                SymVal::Container {
                    arr: Term::var(format!("\"str_{}\"", s.len())),
                    len: Term::Const(s.len() as i128),
                },
                false,
            )),
            MirExprKind::Unit => Ok((SymVal::Unit, false)),
            MirExprKind::Local(lid) => {
                let val = state
                    .locals
                    .get(lid)
                    .cloned()
                    .unwrap_or_else(|| SymVal::Int(Term::var(&self.func.locals[*lid].name)));
                Ok((val, false))
            }
            MirExprKind::Binary {
                op,
                lhs,
                rhs,
                div_check_id,
                ..
            } => {
                if *op == BinOp::And {
                    let (lv, lterm) = self.verify_expr(lhs, state)?;
                    if lterm {
                        return Ok((SymVal::Unit, true));
                    }
                    let lf = lv.as_bool();
                    let mut rhs_state = state.clone();
                    rhs_state.path.push(lf.clone());
                    let (rv, _) = self.verify_expr(rhs, &mut rhs_state)?;
                    return Ok((SymVal::Bool(Formula::and(vec![lf, rv.as_bool()])), false));
                }
                if *op == BinOp::Or {
                    let (lv, lterm) = self.verify_expr(lhs, state)?;
                    if lterm {
                        return Ok((SymVal::Unit, true));
                    }
                    let lf = lv.as_bool();
                    let mut rhs_state = state.clone();
                    rhs_state.path.push(Formula::not(lf.clone()));
                    let (rv, _) = self.verify_expr(rhs, &mut rhs_state)?;
                    return Ok((SymVal::Bool(Formula::or(vec![lf, rv.as_bool()])), false));
                }

                let (lv, lterm) = self.verify_expr(lhs, state)?;
                if lterm {
                    return Ok((SymVal::Unit, true));
                }
                let (rv, rterm) = self.verify_expr(rhs, state)?;
                if rterm {
                    return Ok((SymVal::Unit, true));
                }

                if matches!(op, BinOp::Div | BinOp::Rem) {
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

                Ok((self.combine_binary(*op, lv, rv), false))
            }
            MirExprKind::Unary { op, expr: inner } => {
                let (v, term) = self.verify_expr(inner, state)?;
                if term {
                    return Ok((SymVal::Unit, true));
                }
                let res = match op {
                    MirUnaryOp::Neg => SymVal::Int(Term::neg(v.as_int())),
                    MirUnaryOp::Not => SymVal::Bool(Formula::not(v.as_bool())),
                };
                Ok((res, false))
            }
            MirExprKind::Cast {
                expr: inner,
                from,
                to,
            } => {
                let (v, term) = self.verify_expr(inner, state)?;
                if term {
                    return Ok((SymVal::Unit, true));
                }
                let t = v.as_int();
                if *from == Ty::I64 && *to == Ty::Usize {
                    self.prove_obligation(
                        &state.path,
                        &Formula::ge(t.clone(), Term::Const(0)),
                        expr.span,
                        "cast from i64 to usize requires a provably non-negative value",
                    )?;
                }
                Ok((SymVal::Int(t), false))
            }
            MirExprKind::Deref(inner) => {
                let (v, term) = self.verify_expr(inner, state)?;
                if term {
                    return Ok((SymVal::Unit, true));
                }
                Ok((self.deref_sym_val(&v, state), false))
            }
            MirExprKind::AddrOf { place, .. } => {
                if let MirPlaceKind::Local(lid) = place.kind {
                    Ok((SymVal::RefLocal(lid), false))
                } else {
                    let v = self.read_place(place, state)?;
                    Ok((
                        SymVal::RefParam {
                            name: self.fresh_name("ref"),
                            target: Box::new(v),
                        },
                        false,
                    ))
                }
            }
            MirExprKind::ArrayToSlice { place, len, .. } => {
                let v = self.read_place(place, state)?;
                let (arr, _) = self.extract_container(&v, state);
                Ok((
                    SymVal::Container {
                        arr,
                        len: Term::Const(*len as i128),
                    },
                    false,
                ))
            }
            MirExprKind::SubSlice {
                base,
                start,
                end,
                check_id,
                ..
            } => {
                let (bv, t1) = self.verify_expr(base, state)?;
                if t1 {
                    return Ok((SymVal::Unit, true));
                }
                let (sv, t2) = self.verify_expr(start, state)?;
                if t2 {
                    return Ok((SymVal::Unit, true));
                }
                let (ev, t3) = self.verify_expr(end, state)?;
                if t3 {
                    return Ok((SymVal::Unit, true));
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
                    false,
                ))
            }
            MirExprKind::Field {
                base, field_idx, ..
            } => {
                let (bv, term) = self.verify_expr(base, state)?;
                if term {
                    return Ok((SymVal::Unit, true));
                }
                let derefed = match bv {
                    SymVal::RefLocal(_) | SymVal::RefParam { .. } => self.deref_sym_val(&bv, state),
                    other => other,
                };
                match derefed {
                    SymVal::Struct(fields) => Ok((fields[*field_idx].clone(), false)),
                    _ => Ok((SymVal::Int(Term::var(self.fresh_name("field"))), false)),
                }
            }
            MirExprKind::Index {
                base,
                index,
                check_id,
                ..
            } => {
                let (bv, t1) = self.verify_expr(base, state)?;
                if t1 {
                    return Ok((SymVal::Unit, true));
                }
                let (iv, t2) = self.verify_expr(index, state)?;
                if t2 {
                    return Ok((SymVal::Unit, true));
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
                Ok((self.term_to_symval(sel, &expr.ty), false))
            }
            MirExprKind::Len(inner) => {
                let (v, term) = self.verify_expr(inner, state)?;
                if term {
                    return Ok((SymVal::Unit, true));
                }
                let (_, len_t) = self.extract_container(&v, state);
                Ok((SymVal::Int(len_t), false))
            }
            MirExprKind::ArrayLit(elems) => {
                let mut arr = Term::var(self.fresh_name("arr_lit"));
                for (i, e) in elems.iter().enumerate() {
                    let (v, term) = self.verify_expr(e, state)?;
                    if term {
                        return Ok((SymVal::Unit, true));
                    }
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
                    false,
                ))
            }
            MirExprKind::ArrayRepeat { elem, count } => {
                let (v, term) = self.verify_expr(elem, state)?;
                if term {
                    return Ok((SymVal::Unit, true));
                }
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
                    false,
                ))
            }
            MirExprKind::StructLit { fields, .. } => {
                let mut vals = Vec::with_capacity(fields.len());
                for f in fields {
                    let (v, term) = self.verify_expr(f, state)?;
                    if term {
                        return Ok((SymVal::Unit, true));
                    }
                    vals.push(v);
                }
                Ok((SymVal::Struct(vals), false))
            }
            MirExprKind::Call { callee, args } => {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    let (v, term) = self.verify_expr(a, state)?;
                    if term {
                        return Ok((SymVal::Unit, true));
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
                    let bound_val = match val {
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
                        other => other.clone(),
                    };
                    callee_pre_state.locals.insert(pid, bound_val);
                }

                // 1. Check recursive termination measure if calling self
                if *callee == self.func.id && !self.entry_decreases.is_empty() {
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
                            let tag =
                                self.fresh_name(&format!("out_{}", callee_fn.locals[pid].name));
                            let new_target = self.fresh_sym_val(&tag, inner, &mut state.path);
                            match &arg_expr.kind {
                                MirExprKind::AddrOf { place, .. } => {
                                    self.assign_place(place, new_target.clone(), state)?;
                                }
                                MirExprKind::Local(lid) => match arg_val {
                                    SymVal::RefLocal(target_lid) => {
                                        state.locals.insert(*target_lid, new_target.clone());
                                    }
                                    SymVal::RefParam { name, .. } => {
                                        state.locals.insert(
                                            *lid,
                                            SymVal::RefParam {
                                                name: name.clone(),
                                                target: Box::new(new_target.clone()),
                                            },
                                        );
                                    }
                                    _ => {}
                                },
                                _ => {
                                    if let SymVal::RefLocal(lid) = arg_val {
                                        state.locals.insert(*lid, new_target.clone());
                                    }
                                }
                            }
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
                        _ => {}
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
                    state.path.push(ens_f);
                }

                Ok((ret_val, false))
            }
            MirExprKind::BuiltinCall { args, .. } => {
                for a in args {
                    let (_, term) = self.verify_expr(a, state)?;
                    if term {
                        return Ok((SymVal::Unit, true));
                    }
                }
                Ok((SymVal::Unit, false))
            }
            MirExprKind::If {
                cond,
                then_block,
                else_expr,
            } => {
                let (cv, cterm) = self.verify_expr(cond, state)?;
                if cterm {
                    return Ok((SymVal::Unit, true));
                }
                let cf = cv.as_bool();

                let base_path_len = state.path.len();

                let mut then_state = state.clone();
                then_state.path.push(cf.clone());
                let then_reachable = !is_contradictory(&then_state.path);
                let (then_val, then_term) = if then_reachable {
                    self.verify_block(then_block, &mut then_state)?
                } else {
                    (Some(SymVal::Unit), true)
                };

                let mut else_state = state.clone();
                else_state.path.push(Formula::not(cf.clone()));
                let else_reachable = !is_contradictory(&else_state.path);
                let (else_val, else_term) = if else_reachable {
                    if let Some(eb) = else_expr {
                        let (v, t) = self.verify_expr(eb, &mut else_state)?;
                        (Some(v), t)
                    } else {
                        (Some(SymVal::Unit), false)
                    }
                } else {
                    (Some(SymVal::Unit), true)
                };

                match (then_term, else_term) {
                    (true, true) => Ok((SymVal::Unit, true)),
                    (true, false) => {
                        *state = else_state;
                        Ok((else_val.unwrap_or(SymVal::Unit), false))
                    }
                    (false, true) => {
                        *state = then_state;
                        Ok((then_val.unwrap_or(SymVal::Unit), false))
                    }
                    (false, false) => {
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
                                state.locals.insert(lid, merge_sym_val(&cf, tv, ev));
                            }
                        }
                        let merged_res = match (then_val, else_val) {
                            (Some(tv), Some(ev)) => merge_sym_val(&cf, &tv, &ev),
                            _ => SymVal::Unit,
                        };
                        Ok((merged_res, false))
                    }
                }
            }
            MirExprKind::Block(b) => {
                let (v, term) = self.verify_block(b, state)?;
                Ok((v.unwrap_or(SymVal::Unit), term))
            }
            MirExprKind::ResultVal | MirExprKind::Old(_) => {
                unreachable!("contract-only node in executable expr")
            }
        }
    }

    fn combine_binary(&mut self, op: BinOp, lv: SymVal, rv: SymVal) -> SymVal {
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

fn eval_spec_bool_with_fn(
    program: &MirProgram,
    func: &MirFn,
    expr: &MirExpr,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
) -> Result<Formula, Diagnostic> {
    let val = eval_spec_val(program, func, expr, state, entry_state, ret_val)?;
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
    let val = eval_spec_val(program, func, expr, state, entry_state, ret_val)?;
    Ok(val.as_int())
}

fn eval_spec_val(
    program: &MirProgram,
    func: &MirFn,
    expr: &MirExpr,
    state: &SymState,
    entry_state: &SymState,
    ret_val: Option<&SymVal>,
) -> Result<SymVal, Diagnostic> {
    match &expr.kind {
        MirExprKind::IntLit(v) => Ok(SymVal::Int(Term::Const(*v as i128))),
        MirExprKind::UsizeLit(v) => Ok(SymVal::Int(Term::Const(*v as i128))),
        MirExprKind::BoolLit(b) => Ok(SymVal::Bool(if *b {
            Formula::True
        } else {
            Formula::False
        })),
        MirExprKind::Unit => Ok(SymVal::Unit),
        MirExprKind::ResultVal => Ok(ret_val
            .cloned()
            .unwrap_or_else(|| SymVal::Int(Term::var("result")))),
        MirExprKind::Old(inner) => {
            eval_spec_val(program, func, inner, entry_state, entry_state, ret_val)
        }
        MirExprKind::Local(lid) => Ok(state
            .locals
            .get(lid)
            .cloned()
            .unwrap_or_else(|| SymVal::Int(Term::var(&func.locals[*lid].name)))),
        MirExprKind::Cast { expr: inner, .. } => {
            eval_spec_val(program, func, inner, state, entry_state, ret_val)
        }
        MirExprKind::Unary { op, expr: inner } => {
            let v = eval_spec_val(program, func, inner, state, entry_state, ret_val)?;
            Ok(match op {
                MirUnaryOp::Neg => SymVal::Int(Term::neg(v.as_int())),
                MirUnaryOp::Not => SymVal::Bool(Formula::not(v.as_bool())),
            })
        }
        MirExprKind::Binary { op, lhs, rhs, .. } => {
            let lv = eval_spec_val(program, func, lhs, state, entry_state, ret_val)?;
            let rv = eval_spec_val(program, func, rhs, state, entry_state, ret_val)?;
            Ok(match op {
                BinOp::Add => SymVal::Int(Term::add(lv.as_int(), rv.as_int())),
                BinOp::Sub => SymVal::Int(Term::sub(lv.as_int(), rv.as_int())),
                BinOp::Mul => SymVal::Int(Term::mul(lv.as_int(), rv.as_int())),
                BinOp::Div => SymVal::Int(Term::div(lv.as_int(), rv.as_int())),
                BinOp::Rem => SymVal::Int(Term::rem(lv.as_int(), rv.as_int())),
                BinOp::Eq => SymVal::Bool(Formula::Eq(lv.as_int(), rv.as_int())),
                BinOp::Ne => SymVal::Bool(Formula::Ne(lv.as_int(), rv.as_int())),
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
            let v = eval_spec_val(program, func, inner, state, entry_state, ret_val)?;
            Ok(match v {
                SymVal::RefLocal(lid) => state
                    .locals
                    .get(&lid)
                    .cloned()
                    .unwrap_or(SymVal::Int(Term::var("__deref"))),
                SymVal::RefParam { target, .. } => *target,
                other => other,
            })
        }
        MirExprKind::Field {
            base, field_idx, ..
        } => {
            let bv = eval_spec_val(program, func, base, state, entry_state, ret_val)?;
            let resolved = match bv {
                SymVal::RefLocal(lid) => state
                    .locals
                    .get(&lid)
                    .cloned()
                    .unwrap_or(SymVal::Int(Term::var("__deref"))),
                SymVal::RefParam { target, .. } => *target,
                other => other,
            };
            match resolved {
                SymVal::Struct(fields) => Ok(fields[*field_idx].clone()),
                _ => Ok(SymVal::Int(Term::var("__field"))),
            }
        }
        MirExprKind::Len(inner) => {
            let v = eval_spec_val(program, func, inner, state, entry_state, ret_val)?;
            let len = extract_container_len(&v, state);
            Ok(SymVal::Int(len))
        }
        MirExprKind::Index { base, index, .. } => {
            let bv = eval_spec_val(program, func, base, state, entry_state, ret_val)?;
            let iv = eval_spec_val(program, func, index, state, entry_state, ret_val)?;
            let arr = extract_container_arr(&bv, state);
            let sel = Term::Select(Box::new(arr), Box::new(iv.as_int()));
            if expr.ty == Ty::Bool {
                Ok(SymVal::Bool(Formula::Ne(sel, Term::Const(0))))
            } else {
                Ok(SymVal::Int(sel))
            }
        }
        MirExprKind::If {
            cond,
            then_block,
            else_expr,
        } => {
            let c = eval_spec_bool_with_fn(program, func, cond, state, entry_state, ret_val)?;
            let tv = if let Some(t) = &then_block.tail {
                eval_spec_val(program, func, t, state, entry_state, ret_val)?
            } else {
                SymVal::Unit
            };
            let ev = if let Some(e) = else_expr {
                eval_spec_val(program, func, e, state, entry_state, ret_val)?
            } else {
                SymVal::Unit
            };
            Ok(merge_sym_val(&c, &tv, &ev))
        }
        MirExprKind::Block(b) => {
            if let Some(t) = &b.tail {
                eval_spec_val(program, func, t, state, entry_state, ret_val)
            } else {
                Ok(SymVal::Unit)
            }
        }
        MirExprKind::Call { callee, args } => {
            let callee_name = &program.functions[*callee].name;
            let mut arg_terms = Vec::with_capacity(args.len());
            for a in args {
                let v = eval_spec_val(program, func, a, state, entry_state, ret_val)?;
                arg_terms.push(v.as_int());
            }
            Ok(SymVal::Int(Term::Uninterp(callee_name.clone(), arg_terms)))
        }
        _ => Err(Diagnostic::new(
            DiagStage::Verifier,
            Some(expr.span),
            "unsupported expression inside specification/contract",
        )),
    }
}

fn extract_container_arr(v: &SymVal, state: &SymState) -> Term {
    match v {
        SymVal::Container { arr, .. } => arr.clone(),
        SymVal::RefLocal(lid) => state
            .locals
            .get(lid)
            .map(|x| extract_container_arr(x, state))
            .unwrap_or_else(|| Term::var("__arr")),
        SymVal::RefParam { target, .. } => extract_container_arr(target, state),
        _ => Term::var("__arr"),
    }
}

fn extract_container_len(v: &SymVal, state: &SymState) -> Term {
    match v {
        SymVal::Container { len, .. } => len.clone(),
        SymVal::RefLocal(lid) => state
            .locals
            .get(lid)
            .map(|x| extract_container_len(x, state))
            .unwrap_or_else(|| Term::var("__len")),
        SymVal::RefParam { target, .. } => extract_container_len(target, state),
        _ => Term::var("__len"),
    }
}

fn merge_sym_val(cond: &Formula, then_v: &SymVal, else_v: &SymVal) -> SymVal {
    match (then_v, else_v) {
        (SymVal::Int(a), SymVal::Int(b)) => {
            if a == b {
                SymVal::Int(a.clone())
            } else {
                SymVal::Int(Term::Ite(
                    Box::new(cond.clone()),
                    Box::new(a.clone()),
                    Box::new(b.clone()),
                ))
            }
        }
        (SymVal::Bool(a), SymVal::Bool(b)) => {
            if a == b {
                SymVal::Bool(a.clone())
            } else {
                SymVal::Bool(Formula::or(vec![
                    Formula::and(vec![cond.clone(), a.clone()]),
                    Formula::and(vec![Formula::not(cond.clone()), b.clone()]),
                ]))
            }
        }
        (SymVal::Container { arr: a1, len: l1 }, SymVal::Container { arr: a2, len: l2 }) => {
            SymVal::Container {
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
            }
        }
        (SymVal::Struct(fs1), SymVal::Struct(fs2)) if fs1.len() == fs2.len() => SymVal::Struct(
            fs1.iter()
                .zip(fs2)
                .map(|(a, b)| merge_sym_val(cond, a, b))
                .collect(),
        ),
        _ => then_v.clone(),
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
                collect_place_root(place, out);
                collect_modified_locals_place(place, out);
                collect_modified_locals_expr(value, out);
            }
            MirStmt::While { cond, body, .. } => {
                collect_modified_locals_expr(cond, out);
                collect_modified_locals_block(body, out);
            }
            MirStmt::Return { value, .. } => {
                if let Some(v) = value {
                    collect_modified_locals_expr(v, out);
                }
            }
            MirStmt::Expr(e) => collect_modified_locals_expr(e, out),
            MirStmt::Assert { .. } | MirStmt::Assume { .. } => {}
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
        MirExprKind::Call { args, .. } => {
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
        | MirExprKind::Old(inner) => collect_modified_locals_expr(inner, out),
        MirExprKind::Index { base, index, .. } => {
            collect_modified_locals_expr(base, out);
            collect_modified_locals_expr(index, out);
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
        | MirExprKind::BoolLit(_)
        | MirExprKind::StrLit(_)
        | MirExprKind::Unit
        | MirExprKind::Local(_)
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

fn collect_expr_root_local(expr: &MirExpr, out: &mut BTreeSet<LocalId>) {
    match &expr.kind {
        MirExprKind::Local(lid) => {
            out.insert(*lid);
        }
        MirExprKind::AddrOf { place, .. } | MirExprKind::ArrayToSlice { place, .. } => {
            collect_place_root(place, out)
        }
        MirExprKind::SubSlice { base, .. } => collect_expr_root_local(base, out),
        _ => {}
    }
}
