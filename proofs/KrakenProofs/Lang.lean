import KrakenProofs.Value
/-!
# The language and how it runs

A small version of Kraken where every step has a name. `exec` runs a program and reports a `fault`
for every memory mistake: using a freed or moved value, following a stale pointer, or freeing a
buffer twice. An index out of range is a clean `stop`.
-/

namespace Kraken

/-- A variable, or what a pointer variable points at. -/
inductive Place
  | var (x : Nat)
  | deref (r : Nat)
  deriving DecidableEq, Repr

/-- The variable a place starts from. -/
def Place.base : Place → Nat
  | .var x => x
  | .deref r => r

/-- The same place in a frame that starts at variable `k`. -/
def Place.shift (k : Nat) : Place → Place
  | .var x => .var (k + x)
  | .deref r => .deref (k + r)

/-- A path through inline fields: `false` is the first half of a pair, `true` the second. -/
abbrev Fields := List Bool

def Fields.path (f : Fields) : List Step := f.map fun b => if b then .snd else .fst

inductive Rhs
  | int (n : Int)
  | add (y z : Nat)
  /-- An empty buffer: `[]`, `none`, `str("")`. -/
  | new (t : Ty)
  /-- Take a variable's whole value. -/
  | move (y : Nat)
  /-- Read a number or a shared pointer. -/
  | copy (pl : Place) (f : Fields)
  /-- `.copy()`: a full copy. -/
  | clone (pl : Place) (f : Fields)
  /-- `&pl.f` or `&mut pl.f`. -/
  | borrow (m : Bool) (t : Ty) (pl : Place) (f : Fields)
  /-- `&pl.f[i]` or `&mut pl.f[i]`. -/
  | item (m : Bool) (t : Ty) (pl : Place) (f : Fields) (i : Nat)
  /-- `.pop()`, `.take()` and `.remove()`. -/
  | pop (pl : Place) (f : Fields)
  | len (pl : Place) (f : Fields)
  /-- Build a struct from two variables. -/
  | pair (y z : Nat)
  deriving Repr

def Rhs.shift (k : Nat) : Rhs → Rhs
  | .int n => .int n
  | .add y z => .add (k + y) (k + z)
  | .new t => .new t
  | .move y => .move (k + y)
  | .copy pl f => .copy (pl.shift k) f
  | .clone pl f => .clone (pl.shift k) f
  | .borrow m t pl f => .borrow m t (pl.shift k) f
  | .item m t pl f i => .item m t (pl.shift k) f (k + i)
  | .pop pl f => .pop (pl.shift k) f
  | .len pl f => .len (pl.shift k) f
  | .pair y z => .pair (k + y) (k + z)

inductive Stmt
  | skip
  | seq (a b : Stmt)
  | letv (r : Rhs)
  /-- A new variable with nothing in it yet. The result of a block or a call goes here. -/
  | decl (t : Ty)
  /-- `x = y`, where `x` may be empty. -/
  | assign (x y : Nat)
  /-- `*r = y`, `x.f = y` or `r.f = y`. The old value is freed. -/
  | store (pl : Place) (f : Fields) (y : Nat)
  | push (pl : Place) (f : Fields) (y : Nat)
  | block (b : Stmt)
  | ite (c : Nat) (a b : Stmt)
  | while (c : Nat) (b : Stmt)
  /-- `let r = f(ys)`. In the function's body, variable 0 is where the result goes, and the
  arguments start at variable 1. -/
  | call (f : Nat) (ys : List Nat)
  deriving Repr

/-- The same code in a frame that starts at variable `k`. -/
def Stmt.shift (k : Nat) : Stmt → Stmt
  | .skip => .skip
  | .seq a b => .seq (a.shift k) (b.shift k)
  | .letv r => .letv (r.shift k)
  | .decl t => .decl t
  | .assign x y => .assign (k + x) (k + y)
  | .store pl f y => .store (pl.shift k) f (k + y)
  | .push pl f y => .push (pl.shift k) f (k + y)
  | .block b => .block (b.shift k)
  | .ite c a b => .ite (k + c) (a.shift k) (b.shift k)
  | .while c b => .while (k + c) (b.shift k)
  | .call f ys => .call f (ys.map (k + ·))

structure St where
  /-- Number of variables. The newest has the highest number. -/
  n : Nat
  vals : Nat → Val
  slot : Nat → Nat
  mem : Mem
  next : Nat

def St.init : St := ⟨0, fun _ => .moved, fun _ => 0, fun _ => false, 0⟩

inductive Out (α : Type)
  | ok (a : α)
  | stop
  | fault
  | timeout

def Out.bind {α β} : Out α → (α → Out β) → Out β
  | .ok a, f => f a
  | .stop, _ => .stop
  | .fault, _ => .fault
  | .timeout, _ => .timeout

/-- A failed memory check is a fault. -/
def need {α} : Option α → Out α
  | some a => .ok a
  | none => .fault

structure Loc where
  root : Nat
  path : List Step
  stamp : Nat

def St.setVal (s : St) (x : Nat) (v : Val) : St :=
  { s with vals := fun y => if y = x then v else s.vals y }

/-- Where a place is. Following something that isn't a pointer is a fault. -/
def St.loc (s : St) : Place → Option Loc
  | .var x => if x < s.n then some ⟨x, [], s.slot x⟩ else none
  | .deref r => if r < s.n then
      match s.vals r with
      | .ptr p => some ⟨p.root, p.path, p.stamp⟩
      | _ => none
    else none

/-- Read a location. This fails if the variable is gone, a buffer on the way was freed, the
location now belongs to another buffer, or the value was moved away. -/
def St.load (s : St) (l : Loc) : Option Val :=
  if l.root < s.n ∧ (s.vals l.root).pathLive s.mem l.path then
    match (s.vals l.root).at (s.slot l.root) l.path with
    | some (.moved, _) => none
    | some (v, c) => if c = l.stamp then some v else none
    | none => none
  else none

def St.loadAt (s : St) (pl : Place) (f : Fields) : Option (Loc × Val) :=
  (s.loc pl).bind fun l =>
    let l' : Loc := ⟨l.root, l.path ++ f.path, l.stamp⟩
    (s.load l').map fun v => (l', v)

structure Buf where
  loc : Loc
  c : Nat
  t : Ty
  items : Val

/-- Read a buffer, which must still be allocated. -/
def St.loadBuf (s : St) (pl : Place) (f : Fields) : Option Buf :=
  (s.loadAt pl f).bind fun r =>
    match r.2 with
    | .own c t xs => if s.mem c then some ⟨r.1, c, t, xs⟩ else none
    | _ => none

def St.loadInt (s : St) (x : Nat) : Option Int :=
  (s.loadAt (.var x) []).bind fun r => match r.2 with | .int n => some n | _ => none

def St.write (s : St) (l : Loc) (v : Val) : St :=
  s.setVal l.root ((s.vals l.root).set l.path v)

/-- Take a variable's value and leave it empty. -/
def St.take (s : St) (y : Nat) : Option (Val × St) :=
  if y < s.n then
    match s.vals y with
    | .moved => none
    | v => some (v, s.setVal y .moved)
  else none

def Val.itemAt : Val → Nat → Option (List Step)
  | .cons _ _, 0 => some [.hd]
  | .cons _ b, i + 1 => (b.itemAt i).map (.tl :: ·)
  | _, _ => none

def Val.count : Val → Nat
  | .cons _ b => b.count + 1
  | _ => 0

/-- A full copy whose buffers are numbered from `next`. Also gives the next free number. -/
def Val.clone : Val → Nat → Val × Nat
  | .own _ t xs, k => let r := xs.clone (k + 1); (.own k t r.1, r.2)
  | .pr a b, k => let r := a.clone k; let r' := b.clone r.2; (.pr r.1 r'.1, r'.2)
  | .cons a b, k => let r := a.clone k; let r' := b.clone r.2; (.cons r.1 r'.1, r'.2)
  | v, k => (v, k)

def eval : Rhs → St → Out (Val × St)
  | .int n, s => .ok (.int n, s)
  | .add y z, s =>
    (need (s.loadInt y)).bind fun a => (need (s.loadInt z)).bind fun b => .ok (.int (a + b), s)
  | .new t, s => .ok (.own s.next t .nil, { s with mem := s.mem.set s.next true, next := s.next + 1 })
  | .move y, s => need (s.take y)
  | .copy pl f, s =>
    (need (s.loadAt pl f)).bind fun r =>
      match r.2 with
      | .int n => .ok (.int n, s)
      | .ptr p => if p.mutable then .fault else .ok (.ptr p, s)
      | _ => .fault
  | .clone pl f, s =>
    (need (s.loadAt pl f)).bind fun r =>
      let v := r.2.clone s.next
      .ok (v.1, { s with
        mem := fun c => if s.next ≤ c ∧ c < v.2 then true else s.mem c, next := v.2 })
  | .borrow m t pl f, s =>
    (need (s.loadAt pl f)).bind fun r => .ok (.ptr ⟨m, r.1.root, r.1.path, r.1.stamp, t⟩, s)
  | .item m t pl f i, s =>
    (need (s.loadInt i)).bind fun i => (need (s.loadBuf pl f)).bind fun b =>
      if i < 0 then .stop else
        match b.items.itemAt i.toNat with
        | some p => .ok (.ptr ⟨m, b.loc.root, b.loc.path ++ .inn :: p, b.c, t⟩, s)
        | none => .stop
  | .pop pl f, s =>
    (need (s.loadBuf pl f)).bind fun b =>
      match b.items with
      | .cons a rest => .ok (a, s.write b.loc (.own b.c b.t rest))
      | _ => .stop
  | .len pl f, s => (need (s.loadBuf pl f)).bind fun b => .ok (.int b.items.count, s)
  | .pair y z, s =>
    (need (s.take y)).bind fun a => (need (a.2.take z)).bind fun b => .ok (.pr a.1 b.1, b.2)

/-- Add a variable. Its slot gets a number that was never used, so old pointers don't match it. -/
def St.declare (s : St) (v : Val) : St :=
  { s with
    n := s.n + 1
    vals := fun y => if y = s.n then v else s.vals y
    slot := fun y => if y = s.n then s.next else s.slot y
    next := s.next + 1 }

/-- End the scope of the newest `k` variables. -/
def St.dropVars : Nat → St → Option St
  | 0, s => some s
  | k + 1, s =>
    match s.n with
    | 0 => some s
    | n + 1 => ((s.vals n).free s.mem).bind fun m => St.dropVars k { s with n := n, mem := m }

/-- Move the arguments into new variables. -/
def St.pass : List Nat → St → Out St
  | [], s => .ok s
  | y :: ys, s => (need (s.take y)).bind fun p => St.pass ys (p.2.declare p.1)

/-- Run a statement. `fns` has the body of every function. -/
def exec (fns : List Stmt) : Nat → Stmt → St → Out St
  | 0, _, _ => .timeout
  | _ + 1, .skip, s => .ok s
  | k + 1, .seq a b, s => (exec fns k a s).bind (exec fns k b)
  | _ + 1, .letv r, s => (eval r s).bind fun p => .ok (p.2.declare p.1)
  | _ + 1, .decl _, s => .ok (s.declare .moved)
  | _ + 1, .assign x y, s =>
    (need (s.take y)).bind fun p =>
      if x < s.n then
        (need ((p.2.vals x).free p.2.mem)).bind fun m => .ok { p.2.setVal x p.1 with mem := m }
      else .fault
  | _ + 1, .store pl f y, s =>
    (need (s.take y)).bind fun p => (need (p.2.loadAt pl f)).bind fun l =>
      (need (l.2.free p.2.mem)).bind fun m => .ok { p.2.write l.1 p.1 with mem := m }
  | _ + 1, .push pl f y, s =>
    (need (s.take y)).bind fun p => (need (p.2.loadBuf pl f)).bind fun b =>
      -- Growing a buffer may move it, so it gets a new number and the old one is freed.
      .ok { p.2.write b.loc (.own p.2.next b.t (.cons p.1 b.items)) with
        mem := (p.2.mem.set b.c false).set p.2.next true, next := p.2.next + 1 }
  | k + 1, .block b, s =>
    (exec fns k b s).bind fun s' => need (St.dropVars (s'.n - s.n) s')
  | k + 1, .ite c a b, s =>
    (need (s.loadInt c)).bind fun n => exec fns k (.block (if n ≠ 0 then a else b)) s
  | k + 1, .while c b, s =>
    (need (s.loadInt c)).bind fun n =>
      if n ≠ 0 then (exec fns k (.block b) s).bind (exec fns k (.while c b)) else .ok s
  | k + 1, .call f ys, s =>
    match fns[f]? with
    | none => .fault
    | some b =>
      (St.pass ys (s.declare .moved)).bind fun s1 => (exec fns k (b.shift s.n) s1).bind fun s2 =>
        need (St.dropVars (s2.n - (s.n + 1)) s2)

end Kraken
