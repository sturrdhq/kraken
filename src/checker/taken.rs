//! What a closure takes along, if it can run after the call that gets it: `sync.spawn(|| count(&text))`, or
//! `server.get("/", |r| page(&title))`.
//!
//! Such a closure owns what it uses. The part of a variable that it uses moves into it, and what is copied everywhere
//! else, such as a number, is copied into it. It can't take a pointer, because what that points at can be gone before the
//! closure runs.
//!
//! `sync.catch_panic(|| ..)` runs its closure right away, and only once. So it has pointers to what it uses, as any closure
//! of a call, and only what it gives away moves in.
//!
//! The body is checked where it stands, so that its mistakes are the same as anywhere else. Then everything outside goes
//! back to how it was, and each place that the body uses moves into the closure like an argument into a function.

use super::calls::results;
use super::closures::{Around, GivenAway, Gives, head_of};
use super::generics::is_known;
use super::numbers::{first_star, with_stars};
use super::*;
use crate::ast::Taken;
use crate::types::{SigPlaces, TASK};

/// How often a closure can run that owns what it uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Runs {
    /// So what it took is its own, and it can give that away.
    Once,
    /// It is a value that can be copied, and all its copies share what it took. So it can only read that.
    Often,
}

impl Runs {
    /// Why a closure needs values of its own.
    fn reason(self) -> &'static str {
        match self {
            Self::Once => "can run after this function has ended",
            Self::Often => "can be kept after this function has ended",
        }
    }
}

/// What moves into a closure, and the name that each place has in its body after that.
#[derive(Debug, Default, Clone)]
pub(super) struct TakenAlong {
    pub taken: Vec<Taken>,
    pub names: HashMap<Span, String>,
}

/// A pointer that is followed on the way to a place.
const POINTER: &str = "*";

/// One use of a variable from outside: `user.name` in `user.name.len()`.
struct Use<'a> {
    root: VarId,
    /// The fields from the variable on, with a `POINTER` where a pointer is followed.
    path: Vec<String>,
    /// The place, and everything on the way there. Each has its own place in the program and the length of its path.
    steps: Vec<(&'a Expr, Span, usize)>,
    /// How many `*` the checker writes in front of the place, because a number is needed there. See `numbers`.
    stars: usize,
    ty: Type,
}

impl<'a> Use<'a> {
    fn place(&self) -> &'a Expr {
        self.steps.last().unwrap().0
    }

    /// The place as it is after the checker has written each `*`.
    fn with_stars(&self) -> Expr {
        let mut place = self.place().clone();
        with_stars(&mut place, self.stars, self.place().span);
        place
    }

    fn is_behind_pointer(&self) -> bool {
        self.path.iter().any(|step| step == POINTER)
    }

    /// Ends it after the step `last`, which leads to a value of the type `ty`.
    fn end_at(&mut self, last: usize, ty: Type) {
        self.steps.truncate(last + 1);
        self.path.truncate(self.steps[last].2);
        self.stars = 0;
        self.ty = ty;
    }
}

impl<'a> FnChecker<'a> {
    /// Checks a closure that is a value of its own: it stands where a `fn(..)` is wanted, or gets a name first. Its type is
    /// the one of a function.
    pub(super) fn check_kept_closure(&mut self, closure: &'a Closure, expected: Option<&Type>, at: Span) -> ExprInfo {
        let wanted = match expected {
            Some(Type::Fn(f)) => (**f).clone(),
            Some(ty) if *ty != Type::Unknown => {
                if !ty.is_error() {
                    let mut found =
                        Diagnostic::error(format!("expected `{ty}`, found a closure"), head_of(closure, at));
                    if let Type::Ref { inner, .. } = ty
                        && inner.as_fn().is_some()
                    {
                        found = found.with_help(
                            "give the closure a name first, such as `let f = |x: int| x > 0`, and write `&f` here",
                        );
                    }
                    self.report(found.with_code("closure-place"));
                }
                return ExprInfo::error();
            }
            _ => match self.type_of_params(closure) {
                Some(params) => open_type(params, Type::Unknown),
                None => return ExprInfo::error(),
            },
        };
        let before = self.diagnostics.len();
        let Some((f, around)) = self.check_owning_closure(closure, at, Runs::Often, wanted) else {
            return ExprInfo::error();
        };
        if self.diagnostics.len() > before {
            return ExprInfo::error();
        }
        if around.leads_to.is_pointer() {
            let place = closure.body.stmts.last().map_or(at, |stmt| stmt.span);
            let ty = if self.contains_borrow(&f.return_type) {
                &f.return_type
            } else {
                f.error_type.as_ref().unwrap_or(&f.return_type)
            };
            let help = match ty {
                Type::StrView => "give a text of its own: `str(..)`",
                _ => "give a copy instead",
            };
            let found = Diagnostic::error("this closure can't give a pointer to what it owns", place)
                .with_code("closure-gives")
                .with_label(head_of(closure, at), "owns what it uses from outside, and can be gone before the result")
                .with_help(help);
            self.report(found);
            return ExprInfo::error();
        }
        let ty = Type::Fn(Box::new(f));
        if self.findings.taken.get(&at).is_some_and(|along| !along.taken.is_empty()) {
            self.findings.counted.push(ty.clone());
        }
        self.findings.expr_types.insert(at, ty.clone());
        ExprInfo { ty, ..ExprInfo::error() }
    }

    /// The types that are written for the parameters of a closure. Nothing else tells what they are.
    fn type_of_params(&mut self, closure: &'a Closure) -> Option<Vec<(String, Type)>> {
        let mut params = Vec::new();
        for param in &closure.params {
            let Some(written) = &param.ty else {
                let name = &param.name.name;
                let found = Diagnostic::error(format!("nothing says what type `{name}` has"), param.name.span)
                    .with_code("cannot-infer")
                    .with_help(format!("write it after the name: `{name}: int`"));
                self.report(found);
                return None;
            };
            params.push((param.name.name.clone(), self.resolve_value_type(written)));
        }
        Some(params)
    }

    /// Checks `sync.spawn(|| ..)` and `sync.spawn_os(|| ..)`, where `at` is the closure. The result is a task with what
    /// the closure gives. As a statement, nobody can wait for it, so there is no task then.
    pub(super) fn check_spawned_closure(
        &mut self,
        closure: &'a Closure,
        at: Span,
        gives: Option<Type>,
        call: Span,
        callee: Span,
    ) -> ExprInfo {
        let is_kept = self.statement != Some(call);
        if self.has_parameters(closure, "the closure of a task") {
            return ExprInfo::error();
        }
        let wanted = open_type(Vec::new(), gives.unwrap_or(Type::Unknown));
        let before = self.diagnostics.len();
        let Some((f, around)) = self.check_owning_closure(closure, at, Runs::Once, wanted) else {
            return ExprInfo::error();
        };
        if self.diagnostics.len() > before {
            // What it gives could be wrong because of the same mistake.
            return ExprInfo::error();
        }
        let mut is_right = true;
        let is_fixed_text = |ty: &Type| *ty == Type::StrView && !around.leads_to.is_pointer();
        for ty in f.types().filter(|ty| **ty != Type::Void && !is_fixed_text(ty)) {
            if let Some(found) = self.cannot_give(ty, closure, at) {
                self.report(found);
                is_right = false;
            }
        }
        if !is_right {
            return ExprInfo::error();
        }
        let mut ty = Type::Void;
        if is_kept {
            let Some(name) = self.type_version(TASK, vec![results(&f)], callee) else {
                return ExprInfo::error();
            };
            ty = Type::Struct(name);
            self.findings.types_in_brackets.push(ty.clone());
        } else if let Some(err) = f.error_type.as_ref().or_else(|| self.registry.error_of_task_in(&f.return_type)) {
            self.report(lost_error(err, call));
        }
        self.findings.expr_types.insert(at, Type::Fn(Box::new(f)));
        self.findings.expr_types.insert(callee, ty.clone());
        ExprInfo { ty, ..ExprInfo::error() }
    }

    /// Reports the parameters of a closure that has to have none.
    fn has_parameters(&mut self, closure: &Closure, what: &str) -> bool {
        let (Some(first), Some(last)) = (closure.params.first(), closure.params.last()) else {
            return false;
        };
        let found = Diagnostic::error(format!("{what} has no parameters"), first.name.span.merge(last.name.span))
            .with_code("closure-params")
            .with_help("write `|| ..`: it can use the variables around it");
        self.report(found);
        true
    }

    /// Checks `sync.catch_panic(|| ..)`, where `at` is the closure. It can't change anything outside, because that could be
    /// half changed after a panic.
    pub(super) fn check_caught_closure(&mut self, closure: &'a Closure, at: Span, callee: Span) -> ExprInfo {
        let head = head_of(closure, at);
        if self.has_parameters(closure, "the closure of `catch_panic`") {
            return ExprInfo::error();
        }
        let before = self.diagnostics.len();
        let Some((mut f, around)) =
            self.check_own_body(closure, at, Runs::Once, open_type(Vec::new(), Type::Unknown), head)
        else {
            return ExprInfo::error();
        };
        for (place, _, change) in around.used.iter().filter(|(_, changes, _)| *changes) {
            let is_own = |given: &GivenAway| place.root == Some(given.root) && is_related(&fields_of(place), &given.path);
            if around.given_away.iter().any(is_own) {
                continue;
            }
            let name = fields_of(place).iter().fold(self.vars[place.root.unwrap()].name.clone(), |name, f| format!("{name}.{f}"));
            let found = Diagnostic::error(format!("this closure can't change `{name}`"), *change)
                .with_code("borrow-in-catch")
                .with_label(head, "stops in the middle if there is a panic")
                .with_note(format!("after a panic, `{name}` could be half changed"))
                .with_help("give the new value back as the result of the closure");
            self.report(found);
        }
        for given in &around.given_away {
            if let Some(changed) = self.registry.mut_ref_inner_types(&given.ty).first() {
                let found = Diagnostic::error(format!("this closure can't change the `{changed}` behind this `&mut`"), given.at)
                    .with_code("borrow-in-catch")
                    .with_label(head, "stops in the middle if there is a panic")
                    .with_note(format!("after a panic, the `{changed}` could be half changed"))
                    .with_help("give the new value back as the result of the closure");
                self.report(found);
            }
        }
        if self.diagnostics.len() > before {
            return ExprInfo::error();
        }
        f.is_closure = true;
        let ok = match f.return_type.clone() {
            Type::Void => Type::Bool,
            result => Type::Optional(Box::new(result)),
        };
        // An error of the closure is no panic, so the call fails with it.
        let ty = match f.error_type.clone() {
            Some(err) => Type::Fallible { ok: Box::new(ok), err: Box::new(err) },
            None => {
                self.cannot_fail_because.insert(callee, head);
                ok
            }
        };
        let own = Type::make_ref(false, Type::Fn(Box::new(f)));
        let Some((_, gives)) = self.take_what_goes_away(closure, at, head, own.clone(), around) else {
            return ExprInfo::error();
        };
        self.findings.types_in_brackets.push(ty.clone());
        self.findings.expr_types.insert(at, own);
        self.findings.expr_types.insert(callee, ty.clone());
        // What it gives and what it fails with can lead to the same places.
        let (err_depth, err_borrows) = (gives.depth, gives.borrows.clone());
        ExprInfo {
            ty,
            value_depth: gives.depth,
            borrowed_vars: gives.borrows,
            err_depth,
            err_borrows,
            ..ExprInfo::error()
        }
    }

    /// Moves what the body of a closure gives away into it, and makes a closure of the type `ty` with pointers to all else
    /// that it uses. It has to run once before the end of the statement. Gives this closure, and what its result leads to.
    pub(super) fn take_what_goes_away(
        &mut self,
        closure: &'a Closure,
        at: Span,
        head: Span,
        ty: Type,
        around: Around,
    ) -> Option<(ExprInfo, Gives)> {
        let uses = self.uses_outside(closure, &around);
        let goes_away = |one: &Use| around.given_away.iter().any(|given| given.root == one.root && is_related(&one.path, &given.path));
        let mut along = TakenAlong::default();
        let mut taken: Vec<&Use> = Vec::new();
        for one in self.in_order(&uses).into_iter().filter(|one| goes_away(one)) {
            let name = self.name_of(one);
            name_inside(one, &name, &uses, &mut along.names);
            along.taken.push(Taken { name, place: one.with_stars() });
            taken.push(one);
        }
        self.findings.taken.insert(at, along);

        let is_taken = |root: VarId, path: &[String]| taken.iter().find(|one| one.root == root && is_related(&one.path, path));
        let mut used = around.used;
        used.retain(|(place, _, _)| is_taken(place.root.unwrap(), &fields_of(place)).is_none());
        for (id, at) in around.named {
            if !used.iter().any(|(place, _, _)| place.root == Some(id)) && !taken.iter().any(|one| one.root == id) {
                used.extend(self.variable(id).place.map(|place| (place, false, at)));
            }
        }
        // All of this is in use at the same time, like the arguments of one call.
        let before = self.diagnostics.len();
        let held = self.held();
        let pointers = self.value_of_closure(ty, used, head);
        self.hold_argument(&pointers);
        for one in &taken {
            let info = self.check_taken(one);
            if !info.ty.is_error() {
                self.consume_value(&info, one.place().span);
            }
        }
        self.unlock_to(held);
        let gives = around.leads_to;
        for b in &gives.borrows {
            let path: Vec<String> = b.fields.iter().filter(|step| *step != HOP).cloned().collect();
            let Some(one) = is_taken(b.target, &path) else { continue };
            let name = self.name_of(one);
            let found = Diagnostic::error(format!("this closure can't give something that points at `{name}`"), b.span)
                .with_code("closure-gives")
                .with_label(one.place().span, format!("`{name}` moves into the closure"))
                .with_note(format!("the closure gives `{name}` away, so it owns it, and it is gone afterwards"));
            self.report(found);
        }
        (self.diagnostics.len() == before).then_some((pointers, gives))
    }

    /// Checks a closure that owns what it uses, and moves that into it. Where `wanted` has unknown results, the body tells
    /// what they are. Gives its type, and what was found in the body.
    pub(super) fn check_owning_closure(
        &mut self,
        closure: &'a Closure,
        at: Span,
        runs: Runs,
        wanted: FnType,
    ) -> Option<(FnType, Around)> {
        let head = head_of(closure, at);
        if !self.check_closure_params(closure, &wanted, head) {
            return None;
        }
        let (f, around) = self.check_own_body(closure, at, runs, wanted, head)?;
        self.take_along(closure, at, head, &around);
        (!f.return_type.is_error()).then_some((f, around))
    }

    /// Checks the body of a closure that can own what it uses, and works out what `wanted` doesn't know about it. What it
    /// uses is still outside after this.
    fn check_own_body(
        &mut self,
        closure: &'a Closure,
        at: Span,
        runs: Runs,
        wanted: FnType,
        head: Span,
    ) -> Option<(FnType, Around)> {
        let (gives, fails) = (wanted.return_type == Type::Unknown, wanted.error_type == Some(Type::Unknown));
        if gives {
            self.open_closures.insert(closure.body.span);
        }
        let mut wanted = self.with_results(closure, at, runs, wanted, head);
        // Working that out reports nothing. So what was wrong there has to be found again now.
        if gives && wanted.return_type.is_error() {
            wanted.return_type = Type::Unknown;
            if fails {
                wanted.error_type = Some(Type::Unknown);
            }
            self.check_closure_body(closure, wanted, runs == Runs::Once, Some(runs), head);
            return None;
        }
        if wanted.return_type != Type::Void && !wanted.return_type.is_error() && !is_known(&wanted.return_type) {
            let ty = &wanted.return_type;
            let found = Diagnostic::error("nothing says what type this closure gives", head)
                .with_code("cannot-infer")
                .with_note(format!("it gives a `{ty}`"))
                .with_help("give the value a type first: `let items: [int] = []`");
            self.report(found);
            return None;
        }
        Some(self.check_closure_body(closure, wanted, runs == Runs::Once, Some(runs), head))
    }

    /// Fills in the results of `wanted` that are unknown, by looking at what the body gives.
    fn with_results(&mut self, closure: &'a Closure, at: Span, runs: Runs, wanted: FnType, head: Span) -> FnType {
        if wanted.return_type != Type::Unknown && wanted.error_type != Some(Type::Unknown) {
            return wanted;
        }
        if let Some((Type::Fn(known), _)) = self.probed.get(&at) {
            return (**known).clone();
        }
        let (f, _) = self.try_out(|me| {
            let (f, around) = me.check_closure_body(closure, wanted, runs == Runs::Once, Some(runs), head);
            // Without any value, it gives nothing. If it never fails, it can't.
            let return_type = if around.gives.is_none() { Type::Void } else { f.return_type };
            let error_type = f.error_type.filter(|err| *err != Type::Unknown);
            FnType { return_type, error_type, ..f }
        });
        self.probed.insert(at, (Type::Fn(Box::new(f.clone())), false));
        f
    }

    /// Moves what the body of a closure uses into the closure.
    fn take_along(&mut self, closure: &'a Closure, at: Span, head: Span, around: &Around) {
        let uses = self.uses_outside(closure, around);
        let mut along = TakenAlong::default();
        for one in self.in_order(&uses) {
            let name = self.name_of(one);
            name_inside(one, &name, &uses, &mut along.names);
            if self.takes(one, &name, head, around) {
                along.taken.push(Taken { name, place: one.with_stars() });
            }
        }
        self.findings.taken.insert(at, along);
    }

    /// Checks a place that moves into a closure, or the number behind it.
    fn check_taken(&mut self, one: &Use<'a>) -> ExprInfo {
        match one.stars {
            0 => self.check_expr(one.place(), None),
            _ => self.check_number(one.place(), None),
        }
    }

    /// Moves or copies one place into a closure, if it can take that along.
    fn takes(&mut self, one: &Use<'a>, name: &str, head: Span, around: &Around) -> bool {
        let runs = around.owns.unwrap();
        let place = one.place();
        let is_copied = self.registry.is_auto_copy(&one.ty);
        // The place could have moved away before, or something else could be using it.
        let info = self.check_taken(one);
        if info.ty.is_error() {
            return false;
        }
        let is_fixed_text = one.ty == Type::StrView && info.borrowed_vars.is_empty() && info.value_depth == 0;
        let wrong = if is_fixed_text {
            None
        } else if is_copied && !(one.is_behind_pointer() && self.change_of(one, around).is_some()) || !one.is_behind_pointer() {
            self.cannot_take(one, name, head, runs)
        } else {
            Some(self.behind_pointer(one, name, head, runs))
        };
        if let Some(found) = wrong {
            self.report(found);
            return false;
        }
        if is_copied && let Some(change) = self.change_of(one, around) {
            if runs == Runs::Often {
                return false;
            }
            let found = Diagnostic::error(format!("this closure can't change `{name}`, because it has a copy of it"), change)
                .with_code("closure-changes-copy")
                .with_label(head, format!("`{name}` is copied when this starts"))
                .with_help("give the new value back as the result of the closure");
            self.report(found);
            return false;
        }
        self.consume_value(&info, place.span);
        true
    }

    /// Where the body of a closure changes a place, or a part of it.
    fn change_of(&self, one: &Use, around: &Around) -> Option<Span> {
        let fields: Vec<&String> = one.path.iter().filter(|step| *step != POINTER).collect();
        let is_same = |place: &PlaceInfo| {
            let changed: Vec<&String> = place.fields.iter().filter(|step| *step != HOP).collect();
            place.root == Some(one.root) && (changed.starts_with(&fields) || fields.starts_with(&changed))
        };
        around.used.iter().find(|(place, changes, _)| *changes && is_same(place)).map(|(_, _, at)| *at)
    }

    /// Every place outside of a closure that its body uses.
    fn uses_outside(&self, closure: &'a Closure, around: &Around) -> Vec<Use<'a>> {
        let mut roots: HashMap<Span, VarId> = around.named.iter().map(|(id, at)| (*at, *id)).collect();
        let mut called: HashSet<Span> = HashSet::new();
        let mut uses = Vec::new();
        // An expression comes before its parts, so the longest path to a variable is the first one here.
        in_block(&closure.body, &mut |node| {
            let Node::Expr(expr) = node else { return };
            if let ExprKind::Call { callee, .. } = &expr.kind {
                called.insert(callee.span);
            }
            let mut steps = vec![expr];
            while let ExprKind::Field { object: inner, .. } | ExprKind::Unary { op: UnaryOp::Deref, expr: inner } =
                &steps.last().unwrap().kind
            {
                steps.push(inner);
            }
            // The `&` that a loop over a receiver adds has the place of the variable behind it, which comes next.
            let first = steps.last().unwrap();
            if !matches!(first.kind, ExprKind::Unary { .. })
                && let Some(root) = roots.remove(&first.span)
            {
                steps.reverse();
                uses.push(self.use_of(root, &steps, called.contains(&expr.span)));
            }
        });
        assert!(roots.is_empty(), "a closure uses a variable from outside that isn't in its body");
        uses
    }

    /// The places that a closure takes along, in the order in which it closes them: one variable after the other as the
    /// body names them, and the fields of a variable as its type lists them.
    fn in_order<'u>(&self, uses: &'u [Use<'a>]) -> Vec<&'u Use<'a>> {
        let mut all: Vec<&Use> = outermost(uses).collect();
        // `q.k` can come first, and `q` as a whole later. Only the second is in `all`, but the first counts for the order.
        let roots: Vec<VarId> = uses.iter().map(|one| one.root).collect();
        all.sort_by_cached_key(|one| (roots.iter().position(|root| *root == one.root), self.field_numbers(one)));
        all
    }

    /// Which field of its struct each step of a place is.
    fn field_numbers(&self, one: &Use) -> Vec<usize> {
        let mut ty = &self.vars[one.root].ty;
        let mut numbers = Vec::new();
        for step in one.path.iter().filter(|step| *step != POINTER) {
            let Type::Struct(name) = ty.behind_pointers() else { break };
            let fields = &self.registry.structs[name].fields;
            let Some(number) = fields.iter().position(|(field, ..)| field == step) else { break };
            numbers.push(number);
            ty = &fields[number].1;
        }
        numbers
    }

    /// The part of `steps` that is a place: `user`, `user.name` and `user.name.len` lead to `user.name`.
    fn use_of(&self, root: VarId, steps: &[&'a Expr], is_called: bool) -> Use<'a> {
        let mut found = Use { root, path: Vec::new(), steps: vec![(steps[0], steps[0].span, 0)], stars: 0, ty: self.vars[root].ty.clone() };
        // The first value on the way that closes itself. Nothing can move out of that.
        let mut closes: Option<(usize, Type)> = None;
        for (i, step) in steps.iter().enumerate().skip(1) {
            let mut ty = found.ty.clone();
            let mut path = found.path.clone();
            while let Type::Ref { inner, .. } = ty {
                path.push(POINTER.to_string());
                ty = *inner;
                if matches!(step.kind, ExprKind::Unary { .. }) {
                    break;
                }
            }
            if let ExprKind::Field { field, .. } = &step.kind {
                let Type::Struct(name) = &ty else { break };
                if is_called && i + 1 == steps.len() && self.registry.method(&ty, &field.name).is_some() {
                    break;
                }
                let fields = self.registry.structs.get(name).into_iter().flat_map(|def| &def.fields);
                let Some((_, field_ty, _)) = fields.into_iter().find(|(known, ..)| *known == field.name) else { break };
                if closes.is_none() && self.registry.closes_itself(name) {
                    closes = Some((i - 1, found.ty.clone()));
                }
                path.push(field.name.clone());
                ty = field_ty.clone();
            }
            found.steps.push((step, step.span, path.len()));
            (found.path, found.ty) = (path, ty);
        }
        // `n + 1` takes the number along, like `*n + 1`.
        let place = found.place();
        if let Some(stars) = self.findings.stars.get(&place.span) {
            found.path.extend(std::iter::repeat_n(POINTER.to_string(), *stars));
            found.steps.push((place, first_star(place.span, *stars), found.path.len()));
            found.stars = *stars;
            found.ty = found.ty.behind_pointers().clone();
        }
        if let Some((last, ty)) = closes
            && !self.registry.is_auto_copy(&found.ty)
        {
            found.end_at(last, ty);
        }
        found
    }

    /// `user.name`, or `*p` for what a pointer points at.
    fn name_of(&self, one: &Use) -> String {
        let star = if one.path.last().is_some_and(|step| step == POINTER) { "*" } else { "" };
        let fields = one.path.iter().filter(|step| *step != POINTER);
        fields.fold(format!("{star}{}", self.vars[one.root].name), |name, field| format!("{name}.{field}"))
    }

    /// The error for a value that a closure can't take along because of its type.
    fn cannot_take(&self, one: &Use, name: &str, head: Span, runs: Runs) -> Option<Diagnostic> {
        let ty = &one.ty;
        let what = self.unsafe_to_send(ty)?;
        let found = Diagnostic::error(format!("this closure can't take `{name}` along"), one.place().span)
            .with_code("borrow-in-task")
            .with_primary_label(format!("this `{ty}` {what}"))
            .with_label(head, runs.reason());
        Some(found.with_help(match (ty, self.own_texts_help(ty)) {
            (Type::StrView, _) => format!("make a text of its own first: `let {} = str({name})`", last_name(name)),
            (_, Some(help)) => help,
            (Type::Ref { inner, mutable }, _) if self.registry.can_explicit_copy(inner) => {
                format!("make a copy first: `let own = {}.copy()`", if *mutable { format!("(*{name})") } else { name.to_string() })
            }
            _ if what == POINTS => "let it use a value without pointers, such as a copy".to_string(),
            _ if what == UNKNOWN => "let it use only the fields that it needs".to_string(),
            _ => "let it use a value without C pointers".to_string(),
        }))
    }

    /// What is wrong with a value of the type `ty` in another task, if anything is.
    fn unsafe_to_send(&self, ty: &Type) -> Option<&'static str> {
        let found = generics::wrong_to_send(self.registry, std::slice::from_ref(ty), Span::default());
        found.first().map(|_| match self.registry.only_unknown_parts(ty) {
            _ if self.contains_borrow(ty) => POINTS,
            Some(_) => UNKNOWN,
            None => "has a C pointer in it",
        })
    }

    /// The error for a place behind a pointer, which can't move into a closure.
    fn behind_pointer(&self, one: &Use, name: &str, head: Span, runs: Runs) -> Diagnostic {
        let last = one.path.iter().rposition(|step| step == POINTER).unwrap_or(0);
        let pointer = one.path[..last].iter().filter(|step| *step != POINTER);
        let pointer = pointer.fold(self.vars[one.root].name.clone(), |name, field| format!("{name}.{field}"));
        let found = Diagnostic::error(format!("this closure can't take `{name}` along"), one.place().span)
            .with_code("move-through-pointer")
            .with_primary_label(format!("`{pointer}` is only a pointer to it"))
            .with_label(head, runs.reason());
        let copy = last_name(name);
        let is_whole = copy == pointer;
        found.with_some_help(self.registry.can_explicit_copy(&one.ty).then(|| match is_whole {
            true if matches!(self.vars[one.root].ty, Type::Ref { mutable: true, .. }) => {
                format!("make a copy first: `let own = (*{pointer}).copy()`")
            }
            true => format!("make a copy first: `let own = {pointer}.copy()`"),
            false => format!("make a copy first: `let {copy} = {name}.copy()`"),
        }))
    }

    /// The error for a task whose result has a pointer in it.
    fn cannot_give(&self, ty: &Type, closure: &Closure, at: Span) -> Option<Diagnostic> {
        let what = self.unsafe_to_send(ty)?;
        let place = closure.body.stmts.last().map_or(at, |stmt| stmt.span);
        let found = Diagnostic::error(format!("a task can't give a `{ty}`"), place)
            .with_code("borrow-in-task")
            .with_primary_label(format!("a `{ty}` {what}"));
        Some(found.with_help(match (ty, self.own_texts_help(ty)) {
            (Type::StrView, _) => "give a text of its own: `str(..)`".to_string(),
            (_, Some(help)) => help,
            _ => "give a value without pointers, such as a copy".to_string(),
        }))
    }

    /// The help for a `[&str]`, where a `[str]` is all it takes to have no pointers.
    fn own_texts_help(&self, ty: &Type) -> Option<String> {
        fn own(ty: &Type) -> Type {
            match ty {
                Type::StrView => Type::Str,
                Type::List(item) => Type::List(Box::new(own(item))),
                Type::Array(item, len) => Type::Array(Box::new(own(item)), *len),
                Type::Optional(inner) => Type::Optional(Box::new(own(inner))),
                Type::Map(key, value) => Type::Map(Box::new(own(key)), Box::new(own(value))),
                _ => ty.clone(),
            }
        }
        let own = own(ty);
        (own != *ty && !self.contains_borrow(&own)).then(|| format!("make it a `{own}`: a text of its own is `str(\"..\")`"))
    }
}

/// True if `a` is `b`, or if one of them is a part of the other.
pub(super) fn is_related(a: &[String], b: &[String]) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn fields_of(place: &PlaceInfo) -> Vec<String> {
    place.fields.iter().filter(|step| *step != HOP).cloned().collect()
}

fn covers(a: &Use, b: &Use) -> bool {
    a.root == b.root && b.path.starts_with(&a.path)
}

/// The uses that are no part of another one, each place once.
fn outermost<'u, 'a>(uses: &'u [Use<'a>]) -> impl Iterator<Item = &'u Use<'a>> {
    uses.iter().enumerate().filter_map(move |(i, one)| {
        let is_first = |(j, other): (usize, &Use)| i == j || !covers(other, one) || j > i && covers(one, other);
        uses.iter().enumerate().all(is_first).then_some(one)
    })
}

/// Writes down that `one` is called `name` wherever the body of the closure uses it or a part of it.
fn name_inside(one: &Use, name: &str, uses: &[Use], names: &mut HashMap<Span, String>) {
    for (_, at, _) in uses.iter().filter(|b| covers(one, b)).flat_map(|b| &b.steps).filter(|s| s.2 == one.path.len()) {
        names.insert(*at, name.to_string());
    }
}

const UNKNOWN: &str = "has parts that only C knows, and one could be a pointer";

const POINTS: &str = "points at something that can be gone by then";

/// The error for a value that is thrown away with a task in it that can fail. Nobody could ever see its error.
pub(super) fn lost_error(err: &Type, span: Span) -> Diagnostic {
    Diagnostic::error("nobody would see the error of this task", span)
        .with_code("lost-task-error")
        .with_note(format!("the task can fail with `{err}`, and only `wait()` gives that to somebody"))
        .with_help("keep the task and write `try task.wait()`, or handle the error inside of the task")
}

/// `name` for `user.name`.
fn last_name(name: &str) -> &str {
    name.rsplit(['.', '*']).next().unwrap_or(name)
}

/// The type of a closure that gives a `result`. If that isn't known, it isn't known either if the closure can fail.
fn open_type(params: Vec<(String, Type)>, result: Type) -> FnType {
    let (return_type, error_type) = match result {
        Type::Unknown => (Type::Unknown, Some(Type::Unknown)),
        Type::Fallible { ok, err } => (*ok, Some(*err)),
        result => (result, None),
    };
    FnType::new(&FnSig {
        name: String::new(),
        has_self: false,
        param_from: vec![Vec::new(); params.len()],
        params: params.into_iter().map(|(name, ty)| (name, ty, Span::default())).collect(),
        return_type,
        return_from: None,
        error_type,
        error_from: None,
        gives_held: Vec::new(),
        is_closure: false,
        span: Span::default(),
        places: SigPlaces::default(),
    })
}
