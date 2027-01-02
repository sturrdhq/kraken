//! The examples in the comments of a library, which `kraken test` checks.
//!
//! An example starts with ` ```kraken ` in a `///` comment. It is a whole file that imports the library by its name, as
//! every program does. The words after `kraken` are the ones of the pages in `docs/`, see `scripts/check-docs.py`.

use std::process::Output;

use crate::manifest::Manifest;
use crate::modules::Project;
use crate::span::{Diagnostic, SourceFile, Span};
use crate::test_runner::what_happened;
use crate::token::{Token, TokenKind};
use crate::{lexer, lint, modules, parser};

/// What has to happen with an example.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Goal {
    /// Nothing is wrong with it.
    Check,
    /// The same, and it prints what its lines with `//>` say.
    Run,
    /// It prints that, and then it stops with a panic.
    Panic,
    /// The compiler refuses it. With `true`, this is only known when it is built, because clang finds it in a C header.
    Error(bool),
    /// `kraken lint` finds something.
    Lint,
    /// It is from before a change, and doesn't compile any more.
    Old,
}

#[derive(Debug)]
pub struct Example {
    /// The line with ` ```kraken `.
    pub line: usize,
    /// Such as `example of connect`.
    pub name: String,
    /// The lines that it has to print.
    prints: Vec<String>,
    /// What has to be in the message of the compiler or of the panic.
    says: Vec<String>,
    words: Vec<String>,
    /// The whole file, with spaces in place of everything but the code. So a place in it is the same place in the file.
    text: String,
    /// The lines of the code, each with its place in the file.
    lines: Vec<(usize, String)>,
    /// True if there is no ` ``` ` at its end.
    is_open: bool,
}

/// Lines of code, each with its place in the file.
type Lines = [(usize, String)];

/// A line of a comment, without its `//`.
struct Line<'a> {
    number: usize,
    /// The place of `text`.
    at: usize,
    text: &'a str,
}

/// All examples in a file, in their order.
pub fn in_file(src: &str) -> Vec<Example> {
    if !src.contains("```") {
        return Vec::new();
    }
    let tokens = lexer::lex_with_recovery(src).0;
    let mut examples = Vec::new();
    for comment in comments(src, &tokens) {
        let end = comment.last().map_or(0, |line| line.at + line.text.len());
        let name = name_after(&tokens, src, end);
        let mut lines = comment.iter();
        let mut before: Option<Example> = None;
        // How many lines are between the last block and this one.
        let mut between = 0;
        while let Some(line) = lines.next() {
            let Some(words) = line.text.trim_start().strip_prefix("```") else {
                between += usize::from(!line.text.trim().is_empty());
                continue;
            };
            let mut words = words.split_whitespace().map(str::to_lowercase);
            let language = words.next().unwrap_or_default();
            let mut code: Vec<(usize, String)> = Vec::new();
            let mut is_open = true;
            for line in lines.by_ref() {
                if line.text.trim_start().starts_with("```") {
                    is_open = false;
                    break;
                }
                code.push((line.at, line.text.to_string()));
            }
            if let Some(example) = &mut before
                && between <= 2
                && matches!(language.as_str(), "text" | "output" | "console")
            {
                example.says.extend(messages_in(&code));
            }
            examples.extend(before.take());
            between = 0;
            if language == "kraken" {
                before = Some(Example {
                    line: line.number,
                    name: name.clone(),
                    prints: code.iter().filter_map(|(_, line)| after_mark(line, "//>")).collect(),
                    says: code.iter().filter_map(|(_, line)| after_mark(line, "// expect-error:")).map(|text| text.trim().to_string()).collect(),
                    words: words.collect(),
                    text: only(src, &code),
                    lines: code,
                    is_open,
                });
            }
        }
        examples.extend(before);
    }
    examples
}

/// What is after `mark` in a line that starts with it, without the space between them.
fn after_mark(line: &str, mark: &str) -> Option<String> {
    let text = line.trim_start().strip_prefix(mark)?;
    Some(text.strip_prefix(' ').unwrap_or(text).trim_end_matches('\r').to_string())
}

/// The messages in a block with what the compiler or a program says.
fn messages_in(code: &Lines) -> Vec<String> {
    let is_message = |line: &&str| ["error:", "= help:", "warning:", "kraken panic:"].iter().any(|start| line.starts_with(start));
    code.iter().map(|(_, line)| line.trim()).filter(is_message).map(str::to_string).collect()
}

/// `src` with spaces in place of everything but these lines.
fn only(src: &str, code: &Lines) -> String {
    let mut out: Vec<u8> = src.bytes().map(|byte| if matches!(byte, b'\n' | b'\r') { byte } else { b' ' }).collect();
    for (at, line) in code {
        out[*at..at + line.len()].copy_from_slice(line.as_bytes());
    }
    String::from_utf8(out).unwrap_or_default()
}

/// The comments with `///`, each as its lines. What looks like one in a text with several lines is none.
fn comments<'a>(src: &'a str, tokens: &[Token]) -> Vec<Vec<Line<'a>>> {
    let mut comments: Vec<Vec<Line>> = Vec::new();
    let mut tokens = tokens.iter().peekable();
    let (mut start, mut is_in_comment) = (0, false);
    for (i, line) in src.split_inclusive('\n').enumerate() {
        while tokens.next_if(|token| token.span.end <= start).is_some() {}
        let is_in_text = tokens.peek().is_some_and(|token| token.span.start < start);
        let text = line.trim_start();
        if !is_in_text && text.starts_with("///") {
            let text = text.trim_start_matches('/').trim_end_matches(['\n', '\r']);
            let text = text.strip_prefix(' ').unwrap_or(text);
            let at = start + (text.as_ptr() as usize - line.as_ptr() as usize);
            if !is_in_comment {
                comments.push(Vec::new());
            }
            comments.last_mut().expect("there is one").push(Line { number: i + 1, at, text });
            is_in_comment = true;
        } else {
            is_in_comment = false;
        }
        start += line.len();
    }
    comments
}

/// `example of connect` for a comment above `pub fn connect`. One that stands alone is about the whole file.
fn name_after(tokens: &[Token], src: &str, end: usize) -> String {
    let after = tokens.iter().skip_while(|token| token.span.start < end);
    let mut after = after.skip_while(|token| matches!(token.kind, TokenKind::Newline)).peekable();
    let is_above = after.peek().is_some_and(|token| src[end..token.span.start].matches('\n').count() == 1);
    let name = after.take(4).find_map(|token| match &token.kind {
        TokenKind::Ident(name) if !["const", "trait", "impl", "extern", "type"].contains(&name.as_str()) => Some(name),
        _ => None,
    });
    match name.filter(|_| is_above) {
        Some(name) => format!("example of {name}"),
        None => "example".to_string(),
    }
}

impl Example {
    /// What its words ask for, or why they can't be right.
    pub fn goal(&self) -> Result<Goal, String> {
        const WORDS: [&str; 9] = ["body", "build", "check", "error", "lint", "mac", "old", "panic", "run"];
        if self.is_open {
            return Err("this example has no end: write ``` in a line of its own below it".to_string());
        }
        if let Some(word) = self.words.iter().find(|word| !WORDS.contains(&word.as_str())) {
            return Err(match word.as_str() {
                "project" | "project-error" | "stdlib" => format!("an example in a comment is a single file, so the word `{word}` can't be used here"),
                _ => format!("after ```kraken there can't be `{word}`. The possible words are {}", WORDS.map(|word| format!("`{word}`")).join(", ")),
            });
        }
        let has = |word: &str| self.words.iter().any(|other| other == word);
        let goal = match () {
            () if has("old") => Goal::Old,
            () if has("lint") => Goal::Lint,
            () if has("error") => Goal::Error(has("build")),
            () if has("check") || has("mac") && !cfg!(target_os = "macos") => Goal::Check,
            () if has("panic") => Goal::Panic,
            () if has("run") || self.has_main() && !self.prints.is_empty() => Goal::Run,
            () => Goal::Check,
        };
        if matches!(goal, Goal::Error(_) | Goal::Lint) && self.says.is_empty() {
            return Err("this example doesn't say which mistake it shows: write `// expect-error: ` and a part of the message in it".to_string());
        }
        if matches!(goal, Goal::Run | Goal::Panic) && !self.has_main() {
            return Err("this example can't run, because it has no `fn main()`".to_string());
        }
        Ok(goal)
    }

    fn is_body(&self) -> bool {
        self.words.iter().any(|word| word == "body")
    }

    fn has_main(&self) -> bool {
        self.is_body() || self.lines.iter().any(|(_, line)| line.contains("fn main("))
    }

    /// The imports at its start, and the other lines.
    fn parts(&self) -> (&Lines, &Lines) {
        let is_import = |line: &str| line.is_empty() || line.starts_with("//") || line.starts_with("import ");
        self.lines.split_at(self.lines.iter().take_while(|(_, line)| is_import(line.trim())).count())
    }

    /// For one with the word `body`: what to put in front of the lines that aren't imports, and the place for it. That is in the
    /// line before if nothing is in it, so a suggestion doesn't show it.
    fn start_of_main(&self) -> Option<(usize, &'static str)> {
        let rest = self.parts().1;
        let (at, _) = rest.first().filter(|_| self.is_body())?;
        let has_try = lexer::lex_with_recovery(&join(rest)).0.iter().any(|token| token.kind == TokenKind::Try);
        let before = self.text[..*at].trim_end_matches(' ');
        let before = before.strip_suffix('\n').map_or(before, |text| text.strip_suffix('\r').unwrap_or(text));
        let is_free = before.is_empty() || before.ends_with([' ', '\n']);
        let at = if is_free { before.len() } else { *at };
        Some((at, if has_try { "fn main() fails str { " } else { "fn main() { " }))
    }

    /// True if nothing is wrong with how it is written.
    pub fn is_written_right(&self) -> bool {
        let (tokens, errors) = lexer::lex_with_recovery(&self.text());
        errors.is_empty() && parser::parse_with_recovery(&tokens).1.is_empty()
    }

    /// The file that the compiler reads.
    pub fn text(&self) -> String {
        match self.start_of_main() {
            Some((at, main)) => format!("{}{main}{}\n}}\n", &self.text[..at], &self.text[at..]),
            None => self.text.clone(),
        }
    }

    /// What `kraken lint` finds, as text.
    pub fn lints(&self, project: &Project) -> Vec<String> {
        lint::in_first_file(project)
    }

    /// Shows the lines as they are in the library, and no longer as the compiler has read them.
    pub fn show_in(&self, project: &mut Project, src: &str, errors: &mut [Diagnostic]) {
        let source = &mut project.files[0].source;
        let length = source.src.len();
        let last = self.lines.last().map_or(0, |(at, line)| at + line.trim_end().len());
        let (at, main) = self.start_of_main().unwrap_or_default();
        let back = |place: usize| {
            let place = if place < at { place } else { at.max(place.saturating_sub(main.len())) };
            place.min(last)
        };
        for error in errors {
            // "no file `target/example/name.kr`"
            error.notes.retain(|note| !note.contains(modules::EXAMPLES));
            error.help.iter_mut().filter(|_| !main.is_empty()).for_each(|help| *help = help.replace(main, ""));
            error.each_place(|span| {
                if span.start >= at && span.end <= at + main.len() && !main.is_empty() {
                    // The `}` of `fn main` has closed another bracket.
                    *span = self.closed_by_main().unwrap_or(*span);
                }
                if span.start <= length {
                    *span = Span::new(back(span.start), back(span.end));
                }
            });
        }
        *source = SourceFile::new(source.name.clone(), src);
    }

    /// The bracket that the last `}` in `text()` closes.
    fn closed_by_main(&self) -> Option<Span> {
        let (mut open, mut last) = (Vec::new(), None);
        for token in lexer::lex_with_recovery(&self.text()).0 {
            match token.kind {
                TokenKind::LBrace => open.push(token.span),
                TokenKind::RBrace => last = open.pop(),
                _ => {}
            }
        }
        last
    }

    /// Whether everything that it says about a message is in this one.
    pub fn says_all(&self, text: &str) -> Result<(), String> {
        match self.says.iter().find(|part| !text.contains(*part)) {
            Some(part) => Err(format!("this isn't in the message: {part}\n\n{}", text.trim_end())),
            None => Ok(()),
        }
    }

    /// Whether it ended as it says, and printed what it says.
    pub fn is_right(&self, out: &Output) -> Result<(), String> {
        if self.goal() == Ok(Goal::Panic) {
            let said = String::from_utf8_lossy(&out.stderr);
            if out.status.success() || !said.contains("kraken panic:") {
                return Err("this example has to panic, but it doesn't".to_string());
            }
            self.says_all(&said)?;
        } else if !out.status.success() {
            return Err(what_happened(out, "example"));
        }
        let printed = String::from_utf8_lossy(&out.stdout);
        let printed: Vec<&str> = printed.lines().collect();
        match self.prints.is_empty() || printed == self.prints {
            true => Ok(()),
            false => Err(difference(&self.prints, &printed)),
        }
    }

    /// If its lines aren't in a function, this says it once, and what to write.
    pub fn is_part(&self, library: &Manifest) -> Option<Diagnostic> {
        if self.has_main() {
            return None;
        }
        let (imports, rest) = self.parts();
        let (at, first) = rest.first()?;
        let (tokens, errors) = lexer::lex_with_recovery(&format!("{}fn main() {{\n{}}}\n", join(imports), join(rest)));
        if !errors.is_empty() || !parser::parse_with_recovery(&tokens).1.is_empty() {
            return None;
        }
        let place = Span::new(at + first.len() - first.trim_start().len(), at + first.trim_end().len());
        let words: String = self.words.iter().map(|word| format!(" {word}")).collect();
        let body = format!("write `kraken{words} body` in place of `kraken{words}`");
        let help = match self.missing_import(library) {
            Some(import) => format!("{body}, and `{import}` as the first line"),
            None => format!("{body}, and these lines are the content of `fn main`"),
        };
        let error = Diagnostic::error("this example is only a part of a file", place);
        Some(error.with_code("part-of-a-file").with_note("an example is a file of its own, with its imports").with_help(help))
    }

    /// The line that is missing if it uses the library without an import.
    pub fn missing_import(&self, library: &Manifest) -> Option<String> {
        let word = library.word();
        let name = format!("{word}.");
        let is_part = |c: char| c.is_alphanumeric() || "_./\"".contains(c);
        let uses = |line: &str| line.match_indices(&name).any(|(at, _)| !line[..at].ends_with(is_part));
        let has_import = self.lines.iter().any(|(_, line)| line.trim_start().starts_with("import ") && line.contains(&format!("\"{word}\"")));
        (!has_import && self.lines.iter().any(|(_, line)| uses(line))).then(|| format!("import \"{word}\""))
    }
}

fn join(lines: &Lines) -> String {
    lines.iter().map(|(_, line)| format!("{line}\n")).collect()
}

/// The first line that is different.
fn difference(wanted: &[String], printed: &[&str]) -> String {
    let at = (0..wanted.len().max(printed.len())).find(|&i| wanted.get(i).map(String::as_str) != printed.get(i).copied()).unwrap_or(0);
    let show = |line: Option<&str>| line.map_or("nothing".to_string(), |line| format!("`{line}`"));
    format!(
        "line {} of what it prints is different\n  after `//>`: {}\n  printed:     {}",
        at + 1,
        show(wanted.get(at).map(String::as_str)),
        show(printed.get(at).copied())
    )
}
