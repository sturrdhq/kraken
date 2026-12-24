import KrakenProofs.Expr
/-!
# Accepted programs are memory safe

The two results to read are at the end of this file:

* `accepted_never_faults`: if the checker accepts a program, running it never faults.
* `accepted_never_leaks`: when an accepted program finishes, no buffer is still allocated.
-/

namespace Kraken

/-! ## Ending scopes -/

theorem envOk_append_dead {Γ D : Env} (h : EnvOk Γ) (hD : ∀ i, i ∈ D → i.good = false) :
    EnvOk (Γ ++ D) := by
  have old : ∀ {x : Nat} {j : Info}, (Γ ++ D)[x]? = some j → j.good = true → Γ[x]? = some j := by
    intro x j hx hj
    rw [List.getElem?_append] at hx
    split at hx
    · exact hx
    · rw [hD j (List.mem_of_getElem? hx)] at hj; cases hj
  refine ⟨fun hx hj => h.ty (old hx hj) hj, fun hx hj e he => ?_,
    fun hx hj => h.self (old hx hj) hj⟩
  obtain ⟨iy, h1, h2⟩ := h.bor (old hx hj) hj e he
  exact ⟨iy, by rw [List.getElem?_append_left (lookup_lt h1)]; exact h1, h2⟩

theorem dropVars_ok {Γ : Env} (hΓ : EnvOk Γ) (k : Nat) : ∀ (D : Env) (s : St), D.length = k →
    (∀ i, i ∈ D → i.good = false) → Inv (Γ ++ D) s .moved →
    ∃ s', St.dropVars k s = some s' ∧ Inv Γ s' .moved := by
  induction k with
  | zero =>
    intro D s hk _ h
    rw [List.length_eq_zero_iff.mp hk, List.append_nil] at h
    exact ⟨s, rfl, h⟩
  | succ k ih =>
    intro D s hk hD h
    obtain ⟨D', i, rfl⟩ : ∃ D' i, D = D' ++ [i] := by
      have hne : D ≠ [] := by rintro rfl; cases hk
      exact ⟨D.dropLast, D.getLast hne, (List.dropLast_concat_getLast hne).symm⟩
    have hk' : D'.length = k := by simpa using hk
    have hD' : ∀ j, j ∈ D' → j.good = false := fun j hj => hD j (List.mem_append_left _ hj)
    have henv := envOk_append_dead hΓ hD'
    rw [← List.append_assoc] at h
    have hlen := h.len
    simp only [List.length_append, List.length_singleton] at hlen
    obtain ⟨m, h1, h2⟩ := h.dropVar (n := Γ.length + D'.length) hlen (fun b ib hb hib e he hm => by
      obtain ⟨_, h3, _⟩ := henv.bor hb hib e he
      have := lookup_lt h3
      simp only [List.length_append] at this; omega) henv
    obtain ⟨s', h3, h4⟩ := ih D' _ hk' hD' h2
    refine ⟨s', ?_, h4⟩
    simp only [St.dropVars, hlen, h1, Option.bind_some]
    exact h3

theorem leave_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {k : Nat} (h : Inv (C.conc A) s .moved)
    (hl : leave C.G A (C.m + k) = some B) (hn : C.b + k ≤ s.n) :
    ∃ s', St.dropVars (s.n - (C.b + k)) s = some s' ∧ C.Fix B ∧ B.length = C.m + k ∧
      Inv (C.conc B) s' .moved ∧ s'.n = C.b + k := by
  obtain ⟨rfl, henv, hf⟩ := norm_fix hl
  have hle := drop_le A fun y _ => decide (C.m + k ≤ y)
  -- The ghosts are the same before and after.
  have hf' : C.Fix (drop A fun y _ => decide (C.m + k ≤ y)) := by
    unfold Ctx.Fix; rw [← hf, List.take_take, Nat.min_eq_left (Nat.le_add_right _ _)]
  have hlen := h.len
  rw [conc_len, hle.len] at hlen
  have hD : ∀ i, i ∈ (C.conc (drop A fun y _ => decide (C.m + k ≤ y))).drop (C.b + k) → i.good = false := by
    intro i hi
    obtain ⟨y, hy⟩ := List.getElem?_of_mem hi
    rw [List.getElem?_drop, Nat.add_assoc, conc_new, Option.map_eq_some_iff] at hy
    obtain ⟨j, hj, rfl⟩ := hy
    cases hg : (C.info j).good with
    | false => rfl
    | true =>
      obtain ⟨_, _, h2, _⟩ := drop_get hj hg
      simp at h2
  have h1 := conc_ok hC henv
  rw [conc_take] at h1 ⊢
  have h' := h.weaken (conc_le hC hf' hle) (by
    have := envOk_append_dead h1 hD
    rwa [List.take_append_drop] at this)
  rw [← List.take_append_drop (C.b + k) (C.conc (drop A fun y _ => decide (C.m + k ≤ y)))] at h'
  have hcl : (C.conc (drop A fun y _ => decide (C.m + k ≤ y))).length = s.n := by rw [conc_len]; exact hlen.symm
  obtain ⟨s', g1, g2⟩ := dropVars_ok h1 (s.n - (C.b + k)) _ s (by simp [hcl]) hD h'
  refine ⟨s', g1, hf, ?_, g2, by rw [g2.len]; simp [hcl]; omega⟩
  have : C.m ≤ (drop A fun y _ => decide (C.m + k ≤ y)).length := hf'.len
  simp only [List.length_take]; omega

/-! ## Joining paths, and loops -/

theorem envLe_iff {Γ Δ : Env} (h : Γ.le Δ = true) : EnvLe Γ Δ := by
  simp only [Env.le, Bool.and_eq_true, beq_iff_eq] at h
  have key : ∀ (x : Nat) (i j : Info), Γ[x]? = some i → Δ[x]? = some j → i.ty = j.ty ∧
      (j.good = true → i.good = true ∧ (j.ok = true → i.ok = true) ∧ Keeps Δ i.tgt j.tgt) := by
    intro x i j hx hj
    have := List.all_eq_true.mp h.2 x (List.mem_range.mpr (lookup_lt hx))
    simp only [hx, hj, Bool.and_eq_true, decide_eq_true_eq, Bool.or_eq_true, Bool.not_eq_true'] at this
    refine ⟨this.1, fun hg => ?_⟩
    obtain ⟨⟨h1, h2⟩, h3⟩ := this.2.resolve_left (by simp [hg])
    refine ⟨h1, fun hh => h2.resolve_left (by simp [hh]), fun e he => ?_⟩
    have := List.all_eq_true.mp h3 e he
    simp only [Bool.or_eq_true, List.any_eq_true, ended_iff] at this
    exact this
  refine ⟨h.1, fun x j hx => ?_, fun x i j hx hj hg => (key x i j hx hj).2 hg⟩
  have hlt : x < Γ.length := h.1 ▸ lookup_lt hx
  exact ⟨_, List.getElem?_eq_getElem hlt, (key x _ j (List.getElem?_eq_getElem hlt) hx).1⟩

theorem joinEnv_ok {G Γ Δ Θ : Env} (h : joinEnv G Γ Δ = some Θ) :
    EnvLe Γ Θ ∧ EnvLe Δ Θ ∧ EnvOk Θ ∧ Θ.take G.length = G := by
  simp only [joinEnv] at h
  split at h
  · rename_i hc
    obtain ⟨rfl, h1, h2⟩ := norm_fix h
    simp only [Bool.and_eq_true] at hc
    exact ⟨envLe_iff hc.1, envLe_iff hc.2, h1, h2⟩
  · cases h

theorem findInv_ok {G : Env} {body : Env → Option Env} (k : Nat) : ∀ {Γ Θ : Env}, Γ.take G.length = G →
    findInv G body k Γ = some Θ →
    EnvLe Γ Θ ∧ (Θ = Γ ∨ EnvOk Θ) ∧ Θ.take G.length = G ∧ ∃ Δ, body Θ = some Δ ∧ Δ.le Θ = true := by
  induction k with
  | zero => intro _ _ _ h; cases h
  | succ k ih =>
    intro Γ Θ hΓ h
    simp only [findInv, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨Δ, h1, h2⟩ := h
    split at h2
    · rename_i hle
      cases h2
      exact ⟨EnvLe.refl _, .inl rfl, hΓ, Δ, h1, hle⟩
    · simp only [Option.bind_eq_some_iff] at h2
      obtain ⟨J, h3, h4⟩ := h2
      obtain ⟨g1, _, g3, g3'⟩ := joinEnv_ok h3
      obtain ⟨g4, g5, g6⟩ := ih g3' h4
      exact ⟨g1.trans g4, .inr (g5.elim (fun h => h ▸ g3) id), g6⟩

/-! ## Storing through a place -/

theorem absorb_get (Γ : Env) (roots : List Nat) (tg : List Spot) (y : Nat) :
    (absorb Γ roots tg)[y]? = (Γ[y]?).map fun j => if roots.contains y && !j.ty.isMutRef then
      if j.ok && covered tg j.tgt then j else { j with tgt := j.tgt ++ tg } else j := by
  simp only [absorb, List.getElem?_mapIdx]

theorem absorb_same {Γ : Env} {roots : List Nat} {tg : List Spot} {y : Nat} {j : Info}
    (h : (absorb Γ roots tg)[y]? = some j) : ∃ i : Info, Γ[y]? = some i ∧ i.ty = j.ty ∧ i.good = j.good ∧
      i.ok = j.ok ∧ Cov i.tgt j.tgt ∧ (y ∈ roots → i.ty.isMutRef = false → Cov tg j.tgt) := by
  rw [absorb_get, Option.map_eq_some_iff] at h
  obtain ⟨i, h1, rfl⟩ := h
  refine ⟨i, h1, ?_⟩
  split
  · split
    · rename_i h2
      simp only [Bool.and_eq_true] at h2
      exact ⟨rfl, rfl, rfl, .of_sub fun _ h => h, fun _ _ => cov_iff.mp h2.2⟩
    · exact ⟨rfl, rfl, rfl, .of_sub fun _ h => List.mem_append_left _ h,
        fun _ _ => .of_sub fun _ h => List.mem_append_right _ h⟩
  · rename_i h2
    exact ⟨rfl, rfl, rfl, .of_sub fun _ h => h, fun h3 h4 => absurd (by simp [h3, h4]) h2⟩

theorem absorb_len (Γ : Env) (roots : List Nat) (tg : List Spot) : (absorb Γ roots tg).length = Γ.length := by
  simp [absorb]

theorem absorb_ge (Γ : Env) (roots : List Nat) (tg : List Spot) : EnvLe Γ (absorb Γ roots tg) := by
  refine ⟨(absorb_len _ _ _).symm, fun y j h => ?_, fun y i j h1 h2 hg => ?_⟩
  · obtain ⟨i, h1, h2, _⟩ := absorb_same h
    exact ⟨i, h1, h2⟩
  · obtain ⟨i', h3, _, h4, h5, h6, _⟩ := absorb_same h2
    rw [h1] at h3; cases h3
    exact ⟨h4.trans hg, fun h => h5.trans h, h6.keeps⟩

/-- Adding to one variable is less than adding to every variable the place may be in. -/
theorem absorb_le {Γ : Env} {roots : List Nat} {tg : List Spot} {x : Nat} {ix : Info}
    (hx : Γ[x]? = some ix) (hr : x ∈ roots) (hm : ix.ty.isMutRef = false) :
    EnvLe (Γ.set x { ix with tgt := ix.tgt ++ tg }) (absorb Γ roots tg) := by
  have look : ∀ (y : Nat) (j : Info), (absorb Γ roots tg)[y]? = some j →
      ∃ i : Info, (Γ.set x { ix with tgt := ix.tgt ++ tg })[y]? = some i ∧ i.ty = j.ty ∧ i.good = j.good ∧
        i.ok = j.ok ∧ Cov i.tgt j.tgt := by
    intro y j h
    obtain ⟨i, h1, h2, h3, h4, h5, h6⟩ := absorb_same h
    by_cases hxy : x = y
    · subst hxy
      rw [hx] at h1; cases h1
      refine ⟨{ ix with tgt := ix.tgt ++ tg }, by rw [List.getElem?_set, ite_eq_left rfl, ite_eq_left (lookup_lt hx)],
        h2, h3, h4, fun e he => ?_⟩
      exact (List.mem_append.mp he).elim (h5 e) (h6 hr hm e)
    · exact ⟨i, by rw [List.getElem?_set, ite_eq_right hxy]; exact h1, h2, h3, h4, h5⟩
  refine ⟨by simp [absorb], fun y j h => ?_, fun y i j h1 h2 hg => ?_⟩
  · obtain ⟨i, h1, h2, _⟩ := look y j h; exact ⟨i, h1, h2⟩
  · obtain ⟨i', h3, _, h4, h5, h6⟩ := look y j h2
    rw [h1] at h3; cases h3
    exact ⟨h4.trans hg, fun h => h5.trans h, h6.keeps⟩

/-- The same, seen from the whole program. A function may only store behind a ghost what its signature
allows, and the caller has already counted that. -/
theorem absorb_conc {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {pl : Place} {i ix : Info} {x : Nat}
    {tg : List Spot} (hB : C.Fix (absorb A ((pl.shift C.m).roots i) tg)) (hx : (C.conc A)[x]? = some ix)
    (hr : x ∈ (pl.shift C.b).roots (C.info i)) (hm : ix.ty.isMutRef = false) :
    EnvLe ((C.conc A).set x { ix with tgt := ix.tgt ++ C.spots tg })
      (C.conc (absorb A ((pl.shift C.m).roots i) tg)) := by
  have frame : ∀ v, x = C.b + v → C.m + v ∈ (pl.shift C.m).roots i →
      EnvLe ((C.conc A).set x { ix with tgt := ix.tgt ++ C.spots tg })
        (C.conc (absorb A ((pl.shift C.m).roots i) tg)) := by
    rintro v rfl hv
    rw [conc_new, Option.map_eq_some_iff] at hx
    obtain ⟨j, h1, rfl⟩ := hx
    have h2 : ({ C.info j with tgt := (C.info j).tgt ++ C.spots tg } : Info)
        = C.info { j with tgt := j.tgt ++ tg } := by
      simp only [Ctx.info, Info.via]
      exact congrArg (fun l => (⟨j.ty, j.ok, l, j.out⟩ : Info)) (spots_append C _ _).symm
    rw [h2, ← conc_set]
    exact conc_le hC hB (absorb_le h1 hv hm)
  cases pl with
  | var v =>
    simp only [Place.shift, Place.roots, List.mem_singleton] at hr
    exact frame v hr (List.mem_singleton.mpr rfl)
  | deref r =>
    simp only [Place.shift, Place.roots, List.mem_map, List.mem_filter, Bool.not_eq_true', info_tgt] at hr
    obtain ⟨e, ⟨h1, h0⟩, h2⟩ := hr
    obtain ⟨a, h3, ⟨h4, y, h5, rfl⟩ | ⟨v, h4, rfl⟩⟩ := spots_mem.mp h1
    · rw [sub_x] at h2; subst h2
      simp only [sub_flat, Bool.or_eq_false_iff] at h0
      have hroot : a.x ∈ ((Place.deref r).shift C.m).roots i :=
        List.mem_map.mpr ⟨a, List.mem_filter.mpr ⟨h3, by simp [h0.2]⟩, rfl⟩
      obtain ⟨j, h6, _⟩ := hC.good h4 h5
      have hO := hx
      rw [conc_old (lookup_lt h6)] at hO
      obtain ⟨k, h7⟩ : ∃ k, C.G[a.x]? = some k := ⟨_, List.getElem?_eq_getElem h4⟩
      have hk := hC.ghost h7
      have h8 := hB.get h4
      rw [absorb_get, hA.get h4, h7, Option.map_some, Option.some.injEq] at h8
      have hcov : Cov (C.spots tg) ix.tgt := by
        rw [ite_eq_left (by simp [hroot, hk])] at h8
        split at h8
        · rename_i h9
          simp only [Bool.and_eq_true] at h9
          exact (conc_cov (cov_iff.mp h9.2)).trans (hC.write h7 h9.1 h5 h0.1 hO hm)
        · have h9 := congrArg (fun i : Info => i.tgt.length) h8
          simp only [List.length_append] at h9
          rw [List.length_eq_zero_iff.mp (by omega : tg.length = 0)]
          exact fun _ h => by cases h
      refine EnvLe.trans ?_ (conc_le hC hB (absorb_ge A _ tg))
      refine ⟨by simp, fun z j hz => ?_, fun z i' j h1 h2 hg => ?_⟩
      · by_cases hzx : y.x = z
        · subst hzx
          rw [hx] at hz; cases hz
          exact ⟨{ ix with tgt := ix.tgt ++ C.spots tg },
            by rw [List.getElem?_set, ite_eq_left rfl, ite_eq_left (lookup_lt hx)], rfl⟩
        · exact ⟨j, by rw [List.getElem?_set, ite_eq_right hzx]; exact hz, rfl⟩
      · rcases set_get h1 with ⟨rfl, rfl⟩ | ⟨_, h1⟩
        · rw [hx] at h2; cases h2
          exact ⟨hg, id, Cov.keeps fun e he => (List.mem_append.mp he).elim
            (Cov.of_sub (fun _ h => h) e) (hcov e)⟩
        · rw [h1] at h2; cases h2; exact ⟨hg, id, Keeps.refl⟩
    · exact frame v h2.symm (List.mem_map.mpr ⟨a, List.mem_filter.mpr ⟨h3, by simpa using h0⟩, h4⟩)

/-- What was stored in `x` doesn't point at `x`. -/
theorem absorb_self {C : Ctx} (hC : C.Ok) {A : Env} {roots : List Nat} {tg l : List Spot} {ix : Info} {x : Nat}
    (hx : (C.conc A)[x]? = some ix) (hg : ix.good = true) (hB : EnvOk (absorb A roots tg))
    (h : EnvLe ((C.conc A).set x { ix with tgt := ix.tgt ++ l }) (C.conc (absorb A roots tg))) :
    ∀ e, e ∈ l → e.x ≠ x := by
  rintro e he rfl
  obtain ⟨j, h1, h2⟩ : ∃ j, (C.conc (absorb A roots tg))[e.x]? = some j ∧ j.good = true := by
    rcases conc_cases hx with ⟨h1, h2⟩ | ⟨v, k, h1, h2, rfl⟩
    · exact ⟨ix, by rw [conc_old h1]; exact h2, hg⟩
    · have h3 := absorb_get A roots tg (C.m + v)
      rw [h2, Option.map_some] at h3
      obtain ⟨k', h4, _, h5, _⟩ := absorb_same h3
      rw [h2] at h4; cases h4
      exact ⟨C.info _, by rw [h1, conc_new, h3, Option.map_some], h5.symm.trans hg⟩
  obtain ⟨_, _, h3⟩ := h.info e.x _ j (by rw [List.getElem?_set, ite_eq_left rfl, ite_eq_left (lookup_lt hx)]) h1 h2
  rcases h3 e (List.mem_append_right _ he) with ⟨a, h4, h5⟩ | ⟨k, h4, _, h5⟩
  · exact (conc_ok hC hB).self h1 h2 a h4 (Spot.covers_x h5)
  · rw [h1] at h4; cases h4; simp_all

/-- Everything that the two kinds of store have in common. -/
structure Storing (Γ Θ : Env) (s : St) (pl : Place) (f : Fields) (i b : Info) (t : Ty) (e : Val) (x : Nat)
    (ix : Info) (P : List Step) (c0 : Nat) (u : Val) : Prop where
  inv : Inv Γ s e
  held : Held Γ s i e
  acc : Access Γ s true pl f b t x ix P c0 u
  self : ∀ y, y ∈ i.tgt → y.x ≠ x
  le : EnvLe (Γ.set x { ix with tgt := ix.tgt ++ i.tgt }) Θ
  env : EnvOk Θ

theorem release_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {e : Val} {pl : Place} {tg : List Spot}
    (h : Inv (C.conc A) s e) (hr : release C.G A pl tg = some B) :
    EnvLe A B ∧ Inv (C.conc B) s e := by
  have key : ∀ (b : Bool) (g : Nat → Info → Bool), (if b then norm C.G (drop A g) else some A) = some B →
      EnvLe A B ∧ Inv (C.conc B) s e := by
    intro b g hr
    cases b with
    | true =>
      obtain ⟨rfl, he, hf⟩ := norm_fix hr
      exact ⟨drop_le _ _, h.weaken (conc_le hC hf (drop_le _ _)) (conc_ok hC he)⟩
    | false => cases hr; exact ⟨EnvLe.refl _, h⟩
  exact key _ _ hr

theorem checkStore_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {pl : Place} {f : Fields} {y : Nat}
    {want : Ty → Ty} (hw : ∀ t : Ty, t.noRef = false → (want t).noRef = false) (h : Inv (C.conc A) s .moved)
    (hc : checkStore C.G A (pl.shift C.m) f (C.m + y) want = some B) :
    ∃ Γ' i b x ix P c0 u, s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧
      i.ty.plain = true ∧ Storing Γ' (C.conc B) (s.setVal (C.b + y) .moved) (pl.shift C.b) f i b (want i.ty)
        (s.vals (C.b + y)) x ix P c0 u := by
  simp only [checkStore, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨⟨A1, i⟩, h1, A1', h0, ⟨A2, b, t⟩, h2, h3⟩ := hc
  split at h3
  case isFalse => cases h3
  rename_i hcond
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hcond
  obtain ⟨⟨rfl, hpl⟩, hin⟩ := hcond
  obtain ⟨rfl, henv, hfix⟩ := norm_fix h3
  change EnvOk (absorb A2 ((pl.shift C.m).roots b) (tgtFor i.ty (i.trim A2).tgt)) at henv
  change C.Fix (absorb A2 ((pl.shift C.m).roots b) (tgtFor i.ty (i.trim A2).tgt)) at hfix
  obtain ⟨_, _, _, a2, a3, a4, _⟩ := takeVar_ok hC h h1
  have hinv0 := a3 (s.vals (C.b + y)) fun c => by simp [Val.cnt]
  obtain ⟨hle0, hinv1⟩ := release_ok hC hinv0 h0
  obtain ⟨f2, hle, hinv, x, ix, P, c0, u, ha, _⟩ := usePlace_ok hC hinv1 h2
  have hheld := (a4.weaken hinv0 (conc_le hC f2 (hle0.trans hle)) (j := C.info (i.trim A2)) rfl
    (conc_keeps hC f2 (Keeps.trim _ _)) (conc_bor hC (infoOk_iff hin).2)).tgtFor
  have hxv := hinv.live x ix ha.root ha.rootOk ha.here
  have hxm : ix.ty.isMutRef = false := by
    have := Ty.varOk.plain_of (hinv.env.ty ha.root ha.rootOk) hxv.wt ha.at_ ha.wt ha.plain
    cases hty : ix.ty with
    | ref m w => rw [hty] at this; simp_all [Ty.plain, Ty.isMutRef]
    | _ => rfl
  have hle2 : EnvLe ((C.conc A2).set x { ix with tgt := ix.tgt ++ C.spots (tgtFor i.ty (i.trim A2).tgt) })
      (C.conc (absorb A2 ((pl.shift C.m).roots b) (tgtFor i.ty (i.trim A2).tgt))) := by
    cases hn : i.ty.noRef with
    | true =>
      have : tgtFor i.ty (i.trim A2).tgt = [] := by simp [tgtFor, hn]
      rw [this] at hfix ⊢
      rw [show C.spots [] = [] from rfl, set_same ha.root]
      exact conc_le hC hfix (absorb_ge A2 _ _)
    | false => exact absorb_conc hC f2 hfix ha.root (ha.roots (hw _ hn)) hxm
  exact ⟨C.conc A2, C.info { i with tgt := tgtFor i.ty (i.trim A2).tgt }, C.info b, x, ix, P, c0, u, a2, hpl,
    hinv, hheld.to rfl (spots_tgtFor C _ _), ha, absorb_self hC ha.root ha.rootOk henv hle2, hle2,
    conc_ok hC henv⟩

/-- Free a value that is held. -/
theorem Inv.dropHeld {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) :
    ∃ m, e.free s.mem = some m ∧ Inv Γ { s with mem := m } .moved := by
  obtain ⟨m, h1, h2, h3⟩ := free_exact e s.mem (fun c => sumN s.n (fun x => (s.vals x).cnt c))
    (fun c => by have := h.cnt c; omega)
  refine ⟨m, h1, h.len, h.env, fun c => by simpa [Val.cnt] using h2 c, fun c hc => h3 c (h.fresh c hc),
    fun x i hx hi hm => ?_, h.here, h.excl⟩
  exact (h.live x i hx hi hm).transfer (Nat.le_refl _) fun _ _ _ => ⟨rfl, rfl⟩

/-- Write `w` in place of `u`. Its new pointers all come from the stored value. -/
theorem Storing.write {Γ Θ : Env} {s : St} {pl : Place} {f : Fields} {i b : Info} {t : Ty} {e : Val}
    {x : Nat} {ix : Info} {P : List Step} {c0 : Nat} {u : Val} (h : Storing Γ Θ s pl f i b t e x ix P c0 u)
    {w e' : Val} {m' : Mem} {nx : Nat} (hw : w.wt false t) (hwp : ∀ q, w.hasP q → u.hasP q ∨ e.hasP q)
    (hc : ∀ c, w.cnt c + e'.cnt c + (if s.mem c then 1 else 0)
      = u.cnt c + e.cnt c + (if m' c then 1 else 0))
    (hf : ∀ c, nx ≤ c → m' c = false) :
    Inv Θ { s.write ⟨x, P ++ f.path, c0⟩ w with mem := m', next := nx } e' := by
  have ha := h.acc
  refine (h.inv.write ha.base ha.baseOk (ha.kill rfl) ha.root ha.rootOk ha.dest ha.at_ ha.wt ha.plain hw
    h.self h.held.bor (fun q hq => (hwp q hq).imp id fun hq => ⟨h.held.val.ptrs q hq, ?_⟩) hc hf).weaken
    h.le h.env
  exact fun a ia ha hia p hp hpm hr => h.held.any a ia ha hia p q hp hpm hq hr

theorem store_step {Γ Θ : Env} {s : St} {pl : Place} {f : Fields} {i b : Info} {t : Ty} {e : Val}
    {x : Nat} {ix : Info} {P : List Step} {c0 : Nat} {u : Val} (h : Storing Γ Θ s pl f i b t e x ix P c0 u)
    (ht : i.ty = t) :
    ∃ m, u.free s.mem = some m ∧ Inv Θ { s.write ⟨x, P ++ f.path, c0⟩ e with mem := m } .moved :=
  (h.write (w := e) (e' := u) (m' := s.mem) (nx := s.next) (ht ▸ h.held.val.wt) (fun _ h => .inr h)
    (fun c => by omega) h.inv.fresh).dropHeld

theorem push_step {Γ Θ : Env} {s : St} {pl : Place} {f : Fields} {i b : Info} {e : Val} {x : Nat}
    {ix : Info} {P : List Step} {c0 c : Nat} {xs : Val}
    (h : Storing Γ Θ s pl f i b (.own i.ty) e x ix P c0 (.own c i.ty xs)) (hc : s.mem c = true) :
    Inv Θ { s.write ⟨x, P ++ f.path, c0⟩ (.own s.next i.ty (.cons e xs)) with
      mem := (s.mem.set c false).set s.next true, next := s.next + 1 } .moved := by
  have hw := h.acc.wt
  simp only [Val.wt, true_and] at hw
  have hnew : s.mem s.next = false := h.inv.fresh _ (Nat.le_refl _)
  have hcn : c ≠ s.next := by rintro rfl; rw [hnew] at hc; cases hc
  refine h.write (w := .own s.next i.ty (.cons e xs)) (e' := .moved)
    ⟨rfl, h.held.val.wt, hw⟩ (fun q hq => ?_) (fun a => ?_) (fun a ha => ?_)
  · rcases hq with hq | hq
    · exact .inr hq
    · exact .inl hq
  · simp only [Mem.set]
    by_cases h1 : a = s.next
    · subst h1
      simp [Val.cnt, hnew, hcn]; omega
    · by_cases h2 : a = c
      · subst h2
        simp [Val.cnt, hc, h1, Ne.symm h1]; omega
      · simp [Val.cnt, h1, h2, Ne.symm h1, Ne.symm h2]; omega
  · simp only [Mem.set]
    rw [ite_eq_right (by omega)]
    split
    · rfl
    · exact h.inv.fresh a (by omega)

/-! ## Calls -/

/-- Moving the arguments into the function. -/
theorem pass_ok {C : Ctx} (hC : C.Ok) (ys : List Nat) : ∀ {A B : Env} {s : St}, C.Fix A →
    Inv (C.conc A) s .moved → checkArgs C.G (ys.map (C.m + ·)) A = some B →
    ∃ s', St.pass (ys.map (C.b + ·)) s = .ok s' ∧ C.Fix B ∧ Inv (C.conc B) s' .moved ∧ s.n ≤ s'.n := by
  induction ys with
  | nil =>
    intro A B s hA h hc
    simp only [List.map_nil, checkArgs, Option.some.injEq] at hc
    subst hc
    exact ⟨s, rfl, hA, h, Nat.le_refl _⟩
  | cons y ys ih =>
    intro A B s _ h hc
    simp only [List.map_cons, checkArgs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨A1, i⟩, h1, A2, h2, h3⟩ := hc
    obtain ⟨rfl, henv, hfix⟩ := norm_fix h2
    obtain ⟨f1, a1, _, a2, a3, a4, _⟩ := takeVar_ok hC h h1
    have henv' := conc_ok hC henv
    rw [conc_append f1.len] at henv'
    have hinv := (a3 (s.vals (C.b + y)) fun c => by simp [Val.cnt]).declare a4 a1 henv'
    have := ih hfix (by rw [conc_append f1.len]; exact hinv) h3
    obtain ⟨s', b1, b2, b3, b4⟩ := this
    refine ⟨s', ?_, b2, b3, Nat.le_trans (Nat.le_succ _) b4⟩
    simp only [List.map_cons, St.pass, a2, need, Out.bind]
    exact b1

/-- What a call looks like from the inside. -/
def Ctx.call (C : Ctx) (O : Env) (F : Fn) (γ : List (List Spot)) : Ctx :=
  ⟨C.conc O, F.ghosts, fun g => C.spots (look γ g)⟩

theorem call_spots {C : Ctx} {O : Env} {F : Fn} {γ : List (List Spot)} (hO : C.m ≤ O.length) (l : List Spot) :
    C.spots (viaL (look γ) F.ghosts.length O.length l) = (C.call O F γ).spots l := by
  obtain ⟨k, hk⟩ : ∃ k, O.length = C.m + k := ⟨O.length - C.m, by omega⟩
  have : (C.conc O).length = C.b + k := by rw [conc_len, hk]; omega
  rw [hk, spots_viaL, ← this]
  rfl

/-- The caller's facts and the function's facts about a call are the same facts. -/
theorem call_conc {C : Ctx} {O : Env} {F : Fn} {γ : List (List Spot)} (hO : C.m ≤ O.length) (l : List Info) :
    C.conc (O ++ l.map (·.via (look γ) F.ghosts.length O.length)) = (C.call O F γ).conc (F.ghosts ++ l) := by
  rw [conc_append hO, List.map_map]
  simp only [Ctx.conc, Ctx.call, List.drop_left]
  congr 1
  refine List.map_congr_left fun i _ => ?_
  simp only [Function.comp, Ctx.info, Info.via]
  exact congrArg (fun l => (⟨i.ty, i.ok, l, i.out⟩ : Info)) (call_spots hO i.tgt)

theorem call_ok {C : Ctx} (hC : C.Ok) {O : Env} (hO : C.Fix O) (henv : EnvOk O) {F : Fn}
    {γ : List (List Spot)} (hg : ∀ i, i ∈ F.ghosts → i.ty.isMutRef = false) (hl : linkOk C.G O F γ = true) :
    (C.call O F γ).Ok := by
  have key : ∀ {g : Nat} {i : Info} {y : Spot}, F.ghosts[g]? = some i → y ∈ look γ g →
      ∃ j : Info, O[y.x]? = some j ∧ j.good = true ∧ (y.flat = false → j.ty.isMutRef = false →
        Cov j.tgt (viaL (look γ) F.ghosts.length O.length i.tgt) ∧ (i.ok = true →
          (C.m ≤ y.x ∨ j.ok = true) ∧ Cov (viaL (look γ) F.ghosts.length O.length i.tgt) j.tgt)) := by
    intro g i y h1 h2
    have := List.all_eq_true.mp hl g (List.mem_range.mpr (lookup_lt h1))
    simp only [h1] at this
    have := List.all_eq_true.mp this y h2
    split at this
    · cases this
    · rename_i j h3
      simp only [Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq, Bool.not_eq_true', cov_iff] at this
      refine ⟨j, h3, this.1, fun hy hm => ?_⟩
      have := this.2.resolve_left (by simp [hm, hy])
      exact ⟨this.1, fun hi => this.2.resolve_left (by simp [hi])⟩
  refine ⟨conc_ok hC henv, fun h => hg _ (List.mem_of_getElem? h), fun {g y} h1 h2 => ?_,
    fun {g i j y} h1 h2 hy h3 h4 => ?_, fun {g i j y} h1 h0 h2 hy h3 h4 => ?_⟩
  · refine conc_bor hC (l := look γ g) (fun e he => ?_) y h2
    obtain ⟨j, h3, h4, _⟩ := key (List.getElem?_eq_getElem h1) he
    exact ⟨j, h3, h4⟩
  · rw [← call_spots hO.len]
    obtain ⟨a, h5, ⟨h6, z, h7, rfl⟩ | ⟨v, h6, rfl⟩⟩ := spots_mem.mp h2
    · obtain ⟨k, h8, _, h9⟩ := key h1 h5
      simp only [sub_flat, Bool.or_eq_false_iff] at hy
      obtain ⟨_, g1, _⟩ := hC.good h6 h7
      rw [hO.get h6] at h8
      simp only [Ctx.call] at h3
      rw [sub_x, conc_old (lookup_lt g1)] at h3
      exact (hC.read h8 h7 hy.1 h3 h4).trans (conc_cov (h9 hy.2 (hC.ghost h8)).1)
    · obtain ⟨k, h8, _, h9⟩ := key h1 h5
      simp only [Ctx.call] at h3
      rw [conc_new, ← h6, h8, Option.map_some, Option.some.injEq] at h3
      subst h3
      exact conc_cov (h9 hy h4).1
  · rw [← call_spots hO.len]
    obtain ⟨a, h5, ⟨h6, z, h7, rfl⟩ | ⟨v, h6, rfl⟩⟩ := spots_mem.mp h2
    · obtain ⟨k, h8, _, h9⟩ := key h1 h5
      simp only [sub_flat, Bool.or_eq_false_iff] at hy
      obtain ⟨_, g1, _⟩ := hC.good h6 h7
      rw [hO.get h6] at h8
      simp only [Ctx.call] at h3
      rw [sub_x, conc_old (lookup_lt g1)] at h3
      obtain ⟨g2, g3⟩ := (h9 hy.2 (hC.ghost h8)).2 h0
      exact (conc_cov g3).trans (hC.write h8 (g2.resolve_left (by omega)) h7 hy.1 h3 h4)
    · obtain ⟨k, h8, _, h9⟩ := key h1 h5
      simp only [Ctx.call] at h3
      rw [conc_new, ← h6, h8, Option.map_some, Option.some.injEq] at h3
      subst h3
      exact conc_cov ((h9 hy h4).2 h0).2

/-! ## Statements -/

def Good (Δ : Env) (s : St) : Out St → Prop
  | .ok s' => Inv Δ s' .moved ∧ s.n ≤ s'.n
  | .fault => False
  | _ => True

theorem Good.weaken {Γ Δ : Env} {s : St} {r : Out St} (h : Good Γ s r) (hle : EnvLe Γ Δ) (hΔ : EnvOk Δ) :
    Good Δ s r := by
  cases r with
  | ok s' => exact ⟨h.1.weaken hle hΔ, h.2⟩
  | fault => exact h
  | _ => trivial

theorem block_ok {C : Ctx} (hC : C.Ok) {A B D : Env} {s : St} {r : Out St} (hA : C.Fix A)
    (h : Inv (C.conc A) s .moved) (hr : Good (C.conc B) s r) (hl : leave C.G B A.length = some D) :
    Good (C.conc D) s (r.bind fun s' => need (St.dropVars (s'.n - s.n) s')) := by
  cases r with
  | ok s' =>
    obtain ⟨h1, h3⟩ := hr
    obtain ⟨k, hk⟩ : ∃ k, A.length = C.m + k := ⟨A.length - C.m, by have := hA.len; omega⟩
    have hn : s.n = C.b + k := by rw [h.len, conc_len, hk]; omega
    obtain ⟨s'', h4, _, _, h5, h7⟩ := leave_ok hC h1 (hk ▸ hl) (hn ▸ h3)
    simp only [Out.bind, hn, h4, need]
    exact ⟨h5, by omega⟩
  | fault => exact hr
  | _ => trivial

theorem norm_ghosts {G Γ Δ : Env} (h : norm G Γ = some Δ) : Δ.take G.length = G := by
  obtain ⟨rfl, _, h⟩ := norm_fix h; exact h

/-- The checker never changes what is known about the ghosts. -/
theorem check_fix {fns : List Fn} {G : Env} (st : Stmt) : ∀ {A B : Env}, A.take G.length = G →
    check fns G A st = some B → B.take G.length = G := by
  induction st with
  | skip => intro A B hA h; simp only [check, Option.some.injEq] at h; exact h ▸ hA
  | seq a b iha ihb =>
    intro A B hA h
    simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨A1, h1, h2⟩ := h
    exact ihb (iha hA h1) h2
  | letv r =>
    intro A B _ h
    simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, h2⟩ := h
    split at h2
    · exact norm_ghosts h2
    · cases h2
  | decl t => intro A B _ h; exact norm_ghosts h
  | assign x y =>
    intro A B _ h
    simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, _, _, _, _, h2⟩ := h
    split at h2
    · exact norm_ghosts h2
    · cases h2
  | store pl f y | push pl f y =>
    intro A B _ h
    simp only [check, checkStore, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, _, _, _, _, h2⟩ := h
    split at h2
    · exact norm_ghosts h2
    · cases h2
  | block b _ =>
    intro A B _ h
    simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, h2⟩ := h
    exact norm_ghosts h2
  | ite c a b _ _ =>
    intro A B _ h
    simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, _, _, _, _, _, _, _, _, h2⟩ := h
    exact (joinEnv_ok h2).2.2.2
  | «while» c b _ =>
    intro A B _ h
    simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, h2⟩ := h
    exact (checkInt_use h2).2
  | call f ys =>
    intro A B _ h
    simp only [check, checkCall, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, _, _, _, _, _, _, _, _, h2⟩ := h
    split at h2
    · exact norm_ghosts h2
    · cases h2

theorem checkFn_ok {fns : List Fn} {F : Fn} (h : checkFn fns F = true) :
    (∀ i, i ∈ F.ghosts → i.ty.isMutRef = false) ∧ ∃ B D, check fns F.ghosts (F.ghosts ++ F.frame)
      (F.body.shift F.ghosts.length) = some B ∧ leave F.ghosts B (F.ghosts.length + 1) = some D ∧
      EnvLe D (F.ghosts ++ [F.ret]) := by
  simp only [checkFn, Bool.and_eq_true] at h
  refine ⟨fun i hi => by simpa using List.all_eq_true.mp h.1 i hi, ?_⟩
  have h2 := h.2
  split at h2
  · rename_i B hB
    split at h2
    · rename_i D hD
      exact ⟨B, D, hB, hD, envLe_iff h2⟩
    · cases h2
  · cases h2

/-- Every statement, inside any function. -/
theorem exec_ok {fns : List Fn} (hF : ∀ F, F ∈ fns → checkFn fns F = true) (fuel : Nat) :
    ∀ (st : Stmt) {C : Ctx} (_ : C.Ok) {A B : Env} {s : St}, C.Fix A → Inv (C.conc A) s .moved →
      check fns C.G A (st.shift C.m) = some B →
      Good (C.conc B) s (exec (fns.map (·.body)) fuel (st.shift C.b) s) := by
  induction fuel with
  | zero => intros; trivial
  | succ fuel ih =>
    intro st C hC A B s hA h hc
    cases st with
    | skip =>
      simp only [Stmt.shift, check, Option.some.injEq] at hc
      subst hc
      exact ⟨h, Nat.le_refl _⟩
    | seq a b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨A1, h1, h2⟩ := hc
      have ha := ih a hC hA h h1
      simp only [Stmt.shift, exec]
      cases hr : exec (fns.map (·.body)) fuel (a.shift C.b) s with
      | ok s' =>
        rw [hr] at ha
        obtain ⟨g1, g3⟩ := ha
        have hb := ih b hC (check_fix _ hA h1) g1 h2
        simp only [Out.bind]
        cases hr' : exec (fns.map (·.body)) fuel (b.shift C.b) s' with
        | ok s'' =>
          rw [hr'] at hb
          exact ⟨hb.1, Nat.le_trans g3 hb.2⟩
        | fault => rw [hr'] at hb; exact hb
        | _ => trivial
      | fault => rw [hr] at ha; exact ha
      | _ => trivial
    | letv r =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨A1, i⟩, h1, h2⟩ := hc
      split at h2
      case isFalse => cases h2
      rename_i hi
      obtain ⟨rfl, henv, _⟩ := norm_fix h2
      obtain ⟨f1, _, g1, g2⟩ := eval_ok hC hA h h1 hi
      have henv' := conc_ok hC henv
      rw [conc_append f1.len] at henv' ⊢
      simp only [Stmt.shift, exec]
      cases hr : eval (r.shift C.b) s with
      | ok p =>
        rw [hr] at g2
        obtain ⟨a1, a2, a3⟩ := g2
        exact ⟨a1.declare a2 g1 henv', by simp only [St.declare]; omega⟩
      | fault => rw [hr] at g2; exact g2
      | _ => trivial
    | decl t =>
      simp only [Stmt.shift, check] at hc
      obtain ⟨rfl, _⟩ := norm_some hc
      rw [conc_append hA.len]
      exact ⟨h.declareEmpty rfl, Nat.le_succ _⟩
    | assign x y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨A1, i⟩, h1, j, h3, A2, h2, h4⟩ := hc
      split at h4
      case isFalse => cases h4
      rename_i hcond
      simp only [Bool.and_eq_true, decide_eq_true_eq] at hcond
      obtain ⟨⟨_, hin⟩, hxi⟩ := hcond
      obtain ⟨rfl, henv, _⟩ := norm_fix h4
      obtain ⟨_, a1, _, a2, a3, a4, _⟩ := takeVar_ok hC h h1
      have hinv1 := a3 (s.vals (C.b + y)) fun c => by simp [Val.cnt]
      -- Either way, no usable pointer depends on `x` afterwards.
      have hk : EnvLe A1 A2 ∧ ∀ (b : Nat) (ib : Info), A2[b]? = some ib → ib.good = true → b ≠ C.m + x →
          ∀ e, e ∈ ib.tgt → e.x ≠ C.m + x := by
        obtain ⟨rfl, _⟩ := norm_some h2
        split
        · rename_i hm
          rw [ite_eq_left hm] at h2
          refine ⟨drop_le _ _, fun b ib hb hib _ e he hex => ?_⟩
          obtain ⟨k, k1, k2⟩ := (norm_some h2).2.bor hb hib e he
          obtain ⟨_, _, k3, _⟩ := drop_get k1 k2
          simp [hex] at k3
        · exact ⟨drop_le _ _, fun b ib hb hbo _ => killWrite_whole hb hbo⟩
      obtain ⟨heq, he2, f2⟩ := norm_fix h2
      rw [← heq] at he2 f2
      have hle := conc_le hC f2 hk.1
      have hinv := hinv1.weaken hle (conc_ok hC he2)
      have hx : C.b + x < s.n := by
        have h5 := hinv1.len
        rw [conc_len] at h5
        have h6 := lookup_lt h3; simp only [setVal_n] at h5 h6; omega
      have hheld := a4.weaken hinv1 hle (j := C.info (i.trim A2)) rfl (conc_keeps hC f2 (Keeps.trim _ _))
        (conc_bor hC (infoOk_iff hin).2)
      have henv' := conc_ok hC henv
      rw [conc_set] at henv' ⊢
      obtain ⟨m, b1, b2⟩ := hinv.put hheld (x := C.b + x) hx a1 (fun b ib hb hg hne => by
        rcases conc_cases hb with ⟨_, h2⟩ | ⟨v, j, rfl, h2, rfl⟩
        · exact old_ne hC h2 hg _
        · exact spots_ne hC (hk.2 _ j h2 hg (by omega))) (spots_ne hC (all_ne hxi)) henv'
      simp only [Stmt.shift, exec, a2, need, Out.bind, setVal_n, hx, ite_true, b1]
      exact ⟨b2, Nat.le_refl _⟩
    | store pl f y =>
      simp only [Stmt.shift, check] at hc
      obtain ⟨Γ1, i, b, x, ix, P, c0, u, a1, a2, a4⟩ := checkStore_ok hC (fun _ h => h) h hc
      obtain ⟨m, b1, b2⟩ := store_step a4 rfl
      simp only [Stmt.shift, exec, a1, need, Out.bind, a4.acc.load, b1]
      exact ⟨b2, Nat.le_refl _⟩
    | push pl f y =>
      simp only [Stmt.shift, check] at hc
      obtain ⟨Γ1, i, b, x, ix, P, c0, u, a1, a2, a4⟩ := checkStore_ok (want := .own) hC (fun _ h => h) h hc
      obtain ⟨c, xs, rfl, _, hm, hbuf⟩ := a4.acc.buf a4.inv
      simp only [Stmt.shift, exec, a1, need, Out.bind, hbuf]
      exact ⟨push_step a4 hm, Nat.le_refl _⟩
    | block b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨A1, h1, h2⟩ := hc
      simp only [Stmt.shift, exec]
      exact block_ok hC hA h (ih b hC hA h h1) h2
    | ite c a b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨A1, h1, X, h2, X', h3, Y, h4, Y', h5, h6⟩ := hc
      obtain ⟨f1, _, hinv, n, hn⟩ := checkInt_ok hC h h1
      obtain ⟨j1, j2, j3, j4⟩ := joinEnv_ok h6
      have ha := ih (.block a) (B := X') hC f1 hinv (by
        simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]; exact ⟨X, h2, h3⟩)
      have hb := ih (.block b) (B := Y') hC f1 hinv (by
        simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]; exact ⟨Y, h4, h5⟩)
      simp only [Stmt.shift] at ha hb
      simp only [Stmt.shift, exec, hn, need, Out.bind]
      split
      · exact ha.weaken (conc_le hC j4 j1) (conc_ok hC j3)
      · exact hb.weaken (conc_le hC j4 j2) (conc_ok hC j3)
    | «while» c b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨T, h1, h2⟩ := hc
      obtain ⟨g1, g2, fT, X, g3, g4⟩ := findInv_ok _ hA h1
      have hT : Inv (C.conc T) s .moved := by
        rcases g2 with rfl | g2
        · exact h
        · exact h.weaken (conc_le hC fT g1) (conc_ok hC g2)
      obtain ⟨f1, _, hinv, n, hn⟩ := checkInt_ok hC hT h2
      simp only [Stmt.shift, exec, hn, need, Out.bind]
      split
      case isFalse => exact ⟨hinv, Nat.le_refl _⟩
      have g3' := g3
      simp only [Option.bind_eq_some_iff] at g3
      obtain ⟨A1, a1, Y, a2, a3⟩ := g3
      obtain rfl : A1 = B := by rw [h2] at a1; exact (Option.some.inj a1).symm
      have hb := ih (.block (b)) (B := X) hC f1 hinv (by
        simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]; exact ⟨Y, a2, a3⟩)
      simp only [Stmt.shift] at hb
      cases hr : exec (fns.map (·.body)) fuel (.block (b.shift C.b)) s with
      | ok s' =>
        rw [hr] at hb
        obtain ⟨b1, b3⟩ := hb
        have hagain : check fns C.G T ((Stmt.while c b).shift C.m) = some A1 := by
          simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]
          refine ⟨T, ?_, h2⟩
          simp only [findInv, Option.bind_eq_bind, Option.bind_eq_some_iff]
          refine ⟨X, by simpa only [Option.bind_eq_some_iff] using g3', ?_⟩
          rw [ite_eq_left g4]
        have hTok : EnvOk (C.conc T) := hT.env
        have hw := ih (.while c b) hC fT (b1.weaken (conc_le hC fT (envLe_iff g4)) hTok) hagain
        simp only [Stmt.shift] at hw
        simp only
        cases hr' : exec (fns.map (·.body)) fuel (.while (C.b + c) (b.shift C.b)) s' with
        | ok s'' =>
          rw [hr'] at hw
          exact ⟨hw.1, Nat.le_trans b3 hw.2⟩
        | fault => rw [hr'] at hw; exact hw
        | _ => trivial
      | fault => rw [hr] at hb; exact hb
      | _ => trivial
    | call f ys =>
      simp only [Stmt.shift, check, checkCall, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨F, hf, A0, h1, A1, h2, O, h3, T, h4, h5⟩ := hc
      generalize hγ : (guess F A1 A.length).2 = γ at h4 h5
      split at h5
      case isFalse => cases h5
      rename_i hcond
      simp only [Bool.and_eq_true, decide_eq_true_eq] at hcond
      obtain ⟨⟨hlen, hle⟩, hlink⟩ := hcond
      obtain ⟨rfl, _, f0⟩ := norm_fix h1
      obtain ⟨hO, eO, fO⟩ := norm_fix h3
      rw [← hO] at eO fO
      have fO : C.Fix O := fO
      obtain ⟨rfl, eT, fT⟩ := norm_fix h4
      obtain ⟨rfl, eB, _⟩ := norm_fix h5
      obtain ⟨hg, D, D', d1, d2, d3⟩ := checkFn_ok (hF F (List.mem_of_getElem? hf))
      have hC2 := call_ok hC fO eO hg hlink
      -- The arguments move in.
      have hs0 : Inv (C.conc (A ++ [⟨F.ret.ty, false, [], false⟩])) (s.declare .moved) .moved := by
        rw [conc_append hA.len]; exact h.declareEmpty rfl
      obtain ⟨s1, p1, _, p3, p4⟩ := pass_ok hC ys f0 hs0 h2
      have hs1 := p3.weaken (conc_le hC fT (envLe_iff hle)) (conc_ok hC eT)
      rw [← hlen, call_conc fO.len] at hs1
      -- The body runs.
      have hn : (C.call O F γ).b = s.n := by
        rw [h.len, conc_len, ← hlen]; exact conc_len
      have hb := ih F.body hC2 (A := F.ghosts ++ F.frame) (B := D) (List.take_left ..) hs1 d1
      rw [hn] at hb
      simp only [Stmt.shift, exec, List.getElem?_map, hf, Option.map_some, p1, Out.bind]
      cases hr : exec (fns.map (·.body)) fuel (F.body.shift s.n) s1 with
      | ok s2 =>
        rw [hr] at hb
        obtain ⟨b1, b2⟩ := hb
        have p4' : s.n + 1 ≤ s1.n := p4
        -- Everything but the result is dropped.
        obtain ⟨s3, c1, c2, _, c4, c5⟩ := leave_ok hC2 (k := 1) b1 d2 (by rw [hn]; omega)
        rw [hn] at c1 c5
        simp only [c1, need]
        have hret : C.conc (O ++ [F.ret.via (look γ) F.ghosts.length A.length])
            = (C.call O F γ).conc (F.ghosts ++ [F.ret]) := by
          rw [← hlen]; exact call_conc fO.len [F.ret]
        refine ⟨?_, by omega⟩
        rw [hret]
        exact c4.weaken (conc_le hC2 (List.take_left ..) d3) (hret ▸ conc_ok hC eB)
      | fault => rw [hr] at hb; exact hb
      | _ => trivial

/-! ## The results -/

/-- The start of a program: no variables, and no caller. -/
def Ctx.main : Ctx := ⟨[], [], fun _ => []⟩

theorem main_ok : Ctx.main.Ok := by
  refine ⟨⟨?_, ?_, ?_⟩, ?_, ?_, ?_, ?_⟩ <;> intros <;> simp_all [Ctx.main]

theorem Place.shift_zero (pl : Place) : pl.shift 0 = pl := by cases pl <;> simp [Place.shift]

theorem Stmt.shift_zero (st : Stmt) : st.shift 0 = st := by
  induction st with
  | letv r => cases r <;> simp [Stmt.shift, Rhs.shift, Place.shift_zero]
  | _ => simp_all [Stmt.shift, Place.shift_zero]

theorem init_ok : Inv (Ctx.main.conc []) St.init .moved := by
  refine ⟨rfl, ⟨?_, ?_, ?_⟩, fun _ => rfl, fun _ _ => rfl, ?_, ?_, ?_⟩
  · intro x i h; simp [Ctx.main, Ctx.conc] at h
  · intro x i h; simp [Ctx.main, Ctx.conc] at h
  · intro x i h; simp [Ctx.main, Ctx.conc] at h
  · intro x i h; simp [Ctx.main, Ctx.conc] at h
  · intro x i h; simp [Ctx.main, Ctx.conc] at h
  · intro a b ia ib h; simp [Ctx.main, Ctx.conc] at h

theorem accepted_good {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) :
    Good [] St.init (exec (fns.map (·.body)) fuel (.block p) St.init) := by
  simp only [accepts, Bool.and_eq_true, Option.isSome_iff_exists] at h
  obtain ⟨hF, Δ, hΔ⟩ := h
  have hΔ' := hΔ
  simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hΔ'
  obtain ⟨X, _, h2⟩ := hΔ'
  obtain ⟨rfl, _⟩ := norm_some h2
  have := exec_ok (fun F hf => List.all_eq_true.mp hF F hf) fuel (.block p) main_ok (A := []) rfl init_ok
    (by rw [show Ctx.main.m = 0 from rfl, Stmt.shift_zero]; exact hΔ)
  rw [show Ctx.main.b = 0 from rfl, Stmt.shift_zero] at this
  simpa [Ctx.main, Ctx.conc] using this

/-- **Safety.** An accepted program never uses freed or moved memory, never follows a stale pointer,
and never frees a buffer twice. `fuel` limits how many steps are run, so this covers programs that
never finish too. -/
theorem accepted_never_faults {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) :
    exec (fns.map (·.body)) fuel (.block p) St.init ≠ .fault := by
  have hg := accepted_good h fuel
  intro hf
  rw [hf] at hg
  exact hg

/-- **No leaks.** When an accepted program finishes, no buffer is still allocated. -/
theorem accepted_never_leaks {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {s : St}
    (hs : exec (fns.map (·.body)) fuel (.block p) St.init = .ok s) (c : Nat) : s.mem c = false := by
  have hg := accepted_good h fuel
  rw [hs] at hg
  obtain ⟨h1, _⟩ := hg
  have hn : s.n = 0 := h1.len
  have h3 := h1.cnt c
  rw [hn] at h3
  simp only [sumN, Val.cnt] at h3
  cases hm : s.mem c with
  | false => rfl
  | true => rw [hm] at h3; simp at h3

end Kraken
