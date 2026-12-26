import KrakenProofs.Check
/-!
# What stays true while an accepted program runs

`Inv` links what the checker knows to what is really in memory. The main parts are:

* **cnt**: every buffer that is allocated has exactly one owner. No leaks, no double frees.
* **ptr**: every pointer in a usable variable leads to a value of the right type.
* **sep**: a `&mut` never overlaps another usable pointer, unless one was made from the other.
* **made**, **loop** and **over**: what is known about a pointer that was made by going through a `&mut`.
* **outside** and **shut**: nothing points into a mutex, so its value can be taken out through any `&`.
-/

namespace Kraken

def sumN : Nat → (Nat → Nat) → Nat
  | 0, _ => 0
  | n + 1, f => sumN n f + f n

theorem sumN_congr {n : Nat} {f g : Nat → Nat} (h : ∀ x, x < n → f x = g x) : sumN n f = sumN n g := by
  induction n with
  | zero => rfl
  | succ n ih => simp only [sumN]; rw [ih fun x hx => h x (by omega), h n (by omega)]

theorem sumN_update {n x : Nat} (f : Nat → Nat) (a : Nat) (hx : x < n) :
    sumN n (fun y => if y = x then a else f y) + f x = sumN n f + a := by
  induction n with
  | zero => omega
  | succ n ih =>
    simp only [sumN]
    by_cases h : x = n
    · subst h
      rw [sumN_congr (g := f) fun y hy => by simp [Nat.ne_of_lt hy]]
      simp; omega
    · have := ih (by omega)
      have : (if n = x then a else f n) = f n := by simp [Ne.symm h]
      omega

theorem le_sumN {n x : Nat} (f : Nat → Nat) (hx : x < n) : f x ≤ sumN n f := by
  induction n with
  | zero => omega
  | succ n ih =>
    simp only [sumN]
    by_cases h : x = n
    · subst h; omega
    · have := ih (by omega); omega

/-! ## Paths -/

theorem apart_of_meets {f g : List Step} (h : meets f g = false) : Apart f g := by
  simp only [meets, Bool.or_eq_false_iff] at h
  refine ⟨fun h' => ?_, fun h' => ?_⟩ <;>
  · have := List.isPrefixOf_iff_prefix.mpr h'; simp_all

theorem meets_of {f g p : List Step} (h : f <+: p) (h' : g <+: p) : meets f g = true := by
  simp only [meets, Bool.or_eq_true, List.isPrefixOf_iff_prefix]
  exact List.prefix_or_prefix_of_prefix h h'

theorem meets_cases {f g : List Step} (h : meets f g = true) : f <+: g ∨ g <+: f := by
  simpa only [meets, Bool.or_eq_true, List.isPrefixOf_iff_prefix] using h

theorem not_apart {p q : List Step} (h : ¬ Apart p q) : p <+: q ∨ q <+: p :=
  (prefix_or_apart p q).imp id fun h' => h'.resolve_right h

theorem not_apart_of {p q r : List Step} (h : p <+: r) (h' : q <+: r) : ¬ Apart p q := fun ha =>
  (List.prefix_or_prefix_of_prefix h h').elim ha.1 ha.2

theorem Apart.right {p q r : List Step} (h : Apart p q) (hr : q <+: r) : Apart p r := by
  obtain ⟨t, rfl⟩ := hr; exact (h.symm.append t).symm

theorem Apart.left {p q r : List Step} (h : Apart p q) (hr : p <+: r) : Apart r q :=
  (h.symm.right hr).symm

theorem Apart.under {p q : List Step} (b : List Step) : Apart (b ++ p) (b ++ q) ↔ Apart p q := by
  simp only [Apart, List.prefix_append_right_inj]

/-! ## Places -/

variable [Defs]

/-- The place `e` describes the path `p`. -/
def Spot.Fits (e : Spot) (p : List Step) : Prop := if e.deep then e.f <+: p else p = e.f

theorem Spot.Fits.pre {e : Spot} {p : List Step} (h : e.Fits p) : e.f <+: p := by
  unfold Spot.Fits at h
  split at h
  · exact h
  · exact h ▸ List.prefix_refl _

theorem Spot.Fits.sub {e : Spot} {p : List Step} (h : e.Fits p) (f : List Step) : (e.sub f).Fits (p ++ f) := by
  unfold Spot.sub Spot.Fits at *
  by_cases hd : e.deep = true
  · simp only [hd, ite_true] at h ⊢; exact h.trans (List.prefix_append _ _)
  · simp only [hd] at h ⊢; subst h; simp

theorem covers_iff {a e : Spot} : a.covers e = true ↔ a.x = e.x ∧ a.thru = e.thru ∧
    (a.flat = true → e.flat = true) ∧ (e.mutable = true → a.mutable = true) ∧ a.src <+: e.src ∧
    ((a.f = e.f ∧ a.deep = e.deep) ∨ (a.deep = true ∧ a.f <+: e.f)) := by
  simp only [Spot.covers, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq, List.isPrefixOf_iff_prefix,
    Bool.not_eq_true', and_assoc]
  refine and_congr_right fun _ => and_congr_right fun _ => ?_
  cases a.flat <;> cases e.flat <;> cases a.mutable <;> cases e.mutable <;> simp

theorem Spot.Fits.cover {a e : Spot} {p : List Step} (h : e.Fits p) (hc : a.covers e = true) : a.Fits p := by
  obtain ⟨_, _, _, _, _, h2⟩ := covers_iff.mp hc
  rcases h2 with ⟨h3, h4⟩ | ⟨h3, h4⟩
  · simpa only [Spot.Fits, h3, h4] using h
  · simp only [Spot.Fits, h3, ite_true]; exact h4.trans h.pre

theorem Spot.covers_self (e : Spot) : e.covers e = true :=
  covers_iff.mpr ⟨rfl, rfl, id, id, List.prefix_refl _, .inl ⟨rfl, rfl⟩⟩

theorem Spot.covers_x {a e : Spot} (h : a.covers e = true) : a.x = e.x := (covers_iff.mp h).1
theorem Spot.covers_thru {a e : Spot} (h : a.covers e = true) : a.thru = e.thru := (covers_iff.mp h).2.1

theorem Spot.covers_f {a e : Spot} (h : a.covers e = true) : a.f <+: e.f := by
  obtain ⟨_, _, _, _, _, ⟨h, _⟩ | ⟨_, h⟩⟩ := covers_iff.mp h
  · exact h ▸ List.prefix_refl _
  · exact h

theorem Spot.covers_trans {a b c : Spot} (h : a.covers b = true) (h' : b.covers c = true) :
    a.covers c = true := by
  obtain ⟨h1, h2, h3, h4, h5, h6⟩ := covers_iff.mp h
  obtain ⟨g1, g2, g3, g4, g5, g6⟩ := covers_iff.mp h'
  refine covers_iff.mpr ⟨h1.trans g1, h2.trans g2, g3 ∘ h3, h4 ∘ g4, h5.trans g5, ?_⟩
  rcases h6 with ⟨h6, h7⟩ | ⟨h6, h7⟩ <;> rcases g6 with ⟨g6, g7⟩ | ⟨g6, g7⟩
  · exact .inl ⟨h6.trans g6, h7.trans g7⟩
  · exact .inr ⟨h7.trans g6, h6 ▸ g7⟩
  · exact .inr ⟨h6, g6 ▸ h7⟩
  · exact .inr ⟨h6, h7.trans g7⟩

/-- Every place in `b` is also in `b'`. -/
def Cov (b b' : List Spot) : Prop := ∀ e, e ∈ b → ∃ a, a ∈ b' ∧ a.covers e = true

theorem cov_iff {b b' : List Spot} : covered b b' = true ↔ Cov b b' := by
  simp [covered, Cov, List.all_eq_true, List.any_eq_true]

theorem Cov.of_sub {b b' : List Spot} (h : ∀ e, e ∈ b → e ∈ b') : Cov b b' :=
  fun e he => ⟨e, h e he, e.covers_self⟩

theorem Cov.trans {a b c : List Spot} (h : Cov a b) (h' : Cov b c) : Cov a c := fun e he => by
  obtain ⟨e1, h1, h2⟩ := h e he
  obtain ⟨e2, h3, h4⟩ := h' e1 h1
  exact ⟨e2, h3, Spot.covers_trans h4 h2⟩

theorem Ty.cut_pre (t : Ty) (s : List Step) : t.cut s <+: s := by
  fun_induction Ty.cut t s <;> first | exact List.nil_prefix | (simp only [List.cons_prefix_cons, true_and]; assumption)

/-- A shorter path to the pointers in a value stands for more of them. -/
theorem Cov.cut (t : Ty) (l : List Spot) : Cov l (l.map (·.cut t)) := fun e he =>
  ⟨_, List.mem_map.mpr ⟨e, he, rfl⟩, covers_iff.mpr ⟨rfl, rfl, id, id, t.cut_pre _, .inl ⟨rfl, rfl⟩⟩⟩

theorem tidy_cov (l : List Spot) : Cov l (tidy l) := by
  induction l with
  | nil => exact .of_sub fun _ h => h
  | cons e l ih =>
    intro a ha
    simp only [tidy]
    split
    · rename_i h
      rcases List.mem_cons.mp ha with rfl | ha
      · obtain ⟨b, h1, h2⟩ := List.any_eq_true.mp h; exact ⟨b, h1, h2⟩
      · exact ih a ha
    · rcases List.mem_cons.mp ha with rfl | ha
      · exact ⟨a, List.mem_cons_self, a.covers_self⟩
      · obtain ⟨b, h1, h2⟩ := ih a ha
        by_cases hb : e.covers b = true
        · exact ⟨e, List.mem_cons_self, Spot.covers_trans hb h2⟩
        · exact ⟨b, List.mem_cons_of_mem _ (List.mem_filter.mpr ⟨h1, by simpa using hb⟩), h2⟩

/-- One of the places in `l` is path `P` in variable `x`. It counts for the pointers at `ρ` in the value.
`nr` says that they point at something without pointers, and `m` that they are `&mut`. -/
def Ent (l : List Spot) (thr : Bool) (x : Nat) (P ρ : List Step) (nr m : Bool) : Prop :=
  ∃ e : Spot, e ∈ l ∧ e.thru = thr ∧ e.x = x ∧ e.Fits P ∧ Clean e.f ∧ e.src <+: bare ρ ∧
    (e.flat = true → nr = true) ∧ (m = true → e.mutable = true)

/-- Which item of a list it is doesn't matter. -/
theorem Ent.same {l : List Spot} {thr : Bool} {x : Nat} {P ρ ρ' : List Step} {nr m : Bool} (h : Ent l thr x P ρ nr m)
    (hb : bare ρ = bare ρ') : Ent l thr x P ρ' nr m := by unfold Ent at h ⊢; rwa [← hb]

theorem Ent.mono {l l' : List Spot} {thr : Bool} {x : Nat} {P ρ : List Step} {nr m : Bool}
    (h : Ent l thr x P ρ nr m) (hc : Cov l l') : Ent l' thr x P ρ nr m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8, h9⟩ := h
  obtain ⟨a, g1, g2⟩ := hc e h1
  obtain ⟨c1, c2, c3, c4, c5, _⟩ := covers_iff.mp g2
  exact ⟨a, g1, c2.trans h2, c1.trans h3, h4.cover g2, h5.prefix (Spot.covers_f g2), c5.trans h6,
    h8 ∘ c3, c4 ∘ h9⟩

/-! ## The invariant -/

/-- What was made from the `&mut` pointers in `a` by following `P` belongs to the function's caller now. -/
def Lent (Γ : Env) (a : Nat) (P : List Step) (m : Bool) : Prop :=
  ∃ i, Γ[a]? = some i ∧ ∃ l, l ∈ i.lent ∧ l.1 <+: P ∧ (m = true → l.2 = true)

/-- Every place is in a variable that can be trusted. From `g` on, no variable depends on itself. -/
def EnvOk (g : Nat) (Γ : Env) : Prop :=
  ∀ {x : Nat} {i : Info}, Γ[x]? = some i → i.good = true → ∀ e, e ∈ i.tgt → goodAt Γ e.x = true ∧ (g ≤ x → e.x ≠ x)

/-- The type of what a pointer leads to. -/
def Ptr.to (q : Ptr) : Ty := q.ty.open

/-- Pointer `q` is at `ρ` in variable `b`, which can be trusted. -/
def Live (Γ : Env) (s : St) (q : Ptr) (b : Nat) (ρ : List Step) : Prop :=
  goodAt Γ b = true ∧ (s.vals b).get ρ = some (.ptr q)

/-- The checker knows that pointer `q`, at `ρ` in variable `b`, depends on `P` in `x`. -/
def Dep (Γ : Env) (q : Ptr) (b : Nat) (ρ : List Step) (thr : Bool) (x : Nat) (P : List Step) : Prop :=
  ∃ i, Γ[b]? = some i ∧ Ent i.tgt thr x P ρ q.to.noRef q.mutable

/-- `q` points into what `p` points at, and was made from `p`. -/
def Made (p q : Ptr) : Prop := ∃ r, (p.id, r) ∈ q.via ∧ q.path = p.path ++ r

/-- `q` leads to a value of its type. -/
def Target (s : St) (q : Ptr) : Prop :=
  ∃ u, (s.vals q.root).at (s.slot q.root) q.path = some (u, q.stamp) ∧ u.wt false q.to

/-- `s` matches `Γ`. The variables from `k` on are values that are held for a moment, and aren't in a
real variable yet. Nothing points at them. -/
structure Inv (k : Nat) (Γ : Env) (s : St) : Prop where
  len : s.n = Γ.length
  cnt : ∀ c, sumN s.n (fun x => (s.vals x).cnt c) = if s.mem c then 1 else 0
  fresh : ∀ c, s.next ≤ c → s.mem c = false
  here : ∀ {x : Nat} {i : Info}, Γ[x]? = some i → i.ok = true → s.vals x ≠ .moved
  typed : ∀ {x : Nat} {i : Info}, Γ[x]? = some i → s.vals x ≠ .moved → (s.vals x).wt false i.ty
  gone : ∀ {x : Nat} {i : Info}, Γ[x]? = some i → i.gone = true → s.vals x = .moved
  lt : ∀ {q b ρ}, Live Γ s q b ρ → q.root < k
  dep : ∀ {q b ρ}, Live Γ s q b ρ → goodAt Γ q.root = true ∧ Dep Γ q b ρ false q.root q.path
  target : ∀ {q b ρ}, Live Γ s q b ρ → Target s q
  self : ∀ {q b ρ}, Live Γ s q b ρ → q.root ≠ b
  ids : ∀ {q b ρ}, Live Γ s q b ρ → q.id < s.next ∧ ∀ e, e ∈ q.via → e.1 < s.next
  /-- A `&mut` is never copied. -/
  uniq : ∀ {p a π q b ρ}, Live Γ s p a π → Live Γ s q b ρ → p.mutable = true → q.mutable = true →
    p.id = q.id → a = b ∧ π = ρ
  sep : ∀ {p a π q b ρ}, Live Γ s p a π → Live Γ s q b ρ → p.mutable = true → ¬ (a = b ∧ π = ρ) →
    p.root = q.root → ¬ Apart p.path q.path → Made p q ∨ (q.mutable = true ∧ Made q p)
  /-- The checker knows about every `&mut` that `q` was made from. -/
  made : ∀ {h a π q b ρ r}, Live Γ s h a π → h.mutable = true → Live Γ s q b ρ → (h.id, r) ∈ q.via →
    a < k ∧ (Dep Γ q b ρ true a (π ++ .go :: r) ∨ Lent Γ a (π ++ .go :: r) q.mutable)
  /-- If `q` was made from `h`, it doesn't point at anything that has `h` in it. -/
  loop : ∀ {h a π q b ρ r}, Live Γ s h a π → h.mutable = true → Live Γ s q b ρ → (h.id, r) ∈ q.via →
    ¬ (q.root = a ∧ q.path <+: π)
  /-- If `q` was made from `h`, and `p` points at the place where `h` is, `q` was made from `p` too. -/
  over : ∀ {h a π q b ρ r p c σ}, Live Γ s h a π → h.mutable = true → Live Γ s q b ρ → (h.id, r) ∈ q.via →
    Live Γ s p c σ → ¬ (c = b ∧ σ = ρ) → p.root = a → p.path <+: π → (p.mutable = true ∨ q.mutable = true) →
    p.mutable = true ∧ ∃ r', (p.id, r') ∈ q.via ∧ p.path ++ r' = π ++ .go :: r
  /-- No pointer leads into a mutex. What is in there has to be taken out first, by locking it. -/
  outside : ∀ {q b ρ}, Live Γ s q b ρ → .lock ∉ q.path
  /-- Nothing that is still usable was made from a `&mut` that is in a mutex. -/
  shut : ∀ {h a π q b ρ r}, Live Γ s h a π → h.mutable = true → Live Γ s q b ρ → (h.id, r) ∈ q.via → .lock ∉ π

theorem Inv.wt {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {x : Nat} {i : Info} (hx : Γ[x]? = some i) (_ : i.good = true)
    (hm : s.vals x ≠ .moved) : (s.vals x).wt false i.ty := h.typed hx hm

/-- Nothing depends on the list of what has closed. -/
theorem Inv.log {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {l : List Nat} : Inv k Γ { s with log := l } :=
  ⟨h.len, h.cnt, h.fresh, h.here, h.typed, h.gone, h.lt, h.dep, h.target, h.self, h.ids, h.uniq, h.sep, h.made, h.loop,
    h.over, h.outside, h.shut⟩

/-- A variable that has nothing to close can be freed. -/
theorem Inv.quiet {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {x : Nat} {i : Info} (hx : Γ[x]? = some i)
    (hq : i.quiet = true) : (s.vals x).quiet = true := by
  by_cases hm : s.vals x = .moved
  · rw [hm]; rfl
  · simp only [Info.quiet, Bool.or_eq_true] at hq
    exact hq.elim (fun h1 => absurd (h.gone hx h1) hm) fun h1 => quiet_ok (h.typed hx hm) h1

/-! ## The checker's tests -/

theorem goodAt_iff {Γ : Env} {x : Nat} : goodAt Γ x = true ↔ ∃ i : Info, Γ[x]? = some i ∧ i.good = true := by
  unfold goodAt
  constructor
  · intro h; split at h
    · exact ⟨_, by assumption, h⟩
    · cases h
  · rintro ⟨i, h1, h2⟩; rw [h1]; exact h2

theorem lookup_lt {Γ : Env} {x : Nat} {i : Info} (h : Γ[x]? = some i) : x < Γ.length :=
  (List.getElem?_eq_some_iff.mp h).1

theorem goodAt_lt {Γ : Env} {x : Nat} (h : goodAt Γ x = true) : x < Γ.length :=
  let ⟨_, h1, _⟩ := goodAt_iff.mp h; lookup_lt h1

theorem envOk_iff {g : Nat} {Γ : Env} (h : envOk g Γ = true) : EnvOk g Γ := by
  intro x i hx hi e he
  have := List.all_eq_true.mp h x (List.mem_range.mpr (lookup_lt hx))
  simp only [hx, hi, Bool.not_true, Bool.false_or, List.all_eq_true, Bool.and_eq_true, Bool.or_eq_true,
    decide_eq_true_eq, bne_iff_ne] at this
  exact ⟨(this e he).1, fun hg => (this e he).2.resolve_left (by omega)⟩

theorem norm_fix {G Γ Δ : Env} (h : norm G Γ = some Δ) : Δ = Γ ∧ EnvOk G.length Γ ∧ Γ.take G.length = G := by
  unfold norm at h
  split at h
  · rename_i he
    simp only [Bool.and_eq_true, decide_eq_true_eq] at he
    exact ⟨(Option.some.inj h).symm, envOk_iff he.1, he.2⟩
  · cases h

theorem live_some {Γ : Env} {x : Nat} {i : Info} (h : live Γ x = some i) :
    Γ[x]? = some i ∧ i.ok = true := by
  unfold live at h
  split at h
  · split at h
    · cases h; exact ⟨by assumption, by assumption⟩
    · cases h
  · cases h

theorem good_of_ok {i : Info} (h : i.ok = true) : i.good = true := by simp [Info.good, h]

theorem goodAt_of {Γ : Env} {x : Nat} {i : Info} (h : Γ[x]? = some i) (hi : i.good = true) : goodAt Γ x = true :=
  goodAt_iff.mpr ⟨i, h, hi⟩

theorem goodAt_get {Γ : Env} {x : Nat} {i : Info} (h : goodAt Γ x = true) (hx : Γ[x]? = some i) : i.good = true := by
  obtain ⟨j, h1, h2⟩ := goodAt_iff.mp h; rw [hx] at h1; cases h1; exact h2

/-! ## Facts about values -/

theorem get_ne_moved {v u : Val} {p : List Step} (h : v.get p = some u) (hu : u ≠ .moved) : v ≠ .moved := by
  rintro rfl
  cases p with
  | nil => simp only [Val.get, Option.some.injEq] at h; exact hu h.symm
  | cons s p => cases s <;> simp [Val.get] at h

theorem wt_not_moved {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) : v ≠ .moved := by
  rintro rfl; cases b <;> cases t <;> exact h

theorem Live.ne_moved {Γ : Env} {s : St} {q : Ptr} {b : Nat} {ρ : List Step} (h : Live Γ s q b ρ) :
    s.vals b ≠ .moved := get_ne_moved h.2 (by simp)

theorem Live.same {Γ Δ : Env} {s : St} {p q : Ptr} {b : Nat} {ρ : List Step} (h : Live Γ s p b ρ)
    (h' : Live Δ s q b ρ) : p = q := by
  have := h.2.symm.trans h'.2; simpa using this

theorem Live.here {Γ : Env} {s : St} {q : Ptr} {b : Nat} {ρ : List Step} (h : Live Γ s q b ρ) : s.vals b ≠ .moved := by
  intro hm; have := h.2; rw [hm] at this; cases ρ <;> simp [Val.get] at this

theorem Live.lt {Γ : Env} {s : St} {q : Ptr} {b : Nat} {ρ : List Step} (h : Live Γ s q b ρ) : b < Γ.length :=
  goodAt_lt h.1

/-! ## Moving values around keeps the invariant -/

/-- Every pointer in the new state `s'` was somewhere in the old state `s`, and the checker still knows
the same about it. `R` says which place it came from. -/
theorem Inv.rebuild {k k' : Nat} {Γ Γ' : Env} {s s' : St} (h : Inv k Γ s) (henv : EnvOk 0 Γ')
    (len : s'.n = Γ'.length)
    (cnt : ∀ c, sumN s'.n (fun x => (s'.vals x).cnt c) = if s'.mem c then 1 else 0)
    (fresh : ∀ c, s'.next ≤ c → s'.mem c = false) (next : s.next ≤ s'.next)
    (here : ∀ {x : Nat} {i : Info}, Γ'[x]? = some i → i.ok = true → s'.vals x ≠ .moved)
    (typed : ∀ {x : Nat} {i : Info}, Γ'[x]? = some i → s'.vals x ≠ .moved → (s'.vals x).wt false i.ty)
    (gone : ∀ {x : Nat} {i : Info}, Γ'[x]? = some i → i.gone = true → s'.vals x = .moved)
    (hk : ∀ a, a < k → a < Γ'.length → a < k')
    (hlent : ∀ a P m, a < k → goodAt Γ a = true → goodAt Γ' a = true → Lent Γ a P m → Lent Γ' a P m)
    (R : Nat → List Step → Nat → List Step → Prop)
    (origin : ∀ q b ρ, Live Γ' s' q b ρ → ∃ b0 ρ0, R b ρ b0 ρ0 ∧ Live Γ s q b0 ρ0 ∧ Target s' q ∧
      (Dep Γ q b0 ρ0 false q.root q.path → Dep Γ' q b ρ false q.root q.path) ∧
      ∀ x P, goodAt Γ' x = true → s'.vals x ≠ .moved → Dep Γ q b0 ρ0 true x P → Dep Γ' q b ρ true x P ∨ Lent Γ' x P q.mutable)
    (inj : ∀ q b ρ b' ρ' b0 ρ0, Live Γ' s' q b ρ → q.mutable = true → Live Γ' s' q b' ρ' → R b ρ b0 ρ0 →
      R b' ρ' b0 ρ0 → b = b' ∧ ρ = ρ')
    (stay : ∀ p a π q b ρ r, Live Γ' s' p a π → p.mutable = true → Live Γ' s' q b ρ → (p.id, r) ∈ q.via →
      Live Γ s p a π) : Inv k' Γ' s' := by
  have good : ∀ {q b ρ}, Live Γ' s' q b ρ → goodAt Γ' q.root = true ∧ Dep Γ' q b ρ false q.root q.path := by
    intro q b ρ hq
    obtain ⟨b0, ρ0, _, h1, _, h2, _⟩ := origin q b ρ hq
    obtain ⟨i, g1, e, g2, g3⟩ := h2 (h.dep h1).2
    exact ⟨g3.2.1 ▸ (henv g1 (goodAt_get hq.1 g1) e g2).1, i, g1, e, g2, g3⟩
  -- Different places in the new state come from different places in the old one.
  have apart : ∀ {p a π q b ρ a0 π0 b0 ρ0}, Live Γ' s' p a π → Live Γ' s' q b ρ → Live Γ s p a0 π0 →
      Live Γ s q b0 ρ0 → R a π a0 π0 → R b ρ b0 ρ0 → (p.mutable = true ∨ q.mutable = true) →
      ¬ (a = b ∧ π = ρ) → ¬ (a0 = b0 ∧ π0 = ρ0) := by
    rintro p a π q b ρ a0 π0 b0 ρ0 hp hq hp0 hq0 r1 r2 hm hne ⟨rfl, rfl⟩
    obtain rfl := hp0.same hq0
    exact hne (inj p a π b ρ a0 π0 hp (hm.elim id id) hq r1 r2)
  refine ⟨len, cnt, fresh, here, typed, gone, fun hq => ?_, good, fun hq => ?_, fun hq => ?_, fun hq => ?_, fun hp hq h1 h2 h3 => ?_,
    fun hp hq h1 h2 h3 h4 => ?_, fun hh h1 hq h2 => ?_, fun hh h1 hq h2 => ?_, fun hh h1 hq h2 hp h3 h4 h5 h6 => ?_,
    fun hq => ?_, fun hh h1 hq h2 => ?_⟩
  · obtain ⟨b0, ρ0, _, h1, _⟩ := origin _ _ _ hq
    exact hk _ (h.lt h1) (goodAt_lt (good hq).1)
  · obtain ⟨b0, ρ0, _, _, h1, _⟩ := origin _ _ _ hq; exact h1
  · obtain ⟨_, i, g1, e, g2, _, g3, _⟩ := good hq
    exact g3 ▸ (henv g1 (goodAt_get hq.1 g1) e g2).2 (Nat.zero_le _)
  · obtain ⟨b0, ρ0, _, h1, _⟩ := origin _ _ _ hq
    exact ⟨Nat.lt_of_lt_of_le (h.ids h1).1 next, fun e he => Nat.lt_of_lt_of_le ((h.ids h1).2 e he) next⟩
  · obtain ⟨_, _, r1, g1, _⟩ := origin _ _ _ hp
    obtain ⟨_, _, r2, g2, _⟩ := origin _ _ _ hq
    obtain ⟨rfl, rfl⟩ := h.uniq g1 g2 h1 h2 h3
    obtain rfl := g1.same g2
    exact inj _ _ _ _ _ _ _ hp h1 hq r1 r2
  · obtain ⟨_, _, r1, g1, _⟩ := origin _ _ _ hp
    obtain ⟨_, _, r2, g2, _⟩ := origin _ _ _ hq
    exact h.sep g1 g2 h1 (apart hp hq g1 g2 r1 r2 (.inl h1) h2) h3 h4
  · obtain ⟨_, _, _, g1, _, _, g2⟩ := origin _ _ _ hq
    have g6 := stay _ _ _ _ _ _ _ hh h1 hq h2
    obtain ⟨g3, g5⟩ := h.made g6 h1 g1 h2
    exact ⟨hk _ g3 hh.lt, g5.elim (g2 _ _ hh.1 hh.here) fun g => .inr (hlent _ _ _ g3 g6.1 hh.1 g)⟩
  · obtain ⟨_, _, _, g1, _⟩ := origin _ _ _ hq
    exact h.loop (stay _ _ _ _ _ _ _ hh h1 hq h2) h1 g1 h2
  · obtain ⟨_, _, r1, g1, _⟩ := origin _ _ _ hp
    obtain ⟨_, _, r2, g2, _⟩ := origin _ _ _ hq
    exact h.over (stay _ _ _ _ _ _ _ hh h1 hq h2) h1 g2 h2 g1 (apart hp hq g1 g2 r1 r2 h6 h3) h4 h5 h6
  · obtain ⟨_, _, _, g1, _⟩ := origin _ _ _ hq; exact h.outside g1
  · obtain ⟨_, _, _, g1, _⟩ := origin _ _ _ hq
    exact h.shut (stay _ _ _ _ _ _ _ hh h1 hq h2) h1 g1 h2

/-! ## Knowing less is always safe -/

theorem goneAt_of {Γ : Env} {x : Nat} {i : Info} (h : Γ[x]? = some i) (hg : i.gone = true) : goneAt Γ x = true := by
  simp [goneAt, h, hg]

theorem goneAt_get {Γ : Env} {x : Nat} (h : goneAt Γ x = true) : ∃ i, Γ[x]? = some i ∧ i.gone = true := by
  unfold goneAt at h; split at h
  · exact ⟨_, by assumption, h⟩
  · cases h

/-- Nothing is lost between two lists of places, except about `&mut` pointers that have ended, or were in a value that
is gone, or whose data was lent to the function's caller. From `g` on, a value can be gone. -/
def Keeps (g : Nat) (Γ Δ : Env) (b b' : List Spot) : Prop :=
  ∀ e, e ∈ b → (∃ a, a ∈ b' ∧ a.covers e = true) ∨
    (e.thru = true ∧ (goodAt Δ e.x = false ∨ (g ≤ e.x ∧ goneAt Γ e.x = true) ∨ Lent Δ e.x e.f e.mutable))

theorem Keeps.refl {g : Nat} {Γ Δ : Env} {b : List Spot} : Keeps g Γ Δ b b := fun e he => .inl (Cov.of_sub (fun _ h => h) e he)

theorem Lent.mono {Γ : Env} {a : Nat} {P Q : List Step} {m m' : Bool} (h : Lent Γ a P m) (hp : P <+: Q)
    (hm : m' = true → m = true) : Lent Γ a Q m' :=
  let ⟨i, h1, l, h2, h3, h4⟩ := h; ⟨i, h1, l, h2, h3.trans hp, h4 ∘ hm⟩

theorem Ent.keep {g : Nat} {Γ Δ : Env} {b b' : List Spot} {thr : Bool} {x : Nat} {P ρ : List Step} {nr m : Bool}
    (h : Ent b thr x P ρ nr m) (hk : Keeps g Γ Δ b b') : Ent b' thr x P ρ nr m ∨
      (thr = true ∧ (goodAt Δ x = false ∨ (g ≤ x ∧ goneAt Γ x = true) ∨ Lent Δ x P m)) := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8, h9⟩ := h
  rcases hk e h1 with ⟨a, g1, g2⟩ | ⟨g1, g2⟩
  · refine .inl (Ent.mono (l := [e]) ⟨e, List.mem_singleton.mpr rfl, h2, h3, h4, h5, h6, h8, h9⟩ ?_)
    intro e' he; rw [List.mem_singleton.mp he]; exact ⟨a, g1, g2⟩
  · subst h3; exact .inr ⟨h2 ▸ g1, g2.imp id (Or.imp id fun g => g.mono h4.pre h9)⟩

/-- `Δ` allows everything `Γ` does. If a value is gone in `Γ`, `Δ` can say anything about its type and its pointers. -/
structure EnvLe (g : Nat) (Γ Δ : Env) : Prop where
  len : Γ.length = Δ.length
  get : ∀ {x : Nat} {j : Info}, Δ[x]? = some j → ∃ i : Info, Γ[x]? = some i ∧ (i.ty = j.ty ∨ i.gone = true) ∧ (∀ l, l ∈ i.lent → l ∈ j.lent) ∧
    (j.good = true → (g ≤ x ∧ i.gone = true ∧ j.ok = false) ∨
      (i.good = true ∧ (j.ok = true → i.ok = true) ∧ Keeps g Γ Δ i.tgt j.tgt))
  gone : ∀ {x : Nat} {j : Info}, Δ[x]? = some j → j.gone = true → ∃ i : Info, Γ[x]? = some i ∧ i.gone = true

section
variable {g0 : Nat}

theorem EnvLe.goneAt {Γ Δ : Env} (h : EnvLe g0 Γ Δ) {x : Nat} (hx : goneAt Δ x = true) : goneAt Γ x = true := by
  obtain ⟨j, h1, h2⟩ := goneAt_get hx
  obtain ⟨i, h3, h4⟩ := h.gone h1 h2
  exact goneAt_of h3 h4

theorem EnvLe.good {Γ Δ : Env} (h : EnvLe g0 Γ Δ) {x : Nat} (hx : goodAt Δ x = true) :
    goodAt Γ x = true ∨ (g0 ≤ x ∧ Kraken.goneAt Γ x = true) := by
  obtain ⟨j, h1, h2⟩ := goodAt_iff.mp hx
  obtain ⟨i, h3, _, _, h4⟩ := h.get h1
  exact (h4 h2).elim (fun h => .inr ⟨h.1, goneAt_of h3 h.2.1⟩) fun h => .inl (goodAt_of h3 h.1)

theorem EnvLe.lent {Γ Δ : Env} (h : EnvLe g0 Γ Δ) {x : Nat} {P : List Step} {m : Bool} (hx : goodAt Δ x = true)
    (hl : Lent Γ x P m) : Lent Δ x P m := by
  obtain ⟨j, h1, h2⟩ := goodAt_iff.mp hx
  obtain ⟨i, h3, _, h4, _⟩ := h.get h1
  obtain ⟨i', g1, l, g2, g3⟩ := hl
  rw [h3] at g1; cases g1
  exact ⟨j, h1, l, h4 l g2, g3⟩

theorem EnvLe.refl (Γ : Env) : EnvLe g0 Γ Γ :=
  ⟨rfl, fun {_ j} h => ⟨j, h, .inl rfl, fun _ h => h, fun hg => .inr ⟨hg, id, Keeps.refl⟩⟩, fun {_ j} h hg => ⟨j, h, hg⟩⟩

theorem EnvLe.trans {Γ Δ Θ : Env} (h : EnvLe g0 Γ Δ) (h' : EnvLe g0 Δ Θ) : EnvLe g0 Γ Θ := by
  refine ⟨h.len.trans h'.len, fun {x k} hx => ?_, fun hx hg => let ⟨_, h1, h2⟩ := h'.gone hx hg; h.gone h1 h2⟩
  obtain ⟨j, h1, h2, l2, h3⟩ := h'.get hx
  obtain ⟨i, g1, g2, l1, g3⟩ := h.get h1
  have hty : i.ty = k.ty ∨ i.gone = true := g2.elim (fun g2 => h2.imp g2.trans fun h2 => by
    obtain ⟨_, d1, d2⟩ := h.gone h1 h2
    rw [g1] at d1; cases d1; exact d2) .inr
  refine ⟨i, g1, hty, fun l hl => l2 l (l1 l hl), fun hk => ?_⟩
  rcases h3 hk with ⟨c0, c1, c2⟩ | ⟨a1, a2, a4⟩
  · obtain ⟨i', d1, d2⟩ := h.gone h1 c1
    rw [g1] at d1; cases d1
    exact .inl ⟨c0, d2, c2⟩
  rcases g3 a1 with ⟨c0, c1, c2⟩ | ⟨b1, b2, b4⟩
  · refine .inl ⟨c0, c1, ?_⟩
    cases hh : k.ok with
    | false => rfl
    | true => rw [a2 hh] at c2; cases c2
  refine .inr ⟨b1, b2 ∘ a2, fun e he => ?_⟩
  rcases b4 e he with ⟨a, c1, c2⟩ | ⟨c1, c2⟩
  · rcases a4 a c1 with ⟨a', c3, c4⟩ | ⟨c3, c4⟩
    · exact .inl ⟨a', c3, Spot.covers_trans c4 c2⟩
    · refine .inr ⟨Spot.covers_thru c2 ▸ c3, ?_⟩
      rw [← Spot.covers_x c2]
      exact c4.imp id (Or.imp (fun c => ⟨c.1, h.goneAt c.2⟩) fun c =>
        c.mono (Spot.covers_f c2) (covers_iff.mp c2).2.2.2.1)
  · refine .inr ⟨c1, ?_⟩
    cases hg : goodAt Θ e.x with
    | false => exact .inl rfl
    | true =>
      refine .inr ?_
      rcases c2 with c | c | c
      · rcases h'.good hg with c' | c'
        · rw [c'] at c; cases c
        · exact .inl ⟨c'.1, h.goneAt c'.2⟩
      · exact .inl c
      · exact .inr (h'.lent hg c)

theorem EnvLe.dep {Γ Δ : Env} (h : EnvLe g0 Γ Δ) {q : Ptr} {b : Nat} {ρ : List Step} {thr : Bool} {x : Nat}
    {P : List Step} (hb : goodAt Δ b = true) (hn : Kraken.goneAt Γ b ≠ true) (hd : Dep Γ q b ρ thr x P) : Dep Δ q b ρ thr x P ∨
      (thr = true ∧ (goodAt Δ x = false ∨ (g0 ≤ x ∧ Kraken.goneAt Γ x = true) ∨ Lent Δ x P q.mutable)) := by
  obtain ⟨j, h1, h2⟩ := goodAt_iff.mp hb
  obtain ⟨i, h3, _, _, h4⟩ := h.get h1
  obtain ⟨i', g1, g2⟩ := hd
  rw [h3] at g1; cases g1
  rcases h4 h2 with h4 | h4
  · exact absurd (goneAt_of h3 h4.2.1) hn
  · exact (g2.keep h4.2.2).imp (fun g => ⟨j, h1, g⟩) id

theorem Inv.weaken {k : Nat} {Γ Δ : Env} {s : St} (h : Inv k Γ s) (hle : EnvLe g0 Γ Δ) (hΔ : EnvOk 0 Δ) : Inv k Δ s := by
  -- A variable that has a value isn't gone.
  have here : ∀ {x}, s.vals x ≠ .moved → Kraken.goneAt Γ x ≠ true := fun hm hg =>
    let ⟨_, h1, h2⟩ := goneAt_get hg; hm (h.gone h1 h2)
  have live : ∀ {q b ρ}, Live Δ s q b ρ → Live Γ s q b ρ := fun hq =>
    ⟨(hle.good hq.1).resolve_right fun hg => here hq.here hg.2, hq.2⟩
  refine h.rebuild hΔ (h.len.trans hle.len) h.cnt h.fresh (Nat.le_refl _) (fun hx hj => ?_) (fun hx hm => ?_)
    (fun hx hg => let ⟨_, h1, h2⟩ := hle.gone hx hg; h.gone h1 h2)
    (fun _ h _ => h) (fun _ _ _ _ _ => hle.lent) (fun b ρ b0 ρ0 => b = b0 ∧ ρ = ρ0) (fun q b ρ hq => ?_) ?_ ?_
  · obtain ⟨i, h1, _, _, h2⟩ := hle.get hx
    rcases h2 (good_of_ok hj) with h2 | h2
    · rw [hj] at h2; cases h2.2.2
    · exact h.here h1 (h2.2.1 hj)
  · obtain ⟨i, h1, h2, _⟩ := hle.get hx
    exact h2.resolve_right (fun g => hm (h.gone h1 g)) ▸ h.typed h1 hm
  · have hq' := live hq
    refine ⟨b, ρ, ⟨rfl, rfl⟩, hq', h.target hq', fun hd => ?_, fun x P hx hm hd => ?_⟩
    · exact (hle.dep hq.1 (here hq.here) hd).resolve_right (by simp)
    · exact (hle.dep hq.1 (here hq.here) hd).imp id fun g =>
        (g.2.resolve_left (by simp [hx])).resolve_left fun g => here hm g.2
  · rintro q b ρ b' ρ' b0 ρ0 _ _ _ ⟨rfl, rfl⟩ ⟨rfl, rfl⟩; exact ⟨rfl, rfl⟩
  · intro p a π q b ρ r hp _ _ _; exact live hp

/-! ## Making variables unusable -/

theorem map_dead_le (Γ : Env) (f : Nat → Info → Info) (hf : ∀ x i, f x i = i ∨ f x i = i.dead) :
    EnvLe g0 Γ (Γ.mapIdx f) := by
  refine ⟨by simp, fun {x j} hx => ?_, fun {x j} hx hg => ?_⟩ <;>
    simp only [List.getElem?_mapIdx, Option.map_eq_some_iff] at hx <;> obtain ⟨i, hi, rfl⟩ := hx
  case refine_2 => exact ⟨i, hi, by rcases hf x i with h | h <;> rw [h] at hg <;> exact hg⟩
  rcases hf x i with h | h <;> rw [h]
  · exact ⟨i, hi, .inl rfl, fun _ h => h, fun hg => .inr ⟨hg, id, Keeps.refl⟩⟩
  · exact ⟨i, hi, .inl rfl, fun _ h => h, fun hg => by cases hg⟩

theorem settle_iter (k : Nat) (Γ : Env) :
    let Δ := iter (fun Γ : Env => Γ.map fun i => if i.tgt.all fun e => e.thru || goodAt Γ e.x then i else i.dead) k Γ
    EnvLe g0 Γ Δ ∧ ∀ (x : Nat) (j : Info), Δ[x]? = some j → j.good = true → Γ[x]? = some j := by
  induction k generalizing Γ with
  | zero => exact ⟨EnvLe.refl _, fun _ _ h _ => h⟩
  | succ k ih =>
    simp only [iter]
    obtain ⟨h1, h2⟩ := ih (Γ.map fun i => if i.tgt.all fun e => e.thru || goodAt Γ e.x then i else i.dead)
    refine ⟨?_, fun x j hx hj => ?_⟩
    · refine EnvLe.trans (Δ := Γ.map fun i => if i.tgt.all fun e => e.thru || goodAt Γ e.x then i else i.dead) ?_ h1
      refine ⟨by simp, fun {x j} hx => ?_, fun {x j} hx hg => ?_⟩ <;>
        simp only [List.getElem?_map, Option.map_eq_some_iff] at hx <;> obtain ⟨i, hi, rfl⟩ := hx
      case refine_2 => exact ⟨i, hi, by split at hg <;> exact hg⟩
      split
      · exact ⟨i, hi, .inl rfl, fun _ h => h, fun hg => .inr ⟨hg, id, Keeps.refl⟩⟩
      · exact ⟨i, hi, .inl rfl, fun _ h => h, fun hg => by cases hg⟩
    · have := h2 x j hx hj
      simp only [List.getElem?_map, Option.map_eq_some_iff] at this
      obtain ⟨i, hi, rfl⟩ := this
      split at hj
      · rename_i h; rw [ite_eq_left h]; exact hi
      · cases hj

theorem settle_le (Γ : Env) : EnvLe g0 Γ (settle Γ) := (settle_iter _ Γ).1
theorem settle_get {Γ : Env} {x : Nat} {j : Info} (h : (settle Γ)[x]? = some j) (hj : j.good = true) :
    Γ[x]? = some j := (settle_iter (g0 := 0) _ Γ).2 x j h hj

theorem trim_good (Γ : Env) (x : Nat) : goodAt (Γ.map (·.trim Γ)) x = goodAt Γ x := by
  unfold goodAt
  rw [List.getElem?_map]
  cases Γ[x]? <;> rfl

theorem trim_le (Γ : Env) : EnvLe g0 Γ (Γ.map (·.trim Γ)) := by
  refine ⟨by simp, fun {x j} hx => ?_, fun {x j} hx hg => ?_⟩ <;>
    simp only [List.getElem?_map, Option.map_eq_some_iff] at hx <;> obtain ⟨i, hi, rfl⟩ := hx
  case refine_2 => exact ⟨i, hi, hg⟩
  refine ⟨i, hi, .inl rfl, fun _ h => h, fun hg => .inr ⟨hg, id, fun e he => ?_⟩⟩
  rw [trim_good]
  by_cases h : (!e.thru || goodAt Γ e.x) = true
  · exact .inl ⟨e, List.mem_filter.mpr ⟨he, h⟩, e.covers_self⟩
  · simp only [Bool.or_eq_true, Bool.not_eq_true', not_or, Bool.not_eq_false, Bool.not_eq_true] at h
    exact .inr ⟨h.1, .inl h.2⟩

theorem drop_le (Γ : Env) (g : Nat → Info → Bool) : EnvLe g0 Γ (drop Γ g) :=
  (map_dead_le Γ _ fun _ i => by split <;> simp).trans ((settle_le _).trans (trim_le _))

/-- What is still usable wasn't chosen. -/
theorem drop_get {Γ : Env} {g : Nat → Info → Bool} {x : Nat} {j : Info} (h : (drop Γ g)[x]? = some j)
    (hj : j.good = true) : ∃ i : Info, Γ[x]? = some i ∧ g x i = false ∧ i.good = true ∧
      ∀ e, e ∈ j.tgt → e ∈ i.tgt := by
  simp only [drop, List.getElem?_map, Option.map_eq_some_iff] at h
  obtain ⟨i, h1, rfl⟩ := h
  have := settle_get h1 hj
  simp only [List.getElem?_mapIdx, Option.map_eq_some_iff] at this
  obtain ⟨i', h2, rfl⟩ := this
  by_cases hg : g x i' = true
  · rw [ite_eq_left hg] at hj; cases hj
  · rw [ite_eq_right hg] at hj ⊢
    exact ⟨i', h2, by simpa using hg, hj, fun e he => (List.mem_filter.mp he).1⟩

theorem kill_le (m : Bool) (Γ : Env) (x : Nat) (f : List Step) : EnvLe g0 Γ (kill m Γ x f) := drop_le _ _

/-- After a use of `x.f`, no usable pointer that conflicts with it depends on it. -/
theorem kill_get {m : Bool} {Γ : Env} {x b : Nat} {f : List Step} {j : Info}
    (h : (kill m Γ x f)[b]? = some j) (hj : j.good = true) :
    ∀ e, e ∈ j.tgt → e.x = x → (m = true ∨ e.mutable = true) → Apart e.f f := by
  obtain ⟨i, _, h2, _, h4⟩ := drop_get h hj
  intro e he hx hm
  have := List.any_eq_false.mp h2 e (h4 e he)
  simp only [Spot.hits, hx, beq_self_eq_true, Bool.true_and, Bool.and_eq_true, Bool.or_eq_true, not_and,
    Bool.not_eq_true] at this
  exact apart_of_meets (this hm)

end

/-! ## Reading memory -/

theorem Inv.pathLive {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {x : Nat} (hx : x < Γ.length) (p : List Step) :
    (s.vals x).pathLive s.mem p = true := by
  have hlt : x < s.n := h.len ▸ hx
  refine pathLive_of (fun c hc => ?_) p
  have h1 := h.cnt c
  have h2 := le_sumN (fun x => (s.vals x).cnt c) hlt
  split at h1
  · assumption
  · omega

theorem load_ok {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {l : Loc} (hx : l.root < Γ.length) {u : Val} {t : Ty}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)) (hu : u.wt false t) :
    s.load l = some u := by
  have hlt : l.root < s.n := h.len ▸ hx
  unfold St.load
  have hum := wt_not_moved hu
  rw [ite_eq_left ⟨hlt, h.pathLive hx _⟩, hat]
  cases u <;> simp_all

end Kraken
