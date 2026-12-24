//! `kraken lsp`: the language server. Editors start it and talk to it over standard input and
//! output, using the Language Server Protocol.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::panic::{self, AssertUnwindSafe};

use crate::analysis::{
    Analysis, BUILTIN_FUNCTIONS, Kind, METHODS, On, PRIMITIVES, PROBE, Symbol, SymbolId, Ty,
    params_text,
};
use crate::ast::Program;
use crate::format::format_source;
use crate::json::Json;
use crate::lexer;
use crate::lint::{self, Lint, Severity};
use crate::parser;
use crate::span::{Diagnostic, Span};
use crate::token::{Token, TokenKind};

const KEYWORDS: [&str; 21] = [
    "struct", "enum", "fn", "let", "mut", "in", "if", "else", "when", "for", "while", "break",
    "continue", "return", "fails", "fail", "try", "true", "false", "none", "as",
];

/// The largest message we accept, so a broken length can't use up all the memory.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

const TOKEN_TYPES: [&str; 8] = [
    "struct",
    "enum",
    "enumMember",
    "property",
    "function",
    "parameter",
    "variable",
    "method",
];

/// Runs until the editor closes the connection. Returns the exit code.
pub fn run() -> i32 {
    let mut input = io::stdin().lock();
    let mut server = Server::default();
    while let Some(body) = read_message(&mut input) {
        let replies = match Json::parse(&body) {
            Ok(message) => server.handle(&message),
            Err(err) => vec![error_reply(&Json::Null, -32700, &err)],
        };
        let mut out = io::stdout().lock();
        for reply in replies {
            let text = reply.to_string();
            let sent = write!(out, "Content-Length: {}\r\n\r\n{text}", text.len());
            if sent.and_then(|()| out.flush()).is_err() {
                return 1;
            }
        }
        if server.exit {
            break;
        }
    }
    // Leaving without a `shutdown` request first is an error in the protocol.
    i32::from(!server.shutdown)
}

fn read_message(input: &mut impl BufRead) -> Option<String> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length.filter(|&n| n <= MAX_MESSAGE)?];
    input.read_exact(&mut body).ok()?;
    String::from_utf8(body).ok()
}

fn error_reply(id: &Json, code: i32, message: &str) -> Json {
    let error = Json::obj([
        ("code", Json::Num(f64::from(code))),
        ("message", message.into()),
    ]);
    Json::obj([
        ("jsonrpc", "2.0".into()),
        ("id", id.clone()),
        ("error", error),
    ])
}

fn notification(method: &str, params: Json) -> Json {
    Json::obj([
        ("jsonrpc", "2.0".into()),
        ("method", method.into()),
        ("params", params),
    ])
}

#[derive(Default)]
struct Server {
    docs: HashMap<String, Doc>,
    /// True when the editor understands `$1` placeholders in completions.
    snippets: bool,
    shutdown: bool,
    exit: bool,
}

type Reply = Result<Json, (i32, String)>;

impl Server {
    /// Handles one message and returns everything to send back.
    fn handle(&mut self, message: &Json) -> Vec<Json> {
        let method = message.get("method").as_str().unwrap_or_default();
        let id = message.get("id");
        let params = message.get("params");
        if id.is_null() {
            return self.notified(method, params);
        }
        if method.is_empty() {
            // An answer to one of our messages. We never ask anything.
            return Vec::new();
        }
        // A bug in one request shouldn't take the whole server down.
        let reply = panic::catch_unwind(AssertUnwindSafe(|| self.request(method, params)))
            .unwrap_or_else(|_| Err((-32603, format!("`{method}` crashed"))));
        vec![match reply {
            Ok(result) => Json::obj([
                ("jsonrpc", "2.0".into()),
                ("id", id.clone()),
                ("result", result),
            ]),
            Err((code, text)) => error_reply(id, code, &text),
        }]
    }

    fn notified(&mut self, method: &str, params: &Json) -> Vec<Json> {
        let document = params.get("textDocument");
        let Some(uri) = document.get("uri").as_str() else {
            self.exit |= method == "exit";
            return Vec::new();
        };
        let text = match method {
            "textDocument/didOpen" => document.get("text").as_str(),
            // We ask for the whole text on every change, so the last change is the full file.
            "textDocument/didChange" => params
                .get("contentChanges")
                .as_arr()
                .last()
                .and_then(|c| c.get("text").as_str()),
            "textDocument/didClose" => {
                self.docs.remove(uri);
                return vec![publish(uri, Vec::new())];
            }
            _ => None,
        };
        let Some(text) = text else {
            return Vec::new();
        };
        let checked = panic::catch_unwind(|| {
            let doc = Doc::new(text.to_string());
            let problems = doc.problems();
            (doc, problems)
        });
        match checked {
            Ok((doc, problems)) => {
                self.docs.insert(uri.to_string(), doc);
                vec![publish(uri, problems)]
            }
            Err(_) => {
                self.docs.remove(uri);
                vec![publish(uri, Vec::new())]
            }
        }
    }

    fn request(&mut self, method: &str, params: &Json) -> Reply {
        match method {
            "initialize" => {
                let item = params
                    .get("capabilities")
                    .get("textDocument")
                    .get("completion")
                    .get("completionItem");
                self.snippets = item.get("snippetSupport").as_bool().unwrap_or(false);
                return Ok(capabilities());
            }
            "shutdown" => {
                self.shutdown = true;
                return Ok(Json::Null);
            }
            _ => {}
        }
        let uri = params
            .get("textDocument")
            .get("uri")
            .as_str()
            .unwrap_or_default();
        let Some(doc) = self.docs.get(uri) else {
            let known = capability_methods().contains(&method);
            return if known {
                Ok(Json::Null)
            } else {
                Err((-32601, format!("`{method}` isn't supported")))
            };
        };
        let pos = doc.byte(params.get("position"));
        match method {
            "textDocument/hover" => Ok(doc.hover(pos)),
            "textDocument/definition" => Ok(doc.symbol_at(pos).map_or(Json::Null, |id| {
                doc.location(uri, doc.analysis.symbols[id].span)
            })),
            "textDocument/references" => {
                let with_declaration = params.get("context").get("includeDeclaration");
                let skip = usize::from(with_declaration.as_bool() == Some(false));
                Ok(doc
                    .places(pos)
                    .into_iter()
                    .skip(skip)
                    .map(|s| doc.location(uri, s))
                    .collect::<Vec<_>>()
                    .into())
            }
            "textDocument/documentHighlight" => Ok(doc
                .places(pos)
                .into_iter()
                .map(|s| Json::obj([("range", doc.range(s))]))
                .collect::<Vec<_>>()
                .into()),
            "textDocument/prepareRename" => Ok(doc
                .places(pos)
                .into_iter()
                .find(|s| s.start <= pos && pos <= s.end)
                .map_or(Json::Null, |s| doc.range(s))),
            "textDocument/rename" => {
                doc.rename(uri, pos, params.get("newName").as_str().unwrap_or_default())
            }
            "textDocument/documentSymbol" => Ok(doc.outline()),
            "textDocument/completion" => Ok(doc.completion(pos, self.snippets)),
            "textDocument/signatureHelp" => Ok(doc.signature_help(pos)),
            "textDocument/formatting" => Ok(match format_source(&doc.src) {
                Ok(new) => doc
                    .replace_with(&new)
                    .into_iter()
                    .collect::<Vec<_>>()
                    .into(),
                Err(_) => Json::Null,
            }),
            "textDocument/codeAction" => Ok(doc.code_actions(uri, params.get("range"))),
            "textDocument/semanticTokens/full" => Ok(doc.semantic_tokens()),
            _ => Err((-32601, format!("`{method}` isn't supported"))),
        }
    }
}

fn capability_methods() -> [&'static str; 11] {
    [
        "textDocument/hover",
        "textDocument/definition",
        "textDocument/references",
        "textDocument/documentHighlight",
        "textDocument/prepareRename",
        "textDocument/rename",
        "textDocument/documentSymbol",
        "textDocument/completion",
        "textDocument/signatureHelp",
        "textDocument/formatting",
        "textDocument/codeAction",
    ]
}

fn capabilities() -> Json {
    let types: Vec<Json> = TOKEN_TYPES.iter().map(|&t| t.into()).collect();
    let can = Json::obj([
        // 1 means the editor sends the whole text on every change.
        ("textDocumentSync", 1.into()),
        ("hoverProvider", true.into()),
        ("definitionProvider", true.into()),
        ("referencesProvider", true.into()),
        ("documentHighlightProvider", true.into()),
        ("documentSymbolProvider", true.into()),
        ("documentFormattingProvider", true.into()),
        ("codeActionProvider", true.into()),
        (
            "renameProvider",
            Json::obj([("prepareProvider", true.into())]),
        ),
        (
            "completionProvider",
            Json::obj([("triggerCharacters", vec![".".into()].into())]),
        ),
        (
            "signatureHelpProvider",
            Json::obj([("triggerCharacters", vec!["(".into(), ",".into()].into())]),
        ),
        (
            "semanticTokensProvider",
            Json::obj([
                (
                    "legend",
                    Json::obj([
                        ("tokenTypes", types.into()),
                        ("tokenModifiers", Vec::new().into()),
                    ]),
                ),
                ("full", true.into()),
            ]),
        ),
    ]);
    let info = Json::obj([
        ("name", "kraken".into()),
        ("version", env!("CARGO_PKG_VERSION").into()),
    ]);
    Json::obj([("capabilities", can), ("serverInfo", info)])
}

fn publish(uri: &str, diagnostics: Vec<Json>) -> Json {
    notification(
        "textDocument/publishDiagnostics",
        Json::obj([("uri", uri.into()), ("diagnostics", diagnostics.into())]),
    )
}

/// One open file, with everything we know about it.
struct Doc {
    src: String,
    line_starts: Vec<usize>,
    tokens: Vec<Token>,
    program: Program,
    syntax_errors: Vec<Diagnostic>,
    analysis: Analysis,
}

impl Doc {
    fn new(src: String) -> Doc {
        let line_starts = std::iter::once(0)
            .chain(src.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let (tokens, mut syntax_errors) = lexer::lex_with_recovery(&src);
        let (program, errors) = parser::parse_with_recovery(&tokens);
        syntax_errors.extend(errors);
        let analysis = Analysis::new(&program);
        Doc {
            src,
            line_starts,
            tokens,
            program,
            syntax_errors,
            analysis,
        }
    }

    // --- positions: the protocol counts lines from 0 and columns in UTF-16 units ---

    fn position(&self, byte: usize) -> Json {
        let (line, column) = self.line_column(byte);
        Json::obj([("line", line.into()), ("character", column.into())])
    }

    fn line_column(&self, byte: usize) -> (usize, usize) {
        let byte = byte.min(self.src.len());
        let line = self.line_starts.partition_point(|&s| s <= byte) - 1;
        let text = &self.src[self.line_starts[line]..byte];
        (line, text.encode_utf16().count())
    }

    fn byte(&self, position: &Json) -> usize {
        let line = position.get("line").as_usize().unwrap_or(0);
        let Some(&start) = self.line_starts.get(line) else {
            return self.src.len();
        };
        let mut left = position.get("character").as_usize().unwrap_or(0);
        for (i, c) in self.src[start..].char_indices() {
            if left == 0 || c == '\n' {
                return start + i;
            }
            left = left.saturating_sub(c.len_utf16());
        }
        self.src.len()
    }

    fn range(&self, span: Span) -> Json {
        Json::obj([
            ("start", self.position(span.start)),
            ("end", self.position(span.end)),
        ])
    }

    fn location(&self, uri: &str, span: Span) -> Json {
        Json::obj([("uri", uri.into()), ("range", self.range(span))])
    }

    fn edit(&self, span: Span, text: &str) -> Json {
        Json::obj([("range", self.range(span)), ("newText", text.into())])
    }

    /// The smallest single edit that turns this file into `new`, so the cursor stays in place.
    fn replace_with(&self, new: &str) -> Option<Json> {
        if new == self.src {
            return None;
        }
        let (old, new_bytes) = (self.src.as_bytes(), new.as_bytes());
        let mut start = old
            .iter()
            .zip(new_bytes)
            .take_while(|(a, b)| a == b)
            .count();
        while !self.src.is_char_boundary(start) || !new.is_char_boundary(start) {
            start -= 1;
        }
        let mut tail = old[start..]
            .iter()
            .rev()
            .zip(new_bytes[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        while !self.src.is_char_boundary(old.len() - tail)
            || !new.is_char_boundary(new.len() - tail)
        {
            tail -= 1;
        }
        let span = Span::new(start, old.len() - tail);
        Some(self.edit(span, &new[start..new.len() - tail]))
    }

    // --- problems and fixes ---

    fn lints(&self) -> Vec<Lint> {
        if self.syntax_errors.is_empty() {
            lint::check(&self.src, &self.program, &self.analysis)
        } else {
            Vec::new()
        }
    }

    fn problems(&self) -> Vec<Json> {
        let syntax = self.syntax_errors.iter().map(|d| {
            let help = d.note.as_deref();
            self.problem(d.span, 1, "syntax", &d.message, help, false)
        });
        let lints = self.lints();
        let lints = lints.iter().map(|l| {
            let level = match l.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
            };
            self.problem(
                l.span,
                level,
                l.rule,
                &l.message,
                l.help.as_deref(),
                l.unused,
            )
        });
        syntax.chain(lints).collect()
    }

    fn problem(
        &self,
        span: Span,
        level: usize,
        rule: &str,
        message: &str,
        help: Option<&str>,
        unused: bool,
    ) -> Json {
        let text = match help {
            Some(help) => format!("{message}\nhelp: {help}"),
            None => message.to_string(),
        };
        // Tag 1 tells the editor to fade the code.
        let tags = if unused { vec![1.into()] } else { Vec::new() };
        // An error about a whole block is underlined on its first line only. Faded code keeps its
        // full range.
        let first_line = self.src[span.start..span.end].lines().next();
        let span = match first_line {
            Some(line) if !unused => Span::new(span.start, span.start + line.trim_end().len()),
            _ => span,
        };
        Json::obj([
            ("range", self.range(span)),
            ("severity", level.into()),
            ("code", rule.into()),
            ("source", "kraken".into()),
            ("message", text.into()),
            ("tags", tags.into()),
        ])
    }

    fn code_actions(&self, uri: &str, range: &Json) -> Json {
        let (start, end) = (self.byte(range.get("start")), self.byte(range.get("end")));
        let is_formatted = format_source(&self.src).is_ok_and(|new| new == self.src);
        let mut actions = Vec::new();
        for lint in self.lints() {
            if lint.span.start > end || start > lint.span.end {
                continue;
            }
            if let Some(fix) = &lint.fix {
                let mut new = lint::apply(&self.src, fix.edits.clone());
                if is_formatted {
                    new = format_source(&new).unwrap_or(new);
                }
                let edits = self.replace_with(&new).into_iter().collect();
                actions.push(action(uri, &fix.title, edits, fix.safe));
            }
            if lint.severity == Severity::Warning {
                let (line, _) = self.line_column(lint.span.start);
                let at = self.line_starts[line];
                let indent: String = self.src[at..]
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .collect();
                let comment = format!("{indent}// lint: allow({})\n", lint.rule);
                let title = format!("Allow `{}` here", lint.rule);
                let edits = vec![self.edit(Span::new(at, at), &comment)];
                actions.push(action(uri, &title, edits, false));
            }
        }
        actions.into()
    }

    // --- names ---

    fn symbol_at(&self, pos: usize) -> Option<SymbolId> {
        self.analysis.symbol_at(pos)
    }

    /// Everywhere the name at this position is written, with its declaration first.
    fn places(&self, pos: usize) -> Vec<Span> {
        let Some(id) = self.symbol_at(pos) else {
            return Vec::new();
        };
        let symbol = &self.analysis.symbols[id];
        std::iter::once(symbol.span)
            .chain(symbol.uses.iter().copied())
            .map(|span| self.name_inside(span, &symbol.name))
            .collect()
    }

    /// A type written as `(User)` includes its parentheses, so find the name itself.
    fn name_inside(&self, span: Span, name: &str) -> Span {
        match self.src[span.start..span.end].rfind(name) {
            Some(at) => Span::new(span.start + at, span.start + at + name.len()),
            None => span,
        }
    }

    fn rename(&self, uri: &str, pos: usize, name: &str) -> Reply {
        let is_name = lexer::lex(name).is_ok_and(|tokens| {
            matches!(&tokens[..], [t, ..] if matches!(&t.kind, TokenKind::Ident(n) if n == name))
        });
        if !is_name {
            return Err((-32602, format!("`{name}` can't be used as a name")));
        }
        let old = self.symbol_at(pos).map(|id| &self.analysis.symbols[id]);
        if old.is_some_and(|s| s.name == "self" && s.kind == Kind::Param) {
            let text = "`self` always has this name";
            return Err((-32803, text.to_string()));
        }
        if !self.syntax_errors.is_empty() {
            let text = "fix the syntax errors first, so every use can be found";
            return Err((-32803, text.to_string()));
        }
        let edits: Vec<Json> = self
            .places(pos)
            .into_iter()
            .map(|span| self.edit(span, name))
            .collect();
        if edits.is_empty() {
            return Err((-32803, "there is no name here to change".to_string()));
        }
        Ok(workspace_edit(uri, edits))
    }

    /// The `//` comment lines directly above a declaration.
    fn doc_comment(&self, symbol: &Symbol) -> String {
        let (line, _) = self.line_column(symbol.full.start);
        let mut lines = Vec::new();
        for i in (0..line).rev() {
            let text = self.src[self.line_starts[i]..self.line_starts[i + 1]].trim();
            match text.strip_prefix("//") {
                Some(comment) => lines.push(comment.trim_start_matches('/').trim()),
                None => break,
            }
        }
        lines.reverse();
        lines.join("\n")
    }

    fn token_at(&self, pos: usize) -> Option<usize> {
        self.tokens.iter().position(|t| {
            matches!(t.kind, TokenKind::Ident(_)) && t.span.start <= pos && pos <= t.span.end
        })
    }

    fn hover(&self, pos: usize) -> Json {
        if let Some(id) = self.symbol_at(pos) {
            let doc = self.doc_comment(&self.analysis.symbols[id]);
            return hover_text(&self.analysis.describe(id), &doc);
        }
        let Some(i) = self.token_at(pos) else {
            return Json::Null;
        };
        let name = &self.src[self.tokens[i].span.start..self.tokens[i].span.end];
        if i > 0 && self.tokens[i - 1].kind == TokenKind::Dot {
            let on = self.type_before(self.tokens[i].span.start).receiver();
            return METHODS
                .iter()
                .find(|m| m.name == name && (m.on == on || m.on == On::Any))
                .map_or(Json::Null, |m| hover_text(m.signature, m.doc));
        }
        BUILTIN_FUNCTIONS
            .iter()
            .find(|b| b.0 == name)
            .map_or(Json::Null, |b| hover_text(b.1, b.2))
    }

    fn outline(&self) -> Json {
        let symbols = &self.analysis.symbols;
        let entry = |s: &Symbol, kind: usize, detail: String, children: Vec<Json>| {
            Json::obj([
                ("name", s.name.as_str().into()),
                ("detail", detail.into()),
                ("kind", kind.into()),
                ("range", self.range(s.full.merge(s.span))),
                ("selectionRange", self.range(s.span)),
                ("children", children.into()),
            ])
        };
        let mut items = Vec::new();
        for (id, s) in symbols.iter().enumerate() {
            let members = || self.analysis.members(id);
            let function = |s: &Symbol, kind: usize| {
                entry(s, kind, format!("({})", params_text(&s.params)), Vec::new())
            };
            let methods = self.analysis.methods(id).map(|m| function(m, 6));
            items.push(match s.kind {
                Kind::Struct => {
                    let fields = members().map(|m| entry(m, 8, m.ty.to_string(), Vec::new()));
                    entry(s, 23, String::new(), fields.chain(methods).collect())
                }
                Kind::Enum => {
                    let variants =
                        members().map(|m| entry(m, 22, params_text(&m.params), Vec::new()));
                    entry(s, 10, String::new(), variants.chain(methods).collect())
                }
                Kind::Fn => function(s, 12),
                _ => continue,
            });
        }
        items.into()
    }

    // --- completion ---

    /// The type of the value before the dot that comes just before `start`.
    fn type_before(&self, start: usize) -> Ty {
        let word_end = self.src[start..]
            .find(|c: char| !is_word(c))
            .map_or(self.src.len(), |n| start + n);
        let probe = |from: usize, middle: &str, to: usize| {
            let probed = format!("{}{middle}{PROBE}{}", &self.src[..from], &self.src[to..]);
            let (tokens, _) = lexer::lex_with_recovery(&probed);
            let (program, _) = parser::parse_with_recovery(&tokens);
            Analysis::new(&program).probe
        };
        if let Some(ty) = probe(start, "", word_end) {
            return ty;
        }
        // The line isn't finished yet, like `if user.`, so try with only the value and its dot.
        let Some(value) = self.value_before(start) else {
            return Ty::Unknown;
        };
        let (line, _) = self.line_column(value);
        let line_end = self.src[start..]
            .find('\n')
            .map_or(self.src.len(), |n| start + n);
        let middle = format!("{}\n", &self.src[value..start]);
        probe(self.line_starts[line], middle.trim_end(), line_end).unwrap_or(Ty::Unknown)
    }

    /// Where the value before a dot begins: `users[0].name` in `print(users[0].name.`.
    fn value_before(&self, after_dot: usize) -> Option<usize> {
        let mut i = self
            .tokens
            .iter()
            .rposition(|t| t.kind == TokenKind::Dot && t.span.end <= after_dot)?;
        loop {
            // Step over `(...)` and `[...]` to what they belong to.
            i = i.checked_sub(1)?;
            let mut depth = 0usize;
            loop {
                match self.tokens[i].kind {
                    TokenKind::RParen | TokenKind::RBracket => depth += 1,
                    TokenKind::LParen | TokenKind::LBracket => depth = depth.checked_sub(1)?,
                    _ if depth == 0 => break,
                    _ => {}
                }
                i = i.checked_sub(1)?;
            }
            if i == 0 || self.tokens[i - 1].kind != TokenKind::Dot {
                return Some(self.tokens[i].span.start);
            }
            i -= 1;
        }
    }

    fn completion(&self, pos: usize, snippets: bool) -> Json {
        let in_comment_or_text = self.tokens.iter().any(|t| {
            matches!(t.kind, TokenKind::Str(_) | TokenKind::Char(_))
                && t.span.start < pos
                && pos < t.span.end
        }) || self.src[..pos]
            .rsplit('\n')
            .next()
            .is_some_and(|line| line.trim_start().starts_with("//"));
        if in_comment_or_text {
            return Vec::new().into();
        }
        let start = self.src[..pos]
            .rfind(|c: char| !is_word(c))
            .map_or(0, |at| {
                at + self.src[at..].chars().next().map_or(1, char::len_utf8)
            });
        let before = self.src[..start].trim_end();
        let items = if before.ends_with('.') && !before.ends_with("..") {
            self.members_of(&self.type_before(start), snippets)
        } else if let Some(header) = self.header_before(start) {
            self.names_in_header(header, start, snippets)
        } else {
            self.names_at(start, snippets)
        };
        items.into()
    }

    /// The `fn` whose first line the cursor is on, if there is one.
    fn header_before(&self, pos: usize) -> Option<usize> {
        let before = self.tokens.iter().rposition(|t| t.span.end <= pos)?;
        let stop = self.tokens[..=before]
            .iter()
            .rposition(|t| matches!(t.kind, TokenKind::Fn | TokenKind::LBrace))?;
        (self.tokens[stop].kind == TokenKind::Fn).then_some(stop)
    }

    /// What can be written on the first line of a function: types, `from` and `self`. After `from`
    /// come only the parameters, wherever they are in the list.
    fn names_in_header(&self, header: usize, pos: usize, snippets: bool) -> Vec<Json> {
        let line = self.tokens[header..]
            .iter()
            .take_while(|t| !matches!(t.kind, TokenKind::LBrace | TokenKind::Eof));
        let line: Vec<&Token> = line.collect();
        let word = |t: &Token| match &t.kind {
            TokenKind::Ident(name) => name.clone(),
            _ => String::new(),
        };
        if line
            .iter()
            .rfind(|t| t.span.end <= pos)
            .is_some_and(|t| word(t) == "from")
        {
            let params = line.iter().enumerate().filter(|(i, t)| {
                matches!(t.kind, TokenKind::Ident(_))
                    && (line.get(i + 1).is_some_and(|t| t.kind == TokenKind::Colon)
                        || word(t) == "self" && i + 1 < line.len())
            });
            return params
                .map(|(_, t)| item(&word(t), 6, "parameter", ""))
                .collect();
        }
        let mut items = self.names_at(pos, snippets);
        items.push(item(
            "from",
            14,
            "keyword",
            "Says which parameters a borrow comes from: `-> &str from text`.",
        ));
        let depth = self.tokens[..header]
            .iter()
            .fold(0, |depth, t| match t.kind {
                TokenKind::LBrace => depth + 1,
                TokenKind::RBrace => depth - 1,
                _ => depth,
            });
        if depth > 0 {
            items.push(item(
                "self",
                14,
                "keyword",
                "The value a method is called on: `self`, `&self` or `&mut self`.",
            ));
        }
        items
    }

    /// The functions of a type: the ones called on a value, or the ones called on its name.
    fn methods_of(&self, id: SymbolId, on_value: bool, snippets: bool) -> Vec<Json> {
        self.analysis
            .methods(id)
            .filter(|m| m.receiver.is_some() == on_value)
            .map(|m| {
                let (header, doc) = (&m.header, self.doc_comment(m));
                call_item(
                    &m.name,
                    if on_value { 2 } else { 3 },
                    header,
                    &doc,
                    &m.params,
                    snippets,
                )
            })
            .collect()
    }

    fn members_of(&self, ty: &Ty, snippets: bool) -> Vec<Json> {
        if let Ty::TypeName(name) = ty {
            if let Some(id) = self.analysis.global(name) {
                let mut items = self.methods_of(id, false, snippets);
                if self.analysis.symbols[id].kind == Kind::Enum {
                    items.extend(self.analysis.members(id).map(|v| {
                        let fields = params_text(&v.params);
                        call_item(&v.name, 20, &fields, "", &v.params, snippets)
                    }));
                }
                return items;
            }
            let is_float = matches!(name.as_str(), "float" | "f32" | "f64");
            let is_number = !matches!(name.as_str(), "str" | "bool" | "char");
            return ["min", "max", "inf", "nan"]
                .iter()
                .take(if is_float {
                    4
                } else {
                    2 * usize::from(is_number)
                })
                .map(|&c| item(c, 21, name, ""))
                .collect();
        }
        let mut items = Vec::new();
        if let Ty::Named(name) = ty.target()
            && let Some(id) = self.analysis.global(name)
        {
            if self.analysis.symbols[id].kind == Kind::Struct {
                let fields = self.analysis.members(id);
                items.extend(fields.map(|f| item(&f.name, 5, &f.ty.to_string(), "")));
            }
            items.extend(self.methods_of(id, true, snippets));
        }
        if *ty != Ty::Unknown {
            let on = ty.receiver();
            for m in METHODS.iter().filter(|m| m.on == on || m.on == On::Any) {
                let takes_values = !m.signature.contains("()");
                let text = match (takes_values, snippets) {
                    (true, true) => format!("{}($0)", m.name),
                    (true, false) => m.name.to_string(),
                    (false, _) => format!("{}()", m.name),
                };
                items.push(with_text(
                    item(m.name, 2, m.signature, m.doc),
                    &text,
                    snippets,
                ));
            }
        }
        items
    }

    fn names_at(&self, pos: usize, snippets: bool) -> Vec<Json> {
        let mut items = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        // Later declarations hide earlier ones with the same name.
        for (id, s) in self.analysis.symbols.iter().enumerate().rev() {
            let shown = match s.kind {
                Kind::Struct | Kind::Enum | Kind::Fn => true,
                Kind::Field | Kind::Variant | Kind::Method => false,
                _ => s.visible.start <= pos && pos <= s.visible.end && s.name != "_",
            };
            if !shown || seen.contains(&s.name.as_str()) {
                continue;
            }
            seen.push(&s.name);
            let detail = self.analysis.describe(id);
            items.push(match s.kind {
                Kind::Struct => item(&s.name, 22, &detail, &self.doc_comment(s)),
                Kind::Enum => item(&s.name, 13, &detail, &self.doc_comment(s)),
                Kind::Fn => call_item(
                    &s.name,
                    3,
                    &detail,
                    &self.doc_comment(s),
                    &s.params,
                    snippets,
                ),
                _ => item(&s.name, 6, &detail, ""),
            });
        }
        for (name, signature, doc) in BUILTIN_FUNCTIONS {
            let text = if snippets {
                format!("{name}($0)")
            } else {
                name.to_string()
            };
            items.push(with_text(item(name, 3, signature, doc), &text, snippets));
        }
        let types = PRIMITIVES.iter().filter(|&&t| t != "str");
        items.extend(types.map(|t| item(t, 25, "type", "")));
        items.extend(KEYWORDS.iter().map(|k| item(k, 14, "keyword", "")));
        items
    }

    fn signature_help(&self, pos: usize) -> Json {
        // Walk back to the `(` that is still open, counting the commas on the way.
        let mut depth = 0usize;
        let mut commas = 0usize;
        let mut open = None;
        for (i, token) in self.tokens.iter().enumerate().rev() {
            if token.span.end > pos || matches!(token.kind, TokenKind::Eof) {
                continue;
            }
            match token.kind {
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth += 1,
                TokenKind::LParen if depth == 0 => {
                    open = Some(i);
                    break;
                }
                TokenKind::LBracket | TokenKind::LBrace if depth == 0 => return Json::Null,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth -= 1,
                TokenKind::Comma if depth == 0 => commas += 1,
                _ => {}
            }
        }
        let Some(callee) = open.and_then(|i| i.checked_sub(1)) else {
            return Json::Null;
        };
        let span = self.tokens[callee].span;
        let TokenKind::Ident(name) = &self.tokens[callee].kind else {
            return Json::Null;
        };
        let after_dot = callee > 0 && self.tokens[callee - 1].kind == TokenKind::Dot;
        let symbol = self.symbol_at(span.start).or_else(|| {
            if after_dot {
                self.analysis.method_of(&self.type_before(span.start), name)
            } else {
                self.analysis.global(name)
            }
        });
        let (head, params) = match symbol.map(|id| (id, &self.analysis.symbols[id])) {
            // Don't show help while the function itself is being written.
            Some((_, s)) if s.span == span => return Json::Null,
            Some((id, s)) if s.kind == Kind::Struct => {
                let fields = self.analysis.members(id);
                let fields = fields.map(|f| (Some(f.name.clone()), f.ty.clone()));
                (s.name.clone(), fields.collect())
            }
            Some((_, s)) if matches!(s.kind, Kind::Fn | Kind::Method | Kind::Variant) => {
                (s.name.clone(), s.params.clone())
            }
            _ => return Json::Null,
        };
        let labels: Vec<String> = params
            .iter()
            .map(|p| params_text(std::slice::from_ref(p)))
            .collect();
        let signature = Json::obj([
            ("label", format!("{head}({})", labels.join(", ")).into()),
            (
                "parameters",
                labels
                    .into_iter()
                    .map(|l| Json::obj([("label", l.into())]))
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ]);
        Json::obj([
            ("signatures", vec![signature].into()),
            ("activeSignature", 0.into()),
            ("activeParameter", commas.into()),
        ])
    }

    // --- colours ---

    /// Every name with its kind, so editors can colour a parameter differently from a function.
    fn semantic_tokens(&self) -> Json {
        let mut marks: Vec<(Span, usize)> = Vec::new();
        for s in &self.analysis.symbols {
            // Editors colour `self` like a keyword.
            if s.name == "self" {
                continue;
            }
            let kind = match s.kind {
                Kind::Struct => 0,
                Kind::Enum => 1,
                Kind::Variant => 2,
                Kind::Field => 3,
                Kind::Fn => 4,
                Kind::Param => 5,
                Kind::Let { .. } | Kind::Binding => 6,
                Kind::Method => 7,
            };
            let spans = std::iter::once(&s.span).chain(&s.uses);
            marks.extend(spans.map(|&span| (self.name_inside(span, &s.name), kind)));
        }
        marks.sort_by_key(|(span, _)| span.start);
        marks.dedup_by_key(|(span, _)| span.start);
        // Each position is written relative to the one before it.
        let mut data: Vec<Json> = Vec::new();
        let (mut last_line, mut last_column) = (0, 0);
        for (span, kind) in marks {
            let (line, column) = self.line_column(span.start);
            let length = self.src[span.start..span.end].encode_utf16().count();
            let from = if line == last_line { last_column } else { 0 };
            for n in [line - last_line, column - from, length, kind, 0] {
                data.push(n.into());
            }
            (last_line, last_column) = (line, column);
        }
        Json::obj([("data", data.into())])
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn hover_text(code: &str, doc: &str) -> Json {
    let text = if doc.is_empty() {
        format!("```kraken\n{code}\n```")
    } else {
        format!("```kraken\n{code}\n```\n\n{doc}")
    };
    let contents = Json::obj([("kind", "markdown".into()), ("value", text.into())]);
    Json::obj([("contents", contents)])
}

fn workspace_edit(uri: &str, edits: Vec<Json>) -> Json {
    Json::obj([("changes", Json::obj([(uri, edits.into())]))])
}

fn action(uri: &str, title: &str, edits: Vec<Json>, preferred: bool) -> Json {
    Json::obj([
        ("title", title.into()),
        ("kind", "quickfix".into()),
        ("isPreferred", preferred.into()),
        ("edit", workspace_edit(uri, edits)),
    ])
}

fn item(label: &str, kind: usize, detail: &str, doc: &str) -> Json {
    let mut entries = vec![
        ("label".to_string(), label.into()),
        ("kind".to_string(), kind.into()),
        ("detail".to_string(), detail.into()),
    ];
    if !doc.is_empty() {
        entries.push(("documentation".to_string(), doc.into()));
    }
    Json::Obj(entries)
}

/// Sets the text that a completion inserts, when it isn't just the name.
fn with_text(item: Json, text: &str, snippets: bool) -> Json {
    let Json::Obj(mut entries) = item else {
        return item;
    };
    entries.push(("insertText".to_string(), text.into()));
    // 2 means the text is a snippet, 1 means plain text.
    let format = if snippets { 2 } else { 1 };
    entries.push(("insertTextFormat".to_string(), format.into()));
    Json::Obj(entries)
}

/// A completion for something that is called, with the cursor placed between the parentheses.
fn call_item(
    name: &str,
    kind: usize,
    detail: &str,
    doc: &str,
    params: &[(Option<String>, Ty)],
    snippets: bool,
) -> Json {
    let text = match (params.is_empty(), snippets) {
        // An empty variant is written without parentheses.
        (true, _) if kind == 20 => name.to_string(),
        (true, _) => format!("{name}()"),
        (false, true) => format!("{name}($0)"),
        (false, false) => name.to_string(),
    };
    with_text(item(name, kind, detail, doc), &text, snippets)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URI: &str = "file:///main.kr";

    /// Opens a file. `|` marks the cursor and is taken out.
    fn open(marked: &str) -> (Server, Json, Vec<Json>) {
        let at = marked.find('|').expect("a cursor");
        let src = marked.replacen('|', "", 1);
        let mut server = Server {
            snippets: true,
            ..Server::default()
        };
        let document = Json::obj([("uri", URI.into()), ("text", src.as_str().into())]);
        let sent = server.handle(&notification(
            "textDocument/didOpen",
            Json::obj([("textDocument", document)]),
        ));
        let position = Doc::new(src).position(at);
        (server, position, sent)
    }

    fn ask(marked: &str, method: &str, extra: Vec<(&str, Json)>) -> Json {
        let (mut server, position, _) = open(marked);
        let mut params = vec![
            ("textDocument".to_string(), Json::obj([("uri", URI.into())])),
            ("position".to_string(), position),
        ];
        params.extend(extra.into_iter().map(|(k, v)| (k.to_string(), v)));
        let request = Json::obj([
            ("id", 1.into()),
            ("method", format!("textDocument/{method}").into()),
            ("params", Json::Obj(params)),
        ]);
        server.handle(&request)[0].clone()
    }

    /// Applies the edits in a reply to the file.
    fn edited(marked: &str, edits: &Json) -> String {
        let doc = Doc::new(marked.replacen('|', "", 1));
        let edits = edits
            .as_arr()
            .iter()
            .map(|e| {
                let range = e.get("range");
                let span = Span::new(doc.byte(range.get("start")), doc.byte(range.get("end")));
                (
                    span,
                    e.get("newText").as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        lint::apply(&doc.src, edits)
    }

    fn labels(marked: &str) -> Vec<String> {
        ask(marked, "completion", Vec::new())
            .get("result")
            .as_arr()
            .iter()
            .filter_map(|i| i.get("label").as_str().map(String::from))
            .collect()
    }

    fn hover(marked: &str) -> String {
        ask(marked, "hover", Vec::new())
            .get("result")
            .get("contents")
            .get("value")
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    const TYPES: &str = "struct User { name: str, age: int }\nenum Shape { Circle(r: f64), Dot }\n";

    #[test]
    fn positions_count_utf16_units() {
        let doc = Doc::new("a\nlet é = \"😀\" x".to_string());
        let x = doc.src.find('x').expect("x");
        assert_eq!(doc.line_column(x), (1, 13));
        let position = doc.position(x);
        assert_eq!(doc.byte(&position), x);
        let far = Json::obj([("line", 99.into()), ("character", 0.into())]);
        assert_eq!(doc.byte(&far), doc.src.len());
        let past_end = Json::obj([("line", 0.into()), ("character", 50.into())]);
        assert_eq!(doc.byte(&past_end), 1);
    }

    #[test]
    fn problems_are_published() {
        let (_, _, sent) = open("fn main() { let a = 1 }|");
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].get("code").as_str(), Some("unused-variable"));
        assert_eq!(problems[0].get("tags").as_arr().len(), 1);
        let (_, _, sent) = open("fn main() {\n    when 1 {\n        2 {}\n    }\n}|");
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        let end = problems[0].get("range").get("end");
        assert_eq!(end.get("line").as_usize(), Some(1));
        assert_eq!(end.get("character").as_usize(), Some(12));
        let (_, _, sent) = open("fn main( {|");
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        assert_eq!(problems[0].get("code").as_str(), Some("syntax"));
    }

    #[test]
    fn hover_shows_the_declaration_and_its_comment() {
        let src =
            "// Adds one.\nfn inc(n: int) -> int { return n + 1 }\nfn main() { print(in|c(1)) }";
        assert_eq!(
            hover(src),
            "```kraken\nfn inc(n: int) -> int\n```\n\nAdds one."
        );
        let main = format!("{TYPES}fn main() {{ let mut l = [1]; l.pu|sh(2); print(l.len()) }}");
        assert!(hover(&main).contains("push(item: T)"), "{}", hover(&main));
        assert!(hover("fn main() { pri|nt(1) }").contains("print(...)"));
        let map = hover("fn main() { let m = [str(\"a\"): 1]; print(m.con|tains(\"a\")) }");
        assert!(map.contains("a `&str` works too"), "{map}");
        assert_eq!(hover("fn main() { | }"), "");
    }

    #[test]
    fn completion_after_a_dot() {
        let main = |body: &str| format!("{TYPES}fn main(u: &User, us: [User]) {{\n{body}\n}}\n");
        assert_eq!(labels(&main("u.|")), ["name", "age", "copy"]);
        assert_eq!(labels(&main("u.na|\nprint(1)")), ["name", "age", "copy"]);
        assert_eq!(labels(&main("let s = Shape.|")), ["Circle", "Dot"]);
        assert!(labels(&main("for x in &us { print(x.|) }")).contains(&"age".to_string()));
        assert!(labels(&main("us.|")).contains(&"push".to_string()));
        assert!(labels(&main("us[0].name.|")).contains(&"slice".to_string()));
        assert_eq!(labels(&main("let m = u8.|")), ["min", "max"]);
        assert_eq!(labels(&main("let m = \"u.|\"")), [""; 0]);
        assert_eq!(labels(&main("// u.|")), [""; 0]);
    }

    #[test]
    fn arrays() {
        let main = |body: &str| format!("{TYPES}fn main(us: &[User; 3]) {{\n{body}\n}}\n");
        assert!(
            hover(&main("let gr|id = [[0; 4]; 2]\nprint(grid[0][0])")).contains("[[int; 4]; 2]")
        );
        assert!(hover(&main("let x|s: [int; 3] = [1, 2, 3]\nprint(xs[0])")).contains("[int; 3]"));
        assert!(hover(&main("let ro|w = [[0; 4]; 2][0]\nprint(row[0])")).contains("[int; 4]"));
        assert!(hover(&main("print(us.le|n())")).contains("fixed by its type"));
        let on_array = labels(&main("us.|"));
        assert!(on_array.contains(&"len".to_string()) && on_array.contains(&"get".to_string()));
        assert!(!on_array.contains(&"push".to_string()) && !on_array.contains(&"pop".to_string()));
        assert!(labels(&main("us[0].|")).contains(&"age".to_string()));
        assert!(labels(&main("for u in us { print(u.|) }")).contains(&"age".to_string()));
        assert!(labels(&main("let a = [0; 4]\na.|")).contains(&"len".to_string()));
    }

    /// A struct and an enum with functions inside them.
    const METHODS_SRC: &str = "\
struct Parser {
    text: &str
    pos: int
    // Starts at the beginning.
    fn new(text: &str) -> Parser { return Parser(text: text, pos: 0) }
    // Reads one letter.
    fn next(&mut self, by: int) -> &str from self.text { self.pos += by return_it() return self.text }
}
enum Light {
    On, Off
    fn first() -> Light { return Light.On }
    fn is_on(&self) -> bool { return true }
}
fn return_it() {}
";

    #[test]
    fn methods() {
        let types = METHODS_SRC.replace(" return_it() return", "\n return_it()\n return");
        let main = |body: &str| format!("{types}fn main(l: &Light) {{\n{body}\n}}\n");
        assert_eq!(labels(&main("let p = Parser.|")), ["new"]);
        assert_eq!(labels(&main("let p = Light.|")), ["first", "On", "Off"]);
        assert_eq!(labels(&main("l.|")), ["is_on", "copy"]);
        let p = "let mut p = Parser.new(\"abc\")\n";
        let members = ["text", "pos", "next", "copy"];
        assert_eq!(labels(&main(&format!("{p}p.|"))), members);
        assert_eq!(labels(&main(&format!("{p}if p.|"))), members);
        assert_eq!(
            labels(&main(&format!("{p}p.next(1).|")))[..2],
            ["len", "is_empty"]
        );

        let shown = hover(&main(&format!("{p}print(p.ne|xt(1))")));
        assert!(shown.contains("fn Parser.next(&mut self, by: int) -> &str from self.text"));
        assert!(shown.contains("Reads one letter."));
        assert!(hover(&main("let p = Parser.n|ew(\"a\")")).contains("Starts at the beginning."));
        assert!(hover(&main("let mut xs = [1, 2]\nxs.sw|ap(0, 1)")).contains("Swaps two items"));

        let help = |body: &str| {
            let reply = ask(&main(body), "signatureHelp", Vec::new());
            let all = reply.get("result").get("signatures");
            let first = all.as_arr().first().cloned();
            first.and_then(|s| s.get("label").as_str().map(String::from))
        };
        assert_eq!(
            help(&format!("{p}print(p.next(|1))")).as_deref(),
            Some("next(by: int)")
        );
        assert_eq!(
            help(&format!("{p}p.next(|")).as_deref(),
            Some("next(by: int)")
        );
        assert_eq!(
            help("let p = Parser.new(|").as_deref(),
            Some("new(text: &str)")
        );

        let file = main(&format!("{p}print(p.ne|xt(1))"));
        let reply = ask(&file, "rename", vec![("newName", "advance".into())]);
        let edits = reply.get("result").get("changes").get(URI).clone();
        let plain = file.replacen('|', "", 1);
        assert_eq!(edited(&file, &edits), plain.replace("next(", "advance("));
        // `from self.text` changes with the field.
        let file = types.replacen("text: &str\n", "te|xt: &str\n", 1);
        let reply = ask(&file, "rename", vec![("newName", "src".into())]);
        let edits = reply.get("result").get("changes").get(URI).clone();
        let after = edited(&file, &edits);
        assert!(after.contains("-> &str from self.src {") && after.contains("Parser(src: text"));
        let file = types.replacen("self.pos", "se|lf.pos", 1);
        let reply = ask(&file, "rename", vec![("newName", "me".into())]);
        assert_eq!(
            reply.get("error").get("message").as_str(),
            Some("`self` always has this name")
        );

        let reply = ask(&format!("|{types}"), "documentSymbol", Vec::new());
        let children = |i: usize| {
            reply.get("result").as_arr()[i]
                .get("children")
                .as_arr()
                .len()
        };
        assert_eq!((children(0), children(1)), (4, 4));
    }

    #[test]
    fn completion_in_a_function_header() {
        let found = labels("fn pick(a: &str, b: &str) -> &str |");
        assert!(found.contains(&"from".to_string()) && !found.contains(&"self".to_string()));
        assert_eq!(
            labels("fn pick(a: &str, b: &str) -> &str from |"),
            ["a", "b"]
        );
        assert_eq!(
            labels("struct S {\n    fn f(&self, out: &mut [&str] from |, a: &str) {}\n}"),
            ["self", "out", "a"]
        );
        assert!(labels("struct S {\n    fn f(&|\n}").contains(&"self".to_string()));
        assert!(!labels("fn main() {\n    |\n}").contains(&"from".to_string()));
    }

    #[test]
    fn completion_on_unfinished_lines() {
        for line in [
            "if u.|",
            "when u.|",
            "while u.|",
            "for x in u.|",
            "let a = u.|",
            "return u.|",
            "print(1, u.|",
            "print(u.name u.|)",
            "if us[0].|",
            "print(1 us[f(0, 1)].|",
            "u.name = = u.|",
        ] {
            let src = format!("{TYPES}fn main(u: &User, us: [User]) {{\n    {line}\n}}\n");
            assert_eq!(labels(&src), ["name", "age", "copy"], "{line}");
        }
    }

    #[test]
    fn completion_of_names() {
        let src =
            "fn main() {\n    let first = 1\n    { let hidden = 2 }\n    fi|\n    let later = 3\n}";
        let found = labels(src);
        for name in ["first", "main", "print", "while", "f64"] {
            assert!(found.contains(&name.to_string()), "{name}");
        }
        for name in ["hidden", "later"] {
            assert!(!found.contains(&name.to_string()), "{name}");
        }
    }

    #[test]
    fn rename_changes_every_use() {
        let src = "struct Us|er { a: int }\nfn f(u: &(User), l: [User]) -> User? { return User(a: u.a + l[0].a) }";
        let reply = ask(src, "rename", vec![("newName", "Person".into())]);
        let changes = reply.get("result").get("changes").get(URI).clone();
        assert_eq!(
            edited(src, &changes),
            "struct Person { a: int }\nfn f(u: &(Person), l: [Person]) -> Person? { return Person(a: u.a + l[0].a) }"
        );
        for bad in ["while", "a b", "", "1x"] {
            let reply = ask(src, "rename", vec![("newName", bad.into())]);
            assert!(!reply.get("error").is_null(), "{bad}");
        }
    }

    #[test]
    fn references_and_definition() {
        let src = "fn main() { let a = 1; print(a|, a) }";
        let reply = ask(src, "references", Vec::new());
        assert_eq!(reply.get("result").as_arr().len(), 3);
        let start = |j: &Json| j.get("range").get("start").get("character").as_usize();
        let reply = ask(src, "definition", Vec::new());
        assert_eq!(start(reply.get("result")), Some(16));
    }

    #[test]
    fn signature_help_follows_the_commas() {
        let active = |src: &str| {
            let reply = ask(src, "signatureHelp", Vec::new());
            let result = reply.get("result");
            let label = result.get("signatures").as_arr().first().cloned();
            (
                label.and_then(|l| l.get("label").as_str().map(String::from)),
                result.get("activeParameter").as_usize(),
            )
        };
        let f = "fn add(a: int, b: int) -> int { return a + b }\n";
        let label = Some("add(a: int, b: int)".to_string());
        assert_eq!(
            active(&format!("{f}fn main() {{ print(add([1, 2], |)) }}")),
            (label.clone(), Some(1))
        );
        // The call isn't finished yet, which is when this is needed most.
        assert_eq!(
            active(&format!("{f}fn main() {{\n    add(|\n}}")),
            (label, Some(0))
        );
        assert_eq!(active("fn main(|) {}"), (None, None));
    }

    #[test]
    fn quick_fixes() {
        let src = "enum Shape {\n    Circle(r: f64)\n    Rect(w: f64, h: f64)\n}\n\nfn area(s: &Shape) {\n    wh|en s {\n        Circle(r) { print(r) }\n    }\n}\n";
        let (_, position, _) = open(src);
        let range = Json::obj([("start", position.clone()), ("end", position)]);
        let reply = ask(src, "codeAction", vec![("range", range)]);
        let actions = reply.get("result").as_arr();
        assert_eq!(
            actions[0].get("title").as_str(),
            Some("Add a `Rect(w, h)` arm")
        );
        let edits = actions[0].get("edit").get("changes").get(URI);
        let fixed = edited(src, edits);
        assert!(
            fixed.contains("        Circle(r) { print(r) }\n        Rect(w, h) {}\n    }"),
            "{fixed}"
        );
    }

    #[test]
    fn formatting_is_one_small_edit() {
        let src = "fn main() {\n    print(\"é\" ,1)\n}\n|";
        let reply = ask(src, "formatting", Vec::new());
        let edits = reply.get("result");
        assert_eq!(edits.as_arr().len(), 1);
        assert_eq!(edited(src, edits), "fn main() {\n    print(\"é\", 1)\n}\n");
        assert!(
            ask("fn main( {|", "formatting", Vec::new())
                .get("result")
                .is_null()
        );
    }

    #[test]
    fn semantic_tokens_are_relative() {
        let reply = ask(
            "|fn f(a: int) {\n    print(a)\n}",
            "semanticTokens/full",
            Vec::new(),
        );
        let data: Vec<_> = reply
            .get("result")
            .get("data")
            .as_arr()
            .iter()
            .map(Json::as_usize)
            .collect();
        let want = [0, 3, 1, 4, 0, 0, 2, 1, 5, 0, 1, 10, 1, 5, 0];
        assert_eq!(data, want.map(Some));
    }

    #[test]
    fn the_outline_nests_fields() {
        let reply = ask(
            &format!("|{TYPES}fn main() {{}}"),
            "documentSymbol",
            Vec::new(),
        );
        let items = reply.get("result").as_arr();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].get("children").as_arr().len(), 2);
    }

    #[test]
    fn unfinished_files_never_crash() {
        let src = include_str!("../examples/showcase.kr");
        for end in (0..src.len())
            .step_by(7)
            .filter(|&i| src.is_char_boundary(i))
        {
            let doc = Doc::new(src[..end].to_string());
            doc.problems();
            doc.completion(end, true);
            doc.signature_help(end);
            doc.hover(end);
            doc.outline();
            doc.semantic_tokens();
        }
    }

    #[test]
    fn unknown_requests_get_an_error() {
        let mut server = Server::default();
        let request = Json::obj([("id", 7.into()), ("method", "nope".into())]);
        let reply = &server.handle(&request)[0];
        assert_eq!(reply.get("id").as_usize(), Some(7));
        assert!(!reply.get("error").is_null());
        let note = Json::obj([("method", "$/setTrace".into())]);
        assert!(server.handle(&note).is_empty());
    }
}
