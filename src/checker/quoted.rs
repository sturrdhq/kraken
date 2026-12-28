//! A `&str` where a `str` is needed: `User(name: "Ada")`, `return line.trim()`, `names.push(word)`.
//!
//! There, `"Ada"` is `str("Ada")` and `word` is `str(word)`: a text of its own. Where the type isn't known, as in
//! `let x = "Ada"`, and where the text is only read, as in `name == "Ada"`, it stays a `&str`.
//!
//! Where a `&[u8]` is needed, `"GET "` is the bytes of this text: `line.starts_with("GET ")`. Only a text in quotes is, and a
//! variable needs `name.bytes()`.
//!
//! The checker decides that for each text. It writes down the texts in quotes that aren't a `&str` in
//! `Findings::expr_types`, and every other expression whose text is copied in `Findings::text_copies`. The IR reads it
//! there, so the two always agree.

use super::numbers::is_lent;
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
pub(super) struct Values {
    /// The texts in quotes.
    quoted: Vec<Span>,
    pub others: Vec<Span>,
    /// The `? :`, `if` and `when` around them.
    pub branches: Vec<Span>,
    /// Whether one of the others has a `&` in front.
    pub has_lent: bool,
}

impl Values {
    /// Those of one or more values.
    pub(super) fn of<'e>(values: impl IntoIterator<Item = &'e Expr>) -> Self {
        let mut found = Self::default();
        values.into_iter().for_each(|value| found.add(value));
        found
    }

    fn add(&mut self, expr: &Expr) {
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
                    Some(ElseBranch::Block(block)) => self.add_block(block),
                    None => {}
                }
            }
            ExprKind::When { arms, .. } => {
                self.branches.push(expr.span);
                arms.iter().for_each(|arm| self.add_block(&arm.body));
            }
            ExprKind::Block(block) => self.add_block(block),
            _ => {
                self.has_lent |= is_lent(expr);
                self.others.push(expr.span);
            }
        }
    }

    /// A block that ends in `return` has no value.
    fn add_block(&mut self, block: &Block) {
        if let Some(expr) = value_of(block) {
            self.add(expr);
        }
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
/// if one of them is a `str`, they all are, as in `yes ? "a" : (no ? name : "b")`.
pub(super) fn known_so_far<'t>(ty: &'t Type, next: Option<&Expr>) -> Option<&'t Type> {
    Some(ty).filter(|ty| **ty != Type::StrView || !next.is_some_and(is_open))
}

/// The type to expect of a value that is only read.
fn only_read<'t>(expr: &Expr, expected: Option<&'t Type>) -> Option<&'t Type> {
    expected.filter(|_| [Type::StrView, bytes_view()].contains(&quoted_type(expected)) || !is_open(expr))
}

/// Whether a value of the type `ty` points to a text: a `&str`, also behind more pointers, and a `&mut str`.
fn points_to_text(ty: &Type) -> bool {
    match ty {
        Type::StrView => true,
        Type::Ref { .. } => ty.behind_pointers().is_text(),
        _ => false,
    }
}

/// Whether an `actual` becomes a `str` of its own where `wanted` is needed.
pub(super) fn becomes_str(wanted: &Type, actual: &Type) -> bool {
    *wanted.in_sum() == Type::Str && points_to_text(actual)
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

/// Whether `expr` can be a `wanted` if each text in quotes in it becomes a `str` where that needs one.
pub(super) fn quoted_fits(expr: &Expr, wanted: &Type) -> bool {
    match (&expr.kind, wanted.in_sum()) {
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

    /// Makes the text in `info`, the value of `expr`, a `str` of its own if that is `expected`.
    pub(super) fn copy_text_if_needed(&mut self, info: &mut ExprInfo, expected: Option<&Type>, expr: &Expr) {
        if !points_to_text(&info.ty) || is_open(expr) {
            return;
        }
        if expected.is_some_and(|wanted| becomes_str(wanted, &info.ty)) {
            self.findings.text_copies.insert(expr.span);
            *info = ExprInfo { diverges: info.diverges, ..ExprInfo::primitive(Type::Str) };
        } else {
            // It can have been checked with another type before, to find out which version of a function to call.
            self.findings.text_copies.remove(&expr.span);
        }
    }

    /// Makes the values from `before` a `str` if the one after them is a `str`, as in `known ? "none" : name` and
    /// `["none", name]`. `ty` is their type so far. True if they did. The same goes for numbers: see `follow_number`.
    pub(super) fn follow_next(&mut self, ty: &mut Type, next: &Type, before: impl FnOnce() -> Values) -> bool {
        if *ty != Type::StrView || *next.in_sum() != Type::Str {
            return self.follow_number(ty, next, before);
        }
        let Values { quoted, others, branches, .. } = before();
        let places = quoted.into_iter().chain(branches);
        self.findings.expr_types.extend(places.map(|place| (place, Type::Str)));
        self.findings.text_copies.extend(others);
        *ty = Type::Str;
        true
    }

    /// The same for a value: a `str` of its own and a number don't point to anything.
    pub(super) fn follow_as_value(&mut self, info: &mut ExprInfo, next: &Type, before: impl FnOnce() -> Values) {
        if self.follow_next(&mut info.ty, next, before) {
            *info = ExprInfo { diverges: info.diverges, ..ExprInfo::primitive(info.ty.clone()) };
        }
    }
}
