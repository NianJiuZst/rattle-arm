use crate::span::{DiagStage, Diagnostic, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    // Keywords
    Fn,
    Pub,
    Struct,
    Impl,
    Let,
    Mut,
    If,
    Else,
    While,
    Return,
    True,
    False,
    As,
    Unsafe,
    Requires,
    Ensures,
    Invariant,
    Decreases,
    Assert,
    Assume,
    Old,

    // Literals & identifiers
    Ident(String),
    Int(i128),
    Str(String),

    // Punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    ColonColon,
    Semi,
    Dot,
    DotDot,
    Arrow,   // ->
    Implies, // ==>
    Hash,    // #

    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Bang,
    Eq,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Shl,
    Shr,

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn lex(source: &str) -> Result<Vec<Token>, Diagnostic> {
    let bytes = source.as_bytes();
    let mut pos = 0usize;
    let mut tokens = Vec::new();

    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        // Line comment
        if b == b'/' && pos + 1 < bytes.len() && bytes[pos + 1] == b'/' {
            pos += 2;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        // Block comment (supports nesting)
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
            if depth > 0 {
                return Err(Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, bytes.len())),
                    "unterminated block comment",
                ));
            }
            continue;
        }

        let start = pos;

        // String literal
        if b == b'"' {
            pos += 1;
            let mut val = String::new();
            let mut closed = false;
            while pos < bytes.len() {
                let c = bytes[pos];
                if c == b'"' {
                    pos += 1;
                    closed = true;
                    break;
                }
                if c == b'\\' {
                    pos += 1;
                    if pos >= bytes.len() {
                        break;
                    }
                    match bytes[pos] {
                        b'n' => val.push('\n'),
                        b'r' => val.push('\r'),
                        b't' => val.push('\t'),
                        b'\\' => val.push('\\'),
                        b'"' => val.push('"'),
                        b'0' => val.push('\0'),
                        other => {
                            return Err(Diagnostic::new(
                                DiagStage::Lexer,
                                Some(Span::new(pos - 1, pos + 1)),
                                format!("unknown escape sequence '\\{}'", other as char),
                            ));
                        }
                    }
                    pos += 1;
                } else {
                    // Preserve UTF-8 characters properly
                    let rest = &source[pos..];
                    let ch = rest.chars().next().unwrap();
                    val.push(ch);
                    pos += ch.len_utf8();
                }
            }
            if !closed {
                return Err(Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, pos)),
                    "unterminated string literal",
                ));
            }
            tokens.push(Token {
                kind: TokenKind::Str(val),
                span: Span::new(start, pos),
            });
            continue;
        }

        // Number literal (decimal or 0x hex)
        if b.is_ascii_digit() {
            let mut radix = 10u32;
            if b == b'0'
                && pos + 1 < bytes.len()
                && (bytes[pos + 1] == b'x' || bytes[pos + 1] == b'X')
            {
                radix = 16;
                pos += 2;
            }
            let num_start = pos;
            let mut digits = String::new();
            while pos < bytes.len() {
                let c = bytes[pos];
                if c == b'_' {
                    pos += 1;
                } else if (radix == 10 && c.is_ascii_digit())
                    || (radix == 16 && c.is_ascii_hexdigit())
                {
                    digits.push(c as char);
                    pos += 1;
                } else {
                    break;
                }
            }
            if digits.is_empty() {
                return Err(Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, pos.max(num_start))),
                    "invalid integer literal",
                ));
            }
            let value = i128::from_str_radix(&digits, radix).map_err(|_| {
                Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, pos)),
                    "integer literal out of range",
                )
            })?;
            tokens.push(Token {
                kind: TokenKind::Int(value),
                span: Span::new(start, pos),
            });
            continue;
        }

        // Identifier or keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            pos += 1;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
            }
            let ident = &source[start..pos];
            let kind = match ident {
                "fn" => TokenKind::Fn,
                "pub" => TokenKind::Pub,
                "struct" => TokenKind::Struct,
                "impl" => TokenKind::Impl,
                "let" => TokenKind::Let,
                "mut" => TokenKind::Mut,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "while" => TokenKind::While,
                "return" => TokenKind::Return,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                "as" => TokenKind::As,
                "unsafe" => TokenKind::Unsafe,
                "requires" => TokenKind::Requires,
                "ensures" => TokenKind::Ensures,
                "invariant" => TokenKind::Invariant,
                "decreases" => TokenKind::Decreases,
                "assert" => TokenKind::Assert,
                "assume" => TokenKind::Assume,
                "old" => TokenKind::Old,
                _ => TokenKind::Ident(ident.to_string()),
            };
            tokens.push(Token {
                kind,
                span: Span::new(start, pos),
            });
            continue;
        }

        // Multi-character operators first
        if pos + 2 < bytes.len() && &bytes[pos..pos + 3] == b"==>" {
            pos += 3;
            tokens.push(Token {
                kind: TokenKind::Implies,
                span: Span::new(start, pos),
            });
            continue;
        }
        if pos + 1 < bytes.len() {
            let two = &bytes[pos..pos + 2];
            let kind = match two {
                b"->" => Some(TokenKind::Arrow),
                b"::" => Some(TokenKind::ColonColon),
                b".." => Some(TokenKind::DotDot),
                b"&&" => Some(TokenKind::AmpAmp),
                b"||" => Some(TokenKind::PipePipe),
                b"==" => Some(TokenKind::EqEq),
                b"!=" => Some(TokenKind::BangEq),
                b"<=" => Some(TokenKind::Le),
                b">=" => Some(TokenKind::Ge),
                b"<<" => Some(TokenKind::Shl),
                b">>" => Some(TokenKind::Shr),
                _ => None,
            };
            if let Some(kind) = kind {
                pos += 2;
                tokens.push(Token {
                    kind,
                    span: Span::new(start, pos),
                });
                continue;
            }
        }

        // Single-character punctuation/operators
        let kind = match b {
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b',' => TokenKind::Comma,
            b':' => TokenKind::Colon,
            b';' => TokenKind::Semi,
            b'.' => TokenKind::Dot,
            b'#' => TokenKind::Hash,
            b'+' => TokenKind::Plus,
            b'-' => TokenKind::Minus,
            b'*' => TokenKind::Star,
            b'/' => TokenKind::Slash,
            b'%' => TokenKind::Percent,
            b'&' => TokenKind::Amp,
            b'|' => TokenKind::Pipe,
            b'^' => TokenKind::Caret,
            b'!' => TokenKind::Bang,
            b'=' => TokenKind::Eq,
            b'<' => TokenKind::Lt,
            b'>' => TokenKind::Gt,
            _ => {
                return Err(Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, pos + 1)),
                    format!("unexpected character '{}'", b as char),
                ));
            }
        };
        pos += 1;
        tokens.push(Token {
            kind,
            span: Span::new(start, pos),
        });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::new(source.len(), source.len()),
    });
    Ok(tokens)
}
