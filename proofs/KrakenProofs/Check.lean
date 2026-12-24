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

/-- A place that a pointer depends on: `f` in variable `x`, or somewhere inside that if `deep`. All
items of a buffer count as one place.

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
  /-- Which part of a value has the pointer: the path to it, or to a list that it is in. -/
  src : List Step
  deriving DecidableEq, Repr, Inhabited

/-- Two paths overlap if one leads through the other. `p.a` and `p.b` don't. -/
def meets (f g : List Step) : Bool := f.isPrefixOf g || g.isPrefixOf f

def Spot.hits (e : Spot) (x : Nat) (f : List Step) : Bool := e.x == x && meets e.f f

/-- The same place, but further in: `f` of it. -/
def Spot.sub (e : Spot) (f : List Step) : Spot := { e with f := if e.deep then e.f else e.f ++ f }

/-- What is behind the `&mut` pointer at this place. -/
def Spot.go (e : Spot) : Spot := { e.sub [.go] with thru := true }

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
  /-- Its data can only be read, because a `&` to it was stored where the function's caller can use it. -/
  frozen : Bool
  deriving DecidableEq, Repr, Inhabited

def Info.new (t : Ty) (l : List Spot) : Info := ⟨t, true, l, false, false⟩
/-- A variable without a value. -/
def Info.empty (t : Ty) : Info := ⟨t, false, [], false, false⟩

abbrev Env := List Info

/-- The rest of the entry can be trusted. -/
def Info.good (i : Info) : Bool := i.ok || i.out
def Info.dead (i : Info) : Info := { i with ok := false, out := false }
def Info.taken (i : Info) : Info := { i with ok := false, out := true }

def goodAt (Γ : Env) (x : Nat) : Bool := match Γ[x]? with | some i => i.good | none => false

def envOk (Γ : Env) : Bool :=
  (List.range Γ.length).all fun x => match Γ[x]? with
    | some i => !i.good || i.tgt.all fun e => goodAt Γ e.x && e.x != x
    | none => true

/-- Inside a function, the first variables of `Γ` stand for the places that the arguments may point
at. They are the function's `G`, and nothing may change what is known about them. -/
def norm (G Γ : Env) : Option Env := if envOk Γ && decide (Γ.take G.length = G) then some Γ else none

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

/-- A usable variable. -/
def live (Γ : Env) (x : Nat) : Option Info :=
  match Γ[x]? with
  | some i => if i.ok then some i else none
  | none => none

/-- The pointers in the part `f` of a value, seen from there. -/
def Spot.within (f : List Step) (deep : Bool) (a : Spot) : Option Spot :=
  if a.src.isPrefixOf f then some { a with src := [] }
  else if f.isPrefixOf a.src then some { a with src := if deep then [] else a.src.drop f.length }
  else none

/-- The parts of a value, inside part `s`, that can have pointers in them. -/
def Ty.parts : Ty → List Step → List (List Step × Ty)
  | .pair a b, [] => (a.parts []).map (fun p => (.fst :: p.1, p.2)) ++ (b.parts []).map fun p => (.snd :: p.1, p.2)
  | .pair a _, .fst :: s => (a.parts s).map fun p => (.fst :: p.1, p.2)
  | .pair _ b, .snd :: s => (b.parts s).map fun p => (.snd :: p.1, p.2)
  | t, s => if t.noRef then [] else [(s, t)]

/-- Only what matters for the pointers in a value of type `t`. -/
def fit (t : Ty) (l : List Spot) : List Spot :=
  l.flatMap fun e => (t.parts e.src).map fun p => { e with src := p.1, mutable := e.mutable && !p.2.plain }

/-- What the pointers in a value of type `t`, stored at one of the places `l`, may depend on. -/
def content (Γ : Env) (t : Ty) (l : List Spot) : List Spot :=
  fit t (l.flatMap fun e => if e.thru || e.flat then [] else match Γ[e.x]? with
    | some j => j.tgt.filterMap (Spot.within e.f e.deep)
    | none => [])

/-- Follow a path. `t` is the type at the place so far, and `l` is what a pointer to it would depend on.
Changing something needs a `&mut` pointer all the way. What is behind a `&` doesn't depend on how the
`&` was reached. -/
def follow (Γ : Env) (m : Bool) : List Step → Ty → List Spot → Option (Ty × List Spot)
  | [], t, l => some (t, l)
  | .fst :: f, .pair a _, l => follow Γ m f a (l.map (·.sub [.fst]))
  | .snd :: f, .pair _ b, l => follow Γ m f b (l.map (·.sub [.snd]))
  | .go :: f, .ref true t, l => follow Γ m f t (l.map (·.go) ++ content Γ (.ref true t) l)
  | .go :: f, .ref false t, l => if m then none else follow Γ m f t (content Γ (.ref false t) l)
  | _, _, _ => none

def Spot.var (x : Nat) : Spot := ⟨x, [], false, false, true, false, []⟩

/-- Use a place, for writing if `m`. Gives the environment, the type there, and what a pointer to it
would depend on. -/
def usePlace (G Γ : Env) (m : Bool) (pl : Place) : Option (Env × Ty × List Spot) := do
  let Γ ← norm G (kill m Γ pl.x pl.f)
  let i ← live Γ pl.x
  if m && i.frozen then none else
    let (t, l) ← follow Γ m pl.f i.ty [.var pl.x]
    some (Γ, t, tidy l)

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
  if i.frozen then none else norm G (Γ.set y i.taken ++ [i])

/-- The places for a new pointer. -/
def Spot.aim (m flat item : Bool) (e : Spot) : Spot :=
  { e with mutable := m, flat := e.flat || flat, deep := e.deep || item }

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
    | .ref false _ => give G Γ t (content Γ t l)
    | _ => none
  | .clone pl => do
    let (Γ, t, l) ← usePlace G Γ false pl
    if t.plain then give G Γ t (content Γ t l) else none
  | .borrow m t pl => do
    let (Γ, t', l) ← usePlace G Γ m pl
    if t = t' then give G Γ (.ref m t) (l.map (·.aim m t.noRef false)) else none
  | .item m t pl y => do
    let Γ ← checkInt G Γ y
    let (Γ, t', l) ← usePlace G Γ m pl
    let _ ← live Γ y
    if t' = .own t then give G Γ (.ref m t) (l.map (·.aim m t.noRef true)) else none
  | .pop pl => do
    let (Γ, t, l) ← usePlace G Γ true pl
    match t with
    | .own t => give G Γ t (content Γ t (l.map (·.aim true false true)))
    | _ => none
  | .len pl => do
    let (Γ, t, _) ← usePlace G Γ false pl
    match t with
    | .own _ => give G Γ .int []
    | _ => none
  | .pair y z => do
    let Γ ← takeVar G Γ y
    let Γ ← takeVar G Γ z
    let (Γ, iz) ← grab Γ
    let (Γ, iy) ← grab Γ
    let part (s : Step) (e : Spot) : Spot := { e with src := s :: e.src }
    give G Γ (.pair iy.ty iz.ty) (iy.tgt.map (part .fst) ++ iz.tgt.map (part .snd))

/-- The variables whose data a place may be in, if a pointer can be stored there. -/
def roots (l : List Spot) : List Spot := l.filter fun e => !e.thru && !e.flat

/-- The same pointers, once their value is stored at `e`. -/
def Spot.into (e a : Spot) : Spot := { a with src := if e.deep then e.f else e.f ++ a.src }

/-- A value whose pointers depend on `tg` was stored at one of the places `l`. -/
def absorb (Γ : Env) (l tg : List Spot) : Env :=
  Γ.mapIdx fun x j =>
    let new := ((roots l).filter (·.x == x)).flatMap fun e => tg.map e.into
    if j.ok && covered new j.tgt then j else { j with tgt := j.tgt ++ new.filter fun a => !j.tgt.any (·.covers a) }

/-- The newest value has a pointer that was made from a `&mut` in variable `y`: a `&mut` one, if `m`. -/
def madeFrom (Γ : Env) (m : Bool) (y : Nat) : Bool :=
  match Γ.getLast? with
  | some j => j.tgt.any fun e => e.thru && e.x == y && (e.mutable || !m)
  | none => false

/-- The newest value is about to be stored somewhere that the function's caller can see. If it has
pointers made from a `&mut` that the function was given, that `&mut` can't be used to change the data any
more. It can still read the data, unless one of those pointers is a `&mut` too. -/
def release (G Γ : Env) (pl : Place) : Option Env := do
  let i ← Γ[pl.x]?
  let (_, l) ← follow Γ true pl.f i.ty [.var pl.x]
  if (roots l).any fun e => decide (e.x < G.length) then
    let mine (y : Nat) (b : Bool) : Bool := decide (G.length ≤ y) && b
    let Γ ← norm G (drop Γ fun y _ => mine y (madeFrom Γ true y))
    let Γ := Γ.mapIdx fun y i => { i with frozen := i.frozen || mine y (madeFrom Γ false y) }
    let j ← Γ.getLast?
    some (Γ.dropLast ++ [{ j with tgt := j.tgt.filter fun e => !(e.thru && decide (G.length ≤ e.x)) }])
  else some Γ

/-- Store `y`'s value at a place that has the type `want` for it, or as an item in the buffer there. -/
def checkStore (G Γ : Env) (pl : Place) (y : Nat) (item : Bool) : Option Env := do
  let Γ ← takeVar G Γ y
  let Γ ← release G Γ pl
  let (Γ, t, l) ← usePlace G Γ true pl
  let (Γ, i) ← grab Γ
  let Γ ← norm G Γ
  -- Behind a ghost, only what the signature allows can be stored.
  let mayStore (e : Spot) : Bool := decide (G.length ≤ e.x) || (live G e.x).isSome
  if t = (if item then .own i.ty else i.ty) && decide (pl.x < Γ.length) && (roots l).all mayStore then
    norm G (absorb Γ (l.map (·.aim true false item)) i.tgt)
  else none

/-- End the scope of every variable from `n` on. -/
def leave (G Γ : Env) (n : Nat) : Option Env := norm G ((drop Γ fun y _ => decide (n ≤ y)).take n)

/-- `Δ` allows everything `Γ` does: a value that fits `Γ` also fits `Δ`. -/
def Env.le (Γ Δ : Env) : Bool :=
  Γ.length == Δ.length && (List.range Γ.length).all fun x =>
    match Γ[x]?, Δ[x]? with
    | some i, some j => i.ty = j.ty && (!j.good || (i.good && (!j.ok || i.ok) && (!i.frozen || j.frozen) &&
        i.tgt.all fun e => j.tgt.any (·.covers e) || (e.thru && !goodAt Δ e.x)))
    | _, _ => false

def Info.join (i j : Info) : Info :=
  ⟨i.ty, i.ok && j.ok, i.tgt ++ j.tgt.filter fun e => !i.tgt.any (·.covers e), i.good && j.good && !(i.ok && j.ok),
    i.frozen || j.frozen⟩

/-- What is known after either of two paths. The guess is computed, then verified. -/
def joinEnv (G Γ Δ : Env) : Option Env :=
  let J := settle (List.zipWith Info.join Γ Δ)
  let J := J.map (·.trim J)
  if Γ.le J && Δ.le J then norm G J else none

/-- Look for facts that hold before every round of a loop, by adding what one round can change. -/
def findInv (G : Env) (body : Env → Option Env) : Nat → Env → Option Env
  | 0, _ => none
  | k + 1, Γ => do
    let Δ ← body Γ
    if Δ.le Γ then some Γ else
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

/-- Move the arguments into new variables. -/
def checkArgs (G : Env) : List Nat → Env → Option Env
  | [], Γ => some Γ
  | y :: ys, Γ => do checkArgs G ys (← takeVar G Γ y)

def look (γ : List (List Spot)) (g : Nat) : List Spot := (γ[g]?).getD []

/-- Everything that is stored behind ghost `i` is something the signature mentions. If the function
may store there, everything the signature mentions is already counted as stored. -/
def linkOk (G O : Env) (F : Fn) (γ : List (List Spot)) : Bool :=
  (List.range F.ghosts.length).all fun g => match F.ghosts[g]? with
    | none => true
    | some i => (look γ g).all fun y => match O[y.x]? with
      | none => false
      | some j => j.good && (y.flat || y.thru ||
          (covered (content O i.ty [y]) (instL (look γ) F.ghosts.length O.length i.tgt) &&
            (!i.ok || ((decide (G.length ≤ y.x) || j.ok) &&
              covered ((instL (look γ) F.ghosts.length O.length i.tgt).map y.into) j.tgt))))

/-- One step of working out what each ghost stands for in a call, from what is stored there. -/
def guessStep (F : Fn) (r : Env × List (List Spot)) : Env × List (List Spot) :=
  (List.range F.ghosts.length).foldl (fun (O, γ) g =>
    match F.ghosts[g]? with
    | none => (O, γ)
    | some i =>
      let all := instL (look γ) F.ghosts.length O.length i.tgt
      let has := (content O i.ty (look γ g)).filter fun a => !all.any (·.covers a)
      -- A new place goes to the first ghost that a pointer in the same part of the value points at.
      let γ := has.foldl (fun γ a => match i.tgt.find? fun e => meets e.src a.src && !e.thru with
        | some e => γ.modify e.x fun l => if l.any (·.covers { a with src := [] }) then l else l ++ [{ a with src := [] }]
        | none => γ) γ
      let O := if i.ok then O.mapIdx fun x j =>
          let new := ((roots (look γ g)).filter (·.x == x)).flatMap fun y => all.map y.into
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

/-- `F` may store a pointer made from a `&mut` in variable `y` somewhere that this function's caller can
see. As in `release`, that `&mut` can't be used after the call. -/
def passedOn (G : Env) (F : Fn) (Γ : Env) (n : Nat) (γ : List (List Spot)) (y : Nat) : Bool :=
  (List.range F.ghosts.length).any fun g => match F.ghosts[g]? with
    | some i => i.ok && (roots (look γ g)).any (fun a => decide (a.x < G.length)) &&
        !(covered (instL (look γ) F.ghosts.length n i.tgt) (content Γ i.ty (look γ g))) &&
        (instL (look γ) F.ghosts.length n i.tgt).any fun e => e.thru && e.x == y
    | none => false

/-- A call. Only the signature of `F` is used. -/
def checkCall (G Γ : Env) (F : Fn) (ys : List Nat) : Option Env := do
  let n := Γ.length
  let Γ ← norm G (Γ ++ [.empty F.ret.ty])
  let Γ ← checkArgs G ys Γ
  let Γ ← norm G (drop Γ fun y _ => decide (G.length ≤ y) && passedOn G F Γ n (guess F Γ n).2 y)
  let (O, γ) := guess F Γ n
  let O ← norm G O
  let Θ ← norm G (O ++ F.frame.map (·.inst (look γ) F.ghosts.length n))
  if O.length = n && Γ.le Θ && linkOk G O F γ then
    norm G (O ++ [F.ret.inst (look γ) F.ghosts.length n])
  else none

/-! ## Statements -/

def check (fns : List Fn) (G : Env) : Env → Stmt → Option Env
  | Γ, .skip => some Γ
  | Γ, .seq a b => do let Γ ← check fns G Γ a; check fns G Γ b
  | Γ, .letv r => checkRhs G Γ r
  | Γ, .decl t => norm G (Γ ++ [.empty t])
  | Γ, .assign x y => do
    let Γ ← takeVar G Γ y
    -- Pointers made from a `&mut` in `x` don't depend on `x` itself, so they stay usable.
    let Γ ← norm G (drop Γ fun z _ => z == x)
    let (Γ, i) ← grab Γ
    let j ← Γ[x]?
    if j.ty = i.ty then norm G (Γ.set x i) else none
  | Γ, .store pl y => checkStore G Γ pl y false
  | Γ, .push pl y => checkStore G Γ pl y true
  | Γ, .block b => do let Δ ← check fns G Γ b; leave G Δ Γ.length
  | Γ, .ite c a b => do
    let Γ ← checkInt G Γ c
    let Δ₁ ← check fns G Γ a
    let Δ₁ ← leave G Δ₁ Γ.length
    let Δ₂ ← check fns G Γ b
    let Δ₂ ← leave G Δ₂ Γ.length
    joinEnv G Δ₁ Δ₂
  | Γ, .while c b => do
    let body (Γ : Env) : Option Env := do
      let Γ ← checkInt G Γ c
      let Δ ← check fns G Γ b
      leave G Δ Γ.length
    let Γ ← findInv G body (8 * Γ.length + 8) Γ
    checkInt G Γ c
  | Γ, .call f ys => do let F ← fns[f]?; checkCall G Γ F ys

/-- The body does what the signature says. -/
def checkFn (fns : List Fn) (F : Fn) : Bool :=
  let Γ := F.ghosts ++ F.frame
  F.ghosts.all (fun i => i.good && !i.frozen) &&
    match check fns F.ghosts Γ (F.body.shift F.ghosts.length) with
    | some Δ => match leave F.ghosts Δ (F.ghosts.length + 1) with
      | some Θ => Θ.le (F.ghosts ++ [F.ret])
      | none => false
    | none => false

/-- A whole program: its functions, and a block that starts with nothing. -/
def accepts (fns : List Fn) (p : Stmt) : Bool :=
  fns.all (checkFn fns) && (check fns [] [] (.block p)).isSome

end Kraken
