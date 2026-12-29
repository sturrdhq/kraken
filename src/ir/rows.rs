//! Lists that a loop would look up again in every round: `c[i]`, `b[k]` and `self.weights` in
//! `for j in 0..n { c[i][j] += self.weights[j] * b[k][j] }`.
//!
//! If nothing in the loop changes which list that is, it is looked up once before the loop, and the loop uses it like a
//! variable. So its positions can be checked once before the loop too, and clang works on several items at once. If a check
//! fails, the ordinary loop runs, which looks up each item and stops where it always did.
//!
//! In C, each list in a loop gets a `restrict` pointer to its items. So if the loop writes into `m[i]` and also uses `m[k]`,
//! it is only taken if these are two lists: `i` and `k` are compared before it. If `m` is written and some row isn't known
//! before the loop, as in `m[i][j] = m[j][i]`, nothing changes for `m`.

use super::*;
use crate::ast::{Node, in_block, in_expr};

/// More lists than this in one loop aren't looked up before it.
const MOST_ROWS: usize = 6;

/// A loop that adds up whole numbers only looks up its lists if it has so many turns. Clang adds several at once and puts these
/// sums together after the loop, and the next loop has to wait for that.
const MANY_TURNS: u128 = 64;

/// One step from a variable to a list in it.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Field(String),
    /// The item at a variable plus a number, or only at a number. Nothing in the loop changes that variable.
    At(Option<LocalId>, i128),
}

/// Where a list is: `m[i - 1]` or `self.items`.
#[derive(Debug, Clone, PartialEq)]
struct Path {
    root: LocalId,
    steps: Vec<Step>,
}

/// A list that is looked up before the loop.
#[derive(Debug, Clone)]
pub(super) struct Row {
    path: Path,
    /// The pointer to it, which is a `&mut` if the loop writes into the list.
    pub(super) local: LocalId,
    /// How the loop uses its own variable to find items in it.
    pub(super) patterns: Vec<RawLoopIdxPat>,
}

/// A list that could be looked up before the loop.
struct Found {
    path: Path,
    ty: Type,
    /// Whether its items can be changed.
    can_change: bool,
    patterns: Vec<RawLoopIdxPat>,
}

/// `a.b[c]` as it is written: the variable, and what comes after it.
struct Written<'a> {
    root: &'a str,
    steps: Vec<WrittenStep<'a>>,
}

enum WrittenStep<'a> {
    Field(&'a str),
    At(&'a Expr),
}

/// A place in the body of the loop, as long as it goes: `m[i][j]` and not also the `m[i]` in it.
struct Mention<'a> {
    place: Written<'a>,
    /// False if the item is only read.
    may_change: bool,
    /// `m[i].len()` or `m.is_empty()`
    is_length: bool,
}

fn written(expr: &Expr) -> Option<Written<'_>> {
    let mut steps = Vec::new();
    let mut at = expr;
    let root = loop {
        at = match &at.kind {
            ExprKind::Ident(name) => break name,
            ExprKind::Unary { op: UnaryOp::Deref, expr } => expr,
            ExprKind::Field { object, field } => {
                steps.push(WrittenStep::Field(&field.name));
                object
            }
            ExprKind::Index { object, index } => {
                steps.push(WrittenStep::At(index));
                object
            }
            _ => return None,
        };
    };
    steps.reverse();
    Some(Written { root, steps })
}

/// All places in `body`. None if it has a closure, which can use and change what is around it. `may_change` says if a method
/// can change its object.
fn mentions<'a>(body: &'a Block, may_change: &dyn Fn(&Expr, &str) -> bool) -> Option<Vec<Mention<'a>>> {
    let mut found = Vec::new();
    let mut has_closure = false;
    // Expressions inside a longer place, and names of methods.
    let mut inside: HashSet<*const Expr> = HashSet::new();
    let mut changed: HashSet<*const Expr> = HashSet::new();
    let mut lengths: HashSet<*const Expr> = HashSet::new();
    in_block(body, &mut |node| {
        let expr = match node {
            Node::Stmt(Stmt { kind: StmtKind::Assign { target, .. }, .. }) => {
                changed.insert(target);
                return;
            }
            Node::Stmt(_) => return,
            Node::Expr(expr) => expr,
        };
        match &expr.kind {
            ExprKind::Closure(_) => has_closure = true,
            // An arm can have a name for a part of the value.
            ExprKind::Unary { op: UnaryOp::RefMut, expr }
            | ExprKind::When { scrutinee: expr, .. }
            | ExprKind::Let { value: expr, .. }
            | ExprKind::ElseBlock { expr, .. } => {
                changed.insert(&**expr);
            }
            ExprKind::Call { callee, args } => {
                if let Some((object, name)) = method_of(callee) {
                    // The name of the method is no field.
                    let mut at = &**callee;
                    while !std::ptr::eq(at, object) {
                        inside.insert(at);
                        let (ExprKind::Field { object, .. } | ExprKind::TypeArgs { object, .. } | ExprKind::Index { object, .. }) =
                            &at.kind
                        else {
                            unreachable!("`method_of` went the same way")
                        };
                        at = object;
                    }
                    if may_change(object, name) {
                        changed.insert(object);
                    } else if matches!(name, "len" | "is_empty") && args.is_empty() {
                        lengths.insert(object);
                    }
                }
            }
            _ => {}
        }
        if inside.contains(&std::ptr::from_ref(expr)) {
            // What is changed at the end of a place or by a method is the whole place.
            return;
        }
        let Some(place) = written(expr) else { return };
        let mut at = expr;
        while let ExprKind::Unary { op: UnaryOp::Deref, expr: next }
        | ExprKind::Field { object: next, .. }
        | ExprKind::Index { object: next, .. } = &at.kind
        {
            inside.insert(&**next);
            at = next;
        }
        let this = std::ptr::from_ref(expr);
        found.push(Mention { place, may_change: changed.contains(&this), is_length: lengths.contains(&this) });
    });
    (!has_closure).then_some(found)
}

fn behind_pointer(ty: &Type) -> &Type {
    if let Type::Ref { inner, .. } = ty { inner } else { ty }
}

/// What a loop and its body say about the names in it.
struct Around<'a> {
    /// The variable of the loop.
    it: &'a str,
    /// The second one in `for i, x in list`.
    item: Option<&'a str>,
    body: &'a Block,
}

impl<'a> Around<'a> {
    fn new(counted: &Counted<'a>, body: &'a Block) -> Self {
        let item = counted.item.as_ref().map(|item| item.name.name.as_str());
        Around { it: &counted.binding.name, item, body }
    }

    /// True if `name` is the same variable in the body as before the loop.
    fn is_from_outside(&self, name: &str) -> bool {
        name != self.it && self.item != Some(name) && !block_shadows_var(self.body, name)
    }
}

impl<'a> FnLowerer<'a> {
    /// The number that `index` is in every round, if it is a variable or a number, or a variable plus or minus a number.
    fn steady_position(&self, index: &Expr, around: Option<&Around>) -> Option<(Option<LocalId>, i128)> {
        let number = |expr: &Expr| match &expr.kind {
            ExprKind::Literal(Literal::Int { value, .. }) => i128::try_from(*value).ok().filter(|n| *n < i128::from(i32::MAX)),
            _ => None,
        };
        let variable = |expr: &Expr| {
            let ExprKind::Ident(name) = &expr.kind else { return None };
            let is_steady = |around: &Around| around.is_from_outside(name) && !self.may_change(&around.body.stmts, name);
            let (id, _) = self.lookup_var(name).filter(|_| around.is_none_or(is_steady))?;
            matches!(self.locals[id].ty, Type::Int(int) if int_type_max_u128(int).is_some()).then_some(id)
        };
        match &index.kind {
            ExprKind::Binary { op: BinaryOp::Add, left, right } => match (variable(left), number(right)) {
                (Some(id), Some(more)) => Some((Some(id), more)),
                _ => Some((Some(variable(right)?), number(left)?)),
            },
            ExprKind::Binary { op: BinaryOp::Sub, left, right } => Some((Some(variable(left)?), -number(right)?)),
            _ => variable(index).map(|id| (Some(id), 0)).or_else(|| number(index).map(|n| (None, n))),
        }
    }

    /// The path of these steps, if each position in it stays the same in the loop. Without `around`, the steps are in the
    /// body of a loop that was checked already.
    fn path(&self, root: LocalId, steps: &[WrittenStep], around: Option<&Around>) -> Option<Path> {
        let step = |step: &WrittenStep| match step {
            WrittenStep::Field(name) => Some(Step::Field((*name).to_string())),
            WrittenStep::At(index) => self.steady_position(index, around).map(|(id, more)| Step::At(id, more)),
        };
        Some(Path { root, steps: steps.iter().map(step).collect::<Option<_>>()? })
    }

    /// The type of what is at `path`, if only structs, lists and arrays lead to it. It can be behind a pointer. And whether it
    /// can be changed: not if there is a `&` on the way.
    fn type_at(&self, path: &Path) -> Option<(Type, bool)> {
        let mut can_change = true;
        let mut behind = |ty: Type| match ty {
            // One step goes through one pointer at most.
            Type::Ref { inner, .. } if matches!(*inner, Type::Ref { .. }) => None,
            Type::Ref { inner, mutable } => {
                can_change &= mutable;
                Some(*inner)
            }
            ty => Some(ty),
        };
        let mut ty = self.locals[path.root].ty.clone();
        for step in &path.steps {
            ty = match (step, behind(ty)?) {
                (Step::Field(name), Type::Struct(of)) if !self.registry.c_structs.contains(&of) => {
                    let fields = &self.registry.structs.get(&of)?.fields;
                    fields.iter().find(|(field, ..)| field == name)?.1.clone()
                }
                (Step::At(..), Type::List(item) | Type::Array(item, _)) => *item,
                _ => return None,
            };
        }
        behind(ty.clone())?;
        Some((ty, can_change))
    }

    /// The lists that this loop can look up before it starts.
    pub(super) fn plan_rows(&mut self, counted: &Counted, body: &Block) -> Vec<Row> {
        let around = Around::new(counted, body);
        // Most loops have nothing for this.
        let mut is_possible = false;
        in_block(body, &mut |node| {
            if let Node::Expr(Expr { kind: ExprKind::Index { object, .. }, .. }) = node {
                is_possible |= matches!(object.kind, ExprKind::Index { .. } | ExprKind::Field { .. });
            }
        });
        if !is_possible {
            return Vec::new();
        }
        let may_change = |object: &Expr, method: &str| self.method_may_change(object, method);
        let Some(mentions) = mentions(body, &may_change) else { return Vec::new() };

        let mut found: Vec<Found> = Vec::new();
        for Mention { place, .. } in &mentions {
            let Some((root, _)) = self.lookup_var(place.root).filter(|_| around.is_from_outside(place.root)) else { continue };
            let pattern = |step: &WrittenStep| match step {
                WrittenStep::At(index) => parse_raw_loop_idx_pat(index, around.it),
                WrittenStep::Field(_) => None,
            };
            // The first position that the loop changes is the one in the row.
            let Some((at, pattern)) = place.steps.iter().enumerate().find_map(|(at, step)| Some((at, pattern(step)?))) else {
                continue;
            };
            let Some(path) = self.path(root, &place.steps[..at], Some(&around)).filter(|path| !path.steps.is_empty()) else {
                continue;
            };
            if let Some(known) = found.iter_mut().find(|known| known.path == path) {
                known.patterns.push(pattern);
            } else if found.len() < MOST_ROWS
                && let Some((ty, can_change)) = self.type_at(&path)
                && matches!(behind_pointer(&ty), Type::List(_))
            {
                found.push(Found { path, ty, can_change, patterns: vec![pattern] });
            }
        }
        // Without one of them, its items are found in the old way, which can be a reason against another one.
        loop {
            let paths: Vec<Path> = found.iter().map(|row| row.path.clone()).collect();
            found.retain(|row| self.stays_one_list(row, &paths, &mentions, &around));
            if found.len() == paths.len() {
                break;
            }
        }
        // For these, clang on ARM takes two numbers of 64 bits at once, and ARM can't multiply those together. In the ordinary
        // loop, it writes out four rounds and sees that smaller numbers are enough, which takes less time with 64 items or more.
        let is_large = |ty: &Type| matches!(ty, Type::Int(int) if int.bits() == 64);
        let has_large = found.iter().any(|row| matches!(behind_pointer(&row.ty), Type::List(item) if is_large(item)));
        if cfg!(target_arch = "aarch64") && has_large && self.cuts_a_product(body) {
            return Vec::new();
        }
        let mut rows = Vec::new();
        for Found { path, ty, can_change, patterns } in found {
            let is_changed = |mention: &Mention| {
                mention.may_change
                    && mention.place.steps.len() > path.steps.len()
                    && self.lookup_var(mention.place.root).is_some_and(|(root, _)| root == path.root)
                    && self.path(path.root, &mention.place.steps[..path.steps.len()], Some(&around)).as_ref() == Some(&path)
            };
            let ty = match ty {
                Type::Ref { .. } => ty,
                ty => Type::make_ref(can_change && mentions.iter().any(is_changed), ty),
            };
            rows.push(Row { path, local: self.new_local("_row", ty), patterns });
        }
        rows
    }

    /// True for a loop with a product that is cut by `&` and a constant, as in `(sum + a[j] * m[i][j]) & 1023`.
    fn cuts_a_product(&self, body: &Block) -> bool {
        let is_constant = |expr: &Expr| match &expr.kind {
            ExprKind::Literal(Literal::Int { .. }) => true,
            ExprKind::Ident(name) => self.registry.consts.contains_key(name) && self.lookup_var(name).is_none(),
            _ => false,
        };
        let is_product = |node: Node| match node {
            Node::Expr(Expr { kind: ExprKind::Binary { op: BinaryOp::Mul, left, right }, .. }) => !is_constant(left) && !is_constant(right),
            _ => false,
        };
        let mut found = false;
        in_block(body, &mut |node| {
            if let Node::Expr(Expr { kind: ExprKind::Binary { op: BinaryOp::BitAnd, left, right }, .. }) = node
                && (is_constant(left) || is_constant(right))
            {
                in_expr(left, &mut |node| found |= is_product(node));
                in_expr(right, &mut |node| found |= is_product(node));
            }
        });
        found
    }

    /// True if nothing in the body can change which list is at `path`, and nothing can write to its items without the loop
    /// knowing it. `rows` are all lists that are looked up before the loop.
    fn stays_one_list(&self, row: &Found, rows: &[Path], mentions: &[Mention], around: &Around) -> bool {
        let path = &row.path;
        let depth = path.steps.len();
        let (mut may_change, mut is_unknown) = (false, false);
        for Mention { place, may_change: changes, is_length } in mentions {
            if self.lookup_var(place.root).is_none_or(|(root, _)| root != path.root) {
                continue;
            }
            let is_other_field = |(a, b): (&WrittenStep, &Step)| match (a, b) {
                (WrittenStep::Field(a), Step::Field(b)) => a != b,
                _ => false,
            };
            if place.steps.iter().zip(&path.steps).any(is_other_field) {
                continue;
            }
            if place.steps.len() <= depth {
                // The list itself, or something that it is in.
                if *is_length {
                    continue;
                }
                return false;
            }
            // `m[1..3][0]` is a row of `m` and not an item of `m[..]`.
            let is_part = |step: &WrittenStep| matches!(step, WrittenStep::At(Expr { kind: ExprKind::Range { .. }, .. }));
            if place.steps[..depth].iter().any(is_part) {
                return false;
            }
            may_change |= changes;
            is_unknown |= self.path(path.root, &place.steps[..depth], Some(around)).is_none_or(|found| !rows.contains(&found));
        }
        !(row.can_change && may_change && is_unknown)
    }

    /// Goes to `slow_bb` if the loop has too few turns to be worth the lookup of `rows` before it. `end` is the first number
    /// after the last turn, and it is above the start here.
    pub(super) fn check_turns(&mut self, rows: &[Row], body: &Block, counted: &Counted, (end, int): (LocalId, IntType), slow_bb: BlockId) {
        if rows.is_empty() || !self.adds_whole_numbers(body, counted) {
            return;
        }
        // With a start of at least 0, the number of turns fits into a size: a loop over numbers with 128 bits has no `rows`.
        let start = self.not_negative(counted.start_id, int, slow_bb);
        let end = self.as_size(end, int);
        let turns = self.compute(BinaryOp::Sub, end, start);
        let many = self.size(MANY_TURNS);
        self.go_on_if(BinaryOp::GtEq, turns, many, slow_bb);
    }

    /// True for a loop like `for j in 0..n { sum += m[i][j] }` with whole numbers.
    fn adds_whole_numbers(&self, body: &Block, counted: &Counted) -> bool {
        let around = Around::new(counted, body);
        let mut found = false;
        in_block(body, &mut |node| {
            let Node::Stmt(Stmt { kind: StmtKind::Assign { target, .. }, .. }) = node else { return };
            // The same number in each turn, as in `self.sum += x`, and not `m[i][j] += x`.
            found |= written(target).filter(|place| around.is_from_outside(place.root)).is_some_and(|place| {
                let path = self.lookup_var(place.root).and_then(|(root, _)| self.path(root, &place.steps, Some(&around)));
                path.and_then(|path| self.type_at(&path)).is_some_and(|(ty, _)| matches!(behind_pointer(&ty), Type::Int(_)))
            });
        });
        found
    }

    /// Looks up each of `rows`. Goes to `slow_bb` if one of them isn't there, or if the loop writes into one that can be the
    /// same as another one.
    pub(super) fn look_up_rows(&mut self, rows: &[Row], slow_bb: BlockId) {
        let positions: Vec<Vec<Option<LocalId>>> = rows.iter().map(|row| self.look_up_row(row, slow_bb)).collect();
        let is_changed = |row: &Row| matches!(self.locals[row.local].ty, Type::Ref { mutable: true, .. });
        let changed: Vec<bool> = rows.iter().map(is_changed).collect();
        for b in 1..rows.len() {
            for a in 0..b {
                let (left, right) = (&rows[a].path, &rows[b].path);
                if left.root != right.root || left.steps.len() != right.steps.len() || !(changed[a] || changed[b]) {
                    continue;
                }
                let mut pairs = left.steps.iter().zip(&right.steps);
                let Some(at) = pairs.position(|(a, b)| a != b) else { continue };
                match (&left.steps[at], &right.steps[at]) {
                    (Step::At(a, _), Step::At(b, _)) if a == b => {}
                    (Step::At(..), Step::At(..)) => {
                        let both = (positions[a][at], positions[b][at]);
                        let (Some(left), Some(right)) = both else { unreachable!("both are positions") };
                        self.go_on_if(BinaryOp::NotEq, left, right, slow_bb);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Looks up one of them, and gives the position in each step that has one.
    fn look_up_row(&mut self, row: &Row, slow_bb: BlockId) -> Vec<Option<LocalId>> {
        let mut place = IrPlace::Local(row.path.root);
        let mut ty = self.locals[row.path.root].ty.clone();
        let mut positions = Vec::new();
        for step in &row.path.steps {
            let (of, derefs) = match &ty {
                Type::Ref { inner, .. } => ((**inner).clone(), 1),
                ty => (ty.clone(), 0),
            };
            match step {
                Step::Field(name) => {
                    let Type::Struct(struct_name) = of else { unreachable!("`type_at` saw a struct here") };
                    let fields = &self.registry.structs[&struct_name].fields;
                    let field_idx = fields.iter().position(|(field, ..)| field == name).expect("`type_at` saw this field");
                    ty = fields[field_idx].1.clone();
                    place = IrPlace::Field {
                        base: Box::new(place),
                        struct_name,
                        field_name: name.clone(),
                        field_idx,
                        auto_deref_count: derefs,
                    };
                    positions.push(None);
                }
                Step::At(variable, more) => {
                    let list = match place {
                        IrPlace::Local(id) => id,
                        ref place => self.view_of_list(place.clone(), ty.clone()),
                    };
                    let len = self.length_of(list);
                    let index = self.position_below(len, *variable, *more, slow_bb);
                    let (Type::List(item) | Type::Array(item, _)) = of.clone() else {
                        unreachable!("`type_at` saw a list or an array here")
                    };
                    place = IrPlace::Index {
                        base: Box::new(place),
                        index,
                        elem_ty: (*item).clone(),
                        container_ty: of,
                        auto_deref_count: derefs,
                        bounds_elided: true,
                        at: Span::default(),
                    };
                    ty = *item;
                    positions.push(Some(index));
                }
            }
        }
        let dst = row.local;
        self.emit(match (&ty, &self.locals[dst].ty) {
            (Type::Ref { .. }, _) => IrInst::LoadPlace { dst, place },
            (_, Type::Ref { mutable, .. }) => IrInst::AddrOf { dst, place, mutable: *mutable },
            _ => unreachable!("a row is a pointer"),
        });
        positions
    }

    /// `variable + more`, or `more` alone. Goes to `slow_bb` if that isn't at least 0 and below `len`, or if it is another
    /// number in the type of the variable. Nothing here overflows: a number below 0 is larger than every length as a size.
    fn position_below(&mut self, len: LocalId, variable: Option<LocalId>, more: i128, slow_bb: BlockId) -> LocalId {
        let distance = self.size(more.unsigned_abs());
        let Some(variable) = variable else {
            self.go_on_if(BinaryOp::Lt, distance, len, slow_bb);
            return distance;
        };
        let Type::Int(int) = self.locals[variable].ty else { unreachable!("a position is a whole number") };
        let from = self.as_size(variable, int);
        if more < 0 {
            self.go_on_if(BinaryOp::GtEq, from, distance, slow_bb);
            let index = self.compute(BinaryOp::Sub, from, distance);
            self.go_on_if(BinaryOp::Lt, index, len, slow_bb);
            return index;
        }
        self.go_on_if(BinaryOp::Lt, from, len, slow_bb);
        if more == 0 {
            return from;
        }
        // A small type can be full before the list ends: 255 + 1 is 0 for a `u8`. A length always fits into 63 bits.
        let most = int_type_max_u128(int).unwrap_or(0);
        if most < i64::MAX as u128 {
            let last = self.size(most.saturating_sub(more.unsigned_abs()));
            self.go_on_if(BinaryOp::LtEq, from, last, slow_bb);
        }
        let left = self.compute(BinaryOp::Sub, len, from);
        self.go_on_if(BinaryOp::Lt, distance, left, slow_bb);
        self.compute(BinaryOp::Add, from, distance)
    }

    /// The list or array that `object[..]` is in. If it was looked up before the loop, that is the pointer to it.
    pub(super) fn lower_list_place(&mut self, object: &Expr) -> Option<(IrPlace, Type, bool)> {
        if let Some(row) = self.row_of(object) {
            return Some((IrPlace::Local(row), self.locals[row].ty.clone(), false));
        }
        self.lower_place_with_ty(object)
    }

    fn row_of(&self, object: &Expr) -> Option<LocalId> {
        if self.scopes.iter().all(|scope| scope.rows.is_empty()) {
            return None;
        }
        let place = written(object).filter(|place| !place.steps.is_empty())?;
        let (root, _) = self.lookup_var(place.root)?;
        let path = self.path(root, &place.steps, None)?;
        self.scopes.iter().flat_map(|scope| &scope.rows).find(|row| row.path == path).map(|row| row.local)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::lower_src;
    use super::MANY_TURNS;

    /// What the loops in `body` can use.
    const AROUND: &str = "
struct Cell {
    n: int
    fn look(&self) -> int { return self.n }
    fn len(&mut self) -> int { self.n += 1; return self.n }
}
struct Table {
    rows: [[int]]
    wide: [int]
    at: int
    fn move_on(&mut self) { self.at += 1 }
    fn len(&mut self) -> int { self.rows = [[1]]; return 1 }
}
fn touch(m: &mut [[int]]) { m.push([1]) }
fn add(x: &mut int) { *x += 1 }
fn main() {
    let mut m = [[1]]
    let mut t = Table(rows: [[1]], wide: [1], at: 0)
    let mut c = [[Cell(n: 1)]]
    let mut d = [[[1]]]
    let mut x = 0
    touch(&mut m)
    t.move_on()
    add(&mut x)
    print(f(&mut m, &[[1]], &mut c, &mut t, &mut d, 0, 0, 0, 0), t.len(), c[0][0].look(), c[0][0].len(), x)
}
fn f(m: &mut [[int]], b: &[[int]], c: &mut [[Cell]], t: &mut Table, d: &mut [[[int]]], i: int, k: int, u: u8, n: int) -> int {
    let mut sum = 0
    let mut y = i
    BODY
    y += 1
    return sum + y
}
";

    /// How many lists are looked up before the loop in `body`, and how many pairs of positions are compared there.
    fn found(body: &str) -> (usize, usize) {
        let ir = lower_src(&AROUND.replace("BODY", body)).format_ir();
        let f = &ir[ir.find("fn f(").expect("f")..];
        let f = &f[..f.find("\n}").expect("the end")];
        let looks_up = |line: &&str| {
            line.trim().split_once(" = &").is_some_and(|(to, place)| {
                let is_place = place.ends_with("/*unchecked*/]") || place.ends_with(".wide");
                // On the way to `d[i][k]`, the length of `d[i]` is needed, but none of its items is used through that.
                is_place && f.contains(&format!("{to}[%"))
            })
        };
        (f.lines().filter(looks_up).count(), f.matches(" != ").count())
    }

    #[test]
    fn a_list_that_stays_the_same_is_looked_up_once() {
        for (body, want) in [
            ("for j in 0..n { sum += m[i][j] }", (1, 0)),
            ("for j in 0..n { sum += m[2][j] }", (1, 0)),
            ("for j in 0..n { sum += t.wide[j] }", (1, 0)),
            ("for j in 0..n { sum += d[i][k][j] }", (1, 0)),
            ("for j in 0..n { m[i][j] += b[k][j] }", (2, 0)),
            ("for j in 1..n { sum += b[i - 1][j] + b[i][j - 1] + b[i + 1][j] }", (3, 0)),
            ("for j in 0..n { sum += b[u + 1][j] }", (1, 0)),
            // Which one it is stays the same, and another field changes.
            ("for j in 0..n { sum += t.rows[i][j]; t.at += 1 }", (1, 0)),
            ("for j in 0..n { sum += m[i][j] + m[i].len() as int; if sum > 9 { break } }", (1, 0)),
            // One of the two is written, so they have to be two lists.
            ("for j in 0..n { m[i][j] += m[k][j] }", (2, 1)),
            ("for j in 0..n { add(&mut m[i][j]); sum += m[k][j] }", (2, 1)),
            ("for j in 0..n { sum += c[i][j].len() + c[k][j].n }", (2, 1)),
            ("for j in 0..n { d[i][k][j] = d[k][i][j] }", (2, 1)),
            // Both are only read, or both are always two lists.
            ("for j in 0..n { sum += m[i][j] * m[k][j] }", (2, 0)),
            ("for j in 0..n { sum += c[i][j].look() + c[k][j].n }", (2, 0)),
            ("for j in 0..n { m[i][j] = m[i + 1][j] }", (2, 0)),
            // `m[j]` is another one in each round, but nothing is written.
            ("for j in 0..n { sum += m[i][j] + m[j][i] }", (1, 0)),
        ] {
            assert_eq!(found(body), want, "{body}");
        }
    }

    #[test]
    fn a_product_that_is_cut_stays_in_the_ordinary_loop_on_arm() {
        let on_arm = |rows| if cfg!(target_arch = "aarch64") { (0, 0) } else { rows };
        for (body, want) in [
            ("for j in 0..n { m[i][j] = (m[i][j] + t.wide[j] * b[k][j]) & 1023 }", on_arm((3, 0))),
            ("for j in 0..n { sum += 255 & (b[i][j] * b[k][j]) }", on_arm((2, 0))),
            ("for j in 0..n { m[i][j] += t.wide[j] * b[k][j] }", (3, 0)),
            ("for j in 0..n { m[i][j] = (m[i][j] * 7 + b[k][j]) & 1023 }", (2, 0)),
        ] {
            assert_eq!(found(body), want, "{body}");
        }
    }

    #[test]
    fn a_sum_of_whole_numbers_needs_many_turns() {
        for (body, is_sum) in [
            ("for j in 0..n { sum += m[i][j] }", true),
            ("for j in 0..n { if m[i][j] > 3 { t.at += 1 } }", true),
            ("for j in 0..n { m[k][j] += m[i][j] }", false),
            ("for j in 0..n { let mut sum = 1; sum += m[i][j]; m[k][j] = sum }", false),
        ] {
            let ir = lower_src(&AROUND.replace("BODY", body)).format_ir();
            let f = &ir[ir.find("fn f(").expect("f")..];
            assert_eq!(f[..f.find("\n}").expect("the end")].contains(&format!("Int({MANY_TURNS}, false, Usize)")), is_sum, "{body}");
        }
    }

    #[test]
    fn a_list_that_can_become_another_one_is_not() {
        for body in [
            // Another position.
            "for j in 0..n { sum += m[y][j]; y += 1 }",
            "for j in 0..n { sum += m[y][j]; add(&mut y) }",
            "for j in 0..n { let i = j; sum += m[i][j] }",
            "for j in 0..n { sum += t.rows[t.at][j]; t.at += 1 }",
            "for j in 0..n { sum += b[b[0][0]][j] }",
            // Another list at the same position.
            "for j in 0..n { touch(m); sum += m[i][j] }",
            "for j in 0..n { sum += m[i][j]; m[k] = [1] }",
            "for j in 0..n { sum += m[i][j]; m.push([1]) }",
            "for j in 0..n { sum += m[i][j]; m.swap(0, 1) }",
            "for j in 0..n { sum += m[i][j]; m[i].push(1) }",
            "for j in 0..n { sum += t.rows[i][j]; t.move_on() }",
            // A `len` of one's own can do anything.
            "for j in 0..n { sum += t.rows[i][j] + t.len() }",
            "for j in 0..n { let r = &mut m[k]; r.push(1); sum += m[i][j] }",
            "for j in 0..n { let more = |x: int| x + 1; sum += more(m[i][j]) }",
            // Something is written, and the loop doesn't know before it starts where the other items are.
            "for j in 0..n { m[i][j] += m[j][i] }",
            "for j in 0..n { m[i][j] += m[i * k][j] }",
            "for j in 0..n { m[j][0] = m[i][j] }",
        ] {
            assert_eq!(found(body), (0, 0), "{body}");
        }
    }
}
