use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use crate::ast::{Block, Expr, ExprKind, Item, Program, StmtKind, TypeExpr, TypeExprKind};
use crate::cert::escape_json_str;
use crate::span::{Diagnostic, Span};
use crate::stdlib::{STD_MODULE_NAMES, get_std_module};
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

#[derive(Clone)]
struct ExternalMod {
    name: String,
    path: PathBuf,
    uri: String,
    text: String,
    ast: Program,
}

#[derive(Default)]
struct DocState {
    text: String,
    ast: Option<Program>,
    last_good_ast: Option<Program>,
    report: Option<VerificationReport>,
    ext_mods: Vec<ExternalMod>,
    last_good_ext_mods: Vec<ExternalMod>,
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
                            ("definitionProvider", Json::Bool(true)),
                            (
                                "completionProvider",
                                Json::obj(vec![(
                                    "triggerCharacters",
                                    Json::Array(vec![Json::str("."), Json::str(":")]),
                                )]),
                            ),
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
            "textDocument/definition" => {
                let result = params
                    .and_then(|p| self.compute_definition(p))
                    .unwrap_or(Json::Null);
                if let Some(req_id) = id {
                    write_response(writer, req_id, result)?;
                }
            }
            "textDocument/completion" => {
                let items = params
                    .and_then(|p| self.compute_completion(p))
                    .unwrap_or_default();
                if let Some(req_id) = id {
                    write_response(writer, req_id, Json::Array(items))?;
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
        let ext_mods = match (&ast, base_dir.as_deref()) {
            (Some(prog), Some(dir)) => load_external_mods(prog, dir),
            _ => Vec::new(),
        };
        let (last_good_ast, last_good_ext_mods) = if ast.is_some() {
            (ast.clone(), ext_mods.clone())
        } else if let Some(prev) = self.docs.get(uri) {
            (prev.last_good_ast.clone(), prev.last_good_ext_mods.clone())
        } else {
            (None, Vec::new())
        };
        let (report, diagnostics) =
            match crate::check_source_with_dir(&text, base_dir.as_deref(), false) {
                Ok((_, report)) => (report, Vec::new()),
                Err(diag) => (None, vec![diagnostic_to_json(&text, &diag)]),
            };

        self.docs.insert(
            uri.to_string(),
            DocState {
                text,
                ast,
                last_good_ast,
                report,
                ext_mods,
                last_good_ext_mods,
            },
        );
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

    fn compute_definition(&self, params: &Json) -> Option<Json> {
        let uri = params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)?;
        let pos = params.get("position")?;
        let line = pos.get("line").and_then(Json::as_u32)?;
        let character = pos.get("character").and_then(Json::as_u32)?;

        let doc = self.docs.get(uri)?;
        let ast = doc.ast.as_ref()?;
        let (ident, qualified) = ident_at_position(&doc.text, line, character)?;

        // Check `mod foo;` click pointing directly to external module file.
        if qualified.is_none()
            && let Some(em) = doc.ext_mods.iter().find(|m| m.name == ident)
            && ast
                .items
                .iter()
                .any(|it| matches!(it, Item::Mod(m) if m.name == ident && m.inline_items.is_none()))
        {
            return Some(location_json(&em.uri, range_json((0, 0), (0, 0))));
        }

        // Resolve `path::to::sym` first (e.g. `parser::analyze_csv`, `Pair::new`).
        if let Some(q) = &qualified {
            let segs: Vec<&str> = q.split("::").collect();
            if segs.len() >= 2 {
                let first = segs[0];
                let last = *segs.last().unwrap();
                if let Some(em) = doc.ext_mods.iter().find(|m| m.name == first) {
                    let target_type = (segs.len() >= 3).then_some(segs[segs.len() - 2]);
                    if let Some(loc) =
                        find_def_in_items(&em.uri, &em.text, &em.ast.items, last, target_type)
                    {
                        return Some(loc);
                    }
                }
                let type_hint = segs[segs.len() - 2];
                if let Some(loc) =
                    find_def_in_items(uri, &doc.text, &ast.items, last, Some(type_hint))
                {
                    return Some(loc);
                }
                for em in &doc.ext_mods {
                    if let Some(loc) =
                        find_def_in_items(&em.uri, &em.text, &em.ast.items, last, Some(type_hint))
                    {
                        return Some(loc);
                    }
                }
            }
        }

        // Receiver-typed method resolution inside enclosing function (e.g. `stats.foo()`).
        let cursor_off = lsp_pos_to_byte_offset(&doc.text, line, character);
        let recv_type = receiver_before_dot(&doc.text, line, character)
            .and_then(|recv| infer_local_type(ast, cursor_off, &recv));
        if let Some(ty_name) = &recv_type {
            if let Some(loc) =
                find_def_in_items(uri, &doc.text, &ast.items, &ident, Some(ty_name.as_str()))
            {
                return Some(loc);
            }
            for em in &doc.ext_mods {
                if let Some(loc) = find_def_in_items(
                    &em.uri,
                    &em.text,
                    &em.ast.items,
                    &ident,
                    Some(ty_name.as_str()),
                ) {
                    return Some(loc);
                }
            }
        }

        // Check `use mod::{sym as alias}` / `use mod::sym` / `use mod::*;` imports.
        let (exact_imports, glob_mods) = collect_use_targets(&ast.items);
        if let Some((mod_path, orig_name)) = exact_imports.get(&ident)
            && let Some(em) = find_ext_mod(&doc.ext_mods, mod_path)
            && let Some(loc) = find_def_in_items(&em.uri, &em.text, &em.ast.items, orig_name, None)
        {
            return Some(loc);
        }

        // Search current file definitions (functions, structs, enums, consts, methods, inline mods).
        if let Some(loc) = find_def_in_items(uri, &doc.text, &ast.items, &ident, None) {
            return Some(loc);
        }

        // Search glob-imported modules, then all loaded external modules.
        for gmod in &glob_mods {
            if let Some(em) = find_ext_mod(&doc.ext_mods, gmod)
                && let Some(loc) = find_def_in_items(&em.uri, &em.text, &em.ast.items, &ident, None)
            {
                return Some(loc);
            }
        }
        for em in &doc.ext_mods {
            if let Some(loc) = find_def_in_items(&em.uri, &em.text, &em.ast.items, &ident, None) {
                return Some(loc);
            }
        }

        None
    }

    fn compute_completion(&self, params: &Json) -> Option<Vec<Json>> {
        let uri = params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)?;
        let pos = params.get("position")?;
        let line = pos.get("line").and_then(Json::as_u32)?;
        let character = pos.get("character").and_then(Json::as_u32)?;

        let doc = self.docs.get(uri)?;
        let prefix = line_prefix_at_utf16(&doc.text, line, character)?;
        let comp_ast = doc.ast.as_ref().or(doc.last_good_ast.as_ref());
        let comp_ext_mods = if doc.ast.is_some() {
            &doc.ext_mods
        } else {
            &doc.last_good_ext_mods
        };
        let mut items = Vec::new();
        let mut seen = HashSet::new();

        // 1. Path completion after `::` (e.g. `std::`, `std::string::`, `parser::`, `Option::`)
        if let Some((path_prefix, partial)) = split_colon_completion(prefix) {
            if path_prefix == "std" {
                for &m in STD_MODULE_NAMES {
                    push_completion(
                        &mut items,
                        &mut seen,
                        m,
                        9,
                        Some(&format!("std::{m}")),
                        partial,
                    );
                }
                return Some(items);
            }
            if let Some(std_name) = path_prefix.strip_prefix("std::")
                && let Some(std_src) = get_std_module(std_name)
                && let Ok(std_ast) = crate::parser::parse(std_src)
            {
                collect_pub_path_completions(&std_ast.items, partial, &mut items, &mut seen);
                return Some(items);
            }
            let last_seg = path_prefix.rsplit("::").next().unwrap_or(path_prefix);
            if let Some(em) = comp_ext_mods.iter().find(|m| m.name == last_seg) {
                collect_pub_path_completions(&em.ast.items, partial, &mut items, &mut seen);
                return Some(items);
            }
            if let Some(ast) = comp_ast {
                collect_type_path_completions(&ast.items, last_seg, partial, &mut items, &mut seen);
            }
            for em in comp_ext_mods {
                collect_type_path_completions(
                    &em.ast.items,
                    last_seg,
                    partial,
                    &mut items,
                    &mut seen,
                );
            }
            if let Some(ast) = comp_ast {
                for std_mod in imported_std_modules(&ast.items) {
                    if let Some(src) = get_std_module(&std_mod)
                        && let Ok(sast) = crate::parser::parse(src)
                    {
                        collect_type_path_completions(
                            &sast.items,
                            last_seg,
                            partial,
                            &mut items,
                            &mut seen,
                        );
                    }
                }
            }
            return Some(items);
        }

        // 2. Member completion after `.` (struct fields + `impl` methods)
        if let Some((recv, partial)) = split_dot_completion(prefix) {
            let cursor_off = lsp_pos_to_byte_offset(&doc.text, line, character);
            let recv_ty = comp_ast.and_then(|ast| infer_local_type(ast, cursor_off, recv));
            let mut matched_any = false;
            if let Some(ty_name) = &recv_ty {
                if let Some(ast) = comp_ast {
                    matched_any |= collect_member_completions(
                        &ast.items,
                        Some(ty_name),
                        partial,
                        &mut items,
                        &mut seen,
                    );
                }
                for em in comp_ext_mods {
                    matched_any |= collect_member_completions(
                        &em.ast.items,
                        Some(ty_name),
                        partial,
                        &mut items,
                        &mut seen,
                    );
                }
                if let Some(ast) = comp_ast {
                    for std_mod in imported_std_modules(&ast.items) {
                        if let Some(src) = get_std_module(&std_mod)
                            && let Ok(sast) = crate::parser::parse(src)
                        {
                            matched_any |= collect_member_completions(
                                &sast.items,
                                Some(ty_name),
                                partial,
                                &mut items,
                                &mut seen,
                            );
                        }
                    }
                }
            }
            if !matched_any {
                if let Some(ast) = comp_ast {
                    collect_member_completions(&ast.items, None, partial, &mut items, &mut seen);
                }
                for em in comp_ext_mods {
                    collect_member_completions(&em.ast.items, None, partial, &mut items, &mut seen);
                }
            }
            return Some(items);
        }

        // 3. General identifier, type, std, keyword, and in-scope item completion
        let partial = trailing_ident_prefix(prefix);
        for &kw in RATTLE_KEYWORDS {
            push_completion(&mut items, &mut seen, kw, 14, Some("keyword"), partial);
        }
        push_completion(
            &mut items,
            &mut seen,
            "std",
            9,
            Some("standard library"),
            partial,
        );
        for &ty in RATTLE_PRIMITIVES {
            push_completion(
                &mut items,
                &mut seen,
                ty,
                22,
                Some("primitive type"),
                partial,
            );
        }
        for &bi in RATTLE_BUILTINS {
            push_completion(&mut items, &mut seen, bi, 3, Some("builtin"), partial);
        }
        if let Some(ast) = comp_ast {
            collect_scope_completions(&ast.items, partial, &mut items, &mut seen);
            let (exact_imports, glob_mods) = collect_use_targets(&ast.items);
            for alias in exact_imports.keys() {
                push_completion(&mut items, &mut seen, alias, 6, Some("imported"), partial);
            }
            for gmod in &glob_mods {
                if let Some(em) = find_ext_mod(comp_ext_mods, gmod) {
                    collect_pub_path_completions(&em.ast.items, partial, &mut items, &mut seen);
                } else if let Some(std_name) = gmod.strip_prefix("std::")
                    && let Some(src) = get_std_module(std_name)
                    && let Ok(sast) = crate::parser::parse(src)
                {
                    collect_pub_path_completions(&sast.items, partial, &mut items, &mut seen);
                }
            }
        }
        for em in comp_ext_mods {
            push_completion(&mut items, &mut seen, &em.name, 9, Some("module"), partial);
        }
        Some(items)
    }
}

const RATTLE_KEYWORDS: &[&str] = &[
    "fn",
    "pub",
    "mod",
    "use",
    "const",
    "struct",
    "enum",
    "impl",
    "extern",
    "let",
    "mut",
    "if",
    "else",
    "match",
    "while",
    "for",
    "in",
    "break",
    "continue",
    "return",
    "true",
    "false",
    "as",
    "unsafe",
    "requires",
    "ensures",
    "invariant",
    "decreases",
    "assert",
    "assume",
    "old",
    "forall",
];

const RATTLE_PRIMITIVES: &[&str] = &[
    "i64", "i32", "u32", "u8", "usize", "f64", "bool", "str", "HeapPtr",
];

const RATTLE_BUILTINS: &[&str] = &[
    "len",
    "print_i64",
    "println_i64",
    "print_usize",
    "println_usize",
    "print_f64",
    "println_f64",
    "print_bool",
    "println_bool",
    "print_str",
    "println_str",
    "assert_approx_f64",
];

fn load_external_mods(ast: &Program, base_dir: &Path) -> Vec<ExternalMod> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    load_external_mods_rec(&ast.items, base_dir, &mut visited, &mut out);
    out
}

fn load_external_mods_rec(
    items: &[Item],
    base_dir: &Path,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<ExternalMod>,
) {
    for item in items {
        let Item::Mod(m) = item else {
            continue;
        };
        if let Some(inline) = &m.inline_items {
            load_external_mods_rec(inline, base_dir, visited, out);
            continue;
        }
        let file1 = base_dir.join(format!("{}.rt", m.name));
        let file2 = base_dir.join(&m.name).join("mod.rt");
        let (path, next_dir) = if file1.exists() {
            (file1, base_dir.to_path_buf())
        } else if file2.exists() {
            (file2, base_dir.join(&m.name))
        } else {
            continue;
        };
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !visited.insert(key) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(child_ast) = crate::parser::parse(&text) else {
            continue;
        };
        let uri = path_to_uri(&path);
        load_external_mods_rec(&child_ast.items, &next_dir, visited, out);
        out.push(ExternalMod {
            name: m.name.clone(),
            path,
            uri,
            text,
            ast: child_ast,
        });
    }
}

fn find_ext_mod<'a>(mods: &'a [ExternalMod], mod_path: &str) -> Option<&'a ExternalMod> {
    let tail = mod_path.rsplit("::").next().unwrap_or(mod_path);
    mods.iter()
        .find(|m| m.name == mod_path || m.name == tail)
        .or_else(|| {
            mods.iter()
                .find(|m| m.path.file_stem().and_then(|s| s.to_str()) == Some(tail))
        })
}

fn collect_use_targets(items: &[Item]) -> (HashMap<String, (String, String)>, Vec<String>) {
    let mut exact = HashMap::new();
    let mut globs = Vec::new();
    for item in items {
        let Item::Use(u) = item else {
            continue;
        };
        if !u.group.is_empty() {
            let prefix = u.path.join("::");
            for g in &u.group {
                if g.name == "*" {
                    globs.push(prefix.clone());
                } else {
                    let alias = g.alias.as_deref().unwrap_or(&g.name);
                    exact.insert(alias.to_string(), (prefix.clone(), g.name.clone()));
                }
            }
        } else if u.path.last().is_some_and(|s| s == "*") && u.path.len() >= 2 {
            globs.push(u.path[..u.path.len() - 1].join("::"));
        } else if u.path.len() >= 2 {
            let prefix = u.path[..u.path.len() - 1].join("::");
            let orig = u.path.last().unwrap().clone();
            let alias = u.alias.clone().unwrap_or_else(|| orig.clone());
            exact.insert(alias, (prefix, orig));
        }
    }
    (exact, globs)
}

fn imported_std_modules(items: &[Item]) -> Vec<String> {
    let mut mods = Vec::new();
    for item in items {
        let Item::Use(u) = item else {
            continue;
        };
        if u.path.first().map(String::as_str) != Some("std") {
            continue;
        }
        if let Some(m) = u.path.get(1) {
            if !mods.contains(m) {
                mods.push(m.clone());
            }
        } else {
            for g in &u.group {
                if g.name != "*" && !mods.contains(&g.name) {
                    mods.push(g.name.clone());
                }
            }
        }
    }
    mods
}

fn find_def_in_items(
    uri: &str,
    source: &str,
    items: &[Item],
    name: &str,
    target_type: Option<&str>,
) -> Option<Json> {
    for item in items {
        match item {
            Item::Impl(imp) if target_type.is_none_or(|t| t == imp.target) => {
                for method in &imp.methods {
                    if method.name == name {
                        let sel =
                            find_name_span_in(source, method.span, name).unwrap_or(method.span);
                        return Some(location_json(uri, span_to_lsp_range(source, sel)));
                    }
                }
            }
            Item::Function(f) if target_type.is_none() && f.name == name => {
                let sel = find_name_span_in(source, f.span, name).unwrap_or(f.span);
                return Some(location_json(uri, span_to_lsp_range(source, sel)));
            }
            Item::Struct(s) if target_type.is_none() && s.name == name => {
                let sel = find_name_span_in(source, s.span, name).unwrap_or(s.span);
                return Some(location_json(uri, span_to_lsp_range(source, sel)));
            }
            Item::Enum(e) if e.name == name && target_type.is_none() => {
                let sel = find_name_span_in(source, e.span, name).unwrap_or(e.span);
                return Some(location_json(uri, span_to_lsp_range(source, sel)));
            }
            Item::Enum(e) if target_type.is_some_and(|t| t == e.name) => {
                for v in &e.variants {
                    if v.name == name {
                        let sel = find_name_span_in(source, v.span, name).unwrap_or(v.span);
                        return Some(location_json(uri, span_to_lsp_range(source, sel)));
                    }
                }
            }
            Item::Const(c) if target_type.is_none() && c.name == name => {
                let sel = find_name_span_in(source, c.span, name).unwrap_or(c.span);
                return Some(location_json(uri, span_to_lsp_range(source, sel)));
            }
            Item::ExternBlock(eb) if target_type.is_none() => {
                for f in &eb.fns {
                    if f.name == name {
                        let sel = find_name_span_in(source, f.span, name).unwrap_or(f.span);
                        return Some(location_json(uri, span_to_lsp_range(source, sel)));
                    }
                }
            }
            Item::Mod(m) => {
                if target_type.is_none() && m.name == name {
                    let sel = find_name_span_in(source, m.span, name).unwrap_or(m.span);
                    return Some(location_json(uri, span_to_lsp_range(source, sel)));
                }
                if let Some(inline) = &m.inline_items
                    && let Some(loc) = find_def_in_items(uri, source, inline, name, target_type)
                {
                    return Some(loc);
                }
            }
            _ => {}
        }
    }
    None
}

fn location_json(uri: &str, range: Json) -> Json {
    Json::obj(vec![("uri", Json::str(uri)), ("range", range)])
}

fn push_completion(
    items: &mut Vec<Json>,
    seen: &mut HashSet<String>,
    label: &str,
    kind: i64,
    detail: Option<&str>,
    partial: &str,
) {
    if !partial.is_empty() && !label.starts_with(partial) {
        return;
    }
    if !seen.insert(label.to_string()) {
        return;
    }
    let mut fields = vec![("label", Json::str(label)), ("kind", Json::Int(kind))];
    if let Some(d) = detail {
        fields.push(("detail", Json::str(d)));
    }
    items.push(Json::obj(fields));
}

fn collect_pub_path_completions(
    ast_items: &[Item],
    partial: &str,
    out: &mut Vec<Json>,
    seen: &mut HashSet<String>,
) {
    for item in ast_items {
        match item {
            Item::Function(f) if f.is_pub => {
                push_completion(out, seen, &f.name, 3, Some("fn"), partial);
            }
            Item::Struct(s) if s.is_pub => {
                push_completion(out, seen, &s.name, 22, Some("struct"), partial);
            }
            Item::Enum(e) if e.is_pub => {
                push_completion(out, seen, &e.name, 13, Some("enum"), partial);
            }
            Item::Const(c) if c.is_pub => {
                push_completion(out, seen, &c.name, 21, Some("const"), partial);
            }
            Item::ExternBlock(eb) => {
                for f in &eb.fns {
                    if f.is_pub {
                        push_completion(out, seen, &f.name, 3, Some("extern fn"), partial);
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_type_path_completions(
    ast_items: &[Item],
    type_name: &str,
    partial: &str,
    out: &mut Vec<Json>,
    seen: &mut HashSet<String>,
) {
    for item in ast_items {
        match item {
            Item::Enum(e) if e.name == type_name => {
                for v in &e.variants {
                    push_completion(out, seen, &v.name, 20, Some(type_name), partial);
                }
            }
            Item::Impl(imp) if imp.target == type_name => {
                for m in &imp.methods {
                    push_completion(out, seen, &m.name, 2, Some(type_name), partial);
                }
            }
            Item::Mod(m) => {
                if let Some(inline) = &m.inline_items {
                    collect_type_path_completions(inline, type_name, partial, out, seen);
                }
            }
            _ => {}
        }
    }
}

fn collect_member_completions(
    ast_items: &[Item],
    type_filter: Option<&str>,
    partial: &str,
    out: &mut Vec<Json>,
    seen: &mut HashSet<String>,
) -> bool {
    let mut matched = false;
    for item in ast_items {
        match item {
            Item::Struct(s) if type_filter.is_none_or(|t| t == s.name) => {
                matched = true;
                for f in &s.fields {
                    let detail = format_type_brief(&f.ty);
                    push_completion(out, seen, &f.name, 5, Some(&detail), partial);
                }
            }
            Item::Impl(imp) if type_filter.is_none_or(|t| t == imp.target) => {
                matched = true;
                for m in &imp.methods {
                    if m.params.first().is_some_and(|p| p.name == "self") {
                        push_completion(out, seen, &m.name, 2, Some(&imp.target), partial);
                    }
                }
            }
            Item::Mod(m) => {
                if let Some(inline) = &m.inline_items {
                    matched |= collect_member_completions(inline, type_filter, partial, out, seen);
                }
            }
            _ => {}
        }
    }
    matched
}

fn collect_scope_completions(
    ast_items: &[Item],
    partial: &str,
    out: &mut Vec<Json>,
    seen: &mut HashSet<String>,
) {
    for item in ast_items {
        match item {
            Item::Function(f) => push_completion(out, seen, &f.name, 3, Some("fn"), partial),
            Item::Struct(s) => push_completion(out, seen, &s.name, 22, Some("struct"), partial),
            Item::Enum(e) => push_completion(out, seen, &e.name, 13, Some("enum"), partial),
            Item::Const(c) => push_completion(out, seen, &c.name, 21, Some("const"), partial),
            Item::Mod(m) => push_completion(out, seen, &m.name, 9, Some("mod"), partial),
            Item::ExternBlock(eb) => {
                for f in &eb.fns {
                    push_completion(out, seen, &f.name, 3, Some("extern fn"), partial);
                }
            }
            _ => {}
        }
    }
}

fn type_base_name(ty: &TypeExpr) -> Option<String> {
    match &ty.kind {
        TypeExprKind::Named(n) | TypeExprKind::Generic(n, _) => {
            Some(n.rsplit("::").next().unwrap_or(n).to_string())
        }
        TypeExprKind::Ref { inner, .. } => type_base_name(inner),
        _ => None,
    }
}

fn expr_type_name(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::StructLit { name, .. } => {
            Some(name.rsplit("::").next().unwrap_or(name).to_string())
        }
        ExprKind::AssocCall { type_name, .. } => Some(
            type_name
                .rsplit("::")
                .next()
                .unwrap_or(type_name)
                .to_string(),
        ),
        ExprKind::Call { callee, .. } => {
            let (base, _) = callee.rsplit_once("::")?;
            Some(base.rsplit("::").next().unwrap_or(base).to_string())
        }
        _ => None,
    }
}

fn infer_local_type_in_block(block: &Block, cursor: usize, var: &str) -> Option<String> {
    let mut found = None;
    for stmt in &block.stmts {
        if stmt.span.start > cursor {
            break;
        }
        if let StmtKind::Let { name, ty, init, .. } = &stmt.kind
            && name == var
        {
            found = ty
                .as_ref()
                .and_then(type_base_name)
                .or_else(|| expr_type_name(init));
        }
    }
    found
}

fn infer_local_type(ast: &Program, cursor: usize, var: &str) -> Option<String> {
    for item in &ast.items {
        match item {
            Item::Function(f) if f.span.start <= cursor && cursor <= f.span.end => {
                if let Some(p) = f.params.iter().find(|p| p.name == var) {
                    return type_base_name(&p.ty);
                }
                return infer_local_type_in_block(&f.body, cursor, var);
            }
            Item::Impl(imp) => {
                for m in &imp.methods {
                    if m.span.start <= cursor && cursor <= m.span.end {
                        if var == "self" {
                            return Some(imp.target.clone());
                        }
                        if let Some(p) = m.params.iter().find(|p| p.name == var) {
                            return type_base_name(&p.ty);
                        }
                        return infer_local_type_in_block(&m.body, cursor, var);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn line_prefix_at_utf16(source: &str, target_line: u32, target_char: u32) -> Option<&str> {
    let line_str = source.split('\n').nth(target_line as usize)?;
    let line_str = line_str.strip_suffix('\r').unwrap_or(line_str);
    let mut utf16 = 0u32;
    let mut byte_idx = line_str.len();
    for (idx, ch) in line_str.char_indices() {
        if utf16 >= target_char {
            byte_idx = idx;
            break;
        }
        utf16 += ch.len_utf16() as u32;
    }
    Some(&line_str[..byte_idx])
}

fn lsp_pos_to_byte_offset(source: &str, target_line: u32, target_char: u32) -> usize {
    let mut cur_line = 0u32;
    let mut line_start = 0usize;
    for (idx, &b) in source.as_bytes().iter().enumerate() {
        if cur_line == target_line {
            break;
        }
        if b == b'\n' {
            cur_line += 1;
            line_start = idx + 1;
        }
    }
    let rest = &source[line_start..];
    let line_end = rest.find('\n').map_or(rest.len(), |i| i);
    let line_str = rest[..line_end]
        .strip_suffix('\r')
        .unwrap_or(&rest[..line_end]);
    let mut utf16 = 0u32;
    for (idx, ch) in line_str.char_indices() {
        if utf16 >= target_char {
            return line_start + idx;
        }
        utf16 += ch.len_utf16() as u32;
    }
    line_start + line_str.len()
}

fn trailing_ident_prefix(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut start = bytes.len();
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    &s[start..]
}

fn split_colon_completion(prefix: &str) -> Option<(&str, &str)> {
    let partial = trailing_ident_prefix(prefix);
    let before_partial = &prefix[..prefix.len() - partial.len()];
    let before_colons = before_partial.strip_suffix("::")?;
    let bytes = before_colons.as_bytes();
    let mut start = bytes.len();
    while start > 0 && (is_ident_byte(bytes[start - 1]) || bytes[start - 1] == b':') {
        start -= 1;
    }
    let path_prefix = before_colons[start..].trim_matches(':');
    if path_prefix.is_empty() {
        return None;
    }
    Some((path_prefix, partial))
}

fn split_dot_completion(prefix: &str) -> Option<(&str, &str)> {
    let partial = trailing_ident_prefix(prefix);
    let before_partial = &prefix[..prefix.len() - partial.len()];
    let before_dot = before_partial.strip_suffix('.')?;
    let recv = trailing_ident_prefix(before_dot);
    if recv.is_empty() {
        return None;
    }
    Some((recv, partial))
}

fn receiver_before_dot(source: &str, target_line: u32, target_char: u32) -> Option<String> {
    let line_str = source.split('\n').nth(target_line as usize)?;
    let line_str = line_str.strip_suffix('\r').unwrap_or(line_str);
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
    let mut start = byte_idx.min(bytes.len());
    if start < bytes.len() && is_ident_byte(bytes[start]) {
        while start > 0 && is_ident_byte(bytes[start - 1]) {
            start -= 1;
        }
    } else if start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
        while start > 0 && is_ident_byte(bytes[start - 1]) {
            start -= 1;
        }
    }
    let before = line_str[..start].strip_suffix('.')?;
    let recv = trailing_ident_prefix(before);
    if recv.is_empty() {
        None
    } else {
        Some(recv.to_string())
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

fn path_to_uri(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy();
    let mut out = String::from("file://");
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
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
