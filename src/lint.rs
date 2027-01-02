//! `kraken lint`: finds mistakes and untidy code, explains them, and fixes the simple ones.

use std::fs;
use std::path::{Path, PathBuf};

use crate::analysis::Analysis;
use crate::ast::{FnDecl, FromPath, Ident, Import, Item, Program};
use crate::checker::{self, closure_return::CLOSURE_RETURN, short_json::FINISHED_JSON};
use crate::diagnostics::{Failure, to_json, why};
use crate::format::{Comment, comments, format_source};
use crate::json::Json;
use crate::lexer;
use crate::modules::{self, LoadedFile, Project, Unsaved};
use crate::parser;
use crate::span::{Diagnostic, Label, LabelStyle, Span};
use crate::token::{Token, TokenKind};

mod copies;
mod endless;
mod json_texts;
mod lists;
mod maps;
mod old_json;
mod old_names;
mod pointers;
mod recheck;
mod repair;
mod senders;

pub use recheck::Checked;
use repair::Repair;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Breaks a rule of the language.
    Error,
    /// Allowed, but probably a mistake or harder to read.
    Warning,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lint {
    /// The rule's name. Warnings can be switched off with `// lint: allow(name)`.
    pub rule: &'static str,
    pub severity: Severity,
    /// Which mistake of the compiler it is. Unlike `message`, this never depends on the program.
    pub code: Option<&'static str>,
    pub message: String,
    pub span: Span,
    /// The other places to show, and what to write next to `span`. They can be in other files.
    pub labels: Vec<Label>,
    /// Why this is a mistake. In generic code, the last one says for which types it goes wrong.
    pub notes: Vec<String>,
    /// What to do about it.
    pub help: Option<String>,
    pub fix: Option<Fix>,
    /// Other ways to put it right, for an editor to offer.
    pub more: Vec<Fix>,
    /// Editors fade code that isn't used.
    pub unused: bool,
}

impl Lint {
    /// Something that the compiler doesn't accept.
    pub fn error(rule: &'static str, error: Diagnostic) -> Lint {
        Lint {
            rule,
            severity: Severity::Error,
            code: error.code,
            message: error.message,
            span: error.span,
            labels: error.labels,
            notes: error.notes,
            help: error.help,
            fix: None,
            more: Vec::new(),
            unused: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fix {
    pub title: String,
    /// Safe fixes never change what the program does, so `--fix` applies them.
    pub safe: bool,
    pub edits: Vec<(Span, String)>,
}

/// Checks a parsed program. The type checker decides what is an error, and the analysis adds
/// warnings, advice and fixes.
pub fn check(src: &str, program: &Program, analysis: &Analysis) -> Vec<Lint> {
    let errors = checker::check_with_recovery(program).1;
    with_errors(src, program, analysis, errors, true)
}

/// The same for the opened file of a project, which has to be free of syntax errors.
pub fn check_project(project: &Project, analysis: &Analysis) -> Vec<Lint> {
    check_again(project, analysis, None, false).0
}

/// The same, with what an earlier check of this file found. Returns what the next one can use, unless
/// something in the program can't be read. With `each_place`, a mistake that is in several places is
/// there once for each of them, because an editor only underlines one.
pub fn check_again(
    project: &Project,
    analysis: &Analysis,
    earlier: Option<&Checked>,
    each_place: bool,
) -> (Vec<Lint>, Option<Checked>) {
    let file = &project.files[0];
    let src = &file.source.src;
    // With a file that can't be read completely, everything that uses it would look wrong.
    let broken: Vec<&LoadedFile> = project.files[1..].iter().filter(|f| is_broken(f)).collect();
    if let Some(first) = broken.first() {
        let mut lints = Vec::new();
        // Another file of this module could use what looks unused here.
        if broken.iter().all(|file| file.module != 0) {
            lints = with_errors(src, &file.program, analysis, Vec::new(), false);
        }
        lints.insert(0, blocked_by(project, first));
        return (lints, None);
    }
    // Only the mistakes in this file. The other files start after this one ends.
    let is_here = |span: Span| span.start <= src.len();
    let checked = recheck::errors(project, earlier);
    let split = |error: &Diagnostic| if each_place { places(error) } else { vec![error.clone()] };
    let errors = checked.errors().iter().flat_map(split);
    let (here, elsewhere): (Vec<_>, Vec<_>) = errors.partition(|error| is_here(error.span));
    let items = || project.files.iter().flat_map(|f| &f.program.items);
    let is_known = project.files.iter().all(|f| f.errors.is_empty())
        && elsewhere.iter().all(|e| body_with(items(), e).is_some());
    let mut lints = with_errors(src, &file.program, analysis, here, is_known);
    let mut of_pointers = pointers::advice(src, &file.path, analysis);
    remove_allowed(src, &mut of_pointers);
    lints.extend(of_pointers);
    lints.extend(
        elsewhere
            .iter()
            .filter_map(|error| two_impls(project, error)),
    );
    // This file can also use generic code of another one with types that don't fit.
    for mut error in elsewhere {
        let Some(origin) = error.origin.take().filter(|origin| is_here(*origin)) else {
            continue;
        };
        // One call can need hundreds of lines that are all wrong in the same way.
        if lints
            .iter()
            .any(|lint| lint.span == origin && lint.message == error.message)
        {
            continue;
        }
        let place = project.place(error.span.start);
        let types = error
            .notes
            .pop()
            .map_or(String::new(), |note| format!("{note}, "));
        error
            .notes
            .push(format!("{types}in the generic code at {place}"));
        let span = error.span;
        // The message itself is there now.
        error.labels.retain(|label| label.span != origin);
        // What is next to it already says more.
        match error.labels.iter_mut().find(|l| l.span == span) {
            Some(label) if label.message.is_empty() => label.message = "the generic code".into(),
            Some(_) => {}
            None => error = error.with_label(span, "the generic code"),
        }
        for label in &mut error.labels {
            label.style = LabelStyle::Secondary;
        }
        error.span = origin;
        lints.push(Lint::error("error", error));
    }
    lints.extend(circles(project));
    let twice = duplicates(project).into_iter();
    let is_new = |lint: &Lint| !lints.iter().any(|other| other.span == lint.span);
    let twice: Vec<Lint> = twice.filter(is_new).collect();
    lints.extend(twice);
    lints.sort_by_key(|l| (l.span.start, l.span.end));
    (lints, Some(checked))
}

/// A mistake for each place that has it, with the same text next to it.
fn places(error: &Diagnostic) -> Vec<Diagnostic> {
    let is_other = |label: &Label| label.style == LabelStyle::Primary && label.span != error.span;
    let mut first = error.clone();
    first.labels.retain(|label| !is_other(label));
    let others = error.labels.iter().filter(|label| is_other(label)).map(|other| {
        let mut error = first.clone();
        let own = error.labels.iter_mut().filter(|label| label.span == first.span);
        own.for_each(|label| label.span = other.span);
        error.span = other.span;
        error.origin = error.origin.map(|_| other.span);
        // It is about the first place.
        error.change.clear();
        error
    });
    let others: Vec<Diagnostic> = others.collect();
    std::iter::once(first).chain(others).collect()
}

/// What the help of an error shows, as a fix.
fn change_of(error: &Diagnostic) -> Option<Fix> {
    let edits = error.change.clone();
    // The line that comes out of it is below the words.
    let mut lines = error.help.as_ref()?.lines().skip(1).map(str::trim);
    let (line, more) = (lines.next(), lines.next());
    let title = line.filter(|_| more.is_none()).map_or("Change this as the help says".to_string(), |line| format!("Write `{line}`"));
    // Until Kraken 0.6.1, the compiler made this copy by itself, so the program does the same as before.
    // Until 0.7.0, the last line of a closure was its value without a `return`.
    // Until 0.8.0, `Response.json` took the text of a finished JSON. A program that also needs an `&` was wrong before, too.
    let was_right = error.code == Some(FINISHED_JSON) && edits.len() == 1;
    let safe = was_right || matches!(error.code, Some("missing-copy" | CLOSURE_RETURN));
    (!edits.is_empty()).then_some(Fix { title, safe, edits })
}

/// Both ways to repair a closure that doesn't say whether its last line is its value. The first one is what the program did
/// until Kraken 0.7.0.
fn value_or_not(error: &Diagnostic) -> Option<[Fix; 2]> {
    if error.code != Some(CLOSURE_RETURN) || !error.change.is_empty() {
        return None;
    }
    let before = |text: &str| vec![(Span::new(error.span.start, error.span.start), text.to_string())];
    Some([
        Fix { title: "Give it back with `return`".to_string(), safe: true, edits: before("return ") },
        Fix { title: "Leave its value out with `let _ =`".to_string(), safe: false, edits: before("let _ = ") },
    ])
}

fn without_lines(mut tokens: Vec<Token>) -> Vec<Token> {
    tokens.retain(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof));
    tokens
}

/// True if a module is the one of the opened file, or needs it.
pub fn leads_back(project: &Project, module: usize) -> bool {
    leads_to(project, module, |other| other == 0)
}

/// True if a module is one of these others, or needs one of them.
pub fn leads_to(project: &Project, module: usize, is_there: impl Fn(usize) -> bool) -> bool {
    let mut seen = vec![false; project.modules.len()];
    let mut left = vec![module];
    while let Some(module) = left.pop() {
        if is_there(module) {
            return true;
        }
        if !std::mem::replace(&mut seen[module], true) {
            let files = project.modules[module].files.iter();
            left.extend(files.flat_map(|&f| project.files[f].imports.iter().flatten()));
        }
    }
    false
}

/// The imports of the opened file that lead back to its own module. The project reports a circle only
/// once, in the last file on the way.
fn circles(project: &Project) -> Vec<Lint> {
    let file = &project.files[0];
    let imports = file.program.imports.iter().zip(&file.imports);
    let circles = imports.filter(|(_, module)| module.is_some_and(|m| leads_back(project, m)));
    let lint = |path: &str, span: Span| {
        let own = project.modules[0].shown();
        let message = format!("import cycle: \"{path}\" leads back to \"{own}\"");
        Lint::error(
            "import",
            Diagnostic::error(message, span).with_code("import-cycle"),
        )
    };
    circles
        .map(|(import, _)| lint(&import.path.name, import.span))
        .collect()
}

/// Two `impl`s for the same trait and type can be in modules that don't know each other, so that neither file shows
/// it. The first file that needs both of them does, at its import.
fn two_impls(project: &Project, error: &Diagnostic) -> Option<Lint> {
    if error.code != Some("duplicate-impl") {
        return None;
    }
    let module = |span: Span| project.file_at(span.start).module;
    let first = error.labels.iter().find(|l| l.span != error.span)?;
    let (one, other) = (module(error.span), module(first.span));
    let file = &project.files[0];
    let needs = |import: usize, module: usize| leads_to(project, import, |other| other == module);
    if file
        .imports
        .iter()
        .flatten()
        .any(|&m| needs(m, one) && needs(m, other))
    {
        return None;
    }
    let mut imports = file.program.imports.iter().zip(&file.imports);
    let (import, _) = imports.find(|(_, m)| m.is_some_and(|m| needs(m, one)))?;
    let mut shown = error
        .clone()
        .with_label(error.span, "the second one is here");
    shown.span = import.path.span;
    Some(Lint::error("error", shown))
}

/// The types and functions of the opened file that another file of its module has too. The project
/// reports this only once, in the file that it reads last, and the opened file is always the first.
fn duplicates(project: &Project) -> Vec<Lint> {
    let declared = |file: &LoadedFile| -> Vec<(&'static str, Ident)> {
        let items = file.program.items.iter().filter_map(|item| match item {
            Item::Struct(s) => Some(("type", s.name.clone())),
            Item::Enum(e) => Some(("type", e.name.clone())),
            Item::Fn(f) => Some(("function", f.name.clone())),
            Item::Const(c) => Some(("constant", c.name.clone())),
            Item::Trait(t) => Some(("type", t.name.clone())),
            Item::Test(_) | Item::Extern(_) | Item::Impl(_) => None,
        });
        items.collect()
    };
    let others = project.files[1..].iter().filter(|file| file.module == 0);
    let others: Vec<_> = others.flat_map(declared).collect();
    let own = declared(&project.files[0]).into_iter();
    own.filter_map(|(kind, name)| {
        let is_same = |other: &&(&str, Ident)| other.0 == kind && other.1.name == name.name;
        let (_, other) = others.iter().find(is_same)?;
        let message = format!("there are two {kind}s called `{}`", name.name);
        let error = Diagnostic::error(message, name.span)
            .with_code("duplicate-declaration")
            .with_label(other.span, "also defined here");
        Some(Lint::error("error", error))
    })
    .collect()
}

/// True for a file with syntax errors, or one that can't be opened.
pub fn is_broken(file: &LoadedFile) -> bool {
    let src = &file.source.src;
    let parses = || {
        lexer::lex(src)
            .and_then(|tokens| parser::parse(&tokens))
            .is_ok()
    };
    // A file with only a wrong import can still be used.
    !file.errors.is_empty() && (src.is_empty() || !parses())
}

/// The fixes for characters that nobody can see, with the place that each one is about.
pub fn invisible<'a>(src: &'a str, errors: &'a [Diagnostic]) -> impl Iterator<Item = (Span, Fix)> + 'a {
    errors.iter().filter_map(|error| {
        let (title, edits) = lexer::made_visible(src, error)?;
        let fix = Fix {
            title,
            safe: true,
            edits,
        };
        Some((error.span, fix))
    })
}

/// The only thing to say about a file with imports that isn't saved: nothing that it imports is known.
pub fn not_saved(import: &Import) -> Lint {
    let message = "this file has to be saved before its imports can be found";
    Lint::error("import", Diagnostic::error(message, import.span))
}

/// Says that a file can't be checked because of a mistake in another one. This is shown at the import
/// that leads there, or at the start of the file.
fn blocked_by(project: &Project, broken: &LoadedFile) -> Lint {
    let file = &project.files[0];
    let mut imports = file.program.imports.iter().zip(&file.imports);
    let import = imports.find(|(_, module)| **module == Some(broken.module));
    let error = &broken.errors[0];
    let (line, _) = broken.source.line_col(error.span.start - broken.start);
    let path = project.in_library(broken);
    let path = path.unwrap_or_else(|| broken.path.strip_prefix(&project.top).unwrap_or(&broken.path).to_path_buf());
    let message = format!("this can't be checked until `{}` is fixed", path.display());
    let span = import.map_or(Span::new(0, 0), |(import, _)| import.path.span);
    let mut blocked =
        Diagnostic::error(message, span).with_note(format!("line {line} there: {}", error.message));
    // A file that can't be opened has nothing to show.
    if !broken.source.src.is_empty() {
        blocked = blocked.with_label(error.span, "this has to be fixed first");
    }
    Lint::error("import", blocked)
}

/// Adds the errors in this file to what the analysis found. `is_known` is false if a mistake in
/// another file can hide more errors in this one.
fn with_errors(
    src: &str,
    program: &Program,
    analysis: &Analysis,
    errors: Vec<Diagnostic>,
    is_known: bool,
) -> Vec<Lint> {
    let (mut advice, mut lints): (Vec<Lint>, Vec<Lint>) = analysis
        .lints
        .iter()
        .cloned()
        .partition(|l| l.severity == Severity::Error);
    remove_early_mut_advice(program, &errors, is_known, &mut lints);
    lints.extend(lists::advice(program, analysis));
    // The copies come first. What to do with them is only clear when all of them are there.
    if errors.iter().all(|error| error.code != Some("missing-copy")) {
        lints.extend(copies::advice(program, analysis));
    }
    lints.extend(maps::advice(src, program, analysis));
    lints.extend(senders::advice(program, analysis));
    lints.extend(old_names::advice(src, analysis));
    lints.extend(endless::advice(program, analysis));
    lints.extend(json_texts::advice(program, analysis));
    lints.extend(old_json::advice(src, program, analysis));
    remove_allowed(src, &mut lints);
    let lines = lexer::lex_with_recovery(src).0;
    let comments = comments(src, &lines);
    // What a comment says about the block would be lost, or be in the wrong place.
    let has_comment = |at: Span| comments.iter().any(|c| at.start <= c.start && c.start < at.end);
    lints.retain(|l| l.rule != "long-else" || !has_comment(l.span));
    for lint in lints.iter_mut().filter(|l| l.rule == "long-else") {
        let whole = lint.span;
        for (span, text) in lint.fix.iter_mut().flat_map(|fix| &mut fix.edits) {
            *text = src[span.start..span.end].to_string();
            *span = whole;
        }
    }
    let tokens = without_lines(lines.clone());
    let repair = Repair {
        src,
        program,
        analysis,
        tokens: &tokens,
    };
    for diag in errors {
        let (start, end) = (diag.span.start, diag.span.end);
        // A `let mut` only helps if the compiler asks for it. It doesn't if a `&` is in the way, and both
        // can have the same code.
        let needs_mut = checker::WITHOUT_MUT.iter().any(|end| diag.message.ends_with(end));
        let fits = |l: &Lint| l.rule != "not-mutable" || l.fix.is_none() || needs_mut;
        // The checker marks the place in the function that needs the `return`.
        let is_missing = |l: &Lint| {
            let is_in = l.span.start <= start && end <= l.span.end;
            is_in && l.rule == "missing-return" && diag.code == Some("missing-return")
        };
        let closest = advice
            .iter()
            .enumerate()
            .filter(|(_, l)| (l.span.start == start || l.span.end == end) && fits(l) || is_missing(l))
            .min_by_key(|(_, l)| l.span.start.abs_diff(start) + l.span.end.abs_diff(end))
            .map(|(i, _)| i);
        // What the checker says about a `from` is exact, so other advice for the same place is about
        // something else.
        let from_fix = fix_from(program, &diag);
        let closest = closest.filter(|_| from_fix.is_none());
        let found = closest.map(|i| advice.remove(i));
        let repairs = repair.for_error(&diag);
        // A repair knows more about the program around it, and has better words.
        let change = change_of(&diag).filter(|_| repairs.is_empty());
        let both = value_or_not(&diag);
        let mut lint = Lint::error("error", diag);
        if let Some(found) = found {
            lint.rule = found.rule;
            // A help with a line to copy is better.
            if change.is_none() {
                lint.help = found.help.or(lint.help);
            }
            lint.fix = found.fix;
        }
        if let ("missing-arm", Some(fix)) = (lint.rule, &mut lint.fix) {
            repair.fill_arms(lint.span, fix);
        }
        let ref_fix = fix_extra_ref(&tokens, &lint);
        lint.fix = lint.fix.or(from_fix).or(ref_fix).or(change);
        lint.more = repairs;
        if let Some(ways) = both {
            lint.more.splice(0..0, ways);
        }
        if lint.fix.is_none() && !lint.more.is_empty() {
            lint.fix = Some(lint.more.remove(0));
        }
        // Both can know the same answer.
        lint.notes.retain(|note| lint.help.as_ref() != Some(note));
        lints.push(lint);
    }
    lints.sort_by_key(|l| (l.span.start, l.span.end));
    let removal = |l: &Lint| {
        let item = unused_item(program, l)?;
        Some(remove_item(src, item, l.span, &comments))
    };
    let removals: Vec<Option<Fix>> = lints.iter().map(removal).collect();
    for lint in lints.iter_mut().filter(|l| l.rule == "split-character") {
        finish_slice(src, &lines, lint);
    }
    for lint in &mut lints {
        lint.fix = lint.fix.take().and_then(|fix| aimed(src, &tokens, fix));
        let more = std::mem::take(&mut lint.more).into_iter();
        lint.more = more.filter_map(|fix| aimed(src, &tokens, fix)).collect();
    }
    for (lint, fix) in lints.iter_mut().zip(removals) {
        lint.fix = lint.fix.take().or(fix);
    }
    lints
}

/// After `grow(&xs)`, which has to be `grow(&mut xs)`, `xs` does need its `mut`. So the advice to remove
/// it has to wait until no error is left that can be about it.
fn remove_early_mut_advice(
    program: &Program,
    errors: &[Diagnostic],
    is_known: bool,
    lints: &mut Vec<Lint>,
) {
    let wrong = errors.iter().map(|e| body_with(&program.items, e));
    let wrong: Option<Vec<Span>> = wrong.collect::<Option<_>>().filter(|_| is_known);
    let is_sure = |at: Span| {
        let is_in = |body: &Span| body.start <= at.start && at.end <= body.end;
        wrong.as_ref().is_some_and(|all| !all.iter().any(is_in))
    };
    lints.retain(|lint| lint.rule != "unused-mut" || is_sure(lint.span));
}

/// The function or test with this error in its body. It is None if other functions can be wrong too: a
/// mistake in a signature or a type can hide more of them, and one in generic code is only shown with
/// the first call that leads to it.
fn body_with<'a>(items: impl IntoIterator<Item = &'a Item>, error: &Diagnostic) -> Option<Span> {
    let bodies = |item: &Item| -> Vec<Span> {
        let params = match item {
            Item::Struct(s) => &s.type_params[..],
            Item::Enum(e) => &e.type_params,
            Item::Test(test) => return vec![test.body.span],
            Item::Impl(i) => &i.type_params,
            Item::Fn(_) | Item::Const(_) | Item::Extern(_) | Item::Trait(_) => &[],
        };
        let functions = item.functions().iter();
        let functions = functions.filter(|f| params.is_empty() && f.type_params.is_empty());
        functions.map(|f| f.body.span).collect()
    };
    let mut bodies = items.into_iter().flat_map(bodies);
    let is_inside = |b: &Span| b.start <= error.span.start && error.span.end <= b.end;
    bodies.find(is_inside)
}

/// The function or constant that nothing uses.
fn unused_item(program: &Program, lint: &Lint) -> Option<Span> {
    match lint.rule {
        "unused-function" => {
            let mut functions = program.items.iter().flat_map(Item::functions);
            functions.find(|f| f.name.span == lint.span).map(|f| f.span)
        }
        "unused-constant" => program.items.iter().find_map(|item| match item {
            Item::Const(c) if c.name.span == lint.span => Some(c.span),
            _ => None,
        }),
        _ => None,
    }
}

/// Takes away an item with the comment above it.
fn remove_item(src: &str, item: Span, name: Span, comments: &[Comment]) -> Fix {
    Fix {
        title: format!("Remove `{}`", &src[name.start..name.end]),
        safe: false,
        edits: vec![(with_its_lines(src, item, comments), String::new())],
    }
}

/// A declaration with the comment above it and one of the empty lines around it. If there is something
/// else on its line, this is only the declaration.
fn with_its_lines(src: &str, item: Span, comments: &[Comment]) -> Span {
    let is_blank = |text: &str| text.trim().is_empty();
    let line_start = |at: usize| src[..at].rfind('\n').map_or(0, |i| i + 1);
    let line_end = |at: usize| src[at..].find('\n').map_or(src.len(), |i| at + i + 1);
    let after = src[item.end..].trim_start_matches([' ', '\t', ';']);
    let mut end = src.len() - after.len();
    let mut start = line_start(item.start);
    let rest = &src[end..line_end(end)];
    if !is_blank(&src[start..item.start]) || !(is_blank(rest) || rest.starts_with("//")) {
        return Span::new(item.start, end);
    }
    end = line_end(end);
    let line_above = |at: usize| {
        at.checked_sub(1)
            .map(|end| (line_start(end), &src[line_start(end)..at]))
    };
    // A line inside of a `/* */` comment can start with `//` too, but no comment starts there.
    let is_comment = |(above, line): &(usize, &str)| {
        let start = above + line.len() - line.trim_start().len();
        comments.iter().any(|c| c.is_line && c.start == start)
    };
    while let Some((above, _)) = line_above(start).filter(is_comment) {
        start = above;
    }
    let is_first =
        line_above(start).is_none_or(|(_, l)| is_blank(l) || l.trim_end().ends_with('{'));
    while is_first && end < src.len() && is_blank(&src[end..line_end(end)]) {
        end = line_end(end);
    }
    if end == src.len() || src[end..].trim_start().starts_with('}') {
        while let Some((above, _)) = line_above(start).filter(|l| is_blank(l.1)) {
            start = above;
        }
    }
    Span::new(start, end)
}

/// Shows what to write in place of `text[i..i + 1]`, which is `(text.slice(i, i + 1) else "")`.
fn finish_slice(src: &str, tokens: &[Token], lint: &mut Lint) {
    let Some(fix) = &mut lint.fix else {
        return;
    };
    // The parentheses aren't needed for a whole argument, or for all that comes after `=` or `return`.
    let at = tokens.partition_point(|t| t.span.start < lint.span.start);
    let before = at.checked_sub(1).map(|i| &tokens[i].kind);
    let is_inside = |t: &&Token| t.span.start < lint.span.end;
    let mut after = tokens[at..].iter().skip_while(is_inside).map(|t| &t.kind);
    let starts = matches!(
        before,
        Some(TokenKind::LParen | TokenKind::Comma | TokenKind::Eq | TokenKind::Return)
    );
    let ends = match after.next() {
        // A `.method()` on the next line is for the slice, and not for the `""`.
        Some(TokenKind::Newline) => after.next() != Some(&TokenKind::Dot),
        Some(TokenKind::RParen | TokenKind::RBrace | TokenKind::Comma | TokenKind::Semicolon) => {
            true
        }
        _ => false,
    };
    if starts && ends {
        fix.edits.retain(|(_, text)| text != "(");
        for (_, text) in &mut fix.edits {
            *text = text.replace("else \"\")", "else \"\"");
        }
    }
    let start = lint.span.start;
    let edits = fix.edits.iter().cloned();
    let inside = edits.map(|(s, text)| (Span::new(s.start - start, s.end - start), text));
    let new = apply(&src[start..lint.span.end], inside.collect());
    if !new.contains('\n') {
        lint.help = Some(format!("write `{new}`, which gives `\"\"` there"));
    }
}

/// The `&` in `= &xs[1..]`: the space in front of it belongs to what comes after it.
fn before_a_value(gone: &str, after: &str) -> bool {
    gone.ends_with(['&', '*', '-', '!', '(']) && !after.starts_with(char::is_whitespace)
}

/// The fix with edits that leave the comments and the parentheses alone, if that works.
fn aimed(src: &str, tokens: &[Token], mut fix: Fix) -> Option<Fix> {
    // Nothing can go around a comment in the middle of two texts that become one.
    if fix.edits.iter().any(|(span, _)| cuts_a_word(tokens, *span) && !has_only_spaces(src, tokens, *span)) {
        return None;
    }
    let has_lines = |(span, _): &(Span, String)| src[span.start..span.end].contains('\n');
    let is_long = fix.edits.iter().any(has_lines);
    let pairs = pairs_of_braces(tokens, &fix.edits);
    let edits = fix.edits.into_iter();
    let edits = edits.flat_map(|(span, text)| aim(src, tokens, span, text, &pairs));
    fix.edits = edits.collect();
    // A comment stays where it is, and what is left of these lines may not work with it there.
    let parses = |src: &str| lexer::lex(src).and_then(|t| parser::parse(&t)).is_ok();
    (!is_long || parses(&apply(src, fix.edits.clone()))).then_some(fix)
}

/// Where the `{` and `}` start that belong together and are both taken away, each by an edit of its own: in the change from
/// `|x| { x * 2 }` to `|x| x * 2`.
fn pairs_of_braces(tokens: &[Token], edits: &[(Span, String)]) -> Vec<usize> {
    let is_gone = |t: &Token| edits.iter().any(|(span, text)| text.is_empty() && span.start <= t.span.start && t.span.end <= span.end);
    let (mut open, mut pairs) = (Vec::new(), Vec::new());
    for token in tokens {
        match token.kind {
            TokenKind::LBrace => open.push(token),
            TokenKind::RBrace => {
                if let Some(start) = open.pop().filter(|start| is_gone(start) && is_gone(token)) {
                    pairs.extend([start.span.start, token.span.start]);
                }
            }
            _ => {}
        }
    }
    pairs
}

/// Whether an edit starts or ends in the middle of a word or a text. For `"a" + "b"`, that is the edit from the end of the `a`
/// to the start of the `b`.
fn cuts_a_word(tokens: &[Token], edit: Span) -> bool {
    let is_inside = |at: usize| {
        let i = tokens.partition_point(|t| t.span.end <= at);
        tokens.get(i).is_some_and(|t| t.span.start < at)
    };
    is_inside(edit.start) || is_inside(edit.end)
}

/// Whether there is no comment between the words of an edit.
fn has_only_spaces(src: &str, tokens: &[Token], edit: Span) -> bool {
    let from = tokens.partition_point(|t| t.span.end <= edit.start);
    let to = tokens.partition_point(|t| t.span.start < edit.end);
    let mut at = edit.start;
    tokens[from..to].iter().all(|t| {
        let before = &src[at..t.span.start.max(at)];
        at = t.span.end;
        before.trim().is_empty()
    })
}

/// Limits an edit to the words it is about. The span of `(a)` has the parentheses in it, and there
/// can be a comment between any two words. Both have to stay.
fn aim(src: &str, tokens: &[Token], span: Span, mut text: String, pairs: &[usize]) -> Vec<(Span, String)> {
    let is_name = |t: &&Token| matches!(t.kind, TokenKind::Ident(_));
    let is_paren = |t: &&Token| matches!(t.kind, TokenKind::LParen | TokenKind::RParen);
    let from = tokens.partition_point(|t| t.span.start < span.start);
    if span.start == span.end {
        let mut at = span.start;
        if text == "_" {
            at = tokens[from..]
                .iter()
                .find(is_name)
                .map_or(at, |t| t.span.start);
        } else if text.starts_with('\n') {
            // A new line at the start of a block, or new arms for a `when`: after the last one, or before
            // the closing brace.
            let is_start = |t: &Token| t.kind == TokenKind::LBrace && t.span.end == at;
            let is_brace = |t: &&Token| t.kind == TokenKind::RBrace && t.span.start <= at;
            at = match tokens.iter().rfind(is_brace) {
                Some(t) if t.span.end != at && !tokens.iter().any(is_start) => t.span.start,
                _ => at,
            };
            let line = src[at..].lines().next().unwrap_or_default();
            if line.trim_start().starts_with("//") {
                at += line.len();
            }
            if text.ends_with('\n') && src[at..].lines().next().is_none_or(|l| l.trim().is_empty())
            {
                text.pop();
            }
        }
        return vec![(Span::new(at, at), text)];
    }

    // This is exact already.
    if cuts_a_word(tokens, span) {
        return vec![(span, text)];
    }
    let inside = tokens[from..].iter().take_while(|t| t.span.end <= span.end);
    let inside: Vec<&Token> = inside.collect();
    if !text.is_empty() {
        let mut words = inside.iter().filter(|t| !is_paren(t));
        // `(a)` is only the word `a`, but `a()` is more than that.
        let is_call = (inside.windows(2))
            .any(|pair| !is_paren(&pair[0]) && pair[1].kind == TokenKind::LParen);
        if let (Some(word), None, false) = (words.next(), words.next(), is_call) {
            return vec![(word.span, text)];
        }
        let gaps = inside.windows(2).map(|w| (w[0].span.end, w[1].span.start));
        let gaps = gaps.chain(inside.first().map(|t| (span.start, t.span.start)));
        if gaps.into_iter().all(|(a, b)| src[a..b].trim().is_empty()) {
            return vec![(span, text)];
        }
    }

    // A bracket whose partner is outside the span belongs to the code around it, unless the same fix takes both away.
    let mut open = Vec::new();
    let mut keep = Vec::new();
    for (i, token) in inside.iter().enumerate() {
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => open.push(i),
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if open.pop().is_none() {
                    keep.push(i);
                }
            }
            _ => {}
        }
    }
    keep.extend(open);
    keep.retain(|i| !pairs.contains(&inside[*i].span.start));

    // Join the words that have only spaces between them, then take one side's spaces along.
    let mut gone: Vec<Span> = Vec::new();
    for (_, token) in inside.iter().enumerate().filter(|(i, _)| !keep.contains(i)) {
        match gone.last_mut() {
            Some(last) if src[last.end..token.span.start].trim().is_empty() => {
                last.end = token.span.end;
            }
            _ => gone.push(token.span),
        }
    }
    let spaces = |c: char| c == ' ' || c == '\t';
    let whole = span;
    for span in &mut gone {
        // In `if false ==`, the value can be on the next line. It can't stay there without the `==`.
        if span.end < whole.end && src[span.end..whole.end].trim().is_empty() {
            span.end = whole.end;
            continue;
        }
        let after = &src[span.end..];
        let before = &src[..span.start];
        if src[span.start..span.end].starts_with(',') && !after.is_empty() {
            // The space in front of the `}` in `{ a, b }` stays.
            continue;
        }
        if after.starts_with(spaces) {
            span.end += after.len() - after.trim_start_matches(spaces).len();
        } else if !before_a_value(&src[span.start..span.end], after) {
            span.start = before.trim_end_matches(spaces).len();
        }
    }
    // An import, or a name in one, takes its line with it if nothing else is on that line. Imports
    // come before everything else in a file.
    let starts_item = |t: &Token| {
        use TokenKind::{Enum, Fn, Ident, Pub, Struct};
        matches!(t.kind, Pub | Struct | Enum | Fn)
            || matches!(&t.kind, Ident(word) if word == "const" || word == "test")
    };
    if !tokens.iter().take(from + 1).any(starts_item) {
        for span in &mut gone {
            let start = src[..span.start].rfind('\n').map_or(0, |i| i + 1);
            let end = src[span.end..]
                .find('\n')
                .map_or(src.len(), |i| span.end + i + 1);
            let is_blank = |text: &str| text.trim().is_empty();
            if is_blank(&src[start..span.start]) && is_blank(&src[span.end..end]) {
                *span = Span::new(start, end);
            }
        }
    }
    let mut edits: Vec<(Span, String)> = gone.into_iter().map(|s| (s, String::new())).collect();
    if !text.is_empty() {
        edits.insert(0, (Span::new(span.start, span.start), text));
    }
    edits
}

/// One `from` in a function's first line: where it goes, where it ends now, and its sources.
struct Clause<'a> {
    after: usize,
    paths: &'a [FromPath],
}

impl Clause<'_> {
    /// Replaces the whole ` from ...`, or takes it away if there is nothing left to name.
    fn rewrite(&self, title: String, sources: &[String]) -> Fix {
        let end = self.paths.last().map_or(self.after, |p| p.span.end);
        let text = match sources {
            [] => String::new(),
            _ => format!(" from {}", sources.join(", ")),
        };
        Fix {
            title,
            safe: false,
            edits: vec![(Span::new(self.after, end), text)],
        }
    }
}

/// `&xs[1..]`, where `xs[1..]` is a pointer already.
fn fix_extra_ref(tokens: &[Token], lint: &Lint) -> Option<Fix> {
    if lint.code != Some("extra-ref") {
        return None;
    }
    // In `(&xs[1..])`, the place of the mistake starts at the parenthesis.
    let from = tokens.partition_point(|t| t.span.start < lint.span.start);
    let is_open = |t: &&Token| t.kind == TokenKind::LParen;
    let first = tokens[from..].iter().find(|t| !is_open(t))?;
    (first.kind == TokenKind::Amp).then(|| Fix {
        title: "Remove the `&`".to_string(),
        safe: true,
        edits: vec![(first.span, String::new())],
    })
}

/// The checker's messages about `from` say exactly what to write, so this turns them into an edit.
fn fix_from(program: &Program, diag: &Diagnostic) -> Option<Fix> {
    let inside = |f: &&FnDecl| f.span.start <= diag.span.start && diag.span.end <= f.span.end;
    let f = program
        .items
        .iter()
        .flat_map(Item::written_functions)
        .find(inside)?;
    let results = [
        ("->", &f.return_type, &f.return_from),
        ("fails", &f.error_type, &f.error_from),
    ];
    let result = |word: &str| {
        let (_, ty, paths) = results.into_iter().find(|r| word.starts_with(r.0))?;
        let after = ty.as_ref()?.span.end;
        Some(Clause { after, paths })
    };
    let param = |i: usize| Clause {
        after: f.params[i].ty.span.end,
        paths: &f.params[i].from,
    };
    // The code at the very end of the help: "update the signature to `-> &str from a, b`".
    let help = diag.help.as_deref().unwrap_or_default();
    let code = help
        .strip_suffix('`')
        .and_then(|help| help.rsplit_once('`'));
    let code = code.map_or("", |(_, code)| code);

    if let Some((before, sources)) = code.rsplit_once(" from ") {
        let clause = result(before).or_else(|| {
            let name = match before {
                "self" | "&mut self" => "self",
                _ => before.split(':').next()?,
            };
            Some(param(f.params.iter().position(|p| p.name.name == name)?))
        })?;
        let title = format!("Write `from {sources}`");
        let sources: Vec<String> = sources.split(", ").map(String::from).collect();
        return Some(clause.rewrite(title, &sources));
    }

    // The rest are about one source, or about a `from` that shouldn't be there.
    let mut clauses: Vec<Clause> = (0..f.params.len()).map(param).collect();
    clauses.extend(["->", "fails"].into_iter().filter_map(result));
    let (clause, bad) = clauses.into_iter().find_map(|clause| {
        let bad = clause.paths.iter().position(|p| p.span == diag.span)?;
        Some((clause, bad))
    })?;
    let mut sources: Vec<String> = clause.paths.iter().map(FromPath::to_string).collect();
    if let Some(shorter) = code.strip_prefix("from ") {
        sources[bad] = shorter.to_string();
        return Some(clause.rewrite(format!("Change to `{shorter}`"), &sources));
    }
    if diag.code == Some("from-not-mutable") {
        return Some(clause.rewrite("Remove this `from`".to_string(), &[]));
    }
    if matches!(
        diag.code,
        Some("from-own-borrow" | "from-twice" | "from-cannot-hold")
    ) {
        let source = sources.remove(bad);
        let title = match sources.is_empty() {
            true => "Remove this `from`".to_string(),
            false => format!("Remove `{source}`"),
        };
        return Some(clause.rewrite(title, &sources));
    }
    None
}

/// `// lint: allow(rule)` switches a warning off for its own line and the line below. Two rules are
/// written `allow(one, two)`.
fn remove_allowed(src: &str, lints: &mut Vec<Lint>) {
    if !src.contains("lint: allow(") {
        return;
    }
    // The same words inside a string are just text.
    let tokens = lexer::lex_with_recovery(src).0;
    let in_text = |at: usize| {
        let i = tokens.partition_point(|t| t.span.end <= at);
        tokens.get(i).is_some_and(|t| t.span.start < at)
    };
    let mut allowed: Vec<(usize, &str)> = Vec::new();
    for (at, start) in src.match_indices("// lint: allow(") {
        let rest = src[at + start.len()..].lines().next();
        if let Some((rules, _)) = rest.and_then(|r| r.split_once(')'))
            && !in_text(at)
        {
            let line = src[..at].matches('\n').count();
            allowed.extend(rules.split(',').map(|rule| (line, rule.trim())));
        }
    }
    let allows = |line: usize, rule: &str| allowed.contains(&(line, rule));
    lints.retain(|lint| {
        let line = src[..lint.span.start].matches('\n').count();
        let above = line > 0 && allows(line - 1, lint.rule);
        !above && !allows(line, lint.rule)
    });
}

/// What `kraken lint` found in one file.
#[derive(Default)]
pub struct Report {
    pub text: String,
    /// The same problems for `--error-format=json`.
    pub json: Vec<Json>,
    pub errors: usize,
    pub warnings: usize,
    /// How many of these `--fix` can fix, and how many it did fix.
    pub fixable: usize,
    pub fixed: usize,
    /// A library of the project can't be used, so every file has this same report.
    pub is_for_project: bool,
}

impl Report {
    /// For a file that can't be read or written.
    fn failed(failure: &Failure) -> Self {
        Self {
            text: format!("{}\n", failure.render()),
            json: vec![failure.to_json()],
            errors: 1,
            ..Self::default()
        }
    }
}

/// Puts the invisible characters in a file right, and returns how many there were. This comes before `run`,
/// for all files, because a file can't be checked as long as another one that it uses can't be read.
pub fn put_characters_right(path: &str) -> usize {
    let Ok(src) = fs::read_to_string(path) else {
        return 0;
    };
    match lexer::repair(&src, &lexer::lex_with_recovery(&src).1) {
        // If the file can't be written, `run` says so.
        lexer::Repair::Works(text, count) if fs::write(path, &text).is_ok() => count,
        _ => 0,
    }
}

/// What is wrong in the first file of a project.
fn lints_of(project: &Project) -> Vec<Lint> {
    let analysis = Analysis::of_project(project, &project.files[0].program, |f| f.module == 0);
    check_project(project, &analysis)
}

/// The same as text, without colours.
pub fn in_first_file(project: &Project) -> Vec<String> {
    lints_of(project).iter().map(|lint| render(lint, project, &Style { color: false })).collect()
}

/// Checks a file together with the files that it uses, and fixes it first if `fix` is true. The report
/// is only about this file, because every other file gets its own.
pub fn run(path: &str, fix: bool, style: &Style) -> Report {
    let mut report = Report::default();
    let mut project = match modules::load(Path::new(path), &Unsaved::new()) {
        Ok(project) => project,
        Err(err) => return Report::failed(&Failure::unreadable(path, &err)),
    };
    // Nothing in the project can be built, so this counts for every file, also for one that uses no library.
    if let Some(problem) = &project.library_problem {
        report.text = format!("{}\n", problem.render(style).trim_end());
        report.json = problem.to_json();
        report.errors = 1;
        report.is_for_project = true;
        return report;
    }
    if fix {
        let src = &project.files[0].source.src;
        let errors = lexer::lex_with_recovery(src).1;
        let (src, count) = match lexer::repair(src, &errors) {
            lexer::Repair::Works(new, count) => (new, count),
            _ => (src.clone(), 0),
        };
        let fixed = fix_all(&src, |text| {
            let unsaved = Unsaved::from([(PathBuf::from(path), text.to_string())]);
            match modules::load(Path::new(path), &unsaved) {
                Ok(project) if !is_broken(&project.files[0]) => Ok(lints_of(&project)),
                _ => Err(Vec::new()),
            }
        });
        let (text, more) = fixed.unwrap_or((src, 0));
        let n = count + more;
        if n > 0 {
            if let Err(err) = fs::write(path, &text) {
                let message = format!("could not write `{path}`: {}", why(&err));
                return Report::failed(&Failure::new("unwritable-file", message).in_file(path));
            }
            report.fixed = n;
            if let Ok(new) = modules::load(Path::new(path), &Unsaved::new()) {
                project = new;
            }
        }
    }
    let file = &project.files[0];
    for error in &file.errors {
        report
            .json
            .push(to_json(error, Severity::Error, None, &project));
        let error = project.render_with(error, style);
        report.text.push_str(&format!("{error}\n\n"));
    }
    report.errors = file.errors.len();
    if is_broken(file) {
        return report;
    }
    for lint in lints_of(&project) {
        match lint.severity {
            Severity::Error => report.errors += 1,
            Severity::Warning => report.warnings += 1,
        }
        report.fixable += usize::from(lint.fix.as_ref().is_some_and(|f| f.safe));
        let rule = (lint.severity == Severity::Warning).then_some(lint.rule);
        report.json.push(to_json(
            &as_diagnostic(&lint),
            lint.severity,
            rule,
            &project,
        ));
        report.text.push_str(&render(&lint, &project, style));
        report.text.push('\n');
    }
    report
}

/// Applies every safe fix, and repeats while that uncovers more. Returns the new text and the
/// number of fixes.
fn fix_all(
    src: &str,
    check: impl Fn(&str) -> Result<Vec<Lint>, Vec<Diagnostic>>,
) -> Result<(String, usize), Vec<Diagnostic>> {
    let is_formatted = format_source(src).is_ok_and(|new| new == src);
    let mut text = src.to_string();
    let mut total = 0;
    let has_errors = |lints: &[Lint]| lints.iter().any(|lint| lint.severity == Severity::Error);
    for _ in 0..10 {
        let mut edits: Vec<(Span, String)> = Vec::new();
        let mut applied = 0;
        let lints = check(&text)?;
        let was_right = !has_errors(&lints);
        let (of_json, others): (Vec<_>, Vec<_>) = lints.into_iter().partition(|lint| lint.rule == old_json::RULE);
        let mut add = |edits: &mut Vec<(Span, String)>, fix: &Fix| {
            let overlaps = fix.edits.iter().any(|(new, _)| {
                edits
                    .iter()
                    .any(|(old, _)| new.start <= old.end && old.start <= new.end)
            });
            let fits = fix.safe && !overlaps;
            if fits {
                edits.extend(fix.edits.iter().cloned());
                applied += 1;
            }
            fits
        };
        for fix in others.iter().filter_map(|lint| lint.fix.as_ref()) {
            add(&mut edits, fix);
        }
        // The short form of JSON is another program for the checker. If that one isn't right, only those stay that are. While
        // there are errors, nobody can tell, so the JSON stays as it is until the others are repaired.
        let of_json: Vec<&Fix> = of_json.iter().filter_map(|lint| lint.fix.as_ref()).filter(|_| was_right).collect();
        let before = edits.clone();
        let taken: Vec<&Fix> = of_json.into_iter().filter(|fix| add(&mut edits, fix)).collect();
        let is_right = |edits: &[(Span, String)]| check(&apply(&text, edits.to_vec())).is_ok_and(|lints| !has_errors(&lints));
        if !taken.is_empty() && !is_right(&edits) {
            applied -= taken.len();
            edits = before;
            for fix in taken {
                let more = [edits.as_slice(), fix.edits.as_slice()].concat();
                if is_right(&more) {
                    edits = more;
                    applied += 1;
                }
            }
        }
        if applied == 0 {
            break;
        }
        let next = apply(&text, edits);
        if lexer::lex(&next).and_then(|t| parser::parse(&t)).is_err() {
            break;
        }
        text = next;
        total += applied;
    }
    // A fix can leave an empty line behind, or a list that fits on one line now.
    if is_formatted && total > 0 {
        text = format_source(&text).unwrap_or(text);
    }
    Ok((text, total))
}

pub fn apply(src: &str, mut edits: Vec<(Span, String)>) -> String {
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let mut out = String::with_capacity(src.len());
    let mut pos = 0;
    for (span, text) in edits {
        out.push_str(&src[pos..span.start]);
        out.push_str(&text);
        pos = span.end;
    }
    out.push_str(&src[pos..]);
    out
}

// -------------------------------------------------------------------------------------------------
// Printing in the terminal
// -------------------------------------------------------------------------------------------------

/// Terminal colours, or nothing when the output isn't a terminal.
pub struct Style {
    pub color: bool,
}

impl Style {
    fn paint(&self, code: &str, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    pub fn error(&self, text: &str) -> String {
        self.paint("1;38;5;203", text)
    }

    pub fn warning(&self, text: &str) -> String {
        self.paint("1;38;5;221", text)
    }

    pub fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    pub fn quiet(&self, text: &str) -> String {
        self.paint("38;5;73", text)
    }
}

fn as_diagnostic(lint: &Lint) -> Diagnostic {
    Diagnostic {
        code: lint.code,
        labels: lint.labels.clone(),
        notes: lint.notes.clone(),
        help: lint.help.clone(),
        ..Diagnostic::error(&lint.message, lint.span)
    }
}

fn render(lint: &Lint, project: &Project, style: &Style) -> String {
    if lint.severity == Severity::Error {
        // The same as in every other command.
        return format!("{}\n", project.render_with(&as_diagnostic(lint), style));
    }
    let file = &project.files[0].source;
    let (line, col) = file.line_col(lint.span.start);
    let (end_line, end_col) = file.line_col(lint.span.end);
    let source = file.line_text(line);
    let number = line.to_string();
    let pad = " ".repeat(number.len());
    let width = if end_line == line && end_col > col {
        end_col - col
    } else {
        source
            .trim_end()
            .chars()
            .count()
            .saturating_sub(col - 1)
            .max(1)
    };
    // Tabs are kept, so the marks line up in any terminal.
    let before: String = source
        .chars()
        .take(col - 1)
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    let marks = style.warning(&"^".repeat(width));
    let bar = style.quiet("|");
    let mut out = format!(
        "{}{}\n{pad}{} {}\n{pad} {bar}\n{} {bar} {source}\n{pad} {bar} {before}{marks}\n",
        style.warning("warning"),
        style.bold(&format!(": {}", lint.message)),
        style.quiet("-->"),
        style.quiet(&format!("{}:{line}:{col}", file.name)),
        style.quiet(&number),
    );
    let sign = style.quiet("=");
    let notes = lint.notes.iter().map(|note| ("note", note));
    for (word, text) in notes.chain(lint.help.iter().map(|help| ("help", help))) {
        out.push_str(&format!("{pad} {sign} {}: {text}\n", style.bold(word)));
    }
    out.push_str(&format!("{pad} {sign} rule: {}\n", lint.rule));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lints(src: &str) -> Vec<Lint> {
        let tokens = lexer::lex(src).unwrap_or_else(|errors| panic!("{errors:?}\n{src}"));
        let program = parser::parse(&tokens).unwrap_or_else(|errors| panic!("{errors:?}\n{src}"));
        check(src, &program, &Analysis::new(&program))
    }

    /// Fixes one file by itself.
    fn fix_all(src: &str) -> Result<(String, usize), Vec<Diagnostic>> {
        super::fix_all(src, |text| {
            let program = parser::parse(&lexer::lex(text)?)?;
            Ok(check(text, &program, &Analysis::new(&program)))
        })
    }

    /// The rules a file breaks, with the text each one points at.
    fn found(src: &str) -> Vec<(&'static str, String)> {
        lints(src)
            .into_iter()
            .map(|l| (l.rule, src[l.span.start..l.span.end].to_string()))
            .collect()
    }

    /// Lints statements inside a `main` that already has a few names to use.
    fn in_main(body: &str) -> Vec<(&'static str, String)> {
        found(&format!("{PRELUDE}fn main() {{\n{body}\n}}"))
    }

    const PRELUDE: &str = "\
struct User { name: str, age: int }
struct Node { value: int, next: &mut Node? }
enum Shape { Circle(r: f64), Rect(w: f64, h: f64), Dot }
fn _show(_u: &User) {}
fn _birthday(u: &mut User) { u.age += 1 }
fn _two(_a: &mut User, _b: &User) {}
fn _area(s: &Shape) -> f64 fails &str {
    when s {
        Circle(r) { return r }
        Rect(w, h) { return w * h }
        Dot { fail \"no area\" }
    }
}
fn _find(id: int) -> User? { return id == 1 ? User(name: str(\"a\"), age: id) : none }
";

    #[track_caller]
    fn expect(body: &str, want: &[(&str, &str)]) {
        let got = in_main(body);
        let got: Vec<(&str, &str)> = got.iter().map(|(r, t)| (*r, t.as_str())).collect();
        assert_eq!(got, want, "in:\n{body}");
    }

    #[test]
    fn good_programs_are_clean() {
        assert_eq!(found(include_str!("../examples/showcase.kr")), []);
        expect("", &[]);
    }

    const CLOSES: &str = "struct Lock {
    id: int

    auto fn close(self) { print(self.id) }
}

struct Holder { lock: Lock }

struct Box[T] { val: T }

struct Tree { kids: [Tree] }

struct Shared { lock: &Lock }

enum Slot {
    Empty
    Full(lock: Lock)
}

fn make(id: int) -> Lock { return Lock(id: id) }

fn maybe(id: int) -> Lock? { return id > 1 ? make(id) : none }

fn read(id: int) -> Lock fails str {
    if id == 0 { fail str(\"zero\") }
    return make(id)
}

fn finish(lock: Lock) {}

fn all() -> int fails str {
    try read(1)
    let kept = try read(2)
    return 3
}
";

    /// The warnings for a program in which some values close themselves, with the text they are at.
    fn with_closing(body: &str) -> Vec<(&'static str, String)> {
        let src = format!("{CLOSES}\nfn main() {{\n    finish(make(all() else 0))\n{body}\n}}\n");
        let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
        let lints = check(&src, &program, &Analysis::new(&program));
        let mistake = lints.iter().find(|l| l.severity == Severity::Error);
        assert_eq!(mistake, None, "{body}");
        let lints = lints.iter();
        let inside = |l: &&Lint| l.span.start > CLOSES.len();
        let lints = lints.filter(inside);
        lints
            .map(|l| (l.rule, src[l.span.start..l.span.end].to_string()))
            .collect()
    }

    /// A value that closes itself can be there only to stay open until the end of the block.
    #[test]
    fn values_that_close_themselves_are_used() {
        for value in [
            "make(1)",
            "Holder(lock: make(1))",
            "Box(val: make(1))",
            "Box(val: Box(val: Holder(lock: make(1))))",
            "[make(1)]",
            "[1: make(1)]",
            "Slot.Full(make(1))",
            "Slot.Empty",
            "maybe(1)",
            "read(1) else { return }",
        ] {
            assert_eq!(with_closing(&format!("    let a = {value}")), [], "{value}");
        }
        for value in [
            "Box(val: 1)",
            "Tree(kids: [])",
            "make(1).id",
            "[1]",
            "Shared(lock: &b)",
            "&b",
        ] {
            let body = format!("    let b = make(1)\n    let a = {value}");
            let want = [("unused-variable", "a".to_string())];
            assert_eq!(with_closing(&body), want, "{value}");
        }
    }

    /// The compiler refuses this type, but the linter still has to come to an end.
    #[test]
    fn a_type_without_an_end_does_not_close() {
        let src = "struct Chain[T] { next: Chain[[T]]? }\nfn main() {\n    let a: Chain[int] = Chain(next: none)\n}\n";
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        let lints = Analysis::new(&program).lints;
        assert_eq!(
            lints.iter().map(|l| l.rule).collect::<Vec<_>>(),
            ["unused-variable"]
        );
    }

    /// It can stay open without being read, but `mut` still has to be there for a reason.
    #[test]
    fn mut_on_a_value_that_closes() {
        for (body, want) in [
            (
                "let mut a = make(1)",
                &[("unused-mut", "a".to_string())][..],
            ),
            (
                "let mut a = make(1)\n    print(a.id)",
                &[("unused-mut", "a".to_string())],
            ),
            ("let mut a = make(1)\n    a.id = 2", &[]),
            ("let mut a = make(1)\n    a = make(2)", &[]),
            ("let mut a = make(1)\n    let b = &mut a\n    b.id = 2", &[]),
            ("let mut _a = make(1)", &[]),
            ("let a = make(1)", &[]),
        ] {
            assert_eq!(with_closing(&format!("    {body}")), want, "{body}");
        }
        let src = format!("{CLOSES}\nfn main() {{\n    let mut a = make(1)\n}}\n");
        let after = fixed(&src, "unused-mut");
        assert!(after.ends_with("    let a = make(1)\n}\n"), "{after}");
    }

    /// What has to change in a function with an error isn't known yet.
    #[test]
    fn mut_in_a_function_with_an_error() {
        const START: &str = "fn grow(xs: &mut [int]) { xs.push(1) }\n\n";
        let muts = |src: &str| {
            let lints = lints(&format!("{START}{src}"));
            lints.iter().filter(|l| l.rule == "unused-mut").count()
        };
        for (line, want) in [
            ("grow(&mut xs)", 0),
            ("grow(&xs)", 0),
            ("grow(xs)", 0),
            ("let all = &xs\n    all.push(2)", 0),
            ("print(xs)", 1),
        ] {
            for start in ["fn main()", "test \"grows\""] {
                let src = format!("{start} {{\n    let mut xs = [1]\n    {line}\n}}\n");
                assert_eq!(muts(&src), want, "{src}");
            }
            let src = format!(
                "struct A {{\n    fn go(&self) {{\n        let mut xs = [1]\n        {line}\n    }}\n}}\n"
            );
            assert_eq!(muts(&src), want, "{src}");
        }
        for (src, want) in [
            // An error in the body of another function says nothing about this one.
            (
                "fn main() { let mut a = 1; print(a) }\nfn other() { let mut b = 1; print(b + \"\") }",
                1,
            ),
            // The compiler names only the first call that leads to a mistake in generic code.
            (
                "fn add[T](xs: T) { xs.push(1) }\nfn main() { let mut a = [1]; add(&a) }",
                0,
            ),
            (
                "fn add[T](xs: T) { xs.push(1) }\nfn main() { let mut a = [1]; add(&a) }\nfn other() { let mut b = [1]; add(&b) }",
                0,
            ),
            (
                "fn add[T](xs: T) { xs.push(1) }\nfn mid[T](x: T) { let mut a = [x]; add(&a) }\nfn main() { mid(1) }",
                0,
            ),
            (
                "fn add[T](xs: T) { xs.push(1) }\nstruct Box[T] {\n    v: T\n    fn go(&self) { let mut a = [1]; add(&a) }\n}\nfn main() { Box(v: 1).go() }",
                0,
            ),
            (
                "fn add[T](xs: T) { nope() }\nfn main() { let mut a = [1]; add(&a) }",
                0,
            ),
            (
                "struct Box[T] {\n    v: T\n    fn go(&self) { self.v.push(1) }\n}\nfn main() { let mut a = [1]; Box(v: &a).go() }",
                0,
            ),
            // Nothing is said about a call of a function with a mistake in its signature.
            (
                "fn change(n: &mut Nope) {}\nfn main() { let mut a = [1]; change(&a) }",
                0,
            ),
        ] {
            assert_eq!(muts(src), want, "{src}");
        }
    }

    /// The same for mistakes in other files.
    #[test]
    fn mut_and_errors_in_other_files() {
        const MAIN: &str =
            "import \"lib\"\n\nfn main() {\n    let mut xs = [1]\n    lib.add(&xs)\n}\n";
        for (lib, want) in [
            ("pub fn add(xs: &[int]) {}", 1),
            ("pub fn add(xs: &[int]) { nope() }", 1),
            ("pub fn add(xs: &mut [int]) {}", 0),
            ("pub fn add[T](xs: T) { xs.push(1) }", 0),
            ("pub fn add(xs: &mut Nope) {}", 0),
            ("import \"nope\"\npub fn add(xs: &mut nope.List) {}", 0),
        ] {
            let (_, lints) = lints_in_first(&[("main.kr", MAIN), ("lib.kr", lib)]);
            let found = lints.iter().filter(|l| l.rule == "unused-mut").count();
            assert_eq!(found, want, "{lib}: {lints:?}");
        }
    }

    /// `sort` compares two items on hundreds of lines.
    #[test]
    fn one_wrong_call_is_one_error() {
        let sort = "import \"std/collections\"\n\nstruct A { n: int }\n\nfn main() {\n    let mut xs = [A(n: 1)]\n    collections.sort(&mut xs)\n    collections.sort(&mut xs)\n}\n";
        let (_, lints) = lints_in_first(&[("main.kr", sort)]);
        let errors: Vec<&str> = lints.iter().map(|l| &l.message[..]).collect();
        // The compiler checks each type once, and points at the first call.
        assert_eq!(errors, ["cannot compare `A` and `A` with `<`"]);
        let place = &sort[lints[0].span.start..];
        assert!(
            place.starts_with("collections.sort(&mut xs)\n    coll"),
            "{place}"
        );
    }

    /// Nothing has to call an `auto fn close`, because it runs by itself.
    #[test]
    fn a_function_that_runs_by_itself_is_used() {
        for (start, want) in [("auto fn", &[][..]), ("fn", &["unused-function"])] {
            let src = format!("struct A {{\n    {start} close(self) {{}}\n}}\n\nfn main() {{}}\n");
            let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let lints = check(&src, &program, &Analysis::new(&program));
            let lints = lints.iter().filter(|l| l.severity == Severity::Warning);
            let rules: Vec<&str> = lints.map(|l| l.rule).collect();
            assert_eq!(rules, want, "{src}");
        }
    }

    /// Loops call `next`, and `==` calls `equals`, without naming them.
    #[test]
    fn functions_that_have_a_meaning_are_used() {
        const DOWN: &str = "struct Down {\n    n: int\n\n    fn next(&mut self) -> int? {\n        self.n -= 1\n        return self.n < 0 ? none : self.n\n    }\n}\n\nstruct Same {\n    n: int\n\n    fn equals(&self, other: &Same) -> bool { return self.n == other.n }\n}\n\n";
        let next = ("unused-function", "next".to_string());
        for (rest, want) in [
            (
                "fn main() { print(Down(n: 1).n, Same(n: 1).n) }\n",
                &[next][..],
            ),
            (
                "fn main() {\n    for x in Down(n: 1) { print(x) }\n}\n",
                &[],
            ),
            (
                "fn main() {\n    let mut d = Down(n: 1)\n    for x in &mut d { print(x) }\n}\n",
                &[],
            ),
            (
                "fn all[T](x: T) {\n    for a in x { print(a) }\n}\n\nfn main() { all(Down(n: 1)) }\n",
                &[],
            ),
        ] {
            assert_eq!(found(&format!("{DOWN}{rest}")), want, "{rest}");
        }
    }

    /// The first name of a loop has to be there, but nobody needs the second one.
    #[test]
    fn unused_names_in_loops() {
        let advice = |line: &str| -> Vec<(String, String)> {
            let src = format!(
                "fn main() {{\n    let mut m: [int: int] = [:]\n    m[1] = 2\n    {line}\n}}\n"
            );
            let after = |lint: Lint| {
                let after = apply(&src, lint.fix.expect("a fix").edits);
                (
                    lint.help.expect("some help"),
                    after.lines().nth(3).unwrap_or_default().trim().to_string(),
                )
            };
            lints(&src).into_iter().map(after).collect()
        };
        let own = |help: &str, line: &str| vec![(help.to_string(), line.to_string())];
        assert_eq!(
            advice("for k, v in &m { print(k) }"),
            own(
                "remove it, or call it `_v` if that's on purpose",
                "for k, _v in &m { print(k) }"
            )
        );
        assert_eq!(
            advice("for k, v in &m { print(v) }"),
            own(
                "call it `_k` if that's on purpose",
                "for _k, v in &m { print(v) }"
            )
        );
        assert_eq!(
            advice("for i in 0..3 { print(m.len()) }"),
            own(
                "call it `_i` if that's on purpose",
                "for _i in 0..3 { print(m.len()) }"
            )
        );
        assert_eq!(advice("for _, v in &m { print(v) }"), []);
        // The first name for a list is a number. Without it, only the items are left. Without the second one,
        // the first one would be the item.
        assert_eq!(
            advice("for i, x in [m.len()] { print(x) }"),
            own("leave it out, and the loop only gives the items", "for x in [m.len()] { print(x) }")
        );
        assert_eq!(
            advice("for i, x in [m.len()] { print(i) }"),
            own("call it `_x` if that's on purpose", "for i, _x in [m.len()] { print(i) }")
        );
        assert_eq!(advice("for i, x in [m.len()] { print(i, x) }"), []);
    }

    /// A loop holds on to what it goes over. A second list only helps where there was a first one.
    #[test]
    fn changes_inside_a_loop() {
        const DOWN: &str =
            "struct Down {\n    n: int\n\n    fn next(&mut self) -> int? { return none }\n}\n\n";
        for (line, want) in [
            (
                "let mut v = str(\"a\")\n    for x in &v { v.push(x) }",
                "a second text",
            ),
            (
                "let mut v = [1]\n    for x in &v { v = [x] }",
                "a second list",
            ),
            (
                "let mut v: [int: int] = [:]\n    for k in &v { v = [k: 1] }",
                "a second list",
            ),
            (
                "let mut v = [1]\n    for x in v[..1] { v.push(x) }",
                "a second list",
            ),
            (
                "let mut v = str(\"a\")\n    for x in v.bytes() { if x == 97 { v.push('b') } }",
                "a second text",
            ),
            (
                "let mut v = str(\"a\")\n    for x in v.bytes()[..1] { if x == 97 { v.push('b') } }",
                "a second text",
            ),
            (
                "let mut v = str(\"a\")\n    for x in v[..1].bytes() { if x == 97 { v.push('b') } }",
                "a second text",
            ),
            (
                "let mut v = str(\"a\")\n    for x in v[..1] { v.push(x) }",
                "a second text",
            ),
            (
                "let mut v = [1]\n    for x in v[..2][..1] { v.push(x) }",
                "a second list",
            ),
            (
                "let mut v = [1]\n    for x in (&v)[..1] { v.push(x) }",
                "a second list",
            ),
            (
                "let mut v = Down(n: 1)\n    for x in &mut v { v = Down(n: x) }",
                "",
            ),
        ] {
            let all = lints(&format!("{DOWN}fn main() {{\n    {line}\n}}\n"));
            let errors: Vec<&Lint> = all
                .iter()
                .filter(|l| l.severity == Severity::Error)
                .collect();
            assert_eq!(errors.len(), 1, "{line}: {errors:?}");
            let help = errors[0].help.as_deref().unwrap_or_default();
            let second = ["a second list", "a second text"];
            let found = second.into_iter().find(|part| help.contains(part));
            assert_eq!(found.unwrap_or_default(), want, "{line}: {:?}", errors[0]);
        }
        // This `bytes` makes a new list, so the loop doesn't read `v`. Here `p` is in the way.
        let own = "struct Raw {\n    n: u8\n\n    fn bytes(&self) -> [u8] { return [self.n] }\n}\n\nfn main() {\n    let mut v = Raw(n: 1)\n    let p = &v\n    for x in v.bytes() { v = Raw(n: x) }\n    print(p.n)\n}\n";
        let found = lints(own);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].rule != "changed-in-loop", "{found:?}");
    }

    /// Text can be compared with a view of text, and a loop without an end never gets further.
    #[test]
    fn endless_loops_and_text() {
        expect(
            "let a = str(\"x\")\nprint(a == \"x\", \"x\" != a, &a == a, a < \"y\")",
            &[],
        );
        expect(
            "while true { print(1) }\nprint(2)",
            &[("unreachable-code", "print(2)")],
        );
        expect(
            "while true { if _find(1).is_none() { break } }\nprint(2)",
            &[],
        );
        expect(
            "while true { for _ in 0..3 { break } }\nprint(2)",
            &[("unreachable-code", "print(2)")],
        );
        assert_eq!(
            found(
                "fn f(o: int?) -> int {\n    let a = o else {\n        while true { print(1) }\n    }\n    while true { print(a) }\n}\nfn main() { print(f(1)) }"
            ),
            []
        );
        // Taking the value through a pointer changes `o` as well, so its `mut` is needed.
        assert_eq!(
            found(
                "fn f(o: &mut (str?)) -> bool { return o.take().is_some() }\nfn main() {\n    let mut o: str? = none\n    print(f(&mut o))\n}"
            ),
            []
        );
    }

    #[test]
    fn values_that_close_right_away() {
        for value in [
            "make(1)",
            "Lock(id: 1)",
            "Holder(lock: make(1))",
            "Box(val: make(1))",
            "Slot.Full(make(1))",
            "maybe(1)",
            "read(1) else { return }",
            "read(1) else make(2)",
            "1 > (all() else 1) ? make(1) : make(2)",
            "a > 1 ? held : make(2)",
            "a > 1 ? held : a > 2 ? held : make(2)",
        ] {
            // Moving `held` more than once isn't allowed.
            let is_held = value.contains("held");
            let start = match is_held {
                true => "    let a = all() else 1\n    let held = make(5)\n",
                false => "",
            };
            for body in [
                format!("{start}    {value}"),
                format!("{start}    {value};"),
                format!("{start}    for _ in 0..3 {{ {value} }}"),
            ] {
                if is_held && body.contains("for _") {
                    continue;
                }
                let want = [("closes-right-away", value.to_string())];
                assert_eq!(with_closing(&body), want, "{body}");
            }
            let allowed = format!("{start}    // lint: allow(closes-right-away)\n    {value}");
            assert_eq!(with_closing(&allowed), [], "{value}");
        }
        for body in [
            "make(1).close()",
            "finish(make(1))",
            "let _ = make(1)",
            "let _guard = make(1)",
            "let a = if (all() else 1) > 1 { make(1) } else { make(2) }",
            "Box(val: 1)",
            "print(make(1).id)",
            "let a = make(1)\n    let _ = a",
            "let a = Holder(lock: make(1))\n    let _ = a.lock",
            // Both have been open for a while.
            "let a = make(1)\n    let b = make(2)\n    let _ = a.id > 1 ? a : b",
        ] {
            assert_eq!(with_closing(&format!("    {body}")), [], "{body}");
        }
    }

    /// A task goes on without anybody who waits for it. Other values of the library end something when they close.
    #[test]
    fn a_task_on_a_line_by_itself_goes_on() {
        let found = |code: &str| {
            let program = format!(
                "import \"std/sync\"\nimport \"std/fs\"\nimport {{ spawn as start }} from \"std/sync\"\n\n\
                 struct Job {{ task: sync.Task[int] }}\n\nstruct Both {{ task: sync.Task[int], file: fs.File }}\n\n\
                 fn work() {{ print(1) }}\n\nfn five() -> int {{ return 5 }}\n\nfn count() -> int fails str {{ return 1 }}\n\n\
                 fn begin() -> sync.Task[int] {{ return sync.spawn(|| 2) }}\n\n\
                 fn job() -> Job {{ return Job(task: begin()) }}\n\n\
                 fn both() -> Both fails str {{ return Both(task: begin(), file: try fs.open(\"a\")) }}\n\n\
                 fn main() fails str {{\n    let xs = [1, 2]\n    {code}\n    print(xs.len(), try count(), job().task.wait())\n    \
                 let two = try both()\n    print(two.task.wait())\n}}\n"
            );
            let project = crate::modules::tests::project_in(&format!("--- main.kr\n{program}"));
            let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
            let lints = check_project(&project, &analysis);
            assert!(lints.iter().all(|l| l.severity != Severity::Error), "{code}: {lints:?}");
            lints.iter().filter(|l| l.rule == "closes-right-away").count()
        };
        for goes_on in [
            "sync.spawn(work)",
            "let n = xs.len(); sync.spawn(|| print(n))",
            "sync.spawn_os[int](|| 5)",
            "sync.spawn(five)",
            "start(work)",
            "sync.spawn1(print_one, 1)\n}\n\nfn print_one(n: int) { print(n) }\n\nfn other() fails str {\n    let xs = [1]",
            "for x in &xs { sync.spawn(|| print(x)) }",
            "xs.map(|x| sync.spawn(|| x + 1))",
            "begin()",
            "job()",
        ] {
            assert_eq!(found(goes_on), 0, "{goes_on}");
        }
        for ends in ["try fs.open(\"a\")", "sync.mutex(5)", "sync.shared(5)", "try both()"] {
            assert_eq!(found(ends), 1, "{ends}");
        }
    }

    #[test]
    fn keeping_a_value_open_uses_a_new_name() {
        let fixed = |body: &str| {
            let src = format!("{CLOSES}\nfn main() {{\n{body}\n}}\n");
            let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let lints = check(&src, &program, &Analysis::new(&program));
            let closes = |l: &&Lint| l.rule == "closes-right-away" && l.span.start > CLOSES.len();
            let lint = lints.iter().find(closes).expect("a warning");
            let fix = lint.fix.as_ref().expect("a fix");
            // It changes when the value closes, so `kraken lint --fix` leaves it alone.
            assert!(!fix.safe);
            let (at, text) = &fix.edits[0];
            let line = src[at.start..].lines().next().expect("a line");
            format!("{text}{line}")
        };
        assert_eq!(fixed("    make(1)"), "let _guard = make(1)");
        assert_eq!(
            fixed("    let _guard = 1\n    let _guard2 = 2\n    make(1)"),
            "let _guard3 = make(1)"
        );
    }

    #[test]
    fn examples_in_the_design_document_have_no_warnings() {
        let design = include_str!("../DESIGN.md");
        let mut checked = 0;
        for block in design.split("```kraken\n").skip(1) {
            let code = block.split("```").next().unwrap_or_default();
            // Many examples are only part of a file, so skip the ones that aren't a program.
            let Ok(program) = lexer::lex(code).and_then(|t| parser::parse(&t)) else {
                continue;
            };
            if checker::check(&program).is_err() {
                continue;
            }
            checked += 1;
            let lints: Vec<Lint> = check(code, &program, &Analysis::new(&program))
                .into_iter()
                .filter(|l| !l.rule.starts_with("unused-"))
                // Some examples show when a value closes.
                .filter(|l| {
                    let line = code[l.span.start..].lines().next().unwrap_or_default();
                    l.rule != "closes-right-away" || !line.contains("// closes here")
                })
                .collect();
            assert_eq!(lints, [], "in:\n{code}");
        }
        assert!(checked > 0);
    }

    /// The warnings about imports in a file, and the file after `kraken lint --fix`.
    fn unused_imports(src: &str) -> (Vec<String>, String) {
        let found = lints(src);
        let found = found.iter().filter(|l| l.rule == "unused-import");
        let found = found.map(|l| {
            assert!(l.unused && l.severity == Severity::Warning);
            src[l.span.start..l.span.end].to_string()
        });
        (found.collect(), fix_all(src).expect("parses").0)
    }

    /// Without this, `kraken lint --fix` would take away what a length needs.
    #[test]
    fn a_length_uses_its_constants() {
        for used in ["fn main() { print([0; N]) }", "fn main() { let a: [int; N * 2] = [0; 4]; print(a) }", "struct _S { a: [[int; 1 + N]] }\nfn main() {}"] {
            assert_eq!(found(&format!("const N: int = 2\n{used}")), [], "{used}");
            let imported = format!("import \"sizes\"\n{}", used.replace('N', "sizes.N"));
            assert_eq!(unused_imports(&imported).0, [""; 0], "{imported}");
        }
        let not_used = found("const N: int = 2\nfn main() { print([0; 2]) }");
        assert_eq!(not_used, [("unused-constant", "N".to_string())]);
    }

    /// The same for a default value.
    #[test]
    fn a_default_value_uses_its_constants() {
        for used in ["struct _S { a: int = N }\nfn main() {}", "fn show(a: [int] = [N * 2]) { print(a) }\nfn main() { show() }"] {
            assert_eq!(found(&format!("const N: int = 2\n{used}")), [], "{used}");
            let imported = format!("import \"sizes\"\n{}", used.replace('N', "sizes.N"));
            assert_eq!(unused_imports(&imported).0, [""; 0], "{imported}");
        }
    }

    /// What is wrong with such a call is never the number of its values. For the others, the help shows what can be left out.
    #[test]
    fn a_call_can_leave_out_what_has_a_default_value() {
        let all = |call: &str| {
            let connect = "fn connect(host: &str, port: int = 8080, tls: bool = false) -> str { return f\"{host} {port} {tls}\" }";
            lints(&format!("{connect}\nfn main() {{ let n: int = {call}; print(n) }}"))
        };
        for call in ["connect(\"a\")", "connect(\"a\", tls: true)"] {
            let found: Vec<&str> = all(call).iter().map(|l| l.rule).collect();
            assert_eq!(found, ["error"], "{call}");
        }
        for call in ["Options(\"a\")", "Options(host: \"a\")", "Options(tls: true, host: \"a\")"] {
            let options = "struct Options { host: str, port: int = 8080, tls: bool = false }";
            let found = lints(&format!("{options}\nfn main() {{ let n: int = {call}; print(n) }}"));
            assert_eq!(found.iter().map(|l| l.rule).collect::<Vec<_>>(), ["error"], "{call}");
        }
        let help = all("connect()").iter().find_map(|l| l.help.clone());
        assert_eq!(help.as_deref(), Some("it is declared as `connect(host: &str, port: int = 8080, tls: bool = false)`"));
    }

    /// A default value is a text that the function gets, too.
    #[test]
    fn a_default_value_can_have_a_character_to_cut() {
        for (default, given, want) in [("abc", "abc", 0), ("é", "abc", 1), ("abc", "é", 1)] {
            let src = format!("fn cut(from: usize = 0, text: &str = \"{default}\") {{\n    for i in from..text.len() {{ print(text[i..i + 1]) }}\n}}\nfn main() {{ cut(); cut(text: \"{given}\") }}");
            let all = lints(&src);
            assert!(all.iter().all(|l| l.severity != Severity::Error), "{src}: {all:?}");
            assert_eq!(all.iter().filter(|l| l.rule == "split-character").count(), want, "{src}");
        }
    }

    /// A call that needs the trait uses its import, even if the name of the trait is nowhere else.
    #[test]
    fn a_call_uses_the_import_of_its_trait() {
        const SHAPES: &str = "pub trait Shape { fn area(&self) -> int }\n\nimpl Shape for int { fn area(&self) -> int { return 1 } }\n\npub trait Other { fn other(&self) -> int }";
        for (main, want) in [
            (
                "import Shape from \"shapes\"\nfn main() { print(5.area()) }",
                None,
            ),
            ("import \"shapes\"\nfn main() { print(5.area()) }", None),
            (
                "import \"shapes\"\nfn main() { print(shapes.Shape.area(&5)) }",
                None,
            ),
            (
                "import Shape as Form from \"shapes\"\nfn f[T](x: T) -> int { return x.area() }\nfn main() { print(f(5)) }",
                None,
            ),
            (
                "import { Shape, Other } from \"shapes\"\nfn main() { print(5.area()) }",
                Some("`Other` is never used"),
            ),
        ] {
            let (_, lints) = lints_in_first(&[("main.kr", main), ("shapes.kr", SHAPES)]);
            let found: Vec<&str> = lints.iter().map(|l| l.message.as_str()).collect();
            assert_eq!(found, want.into_iter().collect::<Vec<_>>(), "{main}");
        }
    }

    #[test]
    fn unused_functions_and_parameters_of_traits() {
        // What a trait asks for has to be there. An `impl` that doesn't need a parameter says so with `_`.
        let src = "trait Shape { fn area(&self, by: int) -> int }\nimpl Shape for int { fn area(&self, by: int) -> int { return 1 } }\nstruct Own { fn area(&self, by: int) -> int { return by } }\nimpl Shape for Own {}\nstruct Pair[T] { a: T }\nimpl Shape for Pair[X] { fn area(&self, by: int) -> int { return by } }\nfn main() { print(Own()) }";
        assert_eq!(found(src), [("unused-parameter", "by".to_string())]);
        // It can't be removed.
        let lints = lints(src);
        let help: Vec<&str> = lints.iter().filter_map(|l| l.help.as_deref()).collect();
        assert_eq!(help, ["call it `_by` if that's on purpose"]);

        // The function in the trait can leave a parameter to the `impl`s, and those have to use its name.
        let src = "trait Shape { fn area(&self, by: int) -> int { return 1 } }\nimpl Shape for int {}\nimpl Shape for bool { fn area(&self, by: int) -> int { return by } }\nfn main() { print(1.area(2)) }";
        assert!(found(src).is_empty());
    }

    #[test]
    fn unused_imports_go_away() {
        let rest = "\nfn main() { a.run() }\n";
        for (imports, found, fixed) in [
            ("import \"a\"\n", &[][..], "import \"a\"\n"),
            (
                "import \"a\"\nimport \"net/http\"\n",
                &["import \"net/http\""],
                "import \"a\"\n",
            ),
            (
                "import \"b\" as c\nimport \"x/a\"\n",
                &["import \"b\" as c"],
                "import \"x/a\"\n",
            ),
            (
                "import B from \"b\"\nimport \"a\"\nimport C as D from \"c\"\n",
                &["import B from \"b\"", "import C as D from \"c\""],
                "import \"a\"\n",
            ),
            (
                "import { x, B as a, y } from \"b\"\n",
                &["x", "y"],
                "import { B as a } from \"b\"\n",
            ),
            (
                "import { x as z, y, a } from \"b\"\n",
                &["x as z", "y"],
                "import { a } from \"b\"\n",
            ),
            (
                "import { a, x, y as z } from \"b\"\n",
                &["x", "y as z"],
                "import { a } from \"b\"\n",
            ),
            (
                "import \"a\"\nimport { x, y, z, w } from \"b\"\n",
                &["x", "y", "z", "w"],
                "import \"a\"\n",
            ),
            // The comments stay.
            (
                "// Top.\nimport \"b\" // B.\nimport \"a\"\n",
                &["import \"b\""],
                "// Top.\n// B.\nimport \"a\"\n",
            ),
            (
                "import {\n    x, // X.\n    a, // A.\n    y,\n} from \"b\"\n",
                &["x", "y"],
                "import {\n    // X.\n    a, // A.\n} from \"b\"\n",
            ),
            (
                "// lint: allow(unused-import)\nimport \"b\"\nimport \"a\"\n",
                &[],
                "// lint: allow(unused-import)\nimport \"b\"\nimport \"a\"\n",
            ),
            // This is only about one of the names.
            (
                "import {\n    // lint: allow(unused-import)\n    A,\n    B,\n} from \"x\"\nimport \"a\"\n",
                &["B"],
                "import {\n    // lint: allow(unused-import)\n    A,\n} from \"x\"\nimport \"a\"\n",
            ),
            (
                "import {\n    x,\n    // lint: allow(unused-import)\n    y,\n    z,\n    w,\n} from \"x\"\nimport \"a\"\n",
                &["x", "z", "w"],
                "import {\n    // lint: allow(unused-import)\n    y,\n} from \"x\"\nimport \"a\"\n",
            ),
            (
                "import \"b\" as _b\nimport \"a\"\n",
                &[],
                "import \"b\" as _b\nimport \"a\"\n",
            ),
        ] {
            let src = format!("{imports}{rest}");
            let (warned, new) = unused_imports(&src);
            assert_eq!(warned, found, "{src}");
            assert_eq!(new, format!("{fixed}{rest}"), "{src}");
        }
        // Nothing is left, not even an empty line.
        let src = "import \"a\"\nimport { B, C } from \"b\"\n\nfn main() {}\n";
        assert_eq!(unused_imports(src).1, "fn main() {}\n");
        for src in ["import \"a\"", "import \"a\"; import \"b\"\r\nfn main() {}"] {
            let new = unused_imports(src).1;
            assert!(!new.contains("import"), "{new}");
        }
    }

    #[test]
    fn every_use_of_an_import_counts() {
        let used = |import: &str, code: &str| {
            let src = format!("import {import}\n{code}\n");
            let program = lexer::lex(&src).and_then(|t| parser::parse(&t));
            let analysis = Analysis::new(&program.expect("parses"));
            let is_unused = |l: &Lint| l.rule == "unused-import";
            !analysis.lints.iter().any(is_unused)
        };
        for code in [
            "struct S { c: a.C }",
            "struct S { c: [str: a.C[int]?] }",
            "enum E { A(c: &a.C) }",
            "fn f() -> a.C { return f() }",
            "fn f() fails a.C { f() }",
            "fn f() { a.g() }",
            "fn f() { let _x = a.C(x: 1) }",
            "fn f() { let _x = a.C[int].new() }",
            "fn f() { let _x = a.C.D }",
            "fn f() { let _x = 1 as a.C }",
            "fn f(x: int) { when x { a.C.D {} _ {} } }",
            "fn f(x: int) { print(x.g[a.C]()) }",
        ] {
            assert!(used("\"a\"", code), "{code}");
            assert!(used("\"b\" as a", code), "{code}");
            assert!(!used("\"b\"", code), "{code}");
        }
        for code in [
            "struct S { c: C }",
            "struct S { c: [C[int]?] }",
            "fn f(c: &mut C) fails C {}",
            "fn f() { C(1) }",
            "fn f() { let _x = C[int].new() }",
            "fn f() { let _x = C.D }",
            "fn f(x: int) { when x { C.D {} _ {} } }",
            "fn f(x: int) { print(x.g[C]()) }",
        ] {
            assert!(used("C from \"a\"", code), "{code}");
            assert!(used("{ B as C } from \"a\"", code), "{code}");
            assert!(!used("C as B from \"a\"", code), "{code}");
        }
        // A variable with the same name is something else.
        assert!(!used("\"a\"", "fn f(a: int) { print(a) }"));
        assert!(!used("\"a\"", "fn f() { let a = 1; print(a) }"));
    }

    #[test]
    fn when_has_to_cover_everything() {
        let src = "enum Shape { Circle(r: f64), Rect(w: f64, h: f64) }\nfn area(s: &Shape) -> f64 {\n    when s {\n        Circle(r) { return r }\n    }\n}";
        let all = lints(src);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].rule, "missing-arm");
        assert_eq!(
            all[0].help.as_deref(),
            Some("add a `Rect(w, h) { ... }` arm")
        );
        let fixed = apply(src, all[0].fix.clone().expect("fix").edits);
        assert!(fixed.contains("Circle(r) { return r }\nRect(w, h) {}"));
        expect(
            "let n = 3\nwhen n { 1 { print(1) } }\nwhen n > 2 { true {} }",
            &[
                ("missing-arm", "when n { 1 { print(1) } }"),
                ("missing-arm", "when n > 2 { true {} }"),
            ],
        );
        expect(
            "let s = Shape.Dot\nwhen &s { _ {} Dot {} }",
            &[("duplicate-arm", "Dot")],
        );
        expect(
            "let s = Shape.Dot\nwhen &s { Circle(_a, _b) {} Sqare {} _ {} }",
            &[
                ("wrong-arguments", "Circle(_a, _b)"),
                ("unknown-variant", "Sqare"),
            ],
        );
    }

    #[test]
    fn names_and_types() {
        expect(
            "let count = 1\nprint(cuont)",
            &[("unused-variable", "count"), ("unknown-name", "cuont")],
        );
        expect("let _a: Usre = none", &[("unknown-type", "Usre")]);
        expect("let _s = Dot", &[("unknown-name", "Dot")]);
        expect(
            "{ let x = 1; print(x) }\nprint(x)",
            &[("unknown-name", "x")],
        );
        expect(
            "let u = User(name: str(\"a\"), age: 1)\nprint(u.nam, u.zzz)\nu.birthday()",
            &[
                ("unknown-field", "nam"),
                ("unknown-field", "zzz"),
                ("unknown-method", "birthday"),
            ],
        );
        assert_eq!(
            found("struct a_b {}\nstruct A {}\nfn B() {}\nfn doIt(X: int) { print(X) }"),
            [
                ("naming", "a_b".to_string()),
                ("naming", "B".to_string()),
                ("naming", "doIt".to_string()),
                ("naming", "X".to_string()),
            ]
        );
    }

    #[test]
    fn changing_values() {
        expect("let a = 1\na = 2\nprint(a)", &[("not-mutable", "a")]);
        expect(
            "let u = User(name: str(\"a\"), age: 1)\nu.age = 2\n_birthday(&mut u)\nprint(u.age)",
            &[("not-mutable", "u.age"), ("not-mutable", "&mut u")],
        );
        expect(
            "let l = [1]\nl.push(2)\nfor x in &l { print(x) }",
            &[("not-mutable", "l")],
        );
        for change in [
            "push(2)",
            "insert(0, 2)",
            "append([2])",
            "clear()",
            "truncate(1)",
            "reverse()",
            "swap(0, 0)",
        ] {
            let src = format!("fn main() {{\n    let l = [1]\n    l.{change}\n    print(l)\n}}\n");
            let all = lints(&src);
            assert_eq!(all.len(), 1, "{change}: {all:?}");
            assert_eq!(all[0].rule, "not-mutable", "{change}");
            assert_eq!(
                all[0].help.as_deref(),
                Some("write `let mut`"),
                "{change}"
            );
            assert!(all[0].fix.is_some(), "{change}");
        }
        expect(
            "let mut a = 1\nlet old = replace(&mut a, 2)\nprint(old, a)",
            &[],
        );
        expect(
            "let a = 1\nprint(replace(&mut a, 2))",
            &[("not-mutable", "&mut a")],
        );
        // Going through the keys of a map doesn't change the map.
        expect(
            "let m = [1: 2]\nlet mut at: usize = 0\nwhile true {\nlet key = m.next_key(&mut at) else { break }\nprint(key)\n}",
            &[],
        );
        // Changing something through a `&mut` pointer doesn't change the variable itself.
        expect(
            "let mut us = [User(name: str(\"a\"), age: 1)]\nlet u: &mut User = &mut us[0]\nu.age += 1",
            &[],
        );
        assert_eq!(
            found("struct U { a: int }\nfn f(u: &U) { u.a = 1 }"),
            [("not-mutable", "u.a".to_string())]
        );
        expect("let mut a = 1\nprint(a)", &[("unused-mut", "a")]);
        expect("let mut a = 1\na += 1", &[("unused-variable", "a")]);
        // The same for the variable of an `if`.
        expect("if let a = 1; a < 5 { print(1) }", &[]);
        expect(
            "if let a = 1; true { print(a) }",
            &[("constant-condition", "true")],
        );
        for (line, want) in [
            ("if let a = 1; f() { print(1) }", ("unused-variable", "a")),
            ("if let mut a = 1; f() { print(a) }", ("unused-mut", "a")),
            ("if let a = 1; f() { a = 2; print(a) }", ("not-mutable", "a")),
        ] {
            let program = format!("fn f() -> bool {{ return true }}\nfn main() {{ {line} }}");
            assert_eq!(found(&program), [(want.0, want.1.to_string())], "{line}");
        }
        for (line, want) in [
            ("if let a = g() { print(a) }", None),
            ("if let _ = g() { print(1) }", None),
            ("if let mut a = g() { a += 1; print(a) }", None),
            ("if let a = g() { print(1) }", Some(("unused-variable", "a"))),
            ("if let mut a = g() { print(a) }", Some(("unused-mut", "a"))),
            ("if let a = g() { a = 2; print(a) }", Some(("not-mutable", "a"))),
            ("if let a = h() { print(a) }", Some(("unhandled-error", "h()"))),
        ] {
            let g = match line.contains("h()") {
                true => "fn h() -> int? fails str { return 1 }",
                false => "fn g() -> int? { return 1 }",
            };
            let want: Vec<_> = want.map(|(rule, at)| (rule, at.to_string())).into_iter().collect();
            assert_eq!(found(&format!("{g}\nfn main() {{ {line} }}")), want, "{line}");
        }
    }

    #[test]
    fn a_list_cannot_change_while_a_loop_reads_it() {
        let src = "fn main() {\n    let mut users = [1]\n    for user in &users {\n        users.push(user.copy())\n    }\n}";
        let all = lints(src);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].rule, "changed-in-loop");
        expect(
            "let mut us = [1]\nfor u in &us { print(u) }\nus.push(2)",
            &[],
        );
        for change in ["clear()", "remove(0)", "insert(0, 1)", "truncate(0)"] {
            let body = format!("let mut us = [1]\nfor u in &us {{\nprint(u)\nus.{change}\n}}");
            let all = lints(&format!("fn main() {{\n{body}\n}}"));
            let rules: Vec<_> = all.iter().map(|l| l.rule).collect();
            assert_eq!(rules, ["changed-in-loop"], "{change}: {all:?}");
        }
    }

    #[test]
    fn errors_and_none() {
        expect(
            "let s = Shape.Dot\nlet _a = _area(&s)",
            &[("unhandled-error", "_area(&s)")],
        );
        expect(
            "let u = _find(1)\nprint(u.name)",
            &[("unhandled-none", "name")],
        );
        expect(
            "let u = _find(1) else { print(1) }\n_show(&u)",
            &[("else-without-value", "{ print(1) }")],
        );
        expect("let u = _find(1) else { return }\n_show(&u)", &[]);
        expect("fail \"x\"", &[("cannot-fail", "fail \"x\"")]);
        expect(
            "let s = Shape.Dot\nlet _a = try _area(&s)",
            &[("cannot-fail", "try _area(&s)")],
        );
    }

    /// Only the compiler knows the type of the error, and that `main` can't declare `fails`.
    #[test]
    fn help_for_an_error_that_is_not_declared() {
        let handle = "handle the error with `else err { ... }`";
        let cases = [
            ("fn f() { fail str(\"a\") }\nfn main() { f() }", Some("add `fails str` to `f`".to_string())),
            ("fn f() { fail \"a\" }\nfn main() { f() }", Some("add `fails &str` to `f`".to_string())),
            ("fn main() { fail \"a\" }", None),
            ("fn g() fails int { fail 1 }\nfn main() { try g() }", Some(format!("`main` cannot declare `fails`; {handle}"))),
            ("fn g() fails int { fail 1 }\nfn f() { try g() }\nfn main() { f() }", Some(format!("add `fails i64` to `f`, or {handle}"))),
        ];
        for (src, help) in cases {
            let all = lints(src);
            assert_eq!(all.len(), 1, "{src}: {all:?}");
            assert_eq!((all[0].rule, &all[0].help), ("cannot-fail", &help), "{src}");
        }
    }

    #[test]
    fn borrows() {
        expect(
            "let mut u = User(name: str(\"a\"), age: 1)\n_two(&mut u, &u)",
            &[("borrowed-twice", "&u")],
        );
    }

    #[test]
    fn calls() {
        expect(
            "_show()\nlet _u = User(name: str(\"a\"))\nlet _v = User(name: str(\"a\"), age: 1, age: 2)\nlet _s = Shape.Rect(1.0)",
            &[
                ("wrong-arguments", "_show()"),
                ("wrong-arguments", "User(name: str(\"a\"))"),
                ("wrong-arguments", "age: 2"),
                ("wrong-arguments", "Shape.Rect(1.0)"),
            ],
        );
    }

    #[test]
    fn flow() {
        expect(
            "return\nprint(1)\nprint(2)",
            &[("unreachable-code", "print(1)\nprint(2)")],
        );
        expect("break", &[("error", "break")]);
        expect(
            "while true { print(1) }\nprint(2)",
            &[("unreachable-code", "print(2)")],
        );
        expect("while true { if 1 > 2 { break } }\nprint(2)", &[]);
        expect("return 1", &[("wrong-return", "1")]);
        assert_eq!(
            found("fn f(a: int) -> int {\n    if a > 1 { return 1 }\n}"),
            [("missing-return", "a > 1".to_string())]
        );
        assert_eq!(
            found("fn f(a: int) -> int { if a > 1 { return 1 } else { return 2 } }"),
            []
        );
        assert_eq!(
            found("fn main() {}\nfn f(a: int) {}"),
            [
                ("unused-function", "f".to_string()),
                ("unused-parameter", "a".to_string())
            ]
        );
    }

    #[test]
    fn arrays() {
        assert_eq!(in_main("let mut a = [0; 4]\na[1] = 2\nprint(a[1])"), []);
        assert_eq!(
            in_main("let mut a = [0; 4]\nprint(a[1])"),
            [("unused-mut", "a".to_string())]
        );
        assert_eq!(in_main("let n = 1\nlet a = [n; 4]\nprint(a.len())"), []);
    }

    #[test]
    fn small_mistakes() {
        expect(
            "let mut a = 1\na = a\nprint(a == a, a / 0)",
            &[
                ("self-assign", "a = a"),
                ("self-compare", "a == a"),
                ("divide-by-zero", "0"),
            ],
        );
        expect("if true { print(1) }", &[("constant-condition", "true")]);
        expect(
            "let a = [1, 2]\nlet i = 1\nprint(a[i..] == a[i..], a[..i] == a[..i], a[..] == a[..])",
            &[
                ("self-compare", "a[i..] == a[i..]"),
                ("self-compare", "a[..i] == a[..i]"),
                ("self-compare", "a[..] == a[..]"),
            ],
        );
        let other = "let a = [1, 2]\nlet i = 1\nprint(a[i..] == a[..i], a[1..] == a[..], a[..1] == a[..2], a[0..1] == a[0..])";
        expect(other, &[]);
    }

    /// Until Kraken 0.7.0, the last line of a closure in `{ }` was its value. `--fix` writes the `return`, so that the program
    /// does the same as before, also where the message shows both ways.
    #[test]
    fn a_closure_gets_its_return() {
        let program = |body: &str| {
            format!(
                "fn pick(x: int, f: &fn(int) -> int) -> int {{\n    return f(x)\n}}\n\nfn work() -> int {{\n    return 1\n}}\n\nfn main() {{\n{body}}}\n"
            )
        };
        for (before, after, count) in [
            ("    print(pick(1, |x| { x * 2 }))\n", "    print(pick(1, |x| x * 2))\n", 1),
            (
                "    print(pick(1, |x| {\n        let y = x * 2\n        y + 1\n    }))\n",
                "    print(pick(1, |x| {\n        let y = x * 2\n        return y + 1\n    }))\n",
                1,
            ),
            (
                "    print(pick(1, |x| {\n        print(x)\n        // the next one\n        x +\n            1\n    }))\n",
                "    print(pick(1, |x| {\n        print(x)\n        // the next one\n        return x +\n            1\n    }))\n",
                1,
            ),
            (
                "    print(pick(1, |x| {\n        print(x)\n        if x > 1 { 1 } else { 2 }\n    }))\n",
                "    print(pick(1, |x| {\n        print(x)\n        return if x > 1 { 1 } else { 2 }\n    }))\n",
                1,
            ),
            (
                "    print(pick(1, |x| {\n        print(x)\n        if x > 3 { 3 } else if x > 1 { return 1 } else { 2 }\n    }))\n",
                "    print(pick(1, |x| {\n        print(x)\n        if x > 3 { return 3 } else if x > 1 { return 1 } else { return 2 }\n    }))\n",
                1,
            ),
            (
                "    print(pick(1, |x| {\n        print(x)\n        when x {\n            1 { 5 }\n            _ { 6 }\n        }\n    }))\n",
                "    print(pick(1, |x| {\n        print(x)\n        return when x {\n            1 { 5 }\n            _ { 6 }\n        }\n    }))\n",
                1,
            ),
            (
                "    print(pick(1, |x| {\n        print(x)\n        pick(x, |y| {\n            print(y)\n            y + 1\n        })\n    }))\n",
                "    print(pick(1, |x| {\n        print(x)\n        return pick(x, |y| {\n            print(y)\n            return y + 1\n        })\n    }))\n",
                2,
            ),
            (
                "    let f = |x: int| {\n        print(x)\n        work()\n    }\n    print(f(1))\n",
                "    let f = |x: int| {\n        print(x)\n        return work()\n    }\n    print(f(1))\n",
                1,
            ),
        ] {
            let (before, after) = (program(before), program(after));
            assert_eq!(fix_all(&before).expect("parses"), (after.clone(), count));
            let errors = lints(&after).into_iter().filter(|lint| lint.severity == Severity::Error);
            assert_eq!(errors.map(|lint| lint.message).collect::<Vec<_>>(), Vec::<String>::new(), "{after}");
        }
        // The editor offers both ways where only the author knows which one is meant.
        let src = program("    let f = |x: int| {\n        print(x)\n        work()\n    }\n    print(f(1))\n");
        let both = lints(&src).into_iter().find(|lint| lint.code == Some(CLOSURE_RETURN)).expect("an error");
        let titles: Vec<String> = both.fix.iter().chain(&both.more).map(|fix| fix.title.clone()).collect();
        assert_eq!(titles, ["Give it back with `return`", "Leave its value out with `let _ =`"]);
    }

    /// `xs[1..]` is a pointer already.
    #[test]
    fn extra_reference_to_a_part() {
        let src = "fn f(xs: &[int], s: &str) {\n    print(xs.len(), s)\n}\n\nfn main() {\n    let xs = [1, 2]\n    let s = \"ab\"\n    f(&xs[1..], &s[1..])\n    let part = &xs[..]\n    let text = &s[..1]\n    print(&s[1..])\n    f(part, text)\n}\n";
        let (out, n) = fix_all(src).expect("parses");
        assert_eq!(n, 4);
        let want = src
            .replace("&xs[", "xs[")
            .replace("&s[1..])\n    let", "s[1..])\n    let")
            .replace("= &s[", "= s[");
        assert_eq!(out, want);
        assert_eq!(found(&out), []);
        // The formatter doesn't tidy up after a fix in a file that wasn't formatted before.
        let src = "fn main() {\n  let xs = [1, 2]\n  let part = &xs[1..]\n  print( &part[..1], part)\n}\n";
        let fixed = src.replace('&', "");
        assert_eq!(fix_all(src).expect("parses"), (fixed, 2));
        // With parentheses around it.
        for value in [
            "(&xs[1..])",
            "((&xs[1..]))",
            "( /* a */ (& /* b */ xs[1..]))",
            "(\n        &xs[1..]\n    )",
            "(&s[1..])",
            "(&xs[1..]).len()",
            "id((&xs[1..]))",
            "id(\n        // the end\n        (&xs[1..]),\n    )",
        ] {
            let src = format!(
                "fn id[T](x: T) -> T {{ return x }}\n\nfn part(xs: &[int]) -> &[int] {{\n    return(&xs[1..])\n}}\n\nfn main() {{\n  let xs = [1, 2]\n  let s = \"ab\"\n  let p = {value}\n  print(p, xs, s, part(&xs))\n}}\n"
            );
            let fixed = src
                .replace("(&xs[1", "(xs[1")
                .replace("(&s[", "(s[")
                .replace(" &xs[1", " xs[1")
                .replace("(& /*", "(/*");
            assert_eq!(fix_all(&src).expect("parses"), (fixed, 2), "{value}");
        }
        // Nothing can change through a part, so there is no easy fix for this one.
        let src = "fn main() {\n    let mut xs = [1, 2]\n    let part = &mut xs[..1]\n    print(part.len())\n}\n";
        assert!(lints(src).iter().all(|lint| lint.fix.is_none()));
    }

    #[test]
    fn comments_switch_rules_off() {
        expect("let a = 1 // lint: allow(unused-variable)", &[]);
        expect("// lint: allow(naming, unused-variable)\nlet aB = 1", &[]);
        expect(
            "let a = 1 // lint: allow(naming)",
            &[("unused-variable", "a")],
        );
    }

    #[test]
    fn safe_fixes_are_applied() {
        let src = "fn main() {\n    let mut on = true\n    if on == true { print(on != true, false == on) }\n}\n";
        let (out, n) = fix_all(src).expect("parses");
        assert_eq!(n, 4);
        assert_eq!(
            out,
            "fn main() {\n    let on = true\n    if on { print(!on, !on) }\n}\n"
        );
    }

    #[test]
    fn printed_like_compiler_errors() {
        let src = "fn main() {\n    let a = 1\n}";
        let project = modules::tests::project_in(&format!("--- main.kr\n{src}"));
        let text = render(&lints(src)[0], &project, &Style { color: false });
        assert_eq!(
            text,
            "warning: `a` is never used\n --> /no-such-folder/main.kr:2:9\n  |\n2 |     let a = 1\n  |         ^\n  = help: remove it, or call it `_a` if that's on purpose\n  = rule: unused-variable\n"
        );
    }

    /// A mistake looks the same as in `kraken check`, with every place, the note and the help.
    #[test]
    fn mistakes_look_like_those_of_the_compiler() {
        let project = modules::tests::project_in(
            "--- main.kr\nimport \"lib\"\nfn main() { lib.go() }\n--- lib.kr\npub fn go() {}\n",
        );
        let there = project.files[1].start;
        let error = Diagnostic::error("headline", Span::new(25, 31))
            .with_primary_label("next to it")
            .with_label(Span::new(there + 7, there + 9), "over there")
            .with_note("why")
            .with_note("for which types")
            .with_help("what to do");
        let lint = Lint::error("error", error.clone());
        for color in [true, false] {
            let style = Style { color };
            let text = render(&lint, &project, &style);
            assert_eq!(text, format!("{}\n", project.render_with(&error, &style)));
            assert_eq!(text.contains("\x1b["), color);
        }
        // A warning can have the same parts in the same order.
        let warning = Lint {
            rule: "some-rule",
            severity: Severity::Warning,
            ..Lint::error("error", error)
        };
        let text = render(&warning, &project, &Style { color: false });
        assert!(
            text.ends_with("\n  = note: why\n  = note: for which types\n  = help: what to do\n  = rule: some-rule\n"),
            "{text}"
        );
    }

    /// What there is to say about the first of these files.
    fn lints_in_first(files: &[(&str, &str)]) -> (Project, Vec<Lint>) {
        let text = files
            .iter()
            .map(|(path, text)| format!("--- {path}\n{text}\n"));
        let project = modules::tests::project_in(&text.collect::<String>());
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        let lints = check_project(&project, &analysis);
        (project, lints)
    }

    /// Mistakes that involve two files have the same code in both of them.
    #[test]
    fn codes_of_mistakes_in_two_files() {
        let (a, b) = (
            ("a.kr", "import \"b\"\nfn main() { b.go() }"),
            ("b.kr", "import \"a\"\npub fn go() {}"),
        );
        let main = (
            "main.kr",
            "import \"shapes\"\nfn main() { print(shapes.Part()) }",
        );
        let (one, two) = (
            ("shapes/a.kr", "pub struct Part {}"),
            ("shapes/b.kr", "struct Part {}"),
        );
        for (files, want) in [
            (&[a, b][..], "import-cycle"),
            (&[b, a], "import-cycle"),
            (&[one, two, main], "duplicate-declaration"),
            (&[two, one, main], "duplicate-declaration"),
        ] {
            let (_, lints) = lints_in_first(files);
            let errors = lints.iter().filter(|l| l.severity == Severity::Error);
            let codes: Vec<_> = errors.map(|l| l.code).collect();
            assert_eq!(codes, [Some(want)], "{files:?}: {lints:?}");
        }
    }

    /// The errors in the first of these files, as `line: message`, with every other place.
    fn errors_in_first(files: &[(&str, &str)]) -> Vec<String> {
        let (project, lints) = lints_in_first(files);
        let errors = lints.into_iter().filter(|l| l.severity == Severity::Error);
        let show = |lint: Lint| {
            let place = |span: Span| {
                let place = project.place(span.start);
                place.replace("/no-such-folder/", "")
            };
            let labels = lint.labels.iter().filter(|l| l.span != lint.span);
            let labels = labels.map(|l| format!(", {} {}", place(l.span), l.message));
            let labels: String = labels.collect();
            format!("{} {}{labels}", place(lint.span), lint.message)
        };
        errors.map(show).collect()
    }

    /// Two files of a module can't have the same name in them. Each of the two says so, no matter which
    /// one is checked.
    #[test]
    fn the_same_name_in_two_files_of_a_module() {
        const MAIN: (&str, &str) = (
            "main.kr",
            "import \"shapes\"\nfn main() { print(shapes.count()) }",
        );
        const A: (&str, &str) = (
            "shapes/a.kr",
            "enum Part { One }\n\npub fn count() -> int { return when Part.One { One { 1 } } }",
        );
        const B: (&str, &str) = ("shapes/b.kr", "pub struct Part { pub name: str }");
        assert_eq!(
            errors_in_first(&[A, B, MAIN]),
            ["shapes/a.kr:1:6 there are two types called `Part`, shapes/b.kr:1:12 also defined here"]
        );
        assert_eq!(
            errors_in_first(&[B, A, MAIN]),
            ["shapes/b.kr:1:12 there are two types called `Part`, shapes/a.kr:1:6 also defined here"]
        );
        assert_eq!(errors_in_first(&[MAIN, A, B]), [""; 0]);
        // Generic types, and functions.
        let b = ("shapes/b.kr", "struct Part[T] { x: T }\nfn count() {}");
        assert_eq!(
            errors_in_first(&[A, b, MAIN]),
            [
                "shapes/a.kr:1:6 there are two types called `Part`, shapes/b.kr:1:8 also defined here",
                "shapes/a.kr:3:8 there are two functions called `count`, shapes/b.kr:2:4 also defined here",
            ]
        );
        // Twice in this file, and once more in the other one. Each place has one error.
        let b = (
            "shapes/b.kr",
            "struct Part {}\nstruct Part {}\nfn _x(p: Part) {}",
        );
        assert_eq!(
            errors_in_first(&[b, A, MAIN]),
            [
                "shapes/b.kr:1:8 there are two types called `Part`, shapes/a.kr:1:6 also defined here",
                "shapes/b.kr:2:8 there are two types called `Part`, shapes/b.kr:1:8 first defined here",
            ]
        );
        // A function with the name of a type is reported at the function, as in the compiler.
        let b = ("shapes/b.kr", "fn Part() {}");
        let both = "shapes/b.kr:1:4 function `Part` conflicts with existing type `Part`, shapes/a.kr:1:6 first defined here";
        assert_eq!(errors_in_first(&[b, A, MAIN]), [both]);
        assert_eq!(errors_in_first(&[A, b, MAIN]), [""; 0]);
        // Another module can use the name again, and so can a method.
        let other = ("lines/b.kr", "pub struct Part {}\npub fn count() {}");
        let b = (
            "shapes/b.kr",
            "import \"lines\"\nstruct Bag { fn count() {} }\nfn _x(p: lines.Part) {}",
        );
        assert_eq!(errors_in_first(&[A, b, other, MAIN]), [""; 0]);
    }

    /// The compiler says why something is wrong and what to do. Both stay what they are, but the
    /// linter's own advice for the same place is more exact.
    #[test]
    fn notes_and_help_stay_apart() {
        let src = "fn main() {\n    let name = 1\n    print(name, nme)\n}\n";
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        let analysis = Analysis::new(&program);
        let of = |text: &str, note: Option<&str>, help: Option<&str>| {
            let start = src.rfind(text).expect(text);
            let span = Span::new(start, start + text.len());
            let mut error = Diagnostic::error("wrong", span).with_label(Span::new(20, 24), "here");
            error.notes.extend(note.map(String::from));
            error.help = help.map(String::from);
            let mut lints = with_errors(src, &program, &analysis, vec![error], true);
            lints.retain(|l| l.severity == Severity::Error);
            assert_eq!(lints.len(), 1, "{lints:?}");
            let mut lint = lints.remove(0);
            assert_eq!(lint.labels.len(), 1, "{lint:?}");
            (lint.notes.pop(), lint.help)
        };
        let some = |text: &str| Some(text.to_string());
        let own = some("did you mean `name`?");
        assert_eq!(of("print", None, None), (None, None));
        assert_eq!(of("print", some("a").as_deref(), None), (some("a"), None));
        assert_eq!(of("print", None, Some("b")), (None, some("b")));
        assert_eq!(of("print", Some("a"), Some("b")), (some("a"), some("b")));
        assert_eq!(of("nme", None, None), (None, own.clone()));
        assert_eq!(of("nme", Some("a"), Some("b")), (some("a"), own.clone()));
        // Nobody needs to read the same thing twice.
        assert_eq!(of("nme", own.as_deref(), None), (None, own));
    }

    /// The same codes as in `kraken check`. A warning has a rule instead.
    #[test]
    fn errors_have_their_code_in_the_json() {
        let src = "fn main() {\n    let a = 1\n    print(nothing)\n}\n";
        let top = std::env::temp_dir().join(format!("kraken_codes_{}", std::process::id()));
        fs::create_dir_all(&top).expect("a new folder");
        let path = top.join("main.kr").to_string_lossy().into_owned();
        fs::write(&path, src).expect("writes");
        let report = run(&path, false, &Style { color: false });
        let codes = report.json.iter().map(|json| {
            let get = |key| json.get(key).as_str().unwrap_or("-").to_string();
            (get("severity"), get("rule"), get("code"))
        });
        let want = [
            ("warning", "unused-variable", "-"),
            ("error", "-", "unknown-variable"),
        ];
        let want = want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()));
        assert_eq!(codes.collect::<Vec<_>>(), want);
        fs::remove_dir_all(&top).expect("can be removed");
    }

    /// The same words and codes as in the other commands.
    #[test]
    fn files_that_cannot_be_read_or_written() {
        let top = std::env::temp_dir().join(format!("kraken_unreadable_{}", std::process::id()));
        fs::create_dir_all(top.join("folder.kr")).expect("a new folder");
        fs::write(top.join("bytes.kr"), b"\xff\xfe").expect("writes");
        let locked = top.join("locked.kr");
        fs::write(&locked, "fn main() { let mut a = 1; print(a) }\n").expect("writes");
        let mut rights = fs::metadata(&locked).expect("is there").permissions();
        rights.set_readonly(true);
        fs::set_permissions(&locked, rights).expect("changes");

        let mut cases = vec![
            ("gone.kr", "unreadable-file", "read", "file does not exist"),
            (
                "folder.kr",
                "unreadable-file",
                "read",
                "it is a folder, not a file",
            ),
            (
                "bytes.kr",
                "unreadable-file",
                "read",
                "file is not valid UTF-8 text",
            ),
        ];
        // An administrator can write to every file.
        if fs::OpenOptions::new().append(true).open(&locked).is_err() {
            cases.push(("locked.kr", "unwritable-file", "write", "permission denied"));
        }
        let found = cases.iter().map(|(name, ..)| {
            let path = top.join(name).to_string_lossy().into_owned();
            let report = run(&path, true, &Style { color: false });
            (path, report)
        });
        let found: Vec<_> = found.collect();
        fs::remove_dir_all(&top).expect("removes its own folder");

        for ((_, code, action, why), (path, report)) in cases.into_iter().zip(found) {
            let message = format!("could not {action} `{path}`: {why}");
            assert_eq!(report.text, format!("error: {message}\n\n"));
            assert_eq!((report.errors, report.warnings, report.fixed), (1, 0, 0));
            let [json] = &report.json[..] else {
                panic!("one error for {path}");
            };
            let values = ["message", "file", "code"].map(|key| json.get(key).as_str());
            assert_eq!(values, [Some(&message[..]), Some(&path), Some(code)]);
        }
    }

    /// The command reads real files. A mistake is only reported for the file it is in, and a file is
    /// checked with what is on the disk after the one before it was fixed.
    #[test]
    fn files_that_use_each_other() {
        let top = std::env::temp_dir().join(format!("kraken_lint_{}", std::process::id()));
        fs::create_dir_all(top.join("net")).expect("a new folder");
        let path = |name: &str| top.join(name).to_string_lossy().into_owned();
        let files = [
            (
                "main.kr",
                "import \"net\"\nimport { show, nope } from \"text\"\nimport \"text\" as t\n\n\
                 fn main() {\n    let a: int = \"x\"\n    print(net.one(), show(User(id: 1)), a)\n}\n\n\
                 struct User { id: int }\n",
            ),
            ("net/a.kr", "pub fn one() -> int { return two() }\n"),
            (
                "net/b.kr",
                "import \"text\"\n\nfn two() -> int { return 2 }\n\nfn three() {}\n",
            ),
            (
                "text.kr",
                "pub fn show[T](x: T) -> str { return x.name }\n\npub fn bad() -> int { return y }\n",
            ),
        ];
        for (name, src) in files {
            fs::write(path(name), src).expect("writes");
        }
        let style = Style { color: false };
        let lint = |name: &str, fix: bool| {
            let found = run(&path(name), fix, &style);
            let messages = found.text.lines().filter(|line| {
                ["error: ", "warning: ", " ::: ", "  = note"]
                    .iter()
                    .any(|start| line.starts_with(start))
            });
            let messages: Vec<String> = messages.map(|line| line.replace(&path(""), "")).collect();
            (
                messages,
                found.errors,
                found.warnings,
                found.fixable,
                found.fixed,
            )
        };
        let main = lint("main.kr", false);
        let a = lint("net/a.kr", false);
        let b = lint("net/b.kr", false);
        let text = lint("text.kr", false);
        let fixed = [lint("main.kr", true), lint("net/b.kr", true)];
        let after =
            [&path("main.kr"), &path("net/b.kr")].map(|p| fs::read_to_string(p).expect("reads"));
        fs::write(path("net/a.kr"), "pub fn one(").expect("writes");
        let blocked = [
            lint("main.kr", false),
            lint("net/a.kr", false),
            lint("net/b.kr", false),
        ];
        let missing = lint("nope.kr", false);
        // The colours of a terminal, also for a mistake in the syntax.
        let color = Style { color: true };
        let colored = run(&path("net/a.kr"), false, &color).text;
        fs::remove_dir_all(&top).expect("removes its own folder");

        let messages = |list: &[&str]| list.iter().map(|m| m.to_string()).collect::<Vec<_>>();
        let nope = "error: \"text\" has nothing called `nope`";
        let mistakes = [
            "error: type mismatch: expected `int`, found `&str`",
            "error: `User` has no field `name`",
            " ::: text.kr:1:40",
            "  = note: in `show[User]` (`T` is `User`), in the generic code at text.kr:1:40",
        ];
        let [mismatch, field, there, note] = mistakes;
        let all = messages(&[
            nope,
            "warning: `t` is never used",
            mismatch,
            field,
            there,
            note,
        ]);
        assert_eq!(main, (all, 3, 1, 1, 0));
        assert_eq!(a, (Vec::new(), 0, 0, 0, 0));
        let three = "warning: `three` is never called";
        assert_eq!(
            b,
            (
                messages(&["warning: `text` is never used", three]),
                0,
                2,
                1,
                0
            )
        );
        let own = messages(&["error: cannot find variable `y`"]);
        assert_eq!(text, (own, 1, 0, 0, 0));

        assert_eq!(
            fixed[0],
            (messages(&[nope, mismatch, field, there, note]), 3, 0, 0, 1)
        );
        assert_eq!(fixed[1], (messages(&[three]), 0, 1, 0, 1));
        assert_eq!(after[0], files[0].1.replace("import \"text\" as t\n", ""));
        assert_eq!(after[1], files[2].1.replace("import \"text\"\n\n", ""));

        let wrong = [
            "error: this can't be checked until `net/a.kr` is fixed",
            " ::: net/a.kr:1:12",
            "  = note: line 1 there: unclosed `(`",
        ];
        assert_eq!(blocked[0], (messages(&wrong), 1, 0, 0, 0));
        assert_eq!(blocked[1], (messages(&["error: unclosed `(`"]), 1, 0, 0, 0));
        assert_eq!(blocked[2], (messages(&wrong), 1, 0, 0, 0));
        assert_eq!((missing.0.len(), missing.1), (1, 1));
        assert!(
            colored.starts_with(&format!("{}\x1b[1m: unclosed `(`", color.error("error"))),
            "{colored:?}"
        );
    }

    /// Messages about `from` say what to write. The fix has to write it, and the message has to go.
    #[test]
    fn from_mistakes_can_be_fixed() {
        let mut fixed = 0;
        for file in [
            include_str!("../tests/programs/methods_refused.txt"),
            include_str!("../tests/programs/generics_refused.txt"),
            include_str!("../tests/programs/functions_refused.txt"),
            include_str!("../tests/programs/closures_refused.txt"),
            include_str!("../tests/programs/stored_closures_refused.txt"),
            include_str!("../tests/programs/closure_errors_refused.txt"),
            include_str!("../tests/programs/list_functions_refused.txt"),
            include_str!("../tests/programs/closing_refused.txt"),
            include_str!("../tests/programs/loops_refused.txt"),
            include_str!("../tests/programs/struct_keys_refused.txt"),
            include_str!("../tests/programs/pointer_equality_refused.txt"),
            include_str!("../tests/programs/equality_refused.txt"),
            include_str!("../tests/programs/taken_refused.txt"),
            include_str!("../tests/programs/moved_refused.txt"),
            include_str!("../tests/programs/lists_refused.txt"),
            include_str!("../tests/programs/bytes_refused.txt"),
            include_str!("../tests/programs/text_refused.txt"),
            include_str!("../tests/programs/quoted_refused.txt"),
            include_str!("../tests/programs/fields_refused.txt"),
            include_str!("../tests/programs/borrows_refused.txt"),
        ] {
            for (name, src, _) in checker::tests::programs(file) {
                for lint in lints(&src)
                    .into_iter()
                    .filter(|l| l.message.contains("from "))
                {
                    let Some(fix) = lint.fix else {
                        continue;
                    };
                    let after = apply(&src, fix.edits);
                    let left = lints(&after);
                    let same = |l: &&Lint| l.message == lint.message;
                    assert!(
                        !left.iter().any(|l| same(&l)),
                        "{name}: {}\n{after}",
                        lint.message
                    );
                    fixed += 1;
                }
            }
        }
        assert!(fixed >= 75, "{fixed}");
        let fixed = |src: &str| {
            let errors = lints(src)
                .into_iter()
                .filter(|l| l.severity == Severity::Error);
            let fix = errors.filter_map(|l| l.fix).next().expect("a fix");
            apply(src, fix.edits)
        };
        assert_eq!(
            fixed("fn f(out: &mut [&str], a: &str) { out.push(a) }"),
            "fn f(out: &mut [&str] from a, a: &str) { out.push(a) }"
        );
        assert_eq!(
            fixed(
                "struct S {\n    all: [&str]\n\n    fn add(&mut self, a: &str) { self.all.push(a) }\n}"
            ),
            "struct S {\n    all: [&str]\n\n    fn add(&mut self from a, a: &str) { self.all.push(a) }\n}"
        );
        assert_eq!(
            fixed("fn f(a: &str, b: &str) -> &str from a { return a.len() > 1 ? a : b }"),
            "fn f(a: &str, b: &str) -> &str from a, b { return a.len() > 1 ? a : b }"
        );
        assert_eq!(
            fixed(
                "fn f(a: &str, b: int) -> &str from a, a { return a }\nfn main() { print(f(\"\", 1)) }"
            ),
            "fn f(a: &str, b: int) -> &str from a { return a }\nfn main() { print(f(\"\", 1)) }"
        );
        assert_eq!(
            fixed("fn f(name: &str) -> &str from nmae { return name }"),
            "fn f(name: &str) -> &str from name { return name }"
        );
    }

    /// A `from` can also name something that it can never borrow from.
    #[test]
    fn a_from_that_can_never_fit() {
        for (src, title, after) in [
            (
                "fn f(a: &str, n: int) -> &str from n { return \"a\" }",
                "Remove this `from`",
                "fn f(a: &str, n: int) -> &str { return \"a\" }",
            ),
            (
                "fn f(a: &str, n: int) -> &str from a, n { return a }",
                "Remove `n`",
                "fn f(a: &str, n: int) -> &str from a { return a }",
            ),
            (
                "fn f(a: &mut [&int] from b, b: &str) {}",
                "Remove this `from`",
                "fn f(a: &mut [&int], b: &str) {}",
            ),
        ] {
            let all = lints(src).into_iter();
            let fix = all.filter_map(|l| l.fix).find(|fix| fix.title == title);
            assert_eq!(apply(src, fix.expect(src).edits), after);
        }
    }

    /// What `Remove ...` leaves of a file, for each function and constant that nothing uses.
    fn removed(src: &str) -> Vec<String> {
        let unused = lints(src).into_iter().filter(|l| {
            let is_item = matches!(l.rule, "unused-function" | "unused-constant");
            assert!(!is_item || l.fix.is_some(), "{src}");
            is_item
        });
        let after = unused.map(|l| {
            let fix = l.fix.expect("a fix");
            assert!(!fix.safe, "{src}");
            assert_eq!(
                fix.title,
                format!("Remove `{}`", &src[l.span.start..l.span.end])
            );
            apply(src, fix.edits)
        });
        after.collect()
    }

    #[test]
    fn unused_functions_and_constants_can_be_removed() {
        for (src, after) in [
            ("fn f() {}\n\nfn main() {}\n", "fn main() {}\n"),
            ("fn main() {}\n\nfn f() {}\n", "fn main() {}\n"),
            ("fn main() {}\n\nfn f() {}", "fn main() {}\n"),
            (
                "const A = 1\n\nfn main() {\n    print(A)\n}\n\n// About f.\n/// More.\nfn f() {\n    // Inside.\n    print(1) /* and here */\n} // the end\n\n// About g.\nfn _g() {}\n",
                "const A = 1\n\nfn main() {\n    print(A)\n}\n\n// About g.\nfn _g() {}\n",
            ),
            // This comment isn't about the function.
            (
                "// The file.\n\nfn f() {}\n\nfn main() {}\n",
                "// The file.\n\nfn main() {}\n",
            ),
            (
                "const A = 1\nconst B = 2\nconst C = 3\n\nfn main() { print(A, C) }\n",
                "const A = 1\nconst C = 3\n\nfn main() { print(A, C) }\n",
            ),
            (
                "const A = 1; const B = 2\n\nfn main() { print(B) }\n",
                "const B = 2\n\nfn main() { print(B) }\n",
            ),
            (
                "const A = [\n    1, // one\n    2,\n]\n\nfn main() {}\n",
                "fn main() {}\n",
            ),
            (
                "struct S {\n    a: int\n\n    // Not used.\n    fn f(&self) {}\n}\n\nfn main() { print(S(a: 1).a) }\n",
                "struct S {\n    a: int\n}\n\nfn main() { print(S(a: 1).a) }\n",
            ),
            (
                "struct S {\n    fn f(&self) {}\n\n    fn g(&self) {}\n}\n\nfn main() { S().g() }\n",
                "struct S {\n    fn g(&self) {}\n}\n\nfn main() { S().g() }\n",
            ),
            (
                "struct S { fn f(&self) {} }\n\nfn main() { let _s = S() }\n",
                "struct S { }\n\nfn main() { let _s = S() }\n",
            ),
            // All of these lines are one comment, and it stays.
            (
                "/*\n// old code */\nfn f() {}\n\nfn main() {}\n",
                "/*\n// old code */\n\nfn main() {}\n",
            ),
            (
                "/*\n// old code */\nconst A = 1\n\nfn main() {}\n",
                "/*\n// old code */\n\nfn main() {}\n",
            ),
            (
                "/* Old. */\nfn f() {}\n\nfn main() {}\n",
                "/* Old. */\n\nfn main() {}\n",
            ),
            (
                "/* a /* b\n// c */\n    // d */\n// About f.\n// /* More.\nfn f() {}\n\nfn main() {}\n",
                "/* a /* b\n// c */\n    // d */\n\nfn main() {}\n",
            ),
            (
                "struct S {\n    a: int\n\n    /*\n    // old */\n    fn f(&self) {}\n}\n\nfn main() { print(S(a: 1).a) }\n",
                "struct S {\n    a: int\n\n    /*\n    // old */\n}\n\nfn main() { print(S(a: 1).a) }\n",
            ),
            (
                "fn f() {}\r\n\r\n// Starts.\r\nfn main() {}\r\n",
                "// Starts.\r\nfn main() {}\r\n",
            ),
        ] {
            assert_eq!(removed(src), [after], "{src}");
        }
    }

    /// Nothing else needs what is removed, and a formatted file stays formatted.
    #[test]
    fn a_program_compiles_without_what_it_never_uses() {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closures_run.txt"),
            include_str!("../tests/programs/stored_closures_run.txt"),
            include_str!("../tests/programs/closure_errors_run.txt"),
            include_str!("../tests/programs/list_functions_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/traits_run.txt"),
            include_str!("../tests/programs/limits_run.txt"),
            include_str!("../tests/programs/self_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/parts_run.txt"),
        ];
        // The programs of the tests use nearly everything, so each one gets more to remove.
        const MORE: &str = "\n\n/// Nobody calls this.\nfn unused_one[Unused](x: &Unused) {\n    // Nothing.\n}\n\nconst UNUSED: int = 1 // not here either";
        let mut count = 0;
        for (name, src, _) in files.into_iter().flat_map(checker::tests::programs) {
            let src = format!("{src}{MORE}\n");
            let is_formatted = |src: &str| format_source(src).is_ok_and(|new| new == src);
            assert!(is_formatted(&src), "{name}");
            for after in removed(&src) {
                let program = parser::parse(&lexer::lex(&after).expect("lexes")).expect("parses");
                assert!(checker::check(&program).is_ok(), "{name}:\n{after}");
                assert!(is_formatted(&after), "{name}:\n{after}");
                count += 1;
            }
        }
        assert!(count > 300, "{count}");
    }

    /// A test uses things just like `main` does, and it can be the only one that does.
    #[test]
    fn tests_use_what_they_need() {
        let src = "\
const LIMIT = 3
const NOBODY = 4

struct Point {
    x: int

    fn new(x: int) -> Point { return Point(x: x) }

    fn left(&self) -> int { return self.x - 1 }

    fn right(&self) -> int { return self.x + 1 }
}

fn helper(n: int) -> int { return deeper(n) + LIMIT }

fn deeper(n: int) -> int { return n }

fn nobody() {}

test \"adds up\" {
    let unused = 5
    assert(helper(Point.new(1).left()) == 3)
}
";
        let want = [
            ("unused-constant", "NOBODY"),
            ("unused-function", "right"),
            ("unused-function", "nobody"),
            ("unused-variable", "unused"),
        ];
        assert_eq!(
            found(src),
            want.map(|(rule, name)| (rule, name.to_string()))
        );
    }

    #[test]
    fn mistakes_with_methods_get_advice() {
        const TYPES: &str = "\
struct U {
    a: int

    fn make() -> U { return U(a: 1) }

    fn size(&self) -> int { return self.a }

    fn add(&mut self, n: int) { self.a += n }
}

enum L {
    On

    fn first() -> L { return L.On }

    fn is_on(&self) -> bool { return true }
}

fn show(u: &U) { print(u.a) }

fn use_all(l: L) {
    let mut u = U.make()
    u.add(u.size())
    show(&u)
    print(L.first().is_on(), l.is_on())
}
";
        let advice = |body: &str| {
            let src = format!(
                "{TYPES}\nfn _test(u: &U, l: &L, o: U?, _xs: &mut [int]) {{\n    {body}\n}}\n"
            );
            let all: Vec<Lint> = lints(&src)
                .into_iter()
                .filter(|l| l.severity == Severity::Error)
                .collect();
            assert_eq!(all.len(), 1, "{body}: {all:?}");
            let fixed = all[0].fix.clone().map(|fix| apply(&src, fix.edits));
            let line = fixed.map(|new| {
                let at = new.rfind("{\n    ").expect("body") + 6;
                new[at..].lines().next().unwrap_or_default().to_string()
            });
            (
                all[0].rule,
                line.or(all[0].help.clone()).unwrap_or_default(),
            )
        };
        let cases = [
            (
                "print(U.mak().a, o.is_none())",
                "unknown-method",
                "print(U.make().a, o.is_none())",
            ),
            (
                "print(L.frist().is_on(), o.is_none())",
                "unknown-variant",
                "print(L.first().is_on(), o.is_none())",
            ),
            (
                "print(l.is_onn(), o.is_none())",
                "unknown-method",
                "print(l.is_on(), o.is_none())",
            ),
            (
                "print(u.sise(), o.is_none())",
                "unknown-method",
                "print(u.size(), o.is_none())",
            ),
            (
                "print(u.size, o.is_none())",
                "unknown-field",
                "print(u.size(), o.is_none())",
            ),
            (
                "print(u.make().a, o.is_none())",
                "unknown-method",
                "print(U.make().a, o.is_none())",
            ),
            ("_xs.swpa(0, 1)", "unknown-method", "_xs.swap(0, 1)"),
            (
                "print(u.show())",
                "unknown-method",
                "`show` is a function, so write `show(&...)`",
            ),
            (
                "print(o.size())",
                "unhandled-none",
                "handle `none` first: `let value = ... else { return }`",
            ),
            (
                "print(U.size(u))",
                "wrong-arguments",
                "call it on a value: `value.size(...)`",
            ),
        ];
        for (body, rule, want) in cases {
            assert_eq!(advice(body), (rule, want.to_string()), "{body}");
        }
    }

    /// A fix for a warning tidies a program that works, so it has to work afterwards too.
    #[test]
    fn fixes_for_warnings_keep_programs_working() {
        let check = |src: &str| {
            let program = lexer::lex(src).and_then(|t| parser::parse(&t))?;
            checker::check(&program).map(|_| ())
        };
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/values_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closures_run.txt"),
            include_str!("../tests/programs/stored_closures_run.txt"),
            include_str!("../tests/programs/closure_errors_run.txt"),
            include_str!("../tests/programs/list_functions_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/traits_run.txt"),
            include_str!("../tests/programs/limits_run.txt"),
            include_str!("../tests/programs/self_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/fields_run.txt"),
        ];
        let mut all: Vec<(String, String)> = files
            .into_iter()
            .flat_map(checker::tests::programs)
            .map(|(name, src, _)| (name.to_string(), src))
            .collect();
        all.push((
            "showcase".into(),
            include_str!("../examples/showcase.kr").into(),
        ));
        for (name, src) in &all {
            for lint in lints(src) {
                assert_eq!(lint.severity, Severity::Warning, "{name}: {}", lint.message);
                if let Some(fix) = lint.fix {
                    let after = apply(src, fix.edits);
                    // What stays open also keeps what it borrows, so that can be missing later.
                    let is_kept = |e: &[Diagnostic]| {
                        let closes =
                            |note: &String| note.contains("still uses this borrow when it closes");
                        lint.rule == "closes-right-away"
                            && e.iter().all(|d| d.notes.iter().any(closes))
                    };
                    if check(&after).is_err_and(|e| is_kept(&e)) {
                        continue;
                    }
                    assert_eq!(check(&after), Ok(()), "{name}: {}\n{after}", lint.message);
                }
            }
            let (after, _) = fix_all(src).expect("parses");
            assert_eq!(check(&after), Ok(()), "{name}:\n{after}");
        }
    }

    fn fixed(src: &str, rule: &str) -> String {
        let lint = lints(src).into_iter().find(|l| l.rule == rule);
        let lint = lint.unwrap_or_else(|| panic!("no {rule} in {src}: {:?}", lints(src)));
        apply(
            src,
            lint.fix.unwrap_or_else(|| panic!("no fix for {src}")).edits,
        )
    }

    #[test]
    fn fixes_for_what_cant_change() {
        let start = "struct U { age: int, tags: [int] }\n\nfn set(x: &mut int) { *x = 2 }\n\n";
        for (body, title, want) in [
            (
                "fn main() { let x = 1; x += 2; print(x) }",
                "Declare `x` with `let mut`",
                "let mut x = 1;",
            ),
            (
                "fn main() { let x = 1; set(&mut x) }",
                "Declare `x` with `let mut`",
                "let mut x = 1;",
            ),
            (
                "fn main() { let x: int? = 1; print(x.take() else 0) }",
                "Declare `x` with `let mut`",
                "let mut x:",
            ),
            (
                "fn main() { let u = U(age: 1, tags: []); u.tags.push(2) }",
                "Declare `u` with `let mut`",
                "let mut u =",
            ),
            // A parameter can't be declared with `mut`.
            (
                "fn f(n: int) {\n    n -= 1\n    print(n)\n}\nfn main() { f(1) }",
                "Add `let mut n = n` at the start of the function",
                "fn f(n: int) {\nlet mut n = n\n    n -= 1\n",
            ),
            (
                "fn f(u: U) { // Why.\n    if u.age > 1 { set(&mut u.age) }\n}\nfn main() { f(U(age: 1, tags: [])) }",
                "Add `let mut u = u` at the start of the function",
                "{ // Why.\nlet mut u = u\n    if ",
            ),
            (
                "struct L {\n    n: int\n    fn next(&mut self) -> &mut int? { return &mut self.n }\n}\nfn main() { let mut n = 1; for x in L(n: 1) { x = &mut n; *x = 2 } }",
                "Add `let mut x = x` at the start of the block",
                "L(n: 1) {\nlet mut x = x\n x = &mut n;",
            ),
            (
                "fn main() { for x in [1] { x += 1; print(x) } }",
                "Add `let mut x = x` at the start of the block",
                "for x in [1] {\nlet mut x = x\n x += 1;",
            ),
            (
                "fn r() -> int fails int { fail 2 }\nfn main() {\n    let a = r() else e {\n        e = 3\n        print(e)\n        return\n    }\n    print(a)\n}",
                "Add `let mut e = e` at the start of the block",
                "else e {\nlet mut e = e\n        e = 3",
            ),
        ] {
            let src = format!("{start}{body}\n");
            let errors = lints(&src);
            let errors: Vec<_> = (errors.into_iter())
                .filter(|l| l.severity == Severity::Error)
                .collect();
            assert_eq!(errors.len(), 1, "{body}");
            let fix = errors[0].fix.clone().expect("a fix");
            assert_eq!(fix.title, title);
            let after = apply(&src, fix.edits);
            assert!(after.contains(want), "{after}");
            let left = lints(&after);
            assert!(
                left.iter().all(|l| l.severity != Severity::Error),
                "{after}\n{left:?}"
            );
        }
        // `mut` makes no difference in any of these.
        for body in [
            "fn f(us: [&U]) { us[0].age = 2 }\nfn main() { f([]) }",
            "fn main() { let u = U(age: 1, tags: []); let us = [&u]; us[0].age = 2 }",
            // The compiler doesn't let `x` move to another variable here.
            "fn f(us: &mut [U], u: &mut U) { for x in us { x = &mut *u; x.age = 1 } }\nfn main() {}",
            "fn main() { let mut us = [1]; let mut n = 1; for x in &mut us { x = &mut n; *x = 2 } }",
            "fn main() { let mut m = [1: 2]; let mut n = 1; for _, v in &mut m { v = &mut n; *v = 2 } }",
            "fn main() { let mut o: int? = 1; let t = &mut o; let tt = &t; print(tt.take() else 0) }",
            "struct W {\n    n: int\n    fn eat(self) { self.n = 2 }\n}\nfn main() { W(n: 1).eat() }",
            "fn f(us: [&mut U]) { let p = &us[0].age; us[0].age = 2; print(*p) }\nfn main() { f([]) }",
        ] {
            let mut errors = lints(&format!("{start}{body}\n"));
            errors.retain(|l| l.severity == Severity::Error);
            assert_eq!(errors.len(), 1, "{body}: {errors:?}");
            assert!(errors[0].fix.is_none(), "{body}: {errors:?}");
        }
        // Two mistakes in one place: only one of them is about `mut`.
        let src = "fn main() { let xs = [1]; let p = &xs; xs.push(2); print(p) }\n";
        for lint in lints(src) {
            let is_borrowed = lint.message.contains("borrowed");
            assert_eq!(lint.rule == "not-mutable", !is_borrowed, "{lint:?}");
        }
    }

    /// The slices in a function that can cut a character in half. `t` is any text, and `at` returns one
    /// byte of a text.
    fn cuts(body: &str) -> Vec<Lint> {
        let src = "struct P {\n    text: &str\n    pos: usize\n    fn done(&self) -> bool { return self.pos >= self.text.len() }\n    fn step(&mut self) { BODY }\n}\nfn at(s: &str, i: usize) -> &str { return s.slice(i, i + 1) else \"\" }\nfn is_ascii(s: &str) -> bool { return s.len() == 0 }\nfn main() {\n    let t = read_file(\"a\") else str(\"\")\n    print(at(&t, 0), is_ascii(\"\"))\n    MAIN\n}\n";
        let (step, main) = match body.strip_prefix("step: ") {
            Some(step) => (step, ""),
            None => ("self.pos += 1", body),
        };
        let mut all = lints(&src.replace("BODY", step).replace("MAIN", main));
        let error = all.iter().find(|l| l.severity == Severity::Error);
        assert!(error.is_none(), "{body}: {error:?}");
        all.retain(|l| l.rule == "split-character");
        all
    }

    #[test]
    fn slices_that_can_cut_a_character() {
        for body in [
            // The position moves byte by byte, so it can be inside a character.
            "for i in 0..t.len() { print(t[i..i + 1]) }",
            "for i in 0..t.len() { print(t[i..=i]) }",
            "for i in 0..t.len() { if (t.byte(i) else 0) == 58 { print(t[i..=i + 1]) } }",
            "for i in 0..t.len() { if t.bytes()[i..=i].len() == 1 { print(t[i..=i + 1]) } }",
            "for i in 0..t.len() { print(t[i..i + \":\".len()]) }",
            "for i in 1..t.len() { print(t[i - 1..i], i) }",
            "for i in 0..t.len() / 2 { print(t[i * 2..i * 2 + 2]) }",
            "for i in 0..9 { print(t[(i as usize)..(i as usize + 1)]) }",
            "let mut i = 0usize; while i < t.len() { print(t[i..i + 1]); i += 1 }",
            "let mut i = 0usize; while i < t.len() { print(t[i..i + 1]); i = i + 1 }",
            "let mut i = 0usize; while i < t.len() { print(t[i..i + 1]); i = 1 + i }",
            "for i in 0..t.len() { print(t[i..1 + i]) }",
            "for i in 0..t.len() { print(t[i..i + 1 + 1]) }",
            "for i in 0..t.len() { print(t[i..\":\".len() + i]) }",
            "let mut i = t.len(); while i > 0 { i -= 1; print(t[i..i + 1]) }",
            "let mut i = 0usize; while t[i..i + 1] != \":\" { i += 1 }; print(i)",
            "step: print(self.text[self.pos..self.pos + 1]); self.pos += 1",
            "step: self.pos += 1; print(self.text[self.pos - 1..self.pos])",
            // Only the first of the two bytes was looked at.
            "for i in 0..t.len() { if (t.byte(i) else 0) == 58 { print(t[i..i + 2]) } }",
            "for i in 0..t.len() { let c = t.slice(i, i + 1) else \"\"; print(c, t[i..i + 2]) }",
            "for i in 1..t.len() { if (t.byte(i - 1) else 0) == 58 { print(t[i..i + 1]) } }",
            "for i in 0..t.len() { if t.bytes()[i] == 58 { print(t[i..i + 2]) } }",
            "for i in 1..t.len() { if t.bytes()[i - 1] == 58 { print(t[i..i + 1]) } }",
            "let b = t.bytes(); for i in 0..b.len() { if b[i] == 58 { print(t[i..i + 2]) } }",
            "for i in 0..t.len() { print(t.bytes()[i..i + 1].len(), t[i..i + 2]) }",
            "for i in 1..t.len() { let c = t.bytes().get(i - 1) else { return }; print(c, t[i..i + 1]) }",
            // These say nothing about the characters.
            "let o = str(\"a\"); for i in 0..o.len() { print(o.bytes()[i], t[i..i + 1]) }",
            "let b = [1, 2]; for i in 0..2 { print(b[i], t[i..i + 1]) }",
            "for i in 0..t.len() { if !t.bytes().is_empty() { print(t[i..i + 1]) } }",
            "let o = str(\"a\"); for i in 0..t.len() { print(o.byte(i) else 0, t[i..i + 1]) }",
            "for i in 0..t.len() { print(i, t); if !t.is_empty() { print(t[i..i + 1]) } }",
            "for i in 0..t.len() { print(t[i..i + 1]); print(t.byte(i) else 0) }",
            // This isn't only ASCII.
            "let s = f\"{t}!\"; for i in 0..s.len() { print(s[i..i + 1]) }",
            "for s in [\"é\"; 2] { for i in 0..s.len() { print(s[i..i + 1]) } }",
            "for k, v in [1: \"é\"] { for i in 0..k { print(v[i as usize..i as usize + 1]) } }",
            "for k, v in [\"é\": 1] { for i in 0..v { print(k[i as usize..i as usize + 1]) } }",
            "let s = t.is_empty() ? \"yes\" : \"é\"; for i in 0..s.len() { print(s[i..i + 1]) }",
            "let s = if t.is_empty() { \"é\" } else { \"no\" }; for i in 0..2 { print(s[i..i + 1]) }",
            "let s = if t.is_empty() { \"a\" } else { \"é\" }; for i in 0..2 { print(s[i..i + 1]) }",
            "let s = when t.len() { 1 { \"é\" } _ { \"no\" } }; for i in 0..2 { print(s[i..i + 1]) }",
            "let s = str(&t); for i in 0..s.len() { print(s[i..i + 1]) }",
            "let n = 1; let s = f\"é{n}\"; for i in 0..s.len() { print(s[i..i + 1]) }",
            "let s = \"é\"; for i in 0..s.len() { print(s[i..i + 1]) }",
            "let mut s = str(\"a\"); s.push_str(&t); for i in 0..s.len() { print(s[i..i + 1]) }",
            "for s in [\"a\", \"é\"] { for i in 0..s.len() { print(s[i..i + 1]) } }",
        ] {
            assert_eq!(cuts(body).len(), 1, "{body}");
        }
        for body in [
            // The position was found, or is always the same.
            "let i = t.find(\":\") else 0; print(t[i..i + 1])",
            "print(t[0..1], t[1..3])",
            "let mut n = 0usize; for i in 0..3 { n += t.len(); print(i, t[n..n + 1]) }",
            "let mut i = 0usize; for n in 0..3 { let j = t.find(\":\") else 0; i = j + 1; print(n, t[i..i + 1]) }",
            // The end isn't next to the start.
            "for i in 0..t.len() { if at(&t, i) == \":\" { print(t[0..i]) } }",
            "for i in 0..t.len() { print(t[i..t.len()]) }",
            // Something looked at the character first.
            "for i in 0..t.len() { if (t.byte(i) else 0) == 58 { print(t[i..i + 1]) } }",
            "for i in 0..t.len() { if (t.byte(i + 1) else 0) == 58 { print(t[i..i + 2]) } }",
            "for i in 0..t.len() { if t.bytes()[i] < 128 { print(t[i..=i]) } }",
            "for i in 0..t.len() { print(t.bytes()[i..=i + 1].len(), t[i..=i + 1]) }",
            "for i in 0..t.len() { if at(&t, i) == \":\" { print(t[0..=i]) } }",
            "for i in 0..t.len() { if t.bytes()[i] < 128 { print(t[i..i + 1]) } }",
            "for i in 0..t.len() { if t.bytes()[i + 1] == 58 { print(t[i..i + 2]) } }",
            "for i in 0..t.len() { let c = t.bytes().get(i) else { return }; print(c, t[i..i + 1]) }",
            "for i in 0..t.len() { let c = t.bytes().slice(i, i + 2) else { return }; print(c, t[i..i + 2]) }",
            "for i in 0..t.len() { print(t.bytes()[i..i + 2].len(), t[i..i + 2]) }",
            "for i in 0..t.len() { print(t.bytes()[i..].len(), t[i..i + 2]) }",
            "let b = t.bytes(); for i in 0..b.len() { if b[i] == 58 { print(t[i..i + 1]) } }",
            "let b = t.bytes(); for i in 0..b.len() { let c = b.get(i) else { return }; print(c, t[i..i + 1]) }",
            "step: if self.text.bytes()[self.pos] == 58 { print(self.text[self.pos..self.pos + 1]) }; self.pos += 1",
            "for i in 0..t.len() { let c = t.slice(i, i + 2) else \"\"; print(c, t[i..i + 2]) }",
            "for i in 1..t.len() { let c = t.slice(i - 1, i + 2) else \"\"; print(c, t[i - 1..i - 1 + 3]) }",
            "for i in 2..t.len() { print(t.byte(i - 2) else 0, t[i - 2..i - 2 + \":\".len()]) }",
            "for i in 0..t.len() { if at(&t, i) == \":\" { print(t[i..i + 1]) } }",
            "if is_ascii(&t) { for i in 0..t.len() { print(t[i..i + 1]) } }",
            "step: if self.done() { return }; print(self.text[self.pos..self.pos + 1]); self.pos += 1",
            // Only ASCII, where every character is one byte.
            "for i in 0..3 { print(\"abc\"[i..i + 1]) }",
            "let s = \"abc\"; for i in 0..s.len() { print(s[i..i + 1]) }",
            "let s = str(\"a b\"); for i in 0..s.len() { print(s[i..i + 1]) }",
            "let n = 12; let s = f\"{n}: {t.len()}, {n > 1}\"; for i in 0..s.len() { print(s[i..i + 1]) }",
            "for s in [\"ab\", \"cd\"] { for i in 0..s.len() { print(s[i..i + 1]) } }",
            "for s in \"ab cd\".split(\" \") { for i in 0..s.len() { print(s[i..i + 1]) } }",
            "let s = t.is_empty() ? \"yes\" : \"no\"; for i in 0..s.len() { print(s[i..i + 1]) }",
            "for s in [\"abc\"; 2] { for i in 0..s.len() { print(s[i..i + 1]) } }",
            "for k, v in [\"ab\": \"cd\"] { for i in 0..2 { print(k[i..i + 1], v[i..i + 1]) } }",
            "let s = if t.is_empty() { \"a\" } else if t.len() > 1 { \"b\" } else { \"c\" }; for i in 0..1 { print(s[i..i + 1]) }",
            "let s = when t.len() { 1 { \"a\" } _ { return } }; for i in 0..1 { print(s[i..i + 1]) }",
            "let s = \"a\".slice(0, 1) else { return }; for i in 0..1 { print(s[i..i + 1]) }",
            // Not a text.
            "let xs = [1, 2]; for i in 0..2 { print(xs[i]) }",
        ] {
            assert_eq!(cuts(body).len(), 0, "{body}");
        }
    }

    #[test]
    fn a_function_that_only_gets_ascii() {
        let word = "fn word(s: &str) { for i in 0..s.len() { print(s[i..i + 1]) } }\n";
        let count = |rest: &str| {
            let all = lints(&format!("{word}{rest}\n"));
            assert!(all.iter().all(|l| l.severity != Severity::Error), "{all:?}");
            all.iter().filter(|l| l.rule == "split-character").count()
        };
        assert_eq!(count("fn main() { word(\"true\"); word(\"null\") }"), 0);
        assert_eq!(count("fn main() { word(\"true\"); word(\"é\") }"), 1);
        assert_eq!(count("fn main() { word(\"é\"); word(\"true\") }"), 1);
        assert_eq!(
            count("fn main() { word(\"a\"); let f = word; f(\"é\") }"),
            1
        );
        assert_eq!(count("fn main() {}"), 1);
        // Another module can call it with anything.
        let public = format!("pub {word}fn main() {{ word(\"a\") }}\n");
        assert_eq!(lints(&public).len(), 1);
        // Files in one folder can use each other's functions, but every file gets its own warnings.
        let path = |name: &str| {
            std::env::temp_dir()
                .join(format!("kraken_cuts_{}", std::process::id()))
                .join(name)
        };
        fs::create_dir_all(path("net")).expect("a new folder");
        let warnings = |use_in_b: &str| {
            let files = [
                (
                    "main.kr",
                    "import \"net\"\n\nfn main() { net.a() }\n".to_string(),
                ),
                ("net/a.kr", format!("{word}pub fn a() {{ word(\"a\") }}\n")),
                ("net/b.kr", format!("fn b() {{ {use_in_b} }}\n")),
            ];
            for (name, src) in files {
                fs::write(path(name), src).expect("writes");
            }
            ["main.kr", "net/a.kr", "net/b.kr"].map(|name| {
                let project = modules::load(&path(name), &Unsaved::new()).expect("loads");
                assert!(project.files.iter().all(|file| file.errors.is_empty()));
                let file = &project.files[0].program;
                let analysis = Analysis::of_project(&project, file, |f| f.module == 0);
                let cuts = analysis.lints.iter();
                cuts.filter(|l| l.rule == "split-character").count()
            })
        };
        let found = [
            warnings("word(\"b\")"),
            warnings("word(\"é\")"),
            warnings("let t = str(\"é\"); for i in 0..2 { print(t[i..i + 1]) }"),
        ];
        fs::remove_dir_all(path("")).expect("removes");
        assert_eq!(found, [[0, 0, 0], [0, 1, 0], [0, 0, 1]]);
    }

    #[test]
    fn a_slice_that_never_stops_the_program() {
        let start = "fn main() {\n    let t = read_file(\"a\") else str(\"\")\n    for i in 0..t.len() {\n        ";
        for (code, want, help) in [
            (
                "if t[i..i + 1] == \":\" { print(i) }",
                "if (t.slice(i, i + 1) else \"\") == \":\" { print(i) }",
                "write `(t.slice(i, i + 1) else \"\")`, which gives `\"\"` there",
            ),
            (
                "print(t[i..i + 1] == \":\")",
                "print((t.slice(i, i + 1) else \"\") == \":\")",
                "write `(t.slice(i, i + 1) else \"\")`, which gives `\"\"` there",
            ),
            (
                "print(\":\" == t[i..i + 1])",
                "print(\":\" == (t.slice(i, i + 1) else \"\"))",
                "write `(t.slice(i, i + 1) else \"\")`, which gives `\"\"` there",
            ),
            (
                "print(t[\n            i..i + 1\n        ], 1)",
                "print(t.slice(\n            i, i + 1\n        ) else \"\", 1)",
                "write `t.slice(i, i + 1) else \"\"`, which gives `\"\"` there",
            ),
            (
                "print((\n            t\n        )[i..i + 1], 1)",
                "print((\n            t\n        ).slice(i, i + 1) else \"\", 1)",
                "",
            ),
            (
                "let c = t[i..i + 1]\n        print(c)",
                "let c = t.slice(i, i + 1) else \"\"\n        print(c)",
                "write `t.slice(i, i + 1) else \"\"`, which gives `\"\"` there",
            ),
            // Without parentheses, `.trim()` would be for the `""`.
            (
                "let c = t[i..i + 1]\n            .trim()\n        print(c)",
                "let c = (t.slice(i, i + 1) else \"\")\n            .trim()\n        print(c)",
                "write `(t.slice(i, i + 1) else \"\")`, which gives `\"\"` there",
            ),
            (
                "let c = t[i..i + 1] // a\n\n            // b\n            .trim()\n        print(c)",
                "let c = (t.slice(i, i + 1) else \"\") // a\n\n            // b\n            .trim()\n        print(c)",
                "write `(t.slice(i, i + 1) else \"\")`, which gives `\"\"` there",
            ),
            (
                "print(t[i..i + 1]\n            .trim())",
                "print((t.slice(i, i + 1) else \"\")\n            .trim())",
                "write `(t.slice(i, i + 1) else \"\")`, which gives `\"\"` there",
            ),
            (
                "print(t[i..=i], 1)",
                "print(t.slice(i, i + 1) else \"\", 1)",
                "write `t.slice(i, i + 1) else \"\"`, which gives `\"\"` there",
            ),
            (
                "print(t[i..=i + 1], 1)",
                "print(t.slice(i, i + 1 + 1) else \"\", 1)",
                "write `t.slice(i, i + 1 + 1) else \"\"`, which gives `\"\"` there",
            ),
            (
                "print(t[i..i + 1], 1)",
                "print(t.slice(i, i + 1) else \"\", 1)",
                "write `t.slice(i, i + 1) else \"\"`, which gives `\"\"` there",
            ),
            (
                "let c = t[i..i + 1]; let d = t[i..i + 1]\n        print(c, d)",
                "let c = t.slice(i, i + 1) else \"\"; let d = t[i..i + 1]\n        print(c, d)",
                "write `t.slice(i, i + 1) else \"\"`, which gives `\"\"` there",
            ),
            (
                "print(&t[i..i + 1].to_upper())",
                "print(&(t.slice(i, i + 1) else \"\").to_upper())",
                "write `(t.slice(i, i + 1) else \"\")`, which gives `\"\"` there",
            ),
            (
                "print(t /* a */ [i /* b */ .. /* c */ i + 1 /* d */], 1)",
                "print(t /* a */ .slice(i /* b */ ,  /* c */ i + 1 /* d */) else \"\", 1)",
                "write `t.slice(i, i + 1) else \"\"`, which gives `\"\"` there",
            ),
        ] {
            let src = format!("{start}{code}\n    }}\n}}\n");
            let lint = lints(&src)
                .into_iter()
                .find(|l| l.rule == "split-character");
            let lint = lint.expect(code);
            // Code on several lines is too long for it.
            assert_eq!(lint.help.unwrap_or_default(), help);
            assert_eq!(
                lint.notes,
                ["`i` counts bytes, and a character such as `é` takes 2 of them"]
            );
            let fix = lint.fix.expect("a fix");
            // It changes what the program does, so `--fix` leaves it alone.
            assert!(!fix.safe);
            let after = apply(&src, fix.edits);
            assert_eq!(after, format!("{start}{want}\n    }}\n}}\n"));
            assert!(lints(&after).is_empty(), "{after}");
        }
    }

    /// The library is careful with this, so a warning there would be a wrong one.
    #[test]
    fn no_warnings_in_the_library() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib");
        let mut folders = vec![folder];
        let mut files = 0;
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("a folder") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "kr") {
                    let project = modules::load(&path, &Unsaved::new()).expect("loads");
                    let file = &project.files[0].program;
                    let analysis = Analysis::of_project(&project, file, |f| f.module == 0);
                    let mut lints = analysis.lints.iter();
                    let cuts = lints.find(|l| l.rule == "split-character");
                    assert!(cuts.is_none(), "{path:?}: {cuts:?}");
                    files += 1;
                }
            }
        }
        assert!(files > 40, "{files}");
    }

    /// `A(n) | B(n)`, where both `n` are one variable.
    #[test]
    fn several_values_in_an_arm() {
        let start = "enum E { A(n: int), B(n: int), C }\n";
        let when = |arms: &str| format!("{start}fn f(e: E) {{\n    when e {{ {arms} }}\n}}\n");
        assert_eq!(found(&when("A(n) | B(n) { print(n) } C {}")), []);
        assert_eq!(found(&when("A(_) | B(_) | C {}")), []);

        // Reading it once is enough, and otherwise both get the new name.
        let src = when("A(n) | B(n) {} C {}");
        assert_eq!(found(&src), [("unused-variable", "n".to_string())]);
        let after = fixed(&src, "unused-variable");
        assert_eq!(after, when("A(_n) | B(_n) {} C {}"));
        assert_eq!(found(&after), []);

        // Every value counts for what is missing.
        let src = when("C | A(_) {}");
        assert_eq!(fixed(&src, "missing-arm"), when("C | A(_) {}\nB(n) {}"));
        let src = when("C | E.A(_) {}");
        assert_eq!(fixed(&src, "missing-arm"), when("C | E.A(_) {}\nE.B(n) {}"));
        let all = "fn f(b: bool, n: int) {\n    when b { true | false {} }\n    when n { 1 | 2 {} _ {} }\n}\n";
        assert_eq!(found(all), []);
    }

    /// The compiler says which value it is, and one message in a place is enough.
    #[test]
    fn the_same_value_twice_in_a_when() {
        let start = "enum E { A(int), B(int), C }\n";
        for (arms, rule, at) in [
            (
                "when e { A(_) {} C | A(_) {} _ {} }",
                "duplicate-arm",
                "A(_)",
            ),
            ("when e { C | C {} _ {} }", "duplicate-arm", "C"),
            ("when n { 1 {} 2 | 1 {} _ {} }", "duplicate-arm", "1"),
            ("when n { 0 {} -0 {} _ {} }", "duplicate-arm", "-0"),
            ("when n { 16 {} 0x10 {} _ {} }", "duplicate-arm", "0x10"),
            (
                "when s { \"a\" {} \"a\" {} _ {} }",
                "duplicate-arm",
                "\"a\"",
            ),
            (
                "when o { none {} 1 | none {} _ {} }",
                "duplicate-arm",
                "none",
            ),
            ("when n { 1 {} _ {} 1 {} }", "duplicate-arm", "1"),
            ("when n { 1 {} _ {} 2 | 2 {} }", "duplicate-arm", "2"),
            ("when x { 0.0 {} -0.0 {} _ {} }", "duplicate-arm", "-0.0"),
            ("when x { 1.5 {} 1.50 {} _ {} }", "duplicate-arm", "1.50"),
            ("when n { 1 {} _ {} 2 | 3 {} }", "duplicate-arm", "2 | 3"),
            ("when n { 1 {} _ {} _ {} }", "duplicate-arm", "_"),
        ] {
            let src = format!(
                "{start}fn f(e: E, n: int, x: float, s: &str, o: int?) {{\n    {arms}\n}}\n"
            );
            let all = lints(&src);
            let here = all
                .iter()
                .filter(|l| l.span.start > src.len() - arms.len() - 4);
            let here: Vec<_> = here.collect();
            assert_eq!(here.len(), 1, "{arms}: {here:?}");
            let text = &src[here[0].span.start..here[0].span.end];
            assert_eq!((here[0].rule, text), (rule, at), "{arms}");
            // Only an arm after `_` is a warning.
            let is_warning = ["2 | 3", "_"].contains(&at) && rule != "error";
            assert_eq!(here[0].severity == Severity::Warning, is_warning, "{arms}");
        }
    }

    #[test]
    fn missing_arms_look_like_the_others() {
        let start = "enum E {\n    A\n    B(int, a: int, int)\n}\n";
        for (arms, want) in [
            ("A {}", "A {}\nB(b, a, c) {}"),
            ("E.A {}", "E.A {}\nE.B(b, a, c) {}"),
        ] {
            let src = format!("{start}fn main() {{\n    when E.A {{\n        {arms}\n    }}\n}}\n");
            let after = fixed(&src, "missing-arm");
            assert!(after.contains(want), "{after}");
            assert!(
                lints(&after).iter().all(|l| l.severity != Severity::Error),
                "{after}"
            );
        }
        // Anything that isn't an enum or a `bool` needs a `_`.
        for value in ["o", "[1]", "1.5", "P(a: 1)"] {
            let src = format!(
                "struct P {{ a: int }}\nfn main() {{\n    let o: int? = 1\n    print(o)\n    when {value} {{ none {{}} }}\n}}\n"
            );
            let after = fixed(&src, "missing-arm");
            assert!(after.contains("none {}\n_ {} }"), "{after}");
        }
    }

    /// Once a fix for an error is used, that error is gone.
    #[test]
    fn every_fix_for_an_error_helps() {
        let mut used = 0;
        for file in [
            include_str!("../tests/programs/borrows_refused.txt"),
            include_str!("../tests/programs/closing_refused.txt"),
            include_str!("../tests/programs/equality_refused.txt"),
            include_str!("../tests/programs/functions_refused.txt"),
            include_str!("../tests/programs/closures_refused.txt"),
            include_str!("../tests/programs/stored_closures_refused.txt"),
            include_str!("../tests/programs/closure_errors_refused.txt"),
            include_str!("../tests/programs/list_functions_refused.txt"),
            include_str!("../tests/programs/generics_refused.txt"),
            include_str!("../tests/programs/loops_refused.txt"),
            include_str!("../tests/programs/struct_keys_refused.txt"),
            include_str!("../tests/programs/pointer_equality_refused.txt"),
            include_str!("../tests/programs/methods_refused.txt"),
            include_str!("../tests/programs/taken_refused.txt"),
            include_str!("../tests/programs/moved_refused.txt"),
            include_str!("../tests/programs/lists_refused.txt"),
            include_str!("../tests/programs/bytes_refused.txt"),
            include_str!("../tests/programs/text_refused.txt"),
            include_str!("../tests/programs/quoted_refused.txt"),
            include_str!("../tests/programs/fields_refused.txt"),
            include_str!("../tests/programs/values_refused.txt"),
        ] {
            for (name, src, _) in checker::tests::programs(file) {
                let before = lints(&src);
                let errors = before.iter().filter(|l| l.severity == Severity::Error);
                for (lint, fix) in errors.filter_map(|l| Some((l, l.fix.clone()?))) {
                    let same = |l: &&Lint| l.message == lint.message;
                    let after = apply(&src, fix.edits);
                    let left = lints(&after).iter().filter(same).count();
                    let is_less = left < before.iter().filter(same).count();
                    assert!(is_less, "{name}: {}\n{}\n{after}", lint.message, fix.title);
                    used += 1;
                }
            }
        }
        assert!(used > 40, "{used}");
    }

    #[test]
    fn a_sum_with_a_text_becomes_one_text() {
        let src = "fn main() {\n    let n = 1\n    print(n + \"x\")\n}\n";
        assert_eq!(fixed(src, "error"), "fn main() {\n    let n = 1\n    print(f\"{n}x\")\n}\n");
        // The comment would be lost.
        let src = "fn main() {\n    let n = 1\n    print(\n        n + // the number\n            \"x\",\n    )\n}\n";
        let all = lints(src);
        assert_eq!(all.iter().map(|l| (l.rule, l.fix.is_some())).collect::<Vec<_>>(), [("error", false)]);
    }

    #[test]
    fn the_checkers_from_advice_comes_first() {
        let src = "fn f(x: &str from y) {}\nfn main() { f(\"a\") }\n";
        let all = lints(src);
        let lint = all.iter().find(|l| l.severity == Severity::Error);
        let lint = lint.expect("an error");
        assert_eq!(
            (lint.rule, lint.help.as_deref()),
            ("error", Some("remove this `from`"))
        );
        assert_eq!(
            fixed(src, "error"),
            "fn f(x: &str) {}\nfn main() { f(\"a\") }\n"
        );
        let src = "struct Q { b: int }\nstruct P { a: &Q }\nfn f(p: &P) -> &int from p.a.bb { return &p.a.b }\n";
        assert!(fixed(src, "error").contains("from p.a {"));
        // A parameter can't hold a borrow from itself, so it isn't suggested.
        let src = "fn f(out: &mut [&str] from ou, a: &str) { out.push(a) }";
        assert!(
            lints(src)
                .iter()
                .all(|l| l.help.as_deref() != Some("did you mean `out`?"))
        );
    }

    #[test]
    fn a_letter_needs_no_cast_to_a_u8() {
        let count = |src: &str| lints(src).iter().filter(|l| l.rule == "letter-cast").count();
        let programs = checker::tests::programs(include_str!("../tests/programs/letters_run.txt"));
        let of = |name: &str| programs.iter().find(|(n, ..)| *n == name).map(|(_, src, _)| count(src));
        assert_eq!((of("casts_that_can_go"), of("casts_that_have_to_stay")), (Some(26), Some(3)));
        let main = |body: &str| format!("fn main() {{\n    let b = 1u8\n    {body}\n}}\n");
        for (before, after) in [
            ("print(b == 'a' as u8)", "print(b == 'a')"),
            ("print('\\n' as u8 == b)", "print('\\n' == b)"),
            ("let c: u8 = 'a' /* c */ as u8\n    print(c)", "let c: u8 = 'a' /* c */\n    print(c)"),
        ] {
            assert_eq!(fixed(&main(before), "letter-cast"), main(after));
        }
        for body in ["print('a' as u8)", "let c: u8 = 'é' as u8\n    print(c)", "print(b as int == 'a' as int)"] {
            assert_eq!(count(&main(body)), 0, "{body}");
        }
    }

    #[test]
    fn a_block_that_only_gives_a_value() {
        const START: &str = "fn load() -> int fails str { return 1 }\nfn both() -> int? fails str { return 1 }\nfn find() -> int? { return 1 }\n";
        let main = |body: &str| format!("{START}fn main() {{\n    let n = 2\n    let mut m = n\n    {body}\n    print(m)\n}}\n");
        for (before, after) in [
            ("m = load() else _ { 0 }", "m = load() else 0"),
            ("m = load() else err { -1 }", "m = load() else -1"),
            ("m = load() else _ {\n        n\n    }", "m = load() else n"),
            ("m = load() else _ { (n) }", "m = load() else (n)"),
            ("m = find() else { 3 }", "m = find() else 3"),
            ("let a = load() else _ { 0 }\n    m = a", "let a = load() else 0\n    m = a"),
        ] {
            assert_eq!(fixed(&main(before), "long-else"), main(after));
        }
        for body in [
            // `both() else 0` isn't allowed, and the others would lose something or mean something else.
            "let a = both() else _ { 0 }\n    print(a)",
            "let a = both() else _ { none }\n    print(a)",
            "m = load() else _ { 0 } + 1",
            "m = load() else _ {\n        // Nothing to load.\n        0\n    }",
            "m = load() else _ { /* c */ 0 }",
            "m = load() else err { err.len() as int }",
            "m = load() else _ { print(n); 0 }",
            "m = load() else _ { return }",
            "m = load() else err { print(err); 0 }",
            "load() else _ { }",
            "m = load() else 0",
        ] {
            let found = lints(&main(body)).into_iter().any(|lint| lint.rule == "long-else");
            assert!(!found, "{body}");
        }
    }

    #[test]
    fn fixes_keep_comments_and_parentheses() {
        let main = |body: &str| format!("fn main() {{\n    let x = 1 > 0\n    {body}\n}}\n");
        for (rule, before, after) in [
            (
                "unused-mut",
                "let/* c */mut a = x\n    print(a)",
                "let/* c */a = x\n    print(a)",
            ),
            (
                "unused-mut",
                "let /* c */ mut a = x\n    print(a)",
                "let /* c */ a = x\n    print(a)",
            ),
            (
                "unused-mut",
                "let mut /* c */ a = x\n    print(a)",
                "let /* c */ a = x\n    print(a)",
            ),
            (
                "unused-mut",
                "let   mut a = x\n    print(a)",
                "let   a = x\n    print(a)",
            ),
            (
                "unused-variable",
                "let mut a = x\n    (/* c */ a) = x",
                "let mut _a = x\n    (/* c */ _a) = x",
            ),
            ("bool-compare", "if (x == true) {}", "if (x) {}"),
            ("bool-compare", "if (false == x) {}", "if (!x) {}"),
            ("bool-compare", "if x == (true) {}", "if x {}"),
            ("bool-compare", "if x == /* c */ true {}", "if x /* c */ {}"),
            ("bool-compare", "if /* c */ true == x {}", "if /* c */ x {}"),
            ("bool-compare", "if false ==\n        x {}", "if !x {}"),
            ("bool-compare", "if x ==\n        true {}", "if x {}"),
            (
                "bool-compare",
                "let a = true ==\n\n        x\n    print(a)",
                "let a = x\n    print(a)",
            ),
            (
                "bool-compare",
                "let a = (x) != true\n    print(a)",
                "let a = !(x)\n    print(a)",
            ),
            (
                "unknown-name",
                "let y = (/* c */ xx)",
                "let y = (/* c */ x)",
            ),
        ] {
            assert_eq!(fixed(&main(before), rule), main(after));
        }
        // The comment would end the line before the value.
        let src = main("if false == // c\n        x {}");
        let found = lints(&src).into_iter().find(|l| l.rule == "bool-compare");
        assert!(found.expect("a warning").fix.is_none());
        let src =
            "enum E { A, B }\nfn main(e: E) {\n    when e {\n        A {} // about A\n    }\n}\n";
        assert!(fixed(src, "missing-arm").contains("A {} // about A\nB {}"));
        let src = "fn f(o: &mut [&str] /* c */ from b, a: &str, b: &str) { o.push(a) o.push(b) }";
        let new = fixed(&src.replace(") o", ")\n o"), "error");
        assert!(new.contains("/* c */") && new.contains(" from "), "{new}");
        assert!(
            parser::parse(&lexer::lex(&new).expect("lexes")).is_ok(),
            "{new}"
        );
    }

    /// A comment between any two words of a program with every kind of fix has to survive the fix.
    #[test]
    fn fixes_work_with_comments_anywhere() {
        let src = "\
enum E { A, B(n: int) }

fn f(out: &mut [&str], a: &str) { out.push(a) }

fn main(e: E, unused: int) {
    let mut a = 1 > 0
    if (a == true) { print(1) }
    if false == (a) { print(2) }
    let b = 2
    (b) = 3
    when e {
        A {}
    }
    print(aa)
}
";
        let starts: Vec<usize> = lexer::lex(src)
            .expect("lexes")
            .iter()
            .map(|t| t.span.start)
            .collect();
        let start = src.find("fn f").expect("a function");
        let function = start + 1..start + src[start..].find('\n').expect("a line");
        let mut tried = 0;
        // The second one has a line that looks like another comment.
        let comments = ["/* c */", "/* c\n// c */\n"];
        for (at, comment) in starts.iter().flat_map(|&at| comments.map(|c| (at, c))) {
            let new = format!("{}{comment}{}", &src[..at], &src[at..]);
            let Ok(program) = parser::parse(&lexer::lex(&new).expect("lexes")) else {
                continue;
            };
            for lint in check(&new, &program, &Analysis::new(&program)) {
                let Some(fix) = lint.fix else { continue };
                let after = apply(&new, fix.edits);
                let parses = lexer::lex(&after).and_then(|t| parser::parse(&t)).is_ok();
                assert!(parses, "{}:\n{after}", fix.title);
                // Only a comment inside a function goes away with it.
                let is_removed = fix.title == "Remove `f`" && function.contains(&at);
                let is_there = after.contains(comment.trim_end());
                assert_eq!(is_there, !is_removed, "{}:\n{after}", fix.title);
                tried += 1;
            }
        }
        assert!(tried > 500, "{tried}");
    }

    #[test]
    fn allow_only_counts_in_a_comment() {
        let rules = |src: &str| -> Vec<&str> { lints(src).iter().map(|l| l.rule).collect() };
        let text = "fn main() {\n    let a = \"// lint: allow(unused-variable)\"\n}\n";
        assert_eq!(rules(text), ["unused-variable"]);
        let comment = "fn main() {\n    let a = \"x\" // lint: allow(naming, unused-variable)\n}\n";
        assert_eq!(rules(comment), Vec::<&str>::new());
    }
}
