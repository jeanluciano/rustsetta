use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct FileId(pub u16);

impl FileId {
    pub const ROOT: Self = Self(0);
}

/// Half-open UTF-8 byte range `[start, end)` within `file_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct SourceSpan {
    pub file_id: FileId,
    pub start: u32,
    pub end: u32,
}

impl SourceSpan {
    pub const fn new(file_id: FileId, start: u32, end: u32) -> Self {
        Self {
            file_id,
            start,
            end,
        }
    }

    pub fn merge(self, other: Self) -> Self {
        debug_assert_eq!(self.file_id, other.file_id);
        Self {
            file_id: self.file_id,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

/// 1-indexed line and UTF-8 character column coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LineColSpan {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub id: FileId,
    pub name: String,
    pub source: String,
    line_starts: Vec<u32>,
}

impl SourceFile {
    pub fn new(id: FileId, name: impl Into<String>, source: impl Into<String>) -> Self {
        let source = source.into();
        let mut line_starts = vec![0];
        for (idx, b) in source.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push((idx + 1) as u32);
            }
        }
        Self {
            id,
            name: name.into(),
            source,
            line_starts,
        }
    }

    /// Converts a byte offset into 1-indexed `(line, utf8_char_col)`.
    pub fn offset_to_line_col(&self, byte_offset: u32) -> (u32, u32) {
        let clamped = (byte_offset as usize).min(self.source.len());
        let line_idx = self
            .line_starts
            .partition_point(|&start| (start as usize) <= clamped)
            .saturating_sub(1);
        let line_start = self.line_starts[line_idx] as usize;
        // Clamp inside UTF-8 char boundary if needed
        let mut safe_end = clamped;
        while safe_end > line_start && !self.source.is_char_boundary(safe_end) {
            safe_end -= 1;
        }
        let col = self.source[line_start..safe_end].chars().count() as u32 + 1;
        ((line_idx + 1) as u32, col)
    }

    pub fn line_text(&self, line_1based: u32) -> Option<&str> {
        if line_1based == 0 {
            return None;
        }
        let idx = (line_1based - 1) as usize;
        let start = *self.line_starts.get(idx)? as usize;
        let end = self
            .line_starts
            .get(idx + 1)
            .map(|&next| (next as usize).saturating_sub(1))
            .unwrap_or(self.source.len());
        let slice = &self.source[start..end];
        Some(slice.strip_suffix('\r').unwrap_or(slice))
    }
}

/// Multi-file registry mapping [`FileId`]s to source buffers for span resolution.
#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn new_with_root(name: impl Into<String>, source: impl Into<String>) -> Self {
        let mut map = Self { files: Vec::new() };
        map.add_file(name, source);
        map
    }

    /// Registers a source buffer and returns its [`FileId`].
    ///
    /// # Panics
    ///
    /// Panics if more than `u16::MAX` (65,535) files have already been registered,
    /// since [`FileId`] is a `u16`. OpenQASM programs with that many includes are
    /// not realistic; the panic documents the bound rather than truncating silently.
    pub fn add_file(&mut self, name: impl Into<String>, source: impl Into<String>) -> FileId {
        let id = FileId(
            u16::try_from(self.files.len())
                .expect("SourceMap supports at most u16::MAX files"),
        );
        self.files.push(SourceFile::new(id, name, source));
        id
    }

    pub fn file(&self, id: FileId) -> Option<&SourceFile> {
        self.files.get(id.0 as usize)
    }

    pub fn resolve_span(&self, span: SourceSpan) -> LineColSpan {
        let Some(file) = self.file(span.file_id) else {
            return LineColSpan {
                line: 1,
                col: 1,
                end_line: 1,
                end_col: 1,
            };
        };
        let (line, col) = file.offset_to_line_col(span.start);
        let (end_line, end_col) = file.offset_to_line_col(span.end.max(span.start));
        LineColSpan {
            line,
            col,
            end_line,
            end_col,
        }
    }
}
