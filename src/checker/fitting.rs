//! What to write where a value has another type than the one that is needed: why, and the changed line.

use super::numbers::number_behind;
use super::written::{Edits, around, at, behind, has_brackets, is_one, is_one_with_dot};
use super::*;
use crate::types::IntType;

/// The end of the help for an error that the function can pass on. The editor offers that then.
pub(crate) const TO_CALLER: &str = "with a `try`";

/// The help for one place, and what it changes there.
pub(super) struct Fit {
    help: String,
    change: Edits,
}

impl Fit {
    fn new(help: impl Into<String>, change: Edits) -> Self {
        Self { help: help.into(), change }
    }

    pub(super) fn on(self, found: Diagnostic) -> Diagnostic {
        // The checker writes a loop for `xs.filter(f)`, and nobody can change a line in that.
        if self.change.iter().any(|(place, _)| place.is_hidden() || at(place.start).is_hidden()) {
            return found;
        }
        self.change.into_iter().fold(found.with_help(self.help), |found, (place, text)| found.with_change(place, text))
    }
}

/// The text of a literal such as `"5"`, if it is written on one line and exactly like that.
pub(super) fn plain_text(value: &Expr) -> Option<&str> {
    let ExprKind::Literal(Literal::Str(text)) = &value.kind else { return None };
    let written: usize = text.chars().map(|c| if matches!(c, '\n' | '\t' | '\r' | '\\' | '"' | '\0') { 2 } else { c.len_utf8() }).sum();
    (value.span.end - value.span.start == written + 2).then_some(text)
}

/// Replaces the quotes around a literal.
fn other_quotes(value: &Expr, before: &str, after: &str) -> Edits {
    let Span { start, end, .. } = value.span;
    vec![(Span::new(start, start + 1), before.to_string()), (Span::new(end - 1, end), after.to_string())]
}

/// Writes an `else` behind the value of a whole statement.
fn behind_it(value: &Expr, text: &str) -> Edits {
    around(value, "", &format!(" {text}"))
}

/// Whether formatted text can show it.
fn can_be_shown(ty: &Type) -> bool {
    ty.is_numeric() || ty.is_text() || matches!(ty, Type::Bool | Type::Char)
}

/// `n` as a part of a formatted text. A number that is written there needs no name.
fn as_text(value: &Expr) -> Edits {
    let is_plain = |letter: char| !letter.is_control() && !matches!(letter, '"' | '\'' | '\\');
    match &value.kind {
        ExprKind::Literal(Literal::Char(letter)) if is_plain(*letter) => other_quotes(value, "\"", "\""),
        _ => around(value, "f\"{", "}\""),
    }
}

/// A value that stands for nothing, such as `0`.
fn nothing(ty: &Type) -> Option<&'static str> {
    Some(match ty {
        Type::Int(_) => "0",
        Type::Float(_) => "0.0",
        Type::Bool => "false",
        Type::Str | Type::StrView => "\"\"",
        Type::List(_) => "[]",
        _ => return None,
    })
}

/// Whether `value` is a literal that isn't the one that `nothing` gives: `3` and `-1`, but not `0`.
fn is_something(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Unary { op: UnaryOp::Neg, expr } => is_something(expr),
        ExprKind::Literal(literal) => match literal {
            Literal::Int { value, .. } => *value != 0,
            Literal::Float { value, single, .. } => *value != 0.0 && *single != 0.0,
            Literal::Str(text) => !text.is_empty(),
            Literal::Bool(value) => *value,
            Literal::Char(_) | Literal::None => false,
        },
        _ => false,
    }
}

fn is_equality(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::Eq | BinaryOp::NotEq)
}

fn compares(op: BinaryOp) -> bool {
    is_equality(op) || matches!(op, BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq)
}

/// The help for `age == 0` if `age` can be `none`. No line is right for all programs: `(age else 0) == 0` is true if there is
/// no age.
fn compare_what_is_there(value: &Expr) -> String {
    let text = value.text_before_dot().filter(|text| text.len() < 30).unwrap_or("...".to_string());
    format!("{} can be `none`. To compare its value, write `if let value = {text} {{ ... }}`", name_of(value))
}

/// How a value is called in a sentence.
fn name_of(value: &Expr) -> String {
    let text = value.text_before_dot().filter(|text| text.len() < 30);
    text.map_or("this".to_string(), |text| format!("`{text}`"))
}

/// Why a number becomes another type only with an `as`, and what gets lost.
fn why_as(from: &Type, to: &Type) -> String {
    let loses = match (from, to) {
        (Type::Int(a), Type::Int(b)) if a.is_signed() && !b.is_signed() && a.bits() <= b.bits() => ". A number below 0 becomes a very large one",
        (Type::Int(a), Type::Int(b)) if a.bits() > b.bits() => ". A number that doesn't fit becomes another one",
        _ => "",
    };
    format!("numbers of different types never mix by themselves, so convert it with `as {to}`{loses}")
}

/// Whether what is after the point is lost in a `/` before the value becomes a `float`.
fn divides(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Binary { op: BinaryOp::Div, .. } => true,
        ExprKind::Binary { left, right, .. } => divides(left) || divides(right),
        ExprKind::Unary { op: UnaryOp::Neg, expr } => divides(expr),
        _ => false,
    }
}

/// `sum / count` with whole numbers, where a `float` is needed. The point can be wanted or not.
fn divided(value: &Expr, to: &Type) -> Fit {
    let one = |number: &Expr| match &number.kind {
        ExprKind::Literal(Literal::Int { value, suffix: None }) => Some(format!("{value}.0")),
        _ => number.text_before_dot().map(|text| format!("{text} as {to}")),
    };
    let both = match &value.kind {
        ExprKind::Binary { left, op: BinaryOp::Div, right } => one(left).zip(one(right)),
        _ => None,
    };
    let first = "a `/` with two whole numbers leaves out what is after the point";
    let keep = match both {
        Some((left, right)) => format!("To keep it, write `{left} / {right}`"),
        None => format!("To keep it, convert the numbers around the `/` first, each with `as {to}`"),
    };
    Fit::new(format!("{first}. {keep}. If it isn't needed, convert the whole result with `as {to}`"), Vec::new())
}

/// ` as int` behind each number of a calculation, so that a smaller type can't be too small for the result.
fn each_as(value: &Expr, to: &Type) -> Edits {
    match &value.kind {
        ExprKind::Binary { left, op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul, right } => [each_as(left, to), each_as(right, to)].concat(),
        ExprKind::Literal(Literal::Int { suffix: None, .. }) => Vec::new(),
        _ => behind(value, "", &format!(" as {to}")),
    }
}

/// Whether `to` has every number of `from`, except the very large ones of a `usize`.
fn is_larger(from: &Type, to: &Type) -> bool {
    match (from, to) {
        (Type::Int(a), Type::Int(b)) => b.bits() > a.bits() && (b.is_signed() || !a.is_signed()) || b.is_signed() && !a.is_signed() && a.bits() == b.bits(),
        _ => false,
    }
}

/// The type for a calculation with both, if it has all numbers of the other one, or nearly all.
fn larger<'t>(a: &'t Type, b: &'t Type) -> Option<&'t Type> {
    match (a, b) {
        (Type::Float(x), Type::Float(_)) => Some(if *x == FloatType::F64 { a } else { b }),
        (Type::Float(_), Type::Int(_)) => Some(a),
        (Type::Int(_), Type::Float(_)) => Some(b),
        (Type::Int(x), Type::Int(y)) if x.is_signed() == y.is_signed() => Some(if x.bits() >= y.bits() { a } else { b }),
        (Type::Int(x), Type::Int(y)) => {
            let (signed, size, other) = if x.is_signed() { (a, x.bits(), y.bits()) } else { (b, y.bits(), x.bits()) };
            (size >= other).then_some(signed)
        }
        _ => None,
    }
}

/// `left + right + ..` as one formatted text: `"Hello " + name + "!"` becomes `f"Hello {name}!"`. `whole` is the longest
/// sum that starts with these two.
fn one_text(left: &Expr, right: &Expr, whole: Option<&Expr>) -> Option<Edits> {
    let (mut rest, mut sum) = (Vec::new(), whole);
    loop {
        match sum.map(|sum| (&sum.kind, has_brackets(sum))) {
            Some((ExprKind::Binary { left: a, op: BinaryOp::Add, right: b }, brackets)) => {
                if a.span == left.span && b.span == right.span {
                    break;
                }
                if brackets && !rest.is_empty() {
                    rest.clear();
                    break;
                }
                rest.push(&**b);
                sum = Some(a);
            }
            _ => {
                rest.clear();
                break;
            }
        }
    }
    let parts: Vec<&Expr> = [left, right].into_iter().chain(rest.into_iter().rev()).collect();
    let mut change = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let (is_first, is_last) = (i == 0, i + 1 == parts.len());
        let Span { start, end, .. } = part.span;
        // The `+` before it goes too.
        let from = if is_first { start } else { parts[i - 1].span.end };
        let is_formatted = matches!(part.kind, ExprKind::Format(_));
        if is_formatted || matches!(part.kind, ExprKind::Literal(Literal::Str(_))) {
            if !is_formatted {
                plain_text(part).filter(|text| !text.contains(['{', '}']))?;
            }
            let opening = Span::new(from, start + 1 + usize::from(is_formatted));
            change.push((opening, if is_first { "f\"" } else { "" }.to_string()));
            if !is_last {
                change.push((Span::new(end - 1, end), String::new()));
            }
        } else {
            change.push((Span::new(from, start), if is_first { "f\"{" } else { "{" }.to_string()));
            change.push((at(end), if is_last { "}\"" } else { "}" }.to_string()));
        }
    }
    Some(change)
}

impl FnChecker<'_> {
    /// What to write where an `expected` is needed and the value is an `actual`. There is nothing for generic code, because
    /// other versions of it have other types.
    pub(super) fn to_fit(&self, expected: &Type, actual: &Type, value: &Expr, wanted: Wanted) -> Option<Fit> {
        if !self.env.is_empty() {
            return None;
        }
        if expected.is_numeric() && actual.is_numeric() && expected != actual {
            let number = match &value.kind {
                ExprKind::Unary { op: UnaryOp::Neg, expr } => expr,
                _ => value,
            };
            let is_written = matches!(&number.kind, ExprKind::Literal(Literal::Int { value, suffix: None })
                if number.span.end - number.span.start == value.to_string().len());
            if is_written && matches!(expected, Type::Float(_)) {
                return Some(Fit::new(format!("a number of type `{expected}` has a point"), around(value, "", ".0")));
            }
            if matches!((expected, actual), (Type::Int(_), Type::Float(_))) {
                let cut = value.text_before_dot().map_or(format!("`as {expected}`"), |text| format!("`{text} as {expected}`"));
                let help = format!("`{expected}` is for whole numbers, and {cut} leaves out what is after the point. To keep it, use the type `{actual}` instead");
                return Some(Fit::new(help, Vec::new()));
            }
            if matches!(expected, Type::Float(_)) && divides(value) {
                return Some(divided(value, expected));
            }
            let change = if is_larger(actual, expected) { each_as(value, expected) } else { Vec::new() };
            // A calculation with only written numbers has none to convert.
            let change = if change.is_empty() { behind(value, "", &format!(" as {expected}")) } else { change };
            return Some(Fit::new(why_as(actual, expected), change));
        }
        match (expected, actual) {
            // A `&str` to something that ends with this statement can only be a parameter.
            (Type::StrView, _) if !matches!(wanted, Wanted::Param(_)) => None,
            (Type::Str | Type::StrView, ty) if can_be_shown(ty) && !ty.is_text() => {
                let what = if *ty == Type::Char { "one letter isn't a text, so make one of it" } else { "make a text of it" };
                Some(Fit::new(what, as_text(value)))
            }
            (Type::Int(_) | Type::Float(_), Type::Str | Type::StrView) => self.number_from_text(expected, value),
            (Type::Int(_), Type::Bool) => {
                let help = "`as` makes a 1 of `true` and a 0 of `false`";
                Some(Fit::new(help, behind(value, "", &format!(" as {expected}"))))
            }
            (Type::Int(to), Type::Char)
                if *to == IntType::U8 || matches!(&value.kind, ExprKind::Literal(Literal::Char(c)) if !c.is_ascii_digit()) =>
            {
                Some(Fit::new("each letter has a number, and `as` gives it", behind(value, "", &format!(" as {expected}"))))
            }
            (Type::Int(_), Type::Char) => {
                let text = value.text_before_dot().unwrap_or("c".into());
                let help = format!("each letter has a number, and `{text} as {expected}` gives it: for `'5'` it is 53. To get the 5, write `{text} as {expected} - '0' as {expected}`");
                Some(Fit::new(help, Vec::new()))
            }
            (Type::Char, Type::Int(IntType::U8)) => {
                Some(Fit::new("a `u8` is the number of a letter, and `as char` gives the letter", behind(value, "", " as char")))
            }
            (Type::Bool, _) => self.as_condition(actual, value),
            (_, Type::Optional(inner)) if **inner == *expected || number_behind(inner) == Some(expected) => {
                let help = format!("{} can be `none`, so say what to use then", name_of(value));
                Some(Fit::new(help, around(value, "", &format!(" else {}", nothing(expected)?))))
            }
            _ => None,
        }
    }

    fn number_from_text(&self, expected: &Type, value: &Expr) -> Option<Fit> {
        if let Some(text) = plain_text(value) {
            let is_number = match expected {
                Type::Float(_) => text.contains('.') && text.starts_with(|c: char| c.is_ascii_digit()) && text.parse::<f64>().is_ok(),
                _ => !text.is_empty() && text.len() < 19 && text.bytes().all(|b| b.is_ascii_digit()),
            };
            return is_number.then(|| Fit::new("in quotes it is a text, and a number has none", other_quotes(value, "", "")));
        }
        let read = match expected {
            Type::Int(IntType::I64) => ".parse_int() else 0",
            Type::Float(FloatType::F64) => ".parse_float() else 0.0",
            _ => return None,
        };
        let help = format!("{} can be a text without a number in it, so say what to use then", name_of(value));
        Some(Fit::new(help, behind(value, "", read)))
    }

    /// What to write where a `bool` is needed, such as after `if`.
    pub(super) fn as_condition(&self, ty: &Type, value: &Expr) -> Option<Fit> {
        if !self.env.is_empty() {
            return None;
        }
        Some(match ty.behind_pointers() {
            Type::Int(_) if ty.is_int() => Fit::new("a number is neither `true` nor `false`, so compare it", behind(value, "", " != 0")),
            Type::Float(_) if ty.is_numeric() => {
                Fit::new("a number is neither `true` nor `false`, so compare it", behind(value, "", " != 0.0"))
            }
            Type::Str | Type::StrView | Type::List(_) | Type::Map(..) => {
                Fit::new("ask whether there is something in it", behind(value, "!", ".is_empty()"))
            }
            Type::Optional(inner) if **inner == Type::Bool => {
                let text = value.text_before_dot().unwrap_or("...".to_string());
                let first = format!("{} can be `true`, `false` or `none`", name_of(value));
                let ways = format!("Write `({text} else false)` if `none` counts as `false`, or `{text}.is_some()` to ask whether there is a value");
                Fit::new(format!("{first}. {ways}"), Vec::new())
            }
            Type::Optional(_) => Fit::new("ask whether there is a value", behind(value, "", ".is_some()")),
            _ => return None,
        })
    }

    /// Reports the whole error. `what` names the condition. Functions that call themselves for the parts of a program need
    /// this, so it has the stack for the error, and not they.
    #[cold]
    #[inline(never)]
    pub(super) fn wrong_condition(&mut self, what: &str, ty: &Type, value: &Expr) {
        let found = self.condition_error(what, ty, value);
        self.report(found);
    }

    pub(super) fn condition_error(&self, what: &str, ty: &Type, value: &Expr) -> Diagnostic {
        let found = Diagnostic::error(format!("{what} must be `bool`, found `{ty}`"), value.span).with_code("condition-type");
        match self.as_condition(ty, value) {
            Some(fit) => fit.on(found),
            None => found,
        }
    }

    /// Reports an index of the type `ty`. `what` has the items.
    #[cold]
    #[inline(never)]
    pub(super) fn wrong_index(&mut self, what: &str, ty: &Type, value: &Expr) {
        let found = self.index_error(what, ty, value);
        self.report(found);
    }

    fn index_error(&self, what: &str, ty: &Type, value: &Expr) -> Diagnostic {
        let found = Diagnostic::error(format!("{what} index must be an integer, found `{ty}`"), value.span).with_code("operand-type");
        if matches!(ty, Type::Float(_)) && self.env.is_empty() {
            let help = "an index is a whole number, and `as int` leaves out what is after the point";
            return Fit::new(help, behind(value, "", " as int")).on(found);
        }
        // Such as the `usize?` of `index_of`. An `else 0` would take the first item if there is none.
        if matches!(ty, Type::Optional(inner) if inner.is_int()) {
            let help = format!("{} can be `none`, and then there is no such item. Ask first, with `if let i = ... {{ ... }}`", name_of(value));
            return found.with_help(help);
        }
        match self.to_fit(&Type::Int(IntType::I64), ty, value, Wanted::Here) {
            Some(fit) => fit.on(found),
            None => found,
        }
    }

    /// The error for a calculation with two types that don't go together.
    pub(super) fn cannot_apply(&self, op: BinaryOp, l: (&Type, &Expr), r: (&Type, &Expr), span: Span) -> Diagnostic {
        let message = format!("cannot apply `{}` to `{}` and `{}`", op.as_str(), l.0, r.0);
        let found = Diagnostic::error(message, span).with_code("cannot-apply");
        match self.both_fit(op, l, r) {
            Some(fit) => fit.on(found),
            None => found.with_some_help(how_to_fit(l.0, r.0)),
        }
    }

    /// The error for a comparison of two types that don't go together.
    pub(super) fn cannot_compare(&self, op: BinaryOp, l: (&Type, &Expr), r: (&Type, &Expr), span: Span) -> Diagnostic {
        let message = format!("cannot compare `{}` and `{}` with `{}`", l.0, r.0, op.as_str());
        let found = Diagnostic::error(message, span).with_code("cannot-compare");
        if let Some(help) = letters_or_parts(l.0, l.1, r.0, r.1) {
            return found.with_help(help);
        }
        if let Some(fit) = self.both_fit(op, l, r) {
            return fit.on(found);
        }
        if let Some(help) = how_to_fit(l.0, r.0) {
            return found.with_help(help);
        }
        // Only `==` and `!=` compare what two pointers lead to.
        found.with_some_help(is_equality(op).then(|| how_to_meet(l.0, l.1, op.as_str(), r.0, r.1)).flatten())
    }

    /// What to write for `left op right` with two types that don't go together.
    fn both_fit(&self, op: BinaryOp, l: (&Type, &Expr), r: (&Type, &Expr)) -> Option<Fit> {
        if !self.env.is_empty() {
            return None;
        }
        let ((l_ty, left), (r_ty, right)) = (l, r);
        if l_ty.is_numeric() && r_ty.is_numeric() && l_ty != r_ty {
            let to = larger(l_ty, r_ty)?;
            let (from, value) = if to == l_ty { r } else { l };
            return self.to_fit(to, from, value, Wanted::Here);
        }
        for ((ty, compared), (other, value)) in [(l, r), (r, l)] {
            if let Type::Optional(inner) = other
                && number_behind(inner).unwrap_or(inner) == ty
            {
                if compares(op) && !(is_equality(op) && is_something(compared)) {
                    return Some(Fit::new(compare_what_is_there(value), Vec::new()));
                }
                let help = format!("{} can be `none`, so say what to use then", name_of(value));
                return Some(Fit::new(help, around(value, "(", &format!(" else {})", nothing(ty)?))));
            }
        }
        let is_sum = op == BinaryOp::Add && can_be_shown(l_ty) && can_be_shown(r_ty);
        if is_sum && (l_ty.is_text() || r_ty.is_text()) {
            let help = "a text with values in it starts with an `f`, and each value stands in `{ }`";
            return Some(Fit::new(help, one_text(left, right, self.sum)?));
        }
        if !compares(op) {
            return None;
        }
        // A number in quotes is the most likely slip, so it is tried first.
        for ((ty, _), (text_ty, value)) in [(l, r), (r, l)] {
            if ty.is_numeric() && text_ty.is_text() && plain_text(value).is_some() {
                return self.number_from_text(ty, value);
            }
        }
        for ((ty, _), (other, value)) in [(l, r), (r, l)] {
            if ty.is_text() && other.is_numeric() && is_equality(op) {
                return Some(Fit::new("a text and a number are never the same, so compare it with a text", as_text(value)));
            }
        }
        None
    }

    /// What to write for `text += value`.
    pub(super) fn add_to_text(&self, target: &Expr, ty: &Type, value: &Expr) -> Option<Fit> {
        if !self.env.is_empty() || !can_be_shown(ty) || !is_one_with_dot(target) {
            return None;
        }
        let call = if *ty == Type::Char { "push" } else { "push_str" };
        let (before, after) = match ty {
            Type::Char | Type::StrView => ("", ""),
            Type::Str if is_one(value) => ("&", ""),
            Type::Str => ("&(", ")"),
            _ => ("f\"{", "}\""),
        };
        let between = Span::new(target.span.end, value.span.start);
        let change = vec![(between, format!(".{call}({before}")), (at(value.span.end), format!("{after})"))];
        Some(Fit::new(format!("`{call}` puts something at the end of a text"), change))
    }

    /// The error for `let x = print(1)`. The statement is at `span`.
    pub(super) fn keeps_nothing(&self, value: &Expr, span: Span) -> Diagnostic {
        let found = self.gives_nothing(value);
        // A block would stand there without a reason.
        if !matches!(value.kind, ExprKind::Call { .. }) {
            return found;
        }
        let kept = Span::new(span.start, value.span.start);
        found.with_help("there is nothing to keep, so leave out the `let`").with_change(kept, "")
    }

    /// The error for a function that can get to the end of its `body` without a `return`.
    pub(super) fn missing_return(&self, body: &Block) -> Diagnostic {
        let wanted = match &self.return_type {
            Type::Fallible { ok, .. } => ok,
            ty => ty,
        };
        let (place, what, fit) = self.open_end(body, wanted);
        let result = self.sig.as_ref().map_or(Span::default(), |sig| sig.places.result);
        let found = Diagnostic::error(format!("{} can finish without returning a value", self.this_function()), place)
            .with_code("missing-return")
            .with_label(result, format!("must return `{}`", self.return_type))
            .with_primary_label(what);
        fit.on(found)
    }

    /// The first place where `block` gets to its end, what is missing there, and what to do.
    fn open_end(&self, block: &Block, wanted: &Type) -> (Span, &'static str, Fit) {
        let add = |place: &str| Fit::new(format!("add a `return` with a value of type `{wanted}`{place}"), Vec::new());
        let Some(last) = block.stmts.last() else {
            return (block.span, "nothing is returned here", add(""));
        };
        match &last.kind {
            StmtKind::Expr { expr, .. } => self.open_branch(expr, wanted).unwrap_or_else(|| {
                let ty = self.open_ends.get(&block.span).unwrap_or(&Type::Void);
                let is_it = match (wanted, ty) {
                    (Type::Optional(inner), ty) if **inner == *ty => true,
                    (Type::Str, Type::StrView) => true,
                    (wanted, Type::Int(_)) => {
                        *wanted == *ty || wanted.is_int() && matches!(expr.kind, ExprKind::Literal(Literal::Int { .. }))
                    }
                    (wanted, ty) => wanted == ty,
                };
                match is_it {
                    true => {
                        let help = "a function only gives back a value with `return`, so write it before the value";
                        (expr.span, "this value isn't returned", Fit::new(help, vec![(at(expr.span.start), "return ".to_string())]))
                    }
                    false => (last.span, "nothing is returned after this", add(" after it")),
                }
            }),
            StmtKind::While { cond, .. } if cond.is_true() => {
                (cond.span, "after a `break` in this loop, nothing is returned", add(" after the loop"))
            }
            StmtKind::While { cond, .. } => (cond.span, "when this is `false`, nothing is returned", add(" after the loop")),
            StmtKind::For { iter, .. } => (iter.span, "after the last item, nothing is returned", add(" after the loop")),
            _ => (last.span, "nothing is returned after this", add(" after it")),
        }
    }

    /// The same for an `if` or a `when` at the end of a block. `None` for other expressions.
    fn open_branch(&self, expr: &Expr, wanted: &Type) -> Option<(Span, &'static str, Fit)> {
        let is_open = |block: &&Block| self.open_ends.contains_key(&block.span);
        match &expr.kind {
            ExprKind::If { cond, then_branch, else_branch } => {
                if is_open(&then_branch) {
                    return Some(self.open_end(then_branch, wanted));
                }
                match else_branch.as_deref() {
                    Some(ElseBranch::If(nested)) => self.open_branch(nested, wanted),
                    Some(ElseBranch::Block(block)) => is_open(&block).then(|| self.open_end(block, wanted)),
                    None => {
                        let what = match &cond.kind {
                            ExprKind::Let { .. } => "if this is `none`, nothing is returned",
                            _ => "if this is `false`, nothing is returned",
                        };
                        let help = format!("add a `return` with a value of type `{wanted}` after the `if`");
                        Some((cond.span, what, Fit::new(help, Vec::new())))
                    }
                }
            }
            ExprKind::When { arms, .. } => {
                let open = arms.iter().map(|arm| &arm.body).find(is_open)?;
                Some(self.open_end(open, wanted))
            }
            ExprKind::Block(block) => is_open(&block).then(|| self.open_end(block, wanted)),
            _ => None,
        }
    }

    /// True if `value` is all of what a `let`, a `return` or a statement has, so that an `else` can stand behind it.
    fn stands_alone(&self, value: &Expr) -> bool {
        let stmt = self.remaining_scopes.last().and_then(|scope| scope.remaining.first());
        stmt.is_some_and(|stmt| match &stmt.kind {
            StmtKind::Let { value: whole, .. } | StmtKind::Assign { value: whole, .. } => whole.span == value.span,
            StmtKind::Return(Some(whole)) | StmtKind::Expr { expr: whole, .. } => whole.span == value.span,
            _ => false,
        })
    }

    /// What to write for a `try_recv` or a `recv_timeout` without an `else`, if there is a line that surely fits.
    /// Before 0.7.0, they gave a `T?`, and that line does what the program did then. A `0` never fits: it could have
    /// been sent.
    fn if_nothing_comes(&self, ok: &Type, value: &Expr) -> Option<Fit> {
        let (stmt, after) = self.remaining_scopes.last()?.remaining.split_first()?;
        let whole = |found: &Expr| found.span == value.span;
        // Whether this statement is in the outermost block of a loop, of a closure or of the function.
        let around = self.remaining_scopes.iter().rev().nth(1);
        let is_outermost = around.is_none_or(|scope| scope.loop_depth.is_some());
        let is_result = after.is_empty() && around.is_some_and(|scope| scope.is_closure);
        let in_loop = self.remaining_scopes.iter().rev().find(|scope| scope.loop_depth.is_some());
        let waits = !matches!(self.call_in(value).0, Some(("try_recv", _)));
        // With a value that can be `none` itself, a plain `else` could mean both.
        let otherwise = if matches!(ok, Type::Optional(_)) { "else _" } else { "else" };
        // A loop with `try_recv` often has a pause at the end of its round, and that has to stay.
        let leave = match in_loop {
            Some(scope) if waits && !scope.is_closure => Some((
                "else err { when err { NoSender { break } _ { continue } } }".to_string(),
                "the rest of this round doesn't run, and the loop ends after the last value",
            )),
            None if self.return_type == Type::Void => {
                Some((format!("{otherwise} {{ return }}"), "the rest of the function doesn't run"))
            }
            _ => None,
        };
        let as_optional = Type::Optional(Box::new(ok.clone()));
        let no_matter = "if it doesn't matter whether a value came, say so";
        match &stmt.kind {
            StmtKind::Let { name, value: found, .. } if name.name == "_" && whole(found) => {
                let start = Span::new(stmt.span.start, value.span.start);
                let change = vec![(start, String::new()), (at(value.span.end), " else _ {}".to_string())];
                Some(Fit::new(no_matter, change))
            }
            StmtKind::Expr { expr: found, .. } if whole(found) && is_result => {
                let help = "write `try` before it to give the error to whoever calls this closure";
                Some(Fit::new(format!("{help}, or handle it with `else err {{ ... }}`"), Vec::new()))
            }
            // The last line of an inner block can be its value.
            StmtKind::Expr { expr: found, .. } if whole(found) && (is_outermost || !after.is_empty()) => {
                Some(Fit::new(no_matter, behind_it(value, "else _ {}")))
            }
            StmtKind::Return(Some(found)) if whole(found) && self.return_type == as_optional => {
                let help = "say what happens if no value comes. To give back `none` then, write";
                Some(Fit::new(help, behind_it(value, &format!("{otherwise} {{ return none }}"))))
            }
            StmtKind::Let { value: found, .. } if whole(found) => {
                let (leave, why) = leave?;
                Some(Fit::new(format!("say what happens if no value comes. With this, {why}"), behind_it(value, &leave)))
            }
            StmtKind::Expr { expr: Expr { kind: ExprKind::If { cond, else_branch, .. }, .. }, .. } => {
                let ExprKind::Let { mutable, name, value: found, .. } = &cond.kind else { return None };
                if !whole(found) {
                    return None;
                }
                let start = format!("{} {} =", if *mutable { "let mut" } else { "let" }, name.name);
                // What stands after the `if` or in its `else` would not run any more.
                let is_all = after.is_empty() && else_branch.is_none() && is_outermost;
                let line = leave.filter(|_| is_all).zip(value.text_with(None));
                Some(match line {
                    Some(((leave, _), call)) => {
                        let help = "take the value before the `if`, and leave here if none comes";
                        Fit::new(format!("{help}:\n{start} {call} {leave}"), Vec::new())
                    }
                    None => {
                        let help = "take the value before the `if`, and say there what happens if none comes";
                        Fit::new(format!("{help}: `{start} ... {otherwise} {{ ... }}`"), Vec::new())
                    }
                })
            }
            _ => None,
        }
    }

    /// What to write for a call that gives an `ok` or fails with `err`.
    pub(super) fn if_it_fails(&self, ok: &Type, err: &Type, value: &Expr) -> Option<Fit> {
        if !self.env.is_empty() || self.is_open(ok) || self.is_open(err) {
            return None;
        }
        let is_alone = self.stands_alone(value);
        let name = self.this_function();
        if self.error_type.as_ref() == Some(err) {
            let help = format!("handle it here with `else err {{ ... }}`, or give it to whoever calls {name} {TO_CALLER}");
            return Some(Fit::new(help, if is_alone { around(value, "try ", "") } else { around(value, "(try ", ")") }));
        }
        if self.is_not_received(err) {
            let words = "say behind the call what happens if no value comes, such as `else _ { return }` or `else err { ... }`";
            return self.if_nothing_comes(ok, value).or_else(|| Some(Fit::new(words, Vec::new())));
        }
        let can_declare = self.error_type.is_none() && self.fn_name != "main" && !self.is_test() && !self.in_closure();
        let or = if can_declare { format!(", or add `fails {err}` to {name} and write `try` here") } else { String::new() };
        let block = if can_be_shown(err) { "err { print(err)" } else { "_ {" };
        let is_let = matches!(self.remaining_scopes.last()?.remaining.first()?.kind, StmtKind::Let { .. });
        let after = match nothing(ok) {
            _ if *ok == Type::Void => format!(" else {block} }}"),
            Some(value) => format!(" else {value}"),
            None if is_let && is_alone && self.return_type == Type::Void && !self.in_closure() => {
                format!(" else {block}{} return }}", if can_be_shown(err) { ";" } else { "" })
            }
            None => return None,
        };
        let change = if is_alone { around(value, "", &after) } else { around(value, "(", &format!("{after})")) };
        Some(Fit::new(format!("say what happens if it fails{or}"), change))
    }
}
