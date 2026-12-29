//! What was probably meant by code that the parser can't read: words and signs from other languages, and a sign that is missing.
//! It looks at the tokens around a mistake, after the parser has found it.

use crate::span::{Diagnostic, Span};
use crate::stdlib;
use crate::token::{Token, TokenKind};

type Change = Vec<(Span, String)>;

struct Slip {
    help: String,
    change: Change,
    /// The place to mark and what to say there, if that is clearer than what the parser expected.
    instead: Option<(Span, String)>,
    /// Where nothing else is reported, because it would be the same mistake.
    until: usize,
}

impl Slip {
    /// Marks `span`, and says `message` there.
    fn at(mut self, span: Span, message: impl Into<String>) -> Self {
        (self.instead, self.until) = (Some((span, message.into())), self.until.max(span.end));
        self
    }

    /// The same for a word or a sign that Kraken doesn't have.
    fn without(self, span: Span, word: &str) -> Self {
        self.at(span, format!("there is no `{word}` in Kraken"))
    }
}

/// Adds what was probably meant to each mistake that says only what was expected.
pub fn explain(tokens: &[Token], errors: &mut Vec<Diagnostic>) {
    let mut done = Span::default();
    errors.retain_mut(|error| {
        let is_same = done.start <= error.span.start && error.span.start < done.end;
        if !is_same && let Some(slip) = slip_at(tokens, error) {
            let (span, message) = slip.instead.unwrap_or_else(|| (error.span, std::mem::take(&mut error.message)));
            (error.span, error.message) = (span, message);
            (error.help, error.change) = (Some(slip.help), slip.change);
            done = Span::new(span.start, slip.until);
        }
        !is_same
    });
}

fn slip_at(tokens: &[Token], error: &Diagnostic) -> Option<Slip> {
    let expected = error.message.strip_prefix("expected ")?.split(", found ").next()?;
    let from = tokens.partition_point(|token| token.span.start < error.span.start);
    let at = (from..tokens.len()).take(3).find(|i| tokens[*i].span == error.span)?;
    let place = Place { tokens, at };
    match expected {
        "loop variable name" | "`in`" | "`,` or `in`" => place.loop_head(),
        "a quoted module path after `import`" => place.library(),
        _ if error.help.is_some() => None,
        "newline or `;` after statement" => place.after_statement(),
        "expression" => place.instead_of_value(),
        "`{`" => place.before_block(),
        "`:`" => place.name_without_type(),
        "`=`" => place.before_value(),
        "`)`" | "`,` or `)`" | "`,` or `]`" | "`]`" => place.in_brackets(),
        _ if expected.starts_with("top-level declaration") => place.outside(),
        _ => None,
    }
}

/// What a type from another language is called here.
pub fn type_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "string" | "String" | "Str" | "text" | "Text" => "str",
        "integer" | "Integer" | "Int" | "long" | "Long" => "int",
        "boolean" | "Boolean" | "Bool" => "bool",
        "double" | "Double" | "Float" => "float",
        "byte" | "Byte" => "u8",
        "Char" | "character" | "rune" => "char",
        _ => return None,
    })
}

/// The same for a value.
pub fn value_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "True" | "TRUE" => "true",
        "False" | "FALSE" => "false",
        "null" | "nil" | "None" | "NULL" | "Null" | "undefined" | "nullptr" => "none",
        _ => return None,
    })
}

/// The same for a function.
pub fn function_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "println" | "Println" | "printf" | "puts" | "echo" | "writeln" => "print",
        "not" => "!",
        _ => return None,
    })
}

/// The same for a method, or for a function that is a method here. The first one that the type has is meant.
pub fn method_names(name: &str) -> &'static [&'static str] {
    match name {
        "length" | "Length" | "size" | "Size" | "Count" | "len" => &["len"],
        "append" | "push_back" | "add" | "Add" => &["push_str", "push"],
        "includes" | "has" | "contains_key" | "containsKey" | "ContainsKey" | "has_key" => &["contains"],
        "delete" | "Remove" | "erase" | "removeAt" => &["remove"],
        "pop_back" | "removeLast" => &["pop"],
        "empty" | "isEmpty" | "IsEmpty" => &["is_empty"],
        "upper" | "toUpperCase" | "to_uppercase" | "ToUpper" => &["to_upper"],
        "lower" | "toLowerCase" | "to_lowercase" | "ToLower" => &["to_lower"],
        "strip" | "TrimSpace" => &["trim"],
        "as_bytes" | "into_bytes" | "encode" | "getBytes" => &["bytes"],
        "indexOf" | "index" | "IndexOf" => &["index_of", "find"],
        "replaceAll" | "ReplaceAll" | "replace_all" => &["replace"],
        "startsWith" | "startswith" | "HasPrefix" => &["starts_with"],
        "endsWith" | "endswith" | "HasSuffix" => &["ends_with"],
        "abs" | "fabs" => &["abs"],
        "sqrt" => &["sqrt"],
        "round" => &["round"],
        "floor" => &["floor"],
        "ceil" => &["ceil"],
        "max" => &["max"],
        "min" => &["min"],
        _ => &[],
    }
}

fn slip(help: impl Into<String>, change: Change) -> Slip {
    let until = change.iter().map(|(span, _)| span.end).max().unwrap_or(0);
    Slip { help: help.into(), change, instead: None, until }
}

fn at(place: usize) -> Span {
    Span::new(place, place)
}

/// Where a text of another language has its values: the start and the end of each `{}`, `{name}` or `{:?}`.
fn places(text: &str) -> Vec<(usize, usize)> {
    let is_inside = |c: char| c.is_alphanumeric() || matches!(c, '_' | ':' | '?' | '.' | '#');
    let starts = text.match_indices('{').map(|(i, _)| i);
    starts.filter_map(|i| Some((i, i + 1 + text[i + 1..].find(|c: char| !is_inside(c))?))).filter(|(_, end)| text[*end..].starts_with('}')).collect()
}

/// Whether a text of another language has places for values in it.
pub fn has_places(text: &str) -> bool {
    !places(text).is_empty()
}

/// The help for that, if nothing shows the whole line.
pub const VALUES_IN_TEXT: &str = "a text with values in it starts with an `f`: `print(f\"n is {n}\")`";

/// The token number `at`, and what is around it.
#[derive(Clone, Copy)]
struct Place<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl<'a> Place<'a> {
    fn token(&self, by: isize) -> Option<&'a Token> {
        self.tokens.get(self.at.checked_add_signed(by)?)
    }

    fn kind(&self, by: isize) -> Option<&'a TokenKind> {
        self.token(by).map(|token| &token.kind)
    }

    fn is(&self, by: isize, kind: TokenKind) -> bool {
        self.kind(by) == Some(&kind)
    }

    fn word(&self, by: isize) -> Option<&'a str> {
        match self.kind(by)? {
            TokenKind::Ident(name) => Some(name),
            _ => None,
        }
    }

    fn span(&self, by: isize) -> Span {
        self.token(by).map_or(Span::default(), |token| token.span)
    }

    /// Writes `new` in the place of a token.
    fn instead(&self, by: isize, new: &str) -> (Span, String) {
        (self.span(by), new.to_string())
    }

    /// True if nothing is between a token and the one before it.
    fn is_joined(&self, by: isize) -> bool {
        self.at.checked_add_signed(by) > Some(0) && self.span(by - 1).end == self.span(by).start
    }

    /// True if a statement starts with this token.
    fn starts_line(&self, by: isize) -> bool {
        let before = self.at.checked_add_signed(by - 1).map(|i| &self.tokens[i].kind);
        before.is_none_or(|kind| {
            matches!(kind, TokenKind::Newline | TokenKind::Semicolon | TokenKind::LBrace | TokenKind::RBrace)
        })
    }

    /// The first token of the statement.
    fn first(&self) -> usize {
        let ends = |token: &Token| matches!(token.kind, TokenKind::Newline | TokenKind::Semicolon | TokenKind::LBrace);
        self.tokens[..self.at].iter().rposition(ends).map_or(0, |i| i + 1)
    }

    /// The last token before the end of the line, or before a bracket that was open here already.
    fn last(&self) -> usize {
        let mut depth = 0;
        for (i, token) in self.tokens.iter().enumerate().skip(self.at) {
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace if depth == 0 => return i.saturating_sub(1),
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
                TokenKind::Newline | TokenKind::Semicolon | TokenKind::Eof if depth == 0 => return i.saturating_sub(1),
                _ => {}
            }
        }
        self.tokens.len() - 1
    }

    /// The bracket that closes the one at `open`.
    fn closing(&self, open: usize) -> Option<usize> {
        let mut depth = 0;
        self.tokens.iter().enumerate().skip(open).find_map(|(i, token)| {
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(i)
        })
    }

    /// The innermost bracket that is open before token number `before`.
    fn opening(&self, before: usize) -> Option<usize> {
        let mut depth = 0;
        self.tokens[..before].iter().enumerate().rev().find_map(|(i, token)| {
            match token.kind {
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth += 1,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace if depth == 0 => return Some(i),
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth -= 1,
                _ => {}
            }
            None
        })
    }

    /// True right behind the `)` of `fn add(a: int, b: int)`.
    fn is_after_parameters(&self) -> bool {
        let open = (self.at > 0 && self.is(-1, TokenKind::RParen)).then(|| self.opening(self.at - 1)).flatten();
        open.is_some_and(|open| open >= 2 && self.tokens[open - 2].kind == TokenKind::Fn)
    }

    fn outside(&self) -> Option<Slip> {
        let own = self.span(0);
        if self.is(0, TokenKind::RBrace) {
            return Some(slip("there is one `}` too many, or a `{` is missing before it", Vec::new()).at(own, "this `}` closes nothing"));
        }
        let line = Span::new(own.start, self.tokens[self.last()].span.end);
        let main = |word: &str| {
            let found = slip("a program starts in `fn main() { ... }`. Write it between those brackets", Vec::new());
            Slip { until: line.end, ..found.at(own, format!("`{word}` can't stand outside of a function")) }
        };
        let Some(word) = self.word(0) else {
            return match self.kind(0)? {
                TokenKind::Let => {
                    let help = "outside of functions there are only constants, such as `const LIMIT: int = 5`";
                    Some(slip(help, Vec::new()).at(own, "a `let` can't stand outside of a function"))
                }
                TokenKind::If => Some(main("if")),
                TokenKind::For => Some(main("for")),
                TokenKind::While => Some(main("while")),
                TokenKind::When => Some(main("when")),
                _ => None,
            };
        };
        let has_name = self.word(1).is_some();
        let instead = |help: &str, new: &str| Some(slip(help, vec![self.instead(0, new)]).without(own, word));
        match word {
            "def" | "func" | "function" | "fun" | "proc" | "sub" if has_name => {
                let help = "a function starts with `fn`, and each parameter has a type: `fn add(a: int, b: int) -> int { ... }`";
                match self.has_types() {
                    true => instead("a function starts with `fn`", "fn"),
                    false => Some(Slip { until: line.end, ..slip(help, Vec::new()).without(own, word) }),
                }
            }
            "type" if has_name && self.is(2, TokenKind::Struct) => {
                let (name, old) = (self.span(1), self.span(2));
                let change = vec![
                    (Span::new(own.start, name.start), "struct ".to_string()),
                    (Span::new(name.end, old.end), String::new()),
                ];
                Some(slip("a `struct` starts with that word", change).without(own, word))
            }
            "class" | "record" | "data" if has_name => instead("a `struct` has fields and methods", "struct"),
            "interface" | "protocol" if has_name => instead("Kraken has a `trait` for that", "trait"),
            "from" => {
                let help = "write `import name from \"library\"`, such as `import Set from \"std/collections\"`";
                let found = slip(help, self.change_of_import().unwrap_or_default());
                Some(Slip { until: line.end, ..found }.at(own, "an import can't start with `from`"))
            }
            "use" | "using" | "include" | "require" | "package" | "module" | "mod" => {
                let found = slip("a library comes in with `import`, such as `import \"std/math\"`", Vec::new());
                Some(Slip { until: line.end, ..found.without(own, word) })
            }
            _ if has_name && self.is(2, TokenKind::LParen) => {
                let help = "a function starts with `fn`, and its result stands after `->`: `fn add(a: int, b: int) -> int { ... }`";
                Some(Slip { until: line.end, ..slip(help, Vec::new()).at(own, "a function can't start with a type") })
            }
            _ if matches!(self.kind(1)?, TokenKind::LParen | TokenKind::Dot | TokenKind::Eq | TokenKind::Bang) => Some(main(word)),
            _ => None,
        }
    }

    /// True if each parameter of the function here has something behind its name, and no `:` follows.
    fn has_types(&self) -> bool {
        let Some(close) = self.closing(self.at + 2) else { return false };
        let ends = |token: &Token| matches!(token.kind, TokenKind::Comma | TokenKind::RParen);
        let mut inside = self.tokens[self.at + 2..=close].windows(3);
        let is_alone = |w: &[Token]| {
            matches!(w[0].kind, TokenKind::LParen | TokenKind::Comma) && matches!(w[1].kind, TokenKind::Ident(_)) && ends(&w[2])
        };
        !inside.any(is_alone) && self.tokens.get(close + 1).is_some_and(|token| token.kind != TokenKind::Colon)
    }

    /// `from math import sin, cos`
    fn change_of_import(&self) -> Option<Change> {
        let library = self.word(1)?;
        let last = self.last();
        let names = self.tokens.get(self.at + 3..=last)?.iter().step_by(2).map_while(|token| match &token.kind {
            TokenKind::Ident(name) => Some(name.as_str()),
            _ => None,
        });
        let names: Vec<&str> = names.collect();
        let is_plain = self.is(2, TokenKind::Import) && !names.is_empty() && names.len() * 2 + 1 == last - self.at;
        let path = if stdlib::has_module(library) { format!("std/{library}") } else { library.to_string() };
        let names = if let [name] = names[..] { name.to_string() } else { format!("{{ {} }}", names.join(", ")) };
        let whole = Span::new(self.span(0).start, self.tokens[self.last()].span.end);
        is_plain.then(|| vec![(whole, format!("import {names} from \"{path}\""))])
    }

    /// `import math`
    fn library(&self) -> Option<Slip> {
        let name = self.word(0).filter(|name| stdlib::has_module(name))?;
        let is_whole = matches!(self.kind(1)?, TokenKind::Newline | TokenKind::Semicolon | TokenKind::Eof);
        let change = vec![self.instead(0, &format!("\"std/{name}\""))];
        is_whole.then(|| slip("the name of a library stands in quotes, and the ones that come with Kraken start with `std/`", change))
    }

    /// `for (let i = 0; i < 3; i++)`, `for i := 0; i < 3; i++`, `for (const x of xs)` and `for (int x : xs)`.
    fn loop_head(&self) -> Option<Slip> {
        let start = self.tokens[..=self.at].iter().rposition(|token| token.kind == TokenKind::For)?;
        let has_brackets = self.tokens.get(start + 1)?.kind == TokenKind::LParen;
        let end = match has_brackets {
            true => self.closing(start + 1)?,
            false => (start..self.tokens.len()).find(|i| matches!(self.tokens[*i].kind, TokenKind::LBrace | TokenKind::Newline | TokenKind::Eof))?,
        };
        let first = start + 1 + usize::from(has_brackets);
        let head = &self.tokens[first..end];
        let is_count = head.iter().any(|token| matches!(token.kind, TokenKind::Semicolon | TokenKind::Newline));
        let whole = Span::new(self.tokens[start].span.start, self.tokens[end].span.start);
        if is_count {
            let help = "a `for` goes over numbers with `..`: `for i in 0..3 { ... }` is `0`, `1` and `2`";
            let found = match self.counting(first, end, has_brackets) {
                Ok(change) => slip(help, change),
                Err(why) => slip(format!("{help}. {why}"), Vec::new()),
            };
            // The `)` in `i--)` is a mistake of its own for the parser.
            let until = whole.end + usize::from(has_brackets);
            return Some(Slip { until, ..found }.at(whole, "a `for` can't count like this"));
        }
        let is_word = |token: &Token| token.kind == TokenKind::In || matches!(&token.kind, TokenKind::Ident(word) if word == "of" || word == "range");
        // `for (int x : xs)` in Java and in C++.
        let is_colon = |token: &Token| has_brackets && token.kind == TokenKind::Colon;
        let middle = head.iter().position(is_word).or_else(|| head.iter().position(is_colon))?;
        let is_range = matches!(&head[middle].kind, TokenKind::Ident(word) if word == "range");
        let is_go = is_range && middle >= 2 && head[middle - 2].kind == TokenKind::Colon && head[middle - 1].kind == TokenKind::Eq;
        let end_of_names = if is_go { middle - 2 } else { middle };
        // The names are the last words before that, with a `,` between them.
        let name = |i: usize| match &head.get(i)?.kind {
            TokenKind::Ident(name) => Some(name.as_str()),
            _ => None,
        };
        let words = |help: &str| Some(Slip { until: whole.end, ..slip(help, Vec::new()) }.at(whole, "a `for` isn't written like this"));
        let last = end_of_names.checked_sub(1)?;
        if name(last).is_none() {
            return words("the names stand there without brackets: `for i, x in list { ... }`, or `for key, value in map { ... }`");
        }
        let has_two = last >= 2 && head[last - 1].kind == TokenKind::Comma && name(last - 2).is_some();
        // In Go and in JavaScript, one name is the number of the item, and here it is the item.
        let is_number = match has_two {
            true => is_range && name(last) == Some("_"),
            false => is_range || (has_brackets && last > 0 && head[middle].kind == TokenKind::In),
        };
        if is_number {
            return words("`for x in list` gives the items, `for i, x in list` gives their numbers too, and `for i in 0..3` only counts");
        }
        let first_name = if has_two && name(last - 2) != Some("_") { last - 2 } else { last };
        let open = self.tokens[start].span.end;
        let mut change = vec![(Span::new(open, head[first_name].span.start), " ".to_string())];
        if is_go {
            change.push((Span::new(head[last].span.end, head[middle].span.end), " in".to_string()));
        } else if head[middle].kind != TokenKind::In {
            change.push((head[middle].span, "in".to_string()));
        }
        if has_brackets {
            change.push((self.tokens[end].span, String::new()));
        }
        change.retain(|(span, new)| span.end - span.start != new.len() || !new.trim().is_empty());
        Some(slip("a `for` is written without brackets and with `in`: `for x in list { ... }`", change))
    }

    /// The change for a loop that counts up by one, or why it has to be a `while`.
    fn counting(&self, first: usize, end: usize, has_brackets: bool) -> Result<Change, &'static str> {
        let (change, count, limit) = self.counting_up(first, end, has_brackets).ok_or("For any other loop, use a `while`")?;
        // Without a type or a `let`, this is the variable from before the loop.
        if count == first && self.tokens[count + 1].kind == TokenKind::Eq {
            return Err("It makes a new variable for that. To go on with the one from before the loop, use a `while`");
        }
        let block = self.block_after(end);
        if self.is_changed(count, block.clone()) {
            return Err("Each round gets the next number, so if the loop changes it itself, use a `while`");
        }
        // `len` in `xs.len()` belongs to `xs`.
        let names = |i: &usize| matches!(self.tokens[*i].kind, TokenKind::Ident(_)) && self.tokens[i - 1].kind != TokenKind::Dot;
        if limit.filter(names).any(|i| self.is_changed(i, block.clone())) {
            return Err("The end is worked out once, before the first round, so if it changes, use a `while`");
        }
        Ok(change)
    }

    /// The tokens of the block after the `)` or in front of the `{` at `end`.
    fn block_after(&self, end: usize) -> std::ops::Range<usize> {
        let open = end + usize::from(self.tokens[end].kind == TokenKind::RParen);
        let close = match self.tokens.get(open).map(|token| &token.kind) {
            Some(TokenKind::LBrace) => self.closing(open),
            _ => (open..self.tokens.len()).find(|i| self.tokens[*i].kind == TokenKind::Newline),
        };
        open..close.unwrap_or(self.tokens.len())
    }

    /// The parts behind the name at `i`, the token after them, and the method that is called with it: `all`, `[` and `push` for
    /// `team.all[0].push(1)`. Nothing if a bracket is never closed.
    fn parts(&self, i: usize) -> Option<(Vec<&str>, usize, Option<&str>)> {
        let kind = |i: usize| self.tokens.get(i).map(|token| &token.kind);
        let (mut parts, mut at) = (Vec::new(), i + 1);
        loop {
            match (kind(at), kind(at + 1), kind(at + 2)) {
                (Some(TokenKind::Dot), Some(TokenKind::Ident(method)), Some(TokenKind::LParen)) => return Some((parts, at + 2, Some(method))),
                (Some(TokenKind::Dot), Some(TokenKind::Ident(part)), _) => {
                    parts.push(part.as_str());
                    at += 2;
                }
                (Some(TokenKind::LBracket), ..) => {
                    let close = self.closing(at)?;
                    parts.push("[");
                    at = close + 1;
                }
                _ => return Some((parts, at, None)),
            }
        }
    }

    /// Whether something in there can change the value at `of`, such as the `xs` in `xs.len()`. If that is more than a number,
    /// each method that isn't known to only read, and each function that gets it, can do that in other languages.
    fn is_changed(&self, of: usize, mut block: std::ops::Range<usize>) -> bool {
        use TokenKind::{Amp, AmpEq, CaretEq, Comma, Eq, GtGtEq, LParen, LtLtEq, Minus, MinusEq, Mut, PercentEq, PipeEq, Plus, PlusEq, RParen};
        use TokenKind::{SlashEq, StarEq};
        const READS: [&str; 16] = [
            "contains", "copy", "count", "ends_with", "find", "first", "get", "has", "index_of", "indexOf", "is_empty", "last", "len", "length", "size",
            "starts_with",
        ];
        let kind = |i: usize| self.tokens.get(i).map(|token| &token.kind);
        let Some((own, after, read)) = self.parts(of) else { return true };
        // `xs.len()`, `team.size` or `len(xs)`.
        let has_parts = after > of + 1 || read.is_some() || kind(of - 1) == Some(&LParen);
        block.any(|i| {
            if kind(i) != kind(of) || i.checked_sub(1).and_then(kind) == Some(&TokenKind::Dot) {
                return false;
            }
            // Half a program: nobody knows what is in there, and looking for the end of each bracket takes long.
            let Some((parts, at, method)) = self.parts(i) else { return true };
            // A new `xs[0]` or `xs[0].name` leaves `xs.len()` as it is.
            if !own.starts_with(&parts) {
                return false;
            }
            let (before, first) = (i.checked_sub(1).and_then(kind), i.checked_sub(2).and_then(kind));
            let is_borrowed = before == Some(&Mut) && first == Some(&Amp);
            let is_doubled = |a: Option<&TokenKind>, b: Option<&TokenKind>| matches!((a, b), (Some(Plus), Some(Plus)) | (Some(Minus), Some(Minus)));
            let is_new = matches!(
                kind(at),
                Some(Eq | PlusEq | MinusEq | StarEq | SlashEq | PercentEq | AmpEq | PipeEq | CaretEq | LtLtEq | GtGtEq)
            );
            let gets_new = is_new || is_doubled(kind(at), kind(at + 1));
            let calls = method.is_some_and(|method| !READS.contains(&method));
            let is_given = matches!((before, kind(at)), (Some(LParen | Comma), Some(Comma | RParen))) && !self.is_printed(i);
            is_borrowed || gets_new || is_doubled(first, before) || has_parts && (calls || is_given)
        })
    }

    /// True for a value in `print(...)`.
    fn is_printed(&self, i: usize) -> bool {
        let open = self.opening(i).filter(|open| self.tokens[*open].kind == TokenKind::LParen);
        let call = open.and_then(|open| open.checked_sub(1)).map(|i| &self.tokens[i].kind);
        matches!(call, Some(TokenKind::Ident(word)) if word == "print")
    }

    /// The change for `let i = 0; i < 3; i++`, the token with the name, and the ones of the end.
    fn counting_up(&self, first: usize, end: usize, has_brackets: bool) -> Option<(Change, usize, std::ops::Range<usize>)> {
        use TokenKind::{AmpAmp, BangEq, Comma, Eq, EqEq, Float, Gt, GtEq, Lt, LtEq, PipePipe, Question};
        let kind = |i: usize| self.tokens.get(i).map(|token| &token.kind);
        let give = (first..end).find(|i| kind(*i) == Some(&Eq))?;
        let is_go = kind(give - 1) == Some(&TokenKind::Colon);
        let name = give.checked_sub(1 + usize::from(is_go)).filter(|name| *name >= first)?;
        let TokenKind::Ident(count) = kind(name)? else { return None };
        let same = |i: usize| matches!(kind(i), Some(TokenKind::Ident(word)) if word == count);
        let ends = |i: &usize| kind(*i) == Some(&TokenKind::Semicolon);
        let (one, two) = ((give..end).find(ends)?, (give..end).filter(|i| ends(i)).nth(1)?);
        let range = match kind(one + 2)? {
            Lt => "..",
            LtEq => "..=",
            _ => return None,
        };
        let is_step = match self.tokens.get(two + 1..end)?.iter().map(|token| &token.kind).collect::<Vec<_>>()[..] {
            [_, TokenKind::Plus, TokenKind::Plus] | [_, TokenKind::PlusEq, TokenKind::Int { value: 1, .. }] => same(two + 1),
            [TokenKind::Plus, TokenKind::Plus, _] => same(two + 3),
            [_, Eq, _, TokenKind::Plus, TokenKind::Int { value: 1, .. }] => same(two + 1) && same(two + 3),
            _ => false,
        };
        if !same(one + 1) || !is_step || two < one + 4 || one < give + 2 {
            return None;
        }
        // Both have to be one whole number, and the end has to be the only condition.
        let is_more = |i: usize| matches!(kind(i), Some(AmpAmp | PipePipe | Comma | Question | Eq | EqEq | BangEq | Lt | LtEq | Gt | GtEq | Float { .. }));
        if (give + 1..one).chain(one + 3..two).any(is_more) {
            return None;
        }
        let span = |i: usize| self.tokens[i].span;
        let last = if has_brackets { span(end).end } else { span(end - 1).end };
        let change = vec![
            (Span::new(span(first - 1 - usize::from(has_brackets)).end, span(name).start), " ".to_string()),
            (Span::new(span(name).end, span(give + 1).start), " in ".to_string()),
            (Span::new(span(one - 1).end, span(one + 3).start), range.to_string()),
            (Span::new(span(two - 1).end, last), String::new()),
        ];
        Some((change, name, one + 3..two))
    }

    fn after_statement(&self) -> Option<Slip> {
        let before = self.span(-1);
        if let Some(found) = self.word(-1).and_then(|word| self.after_word(word)) {
            return Some(found);
        }
        match self.kind(0)? {
            TokenKind::Ident(word) if word == "and" || word == "or" => self.words_for_signs(),
            TokenKind::Ident(word) if matches!(word.as_str(), "catch" | "except" | "finally") => Some(slip(
                "an error is handled right after the call that can fail: `load() else err { ... }`",
                Vec::new(),
            )
            .without(self.span(0), word)),
            TokenKind::If if !self.starts_line(0) => {
                let found = slip("the condition comes first: `x > 0 ? 1 : 2`, or `if x > 0 { 1 } else { 2 }`", Vec::new());
                Some(found.at(self.span(0), "an `if` can't stand after a value"))
            }
            TokenKind::Eq if self.is(1, TokenKind::Gt) => self.closure_with_arrow(),
            TokenKind::Colon if matches!(self.kind(-1), Some(TokenKind::Str(_))) && self.is(-2, TokenKind::LBrace) => {
                let close = self.closing(self.at - 2)?;
                let close = self.tokens[close].span;
                let found = slip("a map stands in `[ ]`", vec![self.instead(-2, "["), (close, "]".to_string())]);
                Some(found.at(self.span(-2), "a map can't stand in `{ }`"))
            }
            TokenKind::LBrace if self.is(1, TokenKind::RBrace) || self.is(2, TokenKind::Colon) => {
                let is_type = self.word(-1).is_some_and(|name| name.starts_with(char::is_uppercase));
                let close = self.closing(self.at).filter(|_| is_type)?;
                let end = self.tokens[close].span;
                let last = if close > self.at + 1 { self.tokens[close - 1].span.end } else { end.start };
                let start = self.span(if close > self.at + 1 { 1 } else { 0 }).start;
                let open = Span::new(before.end, start.max(self.span(0).end));
                let change = vec![(open, "(".into()), (Span::new(last.max(open.end), end.end), ")".into())];
                let name = self.word(-1).unwrap_or_default();
                Some(slip("its fields stand in `( )`", change).at(self.span(0), format!("a new `{name}` isn't written with `{{ }}`")))
            }
            _ => None,
        }
    }

    /// A word that stands before the place where the statement could have ended.
    fn after_word(&self, word: &str) -> Option<Slip> {
        let (own, next) = (self.span(-1), self.span(0));
        let is_first = self.starts_line(-1);
        let is_name = self.word(0).is_some();
        if self.is(0, TokenKind::Colon) && self.is(1, TokenKind::Eq) && is_first {
            let change = vec![(at(own.start), "let ".to_string()), (Span::new(own.end, self.span(1).end), " =".to_string())];
            let sign = Span::new(next.start, self.span(1).end);
            return Some(slip("a new variable is made with `let`", change).without(sign, ":="));
        }
        if self.is(0, TokenKind::Bang) && self.is_joined(0) {
            let whole = Span::new(own.start, next.end);
            return match (word, self.kind(1)?) {
                ("vec", TokenKind::LBracket) => {
                    Some(slip("a list is written without a word before it", vec![(whole, String::new())]).without(whole, "vec!"))
                }
                (word, TokenKind::LParen) => {
                    let name = function_name(word).unwrap_or(word);
                    let sign = format!("{word}!");
                    if matches!(self.kind(2), Some(TokenKind::Str(text)) if has_places(text)) {
                        let line = Span::new(own.start, self.tokens[self.last()].span.end);
                        let found = match self.with_values(whole).filter(|_| name == "print") {
                            Some(change) => slip("a text with values in it starts with an `f`, and each value stands in `{ }`", change),
                            None => slip(VALUES_IN_TEXT, Vec::new()),
                        };
                        return Some(Slip { until: line.end, ..found.without(whole, &sign) });
                    }
                    let ends = if word == "print" { ", and it ends the line by itself" } else { "" };
                    let found = slip(format!("`{name}` is a function here, so it has no `!`{ends}"), vec![(whole, name.to_string())]);
                    Some(found.without(whole, &sign))
                }
                _ => None,
            };
        }
        let is_variable = is_name && matches!(self.kind(1), Some(TokenKind::Eq | TokenKind::Colon));
        let replaced = |help: &str, new: &str| slip(help, vec![self.instead(-1, new)]);
        let with_let = "a variable is made with `let`, or with `let mut` if it changes later";
        Some(match word {
            "const" if is_first && is_variable => {
                replaced("in a function, it is a `let`", "let").at(own, "a `const` can't stand inside of a function")
            }
            "var" | "val" | "final" if is_first && is_variable => replaced(with_let, "let").without(own, word),
            "auto" if is_first && is_variable => replaced(with_let, "let").at(own, "a variable can't start with `auto`"),
            "int" | "float" | "str" | "bool" | "char" | "string" | "String" | "double" | "long" if is_first && is_variable => {
                replaced(with_let, "let").at(own, "a variable can't start with its type")
            }
            "elif" | "elsif" | "elseif" if is_first => replaced("this is written `else if`", "else if").without(own, word),
            "match" | "switch" if is_first => {
                let help = "Kraken has `when` for that: `when x { 1 { ... } 2 | 3 { ... } _ { ... } }`";
                let line = Span::new(own.start, self.tokens[self.last()].span.end);
                Slip { until: line.end, ..slip(help, Vec::new()).without(own, word) }
            }
            "loop" if is_first && self.is(0, TokenKind::LBrace) => {
                replaced("a loop without a condition is a `while true`", "while true").without(own, word)
            }
            "foreach" if is_first => replaced("Kraken has `for` for that", "for").without(own, word),
            "throw" | "raise" if is_first => replaced("a function gives back an error with `fail`", "fail").without(own, word),
            "new" if is_name => {
                slip("a new value is made without that word", vec![(Span::new(own.start, next.start), String::new())]).without(own, word)
            }
            "not" => return self.words_for_signs(),
            "print" | "println" | "echo" if is_first && !self.is(0, TokenKind::Newline) => {
                let end = self.tokens[self.last()].span.end;
                let change = vec![(Span::new(own.start, next.start), "print(".to_string()), (at(end), ")".to_string())];
                slip("what a function gets stands in `( )`", change).at(own, "the brackets of `print` are missing")
            }
            _ => return None,
        })
    }

    /// `println!("{} is {n}", name)`, where `name` is the word with its `!`. The values can only be names and fields.
    fn with_values(&self, name: Span) -> Option<Change> {
        let TokenKind::Str(text) = self.kind(2)? else { return None };
        let (own, close) = (self.span(2), self.closing(self.at + 1)?);
        // With a `\n` in it, the text is longer in the program.
        if own.end - own.start != text.len() + 2 || text.contains("{{") || text.contains("}}") {
            return None;
        }
        let rest = self.tokens.get(self.at + 3..close)?;
        let values = rest.split(|token| token.kind == TokenKind::Comma).skip(1).map(|value| {
            let parts = value.iter().map(|token| match &token.kind {
                TokenKind::Ident(name) => Some(name.as_str()),
                TokenKind::Dot => Some("."),
                _ => None,
            });
            parts.collect::<Option<String>>().filter(|value| !value.is_empty())
        });
        let mut values = values.collect::<Option<Vec<String>>>()?.into_iter();
        let mut change = vec![(name, "print".to_string()), (at(own.start), "f".to_string())];
        for (start, end) in places(text) {
            match &text[start + 1..end] {
                "" => change.push((at(own.start + start + 2), values.next()?)),
                name if name.contains([':', '?', '.', '#']) || name.starts_with(|c: char| c.is_ascii_digit()) => return None,
                _ => {}
            }
        }
        let gap = Span::new(own.end, self.tokens[close].span.start);
        if gap.start < gap.end {
            change.push((gap, String::new()));
        }
        values.next().is_none().then_some(change)
    }

    /// `and`, `or` and `not`, in the whole condition.
    fn words_for_signs(&self) -> Option<Slip> {
        let mut change = Vec::new();
        let mut first = None;
        let end = (self.at..self.tokens.len())
            .find(|i| matches!(self.tokens[*i].kind, TokenKind::LBrace | TokenKind::Newline | TokenKind::Eof))
            .unwrap_or(self.tokens.len());
        for i in self.first()..end {
            let TokenKind::Ident(word) = &self.tokens[i].kind else { continue };
            let span = self.tokens[i].span;
            let new = match word.as_str() {
                "and" => (span, "&&".to_string()),
                "or" => (span, "||".to_string()),
                "not" => {
                    let gap = Span::new(span.start, self.tokens.get(i + 1)?.span.start);
                    // `not a > b` is `!(a > b)`.
                    let compared = self.compared(i + 1, end);
                    change.extend(compared.map(|last| (at(last), ")".to_string())));
                    (gap, if compared.is_some() { "!(" } else { "!" }.to_string())
                }
                _ => continue,
            };
            change.push(new);
            first = first.or(Some((span, word)));
        }
        let (span, word) = first?;
        change.dedup();
        Some(slip("`and` is written `&&`, `or` is `||`, and `not` is `!`", change).without(span, word))
    }

    /// The end of the comparison that starts with token number `from`, if there is one before the next `and` or `or`.
    fn compared(&self, from: usize, end: usize) -> Option<usize> {
        let (mut depth, mut is_there, mut last) = (0, false, from);
        for i in from..end {
            match &self.tokens[i].kind {
                TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket if depth == 0 => break,
                TokenKind::RParen | TokenKind::RBracket => depth -= 1,
                TokenKind::Comma | TokenKind::AmpAmp | TokenKind::PipePipe | TokenKind::Question | TokenKind::Colon if depth == 0 => break,
                TokenKind::LBrace | TokenKind::RBrace | TokenKind::Semicolon | TokenKind::Else if depth == 0 => break,
                TokenKind::Ident(word) if depth == 0 && (word == "and" || word == "or") => break,
                TokenKind::EqEq | TokenKind::BangEq | TokenKind::Lt | TokenKind::LtEq | TokenKind::Gt | TokenKind::GtEq => {
                    is_there |= depth == 0;
                }
                _ => {}
            }
            last = i;
        }
        is_there.then(|| self.tokens[last].span.end)
    }

    /// `(x) => x + 1` and `x => x + 1`.
    fn closure_with_arrow(&self) -> Option<Slip> {
        let gap = Span::new(self.span(-1).end, self.span(1).end);
        let change = match self.kind(-1)? {
            TokenKind::RParen => {
                let open = self.opening(self.at - 1)?;
                vec![(self.tokens[open].span, "|".to_string()), self.instead(-1, "|"), (gap, String::new())]
            }
            TokenKind::Ident(_) => vec![(at(self.span(-1).start), "|".to_string()), (gap, "|".to_string())],
            _ => return None,
        };
        let arrow = Span::new(self.span(0).start, self.span(1).end);
        Some(slip("a function without a name is written `|x| x + 1`", change).without(arrow, "=>"))
    }

    fn instead_of_value(&self) -> Option<Slip> {
        let both = Span::new(self.span(-1).start, self.span(0).end);
        if !self.is_joined(0) {
            return None;
        }
        match (self.kind(-1)?, self.kind(0)?) {
            (TokenKind::Plus, TokenKind::Plus) => {
                let name = self.word(-2).unwrap_or("x");
                let is_place = |token: &Token| {
                    matches!(
                        token.kind,
                        TokenKind::Ident(_) | TokenKind::Dot | TokenKind::LBracket | TokenKind::RBracket | TokenKind::Int { .. } | TokenKind::Str(_)
                    )
                };
                let ends = matches!(self.kind(1)?, TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof);
                if ends && self.tokens.get(self.first()..self.at - 1)?.iter().all(is_place) {
                    return Some(slip(format!("this is written `{name} += 1`"), vec![(both, " += 1".to_string())]).without(both, "++"));
                }
                let help = format!("write `{name} += 1` on a line of its own, after the one that uses `{name}`");
                let line = self.tokens[self.last()].span.end;
                Some(Slip { until: line, ..slip(help, Vec::new()).without(both, "++") })
            }
            (sign @ (TokenKind::EqEq | TokenKind::BangEq), TokenKind::Eq) => {
                let (long, short) = if *sign == TokenKind::EqEq { ("===", "==") } else { ("!==", "!=") };
                Some(slip(format!("a comparison is written `{short}`"), vec![(self.span(0), String::new())]).without(both, long))
            }
            (TokenKind::Question, TokenKind::Question) => {
                Some(slip("what to use instead of `none` stands after `else`", vec![(both, "else".to_string())]).without(both, "??"))
            }
            _ => None,
        }
    }

    fn before_block(&self) -> Option<Slip> {
        let own = self.span(0);
        let result = "what a function gives back stands after `->`";
        if self.is_after_parameters() {
            return match self.kind(0)? {
                TokenKind::Colon if !self.is(1, TokenKind::Newline) => Some(slip(result, vec![(own, " ->".to_string())])),
                TokenKind::Colon => Some(slip("the body of a function stands in `{ }`, and not after a `:`", Vec::new())),
                TokenKind::Ident(_) | TokenKind::LBracket => Some(slip(result, vec![(at(own.start), "-> ".to_string())])),
                _ => None,
            };
        }
        match self.kind(0)? {
            TokenKind::Ident(word) if word == "and" || word == "or" => self.words_for_signs(),
            _ if self.word(-1) == Some("not") => self.words_for_signs(),
            TokenKind::Eq if self.is(1, TokenKind::Gt) => {
                let arrow = Span::new(own.start, self.span(1).end);
                let help = "what an arm of a `when` does stands in `{ }`";
                if self.is(2, TokenKind::LBrace) {
                    return Some(slip(help, vec![(Span::new(own.start, self.span(2).start), String::new())]).without(arrow, "=>"));
                }
                let last = &self.tokens[self.last()];
                let is_comma = last.kind == TokenKind::Comma;
                let end = if is_comma { last.span } else { at(last.span.end) };
                Some(slip(help, vec![(arrow, "{".to_string()), (end, " }".to_string())]).without(arrow, "=>"))
            }
            TokenKind::Eq => Some(slip("`=` gives a variable a new value, and `==` compares", vec![(own, "==".to_string())])),
            TokenKind::Colon => Some(slip("a block stands in `{ }`, and not after a `:`", Vec::new())),
            TokenKind::Newline | TokenKind::Eof | TokenKind::Semicolon => None,
            _ => {
                let first = &self.tokens[self.first()].kind;
                let last = self.last();
                let has_block = self.tokens[self.at..=last].iter().any(|token| token.kind == TokenKind::LBrace);
                let is_block = matches!(first, TokenKind::If | TokenKind::While | TokenKind::For | TokenKind::RBrace) && !has_block;
                let end = self.tokens[last].span.end;
                is_block.then(|| {
                    slip("a block always stands in `{ }`, also if it has one line", vec![(at(own.start), "{ ".into()), (at(end), " }".into())])
                })
            }
        }
    }

    /// `fn add(a, b)`, `fn add(a int, b int)` or `struct A { x int }`.
    fn name_without_type(&self) -> Option<Slip> {
        let name = self.word(-1)?;
        if !matches!(self.kind(0)?, TokenKind::Ident(_) | TokenKind::LBracket | TokenKind::Amp | TokenKind::Fn) {
            return Some(slip(format!("say what `{name}` is, such as `{name}: int`"), Vec::new()));
        }
        // All of them have the same mistake.
        let open = self.opening(self.at)?;
        let close = self.closing(open)?;
        let mut change = Vec::new();
        for i in open + 1..close {
            let is_start = matches!(self.tokens[i - 1].kind, TokenKind::LParen | TokenKind::LBrace | TokenKind::Comma | TokenKind::Newline);
            let is_name = matches!(self.tokens[i].kind, TokenKind::Ident(_)) && self.opening(i) == Some(open);
            let has_type = matches!(self.tokens[i + 1].kind, TokenKind::Ident(_) | TokenKind::LBracket | TokenKind::Amp | TokenKind::Fn);
            if is_start && is_name && has_type {
                change.push((at(self.tokens[i].span.end), ":".to_string()));
            }
        }
        Some(slip("a `:` stands between a name and its type", change))
    }

    /// Behind the name in a `let`.
    fn before_value(&self) -> Option<Slip> {
        let is_let = |by| self.is(by, TokenKind::Let) || self.is(by, TokenKind::Mut);
        match self.kind(0)? {
            TokenKind::Lt => self.types_in_angles(),
            TokenKind::Comma if is_let(-2) => {
                Some(slip("write a `let` for each of them", Vec::new()).at(self.span(0), "a `let` makes only one variable"))
            }
            TokenKind::Ident(_) | TokenKind::LBracket if is_let(-2) => {
                Some(slip("a `:` stands between a name and its type", vec![(at(self.span(-1).end), ":".to_string())]))
            }
            TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace => {
                Some(slip("a variable gets a value at once, such as `let mut count = 0`", Vec::new()))
            }
            _ => None,
        }
    }

    /// `Vec<int>` and `Map<str, int>`.
    fn types_in_angles(&self) -> Option<Slip> {
        let name = self.word(-1)?;
        let (mut depth, mut comma, mut close) = (0, None, None);
        for i in self.at..self.tokens.len() {
            match self.tokens[i].kind {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt => depth -= 1,
                TokenKind::Comma if depth == 1 => comma = Some(i),
                TokenKind::GtGt | TokenKind::Newline | TokenKind::Semicolon | TokenKind::Eof => break,
                _ => {}
            }
            if depth == 0 {
                close = Some(self.tokens[i].span);
                break;
            }
        }
        let help = "types stand in `[ ]`: a list is `[int]`, and a map is `[str: int]`";
        let Some(close) = close else { return Some(slip(help, Vec::new())) };
        let whole = Span::new(self.span(-1).start, self.span(0).end);
        let mut change = match name {
            "Vec" | "List" | "Array" | "ArrayList" | "list" | "array" | "vector" => vec![(whole, "[".to_string())],
            "HashMap" | "Map" | "Dict" | "Dictionary" | "BTreeMap" | "dict" | "map" => {
                let comma = self.tokens[comma?].span;
                vec![(whole, "[".to_string()), (comma, ":".to_string())]
            }
            _ => vec![self.instead(0, "[")],
        };
        change.push((close, "]".to_string()));
        Some(slip(help, change))
    }

    fn in_brackets(&self) -> Option<Slip> {
        let ends_value = |kind: &TokenKind| {
            matches!(
                kind,
                TokenKind::Ident(_) | TokenKind::Int { .. } | TokenKind::Float { .. } | TokenKind::Str(_) | TokenKind::Char(_)
                    | TokenKind::FEnd | TokenKind::RParen | TokenKind::RBracket | TokenKind::True | TokenKind::False | TokenKind::None
            )
        };
        match self.kind(0)? {
            TokenKind::Ident(word) if word == "and" || word == "or" => self.words_for_signs(),
            _ if self.word(-1) == Some("not") => self.words_for_signs(),
            TokenKind::Lt if self.word(-1).is_some_and(|name| name.starts_with(char::is_uppercase)) => self.types_in_angles(),
            TokenKind::Eq if self.is(1, TokenKind::Gt) => self.closure_with_arrow(),
            // `(a: int, b: int) => a + b`
            TokenKind::Colon => {
                let close = self.closing(self.opening(self.at)?)?;
                let arrow = Place { tokens: self.tokens, at: close + 1 };
                (arrow.is(0, TokenKind::Eq) && arrow.is(1, TokenKind::Gt)).then(|| arrow.closure_with_arrow()).flatten()
            }
            TokenKind::Eq if self.word(-1).is_some() => {
                let gap = Span::new(self.span(-1).end, self.span(1).start);
                Some(slip("a `:` stands between a name and its value", vec![(gap, ": ".to_string())]))
            }
            TokenKind::Comma => {
                let found = slip("make a `struct` for them, such as `struct Point { x: int, y: int }`", Vec::new());
                Some(found.at(self.span(0), "a value in `( )` can't have several parts"))
            }
            TokenKind::Ident(_) | TokenKind::Int { .. } | TokenKind::Float { .. } | TokenKind::Str(_) | TokenKind::Char(_)
            | TokenKind::FStart | TokenKind::True | TokenKind::False | TokenKind::None
                if self.kind(-1).is_some_and(ends_value) =>
            {
                Some(slip("a `,` is missing between them", vec![(at(self.span(-1).end), ",".to_string())]))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser};

    /// Programs that end too early, or with a token too few or twice, never stop the compiler. What a message changes is
    /// always inside of the program, in order, and only once.
    #[test]
    fn broken_programs_are_explained_too() {
        let more = [
            "from math import sin, cos\nfrom\nfrom a\nuse a::b;\ntype A struct {\n    x: int\n}\nint add(int a) { }",
            "for i := 0; i < 3; i++ { }\nlet x = 1\n) ]",
            "fn f() {\n    for (let i = 0; i <= 3; i += 1) { }\n    for (const x of xs) { }\n    let a, b = 1, 2\n    let y = 1 if x else 2\n}",
            "fn f() {\n    for i, x := range xs { }\n    for _, x := range xs { }\n    for i := range xs { }\n    for (const [k, v] of m) { }\n    x.y[2]++\n    let a = b++\n}",
            "fn f() {\n    println!(\"{} is {n}\", a.b)\n    println!(\"{:?}\", a)\n    println!(\"{}\")\n    print!(\"a\", b)\n    if not a { }\n}",
            "fn f() -> (int, int) {\n    try { } catch e { }\n    println!(1)\n    let v = vec![1]\n    let z = a ?? b\n    print 1\n}",
        ];
        let all = include_str!("../tests/programs/slips.txt").split("\n=== ").skip(1);
        let own = all.map(|part| part.split("\n//> ").next().unwrap_or_default().split_once('\n').map_or("", |(_, src)| src));
        for src in own.chain(more) {
            let (tokens, _) = lexer::lex_with_recovery(src);
            for i in 0..tokens.len() {
                let without = [&tokens[..i], &tokens[i + 1..]].concat();
                let twice = [&tokens[..=i], &tokens[i..]].concat();
                let cut = [&tokens[..i], &tokens[tokens.len() - 1..]].concat();
                for tokens in [without, twice, cut].iter().filter(|tokens| matches!(tokens.last(), Some(t) if t.kind == TokenKind::Eof)) {
                    let (_, mut errors) = parser::parse_with_recovery(tokens);
                    explain(tokens, &mut errors);
                    for error in errors {
                        let mut change = error.change;
                        change.sort_by_key(|(span, _)| (span.start, span.end));
                        assert!(change.iter().all(|(span, _)| span.start <= span.end && span.end <= src.len()), "{src}\n{change:?}");
                        assert!(change.is_sorted_by(|a, b| a.0.end <= b.0.start), "{src}\n{change:?}");
                    }
                }
            }
        }
    }
}
