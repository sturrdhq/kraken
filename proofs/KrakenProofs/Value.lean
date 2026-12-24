/-!
# Values and memory

Owned data is a tree: a variable holds its value directly, and a buffer (`own`) holds its items.
Every buffer has a number that is never used twice, so a stale pointer can always be detected.
A pointer records which variable it points into, the path from there, and the number of the
buffer (or variable slot) it was made from.

Pointers can be kept anywhere: in struct fields, in lists, and behind other pointers. That includes
`&mut` pointers. So a place like `w.r.a` can go through several pointers.
-/

namespace Kraken

inductive Ty
  | int
  /-- A growable buffer of items: `[T]`, `str`, maps and optionals all behave like this. -/
  | own (item : Ty)
  /-- Two values stored inline: structs and fixed-size arrays are nested pairs. -/
  | pair (a b : Ty)
  | ref (mutable : Bool) (target : Ty)
  deriving DecidableEq, Repr, Inhabited

/-- One step on the way to a value. `go` follows a pointer. It only occurs in the paths that programs
write, like `w.r.a`. The path in a pointer never has it, because it stays in one variable. -/
inductive Step
  | inn | hd | tl | fst | snd | go
  deriving DecidableEq, Repr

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
  | own (c : Nat) (t : Ty) (items : Val)
  | pr (a b : Val)
  | nil
  | cons (a rest : Val)
  deriving Repr, Inhabited

/-- Which buffers are allocated. -/
abbrev Mem := Nat → Bool

def Mem.set (m : Mem) (c : Nat) (b : Bool) : Mem := fun c' => if c' = c then b else m c'

/-- The value at a path, with the number of the innermost buffer passed on the way. -/
def Val.at : Val → Nat → List Step → Option (Val × Nat)
  | v, c, [] => some (v, c)
  | .own c' _ xs, _, .inn :: p => xs.at c' p
  | .cons a _, c, .hd :: p => a.at c p
  | .cons _ b, c, .tl :: p => b.at c p
  | .pr a _, c, .fst :: p => a.at c p
  | .pr _ b, c, .snd :: p => b.at c p
  | _, _, _ :: _ => none

/-- Replace the value at a path. -/
def Val.set : Val → List Step → Val → Val
  | _, [], w => w
  | .own c t xs, .inn :: p, w => .own c t (xs.set p w)
  | .cons a b, .hd :: p, w => .cons (a.set p w) b
  | .cons a b, .tl :: p, w => .cons a (b.set p w)
  | .pr a b, .fst :: p, w => .pr (a.set p w) b
  | .pr a b, .snd :: p, w => .pr a (b.set p w)
  | v, _ :: _, _ => v

/-- Is every buffer on the way to a path still allocated? -/
def Val.pathLive (m : Mem) : Val → List Step → Bool
  | _, [] => true
  | .own c _ xs, .inn :: p => m c && xs.pathLive m p
  | .cons a _, .hd :: p => a.pathLive m p
  | .cons _ b, .tl :: p => b.pathLive m p
  | .pr a _, .fst :: p => a.pathLive m p
  | .pr _ b, .snd :: p => b.pathLive m p
  | _, _ :: _ => true

/-- How often buffer `c` occurs in a value. -/
def Val.cnt (c : Nat) : Val → Nat
  | .own c' _ xs => (if c' = c then 1 else 0) + xs.cnt c
  | .pr a b => a.cnt c + b.cnt c
  | .cons a b => a.cnt c + b.cnt c
  | _ => 0

/-- Pointer `p` occurs in a value. -/
def Val.hasP (p : Ptr) : Val → Prop
  | .ptr q => q = p
  | .own _ _ xs => xs.hasP p
  | .pr a b => a.hasP p ∨ b.hasP p
  | .cons a b => a.hasP p ∨ b.hasP p
  | _ => False

/-- `v.wt false t`: `v` is a complete value of type `t`. `v.wt true t`: `v` is a list of items of
type `t`. A value that was moved away has no type. -/
def Val.wt : Val → Bool → Ty → Prop
  | .int _, false, .int => True
  | .ptr p, false, .ref m t => p.mutable = m ∧ p.ty = t
  | .own _ t xs, false, .own t' => t = t' ∧ xs.wt true t'
  | .pr a b, false, .pair s t => a.wt false s ∧ b.wt false t
  | .nil, true, _ => True
  | .cons a b, true, t => a.wt false t ∧ b.wt true t
  | _, _, _ => False

/-- Free everything a value owns. `none` means a buffer was freed twice. -/
def Val.free : Val → Mem → Option Mem
  | .own c _ xs, m => if m c then xs.free (m.set c false) else none
  | .pr a b, m => (a.free m).bind b.free
  | .cons a b, m => (a.free m).bind b.free
  | _, m => some m

/-! ## Types without pointers -/

/-- No `&mut` inside. Only such values can be stored in containers or pointed at (for now). -/
def Ty.plain : Ty → Bool
  | .int => true
  | .own t => t.plain
  | .pair a b => a.plain && b.plain
  | .ref m t => !m && t.plain

def Ty.noRef : Ty → Bool
  | .int => true
  | .own t => t.noRef
  | .pair a b => a.noRef && b.noRef
  | .ref _ _ => false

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
    cases t' <;> simp only [Val.wt] at h'
    cases b <;> cases t <;> simp only [Val.wt] at h
    exact ⟨rfl, by rw [← h.1, h'.1]⟩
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
    cases b <;> cases t <;> simp_all only [Val.wt, Val.hasP, Ty.noRef]
    exact ih h.2 ht
  | pr x y ihx ihy =>
    cases b <;> cases t <;> simp_all only [Val.wt, Val.hasP, Ty.noRef, Bool.and_eq_true]
    exact fun h' => h'.elim (ihx h.1 ht.1) (ihy h.2 ht.2)
  | cons x y ihx ihy =>
    cases b <;> simp_all only [Val.wt, Val.hasP]
    exact fun h' => h'.elim (ihx h.1 ht) (ihy h.2 ht)
  | _ => cases b <;> cases t <;> simp_all [Val.wt, Val.hasP, Ty.noRef]

theorem plain_shared {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) (ht : t.plain) {p : Ptr}
    (hp : v.hasP p) : p.mutable = false := by
  induction v generalizing b t with
  | own c t' xs ih =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP, Ty.plain] at h ht hp
    exact ih h.2 ht hp
  | pr x y ihx ihy =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP, Ty.plain, Bool.and_eq_true] at h ht hp
    exact hp.elim (ihx h.1 ht.1) (ihy h.2 ht.2)
  | cons x y ihx ihy =>
    cases b <;> simp only [Val.wt, Val.hasP] at h hp
    exact hp.elim (ihx h.1 ht) (ihy h.2 ht)
  | ptr q => cases b <;> cases t <;> simp_all [Val.wt, Val.hasP, Ty.plain]
  | _ => simp [Val.hasP] at hp

/-! ## Freeing -/

/-- If memory matches what a value and the rest of the program own, freeing the value succeeds,
and afterwards memory matches exactly the rest. So there is no double free and no leak. -/
theorem free_exact (v : Val) (m : Mem) (rest : Nat → Nat)
    (h : ∀ c, v.cnt c + rest c = if m c then 1 else 0) :
    ∃ m', v.free m = some m' ∧ (∀ c, rest c = if m' c then 1 else 0) ∧
      ∀ c, m c = false → m' c = false := by
  induction v generalizing m rest with
  | own c t xs ih =>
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
    all_goals exact ih fun c h => hh c (by simp only [Val.cnt]; omega)

/-! ## Positions

Where a pointer is in a value, as a path. -/

/-- The value at a path. -/
def Val.get : Val → List Step → Option Val
  | v, [] => some v
  | .own _ _ xs, .inn :: p => xs.get p
  | .cons a _, .hd :: p => a.get p
  | .cons _ b, .tl :: p => b.get p
  | .pr a _, .fst :: p => a.get p
  | .pr _ b, .snd :: p => b.get p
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

/-- The type at a path. The second part says that it's a list of items of that type. -/
def Ty.at : Ty → Bool → List Step → Option (Ty × Bool)
  | t, b, [] => some (t, b)
  | t, true, .hd :: p => t.at false p
  | t, true, .tl :: p => t.at true p
  | .own t, false, .inn :: p => t.at true p
  | .pair a _, false, .fst :: p => a.at false p
  | .pair _ b, false, .snd :: p => b.at false p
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
    case own.inn => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.2 hp
    case cons.hd => cases b <;> simp only [Val.wt] at h; exact ih h.1 hp
    case cons.tl => cases b <;> simp only [Val.wt] at h; exact ih h.2 hp
    case pr.fst => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.1 hp
    case pr.snd => cases b <;> cases t <;> simp only [Val.wt] at h; exact ih h.2 hp

/-- A pointer can be at `p` in a value of type `t`. -/
def Ty.refAt (t : Ty) (p : List Step) : Prop := ∃ m u, t.at false p = some (.ref m u, false)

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
      first | exact ih h ht | (simp only [Ty.noRef, Bool.and_eq_true] at ht; first | exact ih h ht.1 | exact ih h ht.2)

theorem at_plain {t u : Ty} {b b' : Bool} {p : List Step} (h : t.at b p = some (u, b')) (ht : t.plain) : u.plain := by
  induction p generalizing t b with
  | nil => simp only [Ty.at, Option.some.injEq, Prod.mk.injEq] at h; exact h.1 ▸ ht
  | cons s p ih =>
    cases t <;> cases b <;> cases s <;> simp only [Ty.at, reduceCtorEq] at h <;>
      first | exact ih h ht | (simp only [Ty.plain, Bool.and_eq_true] at ht; first | exact ih h ht.1 | exact ih h ht.2)

theorem Ty.refAt.noRef {t : Ty} {p : List Step} (h : t.refAt p) : t.noRef = false := by
  obtain ⟨m, u, h⟩ := h
  cases ht : t.noRef with
  | false => rfl
  | true => cases at_noRef h ht

theorem refAt_exists {t : Ty} (h : t.noRef = false) : ∃ p, t.refAt p := by
  induction t with
  | int => cases h
  | own t ih => obtain ⟨p, m, u, h1⟩ := ih h; exact ⟨.inn :: .hd :: p, m, u, h1⟩
  | pair a b iha ihb =>
    simp only [Ty.noRef, Bool.and_eq_false_iff] at h
    rcases h with h | h
    · obtain ⟨p, m, u, h1⟩ := iha h; exact ⟨.fst :: p, m, u, h1⟩
    · obtain ⟨p, m, u, h1⟩ := ihb h; exact ⟨.snd :: p, m, u, h1⟩
  | ref m t _ => exact ⟨[], m, t, rfl⟩

/-- How many pointers deep a type goes. A pointer goes deeper than anything it can point at. -/
def Ty.rank : Ty → Nat
  | .int => 0
  | .own t => t.rank
  | .pair a b => max a.rank b.rank
  | .ref _ t => t.rank + 1

theorem rank_at {t u : Ty} {b b' : Bool} {p : List Step} (h : t.at b p = some (u, b')) : u.rank ≤ t.rank := by
  induction p generalizing t b with
  | nil => simp only [Ty.at, Option.some.injEq, Prod.mk.injEq] at h; exact h.1 ▸ Nat.le_refl _
  | cons s p ih =>
    cases t <;> cases b <;> cases s <;> simp only [Ty.at, reduceCtorEq] at h <;> have := ih h <;>
      simp only [Ty.rank] at this ⊢ <;> omega

theorem rank_ptr {v : Val} {t : Ty} {p : List Step} {q : Ptr} (h : v.wt false t) (hp : v.get p = some (.ptr q)) :
    q.ty.rank < t.rank := rank_at (wt_ptr h hp)

end Kraken
