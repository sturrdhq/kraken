//! `kraken fmt`: prints a Kraken file in one standard style.
//!
//! The printer walks the AST to decide the layout, but every word it prints is copied from the
//! original tokens. Comments and literals therefore come out exactly as they were written. Before
//! returning, the result is parsed again and compared with the original, so formatting can never
//! change what a program means.

use std::collections::HashMap;

use crate::ast::*;
use crate::lexer;
use crate::lint::apply;
use crate::parser;
use crate::span::{Diagnostic, Span};
use crate::token::{Token, TokenKind};

const WIDTH: usize = 100;
const INDENT: usize = 4;
const MAX_PASSES: usize = 5;

#[derive(Debug)]
pub enum FormatError {
    /// The file has syntax errors, so there is nothing safe to format.
    Syntax(Vec<Diagnostic>),
    /// The formatted text did not parse back to the same program. This is a formatter bug.
    Mismatch,
}

pub fn format_source(src: &str) -> Result<String, FormatError> {
    let mut out = format_once(src)?;
    // A comment in the middle of an expression moves to the end of its line, and the expression may
    // then fit on fewer lines. Repeat, so that formatting a formatted file changes nothing.
    for _ in 0..MAX_PASSES {
        let next = format_once(&out)?;
        if next == out {
            break;
        }
        out = next;
    }
    Ok(out)
}

/// Formats only what is on some lines of the file: `lines` goes from the start of the first one to the
/// end of the last one, without its line break. Returns what to write in which places.
pub fn format_lines(src: &str, lines: Span) -> Result<Vec<(Span, String)>, FormatError> {
    let mut new = format_source(src)?;
    if src.contains("\r\n") {
        new = new.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let is_inside = |span: Span| lines.start <= span.start && span.end <= lines.end;
    let parts = parts(src, &new)?;
    // Words that change places stay as they are if one of them isn't on the lines. Then what is next to
    // them stays too.
    let stays = |i: usize| parts[i].is_moved && !is_inside(parts[i].old);
    let is_free = |i: usize| !(i > 0 && stays(i - 1) || i + 1 < parts.len() && stays(i + 1));
    let mut edits = Vec::new();
    let mut add = |span: Span, text: &str| {
        if src[span.start..span.end] != *text {
            edits.push((span, text.to_string()));
        }
    };
    let mut start = 0;
    while start < parts.len() {
        let len = parts[start..].iter().position(Part::is_fixed);
        let end = len.map_or(parts.len(), |len| start + len.max(1));
        let run = &parts[start..end];
        // A comma can move over a comment: `1 // one` and then `, 2` becomes `1, // one`. Then everything
        // from one word to the next has to change together.
        let has_comma = run.iter().any(|part| part.commas.0 > 0);
        if run.len() > 1 && has_comma && run.iter().any(|part| part.commas.0 != part.commas.1) {
            let old = Span::new(run[0].old.start, run[run.len() - 1].old.end);
            let to = Span::new(run[0].new.start, run[run.len() - 1].new.end);
            if is_inside(old) && (start..end).all(is_free) {
                add(old, &new[to.start..to.end]);
            }
        } else {
            for i in start..end {
                let (part, text) = (&parts[i], &new[parts[i].new.start..parts[i].new.end]);
                if !part.is_gap && !stays(i) {
                    add(part.old, text);
                } else if part.is_gap && is_free(i) {
                    let gap = gap_in(src, part.old, text, lines);
                    gap.iter().for_each(|(gap, text)| add(*gap, text));
                }
            }
        }
        start = end;
    }
    let tokens = lexer::lex(src).map_err(FormatError::Syntax)?;
    let program = parser::parse(&tokens).map_err(FormatError::Syntax)?;
    match same_program(src, &tokens, &program, &apply(src, edits.clone())) {
        true => Ok(edits),
        false => Err(FormatError::Mismatch),
    }
}

/// A piece of a file before and after formatting: a word, or what is between two of them.
struct Part {
    old: Span,
    new: Span,
    is_gap: bool,
    is_comment: bool,
    /// Several words that are in another order after formatting.
    is_moved: bool,
    /// How many commas and semicolons are in it, before and after.
    commas: (usize, usize),
}

impl Part {
    /// True for a word that no comma can move over.
    fn is_fixed(&self) -> bool {
        !self.is_gap && !self.is_comment && self.commas.0 == self.commas.1
    }
}

/// Cuts a file and its formatted text into the same parts. It starts and ends with a gap.
fn parts(src: &str, new: &str) -> Result<Vec<Part>, FormatError> {
    let (old_words, new_words) = (words(src)?, words(new)?);
    let spans = |words: &[(Span, bool)]| words.iter().map(|word| word.0).collect::<Vec<_>>();
    let (old_spans, new_spans) = (spans(&old_words), spans(&new_words));
    let commas = |text: &str| text.matches([',', ';']).count();
    let between = |src: &str, words: &[Span]| -> usize {
        let gaps = words.windows(2).map(|w| &src[w[0].end..w[1].start]);
        gaps.map(commas).sum()
    };
    let gap = |old: Span, to: Span| Part {
        old,
        new: to,
        is_gap: true,
        is_comment: false,
        is_moved: false,
        commas: (
            commas(&src[old.start..old.end]),
            commas(&new[to.start..to.end]),
        ),
    };
    let mut parts = Vec::new();
    // These are the same words, except where a comment has moved over some of them.
    let (mut old_end, mut new_end) = (0, 0);
    let mut i = 0;
    while i < old_spans.len().min(new_spans.len()) {
        let count = same_words(src, &old_spans[i..], new, &new_spans[i..]);
        let (from, to) = (&old_spans[i..i + count], &new_spans[i..i + count]);
        parts.push(gap(
            Span::new(old_end, from[0].start),
            Span::new(new_end, to[0].start),
        ));
        (old_end, new_end) = (from[count - 1].end, to[count - 1].end);
        parts.push(Part {
            old: Span::new(from[0].start, old_end),
            new: Span::new(to[0].start, new_end),
            is_gap: false,
            is_comment: old_words[i..i + count].iter().all(|word| word.1),
            is_moved: count > 1,
            commas: (between(src, from), between(new, to)),
        });
        i += count;
    }
    parts.push(gap(
        Span::new(old_end, src.len()),
        Span::new(new_end, new.len()),
    ));
    Ok(parts)
}

/// Everything that formatting keeps: the comments, and all tokens except commas and semicolons. The
/// comments are marked with `true`.
fn words(src: &str) -> Result<Vec<(Span, bool)>, FormatError> {
    use TokenKind::{Comma, Eof, Newline, Semicolon};
    let tokens = lexer::lex(src).map_err(FormatError::Syntax)?;
    let comments = comments(src, &tokens).into_iter();
    let mut words: Vec<(Span, bool)> = comments
        .map(|c| (Span::new(c.start, c.start + c.text.len()), true))
        .collect();
    let kept = tokens
        .iter()
        .filter(|t| !matches!(t.kind, Newline | Semicolon | Comma | Eof));
    words.extend(kept.map(|t| (t.span, false)));
    words.sort_by_key(|(word, _)| (word.start, word.end));
    Ok(words)
}

/// How many words from here on are the same ones on both sides, in any order. Mostly it is one.
fn same_words(old: &str, old_words: &[Span], new: &str, new_words: &[Span]) -> usize {
    let mut left: HashMap<&str, isize> = HashMap::new();
    for (i, (a, b)) in old_words.iter().zip(new_words).enumerate() {
        *left.entry(&old[a.start..a.end]).or_default() += 1;
        *left.entry(&new[b.start..b.end]).or_default() -= 1;
        if left.values().all(|&n| n == 0) {
            return i + 1;
        }
    }
    old_words.len()
}

/// What to write between two words, if some of it is on these lines. Nothing outside of them changes,
/// so a line break at the edge has to stay.
fn gap_in(src: &str, gap: Span, new: &str, lines: Span) -> Option<(Span, String)> {
    let (starts, ends) = (lines.start <= gap.start, gap.end <= lines.end);
    if starts && ends {
        return Some((gap, new.to_string()));
    }
    let has_comma = |text: &str| text.contains([',', ';']);
    let breaks = |text: &str| text.matches('\n').count();
    let new_line = if new.contains("\r\n") { "\r\n" } else { "\n" };
    let first = new.find(new_line)?;
    let last = new.rfind('\n')? + 1;
    if ends && lines.start <= gap.end {
        // The lines start in this gap.
        let (outside, inside) = (&src[gap.start..lines.start], &src[lines.start..gap.end]);
        let blank = breaks(new).saturating_sub(breaks(outside));
        let text = new_line.repeat(blank) + &new[last..];
        let fits = !has_comma(inside) && !has_comma(&text);
        return fits.then(|| (Span::new(lines.start, gap.end), text));
    }
    if starts && gap.start <= lines.end {
        // They end in it.
        let outside = &src[lines.end..gap.end];
        let blank = breaks(new).saturating_sub(breaks(outside));
        let text = new[..first].to_string() + &new_line.repeat(blank);
        let fits = !has_comma(outside) && !has_comma(&new[first..]);
        return fits.then(|| (Span::new(gap.start, lines.end), text));
    }
    None
}

fn format_once(src: &str) -> Result<String, FormatError> {
    let tokens = lexer::lex(src).map_err(FormatError::Syntax)?;
    let program = parser::parse(&tokens).map_err(FormatError::Syntax)?;
    let out = Printer::new(src, &tokens).program(&program);
    if same_program(src, &tokens, &program, &out) {
        Ok(out)
    } else {
        Err(FormatError::Mismatch)
    }
}

/// Checks that two sources have the same tokens, comments and AST. Commas and semicolons are left
/// out, because the formatter adds and removes optional ones.
fn same_program(src: &str, tokens: &[Token], program: &Program, out: &str) -> bool {
    let Ok(new_tokens) = lexer::lex(out) else {
        return false;
    };
    let Ok(new_program) = parser::parse(&new_tokens) else {
        return false;
    };
    let significant = |tokens: &[Token]| -> Vec<TokenKind> {
        tokens
            .iter()
            .map(|t| t.kind.clone())
            .filter(|k| {
                !matches!(
                    k,
                    TokenKind::Newline | TokenKind::Semicolon | TokenKind::Comma
                )
            })
            .collect()
    };
    // Read straight from the text, so that a comment that changes places is noticed.
    let comments = |src: &str, tokens: &[Token]| -> Vec<String> {
        comments(src, tokens).into_iter().map(|c| c.text).collect()
    };
    let tree = |p: &Program| p.format_tree().replace(" (;)", "");
    significant(tokens) == significant(&new_tokens)
        && comments(src, tokens) == comments(out, &new_tokens)
        && tree(program) == tree(&new_program)
}

// -------------------------------------------------------------------------------------------------
// Tokens with their comments
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Comment {
    /// Where it starts in the text.
    pub start: usize,
    pub text: String,
    pub is_line: bool,
    /// Line breaks between this comment and whatever comes before it.
    newlines_before: usize,
    newline_after: bool,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokenKind,
    span: Span,
    /// Comments printed before this token.
    lead: Vec<Comment>,
    /// Comments on the same line, after this token.
    trail: Vec<Comment>,
    /// Line breaks directly before this token (after its last leading comment).
    newlines_before: usize,
    /// True when there is any line break between the previous token and this one.
    on_new_line: bool,
}

/// Pairs every token with the comments around it. Newline tokens are dropped.
fn attach_comments(src: &str, tokens: &[Token]) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::with_capacity(tokens.len());
    let mut pos = if src.starts_with('\u{FEFF}') { 3 } else { 0 };
    for tok in tokens {
        if tok.kind == TokenKind::Newline {
            continue;
        }
        let (comments, newlines) = scan_gap(src, pos, tok.span.start);
        let on_new_line = newlines > 0 || comments.iter().any(|c| c.newlines_before > 0);
        // Comments that end the previous token's line belong to it, all of them together.
        let same_line = comments.iter().take_while(|c| c.newlines_before == 0);
        let same_line = same_line.count();
        let ends_line = |c: &Comment| c.is_line || c.newline_after;
        let mut lead = comments;
        if let Some(prev) = out.last_mut()
            && lead[..same_line].last().is_some_and(ends_line)
        {
            prev.trail = lead.drain(..same_line).collect();
        }
        out.push(Tok {
            kind: tok.kind.clone(),
            span: tok.span,
            lead,
            trail: Vec::new(),
            newlines_before: newlines,
            on_new_line,
        });
        pos = tok.span.end;
    }
    out
}

/// Every comment in a text, in order.
pub fn comments(src: &str, tokens: &[Token]) -> Vec<Comment> {
    let mut pos = 0;
    let mut all = Vec::new();
    for token in tokens.iter().filter(|t| t.kind != TokenKind::Newline) {
        all.extend(scan_gap(src, pos, token.span.start).0);
        pos = token.span.end;
    }
    all
}

/// Reads the comments between two tokens, and counts the line breaks after the last one.
fn scan_gap(src: &str, start: usize, end: usize) -> (Vec<Comment>, usize) {
    let bytes = src.as_bytes();
    let mut comments: Vec<Comment> = Vec::new();
    let mut newlines = 0;
    let mut pos = start;
    while pos < end {
        if bytes[pos] == b'\n' {
            newlines += 1;
            if newlines == 1
                && let Some(last) = comments.last_mut()
            {
                last.newline_after = true;
            }
            pos += 1;
        } else if bytes[pos] == b'/' && pos + 1 < end && matches!(bytes[pos + 1], b'/' | b'*') {
            let is_line = bytes[pos + 1] == b'/';
            let stop = if is_line {
                src[pos..end].find('\n').map_or(end, |n| pos + n)
            } else {
                block_comment_end(bytes, pos, end)
            };
            comments.push(Comment {
                start: pos,
                text: src[pos..stop].trim_end().to_string(),
                is_line,
                newlines_before: newlines,
                newline_after: false,
            });
            newlines = 0;
            pos = stop;
        } else {
            pos += 1;
        }
    }
    (comments, newlines)
}

pub fn block_comment_end(bytes: &[u8], start: usize, end: usize) -> usize {
    let mut depth = 0usize;
    let mut pos = start;
    while pos + 1 < end {
        match (bytes[pos], bytes[pos + 1]) {
            (b'/', b'*') => {
                depth += 1;
                pos += 2;
            }
            (b'*', b'/') => {
                depth -= 1;
                pos += 2;
                if depth == 0 {
                    return pos;
                }
            }
            _ => pos += 1,
        }
    }
    end
}

// -------------------------------------------------------------------------------------------------
// Layout documents
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Doc {
    Nil,
    Text(String),
    Concat(Vec<Doc>),
    /// Printed on one line when it fits, otherwise every `Line` and `Soft` directly inside breaks.
    Group(Box<Doc>, bool),
    Indent(Box<Doc>),
    /// Something that only breaks when nothing before it can: what is before it only fits on a line together with all of this.
    /// The type after the parameters of a function is one, so the parameters break first.
    Last(Box<Doc>),
    /// A space, or a line break when the group breaks.
    Line,
    /// Nothing, or a line break when the group breaks.
    Soft,
    /// Always a line break.
    Hard,
    /// First when the group breaks, second when it stays on one line.
    IfBreak(&'static str, &'static str),
    /// A `//` comment. It is held back until the end of the current line.
    Suffix(String),
    /// A comment in the middle of a line, with the spaces around it. If a `//` comment is still
    /// being held back, this one waits behind it, so that comments never change places.
    Comment(String),
}

fn text(s: impl Into<String>) -> Doc {
    Doc::Text(s.into())
}

fn concat(docs: Vec<Doc>) -> Doc {
    Doc::Concat(docs)
}

fn indent(doc: Doc) -> Doc {
    Doc::Indent(Box::new(doc))
}

/// Builds a group. A comment at the very end is moved out, so it doesn't force the group to break.
fn group(doc: Doc) -> Doc {
    group_with(doc, false)
}

fn group_with(mut doc: Doc, force: bool) -> Doc {
    let mut tail = Vec::new();
    take_trailing_suffix(&mut doc, &mut tail);
    let force = force || must_break(&doc);
    let group = Doc::Group(Box::new(doc), force);
    if tail.is_empty() {
        group
    } else {
        tail.reverse();
        tail.insert(0, group);
        concat(tail)
    }
}

fn take_trailing_suffix(doc: &mut Doc, tail: &mut Vec<Doc>) {
    match doc {
        Doc::Concat(items) => {
            while let Some(last) = items.last_mut() {
                match last {
                    Doc::Nil => {
                        items.pop();
                    }
                    Doc::Suffix(_) => tail.extend(items.pop()),
                    Doc::Concat(_) | Doc::Indent(_) | Doc::Last(_) => {
                        let before = tail.len();
                        take_trailing_suffix(last, tail);
                        let emptied = matches!(last, Doc::Concat(inner) if inner.is_empty());
                        if emptied {
                            items.pop();
                        } else if tail.len() == before {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        }
        Doc::Indent(inner) | Doc::Last(inner) => take_trailing_suffix(inner, tail),
        _ => {}
    }
}

fn must_break(doc: &Doc) -> bool {
    match doc {
        Doc::Hard | Doc::Suffix(_) | Doc::Group(_, true) => true,
        Doc::Concat(items) => items.iter().any(must_break),
        Doc::Indent(inner) | Doc::Last(inner) => must_break(inner),
        _ => false,
    }
}

/// The same document without any place where a line can break. It has no `Hard` in it.
fn on_one_line(doc: Doc) -> Doc {
    match doc {
        Doc::Concat(items) => concat(items.into_iter().map(on_one_line).collect()),
        Doc::Group(inner, _) | Doc::Indent(inner) | Doc::Last(inner) => on_one_line(*inner),
        Doc::Line => text(" "),
        Doc::Soft => Doc::Nil,
        Doc::IfBreak(_, when_flat) => text(when_flat),
        other => other,
    }
}

fn width(s: &str) -> usize {
    s.chars().count()
}

/// Prints a document, breaking groups that don't fit in `WIDTH` columns.
fn render(doc: &Doc) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut suffixes: Vec<&str> = Vec::new();
    // (indentation, whether the enclosing group is broken, document)
    let mut stack: Vec<(usize, bool, &Doc)> = vec![(0, true, doc)];

    fn newline(out: &mut String, suffixes: &mut Vec<&str>, indent: usize) -> usize {
        for (i, comment) in suffixes.drain(..).enumerate() {
            if i > 0 {
                out.push('\n');
                out.push_str(&" ".repeat(indent));
            } else if !out.is_empty() && !out.ends_with(['\n', ' ']) {
                out.push(' ');
            }
            out.push_str(comment);
        }
        out.truncate(out.trim_end_matches(' ').len());
        out.push('\n');
        out.push_str(&" ".repeat(indent));
        indent
    }

    while let Some((ind, broken, doc)) = stack.pop() {
        match doc {
            Doc::Nil => {}
            Doc::Comment(s) if !suffixes.is_empty() => suffixes.push(s.trim()),
            Doc::Text(s) | Doc::Comment(s) => {
                if s.starts_with("/*") && out.ends_with("*/") {
                    out.push(' ');
                }
                out.push_str(s);
                col = match s.rfind('\n') {
                    Some(at) => width(&s[at + 1..]),
                    None => col + width(s),
                };
            }
            Doc::Concat(items) => {
                stack.extend(items.iter().rev().map(|d| (ind, broken, d)));
            }
            Doc::Group(inner, force) => {
                let fits_flat = !force && fits(WIDTH.saturating_sub(col), ind, inner, &stack);
                stack.push((ind, !fits_flat, inner));
            }
            Doc::Indent(inner) => stack.push((ind + INDENT, broken, inner)),
            Doc::Last(inner) => stack.push((ind, broken, inner)),
            Doc::Line if !broken => {
                out.push(' ');
                col += 1;
            }
            Doc::Soft if !broken => {}
            Doc::Line | Doc::Soft | Doc::Hard => col = newline(&mut out, &mut suffixes, ind),
            Doc::IfBreak(when_broken, when_flat) => {
                let s = if broken { when_broken } else { when_flat };
                out.push_str(s);
                col += width(s);
            }
            Doc::Suffix(s) => suffixes.push(s),
        }
    }
    newline(&mut out, &mut suffixes, 0);
    out
}

/// Checks whether `doc` fits on the rest of the line, together with everything that must follow it
/// before the next line break.
fn fits(room: usize, ind: usize, doc: &Doc, rest: &[(usize, bool, &Doc)]) -> bool {
    let mut room = room;
    let mut rest = rest.iter().rev();
    let mut stack: Vec<(usize, bool, &Doc)> = vec![(ind, false, doc)];
    loop {
        let (ind, broken, doc) = match stack.pop() {
            Some(next) => next,
            None => match rest.next() {
                Some(&next) => next,
                None => return true,
            },
        };
        let used = match doc {
            Doc::Nil | Doc::Suffix(_) => 0,
            Doc::Text(s) | Doc::Comment(s) => match s.find('\n') {
                Some(at) => return width(&s[..at]) <= room,
                None => width(s),
            },
            Doc::Concat(items) => {
                stack.extend(items.iter().rev().map(|d| (ind, broken, d)));
                0
            }
            Doc::Group(inner, force) => {
                stack.push((ind, broken || *force, inner));
                0
            }
            Doc::Indent(inner) => {
                stack.push((ind, broken, inner));
                0
            }
            Doc::Last(inner) => {
                stack.push((ind, false, inner));
                0
            }
            Doc::Hard => return true,
            Doc::Line | Doc::Soft if broken => return true,
            Doc::Line => 1,
            Doc::Soft => 0,
            Doc::IfBreak(when_broken, when_flat) => {
                width(if broken { when_broken } else { when_flat })
            }
        };
        if used > room {
            return false;
        }
        room -= used;
    }
}

// -------------------------------------------------------------------------------------------------
// The printer
// -------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum BlockStyle {
    /// Stays on one line if it was written on one line and still fits.
    Auto,
    /// Like `Auto`, but the group around it decides, so `if` and `else` break together.
    Shared,
    /// Always takes several lines.
    Tall,
}

struct Printer<'a> {
    src: &'a str,
    toks: Vec<Tok>,
    /// For every opening bracket, the index of its closing bracket.
    partner: Vec<usize>,
    cur: usize,
    /// Whether this is part of the type after the parameters of a function.
    in_result: bool,
}

impl<'a> Printer<'a> {
    fn new(src: &'a str, tokens: &[Token]) -> Self {
        let toks = attach_comments(src, tokens);
        let mut partner = vec![usize::MAX; toks.len()];
        let mut open = Vec::new();
        for (i, tok) in toks.iter().enumerate() {
            match tok.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => open.push(i),
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    if let Some(start) = open.pop() {
                        partner[start] = i;
                    }
                }
                _ => {}
            }
        }
        Self {
            src,
            toks,
            partner,
            cur: 0,
            in_result: false,
        }
    }

    // --- tokens ---

    fn at(&self, kind: &TokenKind) -> bool {
        self.toks[self.cur].kind == *kind
    }

    /// Prints the next token with its comments.
    fn tok(&mut self) -> Doc {
        let mut docs = Vec::new();
        for comment in std::mem::take(&mut self.toks[self.cur].lead) {
            if comment.newline_after || comment.is_line {
                docs.push(Doc::Comment(comment.text));
                docs.push(Doc::Hard);
            } else if self.at(&TokenKind::Comma) {
                // The comment belongs to what is in front of the comma.
                docs.push(Doc::Comment(format!(" {}", comment.text)));
            } else {
                docs.push(Doc::Comment(format!("{} ", comment.text)));
            }
        }
        docs.push(text(self.source(self.toks[self.cur].span)));
        docs.push(self.take_trail());
        self.cur += 1;
        concat(docs)
    }

    fn source(&self, span: Span) -> &'a str {
        &self.src[span.start..span.end]
    }

    fn take_trail(&mut self) -> Doc {
        let trail = std::mem::take(&mut self.toks[self.cur].trail);
        concat(
            trail
                .into_iter()
                .map(|c| {
                    if c.is_line {
                        Doc::Suffix(c.text)
                    } else {
                        Doc::Comment(format!(" {}", c.text))
                    }
                })
                .collect(),
        )
    }

    /// Leaves out optional commas and semicolons, but keeps their comments.
    fn drop_separators(&mut self) -> Doc {
        let mut docs = Vec::new();
        while matches!(
            self.toks[self.cur].kind,
            TokenKind::Comma | TokenKind::Semicolon
        ) {
            let mut lead = std::mem::take(&mut self.toks[self.cur].lead);
            let same_line = lead.iter().take_while(|c| c.newlines_before == 0).count();
            let here = lead.drain(..same_line);
            docs.extend(here.map(|c| Doc::Comment(format!(" {}", c.text))));
            if lead.is_empty() {
                docs.push(self.take_trail());
            } else {
                // The rest are on lines of their own, so they go above whatever comes next.
                lead.append(&mut self.toks[self.cur].trail);
                lead.append(&mut self.toks[self.cur + 1].lead);
                self.toks[self.cur + 1].lead = lead;
            }
            self.cur += 1;
        }
        concat(docs)
    }

    /// Starts a new line for the next statement, field or arm, and prints the comments above it.
    /// At most one blank line is kept, and none at the start of a block.
    fn start_line(&mut self, first: bool, docs: &mut Vec<Doc>) {
        let lead = std::mem::take(&mut self.toks[self.cur].lead);
        let own_newlines = self.toks[self.cur].newlines_before;
        let above = lead.first().map_or(own_newlines, |c| c.newlines_before);
        docs.push(Doc::Hard);
        if !first && above > 1 {
            docs.push(Doc::Hard);
        }
        self.comments_above(lead, docs);
    }

    fn comments_above(&mut self, lead: Vec<Comment>, docs: &mut Vec<Doc>) {
        let own_newlines = self.toks[self.cur].newlines_before;
        let at_close = matches!(self.toks[self.cur].kind, TokenKind::RBrace | TokenKind::Eof);
        for (i, comment) in lead.iter().enumerate() {
            let last = i + 1 == lead.len();
            let below = lead.get(i + 1).map_or(own_newlines, |c| c.newlines_before);
            if last && at_close {
                docs.push(Doc::Comment(comment.text.clone()));
            } else if comment.is_line || comment.newline_after {
                docs.push(Doc::Comment(comment.text.clone()));
                docs.push(Doc::Hard);
                if below > 1 {
                    docs.push(Doc::Hard);
                }
            } else {
                docs.push(Doc::Comment(format!("{} ", comment.text)));
            }
        }
    }

    /// Prints comments that sit just before a closing `}`.
    fn comments_before_close(&mut self, first: bool, docs: &mut Vec<Doc>) {
        if !self.toks[self.cur].lead.is_empty() {
            self.start_line(first, docs);
        }
    }

    // --- items ---

    fn program(&mut self, program: &Program) -> String {
        let mut docs = Vec::new();
        for (i, import) in program.imports.iter().enumerate() {
            docs.push(self.drop_separators());
            if i == 0 {
                let lead = std::mem::take(&mut self.toks[self.cur].lead);
                self.comments_above(lead, &mut docs);
            } else {
                self.start_line(false, &mut docs);
            }
            docs.push(self.import(import));
        }
        for (i, item) in program.items.iter().enumerate() {
            docs.push(self.drop_separators());
            let earlier = i.checked_sub(1).map(|i| &program.items[i]);
            if let (Some(Item::Const(_)), Item::Const(_)) = (earlier, item) {
                // Constants that belong together can be next to each other.
                self.start_line(false, &mut docs);
            } else {
                if i > 0 || !program.imports.is_empty() {
                    docs.push(Doc::Hard);
                    docs.push(Doc::Hard);
                }
                let lead = std::mem::take(&mut self.toks[self.cur].lead);
                self.comments_above(lead, &mut docs);
            }
            docs.push(match item {
                Item::Struct(s) => self.struct_decl(s),
                Item::Enum(e) => self.enum_decl(e),
                Item::Fn(f) => self.fn_decl(f),
                Item::Const(c) => self.const_decl(c),
                Item::Test(t) => self.test_decl(t),
                Item::Extern(block) => self.extern_decl(block),
                Item::Trait(t) => self.trait_decl(t),
                Item::Impl(i) => self.impl_decl(i),
            });
        }
        docs.push(self.drop_separators());
        let lead = std::mem::take(&mut self.toks[self.cur].lead);
        if !lead.is_empty() {
            if !program.items.is_empty() || !program.imports.is_empty() {
                docs.push(Doc::Hard);
                docs.push(Doc::Hard);
            }
            self.comments_above(lead, &mut docs);
        }
        let out = render(&concat(docs));
        if out.trim().is_empty() {
            String::new()
        } else {
            out
        }
    }

    fn import(&mut self, import: &Import) -> Doc {
        let mut docs = vec![self.tok(), text(" ")];
        if let ImportKind::Names { names, braces } = &import.kind {
            if *braces {
                let open = self.tok();
                let mut inner = Vec::new();
                for (i, name) in names.iter().enumerate() {
                    inner.push(Doc::Line);
                    inner.push(self.drop_separators());
                    inner.push(self.tok());
                    inner.push(self.alias(&name.alias));
                    inner.push(self.drop_separators());
                    if self.at(&TokenKind::Comma) {
                        self.tok();
                    }
                    inner.push(if i + 1 < names.len() {
                        text(",")
                    } else {
                        Doc::IfBreak(",", "")
                    });
                }
                inner.push(self.drop_separators());
                let close = self.tok();
                docs.push(group(concat(vec![
                    open,
                    indent(concat(inner)),
                    Doc::Line,
                    close,
                ])));
            } else {
                docs.push(self.tok());
                docs.push(self.alias(&names[0].alias));
            }
            docs.push(text(" "));
            docs.push(self.tok());
            docs.push(text(" "));
        }
        docs.push(self.tok());
        if let ImportKind::Module { alias } = &import.kind {
            docs.push(self.alias(alias));
        }
        concat(docs)
    }

    /// Prints ` as web`, or nothing.
    fn alias(&mut self, alias: &Option<Ident>) -> Doc {
        if alias.is_none() {
            return Doc::Nil;
        }
        concat(vec![text(" "), self.tok(), text(" "), self.tok()])
    }

    /// Prints `pub `, or nothing.
    fn public(&mut self, is_pub: bool) -> Doc {
        if !is_pub {
            return Doc::Nil;
        }
        concat(vec![self.tok(), text(" ")])
    }

    /// Prints `pub ` and `auto `, if they are there.
    fn fn_words(&mut self, f: &FnDecl) -> Doc {
        let public = self.public(f.is_pub);
        match f.is_auto {
            true => concat(vec![public, self.tok(), text(" ")]),
            false => public,
        }
    }

    fn const_decl(&mut self, c: &ConstDecl) -> Doc {
        let mut docs = vec![self.public(c.is_pub), self.tok(), text(" "), self.tok()];
        if let Some(ty) = &c.ty {
            docs.push(self.tok());
            docs.push(text(" "));
            docs.push(self.type_expr(ty));
        }
        if let Some(value) = &c.value {
            docs.push(text(" "));
            docs.push(self.tok());
            docs.push(text(" "));
            docs.push(self.expr(value));
        }
        concat(docs)
    }

    fn test_decl(&mut self, t: &TestDecl) -> Doc {
        let head = concat(vec![self.tok(), text(" "), self.tok(), text(" ")]);
        concat(vec![head, self.block(&t.body, BlockStyle::Auto)])
    }

    /// Prints `extern "C" from "math.h" { ... }`.
    fn extern_decl(&mut self, block: &ExternDecl) -> Doc {
        let mut docs = Vec::new();
        for _ in 0..4 {
            docs.push(self.tok());
            docs.push(text(" "));
        }
        docs.push(self.fields_in_braces(block.items.len(), &[], |p, i| match &block.items[i] {
            Item::Fn(f) => p.fn_head(f),
            Item::Const(c) => p.const_decl(c),
            Item::Struct(s) => p.c_struct_decl(s),
            _ => Doc::Nil,
        }));
        concat(docs)
    }

    fn trait_decl(&mut self, t: &TraitDecl) -> Doc {
        let head = concat(vec![
            self.public(t.is_pub),
            self.tok(),
            text(" "),
            self.tok(),
            self.type_params(&t.type_params, &TypeLimits::new(), &[]),
            text(" "),
        ]);
        // There is an empty line around each function with a body.
        let first = t
            .functions
            .iter()
            .position(FnDecl::has_body)
            .unwrap_or(t.functions.len());
        let (signatures, rest) = t.functions.split_at(first);
        let one_line = t.functions.len() == 1 && rest.is_empty();
        concat(vec![
            head,
            self.lines_in_braces(first, one_line, rest, |p, i| p.fn_head(&signatures[i])),
        ])
    }

    fn impl_decl(&mut self, i: &ImplDecl) -> Doc {
        let mut docs = Vec::new();
        docs.extend([self.tok(), text(" "), self.type_expr(&i.of_trait), text(" ")]);
        docs.extend([self.tok(), text(" ")]);
        if matches!(i.ty.kind, TypeKind::Qualified { .. }) {
            // `geo.`
            docs.extend([self.tok(), self.tok()]);
        }
        match i.type_params.is_empty() {
            true => docs.push(self.type_expr(i.ty.behind_module())),
            false => docs.extend([self.tok(), self.type_params(&i.type_params, &i.type_limits, &[])]),
        }
        docs.push(text(" "));
        docs.push(self.fields_in_braces(0, &i.functions, |_, _| Doc::Nil));
        concat(docs)
    }

    fn struct_decl(&mut self, s: &StructDecl) -> Doc {
        let head = concat(vec![
            self.public(s.is_pub),
            self.tok(),
            text(" "),
            self.tok(),
            self.type_params(&s.type_params, &s.type_limits, &[]),
            text(" "),
        ]);
        let body = self.fields_in_braces(s.fields.len(), &s.methods, |p, i| {
            let public = p.public(s.fields[i].is_pub);
            let name = p.name_colon();
            concat(vec![public, name, p.type_expr(&s.fields[i].ty), p.default(s.fields[i].default.as_deref())])
        });
        concat(vec![head, body])
    }

    /// Prints `struct SDL_FPoint { x: f32, y: f32 }` of an `extern` block, or a `union`. It can end with `..`.
    fn c_struct_decl(&mut self, s: &StructDecl) -> Doc {
        let head = concat(vec![self.public(s.is_pub), self.tok(), text(" "), self.tok()]);
        if !s.c.as_ref().is_some_and(|c| c.has_fields) {
            return head;
        }
        let more = s.c.as_ref().is_some_and(|c| c.more.is_some());
        let body = self.fields_in_braces(s.fields.len() + usize::from(more), &[], |p, i| match s.fields.get(i) {
            Some(field) => concat(vec![p.name_colon(), p.type_expr(&field.ty)]),
            None => p.tok(),
        });
        concat(vec![head, text(" "), body])
    }

    fn enum_decl(&mut self, e: &EnumDecl) -> Doc {
        let head = concat(vec![
            self.public(e.is_pub),
            self.tok(),
            text(" "),
            self.tok(),
            self.type_params(&e.type_params, &e.type_limits, &[]),
            text(" "),
        ]);
        let body = self.fields_in_braces(e.variants.len(), &e.methods, |p, i| {
            let fields = &e.variants[i].fields;
            let name = p.tok();
            if !p.at(&TokenKind::LParen) {
                return name;
            }
            let list = p.delimited(fields.len(), false, false, |p, j| {
                let name = match fields[j].name {
                    Some(_) => p.name_colon(),
                    None => Doc::Nil,
                };
                concat(vec![name, p.type_expr(&fields[j].ty)])
            });
            concat(vec![name, list])
        });
        concat(vec![head, body])
    }

    /// Prints `{ ... }` around struct fields or enum variants: one per line without commas, or all
    /// on one line with commas if they were written that way. Methods come after them, with a blank
    /// line before each.
    fn fields_in_braces(
        &mut self,
        count: usize,
        methods: &[FnDecl],
        field: impl FnMut(&mut Self, usize) -> Doc,
    ) -> Doc {
        self.lines_in_braces(count, methods.is_empty(), methods, field)
    }

    /// The same, where `can_be_one_line` says if everything can stay on one line.
    fn lines_in_braces(
        &mut self,
        count: usize,
        can_be_one_line: bool,
        methods: &[FnDecl],
        mut field: impl FnMut(&mut Self, usize) -> Doc,
    ) -> Doc {
        let one_line = can_be_one_line && self.braces_on_one_line(self.cur);
        if count == 0 && self.is_empty_pair() {
            return self.empty_pair();
        }
        let open = self.tok();
        let mut docs = vec![self.drop_separators()];
        for i in 0..count {
            if one_line {
                docs.push(Doc::Line);
            } else {
                self.start_line(i == 0, &mut docs);
            }
            docs.push(field(self, i));
            let comments = self.drop_separators();
            if one_line && i + 1 < count {
                docs.push(Doc::IfBreak("", ","));
            }
            docs.push(comments);
        }
        for (i, method) in methods.iter().enumerate() {
            docs.push(Doc::Hard);
            if count + i > 0 {
                docs.push(Doc::Hard);
            }
            let lead = std::mem::take(&mut self.toks[self.cur].lead);
            self.comments_above(lead, &mut docs);
            docs.push(self.fn_decl(method));
            docs.push(self.drop_separators());
        }
        self.comments_before_close(count + methods.len() == 0, &mut docs);
        let end = if one_line { Doc::Line } else { Doc::Hard };
        let close = self.tok();
        group(concat(vec![open, indent(concat(docs)), end, close]))
    }

    /// Prints a function. One in a trait doesn't need a body.
    fn fn_decl(&mut self, f: &FnDecl) -> Doc {
        let head = self.fn_head(f);
        if !f.has_body() {
            return head;
        }
        concat(vec![head, text(" "), self.block(&f.body, BlockStyle::Auto)])
    }

    /// Prints a function up to its body.
    fn fn_head(&mut self, f: &FnDecl) -> Doc {
        let mut docs = vec![self.fn_words(f)];
        docs.push(self.tok());
        docs.push(text(" "));
        docs.push(self.tok());
        docs.push(self.type_params(&f.type_params, &f.type_limits, &f.type_defaults));
        docs.push(self.params(f.params.len(), false, |p, i| {
            let param = &f.params[i];
            let what = if f.has_self && i == 0 {
                p.self_param()
            } else {
                let name = if param.ty.is_c_part() {
                    Doc::Nil
                } else {
                    p.name_colon()
                };
                concat(vec![name, p.type_expr(&param.ty)])
            };
            concat(vec![what, p.sources(&param.from), p.default(param.default.as_deref())])
        }));
        docs.push(self.results([(&f.return_type, &f.return_from), (&f.error_type, &f.error_from)]));
        concat(docs)
    }

    /// Prints ` = 8080` after a parameter or a field, or nothing.
    fn default(&mut self, value: Option<&Expr>) -> Doc {
        match value {
            Some(value) => concat(vec![text(" "), self.tok(), text(" "), self.expr(value)]),
            None => Doc::Nil,
        }
    }

    /// Prints the parameters of a function or of its type. Without any, `()` stays on its line.
    fn params(&mut self, count: usize, keep_tall: bool, item: impl FnMut(&mut Self, usize) -> Doc) -> Doc {
        let params = self.delimited(count, keep_tall, false, item);
        match count == 0 && !must_break(&params) {
            true => on_one_line(params),
            false => params,
        }
    }

    /// Prints ` -> [int; 4] from a fails str`, or nothing.
    fn results(&mut self, types: [(&Option<TypeExpr>, &[FromPath]); 2]) -> Doc {
        let around = std::mem::replace(&mut self.in_result, true);
        let mut docs = Vec::new();
        for (ty, from) in types {
            let Some(ty) = ty else {
                continue;
            };
            docs.extend([text(" "), self.tok(), text(" "), self.type_expr(ty), self.sources(from)]);
        }
        self.in_result = around;
        Doc::Last(Box::new(concat(docs)))
    }

    /// Prints `[T, U: Shape + Debug = Circle]`, or nothing.
    fn type_params(&mut self, params: &[Ident], limits: &TypeLimits, defaults: &[(usize, TypeExpr)]) -> Doc {
        if params.is_empty() {
            return Doc::Nil;
        }
        self.delimited(params.len(), false, false, |p, i| {
            let mut docs = vec![p.tok()];
            for (nr, (_, limit)) in limits.iter().filter(|(param, _)| *param == i).enumerate() {
                // `:` or `+`
                docs.extend([text(if nr == 0 { "" } else { " " }), p.tok(), text(" "), p.type_expr(limit)]);
            }
            if let Some((_, ty)) = defaults.iter().find(|(of, _)| *of == i) {
                docs.extend([text(" "), p.tok(), text(" "), p.type_expr(ty)]);
            }
            concat(docs)
        })
    }

    /// Prints `[int, str]`.
    fn type_args(&mut self, args: &[TypeExpr]) -> Doc {
        self.delimited(args.len(), false, false, |p, i| p.type_expr(&args[i]))
    }

    /// Prints `self`, `&self` or `&mut self`.
    fn self_param(&mut self) -> Doc {
        let mut docs = Vec::new();
        if self.at(&TokenKind::Amp) {
            docs.push(self.tok());
        }
        if self.at(&TokenKind::Mut) {
            docs.push(self.tok());
            docs.push(text(" "));
        }
        docs.push(self.tok());
        concat(docs)
    }

    /// Prints ` from a, p.text`, or nothing if there is no `from`.
    fn sources(&mut self, paths: &[FromPath]) -> Doc {
        let mut docs = Vec::new();
        for path in paths {
            // `from`, or the comma after the path before.
            if docs.is_empty() {
                docs.push(text(" "));
            }
            docs.push(self.tok());
            docs.push(text(" "));
            docs.push(self.tok());
            for _ in &path.fields {
                docs.push(self.tok());
                docs.push(self.tok());
            }
        }
        concat(docs)
    }

    /// Prints `name: `.
    fn name_colon(&mut self) -> Doc {
        concat(vec![self.tok(), self.tok(), text(" ")])
    }

    // --- types ---

    fn type_expr(&mut self, ty: &TypeExpr) -> Doc {
        let (open, parens) = self.open_parens(ty.span);
        let doc = match &ty.kind {
            TypeKind::Named(_) => self.tok(),
            TypeKind::Generic { args, .. } => {
                let name = self.tok();
                concat(vec![name, self.type_args(args)])
            }
            TypeKind::Qualified { item, .. } => {
                concat(vec![self.tok(), self.tok(), self.type_expr(item)])
            }
            TypeKind::CPart { .. } => concat(vec![self.tok(), self.tok(), self.tok()]),
            TypeKind::List(inner) => concat(vec![self.tok(), self.type_expr(inner), self.tok()]),
            TypeKind::Array { elem, len } => self.item_and_length(|p| p.type_expr(elem), len),
            TypeKind::Map(key, value) => concat(vec![
                self.tok(),
                self.type_expr(key),
                self.tok(),
                text(" "),
                self.type_expr(value),
                self.tok(),
            ]),
            TypeKind::Ref { mutable, inner } => {
                // `&&T` is one token but two references.
                let (mutable, inner) = match &inner.kind {
                    TypeKind::Ref { mutable, inner } if self.at(&TokenKind::AmpAmp) => {
                        (mutable, inner)
                    }
                    _ => (mutable, inner),
                };
                let mut docs = vec![self.tok()];
                if *mutable {
                    docs.push(self.tok());
                    docs.push(text(" "));
                } else if matches!(self.toks[self.cur].kind, TokenKind::Amp | TokenKind::AmpAmp) {
                    docs.push(text(" "));
                }
                docs.push(self.type_expr(inner));
                concat(docs)
            }
            TypeKind::CPtr { mutable, inner } => {
                let mut docs = vec![self.tok()];
                if *mutable {
                    docs.push(self.tok());
                    docs.push(text(" "));
                }
                docs.push(self.type_expr(inner));
                concat(docs)
            }
            TypeKind::Optional(inner) => concat(vec![self.type_expr(inner), self.tok()]),
            TypeKind::Fails { ok, err } => {
                concat(vec![self.type_expr(ok), text(" "), self.tok(), text(" "), self.type_expr(err)])
            }
            TypeKind::Fn(f) => {
                let word = self.tok();
                // In a result they only take several lines if they have to. Otherwise the parameters before would share a line then.
                let params = self.params(f.params.len(), !self.in_result, |p, i| {
                    let param = &f.params[i];
                    let name = if param.name.is_some() {
                        p.name_colon()
                    } else {
                        concat(vec![])
                    };
                    concat(vec![name, p.type_expr(&param.ty), p.sources(&param.from)])
                });
                let results = self.results([(&f.return_type, &f.return_from), (&f.error_type, &f.error_from)]);
                concat(vec![word, params, results])
            }
        };
        let close = self.close_parens(parens);
        concat(vec![open, doc, close])
    }

    /// Prints `[int; 16]` or `[0; SIZE * 2]`. A number is printed as it was written.
    fn item_and_length(&mut self, item: impl FnOnce(&mut Self) -> Doc, len: &ArrayLen) -> Doc {
        let open = self.tok();
        let mut inside = vec![Doc::Soft, item(self), self.tok(), Doc::Line];
        inside.push(match len {
            ArrayLen::Number(_) => self.tok(),
            ArrayLen::Constant(len) => self.expr(&len.expr),
        });
        group(concat(vec![
            open,
            Doc::Indent(Box::new(concat(inside))),
            Doc::Soft,
            self.tok(),
        ]))
    }

    // --- parentheses, which the AST leaves out ---

    /// True when a `(` at the current token closes exactly at the end of `span`.
    fn is_parenthesized(&self, span: Span) -> bool {
        self.at(&TokenKind::LParen) && self.toks[self.partner[self.cur]].span.end == span.end
    }

    fn open_parens(&mut self, span: Span) -> (Doc, usize) {
        let mut docs = Vec::new();
        if self.is_parenthesized(span) {
            let mut close = self.partner[self.cur];
            docs.push(self.tok());
            while self.at(&TokenKind::LParen) && self.partner[self.cur] + 1 == close {
                close = self.partner[self.cur];
                docs.push(self.tok());
            }
        }
        let count = docs.len();
        (concat(docs), count)
    }

    fn close_parens(&mut self, count: usize) -> Doc {
        concat((0..count).map(|_| self.tok()).collect())
    }

    // --- blocks and statements ---

    /// True when nothing between this `{` and its `}` starts a new line.
    fn braces_on_one_line(&self, open: usize) -> bool {
        let close = self.partner[open];
        self.toks[open + 1..=close].iter().all(|t| !t.on_new_line)
    }

    fn is_empty_pair(&self) -> bool {
        self.partner[self.cur] == self.cur + 1
            && self.toks[self.cur].trail.is_empty()
            && self.toks[self.cur + 1].lead.is_empty()
    }

    fn empty_pair(&mut self) -> Doc {
        concat(vec![self.tok(), self.tok()])
    }

    fn fits_one_line(&self, open: usize, block: &Block) -> bool {
        block.stmts.len() <= 1 && self.braces_on_one_line(open)
    }

    fn block(&mut self, block: &Block, style: BlockStyle) -> Doc {
        if block.stmts.is_empty() && self.is_empty_pair() {
            return self.empty_pair();
        }
        let one_line = style != BlockStyle::Tall && self.fits_one_line(self.cur, block);
        let open = self.tok();
        let mut docs = Vec::new();
        for (i, stmt) in block.stmts.iter().enumerate() {
            docs.push(self.drop_separators());
            if one_line {
                docs.push(Doc::Line);
            } else {
                self.start_line(i == 0, &mut docs);
            }
            docs.push(self.stmt(stmt));
        }
        docs.push(self.drop_separators());
        self.comments_before_close(block.stmts.is_empty(), &mut docs);
        let end = if one_line { Doc::Line } else { Doc::Hard };
        let close = self.tok();
        let doc = concat(vec![open, indent(concat(docs)), end, close]);
        if style == BlockStyle::Shared {
            doc
        } else {
            group(doc)
        }
    }

    fn stmt(&mut self, stmt: &Stmt) -> Doc {
        match &stmt.kind {
            StmtKind::Let {
                mutable, ty, value, ..
            } => self.let_value(*mutable, ty.as_ref(), value),
            StmtKind::Assign { target, value, .. } => concat(vec![
                self.expr(target),
                text(" "),
                self.tok(),
                text(" "),
                self.expr(value),
            ]),
            StmtKind::Return(Some(value)) | StmtKind::Fail(value) => {
                concat(vec![self.tok(), text(" "), self.expr(value)])
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => self.tok(),
            StmtKind::While { cond, body } => {
                let word = self.tok();
                let cond = self.header(cond);
                concat(vec![
                    word,
                    text(" "),
                    cond,
                    self.block(body, BlockStyle::Auto),
                ])
            }
            StmtKind::For {
                value, iter, body, ..
            } => {
                let mut head = vec![self.tok(), text(" "), self.tok()];
                if value.is_some() {
                    head.extend([self.tok(), text(" "), self.tok()]);
                }
                head.extend([text(" "), self.tok(), text(" ")]);
                let head = concat(head);
                let iter = self.header(iter);
                concat(vec![head, iter, self.block(body, BlockStyle::Auto)])
            }
            StmtKind::Expr { expr, .. } => self.expr(expr),
        }
    }

    /// Prints `let x = value`.
    fn let_value(&mut self, mutable: bool, ty: Option<&TypeExpr>, value: &Expr) -> Doc {
        let mut docs = vec![self.tok(), text(" ")];
        if mutable {
            docs.push(self.tok());
            docs.push(text(" "));
        }
        docs.push(self.tok());
        if let Some(ty) = ty {
            docs.push(self.tok());
            docs.push(text(" "));
            docs.push(self.type_expr(ty));
        }
        docs.push(text(" "));
        docs.push(self.tok());
        docs.push(text(" "));
        docs.push(self.expr(value));
        concat(docs)
    }

    /// Prints the expression before a `{`. A run of operators that needs several lines pushes the
    /// `{` onto its own line, so the condition doesn't run into the body.
    fn header(&mut self, expr: &Expr) -> Doc {
        if matches!(expr.kind, ExprKind::Binary { .. }) && !self.is_parenthesized(expr.span) {
            let parts = self.binary_run(expr);
            return group(concat(vec![parts, Doc::Line]));
        }
        concat(vec![self.expr(expr), text(" ")])
    }

    // --- expressions ---

    fn expr(&mut self, expr: &Expr) -> Doc {
        let (open, parens) = self.open_parens(expr.span);
        let doc = self.expr_inside(expr);
        if parens == 0 {
            return doc;
        }
        let close = self.close_parens(parens);
        concat(vec![open, doc, close])
    }

    /// Prints formatted text. The text is kept the way it was written, and the values in it are
    /// tidied. It can't take several lines, so a value that doesn't work on one line is kept too.
    fn formatted_text(&mut self, parts: &[FormatPart]) -> Doc {
        let mut docs = vec![self.tok()];
        for part in parts {
            let FormatPart::Value { expr: value, spec } = part else {
                docs.push(self.tok());
                continue;
            };
            let first = self.toks[self.cur].span;
            // `{{` would be a brace in the text.
            let is_block = self.toks[self.cur + 1].kind == TokenKind::LBrace;
            let space = || text(if is_block { " " } else { "" });
            let open = self.tok();
            let mut inside = vec![open, space(), self.expr(value)];
            if spec.is_some() {
                inside.push(self.tok());
            }
            self.comments_in_brackets(false, &mut inside);
            let last = self.toks[self.cur].span;
            inside.extend([space(), self.tok()]);
            let doc = concat(inside);
            docs.push(match must_break(&doc) {
                true => text(self.source(first.merge(last))),
                false => on_one_line(doc),
            });
        }
        docs.push(self.tok());
        concat(docs)
    }

    fn expr_inside(&mut self, expr: &Expr) -> Doc {
        match &expr.kind {
            ExprKind::Literal(_) | ExprKind::Ident(_) => self.tok(),
            ExprKind::Format(parts) => self.formatted_text(parts),
            ExprKind::List(items) => {
                let literals = items.len() > 4
                    && items.iter().all(|e| {
                        matches!(&e.kind, ExprKind::Literal(_))
                            || matches!(&e.kind, ExprKind::Unary { op: UnaryOp::Neg, expr }
                                if matches!(expr.kind, ExprKind::Literal(_)))
                    });
                self.delimited(items.len(), true, literals, |p, i| p.expr(&items[i]))
            }
            ExprKind::ArrayRepeat { value, len } => self.item_and_length(|p| p.expr(value), len),
            ExprKind::Map(entries) if entries.is_empty() => self.empty_brackets(),
            ExprKind::Map(entries) => self.delimited(entries.len(), true, false, |p, i| {
                let key = p.expr(&entries[i].0);
                let colon = p.tok();
                concat(vec![key, colon, text(" "), p.expr(&entries[i].1)])
            }),
            ExprKind::Unary { op, expr } => {
                let mut docs = vec![self.tok()];
                if *op == UnaryOp::RefMut {
                    docs.push(self.tok());
                    docs.push(text(" "));
                } else if *op == UnaryOp::Ref && self.at(&TokenKind::Amp) {
                    docs.push(text(" "));
                }
                docs.push(self.expr(expr));
                concat(docs)
            }
            ExprKind::Binary { .. } => {
                let run = self.binary_run(expr);
                group(run)
            }
            ExprKind::Cast { expr, ty } => concat(vec![
                self.expr(expr),
                text(" "),
                self.tok(),
                text(" "),
                self.type_expr(ty),
            ]),
            ExprKind::Range { start, end, .. } => {
                let start = start.as_ref().map(|start| self.expr(start));
                let dots = self.tok();
                let end = end.as_ref().map(|end| self.expr(end));
                concat(start.into_iter().chain([dots]).chain(end).collect())
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond = concat(vec![self.expr(cond), text(" "), self.tok()]);
                let then_expr = concat(vec![self.expr(then_expr), text(" "), self.tok()]);
                let else_expr = self.expr(else_expr);
                let rest = vec![Doc::Line, then_expr, Doc::Line, else_expr];
                group(concat(vec![cond, indent(concat(rest))]))
            }
            ExprKind::If { .. } => self.whole_if(None, expr),
            ExprKind::Let {
                mutable, ty, value, ..
            } => self.let_value(*mutable, ty.as_deref(), value),
            ExprKind::When { scrutinee, arms } => {
                let word = self.tok();
                let head = self.header(scrutinee);
                if arms.is_empty() && self.is_empty_pair() {
                    return concat(vec![word, text(" "), head, self.empty_pair()]);
                }
                let open = self.tok();
                let mut docs = Vec::new();
                for (i, arm) in arms.iter().enumerate() {
                    docs.push(self.drop_separators());
                    self.start_line(i == 0, &mut docs);
                    docs.push(self.arm_patterns(arm));
                    docs.push(text(" "));
                    docs.push(self.block(&arm.body, BlockStyle::Auto));
                }
                docs.push(self.drop_separators());
                self.comments_before_close(arms.is_empty(), &mut docs);
                let body = indent(concat(docs));
                let close = self.tok();
                concat(vec![word, text(" "), head, open, body, Doc::Hard, close])
            }
            ExprKind::Call { .. }
            | ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::TypeArgs { .. } => self.chain(expr),
            ExprKind::Try(inner) => concat(vec![self.tok(), text(" "), self.expr(inner)]),
            ExprKind::ElseValue {
                expr,
                fallback: right,
            } => concat(vec![
                self.expr(expr),
                text(" "),
                self.tok(),
                text(" "),
                self.expr(right),
            ]),
            ExprKind::ElseBlock {
                expr,
                binding,
                block,
            } => {
                let mut docs = vec![self.expr(expr), text(" "), self.tok(), text(" ")];
                if binding.is_some() {
                    docs.push(self.tok());
                    docs.push(text(" "));
                }
                docs.push(self.block(block, BlockStyle::Auto));
                concat(docs)
            }
            ExprKind::Block(block) => match block.if_let() {
                Some((first, expr)) => self.whole_if(Some(first), expr),
                None => self.block(block, BlockStyle::Auto),
            },
            ExprKind::Closure(closure) => self.closure(closure),
        }
    }

    /// Prints `|a, b: int| a + b`. The parameters always share a line.
    fn closure(&mut self, closure: &Closure) -> Doc {
        let mut docs = vec![self.tok()];
        for (i, param) in closure.params.iter().enumerate() {
            match &param.ty {
                Some(ty) => docs.extend([self.name_colon(), self.type_expr(ty)]),
                None => docs.push(self.tok()),
            }
            if i + 1 < closure.params.len() {
                docs.extend([self.tok(), text(" ")]);
            } else {
                docs.extend([self.drop_separators(), self.tok()]);
            }
        }
        docs.push(text(" "));
        docs.push(match closure.body.stmts.as_slice() {
            [stmt] if !closure.is_block => self.stmt(stmt),
            _ => self.block(&closure.body, BlockStyle::Auto),
        });
        concat(docs)
    }

    /// Prints `1 | 2 | 3`. As many values as possible share a line.
    fn arm_patterns(&mut self, arm: &WhenArm) -> Doc {
        // After a `//` comment, the next value needs a line of its own.
        let starts: Vec<usize> = arm.patterns().map(|p| p.span().start).collect();
        let ends_line = |t: &Tok| t.trail.iter().any(|c| c.is_line);
        let mut toks = self.toks[self.cur..].iter().peekable();
        let mut new_lines = Vec::new();
        for start in &starts[1..] {
            let mut before = std::iter::from_fn(|| toks.next_if(|t| t.span.start < *start));
            new_lines.push(before.by_ref().filter(|t| ends_line(t)).count() > 0);
        }
        let first = self.pattern(&arm.pattern);
        let mut rest = Vec::new();
        for (other, new_line) in arm.others.iter().zip(new_lines) {
            rest.push(text(" "));
            rest.push(self.tok());
            let other = self.pattern(other);
            rest.push(group_with(concat(vec![Doc::Line, other]), new_line));
        }
        concat(vec![first, indent(concat(rest))])
    }

    fn pattern(&mut self, pattern: &Pattern) -> Doc {
        match pattern {
            Pattern::Wildcard(_) => self.tok(),
            Pattern::Literal { neg, .. } => {
                let sign = if *neg { self.tok() } else { Doc::Nil };
                concat(vec![sign, self.tok()])
            }
            Pattern::Range { start, end, .. } => {
                let start = self.pattern(start);
                let dots = self.tok();
                concat(vec![start, dots, self.pattern(end)])
            }
            Pattern::Variant {
                module,
                qualifier,
                bindings,
                ..
            } => {
                let mut docs = Vec::new();
                for _ in module.as_deref().into_iter().chain(qualifier) {
                    docs.push(self.tok());
                    docs.push(self.tok());
                }
                docs.push(self.tok());
                if self.at(&TokenKind::LParen) {
                    docs.push(self.delimited(bindings.len(), false, false, |p, _| p.tok()));
                }
                concat(docs)
            }
        }
    }

    /// Prints operators of the same strength as one run, so `a && b && c` breaks evenly.
    fn binary_run(&mut self, expr: &Expr) -> Doc {
        let mut parts = Vec::new();
        self.binary_parts(expr, &mut parts);
        let rest = parts.split_off(1);
        concat(vec![concat(parts), indent(concat(rest))])
    }

    fn binary_parts(&mut self, expr: &Expr, parts: &mut Vec<Doc>) {
        let ExprKind::Binary { left, op, right } = &expr.kind else {
            return;
        };
        let same_run = matches!(&left.kind, ExprKind::Binary { op: inner, .. }
            if strength(*inner) == strength(*op));
        if same_run && !self.is_parenthesized(left.span) {
            self.binary_parts(left, parts);
        } else {
            let first = self.expr(left);
            parts.push(first);
        }
        parts.push(text(" "));
        let op = self.tok();
        parts.push(op);
        parts.push(Doc::Line);
        let right = self.expr(right);
        parts.push(right);
    }

    fn if_on_one_line(&self, expr: &Expr) -> bool {
        // Every token from the first `{` to the end of the chain has to be on one line.
        let start = self.toks[self.cur..]
            .iter()
            .position(|t| t.span.start >= if_block_start(expr))
            .map_or(self.cur, |n| self.cur + n);
        let one_line = self.toks[start + 1..]
            .iter()
            .take_while(|t| t.span.start < expr.span.end)
            .all(|t| !t.on_new_line);
        one_line && short_if(expr)
    }

    /// Prints an `if` with everything after it. `first` is the `let` of `if let x = f(); x < 50 { .. }`.
    fn whole_if(&mut self, first: Option<&Stmt>, expr: &Expr) -> Doc {
        let style = if self.if_on_one_line(expr) {
            BlockStyle::Shared
        } else {
            BlockStyle::Tall
        };
        let doc = self.if_expr(first, expr, style);
        group(doc)
    }

    fn if_expr(&mut self, first: Option<&Stmt>, expr: &Expr, style: BlockStyle) -> Doc {
        let ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } = &expr.kind
        else {
            return Doc::Nil;
        };
        let word = self.tok();
        let head = match first {
            // On several lines, the `{` gets one of its own, as in `header`.
            Some(first) => {
                let first = concat(vec![self.stmt(first), self.tok()]);
                let cond = indent(concat(vec![Doc::Line, self.expr(cond)]));
                group(concat(vec![first, cond, Doc::Line]))
            }
            None => self.header(cond),
        };
        let mut docs = vec![word, text(" "), head, self.block(then_branch, style)];
        if let Some(branch) = else_branch {
            docs.push(text(" "));
            docs.push(self.tok());
            docs.push(text(" "));
            docs.push(match &**branch {
                ElseBranch::If(nested) => self.if_expr(None, nested, style),
                ElseBranch::Block(block) => match block.if_let() {
                    Some((first, nested)) => self.if_expr(Some(first), nested, style),
                    None => self.block(block, style),
                },
                ElseBranch::Named(_, block) => concat(vec![self.tok(), text(" "), self.block(block, style)]),
            });
        }
        concat(docs)
    }

    /// Prints a run of `.field`, `(args)` and `[index]`. A run with two or more method calls goes
    /// on several lines when it's too long, or when it was already written that way.
    fn chain(&mut self, expr: &Expr) -> Doc {
        let mut base = Doc::Nil;
        let mut links = Vec::new();
        let after_cast = self.chain_parts(expr, true, &mut base, &mut links);
        let calls = links.iter().filter(|l| l.is_call).count();
        let keep_tall = links.iter().any(|l| l.on_new_line);
        // `.a` on the line after `x as T` is a field of the result. On the same line, `T.a` would
        // be the type.
        let keep_line = after_cast && links.first().is_some_and(|l| l.on_new_line);
        if calls < 2 && !keep_line {
            let mut docs = vec![base];
            docs.extend(links.into_iter().map(|l| l.doc));
            return concat(docs);
        }
        let mut docs = Vec::new();
        for (i, link) in links.into_iter().enumerate() {
            if i == 0 && keep_line {
                docs.push(Doc::Hard);
            } else if link.is_call && calls > 1 {
                docs.push(Doc::Soft);
            }
            docs.push(link.doc);
        }
        group_with(concat(vec![base, indent(concat(docs))]), keep_tall)
    }

    /// Splits `a.b(c).d` into `a` and its links. True if the first part is a cast without
    /// parentheses.
    fn chain_parts(
        &mut self,
        expr: &Expr,
        top: bool,
        base: &mut Doc,
        links: &mut Vec<Link>,
    ) -> bool {
        if !top && self.is_parenthesized(expr.span) {
            *base = self.expr(expr);
            return false;
        }
        match &expr.kind {
            ExprKind::Field { object, .. } => {
                let after_cast = self.chain_parts(object, false, base, links);
                let on_new_line = self.toks[self.cur].on_new_line;
                links.push(Link {
                    doc: concat(vec![self.tok(), self.tok()]),
                    is_call: false,
                    on_new_line,
                });
                after_cast
            }
            ExprKind::Call { callee, args } => {
                let after_cast = self.chain_parts(callee, false, base, links);
                let args = self.call_args(args);
                match links.last_mut() {
                    Some(link) => {
                        link.is_call = true;
                        link.doc = concat(vec![std::mem::replace(&mut link.doc, Doc::Nil), args]);
                    }
                    None => *base = concat(vec![std::mem::replace(base, Doc::Nil), args]),
                }
                after_cast
            }
            ExprKind::Index { object, index } => {
                let after_cast = self.chain_parts(object, false, base, links);
                let index = concat(vec![self.tok(), self.expr(index), self.tok()]);
                let slot = links.last_mut().map_or(base, |l| &mut l.doc);
                *slot = concat(vec![std::mem::replace(slot, Doc::Nil), index]);
                after_cast
            }
            ExprKind::TypeArgs { object, args } => {
                let after_cast = self.chain_parts(object, false, base, links);
                // `Stack[User,]` can only be types, and `Stack[User]` can also be an index, so the
                // comma stays if it was written.
                let has_comma = args.len() == 1
                    && self.toks[self.partner[self.cur] - 1].kind == TokenKind::Comma;
                let args = self.delimited(args.len(), false, false, |p, i| {
                    let comma = if has_comma { "," } else { "" };
                    concat(vec![p.type_expr(&args[i]), Doc::IfBreak("", comma)])
                });
                let slot = links.last_mut().map_or(base, |l| &mut l.doc);
                *slot = concat(vec![std::mem::replace(slot, Doc::Nil), args]);
                after_cast
            }
            _ => {
                *base = self.expr(expr);
                matches!(expr.kind, ExprKind::Cast { .. })
            }
        }
    }

    fn call_args(&mut self, args: &[CallArg]) -> Doc {
        // A single call or list keeps its brackets next to the outer ones:
        // `users.push(User(` ... `))`.
        if let [only] = args
            && only.name.is_none()
            && can_hug(&only.value)
            && self.toks[self.cur + 1].lead.is_empty()
            && self.toks[self.cur].trail.is_empty()
        {
            let open = self.tok();
            let arg = self.expr(&only.value);
            let comments = self.drop_separators();
            return concat(vec![open, arg, comments, self.tok()]);
        }
        let named = args.iter().any(|a| a.name.is_some());
        let arg = |p: &mut Self, i: usize| {
            let name = match args[i].name {
                Some(_) => p.name_colon(),
                None => Doc::Nil,
            };
            concat(vec![name, p.expr(&args[i].value)])
        };
        // So does a closure with a block at the end: `retry(3, |i| {` ... `})`.
        let first = args.first().map_or(0, |a| a.span.start);
        let is_long = |a: &CallArg| matches!(&a.value.kind, ExprKind::Closure(c) if c.is_block);
        if args.last().is_some_and(is_long) && !self.has_comments_or_lines(first, args[args.len() - 1].value.span.start) {
            let mut docs = vec![self.tok()];
            for i in 0..args.len() {
                docs.push(arg(self, i));
                docs.extend(if i + 1 < args.len() { [self.tok(), text(" ")] } else { [self.drop_separators(), Doc::Nil] });
            }
            docs.push(self.tok());
            return concat(docs);
        }
        self.delimited(args.len(), named, false, arg)
    }

    /// Whether there is a comment or a new line between the bracket here and the token at `end`. The first argument
    /// starts at `first`.
    fn has_comments_or_lines(&self, first: usize, end: usize) -> bool {
        let toks = self.toks[self.cur..].iter().take_while(|t| t.span.start <= end);
        toks.skip(1).any(|t| !t.lead.is_empty() || t.on_new_line && t.span.start > first)
            || !self.toks[self.cur].trail.is_empty()
    }

    /// Prints a bracketed list with commas. When it takes several lines, each item gets its own
    /// line and the last one gets a comma. With `keep_tall`, a list that starts on a new line stays
    /// that way. With `fill`, as many items as possible share a line.
    fn delimited(
        &mut self,
        count: usize,
        keep_tall: bool,
        fill: bool,
        mut item: impl FnMut(&mut Self, usize) -> Doc,
    ) -> Doc {
        if count == 0 {
            return self.empty_brackets();
        }
        let tall = keep_tall && self.toks[self.cur + 1].on_new_line;
        let open = self.tok();
        let mut docs = vec![Doc::Soft];
        for i in 0..count {
            let mut one = Vec::new();
            if i > 0 {
                one.push(Doc::Line);
            }
            one.push(item(self, i));
            if i + 1 < count {
                one.push(self.tok());
            } else {
                one.push(Doc::IfBreak(",", ""));
                one.push(self.drop_separators());
            }
            if fill && i > 0 {
                // The last comma belongs to the outer group, so take it out of this one.
                let comma = if i + 1 == count {
                    one.split_off(one.len() - 2)
                } else {
                    Vec::new()
                };
                docs.push(group(concat(one)));
                docs.extend(comma);
            } else {
                docs.extend(one);
            }
        }
        self.comments_in_brackets(false, &mut docs);
        let close = self.tok();
        group_with(
            concat(vec![open, indent(concat(docs)), Doc::Soft, close]),
            tall,
        )
    }

    /// Prints `()`, `[]` or `[:]`, with any comments inside.
    fn empty_brackets(&mut self) -> Doc {
        let open = self.tok();
        let mut docs = Vec::new();
        let is_map = self.at(&TokenKind::Colon);
        if is_map {
            docs.push(Doc::Soft);
            docs.push(self.tok());
        }
        self.comments_in_brackets(!is_map, &mut docs);
        let close = self.tok();
        group(concat(vec![open, indent(concat(docs)), Doc::Soft, close]))
    }

    /// Prints the comments before a closing bracket. `first` means nothing is in front of them.
    fn comments_in_brackets(&mut self, first: bool, docs: &mut Vec<Doc>) {
        let lead = std::mem::take(&mut self.toks[self.cur].lead);
        for (i, comment) in lead.into_iter().enumerate() {
            if comment.newlines_before > 0 || comment.is_line {
                docs.push(Doc::Hard);
                docs.push(Doc::Comment(comment.text));
            } else {
                let space = if first && i == 0 { "" } else { " " };
                docs.push(Doc::Comment(format!("{space}{}", comment.text)));
            }
            if comment.is_line {
                // Nothing else fits on this line.
                docs.push(Doc::Suffix(String::new()));
            }
        }
    }
}

struct Link {
    doc: Doc,
    is_call: bool,
    on_new_line: bool,
}

fn if_block_start(expr: &Expr) -> usize {
    match &expr.kind {
        ExprKind::If { then_branch, .. } => then_branch.span.start,
        _ => expr.span.start,
    }
}

/// True when every branch holds at most one statement.
fn short_if(expr: &Expr) -> bool {
    let ExprKind::If {
        then_branch,
        else_branch,
        ..
    } = &expr.kind
    else {
        return false;
    };
    then_branch.stmts.len() <= 1
        && match else_branch.as_deref() {
            Some(ElseBranch::If(nested)) => short_if(nested),
            Some(ElseBranch::Block(block)) => match block.if_let() {
                Some((_, nested)) => short_if(nested),
                None => block.stmts.len() <= 1,
            },
            Some(ElseBranch::Named(_, block)) => block.stmts.len() <= 1,
            None => true,
        }
}

fn can_hug(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Call { args, .. } => !args.is_empty(),
        ExprKind::List(items) => !items.is_empty(),
        ExprKind::Map(entries) => !entries.is_empty(),
        _ => false,
    }
}

/// How tightly an operator binds. Operators with the same number are printed as one run.
fn strength(op: BinaryOp) -> u8 {
    match op {
        BinaryOp::Or => 1,
        BinaryOp::And => 2,
        BinaryOp::Eq
        | BinaryOp::NotEq
        | BinaryOp::Lt
        | BinaryOp::LtEq
        | BinaryOp::Gt
        | BinaryOp::GtEq => 3,
        BinaryOp::BitOr => 4,
        BinaryOp::BitXor => 5,
        BinaryOp::BitAnd => 6,
        BinaryOp::Shl | BinaryOp::Shr => 7,
        BinaryOp::Add | BinaryOp::Sub => 8,
        BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => 9,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Formats, and checks that formatting the result again changes nothing.
    fn fmt(src: &str) -> String {
        let once = match format_source(src) {
            Ok(out) => out,
            Err(err) => panic!("could not format: {err:?}\n{src}"),
        };
        let twice = format_source(&once).expect("formatted code must format again");
        assert_eq!(once, twice, "formatting twice changed the result");
        once
    }

    fn body(src: &str) -> String {
        let out = fmt(&format!("fn main() {{\n{src}\n}}"));
        let inner = out
            .strip_prefix("fn main() {\n")
            .and_then(|s| s.strip_suffix("}\n"))
            .expect("body");
        inner
            .lines()
            .map(|l| l.strip_prefix("    ").unwrap_or(l))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_dot_on_the_line_after_a_cast() {
        let one = "fn f() {\n    let a = x as T\n        .b\n}\n";
        assert_eq!(
            fmt("fn f() { let a = x as T // c\n.b }"),
            one.replace("as T", "as T // c")
        );
        assert_eq!(fmt(one), one);
        let calls = "fn f() {\n    x as T\n        .a\n        .b(1)\n        .c()\n}\n";
        assert_eq!(fmt("fn f() { x as T\n.a.b(1).c() }"), calls);
        assert_eq!(fmt(calls), calls);
        let same_line = "fn f() { return x as [T].len() + (x as T).b + x as m.T }\n";
        assert_eq!(fmt(same_line), same_line);
    }

    #[test]
    fn a_comma_after_the_only_type_in_brackets() {
        for code in [
            "a[b,].new()",
            "a[[b],]",
            "a[b, c].new()",
            "a[b].new()",
            "a[int?].new()",
        ] {
            let code = format!("fn f() {{ {code} }}\n");
            assert_eq!(fmt(&code), code);
        }
        assert_eq!(fmt("fn f() { a[b, c,] }"), "fn f() { a[b, c] }\n");
        for code in ["g(1 /* c */, 2)", "[a /* b */ /* c */, d]"] {
            let code = format!("fn f() {{\n    {code}\n}}\n");
            assert_eq!(fmt(&code), code);
            assert_eq!(fmt(&code.replace("*/,", "*/\n ,")), code);
        }
        let comment = "fn f() { a[b, /* c */] }\n";
        assert_eq!(fmt("fn f() { a[b /* c */ ,] }"), comment);
        assert_eq!(fmt(comment), comment);
        let long = "a".repeat(100);
        let tall = format!("fn f() {{\n    a[\n        {long},\n    ]\n}}\n");
        assert_eq!(fmt(&format!("fn f() {{ a[{long},] }}")), tall);
        assert_eq!(fmt(&tall), tall);
    }

    #[test]
    fn a_semicolon_right_after_a_brace() {
        let code =
            "struct U {;\n    a: int\n\n    fn f() {;; g() }\n}\n\nenum E {; // why\n    A }";
        let clean =
            "struct U {\n    a: int\n\n    fn f() { g() }\n}\n\nenum E { // why\n    A\n}\n";
        assert_eq!(fmt(code), clean);
        assert_eq!(fmt("struct U {; a: int }"), "struct U { a: int }\n");
        assert_eq!(fmt("enum E {;}"), "enum E {}\n");
        assert_eq!(fmt("enum E {; fn f() {} }"), "enum E {\n    fn f() {}\n}\n");
    }

    #[test]
    fn imports_and_pub() {
        let messy = "// top\nimport   \"http\"\nimport \"net/http\"  as web // why\n\n\nimport A   as B from \"http\"\nimport {A,B as C} from \"x\"\nimport {\n  A, // one\n  // two\n  B\n} from \"x\"\npub  struct U { pub  a: http.Stack[ int ], b:web.C }\npub enum E { A\npub  fn f( &self ) { when self { web.E.A { } _ {} } } }";
        let clean = "// top\nimport \"http\"\nimport \"net/http\" as web // why\n\nimport A as B from \"http\"\nimport { A, B as C } from \"x\"\nimport {\n    A, // one\n    // two\n    B,\n} from \"x\"\n\npub struct U { pub a: http.Stack[int], b: web.C }\n\npub enum E {\n    A\n\n    pub fn f(&self) {\n        when self {\n            web.E.A {}\n            _ {}\n        }\n    }\n}\n";
        assert_eq!(fmt(messy), clean);
        assert_eq!(fmt("import \"a\"\n// end\n"), "import \"a\"\n\n// end\n");
        assert_eq!(
            fmt("import\"a\";import\"b\"as c;pub fn f(){}"),
            "import \"a\"\nimport \"b\" as c\n\npub fn f() {}\n"
        );
        // A list that doesn't fit on one line gets a line for each name, and a comma after the last.
        let names: Vec<String> = (0..20).map(|n| format!("Name{n}")).collect();
        let long = fmt(&format!("import {{{}}} from \"a\"", names.join(",")));
        let lines = names.iter().map(|n| format!("    {n},\n"));
        let lines: String = lines.collect();
        assert_eq!(long, format!("import {{\n{lines}}} from \"a\"\n"));
    }

    #[test]
    fn spacing_and_one_line_arms() {
        let messy = "fn area( s:&Shape )->f64{\nwhen s{\n  Circle( r ){return 3.14159*r*r}\n      Rect(w,h){return w*h;}\n}}";
        let clean = "fn area(s: &Shape) -> f64 {\n    when s {\n        Circle(r) { return 3.14159 * r * r }\n        Rect(w, h) { return w * h }\n    }\n}\n";
        assert_eq!(fmt(messy), clean);
    }

    #[test]
    fn showcase_is_already_formatted() {
        let src = include_str!("../examples/showcase.kr");
        let out = fmt(src);
        // Only the optional semicolons should go.
        assert_eq!(out, src.replace("1 : 2;", "1 : 2"));
    }

    #[test]
    fn types_and_items() {
        assert_eq!(
            fmt(
                "struct P{x:int,y:int}\nstruct E{}\nenum D{North;South}\nstruct N{\nnext:&mut Node?,\n\n\nm:[&str:[int]];view:&(Node?)\n}"
            ),
            "struct P { x: int, y: int }\n\nstruct E {}\n\nenum D { North, South }\n\nstruct N {\n    next: &mut Node?\n\n    m: [&str: [int]]\n    view: &(Node?)\n}\n"
        );
    }

    #[test]
    fn methods_and_from() {
        let messy = "struct P { src:&str, pos:int // where\n  // makes one\n  fn new( src:&str )->P{return P(src: src, pos: 0)}\nfn next( & mut self )->&str   from self . src{ self.pos+=1\nreturn self.src[0..1] }\n\n\n /* all */ fn all(&self,out:&mut [&str]  from self.src , n:int)fails &str from self.src{}\n // last\n}";
        let clean = "struct P {\n    src: &str\n    pos: int // where\n\n    // makes one\n    fn new(src: &str) -> P { return P(src: src, pos: 0) }\n\n    fn next(&mut self) -> &str from self.src {\n        self.pos += 1\n        return self.src[0..1]\n    }\n\n    /* all */ fn all(&self, out: &mut [&str] from self.src, n: int) fails &str from self.src {}\n    // last\n}\n";
        assert_eq!(fmt(messy), clean);
        assert_eq!(
            fmt("enum E{A(int),B; fn f(self){}}\nstruct S{fn f(){}}"),
            "enum E {\n    A(int)\n    B\n\n    fn f(self) {}\n}\n\nstruct S {\n    fn f() {}\n}\n"
        );
        // A comma after `from` can start the next source or the next parameter.
        let out =
            "fn f(a: &mut [&str] from b, c.x, b: &str, c: &V) -> &str from a, b fails int {}\n";
        assert_eq!(fmt(out), out);
        assert_eq!(
            fmt("struct S { x: int // first\n fn f(self) {} // second\n fn g(self) {} }"),
            "struct S {\n    x: int // first\n\n    fn f(self) {} // second\n\n    fn g(self) {}\n}\n"
        );
        let long = "struct S {\n    fn long(&mut self, some_parameter: &str, another: &mut [&str] from some_parameter, self.text, number: int) {}\n}\n";
        let broken = "struct S {\n    fn long(\n        &mut self,\n        some_parameter: &str,\n        another: &mut [&str] from some_parameter, self.text,\n        number: int,\n    ) {}\n}\n";
        assert_eq!(fmt(long), broken);
    }

    #[test]
    fn functions_as_types_and_formatted_text() {
        let clean = r#"struct Route {
    path: str
    handler: fn(&Request, &Site) -> Response
    pick: fn(names: &[str], key: &str) -> &str from names
    many: [fn(int) -> int?]
    maybe: (fn(int) -> int)?
    map: [str: fn()]
    deep: fn(fn(a: &str) -> &str from a, int) -> fn(int) -> bool fails str
    store: fn(out: &mut [&str] from a, b, a: &str, b: &str) fails &str from a, b
    auto: int

    auto fn close(self) fails str {}

    fn auto(&self) {}
}

fn use_it(f: fn(a: &str, n: &str) -> &str from a, g: fn(a: &str) -> &str from a, b: int) {
    let s = f"{name} has {count + 1} items"
    let t = f"{{{a}}} {ages["Ada"]} {if c { 1 } else { 2 }} {f"in {x}"}{y}"
    let u = f""
    let v = f"\u{41}\n{ {let z = 1; z} } {(c ? 1 : 2)} {try load()} {g(a) else 0} é {'}'}"
    let w = Stack[fn(int) -> int].new()
    f("x")(2)
    xs[0](1)
    let q = x as int ? 1 : 2
}
"#;
        assert_eq!(fmt(clean), clean);
        let messy = "struct A{pub  auto   fn  close( self )fails  str{}   // c\n}\nfn f(g :fn( a:&str ,b:int )->&str  from  a){\nlet s=f\"a {  x  /* in */} b\"/* after */ ;let t=1\n}\n";
        let tidy = "struct A {\n    pub auto fn close(self) fails str {} // c\n}\n\nfn f(g: fn(a: &str, b: int) -> &str from a) {\n    let s = f\"a {x /* in */} b\" /* after */\n    let t = 1\n}\n";
        assert_eq!(fmt(messy), tidy);
    }

    #[test]
    fn values_in_formatted_text() {
        for (messy, tidy) in [
            (r#"f"{a+b}  {  c  }""#, r#"f"{a + b}  {c}""#),
            (
                r#"f"{{{g( 1,[2,3,] )}}}{{x+y}}""#,
                r#"f"{{{g(1, [2, 3])}}}{{x+y}}""#,
            ),
            (r#"f"{ {1} }{m["a"  ]}""#, r#"f"{ { 1 } }{m["a"]}""#),
            (r#"f"{f" {a+b} "}""#, r#"f"{f" {a + b} "}""#),
            (
                r#"f"{(a?1:2)}{if a{1}else{2}}""#,
                r#"f"{(a ? 1 : 2)}{if a { 1 } else { 2 }}""#,
            ),
            (
                r#"f"{a/* 1 *//* 2 */}{/* 3 */b}""#,
                r#"f"{a /* 1 */ /* 2 */}{/* 3 */ b}""#,
            ),
            (
                r#"f"{U(a:1,b:2)}\"{x .y . z()}""#,
                r#"f"{U(a: 1, b: 2)}\"{x.y.z()}""#,
            ),
            // These don't work on one line in the usual layout, so they stay the way they are.
            (r#"f"{a+b}{ {let z=1;z} }""#, r#"f"{a + b}{ {let z=1;z} }""#),
            (r#"f"{when a{1{b}_{c}}}""#, r#"f"{when a{1{b}_{c}}}""#),
        ] {
            let program = |text: &str| format!("fn f() {{ print({text}) }}\n");
            assert_eq!(fmt(&program(messy)), program(tidy));
            assert_eq!(fmt(&program(tidy)), program(tidy));
        }
        // The text never breaks, however long it is. What is around it does.
        let list = "1111111111, ".repeat(12);
        let long = format!("f\"{{g({list}1).h(2).i(3)}} and {{a || b}}\"");
        let tall = format!("fn f() {{\n    print(\n        {long},\n        1,\n    )\n}}\n");
        assert_eq!(fmt(&format!("fn f() {{ print({long},1) }}")), tall);
        assert_eq!(fmt(&tall), tall);
    }

    #[test]
    fn test_programs_are_already_formatted() {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/empty_variants_run.txt"),
            include_str!("../tests/programs/stored_views_run.txt"),
            include_str!("../tests/programs/pointers_to_parts_run.txt"),
            include_str!("../tests/programs/branch_values_run.txt"),
            include_str!("../tests/programs/structs_with_pointers_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closures_run.txt"),
            include_str!("../tests/programs/stored_closures_run.txt"),
            include_str!("../tests/programs/closure_errors_run.txt"),
            include_str!("../tests/programs/list_functions_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/hashable_run.txt"),
            include_str!("../tests/programs/equatable_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/struct_keys_library_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/parts_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/traits_run.txt"),
            include_str!("../tests/programs/limits_run.txt"),
            include_str!("../tests/programs/self_run.txt"),
            include_str!("../tests/programs/task_results_run.txt"),
            include_str!("../tests/programs/task_closures_run.txt"),
            include_str!("../tests/programs/caught_closures_run.txt"),
            include_str!("../tests/programs/stored_closures_sync_run.txt"),
            include_str!("../tests/programs/lock_closures_run.txt"),
            include_str!("../tests/programs/task_lists_run.txt"),
        ];
        for (name, src, _) in files.into_iter().flat_map(crate::checker::tests::programs) {
            assert_eq!(fmt(&src).trim_end(), src, "{name}");
        }
    }

    #[test]
    fn lengths_made_of_constants() {
        let messy = "struct S{a:[int;N*2],b:[[u8;(N+1)*2];sizes.WIDTH]}\nfn f(){return [0;(4)]}\nfn g(){return [0; // items\nN]}";
        let clean = "struct S { a: [int; N * 2], b: [[u8; (N + 1) * 2]; sizes.WIDTH] }\n\nfn f() { return [0; (4)] }\n\nfn g() {\n    return [\n        0; // items\n        N\n    ]\n}\n";
        assert_eq!(fmt(messy), clean);
        assert_eq!(fmt(clean), clean);
    }

    #[test]
    fn arrays() {
        let messy = "struct Grid{cells:[[int;3] ;0x2],names :[str;2]?}\nfn sum(a:&[int;4],m:[str:[u8;1_000]])->[int;4]{return [1+2;4]}";
        let clean = "struct Grid { cells: [[int; 3]; 0x2], names: [str; 2]? }\n\nfn sum(a: &[int; 4], m: [str: [u8; 1_000]]) -> [int; 4] { return [1 + 2; 4] }\n";
        assert_eq!(fmt(messy), clean);
        assert_eq!(fmt(clean), clean);
        assert_eq!(body("let a = [ [0;2] ;3 ]"), "let a = [[0; 2]; 3]");
        assert_eq!(body("let a = [\n    0;\n    4\n]"), "let a = [0; 4]");
        // Statements separated by `;` are not affected.
        assert_eq!(
            body("let a = [0;4];let b = a[0];"),
            "let a = [0; 4]\nlet b = a[0]"
        );
        for src in [
            "fn main() {\n    let a = [0 /* zero */; 4 /* four */] // all\n}\n",
            "fn main() {\n    let a = [ // start\n        0; // zero\n        4 // four\n    ]\n}\n",
        ] {
            let once = fmt(src);
            assert_eq!(fmt(&once), once);
            assert_eq!(once.matches("/*").count() + once.matches("//").count(), 3);
        }
        let tall = "let a = [ // start\n    0; // zero\n    4 // four\n]";
        assert_eq!(body(tall), tall);
    }

    #[test]
    fn pointers_in_brackets() {
        for (messy, clean) in [
            ("Box[ & mut && int ](val:p)", "Box[&mut &&int](val: p)"),
            ("first[ &&int,int ? ](xs)", "first[&&int, int?](xs)"),
            ("s.map[ [ & mut & str ] ]( q )", "s.map[[&mut &str]](q)"),
            ("Box[ ( & int ) ? ].new()", "Box[(&int)?].new()"),
            ("a[ x&&y ]", "a[x && y]"),
        ] {
            assert_eq!(
                body(&format!("let v = {messy}")),
                format!("let v = {clean}")
            );
            assert_eq!(
                body(&format!("let v = {clean}")),
                format!("let v = {clean}")
            );
        }
    }

    #[test]
    fn parentheses_and_operators_are_kept() {
        assert_eq!(body("let a=(1+2)*3-((4))"), "let a = (1 + 2) * 3 - ((4))");
        assert_eq!(body("let a=-x+!y as int"), "let a = -x + !y as int");
        assert_eq!(body("let a=(f)(x)[0].y"), "let a = (f)(x)[0].y");
        assert_eq!(body("let p=& &x"), "let p = & &x");
        assert_eq!(body("for i in 0 .. n+1{}"), "for i in 0..n + 1 {}");
        assert_eq!(body("*p+=1;x=y;;z( )"), "*p += 1\nx = y\nz()");
        assert_eq!(
            body("let l=[1,2,]; let m=[:]"),
            "let l = [1, 2]\nlet m = [:]"
        );
    }

    #[test]
    fn comments_stay_where_they_were() {
        let src = "// top\n\n/* about main */\nfn main() { // opens\n\n    // first\n    let a = 1 // one\n\n\n    // second\n\n    // third\n    foo(a, /* inline */ b)\n    // last\n} // done\n\n// end\n";
        let want = "// top\n\n/* about main */\nfn main() { // opens\n    // first\n    let a = 1 // one\n\n    // second\n\n    // third\n    foo(a, /* inline */ b)\n    // last\n} // done\n\n// end\n";
        assert_eq!(fmt(src), want);
        assert_eq!(
            body("foo(a, // the a\nb // the b\n)"),
            "foo(\n    a, // the a\n    b, // the b\n)"
        );
        assert_eq!(
            fmt("struct A {\n x: int, // the x\n // above y\n y: int\n // tail\n}"),
            "struct A {\n    x: int // the x\n    // above y\n    y: int\n    // tail\n}\n"
        );
        assert_eq!(
            body("foo(\na\n// after\n)"),
            "foo(\n    a,\n    // after\n)"
        );
        assert_eq!(fmt("// only a comment"), "// only a comment\n");
        assert_eq!(fmt("\n\n"), "");
    }

    #[test]
    fn long_code_is_wrapped() {
        assert_eq!(
            body(
                "let user = create_user_account(first_name_value, last_name_value, email_address_value, phone_number)"
            ),
            "let user = create_user_account(\n    first_name_value,\n    last_name_value,\n    email_address_value,\n    phone_number,\n)"
        );
        assert_eq!(
            body(
                "users.push(UserView(name: some_function_name(line_of_text), age: compute_the_age(line_of_text), x: 1))"
            ),
            "users.push(UserView(\n    name: some_function_name(line_of_text),\n    age: compute_the_age(line_of_text),\n    x: 1,\n))"
        );
        assert_eq!(
            body(
                "if first_condition_is_true && second_condition_is_true || third_condition_is_true && fourth_one { go() }"
            ),
            "if first_condition_is_true && second_condition_is_true ||\n    third_condition_is_true && fourth_one\n{\n    go()\n}"
        );
        assert_eq!(
            body(
                "let message = some_long_condition_name(argument) ? \"the first possible answer\" : \"the second possible answer\""
            ),
            "let message = some_long_condition_name(argument) ?\n    \"the first possible answer\" :\n    \"the second possible answer\""
        );
    }

    /// The parameters break before a type does, wherever the line is full.
    #[test]
    fn parameters_break_before_types() {
        let types = [
            "[[float; 4]]",
            "[[float; 4]] fails [[int; 4]]",
            "[float; WIDE * 2] fails str",
            "[str: [int; 4]]",
            "Pair[int, str]",
            "geo.Pair[[int; 4], str]?",
            "&[int; 4] from first, second.names",
            "fn(int, str) -> [int; 4]",
            "fn() -> [int; 4] fails [str; 2]",
            "(&fn(a: &str, b: int) -> &str from a)?",
            "&mut [[&str; 4]; 100] from first fails Wrong[int, str] from second",
        ];
        for ty in types {
            // Some of these headers just fit, and in the others the line ends in each place of the type.
            for more in 0..70 {
                let name = format!("f{}", "x".repeat(more));
                let head = format!("fn {name}(first: int, second: &User) -> {ty}");
                let tall = |indent: &str| {
                    format!("fn {name}(\n{indent}    first: int,\n{indent}    second: &User,\n{indent}) -> {ty}")
                };
                let fits = |indent: usize, end: &str| indent + width(&head) + width(end) <= WIDTH;
                let one = if fits(0, " {") { head.clone() } else { tall("") };
                assert_eq!(fmt(&format!("{head} {{\n    go()\n}}")), format!("{one} {{\n    go()\n}}\n"));
                let one = if fits(4, " {") { head.clone() } else { tall("    ") };
                let method = |head: &str| format!("impl Show for User {{\n    {head} {{\n        go()\n    }}\n}}\n");
                assert_eq!(fmt(&method(&head)), method(&one));
                let one = if fits(4, "") { head.clone() } else { tall("    ") };
                let signature = |head: &str| format!("trait Show {{\n    {head}\n    fn other(&self)\n}}\n");
                assert_eq!(fmt(&signature(&head)), signature(&one));
            }
        }
    }

    #[test]
    fn long_types_in_other_places() {
        // The type of a function breaks at its own parameters.
        let out = "fn way(
    a_parameter_with_a_long_name: &fn(
        first_number: int,
        second_number: int,
        third_number: int,
    ) -> [[float; 4]],
) {}
";
        assert_eq!(fmt(&out.split_whitespace().collect::<Vec<_>>().join(" ")), out);
        // Nothing but the type can break here.
        let name = "a_function_with_a_very_long_name_that_takes_nothing_and_gives_more_than_one_line_can_hold";
        for (head, want) in [
            (format!("fn {name}() -> [[float; 4]]"), format!("fn {name}() -> [[\n    float;\n    4\n]]")),
            (format!("fn {name}_of_numbers() -> Number"), format!("fn {name}_of_numbers() -> Number")),
            (format!("fn {name}[T]() -> [T; 4]"), format!("fn {name}[\n    T,\n]() -> [T; 4]")),
        ] {
            assert_eq!(fmt(&format!("{head} {{\n    go()\n}}")), format!("{want} {{\n    go()\n}}\n"));
        }
        // A type that is wider than a line by itself breaks after the parameters.
        let long = "a_type_with_a_name_that_is_much_too_long_for_one_line_together_with_all_that_is_around_it.Name";
        assert_eq!(
            fmt(&format!("fn f(a: int) -> [{long}; 100] {{\n    go()\n}}")),
            format!("fn f(\n    a: int,\n) -> [\n    {long};\n    100\n] {{\n    go()\n}}\n")
        );
        // A `let` breaks its value before its type, and a struct has a line for each field.
        assert_eq!(
            body("let numbers_with_a_long_name: [[[float; WIDE]; 100]] = make_the_numbers_with_a_name(1, 2, 3, 4000)"),
            "let numbers_with_a_long_name: [[[float; WIDE]; 100]] = make_the_numbers_with_a_name(\n    1,\n    2,\n    3,\n    4000,\n)"
        );
        assert_eq!(
            fmt("struct Wide { a_field_with_a_very_long_name: [[[float; WIDE]; 100]], another_field_with_a_long_name: [[float; WIDE]] }"),
            "struct Wide {\n    a_field_with_a_very_long_name: [[[float; WIDE]; 100]]\n    another_field_with_a_long_name: [[float; WIDE]]\n}\n"
        );
        // The same for the type of a function, also if it was written on several lines.
        let wide = "fn f(first: int, second: int) -> fn(a_name_of_a_type_with_many_letters: int, and_one_more_of_them: str) -> [int; 4] {\n    go()\n}\n";
        let tall = "fn f(\n    first: int,\n    second: int,\n) -> fn(a_name_of_a_type_with_many_letters: int, and_one_more_of_them: str) -> [int; 4] {\n    go()\n}\n";
        assert_eq!(fmt(wide), tall);
        assert_eq!(fmt("fn f(first: int) -> fn(\n    int,\n    str,\n) -> [int; 4] {}"), "fn f(first: int) -> fn(int, str) -> [int; 4] {}\n");
        let wider = wide.replace("-> [int; 4]", "-> [int; 4] fails [str; 1_000_000]");
        let taller = "fn f(\n    first: int,\n    second: int,\n) -> fn(\n    a_name_of_a_type_with_many_letters: int,\n    and_one_more_of_them: str,\n) -> [int; 4] fails [str; 1_000_000] {\n    go()\n}\n";
        assert_eq!(fmt(&wider), taller);
        // A comment stays where it is.
        let noted = "fn f(first: int) -> [\n    int; // what\n    4\n] {\n    go()\n}\n";
        assert_eq!(fmt(noted), noted);
    }

    #[test]
    fn numbers_fill_the_line() {
        let list = (0..60).map(|n| (n * 37).to_string()).collect::<Vec<_>>();
        let out = body(&format!("let t = [{}]", list.join(",")));
        assert!(out.lines().all(|l| l.chars().count() <= WIDTH - INDENT));
        assert_eq!(out.lines().count(), 6, "{out}");
        assert!(out.ends_with(",\n]"));
    }

    #[test]
    fn if_and_else_break_together() {
        assert_eq!(
            body("let t=if a>1{\"x\"}else{\"y\"}"),
            "let t = if a > 1 { \"x\" } else { \"y\" }"
        );
        assert_eq!(
            body("if a{\nx()\n}\nelse if b{y()}else{z()}"),
            "if a {\n    x()\n} else if b {\n    y()\n} else {\n    z()\n}"
        );
        assert_eq!(body("if a { return }"), "if a { return }");
        // An `if` that asks if there is a value.
        let short = "if let x = f(1) { print(x) } else { print(0) }";
        assert_eq!(body("if let   x=f( 1 )\n{print(x)}else{print(0)}"), short);
        assert_eq!(
            body("if let mut x : u8=f(1){\nx+=1\n}else if let y=&g{print(y)}"),
            "if let mut x: u8 = f(1) {\n    x += 1\n} else if let y = &g {\n    print(y)\n}"
        );
        assert_eq!(
            body(
                "if let user = find_the_user_account(first_name_value, last_name_value, email_address_value, 12) { go() }"
            ),
            "if let user = find_the_user_account(\n    first_name_value,\n    last_name_value,\n    email_address_value,\n    12,\n) {\n    go()\n}"
        );
    }

    #[test]
    fn method_chains() {
        assert_eq!(
            body("let x = text\n.lines()\n   .rev()"),
            "let x = text\n    .lines()\n    .rev()"
        );
        assert_eq!(
            body("let x = text.lines().rev()"),
            "let x = text.lines().rev()"
        );
        assert_eq!(body("let x = text\n.lines()"), "let x = text.lines()");
    }

    #[test]
    fn layout_the_author_chose() {
        let src = "let u = User(\n    name: a,\n    age: 1,\n)\nlet l = [\n    a,\n    b,\n]\nlet v = foo(a) else err {\n    return\n}\nlet w = foo(a) else { return }";
        assert_eq!(body(src), src);
        assert_eq!(body("let a = foo(\n  x, y)"), "let a = foo(x, y)");
    }

    #[test]
    fn syntax_errors_are_returned() {
        assert!(matches!(
            format_source("fn main( {"),
            Err(FormatError::Syntax(_))
        ));
    }

    /// A comment can be anywhere. Formatting has to keep it, and has to be finished in one go.
    #[test]
    fn comments_between_any_two_words() {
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
            include_str!("../tests/programs/hashable_run.txt"),
            include_str!("../tests/programs/equatable_run.txt"),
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
            include_str!("../tests/programs/pointer_fields_run.txt"),
        ];
        let mut all: Vec<String> = files
            .into_iter()
            .flat_map(crate::checker::tests::programs)
            .map(|(_, src, _)| src)
            .collect();
        all.push(include_str!("../examples/showcase.kr").to_string());
        all.push(crate::analysis::tests::GENERICS.to_string());
        let comments = [" /* c */ ", " // c\n", "\n/* c */\n", "\n", "\n\n// c\n\n"];
        // Trying every place takes a minute in a debug build, so this takes every 17th.
        let starts = |src: &str| -> Vec<usize> {
            lexer::lex(src)
                .expect("lexes")
                .iter()
                .map(|t| t.span.start)
                .collect()
        };
        let places = all
            .iter()
            .flat_map(|src| starts(src).into_iter().map(move |at| (src, at)));
        let mut tried = 0;
        for (i, (src, at)) in places.enumerate().step_by(17) {
            let new = format!("{}{}{}", &src[..at], comments[i % 5], &src[at..]);
            match format_source(&new) {
                Ok(_) => _ = fmt(&new),
                Err(FormatError::Syntax(_)) => continue,
                Err(FormatError::Mismatch) => panic!("changed the program:\n{new}"),
            }
            tried += 1;
        }
        assert!(tried > 300, "{tried}");
        assert_eq!(
            body("let x = a + b // c\n.len()"),
            "let x = a + b.len() // c"
        );
    }

    /// The file after formatting only the lines from `first` to `last`.
    fn some_lines(src: &str, first: usize, last: usize) -> String {
        let starts = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1));
        let starts: Vec<usize> = starts.collect();
        let end = src[starts[last]..]
            .find('\n')
            .map_or(src.len(), |i| starts[last] + i);
        let end = end - usize::from(src[..end].ends_with('\r'));
        let edits = format_lines(src, Span::new(starts[first], end)).expect("formats");
        for ((a, _), (b, _)) in edits.iter().zip(&edits[1.min(edits.len())..]) {
            assert!(a.end <= b.start, "{edits:?}");
        }
        assert!(
            edits
                .iter()
                .all(|(s, _)| starts[first] <= s.start && s.end <= end),
            "{edits:?}"
        );
        crate::lint::apply(src, edits)
    }

    #[test]
    fn formatting_some_lines() {
        let src = "fn  a( ) {\n  let x=1;let y=2\n\n\n      print( x,y )   \n}\nfn  b( ) { }\n";
        let lines = |first, last| some_lines(src, first, last);
        assert_eq!(lines(0, 0), src.replace("fn  a( ) {", "fn a() {"));
        assert_eq!(
            lines(1, 1),
            src.replace("  let x=1;let y=2", "    let x = 1\n    let y = 2")
        );
        assert_eq!(
            lines(4, 4),
            src.replace("      print( x,y )   ", "    print(x, y)")
        );
        // There is one blank line too many.
        assert_eq!(
            lines(1, 4),
            src.replace(
                "  let x=1;let y=2\n\n\n      print( x,y )   ",
                "    let x = 1\n    let y = 2\n\n    print(x, y)"
            )
        );
        assert_eq!(
            lines(3, 4),
            src.replace("\n\n\n      print( x,y )   ", "\n\n    print(x, y)")
        );
        // An empty line goes between two functions.
        assert_eq!(lines(6, 6), src.replace("fn  b( ) { }", "\nfn b() {}"));
        assert_eq!(lines(0, 7), fmt(src));
        // Nothing to do, and nothing that can be done without another line.
        assert_eq!(some_lines("fn a() {}\n", 0, 0), "fn a() {}\n");
        assert_eq!(some_lines("fn a()\n{}\n", 0, 0), "fn a()\n{}\n");
        assert_eq!(some_lines("fn a()\n{}\n", 0, 1), "fn a() {}\n");
        assert_eq!(
            some_lines("fn a() {\r\nb( )\r\n}\r\n", 1, 1),
            "fn a() {\r\n    b()\r\n}\r\n"
        );
        assert!(format_lines("fn a( {", Span::new(0, 7)).is_err());
    }

    /// Whatever lines are selected, the program stays the same, and formatting the rest later gives
    /// the same file as formatting all of it at once.
    /// A comma at the start of a line can be outside of the lines, while the formatter puts it in them.
    #[test]
    fn formatting_some_lines_with_commas_between_them() {
        let src = "fn main() {\n    print(\n        1\n        , 2\n        , 3\n    )\n    let xs = [\n        1\n        , 2 ]\n    print(xs); print(1)\n    print( [\n  1, 2\n ,\n] )\n}\n";
        let words = |src: &str| -> Vec<TokenKind> {
            let tokens = lexer::lex(src).expect("lexes").into_iter().map(|t| t.kind);
            tokens.filter(|kind| *kind != TokenKind::Newline).collect()
        };
        let count = src.matches('\n').count();
        for first in 0..count {
            for last in first..count {
                let some = some_lines(src, first, last);
                assert_eq!(fmt(&some), fmt(src), "lines {first} to {last}:\n{some}");
                let commas = |src: &str| {
                    words(src)
                        .iter()
                        .filter(|kind| **kind == TokenKind::Comma)
                        .count()
                };
                assert!(
                    commas(&some) <= commas(src) + 2,
                    "lines {first} to {last}:\n{some}"
                );
                // Lines end as they did.
                let other = some_lines(&src.replace('\n', "\r\n"), first, last);
                assert_eq!(other, some.replace('\n', "\r\n"), "lines {first} to {last}");
            }
        }
    }

    /// The formatter can put a comma on the other side of a comment. If only one of these places is on the
    /// lines, both stay as they are.
    #[test]
    fn formatting_some_lines_with_comments_next_to_commas() {
        let src = "fn main() {\n    let xs = [\n        1 // one\n        , 2 // two\n        , 3\n    ]\n}\n";
        assert_eq!(some_lines(src, 2, 2), src);
        let first = src.replace("1 // one\n        , 2", "1, // one\n        2");
        assert_eq!(some_lines(src, 2, 3), first);
        // A comma that is new doesn't need another line.
        let src = "fn main() {\n    let xs = [\n        1,\n        2// two\n    ]\n}\n";
        assert_eq!(some_lines(src, 3, 3), src.replace("2//", "2, //"));
        let src = "fn f(e: E /* c\n */ , o: N) {}\n";
        assert_eq!(some_lines(src, 1, 1), src.replace(" ,", ","));

        const GAPS: [&str; 9] = [
            "",
            "\n",
            " // c\n",
            "\n// c\n",
            " /* c */ ",
            " /* c\n*/ ",
            " /* c */\n",
            "\n/* c */ ",
            " // c\n// d\n",
        ];
        // `@` is the comma or the semicolon that has comments around it.
        let programs = [
            "fn f() {\n  let xs = [1@ 2, 3]\n}\n",
            "fn f() { g(a, b@\n) }\n",
            "fn f(e: E@ o: N?) {}\n",
            "fn f() { let p = P(x: 1@ y: 2) }\n",
            "fn f() { let m = [1: 2@ 3: 4] }\n",
            "import { PI@ E } from \"math\"\n",
            "struct P { x: int@ y: int }\n",
            "enum E { A@ B(x: int) }\n",
            "fn f() {\nlet x = 1; let y = 2\n}\n",
        ];
        let mut tried = 0;
        for program in programs {
            let (start, end) = program.split_once(['@', ';']).expect("a comma");
            let mark = if program.contains('@') { ',' } else { ';' };
            for (before, after) in GAPS.iter().flat_map(|a| GAPS.iter().map(move |b| (a, b))) {
                let src = format!("{start}{before}{mark}{after}{end}");
                let Ok(whole) = format_source(&src) else {
                    continue;
                };
                let count = src.matches('\n').count();
                for first in 0..count {
                    for last in first..count {
                        let some = some_lines(&src, first, last);
                        assert_eq!(
                            fmt(&some),
                            whole,
                            "lines {first} to {last} of:\n{src}\n----\n{some}"
                        );
                        tried += 1;
                    }
                }
            }
        }
        assert!(tried > 5000, "{tried}");
    }

    #[test]
    fn formatting_some_lines_of_every_program() {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/values_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closures_run.txt"),
            include_str!("../tests/programs/stored_closures_run.txt"),
            include_str!("../tests/programs/closure_errors_run.txt"),
            include_str!("../tests/programs/list_functions_run.txt"),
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
        ];
        let programs = files.into_iter().flat_map(crate::checker::tests::programs);
        let mut all: Vec<String> = programs.map(|(_, src, _)| src).collect();
        all.push(include_str!("../examples/showcase.kr").to_string());
        all.push(crate::analysis::tests::GENERICS.to_string());
        let (mut tried, mut seed) = (0, 7_usize);
        let mut next = |below: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % below.max(1)
        };
        for src in &all {
            for _ in 0..2 {
                let messy = untidy(src, &mut next);
                let Ok(whole) = format_source(&messy) else {
                    continue;
                };
                let count = messy.matches('\n').count();
                let first = next(count + 1);
                let last = first + next((count + 1 - first).min(6));
                let some = some_lines(&messy, first, last);
                assert_eq!(
                    fmt(&some),
                    whole,
                    "lines {first} to {last} of:\n{messy}\n----\n{some}"
                );
                assert_eq!(some_lines(&messy, 0, count), whole);
                tried += usize::from(some != messy);
            }
        }
        assert!(tried > 60, "{tried}");
    }

    /// The same program with other spaces, lines and comments between its words.
    fn untidy(src: &str, next: &mut dyn FnMut(usize) -> usize) -> String {
        let tokens = lexer::lex(src).expect("lexes");
        let mut out = String::new();
        let mut end = 0;
        for (i, token) in tokens.iter().enumerate() {
            let gap = &src[end..token.span.start];
            let is_text = |t: &Token| {
                matches!(
                    t.kind,
                    TokenKind::FText(_) | TokenKind::FEnd | TokenKind::FSpec(_) | TokenKind::FStart
                )
            };
            let is_open = !is_text(token) && (i == 0 || !is_text(&tokens[i - 1]));
            let is_comma =
                token.kind == TokenKind::Comma || i > 0 && tokens[i - 1].kind == TokenKind::Comma;
            let new = match next(90) {
                _ if !is_open || gap.contains("//") => gap.to_string(),
                0 | 1 => format!("{gap}  "),
                2 if !gap.is_empty() || token.kind == TokenKind::Comma => format!("{gap}\n   "),
                3 => gap.replace("    ", " "),
                4 if is_comma || next(4) == 0 => format!("{gap} /* c */ "),
                5 if is_comma || next(4) == 0 => format!("{gap} // c\n"),
                6..12 if is_comma => format!("{gap} // c\n"),
                12..15 if is_comma => format!("{gap} /* c\n */ "),
                _ => gap.to_string(),
            };
            let text = &src[token.span.start..token.span.end];
            let more = format!("{out}{new}{text}");
            out = more;
            end = token.span.end;
        }
        // Not every change is allowed at every place.
        out + &src[end..]
    }

    #[test]
    fn comments_keep_their_order() {
        assert_eq!(body("let a = 1 /* x */ // y"), "let a = 1 /* x */ // y");
        assert_eq!(body("let a = // c1\n// c2\n1"), "let a = // c1\n// c2\n1");
        assert_eq!(body("foo(/* hi */)"), "foo(/* hi */)");
        assert_eq!(body("foo( /* a */ /* b */ )"), "foo(/* a */ /* b */)");
        assert_eq!(
            body("foo(\n// c1\n// c2\n)"),
            "foo(\n    // c1\n    // c2\n)"
        );
        assert_eq!(
            body("foo(\n// c1\n/* c2 */\n)"),
            "foo(\n    // c1\n    /* c2 */\n)"
        );
        assert_eq!(
            body("let x = [\n// c1\n// c2\n]"),
            "let x = [\n    // c1\n    // c2\n]"
        );
        assert_eq!(
            body("let m = [\n// c1\n// c2\n:\n]"),
            "let m = [\n    // c1\n    // c2\n    :\n]"
        );
        assert_eq!(
            fmt("fn f(\n// c1\n// c2\n) {}"),
            "fn f(\n    // c1\n    // c2\n) {}\n"
        );
        assert_eq!(
            body("foo(a /* c1 */ // c2\n)"),
            "foo(\n    a, /* c1 */ // c2\n)"
        );
    }

    #[test]
    fn several_values_in_an_arm() {
        let arm = |src: &str| {
            let out = body(&format!("when x {{ {src} {{}} }}"));
            let out = out
                .strip_prefix("when x {\n")
                .and_then(|s| s.strip_suffix("\n}"));
            out.expect("an arm").to_string()
        };
        assert_eq!(arm("1|2  |-3"), "    1 | 2 | -3 {}");
        assert_eq!(arm("1\n|\n2 |\n3"), "    1 | 2 | 3 {}");
        assert_eq!(
            arm("A( n )|http.E.B(n,_)|C"),
            "    A(n) | http.E.B(n, _) | C {}"
        );
        assert_eq!(arm("1 /* a */ | /* b */ 2"), "    1 /* a */ | /* b */ 2 {}");
        assert_eq!(
            arm("1 | // a\n2 // b\n| 3"),
            "    1 | // a\n        2 | // b\n        3 {}"
        );
        // The values fill each line.
        let many = (100..160)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("|");
        let out = arm(&many);
        assert!(
            out.lines().all(|l| l.chars().count() <= WIDTH - INDENT),
            "{out}"
        );
        assert_eq!(out.lines().count(), 5, "{out}");
        assert!(
            out.lines().skip(1).all(|l| l.starts_with("        1")),
            "{out}"
        );
    }

    /// What is inside of a text over several lines is part of the program, so it stays.
    #[test]
    fn text_over_several_lines() {
        let messy = "fn f() {\nlet a = \"\"\"\n  x\n    y  \n\n  \"\"\"\n    g(  f\"\"\"\n{a+1}  {b}\n\"\"\",1 )\n}";
        let clean = "fn f() {\n    let a = \"\"\"\n  x\n    y  \n\n  \"\"\"\n    g(f\"\"\"\n{a + 1}  {b}\n\"\"\", 1)\n}\n";
        assert_eq!(fmt(messy), clean);
        let when = "fn f(s: &str) {\n    when s {\n        \"\"\"\n    a\n    \"\"\" | \"b\" {}\n    }\n}\n";
        assert_eq!(fmt(when), when);
    }

    /// Two comments, each between any two words that are close together.
    #[test]
    fn pairs_of_comments() {
        let small = "struct S { a: int, b: [int] }\nenum E { A, B(n: int), }\nfn f() {}\n\
            fn g(a: int, m: [str: int],) -> int? { return none }\nfn main() {\n    f();\n    let x = [1, 2,]\n    \
            let m = [:]\n    let e = [];\n    f() ; f()\n    x.len().max((1 + 2), g(1, m))\n}\n";
        let imports = "import \"a\"\nimport \"b/c\" as d;\nimport A from \"a\"\nimport A as B from \"a\"\n\
            import { C } from \"a\"; import { D, E as F, } from \"a\"\n\
            pub struct S { pub a: a.A, b: [d.B[int]] }\npub enum E { A\n    pub fn f() {} }\n\
            pub fn f(x: &a.A) -> d.B? fails a.E {\n    when x { a.E.A(b) | E.C(b) {} E.A {} }\n}\n";
        for src in [small, imports] {
            pairs_in(src);
        }
    }

    #[test]
    fn formats_top_level_consts() {
        let input = "/// App version.\npub const VERSION: &str = \"0.1.0\";\nconst MAX=100\nconst TABLE: [u32; 8] = [0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5]\nfn main() { print(VERSION, MAX, TABLE[0]) }\n";
        let formatted = format_source(input).expect("formats cleanly");
        assert_eq!(
            formatted,
            "/// App version.\npub const VERSION: &str = \"0.1.0\"\nconst MAX = 100\nconst TABLE: [u32; 8] = [\n    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,\n]\n\nfn main() { print(VERSION, MAX, TABLE[0]) }\n"
        );
        assert_eq!(format_source(&formatted).expect("idempotent"), formatted);
    }

    /// Constants stay in the groups that they were written in. Everything else gets an empty line.
    #[test]
    fn groups_of_constants() {
        for (src, want) in [
            ("const A=1\nconst B=2", "const A = 1\nconst B = 2\n"),
            ("const A=1; const B=2;", "const A = 1\nconst B = 2\n"),
            ("const A=1\n\n\n\nconst B=2", "const A = 1\n\nconst B = 2\n"),
            (
                "const A=1 // a\n// about B\nconst B=2\n\n// about C\nconst C=3",
                "const A = 1 // a\n// about B\nconst B = 2\n\n// about C\nconst C = 3\n",
            ),
            (
                "import \"a\"\nconst A=1\nfn f() {}\nconst B=2\ntest \"b\" {}\ntest \"c\" {}",
                "import \"a\"\n\nconst A = 1\n\nfn f() {}\n\nconst B = 2\n\ntest \"b\" {}\n\ntest \"c\" {}\n",
            ),
        ] {
            assert_eq!(fmt(src), want, "{src}");
            assert_eq!(fmt(want), want, "{src}");
        }
    }

    #[test]
    fn formats_top_level_tests() {
        let input = "/// Checks basic math.\ntest \"addition works\"{\nassert(2+2==4)\n}\ntest \"one line\" { assert(true) }\n";
        let formatted = format_source(input).expect("formats cleanly");
        assert_eq!(
            formatted,
            "/// Checks basic math.\ntest \"addition works\" {\n    assert(2 + 2 == 4)\n}\n\ntest \"one line\" { assert(true) }\n"
        );
        assert_eq!(format_source(&formatted).expect("idempotent"), formatted);
    }

    fn pairs_in(small: &str) {
        let comments = [
            " /* 1 */ ",
            " // 1\n",
            "\n/* 1 */\n",
            "\n// 1\n",
            "\n/* 1 */ ",
        ];
        let starts: Vec<usize> = lexer::lex(small)
            .expect("lexes")
            .iter()
            .map(|t| t.span.start)
            .collect();
        let mut tried = 0;
        for (i, &a) in starts.iter().enumerate() {
            for &b in starts[i..].iter().take(3) {
                for k in 0..25 {
                    let (one, two) = (comments[k / 5], comments[k % 5].replace('1', "2"));
                    let new = format!("{}{one}{}{two}{}", &small[..a], &small[a..b], &small[b..]);
                    match format_source(&new) {
                        Ok(out) => assert_eq!(format_once(&out).ok(), Some(out)),
                        Err(FormatError::Syntax(_)) => continue,
                        Err(FormatError::Mismatch) => panic!("changed the program:\n{new}"),
                    }
                    tried += 1;
                }
            }
        }
        assert!(tried > 3000, "{tried}");
    }
}
