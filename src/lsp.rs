use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use crate::ast::{Item, Program};
use crate::cert::escape_json_str;
use crate::span::{Diagnostic, Span};
use crate::verifier::{FnVerifySummary, VerificationReport};

/// Runs the Rattle-ARM Language Server over stdio using LSP JSON-RPC framing.
pub fn run_lsp() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_lsp_io(stdin.lock(), stdout.lock())
}

/// Runs the Language Server over arbitrary `BufRead` / `Write` streams.
pub fn run_lsp_io<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> Result<(), String> {
    let mut server = LspServer::default();
    while let Some(msg) = read_lsp_message(&mut reader)? {
        if server.handle_message(msg, &mut writer)? {
            break;
        }
    }
    Ok(())
}

#[derive(Default)]
struct DocState {
    text: String,
    ast: Option<Program>,
    report: Option<VerificationReport>,
}

#[derive(Default)]
struct LspServer {
    docs: HashMap<String, DocState>,
    shutdown_requested: bool,
}

impl LspServer {
    /// Handles a single JSON-RPC message. Returns `Ok(true)` on `exit`.
    fn handle_message<W: Write>(&mut self, msg: Json, writer: &mut W) -> Result<bool, String> {
        let Some(method) = msg.get("method").and_then(Json::as_str) else {
            return Ok(false);
        };
        let id = msg.get("id").cloned();
        let params = msg.get("params");

        if self.shutdown_requested && method != "exit" {
            if let Some(req_id) = id {
                write_error_response(writer, req_id, -32600, "server is shutting down")?;
            }
            return Ok(false);
        }

        match method {
            "initialize" => {
                let result = Json::obj(vec![
                    (
                        "capabilities",
                        Json::obj(vec![
                            ("textDocumentSync", Json::Int(1)),
                            ("hoverProvider", Json::Bool(true)),
                            ("documentSymbolProvider", Json::Bool(true)),
                        ]),
                    ),
                    (
                        "serverInfo",
                        Json::obj(vec![
                            ("name", Json::str("rattlec")),
                            ("version", Json::str(env!("CARGO_PKG_VERSION"))),
                        ]),
                    ),
                ]);
                if let Some(req_id) = id {
                    write_response(writer, req_id, result)?;
                }
            }
            "initialized" => {}
            "shutdown" => {
                self.shutdown_requested = true;
                if let Some(req_id) = id {
                    write_response(writer, req_id, Json::Null)?;
                }
            }
            "exit" => {
                return Ok(true);
            }
            "textDocument/didOpen" => {
                if let Some(td) = params.and_then(|p| p.get("textDocument"))
                    && let (Some(uri), Some(text)) = (
                        td.get("uri").and_then(Json::as_str),
                        td.get("text").and_then(Json::as_str),
                    )
                {
                    self.analyze_and_publish(uri, text.to_string(), writer)?;
                }
            }
            "textDocument/didChange" => {
                if let Some(p) = params
                    && let Some(uri) = p
                        .get("textDocument")
                        .and_then(|td| td.get("uri"))
                        .and_then(Json::as_str)
                    && let Some(changes) = p.get("contentChanges").and_then(Json::as_array)
                    && let Some(last_text) = changes
                        .iter()
                        .rev()
                        .find_map(|c| c.get("text").and_then(Json::as_str))
                {
                    self.analyze_and_publish(uri, last_text.to_string(), writer)?;
                }
            }
            "textDocument/didSave" => {
                if let Some(p) = params
                    && let Some(uri) = p
                        .get("textDocument")
                        .and_then(|td| td.get("uri"))
                        .and_then(Json::as_str)
                {
                    let text = p
                        .get("text")
                        .and_then(Json::as_str)
                        .map(str::to_string)
                        .or_else(|| self.docs.get(uri).map(|d| d.text.clone()))
                        .or_else(|| {
                            uri_to_path(uri).and_then(|path| std::fs::read_to_string(path).ok())
                        });
                    if let Some(text) = text {
                        self.analyze_and_publish(uri, text, writer)?;
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|td| td.get("uri"))
                    .and_then(Json::as_str)
                {
                    self.docs.remove(uri);
                    publish_diagnostics(writer, uri, Vec::new())?;
                }
            }
            "textDocument/hover" => {
                let result = params
                    .and_then(|p| self.compute_hover(p))
                    .unwrap_or(Json::Null);
                if let Some(req_id) = id {
                    write_response(writer, req_id, result)?;
                }
            }
            "textDocument/documentSymbol" => {
                let symbols = params
                    .and_then(|p| self.compute_document_symbols(p))
                    .unwrap_or_default();
                if let Some(req_id) = id {
                    write_response(writer, req_id, Json::Array(symbols))?;
                }
            }
            _ => {
                if let Some(req_id) = id {
                    write_error_response(
                        writer,
                        req_id,
                        -32601,
                        &format!("method not found: {method}"),
                    )?;
                }
            }
        }

        Ok(false)
    }

    fn analyze_and_publish<W: Write>(
        &mut self,
        uri: &str,
        text: String,
        writer: &mut W,
    ) -> Result<(), String> {
        let base_dir = uri_to_base_dir(uri);
        let ast = crate::parser::parse(&text).ok();
        let (report, diagnostics) =
            match crate::check_source_with_dir(&text, base_dir.as_deref(), false) {
                Ok((_, report)) => (report, Vec::new()),
                Err(diag) => (None, vec![diagnostic_to_json(&text, &diag)]),
            };

        self.docs
            .insert(uri.to_string(), DocState { text, ast, report });
        publish_diagnostics(writer, uri, diagnostics)
    }

    fn compute_hover(&self, params: &Json) -> Option<Json> {
        let uri = params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)?;
        let pos = params.get("position")?;
        let line = pos.get("line").and_then(Json::as_u32)?;
        let character = pos.get("character").and_then(Json::as_u32)?;

        let doc = self.docs.get(uri)?;
        let (ident, qualified) = ident_at_position(&doc.text, line, character)?;

        let markdown = self.lookup_hover_markdown(doc, &ident, qualified.as_deref())?;
        Some(Json::obj(vec![(
            "contents",
            Json::obj(vec![
                ("kind", Json::str("markdown")),
                ("value", Json::str(&markdown)),
            ]),
        )]))
    }

    fn lookup_hover_markdown(
        &self,
        doc: &DocState,
        ident: &str,
        qualified: Option<&str>,
    ) -> Option<String> {
        let find_verify = |name: &str| -> Option<&FnVerifySummary> {
            doc.report
                .as_ref()
                .and_then(|r| r.functions.iter().find(|f| f.name == name))
        };

        if let Some(ast) = &doc.ast
            && let Some(md) = lookup_items_hover(&ast.items, ident, qualified, &find_verify)
        {
            return Some(md);
        }

        // Fall back to verified functions imported from stdlib or submodules.
        if let Some(report) = &doc.report {
            let summary = qualified
                .and_then(|q| report.functions.iter().find(|f| f.name == q))
                .or_else(|| {
                    report.functions.iter().find(|f| {
                        f.name == ident
                            || f.name.rsplit("::").next().is_some_and(|tail| tail == ident)
                    })
                });
            if let Some(s) = summary {
                let total_attr = if s.is_total { "#[total]\n" } else { "" };
                let header = format!("{total_attr}fn {}", s.name);
                return Some(render_fn_hover(&header, Some(s)));
            }
        }

        None
    }

    fn compute_document_symbols(&self, params: &Json) -> Option<Vec<Json>> {
        let uri = params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)?;
        let doc = self.docs.get(uri)?;
        let ast = doc.ast.as_ref()?;

        let mut symbols = Vec::new();
        collect_item_symbols(&doc.text, &ast.items, &mut symbols);
        Some(symbols)
    }
}

fn lookup_items_hover<'a, F>(
    items: &[Item],
    ident: &str,
    qualified: Option<&str>,
    find_verify: &F,
) -> Option<String>
where
    F: Fn(&str) -> Option<&'a FnVerifySummary>,
{
    for item in items {
        match item {
            Item::Function(func) if func.name == ident => {
                let sig = crate::fmt::format_fn_header(func, None);
                return Some(render_fn_hover(&sig, find_verify(&func.name)));
            }
            Item::Impl(imp) => {
                for method in &imp.methods {
                    let qname = format!("{}::{}", imp.target, method.name);
                    if method.name == ident || qualified == Some(qname.as_str()) {
                        let sig = crate::fmt::format_fn_header(method, Some(&imp.target));
                        return Some(render_fn_hover(&sig, find_verify(&qname)));
                    }
                }
            }
            Item::Struct(s) if s.name == ident => {
                let body = crate::fmt::format_struct_def(s);
                return Some(format!("```rattle\n{body}\n```"));
            }
            Item::Enum(e) if e.name == ident => {
                let body = crate::fmt::format_enum_def(e);
                return Some(format!("```rattle\n{body}\n```"));
            }
            Item::Const(c) if c.name == ident => {
                let body = crate::fmt::format_const_def(c);
                return Some(format!("```rattle\n{body}\n```"));
            }
            Item::ExternBlock(eb) => {
                for f in &eb.fns {
                    if f.name == ident || qualified == Some(f.name.as_str()) {
                        let params: Vec<String> = f
                            .params
                            .iter()
                            .map(|p| {
                                let m = if p.mutable { "mut " } else { "" };
                                format!("{m}{}: {}", p.name, format_type_brief(&p.ty))
                            })
                            .collect();
                        let ret = f
                            .ret_ty
                            .as_ref()
                            .map(|t| format!(" -> {}", format_type_brief(t)))
                            .unwrap_or_default();
                        let vis = if f.is_pub { "pub " } else { "" };
                        let sig = format!(
                            "extern \"{}\" {{ {vis}fn {}({}){ret}; }}",
                            eb.abi,
                            f.name,
                            params.join(", ")
                        );
                        return Some(format!("```rattle\n{sig}\n```"));
                    }
                }
            }
            Item::Mod(m) => {
                if let Some(inline) = &m.inline_items
                    && let Some(md) = lookup_items_hover(inline, ident, qualified, find_verify)
                {
                    return Some(md);
                }
            }
            _ => {}
        }
    }
    None
}

fn collect_item_symbols(source: &str, items: &[Item], out: &mut Vec<Json>) {
    for item in items {
        match item {
            Item::Function(f) => {
                out.push(make_symbol(source, &f.name, 12, f.span, None));
            }
            Item::Struct(s) => {
                let children: Vec<Json> = s
                    .fields
                    .iter()
                    .map(|field| make_symbol(source, &field.name, 8, field.span, None))
                    .collect();
                out.push(make_symbol(source, &s.name, 23, s.span, Some(children)));
            }
            Item::Enum(e) => {
                let children: Vec<Json> = e
                    .variants
                    .iter()
                    .map(|v| make_symbol(source, &v.name, 22, v.span, None))
                    .collect();
                out.push(make_symbol(source, &e.name, 10, e.span, Some(children)));
            }
            Item::Const(c) => {
                out.push(make_symbol(source, &c.name, 14, c.span, None));
            }
            Item::Mod(m) => {
                let children = m.inline_items.as_ref().map(|inline| {
                    let mut nested = Vec::new();
                    collect_item_symbols(source, inline, &mut nested);
                    nested
                });
                out.push(make_symbol(source, &m.name, 2, m.span, children));
            }
            Item::Impl(imp) => {
                for method in &imp.methods {
                    let name = format!("{}::{}", imp.target, method.name);
                    out.push(make_symbol(source, &name, 6, method.span, None));
                }
            }
            Item::ExternBlock(eb) => {
                for f in &eb.fns {
                    out.push(make_symbol(source, &f.name, 12, f.span, None));
                }
            }
            Item::Use(_) => {}
        }
    }
}

fn render_fn_hover(signature: &str, summary: Option<&FnVerifySummary>) -> String {
    let mut out = format!("```rattle\n{signature}\n```");
    if let Some(s) = summary {
        let total = if s.is_total { ", total" } else { "" };
        out.push_str(&format!(
            "\n\n**Verified{total}**: {} obligations proved, {} bounds checks eliminated, {} div checks eliminated",
            s.obligations_proved, s.bounds_checks_eliminated, s.div_checks_eliminated
        ));
        if !s.trusted_assumptions.is_empty() {
            out.push_str(&format!(
                "\n\nTrusted assumptions (unsafe): {}",
                s.trusted_assumptions.len()
            ));
        }
        if !s.ffi_calls.is_empty() {
            out.push_str(&format!(
                "\n\nFFI calls (extern \"C\"): {}",
                s.ffi_calls.len()
            ));
        }
    }
    out
}

fn format_type_brief(ty: &crate::ast::TypeExpr) -> String {
    use crate::ast::{ArrayLen, TypeExprKind};
    match &ty.kind {
        TypeExprKind::Unit => "()".to_string(),
        TypeExprKind::Named(n) => n.clone(),
        TypeExprKind::Generic(n, args) => {
            let inner: Vec<String> = args.iter().map(format_type_brief).collect();
            format!("{n}<{}>", inner.join(", "))
        }
        TypeExprKind::Array(elem, len) => {
            let l = match len {
                ArrayLen::Lit(n) => n.to_string(),
                ArrayLen::Const(c) => c.clone(),
            };
            format!("[{}; {l}]", format_type_brief(elem))
        }
        TypeExprKind::Ref { inner, mutable } => {
            if *mutable {
                format!("&mut {}", format_type_brief(inner))
            } else {
                format!("&{}", format_type_brief(inner))
            }
        }
        TypeExprKind::SliceRef { elem, mutable } => {
            if *mutable {
                format!("&mut [{}]", format_type_brief(elem))
            } else {
                format!("&[{}]", format_type_brief(elem))
            }
        }
    }
}

fn make_symbol(
    source: &str,
    name: &str,
    kind: i64,
    span: Span,
    children: Option<Vec<Json>>,
) -> Json {
    let range = span_to_lsp_range(source, span);
    let sel_span = find_name_span_in(source, span, name).unwrap_or(span);
    let selection_range = span_to_lsp_range(source, sel_span);

    let mut fields = vec![
        ("name", Json::str(name)),
        ("kind", Json::Int(kind)),
        ("range", range),
        ("selectionRange", selection_range),
    ];
    if let Some(ch) = children
        && !ch.is_empty()
    {
        fields.push(("children", Json::Array(ch)));
    }
    Json::obj(fields)
}

fn find_name_span_in(source: &str, span: Span, name: &str) -> Option<Span> {
    let needle = name.rsplit("::").next().unwrap_or(name);
    let start = clamp_char_boundary(source, span.start);
    let end = clamp_char_boundary(source, span.end).max(start);
    let slice = &source[start..end];
    let mut search_from = 0;
    while let Some(rel) = slice[search_from..].find(needle) {
        let abs_rel = search_from + rel;
        let before_ok = abs_rel == 0 || !is_ident_byte(slice.as_bytes()[abs_rel - 1]);
        let after = abs_rel + needle.len();
        let after_ok = after >= slice.len() || !is_ident_byte(slice.as_bytes()[after]);
        if before_ok && after_ok {
            return Some(Span::new(start + abs_rel, start + after));
        }
        search_from = abs_rel + 1;
    }
    None
}

fn diagnostic_to_json(source: &str, diag: &Diagnostic) -> Json {
    let (range, prefix) = match (diag.source.as_deref(), diag.span) {
        (Some(file), Some(span)) => {
            let (line, col, _) = crate::span::line_col(&file.content, span.start);
            (
                range_json((0, 0), (0, 0)),
                format!("{}:{line}:{col}: ", file.name),
            )
        }
        (Some(file), None) => (range_json((0, 0), (0, 0)), format!("{}: ", file.name)),
        (None, Some(span)) => (span_to_lsp_range(source, span), String::new()),
        (None, None) => (range_json((0, 0), (0, 0)), String::new()),
    };
    let mut message = format!("{prefix}{}", diag.message);
    for note in &diag.notes {
        message.push_str("\nnote: ");
        message.push_str(note);
    }
    Json::obj(vec![
        ("range", range),
        ("severity", Json::Int(1)),
        ("code", Json::str(&diag.stage.to_string())),
        ("source", Json::str("rattlec")),
        ("message", Json::str(&message)),
    ])
}

fn publish_diagnostics<W: Write>(
    writer: &mut W,
    uri: &str,
    diagnostics: Vec<Json>,
) -> Result<(), String> {
    let notif = Json::obj(vec![
        ("jsonrpc", Json::str("2.0")),
        ("method", Json::str("textDocument/publishDiagnostics")),
        (
            "params",
            Json::obj(vec![
                ("uri", Json::str(uri)),
                ("diagnostics", Json::Array(diagnostics)),
            ]),
        ),
    ]);
    write_lsp_message(writer, &notif)
}

fn write_response<W: Write>(writer: &mut W, id: Json, result: Json) -> Result<(), String> {
    let resp = Json::obj(vec![
        ("jsonrpc", Json::str("2.0")),
        ("id", id),
        ("result", result),
    ]);
    write_lsp_message(writer, &resp)
}

fn write_error_response<W: Write>(
    writer: &mut W,
    id: Json,
    code: i64,
    message: &str,
) -> Result<(), String> {
    let resp = Json::obj(vec![
        ("jsonrpc", Json::str("2.0")),
        ("id", id),
        (
            "error",
            Json::obj(vec![
                ("code", Json::Int(code)),
                ("message", Json::str(message)),
            ]),
        ),
    ]);
    write_lsp_message(writer, &resp)
}

fn read_lsp_message<R: BufRead>(reader: &mut R) -> Result<Option<Json>, String> {
    let mut content_length: Option<usize> = None;
    let mut saw_any_header = false;
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("failed to read LSP header: {e}"))?;
        if n == 0 {
            if !saw_any_header {
                return Ok(None);
            }
            return Err("unexpected EOF while reading LSP headers".to_string());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if saw_any_header {
                break;
            }
            continue;
        }
        saw_any_header = true;
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("Content-Length")
        {
            let len = value
                .trim()
                .parse::<usize>()
                .map_err(|e| format!("invalid Content-Length header: {e}"))?;
            content_length = Some(len);
        }
    }

    let len = content_length.ok_or_else(|| "missing Content-Length header".to_string())?;
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .map_err(|e| format!("failed to read LSP body ({len} bytes): {e}"))?;
    let text = String::from_utf8(body).map_err(|e| format!("LSP body is not valid UTF-8: {e}"))?;
    let json = parse_json(&text)?;
    Ok(Some(json))
}

fn write_lsp_message<W: Write>(writer: &mut W, msg: &Json) -> Result<(), String> {
    let body = msg.to_compact_string();
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)
        .map_err(|e| format!("failed to write LSP message: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("failed to flush LSP stream: {e}"))
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let raw = uri
        .strip_prefix("file://localhost")
        .or_else(|| uri.strip_prefix("file://"))?;
    let decoded = percent_decode(raw)?;
    Some(PathBuf::from(decoded))
}

fn uri_to_base_dir(uri: &str) -> Option<PathBuf> {
    uri_to_path(uri)?.parent().map(Path::to_path_buf)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn span_to_lsp_range(source: &str, span: Span) -> Json {
    let start = byte_offset_to_lsp_pos(source, span.start);
    let end = byte_offset_to_lsp_pos(source, span.end.max(span.start));
    range_json(start, end)
}

fn range_json(start: (u32, u32), end: (u32, u32)) -> Json {
    Json::obj(vec![
        (
            "start",
            Json::obj(vec![
                ("line", Json::Int(i64::from(start.0))),
                ("character", Json::Int(i64::from(start.1))),
            ]),
        ),
        (
            "end",
            Json::obj(vec![
                ("line", Json::Int(i64::from(end.0))),
                ("character", Json::Int(i64::from(end.1))),
            ]),
        ),
    ])
}

fn clamp_char_boundary(source: &str, offset: usize) -> usize {
    let mut clamped = offset.min(source.len());
    while clamped > 0 && !source.is_char_boundary(clamped) {
        clamped -= 1;
    }
    clamped
}

fn byte_offset_to_lsp_pos(source: &str, byte_offset: usize) -> (u32, u32) {
    let clamped = clamp_char_boundary(source, byte_offset);
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (idx, &b) in source.as_bytes()[..clamped].iter().enumerate() {
        if b == b'\n' {
            line += 1;
            line_start = idx + 1;
        }
    }
    let col_utf16: usize = source[line_start..clamped]
        .chars()
        .map(char::len_utf16)
        .sum();
    (line, col_utf16 as u32)
}

fn ident_at_position(
    source: &str,
    target_line: u32,
    target_char: u32,
) -> Option<(String, Option<String>)> {
    let line_str = source.split('\n').nth(target_line as usize)?;
    let line_str = line_str.strip_suffix('\r').unwrap_or(line_str);

    // Map UTF-16 column to byte index within `line_str`.
    let mut utf16 = 0u32;
    let mut byte_idx = line_str.len();
    for (idx, ch) in line_str.char_indices() {
        if utf16 >= target_char {
            byte_idx = idx;
            break;
        }
        utf16 += ch.len_utf16() as u32;
    }

    let bytes = line_str.as_bytes();
    let probe = if byte_idx < bytes.len() && is_ident_byte(bytes[byte_idx]) {
        byte_idx
    } else if byte_idx > 0 && is_ident_byte(bytes[byte_idx - 1]) {
        byte_idx - 1
    } else {
        return None;
    };

    let mut start = probe;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = probe + 1;
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    let ident = line_str[start..end].to_string();

    // Also capture optional `path::to::ident` prefix for module/impl resolution.
    let mut qstart = start;
    while qstart >= 2 && &bytes[qstart - 2..qstart] == b"::" {
        let mut seg_start = qstart - 2;
        if seg_start == 0 || !is_ident_byte(bytes[seg_start - 1]) {
            break;
        }
        while seg_start > 0 && is_ident_byte(bytes[seg_start - 1]) {
            seg_start -= 1;
        }
        qstart = seg_start;
    }
    let qualified = if qstart < start {
        Some(line_str[qstart..end].to_string())
    } else {
        None
    };

    Some((ident, qualified))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

// ---------------------------------------------------------------------------
// Minimal self-contained JSON value, parser, and compact serializer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn str(s: &str) -> Self {
        Json::Str(s.to_string())
    }

    fn obj(entries: Vec<(&str, Json)>) -> Self {
        Json::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_u32(&self) -> Option<u32> {
        match self {
            Json::Int(n) => u32::try_from(*n).ok(),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    fn to_compact_string(&self) -> String {
        let mut out = String::new();
        self.write_compact(&mut out);
        out
    }

    fn write_compact(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => out.push_str(&n.to_string()),
            Json::Float(n) => out.push_str(&n.to_string()),
            Json::Str(s) => {
                out.push('"');
                out.push_str(&escape_json_str(s));
                out.push('"');
            }
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_compact(out);
                }
                out.push(']');
            }
            Json::Object(entries) => {
                out.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push('"');
                    out.push_str(&escape_json_str(k));
                    out.push_str("\":");
                    v.write_compact(out);
                }
                out.push('}');
            }
        }
    }
}

fn parse_json(input: &str) -> Result<Json, String> {
    let mut parser = JsonParser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let val = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(format!("trailing bytes in JSON at offset {}", parser.pos));
    }
    Ok(val)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b't') => self.expect_literal(b"true", Json::Bool(true)),
            Some(b'f') => self.expect_literal(b"false", Json::Bool(false)),
            Some(b'n') => self.expect_literal(b"null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(format!(
                "unexpected JSON token '{}' at offset {}",
                b as char, self.pos
            )),
            None => Err("unexpected end of JSON input".to_string()),
        }
    }

    fn expect_literal(&mut self, lit: &[u8], val: Json) -> Result<Json, String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("invalid JSON literal at offset {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<Json, String> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected JSON object key at offset {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!(
                    "expected ':' in JSON object at offset {}",
                    self.pos
                ));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    return Err(format!(
                        "expected ',' or '}}' in JSON object at offset {}",
                        self.pos
                    ));
                }
            }
        }
        Ok(Json::Object(entries))
    }

    fn parse_array(&mut self) -> Result<Json, String> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    return Err(format!(
                        "expected ',' or ']' in JSON array at offset {}",
                        self.pos
                    ));
                }
            }
        }
        Ok(Json::Array(items))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // '"'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos >= self.bytes.len() {
                    return Err("unterminated JSON string escape".to_string());
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes[self.pos..].starts_with(b"\\u")
                        {
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let combined = 0x10000
                                    + (((u32::from(code) - 0xD800) << 10)
                                        | (u32::from(low) - 0xDC00));
                                if let Some(ch) = char::from_u32(combined) {
                                    out.push(ch);
                                }
                            }
                        } else if let Some(ch) = char::from_u32(u32::from(code)) {
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(format!("invalid JSON escape '\\{}'", other as char));
                    }
                }
            } else {
                let s = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|e| format!("invalid UTF-8 in JSON string: {e}"))?;
                let ch = s.chars().next().ok_or("unexpected EOF in JSON string")?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("truncated \\uXXXX escape in JSON string".to_string());
        }
        let mut val = 0u16;
        for i in 0..4 {
            let d = hex_val(self.bytes[self.pos + i])
                .ok_or_else(|| "invalid hex digit in \\uXXXX escape".to_string())?;
            val = (val << 4) | u16::from(d);
        }
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while let Some(b) = self.peek() {
            match b {
                b'0'..=b'9' => self.pos += 1,
                b'.' | b'e' | b'E' | b'+' | b'-' if self.pos > start => {
                    is_float = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|e| format!("invalid number slice: {e}"))?;
        if !is_float && let Ok(i) = text.parse::<i64>() {
            return Ok(Json::Int(i));
        }
        let f = text
            .parse::<f64>()
            .map_err(|e| format!("invalid JSON number '{text}': {e}"))?;
        Ok(Json::Float(f))
    }
}
