use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

/// Symbolic integer / array term in mathematical integer arithmetic (Z).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Term {
    Const(i128),
    Var(String),
    Add(Box<Term>, Box<Term>),
    Sub(Box<Term>, Box<Term>),
    Neg(Box<Term>),
    Mul(Box<Term>, Box<Term>),
    Div(Box<Term>, Box<Term>),
    Rem(Box<Term>, Box<Term>),
    Select(Box<Term>, Box<Term>),
    Store(Box<Term>, Box<Term>, Box<Term>),
    Ite(Box<Formula>, Box<Term>, Box<Term>),
    Uninterp(String, Vec<Term>),
}

#[allow(clippy::should_implement_trait)]
impl Term {
    pub fn var(s: impl Into<String>) -> Self {
        Term::Var(s.into())
    }

    pub fn add(a: Term, b: Term) -> Self {
        match (&a, &b) {
            (Term::Const(x), Term::Const(y)) => match x.checked_add(*y) {
                Some(z) => Term::Const(z),
                None => Term::Add(Box::new(a), Box::new(b)),
            },
            (Term::Const(0), _) => b,
            (_, Term::Const(0)) => a,
            _ => Term::Add(Box::new(a), Box::new(b)),
        }
    }

    pub fn sub(a: Term, b: Term) -> Self {
        match (&a, &b) {
            (Term::Const(x), Term::Const(y)) => match x.checked_sub(*y) {
                Some(z) => Term::Const(z),
                None => Term::Sub(Box::new(a), Box::new(b)),
            },
            (_, Term::Const(0)) => a,
            _ if a == b => Term::Const(0),
            _ => Term::Sub(Box::new(a), Box::new(b)),
        }
    }

    pub fn neg(a: Term) -> Self {
        match a {
            Term::Const(x) => match x.checked_neg() {
                Some(z) => Term::Const(z),
                None => Term::Neg(Box::new(a)),
            },
            Term::Neg(inner) => *inner,
            other => Term::Neg(Box::new(other)),
        }
    }

    pub fn mul(a: Term, b: Term) -> Self {
        match (&a, &b) {
            (Term::Const(x), Term::Const(y)) => match x.checked_mul(*y) {
                Some(z) => Term::Const(z),
                None => Term::Mul(Box::new(a), Box::new(b)),
            },
            (Term::Const(0), _) | (_, Term::Const(0)) => Term::Const(0),
            (Term::Const(1), _) => b,
            (_, Term::Const(1)) => a,
            _ => Term::Mul(Box::new(a), Box::new(b)),
        }
    }

    pub fn div(a: Term, b: Term) -> Self {
        match (&a, &b) {
            (Term::Const(x), Term::Const(y)) if *y != 0 => match x.checked_div(*y) {
                Some(z) => Term::Const(z),
                None => Term::Div(Box::new(a), Box::new(b)),
            },
            (_, Term::Const(1)) => a,
            _ => Term::Div(Box::new(a), Box::new(b)),
        }
    }

    pub fn rem(a: Term, b: Term) -> Self {
        match (&a, &b) {
            (Term::Const(x), Term::Const(y)) if *y != 0 => match x.checked_rem(*y) {
                Some(z) => Term::Const(z),
                None => Term::Rem(Box::new(a), Box::new(b)),
            },
            (_, Term::Const(1)) => Term::Const(0),
            _ => Term::Rem(Box::new(a), Box::new(b)),
        }
    }
}

impl fmt::Display for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Term::Const(c) => write!(f, "{c}"),
            Term::Var(v) => write!(f, "{v}"),
            Term::Add(a, b) => write!(f, "({a} + {b})"),
            Term::Sub(a, b) => write!(f, "({a} - {b})"),
            Term::Neg(a) => write!(f, "(-{a})"),
            Term::Mul(a, b) => write!(f, "({a} * {b})"),
            Term::Div(a, b) => write!(f, "({a} / {b})"),
            Term::Rem(a, b) => write!(f, "({a} % {b})"),
            Term::Select(a, i) => write!(f, "{a}[{i}]"),
            Term::Store(a, i, v) => write!(f, "store({a}, {i}, {v})"),
            Term::Ite(c, t, e) => write!(f, "(if {c} then {t} else {e})"),
            Term::Uninterp(name, args) => {
                let s: Vec<String> = args.iter().map(|a| a.to_string()).collect();
                write!(f, "{name}({})", s.join(", "))
            }
        }
    }
}

/// First-order logic formula over linear integer arithmetic + arrays.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Formula {
    True,
    False,
    Eq(Term, Term),
    Ne(Term, Term),
    Le(Term, Term),
    Not(Box<Formula>),
    And(Vec<Formula>),
    Or(Vec<Formula>),
    Implies(Box<Formula>, Box<Formula>),
    Forall {
        var: String,
        lo: Term,
        hi: Term,
        body: Box<Formula>,
    },
}

#[allow(clippy::should_implement_trait)]
impl Formula {
    pub fn lt(a: Term, b: Term) -> Self {
        Formula::Le(Term::add(a, Term::Const(1)), b)
    }

    pub fn ge(a: Term, b: Term) -> Self {
        Formula::Le(b, a)
    }

    pub fn gt(a: Term, b: Term) -> Self {
        Formula::Le(Term::add(b, Term::Const(1)), a)
    }

    pub fn not(f: Formula) -> Self {
        match f {
            Formula::True => Formula::False,
            Formula::False => Formula::True,
            Formula::Not(inner) => *inner,
            Formula::Eq(a, b) => Formula::Ne(a, b),
            Formula::Ne(a, b) => Formula::Eq(a, b),
            Formula::Le(a, b) => Formula::lt(b, a),
            other => Formula::Not(Box::new(other)),
        }
    }

    pub fn and(items: Vec<Formula>) -> Self {
        let mut flat = Vec::new();
        for item in items {
            match item {
                Formula::True => {}
                Formula::False => return Formula::False,
                Formula::And(sub) => flat.extend(sub),
                other => flat.push(other),
            }
        }
        match flat.len() {
            0 => Formula::True,
            1 => flat.into_iter().next().unwrap(),
            _ => Formula::And(flat),
        }
    }

    pub fn or(items: Vec<Formula>) -> Self {
        let mut flat = Vec::new();
        for item in items {
            match item {
                Formula::False => {}
                Formula::True => return Formula::True,
                Formula::Or(sub) => flat.extend(sub),
                other => flat.push(other),
            }
        }
        match flat.len() {
            0 => Formula::False,
            1 => flat.into_iter().next().unwrap(),
            _ => Formula::Or(flat),
        }
    }

    pub fn implies(a: Formula, b: Formula) -> Self {
        match (a, b) {
            (Formula::False, _) | (_, Formula::True) => Formula::True,
            (Formula::True, b) => b,
            (a, b) => Formula::Implies(Box::new(a), Box::new(b)),
        }
    }
}

impl fmt::Display for Formula {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Formula::True => write!(f, "true"),
            Formula::False => write!(f, "false"),
            Formula::Eq(a, b) => write!(f, "{a} == {b}"),
            Formula::Ne(a, b) => write!(f, "{a} != {b}"),
            Formula::Le(a, b) => write!(f, "{a} <= {b}"),
            Formula::Not(a) => write!(f, "!({a})"),
            Formula::And(xs) => {
                let s: Vec<String> = xs.iter().map(|x| x.to_string()).collect();
                write!(f, "({})", s.join(" && "))
            }
            Formula::Or(xs) => {
                let s: Vec<String> = xs.iter().map(|x| x.to_string()).collect();
                write!(f, "({})", s.join(" || "))
            }
            Formula::Implies(a, b) => write!(f, "({a} ==> {b})"),
            Formula::Forall { var, lo, hi, body } => {
                write!(f, "forall({var} in {lo}..{hi} => {body})")
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum ProofResult {
    Proved,
    Counterexample(String),
}

const MAX_TRIGGERS_PER_QUANTIFIER: usize = 16;

/// Returns `Proved` iff `assumptions ==> goal` is valid (i.e. `assumptions && !goal` is UNSAT).
pub fn prove(assumptions: &[Formula], goal: &Formula) -> ProofResult {
    let mut base_assumptions = assumptions.to_vec();
    let mut skolem_id = 0usize;
    let mut skolem_terms = Vec::new();
    prove_goal(
        &mut base_assumptions,
        goal,
        &mut skolem_id,
        &mut skolem_terms,
    )
}

fn prove_goal(
    assumptions: &mut Vec<Formula>,
    goal: &Formula,
    skolem_id: &mut usize,
    skolem_terms: &mut Vec<Term>,
) -> ProofResult {
    match goal {
        Formula::True => ProofResult::Proved,
        Formula::And(xs) => {
            for x in xs {
                let res = prove_goal(assumptions, x, skolem_id, skolem_terms);
                if matches!(res, ProofResult::Counterexample(_)) {
                    return res;
                }
            }
            ProofResult::Proved
        }
        Formula::Implies(lhs, rhs) => {
            let saved = assumptions.len();
            assumptions.push((**lhs).clone());
            let res = prove_goal(assumptions, rhs, skolem_id, skolem_terms);
            assumptions.truncate(saved);
            res
        }
        Formula::Forall { var, lo, hi, body } => {
            let id = *skolem_id;
            *skolem_id += 1;
            let sk = Term::var(format!("sk_{var}_{id}"));
            let saved_a = assumptions.len();
            let saved_s = skolem_terms.len();
            assumptions.push(Formula::Le(lo.clone(), sk.clone()));
            assumptions.push(Formula::lt(sk.clone(), hi.clone()));
            skolem_terms.push(sk.clone());
            let inst_body = subst_term_in_formula(body, var, &sk);
            let res = prove_goal(assumptions, &inst_body, skolem_id, skolem_terms);
            assumptions.truncate(saved_a);
            skolem_terms.truncate(saved_s);
            res
        }
        _ => {
            // Sound fast path: if the non-disjunctive conjunctive assumptions alone
            // already entail `goal`, avoid multiplying unrelated `Or`/`Implies`
            // (e.g. from `Vec::push` / `String::push_byte`) through DNF expansion.
            if assumptions.iter().any(has_disjunction) {
                let mut conj_core = Vec::new();
                for a in assumptions.iter() {
                    collect_conjunctive_atoms(a, &mut conj_core);
                }
                let not_goal = Formula::not(goal.clone());
                if !has_disjunction(&not_goal) && !formula_has_forall(&not_goal) {
                    conj_core.push(not_goal);
                    if matches!(is_unsat(&Formula::and(conj_core)), SatResult::Unsat) {
                        return ProofResult::Proved;
                    }
                }
            }

            let mut all = Vec::with_capacity(assumptions.len() + 1);
            all.extend(assumptions.iter().cloned());
            all.push(Formula::not(goal.clone()));
            let negated = Formula::and(all);

            match check_unsat_quantified(&negated, skolem_terms) {
                SatResult::Unsat => ProofResult::Proved,
                SatResult::Sat(model) => ProofResult::Counterexample(model),
            }
        }
    }
}

/// Checks if a set of path assumptions is contradictory (unreachable branch).
pub fn is_contradictory(assumptions: &[Formula]) -> bool {
    let conj = Formula::and(assumptions.to_vec());
    matches!(check_unsat_quantified(&conj, &[]), SatResult::Unsat)
}

fn check_unsat_quantified(formula: &Formula, skolem_terms: &[Term]) -> SatResult {
    if !formula_has_forall(formula) {
        return is_unsat(formula);
    }

    let mut select_triggers = Vec::new();
    let mut bound = BTreeSet::new();
    let mut has_zero = false;
    let mut has_one = false;
    collect_ground_triggers(
        formula,
        &mut bound,
        &mut select_triggers,
        &mut has_zero,
        &mut has_one,
    );

    let mut primary = Vec::new();
    for t in skolem_terms.iter().chain(&select_triggers) {
        if primary.len() >= MAX_TRIGGERS_PER_QUANTIFIER {
            break;
        }
        if !primary.contains(t) {
            primary.push(t.clone());
        }
    }

    let mut first_sat = None;
    if !primary.is_empty() {
        let inst = instantiate_foralls(formula, true, &primary, 0);
        match is_unsat(&inst) {
            SatResult::Unsat => return SatResult::Unsat,
            SatResult::Sat(m) => first_sat = Some(m),
        }
    }

    let mut all_triggers = primary.clone();
    if has_zero
        && all_triggers.len() < MAX_TRIGGERS_PER_QUANTIFIER
        && !all_triggers.contains(&Term::Const(0))
    {
        all_triggers.push(Term::Const(0));
    }
    if has_one
        && all_triggers.len() < MAX_TRIGGERS_PER_QUANTIFIER
        && !all_triggers.contains(&Term::Const(1))
    {
        all_triggers.push(Term::Const(1));
    }

    if all_triggers.len() > primary.len() || primary.is_empty() {
        let inst = instantiate_foralls(formula, true, &all_triggers, 0);
        is_unsat(&inst)
    } else {
        SatResult::Sat(
            first_sat.unwrap_or_else(|| "could not prove quantified formula".to_string()),
        )
    }
}

fn formula_has_forall(f: &Formula) -> bool {
    match f {
        Formula::Forall { .. } => true,
        Formula::True | Formula::False | Formula::Eq(..) | Formula::Ne(..) | Formula::Le(..) => {
            false
        }
        Formula::Not(x) => formula_has_forall(x),
        Formula::And(xs) | Formula::Or(xs) => xs.iter().any(formula_has_forall),
        Formula::Implies(a, b) => formula_has_forall(a) || formula_has_forall(b),
    }
}

fn has_disjunction(f: &Formula) -> bool {
    match f {
        Formula::True | Formula::False | Formula::Eq(..) | Formula::Ne(..) | Formula::Le(..) => {
            false
        }
        Formula::Or(..) | Formula::Implies(..) | Formula::Forall { .. } => true,
        Formula::Not(inner) => match inner.as_ref() {
            Formula::And(..) | Formula::Forall { .. } => true,
            _ => has_disjunction(inner),
        },
        Formula::And(xs) => xs.iter().any(has_disjunction),
    }
}

fn collect_conjunctive_atoms(f: &Formula, out: &mut Vec<Formula>) {
    match f {
        Formula::True => {}
        Formula::False | Formula::Eq(..) | Formula::Ne(..) | Formula::Le(..) => {
            out.push(f.clone());
        }
        Formula::And(xs) => {
            for x in xs {
                collect_conjunctive_atoms(x, out);
            }
        }
        Formula::Not(inner) => match inner.as_ref() {
            Formula::True
            | Formula::False
            | Formula::Eq(..)
            | Formula::Ne(..)
            | Formula::Le(..)
            | Formula::Not(..) => out.push(f.clone()),
            Formula::Or(xs) => {
                for x in xs {
                    collect_conjunctive_atoms(&Formula::not(x.clone()), out);
                }
            }
            Formula::Implies(a, b) => {
                collect_conjunctive_atoms(a, out);
                collect_conjunctive_atoms(&Formula::not((**b).clone()), out);
            }
            Formula::And(..) | Formula::Forall { .. } => {}
        },
        Formula::Or(..) | Formula::Implies(..) | Formula::Forall { .. } => {}
    }
}

fn collect_ground_triggers(
    f: &Formula,
    bound: &mut BTreeSet<String>,
    out: &mut Vec<Term>,
    has_zero: &mut bool,
    has_one: &mut bool,
) {
    match f {
        Formula::True | Formula::False => {}
        Formula::Eq(a, b) | Formula::Ne(a, b) | Formula::Le(a, b) => {
            collect_triggers_term(a, bound, out, has_zero, has_one);
            collect_triggers_term(b, bound, out, has_zero, has_one);
        }
        Formula::Not(x) => collect_ground_triggers(x, bound, out, has_zero, has_one),
        Formula::And(xs) | Formula::Or(xs) => {
            for x in xs {
                collect_ground_triggers(x, bound, out, has_zero, has_one);
            }
        }
        Formula::Implies(a, b) => {
            collect_ground_triggers(a, bound, out, has_zero, has_one);
            collect_ground_triggers(b, bound, out, has_zero, has_one);
        }
        Formula::Forall { var, lo, hi, body } => {
            collect_triggers_term(lo, bound, out, has_zero, has_one);
            collect_triggers_term(hi, bound, out, has_zero, has_one);
            let inserted = bound.insert(var.clone());
            collect_ground_triggers(body, bound, out, has_zero, has_one);
            if inserted {
                bound.remove(var);
            }
        }
    }
}

fn collect_triggers_term(
    t: &Term,
    bound: &mut BTreeSet<String>,
    out: &mut Vec<Term>,
    has_zero: &mut bool,
    has_one: &mut bool,
) {
    match t {
        Term::Const(0) => *has_zero = true,
        Term::Const(1) => *has_one = true,
        Term::Const(_) | Term::Var(_) => {}
        Term::Add(a, b) | Term::Sub(a, b) | Term::Mul(a, b) | Term::Div(a, b) | Term::Rem(a, b) => {
            collect_triggers_term(a, bound, out, has_zero, has_one);
            collect_triggers_term(b, bound, out, has_zero, has_one);
        }
        Term::Neg(a) => collect_triggers_term(a, bound, out, has_zero, has_one),
        Term::Select(arr, idx) => {
            collect_triggers_term(arr, bound, out, has_zero, has_one);
            collect_triggers_term(idx, bound, out, has_zero, has_one);
            if !term_mentions_any(idx, bound) && !out.contains(idx.as_ref()) {
                out.push((**idx).clone());
            }
        }
        Term::Store(arr, idx, val) => {
            collect_triggers_term(arr, bound, out, has_zero, has_one);
            collect_triggers_term(idx, bound, out, has_zero, has_one);
            collect_triggers_term(val, bound, out, has_zero, has_one);
        }
        Term::Ite(c, a, b) => {
            collect_ground_triggers(c, bound, out, has_zero, has_one);
            collect_triggers_term(a, bound, out, has_zero, has_one);
            collect_triggers_term(b, bound, out, has_zero, has_one);
        }
        Term::Uninterp(_, args) => {
            for a in args {
                collect_triggers_term(a, bound, out, has_zero, has_one);
            }
        }
    }
}

fn term_mentions_any(t: &Term, vars: &BTreeSet<String>) -> bool {
    if vars.is_empty() {
        return false;
    }
    match t {
        Term::Const(_) => false,
        Term::Var(v) => vars.contains(v),
        Term::Add(a, b)
        | Term::Sub(a, b)
        | Term::Mul(a, b)
        | Term::Div(a, b)
        | Term::Rem(a, b)
        | Term::Select(a, b) => term_mentions_any(a, vars) || term_mentions_any(b, vars),
        Term::Neg(a) => term_mentions_any(a, vars),
        Term::Store(a, i, v) => {
            term_mentions_any(a, vars) || term_mentions_any(i, vars) || term_mentions_any(v, vars)
        }
        Term::Ite(c, a, b) => {
            formula_mentions_any(c, vars)
                || term_mentions_any(a, vars)
                || term_mentions_any(b, vars)
        }
        Term::Uninterp(_, args) => args.iter().any(|a| term_mentions_any(a, vars)),
    }
}

fn formula_mentions_any(f: &Formula, vars: &BTreeSet<String>) -> bool {
    match f {
        Formula::True | Formula::False => false,
        Formula::Eq(a, b) | Formula::Ne(a, b) | Formula::Le(a, b) => {
            term_mentions_any(a, vars) || term_mentions_any(b, vars)
        }
        Formula::Not(x) => formula_mentions_any(x, vars),
        Formula::And(xs) | Formula::Or(xs) => xs.iter().any(|x| formula_mentions_any(x, vars)),
        Formula::Implies(a, b) => formula_mentions_any(a, vars) || formula_mentions_any(b, vars),
        Formula::Forall { var, lo, hi, body } => {
            if term_mentions_any(lo, vars) || term_mentions_any(hi, vars) {
                return true;
            }
            if vars.contains(var) {
                let mut inner = vars.clone();
                inner.remove(var);
                formula_mentions_any(body, &inner)
            } else {
                formula_mentions_any(body, vars)
            }
        }
    }
}

fn instantiate_foralls(
    f: &Formula,
    positive: bool,
    triggers: &[Term],
    nest_depth: usize,
) -> Formula {
    match f {
        Formula::True | Formula::False | Formula::Eq(..) | Formula::Ne(..) | Formula::Le(..) => {
            f.clone()
        }
        Formula::Not(inner) => {
            Formula::not(instantiate_foralls(inner, !positive, triggers, nest_depth))
        }
        Formula::And(xs) => Formula::and(
            xs.iter()
                .map(|x| instantiate_foralls(x, positive, triggers, nest_depth))
                .collect(),
        ),
        Formula::Or(xs) => Formula::or(
            xs.iter()
                .map(|x| instantiate_foralls(x, positive, triggers, nest_depth))
                .collect(),
        ),
        Formula::Implies(a, b) => Formula::implies(
            instantiate_foralls(a, !positive, triggers, nest_depth),
            instantiate_foralls(b, positive, triggers, nest_depth),
        ),
        Formula::Forall { var, lo, hi, body } => {
            if !positive {
                // Negated `Forall` in an unexpected polarity: weaken so `Not(Forall)` -> `True`.
                return Formula::False;
            }
            if triggers.is_empty() || nest_depth >= 2 {
                return Formula::True;
            }
            let cap = if nest_depth == 0 {
                MAX_TRIGGERS_PER_QUANTIFIER
            } else {
                4
            };
            let mut instances = Vec::new();
            for t in triggers.iter().take(cap) {
                let guard = Formula::and(vec![
                    Formula::Le(lo.clone(), t.clone()),
                    Formula::lt(t.clone(), hi.clone()),
                ]);
                let inst_body = subst_term_in_formula(body, var, t);
                let inst_body = instantiate_foralls(&inst_body, true, triggers, nest_depth + 1);
                instances.push(Formula::implies(guard, inst_body));
            }
            Formula::and(instances)
        }
    }
}

fn subst_term_in_formula(f: &Formula, var: &str, repl: &Term) -> Formula {
    replace_term_in_formula(f, &Term::Var(var.to_string()), repl)
}

enum SatResult {
    Unsat,
    Sat(String),
}

const MAX_BRANCHES: usize = 256;

fn is_unsat(formula: &Formula) -> SatResult {
    let nnf = to_nnf(formula);
    let mut branches: Vec<Vec<Atom>> = vec![Vec::new()];
    if !collect_dnf(&nnf, &mut branches) {
        return SatResult::Sat("formula exceeded case-split budget (unknown)".to_string());
    }

    let mut fresh_counter = 0usize;
    for branch in branches {
        match check_conjunction(&branch, &mut fresh_counter) {
            SatResult::Unsat => continue,
            SatResult::Sat(model) => return SatResult::Sat(model),
        }
    }
    SatResult::Unsat
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Atom {
    Eq(Term, Term),
    Ne(Term, Term),
    Le(Term, Term),
}

fn to_nnf(f: &Formula) -> Formula {
    match f {
        Formula::True | Formula::False => f.clone(),
        Formula::Eq(Term::Const(a), Term::Const(b)) => {
            if a == b {
                Formula::True
            } else {
                Formula::False
            }
        }
        Formula::Eq(a, b) if a == b => Formula::True,
        Formula::Ne(Term::Const(a), Term::Const(b)) => {
            if a != b {
                Formula::True
            } else {
                Formula::False
            }
        }
        Formula::Ne(a, b) if a == b => Formula::False,
        Formula::Le(Term::Const(a), Term::Const(b)) => {
            if a <= b {
                Formula::True
            } else {
                Formula::False
            }
        }
        Formula::Le(a, b) if a == b => Formula::True,
        Formula::Eq(..) | Formula::Ne(..) | Formula::Le(..) => f.clone(),
        // Any remaining uninstantiated `Forall` in positive position safely weakens to `True`.
        Formula::Forall { .. } => Formula::True,
        Formula::Implies(a, b) => {
            Formula::or(vec![to_nnf(&Formula::not((**a).clone())), to_nnf(b)])
        }
        Formula::And(xs) => Formula::and(xs.iter().map(to_nnf).collect()),
        Formula::Or(xs) => Formula::or(xs.iter().map(to_nnf).collect()),
        Formula::Not(inner) => match inner.as_ref() {
            Formula::True => Formula::False,
            Formula::False => Formula::True,
            Formula::Not(x) => to_nnf(x),
            Formula::Eq(a, b) => to_nnf(&Formula::Ne(a.clone(), b.clone())),
            Formula::Ne(a, b) => to_nnf(&Formula::Eq(a.clone(), b.clone())),
            Formula::Le(a, b) => to_nnf(&Formula::lt(b.clone(), a.clone())),
            Formula::And(xs) => Formula::or(
                xs.iter()
                    .map(|x| to_nnf(&Formula::not(x.clone())))
                    .collect(),
            ),
            Formula::Or(xs) => Formula::and(
                xs.iter()
                    .map(|x| to_nnf(&Formula::not(x.clone())))
                    .collect(),
            ),
            Formula::Implies(a, b) => {
                Formula::and(vec![to_nnf(a), to_nnf(&Formula::not((**b).clone()))])
            }
            // Negated `Forall` in an unexpected position: conservatively weaken so proof fails safely.
            Formula::Forall { .. } => Formula::True,
        },
    }
}

fn push_atom_pruned(br: &mut Vec<Atom>, atom: Atom) -> bool {
    match &atom {
        Atom::Eq(a, b) => {
            if a == b {
                return true;
            }
            if br.iter().any(
                |x| matches!(x, Atom::Ne(x1, x2) if (x1 == a && x2 == b) || (x1 == b && x2 == a)),
            ) {
                return false;
            }
        }
        Atom::Ne(a, b) => {
            if a == b {
                return false;
            }
            if br.iter().any(
                |x| matches!(x, Atom::Eq(x1, x2) if (x1 == a && x2 == b) || (x1 == b && x2 == a)),
            ) {
                return false;
            }
        }
        Atom::Le(a, b) => {
            if a == b {
                return true;
            }
            let neg_lhs = Term::add(b.clone(), Term::Const(1));
            for x in br.iter() {
                if let Atom::Le(x1, x2) = x
                    && ((x1 == &neg_lhs && x2 == a)
                        || (x1 == b && a == &Term::add(x2.clone(), Term::Const(1))))
                {
                    return false;
                }
            }
        }
    }
    if !br.contains(&atom) {
        br.push(atom);
    }
    true
}

fn collect_dnf(f: &Formula, branches: &mut Vec<Vec<Atom>>) -> bool {
    if branches.len() > MAX_BRANCHES {
        return false;
    }
    match f {
        Formula::True | Formula::Forall { .. } => true,
        Formula::False => {
            branches.clear();
            true
        }
        Formula::Eq(a, b) => {
            branches.retain_mut(|br| push_atom_pruned(br, Atom::Eq(a.clone(), b.clone())));
            true
        }
        Formula::Ne(a, b) => {
            branches.retain_mut(|br| push_atom_pruned(br, Atom::Ne(a.clone(), b.clone())));
            true
        }
        Formula::Le(a, b) => {
            branches.retain_mut(|br| push_atom_pruned(br, Atom::Le(a.clone(), b.clone())));
            true
        }
        Formula::And(xs) => {
            for x in xs {
                if !collect_dnf(x, branches) {
                    return false;
                }
                if branches.is_empty() {
                    return true;
                }
            }
            true
        }
        Formula::Or(xs) => {
            let base = std::mem::take(branches);
            let mut combined = Vec::new();
            for x in xs {
                let mut sub = base.clone();
                if !collect_dnf(x, &mut sub) {
                    return false;
                }
                combined.extend(sub);
                if combined.len() > MAX_BRANCHES {
                    return false;
                }
            }
            *branches = combined;
            true
        }
        Formula::Not(_) | Formula::Implies(..) => unreachable!("NNF should eliminate Not/Implies"),
    }
}

/// Linear expression: `constant + sum(coeff * var)`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LinExpr {
    constant: i128,
    coeffs: BTreeMap<String, i128>,
}

impl LinExpr {
    fn constant(c: i128) -> Self {
        Self {
            constant: c,
            coeffs: BTreeMap::new(),
        }
    }

    fn var(name: String) -> Self {
        let mut coeffs = BTreeMap::new();
        coeffs.insert(name, 1);
        Self {
            constant: 0,
            coeffs,
        }
    }

    fn add(&self, other: &Self) -> Self {
        let mut coeffs = self.coeffs.clone();
        for (k, &v) in &other.coeffs {
            let entry = coeffs.entry(k.clone()).or_insert(0);
            *entry = entry.saturating_add(v);
            if *entry == 0 {
                coeffs.remove(k);
            }
        }
        Self {
            constant: self.constant.saturating_add(other.constant),
            coeffs,
        }
    }

    fn sub(&self, other: &Self) -> Self {
        let mut coeffs = self.coeffs.clone();
        for (k, &v) in &other.coeffs {
            let entry = coeffs.entry(k.clone()).or_insert(0);
            *entry = entry.saturating_sub(v);
            if *entry == 0 {
                coeffs.remove(k);
            }
        }
        Self {
            constant: self.constant.saturating_sub(other.constant),
            coeffs,
        }
    }

    fn scale(&self, factor: i128) -> Self {
        if factor == 0 {
            return Self::constant(0);
        }
        let coeffs = self
            .coeffs
            .iter()
            .map(|(k, &v)| (k.clone(), v.saturating_mul(factor)))
            .collect();
        Self {
            constant: self.constant.saturating_mul(factor),
            coeffs,
        }
    }

    fn substitute(&mut self, var: &str, replacement: &LinExpr) {
        if let Some(c) = self.coeffs.remove(var) {
            let scaled = replacement.scale(c);
            let combined = self.add(&scaled);
            *self = combined;
        }
    }
}

/// Linear integer inequality: `sum(coeff * var) <= bound`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct LinIneq {
    coeffs: BTreeMap<String, i128>,
    bound: i128,
}

impl LinIneq {
    /// Constructs `expr <= 0` normalized by GCD with integer floor tightening.
    fn from_le_zero(expr: &LinExpr) -> Self {
        let mut coeffs = expr.coeffs.clone();
        let mut bound = expr.constant.saturating_neg();

        let mut g = 0i128;
        for &c in coeffs.values() {
            g = gcd(g, c.unsigned_abs() as i128);
        }
        if g > 1 {
            for v in coeffs.values_mut() {
                *v /= g;
            }
            bound = div_floor(bound, g);
        }
        Self { coeffs, bound }
    }

    fn is_contradiction(&self) -> bool {
        self.coeffs.is_empty() && self.bound < 0
    }

    fn is_tautology(&self) -> bool {
        self.coeffs.is_empty() && self.bound >= 0
    }
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.abs()
}

fn div_floor(a: i128, b: i128) -> i128 {
    debug_assert!(b > 0);
    let q = a / b;
    let r = a % b;
    if r < 0 { q - 1 } else { q }
}

fn div_ceil(a: i128, b: i128) -> i128 {
    debug_assert!(b > 0);
    let q = a / b;
    let r = a % b;
    if r > 0 { q + 1 } else { q }
}

/// Aux non-linear / array term records so we can add exact arithmetic & array axioms.
#[derive(Debug, Clone)]
enum NonLinearAtom {
    Div {
        res: LinExpr,
        num: LinExpr,
        den: LinExpr,
    },
    Rem {
        res: LinExpr,
        num: LinExpr,
        den: LinExpr,
    },
    Mul {
        res: LinExpr,
        lhs: LinExpr,
        rhs: LinExpr,
    },
    Select {
        res: LinExpr,
        arr: Term,
        idx: LinExpr,
    },
}

struct PendingSplit {
    target_term: Term,
    fresh_var: String,
    cond1: Formula,
    val1: Term,
    cond2: Formula,
    val2: Term,
}

struct Linearizer<'a> {
    next_fresh: &'a mut usize,
    nonlinear: Vec<NonLinearAtom>,
    /// Cache structurally identical non-linear terms to the same atom variable (congruence).
    term_cache: HashMap<Term, String>,
    /// Deterministic case-splits needed for `Ite` or `Select(Store(...))`.
    pending_splits: Vec<PendingSplit>,
}

impl<'a> Linearizer<'a> {
    fn new(next_fresh: &'a mut usize) -> Self {
        Self {
            next_fresh,
            nonlinear: Vec::new(),
            term_cache: HashMap::new(),
            pending_splits: Vec::new(),
        }
    }

    fn fresh(&mut self, prefix: &str) -> String {
        let id = *self.next_fresh;
        *self.next_fresh += 1;
        format!("__{prefix}_{id}")
    }

    fn linearize(&mut self, term: &Term) -> LinExpr {
        match term {
            Term::Const(c) => LinExpr::constant(*c),
            Term::Var(v) => LinExpr::var(v.clone()),
            Term::Add(a, b) => {
                let la = self.linearize(a);
                let lb = self.linearize(b);
                la.add(&lb)
            }
            Term::Sub(a, b) => {
                let la = self.linearize(a);
                let lb = self.linearize(b);
                la.sub(&lb)
            }
            Term::Neg(a) => self.linearize(a).scale(-1),
            Term::Mul(a, b) => {
                let la = self.linearize(a);
                let lb = self.linearize(b);
                if la.coeffs.is_empty() {
                    return lb.scale(la.constant);
                }
                if lb.coeffs.is_empty() {
                    return la.scale(lb.constant);
                }
                let v = self.intern_term(term, "mul");
                self.nonlinear.push(NonLinearAtom::Mul {
                    res: LinExpr::var(v.clone()),
                    lhs: la,
                    rhs: lb,
                });
                LinExpr::var(v)
            }
            Term::Div(a, b) => {
                let la = self.linearize(a);
                let lb = self.linearize(b);
                if la.coeffs.is_empty()
                    && lb.coeffs.is_empty()
                    && lb.constant != 0
                    && let Some(q) = la.constant.checked_div(lb.constant)
                {
                    return LinExpr::constant(q);
                }
                if lb.coeffs.is_empty() && lb.constant == 1 {
                    return la;
                }
                let v = self.intern_term(term, "div");
                self.nonlinear.push(NonLinearAtom::Div {
                    res: LinExpr::var(v.clone()),
                    num: la,
                    den: lb,
                });
                LinExpr::var(v)
            }
            Term::Rem(a, b) => {
                let la = self.linearize(a);
                let lb = self.linearize(b);
                if la.coeffs.is_empty()
                    && lb.coeffs.is_empty()
                    && lb.constant != 0
                    && let Some(r) = la.constant.checked_rem(lb.constant)
                {
                    return LinExpr::constant(r);
                }
                if lb.coeffs.is_empty() && lb.constant == 1 {
                    return LinExpr::constant(0);
                }
                let v = self.intern_term(term, "rem");
                self.nonlinear.push(NonLinearAtom::Rem {
                    res: LinExpr::var(v.clone()),
                    num: la,
                    den: lb,
                });
                LinExpr::var(v)
            }
            Term::Select(arr, idx) => {
                // McCarthy Select-over-Store axiom
                if let Term::Store(base_arr, store_idx, store_val) = arr.as_ref() {
                    if store_idx == idx {
                        return self.linearize(store_val);
                    }
                    let is_new = !self.term_cache.contains_key(term);
                    let v = self.intern_term(term, "sel_st");
                    if is_new {
                        self.pending_splits.push(PendingSplit {
                            target_term: term.clone(),
                            fresh_var: v.clone(),
                            cond1: Formula::Eq((**store_idx).clone(), (**idx).clone()),
                            val1: (**store_val).clone(),
                            cond2: Formula::Ne((**store_idx).clone(), (**idx).clone()),
                            val2: Term::Select(base_arr.clone(), idx.clone()),
                        });
                    }
                    return LinExpr::var(v);
                }
                // Select over Ite (e.g. array updated inside an `if` / desugared `for` loop)
                if let Term::Ite(cond, arr1, arr2) = arr.as_ref() {
                    if matches!(cond.as_ref(), Formula::True) {
                        return self.linearize(&Term::Select(arr1.clone(), idx.clone()));
                    }
                    if matches!(cond.as_ref(), Formula::False) {
                        return self.linearize(&Term::Select(arr2.clone(), idx.clone()));
                    }
                    let is_new = !self.term_cache.contains_key(term);
                    let v = self.intern_term(term, "sel_ite");
                    if is_new {
                        self.pending_splits.push(PendingSplit {
                            target_term: term.clone(),
                            fresh_var: v.clone(),
                            cond1: (**cond).clone(),
                            val1: Term::Select(arr1.clone(), idx.clone()),
                            cond2: Formula::not((**cond).clone()),
                            val2: Term::Select(arr2.clone(), idx.clone()),
                        });
                    }
                    return LinExpr::var(v);
                }
                let lidx = self.linearize(idx);
                let v = self.intern_term(term, "sel");
                self.nonlinear.push(NonLinearAtom::Select {
                    res: LinExpr::var(v.clone()),
                    arr: (**arr).clone(),
                    idx: lidx,
                });
                LinExpr::var(v)
            }
            Term::Ite(cond, t, e) => {
                let is_new = !self.term_cache.contains_key(term);
                let v = self.intern_term(term, "ite");
                if is_new {
                    self.pending_splits.push(PendingSplit {
                        target_term: term.clone(),
                        fresh_var: v.clone(),
                        cond1: (**cond).clone(),
                        val1: (**t).clone(),
                        cond2: Formula::not((**cond).clone()),
                        val2: (**e).clone(),
                    });
                }
                LinExpr::var(v)
            }
            Term::Store(..) | Term::Uninterp(..) => {
                let v = self.intern_term(term, "uf");
                LinExpr::var(v)
            }
        }
    }

    fn intern_term(&mut self, term: &Term, prefix: &str) -> String {
        if let Some(existing) = self.term_cache.get(term) {
            return existing.clone();
        }
        let v = self.fresh(prefix);
        self.term_cache.insert(term.clone(), v.clone());
        v
    }
}

fn check_conjunction(atoms: &[Atom], fresh_counter: &mut usize) -> SatResult {
    check_conjunction_depth(atoms, 0, fresh_counter)
}

fn check_conjunction_depth(atoms: &[Atom], depth: usize, fresh_counter: &mut usize) -> SatResult {
    if depth > 6 {
        return SatResult::Sat("case-split depth limit reached".to_string());
    }

    let mut lin = Linearizer::new(fresh_counter);
    let mut eqs: Vec<LinExpr> = Vec::new();
    let mut ineqs: Vec<LinIneq> = Vec::new();
    let mut neqs: Vec<LinExpr> = Vec::new();

    for atom in atoms {
        match atom {
            Atom::Eq(a, b) => {
                let la = lin.linearize(a);
                let lb = lin.linearize(b);
                eqs.push(la.sub(&lb));
            }
            Atom::Ne(a, b) => {
                let la = lin.linearize(a);
                let lb = lin.linearize(b);
                neqs.push(la.sub(&lb));
            }
            Atom::Le(a, b) => {
                let la = lin.linearize(a);
                let lb = lin.linearize(b);
                ineqs.push(LinIneq::from_le_zero(&la.sub(&lb)));
            }
        }
    }

    let split_opt = lin.pending_splits.into_iter().next();
    let nonlinear = lin.nonlinear;

    // If `Ite` or `Select(Store(...))` introduced splits, case-split the first one deterministically.
    if let Some(split) = split_opt {
        let base_formulas: Vec<Formula> = atoms
            .iter()
            .map(|a| match a {
                Atom::Eq(x, y) => Formula::Eq(x.clone(), y.clone()),
                Atom::Ne(x, y) => Formula::Ne(x.clone(), y.clone()),
                Atom::Le(x, y) => Formula::Le(x.clone(), y.clone()),
            })
            .map(|f| {
                replace_term_in_formula(&f, &split.target_term, &Term::var(split.fresh_var.clone()))
            })
            .collect();

        let mut br1 = base_formulas.clone();
        br1.push(split.cond1);
        br1.push(Formula::Eq(Term::var(split.fresh_var.clone()), split.val1));

        let mut br2 = base_formulas;
        br2.push(split.cond2);
        br2.push(Formula::Eq(Term::var(split.fresh_var), split.val2));

        let r1 = check_formula_sub(&Formula::and(br1), depth + 1, fresh_counter);
        if let SatResult::Sat(m) = r1 {
            return SatResult::Sat(m);
        }
        return check_formula_sub(&Formula::and(br2), depth + 1, fresh_counter);
    }

    solve_linear_system(eqs, ineqs, neqs, nonlinear, depth)
}

fn check_formula_sub(f: &Formula, depth: usize, fresh_counter: &mut usize) -> SatResult {
    let nnf = to_nnf(f);
    let mut branches = vec![Vec::new()];
    if !collect_dnf(&nnf, &mut branches) {
        return SatResult::Sat("sub-branch split budget exceeded".to_string());
    }
    for br in branches {
        if let SatResult::Sat(m) = check_conjunction_depth(&br, depth, fresh_counter) {
            return SatResult::Sat(m);
        }
    }
    SatResult::Unsat
}

fn replace_term_in_formula(f: &Formula, target: &Term, repl: &Term) -> Formula {
    match f {
        Formula::True | Formula::False => f.clone(),
        Formula::Eq(a, b) => {
            Formula::Eq(replace_term(a, target, repl), replace_term(b, target, repl))
        }
        Formula::Ne(a, b) => {
            Formula::Ne(replace_term(a, target, repl), replace_term(b, target, repl))
        }
        Formula::Le(a, b) => {
            Formula::Le(replace_term(a, target, repl), replace_term(b, target, repl))
        }
        Formula::Not(x) => Formula::Not(Box::new(replace_term_in_formula(x, target, repl))),
        Formula::And(xs) => Formula::And(
            xs.iter()
                .map(|x| replace_term_in_formula(x, target, repl))
                .collect(),
        ),
        Formula::Or(xs) => Formula::Or(
            xs.iter()
                .map(|x| replace_term_in_formula(x, target, repl))
                .collect(),
        ),
        Formula::Implies(a, b) => Formula::Implies(
            Box::new(replace_term_in_formula(a, target, repl)),
            Box::new(replace_term_in_formula(b, target, repl)),
        ),
        Formula::Forall { var, lo, hi, body } => {
            let new_lo = replace_term(lo, target, repl);
            let new_hi = replace_term(hi, target, repl);
            let mut shadowed = BTreeSet::new();
            shadowed.insert(var.clone());
            let new_body = if term_mentions_any(target, &shadowed) {
                (**body).clone()
            } else {
                replace_term_in_formula(body, target, repl)
            };
            Formula::Forall {
                var: var.clone(),
                lo: new_lo,
                hi: new_hi,
                body: Box::new(new_body),
            }
        }
    }
}

fn replace_term(t: &Term, target: &Term, repl: &Term) -> Term {
    if t == target {
        return repl.clone();
    }
    match t {
        Term::Const(_) | Term::Var(_) => t.clone(),
        Term::Add(a, b) => Term::add(replace_term(a, target, repl), replace_term(b, target, repl)),
        Term::Sub(a, b) => Term::sub(replace_term(a, target, repl), replace_term(b, target, repl)),
        Term::Neg(a) => Term::neg(replace_term(a, target, repl)),
        Term::Mul(a, b) => Term::mul(replace_term(a, target, repl), replace_term(b, target, repl)),
        Term::Div(a, b) => Term::div(replace_term(a, target, repl), replace_term(b, target, repl)),
        Term::Rem(a, b) => Term::rem(replace_term(a, target, repl), replace_term(b, target, repl)),
        Term::Select(a, i) => Term::Select(
            Box::new(replace_term(a, target, repl)),
            Box::new(replace_term(i, target, repl)),
        ),
        Term::Store(a, i, v) => Term::Store(
            Box::new(replace_term(a, target, repl)),
            Box::new(replace_term(i, target, repl)),
            Box::new(replace_term(v, target, repl)),
        ),
        Term::Ite(c, a, b) => Term::Ite(
            Box::new(replace_term_in_formula(c, target, repl)),
            Box::new(replace_term(a, target, repl)),
            Box::new(replace_term(b, target, repl)),
        ),
        Term::Uninterp(n, args) => Term::Uninterp(
            n.clone(),
            args.iter().map(|x| replace_term(x, target, repl)).collect(),
        ),
    }
}

fn solve_linear_system(
    mut eqs: Vec<LinExpr>,
    mut ineqs: Vec<LinIneq>,
    mut neqs: Vec<LinExpr>,
    mut nonlinear: Vec<NonLinearAtom>,
    depth: usize,
) -> SatResult {
    // Track substitutions so we can report meaningful variable values in counterexamples.
    let mut substs: Vec<(String, LinExpr)> = Vec::new();

    // Step 1: Gaussian-like unit equality elimination
    loop {
        let mut eliminated = false;
        let mut idx = 0;
        while idx < eqs.len() {
            let expr = &eqs[idx];
            if expr.coeffs.is_empty() {
                if expr.constant != 0 {
                    return SatResult::Unsat;
                }
                eqs.swap_remove(idx);
                continue;
            }
            // Prefer eliminating a unit variable (coeff == 1 or -1)
            let unit_var = expr
                .coeffs
                .iter()
                .find(|&(_, &c)| c == 1 || c == -1)
                .map(|(k, &c)| (k.clone(), c));
            if let Some((var, coeff)) = unit_var {
                let mut rhs = eqs.swap_remove(idx);
                rhs.coeffs.remove(&var);
                if coeff == 1 {
                    rhs = rhs.scale(-1);
                }
                for e in &mut eqs {
                    e.substitute(&var, &rhs);
                }
                for iq in &mut ineqs {
                    if let Some(c) = iq.coeffs.remove(&var) {
                        let mut tmp = LinExpr {
                            constant: iq.bound.saturating_neg(),
                            coeffs: iq.coeffs.clone(),
                        };
                        tmp = tmp.add(&rhs.scale(c));
                        *iq = LinIneq::from_le_zero(&tmp);
                    }
                }
                for ne in &mut neqs {
                    ne.substitute(&var, &rhs);
                }
                for nl in &mut nonlinear {
                    substitute_nonlinear(nl, &var, &rhs);
                }
                substs.push((var, rhs));
                eliminated = true;
                break;
            }
            idx += 1;
        }
        if !eliminated {
            break;
        }
    }

    // Remaining non-unit equalities `e == 0` become `e <= 0 && -e <= 0`
    for e in eqs {
        ineqs.push(LinIneq::from_le_zero(&e));
        ineqs.push(LinIneq::from_le_zero(&e.scale(-1)));
    }

    // Check trivial `0 != 0` contradictions
    for ne in &neqs {
        if ne.coeffs.is_empty() && ne.constant == 0 {
            return SatResult::Unsat;
        }
    }

    // Step 2: Congruence on array Select(arr, idx1) vs Select(arr, idx2) when idx1 == idx2
    let selects: Vec<(LinExpr, Term, LinExpr)> = nonlinear
        .iter()
        .filter_map(|nl| match nl {
            NonLinearAtom::Select { res, arr, idx } => {
                Some((res.clone(), arr.clone(), idx.clone()))
            }
            _ => None,
        })
        .collect();
    for i in 0..selects.len() {
        for j in (i + 1)..selects.len() {
            if selects[i].1 == selects[j].1 && selects[i].2 == selects[j].2 {
                let diff = selects[i].0.sub(&selects[j].0);
                ineqs.push(LinIneq::from_le_zero(&diff));
                ineqs.push(LinIneq::from_le_zero(&diff.scale(-1)));
            }
        }
    }

    // Step 3: Interval bound tightening + non-linear arithmetic axiom saturation
    let mut bounds: BTreeMap<String, (Option<i128>, Option<i128>)> = BTreeMap::new();
    for _round in 0..4 {
        if !tighten_bounds(&ineqs, &mut bounds) {
            return SatResult::Unsat;
        }
        let before = ineqs.len();
        saturate_nonlinear_axioms(&nonlinear, &bounds, &mut ineqs);
        if ineqs.iter().any(LinIneq::is_contradiction) {
            return SatResult::Unsat;
        }
        if ineqs.len() == before {
            break;
        }
    }

    if !tighten_bounds(&ineqs, &mut bounds) {
        return SatResult::Unsat;
    }

    // Deduplicate and drop tautologies
    let mut uniq = BTreeSet::new();
    for iq in ineqs {
        if iq.is_contradiction() {
            return SatResult::Unsat;
        }
        if !iq.is_tautology() {
            uniq.insert(iq);
        }
    }
    let ineqs: Vec<LinIneq> = uniq.into_iter().collect();

    // Step 4: Fourier-Motzkin integer elimination on inequalities
    if fourier_motzkin_unsat(&ineqs) {
        return SatResult::Unsat;
    }

    // Step 5: Check disequalities `ne != 0` against the inequality system.
    // A disequality `e != 0` is violated iff both `e <= -1` and `e >= 1` are UNSAT,
    // which means the system forces `e == 0`!
    for ne in &neqs {
        if ne.coeffs.is_empty() {
            if ne.constant == 0 {
                return SatResult::Unsat;
            }
            continue;
        }
        let mut lt_sys = ineqs.clone();
        lt_sys.push(LinIneq::from_le_zero(&ne.add(&LinExpr::constant(1)))); // e + 1 <= 0
        let mut gt_sys = ineqs.clone();
        gt_sys.push(LinIneq::from_le_zero(
            &ne.scale(-1).add(&LinExpr::constant(1)),
        )); // -e + 1 <= 0
        if fourier_motzkin_unsat(&lt_sys) && fourier_motzkin_unsat(&gt_sys) {
            return SatResult::Unsat;
        }
    }

    // Also try splitting a small number of disequalities when needed (e.g., `x != 0 && x >= 0 ==> x >= 1`)
    if depth < 3 {
        for (i, ne) in neqs.iter().enumerate() {
            if ne.coeffs.len() <= 2 {
                let mut lt_sys = ineqs.clone();
                lt_sys.push(LinIneq::from_le_zero(&ne.add(&LinExpr::constant(1))));
                let mut gt_sys = ineqs.clone();
                gt_sys.push(LinIneq::from_le_zero(
                    &ne.scale(-1).add(&LinExpr::constant(1)),
                ));
                let mut rest_neqs = neqs.clone();
                rest_neqs.remove(i);
                let r1 = solve_linear_system(
                    Vec::new(),
                    lt_sys,
                    rest_neqs.clone(),
                    nonlinear.clone(),
                    depth + 1,
                );
                if matches!(r1, SatResult::Unsat) {
                    let r2 = solve_linear_system(
                        Vec::new(),
                        gt_sys,
                        rest_neqs,
                        nonlinear.clone(),
                        depth + 1,
                    );
                    if matches!(r2, SatResult::Unsat) {
                        return SatResult::Unsat;
                    }
                }
                break;
            }
        }
    }

    // Construct a readable counterexample summary from bounds and substitutions
    SatResult::Sat(format_counterexample(&bounds, &substs))
}

fn substitute_nonlinear(nl: &mut NonLinearAtom, var: &str, rhs: &LinExpr) {
    match nl {
        NonLinearAtom::Div { res, num, den } | NonLinearAtom::Rem { res, num, den } => {
            res.substitute(var, rhs);
            num.substitute(var, rhs);
            den.substitute(var, rhs);
        }
        NonLinearAtom::Mul { res, lhs, rhs: r } => {
            res.substitute(var, rhs);
            lhs.substitute(var, rhs);
            r.substitute(var, rhs);
        }
        NonLinearAtom::Select { res, idx, .. } => {
            res.substitute(var, rhs);
            idx.substitute(var, rhs);
        }
    }
}

fn eval_expr_bounds(
    expr: &LinExpr,
    bounds: &BTreeMap<String, (Option<i128>, Option<i128>)>,
) -> (Option<i128>, Option<i128>) {
    let mut lo = Some(expr.constant);
    let mut hi = Some(expr.constant);
    for (v, &c) in &expr.coeffs {
        let (vlo, vhi) = bounds.get(v).copied().unwrap_or((None, None));
        if c > 0 {
            lo = lo
                .zip(vlo)
                .map(|(a, b)| a.saturating_add(c.saturating_mul(b)));
            hi = hi
                .zip(vhi)
                .map(|(a, b)| a.saturating_add(c.saturating_mul(b)));
        } else {
            lo = lo
                .zip(vhi)
                .map(|(a, b)| a.saturating_add(c.saturating_mul(b)));
            hi = hi
                .zip(vlo)
                .map(|(a, b)| a.saturating_add(c.saturating_mul(b)));
        }
    }
    (lo, hi)
}

fn tighten_bounds(
    ineqs: &[LinIneq],
    bounds: &mut BTreeMap<String, (Option<i128>, Option<i128>)>,
) -> bool {
    for _iter in 0..12 {
        let mut changed = false;
        for iq in ineqs {
            if iq.is_contradiction() {
                return false;
            }
            // Single-variable bound: c * v <= b
            if iq.coeffs.len() == 1 {
                let (v, &c) = iq.coeffs.iter().next().unwrap();
                let entry = bounds.entry(v.clone()).or_insert((None, None));
                if c > 0 {
                    let new_hi = div_floor(iq.bound, c);
                    if entry.1.is_none_or(|old| new_hi < old) {
                        entry.1 = Some(new_hi);
                        changed = true;
                    }
                } else {
                    let new_lo = div_ceil(-iq.bound, -c);
                    if entry.0.is_none_or(|old| new_lo > old) {
                        entry.0 = Some(new_lo);
                        changed = true;
                    }
                }
                if let (Some(l), Some(h)) = *entry
                    && l > h
                {
                    return false;
                }
                continue;
            }

            // Multi-variable bound propagation: for each variable v in iq, bound v using others
            for (v, &c) in &iq.coeffs {
                let mut min_others = Some(0i128);
                for (ov, &oc) in &iq.coeffs {
                    if ov == v {
                        continue;
                    }
                    let (olo, ohi) = bounds.get(ov).copied().unwrap_or((None, None));
                    let term_min = if oc > 0 {
                        olo.map(|x| oc.saturating_mul(x))
                    } else {
                        ohi.map(|x| oc.saturating_mul(x))
                    };
                    min_others = min_others.zip(term_min).map(|(a, b)| a.saturating_add(b));
                    if min_others.is_none() {
                        break;
                    }
                }
                if let Some(mo) = min_others {
                    let rem_bound = iq.bound.saturating_sub(mo);
                    let entry = bounds.entry(v.clone()).or_insert((None, None));
                    if c > 0 {
                        let new_hi = div_floor(rem_bound, c);
                        if entry.1.is_none_or(|old| new_hi < old) {
                            entry.1 = Some(new_hi);
                            changed = true;
                        }
                    } else {
                        let new_lo = div_ceil(-rem_bound, -c);
                        if entry.0.is_none_or(|old| new_lo > old) {
                            entry.0 = Some(new_lo);
                            changed = true;
                        }
                    }
                    if let (Some(l), Some(h)) = *entry
                        && l > h
                    {
                        return false;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    true
}

fn implied_ge(ineqs: &[LinIneq], expr: &LinExpr, k: i128) -> bool {
    // `expr >= k` is implied iff `expr <= k - 1` (i.e. `expr - (k - 1) <= 0`) is UNSAT with `ineqs`.
    let Some(km1) = k.checked_sub(1) else {
        return false;
    };
    let mut test = ineqs.to_vec();
    let neg = expr.sub(&LinExpr::constant(km1));
    test.push(LinIneq::from_le_zero(&neg));
    fourier_motzkin_unsat(&test)
}

fn saturate_nonlinear_axioms(
    nonlinear: &[NonLinearAtom],
    bounds: &BTreeMap<String, (Option<i128>, Option<i128>)>,
    ineqs: &mut Vec<LinIneq>,
) {
    let snapshot = ineqs.clone();
    let mut existing: BTreeSet<LinIneq> = ineqs.iter().cloned().collect();
    let mut push = |iq: LinIneq| {
        if !iq.is_tautology() && existing.insert(iq.clone()) {
            ineqs.push(iq);
        }
    };

    for nl in nonlinear {
        match nl {
            NonLinearAtom::Div { res: q, num, den } => {
                let (nlo, _nhi) = eval_expr_bounds(num, bounds);
                let (dlo, dhi) = eval_expr_bounds(den, bounds);
                let num_ge_0 = nlo.is_some_and(|l| l >= 0) || implied_ge(&snapshot, num, 0);
                let num_ge_1 = nlo.is_some_and(|l| l >= 1) || implied_ge(&snapshot, num, 1);

                // Constant positive divisor: exact Euclidean division inequalities!
                if let (Some(dl), Some(dh)) = (dlo, dhi)
                    && dl == dh
                    && dl > 0
                {
                    let k = dl;
                    if num_ge_0 {
                        // 0 <= q, k*q <= num, num <= k*q + k - 1, q <= num
                        push(LinIneq::from_le_zero(&q.scale(-1)));
                        push(LinIneq::from_le_zero(&q.scale(k).sub(num)));
                        push(LinIneq::from_le_zero(
                            &num.sub(&q.scale(k)).sub(&LinExpr::constant(k - 1)),
                        ));
                        push(LinIneq::from_le_zero(&q.sub(num)));
                        if k >= 2 && num_ge_1 {
                            push(LinIneq::from_le_zero(
                                &q.sub(num).add(&LinExpr::constant(1)),
                            ));
                        }
                    }
                    continue;
                }
                // General positive divisor & non-negative dividend
                let den_ge_1 = dlo.is_some_and(|l| l >= 1) || implied_ge(&snapshot, den, 1);
                if num_ge_0 && den_ge_1 {
                    push(LinIneq::from_le_zero(&q.scale(-1)));
                    push(LinIneq::from_le_zero(&q.sub(num)));
                    let den_ge_2 = dlo.is_some_and(|l| l >= 2) || implied_ge(&snapshot, den, 2);
                    if den_ge_2 && num_ge_1 {
                        push(LinIneq::from_le_zero(
                            &q.sub(num).add(&LinExpr::constant(1)),
                        ));
                    }
                }
            }
            NonLinearAtom::Rem { res: r, num, den } => {
                let (nlo, _) = eval_expr_bounds(num, bounds);
                let (dlo, _) = eval_expr_bounds(den, bounds);
                let num_ge_0 = nlo.is_some_and(|l| l >= 0) || implied_ge(&snapshot, num, 0);
                let den_ge_1 = dlo.is_some_and(|l| l >= 1) || implied_ge(&snapshot, den, 1);
                if num_ge_0 && den_ge_1 {
                    // 0 <= r <= den - 1 and r <= num
                    push(LinIneq::from_le_zero(&r.scale(-1)));
                    push(LinIneq::from_le_zero(
                        &r.sub(den).add(&LinExpr::constant(1)),
                    ));
                    push(LinIneq::from_le_zero(&r.sub(num)));
                }
            }
            NonLinearAtom::Mul { res: p, lhs, rhs } => {
                let (llo, lhi) = eval_expr_bounds(lhs, bounds);
                let (rlo, rhi) = eval_expr_bounds(rhs, bounds);
                // If either side narrowed to a constant, emit exact linear equality!
                if let (Some(a), Some(b)) = (llo, lhi)
                    && a == b
                {
                    let diff = p.sub(&rhs.scale(a));
                    push(LinIneq::from_le_zero(&diff));
                    push(LinIneq::from_le_zero(&diff.scale(-1)));
                    continue;
                }
                if let (Some(a), Some(b)) = (rlo, rhi)
                    && a == b
                {
                    let diff = p.sub(&lhs.scale(a));
                    push(LinIneq::from_le_zero(&diff));
                    push(LinIneq::from_le_zero(&diff.scale(-1)));
                    continue;
                }
                let l_ge_0 = llo.is_some_and(|l| l >= 0) || implied_ge(&snapshot, lhs, 0);
                let r_ge_0 = rlo.is_some_and(|l| l >= 0) || implied_ge(&snapshot, rhs, 0);
                if l_ge_0 && r_ge_0 {
                    push(LinIneq::from_le_zero(&p.scale(-1)));
                }
                let l_ge_1 = llo.is_some_and(|l| l >= 1) || implied_ge(&snapshot, lhs, 1);
                let r_ge_1 = rlo.is_some_and(|l| l >= 1) || implied_ge(&snapshot, rhs, 1);
                if l_ge_1 && r_ge_1 {
                    push(LinIneq::from_le_zero(&lhs.sub(p)));
                    push(LinIneq::from_le_zero(&rhs.sub(p)));
                }
            }
            NonLinearAtom::Select { .. } => {}
        }
    }
}

/// Fourier-Motzkin elimination with connected-component decomposition and GCD integer tightening.
/// Returns `true` if the inequality system is provably UNSAT.
fn fourier_motzkin_unsat(initial: &[LinIneq]) -> bool {
    if initial.iter().any(LinIneq::is_contradiction) {
        return true;
    }

    // A conjunction of linear inequalities is UNSAT iff at least one variable-sharing
    // connected component is UNSAT. Decomposing prevents unrelated type-bounded variables
    // (e.g. `0 <= v <= u64::MAX`) from exhausting `MAX_ELIM_STEPS`.
    let components = split_ineq_components(initial);
    for comp in components {
        if fourier_motzkin_component_unsat(&comp) {
            return true;
        }
    }
    false
}

fn split_ineq_components(initial: &[LinIneq]) -> Vec<Vec<LinIneq>> {
    let mut var_to_ineqs: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, iq) in initial.iter().enumerate() {
        for v in iq.coeffs.keys() {
            var_to_ineqs.entry(v.as_str()).or_default().push(idx);
        }
    }

    let mut visited = vec![false; initial.len()];
    let mut components = Vec::new();
    let mut queue = Vec::new();

    for start in 0..initial.len() {
        if visited[start] || initial[start].coeffs.is_empty() {
            continue;
        }
        visited[start] = true;
        queue.push(start);
        let mut comp = Vec::new();
        while let Some(idx) = queue.pop() {
            let iq = &initial[idx];
            comp.push(iq.clone());
            for v in iq.coeffs.keys() {
                if let Some(neighbors) = var_to_ineqs.get(v.as_str()) {
                    for &next in neighbors {
                        if !visited[next] {
                            visited[next] = true;
                            queue.push(next);
                        }
                    }
                }
            }
        }
        components.push(comp);
    }

    components
}

fn fourier_motzkin_component_unsat(initial: &[LinIneq]) -> bool {
    let mut system: Vec<LinIneq> = initial.to_vec();
    if system.iter().any(LinIneq::is_contradiction) {
        return true;
    }

    const MAX_CONSTRAINTS: usize = 300;
    const MAX_ELIM_STEPS: usize = 48;

    for _step in 0..MAX_ELIM_STEPS {
        // Count positive and negative occurrences of each variable to pick the cheapest elimination
        let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for iq in &system {
            for (v, &c) in &iq.coeffs {
                let e = counts.entry(v.clone()).or_insert((0, 0));
                if c > 0 {
                    e.0 += 1;
                } else if c < 0 {
                    e.1 += 1;
                }
            }
        }
        if counts.is_empty() {
            return system.iter().any(LinIneq::is_contradiction);
        }

        // Drop variables that only appear with one sign (pure literals) first, or pick min(pos*neg)
        let (chosen_var, _) = counts.into_iter().min_by_key(|(_, (p, n))| p * n).unwrap();

        let mut pos = Vec::new();
        let mut neg = Vec::new();
        let mut rest = Vec::new();
        for iq in system {
            match iq.coeffs.get(&chosen_var).copied().unwrap_or(0) {
                c if c > 0 => pos.push((c, iq)),
                c if c < 0 => neg.push((-c, iq)),
                _ => rest.push(iq),
            }
        }

        if pos.len() * neg.len() + rest.len() > MAX_CONSTRAINTS {
            return false;
        }

        let mut next_set: BTreeSet<LinIneq> = rest.into_iter().collect();
        for (cp, ip) in &pos {
            for (cn, ineg) in &neg {
                // Combine: cn * ip + cp * ineg <= cn * bp + cp * bneg (eliminates chosen_var)
                let g = gcd(*cp, *cn);
                let mp = *cn / g;
                let mn = *cp / g;
                let mut combined = LinExpr::constant(
                    -(ip.bound
                        .saturating_mul(mp)
                        .saturating_add(ineg.bound.saturating_mul(mn))),
                );
                for (v, &c) in &ip.coeffs {
                    if v != &chosen_var {
                        *combined.coeffs.entry(v.clone()).or_insert(0) += c.saturating_mul(mp);
                    }
                }
                for (v, &c) in &ineg.coeffs {
                    if v != &chosen_var {
                        let e = combined.coeffs.entry(v.clone()).or_insert(0);
                        *e += c.saturating_mul(mn);
                        if *e == 0 {
                            combined.coeffs.remove(v);
                        }
                    }
                }
                combined.coeffs.retain(|_, v| *v != 0);
                let new_iq = LinIneq::from_le_zero(&combined);
                if new_iq.is_contradiction() {
                    return true;
                }
                if !new_iq.is_tautology() {
                    next_set.insert(new_iq);
                }
            }
        }
        system = next_set.into_iter().collect();
        if system.len() > MAX_CONSTRAINTS {
            return false;
        }
    }

    system.iter().any(LinIneq::is_contradiction)
}

fn format_counterexample(
    bounds: &BTreeMap<String, (Option<i128>, Option<i128>)>,
    substs: &[(String, LinExpr)],
) -> String {
    let mut vals: BTreeMap<String, i128> = BTreeMap::new();
    for (v, (lo, hi)) in bounds {
        if v.starts_with("__") {
            continue;
        }
        let sample = match (lo, hi) {
            (Some(l), Some(h)) => {
                if *l <= 0 && 0 <= *h {
                    0
                } else {
                    *l
                }
            }
            (Some(l), None) => (*l).max(0),
            (None, Some(h)) => (*h).min(0),
            (None, None) => 0,
        };
        vals.insert(v.clone(), sample);
    }
    for (v, expr) in substs.iter().rev() {
        if v.starts_with("__") {
            continue;
        }
        let mut acc = expr.constant;
        for (k, &c) in &expr.coeffs {
            let kv = vals.get(k).copied().unwrap_or(0);
            acc = acc.saturating_add(c.saturating_mul(kv));
        }
        vals.insert(v.clone(), acc);
    }

    let mut parts = Vec::new();
    for (v, (lo, hi)) in bounds {
        if v.starts_with("__") {
            continue;
        }
        let desc = match (lo, hi) {
            (Some(l), Some(h)) if l == h => format!("{v} = {l}"),
            (Some(l), Some(h)) => format!("{v} in [{l}, {h}]"),
            (Some(l), None) => format!("{v} >= {l}"),
            (None, Some(h)) => format!("{v} <= {h}"),
            (None, None) => format!("{v} = unconstrained"),
        };
        parts.push(desc);
    }
    for (v, val) in &vals {
        if !bounds.contains_key(v) && !v.starts_with("__") {
            parts.push(format!("{v} = {val}"));
        }
    }
    if parts.is_empty() {
        "could not rule out violating assignment".to_string()
    } else {
        parts.join(", ")
    }
}
