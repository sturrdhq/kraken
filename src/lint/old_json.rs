//! Advice for the long form of JSON: `Json.Object([Member.new("ok", Json.Bool(true))])` is `["ok": true]` now.
//!
//! `--fix` only changes what means exactly the same after it. Everything else gets advice in words.

use std::collections::{HashMap, HashSet};

use super::json_texts::Names;
use super::{Fix, Lint, Severity};
use crate::analysis::{Analysis, Ty};
use crate::ast::{BinaryOp, Expr, ExprKind, Item, Literal, Node, Pattern, Program, Stmt, StmtKind, UnaryOp, WhenArm, in_block};
use crate::span::Span;

pub fn advice(src: &str, program: &Program, analysis: &Analysis) -> Vec<Lint> {
    let json = Names::of(program, "Json");
    if json.is_empty() {
        return Vec::new();
    }
    let places = analysis.json_places.iter().copied().collect();
    let mut old = OldJson { src, analysis, json, member: Names::of(program, "Member"), places, end: 0, lints: Vec::new() };
    for item in &program.items {
        if let Item::Test(test) = item {
            old.end = 0;
            in_block(&test.body, &mut |node| old.look(node));
        }
        for function in item.functions() {
            old.end = 0;
            in_block(&function.body, &mut |node| old.look(node));
        }
    }
    old.lints
}

struct OldJson<'a> {
    src: &'a str,
    analysis: &'a Analysis,
    json: Names<'a>,
    member: Names<'a>,
    /// Where a `Json` is needed, see `Analysis::json_places`.
    places: HashMap<Span, bool>,
    /// The end of the last value that was looked at as a whole.
    end: usize,
    lints: Vec<Lint>,
}

/// The long form of a value.
enum Old<'e> {
    Null,
    /// `Json.Object(value)`, with the name after the dot.
    Of(&'e str, &'e Expr),
}

type Edits = Vec<(Span, String)>;

impl<'a> OldJson<'a> {
    fn look(&mut self, node: Node<'a>) {
        match node {
            Node::Stmt(Stmt { kind: StmtKind::Let { ty: None, name, value, .. }, .. }) if self.old(value).is_some() => {
                // Without a type, `["ok": true]` would be a map.
                let ty = (Span::new(name.span.end, name.span.end), format!(": {}", self.type_of(value)));
                self.found(value, Some(vec![ty]));
            }
            Node::Expr(expr) if expr.span.start >= self.end && self.old(expr).is_some() => {
                let is_null = matches!(self.old(expr), Some(Old::Null));
                // A `none` is no value at all where a `Json?` is needed.
                let is_needed = self.places.get(&expr.span).is_some_and(|can_be_none| !(is_null && *can_be_none));
                self.found(expr, is_needed.then(Vec::new));
            }
            Node::Expr(Expr { kind: ExprKind::When { scrutinee, arms }, .. }) if arms.iter().any(|arm| self.is_arm(arm)) => {
                self.when(scrutinee, arms);
            }
            _ => {}
        }
    }

    /// The name of the type in `Json.Null` or `json.Json.Null`, as it is written there.
    fn type_of(&self, value: &Expr) -> &'a str {
        let name = match &value.kind {
            ExprKind::Call { callee, .. } => callee,
            _ => value,
        };
        match &name.kind {
            ExprKind::Field { object, .. } => self.text(object.span),
            _ => "Json",
        }
    }

    fn text(&self, at: Span) -> &'a str { &self.src[at.start..at.end] }

    fn is_called(&self, names: &Names, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Ident(name) => names.types.contains(&name.as_str()),
            ExprKind::Field { object, field } => {
                let is_module = |name: &str| names.modules.contains(&name);
                field.name == names.of && matches!(&object.kind, ExprKind::Ident(module) if is_module(module))
            }
            _ => false,
        }
    }

    fn old<'e>(&self, expr: &'e Expr) -> Option<Old<'e>> {
        let (name, args) = match &expr.kind {
            ExprKind::Call { callee, args } => (&**callee, Some(args)),
            _ => (expr, None),
        };
        let ExprKind::Field { object, field } = &name.kind else { return None };
        if !self.is_called(&self.json, object) {
            return None;
        }
        match (field.name.as_str(), args.map(Vec::as_slice)) {
            ("Null", None) => Some(Old::Null),
            (kind @ ("Object" | "Array" | "Str" | "Bool" | "Int" | "BigInt" | "Num"), Some([value])) => Some(Old::Of(kind, &value.value)),
            _ => None,
        }
    }

    /// Advice for the long form `value`. With `more`, it is at a place where the short form means the same after these
    /// changes around it.
    fn found(&mut self, value: &Expr, more: Option<Edits>) {
        self.end = value.span.end;
        let mut edits = more.clone().unwrap_or_default();
        let is_same = self.shorten(value, &mut edits).is_some();
        let fix = Fix { title: "Write the JSON as it looks".to_string(), safe: true, edits };
        let is_from_list = matches!(self.old(value), Some(Old::Of("Object", members)) if !matches!(members.kind, ExprKind::List(_)));
        let help = match more {
            _ if is_from_list => "make it with `let mut out: Json = [:]`, and call `out.add(name, value)` where each name goes into the list",
            Some(_) if is_same => "write the value itself, because a `Json` is needed here",
            _ => "where a type says `Json`, write the value itself, such as `[\"ok\": true]`, `[1, 2]`, `\"text\"` or `none`",
        };
        let message = "this is the long form of JSON, which goes away after this version";
        self.lint(message, value.span, help, Some(fix).filter(|_| is_same && more.is_some()));
    }

    fn lint(&mut self, message: &str, span: Span, help: &str, fix: Option<Fix>) {
        self.lints.push(Lint {
            rule: "old-json",
            severity: Severity::Warning,
            code: None,
            message: message.to_string(),
            span,
            labels: Vec::new(),
            notes: Vec::new(),
            help: Some(help.to_string()),
            fix,
            more: Vec::new(),
            unused: false,
        });
    }

    /// Puts `new` between two places, unless a comment there would be lost.
    fn change(&self, from: usize, to: usize, new: &str, edits: &mut Edits) -> Option<()> {
        let gone = self.src.get(from..to)?;
        if gone.contains("//") || gone.contains("/*") {
            return None;
        }
        edits.push((Span::new(from, to), new.to_string()));
        Some(())
    }

    /// Leaves only `part` of `whole`.
    fn only(&self, whole: Span, part: Span, edits: &mut Edits) -> Option<()> {
        self.change(whole.start, part.start, "", edits)?;
        self.change(part.end, whole.end, "", edits)
    }

    /// Makes the short form of a value where a `Json` is needed. None if it could mean something else.
    fn shorten(&self, value: &Expr, edits: &mut Edits) -> Option<()> {
        let Some(old) = self.old(value) else { return Some(()) };
        let (kind, inner) = match old {
            Old::Null => return self.change(value.span.start, value.span.end, "none", edits),
            Old::Of(kind, inner) => (kind, inner),
        };
        match (kind, &inner.kind) {
            ("Object", ExprKind::List(members)) if members.is_empty() => {
                self.change(value.span.start, value.span.end, "[:]", edits)
            }
            ("Object", ExprKind::List(members)) => {
                self.only(value.span, inner.span, edits)?;
                let mut names = HashSet::new();
                members.iter().try_for_each(|member| {
                    let (name, value) = self.member(member)?;
                    // The same name twice is an error in the short form.
                    if let ExprKind::Literal(Literal::Str(text)) = &name.kind
                        && !names.insert(text)
                    {
                        return None;
                    }
                    self.change(member.span.start, name.span.start, "", edits)?;
                    self.name(member, name, edits)?;
                    self.change(name.span.end, value.span.start, ": ", edits)?;
                    self.shorten(value, edits)?;
                    self.change(value.span.end, member.span.end, "", edits)
                })
            }
            ("Object" | "BigInt", _) => None,
            ("Array", ExprKind::List(items)) => {
                self.only(value.span, inner.span, edits)?;
                items.iter().try_for_each(|item| self.shorten(item, edits))
            }
            _ => {
                let fits = match kind {
                    "Array" => self.has_own_type(inner, false),
                    "Num" if matches!(inner.kind, ExprKind::Literal(Literal::Int { .. })) => {
                        // `2` would be a whole number.
                        self.only(value.span, inner.span, edits)?;
                        edits.pop();
                        return self.change(inner.span.end, value.span.end, ".0", edits).filter(|()| self.has_only_digits(inner));
                    }
                    "Num" => self.has_own_type(inner, true),
                    _ => self.has_own_type(inner, false),
                };
                if !fits {
                    return None;
                }
                let text = self.quoted(inner).unwrap_or(inner);
                self.only(value.span, text.span, edits)
            }
        }
    }

    fn has_only_digits(&self, number: &Expr) -> bool { self.text(number.span).bytes().all(|b| b.is_ascii_digit() || b == b'_') }

    /// The name and the value in `Member.new("a", value)` or `Member(name: str("a"), value: value)`.
    fn member<'e>(&self, member: &'e Expr) -> Option<(&'e Expr, &'e Expr)> {
        let ExprKind::Call { callee, args } = &member.kind else { return None };
        let [name, value] = args.as_slice() else { return None };
        let is_new = matches!(&callee.kind, ExprKind::Field { object, field } if field.name == "new" && self.is_called(&self.member, object));
        let is_in_order = |arg: &crate::ast::CallArg, called: &str| arg.name.as_ref().is_none_or(|name| name.name == called);
        let fits = (is_new || self.is_called(&self.member, callee)) && is_in_order(name, "name") && is_in_order(value, "value");
        fits.then_some((&name.value, &value.value))
    }

    /// The `"a"` in `str("a")`.
    fn quoted<'e>(&self, value: &'e Expr) -> Option<&'e Expr> {
        let ExprKind::Call { callee, args } = &value.kind else { return None };
        let is_str = matches!(&callee.kind, ExprKind::Ident(name) if name == "str");
        let [text] = args.as_slice() else { return None };
        (is_str && matches!(text.value.kind, ExprKind::Literal(Literal::Str(_)))).then_some(&text.value)
    }

    /// Writes the `name` of a `member` as the short form needs it. `Member.new` makes a copy of it, and the short form takes it.
    fn name(&self, member: &Expr, name: &Expr, edits: &mut Edits) -> Option<()> {
        let is_new = matches!(&member.kind, ExprKind::Call { callee, .. } if !self.is_called(&self.member, callee));
        match &name.kind {
            ExprKind::Literal(Literal::Str(_)) | ExprKind::Format(_) => Some(()),
            _ if !is_new => {
                let text = self.quoted(name).unwrap_or(name);
                self.only(name.span, text.span, edits).filter(|()| self.has_own_type(name, false))
            }
            ExprKind::Unary { op: UnaryOp::Ref, expr: text } if is_path(text) => {
                self.change(name.span.start, text.span.start, "", edits)?;
                self.change(text.span.end, name.span.end, ".copy()", edits)
            }
            _ if is_path(name) => self.change(name.span.end, name.span.end, ".copy()", edits),
            _ => None,
        }
    }

    /// Whether `value` has the same type and the same value wherever it is written. What is in a generic call or in a number
    /// without a type can depend on what is needed. A `float` has no number without a dot in it.
    fn has_own_type(&self, value: &Expr, is_float: bool) -> bool {
        let same = |value: &Expr| self.has_own_type(value, is_float);
        match &value.kind {
            ExprKind::Literal(Literal::Int { .. }) => !is_float,
            ExprKind::Literal(literal) => !matches!(literal, Literal::None),
            ExprKind::Format(_) | ExprKind::Cast { .. } | ExprKind::Ident(_) => true,
            ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => self.has_own_type(object, false),
            ExprKind::Unary { expr, .. } => same(expr),
            ExprKind::Binary { left, op, right } => {
                let is_question = matches!(
                    op,
                    BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq | BinaryOp::And | BinaryOp::Or
                );
                is_question || same(left) && same(right)
            }
            ExprKind::Ternary { then_expr, else_expr, .. } => same(then_expr) && same(else_expr),
            ExprKind::ElseValue { expr, fallback } => same(expr) && same(fallback),
            ExprKind::Try(call) => same(call),
            ExprKind::Call { callee, .. } => {
                let (name, object) = match &callee.kind {
                    ExprKind::Ident(_) => (callee.span, None),
                    ExprKind::Field { object, field } => (field.span, Some(object)),
                    _ => return false,
                };
                !self.analysis.filled.contains_key(&name.start) && object.is_none_or(|object| self.has_own_type(object, false))
            }
            _ => false,
        }
    }

    fn is_arm(&self, arm: &WhenArm) -> bool {
        arm.patterns().any(|pattern| match pattern {
            Pattern::Variant { module, qualifier: Some(name), .. } => match module {
                Some(module) => self.json.modules.contains(&module.name.as_str()) && name.name == "Json",
                None => self.json.types.contains(&name.name.as_str()),
            },
            _ => false,
        })
    }

    /// Advice for `when data { Json.Str(text) { .. } }`.
    fn when(&mut self, _scrutinee: &Expr, _arms: &[WhenArm]) {}
}

/// A variable, or a field of one.
fn is_path(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Ident(_) => true,
        ExprKind::Field { object, .. } => is_path(object),
        _ => false,
    }
}

/// Whether this is a `Json` or a pointer to one.
fn _is_json(ty: &Ty) -> bool { matches!(ty.target(), Ty::Named(name) if name.ends_with("Json")) }
