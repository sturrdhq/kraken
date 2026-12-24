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

/-- A place a pointer may point at: field `f` of variable `x`, or somewhere inside that field if
`deep`. All items of a buffer count as one place. If `x` is a `&mut` pointer, this is a
place behind that pointer, and the pointer described was made from `x`. -/
structure Spot where
  x : Nat
  f : Fields
  deep : Bool
  /-- What the pointer points at has no pointers in it. -/
  flat : Bool
  deriving DecidableEq, Repr, Inhabited

/-- Two field paths overlap if one leads through the other. `p.a` and `p.b` don't. -/
def meets (f g : Fields) : Bool := f.isPrefixOf g || g.isPrefixOf f

def Spot.hits (e : Spot) (x : Nat) (f : Fields) : Bool := e.x == x && meets e.f f

/-- The same place, but further in: field `f` of it, or an item of the buffer at `f`. -/
def Spot.sub (e : Spot) (f : Fields) (item flat : Bool) : Spot :=
  ⟨e.x, if e.deep then e.f else e.f ++ f, e.deep || item, e.flat || flat⟩

/-- `a` stands for `e` too. -/
def Spot.covers (a e : Spot) : Bool :=
  a.x == e.x && (!a.flat || e.flat) && ((a.f == e.f && a.deep == e.deep) || (a.deep && a.f.isPrefixOf e.f))

/-- Every place in `b` is also in `b'`. -/
def covered (b b' : List Spot) : Bool := b.all fun e => b'.any (·.covers e)

structure Info where
  ty : Ty
  ok : Bool
  /-- Every place that a pointer in here may point at, and the `&mut` pointers it was made from. -/
  tgt : List Spot
  /-- Can't be used, because it may have been moved out. If it is still there, the rest is right. -/
  out : Bool
  deriving DecidableEq, Repr, Inhabited

abbrev Env := List Info

/-- The rest of the entry can be trusted. -/
def Info.good (i : Info) : Bool := i.ok || i.out
def Info.dead (i : Info) : Info := { i with ok := false, out := false }
def Info.taken (i : Info) : Info := { i with ok := false, out := true }

/-- Types a variable can have. A `&mut` can't be stored in a container or pointed at yet. -/
def Ty.varOk : Ty → Bool
  | .ref _ t => t.plain
  | t => t.plain

def Ty.isMutRef : Ty → Bool
  | .ref m _ => m
  | _ => false

def goodAt (Γ : Env) (x : Nat) : Bool := match Γ[x]? with | some i => i.good | none => false

/-- `x` is a `&mut` pointer that has ended. Pointers made from it can still be used. -/
def ended (Γ : Env) (x : Nat) : Bool :=
  match Γ[x]? with | some i => i.ty.isMutRef && !i.good | none => false

/-- `i` has a type a variable can have, and points only into variables that can be trusted. -/
def infoOk (Γ : Env) (i : Info) : Bool := i.ty.varOk && i.tgt.all fun e => goodAt Γ e.x

def envOk (Γ : Env) : Bool :=
  (List.range Γ.length).all fun x => match Γ[x]? with
    | some i => !i.good || (infoOk Γ i && i.tgt.all fun e => e.x != x)
    | none => true

/-- Inside a function, the first variables of `Γ` stand for the places that the arguments may point
at. They are the function's `G`, and nothing may change what is known about them. -/
def norm (G Γ : Env) : Option Env := if envOk Γ && decide (Γ.take G.length = G) then some Γ else none

def iter {α} (f : α → α) : Nat → α → α
  | 0, a => a
  | n + 1, a => iter f n (f a)

/-- Whatever points into an unusable variable becomes unusable. -/
def settle (Γ : Env) : Env :=
  iter (fun Γ => Γ.map fun i => if i.tgt.all fun e => goodAt Γ e.x then i else i.dead) Γ.length Γ

/-- Forget the `&mut` pointers that have ended. -/
def Info.trim (Γ : Env) (i : Info) : Info := { i with tgt := i.tgt.filter fun e => !ended Γ e.x }

/-- The variables chosen by `g` become unusable, and so does whatever points into them. -/
def drop (Γ : Env) (g : Nat → Info → Bool) : Env :=
  let Δ := Γ.mapIdx fun y i => if g y i then i.dead else i
  settle (Δ.map (·.trim Δ))

/-- `x.f` is changed, moved or borrowed with `&mut`: every pointer into it becomes unusable. -/
def killWrite (Γ : Env) (x : Nat) (f : Fields) : Env := drop Γ fun _ i => i.tgt.any (·.hits x f)

/-- `x.f` is read or borrowed with `&`: every `&mut` into it becomes unusable. -/
def killRead (Γ : Env) (x : Nat) (f : Fields) : Env :=
  drop Γ fun _ i => i.ty.isMutRef && i.tgt.any (·.hits x f)

def kill (m : Bool) (Γ : Env) (x : Nat) (f : Fields) : Env :=
  if m then killWrite Γ x f else killRead Γ x f

/-- A usable variable. -/
def live (Γ : Env) (x : Nat) : Option Info :=
  match Γ[x]? with
  | some i => if i.ok then some i else none
  | none => none

def fieldTy : Ty → Fields → Option Ty
  | t, [] => some t
  | .pair a _, false :: f => fieldTy a f
  | .pair _ b, true :: f => fieldTy b f
  | _, _ => none

/-- The type at a place. Changing something needs a `&mut` pointer. -/
def placeTy (i : Info) (m : Bool) : Place → Option Ty
  | .var _ => some i.ty
  | .deref _ => match i.ty with
    | .ref m' t => if m && !m' then none else some t
    | _ => none

/-- The variables whose data a place may be in, if a pointer can be stored there. -/
def Place.roots (i : Info) : Place → List Nat
  | .var x => [x]
  | .deref _ => (i.tgt.filter (!·.flat)).map (·.x)

/-- Where a new pointer to `pl.f`, or to an item of the buffer there, points. A pointer made from a
`&` doesn't depend on that `&`, only on what it points at. -/
def Place.tgts (i : Info) (f : Fields) (item flat : Bool) : Place → List Spot
  | .var x => [⟨x, f, item, flat⟩]
  | .deref r => (if i.ty.isMutRef then [⟨r, f, item, flat⟩] else []) ++ i.tgt.map (·.sub f item flat)

/-- Where the pointers stored in the data at a place may point. -/
def Place.content (Γ : Env) (i : Info) : Place → List Spot
  | .var _ => i.tgt
  | .deref _ => i.tgt.flatMap fun e => if e.flat then [] else match Γ[e.x]? with
    | some j => if j.ty.isMutRef then [] else j.tgt
    | none => []

/-- Pointers only matter if the type can hold one. -/
def tgtFor (t : Ty) (b : List Spot) : List Spot := if t.noRef then [] else b

def checkInt (G Γ : Env) (x : Nat) : Option Env := do
  let Γ ← norm G (killRead Γ x [])
  let i ← live Γ x
  if i.ty = .int then some Γ else none

/-- Use a place, for writing if `m`. Gives the environment, the base variable and the type there. -/
def usePlace (G Γ : Env) (m : Bool) (pl : Place) (f : Fields) : Option (Env × Info × Ty) := do
  let Γ ← norm G (kill m Γ pl.base f)
  let i ← live Γ pl.base
  let t ← placeTy i m pl
  let t ← fieldTy t f
  if t.plain then some (Γ, i, t) else none

def takeVar (G Γ : Env) (y : Nat) : Option (Env × Info) := do
  let Γ ← norm G (killWrite Γ y [])
  let i ← live Γ y
  let Γ ← norm G (Γ.set y i.taken)
  if infoOk Γ i then some (Γ, i) else none

def checkRhs (G Γ : Env) : Rhs → Option (Env × Info)
  | .int _ => some (Γ, ⟨.int, true, [], false⟩)
  | .add y z => do
    let Γ ← checkInt G Γ y
    let Γ ← checkInt G Γ z
    let _ ← live Γ y
    some (Γ, ⟨.int, true, [], false⟩)
  | .new t => if t.plain then some (Γ, ⟨.own t, true, [], false⟩) else none
  | .move y => takeVar G Γ y
  | .copy pl f => do
    let (Γ, i, t) ← usePlace G Γ false pl f
    match t with
    | .int => some (Γ, ⟨.int, true, [], false⟩)
    | .ref false t' => some (Γ, ⟨.ref false t', true, pl.content Γ i, false⟩)
    | _ => none
  | .clone pl f => do
    let (Γ, i, t) ← usePlace G Γ false pl f
    some (Γ, ⟨t, true, tgtFor t (pl.content Γ i), false⟩)
  | .borrow m t pl f => do
    let (Γ, i, t') ← usePlace G Γ m pl f
    if t = t' then some (Γ, ⟨.ref m t, true, pl.tgts i f false t.noRef, false⟩) else none
  | .item m t pl f y => do
    let Γ ← checkInt G Γ y
    let (Γ, i, t') ← usePlace G Γ m pl f
    let _ ← live Γ y
    if t' = .own t then some (Γ, ⟨.ref m t, true, pl.tgts i f true t.noRef, false⟩) else none
  | .pop pl f => do
    let (Γ, i, t) ← usePlace G Γ true pl f
    match t with
    | .own t => some (Γ, ⟨t, true, tgtFor t (pl.content Γ i), false⟩)
    | _ => none
  | .len pl f => do
    let (Γ, _, t) ← usePlace G Γ false pl f
    match t with
    | .own _ => some (Γ, ⟨.int, true, [], false⟩)
    | _ => none
  | .pair y z => do
    let (Γ, iy) ← takeVar G Γ y
    let (Γ, iz) ← takeVar G Γ z
    let iy := iy.trim Γ
    if infoOk Γ iy && iy.tgt.all (·.x != z) then
      some (Γ, ⟨.pair iy.ty iz.ty, true, iy.tgt ++ iz.tgt, false⟩)
    else none

/-- Pointers to `tg` were stored in one of `roots`. -/
def absorb (Γ : Env) (roots : List Nat) (tg : List Spot) : Env :=
  Γ.mapIdx fun x j => if roots.contains x && !j.ty.isMutRef then
      if j.ok && covered tg j.tgt then j else { j with tgt := j.tgt ++ tg }
    else j

/-- Data from behind a `&mut` that the function was given, stored somewhere that the caller can still
see. That uses up the `&mut`: it can't change the data any more. -/
def release (G Γ : Env) (pl : Place) (tg : List Spot) : Option Env :=
  let seen := match Γ[pl.base]? with
    | some b => (pl.roots b).any fun x => decide (x < G.length)
    | none => false
  if seen then norm G (drop Γ fun y j => j.ty.isMutRef && tg.any (·.x == y)) else some Γ

/-- Store `y`'s value of type `t` at a place that is being changed. -/
def checkStore (G Γ : Env) (pl : Place) (f : Fields) (y : Nat) (want : Ty → Ty) : Option Env := do
  let (Γ, i) ← takeVar G Γ y
  let Γ ← release G Γ pl (tgtFor i.ty i.tgt)
  let (Γ, b, t) ← usePlace G Γ true pl f
  let i := i.trim Γ
  if t = want i.ty && i.ty.plain && infoOk Γ i then norm G (absorb Γ (pl.roots b) (tgtFor i.ty i.tgt)) else none

/-- End the scope of every variable from `n` on. -/
def leave (G Γ : Env) (n : Nat) : Option Env := norm G ((drop Γ fun y _ => decide (n ≤ y)).take n)

/-- `Δ` allows everything `Γ` does: a value that fits `Γ` also fits `Δ`. -/
def Env.le (Γ Δ : Env) : Bool :=
  Γ.length == Δ.length && (List.range Γ.length).all fun x =>
    match Γ[x]?, Δ[x]? with
    | some i, some j => i.ty = j.ty && (!j.good || (i.good && (!j.ok || i.ok) &&
        i.tgt.all fun e => j.tgt.any (·.covers e) || ended Δ e.x))
    | _, _ => false

def Info.join (i j : Info) : Info :=
  ⟨i.ty, i.ok && j.ok, i.tgt ++ j.tgt.filter fun e => !i.tgt.any (·.covers e), i.good && j.good && !(i.ok && j.ok)⟩

/-- What is known after either of two paths. The guess is computed, then verified. -/
def joinEnv (G Γ Δ : Env) : Option Env :=
  let J := List.zipWith Info.join Γ Δ
  let J := settle (J.map (·.trim J))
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
def Spot.via (γ : Nat → List Spot) (m n : Nat) (e : Spot) : List Spot :=
  if e.x < m then (γ e.x).map (·.sub e.f e.deep e.flat) else [⟨n + (e.x - m), e.f, e.deep, e.flat⟩]

def viaL (γ : Nat → List Spot) (m n : Nat) (l : List Spot) : List Spot := l.flatMap (·.via γ m n)

def Info.via (γ : Nat → List Spot) (m n : Nat) (i : Info) : Info := { i with tgt := viaL γ m n i.tgt }

structure Fn where
  /-- The places that the arguments may point at. `ok` means that the function may store something
  there, but only what the ghost's own places allow. -/
  ghosts : Env
  ret : Info
  params : List Info
  body : Stmt
  deriving Repr

/-- What the function's body starts with: an empty result, and the arguments. -/
def Fn.frame (F : Fn) : List Info := ⟨F.ret.ty, false, [], false⟩ :: F.params

/-- Move the arguments into new variables. -/
def checkArgs (G : Env) : List Nat → Env → Option Env
  | [], Γ => some Γ
  | y :: ys, Γ => do
    let (Γ, i) ← takeVar G Γ y
    let Γ ← norm G (Γ ++ [i])
    checkArgs G ys Γ

def look (γ : List (List Spot)) (g : Nat) : List Spot := (γ[g]?).getD []

/-- Everything that is stored behind ghost `i` is something the signature mentions. If the function
may store there, everything the signature mentions is already counted as stored. -/
def linkOk (G O : Env) (F : Fn) (γ : List (List Spot)) : Bool :=
  (List.range F.ghosts.length).all fun g => match F.ghosts[g]? with
    | none => true
    | some i => (look γ g).all fun y => match O[y.x]? with
      | none => false
      | some j => j.good && (y.flat || j.ty.isMutRef ||
          (covered j.tgt (viaL (look γ) F.ghosts.length O.length i.tgt) &&
            (!i.ok || ((decide (G.length ≤ y.x) || j.ok) &&
              covered (viaL (look γ) F.ghosts.length O.length i.tgt) j.tgt))))

/-- One step of working out what each ghost stands for in a call, from what is stored there. -/
def guessStep (F : Fn) (r : Env × List (List Spot)) : Env × List (List Spot) :=
  (List.range F.ghosts.length).foldl (fun (O, γ) g =>
    match F.ghosts[g]? with
    | none => (O, γ)
    | some i =>
      let all := viaL (look γ) F.ghosts.length O.length i.tgt
      let has := (look γ g).flatMap fun y => if y.flat then [] else match O[y.x]? with
        | some j => if j.ty.isMutRef then [] else j.tgt
        | none => []
      let γ := match i.tgt with
        | [] => γ
        | e :: _ => γ.modify e.x fun l => l ++ (has.filter fun a => !all.any (·.covers a))
      let O := if i.ok then O.mapIdx fun x j =>
          if (look γ g).any (fun y => y.x == x && !y.flat) && !j.ty.isMutRef then
            { j with tgt := j.tgt ++ all.filter fun a => !j.tgt.any (·.covers a) }
          else j
        else O
      (O, γ)) r

/-- Work out what each ghost stands for. `checkCall` verifies the result. -/
def guess (F : Fn) (Γ : Env) (n : Nat) : Env × List (List Spot) :=
  let γ := (List.range F.ghosts.length).map fun g =>
    (List.range F.params.length).flatMap fun k => match F.params[k]?, Γ[n + 1 + k]? with
      | some p, some i => if p.tgt.any (·.x == g) then i.tgt else []
      | _, _ => []
  iter (guessStep F) (2 * F.ghosts.length + 2) (Γ.take n, γ)

/-- A call. Only the signature of `F` is used. -/
def checkCall (G Γ : Env) (F : Fn) (ys : List Nat) : Option Env := do
  let n := Γ.length
  let Γ ← norm G (Γ ++ [⟨F.ret.ty, false, [], false⟩])
  let Γ ← checkArgs G ys Γ
  let (O, γ) := guess F Γ n
  let O ← norm G O
  let Θ ← norm G (O ++ F.frame.map (·.via (look γ) F.ghosts.length n))
  if O.length = n && Γ.le Θ && linkOk G O F γ then
    norm G (O ++ [F.ret.via (look γ) F.ghosts.length n])
  else none

/-! ## Statements -/

def check (fns : List Fn) (G : Env) : Env → Stmt → Option Env
  | Γ, .skip => some Γ
  | Γ, .seq a b => do let Γ ← check fns G Γ a; check fns G Γ b
  | Γ, .letv r => do
    let (Γ, i) ← checkRhs G Γ r
    if infoOk Γ i then norm G (Γ ++ [i]) else none
  | Γ, .decl t => norm G (Γ ++ [⟨t, false, [], false⟩])
  | Γ, .assign x y => do
    let (Γ, i) ← takeVar G Γ y
    let j ← Γ[x]?
    -- Pointers made from a `&mut` don't depend on the variable that held it.
    let Γ ← norm G (if j.ty.isMutRef then drop Γ fun z _ => z == x else killWrite Γ x [])
    let i := i.trim Γ
    if j.ty = i.ty && infoOk Γ i && i.tgt.all (·.x != x) then norm G (Γ.set x i) else none
  | Γ, .store pl f y => checkStore G Γ pl f y id
  | Γ, .push pl f y => checkStore G Γ pl f y .own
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
  F.ghosts.all (fun i => !i.ty.isMutRef) &&
    match check fns F.ghosts Γ (F.body.shift F.ghosts.length) with
    | some Δ => match leave F.ghosts Δ (F.ghosts.length + 1) with
      | some Θ => Θ.le (F.ghosts ++ [F.ret])
      | none => false
    | none => false

/-- A whole program: its functions, and a block that starts with nothing. -/
def accepts (fns : List Fn) (p : Stmt) : Bool :=
  fns.all (checkFn fns) && (check fns [] [] (.block p)).isSome

end Kraken
