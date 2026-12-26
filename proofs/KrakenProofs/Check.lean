import KrakenProofs.Lang
/-!
# The checker

This follows the rules in section 5 of Kraken's DESIGN.md. For every variable it tracks whether the
variable can still be used, and which places its pointers may point at.

Kraken locks a place until the last use of a pointer into it. Here a conflicting use makes that
pointer unusable instead. The accepted programs are the same: an error appears only if the pointer
is used later.
-/

namespace Kraken

variable [Defs]

/-- A place that a pointer depends on: `f` in variable `x`, or somewhere inside that if `deep`. A list with
all its items counts as one place, and so do a box and an enum with what is in them.

Usually the pointer points there. If `thru` is set, `f` goes through a `&mut` pointer that the pointer
was made from instead. For `let q = &mut w.r.a`, where `w.r` points at `s`, `q` depends on `s.a` and on
`w.r.a` (`thru`). -/
structure Spot where
  x : Nat
  f : List Step
  deep : Bool
  /-- What the pointer points at has no pointers in it. -/
  flat : Bool
  /-- The pointer may be a `&mut`. -/
  mutable : Bool
  thru : Bool
  /-- Which part of a value has the pointer: the path to it, or to something that it is in. In a list, every item
  counts as the first one. -/
  src : List Step
  deriving DecidableEq, Repr, Inhabited

/-- Two paths overlap if one leads through the other. `p.a` and `p.b` don't. -/
def meets (f g : List Step) : Bool := f.isPrefixOf g || g.isPrefixOf f

def Spot.hits (e : Spot) (x : Nat) (f : List Step) : Bool := e.x == x && meets e.f f

/-- The same place, but further in: `f` of it. -/
def Spot.sub (e : Spot) (f : List Step) : Spot := { e with f := if e.deep then e.f else e.f ++ f }

/-- What is behind the `&mut` pointer at this place. -/
def Spot.go (e : Spot) : Spot := { e.sub [.go] with thru := true }

/-- Somewhere inside a list, a box or an enum at this place. -/
def Spot.inside (e : Spot) : Spot := { e with deep := true }

/-- `a` stands for `e` too. -/
def Spot.covers (a e : Spot) : Bool :=
  a.x == e.x && a.thru == e.thru && (!a.flat || e.flat) && (!e.mutable || a.mutable) &&
    a.src.isPrefixOf e.src && ((a.f == e.f && a.deep == e.deep) || (a.deep && a.f.isPrefixOf e.f))

/-- Every place in `b` is also in `b'`. -/
def covered (b b' : List Spot) : Bool := b.all fun e => b'.any (·.covers e)

/-- Leave out places that are covered by others. -/
def tidy : List Spot → List Spot
  | [] => []
  | e :: l => let l := tidy l; if l.any (·.covers e) then l else e :: l.filter fun a => !e.covers a

structure Info where
  ty : Ty
  ok : Bool
  /-- Every place that a pointer in here may depend on. -/
  tgt : List Spot
  /-- Can't be used, because it may have been moved out. If it is still there, the rest is right. -/
  out : Bool
  /-- What the function's caller can use from now on: a pointer that was made from the `&mut` pointers in
  here, by following this path, was stored where the caller can see it. If that was a `&mut`, nothing at the
  path can be used any more. If it was a `&`, it can still be read. -/
  lent : List (List Step × Bool)
  /-- There is no value here: it was moved out, or there never was one. -/
  gone : Bool
  deriving DecidableEq, Repr, Inhabited

def Info.new (t : Ty) (l : List Spot) : Info := ⟨t, true, l, false, [], false⟩
/-- A variable without a value. -/
def Info.empty (t : Ty) : Info := ⟨t, false, [], false, [], true⟩

abbrev Env := List Info

/-- The rest of the entry can be trusted. -/
def Info.good (i : Info) : Bool := i.ok || i.out
def Info.dead (i : Info) : Info := { i with ok := false, out := false }
def Info.taken (i : Info) : Info := { i with ok := false, out := true, gone := true }
/-- Nothing has to be done when this variable goes away, apart from freeing it. -/
def Info.quiet (i : Info) : Bool := i.gone || i.ty.quiet

def goodAt (Γ : Env) (x : Nat) : Bool := match Γ[x]? with | some i => i.good | none => false
def goneAt (Γ : Env) (x : Nat) : Bool := match Γ[x]? with | some i => i.gone | none => false

/-- Everything that can be used points at things that can be used, and never into its own variable. The
first `g` variables are ghosts. Each of them can stand for many places, so it may point at itself. -/
def envOk (g : Nat) (Γ : Env) : Bool :=
  (List.range Γ.length).all fun x => match Γ[x]? with
    | some i => !i.good || i.tgt.all fun e => goodAt Γ e.x && (decide (x < g) || e.x != x)
    | none => true

/-- Inside a function, the first variables of `Γ` stand for the places that the arguments may point
at. They are the function's `G`, and nothing may change what is known about them. -/
def norm (G Γ : Env) : Option Env := if envOk G.length Γ && decide (Γ.take G.length = G) then some Γ else none

def iter {α} (f : α → α) : Nat → α → α
  | 0, a => a
  | n + 1, a => iter f n (f a)

/-- Whatever points into an unusable variable becomes unusable. -/
def settle (Γ : Env) : Env :=
  iter (fun Γ => Γ.map fun i => if i.tgt.all fun e => e.thru || goodAt Γ e.x then i else i.dead) Γ.length Γ

/-- Forget the `&mut` pointers that have ended. Pointers made from them can still be used. -/
def Info.trim (Γ : Env) (i : Info) : Info := { i with tgt := i.tgt.filter fun e => !e.thru || goodAt Γ e.x }

/-- The variables chosen by `g` become unusable, and so does whatever points into them. -/
def drop (Γ : Env) (g : Nat → Info → Bool) : Env :=
  let Δ := settle (Γ.mapIdx fun y i => if g y i then i.dead else i)
  Δ.map (·.trim Δ)

/-- A place is used. If it is changed, moved or borrowed with `&mut` (`m`), every pointer that depends
on it becomes unusable. If it is only read, every `&mut` that depends on it does. -/
def kill (m : Bool) (Γ : Env) (x : Nat) (f : List Step) : Env :=
  drop Γ fun _ i => i.tgt.any fun e => (m || e.mutable) && e.hits x f

/-- Place `f` in this variable can still be used, for changing it if `m`. -/
def Info.free (i : Info) (m : Bool) (f : List Step) : Bool := i.lent.all fun l => !((m || l.2) && meets l.1 f)

/-- A usable variable. -/
def live (Γ : Env) (x : Nat) : Option Info :=
  match Γ[x]? with
  | some i => if i.ok then some i else none
  | none => none

/-- The type of a struct's part. -/
def Ty.part : Ty → List Step → Option Ty
  | t, [] => some t
  | .pair a _, .fst :: f => a.part f
  | .pair _ b, .snd :: f => b.part f
  | _, _ => none

/-- The paths, inside part `s`, to every pointer, and to everything else that may have pointers in it and that this
doesn't look into: what a name stands for, and mutexes. In a list, every item counts as the first one. -/
def Ty.spots : Ty → List Step → List (List Step)
  | .pair a b, [] => (a.spots []).map (.fst :: ·) ++ (b.spots []).map (.snd :: ·)
  | .pair a _, .fst :: s => (a.spots s).map (.fst :: ·)
  | .pair _ b, .snd :: s => (b.spots s).map (.snd :: ·)
  | .sum a b, [] => (a.spots []).map (.inl :: ·) ++ (b.spots []).map (.inr :: ·)
  | .sum a _, .inl :: s => (a.spots s).map (.inl :: ·)
  | .sum _ b, .inr :: s => (b.spots s).map (.inr :: ·)
  | .box t, [] => (t.spots []).map (.inn :: ·)
  | .box t, .inn :: s => (t.spots s).map (.inn :: ·)
  | .own t, [] | .own t, [.inn] => (t.spots []).map fun s => .inn :: .hd :: s
  | .own t, .inn :: .hd :: s => (t.spots s).map fun s => .inn :: .hd :: s
  | t, s => if t.noRef then [] else [s]

/-- The path `s` up to the first name or mutex on the way, because those stay one part. Without this, a loop that puts a
tree into another tree would give longer and longer paths. -/
def Ty.cut : Ty → List Step → List Step
  | .pair a _, .fst :: s => .fst :: a.cut s
  | .pair _ b, .snd :: s => .snd :: b.cut s
  | .sum a _, .inl :: s => .inl :: a.cut s
  | .sum _ b, .inr :: s => .inr :: b.cut s
  | .box t, .inn :: s => .inn :: t.cut s
  | .own t, .inn :: .hd :: s => .inn :: .hd :: t.cut s
  | _, _ => []

def Spot.cut (t : Ty) (e : Spot) : Spot := { e with src := t.cut e.src }

/-- Only what matters for the pointers in a value of type `t`. -/
def fit (t : Ty) (l : List Spot) : List Spot :=
  l.flatMap fun e => (t.spots e.src).map fun s => { e with src := s, mutable := e.mutable && !t.plain }

/-- The pointers in the part `f` of a value, or in something inside that if `deep`, seen from there. -/
def Spot.within (f : List Step) (deep : Bool) (a : Spot) : Option Spot :=
  if meets a.src f then some { a with src := if deep then [] else a.src.drop f.length } else none

/-- A value of type `t` can be at `e`, which is in a variable of type `T`. -/
def Spot.holds (e : Spot) (T t : Ty) : Bool :=
  match T.part e.f with
  | some u => if e.deep then (!u.noRef || t.noRef) && (!u.plain || t.plain) else u = t
  | none => false

def Ty.isRef : Ty → Bool
  | .ref _ _ => true
  | _ => false

/-- The type at a path. Every item of a list counts as the first one. This doesn't look at what a name stands for. -/
def Ty.leaf : Ty → List Step → Option Ty
  | t, [] => some t
  | .pair a _, .fst :: s => a.leaf s
  | .pair _ b, .snd :: s => b.leaf s
  | .sum a _, .inl :: s => a.leaf s
  | .sum _ b, .inr :: s => b.leaf s
  | .box t, .inn :: s => t.leaf s
  | .own t, .inn :: .hd :: s => t.leaf s
  | _, _ => none

/-- The entries of `l` that count for a pointer of type `t` at `e`, in a variable of type `T`. If the pointer is somewhere
inside `e`, it isn't known which one it is. But it can't be one with another type: in a list of `F(a: &mut [int], b: &str)`,
the pointer at `f.a` isn't at `f.b`. This only counts if there is one with the right type. -/
def Spot.typed (e : Spot) (T t : Ty) (l : List Spot) : List Spot :=
  if e.deep && t.isRef && (T.part e.f).any fun u => (u.spots []).any fun s => u.leaf s = some t then
    l.filter fun a => (T.leaf a.src).all fun u => !u.isRef || u = t
  else l

/-- What the pointers in a value of type `t`, stored at `e`, may depend on. `ty`: look at the types of the pointers. -/
def contentAt (Γ : Env) (t : Ty) (e : Spot) (ty : Bool := false) : Option (List Spot) :=
  if e.thru || e.flat then some [] else match Γ[e.x]? with
    | some j => if e.holds j.ty t then
        some (fit t ((if ty then e.typed j.ty t j.tgt else j.tgt).filterMap (Spot.within e.f e.deep))) else none
    | none => none

/-- The same for a value stored at one of the places `l`. -/
def content (Γ : Env) (t : Ty) (l : List Spot) (ty : Bool := false) : Option (List Spot) :=
  if t.noRef then some [] else (l.mapM (contentAt Γ t · ty)).map List.flatten

/-- Follow a path. `t` is the type at the place so far, and `l` is what a pointer to it would depend on.
Changing something needs a `&mut` pointer all the way, and it can't be in a `Shared[T]`. What is behind a `&` doesn't depend on how the
`&` was reached. What is said about the `&` pointers next to a `&mut` doesn't matter for the `&mut`. -/
def follow (Γ : Env) (m : Bool) : List Step → Ty → List Spot → Option (Ty × List Spot)
  | [], t, l => some (t, l)
  | .fst :: f, .pair a _, l => follow Γ m f a (l.map (·.sub [.fst]))
  | .snd :: f, .pair _ b, l => follow Γ m f b (l.map (·.sub [.snd]))
  | .inn :: f, .box t, l => follow Γ m f t.open (l.map (·.inside))
  | .inn :: f, .shared t, l => if m then none else follow Γ m f t.open (l.map (·.inside))
  | .go :: f, .ref true t, l => do follow Γ m f t.open (l.map (·.go) ++ (← content Γ (.ref true t) l true).filter (·.mutable))
  | .go :: f, .ref false t, l => do if m then none else follow Γ m f t.open (← content Γ (.ref false t) l true)
  | _, _, _ => none

def Spot.var (x : Nat) : Spot := ⟨x, [], false, false, true, false, []⟩

/-- Use a place, for writing if `m`. Gives the environment, the type there, and what a pointer to it
would depend on. -/
def usePlace (G Γ : Env) (m : Bool) (pl : Place) : Option (Env × Ty × List Spot) := do
  let Γ ← norm G (kill m Γ pl.x pl.f)
  let i ← live Γ pl.x
  if i.free m pl.f then
    let (t, l) ← follow Γ m pl.f i.ty [.var pl.x]
    some (Γ, t, tidy l)
  else none

def checkInt (G Γ : Env) (x : Nat) : Option Env := do
  let (Γ, t, _) ← usePlace G Γ false ⟨x, []⟩
  if t = .int then some Γ else none

/-! While an expression is checked, each value that isn't in a variable yet gets a place at the end of
the environment. -/

/-- Add a new value. -/
def give (G Γ : Env) (t : Ty) (l : List Spot) : Option Env := norm G (Γ ++ [.new t l])

/-- Take the newest value, which must still be usable. -/
def grab (Γ : Env) : Option (Env × Info) :=
  match Γ.getLast? with
  | some i => if i.ok then some (Γ.dropLast, i) else none
  | none => none

/-- Take a variable's value. -/
def takeVar (G Γ : Env) (y : Nat) : Option Env := do
  let Γ ← norm G (kill true Γ y [])
  let i ← live Γ y
  if i.free true [] then norm G (Γ.set y i.taken ++ [i]) else none

/-- Take a variable's value and give it away: to another task, or to a mutex that other tasks can reach. It can't
have a pointer in it. Also gives its type. -/
def giveAway (G Γ : Env) (y : Nat) : Option (Env × Ty) := do
  let (Γ, i) ← grab (← takeVar G Γ y)
  if i.ty.noRef then some (← norm G Γ, i.ty) else none

/-- The places for a new pointer. -/
def Spot.aim (m flat item : Bool) (e : Spot) : Spot :=
  { e with mutable := m, flat := e.flat || flat, deep := e.deep || item }

/-- What the pointers in one part of a value depend on: what is at `f`, or in something there if `deep`.
`t` is the part's type, and `l` is what the whole value depends on. -/
def part (t : Ty) (f : List Step) (deep : Bool) (l : List Spot) : List Spot :=
  fit t (l.filterMap (Spot.within f deep))

/-- What a value depends on, if `l` is what its part `f` depends on. -/
def under (f : List Step) (l : List Spot) : List Spot := l.map fun e => { e with src := f ++ e.src }

/-- What a mutex depends on, if `l` is what the value in it depends on. -/
def whole (l : List Spot) : List Spot := l.map fun e => { e with src := [] }

/-- A number or a string. -/
def Ty.isKey : Ty → Bool
  | .int | .own .int => true
  | _ => false

def checkRhs (G Γ : Env) : Rhs → Option Env
  | .int _ => give G Γ .int []
  | .add y z => do
    let Γ ← checkInt G Γ y
    let Γ ← checkInt G Γ z
    let _ ← live Γ y
    give G Γ .int []
  | .new t => give G Γ (.own t) []
  | .move y => takeVar G Γ y
  | .copy pl => do
    let (Γ, t, l) ← usePlace G Γ false pl
    match t with
    | .int => give G Γ .int []
    | .fn n => give G Γ (.fn n) []
    | .ref false _ => give G Γ t (← content Γ t l true)
    | _ => none
  | .clone pl => do
    let (Γ, t, l) ← usePlace G Γ false pl
    if t.plain then give G Γ t (← content Γ t l) else none
  | .borrow m t pl => do
    let (Γ, t', l) ← usePlace G Γ m pl
    if t.open = t' then give G Γ (.ref m t) (l.map (·.aim m t'.noRef false)) else none
  | .item m t pl y => do
    let Γ ← checkInt G Γ y
    let (Γ, t', l) ← usePlace G Γ m pl
    let _ ← live Γ y
    if t' = .own t then give G Γ (.ref m t) (l.map (·.aim m t.open.noRef true)) else none
  | .all m t pl => do
    let (Γ, t', l) ← usePlace G Γ m pl
    if t' = .own t then give G Γ (.own (.ref m t)) (under [.inn, .hd] (l.map (·.aim m t.open.noRef true))) else none
  | .slice y i j => do
    let Γ ← checkInt G Γ i
    let Γ ← checkInt G Γ j
    let (Γ, i) ← grab (← takeVar G Γ y)
    match i.ty with
    | .own (.ref _ _) => give G Γ i.ty i.tgt
    | _ => none
  | .pop pl => do
    let (Γ, t, l) ← usePlace G Γ true pl
    match t with
    | .own t => give G Γ t.open (part t.open [.inn, .hd] false (← content Γ (.own t) l))
    | _ => none
  | .pull pl y => do
    let Γ ← checkInt G Γ y
    let (Γ, t, l) ← usePlace G Γ true pl
    let _ ← live Γ y
    match t with
    | .own t => give G Γ t.open (part t.open [.inn, .hd] false (← content Γ (.own t) l))
    | _ => none
  | .take t pl => do
    let (Γ, t', l) ← usePlace G Γ true pl
    if t' = .sum .int t then give G Γ t' (← content Γ t' l) else none
  | .len pl => do
    let (Γ, t, _) ← usePlace G Γ false pl
    match t with
    | .own _ => give G Γ .int []
    | _ => none
  | .eq a b => do
    let (Γ, t, _) ← usePlace G Γ false a
    let (Γ, t', _) ← usePlace G Γ false b
    if t = t' && t.isKey then give G Γ .int [] else none
  | .pair y z => do
    let Γ ← takeVar G Γ y
    let Γ ← takeVar G Γ z
    let (Γ, iz) ← grab Γ
    let (Γ, iy) ← grab Γ
    give G Γ (.pair iy.ty iz.ty) (under [.fst] iy.tgt ++ under [.snd] iz.tgt)
  | .inl t y => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    give G Γ (.sum i.ty t) (under [.inl] i.tgt)
  | .inr t y => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    give G Γ (.sum t i.ty) (under [.inr] i.tgt)
  | .box t y => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    if t.open = i.ty then give G Γ (.box t) ((under [.inn] i.tgt).map (·.cut (.box t))) else none
  | .unbox y => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    match i.ty with
    | .box t => give G Γ t.open (part t.open [.inn] false i.tgt)
    | _ => none
  | .mutex t y => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    if t.open = i.ty then give G Γ (.mutex t) (whole i.tgt) else none
  -- The mutex is only read, so other pointers to it can still be used.
  | .lock pl => do
    let (Γ, t, l) ← usePlace G Γ false pl
    match t with
    | .mutex t => give G Γ t.open (← content Γ t.open (l.map (·.aim true false true)))
    | .cell t => if t.noRef then give G Γ t.open [] else none
    | _ => none
  | .cell t y => do
    let (Γ, u) ← giveAway G Γ y
    if t.open = u && t.noRef && t.quiet then give G Γ (.cell t) [] else none
  | .shared t y => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    if t.open = i.ty && t.noRef && t.quiet then give G Γ (.shared t) [] else none
  | .share pl => do
    let (Γ, t, _) ← usePlace G Γ false pl
    match t with
    | .shared u | .cell u | .chan _ u => if u.noRef then give G Γ t [] else none
    | _ => none
  | .chan t y => do
    let Γ ← checkInt G Γ y
    if t.noRef then give G Γ (.pair (.chan .sender t) (.chan .receiver t)) [] else none
  -- The channel is only read, as with a mutex.
  | .send _ u' pl y => do
    let (Γ, u) ← giveAway G Γ y
    let (Γ, t, _) ← usePlace G Γ false pl
    match t with
    | .chan .sender t => if t.open = u && u' = u && t.noRef then give G Γ (.sum .int u) [] else none
    | _ => none
  | .recv _ u pl => do
    let (Γ, t, _) ← usePlace G Γ false pl
    match t with
    | .chan .receiver t => if t.open = u && t.noRef then give G Γ (.sum .int u) [] else none
    | _ => none
  | .ended pl => do
    let (Γ, t, _) ← usePlace G Γ false pl
    match t with
    | .chan .receiver _ => give G Γ .int []
    | _ => none
  | .waitAll _ => give G Γ .int []
  | .due f => give G Γ (.due f) []
  | .fn f n => if f = n || Defs.pairs.contains (f, n) then give G Γ (.fn n) [] else none
  | .recast y n => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    match i.ty with
    | .fn k => if k = n || Defs.pairs.contains (k, n) then give G Γ (.fn n) [] else none
    | _ => none

/-- The variables whose data a place may be in, if a pointer can be stored there. -/
def roots (l : List Spot) : List Spot := l.filter fun e => !e.thru && !e.flat

/-- The same pointers, once their value is stored at `e`. -/
def Spot.into (e a : Spot) : Spot := { a with src := if e.deep then e.f else e.f ++ a.src }

/-- A value whose pointers depend on `tg` was stored at one of the places `l`. -/
def absorb (Γ : Env) (l tg : List Spot) : Env :=
  Γ.mapIdx fun x j =>
    let new := (((roots l).filter (·.x == x)).flatMap fun e => tg.map e.into).map (·.cut j.ty)
    if j.ok && covered new j.tgt then j else { j with tgt := j.tgt ++ new.filter fun a => !j.tgt.any (·.covers a) }

/-- The caller will be able to use what the entries of variable `v` for which `g` holds stand for. The
`&mut` pointers that they were made from are locked instead, for the rest of the function. -/
def lend (Γ : Env) (v : Nat) (g : Spot → Bool) : Env :=
  let mine : List Spot := match Γ[v]? with | some i => i.tgt.filter fun e => e.thru && g e | none => []
  Γ.mapIdx fun y i =>
    let i := { i with lent := i.lent ++ (mine.filter (·.x == y)).map fun e => (e.f, e.mutable) }
    if y == v then { i with tgt := i.tgt.filter fun e => !(e.thru && g e) } else i

/-- The newest value is about to be stored somewhere that the function's caller can see. If it has
pointers made from a `&mut` that the function was given, that part of the `&mut` can't be used to change
the data any more. -/
def release (G Γ : Env) (m : Bool) (pl : Place) : Option Env := do
  let i ← Γ[pl.x]?
  let (_, l) ← follow Γ m pl.f i.ty [.var pl.x]
  some (if (roots l).any fun e => decide (e.x < G.length) then
    lend Γ (Γ.length - 1) fun e => decide (G.length ≤ e.x) else Γ)

/-- Where a value goes: it replaces the one at a place, or it goes into the buffer or the mutex there. -/
inductive Into
  | place | buffer | mutex
  deriving DecidableEq

/-- Where the value ends up, seen from that place. -/
def Into.path : Into → List Step
  | .place => []
  | .buffer => [.inn, .hd]
  | .mutex => [.lock, .hd]

/-- What has to be at the place, if a value of type `t` goes there. -/
def Into.fits (w : Into) (u t : Ty) : Bool :=
  match w, u with
  | .place, u => u = t
  | .buffer, .own e => e.open = t
  | .mutex, .mutex e => e.open = t
  | _, _ => false

/-- Store `y`'s value at a place. For a mutex, that place is only read, so it can be behind a `&`. Also gives what was
there before: its type, and what its pointers may depend on. -/
def checkStore (G Γ : Env) (pl : Place) (y : Nat) (w : Into) : Option (Env × Ty × Option (List Spot)) := do
  let Γ ← takeVar G Γ y
  let Γ ← release G Γ (w != .mutex) pl
  let (Γ, t, l) ← usePlace G Γ (w != .mutex) pl
  let old := content Γ t l
  let (Γ, i) ← grab Γ
  let Γ ← norm G Γ
  -- Behind a ghost, only what the signature allows can be stored.
  let mayStore (e : Spot) : Bool := decide (G.length ≤ e.x) || (live G e.x).isSome
  if w.fits t i.ty && decide (pl.x < Γ.length) && (roots l).all mayStore then
    do some (← norm G (absorb Γ (l.map (·.aim true false (w == .mutex))) (under w.path i.tgt)), t, old)
  else none

/-- Put `y`'s value at a place, and take the old one out. -/
def checkSwap (G Γ : Env) (pl : Place) (y : Nat) : Option Env := do
  let (Γ, t, l) ← checkStore G Γ pl y .place
  give G Γ t (← l)

/-- The place is a field of a struct, or a field in a field. The path has no pointer, list or enum in it. -/
def fieldPath (f : List Step) : Bool := f.all fun a => a == .fst || a == .snd

/-- The type of a struct after the field at a path got the type `u`. -/
def Ty.put : Ty → List Step → Ty → Ty
  | .pair a b, .fst :: f, u => .pair (a.put f u) b
  | .pair a b, .snd :: f, u => .pair a (b.put f u)
  | _, _, u => u

/-- Put `y`'s value in a field of a struct that is in a variable, and take the old one out. The new value can have another type.
So a field can be moved out of a struct: a number takes its place, and the type of the variable says so until the field has a
value again. No other usable pointer leads to the field or to something around it. Nothing is left of what the old value's
pointers depend on. In a loop that moves the field out and in, it would add up otherwise. -/
def checkPut (G Γ : Env) (pl : Place) (y : Nat) : Option Env := do
  let Γ ← takeVar G Γ y
  let (Γ, t, l) ← usePlace G Γ true pl
  let old ← content Γ t l
  let (Γ, i) ← grab Γ
  let Γ ← norm G Γ
  let j ← Γ[pl.x]?
  if fieldPath pl.f then do
    let rest := j.tgt.filter fun a => !pl.f.isPrefixOf a.src
    let Γ ← norm G (Γ.set pl.x { j with ty := j.ty.put pl.f i.ty, tgt := rest ++ under pl.f i.tgt })
    give G Γ t old
  else none

/-- Give `y`'s value to a mutex that other tasks can reach. The place is only read. -/
def checkUnlock (G Γ : Env) (pl : Place) (y : Nat) : Option Env := do
  let Γ ← takeVar G Γ y
  let (Γ, t, _) ← usePlace G Γ false pl
  let (Γ, i) ← grab Γ
  let Γ ← norm G Γ
  match t with
  | .cell e => if e.open = i.ty && i.ty.noRef && decide (pl.x < Γ.length) then some Γ else none
  | _ => none

/-- End the scope of every variable from `n` on. What has to close must be gone already. -/
def leave (G Γ : Env) (n : Nat) : Option Env :=
  let Δ := drop Γ fun y _ => decide (n ≤ y)
  if (Δ.drop n).all (·.quiet) then norm G (Δ.take n) else none

/-- `Δ` allows everything `Γ` does: a value that fits `Γ` also fits `Δ`. If a variable's value is gone in `Γ`, `Δ` can
say anything about it: `Δ` can have another type and other pointers. The first `g` variables are ghosts, which are never gone. -/
def Env.le (g : Nat) (Γ Δ : Env) : Bool :=
  Γ.length == Δ.length && (List.range Γ.length).all fun x =>
    match Γ[x]?, Δ[x]? with
    | some i, some j => (i.ty = j.ty || i.gone) && (!j.gone || i.gone) && (i.lent.all fun l => l ∈ j.lent) &&
        (!j.good || ((decide (g ≤ x) && i.gone && !j.ok) || (i.good && (!j.ok || i.ok) &&
          i.tgt.all fun e => j.tgt.any (·.covers e) ||
            (e.thru && (!goodAt Δ e.x || (decide (g ≤ e.x) && goneAt Γ e.x))))))
    | _, _ => false

/-- If the value is gone on one path, what is known about it comes from the other one. -/
def Info.join (i j : Info) : Info :=
  let l := i.lent ++ j.lent.filter fun l => l ∉ i.lent
  if i.gone && !i.ok then { j with ok := false, out := j.good, lent := l }
  else if j.gone && !j.ok then { i with ok := false, out := i.good, lent := l }
  else ⟨if i.gone then j.ty else i.ty, i.ok && j.ok, i.tgt ++ j.tgt.filter fun e => !i.tgt.any (·.covers e), i.good && j.good && !(i.ok && j.ok), l,
    i.gone && j.gone⟩

/-- What is known after either of two paths. The guess is computed, then verified. -/
def joinEnv (G Γ Δ : Env) : Option Env :=
  let J := settle (List.zipWith Info.join Γ Δ)
  let J := J.map (·.trim J)
  if Γ.le G.length J && Δ.le G.length J then norm G J else none

/-- What is known at each `exit`, and how many scopes it is on the way out of. -/
abbrev Exits := List (Nat × Env)

/-- Look for facts that hold before every round of a loop, by adding what one round can change. Also gives
the exits of a round that starts with these facts. -/
def findInv (G : Env) (body : Env → Option (Env × Exits)) : Nat → Env → Option (Env × Exits)
  | 0, _ => none
  | k + 1, Γ => do
    let (Δ, X) ← body Γ
    if Δ.le G.length Γ then some (Γ, X) else
      let J ← joinEnv G Γ Δ
      findInv G body k J

/-! ## Functions

A signature describes a call without looking at the body. Its `ghosts` stand for the places that the
arguments may point at: one ghost can be many real places, and the function doesn't know which. -/

/-- What `e` says about the places behind a signature. Ghost `g` stands for `γ g`, and the function's
own variables start at `n`. -/
def Spot.inst (γ : Nat → List Spot) (m n : Nat) (e : Spot) : List Spot :=
  if e.x < m then (γ e.x).map fun y =>
    { y.sub e.f with
      deep := y.deep || e.deep, flat := y.flat || e.flat, mutable := e.mutable, thru := y.thru || e.thru, src := e.src }
  else [{ e with x := n + (e.x - m) }]

def instL (γ : Nat → List Spot) (m n : Nat) (l : List Spot) : List Spot := l.flatMap (·.inst γ m n)

def Info.inst (γ : Nat → List Spot) (m n : Nat) (i : Info) : Info := { i with tgt := instL γ m n i.tgt }

structure Fn where
  /-- The places that the arguments may point at. `ok` means that the function may store something
  there, but only what the ghost's own places allow. -/
  ghosts : Env
  ret : Info
  params : List Info
  body : Stmt
  deriving Repr

/-- What the function's body starts with: an empty result, and the arguments. -/
def Fn.frame (F : Fn) : List Info := .empty F.ret.ty :: F.params

/-- Move the arguments into new variables. An argument's type says where in it the pointers can be. -/
def checkArgs (G : Env) : List Nat → Env → Option Env
  | [], Γ => some Γ
  | y :: ys, Γ => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    checkArgs G ys (← give G Γ i.ty (part i.ty [] false i.tgt))

def look (γ : List (List Spot)) (g : Nat) : List Spot := (γ[g]?).getD []

/-- Everything that is stored behind ghost `i` is something the signature mentions. If the function
may store there, everything the signature mentions is already counted as stored. -/
def linkOk (G O : Env) (F : Fn) (γ : List (List Spot)) : Bool :=
  (List.range F.ghosts.length).all fun g => match F.ghosts[g]? with
    | none => true
    | some i => (look γ g).all fun y => match O[y.x]? with
      | none => false
      | some j => j.good && (y.flat || y.thru ||
          ((match content O i.ty [y] with
              | some l => covered l (instL (look γ) F.ghosts.length O.length i.tgt)
              | none => false) &&
            (!i.ok || ((decide (G.length ≤ y.x) || j.ok) &&
              covered ((instL (look γ) F.ghosts.length O.length i.tgt).map y.into) j.tgt))))

/-- One step of working out what each ghost stands for in a call, from what is stored there. -/
def guessStep (F : Fn) (r : Env × List (List Spot)) : Env × List (List Spot) :=
  (List.range F.ghosts.length).foldl (fun (O, γ) g =>
    match F.ghosts[g]? with
    | none => (O, γ)
    | some i =>
      let all := instL (look γ) F.ghosts.length O.length i.tgt
      let has := ((content O i.ty (look γ g)).getD []).filter fun a => !all.any (·.covers a)
      -- A new place goes to the first ghost that a pointer in the same part of the value points at.
      let γ := has.foldl (fun γ a => match i.tgt.find? fun e => meets e.src a.src && !e.thru with
        | some e => γ.modify e.x fun l => if l.any (·.covers { a with src := [] }) then l else l ++ [{ a with src := [] }]
        | none => γ) γ
      let O := if i.ok then O.mapIdx fun x j =>
          let new := ((roots (look γ g)).filter (·.x == x)).flatMap fun y => all.map fun a => (y.into a).cut j.ty
          { j with tgt := j.tgt ++ (tidy new).filter fun a => !j.tgt.any (·.covers a) }
        else O
      (O, γ)) r

/-- Work out what each ghost stands for. `checkCall` verifies the result. -/
def guess (F : Fn) (Γ : Env) (n : Nat) : Env × List (List Spot) :=
  let γ := (List.range F.ghosts.length).map fun g =>
    tidy ((List.range F.params.length).flatMap fun k => match F.params[k]?, Γ[n + 1 + k]? with
      | some p, some i => (p.tgt.filter (·.x == g)).flatMap fun e =>
          (i.tgt.filter fun a => meets e.src a.src).map fun a => { a with src := [] }
      | _, _ => [])
  iter (guessStep F) (2 * F.ghosts.length + 2) (Γ.take n, γ)

/-- `F` may store what `e` stands for somewhere that this function's caller can see. -/
def passedOn (G : Env) (F : Fn) (n : Nat) (γ : List (List Spot)) (e : Spot) : Bool :=
  decide (G.length ≤ e.x) && (List.range F.ghosts.length).any fun g => match F.ghosts[g]? with
    | some i => i.ok && (roots (look γ g)).any (fun a => decide (a.x < G.length)) &&
        (instL (look γ) F.ghosts.length n i.tgt).any fun a => a.thru && a.x == e.x && e.f.isPrefixOf a.f
    | none => false

/-- A call. Only the signature of `F` is used. -/
def checkCall (G Γ : Env) (F : Fn) (ys : List Nat) : Option Env := do
  let n := Γ.length
  let Γ ← norm G (Γ ++ [.empty F.ret.ty])
  let Γ ← checkArgs G ys Γ
  let γ := (guess F Γ n).2
  let Γ ← norm G ((List.range ys.length).foldl (fun Δ k => lend Δ (n + 1 + k) (passedOn G F n γ)) Γ)
  let (O, γ) := guess F Γ n
  let O ← norm G O
  let Θ ← norm G (O ++ F.frame.map (·.inst (look γ) F.ghosts.length n))
  if O.length = n && Γ.le G.length Θ && linkOk G O F γ then
    norm G (O ++ [F.ret.inst (look γ) F.ghosts.length n])
  else none

/-- The arguments of a new task are given away. None of them can have a pointer in it. -/
def checkSend (G : Env) : List Nat → List Info → Env → Option Env
  | [], [], Γ => some Γ
  | y :: ys, p :: ps, Γ => do
    let (Γ, u) ← giveAway G Γ y
    if u = p.ty then checkSend G ys ps Γ else none
  | _, _, _ => none

/-- What a new task starts with: its arguments. -/
def Fn.task (F : Fn) : Env := F.params.map fun p => .new p.ty []

/-- A new task can call `F` with only its arguments. Nobody is there to close the result. -/
def Fn.canSpawn (F : Fn) : Bool :=
  ((checkCall [] F.task F (List.range F.params.length)).bind fun Γ => leave [] Γ 0).isSome

/-! ## Statements -/

/-- What is known after a scope that has `n` variables around it: `Γ` if its end was reached, and all of `X`
that leaves this scope. -/
def arrive (G : Env) (n : Nat) : Env → Exits → Option Env
  | Γ, [] => some Γ
  | Γ, (0, Δ) :: X => do arrive G n (← joinEnv G Γ (← leave G Δ n)) X
  | Γ, (_ + 1, _) :: X => arrive G n Γ X

/-- The exits that go on to a scope further out. -/
def further : Exits → Exits
  | [] => []
  | (0, _) :: X => further X
  | (j + 1, Δ) :: X => (j, Δ) :: further X

/-- Nothing runs after this, so every variable can be anything: it can be used, and it is gone. -/
def nowhere (G Γ : Env) : Option Env :=
  norm G (Γ.mapIdx fun x i => if x < G.length then i else { Info.new i.ty [] with gone := true })

/-- Gives what is known after the statement, and at every `exit` in it. -/
def check (fns : List Fn) (G : Env) : Env → Stmt → Option (Env × Exits)
  | Γ, .skip => some (Γ, [])
  | Γ, .seq a b => do
    let (Γ, X) ← check fns G Γ a
    let (Γ, Y) ← check fns G Γ b
    some (Γ, X ++ Y)
  | Γ, .letv r => do some (← checkRhs G Γ r, [])
  | Γ, .decl t => do some (← norm G (Γ ++ [.empty t]), [])
  | Γ, .assign x y => do
    let Γ ← takeVar G Γ y
    -- Pointers made from a `&mut` in `x` don't depend on `x` itself, so they stay usable.
    let Γ ← norm G (drop Γ fun z _ => z == x)
    let (Γ, i) ← grab Γ
    let j ← Γ[x]?
    if j.quiet then do some (← norm G (Γ.set x i), []) else none
  | Γ, .store pl y => do
    let (Γ, t, _) ← checkStore G Γ pl y .place
    if t.quiet then some (Γ, []) else none
  | Γ, .swap pl y => do some (← checkSwap G Γ pl y <|> checkPut G Γ pl y, [])
  | Γ, .push pl y => do some ((← checkStore G Γ pl y .buffer).1, [])
  | Γ, .unlock pl y => do some (← (checkStore G Γ pl y .mutex).map (·.1) <|> checkUnlock G Γ pl y, [])
  | Γ, .block b => do
    let (Δ, X) ← check fns G Γ b
    some (← leave G Δ Γ.length, X)
  | Γ, .ite c a b => do
    let Γ ← checkInt G Γ c
    let (Δ₁, X) ← check fns G Γ a
    let Δ₁ ← leave G Δ₁ Γ.length
    let (Δ₂, Y) ← check fns G Γ b
    let Δ₂ ← leave G Δ₂ Γ.length
    some (← joinEnv G Δ₁ Δ₂, X ++ Y)
  | Γ, .while c b => do
    let body (Γ : Env) : Option (Env × Exits) := do
      let Γ ← checkInt G Γ c
      let (Δ, X) ← check fns G Γ b
      some (← leave G Δ Γ.length, X)
    let (Γ, X) ← findInv G body (8 * Γ.length + 8) Γ
    some (← checkInt G Γ c, X)
  | Γ, .split y => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    match i.ty with
    | .pair a b => do
      some (← give G (← give G Γ a (part a [.fst] false i.tgt)) b (part b [.snd] false i.tgt), [])
    | _ => none
  | Γ, .when y a b => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    match i.ty with
    | .sum ta tb => do
      let (Δ₁, X) ← check fns G (← give G Γ ta (part ta [.inl] false i.tgt)) a
      let Δ₁ ← leave G Δ₁ Γ.length
      let (Δ₂, Y) ← check fns G (← give G Γ tb (part tb [.inr] false i.tgt)) b
      let Δ₂ ← leave G Δ₂ Γ.length
      some (← joinEnv G Δ₁ Δ₂, X ++ Y)
    | _ => none
  | Γ, .peek m ta tb pl a b => do
    let (Γ, t, l) ← usePlace G Γ m pl
    if t = .sum ta.open tb.open then do
      let (Δ₁, X) ← check fns G (← give G Γ (.ref m ta) (l.map (·.aim m ta.open.noRef true))) a
      let Δ₁ ← leave G Δ₁ Γ.length
      let (Δ₂, Y) ← check fns G (← give G Γ (.ref m tb) (l.map (·.aim m tb.open.noRef true))) b
      let Δ₂ ← leave G Δ₂ Γ.length
      some (← joinEnv G Δ₁ Δ₂, X ++ Y)
    else none
  | Γ, .scope b => do
    let (Δ, X) ← check fns G Γ b
    some (← arrive G Γ.length (← leave G Δ Γ.length) X, further X)
  | Γ, .exit j => do some (← nowhere G Γ, [(j, Γ)])
  | Γ, .stop => do some (← nowhere G Γ, [])
  | Γ, .call f ys => do
    let F ← fns[f]?
    some (← checkCall G Γ F ys, [])
  -- Only the signature of the value's type is known here.
  | Γ, .callv y ys => do
    let (Γ, i) ← grab (← takeVar G Γ y)
    let Γ ← norm G Γ
    match i.ty with
    | .fn n => do
      let F ← fns[n]?
      some (← checkCall G Γ F ys, [])
    | _ => none
  | Γ, .spawn f ys => do
    let F ← fns[f]?
    if F.canSpawn then some (← checkSend G ys F.params Γ, []) else none
  | Γ, .close d y => do
    let (Γ, i) ← grab (← takeVar G Γ d)
    let Γ ← norm G Γ
    match i.ty with
    | .due f => do
      let F ← fns[f]?
      some (← checkCall G Γ F [y], [])
    | _ => none
  | Γ, .given x b => do
    let i ← Γ[x]?
    if i.gone then some (Γ, []) else do
      let (Δ, X) ← check fns G (Γ.set x { i with ok := i.good, out := false }) b
      let Δ ← leave G Δ Γ.length
      -- If it may be gone, both are possible.
      if i.ok then some (Δ, X) else some (← joinEnv G (Γ.set x { i with gone := true }) Δ, X)
  | Γ, .free x => do
    let Γ ← norm G (drop Γ fun z _ => z == x)
    let j ← Γ[x]?
    if j.quiet then do some (← norm G (Γ.set x (.empty j.ty)), []) else none
  | Γ, .first y a b => do
    let (Γ₁, t, l) ← usePlace G Γ true ⟨y, []⟩
    match t with
    | .own t => do
      let (Δ₁, X) ← check fns G (← give G Γ₁ t.open (part t.open [.inn, .hd] false (← content Γ₁ (.own t) l))) a
      let Δ₁ ← leave G Δ₁ Γ₁.length
      let (Γ₂, _) ← grab (← takeVar G Γ y)
      let Γ₂ ← norm G Γ₂
      let (Δ₂, Y) ← check fns G Γ₂ b
      let Δ₂ ← leave G Δ₂ Γ₂.length
      some (← joinEnv G Δ₁ Δ₂, X ++ Y)
    | _ => none

/-- The body does what the signature says. -/
def checkFn (fns : List Fn) (F : Fn) : Bool :=
  let Γ := F.ghosts ++ F.frame
  F.ghosts.all (fun i => i.good && i.lent.isEmpty) &&
    match check fns F.ghosts Γ (F.body.shift F.ghosts.length) with
    | some (Δ, []) => match leave F.ghosts Δ (F.ghosts.length + 1) with
      | some Θ => Θ.le F.ghosts.length (F.ghosts ++ [F.ret])
      | none => false
    | _ => false

/-- A function with the signature of `F` can be used where the type is the signature of `S`. This doesn't look at a
body. It is the check for a call to `F`, made by a function that has the signature of `S` and gives its own arguments:
the arguments fit, what `F` stores is counted in `S`, and the result borrows no more than `S` says. `γ` says what each ghost
of `F` stands for. -/
def fitsBy (S F : Fn) (γ : List (List Spot)) : Bool :=
  let G := S.ghosts
  let args := G ++ F.frame.map (·.inst (look γ) F.ghosts.length G.length)
  let ret := G ++ [F.ret.inst (look γ) F.ghosts.length G.length]
  envOk G.length G && envOk G.length args && envOk G.length ret && (G ++ S.frame).le G.length args &&
    linkOk G G F γ && ret.le G.length (G ++ [S.ret])

/-- The same, with a guess for `γ`. If both have the same parameters, each ghost of `F` stands for the same one of `S`, and
maybe for more that `S` says. -/
def fits (S F : Fn) : Bool :=
  let G := S.ghosts
  let same := (List.range F.ghosts.length).map fun g => match G[g]? with
    | some i => [⟨g, [], false, i.ty.noRef, i.ok, false, []⟩]
    | none => []
  fitsBy S F (iter (guessStep F) (2 * F.ghosts.length + 2) (G, same)).2 || fitsBy S F (guess F (G ++ S.frame) G.length).2

/-- Every pair of a function and a function type is right. -/
def pairsOk (fns : List Fn) : Bool :=
  Defs.pairs.all fun p => match fns[p.1]?, fns[p.2]? with
    | some F, some S => fits S F
    | _, _ => false

/-- A whole program: its functions, the function values in it, and a block that starts with nothing. -/
def accepts (fns : List Fn) (p : Stmt) : Bool :=
  (fns.all (checkFn fns) && pairsOk fns) && match check fns [] [] (.block p) with
    | some (_, []) => true
    | _ => false

end Kraken
