use crate::span::{DiagStage, Diagnostic, FileId, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    // Keywords
    Fn,
    Pub,
    Mod,
    Use,
    Const,
    Struct,
    Enum,
    Impl,
    Extern,
    Let,
    Mut,
    If,
    Else,
    Match,
    While,
    For,
    In,
    Break,
    Continue,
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
    Forall,

    // Literals & identifiers
    Ident(String),
    Int(i128),
    Float(String),
    Str(String),
    Byte(u8),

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
    Arrow,    // ->
    FatArrow, // =>
    Implies,  // ==>
    Hash,     // #

    // Operators & compound assignments
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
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

pub fn lex_with_file(source: &str, file_id: FileId) -> Result<Vec<Token>, Diagnostic> {
    let mut tokens = lex(source).map_err(|mut d| {
        if let Some(span) = &mut d.span {
            span.file_id = file_id;
        }
        d
    })?;
    if file_id != 0 {
        for tok in &mut tokens {
            tok.span.file_id = file_id;
        }
    }
    Ok(tokens)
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

        // Number literal (decimal, 0x hex, or 0b binary)
        if b.is_ascii_digit() {
            let mut radix = 10u32;
            if b == b'0' && pos + 1 < bytes.len() {
                match bytes[pos + 1] {
                    b'x' | b'X' => {
                        radix = 16;
                        pos += 2;
                    }
                    b'b' | b'B' => {
                        radix = 2;
                        pos += 2;
                    }
                    _ => {}
                }
            }
            let num_start = pos;
            let mut digits = String::new();
            while pos < bytes.len() {
                let c = bytes[pos];
                if c == b'_' {
                    pos += 1;
                } else if (radix == 10 && c.is_ascii_digit())
                    || (radix == 16 && c.is_ascii_hexdigit())
                    || (radix == 2 && (c == b'0' || c == b'1'))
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
            if radix == 10 {
                let mut is_float = false;
                let mut float_str = digits.clone();

                if pos + 1 < bytes.len() && bytes[pos] == b'.' && bytes[pos + 1].is_ascii_digit() {
                    is_float = true;
                    float_str.push('.');
                    pos += 1;
                    while pos < bytes.len() {
                        let c = bytes[pos];
                        if c == b'_' {
                            pos += 1;
                        } else if c.is_ascii_digit() {
                            float_str.push(c as char);
                            pos += 1;
                        } else {
                            break;
                        }
                    }
                }

                if pos < bytes.len() && (bytes[pos] == b'e' || bytes[pos] == b'E') {
                    is_float = true;
                    float_str.push(bytes[pos] as char);
                    pos += 1;
                    if pos < bytes.len() && (bytes[pos] == b'+' || bytes[pos] == b'-') {
                        float_str.push(bytes[pos] as char);
                        pos += 1;
                    }
                    let mut exp_digits = 0usize;
                    while pos < bytes.len() {
                        let c = bytes[pos];
                        if c == b'_' {
                            pos += 1;
                        } else if c.is_ascii_digit() {
                            float_str.push(c as char);
                            exp_digits += 1;
                            pos += 1;
                        } else {
                            break;
                        }
                    }
                    if exp_digits == 0 {
                        return Err(Diagnostic::new(
                            DiagStage::Lexer,
                            Some(Span::new(start, pos)),
                            "invalid float literal: expected exponent digits",
                        ));
                    }
                }

                if is_float {
                    tokens.push(Token {
                        kind: TokenKind::Float(float_str),
                        span: Span::new(start, pos),
                    });
                    continue;
                }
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

        // Byte literal: b'a', b'\n', b'\r', b'\t', b'\0', b'\\', b'\'', b'"', b'\xNN'
        if b == b'b' && pos + 1 < bytes.len() && bytes[pos + 1] == b'\'' {
            pos += 2;
            if pos >= bytes.len() {
                return Err(Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, pos)),
                    "unterminated byte literal",
                ));
            }
            if bytes[pos] == b'\'' {
                return Err(Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, pos + 1)),
                    "empty byte literal",
                ));
            }
            let val: u8 = if bytes[pos] == b'\\' {
                pos += 1;
                if pos >= bytes.len() {
                    return Err(Diagnostic::new(
                        DiagStage::Lexer,
                        Some(Span::new(start, pos)),
                        "unterminated byte literal",
                    ));
                }
                let esc = match bytes[pos] {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'0' => b'\0',
                    b'\\' => b'\\',
                    b'\'' => b'\'',
                    b'"' => b'"',
                    b'x' => {
                        if pos + 2 >= bytes.len() {
                            return Err(Diagnostic::new(
                                DiagStage::Lexer,
                                Some(Span::new(pos - 1, bytes.len())),
                                "invalid hex escape in byte literal: expected 2 hex digits",
                            ));
                        }
                        let (Some(hi), Some(lo)) =
                            (hex_nibble(bytes[pos + 1]), hex_nibble(bytes[pos + 2]))
                        else {
                            return Err(Diagnostic::new(
                                DiagStage::Lexer,
                                Some(Span::new(pos - 1, pos + 3)),
                                "invalid hex escape in byte literal: expected 2 hex digits",
                            ));
                        };
                        pos += 2;
                        (hi << 4) | lo
                    }
                    _ => {
                        let ch = source[pos..].chars().next().unwrap();
                        return Err(Diagnostic::new(
                            DiagStage::Lexer,
                            Some(Span::new(pos - 1, pos + ch.len_utf8())),
                            format!("unknown escape sequence '\\{ch}' in byte literal"),
                        ));
                    }
                };
                pos += 1;
                esc
            } else {
                let ch = source[pos..].chars().next().unwrap();
                if !ch.is_ascii() {
                    return Err(Diagnostic::new(
                        DiagStage::Lexer,
                        Some(Span::new(pos, pos + ch.len_utf8())),
                        "non-ASCII character in byte literal",
                    ));
                }
                let byte = bytes[pos];
                if !(0x20..=0x7E).contains(&byte) {
                    return Err(Diagnostic::new(
                        DiagStage::Lexer,
                        Some(Span::new(pos, pos + 1)),
                        format!("unescaped control character 0x{byte:02x} in byte literal"),
                    ));
                }
                pos += 1;
                byte
            };
            if pos >= bytes.len() || bytes[pos] != b'\'' {
                let end = if pos < bytes.len() {
                    pos + source[pos..].chars().next().unwrap().len_utf8()
                } else {
                    pos
                };
                return Err(Diagnostic::new(
                    DiagStage::Lexer,
                    Some(Span::new(start, end)),
                    "unterminated or multi-character byte literal",
                ));
            }
            pos += 1;
            tokens.push(Token {
                kind: TokenKind::Byte(val),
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
                "mod" => TokenKind::Mod,
                "use" => TokenKind::Use,
                "const" => TokenKind::Const,
                "struct" => TokenKind::Struct,
                "enum" => TokenKind::Enum,
                "impl" => TokenKind::Impl,
                "extern" => TokenKind::Extern,
                "let" => TokenKind::Let,
                "mut" => TokenKind::Mut,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "match" => TokenKind::Match,
                "while" => TokenKind::While,
                "for" => TokenKind::For,
                "in" => TokenKind::In,
                "break" => TokenKind::Break,
                "continue" => TokenKind::Continue,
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
                "forall" => TokenKind::Forall,
                _ => TokenKind::Ident(ident.to_string()),
            };
            tokens.push(Token {
                kind,
                span: Span::new(start, pos),
            });
            continue;
        }

        // 3-character operator
        if pos + 2 < bytes.len() && &bytes[pos..pos + 3] == b"==>" {
            pos += 3;
            tokens.push(Token {
                kind: TokenKind::Implies,
                span: Span::new(start, pos),
            });
            continue;
        }

        // 2-character operators
        if pos + 1 < bytes.len() {
            let two = &bytes[pos..pos + 2];
            let kind = match two {
                b"->" => Some(TokenKind::Arrow),
                b"=>" => Some(TokenKind::FatArrow),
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
                b"+=" => Some(TokenKind::PlusEq),
                b"-=" => Some(TokenKind::MinusEq),
                b"*=" => Some(TokenKind::StarEq),
                b"/=" => Some(TokenKind::SlashEq),
                b"%=" => Some(TokenKind::PercentEq),
                b"&=" => Some(TokenKind::AmpEq),
                b"|=" => Some(TokenKind::PipeEq),
                b"^=" => Some(TokenKind::CaretEq),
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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
