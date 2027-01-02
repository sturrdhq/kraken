//! A value where a `Json` is needed: `let answer: Json = ["ok": true, "sizes": [1, 2], "note": none]`.
//!
//! There, `["ok": true]` is an object and `[1, 2]` an array. `none` is null, and a number, a `bool`, a `char` and a text are
//! what `json.stringify` writes for them. Each of them goes into the `Json` like into any other value: it moves, and a text
//! from a variable needs a copy, which the program writes itself.
//!
//! The checker notes these values in `Findings::json`. Then it writes a call of a function in `std/json` around each of them,
//! and checks the function again. So every later step sees a call that somebody could have written, and only `std/json` knows
//! what is inside a `Json`. All mistakes that count are found in that last round.
//!
//! Without a type, `["a": 1]` stays a map, and `none` no value.

use super::defaults::Copies;
use super::generics::Rewrite;
use super::json::JSON;
use super::numbers::{count_pointers, number_behind, with_stars};
use super::stmts::is_assignable;
use super::quoted::{copied_by, gives_only_quoted, needs_copy, points_to_text};
use super::*;

/// The hidden places of these calls in a function have the numbers from here on. They are larger than all others.
pub(super) const FIRST_PLACE: usize = 1 << 21;
/// The variable with the value before an `else`. No other name has this sign.
const FOUND: &str = "#found";

/// True for a part of these calls. Nobody has written it, so no message can name it.
pub(super) fn is_written(span: Span) -> bool {
    span.hidden_number().is_some_and(|n| n >= FIRST_PLACE)
}

/// What a value becomes in a `Json`.
#[derive(Debug, Clone)]
pub(super) enum Part {
    Object,
    Array,
    Null,
    /// The argument of a function.
    Value(Given),
    /// `value.copy()`, with so many pointers to the value. It is read where it is, without a copy in between.
    Copied { stars: usize },
    /// The name of a value in an object, which is no text. It has so many pointers to it.
    Name { stars: usize },
    /// Both sides of `a else b` for themselves, because they have different types. This is what `a` gives. `b` is noted at
    /// its own place. `fails` is true if `a` has an error and not `none`.
    Else { found: Given, fails: bool },
}

/// How a value is given to one of the functions.
#[derive(Debug, Clone)]
pub(super) struct Given {
    function: &'static str,
    /// The type of the parameter, if the number has another one.
    cast: Option<&'static str>,
    /// How many pointers lead to the number.
    stars: usize,
}

/// Whether a value of the type `ty` only points to what it means, also if it can be `none`. Numbers are copied by themselves.
fn only_points(ty: &Type) -> bool {
    match ty {
        Type::Ref { .. } | Type::StrView => number_behind(ty).is_none(),
        Type::Optional(inner) => only_points(inner),
        _ => false,
    }
}

/// True for a `Json` and a `Json?`, but not for a pointer to one.
pub(super) fn wants_json(ty: &Type) -> bool {
    matches!(ty.in_sum(), Type::Enum(name) if name == JSON)
}

/// The type of a written number that is too large for an `int`. A `Json` keeps all of its digits.
pub(super) fn larger_int(value: u128, negated: bool) -> IntType {
    let fits = |ty: &IntType| if negated { ty.fits_negative(value) } else { ty.fits_positive(value) };
    [IntType::I64, IntType::U64, IntType::I128].into_iter().find(fits).unwrap_or(if negated { IntType::I128 } else { IntType::U128 })
}

fn json() -> Type {
    Type::Enum(JSON.to_string())
}

/// Whether `value` is written in a form that can be a `Json`, whatever is inside of it.
pub(super) fn is_written_json(value: &Expr) -> bool {
    matches!(value.kind, ExprKind::List(_) | ExprKind::Map(_) | ExprKind::Literal(_) | ExprKind::Format(_))
}

/// Whether a value of the type `ty` is there where a `Json` is `wanted`, and becomes one.
pub(super) fn is_given(wanted: &Type, ty: &Type) -> bool {
    wants_json(wanted) && !only_points(ty) && Given::any(ty).is_some()
}

impl Given {
    fn to(function: &'static str) -> Self {
        Self { function, cast: None, stars: 0 }
    }

    /// For a value of the type `ty`, which only points to something if it is a number. None if it can't be a `Json`.
    fn any(ty: &Type) -> Option<Self> {
        let is_value = !matches!(ty, Type::Void | Type::Never | Type::Fallible { .. } | Type::Unknown | Type::Error);
        Self::of(ty).or_else(|| is_value.then(|| Self::to("value_of")))
    }

    /// The expression that makes a `Json` of the number, `char` or `bool` at `place`, as text.
    pub(super) fn text(&self, place: &str) -> String {
        match self.cast {
            Some(ty) => format!("{}({place} as {ty})", self.function),
            None => format!("{}({place})", self.function),
        }
    }

    /// For a single number, `bool`, `char` or text of the type `ty`.
    pub(super) fn of(ty: &Type) -> Option<Self> {
        let stars = number_behind(ty).map_or(0, |_| count_pointers(ty));
        let (function, cast) = match number_behind(ty).unwrap_or(ty) {
            Type::Bool => ("bool_of", None),
            Type::Char => ("letter_of", None),
            Type::Str => ("text_of", None),
            Type::Int(IntType::I64) => ("int_of", None),
            Type::Int(IntType::U64) => ("u64_of", None),
            Type::Int(IntType::Usize) => ("u64_of", Some("u64")),
            Type::Int(IntType::I128) => ("i128_of", None),
            Type::Int(IntType::U128) => ("u128_of", None),
            Type::Int(_) => ("int_of", Some("int")),
            Type::Float(FloatType::F64) => ("num_of", None),
            Type::Float(FloatType::F32) => ("num32_of", None),
            _ => return None,
        };
        Some(Self { function, cast, stars })
    }
}

impl<'a> FnChecker<'a> {
    /// Checks `[..]` where a `Json` is needed.
    pub(super) fn check_json_array(&mut self, items: &'a [Expr], span: Span) -> ExprInfo {
        self.check_list_literal(items, Some(&Type::List(Box::new(json()))), span);
        self.is_part(span, Part::Array)
    }

    /// Checks `["name": value]` where a `Json` is needed.
    pub(super) fn check_json_object(&mut self, members: &'a [(Expr, Expr)], span: Span) -> ExprInfo {
        let before = self.diagnostics.len();
        let lock_start = self.held();
        for (name, value) in members {
            let mut text = self.check_expr(name, Some(&Type::Str));
            self.needs_value(&mut text, name);
            if super::json::is_name(self.registry, &text.ty) {
                // The name is a new text, so the value is only read.
                self.findings.json.push((name.span, Part::Name { stars: count_pointers(&text.ty) }));
            } else {
                self.check_value_type(&Type::Str, &mut text, name);
                self.consume_value(&text, name.span);
            }
            self.hold_argument(&text);
            let mut info = self.check_expr(value, Some(&json()));
            self.needs_value(&mut info, value);
            self.check_value_type(&json(), &mut info, value);
            self.consume_value(&info, value.span);
            self.hold_argument(&info);
        }
        self.unlock_to(lock_start);
        let mut is_right = true;
        for found in &mut self.diagnostics[before..] {
            if let Some((name, _)) = members.iter().find(|(name, _)| name.span == found.span)
                && let ExprKind::Ident(text) = &name.kind
                && found.code == Some("unknown-variable")
                && found.help.is_none()
            {
                found.help = Some("the name of a value in an object stands in quotes".to_string());
                found.change = vec![(name.span, format!("\"{text}\""))];
                is_right = false;
            }
        }
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for (name, _) in members {
            let ExprKind::Literal(Literal::Str(text)) = &name.kind else { continue };
            if let Some(first) = seen.insert(text, name.span) {
                let found = Diagnostic::error(format!("this object already has the name \"{text}\""), name.span)
                    .with_code("same-name")
                    .with_label(first, "the first one")
                    .with_help("leave out one of them, or give it another name");
                self.report(found);
                is_right = false;
            }
        }
        // Otherwise it stays as it is, so the next round finds the same mistake.
        if is_right { self.is_part(span, Part::Object) } else { ExprInfo::error() }
    }

    fn is_part(&mut self, span: Span, part: Part) -> ExprInfo {
        self.findings.json.push((span, part));
        ExprInfo::primitive(json())
    }

    /// Makes a `Json` of `info`, the value of `expr`, where a `wanted` is needed. False if the types don't fit.
    pub(super) fn becomes_json(&mut self, wanted: &Type, info: &mut ExprInfo, expr: &'a Expr) -> bool {
        let part = match &expr.kind {
            ExprKind::Literal(Literal::None) => Part::Null,
            // `word.copy()` is still a pointer if `word` is a `&&str`, and a text of its own where that is needed.
            _ if points_to_text(&info.ty) && (gives_text(expr) || copied_by(expr).is_some()) => Part::Value(Given::to("text_of")),
            _ => match self.given(wanted, info, expr) {
                Some(Ok(part)) => part,
                Some(Err(found)) => {
                    self.report(*found);
                    *info = ExprInfo { diverges: info.diverges, ..ExprInfo::primitive(json()) };
                    return true;
                }
                None => return false,
            },
        };
        let diverges = info.diverges;
        *info = ExprInfo { diverges, ..self.is_part(expr.span, part) };
        true
    }

    /// How the value `info` of `expr` is given to `std/json`, or what has to change first. None if it can't be a `Json`.
    fn given(&mut self, wanted: &Type, info: &ExprInfo, expr: &'a Expr) -> Option<Result<Part, Box<Diagnostic>>> {
        if let Some(given) = Given::of(&info.ty) {
            return Some(Ok(Part::Value(given)));
        }
        let given = Given::any(&info.ty)?;
        if matches!(wanted, Type::Optional(_)) && matches!(info.ty, Type::Optional(_)) {
            return Some(Err(Box::new(two_meanings(wanted, &info.ty, expr))));
        }
        if let Some(value) = copied_by(expr).filter(|_| !self.has_field_copy(&info.ty)) {
            let (ty, _) = self.type_of(value);
            return Some(Ok(Part::Copied { stars: count_pointers(&ty) }));
        }
        if only_points(&info.ty) {
            return Some(Err(Box::new(needs_copy(&json(), &info.ty, expr))));
        }
        Some(Ok(Part::Value(given)))
    }

    /// True for a struct with a field `copy`, which could be a function of the program.
    fn has_field_copy(&self, ty: &Type) -> bool {
        let Type::Struct(name) = ty else { return false };
        self.registry.structs.get(name).is_some_and(|def| def.fields.iter().any(|(field, ..)| field == "copy"))
    }

    /// The same for the `value` at the end of one arm of an `if`, a `when` or a `? :`. Each arm is a `Json` for itself.
    pub(super) fn arm_becomes_json(&mut self, expected: Option<&Type>, info: &mut ExprInfo, value: Option<&'a Expr>) {
        if let (Some(wanted), Some(value)) = (expected.filter(|ty| wants_json(ty)), value)
            && !info.diverges
            && info.ty != Type::Void
        {
            self.check_value_type(wanted, info, value);
        }
    }

    /// The type to expect of the `fallback` in `a else fallback`, if that is a `Json` although `a` gives a `found`.
    pub(super) fn json_after_else(&self, expected: Option<&Type>, found: &Type, fallback: Option<&Expr>) -> Option<Type> {
        let is_other = expected.is_some_and(wants_json) && !found.is_error() && !wants_json(found);
        let only_json = |value: &Expr| matches!(value.kind, ExprKind::List(_) | ExprKind::Map(_) | ExprKind::Literal(Literal::None));
        (is_other && fallback.is_some_and(only_json)).then(json)
    }

    /// Makes both sides of `a else b` a `Json`, if one is needed and they have different types. `found` is the value that
    /// `a` gives, and `other` the one of `fallback`.
    pub(super) fn sides_become_json(
        &mut self,
        expected: Option<&Type>,
        (before, found, fails): (&'a Expr, &ExprInfo, bool),
        (fallback, other): (&'a Expr, &mut ExprInfo),
        span: Span,
    ) -> Option<ExprInfo> {
        let wanted = expected.filter(|ty| wants_json(ty) && !found.ty.is_error() && !wants_json(&found.ty))?;
        if is_assignable(self.registry, &found.ty, &other.ty) {
            return None;
        }
        let Some(given) = Given::any(&found.ty).filter(|_| !only_points(&found.ty)) else {
            let wrong = match only_points(&found.ty) {
                true => needs_copy(&json(), &found.ty, before),
                false => self.wrong_type(&json(), found, None, before.span, Wanted::Here),
            };
            self.report(wrong);
            return Some(ExprInfo::error());
        };
        self.check_value_type(wanted, other, fallback);
        Some(self.is_part(span, Part::Else { found: given, fails }))
    }
}

/// The `value` in `value.copy()`.
fn copied_from(kind: ExprKind) -> Result<Expr, ExprKind> {
    match kind {
        ExprKind::Call { callee, args } => match callee.kind {
            ExprKind::Field { object, .. } => Ok(*object),
            kind => Err(ExprKind::Call { callee: Box::new(Expr { kind, span: callee.span }), args }),
        },
        kind => Err(kind),
    }
}

/// Whether `expr` is a text in quotes or formatted text. Both become a `str` where one is needed.
fn gives_text(expr: &Expr) -> bool {
    matches!(expr.kind, ExprKind::Format(_)) || gives_only_quoted(expr)
}

/// The mistake of an optional where a `wanted` is needed, which is a `Json?`.
fn two_meanings(wanted: &Type, actual: &Type, expr: &Expr) -> Diagnostic {
    Diagnostic::error(format!("type mismatch: expected `{wanted}`, found `{actual}`"), expr.span)
        .with_code("two-meanings")
        .with_note("an empty one could mean two things here: no value at all, or a null in the JSON")
        .with_help("for null, put it into a variable that is a `Json` first. For no value, ask with `if let` whether there is one")
}

/// Writes the calls into the function.
pub(super) struct ShortJson<'n> {
    pub(super) parts: HashMap<Span, Part>,
    pub(super) places: Copies<'n>,
}

impl ShortJson<'_> {
    fn expr(&mut self, kind: ExprKind, of: Span) -> Expr {
        Expr { kind, span: self.places.place(of) }
    }

    fn call(&mut self, function: &str, args: Vec<Expr>, of: Span) -> Expr {
        let callee = Box::new(self.expr(ExprKind::Ident(format!("std/json::{function}")), of));
        let args = args.into_iter().map(|value| CallArg { name: None, span: value.span, value }).collect();
        self.expr(ExprKind::Call { callee, args }, of)
    }

    fn give(&mut self, mut value: Expr, given: &Given) -> Expr {
        let of = value.span;
        with_stars(&mut value, given.stars, of);
        if let Some(name) = given.cast {
            let ty = TypeExpr { kind: TypeKind::Named(name.to_string()), span: self.places.place(of) };
            value = self.expr(ExprKind::Cast { expr: Box::new(value), ty }, of);
        }
        self.call(given.function, vec![value], of)
    }

    /// `function(&value)`, with so many pointers to the value before.
    fn read(&mut self, function: &str, mut value: Expr, stars: usize, of: Span) -> Expr {
        let at = value.span;
        with_stars(&mut value, stars, at);
        let pointer = ExprKind::Unary { op: UnaryOp::Ref, expr: Box::new(value) };
        let pointer = self.expr(pointer, at);
        self.call(function, vec![pointer], of)
    }

    /// A block that only has this value.
    fn block(&mut self, value: Expr) -> Block {
        let span = self.places.place(value.span);
        Block { stmts: vec![Stmt { kind: StmtKind::Expr { expr: value, has_semi: false }, span }], span }
    }
}

impl Rewrite for ShortJson<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        let Some(part) = self.parts.remove(&expr.span) else { return };
        let span = expr.span;
        let nothing = Expr { kind: ExprKind::Literal(Literal::None), span };
        let value = std::mem::replace(expr, nothing);
        *expr = match (part, value.kind) {
            (Part::Null, _) => self.call("null_of", Vec::new(), span),
            (Part::Value(given), kind) => self.give(Expr { kind, span }, &given),
            (Part::Copied { stars }, kind) => match copied_from(kind) {
                Ok(value) => self.read("copy_of", value, stars, span),
                Err(kind) => Expr { kind, span },
            },
            (Part::Name { stars }, kind) => self.read("name_of", Expr { kind, span }, stars, span),
            (Part::Array, kind) => self.call("array_of", vec![Expr { kind, span }], span),
            (Part::Object, ExprKind::Map(members)) => {
                let members = members.into_iter().map(|(name, value)| {
                    let of = name.span;
                    self.call("member_of", vec![name, value], of)
                });
                let members = ExprKind::List(members.collect());
                let members = self.expr(members, span);
                self.call("object_of", vec![members], span)
            }
            (Part::Else { found, fails }, ExprKind::ElseValue { expr: before, fallback }) => {
                let other = self.block(*fallback);
                self.either(*before, &found, fails.then(|| "_".to_string()).map(|name| Ident::new(name, span)), other, span)
            }
            (Part::Else { found, fails }, ExprKind::ElseBlock { expr: before, binding, block }) => {
                let name = binding.or_else(|| fails.then(|| Ident::new("_".to_string(), span)));
                self.either(*before, &found, name, block, span)
            }
            (_, kind) => Expr { kind, span },
        };
    }
}

impl ShortJson<'_> {
    /// `if let found = before { found } else { other }`, where `found` becomes a `Json`.
    fn either(&mut self, before: Expr, given: &Given, error: Option<Ident>, other: Block, span: Span) -> Expr {
        let of = before.span;
        let name = Ident::new(FOUND.to_string(), self.places.place(of));
        let found = self.expr(ExprKind::Ident(FOUND.to_string()), of);
        let found = self.give(found, given);
        let then_branch = self.block(found);
        let cond = ExprKind::Let { mutable: false, name, ty: None, value: Box::new(before) };
        let cond = Box::new(self.expr(cond, of));
        let other = match error {
            Some(name) => ElseBranch::Named(name, other),
            None => ElseBranch::Block(other),
        };
        self.expr(ExprKind::If { cond, then_branch, else_branch: Some(Box::new(other)) }, span)
    }
}
