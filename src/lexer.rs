use crate::parser;
use crate::span::{Diagnostic, Span};
use crate::token::{FloatSuffix, IntSuffix, Token, TokenKind};

mod invisible;

pub use invisible::{Repair, all_mistakes, is_invisible, made_visible, repair, to_show};

/// Tokenizes Kraken source text, returning all tokens on success or the diagnostics to show on failure.
pub fn lex(src: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let (tokens, diagnostics) = lex_with_recovery(src);
    if diagnostics.is_empty() {
        Ok(tokens)
    } else {
        let repair = repair(src, &diagnostics);
        Err(to_show(diagnostics, &parser::parse_with_recovery(&tokens).1, &repair))
    }
}

/// Tokenizes Kraken source text while collecting any diagnostics without aborting on the first error.
pub fn lex_with_recovery(src: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut lexer = Lexer::new(src);
    lexer.run();
    invisible::find_direction_marks(src, &lexer.tokens, &mut lexer.diagnostics);
    (lexer.tokens, lexer.diagnostics)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delimiter {
    Paren,
    Bracket,
    Brace,
    /// Formatted text, and where its `f"` is.
    Text(usize),
    /// A value in formatted text: where its `{` is, and how many unmatched `?`
    /// have appeared at depth 0 inside it.
    Value(usize, usize),
}

const QUOTES: &str = "\"\"\"";

/// Text between two `"""` that is being read. There is at most one: a value in formatted text ends
/// with its line, so no other can start inside it.
struct Block<'a> {
    /// Where its first `"""` starts, or the `f` before it.
    start: usize,
    /// The spaces and tabs before its last `"""`. They are taken off every line.
    indent: &'a str,
    /// Where its last `"""` is, if that is on a line of its own.
    end: Option<usize>,
    /// The first line that doesn't start with `indent`.
    short_line: Option<Span>,
    /// A mistake about its `"""` is reported already.
    is_reported: bool,
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    delimiters: Vec<Delimiter>,
    block: Option<Block<'a>>,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        let start_pos = if src.starts_with('\u{FEFF}') { 3 } else { 0 };
        Self {
            src,
            bytes: src.as_bytes(),
            pos: start_pos,
            delimiters: Vec::new(),
            block: None,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_byte_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn bump_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn eat_byte(&mut self, expected: u8) -> bool {
        if self.peek_byte() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn push(&mut self, kind: TokenKind, start: usize, end: usize) {
        self.tokens.push(Token::new(kind, Span::new(start, end)));
    }

    fn push_newline(&mut self, start: usize, end: usize) {
        if matches!(
            self.delimiters.last(),
            Some(Delimiter::Paren | Delimiter::Bracket)
        ) {
            return;
        }
        let should_emit = match self.tokens.last() {
            None => false,
            Some(tok) => tok.kind != TokenKind::Newline,
        };
        if should_emit {
            self.push(TokenKind::Newline, start, end);
        }
    }

    /// Closes a `(` or `[`. One inside formatted text can't close one outside of it.
    fn close_delimiter(&mut self, expected: Delimiter) {
        let is_value = |d: &Delimiter| matches!(d, Delimiter::Value(..));
        let from = self.delimiters.iter().rposition(is_value).map_or(0, |i| i + 1);
        if let Some(idx) = self.delimiters[from..].iter().rposition(|&d| d == expected) {
            self.delimiters.truncate(from + idx);
        }
    }

    /// Closes the last `{`. Returns true if it started a value in formatted text.
    fn close_brace(&mut self) -> bool {
        let is_brace = |d: &Delimiter| matches!(d, Delimiter::Brace | Delimiter::Value(..));
        let Some(idx) = self.delimiters.iter().rposition(is_brace) else {
            return false;
        };
        let closed = self.delimiters[idx];
        self.delimiters.truncate(idx);
        closed != Delimiter::Brace
    }

    fn error(&mut self, message: impl Into<String>, start: usize, end: usize) {
        self.diagnostics
            .push(Diagnostic::error(message, Span::new(start, end)));
    }

    fn error_with_help(&mut self, message: impl Into<String>, start: usize, end: usize, help: &str) {
        let problem = Diagnostic::error(message, Span::new(start, end));
        self.diagnostics.push(problem.with_help(help));
    }

    fn run(&mut self) {
        while !self.is_eof() {
            let start = self.pos;
            let b = self.bytes[self.pos];

            match b {
                // Horizontal whitespace
                b' ' | b'\t' => {
                    self.pos += 1;
                }
                // Newlines (`\n` or `\r\n`)
                b'\r' | b'\n' if self.value_start().is_some() => self.end_text_early(),
                b'\r' => {
                    self.pos += 1;
                    if self.peek_byte() == Some(b'\n') {
                        self.pos += 1;
                        self.push_newline(start, self.pos);
                    }
                }
                b'\n' => {
                    self.pos += 1;
                    self.push_newline(start, self.pos);
                }

                // Comments or `/` / `/=`
                b'/' => {
                    if self.peek_byte_at(1) == Some(b'/') {
                        self.skip_line_comment();
                    } else if self.peek_byte_at(1) == Some(b'*') {
                        self.skip_block_comment();
                    } else {
                        self.pos += 1;
                        if self.eat_byte(b'=') {
                            self.push(TokenKind::SlashEq, start, self.pos);
                        } else {
                            self.push(TokenKind::Slash, start, self.pos);
                        }
                    }
                }

                // Formatted text
                b'f' if self.peek_byte_at(1) == Some(b'"') => self.start_text(),

                // Identifiers and keywords
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.lex_ident_or_keyword(),

                // Numeric literals
                b'0'..=b'9' => self.lex_number(),

                // String literals
                b'"' if self.at_block(0) => self.lex_block(),
                b'"' => self.lex_string(),

                // Char literals
                b'\'' => self.lex_char(),

                // Grouping (delimiter stack: `(` and `[` suppress newlines; `{` re-enables them)
                b'(' => {
                    self.pos += 1;
                    self.delimiters.push(Delimiter::Paren);
                    self.push(TokenKind::LParen, start, self.pos);
                }
                b')' => {
                    self.pos += 1;
                    self.close_delimiter(Delimiter::Paren);
                    self.push(TokenKind::RParen, start, self.pos);
                }
                b'[' => {
                    self.pos += 1;
                    self.delimiters.push(Delimiter::Bracket);
                    self.push(TokenKind::LBracket, start, self.pos);
                }
                b']' => {
                    self.pos += 1;
                    self.close_delimiter(Delimiter::Bracket);
                    self.push(TokenKind::RBracket, start, self.pos);
                }
                b'{' => {
                    self.pos += 1;
                    self.delimiters.push(Delimiter::Brace);
                    self.push(TokenKind::LBrace, start, self.pos);
                }
                b'}' => {
                    self.pos += 1;
                    self.push(TokenKind::RBrace, start, self.pos);
                    if self.close_brace() {
                        self.lex_text();
                    }
                }

                // Punctuation and operators
                b',' => {
                    self.pos += 1;
                    self.push(TokenKind::Comma, start, self.pos);
                }
                b':' => {
                    if let Some(Delimiter::Value(_, ternaries)) = self.delimiters.last_mut() {
                        if *ternaries > 0 {
                            *ternaries -= 1;
                            self.pos += 1;
                            self.push(TokenKind::Colon, start, self.pos);
                        } else {
                            self.lex_format_spec();
                        }
                    } else {
                        self.pos += 1;
                        self.push(TokenKind::Colon, start, self.pos);
                    }
                }
                b';' => {
                    self.pos += 1;
                    self.push(TokenKind::Semicolon, start, self.pos);
                }
                b'?' => {
                    if let Some(Delimiter::Value(_, ternaries)) = self.delimiters.last_mut() {
                        *ternaries += 1;
                    }
                    self.pos += 1;
                    self.push(TokenKind::Question, start, self.pos);
                }
                b'~' => {
                    self.pos += 1;
                    self.push(TokenKind::Tilde, start, self.pos);
                }
                b'.' => {
                    self.pos += 1;
                    if self.eat_byte(b'.') {
                        let kind = if self.eat_byte(b'=') { TokenKind::DotDotEq } else { TokenKind::DotDot };
                        self.push(kind, start, self.pos);
                    } else {
                        self.push(TokenKind::Dot, start, self.pos);
                    }
                }
                b'+' => {
                    self.pos += 1;
                    if self.eat_byte(b'=') {
                        self.push(TokenKind::PlusEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Plus, start, self.pos);
                    }
                }
                b'-' => {
                    self.pos += 1;
                    if self.eat_byte(b'>') {
                        self.push(TokenKind::Arrow, start, self.pos);
                    } else if self.eat_byte(b'=') {
                        self.push(TokenKind::MinusEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Minus, start, self.pos);
                    }
                }
                b'*' => {
                    self.pos += 1;
                    if self.eat_byte(b'=') {
                        self.push(TokenKind::StarEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Star, start, self.pos);
                    }
                }
                b'%' => {
                    self.pos += 1;
                    if self.eat_byte(b'=') {
                        self.push(TokenKind::PercentEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Percent, start, self.pos);
                    }
                }
                b'^' => {
                    self.pos += 1;
                    if self.eat_byte(b'=') {
                        self.push(TokenKind::CaretEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Caret, start, self.pos);
                    }
                }
                b'&' => {
                    self.pos += 1;
                    if self.eat_byte(b'&') {
                        self.push(TokenKind::AmpAmp, start, self.pos);
                    } else if self.eat_byte(b'=') {
                        self.push(TokenKind::AmpEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Amp, start, self.pos);
                    }
                }
                b'|' => {
                    self.pos += 1;
                    if self.eat_byte(b'|') {
                        self.push(TokenKind::PipePipe, start, self.pos);
                    } else if self.eat_byte(b'=') {
                        self.push(TokenKind::PipeEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Pipe, start, self.pos);
                    }
                }
                b'=' => {
                    self.pos += 1;
                    if self.eat_byte(b'=') {
                        self.push(TokenKind::EqEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Eq, start, self.pos);
                    }
                }
                b'!' => {
                    self.pos += 1;
                    if self.eat_byte(b'=') {
                        self.push(TokenKind::BangEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Bang, start, self.pos);
                    }
                }
                b'<' => {
                    self.pos += 1;
                    if self.eat_byte(b'<') {
                        if self.eat_byte(b'=') {
                            self.push(TokenKind::LtLtEq, start, self.pos);
                        } else {
                            self.push(TokenKind::LtLt, start, self.pos);
                        }
                    } else if self.eat_byte(b'=') {
                        self.push(TokenKind::LtEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Lt, start, self.pos);
                    }
                }
                b'>' => {
                    self.pos += 1;
                    if self.eat_byte(b'>') {
                        if self.eat_byte(b'=') {
                            self.push(TokenKind::GtGtEq, start, self.pos);
                        } else {
                            self.push(TokenKind::GtGt, start, self.pos);
                        }
                    } else if self.eat_byte(b'=') {
                        self.push(TokenKind::GtEq, start, self.pos);
                    } else {
                        self.push(TokenKind::Gt, start, self.pos);
                    }
                }

                // Unknown character
                _ => {
                    let ch = self.bump_char().unwrap();
                    match invisible::diagnose(self.src, start, ch) {
                        Some(problem) => {
                            self.pos = problem.span.end;
                            self.diagnostics.push(problem);
                        }
                        None if ch == '#' => {
                            let found = Diagnostic::error("unexpected character `#`", Span::new(start, self.pos));
                            self.diagnostics.push(found.with_help("a comment starts with `//`").with_change(Span::new(start, self.pos), "//"));
                        }
                        None => self.error(format!("unexpected character `{ch}`"), start, self.pos),
                    }
                }
            }
        }

        if self.value_start().is_some() {
            self.end_text_early();
        }
        let end = self.src.len();
        self.push(TokenKind::Eof, end, end);
    }

    // --- formatted text ---

    fn start_text(&mut self) {
        let start = self.pos;
        let is_block = self.at_block(1);
        self.pos += if is_block { 4 } else { 2 }; // `f"""` or `f"`
        self.push(TokenKind::FStart, start, self.pos);
        self.delimiters.push(Delimiter::Text(start));
        if is_block {
            self.open_block(start);
        }
        self.lex_text();
    }

    /// Reads formatted text up to its next value, or to its end.
    fn lex_text(&mut self) {
        let start = self.pos;
        let mut out = String::new();
        let is_block = self.block.as_ref().is_some_and(|b| self.delimiters.last() == Some(&Delimiter::Text(b.start)));
        if is_block && self.tokens.last().is_some_and(|t| t.kind == TokenKind::FStart) {
            self.first_line();
        }
        while let Some(ch) = self.peek_char() {
            let at = self.pos;
            let doubled = self.peek_byte_at(1) == Some(ch as u8);
            match ch {
                '{' | '}' if doubled => {
                    self.pos += 2;
                    out.push(ch);
                }
                '{' => {
                    self.push_text(out, start);
                    self.pos += 1;
                    self.push(TokenKind::LBrace, at, self.pos);
                    self.delimiters.push(Delimiter::Value(at, 0));
                    return;
                }
                '}' => {
                    self.pos += 1;
                    let help = "write `}}` for a literal `}`";
                    self.error_with_help("unmatched `}` in formatted text", at, self.pos, help);
                }
                '"' if !is_block || self.at_quotes(0) => {
                    self.push_text(out, start);
                    self.pos += if is_block { QUOTES.len() } else { 1 };
                    self.push(TokenKind::FEnd, at, self.pos);
                    self.delimiters.pop();
                    if is_block {
                        self.close_block(at);
                    }
                    return;
                }
                '\n' | '\r' if is_block => self.next_line(&mut out),
                '\n' | '\r' => break,
                '\\' if !is_block && self.at_cut_escape() => {
                    self.lex_escape();
                    self.push_text(out, start);
                    self.close_text();
                    return;
                }
                '\\' => out.extend(self.lex_escape()),
                _ => {
                    self.bump_char();
                    out.push(ch);
                }
            }
        }

        self.push_text(out, start);
        if is_block {
            self.unclosed_block("unclosed formatted text");
        } else if let Some(Delimiter::Text(from)) = self.delimiters.last().copied() {
            self.error("unclosed formatted text", from, self.pos);
        }
        self.close_text();
    }

    fn push_text(&mut self, text: String, start: usize) {
        if self.pos > start {
            self.push(TokenKind::FText(text), start, self.pos);
        }
    }

    /// Reads a format specifier `:spec` up to the closing `}` of a formatted-text value.
    fn lex_format_spec(&mut self) {
        let start = self.pos;
        self.pos += 1; // `:`
        let spec_start = self.pos;
        while let Some(b) = self.peek_byte() {
            if matches!(b, b'}' | b'\n' | b'\r') {
                break;
            }
            self.pos += 1;
        }
        if self.peek_byte() == Some(b'}') {
            let spec = self.src[spec_start..self.pos].to_string();
            self.push(TokenKind::FSpec(spec), start, self.pos);
        } else {
            self.end_text_early();
        }
    }

    /// Where the value in formatted text starts that is being read, if any.
    fn value_start(&self) -> Option<usize> {
        self.delimiters.iter().rev().find_map(|d| match d {
            Delimiter::Value(start, _) => Some(*start),
            _ => None,
        })
    }

    /// The line ends inside a value.
    fn end_text_early(&mut self) {
        if let Some(start) = self.value_start() {
            let help = "add `}`, or write `{{` for a literal `{`";
            self.error_with_help("unclosed `{` in formatted text", start, start + 1, help);
        }
        if self.is_eof() {
            self.block = None;
        }
        self.close_text();
    }

    /// Closes everything that is open since the outermost formatted text, so the tokens after a
    /// mistake still fit together. Text between two `"""` goes on with its next line instead.
    fn close_text(&mut self) {
        let is_text = |d: &Delimiter| matches!(d, Delimiter::Text(_));
        let outermost = self.delimiters.iter().position(is_text).unwrap_or(self.delimiters.len());
        let from = outermost + usize::from(self.block.is_some());
        for open in self.delimiters.split_off(from).into_iter().rev() {
            let kind = match open {
                Delimiter::Paren => TokenKind::RParen,
                Delimiter::Bracket => TokenKind::RBracket,
                Delimiter::Brace | Delimiter::Value(..) => TokenKind::RBrace,
                Delimiter::Text(_) => TokenKind::FEnd,
            };
            self.push(kind, self.pos, self.pos);
        }
        if self.block.is_some() {
            self.lex_text();
        }
    }

    // --- text between two `"""` ---

    fn at_quotes(&self, offset: usize) -> bool {
        self.bytes[self.pos + offset..].starts_with(QUOTES.as_bytes())
    }

    /// True if text over several lines starts `offset` bytes from here.
    fn at_block(&self, offset: usize) -> bool {
        self.at_quotes(offset) && self.value_start().is_none()
    }

    fn lex_block(&mut self) {
        let start = self.pos;
        self.pos += QUOTES.len();
        self.open_block(start);
        self.first_line();
        let mut out = String::new();
        while let Some(ch) = self.peek_char() {
            match ch {
                '"' if self.at_quotes(0) => {
                    let end = self.pos;
                    self.pos += QUOTES.len();
                    self.push(TokenKind::Str(out), start, self.pos);
                    self.close_block(end);
                    return;
                }
                '\n' | '\r' => self.next_line(&mut out),
                '\\' => out.extend(self.lex_escape()),
                _ => {
                    self.bump_char();
                    out.push(ch);
                }
            }
        }
        self.push(TokenKind::Str(out), start, self.pos);
        self.unclosed_block("unclosed string");
    }

    /// Looks for the end of the text that starts here, because every line depends on the spaces there.
    fn open_block(&mut self, start: usize) {
        let lines = self.src[self.pos..].split(['\n', '\r']).skip(1);
        let last = lines.map(|line| (line, spaces(line))).find(|(line, n)| line[*n..].starts_with(QUOTES));
        let (indent, end) = match last {
            Some((line, n)) => (&line[..n], Some(line.as_ptr() as usize - self.src.as_ptr() as usize + n)),
            None => ("", None),
        };
        self.block = Some(Block { start, indent, end, short_line: None, is_reported: false });
    }

    /// Goes from the first `"""` to the line after it.
    fn first_line(&mut self) {
        let line = self.rest_of_line();
        let from = self.pos + spaces(line);
        if from == self.pos + line.len() {
            self.pos = from;
            self.next_line(&mut String::new());
            return;
        }
        let end = line.find(QUOTES).map_or(line.len(), |n| if n > spaces(line) { n } else { line.len() });
        let help = "put the text on the lines between the two `\"\"\"`";
        let end = self.pos + end;
        self.error_with_help("the text must start on the line after `\"\"\"`", from, end, help);
        self.block.as_mut().unwrap().is_reported = true;
    }

    /// Goes to the next line of the text, or to the `"""` that ends it. The line break before that
    /// one isn't part of the text.
    fn next_line(&mut self, out: &mut String) {
        if !self.is_eof() {
            self.pos += if self.src[self.pos..].starts_with("\r\n") { 2 } else { 1 };
        }
        let line = self.rest_of_line();
        let start = self.pos;
        let from = start + spaces(line);
        if line[from - start..].starts_with(QUOTES) {
            self.pos = from;
            return;
        }
        out.push('\n');
        let block = self.block.as_mut().unwrap();
        if line.starts_with(block.indent) {
            self.pos += block.indent.len();
            return;
        }
        self.pos = from;
        if from < start + line.len() && block.short_line.is_none() {
            block.short_line = Some(Span::new(from, start + line.trim_end().len()));
        }
    }

    /// Reports what is wrong with the text that ends with the `"""` at `end`.
    fn close_block(&mut self, end: usize) {
        let block = self.block.take().unwrap();
        if block.is_reported {
            return;
        }
        let quotes = Span::new(end, end + QUOTES.len());
        let problem = if block.end != Some(end) {
            let help = r#"move it to the next line, or write `\"""` if it is part of the text"#;
            Diagnostic::error("the closing `\"\"\"` must be on its own line", quotes).with_help(help)
        } else if let Some(line) = block.short_line {
            let before = self.src[..line.start].rfind(['\n', '\r']).map_or(0, |n| n + 1);
            let message = if block.indent.starts_with(&self.src[before..line.start]) {
                "this line is indented less than the closing `\"\"\"`"
            } else {
                "this line is not indented with the same spaces and tabs as the closing `\"\"\"`"
            };
            let label = "the spaces before this are removed from every line";
            Diagnostic::error(message, line).with_label(quotes, label)
        } else {
            return;
        };
        self.diagnostics.push(problem);
    }

    fn unclosed_block(&mut self, message: &str) {
        let block = self.block.take().unwrap();
        if !block.is_reported {
            let quotes = self.src[block.start..].find(QUOTES).unwrap() + QUOTES.len();
            self.error(message, block.start, block.start + quotes);
        }
    }

    fn rest_of_line(&self) -> &'a str {
        self.src[self.pos..].split(['\n', '\r']).next().unwrap()
    }

    fn skip_line_comment(&mut self) {
        self.pos += 2; // consume `//`
        while let Some(b) = self.peek_byte() {
            if b == b'\n' || b == b'\r' {
                break;
            }
            self.pos += 1;
        }
    }

    fn skip_block_comment(&mut self) {
        let start = self.pos;
        self.pos += 2; // consume `/*`
        let mut depth = 1usize;

        while !self.is_eof() && depth > 0 {
            if self.peek_byte() == Some(b'/') && self.peek_byte_at(1) == Some(b'*') {
                self.pos += 2;
                depth += 1;
            } else if self.peek_byte() == Some(b'*') && self.peek_byte_at(1) == Some(b'/') {
                self.pos += 2;
                depth -= 1;
            } else {
                self.bump_char();
            }
        }

        if depth > 0 {
            self.error("unclosed block comment", start, self.pos);
        }
        if self.src[start..self.pos].contains(['\n', '\r']) && self.value_start().is_some() {
            self.end_text_early();
        }
    }

    fn lex_ident_or_keyword(&mut self) {
        let start = self.pos;
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        let kind = TokenKind::keyword(text).unwrap_or_else(|| TokenKind::Ident(text.to_string()));
        self.push(kind, start, self.pos);
    }

    fn lex_number(&mut self) {
        let start = self.pos;

        // Check radix prefix: 0x / 0b / 0o
        if self.peek_byte() == Some(b'0') {
            match self.peek_byte_at(1) {
                Some(b'x' | b'X') => {
                    self.lex_radix_int(start, 16);
                    return;
                }
                Some(b'b' | b'B') => {
                    self.lex_radix_int(start, 2);
                    return;
                }
                Some(b'o' | b'O') => {
                    self.lex_radix_int(start, 8);
                    return;
                }
                _ => {}
            }
        }

        // Decimal integer or float
        let mut digits = String::new();
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_digit() {
                digits.push(b as char);
                self.pos += 1;
            } else if b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }

        let mut is_float = false;

        // Fractional part: `.` followed by an ASCII digit (preserves `0..5` and `10.abs()`).
        if self.peek_byte() == Some(b'.')
            && self.peek_byte_at(1).is_some_and(|b| b.is_ascii_digit())
        {
            is_float = true;
            digits.push('.');
            self.pos += 1;
            while let Some(b) = self.peek_byte() {
                if b.is_ascii_digit() {
                    digits.push(b as char);
                    self.pos += 1;
                } else if b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        // Scientific exponent: `e`/`E` followed by optional `+`/`-` and digits.
        if matches!(self.peek_byte(), Some(b'e' | b'E')) {
            is_float = true;
            digits.push('e');
            self.pos += 1;
            if let Some(sign @ (b'+' | b'-')) = self.peek_byte() {
                digits.push(sign as char);
                self.pos += 1;
            }
            let exp_start = digits.len();
            while let Some(b) = self.peek_byte() {
                if b.is_ascii_digit() {
                    digits.push(b as char);
                    self.pos += 1;
                } else if b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if digits.len() == exp_start {
                self.error("expected digits in float exponent", start, self.pos);
                return;
            }
        }

        // Optional numeric suffix (e.g. `255u8`, `100i32`, `1.0f32`, `10f64`)
        let suffix_text = self.lex_optional_suffix();

        if is_float {
            let suffix = match suffix_text {
                None => None,
                Some(s) => match FloatSuffix::from_str(s) {
                    Some(fs) => Some(fs),
                    None => {
                        let help = "valid float suffixes are `f32` and `f64`";
                        let message = format!("unknown float suffix `{s}`");
                        self.error_with_help(message, self.pos - s.len(), self.pos, help);
                        return;
                    }
                },
            };
            self.push_float(&digits, suffix, start);
            return;
        }

        // Decimal digits with a float suffix (e.g. `10f32`) become a float literal.
        if let Some(s) = suffix_text
            && let Some(fs) = FloatSuffix::from_str(s)
        {
            self.push_float(&digits, Some(fs), start);
            return;
        }

        let suffix = match suffix_text {
            None => None,
            Some(s) => match IntSuffix::from_str(s) {
                Some(is) => Some(is),
                None => {
                    let help = "valid suffixes are `i8`..`i128`, `isize`, `u8`..`u128`, `usize`, `f32`, and `f64`";
                    let message = format!("unknown integer suffix `{s}`");
                    self.error_with_help(message, self.pos - s.len(), self.pos, help);
                    return;
                }
            },
        };

        match digits.parse::<u128>() {
            Ok(value) => self.push(TokenKind::Int { value, suffix }, start, self.pos),
            Err(_) => self.error("integer literal does not fit in 128 bits", start, self.pos),
        }
    }

    fn push_float(&mut self, digits: &str, suffix: Option<FloatSuffix>, start: usize) {
        let (Ok(value), Ok(single)) = (digits.parse::<f64>(), digits.parse::<f32>()) else {
            return self.error("invalid floating-point literal", start, self.pos);
        };
        if !value.is_finite() || (suffix == Some(FloatSuffix::F32) && !single.is_finite()) {
            return self.float_too_large(suffix, start);
        }
        self.push(TokenKind::Float { value, single, suffix }, start, self.pos);
    }

    fn float_too_large(&mut self, suffix: Option<FloatSuffix>, start: usize) {
        let ty = if suffix == Some(FloatSuffix::F32) { "f32" } else { "f64" };
        self.error(format!("float literal is too large for `{ty}`"), start, self.pos);
    }

    fn lex_radix_int(&mut self, start: usize, radix: u32) {
        self.pos += 2; // skip `0x`, `0b`, or `0o`
        let prefix = &self.src[start..self.pos];
        let mut value: u128 = 0;
        let mut digit_count = 0usize;
        let mut overflow = false;

        // For hex (`radix == 16`), stop before a type suffix like `i32`/`u8` ONLY when
        // the letter is not a valid hex digit (`i`, `u`) — note `f` IS a hex digit so
        // `0xFF` is pure hex; users write `0xFF_u8` or `0xFFu8` cleanly because `u` and `i`
        // are not hex digits.
        while let Some(b) = self.peek_byte() {
            if b == b'_' {
                self.pos += 1;
                continue;
            }
            let ch = b as char;
            if let Some(d) = ch.to_digit(radix) {
                digit_count += 1;
                if !overflow {
                    match value
                        .checked_mul(radix as u128)
                        .and_then(|v| v.checked_add(d as u128))
                    {
                        Some(next) => value = next,
                        None => overflow = true,
                    }
                }
                self.pos += 1;
            } else if b.is_ascii_digit() {
                // Invalid digit for this radix (e.g. `0b102` or `0o89`).
                let at = self.pos;
                while self
                    .peek_byte()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    self.pos += 1;
                }
                let kind = if radix == 2 { "a binary" } else { "an octal" };
                self.error(format!("`{ch}` is not {kind} digit"), at, at + 1);
                return;
            } else {
                break;
            }
        }

        if digit_count == 0 {
            self.error(format!("expected digits after `{prefix}`"), start, self.pos);
            return;
        }

        let suffix_text = self.lex_optional_suffix();
        let suffix = match suffix_text {
            None => None,
            Some(s) => match IntSuffix::from_str(s) {
                Some(is) => Some(is),
                None => {
                    let help = "valid integer suffixes are `i8`..`i128`, `isize`, `u8`..`u128`, and `usize`";
                    let message = format!("unknown integer suffix `{s}`");
                    self.error_with_help(message, self.pos - s.len(), self.pos, help);
                    return;
                }
            },
        };

        if overflow {
            self.error("integer literal does not fit in 128 bits", start, self.pos);
            return;
        }

        self.push(TokenKind::Int { value, suffix }, start, self.pos);
    }

    fn lex_optional_suffix(&mut self) -> Option<&'a str> {
        let start = self.pos;
        if self
            .peek_byte()
            .is_some_and(|b| b.is_ascii_alphabetic())
        {
            while self
                .peek_byte()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                self.pos += 1;
            }
            Some(&self.src[start..self.pos])
        } else {
            None
        }
    }

    fn lex_string(&mut self) {
        let start = self.pos;
        self.pos += 1; // opening `"`
        let mut out = String::new();

        while let Some(ch) = self.peek_char() {
            match ch {
                '"' => {
                    self.pos += 1;
                    self.push(TokenKind::Str(out), start, self.pos);
                    return;
                }
                '\n' | '\r' => break,
                '\\' if self.at_cut_escape() => {
                    self.lex_escape();
                    return;
                }
                '\\' => out.extend(self.lex_escape()),
                _ => {
                    self.bump_char();
                    out.push(ch);
                }
            }
        }

        // In formatted text, this is usually the end of the text itself, after a `{` that isn't closed.
        if self.value_start().is_none() {
            self.error("unclosed string", start, self.pos);
        }
    }

    fn lex_char(&mut self) {
        let start = self.pos;
        self.pos += 1; // opening `'`

        let Some(first) = self.peek_char() else {
            self.error("unclosed character literal", start, self.pos);
            return;
        };

        if first == '\'' {
            self.pos += 1;
            let help = "use `\"\"` for an empty string";
            self.error_with_help("empty character literal", start, self.pos, help);
            return;
        }
        if first == '\n' || first == '\r' {
            self.error("unclosed character literal", start, self.pos);
            return;
        }

        if self.at_cut_escape() {
            self.lex_escape();
            return;
        }

        let value = if first == '\\' {
            self.lex_escape()
        } else {
            self.bump_char()
        };

        if self.peek_byte() == Some(b'\'') {
            self.pos += 1;
            if let Some(ch) = value {
                self.push(TokenKind::Char(ch), start, self.pos);
            }
            return;
        }

        // Consume until closing `'` or newline so recovery stays clean.
        let mut saw_closing = false;
        while let Some(ch) = self.peek_char() {
            if ch == '\n' || ch == '\r' {
                break;
            }
            self.bump_char();
            if ch == '\'' {
                saw_closing = true;
                break;
            }
        }

        if saw_closing {
            let span = Span::new(start, self.pos);
            let found = Diagnostic::error("character literal can only hold one character", span)
                .with_help("use double quotes `\"...\"` for a string");
            let text = &self.src[start + 1..self.pos - 1];
            let is_same = !text.contains(['"', '\\']);
            self.diagnostics.push(if is_same { found.with_change(span, format!("\"{text}\"")) } else { found });
        } else {
            self.error("unclosed character literal", start, self.pos);
        }
    }

    /// True at a `\` with nothing after it on the line. The text around it isn't closed either, but
    /// that is the same mistake, so only the escape is reported.
    fn at_cut_escape(&self) -> bool {
        self.peek_byte() == Some(b'\\') && matches!(self.peek_byte_at(1), None | Some(b'\n' | b'\r'))
    }

    fn lex_escape(&mut self) -> Option<char> {
        let esc_start = self.pos;
        let is_cut = self.at_cut_escape();
        self.pos += 1; // consume `\`
        if is_cut {
            self.error("incomplete escape sequence", esc_start, self.pos);
            return None;
        }
        let ch = self.bump_char()?;

        match ch {
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            '\\' => Some('\\'),
            '"' => Some('"'),
            '\'' => Some('\''),
            '0' => Some('\0'),
            'u' => self.lex_unicode_escape(esc_start),
            other => {
                let help = r#"valid escapes are `\n`, `\r`, `\t`, `\\`, `\"`, `\'`, `\0`, and `\u{...}`"#;
                self.error_with_help(format!("unknown escape sequence `\\{other}`"), esc_start, self.pos, help);
                None
            }
        }
    }

    fn lex_unicode_escape(&mut self, esc_start: usize) -> Option<char> {
        if !self.eat_byte(b'{') {
            let help = r"write a Unicode escape with braces, like `\u{41}`";
            self.error_with_help(r"expected `{` after `\u`", esc_start, self.pos, help);
            return None;
        }
        let hex_start = self.pos;
        while self.peek_byte().is_some_and(|b| b.is_ascii_hexdigit()) {
            self.pos += 1;
        }
        let hex = &self.src[hex_start..self.pos];
        if !self.eat_byte(b'}') {
            self.error("unclosed Unicode escape", esc_start, self.pos);
            return None;
        }
        if hex.is_empty() || hex.len() > 6 {
            self.error("Unicode escape must have 1 to 6 hex digits", esc_start, self.pos);
            return None;
        }
        match u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
            Some(c) => Some(c),
            None => {
                let message = format!("`\\u{{{hex}}}` is not a valid Unicode character");
                let problem = Diagnostic::error(message, Span::new(esc_start, self.pos));
                let note = "code points must be at most `10FFFF` and outside `D800`–`DFFF`";
                self.diagnostics.push(problem.with_note(note));
                None
            }
        }
    }
}

/// How many spaces and tabs a line starts with.
fn spaces(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        lex(src)
            .expect("expected clean lex")
            .into_iter()
            .map(|t| t.kind)
            .collect()
    }

    #[test]
    fn all_keywords_and_non_keywords() {
        let src = "struct enum fn let mut in if else when for while break continue return fails fail try true false none as pub import var own arena new";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Struct,
                TokenKind::Enum,
                TokenKind::Fn,
                TokenKind::Let,
                TokenKind::Mut,
                TokenKind::In,
                TokenKind::If,
                TokenKind::Else,
                TokenKind::When,
                TokenKind::For,
                TokenKind::While,
                TokenKind::Break,
                TokenKind::Continue,
                TokenKind::Return,
                TokenKind::Fails,
                TokenKind::Fail,
                TokenKind::Try,
                TokenKind::True,
                TokenKind::False,
                TokenKind::None,
                TokenKind::As,
                TokenKind::Pub,
                TokenKind::Import,
                TokenKind::Ident("var".into()),
                TokenKind::Ident("own".into()),
                TokenKind::Ident("arena".into()),
                TokenKind::Ident("new".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn all_operators_and_punctuation() {
        let src = "-> .. ..= <<= >>= << >> == != <= >= && || += -= *= /= %= &= |= ^= + - * / % & | ^ ~ = ! < > ? . , : ; ( ) { } [ ]";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Arrow,
                TokenKind::DotDot,
                TokenKind::DotDotEq,
                TokenKind::LtLtEq,
                TokenKind::GtGtEq,
                TokenKind::LtLt,
                TokenKind::GtGt,
                TokenKind::EqEq,
                TokenKind::BangEq,
                TokenKind::LtEq,
                TokenKind::GtEq,
                TokenKind::AmpAmp,
                TokenKind::PipePipe,
                TokenKind::PlusEq,
                TokenKind::MinusEq,
                TokenKind::StarEq,
                TokenKind::SlashEq,
                TokenKind::PercentEq,
                TokenKind::AmpEq,
                TokenKind::PipeEq,
                TokenKind::CaretEq,
                TokenKind::Plus,
                TokenKind::Minus,
                TokenKind::Star,
                TokenKind::Slash,
                TokenKind::Percent,
                TokenKind::Amp,
                TokenKind::Pipe,
                TokenKind::Caret,
                TokenKind::Tilde,
                TokenKind::Eq,
                TokenKind::Bang,
                TokenKind::Lt,
                TokenKind::Gt,
                TokenKind::Question,
                TokenKind::Dot,
                TokenKind::Comma,
                TokenKind::Colon,
                TokenKind::Semicolon,
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::LBrace,
                TokenKind::RBrace,
                TokenKind::LBracket,
                TokenKind::RBracket,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn integer_and_float_literals_and_ranges() {
        let src = "42 1_000_000u64 0xFFu8 0b1010_0101 0o755i32 2.75 1.5e-2f32 10f64 0..5 10.abs";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Int {
                    value: 42,
                    suffix: None
                },
                TokenKind::Int {
                    value: 1_000_000,
                    suffix: Some(IntSuffix::U64)
                },
                TokenKind::Int {
                    value: 0xFF,
                    suffix: Some(IntSuffix::U8)
                },
                TokenKind::Int {
                    value: 0b1010_0101,
                    suffix: None
                },
                TokenKind::Int {
                    value: 0o755,
                    suffix: Some(IntSuffix::I32)
                },
                TokenKind::Float {
                    value: 2.75,
                    single: 2.75,
                    suffix: None
                },
                TokenKind::Float {
                    value: 0.015,
                    single: 0.015,
                    suffix: Some(FloatSuffix::F32)
                },
                TokenKind::Float {
                    value: 10.0,
                    single: 10.0,
                    suffix: Some(FloatSuffix::F64)
                },
                TokenKind::Int {
                    value: 0,
                    suffix: None
                },
                TokenKind::DotDot,
                TokenKind::Int {
                    value: 5,
                    suffix: None
                },
                TokenKind::Int {
                    value: 10,
                    suffix: None
                },
                TokenKind::Dot,
                TokenKind::Ident("abs".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn chars_and_strings_with_escapes() {
        let src = r#"'a' '\n' '\'' '\\' '🦀' '\u{1F980}' "hi\n\t\"\\\0\u{41}""#;
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Char('a'),
                TokenKind::Char('\n'),
                TokenKind::Char('\''),
                TokenKind::Char('\\'),
                TokenKind::Char('🦀'),
                TokenKind::Char('🦀'),
                TokenKind::Str("hi\n\t\"\\\0A".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn nested_comments_and_newline_suppression() {
        let src = "\n\n// leading comment\n/* outer /* inner */ still outer */\nlet xs = [\n  1,\n  2,\n]\n\n\nfn main() {\n  print(\n    1\n  )\n}\n";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Let,
                TokenKind::Ident("xs".into()),
                TokenKind::Eq,
                TokenKind::LBracket,
                TokenKind::Int {
                    value: 1,
                    suffix: None
                },
                TokenKind::Comma,
                TokenKind::Int {
                    value: 2,
                    suffix: None
                },
                TokenKind::Comma,
                TokenKind::RBracket,
                TokenKind::Newline,
                TokenKind::Fn,
                TokenKind::Ident("main".into()),
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::LBrace,
                TokenKind::Newline,
                TokenKind::Ident("print".into()),
                TokenKind::LParen,
                TokenKind::Int {
                    value: 1,
                    suffix: None
                },
                TokenKind::RParen,
                TokenKind::Newline,
                TokenKind::RBrace,
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn reports_lex_errors_cleanly() {
        let cases = [
            ("\"unterminated", "unclosed string"),
            ("/* outer /* inner */", "unclosed block comment"),
            ("''", "empty character literal"),
            ("'ab'", "character literal can only hold one character"),
            ("0b102", "`2` is not a binary digit"),
            ("0x", "expected digits after `0x`"),
            ("42foo", "unknown integer suffix `foo`"),
            ("1.0bar", "unknown float suffix `bar`"),
            ("1e", "expected digits in float exponent"),
            ("@", "unexpected character `@`"),
            (r#""\q""#, "unknown escape sequence `\\q`"),
            (
                "340282366920938463463374607431768211456",
                "does not fit in 128 bits",
            ),
        ];

        for (src, expected_msg) in cases {
            let err = lex(src).expect_err(&format!("expected error for `{src}`"));
            assert!(
                err.iter().any(|d| d.message.contains(expected_msg)),
                "for `{src}`, expected `{expected_msg}`, got {err:?}"
            );
        }
    }

    /// The text that a mistake is under, its message, and its help or note. There is only one mistake.
    #[test]
    fn mistakes_show_the_wrong_part() {
        let escapes = r#"valid escapes are `\n`, `\r`, `\t`, `\\`, `\"`, `\'`, `\0`, and `\u{...}`"#;
        let floats = "valid float suffixes are `f32` and `f64`";
        let numbers = "valid suffixes are `i8`..`i128`, `isize`, `u8`..`u128`, `usize`, `f32`, and `f64`";
        let integers = "valid integer suffixes are `i8`..`i128`, `isize`, `u8`..`u128`, and `usize`";
        let points = "code points must be at most `10FFFF` and outside `D800`–`DFFF`";
        for (src, at, message, more) in [
            ("1.5abc", "abc", "unknown float suffix `abc`", floats),
            ("1_0abc", "abc", "unknown integer suffix `abc`", numbers),
            ("0x1zz", "zz", "unknown integer suffix `zz`", integers),
            ("0b1021", "2", "`2` is not a binary digit", ""),
            ("0o785", "8", "`8` is not an octal digit", ""),
            ("0b", "0b", "expected digits after `0b`", ""),
            ("0o", "0o", "expected digits after `0o`", ""),
            ("1e999", "1e999", "float literal is too large for `f64`", ""),
            ("1e40f32", "1e40f32", "float literal is too large for `f32`", ""),
            ("''", "''", "empty character literal", "use `\"\"` for an empty string"),
            ("'ab'", "'ab'", "character literal can only hold one character", "use double quotes `\"...\"` for a string"),
            ("'a", "'a", "unclosed character literal", ""),
            (r#""a\q""#, r"\q", r"unknown escape sequence `\q`", escapes),
            (r#""\u41""#, r"\u", r"expected `{` after `\u`", r"write a Unicode escape with braces, like `\u{41}`"),
            (r#""\u{41""#, r"\u{41", "unclosed Unicode escape", ""),
            (r#""\u{}""#, r"\u{}", "Unicode escape must have 1 to 6 hex digits", ""),
            (r#""\u{D800}""#, r"\u{D800}", r"`\u{D800}` is not a valid Unicode character", points),
            // Nothing is closed after these, but that is the same mistake.
            (r#""a\"#, r"\", "incomplete escape sequence", ""),
            ("\"a\\\nx", r"\", "incomplete escape sequence", ""),
            (r"'\", r"\", "incomplete escape sequence", ""),
            (r#"f"a{b}\"#, r"\", "incomplete escape sequence", ""),
            (r#"f"a } b""#, "}", "unmatched `}` in formatted text", "write `}}` for a literal `}`"),
            (r#"f"a { b""#, "{", "unclosed `{` in formatted text", "add `}`, or write `{{` for a literal `{`"),
        ] {
            let found = lex(src).expect_err(src);
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            let error = &found[0];
            let hint = error.notes.iter().chain(&error.help).cloned().collect::<String>();
            assert_eq!((&src[error.span.start..error.span.end], &*error.message, &*hint), (at, message, more), "{src}");
        }
    }

    #[test]
    fn showcase_example_lexes_cleanly() {
        let src = include_str!("../examples/showcase.kr");
        let tokens = lex(src).expect("showcase.kr should lex without errors");
        assert!(tokens.len() > 100);
        assert_eq!(tokens.last().unwrap().kind, TokenKind::Eof);
    }

    #[test]
    fn blocks_inside_parens_preserve_newlines() {
        let src = "print(\n  if a {\n    foo()\n    bar()\n  }\n)";
        let ks = kinds(src);
        // Inside `{ ... }` inside `(...)`, newlines must be emitted so `foo()` and `bar()` separate.
        assert!(ks.contains(&TokenKind::Newline));
        // Outside `{ ... }` inside `(...)`, newline right after `(` must stay suppressed.
        assert_eq!(ks[0], TokenKind::Ident("print".into()));
        assert_eq!(ks[1], TokenKind::LParen);
        assert_eq!(ks[2], TokenKind::If);
    }

    #[test]
    fn skips_utf8_bom_at_start_of_file() {
        let src = "\u{FEFF}let x = 1";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Let,
                TokenKind::Ident("x".into()),
                TokenKind::Eq,
                TokenKind::Int {
                    value: 1,
                    suffix: None
                },
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn reports_float_overflow_and_readable_describe() {
        for src in ["1e999", "1e40f32", "1000000000000000000000000000000000000000f32"] {
            let err = lex(src).expect_err(&format!("expected overflow for `{src}`"));
            assert!(
                err.iter()
                    .any(|d| d.message.contains("float literal is too large for `f")),
                "unexpected error for `{src}`: {err:?}"
            );
        }
        assert_eq!(TokenKind::Struct.describe(), "`struct`");
        assert_eq!(TokenKind::Ident("x".into()).describe(), "`x`");
        assert_eq!(TokenKind::Newline.describe(), "end of line");
        assert_eq!(TokenKind::Eof.describe(), "end of file");
    }

    fn shown(src: &str) -> String {
        let tokens = lex(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let shown: Vec<String> = tokens.iter().map(|t| t.kind.to_string()).collect();
        shown.join(" ")
    }

    #[test]
    fn formatted_text() {
        assert_eq!(shown(r#"f"""#), "fstart fend EOF");
        assert_eq!(
            shown(r#"f"a {b} \u{41}{{c}}}}{d}""#),
            r#"fstart ftext("a ") { ident(b) } ftext(" A{c}}") { ident(d) } fend EOF"#
        );
        assert_eq!(
            shown(r#"f"{m["a"]}{if c { "}" } else { '"' }}""#),
            r#"fstart { ident(m) [ str("a") ] } { kw(if) ident(c) { str("}") } kw(else) { char('"') } } fend EOF"#
        );
        assert_eq!(
            shown(r#"f"a{f"b{c}"}d" elf f "e""#),
            r#"fstart ftext("a") { fstart ftext("b") { ident(c) } fend } ftext("d") fend ident(elf) ident(f) str("e") EOF"#
        );
    }

    #[test]
    fn mistakes_in_formatted_text() {
        for (src, at, want) in [
            (r#"f"a { b""#, 4, "unclosed `{` in formatted text"),
            (r#"f"{f"{a}""#, 2, "unclosed `{` in formatted text"),
            (r#"f"{(a // }""#, 2, "unclosed `{` in formatted text"),
            ("f\"{a /*\n*/}\"", 2, "unclosed `{` in formatted text"),
            (r#"f"a } b""#, 4, "unmatched `}` in formatted text"),
            ("f\"a\nb", 0, "unclosed formatted text"),
        ] {
            let errors = lex(src).expect_err(src);
            assert_eq!((errors[0].span.start, errors[0].message.as_str()), (at, want), "{src}");
        }
    }

    /// Whatever is missing, every bracket and every text that is opened is closed again, in the right
    /// order, and the next line is read as code.
    #[test]
    fn unfinished_formatted_text_is_closed() {
        let line = r#"f"a{(m["b"], f"{x}{{", [{'}'}])}{y}c" "#;
        let cut = |i: usize| [line[..i].to_string(), format!("{}{}", &line[..i], &line[i + 1..])];
        for text in (0..line.len()).flat_map(cut) {
            for src in [format!("{text}\nlet"), format!("f\"\"\"\n  {text}\n  \"\"\"\nlet")] {
                assert!(ends_as_code(&src), "{src}");
            }
        }
        let lines = "f\"\"\"\n  a{b(\"c\")}\n  {f\"{d}\"} \\\"\n  \"\"\"";
        let cut = |i: usize| [lines[..i].to_string(), format!("{}{}", &lines[..i], &lines[i + 1..])];
        for text in (0..lines.len()).flat_map(cut) {
            ends_as_code(&format!("{text}\n\"\"\"\nlet"));
        }
    }

    /// Checks that no formatted text is left open. Returns true if the last word is read as code.
    fn ends_as_code(src: &str) -> bool {
        let (tokens, _) = lex_with_recovery(src);
        let mut open = Vec::new();
        for token in &tokens {
            let pair = match token.kind {
                TokenKind::FStart => TokenKind::FEnd,
                TokenKind::LBrace => TokenKind::RBrace,
                TokenKind::LParen => TokenKind::RParen,
                TokenKind::LBracket => TokenKind::RBracket,
                // A bracket that nothing opened, and one that was forgotten inside others.
                TokenKind::RParen | TokenKind::RBracket if open.last() != Some(&token.kind) => continue,
                TokenKind::FEnd | TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => {
                    while open.last().is_some_and(|k| *k != token.kind) {
                        assert!(!matches!(open.pop(), Some(TokenKind::FEnd)), "{src}");
                    }
                    open.pop();
                    continue;
                }
                _ => continue,
            };
            open.push(pair);
        }
        assert!(!open.contains(&TokenKind::FEnd), "{src}: {open:?}");
        tokens[tokens.len() - 2].kind == TokenKind::Let
    }

    fn block(src: &str) -> String {
        match &lex(src).unwrap_or_else(|e| panic!("{src}: {e:?}"))[0].kind {
            TokenKind::Str(text) => text.clone(),
            other => panic!("{src}: {other:?}"),
        }
    }

    #[test]
    fn text_over_several_lines() {
        for (src, want) in [
            ("\"\"\"\n    <p>\n      Hello\n    </p>\n    \"\"\"", "<p>\n  Hello\n</p>"),
            ("\"\"\"\n\"\"\"", ""),
            ("\"\"\"  \n  \n  \"\"\"", ""),
            ("\"\"\"\na\n\n\"\"\"", "a\n"),
            ("\"\"\"\n\n\n\"\"\"", "\n"),
            // Lines without text need no spaces, and the spaces at the end of a line stay.
            ("\"\"\"\n  a  \n\n \n    \n  b\n  \"\"\"", "a  \n\n\n  \nb"),
            ("\"\"\"\n\t\ta\n\t \tb\n\t\"\"\"", "\ta\n \tb"),
            ("\"\"\"\r\n  a\r\n   b\r\n  \"\"\"", "a\n b"),
            ("\"\"\"\n a \"b\" \"\" c\n \"\"\"", "a \"b\" \"\" c"),
            ("\"\"\"\n \\\"\"\" \\\"\\\"\\\" \\t\\u{41}\\\\\n \"\"\"", "\"\"\" \"\"\" \tA\\"),
        ] {
            assert_eq!(block(src), want, "{src}");
        }
    }

    #[test]
    fn formatted_text_over_several_lines() {
        assert_eq!(
            shown("f\"\"\"\n  {a}: {b:.2}\n    {{x}} \"{f\"{c}\"}\"\n\n  {m[\"d\"]}\n  \"\"\" e"),
            concat!(
                r#"fstart ftext("") { ident(a) } ftext(": ") { ident(b) fspec(".2") } ftext("\n  {x} \"") "#,
                r#"{ fstart { ident(c) } fend } ftext("\"\n\n") { ident(m) [ str("d") ] } ftext("") fend ident(e) EOF"#
            )
        );
        assert_eq!(shown("f\"\"\"\n\"\"\""), r#"fstart ftext("") fend EOF"#);
    }

    #[test]
    fn mistakes_in_text_over_several_lines() {
        let end = "the closing `\"\"\"` must be on its own line";
        let first = "the text must start on the line after `\"\"\"`";
        let less = "this line is indented less than the closing `\"\"\"`";
        let other = "this line is not indented with the same spaces and tabs as the closing `\"\"\"`";
        for (src, wrong, want) in [
            ("\"\"\"abc\"\"\"", "abc", first),
            ("f\"\"\"abc\n  {d}\"\"\"", "abc", first),
            ("\"\"\"\"\"\"", "\"\"\"", first),
            ("\"\"\" // a\n  b\n  \"\"\"", "// a", first),
            ("\"\"\"\n  a\n  b\"\"\"", "\"\"\"", end),
            ("f\"\"\"\n  {a}\"\"\"", "\"\"\"", end),
            ("\"\"\"\n  a\n c d \n b\n  \"\"\"", "c d", less),
            ("f\"\"\"\n  a\n{c} d\n  \"\"\"", "{c} d", less),
            ("\"\"\"\n\ta\n  \"\"\"", "a", other),
            ("\"\"\"\n  \ta\n \t\"\"\"", "a", other),
            ("\"\"\"\n  a\n", "\"\"\"", "unclosed string"),
            ("\"\"\"", "\"\"\"", "unclosed string"),
            ("f\"\"\"\n  {a}\n", "f\"\"\"", "unclosed formatted text"),
            ("f\"\"\"\n  a {b\n  c {d}\n  \"\"\"", "{", "unclosed `{` in formatted text"),
            ("f\"\"\"\n  a {f\"b\n  c {d}\n  \"\"\"", "f\"b", "unclosed formatted text"),
            ("f\"\"\"\n  a {(b", "{", "unclosed `{` in formatted text"),
            ("f\"\"\"\n  a {b(\"\"\"\n  \"\"\"", "{", "unclosed `{` in formatted text"),
            ("f\"\"\"\n  a } b\n  \"\"\"", "}", "unmatched `}` in formatted text"),
            ("\"\"\"\n  a \\\n  \"\"\"", "\\", "incomplete escape sequence"),
            ("\"\"\"\n  a \\q\n  \"\"\"", "\\q", "unknown escape sequence `\\q`"),
        ] {
            let errors = lex(src).expect_err(src);
            let shown: Vec<_> = errors.iter().map(|e| (&src[e.span.start..e.span.end], e.message.as_str())).collect();
            assert_eq!(shown, [(wrong, want)], "{src}");
        }
    }
}
