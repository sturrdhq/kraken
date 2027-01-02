//! Advice for the long form of JSON: `Json.Object([Member.new("ok", Json.Bool(true))])` is `["ok": true]` now.
//!
//! `--fix` only changes what means exactly the same after it. Everything else gets advice in words.

use std::collections::{HashMap, HashSet};

use super::json_texts::Names;
use super::{Fix, Lint, Severity, apply};
use crate::analysis::{Analysis, JsonPlace};
use crate::ast::{BinaryOp, Block, CallArg, Expr, ExprKind, Item, Literal, Node, Pattern, Program, Stmt, StmtKind, UnaryOp, WhenArm, in_block, in_expr};
use crate::span::Span;

pub const RULE: &str = "old-json";

pub fn advice(src: &str, program: &Program, analysis: &Analysis) -> Vec<Lint> {
    let json = Names::of(program, "Json");
    if json.is_empty() && analysis.json_whens.is_empty() && analysis.json_lists.is_empty() {
        return Vec::new();
    }
    let places = analysis.json_places.iter().copied().collect();
    let mut old = OldJson { src, analysis, json, member: Names::of(program, "Member"), places, without_type: HashSet::new(), in_default: false, end: 0, lints: Vec::new() };
    for item in &program.items {
        old.end = 0;
        let mut functions = item.functions();
        match item {
            Item::Test(test) => in_block(&test.body, &mut |node| old.look(node)),
            Item::Struct(s) => {
                old.defaults(s.fields.iter().filter_map(|field| field.default.as_deref()));
            }
            Item::Const(c) => c.value.iter().for_each(|value| in_expr(value, &mut |node| old.look(node))),
            Item::Trait(t) => functions = &t.functions,
            _ => {}
        }
        for function in functions {
            old.end = 0;
            old.defaults(function.params.iter().filter_map(|param| param.default.as_deref()));
            old.loops(&function.body, "return");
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
    places: HashMap<Span, JsonPlace>,
    /// Values of a list or a map in a `let` without a type. There, `none` could mean two things.
    without_type: HashSet<Span>,
    /// Whether this is a default value, which can't use a variable.
    in_default: bool,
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
    fn defaults(&mut self, values: impl Iterator<Item = &'a Expr>) {
        self.in_default = true;
        values.for_each(|value| in_expr(value, &mut |node| self.look(node)));
        self.in_default = false;
    }

    fn look(&mut self, node: Node<'a>) {
        if let Node::Stmt(Stmt { kind: StmtKind::Let { ty: None, value, .. }, .. }) = node {
            match &value.kind {
                ExprKind::List(items) => self.without_type.extend(items.iter().map(|item| item.span)),
                ExprKind::Map(pairs) => self.without_type.extend(pairs.iter().map(|(_, value)| value.span)),
                _ => {}
            }
        }
        match node {
            Node::Stmt(Stmt { kind: StmtKind::Let { ty: None, name, value, .. }, .. }) if self.old(value).is_some() => {
                // Without a type, `["ok": true]` would be a map.
                let ty = (Span::new(name.span.end, name.span.end), format!(": {}", self.type_of(value)));
                self.found(value, Some(vec![ty]));
            }
            Node::Expr(expr) if expr.span.start >= self.end && self.old(expr).is_some() => {
                let is_right = |old: Old| match (self.places.get(&expr.span), old) {
                    (_, Old::Null) if self.without_type.contains(&expr.span) => false,
                    (None, _) | (Some(JsonPlace::CanBeNone | JsonPlace::Compared), Old::Null) => false,
                    (Some(JsonPlace::Compared), Old::Of(_, value)) => is_written_out(value),
                    _ => true,
                };
                let is_right = self.old(expr).is_some_and(is_right);
                self.found(expr, is_right.then(Vec::new));
            }
            Node::Expr(Expr { kind: ExprKind::When { scrutinee, arms }, span }) => {
                if let Some(&(_, only_reads)) = self.analysis.json_whens.iter().find(|(at, _)| at == span) {
                    self.when(scrutinee, arms, only_reads);
                }
            }
            Node::Stmt(Stmt { kind: StmtKind::For { body, .. } | StmtKind::While { body, .. }, .. }) => self.loops(body, "continue"),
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
        let mut inside = Edits::new();
        let is_same = self.shorten(value, &mut inside).is_some();
        // The brackets of both forms don't match, so the whole value is one change.
        let start = value.span.start;
        let inside = inside.into_iter().map(|(at, text)| (Span::new(at.start - start, at.end - start), text)).collect();
        let mut edits = more.clone().unwrap_or_default();
        edits.push((value.span, apply(self.text(value.span), inside)));
        let fix = Fix { title: "Write the JSON as it looks".to_string(), safe: true, edits };
        let is_from_list = matches!(self.old(value), Some(Old::Of("Object", members)) if !matches!(members.kind, ExprKind::List(_)));
        let help = match more {
            _ if is_from_list => "make it with `let mut out: Json = [:]`, and call `out.add(name, value)` where each name goes into the list",
            Some(_) if is_same => "write the value itself, because a `Json` is needed here",
            _ if matches!(self.old(value), Some(Old::Null)) => self.help_for_null(value.span),
            _ => "where a type says `Json`, write the value itself, such as `[\"ok\": true]`, `[1, 2]` or `\"text\"`",
        };
        let message = "this is the long form of JSON, which goes away after this version";
        self.lint(message, value.span, help, Some(fix).filter(|_| is_same && more.is_some()));
    }

    /// What to do about a `Json.Null` that can't just become a `none`.
    fn help_for_null(&self, at: Span) -> &'static str {
        if self.without_type.contains(&at) {
            return "write the type too, and then `none`, such as `let all: [Json] = [1, none]` or `let all: [str: Json] = ..`";
        }
        match self.places.get(&at) {
            Some(JsonPlace::CanBeNone) if self.in_default => {
                "a `Json?` is needed here, and there `none` means no value. For null, make the type a `Json`, as in `data: Json = none`"
            }
            Some(JsonPlace::CanBeNone) => {
                "a `Json?` is needed here, and there `none` means no value. For null, write `let empty: Json = none` first, and `empty` here"
            }
            _ => "where a type says `Json`, write `none`. To ask whether a value is null, use `is_null()`",
        }
    }

    fn lint(&mut self, message: &str, span: Span, help: &str, fix: Option<Fix>) {
        self.lints.push(Lint {
            rule: RULE,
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
                if !self.has_own_type(inner) {
                    return None;
                }
                let text = self.quoted(inner).unwrap_or(inner);
                self.only(value.span, text.span, edits)
            }
        }
    }

    /// The name and the value in `Member.new("a", value)` or `Member(name: str("a"), value: value)`.
    fn member<'e>(&self, member: &'e Expr) -> Option<(&'e Expr, &'e Expr)> {
        let ExprKind::Call { callee, args } = &member.kind else { return None };
        let [name, value] = args.as_slice() else { return None };
        let is_new = matches!(&callee.kind, ExprKind::Field { object, field } if field.name == "new" && self.is_called(&self.member, object));
        let is_in_order = |arg: &CallArg, called: &str| arg.name.as_ref().is_none_or(|name| name.name == called);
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
                self.only(name.span, text.span, edits).filter(|()| self.has_own_type(name))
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
    /// without a type can depend on what is needed.
    fn has_own_type(&self, value: &Expr) -> bool {
        let same = |value: &Expr| self.has_own_type(value);
        match &value.kind {
            ExprKind::Literal(literal) => !matches!(literal, Literal::None),
            ExprKind::Format(_) | ExprKind::Cast { .. } | ExprKind::Ident(_) => true,
            ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => same(object),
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
                !self.analysis.filled.contains_key(&name.start) && object.is_none_or(|object| same(object))
            }
            _ => false,
        }
    }

    /// Advice for `when data { Json.Str(text) { .. } }`. It is the same with `kind()` if it takes nothing out of the `Json`.
    fn when(&mut self, value: &Expr, arms: &[WhenArm], only_reads: bool) {
        let takes = |kind: &str| matches!(kind, "Str" | "Array" | "Object");
        // The number in a `BigInt` is another type in the two.
        let is_same = |arm: &WhenArm| !arm.takes(|kind, _| kind == "BigInt" || !only_reads && takes(kind));
        let place = match &value.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr } => expr,
            _ => value,
        };
        let edits = (is_place(place) && arms.iter().all(is_same)).then(|| {
            let mut edits = Edits::new();
            self.change(value.span.start, place.span.start, "", &mut edits)?;
            edits.push((Span::new(place.span.end, place.span.end), ".kind()".to_string()));
            for pattern in arms.iter().flat_map(WhenArm::patterns) {
                if let Pattern::Variant { qualifier: Some(_), name, span, .. } = pattern {
                    self.change(span.start, name.span.end, &name.name, &mut edits)?;
                }
            }
            Some(edits)
        });
        let fix = edits.flatten().map(|edits| Fix { title: "Ask for the `kind()`".to_string(), safe: true, edits });
        let help = match fix {
            Some(_) => "ask for its `kind()`, which gives the same",
            None => {
                "`when data.kind() { Str(text) { .. } }` only reads, so copy what has to stay. To change the value, use `set`, `push`, \
                 `get_mut` or `at_mut`"
            }
        };
        self.lint("a `when` over the `Json` itself goes away after this version", value.span, help, fix);
    }

    /// Advice for a loop over `data.as_array() else { return }`, if the same comes after the loop anyway. `end` is what the end of
    /// the block does.
    fn loops(&mut self, block: &Block, end: &str) {
        for (i, stmt) in block.stmts.iter().enumerate() {
            let StmtKind::For { iter, .. } = &stmt.kind else { continue };
            let ExprKind::ElseBlock { expr: call, binding: None, block: other } = &iter.kind else { continue };
            let ExprKind::Call { callee, .. } = &call.kind else { continue };
            let ExprKind::Field { field, .. } = &callee.kind else { continue };
            let Some(&(_, name)) = self.analysis.json_lists.iter().find(|(at, _)| *at == field.span) else { continue };
            let [leaves] = other.stmts.as_slice() else { continue };
            let after = block.stmts.get(i + 1).map_or(end, |next| self.text(next.span));
            let mut edits = vec![(field.span, name.to_string())];
            if self.text(leaves.span) != after || self.change(call.span.end, iter.span.end, "", &mut edits).is_none() {
                continue;
            }
            let message = format!("a loop over `{name}()` needs no `else`, because it has no rounds for another kind of value");
            let fix = Fix { title: format!("Loop over `{name}()`"), safe: true, edits };
            self.lint(&message, iter.span, &format!("call `{name}()`"), Some(fix));
        }
    }
}

/// A literal, also with a `-` before it, or a list.
fn is_written_out(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Literal(_) | ExprKind::List(_) => true,
        ExprKind::Unary { op: UnaryOp::Neg, expr } => matches!(expr.kind, ExprKind::Literal(_)),
        _ => false,
    }
}

/// A variable, or a field of one.
fn is_path(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Ident(_) => true,
        ExprKind::Field { object, .. } => is_path(object),
        _ => false,
    }
}

/// A variable, or something in one.
fn is_place(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Ident(_) => true,
        ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => is_place(object),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::RULE;
    use crate::analysis::Analysis;
    use crate::lint::{Lint, check_project, fix_all, is_broken};
    use crate::modules::tests::project_in;

    const HEAD: &str = "import { Json, Member, parse } from \"std/json\"\n\n";

    fn lints(src: &str) -> Vec<Lint> {
        let project = project_in(&format!("--- main.kr\n{src}"));
        assert!(!is_broken(&project.files[0]), "{src}");
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        check_project(&project, &analysis)
    }

    /// The body of `main` after `--fix`, and how many places still have advice.
    #[track_caller]
    fn check(before: &str, after: &str, left: usize) {
        let program = |body: &str| format!("{HEAD}{body}\n");
        let fixed = fix_all(&program(before), |text| Ok(lints(text))).expect("parses").0;
        let without_head = fixed.split_once("\"std/json\"\n\n").expect("the import stays").1.trim_end();
        assert_eq!(without_head, after);
        let errors: Vec<_> = lints(&fixed).into_iter().filter(|l| l.severity == crate::lint::Severity::Error).map(|l| l.message).collect();
        assert_eq!(errors, [""; 0], "{fixed}");
        let of_json = lints(&fixed).into_iter().filter(|l| l.rule == RULE).count();
        assert_eq!(of_json, left, "{fixed}");
    }

    /// The same for statements in a function that has `name: &str`, `all: [Json]` and `n: int`.
    #[track_caller]
    fn check_in_body(before: &str, after: &str, left: usize) {
        let whole = |body: &str| format!("fn f(name: &str, all: [Json], n: int, x: float) {{\n    {body}\n}}");
        check(&whole(before), &whole(after), left);
    }

    #[test]
    fn a_value_is_written_as_it_looks() {
        for (before, after) in [
            ("let a = Json.Object([Member.new(\"ok\", Json.Bool(true))])\n    print(a)", "let a: Json = [\"ok\": true]\n    print(a)"),
            ("let a: Json = Json.Array([Json.Int(1), Json.Num(2.5), Json.Null])\n    print(a)", "let a: Json = [1, 2.5, none]\n    print(a)"),
            ("let a = Json.Object([])\n    print(a)", "let a: Json = [:]\n    print(a)"),
            ("let a = Json.Array([])\n    print(a)", "let a: Json = []\n    print(a)"),
            ("let a = Json.Array(all)\n    print(a)", "let a: Json = all\n    print(a)"),
            ("let a = Json.Str(str(\"x\"))\n    print(a)", "let a: Json = \"x\"\n    print(a)"),
            ("let a = Json.Str(name.copy())\n    print(a)", "let a: Json = name.copy()\n    print(a)"),
            ("let a = Json.Str(f\"{n}!\")\n    print(a)", "let a: Json = f\"{n}!\"\n    print(a)"),
            ("let a = Json.Num(-2.0)\n    print(a)", "let a: Json = -2.0\n    print(a)"),
            ("let a = Json.Num(x * 2.0)\n    print(a)", "let a: Json = x * 2.0\n    print(a)"),
            ("let a = Json.Int(n * 2)\n    print(a)", "let a: Json = n * 2\n    print(a)"),
            ("let a = Json.Null\n    print(a)", "let a: Json = none\n    print(a)"),
            ("print(all[0] == Json.Num(-1.5), all[0] == Json.Array([Json.Int(n)]))", "print(all[0] == -1.5, all[0] == [n])"),
            (
                "let a = Json.Object([Member.new(name, Json.Object([Member(name: str(\"b\"), value: Json.Num(x))]))])\n    print(a)",
                "let a: Json = [name.copy(): [\"b\": x]]\n    print(a)",
            ),
        ] {
            check_in_body(before, after, 0);
        }
    }

    #[test]
    fn what_could_change_stays() {
        for (body, left) in [
            // The same name twice is an error in the short form.
            ("let a = Json.Object([Member.new(\"a\", Json.Null), Member.new(\"a\", Json.Null)])\n    print(a)", 1),
            // Here `none` is no value at all.
            ("let a: Json? = Json.Null\n    print(a == none)", 1),
            // Nothing says that a `Json` is needed.
            ("print(Json.Int(1))", 1),
            // The comment would be gone.
            ("let a = Json.Object([\n        Member.new(\"a\", // first\n            Json.Null),\n    ])\n    print(a)", 1),
            // Only what is written out becomes a `Json` in a comparison.
            ("let a: Json = 1\n    print(a == Json.Int(n), a == Json.Null)", 2),
            ("let a = Json.Object(all.map(|v| Member.new(\"a\", v.copy())))\n    print(a)", 1),
        ] {
            check_in_body(body, body, left);
        }
    }

    #[test]
    fn help_for_null() {
        let src = format!(
            "{HEAD}fn opt(data: Json? = Json.Null) -> bool {{ return data == none }}\n\n\
             fn give(n: int) -> Json? {{ return n > 0 ? Json.Null : none }}\n\n\
             fn main() {{\n    let a: Json? = Json.Null\n    let b = [Json.Int(1), Json.Null]\n    let c = [\"a\": Json.Int(1), \"b\": Json.Null]\n    \
             print(a, b, c, opt(Json.Null), give(1), b[0] == Json.Null)\n}}\n"
        );
        let all = lints(&src);
        assert!(all.iter().all(|l| l.severity == crate::lint::Severity::Warning), "{all:?}");
        let found = all.into_iter().filter(|l| l.rule == RULE && src[l.span.start..l.span.end] == *"Json.Null");
        let found: Vec<_> = found.map(|l| (l.help.expect("a help"), l.fix.is_some())).collect();
        let want = [
            "as in `data: Json = none`", "For null, write `let empty: Json = none` first", "For null, write `let empty: Json = none` first",
            "write the type too", "write the type too", "For null, write `let empty: Json = none` first", "use `is_null()`",
        ];
        assert_eq!(found.len(), want.len(), "{found:?}");
        for ((help, has_fix), want) in found.iter().zip(want) {
            assert!(help.contains(want) && !has_fix, "{help}, and not {want}");
        }
        // What the help says is right.
        let after = "fn opt(data: Json = none) -> bool { return data.is_null() }\n\n\
                     fn main() {\n    let empty: Json = none\n    let a: Json? = empty\n    let b: [Json] = [1, none]\n    \
                     let c: [str: Json] = [\"a\": 1, \"b\": none]\n    print(a, b, c, opt())\n}";
        check(after, after, 0);
    }

    #[test]
    fn values_outside_of_functions() {
        let before = "struct Page { id: int, more: Json = Json.Null, rows: Json = Json.Array([]), one: Json? = Json.Null }\n\n\
                      fn show(data: Json = Json.Object([])) -> str { return data.to_text() }\n\n\
                      trait Shape {\n    fn json(&self, more: Json = Json.Int(1)) -> Json { return Json.Array([Json.Str(str(\"a\")), more]) }\n}";
        let after = "struct Page { id: int, more: Json = none, rows: Json = [], one: Json? = Json.Null }\n\n\
                     fn show(data: Json = [:]) -> str { return data.to_text() }\n\n\
                     trait Shape {\n    fn json(&self, more: Json = 1) -> Json { return [\"a\", more] }\n}";
        check(before, after, 1);
    }

    /// Until the other mistakes are repaired, nobody can tell whether the short form means the same.
    #[test]
    fn json_stays_while_there_are_errors() {
        let program = |given: &str, second: &str| {
            format!("fn f(n: int) -> int {{ return n }}\n\nfn main() {{\n    let a: Json = {second}\n    print(a, f({given}))\n}}")
        };
        let stays = |body: String| {
            // The names that nobody uses go away from the import.
            let fixed = fix_all(&format!("{HEAD}{body}\n"), |text| Ok(lints(text))).expect("parses").0;
            assert_eq!(fixed.split_once("\"std/json\"\n\n").expect("the import stays").1.trim_end(), body);
        };
        // `Json.Num(1)` needs a `1.0`, and `1` would be another value.
        stays(program("1", "Json.Num(1)"));
        stays(program("\"text\"", "Json.Array([Json.Null])"));
        check(&program("1", "Json.Array([Json.Null])"), &program("1", "[none]"), 0);
    }

    #[test]
    fn a_when_that_only_reads() {
        let arms = |head: &str, kind: &str| {
            format!(
                "fn f(data: &Json, own: Json) -> int {{\n    when {head} {{\n        {kind}Int(n) {{ return n }}\n        {kind}Str(_) | {kind}Null {{ return 1 }}\n        _ {{ return 0 }}\n    }}\n}}"
            )
        };
        check(&arms("data", "Json."), &arms("data.kind()", ""), 0);
        check(&arms("&own", "Json."), &arms("own.kind()", ""), 0);
        check(&arms("own", ""), &arms("own.kind()", ""), 0);
        let takes = "fn f(own: Json) -> str {\n    when own {\n        Json.Str(text) { return text }\n        _ { return str(\"\") }\n    }\n}";
        check(takes, takes, 1);
        let big = "fn f(data: &Json) -> str {\n    when data {\n        Json.BigInt(n) { return n.digits().copy() }\n        _ { return str(\"\") }\n    }\n}";
        check(big, big, 1);
        let changes = "fn f(data: &mut Json) {\n    when data {\n        Json.Int(n) { *n += 1 }\n        _ {}\n    }\n}";
        check(changes, changes, 1);
    }

    #[test]
    fn a_loop_needs_no_else() {
        let program = |call: &str, after: &str| format!("fn f(data: &Json) -> int {{\n    let mut n = 0\n    for x in data.{call} {{\n        if x.is_null() {{ n += 1 }}\n    }}\n{after}}}");
        let before = program("as_array() else { return 0 }", "    return 0\n");
        check(&before, &program("items()", "    return 0\n"), 0);
        // After the loop comes something else, so without a list it isn't the same.
        let other = program("as_array() else { return 0 }", "    return n + 1\n");
        check(&other, &other, 0);
        check(
            "fn f(all: &[Json]) {\n    for data in all {\n        for member in data.as_object() else { continue } { print(member.name) }\n    }\n}",
            "fn f(all: &[Json]) {\n    for data in all {\n        for member in data.members() { print(member.name) }\n    }\n}",
            0,
        );
    }
}
