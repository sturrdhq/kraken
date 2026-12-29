//! How mistakes look in a terminal, and which name somebody probably meant.
//!
//! Everything here gives the same text for the same input, so tests can compare whole messages.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

use crate::json::Json;
use crate::lint::{Severity, Style};
use crate::modules::Project;
use crate::span::{Diagnostic, Label, LabelStyle, SourceFile, Span};

// --- colours ---

/// When to use colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// Only in a terminal, and not when `NO_COLOR` or `CLICOLOR=0` is set.
    Auto,
    #[allow(dead_code)]
    Always,
    Never,
}

impl ColorMode {
    /// The colours for one output, such as stderr. `is_terminal` says whether that is a terminal.
    pub fn style(self, is_terminal: bool) -> Style {
        Style {
            color: self.has_color(is_terminal, |name| env::var_os(name)),
        }
    }

    fn has_color(self, is_terminal: bool, var: impl Fn(&str) -> Option<OsString>) -> bool {
        match self {
            ColorMode::Always => true,
            ColorMode::Never => false,
            ColorMode::Auto => {
                // An empty `NO_COLOR` doesn't count: https://no-color.org
                is_terminal
                    && var("NO_COLOR").is_none_or(|value| value.is_empty())
                    && var("CLICOLOR").is_none_or(|value| value != "0")
            }
        }
    }
}

// --- layout ---

/// The columns that a tab takes up. Tabs are written as spaces, because their width in a terminal
/// depends on where they are, and then the marks wouldn't line up.
const TAB: usize = 4;

/// The marks below one line of a file.
struct Mark<'a> {
    /// The columns on the screen, from 0. `to` isn't included, and is always more than `from`.
    from: usize,
    to: usize,
    style: LabelStyle,
    text: &'a str,
}

/// One file of a diagnostic.
struct Section<'a> {
    file: &'a SourceFile,
    /// The line and column to name above it: the main place, or else the first place in the file.
    place: (usize, usize),
    /// The marks of each line that has any.
    lines: BTreeMap<usize, Vec<Mark<'a>>>,
}

/// Writes a diagnostic out. `files` holds each file with the position of its first byte, in the order
/// of those positions.
///
/// A label that isn't in any of the files is left out.
pub fn render(diagnostic: &Diagnostic, files: &[(&SourceFile, usize)], style: &Style) -> String {
    let main = Label {
        span: diagnostic.span,
        message: String::new(),
        style: LabelStyle::Primary,
    };
    let main_file = file_before(files, main.span.start);
    let mut sections: BTreeMap<usize, Section> = BTreeMap::new();
    for label in std::iter::once(&main).chain(&diagnostic.labels) {
        let at = label.span.start;
        // The main place is always shown, even if its position is wrong.
        let Some(i) = file_at(files, at).or((at == main.span.start).then_some(main_file)) else {
            continue;
        };
        let (file, start) = files[i];
        let span = Span::new(at.saturating_sub(start), label.span.end.saturating_sub(start));
        let (line, column) = file.line_col(span.start);
        let section = sections.entry(i).or_insert_with(|| Section {
            file,
            place: (line, column),
            lines: BTreeMap::new(),
        });
        // The main place was added first, so it stays the one that is named.
        if i != main_file {
            section.place = section.place.min((line, column));
        }
        let (from, to) = columns(file, span);
        section.lines.entry(line).or_default().push(Mark {
            from,
            to,
            // One place only has one kind of marks.
            style: if label.span == main.span { LabelStyle::Primary } else { label.style },
            text: &label.message,
        });
    }

    let last_line = sections.values().filter_map(|section| section.lines.keys().next_back()).max();
    let pad = " ".repeat(last_line.map_or(1, |line| line.to_string().len()));
    let mut out = vec![format!(
        "{}{}",
        style.error("error"),
        style.bold(&format!(": {}", diagnostic.message))
    )];
    if let Some(section) = sections.remove(&main_file) {
        write_section(&mut out, &section, "-->", &pad, style);
    }
    for section in sections.values() {
        out.push(format!("{pad} {}", style.quiet("|")));
        write_section(&mut out, section, ":::", &pad, style);
    }
    out.extend(diagnostic.notes.iter().map(|note| remark("note", note, &pad, style)));
    if let Some(help) = &diagnostic.help {
        out.push(remark("help", help, &pad, style));
    }
    out.join("\n")
}

/// The last file that doesn't start after a position. The position can still be after its end.
fn file_before(files: &[(&SourceFile, usize)], at: usize) -> usize {
    files.partition_point(|(_, start)| *start <= at).saturating_sub(1)
}

/// The file that a position is in.
fn file_at(files: &[(&SourceFile, usize)], at: usize) -> Option<usize> {
    let i = file_before(files, at);
    let (file, start) = files.get(i)?;
    (*start <= at && at <= start + file.src.len()).then_some(i)
}

/// The columns on the screen that a span takes up on its first line, at least one.
fn columns(file: &SourceFile, span: Span) -> (usize, usize) {
    let (line, column) = file.line_col(span.start);
    let (end_line, end_column) = file.line_col(span.end.max(span.start));
    let text = file.line_text(line);
    let until = |column: usize| text.chars().take(column - 1).map(width).sum::<usize>();
    let from = until(column);
    let to = if end_line == line {
        until(end_column)
    } else {
        text.trim_end().chars().map(width).sum()
    };
    (from, to.max(from + 1))
}

fn write_section(out: &mut Vec<String>, section: &Section, arrow: &str, pad: &str, style: &Style) {
    let bar = style.quiet("|");
    let (line, column) = section.place;
    let place = format!("{}:{line}:{column}", section.file.name);
    out.push(format!("{pad}{} {}", style.quiet(arrow), style.quiet(&place)));
    out.push(format!("{pad} {bar}"));

    let source = |line: usize| {
        let number = style.quiet(&format!("{line:>width$}", width = pad.len()));
        let text: String = section.file.line_text(line).chars().map(shown).collect();
        format!("{number} {bar} {text}").trim_end().to_string()
    };
    let mut before: Option<usize> = None;
    for (&line, marks) in &section.lines {
        match before.map(|before| line - before) {
            // Three dots would take up as much room as the line they stand for.
            Some(2) => out.push(source(line - 1)),
            Some(3..) => out.push(style.quiet("...")),
            _ => {}
        }
        out.push(source(line));
        for row in rows(marks) {
            out.push(format!("{pad} {bar} {}", row.paint(style)));
        }
        before = Some(line);
    }
}

/// What goes below a line: its marks, and what is written about them.
///
/// ```text
/// swap(names, names)
///      -----  ^^^^^ the last text is next to its marks
///      |
///      the others are below
/// ```
fn rows(marks: &[Mark]) -> Vec<Row> {
    let mut first = Row::default();
    // Short marks go on top of long ones, and `^` on top of `-`, so that all of them can be seen.
    let mut by_length: Vec<&Mark> = marks.iter().collect();
    by_length.sort_by_key(|mark| (std::cmp::Reverse(mark.to - mark.from), mark.style == LabelStyle::Primary));
    for mark in by_length {
        let sign = match mark.style {
            LabelStyle::Primary => '^',
            LabelStyle::Secondary => '-',
        };
        (mark.from..mark.to).for_each(|column| first.put(column, sign, mark.style));
    }

    // From right to left. With two marks that start together, the shorter one is first.
    let mut with_text: Vec<&Mark> = marks.iter().filter(|mark| !mark.text.is_empty()).collect();
    with_text.sort_by_key(|mark| (std::cmp::Reverse(mark.from), mark.to));
    // A text fits next to its marks if nothing else is there and no other marks touch them.
    let is_free = |mark: &Mark| {
        let is_apart = |other: &Mark| {
            let is_same = (other.from, other.to) == (mark.from, mark.to);
            other.to <= mark.from || (is_same && (other.text.is_empty() || std::ptr::eq(other, mark)))
        };
        !mark.text.contains('\n') && marks.iter().all(is_apart)
    };
    let below = match with_text.first() {
        Some(mark) if is_free(mark) => {
            first.write(mark.to + 1, mark.text, mark.style);
            &with_text[1..]
        }
        _ => &with_text[..],
    };

    let mut rows = vec![first];
    let bars = |left: &[&Mark]| {
        let mut row = Row::default();
        left.iter().for_each(|mark| row.put(mark.from, '|', mark.style));
        row
    };
    if !below.is_empty() {
        rows.push(bars(below));
    }
    for (i, mark) in below.iter().enumerate() {
        let left = &below[i + 1..];
        let left = &left[left.partition_point(|other| other.from == mark.from)..];
        for text in mark.text.lines() {
            let mut row = bars(left);
            row.write(mark.from, text, mark.style);
            rows.push(row);
        }
    }
    rows
}

/// A line of marks and text, where each character knows its colour.
#[derive(Default)]
struct Row {
    cells: Vec<(char, Option<LabelStyle>)>,
}

impl Row {
    fn put(&mut self, column: usize, c: char, style: LabelStyle) {
        if self.cells.len() <= column {
            self.cells.resize(column + 1, (' ', None));
        }
        self.cells[column] = (c, Some(style));
    }

    /// Adds a text at the end of the row, starting at a column.
    fn write(&mut self, column: usize, text: &str, style: LabelStyle) {
        self.cells.resize(column, (' ', None));
        self.cells.extend(text.chars().map(|c| (c, Some(style))));
    }

    fn paint(&self, style: &Style) -> String {
        let runs = self.cells.chunk_by(|(_, a), (_, b)| a == b);
        runs.map(|run| {
            let text: String = run.iter().map(|(c, _)| c).collect();
            match run[0].1 {
                Some(LabelStyle::Primary) => style.error(&text),
                Some(LabelStyle::Secondary) => style.quiet(&text),
                None => text,
            }
        })
        .collect()
    }
}

/// A line such as ` = note: ...`. When the text has several lines, they start below each other.
/// Shows the lines that `change` makes below the help, so that they can be copied. After this, the change itself has the
/// spaces that an editor needs in front of new lines.
pub fn show_change(diagnostic: &mut Diagnostic, files: &[(&SourceFile, usize)]) {
    diagnostic.change.sort_by_key(|(span, _)| (span.start, span.end));
    let (Some((first, _)), Some((last, _))) = (diagnostic.change.first(), diagnostic.change.last()) else { return };
    let Some((file, start)) = file_at(files, first.start).map(|i| files[i]) else { return };
    let src = file.src.as_str();
    let (first, last) = (first.start - start, (last.end - start).min(src.len()));
    let from = src[..first].rfind('\n').map_or(0, |at| at + 1);
    let to = src[last..].find('\n').map_or(src.len(), |at| last + at);
    let (mut text, mut at) = (String::new(), from);
    // The first and the last line of each place that gets more than other spaces.
    let mut places = Vec::new();
    for (span, new) in &mut diagnostic.change {
        let line = src[..span.start - start].rfind('\n').map_or(0, |at| at + 1);
        let spaces: String = src[line..].chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
        // A block on one line stays on one line.
        if let Some(step) = new.strip_prefix('\n').filter(|_| !src[span.end - start..].starts_with(['\n', '\r'])) {
            *new = format!("; {step}");
        }
        *new = new.replace('\n', &format!("\n{spaces}"));
        text.push_str(&src[at..span.start - start]);
        // `return(*x)` becomes `return x`. Two texts that become one get nothing between them.
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let old = &src[span.start - start..span.end - start];
        if new.is_empty() && !old.is_empty() && !old.contains('"') && text.ends_with(is_word) && src[span.end - start..].starts_with(is_word) {
            new.push(' ');
        }
        let begins = text.matches('\n').count();
        text.push_str(new);
        if !new.trim().is_empty() || !old.trim().is_empty() {
            places.push((begins, text.matches('\n').count()));
        }
        at = span.end - start;
    }
    text.push_str(&src[at..to]);
    let lines: Vec<String> = text.lines().map(|line| line.trim_end().chars().map(shown).collect()).collect();
    let width = |line: &String| line.len() - line.trim_start().len();
    let outer = lines.iter().filter(|line| !line.is_empty()).map(width).min().unwrap_or(0);
    let lines = if lines.len() > MOST_CHANGED { without_the_rest(lines, &places) } else { lines };
    let Some(help) = diagnostic.help.as_mut().filter(|_| lines.len() <= MOST_CHANGED) else { return };
    help.push(':');
    for line in &lines {
        help.push_str(&format!("\n    {}", line.get(outer..).unwrap_or_default()));
    }
}

/// A change of more lines than this is not shown.
const MOST_CHANGED: usize = 6;

/// Writes `...` for each group of lines that only move, or stay as they are. `places` has the others.
fn without_the_rest(lines: Vec<String>, places: &[(usize, usize)]) -> Vec<String> {
    let mut short: Vec<String> = Vec::new();
    let mut is_in_rest = false;
    for (i, line) in lines.into_iter().enumerate() {
        let is_new = places.iter().any(|(first, last)| (*first..=*last).contains(&i));
        if is_new {
            short.push(line);
        } else if !is_in_rest {
            short.push(format!("{}...", &line[..line.len() - line.trim_start().len()]));
        }
        is_in_rest = !is_new;
    }
    short
}

fn remark(word: &str, text: &str, pad: &str, style: &Style) -> String {
    let indent = " ".repeat(pad.len() + " = : ".len() + word.len());
    let mut lines = text.split('\n');
    let mut out = format!(
        "{pad} {} {}: {}",
        style.quiet("="),
        style.bold(word),
        lines.next().unwrap_or_default()
    );
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&indent);
            out.push_str(line);
        }
    }
    out
}

/// A character of the source the way it is written out. One that could move the cursor, change the
/// colours or turn the text around is replaced.
pub fn shown(c: char) -> String {
    match c {
        '\t' => " ".repeat(TAB),
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => char::REPLACEMENT_CHARACTER.to_string(),
        c if c.is_control() => char::REPLACEMENT_CHARACTER.to_string(),
        c => c.to_string(),
    }
}

/// The columns that a character takes up in a terminal: none for an accent that joins the letter
/// before it, and two for most emoji and for Chinese, Japanese and Korean.
fn width(c: char) -> usize {
    match c as u32 {
        0x09 => TAB,
        0x0300..=0x036f
        | 0x1ab0..=0x1aff
        | 0x1dc0..=0x1dff
        | 0x200b..=0x200f
        | 0x20d0..=0x20ff
        | 0xfe00..=0xfe0f
        | 0xfe20..=0xfe2f => 0,
        0x1100..=0x115f
        | 0x231a..=0x231b
        | 0x23e9..=0x23ec
        | 0x23f0
        | 0x23f3
        | 0x25fd..=0x25fe
        | 0x2614..=0x2615
        | 0x2648..=0x2653
        | 0x267f
        | 0x2693
        | 0x26a1
        | 0x26aa..=0x26ab
        | 0x26bd..=0x26be
        | 0x26c4..=0x26c5
        | 0x26ce
        | 0x26d4
        | 0x26ea
        | 0x26f2..=0x26f3
        | 0x26f5
        | 0x26fa
        | 0x26fd
        | 0x2705
        | 0x270a..=0x270b
        | 0x2728
        | 0x274c
        | 0x274e
        | 0x2753..=0x2755
        | 0x2757
        | 0x2795..=0x2797
        | 0x27b0
        | 0x27bf
        | 0x2b1b..=0x2b1c
        | 0x2b50
        | 0x2b55
        | 0x2e80..=0x303e
        | 0x3041..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1f64f
        | 0x1f680..=0x1f6ff
        | 0x1f900..=0x1f9ff
        | 0x1fa70..=0x1faff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

// --- for other programs ---

/// How mistakes are printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorFormat {
    /// For somebody who reads them.
    Human,
    /// One JSON array on stdout, for editors and other tools.
    Json,
}

impl ErrorFormat {
    pub fn parse(text: &str) -> Result<ErrorFormat, String> {
        match text {
            "human" => Ok(ErrorFormat::Human),
            "json" => Ok(ErrorFormat::Json),
            other => Err(format!("invalid error format `{other}` (expected `human` or `json`)")),
        }
    }
}

/// The same facts as in `render`, as JSON. `rule` is the name of the lint rule, for a warning.
///
/// Lines and columns start at 1, and a column counts characters. The end is the first column that isn't part
/// of the place any more. A label that isn't in any of the files is left out.
pub fn to_json(diagnostic: &Diagnostic, severity: Severity, rule: Option<&str>, project: &Project) -> Json {
    let files: Vec<_> = project.files.iter().map(|file| (&file.source, file.start)).collect();
    let place = |i: usize, span: Span| {
        let (file, start) = files[i];
        let (line, column) = file.line_col(span.start.saturating_sub(start));
        let (end_line, end_column) = file.line_col(span.end.max(span.start).saturating_sub(start));
        let numbers = [line, column, end_line, end_column].map(Json::from);
        with_place(file.name.as_str().into(), numbers)
    };
    let label = |label: &Label| {
        let mut entries = place(file_at(&files, label.span.start)?, label.span);
        // One place only has one kind of marks.
        let is_primary = label.style == LabelStyle::Primary || label.span == diagnostic.span;
        entries.push(("message", label.message.as_str().into()));
        entries.push(("primary", is_primary.into()));
        Some(object(entries))
    };
    let labels: Vec<Json> = diagnostic.labels.iter().filter_map(label).collect();
    let main_file = file_before(&files, diagnostic.span.start);
    let mut entries = vec![
        ("severity", severity_name(severity).into()),
        ("message", diagnostic.message.as_str().into()),
    ];
    entries.extend(place(main_file, diagnostic.span));
    entries.push(("labels", labels.into()));
    entries.push(("notes", diagnostic.notes.iter().map(|note| note.as_str().into()).collect::<Vec<_>>().into()));
    entries.push(("help", diagnostic.help.as_deref().map_or(Json::Null, Json::from)));
    entries.push(("rule", rule.map_or(Json::Null, Json::from)));
    entries.push(("code", diagnostic.code.map_or(Json::Null, Json::from)));
    object(entries)
}

/// An error that has no place in the code, such as a file that can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The name of this kind of error, which stays the same when the text changes.
    code: Option<&'static str>,
    file: Option<String>,
    pub message: String,
    pub help: Option<String>,
    /// How to call the command, if that was the mistake.
    usage: Option<&'static str>,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code: Some(code), file: None, message: message.into(), help: None, usage: None }
    }

    /// A source file or a project file that can't be read.
    pub fn unreadable(path: &str, err: &io::Error) -> Self {
        Self::new("unreadable-file", format!("could not read `{path}`: {}", why_unreadable(err))).in_file(path)
    }

    /// Names the file that this is about, for the JSON output.
    pub fn in_file(mut self, file: &str) -> Self {
        self.file = Some(file.to_string());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn with_usage(mut self, usage: &'static str) -> Self {
        self.usage = Some(usage);
        self
    }

    /// The text for the terminal, which ends with a new line.
    pub fn render(&self) -> String {
        let mut text = format!("error: {}\n", self.message);
        if let Some(help) = &self.help {
            text.push_str(&format!("help: {help}\n"));
        }
        if let Some(usage) = self.usage {
            text.push_str(&format!("{usage}\n"));
        }
        text
    }

    /// The same keys as in `to_json`, and `null` for the place.
    pub fn to_json(&self) -> Json {
        let mut entries = vec![
            ("severity", severity_name(Severity::Error).into()),
            ("message", self.message.as_str().into()),
        ];
        let nowhere = [Json::Null, Json::Null, Json::Null, Json::Null];
        entries.extend(with_place(self.file.as_deref().map_or(Json::Null, Json::from), nowhere));
        entries.push(("labels", Vec::new().into()));
        entries.push(("notes", Vec::new().into()));
        entries.push(("help", self.help.as_deref().map_or(Json::Null, Json::from)));
        entries.push(("rule", Json::Null));
        entries.push(("code", self.code.map_or(Json::Null, Json::from)));
        object(entries)
    }
}

/// Why a file can't be read, in plain words.
pub fn why_unreadable(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound => "file does not exist".to_string(),
        io::ErrorKind::IsADirectory => "it is a folder, not a file".to_string(),
        io::ErrorKind::InvalidData => "file is not valid UTF-8 text".to_string(),
        _ => why(err),
    }
}

/// What the system says about an error, without its number for it.
pub fn why(err: &io::Error) -> String {
    if err.kind() == io::ErrorKind::PermissionDenied {
        return "permission denied".to_string();
    }
    let text = err.to_string();
    match text.rsplit_once(" (os error ") {
        Some((text, _)) => text.to_string(),
        None => text,
    }
}

/// Nobody but the system stops clang with signal 9.
pub const NO_MEMORY: &str = "most likely because there was not enough memory";

/// The start of the same where programs have a limit, as with `ulimit` and in the playground of the website.
pub const AT_LIMIT: &str = "most likely because it reached the limit for";

/// Who stops a program of the user with signal 9.
pub const WHO_KILLS: &str = "the system does that if there is not enough memory, and so does `kill -9`";

/// How a program ended that a signal stopped, such as "stopped by signal 11 (SIGSEGV)". It can't say that itself.
pub fn how_stopped(status: ExitStatus) -> Option<String> {
    let name = ExitStatus::from_raw(status.signal()?).to_string();
    Some(format!("stopped by {}", name.replacen("signal: ", "signal ", 1)))
}

fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    }
}

fn with_place(file: Json, numbers: [Json; 4]) -> Vec<(&'static str, Json)> {
    let names = ["line", "column", "end_line", "end_column"];
    std::iter::once(("file", file)).chain(names.into_iter().zip(numbers)).collect()
}

fn object(entries: Vec<(&str, Json)>) -> Json {
    Json::Obj(entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

// --- names ---

/// Finds the name that somebody probably meant, such as `length` for `lenght`.
///
/// Upper and lower case and `_` don't count as differences, so `userName` leads to `user_name`. Short
/// names have to be closer than long ones, because most short names look alike. The order of the
/// candidates makes no difference, so they can come from a `HashMap`.
pub fn suggest_similar<'a>(query: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let exact: Vec<char> = query.chars().collect();
    let wanted = folded(query);
    let close = candidates.into_iter().filter(|name| *name != query).filter_map(|name| {
        let other = folded(name);
        let most = match wanted.len().min(other.len()) {
            0..=1 => return None,
            2 => 0,
            3..=5 => 1,
            6..=8 => 2,
            _ => 3,
        };
        if wanted.len().abs_diff(other.len()) > most {
            return None;
        }
        let edits = edits(&wanted, &other);
        // Of two names that are equally close, the one that is written more like the query is better.
        (edits <= most).then(|| (edits, self::edits(&exact, &name.chars().collect::<Vec<_>>()), name))
    });
    close.min().map(|(_, _, name)| name.to_string())
}

/// The letters of a name without the differences that don't count.
fn folded(name: &str) -> Vec<char> {
    name.chars().filter(|c| *c != '_').flat_map(char::to_lowercase).collect()
}

/// How many letters have to be added, left out, replaced or swapped with the next one to turn one name
/// into the other. This is the Damerau-Levenshtein distance where no letter is changed twice.
fn edits(a: &[char], b: &[char]) -> usize {
    // `row[j]` is the distance between the letters of `a` so far and the first `j` of `b`.
    let mut before_last = vec![0; b.len() + 1];
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let replaced = last[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            row[j] = replaced.min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before_last[j - 2] + 1);
            }
        }
        before_last = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules;

    const SOURCE: &str = "fn main() {\n    let a = make()\n    let b = a\n    pair(a, b)\n    first()\n    second()\n    third()\n    show(a)\n}\n";

    /// The `n`th place where a text is, from 0.
    fn nth(src: &str, text: &str, n: usize) -> Span {
        let (start, _) = src.match_indices(text).nth(n).expect("the text is there");
        Span::new(start, start + text.len())
    }

    /// A diagnostic for one place, with labels for others.
    fn at(src: &str, main: (&str, usize), labels: &[(&str, usize, &str)]) -> Diagnostic {
        let diagnostic = Diagnostic::error("headline", nth(src, main.0, main.1));
        labels.iter().fold(diagnostic, |d, (text, n, label)| d.with_label(nth(src, text, *n), *label))
    }

    fn plain(src: &str, diagnostic: &Diagnostic) -> String {
        diagnostic.render(&SourceFile::new("main.kr", src))
    }

    fn colored(src: &str, diagnostic: &Diagnostic) -> String {
        diagnostic.render_with(&SourceFile::new("main.kr", src), &ColorMode::Always.style(false))
    }

    /// Compares a text with one that is written on several lines, where `~` stands for an empty line.
    #[track_caller]
    fn is(found: &str, expected: &[&str]) {
        assert_eq!(found, expected.join("\n"), "\n{found}\n");
    }

    fn without_colors(text: &str) -> String {
        let mut parts = text.split("\x1b[");
        let first = parts.next().unwrap_or_default().to_string();
        parts.fold(first, |out, part| out + part.split_once('m').expect("a colour ends with `m`").1)
    }

    #[test]
    fn one_place() {
        let bare = at(SOURCE, ("a, b", 0), &[]);
        is(
            &plain(SOURCE, &bare),
            &[
                "error: headline",
                " --> main.kr:4:10",
                "  |",
                "4 |     pair(a, b)",
                "  |          ^^^^",
            ],
        );
        let full = bare.with_primary_label("label").with_help("help").with_note("note").with_code("some-code");
        is(
            &plain(SOURCE, &full),
            &[
                "error: headline",
                " --> main.kr:4:10",
                "  |",
                "4 |     pair(a, b)",
                "  |          ^^^^ label",
                "  = note: note",
                "  = help: help",
            ],
        );
        assert_eq!(full.code, Some("some-code"));
    }

    #[test]
    fn notes_and_help_with_several_lines() {
        let diagnostic = at(SOURCE, ("make", 0), &[])
            .with_note("zero")
            .with_note("one\ntwo")
            .with_help("three\n\n    four");
        is(
            &plain(SOURCE, &diagnostic),
            &[
                "error: headline",
                " --> main.kr:2:13",
                "  |",
                "2 |     let a = make()",
                "  |             ^^^^",
                "  = note: zero",
                "  = note: one",
                "          two",
                "  = help: three",
                "",
                "              four",
            ],
        );
    }

    #[test]
    fn lines_next_to_each_other_and_far_apart() {
        // The order of the lines is the one in the file, whichever label was added first.
        let labels = [("show", 0, "last"), ("make", 0, "first")];
        is(
            &plain(SOURCE, &at(SOURCE, ("let b", 0), &labels).with_primary_label("main")),
            &[
                "error: headline",
                " --> main.kr:3:5",
                "  |",
                "2 |     let a = make()",
                "  |             ---- first",
                "3 |     let b = a",
                "  |     ^^^^^ main",
                "...",
                "8 |     show(a)",
                "  |     ---- last",
            ],
        );
        // One line in between is shown, and two aren't.
        is(
            &plain(SOURCE, &at(SOURCE, ("pair", 0), &[("make", 0, "first"), ("third", 0, "last")])),
            &[
                "error: headline",
                " --> main.kr:4:5",
                "  |",
                "2 |     let a = make()",
                "  |             ---- first",
                "3 |     let b = a",
                "4 |     pair(a, b)",
                "  |     ^^^^",
                "...",
                "7 |     third()",
                "  |     ----- last",
            ],
        );
    }

    #[test]
    fn line_numbers_with_more_digits() {
        let src = "start()\n".to_string() + &"\n".repeat(98) + "end()\n";
        is(
            &plain(&src, &at(&src, ("end", 0), &[("start", 0, "first")])),
            &[
                "error: headline",
                "   --> main.kr:100:1",
                "    |",
                "  1 | start()",
                "    | ----- first",
                "...",
                "100 | end()",
                "    | ^^^",
            ],
        );
    }

    #[test]
    fn several_places_on_one_line() {
        let src = "swap(left, right, other)";
        let below = |main, labels: &[(&str, usize, &str)]| {
            let text = plain(src, &at(src, main, labels));
            text.lines().skip(4).map(str::to_string).collect::<Vec<_>>().join("\n")
        };
        is(
            &below(("right", 0), &[("left", 0, "one"), ("right", 0, "two")]),
            &[
                "  |      ----  ^^^^^ two",
                "  |      |",
                "  |      one",
            ],
        );
        is(
            &below(("left", 0), &[("left", 0, "one"), ("other", 0, "three"), ("right", 0, "two")]),
            &[
                "  |      ^^^^  -----  ----- three",
                "  |      |     |",
                "  |      |     two",
                "  |      one",
            ],
        );
        // The marks on the right have no text, so nothing can be next to the ones on the left.
        is(
            &below(("other", 0), &[("left", 0, "one")]),
            &[
                "  |      ----         ^^^^^",
                "  |      |",
                "  |      one",
            ],
        );
        // One inside the other.
        is(
            &below(("left, right", 0), &[("left, right", 0, "outer"), ("ft, r", 0, "inner")]),
            &[
                "  |      ^^-----^^^^",
                "  |      | |",
                "  |      | inner",
                "  |      outer",
            ],
        );
        // Two for the same place, and two that start together.
        is(
            &below(("left", 0), &[("left", 0, "one"), ("left", 0, "two"), ("left, right", 0, "both")]),
            &[
                "  |      ^^^^-------",
                "  |      |",
                "  |      one",
                "  |      two",
                "  |      both",
            ],
        );
        // A label with several lines is always below.
        is(
            &below(("other", 0), &[("other", 0, "one\ntwo"), ("left", 0, "three")]),
            &[
                "  |      ----         ^^^^^",
                "  |      |            |",
                "  |      |            one",
                "  |      |            two",
                "  |      three",
            ],
        );
        // Without a text, there are only marks.
        is(&below(("other", 0), &[("left", 0, "")]), &["  |      ----         ^^^^^"]);
    }

    #[test]
    fn places_over_several_lines() {
        // Only the first line is marked, without the spaces at its end.
        let src = "call(\n  one,  \n  two)";
        let span = Span::new(nth(src, "one", 0).start, src.len());
        is(
            &plain(src, &Diagnostic::error("headline", span).with_label(nth(src, "call", 0), "first")),
            &[
                "error: headline",
                " --> main.kr:2:3",
                "  |",
                "1 | call(",
                "  | ---- first",
                "2 |   one,",
                "  |   ^^^^",
            ],
        );
    }

    #[test]
    fn wide_characters_accents_and_tabs() {
        let src = "\tlet x = '🦀' + 日本 + e\u{301}t + end\r\n";
        let labels = [("'🦀'", 0, "crab"), ("日本", 0, "two"), ("e\u{301}t", 0, "accent")];
        is(
            &plain(src, &at(src, ("end", 0), &labels).with_primary_label("last")),
            &[
                "error: headline",
                " --> main.kr:1:27",
                "  |",
                "1 |     let x = '🦀' + 日本 + e\u{301}t + end",
                "  |             ----   ----   --   ^^^ last",
                "  |             |      |      |",
                "  |             |      |      accent",
                "  |             |      two",
                "  |             crab",
            ],
        );
        // A character that would change the colours, and one that would turn the text around.
        let src = "a\x1b[31m \u{202e} b";
        let text = plain(src, &at(src, ("b", 0), &[]));
        assert!(text.contains("1 | a\u{fffd}[31m \u{fffd} b\n  |          ^"), "{text}");
    }

    #[test]
    fn empty_places_and_the_end_of_the_file() {
        let below = |src: &str, start, end| {
            let text = plain(src, &Diagnostic::error("headline", Span::new(start, end)).with_primary_label("here"));
            text.lines().skip(1).filter(|line| *line != "  |").collect::<Vec<_>>().join("\n")
        };
        is(&below("a + b", 2, 2), &[" --> main.kr:1:3", "1 | a + b", "  |   ^ here"]);
        is(&below("a +", 3, 3), &[" --> main.kr:1:4", "1 | a +", "  |    ^ here"]);
        is(&below("a +\n", 3, 4), &[" --> main.kr:1:4", "1 | a +", "  |    ^ here"]);
        is(&below("a +\n", 4, 4), &[" --> main.kr:2:1", "2 |", "  | ^ here"]);
        is(&below("", 0, 0), &[" --> main.kr:1:1", "1 |", "  | ^ here"]);
        // Wrong positions: after the end, and an end that is before the start.
        is(&below("a +", 50, 60), &[" --> main.kr:1:4", "1 | a +", "  |    ^ here"]);
        is(&below("a + b", 4, 0), &[" --> main.kr:1:5", "1 | a + b", "  |     ^ here"]);
    }

    /// Every pair of positions, also the ones inside a character.
    #[test]
    fn no_position_crashes_and_colors_only_add_colors() {
        let src = "a\t🦀é\r\n\n日 e\u{301}\n";
        for start in 0..=src.len() + 1 {
            for end in 0..=src.len() + 1 {
                for (from, to) in [(0, 1), (2, 6), (3, 9), (end, start), (src.len(), src.len())] {
                    let diagnostic = Diagnostic::error("headline", Span::new(start, end))
                        .with_primary_label("one")
                        .with_label(Span::new(from, to), "two")
                        .with_note("note");
                    let text = plain(src, &diagnostic);
                    assert!(text.contains("one") && text.contains('^'), "{text}");
                    assert_eq!(text, without_colors(&colored(src, &diagnostic)));
                }
            }
        }
    }

    #[test]
    fn colors() {
        let diagnostic = at(SOURCE, ("show", 0), &[("third", 0, "two words")]).with_primary_label("main").with_help("help");
        let text = colored(SOURCE, &diagnostic);
        let (red, quiet, bold, end) = ("\x1b[1;38;5;203m", "\x1b[38;5;73m", "\x1b[1m", "\x1b[0m");
        for part in [
            format!("{red}error{end}{bold}: headline{end}\n"),
            format!(" {quiet}-->{end} {quiet}main.kr:8:5{end}\n"),
            format!("{quiet}7{end} {quiet}|{end}     third()\n"),
            format!("{quiet}|{end}     {quiet}-----{end} {quiet}two words{end}\n"),
            format!("{quiet}|{end}     {red}^^^^{end} {red}main{end}\n"),
            format!("{quiet}={end} {bold}help{end}: help"),
        ] {
            assert!(text.contains(&part), "{part:?} isn't in {text:?}");
        }
        assert!(!plain(SOURCE, &diagnostic).contains('\x1b'));
    }

    #[test]
    fn when_colors_are_used() {
        let has_color = |mode: ColorMode, is_terminal, vars: &[(&str, &str)]| {
            mode.has_color(is_terminal, |name| {
                vars.iter().find(|(n, _)| *n == name).map(|(_, value)| OsString::from(value))
            })
        };
        assert!(has_color(ColorMode::Auto, true, &[]));
        assert!(!has_color(ColorMode::Auto, false, &[]));
        assert!(!has_color(ColorMode::Auto, true, &[("NO_COLOR", "1")]));
        assert!(!has_color(ColorMode::Auto, true, &[("NO_COLOR", "0")]));
        assert!(has_color(ColorMode::Auto, true, &[("NO_COLOR", "")]));
        assert!(!has_color(ColorMode::Auto, true, &[("CLICOLOR", "0")]));
        assert!(has_color(ColorMode::Auto, true, &[("CLICOLOR", "1")]));
        assert!(!has_color(ColorMode::Auto, false, &[("CLICOLOR", "1")]));
        assert!(has_color(ColorMode::Always, false, &[("NO_COLOR", "1"), ("CLICOLOR", "0")]));
        assert!(!has_color(ColorMode::Never, true, &[]));
    }

    #[test]
    fn labels_in_other_files() {
        let sources = ["one()\ntwo()\n", "three()\n", "\n\nfour()\nfive()\n"];
        let files: Vec<SourceFile> = ["a.kr", "b.kr", "c.kr"]
            .iter()
            .zip(sources)
            .map(|(name, src)| SourceFile::new(*name, src))
            .collect();
        let starts = [0, 100, 200];
        let files: Vec<_> = files.iter().zip(starts).collect();
        let span = |file: usize, text: &str| nth(sources[file], text, 0).moved(starts[file]);
        let diagnostic = Diagnostic::error("headline", span(1, "three"))
            .with_label(span(2, "five"), "five")
            .with_label(span(0, "two"), "two")
            .with_label(span(2, "four"), "four")
            .with_help("help");
        is(
            &render(&diagnostic, &files, &ColorMode::Never.style(false)),
            &[
                "error: headline",
                " --> b.kr:1:1",
                "  |",
                "1 | three()",
                "  | ^^^^^",
                "  |",
                " ::: a.kr:2:1",
                "  |",
                "2 | two()",
                "  | --- two",
                "  |",
                " ::: c.kr:3:1",
                "  |",
                "3 | four()",
                "  | ---- four",
                "4 | five()",
                "  | ---- five",
                "  = help: help",
            ],
        );
        // With only its own file, the labels in the others are left out.
        is(
            &diagnostic.render_at(files[1].0, 100),
            &[
                "error: headline",
                " --> b.kr:1:1",
                "  |",
                "1 | three()",
                "  | ^^^^^",
                "  = help: help",
            ],
        );
    }

    #[test]
    fn similar_names() {
        let names = ["length", "user_name", "print", "Client", "id", "x", "sum", "max_size", "read_file"];
        let suggest = |query: &str| suggest_similar(query, names);
        for (query, expected) in [
            // Swapped, missing, extra and wrong letters.
            ("lenght", Some("length")),
            ("pritn", Some("print")),
            ("prnt", Some("print")),
            ("printt", Some("print")),
            ("prind", Some("print")),
            ("summ", Some("sum")),
            // Only the case or `_` is different.
            ("userName", Some("user_name")),
            ("username", Some("user_name")),
            ("client", Some("Client")),
            ("ID", Some("id")),
            ("MAX_SIZE", Some("max_size")),
            ("raedFile", Some("read_file")),
            // Too short.
            ("X", None),
            ("y", None),
            ("ix", None),
            ("i", None),
            // Too different.
            ("front", None),
            ("latch", None),
            ("sizes", None),
            ("", None),
            ("_", None),
            // The name itself is no help.
            ("print", None),
        ] {
            assert_eq!(suggest(query).as_deref(), expected, "{query}");
        }
        assert_eq!(suggest_similar("name", []), None);
        assert_eq!(suggest_similar("größe", ["grösse", "Größe"]).as_deref(), Some("Größe"));
    }

    #[test]
    fn the_order_of_names_makes_no_difference() {
        // The best one is first: the fewest edits, then the closest spelling, then the alphabet.
        for (query, mut names) in [
            ("count", vec!["Count", "COUNT", "counts"]),
            ("cound", vec!["bound", "count", "found"]),
            ("user_nam", vec!["user_name", "userName", "user_names"]),
        ] {
            let best = names[0];
            for _ in 0..names.len() {
                names.rotate_left(1);
                assert_eq!(suggest_similar(query, names.iter().copied()).as_deref(), Some(best), "{names:?}");
                let reversed = names.iter().rev().copied();
                assert_eq!(suggest_similar(query, reversed).as_deref(), Some(best), "{names:?}");
            }
        }
    }

    #[test]
    fn edits_between_names() {
        let edits = |a: &str, b: &str| super::edits(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>());
        for (a, b, expected) in [
            ("", "", 0),
            ("", "abc", 3),
            ("abc", "abc", 0),
            ("abc", "acb", 1),
            ("ab", "ba", 1),
            ("abcd", "badc", 2),
            ("kitten", "sitting", 3),
        ] {
            assert_eq!((edits(a, b), edits(b, a)), (expected, expected), "{a} {b}");
        }
    }

    /// The JSON has the same places, words and notes as the text.
    #[test]
    fn json_for_other_programs() {
        let project = modules::tests::project_in(
            "--- main.kr\nimport \"lib\"\nfn main() {\n    lib.show(\"é🦀\", 1)\n}\n--- lib.kr\npub fn show[T](a: &str, x: T) {\n    x.go()\n}\n",
        );
        let place = |file: usize, text: &str| {
            let file = &project.files[file];
            nth(&file.source.src, text, 0).moved(file.start)
        };
        let error = Diagnostic::error("no method `go` on `int`", place(1, "x.go()"))
            .with_primary_label("not on every \"T\"")
            .with_label(place(1, "x: T"), "a\\b")
            .with_label(place(0, "1"), "")
            .with_label(Span::new(1 << 40, 1 << 41), "nowhere")
            .with_note("first\nand more")
            .with_note("`T` is `int`")
            .with_help("do this");
        let label = |place: &str, message: &str, primary: bool| {
            format!("{{\"file\":{place},\"message\":\"{message}\",\"primary\":{primary}}}")
        };
        let [first, second, third] = [
            r#""/no-such-folder/lib.kr","line":2,"column":5,"end_line":2,"end_column":11"#,
            r#""/no-such-folder/lib.kr","line":1,"column":25,"end_line":1,"end_column":29"#,
            r#""/no-such-folder/main.kr","line":3,"column":20,"end_line":3,"end_column":21"#,
        ];
        let labels = [
            label(first, r#"not on every \"T\""#, true),
            label(second, r"a\\b", false),
            label(third, "", false),
        ];
        let expected = format!(
            r#"{{"severity":"warning","message":"no method `go` on `int`","file":{first},"labels":[{}],"notes":["first\nand more","`T` is `int`"],"help":"do this","rule":"some-rule","code":null}}"#,
            labels.join(",")
        );
        assert_eq!(to_json(&error, Severity::Warning, Some("some-rule"), &project).to_string(), expected);

        // A place after the end of the file is at the end, and nothing here can crash.
        let odd = Diagnostic::error("odd", Span::new(3, 1));
        let json = to_json(&odd, Severity::Error, None, &project);
        assert_eq!([json.get("end_column"), json.get("rule")], [&Json::from(4), &Json::Null]);
        let json = to_json(&Diagnostic::error("far", Span::new(1 << 40, 1 << 41)), Severity::Error, None, &project);
        assert_eq!(json.get("file").as_str(), Some("/no-such-folder/lib.kr"));
        assert_eq!((json.get("line").as_usize(), json.get("column").as_usize()), (Some(4), Some(1)));

        let failure = Failure::new("no-luck", "no").to_json();
        let keys = |json: &Json| match json {
            Json::Obj(entries) => entries.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        assert_eq!(keys(&failure), keys(&json));
        assert_eq!([failure.get("file"), failure.get("line")], [&Json::Null, &Json::Null]);

        let failure = Failure::new("no-luck", "no").in_file("a.kr").with_help("try again").with_usage("usage: x");
        assert_eq!(failure.render(), "error: no\nhelp: try again\nusage: x\n");
        assert_eq!(keys(&failure.to_json()), keys(&json));
        let json = failure.to_json();
        let values = ["file", "help", "code"].map(|key| json.get(key).as_str());
        assert_eq!(values, [Some("a.kr"), Some("try again"), Some("no-luck")]);
        let json = to_json(&odd.with_code("odd-code"), Severity::Error, None, &project);
        assert_eq!(json.get("code").as_str(), Some("odd-code"));
    }

    #[test]
    fn system_errors_in_plain_words() {
        let of = |number| io::Error::from_raw_os_error(number);
        // These numbers are the same on every Unix.
        assert_eq!([why_unreadable(&of(2)), why(&of(2))], ["file does not exist", "No such file or directory"]);
        assert_eq!([why_unreadable(&of(21)), why(&of(21))], ["it is a folder, not a file", "Is a directory"]);
        assert_eq!([why_unreadable(&of(13)), why(&of(13))], ["permission denied"; 2]);
        assert_eq!([why_unreadable(&of(5)), why(&of(5))], ["Input/output error"; 2]);
        assert_eq!(why(&io::Error::other("not from the system")), "not from the system");
    }
}
