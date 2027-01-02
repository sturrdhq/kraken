use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::ast::*;
use crate::span::{Diagnostic, Span};
use crate::token::{Token, TokenKind};

const MAX_DEPTH: usize = 128;
const MAX_EXPR_DEPTH: usize = 3_500;

/// Parses a slice of tokens produced by the lexer into a Kraken `Program`.
pub fn parse(tokens: &[Token]) -> Result<Program, Vec<Diagnostic>> {
    let (program, diagnostics) = parse_with_recovery(tokens);
    if diagnostics.is_empty() {
        Ok(program)
    } else {
        Err(diagnostics)
    }
}

/// Parses tokens while collecting diagnostics and returning a partial AST on syntax errors.
#[allow(dead_code)]
pub fn parse_with_recovery(tokens: &[Token]) -> (Program, Vec<Diagnostic>) {
    let mut parser = Parser::new(tokens);
    let program = parser.parse_program();
    (program, parser.diagnostics)
}

/// The name and type parameters of the struct or enum that a method is written inside.
type Owner<'a> = (&'a str, &'a [Ident]);

/// Which brackets belong together. They are found by their index in the tokens.
struct Brackets {
    /// For each token, the innermost bracket around it. A bracket isn't around itself.
    around: Vec<Option<usize>>,
    /// The closing bracket of each opening one that has one.
    closed: HashMap<usize, usize>,
}

impl Brackets {
    fn of(tokens: &[Token]) -> Self {
        let mut around = Vec::with_capacity(tokens.len());
        let mut closed = HashMap::new();
        let mut open: Vec<usize> = Vec::new();
        for (i, tok) in tokens.iter().enumerate() {
            around.push(open.last().copied());
            match tok.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => open.push(i),
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    // This also ends the brackets inside that were left open.
                    if let Some(at) = open.iter().rposition(|&o| is_pair(&tokens[o].kind, &tok.kind)) {
                        closed.insert(open[at], i);
                        open.truncate(at);
                    }
                }
                _ => {}
            }
        }
        Self { around, closed }
    }
}

fn is_pair(open: &TokenKind, close: &TokenKind) -> bool {
    matches!(
        (open, close),
        (TokenKind::LParen, TokenKind::RParen)
            | (TokenKind::LBracket, TokenKind::RBracket)
            | (TokenKind::LBrace, TokenKind::RBrace)
    )
}

/// What `parse_cond_expr` calls the value of a `when`.
const WHEN_VALUE: &str = "the value of the `when`";

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
    depth_exceeded: bool,
    /// Height (in AST nodes) of the last parsed expression, statement, or block.
    expr_height: usize,
    /// Only there after a mistake.
    brackets: Option<Brackets>,
    /// The brackets that were reported because nothing closes them.
    unclosed: HashSet<usize>,
    /// The last token where one was reported. Others that are still open there aren't reported.
    unclosed_at: Option<usize>,
    /// The `}` of blocks that ended before it, at a function.
    left_over: HashSet<usize>,
    /// What can be used of the statement that has a mistake: the variable of an `if let`.
    unfinished: Option<Stmt>,
    /// The lengths of arrays that are made of constants.
    lengths: Vec<Arc<ConstLen>>,
    /// Only there where a type parameter of an `impl` can have limits: the `Shape` in `Pair[T: Shape]`.
    impl_limits: Option<TypeLimits>,
    /// Whether this is the first line of a C function, where a parameter can be `clicked.data`.
    is_in_c: bool,
    /// The last answer of `can_go_on`: the start of the line it was for, and the answer.
    goes_on: Option<(usize, bool)>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
            depth_exceeded: false,
            expr_height: 0,
            brackets: None,
            unclosed: HashSet::new(),
            unclosed_at: None,
            left_over: HashSet::new(),
            unfinished: None,
            lengths: Vec::new(),
            impl_limits: None,
            is_in_c: false,
            goes_on: None,
            diagnostics: Vec::new(),
        }
    }

    fn enter_depth(&mut self) -> Result<(), ()> {
        if self.depth >= MAX_DEPTH {
            if !self.depth_exceeded {
                self.depth_exceeded = true;
                let span = self.peek().span;
                self.error(
                    format!("code is nested too deeply (limit is {MAX_DEPTH})"),
                    span,
                );
            }
            return Err(());
        }
        self.depth += 1;
        Ok(())
    }

    fn check_expr_height(&mut self, height: usize) -> Result<(), ()> {
        if height > MAX_EXPR_DEPTH {
            if !self.depth_exceeded {
                self.depth_exceeded = true;
                let span = self.peek().span;
                self.error_with_help(
                    format!("expression is too deeply nested (limit is {MAX_EXPR_DEPTH})"),
                    span,
                    "split this expression across multiple lines or variables",
                );
            }
            return Err(());
        }
        Ok(())
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("token stream must end with Eof"))
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("token stream must end with Eof"))
    }

    fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span
        } else {
            Span::default()
        }
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if !self.is_eof() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.peek_kind() == kind {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, label: &str) -> Result<Token, ()> {
        if self.peek_kind() == expected {
            return Ok(self.bump());
        }
        if let Some(open) = self.find_unclosed(expected) {
            self.unclosed.insert(open);
            self.report_unclosed(open, expected);
        } else {
            let tok = self.peek().clone();
            self.error(format!("expected {label}, found {}", tok.kind.describe()), tok.span);
        }
        Err(())
    }

    /// Reports that `close` is missing before the next token. If several brackets are still open
    /// there, only the innermost one is reported.
    fn report_unclosed(&mut self, open: usize, close: &TokenKind) {
        if self.unclosed_at.replace(self.pos) == Some(self.pos) {
            return;
        }
        let (tok, open) = (self.peek(), &self.tokens[open]);
        let missing = format!("expected {} before {}", close.describe(), tok.kind.describe());
        let problem = Diagnostic::error(format!("unclosed {}", open.kind.describe()), tok.span)
            .with_primary_label(missing)
            .with_label(open.span, "opened here");
        self.diagnostics.push(problem);
    }

    fn brackets(&mut self) -> &Brackets {
        let tokens = self.tokens;
        self.brackets.get_or_insert_with(|| Brackets::of(tokens))
    }

    /// The bracket that should be closed by `close` here, if it is never closed. In `f(a b)` it is
    /// closed, only later than expected, so something else is wrong there.
    fn find_unclosed(&mut self, close: &TokenKind) -> Option<usize> {
        self.brackets();
        let brackets = self.brackets.as_ref()?;
        let mut open = *brackets.around.get(self.pos)?;
        // With several open brackets, each one is found once, from the inside out.
        while let Some(i) = open
            && (self.unclosed.contains(&i) || !is_pair(&self.tokens[i].kind, close))
        {
            open = brackets.around[i];
        }
        open.filter(|i| !brackets.closed.contains_key(i))
    }

    /// True at a contextual `const` declaration starting at `at`.
    fn at_const_decl(&self, at: usize) -> bool {
        self.at_word(at, "const") && matches!(self.peek_at(at + 1).kind, TokenKind::Ident(_))
    }

    /// True at `trait Shape` or `impl Shape`. Anywhere else both words are normal names.
    fn at_trait_or_impl(&self, at: usize) -> bool {
        (self.at_word(at, "trait") || self.at_word(at, "impl"))
            && matches!(self.peek_at(at + 1).kind, TokenKind::Ident(_))
    }

    /// True at a contextual `test "name" { ... }` declaration starting at `at`.
    fn at_test_decl(&self, at: usize) -> bool {
        self.at_word(at, "test")
            && matches!(self.peek_at(at + 1).kind, TokenKind::Str(_))
            && matches!(
                self.peek_at(at + 2).kind,
                TokenKind::LBrace | TokenKind::Newline
            )
    }

    /// The word that starts a declaration here: `fn`, `struct`, `enum`, `const`, or `test`.
    fn declaration(&self) -> Option<&TokenKind> {
        let at = usize::from(matches!(self.peek_kind(), TokenKind::Pub));
        let word = &self.peek_at(at).kind;
        let is_declared = matches!(word, TokenKind::Fn | TokenKind::Struct | TokenKind::Enum)
            && matches!(self.peek_at(at + 1).kind, TokenKind::Ident(_));
        let is_const = self.at_const_decl(at)
            && matches!(self.peek_at(at + 2).kind, TokenKind::Colon | TokenKind::Eq);
        let is_test = at == 0
            && self.at_word(0, "test")
            && matches!(self.peek_at(1).kind, TokenKind::Str(_))
            && matches!(self.peek_at(2).kind, TokenKind::LBrace);
        (is_declared || is_const || is_test).then_some(word)
    }

    /// True at a declaration inside a function, if a `}` is missing before it. It reports that, and
    /// the block has to end here.
    fn at_missing_brace(&mut self) -> bool {
        if self.declaration().is_none() {
            return false;
        }
        if self.unclosed_at == Some(self.pos) {
            return true;
        }
        self.brackets();
        let brackets = self.brackets.as_ref().expect("made above");
        let outer = |&i: &usize| brackets.around[i];
        let around = std::iter::successors(brackets.around[self.pos], outer);
        let mut braces = around.filter(|&i| self.tokens[i].kind == TokenKind::LBrace).peekable();
        let Some(&inner) = braces.peek() else {
            return false;
        };
        // The `}` of an outer block can close an inner one, and then the outer one is left open.
        let is_open = |i: &usize| !brackets.closed.contains_key(i) && !self.unclosed.contains(i);
        let Some(open) = braces.find(is_open) else {
            return false;
        };
        self.unclosed.insert(open);
        self.report_unclosed(inner, &TokenKind::RBrace);
        true
    }

    /// True at a declaration after the end of the block that starts at `open`. An earlier mistake can
    /// use up the `}` of a block, so it still seems to be open.
    fn is_past(&mut self, open: usize) -> bool {
        if self.declaration().is_none() || self.diagnostics.is_empty() {
            return false;
        }
        let pos = self.pos;
        self.brackets().closed.get(&open).is_some_and(|&close| close < pos)
    }

    fn at_nested_fn(&self) -> bool {
        self.declaration() == Some(&TokenKind::Fn)
    }

    /// Reports a function inside another one, and skips it.
    fn skip_nested_fn(&mut self) {
        let public = self.parse_pub();
        let word = self.peek().span;
        let name = self.peek_at(1).clone();
        if let TokenKind::Ident(text) = name.kind {
            let help = format!("move `{text}` to the top level of the file");
            let span = public.unwrap_or(word).merge(name.span);
            self.error_with_help("functions cannot be declared inside a function", span, help);
        }
        if self.parse_fn(None, public, None).is_err() && !self.depth_exceeded {
            self.sync_stmt();
        }
    }

    /// Ends the block that starts at `open` before its `}`.
    fn end_early(&mut self, open: usize) -> Span {
        let close = self.brackets().closed.get(&open).copied();
        self.left_over.extend(close);
        self.tokens[open].span.merge(self.prev_span())
    }

    fn expect_ident(&mut self, label: &str) -> Result<Ident, ()> {
        let tok = self.peek().clone();
        if let TokenKind::Ident(name) = tok.kind {
            self.bump();
            Ok(Ident::new(name, tok.span))
        } else {
            self.error(
                format!("expected {label}, found {}", tok.kind.describe()),
                tok.span,
            );
            Err(())
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline) {
            self.bump();
        }
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon) {
            self.bump();
        }
    }

    fn error(&mut self, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(message, span));
    }

    fn error_with_help(&mut self, message: impl Into<String>, span: Span, help: impl Into<String>) {
        self.diagnostics.push(Diagnostic::error(message, span).with_help(help));
    }

    fn sync_top_level(&mut self) {
        while !self.is_eof() {
            if self.at_const_decl(0) || self.at_test_decl(0) || self.at_extern(0) || self.at_trait_or_impl(0) {
                return;
            }
            match self.peek_kind() {
                TokenKind::Struct | TokenKind::Enum | TokenKind::Fn | TokenKind::Import => return,
                // Not at a `pub` field of a struct with a mistake in it.
                TokenKind::Pub
                    if matches!(
                        self.peek_at(1).kind,
                        TokenKind::Struct | TokenKind::Enum | TokenKind::Fn
                    ) || self.at_const_decl(1)
                        || self.at_trait_or_impl(1) =>
                {
                    return;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// A line that starts with an operator that can't begin a value, such as `&&` or `+`, after the lines `stmts` of a
    /// block, which can go on: it was probably meant as the end of the last one. Says so, leaves out the line and gives
    /// true. After another line, the error stays "expected expression".
    fn ends_line_before(&mut self, stmts: &[Stmt]) -> bool {
        let only_between = matches!(
            self.peek_kind(),
            TokenKind::AmpAmp
                | TokenKind::Plus
                | TokenKind::Slash
                | TokenKind::Percent
                | TokenKind::EqEq
                | TokenKind::BangEq
                | TokenKind::Lt
                | TokenKind::Gt
                | TokenKind::LtEq
                | TokenKind::GtEq
                | TokenKind::LtLt
                | TokenKind::GtGt
                | TokenKind::Caret
                | TokenKind::Question
        );
        let before = self.pos.checked_sub(1).and_then(|at| self.tokens.get(at));
        let after_newline = before.is_some_and(|token| token.kind == TokenKind::Newline);
        if !only_between || !after_newline {
            return false;
        }
        if !self.can_go_on(stmts) {
            return false;
        }
        let Some(end) = self.tokens[..self.pos].iter().rev().find(|token| token.kind != TokenKind::Newline) else {
            return false;
        };
        let op = self.peek().clone();
        let shown = op.kind.describe();
        let found = Diagnostic::error(format!("a line can't start with {shown}"), op.span)
            .with_primary_label("so this is a line of its own")
            .with_label(Span::new(end.span.end.saturating_sub(1), end.span.end), "the line ends here")
            .with_help(format!("to go on with the line before, put the {shown} at its end"));
        // The end can be that of a line that was left out before, with an operator at its start too.
        let found = self.with_joined_lines(found, end, self.pos);
        self.diagnostics.push(found);
        self.bump();
        let mut open = self.skip_line(usize::from(op.kind == TokenKind::Question));
        // `? a` and `: b` on lines of their own: once the `?` is at the end of the line before, the `:` line is right.
        while open > 0 {
            let next = self.pos + self.tokens[self.pos..].iter().take_while(|token| token.kind == TokenKind::Newline).count();
            if self.tokens.get(next).is_none_or(|token| token.kind != TokenKind::Colon) {
                break;
            }
            self.pos = next;
            open = self.skip_line(open);
        }
        true
    }

    /// True if the last of the lines `stmts` gives a value and can go on with an operator on the next line: a `let`, an
    /// assignment, a `fail` or `return` with a value, or a line that starts with `-`, `*`, `&` or `||` after one of
    /// these, which the checker reports as the end of the line before.
    fn can_go_on(&mut self, stmts: &[Stmt]) -> bool {
        let Some((last, before)) = stmts.split_last() else {
            return false;
        };
        // Many such lines one after another would else be walked through again for each.
        if let Some((start, answer)) = self.goes_on
            && start == last.span.start
        {
            return answer;
        }
        let answer = match &last.kind {
            StmtKind::Let { .. } | StmtKind::Assign { .. } | StmtKind::Fail(_) | StmtKind::Return(Some(_)) => true,
            StmtKind::Expr { .. } => {
                let at = self.tokens.partition_point(|token| token.span.start < last.span.start);
                let starts_line = at.checked_sub(1).is_some_and(|at| self.tokens[at].kind == TokenKind::Newline);
                let first = self.tokens.get(at).filter(|token| token.span.start == last.span.start).map(|token| &token.kind);
                let is_operator = matches!(first, Some(TokenKind::Minus | TokenKind::Star | TokenKind::Amp | TokenKind::PipePipe));
                starts_line && is_operator && self.can_go_on(before)
            }
            _ => false,
        };
        self.goes_on = Some((last.span.start, answer));
        answer
    }

    /// The lines to copy for the operator `op`, the token at this place, at the start of the line after the token `end`:
    /// with the operator at the end of that line. Not after a `;`, where it would not join the lines, and not after the
    /// `}` of a block, where it would be hard to read.
    fn with_joined_lines(&self, found: Diagnostic, end: &Token, op: usize) -> Diagnostic {
        if matches!(end.kind, TokenKind::Semicolon | TokenKind::RBrace) {
            return found;
        }
        let sign = &self.tokens[op];
        let rest = match self.tokens.get(op + 1) {
            Some(next) if !matches!(next.kind, TokenKind::Newline | TokenKind::Eof) => next.span.start,
            _ => sign.span.end,
        };
        let text = sign.kind.describe();
        found
            .with_change(Span::new(end.span.end, end.span.end), format!(" {}", text.trim_matches('`')))
            .with_change(Span::new(sign.span.start, rest), String::new())
    }

    /// Skips the rest of a line that is left out, with what is in brackets, also over more lines, up to the end of the
    /// line or to a closing bracket that it didn't open. If its brackets don't match, or the file ends in them, it ends
    /// at the end of its first line. Gives how many `?` of a choice are still without their `:` after it, with `open` of
    /// them before it.
    fn skip_line(&mut self, open: usize) -> usize {
        let (mut brackets, mut questions, mut first_end) = (Vec::new(), open, None);
        while !self.is_eof() {
            if brackets.is_empty() && self.at_missing_brace() {
                break;
            }
            let kind = self.peek_kind();
            let opens = match kind {
                TokenKind::LParen => Some(b')'),
                TokenKind::LBracket => Some(b']'),
                TokenKind::LBrace => Some(b'}'),
                _ => None,
            };
            let closes = match kind {
                TokenKind::RParen => Some(b')'),
                TokenKind::RBracket => Some(b']'),
                TokenKind::RBrace => Some(b'}'),
                _ => None,
            };
            if brackets.is_empty() {
                if closes.is_some() || matches!(kind, TokenKind::Newline | TokenKind::Semicolon) {
                    break;
                }
                match kind {
                    TokenKind::Question => questions += 1,
                    TokenKind::Colon => questions = questions.saturating_sub(1),
                    _ => {}
                }
            } else if closes.is_some() && brackets.last().copied() != closes {
                break;
            } else if closes.is_some() {
                brackets.pop();
            } else if *kind == TokenKind::Newline && first_end.is_none() {
                first_end = Some(self.pos);
            }
            brackets.extend(opens);
            self.bump();
        }
        if let Some(at) = first_end.filter(|_| !brackets.is_empty()) {
            self.pos = at;
        }
        questions
    }

    fn sync_stmt(&mut self) {
        while !self.is_eof() && !self.at_missing_brace() {
            match self.peek_kind() {
                TokenKind::LBrace => {
                    self.skip_balanced_braces();
                    self.skip_separators();
                    return;
                }
                TokenKind::Newline | TokenKind::Semicolon => {
                    self.skip_separators();
                    return;
                }
                TokenKind::RBrace => return,
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn skip_balanced_braces(&mut self) {
        let mut depth = 0usize;
        while !self.is_eof() {
            match self.peek_kind() {
                TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RBrace => {
                    self.bump();
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return;
                    }
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Top-level items
    // -------------------------------------------------------------------------

    fn parse_program(&mut self) -> Program {
        let mut imports = Vec::new();
        let mut items = Vec::new();
        self.skip_separators();

        while !self.is_eof() && !self.depth_exceeded {
            if self.left_over.contains(&self.pos) {
                self.bump();
                self.skip_separators();
                continue;
            }
            let before = self.pos;
            let item = if matches!(self.peek_kind(), TokenKind::Import) {
                if let Some(first) = items.first() {
                    let message = "`import` must come before any declarations";
                    let problem = Diagnostic::error(message, self.peek().span);
                    self.diagnostics.push(problem.with_label(item_head(first), "first declaration here"));
                }
                self.parse_import().map(|import| imports.push(import))
            } else {
                self.parse_item().map(|item| items.push(item))
            };
            match item {
                Ok(()) => {}
                Err(()) => {
                    if self.depth_exceeded {
                        break;
                    }
                    if self.pos == before && !self.is_eof() {
                        self.bump();
                    }
                    self.sync_top_level();
                }
            }
            self.skip_separators();
        }

        Program {
            imports,
            items,
            lengths: std::mem::take(&mut self.lengths),
            file_starts: vec![0],
            renamed: Default::default(),
            text_goes_to: Default::default(),
            left_out: Default::default(),
        }
    }

    /// Parses one `import`. `from` is only special after the names.
    fn parse_import(&mut self) -> Result<Import, ()> {
        let start = self.expect(&TokenKind::Import, "`import`")?.span;
        if matches!(self.peek_kind(), TokenKind::Str(_)) {
            let path = self.parse_import_path()?;
            let alias = self.parse_alias()?;
            let end = alias.as_ref().map_or(path.span, |a| a.span);
            return Ok(Import {
                path,
                kind: ImportKind::Module { alias },
                span: start.merge(end),
            });
        }
        let mut names = Vec::new();
        let braces = self.eat(&TokenKind::LBrace);
        if braces {
            self.skip_newlines();
            while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
                names.push(self.parse_import_name()?);
                self.skip_newlines();
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_newlines();
            }
            let end = self.expect(&TokenKind::RBrace, "`,` or `}`")?.span;
            if names.is_empty() {
                self.error("empty import list", start.merge(end));
            }
        } else {
            names.push(self.parse_import_name()?);
            if !self.at_word(0, "from") {
                let first = names[0].name.clone();
                let name = &first.name;
                let (message, help) = match self.peek_kind() {
                    TokenKind::Comma => (
                        "multiple imports must be wrapped in `{ }`",
                        "wrap the names in braces, such as `import { Client, Headers } from \"http\"`".to_string(),
                    ),
                    TokenKind::Slash => {
                        ("module path must be in quotes", format!("write `import \"{name}/...\"`"))
                    }
                    _ => (
                        "expected a quoted module path after `import`",
                        format!("write `import \"{name}\"` for a module, or `import {name} from \"module\"` for one item"),
                    ),
                };
                self.error_with_help(message, first.span, help);
                return Err(());
            }
        }
        if !self.at_word(0, "from") {
            let tok = self.peek().clone();
            let found = tok.kind.describe();
            self.error(format!("expected `from` and a module, found {found}"), tok.span);
            return Err(());
        }
        self.bump();
        let path = self.parse_import_path()?;
        Ok(Import {
            span: start.merge(path.span),
            path,
            kind: ImportKind::Names { names, braces },
        })
    }

    fn parse_import_name(&mut self) -> Result<ImportName, ()> {
        let name = self.expect_ident("struct, enum, or function name")?;
        let alias = self.parse_alias()?;
        Ok(ImportName { name, alias })
    }

    /// Parses an optional `as web`.
    fn parse_alias(&mut self) -> Result<Option<Ident>, ()> {
        if !self.eat(&TokenKind::As) {
            return Ok(None);
        }
        Ok(Some(self.expect_ident("a name after `as`")?))
    }

    fn parse_import_path(&mut self) -> Result<Ident, ()> {
        let tok = self.peek().clone();
        if let TokenKind::Str(path) = tok.kind {
            self.bump();
            return Ok(Ident::new(path, tok.span));
        }
        if let TokenKind::Ident(name) = &tok.kind {
            self.error_with_help("module path must be in quotes", tok.span, format!("write `\"{name}\"`"));
        } else {
            self.error(format!("expected a quoted module path, found {}", tok.kind.describe()), tok.span);
        }
        Err(())
    }

    /// Parses an optional `pub`.
    fn parse_pub(&mut self) -> Option<Span> {
        matches!(self.peek_kind(), TokenKind::Pub).then(|| self.bump().span)
    }

    /// True at the `auto` of `auto fn close(self)`. Anywhere else it is a normal name.
    fn at_auto(&self) -> bool {
        self.at_word(0, "auto") && matches!(self.peek_at(1).kind, TokenKind::Fn | TokenKind::Pub)
    }

    /// Parses the `auto` of a method. `allowed` is false where there can't be one, and `around` is
    /// what to show then.
    fn parse_auto(&mut self, allowed: bool, around: Option<Span>) -> Option<Span> {
        if !self.at_auto() {
            return None;
        }
        let auto = self.bump().span;
        if matches!(self.peek_kind(), TokenKind::Pub) {
            let public = self.bump().span;
            self.error("`pub` goes before `auto`", public);
        } else if !allowed {
            let mut problem = Diagnostic::error("only a struct can have an `auto fn close(self)`", auto);
            if let Some(around) = around {
                problem = problem.with_label(around, "enum defined here");
            }
            self.diagnostics.push(problem);
        } else if !self.at_word(1, "close") {
            self.error("only `close` can be declared `auto`", auto);
        }
        Some(auto)
    }

    fn parse_item(&mut self) -> Result<Item, ()> {
        let public = self.parse_pub();
        match self.peek_kind() {
            TokenKind::Struct => Ok(Item::Struct(self.parse_struct(public)?)),
            TokenKind::Enum => Ok(Item::Enum(self.parse_enum(public)?)),
            TokenKind::Fn => Ok(Item::Fn(self.parse_fn(None, public, None)?)),
            _ if self.at_const_decl(0) || (public.is_some() && self.at_word(0, "const")) => {
                Ok(Item::Const(self.parse_const(public)?))
            }
            _ if self.at_word(0, "test") => {
                if let Some(pub_span) = public {
                    self.error("tests cannot be declared `pub`", pub_span);
                }
                Ok(Item::Test(self.parse_test()?))
            }
            _ if self.at_trait_or_impl(0) && self.at_word(0, "trait") => Ok(Item::Trait(self.parse_trait(public)?)),
            _ if self.at_trait_or_impl(0) => {
                if let Some(public) = public {
                    let help = "remove `pub`: it can be used wherever its trait and its type can";
                    self.error_with_help("an `impl` can't be `pub`", public, help);
                }
                Ok(Item::Impl(self.parse_impl()?))
            }
            _ if self.at_extern(0) => {
                if let Some(public) = public {
                    let help = "write `pub` inside of it, in front of each thing that other modules can use";
                    self.error_with_help("a block of C can't be `pub`", public, help);
                }
                Ok(Item::Extern(self.parse_extern()?))
            }
            _ if public.is_none() && self.at_auto() => {
                self.parse_auto(false, None);
                Ok(Item::Fn(self.parse_fn(None, public, None)?))
            }
            _ if public.is_some() => {
                let tok = self.peek().clone();
                let found = tok.kind.describe();
                self.error(
                    format!("`pub` goes before a `struct`, `enum`, `fn`, `const`, field, or method, found {found}"),
                    tok.span,
                );
                Err(())
            }
            _ => {
                let tok = self.peek().clone();
                self.error(
                    format!(
                        "expected top-level declaration (`struct`, `enum`, `trait`, `impl`, `fn`, or `const`), found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                Err(())
            }
        }
    }

    /// True at `extern "C"`. Anywhere else `extern` is a normal name.
    fn at_extern(&self, at: usize) -> bool {
        self.at_word(at, "extern")
            && matches!(self.peek_at(at + 1).kind, TokenKind::Str(_) | TokenKind::LBrace | TokenKind::Fn)
    }

    /// Parses `extern "C" from "sqlite3.h" { ... }`.
    fn parse_extern(&mut self) -> Result<ExternDecl, ()> {
        const EXAMPLE: &str = "write `extern \"C\" from \"stdio.h\" { ... }`";
        let start = self.bump().span;
        match self.peek().clone() {
            Token { kind: TokenKind::Str(language), span } => {
                self.bump();
                if language != "C" {
                    self.error_with_help("only functions of C can be declared here", span, EXAMPLE);
                }
            }
            other => {
                self.error_with_help("`extern` needs the language \"C\"", other.span, EXAMPLE);
                if other.kind == TokenKind::Fn {
                    let _ = self.parse_signature(None, None, None);
                }
                return Err(());
            }
        }
        let has_header = self.at_word(0, "from");
        if has_header {
            self.bump();
        }
        let header = match self.peek().clone() {
            other if !has_header => {
                let help = format!("{EXAMPLE}, so that the types can be checked");
                self.error_with_help("the C header is missing", other.span, help);
                Ident::new("", other.span)
            }
            Token { kind: TokenKind::Str(header), span } => {
                self.bump();
                let is_odd = |c: char| c.is_control() || matches!(c, '"' | '\\' | '<' | '>');
                if header.is_empty() || header.starts_with('/') || header.contains(is_odd) {
                    let help = "write only its name, such as `\"sqlite3.h\"`, and add its folder to `include` in `[c]` inside `kraken.toml`";
                    self.error_with_help("this can't be the name of a C header", span, help);
                }
                Ident::new(header, span)
            }
            other => {
                let message = format!("expected the name of a C header in quotes, found {}", other.kind.describe());
                self.error_with_help(message, other.span, EXAMPLE);
                return Err(());
            }
        };
        self.skip_newlines();
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();
        let mut items = Vec::new();
        if self.parse_c_items(&mut items).is_err() {
            // The rest of the block isn't Kraken code.
            while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
                self.bump();
            }
            self.eat(&TokenKind::RBrace);
            return Err(());
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(ExternDecl { header, items, span: start.merge(end) })
    }

    fn parse_c_items(&mut self, items: &mut Vec<Item>) -> Result<(), ()> {
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let public = self.parse_pub();
            items.push(match self.peek_kind() {
                TokenKind::Struct => Item::Struct(self.parse_c_struct(public)?),
                TokenKind::Fn => Item::Fn(self.parse_c_fn(public)?),
                TokenKind::Ident(word) if word == "const" => Item::Const(self.parse_c_const(public)?),
                TokenKind::Ident(word) if word == "union" => Item::Struct(self.parse_c_struct(public)?),
                other => {
                    let message = format!("expected `fn`, `struct`, `union` or `const`, found {}", other.describe());
                    let place = self.peek().span;
                    self.error(message, place);
                    return Err(());
                }
            });
            if !matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace) {
                let next = self.peek().clone();
                self.error(format!("expected newline or `}}`, found {}", next.kind.describe()), next.span);
                return Err(());
            }
            self.skip_separators();
        }
        Ok(())
    }

    /// Parses `const SDL_INIT_VIDEO: u32`.
    fn parse_c_const(&mut self, public: Option<Span>) -> Result<ConstDecl, ()> {
        let word = self.bump().span;
        let start = public.unwrap_or(word);
        let name = self.expect_ident("constant name")?;
        if !matches!(self.peek_kind(), TokenKind::Colon) {
            let help = format!("write `const {}: i32`, with the type that fits", name.name);
            self.error_with_help("a constant of C needs a type", name.span, help);
            return Err(());
        }
        self.bump();
        let ty = self.parse_type()?;
        if matches!(self.peek_kind(), TokenKind::Eq) {
            let place = self.peek().span;
            let help = "leave out the value, or write the constant outside of the `extern` block";
            self.error_with_help("the value of a constant of C comes from the header", place, help);
            return Err(());
        }
        Ok(ConstDecl { is_pub: public.is_some(), name, span: start.merge(ty.span), ty: Some(ty), value: None })
    }

    /// Parses `struct sqlite3`, or `struct SDL_FPoint { x: f32, y: f32 }`, which can also be a `union` and end with `..`.
    fn parse_c_struct(&mut self, public: Option<Span>) -> Result<StructDecl, ()> {
        let word = self.bump();
        let start = public.unwrap_or(word.span);
        let mut c = CStruct { is_union: word.kind != TokenKind::Struct, ..CStruct::default() };
        let name = self.expect_ident(if c.is_union { "union name" } else { "struct name" })?;
        let (type_params, _) = self.parse_type_params(None)?;
        if let Some(first) = type_params.first() {
            self.error("a struct of C has no type parameters", first.span);
        }
        let mut fields = Vec::new();
        let mut end = name.span;
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            self.bump();
            c.has_fields = true;
            self.parse_c_fields(&mut fields, &mut c)?;
            end = self.expect(&TokenKind::RBrace, "`}`")?.span;
            if fields.is_empty() && c.more.is_none() {
                let word = if c.is_union { "union" } else { "struct" };
                let help = format!("write only `{word} {}` if the program doesn't need its fields", name.name);
                let message = format!("a {word} of C needs a field between `{{` and `}}`");
                self.error_with_help(message, start.merge(end), help);
            }
        }
        Ok(StructDecl {
            is_pub: public.is_some(),
            span: start.merge(end),
            name,
            type_params: Vec::new(),
            type_limits: Vec::new(),
            fields,
            methods: Vec::new(),
            c: Some(c),
        })
    }

    fn parse_c_fields(&mut self, fields: &mut Vec<Field>, c: &mut CStruct) -> Result<(), ()> {
        let mut is_said = false;
        self.skip_separators();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            // C can use words such as `pub` and `fn` as names.
            let is_name = |parser: &Self| parser.peek_at(1).kind == TokenKind::Colon;
            if !is_name(self) && let Some(public) = self.parse_pub() {
                let help = "leave it out, because everything that can use the struct can use all fields";
                self.error_with_help("a field of a C struct can't be `pub`", public, help);
            }
            if let Some(more) = c.more.filter(|_| !is_said) {
                self.error("`..` comes after the last field", more);
                is_said = true;
            }
            match self.peek_kind() {
                TokenKind::DotDot => c.more = Some(self.bump().span),
                TokenKind::Fn if !is_name(self) => {
                    let place = self.peek().span;
                    let help = "write a function outside of the `extern` block that takes the struct";
                    self.error_with_help("a struct of C has no functions", place, help);
                    while !matches!(
                        self.peek_kind(),
                        TokenKind::LBrace | TokenKind::RBrace | TokenKind::Newline | TokenKind::Eof
                    ) {
                        self.bump();
                    }
                    if *self.peek_kind() == TokenKind::LBrace {
                        self.skip_balanced_braces();
                    }
                }
                _ => {
                    let name = self.expect_c_name("field name")?;
                    self.expect(&TokenKind::Colon, "`:`")?;
                    let ty = self.parse_type()?;
                    if let Some(value) = self.parse_default()? {
                        let help = "C doesn't know them. Where the struct is made, `..` at the end gives 0 to all other fields";
                        self.error_with_help("a struct of C has no default values", value.span, help);
                    }
                    fields.push(Field { is_pub: false, span: name.span.merge(ty.span), name, ty, default: None });
                }
            }
            if matches!(self.peek_kind(), TokenKind::Comma | TokenKind::Newline | TokenKind::Semicolon) {
                self.eat(&TokenKind::Comma);
                self.skip_separators();
            } else if !matches!(self.peek_kind(), TokenKind::RBrace) {
                let next = self.peek().clone();
                self.error(format!("expected newline, `,`, or `}}` after field, found {}", next.kind.describe()), next.span);
                return Err(());
            }
        }
        Ok(())
    }

    /// A name that C has chosen. It can be a word that Kraken uses itself, such as `in`.
    fn expect_c_name(&mut self, label: &str) -> Result<Ident, ()> {
        // Nearly always. `word` writes the token as text to find out, and that takes long.
        if matches!(self.peek_kind(), TokenKind::Ident(_)) {
            return self.expect_ident(label);
        }
        match self.peek_kind().word() {
            Some(word) => Ok(Ident::new(word, self.bump().span)),
            None => self.expect_ident(label),
        }
    }

    /// Parses `fn sqlite3_open(path: *u8, db: *mut (*mut sqlite3?)) -> i32`.
    fn parse_c_fn(&mut self, public: Option<Span>) -> Result<FnDecl, ()> {
        let params = self.tokens[self.pos..].iter().take_while(|token| {
            !matches!(token.kind, TokenKind::RParen | TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof)
        });
        if let Some(dots) = params.into_iter().find(|token| token.kind == TokenKind::DotDot).map(|token| token.span) {
            let help = "write a small C function with fixed parameters that calls it";
            self.error_with_help("a C function with `...` can't be called yet", dots, help);
            return Err(());
        }
        self.is_in_c = true;
        let f = self.parse_signature(None, public, None);
        self.is_in_c = false;
        let mut f = f?;
        parts_of_functions(&mut f.params);
        for (what, place) in [
            ("no type parameters", f.type_params.first().map(|param| param.span)),
            ("no `from`", f.return_from.first().map(|from| from.span)),
            ("no `from`", f.params.iter().find_map(|param| Some(param.from.first()?.span))),
            ("no `fails`", f.error_type.as_ref().map(|error| error.span)),
        ] {
            if let Some(place) = place {
                self.error(format!("a function of C has {what}"), place);
            }
        }
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            let place = self.peek().span;
            self.error("a function of C has no body here", place);
            return Err(());
        }
        (f.error_type, f.is_c) = (None, true);
        Ok(f)
    }

    fn parse_const(&mut self, public: Option<Span>) -> Result<ConstDecl, ()> {
        let word = self.bump().span;
        let start = public.unwrap_or(word);
        let name = self.expect_ident("constant name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "`=`")?;
        self.skip_newlines();
        let value = self.parse_expr()?;
        let h = self.expr_height + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = start.merge(value.span);
        Ok(ConstDecl {
            is_pub: public.is_some(),
            name,
            ty,
            value: Some(value),
            span,
        })
    }

    fn parse_test(&mut self) -> Result<TestDecl, ()> {
        let start = self.bump().span;
        let tok = self.peek().clone();
        let name = match tok.kind {
            TokenKind::Str(text) => {
                self.bump();
                Ident::new(text, tok.span)
            }
            TokenKind::FStart => {
                self.error(
                    "test name must be a plain string literal, not formatted text",
                    tok.span,
                );
                return Err(());
            }
            _ => {
                self.error(
                    format!(
                        "expected a test name string literal, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                return Err(());
            }
        };
        self.skip_newlines();
        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(TestDecl { name, body, span })
    }

    fn parse_struct(&mut self, public: Option<Span>) -> Result<StructDecl, ()> {
        let word = self.expect(&TokenKind::Struct, "`struct`")?.span;
        let start = public.unwrap_or(word);
        let name = self.expect_ident("struct name")?;
        let (type_params, type_limits) = self.parse_type_params(None)?;
        self.skip_newlines();
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();

        let mut fields = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let public = self.parse_pub();
            let auto = self.parse_auto(true, None);
            if matches!(self.peek_kind(), TokenKind::Fn) {
                self.parse_method((&name.name, &type_params), public, auto, &mut methods)?;
                continue;
            }
            if self.reject_impl("struct", &name) {
                continue;
            }
            self.reject_after_methods("fields", &methods);
            let field_name = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            let ty = self.parse_type()?;
            let span = public.unwrap_or(field_name.span).merge(ty.span);
            let default = self.parse_default()?;
            fields.push(Field {
                is_pub: public.is_some(),
                name: field_name,
                ty,
                default,
                span,
            });

            if self.eat(&TokenKind::Comma)
                || matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon)
            {
                self.skip_separators();
            } else if !matches!(self.peek_kind(), TokenKind::RBrace) {
                let tok = self.peek().clone();
                self.error(
                    format!(
                        "expected newline, `,`, or `}}` after field, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                return Err(());
            }
        }

        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(StructDecl {
            is_pub: public.is_some(),
            name,
            type_params,
            type_limits,
            fields,
            methods,
            c: None,
            span: start.merge(end),
        })
    }

    /// Parses `trait Shape { fn area(&self) -> float }`.
    fn parse_trait(&mut self, public: Option<Span>) -> Result<TraitDecl, ()> {
        let word = self.bump().span;
        let name = self.expect_ident("trait name")?;
        // Only the library can have some, which the checker knows.
        let (type_params, limits) = self.parse_type_params(None)?;
        if let Some((_, limit)) = limits.first() {
            self.error("a type parameter of a trait can't have a limit", limit.span);
        }
        let mut functions = Vec::new();
        let end = self.parse_only_functions("a trait", &mut functions, |parser| {
            let mut f = parser.parse_signature(Some((SELF, &[])), None, None)?;
            if matches!(parser.peek_kind(), TokenKind::LBrace) {
                f.body = parser.parse_block()?;
                f.span = f.span.merge(f.body.span);
            }
            Ok(f)
        })?;
        let span = public.unwrap_or(word).merge(end);
        Ok(TraitDecl {
            is_pub: public.is_some(),
            name,
            type_params,
            functions,
            seen_in: None,
            span,
        })
    }

    /// Parses `impl Shape for Circle { ... }`.
    fn parse_impl(&mut self) -> Result<ImplDecl, ()> {
        let word = self.bump().span;
        let of_trait = self.parse_type()?;
        if !self.eat(&TokenKind::For) {
            let tok = self.peek().clone();
            let message = format!("expected `for` and a type, found {}", tok.kind.describe());
            self.error_with_help(message, tok.span, "write `impl Shape for Circle { ... }`");
            return Err(());
        }
        self.impl_limits = Some(Vec::new());
        let ty = self.parse_type();
        let type_limits = self.impl_limits.take().unwrap_or_default();
        let ty = ty?;
        let mut type_params: Vec<Ident> = Vec::new();
        let written = if let TypeKind::Qualified { item, .. } = &ty.kind { item } else { &ty };
        if let TypeKind::Generic { args, .. } = &written.kind {
            for arg in args {
                match &arg.kind {
                    TypeKind::Named(name) => {
                        if let Some(first) = type_params.iter().find(|p| p.name == *name) {
                            let problem = Diagnostic::error(format!("there are two type parameters called `{name}`"), arg.span);
                            self.diagnostics.push(problem.with_label(first.span, "first declared here"));
                        }
                        type_params.push(Ident::new(name.clone(), arg.span));
                    }
                    _ => {
                        let help = "write a name for each type parameter, such as `Pair[T]`";
                        self.error_with_help("an `impl` is for every version of a generic type", arg.span, help);
                        return Err(());
                    }
                }
            }
        }
        let owner = ty.item_name().unwrap_or_default().to_string();
        let mut functions = Vec::new();
        let start = self.pos;
        let end = self.parse_only_functions("an `impl`", &mut functions, |parser| {
            parser.parse_fn(Some((&owner, &type_params)), None, None)
        })?;
        let span = word.merge(end);
        let is_self = |token: &Token| matches!(&token.kind, TokenKind::Ident(name) if name == SELF);
        let has_self_type = self.tokens[start..self.pos].iter().any(is_self);
        let module = String::new();
        let mut found = ImplDecl {
            of_trait,
            ty,
            type_params,
            type_limits,
            functions,
            has_self_type,
            module,
            span,
        };
        found.set_self_type();
        Ok(found)
    }

    /// Parses the block of a trait or an `impl`, in which there are only functions. Returns its `}`.
    fn parse_only_functions(
        &mut self,
        place: &str,
        functions: &mut Vec<FnDecl>,
        parse: impl Fn(&mut Self) -> Result<FnDecl, ()>,
    ) -> Result<Span, ()> {
        self.skip_newlines();
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            if let Some(public) = self.parse_pub() {
                let help = "remove `pub`: they are as public as the trait";
                self.error_with_help(format!("a function in {place} can't be `pub`"), public, help);
            }
            self.parse_auto(false, None);
            if !matches!(self.peek_kind(), TokenKind::Fn) {
                let tok = self.peek().clone();
                let message = format!("{place} only holds functions, found {}", tok.kind.describe());
                self.error(message, tok.span);
                self.sync_method();
                if matches!(self.peek_kind(), TokenKind::Struct | TokenKind::Enum) {
                    return Err(());
                }
                continue;
            }
            match parse(self) {
                Ok(f) => functions.push(f),
                Err(()) if self.depth_exceeded => return Err(()),
                Err(()) => self.sync_method(),
            }
            self.skip_separators();
        }
        Ok(self.expect(&TokenKind::RBrace, "`}`")?.span)
    }

    /// Parses one function inside a `struct` or `enum`.
    ///
    /// A mistake inside it skips to the next method or the closing `}`, so the rest of the type is
    /// still read.
    fn parse_method(
        &mut self,
        owner: Owner<'_>,
        public: Option<Span>,
        auto: Option<Span>,
        methods: &mut Vec<FnDecl>,
    ) -> Result<(), ()> {
        match self.parse_fn(Some(owner), public, auto) {
            Ok(method) => methods.push(method),
            Err(()) if self.depth_exceeded => return Err(()),
            Err(()) => self.sync_method(),
        }
        self.skip_separators();
        Ok(())
    }

    fn sync_method(&mut self) {
        while !self.is_eof() && !self.at_auto() {
            match self.peek_kind() {
                TokenKind::Fn
                | TokenKind::Pub
                | TokenKind::RBrace
                | TokenKind::Struct
                | TokenKind::Enum => return,
                TokenKind::LBrace => self.skip_balanced_braces(),
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Reports an `impl Shape { ... }` that is written inside of its type, and skips it.
    fn reject_impl(&mut self, what: &str, name: &Ident) -> bool {
        if !(self.at_word(0, "impl") && matches!(self.peek_at(1).kind, TokenKind::Ident(_))) {
            return false;
        }
        let word = self.bump().span;
        let of_trait = self.peek().kind.describe().replace('`', "");
        let help = format!("write `impl {of_trait} for {} {{ ... }}` after it", name.name);
        self.error_with_help(format!("an `impl` goes outside of the {what}"), word, help);
        while !matches!(
            self.peek_kind(),
            TokenKind::LBrace | TokenKind::RBrace | TokenKind::Newline | TokenKind::Eof
        ) {
            self.bump();
        }
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            self.skip_balanced_braces();
        }
        self.skip_separators();
        true
    }

    /// Fields and variants go first, so every type reads the same way: its data, then its methods.
    fn reject_after_methods(&mut self, what: &str, methods: &[FnDecl]) {
        if let Some(first) = methods.first()
            && matches!(self.peek_kind(), TokenKind::Ident(_))
        {
            let problem = Diagnostic::error(format!("{what} must come before methods"), self.peek().span);
            self.diagnostics.push(problem.with_label(head(first.span, &first.name), "first method here"));
        }
    }

    fn parse_enum(&mut self, public: Option<Span>) -> Result<EnumDecl, ()> {
        let first = self.pos;
        let word = self.expect(&TokenKind::Enum, "`enum`")?.span;
        let start = public.unwrap_or(word);
        let name = self.expect_ident("enum name")?;
        let (type_params, type_limits) = self.parse_type_params(None)?;
        self.skip_newlines();
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();

        let mut variants = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let public = self.parse_pub();
            let is_on_line = !self.tokens[first..self.pos].iter().any(|t| t.kind == TokenKind::Newline);
            self.parse_auto(false, (!is_on_line).then_some(word.merge(name.span)));
            if matches!(self.peek_kind(), TokenKind::Fn) {
                self.parse_method((&name.name, &type_params), public, None, &mut methods)?;
                continue;
            }
            if self.reject_impl("enum", &name) {
                continue;
            }
            if let Some(span) = public {
                let problem = Diagnostic::error("enum variants cannot be marked `pub`", span);
                self.diagnostics.push(problem.with_note("variants always share the visibility of their enum"));
            }
            self.reject_after_methods("variants", &methods);
            let var_name = self.expect_ident("variant name")?;
            let mut fields = Vec::new();
            let mut end = var_name.span;

            if self.eat(&TokenKind::LParen) {
                while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                    let field = if matches!(self.peek_kind(), TokenKind::Ident(_))
                        && matches!(self.peek_at(1).kind, TokenKind::Colon)
                    {
                        let fname = self.expect_ident("variant field name")?;
                        self.expect(&TokenKind::Colon, "`:`")?;
                        let ty = self.parse_type()?;
                        let span = fname.span.merge(ty.span);
                        VariantField {
                            name: Some(fname),
                            ty,
                            span,
                        }
                    } else {
                        let ty = self.parse_type()?;
                        let span = ty.span;
                        VariantField {
                            name: None,
                            ty,
                            span,
                        }
                    };
                    let sign = self.peek().span;
                    if let Some(value) = self.parse_default()? {
                        let problem = Diagnostic::error("a value of a variant can't have a default value", sign.merge(value.span));
                        self.diagnostics.push(problem.with_help("only the parameters of a function and the fields of a struct can have one"));
                    }
                    fields.push(field);

                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                end = self.expect(&TokenKind::RParen, "`,` or `)`")?.span;
            }

            variants.push(EnumVariant {
                name: var_name.clone(),
                fields,
                span: var_name.span.merge(end),
            });

            if self.eat(&TokenKind::Comma)
                || matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon)
            {
                self.skip_separators();
            } else if !matches!(self.peek_kind(), TokenKind::RBrace) {
                let tok = self.peek().clone();
                self.error(
                    format!(
                        "expected newline, `,`, or `}}` after enum variant, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                return Err(());
            }
        }

        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(EnumDecl {
            is_pub: public.is_some(),
            name,
            type_params,
            type_limits,
            variants,
            methods,
            span: start.merge(end),
        })
    }

    /// Parses a function. `owner` is the struct or enum it is written inside, if any.
    fn parse_fn(
        &mut self,
        owner: Option<Owner<'_>>,
        public: Option<Span>,
        auto: Option<Span>,
    ) -> Result<FnDecl, ()> {
        let mut f = self.parse_signature(owner, public, auto)?;
        self.skip_newlines();
        f.body = self.parse_block()?;
        f.span = f.span.merge(f.body.span);
        Ok(f)
    }

    /// Parses a function up to its body.
    fn parse_signature(
        &mut self,
        owner: Option<Owner<'_>>,
        public: Option<Span>,
        auto: Option<Span>,
    ) -> Result<FnDecl, ()> {
        let word = self.expect(&TokenKind::Fn, "`fn`")?.span;
        let start = public.or(auto).unwrap_or(word);

        let name = self.expect_ident("function name")?;
        let mut type_defaults = Vec::new();
        let (type_params, type_limits) = self.parse_type_params(Some(&mut type_defaults))?;
        self.expect(&TokenKind::LParen, "`(`")?;

        let mut params = Vec::new();
        let mut has_self = false;
        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
            if self.at_self_param() {
                let param = self.parse_self_param(owner)?;
                if owner.is_none() {
                    self.error(
                        "`self` can only be used in a method inside a `struct` or `enum`",
                        param.name.span,
                    );
                } else if !params.is_empty() {
                    self.error("`self` must be the first parameter", param.name.span);
                } else {
                    has_self = true;
                }
                params.push(param);
            } else {
                let pname = self.expect_ident("parameter name")?;
                if self.is_in_c && self.eat(&TokenKind::Dot) {
                    params.push(c_part(pname, self.expect_ident("`data`")?));
                    if self.eat(&TokenKind::Comma) {
                        continue;
                    }
                    break;
                }
                self.expect(&TokenKind::Colon, "`:`")?;
                let ty = self.parse_type()?;
                let from = self.parse_from(Self::at_param_name)?;
                let end = from.last().map_or(ty.span, |f| f.span);
                if pname.name == "self" {
                    self.error_with_help(
                        "`self` does not take a type annotation",
                        pname.span,
                        "write `self`, `&self`, or `&mut self`",
                    );
                }
                let mut default = self.parse_default()?;
                if self.is_in_c && let Some(value) = default.take() {
                    let help = "write a function around it that has them";
                    self.error_with_help("a function of C has no default values", value.span, help);
                }
                params.push(Param {
                    span: pname.span.merge(end),
                    name: pname,
                    ty,
                    from,
                    default,
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let mut end = self.expect(&TokenKind::RParen, "`,` or `)`")?.span;

        let (mut return_type, mut return_from) = (None, Vec::new());
        if self.eat(&TokenKind::Arrow) {
            let ty = self.parse_type()?;
            end = ty.span;
            return_type = Some(ty);
            return_from = self.parse_from(|_| true)?;
        }

        let (mut error_type, mut error_from) = (None, Vec::new());
        if self.eat(&TokenKind::Fails) {
            error_type = Some(self.parse_type()?);
            error_from = self.parse_from(|_| true)?;
        }

        Ok(FnDecl {
            is_pub: public.is_some(),
            is_auto: auto.is_some(),
            name,
            type_params,
            type_limits,
            type_defaults,
            owner: owner.map(|(name, _)| name.to_string()),
            has_self,
            params,
            return_type,
            return_from,
            error_type,
            error_from,
            body: Block { stmts: Vec::new(), span: Span::new(end.end, end.end) },
            is_c: false,
            span: start.merge(end),
        })
    }

    /// Parses the optional `[T, U: Shape]` after the name of a struct, enum or function.
    /// Only a function can have `defaults`: the `Json` in `[T = Json]`.
    fn parse_type_params(
        &mut self,
        mut defaults: Option<&mut Vec<(usize, TypeExpr)>>,
    ) -> Result<(Vec<Ident>, TypeLimits), ()> {
        let (mut params, mut limits): (Vec<Ident>, TypeLimits) = (Vec::new(), Vec::new());
        if !matches!(self.peek_kind(), TokenKind::LBracket) {
            return Ok((params, limits));
        }
        let start = self.bump().span;
        while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
            let param = self.expect_ident("type parameter name, such as `T`")?;
            if let Some(first) = params.iter().find(|p| p.name == param.name) {
                let problem = Diagnostic::error(format!("there are two type parameters called `{}`", param.name), param.span);
                self.diagnostics.push(problem.with_label(first.span, "first declared here"));
            } else {
                params.push(param);
            }
            self.parse_limits(params.len() - 1, &mut limits)?;
            if matches!(self.peek_kind(), TokenKind::Eq) {
                let sign = self.bump().span;
                let ty = self.parse_type()?;
                match &mut defaults {
                    Some(defaults) => defaults.push((params.len() - 1, ty)),
                    None => self.error_with_help(
                        "only a type parameter of a function can have a default",
                        sign.merge(ty.span),
                        "leave it out, and write the type where the struct or enum is used",
                    ),
                }
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(&TokenKind::RBracket, "`,` or `]`")?.span;
        if params.is_empty() {
            self.error("empty type parameter list", start.merge(end));
        }
        Ok((params, limits))
    }

    /// Parses `: Shape + Debug` after the type parameter at the place `param`, or nothing.
    fn parse_limits(&mut self, param: usize, limits: &mut TypeLimits) -> Result<(), ()> {
        if !self.eat(&TokenKind::Colon) {
            return Ok(());
        }
        limits.push((param, self.parse_type()?));
        while self.eat(&TokenKind::Plus) {
            limits.push((param, self.parse_type()?));
        }
        Ok(())
    }

    /// Parses the types in `Stack[int]` or `Pair[int, str]`, from the `[` on.
    fn parse_type_args(&mut self) -> Result<(Vec<TypeExpr>, Span), ()> {
        self.expect(&TokenKind::LBracket, "`[`")?;
        let mut limits = self.impl_limits.take();
        let mut args = Vec::new();
        loop {
            let mut arg = self.parse_type()?;
            if self.eat(&TokenKind::Fails) {
                let err = self.parse_type()?;
                let span = arg.span.merge(err.span);
                arg = TypeExpr { kind: TypeKind::Fails { ok: Box::new(arg), err: Box::new(err) }, span };
            }
            args.push(arg);
            if let Some(limits) = &mut limits {
                self.parse_limits(args.len() - 1, limits)?;
            }
            if !self.eat(&TokenKind::Comma) || matches!(self.peek_kind(), TokenKind::RBracket) {
                break;
            }
        }
        self.impl_limits = limits;
        let end = self.expect(&TokenKind::RBracket, "`,` or `]`")?.span;
        Ok((args, end))
    }

    /// True when the brackets at the `[` ahead can only hold types, because no index has a comma, a
    /// `?` with nothing after it, a `&&` with no value before it, a `fn`, a `fails` or a `*mut`: `Pair[int, str]`,
    /// `Stack[int?]`.
    fn at_type_args(&self) -> bool {
        let mut depth = 0usize;
        let mut before = &TokenKind::Comma;
        for token in &self.tokens[self.pos..] {
            let kind = &token.kind;
            let ends_type = matches!(
                kind,
                TokenKind::RBracket
                    | TokenKind::RParen
                    | TokenKind::Comma
                    | TokenKind::Colon
                    | TokenKind::Semicolon
                    | TokenKind::Question
            );
            let starts_type = matches!(
                before,
                TokenKind::LBracket
                    | TokenKind::LParen
                    | TokenKind::Comma
                    | TokenKind::Colon
                    | TokenKind::Amp
                    | TokenKind::Mut
            );
            if matches!(before, TokenKind::Question) && ends_type
                || matches!(kind, TokenKind::AmpAmp) && starts_type
                || matches!(kind, TokenKind::Comma) && depth == 1
                || matches!(kind, TokenKind::Fn | TokenKind::Fails)
                || matches!((before, kind), (TokenKind::Star, TokenKind::Mut))
            {
                return true;
            }
            match kind {
                TokenKind::LBracket | TokenKind::LParen => depth += 1,
                TokenKind::RBracket | TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return false;
                    }
                }
                TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof => return false,
                _ => {}
            }
            before = kind;
        }
        false
    }

    /// True at a name without a `:` after it. After a comma, the others start the next parameter:
    /// `out: &mut [&str] from a, b: int`.
    fn at_param_name(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Ident(_)) && self.peek_at(1).kind != TokenKind::Colon
    }

    fn at_word(&self, offset: usize, word: &str) -> bool {
        matches!(&self.peek_at(offset).kind, TokenKind::Ident(name) if name == word)
    }

    /// True at `self`, `&self` or `&mut self`.
    fn at_self_param(&self) -> bool {
        let offset = match (&self.peek().kind, &self.peek_at(1).kind) {
            (TokenKind::Amp, TokenKind::Mut) => 2,
            (TokenKind::Amp, _) => 1,
            _ => 0,
        };
        self.at_word(offset, "self") && self.peek_at(offset + 1).kind != TokenKind::Colon
    }

    /// Parses `self`, `&self` or `&mut self`, with an optional `from`. Its type is the owner.
    fn parse_self_param(&mut self, owner: Option<Owner<'_>>) -> Result<Param, ()> {
        let start = self.peek().span;
        let reference = self.eat(&TokenKind::Amp);
        let mutable = reference && self.eat(&TokenKind::Mut);
        let name = self.expect_ident("`self`")?;
        let (owner, type_params) = owner.unwrap_or(("self", &[]));
        let kind = if type_params.is_empty() {
            TypeKind::Named(owner.to_string())
        } else {
            let arg = |p: &Ident| TypeExpr {
                kind: TypeKind::Named(p.name.clone()),
                span: name.span,
            };
            TypeKind::Generic {
                name: Ident::new(owner, name.span),
                args: type_params.iter().map(arg).collect(),
            }
        };
        let named = TypeExpr {
            kind,
            span: name.span,
        };
        let span = start.merge(name.span);
        let ty = if reference {
            TypeExpr {
                kind: TypeKind::Ref {
                    mutable,
                    inner: Box::new(named),
                },
                span,
            }
        } else {
            named
        };
        let from = self.parse_from(Self::at_param_name)?;
        Ok(Param {
            span: from.last().map_or(span, |f| span.merge(f.span)),
            name,
            ty,
            from,
            default: None,
        })
    }

    /// Parses an optional `= 8080` after a parameter or a field.
    fn parse_default(&mut self) -> Result<Option<Box<Expr>>, ()> {
        if !self.eat(&TokenKind::Eq) {
            return Ok(None);
        }
        self.skip_newlines();
        let value = self.parse_expr()?;
        let h = self.expr_height + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        Ok(Some(Box::new(value)))
    }

    /// Parses an optional `from a, p.text`. `from` is only special here, right after a type.
    ///
    /// `is_source` tells if what follows a comma is another source.
    fn parse_from(&mut self, is_source: impl Fn(&Self) -> bool) -> Result<Vec<FromPath>, ()> {
        let mut paths = Vec::new();
        if !self.at_word(0, "from") {
            return Ok(paths);
        }
        self.bump();
        loop {
            let param = self.expect_ident("parameter name after `from`")?;
            let mut span = param.span;
            let mut fields = Vec::new();
            while self.eat(&TokenKind::Dot) {
                let field = self.expect_ident("field name")?;
                span = span.merge(field.span);
                fields.push(field);
            }
            paths.push(FromPath {
                param,
                fields,
                span,
            });
            if !matches!(self.peek_kind(), TokenKind::Comma) {
                return Ok(paths);
            }
            let comma = self.pos;
            self.bump();
            if !is_source(self) {
                self.pos = comma;
                return Ok(paths);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Type expressions
    // -------------------------------------------------------------------------

    fn parse_type(&mut self) -> Result<TypeExpr, ()> {
        self.parse_type_inner(true)
    }

    /// Parses a type without allowing a trailing `?` (used after `as` so `x as int ? a : b`
    /// unambiguously parses as a ternary expression).
    fn parse_type_no_optional(&mut self) -> Result<TypeExpr, ()> {
        self.parse_type_inner(false)
    }

    fn parse_type_inner(&mut self, allow_optional: bool) -> Result<TypeExpr, ()> {
        let is_fn = matches!(self.peek_kind(), TokenKind::Fn);
        let mut ty = self.parse_type_non_optional(allow_optional)?;
        if allow_optional {
            if is_fn && matches!(self.peek_kind(), TokenKind::Question) {
                self.error_with_help(
                    "optional function types need parentheses",
                    self.peek().span,
                    "write `(fn(...))?`",
                );
            }
            let mut opt_depth = 0usize;
            while let TokenKind::Question = self.peek_kind() {
                opt_depth += 1;
                if self.depth + opt_depth >= MAX_DEPTH {
                    if !self.depth_exceeded {
                        self.depth_exceeded = true;
                        let span = self.peek().span;
                        self.error(
                            format!("code is nested too deeply (limit is {MAX_DEPTH})"),
                            span,
                        );
                    }
                    return Err(());
                }
                let q = self.bump();
                let span = ty.span.merge(q.span);
                ty = TypeExpr {
                    kind: TypeKind::Optional(Box::new(ty)),
                    span,
                };
            }
        }
        Ok(ty)
    }

    /// `optional_result` tells if the result of a function type can have a `?` after it.
    fn parse_type_non_optional(&mut self, optional_result: bool) -> Result<TypeExpr, ()> {
        self.enter_depth()?;
        let res = match self.peek_kind().clone() {
            TokenKind::AmpAmp => {
                let start = self.bump().span;
                let mutable = self.eat(&TokenKind::Mut);
                let inner = self.parse_type_behind_ref(optional_result);
                inner.map(|inner| {
                    let span = start.merge(inner.span);
                    let first = TypeExpr {
                        kind: TypeKind::Ref {
                            mutable,
                            inner: Box::new(inner),
                        },
                        span,
                    };
                    TypeExpr {
                        kind: TypeKind::Ref {
                            mutable: false,
                            inner: Box::new(first),
                        },
                        span,
                    }
                })
            }
            TokenKind::Amp => {
                let start = self.bump().span;
                let mutable = self.eat(&TokenKind::Mut);
                let inner = self.parse_type_behind_ref(optional_result);
                inner.map(|inner| {
                    let span = start.merge(inner.span);
                    TypeExpr {
                        kind: TypeKind::Ref {
                            mutable,
                            inner: Box::new(inner),
                        },
                        span,
                    }
                })
            }
            TokenKind::Star => {
                let start = self.bump().span;
                let mutable = self.eat(&TokenKind::Mut);
                let inner = self.parse_type_non_optional(optional_result);
                inner.map(|inner| TypeExpr {
                    span: start.merge(inner.span),
                    kind: TypeKind::CPtr { mutable, inner: Box::new(inner) },
                })
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                self.parse_type().and_then(|inner| {
                    let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                    Ok(TypeExpr {
                        kind: inner.kind,
                        span: start.merge(end),
                    })
                })
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                self.parse_type().and_then(|first| {
                    if self.eat(&TokenKind::Colon) {
                        let val = self.parse_type()?;
                        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                        Ok(TypeExpr {
                            kind: TypeKind::Map(Box::new(first), Box::new(val)),
                            span: start.merge(end),
                        })
                    } else if self.eat(&TokenKind::Semicolon) {
                        let len = self.parse_array_len()?;
                        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                        Ok(TypeExpr {
                            kind: TypeKind::Array {
                                elem: Box::new(first),
                                len,
                            },
                            span: start.merge(end),
                        })
                    } else {
                        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                        Ok(TypeExpr {
                            kind: TypeKind::List(Box::new(first)),
                            span: start.merge(end),
                        })
                    }
                })
            }
            TokenKind::Ident(name) => {
                let first = Ident::new(name, self.bump().span);
                if matches!(self.peek_kind(), TokenKind::Dot) {
                    self.bump();
                    self.expect_ident("type name").and_then(|name| {
                        let item = self.parse_type_name(name)?;
                        Ok(TypeExpr {
                            span: first.span.merge(item.span),
                            kind: TypeKind::Qualified {
                                module: first,
                                item: Box::new(item),
                            },
                        })
                    })
                } else {
                    self.parse_type_name(first)
                }
            }
            TokenKind::Fn => self.parse_fn_type(optional_result),
            other => {
                let span = self.peek().span;
                self.error(format!("expected type, found {}", other.describe()), span);
                Err(())
            }
        };
        self.depth -= 1;
        res
    }

    /// The type after a `&`. A function there can be a closure: `&fn(int) -> bool`.
    fn parse_type_behind_ref(&mut self, optional_result: bool) -> Result<TypeExpr, ()> {
        let is_function = matches!(self.peek_kind(), TokenKind::Fn);
        let mut ty = self.parse_type_non_optional(optional_result)?;
        if is_function && let TypeKind::Fn(f) = &mut ty.kind {
            f.is_closure = true;
        }
        Ok(ty)
    }

    /// Parses `fn(int, &str) -> bool fails str`. Either all parameters have a name, or none.
    fn parse_fn_type(&mut self, optional_result: bool) -> Result<TypeExpr, ()> {
        let start = self.expect(&TokenKind::Fn, "`fn`")?.span;
        let open = self.expect(&TokenKind::LParen, "`(`")?.span;
        let mut params: Vec<FnTypeParam> = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
            let named = matches!(self.peek_kind(), TokenKind::Ident(_)) && self.peek_at(1).kind == TokenKind::Colon;
            let name = if named {
                let name = self.expect_ident("parameter name")?;
                self.bump();
                Some(name)
            } else {
                None
            };
            let ty = self.parse_type()?;
            let from = self.parse_from(Self::at_param_name)?;
            let first = name.as_ref().map_or(ty.span, |n| n.span);
            let span = first.merge(from.last().map_or(ty.span, |f| f.span));
            if let Some(first) = params.first()
                && first.name.is_some() != named
            {
                let label = |named: bool| if named { "named here" } else { "unnamed here" };
                let message = "cannot mix named and unnamed parameters in a function type";
                let problem = Diagnostic::error(message, span)
                    .with_primary_label(label(named))
                    .with_label(first.span, label(!named));
                self.diagnostics.push(problem);
            }
            params.push(FnTypeParam { name, ty, from, span });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let mut end = self.expect(&TokenKind::RParen, "`,` or `)`")?.span;
        let list = open.merge(end);

        // The type can stand among other names, as in `f: fn(a: &str) -> &str from a, b: int`.
        let names: Vec<Ident> = params.iter().filter_map(|p| p.name.clone()).collect();
        let is_source = |p: &Self| p.at_param_name() && names.iter().any(|n| p.at_word(0, &n.name));
        let (mut return_type, mut return_from) = (None, Vec::new());
        if self.eat(&TokenKind::Arrow) {
            let ty = self.parse_type_inner(optional_result)?;
            return_from = self.parse_from(is_source)?;
            end = return_from.last().map_or(ty.span, |f| f.span);
            return_type = Some(ty);
        }
        let (mut error_type, mut error_from) = (None, Vec::new());
        if self.eat(&TokenKind::Fails) {
            let ty = self.parse_type_inner(optional_result)?;
            error_from = self.parse_from(is_source)?;
            end = error_from.last().map_or(ty.span, |f| f.span);
            error_type = Some(ty);
        }

        let in_params = params.iter().flat_map(|p| &p.from);
        if names.is_empty()
            && let Some(from) = in_params.chain(&return_from).chain(&error_from).next()
        {
            let mut problem = Diagnostic::error("`from` requires named parameters in a function type", from.span);
            if !params.is_empty() {
                problem = problem.with_label(list, "parameters have no names");
            }
            let help = "name the parameters, such as `fn(names: &[str], key: &str) -> &str from names`";
            self.diagnostics.push(problem.with_help(help));
        }
        Ok(TypeExpr {
            kind: TypeKind::Fn(Box::new(FnTypeExpr {
                params,
                return_type,
                return_from,
                error_type,
                error_from,
                is_closure: false,
            })),
            span: start.merge(end),
        })
    }

    /// Parses what can follow the name of a type: `[int]` in `Stack[int]`, or nothing.
    fn parse_type_name(&mut self, name: Ident) -> Result<TypeExpr, ()> {
        let start = name.span;
        if !matches!(self.peek_kind(), TokenKind::LBracket) {
            return Ok(TypeExpr {
                kind: TypeKind::Named(name.name),
                span: start,
            });
        }
        let (args, end) = self.parse_type_args()?;
        Ok(TypeExpr {
            kind: TypeKind::Generic { name, args },
            span: start.merge(end),
        })
    }

    /// Parses a number, or an expression made of constants. The checker works that out.
    fn parse_array_len(&mut self) -> Result<ArrayLen, ()> {
        let has_brackets = matches!(self.peek_kind(), TokenKind::LParen);
        let expr = self.parse_expr()?;
        let value = match expr.kind {
            ExprKind::Literal(Literal::Int { value, suffix: None }) if !has_brackets => value,
            _ => {
                let len = Arc::new(ConstLen::new(expr));
                self.lengths.push(len.clone());
                return Ok(ArrayLen::Constant(len));
            }
        };
        Ok(ArrayLen::Number(match usize::try_from(value) {
            Ok(len) if len <= MAX_ARRAY_LEN => len,
            _ => {
                self.diagnostics.push(array_too_long(value, expr.span));
                0
            }
        }))
    }

    // -------------------------------------------------------------------------
    // Blocks and statements
    // -------------------------------------------------------------------------

    fn parse_block(&mut self) -> Result<Block, ()> {
        self.enter_depth()?;
        let res = (|| {
            let open = self.pos;
            let start = self.expect(&TokenKind::LBrace, "`{`")?.span;
            self.skip_separators();

            let mut stmts = Vec::new();
            let mut max_h = 0usize;
            while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
                && !self.depth_exceeded
            {
                if self.at_missing_brace() || self.is_past(open) {
                    let span = self.end_early(open);
                    self.expr_height = max_h + 1;
                    return Ok(Block { stmts, span });
                }
                if self.at_nested_fn() {
                    self.skip_nested_fn();
                    self.skip_separators();
                    continue;
                }
                let before = self.pos;
                self.unfinished = None;
                if self.ends_line_before(&stmts) {
                    self.skip_separators();
                    continue;
                }
                match self.parse_stmt() {
                    Ok(stmt) => {
                        max_h = max_h.max(self.expr_height);
                        stmts.push(stmt);
                    }
                    Err(()) => {
                        if self.depth_exceeded {
                            break;
                        }
                        stmts.extend(self.unfinished.take());
                        self.sync_stmt();
                        if self.pos == before
                            && !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
                        {
                            self.bump();
                        }
                    }
                }
                self.skip_separators();
            }

            if self.depth_exceeded {
                return Err(());
            }

            let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
            self.expr_height = max_h + 1;
            self.check_expr_height(self.expr_height)?;
            Ok(Block {
                stmts,
                span: start.merge(end),
            })
        })();
        self.depth -= 1;
        res
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        let stmt = match self.peek_kind() {
            TokenKind::Let => self.parse_let_stmt()?,
            TokenKind::Return => self.parse_return_stmt()?,
            TokenKind::Fail => self.parse_fail_stmt()?,
            TokenKind::Break => {
                let span = self.bump().span;
                self.expr_height = 1;
                Stmt {
                    kind: StmtKind::Break,
                    span,
                }
            }
            TokenKind::Continue => {
                let span = self.bump().span;
                self.expr_height = 1;
                Stmt {
                    kind: StmtKind::Continue,
                    span,
                }
            }
            TokenKind::While => self.parse_while_stmt()?,
            TokenKind::For => self.parse_for_stmt()?,
            _ => {
                let mut stmt = self.parse_expr_or_assign()?;
                if let StmtKind::Expr { has_semi, .. } = &mut stmt.kind {
                    *has_semi = self.eat(&TokenKind::Semicolon);
                    let has_semi = *has_semi;
                    return self.finish_stmt(stmt, has_semi);
                }
                stmt
            }
        };

        let has_semi = self.eat(&TokenKind::Semicolon);
        self.finish_stmt(stmt, has_semi)
    }

    /// Parses `total + 1` or `total += 1`, without anything that comes after it.
    fn parse_expr_or_assign(&mut self) -> Result<Stmt, ()> {
        let expr = self.parse_expr()?;
        let mut height = self.expr_height;
        let mut span = expr.span;
        let kind = match self.peek_assign_op() {
            Some(op) => {
                if !is_assignable_place(&expr) {
                    self.error("cannot assign to this expression", expr.span);
                }
                self.bump();
                self.skip_newlines();
                let value = self.parse_expr()?;
                height = height.max(self.expr_height);
                span = span.merge(value.span);
                StmtKind::Assign { target: expr, op, value }
            }
            None => StmtKind::Expr { expr, has_semi: false },
        };
        self.expr_height = height + 1;
        self.check_expr_height(self.expr_height)?;
        Ok(Stmt { kind, span })
    }

    /// Parses `|x| x * 2`, `|a: int, b: int| { ... }` and `|| total += 1`.
    fn parse_closure(&mut self) -> Result<Expr, ()> {
        let start = self.peek().span;
        let mut params = Vec::new();
        if !self.eat(&TokenKind::PipePipe) {
            self.bump();
            while !matches!(self.peek_kind(), TokenKind::Pipe | TokenKind::Eof) {
                let name = self.expect_ident("parameter name")?;
                let ty = if self.eat(&TokenKind::Colon) { Some(self.parse_type()?) } else { None };
                if *self.peek_kind() == TokenKind::Eq {
                    let help = "only the parameters of a function and the fields of a struct can have one";
                    self.error_with_help("a parameter of a closure can't have a default value", self.peek().span, help);
                    return Err(());
                }
                params.push(ClosureParam { name, ty });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::Pipe, "`,` or `|`")?;
        }
        let arrow = self.peek().span;
        if self.eat(&TokenKind::Arrow) {
            let result = self.parse_type()?;
            self.error_with_help(
                "a closure has no written result",
                arrow.merge(result.span),
                "leave it out, because the body says what the closure gives",
            );
        }
        let is_block = matches!(self.peek_kind(), TokenKind::LBrace);
        let body = if is_block {
            self.parse_block()?
        } else {
            let stmt = self.parse_expr_or_assign()?;
            // With the place of its only statement, the checker would take one for the other: see `FnChecker::skip_spans`.
            Block { span: start.merge(stmt.span), stmts: vec![stmt] }
        };
        self.expr_height += 1;
        self.check_expr_height(self.expr_height)?;
        let span = start.merge(body.span);
        Ok(Expr { kind: ExprKind::Closure(Box::new(Closure { params, body, is_block, taken: Vec::new() })), span })
    }

    fn finish_stmt(&mut self, stmt: Stmt, already_saw_semi: bool) -> Result<Stmt, ()> {
        if already_saw_semi {
            return Ok(stmt);
        }
        let ended_with_block = match &stmt.kind {
            StmtKind::While { .. } | StmtKind::For { .. } => true,
            StmtKind::Expr { expr, .. } => matches!(
                expr.kind,
                ExprKind::If { .. }
                    | ExprKind::When { .. }
                    | ExprKind::ElseBlock { .. }
                    | ExprKind::Block(_)
            ),
            StmtKind::Let { value, .. } => matches!(value.kind, ExprKind::ElseBlock { .. }),
            _ => false,
        };

        if ended_with_block
            || matches!(
                self.peek_kind(),
                TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
            )
        {
            Ok(stmt)
        } else {
            let tok = self.peek().clone();
            self.error(
                format!(
                    "expected newline or `;` after statement, found {}",
                    tok.kind.describe()
                ),
                tok.span,
            );
            Err(())
        }
    }

    fn parse_let_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Let, "`let`")?.span;
        let mutable = self.eat(&TokenKind::Mut);
        let name = self.expect_ident("variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "`=`")?;
        self.skip_newlines();
        let value = self.parse_expr()?;
        let h = self.expr_height + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = start.merge(value.span);
        Ok(Stmt {
            kind: StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            },
            span,
        })
    }

    fn parse_return_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Return, "`return`")?.span;
        if matches!(
            self.peek_kind(),
            TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
        ) {
            self.expr_height = 1;
            Ok(Stmt {
                kind: StmtKind::Return(None),
                span: start,
            })
        } else {
            let expr = self.parse_expr()?;
            let h = self.expr_height + 1;
            self.check_expr_height(h)?;
            self.expr_height = h;
            let span = start.merge(expr.span);
            Ok(Stmt {
                kind: StmtKind::Return(Some(expr)),
                span,
            })
        }
    }

    fn parse_fail_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Fail, "`fail`")?.span;
        let expr = self.parse_expr()?;
        let h = self.expr_height + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = start.merge(expr.span);
        Ok(Stmt {
            kind: StmtKind::Fail(expr),
            span,
        })
    }

    /// Reports `while let x = f() { .. }`, which looks like an `if let`, and reads all of it.
    fn parse_while_let(&mut self) -> Result<Stmt, ()> {
        let at = self.peek().span;
        let first = self.parse_let_stmt()?;
        let StmtKind::Let { name, .. } = &first.kind else {
            unreachable!("`parse_let_stmt` gives a `let`");
        };
        let ends = match self.eat(&TokenKind::Semicolon) {
            true => {
                self.parse_cond_expr("the condition")?;
                "; if ... { break }"
            }
            false => " else { break }",
        };
        let help = format!("write `while true {{ let {} = ...{ends}; ... }}`", name.name);
        self.error_with_help("a `while` can't have a `let`", at, help);
        self.skip_newlines();
        self.parse_block()?;
        Err(())
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::While, "`while`")?.span;
        if matches!(self.peek_kind(), TokenKind::Let) {
            return self.parse_while_let();
        }
        let cond = self.parse_cond_expr("the condition")?;
        let cond_h = self.expr_height;
        self.skip_newlines();
        let body = self.parse_block()?;
        if let Some(name) = cond.name_after_else() {
            self.expect_no_operator("while", name)?;
        }
        let h = cond_h.max(self.expr_height) + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = start.merge(body.span);
        Ok(Stmt {
            kind: StmtKind::While { cond, body },
            span,
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::For, "`for`")?.span;
        if matches!(self.peek_kind(), TokenKind::LParen) {
            let (message, span) = ("expected loop variable name, found `(`", self.peek().span);
            self.error_with_help(message, span, "leave out the brackets: `for i, x in list`");
            return Err(());
        }
        let binding = self.expect_ident("loop variable name")?;
        let value = match self.eat(&TokenKind::Comma) {
            true => Some(self.expect_ident("value variable name")?),
            false => None,
        };
        self.expect(&TokenKind::In, "`in`")?;
        let iter = self.parse_cond_expr("what the `for` goes through")?;
        let iter_h = self.expr_height;
        self.skip_newlines();
        let body = self.parse_block()?;
        let h = iter_h.max(self.expr_height) + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = start.merge(body.span);
        Ok(Stmt {
            kind: StmtKind::For {
                binding,
                value,
                iter,
                body,
            },
            span,
        })
    }

    fn peek_assign_op(&self) -> Option<AssignOp> {
        match self.peek_kind() {
            TokenKind::Eq => Some(AssignOp::Assign),
            TokenKind::PlusEq => Some(AssignOp::AddAssign),
            TokenKind::MinusEq => Some(AssignOp::SubAssign),
            TokenKind::StarEq => Some(AssignOp::MulAssign),
            TokenKind::SlashEq => Some(AssignOp::DivAssign),
            TokenKind::PercentEq => Some(AssignOp::RemAssign),
            TokenKind::AmpEq => Some(AssignOp::BitAndAssign),
            TokenKind::PipeEq => Some(AssignOp::BitOrAssign),
            TokenKind::CaretEq => Some(AssignOp::BitXorAssign),
            TokenKind::LtLtEq => Some(AssignOp::ShlAssign),
            TokenKind::GtGtEq => Some(AssignOp::ShrAssign),
            _ => None,
        }
    }

    // -------------------------------------------------------------------------
    // Expressions (Pratt parser)
    // -------------------------------------------------------------------------

    fn parse_expr(&mut self) -> Result<Expr, ()> {
        self.parse_expr_bp(0, true)
    }

    /// Parses the condition of an `if` or a `while`, the value of a `when`, or what a `for` goes through, which is `what`:
    /// the expression before the `{ ... }`. In `if a else b { ... }`, the block belongs to the `if`, see `names_an_error`.
    ///
    /// If the next line starts with an operator, as in `if a > 1` and then `|| b {`, it was meant to go on there: says so,
    /// and goes on as if the operator were at the end of the line. But `-`, `*`, `&`, `|` and `||` can also begin a
    /// statement of a block whose `{` was forgotten, as `*m = 3` after `if a > 1`. So after them, it has to be followed by
    /// the `{`. And after a `when`, `-1 { ... }` can be the first arm.
    fn parse_cond_expr(&mut self, what: &str) -> Result<Expr, ()> {
        let mut cond = self.parse_expr_bp(0, false)?;
        while *self.peek_kind() == TokenKind::Newline {
            let at = self.pos + self.tokens[self.pos..].iter().take_while(|token| token.kind == TokenKind::Newline).count();
            let line_end = self.pos;
            self.pos = at;
            let goes_on = self.peek_infix_binary().is_some();
            self.pos = line_end;
            let Some(end) = line_end.checked_sub(1).map(|end| &self.tokens[end]).filter(|_| goes_on) else {
                break;
            };
            let op = &self.tokens[at].kind;
            let can_begin = matches!(
                op,
                TokenKind::Minus | TokenKind::Star | TokenKind::Amp | TokenKind::Pipe | TokenKind::PipePipe
            );
            if can_begin && (*op == TokenKind::Minus && what == WHEN_VALUE || !self.block_follows(at)) {
                break;
            }
            let shown = self.tokens[at].kind.describe();
            let found = Diagnostic::error(format!("{what} ends on the line before the {shown}"), self.tokens[at].span)
                .with_primary_label(format!("a line can't start with {shown}"))
                .with_label(Span::new(end.span.end.saturating_sub(1), end.span.end), format!("{what} ends here"))
                .with_help(format!("to go on with the line before, put the {shown} at its end"));
            let found = self.with_joined_lines(found, end, at);
            self.diagnostics.push(found);
            self.pos = at;
            let height = self.expr_height;
            cond = self.parse_operators(cond, height, 0, false)?;
        }
        Ok(cond)
    }

    /// Whether the `{` of a block comes after the operator at `at` and what is behind it, as in `- b > 1 {`, also on a
    /// later line that starts with an operator or with the `{`.
    fn block_follows(&mut self, at: usize) -> bool {
        let (here, mut brackets, mut i) = (self.pos, 0usize, at + 1);
        let found = loop {
            let Some(token) = self.tokens.get(i) else { break false };
            self.pos = i;
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket => brackets += 1,
                TokenKind::RParen | TokenKind::RBracket if brackets == 0 => break false,
                TokenKind::RParen | TokenKind::RBracket => brackets -= 1,
                _ if brackets > 0 => {}
                TokenKind::LBrace => break true,
                TokenKind::RBrace | TokenKind::Semicolon | TokenKind::Eof => break false,
                TokenKind::Newline => {
                    i += self.tokens[i..].iter().take_while(|token| token.kind == TokenKind::Newline).count();
                    self.pos = i;
                    if *self.peek_kind() == TokenKind::LBrace {
                        break true;
                    }
                    if self.peek_infix_binary().is_none() {
                        break false;
                    }
                }
                _ if self.peek_assign_op().is_some() => break false,
                _ => {}
            }
            i += 1;
        };
        self.pos = here;
        found
    }

    /// True for the `err { ... }` of `x else err { ... }`. In front of a block, as in `if a else b { ... }`, that would be
    /// the value `b`. There, only `_` is always a name for the error, and others are one if a second block comes right
    /// after the first: `for x in load() else err { ... } { ... }`.
    fn names_an_error(&self, is_in_front_of_block: bool) -> bool {
        let TokenKind::Ident(name) = self.peek_kind() else {
            return false;
        };
        if !matches!(self.peek_at(1).kind, TokenKind::LBrace) {
            return false;
        }
        if !is_in_front_of_block || name == "_" {
            return true;
        }
        let mut open = 0usize;
        for (i, token) in self.tokens.iter().enumerate().skip(self.pos + 1) {
            match token.kind {
                TokenKind::LBrace => open += 1,
                TokenKind::RBrace if open == 1 => {
                    return self.tokens.get(i + 1).is_some_and(|next| next.kind == TokenKind::LBrace);
                }
                TokenKind::RBrace => open -= 1,
                _ => {}
            }
        }
        false
    }

    /// What is between the `[` and `]` of `xs[i]`. Only here, a range can leave out an end: `xs[1..]`,
    /// `xs[..3]` and `xs[..]`.
    fn parse_index(&mut self) -> Result<Expr, ()> {
        let start = match self.peek_kind() {
            TokenKind::DotDot | TokenKind::DotDotEq => None,
            _ => {
                let index = self.parse_expr()?;
                if !matches!(self.peek_kind(), TokenKind::DotDot | TokenKind::DotDotEq) {
                    return Ok(index);
                }
                Some(Box::new(index))
            }
        };
        let mut height = if start.is_some() { self.expr_height } else { 0 };
        let (dots, with_last) = self.eat_dots().expect("they were there");
        let end = match self.peek_kind() {
            TokenKind::RBracket if with_last => {
                self.error_with_help("`..=` needs an end", dots, "write `..` to go on until the last one");
                None
            }
            TokenKind::RBracket => None,
            _ => {
                let end = self.parse_expr_bp(8, true)?;
                height = height.max(self.expr_height);
                Some(Box::new(end))
            }
        };
        self.expr_height = height + 1;
        self.check_expr_height(self.expr_height)?;
        let span = start.as_ref().map_or(dots, |start| start.span).merge(end.as_ref().map_or(dots, |end| end.span));
        Ok(Expr { kind: ExprKind::Range { start, end, with_last }, span })
    }

    /// Reads `..` or `..=`, and says if it was `..=`.
    fn eat_dots(&mut self) -> Option<(Span, bool)> {
        let with_last = match self.peek_kind() {
            TokenKind::DotDot => false,
            TokenKind::DotDotEq => true,
            _ => return None,
        };
        let dots = self.bump().span;
        let next = self.peek().clone();
        if next.span.start != dots.end || with_last {
            return Some((dots, with_last));
        }
        // As other languages write it: `0...9` has the 9, and `0..<9` doesn't.
        let help = match next.kind {
            TokenKind::Dot => "write `..=` for a range with its end, or `..` for one without it",
            TokenKind::Lt => "write `..`, which leaves out the end",
            _ => return Some((dots, with_last)),
        };
        let sign = if next.kind == TokenKind::Dot { "..." } else { "..<" };
        self.bump();
        self.error_with_help(format!("there is no `{sign}`"), dots.merge(next.span), help);
        Some((dots, next.kind == TokenKind::Dot))
    }

    /// Reports `'0'..'9'`, which has no `9` in it. Nobody means that.
    fn check_letters(&mut self, start: &Literal, end: &Literal, with_last: bool, span: Span) {
        if let (Literal::Char(a), Literal::Char(b), false) = (start, end, with_last) {
            let help = format!("write `{a:?}..={b:?}`");
            self.error_with_help(format!("`..` leaves out the end, so `{b:?}` isn't in `{a:?}..{b:?}`"), span, help);
        }
    }

    fn parse_expr_bp(&mut self, min_bp: u8, allow_else_block: bool) -> Result<Expr, ()> {
        self.enter_depth()?;
        let res = self.parse_expr_bp_inner(min_bp, allow_else_block);
        self.depth -= 1;
        res
    }

    fn parse_expr_bp_inner(&mut self, min_bp: u8, allow_else_block: bool) -> Result<Expr, ()> {
        let lhs = self.parse_prefix(allow_else_block)?;
        let lhs_h = self.expr_height;
        self.parse_operators(lhs, lhs_h, min_bp, allow_else_block)
    }

    /// The operators after `lhs`, which has the height `lhs_h`, that bind at least as strongly as `min_bp`.
    fn parse_operators(&mut self, mut lhs: Expr, mut lhs_h: usize, min_bp: u8, allow_else_block: bool) -> Result<Expr, ()> {
        loop {
            // Postfix operators (`(`, `.`, `[`) — bp = 35
            match self.peek_kind() {
                TokenKind::LParen if 35 >= min_bp => {
                    lhs = self.parse_call(lhs, lhs_h)?;
                    lhs_h = self.expr_height;
                    continue;
                }
                TokenKind::Dot if 35 >= min_bp => {
                    self.bump();
                    // Only a struct of C can have a field with a name such as `in`.
                    let field = self.expect_c_name("field or method name")?;
                    lhs_h += 1;
                    self.check_expr_height(lhs_h)?;
                    let span = lhs.span.merge(field.span);
                    lhs = Expr {
                        kind: ExprKind::Field {
                            object: Box::new(lhs),
                            field,
                        },
                        span,
                    };
                    continue;
                }
                TokenKind::Newline
                    if 35 >= min_bp && matches!(self.peek_at(1).kind, TokenKind::Dot) =>
                {
                    self.bump(); // consume Newline
                    self.bump(); // consume Dot
                    let field = self.expect_c_name("field or method name")?;
                    lhs_h += 1;
                    self.check_expr_height(lhs_h)?;
                    let span = lhs.span.merge(field.span);
                    lhs = Expr {
                        kind: ExprKind::Field {
                            object: Box::new(lhs),
                            field,
                        },
                        span,
                    };
                    continue;
                }
                TokenKind::LBracket if 35 >= min_bp => {
                    if matches!(lhs.kind, ExprKind::Ident(_) | ExprKind::Field { .. })
                        && self.at_type_args()
                    {
                        let (args, end) = self.parse_type_args()?;
                        lhs_h += 1;
                        self.check_expr_height(lhs_h)?;
                        let span = lhs.span.merge(end);
                        lhs = Expr {
                            kind: ExprKind::TypeArgs {
                                object: Box::new(lhs),
                                args,
                            },
                            span,
                        };
                        continue;
                    }
                    self.bump();
                    let index = self.parse_index()?;
                    let idx_h = self.expr_height;
                    let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                    lhs_h = lhs_h.max(idx_h) + 1;
                    self.check_expr_height(lhs_h)?;
                    let span = lhs.span.merge(end);
                    lhs = Expr {
                        kind: ExprKind::Index {
                            object: Box::new(lhs),
                            index: Box::new(index),
                        },
                        span,
                    };
                    continue;
                }
                _ => {}
            }

            // Cast `as Type` (no trailing `?`) — bp = 27
            if matches!(self.peek_kind(), TokenKind::As) && 27 >= min_bp {
                self.bump();
                let ty = self.parse_type_no_optional()?;
                lhs_h += 1;
                self.check_expr_height(lhs_h)?;
                let span = lhs.span.merge(ty.span);
                lhs = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    span,
                };
                continue;
            }

            // Binary infix operators
            if let Some((op, l_bp, r_bp)) = self.peek_infix_binary() {
                if l_bp < min_bp {
                    break;
                }
                self.bump();
                self.skip_newlines();
                let rhs = self.parse_expr_bp(r_bp, allow_else_block)?;
                lhs_h = lhs_h.max(self.expr_height) + 1;
                self.check_expr_height(lhs_h)?;
                let span = lhs.span.merge(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Binary {
                        left: Box::new(lhs),
                        op,
                        right: Box::new(rhs),
                    },
                    span,
                };
                continue;
            }

            // Range `a..b` — bp = 7..8
            if matches!(self.peek_kind(), TokenKind::DotDot | TokenKind::DotDotEq) {
                // The `..` of `xs[1..]` is for `parse_index`.
                if 7 < min_bp || matches!(self.peek_at(1).kind, TokenKind::RBracket) {
                    break;
                }
                let (_, with_last) = self.eat_dots().expect("they were there");
                self.skip_newlines();
                let rhs = self.parse_expr_bp(8, allow_else_block)?;
                lhs_h = lhs_h.max(self.expr_height) + 1;
                self.check_expr_height(lhs_h)?;
                let span = lhs.span.merge(rhs.span);
                if let (ExprKind::Literal(a), ExprKind::Literal(b)) = (&lhs.kind, &rhs.kind) {
                    self.check_letters(a, b, with_last, span);
                }
                lhs = Expr {
                    kind: ExprKind::Range {
                        start: Some(Box::new(lhs)),
                        end: Some(Box::new(rhs)),
                        with_last,
                    },
                    span,
                };
                continue;
            }

            // Ternary `cond ? then_expr : else_expr` (right-associative) — bp = 5..5
            if matches!(self.peek_kind(), TokenKind::Question) {
                if 5 < min_bp {
                    break;
                }
                lhs = self.parse_ternary_tail(lhs, lhs_h, allow_else_block)?;
                lhs_h = self.expr_height;
                continue;
            }

            // Optional / error handler `expr else ...` — bp = 3..3
            if matches!(self.peek_kind(), TokenKind::Else) {
                if 3 < min_bp {
                    break;
                }
                lhs = self.parse_else_tail(lhs, lhs_h, allow_else_block)?;
                lhs_h = self.expr_height;
                continue;
            }

            break;
        }

        self.expr_height = lhs_h;
        Ok(lhs)
    }

    fn parse_ternary_tail(&mut self, lhs: Expr, lhs_h: usize, allow_else_block: bool) -> Result<Expr, ()> {
        self.bump(); // `?`
        self.skip_newlines();
        let then_expr = self.parse_expr()?;
        let then_h = self.expr_height;
        self.skip_newlines();
        self.expect(&TokenKind::Colon, "`:` in ternary expression")?;
        self.skip_newlines();
        let else_expr = self.parse_expr_bp(5, allow_else_block)?;
        let h = lhs_h.max(then_h).max(self.expr_height) + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = lhs.span.merge(else_expr.span);
        Ok(Expr {
            kind: ExprKind::Ternary {
                cond: Box::new(lhs),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            span,
        })
    }

    fn parse_else_tail(&mut self, lhs: Expr, lhs_h: usize, allow_else_block: bool) -> Result<Expr, ()> {
        self.bump(); // `else`
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            let block = self.parse_block()?;
            let h = lhs_h.max(self.expr_height) + 1;
            self.check_expr_height(h)?;
            self.expr_height = h;
            let span = lhs.span.merge(block.span);
            Ok(Expr {
                kind: ExprKind::ElseBlock {
                    expr: Box::new(lhs),
                    binding: None,
                    block,
                },
                span,
            })
        } else if self.names_an_error(!allow_else_block) {
            let binding = self.expect_ident("error variable name")?;
            let block = self.parse_block()?;
            let h = lhs_h.max(self.expr_height) + 1;
            self.check_expr_height(h)?;
            self.expr_height = h;
            let span = lhs.span.merge(block.span);
            Ok(Expr {
                kind: ExprKind::ElseBlock {
                    expr: Box::new(lhs),
                    binding: Some(binding),
                    block,
                },
                span,
            })
        } else {
            let fallback = self.parse_expr_bp(3, allow_else_block)?;
            let h = lhs_h.max(self.expr_height) + 1;
            self.check_expr_height(h)?;
            self.expr_height = h;
            let span = lhs.span.merge(fallback.span);
            Ok(Expr {
                kind: ExprKind::ElseValue {
                    expr: Box::new(lhs),
                    fallback: Box::new(fallback),
                },
                span,
            })
        }
    }

    fn peek_infix_binary(&self) -> Option<(BinaryOp, u8, u8)> {
        match self.peek_kind() {
            TokenKind::PipePipe => Some((BinaryOp::Or, 9, 10)),
            TokenKind::AmpAmp => Some((BinaryOp::And, 11, 12)),
            TokenKind::EqEq => Some((BinaryOp::Eq, 13, 14)),
            TokenKind::BangEq => Some((BinaryOp::NotEq, 13, 14)),
            TokenKind::Lt => Some((BinaryOp::Lt, 13, 14)),
            TokenKind::LtEq => Some((BinaryOp::LtEq, 13, 14)),
            TokenKind::Gt => Some((BinaryOp::Gt, 13, 14)),
            TokenKind::GtEq => Some((BinaryOp::GtEq, 13, 14)),
            TokenKind::Pipe => Some((BinaryOp::BitOr, 15, 16)),
            TokenKind::Caret => Some((BinaryOp::BitXor, 17, 18)),
            TokenKind::Amp => Some((BinaryOp::BitAnd, 19, 20)),
            TokenKind::LtLt => Some((BinaryOp::Shl, 21, 22)),
            TokenKind::GtGt => Some((BinaryOp::Shr, 21, 22)),
            TokenKind::Plus => Some((BinaryOp::Add, 23, 24)),
            TokenKind::Minus => Some((BinaryOp::Sub, 23, 24)),
            TokenKind::Star => Some((BinaryOp::Mul, 25, 26)),
            TokenKind::Slash => Some((BinaryOp::Div, 25, 26)),
            TokenKind::Percent => Some((BinaryOp::Rem, 25, 26)),
            _ => None,
        }
    }

    fn parse_prefix(&mut self, allow_else_block: bool) -> Result<Expr, ()> {
        match self.peek_kind() {
            // `try expr` — bp = 29 (tighter than binary/else)
            TokenKind::Try => {
                let start = self.bump().span;
                let inner = self.parse_expr_bp(29, allow_else_block)?;
                let h = self.expr_height + 1;
                self.check_expr_height(h)?;
                self.expr_height = h;
                let span = start.merge(inner.span);
                Ok(Expr {
                    kind: ExprKind::Try(Box::new(inner)),
                    span,
                })
            }
            // Prefix unary operators — bp = 29
            TokenKind::Minus | TokenKind::Bang | TokenKind::Tilde | TokenKind::Star | TokenKind::Amp => {
                self.parse_unary(allow_else_block)
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let mut expr = self.parse_expr()?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                expr.span = start.merge(end);
                Ok(expr)
            }
            TokenKind::Pipe | TokenKind::PipePipe => self.parse_closure(),
            TokenKind::FStart => self.parse_format(),
            TokenKind::LBracket => self.parse_list_or_map(),
            TokenKind::If => self.parse_if_expr(),
            TokenKind::When => self.parse_when_expr(),
            TokenKind::LBrace => {
                let block = self.parse_block()?;
                let span = block.span;
                Ok(Expr {
                    kind: ExprKind::Block(block),
                    span,
                })
            }
            _ => self.parse_atom(),
        }
    }

    /// Parses formatted text. After a mistake in one of its values, the rest of it is skipped.
    fn parse_format(&mut self) -> Result<Expr, ()> {
        let first = self.pos;
        let start = self.expect(&TokenKind::FStart, "formatted text")?.span;
        let mut parts = Vec::new();
        let mut max_h = 0usize;
        while !matches!(self.peek_kind(), TokenKind::FEnd | TokenKind::Eof) {
            let part = match self.peek_kind().clone() {
                TokenKind::FText(text) => {
                    self.bump();
                    Ok(FormatPart::Text(text))
                }
                _ => self.parse_format_value().inspect(|_| {
                    max_h = max_h.max(self.expr_height);
                }),
            };
            match part {
                Ok(part) => parts.push(part),
                Err(()) if self.depth_exceeded => return Err(()),
                Err(()) => {
                    self.pos = first + self.format_len(first);
                    break;
                }
            }
        }
        let end = self.expect(&TokenKind::FEnd, "`\"`")?.span;
        let h = max_h + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        Ok(Expr {
            kind: ExprKind::Format(parts),
            span: start.merge(end),
        })
    }

    /// How many tokens there are between the start of formatted text and its end.
    fn format_len(&self, first: usize) -> usize {
        let mut depth = 0usize;
        let is_last = |t: &Token| {
            match t.kind {
                TokenKind::FStart => depth += 1,
                TokenKind::FEnd => depth -= 1,
                _ => {}
            }
            depth == 0
        };
        let rest = &self.tokens[first..];
        rest.iter().position(is_last).unwrap_or(rest.len() - 1)
    }

    /// Parses `{name}` or `{name:.2}` in formatted text.
    fn parse_format_value(&mut self) -> Result<FormatPart, ()> {
        let open = self.expect(&TokenKind::LBrace, "`{`")?.span;
        if matches!(self.peek_kind(), TokenKind::RBrace) {
            let span = open.merge(self.peek().span);
            self.error_with_help(
                "empty `{}` in formatted text",
                span,
                "put an expression inside `{}`, or write `{{}}` for literal braces",
            );
            return Err(());
        }
        let expr = self.parse_expr()?;
        let expr_h = self.expr_height;
        let spec = if let TokenKind::FSpec(raw) = self.peek_kind().clone() {
            let spec_span = self.bump().span;
            match FormatSpec::parse(&raw) {
                Ok(parsed) => Some((parsed, spec_span)),
                Err(msg) => {
                    self.error(msg, spec_span);
                    self.expect(&TokenKind::RBrace, "`}`")?;
                    self.expr_height = expr_h;
                    return Ok(FormatPart::Value { expr, spec: None });
                }
            }
        } else {
            None
        };
        self.expect(&TokenKind::RBrace, "`}`")?;
        self.expr_height = expr_h;
        Ok(FormatPart::Value { expr, spec })
    }

    fn parse_unary(&mut self, allow_else_block: bool) -> Result<Expr, ()> {
        let tok = self.bump();
        let start = tok.span;
        let op = match tok.kind {
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Bang => UnaryOp::Not,
            TokenKind::Tilde => UnaryOp::BitNot,
            TokenKind::Star => UnaryOp::Deref,
            TokenKind::Amp => {
                if self.eat(&TokenKind::Mut) {
                    UnaryOp::RefMut
                } else {
                    UnaryOp::Ref
                }
            }
            _ => unreachable!(),
        };
        let expr = self.parse_expr_bp(29, allow_else_block)?;
        let h = self.expr_height + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = start.merge(expr.span);
        Ok(Expr {
            kind: ExprKind::Unary {
                op,
                expr: Box::new(expr),
            },
            span,
        })
    }

    fn parse_atom(&mut self) -> Result<Expr, ()> {
        self.expr_height = 1;
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int { value, suffix } => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Int { value, suffix }),
                    span: tok.span,
                })
            }
            TokenKind::Float { value, single, suffix } => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Float { value, single, suffix }),
                    span: tok.span,
                })
            }
            TokenKind::Char(c) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Char(c)),
                    span: tok.span,
                })
            }
            TokenKind::Str(s) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Str(s)),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Bool(true)),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Bool(false)),
                    span: tok.span,
                })
            }
            TokenKind::None => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::None),
                    span: tok.span,
                })
            }
            TokenKind::Ident(name) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Ident(name),
                    span: tok.span,
                })
            }
            _ if self.at_missing_brace() => Err(()),
            TokenKind::Fn if self.at_nested_fn() => {
                self.skip_nested_fn();
                Err(())
            }
            TokenKind::Fn => {
                let help = "declare a named function instead, such as `fn double(x: int) -> int`, and pass its name here";
                self.error_with_help("anonymous functions are not supported", tok.span, help);
                Err(())
            }
            other => {
                self.error(
                    format!("expected expression, found {}", other.describe()),
                    tok.span,
                );
                Err(())
            }
        }
    }

    fn parse_call(&mut self, callee: Expr, callee_h: usize) -> Result<Expr, ()> {
        self.expect(&TokenKind::LParen, "`(`")?;
        let mut args = Vec::new();
        let mut max_h = callee_h;

        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
            let is_name = |kind: &TokenKind| matches!(kind, TokenKind::Ident(_)) || kind.word().is_some();
            let arg = if matches!(self.peek_at(1).kind, TokenKind::Colon) && is_name(self.peek_kind()) {
                let name = self.expect_c_name("argument name")?;
                self.expect(&TokenKind::Colon, "`:`")?;
                let value = self.parse_expr()?;
                max_h = max_h.max(self.expr_height);
                let span = name.span.merge(value.span);
                CallArg {
                    name: Some(name),
                    value,
                    span,
                }
            } else if *self.peek_kind() == TokenKind::DotDot
                && matches!(self.peek_at(1).kind, TokenKind::Comma | TokenKind::RParen)
            {
                let span = self.bump().span;
                let value = Expr { kind: ExprKind::Range { start: None, end: None, with_last: false }, span };
                CallArg { name: None, value, span }
            } else {
                let value = self.parse_expr()?;
                max_h = max_h.max(self.expr_height);
                let span = value.span;
                CallArg {
                    name: None,
                    value,
                    span,
                }
            };
            if let Some(rest) = args.iter().find(|arg: &&CallArg| arg.is_rest()) {
                self.error("`..` comes after the last field", rest.span);
                return Err(());
            }
            args.push(arg);

            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }

        let end = self.expect(&TokenKind::RParen, "`,` or `)`")?.span;
        let h = max_h + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = callee.span.merge(end);
        Ok(Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
            },
            span,
        })
    }

    fn parse_list_or_map(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::LBracket, "`[`")?.span;

        // Empty list `[]`
        if self.eat(&TokenKind::RBracket) {
            self.expr_height = 1;
            return Ok(Expr {
                kind: ExprKind::List(Vec::new()),
                span: start.merge(self.prev_span()),
            });
        }

        // Empty map `[:]`
        if self.eat(&TokenKind::Colon) {
            let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            self.expr_height = 1;
            return Ok(Expr {
                kind: ExprKind::Map(Vec::new()),
                span: start.merge(end),
            });
        }

        let first = self.parse_expr()?;
        let mut max_h = self.expr_height;

        // Map literal `[k: v, ...]`
        if self.eat(&TokenKind::Colon) {
            let first_val = self.parse_expr()?;
            max_h = max_h.max(self.expr_height);
            let mut entries = vec![(first, first_val)];

            while self.eat(&TokenKind::Comma) {
                if matches!(self.peek_kind(), TokenKind::RBracket) {
                    break;
                }
                let k = self.parse_expr()?;
                max_h = max_h.max(self.expr_height);
                self.expect(&TokenKind::Colon, "`:` in map literal")?;
                let v = self.parse_expr()?;
                max_h = max_h.max(self.expr_height);
                entries.push((k, v));
            }

            let end = self.expect(&TokenKind::RBracket, "`,` or `]`")?.span;
            let h = max_h + 1;
            self.check_expr_height(h)?;
            self.expr_height = h;
            return Ok(Expr {
                kind: ExprKind::Map(entries),
                span: start.merge(end),
            });
        }

        // Fixed-size array repeat literal `[val; N]`
        if self.eat(&TokenKind::Semicolon) {
            let len = self.parse_array_len()?;
            let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            let h = max_h.max(self.expr_height) + 1;
            self.check_expr_height(h)?;
            self.expr_height = h;
            return Ok(Expr {
                kind: ExprKind::ArrayRepeat {
                    value: Box::new(first),
                    len,
                },
                span: start.merge(end),
            });
        }

        // List literal `[a, b, ...]`
        let mut elems = vec![first];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek_kind(), TokenKind::RBracket) {
                break;
            }
            elems.push(self.parse_expr()?);
            max_h = max_h.max(self.expr_height);
        }

        let end = self.expect(&TokenKind::RBracket, "`,` or `]`")?.span;
        let h = max_h + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        Ok(Expr {
            kind: ExprKind::List(elems),
            span: start.merge(end),
        })
    }

    fn parse_if_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::If, "`if`")?.span;
        if matches!(self.peek_kind(), TokenKind::Let) {
            return self.parse_if_let(start);
        }
        let cond = self.parse_cond_expr("the condition")?;
        let name = cond.name_after_else().map(str::to_string);
        let found = self.parse_branches(start, cond)?;
        if let (Some(name), ExprKind::If { else_branch: None, .. }) = (name, &found.kind) {
            self.expect_no_operator("if", &name)?;
        }
        Ok(found)
    }

    /// Reports `if load() else err { 0 } == 0 { .. }`. The first block belongs to the `if` here, see `names_an_error`.
    fn expect_no_operator(&mut self, word: &str, name: &str) -> Result<(), ()> {
        if self.peek_infix_binary().is_none() {
            return Ok(());
        }
        let next = self.peek().clone();
        let sign = next.kind.describe();
        let help = format!("if `{name}` is the error, put it in parentheses: `{word} (... else {name} {{ ... }}) {} ...`", sign.trim_matches('`'));
        self.error_with_help(format!("expected the end of the `{word}`, found {sign}"), next.span, help);
        Err(())
    }

    /// Parses what comes after the `if` of `if let x = f(); x < 50 { .. }` or of `if let x = f() { .. }`. The first
    /// gives the same tree as `{ let x = f(); if x < 50 { .. } }`, see `Block::if_let`.
    fn parse_if_let(&mut self, start: Span) -> Result<Expr, ()> {
        let first = self.parse_let_stmt()?;
        let let_h = self.expr_height;
        if self.at_block() {
            let StmtKind::Let { mutable, name, ty, value } = first.kind else {
                unreachable!("`parse_let_stmt` gives a `let`");
            };
            let kind = ExprKind::Let { mutable, name, ty: ty.map(Box::new), value: Box::new(value) };
            return self.parse_branches(start, Expr { kind, span: first.span });
        }
        let Ok(expr) = self.parse_after_let(&first) else {
            // The editor still needs the variables.
            let span = start.merge(first.span).merge(Span::new(first.span.end, self.peek().span.start));
            let stmts = std::iter::once(first).chain(self.unfinished.take()).collect();
            let expr = Expr { kind: ExprKind::Block(Block { stmts, span }), span };
            self.unfinished = Some(Stmt { kind: StmtKind::Expr { expr, has_semi: false }, span });
            return Err(());
        };
        let h = let_h.max(self.expr_height + 1) + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        let span = start.merge(expr.span);
        let second = Stmt { span: expr.span, kind: StmtKind::Expr { expr, has_semi: false } };
        let block = Block { stmts: vec![first, second], span };
        Ok(Expr { kind: ExprKind::Block(block), span })
    }

    /// True if a block starts here, or in the next line.
    fn at_block(&self) -> bool {
        match self.peek_kind() {
            TokenKind::Newline => matches!(self.peek_at(1).kind, TokenKind::LBrace),
            kind => matches!(kind, TokenKind::LBrace),
        }
    }

    /// Parses `; x < 50 { .. }` with everything after it.
    fn parse_after_let(&mut self, first: &Stmt) -> Result<Expr, ()> {
        let StmtKind::Let { name, value, .. } = &first.kind else {
            unreachable!("`parse_let_stmt` gives a `let`");
        };
        let name = &name.name;
        let example = format!("`if let {name} = ...; {name} < 50 {{ ... }}`");
        let has_semi = self.eat(&TokenKind::Semicolon);
        if has_semi {
            self.skip_newlines();
        }
        let next = self.peek().clone();
        let cond = match next.kind {
            _ if !has_semi => {
                let message = format!("expected `{{`, or `;` and a condition, found {}", next.kind.describe());
                let help = match handler_in(value) {
                    Some(b) => format!("`else {b} {{ ... }}` handles an error, and the block of the `if` comes after it"),
                    None => format!("write `if let {name} = ... {{ ... }}` for a value that can be `none`, or {example}"),
                };
                self.error_with_help(message, next.span, help);
                return Err(());
            }
            TokenKind::Let => {
                let help = format!("put the first `let` in a line above, because only one fits in {example}");
                self.error_with_help("an `if` can only have one `let` before its condition", next.span, help);
                return self.parse_if_let(next.span);
            }
            TokenKind::LBrace => {
                let help = format!("write one, as in {example}, or leave out the `;` to ask if there is a value");
                self.error_with_help("expected a condition after this `;`, found `{`", next.span, help);
                // The rest can still be read.
                let end = first.span.end;
                Expr { kind: ExprKind::Literal(Literal::Bool(true)), span: Span::new(end, end) }
            }
            _ => self.parse_cond_expr("the condition")?,
        };
        self.parse_branches(cond.span, cond)
    }

    /// Parses the blocks of an `if` after its condition. The expression starts at `start`.
    fn parse_branches(&mut self, start: Span, cond: Expr) -> Result<Expr, ()> {
        let mut max_h = self.expr_height;
        self.skip_newlines();
        let then_branch = self.parse_block()?;
        max_h = max_h.max(self.expr_height);
        let mut end = then_branch.span;

        // Allow `else` on the same line or the next line after `}`.
        let has_else = if matches!(self.peek_kind(), TokenKind::Else) {
            true
        } else if matches!(self.peek_kind(), TokenKind::Newline)
            && matches!(self.peek_at(1).kind, TokenKind::Else)
        {
            self.bump();
            true
        } else {
            false
        };

        let else_branch = if has_else {
            self.bump(); // consume `else`
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::If) {
                self.enter_depth()?;
                let nested = self.parse_if_expr();
                self.depth -= 1;
                let nested = nested?;
                max_h = max_h.max(self.expr_height);
                end = nested.span;
                Some(Box::new(match nested.kind {
                    ExprKind::Block(block) => ElseBranch::Block(block),
                    _ => ElseBranch::If(nested),
                }))
            } else {
                let is_named = matches!(self.peek_kind(), TokenKind::Ident(_)) && matches!(self.peek_at(1).kind, TokenKind::LBrace);
                let name = is_named.then(|| self.expect_ident("the name of the error")).transpose()?;
                let block = self.parse_block()?;
                max_h = max_h.max(self.expr_height);
                end = block.span;
                Some(Box::new(match name {
                    Some(name) => ElseBranch::Named(name, block),
                    None => ElseBranch::Block(block),
                }))
            }
        } else {
            None
        };

        let h = max_h + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        Ok(Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_branch,
                else_branch,
            },
            span: start.merge(end),
        })
    }

    fn parse_when_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::When, "`when`")?.span;
        let scrutinee = self.parse_cond_expr(WHEN_VALUE)?;
        let mut max_h = self.expr_height;
        self.skip_newlines();
        let open = self.pos;
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();

        let mut arms = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
            && !self.depth_exceeded
        {
            if self.at_missing_brace() || self.is_past(open) {
                let span = start.merge(self.end_early(open));
                let scrutinee = Box::new(scrutinee);
                self.expr_height = max_h + 1;
                return Ok(Expr { kind: ExprKind::When { scrutinee, arms }, span });
            }
            if self.at_nested_fn() {
                self.skip_nested_fn();
                self.skip_separators();
                continue;
            }
            let before = self.pos;
            match self.parse_when_arm() {
                Ok(arm) => {
                    max_h = max_h.max(self.expr_height);
                    arms.push(arm);
                }
                Err(()) => {
                    if self.depth_exceeded {
                        break;
                    }
                    self.sync_stmt();
                    if self.pos == before
                        && !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
                    {
                        self.bump();
                    }
                }
            }
            self.skip_separators();
        }

        if self.depth_exceeded {
            return Err(());
        }

        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        let h = max_h + 1;
        self.check_expr_height(h)?;
        self.expr_height = h;
        Ok(Expr {
            kind: ExprKind::When {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: start.merge(end),
        })
    }

    fn parse_when_arm(&mut self) -> Result<WhenArm, ()> {
        let pattern = self.parse_pattern()?;
        let start = pattern.span();
        let mut others = Vec::new();
        self.skip_newlines();
        loop {
            let sign = self.peek().clone();
            match sign.kind {
                TokenKind::Pipe => {}
                TokenKind::PipePipe | TokenKind::Comma => {
                    let message = format!("expected `|` or `{{`, found {}", sign.kind.describe());
                    self.error_with_help(message, sign.span, "put `|` between the values of a `when` arm");
                }
                _ => break,
            }
            self.bump();
            self.skip_newlines();
            others.push(self.parse_pattern()?);
            self.skip_newlines();
        }
        if !others.is_empty()
            && let Some(Pattern::Wildcard(span)) = std::iter::once(&pattern).chain(&others).find(|p| matches!(p, Pattern::Wildcard(_)))
        {
            let help = "`_` matches every value, so leave out the others";
            self.error_with_help("`_` cannot be used with `|`", *span, help);
        }
        let body = self.parse_block()?;
        let arm_span = start.merge(body.span);
        Ok(WhenArm {
            pattern,
            others,
            body,
            span: arm_span,
        })
    }

    /// Parses a value in an arm of a `when`, or a range such as `'0'..='9'`.
    fn parse_pattern(&mut self) -> Result<Pattern, ()> {
        const HELP: &str = "write `_` for all other values";
        if let Some((dots, _)) = self.eat_dots() {
            self.error_with_help("a range in a `when` needs both ends", dots, HELP);
            return Err(());
        }
        let start = self.parse_pattern_value()?;
        let Some((dots, with_last)) = self.eat_dots() else {
            return Ok(start);
        };
        if matches!(self.peek_kind(), TokenKind::LBrace | TokenKind::Pipe) {
            self.error_with_help("a range in a `when` needs both ends", start.span().merge(dots), HELP);
            return Err(());
        }
        let end = self.parse_pattern_value()?;
        let span = start.span().merge(end.span());
        for end in [&start, &end] {
            if !matches!(end, Pattern::Literal { lit, .. } if *lit != Literal::None) && end.constant().is_none_or(|name| name == "_")
                && !matches!(end, Pattern::Variant { bindings, .. } if bindings.is_empty())
            {
                self.error_with_help("the end of a range is a number, a letter or a constant", end.span(), HELP);
                return Err(());
            }
        }
        if let (Pattern::Literal { lit: a, .. }, Pattern::Literal { lit: b, .. }) = (&start, &end) {
            self.check_letters(a, b, with_last, span);
        }
        Ok(Pattern::Range { start: Box::new(start), end: Box::new(end), with_last, span })
    }

    fn parse_pattern_value(&mut self) -> Result<Pattern, ()> {
        match self.peek_kind().clone() {
            TokenKind::Ident(s) if s == "_" => {
                let span = self.bump().span;
                Ok(Pattern::Wildcard(span))
            }
            TokenKind::Ident(_) => {
                let first = self.expect_ident("pattern name")?;
                let (mut module, mut qualifier, mut name) = (None, None, first);
                while module.is_none() && self.eat(&TokenKind::Dot) {
                    let next = self.expect_ident("variant name")?;
                    module = qualifier.replace(std::mem::replace(&mut name, next));
                }

                let mut bindings = Vec::new();
                let mut end = name.span;
                if self.eat(&TokenKind::LParen) {
                    while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                        bindings.push(self.expect_ident("pattern variable name")?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    end = self.expect(&TokenKind::RParen, "`,` or `)`")?.span;
                }

                let first = module.as_ref().or(qualifier.as_ref()).unwrap_or(&name);
                let start = first.span;
                Ok(Pattern::Variant {
                    module: module.map(Box::new),
                    qualifier,
                    name,
                    bindings,
                    constant: None,
                    span: start.merge(end),
                })
            }
            TokenKind::Minus => {
                let minus_span = self.bump().span;
                match self.peek_kind().clone() {
                    TokenKind::Int { value, suffix } => {
                        let lit_span = self.bump().span;
                        Ok(Pattern::Literal {
                            neg: true,
                            lit: Literal::Int { value, suffix },
                            span: minus_span.merge(lit_span),
                        })
                    }
                    TokenKind::Float { value, single, suffix } => {
                        let lit_span = self.bump().span;
                        Ok(Pattern::Literal {
                            neg: true,
                            lit: Literal::Float { value, single, suffix },
                            span: minus_span.merge(lit_span),
                        })
                    }
                    other => {
                        let span = self.peek().span;
                        self.error(
                            format!(
                                "expected integer or float literal after `-` in pattern, found {}",
                                other.describe()
                            ),
                            span,
                        );
                        Err(())
                    }
                }
            }
            TokenKind::Int { value, suffix } => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Int { value, suffix },
                    span,
                })
            }
            TokenKind::Float { value, single, suffix } => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Float { value, single, suffix },
                    span,
                })
            }
            TokenKind::Char(c) => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Char(c),
                    span,
                })
            }
            TokenKind::Str(s) => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Str(s),
                    span,
                })
            }
            TokenKind::True => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Bool(true),
                    span,
                })
            }
            TokenKind::False => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Bool(false),
                    span,
                })
            }
            TokenKind::None => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::None,
                    span,
                })
            }
            other => {
                let span = self.peek().span;
                self.error(
                    format!(
                        "expected pattern in `when` arm, found {}",
                        other.describe()
                    ),
                    span,
                );
                Err(())
            }
        }
    }
}

/// The parameter `clicked.data` of a C function.
fn c_part(of: Ident, part: Ident) -> Param {
    let (name, span) = (
        format!("{}.{}", of.name, part.name),
        of.span.merge(part.span),
    );
    Param {
        name: Ident::new(name, span),
        ty: TypeExpr {
            kind: TypeKind::CPart {
                of: Box::new(of),
                part: Box::new(part),
            },
            span,
        },
        from: Vec::new(),
        default: None,
        span,
    }
}

/// Finds each `clicked.data` in the type of a function that C gets. It is read as the type `data` of a module `clicked`.
fn parts_of_functions(params: &mut [Param]) {
    let names: Vec<String> = params.iter().map(|param| param.name.name.clone()).collect();
    for param in params {
        let mut ty = &mut param.ty.kind;
        while let TypeKind::Ref { inner, .. } | TypeKind::Optional(inner) = ty {
            ty = &mut inner.kind;
        }
        let TypeKind::Fn(f) = ty else { continue };
        for given in &mut f.params {
            let TypeKind::Qualified { module, item } = &given.ty.kind else {
                continue;
            };
            if let TypeKind::Named(part) = &item.kind
                && names.contains(&module.name)
            {
                given.ty.kind = TypeKind::CPart {
                    of: Box::new(module.clone()),
                    part: Box::new(Ident::new(part.clone(), item.span)),
                };
            }
        }
    }
}

fn is_assignable_place(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Ident(_)
            | ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                ..
            }
    )
}

/// `pub fn name`, without the rest of the declaration.
fn head(whole: Span, name: &Ident) -> Span {
    Span::new(whole.start, name.span.end)
}

fn item_head(item: &Item) -> Span {
    match item {
        Item::Struct(s) => head(s.span, &s.name),
        Item::Enum(e) => head(e.span, &e.name),
        Item::Fn(f) => head(f.span, &f.name),
        Item::Const(c) => head(c.span, &c.name),
        Item::Test(t) => head(t.span, &t.name),
        Item::Extern(e) => head(e.span, &e.header),
        Item::Trait(t) => head(t.span, &t.name),
        Item::Impl(i) => i.head(),
    }
}

/// The name in `a else name { .. }`, also if another `else` comes after it.
fn handler_in(value: &Expr) -> Option<&str> {
    match &value.kind {
        ExprKind::ElseBlock { binding: Some(name), .. } => Some(&name.name),
        ExprKind::ElseBlock { expr, .. } | ExprKind::ElseValue { expr, .. } => handler_in(expr),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer;

    fn parse_src(src: &str) -> Program {
        let tokens = lexer::lex(src).expect("lex should succeed");
        parse(&tokens).expect("parse should succeed")
    }

    fn parse_single_expr(expr_src: &str) -> Expr {
        let src = format!("fn f() {{\n    {expr_src}\n}}\n");
        let prog = parse_src(&src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        let StmtKind::Expr { expr, .. } = &f.body.stmts[0].kind else {
            panic!("expected expr stmt, got {:?}", f.body.stmts[0].kind);
        };
        expr.clone()
    }

    #[test]
    fn parses_type_precedence_and_optional_parens() {
        let src = r#"
struct Types {
    a: User?
    b: &Node?
    c: &mut Node?
    d: &(Node?)
    e: [&str: &mut Node?]
}
"#;
        let prog = parse_src(src);
        let Item::Struct(s) = &prog.items[0] else {
            panic!("expected struct");
        };
        assert_eq!(s.fields.len(), 5);

        // b: &Node? => Optional(Ref(false, Node))
        assert!(matches!(
            &s.fields[1].ty.kind,
            TypeKind::Optional(inner) if matches!(inner.kind, TypeKind::Ref { mutable: false, .. })
        ));
        // c: &mut Node? => Optional(Ref(true, Node))
        assert!(matches!(
            &s.fields[2].ty.kind,
            TypeKind::Optional(inner) if matches!(inner.kind, TypeKind::Ref { mutable: true, .. })
        ));
        // d: &(Node?) => Ref(false, Optional(Node))
        assert!(matches!(
            &s.fields[3].ty.kind,
            TypeKind::Ref { mutable: false, inner } if matches!(inner.kind, TypeKind::Optional(_))
        ));
        // e: [&str: &mut Node?] => Map(Ref(str), Optional(Ref(mut Node)))
        assert!(matches!(&s.fields[4].ty.kind, TypeKind::Map(_, _)));
    }

    #[test]
    fn cast_before_ternary_does_not_steal_question_mark() {
        let expr = parse_single_expr("x as int ? a : b");
        let ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } = expr.kind
        else {
            panic!("expected ternary, got {:?}", expr.kind);
        };
        assert!(matches!(
            cond.kind,
            ExprKind::Cast {
                ty: TypeExpr {
                    kind: TypeKind::Named(ref n),
                    ..
                },
                ..
            } if n == "int"
        ));
        assert!(matches!(then_expr.kind, ExprKind::Ident(ref s) if s == "a"));
        assert!(matches!(else_expr.kind, ExprKind::Ident(ref s) if s == "b"));
    }

    #[test]
    fn ternary_is_right_associative() {
        let expr = parse_single_expr("a ? 1 : b ? 2 : 3");
        let ExprKind::Ternary { else_expr, .. } = expr.kind else {
            panic!("expected outer ternary");
        };
        assert!(matches!(else_expr.kind, ExprKind::Ternary { .. }));
    }

    #[test]
    fn precedence_of_try_and_else() {
        // `try find_user(1) else default_user` -> ElseValue(Try(...), default_user)
        let e3 = parse_single_expr("try find_user(1) else default_user");
        assert!(matches!(
            e3.kind,
            ExprKind::ElseValue { ref expr, .. } if matches!(expr.kind, ExprKind::Try(_))
        ));
    }

    #[test]
    fn optional_semicolons_and_multi_stmt_lines() {
        let src = r#"
fn main() {
    let a = 1; let mut b = 2; b += a;
    let c = if b > 2 { 10 } else { 20 };
    print(c);
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 5);
    }

    #[test]
    fn cond_else_does_not_steal_if_brace() {
        let src = r#"
fn check(flag: bool?) {
    if flag else false {
        print("yes")
    }
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        let StmtKind::Expr { expr, .. } = &f.body.stmts[0].kind else {
            panic!("expected if expr");
        };
        let ExprKind::If {
            cond, then_branch, ..
        } = &expr.kind
        else {
            panic!("expected if");
        };
        assert!(matches!(cond.kind, ExprKind::ElseValue { .. }));
        assert_eq!(then_branch.stmts.len(), 1);
    }

    #[test]
    fn parses_lists_maps_ranges_unary_and_when() {
        let src = r#"
enum Mode {
    Fast
    Custom(level: u8)
}

fn demo(m: &Mode, p: &mut int) -> int fails &str {
    let empty_list: [int] = []
    let empty_map: [&str: int] = [:]
    let ages = ["alice": 30, "bob": 25]
    *p = ~(*p) & 0xFF
    for i in 0..10 {
        if i == 5 { break }
    }
    when m {
        Mode.Fast { return 1 }
        Custom(lvl) { return lvl as int }
        _ { fail "unreachable" }
    }
}
"#;
        let prog = parse_src(src);
        assert_eq!(prog.items.len(), 2);
        let Item::Fn(f) = &prog.items[1] else {
            panic!("expected fn");
        };
        assert!(f.return_type.is_some());
        assert!(f.error_type.is_some());
        assert_eq!(f.body.stmts.len(), 6);
    }

    #[test]
    fn parses_else_blocks() {
        let src = r#"
fn build() -> [int] {
    let kept: [int] = [1, 2, 3]
    let second = next else { return kept }
    let val = work() else err {
        print(err)
        return kept
    }
    return []
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 4);
    }

    /// The mistakes of a program as `kraken check` writes them.
    fn shown(src: &str) -> String {
        let errors = parse(&lexer::lex(src).expect("lexes")).expect_err("a mistake");
        let file = crate::span::SourceFile::new("main.kr", src);
        errors.iter().map(|e| e.render(&file)).collect::<Vec<_>>().join("\n\n")
    }

    #[test]
    fn an_unclosed_bracket_shows_where_it_was_opened() {
        assert_eq!(
            shown("fn main() {\n    let total = (1 + 2\n    print(total)\n}\n"),
            "error: unclosed `(`
 --> main.kr:3:5
  |
2 |     let total = (1 + 2
  |                 - opened here
3 |     print(total)
  |     ^^^^^ expected `)` before `print`"
        );
        assert_eq!(
            shown("fn main() {\n    print(1)\n"),
            "error: unclosed `{`
 --> main.kr:3:1
  |
1 | fn main() {
  |           - opened here
2 |     print(1)
3 |
  | ^ expected `}` before end of file"
        );
    }

    /// The messages of a program's mistakes, with where each one is and where its bracket was opened.
    fn places(src: &str) -> Vec<String> {
        let line = |at: usize| src[..at].matches('\n').count() + 1;
        let (_, errors) = parse_with_recovery(&lexer::lex(src).expect("lexes"));
        let show = |e: &Diagnostic| {
            let opened = e.labels.iter().find(|l| l.span != e.span);
            let opened = opened.map_or(String::new(), |l| format!(", from {}", line(l.span.start)));
            format!("{}: {}{opened}", line(e.span.start), e.message)
        };
        errors.iter().map(show).collect()
    }

    #[test]
    fn only_the_innermost_unclosed_bracket_is_shown() {
        assert_eq!(places("fn main() {\n    if true {\n        when 1 { _ {\n print(\n[1"), ["5: unclosed `[`, from 5"]);
        // At different places, each one is shown.
        let src = "fn a() {\n    let x = [1\n}\nfn b() {\n    print((2)\n}\n";
        assert_eq!(places(src), ["3: unclosed `[`, from 2", "6: unclosed `(`, from 5"]);
    }

    /// The next declaration is still read, so nothing else goes wrong because of the missing `}`.
    #[test]
    fn a_missing_brace_is_shown_at_the_next_declaration() {
        for (src, want) in [
            ("fn main() {\n    print(1)\n\nfn other() {}\n", "4: unclosed `{`, from 1"),
            ("fn main() {\n    print(1)\n\npub fn other() {}\n", "4: unclosed `{`, from 1"),
            ("fn main() {\n    print(1)\n\nstruct A { x: int }\nfn other() {}\n", "4: unclosed `{`, from 1"),
            ("fn main() {\n    let x =\n\nenum A { X }\nfn other() {}\n", "4: unclosed `{`, from 1"),
            ("fn main() {\n    let x = 1 1\nfn other() {}\n", "2: expected newline or `;` after statement, found integer literal"),
            // The `}` at the end closes another block than the one it was written for.
            ("fn main() {\n    if true {\n        print(1)\n}\n\nfn other() {}\n", "6: unclosed `{`, from 1"),
            ("fn main() {\n    if true {\n        print(1)\n\nfn other() {}\n}\n", "5: unclosed `{`, from 2"),
            ("struct S {\n    x: int\n    fn a(self) {\n    fn other(self) {}\n}\n", "4: unclosed `{`, from 3"),
            ("fn main() {\n    when 1 {\n        1 {}\n\nfn other() {}\n", "5: unclosed `{`, from 2"),
            ("fn main() {\n    print(if true {\n        1\n\nfn other() {}\n", "5: unclosed `{`, from 2"),
        ] {
            let found = places(src);
            assert_eq!(found[0], want, "{src}");
            let is_two = src.contains("1 1");
            assert_eq!(found.len(), if is_two { 2 } else { 1 }, "{src}: {found:?}");
            let (program, _) = parse_with_recovery(&lexer::lex(src).unwrap());
            assert!(program.format_tree().contains("Fn other("), "{src}");
        }
        // The mistake inside the `(` uses up a `}`, but the brackets still fit together after it.
        let src = "fn main() {\n    while true { f(g() else { break ) }\n}\nfn other() {}\n";
        let found = places(src);
        assert!(found.iter().all(|e| e.starts_with("2: ")), "{found:?}");
        // Each function here has its own missing `}`.
        let src = "fn a() {\n    print(1)\n\nfn b() {\n    print(1)\n\nfn c() {}\n";
        assert_eq!(places(src), ["4: unclosed `{`, from 1", "7: unclosed `{`, from 4"]);
    }

    #[test]
    fn mistakes_in_declarations_of_c() {
        let src = r#"extern "C" {
    fn a()
}
extern "D" from "x.h" {}
extern fn b()
extern "C" from "x.h" {
    struct S { .., n: i32 }
    struct Empty {}
    struct Own {
        n: i32
        fn len(&self) -> int { return 1 }
        pub: i32
        pub fn: i32
        pub other: i32
    }
    union U {}
}
extern "C" from "x.h" {
    fn c() { return }
}
extern "C" from "x.h" {
    fn d(p: *u8, ...) -> i32
}
extern "C" from "x.h" {
    let n = 1
}
extern "C" from "x.h" {
    fn e(n: i32) fails str
    fn f[T](t: T)
}
fn main() {}
"#;
        let want = r#"error: the C header is missing
 --> main.kr:1:12
  |
1 | extern "C" {
  |            ^
  = help: write `extern "C" from "stdio.h" { ... }`, so that the types can be checked

error: only functions of C can be declared here
 --> main.kr:4:8
  |
4 | extern "D" from "x.h" {}
  |        ^^^
  = help: write `extern "C" from "stdio.h" { ... }`

error: `extern` needs the language "C"
 --> main.kr:5:8
  |
5 | extern fn b()
  |        ^^
  = help: write `extern "C" from "stdio.h" { ... }`

error: `..` comes after the last field
 --> main.kr:7:16
  |
7 |     struct S { .., n: i32 }
  |                ^^

error: a struct of C needs a field between `{` and `}`
 --> main.kr:8:5
  |
8 |     struct Empty {}
  |     ^^^^^^^^^^^^^^^
  = help: write only `struct Empty` if the program doesn't need its fields

error: a struct of C has no functions
  --> main.kr:11:9
   |
11 |         fn len(&self) -> int { return 1 }
   |         ^^
   = help: write a function outside of the `extern` block that takes the struct

error: a field of a C struct can't be `pub`
  --> main.kr:13:9
   |
13 |         pub fn: i32
   |         ^^^
   = help: leave it out, because everything that can use the struct can use all fields

error: a field of a C struct can't be `pub`
  --> main.kr:14:9
   |
14 |         pub other: i32
   |         ^^^
   = help: leave it out, because everything that can use the struct can use all fields

error: a union of C needs a field between `{` and `}`
  --> main.kr:16:5
   |
16 |     union U {}
   |     ^^^^^^^^^^
   = help: write only `union U` if the program doesn't need its fields

error: a function of C has no body here
  --> main.kr:19:12
   |
19 |     fn c() { return }
   |            ^

error: a C function with `...` can't be called yet
  --> main.kr:22:18
   |
22 |     fn d(p: *u8, ...) -> i32
   |                  ^^
   = help: write a small C function with fixed parameters that calls it

error: expected `fn`, `struct`, `union` or `const`, found `let`
  --> main.kr:25:5
   |
25 |     let n = 1
   |     ^^^

error: a function of C has no `fails`
  --> main.kr:28:24
   |
28 |     fn e(n: i32) fails str
   |                        ^^^

error: a function of C has no type parameters
  --> main.kr:29:10
   |
29 |     fn f[T](t: T)
   |          ^"#;
        assert_eq!(shown(src), want);
    }

    #[test]
    fn a_function_inside_another_one_is_skipped() {
        for src in [
            "fn main() {\n    fn two(x: int) -> int { return x }\n    print(1)\n}\n",
            "fn main() {\n    let f = fn two(x: int) -> int { return x }\n    print(1)\n}\n",
            "fn main() {\n    when 1 {\n    fn two() {}\n    }\n    print(1)\n}\n",
        ] {
            let (program, errors) = parse_with_recovery(&lexer::lex(src).unwrap());
            assert_eq!(errors.len(), 1, "{src}: {errors:?}");
            assert_eq!(errors[0].message, "functions cannot be declared inside a function");
            assert_eq!(errors[0].help.as_deref(), Some("move `two` to the top level of the file"));
            assert!(program.format_tree().contains("Ident(print)"), "{src}");
        }
    }

    /// Every label, note and help of the first mistake. A label is shown as the text it is under.
    #[test]
    fn labels_and_help() {
        let shown = |src: &str| {
            let (_, errors) = parse_with_recovery(&lexer::lex(src).expect("lexes"));
            let e = errors.into_iter().next().unwrap_or_else(|| panic!("no error in {src}"));
            let labels = e.labels.iter().map(|l| format!("[{}] {}", &src[l.span.start..l.span.end], l.message));
            let notes = e.notes.iter().map(|n| format!("note: {n}"));
            let help = e.help.iter().map(|h| format!("help: {h}"));
            labels.chain(notes).chain(help).collect::<Vec<_>>().join("; ")
        };
        for (src, want) in [
            ("pub fn f() {}\nimport \"a\"", "[pub fn f] first declaration here"),
            (
                "import A, B from \"x\"",
                "help: wrap the names in braces, such as `import { Client, Headers } from \"http\"`",
            ),
            ("import net/http", "help: write `import \"net/...\"`"),
            ("import http", "help: write `import \"http\"` for a module, or `import http from \"module\"` for one item"),
            ("import A from x", "help: write `\"x\"`"),
            (
                "fn f() { if let a = 1; { g(a) } }",
                "help: write one, as in `if let a = ...; a < 50 { ... }`, or leave out the `;` to ask if there is a value",
            ),
            (
                "fn f() { if let a = 1, a < 5 { g(a) } }",
                "help: write `if let a = ... { ... }` for a value that can be `none`, or `if let a = ...; a < 50 { ... }`",
            ),
            (
                "fn f() { if let a = g() else b { a } }",
                "help: `else b { ... }` handles an error, and the block of the `if` comes after it",
            ),
            (
                "fn f() { if let a = 1; let b = 2; a < b {} }",
                "help: put the first `let` in a line above, because only one fits in `if let a = ...; a < 50 { ... }`",
            ),
            ("fn f() { while let a = g() {} }", "help: write `while true { let a = ... else { break }; ... }`"),
            (
                "fn f() { while let a = g(); a > 5 {} }",
                "help: write `while true { let a = ...; if ... { break }; ... }`",
            ),
            ("import A from 1", ""),
            ("auto fn close() {}", ""),
            ("enum E { A; auto fn close(self) {} }", ""),
            ("pub enum E {\n    A\n    auto fn close(self) {}\n}", "[enum E] enum defined here"),
            ("struct S {\n    fn a() {}\n    fn b() {}\n    x: int\n}", "[fn a] first method here"),
            ("enum E { pub A }", "note: variants always share the visibility of their enum"),
            ("struct S { fn f(self: int) {} }", "help: write `self`, `&self`, or `&mut self`"),
            ("fn f[T, U, T]() {}", "[T] first declared here"),
            ("struct S { a: fn(int)? }", "help: write `(fn(...))?`"),
            ("struct S { a: fn(a: int, str) }", "[str] unnamed here; [a: int] named here"),
            ("struct S { a: fn(int, b: str) }", "[b: str] named here; [int] unnamed here"),
            (
                "struct S { a: fn(&str) -> &str from b }",
                "[(&str)] parameters have no names; help: name the parameters, such as \
                 `fn(names: &[str], key: &str) -> &str from names`",
            ),
            (
                "struct S { a: fn() -> &str from b }",
                "help: name the parameters, such as `fn(names: &[str], key: &str) -> &str from names`",
            ),
            ("fn f() { g(f\"{}\") }", "help: put an expression inside `{}`, or write `{{}}` for literal braces"),
            (
                "fn f() { let g = fn(x: int) { x } }",
                "help: declare a named function instead, such as `fn double(x: int) -> int`, and pass its name here",
            ),
        ] {
            assert_eq!(shown(src), want, "{src}");
        }
    }

    #[test]
    fn a_bracket_that_is_closed_later_is_not_unclosed() {
        for (line, want) in [
            // Closed, but something else is wrong.
            ("print(a b)", "expected `,` or `)`, found `b`"),
            ("print((a b))", "expected `)`, found `b`"),
            ("let x = [(a), b c]", "expected `,` or `]`, found `c`"),
            ("print(f\"{a b}\")", "expected `}`, found `b`"),
            ("when a { 1 | _ {} }", "`_` cannot be used with `|`"),
            ("when a { _ | 1 {} }", "`_` cannot be used with `|`"),
            ("when a { 1 || 2 {} _ {} }", "expected `|` or `{`, found `||`"),
            ("when a { 1, 2 {} _ {} }", "expected `|` or `{`, found `,`"),
            ("when a { 1 | {} _ {} }", "expected pattern in `when` arm, found `{`"),
            // The brackets after it have their own ends, and `}` ends the whole block.
            ("print((a)", "unclosed `(`"),
            ("let x = [(a), b\n    print([a])", "unclosed `[`"),
            ("let x = [a, b)", "unclosed `[`"),
        ] {
            let src = format!("fn main() {{\n    {line}\n}}\n\nfn other(a: int) {{ print((a)) }}\n");
            let errors = parse(&lexer::lex(&src).expect("lexes")).expect_err(line);
            assert_eq!(errors[0].message, want, "{line}");
        }
    }

    #[test]
    fn recovers_and_reports_syntax_errors() {
        let src = r#"
struct Bad {
    x int
}

fn ok() {
    let = 5
    let y = 1 +
}
"#;
        let tokens = lexer::lex(src).expect("lex ok");
        let errs = parse(&tokens).expect_err("expected parse errors");
        assert!(errs.len() >= 2, "expected multiple recovered errors, got {errs:?}");
    }

    #[test]
    fn showcase_example_parses_cleanly() {
        let src = include_str!("../examples/showcase.kr");
        let tokens = lexer::lex(src).expect("showcase lex ok");
        let prog = parse(&tokens).expect("showcase parse ok");
        // 3 structs + 1 enum + 6 fns = 10 top-level items
        assert_eq!(prog.items.len(), 10);
        let tree = prog.format_tree();
        assert!(tree.contains("Fn parse_users"));
        assert!(tree.contains("Ternary(?:)"));
    }

    #[test]
    fn bad_top_level_block_does_not_infinite_loop() {
        // Bare top-level `foo {`
        let tokens = lexer::lex("foo {\n  let x = 1\n}\nfn ok() {}\n").unwrap();
        let (prog, errs) = parse_with_recovery(&tokens);
        assert!(!errs.is_empty());
        assert!(
            prog.items
                .iter()
                .any(|i| matches!(i, Item::Fn(f) if f.name.name == "ok")),
            "expected recovery to parse `fn ok`, got {prog:?}"
        );

        // Broken fn header followed by a block inside its body
        let tokens2 = lexer::lex("fn main( {\n  {\n    let x = 1\n  }\n}\nfn after() {}\n")
            .unwrap();
        let (prog2, errs2) = parse_with_recovery(&tokens2);
        assert!(!errs2.is_empty());
        assert!(
            prog2
                .items
                .iter()
                .any(|i| matches!(i, Item::Fn(f) if f.name.name == "after")),
            "expected recovery to parse `fn after`, got {prog2:?}"
        );
    }

    #[test]
    fn blocks_inside_parens_parse_multi_statement_bodies() {
        let src = r#"
fn demo(a: bool) {
    print(if a {
        foo()
        bar()
    } else {
        baz()
        qux()
    })
    g(h() else {
        log()
        return
    })
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 2);
    }

    #[test]
    fn error_messages_use_readable_token_descriptions() {
        let tokens = lexer::lex("struct Bad {\n  struct: int\n}\n").unwrap();
        let errs = parse(&tokens).unwrap_err();
        assert!(errs[0].message.contains("found `struct`"), "got: {}", errs[0].message);
        assert!(!errs[0].message.contains("kw("), "got: {}", errs[0].message);

        let tokens2 = lexer::lex("fn f() {\n  let x =\n}\n").unwrap();
        let errs2 = parse(&tokens2).unwrap_err();
        assert!(
            errs2[0].message.contains("found `}`") || errs2[0].message.contains("found end of line"),
            "got: {}",
            errs2[0].message
        );
        assert!(!errs2[0].message.contains("NEWLINE"), "got: {}", errs2[0].message);

        let tokens3 = lexer::lex("struct Bad {\n  x y\n}\n").unwrap();
        let errs3 = parse(&tokens3).unwrap_err();
        assert!(errs3[0].message.contains("found `y`"), "got: {}", errs3[0].message);
        assert!(!errs3[0].message.contains("ident("), "got: {}", errs3[0].message);
    }

    #[test]
    fn sync_stmt_skips_balanced_braces_in_bad_if_and_when() {
        let src = r#"
fn main(x: int) {
    if a b {
        print(1)
    }
    when x {
        1 + 2 {
            print(2)
        }
        0 {
            print(0)
        }
    }
    print(3)
}
"#;
        let tokens = lexer::lex(src).unwrap();
        let (prog, errs) = parse_with_recovery(&tokens);
        assert_eq!(errs.len(), 2, "expected only 2 errors (no cascade), got {errs:?}");
        assert_eq!(prog.items.len(), 1);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn main");
        };
        // `when` and trailing `print(3)` should still be parsed inside `fn main`.
        assert_eq!(f.body.stmts.len(), 2);
    }

    #[test]
    fn negative_number_patterns_in_when() {
        let src = r#"
fn sign(x: int, y: float) -> int {
    when x {
        -1 { return -1 }
        0 { return 0 }
        _ { return 1 }
    }
    when y {
        -2.5 { return 2 }
        _ { return 0 }
    }
}
"#;
        let prog = parse_src(src);
        let tree = prog.format_tree();
        assert!(tree.contains("Arm -1"));
        assert!(tree.contains("Arm -2.5"));
    }

    #[test]
    fn deep_nesting_reports_error_instead_of_stack_overflow() {
        let cases = [
            format!("fn deep() {{ let x = {}1{} }}\n", "(".repeat(20_000), ")".repeat(20_000)),
            format!("fn deep() {} {}\n", "{".repeat(20_000), "}".repeat(20_000)),
            format!("fn deep(x: {}int{}) {{}}\n", "[".repeat(20_000), "]".repeat(20_000)),
            format!("fn deep(x: {}int) {{}}\n", "&".repeat(20_000)),
        ];

        for src in cases {
            let tokens = lexer::lex(&src).unwrap();
            let errs = parse(&tokens).expect_err("expected depth limit error");
            assert!(
                errs.iter().any(|d| d.message.contains("nested too deeply (limit is 128)")),
                "got {errs:?}"
            );
        }
    }

    #[test]
    fn rejects_non_place_assignment_targets() {
        let tokens = lexer::lex("fn f() {\n  1 + 2 = 3\n  foo() = 1\n}\n").unwrap();
        let errs = parse(&tokens).expect_err("expected invalid assignment target errors");
        assert_eq!(errs.len(), 2, "got {errs:?}");
        assert!(errs.iter().all(|d| d.message.contains("cannot assign to this expression")));

        // Valid places still parse cleanly
        parse_src("fn ok(p: &mut int) {\n  *p = 42\n  u.age = 1\n  xs[0] += 2\n}\n");
    }

    #[test]
    fn multiline_leading_dot_method_chains() {
        let src = r#"
fn chain(line: &str) -> &str {
    let name = line
        // strip whitespace
        .trim()
        .slice(0, 5) else line
    if line
        .trim()
        .len() > 0 {
        return name
    }
    return line
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 3);
        let StmtKind::Let { value, .. } = &f.body.stmts[0].kind else {
            panic!("expected let");
        };
        assert!(matches!(value.kind, ExprKind::ElseValue { .. }));

        // Standalone leading `.` after `return` must NOT attach to `return`
        let bad = lexer::lex("fn bad() {\n  return\n  .foo\n}\n").unwrap();
        assert!(parse(&bad).is_err());
    }

    #[test]
    fn parses_fixed_array_types_and_repeat_literals() {
        let src = r#"
struct Grid {
    cells: [[u8; 4]; 3]
    empty: [int; 0]
}

fn demo(p: &mut [int; 4]?) {
    let a: [int; 3] = [1, 2, 3]
    let b = [0u8; 256]
    let c = [0; 4usize]
}
"#;
        let prog = parse_src(src);
        let Item::Struct(s) = &prog.items[0] else {
            panic!("expected struct");
        };
        assert!(matches!(
            s.fields[0].ty.kind,
            TypeKind::Array { len: ArrayLen::Number(3), .. }
        ));
        assert!(matches!(
            s.fields[1].ty.kind,
            TypeKind::Array { len: ArrayLen::Number(0), .. }
        ));

        let Item::Fn(f) = &prog.items[1] else {
            panic!("expected fn");
        };
        assert!(matches!(
            f.params[0].ty.kind,
            TypeKind::Optional(ref inner)
                if matches!(
                    inner.kind,
                    TypeKind::Ref {
                        mutable: true,
                        inner: ref arr
                    } if matches!(arr.kind, TypeKind::Array { len: ArrayLen::Number(4), .. })
                )
        ));
        let StmtKind::Let { value, .. } = &f.body.stmts[1].kind else {
            panic!("expected let");
        };
        assert!(matches!(value.kind, ExprKind::ArrayRepeat { len: ArrayLen::Number(256), .. }));

        // The checker works out all others, see lengths_refused.txt.
        for bad in ["fn f() { let a = [0; 999999999] }", "fn f() { let a = [0; ] }", "fn f() { let a: [int; let] = [] }"] {
            let tokens = lexer::lex(bad).unwrap();
            assert!(parse(&tokens).is_err(), "expected error for `{bad}`");
        }
    }

    #[test]
    fn imports_and_pub() {
        let prog = parse_src(
            r#"
import "http"
import "net/http" as web
import Client from "http"
import Client as HttpClient from "http"
import { Client, Headers } from "http"
import {
    Client as C,
    Headers,
} from "http"

pub struct User {
    pub name: str
    age: int

    pub fn new() -> User { return User(name: str(""), age: 0) }
    fn grow(&mut self) {}
}
pub enum Status { Ok, Failed(int) }
fn go(c: &http.Client, s: http.Stack[int, web.User]?) -> web.User {
    when s {
        web.Status.Failed(n) {}
        Status.Ok {}
    }
}
"#,
        );
        let show = |i: &Import| {
            let alias = |a: &Option<Ident>| a.as_ref().map_or(String::new(), |a| format!(" as {}", a.name));
            match &i.kind {
                ImportKind::Module { alias: a } => format!("{}{}", i.path.name, alias(a)),
                ImportKind::Names { names, braces } => {
                    let names = names.iter().map(|n| format!("{}{}", n.name.name, alias(&n.alias)));
                    format!("{} {braces} {}", i.path.name, names.collect::<Vec<_>>().join(", "))
                }
            }
        };
        let shown: Vec<String> = prog.imports.iter().map(show).collect();
        let want = [
            "http",
            "net/http as web",
            "http false Client",
            "http false Client as HttpClient",
            "http true Client, Headers",
            "http true Client as C, Headers",
        ];
        assert_eq!(shown, want);

        let Item::Struct(user) = &prog.items[0] else {
            panic!("expected struct");
        };
        assert!(user.is_pub);
        assert_eq!(user.fields.iter().map(|f| f.is_pub).collect::<Vec<_>>(), [true, false]);
        assert_eq!(user.methods.iter().map(|f| f.is_pub).collect::<Vec<_>>(), [true, false]);
        assert!(matches!(&prog.items[1], Item::Enum(e) if e.is_pub));
        let Item::Fn(go) = &prog.items[2] else {
            panic!("expected fn");
        };
        assert!(!go.is_pub);
        let text = prog.format_tree();
        assert!(text.contains("Fn go(c: &http.Client, s: http.Stack[int, web.User]?) -> web.User"));
        assert!(text.contains("Arm web.Status.Failed(n)"));
        assert!(text.contains("Arm Status.Ok"));
    }

    #[test]
    fn wrong_imports_and_pub() {
        for (src, want) in [
            ("import http", "expected a quoted module path after `import`"),
            ("import net/http", "module path must be in quotes"),
            ("import A, B from \"x\"", "multiple imports must be wrapped in `{ }`"),
            ("import A from x", "module path must be in quotes"),
            ("import { } from \"x\"", "empty import list"),
            ("import { A }", "expected `from` and a module, found end of file"),
            ("import { A, B", "unclosed `{`"),
            ("import { A B } from \"a\"", "expected `,` or `}`, found `B`"),
            ("import \"a\" as \"b\"", "expected a name after `as`"),
            ("fn f() {}\nimport \"a\"", "`import` must come before any declarations"),
            ("pub import \"a\"", "`pub` goes before a `struct`"),
            ("enum E { pub A }", "enum variants cannot be marked `pub`"),
            ("struct A { pub x int\n pub y: int }\npub fn g() {}", "expected `:`, found `int`"),
        ] {
            let (_, found) = parse_with_recovery(&lexer::lex(src).unwrap());
            assert_eq!(found.len(), 1, "expected one error for `{src}`, found {found:?}");
            assert!(found[0].message.contains(want), "`{src}` gave `{}`", found[0].message);
        }
    }

    /// Only a function can say what a type parameter is if nothing else decides it.
    #[test]
    fn defaults_of_type_parameters() {
        let (program, found) = parse_with_recovery(&lexer::lex("fn f[A, B = [int], C, D: Shape = m.Json]() {}").unwrap());
        assert!(found.is_empty(), "{found:?}");
        let Some(Item::Fn(f)) = program.items.first() else {
            panic!("it is one function");
        };
        assert_eq!(f.type_params.len(), 4);
        assert_eq!(f.type_defaults.iter().map(|(i, _)| *i).collect::<Vec<usize>>(), [1, 3]);
        assert_eq!(f.type_limits.iter().map(|(i, _)| *i).collect::<Vec<usize>>(), [3]);

        let not_here = "only a type parameter of a function can have a default";
        for (src, want) in [
            ("struct Box[T = int] { x: T }", not_here),
            ("enum Tree[A, T = int] { Leaf(x: T), Other(a: A) }", not_here),
            ("fn f[T = ]() {}", "expected type, found `]`"),
            ("struct Box[T: Shape = Circle] { x: T }", not_here),
            ("fn f[T = int: Shape]() {}", "expected `,` or `]`, found `:`"),
            ("fn f[T = 5]() {}", "expected type, found integer literal"),
        ] {
            assert_eq!(first_error(src), want, "{src}");
        }
    }

    /// Only an index can leave out an end of a range.
    #[test]
    fn open_ranges_are_only_for_an_index() {
        for ok in ["xs[1..]", "xs[..3]", "xs[..]", "xs[a + 1..][..b]", "&xs[1..]", "xs[1..].len()"] {
            let src = format!("fn main() {{ print({ok}) }}");
            assert!(parse_with_recovery(&lexer::lex(&src).unwrap()).1.is_empty(), "{ok}");
        }
        let refused = [
            ("let r = 1..;", "expected expression, found `;`"),
            ("for i in 1.. { print(i) }", "expected `{`, found `}`"),
            ("let r = [1..];", "expected `,` or `]`, found `..`"),
            ("go(|x| -> int { return x })", "a closure has no written result"),
            ("go(|x, 1| x)", "expected parameter name, found integer literal"),
            ("go(|x x)", "expected `,` or `|`, found `x`"),
        ];
        for (body, want) in refused {
            assert_eq!(first_error(&format!("fn main() {{ {body} }}")), want, "{body}");
        }
    }

    /// A line that starts with an operator that can't begin a value, after a line with a value, was probably meant as the
    /// end of that line. The changes put the operator there.
    #[test]
    fn a_line_that_starts_with_an_operator_between_values() {
        let joined = |src: &str| {
            let (_, errors) = parse_with_recovery(&lexer::lex(src).expect("lexes"));
            let first = errors.first().unwrap_or_else(|| panic!("no error in {src}"));
            let mut out = src.to_string();
            let mut change = first.change.clone();
            change.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
            change.iter().for_each(|(span, new)| out.replace_range(span.start..span.end, new));
            (first.message.clone(), first.help.clone().unwrap_or_default(), out, errors.len())
        };
        for (before, line, after) in [
            ("let x = a", "+ b", "let x = a +\n    b"),
            ("x = f(a)", "&& b", "x = f(a) &&\n    b"),
            ("return a", "== b", "return a ==\n    b"),
            ("let x = c", "? 1 : 2", "let x = c ?\n    1 : 2"),
            ("fail a", "/ 2", "fail a /\n    2"),
        ] {
            let src = format!("fn main() {{\n{before}\n    {line}\n}}");
            let op = line.split(' ').next().unwrap();
            let (message, help, out, count) = joined(&src);
            assert_eq!(message, format!("a line can't start with `{op}`"), "{src}");
            assert_eq!(help, format!("to go on with the line before, put the `{op}` at its end"), "{src}");
            assert_eq!(out, format!("fn main() {{\n{after}\n}}"), "{src}");
            assert_eq!(count, 1, "{src}");
        }
        // After a `;` or a block, the same error, but nothing to copy. Two such lines are two errors.
        for (src, count) in [
            ("fn main() {\nlet x = a;\n    + b\n}", 1),
            ("fn main() {\nlet x = if c { 1 } else { 2 }\n    + b\n}", 1),
            ("fn main() {\nlet x = a\n    + b\n    + c\n}", 2),
        ] {
            let (_, errors) = parse_with_recovery(&lexer::lex(src).expect("lexes"));
            assert_eq!(errors.iter().filter(|e| e.message == "a line can't start with `+`").count(), count, "{src}");
            assert!(count == 2 || errors[0].change.is_empty(), "{src}");
        }
        // The line before can start with an operator too, with one that can begin a value: the checker says that it goes
        // on with the line before it. `? a` and `: b` on lines of their own are one error, and so is a line that goes on
        // in brackets.
        for (lines, op, after) in [
            ("let y = a\n    - b\n    + c", "+", "let y = a\n    - b +\n    c"),
            ("let y = a\n    * b\n    && c", "&&", "let y = a\n    * b &&\n    c"),
            ("let y = a\n    || b > 1\n    && c", "&&", "let y = a\n    || b > 1 &&\n    c"),
            ("let x = c\n    ? 1\n    : 2", "?", "let x = c ?\n    1\n    : 2"),
            ("let x = c\n    ? 1 : 2\n    + 3", "?", "let x = c ?\n    1 : 2\n    + 3"),
            ("let ok = a\n    && xs.any(|x| {\n        return x > 1\n    })", "&&", "let ok = a &&\n    xs.any(|x| {\n        return x > 1\n    })"),
        ] {
            let (message, _, out, count) = joined(&format!("fn main() {{\n{lines}\n}}"));
            assert_eq!(message, format!("a line can't start with `{op}`"), "{lines}");
            assert_eq!(out, format!("fn main() {{\n{after}\n}}"), "{lines}");
            assert_eq!(count, 1 + usize::from(lines.ends_with("+ 3")), "{lines}");
        }
        // After a line without a value, and for an operator that can begin one, the errors stay as they were.
        assert_eq!(first_error("fn main() {\nprint(a)\n    + b\n}"), "expected expression, found `+`");
        assert_eq!(first_error("fn main() {\nprint(a)\n    - b\n    + c\n}"), "expected expression, found `+`");
        // In a condition, the line goes on there: one error, and the rest is read as if the operator were at the end of
        // the line before.
        for (lines, what, op, after) in [
            ("if a > 1\n    || b {\n    }", "the condition", "||", "if a > 1 ||\n    b {\n    }"),
            ("if a > 1\n    && b\n    && c {\n    }", "the condition", "&&", "if a > 1 &&\n    b\n    && c {\n    }"),
            ("while a\n    - b > 1 {\n    }", "the condition", "-", "while a -\n    b > 1 {\n    }"),
            ("if a\n    - b > 1 {\n    }", "the condition", "-", "if a -\n    b > 1 {\n    }"),
            ("if a\n    * b > (c\n    - 1) {\n    }", "the condition", "*", "if a *\n    b > (c\n    - 1) {\n    }"),
            ("if a\n    & b == 1 {\n    }", "the condition", "&", "if a &\n    b == 1 {\n    }"),
            ("for x in xs\n    + ys {\n    }", "what the `for` goes through", "+", "for x in xs +\n    ys {\n    }"),
            ("when a\n    + 1 {\n        2 { }\n    }", "the value of the `when`", "+", "when a +\n    1 {\n        2 { }\n    }"),
        ] {
            let (message, help, out, count) = joined(&format!("fn main() {{\n{lines}\n}}"));
            assert_eq!(message, format!("{what} ends on the line before the `{op}`"), "{lines}");
            assert_eq!(help, format!("to go on with the line before, put the `{op}` at its end"), "{lines}");
            assert_eq!(out, format!("fn main() {{\n{after}\n}}"), "{lines}");
            assert_eq!(count, 1 + usize::from(lines.contains("&& c")), "{lines}");
        }
        // `-`, `*`, `&`, `|` and `||` can also begin a statement of a block whose `{` was forgotten. Without a `{` after what
        // follows them, and for `-1 { ... }` after a `when`, the error stays the one about the `{`.
        for lines in [
            "if a > 1\n    *m = 3\n    }",
            "if a > 1\n    *m += 1\n    }",
            "if b {\n    } else if a > 1\n    *m = 3\n    }",
            "for x in &mut ys\n    *x += 1\n    }",
            "while a\n    -b.go()\n    }",
            "let y = if t\n    -1\n    } else { 2 }",
            "when a\n    -1 { return 0 }\n    2 { return 3 }\n    }",
            "if a\n    &b == c\n    print(a)\n    }",
            "if a\n    || b == c\n    print(a)\n    }",
        ] {
            let error = first_error(&format!("fn main() {{\n{lines}\n}}"));
            assert!(error.starts_with("expected `{`, found `"), "{lines}: {error}");
        }
        // A left-out line whose brackets don't match ends at the end of its first line.
        let (_, errors) = parse_with_recovery(&lexer::lex("fn main() {\nlet y = a\n    + (b\n}").expect("lexes"));
        assert_eq!(errors.iter().map(|e| &e.message[..]).collect::<Vec<_>>(), ["a line can't start with `+`"]);
        let (_, errors) = parse_with_recovery(&lexer::lex("fn main() {\nlet x = c\n    + 1\n    : 2\n}").expect("lexes"));
        assert!(errors.len() > 1 && errors[0].message == "a line can't start with `+`", "{errors:?}");
        assert!(parse_with_recovery(&lexer::lex("fn main() {\nlet x = a\n    - b\n}").unwrap()).1.is_empty());
    }

    fn first_error(src: &str) -> String {
        let (_, errors) = parse_with_recovery(&lexer::lex(src).expect("lexes"));
        let first = errors.first().unwrap_or_else(|| panic!("no error in {src}"));
        first.message.clone()
    }

    /// `if let x = f(); x < 50 { .. }` gives the same tree as `{ let x = f(); if x < 50 { .. } }`.
    #[test]
    fn if_with_a_variable() {
        let tree = |body: &str| parse_src(&format!("fn main() {{\n{body}\n}}")).format_tree();
        for (short, long) in [
            ("if let x = f(); x < 50 { g(x) }", "{ let x = f(); if x < 50 { g(x) } }"),
            (
                "if let mut x: u8 = f(1) else { return };\n\n x > 1 && x < 5 { g(x) }\nelse if x > 3 { h() } else { 2 }",
                "{ let mut x: u8 = f(1) else { return }; if x > 1 && x < 5 { g(x) } else if x > 3 { h() } else { 2 } }",
            ),
            (
                "let a = 1 + if let x = 1; x < 5 { 1 } else if let y = 3; x < y { 2 } else { 3 }",
                "let a = 1 + { let x = 1; if x < 5 { 1 } else { let y = 3; if x < y { 2 } else { 3 } } }",
            ),
        ] {
            assert_eq!(tree(short), tree(long), "{short}");
        }
    }

    /// `if let x = f() { .. }`, which is true if there is a value.
    #[test]
    fn if_there_is_a_value() {
        let program = |body: &str| parse_src(&format!("fn main() {{\n{body}\n}}"));
        let tree = |body: &str| program(body).format_tree();
        assert_eq!(tree("if let x = f() { g(x) } else { h() }"), tree("if let x = f()\n{ g(x) }\nelse { h() }"));
        let both = tree("if let mut x: u8 = f() else g() { g(x) } else if let y = f(); y < 3 { g(y) } else if let z = &y { g(z) }");
        for part in ["LetMut x: u8 =", "ElseValue", "Let y =", "Let z ="] {
            assert!(both.contains(part), "{part}: {both}");
        }
        // The `let` is the condition, and its place ends with the value.
        let src = "if let x = f(1) { g(x) }";
        let Item::Fn(main) = &program(src).items[0] else {
            panic!("expected `main`");
        };
        let StmtKind::Expr { expr, .. } = &main.body.stmts[0].kind else {
            panic!("expected an `if`");
        };
        let ExprKind::If { cond, .. } = &expr.kind else {
            panic!("expected an `if`");
        };
        assert!(matches!(&cond.kind, ExprKind::Let { name, .. } if name.name == "x"));
        let start = "fn main() {\n".len();
        assert_eq!(&src[cond.span.start - start..cond.span.end - start], "let x = f(1)");
    }

    #[test]
    fn ranges_with_their_end() {
        let tree = |body: &str| parse_src(&format!("fn main() {{\n{body}\n}}")).format_tree();
        assert_ne!(tree("for i in 0..=n { }"), tree("for i in 0..n { }"));
        for (short, long) in [
            ("for i in a + 1..=b * 2 { }", "for i in (a + 1)..=(b * 2) { }"),
            ("for i in 0 ..=\n 9 { }", "for i in 0..=9 { }"),
            ("f(xs[a..=b + 1])", "f(xs[a..=(b + 1)])"),
            ("f(xs[..=b])", "f(xs[..= b])"),
            ("when n { -5..=-1 | 3..4 { } _ { } }", "when n { -5 ..= -1 | 3 .. 4 { } _ { } }"),
        ] {
            assert_eq!(tree(short), tree(long), "{short}");
        }
        let both = "a range in a `when` needs both ends";
        let end = "the end of a range is a number, a letter or a constant";
        for (body, want, help) in [
            ("for c in 'a'..'z' { }", "`..` leaves out the end, so `'z'` isn't in `'a'..'z'`", "write `'a'..='z'`"),
            ("when c { '0'..'9' { } _ { } }", "`..` leaves out the end, so `'9'` isn't in `'0'..'9'`", "write `'0'..='9'`"),
            ("when c { 3.. { } _ { } }", both, "write `_` for all other values"),
            ("when c { 1 | ..=3 { } _ { } }", both, "write `_` for all other values"),
            ("when c { 3..=_ { } _ { } }", end, "write `_` for all other values"),
            ("when c { A(n)..=3 { } _ { } }", end, "write `_` for all other values"),
            ("when c { 1..=none { } _ { } }", end, "write `_` for all other values"),
            ("f(xs[1..=])", "`..=` needs an end", "write `..` to go on until the last one"),
            ("f(xs[..=])", "`..=` needs an end", "write `..` to go on until the last one"),
            ("for i in 0...9 { }", "there is no `...`", "write `..=` for a range with its end, or `..` for one without it"),
            ("for i in 0..<9 { }", "there is no `..<`", "write `..`, which leaves out the end"),
        ] {
            let src = format!("fn main() {{ {body} }}");
            let (_, errors) = parse_with_recovery(&lexer::lex(&src).expect("lexes"));
            assert_eq!((&*errors[0].message, errors[0].help.as_deref()), (want, Some(help)), "{body}");
            assert_eq!(errors.len(), 1, "{body}: {errors:?}");
        }
    }

    /// The value in front of the block of an `if`, `while`, `for` or `when` can have an `else` with a block of its own.
    #[test]
    fn an_else_in_front_of_a_block() {
        let tree = |body: &str| parse_src(&format!("fn main() {{\n{body}\n}}")).format_tree();
        for (short, long) in [
            ("if f() else { 0 } == 0 { g() }", "if (f() else { 0 }) == 0 { g() }"),
            ("if f() else _ { 0 } == 0 { g() } else { h() }", "if (f() else _ { 0 }) == 0 { g() } else { h() }"),
            ("while f() else { break } { g() }", "while (f() else { break }) { g() }"),
            ("for x in f() else err { g({ 1 }); [] } { h(x) }", "for x in (f() else err { g({ 1 }); [] }) { h(x) }"),
            ("when f() else err { g(err) } { 1 { } _ { } }", "when (f() else err { g(err) }) { 1 { } _ { } }"),
            // Only one block: it belongs to the `if`, and `b` is a value.
            ("if a else b { g() }", "if (a else b) { g() }"),
            ("if a else b { g() }\n{ h() }", "if (a else b) { g() }\n{ h() }"),
            ("if a else b { g() } else { h() }", "if (a else b) { g() } else { h() }"),
            ("while a else b { if c { g() } }", "while (a else b) { if c { g() } }"),
        ] {
            assert_eq!(tree(short), tree(long), "{short}");
        }
        for (body, word) in [("if f() else err { 0 } == 0 { g() }", "if"), ("while f() else err { 0 } == 0 { g() }", "while")] {
            let src = format!("fn main() {{ {body} }}");
            let (_, errors) = parse_with_recovery(&lexer::lex(&src).expect("lexes"));
            assert_eq!(errors[0].message, format!("expected the end of the `{word}`, found `==`"));
            let help = format!("if `err` is the error, put it in parentheses: `{word} (... else err {{ ... }}) == ...`");
            assert_eq!(errors[0].help.as_deref(), Some(&help[..]));
        }
    }

    #[test]
    fn if_with_a_variable_and_a_mistake() {
        for (body, want) in [
            ("if let x = f(); { g(x) }", "expected a condition after this `;`, found `{`"),
            ("if let x = f()", "expected `{`, or `;` and a condition, found end of line"),
            ("if let x = f() x < 3 { g(x) }", "expected `{`, or `;` and a condition, found `x`"),
            ("if let x = f() else y { g(x) } else { h() }", "expected `{`, or `;` and a condition, found end of line"),
            ("if let x = f(); let y = 4; x < y { g(x) }", "an `if` can only have one `let` before its condition"),
            ("while let x = f(); x < 50 { g(x) }", "a `while` can't have a `let`"),
            ("while let x = f() { g(x) }", "a `while` can't have a `let`"),
        ] {
            let src = format!("fn main() {{\n    {body}\n    g(5)\n}}\n");
            let (program, errors) = parse_with_recovery(&lexer::lex(&src).expect("lexes"));
            let messages: Vec<&str> = errors.iter().map(|e| &e.message[..]).collect();
            assert_eq!(messages, [want], "{body}");
            let Item::Fn(main) = &program.items[0] else {
                panic!("expected `main`");
            };
            // The editor still knows the variable, and what comes after.
            let is_known = program.format_tree().contains("Let x");
            assert_eq!(is_known, body.starts_with("if"), "{body}");
            assert!(src[main.body.stmts.last().expect("a statement").span.start..].starts_with("g(5)"));
        }
    }

    #[test]
    fn function_types() {
        for ty in [
            "fn()",
            "fn(i64, &str) -> bool fails str",
            "fn(names: &[str], key: &str) -> &str from names",
            "fn(out: &mut [&str] from a, b, a: &str, b: S) fails &str from a, b.text",
            "fn(fn(a: &str) -> &str from a, i64) -> fn(i64) -> bool?",
            "(fn(i64) -> i64)?",
            "(&fn())?",
            "&fn(i64) -> i64",
            "[fn(i64)]",
            "[str: http.Handler[fn(i64)]]",
        ] {
            // A comma after the type belongs to what is around it.
            let program = parse_src(&format!("fn f(a: {ty}, b: int) -> {ty} {{}}\nstruct S {{ a: {ty}, b: int }}"));
            let tree = program.format_tree();
            assert!(tree.contains(&format!("Fn f(a: {ty}, b: int) -> {ty}\n")), "{ty}: {tree}");
            assert!(tree.contains(&format!("    a: {ty}\n    b: int\n")), "{ty}: {tree}");
        }
        // `x as fn() -> int ? a : b` is a ternary.
        assert!(matches!(parse_single_expr("x as fn(int) -> int ? a : b").kind, ExprKind::Ternary { .. }));
        assert!(matches!(parse_single_expr("Stack[fn(int)].new()").kind, ExprKind::Call { .. }));
        for (ty, want) in [
            ("fn(int)?", "optional function types need parentheses"),
            ("fn(a: int, int)", "cannot mix named and unnamed parameters in a function type"),
            ("fn(&str) -> &str from a", "`from` requires named parameters in a function type"),
        ] {
            assert_eq!(first_error(&format!("struct S {{ a: {ty} }}")), want);
        }
    }

    #[test]
    fn formatted_text() {
        let parts = |src: &str| match parse_single_expr(src).kind {
            ExprKind::Format(parts) => parts,
            other => panic!("{src}: {other:?}"),
        };
        assert!(parts(r#"f"""#).is_empty());
        let all = parts(r#"f"a{b}{c ? 1 : 2}{f"{d:.2}"}{ {1} }{n:04x}""#);
        assert!(matches!(&all[0], FormatPart::Text(t) if t == "a"));
        let kind = |i: usize| match &all[i] {
            FormatPart::Value { expr, .. } => &expr.kind,
            FormatPart::Text(t) => panic!("{t}"),
        };
        assert!(matches!(kind(1), ExprKind::Ident(_)));
        assert!(matches!(kind(2), ExprKind::Ternary { .. }));
        assert!(matches!(kind(3), ExprKind::Format(_)));
        assert!(matches!(kind(4), ExprKind::Block(_)));
        assert!(matches!(
            &all[5],
            FormatPart::Value {
                spec: Some((FormatSpec::Hex { upper: false, zero_width: 4 }, _)),
                ..
            }
        ));
        for (src, want) in [
            (r#"f"{}""#, "empty `{}` in formatted text"),
            (r#"f"{a:.99}""#, "float precision `99` is too large (maximum is 15)"),
            (r#"f"{a:bogus}""#, "invalid format specifier `bogus`"),
            (r#"f"{a b}{c}""#, "expected `}`, found `b`"),
        ] {
            // The mistake doesn't spread to what comes after the text.
            let src = format!("fn f() {{\n    g({src}, 1)\n    h()\n}}\n");
            let (program, errors) = parse_with_recovery(&lexer::lex(&src).expect("lexes"));
            assert_eq!(errors.len(), 1, "{src}: {errors:?}");
            assert!(errors[0].message.contains(want), "`{src}` gave `{}`", errors[0].message);
            assert!(program.format_tree().contains("Ident(h)"), "{src}");
        }
    }

    #[test]
    fn auto_goes_before_close() {
        let program = parse_src("struct F {\n    auto: int\n\n    pub auto fn close(self) {}\n    fn auto(self) {}\n}");
        let Item::Struct(s) = &program.items[0] else {
            panic!("a struct");
        };
        assert_eq!(s.fields.len(), 1);
        assert_eq!(s.methods.iter().map(|m| (m.is_pub, m.is_auto)).collect::<Vec<_>>(), [(true, true), (false, false)]);
        for (src, want) in [
            ("auto fn close() {}", "only a struct can have an `auto fn close(self)`"),
            ("enum E { A; auto fn close(self) {} }", "only a struct can have an `auto fn close(self)`"),
            ("struct S { auto fn stop(self) {} }", "only `close` can be declared `auto`"),
            ("struct S { auto pub fn close(self) {} }", "`pub` goes before `auto`"),
            ("fn f() { let g = fn(x: int) { x } }", "anonymous functions are not supported"),
        ] {
            assert_eq!(first_error(src), want);
        }
    }

    #[test]
    fn contextual_top_level_const_keeps_const_usable_as_ident() {
        assert_eq!(TokenKind::keyword("const"), None);
        let program = parse_src(
            "const MAX = 100\npub const VERSION: &str = \"0.1.0\";\nstruct S { const: int }\nfn const(const: int) -> int { let const = const + MAX; return const }\n",
        );
        assert_eq!(program.items.len(), 4);
        assert!(matches!(&program.items[0], Item::Const(c) if !c.is_pub && c.name.name == "MAX" && c.ty.is_none()));
        assert!(matches!(&program.items[1], Item::Const(c) if c.is_pub && c.name.name == "VERSION" && c.ty.is_some()));
        assert!(matches!(&program.items[2], Item::Struct(s) if s.fields[0].name.name == "const"));
        assert!(matches!(&program.items[3], Item::Fn(f) if f.name.name == "const"));
    }

    #[test]
    fn contextual_top_level_test_keeps_test_usable_as_ident() {
        assert_eq!(TokenKind::keyword("test"), None);
        let program = parse_src(
            "fn test(test: int) -> int { let test = test + 1; return test }\ntest \"basic\" {\n    assert(test(1) == 2)\n}\n",
        );
        assert_eq!(program.items.len(), 2);
        assert!(matches!(&program.items[0], Item::Fn(f) if f.name.name == "test"));
        assert!(matches!(&program.items[1], Item::Test(t) if t.name.name == "basic"));
        assert_eq!(first_error("pub test \"nope\" {}"), "tests cannot be declared `pub`");
        assert_eq!(
            first_error("test f\"bad\" {}"),
            "test name must be a plain string literal, not formatted text"
        );
    }
}
