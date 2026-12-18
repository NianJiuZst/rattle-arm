use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn merge(self, other: Span) -> Span {
        let start = if self.start < other.start {
            self.start
        } else {
            other.start
        };
        let end = if self.end > other.end {
            self.end
        } else {
            other.end
        };
        Span { start, end }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagStage {
    Lexer,
    Parser,
    TypeCheck,
    Verifier,
    Codegen,
    Linker,
}

impl fmt::Display for DiagStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiagStage::Lexer => write!(f, "lex"),
            DiagStage::Parser => write!(f, "parse"),
            DiagStage::TypeCheck => write!(f, "typeck"),
            DiagStage::Verifier => write!(f, "verify"),
            DiagStage::Codegen => write!(f, "codegen"),
            DiagStage::Linker => write!(f, "link"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub stage: DiagStage,
    pub span: Option<Span>,
    pub message: String,
    pub notes: Vec<String>,
}

impl Diagnostic {
    pub fn new(stage: DiagStage, span: Option<Span>, message: impl Into<String>) -> Self {
        Self {
            stage,
            span,
            message: message.into(),
            notes: Vec::new(),
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn render(&self, filename: &str, source: &str) -> String {
        let mut out = String::new();
        if let Some(span) = self.span {
            let (line, col, line_text) = line_col(source, span.start);
            out.push_str(&format!(
                "error[{}]: {}\n  --> {}:{}:{}\n",
                self.stage, self.message, filename, line, col
            ));
            let gutter = format!("{line}");
            let pad = " ".repeat(gutter.len());
            out.push_str(&format!("{pad} |\n"));
            out.push_str(&format!("{gutter} | {line_text}\n"));
            let caret_len = span
                .end
                .saturating_sub(span.start)
                .max(1)
                .min(line_text.len().saturating_sub(col.saturating_sub(1)).max(1));
            let caret_pad = " ".repeat(col.saturating_sub(1));
            let carets = "^".repeat(caret_len);
            out.push_str(&format!("{pad} | {caret_pad}{carets}\n"));
        } else {
            out.push_str(&format!("error[{}]: {}\n", self.stage, self.message));
        }
        for note in &self.notes {
            out.push_str(&format!("  = note: {note}\n"));
        }
        out
    }
}

pub fn line_col(source: &str, byte_offset: usize) -> (usize, usize, &str) {
    let clamped = byte_offset.min(source.len());
    let mut line = 1usize;
    let mut line_start = 0usize;
    for (idx, b) in source.as_bytes().iter().enumerate() {
        if idx >= clamped {
            break;
        }
        if *b == b'\n' {
            line += 1;
            line_start = idx + 1;
        }
    }
    let line_end = source[line_start..]
        .find('\n')
        .map(|rel| line_start + rel)
        .unwrap_or(source.len());
    let line_text = source[line_start..line_end].trim_end_matches('\r');
    let col = clamped.saturating_sub(line_start) + 1;
    (line, col, line_text)
}
