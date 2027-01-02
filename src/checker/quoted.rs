//! A text in quotes where a `str` is needed: `User(name: "Ada")`, `return "none"`, `names.push("Ada")`.
//!
//! There, `"Ada"` is `str("Ada")`: a text of its own. Where the type isn't known, as in `let x = "Ada"`, and where the text
//! is only read, as in `name == "Ada"`, it stays a `&str`.
//!
//! Every other `&str` has to be copied there, and the program says so: `names.push(word.copy())`. Without that, it is a
//! mistake, and the checker goes on as if the copy was there. So it finds all of these mistakes at once.
//!
//! Where a `&[u8]` is needed, `"GET "` is the bytes of this text: `line.starts_with("GET ")`. Only a text in quotes is, and a
//! variable needs `name.bytes()`.
//!
//! The checker decides that for each text. It writes down the texts in quotes that aren't a `&str` in
//! `Findings::expr_types`. The IR reads it there, so the two always agree.

use super::short_json::{is_written_json, wants_json};
use super::written::{Edits, copied, copy_without_sign};
use super::*;

/// The type of a text in quotes where `expected` is needed: a `&str`, unless that has to be a `str`, a `&[u8]`, or a pointer
/// to a `&str` as in `line.split(" ").get(0) else "none"`. The text is in the program, so such a pointer is always good.
fn quoted_type(expected: Option<&Type>) -> Type {
    match expected.map(Type::in_sum) {
        Some(Type::Str) => Type::Str,
        Some(ty) if *ty == bytes_view() => bytes_view(),
        Some(Type::Ref { mutable: false, inner }) if **inner == Type::StrView => Type::make_ref(false, Type::StrView),
        _ => Type::StrView,
    }
}

/// The expressions that can be the value of an expression: `"a"` and `name` for `yes ? "a" : name`.
#[derive(Default)]
pub(super) struct Values<'e> {
    /// The texts in quotes.
    quoted: Vec<Span>,
    pub others: Vec<&'e Expr>,
    /// The `? :`, `if` and `when` around them.
    pub branches: Vec<Span>,
}

impl<'e> Values<'e> {
    /// Those of one or more values.
    pub(super) fn of(values: impl IntoIterator<Item = &'e Expr>) -> Self {
        let mut found = Self::default();
        values.into_iter().for_each(|value| found.add(value));
        found
    }

    fn add(&mut self, expr: &'e Expr) {
        match &expr.kind {
            ExprKind::Literal(Literal::Str(_)) => self.quoted.push(expr.span),
            ExprKind::Ternary { then_expr, else_expr, .. } => {
                self.branches.push(expr.span);
                self.add(then_expr);
                self.add(else_expr);
            }
            ExprKind::If { then_branch, else_branch, .. } => {
                self.branches.push(expr.span);
                self.add_block(then_branch);
                match else_branch.as_deref() {
                    Some(ElseBranch::If(nested)) => self.add(nested),
                    Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => self.add_block(block),
                    None => {}
                }
            }
            ExprKind::When { arms, .. } => {
                self.branches.push(expr.span);
                arms.iter().for_each(|arm| self.add_block(&arm.body));
            }
            ExprKind::Block(block) => self.add_block(block),
            _ => self.others.push(expr),
        }
    }

    /// A block that ends in `return` has no value.
    fn add_block(&mut self, block: &'e Block) {
        if let Some(expr) = value_of(block) {
            self.add(expr);
        }
    }
}

/// Whether the map makes the copy in `m.get_or_insert(word.copy(), 0)` itself.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Late {
    No,
    /// The copy is the whole key.
    Key,
    /// It is in a branch of the key: `yes ? word.copy() : "none"`.
    Branch,
}

/// The `word` in `word.copy()`.
pub(crate) fn copied_by(expr: &Expr) -> Option<&Expr> {
    match &expr.kind {
        ExprKind::Call { callee, args } if args.is_empty() => match &callee.kind {
            ExprKind::Field { object, field } if field.name == "copy" => Some(object),
            _ => None,
        },
        _ => None,
    }
}

/// The last expression of a block, if the block gives its value.
pub(super) fn value_of(block: &Block) -> Option<&Expr> {
    match &block.stmts.last()?.kind {
        StmtKind::Expr { expr, has_semi: false } => Some(expr),
        _ => None,
    }
}

/// Whether the value of `expr` is one of several expressions in it, or a text in quotes. These can be a `&str` or a `str`,
/// whichever is needed.
fn is_open(expr: &Expr) -> bool {
    use ExprKind::*;
    matches!(expr.kind, Literal(self::Literal::Str(_)) | Ternary { .. } | If { .. } | When { .. } | Block(_))
}

/// The type to expect of `next`, after values that are a `ty` so far. For a `&str` that is none if `next` has branches:
/// if one of them is a `str`, they all are, as in `yes ? "a" : (no ? name : "b")`. For a `Json`, a `none` in a branch would
/// become null, although nothing says that a `Json` is needed.
pub(super) fn known_so_far<'t>(ty: &'t Type, next: Option<&Expr>) -> Option<&'t Type> {
    Some(ty).filter(|ty| **ty != Type::StrView && !wants_json(ty) || !next.is_some_and(is_open))
}

/// Whether `next` is formatted text at the end of a block and would be a `&str` because the values so far are a `ty`. It would
/// be gone after the block, so it is a `str` instead, and the others are one too.
pub(super) fn is_gone_after_block(ty: &Type, next: Option<&Expr>) -> bool {
    *ty == Type::StrView && next.is_some_and(|next| matches!(next.kind, ExprKind::Format(_)))
}

/// The type to expect of a value that is only read. In `name == (found else "none")`, `found` says what `"none"` is.
fn only_read<'t>(expr: &Expr, expected: Option<&'t Type>) -> Option<&'t Type> {
    let has_else = matches!(expr.kind, ExprKind::ElseValue { .. } | ExprKind::ElseBlock { .. });
    expected.filter(|_| [Type::StrView, bytes_view()].contains(&quoted_type(expected)) || !is_open(expr) && !has_else)
}

/// Whether a value of the type `ty` points to a text: a `&str`, also behind more pointers, and a `&mut str`.
pub(super) fn points_to_text(ty: &Type) -> bool {
    match ty {
        Type::StrView => true,
        Type::Ref { .. } => ty.behind_pointers().is_text(),
        _ => false,
    }
}

/// Whether an `actual` only needs a copy where `wanted` is needed.
pub(super) fn becomes_str(wanted: &Type, actual: &Type) -> bool {
    *wanted.in_sum() == Type::Str && points_to_text(actual)
}

/// Writes a copy of the text that `expr` points to. `.copy()` gives a `str` there, however many pointers lead to the text.
fn copy_of(expr: &Expr) -> Edits {
    match &expr.kind {
        ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, expr: inner } => copy_without_sign(expr.span, inner),
        _ => copied(expr),
    }
}

/// The mistake of an `actual` where a `wanted` is needed, which has a text of its own.
pub(super) fn needs_copy(wanted: &Type, actual: &Type, expr: &Expr) -> Diagnostic {
    let owner = if wants_json(wanted) { "Json" } else { "str" };
    let is_text = points_to_text(actual.in_sum());
    let (has, to, what) = if is_text { ("a text of its own", "one", "the text") } else { ("values of its own", "one", "the value") };
    let help = if matches!(actual, Type::Optional(_)) { format!("copy {what}, if there is one") } else { format!("copy {what}") };
    let found = Diagnostic::error(format!("type mismatch: expected `{wanted}`, found `{actual}`"), expr.span)
        .with_code("missing-copy")
        .with_note(format!("a `{owner}` has {has}, and a `{actual}` only points to {to}"))
        .with_help(help);
    Diagnostic { change: copy_of(expr), ..found }
}

/// Shows `name.copy()` for the key of a map, which `change` makes out of it.
fn with_copied_key(found: Diagnostic, change: Edits) -> Diagnostic {
    let help = "give the map a copy, which it only makes for a new key";
    Diagnostic { change, ..found.with_code("missing-copy").with_help(help) }
}

/// Whether `expr` is a text in quotes, or a list or map with nothing else in it.
pub(crate) fn has_only_quoted(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::Str(_)) => true,
        ExprKind::List(items) => items.iter().all(has_only_quoted),
        ExprKind::Map(entries) => entries.iter().all(|(k, v)| has_only_quoted(k) && has_only_quoted(v)),
        _ => false,
    }
}

/// Whether every value that `expr` can have is a text in quotes: `"a"`, or `yes ? "a" : "b"`.
pub(super) fn gives_only_quoted(expr: &Expr) -> bool {
    Values::of([expr]).others.is_empty()
}

/// Whether a map with `str` keys only reads `key` in `m.get_or_insert(key, 0)`, and copies its text if it is new. That goes
/// for a text in quotes, and for `word.copy()` where the map can make the copy itself. Any other key is given away.
pub(crate) fn is_key_to_read(key: &Expr, is_late: impl Fn(&Span) -> bool) -> bool {
    Values::of([key]).others.iter().all(|other| copied_by(other).is_some() && is_late(&other.span))
}

/// Each `word.copy()` that can be the value of `expr`. Empty if anything else can be, apart from a text in quotes.
fn only_copies(expr: &Expr) -> Vec<Span> {
    let others = Values::of([expr]).others;
    let are_copies = others.iter().all(|other| copied_by(other).is_some());
    others.iter().filter(|_| are_copies).map(|other| other.span).collect()
}

/// Whether `expr` can be a `wanted` if each text in quotes in it becomes a `str` where that needs one. The same for what is
/// written as a `Json`.
pub(super) fn quoted_fits(expr: &Expr, wanted: &Type) -> bool {
    match (&expr.kind, wanted.in_sum()) {
        (_, ty) if wants_json(ty) => is_written_json(expr),
        (ExprKind::Literal(Literal::Str(_)), ty) => matches!(ty, Type::Str | Type::StrView) || *ty == bytes_view(),
        (ExprKind::List(items), Type::List(item) | Type::Array(item, _)) => items.iter().all(|e| quoted_fits(e, item)),
        (ExprKind::Map(entries), Type::Map(k, v)) => entries.iter().all(|(a, b)| quoted_fits(a, k) && quoted_fits(b, v)),
        _ => false,
    }
}

impl<'a> FnChecker<'a> {
    /// The type of a text in quotes.
    pub(super) fn check_quoted(&mut self, expected: Option<&Type>, span: Span) -> ExprInfo {
        let ty = quoted_type(expected);
        if ty == Type::StrView {
            // It can have been checked with another type before, to find out which version of a function to call.
            self.findings.expr_types.remove(&span);
        } else {
            self.findings.expr_types.insert(span, ty.clone());
        }
        ExprInfo::primitive(ty)
    }

    /// Checks a value that is only read, as on both sides of `name == "Ada"`. `expected` is the type of the other side, so
    /// no text becomes a `str` here because of it.
    pub(super) fn check_read(&mut self, expr: &'a Expr, expected: Option<&Type>) -> ExprInfo {
        self.only_reads = true;
        self.check_expr(expr, only_read(expr, expected))
    }

    /// The same for `expr` in `&expr`.
    pub(super) fn check_read_place(&mut self, expr: &'a Expr, expected: &Type) -> ExprInfo {
        self.check_expr_full(expr, only_read(expr, Some(expected)), true, true)
    }

    /// Reports the text in `info`, the value of `expr`, if a `str` of its own is `expected`, and goes on as if it was one.
    pub(super) fn copy_text_if_needed(&mut self, info: &mut ExprInfo, expected: Option<&Type>, expr: &'a Expr) {
        if !points_to_text(&info.ty) || is_open(expr) {
            return;
        }
        if let Some(wanted) = expected.filter(|wanted| becomes_str(wanted, &info.ty)) {
            self.copy_text(wanted, &info.ty, expr);
            *info = ExprInfo { diverges: info.diverges, ..ExprInfo::primitive(Type::Str) };
        } else {
            // It can have been checked with another type before, to find out which version of a function to call.
            self.findings.text_copies.remove(&expr.span);
        }
    }

    /// The text of `expr` needs a copy. That is fine for `word.copy()`, which is still a pointer if `word` is a `&&str`.
    fn copy_text(&mut self, wanted: &Type, actual: &Type, expr: &'a Expr) {
        if copied_by(expr).is_some() {
            self.findings.text_copies.insert(expr.span);
            return;
        }
        let mut found = needs_copy(wanted, actual, expr);
        // In `names.get(0) else "none"`, only what is found needs the copy: `names.get(0).copy() else "none"`.
        if let ExprKind::ElseValue { expr: before, fallback } = &expr.kind
            && gives_only_quoted(fallback)
            && matches!(self.type_of(before).0, Type::Optional(text) if *text == Type::StrView)
        {
            found.change = copied(before);
        }
        self.report(found);
    }

    /// Checks a call of `get_or_insert` for a map with `str` keys. The key is given away like every other `str`. But the
    /// map can make the copy in `m.get_or_insert(word.copy(), 0)` itself, and only for a new key, if nothing changes the text
    /// of `word` before that: if the call is right without the copy too. `sig` is the one for a key that is only read.
    pub(super) fn check_get_or_insert(
        &mut self,
        sig: &FnSig,
        (object, map): (&'a Expr, ExprInfo),
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let copies = args.first().map_or_else(Vec::new, |key| only_copies(&key.value));
        let known = &self.findings.late_copies;
        // Each one is only tried until it was wrong once. Otherwise, calls inside of calls take twice as long at each level.
        if !copies.is_empty() && copies.iter().all(|copy| known.get(copy) != Some(&Late::No)) {
            let late = if copied_by(&args[0].value).is_some() { Late::Key } else { Late::Branch };
            self.findings.late_copies.extend(copies.iter().map(|copy| (*copy, late)));
            let call = |me: &mut Self| me.check_user_fn_call(sig, Some((object, map.clone())), args, span);
            if let Some(found) = self.unless_wrong(call) {
                return found;
            }
            self.findings.late_copies.extend(copies.iter().map(|copy| (*copy, Late::No)));
            // Without its copy, a `user.name` in a branch was given away.
            for copy in args.iter().take(1).flat_map(|key| Values::of([&key.value]).others) {
                copied_by(copy).map(|text| self.findings.moved_fields.remove(&text.span));
            }
        }
        let mut sig = sig.clone();
        if !args.first().is_some_and(|key| is_key_to_read(&key.value, |copy| self.is_late_copy(copy))) {
            sig.params[1].1 = Type::Str;
        }
        self.check_user_fn_call(&sig, Some((object, map)), args, span)
    }

    /// Gives the value in `info` away as the key of a map. If that is wrong, `name.copy()` is right: until 0.6.0, a map only
    /// read the `name` in `m.get_or_insert(name, 0)`, and copied it.
    pub(super) fn give_key_away(&mut self, info: &ExprInfo, key: &Expr) {
        self.findings.given_keys.extend(Values::of([key]).others.iter().map(|given| (given.span, copied(given))));
        let before = self.diagnostics.len();
        self.consume_value(info, key.span);
        for found in &mut self.diagnostics[before..] {
            *found = with_copied_key(found.clone(), copied(key));
        }
    }

    /// The error for something that is gone since `moved_at`. If that was the key of a map, a copy of the key helps.
    pub(super) fn unless_copied(&self, found: Diagnostic, moved_at: Span) -> Diagnostic {
        match self.findings.given_keys.get(&moved_at) {
            Some(copy) => with_copied_key(found, copy.clone()),
            None => found,
        }
    }

    pub(super) fn is_late_copy(&self, copy: &Span) -> bool {
        self.findings.late_copies.get(copy).is_some_and(|late| *late != Late::No)
    }

    /// `info` is the value of `word` for a `word.copy()` that the map makes itself. In `yes ? own.copy() : view.copy()`, `own`
    /// would be given away without its copy, and so would a `&mut str`. This mistake only tells `check_get_or_insert` so.
    pub(super) fn check_late_copy(&mut self, copy: Span, info: &ExprInfo) {
        if self.findings.late_copies.get(&copy) == Some(&Late::Branch) && !self.registry.is_auto_copy(&info.ty) {
            self.mistake("missing-copy", "this branch needs its own copy", copy);
        }
    }

    /// Makes the values from `before` a `str` if the one after them is a `str`, as in `known ? "none" : name` and
    /// `["none", name]`. `ty` is their type so far. True if they did. The same goes for numbers: see `follow_number`.
    pub(super) fn follow_next(&mut self, ty: &mut Type, next: &Type, before: impl FnOnce() -> Values<'a>) -> bool {
        if *ty != Type::StrView || *next.in_sum() != Type::Str {
            return self.follow_number(ty, next, before);
        }
        let Values { quoted, others, branches, .. } = before();
        let places = quoted.into_iter().chain(branches);
        self.findings.expr_types.extend(places.map(|place| (place, Type::Str)));
        // Formatted text makes a `str` by itself, if one is needed.
        let to_copy = others.into_iter().filter(|other| !matches!(other.kind, ExprKind::Format(_)));
        to_copy.for_each(|other| self.copy_text(&Type::Str, &Type::StrView, other));
        *ty = Type::Str;
        true
    }

    /// The same for a value: a `str` of its own and a number don't point to anything. Where a `&mut int` is `expected`, the
    /// number is what is wrong.
    pub(super) fn follow_as_value(
        &mut self,
        info: &mut ExprInfo,
        next: &Type,
        expected: Option<&Type>,
        before: impl FnOnce() -> Values<'a>,
    ) {
        if expected.is_some() && matches!(info.ty, Type::Ref { mutable: true, .. }) {
            return;
        }
        if self.follow_next(&mut info.ty, next, before) {
            *info = ExprInfo { diverges: info.diverges, ..ExprInfo::primitive(info.ty.clone()) };
        }
    }
}
