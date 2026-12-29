//! Checks `|x| x + n`, a function without a name that uses the variables around it.
//!
//! The body is checked where it stands, like the body of a loop: whoever gets the closure can call it many times, or
//! never. What it uses from outside is written down on the way. The closure is then a value with a pointer to each of
//! those places, so that all rules for pointers go for it as well: nothing else can change what it reads as long as it is
//! in use, and afterwards everything is free again.

use super::borrows::place_name;
use super::generics::is_known;
use super::taken::{Runs, is_related};
use super::*;
use crate::types::SigPlaces;

/// A place outside that a closure gives away.
pub(super) struct GivenAway {
    pub(super) root: VarId,
    pub(super) path: Vec<String>,
    pub(super) ty: Type,
    pub(super) at: Span,
}

/// A closure whose body is being checked.
pub(super) struct Around {
    /// The first variable that belongs to it. Everything before is outside.
    first_var: VarId,
    /// The block depth of the data that its parameters point at.
    data_depth: usize,
    /// The place in `loop_frames` of the round that is checked.
    round: usize,
    /// Whether it is given to a `&mut fn`, so that it may change what is outside.
    can_change: bool,
    /// Set if it owns what it uses from outside, so that this moves into it.
    pub(super) owns: Option<Runs>,
    /// Whether it runs exactly once, so that it can give away what is outside.
    once: bool,
    /// Where the `|x|` is.
    head: Span,
    /// The places outside that it uses, and whether it changes them.
    pub(super) used: Vec<UsedPlace>,
    /// The variables outside that are named in it. If it owns them, this has every place where they are.
    pub(super) named: Vec<(VarId, Span)>,
    /// The places outside that it gives away, if it can.
    pub(super) given_away: Vec<GivenAway>,
    /// Where the value at the end of its body is.
    pub(super) result: Option<Span>,
    /// The types of what it gives, and of the error that it can fail with.
    pub(super) gives: Option<Type>,
    pub(super) fails: Option<Type>,
    pub(super) leads_to: Gives,
    /// The variables outside that were given away before, and get a new value in here, which is reported.
    refilled: Vec<VarId>,
    /// Where the values moved away that were gone before its body began. In a loop, that can be in its own body.
    pub(super) gone: Vec<Span>,
    /// Whether it is called once, right where it stands, so that its parameters are ordinary variables.
    is_here: bool,
    /// Whether it can give nothing, as long as nobody has said what it gives.
    can_give_nothing: bool,
    /// Whether it has a `try` or a `fail` that leaves it, also if the type of the error is still open.
    can_fail: bool,
}

impl Around {
    fn new(closure: &Closure, first_var: VarId, data_depth: usize, round: usize, head: Span) -> Self {
        let result = match closure.body.stmts.last() {
            // An `if` alone gives nothing.
            Some(Stmt { kind: StmtKind::Expr { expr, .. }, .. }) if matches!(expr.kind, ExprKind::If { else_branch: None, .. }) => {
                None
            }
            Some(Stmt { kind: StmtKind::Expr { has_semi: false, .. }, span, .. }) => Some(*span),
            _ => None,
        };
        Self {
            first_var,
            data_depth,
            round,
            can_change: true,
            owns: None,
            once: false,
            head,
            used: Vec::new(),
            named: Vec::new(),
            given_away: Vec::new(),
            result,
            gives: None,
            fails: None,
            leads_to: Gives::default(),
            refilled: Vec::new(),
            gone: Vec::new(),
            is_here: false,
            can_give_nothing: false,
            can_fail: false,
        }
    }
}

/// What the values lead to that a closure gives, or that it fails with: only what is outside of it.
#[derive(Debug, Clone)]
pub(super) struct Gives {
    pub depth: usize,
    pub write_depth: usize,
    pub borrows: Vec<BorrowEntry>,
}

impl Default for Gives {
    fn default() -> Self {
        Self { depth: 0, write_depth: usize::MAX, borrows: Vec::new() }
    }
}

impl Gives {
    /// False if there is no pointer in it, other than to a text that is written in the program.
    pub fn is_pointer(&self) -> bool {
        self.depth > 0 || !self.borrows.is_empty()
    }
}

/// The parameters of a function, or of a closure in it: their variables, and right after those one hidden variable for
/// what each of them points at.
#[derive(Debug, Clone, Copy)]
pub(super) struct Params {
    pub first: VarId,
    pub count: usize,
}

/// A place outside of a closure that it uses, whether it changes it, and where.
type UsedPlace = (PlaceInfo, bool, Span);

/// What a closure changes for `return`, `fail` and the checks of a signature, to be put back after its body.
struct Outside {
    return_type: Type,
    error_type: Option<Type>,
    sig: Option<Rc<FnSig>>,
    short_name: String,
    condition_at: Option<usize>,
    let_else: Option<(Span, usize)>,
    call_before_else: Option<(Span, After)>,
    statement: Option<Span>,
}

/// Whether the type `found` of what leaves a closure becomes a `str` because of `ty`, which leaves it in another place: first
/// `fail "not found"` and then `fail f"no {name}"`. The text in quotes becomes a `str` by itself, and any other `&str` needs a
/// written copy. The other way round, the built text would be gone.
fn becomes_own_text(found: &Type, ty: &Type) -> bool {
    *found == Type::StrView && *ty == Type::Str
}

/// How messages call a closure.
const CLOSURE: &str = "this closure";

impl<'a> FnChecker<'a> {
    /// Whether a `return` here leaves a closure, and not the function.
    pub(super) fn in_closure(&self) -> bool {
        !self.closures.is_empty()
    }

    /// Whether the variable `id` is outside of a closure that can't change it.
    pub(super) fn is_only_read_here(&self, id: VarId) -> bool {
        self.closures.iter().any(|closure| id < closure.first_var && !closure.can_change)
    }

    /// Whether a `break` or `continue` here would leave a closure.
    pub(super) fn leaves_closure(&self) -> bool {
        self.closures.last().is_some_and(|c| c.round + 1 == self.loop_frames.len())
    }

    /// How deep the variables can be that a result here may point at: none in a function, and what the parameters point
    /// at in a closure.
    pub(super) fn result_depth(&self) -> usize {
        self.closures.last().map_or(0, |c| c.data_depth)
    }

    /// Leaves the closure or the function with the value `info`, if there is one.
    pub(super) fn leave_with(&mut self, escaping: &[BorrowEntry], span: Span) {
        let Some(closure) = self.closures.last() else {
            self.leave(0, escaping, Way::Out, span);
            return;
        };
        // Like a `continue` of the loop that calls it.
        let inner = self.loop_frames.split_off(closure.round + 1);
        self.leave_round(true, escaping, span);
        let state = self.snapshot_vars();
        self.loop_frames.last_mut().unwrap().continue_states.push(state);
        self.loop_frames.extend(inner);
    }

    /// Writes down that something uses `place`, for every closure that it is outside of.
    pub(super) fn note_place(&mut self, place: &PlaceInfo, changes: bool, span: Span) {
        let Some(root) = place.root else {
            return;
        };
        let changes = changes && !place.through_immutable_ref;
        let mut refused = None;
        for closure in self.closures.iter_mut().filter(|c| root < c.first_var) {
            if changes && !closure.can_change {
                refused = Some((closure.head, closure.owns.is_some()));
            }
            let same = |(old, _, _): &&mut UsedPlace| {
                old.root == place.root && old.fields == place.fields && old.deep == place.deep && old.kind == place.kind
            };
            // Its own variables are gone after it, and that a pointer outside still leads to one is reported there.
            let first_var = closure.first_var;
            let is_outside = |b: &&BorrowEntry| b.target < first_var;
            match closure.used.iter_mut().find(same) {
                Some((old, changed, at)) => {
                    if changes && !*changed {
                        (*changed, *at) = (true, span);
                    }
                    old.place_depth = old.place_depth.max(place.place_depth);
                    old.write_depth = old.write_depth.min(place.write_depth);
                    for b in place.ref_targets.iter().filter(is_outside) {
                        push_borrow_unique(&mut old.ref_targets, b.clone());
                    }
                    for b in place.passed.iter().filter(is_outside) {
                        push_borrow_unique(&mut old.passed, b.clone());
                    }
                }
                None => {
                    let mut place = place.clone();
                    place.ref_targets.retain(|b| is_outside(&b));
                    place.passed.retain(|b| is_outside(&b));
                    closure.used.push((place, changes, span));
                }
            }
        }
        if let Some((head, true)) = refused {
            let name = &self.vars[root].name;
            let found = Diagnostic::error(format!("this closure can't change `{name}`"), span)
                .with_code("closure-changes")
                .with_label(head, "can be copied, and all copies share what it uses from outside")
                .with_help(format!("a `Mutex` can be changed by all of them: `let {name} = sync.mutex(..)`"));
            self.report(found);
        } else if let Some((head, false)) = refused {
            let name = &self.vars[root].name;
            // `when camera` takes the `&mut` itself.
            let is_pointer = place.fields.is_empty() && matches!(self.vars[root].ty, Type::Ref { mutable: true, .. });
            let help = match is_pointer {
                true => format!("write `*{name}` to only read it: a closure can change something only for a `&mut fn(..)`"),
                false => "only a function that takes a `&mut fn(..)` lets a closure change something".to_string(),
            };
            let found = Diagnostic::error(format!("this closure can't change `{name}`"), span)
                .with_code("closure-changes")
                .with_label(head, "goes to a `&fn`, which may only read what is outside")
                .with_help(help);
            self.report(found);
        }
    }

    /// Writes down that a closure names the variable `id`.
    pub(super) fn note_name(&mut self, id: VarId, span: Span) {
        for closure in self.closures.iter_mut().filter(|c| id < c.first_var) {
            let has_each = closure.owns.is_some() || closure.once;
            if !closure.named.iter().any(|(old, at)| *old == id && (!has_each || *at == span)) {
                closure.named.push((id, span));
            }
        }
    }

    /// Reports it if moving `place` away would take a variable from outside of a closure, which can run more than once.
    pub(super) fn moves_from_outside(&mut self, place: &PlaceInfo, ty: &Type, span: Span) -> bool {
        let Some(root) = place.root else {
            return false;
        };
        let Some(closure) = self.closures.iter_mut().rev().find(|c| root < c.first_var) else {
            return false;
        };
        if closure.once {
            let path = place.fields.iter().filter(|f| *f != HOP).cloned().collect();
            closure.given_away.push(GivenAway { root, path, ty: ty.clone(), at: span });
            return false;
        }
        let shares = closure.owns.is_some();
        let head = closure.head;
        let copy = self.registry.can_explicit_copy(ty).then(|| "use a pointer to it, or a `.copy()`".to_string());
        let name = place.fields.iter().filter(|f| *f != HOP).fold(self.vars[root].name.clone(), |name, f| format!("{name}.{f}"));
        let found = Diagnostic::error(format!("this closure can't give `{name}` away"), span)
            .with_code("closure-moves")
            .with_label(
                head,
                if shares { "can run more than once, and all its copies share this" } else { "can run more than once" },
            )
            .with_some_help(copy);
        self.report(found);
        true
    }

    #[inline(never)]
    pub(super) fn check_closure(&mut self, closure: &'a Closure, expected: Option<&Type>, span: Span) -> ExprInfo {
        let expected = expected.map(Type::in_sum);
        let Some((can_change, wanted)) = expected.and_then(Type::as_closure) else {
            return self.check_kept_closure(closure, expected, span);
        };
        let head = head_of(closure, span);
        let wanted = wanted.clone();
        if !self.check_closure_params(closure, &wanted, head) {
            return ExprInfo::error();
        }
        let before = self.runs_once.contains(&closure.body.span).then(|| self.snapshot_vars());
        let (f, mut around) = self.check_closure_body(closure, wanted, can_change, None, head);
        let refilled = std::mem::take(&mut around.refilled);
        if let Some(before) = before
            && !around.given_away.is_empty()
        {
            self.not_yet_away(&around.given_away, &before);
            refilled.into_iter().for_each(|id| self.refill(id));
            let ty = Type::make_ref(can_change, Type::Fn(Box::new(f)));
            let taken = self.take_what_goes_away(closure, span, head, ty, around);
            return taken
                .map_or_else(ExprInfo::error, |(value, gives)| ExprInfo { gives: Some(Box::new(gives)), ..value });
        }
        let used = self.used_places(&mut around);
        let Around { leads_to, .. } = around;
        if can_change && self.given_to_c.contains(&span) && !used.iter().any(|(_, changes, _)| *changes) {
            // C can call it again while it still runs. So the function that C calls needs no check for that.
            self.findings.expr_types.insert(span, Type::make_ref(false, Type::Fn(Box::new(f.clone()))));
        }
        // One error for each of them is enough.
        refilled.into_iter().for_each(|id| self.refill(id));
        let value = self.value_of_closure(Type::make_ref(can_change, Type::Fn(Box::new(f))), used, head);
        ExprInfo { gives: Some(Box::new(leads_to)), ..value }
    }

    fn refill(&mut self, id: VarId) {
        self.is_there_again(id);
        if let Some(closure) = self.closures.last_mut().filter(|c| id < c.first_var) {
            closure.refilled.push(id);
        }
    }

    /// Puts back what the body of a closure has given away. It moves into the closure as a whole after this, also if the
    /// body only gives it away in one of its branches.
    fn not_yet_away(&mut self, given: &[GivenAway], before: &[SharedVar]) {
        for GivenAway { root, .. } in given {
            self.vars[*root].move_state = before[*root].move_state;
            self.vars[*root].moved_parts.clone_from(&before[*root].moved_parts);
        }
    }

    /// Checks the parameters of a closure that has to fit `wanted`. False if there are too many or too few.
    pub(super) fn check_closure_params(&mut self, closure: &'a Closure, wanted: &FnType, head: Span) -> bool {
        if closure.params.len() != wanted.params.len() {
            let takes = count(closure.params.len(), "parameter");
            let found = Diagnostic::error(format!("this closure has {takes}, but it gets {}", wanted.params.len()), head)
                .with_code("closure-params")
                .with_help(format!("it has to fit `{wanted}`"));
            self.report(found);
            return false;
        }
        for (param, ty) in closure.params.iter().zip(&wanted.params) {
            let Some(written) = &param.ty else {
                continue;
            };
            let written_ty = self.resolve_value_type(written);
            if written_ty != *ty && !written_ty.is_error() && !ty.is_error() {
                let found = Diagnostic::error(format!("this parameter is a `{ty}`, not a `{written_ty}`"), written.span)
                    .with_code("closure-params")
                    .with_help(format!("leave the type out, or write `{}: {ty}`", param.name.name));
                self.report(found);
            }
        }
        true
    }

    /// Checks the body of a closure, and gives its type and what was found on the way. If it owns what it uses, nothing
    /// has happened outside after this: whoever calls it still has to move those things into it.
    pub(super) fn check_closure_body(
        &mut self,
        closure: &'a Closure,
        wanted: FnType,
        can_change: bool,
        owns: Option<Runs>,
        head: Span,
    ) -> (FnType, Around) {
        let first_var = self.vars.len();
        // What the parameters point at lives longer than the parameters, but not longer than one call of the closure.
        self.push_scope();
        let data_depth = self.block_depth;
        self.push_scope();
        self.params.push(Params { first: first_var, count: closure.params.len() });
        for (param, ty) in closure.params.iter().zip(&wanted.params) {
            let data = self.vars.len() + closure.params.len();
            let holds = first_borrows(self.registry, ty, data, param.name.span);
            self.define_var(&param.name, ty.clone(), false, data_depth, data_depth, holds);
        }
        for id in first_var..first_var + closure.params.len() {
            let mut data = self.vars[id].clone();
            data.declared_depth = data_depth;
            data.closing = Closing::Nothing;
            data.holds_borrows = Vec::new();
            self.vars.push(data);
        }
        let outside = self.enter_closure(&wanted);
        let once = owns == Some(Runs::Once) || owns.is_none() && self.runs_once.contains(&closure.body.span);
        let gone = if owns.is_some() || once { self.moved_places(first_var) } else { Vec::new() };
        let around = Around::new(closure, first_var, data_depth, self.loop_frames.len(), head);
        let can_give_nothing = owns.is_some() || self.can_give_nothing.contains(&closure.body.span);
        self.closures.push(Around { can_change, owns, once, gone, can_give_nothing, ..around });

        self.check_closure_rounds(closure, &wanted);

        let around = self.closures.pop().unwrap();
        self.leave_closure(outside);
        self.params.pop();
        self.pop_scope();
        self.pop_scope();
        let mut f = wanted;
        if f.return_type == Type::Unknown {
            let open = if can_give_nothing && owns.is_none() { Type::Void } else { Type::Unknown };
            f.return_type = around.gives.clone().unwrap_or(open);
        }
        if f.error_type == Some(Type::Unknown) {
            f.error_type = around.fails.clone().or(f.error_type).filter(|_| around.can_fail);
        }
        (f, around)
    }

    /// Checks the body of a closure that is called once, right where it stands. Its parameters are there already, from
    /// the variable `first_var` on, and what is not deeper than `depth` lives longer than the call. Gives the type of the
    /// result, and what that leads to, or None if the closure never gets to its end.
    pub(super) fn check_closure_once(
        &mut self,
        closure: &'a Closure,
        wanted: &FnType,
        (first_var, depth): (VarId, usize),
        head: Span,
    ) -> (Vec<UsedPlace>, Option<(Type, Gives)>) {
        // They are ordinary variables here, and not something that the caller passes in.
        let outside = self.enter_closure(&FnType { params: Vec::new(), param_from: Vec::new(), ..wanted.clone() });
        self.closures.push(Around { is_here: true, ..Around::new(closure, first_var, depth, self.loop_frames.len(), head) });
        let body = &closure.body;
        self.remaining_scopes.push(RemainingScope {
            block_depth: self.block_depth,
            remaining: &[],
            loop_depth: Some(self.block_depth),
            loop_stmts: Some(&[]),
            loop_cond: None,
            is_closure: true,
        });
        self.start_round();
        self.loop_frames.last_mut().unwrap().first_var = first_var;
        let diverges = self.check_to_the_end(body, wanted, first_var);
        let mut ends = self.loop_frames.pop().unwrap().continue_states;
        if !diverges {
            ends.push(self.snapshot_vars());
        }
        self.remaining_scopes.pop();
        let mut closure = self.closures.pop().unwrap();
        let used = self.used_places(&mut closure);
        let Around { gives, leads_to, refilled, .. } = closure;
        self.leave_closure(outside);
        ends.iter_mut().for_each(|state| cut_vars(state, first_var));
        let mut ends = ends.into_iter();
        let Some(mut after) = ends.next() else {
            return (used, None);
        };
        ends.for_each(|state| merge_into_var_state(&mut after, &state));
        self.restore_vars(after);
        refilled.into_iter().for_each(|id| self.is_there_again(id));
        let ty = match &wanted.return_type {
            Type::Unknown => gives.unwrap_or(Type::Error),
            ty => ty.clone(),
        };
        (used, Some((ty, leads_to)))
    }

    /// Checks the body itself, once. True if it never gets to its end.
    fn check_to_the_end(&mut self, body: &'a Block, wanted: &FnType, first_var: VarId) -> bool {
        let (_, diverges) = self.check_block(body, None, false);
        if !diverges {
            if wanted.return_type != Type::Void {
                let message = match &wanted.return_type {
                    Type::Unknown => "this closure has to give a value".to_string(),
                    ty => format!("this closure has to give a `{ty}`"),
                };
                let at = body.stmts.last().map_or(body.span, |stmt| stmt.span);
                let found = Diagnostic::error(message, at)
                    .with_code("missing-return")
                    .with_help("end it with the value, or with `return` and the value");
                self.report(found);
            }
            self.leave(first_var, &[], Way::End, body.span);
        }
        diverges
    }

    fn enter_closure(&mut self, wanted: &FnType) -> Outside {
        let shift = self.sig.as_ref().map_or(self.params[0].count, |sig| sig.params.len());
        let moved = |sources: &[FromSource]| -> Vec<FromSource> {
            sources.iter().map(|s| FromSource { param: s.param + shift, ..s.clone() }).collect()
        };
        let own = wanted.to_sig(CLOSURE);
        let outside = Outside {
            return_type: std::mem::replace(&mut self.return_type, wanted.return_type.clone()),
            error_type: std::mem::replace(&mut self.error_type, wanted.error_type.clone()),
            sig: self.sig.clone(),
            short_name: std::mem::replace(&mut self.short_name, CLOSURE.to_string()),
            condition_at: self.condition_at.take(),
            let_else: self.let_else.take(),
            call_before_else: self.call_before_else.take(),
            statement: self.statement.take(),
        };
        // The parameters of the function around it stay what they are. A result can point at anything outside.
        {
            let outer = (0..shift).map(|param| FromSource { param, fields: Vec::new() });
            // A test has no signature, and neither has a function whose declaration has a mistake, such as one that its
            // trait doesn't have. That mistake is reported, so each parameter can go into each other one here.
            let vars = self.vars[self.params[0].first..].iter().take(shift);
            let unknown = || {
                Rc::new(FnSig {
                    params: vars.map(|var| (var.name.clone(), var.ty.clone(), var.decl_span)).collect(),
                    param_from: vec![outer.clone().collect(); shift],
                    ..own.clone()
                })
            };
            let sig = Rc::make_mut(self.sig.get_or_insert_with(unknown));
            let of_result = |ty: Option<&Type>, written: Option<&[FromSource]>| -> Option<Vec<FromSource>> {
                ty?;
                Some(outer.clone().chain(moved(&own.result_sources(written))).collect())
            };
            let return_from = of_result(Some(&own.return_type), own.return_from.as_deref());
            let error_from = of_result(own.error_type.as_ref(), own.error_from.as_deref());
            sig.params.extend(own.params.iter().cloned());
            sig.param_from.extend(own.param_from.iter().map(|sources| moved(sources)));
            sig.name = CLOSURE.to_string();
            (sig.return_type, sig.error_type) = (own.return_type.clone(), own.error_type.clone());
            (sig.return_from, sig.error_from) = (return_from, error_from);
            sig.places = SigPlaces::default();
            // `stand_in_param` counts all of these parameters.
            debug_assert!(self.params.iter().map(|p| p.count).sum::<usize>() == sig.params.len());
        }
        outside
    }

    fn leave_closure(&mut self, outside: Outside) {
        self.return_type = outside.return_type;
        self.error_type = outside.error_type;
        self.sig = outside.sig;
        self.short_name = outside.short_name;
        self.condition_at = outside.condition_at;
        self.let_else = outside.let_else;
        self.call_before_else = outside.call_before_else;
        self.statement = outside.statement;
    }

    /// Checks the body again and again, until another round adds nothing. That is what happens to a loop, too. One that
    /// runs once is checked once.
    fn check_closure_rounds(&mut self, closure: &'a Closure, wanted: &FnType) {
        let body = &closure.body;
        let (owns, once) = self.closures.last().map(|c| (c.owns, c.once)).unwrap();
        let entry_len = self.vars.len();
        let own = self.closures.last().unwrap().first_var..entry_len;
        let entry_snap = self.snapshot_vars();
        let mut iter_entry = if once { entry_snap.clone() } else { self.loop_entry(&entry_snap, body.span) };
        self.remaining_scopes.push(RemainingScope {
            block_depth: self.block_depth,
            remaining: &[],
            loop_depth: Some(self.block_depth),
            loop_stmts: (!once).then_some(&body.stmts),
            loop_cond: None,
            is_closure: true,
        });
        let mut ends: Vec<Vec<SharedVar>> = Vec::new();
        for round in 0.. {
            if round == MAX_LOOP_ROUNDS {
                self.report(Diagnostic::error(
                    "this closure passes borrows through too many variables to check",
                    body.span,
                ).with_code("loop-too-complex"));
                break;
            }
            self.restore_vars(iter_entry.clone());
            // Every call has other arguments.
            self.vars[own.clone()].clone_from_slice(&entry_snap[own.clone()]);
            self.start_round();
            self.loop_frames.last_mut().unwrap().first_var = own.start;
            let diverges = self.check_to_the_end(body, wanted, own.start);
            let mut frame = self.loop_frames.pop().unwrap();
            if once && owns.is_some() {
                break;
            }
            let mut states = std::mem::take(&mut frame.continue_states);
            if !diverges {
                states.push(self.snapshot_vars());
            }
            let mut next_entry = iter_entry.clone();
            for state in &mut states {
                cut_vars(state, entry_len);
                merge_into_var_state(&mut next_entry, state);
            }
            ends = states;
            let is_settled = once || var_states_equiv(&iter_entry, &next_entry);
            iter_entry = next_entry;
            if is_settled {
                break;
            }
        }
        self.remaining_scopes.pop();
        if owns.is_some() {
            self.restore_vars(entry_snap);
            return;
        }
        self.settled_loops.insert(body.span.start, iter_entry.clone());

        let mut post = entry_snap;
        merge_into_var_state(&mut post, &iter_entry);
        ends.iter().for_each(|end| merge_into_var_state(&mut post, end));
        self.restore_vars(post);
    }

    /// True if `stmt` is the value at the end of the closure that is checked: the `x + n` of `|x| x + n`. After a `return`
    /// without a value, it is an ordinary statement.
    pub(super) fn is_result_of_closure(&self, stmt: &Stmt) -> bool {
        let Some(closure) = self.closures.last().filter(|c| c.result == Some(stmt.span)) else {
            return false;
        };
        self.return_type != Type::Void && !(self.gives_nothing_yet() && closure.gives == Some(Type::Void))
    }

    /// True in the body of a closure that owns what it uses, or whose result can be nothing in the call that it is for, as
    /// long as nobody says what it gives. Then that can be nothing at all.
    pub(super) fn gives_nothing_yet(&self) -> bool {
        self.return_type == Type::Unknown && self.closures.last().is_some_and(|c| c.can_give_nothing)
    }

    /// Writes down the type of what a closure gives, for a generic function that works out its types from that.
    pub(super) fn closure_gives(&mut self, ty: &Type) {
        if let Some(closure) = self.closures.last_mut()
            && !closure.gives.as_ref().is_some_and(|gives| is_known(gives) && !becomes_own_text(gives, ty))
            // The type of `[]` is worth a message, if it stays like that. After a mistake there is no type, but a value.
            && (is_known(ty) || closure.can_give_nothing && !ty.is_never())
        {
            closure.gives = Some(ty.clone());
        }
    }

    /// Writes down what a value leads to that leaves a closure. What the parameters of the closure point at comes from
    /// the function that calls it.
    pub(super) fn note_given(&mut self, depth: usize, write_depth: usize, borrows: &[BorrowEntry]) {
        let Some(closure) = self.closures.last_mut() else {
            return;
        };
        let outside = borrows.iter().filter(|b| b.target < closure.first_var);
        let depth = match closure.is_here || depth < closure.data_depth {
            true => depth,
            false => {
                let depths = outside.clone().map(|b| self.vars[b.target].declared_depth.max(self.vars[b.target].value_depth));
                depths.max().unwrap_or(0).min(closure.data_depth - 1)
            }
        };
        closure.leads_to.depth = closure.leads_to.depth.max(depth);
        closure.leads_to.write_depth = closure.leads_to.write_depth.min(write_depth);
        for b in outside {
            push_borrow_unique(&mut closure.leads_to.borrows, b.clone());
        }
    }

    /// Whether `span` is where the last line of a closure ends that takes along what it uses. That line can be its result.
    pub(super) fn is_at_the_end(&self, span: Span) -> bool {
        self.closures.last().is_some_and(|c| c.owns.is_some() && c.result.is_some_and(|result| result.end == span.end))
    }

    /// Whether the variable `id` is outside of a closure that is checked, which has a pointer to it.
    pub(super) fn is_outside(&self, id: VarId) -> bool {
        self.closures.last().is_some_and(|c| id < c.first_var && c.owns.is_none())
    }

    /// After an error about the variable `id`, nothing more is said about what was moved out of it.
    fn is_there_again(&mut self, id: VarId) {
        self.vars[id].move_state = MoveState::Available;
        self.vars[id].moved_parts.clear();
    }

    /// Checks that `path` in the variable `root` outside is still there when a closure gives it a new value.
    pub(super) fn check_still_there(&mut self, root: VarId, path: &[String], span: Span) {
        let var = &self.vars[root];
        let related = |part: &&MovedPart| part.path.starts_with(path) || path.starts_with(&part.path);
        let (gone, state) = match var.move_state {
            MoveState::Available => match var.moved_parts.iter().find(related) {
                Some(part) => (place_name(&var.name, &part.path), part.state),
                None => return,
            },
            state => (var.name.clone(), state),
        };
        let (was, moved, at) = match state {
            MoveState::ConditionallyMoved(at) => ("may have already been", "may be moved here", at),
            MoveState::Moved(at) => ("was already", "moved here", at),
            MoveState::Available => return,
        };
        let closure = self.closures.last().unwrap();
        // It gave this away itself, so it has it as its own.
        if closure.given_away.iter().any(|given| given.root == root && is_related(&given.path, path)) {
            return;
        }
        let head = closure.head;
        let found = Diagnostic::error(format!("`{gone}` {was} moved"), span)
            .with_code("use-after-move")
            .with_primary_label("gets a new value here")
            .with_label(at, moved)
            .with_label(head, "needs everything outside that it names")
            .with_help(format!("give `{gone}` a new value before the closure"));
        self.report_moved(&gone, found);
        self.is_there_again(root);
        self.closures.last_mut().unwrap().refilled.push(root);
    }

    /// The same for the error it fails with.
    pub(super) fn closure_fails(&mut self, ty: &Type) {
        if let Some(closure) = self.closures.last_mut() {
            closure.can_fail = true;
            if closure.fails.as_ref().is_none_or(|fails| becomes_own_text(fails, ty)) && is_known(ty) {
                closure.fails = Some(ty.clone());
            }
        }
    }

    /// Checks what a closure stores in the data of its own parameter `target`. That data can be used after the call, when
    /// nothing outside is locked for the closure any more. So it can only be something from the parameters, and only if
    /// the type says so.
    pub(super) fn check_store_in_closure_param(&mut self, target: usize, sig: &FnSig, borrows: &[BorrowEntry], span: Span) {
        let ty = &sig.params[target].1;
        let stores = self.stores_in(ty);
        let is_said = |b: &&BorrowEntry| match self.stand_in_param(b.target) {
            Some(source) if source == target => true,
            Some(source) => {
                sig.store_sources(target).iter().any(|f| f.covers(source, &b.fields))
                    || !stores.iter().any(|u| self.output_can_borrow_from(u, &sig.params[source].1))
            }
            None => false,
        };
        let Some(bad) = borrows.iter().find(|b| !is_said(b)) else {
            return;
        };
        let source = &self.vars[bad.target].name;
        let what = if source.contains(' ') { source.clone() } else { format!("`{source}`") };
        let found = Diagnostic::error(format!("this closure can't store a pointer to {what} in its parameter"), span)
            .with_code("closure-stores")
            .with_note("what the parameter points at can still be used after the closure is gone".to_string())
            .with_help("store a copy, or do it in a loop instead of a closure");
        self.report(found);
    }

    /// The error for a closure that gives something from its parameter `param`, although its type doesn't say so.
    pub(super) fn closure_gives_other(&mut self, param: usize, span: Span) {
        let at = param - self.params[..self.params.len() - 1].iter().map(|p| p.count).sum::<usize>();
        let id = self.params.last().unwrap().first + at;
        let name = self.vars[id].name.clone();
        let found = Diagnostic::error(format!("this closure can't give something that points at `{name}`"), span)
            .with_code("closure-gives")
            .with_note(format!("the `from` in the type of the closure doesn't list its parameter {}", at + 1));
        self.report(found);
    }

    /// The closure as a value: a pointer to a new struct, with a pointer to every place that its body uses.
    pub(super) fn value_of_closure(&mut self, ty: Type, used: Vec<UsedPlace>, span: Span) -> ExprInfo {
        let Type::Ref { mutable, inner } = &ty else {
            return ExprInfo::error();
        };
        let held = ExprInfo { ty: (**inner).clone(), ..self.held_by_closure(used) };
        let borrowed_vars = self.to_new_value(&held, *mutable, span);
        ExprInfo {
            ty,
            beyond_depth: Some(held.value_depth),
            value_depth: self.block_depth + 1,
            borrowed_vars,
            write_depth: usize::MAX,
            ..ExprInfo::error()
        }
    }

    /// Everything that a closure uses from outside, and how.
    fn used_places(&self, closure: &mut Around) -> Vec<UsedPlace> {
        let mut used = std::mem::take(&mut closure.used);
        // Whatever is only named still has to stay as it is.
        for (id, at) in std::mem::take(&mut closure.named) {
            if !used.iter().any(|(place, _, _)| place.root == Some(id)) {
                used.extend(self.variable(id).place.map(|place| (place, false, at)));
            }
        }
        used
    }

    /// The pointers to what a closure uses, as if a struct with all of them were written there.
    pub(super) fn held_by_closure(&mut self, used: Vec<UsedPlace>) -> ExprInfo {
        let mut held = ExprInfo { write_depth: usize::MAX, ..ExprInfo::error() };
        for (place, changes, span) in used {
            let root = place.root.unwrap();
            let flat = !self.contains_borrow(&self.vars[root].ty);
            for b in self.derive_place_borrows(&place, changes, flat, false, span) {
                push_borrow_unique(&mut held.borrowed_vars, b);
            }
            let of_place = ExprInfo { ty: self.vars[root].ty.clone(), ..self.variable(root) };
            let depth = place.place_depth.max(self.place_content_depth(&place, &of_place));
            held.value_depth = held.value_depth.max(depth);
        }
        held
    }

    /// A function, or a pointer to a variable with a function, that goes where the type `expected` wants a closure. The
    /// compiler makes a closure that only calls it, and that is gone at the end of the statement like any other.
    pub(super) fn becomes_closure(&self, expected: &Type, value: &mut ExprInfo, span: Span) {
        let Some((mutable, f)) = expected.in_sum().as_closure() else {
            return;
        };
        if value.ty.as_fn().is_none() || value.ty.as_closure().is_some() {
            return;
        }
        let held = ExprInfo {
            ty: Type::Fn(Box::new(f.clone())),
            borrowed_vars: std::mem::take(&mut value.borrowed_vars),
            ..ExprInfo::error()
        };
        *value = ExprInfo {
            ty: expected.in_sum().clone(),
            beyond_depth: Some(value.value_depth),
            value_depth: self.block_depth + 1,
            borrowed_vars: self.to_new_value(&held, mutable, span),
            diverges: value.diverges,
            // A function has no variables from outside that its result could lead to.
            gives: Some(Box::default()),
            ..ExprInfo::error()
        };
    }
}

/// True if there is a closure in `expr`, other than those that are called where they stand.
pub(super) fn is_in(expr: &Expr) -> bool {
    let mut found = 0;
    in_expr(expr, &mut |node| match node {
        Node::Expr(Expr { kind: ExprKind::Closure(_), .. }) => found += 1,
        Node::Expr(Expr { kind: ExprKind::Call { callee, .. }, .. }) if matches!(callee.kind, ExprKind::Closure(_)) => found -= 1,
        _ => {}
    });
    found > 0
}

/// The error for a value at `span` that points at a closure and is kept in a variable.
pub(super) fn kept(span: Span) -> Diagnostic {
    Diagnostic::error("this points at a closure that is gone at the end of the statement", span)
        .with_code("closure-place")
        .with_help("keep the closure itself instead: `let check = |x: int| x > 0`")
}

/// The error for a function at `span` that becomes a closure in a value of the type `ty`, which is kept in a variable.
pub(super) fn kept_function(ty: &Type, span: Span) -> Diagnostic {
    let found = Diagnostic::error("this `&fn(..)` can't be kept in a variable", span)
        .with_code("closure-place")
        .with_note("it is gone at the end of this statement".to_string());
    match ty.in_sum().as_closure() {
        Some((_, f)) => found.with_help(format!("keep the function itself, with the type `{}`", f)),
        None => found.with_help("keep the function itself, with a type like `fn(int) -> int`"),
    }
}

/// The error for `*f`, where `f` is a closure of the type `f`.
pub(super) fn has_to_be_called(mutable: bool, f: &Type, span: Span) -> Diagnostic {
    let pointer = if mutable { "&mut " } else { "&" };
    Diagnostic::error("the function behind a `&fn(..)` can only be called", span)
        .with_code("closure-place")
        .with_help(format!(
            "call it without the `*`, or write `{pointer}({f})` for a pointer to a variable that holds a function"
        ))
}

/// A pointer to the variable `target`.
fn whole(target: VarId, mutable: bool, span: Span) -> BorrowEntry {
    BorrowEntry {
        target,
        fields: Vec::new(),
        deep: false,
        flat: false,
        from_mut_reborrow: false,
        through: false,
        several: false,
        came_in: None,
        in_new: 0,
        new_value: None,
        held_in: None,
        only_mut: false,
        assumed: None,
        mutable,
        span,
    }
}

/// What the pointers in a parameter of the type `ty` point at when the function starts: something in the hidden variable
/// `data`. Each place with a pointer has an entry of its own.
pub(super) fn first_borrows(registry: &TypeRegistry, ty: &Type, data: VarId, span: Span) -> Vec<BorrowEntry> {
    // The path starts at what a pointer parameter points at. The pointers kept in any other parameter are one hop
    // further.
    let is_pointer = matches!(ty, Type::Ref { .. } | Type::StrView);
    let first_borrow = |(place, kept): (Vec<String>, Type)| BorrowEntry {
        fields: match is_pointer {
            true => Vec::new(),
            false => place.iter().map(String::as_str).chain([HOP]).map(str::to_string).collect(),
        },
        deep: !is_pointer,
        flat: match ty {
            Type::Ref { inner, .. } => !registry.contains_borrow(inner),
            other => *other == Type::StrView,
        },
        several: !is_pointer && registry.keeps_several_pointers(&kept),
        held_in: HeldIn::new(ty, place),
        ..whole(data, !registry.mut_ref_inner_types(&kept).is_empty(), span)
    };
    registry.pointer_places(ty).into_iter().map(first_borrow).collect()
}

/// The `|x|` of a closure.
pub(super) fn head_of(closure: &Closure, span: Span) -> Span {
    let last = closure.params.last().map(|p| p.ty.as_ref().map_or(p.name.span.end, |ty| ty.span.end));
    Span { end: last.unwrap_or(span.start + 1) + 1, ..span }
}
