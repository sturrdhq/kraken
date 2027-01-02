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

use std::hash::{DefaultHasher, Hash, Hasher};

use super::defaults::Copies;
use super::generics::{Rewrite, Template, is_known, mentions};
use super::json::{JSON, Way, problem, unknown_types};
use super::limits::EarlyDefault;
use super::numbers::{count_pointers, is_lent, number_behind, with_stars, without_signs};
use super::stmts::is_assignable;
use super::written::{Edits, around, copied, in_front, is_new, with_sign};
use super::quoted::{copied_by, gives_only_quoted, needs_copy, points_to_text, value_of};
use super::*;

/// The hidden places of these calls in a function have the numbers from here on. They are larger than all others.
pub(super) const FIRST_PLACE: usize = 1 << 21;

/// The code of the mistake in `Response.json(status, body)` with a finished text.
/// A text where a function takes a `Json` now.
pub const FINISHED_JSON: &str = "finished-json";

/// The functions of `std/json` that a value in the short form can become.
pub(super) const MAKERS: [&str; 24] = [
    "object_of", "member_of", "array_of", "json_list", "member_list", "json_part", "member_part", "json_values", "member_values",
    "null_of", "no_json", "some_json", "bool_of", "text_of", "letter_of", "int_of", "u64_of", "i128_of", "u128_of", "num_of",
    "num32_of", "value_of", "copy_of", "name_of",
];

/// The variable with the value before an `else`. No other name has this sign.
const FOUND: &str = "#found";
/// The value after `else` in `load() else err { .. }`, if it was needed.
const OTHER: &str = "#other";

/// The list with the values of a large `[..]`.
const ALL: &str = "#all";
/// How many names and values one C function makes. The time that clang needs for a function grows much faster than its
/// length: 800 objects in one function took 174 s, and in parts of 25 only 4 s. The program is as fast either way.
const PART: usize = 200;

/// Where a `none` stands beside a `Json`.
#[derive(Debug, Clone, Copy)]
pub(super) enum Beside<'e> {
    InList,
    /// In `before else none`. `fails` is true if `before` has an error and not `none`.
    AfterElse { before: &'e Expr, fails: bool },
}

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
    /// A `Json` behind so many pointers, in `x == ["ok": true]`.
    Read { stars: usize },
    /// The name of a value in an object, which is no text. It has so many pointers to it.
    Name { stars: usize },
    /// Both sides of `a else b` for themselves, because they have different types. This is what `a` gives. `b` is noted at
    /// its own place.
    Else { found: Box<Part>, way: After },
}

/// Why there is something after the `else` of `a else b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    /// `a` can be `none`.
    None,
    /// `a` can fail.
    Fails,
    /// `a` can fail, and if it doesn't, it can still be `none`, which is null then.
    FailsOrNone,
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

/// True for a `Json`, and for pointers to one and optionals of one.
fn leads_to_json(ty: &Type) -> bool {
    match ty {
        Type::Ref { inner, .. } | Type::Optional(inner) => leads_to_json(inner),
        _ => *ty == json(),
    }
}

/// Whether the value at a place is right as a type, see `is_right_as`.
#[derive(PartialEq, Eq, Hash)]
pub(super) struct Question {
    at: Span,
    expected: Option<Type>,
    has_to_fit: bool,
    /// The types of all variables there, as one number.
    types: u64,
}

/// The type of a written number that is too large for an `int`. A `Json` keeps all of its digits.
pub(super) fn larger_int(value: u128, negated: bool) -> IntType {
    let fits = |ty: &IntType| if negated { ty.fits_negative(value) } else { ty.fits_positive(value) };
    [IntType::I64, IntType::U64, IntType::I128].into_iter().find(fits).unwrap_or(if negated { IntType::I128 } else { IntType::U128 })
}

pub(super) fn json() -> Type {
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
        // The items are there already.
        if matches!(ty, Type::List(item) if **item == json()) {
            return Some(Self::to("array_of"));
        }
        let is_value = !matches!(ty, Type::Void | Type::Never | Type::Fallible { .. } | Type::Unknown | Type::Error);
        Self::of(ty).or_else(|| is_value.then(|| Self::to("value_of")))
    }

    /// True for a number, a `bool` and a `char`, which are copied by themselves.
    fn is_single(&self) -> bool {
        matches!(
            self.function,
            "bool_of" | "letter_of" | "int_of" | "u64_of" | "i128_of" | "u128_of" | "num_of" | "num32_of"
        )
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
        let around = std::mem::replace(&mut self.in_json, true);
        self.check_list_literal(items, Some(&Type::List(Box::new(json()))), span);
        self.in_json = around;
        self.is_part(span, Part::Array)
    }

    /// Checks `["name": value]` where a `Json` is needed.
    pub(super) fn check_json_object(&mut self, members: &'a [(Expr, Expr)], span: Span) -> ExprInfo {
        let before = self.diagnostics.len();
        let lock_start = self.held();
        let around = std::mem::replace(&mut self.in_json, true);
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
        self.in_json = around;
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

    /// Checks the `value` in `x == value`, if it is written there and `x` is a `Json`: then `["ok": true]`, `1` and `none` become
    /// one too. `found` is `x`, and a pointer to a `Json` is read. None for all other values.
    pub(super) fn check_json_beside(&mut self, value: &'a Expr, other: &'a Expr, found: &mut ExprInfo) -> Option<ExprInfo> {
        if !leads_to_json(&found.ty) || !is_written_here(value) || is_written_here(other) || is_lent(other) {
            return None;
        }
        // A `Json?` is compared with `none`, and not with a value, as any other optional. The message says so.
        let is_json = *found.ty.behind_pointers() == json();
        if !is_json && matches!(value.kind, ExprKind::Literal(Literal::None)) {
            return None;
        }
        let mut info = self.check_expr(value, Some(&json()));
        self.needs_value(&mut info, value);
        self.check_value_type(&json(), &mut info, value);
        if is_json && matches!(found.ty, Type::Ref { .. }) {
            self.findings.json.push((other.span, Part::Read { stars: count_pointers(&found.ty) }));
            *found = ExprInfo { diverges: found.diverges, ..ExprInfo::primitive(json()) };
        }
        Some(info)
    }

    /// Whether `right` is a `Json` in `left == right`, and `left` is written there. Then `right` says what `left` is.
    pub(super) fn is_json_on_the_right(&mut self, left: &'a Expr, right: &'a Expr) -> bool {
        is_written_here(left)
            && !is_written_here(right)
            && self.registry.enums.contains_key(JSON)
            && leads_to_json(&self.type_of(right).0)
    }

    /// The type parameters in the result of a function that are a `Json` if only a closure would say what they are. This is
    /// the `U` in `fn map[U](&self, f: &fn(&T) -> U) -> [U]` where a `Json` is `expected`. So each `[..]` is an object in
    /// `users.map(|u| ["id": u.id, "name": u.name.copy()])`, and not a map whose values all have one type.
    pub(super) fn results_that_become_json(&self, of: Template, expected: Option<&Type>) -> Vec<String> {
        let (Some(result), Some(_)) = (&of.decl.return_type, expected.filter(|ty| wants_json(ty))) else {
            return Vec::new();
        };
        let params = of.decl.type_params.iter().enumerate().filter(|(_, param)| mentions(result, &|name| name == param.name));
        params.filter(|(i, _)| self.can_be_json(of, *i)).map(|(_, param)| param.name.clone()).collect()
    }

    /// Whether a `Json` has all traits that the function needs for its type parameter `i`.
    fn can_be_json(&self, of: Template, i: usize) -> bool {
        let param = of.owner_params.len() + i;
        EarlyDefault { template: of.decl.key(), param, ty: json(), at: Span::default() }.unmet_limit(self.registry).is_none()
    }

    /// What a closure gives that has to give a `written`, if that makes a `Json` of an open type parameter.
    pub(super) fn gives_json(&self, written: &TypeExpr, found: &HashMap<String, Type>) -> Option<Type> {
        let open = self.json_results.iter().find(|name| !found.contains_key(*name) && mentions(written, &|other| other == *name))?;
        let found = HashMap::from([(open.clone(), json())]);
        self.filled_in_call(written, std::slice::from_ref(open), &found)
    }

    /// In `json.stringify(&["b": 1, "a": "x"])`, `T` is the `Json` from `[T = Json]`, because the argument is written there. So the
    /// names keep their order, and the values can have different types. Everything that only works as a map or a list stays
    /// one: `["user": &user]`.
    pub(super) fn written_here_is_json(
        &mut self,
        of: Template,
        found: &mut HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
    ) {
        for (i, default) in &of.decl.type_defaults {
            let param = &of.decl.type_params[*i].name;
            let is_param = |written: &TypeExpr| matches!(&behind_signs(written).kind, TypeKind::Named(name) if name == param);
            let arg = args.iter().find(|(written, arg)| is_param(written) && is_list_or_map(without_signs(arg)));
            let Some(&(written, arg)) = arg.filter(|_| !found.contains_key(param)) else { continue };
            if self.written_types(std::slice::from_ref(default)).is_none_or(|types| types != [json()]) {
                continue;
            }
            let Some(wanted) = self.filled_in_call(written, std::slice::from_ref(param), &HashMap::from([(param.clone(), json())])) else {
                continue;
            };
            // A list is the same text either way, and is faster without a `Json` in between.
            let is_json = match has_names(arg) {
                true => self.is_right_as(arg, Some(&wanted), true) || !self.is_right_as(arg, None, false),
                false => !self.is_right_as(arg, None, false),
            };
            if is_json {
                found.insert(param.clone(), json());
            }
        }
    }

    /// Adds to the mistakes after `reported` that the values in `let name = ["a": 1, "b": "c"]` can have different types if the
    /// variable is a `Json`.
    pub(super) fn could_be_json(&mut self, name: &Ident, value: &'a Expr, reported: usize) {
        let is_mixed = |found: &Diagnostic| found.code == Some("type-mismatch") && found.help.is_none() && found.notes.is_empty();
        if !has_names(value) || !self.diagnostics[reported..].iter().any(is_mixed) {
            return;
        }
        let is_loaded = self.registry.enums.contains_key(JSON);
        if is_loaded && !self.is_right_as(value, Some(&json()), true) {
            return;
        }
        let help = match is_loaded {
            true => "the values of a map all have one type. In JSON they don't have to, so say that this is a `Json`",
            false => "the values of a map all have one type. In JSON they don't have to, so say that this is a `Json`, which comes from `import { Json } from \"std/json\"`",
        };
        if let Some(found) = self.diagnostics[reported..].iter_mut().find(|found| is_mixed(found)) {
            found.help = Some(help.to_string());
            found.change = vec![(Span::new(name.span.end, name.span.end), ": Json".to_string())];
        }
    }

    /// Whether `value` has no mistake where the type `expected` is known, and if `has_to_fit`, whether it has this type.
    pub(super) fn is_right_as(&mut self, value: &'a Expr, expected: Option<&Type>, has_to_fit: bool) -> bool {
        // In `json.stringify(&["a": json.stringify(&["b": 1])])`, each call asks again for all that are inside of it. Only other
        // types of the variables, such as `x` in a `|x|` around it, could give another answer.
        let question = expected.is_none_or(leads_to_json).then(|| {
            let mut types = DefaultHasher::new();
            self.vars.iter().for_each(|var| var.ty.hash(&mut types));
            Question { at: value.span, expected: expected.cloned(), has_to_fit, types: types.finish() }
        });
        if let Some(known) = question.as_ref().and_then(|question| self.tried.get(question)) {
            return *known;
        }
        // What was found for the closures inside of it can be another type the next time.
        let probed = self.probed.clone();
        let (is_right, _) = self.try_out(|me| {
            let before = me.diagnostics.len();
            let mut info = me.check_expr(value, expected);
            if let Some(wanted) = expected.filter(|_| has_to_fit) {
                me.check_value_type(wanted, &mut info, value);
            }
            me.diagnostics.len() == before && is_known(&info.ty)
        });
        self.probed = probed;
        if let Some(question) = question {
            self.tried.insert(question, is_right);
        }
        is_right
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
        if matches!(part, Part::Value(_)) && info.place.is_some() && !self.registry.is_auto_copy(&info.ty) {
            self.findings.gone.push(expr.span);
        }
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
        if unknown_types(self.registry, &info.ty, Way::Write).is_empty()
            && let Some(problem) = problem(self.registry, &info.ty, Way::Write, self.limits)
        {
            return Some(Err(Box::new(problem.error(expr.span))));
        }
        Some(Ok(Part::Value(given)))
    }

    /// Whether only the `&` is missing in `show(["a": 1, "b": "c"])`, for a parameter that is a `&Json`. So nothing has to be said
    /// about the values, which would be wrong in a map.
    pub(super) fn json_without_sign(&mut self, param: &Type, value: &'a Expr) -> bool {
        matches!(param, Type::Ref { mutable: false, inner } if **inner == json())
            && is_list_or_map(value)
            && !self.is_right_as(value, None, false)
            && self.is_right_as(value, Some(&json()), true)
    }

    /// The type of an argument with branches if it is a text for a function that took finished JSON until now, such as
    /// `yes ? "[1]" : "[]"`. Each branch would become a `Json` for itself.
    pub(super) fn finished_branches(&mut self, sig: &FnSig, param: &Type, value: &'a Expr) -> Option<ExprInfo> {
        if !self.registry.text_goes_to.contains_key(&sig.places.name.start) || !wants_json(param) || !has_branches(value) {
            return None;
        }
        let ty = [Type::StrView, Type::Str].into_iter().find(|ty| self.is_right_as(value, Some(ty), true))?;
        Some(self.check_expr(value, Some(&ty)))
    }

    /// Refuses a text for a function that took finished JSON until now, and takes a `Json` since then. See `names::goes_to`.
    pub(super) fn refuse_finished_text(&mut self, sig: &FnSig, param: &Type, info: &mut ExprInfo, value: &Expr) {
        let Some(other) = self.registry.text_goes_to.get(&sig.places.name.start) else { return };
        if !wants_json(param) || !info.ty.behind_pointers().is_text() {
            return;
        }
        let name = sig.name.rsplit("::").next().unwrap_or(&sig.name);
        let owner = name.rsplit_once('.').map_or(String::new(), |(owner, _)| format!("{owner}."));
        let message = format!("this text would become one JSON text, in quotes, because `{name}` takes a `Json`");
        let found = Diagnostic::error(message, value.span)
            .with_code(FINISHED_JSON)
            .with_help(format!("for a text that is JSON already, use `{owner}{other}`"));
        let change = if info.ty == Type::Str && !gives_text(value) { in_front(value, "&") } else { Edits::new() };
        self.report(Diagnostic { change, ..found });
        *info = ExprInfo { diverges: info.diverges, ..ExprInfo::error() };
    }

    /// Writes the other function at the `name` of the call too, if that mistake is among the ones after `reported`.
    pub(super) fn name_for_finished_text(&mut self, sig: &FnSig, name: Span, reported: usize) {
        let Some(other) = self.registry.text_goes_to.get(&sig.places.name.start) else { return };
        for found in self.diagnostics[reported..].iter_mut().filter(|found| found.code == Some(FINISHED_JSON)) {
            found.change.insert(0, (name, other.clone()));
        }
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

    /// The type to expect of the `fallback` in `a else fallback`, if it can be a `Json`. `a` gives a `found`.
    pub(super) fn json_after_else(&self, expected: Option<&Type>, found: &Type, fallback: Option<&Expr>) -> Option<Type> {
        if *found == json() {
            // Without a type that says `Json`, a `none` in the fallback stays one, so that `none_beside_json` finds it.
            let wanted = if expected == Some(found) { json() } else { Type::Optional(Box::new(json())) };
            return Some(wanted);
        }
        // Two texts stay one value. Anything else is a `Json` for itself, as in an `if`.
        let is_text = |value: &Expr| matches!(value.kind, ExprKind::Literal(Literal::Str(_)) | ExprKind::Format(_));
        let are_texts = found.is_text() && fallback.is_some_and(is_text);
        expected.filter(|ty| wants_json(ty) && !found.is_error() && !are_texts && fallback.is_some()).cloned()
    }

    /// Refuses a `value` that can be `none` beside a `Json`, where no type says what is needed: `[data, none]`. It can be null
    /// or no value. `so_far` is the type of the values before it.
    pub(super) fn none_beside_json(&mut self, so_far: &Type, info: &mut ExprInfo, value: &Expr, beside: Beside) -> bool {
        if *so_far != json() || !matches!(info.ty, Type::Optional(_)) {
            return false;
        }
        let is_alone = matches!(value.kind, ExprKind::Literal(Literal::None));
        let what = if is_alone { "this `none`" } else { "a `none` from here" };
        let for_null = "for null, put the value into a variable that is a `Json` first. For no value,";
        let help = match beside {
            Beside::InList => "say with a type what these are: with `Json` it is null, and with `Json?` no value".to_string(),
            Beside::AfterElse { fails: false, .. } if is_alone => format!("{for_null} leave out the `else`"),
            Beside::AfterElse { before, .. } => match before.text_with(None).filter(|_| is_alone) {
                Some(before) => format!("{for_null} write `if let value = {before} {{ value }} else _ {{ none }}`"),
                None => format!("{for_null} use an `if let`"),
            },
        };
        let found = Diagnostic::error(format!("{what} could mean two things"), value.span)
            .with_code("two-meanings")
            .with_note("no value at all, or a null in the JSON")
            .with_help(help);
        self.report(found);
        *info = ExprInfo { diverges: info.diverges, ..ExprInfo::error() };
        true
    }

    /// Makes both sides of `a else b` a `Json`, if one is needed and they have different types. `found` is the value that
    /// `a` gives, and `other` the one of `fallback`, which is `in_block` in `a else err { b }`.
    pub(super) fn sides_become_json(
        &mut self,
        expected: Option<&Type>,
        (before, found, fails): (&'a Expr, &ExprInfo, bool),
        (fallback, other, in_block): (&'a Expr, &mut ExprInfo, bool),
        span: Span,
    ) -> Option<ExprInfo> {
        let wanted = expected.filter(|ty| wants_json(ty) && !found.ty.is_error() && !wants_json(&found.ty))?;
        // `.copy()` of what is a pointer itself still gives a pointer, but the program says that it wants a copy.
        let is_copied = only_points(&found.ty) && copied_by(before).is_some();
        if !is_copied && is_assignable(self.registry, &found.ty, &other.ty) {
            return None;
        }
        let given = Given::any(&found.ty).filter(|_| !only_points(&found.ty)).map(Part::Value);
        let given = given.or_else(|| is_copied.then(|| Part::Copied { stars: count_pointers(&found.ty) }));
        let Some(given) = given else {
            let wrong = match only_points(&found.ty) {
                true if fails => copy_before_else(&found.ty, before, Some(fallback).filter(|_| !in_block)),
                true => needs_copy(&json(), &found.ty, before),
                false => self.wrong_type(&json(), found, Some(before), before.span, Wanted::Here),
            };
            self.report(wrong);
            return Some(ExprInfo::error());
        };
        self.check_value_type(wanted, other, fallback);
        let way = match &found.ty {
            _ if !fails => After::None,
            Type::Optional(_) => After::FailsOrNone,
            _ => After::Fails,
        };
        Some(self.is_part(span, Part::Else { found: Box::new(given), way }))
    }
}

/// Whether the number in a call says what its `result` is, and not the `Json` that is `expected` there. In
/// `fold(&prices, 0, |sum, price| sum + price)`, the function calculates with it, so only the end becomes a `Json`.
pub(super) fn calculates_with_number(result: &TypeExpr, expected: &Type, args: &[(&TypeExpr, &Expr)]) -> bool {
    let TypeKind::Named(param) = &result.kind else { return false };
    let is_param = |written: &TypeExpr| matches!(&written.kind, TypeKind::Named(name) if name == param);
    let takes_param = |written: &TypeExpr| {
        matches!(&behind_signs(written).kind, TypeKind::Fn(f) if f.params.iter().any(|p| is_param(behind_signs(&p.ty))))
    };
    wants_json(expected)
        && args.iter().any(|(written, arg)| is_param(written) && takes_other_type(arg))
        && args.iter().any(|(written, _)| takes_param(written))
}

/// Whether `value` is written out at its place, as in `x == ["ok": true]`.
fn is_written_here(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Unary { op: UnaryOp::Neg, expr } => is_written_here(expr),
        _ => is_written_json(value),
    }
}

fn is_list_or_map(value: &Expr) -> bool {
    matches!(value.kind, ExprKind::List(_) | ExprKind::Map(_))
}

/// `T` for `&T`.
fn behind_signs(written: &TypeExpr) -> &TypeExpr {
    match &written.kind {
        TypeKind::Ref { inner, .. } => behind_signs(inner),
        _ => written,
    }
}

/// Whether there is a map in the `[..]` of `value`. As a `Json`, its names keep their order.
fn has_names(value: &Expr) -> bool {
    match &without_signs(value).kind {
        ExprKind::Map(_) => true,
        ExprKind::List(items) => items.iter().any(has_names),
        _ => false,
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

/// About how many names and values the code of `value` makes. The calls are there already.
fn count_values(value: &Expr) -> usize {
    match &value.kind {
        ExprKind::Call { args, .. } => args.iter().map(|arg| count_values(&arg.value)).sum::<usize>().max(1),
        ExprKind::List(items) => items.iter().map(count_values).sum(),
        ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => count_values(expr),
        ExprKind::Literal(_) | ExprKind::Ident(_) => 1,
        // Each statement is one call for a part.
        ExprKind::Block(block) => block.stmts.len(),
        _ => 4,
    }
}

/// Whether one of these `places` is in `span`. In something that nobody has written there, it isn't known.
fn is_around(span: Span, places: &[Span]) -> bool {
    span.hidden_number().is_some() || places.iter().any(|place| place.start < span.end && span.start < place.end)
}


/// Whether `expr` is a text in quotes or formatted text. Both become a `str` where one is needed.
/// True for an `if`, a `when` and a `? :`, also at the end of a block and after an `else`.
fn has_branches(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::If { .. } | ExprKind::When { .. } | ExprKind::Ternary { .. } => true,
        ExprKind::ElseValue { fallback, .. } => has_branches(fallback),
        ExprKind::Block(block) | ExprKind::ElseBlock { block, .. } => value_of(block).is_some_and(has_branches),
        _ => false,
    }
}

fn gives_text(expr: &Expr) -> bool {
    matches!(expr.kind, ExprKind::Format(_)) || gives_only_quoted(expr)
}

/// What to do about `data == n`, where only one side is a `Json`. None if the other one can't become one.
pub(super) fn compared_with_json(l: (&Type, &Expr), r: (&Type, &Expr)) -> Option<String> {
    let (ty, value) = match (*l.0.behind_pointers() == json(), *r.0.behind_pointers() == json()) {
        (true, false) => r,
        (false, true) => l,
        _ => return None,
    };
    if matches!(ty, Type::Optional(_)) {
        return None;
    }
    let text = value.text_before_dot().filter(|text| text.len() < 30)?;
    let copy = if Given::any(ty.behind_pointers())?.is_single() || is_new(value) { "" } else { ".copy()" };
    Some(format!("a `Json` is only compared with another one, so make one of `{text}` first: `let wanted: Json = {text}{copy}`"))
}

/// How a copy of `value`, which is an `actual`, becomes a `Json` that an `expected` can point to. None if it is something else.
pub(super) fn pointer_to_copy(expected: &Type, actual: &Type, value: &Expr) -> Option<Edits> {
    let Type::Ref { mutable: false, inner } = expected else { return None };
    let can_be_one = wants_json(inner) && !wants_json(actual.behind_pointers()) && Given::any(actual.behind_pointers()).is_some();
    can_be_one.then(|| match &value.kind {
        _ if is_new(value) => in_front(value, "&"),
        ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, expr: inner } => with_sign_and_copy(value.span, inner),
        _ => around(value, "&", ".copy()"),
    })
}

/// `&x.copy()` for the `&x` or `&mut x` at `span`.
fn with_sign_and_copy(span: Span, inner: &Expr) -> Edits {
    let mut change = with_sign(span, inner, "&");
    change.extend(copied(inner));
    change
}

/// The mistake of a pointer in `load(1) else none`, where a `Json` is needed and `load` can fail: `load(1).copy()` would leave
/// the error. `alone` is the value after the `else` if it isn't in a block.
fn copy_before_else(actual: &Type, before: &Expr, alone: Option<&Expr>) -> Diagnostic {
    let found = needs_copy(&json(), actual, before);
    if matches!(actual, Type::Optional(_)) {
        let help = "handle the error first, with `let found = ... else err { ... }`. Then copy what was found: `found.copy()`";
        return Diagnostic { change: Edits::new(), ..found.with_help(help) };
    }
    let mut change = around(before, "if let value = ", " { value.copy() }");
    change.extend(alone.into_iter().flat_map(|value| around(value, "_ { ", " }")));
    Diagnostic { change, ..found }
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
    /// See `Findings`.
    pub(super) gone: &'n [Span],
    pub(super) closing: &'n [Span],
    /// The type of every function value that is called, among others.
    pub(super) values: &'n HashMap<Span, Type>,
}

impl ShortJson<'_> {
    /// Whether `value` can stand in a closure: nothing in it takes a variable away or leaves the function.
    fn is_closed(&self, value: &Expr) -> bool {
        let is_closed = |value: &Expr| self.is_closed(value);
        // What the compiler has written around a value has no place in the program.
        if !is_written(value.span) {
            return !is_around(value.span, self.gone) && self.stays_inside(value);
        }
        match &value.kind {
            ExprKind::Call { args, .. } => args.iter().all(|arg| is_closed(&arg.value)),
            ExprKind::List(items) => items.iter().all(is_closed),
            ExprKind::Block(block) => block.stmts.iter().all(|stmt| match &stmt.kind {
                StmtKind::Let { value, .. } | StmtKind::Expr { expr: value, .. } => is_closed(value),
                _ => false,
            }),
            ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => is_closed(expr),
            ExprKind::Literal(_) | ExprKind::Ident(_) | ExprKind::Closure(_) => true,
            _ => false,
        }
    }

    /// Whether nothing in `value` can leave the function.
    fn stays_inside(&self, value: &Expr) -> bool {
        let inside = |value: &Expr| self.stays_inside(value);
        match &value.kind {
            ExprKind::Literal(_) | ExprKind::Ident(_) | ExprKind::Closure(_) => true,
            ExprKind::Format(parts) => parts.iter().all(|part| match part {
                FormatPart::Text(_) => true,
                FormatPart::Value { expr, .. } => inside(expr),
            }),
            ExprKind::List(items) => items.iter().all(inside),
            ExprKind::Map(entries) => entries.iter().all(|(name, value)| inside(name) && inside(value)),
            ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => inside(expr),
            ExprKind::Binary { left, right, .. } => inside(left) && inside(right),
            ExprKind::Ternary { cond, then_expr, else_expr } => inside(cond) && inside(then_expr) && inside(else_expr),
            ExprKind::Field { object, .. } | ExprKind::TypeArgs { object, .. } => inside(object),
            ExprKind::Index { object, index } => inside(object) && inside(index),
            // A function value in a variable can be one that no closure may keep.
            ExprKind::Call { callee, args } => {
                !self.values.contains_key(&callee.span) && inside(callee) && args.iter().all(|arg| inside(&arg.value))
            }
            _ => false,
        }
    }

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

    /// The list of these values. A long one is filled in parts, each in a closure and so in a C function of its own. The
    /// functions for that start with `kind`.
    fn in_parts(&mut self, mut values: Vec<Expr>, kind: &str, span: Span) -> Expr {
        let mut ends = Vec::new();
        let mut size = 0;
        for (i, value) in values.iter().enumerate() {
            size += count_values(value);
            if size >= PART || i + 1 == values.len() {
                ends.push((i + 1, size));
                size = 0;
            }
        }
        // The last one can be small, and then the one before takes it.
        if let [.., before, (end, last)] = &mut ends[..]
            && *last < PART / 2
        {
            before.0 = *end;
            ends.pop();
        }
        // Each part is a statement, and what closes itself would close at the end of it, and not after the whole value.
        if ends.len() < 2 || is_around(span, self.closing) {
            return self.expr(ExprKind::List(values), span);
        }
        let count = Literal::Int { value: values.len() as u128, suffix: None };
        let count = self.expr(ExprKind::Literal(count), span);
        let value = self.call(&format!("{kind}_list"), vec![count], span);
        let mut stmts = vec![self.let_(true, ALL, value, span)];
        let mut from = 0;
        for (end, _) in ends {
            let part: Vec<Expr> = values.drain(..end - from).collect();
            from = end;
            let of = part[0].span;
            let is_closed = part.iter().all(|value| self.is_closed(value));
            let list = self.expr(ExprKind::List(part), of);
            let (end, part) = match is_closed {
                true => {
                    let closure = Closure { params: Vec::new(), body: self.block(list), is_block: false, taken: Vec::new() };
                    ("part", self.expr(ExprKind::Closure(Box::new(closure)), of))
                }
                false => ("values", list),
            };
            let all = self.expr(ExprKind::Ident(ALL.to_string()), of);
            let all = self.expr(ExprKind::Unary { op: UnaryOp::RefMut, expr: Box::new(all) }, of);
            let call = self.call(&format!("{kind}_{end}"), vec![all, part], of);
            stmts.push(self.stmt(StmtKind::Expr { expr: call, has_semi: true }, of));
        }
        let all = self.expr(ExprKind::Ident(ALL.to_string()), span);
        stmts.push(self.stmt(StmtKind::Expr { expr: all, has_semi: false }, span));
        let block = Block { stmts, span: self.places.place(span) };
        self.expr(ExprKind::Block(block), span)
    }

    fn stmt(&mut self, kind: StmtKind, of: Span) -> Stmt {
        Stmt { kind, span: self.places.place(of) }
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
            (Part::Read { stars }, kind) => {
                let mut value = Expr { kind, span };
                with_stars(&mut value, stars, span);
                value
            }
            (Part::Array, ExprKind::List(items)) => {
                let items = self.in_parts(items, "json", span);
                self.call("array_of", vec![items], span)
            }
            (Part::Object, ExprKind::Map(members)) => {
                let members = members.into_iter().map(|(name, value)| {
                    let of = name.span;
                    self.call("member_of", vec![name, value], of)
                });
                let members = members.collect();
                let members = self.in_parts(members, "member", span);
                self.call("object_of", vec![members], span)
            }
            (Part::Else { found, way }, ExprKind::ElseValue { expr: before, fallback }) => {
                let other = self.block(*fallback);
                self.either(*before, &found, (way, None), other, span)
            }
            (Part::Else { found, way }, ExprKind::ElseBlock { expr: before, binding, block }) => {
                self.either(*before, &found, (way, binding), block, span)
            }
            (_, kind) => Expr { kind, span },
        };
    }
}

impl ShortJson<'_> {
    /// `if let found = before { found } else { other }`, where `found` becomes a `Json`.
    fn either(&mut self, before: Expr, given: &Part, (way, error): (After, Option<Ident>), other: Block, span: Span) -> Expr {
        let of = before.span;
        let found = self.expr(ExprKind::Ident(FOUND.to_string()), of);
        let found = match given {
            Part::Copied { stars } => self.read("copy_of", found, *stars, of),
            Part::Value(given) => self.give(found, given),
            _ => found,
        };
        let error = error.or_else(|| (way != After::None).then(|| Ident::new("_".to_string(), span)));
        let other = match error {
            Some(name) if way == After::FailsOrNone => return self.first_the_error(before, found, (name, other), span),
            Some(name) => ElseBranch::Named(name, other),
            None => ElseBranch::Block(other),
        };
        self.if_let(FOUND, before, found, other, span)
    }

    /// The same where `before` can still be `none` if it doesn't fail, which an `if let` can't ask at once:
    /// ```text
    /// {
    ///     let mut other = no_json()
    ///     let found = before else error {
    ///         other = some_json(..)
    ///         none
    ///     }
    ///     if let found = other { found } else { found }
    /// }
    /// ```
    fn first_the_error(&mut self, before: Expr, found: Expr, (error, mut block): (Ident, Block), span: Span) -> Expr {
        let of = before.span;
        if let Some(Stmt { kind: StmtKind::Expr { expr, has_semi }, .. }) = block.stmts.last_mut() {
            let at = expr.span;
            let nothing = Expr { kind: ExprKind::Literal(Literal::None), span: at };
            let value = std::mem::replace(expr, nothing);
            *has_semi = false;
            let value = self.call("some_json", vec![value], at);
            let target = self.expr(ExprKind::Ident(OTHER.to_string()), at);
            let kept = self.stmt(StmtKind::Assign { target, op: AssignOp::Assign, value }, at);
            block.stmts.insert(block.stmts.len() - 1, kept);
        }
        let none = self.call("no_json", Vec::new(), of);
        let before = self.expr(ExprKind::ElseBlock { expr: Box::new(before), binding: Some(error), block }, of);
        let stmts = vec![self.let_(true, OTHER, none, of), self.let_(false, FOUND, before, of)];
        let other = self.expr(ExprKind::Ident(OTHER.to_string()), of);
        let inside = self.expr(ExprKind::Ident(OTHER.to_string()), of);
        let found = ElseBranch::Block(self.block(found));
        let value = self.if_let(OTHER, other, inside, found, span);
        let last = self.stmt(StmtKind::Expr { expr: value, has_semi: false }, span);
        let block = Block { stmts: stmts.into_iter().chain([last]).collect(), span: self.places.place(span) };
        self.expr(ExprKind::Block(block), span)
    }

    fn if_let(&mut self, name: &str, value: Expr, then: Expr, other: ElseBranch, span: Span) -> Expr {
        let of = value.span;
        let name = Ident::new(name.to_string(), self.places.place(of));
        let then_branch = self.block(then);
        let cond = ExprKind::Let { mutable: false, name, ty: None, value: Box::new(value) };
        let cond = Box::new(self.expr(cond, of));
        self.expr(ExprKind::If { cond, then_branch, else_branch: Some(Box::new(other)) }, span)
    }

    fn let_(&mut self, mutable: bool, name: &str, value: Expr, of: Span) -> Stmt {
        let name = Ident::new(name.to_string(), self.places.place(of));
        self.stmt(StmtKind::Let { mutable, name, ty: None, value }, of)
    }
}
