use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::parser;
use crate::span::{DiagStage, Diagnostic, SourceMap, Span};
use crate::stdlib;

#[derive(Debug, Clone)]
struct LoadedModule {
    items: Vec<Item>,
    /// Exported items: local_name -> (qualified_name, is_pub).
    exports: HashMap<String, (String, bool)>,
    /// Module-level aliases from `use` statements: short_name -> target_qualified_path.
    imports: HashMap<String, String>,
    /// Module-level wildcard imported module prefixes (from `use m::*;`).
    globs: Vec<String>,
}

/// Loads all transitive `mod` and `use std::*` dependencies and flattens them into
/// a single resolved `Program` with canonical qualified item names.
pub fn resolve_program(source: &str, base_dir: Option<&Path>) -> Result<Program, Diagnostic> {
    resolve_program_with_sources(source, "<input>", base_dir).map(|(p, _)| p)
}

pub fn resolve_program_with_sources(
    source: &str,
    entry_name: &str,
    base_dir: Option<&Path>,
) -> Result<(Program, SourceMap), Diagnostic> {
    let mut sources = SourceMap::new();
    let entry_id = sources.add(entry_name, source);
    let root_ast = parser::parse_with_file(source, entry_id)?;
    let mut loader = ModuleLoader {
        base_dir: base_dir.map(Path::to_path_buf),
        modules: HashMap::new(),
        order: Vec::new(),
        visiting: HashSet::new(),
        sources,
    };
    if let Err(d) = loader.load_module("", root_ast, base_dir) {
        return Err(d.resolve_in(&loader.sources));
    }
    let sources = loader.sources;
    let loader_for_flatten = ModuleLoader {
        base_dir: loader.base_dir,
        modules: loader.modules,
        order: loader.order,
        visiting: loader.visiting,
        sources: SourceMap::new(),
    };
    let program = loader_for_flatten
        .flatten()
        .map_err(|d| d.resolve_in(&sources))?;
    Ok((program, sources))
}

struct ModuleLoader {
    base_dir: Option<PathBuf>,
    modules: HashMap<String, LoadedModule>,
    order: Vec<String>,
    visiting: HashSet<String>,
    sources: SourceMap,
}

impl ModuleLoader {
    fn qualify(prefix: &str, name: &str) -> String {
        if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}::{name}")
        }
    }

    fn load_module(
        &mut self,
        prefix: &str,
        ast: Program,
        dir: Option<&Path>,
    ) -> Result<(), Diagnostic> {
        if self.modules.contains_key(prefix) {
            return Ok(());
        }
        if !self.visiting.insert(prefix.to_string()) {
            return Err(Diagnostic::new(
                DiagStage::Parser,
                None,
                format!("cyclic module dependency involving '{prefix}'"),
            ));
        }

        let mut exports = HashMap::new();
        let mut kept_items = Vec::new();
        let mut uses = Vec::new();

        for item in ast.items {
            match item {
                Item::Mod(m) => {
                    let child_prefix = Self::qualify(prefix, &m.name);
                    if let Some(inline) = m.inline_items {
                        self.load_module(&child_prefix, Program { items: inline }, dir)?;
                    } else {
                        let search_dir = dir.or(self.base_dir.as_deref()).ok_or_else(|| {
                            Diagnostic::new(
                                DiagStage::Parser,
                                Some(m.span),
                                format!(
                                    "cannot resolve external 'mod {};' without a source directory",
                                    m.name
                                ),
                            )
                        })?;
                        let file1 = search_dir.join(format!("{}.rt", m.name));
                        let file2 = search_dir.join(&m.name).join("mod.rt");
                        let (path, next_dir) = if file1.exists() {
                            (file1, search_dir.to_path_buf())
                        } else if file2.exists() {
                            let d = search_dir.join(&m.name);
                            (file2, d)
                        } else {
                            return Err(Diagnostic::new(
                                DiagStage::Parser,
                                Some(m.span),
                                format!(
                                    "module file for 'mod {}' not found (expected '{}' or '{}')",
                                    m.name,
                                    file1.display(),
                                    file2.display()
                                ),
                            ));
                        };
                        let child_src = std::fs::read_to_string(&path).map_err(|e| {
                            Diagnostic::new(
                                DiagStage::Parser,
                                Some(m.span),
                                format!("failed to read module '{}': {e}", path.display()),
                            )
                        })?;
                        let child_id = self
                            .sources
                            .add(path.display().to_string(), child_src.clone());
                        let child_ast = parser::parse_with_file(&child_src, child_id)?;
                        self.load_module(&child_prefix, child_ast, Some(&next_dir))?;
                    }
                    exports.insert(m.name.clone(), (child_prefix, m.is_pub));
                }
                Item::Use(u) => {
                    // Auto-load any referenced `std::<module>`
                    if u.path.len() >= 2 && u.path[0] == "std" {
                        let std_mod = &u.path[1];
                        self.load_std_module(std_mod, u.span)?;
                    } else if u.path.len() == 1 && u.path[0] == "std" && !u.group.is_empty() {
                        for item in &u.group {
                            if item.name != "*" {
                                self.load_std_module(&item.name, item.span)?;
                            }
                        }
                    }
                    uses.push(u);
                }
                Item::Const(ref c) => {
                    exports.insert(c.name.clone(), (Self::qualify(prefix, &c.name), c.is_pub));
                    kept_items.push(item);
                }
                Item::Struct(ref s) => {
                    exports.insert(s.name.clone(), (Self::qualify(prefix, &s.name), s.is_pub));
                    kept_items.push(item);
                }
                Item::Enum(ref e) => {
                    exports.insert(e.name.clone(), (Self::qualify(prefix, &e.name), e.is_pub));
                    kept_items.push(item);
                }
                Item::Function(ref f) => {
                    exports.insert(f.name.clone(), (Self::qualify(prefix, &f.name), f.is_pub));
                    kept_items.push(item);
                }
                Item::Impl(_) => kept_items.push(item),
                Item::ExternBlock(ref eb) => {
                    for f in &eb.fns {
                        exports.insert(f.name.clone(), (Self::qualify(prefix, &f.name), f.is_pub));
                    }
                    kept_items.push(item);
                }
            }
        }

        // Resolve `use` statements into import aliases / glob list
        let mut imports = HashMap::new();
        let mut globs = Vec::new();
        for u in uses {
            if !u.group.is_empty() {
                let prefix = u.path.join("::");
                for item in u.group {
                    if item.name == "*" {
                        globs.push(prefix.clone());
                    } else {
                        let full = format!("{prefix}::{}", item.name);
                        let short = item.alias.unwrap_or(item.name);
                        imports.insert(short, full);
                    }
                }
            } else if u.path.last().is_some_and(|s| s == "*") {
                let mod_path = u.path[..u.path.len() - 1].join("::");
                globs.push(mod_path);
            } else {
                let full = u.path.join("::");
                let short = u.alias.unwrap_or_else(|| u.path.last().unwrap().clone());
                imports.insert(short, full);
            }
        }

        self.visiting.remove(prefix);
        self.order.push(prefix.to_string());
        self.modules.insert(
            prefix.to_string(),
            LoadedModule {
                items: kept_items,
                exports,
                imports,
                globs,
            },
        );
        Ok(())
    }

    fn load_std_module(&mut self, name: &str, span: Span) -> Result<(), Diagnostic> {
        let prefix = format!("std::{name}");
        if self.modules.contains_key(&prefix) {
            return Ok(());
        }
        let src = stdlib::get_std_module(name).ok_or_else(|| {
            Diagnostic::new(
                DiagStage::Parser,
                Some(span),
                format!(
                    "unknown standard library module 'std::{name}' (available: std::math, std::slice, std::mem, std::option, std::vec, std::string, std::map, std::env, std::io, std::fs, std::net, std::process, std::time)"
                ),
            )
        })?;
        let std_id = self.sources.add(format!("<std::{name}>"), src);
        let ast = parser::parse_with_file(src, std_id)?;
        self.load_module(&prefix, ast, None)
    }

    fn flatten(self) -> Result<Program, Diagnostic> {
        // Pre-index all module exports for cross-module visibility validation & glob expansion
        let mut all_exports: HashMap<String, HashMap<String, (String, bool)>> = HashMap::new();
        let mut all_modules: HashSet<String> = HashSet::new();
        for (p, m) in &self.modules {
            all_modules.insert(p.clone());
            all_exports.insert(p.clone(), m.exports.clone());
        }

        let mut flattened_items = Vec::new();

        for prefix in &self.order {
            let module = &self.modules[prefix];
            let env = ModuleResolveEnv {
                current_prefix: prefix,
                local_exports: &module.exports,
                imports: &module.imports,
                globs: &module.globs,
                all_exports: &all_exports,
                all_modules: &all_modules,
            };

            // Validate explicit `use` imports for existence & visibility
            for (alias, target) in &module.imports {
                env.validate_use_target(alias, target)?;
            }

            for item in &module.items {
                let rewritten = env.rewrite_item(item)?;
                flattened_items.push(rewritten);
            }
        }

        Ok(Program {
            items: flattened_items,
        })
    }
}

struct ModuleResolveEnv<'a> {
    current_prefix: &'a str,
    local_exports: &'a HashMap<String, (String, bool)>,
    imports: &'a HashMap<String, String>,
    globs: &'a [String],
    all_exports: &'a HashMap<String, HashMap<String, (String, bool)>>,
    all_modules: &'a HashSet<String>,
}

impl<'a> ModuleResolveEnv<'a> {
    fn validate_use_target(&self, _alias: &str, target: &str) -> Result<(), Diagnostic> {
        if self.all_modules.contains(target) {
            return Ok(());
        }
        if let Some((mod_path, item_name)) = target.rsplit_once("::") {
            if let Some(exports) = self.all_exports.get(mod_path)
                && let Some((_, is_pub)) = exports.get(item_name)
            {
                if *is_pub || mod_path == self.current_prefix {
                    return Ok(());
                }
                return Err(Diagnostic::new(
                    DiagStage::TypeCheck,
                    None,
                    format!("item '{target}' is private in module '{mod_path}'"),
                ));
            }
            return Err(Diagnostic::new(
                DiagStage::TypeCheck,
                None,
                format!("cannot resolve imported item '{target}'"),
            ));
        }
        Ok(())
    }

    fn resolve_symbol_path(&self, raw: &str, span: Span) -> Result<String, Diagnostic> {
        // Primitive or builtin names stay untouched
        if matches!(
            raw,
            "i64"
                | "i32"
                | "u32"
                | "u8"
                | "usize"
                | "f64"
                | "bool"
                | "str"
                | "HeapPtr"
                | "len"
                | "print_i64"
                | "println_i64"
                | "print_usize"
                | "println_usize"
                | "print_bool"
                | "println_bool"
                | "print_str"
                | "println_str"
                | "print_f64"
                | "println_f64"
                | "runtime_assert"
                | "assert_eq_i64"
                | "assert_eq_usize"
                | "assert_eq_bool"
                | "assert_approx_f64"
                | "heap_alloc"
                | "heap_realloc"
                | "heap_free"
                | "heap_read"
                | "heap_write"
                | "heap_null"
                | "heap_is_null"
                | "str_ptr"
                | "str_from_raw"
        ) {
            return Ok(raw.to_string());
        }

        // Single-segment identifier
        if !raw.contains("::") {
            if let Some((q, _)) = self.local_exports.get(raw) {
                return Ok(q.clone());
            }
            if let Some(imp) = self.imports.get(raw) {
                return Ok(imp.clone());
            }
            for gmod in self.globs {
                if let Some(exports) = self.all_exports.get(gmod)
                    && let Some((q, is_pub)) = exports.get(raw)
                    && (*is_pub || gmod == self.current_prefix)
                {
                    return Ok(q.clone());
                }
            }
            return Ok(raw.to_string());
        }

        // Multi-segment path: `first::rest...`
        let segs: Vec<&str> = raw.split("::").collect();
        // Expand leading imported alias (e.g. `math::clamp_i64` -> `std::math::clamp_i64`
        // or `OptionI64::Some` -> `std::option::OptionI64::Some`)
        let expanded = if let Some(imp) = self.imports.get(segs[0]) {
            format!("{imp}::{}", segs[1..].join("::"))
        } else if let Some((q, _)) = self.local_exports.get(segs[0]) {
            format!("{q}::{}", segs[1..].join("::"))
        } else {
            let mut found = None;
            for gmod in self.globs {
                if let Some(exports) = self.all_exports.get(gmod)
                    && let Some((q, is_pub)) = exports.get(segs[0])
                    && (*is_pub || gmod == self.current_prefix)
                {
                    found = Some(format!("{q}::{}", segs[1..].join("::")));
                    break;
                }
            }
            found.unwrap_or_else(|| raw.to_string())
        };

        // Check cross-module visibility when accessing `mod_path::item` (or `mod_path::Enum::Variant`)
        let exp_segs: Vec<&str> = expanded.split("::").collect();
        for split in (1..exp_segs.len()).rev() {
            let mod_candidate = exp_segs[..split].join("::");
            if self.all_modules.contains(&mod_candidate) {
                let item_name = exp_segs[split];
                if let Some(exports) = self.all_exports.get(&mod_candidate)
                    && let Some((_, is_pub)) = exports.get(item_name)
                    && !*is_pub
                    && mod_candidate != self.current_prefix
                {
                    return Err(Diagnostic::new(
                        DiagStage::TypeCheck,
                        Some(span),
                        format!(
                            "item '{item_name}' in module '{mod_candidate}' is private (mark with 'pub')"
                        ),
                    ));
                }
                break;
            }
        }

        Ok(expanded)
    }

    fn rewrite_item(&self, item: &Item) -> Result<Item, Diagnostic> {
        let empty_tp = HashSet::new();
        match item {
            Item::Const(c) => Ok(Item::Const(ConstDef {
                is_pub: c.is_pub,
                name: ModuleLoader::qualify(self.current_prefix, &c.name),
                ty: self.rewrite_type(&c.ty, &empty_tp)?,
                value: self.rewrite_expr(&c.value, &HashSet::new(), &empty_tp)?,
                span: c.span,
            })),
            Item::Struct(s) => {
                let tp: HashSet<String> = s.type_params.iter().cloned().collect();
                let mut fields = Vec::with_capacity(s.fields.len());
                for f in &s.fields {
                    fields.push(FieldDef {
                        is_pub: f.is_pub,
                        name: f.name.clone(),
                        ty: self.rewrite_type(&f.ty, &tp)?,
                        span: f.span,
                    });
                }
                Ok(Item::Struct(StructDef {
                    is_pub: s.is_pub,
                    name: ModuleLoader::qualify(self.current_prefix, &s.name),
                    def_module: self.current_prefix.to_string(),
                    type_params: s.type_params.clone(),
                    fields,
                    span: s.span,
                }))
            }
            Item::Enum(e) => {
                let tp: HashSet<String> = e.type_params.iter().cloned().collect();
                let mut variants = Vec::with_capacity(e.variants.len());
                for v in &e.variants {
                    variants.push(VariantDef {
                        name: v.name.clone(),
                        payload: match &v.payload {
                            Some(t) => Some(self.rewrite_type(t, &tp)?),
                            None => None,
                        },
                        span: v.span,
                    });
                }
                Ok(Item::Enum(EnumDef {
                    is_pub: e.is_pub,
                    name: ModuleLoader::qualify(self.current_prefix, &e.name),
                    type_params: e.type_params.clone(),
                    variants,
                    span: e.span,
                }))
            }
            Item::Impl(imp) => {
                let tp: HashSet<String> = imp.type_params.iter().cloned().collect();
                let target = self.resolve_symbol_path(&imp.target, imp.span)?;
                let mut type_args = Vec::with_capacity(imp.type_args.len());
                for a in &imp.type_args {
                    type_args.push(self.rewrite_type(a, &tp)?);
                }
                let mut methods = Vec::with_capacity(imp.methods.len());
                for m in &imp.methods {
                    methods.push(self.rewrite_fn(m, false, &tp)?);
                }
                Ok(Item::Impl(ImplBlock {
                    type_params: imp.type_params.clone(),
                    target,
                    type_args,
                    methods,
                    span: imp.span,
                }))
            }
            Item::Function(f) => Ok(Item::Function(self.rewrite_fn(f, true, &empty_tp)?)),
            Item::ExternBlock(eb) => {
                let mut fns = Vec::with_capacity(eb.fns.len());
                for f in &eb.fns {
                    let mut params = Vec::with_capacity(f.params.len());
                    let mut locals = HashSet::new();
                    for p in &f.params {
                        locals.insert(p.name.clone());
                        params.push(Param {
                            name: p.name.clone(),
                            mutable: p.mutable,
                            ty: self.rewrite_type(&p.ty, &empty_tp)?,
                            span: p.span,
                        });
                    }
                    let ret_ty = match &f.ret_ty {
                        Some(t) => Some(self.rewrite_type(t, &empty_tp)?),
                        None => None,
                    };
                    let contracts = FnContracts {
                        requires: self.rewrite_clauses(
                            &f.contracts.requires,
                            &locals,
                            &empty_tp,
                        )?,
                        ensures: self.rewrite_clauses(&f.contracts.ensures, &locals, &empty_tp)?,
                        decreases: self.rewrite_clauses(
                            &f.contracts.decreases,
                            &locals,
                            &empty_tp,
                        )?,
                    };
                    fns.push(ExternFnDecl {
                        is_pub: f.is_pub,
                        name: ModuleLoader::qualify(self.current_prefix, &f.name),
                        link_name: f.link_name.clone(),
                        params,
                        ret_ty,
                        contracts,
                        span: f.span,
                    });
                }
                Ok(Item::ExternBlock(ExternBlock {
                    abi: eb.abi.clone(),
                    fns,
                    span: eb.span,
                }))
            }
            Item::Mod(_) | Item::Use(_) => unreachable!(),
        }
    }

    fn rewrite_fn(
        &self,
        f: &FnDef,
        qualify_name: bool,
        outer_type_params: &HashSet<String>,
    ) -> Result<FnDef, Diagnostic> {
        let name = if qualify_name {
            ModuleLoader::qualify(self.current_prefix, &f.name)
        } else {
            f.name.clone()
        };
        let mut type_params = outer_type_params.clone();
        for tp in &f.type_params {
            type_params.insert(tp.clone());
        }
        let mut params = Vec::with_capacity(f.params.len());
        let mut locals = HashSet::new();
        for p in &f.params {
            locals.insert(p.name.clone());
            params.push(Param {
                name: p.name.clone(),
                mutable: p.mutable,
                ty: self.rewrite_type(&p.ty, &type_params)?,
                span: p.span,
            });
        }
        let ret_ty = match &f.ret_ty {
            Some(t) => Some(self.rewrite_type(t, &type_params)?),
            None => None,
        };
        let contracts = FnContracts {
            requires: self.rewrite_clauses(&f.contracts.requires, &locals, &type_params)?,
            ensures: self.rewrite_clauses(&f.contracts.ensures, &locals, &type_params)?,
            decreases: self.rewrite_clauses(&f.contracts.decreases, &locals, &type_params)?,
        };
        Ok(FnDef {
            is_pub: f.is_pub,
            name,
            def_module: self.current_prefix.to_string(),
            type_params: f.type_params.clone(),
            is_total: f.is_total,
            is_test: f.is_test,
            params,
            ret_ty,
            contracts,
            body: self.rewrite_block(&f.body, &locals, &type_params)?,
            span: f.span,
        })
    }

    fn rewrite_clauses(
        &self,
        clauses: &[ContractClause],
        locals: &HashSet<String>,
        type_params: &HashSet<String>,
    ) -> Result<Vec<ContractClause>, Diagnostic> {
        let mut out = Vec::with_capacity(clauses.len());
        for c in clauses {
            out.push(ContractClause {
                expr: self.rewrite_expr(&c.expr, locals, type_params)?,
                span: c.span,
            });
        }
        Ok(out)
    }

    fn rewrite_type(
        &self,
        ty: &TypeExpr,
        type_params: &HashSet<String>,
    ) -> Result<TypeExpr, Diagnostic> {
        let kind = match &ty.kind {
            TypeExprKind::Unit => TypeExprKind::Unit,
            TypeExprKind::Named(name) => {
                if !name.contains("::") && type_params.contains(name) {
                    TypeExprKind::Named(name.clone())
                } else {
                    TypeExprKind::Named(self.resolve_symbol_path(name, ty.span)?)
                }
            }
            TypeExprKind::Generic(name, args) => {
                let resolved_name = self.resolve_symbol_path(name, ty.span)?;
                let mut rargs = Vec::with_capacity(args.len());
                for a in args {
                    rargs.push(self.rewrite_type(a, type_params)?);
                }
                TypeExprKind::Generic(resolved_name, rargs)
            }
            TypeExprKind::Array(elem, len) => {
                let new_len = match len {
                    ArrayLen::Lit(n) => ArrayLen::Lit(*n),
                    ArrayLen::Const(c) => ArrayLen::Const(self.resolve_symbol_path(c, ty.span)?),
                };
                TypeExprKind::Array(Box::new(self.rewrite_type(elem, type_params)?), new_len)
            }
            TypeExprKind::Ref { inner, mutable } => TypeExprKind::Ref {
                inner: Box::new(self.rewrite_type(inner, type_params)?),
                mutable: *mutable,
            },
            TypeExprKind::SliceRef { elem, mutable } => TypeExprKind::SliceRef {
                elem: Box::new(self.rewrite_type(elem, type_params)?),
                mutable: *mutable,
            },
        };
        Ok(TypeExpr {
            kind,
            span: ty.span,
        })
    }

    fn rewrite_type_list(
        &self,
        types: &[TypeExpr],
        type_params: &HashSet<String>,
    ) -> Result<Vec<TypeExpr>, Diagnostic> {
        let mut out = Vec::with_capacity(types.len());
        for t in types {
            out.push(self.rewrite_type(t, type_params)?);
        }
        Ok(out)
    }

    fn rewrite_block(
        &self,
        b: &Block,
        outer_locals: &HashSet<String>,
        type_params: &HashSet<String>,
    ) -> Result<Block, Diagnostic> {
        let mut locals = outer_locals.clone();
        let mut stmts = Vec::with_capacity(b.stmts.len());
        for s in &b.stmts {
            stmts.push(self.rewrite_stmt(s, &mut locals, type_params)?);
        }
        let tail = match &b.tail {
            Some(t) => Some(Box::new(self.rewrite_expr(t, &locals, type_params)?)),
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
        &self,
        s: &Stmt,
        locals: &mut HashSet<String>,
        type_params: &HashSet<String>,
    ) -> Result<Stmt, Diagnostic> {
        let kind = match &s.kind {
            StmtKind::Let {
                name,
                mutable,
                ty,
                init,
            } => {
                let rinit = self.rewrite_expr(init, locals, type_params)?;
                locals.insert(name.clone());
                StmtKind::Let {
                    name: name.clone(),
                    mutable: *mutable,
                    ty: match ty {
                        Some(t) => Some(self.rewrite_type(t, type_params)?),
                        None => None,
                    },
                    init: rinit,
                }
            }
            StmtKind::Assign { target, op, value } => StmtKind::Assign {
                target: self.rewrite_expr(target, locals, type_params)?,
                op: *op,
                value: self.rewrite_expr(value, locals, type_params)?,
            },
            StmtKind::Return(v) => StmtKind::Return(match v {
                Some(e) => Some(self.rewrite_expr(e, locals, type_params)?),
                None => None,
            }),
            StmtKind::Break => StmtKind::Break,
            StmtKind::Continue => StmtKind::Continue,
            StmtKind::While {
                cond,
                invariants,
                decreases,
                body,
            } => StmtKind::While {
                cond: self.rewrite_expr(cond, locals, type_params)?,
                invariants: self.rewrite_clauses(invariants, locals, type_params)?,
                decreases: self.rewrite_clauses(decreases, locals, type_params)?,
                body: self.rewrite_block(body, locals, type_params)?,
            },
            StmtKind::For {
                var,
                start,
                end,
                invariants,
                body,
            } => {
                let rstart = self.rewrite_expr(start, locals, type_params)?;
                let rend = self.rewrite_expr(end, locals, type_params)?;
                let mut inner_locals = locals.clone();
                inner_locals.insert(var.clone());
                StmtKind::For {
                    var: var.clone(),
                    start: rstart,
                    end: rend,
                    invariants: self.rewrite_clauses(invariants, &inner_locals, type_params)?,
                    body: self.rewrite_block(body, &inner_locals, type_params)?,
                }
            }
            StmtKind::Assert(e) => StmtKind::Assert(self.rewrite_expr(e, locals, type_params)?),
            StmtKind::Assume(e) => StmtKind::Assume(self.rewrite_expr(e, locals, type_params)?),
            StmtKind::Expr(e) => StmtKind::Expr(self.rewrite_expr(e, locals, type_params)?),
        };
        Ok(Stmt { kind, span: s.span })
    }

    fn rewrite_expr(
        &self,
        e: &Expr,
        locals: &HashSet<String>,
        type_params: &HashSet<String>,
    ) -> Result<Expr, Diagnostic> {
        let kind = match &e.kind {
            ExprKind::IntLit(v) => ExprKind::IntLit(*v),
            ExprKind::ByteLit(b) => ExprKind::ByteLit(*b),
            ExprKind::FloatLit(v) => ExprKind::FloatLit(*v),
            ExprKind::BoolLit(b) => ExprKind::BoolLit(*b),
            ExprKind::StrLit(s) => ExprKind::StrLit(s.clone()),
            ExprKind::UnitLit => ExprKind::UnitLit,
            ExprKind::Ident(name) => {
                if !name.contains("::") && locals.contains(name) {
                    ExprKind::Ident(name.clone())
                } else if name.contains("::")
                    || self.local_exports.contains_key(name)
                    || self.imports.contains_key(name)
                    || self.globs.iter().any(|g| {
                        self.all_exports
                            .get(g)
                            .is_some_and(|ex| ex.contains_key(name))
                    })
                {
                    ExprKind::Ident(self.resolve_symbol_path(name, e.span)?)
                } else {
                    ExprKind::Ident(name.clone())
                }
            }
            ExprKind::Binary { op, lhs, rhs } => ExprKind::Binary {
                op: *op,
                lhs: Box::new(self.rewrite_expr(lhs, locals, type_params)?),
                rhs: Box::new(self.rewrite_expr(rhs, locals, type_params)?),
            },
            ExprKind::Unary { op, expr } => ExprKind::Unary {
                op: *op,
                expr: Box::new(self.rewrite_expr(expr, locals, type_params)?),
            },
            ExprKind::Cast { expr, ty } => ExprKind::Cast {
                expr: Box::new(self.rewrite_expr(expr, locals, type_params)?),
                ty: self.rewrite_type(ty, type_params)?,
            },
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                let resolved = self.resolve_symbol_path(callee, e.span)?;
                let rtype_args = self.rewrite_type_list(type_args, type_params)?;
                let mut rargs = Vec::with_capacity(args.len());
                for a in args {
                    rargs.push(self.rewrite_expr(a, locals, type_params)?);
                }
                ExprKind::Call {
                    callee: resolved,
                    type_args: rtype_args,
                    args: rargs,
                }
            }
            ExprKind::AssocCall {
                type_name,
                type_args,
                member,
                method_type_args,
                args,
            } => {
                let resolved_type = self.resolve_symbol_path(type_name, e.span)?;
                let rtype_args = self.rewrite_type_list(type_args, type_params)?;
                let rmethod_type_args = self.rewrite_type_list(method_type_args, type_params)?;
                let mut rargs = Vec::with_capacity(args.len());
                for a in args {
                    rargs.push(self.rewrite_expr(a, locals, type_params)?);
                }
                ExprKind::AssocCall {
                    type_name: resolved_type,
                    type_args: rtype_args,
                    member: member.clone(),
                    method_type_args: rmethod_type_args,
                    args: rargs,
                }
            }
            ExprKind::EnumUnit {
                enum_name,
                type_args,
                variant,
            } => {
                let resolved_enum = self.resolve_symbol_path(enum_name, e.span)?;
                let rtype_args = self.rewrite_type_list(type_args, type_params)?;
                ExprKind::EnumUnit {
                    enum_name: resolved_enum,
                    type_args: rtype_args,
                    variant: variant.clone(),
                }
            }
            ExprKind::MethodCall {
                receiver,
                method,
                type_args,
                args,
            } => {
                let rtype_args = self.rewrite_type_list(type_args, type_params)?;
                let mut rargs = Vec::with_capacity(args.len());
                for a in args {
                    rargs.push(self.rewrite_expr(a, locals, type_params)?);
                }
                ExprKind::MethodCall {
                    receiver: Box::new(self.rewrite_expr(receiver, locals, type_params)?),
                    method: method.clone(),
                    type_args: rtype_args,
                    args: rargs,
                }
            }
            ExprKind::Field { base, field } => ExprKind::Field {
                base: Box::new(self.rewrite_expr(base, locals, type_params)?),
                field: field.clone(),
            },
            ExprKind::Index { base, index } => ExprKind::Index {
                base: Box::new(self.rewrite_expr(base, locals, type_params)?),
                index: Box::new(self.rewrite_expr(index, locals, type_params)?),
            },
            ExprKind::Slice { base, start, end } => ExprKind::Slice {
                base: Box::new(self.rewrite_expr(base, locals, type_params)?),
                start: match start {
                    Some(s) => Some(Box::new(self.rewrite_expr(s, locals, type_params)?)),
                    None => None,
                },
                end: match end {
                    Some(x) => Some(Box::new(self.rewrite_expr(x, locals, type_params)?)),
                    None => None,
                },
            },
            ExprKind::ArrayLit(xs) => {
                let mut rxs = Vec::with_capacity(xs.len());
                for x in xs {
                    rxs.push(self.rewrite_expr(x, locals, type_params)?);
                }
                ExprKind::ArrayLit(rxs)
            }
            ExprKind::ArrayRepeat { elem, count } => {
                let new_count = match count {
                    ArrayLen::Lit(n) => ArrayLen::Lit(*n),
                    ArrayLen::Const(c) => ArrayLen::Const(self.resolve_symbol_path(c, e.span)?),
                };
                ExprKind::ArrayRepeat {
                    elem: Box::new(self.rewrite_expr(elem, locals, type_params)?),
                    count: new_count,
                }
            }
            ExprKind::StructLit {
                name,
                type_args,
                fields,
            } => {
                let resolved = self.resolve_symbol_path(name, e.span)?;
                let rtype_args = self.rewrite_type_list(type_args, type_params)?;
                let mut rfs = Vec::with_capacity(fields.len());
                for (fnm, fv, fsp) in fields {
                    rfs.push((
                        fnm.clone(),
                        self.rewrite_expr(fv, locals, type_params)?,
                        *fsp,
                    ));
                }
                ExprKind::StructLit {
                    name: resolved,
                    type_args: rtype_args,
                    fields: rfs,
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => ExprKind::If {
                cond: Box::new(self.rewrite_expr(cond, locals, type_params)?),
                then_block: self.rewrite_block(then_block, locals, type_params)?,
                else_branch: match else_branch {
                    Some(eb) => Some(Box::new(self.rewrite_expr(eb, locals, type_params)?)),
                    None => None,
                },
            },
            ExprKind::Match { scrutinee, arms } => {
                let mut rarms = Vec::with_capacity(arms.len());
                for arm in arms {
                    let mut arm_locals = locals.clone();
                    let pat = match &arm.pattern.kind {
                        PatternKind::Variant {
                            enum_name,
                            enum_type_args,
                            variant,
                            binding,
                        } => {
                            if let Some(b) = binding {
                                arm_locals.insert(b.clone());
                            }
                            let resolved_enum = match enum_name {
                                Some(en) => Some(self.resolve_symbol_path(en, arm.pattern.span)?),
                                None => None,
                            };
                            let renum_type_args =
                                self.rewrite_type_list(enum_type_args, type_params)?;
                            Pattern {
                                kind: PatternKind::Variant {
                                    enum_name: resolved_enum,
                                    enum_type_args: renum_type_args,
                                    variant: variant.clone(),
                                    binding: binding.clone(),
                                },
                                span: arm.pattern.span,
                            }
                        }
                        other => Pattern {
                            kind: other.clone(),
                            span: arm.pattern.span,
                        },
                    };
                    rarms.push(MatchArm {
                        pattern: pat,
                        body: self.rewrite_expr(&arm.body, &arm_locals, type_params)?,
                        span: arm.span,
                    });
                }
                ExprKind::Match {
                    scrutinee: Box::new(self.rewrite_expr(scrutinee, locals, type_params)?),
                    arms: rarms,
                }
            }
            ExprKind::Block(b) => ExprKind::Block(self.rewrite_block(b, locals, type_params)?),
            ExprKind::Old(inner) => {
                ExprKind::Old(Box::new(self.rewrite_expr(inner, locals, type_params)?))
            }
            ExprKind::Forall {
                var,
                start,
                end,
                body,
            } => {
                let mut q_locals = locals.clone();
                q_locals.insert(var.clone());
                ExprKind::Forall {
                    var: var.clone(),
                    start: Box::new(self.rewrite_expr(start, locals, type_params)?),
                    end: Box::new(self.rewrite_expr(end, locals, type_params)?),
                    body: Box::new(self.rewrite_expr(body, &q_locals, type_params)?),
                }
            }
        };
        Ok(Expr { kind, span: e.span })
    }
}
