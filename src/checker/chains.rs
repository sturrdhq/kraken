//! The functions of a list that take a closure: `filter`, `map`, `find`, `any`, `all` and `count`.
//!
//! A chain of them goes over the items one by one, so it is one loop. The first check only finds out the types. Then
//! `Chains` writes the loop that the chain stands for into the program, and that loop is checked and compiled:
//! ```text
//! users.filter(|u| u.age > 17).map(|u| u.name.copy())
//!
//! {
//!     let mut names: [str] = []
//!     for u in users {
//!         if !(|u| u.age > 17)(u) { continue }
//!         let name: str = (|u| u.name.copy())(u)
//!         names.push(name)
//!     }
//!     names
//! }
//! ```
//! So every rule for borrows, moves and closing comes from code that could also be written by hand. With another list
//! function, a `for` loop or `.len()` behind it, a chain needs no list at all.

use super::borrows::STILL_USED;
use super::generics::{Rewrite, is_known, type_to_expr, walk_block, walk_expr};
use super::short_json::wants_json;
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListFn {
    Filter,
    Map,
    Find,
    Any,
    All,
    Count,
    /// `.len()` and `.is_empty()` behind a `filter` or a `map`.
    Len,
    IsEmpty,
    /// `.sum()`, `.min()` and `.max()` behind one, for items that a loop can keep: numbers, `char` and `&str`.
    Total(TotalOp),
}

impl ListFn {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "filter" => Self::Filter,
            "map" => Self::Map,
            "find" => Self::Find,
            "any" => Self::Any,
            "all" => Self::All,
            "count" => Self::Count,
            _ => return None,
        })
    }

    /// Whether it gives a list, so that another one can go on with the items.
    fn is_step(self) -> bool {
        matches!(self, Self::Filter | Self::Map)
    }
}

/// What the first check found out about a call of a `ListFn`.
#[derive(Debug, Clone)]
pub(super) struct ListCall {
    op: ListFn,
    /// The type of the items of the list that it gives, or of what `find` looks for.
    item: Type,
    /// Whether the items are new values that a `map` made, and not in the list that the chain goes over.
    is_new: bool,
    /// Whether the closure gets a pointer to such a new value.
    by_pointer: bool,
    /// How many pointers there are in front of the list, and whether the first of them is a `&mut`.
    pointers: usize,
    by_mut: bool,
    room: Room,
    /// Whether the function is worked out before the loop. A closure, the name of a function and a parameter that is a
    /// closure are always the same, but `f` in `let mut f = double` can change.
    before_loop: bool,
}

/// How a `map` knows how many items there will be, so that its list never has to grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Room {
    Unknown,
    /// The list is a variable or a field, so its length can be read before the loop.
    OfPlace,
    /// It is a new value, which gets a name first.
    OfValue,
}

/// The methods of a text that give a list. A loop over one of them needs no list, so it has no length.
const PARTS_OF_TEXT: [&str; 2] = ["split", "lines"];

impl<'a> FnChecker<'a> {
    /// Checks `xs.filter(..)` and the others for the first time. None if `method` is something else.
    pub(super) fn check_list_fn(
        &mut self,
        method: &Ident,
        (object, recv): (&'a Expr, &ExprInfo),
        list: &Type,
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> Option<ExprInfo> {
        let (Type::List(item) | Type::Array(item, _)) = list else {
            return None;
        };
        let before = self.findings.list_calls.get(&object.span).filter(|call| call.op.is_step()).cloned();
        let total = TotalOp::method(&method.name).filter(|_| args.is_empty());
        let op = match (&method.name[..], &before) {
            ("len", Some(_)) if args.is_empty() => ListFn::Len,
            ("is_empty", Some(_)) if args.is_empty() => ListFn::IsEmpty,
            (_, Some(before)) if total.is_some() => {
                let op = total?;
                let fits = before.item.is_numeric() || op != TotalOp::Sum && matches!(before.item, Type::Char | Type::StrView);
                if !fits || !self.copies_item(&before.item, method.span.hidden(0)) {
                    return None;
                }
                ListFn::Total(op)
            }
            (name, _) => ListFn::of(name)?,
        };
        let pointers = std::iter::successors(Some(&recv.ty), |ty| match ty {
            Type::Ref { inner, .. } => Some(&**inner),
            _ => None,
        });
        let mut call = ListCall {
            op,
            item: (**item).clone(),
            is_new: before.as_ref().is_some_and(|call| call.is_new),
            by_pointer: false,
            pointers: pointers.count() - 1,
            by_mut: matches!(recv.ty, Type::Ref { mutable: true, .. }),
            room: Room::Unknown,
            before_loop: false,
        };
        let given = match op {
            ListFn::Len => Type::Int(IntType::Usize),
            ListFn::IsEmpty => Type::Bool,
            ListFn::Total(op) => op.result(&call.item, true),
            _ => self.check_item_fn(&mut call, method, (object.span, before.is_some()), args, expected, span)?,
        };
        if given.is_error() {
            return Some(ExprInfo::error());
        }
        if before.is_none() {
            call.room = match &object.kind {
                ExprKind::Call { callee, .. }
                    if matches!(&callee.kind, ExprKind::Field { field, .. } if PARTS_OF_TEXT.contains(&&field.name[..])) =>
                {
                    Room::Unknown
                }
                _ if is_simple(object) => Room::OfPlace,
                _ if recv.place.is_none() => Room::OfValue,
                _ => Room::Unknown,
            };
        }
        self.findings.list_calls.insert(span, call);
        Some(ExprInfo::primitive(given))
    }

    /// Finds out what the function gives for an item, and what the whole call gives.
    fn check_item_fn(
        &mut self,
        call: &mut ListCall,
        method: &Ident,
        (list, goes_on): (Span, bool),
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> Option<Type> {
        let name = &method.name;
        let [CallArg { name: None, value: f, .. }] = args else {
            let found = wrong_arguments(&format!(".{name}(f)"), args, span)
                .with_help(format!("give it a closure, such as `.{name}(|x| ..)`, or the name of a function"));
            self.report(found);
            self.check_args(args);
            return Some(Type::Error);
        };
        let copied = self.copies_item(&call.item, if goes_on { method.span.hidden(0) } else { list.hidden(0) });
        call.by_pointer = goes_on && call.is_new && !copied;
        let gets = match copied {
            true => call.item.clone(),
            false => Type::make_ref(false, call.item.clone()),
        };
        let wanted = match call.op {
            ListFn::Map => match expected.map(Type::in_sum) {
                Some(Type::List(item)) if is_known(item) => (**item).clone(),
                // Where a `Json` is needed, each `|u| ["id": u.id]` makes one too.
                Some(ty) if wants_json(ty) && matches!(f.kind, ExprKind::Closure(_)) => ty.clone(),
                _ => Type::Unknown,
            },
            _ => Type::Bool,
        };
        call.before_loop = match &f.kind {
            ExprKind::Closure(_) => false,
            ExprKind::Ident(name) => self.lookup_var(name).is_some_and(|id| self.vars[id].ty.as_closure().is_none()),
            _ => true,
        };
        let gives = self.result_of_item_fn(name, f, gets.clone(), wanted, &mut call.by_pointer);
        if gives.is_error() {
            return Some(Type::Error);
        }
        Some(match call.op {
            ListFn::Map => {
                (call.item, call.is_new) = (gives.clone(), true);
                Type::List(Box::new(gives))
            }
            ListFn::Filter | ListFn::Find => {
                if !call.is_new {
                    call.item = gets;
                }
                let item = Box::new(call.item.clone());
                if call.op == ListFn::Filter { Type::List(item) } else { Type::Optional(item) }
            }
            ListFn::Any | ListFn::All => Type::Bool,
            ListFn::Count | ListFn::Len | ListFn::IsEmpty | ListFn::Total(_) => Type::Int(IntType::Usize),
        })
    }

    /// The type that `f` gives for an item of the type `gets`. The real check comes later, so for a mistake that it finds
    /// as well, any type will do. A function can also take a pointer to an item that is copied.
    fn result_of_item_fn(&mut self, name: &str, f: &'a Expr, gets: Type, wanted: Type, by_pointer: &mut bool) -> Type {
        let is_map = wanted == Type::Unknown;
        if let ExprKind::Closure(closure) = &f.kind {
            let shape = Type::make_ref(true, Type::Fn(Box::new(FnType::of_closure(vec![gets], wanted.clone()))));
            let before = self.diagnostics.len();
            let info = self.check_closure(closure, Some(&shape), f.span);
            let gives = match info.ty.as_closure() {
                Some((_, f)) => f.return_type.clone(),
                None => return Type::Error,
            };
            if is_known(&gives) {
                return gives;
            }
            if self.diagnostics.len() == before {
                let found = Diagnostic::error(format!("nothing says what type `{name}` gives here"), f.span)
                    .with_code("closure-gives")
                    .with_help("give the value a name with a type in the closure, such as `let y: int? = none`");
                self.report(found);
            }
            return Type::Error;
        }
        let info = self.check_expr(f, None);
        if info.ty.is_error() {
            return Type::Error;
        }
        let Some(function) = info.ty.as_fn() else {
            let found = Diagnostic::error(format!("`{name}` needs a closure or a function, found `{}`", info.ty), f.span)
                .with_code("type-mismatch")
                .with_help(match name {
                    "find" => "`find` looks for an item with a closure: `find(|x| ..)`. The place of a value is `index_of(..)`".into(),
                    _ => format!("write `{name}(|x| ..)`"),
                });
            self.report(found);
            return Type::Error;
        };
        let simple = matches!(f.kind, ExprKind::Ident(_));
        let problem = if function.params.len() != 1 {
            let takes = if function.params.len() == 1 { "" } else { "s" };
            Some((format!("this function has {} parameter{takes}, but it gets 1 item", function.params.len()), "closure-params"))
        } else if function.error_type.is_some() {
            Some((format!("this function can fail, but `{name}` doesn't expect an error"), "unhandled-error"))
        } else if function.return_type == Type::Void {
            Some((format!("this function gives nothing, but `{name}` needs a value"), "closure-gives"))
        } else if !simple && info.ty.as_closure().is_some() {
            Some((format!("`{name}` needs the closure itself, or the name of a function"), "closure-place"))
        } else {
            None
        };
        if let Some((message, code)) = problem {
            let mut found = Diagnostic::error(message, f.span).with_code(code);
            if let ("closure-params", ExprKind::Ident(function)) = (code, &f.kind) {
                found = self.or_in_closure(found, function, f.span);
            }
            if code == "unhandled-error" {
                found = found.with_help(format!("handle the error in a closure: `{name}(|x| f(x) else ..)`"));
            }
            self.report(found);
            return Type::Error;
        }
        *by_pointer |= function.params[0] == Type::make_ref(false, gets);
        if is_map { function.return_type.clone() } else { wanted }
    }

    /// Notes that a `for` loop goes over what the chain at `iter` gives, so that it needs no list for that.
    pub(super) fn goes_over_chain(&mut self, iter: Span) {
        let Some(call) = self.findings.list_calls.get(&iter).filter(|call| call.op.is_step()) else {
            return;
        };
        let (item, is_new) = (call.item.clone(), call.is_new);
        let by_pointer = !self.copies_item(&item, iter) && is_new;
        self.findings.chain_loops.insert(iter, by_pointer);
    }

    /// Checks a closure that is called right where it stands, which only `Chains` writes. Its body is an ordinary part of
    /// the loop around it. Only `return` and `fail` mean something else, and it can't give away what is outside.
    ///
    /// The name of its argument is a hidden variable that points at everything the closure uses. It is there until the end
    /// of the round, so nothing that comes after the closure can change that, or read what the closure changes.
    pub(super) fn check_closure_here(
        &mut self,
        callee: &'a Expr,
        closure: &'a Closure,
        args: &'a [CallArg],
        expected: Option<&Type>,
    ) -> ExprInfo {
        let mut items = Vec::new();
        for arg in args {
            let mut item = self.check_expr(&arg.value, None);
            self.needs_value(&mut item, &arg.value);
            self.consume_value(&item, arg.span);
            items.push(item);
        }
        let types: Vec<Type> = items.iter().map(|item| item.ty.clone()).collect();
        let head = closures::head_of(closure, callee.span);
        let wanted = FnType::of_closure(types, expected.cloned().unwrap_or(Type::Unknown));
        if !self.check_closure_params(closure, &wanted, head) {
            return ExprInfo::error();
        }
        let uses = args.first().and_then(|arg| arg.name.as_ref()).and_then(|name| self.lookup_var(&name.name));
        let depth = self.block_depth;
        let first_var = self.vars.len();
        self.push_scope();
        for (param, item) in closure.params.iter().zip(items) {
            let (ty, value_depth, write_depth) = (item.ty.clone(), item.value_depth, item.write_depth);
            let holds = self.pointers_in(item);
            self.define_var(&param.name, ty, false, value_depth, write_depth, holds);
        }
        let before = self.diagnostics.len();
        let (used, gives) = self.check_closure_once(closure, &wanted, (first_var, depth), head);
        self.pop_scope();
        if let Some(id) = uses {
            self.vars[id].holds_borrows = self.held_by_closure(used).borrowed_vars;
        }
        let Some((ty, gives)) = gives else {
            return ExprInfo::never();
        };
        if self.diagnostics.len() > before {
            return ExprInfo::error();
        }
        let f = FnType { return_type: ty.clone(), ..wanted };
        self.findings.expr_types.insert(callee.span, Type::make_ref(true, Type::Fn(Box::new(f))));
        ExprInfo {
            ty,
            value_depth: gives.depth,
            write_depth: gives.write_depth,
            borrowed_vars: gives.borrows,
            ..ExprInfo::error()
        }
    }
}

/// True if it makes no difference how often `expr` is worked out.
fn is_simple(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(_) | ExprKind::Literal(_) => true,
        ExprKind::Field { object, .. } | ExprKind::Unary { op: UnaryOp::Deref, expr: object } => is_simple(object),
        ExprKind::Index { object, index } => is_simple(object) && is_simple(index),
        _ => false,
    }
}

/// Puts a loop in the place of each chain, see above.
pub(super) struct Chains<'c> {
    calls: HashMap<Span, ListCall>,
    /// The `for` loops over a chain, and whether their variable is a pointer to a new value.
    loops: HashMap<Span, bool>,
    /// The chains so far, by the place of the whole expression. A function after it takes the chain from here.
    made: HashMap<Span, Chain>,
    places: &'c mut Places,
}

/// For each list function, where its name starts, the name, and the place of the whole chain. A hidden place in the loop
/// starts there too.
pub(super) type Places = HashMap<usize, (String, Span)>;

#[derive(Clone)]
struct Chain {
    list: Expr,
    steps: Vec<Step>,
}

#[derive(Clone)]
struct Step {
    call: ListCall,
    name: Ident,
    f: Option<Expr>,
}

/// What a loop does with the items at the end.
enum End<'e> {
    /// The last function in the chain says what.
    Function,
    /// The body of a `for` loop, and its variable, which can be a pointer to the item.
    Loop(&'e Ident, Block, bool),
}

impl<'c> Chains<'c> {
    pub(super) fn new(calls: HashMap<Span, ListCall>, loops: HashMap<Span, bool>, places: &'c mut Places) -> Self {
        Self { calls, loops, made: HashMap::new(), places }
    }
}

impl Rewrite for Chains<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        let Some(call) = self.calls.get(&expr.span) else {
            return;
        };
        let ExprKind::Call { callee, args } = &mut expr.kind else {
            return;
        };
        let ExprKind::Field { object, field } = &mut callee.kind else {
            return;
        };
        let mut chain = self.made.remove(&object.span).unwrap_or_else(|| Chain {
            list: std::mem::replace(object, Expr { kind: ExprKind::Literal(Literal::None), span: object.span }),
            steps: Vec::new(),
        });
        chain.steps.push(Step { call: call.clone(), name: field.clone(), f: args.pop().map(|arg| arg.value) });
        let places = chain.steps.iter().map(|step| (step.name.span.start, (step.name.name.clone(), expr.span)));
        self.places.extend(places);
        expr.kind = ExprKind::Block(chain.clone().written_out(End::Function, expr.span));
        if call.op.is_step() {
            self.made.insert(expr.span, chain);
        }
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        let StmtKind::For { binding, value: None, iter, body } = &mut stmt.kind else {
            return;
        };
        let Some(by_pointer) = self.loops.get(&iter.span) else {
            return;
        };
        let Some(chain) = self.made.remove(&iter.span) else {
            return;
        };
        let body = Block { stmts: std::mem::take(&mut body.stmts), span: body.span };
        let block = chain.written_out(End::Loop(binding, body, *by_pointer), stmt.span);
        let expr = Expr { kind: ExprKind::Block(block), span: stmt.span };
        stmt.kind = StmtKind::Expr { expr, has_semi: true };
    }
}

/// The programs run on the same kind of processor as the compiler.
const IS_X86: bool = cfg!(target_arch = "x86_64");

impl Chain {
    fn written_out(self, end: End, span: Span) -> Block {
        let name = self.steps[0].name.span;
        let last = self.steps.last().unwrap().clone();
        let mut new = Writer { name, count: 9 };
        let item = |number: usize| format!("the item{}", mark(name, number));
        let (list, result) = (format!("the list{}", mark(name, 0)), format!("the result{}", mark(name, 0)));
        // For `min` and `max`.
        let (best, is_some) = (format!("the best{}", mark(name, 0)), format!("the first is there{}", mark(name, 0)));

        // The list, as the loop goes over it.
        let first = &self.steps[0].call;
        let place = self.list.span.hidden(0);
        let mut over = self.list;
        // The same list a second time, for its length.
        let mut list_again = over.clone();
        walk_expr(&mut list_again, &mut Again);
        if first.pointers > 1 || first.by_mut {
            for _ in 0..first.pointers {
                over = new.unary(UnaryOp::Deref, over);
            }
            over = new.unary(UnaryOp::Ref, over);
        }
        let mut before = Vec::new();
        let only_maps = self.steps.iter().all(|step| step.call.op == ListFn::Map);
        let collects = matches!(end, End::Function) && last.call.op.is_step();
        let mut length = None;
        if collects && only_maps && first.room != Room::Unknown {
            if first.room == Room::OfValue {
                before.push(new.let_(false, &list, None, over));
                over = new.ident(&list);
                list_again = new.ident(&list);
            }
            length = Some(new.method(list_again, "len", Vec::new()));
        }

        // What there is before the first item.
        let usize_ = Type::Int(IntType::Usize);
        let zero = || ExprKind::Literal(Literal::Int { value: 0, suffix: None });
        let flag = |is: bool| ExprKind::Literal(Literal::Bool(is));
        // The best number of what a filter lets through. ARM is fastest with a number for each item, and the one to start
        // with stands for an item that the filter leaves out. Then clang takes several at once, if the numbers that were let
        // through are counted. x86-64 is faster with a jump.
        let has_filter = self.steps.iter().any(|step| step.call.op == ListFn::Filter);
        let is_best = matches!((&end, last.call.op), (End::Function, ListFn::Total(TotalOp::Min | TotalOp::Max)));
        let is_filtered = is_best && has_filter && last.call.item.is_numeric();
        let is_counted = is_filtered && !IS_X86;
        let start = match (&end, last.call.op) {
            (End::Loop(..), _) => None,
            (_, ListFn::Filter | ListFn::Map) => {
                Some((Type::List(Box::new(last.call.item.clone())), ExprKind::List(Vec::new())))
            }
            (_, ListFn::Find) => Some((Type::Optional(Box::new(last.call.item.clone())), ExprKind::Literal(Literal::None))),
            (_, ListFn::Count | ListFn::Len) => Some((usize_, zero())),
            (_, ListFn::Any) => Some((Type::Bool, flag(false))),
            (_, ListFn::All | ListFn::IsEmpty) => Some((Type::Bool, flag(true))),
            (_, ListFn::Total(TotalOp::Sum)) => Some((last.call.item.clone(), new.start_of(None, &last.call.item))),
            (_, ListFn::Total(op)) => {
                let item = last.call.item.clone();
                let start = new.start_of(Some(op), &item);
                let (start, no) = (new.expr(start), new.expr(if is_counted { zero() } else { flag(false) }));
                let ty = if is_counted { usize_ } else { Type::Bool };
                before.extend([new.let_(true, &best, Some(item.clone()), start), new.let_(true, &is_some, Some(ty), no)]);
                Some((Type::Optional(Box::new(item)), ExprKind::Literal(Literal::None)))
            }
        };
        let has_result = start.is_some();
        if let Some((ty, value)) = start {
            let value = new.expr(value);
            before.push(new.let_(true, &result, Some(ty), value));
        }
        if let Some(length) = length {
            let target = new.ident(&result);
            let reserve = new.method(target, "reserve", vec![length]);
            before.push(new.stmt(StmtKind::Expr { expr: reserve, has_semi: true }));
        }

        // The closures of one chain and the body of the loop behind it take turns. Each of them needs what it uses again for
        // the next item.
        let closures = self.steps.iter().filter(|step| matches!(&step.f, Some(f) if matches!(f.kind, ExprKind::Closure(_))));
        let holds = closures.count() > usize::from(matches!(end, End::Function));
        let mut used = Vec::new();
        let mut round = Vec::new();
        let mut at = 0;
        // `outside` is what comes before each `if` of a filter.
        let (mut first_in_round, mut outside) = (Vec::new(), Vec::new());
        for (number, step) in self.steps.into_iter().enumerate() {
            new.name = step.name.span;
            let Some(f) = step.f else { continue };
            let mut uses = None;
            let f = match f.kind {
                ExprKind::Closure(_) if holds => {
                    let variables = format!("{OF_CLOSURE}{}{}", step.name.name, mark(name, number));
                    let start = new.expr(flag(false));
                    let variable = new.let_(true, &variables, None, start);
                    if is_filtered { &mut first_in_round } else { &mut round }.push(variable);
                    uses = Some(new.name(&variables));
                    used.push(variables);
                    f
                }
                _ if step.call.before_loop => {
                    let function = format!("the function{}", mark(name, number));
                    before.push(new.let_(false, &function, None, f));
                    new.ident(&function)
                }
                _ => f,
            };
            let mut given = new.ident(&item(at));
            if step.call.by_pointer {
                given = new.unary(UnaryOp::Ref, given);
            }
            let given = CallArg { name: uses, span: f.span, value: given };
            let called = new.expr(ExprKind::Call { callee: Box::new(f), args: vec![given] });
            match step.call.op {
                ListFn::Map => {
                    at += 1;
                    round.push(new.let_(false, &item(at), Some(step.call.item), called));
                }
                ListFn::Filter if is_counted => outside.push((std::mem::take(&mut round), called)),
                ListFn::Filter => {
                    let not = new.unary(UnaryOp::Not, called);
                    let next = new.stmt(StmtKind::Continue);
                    round.push(new.if_(not, vec![next]));
                }
                op => {
                    let cond = if op == ListFn::All { new.unary(UnaryOp::Not, called) } else { called };
                    let mut then = Vec::new();
                    if op == ListFn::Count {
                        then.push(new.add_one(&result));
                    } else {
                        let value = match op {
                            ListFn::Find => new.ident(&item(at)),
                            _ => new.expr(flag(op == ListFn::Any)),
                        };
                        then.push(new.assign(&result, value));
                        then.push(new.stmt(StmtKind::Break));
                    }
                    round.push(new.if_(cond, then));
                }
            }
        }
        let mut body_span = new.at();
        match end {
            End::Loop(binding, mut body, by_pointer) => {
                walk_block(&mut body, &mut BeforeContinue { new: &mut new, used: &used });
                let mut value = new.ident(&item(at));
                if by_pointer {
                    value = new.unary(UnaryOp::Ref, value);
                }
                round.push(new.stmt(StmtKind::Let { mutable: false, name: binding.clone(), ty: None, value }));
                round.extend(body.stmts);
                body_span = body.span;
            }
            End::Function => match last.call.op {
                ListFn::Filter | ListFn::Map => {
                    let value = new.ident(&item(at));
                    let target = new.ident(&result);
                    let push = new.method(target, "push", vec![value]);
                    round.push(new.stmt(StmtKind::Expr { expr: push, has_semi: true }));
                }
                ListFn::Len => round.push(new.add_one(&result)),
                ListFn::Total(TotalOp::Sum) => {
                    let (target, value) = (new.ident(&result), new.ident(&item(at)));
                    round.push(new.stmt(StmtKind::Assign { target, op: AssignOp::AddAssign, value }));
                }
                ListFn::Total(op) => {
                    let value = new.ident(&item(at));
                    let yes = new.expr(flag(true));
                    if last.call.item.is_numeric() {
                        // The best number so far starts with one that no item can be worse than. So clang can take
                        // several items at once.
                        let mut value = value;
                        if is_counted {
                            let let_through = format!("the number{}", mark(name, 0));
                            round.extend([new.assign(&let_through, value), new.add_one(&is_some)]);
                            while let Some((before_filter, is_through)) = outside.pop() {
                                let then = std::mem::replace(&mut round, before_filter);
                                round.push(new.if_(is_through, then));
                            }
                            let start = new.start_of(Some(op), &last.call.item);
                            let start = new.expr(start);
                            first_in_round.push(new.let_(true, &let_through, Some(last.call.item.clone()), start));
                            value = new.ident(&let_through);
                        } else if is_filtered {
                            let (there, first) = (new.ident(&is_some), new.ident(&item(at)));
                            let is_first = new.unary(UnaryOp::Not, there);
                            let next = new.stmt(StmtKind::Continue);
                            let then = vec![new.assign(&best, first), new.assign(&is_some, yes), next];
                            round.push(new.if_(is_first, then));
                        } else {
                            round.push(new.assign(&is_some, yes));
                        }
                        let so_far = new.ident(&best);
                        let better = new.method(so_far, op.name(), vec![value]);
                        let mut better = new.assign(&best, better);
                        // x86-64 needs several instructions for the better one of two floats, and a new best one is rare.
                        if IS_X86 && matches!(last.call.item, Type::Float(_)) {
                            let sign = if op == TotalOp::Min { BinaryOp::Lt } else { BinaryOp::Gt };
                            let (so_far, new_one) = (new.ident(&best), new.ident(&item(at)));
                            let stays = new.binary(sign, so_far, new_one);
                            let changes = new.unary(UnaryOp::Not, stays);
                            better = new.if_(changes, vec![better]);
                        }
                        round.push(better);
                    } else {
                        let sign = if op == TotalOp::Min { BinaryOp::Lt } else { BinaryOp::Gt };
                        let (there, new_one, so_far) = (new.ident(&is_some), new.ident(&item(at)), new.ident(&best));
                        let is_first = new.unary(UnaryOp::Not, there);
                        let is_better = new.binary(sign, new_one, so_far);
                        let cond = new.binary(BinaryOp::Or, is_first, is_better);
                        let then = vec![new.assign(&best, value), new.assign(&is_some, yes)];
                        round.push(new.if_(cond, then));
                    }
                }
                ListFn::IsEmpty => {
                    let value = new.expr(flag(false));
                    round.push(new.assign(&result, value));
                    round.push(new.stmt(StmtKind::Break));
                }
                _ => {}
            },
        }
        round.extend(new.reads(&used));
        round.splice(..0, first_in_round);
        // The check of generic code notes by this place whether the items are copied.
        over.span = place;
        let body = Block { stmts: round, span: body_span };
        let binding = Ident { name: item(0), span: name };
        before.push(new.stmt(StmtKind::For { binding, value: None, iter: over, body }));
        if matches!((has_result, last.call.op), (true, ListFn::Total(TotalOp::Min | TotalOp::Max))) {
            let (mut cond, value) = (new.ident(&is_some), new.ident(&best));
            if is_counted {
                let none = new.expr(zero());
                cond = new.binary(BinaryOp::Gt, cond, none);
            }
            let then = vec![new.assign(&result, value)];
            before.push(new.if_(cond, then));
        }
        if has_result {
            let expr = new.ident(&result);
            before.push(new.stmt(StmtKind::Expr { expr, has_semi: false }));
        }
        Block { stmts: before, span }
    }
}

/// A `continue` in the body of a loop goes on with the next item, as the end of the body does. So what the closures use is
/// still needed there, too.
struct BeforeContinue<'w> {
    new: &'w mut Writer,
    used: &'w [String],
}

impl Rewrite for BeforeContinue<'_> {
    fn block(&mut self, stmts: &mut Vec<Stmt>) {
        for i in (0..stmts.len()).rev() {
            if matches!(stmts[i].kind, StmtKind::Continue) {
                stmts.splice(i..i, self.new.reads(self.used));
            }
        }
    }

    /// The `continue` of a loop or a closure in there belongs to that one.
    fn goes_into_loops(&self) -> bool {
        false
    }
}

/// Gives a copy of an expression places of its own. Messages still show the ones where it is written.
struct Again;

impl Rewrite for Again {
    fn expr(&mut self, expr: &mut Expr) {
        if !expr.span.is_hidden() {
            expr.span = expr.span.hidden(1);
        }
    }
}

/// Makes the parts of a loop. Each has a place of its own, because that is how the checker and the IR tell them apart.
struct Writer {
    name: Span,
    count: usize,
}

impl Writer {
    fn at(&mut self) -> Span {
        self.count += 1;
        self.name.hidden(self.count)
    }

    fn expr(&mut self, kind: ExprKind) -> Expr {
        Expr { kind, span: self.at() }
    }

    fn stmt(&mut self, kind: StmtKind) -> Stmt {
        Stmt { kind, span: self.at() }
    }

    fn name(&mut self, name: &str) -> Ident {
        Ident { name: name.to_string(), span: self.at() }
    }

    fn ident(&mut self, name: &str) -> Expr {
        self.expr(ExprKind::Ident(name.to_string()))
    }

    fn unary(&mut self, op: UnaryOp, expr: Expr) -> Expr {
        self.expr(ExprKind::Unary { op, expr: Box::new(expr) })
    }

    fn binary(&mut self, op: BinaryOp, left: Expr, right: Expr) -> Expr {
        self.expr(ExprKind::Binary { left: Box::new(left), op, right: Box::new(right) })
    }

    /// The first value of a sum, or the number that every other one is smaller (`min`) or larger than. For floats that is a
    /// nan, which `min` and `max` leave out.
    fn start_of(&mut self, op: Option<TotalOp>, item: &Type) -> ExprKind {
        let int = |value: u128| ExprKind::Literal(Literal::Int { value, suffix: None });
        let zero = || ExprKind::Literal(Literal::Float { value: 0.0, single: 0.0, suffix: None });
        match (op, item) {
            (None | Some(TotalOp::Sum), Type::Float(_)) => zero(),
            (_, Type::Float(_)) => {
                let (a, b) = (self.expr(zero()), self.expr(zero()));
                self.binary(BinaryOp::Div, a, b).kind
            }
            (Some(TotalOp::Min), Type::Int(ty)) => int(ty.max_unsigned()),
            (Some(TotalOp::Max), Type::Int(ty)) if ty.is_signed() => {
                let least = self.expr(int(ty.max_neg_magnitude()));
                self.unary(UnaryOp::Neg, least).kind
            }
            (_, Type::Char) => ExprKind::Literal(Literal::Char('\0')),
            (_, Type::StrView) => ExprKind::Literal(Literal::Str(String::new())),
            _ => int(0),
        }
    }

    fn method(&mut self, object: Expr, name: &str, args: Vec<Expr>) -> Expr {
        let field = self.name(name);
        let callee = Box::new(self.expr(ExprKind::Field { object: Box::new(object), field }));
        let args = args.into_iter().map(|value| CallArg { name: None, span: value.span, value }).collect();
        self.expr(ExprKind::Call { callee, args })
    }

    fn let_(&mut self, mutable: bool, name: &str, ty: Option<Type>, value: Expr) -> Stmt {
        let name = self.name(name);
        let ty = ty.map(|ty| type_to_expr(&ty, self.at()));
        self.stmt(StmtKind::Let { mutable, name, ty, value })
    }

    fn assign(&mut self, target: &str, value: Expr) -> Stmt {
        let target = self.ident(target);
        self.stmt(StmtKind::Assign { target, op: AssignOp::Assign, value })
    }

    /// Statements that read these variables, and do nothing else.
    fn reads(&mut self, names: &[String]) -> Vec<Stmt> {
        let reads = names.iter().map(|name| {
            let expr = self.ident(name);
            self.stmt(StmtKind::Expr { expr, has_semi: true })
        });
        reads.collect()
    }

    fn add_one(&mut self, target: &str) -> Stmt {
        let target = self.ident(target);
        let value = self.expr(ExprKind::Literal(Literal::Int { value: 1, suffix: None }));
        self.stmt(StmtKind::Assign { target, op: AssignOp::AddAssign, value })
    }

    fn if_(&mut self, cond: Expr, then: Vec<Stmt>) -> Stmt {
        let then_branch = Block { stmts: then, span: self.at() };
        let expr = self.expr(ExprKind::If { cond: Box::new(cond), then_branch, else_branch: None });
        self.stmt(StmtKind::Expr { expr, has_semi: false })
    }
}

/// What makes the names in one chain different from those of a chain in it. No name in a program has these signs, and
/// `without_marks` takes them out of messages.
fn mark(name: Span, number: usize) -> String {
    format!("#{}.{number}#", name.start)
}

/// How the variables begin that hold what a closure uses. After that comes the name of the list function.
const OF_CLOSURE: &str = "the closure of ";

/// Mistakes in a chain can be about the variables and the places that `Chains` adds.
pub(super) fn name_the_chains(found: Vec<Diagnostic>, places: &Places) -> Vec<Diagnostic> {
    let mut out: Vec<Diagnostic> = Vec::new();
    for mut d in found {
        // The block that `Chains` writes has the place of the chain itself.
        let chain = match d.span.is_hidden() {
            true => places.get(&d.span.start),
            false => places.values().find(|(_, chain)| *chain == d.span),
        };
        if let Some((function, chain)) = chain {
            // What is wrong in the closure or the list comes first, and then this only follows from it.
            if out.iter().any(|d| chain.start <= d.span.start && d.span.end <= chain.end) {
                continue;
            }
            if matches!(d.code, Some("block-borrows-local" | "short-lived-store")) {
                let message = format!("the result of `{function}` would point into a value that is gone by then");
                d = Diagnostic::error(message, d.span)
                    .with_code("chain-points-into-nothing")
                    .with_help("give that value a name in a line before this one, or copy what you need from it");
            }
        }
        d.each_place(|span| *span = span.shown());
        let labels = d.labels.iter_mut().map(|label| &mut label.message);
        let texts = std::iter::once(&mut d.message).chain(labels).chain(&mut d.notes).chain(&mut d.help);
        texts.for_each(without_marks);
        let closure = d.help.as_ref().and_then(|help| help.split(OF_CLOSURE).nth(1)?.split('`').next());
        if let Some(function) = closure {
            let help = format!("`{function}` runs this closure for each item, so the closure needs it until the last one");
            for label in d.labels.iter_mut().filter(|label| label.message == STILL_USED) {
                label.message = "needed again for the next item".to_string();
            }
            d.help = Some(help);
        }
        out.push(d);
    }
    out
}

fn without_marks(text: &mut String) {
    let is_mark = |part: &str| part.contains('.') && part.chars().all(|c| c.is_ascii_digit() || c == '.');
    let parts: Vec<&str> = text.split('#').collect();
    if parts.iter().any(|part| is_mark(part)) {
        let mut out = parts[0].to_string();
        for pair in parts.windows(2) {
            if !is_mark(pair[1]) {
                let sign = if is_mark(pair[0]) { "" } else { "#" };
                out = out + sign + pair[1];
            }
        }
        *text = out;
    }
}
