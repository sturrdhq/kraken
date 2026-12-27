//! A text in quotes as a `str`: `User(name: "Ada")`, `return "none"`, `names.push("Ada")`.
//!
//! `"Ada"` is a `&str` into the program. Where a `str` is needed, it is `str("Ada")`, a text of its own. This only counts
//! for a text that is written right there, so a copy of a text always shows in the code: a variable with a `&str` still
//! needs `str(..)`. Where the type isn't known, as in `let x = "Ada"`, and where the text is only read, as in
//! `name == "Ada"`, it stays a `&str`.
//!
//! The checker decides that for each text, and writes down the ones that aren't a `&str` in `Findings::expr_types`. The
//! IR reads it there, so the two always agree.

use super::*;

/// The type of a text in quotes where `expected` is needed: a `&str`, unless that has to be a `str`, or a pointer to a
/// `&str` as in `line.split(" ").get(0) else "none"`. The text is in the program, so such a pointer is always good.
fn quoted_type(expected: Option<&Type>) -> Type {
    match expected.map(Type::in_sum) {
        Some(Type::Str) => Type::Str,
        Some(Type::Ref { mutable: false, inner }) if **inner == Type::StrView => Type::make_ref(false, Type::StrView),
        _ => Type::StrView,
    }
}

/// The texts in quotes that can be the value of an expression. For `yes ? "a" : name`, that is `"a"`, and there are
/// others.
#[derive(Default)]
pub(super) struct Quoted {
    places: Vec<Span>,
    /// The `? :`, `if` and `when` around them.
    branches: Vec<Span>,
    others: bool,
}

impl Quoted {
    /// Those of one value.
    pub(super) fn of(expr: &Expr) -> Self {
        let mut found = Self::default();
        found.add(expr);
        found
    }

    /// Those of the value of a block.
    pub(super) fn of_block(block: &Block) -> Self {
        let mut found = Self::default();
        found.add_block(block);
        found
    }

    /// Adds a value after the ones so far. Once there is something else, no text in quotes among them becomes a `str`.
    pub(super) fn add_next(&mut self, expr: &Expr) {
        if !self.others {
            self.add(expr);
        }
    }

    fn add(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Literal(Literal::Str(_)) => self.places.push(expr.span),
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
            _ => self.others = true,
        }
    }

    /// A block that ends in `return` has no value.
    pub(super) fn add_block(&mut self, block: &Block) {
        if let Some(StmtKind::Expr { expr, has_semi: false }) = block.stmts.last().map(|stmt| &stmt.kind) {
            self.add(expr);
        }
    }
}

/// The type to expect of `next`, after values that are a `ty` so far. If those are only texts in quotes, and there are more
/// in `next`, that is none: whether they all are a `str` isn't clear yet, as in `yes ? "a" : (no ? name : "b")`.
pub(super) fn known_so_far<'t>(ty: &'t Type, before: &Quoted, next: impl FnOnce() -> Quoted) -> Option<&'t Type> {
    let is_open = *ty == Type::StrView && !before.others && !before.places.is_empty() && !next().places.is_empty();
    Some(ty).filter(|_| !is_open)
}

/// The type to expect of a value that is only read, as in `name == "Ada"`. A text in quotes is read where it is in the
/// program there, so it isn't told that the other side is a `str`.
pub(super) fn only_read<'t>(expr: &Expr, expected: Option<&'t Type>) -> Option<&'t Type> {
    expected.filter(|_| {
        quoted_type(expected) == Type::StrView || Quoted::of(expr).places.is_empty()
    })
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
        (ExprKind::Literal(Literal::Str(_)), ty) => matches!(ty, Type::Str | Type::StrView),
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

    /// Makes the texts in quotes from `before` a `str` if the value after them is one, as in `known ? "none" : name` and
    /// `["none", name]`. `ty` is their type so far. Another `&str` among them doesn't become a `str`, so then they all
    /// stay as they are.
    pub(super) fn follow_str(&mut self, ty: &mut Type, next: &Type, before: &Quoted) {
        if *ty == Type::StrView && *next.in_sum() == Type::Str && !before.others {
            let places = before.places.iter().chain(&before.branches);
            self.findings.expr_types.extend(places.map(|place| (*place, Type::Str)));
            *ty = Type::Str;
        }
    }
}
