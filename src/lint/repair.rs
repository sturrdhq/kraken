//! Quick fixes for what the compiler refuses. Each one follows from the code of the error and its
//! place in the file.

use super::Fix;
use crate::analysis::{Analysis, Kind, Len, Symbol, SymbolId, Ty, methods_on};
use crate::ast::{
    BinaryOp, Block, CallArg, ElseBranch, Expr, ExprKind, FnDecl, Import, ImportKind,
    Item, Node, Program, Stmt, StmtKind, TypeExpr, TypeKind, UnaryOp, in_block, in_expr,
};
use crate::names::without_modules;
use crate::span::{Diagnostic, Span};
use crate::token::{Token, TokenKind};
use crate::types::HASHABLE;

/// An error can have several answers, such as `try` and `else`. The best one is the first.
pub struct Repair<'a> {
    pub src: &'a str,
    pub program: &'a Program,
    pub analysis: &'a Analysis,
    /// Without the ends of the lines.
    pub tokens: &'a [Token],
}

/// Structs in structs in structs are written out up to here.
const MAX_DEPTH: usize = 3;

impl<'a> Repair<'a> {
    pub fn for_error(&self, error: &Diagnostic) -> Vec<Fix> {
        let fix = match error.code {
            Some("missing-field" | "field-count" | "variant-arguments" | "argument-count") => {
                self.add_fields(error.span)
            }
            Some("unhandled-error" | "unhandled-error-of-version") => {
                return self.handle_error(error);
            }
            Some("ambiguous-else") => return self.handle_first(error),
            Some("wrong-try" | "wrong-else" | "no-value") if cannot_fail_now(error) => {
                self.leave_out(error.span)
            }
            Some("wrong-try" | "wrong-fail") => return self.allow_failing(error),
            Some("type-mismatch") => self.borrow_mutably(error),
            Some("next-needs-mut") => {
                let value = self.expr_at(error.span, |_| true);
                let fix = |value| {
                    self.with_mut(value, false)
                        .or_else(|| self.source_of(value, false))
                };
                value.and_then(fix)
            }
            Some("read-only-borrow") => self.make_mutable(error.span),
            Some("borrowed-temporary") => self.keep_value(error),
            Some("closure-ref") => self.without_ref(error.span),
            _ => remove_import(self.program, error),
        };
        fix.into_iter().collect()
    }

    // --- finding the place ---

    /// The innermost expression with exactly this place that fits.
    fn expr_at(&self, at: Span, fits: impl Fn(&Expr) -> bool) -> Option<&'a Expr> {
        let mut found = None;
        self.each_around(at, &mut |node| match node {
            Node::Expr(expr) if expr.span == at && fits(expr) => found = Some(expr),
            _ => {}
        });
        found
    }

    /// Looks at everything in the function, test or constant that has this place in it. What is
    /// outside comes before what is in it.
    fn each_around(&self, at: Span, look: &mut dyn FnMut(Node<'a>)) {
        for item in &self.program.items {
            match item {
                Item::Const(c) if has(c.span, at) => c.value.iter().for_each(|value| in_expr(value, look)),
                Item::Test(t) if has(t.span, at) => in_block(&t.body, look),
                _ => {}
            }
        }
        if let Some(function) = self.function_at(at) {
            in_block(&function.body, look);
        }
    }

    fn function_at(&self, at: Span) -> Option<&'a FnDecl> {
        let mut functions = self.program.items.iter().flat_map(Item::written_functions);
        functions.find(|f| has(f.span, at))
    }

    /// True for the `key` in an `impl Hashable`. A map only calls it with a `&`, and it can't fail.
    fn is_key(&self, function: &FnDecl) -> bool {
        let is_around = |item: &Item| matches!(item, Item::Impl(i) if has(i.span, function.span) && names_trait(&i.of_trait, HASHABLE));
        self.program.items.iter().any(is_around)
    }

    fn token_after(&self, pos: usize) -> Option<&'a Token> {
        let i = self.tokens.partition_point(|t| t.span.start < pos);
        self.tokens.get(i)
    }

    /// The last tokens before this place. The one that is closest comes first.
    fn tokens_before(&self, pos: usize) -> impl Iterator<Item = &'a TokenKind> {
        let i = self.tokens.partition_point(|t| t.span.end <= pos);
        self.tokens[..i].iter().rev().map(|t| &t.kind)
    }

    /// The variable, function or type whose name is written here.
    fn symbol(&self, name: Span) -> Option<SymbolId> {
        let is_here = |s: &Symbol| s.file == 0 && s.span == name || s.uses.contains(&name);
        self.analysis.symbols.iter().position(is_here)
    }

    // --- values ---

    /// A value of this type with nothing in it, such as `0`, `""` or `[]`. There is none for a type
    /// that opens something, or that this file can't make.
    fn empty_value(&self, ty: &Ty, depth: usize) -> Option<String> {
        let text = match ty {
            Ty::AnyInt => "0",
            Ty::AnyFloat => "0.0",
            Ty::Opt(_) | Ty::None => "none",
            Ty::List(_) => "[]",
            Ty::Map(..) => "[:]",
            ty if *ty == Ty::view() => "\"\"",
            Ty::Named(name) => match name.as_str() {
                "f32" | "f64" | "float" => "0.0",
                "bool" => "false",
                "char" => "' '",
                "str" => "str(\"\")",
                name if is_whole_number(name) => "0",
                _ => return self.empty_item(ty, depth),
            },
            Ty::Generic(..) => return self.empty_item(ty, depth),
            Ty::Array(_, Len::Number(0)) => "[]",
            // The constants in it can belong to another file.
            Ty::Array(_, Len::Written(_)) => return None,
            Ty::Array(item, Len::Number(len)) => {
                let value = self.empty_value(item, depth)?;
                // Only a value that can be copied can stand in front of the `;`.
                return match len {
                    _ if item.copies() => Some(format!("[{value}; {len}]")),
                    1..=4 => Some(format!("[{}]", vec![value; *len].join(", "))),
                    _ => None,
                };
            }
            _ => return None,
        };
        Some(text.to_string())
    }

    /// The first variant without fields, or a struct with only empty fields.
    fn empty_item(&self, ty: &Ty, depth: usize) -> Option<String> {
        let analysis = self.analysis;
        let id = analysis.type_called(ty.parts()?.0)?;
        if depth == MAX_DEPTH || !analysis.can_write(ty) || analysis.closes(ty) {
            return None;
        }
        let item = &analysis.symbols[id];
        let mut members = analysis.members(id);
        if item.kind == Kind::Enum {
            let variant = members.find(|v| v.params.is_empty())?;
            return Some(format!("{}.{}", item.shown, variant.name));
        }
        let types = analysis.types_in(ty);
        let field = |field: &Symbol| {
            let value = self.empty_value(&field.ty.fill(&types), depth + 1)?;
            let is_open = analysis.is_visible(field);
            is_open.then(|| format!("{}: {value}", field.name))
        };
        let fields: Option<Vec<String>> = members.map(field).collect();
        Some(format!("{}({})", item.shown, fields?.join(", ")))
    }

    /// A variable with this name and type, or an empty value. If there is neither, it's the name, which
    /// the compiler then asks for. This is `None` for a field without a name.
    fn value_for(&self, name: &str, ty: &Ty, at: usize) -> Option<String> {
        let is_same = |s: &&Symbol| {
            let is_here = s.visible.start <= at && at < s.visible.end;
            s.file == 0 && s.kind.is_local() && s.name == name && is_here
        };
        // A variable can hide an earlier one.
        let variable = self.analysis.symbols.iter().rfind(is_same);
        // `let n = 4` makes an `int`.
        let own = variable.map(|s| s.ty.settled());
        let own = match (&own, ty) {
            (Some(own), ty) if own == ty => name.to_string(),
            (
                Some(own),
                Ty::Ref {
                    mutable: true,
                    inner,
                },
            ) if own == &**inner => format!("&mut {name}"),
            (Some(own), Ty::Ref { inner, .. }) if own == &**inner => format!("&{name}"),
            _ => self.empty_value(ty, 0).unwrap_or(name.to_string()),
        };
        (!own.is_empty()).then_some(own)
    }

    // --- the fixes ---

    /// New arms of a `when` that gives a value need one too: `Rect(w, h) { 0 }`.
    pub fn fill_arms(&self, when: Span, fix: &mut Fix) {
        let test = self.program.items.iter().find_map(|item| match item {
            Item::Test(t) if has(t.span, when) => Some(&t.body),
            _ => None,
        });
        let body = self.function_at(when).map(|f| &f.body).or(test);
        let is_dropped = body.is_some_and(|body| drops(body, when));
        let ty = self.type_at(when).filter(|_| !is_dropped);
        let value = ty.and_then(|ty| self.empty_value(ty, 0));
        for (_, text) in &mut fix.edits {
            if let Some(value) = &value {
                *text = text.replace(" {}", &format!(" {{ {value} }}"));
            }
            // Nothing in `f"{...}"` can go to another line.
            if self.is_in_text(when.start) {
                *text = text.replace('\n', " ");
            }
        }
    }

    /// `User(name: "a")` without the other fields, or `Shape.Rect(1)` without the second value.
    fn add_fields(&self, at: Span) -> Option<Fix> {
        let is_call = |e: &Expr| matches!(e.kind, ExprKind::Call { .. });
        let ExprKind::Call { callee, args } = &self.expr_at(at, is_call)?.kind else {
            return None;
        };
        let id = self.analysis.target(self.symbol(name_of(callee)?)?);
        let made = &self.analysis.symbols[id];
        if !matches!(made.kind, Kind::Struct | Kind::Variant) {
            return None;
        }
        // The type of the whole call says what each `T` is.
        let types = self
            .type_at(at)
            .map(|ty| self.analysis.types_in(ty))
            .unwrap_or_default();
        let fields: Vec<(&str, Ty, bool)> = match made.kind {
            Kind::Struct => {
                // The ones after it are given by their place, or they have names. So none of them moves.
                let fields = self.analysis.members(id).filter(|f| f.default.is_none() || !args.is_empty() && args[0].name.is_none());
                let field =
                    |f: &'a Symbol| (&f.name[..], f.ty.fill(&types), self.analysis.is_visible(f));
                fields.map(field).collect()
            }
            _ => {
                let fields = made.params.iter();
                let field = |(name, ty): &'a (Option<String>, Ty)| {
                    (name.as_deref().unwrap_or(""), ty.fill(&types), true)
                };
                fields.map(field).collect()
            }
        };
        // The fields of a variant don't need a name: `Rect(int, int)`.
        let has_names =
            args.iter().all(|a| a.name.is_some()) && fields.iter().all(|f| !f.0.is_empty());
        let is_given = |i: usize, name: &str| match has_names {
            true => args
                .iter()
                .any(|a| a.name.as_ref().is_some_and(|n| n.name == name)),
            false => i < args.len(),
        };
        let missing: Vec<&(&str, Ty, bool)> = fields
            .iter()
            .enumerate()
            .filter(|(i, f)| !is_given(*i, f.0))
            .map(|(_, f)| f)
            .collect();
        // Another module can't fill in a private field.
        if missing.is_empty() || missing.iter().any(|(_, _, is_open)| !is_open) {
            return None;
        }
        let write = |(name, ty, _): &&(&str, Ty, bool)| {
            let value = self.value_for(name, ty, at.start)?;
            Some(if has_names {
                format!("{name}: {value}")
            } else {
                value
            })
        };
        let texts: Option<Vec<String>> = missing.iter().map(write).collect();
        let edit = self.after_args(callee, args, &texts?)?;
        let title = match missing[..] {
            [("", ..)] => "Add the missing value".to_string(),
            [(name, ..)] => format!("Add the missing field `{name}`"),
            _ => format!("Add the {} missing fields", missing.len()),
        };
        Some(Fix {
            title,
            safe: false,
            edits: vec![edit],
        })
    }

    /// Where more arguments go. They get lines of their own if the ones before have them.
    fn after_args(
        &self,
        callee: &Expr,
        args: &[CallArg],
        texts: &[String],
    ) -> Option<(Span, String)> {
        let open = self
            .token_after(callee.span.end)
            .filter(|t| t.kind == TokenKind::LParen)?;
        let (Some(first), Some(last)) = (args.first(), args.last()) else {
            let at = Span::new(open.span.end, open.span.end);
            return Some((at, texts.join(", ")));
        };
        let has_lines = self.src[open.span.end..first.span.start].contains('\n');
        let before = match has_lines {
            true => format!(",{}{}", self.new_line(), self.indent_of(last.span.start)),
            false => ", ".to_string(),
        };
        let text = texts.iter().map(|text| format!("{before}{text}")).collect();
        Some((Span::new(last.span.end, last.span.end), text))
    }

    fn new_line(&self) -> &'static str {
        if self.src.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        }
    }

    /// `risky()`, where nothing says what happens if it fails.
    fn handle_error(&self, error: &Diagnostic) -> Vec<Fix> {
        // After `if let x = `, the `else` comes behind the block, and the compiler shows what to write.
        let mut is_in_if = false;
        self.each_around(error.span, &mut |node| {
            is_in_if |= match node {
                Node::Expr(Expr { kind: ExprKind::Let { value, .. }, .. }) => value.span == error.span,
                Node::Stmt(Stmt { kind: StmtKind::Let { value, .. }, span }) => {
                    value.span == error.span && self.tokens_before(span.start).next() == Some(&TokenKind::If)
                }
                _ => false,
            };
        });
        if is_in_if {
            return Vec::new();
        }
        // `n` after `let n = risky()` is wrong too, but the call is the one to change.
        let call = self.expr_at(error.span, |e| matches!(e.kind, ExprKind::Call { .. }));
        // The compiler says this only if the function fails with the same type.
        let can_pass_on = error
            .help
            .as_deref()
            .is_some_and(|help| help.starts_with("use `try ") || help.contains(crate::checker::TO_CALLER));
        call.map_or(Vec::new(), |_| self.handle(error.span, can_pass_on))
    }

    /// `find(1) else 0`, where the call can fail and can also give `none`.
    fn handle_first(&self, error: &Diagnostic) -> Vec<Fix> {
        let is_else = |e: &Expr| matches!(e.kind, ExprKind::ElseValue { .. });
        let can_pass_on = error
            .help
            .as_deref()
            .is_some_and(|help| help.contains("`try`"));
        match self.expr_at(error.span, is_else).map(|e| &e.kind) {
            Some(ExprKind::ElseValue { expr, .. }) => self.handle(expr.span, can_pass_on),
            _ => Vec::new(),
        }
    }

    /// Every way to handle the error of the value at this place.
    fn handle(&self, at: Span, can_pass_on: bool) -> Vec<Fix> {
        let pass_on = |title: String, more: Option<(Span, String)>| {
            use TokenKind::{Dot, Else, LBracket, LParen};
            let next = self.token_after(at.end).map(|t| &t.kind);
            let is_longer = matches!(next, Some(Dot | LBracket | LParen | Else));
            let edits = more.into_iter().chain(around(at, "try ", "", is_longer));
            Fix {
                title,
                safe: false,
                edits: edits.collect(),
            }
        };
        if can_pass_on {
            let first = pass_on("Pass the error on with `try`".to_string(), None);
            return vec![first, self.else_block(at, at, "fail err")];
        }
        let mut fixes = Vec::new();
        fixes.extend(self.last_line(at).map(|last| self.else_block(at, at, &last)));
        if self.is_in_closure(at) {
            return fixes;
        }
        let error = match self.type_at(at) {
            Some(Ty::Fails(_, error)) => &**error,
            _ => &Ty::Unknown,
        };
        if let Some((name, edit)) = self.declare_fails(at, error) {
            let title = format!("Add `{}` to `{name}` and use `try`", edit.1.trim());
            fixes.push(pass_on(title, Some(edit)));
        }
        fixes
    }

    /// `try risky()` or `fail "no"`, in a function that doesn't say that it can fail.
    fn allow_failing(&self, error: &Diagnostic) -> Vec<Fix> {
        let whole = error.span;
        let mut fixes = Vec::new();
        let mut value = None;
        self.each_around(whole, &mut |node| match node {
            Node::Expr(expr) if expr.span == whole => {
                if let ExprKind::Try(inner) = &expr.kind {
                    value = Some((inner.span, true));
                }
            }
            Node::Stmt(stmt) if stmt.span == whole => {
                if let StmtKind::Fail(inner) = &stmt.kind {
                    value = Some((inner.span, false));
                }
            }
            _ => {}
        });
        let Some((inner, is_try)) = value else {
            return fixes;
        };
        let error = match (self.type_at(inner), is_try) {
            (Some(Ty::Fails(_, error)), true) => error,
            (Some(ty), false) => ty,
            // There is nothing to try.
            _ => return fixes,
        };
        if let Some((name, edit)) = self.declare_fails(inner, error) {
            let title = format!("Add `{}` to `{name}`", edit.1.trim());
            fixes.push(Fix {
                title,
                safe: false,
                edits: vec![edit],
            });
        }
        if is_try && let Some(last) = self.last_line(inner) {
            fixes.push(self.else_block(whole, inner, &last));
        }
        fixes
    }

    /// `|x| x + 1` for `&|x| x + 1`.
    fn without_ref(&self, at: Span) -> Option<Fix> {
        let first = self.tokens.partition_point(|t| t.span.start < at.start);
        let of_borrow = |t: &&Token| matches!(t.kind, TokenKind::Amp | TokenKind::Mut);
        let mut edits = Vec::new();
        for token in self.tokens[first..].iter().take_while(of_borrow) {
            // A comment in between stays.
            let has_space =
                token.kind == TokenKind::Mut && self.src[token.span.end..].starts_with(' ');
            let end = token.span.end + usize::from(has_space);
            edits.push((Span::new(token.span.start, end), String::new()));
        }
        (!edits.is_empty()).then(|| Fix {
            title: "Remove the `&`".to_string(),
            safe: true,
            edits,
        })
    }

    /// `else { .. }`, `try` or `let _ =` for a call that could fail in an older version of Kraken.
    fn leave_out(&self, whole: Span) -> Option<Fix> {
        let mut before = None;
        self.each_around(whole, &mut |node| {
            if let Node::Stmt(stmt) = node
                && let StmtKind::Let { name, value, .. } = &stmt.kind
                && (name.name.as_str(), value.span) == ("_", whole)
            {
                before = Some(Span::new(stmt.span.start, whole.start));
            }
        });
        if let Some(gone) = before {
            return Some(Fix {
                title: "Remove the `let _ =`".to_string(),
                safe: true,
                edits: vec![(gone, String::new())],
            });
        }
        let is_either = |e: &Expr| {
            matches!(
                e.kind,
                ExprKind::Try(_) | ExprKind::ElseBlock { .. } | ExprKind::ElseValue { .. }
            )
        };
        let after = |call: &Expr| Span::new(call.span.end, whole.end);
        let (word, gone, only_leaves) = match &self.expr_at(whole, is_either)?.kind {
            ExprKind::Try(call) => ("try", Span::new(whole.start, call.span.start), true),
            ExprKind::ElseBlock {
                expr: call, block, ..
            } => ("else", after(call), only_leaves(block)),
            ExprKind::ElseValue {
                expr: call,
                fallback,
            } => ("else", after(call), does_nothing(fallback)),
            _ => return None,
        };
        Some(Fix {
            title: format!("Remove the `{word}`"),
            // Somebody should read a comment before it goes. What the block does besides leaving, the handler has to do
            // now, and nobody can move that there without them.
            safe: only_leaves && !self.src[gone.start..gone.end].contains("//"),
            edits: vec![(gone, String::new())],
        })
    }

    fn type_at(&self, at: Span) -> Option<&'a Ty> {
        let value = self
            .analysis
            .value_around(at)
            .filter(|(span, _)| *span == at);
        value.map(|(_, ty)| ty)
    }

    fn is_in_test(&self, at: Span) -> bool {
        let is_around = |item: &Item| matches!(item, Item::Test(t) if has(t.span, at));
        self.program.items.iter().any(is_around)
    }

    fn is_in_closure(&self, at: Span) -> bool {
        let mut is_there = false;
        self.each_around(at, &mut |node| {
            if let Node::Expr(expr) = node
                && matches!(expr.kind, ExprKind::Closure(_))
            {
                is_there |= has(expr.span, at);
            }
        });
        is_there
    }

    /// Where the function around this value says ` fails str`, if it doesn't say so yet. A pointer
    /// also needs a `from`, which only the author can choose.
    fn declare_fails(&self, value: Span, error: &Ty) -> Option<(&'a str, (Span, String))> {
        let function = self.function_at(value).filter(|f| f.error_type.is_none())?;
        if is_equals(function) || is_next(function) || self.is_key(function) {
            return None;
        }
        let is_main = function.name.name == "main"
            && self
                .program
                .items
                .iter()
                .any(|item| matches!(item, Item::Fn(f) if f.span == function.span));
        if is_main || !error.is_known() || !self.analysis.can_write(error) {
            return None;
        }
        // Text such as `"no"` needs no `from`.
        if !error.is_owned() && *error != Ty::view() {
            return None;
        }
        let end = self
            .tokens
            .partition_point(|t| t.span.start < function.body.span.start);
        let at = self.tokens.get(end.checked_sub(1)?)?.span.end;
        Some((
            &function.name.name,
            (Span::new(at, at), format!(" fails {error}")),
        ))
    }

    /// Puts `else err { ... }` after the call at `inner`, which is all of `whole` except for a `try`.
    /// `last` is the line that leaves the function.
    fn else_block(&self, whole: Span, inner: Span, last: &str) -> Fix {
        let lines = match last {
            "fail err" => vec![last],
            _ => vec!["print(err)", last],
        };
        let block = match self.is_in_text(whole.start) {
            // `f"{risky()}"` has to stay on its line.
            true => format!(" else err {{ {} }}", lines.join("; ")),
            false => {
                let (indent, new_line) = (self.indent_of(whole.start), self.new_line());
                let lines = lines
                    .iter()
                    .map(|line| format!("{new_line}{indent}    {line}"));
                format!(
                    " else err {{{}{new_line}{indent}}}",
                    lines.collect::<String>()
                )
            }
        };
        let mut edits = around(whole, "", &block, !self.is_whole_value(whole));
        if whole.start < inner.start {
            edits.push((Span::new(whole.start, inner.start), String::new()));
            edits.sort_by_key(|(span, _)| (span.start, span.end));
        }
        Fix {
            title: "Handle the error with `else err { ... }`".to_string(),
            safe: false,
            edits,
        }
    }

    /// The last line of an `else` block for the call at `at`, if there can be one. A `return` in a closure only leaves the
    /// closure, so the block there gives a value.
    fn last_line(&self, at: Span) -> Option<String> {
        if self.is_in_closure(at) {
            return match self.type_at(at)? {
                Ty::Fails(ok, _) if **ok == Ty::Void => Some("return".to_string()),
                Ty::Fails(ok, _) => self.empty_value(ok, 0),
                _ => None,
            };
        }
        let last = self.function_at(at).map(|function| self.way_out(function));
        last.or_else(|| self.is_in_test(at).then(|| "return".to_string()))
    }

    /// What ends this function early: `return 0`, or `fail 0` if it can fail with another type.
    fn way_out(&self, function: &FnDecl) -> String {
        let id = self.symbol(function.name.span);
        let results = id.map_or(&[][..], |id| &self.analysis.symbols[id].results);
        // The error comes last.
        for (word, ty, _) in results.iter().rev() {
            let word = if *word == "fails" { "fail" } else { "return" };
            if let Some(value) = self.empty_value(ty, 0) {
                return format!("{word} {value}");
            }
        }
        "return".to_string()
    }

    /// True for a value that `else` can follow: a whole line, argument or item, and not a part of
    /// something like `a + b`.
    fn is_whole_value(&self, at: Span) -> bool {
        use TokenKind::{
            Colon, Comma, Eq, Fail, LBrace, LBracket, LParen, RBrace, RBracket, RParen, Return,
            Semicolon,
        };
        let line = self.src[..at.start].rfind('\n').map_or(0, |i| i + 1);
        let mut before = self.tokens_before(at.start);
        let (first, third) = (before.next(), before.nth(1));
        let is_start = self.src[line..at.start].trim().is_empty()
            && !matches!(first, Some(kind) if joins(kind))
            || match first {
                Some(
                    Eq | LParen | Comma | LBracket | LBrace | RBrace | Return | Fail | Semicolon,
                )
                | None => true,
                // The name of an argument or the key of an entry, and not the second half of `a ? b : c`.
                Some(Colon) => matches!(third, Some(LParen | Comma | LBracket)),
                _ => false,
            };
        let after = &self.src[at.end..];
        let is_end = after
            .trim_start_matches([' ', '\t'])
            .starts_with(['\n', '\r'])
            && !self
                .token_after(at.end)
                .is_some_and(|t| joins(&t.kind) || t.kind == TokenKind::Dot)
            || matches!(
                self.token_after(at.end).map(|t| &t.kind),
                Some(RParen | Comma | RBracket | RBrace | Semicolon | TokenKind::Eof) | None
            );
        // The parentheses in `if (a) {` are around a whole value too.
        is_start && is_end
    }

    /// True inside the braces of `f"{...}"`.
    fn is_in_text(&self, pos: usize) -> bool {
        let before = self.tokens.iter().take_while(|t| t.span.end <= pos);
        let depth = before.fold(0, |depth, t| match t.kind {
            TokenKind::FStart => depth + 1,
            TokenKind::FEnd => depth - 1,
            _ => depth,
        });
        depth > 0
    }

    fn indent_of(&self, pos: usize) -> &'a str {
        let line = self.src[..pos].rfind('\n').map_or(0, |i| i + 1);
        let text = &self.src[line..];
        &text[..text.len() - text.trim_start_matches([' ', '\t']).len()]
    }

    /// `let name = names().get(0)`, where `name` points into the list that `names()` makes, and that is gone
    /// after the statement. The compiler says the same in its help, for most of these.
    fn keep_value(&self, error: &Diagnostic) -> Option<Fix> {
        let new = self.expr_at(error.span, |_| true)?;
        // One label is about the value itself, and the other one about the variable.
        let mut labels = error.labels.iter().map(|label| label.span);
        let name = labels.find(|at| *at != error.span)?;
        let (mut statement, mut statements) = (None, Vec::new());
        // The parts around the new value, as in `keep().names[0]`, up to the first call.
        let (mut around, mut has_and, mut changes) = (Vec::new(), false, false);
        self.each_around(error.span, &mut |node| match node {
            Node::Stmt(stmt) => {
                let is_it =
                    matches!(&stmt.kind, StmtKind::Let { name: own, .. } if own.span == name);
                statement = statement.or(is_it.then_some(stmt));
                if has(stmt.span, new.span) && !is_it {
                    statements.push(stmt);
                }
            }
            Node::Expr(expr) if has(expr.span, new.span) => around.push(expr),
            Node::Expr(_) => {}
        });
        let statement = statement?;
        let StmtKind::Let { name: own, .. } = &statement.kind else {
            return None;
        };
        // The `let` of `if let x = f(); x < 50 { .. }` has no place in front of it, only the whole `if` does.
        let is_in_if = self.tokens_before(statement.span.start).next() == Some(&TokenKind::If);
        let whole = match is_in_if {
            true => statements.pop()?,
            false => statement,
        };
        // After the `;` of another `if let`, nothing fits in front of the condition.
        if let StmtKind::Expr { expr, .. } = &whole.kind
            && let ExprKind::If { cond, .. } = &expr.kind
            && cond.span.start == expr.span.start
        {
            return None;
        }
        let start = whole.span.start;
        let inside = self.without_parens(new.span);
        // In front of the statement, the value would always be made, and only once.
        let mut parts = around
            .iter()
            .filter(|expr| has(whole.span, expr.span) && expr.span != new.span);
        if parts.any(|expr| runs_sometimes(expr, new.span))
            || matches!(whole.kind, StmtKind::While { .. })
        {
            return None;
        }
        let mut place = new;
        for expr in around.into_iter().rev() {
            match &expr.kind {
                ExprKind::Field { object, field } if object.span == place.span => {
                    has_and |= place.span == new.span;
                    changes |= self.changes_its_object(field.span, &field.name, object);
                }
                ExprKind::Index { object, .. } if object.span == place.span => {
                    has_and |= place.span == new.span;
                }
                ExprKind::Unary {
                    op: UnaryOp::Ref,
                    expr: inner,
                } if inner.span == place.span => has_and |= place.span == new.span,
                ExprKind::Unary {
                    op: UnaryOp::RefMut,
                    expr: inner,
                } if inner.span == place.span => changes = true,
                _ if expr.span == place.span => continue,
                _ => break,
            }
            place = expr;
        }
        let keeper = self.free_name(new, &own.name, start)?;
        // Formatted text gives a `&str` by itself where one is needed. A variable needs the `&`, but not in
        // front of a field or an index.
        let and = match new.kind {
            ExprKind::Format(_) if !has_and => "&",
            _ => "",
        };
        let word = if changes { "let mut" } else { "let" };
        let line = self.src[..start].rfind('\n').map_or(0, |i| i + 1);
        let end = match self.src[line..start].trim().is_empty() {
            true => format!("{}{}", self.new_line(), self.indent_of(start)),
            false => "; ".to_string(),
        };
        let first = format!("{word} {keeper} = {}{end}", self.text(inside));
        Some(Fix {
            title: format!("Keep the value in a variable `{keeper}` first"),
            safe: false,
            edits: vec![
                (Span::new(start, start), first),
                (new.span, format!("{and}{keeper}")),
            ],
        })
    }

    fn text(&self, at: Span) -> &'a str {
        &self.src[at.start..at.end]
    }

    /// The `x` of `(x)`.
    fn without_parens(&self, at: Span) -> Span {
        let is_inside = |t: &&Token| at.start <= t.span.start && t.span.end <= at.end;
        let tokens: Vec<&Token> = self.tokens.iter().filter(is_inside).collect();
        let mut depth = 0;
        // The first parenthesis closes at the end, and not in between, as in `(a).b(c)`.
        let closes_early = tokens.iter().rev().skip(1).rev().any(|t| {
            depth += i32::from(t.kind == TokenKind::LParen);
            depth -= i32::from(t.kind == TokenKind::RParen);
            depth == 0
        });
        match tokens[..] {
            [first, second, .., before, _] if first.kind == TokenKind::LParen && !closes_early => {
                self.without_parens(Span::new(second.span.start, before.span.end))
            }
            _ => at,
        }
    }

    /// True for a method that needs a `mut` for the variable it is called on.
    fn changes_its_object(&self, method: Span, name: &str, object: &Expr) -> bool {
        match self.symbol(method) {
            Some(id) => {
                self.analysis.symbols[self.analysis.target(id)].receiver == Some("&mut self")
            }
            None => self
                .type_at(object.span)
                .is_some_and(|ty| methods_on(ty).any(|m| m.name == name && m.changes)),
        }
    }

    /// A name for a variable that keeps this value, which nothing else has at this place. The variable `taken`
    /// points into it.
    fn free_name(&self, value: &Expr, taken: &str, at: usize) -> Option<&'static str> {
        let by_type = match self.type_at(value.span)? {
            Ty::List(_) | Ty::Array(..) => "list",
            Ty::Map(..) => "map",
            ty if *ty == Ty::named("str") => "text",
            _ => "value",
        };
        let is_free = |name: &&str| {
            *name != taken
                && !self.analysis.symbols.iter().any(|s| {
                    let is_here = s.visible.start <= at && at < s.visible.end;
                    s.name == *name && (is_here || !s.kind.is_local() && s.parent.is_none())
                })
        };
        [by_type, "value", "owner", "kept", "first"]
            .into_iter()
            .find(is_free)
    }

    /// `grow(&xs)` or `grow(xs)`, where `grow` takes a `&mut [int]`.
    fn borrow_mutably(&self, error: &Diagnostic) -> Option<Fix> {
        let mut types = error.message.split('`').skip(1).step_by(2);
        let (wanted, given) = (types.next()?.strip_prefix("&mut ")?, types.next()?);
        // `set(p)` can need the pointer `p` itself, and not what it points at.
        let is_whole = given == wanted;
        let inner = given
            .strip_prefix('&')
            .filter(|_| !is_whole)
            .unwrap_or(given);
        // `&mut [int]?` can be `none`. In `&mut (int?)`, the value can be.
        let is_same = [wanted, wanted.strip_suffix('?').unwrap_or(wanted)].contains(&inner)
            || wanted.strip_prefix('(').and_then(|w| w.strip_suffix(')')) == Some(inner);
        let value = self.expr_at(error.span, |_| true).filter(|_| is_same)?;
        // In `set(&p)`, which takes a `&mut &int`, `p` is a pointer that gets another place to point at.
        let is_itself = is_whole || value.behind_ref().is_some() && inner.starts_with('&');
        self.with_mut(value, is_itself).or_else(|| {
            let mut fix = self.source_of(value, is_itself)?;
            // `grow(&all[0])` needs more than another type for `all`. A pointer changes by itself.
            if value.behind_ref().is_some() || !given.starts_with('&') {
                let (edit, title) = self.add_mut(value)?;
                fix.edits.push(edit);
                fix.edits.sort_by_key(|(span, _)| span.start);
                fix.title = format!("{}, and {}", fix.title, title.replacen('W', "w", 1));
            }
            Some(fix)
        })
    }

    /// Turns `&xs` or `xs` into `&mut xs`.
    fn add_mut(&self, value: &Expr) -> Option<((Span, String), String)> {
        let place = value.behind_ref();
        let edit = match place {
            Some(_) => {
                let first = self
                    .tokens
                    .partition_point(|t| t.span.start < value.span.start);
                let amp = self.tokens[first..]
                    .iter()
                    .find(|t| t.kind != TokenKind::LParen)?;
                mut_after(amp)?
            }
            None => (
                Span::new(value.span.start, value.span.start),
                "&mut ".to_string(),
            ),
        };
        let place = place.unwrap_or(value).span;
        let title = format!("Write `&mut {}`", &self.src[place.start..place.end]);
        Some((edit, title))
    }

    /// Turns `&xs` or `xs` into `&mut xs`. If `xs` can't change yet, this also declares it with `let mut`,
    /// or adds a variable that takes its place. `is_itself` is true if `xs` is a pointer that changes
    /// itself, and not what it points at.
    fn with_mut(&self, value: &Expr, is_itself: bool) -> Option<Fix> {
        let place = value.behind_ref().unwrap_or(value);
        let (root, name) = root_of(place)?;
        let symbol = &self.analysis.symbols[self.symbol(root)?];
        let is_variable = is_itself && matches!(place.kind, ExprKind::Ident(_));
        // What is behind a `&mut` can change without a `mut` for the variable. Nothing can change through
        // a `&`.
        let is_behind = match symbol.ty {
            Ty::Ref { mutable: false, .. } if !is_variable => return None,
            Ty::Ref { .. } if !is_variable => true,
            _ => false,
        };
        let is_behind = self.is_behind(place, is_itself)? || is_behind;
        // Nothing can take the place of `self`.
        if !symbol.kind.is_local() || name == "self" && !is_behind {
            return None;
        }
        let (edit, mut title) = self.add_mut(value)?;
        let mut edits = vec![edit];
        let more = match symbol.kind {
            _ if is_behind => None,
            Kind::Let { mutable: false } => Some((
                symbol.span.start,
                "mut ".to_string(),
                format!("declare `{name}` with `let mut`"),
            )),
            Kind::Param | Kind::Binding => {
                let (block, start) = match symbol.kind {
                    Kind::Param => ("function", self.function_at(root)?.body.span.start),
                    _ => ("block", symbol.visible.start),
                };
                let line = format!("let mut {name} = {name}");
                let title = format!("add `{line}` at the start of the {block}");
                Some((start + 1, format!("\n{line}\n"), title))
            }
            _ => None,
        };
        if let Some((at, text, what)) = more {
            edits.insert(0, (Span::new(at, at), text));
            title = format!("{title}, and {what}");
        }
        Some(Fix {
            title,
            safe: false,
            edits,
        })
    }

    /// True if a part of this place, such as the `b` in `a.b.c`, is behind a `&mut` of its own, and `None`
    /// if one is behind a `&`. The variable that it starts with doesn't count.
    fn is_behind(&self, place: &Expr, is_itself: bool) -> Option<bool> {
        let (ExprKind::Field { object, .. }
        | ExprKind::Index { object, .. }
        | ExprKind::Unary {
            op: UnaryOp::Deref,
            expr: object,
        }) = &place.kind
        else {
            return Some(false);
        };
        let is_mut = match self.type_at(place.span) {
            Some(Ty::Ref { mutable, .. }) if !is_itself => Some(*mutable),
            _ => None,
        };
        if is_mut == Some(false) {
            return None;
        }
        Some(self.is_behind(object, false)? || is_mut.is_some())
    }

    /// `xs.push(1)`, where `xs` is a `&[int]`.
    fn make_mutable(&self, at: Span) -> Option<Fix> {
        let (mut place, mut is_itself) = (None, false);
        self.each_around(at, &mut |node| match node {
            // `u.next = other` changes the field, also if it's a pointer.
            Node::Stmt(stmt) => {
                is_itself |=
                    matches!(&stmt.kind, StmtKind::Assign { target, .. } if target.span == at);
            }
            Node::Expr(expr) if expr.span.start == at.start && expr.span.end <= at.end => {
                place = place.or(Some(expr));
            }
            Node::Expr(_) => {}
        });
        self.source_of(place?, is_itself)
    }

    /// Where a pointer such as `xs` comes from: that place can say `&mut` instead of `&`.
    fn source_of(&self, value: &'a Expr, is_itself: bool) -> Option<Fix> {
        let at = value.span;
        let mut place = value.behind_ref().unwrap_or(value);
        while let ExprKind::Call { callee: inner, .. }
        | ExprKind::Unary {
            op: UnaryOp::Deref,
            expr: inner,
        } = &place.kind
        {
            place = inner;
        }
        let (root, name) = root_of(place)?;
        let function = self.function_at(at);
        self.is_behind(place, is_itself)?;
        if name == "self" {
            let function = function.filter(|f| !is_equals(f) && !self.is_key(f))?;
            let mut header = self
                .tokens
                .iter()
                .filter(|t| t.span.start >= function.name.span.end);
            let amp = header.find(|t| t.kind == TokenKind::Amp)?;
            let is_self =
                self.token_after(amp.span.end)?.kind == TokenKind::Ident("self".to_string());
            return (is_self && amp.span.end < function.body.span.start).then(|| Fix {
                title: "Take `&mut self`".to_string(),
                safe: false,
                edits: vec![(Span::new(amp.span.end, amp.span.end), "mut ".to_string())],
            });
        }
        let id = self.symbol(root)?;
        let symbol = &self.analysis.symbols[id];
        let Ty::Ref {
            mutable: false,
            inner,
        } = &symbol.ty
        else {
            return None;
        };
        if symbol.kind == Kind::Param {
            let param = function
                .filter(|f| !is_equals(f))?
                .params
                .iter()
                .find(|p| p.name.span == symbol.span)?;
            let edit = mut_after(self.token_after(param.ty.span.start)?)?;
            return Some(Fix {
                title: format!("Take `{name}` as `&mut {inner}`"),
                safe: false,
                edits: vec![edit],
            });
        }
        // `let all = &xs`, or `for x in &xs`.
        let (mut source, mut written) = (None, None);
        let in_front_of_else = |value: &'a Expr| match &value.kind {
            ExprKind::ElseBlock { expr, .. } | ExprKind::ElseValue { expr, .. } => &**expr,
            _ => value,
        };
        self.each_around(at, &mut |node| match node {
            Node::Stmt(stmt) => match &stmt.kind {
                StmtKind::Let {
                    name, ty, value, ..
                } if name.span == symbol.span => {
                    source = Some(in_front_of_else(value));
                    written = ty.as_ref();
                }
                // Nothing can change the keys of a map.
                StmtKind::For {
                    binding,
                    value,
                    iter,
                    ..
                } if value.as_ref().unwrap_or(binding).span == symbol.span => {
                    source = Some(iter);
                }
                _ => {}
            },
            Node::Expr(expr) => match &expr.kind {
                ExprKind::Let {
                    name, ty, value, ..
                } if name.span == symbol.span => {
                    source = Some(in_front_of_else(value));
                    written = ty.as_deref();
                }
                _ => {}
            },
        });
        let source = source?;
        let place = source.behind_ref()?;
        let is_pointer = matches!(**inner, Ty::Ref { .. });
        let mut fix = self.with_mut(source, is_pointer)?;
        // The type in `let all: &[int] = &xs` needs the `mut` too. A `&mut [int; 2]` isn't a
        // `&mut [int]`.
        if let Some(ty) = written {
            let is_same = self.type_at(place.span)?.settled() == inner.settled();
            let edit = mut_after(self.token_after(ty.span.start)?).filter(|_| is_same)?;
            fix.edits.push(edit);
            fix.edits.sort_by_key(|(span, _)| span.start);
            fix.title = format!("{}, and make `{name}` a `&mut {inner}`", fix.title);
        }
        Some(fix)
    }
}

/// True if the part of `expr` at this place doesn't run each time, such as one side of `c ? a : b`.
fn runs_sometimes(expr: &Expr, part: Span) -> bool {
    let always = match &expr.kind {
        ExprKind::Ternary { cond: first, .. }
        | ExprKind::Binary {
            left: first,
            op: BinaryOp::And | BinaryOp::Or,
            ..
        }
        | ExprKind::ElseValue { expr: first, .. }
        | ExprKind::ElseBlock { expr: first, .. }
        | ExprKind::If { cond: first, .. }
        | ExprKind::When {
            scrutinee: first, ..
        } => first,
        // `if let x = f(); x < 50 { .. }`
        ExprKind::Block(block) => match block.if_let().map(|(first, _)| &first.kind) {
            Some(StmtKind::Let { value, .. }) => value,
            _ => return true,
        },
        _ => return false,
    };
    !has(always.span, part)
}

/// Writes `mut` after a `&`, or after the first one of `&&`.
fn mut_after(amp: &Token) -> Option<(Span, String)> {
    let is_amp = matches!(amp.kind, TokenKind::Amp | TokenKind::AmpAmp);
    let at = amp.span.start + 1;
    is_amp.then(|| (Span::new(at, at), "mut ".to_string()))
}

/// Whether a file writes this trait of the language here.
fn names_trait(written: &TypeExpr, of_language: &str) -> bool {
    matches!(&written.kind, TypeKind::Named(name) if *name == without_modules(of_language))
}

/// True for the method that `==` calls. It only does that if both sides are a `&`, and it can't fail.
fn is_equals(function: &FnDecl) -> bool {
    function.has_self && function.name.name == "equals"
}

/// True for the method that a loop calls, which can't fail either. Another `next` is like any method.
fn is_next(function: &FnDecl) -> bool {
    let result = function.return_type.as_ref().map(|ty| &ty.kind);
    let is_alone = function.has_self && function.params.len() == 1;
    is_alone && function.name.name == "next" && matches!(result, Some(TypeKind::Optional(_)))
}

/// The second import of the same thing. It takes its line with it, or only its name and a comma.
fn remove_import(program: &Program, error: &Diagnostic) -> Option<Fix> {
    if error.help.as_deref() != Some("remove the duplicate import") {
        return None;
    }
    let import: &Import = program
        .imports
        .iter()
        .find(|import| has(import.span, error.span))?;
    let whole = |name: &crate::ast::ImportName| {
        name.alias
            .as_ref()
            .map_or(name.name.span, |alias| name.name.span.merge(alias.span))
    };
    let (title, gone) = match &import.kind {
        ImportKind::Names { names, .. } if names.len() > 1 => {
            let i = names.iter().position(|name| has(whole(name), error.span))?;
            let own = whole(&names[i]);
            let gone = match names.get(i + 1) {
                Some(next) => Span::new(own.start, next.name.span.start),
                None => Span::new(whole(&names[i - 1]).end, own.end),
            };
            (
                format!("Remove `{}` from this import", names[i].local().name),
                gone,
            )
        }
        _ => ("Remove this import".to_string(), import.span),
    };
    Some(Fix {
        title,
        safe: false,
        edits: vec![(gone, String::new())],
    })
}

fn has(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// Puts text around a value, with parentheses around all of it if something else follows.
fn around(at: Span, before: &str, after: &str, in_parens: bool) -> Vec<(Span, String)> {
    let (open, close) = if in_parens { ("(", ")") } else { ("", "") };
    let edits = [
        (at.start, format!("{open}{before}")),
        (at.end, format!("{after}{close}")),
    ];
    let edits = edits.into_iter().filter(|(_, text)| !text.is_empty());
    edits
        .map(|(pos, text)| (Span::new(pos, pos), text))
        .collect()
}

/// True for what stands between two values, so a line that starts or ends with it isn't complete.
fn joins(kind: &TokenKind) -> bool {
    use TokenKind::*;
    matches!(
        kind,
        Plus | Minus
            | Star
            | Slash
            | Percent
            | AmpAmp
            | PipePipe
            | EqEq
            | BangEq
            | Lt
            | Gt
            | LtEq
            | GtEq
            | Question
            | As
            | Else
            | Amp
            | Pipe
            | Caret
            | DotDot
    )
}

/// Whether there is nothing in it but `return`, `continue`, `break` or `fail`.
fn only_leaves(block: &Block) -> bool {
    block.stmts.iter().all(|stmt| match &stmt.kind {
        StmtKind::Return(value) => value.as_ref().is_none_or(does_nothing),
        StmtKind::Fail(value) => does_nothing(value),
        StmtKind::Break | StmtKind::Continue => true,
        _ => false,
    })
}

/// Whether nobody misses this value. A call could do anything, apart from the one that makes a `str`.
fn does_nothing(value: &Expr) -> bool {
    let mut is_quiet = true;
    in_expr(value, &mut |node| {
        let Node::Expr(expr) = node else {
            is_quiet = false;
            return;
        };
        if let ExprKind::Call { callee, .. } = &expr.kind {
            is_quiet &= matches!(&callee.kind, ExprKind::Ident(name) if name == "str");
        }
    });
    is_quiet
}

/// The checker says this only for what has changed.
fn cannot_fail_now(error: &Diagnostic) -> bool {
    let help = error.help.as_deref();
    help.is_some_and(|help| help.contains("can't fail any more"))
}

fn is_whole_number(name: &str) -> bool {
    let sizes = ["8", "16", "32", "64", "128", "size"];
    let rest = name.strip_prefix(['i', 'u']);
    name == "int" || rest.is_some_and(|rest| sizes.contains(&rest))
}

/// Where the name of the struct or variant is written: `User` in `User(...)` or `http.User[int](...)`.
fn name_of(callee: &Expr) -> Option<Span> {
    match &callee.kind {
        ExprKind::Ident(_) => Some(callee.span),
        ExprKind::Field { field, .. } => Some(field.span),
        ExprKind::Index { object, .. } | ExprKind::TypeArgs { object, .. } => name_of(object),
        _ => None,
    }
}

/// True if nobody uses the value of the `if` or `when` at this place, because it's only a statement.
/// Nobody uses the value of this block either.
fn drops(block: &Block, at: Span) -> bool {
    let stmt = block.stmts.iter().find(|stmt| has(stmt.span, at));
    match stmt.map(|stmt| &stmt.kind) {
        Some(StmtKind::Expr { expr, .. }) => drops_in(expr, at),
        Some(StmtKind::For { body, .. } | StmtKind::While { body, .. }) => drops(body, at),
        _ => false,
    }
}

fn drops_in(expr: &Expr, at: Span) -> bool {
    if expr.span == at {
        return true;
    }
    match &expr.kind {
        ExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            let other = else_branch.as_deref();
            drops(then_branch, at)
                || other.is_some_and(|other| match other {
                    ElseBranch::If(other) => drops_in(other, at),
                    ElseBranch::Block(block) | ElseBranch::Named(_, block) => drops(block, at),
                })
        }
        ExprKind::When { arms, .. } => arms.iter().any(|arm| drops(&arm.body, at)),
        ExprKind::ElseBlock { block, .. } | ExprKind::Block(block) => drops(block, at),
        _ => false,
    }
}

/// The variable that a place starts with: `a` in `a.b[1].c` or `*a`.
pub fn root_of(place: &Expr) -> Option<(Span, &str)> {
    match &place.kind {
        ExprKind::Ident(name) => Some((place.span, name)),
        ExprKind::Field { object, .. }
        | ExprKind::Index { object, .. }
        | ExprKind::Unary {
            op: UnaryOp::Deref,
            expr: object,
        } => root_of(object),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer;
    use crate::lint::{Lint, Severity, apply, check};
    use crate::parser;

    fn lints(src: &str) -> Vec<Lint> {
        let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("{e:?} in:\n{src}"));
        let program = parser::parse(&tokens).unwrap_or_else(|e| panic!("{e:?} in:\n{src}"));
        check(src, &program, &Analysis::new(&program))
    }

    fn errors(src: &str) -> Vec<String> {
        let errors = lints(src)
            .into_iter()
            .filter(|l| l.severity == Severity::Error);
        errors.map(|l| l.message).collect()
    }

    /// Every answer to an error in this file: its title, and the file afterwards.
    fn answers(src: &str) -> Vec<(String, String)> {
        let errors = lints(src)
            .into_iter()
            .filter(|l| l.severity == Severity::Error);
        let fixes = errors.flat_map(|l| l.fix.into_iter().chain(l.more));
        fixes
            .map(|fix| (fix.title, apply(src, fix.edits)))
            .collect()
    }

    const ALL: [&str; 22] = [
        include_str!("../../tests/programs/order_run.txt"),
        include_str!("../../tests/programs/methods_run.txt"),
        include_str!("../../tests/programs/values_run.txt"),
        include_str!("../../tests/programs/generics_run.txt"),
        include_str!("../../tests/programs/functions_run.txt"),
        include_str!("../../tests/programs/closing_run.txt"),
        include_str!("../../tests/programs/lengths_run.txt"),
        include_str!("../../tests/programs/loops_run.txt"),
        include_str!("../../tests/programs/struct_keys_run.txt"),
        include_str!("../../tests/programs/pointer_equality_run.txt"),
        include_str!("../../tests/programs/numbers_read_run.txt"),
        include_str!("../../tests/programs/defaults_run.txt"),
        include_str!("../../tests/programs/equality_run.txt"),
        include_str!("../../tests/programs/lists_run.txt"),
        include_str!("../../tests/programs/slices_run.txt"),
        include_str!("../../tests/programs/patterns_run.txt"),
        include_str!("../../tests/programs/optional_run.txt"),
        include_str!("../../tests/programs/else_run.txt"),
        include_str!("../../tests/programs/letters_run.txt"),
        include_str!("../../tests/programs/ranges_run.txt"),
        include_str!("../../tests/programs/bytes_text_run.txt"),
        include_str!("../../tests/programs/fields_run.txt"),
    ];

    type Places = fn(&str, &Program, &[Token]) -> Vec<Span>;

    /// Takes something out of every program, once for each place, and expects one of the answers that
    /// start with `title` to make it work again. Only errors with the word `about` count. Returns how often it did, and where it didn't.
    fn repair_all(places: Places, about: &str, title: &str) -> (usize, Vec<String>) {
        let (mut repaired, mut failed) = (0, Vec::new());
        for (name, src, _) in ALL.into_iter().flat_map(crate::checker::tests::programs) {
            let tokens = lexer::lex(&src).expect("lexes");
            let program = parser::parse(&tokens).expect("parses");
            for gone in places(&src, &program, &tokens) {
                let new = format!("{}{}", &src[..gone.start], &src[gone.end..]);
                let parses = lexer::lex(&new).is_ok_and(|tokens| parser::parse(&tokens).is_ok());
                let is_meant = |error: &String| error.contains(about);
                if !parses || !errors(&new).iter().any(is_meant) {
                    continue;
                }
                let answers = answers(&new);
                let fits = answers.iter().filter(|(t, _)| t.starts_with(title));
                let left: Vec<Vec<String>> = fits.map(|(_, after)| errors(after)).collect();
                match left.iter().any(Vec::is_empty) {
                    true => repaired += 1,
                    false => {
                        let line = src[..gone.start].matches('\n').count();
                        let line = src.lines().nth(line).unwrap_or_default().trim();
                        let gone = &src[gone.start..gone.end];
                        failed.push(format!(
                            "{name}: `{line}` without `{gone}`: {left:?} {:?}",
                            errors(&new)
                        ));
                    }
                }
            }
        }
        (repaired, failed)
    }

    fn after_words(tokens: &[Token], is_word: impl Fn(&[Token]) -> bool, len: usize) -> Vec<Span> {
        let places = tokens.windows(len + 1).filter(|w| is_word(&w[..len]));
        places
            .map(|w| Span::new(w[0].span.start, w[len].span.start))
            .collect()
    }

    /// Every `&mut`, with the `&` or without it.
    fn borrows(tokens: &[Token], with_sign: bool) -> Vec<Span> {
        let is_borrow = |w: &[Token]| w[0].kind == TokenKind::Amp && w[1].kind == TokenKind::Mut;
        let places = after_words(tokens, is_borrow, 2).into_iter();
        places
            .map(|s| Span::new(s.start + usize::from(!with_sign), s.end))
            .collect()
    }

    /// The parts of the values in a program that `part` picks.
    fn parts(program: &Program, part: impl Fn(&Expr) -> Vec<Span>) -> Vec<Span> {
        let mut all = Vec::new();
        in_program(program, &mut |node| {
            if let Node::Expr(expr) = node {
                all.extend(part(expr));
            }
        });
        all
    }

    #[test]
    fn a_try_comes_back() {
        let places: Places = |_, _, tokens| after_words(tokens, |w| w[0].kind == TokenKind::Try, 1);
        let (repaired, failed) = repair_all(places, "unhandled", "Pass the error on");
        assert!(repaired > 20, "{repaired}");
        assert_eq!(failed, [""; 0]);
    }

    /// Until 0.5, a connection could refuse to wait.
    #[test]
    fn a_parked_connection_needs_no_else() {
        // With the modules that it imports.
        let lints = |src: &str| {
            let project = crate::modules::tests::project_in(&format!("--- main.kr\n{src}"));
            let main = &project.files[0].program;
            let analysis = Analysis::of_project(&project, main, |f| f.module == 0);
            let mut lints = crate::lint::check_project(&project, &analysis);
            lints.retain(|l| l.severity == Severity::Error);
            lints
        };
        let messages =
            |src: &str| -> Vec<String> { lints(src).into_iter().map(|l| l.message).collect() };
        let answers = |src: &str| -> Vec<(String, String)> {
            let fixes = lints(src).into_iter().filter_map(|l| l.fix);
            fixes
                .map(|fix| (fix.title, apply(src, fix.edits)))
                .collect()
        };
        const START: &str = "import \"std/http\"\nimport { TcpStream, WakeReason } from \"std/net\"\nfn woke(stream: TcpStream, n: int, reason: WakeReason) {}\nfn quiet(conn: http.Connection, reason: WakeReason) {}\n";
        let cases = [
            (
                "fn f(s: TcpStream) { s.park_with(5, 1, woke) else _ { return } }",
                "fn f(s: TcpStream) { s.park_with(5, 1, woke) }",
                "Remove the `else`",
            ),
            (
                "fn f(s: TcpStream) {\n    s.park_writing_with[int](\n        5,\n        1,\n        woke,\n    ) else err {\n        return\n    }\n    print(1)\n}",
                "fn f(s: TcpStream) {\n    s.park_writing_with[int](\n        5,\n        1,\n        woke,\n    )\n    print(1)\n}",
                "Remove the `else`",
            ),
            (
                "fn f(c: http.Connection) fails str { try c.park(5, quiet) }",
                "fn f(c: http.Connection) fails str { c.park(5, quiet) }",
                "Remove the `try`",
            ),
            (
                "fn f(c: http.Connection) { let _ = c.park(5, quiet) }",
                "fn f(c: http.Connection) { c.park(5, quiet) }",
                "Remove the `let _ =`",
            ),
        ];
        for (before, after, title) in cases {
            let [before, after] =
                [before, after].map(|code| format!("{START}{code}\nfn main() {{}}"));
            assert_eq!(answers(&before), [(title.to_string(), after.clone())]);
            assert_eq!(messages(&after), [""; 0]);
            let error = lints(&before).remove(0);
            assert!(error.fix.is_some_and(|fix| fix.safe), "{before}");
            let help = error.help.unwrap_or_default();
            assert!(
                help.contains("can't fail any more, leave out the `"),
                "{help}"
            );
        }
        let is_safe = |code: &str| {
            let src = format!("{START}{code}\nfn main() {{}}");
            let fixes = lints(&src).into_iter().filter_map(|l| l.fix);
            fixes.map(|fix| fix.safe).collect::<Vec<bool>>()
        };
        let with = |block: &str| {
            is_safe(&format!(
                "fn f(c: http.Connection, n: int) -> int fails str {{\n    while true {{ c.park(5, quiet) else err {{ {block} }} }}\n    return n\n}}"
            ))
        };
        for leaves in [
            "return n",
            "break",
            "continue",
            "fail err",
            "fail str(\"no\")",
            "fail f\"no: {err}\"",
        ] {
            assert_eq!(with(leaves), [true], "{leaves}");
        }
        // Somebody has to read these first, because the handler has to do the same now.
        for does in [
            "print(err)\n return n",
            "let m = n\n return m",
            "return err.len() as int",
            "if n > 1 { return n } else { return 1 }",
            "// They have left.\n return n",
        ] {
            assert_eq!(with(does), [false], "{does}");
        }
        // A function of somebody else with this name has never changed.
        let own = "struct Car {\n    n: int\n    fn park(&self) { print(self.n) }\n}\nfn f(c: &Car) { c.park() else _ { return } }\nfn main() {}";
        assert_eq!(answers(own), []);
    }

    #[test]
    fn every_error_can_be_handled() {
        let places: Places = |_, program, _| {
            parts(program, |expr| match &expr.kind {
                ExprKind::ElseBlock { expr: inner, .. }
                | ExprKind::ElseValue { expr: inner, .. } => {
                    vec![Span::new(inner.span.end, expr.span.end)]
                }
                _ => Vec::new(),
            })
        };
        let (repaired, failed) = repair_all(places, "unhandled error", "Handle the error");
        assert!(repaired > 15, "{repaired}");
        // An `else` without a name that comes after it is for the `none` then, and the message says so. And where the call is
        // the last line of a closure, the next message asks whether the closure gives its value back.
        let is_next = |text: &String| text.contains("ambiguous `else`") || text.contains("this closure doesn't say whether");
        let failed: Vec<String> = failed.into_iter().filter(|text| !is_next(text)).collect();
        assert_eq!(failed, [""; 0]);
    }

    #[test]
    fn missing_fields_come_back() {
        let places: Places = |_, program, _| {
            parts(program, |expr| match &expr.kind {
                ExprKind::Call { args, .. } => match &args[..] {
                    [.., before, last] => vec![Span::new(before.span.end, last.span.end)],
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            })
        };
        let (repaired, failed) = repair_all(places, "` needs `", "Add the ");
        assert!(repaired > 150, "{repaired}");
        // Where no value fits, the name of the field stands for one. A constructor of a `T` has no
        // fields that anyone knows.
        let is_known =
            |text: &String| text.contains("cannot find variable") || text.contains("return T(");
        let failed: Vec<String> = failed.into_iter().filter(|text| !is_known(text)).collect();
        assert_eq!(failed, [""; 0]);
    }

    #[test]
    fn missing_arms_come_back() {
        let places: Places = |_, program, _| {
            parts(program, |expr| match &expr.kind {
                ExprKind::When { arms, .. } => arms.iter().map(|arm| arm.span).collect(),
                _ => Vec::new(),
            })
        };
        let (repaired, failed) = repair_all(places, "`when` on", "Add ");
        assert!(repaired > 15, "{repaired}");
        // Nobody can make up a pointer, or a value that does something when it closes, or what a function returns in a new
        // arm. In the last two, nothing says what type is needed.
        let is_known = |text: &String| {
            let reasons = [
                "vs `void`",
                "can finish without returning a value",
                "does not produce a value",
                "t_as_bool_and_number",
            ];
            reasons.iter().any(|reason| text.contains(reason))
        };
        let failed: Vec<String> = failed.into_iter().filter(|text| !is_known(text)).collect();
        assert_eq!(failed, [""; 0]);
    }

    /// A type can also be what is wrong, so not every `mut` comes back.
    #[test]
    fn a_missing_mut_comes_back() {
        let (repaired, _) = repair_all(|_, _, tokens| borrows(tokens, false), "", "");
        assert!(repaired > 380, "{repaired}");
        let (repaired, _) = repair_all(
            |_, _, tokens| borrows(tokens, true),
            "expected `&mut",
            "Write `&mut ",
        );
        assert!(repaired > 200, "{repaired}");
    }

    const START: &str = "struct User { name: str, age: int }\nstruct Box[T] { item: T, next: Box[T]?, user: User }\nstruct Log { all: &mut [str], at: usize }\nenum Shape { Dot, Rect(w: int, h: f64) }\nfn risky(n: int) -> int fails str { if n > 1 { fail str(\"no\") } return n }\nfn find(n: int) -> int? fails str { return try risky(n) }\nfn quiet() fails str { fail str(\"no\") }\nfn grow(xs: &mut [int]) { xs.push(1) }\n";

    /// The advice to declare a variable with `let mut` belongs to errors about that only.
    #[test]
    fn a_mut_that_would_not_help() {
        for code in [
            "fn f[T](x: T) { x.age = 3 }\nfn main() { f(&User(name: str(\"\"), age: 1)) }",
            "fn f[T](x: T) { x.age = 3 }\nfn main() { let u = User(name: str(\"\"), age: 1); f(&u) }",
        ] {
            let answers = answers(&format!("{START}{code}"));
            let is_let = |(title, _): &&(String, String)| title.contains("let mut x");
            assert_eq!(answers.iter().find(is_let), None, "{code}");
        }
    }

    /// Applies the answer with this title, and compares what it writes. Every answer has to leave
    /// nothing wrong.
    #[track_caller]
    fn gives(code: &str, title: &str, want: &str) {
        let answers = answers(&format!("{START}{code}\n"));
        let titles: Vec<&String> = answers.iter().map(|(title, _)| title).collect();
        let found = answers.iter().find(|(t, _)| t == title);
        let (_, after) = found.unwrap_or_else(|| panic!("{code}: {titles:?}"));
        assert_eq!(&after[START.len()..], format!("{want}\n"));
        assert_eq!(errors(after), [""; 0], "{after}");
    }

    const HANDLE: &str = "Handle the error with `else err { ... }`";
    const PASS_ON: &str = "Pass the error on with `try`";

    #[test]
    fn fields_get_a_value() {
        for (code, title, want) in [
            (
                "struct Big { a: i128, b: u128, n: int }\nfn main() { print(Big(n: 1).a) }",
                "Add the 2 missing fields",
                "struct Big { a: i128, b: u128, n: int }\nfn main() { print(Big(n: 1, a: 0, b: 0).a) }",
            ),
            // `[1]` is a list of `int`.
            (
                "fn main() { let mut all = [1]; let v = Two(at: 0); print(v.at) }\nstruct Two { at: usize, all: &mut [int] }",
                "Add the missing field `all`",
                "fn main() { let mut all = [1]; let v = Two(at: 0, all: &mut all); print(v.at) }\nstruct Two { at: usize, all: &mut [int] }",
            ),
            // Only a value that can be copied can stand in front of the `;`.
            (
                "struct Arr { a: [(str?); 3], b: [(int?); 3], c: [&str; 9], n: int }\nfn main() { print(Arr(n: 1).n) }",
                "Add the 3 missing fields",
                "struct Arr { a: [(str?); 3], b: [(int?); 3], c: [&str; 9], n: int }\nfn main() { print(Arr(n: 1, a: [none, none, none], b: [none; 3], c: [\"\"; 9]).n) }",
            ),
            // Every missing field at once, in the order of the declaration.
            (
                "fn main() { print(User().age) }",
                "Add the 2 missing fields",
                "fn main() { print(User(name: str(\"\"), age: 0).age) }",
            ),
            (
                "fn main() { print(User(age: 3).age) }",
                "Add the missing field `name`",
                "fn main() { print(User(age: 3, name: str(\"\")).age) }",
            ),
            (
                "fn main() { print(User(str(\"a\")).age) }",
                "Add the missing field `age`",
                "fn main() { print(User(str(\"a\"), 0).age) }",
            ),
            (
                "fn main() { print(Shape.Rect(w: 1)) }",
                "Add the missing field `h`",
                "fn main() { print(Shape.Rect(w: 1, h: 0.0)) }",
            ),
            (
                "fn main() { print(Shape.Rect()) }",
                "Add the 2 missing fields",
                "fn main() { print(Shape.Rect(w: 0, h: 0.0)) }",
            ),
            (
                "enum E { A(int, bool), B }\nfn main() { print(when E.A() { A(n, _) { n } B { 1 } }) }",
                "Add the 2 missing fields",
                "enum E { A(int, bool), B }\nfn main() { print(when E.A(0, false) { A(n, _) { n } B { 1 } }) }",
            ),
            (
                "enum E { A(int, bool), B }\nfn main() { print(when E.A(3) { A(n, _) { n } B { 1 } }) }",
                "Add the missing value",
                "enum E { A(int, bool), B }\nfn main() { print(when E.A(3, false) { A(n, _) { n } B { 1 } }) }",
            ),
            // A line for each one, also if there is no comma at the end.
            (
                "fn main() {\n    let u = User(\n        age: 1\n    )\n    print(u.age)\n}",
                "Add the missing field `name`",
                "fn main() {\n    let u = User(\n        age: 1,\n        name: str(\"\")\n    )\n    print(u.age)\n}",
            ),
            // A struct in a struct, and what the `T` is.
            (
                "fn main() { print(Box(item: 1).item) }",
                "Add the 2 missing fields",
                "fn main() { print(Box(item: 1, next: none, user: User(name: str(\"\"), age: 0)).item) }",
            ),
            // A variable with the same name and the right type.
            (
                "fn f(name: str) -> User { let age = 4; return User(name: name) }\nfn main() { print(f(str(\"a\")).age) }",
                "Add the missing field `age`",
                "fn f(name: str) -> User { let age = 4; return User(name: name, age: age) }\nfn main() { print(f(str(\"a\")).age) }",
            ),
            (
                "fn main() { let age = \"4\"; print(User(name: str(age)).age) }",
                "Add the missing field `age`",
                "fn main() { let age = \"4\"; print(User(name: str(age), age: 0).age) }",
            ),
            (
                "fn main() { let mut all = [str(\"a\")]; let log = Log(at: 0); print(log.at) }",
                "Add the missing field `all`",
                "fn main() { let mut all = [str(\"a\")]; let log = Log(at: 0, all: &mut all); print(log.at) }",
            ),
        ] {
            gives(code, title, want);
        }
        // Only a variable that is there, and the last one with this name.
        for (before, age) in [
            ("let age = \"4\"; let age = 5", "age"),
            ("let age = 5; let age = \"4\"", "0"),
            ("if 1 > 2 { let age = 4; print(age) }", "0"),
        ] {
            let code = |more: &str| {
                format!("fn main() {{ {before}; print(User(name: str(\"\"){more}).age) }}")
            };
            gives(
                &code(""),
                "Add the missing field `age`",
                &code(&format!(", age: {age}")),
            );
        }
        // Lines end in this file as they did.
        let lines = "fn main() {\r\n    print(User(\r\n        age: 1\r\n    ).age)\r\n    quiet()\r\n}\r\n";
        let answers_here = answers(&format!("{}{lines}", START.replace('\n', "\r\n")));
        assert_eq!(answers_here.len(), 2);
        for (title, after) in &answers_here {
            assert_eq!(
                after.matches('\n').count(),
                after.matches("\r\n").count(),
                "{title}: {after}"
            );
            assert!(
                after.matches('\n').count() > START.matches('\n').count() + 6,
                "{title}: {after}"
            );
        }
        // Something that closes itself could do anything then, so nobody makes one up.
        let file = "struct File {\n    n: int\n    auto fn close(self) { print(self.n) }\n}\nstruct Job { n: int, file: File }\n";
        let answers_here = answers(&format!("{START}{file}fn main() {{ print(Job(n: 1).n) }}"));
        assert!(
            answers_here[0].1.ends_with("Job(n: 1, file: file).n) }"),
            "{answers_here:?}"
        );
        // Without a value that fits, there is a name to fill in.
        let answers = answers(&format!("{START}fn main() {{ print(Log(at: 1).at) }}"));
        assert!(
            answers[0].1.ends_with("Log(at: 1, all: all).at) }"),
            "{answers:?}"
        );
    }

    /// The first fix in the first of two files.
    fn fix_in(main: &str, lib: &str) -> Option<String> {
        let path = |name: &str| std::path::PathBuf::from("/none").join(name);
        let texts = [
            (path("main.kr"), main.to_string()),
            (path("lib/lib.kr"), lib.to_string()),
        ];
        let project =
            crate::modules::load(&path("main.kr"), &texts.into_iter().collect()).expect("loads");
        let analysis = Analysis::of_project(&project, &project.files[0].program, |_| true);
        let lints = crate::lint::check_project(&project, &analysis);
        let mut wrong = lints
            .into_iter()
            .filter(|l| l.severity == Severity::Error)
            .peekable();
        assert!(wrong.peek().is_some(), "{main}");
        wrong
            .find_map(|error| error.fix)
            .map(|fix| apply(main, fix.edits))
    }

    #[test]
    fn fields_of_another_module() {
        let main = |code: &str| format!("import \"lib\"\n\nfn main() {{ print({code}) }}\n");
        let lib = "pub struct User {\n    pub name: str\n    id: int\n}\n\npub struct Point {\n    pub x: int\n    pub y: int\n}\n\npub struct Both {\n    pub n: int\n    pub p: Point\n    pub u: User?\n}\n\npub struct Owner {\n    pub n: int\n    pub u: User\n}\n";
        for (code, want) in [
            ("lib.Point(x: 1).x", Some("lib.Point(x: 1, y: 0).x")),
            (
                "lib.Both(n: 1).n",
                Some("lib.Both(n: 1, p: lib.Point(x: 0, y: 0), u: none).n"),
            ),
            // Only `lib` can make a `User`.
            ("lib.User(name: str(\"\")).name", None),
            ("lib.Owner(n: 1).n", Some("lib.Owner(n: 1, u: u).n")),
        ] {
            assert_eq!(fix_in(&main(code), lib), want.map(main), "{code}");
        }
    }

    #[test]
    fn a_when_gets_all_of_its_arms() {
        for (code, title, want) in [
            (
                "fn f(b: bool) -> int? { return when b { true { none } } }\nfn main() { print(f(true)) }",
                "Add a `false` arm",
                "fn f(b: bool) -> int? { return when b { true { none }\nfalse { none } } }\nfn main() { print(f(true)) }",
            ),
            (
                "fn f(s: Shape) -> int { return when s { Dot { 1 } } }\nfn main() { print(f(Shape.Dot)) }",
                "Add a `Rect(w, h)` arm",
                "fn f(s: Shape) -> int { return when s { Dot { 1 }\nRect(w, h) { 0 } } }\nfn main() { print(f(Shape.Dot)) }",
            ),
            (
                "fn main() { let b = 1 > 2; print(when b { true { \"a\" } }) }",
                "Add a `false` arm",
                "fn main() { let b = 1 > 2; print(when b { true { \"a\" }\nfalse { \"\" } }) }",
            ),
            (
                "fn main() { let b = 1 > 2; print(f\"{when b { true { 1 } }}\") }",
                "Add a `false` arm",
                "fn main() { let b = 1 > 2; print(f\"{when b { true { 1 } false { 0 } }}\") }",
            ),
            (
                "fn main() { let b = 1 > 2; when b { true { print(1) } } }",
                "Add a `false` arm",
                "fn main() { let b = 1 > 2; when b { true { print(1) }\nfalse {} } }",
            ),
        ] {
            gives(code, title, want);
        }
        // Nobody uses this value, so the new arm has none.
        let pop = |before: &str, arm: &str, after: &str| {
            let arms = format!("when 1 > 2 {{ true {{ xs.pop() }}{arm} }}");
            format!("fn main() {{ let mut xs = [1]; {before}{arms}{after} }}")
        };
        for (before, after, arm) in [
            ("", "", "false {}"),
            (
                "for i in 0..2 { if i > 0 { print(i) } else if i == 0 { ",
                " } }",
                "false {}",
            ),
            ("when xs.len() { 1 { ", " } _ {} }", "false {}"),
            ("risky(1) else err { ", "; return }", "false {}"),
            ("print(", ")", "false { none }"),
            (
                "let n: int? = if xs.len() > 3 { ",
                " } else { none }; print(n)",
                "false { none }",
            ),
        ] {
            let want = pop(before, &format!("\n{arm}"), after);
            gives(&pop(before, "", after), "Add a `false` arm", &want);
        }
        let test = |arm: &str| {
            format!(
                "fn main() {{}}\ntest \"a\" {{ let mut xs = [1]; when 1 > 2 {{ true {{ xs.pop() }}{arm} }} }}"
            )
        };
        gives(&test(""), "Add a `false` arm", &test("\nfalse {}"));
    }

    #[test]
    fn errors_are_passed_on_or_handled() {
        let own = |body: &str| {
            format!("fn f() -> int fails str {{ {body} }}\nfn main() {{ print(f() else 0) }}")
        };
        for (body, title, want) in [
            ("return risky(1)", PASS_ON, "return try risky(1)"),
            ("return risky(1) + 1", PASS_ON, "return try risky(1) + 1"),
            ("quiet()\nreturn 1", PASS_ON, "try quiet()\nreturn 1"),
            (
                "return find(1) else 2",
                PASS_ON,
                "return (try find(1)) else 2",
            ),
            (
                "print(f\"{risky(1)}\"); return 1",
                PASS_ON,
                "print(f\"{try risky(1)}\"); return 1",
            ),
            (
                "return risky(1)",
                HANDLE,
                "return risky(1) else err {\n    fail err\n}",
            ),
        ] {
            gives(&own(body), title, &own(want));
        }
        let main = |body: &str| format!("fn main() {{\n    {body}\n}}");
        let handled = "else err {\n        print(err)\n        return\n    }";
        for (body, want) in [
            ("quiet()", format!("quiet() {handled}")),
            (
                "let n = risky(1)\n    print(n)",
                format!("let n = risky(1) {handled}\n    print(n)"),
            ),
            (
                "print(risky(1), 2)",
                format!("print(risky(1) {handled}, 2)"),
            ),
            (
                "print(risky(1) + 2)",
                format!("print((risky(1) {handled}) + 2)"),
            ),
            (
                "print(2 + risky(1))",
                format!("print(2 + (risky(1) {handled}))"),
            ),
            ("print(-risky(1))", format!("print(-(risky(1) {handled}))")),
            (
                "if risky(1) > 0 { print(1) }",
                format!("if (risky(1) {handled}) > 0 {{ print(1) }}"),
            ),
            ("print([risky(1)])", format!("print([risky(1) {handled}])")),
            (
                "print([\"a\": risky(1)])",
                format!("print([\"a\": risky(1) {handled}])"),
            ),
            (
                "print(1 > 2 ? 1 : risky(1))",
                format!("print(1 > 2 ? 1 : (risky(1) {handled}))"),
            ),
            (
                "print(User(name: str(\"\"), age: risky(1)).age)",
                format!("print(User(name: str(\"\"), age: risky(1) {handled}).age)"),
            ),
            (
                "print(find(1) else 0)",
                format!("print((find(1) {handled}) else 0)"),
            ),
            ("print(try risky(1))", format!("print(risky(1) {handled})")),
            (
                "print(f\"{risky(1)}\")",
                "print(f\"{risky(1) else err { print(err); return }}\")".to_string(),
            ),
        ] {
            gives(&main(body), HANDLE, &main(&want));
        }
        // What the function has to give, or fail with.
        for (header, last) in [
            ("fn f() -> [int]", "return []"),
            ("fn f() -> Shape", "return Shape.Dot"),
            (
                "fn f() -> User fails User",
                "fail User(name: str(\"\"), age: 0)",
            ),
        ] {
            let code = |rest: &str| {
                format!("{header} {{\n    quiet(){rest}\n    while true {{}}\n}}\nfn main() {{}}")
            };
            gives(
                &code(""),
                HANDLE,
                &code(&format!(
                    " else err {{\n        print(err)\n        {last}\n    }}"
                )),
            );
        }
        gives(
            "fn main() {}\ntest \"a\" { quiet() }",
            HANDLE,
            "fn main() {}\ntest \"a\" { quiet() else err {\n    print(err)\n    return\n} }",
        );
        // Neither `main` nor a test can fail.
        for code in [
            "fn main() { quiet() }",
            "fn main() { try quiet() }",
            "fn main() {}\ntest \"a\" { quiet() }",
        ] {
            let answers = answers(&format!("{START}{code}"));
            let titles: Vec<&String> = answers.iter().map(|(title, _)| title).collect();
            assert_eq!(titles, [HANDLE], "{code}");
        }
        // The call is the place to change, and not every use of its result.
        let answers = answers(&format!(
            "{START}fn main() {{ let n = risky(1); print(n) }}"
        ));
        assert_eq!(answers.len(), 1, "{answers:?}");
    }

    #[test]
    fn a_function_can_start_to_fail() {
        for (code, title, want) in [
            (
                "fn f() -> int { return risky(1) }\nfn main() {}",
                "Add `fails str` to `f` and use `try`",
                "fn f() -> int fails str { return try risky(1) }\nfn main() {}",
            ),
            (
                "fn f() { try quiet() }\nfn main() {}",
                "Add `fails str` to `f`",
                "fn f() fails str { try quiet() }\nfn main() {}",
            ),
            (
                "struct A {\n    n: str\n    fn main(&self) -> &str from self // Why.\n    { fail \"no\" }\n}\nfn main() {}",
                "Add `fails &str` to `main`",
                "struct A {\n    n: str\n    fn main(&self) -> &str from self fails &str // Why.\n    { fail \"no\" }\n}\nfn main() {}",
            ),
        ] {
            gives(code, title, want);
        }
        // Only the `try` goes away, and not the comment after it.
        gives(
            "fn f() -> int { return try /* Why. */ risky(1) }\nfn main() {}",
            HANDLE,
            "fn f() -> int { return /* Why. */ risky(1) else err {\n    print(err)\n    return 0\n} }\nfn main() {}",
        );
        // Only the author knows where the pointer in an error comes from.
        let answers_here = answers(&format!(
            "{START}fn bad(u: &User) fails &User from u {{ fail u }}\nfn f(u: &User) {{ try bad(u) }}\nfn main() {{}}"
        ));
        let titles: Vec<&String> = answers_here.iter().map(|(title, _)| title).collect();
        assert_eq!(titles, [HANDLE]);
        // A method that `==` or a loop calls has to look like this.
        for method in [
            "fn equals(&self, o: &A) -> bool { quiet(); return self.n == o.n }",
            "fn next(&mut self) -> int? { quiet(); return none }",
        ] {
            let code = format!("struct A {{\n    n: int\n    {method}\n}}\nfn main() {{}}");
            let answers = answers(&format!("{START}{code}"));
            let titles: Vec<&String> = answers.iter().map(|(title, _)| title).collect();
            assert_eq!(titles, [HANDLE], "{method}");
        }
        // The same goes for the `key` that a map calls.
        let key = "struct A { n: int }\nimpl Hashable for A {\n    fn key(&self) -> int { quiet(); return self.n }\n}\nfn main() {}";
        let answers_in_key = answers(&format!("{START}{key}"));
        assert_eq!(answers_in_key.iter().map(|(title, _)| title).collect::<Vec<_>>(), [HANDLE]);
        gives(
            "struct A {\n    n: int\n    fn next(&mut self) -> int { return risky(1) }\n}\nfn main() {}",
            "Add `fails str` to `next` and use `try`",
            "struct A {\n    n: int\n    fn next(&mut self) -> int fails str { return try risky(1) }\n}\nfn main() {}",
        );
        // There is no error to pass on.
        assert_eq!(answers("fn f() -> int { return try 1 }\nfn main() {}"), []);
    }

    #[test]
    fn a_new_value_gets_a_variable() {
        let more = "struct Keep {\n    text: str\n    names: [str]\n    fn view(&self) -> &str { return &self.text }\n    fn grow(&mut self) -> &str { self.text.push('x'); return &self.text }\n}\nfn keep() -> Keep { return Keep(text: str(\"a\"), names: [str(\"b\")]) }\nfn load() -> [str] fails str { return [str(\"a\")] }\nfn longest(a: &str, b: &str) -> &str { return a.len() > b.len() ? a : b }\n";
        let kept = |name: &str| format!("Keep the value in a variable `{name}` first");
        for (code, title, want) in [
            (
                "fn main() {\n    let x = keep().view()\n    print(x)\n}",
                kept("value"),
                "fn main() {\n    let value = keep()\n    let x = value.view()\n    print(x)\n}",
            ),
            (
                "fn main() {\n    let x = keep().grow() // Why.\n    print(x)\n}",
                kept("value"),
                "fn main() {\n    let mut value = keep()\n    let x = value.grow() // Why.\n    print(x)\n}",
            ),
            (
                "fn main() { print(1); let x = keep().names.get(0) else { return }; print(x) }",
                kept("value"),
                "fn main() { print(1); let value = keep(); let x = value.names.get(0) else { return }; print(x) }",
            ),
            (
                "fn f() fails str {\n    let list = 1\n    let x = (try load()).get(0) else { return }\n    print(x, list)\n}\nfn main() { f() else { return } }",
                kept("value"),
                "fn f() fails str {\n    let list = 1\n    let value = try load()\n    let x = value.get(0) else { return }\n    print(x, list)\n}\nfn main() { f() else { return } }",
            ),
            (
                "fn f() fails str {\n    let x = &((try load()))\n    print(x)\n}\nfn main() { f() else { return } }",
                kept("list"),
                "fn f() fails str {\n    let list = try load()\n    let x = &list\n    print(x)\n}\nfn main() { f() else { return } }",
            ),
            (
                "fn main() {\n    let x = longest(\"a\", f\"a{1}\")\n    print(x)\n}",
                kept("text"),
                "fn main() {\n    let text = f\"a{1}\"\n    let x = longest(\"a\", &text)\n    print(x)\n}",
            ),
            (
                "fn main() {\n    if 2 > 1 {\n        let x = [1, 2][0..1]\n        print(x)\n    }\n}",
                kept("list"),
                "fn main() {\n    if 2 > 1 {\n        let list = [1, 2]\n        let x = list[0..1]\n        print(x)\n    }\n}",
            ),
            (
                "fn main() { let x: &Keep = &keep(); print(x.text) }",
                kept("value"),
                "fn main() { let value = keep(); let x: &Keep = &value; print(x.text) }",
            ),
            (
                "fn main() { let x = &f\"a{1}\"; let y = x; print(x, y) }",
                kept("text"),
                "fn main() { let text = f\"a{1}\"; let x = &text; let y = x; print(x, y) }",
            ),
            (
                "fn main() { let x: &str = &keep().text; print(x) }",
                kept("value"),
                "fn main() { let value = keep(); let x: &str = &value.text; print(x) }",
            ),
            // In front of the whole `if`.
            (
                "fn main() {\n    if let a = keep().view(); a.len() > 0 { print(a) } else { print(1) }\n}",
                kept("value"),
                "fn main() {\n    let value = keep()\n    if let a = value.view(); a.len() > 0 { print(a) } else { print(1) }\n}",
            ),
            (
                "fn main() {\n    let n = if let a = keep().names.get(0) else { return }; a.len() > 0 { 1 } else { 2 }\n    print(n)\n}",
                kept("value"),
                "fn main() {\n    let value = keep()\n    let n = if let a = value.names.get(0) else { return }; a.len() > 0 { 1 } else { 2 }\n    print(n)\n}",
            ),
            (
                "fn main() { while true { if let a = keep().view(); a.len() > 0 { print(a) }; break } }",
                kept("value"),
                "fn main() { while true { let value = keep(); if let a = value.view(); a.len() > 0 { print(a) }; break } }",
            ),
            // The variable of the `let` itself has the name.
            (
                "fn main() { let value = keep().view(); print(value) }",
                kept("owner"),
                "fn main() { let owner = keep(); let value = owner.view(); print(value) }",
            ),
        ] {
            gives(&format!("{more}{code}"), &title, &format!("{more}{want}"));
        }
        let taken = "let list = 1; let value = 2; let owner = 3; let kept = 4";
        gives(
            &format!(
                "{more}fn main() {{ {taken}; let x = keep().view(); print(x, list, value, owner, kept) }}"
            ),
            &kept("first"),
            &format!(
                "{more}fn main() {{ {taken}; let first = keep(); let x = first.view(); print(x, list, value, owner, kept) }}"
            ),
        );
        // In front of the `let`, the value would be made each time.
        for value in [
            "c ? keep().view() : \"\"",
            "c ? \"\" : keep().view()",
            "longest(o else keep().view(), \"\")",
            "o else (c ? \"\" : keep().view())",
        ] {
            let code =
                format!("fn f(c: bool, o: &str?) {{ let x = {value}; print(x) }}\nfn main() {{}}");
            assert_eq!(answers(&format!("{more}{code}")), [], "{value}");
        }
        for line in [
            "if n > 1 { print(n) } else if let a = keep().view(); a.len() > 0 { print(a) }",
            "if let b = 1; n > b { print(n) } else if let a = keep().view(); a.len() > 0 { print(a) }",
            "while (if let a = keep().view(); a.len() > 5 { true } else { false }) { print(n) }",
            "print(n > 1 ? (if let a = keep().view(); a.len() > 5 { 1 } else { 2 }) : 3)",
            "if let b = n; (if let a = keep().view(); a.len() > 0 { b > 1 } else { false }) { print(n) }",
        ] {
            let code = format!("fn f(n: int) {{ {line} }}\nfn main() {{}}");
            assert_eq!(answers(&format!("{more}{code}")), [], "{line}");
        }
    }

    #[test]
    fn a_borrow_gets_its_mut() {
        for (code, title, want) in [
            (
                "fn main() { let xs = [1]; grow(&xs) }",
                "Write `&mut xs`, and declare `xs` with `let mut`",
                "fn main() { let mut xs = [1]; grow(&mut xs) }",
            ),
            (
                "fn main() { let mut xs = [1]; grow(xs) }",
                "Write `&mut xs`",
                "fn main() { let mut xs = [1]; grow(&mut xs) }",
            ),
            (
                "fn main() { let mut xs = [[1]]; grow( (& /* c */ xs[0]) ) }",
                "Write `&mut xs[0]`",
                "fn main() { let mut xs = [[1]]; grow( (&mut  /* c */ xs[0]) ) }",
            ),
            (
                "fn f(xs: &[int]) { grow(xs) }\nfn main() {}",
                "Take `xs` as `&mut [int]`",
                "fn f(xs: &mut [int]) { grow(xs) }\nfn main() {}",
            ),
            (
                "fn f(xs: &[int]) { xs.push(1) }\nfn main() {}",
                "Take `xs` as `&mut [int]`",
                "fn f(xs: &mut [int]) { xs.push(1) }\nfn main() {}",
            ),
            (
                "fn add(s: &mut str) { s.push('a') }\nfn f(t: &str) { add(t) }\nfn main() {}",
                "Take `t` as `&mut str`",
                "fn add(s: &mut str) { s.push('a') }\nfn f(t: &mut str) { add(t) }\nfn main() {}",
            ),
            (
                "fn f(u: &User) { u.age = 1 }\nfn main() {}",
                "Take `u` as `&mut User`",
                "fn f(u: &mut User) { u.age = 1 }\nfn main() {}",
            ),
            (
                "struct A {\n    n: int\n    fn up(&self) { self.n += 1 }\n}\nfn main() {}",
                "Take `&mut self`",
                "struct A {\n    n: int\n    fn up(&mut self) { self.n += 1 }\n}\nfn main() {}",
            ),
            (
                "struct A {\n    n: int\n    fn next(&self) -> int? { self.n += 1; return none }\n}\nfn main() {}",
                "Take `&mut self`",
                "struct A {\n    n: int\n    fn next(&mut self) -> int? { self.n += 1; return none }\n}\nfn main() {}",
            ),
            (
                "fn main() { let us = [User(name: str(\"\"), age: 1)]; for u in &us { u.age += 1 } }",
                "Write `&mut us`, and declare `us` with `let mut`",
                "fn main() { let mut us = [User(name: str(\"\"), age: 1)]; for u in &mut us { u.age += 1 } }",
            ),
            (
                "fn main() { let mut m = [1: [2]]; for _, v in &m { v.push(1) } }",
                "Write `&mut m`",
                "fn main() { let mut m = [1: [2]]; for _, v in &mut m { v.push(1) } }",
            ),
            (
                "fn main() { let mut o: [int]? = [1]; let xs = &o else { return }; xs.push(1) }",
                "Write `&mut o`",
                "fn main() { let mut o: [int]? = [1]; let xs = &mut o else { return }; xs.push(1) }",
            ),
            (
                "fn main() { let mut o: [int]? = [1]; if let xs = &o { xs.push(1) } }",
                "Write `&mut o`",
                "fn main() { let mut o: [int]? = [1]; if let xs = &mut o { xs.push(1) } }",
            ),
            // `r` itself stays the same.
            (
                "fn main() { let mut xs = [[1]]; let r = &mut xs; grow(&r[0]) }",
                "Write `&mut r[0]`",
                "fn main() { let mut xs = [[1]]; let r = &mut xs; grow(&mut r[0]) }",
            ),
            // A parameter and the names in an arm can't be `mut`, so a variable takes their place.
            (
                "fn f(xs: [int]) { grow(&xs) }\nfn main() {}",
                "Write `&mut xs`, and add `let mut xs = xs` at the start of the function",
                "fn f(xs: [int]) {\nlet mut xs = xs\n grow(&mut xs) }\nfn main() {}",
            ),
            (
                "fn f(xs: [int]) { grow(xs) }\nfn main() {}",
                "Write `&mut xs`, and add `let mut xs = xs` at the start of the function",
                "fn f(xs: [int]) {\nlet mut xs = xs\n grow(&mut xs) }\nfn main() {}",
            ),
            (
                "enum E { Many(xs: [int]), No }\nfn f(e: E) { when e { Many(xs) { grow(&xs) } No {} } }\nfn main() {}",
                "Write `&mut xs`, and add `let mut xs = xs` at the start of the block",
                "enum E { Many(xs: [int]), No }\nfn f(e: E) { when e { Many(xs) {\nlet mut xs = xs\n grow(&mut xs) } No {} } }\nfn main() {}",
            ),
            (
                "fn main() { let mut xs = [1]; let p: &[int] = &xs; p.push(2) }",
                "Write `&mut xs`, and make `p` a `&mut [int]`",
                "fn main() { let mut xs = [1]; let p: &mut [int] = &mut xs; p.push(2) }",
            ),
            (
                "fn main() { let a = 1; let p: & /* c */ int = &a; *p = 2 }",
                "Write `&mut a`, and declare `a` with `let mut`, and make `p` a `&mut int`",
                "fn main() { let mut a = 1; let p: &mut  /* c */ int = &mut a; *p = 2 }",
            ),
            (
                "fn main() { let mut a: [int; 2] = [1, 2]; let p: &[int; 2] = &a; p[0] = 3 }",
                "Write `&mut a`, and make `p` a `&mut [int; 2]`",
                "fn main() { let mut a: [int; 2] = [1, 2]; let p: &mut [int; 2] = &mut a; p[0] = 3 }",
            ),
        ] {
            gives(code, title, want);
        }
        // A pointer that has to point at something else needs its own `mut`. What it points at doesn't.
        const SET: &str = "fn set(p: &mut &int from x, x: &int) { *p = x }\nfn word(s: &mut &str) { *s = \"a\" }\nstruct C { o: &mut [int], all: &mut [[int]], p: &int, s: &str }\n";
        for (code, title, want) in [
            (
                "fn main() { let a = 1; let mut p = &a; set(&p, &a) }",
                "Write `&mut p`",
                "fn main() { let a = 1; let mut p = &a; set(&mut p, &a) }",
            ),
            (
                "fn main() { let a = 1; let p = &a; set(&p, &a) }",
                "Write `&mut p`, and declare `p` with `let mut`",
                "fn main() { let a = 1; let mut p = &a; set(&mut p, &a) }",
            ),
            (
                "fn main() { let a = 1; let p = &a; set(p, &a) }",
                "Write `&mut p`, and declare `p` with `let mut`",
                "fn main() { let a = 1; let mut p = &a; set(&mut p, &a) }",
            ),
            (
                "fn main() { let a = 1; let p = &a; let q = &p; set(q, &a) }",
                "Write `&mut p`, and declare `p` with `let mut`",
                "fn main() { let a = 1; let mut p = &a; let q = &mut p; set(q, &a) }",
            ),
            (
                "fn f(s: &str) { word(&s) }\nfn main() {}",
                "Write `&mut s`, and add `let mut s = s` at the start of the function",
                "fn f(s: &str) {\nlet mut s = s\n word(&mut s) }\nfn main() {}",
            ),
            (
                "fn f(s: &&str) { word(s) }\nfn main() {}",
                "Take `s` as `&mut &str`",
                "fn f(s: &mut &str) { word(s) }\nfn main() {}",
            ),
            (
                "fn main() { let a = 1; let p = &a; let q: &&int = &p; set(q, &a) }",
                "Write `&mut p`, and declare `p` with `let mut`, and make `q` a `&mut &int`",
                "fn main() { let a = 1; let mut p = &a; let q: &mut &int = &mut p; set(q, &a) }",
            ),
            (
                "fn f(c: C, a: &int) { set(&c.p, a) }\nfn main() {}",
                "Write `&mut c.p`, and add `let mut c = c` at the start of the function",
                "fn f(c: C, a: &int) {\nlet mut c = c\n set(&mut c.p, a) }\nfn main() {}",
            ),
            (
                "fn f(c: &C) { word(&c.s) }\nfn main() {}",
                "Take `c` as `&mut C`, and write `&mut c.s`",
                "fn f(c: &mut C) { word(&mut c.s) }\nfn main() {}",
            ),
            // The field changes, and not the text behind it.
            (
                "fn f(c: &C) { c.s = \"a\" }\nfn main() {}",
                "Take `c` as `&mut C`",
                "fn f(c: &mut C) { c.s = \"a\" }\nfn main() {}",
            ),
            // `c` stays the same, because `o` leads to another place.
            (
                "fn f(c: C) { let o = &*c.o; o.push(1) }\nfn main() {}",
                "Write `&mut *c.o`",
                "fn f(c: C) { let o = &mut *c.o; o.push(1) }\nfn main() {}",
            ),
            (
                "fn f(c: C) { grow(&c.all[0]) }\nfn main() {}",
                "Write `&mut c.all[0]`",
                "fn f(c: C) { grow(&mut c.all[0]) }\nfn main() {}",
            ),
        ] {
            gives(&format!("{SET}{code}"), title, &format!("{SET}{want}"));
        }
        // The place that the pointer leads to needs a `mut`, and the pointer too.
        for (code, title, want) in [
            (
                "fn f(all: &[[int]]) { grow(&all[0]) }\nfn main() {}",
                "Take `all` as `&mut [[int]]`, and write `&mut all[0]`",
                "fn f(all: &mut [[int]]) { grow(&mut all[0]) }\nfn main() {}",
            ),
            (
                "struct A {\n    xs: [int]\n    fn up(&self) { grow(self.xs) }\n}\nfn main() {}",
                "Take `&mut self`, and write `&mut self.xs`",
                "struct A {\n    xs: [int]\n    fn up(&mut self) { grow(&mut self.xs) }\n}\nfn main() {}",
            ),
        ] {
            gives(code, title, want);
        }
        // Another `mut` wouldn't help here.
        for code in [
            "fn f() { let mut a: [int; 2] = [1, 2]; let p: &[int] = &a; p.push(3) }",
            "fn f() { let mut a: [int; 2] = [1, 2]; let p: &[int] = &a; p[0] = 3 }",
            "struct A { xs: [int]\n fn eat(self) { grow(&self.xs) } }",
            "struct A { n: int\n fn equals(&self, o: &A) -> bool { self.n = 1; return self.n == o.n } }",
            "struct A { n: int\n fn equals(&self, o: &A) -> bool { o.n = 1; return self.n == o.n } }",
            "struct A { n: int }\nimpl Hashable for A { fn key(&self) -> int { self.n = 1; return self.n } }",
            "fn f(us: &mut [&User]) { us[0].age = 1 }",
            "fn f(us: &[&User]) { us[0].age = 1 }",
            "struct Q { r: &[[int]] }\nfn f(q: Q) { grow(&q.r[0]) }",
            "fn f(s: &str) { s.push('a') }",
            "fn f(m: &mut [str: int]) { for k in m { grow(k) } }",
        ] {
            let answers = answers(&format!("{START}{code}\nfn main() {{}}"));
            assert!(
                answers.iter().all(|(t, _)| !t.contains("&mut")),
                "{code}: {answers:?}"
            );
        }
    }

    #[test]
    fn a_second_import_goes_away() {
        for (src, title, want) in [
            (
                "import \"std/math\"\nimport \"std/math\"\nfn main() {}\n",
                "Remove this import",
                "import \"std/math\"\nfn main() {}\n",
            ),
            (
                "import { PI } from \"std/math\"\nimport { E, PI } from \"std/math\"\n",
                "Remove `PI` from this import",
                "import { PI } from \"std/math\"\nimport { E } from \"std/math\"\n",
            ),
            (
                "import { E as x, PI, E as x, TAU } from \"std/math\"\n",
                "Remove `x` from this import",
                "import { E as x, PI, TAU } from \"std/math\"\n",
            ),
        ] {
            let path = std::path::PathBuf::from("/none/main.kr");
            let texts = [(path.clone(), src.to_string())].into_iter().collect();
            let project = crate::modules::load(&path, &texts).expect("loads");
            let analysis = Analysis::of_project(&project, &project.files[0].program, |_| true);
            let lints = crate::lint::check_project(&project, &analysis);
            let mut wrong = lints
                .iter()
                .filter(|l| l.severity == crate::lint::Severity::Error);
            let fix = wrong
                .next()
                .and_then(|error| error.fix.as_ref())
                .unwrap_or_else(|| panic!("{src}: {lints:?}"));
            assert_eq!(wrong.count(), 0, "{src}: {lints:?}");
            assert_eq!(fix.title, title);
            assert_eq!(apply(src, fix.edits.clone()), want);
        }
    }

    fn in_program<'a>(program: &'a Program, look: &mut dyn FnMut(Node<'a>)) {
        for item in &program.items {
            item.written_functions()
                .iter()
                .for_each(|f| in_block(&f.body, look));
            if let Item::Test(t) = item {
                in_block(&t.body, look);
            }
        }
    }
}
