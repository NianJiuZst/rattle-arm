use crate::ast::*;
use crate::lexer::{Token, TokenKind, lex};
use crate::span::{DiagStage, Diagnostic, Span};

pub fn parse(source: &str) -> Result<Program, Diagnostic> {
    let tokens = lex(source)?;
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

    fn parse_program(&mut self) -> Result<Program, Diagnostic> {
        let mut items = Vec::new();
        while !self.check(&TokenKind::Eof) {
            items.push(self.parse_item()?);
        }
        Ok(Program { items })
    }

    fn parse_item(&mut self) -> Result<Item, Diagnostic> {
        let is_total = self.parse_attributes()?;
        let _is_pub = self.eat(&TokenKind::Pub);
        match self.peek().kind {
            TokenKind::Struct => {
                if is_total {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "#[total] attribute is only valid on functions",
                    ));
                }
                Ok(Item::Struct(self.parse_struct()?))
            }
            TokenKind::Impl => {
                if is_total {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(self.peek().span),
                        "#[total] attribute is only valid on functions",
                    ));
                }
                Ok(Item::Impl(self.parse_impl()?))
            }
            TokenKind::Fn => Ok(Item::Function(self.parse_fn(is_total, None)?)),
            _ => Err(Diagnostic::new(
                DiagStage::Parser,
                Some(self.peek().span),
                format!(
                    "expected top-level item ('fn', 'struct', or 'impl'), found {:?}",
                    self.peek().kind
                ),
            )),
        }
    }

    fn parse_attributes(&mut self) -> Result<bool, Diagnostic> {
        let mut is_total = false;
        while self.eat(&TokenKind::Hash) {
            self.expect(&TokenKind::LBracket, "'[' after '#'")?;
            let (attr, span) = self.expect_ident("attribute name")?;
            self.expect(&TokenKind::RBracket, "']' after attribute")?;
            match attr.as_str() {
                "total" => is_total = true,
                _ => {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(span),
                        format!("unknown attribute '#[{attr}]' (supported: #[total])"),
                    ));
                }
            }
        }
        Ok(is_total)
    }

    fn parse_struct(&mut self) -> Result<StructDef, Diagnostic> {
        let start = self.expect(&TokenKind::Struct, "'struct'")?.span;
        let (name, _) = self.expect_ident("struct name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let _ = self.eat(&TokenKind::Pub);
            let (fname, fspan) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let ty = self.parse_type()?;
            let end = ty.span;
            fields.push(FieldDef {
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
            name,
            fields,
            span: start.merge(end),
        })
    }

    fn parse_impl(&mut self) -> Result<ImplBlock, Diagnostic> {
        let start = self.expect(&TokenKind::Impl, "'impl'")?.span;
        let (target, _) = self.expect_ident("struct name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut methods = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let is_total = self.parse_attributes()?;
            let _ = self.eat(&TokenKind::Pub);
            methods.push(self.parse_fn(is_total, Some(&target))?);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(ImplBlock {
            target,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_fn(&mut self, is_total: bool, impl_target: Option<&str>) -> Result<FnDef, Diagnostic> {
        let start = self.expect(&TokenKind::Fn, "'fn'")?.span;
        let (name, _) = self.expect_ident("function name")?;
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
            // Support `&self`, `&mut self`, `self` inside `impl` blocks
            if let Some(target_name) = impl_target {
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
                                inner: Box::new(TypeExpr {
                                    kind: TypeExprKind::Named(target_name.to_string()),
                                    span: e,
                                }),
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
                                inner: Box::new(TypeExpr {
                                    kind: TypeExprKind::Named(target_name.to_string()),
                                    span: e,
                                }),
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
                        ty: TypeExpr {
                            kind: TypeExprKind::Named(target_name.to_string()),
                            span: sp,
                        },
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
                TokenKind::Requires => {
                    contracts.requires.push(self.parse_contract_clause()?);
                }
                TokenKind::Ensures => {
                    contracts.ensures.push(self.parse_contract_clause()?);
                }
                TokenKind::Decreases => {
                    contracts.decreases.push(self.parse_contract_clause()?);
                }
                _ => break,
            }
        }

        let body = self.parse_block(false)?;
        let end = body.span;
        Ok(FnDef {
            name,
            is_total,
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

    fn parse_type(&mut self) -> Result<TypeExpr, Diagnostic> {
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
            let inner = self.parse_type()?;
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
            let count_tok = self.advance();
            let count = match count_tok.kind {
                TokenKind::Int(n) if n >= 0 => usize::try_from(n).map_err(|_| {
                    Diagnostic::new(
                        DiagStage::Parser,
                        Some(count_tok.span),
                        "array length too large",
                    )
                })?,
                _ => {
                    return Err(Diagnostic::new(
                        DiagStage::Parser,
                        Some(count_tok.span),
                        "expected non-negative integer array length",
                    ));
                }
            };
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
        let (name, span) = self.expect_ident("type name")?;
        Ok(TypeExpr {
            kind: TypeExprKind::Named(name),
            span,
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
                TokenKind::While => stmts.push(self.parse_while_stmt()?),
                TokenKind::Assert => stmts.push(self.parse_assert_stmt()?),
                TokenKind::Assume => stmts.push(self.parse_assume_stmt()?),
                _ => {
                    let expr = self.parse_expr()?;
                    if self.eat(&TokenKind::Eq) {
                        let value = self.parse_expr()?;
                        let semi = self.expect(&TokenKind::Semi, "';' after assignment")?.span;
                        let span = expr.span.merge(semi);
                        stmts.push(Stmt {
                            kind: StmtKind::Assign {
                                target: expr,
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
                    } else if matches!(expr.kind, ExprKind::If { .. } | ExprKind::Block(_)) {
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
        let mut lhs = self.parse_unary()?;

        loop {
            if self.check(&TokenKind::As) {
                let l_bp = 17;
                if l_bp < min_bp {
                    break;
                }
                self.advance();
                let ty = self.parse_type()?;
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
            TokenKind::Implies => (BinOp::Implies, 2, 1), // right-associative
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
                if self.eat(&TokenKind::LParen) {
                    let args = self.parse_arg_list()?;
                    let end = self.expect(&TokenKind::RParen, "')'")?.span;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::MethodCall {
                            receiver: Box::new(expr),
                            method: name,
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
                    let cnt_tok = self.advance();
                    let count = match cnt_tok.kind {
                        TokenKind::Int(n) if n > 0 => usize::try_from(n).map_err(|_| {
                            Diagnostic::new(
                                DiagStage::Parser,
                                Some(cnt_tok.span),
                                "array repeat count too large",
                            )
                        })?,
                        _ => {
                            return Err(Diagnostic::new(
                                DiagStage::Parser,
                                Some(cnt_tok.span),
                                "expected positive integer repeat count",
                            ));
                        }
                    };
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
                if self.eat(&TokenKind::ColonColon) {
                    let (assoc, aspan) = self.expect_ident("associated function name")?;
                    name = format!("{name}::{assoc}");
                    end = aspan;
                }
                if self.eat(&TokenKind::LParen) {
                    let prev = self.allow_struct_lit;
                    self.allow_struct_lit = true;
                    let args = self.parse_arg_list();
                    self.allow_struct_lit = prev;
                    let args = args?;
                    let close = self.expect(&TokenKind::RParen, "')'")?.span;
                    return Ok(Expr {
                        kind: ExprKind::Call { callee: name, args },
                        span: tok.span.merge(close),
                    });
                }
                if self.allow_struct_lit
                    && self.check(&TokenKind::LBrace)
                    && !name.contains("::")
                    && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                {
                    self.advance(); // '{'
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
                    return Ok(Expr {
                        kind: ExprKind::StructLit { name, fields },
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
