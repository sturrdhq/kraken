//! The examples in the comments of a library, which `kraken test` checks.
//!
//! An example starts with ` ```kraken ` in a `///` comment. It is a file of its own that imports the library by its name, as
//! every program does. Without a `fn main`, the lines that stand outside of functions are the content of one. The words after
//! `kraken` are the ones of the pages in `docs/`, see `scripts/check-docs.py`.

use std::process::Output;

use crate::ast::Program;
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
    /// True if there is something to run: a `fn main`, or lines outside of functions.
    has_main: bool,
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
                let text = only(src, &code);
                before = Some(Example {
                    line: line.number,
                    name: name.clone(),
                    prints: code.iter().filter_map(|(_, line)| after_mark(line, "//>")).collect(),
                    says: code.iter().filter_map(|(_, line)| after_mark(line, "// expect-error:")).map(|text| text.trim().to_string()).collect(),
                    words: words.collect(),
                    has_main: has_main(&lexer::lex_with_recovery(&text).0),
                    text,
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
        const WORDS: [&str; 8] = ["build", "check", "error", "lint", "mac", "old", "panic", "run"];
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
            () if has("run") || !self.prints.is_empty() => Goal::Run,
            () => Goal::Check,
        };
        if matches!(goal, Goal::Error(_) | Goal::Lint) && self.says.is_empty() {
            return Err("this example doesn't say which mistake it shows: write `// expect-error: ` and a part of the message in it".to_string());
        }
        if matches!(goal, Goal::Run | Goal::Panic) && !self.has_main {
            return Err("this example can't run, because it has no `fn main()`, and no lines outside of functions".to_string());
        }
        Ok(goal)
    }

    /// True if nothing is wrong with how it is written.
    pub fn is_written_right(&self) -> bool {
        let (tokens, errors) = lexer::lex_with_recovery(&self.text);
        errors.is_empty() && parse(&tokens).1.is_empty()
    }

    /// The file that the compiler reads.
    pub fn text(&self) -> String {
        self.text.clone()
    }

    /// What `kraken lint` finds, as text.
    pub fn lints(&self, project: &Project) -> Vec<String> {
        lint::in_first_file(project)
    }

    /// Shows the lines as they are in the library, with everything around them.
    pub fn show_in(&self, project: &mut Project, src: &str, errors: &mut [Diagnostic]) {
        // "no file `target/example/name.kr`"
        errors.iter_mut().for_each(|error| error.notes.retain(|note| !note.contains(modules::EXAMPLES)));
        // Nobody has written the `fn main` around the lines of an example.
        errors.iter_mut().for_each(|error| error.labels.retain(|label| label.span.start < label.span.end));
        let source = &mut project.files[0].source;
        *source = SourceFile::new(source.name.clone(), src);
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

/// Reads an example. If it has no `fn main`, the lines outside of functions are the content of one, as if somebody had written
/// it around them.
pub fn parse(tokens: &[Token]) -> (Program, Vec<Diagnostic>) {
    // The file goes on behind the example, but the example doesn't.
    let mut tokens = tokens.to_vec();
    let last = tokens.iter().rfind(|token| !matches!(token.kind, TokenKind::Newline | TokenKind::Eof)).map(|token| token.span.end);
    if let (Some(last), Some(end)) = (last, tokens.last_mut()) {
        end.span = Span::new(last, last);
    }
    let Some(with_main) = with_main(&tokens) else { return parser::parse_with_recovery(&tokens) };
    let (program, mut errors) = parser::parse_with_recovery(&with_main);
    for error in errors.iter_mut().filter(|error| error.message == "expected expression, found `import`") {
        error.message = "`import` must come before all other lines".to_string();
    }
    // Two words at the start of a line, such as `class Color`, were meant to be a declaration, and there is more to say about it
    // outside of a function. `int a = 5` was meant to be a variable.
    let is_after_word = |error: &Diagnostic| {
        let at = tokens.partition_point(|token| token.span.start < error.span.start);
        let is_first = at < 2 || matches!(tokens[at - 2].kind, TokenKind::Newline);
        let is_word = |at: usize| tokens.get(at).is_some_and(|token| matches!(token.kind, TokenKind::Ident(_) | TokenKind::Str(_)));
        let kind = |at: usize| tokens.get(at).map(|token| &token.kind);
        // `use std::fs` is none.
        let is_variable = match kind(at + 1) {
            Some(TokenKind::Eq) => true,
            Some(TokenKind::Colon) => kind(at + 2) != Some(&TokenKind::Colon),
            _ => false,
        };
        at > 0 && is_first && is_word(at - 1) && is_word(at) && !is_variable && error.message.starts_with("expected newline")
    };
    match errors.iter().any(is_after_word) {
        true => parser::parse_with_recovery(&tokens),
        false => (program, errors),
    }
}

/// Whether there is a `fn main` in these, or what stands outside of functions makes one.
fn has_main(tokens: &[Token]) -> bool {
    is_main_there(tokens) || with_main(tokens).is_some()
}

/// A method can have the name `main` too, so this only looks outside of brackets.
fn is_main_there(tokens: &[Token]) -> bool {
    let mut depth = 0usize;
    tokens.iter().enumerate().any(|(i, token)| {
        match token.kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && token.kind == TokenKind::Fn && is_word(tokens, i + 1, "main")
    })
}

fn is_word(tokens: &[Token], at: usize, word: &str) -> bool {
    matches!(tokens.get(at), Some(Token { kind: TokenKind::Ident(name), .. }) if name == word)
}

/// The declarations, and behind them a `fn main` with everything else. None if there is nothing else, or a `fn main` already.
fn with_main(tokens: &[Token]) -> Option<Vec<Token>> {
    let (end, tokens) = tokens.split_last()?;
    if is_main_there(tokens) {
        return None;
    }
    let is_empty = |token: &Token| matches!(token.kind, TokenKind::Newline | TokenKind::Semicolon);
    let (mut declared, mut lines) = (Vec::new(), Vec::new());
    let mut rest = tokens;
    while !rest.is_empty() {
        let (part, after) = rest.split_at(length_of_part(rest));
        // An import belongs to the top, and `parse` says so.
        let is_late = part[0].kind == TokenKind::Import && !lines.iter().all(is_empty);
        if is_declaration(part) && !is_late { declared.extend_from_slice(part) } else { lines.extend_from_slice(part) }
        rest = after;
    }
    let first = lines.iter().find(|token| !is_empty(token))?.span.start;
    let last = lines.iter().rfind(|token| !is_empty(token))?.span.end;

    // If a `{` is never closed, the parser has to find that one, and not the one that is added here. And if there is a `}` too
    // many, it is the one that closes nothing.
    let (mut open, mut extra) = (0, None);
    for token in &lines {
        match token.kind {
            TokenKind::LBrace => open += 1,
            TokenKind::RBrace if open == 0 => extra = extra.or(Some(token.span)),
            TokenKind::RBrace => open -= 1,
            _ => {}
        }
    }
    let fails = lines.iter().any(|token| matches!(token.kind, TokenKind::Try | TokenKind::Fail));
    let fails: &[TokenKind] = if fails { &[TokenKind::Fails, TokenKind::Ident("str".to_string())] } else { &[] };
    let name = TokenKind::Ident("main".to_string());
    let start = [TokenKind::Newline, TokenKind::Fn, name, TokenKind::LParen, TokenKind::RParen];
    let start = start.iter().chain(fails).chain(&[TokenKind::LBrace]).map(|kind| Token::new(kind.clone(), Span::new(first, first)));
    declared.extend(start);
    declared.append(&mut lines);
    if open == 0 {
        declared.push(Token::new(TokenKind::RBrace, extra.unwrap_or(Span::new(last, last))));
    }
    declared.push(end.clone());
    Some(declared)
}

/// Whether these start something that stands outside of functions.
fn is_declaration(tokens: &[Token]) -> bool {
    let is_next = |fits: fn(&TokenKind) -> bool| tokens.get(1).is_some_and(|token| fits(&token.kind));
    let is_name = || is_next(|kind| matches!(kind, TokenKind::Ident(_)));
    match &tokens[0].kind {
        TokenKind::Fn | TokenKind::Struct | TokenKind::Enum | TokenKind::Pub | TokenKind::Import => true,
        TokenKind::Ident(word) => match word.as_str() {
            "const" | "trait" | "impl" => is_name(),
            "test" => is_next(|kind| matches!(kind, TokenKind::Str(_))),
            "extern" => is_next(|kind| matches!(kind, TokenKind::Str(_) | TokenKind::LBrace | TokenKind::Fn)),
            "auto" => is_next(|kind| *kind == TokenKind::Fn),
            _ => false,
        },
        _ => false,
    }
}

/// How many tokens belong to the first declaration, or to the first line that is none.
fn length_of_part(tokens: &[Token]) -> usize {
    let is_declared = is_declaration(tokens);
    // These end with their line, and the others with the `}` of their block.
    let ends_with_line = !is_declared || tokens[0].kind == TokenKind::Import || tokens.iter().take(2).any(|token| is_word(std::slice::from_ref(token), 0, "const"));
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => depth += 1,
            TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
            TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 && !ends_with_line {
                    return i + 1;
                }
            }
            TokenKind::Newline | TokenKind::Semicolon if depth == 0 && ends_with_line => return i + 1,
            _ => {}
        }
    }
    tokens.len()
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
