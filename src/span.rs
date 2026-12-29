use std::fmt;

use crate::diagnostics::{self, ColorMode};
use crate::lint::Style;

/// A half-open byte range `[start, end)` inside a `SourceFile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

/// See `Span::hidden`.
const HIDDEN: usize = 1 << 62;
const LEN_BITS: usize = 40;

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// The same range, further on.
    pub const fn moved(self, by: usize) -> Self {
        Self::new(self.start + by, self.end + by)
    }

    /// A place for the part number `n` of the code that the checker writes for what is here. It is different from every
    /// place in the program, and starts where that is.
    pub const fn hidden(self, n: usize) -> Self {
        Self { start: self.start, end: HIDDEN + (n << LEN_BITS) + (self.end - self.start) }
    }

    pub const fn is_hidden(self) -> bool {
        self.end >= HIDDEN
    }

    /// The `n` of a place from `hidden`.
    pub const fn hidden_number(self) -> Option<usize> {
        match self.is_hidden() {
            true => Some((self.end - HIDDEN) >> LEN_BITS),
            false => None,
        }
    }

    /// The place to show for this one.
    pub const fn shown(self) -> Self {
        match self.is_hidden() {
            true => Self { start: self.start, end: self.start + (self.end & ((1 << LEN_BITS) - 1)) },
            false => self,
        }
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

    /// Returns 1-based `(line, column)` where `column` counts Unicode scalar values. A position after
    /// the end is at the end, and one inside a character is at the start of that character.
    pub fn line_col(&self, byte_offset: usize) -> (usize, usize) {
        let clamped = self.src.floor_char_boundary(byte_offset);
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

/// A place that a diagnostic points at, with a few words about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// It can be in another file than the diagnostic itself.
    pub span: Span,
    /// Shown next to the marks. When it is empty, there are only marks.
    pub message: String,
    pub style: LabelStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelStyle {
    /// Where the mistake is, marked with `^^^`.
    Primary,
    /// A place that explains the mistake, marked with `---`.
    Secondary,
}

/// A compiler error or warning attached to a source span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    /// Where the mistake is. It always gets marks, with or without a label.
    pub span: Span,
    /// The other places to show, and what to write next to `span`.
    pub labels: Vec<Label>,
    /// Why this is a mistake. In generic code, the last one says which version it is in.
    pub notes: Vec<String>,
    /// What to do about it.
    pub help: Option<String>,
    /// The same as a change of the program: what has to be at each place instead. The changed lines are shown below the help.
    pub change: Vec<(Span, String)>,
    /// A name for this kind of mistake that stays the same when the message changes. It isn't shown.
    pub code: Option<&'static str>,
    /// For a mistake in generic code: the place in ordinary code that uses it with these types. There is
    /// a label there as well.
    pub origin: Option<Span>,
}

// The checker doesn't use all of these yet.
#[allow(dead_code)]
impl Diagnostic {
    /// Calls `f` for every place that this shows.
    pub fn each_place(&mut self, mut f: impl FnMut(&mut Span)) {
        f(&mut self.span);
        self.labels.iter_mut().for_each(|label| f(&mut label.span));
        self.change.iter_mut().for_each(|(span, _)| f(span));
        self.origin.iter_mut().for_each(f);
    }

    pub fn error(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span,
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
            change: Vec::new(),
            code: None,
            origin: None,
        }
    }

    /// Writes something next to the marks of `span`.
    pub fn with_primary_label(self, message: impl Into<String>) -> Self {
        let span = self.span;
        self.with_styled_label(span, message, LabelStyle::Primary)
    }

    /// Shows another place that explains the mistake. Something built in has no place, so its label is
    /// left out.
    pub fn with_label(self, span: Span, message: impl Into<String>) -> Self {
        if span == Span::default() {
            return self;
        }
        self.with_styled_label(span, message, LabelStyle::Secondary)
    }

    /// Shows another place with the same mistake. An editor can underline it like the first one.
    pub fn with_same_mistake(self, span: Span, message: impl Into<String>) -> Self {
        self.with_styled_label(span, message, LabelStyle::Primary)
    }

    fn with_styled_label(mut self, span: Span, message: impl Into<String>, style: LabelStyle) -> Self {
        self.labels.push(Label {
            span,
            message: message.into(),
            style,
        });
        self
    }

    /// Adds a note below the ones that are there already.
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Adds to the help what has to be at `at` instead. A line that is added gets the spaces of the one before it.
    pub fn with_change(mut self, at: Span, text: impl Into<String>) -> Self {
        self.change.push((at, text.into()));
        self
    }

    /// The same, if there is anything to say.
    pub fn with_some_help(mut self, help: Option<impl Into<String>>) -> Self {
        self.help = help.map(Into::into);
        self
    }

    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }

    pub fn with_origin(mut self, origin: Span) -> Self {
        self.origin = Some(origin);
        self
    }

    /// Everything it says: the message, the labels, the notes and the help.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        let labels = self.labels.iter().map(|label| label.message.as_str());
        let remarks = self.notes.iter().chain(&self.help).map(String::as_str);
        std::iter::once(self.message.as_str()).chain(labels).chain(remarks)
    }

    /// True if any of its texts contains `text`.
    pub fn mentions(&self, text: &str) -> bool {
        self.texts().any(|t| t.contains(text))
    }

    /// Renders a readable diagnostic showing file, line, column, source lines, and marks below them.
    pub fn render(&self, file: &SourceFile) -> String {
        self.render_at(file, 0)
    }

    /// The same, in the colours of a terminal.
    pub fn render_with(&self, file: &SourceFile, style: &Style) -> String {
        diagnostics::render(self, &[(file, 0)], style)
    }

    /// Renders it for a file whose first byte is at `start`. Labels in other files are left out:
    /// `Project::render` shows those.
    pub fn render_at(&self, file: &SourceFile, start: usize) -> String {
        diagnostics::render(self, &[(file, start)], &ColorMode::Never.style(false))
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
