/-!
# Values and memory

Owned data is a tree: a variable holds its value directly, and a buffer (`own`) holds its items.
Every buffer has a number that is never used twice, so a stale pointer can always be detected.
A pointer records which variable it points into, the path from there, and the number of the
buffer (or variable slot) it was made from.

Pointers can be kept anywhere: in struct fields, in enums, in lists, and behind other pointers. That
includes `&mut` pointers. So a place like `w.r.a` can go through several pointers.
-/

namespace Kraken

/-- The two ends of a channel. -/
inductive End
  | sender | receiver
  deriving DecidableEq, Repr, Inhabited

inductive Ty
  | int
  /-- A growable buffer of items: `[T]`, `str` and maps all behave like this. -/
  | own (item : Ty)
  /-- One value in its own piece of memory. Kraken makes these by itself, for `Node?` in a `Node` and for
  the data in an `Expr` that is another `Expr`. -/
  | box (inside : Ty)
  /-- Two values stored inline: structs and fixed-size arrays are nested pairs. -/
  | pair (a b : Ty)
  /-- One of two values, stored inline, and which of them it is. Enums are nested sums, and `T?` is
  `sum int T`, where `int` stands for `none`. -/
  | sum (a b : Ty)
  /-- `Mutex[T]`: a value that can be changed through a `&`, but only by who has locked it. -/
  | mutex (inside : Ty)
  /-- `Mutex[T]` once other tasks can reach it. The value isn't in the task's own memory. It has no pointers. -/
  | cell (inside : Ty)
  /-- `Shared[T]`: a value without pointers that several tasks can read. -/
  | shared (inside : Ty)
  /-- `Sender[T]` or `Receiver[T]`: an end of a channel. Tasks put values in at one end, and others take them out at the
  other one. The values aren't in the task's own memory. They have no pointers. -/
  | chan (e : End) (inside : Ty)
  | ref (mutable : Bool) (target : Ty)
  /-- A type by its name. Its definition is in `Defs`, and may mention the same name again. Names can only
  be used right inside `own`, `box`, `ref` and the ones for tasks: a struct that has itself inline would be endless. -/
  | name (n : Nat)
  /-- The part of a struct that says "this still has to close". A Kraken struct with `auto fn close(self)` is a
  `pair (due f) t`, where `t` has its fields and `f` is the number of the function `close`. -/
  | due (f : Nat)
  /-- A function value. `n` is the number of its type, which is an entry in the program's list of functions. Only the
  signature of that entry counts, so an entry can be there just to be a type. -/
  | fn (n : Nat)
  deriving DecidableEq, Repr, Inhabited

/-- `t` can't have a pointer in it, and no `mutex`, which only one task can use. So a value of this type can be
given to another task. `f` says the same about each name. -/
def Ty.noRefBy (f : Nat → Bool) : Ty → Bool
  | .int => true
  | .own t => t.noRefBy f
  | .box t => t.noRefBy f
  | .mutex _ => false
  | .cell t => t.noRefBy f
  | .shared t => t.noRefBy f
  | .chan _ t => t.noRefBy f
  | .pair a b => a.noRefBy f && b.noRefBy f
  | .sum a b => a.noRefBy f && b.noRefBy f
  | .ref _ _ => false
  | .name n => f n
  | .due _ => true
  | .fn _ => true

/-- `t` can't have a `&mut` in it, or anything for tasks, or anything that closes itself. `f` says the same about
each name. What a pointer points at doesn't matter: it isn't in the value. -/
def Ty.plainBy (f : Nat → Bool) : Ty → Bool
  | .int => true
  | .own t => t.plainBy f
  | .box t => t.plainBy f
  | .mutex _ => false
  | .cell _ => false
  | .shared _ => false
  | .chan _ _ => false
  | .pair a b => a.plainBy f && b.plainBy f
  | .sum a b => a.plainBy f && b.plainBy f
  | .ref m _ => !m
  | .name n => f n
  | .due _ => false
  | .fn _ => true

/-- Nothing in a `t` closes itself, so a `t` can just be freed. `f` says the same about each name. What a pointer
points at doesn't matter. -/
def Ty.quietBy (f : Nat → Bool) : Ty → Bool
  | .int => true
  | .own t => t.quietBy f
  | .box t => t.quietBy f
  | .mutex t => t.quietBy f
  | .cell t => t.quietBy f
  | .shared t => t.quietBy f
  -- The values in a channel don't go away with one end of it.
  | .chan _ _ => true
  | .pair a b => a.quietBy f && b.quietBy f
  | .sum a b => a.quietBy f && b.quietBy f
  | .ref _ _ => true
  | .name n => f n
  | .due _ => false
  | .fn _ => true

/-- The program's named types. What is said about a name has to be true of its definition. -/
class Defs where
  body : Nat → Ty
  noRef : Nat → Bool
  plain : Nat → Bool
  quiet : Nat → Bool
  noRef_ok : ∀ n, noRef n = true → (body n).noRefBy noRef = true
  plain_ok : ∀ n, plain n = true → (body n).plainBy plain = true
  quiet_ok : ∀ n, quiet n = true → (body n).quietBy quiet = true
  /-- Function values. `(f, n)` means that a function with the signature of entry `f` can be used where the type is
  entry `n`. The checker looks at every pair. -/
  pairs : List (Nat × Nat) := []

/-- Function `f` can be used as a value of type `n`: they are the same, or the pairs lead from `f` to `n`. -/
inductive Defs.Fits [d : Defs] (f : Nat) : Nat → Prop
  | self : Fits f f
  | step {n k : Nat} : Fits f n → (n, k) ∈ d.pairs → Fits f k

/-- One step on the way to a value. `go` follows a pointer. It only occurs in the paths that programs
write, like `w.r.a`. The path in a pointer never has it, because it stays in one variable. -/
inductive Step
  | inn | hd | tl | fst | snd | inl | inr | go | lock
  deriving DecidableEq, Repr

/-- Steps into something that counts as one place: a list, a box, an enum or a mutex. -/
def Step.inside : Step → Bool
  | .inn | .inl | .inr | .lock | .hd | .tl => true
  | _ => false

/-- The path stays outside lists, boxes, enums and mutexes. -/
def Clean (p : List Step) : Prop := ∀ s, s ∈ p → s.inside = false

/-- The same path, but every item of a list counts as the first one. The checker doesn't know which item it is. -/
def bare (p : List Step) : List Step := p.filter (· != .tl)

/-- The `&mut` pointers that something was reached through. Each has its number, and the path that was
followed behind it. -/
abbrev Trail := List (Nat × List Step)

structure Ptr where
  mutable : Bool
  root : Nat
  path : List Step
  stamp : Nat
  ty : Ty
  /-- `id` and `via` are only for the proof. No rule in `Lang.lean` looks at them. `id` is a number
  that no other pointer gets, and `via` is how the pointer was made. -/
  id : Nat
  via : Trail
  deriving DecidableEq, Repr

inductive Val
  | int (n : Int)
  | moved
  | ptr (p : Ptr)
  /-- Buffer `c`, with a list of items, or with one value if it is a box. -/
  | own (c : Nat) (t : Ty) (items : Val)
  | pr (a b : Val)
  /-- One of two values. `t` is the type that the other one would have. -/
  | inl (t : Ty) (v : Val)
  | inr (t : Ty) (v : Val)
  /-- A list with the value of type `t` in the mutex, or an empty list while it is locked. -/
  | mutex (t : Ty) (items : Val)
  /-- Mutex number `k` of the ones for a `t`. What is in it is in `World`. -/
  | cell (t : Ty) (k : Nat)
  /-- `Shared[T]`. In a real program every task has a pointer to one value and a count of the pointers. Nobody can
  change it, so here each task has its own copy, in buffer `c`. -/
  | shared (c : Nat) (t : Ty) (v : Val)
  /-- An end of channel number `k` of the ones for a `t`. What is in it is in `World`. -/
  | chan (e : End) (t : Ty) (k : Nat)
  /-- The struct around this still has to close, with function `f`. Its number `c` counts as a buffer, so it can't
  be used twice, and it can't be forgotten. -/
  | due (f c : Nat)
  /-- Function `f`, as a value of type `n`. A real program only has the address of the function. -/
  | fn (f n : Nat)
  | nil
  | cons (a rest : Val)
  deriving Repr, Inhabited

/-- `p` is true of this value, or of one inside it. A value behind a pointer isn't inside. -/
def Val.any (p : Val → Bool) : Val → Bool
  | .own c t xs => p (.own c t xs) || xs.any p
  | .shared c t v => p (.shared c t v) || v.any p
  | .pr a b => p (.pr a b) || a.any p || b.any p
  | .cons a b => p (.cons a b) || a.any p || b.any p
  | .inl t a => p (.inl t a) || a.any p
  | .inr t b => p (.inr t b) || b.any p
  | .mutex t xs => p (.mutex t xs) || xs.any p
  | v => p v

/-- Which buffers are allocated. -/
abbrev Mem := Nat → Bool

def Mem.set (m : Mem) (c : Nat) (b : Bool) : Mem := fun c' => if c' = c then b else m c'

/-- The value at a path, with the number of the innermost buffer passed on the way. -/
def Val.at : Val → Nat → List Step → Option (Val × Nat)
  | v, c, [] => some (v, c)
  | .own c' _ xs, _, .inn :: p => xs.at c' p
  | .shared c' _ v, _, .inn :: p => v.at c' p
  | .cons a _, c, .hd :: p => a.at c p
  | .cons _ b, c, .tl :: p => b.at c p
  | .pr a _, c, .fst :: p => a.at c p
  | .pr _ b, c, .snd :: p => b.at c p
  | .inl _ a, c, .inl :: p => a.at c p
  | .inr _ b, c, .inr :: p => b.at c p
  | .mutex _ xs, c, .lock :: p => xs.at c p
  | _, _, _ :: _ => none

/-- Replace the value at a path. -/
def Val.set : Val → List Step → Val → Val
  | _, [], w => w
  | .own c t xs, .inn :: p, w => .own c t (xs.set p w)
  | .shared c t v, .inn :: p, w => .shared c t (v.set p w)
  | .cons a b, .hd :: p, w => .cons (a.set p w) b
  | .cons a b, .tl :: p, w => .cons a (b.set p w)
  | .pr a b, .fst :: p, w => .pr (a.set p w) b
  | .pr a b, .snd :: p, w => .pr a (b.set p w)
  | .inl t a, .inl :: p, w => .inl t (a.set p w)
  | .inr t b, .inr :: p, w => .inr t (b.set p w)
  | .mutex t xs, .lock :: p, w => .mutex t (xs.set p w)
  | v, _ :: _, _ => v

/-- Is every buffer on the way to a path still allocated? -/
def Val.pathLive (m : Mem) : Val → List Step → Bool
  | _, [] => true
  | .own c _ xs, .inn :: p => m c && xs.pathLive m p
  | .shared c _ v, .inn :: p => m c && v.pathLive m p
  | .cons a _, .hd :: p => a.pathLive m p
  | .cons _ b, .tl :: p => b.pathLive m p
  | .pr a _, .fst :: p => a.pathLive m p
  | .pr _ b, .snd :: p => b.pathLive m p
  | .inl _ a, .inl :: p => a.pathLive m p
  | .inr _ b, .inr :: p => b.pathLive m p
  | .mutex _ xs, .lock :: p => xs.pathLive m p
  | _, _ :: _ => true

/-- How often buffer `c` occurs in a value. -/
def Val.cnt (c : Nat) : Val → Nat
  | .own c' _ xs => (if c' = c then 1 else 0) + xs.cnt c
  | .shared c' _ v => (if c' = c then 1 else 0) + v.cnt c
  | .pr a b => a.cnt c + b.cnt c
  | .cons a b => a.cnt c + b.cnt c
  | .inl _ a => a.cnt c
  | .inr _ b => b.cnt c
  | .mutex _ xs => xs.cnt c
  | .due _ c' => if c' = c then 1 else 0
  | _ => 0

/-- Pointer `p` occurs in a value. -/
def Val.hasP (p : Ptr) : Val → Prop
  | .ptr q => q = p
  | .own _ _ xs => xs.hasP p
  | .shared _ _ v => v.hasP p
  | .pr a b => a.hasP p ∨ b.hasP p
  | .cons a b => a.hasP p ∨ b.hasP p
  | .inl _ a => a.hasP p
  | .inr _ b => b.hasP p
  | .mutex _ xs => xs.hasP p
  | _ => False

/-- Free everything a value owns. `none` means a buffer was freed twice. -/
def Val.free : Val → Mem → Option Mem
  | .own c _ xs, m => if m c then xs.free (m.set c false) else none
  | .shared c _ v, m => if m c then v.free (m.set c false) else none
  | .pr a b, m => (a.free m).bind b.free
  | .cons a b, m => (a.free m).bind b.free
  | .inl _ a, m => a.free m
  | .inr _ b, m => b.free m
  | .mutex _ xs, m => xs.free m
  | .due _ c, m => if m c then some (m.set c false) else none
  | _, m => some m

/-- Nothing in this value still has to close. -/
def Val.quiet : Val → Bool
  | .due _ _ => false
  | .own _ _ xs => xs.quiet
  | .shared _ _ v => v.quiet
  | .pr a b => a.quiet && b.quiet
  | .cons a b => a.quiet && b.quiet
  | .inl _ a => a.quiet
  | .inr _ b => b.quiet
  | .mutex _ xs => xs.quiet
  | _ => true

/-- A value goes away. That is a mistake if something in it hasn't closed. -/
def Val.drop (v : Val) (m : Mem) : Option Mem := if v.quiet then v.free m else none

theorem drop_of {v : Val} {m m' : Mem} (h : v.quiet = true) (hf : v.free m = some m') : v.drop m = some m' := by
  simp [Val.drop, h, hf]

/-! ## Named types, and types without pointers -/

/-- What a list, a box or a pointer really has: a name stands for its definition. -/
def Ty.open [d : Defs] : Ty → Ty
  | .name n => d.body n
  | t => t

def Ty.noRef [d : Defs] (t : Ty) : Bool := t.noRefBy d.noRef
/-- No `&mut` inside, nothing for tasks, and nothing that closes. Only such values can be copied with `.copy()`. -/
def Ty.plain [d : Defs] (t : Ty) : Bool := t.plainBy d.plain
/-- Nothing in a `t` closes itself. -/
def Ty.quiet [d : Defs] (t : Ty) : Bool := t.quietBy d.quiet

section
variable [d : Defs]
@[simp] theorem noRef_int : Ty.int.noRef = true := rfl
@[simp] theorem noRef_own (t : Ty) : (Ty.own t).noRef = t.noRef := rfl
@[simp] theorem noRef_box (t : Ty) : (Ty.box t).noRef = t.noRef := rfl
@[simp] theorem noRef_mutex (t : Ty) : (Ty.mutex t).noRef = false := rfl
@[simp] theorem noRef_cell (t : Ty) : (Ty.cell t).noRef = t.noRef := rfl
@[simp] theorem noRef_shared (t : Ty) : (Ty.shared t).noRef = t.noRef := rfl
@[simp] theorem noRef_chan (e : End) (t : Ty) : (Ty.chan e t).noRef = t.noRef := rfl
@[simp] theorem noRef_pair (a b : Ty) : (Ty.pair a b).noRef = (a.noRef && b.noRef) := rfl
@[simp] theorem noRef_sum (a b : Ty) : (Ty.sum a b).noRef = (a.noRef && b.noRef) := rfl
@[simp] theorem noRef_ref (m : Bool) (t : Ty) : (Ty.ref m t).noRef = false := rfl
@[simp] theorem noRef_due (f : Nat) : (Ty.due f).noRef = true := rfl
@[simp] theorem noRef_fn (n : Nat) : (Ty.fn n).noRef = true := rfl
@[simp] theorem plain_due (f : Nat) : (Ty.due f).plain = false := rfl
@[simp] theorem quiet_own (t : Ty) : (Ty.own t).quiet = t.quiet := rfl
@[simp] theorem quiet_box (t : Ty) : (Ty.box t).quiet = t.quiet := rfl
@[simp] theorem quiet_mutex (t : Ty) : (Ty.mutex t).quiet = t.quiet := rfl
@[simp] theorem quiet_shared (t : Ty) : (Ty.shared t).quiet = t.quiet := rfl
@[simp] theorem quiet_pair (a b : Ty) : (Ty.pair a b).quiet = (a.quiet && b.quiet) := rfl
@[simp] theorem quiet_sum (a b : Ty) : (Ty.sum a b).quiet = (a.quiet && b.quiet) := rfl
@[simp] theorem quiet_due (f : Nat) : (Ty.due f).quiet = false := rfl
@[simp] theorem plain_int : Ty.int.plain = true := rfl
@[simp] theorem plain_own (t : Ty) : (Ty.own t).plain = t.plain := rfl
@[simp] theorem plain_box (t : Ty) : (Ty.box t).plain = t.plain := rfl
@[simp] theorem plain_mutex (t : Ty) : (Ty.mutex t).plain = false := rfl
@[simp] theorem plain_cell (t : Ty) : (Ty.cell t).plain = false := rfl
@[simp] theorem plain_shared (t : Ty) : (Ty.shared t).plain = false := rfl
@[simp] theorem plain_chan (e : End) (t : Ty) : (Ty.chan e t).plain = false := rfl
@[simp] theorem plain_pair (a b : Ty) : (Ty.pair a b).plain = (a.plain && b.plain) := rfl
@[simp] theorem plain_sum (a b : Ty) : (Ty.sum a b).plain = (a.plain && b.plain) := rfl
@[simp] theorem plain_ref (m : Bool) (t : Ty) : (Ty.ref m t).plain = !m := rfl

theorem noRef_open {t : Ty} (h : t.noRef = true) : t.open.noRef = true := by
  cases t <;> first | exact h | exact d.noRef_ok _ h

theorem plain_open {t : Ty} (h : t.plain = true) : t.open.plain = true := by
  cases t <;> first | exact h | exact d.plain_ok _ h

theorem quiet_open {t : Ty} (h : t.quiet = true) : t.open.quiet = true := by
  cases t <;> first | exact h | exact d.quiet_ok _ h
end

/-- Leave out the names that have something to hide, until nothing changes. -/
def Defs.flags (test : (Nat → Bool) → Ty → Bool) (l : List Ty) : Nat → List Bool → List Bool
  | 0, f => f
  | k + 1, f => flags test l k (l.map (test fun n => (f[n]?).getD true))

def Defs.look (f : List Bool) (n : Nat) : Bool := (f[n]?).getD true

/-- What a test says about each name, for a list of definitions. -/
def Defs.table (test : (Nat → Bool) → Ty → Bool) (l : List Ty) : List Bool := flags test l l.length (l.map fun _ => true)

abbrev Defs.find (test : (Nat → Bool) → Ty → Bool) (l : List Ty) : Nat → Bool := look (table test l)

/-- What the test says about each name is true of its definition. -/
def Defs.good (test : (Nat → Bool) → Ty → Bool) (l : List Ty) : Bool :=
  let f := table test l
  (List.range l.length).all fun n => !look f n || test (look f) ((l[n]?).getD .int)

theorem Defs.good_ok {test : (Nat → Bool) → Ty → Bool} {l : List Ty} (h : good test l = true) (hi : ∀ f, test f .int = true)
    (n : Nat) (hn : find test l n = true) : test (find test l) ((l[n]?).getD .int) = true := by
  by_cases hl : n < l.length
  · have := List.all_eq_true.mp h n (List.mem_range.mpr hl)
    simpa [hn] using this
  · rw [List.getElem?_eq_none (Nat.le_of_not_lt hl)]; exact hi _

/-- The named types of a program, from a list of definitions, and the pairs of functions and function types. -/
@[instance_reducible] def Defs.of (l : List Ty) (pairs : List (Nat × Nat) := []) : Defs :=
  let body : Nat → Ty := fun n => (l[n]?).getD .int
  -- The tables are made only once.
  let a := table Ty.noRefBy l; let b := table Ty.plainBy l; let c := table Ty.quietBy l
  if h : (good Ty.noRefBy l = true ∧ good Ty.plainBy l = true) ∧ good Ty.quietBy l = true then
    { body, pairs, noRef := look a, plain := look b, quiet := look c
      noRef_ok := good_ok h.1.1 fun _ => rfl
      plain_ok := good_ok h.1.2 fun _ => rfl
      quiet_ok := good_ok h.2 fun _ => rfl }
  else { body, pairs, noRef := fun _ => false, plain := fun _ => false, quiet := fun _ => false
         noRef_ok := nofun, plain_ok := nofun, quiet_ok := nofun }

/-- `v.wt false t`: `v` is a complete value of type `t`. `v.wt true t`: `v` is a list of items of
type `t`. A value that was moved away has no type. -/
def Val.wt [Defs] : Val → Bool → Ty → Prop
  | .int _, false, .int => True
  | .ptr p, false, .ref m t => p.mutable = m ∧ p.ty = t
  | .own _ t xs, false, .own t' => t = t' ∧ xs.wt true t'.open
  | .own _ t x, false, .box t' => t = t' ∧ x.wt false t'.open
  | .pr a b, false, .pair s t => a.wt false s ∧ b.wt false t
  | .inl t a, false, .sum s t' => t = t' ∧ a.wt false s
  | .inr s b, false, .sum s' t => s = s' ∧ b.wt false t
  | .mutex t xs, false, .mutex t' => t = t' ∧ xs.wt true t'.open
  | .cell t _, false, .cell t' => t = t'
  | .chan e t _, false, .chan e' t' => e = e' ∧ t = t'
  | .shared _ t v, false, .shared t' => t = t' ∧ v.wt false t'.open
  | .due f _, false, .due f' => f = f'
  | .fn f n, false, .fn n' => n = n' ∧ Defs.Fits f n
  | .nil, true, _ => True
  | .cons a b, true, t => a.wt false t ∧ b.wt true t
  | _, _, _ => False

/-! ## Facts about paths -/

/-- Neither path leads through the other. -/
def Apart (p q : List Step) : Prop := ¬ p <+: q ∧ ¬ q <+: p

theorem Apart.symm {p q} (h : Apart p q) : Apart q p := ⟨h.2, h.1⟩

theorem Apart.cons {a b : Step} {p q} : Apart (a :: p) (b :: q) ↔ (a = b → Apart p q) := by
  unfold Apart
  simp only [List.cons_prefix_cons]
  constructor
  · rintro ⟨h1, h2⟩ rfl
    exact ⟨fun h => h1 ⟨rfl, h⟩, fun h => h2 ⟨rfl, h⟩⟩
  · intro h
    exact ⟨fun ⟨e, h'⟩ => (h e).1 h', fun ⟨e, h'⟩ => (h e.symm).2 h'⟩

theorem Apart.append {p q} (h : Apart p q) (r : List Step) : Apart (p ++ r) q := by
  refine ⟨fun h' => h.1 ((List.prefix_append p r).trans h'), fun h' => ?_⟩
  rcases List.prefix_or_prefix_of_prefix h' (List.prefix_append p r) with h2 | h2
  · exact h.2 h2
  · exact h.1 h2

theorem prefix_or_apart (p q : List Step) : p <+: q ∨ q <+: p ∨ Apart p q := by
  by_cases h1 : p <+: q
  · exact .inl h1
  · by_cases h2 : q <+: p
    · exact .inr (.inl h2)
    · exact .inr (.inr ⟨h1, h2⟩)

theorem at_append (v : Val) (c : Nat) (p q : List Step) :
    v.at c (p ++ q) = (v.at c p).bind fun r => r.1.at r.2 q := by
  induction p generalizing v c with
  | nil => simp [Val.at]
  | cons s p ih => cases v <;> cases s <;> simp [Val.at, ih]

/-- Writing at one path doesn't change what is at a separate path. -/
theorem at_set_apart (v w : Val) (c : Nat) (p q : List Step) (h : Apart p q) :
    (v.set p w).at c q = v.at c q := by
  induction p generalizing v c q with
  | nil => exact absurd List.nil_prefix h.1
  | cons s p ih =>
    cases q with
    | nil => exact absurd List.nil_prefix h.2
    | cons s' q =>
      rw [Apart.cons] at h
      cases v <;> cases s <;> cases s' <;> simp_all [Val.at, Val.set]

/-- Writing below a path changes the value there but not which buffer it is in. -/
theorem at_set_below (v w u : Val) (c c' : Nat) (q r : List Step) (h : v.at c q = some (u, c')) :
    (v.set (q ++ r) w).at c q = some (u.set r w, c') := by
  induction q generalizing v c with
  | nil => simp_all [Val.at]
  | cons s q ih => cases v <;> cases s <;> simp_all [Val.at, Val.set]

/-! ## Writing at a path: what it does to the contents -/

theorem cnt_set (v w u : Val) (c c0 c' : Nat) (p : List Step) (h : v.at c0 p = some (u, c')) :
    (v.set p w).cnt c + u.cnt c = v.cnt c + w.cnt c := by
  induction p generalizing v c0 with
  | nil => simp_all [Val.at, Val.set]; omega
  | cons s p ih =>
    cases v <;> cases s <;> simp_all only [Val.at, Val.set, Val.cnt, reduceCtorEq]
    all_goals have := ih _ _ h; omega

theorem hasP_set {v w : Val} {p : List Step} {q : Ptr} (h : (v.set p w).hasP q) :
    v.hasP q ∨ w.hasP q := by
  induction p generalizing v with
  | nil => simp only [Val.set] at h; exact .inr h
  | cons s p ih =>
    cases v <;> cases s <;> simp only [Val.set, Val.hasP] at h ⊢ <;> first
      | (exact .inl h)
      | (exact ih h)
      | (exact h.elim (fun h => (ih h).imp .inl id) fun h => .inl (.inr h))
      | (exact h.elim (fun h => .inl (.inl h)) fun h => (ih h).imp .inr id)

theorem hasP_at {v u : Val} {c c' : Nat} {p : List Step} {q : Ptr}
    (h : v.at c p = some (u, c')) (hq : u.hasP q) : v.hasP q := by
  induction p generalizing v c with
  | nil => simp_all [Val.at]
  | cons s p ih =>
    cases v <;> cases s <;> simp_all only [Val.at, Val.hasP, reduceCtorEq] <;> first
      | (exact ih h) | (exact .inl (ih h)) | (exact .inr (ih h))

theorem cnt_at {v u : Val} {c c' : Nat} {p : List Step} (a : Nat)
    (h : v.at c p = some (u, c')) : u.cnt a ≤ v.cnt a := by
  induction p generalizing v c with
  | nil => simp_all [Val.at]
  | cons s p ih =>
    cases v <;> cases s <;> simp_all only [Val.at, Val.cnt, reduceCtorEq]
    all_goals have := ih h; omega

/-- Writing at a path that doesn't exist does nothing. -/
theorem set_none {v w : Val} {c : Nat} {p : List Step} (h : v.at c p = none) : v.set p w = v := by
  induction p generalizing v c with
  | nil => simp [Val.at] at h
  | cons s p ih =>
    cases v <;> cases s <;> simp only [Val.at, Val.set] at h ⊢ <;> rw [ih h]

/-! ## Types -/

section
variable [d : Defs]

/-- A value has only one type. -/
theorem wt_unique {v : Val} {b : Bool} {t t' : Ty} (h : v.wt b t) (h' : v.wt false t') :
    b = false ∧ t = t' := by
  induction v generalizing b t t' with
  | pr x y ihx ihy =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [(ihx h.1 h'.1).2, (ihy h.2 h'.2).2]⟩
  | int n =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, rfl⟩
  | ptr p =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [← h.1, ← h.2, h'.1, h'.2]⟩
  | own c u xs ih =>
    -- A list of items is never one value too.
    cases t' <;> simp only [Val.wt] at h' <;> cases b <;> cases t <;> simp only [Val.wt] at h
    · exact ⟨rfl, by rw [← h.1, h'.1]⟩
    · cases (ih h'.2 h.2).1
    · cases (ih h.2 h'.2).1
    · exact ⟨rfl, by rw [← h.1, h'.1]⟩
  | mutex u xs ih | shared c u xs ih =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [← h.1, h'.1]⟩
  | chan e u k =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [← h.1, ← h.2, h'.1, h'.2]⟩
  | cell u k | due u k =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [← h, h']⟩
  | fn f k =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [← h.1, h'.1]⟩
  | inl u x ih | inr u x ih =>
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [← h.1, h'.1, (ih h.2 h'.2).2]⟩
  | _ => cases t' <;> simp only [Val.wt] at h'

/-- Replacing a value by one of the same type keeps everything around it well typed. -/
theorem wt_set {v u w : Val} {b : Bool} {t t' : Ty} {c c' : Nat} {p : List Step}
    (hv : v.wt b t) (h : v.at c p = some (u, c')) (hu : u.wt false t') (hw : w.wt false t') :
    (v.set p w).wt b t := by
  induction p generalizing v b t c with
  | nil =>
    simp only [Val.at, Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, _⟩ := h
    obtain ⟨rfl, rfl⟩ := wt_unique hv hu
    simp only [Val.set]; exact hw
  | cons s p ih =>
    cases v <;> cases s <;> simp only [Val.at, reduceCtorEq] at h
    case own.inn c1 u' xs =>
      cases b <;> cases t <;> simp only [Val.wt, Val.set] at hv ⊢ <;> exact ⟨hv.1, ih hv.2 h⟩
    case inl.inl u' x =>
      cases b <;> cases t <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨hv.1, ih hv.2 h⟩
    case inr.inr u' x =>
      cases b <;> cases t <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨hv.1, ih hv.2 h⟩
    case mutex.lock u' xs =>
      cases b <;> cases t <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨hv.1, ih hv.2 h⟩
    case shared.inn c1 u' x =>
      cases b <;> cases t <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨hv.1, ih hv.2 h⟩
    case cons.hd x y =>
      cases b <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨ih hv.1 h, hv.2⟩
    case cons.tl x y =>
      cases b <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨hv.1, ih hv.2 h⟩
    case pr.fst x y =>
      cases b <;> cases t <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨ih hv.1 h, hv.2⟩
    case pr.snd x y =>
      cases b <;> cases t <;> simp only [Val.wt, Val.set] at hv ⊢
      exact ⟨hv.1, ih hv.2 h⟩

theorem noRef_hasP {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) (ht : t.noRef) (p : Ptr) :
    ¬ v.hasP p := by
  induction v generalizing b t with
  | own c t' xs ih =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP, noRef_own, noRef_box] at h ht ⊢ <;>
      exact ih h.2 (noRef_open ht)
  | pr x y ihx ihy =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP, noRef_pair, Bool.and_eq_true] at h ht ⊢
    exact fun h' => h'.elim (ihx h.1 ht.1) (ihy h.2 ht.2)
  | cons x y ihx ihy =>
    cases b <;> simp only [Val.wt, Val.hasP] at h ⊢
    exact fun h' => h'.elim (ihx h.1 ht) (ihy h.2 ht)
  | inl u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP, noRef_sum, Bool.and_eq_true] at h ht ⊢
    exact ih h.2 ht.1
  | inr u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP, noRef_sum, Bool.and_eq_true] at h ht ⊢
    exact ih h.2 ht.2
  | mutex u xs ih => cases b <;> cases t <;> simp only [Val.wt, noRef_mutex, Bool.false_eq_true] at h ht
  | shared c u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP, noRef_shared] at h ht ⊢
    exact ih h.2 (noRef_open ht)
  | _ => cases b <;> cases t <;> simp_all [Val.wt, Val.hasP]

/-- If the type has nothing that closes, the value hasn't either. -/
theorem quiet_ok {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) (ht : t.quiet = true) : v.quiet = true := by
  induction v generalizing b t with
  | own c t' xs ih =>
    cases b <;> cases t <;> simp only [Val.wt, quiet_own, quiet_box] at h ht <;> exact ih h.2 (quiet_open ht)
  | shared c t' xs ih => cases b <;> cases t <;> simp only [Val.wt, quiet_shared] at h ht; exact ih h.2 (quiet_open ht)
  | mutex t' xs ih => cases b <;> cases t <;> simp only [Val.wt, quiet_mutex] at h ht; exact ih h.2 (quiet_open ht)
  | inl u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, quiet_sum, Bool.and_eq_true] at h ht
    exact ih h.2 ht.1
  | inr u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, quiet_sum, Bool.and_eq_true] at h ht
    exact ih h.2 ht.2
  | pr x y ihx ihy =>
    cases b <;> cases t <;> simp only [Val.wt, Val.quiet, quiet_pair, Bool.and_eq_true] at h ht ⊢
    exact ⟨ihx h.1 ht.1, ihy h.2 ht.2⟩
  | cons x y ihx ihy =>
    cases b <;> simp only [Val.wt, Val.quiet, Bool.and_eq_true] at h ⊢
    exact ⟨ihx h.1 ht, ihy h.2 ht⟩
  | due f c => cases b <;> cases t <;> simp only [Val.wt, quiet_due, Bool.false_eq_true] at h ht
  | _ => rfl

end

/-! ## Freeing -/

/-- If memory matches what a value and the rest of the program own, freeing the value succeeds,
and afterwards memory matches exactly the rest. So there is no double free and no leak. -/
theorem free_exact (v : Val) (m : Mem) (rest : Nat → Nat)
    (h : ∀ c, v.cnt c + rest c = if m c then 1 else 0) :
    ∃ m', v.free m = some m' ∧ (∀ c, rest c = if m' c then 1 else 0) ∧
      ∀ c, m c = false → m' c = false := by
  induction v generalizing m rest with
  | own c t xs ih | shared c t xs ih =>
    have hc : m c = true := by
      have := h c; simp only [Val.cnt, ite_true] at this
      split at this <;> first | assumption | omega
    obtain ⟨m', h1, h2, h3⟩ := ih (m.set c false) rest fun a => by
      have := h a
      simp only [Val.cnt] at this
      by_cases hac : a = c
      · subst hac
        rw [hc] at this
        simp only [Mem.set, ite_true] at this ⊢
        simp; omega
      · simp only [Mem.set, ite_eq_right hac]; rw [ite_eq_right (Ne.symm hac)] at this; omega
    refine ⟨m', by simp [Val.free, hc, h1], h2, fun a ha => h3 a ?_⟩
    simp only [Mem.set]; split <;> simp_all
  | pr a b iha ihb =>
    obtain ⟨m1, h1, h2, h3⟩ := iha m (fun c => b.cnt c + rest c) fun c => by
      have := h c; simp only [Val.cnt] at this; omega
    obtain ⟨m2, h1', h2', h3'⟩ := ihb m1 rest h2
    exact ⟨m2, by simp [Val.free, h1, h1'], h2', fun c hc => h3' c (h3 c hc)⟩
  | cons a b iha ihb =>
    obtain ⟨m1, h1, h2, h3⟩ := iha m (fun c => b.cnt c + rest c) fun c => by
      have := h c; simp only [Val.cnt] at this; omega
    obtain ⟨m2, h1', h2', h3'⟩ := ihb m1 rest h2
    exact ⟨m2, by simp [Val.free, h1, h1'], h2', fun c hc => h3' c (h3 c hc)⟩
  | inl t a ih | inr t a ih => exact ih m rest h
  | mutex t xs ih => exact ih m rest h
  | due f c =>
    have hc : m c = true := by
      have := h c; simp only [Val.cnt, ite_true] at this
      split at this <;> first | assumption | omega
    refine ⟨m.set c false, by simp [Val.free, hc], fun a => ?_, fun a ha => by simp only [Mem.set]; split <;> simp_all⟩
    have := h a
    simp only [Val.cnt] at this
    by_cases hac : a = c
    · subst hac
      rw [hc] at this
      simp only [Mem.set, ite_true] at this ⊢
      simp; omega
    · simp only [Mem.set, ite_eq_right hac]; rw [ite_eq_right (Ne.symm hac)] at this; omega
  | _ => exact ⟨m, rfl, fun a => by have := h a; simp only [Val.cnt] at this; omega, fun _ h => h⟩

/-- If every buffer in a value is allocated, every path through it is safe to follow. -/
theorem pathLive_of {v : Val} {m : Mem} (hh : ∀ c, v.cnt c ≠ 0 → m c = true) (p : List Step) :
    v.pathLive m p = true := by
  induction p generalizing v with
  | nil => cases v <;> rfl
  | cons s p ih =>
    cases v <;> cases s <;> simp only [Val.pathLive]
    case own.inn c t xs =>
      rw [hh c (by simp [Val.cnt]), ih fun a h => hh a (by simp only [Val.cnt]; omega)]; rfl
    case shared.inn c t xs =>
      rw [hh c (by simp [Val.cnt]), ih fun a h => hh a (by simp only [Val.cnt]; omega)]; rfl
    all_goals exact ih fun c h => hh c (by simp only [Val.cnt]; omega)

/-! ## Positions

Where a pointer is in a value, as a path. -/

/-- The value at a path. -/
def Val.get : Val → List Step → Option Val
  | v, [] => some v
  | .own _ _ xs, .inn :: p => xs.get p
  | .shared _ _ v, .inn :: p => v.get p
  | .cons a _, .hd :: p => a.get p
  | .cons _ b, .tl :: p => b.get p
  | .pr a _, .fst :: p => a.get p
  | .pr _ b, .snd :: p => b.get p
  | .inl _ a, .inl :: p => a.get p
  | .inr _ b, .inr :: p => b.get p
  | .mutex _ xs, .lock :: p => xs.get p
  | _, _ :: _ => none

theorem at_get {v u : Val} {c c' : Nat} {p : List Step} (h : v.at c p = some (u, c')) : v.get p = some u := by
  induction p generalizing v c with
  | nil => simp_all [Val.at, Val.get]
  | cons s p ih => cases v <;> cases s <;> simp only [Val.at, Val.get, reduceCtorEq] at h ⊢ <;> exact ih h

theorem get_append (v : Val) (p q : List Step) : v.get (p ++ q) = (v.get p).bind (·.get q) := by
  induction p generalizing v with
  | nil => simp [Val.get]
  | cons s p ih => cases v <;> cases s <;> simp [Val.get, ih]

theorem get_set_apart {v w : Val} {p q : List Step} (h : Apart p q) : (v.set p w).get q = v.get q := by
  induction p generalizing v q with
  | nil => exact absurd List.nil_prefix h.1
  | cons s p ih =>
    cases q with
    | nil => exact absurd List.nil_prefix h.2
    | cons s' q =>
      rw [Apart.cons] at h
      cases v <;> cases s <;> cases s' <;> simp_all [Val.get, Val.set]

theorem get_set {v w u : Val} {p : List Step} (h : v.get p = some u) : (v.set p w).get p = some w := by
  induction p generalizing v with
  | nil => simp [Val.get, Val.set]
  | cons s p ih => cases v <;> cases s <;> simp only [Val.get, Val.set, reduceCtorEq] at h ⊢ <;> exact ih h

theorem ptr_get {q : Ptr} {r : List Step} {u : Val} (h : (Val.ptr q).get r = some u) : r = [] ∧ u = .ptr q := by
  cases r with
  | nil => simp only [Val.get, Option.some.injEq] at h; exact ⟨rfl, h.symm⟩
  | cons s r => cases s <;> simp [Val.get] at h

/-- After writing `w` at `p`, a pointer is either in `w` or away from `p`. -/
theorem get_set_ptr {v w u : Val} {p ρ : List Step} {q : Ptr} (h : v.get p = some u)
    (hq : (v.set p w).get ρ = some (.ptr q)) :
    (∃ r, ρ = p ++ r ∧ w.get r = some (.ptr q)) ∨ (Apart p ρ ∧ v.get ρ = some (.ptr q)) := by
  have hw := get_set (w := w) h
  rcases prefix_or_apart p ρ with ⟨r, rfl⟩ | ⟨r, rfl⟩ | h'
  · rw [get_append, hw] at hq; exact .inl ⟨r, rfl, hq⟩
  · rw [get_append, hq] at hw
    obtain ⟨rfl, rfl⟩ := ptr_get hw
    exact .inl ⟨[], by simp, rfl⟩
  · rw [get_set_apart h'] at hq; exact .inr ⟨h', hq⟩

theorem get_hasP {v : Val} {p : List Step} {q : Ptr} (h : v.get p = some (.ptr q)) : v.hasP q := by
  induction p generalizing v with
  | nil => simp only [Val.get, Option.some.injEq] at h; subst h; rfl
  | cons s p ih =>
    cases v <;> cases s <;> simp only [Val.get, Val.hasP, reduceCtorEq] at h ⊢ <;> first
      | (exact ih h) | (exact .inl (ih h)) | (exact .inr (ih h))

/-- No path in a value goes through a pointer. -/
theorem get_noGo {v u : Val} {p : List Step} (h : v.get p = some u) : .go ∉ p := by
  induction p generalizing v with
  | nil => simp
  | cons s p ih =>
    cases v <;> cases s <;> simp only [Val.get, reduceCtorEq] at h <;> simpa using ih h

section
variable [d : Defs]

/-- The type at a path. The second part says that it's a list of items of that type. -/
def Ty.at : Ty → Bool → List Step → Option (Ty × Bool)
  | t, b, [] => some (t, b)
  | t, true, .hd :: p => t.at false p
  | t, true, .tl :: p => t.at true p
  | .own t, false, .inn :: p => t.open.at true p
  | .box t, false, .inn :: p => t.open.at false p
  | .shared t, false, .inn :: p => t.open.at false p
  | .pair a _, false, .fst :: p => a.at false p
  | .pair _ b, false, .snd :: p => b.at false p
  | .sum a _, false, .inl :: p => a.at false p
  | .sum _ b, false, .inr :: p => b.at false p
  | .mutex t, false, .lock :: p => t.open.at true p
  | _, _, _ :: _ => none

theorem Ty.at_append (t : Ty) (b : Bool) (p q : List Step) :
    t.at b (p ++ q) = (t.at b p).bind fun r => r.1.at r.2 q := by
  induction p generalizing t b with
  | nil => simp [Ty.at]
  | cons s p ih => cases t <;> cases b <;> cases s <;> simp [Ty.at, ih]

theorem wt_get {v u : Val} {b : Bool} {t : Ty} {p : List Step} (h : v.wt b t) (hp : v.get p = some u) :
    ∃ t' b', t.at b p = some (t', b') ∧ u.wt b' t' := by
  induction p generalizing v b t with
  | nil => simp only [Val.get, Option.some.injEq] at hp; subst hp; exact ⟨t, b, rfl, h⟩
  | cons s p ih =>
    cases v <;> cases s <;> simp only [Val.get, reduceCtorEq] at hp
    case own.inn => cases b <;> cases t <;> simp only [Val.wt] at h <;> exact ih h.2 hp
    case inl.inl => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.2 hp
    case inr.inr => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.2 hp
    case mutex.lock => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.2 hp
    case shared.inn => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.2 hp
    case cons.hd => cases b <;> simp only [Val.wt] at h; exact ih h.1 hp
    case cons.tl => cases b <;> simp only [Val.wt] at h; exact ih h.2 hp
    case pr.fst => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.1 hp
    case pr.snd => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.2 hp

theorem wt_ptr {v : Val} {t : Ty} {p : List Step} {q : Ptr} (h : v.wt false t) (hp : v.get p = some (.ptr q)) :
    t.at false p = some (.ref q.mutable q.ty, false) := by
  obtain ⟨t', b', h1, h2⟩ := wt_get h hp
  cases b' <;> cases t' <;> simp only [Val.wt] at h2
  rw [h1, h2.1, h2.2]

theorem at_noRef {t u : Ty} {b b' : Bool} {p : List Step} (h : t.at b p = some (u, b')) (ht : t.noRef) : u.noRef := by
  induction p generalizing t b with
  | nil => simp only [Ty.at, Option.some.injEq, Prod.mk.injEq] at h; exact h.1 ▸ ht
  | cons s p ih =>
    cases t <;> cases b <;> cases s <;> simp only [Ty.at, reduceCtorEq] at h <;>
      first | exact ih h ht | exact ih h (noRef_open ht) | (simp only [noRef_mutex, Bool.false_eq_true] at ht) |
        (simp only [noRef_pair, noRef_sum, Bool.and_eq_true] at ht; first | exact ih h ht.1 | exact ih h ht.2)

theorem at_plain {t u : Ty} {b b' : Bool} {p : List Step} (h : t.at b p = some (u, b')) (ht : t.plain) : u.plain := by
  induction p generalizing t b with
  | nil => simp only [Ty.at, Option.some.injEq, Prod.mk.injEq] at h; exact h.1 ▸ ht
  | cons s p ih =>
    cases t <;> cases b <;> cases s <;> simp only [Ty.at, reduceCtorEq] at h <;>
      first | exact ih h ht | exact ih h (plain_open ht) | (simp only [plain_mutex, plain_shared, Bool.false_eq_true] at ht) |
        (simp only [plain_pair, plain_sum, Bool.and_eq_true] at ht; first | exact ih h ht.1 | exact ih h ht.2)

/-- Where item `i` is in a list. -/
def itemPath (i : Nat) : List Step := List.replicate i .tl ++ [.hd]

/-- A `t` can have a pointer at `p`. This doesn't look at what a name stands for. -/
def Ty.refAt : Ty → List Step → Prop
  | .pair a b, p => (∃ r, p = .fst :: r ∧ a.refAt r) ∨ ∃ r, p = .snd :: r ∧ b.refAt r
  | .sum a b, p => (∃ r, p = .inl :: r ∧ a.refAt r) ∨ ∃ r, p = .inr :: r ∧ b.refAt r
  | .box t, p => ∃ r, p = .inn :: r ∧ t.refAt r
  | .own t, p => ∃ i r, p = .inn :: (itemPath i ++ r) ∧ t.refAt r
  | t, _ => t.noRef = false

theorem ptr_noRef {v : Val} {t : Ty} {p : List Step} {q : Ptr} (h : v.wt false t) (hp : v.get p = some (.ptr q)) :
    t.noRef = false := by
  cases ht : t.noRef with
  | false => rfl
  | true => have := at_noRef (wt_ptr h hp) ht; cases this

theorem ptr_item {xs : Val} {t : Ty} {p : List Step} {q : Ptr} (h : xs.wt true t) (hp : xs.get p = some (.ptr q)) :
    ∃ (i : Nat) (r : List Step) (a : Val), p = itemPath i ++ r ∧ a.wt false t ∧ a.get r = some (.ptr q) := by
  induction p generalizing xs with
  | nil => cases xs <;> simp only [Val.get, Option.some.injEq, reduceCtorEq] at hp; simp [Val.wt] at h
  | cons s p ih =>
    cases xs <;> simp only [Val.wt] at h <;> cases s <;> simp only [Val.get, reduceCtorEq] at hp
    · exact ⟨0, p, _, rfl, h.1, hp⟩
    · obtain ⟨i, r, a, h1, h2⟩ := ih h.2 hp
      exact ⟨i + 1, r, a, by simp [itemPath, List.replicate_succ, h1], h2⟩

theorem refAt_ptr {v : Val} {t : Ty} {p : List Step} {q : Ptr} (h : v.wt false t) (hp : v.get p = some (.ptr q)) :
    t.refAt p := by
  -- What a name stands for has a pointer, so the name counts as one.
  have named : ∀ {t : Ty}, (∀ {v : Val} {p : List Step}, v.wt false t → v.get p = some (.ptr q) → t.refAt p) →
      ∀ {v : Val} {p : List Step}, v.wt false t.open → v.get p = some (.ptr q) → t.refAt p := by
    intro t ih v p h hp
    cases t
    case name n =>
      show (Ty.name n).noRef = false
      cases ht : (Ty.name n).noRef with
      | false => rfl
      | true => have := ptr_noRef h hp; rw [noRef_open ht] at this; cases this
    all_goals exact ih h hp
  induction t generalizing v p with
  | pair a b iha ihb =>
    cases v <;> simp only [Val.wt] at h
    cases p with
    | nil => simp [Val.get] at hp
    | cons s p =>
      cases s <;> simp only [Val.get, reduceCtorEq] at hp
      · exact .inl ⟨p, rfl, iha h.1 hp⟩
      · exact .inr ⟨p, rfl, ihb h.2 hp⟩
  | sum a b iha ihb =>
    cases v <;> simp only [Val.wt] at h <;> cases p with
    | nil => simp [Val.get] at hp
    | cons s p =>
      cases s <;> simp only [Val.get, reduceCtorEq] at hp
      first | exact .inl ⟨p, rfl, iha h.2 hp⟩ | exact .inr ⟨p, rfl, ihb h.2 hp⟩
  | box t ih =>
    cases v <;> simp only [Val.wt] at h
    cases p with
    | nil => simp [Val.get] at hp
    | cons s p =>
      cases s <;> simp only [Val.get, reduceCtorEq] at hp
      exact ⟨p, rfl, named ih h.2 hp⟩
  | own t ih =>
    cases v <;> simp only [Val.wt] at h
    cases p with
    | nil => simp [Val.get] at hp
    | cons s p =>
      cases s <;> simp only [Val.get, reduceCtorEq] at hp
      obtain ⟨i, r, a, rfl, h1, h2⟩ := ptr_item h.2 hp
      exact ⟨i, r, rfl, named ih h1 h2⟩
  | _ => exact ptr_noRef h hp

theorem Ty.refAt.noRef {t : Ty} {p : List Step} (h : t.refAt p) : t.noRef = false := by
  induction t generalizing p with
  | pair a b iha ihb | sum a b iha ihb =>
    rcases h with ⟨_, _, h⟩ | ⟨_, _, h⟩
    · simp [iha h]
    · simp [ihb h]
  | box t ih => obtain ⟨_, _, h⟩ := h; simp [ih h]
  | own t ih => obtain ⟨_, _, _, h⟩ := h; simp [ih h]
  | _ => exact h

theorem refAt_exists {t : Ty} (h : t.noRef = false) : ∃ p, t.refAt p := by
  induction t with
  | pair a b iha ihb =>
    rw [noRef_pair, Bool.and_eq_false_iff] at h
    rcases h with h | h
    · obtain ⟨p, h1⟩ := iha h; exact ⟨_, .inl ⟨p, rfl, h1⟩⟩
    · obtain ⟨p, h1⟩ := ihb h; exact ⟨_, .inr ⟨p, rfl, h1⟩⟩
  | sum a b iha ihb =>
    rw [noRef_sum, Bool.and_eq_false_iff] at h
    rcases h with h | h
    · obtain ⟨p, h1⟩ := iha h; exact ⟨_, .inl ⟨p, rfl, h1⟩⟩
    · obtain ⟨p, h1⟩ := ihb h; exact ⟨_, .inr ⟨p, rfl, h1⟩⟩
  | box t ih => obtain ⟨p, h1⟩ := ih h; exact ⟨_, p, rfl, h1⟩
  | own t ih => obtain ⟨p, h1⟩ := ih h; exact ⟨_, 0, p, rfl, h1⟩
  | _ => exact ⟨[], h⟩

end

/-! ## Clean paths -/

theorem Clean.nil : Clean [] := fun _ h => by cases h

theorem clean_cons {a : Step} {p : List Step} : Clean (a :: p) ↔ a.inside = false ∧ Clean p := by simp [Clean]

theorem clean_append {p q : List Step} : Clean (p ++ q) ↔ Clean p ∧ Clean q := by
  simp only [Clean, List.mem_append]
  exact ⟨fun h => ⟨fun s hs => h s (.inl hs), fun s hs => h s (.inr hs)⟩, fun h s hs => hs.elim (h.1 s) (h.2 s)⟩

theorem Clean.prefix {p q : List Step} (hq : Clean q) (h : p <+: q) : Clean p := fun s hs => hq s (h.subset hs)

@[simp] theorem bare_nil : bare [] = [] := rfl
@[simp] theorem bare_tl (p : List Step) : bare (.tl :: p) = bare p := rfl
@[simp] theorem bare_cons {a : Step} (p : List Step) (h : a ≠ .tl) : bare (a :: p) = a :: bare p := by simp [bare, h]
@[simp] theorem bare_append (p q : List Step) : bare (p ++ q) = bare p ++ bare q := List.filter_append ..

theorem Clean.bare {p : List Step} (h : Clean p) : bare p = p := by
  induction p with
  | nil => rfl
  | cons a p ih =>
    obtain ⟨h1, h2⟩ := clean_cons.mp h
    rw [bare_cons _ (by rintro rfl; cases h1), ih h2]

@[simp] theorem bare_itemPath (i : Nat) : bare (itemPath i) = [.hd] := by
  induction i with
  | zero => rfl
  | succ i ih => rw [itemPath, List.replicate_succ, List.cons_append, bare_tl]; exact ih

end Kraken
