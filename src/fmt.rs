use std::fmt::Write as _;

use crate::ast::*;
use crate::span::Diagnostic;

const INDENT: &str = "    ";

/// Formats a Rattle-ARM `.rt` source string into canonical 4-space-indented code.
/// Preserves leading `//` comment lines at the top of the file and is idempotent.
pub fn format_source(source: &str) -> Result<String, Diagnostic> {
    let program = crate::parser::parse(source)?;
    let leading_comments = extract_leading_comments(source);

    let mut f = Formatter::new();
    if !leading_comments.is_empty() {
        for line in &leading_comments {
            f.out.push_str(line);
            f.out.push('\n');
        }
        if !program.items.is_empty() {
            f.out.push('\n');
        }
    }

    f.format_items(&program.items, 0);

    if !f.out.is_empty() && !f.out.ends_with('\n') {
        f.out.push('\n');
    }
    Ok(f.out)
}

/// Formats a function signature and its contracts (without body), used by LSP hover.
pub(crate) fn format_fn_header(func: &FnDef, impl_target: Option<&str>) -> String {
    let mut f = Formatter::new();
    f.format_fn_signature_and_contracts(func, impl_target.map(|t| (t, None)), 0);
    f.out
}

/// Formats a `struct` definition, used by LSP hover.
pub(crate) fn format_struct_def(s: &StructDef) -> String {
    let mut f = Formatter::new();
    f.format_struct(s, 0);
    f.out
}

/// Formats an `enum` definition, used by LSP hover.
pub(crate) fn format_enum_def(e: &EnumDef) -> String {
    let mut f = Formatter::new();
    f.format_enum(e, 0);
    f.out
}

/// Formats a `const` definition, used by LSP hover.
pub(crate) fn format_const_def(c: &ConstDef) -> String {
    let mut f = Formatter::new();
    f.format_const(c, 0);
    f.out
}

fn extract_leading_comments(source: &str) -> Vec<String> {
    let mut comments = Vec::new();
    let mut pending_blanks = 0usize;

    for raw in source.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if !comments.is_empty() {
                pending_blanks += 1;
            }
            continue;
        }
        if trimmed.starts_with("//") {
            if pending_blanks > 0 {
                comments.push(String::new());
                pending_blanks = 0;
            }
            comments.push(raw.trim_end().to_string());
        } else {
            break;
        }
    }
    comments
}

struct Formatter {
    out: String,
}

impl Formatter {
    fn new() -> Self {
        Self { out: String::new() }
    }

    fn write_indent(&mut self, level: usize) {
        for _ in 0..level {
            self.out.push_str(INDENT);
        }
    }

    fn format_items(&mut self, items: &[Item], indent: usize) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                let prev = &items[i - 1];
                let tight = matches!(
                    (prev, item),
                    (
                        Item::Mod(ModDecl {
                            inline_items: None,
                            ..
                        }),
                        Item::Mod(ModDecl {
                            inline_items: None,
                            ..
                        })
                    ) | (Item::Use(_), Item::Use(_))
                        | (Item::Const(_), Item::Const(_))
                );
                if !tight {
                    self.out.push('\n');
                }
            }
            self.format_item(item, indent);
            self.out.push('\n');
        }
    }

    fn format_item(&mut self, item: &Item, indent: usize) {
        match item {
            Item::Mod(m) => self.format_mod(m, indent),
            Item::Use(u) => self.format_use(u, indent),
            Item::Const(c) => self.format_const(c, indent),
            Item::Struct(s) => self.format_struct(s, indent),
            Item::Enum(e) => self.format_enum(e, indent),
            Item::Impl(imp) => self.format_impl(imp, indent),
            Item::Function(f) => self.format_fn(f, None, indent),
            Item::ExternBlock(eb) => self.format_extern_block(eb, indent),
        }
    }

    fn format_type_params(&mut self, params: &[String]) {
        if params.is_empty() {
            return;
        }
        self.out.push('<');
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.out.push_str(p);
        }
        self.out.push('>');
    }

    fn format_type_args(&mut self, args: &[TypeExpr]) {
        if args.is_empty() {
            return;
        }
        self.out.push('<');
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.format_type(arg);
        }
        self.out.push('>');
    }

    fn format_extern_block(&mut self, eb: &ExternBlock, indent: usize) {
        self.write_indent(indent);
        self.out.push_str("extern ");
        self.format_str_lit(&eb.abi);
        if eb.fns.is_empty() {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        for (i, func) in eb.fns.iter().enumerate() {
            if i > 0 && (has_contracts(&eb.fns[i - 1].contracts) || has_contracts(&func.contracts))
            {
                self.out.push('\n');
            }
            self.format_extern_fn(func, indent + 1);
            self.out.push('\n');
        }
        self.write_indent(indent);
        self.out.push('}');
    }

    fn format_extern_fn(&mut self, func: &ExternFnDecl, indent: usize) {
        self.write_indent(indent);
        if func.is_pub {
            self.out.push_str("pub ");
        }
        let _ = write!(self.out, "fn {}(", func.name);
        for (i, param) in func.params.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.format_param(param, false, None);
        }
        self.out.push(')');
        if let Some(ret_ty) = &func.ret_ty {
            self.out.push_str(" -> ");
            self.format_type(ret_ty);
        }
        self.format_contracts(&func.contracts, indent);
        self.out.push(';');
    }

    fn format_mod(&mut self, m: &ModDecl, indent: usize) {
        self.write_indent(indent);
        if m.is_pub {
            self.out.push_str("pub ");
        }
        let _ = write!(self.out, "mod {}", m.name);
        match &m.inline_items {
            None => self.out.push(';'),
            Some(items) if items.is_empty() => self.out.push_str(" {}"),
            Some(items) => {
                self.out.push_str(" {\n");
                self.format_items(items, indent + 1);
                self.write_indent(indent);
                self.out.push('}');
            }
        }
    }

    fn format_use(&mut self, u: &UseDecl, indent: usize) {
        self.write_indent(indent);
        self.out.push_str("use ");
        self.out.push_str(&u.path.join("::"));
        if !u.group.is_empty() {
            self.out.push_str("::{");
            for (i, item) in u.group.iter().enumerate() {
                if i > 0 {
                    self.out.push_str(", ");
                }
                self.out.push_str(&item.name);
                if let Some(alias) = &item.alias {
                    let _ = write!(self.out, " as {alias}");
                }
            }
            self.out.push('}');
        } else if let Some(alias) = &u.alias {
            let _ = write!(self.out, " as {alias}");
        }
        self.out.push(';');
    }

    fn format_const(&mut self, c: &ConstDef, indent: usize) {
        self.write_indent(indent);
        if c.is_pub {
            self.out.push_str("pub ");
        }
        let _ = write!(self.out, "const {}: ", c.name);
        self.format_type(&c.ty);
        self.out.push_str(" = ");
        self.format_expr(&c.value, indent, false);
        self.out.push(';');
    }

    fn format_struct(&mut self, s: &StructDef, indent: usize) {
        self.write_indent(indent);
        if s.is_pub {
            self.out.push_str("pub ");
        }
        let _ = write!(self.out, "struct {}", s.name);
        self.format_type_params(&s.type_params);
        if s.fields.is_empty() {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        for field in &s.fields {
            self.write_indent(indent + 1);
            if field.is_pub {
                self.out.push_str("pub ");
            }
            let _ = write!(self.out, "{}: ", field.name);
            self.format_type(&field.ty);
            self.out.push_str(",\n");
        }
        self.write_indent(indent);
        self.out.push('}');
    }

    fn format_enum(&mut self, e: &EnumDef, indent: usize) {
        self.write_indent(indent);
        if e.is_pub {
            self.out.push_str("pub ");
        }
        let _ = write!(self.out, "enum {}", e.name);
        self.format_type_params(&e.type_params);
        if e.variants.is_empty() {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        for variant in &e.variants {
            self.write_indent(indent + 1);
            self.out.push_str(&variant.name);
            if let Some(payload) = &variant.payload {
                self.out.push('(');
                self.format_type(payload);
                self.out.push(')');
            }
            self.out.push_str(",\n");
        }
        self.write_indent(indent);
        self.out.push('}');
    }

    fn format_impl(&mut self, imp: &ImplBlock, indent: usize) {
        self.write_indent(indent);
        self.out.push_str("impl");
        self.format_type_params(&imp.type_params);
        let _ = write!(self.out, " {}", imp.target);
        self.format_type_args(&imp.type_args);
        if imp.methods.is_empty() {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        for (i, method) in imp.methods.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.format_fn(
                method,
                Some((&imp.target, Some(&imp.type_args))),
                indent + 1,
            );
            self.out.push('\n');
        }
        self.write_indent(indent);
        self.out.push('}');
    }

    fn format_fn(
        &mut self,
        func: &FnDef,
        impl_target: Option<(&str, Option<&[TypeExpr]>)>,
        indent: usize,
    ) {
        let has_c = self.format_fn_signature_and_contracts(func, impl_target, indent);
        if has_c {
            self.out.push('\n');
            self.write_indent(indent);
        } else {
            self.out.push(' ');
        }
        self.format_block(&func.body, indent);
    }

    fn format_fn_signature_and_contracts(
        &mut self,
        func: &FnDef,
        impl_target: Option<(&str, Option<&[TypeExpr]>)>,
        indent: usize,
    ) -> bool {
        if func.is_total {
            self.write_indent(indent);
            self.out.push_str("#[total]\n");
        }
        if func.is_test {
            self.write_indent(indent);
            self.out.push_str("#[test]\n");
        }
        self.write_indent(indent);
        if func.is_pub {
            self.out.push_str("pub ");
        }
        let _ = write!(self.out, "fn {}", func.name);
        self.format_type_params(&func.type_params);
        self.out.push('(');
        for (i, param) in func.params.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.format_param(param, i == 0, impl_target);
        }
        self.out.push(')');
        if let Some(ret_ty) = &func.ret_ty {
            self.out.push_str(" -> ");
            self.format_type(ret_ty);
        }

        self.format_contracts(&func.contracts, indent);
        has_contracts(&func.contracts)
    }

    fn format_contracts(&mut self, contracts: &FnContracts, indent: usize) {
        for clause in &contracts.requires {
            self.out.push('\n');
            self.write_indent(indent + 1);
            self.out.push_str("requires { ");
            self.format_expr(&clause.expr, indent + 1, false);
            self.out.push_str(" }");
        }
        for clause in &contracts.ensures {
            self.out.push('\n');
            self.write_indent(indent + 1);
            self.out.push_str("ensures { ");
            self.format_expr(&clause.expr, indent + 1, false);
            self.out.push_str(" }");
        }
        for clause in &contracts.decreases {
            self.out.push('\n');
            self.write_indent(indent + 1);
            self.out.push_str("decreases { ");
            self.format_expr(&clause.expr, indent + 1, false);
            self.out.push_str(" }");
        }
    }

    fn format_param(
        &mut self,
        param: &Param,
        is_first: bool,
        impl_target: Option<(&str, Option<&[TypeExpr]>)>,
    ) {
        if is_first
            && !param.mutable
            && param.name == "self"
            && let Some((target, target_args)) = impl_target
        {
            let matches_target = |ty: &TypeExpr| match &ty.kind {
                TypeExprKind::Named(n) => n == target && target_args.is_none_or(|a| a.is_empty()),
                TypeExprKind::Generic(n, args) => {
                    n == target
                        && target_args.is_none_or(|expected| type_expr_slice_eq(args, expected))
                }
                _ => false,
            };
            match &param.ty.kind {
                TypeExprKind::Ref { inner, mutable } if matches_target(inner) => {
                    if *mutable {
                        self.out.push_str("&mut self");
                    } else {
                        self.out.push_str("&self");
                    }
                    return;
                }
                _ if matches_target(&param.ty) => {
                    self.out.push_str("self");
                    return;
                }
                _ => {}
            }
        }
        if param.mutable {
            self.out.push_str("mut ");
        }
        let _ = write!(self.out, "{}: ", param.name);
        self.format_type(&param.ty);
    }

    fn format_type(&mut self, ty: &TypeExpr) {
        match &ty.kind {
            TypeExprKind::Named(name) => self.out.push_str(name),
            TypeExprKind::Generic(name, args) => {
                self.out.push_str(name);
                self.format_type_args(args);
            }
            TypeExprKind::Unit => self.out.push_str("()"),
            TypeExprKind::Array(elem, len) => {
                self.out.push('[');
                self.format_type(elem);
                self.out.push_str("; ");
                self.format_array_len(len);
                self.out.push(']');
            }
            TypeExprKind::Ref { inner, mutable } => {
                if *mutable {
                    self.out.push_str("&mut ");
                } else {
                    self.out.push('&');
                }
                self.format_type(inner);
            }
            TypeExprKind::SliceRef { elem, mutable } => {
                if *mutable {
                    self.out.push_str("&mut [");
                } else {
                    self.out.push_str("&[");
                }
                self.format_type(elem);
                self.out.push(']');
            }
        }
    }

    fn format_array_len(&mut self, len: &ArrayLen) {
        match len {
            ArrayLen::Lit(n) => {
                let _ = write!(self.out, "{n}");
            }
            ArrayLen::Const(name) => self.out.push_str(name),
        }
    }

    fn format_block(&mut self, block: &Block, indent: usize) {
        if block.is_unsafe {
            self.out.push_str("unsafe ");
        }
        if block.stmts.is_empty() && block.tail.is_none() {
            self.out.push_str("{}");
            return;
        }
        self.out.push_str("{\n");
        let last_idx = block.stmts.len().saturating_sub(1);
        for (i, stmt) in block.stmts.iter().enumerate() {
            let next_ambiguous = if i < last_idx {
                stmt_starts_with_ambiguous_token(&block.stmts[i + 1])
            } else {
                block
                    .tail
                    .as_deref()
                    .is_some_and(expr_starts_with_ambiguous_token)
            };
            let force_semi = (i == last_idx && block.tail.is_none()) || next_ambiguous;
            self.format_stmt(stmt, indent + 1, force_semi);
            self.out.push('\n');
        }
        if let Some(tail) = &block.tail {
            self.write_indent(indent + 1);
            self.format_expr(tail, indent + 1, false);
            self.out.push('\n');
        }
        self.write_indent(indent);
        self.out.push('}');
    }

    fn format_stmt(&mut self, stmt: &Stmt, indent: usize, force_block_semi: bool) {
        self.write_indent(indent);
        match &stmt.kind {
            StmtKind::Let {
                name,
                mutable,
                ty,
                init,
            } => {
                self.out.push_str("let ");
                if *mutable {
                    self.out.push_str("mut ");
                }
                self.out.push_str(name);
                if let Some(ty) = ty {
                    self.out.push_str(": ");
                    self.format_type(ty);
                }
                self.out.push_str(" = ");
                self.format_expr(init, indent, false);
                self.out.push(';');
            }
            StmtKind::Assign { target, op, value } => {
                self.format_expr(target, indent, false);
                match op {
                    None => self.out.push_str(" = "),
                    Some(bin) => {
                        let _ = write!(self.out, " {}= ", bin.as_str());
                    }
                }
                self.format_expr(value, indent, false);
                self.out.push(';');
            }
            StmtKind::Return(None) => self.out.push_str("return;"),
            StmtKind::Return(Some(val)) => {
                self.out.push_str("return ");
                self.format_expr(val, indent, false);
                self.out.push(';');
            }
            StmtKind::Break => self.out.push_str("break;"),
            StmtKind::Continue => self.out.push_str("continue;"),
            StmtKind::While {
                cond,
                invariants,
                decreases,
                body,
            } => {
                self.out.push_str("while ");
                self.format_expr(cond, indent, true);
                let has_clauses = !invariants.is_empty() || !decreases.is_empty();
                for clause in invariants {
                    self.out.push('\n');
                    self.write_indent(indent + 1);
                    self.out.push_str("invariant { ");
                    self.format_expr(&clause.expr, indent + 1, false);
                    self.out.push_str(" }");
                }
                for clause in decreases {
                    self.out.push('\n');
                    self.write_indent(indent + 1);
                    self.out.push_str("decreases { ");
                    self.format_expr(&clause.expr, indent + 1, false);
                    self.out.push_str(" }");
                }
                if has_clauses {
                    self.out.push('\n');
                    self.write_indent(indent);
                } else {
                    self.out.push(' ');
                }
                self.format_block(body, indent);
            }
            StmtKind::For {
                var,
                start,
                end,
                invariants,
                body,
            } => {
                let _ = write!(self.out, "for {var} in ");
                self.format_expr(start, indent, true);
                self.out.push_str("..");
                self.format_expr(end, indent, true);
                for clause in invariants {
                    self.out.push('\n');
                    self.write_indent(indent + 1);
                    self.out.push_str("invariant { ");
                    self.format_expr(&clause.expr, indent + 1, false);
                    self.out.push_str(" }");
                }
                if !invariants.is_empty() {
                    self.out.push('\n');
                    self.write_indent(indent);
                } else {
                    self.out.push(' ');
                }
                self.format_block(body, indent);
            }
            StmtKind::Assert(expr) => {
                self.out.push_str("assert { ");
                self.format_expr(expr, indent, false);
                self.out.push_str(" };");
            }
            StmtKind::Assume(expr) => {
                self.out.push_str("assume { ");
                self.format_expr(expr, indent, false);
                self.out.push_str(" };");
            }
            StmtKind::Expr(expr) => {
                self.format_expr(expr, indent, false);
                let is_block_like = matches!(
                    expr.kind,
                    ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
                );
                if !is_block_like || force_block_semi {
                    self.out.push(';');
                }
            }
        }
    }

    fn format_expr(&mut self, expr: &Expr, indent: usize, no_struct_lit: bool) {
        if no_struct_lit && contains_bare_struct_lit(expr) {
            self.out.push('(');
            self.format_expr(expr, indent, false);
            self.out.push(')');
            return;
        }

        match &expr.kind {
            ExprKind::IntLit(v) => {
                let _ = write!(self.out, "{v}");
            }
            ExprKind::FloatLit(v) => {
                let s = format!("{v}");
                self.out.push_str(&s);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    self.out.push_str(".0");
                }
            }
            ExprKind::BoolLit(b) => self.out.push_str(if *b { "true" } else { "false" }),
            ExprKind::StrLit(s) => self.format_str_lit(s),
            ExprKind::UnitLit => self.out.push_str("()"),
            ExprKind::Ident(name) => self.out.push_str(name),
            ExprKind::Binary { op, lhs, rhs } => {
                let (l_bp, r_bp) = binop_bp(*op);
                let lhs_needs_paren = match &lhs.kind {
                    ExprKind::Binary { op: lop, .. } => {
                        let (child_l, _) = binop_bp(*lop);
                        if *op == BinOp::Implies {
                            child_l <= l_bp
                        } else if is_cmp_op(*op) && is_cmp_op(*lop) {
                            true
                        } else {
                            child_l < l_bp
                        }
                    }
                    ExprKind::Cast { .. } => CAST_BP < l_bp,
                    _ => false,
                };
                if lhs_needs_paren {
                    self.out.push('(');
                    self.format_expr(lhs, indent, false);
                    self.out.push(')');
                } else {
                    self.format_expr(lhs, indent, false);
                }

                let _ = write!(self.out, " {} ", op.as_str());

                let rhs_needs_paren = match &rhs.kind {
                    ExprKind::Binary { op: rop, .. } => {
                        let (child_l, _) = binop_bp(*rop);
                        child_l < r_bp
                    }
                    ExprKind::Cast { .. } => CAST_BP < r_bp,
                    _ => false,
                };
                if rhs_needs_paren {
                    self.out.push('(');
                    self.format_expr(rhs, indent, false);
                    self.out.push(')');
                } else {
                    self.format_expr(rhs, indent, false);
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let prefix = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                    UnaryOp::Deref => "*",
                    UnaryOp::Ref => "&",
                    UnaryOp::RefMut => "&mut ",
                };
                self.out.push_str(prefix);
                let needs_paren = match &inner.kind {
                    ExprKind::Binary { .. } | ExprKind::Cast { .. } => true,
                    ExprKind::Unary { op: inner_op, .. } => {
                        (*op == UnaryOp::Neg && *inner_op == UnaryOp::Neg)
                            || (*op == UnaryOp::Ref
                                && matches!(inner_op, UnaryOp::Ref | UnaryOp::RefMut))
                    }
                    _ => false,
                };
                if needs_paren {
                    self.out.push('(');
                    self.format_expr(inner, indent, false);
                    self.out.push(')');
                } else {
                    self.format_expr(inner, indent, false);
                }
            }
            ExprKind::Cast { expr: inner, ty } => {
                let needs_paren = match &inner.kind {
                    ExprKind::Binary { op, .. } => binop_bp(*op).0 < CAST_BP,
                    _ => false,
                };
                if needs_paren {
                    self.out.push('(');
                    self.format_expr(inner, indent, false);
                    self.out.push(')');
                } else {
                    self.format_expr(inner, indent, false);
                }
                self.out.push_str(" as ");
                self.format_type(ty);
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                self.out.push_str(callee);
                if !type_args.is_empty() {
                    self.out.push_str("::");
                    self.format_type_args(type_args);
                }
                self.out.push('(');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(arg, indent, false);
                }
                self.out.push(')');
            }
            ExprKind::AssocCall {
                type_name,
                type_args,
                member,
                method_type_args,
                args,
            } => {
                self.out.push_str(type_name);
                if !type_args.is_empty() {
                    self.out.push_str("::");
                    self.format_type_args(type_args);
                }
                let _ = write!(self.out, "::{member}");
                if !method_type_args.is_empty() {
                    self.out.push_str("::");
                    self.format_type_args(method_type_args);
                }
                self.out.push('(');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(arg, indent, false);
                }
                self.out.push(')');
            }
            ExprKind::EnumUnit {
                enum_name,
                type_args,
                variant,
            } => {
                self.out.push_str(enum_name);
                if !type_args.is_empty() {
                    self.out.push_str("::");
                    self.format_type_args(type_args);
                }
                let _ = write!(self.out, "::{variant}");
            }
            ExprKind::MethodCall {
                receiver,
                method,
                type_args,
                args,
            } => {
                self.format_postfix_base(receiver, indent);
                let _ = write!(self.out, ".{method}");
                if !type_args.is_empty() {
                    self.out.push_str("::");
                    self.format_type_args(type_args);
                }
                self.out.push('(');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(arg, indent, false);
                }
                self.out.push(')');
            }
            ExprKind::Field { base, field } => {
                self.format_postfix_base(base, indent);
                let _ = write!(self.out, ".{field}");
            }
            ExprKind::Index { base, index } => {
                self.format_postfix_base(base, indent);
                self.out.push('[');
                self.format_expr(index, indent, false);
                self.out.push(']');
            }
            ExprKind::Slice { base, start, end } => {
                self.format_postfix_base(base, indent);
                self.out.push('[');
                if let Some(s) = start {
                    self.format_expr(s, indent, false);
                }
                self.out.push_str("..");
                if let Some(e) = end {
                    self.format_expr(e, indent, false);
                }
                self.out.push(']');
            }
            ExprKind::ArrayLit(elems) => {
                self.out.push('[');
                for (i, elem) in elems.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(elem, indent, false);
                }
                self.out.push(']');
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.out.push('[');
                self.format_expr(elem, indent, false);
                self.out.push_str("; ");
                self.format_array_len(count);
                self.out.push(']');
            }
            ExprKind::StructLit {
                name,
                type_args,
                fields,
            } => {
                self.out.push_str(name);
                if !type_args.is_empty() {
                    self.out.push_str("::");
                    self.format_type_args(type_args);
                }
                if fields.is_empty() {
                    self.out.push_str(" {}");
                    return;
                }
                let inline =
                    fields.len() <= 2 && fields.iter().all(|(_, e, _)| is_simple_inline_expr(e));
                if inline {
                    self.out.push_str(" { ");
                    for (i, (fname, fval, _)) in fields.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        let _ = write!(self.out, "{fname}: ");
                        self.format_expr(fval, indent, false);
                    }
                    self.out.push_str(" }");
                } else {
                    self.out.push_str(" {\n");
                    for (fname, fval, _) in fields {
                        self.write_indent(indent + 1);
                        let _ = write!(self.out, "{fname}: ");
                        self.format_expr(fval, indent + 1, false);
                        self.out.push_str(",\n");
                    }
                    self.write_indent(indent);
                    self.out.push('}');
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.out.push_str("if ");
                self.format_expr(cond, indent, true);
                self.out.push(' ');
                self.format_block(then_block, indent);
                if let Some(else_expr) = else_branch {
                    self.out.push_str(" else ");
                    match &else_expr.kind {
                        ExprKind::If { .. } => self.format_expr(else_expr, indent, false),
                        ExprKind::Block(b) => self.format_block(b, indent),
                        _ => {
                            self.out.push_str("{\n");
                            self.write_indent(indent + 1);
                            self.format_expr(else_expr, indent + 1, false);
                            self.out.push('\n');
                            self.write_indent(indent);
                            self.out.push('}');
                        }
                    }
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.out.push_str("match ");
                self.format_expr(scrutinee, indent, true);
                self.out.push_str(" {\n");
                for arm in arms {
                    self.write_indent(indent + 1);
                    self.format_pattern(&arm.pattern);
                    self.out.push_str(" => ");
                    self.format_expr(&arm.body, indent + 1, false);
                    if !matches!(
                        arm.body.kind,
                        ExprKind::Block(_) | ExprKind::If { .. } | ExprKind::Match { .. }
                    ) {
                        self.out.push(',');
                    }
                    self.out.push('\n');
                }
                self.write_indent(indent);
                self.out.push('}');
            }
            ExprKind::Block(block) => self.format_block(block, indent),
            ExprKind::Old(inner) => {
                self.out.push_str("old(");
                self.format_expr(inner, indent, false);
                self.out.push(')');
            }
            ExprKind::Forall {
                var,
                start,
                end,
                body,
            } => {
                let _ = write!(self.out, "forall({var} in ");
                self.format_expr(start, indent, false);
                self.out.push_str("..");
                self.format_expr(end, indent, false);
                self.out.push_str(" => ");
                self.format_expr(body, indent, false);
                self.out.push(')');
            }
        }
    }

    fn format_postfix_base(&mut self, expr: &Expr, indent: usize) {
        let needs_paren = matches!(
            expr.kind,
            ExprKind::Binary { .. } | ExprKind::Unary { .. } | ExprKind::Cast { .. }
        );
        if needs_paren {
            self.out.push('(');
            self.format_expr(expr, indent, false);
            self.out.push(')');
        } else {
            self.format_expr(expr, indent, false);
        }
    }

    fn format_pattern(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Wildcard => self.out.push('_'),
            PatternKind::IntLit(v) => {
                let _ = write!(self.out, "{v}");
            }
            PatternKind::BoolLit(b) => self.out.push_str(if *b { "true" } else { "false" }),
            PatternKind::Variant {
                enum_name,
                enum_type_args,
                variant,
                binding,
            } => {
                if let Some(en) = enum_name {
                    self.out.push_str(en);
                    if !enum_type_args.is_empty() {
                        self.out.push_str("::");
                        self.format_type_args(enum_type_args);
                    }
                    self.out.push_str("::");
                }
                self.out.push_str(variant);
                if let Some(b) = binding {
                    let _ = write!(self.out, "({b})");
                }
            }
        }
    }

    fn format_str_lit(&mut self, s: &str) {
        self.out.push('"');
        for ch in s.chars() {
            match ch {
                '\\' => self.out.push_str("\\\\"),
                '"' => self.out.push_str("\\\""),
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                '\0' => self.out.push_str("\\0"),
                other => self.out.push(other),
            }
        }
        self.out.push('"');
    }
}

fn has_contracts(contracts: &FnContracts) -> bool {
    !contracts.requires.is_empty()
        || !contracts.ensures.is_empty()
        || !contracts.decreases.is_empty()
}

fn type_expr_eq(a: &TypeExpr, b: &TypeExpr) -> bool {
    match (&a.kind, &b.kind) {
        (TypeExprKind::Unit, TypeExprKind::Unit) => true,
        (TypeExprKind::Named(x), TypeExprKind::Named(y)) => x == y,
        (TypeExprKind::Generic(xn, xa), TypeExprKind::Generic(yn, ya)) => {
            xn == yn && type_expr_slice_eq(xa, ya)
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

fn type_expr_slice_eq(a: &[TypeExpr], b: &[TypeExpr]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| type_expr_eq(x, y))
}

const CAST_BP: u8 = 17;

fn binop_bp(op: BinOp) -> (u8, u8) {
    match op {
        BinOp::Implies => (2, 1),
        BinOp::Or => (3, 4),
        BinOp::And => (5, 6),
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => (7, 8),
        BinOp::BitOr => (9, 10),
        BinOp::BitXor => (11, 12),
        BinOp::BitAnd => (13, 14),
        BinOp::Shl | BinOp::Shr => (15, 16),
        BinOp::Add | BinOp::Sub => (19, 20),
        BinOp::Mul | BinOp::Div | BinOp::Rem => (21, 22),
    }
}

fn is_cmp_op(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
    )
}

fn is_simple_inline_expr(expr: &Expr) -> bool {
    !matches!(
        expr.kind,
        ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::Block(_)
            | ExprKind::StructLit { .. }
    )
}

fn contains_bare_struct_lit(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::StructLit { .. } => true,
        ExprKind::Binary { lhs, rhs, .. } => {
            contains_bare_struct_lit(lhs) || contains_bare_struct_lit(rhs)
        }
        ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => {
            contains_bare_struct_lit(expr)
        }
        ExprKind::Field { base, .. }
        | ExprKind::Index { base, .. }
        | ExprKind::Slice { base, .. }
        | ExprKind::MethodCall { receiver: base, .. } => contains_bare_struct_lit(base),
        _ => false,
    }
}

fn stmt_starts_with_ambiguous_token(stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Assign { target, .. } => expr_starts_with_ambiguous_token(target),
        StmtKind::Expr(expr) => expr_starts_with_ambiguous_token(expr),
        _ => false,
    }
}

fn expr_starts_with_ambiguous_token(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Unary { op, .. } => {
            matches!(
                op,
                UnaryOp::Neg | UnaryOp::Deref | UnaryOp::Ref | UnaryOp::RefMut
            )
        }
        ExprKind::ArrayLit(_) | ExprKind::ArrayRepeat { .. } => true,
        ExprKind::Binary { lhs, .. } => expr_starts_with_ambiguous_token(lhs),
        ExprKind::Cast { expr, .. } => expr_starts_with_ambiguous_token(expr),
        ExprKind::Field { base, .. }
        | ExprKind::Index { base, .. }
        | ExprKind::Slice { base, .. }
        | ExprKind::MethodCall { receiver: base, .. } => expr_starts_with_ambiguous_token(base),
        _ => false,
    }
}
