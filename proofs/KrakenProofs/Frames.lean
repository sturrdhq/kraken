import KrakenProofs.Steps
/-!
# Inside a function

The checker looks at a function once, without knowing who calls it. While the function runs, its
variables sit on top of the caller's. This file connects the two: `conc` turns what the checker
knows about the function's variables into facts about the whole program at that moment.
-/

namespace Kraken

variable [Defs]

/-- A running function: the caller's variables, the ghosts in its signature, and the places that each
ghost stands for in this call. -/
structure Ctx where
  O : Env
  G : Env
  γ : Nat → List Spot

abbrev Ctx.m (C : Ctx) : Nat := C.G.length
/-- Where the function's own variables start. -/
abbrev Ctx.b (C : Ctx) : Nat := C.O.length

def Ctx.spots (C : Ctx) (l : List Spot) : List Spot := instL C.γ C.m C.b l
def Ctx.info (C : Ctx) (i : Info) : Info := i.inst C.γ C.m C.b
/-- What is known about every variable, the caller's included. -/
def Ctx.conc (C : Ctx) (A : Env) : Env := C.O ++ (A.drop C.m).map C.info

/-- The path `ρ` in the value at `e` is the path `π` in the variable. If `e` is deep, `π` is only known to
be somewhere inside. -/
def Spot.In (e : Spot) (ρ π : List Step) : Prop := if e.deep then e.f <+: π else π = e.f ++ ρ

structure Ctx.Ok (C : Ctx) : Prop where
  env : EnvOk 0 C.O
  ghost : ∀ {g : Nat} {i : Info}, C.G[g]? = some i → i.good = true ∧ i.lent = []
  good : ∀ {g : Nat} {y : Spot}, g < C.m → y ∈ C.γ g → goodAt C.O y.x = true
  holds : ∀ {g : Nat} {i j : Info} {y : Spot}, C.G[g]? = some i → y ∈ C.γ g → y.flat = false → y.thru = false →
    C.O[y.x]? = some j → i.ty.noRef = false → y.holds j.ty i.ty = true
  /-- The signature mentions everything that is stored behind a ghost. -/
  read : ∀ {g : Nat} {i j : Info} {y : Spot}, C.G[g]? = some i → y ∈ C.γ g → y.flat = false → y.thru = false →
    C.O[y.x]? = some j → ∀ {ρ π thr x P nr m}, i.ty.refAt ρ → y.In ρ π → j.ty.refAt π →
      (m = true → i.ty.plain = false) → Ent j.tgt thr x P π nr m → Ent (C.spots i.tgt) thr x P ρ nr m
  /-- What the function may store behind a ghost is already counted as stored there. -/
  write : ∀ {g : Nat} {i j : Info} {y : Spot}, C.G[g]? = some i → i.ok = true → y ∈ C.γ g → y.flat = false →
    y.thru = false → C.O[y.x]? = some j → Cov ((C.spots i.tgt).map y.into) j.tgt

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

@[simp] theorem info_ty (C : Ctx) (i : Info) : (C.info i).ty = i.ty := rfl
@[simp] theorem info_ok (C : Ctx) (i : Info) : (C.info i).ok = i.ok := rfl
@[simp] theorem info_out (C : Ctx) (i : Info) : (C.info i).out = i.out := rfl
@[simp] theorem info_lent (C : Ctx) (i : Info) : (C.info i).lent = i.lent := rfl
@[simp] theorem info_gone (C : Ctx) (i : Info) : (C.info i).gone = i.gone := rfl
@[simp] theorem info_quiet (C : Ctx) (i : Info) : (C.info i).quiet = i.quiet := rfl
@[simp] theorem info_good (C : Ctx) (i : Info) : (C.info i).good = i.good := rfl
@[simp] theorem info_tgt (C : Ctx) (i : Info) : (C.info i).tgt = C.spots i.tgt := rfl

theorem conc_old {C : Ctx} {A : Env} {x : Nat} (h : x < C.b) : (C.conc A)[x]? = C.O[x]? := by
  simp only [Ctx.conc]; exact List.getElem?_append_left h

theorem conc_new {C : Ctx} {A : Env} (v : Nat) : (C.conc A)[C.b + v]? = (A[C.m + v]?).map C.info := by
  simp only [Ctx.conc]
  rw [List.getElem?_append_right (Nat.le_add_right _ _)]
  simp

theorem conc_len {C : Ctx} {A : Env} : (C.conc A).length = C.b + (A.length - C.m) := by simp [Ctx.conc]

/-- Every variable is the caller's or the function's. -/
theorem conc_cases {C : Ctx} {A : Env} {x : Nat} {i : Info} (h : (C.conc A)[x]? = some i) :
    (x < C.b ∧ C.O[x]? = some i) ∨ ∃ v j, x = C.b + v ∧ A[C.m + v]? = some j ∧ i = C.info j := by
  by_cases hx : x < C.b
  · exact .inl ⟨hx, by rwa [conc_old hx] at h⟩
  · obtain ⟨v, rfl⟩ : ∃ v, x = C.b + v := ⟨x - C.b, by omega⟩
    rw [conc_new, Option.map_eq_some_iff] at h
    obtain ⟨j, h1, h2⟩ := h
    exact .inr ⟨v, j, rfl, h1, h2.symm⟩

theorem conc_goodAt {C : Ctx} {A : Env} (v : Nat) : goodAt (C.conc A) (C.b + v) = goodAt A (C.m + v) := by
  unfold goodAt; rw [conc_new]; cases A[C.m + v]? <;> rfl

/-- What `e` says, seen from a place `y` that a ghost stands for. -/
def Spot.over (y e : Spot) : Spot :=
  { y.sub e.f with
    deep := y.deep || e.deep, flat := y.flat || e.flat, mutable := e.mutable, thru := y.thru || e.thru, src := e.src }

theorem spots_mem {C : Ctx} {l : List Spot} {e : Spot} : e ∈ C.spots l ↔
    ∃ a, a ∈ l ∧ ((a.x < C.m ∧ ∃ y, y ∈ C.γ a.x ∧ e = y.over a) ∨
      ∃ v, a.x = C.m + v ∧ e = { a with x := C.b + v }) := by
  simp only [Ctx.spots, instL, List.mem_flatMap]
  refine exists_congr fun a => and_congr_right fun _ => ?_
  unfold Spot.inst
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

theorem over_covers {y a e : Spot} (h : a.covers e = true) : (y.over a).covers (y.over e) = true := by
  obtain ⟨_, h2, h3, h4, h5, h6⟩ := covers_iff.mp h
  refine covers_iff.mpr ⟨rfl, by simp [Spot.over, h2], ?_, h4, h5, ?_⟩
  · simp only [Spot.over, Bool.or_eq_true]; exact Or.imp id h3
  · cases hd : y.deep with
    | true => exact .inl (by simp [Spot.over, Spot.sub, hd])
    | false =>
      simp only [Spot.over, Spot.sub, hd, Bool.false_eq_true, ite_false, Bool.false_or]
      rcases h6 with ⟨h6, h7⟩ | ⟨h6, h7⟩
      · exact .inl ⟨by rw [h6], h7⟩
      · exact .inr ⟨h6, (List.prefix_append_right_inj _).mpr h7⟩

theorem frame_covers {a e : Spot} (h : a.covers e = true) (k : Nat) :
    ({ a with x := k } : Spot).covers { e with x := k } = true :=
  covers_iff.mpr ⟨rfl, (covers_iff.mp h).2⟩

theorem conc_cov {C : Ctx} {l l' : List Spot} (h : Cov l l') : Cov (C.spots l) (C.spots l') := by
  intro e he
  obtain ⟨a, h1, h2⟩ := spots_mem.mp he
  obtain ⟨a', h3, h4⟩ := h a h1
  have hx := Spot.covers_x h4
  rcases h2 with ⟨h5, y, h6, rfl⟩ | ⟨v, h5, rfl⟩
  · exact ⟨_, spots_mem.mpr ⟨a', h3, .inl ⟨hx ▸ h5, y, hx ▸ h6, rfl⟩⟩, over_covers h4⟩
  · exact ⟨_, spots_mem.mpr ⟨a', h3, .inr ⟨v, hx.trans h5, rfl⟩⟩, frame_covers h4 _⟩

theorem conc_goneAt {C : Ctx} {A : Env} (v : Nat) : goneAt (C.conc A) (C.b + v) = goneAt A (C.m + v) := by
  unfold goneAt; rw [conc_new]; cases A[C.m + v]? <;> rfl

theorem conc_keeps {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {A0 : Env} {l l' : List Spot}
    (h : Keeps C.m A0 A l l') : Keeps 0 (C.conc A0) (C.conc A) (C.spots l) (C.spots l') := by
  intro e he
  obtain ⟨a, h1, h2⟩ := spots_mem.mp he
  rcases h a h1 with h3 | ⟨h3, h4⟩
  · have : Cov [a] l' := fun e' he' => by rw [List.mem_singleton.mp he']; exact h3
    exact .inl (conc_cov this e (spots_mem.mpr ⟨a, List.mem_singleton.mpr rfl, h2⟩))
  · -- Nothing about the ghosts is ever forgotten, so `a` is one of the function's own variables.
    rcases h2 with ⟨h5, _⟩ | ⟨v, h5, rfl⟩
    · obtain ⟨i, h6⟩ : ∃ i, C.G[a.x]? = some i := ⟨_, List.getElem?_eq_getElem h5⟩
      have h7 := (hA.get h5).trans h6
      obtain ⟨h8, h9⟩ := hC.ghost h6
      rcases h4 with h4 | ⟨h4, _⟩ | ⟨i', g1, l, g2, _⟩
      · rw [goodAt_of h7 h8] at h4; cases h4
      · exact absurd h5 (Nat.not_lt.mpr h4)
      · rw [h7] at g1; cases g1; rw [h9] at g2; cases g2
    · refine .inr ⟨h3, ?_⟩
      rw [h5] at h4
      refine h4.imp (fun h => (conc_goodAt v).trans h) (Or.imp (fun h => ⟨Nat.zero_le _, (conc_goneAt v).trans h.2⟩) fun ⟨i, g1, g2⟩ => ?_)
      exact ⟨C.info i, by rw [conc_new, g1]; rfl, g2⟩

theorem conc_le {C : Ctx} (hC : C.Ok) {A B : Env} (hB : C.Fix B) (h : EnvLe C.m A B) :
    EnvLe 0 (C.conc A) (C.conc B) := by
  refine ⟨by rw [conc_len, conc_len, h.len], fun {x j} hx => ?_, fun {x j} hx hg => ?_⟩
  case refine_2 =>
    rcases conc_cases hx with ⟨h1, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
    · exact ⟨j, by rw [conc_old h1]; exact h2, hg⟩
    · obtain ⟨i, h3, h4⟩ := h.gone h2 hg
      exact ⟨C.info i, by rw [conc_new, h3]; rfl, h4⟩
  rcases conc_cases hx with ⟨h1, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
  · exact ⟨j, by rw [conc_old h1]; exact h2, .inl rfl, fun _ h => h, fun hg => .inr ⟨hg, id, Keeps.refl⟩⟩
  · obtain ⟨i, h3, h4, h6, h5⟩ := h.get h2
    refine ⟨C.info i, by rw [conc_new, h3]; rfl, h4, h6, fun hg => (h5 hg).imp (fun g => ⟨Nat.zero_le _, g.2⟩) fun g => ?_⟩
    exact ⟨g.1, g.2.1, conc_keeps hC hB g.2.2⟩

theorem conc_bor {C : Ctx} (hC : C.Ok) {A : Env} {l : List Spot} (h : ∀ e, e ∈ l → goodAt A e.x = true) :
    ∀ e, e ∈ C.spots l → goodAt (C.conc A) e.x = true := by
  intro e he
  obtain ⟨a, h1, ⟨h2, y, h3, rfl⟩ | ⟨v, h2, rfl⟩⟩ := spots_mem.mp he
  · have h4 := hC.good h2 h3
    show goodAt (C.conc A) y.x = true
    rw [goodAt_congr (conc_old (goodAt_lt h4))]; exact h4
  · show goodAt (C.conc A) (C.b + v) = true
    rw [conc_goodAt, ← h2]; exact h a h1

theorem conc_ok {C : Ctx} (hC : C.Ok) {A : Env} (h : EnvOk C.m A) : EnvOk 0 (C.conc A) := by
  intro x i hx hg e he
  rcases conc_cases hx with ⟨_, h2⟩ | ⟨v, k, rfl, h2, rfl⟩
  · obtain ⟨h4, h5⟩ := hC.env h2 hg e he
    rw [goodAt_congr (conc_old (goodAt_lt h4))]; exact ⟨h4, h5⟩
  · refine ⟨conc_bor hC (fun e he => (h h2 hg e he).1) e he, fun _ hx => ?_⟩
    -- A place that a ghost stands for is in one of the caller's variables.
    obtain ⟨a, h1, ⟨h3, y, h4, rfl⟩ | ⟨v', h3, rfl⟩⟩ := spots_mem.mp he
    · have h5 : y.x < C.b := goodAt_lt (hC.good h3 h4)
      have h6 : y.x = C.b + v := hx
      omega
    · have h6 : C.b + v' = C.b + v := hx
      exact (h h2 hg a h1).2 (Nat.le_add_right _ _) (by omega)

/-- A fact about the places in the function's own variables carries over. -/
theorem spots_frame {C : Ctx} (hC : C.Ok) {l : List Spot} {v : Nat} {e : Spot} (he : e ∈ C.spots l)
    (hx : e.x = C.b + v) : ∃ a, a ∈ l ∧ a.x = C.m + v ∧ e = { a with x := C.b + v } := by
  obtain ⟨a, h1, ⟨h2, y, h3, rfl⟩ | ⟨v', h2, rfl⟩⟩ := spots_mem.mp he
  · have : y.x < C.b := goodAt_lt (hC.good h2 h3)
    have : y.x = C.b + v := hx
    omega
  · simp only at hx
    obtain rfl : v' = v := by omega
    exact ⟨a, h1, h2, rfl⟩

/-- The caller's variables never point into the function. -/
theorem old_ne {C : Ctx} (hC : C.Ok) {x : Nat} {i : Info} (h : C.O[x]? = some i) (hg : i.good = true)
    (v : Nat) : ∀ e, e ∈ i.tgt → e.x ≠ C.b + v := fun e he hx => by
  have : e.x < C.b := goodAt_lt (hC.env h hg e he).1
  omega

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

theorem spots_append (C : Ctx) (a b : List Spot) : C.spots (a ++ b) = C.spots a ++ C.spots b := by
  simp [Ctx.spots, instL]

/-- `f` changes a place in a way that doesn't depend on which variable it is in. -/
theorem spots_map (C : Ctx) (l : List Spot) (f : Spot → Spot) (h1 : ∀ y e : Spot, y.over (f e) = f (y.over e))
    (h2 : ∀ (e : Spot) (k : Nat), { f e with x := k } = f { e with x := k }) (h3 : ∀ e : Spot, (f e).x = e.x) :
    C.spots (l.map f) = (C.spots l).map f := by
  simp only [Ctx.spots, instL, List.flatMap_map, List.map_flatMap]
  refine congrArg (List.flatMap · l) (funext fun e => ?_)
  unfold Spot.inst
  rw [h3]
  split
  · simp only [List.map_map]; exact List.map_congr_left fun y _ => h1 y e
  · exact congrArg (fun a => [a]) (h2 _ _)

theorem spots_sub (C : Ctx) (l : List Spot) (f : List Step) :
    C.spots (l.map (·.sub f)) = (C.spots l).map (·.sub f) :=
  spots_map C l _ (fun y e => by unfold Spot.over Spot.sub; cases y.deep <;> cases e.deep <;> simp)
    (fun _ _ => rfl) fun _ => rfl

theorem spots_go (C : Ctx) (l : List Spot) : C.spots (l.map (·.go)) = (C.spots l).map (·.go) :=
  spots_map C l _ (fun y e => by unfold Spot.go Spot.over Spot.sub; cases y.deep <;> cases e.deep <;> simp)
    (fun _ _ => rfl) fun _ => rfl

theorem spots_inside (C : Ctx) (l : List Spot) : C.spots (l.map (·.inside)) = (C.spots l).map (·.inside) :=
  spots_map C l _ (fun y e => by unfold Spot.inside Spot.over Spot.sub; simp) (fun _ _ => rfl) fun _ => rfl

theorem spots_aim (C : Ctx) (l : List Spot) (m fl it : Bool) :
    C.spots (l.map (·.aim m fl it)) = (C.spots l).map (·.aim m fl it) :=
  spots_map C l _ (fun y e => by unfold Spot.aim Spot.over Spot.sub; simp [Bool.or_assoc])
    (fun _ _ => rfl) fun _ => rfl

theorem spots_src (C : Ctx) (l : List Spot) (g : List Step → List Step) :
    C.spots (l.map fun e => { e with src := g e.src }) = (C.spots l).map fun e => { e with src := g e.src } :=
  spots_map C l _ (fun _ _ => rfl) (fun _ _ => rfl) fun _ => rfl

theorem spots_under (C : Ctx) (f : List Step) (l : List Spot) :
    C.spots (under f l) = (C.spots l).map fun e => { e with src := f ++ e.src } := spots_src C l (f ++ ·)

theorem spots_into (C : Ctx) (l : List Spot) (a : Spot) :
    C.spots (l.map a.into) = (C.spots l).map a.into :=
  spots_map C l _ (fun _ _ => rfl) (fun _ _ => rfl) fun _ => rfl

theorem spots_var (C : Ctx) (v : Nat) : C.spots [.var (C.m + v)] = [.var (C.b + v)] := by
  have h : ¬ C.m + v < C.m := by omega
  simp only [Ctx.spots, instL, Spot.inst, List.flatMap_cons, List.flatMap_nil, Spot.var, h, ite_false,
    List.append_nil, Nat.add_sub_cancel_left]

/-! ## What is stored at a place -/

theorem part_at {t u : Ty} {f : List Step} (h : t.part f = some u) : t.at false f = some (u, false) := by
  induction f generalizing t with
  | nil => simp only [Ty.part, Option.some.injEq] at h; subst h; rfl
  | cons s f ih => cases t <;> cases s <;> simp only [Ty.part, Ty.at, reduceCtorEq] at h ⊢ <;> exact ih h

theorem part_bare {t u : Ty} {f : List Step} (h : t.part f = some u) : bare f = f := by
  induction f generalizing t with
  | nil => rfl
  | cons s f ih => cases t <;> cases s <;> simp only [Ty.part, reduceCtorEq] at h <;> simp [ih h]

theorem refAt_part {t u : Ty} {f ρ : List Step} (h : t.part f = some u) : t.refAt (f ++ ρ) ↔ u.refAt ρ := by
  induction f generalizing t with
  | nil => simp only [Ty.part, Option.some.injEq] at h; subst h; rfl
  | cons s f ih =>
    cases t <;> cases s <;> simp only [Ty.part, reduceCtorEq] at h <;> rw [← ih h] <;> simp [Ty.refAt]

theorem leaf_append {t u : Ty} {s r : List Step} (h : t.leaf s = some u) : t.leaf (s ++ r) = u.leaf r := by
  fun_induction Ty.leaf t s <;> simp_all [Ty.leaf]

theorem leaf_part {t u : Ty} {f s : List Step} (h : t.part f = some u) : t.leaf (f ++ s) = u.leaf s := by
  induction f generalizing t with
  | nil => simp only [Ty.part, Option.some.injEq] at h; subst h; rfl
  | cons a f ih => cases t <;> cases a <;> simp only [Ty.part, reduceCtorEq] at h <;> simpa [Ty.leaf] using ih h

theorem leaf_bare {t u : Ty} {s : List Step} (h : t.leaf s = some u) : bare s = s := by
  fun_induction Ty.leaf t s <;> simp_all

/-- Nothing is behind a pointer, so a path that ends at one can't go on. -/
theorem leaf_end {t u r : Ty} {s p : List Step} (h : t.leaf s = some u) (hu : u.isRef = true) (hs : s <+: p) (hp : t.leaf p = some r) :
    u = r := by
  obtain ⟨q, rfl⟩ := hs
  rw [leaf_append h] at hp
  cases u <;> simp only [Ty.isRef, Bool.false_eq_true] at hu
  cases q <;> simp only [Ty.leaf, Option.some.injEq, reduceCtorEq] at hp
  exact hp

theorem leaf_refAt {t u : Ty} {s : List Step} (h : t.leaf s = some u) (hu : u.isRef = true) : t.refAt s := by
  fun_induction Ty.leaf t s with
  | case1 t =>
    simp only [Option.some.injEq] at h; subst h
    cases t <;> simp only [Ty.isRef, Bool.false_eq_true] at hu
    rfl
  | case2 _ _ s ih => exact .inl ⟨s, rfl, ih h⟩
  | case3 _ _ s ih => exact .inr ⟨s, rfl, ih h⟩
  | case4 _ _ s ih => exact .inl ⟨s, rfl, ih h⟩
  | case5 _ _ s ih => exact .inr ⟨s, rfl, ih h⟩
  | case6 _ s ih => exact ⟨s, rfl, ih h⟩
  | case7 _ s ih => exact ⟨0, s, rfl, ih h⟩
  | case8 => cases h

/-- On the way to a pointer there is no other pointer, and the type at the end is the pointer's type. -/
theorem leaf_ptr {v : Val} {t u : Ty} {p s : List Step} {q : Ptr} (h : v.wt false t) (hp : v.get p = some (.ptr q))
    (hs : s <+: bare p) (hl : t.leaf s = some u) (hu : u.isRef = true) : u = .ref q.mutable q.ty := by
  have named : ∀ {t : Ty}, (∀ {v : Val} {p s : List Step}, v.wt false t → v.get p = some (.ptr q) → s <+: bare p →
      t.leaf s = some u → u = .ref q.mutable q.ty) → ∀ {v : Val} {p s : List Step}, v.wt false t.open →
      v.get p = some (.ptr q) → s <+: bare p → t.leaf s = some u → u = .ref q.mutable q.ty := by
    intro t ih v p s h hp hs hl
    cases t
    case name n =>
      cases s <;> simp only [Ty.leaf, Option.some.injEq, reduceCtorEq] at hl
      subst hl; cases hu
    all_goals exact ih h hp hs hl
  induction t generalizing v p s with
  | pair a b iha ihb =>
    cases v <;> simp only [Val.wt] at h
    rcases p with _ | ⟨x, p⟩
    · simp [Val.get] at hp
    cases s with
    | nil => simp only [Ty.leaf, Option.some.injEq] at hl; subst hl; cases hu
    | cons y s =>
      cases x <;> simp only [Val.get, reduceCtorEq] at hp <;> rw [bare_cons _ (by simp), List.cons_prefix_cons] at hs <;>
        obtain ⟨rfl, hs⟩ := hs
      · exact iha h.1 hp hs hl
      · exact ihb h.2 hp hs hl
  | sum a b iha ihb =>
    cases v <;> simp only [Val.wt] at h <;> rcases p with _ | ⟨x, p⟩ <;> try simp [Val.get] at hp
    all_goals
      cases s with
      | nil => simp only [Ty.leaf, Option.some.injEq] at hl; subst hl; cases hu
      | cons y s =>
        cases x <;> simp only [Val.get, reduceCtorEq] at hp
        rw [bare_cons _ (by simp), List.cons_prefix_cons] at hs
        obtain ⟨rfl, hs⟩ := hs
        first | exact iha h.2 hp hs hl | exact ihb h.2 hp hs hl
  | box t ih =>
    cases v <;> simp only [Val.wt] at h
    rcases p with _ | ⟨x, p⟩
    · simp [Val.get] at hp
    cases s with
    | nil => simp only [Ty.leaf, Option.some.injEq] at hl; subst hl; cases hu
    | cons y s =>
      cases x <;> simp only [Val.get, reduceCtorEq] at hp
      rw [bare_cons _ (by simp), List.cons_prefix_cons] at hs
      obtain ⟨rfl, hs⟩ := hs
      exact named ih h.2 hp hs hl
  | own t ih =>
    cases v <;> simp only [Val.wt] at h
    rcases p with _ | ⟨x, p⟩
    · simp [Val.get] at hp
    rcases s with _ | ⟨y, _ | ⟨z, s⟩⟩
    · simp only [Ty.leaf, Option.some.injEq] at hl; subst hl; cases hu
    · cases y <;> simp [Ty.leaf] at hl
    · cases x <;> simp only [Val.get, reduceCtorEq] at hp
      obtain ⟨i, r, a, rfl, h1, h2⟩ := ptr_item h.2 hp
      rw [bare_cons _ (by simp), bare_append, bare_itemPath, List.singleton_append, List.cons_prefix_cons, List.cons_prefix_cons] at hs
      obtain ⟨rfl, rfl, hs⟩ := hs
      exact named ih h1 h2 hs hl
  | ref m t =>
    cases v <;> simp only [Val.wt] at h
    cases s <;> simp only [Ty.leaf, Option.some.injEq, reduceCtorEq] at hl
    cases p <;> simp only [Val.get, Option.some.injEq, Val.ptr.injEq, reduceCtorEq] at hp
    subst hp; rw [← hl, ← h.1, ← h.2]
  | _ =>
    cases s <;> simp only [Ty.leaf, Option.some.injEq, reduceCtorEq] at hl
    subst hl; cases hu

theorem spots_in {s : Step} {l : List (List Step)} {ρ : List Step} (hs : s ≠ .tl) (h : ∃ x, x ∈ l ∧ x <+: bare ρ) :
    ∃ x, x ∈ l.map (s :: ·) ∧ x <+: bare (s :: ρ) :=
  let ⟨x, h1, h2⟩ := h
  ⟨s :: x, List.mem_map.mpr ⟨x, h1, rfl⟩, by rw [bare_cons _ hs]; simpa using h2⟩

/-- A pointer at `ρ` belongs to one of the parts that `spots` gives. -/
theorem spots_at {t : Ty} {ρ e : List Step} (h : t.refAt ρ) (he : e <+: bare ρ) :
    ∃ s, s ∈ t.spots e ∧ s <+: bare ρ := by
  induction t generalizing ρ e with
  | pair a b iha ihb | sum a b iha ihb =>
    rcases h with ⟨ρ, rfl, h⟩ | ⟨ρ, rfl, h⟩ <;> cases e with
    | nil =>
      simp only [Ty.spots, List.mem_append]
      first
      | exact (spots_in (by simp) (iha h List.nil_prefix)).imp fun _ h => ⟨.inl h.1, h.2⟩
      | exact (spots_in (by simp) (ihb h List.nil_prefix)).imp fun _ h => ⟨.inr h.1, h.2⟩
    | cons y e =>
      rw [bare_cons _ (by simp), List.cons_prefix_cons] at he
      obtain ⟨rfl, he⟩ := he
      simp only [Ty.spots]
      first
      | exact spots_in (by simp) (iha h he)
      | exact spots_in (by simp) (ihb h he)
  | box t ih =>
    obtain ⟨ρ, rfl, h⟩ := h
    rw [bare_cons _ (by simp)] at he ⊢
    cases e with
    | nil =>
      obtain ⟨s, h1, h2⟩ := ih h List.nil_prefix
      exact ⟨.inn :: s, by simp [Ty.spots, h1], by simpa using h2⟩
    | cons y e =>
      rw [List.cons_prefix_cons] at he
      obtain ⟨rfl, he⟩ := he
      obtain ⟨s, h1, h2⟩ := ih h he
      exact ⟨.inn :: s, by simp [Ty.spots, h1], by simpa using h2⟩
  | own t ih =>
    obtain ⟨i, ρ, rfl, h⟩ := h
    rw [bare_cons _ (by simp), bare_append, bare_itemPath, List.singleton_append] at he ⊢
    rcases e with _ | ⟨y, _ | ⟨z, e⟩⟩
    · obtain ⟨s, h1, h2⟩ := ih h List.nil_prefix
      exact ⟨.inn :: .hd :: s, by simp [Ty.spots, h1], by simpa using h2⟩
    · rw [List.cons_prefix_cons] at he
      obtain ⟨rfl, _⟩ := he
      obtain ⟨s, h1, h2⟩ := ih h List.nil_prefix
      exact ⟨.inn :: .hd :: s, by simp [Ty.spots, h1], by simpa using h2⟩
    · rw [List.cons_prefix_cons, List.cons_prefix_cons] at he
      obtain ⟨rfl, rfl, he⟩ := he
      obtain ⟨s, h1, h2⟩ := ih h he
      exact ⟨.inn :: .hd :: s, by simp [Ty.spots, h1], by simpa using h2⟩
  | _ => exact ⟨e, by simp [Ty.spots, show Ty.noRef _ = false from h], he⟩

theorem prefix_drop {e f ρ : List Step} (h : e <+: f ++ ρ) : e.drop f.length <+: ρ := by
  obtain ⟨r, hr⟩ := h
  have := congrArg (List.drop f.length) hr
  rw [List.drop_append, List.drop_append, List.drop_length, List.nil_append, Nat.sub_self, List.drop_zero] at this
  exact ⟨_, this⟩

/-- `fit` and `within` keep every place that counts for a pointer at `ρ` in a value of type `t`. -/
theorem fit_ent {C : Ctx} {t : Ty} {l : List Spot} {a : Spot} {ρ π P : List Step} {thr nr m : Bool} {x : Nat}
    (h : Ent (C.spots l) thr x P π nr m) (ht : t.refAt ρ) (hin : a.In ρ π) (hb : bare a.f = a.f)
    (hm : m = true → t.plain = false) :
    Ent (C.spots (fit t (l.filterMap (Spot.within a.f a.deep)))) thr x P ρ nr m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8, h9⟩ := h
  obtain ⟨e0, g1, g2⟩ := spots_mem.mp h1
  have hs : e0.src = e.src ∧ e0.mutable = e.mutable := by
    rcases g2 with ⟨_, y, _, rfl⟩ | ⟨_, _, rfl⟩ <;> exact ⟨rfl, rfl⟩
  have hpre : a.f <+: bare π := by
    unfold Spot.In at hin; split at hin
    · obtain ⟨r, rfl⟩ := hin; rw [bare_append, hb]; exact List.prefix_append _ _
    · rw [hin, bare_append, hb]; exact List.prefix_append _ _
  have hsub : (if a.deep then [] else e0.src.drop a.f.length) <+: bare ρ := by
    unfold Spot.In at hin; split at hin
    · simp [*]
    · rename_i hd; rw [ite_eq_right hd, hs.1]
      rw [hin, bare_append, hb] at h6; exact prefix_drop h6
  obtain ⟨s, a1, a2⟩ := spots_at ht hsub
  have hmem : ({ e0 with src := s, mutable := e0.mutable && !t.plain } : Spot) ∈
      fit t (l.filterMap (Spot.within a.f a.deep)) := by
    refine List.mem_flatMap.mpr ⟨{ e0 with src := if a.deep then [] else e0.src.drop a.f.length }, ?_, ?_⟩
    · refine List.mem_filterMap.mpr ⟨e0, g1, ?_⟩
      unfold Spot.within
      rw [ite_eq_left (meets_of (hs.1 ▸ h6) hpre)]
    · exact List.mem_map.mpr ⟨s, a1, rfl⟩
  refine ⟨{ e with src := s, mutable := e.mutable && !t.plain }, spots_mem.mpr ⟨_, hmem, ?_⟩, h2, h3, h4, h5, a2,
    h8, fun h => by simp [h9 h, hm h]⟩
  rcases g2 with ⟨b1, y, b2, rfl⟩ | ⟨v, b1, rfl⟩
  · exact .inl ⟨b1, y, b2, rfl⟩
  · exact .inr ⟨v, b1, rfl⟩

theorem holds_part {e : Spot} {T t : Ty} (h : e.holds T t = true) : ∃ u, T.part e.f = some u ∧
    (e.deep = false → u = t) ∧ (t.noRef = false → u.noRef = false) ∧ (t.plain = false → u.plain = false) := by
  unfold Spot.holds at h
  split at h
  · rename_i u hu
    refine ⟨u, hu, ?_⟩
    split at h
    · rename_i hd
      simp only [Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true'] at h
      refine ⟨fun hd' => by simp [hd] at hd', fun h1 => ?_, fun h1 => ?_⟩
      · rcases h.1 with h | h <;> simp_all
      · rcases h.2 with h | h <;> simp_all
    · have : u = t := by simpa using h
      subst this; exact ⟨fun _ => rfl, id, id⟩
  · cases h

theorem content_some {Γ : Env} {t : Ty} {T L : List Spot} {ty : Bool} (h : content Γ t T ty = some L) (ht : t.noRef = false) :
    ∀ a, a ∈ T → ∃ l, contentAt Γ t a ty = some l ∧ ∀ e, e ∈ l → e ∈ L := by
  unfold content at h
  rw [ite_eq_right (by simp [ht]), Option.map_eq_some_iff] at h
  obtain ⟨M, h1, rfl⟩ := h
  induction T generalizing M with
  | nil => intro a ha; cases ha
  | cons b T ih =>
    simp only [List.mapM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h1
    obtain ⟨l, h2, M', h3, rfl⟩ := h1
    intro a ha
    rcases List.mem_cons.mp ha with rfl | ha
    · exact ⟨l, h2, fun e he => by simp [he]⟩
    · obtain ⟨l', h4, h5⟩ := ih M' h3 a ha
      exact ⟨l', h4, fun e he => by simp only [List.flatten_cons, List.mem_append]; exact .inr (h5 e he)⟩

theorem contentAt_some {Γ : Env} {t : Ty} {a : Spot} {l : List Spot} {ty : Bool} (h : contentAt Γ t a ty = some l)
    (h1 : a.thru = false) (h2 : a.flat = false) : ∃ j, Γ[a.x]? = some j ∧ a.holds j.ty t = true ∧
      l = fit t ((if ty then a.typed j.ty t j.tgt else j.tgt).filterMap (Spot.within a.f a.deep)) := by
  unfold contentAt at h
  rw [ite_eq_right (by simp [h1, h2])] at h
  split at h
  · split at h
    · exact ⟨_, by assumption, by assumption, (Option.some.inj h).symm⟩
    · cases h
  · cases h

theorem over_false {y a : Spot} (h1 : (y.over a).thru = false) (h2 : (y.over a).flat = false) :
    y.thru = false ∧ a.thru = false ∧ y.flat = false ∧ a.flat = false := by
  simp only [Spot.over, Bool.or_eq_false_iff] at h1 h2; exact ⟨h1.1, h1.2, h2.1, h2.2⟩

/-- `typed` keeps what counts for a pointer of type `t`. -/
theorem typed_ent {C : Ctx} {a : Spot} {T t : Ty} {l : List Spot} {π P : List Step} {thr nr m : Bool} {x : Nat}
    (h : Ent (C.spots l) thr x P π nr m)
    (hu : a.deep = true → t.isRef = true → (∃ u, T.part a.f = some u ∧ ∃ s, u.leaf s = some t) →
      ∀ s u, s <+: bare π → T.leaf s = some u → u.isRef = true → u = t) : Ent (C.spots (a.typed T t l)) thr x P π nr m := by
  unfold Spot.typed
  split
  · rename_i hc
    simp only [Bool.and_eq_true, Option.any_eq_true, List.any_eq_true, decide_eq_true_eq] at hc
    obtain ⟨⟨h1, h2⟩, u, h3, s, _, h4⟩ := hc
    obtain ⟨e, g1, g2, g3, g4, g5, g6, g7⟩ := h
    obtain ⟨e0, k1, k2⟩ := spots_mem.mp g1
    have hs : e0.src = e.src := by rcases k2 with ⟨_, y, _, rfl⟩ | ⟨_, _, rfl⟩ <;> rfl
    refine ⟨e, spots_mem.mpr ⟨e0, List.mem_filter.mpr ⟨k1, ?_⟩, k2⟩, g2, g3, g4, g5, g6, g7⟩
    rw [hs]
    cases hl : T.leaf e.src with
    | none => rfl
    | some r =>
      cases hr : r.isRef with
      | false => simp [hr]
      | true => simp [hu h1 h2 ⟨u, h3, s, h4⟩ _ _ g6 hl hr]
  · exact h

/-- `content` knows about every pointer that is stored at one of the places. If it looks at types, the pointer has to have
the type `t`. -/
theorem conc_content {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {t : Ty} {T L : List Spot} {ty : Bool}
    (hc : content A t T ty = some L) {e : Spot} (he : e ∈ C.spots T) (h1 : e.thru = false) (h2 : e.flat = false)
    {j : Info} (hj : (C.conc A)[e.x]? = some j) {ρ π P : List Step} {thr nr m : Bool} {x : Nat} (ht : t.refAt ρ)
    (hin : e.In ρ π) (hjt : j.ty.refAt π) (hm : m = true → t.plain = false) (hd : Ent j.tgt thr x P π nr m)
    (hu : ty = true → t.isRef = true → ∀ s u, s <+: bare π → j.ty.leaf s = some u → u.isRef = true → u = t) :
    Ent (C.spots L) thr x P ρ nr m := by
  obtain ⟨a, g1, g2⟩ := spots_mem.mp he
  obtain ⟨l, g3, g4⟩ := content_some hc ht.noRef a g1
  suffices h : Ent (C.spots l) thr x P ρ nr m from h.mono (conc_cov (.of_sub g4))
  rcases g2 with ⟨g5, y, g6, rfl⟩ | ⟨v, g5, rfl⟩
  · obtain ⟨b1, b2, b3, b4⟩ := over_false h1 h2
    obtain ⟨i, c1, c2, rfl⟩ := contentAt_some g3 b2 b4
    rw [hA.get g5] at c1
    replace hj : C.O[y.x]? = some j := by
      rw [← conc_old (goodAt_lt (hC.good g5 g6))]; exact hj
    obtain ⟨u, d1, d2, d3, d4⟩ := holds_part c2
    have hun := d3 ht.noRef
    have hin' : i.ty.noRef = false := by
      cases h : i.ty.noRef with
      | false => rfl
      | true => have := at_noRef (part_at d1) h; simp_all
    have hip : m = true → i.ty.plain = false := fun hm' => by
      cases h : i.ty.plain with
      | false => rfl
      | true => have := at_plain (part_at d1) h; have := d4 (hm hm'); simp_all
    have hh := hC.holds c1 g6 b3 b1 hj hin'
    obtain ⟨u', f1, f2, _⟩ := holds_part hh
    -- Where the pointer is, seen from the ghost.
    obtain ⟨ρ', e1, e2, e3, e4⟩ : ∃ ρ', i.ty.refAt ρ' ∧ y.In ρ' π ∧ a.In ρ ρ' ∧ (ty = true → a.deep = true → t.isRef = true →
        (∃ u, i.ty.part a.f = some u ∧ ∃ s, u.leaf s = some t) → ∀ s u, s <+: bare ρ' → i.ty.leaf s = some u → u.isRef = true → u = t) := by
      unfold Spot.In at hin ⊢
      cases hy : y.deep with
      | false =>
        obtain rfl := f2 hy
        cases ha : a.deep with
        | false =>
          simp only [Spot.over, Spot.sub, hy, ha, Bool.or_false, Bool.false_eq_true, ite_false] at hin ⊢
          obtain rfl := d2 ha
          exact ⟨a.f ++ ρ, (refAt_part d1).mpr ht, by rw [hin, List.append_assoc], rfl, nofun⟩
        | true =>
          simp only [Spot.over, Spot.sub, hy, ha, Bool.or_true, Bool.false_eq_true, ite_false, ite_true] at hin ⊢
          obtain ⟨r, rfl⟩ := hin
          rw [List.append_assoc] at hjt ⊢
          refine ⟨a.f ++ r, (refAt_part f1).mp hjt, rfl, List.prefix_append _ _, fun k1 _ k2 _ s w k3 k4 k5 => ?_⟩
          refine hu k1 k2 (y.f ++ s) w ?_ ((leaf_part f1).trans k4) k5
          rw [List.append_assoc, bare_append, part_bare f1]; exact List.prefix_append_right_inj _ |>.mpr k3
      | true =>
        simp only [Spot.over, Spot.sub, hy, Bool.true_or, ite_true] at hin
        cases ha : a.deep with
        | false =>
          obtain rfl := d2 ha
          exact ⟨a.f ++ ρ, (refAt_part d1).mpr ht, by simpa using hin, by simp, nofun⟩
        | true =>
          -- Any pointer in the ghost will do. If there is one with the right type, it is that one.
          by_cases hs : t.isRef = true ∧ ∃ s, u.leaf s = some t
          · obtain ⟨hr, s, hs⟩ := hs
            refine ⟨a.f ++ s, (refAt_part d1).mpr (leaf_refAt hs hr), by simpa using hin, by simp, fun _ _ _ _ s' w k3 k4 k5 => ?_⟩
            refine leaf_end k4 k5 k3 ?_
            rw [bare_append, part_bare d1, leaf_bare hs, leaf_part d1]; exact hs
          · obtain ⟨r, hr⟩ := refAt_exists hun
            refine ⟨a.f ++ r, (refAt_part d1).mpr hr, by simpa using hin, by simp, fun _ _ k1 k2 => absurd ⟨k1, ?_⟩ hs⟩
            obtain ⟨w, k2, k3⟩ := k2
            rw [d1] at k2; cases k2; exact k3
    have hg := hC.read c1 g6 b3 b1 hj e1 e2 hjt hip hd
    refine fit_ent ?_ ht e3 (part_bare d1) hm
    cases hty : ty with
    | false => exact hg
    | true => exact typed_ent hg (e4 hty)
  · obtain ⟨i, c1, c2, rfl⟩ := contentAt_some g3 h1 h2
    rw [conc_new, ← g5, c1] at hj
    cases hj
    refine fit_ent ?_ ht hin (part_bare (holds_part c2).choose_spec.1) hm
    cases hty : ty with
    | false => exact hd
    | true => exact typed_ent hd fun _ k1 _ => hu hty k1

/-! ## A function called by a function -/

/-- Looking through two calls is the same as looking through one. -/
theorem inst_inst (C : Ctx) (γ : Nat → List Spot) (m k : Nat) (e : Spot) :
    C.spots (e.inst γ m (C.m + k)) = e.inst (fun g => C.spots (γ g)) m (C.b + k) := by
  by_cases h : e.x < m
  · simp only [Spot.inst, h, ite_true]
    exact spots_map C _ (fun y => y.over e) (fun y a => by
      unfold Spot.over Spot.sub; cases y.deep <;> cases a.deep <;> simp [Bool.or_assoc]) (fun _ _ => rfl) fun _ => rfl
  · simp only [Spot.inst, h, ite_false]
    have h' : ¬ C.m + k + (e.x - m) < C.m := by omega
    simp only [Ctx.spots, instL, Spot.inst, List.flatMap_cons, List.flatMap_nil, h', ite_false, List.append_nil]
    rw [show C.b + (C.m + k + (e.x - m) - C.m) = C.b + k + (e.x - m) by omega]

theorem spots_instL (C : Ctx) (γ : Nat → List Spot) (m k : Nat) (l : List Spot) :
    C.spots (instL γ m (C.m + k) l) = instL (fun g => C.spots (γ g)) m (C.b + k) l := by
  have h : ∀ e : Spot, C.spots (e.inst γ m (C.m + k)) = e.inst (fun g => C.spots (γ g)) m (C.b + k) :=
    inst_inst C γ m k
  simp only [Ctx.spots, instL, List.flatMap_assoc] at h ⊢
  exact congrArg (List.flatMap · l) (funext fun e => h e)

end Kraken
