use std::fmt;

/// A half-open byte range `[start, end)` inside a `SourceFile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// The same range, further on.
    pub const fn moved(self, by: usize) -> Self {
        Self::new(self.start + by, self.end + by)
    }

    #[allow(dead_code)]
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

/// Source text paired with a precomputed line-start table for fast line/column lookups.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub name: String,
    pub src: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, src: impl Into<String>) -> Self {
        let name = name.into();
        let src = src.into();
        let mut line_starts = vec![0];
        for (i, b) in src.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self {
            name,
            src,
            line_starts,
        }
    }

    /// Returns 1-based `(line, column)` where `column` counts Unicode scalar values.
    pub fn line_col(&self, byte_offset: usize) -> (usize, usize) {
        let clamped = byte_offset.min(self.src.len());
        let line_idx = match self.line_starts.binary_search(&clamped) {
            Ok(idx) => idx,
            Err(next) => next.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let col = self.src[line_start..clamped].chars().count() + 1;
        (line_idx + 1, col)
    }

    /// `src/main.kr:3:5`.
    pub fn place(&self, byte_offset: usize) -> String {
        let (line, col) = self.line_col(byte_offset);
        format!("{}:{line}:{col}", self.name)
    }

    /// Returns the text of a 1-based line without its trailing newline (`\n` or `\r\n`).
    pub fn line_text(&self, line_1based: usize) -> &str {
        if line_1based == 0 || line_1based > self.line_starts.len() {
            return "";
        }
        let start = self.line_starts[line_1based - 1];
        let end = if line_1based < self.line_starts.len() {
            self.line_starts[line_1based]
        } else {
            self.src.len()
        };
        let slice = &self.src[start..end];
        slice
            .strip_suffix("\r\n")
            .or_else(|| slice.strip_suffix('\n'))
            .unwrap_or(slice)
    }

    #[allow(dead_code)]
    pub fn slice(&self, span: Span) -> &str {
        let start = span.start.min(self.src.len());
        let end = span.end.min(self.src.len()).max(start);
        &self.src[start..end]
    }
}

/// A compiler error or warning attached to a source span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
    pub note: Option<String>,
    /// For a mistake in generic code: the place in ordinary code that uses it with these types.
    pub origin: Option<Span>,
}

impl Diagnostic {
    pub fn error(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span,
            note: None,
            origin: None,
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn with_origin(mut self, origin: Span) -> Self {
        self.origin = Some(origin);
        self
    }

    /// Renders a readable diagnostic showing file, line, column, source line, and caret underline.
    pub fn render(&self, file: &SourceFile) -> String {
        self.render_at(file, 0, self.origin.map(|origin| file.place(origin.start)))
    }

    /// Renders it for a file whose first byte is at `start`. `origin` is already written out, because
    /// it can be in another file.
    pub fn render_at(&self, file: &SourceFile, start: usize, origin: Option<String>) -> String {
        let span = Span::new(self.span.start - start, self.span.end - start);
        let (line, col) = file.line_col(span.start);
        let line_str = file.line_text(line);
        let line_num = line.to_string();
        let pad = " ".repeat(line_num.len());

        // Highlight width on the starting line (at least 1 caret).
        let (end_line, end_col) = file.line_col(span.end);
        let underline_len = if end_line == line && end_col > col {
            end_col - col
        } else {
            let remaining = line_str.chars().count().saturating_sub(col - 1);
            remaining.max(1)
        };

        let mut out = String::new();
        out.push_str(&format!("error: {}\n", self.message));
        out.push_str(&format!("{}--> {}:{}:{}\n", pad, file.name, line, col));
        out.push_str(&format!("{} |\n", pad));
        out.push_str(&format!("{} | {}\n", line_num, line_str));
        out.push_str(&format!(
            "{} | {}{}",
            pad,
            " ".repeat(col - 1),
            "^".repeat(underline_len)
        ));
        if let Some(note) = &self.note {
            out.push_str(&format!("\n{} = note: {}", pad, note));
            if let Some(origin) = origin {
                out.push_str(&format!(", because of {origin}"));
            }
        }
        out
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_col_and_render_with_unicode() {
        let src = "let ch = '🦀'\nlet bad = @\n";
        let file = SourceFile::new("test.kr", src);

        // `'🦀'` starts at byte 9, ends at byte 15 (4-byte emoji + 2 quotes).
        assert_eq!(file.line_col(0), (1, 1));
        assert_eq!(file.line_col(9), (1, 10));
        assert_eq!(file.line_col(14), (1, 12)); // closing quote is col 12 in Unicode chars

        let at_pos = src.find('@').unwrap();
        assert_eq!(file.line_col(at_pos), (2, 11));

        let diag = Diagnostic::error("unexpected character `@`", Span::new(at_pos, at_pos + 1))
            .with_note("remove this symbol");
        assert_eq!(file.slice(Span::new(0, 3)), "let");
        assert_eq!(Span::new(0, 3).merge(Span::new(4, 6)), Span::new(0, 6));
        let rendered = diag.render(&file);
        assert!(rendered.contains("error: unexpected character `@`"));
        assert!(rendered.contains("--> test.kr:2:11"));
        assert!(rendered.contains("2 | let bad = @"));
        assert!(rendered.contains("          ^"));
        assert!(rendered.contains("= note: remove this symbol"));
    }
}
