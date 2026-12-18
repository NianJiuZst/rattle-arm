use std::fmt::Write as _;

use crate::ast::*;
use crate::span::{Diagnostic, Span};

const INDENT: &str = "    ";

/// Formats a Rattle-ARM `.rt` source string into canonical 4-space-indented code.
/// Preserves line/block comments and intentional blank lines (collapsing 2+ to 1) idempotently.
pub fn format_source(source: &str) -> Result<String, Diagnostic> {
    let program = crate::parser::parse(source)?;
    let trivia = TriviaCursor::new(source);

    let mut f = Formatter::with_trivia(trivia);
    let last_end = f.format_items(&program.items, 0, None, source.len());
    f.emit_before_close(source.len(), last_end, 0);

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

#[derive(Debug, Clone)]
struct Comment {
    start: usize,
    end: usize,
    line: usize,
    text: String,
    trailing: bool,
}

struct TriviaCursor<'a> {
    source: &'a str,
    line_starts: Vec<usize>,
    comments: Vec<Comment>,
    next: usize,
}

impl<'a> TriviaCursor<'a> {
    fn new(source: &'a str) -> Self {
        let mut line_starts = vec![0usize];
        for (i, &b) in source.as_bytes().iter().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        let comments = scan_comments(source, &line_starts);
        Self {
            source,
            line_starts,
            comments,
            next: 0,
        }
    }

    fn line_of(&self, byte_offset: usize) -> usize {
        let clamped = byte_offset.min(self.source.len());
        self.line_starts
            .partition_point(|&s| s <= clamped)
            .saturating_sub(1)
    }

    fn has_blank_between(&self, prev_end: usize, next_start: usize) -> bool {
        if next_start <= prev_end {
            return false;
        }
        let len = self.source.len();
        let bytes = &self.source.as_bytes()[prev_end.min(len)..next_start.min(len)];
        let mut saw_nl = false;
        for &b in bytes {
            if b == b'\n' {
                if saw_nl {
                    return true;
                }
                saw_nl = true;
            } else if b != b' ' && b != b'\t' && b != b'\r' {
                saw_nl = false;
            }
        }
        false
    }

    fn has_comment_between(&self, start: usize, end: usize) -> bool {
        self.comments[self.next..]
            .iter()
            .any(|c| c.start >= start && c.start < end)
    }

    fn peek(&self) -> Option<&Comment> {
        self.comments.get(self.next)
    }
}

fn line_of_starts(line_starts: &[usize], offset: usize) -> usize {
    line_starts
        .partition_point(|&s| s <= offset)
        .saturating_sub(1)
}

fn scan_comments(source: &str, line_starts: &[usize]) -> Vec<Comment> {
    let bytes = source.as_bytes();
    let mut pos = 0usize;
    let mut seen_code_on_line = false;
    let mut comments = Vec::new();

    while pos < bytes.len() {
        let b = bytes[pos];
        if b == b'\n' {
            seen_code_on_line = false;
            pos += 1;
            continue;
        }
        if b == b' ' || b == b'\t' || b == b'\r' {
            pos += 1;
            continue;
        }
        if b == b'b'
            && pos + 1 < bytes.len()
            && bytes[pos + 1] == b'\''
            && (pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_'))
        {
            pos += 2;
            while pos < bytes.len() {
                if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                    pos += 2;
                    continue;
                }
                if bytes[pos] == b'\'' {
                    pos += 1;
                    break;
                }
                pos += 1;
            }
            seen_code_on_line = true;
            continue;
        }
        if b == b'"' {
            pos += 1;
            while pos < bytes.len() {
                if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                    pos += 2;
                    continue;
                }
                if bytes[pos] == b'"' {
                    pos += 1;
                    break;
                }
                pos += 1;
            }
            seen_code_on_line = true;
            continue;
        }
        if b == b'/' && pos + 1 < bytes.len() && bytes[pos + 1] == b'/' {
            let start = pos;
            pos += 2;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            let text = source[start..pos].trim_end().to_string();
            comments.push(Comment {
                start,
                end: pos,
                line: line_of_starts(line_starts, start),
                text,
                trailing: seen_code_on_line,
            });
            continue;
        }
        if b == b'/' && pos + 1 < bytes.len() && bytes[pos + 1] == b'*' {
            let start = pos;
            pos += 2;
            let mut depth = 1usize;
            while pos + 1 < bytes.len() && depth > 0 {
                if bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
                    depth += 1;
                    pos += 2;
                } else if bytes[pos] == b'*' && bytes[pos + 1] == b'/' {
                    depth -= 1;
                    pos += 2;
                } else {
                    pos += 1;
                }
            }
            comments.push(Comment {
                start,
                end: pos,
                line: line_of_starts(line_starts, start),
                text: source[start..pos].to_string(),
                trailing: seen_code_on_line,
            });
            seen_code_on_line = true;
            continue;
        }
        seen_code_on_line = true;
        pos += 1;
    }

    comments
}

fn item_span(item: &Item) -> Span {
    match item {
        Item::Mod(m) => m.span,
        Item::Use(u) => u.span,
        Item::Const(c) => c.span,
        Item::Struct(s) => s.span,
        Item::Enum(e) => e.span,
        Item::Impl(imp) => imp.span,
        Item::Function(f) => f.span,
        Item::ExternBlock(eb) => eb.span,
    }
}

struct Formatter<'a> {
    out: String,
    trivia: Option<TriviaCursor<'a>>,
}

impl<'a> Formatter<'a> {
    fn new() -> Self {
        Self {
            out: String::new(),
            trivia: None,
        }
    }

    fn with_trivia(trivia: TriviaCursor<'a>) -> Self {
        Self {
            out: String::new(),
            trivia: Some(trivia),
        }
    }

    fn has_comment_between(&self, start: usize, end: usize) -> bool {
        self.trivia
            .as_ref()
            .is_some_and(|t| t.has_comment_between(start, end))
    }

    fn emit_leading(
        &mut self,
        node_start: usize,
        prev_end: Option<usize>,
        indent: usize,
        default_blank: bool,
    ) {
        let mut emitted_any = false;
        let mut cursor_end = prev_end;
        loop {
            let next_c = {
                let Some(t) = self.trivia.as_mut() else {
                    break;
                };
                match t.peek() {
                    Some(c) if c.start < node_start => {
                        let need_blank = if let Some(pe) = cursor_end {
                            t.has_blank_between(pe, c.start) || (!emitted_any && default_blank)
                        } else {
                            false
                        };
                        let c = c.clone();
                        t.next += 1;
                        Some((c, need_blank))
                    }
                    _ => None,
                }
            };
            let Some((c, need_blank)) = next_c else {
                break;
            };
            if need_blank {
                self.out.push('\n');
            }
            self.write_indent(indent);
            self.out.push_str(&c.text);
            self.out.push('\n');
            cursor_end = Some(c.end);
            emitted_any = true;
        }
        if emitted_any {
            if let Some(pe) = cursor_end
                && self
                    .trivia
                    .as_ref()
                    .is_some_and(|t| t.has_blank_between(pe, node_start))
            {
                self.out.push('\n');
            }
        } else if let Some(pe) = prev_end {
            let src_blank = self
                .trivia
                .as_ref()
                .is_some_and(|t| t.has_blank_between(pe, node_start));
            if default_blank || src_blank {
                self.out.push('\n');
            }
        }
    }

    fn emit_trailing(&mut self, node_end: usize) -> Option<usize> {
        let t = self.trivia.as_mut()?;
        let line = t.line_of(node_end.saturating_sub(1));
        let c = t.peek()?;
        if c.trailing && c.line == line {
            let text = c.text.clone();
            let end = c.end;
            t.next += 1;
            self.out.push(' ');
            self.out.push_str(&text);
            Some(end)
        } else {
            None
        }
    }

    fn emit_before_close(&mut self, close_offset: usize, prev_end: Option<usize>, indent: usize) {
        let mut cursor_end = prev_end;
        loop {
            let next_c = {
                let Some(t) = self.trivia.as_mut() else {
                    break;
                };
                match t.peek() {
                    Some(c) if c.start < close_offset => {
                        let need_blank =
                            cursor_end.is_some_and(|pe| t.has_blank_between(pe, c.start));
                        let c = c.clone();
                        t.next += 1;
                        Some((c, need_blank))
                    }
                    _ => None,
                }
            };
            let Some((c, need_blank)) = next_c else {
                break;
            };
            if need_blank {
                self.out.push('\n');
            }
            self.write_indent(indent);
            self.out.push_str(&c.text);
            self.out.push('\n');
            cursor_end = Some(c.end);
        }
    }

    fn write_indent(&mut self, level: usize) {
        for _ in 0..level {
            self.out.push_str(INDENT);
        }
    }

    fn format_items(
        &mut self,
        items: &[Item],
        indent: usize,
        initial_prev_end: Option<usize>,
        _end_offset: usize,
    ) -> Option<usize> {
        let mut prev_end = initial_prev_end;
        for (i, item) in items.iter().enumerate() {
            let sp = item_span(item);
            let default_blank = if i > 0 {
                let prev = &items[i - 1];
                !matches!(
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
                )
            } else {
                false
            };
            self.emit_leading(sp.start, prev_end, indent, default_blank);
            self.format_item(item, indent);
            let trail_end = self.emit_trailing(sp.end);
            self.out.push('\n');
            prev_end = Some(trail_end.unwrap_or(sp.end));
        }
        prev_end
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
        if eb.fns.is_empty() && !self.has_comment_between(eb.span.start, eb.span.end) {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        let mut prev_end = None;
        for (i, func) in eb.fns.iter().enumerate() {
            let default_blank = i > 0
                && (has_contracts(&eb.fns[i - 1].contracts) || has_contracts(&func.contracts));
            self.emit_leading(func.span.start, prev_end, indent + 1, default_blank);
            self.format_extern_fn(func, indent + 1);
            let trail_end = self.emit_trailing(func.span.end);
            self.out.push('\n');
            prev_end = Some(trail_end.unwrap_or(func.span.end));
        }
        self.emit_before_close(eb.span.end, prev_end, indent + 1);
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
            Some(items)
                if items.is_empty() && !self.has_comment_between(m.span.start, m.span.end) =>
            {
                self.out.push_str(" {}")
            }
            Some(items) => {
                self.out.push_str(" {\n");
                let last_end = self.format_items(items, indent + 1, None, m.span.end);
                self.emit_before_close(m.span.end, last_end, indent + 1);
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
        if s.fields.is_empty() && !self.has_comment_between(s.span.start, s.span.end) {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        let mut prev_end = None;
        for field in &s.fields {
            self.emit_leading(field.span.start, prev_end, indent + 1, false);
            self.write_indent(indent + 1);
            if field.is_pub {
                self.out.push_str("pub ");
            }
            let _ = write!(self.out, "{}: ", field.name);
            self.format_type(&field.ty);
            self.out.push(',');
            let trail_end = self.emit_trailing(field.span.end);
            self.out.push('\n');
            prev_end = Some(trail_end.unwrap_or(field.span.end));
        }
        self.emit_before_close(s.span.end, prev_end, indent + 1);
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
        if e.variants.is_empty() && !self.has_comment_between(e.span.start, e.span.end) {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        let mut prev_end = None;
        for variant in &e.variants {
            self.emit_leading(variant.span.start, prev_end, indent + 1, false);
            self.write_indent(indent + 1);
            self.out.push_str(&variant.name);
            if let Some(payload) = &variant.payload {
                self.out.push('(');
                self.format_type(payload);
                self.out.push(')');
            }
            self.out.push(',');
            let trail_end = self.emit_trailing(variant.span.end);
            self.out.push('\n');
            prev_end = Some(trail_end.unwrap_or(variant.span.end));
        }
        self.emit_before_close(e.span.end, prev_end, indent + 1);
        self.write_indent(indent);
        self.out.push('}');
    }

    fn format_impl(&mut self, imp: &ImplBlock, indent: usize) {
        self.write_indent(indent);
        self.out.push_str("impl");
        self.format_type_params(&imp.type_params);
        let _ = write!(self.out, " {}", imp.target);
        self.format_type_args(&imp.type_args);
        if imp.methods.is_empty() && !self.has_comment_between(imp.span.start, imp.span.end) {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {\n");
        let mut prev_end = None;
        for (i, method) in imp.methods.iter().enumerate() {
            self.emit_leading(method.span.start, prev_end, indent + 1, i > 0);
            self.format_fn(
                method,
                Some((&imp.target, Some(&imp.type_args))),
                indent + 1,
            );
            let trail_end = self.emit_trailing(method.span.end);
            self.out.push('\n');
            prev_end = Some(trail_end.unwrap_or(method.span.end));
        }
        self.emit_before_close(imp.span.end, prev_end, indent + 1);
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
        let has_pre_body_comment = self.has_comment_between(func.span.start, func.body.span.start);
        if has_c || has_pre_body_comment {
            self.out.push('\n');
            self.emit_before_close(func.body.span.start, None, indent);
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
            if self.has_comment_between(0, clause.span.start) {
                self.emit_before_close(clause.span.start, None, indent + 1);
            }
            self.write_indent(indent + 1);
            self.out.push_str("requires { ");
            self.format_expr(&clause.expr, indent + 1, false);
            self.out.push_str(" }");
            self.emit_trailing(clause.span.end);
        }
        for clause in &contracts.ensures {
            self.out.push('\n');
            if self.has_comment_between(0, clause.span.start) {
                self.emit_before_close(clause.span.start, None, indent + 1);
            }
            self.write_indent(indent + 1);
            self.out.push_str("ensures { ");
            self.format_expr(&clause.expr, indent + 1, false);
            self.out.push_str(" }");
            self.emit_trailing(clause.span.end);
        }
        for clause in &contracts.decreases {
            self.out.push('\n');
            if self.has_comment_between(0, clause.span.start) {
                self.emit_before_close(clause.span.start, None, indent + 1);
            }
            self.write_indent(indent + 1);
            self.out.push_str("decreases { ");
            self.format_expr(&clause.expr, indent + 1, false);
            self.out.push_str(" }");
            self.emit_trailing(clause.span.end);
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
        if block.stmts.is_empty()
            && block.tail.is_none()
            && !self.has_comment_between(block.span.start, block.span.end)
        {
            self.out.push_str("{}");
            return;
        }
        self.out.push('{');
        let mut prev_end = Some(
            self.emit_trailing(block.span.start + 1)
                .unwrap_or(block.span.start),
        );
        self.out.push('\n');
        let last_idx = block.stmts.len().saturating_sub(1);
        for (i, stmt) in block.stmts.iter().enumerate() {
            self.emit_leading(stmt.span.start, prev_end, indent + 1, false);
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
            let trail_end = self.emit_trailing(stmt.span.end);
            self.out.push('\n');
            prev_end = Some(trail_end.unwrap_or(stmt.span.end));
        }
        if let Some(tail) = &block.tail {
            self.emit_leading(tail.span.start, prev_end, indent + 1, false);
            self.write_indent(indent + 1);
            self.format_expr(tail, indent + 1, false);
            let trail_end = self.emit_trailing(tail.span.end);
            self.out.push('\n');
            prev_end = Some(trail_end.unwrap_or(tail.span.end));
        }
        self.emit_before_close(block.span.end, prev_end, indent + 1);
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
                    if self.has_comment_between(0, clause.span.start) {
                        self.emit_before_close(clause.span.start, None, indent + 1);
                    }
                    self.write_indent(indent + 1);
                    self.out.push_str("invariant { ");
                    self.format_expr(&clause.expr, indent + 1, false);
                    self.out.push_str(" }");
                    self.emit_trailing(clause.span.end);
                }
                for clause in decreases {
                    self.out.push('\n');
                    if self.has_comment_between(0, clause.span.start) {
                        self.emit_before_close(clause.span.start, None, indent + 1);
                    }
                    self.write_indent(indent + 1);
                    self.out.push_str("decreases { ");
                    self.format_expr(&clause.expr, indent + 1, false);
                    self.out.push_str(" }");
                    self.emit_trailing(clause.span.end);
                }
                let has_pre_body = self.has_comment_between(stmt.span.start, body.span.start);
                if has_clauses || has_pre_body {
                    self.out.push('\n');
                    self.emit_before_close(body.span.start, None, indent);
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
                    if self.has_comment_between(0, clause.span.start) {
                        self.emit_before_close(clause.span.start, None, indent + 1);
                    }
                    self.write_indent(indent + 1);
                    self.out.push_str("invariant { ");
                    self.format_expr(&clause.expr, indent + 1, false);
                    self.out.push_str(" }");
                    self.emit_trailing(clause.span.end);
                }
                let has_pre_body = self.has_comment_between(stmt.span.start, body.span.start);
                if !invariants.is_empty() || has_pre_body {
                    self.out.push('\n');
                    self.emit_before_close(body.span.start, None, indent);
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
            ExprKind::ByteLit(b) => self.format_byte_lit(*b),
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
                    if self.has_comment_between(then_block.span.end, else_expr.span.start) {
                        self.out.push('\n');
                        self.emit_before_close(
                            else_expr.span.start,
                            Some(then_block.span.end),
                            indent,
                        );
                        self.write_indent(indent);
                        self.out.push_str("else ");
                    } else {
                        self.out.push_str(" else ");
                    }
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
                let mut prev_end = None;
                for arm in arms {
                    self.emit_leading(arm.span.start, prev_end, indent + 1, false);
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
                    let trail_end = self.emit_trailing(arm.span.end);
                    self.out.push('\n');
                    prev_end = Some(trail_end.unwrap_or(arm.span.end));
                }
                self.emit_before_close(expr.span.end, prev_end, indent + 1);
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
            PatternKind::ByteLit(b) => self.format_byte_lit(*b),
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

    fn format_byte_lit(&mut self, b: u8) {
        self.out.push_str("b'");
        match b {
            b'\\' => self.out.push_str("\\\\"),
            b'\'' => self.out.push_str("\\'"),
            b'\n' => self.out.push_str("\\n"),
            b'\r' => self.out.push_str("\\r"),
            b'\t' => self.out.push_str("\\t"),
            b'\0' => self.out.push_str("\\0"),
            0x20..=0x7E => self.out.push(b as char),
            other => {
                let _ = write!(self.out, "\\x{other:02x}");
            }
        }
        self.out.push('\'');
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
