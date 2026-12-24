import KrakenProofs.Check
/-!
# What stays true while an accepted program runs

`Inv` links what the checker knows to what is really in memory. The main parts are:

* **cnt**: every buffer that is allocated has exactly one owner. No leaks, no double frees.
* **live**: every pointer in a usable variable leads to a value of the right type.
* **excl**: a `&mut` never overlaps another usable pointer, unless one was made from the other.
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

/-! ## Places and paths -/

theorem path_append (f g : Fields) : (f ++ g).path = f.path ++ g.path := by
  simp [Fields.path]

theorem path_prefix {f g : Fields} (h : f.path <+: g.path) : f <+: g := by
  induction f generalizing g with
  | nil => exact List.nil_prefix
  | cons a f ih =>
    cases g with
    | nil => simp [Fields.path] at h
    | cons b g =>
      simp only [Fields.path, List.map_cons, List.cons_prefix_cons] at h
      rw [List.cons_prefix_cons]
      refine ⟨?_, ih h.2⟩
      cases a <;> cases b <;> simp_all

theorem apart_of_meets {f g : Fields} (h : meets f g = false) : Apart f.path g.path := by
  simp only [meets, Bool.or_eq_false_iff] at h
  refine ⟨fun h' => ?_, fun h' => ?_⟩
  · have := List.isPrefixOf_iff_prefix.mpr (path_prefix h'); simp_all
  · have := List.isPrefixOf_iff_prefix.mpr (path_prefix h'); simp_all

theorem Apart.right {p q r : List Step} (h : Apart p q) (hr : q <+: r) : Apart p r := by
  obtain ⟨t, rfl⟩ := hr; exact (h.symm.append t).symm

theorem Apart.left {p q r : List Step} (h : Apart p q) (hr : p <+: r) : Apart r q :=
  (h.symm.right hr).symm

theorem Apart.under {p q : List Step} (b : List Step) (h : Apart p q) : Apart (b ++ p) (b ++ q) :=
  ⟨fun h' => h.1 ((List.prefix_append_right_inj b).mp h'),
    fun h' => h.2 ((List.prefix_append_right_inj b).mp h')⟩

/-- The place `e` describes the path `p`, starting from `b`. -/
def Spot.Fits (e : Spot) (b p : List Step) : Prop :=
  if e.deep then b ++ e.f.path <+: p else p = b ++ e.f.path

theorem Spot.Fits.pre {e : Spot} {b p : List Step} (h : e.Fits b p) : b ++ e.f.path <+: p := by
  unfold Spot.Fits at h
  split at h
  · exact h
  · exact h ▸ List.prefix_refl _

/-- The rest of the path: something inside the buffer if `item`, otherwise nothing. -/
def Rest (item : Bool) (r : List Step) : Prop := if item then ∃ r', r = .inn :: r' else r = []

theorem fits_new (x : Nat) (f : Fields) {item : Bool} (flat : Bool) {r : List Step} (hr : Rest item r)
    (b : List Step) : (⟨x, f, item, flat⟩ : Spot).Fits b (b ++ f.path ++ r) := by
  cases item with
  | false => simp only [Rest, Bool.false_eq_true, ite_false] at hr; simp [Spot.Fits, hr]
  | true =>
    simp only [Rest, ite_true] at hr
    obtain ⟨r', rfl⟩ := hr
    simp only [Spot.Fits, ite_true]
    exact List.prefix_append _ _

theorem Spot.Fits.sub {e : Spot} {b p : List Step} (h : e.Fits b p) (f : Fields) {item : Bool} (flat : Bool)
    {r : List Step} (hr : Rest item r) : (e.sub f item flat).Fits b (p ++ f.path ++ r) := by
  unfold Spot.sub
  by_cases hd : e.deep = true
  · simp only [Spot.Fits, hd, ite_true, Bool.true_or] at h ⊢
    exact h.trans ((List.prefix_append _ _).trans (List.prefix_append _ _))
  · simp only [Spot.Fits, hd] at h
    subst h
    have := fits_new e.x (e.f ++ f) (e.flat || flat) hr b
    simpa [path_append, hd] using this

@[simp] theorem sub_x (e : Spot) (f : Fields) (item flat : Bool) : (e.sub f item flat).x = e.x := rfl
@[simp] theorem sub_flat (e : Spot) (f : Fields) (item flat : Bool) :
    (e.sub f item flat).flat = (e.flat || flat) := rfl

theorem covers_iff {a e : Spot} : a.covers e = true ↔ a.x = e.x ∧ (a.flat = true → e.flat = true) ∧
    ((a.f = e.f ∧ a.deep = e.deep) ∨ (a.deep = true ∧ a.f <+: e.f)) := by
  simp only [Spot.covers, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq, List.isPrefixOf_iff_prefix,
    Bool.not_eq_true', and_assoc]
  refine and_congr_right fun _ => and_congr_left fun _ => ?_
  cases a.flat <;> cases e.flat <;> simp

theorem Spot.Fits.cover {a e : Spot} {b p : List Step} (h : e.Fits b p) (hc : a.covers e = true) :
    a.x = e.x ∧ a.Fits b p := by
  obtain ⟨h1, _, h2⟩ := covers_iff.mp hc
  refine ⟨h1, ?_⟩
  rcases h2 with ⟨h3, h4⟩ | ⟨h3, t, ht⟩
  · simpa only [Spot.Fits, h3, h4] using h
  · simp only [Spot.Fits, h3, ite_true]
    refine List.IsPrefix.trans ?_ h.pre
    rw [← ht, path_append, ← List.append_assoc]
    exact List.prefix_append _ _

theorem Spot.covers_self (e : Spot) : e.covers e = true := covers_iff.mpr ⟨rfl, id, .inl ⟨rfl, rfl⟩⟩

theorem Spot.covers_flat {a e : Spot} (h : a.covers e = true) (ha : a.flat = true) : e.flat = true :=
  (covers_iff.mp h).2.1 ha

/-- Every place in `b` is also in `b'`. -/
def Cov (b b' : List Spot) : Prop := ∀ e, e ∈ b → ∃ a, a ∈ b' ∧ a.covers e = true

theorem cov_iff {b b' : List Spot} : covered b b' = true ↔ Cov b b' := by
  simp [covered, Cov, List.all_eq_true, List.any_eq_true]

theorem Cov.of_sub {b b' : List Spot} (h : ∀ e, e ∈ b → e ∈ b') : Cov b b' :=
  fun e he => ⟨e, h e he, e.covers_self⟩

theorem Spot.covers_trans {a b c : Spot} (h : a.covers b = true) (h' : b.covers c = true) :
    a.covers c = true := by
  obtain ⟨h1, h2, h3⟩ := covers_iff.mp h
  obtain ⟨g1, g2, g3⟩ := covers_iff.mp h'
  refine covers_iff.mpr ⟨h1.trans g1, g2 ∘ h2, ?_⟩
  rcases h3 with ⟨h3, h4⟩ | ⟨h3, h4⟩ <;> rcases g3 with ⟨g3, g4⟩ | ⟨g3, g4⟩
  · exact .inl ⟨h3.trans g3, h4.trans g4⟩
  · exact .inr ⟨h4.trans g3, h3 ▸ g4⟩
  · exact .inr ⟨h3, g3 ▸ h4⟩
  · exact .inr ⟨h3, h4.trans g4⟩

theorem Cov.trans {a b c : List Spot} (h : Cov a b) (h' : Cov b c) : Cov a c := fun e he => by
  obtain ⟨e1, h1, h2⟩ := h e he
  obtain ⟨e2, h3, h4⟩ := h' e1 h1
  exact ⟨e2, h3, Spot.covers_trans h4 h2⟩

theorem Spot.covers_x {a e : Spot} (h : a.covers e = true) : a.x = e.x := (covers_iff.mp h).1

/-! ## The invariant -/

/-- `p` leads to a value of its type, at one of the places `tg`. -/
structure PtrOk (s : St) (tg : List Spot) (p : Ptr) : Prop where
  mem : ∃ e : Spot, e ∈ tg ∧ e.x = p.root ∧ e.Fits [] p.path ∧ (e.flat = true → p.ty.noRef = true)
  lt : p.root < s.n
  target : ∃ u, (s.vals p.root).at (s.slot p.root) p.path = some (u, p.stamp) ∧ u.wt false p.ty

/-- The value `v` is what the checker says in `i`. -/
structure ValOk (s : St) (i : Info) (v : Val) : Prop where
  wt : v.wt false i.ty
  ptrs : ∀ p, v.hasP p → PtrOk s i.tgt p

/-- Every place is in a variable that can be trusted. -/
def BorOk (Γ : Env) (tg : List Spot) : Prop :=
  ∀ e, e ∈ tg → ∃ i : Info, Γ[e.x]? = some i ∧ i.good = true

structure EnvOk (Γ : Env) : Prop where
  ty : ∀ {x : Nat} {i : Info}, Γ[x]? = some i → i.good = true → i.ty.varOk = true
  bor : ∀ {x : Nat} {i : Info}, Γ[x]? = some i → i.good = true → BorOk Γ i.tgt
  self : ∀ {x : Nat} {i : Info}, Γ[x]? = some i → i.good = true → ∀ e, e ∈ i.tgt → e.x ≠ x

/-- `q`, whose places are `tg`, was made from the pointer `p` in variable `a`. -/
def Made (tg : List Spot) (a : Nat) (p q : Ptr) : Prop :=
  ∃ e : Spot, e ∈ tg ∧ e.x = a ∧ e.Fits p.path q.path

/-- `s` matches `Γ`, while the value `e` is held between two variables. -/
structure Inv (Γ : Env) (s : St) (e : Val) : Prop where
  len : s.n = Γ.length
  env : EnvOk Γ
  cnt : ∀ c, sumN s.n (fun x => (s.vals x).cnt c) + e.cnt c = if s.mem c then 1 else 0
  fresh : ∀ c, s.next ≤ c → s.mem c = false
  live : ∀ (x : Nat) (i : Info), Γ[x]? = some i → i.good = true → s.vals x ≠ .moved →
    ValOk s i (s.vals x)
  here : ∀ (x : Nat) (i : Info), Γ[x]? = some i → i.ok = true → s.vals x ≠ .moved
  excl : ∀ (a b : Nat) (ia ib : Info), Γ[a]? = some ia → Γ[b]? = some ib → ia.ok = true →
    ib.good = true → a ≠ b →
    ∀ p q, (s.vals a).hasP p → p.mutable = true → (s.vals b).hasP q → p.root = q.root →
      Made ib.tgt a p q ∨ Apart p.path q.path ∨ (q.mutable = true ∧ Made ia.tgt b q p)

/-- The value `e` is about to be stored somewhere, and `i` describes it. -/
structure Held (Γ : Env) (s : St) (i : Info) (e : Val) : Prop where
  ty : i.ty.varOk = true
  bor : BorOk Γ i.tgt
  val : ValOk s i e
  /-- A `&mut` in `e` overlaps only the `&mut` pointers it was made from. -/
  muts : ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true → ∀ p q, e.hasP p → p.mutable = true →
    (s.vals b).hasP q → p.root = q.root → Apart p.path q.path ∨ (q.mutable = true ∧ Made i.tgt b q p)
  /-- A pointer in `e` overlaps only the `&mut` pointers it was made from. -/
  any : ∀ (a : Nat) (ia : Info), Γ[a]? = some ia → ia.ok = true → ∀ p q, (s.vals a).hasP p → p.mutable = true →
    e.hasP q → p.root = q.root → Made i.tgt a p q ∨ Apart p.path q.path

/-! ## The checker's tests -/

theorem goodAt_iff {Γ : Env} {x : Nat} : goodAt Γ x = true ↔ ∃ i : Info, Γ[x]? = some i ∧ i.good = true := by
  unfold goodAt
  constructor
  · intro h; split at h
    · exact ⟨_, by assumption, h⟩
    · cases h
  · rintro ⟨i, h1, h2⟩; rw [h1]; exact h2

theorem borOk_iff {Γ : Env} {tg : List Spot} (h : (tg.all fun e => goodAt Γ e.x) = true) : BorOk Γ tg :=
  fun e he => goodAt_iff.mp (List.all_eq_true.mp h e he)

theorem infoOk_iff {Γ : Env} {i : Info} (h : infoOk Γ i = true) :
    i.ty.varOk = true ∧ BorOk Γ i.tgt := by
  simp only [infoOk, Bool.and_eq_true] at h
  exact ⟨h.1, borOk_iff h.2⟩

theorem all_ne {tg : List Spot} {x : Nat} (h : (tg.all fun e => e.x != x) = true) :
    ∀ e, e ∈ tg → e.x ≠ x := fun e he => by simpa using List.all_eq_true.mp h e he

theorem envOk_iff {Γ : Env} (h : envOk Γ = true) : EnvOk Γ := by
  have key : ∀ {x : Nat} {i : Info}, Γ[x]? = some i → i.good = true →
      infoOk Γ i = true ∧ ∀ e, e ∈ i.tgt → e.x ≠ x := by
    intro x i hx hi
    have hlt : x < Γ.length := (List.getElem?_eq_some_iff.mp hx).1
    have := List.all_eq_true.mp h x (List.mem_range.mpr hlt)
    simp only [hx, hi, Bool.not_true, Bool.false_or, Bool.and_eq_true] at this
    exact ⟨this.1, all_ne this.2⟩
  exact ⟨fun h1 h2 => (infoOk_iff (key h1 h2).1).1, fun h1 h2 => (infoOk_iff (key h1 h2).1).2,
    fun h1 h2 => (key h1 h2).2⟩

theorem norm_some {G Γ Δ : Env} (h : norm G Γ = some Δ) : Δ = Γ ∧ EnvOk Γ := by
  unfold norm at h
  split at h
  · rename_i he; exact ⟨(Option.some.inj h).symm, envOk_iff (by simp_all)⟩
  · cases h

theorem live_some {Γ : Env} {x : Nat} {i : Info} (h : live Γ x = some i) :
    Γ[x]? = some i ∧ i.ok = true := by
  unfold live at h
  split at h
  · split at h
    · cases h; exact ⟨by assumption, by assumption⟩
    · cases h
  · cases h

theorem varOk_plain {t : Ty} (h : t.varOk = true) : t.plain = true ∨ ∃ u, t = .ref true u := by
  cases t with
  | ref m u => cases m <;> simp_all [Ty.varOk, Ty.plain]
  | _ => exact .inl h

theorem good_of_ok {i : Info} (h : i.ok = true) : i.good = true := by simp [Info.good, h]

/-! ## Facts about values -/

theorem at_ne_moved {v u : Val} {c c' : Nat} {p : List Step} (h : v.at c p = some (u, c'))
    (hu : u ≠ .moved) : v ≠ .moved := by
  rintro rfl
  cases p with
  | nil => simp only [Val.at, Option.some.injEq, Prod.mk.injEq] at h; exact hu h.1.symm
  | cons s p => cases s <;> simp [Val.at] at h

theorem wt_not_moved {v : Val} {t : Ty} (h : v.wt false t) : v ≠ .moved := by
  rintro rfl; cases t <;> exact h

theorem hasP_not_moved {v : Val} {p : Ptr} (h : v.hasP p) : v ≠ .moved := by
  rintro rfl; exact h

theorem Inv.val {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {x : Nat} {i : Info}
    (hx : Γ[x]? = some i) (hi : i.ok = true) : ValOk s i (s.vals x) :=
  h.live x i hx (good_of_ok hi) (h.here x i hx hi)

theorem PtrOk.mono {s : St} {b b' : List Spot} {p : Ptr} (h : PtrOk s b p)
    (hb : Cov b b') : PtrOk s b' p :=
  ⟨let ⟨e, h1, h2, h3, h4⟩ := h.mem; let ⟨a, g1, g2⟩ := hb e h1
    ⟨a, g1, (h3.cover g2).1.trans h2, (h3.cover g2).2, h4 ∘ Spot.covers_flat g2⟩, h.lt, h.target⟩

theorem PtrOk.here {s : St} {b : List Spot} {p : Ptr} (h : PtrOk s b p) : s.vals p.root ≠ .moved := by
  obtain ⟨u, h1, h2⟩ := h.target
  exact at_ne_moved h1 (wt_not_moved h2)

theorem Made.mono {b b' : List Spot} {a : Nat} {p q : Ptr} (h : Made b a p q)
    (hb : Cov b b') : Made b' a p q :=
  let ⟨e, h1, h2, h3⟩ := h; let ⟨a, g1, g2⟩ := hb e h1
  ⟨a, g1, (h3.cover g2).1.trans h2, (h3.cover g2).2⟩

/-- What a pointer points at never has a `&mut` in it. -/
theorem hasP_plain {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) (ht : t.varOk = true) {p : Ptr}
    (hp : v.hasP p) : p.ty.plain = true := by
  induction v generalizing b t with
  | own c t' xs ih =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP] at h hp
    rename_i u
    refine ih h.2 ?_ hp
    have : u.plain = true := ht
    cases u with
    | ref m w => simp only [Ty.plain, Bool.and_eq_true] at this; exact this.2
    | _ => exact this
  | pr x y ihx ihy =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP] at h hp
    rename_i u w
    have hh : u.plain = true ∧ w.plain = true := by
      simpa only [Ty.varOk, Ty.plain, Bool.and_eq_true] using ht
    have lift : ∀ {t : Ty}, t.plain = true → t.varOk = true := fun {t} h => by
      cases t with
      | ref m w => simp only [Ty.plain, Bool.and_eq_true] at h; exact h.2
      | _ => exact h
    exact hp.elim (ihx h.1 (lift hh.1)) (ihy h.2 (lift hh.2))
  | cons x y ihx ihy =>
    cases b <;> simp only [Val.wt, Val.hasP] at h hp
    exact hp.elim (ihx h.1 ht) (ihy h.2 ht)
  | ptr q =>
    cases b <;> cases t <;> simp only [Val.wt, Val.hasP] at h hp
    subst hp; rw [h.2]; exact ht
  | _ => exact hp.elim

/-- A usable variable that holds a `&mut` has a `&mut` type. -/
theorem mutRef_of {s : St} {i : Info} {v : Val} (h : ValOk s i v) (ht : i.ty.varOk = true) {p : Ptr}
    (hp : v.hasP p) (hm : p.mutable = true) : ∃ u, i.ty = .ref true u ∧ v = .ptr p := by
  rcases varOk_plain ht with h' | ⟨u, h'⟩
  · have := plain_shared h.wt h' hp; simp_all
  · refine ⟨u, h', ?_⟩
    have hw := h.wt; rw [h'] at hw
    cases v <;> simp only [Val.wt] at hw
    simp only [Val.hasP] at hp; rw [hp]

theorem PtrOk.root {Γ : Env} {s : St} {b : List Spot} {p : Ptr} (h : PtrOk s b p) (hb : BorOk Γ b) :
    ∃ i : Info, Γ[p.root]? = some i ∧ i.good = true := by
  obtain ⟨e, h1, h2, _⟩ := h.mem
  exact h2 ▸ hb e h1

/-- Nothing points at a `&mut` variable. -/
theorem Inv.root_plain {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {b : List Spot} {p : Ptr}
    (hp : PtrOk s b p) (hpl : p.ty.plain = true) {iy : Info} (g1 : Γ[p.root]? = some iy)
    (g2 : iy.good = true) : iy.ty.isMutRef = false := by
  have hw := (h.live _ iy g1 g2 hp.here).wt
  obtain ⟨u, g3, g4⟩ := hp.target
  cases hty : iy.ty with
  | ref m w =>
    cases m with
    | false => rfl
    | true =>
      rw [hty] at hw
      cases hval : s.vals p.root <;> rw [hval] at hw g3 <;> simp only [Val.wt] at hw
      cases hpath : p.path with
      | nil =>
        rw [hpath] at g3
        simp only [Val.at, Option.some.injEq, Prod.mk.injEq] at g3
        rw [← g3.1] at g4
        cases hpt : p.ty <;> rw [hpt] at g4 hpl <;> simp only [Val.wt] at g4
        simp only [Ty.plain, Bool.and_eq_true] at hpl
        rw [← g4.1, hw.1] at hpl
        cases hpl.1
      | cons st l => rw [hpath] at g3; cases st <;> simp [Val.at] at g3
  | _ => rfl

/-! ## Knowing less is always safe -/

/-- `x` is a `&mut` pointer that has ended. -/
def Ended (Γ : Env) (x : Nat) : Prop :=
  ∃ i : Info, Γ[x]? = some i ∧ i.ty.isMutRef = true ∧ i.good = false

theorem ended_iff {Γ : Env} {x : Nat} : ended Γ x = true ↔ Ended Γ x := by
  unfold ended Ended
  constructor
  · intro h; split at h
    · simp only [Bool.and_eq_true, Bool.not_eq_true'] at h; exact ⟨_, by assumption, h⟩
    · cases h
  · rintro ⟨i, h1, h2, h3⟩; rw [h1]; simp [h2, h3]

/-- Nothing is lost between two lists of places, except about `&mut` pointers that have ended. -/
def Keeps (Δ : Env) (b b' : List Spot) : Prop :=
  ∀ e, e ∈ b → (∃ a, a ∈ b' ∧ a.covers e = true) ∨ Ended Δ e.x

theorem Cov.keeps {Δ : Env} {b b' : List Spot} (h : Cov b b') : Keeps Δ b b' := fun e he => .inl (h e he)

theorem Keeps.refl {Δ : Env} {b : List Spot} : Keeps Δ b b := (Cov.of_sub fun _ h => h).keeps

theorem Keeps.trim (Δ : Env) (i : Info) : Keeps Δ i.tgt (i.trim Δ).tgt := by
  intro e he
  by_cases h : ended Δ e.x = true
  · exact .inr (ended_iff.mp h)
  · exact .inl ⟨e, List.mem_filter.mpr ⟨he, by simpa using h⟩, e.covers_self⟩

/-- `Δ` allows everything `Γ` does. -/
structure EnvLe (Γ Δ : Env) : Prop where
  len : Γ.length = Δ.length
  ty : ∀ (x : Nat) (j : Info), Δ[x]? = some j → ∃ i : Info, Γ[x]? = some i ∧ i.ty = j.ty
  info : ∀ (x : Nat) (i j : Info), Γ[x]? = some i → Δ[x]? = some j → j.good = true →
    i.good = true ∧ (j.ok = true → i.ok = true) ∧ Keeps Δ i.tgt j.tgt

theorem EnvLe.at {Γ Δ : Env} (h : EnvLe Γ Δ) {x : Nat} {j : Info} (hx : Δ[x]? = some j)
    (hj : j.good = true) : ∃ i : Info, Γ[x]? = some i ∧ i.ty = j.ty ∧ i.good = true ∧
      (j.ok = true → i.ok = true) ∧ Keeps Δ i.tgt j.tgt := by
  obtain ⟨i, h1, h2⟩ := h.ty x j hx
  exact ⟨i, h1, h2, h.info x i j h1 hx hj⟩

theorem EnvLe.refl (Γ : Env) : EnvLe Γ Γ :=
  ⟨rfl, fun _ j h => ⟨j, h, rfl⟩, fun _ i j h h' hj => by
    rw [h] at h'; cases h'; exact ⟨hj, id, Keeps.refl⟩⟩

theorem EnvLe.trans {Γ Δ Θ : Env} (h : EnvLe Γ Δ) (h' : EnvLe Δ Θ) : EnvLe Γ Θ := by
  have hty : ∀ (x : Nat) (j : Info), Θ[x]? = some j → ∃ i : Info, Γ[x]? = some i ∧ i.ty = j.ty := by
    intro x j hx
    obtain ⟨k, h1, h2⟩ := h'.ty x j hx
    obtain ⟨i, h3, h4⟩ := h.ty x k h1
    exact ⟨i, h3, h4.trans h2⟩
  refine ⟨h.len.trans h'.len, hty, fun x i j hi hj hg => ?_⟩
  obtain ⟨k, h1, _, h3, h4, h5⟩ := h'.at hj hg
  obtain ⟨g1, g2, g3⟩ := h.info x i k hi h1 h3
  refine ⟨g1, fun h => g2 (h4 h), fun e he => ?_⟩
  rcases g3 e he with ⟨a, h6, h7⟩ | ⟨k', a1, a2, a3⟩
  · rcases h5 a h6 with ⟨a', h8, h9⟩ | h8
    · exact .inl ⟨a', h8, Spot.covers_trans h9 h7⟩
    · exact .inr (Spot.covers_x h7 ▸ h8)
  · have hlt : e.x < Θ.length := h'.len ▸ (List.getElem?_eq_some_iff.mp a1).1
    obtain ⟨j', hj'⟩ : ∃ j', Θ[e.x]? = some j' := ⟨_, List.getElem?_eq_getElem hlt⟩
    obtain ⟨k2, b1, b2⟩ := h'.ty _ _ hj'
    rw [a1] at b1; cases b1
    refine .inr ⟨j', hj', b2 ▸ a2, ?_⟩
    cases hgj : j'.good with
    | false => rfl
    | true => have := (h'.info _ _ _ a1 hj' hgj).1; simp_all

/-- The place that a pointer really is at is never forgotten. -/
theorem PtrOk.keep {Γ Δ : Env} {s : St} {e : Val} (h : Inv Γ s e) (hle : EnvLe Γ Δ) {b b' : List Spot}
    {p : Ptr} (hp : PtrOk s b p) (hb : BorOk Γ b) (hpl : p.ty.plain = true) (hk : Keeps Δ b b') :
    PtrOk s b' p := by
  obtain ⟨e, h1, h2, h3, h4⟩ := hp.mem
  have hne : ¬ Ended Δ e.x := by
    rintro ⟨j, g1, g2, _⟩
    obtain ⟨i, a1, a2⟩ := hle.ty _ _ g1
    obtain ⟨i', b1, b2⟩ := hb e h1
    rw [a1] at b1; cases b1
    have := h.root_plain hp hpl (h2 ▸ a1) b2
    rw [a2, g2] at this; cases this
  obtain ⟨a, c1, c2⟩ := (hk e h1).resolve_right hne
  exact ⟨⟨a, c1, (h3.cover c2).1.trans h2, (h3.cover c2).2, h4 ∘ Spot.covers_flat c2⟩, hp.lt, hp.target⟩

theorem Made.keep {Δ : Env} {b b' : List Spot} {a : Nat} {p q : Ptr} (h : Made b a p q)
    (hk : Keeps Δ b b') {i : Info} (ha : Δ[a]? = some i) (hi : i.good = true) : Made b' a p q := by
  obtain ⟨e, h1, h2, h3⟩ := h
  have hne : ¬ Ended Δ e.x := by
    rintro ⟨j, g1, _, g3⟩
    rw [h2, ha] at g1; cases g1; simp_all
  obtain ⟨a', c1, c2⟩ := (hk e h1).resolve_right hne
  exact ⟨a', c1, (h3.cover c2).1.trans h2, (h3.cover c2).2⟩

theorem Inv.weaken {Γ Δ : Env} {s : St} {e : Val} (h : Inv Γ s e) (hle : EnvLe Γ Δ)
    (hΔ : EnvOk Δ) : Inv Δ s e where
  len := h.len.trans hle.len
  env := hΔ
  cnt := h.cnt
  fresh := h.fresh
  live x j hx hj hm := by
    obtain ⟨i, h1, h2, h3, _, h5⟩ := hle.at hx hj
    have hv := h.live x i h1 h3 hm
    exact ⟨h2 ▸ hv.wt, fun p hp => (hv.ptrs p hp).keep h hle (h.env.bor h1 h3)
      (hasP_plain hv.wt (h.env.ty h1 h3) hp) h5⟩
  here x j hx hj := by
    obtain ⟨i, h1, _, _, h4, _⟩ := hle.at hx (good_of_ok hj)
    exact h.here x i h1 (h4 hj)
  excl a b ja jb ha hb hja hjb hab p q hp hpm hq hr := by
    obtain ⟨ia, a1, _, _, a4, a5⟩ := hle.at ha (good_of_ok hja)
    obtain ⟨ib, b1, _, b3, _, b5⟩ := hle.at hb hjb
    rcases h.excl a b ia ib a1 b1 (a4 hja) b3 hab p q hp hpm hq hr with h' | h' | h'
    · exact .inl (h'.keep b5 ha (good_of_ok hja))
    · exact .inr (.inl h')
    · exact .inr (.inr ⟨h'.1, h'.2.keep a5 hb hjb⟩)

theorem Held.weaken {Γ Δ : Env} {s : St} {i j : Info} {e e' : Val} (h : Held Γ s i e)
    (hinv : Inv Γ s e') (hle : EnvLe Γ Δ) (hty : j.ty = i.ty) (hk : Keeps Δ i.tgt j.tgt)
    (hb : BorOk Δ j.tgt) : Held Δ s j e where
  ty := hty ▸ h.ty
  bor := hb
  val := ⟨hty ▸ h.val.wt, fun p hp => (h.val.ptrs p hp).keep hinv hle h.bor
    (hasP_plain h.val.wt h.ty hp) hk⟩
  muts b jb h1 h2 p q hp hpm hq hr := by
    obtain ⟨ib, b1, _, b3, _, _⟩ := hle.at h1 h2
    exact (h.muts b ib b1 b3 p q hp hpm hq hr).imp id fun h' => ⟨h'.1, h'.2.keep hk h1 h2⟩
  any a ja h1 h2 p q hp hpm hq hr := by
    obtain ⟨ia, a1, _, _, a4, _⟩ := hle.at h1 (good_of_ok h2)
    exact (h.any a ia a1 (a4 h2) p q hp hpm hq hr).imp (fun h' => h'.keep hk h1 (good_of_ok h2)) id

/-! ## Making variables unusable -/

theorem map_dead_le (Γ : Env) (f : Info → Info) (hf : ∀ i, f i = i ∨ f i = i.dead) :
    EnvLe Γ (Γ.map f) := by
  refine ⟨by simp, fun x j hx => ?_, fun x i j hx hj hg => ?_⟩
  · simp only [List.getElem?_map, Option.map_eq_some_iff] at hx
    obtain ⟨i, hi, rfl⟩ := hx
    exact ⟨i, hi, by rcases hf i with h | h <;> rw [h]; rfl⟩
  · simp only [List.getElem?_map, hx, Option.map_some, Option.some.injEq] at hj
    subst hj
    rcases hf i with h | h
    · rw [h] at hg ⊢; exact ⟨hg, id, Keeps.refl⟩
    · rw [h] at hg; cases hg

theorem settle_iter (k : Nat) (Γ : Env) :
    let Δ := iter (fun Γ : Env => Γ.map fun i => if i.tgt.all fun e => goodAt Γ e.x then i else i.dead) k Γ
    EnvLe Γ Δ ∧ ∀ (x : Nat) (j : Info), Δ[x]? = some j → j.good = true → Γ[x]? = some j := by
  induction k generalizing Γ with
  | zero => exact ⟨EnvLe.refl _, fun _ _ h _ => h⟩
  | succ k ih =>
    simp only [iter]
    obtain ⟨h1, h2⟩ := ih (Γ.map fun i => if i.tgt.all fun e => goodAt Γ e.x then i else i.dead)
    refine ⟨(map_dead_le Γ _ fun i => by split <;> simp).trans h1, fun x j hx hj => ?_⟩
    have := h2 x j hx hj
    simp only [List.getElem?_map, Option.map_eq_some_iff] at this
    obtain ⟨i, hi, rfl⟩ := this
    split at hj
    · rename_i h; rw [ite_eq_left h]; exact hi
    · cases hj

theorem settle_le (Γ : Env) : EnvLe Γ (settle Γ) := (settle_iter _ Γ).1
theorem settle_get {Γ : Env} {x : Nat} {j : Info} (h : (settle Γ)[x]? = some j) (hj : j.good = true) :
    Γ[x]? = some j := (settle_iter _ Γ).2 x j h hj

theorem trim_le (Γ : Env) : EnvLe Γ (Γ.map (·.trim Γ)) := by
  have hend : ∀ {x : Nat}, Ended Γ x → Ended (Γ.map (·.trim Γ)) x := by
    rintro x ⟨i, h1, h2, h3⟩
    exact ⟨i.trim Γ, by simp [h1], h2, h3⟩
  refine ⟨by simp, fun x j hx => ?_, fun x i j hx hj hg => ?_⟩
  · simp only [List.getElem?_map, Option.map_eq_some_iff] at hx
    obtain ⟨i, hi, rfl⟩ := hx
    exact ⟨i, hi, rfl⟩
  · simp only [List.getElem?_map, hx, Option.map_some, Option.some.injEq] at hj
    subst hj
    exact ⟨hg, id, fun e he => (Keeps.trim Γ i e he).imp id hend⟩

theorem drop_le (Γ : Env) (g : Nat → Info → Bool) : EnvLe Γ (drop Γ g) := by
  refine EnvLe.trans ?_ ((trim_le _).trans (settle_le _))
  refine ⟨by simp, fun x j hx => ?_, fun x i j hx hj hg => ?_⟩
  · simp only [List.getElem?_mapIdx, Option.map_eq_some_iff] at hx
    obtain ⟨i, hi, rfl⟩ := hx
    exact ⟨i, hi, by split <;> rfl⟩
  · simp only [List.getElem?_mapIdx, hx, Option.map_some, Option.some.injEq] at hj
    subst hj
    split at hg
    · cases hg
    · rename_i h; rw [ite_eq_right h]; exact ⟨hg, id, Keeps.refl⟩

/-- What is still usable wasn't chosen. -/
theorem drop_get {Γ : Env} {g : Nat → Info → Bool} {x : Nat} {j : Info} (h : (drop Γ g)[x]? = some j)
    (hj : j.good = true) : ∃ i : Info, Γ[x]? = some i ∧ g x i = false ∧ i.ty = j.ty ∧
      ∀ e, e ∈ j.tgt → e ∈ i.tgt := by
  have := settle_get h hj
  simp only [List.getElem?_map, List.getElem?_mapIdx, Option.map_eq_some_iff] at this
  obtain ⟨_, ⟨i, hi, rfl⟩, rfl⟩ := this
  by_cases hg : g x i = true
  · rw [ite_eq_left hg] at hj; cases hj
  · rw [ite_eq_right hg]
    exact ⟨i, hi, by simpa using hg, rfl, fun e he => (List.mem_filter.mp he).1⟩

theorem hits_apart {e : Spot} {x : Nat} {f : Fields} (h : e.hits x f = false) (hx : e.x = x) :
    Apart e.f.path f.path := by
  simp only [Spot.hits, hx, beq_self_eq_true, Bool.true_and] at h
  exact apart_of_meets h

theorem kill_le (m : Bool) (Γ : Env) (x : Nat) (f : Fields) : EnvLe Γ (kill m Γ x f) := by
  cases m <;> exact drop_le _ _

/-- After a change to `x.f`, no usable pointer leads into it. -/
theorem killWrite_none {Γ : Env} {x b : Nat} {f : Fields} {ib : Info}
    (h : (killWrite Γ x f)[b]? = some ib) (hb : ib.good = true) :
    ∀ e, e ∈ ib.tgt → e.x = x → Apart e.f.path f.path := by
  obtain ⟨i, _, h2, _, h4⟩ := drop_get h hb
  intro e he hx
  exact hits_apart (by simpa using List.any_eq_false.mp h2 e (h4 e he)) hx

/-- After a read of `x.f`, no usable `&mut` leads into it. -/
theorem killRead_none {Γ : Env} {x b : Nat} {f : Fields} {ib : Info}
    (h : (killRead Γ x f)[b]? = some ib) (hb : ib.good = true) (hm : ib.ty.isMutRef = true) :
    ∀ e, e ∈ ib.tgt → e.x = x → Apart e.f.path f.path := by
  obtain ⟨i, _, h2, h3, h4⟩ := drop_get h hb
  intro e he hx
  rw [h3, hm, Bool.true_and] at h2
  exact hits_apart (by simpa using List.any_eq_false.mp h2 e (h4 e he)) hx

/-- After a change to all of `x`, no usable pointer leads into it. -/
theorem killWrite_whole {Γ : Env} {x b : Nat} {ib : Info} (h : (killWrite Γ x [])[b]? = some ib)
    (hb : ib.good = true) : ∀ e, e ∈ ib.tgt → e.x ≠ x := fun e he hx =>
  (killWrite_none h hb e he hx).2 List.nil_prefix

theorem norm_inv {Γ Δ Θ : Env} {s : St} {e : Val} (h : Inv Γ s e) (hle : EnvLe Γ Δ)
    {G : Env} (hn : norm G Δ = some Θ) : Inv Θ s e := by
  obtain ⟨rfl, he⟩ := norm_some hn
  exact h.weaken hle he

/-! ## Reading memory -/

theorem Inv.pathLive {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {x : Nat} {i : Info}
    (hx : Γ[x]? = some i) (p : List Step) :
    (s.vals x).pathLive s.mem p = true := by
  have hlt : x < s.n := h.len ▸ (List.getElem?_eq_some_iff.mp hx).1
  refine pathLive_of (fun c hc => ?_) p
  have h1 := h.cnt c
  have h2 := le_sumN (fun x => (s.vals x).cnt c) hlt
  split at h1
  · assumption
  · omega

theorem load_ok {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {x : Nat} {i : Info}
    (hx : Γ[x]? = some i) {l : Loc} (hl : l.root = x) {u : Val} {t : Ty}
    (hat : (s.vals x).at (s.slot x) l.path = some (u, l.stamp)) (hu : u.wt false t) :
    s.load l = some u := by
  have hlt : x < s.n := h.len ▸ (List.getElem?_eq_some_iff.mp hx).1
  subst hl
  unfold St.load
  have hum := wt_not_moved hu
  rw [ite_eq_left ⟨hlt, h.pathLive hx _⟩, hat]
  cases u <;> simp_all

end Kraken
