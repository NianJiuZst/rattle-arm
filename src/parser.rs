use crate::ast::*;
use crate::lexer::{Token, TokenKind, lex_with_file};
use crate::span::{DiagStage, Diagnostic, FileId, Span};

pub fn parse(source: &str) -> Result<Program, Diagnostic> {
    parse_with_file(source, 0)
}

pub fn parse_with_file(source: &str, file_id: FileId) -> Result<Program, Diagnostic> {
    let tokens = lex_with_file(source, file_id)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        allow_struct_lit: true,
    };
    parser.parse_program()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    allow_struct_lit: bool,
}

type StructLitFields = Vec<(String, Expr, Span)>;

#[derive(Default)]
struct FnAttrs {
    is_total: bool,
    is_test: bool,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_nth(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn check(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, expected: &str) -> Result<Token, Diagnostic> {
        if self.check(kind) {
            Ok(self.advance())
        } else {
            Err(Diagnostic::new(
                DiagStage::Parser,
                Some(self.peek().span),
                format!("expected {expected}, found {:?}", self.peek().kind),
            ))
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, Span), Diagnostic> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(s) => {
                self.advance();
                Ok((s, tok.span))
            }
            _ => Err(Diagnostic::new(
                DiagStage::Parser,
                Some(tok.span),
                format!("expected {what}, found {:?}", tok.kind),
            )),
        }
    }

    fn check_gt_in_generics(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Gt | TokenKind::Shr | TokenKind::Ge
        )
    }

    fn expect_gt_in_generics(&mut self, expected: &str) -> Result<Span, Diagnostic> {
        let idx = self.pos.min(self.tokens.len() - 1);
        let tok = self.tokens[idx].clone();
        match tok.kind {
            TokenKind::Gt => {
                self.advance();
                Ok(tok.span)
            }
            TokenKind::Shr => {
                let first =
                    Span::new(tok.span.start, tok.span.start + 1).with_file(tok.span.file_id);
                let second =
                    Span::new(tok.span.start + 1, tok.span.end).with_file(tok.span.file_id);
                self.tokens[idx] = Token {
                    kind: TokenKind::Gt,
                    span: second,
                };
                Ok(first)
            }
            TokenKind::Ge => {
                let first =
                    Span::new(tok.span.start, tok.span.start + 1).with_file(tok.span.file_id);
                let second =
                    Span::new(tok.span.start + 1, tok.span.end).with_file(tok.span.file_id);
                self.tokens[idx] = Token {
                    kind: TokenKind::Eq,
                    span: second,
                };
                Ok(first)
            }
            _ => Err(Diagnostic::new(
                DiagStage::Parser,
                Some(tok.span),
                format!("expected {expected}, found {:?}", tok.kind),
            )),
        }
    }

    fn parse_type_params(&mut self) -> Result<Vec<String>, Diagnostic> {
        if !self.eat(&TokenKind::Lt) {
            return Ok(Vec::new());
        }
        let mut params = Vec::new();
        while !self.check_gt_in_generics() && !self.check(&TokenKind::Eof) {
            let (name, span) = self.expect_ident("type parameter name")?;
            if params.contains(&name) {
                return Err(Diagnostic::new(
                    DiagStage::Parser,
                    Some(span),
                    format!("duplicate type parameter '{name}'"),
                ));
            }
            params.push(name);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let gt_span = self.expect_gt_in_generics("'>' to close type parameter list")?;
        if params.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::Parser,
                Some(gt_span),
                "expected at least one type parameter inside '<...>'",
            ));
        }
        Ok(params)
    }

    fn parse_type_args(&mut self) -> Result<(Vec<TypeExpr>, Span), Diagnostic> {
        self.expect(&TokenKind::Lt, "'<' to start type argument list")?;
        let mut args = Vec::new();
        while !self.check_gt_in_generics() && !self.check(&TokenKind::Eof) {
            args.push(self.parse_type()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let gt_span = self.expect_gt_in_generics("'>' to close type argument list")?;
        if args.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::Parser,
                Some(gt_span),
                "expected at least one type argument inside '<...>'",
            ));
        }
        Ok((args, gt_span))
    }

    /// Read-only lookahead checking whether `<...>` at `self.pos` is a balanced
    /// generic type argument list, returning the token immediately after the matching `>`
    /// (or `None` if not a valid type argument list).
    fn scan_balanced_type_args_next(&self) -> Option<TokenKind> {
        if self.peek().kind != TokenKind::Lt {
            return None;
        }
        let mut idx = self.pos + 1;
        let mut angle_depth = 1usize;
        let mut bracket_depth = 0usize;
        let mut paren_depth = 0usize;
        let mut saw_inner = false;

        while idx < self.tokens.len() {
            match &self.tokens[idx].kind {
                TokenKind::Lt => {
                    saw_inner = true;
                    angle_depth += 1;
                }
                TokenKind::Gt => {
                    angle_depth -= 1;
                    if angle_depth == 0 {
                        if !saw_inner || bracket_depth != 0 || paren_depth != 0 {
                            return None;
                        }
                        let next_idx = (idx + 1).min(self.tokens.len() - 1);
                        return Some(self.tokens[next_idx].kind.clone());
                    }
                }
                TokenKind::Shr => {
                    if angle_depth == 1 {
                        if !saw_inner || bracket_depth != 0 || paren_depth != 0 {
                            return None;
                        }
                        return Some(TokenKind::Gt);
                    }
                    if angle_depth == 2 {
                        if !saw_inner || bracket_depth != 0 || paren_depth != 0 {
                            return None;
                        }
                        let next_idx = (idx + 1).min(self.tokens.len() - 1);
                        return Some(self.tokens[next_idx].kind.clone());
                    }
                    angle_depth -= 2;
                }
                TokenKind::Ge => {
                    if angle_depth == 1 {
                        if !saw_inner || bracket_depth != 0 || paren_depth != 0 {
                            return None;
                        }
                        return Some(TokenKind::Eq);
                    }
                    return None;
                }
                TokenKind::LBracket => {
                    saw_inner = true;
                    bracket_depth += 1;
                }
                TokenKind::RBracket => {
                    if bracket_depth == 0 {
                        return None;
                    }
                    bracket_depth -= 1;
                }
                TokenKind::LParen => {
                    saw_inner = true;
                    paren_depth += 1;
                }
                TokenKind::RParen => {
                    if paren_depth == 0 {
                        return None;
                    }
                    paren_depth -= 1;
                }
                TokenKind::Ident(_)
                | TokenKind::ColonColon
                | TokenKind::Comma
                | TokenKind::Amp
                | TokenKind::Mut => {
                    saw_inner = true;
                }
                TokenKind::Semi | TokenKind::Int(_) if bracket_depth > 0 => {
                    saw_inner = true;
                }
                _ => return None,
            }
            idx += 1;
        }
        None
    }

    fn looks_like_bare_generic_args(&self, allow_struct_lit: bool) -> bool {
        matches!(
            self.scan_balanced_type_args_next(),
            Some(TokenKind::ColonColon)
        ) || (allow_struct_lit
            && matches!(self.scan_balanced_type_args_next(), Some(TokenKind::LBrace)))
    }

    fn looks_like_cast_generic_args(&self) -> bool {
        self.scan_balanced_type_args_next().is_some()
    }

    fn parse_program(&mut self) -> Result<Program, Diagnostic> {
        let mut items = Vec::new();
        while !self.check(&TokenKind::Eof) {
            items.push(self.parse_item()?);
        }
        Ok(Program { items })
    }

    fn parse_item(&mut self) -> Result<Item, Diagnostic> {
        let attrs = self.parse_attributes()?;
        let is_pub = self.eat(&TokenKind::Pub);
        let has_fn_attrs = attrs.is_total || attrs.is_test;
        match self.peek().kind {
            TokenKind::Mod => {
                if has_fn_attrs {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "function attributes are not valid on 'mod'",
                    ));
                }
                Ok(Item::Mod(self.parse_mod(is_pub)?))
            }
            TokenKind::Use => {
                if has_fn_attrs {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "function attributes are not valid on 'use'",
                    ));
                }
                Ok(Item::Use(self.parse_use()?))
            }
            TokenKind::Const => {
                if has_fn_attrs {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "function attributes are not valid on 'const'",
                    ));
                }
                Ok(Item::Const(self.parse_const(is_pub)?))
            }
            TokenKind::Struct => {
                if has_fn_attrs {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "function attributes are only valid on functions",
                    ));
                }
                Ok(Item::Struct(self.parse_struct(is_pub)?))
            }
            TokenKind::Enum => {
                if has_fn_attrs {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "function attributes are only valid on functions",
                    ));
                }
                Ok(Item::Enum(self.parse_enum(is_pub)?))
            }
            TokenKind::Impl => {
                if has_fn_attrs {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "function attributes are only valid on functions",
                    ));
                }
                Ok(Item::Impl(self.parse_impl()?))
            }
            TokenKind::Extern => {
                if has_fn_attrs {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "function attributes are not valid on 'extern' blocks",
                    ));
                }
                if is_pub {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "'pub' is not valid on 'extern' blocks; place 'pub' on individual functions inside",
                    ));
                }
                Ok(Item::ExternBlock(self.parse_extern_block()?))
            }
            TokenKind::Fn => Ok(Item::Function(self.parse_fn(is_pub, attrs, None)?)),
            _ => Err(Diagnostic::new(
                DiagStage::Parser,
                Some(self.peek().span),
                format!(
                    "expected top-level item ('fn', 'struct', 'enum', 'impl', 'extern', 'const', 'mod', or 'use'), found {:?}",
                    self.peek().kind
                ),
            )),
        }
    }

    fn parse_attributes(&mut self) -> Result<FnAttrs, Diagnostic> {
        let mut attrs = FnAttrs::default();
        while self.eat(&TokenKind::Hash) {
            self.expect(&TokenKind::LBracket, "'[' after '#'")?;
            let (attr, span) = self.expect_ident("attribute name")?;
            self.expect(&TokenKind::RBracket, "']' after attribute")?;
            match attr.as_str() {
                "total" => attrs.is_total = true,
                "test" => attrs.is_test = true,
                _ => {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(span),
                        format!("unknown attribute '#[{attr}]' (supported: #[total], #[test])"),
                    ));
                }
            }
        }
        Ok(attrs)
    }

    fn parse_mod(&mut self, is_pub: bool) -> Result<ModDecl, Diagnostic> {
        let start = self.expect(&TokenKind::Mod, "'mod'")?.span;
        let (name, _) = self.expect_ident("module name")?;
        if self.eat(&TokenKind::LBrace) {
            let mut items = Vec::new();
            while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                items.push(self.parse_item()?);
            }
            let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
            Ok(ModDecl {
                is_pub,
                name,
                inline_items: Some(items),
                span: start.merge(end),
            })
        } else {
            let end = self.expect(&TokenKind::Semi, "';' after module name")?.span;
            Ok(ModDecl {
                is_pub,
                name,
                inline_items: None,
                span: start.merge(end),
            })
        }
    }

    fn parse_use(&mut self) -> Result<UseDecl, Diagnostic> {
        let start = self.expect(&TokenKind::Use, "'use'")?.span;
        let (first, _) = self.expect_ident("module or item path")?;
        let mut path = vec![first];
        let mut group = Vec::new();
        while self.eat(&TokenKind::ColonColon) {
            if self.eat(&TokenKind::Star) {
                path.push("*".to_string());
                break;
            }
            if self.eat(&TokenKind::LBrace) {
                while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                    if self.check(&TokenKind::Star) {
                        let star_span = self.advance().span;
                        if self.check(&TokenKind::As) {
                            return Err(Diagnostic::new(
                                DiagStage::Parser,
                                Some(self.peek().span),
                                "wildcard import '*' cannot have an alias",
                            ));
                        }
                        group.push(UseItem {
                            name: "*".to_string(),
                            alias: None,
                            span: star_span,
                        });
                    } else {
                        let (name, item_start) =
                            self.expect_ident("item name inside grouped use")?;
                        let (alias, item_end) = if self.eat(&TokenKind::As) {
                            let (a, aspan) = self.expect_ident("alias name")?;
                            (Some(a), aspan)
                        } else {
                            (None, item_start)
                        };
                        group.push(UseItem {
                            name,
                            alias,
                            span: item_start.merge(item_end),
                        });
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let rbrace = self
                    .expect(&TokenKind::RBrace, "'}' to close grouped use import")?
                    .span;
                if group.is_empty() {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(rbrace),
                        "empty grouped use import '{ }'",
                    ));
                }
                break;
            }
            let (seg, _) = self.expect_ident("path segment")?;
            path.push(seg);
        }
        let alias = if self.eat(&TokenKind::As) {
            if !group.is_empty() {
                return Err(Diagnostic::new(
                    DiagStage::Parser,
                    Some(self.peek().span),
                    "alias 'as' is not allowed after a grouped use import; alias items inside '{...}'",
                ));
            }
            if path.last().is_some_and(|s| s == "*") {
                return Err(Diagnostic::new(
                    DiagStage::Parser,
                    Some(self.peek().span),
                    "wildcard import '*' cannot have an alias",
                ));
            }
            Some(self.expect_ident("alias name")?.0)
        } else {
            None
        };
        let end = self
            .expect(&TokenKind::Semi, "';' after use declaration")?
            .span;
        Ok(UseDecl {
            path,
            alias,
            group,
            span: start.merge(end),
        })
    }

    fn parse_const(&mut self, is_pub: bool) -> Result<ConstDef, Diagnostic> {
        let start = self.expect(&TokenKind::Const, "'const'")?.span;
        let (name, _) = self.expect_ident("constant name")?;
        self.expect(&TokenKind::Colon, "':'")?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Eq, "'='")?;
        let value = self.parse_expr()?;
        let end = self.expect(&TokenKind::Semi, "';'")?.span;
        Ok(ConstDef {
            is_pub,
            name,
            ty,
            value,
            span: start.merge(end),
        })
    }

    fn parse_struct(&mut self, is_pub: bool) -> Result<StructDef, Diagnostic> {
        let start = self.expect(&TokenKind::Struct, "'struct'")?.span;
        let (name, _) = self.expect_ident("struct name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let fpub = self.eat(&TokenKind::Pub);
            let (fname, fspan) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let ty = self.parse_type()?;
            let end = ty.span;
            fields.push(FieldDef {
                is_pub: fpub,
                name: fname,
                ty,
                span: fspan.merge(end),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(StructDef {
            is_pub,
            name,
            def_module: String::new(),
            type_params,
            fields,
            span: start.merge(end),
        })
    }

    fn parse_enum(&mut self, is_pub: bool) -> Result<EnumDef, Diagnostic> {
        let start = self.expect(&TokenKind::Enum, "'enum'")?.span;
        let (name, _) = self.expect_ident("enum name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut variants = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let (vname, vspan) = self.expect_ident("variant name")?;
            let (payload, end) = if self.eat(&TokenKind::LParen) {
                let pty = self.parse_type()?;
                let close = self.expect(&TokenKind::RParen, "')'")?.span;
                (Some(pty), close)
            } else {
                (None, vspan)
            };
            variants.push(VariantDef {
                name: vname,
                payload,
                span: vspan.merge(end),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(EnumDef {
            is_pub,
            name,
            type_params,
            variants,
            span: start.merge(end),
        })
    }

    fn parse_impl(&mut self) -> Result<ImplBlock, Diagnostic> {
        let start = self.expect(&TokenKind::Impl, "'impl'")?.span;
        let type_params = self.parse_type_params()?;
        let (mut target, _) = self.expect_ident("struct or enum name")?;
        while self.eat(&TokenKind::ColonColon) {
            let (seg, _) = self.expect_ident("type path segment")?;
            target.push_str("::");
            target.push_str(&seg);
        }
        let type_args = if self.check(&TokenKind::Lt) {
            self.parse_type_args()?.0
        } else {
            Vec::new()
        };
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut methods = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let attrs = self.parse_attributes()?;
            let is_pub = self.eat(&TokenKind::Pub);
            methods.push(self.parse_fn(is_pub, attrs, Some((&target, &type_args)))?);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(ImplBlock {
            type_params,
            target,
            type_args,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_extern_block(&mut self) -> Result<ExternBlock, Diagnostic> {
        let start = self.expect(&TokenKind::Extern, "'extern'")?.span;
        let abi = match self.peek().kind.clone() {
            TokenKind::Str(s) => {
                self.advance();
                s
            }
            TokenKind::LBrace => "C".to_string(),
            _ => {
                return Err(Diagnostic::new(
                    DiagStage::Parser,
                    Some(self.peek().span),
                    format!(
                        "expected ABI string literal (e.g. \"C\") after 'extern', found {:?}",
                        self.peek().kind
                    ),
                ));
            }
        };
        self.expect(&TokenKind::LBrace, "'{' after extern ABI")?;
        let mut fns = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let is_pub = self.eat(&TokenKind::Pub);
            let fstart = self
                .expect(&TokenKind::Fn, "'fn' inside extern block")?
                .span;
            let (name, _) = self.expect_ident("extern function name")?;
            self.expect(&TokenKind::LParen, "'('")?;
            let mut params = Vec::new();
            while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
                let pstart = self.peek().span;
                let mutable = self.eat(&TokenKind::Mut);
                let (pname, _) = self.expect_ident("parameter name")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let ty = self.parse_type()?;
                let pend = ty.span;
                params.push(Param {
                    name: pname,
                    mutable,
                    ty,
                    span: pstart.merge(pend),
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "')'")?;
            let ret_ty = if self.eat(&TokenKind::Arrow) {
                Some(self.parse_type()?)
            } else {
                None
            };
            let mut contracts = FnContracts::default();
            loop {
                match self.peek().kind {
                    TokenKind::Requires => contracts.requires.push(self.parse_contract_clause()?),
                    TokenKind::Ensures => contracts.ensures.push(self.parse_contract_clause()?),
                    _ => break,
                }
            }
            let fend = self
                .expect(&TokenKind::Semi, "';' after extern function declaration")?
                .span;
            fns.push(ExternFnDecl {
                is_pub,
                link_name: name.clone(),
                name,
                params,
                ret_ty,
                contracts,
                span: fstart.merge(fend),
            });
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(ExternBlock {
            abi,
            fns,
            span: start.merge(end),
        })
    }

    fn make_impl_self_ty(target_name: &str, type_args: &[TypeExpr], span: Span) -> TypeExpr {
        if type_args.is_empty() {
            TypeExpr {
                kind: TypeExprKind::Named(target_name.to_string()),
                span,
            }
        } else {
            TypeExpr {
                kind: TypeExprKind::Generic(target_name.to_string(), type_args.to_vec()),
                span,
            }
        }
    }

    fn parse_fn(
        &mut self,
        is_pub: bool,
        attrs: FnAttrs,
        impl_target: Option<(&str, &[TypeExpr])>,
    ) -> Result<FnDef, Diagnostic> {
        let start = self.expect(&TokenKind::Fn, "'fn'")?.span;
        let (name, _) = self.expect_ident("function name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
            if let Some((target_name, target_args)) = impl_target {
                if self.check(&TokenKind::Amp)
                    && matches!(self.peek_nth(1).kind, TokenKind::Ident(ref s) if s == "self")
                {
                    let s = self.advance().span;
                    let e = self.advance().span;
                    params.push(Param {
                        name: "self".to_string(),
                        mutable: false,
                        ty: TypeExpr {
                            kind: TypeExprKind::Ref {
                                inner: Box::new(Self::make_impl_self_ty(
                                    target_name,
                                    target_args,
                                    e,
                                )),
                                mutable: false,
                            },
                            span: s.merge(e),
                        },
                        span: s.merge(e),
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    continue;
                }
                if self.check(&TokenKind::Amp)
                    && self.peek_nth(1).kind == TokenKind::Mut
                    && matches!(self.peek_nth(2).kind, TokenKind::Ident(ref s) if s == "self")
                {
                    let s = self.advance().span;
                    self.advance();
                    let e = self.advance().span;
                    params.push(Param {
                        name: "self".to_string(),
                        mutable: false,
                        ty: TypeExpr {
                            kind: TypeExprKind::Ref {
                                inner: Box::new(Self::make_impl_self_ty(
                                    target_name,
                                    target_args,
                                    e,
                                )),
                                mutable: true,
                            },
                            span: s.merge(e),
                        },
                        span: s.merge(e),
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    continue;
                }
                if matches!(self.peek().kind, TokenKind::Ident(ref s) if s == "self")
                    && self.peek_nth(1).kind != TokenKind::Colon
                {
                    let sp = self.advance().span;
                    params.push(Param {
                        name: "self".to_string(),
                        mutable: false,
                        ty: Self::make_impl_self_ty(target_name, target_args, sp),
                        span: sp,
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    continue;
                }
            }

            let pstart = self.peek().span;
            let mutable = self.eat(&TokenKind::Mut);
            let (pname, _) = self.expect_ident("parameter name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let ty = self.parse_type()?;
            let pend = ty.span;
            params.push(Param {
                name: pname,
                mutable,
                ty,
                span: pstart.merge(pend),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type()?)
        } else {
            None
        };

        let mut contracts = FnContracts::default();
        loop {
            match self.peek().kind {
                TokenKind::Requires => contracts.requires.push(self.parse_contract_clause()?),
                TokenKind::Ensures => contracts.ensures.push(self.parse_contract_clause()?),
                TokenKind::Decreases => contracts.decreases.push(self.parse_contract_clause()?),
                _ => break,
            }
        }

        let body = self.parse_block(false)?;
        let end = body.span;
        Ok(FnDef {
            is_pub,
            name,
            def_module: String::new(),
            type_params,
            is_total: attrs.is_total,
            is_test: attrs.is_test,
            params,
            ret_ty,
            contracts,
            body,
            span: start.merge(end),
        })
    }

    fn parse_contract_clause(&mut self) -> Result<ContractClause, Diagnostic> {
        let start = self.advance().span;
        self.expect(&TokenKind::LBrace, "'{' to start contract clause")?;
        let expr = self.parse_expr()?;
        let end = self
            .expect(&TokenKind::RBrace, "'}' to end contract clause")?
            .span;
        Ok(ContractClause {
            expr,
            span: start.merge(end),
        })
    }

    fn parse_array_len(&mut self) -> Result<ArrayLen, Diagnostic> {
        let tok = self.advance();
        match tok.kind {
            TokenKind::Int(n) if n > 0 => usize::try_from(n).map(ArrayLen::Lit).map_err(|_| {
                Diagnostic::new(DiagStage::Parser, Some(tok.span), "array length too large")
            }),
            TokenKind::Ident(mut name) => {
                while self.eat(&TokenKind::ColonColon) {
                    let (seg, _) = self.expect_ident("constant name")?;
                    name.push_str("::");
                    name.push_str(&seg);
                }
                Ok(ArrayLen::Const(name))
            }
            _ => Err(Diagnostic::new(
                DiagStage::Parser,
                Some(tok.span),
                "expected positive integer or constant name for array length",
            )),
        }
    }

    fn parse_type(&mut self) -> Result<TypeExpr, Diagnostic> {
        self.parse_type_inner(false)
    }

    fn parse_type_inner(&mut self, in_cast: bool) -> Result<TypeExpr, Diagnostic> {
        let start = self.peek().span;
        if self.eat(&TokenKind::Amp) {
            let mutable = self.eat(&TokenKind::Mut);
            if self.eat(&TokenKind::LBracket) {
                let elem = self.parse_type()?;
                let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                return Ok(TypeExpr {
                    kind: TypeExprKind::SliceRef {
                        elem: Box::new(elem),
                        mutable,
                    },
                    span: start.merge(end),
                });
            }
            let inner = self.parse_type_inner(in_cast)?;
            let end = inner.span;
            return Ok(TypeExpr {
                kind: TypeExprKind::Ref {
                    inner: Box::new(inner),
                    mutable,
                },
                span: start.merge(end),
            });
        }
        if self.eat(&TokenKind::LBracket) {
            let elem = self.parse_type()?;
            self.expect(&TokenKind::Semi, "';' in array type")?;
            let count = self.parse_array_len()?;
            let end = self.expect(&TokenKind::RBracket, "']'")?.span;
            return Ok(TypeExpr {
                kind: TypeExprKind::Array(Box::new(elem), count),
                span: start.merge(end),
            });
        }
        if self.eat(&TokenKind::LParen) {
            let end = self.expect(&TokenKind::RParen, "')' for unit type")?.span;
            return Ok(TypeExpr {
                kind: TypeExprKind::Unit,
                span: start.merge(end),
            });
        }
        let (mut name, mut end) = self.expect_ident("type name")?;
        while self.eat(&TokenKind::ColonColon) {
            let (seg, sp) = self.expect_ident("type path segment")?;
            name.push_str("::");
            name.push_str(&seg);
            end = sp;
        }
        if self.check(&TokenKind::Lt)
            && (!in_cast
                || (!is_primitive_scalar_type(&name) && self.looks_like_cast_generic_args()))
        {
            let (args, gt_end) = self.parse_type_args()?;
            return Ok(TypeExpr {
                kind: TypeExprKind::Generic(name, args),
                span: start.merge(gt_end),
            });
        }
        Ok(TypeExpr {
            kind: TypeExprKind::Named(name),
            span: start.merge(end),
        })
    }

    fn parse_block(&mut self, is_unsafe: bool) -> Result<Block, Diagnostic> {
        let start = self.expect(&TokenKind::LBrace, "'{'")?.span;
        let mut stmts = Vec::new();
        let mut tail = None;

        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            match self.peek().kind {
                TokenKind::Let => stmts.push(self.parse_let_stmt()?),
                TokenKind::Return => stmts.push(self.parse_return_stmt()?),
                TokenKind::Break => {
                    let s = self.advance().span;
                    let e = self.expect(&TokenKind::Semi, "';' after 'break'")?.span;
                    stmts.push(Stmt {
                        kind: StmtKind::Break,
                        span: s.merge(e),
                    });
                }
                TokenKind::Continue => {
                    let s = self.advance().span;
                    let e = self.expect(&TokenKind::Semi, "';' after 'continue'")?.span;
                    stmts.push(Stmt {
                        kind: StmtKind::Continue,
                        span: s.merge(e),
                    });
                }
                TokenKind::While => stmts.push(self.parse_while_stmt()?),
                TokenKind::For => stmts.push(self.parse_for_stmt()?),
                TokenKind::Assert => stmts.push(self.parse_assert_stmt()?),
                TokenKind::Assume => stmts.push(self.parse_assume_stmt()?),
                _ => {
                    let lhs = self.parse_unary()?;
                    let ended_with_rbrace =
                        self.pos > 0 && self.tokens[self.pos - 1].kind == TokenKind::RBrace;
                    let expr = if ended_with_rbrace
                        && matches!(
                            lhs.kind,
                            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
                        ) {
                        lhs
                    } else {
                        self.parse_bp_with_lhs(lhs, 1)?
                    };
                    if let Some(assign_op) = self.eat_assign_op() {
                        let value = self.parse_expr()?;
                        let semi = self.expect(&TokenKind::Semi, "';' after assignment")?.span;
                        let span = expr.span.merge(semi);
                        stmts.push(Stmt {
                            kind: StmtKind::Assign {
                                target: expr,
                                op: assign_op,
                                value,
                            },
                            span,
                        });
                    } else if self.eat(&TokenKind::Semi) {
                        let span = expr.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Expr(expr),
                            span,
                        });
                    } else if self.check(&TokenKind::RBrace) {
                        tail = Some(Box::new(expr));
                        break;
                    } else if matches!(
                        expr.kind,
                        ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
                    ) {
                        let span = expr.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Expr(expr),
                            span,
                        });
                    } else {
                        return Err(Diagnostic::new(
                            DiagStage::Parser,
                            Some(self.peek().span),
                            format!("expected ';' or '}}', found {:?}", self.peek().kind),
                        ));
                    }
                }
            }
        }

        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(Block {
            stmts,
            tail,
            is_unsafe,
            span: start.merge(end),
        })
    }

    fn eat_assign_op(&mut self) -> Option<Option<BinOp>> {
        let op = match self.peek().kind {
            TokenKind::Eq => Some(None),
            TokenKind::PlusEq => Some(Some(BinOp::Add)),
            TokenKind::MinusEq => Some(Some(BinOp::Sub)),
            TokenKind::StarEq => Some(Some(BinOp::Mul)),
            TokenKind::SlashEq => Some(Some(BinOp::Div)),
            TokenKind::PercentEq => Some(Some(BinOp::Rem)),
            TokenKind::AmpEq => Some(Some(BinOp::BitAnd)),
            TokenKind::PipeEq => Some(Some(BinOp::BitOr)),
            TokenKind::CaretEq => Some(Some(BinOp::BitXor)),
            _ => None,
        };
        if op.is_some() {
            self.advance();
        }
        op
    }

    fn parse_let_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Let, "'let'")?.span;
        let mutable = self.eat(&TokenKind::Mut);
        let (name, _) = self.expect_ident("variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;
        let init = self.parse_expr()?;
        let end = self.expect(&TokenKind::Semi, "';'")?.span;
        Ok(Stmt {
            kind: StmtKind::Let {
                name,
                mutable,
                ty,
                init,
            },
            span: start.merge(end),
        })
    }

    fn parse_return_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Return, "'return'")?.span;
        let val = if self.check(&TokenKind::Semi) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        let end = self.expect(&TokenKind::Semi, "';'")?.span;
        Ok(Stmt {
            kind: StmtKind::Return(val),
            span: start.merge(end),
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::While, "'while'")?.span;
        let prev = self.allow_struct_lit;
        self.allow_struct_lit = false;
        let cond = self.parse_expr();
        self.allow_struct_lit = prev;
        let cond = cond?;

        let mut invariants = Vec::new();
        let mut decreases = Vec::new();
        loop {
            match self.peek().kind {
                TokenKind::Invariant => invariants.push(self.parse_contract_clause()?),
                TokenKind::Decreases => decreases.push(self.parse_contract_clause()?),
                _ => break,
            }
        }

        let body = self.parse_block(false)?;
        let end = body.span;
        Ok(Stmt {
            kind: StmtKind::While {
                cond,
                invariants,
                decreases,
                body,
            },
            span: start.merge(end),
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start_sp = self.expect(&TokenKind::For, "'for'")?.span;
        let (var, _) = self.expect_ident("loop variable")?;
        self.expect(&TokenKind::In, "'in'")?;

        let prev = self.allow_struct_lit;
        self.allow_struct_lit = false;
        let lo = self.parse_expr();
        if lo.is_err() {
            self.allow_struct_lit = prev;
        }
        let lo = lo?;
        self.expect(&TokenKind::DotDot, "'..' in for range")?;
        let hi = self.parse_expr();
        self.allow_struct_lit = prev;
        let hi = hi?;

        let mut invariants = Vec::new();
        while self.check(&TokenKind::Invariant) {
            invariants.push(self.parse_contract_clause()?);
        }

        let body = self.parse_block(false)?;
        let end_sp = body.span;
        Ok(Stmt {
            kind: StmtKind::For {
                var,
                start: lo,
                end: hi,
                invariants,
                body,
            },
            span: start_sp.merge(end_sp),
        })
    }

    fn parse_assert_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Assert, "'assert'")?.span;
        self.expect(&TokenKind::LBrace, "'{' after 'assert'")?;
        let expr = self.parse_expr()?;
        let rbrace = self.expect(&TokenKind::RBrace, "'}'")?.span;
        let end = if self.eat(&TokenKind::Semi) {
            self.tokens[self.pos - 1].span
        } else {
            rbrace
        };
        Ok(Stmt {
            kind: StmtKind::Assert(expr),
            span: start.merge(end),
        })
    }

    fn parse_assume_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Assume, "'assume'")?.span;
        self.expect(&TokenKind::LBrace, "'{' after 'assume'")?;
        let expr = self.parse_expr()?;
        let rbrace = self.expect(&TokenKind::RBrace, "'}'")?.span;
        let end = if self.eat(&TokenKind::Semi) {
            self.tokens[self.pos - 1].span
        } else {
            rbrace
        };
        Ok(Stmt {
            kind: StmtKind::Assume(expr),
            span: start.merge(end),
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_bp(1)
    }

    fn parse_bp(&mut self, min_bp: u8) -> Result<Expr, Diagnostic> {
        let lhs = self.parse_unary()?;
        self.parse_bp_with_lhs(lhs, min_bp)
    }

    fn parse_bp_with_lhs(&mut self, mut lhs: Expr, min_bp: u8) -> Result<Expr, Diagnostic> {
        loop {
            if self.check(&TokenKind::As) {
                let l_bp = 17;
                if l_bp < min_bp {
                    break;
                }
                self.advance();
                let ty = self.parse_type_inner(true)?;
                let span = lhs.span.merge(ty.span);
                lhs = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    span,
                };
                continue;
            }

            let Some((op, l_bp, r_bp)) = self.infix_bp() else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            self.advance();
            let rhs = self.parse_bp(r_bp)?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }

        Ok(lhs)
    }

    fn infix_bp(&self) -> Option<(BinOp, u8, u8)> {
        let res = match self.peek().kind {
            TokenKind::Implies => (BinOp::Implies, 2, 1),
            TokenKind::PipePipe => (BinOp::Or, 3, 4),
            TokenKind::AmpAmp => (BinOp::And, 5, 6),
            TokenKind::EqEq => (BinOp::Eq, 7, 8),
            TokenKind::BangEq => (BinOp::Ne, 7, 8),
            TokenKind::Lt => (BinOp::Lt, 7, 8),
            TokenKind::Le => (BinOp::Le, 7, 8),
            TokenKind::Gt => (BinOp::Gt, 7, 8),
            TokenKind::Ge => (BinOp::Ge, 7, 8),
            TokenKind::Pipe => (BinOp::BitOr, 9, 10),
            TokenKind::Caret => (BinOp::BitXor, 11, 12),
            TokenKind::Amp => (BinOp::BitAnd, 13, 14),
            TokenKind::Shl => (BinOp::Shl, 15, 16),
            TokenKind::Shr => (BinOp::Shr, 15, 16),
            TokenKind::Plus => (BinOp::Add, 19, 20),
            TokenKind::Minus => (BinOp::Sub, 19, 20),
            TokenKind::Star => (BinOp::Mul, 21, 22),
            TokenKind::Slash => (BinOp::Div, 21, 22),
            TokenKind::Percent => (BinOp::Rem, 21, 22),
            _ => return None,
        };
        Some(res)
    }

    fn parse_unary(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.peek().span;
        match self.peek().kind {
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                self.advance();
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Star => {
                self.advance();
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Deref,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Amp => {
                self.advance();
                let op = if self.eat(&TokenKind::Mut) {
                    UnaryOp::RefMut
                } else {
                    UnaryOp::Ref
                };
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(&TokenKind::Dot) {
                let (name, nspan) = self.expect_ident("field or method name")?;
                if self.check(&TokenKind::ColonColon) && self.peek_nth(1).kind == TokenKind::Lt {
                    self.advance(); // `::`
                    let (type_args, _) = self.parse_type_args()?;
                    self.expect(&TokenKind::LParen, "'(' after method type arguments")?;
                    let prev = self.allow_struct_lit;
                    self.allow_struct_lit = true;
                    let args = self.parse_arg_list();
                    self.allow_struct_lit = prev;
                    let args = args?;
                    let end = self.expect(&TokenKind::RParen, "')'")?.span;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::MethodCall {
                            receiver: Box::new(expr),
                            method: name,
                            type_args,
                            args,
                        },
                        span,
                    };
                } else if self.eat(&TokenKind::LParen) {
                    let prev = self.allow_struct_lit;
                    self.allow_struct_lit = true;
                    let args = self.parse_arg_list();
                    self.allow_struct_lit = prev;
                    let args = args?;
                    let end = self.expect(&TokenKind::RParen, "')'")?.span;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::MethodCall {
                            receiver: Box::new(expr),
                            method: name,
                            type_args: Vec::new(),
                            args,
                        },
                        span,
                    };
                } else {
                    let span = expr.span.merge(nspan);
                    expr = Expr {
                        kind: ExprKind::Field {
                            base: Box::new(expr),
                            field: name,
                        },
                        span,
                    };
                }
            } else if self.eat(&TokenKind::LBracket) {
                if self.eat(&TokenKind::DotDot) {
                    let end_expr = if self.check(&TokenKind::RBracket) {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()?))
                    };
                    let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::Slice {
                            base: Box::new(expr),
                            start: None,
                            end: end_expr,
                        },
                        span,
                    };
                } else {
                    let first = self.parse_expr()?;
                    if self.eat(&TokenKind::DotDot) {
                        let end_expr = if self.check(&TokenKind::RBracket) {
                            None
                        } else {
                            Some(Box::new(self.parse_expr()?))
                        };
                        let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                        let span = expr.span.merge(end);
                        expr = Expr {
                            kind: ExprKind::Slice {
                                base: Box::new(expr),
                                start: Some(Box::new(first)),
                                end: end_expr,
                            },
                            span,
                        };
                    } else {
                        let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                        let span = expr.span.merge(end);
                        expr = Expr {
                            kind: ExprKind::Index {
                                base: Box::new(expr),
                                index: Box::new(first),
                            },
                            span,
                        };
                    }
                }
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, Diagnostic> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::IntLit(v),
                    span: tok.span,
                })
            }
            TokenKind::Byte(b) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::ByteLit(b),
                    span: tok.span,
                })
            }
            TokenKind::Float(s) => {
                self.advance();
                let v = s.parse::<f64>().map_err(|_| {
                    Diagnostic::new(
                        DiagStage::Parser,
                        Some(tok.span),
                        format!("invalid float literal '{s}'"),
                    )
                })?;
                if !v.is_finite() {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(tok.span),
                        format!("float literal '{s}' out of range"),
                    ));
                }
                Ok(Expr {
                    kind: ExprKind::FloatLit(v),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(true),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(false),
                    span: tok.span,
                })
            }
            TokenKind::Str(s) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::StrLit(s),
                    span: tok.span,
                })
            }
            TokenKind::Old => {
                self.advance();
                self.expect(&TokenKind::LParen, "'(' after 'old'")?;
                let inner = self.parse_expr()?;
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                Ok(Expr {
                    kind: ExprKind::Old(Box::new(inner)),
                    span: tok.span.merge(end),
                })
            }
            TokenKind::Forall => {
                // Syntax: forall(k in lo..hi => body)
                self.advance();
                self.expect(&TokenKind::LParen, "'(' after 'forall'")?;
                let (var, _) = self.expect_ident("quantifier variable")?;
                self.expect(&TokenKind::In, "'in'")?;
                let start_e = self.parse_expr()?;
                self.expect(&TokenKind::DotDot, "'..'")?;
                let end_e = self.parse_expr()?;
                self.expect(&TokenKind::FatArrow, "'=>'")?;
                let body = self.parse_expr()?;
                let close = self.expect(&TokenKind::RParen, "')'")?.span;
                Ok(Expr {
                    kind: ExprKind::Forall {
                        var,
                        start: Box::new(start_e),
                        end: Box::new(end_e),
                        body: Box::new(body),
                    },
                    span: tok.span.merge(close),
                })
            }
            TokenKind::LParen => {
                self.advance();
                if self.eat(&TokenKind::RParen) {
                    let end = self.tokens[self.pos - 1].span;
                    return Ok(Expr {
                        kind: ExprKind::UnitLit,
                        span: tok.span.merge(end),
                    });
                }
                let prev = self.allow_struct_lit;
                self.allow_struct_lit = true;
                let expr = self.parse_expr();
                self.allow_struct_lit = prev;
                let expr = expr?;
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                Ok(Expr {
                    kind: expr.kind,
                    span: tok.span.merge(end),
                })
            }
            TokenKind::LBracket => {
                self.advance();
                if self.eat(&TokenKind::RBracket) {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(tok.span),
                        "empty array literals are not supported",
                    ));
                }
                let first = self.parse_expr()?;
                if self.eat(&TokenKind::Semi) {
                    let count = self.parse_array_len()?;
                    let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                    return Ok(Expr {
                        kind: ExprKind::ArrayRepeat {
                            elem: Box::new(first),
                            count,
                        },
                        span: tok.span.merge(end),
                    });
                }
                let mut elems = vec![first];
                while self.eat(&TokenKind::Comma) {
                    if self.check(&TokenKind::RBracket) {
                        break;
                    }
                    elems.push(self.parse_expr()?);
                }
                let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                Ok(Expr {
                    kind: ExprKind::ArrayLit(elems),
                    span: tok.span.merge(end),
                })
            }
            TokenKind::If => self.parse_if_expr(),
            TokenKind::Match => self.parse_match_expr(),
            TokenKind::Unsafe => {
                self.advance();
                let block = self.parse_block(true)?;
                let span = tok.span.merge(block.span);
                Ok(Expr {
                    kind: ExprKind::Block(block),
                    span,
                })
            }
            TokenKind::LBrace => {
                let block = self.parse_block(false)?;
                let span = block.span;
                Ok(Expr {
                    kind: ExprKind::Block(block),
                    span,
                })
            }
            TokenKind::Ident(mut name) => {
                self.advance();
                let mut end = tok.span;
                let mut type_args: Option<Vec<TypeExpr>> = None;

                while self.check(&TokenKind::ColonColon) {
                    if self.peek_nth(1).kind == TokenKind::Lt {
                        self.advance(); // `::`
                        let (targs, gt_end) = self.parse_type_args()?;
                        type_args = Some(targs);
                        end = gt_end;
                        break;
                    }
                    self.advance(); // `::`
                    let (seg, seg_sp) = self.expect_ident("path segment")?;
                    name.push_str("::");
                    name.push_str(&seg);
                    end = seg_sp;
                }

                let last_seg = name.rsplit("::").next().unwrap_or(&name);
                let is_upper = last_seg
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase());

                if type_args.is_none()
                    && is_upper
                    && self.check(&TokenKind::Lt)
                    && self.looks_like_bare_generic_args(self.allow_struct_lit)
                {
                    let (targs, gt_end) = self.parse_type_args()?;
                    type_args = Some(targs);
                    end = gt_end;
                }

                if let Some(targs) = type_args {
                    if self.eat(&TokenKind::ColonColon) {
                        let (member, member_sp) =
                            self.expect_ident("associated item or variant name")?;
                        let method_type_args = if self.check(&TokenKind::ColonColon)
                            && self.peek_nth(1).kind == TokenKind::Lt
                        {
                            self.advance(); // `::`
                            self.parse_type_args()?.0
                        } else {
                            Vec::new()
                        };
                        if self.eat(&TokenKind::LParen) {
                            let prev = self.allow_struct_lit;
                            self.allow_struct_lit = true;
                            let args = self.parse_arg_list();
                            self.allow_struct_lit = prev;
                            let args = args?;
                            let close = self.expect(&TokenKind::RParen, "')'")?.span;
                            return Ok(Expr {
                                kind: ExprKind::AssocCall {
                                    type_name: name,
                                    type_args: targs,
                                    member,
                                    method_type_args,
                                    args,
                                },
                                span: tok.span.merge(close),
                            });
                        }
                        if !method_type_args.is_empty() {
                            return Err(Diagnostic::new(
                                DiagStage::Parser,
                                Some(self.peek().span),
                                "expected '(' after generic associated function type arguments",
                            ));
                        }
                        return Ok(Expr {
                            kind: ExprKind::EnumUnit {
                                enum_name: name,
                                type_args: targs,
                                variant: member,
                            },
                            span: tok.span.merge(member_sp),
                        });
                    }
                    if self.eat(&TokenKind::LParen) {
                        let prev = self.allow_struct_lit;
                        self.allow_struct_lit = true;
                        let args = self.parse_arg_list();
                        self.allow_struct_lit = prev;
                        let args = args?;
                        let close = self.expect(&TokenKind::RParen, "')'")?.span;
                        return Ok(Expr {
                            kind: ExprKind::Call {
                                callee: name,
                                type_args: targs,
                                args,
                            },
                            span: tok.span.merge(close),
                        });
                    }
                    if self.allow_struct_lit && self.check(&TokenKind::LBrace) && is_upper {
                        let (fields, close) = self.parse_struct_lit_fields()?;
                        return Ok(Expr {
                            kind: ExprKind::StructLit {
                                name,
                                type_args: targs,
                                fields,
                            },
                            span: tok.span.merge(close),
                        });
                    }
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        format!(
                            "expected '(', '::', or '{{' after generic type arguments on '{name}'"
                        ),
                    ));
                }

                if self.eat(&TokenKind::LParen) {
                    let prev = self.allow_struct_lit;
                    self.allow_struct_lit = true;
                    let args = self.parse_arg_list();
                    self.allow_struct_lit = prev;
                    let args = args?;
                    let close = self.expect(&TokenKind::RParen, "')'")?.span;
                    return Ok(Expr {
                        kind: ExprKind::Call {
                            callee: name,
                            type_args: Vec::new(),
                            args,
                        },
                        span: tok.span.merge(close),
                    });
                }
                if self.allow_struct_lit && self.check(&TokenKind::LBrace) && is_upper {
                    let (fields, close) = self.parse_struct_lit_fields()?;
                    return Ok(Expr {
                        kind: ExprKind::StructLit {
                            name,
                            type_args: Vec::new(),
                            fields,
                        },
                        span: tok.span.merge(close),
                    });
                }
                Ok(Expr {
                    kind: ExprKind::Ident(name),
                    span: tok.span.merge(end),
                })
            }
            _ => Err(Diagnostic::new(
                DiagStage::Parser,
                Some(tok.span),
                format!("unexpected token in expression: {:?}", tok.kind),
            )),
        }
    }

    fn parse_if_expr(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.expect(&TokenKind::If, "'if'")?.span;
        let prev = self.allow_struct_lit;
        self.allow_struct_lit = false;
        let cond = self.parse_expr();
        self.allow_struct_lit = prev;
        let cond = cond?;

        let then_block = self.parse_block(false)?;
        let mut end = then_block.span;
        let else_branch = if self.eat(&TokenKind::Else) {
            if self.check(&TokenKind::If) {
                let elif = self.parse_if_expr()?;
                end = elif.span;
                Some(Box::new(elif))
            } else {
                let eb = self.parse_block(false)?;
                end = eb.span;
                Some(Box::new(Expr {
                    kind: ExprKind::Block(eb),
                    span: end,
                }))
            }
        } else {
            None
        };

        Ok(Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            span: start.merge(end),
        })
    }

    fn parse_match_expr(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.expect(&TokenKind::Match, "'match'")?.span;
        let prev = self.allow_struct_lit;
        self.allow_struct_lit = false;
        let scrutinee = self.parse_expr();
        self.allow_struct_lit = prev;
        let scrutinee = scrutinee?;

        self.expect(&TokenKind::LBrace, "'{' after match expression")?;
        let mut arms = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let pattern = self.parse_pattern()?;
            self.expect(&TokenKind::FatArrow, "'=>' in match arm")?;
            let body = self.parse_expr()?;
            let arm_span = pattern.span.merge(body.span);
            let is_block = matches!(
                body.kind,
                ExprKind::Block(_) | ExprKind::If { .. } | ExprKind::Match { .. }
            );
            arms.push(MatchArm {
                pattern,
                body,
                span: arm_span,
            });
            if !self.eat(&TokenKind::Comma) && !is_block {
                break;
            }
        }
        let end = self
            .expect(&TokenKind::RBrace, "'}' after match arms")?
            .span;
        if arms.is_empty() {
            return Err(Diagnostic::new(
                DiagStage::Parser,
                Some(start.merge(end)),
                "match expression must have at least one arm",
            ));
        }
        Ok(Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: start.merge(end),
        })
    }

    fn parse_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Minus => {
                self.advance();
                let num = self.advance();
                if let TokenKind::Int(v) = num.kind {
                    Ok(Pattern {
                        kind: PatternKind::IntLit(-v),
                        span: tok.span.merge(num.span),
                    })
                } else {
                    Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(num.span),
                        "expected integer literal after '-' in pattern",
                    ))
                }
            }
            TokenKind::Int(v) => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::IntLit(v),
                    span: tok.span,
                })
            }
            TokenKind::Byte(b) => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::ByteLit(b),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::BoolLit(true),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::BoolLit(false),
                    span: tok.span,
                })
            }
            TokenKind::Ident(s) if s == "_" => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::Wildcard,
                    span: tok.span,
                })
            }
            TokenKind::Ident(first) => {
                self.advance();
                let mut segs = vec![first];
                let mut enum_type_args = Vec::new();
                let mut end = tok.span;
                loop {
                    if self.check(&TokenKind::ColonColon) {
                        if self.peek_nth(1).kind == TokenKind::Lt {
                            self.advance(); // `::`
                            let (targs, _) = self.parse_type_args()?;
                            enum_type_args = targs;
                            self.expect(
                                &TokenKind::ColonColon,
                                "'::' after enum type arguments in pattern",
                            )?;
                            let (variant, sp) = self.expect_ident("enum variant name")?;
                            segs.push(variant);
                            end = sp;
                            break;
                        }
                        self.advance(); // `::`
                        let (seg, sp) = self.expect_ident("pattern path segment")?;
                        segs.push(seg);
                        end = sp;
                    } else if self.check(&TokenKind::Lt) {
                        let (targs, _) = self.parse_type_args()?;
                        enum_type_args = targs;
                        self.expect(
                            &TokenKind::ColonColon,
                            "'::' after enum type arguments in pattern",
                        )?;
                        let (variant, sp) = self.expect_ident("enum variant name")?;
                        segs.push(variant);
                        end = sp;
                        break;
                    } else {
                        break;
                    }
                }
                let binding = if self.eat(&TokenKind::LParen) {
                    let (b, _) = self.expect_ident("pattern binding variable")?;
                    end = self.expect(&TokenKind::RParen, "')'")?.span;
                    Some(b)
                } else {
                    None
                };
                let (enum_name, variant) = if segs.len() >= 2 {
                    let variant = segs.pop().unwrap();
                    (Some(segs.join("::")), variant)
                } else {
                    (None, segs.pop().unwrap())
                };
                Ok(Pattern {
                    kind: PatternKind::Variant {
                        enum_name,
                        enum_type_args,
                        variant,
                        binding,
                    },
                    span: tok.span.merge(end),
                })
            }
            _ => Err(Diagnostic::new(
                DiagStage::Parser,
                Some(tok.span),
                format!("unexpected token in match pattern: {:?}", tok.kind),
            )),
        }
    }

    fn parse_struct_lit_fields(&mut self) -> Result<(StructLitFields, Span), Diagnostic> {
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let (fname, fspan) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let fval = self.parse_expr()?;
            let span = fspan.merge(fval.span);
            fields.push((fname, fval, span));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok((fields, close))
    }

    fn parse_arg_list(&mut self) -> Result<Vec<Expr>, Diagnostic> {
        let mut args = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
            args.push(self.parse_expr()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(args)
    }
}

fn is_primitive_scalar_type(name: &str) -> bool {
    matches!(
        name,
        "i64" | "i32" | "u32" | "u8" | "usize" | "f64" | "bool" | "str"
    )
}
