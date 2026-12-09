use rustsetta_syntax::{LineColSpan, SourceMap, SourceSpan};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Severity {
    Error,
    Warning,
    Hint,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Hint => "hint",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warning => "WARNING",
            Self::Hint => "HINT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("{severity:?}[{code}] (line {}, col {}): {message}", location.line, location.col)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    pub span: SourceSpan,
    pub location: LineColSpan,
    pub hint: Option<String>,
}

impl Diagnostic {
    /// Builds a diagnostic of the given `severity`.
    pub fn new(
        severity: Severity,
        code: &'static str,
        message: impl Into<String>,
        span: SourceSpan,
        source_map: &SourceMap,
        hint: Option<String>,
    ) -> Self {
        Self {
            code: code.to_string(),
            severity,
            message: message.into(),
            span,
            location: source_map.resolve_span(span),
            hint,
        }
    }

    /// Builds an error-severity diagnostic.
    pub fn error(
        code: &'static str,
        message: impl Into<String>,
        span: SourceSpan,
        source_map: &SourceMap,
        hint: Option<String>,
    ) -> Self {
        Self::new(Severity::Error, code, message, span, source_map, hint)
    }

    /// Builds a warning-severity diagnostic.
    pub fn warning(
        code: &'static str,
        message: impl Into<String>,
        span: SourceSpan,
        source_map: &SourceMap,
        hint: Option<String>,
    ) -> Self {
        Self::new(Severity::Warning, code, message, span, source_map, hint)
    }

    /// Builds a hint-severity diagnostic.
    pub fn hint_diag(
        code: &'static str,
        message: impl Into<String>,
        span: SourceSpan,
        source_map: &SourceMap,
        hint: Option<String>,
    ) -> Self {
        Self::new(Severity::Hint, code, message, span, source_map, hint)
    }

    pub fn render(&self, source_map: &SourceMap) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{}[{}] (line {}, col {}): {}",
            self.severity.label(),
            self.code,
            self.location.line,
            self.location.col,
            self.message
        );

        if let Some(file) = source_map.file(self.span.file_id) {
            if let Some(line_text) = file.line_text(self.location.line) {
                let line_str = self.location.line.to_string();
                let gutter_pad = " ".repeat(line_str.len());
                let _ = writeln!(out, "  {line_str} | {line_text}");
                let col_idx = self.location.col.saturating_sub(1) as usize;
                let caret_len = if self.location.end_line == self.location.line
                    && self.location.end_col > self.location.col
                {
                    (self.location.end_col - self.location.col) as usize
                } else {
                    line_text.chars().count().saturating_sub(col_idx).max(1)
                };
                let _ = writeln!(
                    out,
                    "  {gutter_pad} | {}{}",
                    " ".repeat(col_idx),
                    "^".repeat(caret_len)
                );
            }
        }

        if let Some(help) = &self.hint {
            let _ = writeln!(out, "  help: {help}");
        }
        out
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LintReport {
    pub diagnostics: Vec<Diagnostic>,
    pub rendered: String,
}

impl LintReport {
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    pub fn has_warnings(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Warning)
    }
}
