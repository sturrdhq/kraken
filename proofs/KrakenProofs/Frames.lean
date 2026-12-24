import KrakenProofs.Steps
/-!
# Inside a function

The checker looks at a function once, without knowing who calls it. While the function runs, its
variables sit on top of the caller's. This file connects the two: `conc` turns what the checker
knows about the function's variables into facts about the whole program at that moment.
-/

namespace Kraken

/-- A running function: the caller's variables, the ghosts in its signature, and the places that each
ghost stands for in this call. -/
structure Ctx where
  O : Env
  G : Env
  γ : Nat → List Spot

abbrev Ctx.m (C : Ctx) : Nat := C.G.length
/-- Where the function's own variables start. -/
abbrev Ctx.b (C : Ctx) : Nat := C.O.length

def Ctx.spots (C : Ctx) (l : List Spot) : List Spot := viaL C.γ C.m C.b l
def Ctx.info (C : Ctx) (i : Info) : Info := i.via C.γ C.m C.b
/-- What is known about every variable, the caller's included. -/
def Ctx.conc (C : Ctx) (A : Env) : Env := C.O ++ (A.drop C.m).map C.info

structure Ctx.Ok (C : Ctx) : Prop where
  env : EnvOk C.O
  ghost : ∀ {g : Nat} {i : Info}, C.G[g]? = some i → i.ty.isMutRef = false
  good : ∀ {g : Nat} {y : Spot}, g < C.m → y ∈ C.γ g → ∃ j : Info, C.O[y.x]? = some j ∧ j.good = true
  /-- The signature mentions everything that is stored behind a ghost. -/
  read : ∀ {g : Nat} {i j : Info} {y : Spot}, C.G[g]? = some i → y ∈ C.γ g → y.flat = false →
    C.O[y.x]? = some j → j.ty.isMutRef = false → Cov j.tgt (C.spots i.tgt)
  /-- What the function may store behind a ghost is already counted as stored there. -/
  write : ∀ {g : Nat} {i j : Info} {y : Spot}, C.G[g]? = some i → i.ok = true → y ∈ C.γ g →
    y.flat = false → C.O[y.x]? = some j → j.ty.isMutRef = false → Cov (C.spots i.tgt) j.tgt

/-- The ghosts of `A` are the ones in the signature. -/
def Ctx.Fix (C : Ctx) (A : Env) : Prop := A.take C.m = C.G

/-! ## Looking things up -/

theorem Ctx.Fix.len {C : Ctx} {A : Env} (h : C.Fix A) : C.m ≤ A.length := by
  have := congrArg List.length h
  simp only [List.length_take] at this
  show C.G.length ≤ _
  omega

theorem Ctx.Fix.get {C : Ctx} {A : Env} (h : C.Fix A) {g : Nat} (hg : g < C.m) : A[g]? = C.G[g]? := by
  rw [← h, List.getElem?_take, ite_eq_left hg]

theorem norm_fix {G Γ Δ : Env} (h : norm G Γ = some Δ) : Δ = Γ ∧ EnvOk Γ ∧ Γ.take G.length = G := by
  unfold norm at h
  split at h
  · rename_i he
    simp only [Bool.and_eq_true, decide_eq_true_eq] at he
    exact ⟨(Option.some.inj h).symm, envOk_iff he.1, he.2⟩
  · cases h

@[simp] theorem info_ty (C : Ctx) (i : Info) : (C.info i).ty = i.ty := rfl
@[simp] theorem info_ok (C : Ctx) (i : Info) : (C.info i).ok = i.ok := rfl
@[simp] theorem info_out (C : Ctx) (i : Info) : (C.info i).out = i.out := rfl
@[simp] theorem info_good (C : Ctx) (i : Info) : (C.info i).good = i.good := rfl
@[simp] theorem info_tgt (C : Ctx) (i : Info) : (C.info i).tgt = C.spots i.tgt := rfl

theorem conc_old {C : Ctx} {A : Env} {x : Nat} (h : x < C.b) : (C.conc A)[x]? = C.O[x]? := by
  simp only [Ctx.conc]; exact List.getElem?_append_left h

theorem conc_new {C : Ctx} {A : Env} (v : Nat) : (C.conc A)[C.b + v]? = (A[C.m + v]?).map C.info := by
  simp only [Ctx.conc]
  rw [List.getElem?_append_right (Nat.le_add_right _ _)]
  simp

theorem conc_len {C : Ctx} {A : Env} :
    (C.conc A).length = C.b + (A.length - C.m) := by simp [Ctx.conc]

/-- Every variable is the caller's or the function's. -/
theorem conc_cases {C : Ctx} {A : Env} {x : Nat} {i : Info} (h : (C.conc A)[x]? = some i) :
    (x < C.b ∧ C.O[x]? = some i) ∨ ∃ v j, x = C.b + v ∧ A[C.m + v]? = some j ∧ i = C.info j := by
  by_cases hx : x < C.b
  · exact .inl ⟨hx, by rwa [conc_old hx] at h⟩
  · obtain ⟨v, rfl⟩ : ∃ v, x = C.b + v := ⟨x - C.b, by omega⟩
    rw [conc_new, Option.map_eq_some_iff] at h
    obtain ⟨j, h1, h2⟩ := h
    exact .inr ⟨v, j, rfl, h1, h2.symm⟩

theorem spots_mem {C : Ctx} {l : List Spot} {e : Spot} : e ∈ C.spots l ↔
    ∃ a, a ∈ l ∧ ((a.x < C.m ∧ ∃ y, y ∈ C.γ a.x ∧ e = y.sub a.f a.deep a.flat) ∨
      ∃ v, a.x = C.m + v ∧ e = ⟨C.b + v, a.f, a.deep, a.flat⟩) := by
  simp only [Ctx.spots, viaL, List.mem_flatMap]
  refine exists_congr fun a => and_congr_right fun _ => ?_
  unfold Spot.via
  split
  · rename_i h
    simp only [List.mem_map]
    constructor
    · rintro ⟨y, h1, h2⟩; exact .inl ⟨h, y, h1, h2.symm⟩
    · rintro (⟨_, y, h1, h2⟩ | ⟨v, h1, _⟩)
      · exact ⟨y, h1, h2.symm⟩
      · omega
  · rename_i h
    simp only [List.mem_singleton]
    constructor
    · intro h1; exact .inr ⟨a.x - C.m, by omega, h1⟩
    · rintro (⟨h1, _⟩ | ⟨v, h1, h2⟩)
      · exact absurd h1 h
      · rw [h2, h1]; simp

/-! ## What holds in the function also holds in the whole program -/

theorem sub_covers {y a e : Spot} (h : a.covers e = true) :
    (y.sub a.f a.deep a.flat).covers (y.sub e.f e.deep e.flat) = true := by
  obtain ⟨_, h2, h3⟩ := covers_iff.mp h
  refine covers_iff.mpr ⟨rfl, ?_, ?_⟩
  · simp only [Spot.sub, Bool.or_eq_true]; exact Or.imp id h2
  · cases hd : y.deep with
    | true => exact .inl (by simp [Spot.sub, hd])
    | false =>
      simp only [Spot.sub, hd, Bool.false_eq_true, ite_false, Bool.false_or]
      rcases h3 with ⟨h3, h4⟩ | ⟨h3, h4⟩
      · exact .inl ⟨by rw [h3], h4⟩
      · exact .inr ⟨h3, (List.prefix_append_right_inj _).mpr h4⟩

theorem frame_covers {a e : Spot} (h : a.covers e = true) (k : Nat) :
    (⟨k, a.f, a.deep, a.flat⟩ : Spot).covers ⟨k, e.f, e.deep, e.flat⟩ = true :=
  covers_iff.mpr ⟨rfl, (covers_iff.mp h).2⟩

theorem conc_ended {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {e : Spot} (h : Ended A e.x) :
    ∃ v, e.x = C.m + v ∧ Ended (C.conc A) (C.b + v) := by
  obtain ⟨i, h1, h2, h3⟩ := h
  by_cases hx : e.x < C.m
  · rw [hA.get hx] at h1
    rw [hC.ghost h1] at h2; cases h2
  · refine ⟨e.x - C.m, by omega, C.info i, ?_, h2, h3⟩
    rw [conc_new, show C.m + (e.x - C.m) = e.x by omega, h1]; rfl

theorem conc_keeps {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {l l' : List Spot} (h : Keeps A l l') :
    Keeps (C.conc A) (C.spots l) (C.spots l') := by
  intro e he
  obtain ⟨a, h1, h2⟩ := spots_mem.mp he
  rcases h a h1 with ⟨a', h3, h4⟩ | h3
  · have hx := Spot.covers_x h4
    left
    rcases h2 with ⟨h5, y, h6, rfl⟩ | ⟨v, h5, rfl⟩
    · exact ⟨_, spots_mem.mpr ⟨a', h3, .inl ⟨hx ▸ h5, y, hx ▸ h6, rfl⟩⟩, sub_covers h4⟩
    · exact ⟨_, spots_mem.mpr ⟨a', h3, .inr ⟨v, hx.trans h5, rfl⟩⟩, frame_covers h4 _⟩
  · obtain ⟨v, h4, h5⟩ := conc_ended hC hA h3
    rcases h2 with ⟨h6, _⟩ | ⟨v', h6, rfl⟩
    · omega
    · obtain rfl : v = v' := by omega
      exact .inr h5

theorem conc_cov {C : Ctx} {l l' : List Spot} (h : Cov l l') : Cov (C.spots l) (C.spots l') := by
  intro e he
  obtain ⟨a, h1, h2⟩ := spots_mem.mp he
  obtain ⟨a', h3, h4⟩ := h a h1
  have hx := Spot.covers_x h4
  rcases h2 with ⟨h5, y, h6, rfl⟩ | ⟨v, h5, rfl⟩
  · exact ⟨_, spots_mem.mpr ⟨a', h3, .inl ⟨hx ▸ h5, y, hx ▸ h6, rfl⟩⟩, sub_covers h4⟩
  · exact ⟨_, spots_mem.mpr ⟨a', h3, .inr ⟨v, hx.trans h5, rfl⟩⟩, frame_covers h4 _⟩

theorem conc_le {C : Ctx} (hC : C.Ok) {A B : Env} (hB : C.Fix B) (h : EnvLe A B) :
    EnvLe (C.conc A) (C.conc B) := by
  refine ⟨by rw [conc_len, conc_len, h.len], fun x j hx => ?_, fun x i j hi hj hg => ?_⟩
  · rcases conc_cases hx with ⟨h1, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
    · exact ⟨j, by rw [conc_old h1]; exact h2, rfl⟩
    · obtain ⟨i, h3, h4⟩ := h.ty _ _ h2
      exact ⟨C.info i, by rw [conc_new, h3]; rfl, h4⟩
  · rcases conc_cases hj with ⟨h1, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
    · rw [conc_old h1, h2] at hi; cases hi
      exact ⟨hg, id, Keeps.refl⟩
    · rw [conc_new, Option.map_eq_some_iff] at hi
      obtain ⟨i', h3, rfl⟩ := hi
      obtain ⟨g1, g2, g3⟩ := h.info _ _ _ h3 h2 hg
      exact ⟨g1, g2, conc_keeps hC hB g3⟩

/-- A fact about the places in the function's own variables carries over. -/
theorem spots_frame {C : Ctx} (hC : C.Ok) {l : List Spot} {v : Nat} {P : Spot → Prop}
    (h : ∀ e, e ∈ l → e.x = C.m + v → P ⟨C.b + v, e.f, e.deep, e.flat⟩) : ∀ e, e ∈ C.spots l → e.x = C.b + v → P e := by
  intro e he hx
  obtain ⟨a, h1, ⟨h2, y, h3, rfl⟩ | ⟨v', h2, rfl⟩⟩ := spots_mem.mp he
  · obtain ⟨j, h4, _⟩ := hC.good h2 h3
    have : y.x < C.b := lookup_lt h4
    rw [sub_x] at hx; omega
  · simp only at hx
    obtain rfl : v' = v := by omega
    exact h a h1 h2

theorem spots_ne {C : Ctx} (hC : C.Ok) {l : List Spot} {v : Nat} (h : ∀ e, e ∈ l → e.x ≠ C.m + v) :
    ∀ e, e ∈ C.spots l → e.x ≠ C.b + v := fun e he hx =>
  spots_frame hC (P := fun _ => False) (fun e he hx => h e he hx) e he hx

/-- The caller's variables never point into the function. -/
theorem old_ne {C : Ctx} (hC : C.Ok) {x : Nat} {i : Info} (h : C.O[x]? = some i) (hg : i.good = true)
    (v : Nat) : ∀ e, e ∈ i.tgt → e.x ≠ C.b + v := fun e he hx => by
  obtain ⟨_, h1, _⟩ := hC.env.bor h hg e he
  have : e.x < C.b := lookup_lt h1
  omega

theorem conc_bor {C : Ctx} (hC : C.Ok) {A : Env} {l : List Spot} (h : BorOk A l) :
    BorOk (C.conc A) (C.spots l) := by
  intro e he
  obtain ⟨a, h1, ⟨h2, y, h3, rfl⟩ | ⟨v, h2, rfl⟩⟩ := spots_mem.mp he
  · obtain ⟨j, h4, h5⟩ := hC.good h2 h3
    exact ⟨j, by rw [sub_x, conc_old (lookup_lt h4)]; exact h4, h5⟩
  · obtain ⟨j, h4, h5⟩ := h a h1
    exact ⟨C.info j, by rw [conc_new, ← h2, h4]; rfl, h5⟩

theorem conc_ok {C : Ctx} (hC : C.Ok) {A : Env} (h : EnvOk A) : EnvOk (C.conc A) := by
  refine ⟨fun hx hg => ?_, fun hx hg => ?_, fun hx hg => ?_⟩
  · rcases conc_cases hx with ⟨_, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
    · exact hC.env.ty h2 hg
    · exact h.ty (i := k) h2 hg
  · rcases conc_cases hx with ⟨_, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
    · intro e he
      obtain ⟨j, h3, h4⟩ := hC.env.bor h2 hg e he
      exact ⟨j, by rw [conc_old (lookup_lt h3)]; exact h3, h4⟩
    · exact conc_bor hC (h.bor (i := k) h2 hg)
  · rcases conc_cases hx with ⟨_, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
    · exact hC.env.self h2 hg
    · exact spots_ne hC (h.self (i := k) h2 hg)

theorem conc_append {C : Ctx} {A : Env} (h : C.m ≤ A.length) (l : Env) :
    C.conc (A ++ l) = C.conc A ++ l.map C.info := by
  simp only [Ctx.conc, List.drop_append_of_le_length h, List.map_append, List.append_assoc]

theorem conc_set {C : Ctx} (A : Env) (v : Nat) (i : Info) :
    C.conc (A.set (C.m + v) i) = (C.conc A).set (C.b + v) (C.info i) := by
  simp only [Ctx.conc]
  rw [List.set_append_right _ _ (Nat.le_add_right _ _), Nat.add_sub_cancel_left, ← List.map_set,
    List.drop_set, ite_eq_right (by omega), Nat.add_sub_cancel_left]

theorem conc_take {C : Ctx} (A : Env) (k : Nat) : C.conc (A.take (C.m + k)) = (C.conc A).take (C.b + k) := by
  simp only [Ctx.conc]
  rw [List.take_append, List.take_of_length_le (Nat.le_add_right _ _), Nat.add_sub_cancel_left,
    ← List.map_take, List.drop_take, Nat.add_sub_cancel_left]

theorem fix_append {C : Ctx} {A : Env} (h : C.Fix A) (l : Env) : C.Fix (A ++ l) := by
  unfold Ctx.Fix; rw [List.take_append_of_le_length h.len]; exact h

theorem fix_set {C : Ctx} {A : Env} (h : C.Fix A) (v : Nat) (i : Info) : C.Fix (A.set (C.m + v) i) := by
  unfold Ctx.Fix; rw [List.take_set_of_le (Nat.le_add_right _ _)]; exact h

/-! ## Places -/

theorem sub_sub (y : Spot) (f g : Fields) (a b p q : Bool) :
    (y.sub f a p).sub g b q = y.sub (if a then f else f ++ g) (a || b) (p || q) := by
  unfold Spot.sub
  cases h : y.deep <;> cases a <;> simp [Bool.or_assoc]

theorem spots_append (C : Ctx) (a b : List Spot) : C.spots (a ++ b) = C.spots a ++ C.spots b := by
  simp [Ctx.spots, viaL]

theorem via_sub (γ : Nat → List Spot) (m n : Nat) (e : Spot) (f : Fields) (it fl : Bool) :
    (e.sub f it fl).via γ m n = (e.via γ m n).map (·.sub f it fl) := by
  unfold Spot.via
  rw [sub_x]
  split
  · simp only [List.map_map]
    exact List.map_congr_left fun y _ => by simp only [Function.comp, sub_sub]; rfl
  · rfl

theorem spots_sub (C : Ctx) (l : List Spot) (f : Fields) (it fl : Bool) :
    C.spots (l.map (·.sub f it fl)) = (C.spots l).map (·.sub f it fl) := by
  simp only [Ctx.spots, viaL, List.flatMap_map, List.map_flatMap]
  exact congrArg (List.flatMap · l) (funext fun e => via_sub _ _ _ e f it fl)

theorem spots_var (C : Ctx) (v : Nat) (f : Fields) (it fl : Bool) :
    C.spots [⟨C.m + v, f, it, fl⟩] = [⟨C.b + v, f, it, fl⟩] := by
  have h : ¬ C.m + v < C.m := by omega
  simp only [Ctx.spots, viaL, Spot.via, List.flatMap_cons, List.flatMap_nil, h, ite_false, List.append_nil,
    Nat.add_sub_cancel_left]

theorem spots_tgts (C : Ctx) (pl : Place) (i : Info) (f : Fields) (it fl : Bool) :
    C.spots ((pl.shift C.m).tgts i f it fl) = (pl.shift C.b).tgts (C.info i) f it fl := by
  cases pl with
  | var x => exact spots_var C x f it fl
  | deref r =>
    have h : ∀ b : Bool, C.spots (if b then [⟨C.m + r, f, it, fl⟩] else []) =
        if b then [⟨C.b + r, f, it, fl⟩] else [] := by
      intro b; cases b
      · rfl
      · exact spots_var C r f it fl
    simp only [Place.shift, Place.tgts, spots_append, spots_sub, h]
    rfl

theorem spots_tgtFor (C : Ctx) (t : Ty) (l : List Spot) : C.spots (tgtFor t l) = tgtFor t (C.spots l) := by
  unfold tgtFor; split <;> rfl

theorem shift_base (pl : Place) (k : Nat) : (pl.shift k).base = k + pl.base := by cases pl <;> rfl

/-- Everything stored at a place is something that the checker expects there. -/
theorem conc_content {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {pl : Place} {i ix : Info} {x : Nat}
    (hb : A[(pl.shift C.m).base]? = some i) (hx : (C.conc A)[x]? = some ix)
    (hr : x ∈ (pl.shift C.b).roots (C.info i)) (hm : ix.ty.isMutRef = false ∨ pl.shift C.b = .var x) :
    Cov ix.tgt (C.spots ((pl.shift C.m).content A i)) := by
  cases pl with
  | var v =>
    simp only [Place.shift, Place.roots, List.mem_singleton] at hr; subst hr
    simp only [Place.shift, Place.base] at hb
    rw [conc_new, hb] at hx; cases hx
    exact .of_sub fun _ h => h
  | deref r =>
    simp only [Place.shift, Place.roots, List.mem_map, List.mem_filter, Bool.not_eq_true', info_tgt] at hr
    obtain ⟨e, ⟨h1, h0⟩, rfl⟩ := hr
    have hm' : ix.ty.isMutRef = false := hm.resolve_right (by simp [Place.shift])
    have key : ∀ {a : Spot} {j : Info}, a ∈ i.tgt → a.flat = false → A[a.x]? = some j → j.ty.isMutRef = false →
        Cov (C.spots j.tgt) (C.spots ((Place.shift C.m (.deref r)).content A i)) := fun {a j} g1 g0 g2 g3 =>
      conc_cov (.of_sub fun y hy => List.mem_flatMap.mpr ⟨a, g1, by rw [g0, g2]; simp only [g3]; exact hy⟩)
    obtain ⟨a, h2, ⟨h3, y, h4, rfl⟩ | ⟨v, h3, rfl⟩⟩ := spots_mem.mp h1
    · simp only [sub_flat, Bool.or_eq_false_iff] at h0
      obtain ⟨j, h5, _⟩ := hC.good h3 h4
      rw [sub_x, conc_old (lookup_lt h5)] at hx
      obtain ⟨k, h6⟩ : ∃ k, C.G[a.x]? = some k := ⟨_, List.getElem?_eq_getElem h3⟩
      exact (hC.read h6 h4 h0.1 hx hm').trans (key h2 h0.2 ((hA.get h3).trans h6) (hC.ghost h6))
    · rw [conc_new, Option.map_eq_some_iff] at hx
      obtain ⟨j, h4, rfl⟩ := hx
      exact key h2 h0 (h3 ▸ h4) hm'

/-! ## A function called by a function -/

/-- Looking through two calls is the same as looking through one. -/
theorem via_via (C : Ctx) (γ : Nat → List Spot) (m k : Nat) (e : Spot) :
    C.spots (e.via γ m (C.m + k)) = e.via (fun g => C.spots (γ g)) m (C.b + k) := by
  by_cases h : e.x < m
  · simp only [Spot.via, h, ite_true, spots_sub]
  · simp only [Spot.via, h, ite_false]
    rw [show C.m + k + (e.x - m) = C.m + (k + (e.x - m)) by omega, spots_var]
    simp [Nat.add_assoc]

theorem spots_viaL (C : Ctx) (γ : Nat → List Spot) (m k : Nat) (l : List Spot) :
    C.spots (viaL γ m (C.m + k) l) = viaL (fun g => C.spots (γ g)) m (C.b + k) l := by
  have h : ∀ e : Spot, C.spots (e.via γ m (C.m + k)) = e.via (fun g => C.spots (γ g)) m (C.b + k) := via_via C γ m k
  simp only [Ctx.spots, viaL, List.flatMap_assoc] at h ⊢
  exact congrArg (List.flatMap · l) (funext fun e => h e)

end Kraken
