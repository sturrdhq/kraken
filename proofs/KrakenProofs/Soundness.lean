import KrakenProofs.Fields
/-!
# Accepted programs are memory safe

The two results to read are at the end of this file:

* `accepted_never_faults`: if the checker accepts a program, running it never faults.
* `accepted_never_leaks`: when an accepted program finishes, no buffer is still allocated.
-/

namespace Kraken

variable [Defs]

/-! ## Ending scopes -/

theorem envOk_append_dead {Γ D : Env} (h : EnvOk 0 Γ) (hD : ∀ i, i ∈ D → i.good = false) : EnvOk 0 (Γ ++ D) := by
  intro x j hx hj e he
  rw [List.getElem?_append] at hx
  split at hx
  · obtain ⟨h1, h2⟩ := h hx hj e he
    rw [goodAt_old (goodAt_lt h1)]; exact ⟨h1, h2⟩
  · rw [hD j (List.mem_of_getElem? hx)] at hj; cases hj

/-- The newest variable is a value that is held. -/
theorem hold_split {s : St} {n : Nat} (h : s.n = n + 1) : ({ s with n := n } : St).hold (s.vals n) = s := by
  obtain ⟨n', vals, slot, mem, next⟩ := s
  cases h
  simp only [St.hold, St.mk.injEq, and_true, true_and]
  funext y
  split
  · rename_i hy; rw [hy]
  · rfl

theorem dropVars_ok {Γ : Env} (hΓ : EnvOk 0 Γ) (k : Nat) : ∀ (D : Env) (s : St), D.length = k →
    (∀ i, i ∈ D → i.good = false ∧ i.quiet = true) → Inv s.n (Γ ++ D) s → ∃ s', St.dropVars k s = some s' ∧ Inv s'.n Γ s' := by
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
    have hD' : ∀ j, j ∈ D' → j.good = false ∧ j.quiet = true := fun j hj => hD j (List.mem_append_left _ hj)
    rw [← List.append_assoc] at h
    have hlen : s.n = (Γ ++ D').length + 1 := by have := h.len; simp only [List.length_append, List.length_singleton] at this ⊢; omega
    have hq := h.quiet get_last (hD i (List.mem_append_right _ (List.mem_singleton.mpr rfl))).2
    rw [← hold_split hlen] at h
    obtain ⟨m, h1, h2⟩ := h.dropHeld (k' := (Γ ++ D').length) (envOk_append_dead hΓ fun j hj => (hD' j hj).1) fun _ _ h => h
    obtain ⟨s', h3, h4⟩ := ih D' { s with n := (Γ ++ D').length, mem := m } hk' hD' h2
    refine ⟨s', ?_, h4⟩
    simp only [St.dropVars, hlen]
    rw [drop_of hq (show (s.vals (Γ ++ D').length).free s.mem = some m from h1), Option.bind_some]
    exact h3

theorem leave_norm {G Γ Δ : Env} {n : Nat} (h : leave G Γ n = some Δ) :
    norm G ((drop Γ fun y _ => decide (n ≤ y)).take n) = some Δ := (Option.ite_none_right_eq_some.mp h).2

theorem leave_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {k : Nat} (h : Inv s.n (C.conc A) s)
    (hl : leave C.G A (C.m + k) = some B) (hn : C.b + k ≤ s.n) :
    ∃ s', St.dropVars (s.n - (C.b + k)) s = some s' ∧ C.Fix B ∧ EnvOk 0 (C.conc B) ∧ Inv s'.n (C.conc B) s' ∧
      s'.n = C.b + k := by
  obtain ⟨hquiet, hl⟩ := Option.ite_none_right_eq_some.mp hl
  obtain ⟨rfl, henv, hf⟩ := norm_fix hl
  have hle := drop_le (g0 := C.m) A fun y _ => decide (C.m + k ≤ y)
  -- The ghosts are the same before and after.
  have hf' : C.Fix (drop A fun y _ => decide (C.m + k ≤ y)) := by
    unfold Ctx.Fix; rw [← hf, List.take_take, Nat.min_eq_left (Nat.le_add_right _ _)]
  have hlen := h.len
  rw [conc_len, hle.len] at hlen
  have hD : ∀ i, i ∈ (C.conc (drop A fun y _ => decide (C.m + k ≤ y))).drop (C.b + k) → i.good = false ∧ i.quiet = true := by
    intro i hi
    obtain ⟨y, hy⟩ := List.getElem?_of_mem hi
    rw [List.getElem?_drop, Nat.add_assoc, conc_new, Option.map_eq_some_iff] at hy
    obtain ⟨j, hj, rfl⟩ := hy
    refine ⟨?_, List.all_eq_true.mp hquiet j (List.mem_of_getElem? (i := y) (by rw [List.getElem?_drop, Nat.add_assoc]; exact hj))⟩
    cases hg : (C.info j).good with
    | false => rfl
    | true =>
      obtain ⟨_, _, h2, _⟩ := drop_get hj hg
      simp at h2
  have h1 : EnvOk 0 (C.conc ((drop A fun y _ => decide (C.m + k ≤ y)).take (C.m + k))) := conc_ok hC henv
  rw [conc_take] at h1 ⊢
  have h' := h.weaken (conc_le hC hf' hle) (by
    rw [← List.take_append_drop (C.b + k) (C.conc (drop A fun y _ => decide (C.m + k ≤ y)))]
    exact envOk_append_dead h1 fun i hi => (hD i hi).1)
  rw [← List.take_append_drop (C.b + k) (C.conc (drop A fun y _ => decide (C.m + k ≤ y)))] at h'
  have hcl : (C.conc (drop A fun y _ => decide (C.m + k ≤ y))).length = s.n := by rw [conc_len]; exact hlen.symm
  obtain ⟨s', g1, g2⟩ := dropVars_ok h1 (s.n - (C.b + k)) _ s (by simp [hcl]) hD h'
  exact ⟨s', g1, hf, h1, g2, by rw [g2.len]; simp [hcl]; omega⟩

/-! ## Joining paths, and loops -/

theorem envLe_iff {Γ Δ : Env} {g : Nat} (h : Γ.le g Δ = true) : EnvLe g Γ Δ := by
  simp only [Env.le, Bool.and_eq_true, beq_iff_eq] at h
  refine ⟨h.1, fun {x j} hj => ?_, fun {x j} hj hg => ?_⟩
  case refine_2 =>
    have hlt : x < Γ.length := h.1 ▸ lookup_lt hj
    have hx : Γ[x]? = some Γ[x] := List.getElem?_eq_getElem hlt
    have := List.all_eq_true.mp h.2 x (List.mem_range.mpr hlt)
    simp only [hx, hj, Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true'] at this
    exact ⟨_, hx, this.1.1.2.resolve_left (by simp [hg])⟩
  have hlt : x < Γ.length := h.1 ▸ lookup_lt hj
  have hx : Γ[x]? = some Γ[x] := List.getElem?_eq_getElem hlt
  refine ⟨_, hx, ?_⟩
  have := List.all_eq_true.mp h.2 x (List.mem_range.mpr hlt)
  simp only [hx, hj, Bool.and_eq_true, decide_eq_true_eq, Bool.or_eq_true, Bool.not_eq_true'] at this
  refine ⟨this.1.1.1, fun l hl => by simpa using List.all_eq_true.mp this.1.2 l hl, fun hg => ?_⟩
  refine (this.2.resolve_left (by simp [hg])).imp (fun h => ⟨h.1.1, h.1.2, h.2⟩) fun ⟨⟨h1, h2⟩, h4⟩ => ?_
  refine ⟨h1, fun hh => h2.resolve_left (by simp [hh]), fun e he => ?_⟩
  have := List.all_eq_true.mp h4 e he
  simp only [Bool.or_eq_true, List.any_eq_true, Bool.and_eq_true, Bool.not_eq_true', decide_eq_true_eq] at this
  exact this.imp id fun h => ⟨h.1, h.2.imp id .inl⟩

theorem joinEnv_ok {G Γ Δ Θ : Env} (h : joinEnv G Γ Δ = some Θ) :
    EnvLe G.length Γ Θ ∧ EnvLe G.length Δ Θ ∧ EnvOk G.length Θ ∧ Θ.take G.length = G := by
  simp only [joinEnv] at h
  split at h
  · rename_i hc
    obtain ⟨rfl, h1, h2⟩ := norm_fix h
    simp only [Bool.and_eq_true] at hc
    exact ⟨envLe_iff hc.1, envLe_iff hc.2, h1, h2⟩
  · cases h

theorem findInv_ok {G : Env} {body : Env → Option (Env × Exits)} (k : Nat) : ∀ {Γ Θ : Env} {X : Exits},
    Γ.take G.length = G → findInv G body k Γ = some (Θ, X) →
    EnvLe G.length Γ Θ ∧ (Θ = Γ ∨ EnvOk G.length Θ) ∧ Θ.take G.length = G ∧ ∃ Δ, body Θ = some (Δ, X) ∧ Δ.le G.length Θ = true := by
  induction k with
  | zero => intro _ _ _ _ h; cases h
  | succ k ih =>
    intro Γ Θ X hΓ h
    simp only [findInv, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨⟨Δ, Y⟩, h1, h2⟩ := h
    dsimp only at h2
    split at h2
    · rename_i hle
      cases h2
      exact ⟨EnvLe.refl _, .inl rfl, hΓ, Δ, h1, hle⟩
    · simp only [Option.bind_eq_some_iff] at h2
      obtain ⟨J, h3, h4⟩ := h2
      obtain ⟨g1, _, g3, g3'⟩ := joinEnv_ok h3
      obtain ⟨g4, g5, g6⟩ := ih g3' h4
      exact ⟨g1.trans g4, .inr (by rcases g5 with rfl | g5 <;> assumption), g6⟩

/-! ## Storing through a place -/

/-- What was made from a `&mut` and is now the caller's isn't forgotten: it is in `lent`. -/
theorem lend_le {g0 : Nat} (Γ : Env) (v : Nat) (g : Spot → Bool) : EnvLe g0 Γ (lend Γ v g) := by
  refine ⟨by simp [lend], fun {x j} hj => ?_, fun {x j} hj hg => ?_⟩
  case refine_2 =>
    simp only [lend, List.getElem?_mapIdx, Option.map_eq_some_iff] at hj
    obtain ⟨i, h1, rfl⟩ := hj
    exact ⟨i, h1, by split at hg <;> exact hg⟩
  simp only [lend, List.getElem?_mapIdx, Option.map_eq_some_iff] at hj
  obtain ⟨i, h1, rfl⟩ := hj
  refine ⟨i, h1, .inl (by split <;> rfl), fun l hl => by split <;> exact List.mem_append_left _ hl, fun hg => .inr ⟨?_, ?_, ?_⟩⟩
  · split at hg <;> exact hg
  · split <;> exact id
  · split
    case isFalse => exact Keeps.refl
    rename_i hv
    obtain rfl : x = v := by simpa using hv
    intro e he
    cases hc : (e.thru && g e) with
    | false => exact .inl ⟨e, List.mem_filter.mpr ⟨he, by simp [hc]⟩, e.covers_self⟩
    | true =>
      refine .inr ⟨by simp only [Bool.and_eq_true] at hc; exact hc.1, ?_⟩
      by_cases hx : e.x < Γ.length
      · refine .inr (.inr ⟨_, by simp only [lend, List.getElem?_mapIdx, List.getElem?_eq_getElem hx]; rfl, (e.f, e.mutable), ?_,
          List.prefix_refl _, id⟩)
        have : (e.f, e.mutable) ∈ ((i.tgt.filter fun e => e.thru && g e).filter (·.x == e.x)).map fun e => (e.f, e.mutable) :=
          List.mem_map.mpr ⟨e, List.mem_filter.mpr ⟨List.mem_filter.mpr ⟨he, hc⟩, by simp⟩, rfl⟩
        split <;> exact List.mem_append_right _ (by rw [h1]; exact this)
      · left
        unfold goodAt
        rw [List.getElem?_eq_none (by simpa [lend] using hx)]

theorem release_le {g0 : Nat} {G Γ Δ : Env} {m : Bool} {pl : Place} (h : release G Γ m pl = some Δ) : EnvLe g0 Γ Δ := by
  simp only [release, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, _, _, h⟩ := h
  simp only [Option.some.injEq] at h
  subst h
  split
  · exact lend_le _ _ _
  · exact .refl _

theorem cov_into {l l' : List Spot} (h : Cov l l') (y : Spot) : Cov (l.map y.into) (l'.map y.into) := by
  intro e he
  obtain ⟨a, h1, rfl⟩ := List.mem_map.mp he
  obtain ⟨a', h2, h3⟩ := h a h1
  refine ⟨_, List.mem_map.mpr ⟨a', h2, rfl⟩, ?_⟩
  obtain ⟨c1, c2, c3, c4, c5, c6⟩ := covers_iff.mp h3
  refine covers_iff.mpr ⟨c1, c2, c3, c4, ?_, c6⟩
  simp only [Spot.into]
  split
  · exact List.prefix_refl _
  · exact (List.prefix_append_right_inj _).mpr c5

/-- A value was stored at `a`. -/
theorem Ent.into {L : List Spot} {thr : Bool} {x : Nat} {P r ρ : List Step} {nr m : Bool} (h : Ent L thr x P r nr m)
    {a : Spot} (ha : a.In r ρ) (hb : bare a.f = a.f) : Ent (L.map a.into) thr x P ρ nr m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8, h9⟩ := h
  refine ⟨_, List.mem_map.mpr ⟨e, h1, rfl⟩, h2, h3, h4, h5, ?_, h8, h9⟩
  unfold Spot.In at ha
  simp only [Spot.into]
  split at ha
  · obtain ⟨z, rfl⟩ := ha
    rw [ite_eq_left (by assumption), bare_append, hb]; exact List.prefix_append _ _
  · rw [ite_eq_right (by assumption), ha, bare_append, hb]; exact (List.prefix_append_right_inj _).mpr h6

theorem absorb_get {Γ : Env} {l tg : List Spot} {y : Nat} {j : Info} (h : (absorb Γ l tg)[y]? = some j) :
    ∃ i : Info, Γ[y]? = some i ∧ i.ty = j.ty ∧ i.good = j.good ∧ i.ok = j.ok ∧ i.lent = j.lent ∧ i.gone = j.gone ∧
      Cov i.tgt j.tgt ∧ ∀ e, e ∈ l → e.thru = false → e.flat = false → e.x = y → Cov (tg.map e.into) j.tgt := by
  simp only [absorb, List.getElem?_mapIdx, Option.map_eq_some_iff] at h
  obtain ⟨i, h1, h2⟩ := h
  have hnew : ∀ e, e ∈ l → e.thru = false → e.flat = false → e.x = y →
      Cov (tg.map e.into) ((((roots l).filter (·.x == y)).flatMap fun e => tg.map e.into).map (·.cut i.ty)) :=
    fun e he h3 h4 h5 => Cov.trans (b := ((roots l).filter (·.x == y)).flatMap fun e => tg.map e.into)
      (.of_sub fun a ha => List.mem_flatMap.mpr
        ⟨e, List.mem_filter.mpr ⟨List.mem_filter.mpr ⟨he, by simp [h3, h4]⟩, by simp [h5]⟩, ha⟩) (.cut _ _)
  refine ⟨i, h1, ?_⟩
  split at h2
  · rename_i hc
    simp only [Bool.and_eq_true] at hc
    subst h2
    exact ⟨rfl, rfl, rfl, rfl, rfl, .of_sub fun _ h => h, fun e he h3 h4 h5 =>
      (hnew e he h3 h4 h5).trans (cov_iff.mp hc.2)⟩
  · subst h2
    refine ⟨rfl, rfl, rfl, rfl, rfl, .of_sub fun _ h => List.mem_append_left _ h, fun e he h3 h4 h5 => (hnew e he h3 h4 h5).trans fun a ha' => ?_⟩
    cases hc : i.tgt.any (·.covers a) with
    | true =>
      obtain ⟨b, h6, h7⟩ := List.any_eq_true.mp hc
      exact ⟨b, List.mem_append_left _ h6, h7⟩
    | false =>
      exact ⟨a, List.mem_append_right _ (List.mem_filter.mpr ⟨ha', by simp [hc]⟩), a.covers_self⟩

/-- What a stored value depends on is known at the place where it was stored. A function may only store behind
a ghost what its signature allows, and the caller has already counted that. -/
theorem absorb_conc {C : Ctx} (hC : C.Ok) {A : Env} {T tg : List Spot} {item : Bool}
    (hB : C.Fix (absorb A (T.map (·.aim true false item)) tg))
    (hmay : ∀ a, a ∈ T → a.thru = false → a.flat = false → a.x < C.m → ∃ k, C.G[a.x]? = some k ∧ k.ok = true)
    {e : Spot} (he : e ∈ C.spots T) (h1 : e.thru = false) (h2 : e.flat = false) (h3 : Clean e.f) {j : Info}
    (hj : (C.conc (absorb A (T.map (·.aim true false item)) tg))[e.x]? = some j) {thr nr m : Bool} {x : Nat}
    {P r ρ : List Step} (hd : Ent (C.spots tg) thr x P r nr m) (hin : (e.aim true false item).In r ρ) :
    Ent j.tgt thr x P ρ nr m := by
  obtain ⟨a, g1, g2⟩ := spots_mem.mp he
  have hmem : a.aim true false item ∈ T.map (·.aim true false item) := List.mem_map.mpr ⟨a, g1, rfl⟩
  rcases g2 with ⟨g3, y, g4, rfl⟩ | ⟨v, g3, rfl⟩
  · obtain ⟨b1, b2, b3, b4⟩ := over_false h1 h2
    obtain ⟨k, c1, c2⟩ := hmay a g1 b2 b4 g3
    obtain ⟨_, _, _, _, _, _, _, _, hc⟩ := absorb_get ((hB.get g3).trans c1)
    have hc := conc_cov (C := C) (hc _ hmem b2 (by simp [Spot.aim, b4]) rfl)
    rw [spots_into] at hc
    replace hj : C.O[y.x]? = some j := by rw [← conc_old (goodAt_lt (hC.good g3 g4))]; exact hj
    have hw := (cov_into hc y).trans (hC.write c1 c2 g4 b3 b1 hj)
    refine Ent.mono (Ent.into hd (a := (y.over a).aim true false item) hin h3.bare) ?_
    refine fun e' he' => hw e' ?_
    rw [List.map_map]
    refine (List.map_congr_left fun b _ => ?_) ▸ he'
    rcases Bool.eq_false_or_eq_true y.deep with hy | hy <;> rcases Bool.eq_false_or_eq_true a.deep with ha | ha <;>
      cases item <;> simp [Spot.into, Spot.aim, Spot.over, Spot.sub, hy, ha]
  · rw [conc_new, Option.map_eq_some_iff] at hj
    obtain ⟨j', c1, rfl⟩ := hj
    obtain ⟨_, _, _, _, _, _, _, _, hc⟩ := absorb_get c1
    have hc := conc_cov (C := C) (hc _ hmem h1 (by simpa [Spot.aim] using h2) g3)
    rw [spots_into] at hc
    exact Ent.mono (Ent.into hd (a := a.aim true false item) hin h3.bare) hc

theorem Into.fits_noRef {w : Into} {u t : Ty} (h : w.fits u t = true) (ht : t.noRef = false) : u.noRef = false := by
  have open_ : ∀ {e : Ty}, e.open = t → e.noRef = false := fun {e} h => by
    cases h9 : e.noRef with
    | false => rfl
    | true => rw [← h, noRef_open h9] at ht; cases ht
  cases w with
  | place => exact of_decide_eq_true h ▸ ht
  | _ =>
    cases u <;> simp only [Into.fits, decide_eq_true_eq, Bool.false_eq_true] at h
    first | exact (noRef_own _).trans (open_ h) | rfl

theorem Spot.In.of_deep {e : Spot} {ρ π : List Step} (h : e.deep = true) (h' : e.f <+: π) : e.In ρ π := by
  unfold Spot.In; rw [ite_eq_left h]; exact h'

theorem Into.fits_buffer {t t' : Ty} (h : Into.buffer.fits t t' = true) : ∃ e, t = .own e ∧ e.open = t' := by
  cases t <;> simp only [Into.fits, decide_eq_true_eq, Bool.false_eq_true] at h
  exact ⟨_, rfl, h⟩

theorem Into.fits_mutex {t t' : Ty} (h : Into.mutex.fits t t' = true) : ∃ e, t = .mutex e ∧ e.open = t' := by
  cases t <;> simp only [Into.fits, decide_eq_true_eq, Bool.false_eq_true] at h
  exact ⟨_, rfl, h⟩

/-- Everything that the ways to store have in common. `v` is the value, which `s` doesn't have any more. `old` is
what the checker says about the pointers in `u`, the value that was there. -/
structure Storing (C : Ctx) (B : Env) (Γ : Env) (i : Info) (s : St) (v : Val) (pl : Place) (w : Into) (l : Loc) (F : Trail)
    (T : List Spot) (u : Val) (t : Ty) (old : Option (List Spot)) : Prop where
  inv : Inv s.n (Γ ++ [i]) (s.hold v)
  len : s.n = Γ.length
  wt : v.wt false i.ty
  ty : w.fits t i.ty = true
  load : s.loadAt (w != .mutex) pl = some ⟨l, F, u⟩
  reach : Reach s.n (Γ ++ [i]) (s.hold v) (w != .mutex) [] l F T t
  at_ : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)
  uwt : u.wt false t
  good : i.good = true
  size : (C.conc B).length = Γ.length
  get : ∀ {b : Nat} {j : Info}, (C.conc B)[b]? = some j → ∃ i : Info, Γ[b]? = some i ∧ i.ty = j.ty ∧ i.good = j.good ∧
    i.ok = j.ok ∧ i.lent = j.lent ∧ i.gone = j.gone ∧ Cov i.tgt j.tgt
  was : ∀ {L}, old = some L → ∀ {r q}, u.get r = some (.ptr q) → ∀ thr x P,
    Dep (Γ ++ [i]) q l.root (l.path ++ r) thr x P → Ent (C.spots L) thr x P r q.to.noRef q.mutable
  dep : ∀ {r q}, v.get r = some (.ptr q) → ∀ thr x P, Dep (Γ ++ [i]) q Γ.length r thr x P →
    Dep (C.conc B) q l.root (l.path ++ (w.path ++ r)) thr x P

theorem checkStore_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {pl : Place} {y : Nat} {w : Into} {t : Ty}
    {old : Option (List Spot)} (h : Inv s.n (C.conc A) s)
    (hc : checkStore C.G A (pl.shift C.m) (C.m + y) w = some (B, t, old)) :
    C.Fix B ∧ EnvOk 0 (C.conc B) ∧ s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧
      ∃ Γ i l F T u, Storing C B Γ i (s.setVal (C.b + y) .moved) (s.vals (C.b + y)) (pl.shift C.b) w l F T u t old := by
  simp only [checkStore, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨A1, h1, A2, h2, ⟨A3, t', T⟩, h3, ⟨A4, i⟩, h4, A5, h5, h6⟩ := hc
  dsimp only at h4 h5 h6
  obtain ⟨hcond, h7⟩ := Option.ite_none_right_eq_some.mp h6
  obtain ⟨_, hB, h7⟩ := Option.bind_eq_some_iff.mp h7
  cases h7
  simp only [Bool.and_eq_true] at hcond
  obtain ⟨⟨hty, hpl⟩, hmay⟩ := hcond
  replace hpl := of_decide_eq_true hpl
  obtain ⟨rfl, hok⟩ := grab_some h4
  obtain ⟨rfl, _, f4⟩ := norm_fix h5
  obtain ⟨rfl, eB, fB⟩ := norm_fix hB
  obtain ⟨_, _, A1', i0, _, l1, _, _, _, rfl, t1, inv1⟩ := takeVar_ok hC h h1
  have hlr := release_le (g0 := C.m) h2
  have hlen : A5.length = A.length := by
    have h7 := usePlace_len h3
    have h8 := hlr.len
    have h9 := l1.len
    simp only [List.length_append, List.length_set, List.length_singleton] at h7 h8
    omega
  have hsn : s.n = (C.conc A5).length := by rw [h.len, conc_len, conc_len, hlen]
  have hx : C.b + pl.x < s.n := by
    simp only [Place.shift] at hpl
    rw [hsn, conc_len]; omega
  have hold : ∀ {x : Nat}, x < s.n → ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals x =
      (s.setVal (C.b + y) .moved).vals x := fun {x} hx => ite_eq_right (Nat.ne_of_lt hx)
  obtain ⟨g1, g2, g3, inv, l, F, u, hl, hat, hu, hr⟩ := usePlace_ok (s0 := s.setVal (C.b + y) .moved) hC inv1 hlr
    (fun l hl => by
      unfold St.load
      rw [hold hl]
      simp only [hold_n, setVal_n, hold_mem, hold_slot, hl, Nat.lt_succ_of_lt hl, true_and]) rfl hx h3
  have hcA : C.conc (A5 ++ [i]) = C.conc A5 ++ [C.info i] := conc_append (Ctx.Fix.len f4) _
  have hwas := fun L (hL : content (A5 ++ [i]) t T = some L) r q (hq : u.get r = some (.ptr q)) =>
    (hr.stored hC g1 inv hL hat hu hq).2
  rw [hcA] at inv hr hwas
  have hlast : (C.conc A5 ++ [C.info i])[(C.conc A5).length]? = some (C.info i) := get_last
  have hvl : ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals (C.conc A5).length = s.vals (C.b + y) := by
    rw [← hsn]; exact ite_eq_left rfl
  have hwt := inv.wt hlast (good_of_ok hok) (inv.here hlast hok)
  rw [hvl] at hwt
  refine ⟨fB, conc_ok hC eB, t1, C.conc A5, C.info i, l, F, C.spots T, u, inv, hsn, hwt, hty, hl, hr, ?_, hu, good_of_ok hok, ?_, ?_,
    fun {L} hL {r q} hq => hwas L hL r q hq, ?_⟩
  · rw [← hold hr.lt]; exact hat
  · rw [conc_len, conc_len]; simp [absorb]
  · intro b j hj
    rcases conc_cases hj with ⟨c1, c2⟩ | ⟨v, k, rfl, c2, rfl⟩
    · exact ⟨j, by rw [conc_old c1]; exact c2, rfl, rfl, rfl, rfl, rfl, .of_sub fun _ h => h⟩
    · obtain ⟨k', c3, c4, c5, c6, c7, c9, c8, _⟩ := absorb_get c2
      exact ⟨C.info k', by rw [conc_new, c3]; rfl, c4, c5, c6, c7, c9, conc_cov c8⟩
  · intro r q hq thr x P hd
    have ht : t.noRef = false := Into.fits_noRef hty (refAt_ptr hwt hq).noRef
    obtain ⟨e, e1, e2, e3, e4, e5, _, e6, _⟩ := hr.dep
    have hf : e.flat = false := by
      cases hf : e.flat with
      | false => rfl
      | true => rw [e6 hf] at ht; cases ht
    have hlt : l.root < (C.conc (absorb A5 (T.map (·.aim true false (w == .mutex))) (under w.path i.tgt))).length := by
      have := hr.lt; rw [hsn, conc_len] at this; rw [conc_len]; simpa [absorb] using this
    refine ⟨_, List.getElem?_eq_getElem hlt, ?_⟩
    refine absorb_conc hC fB (fun a a1 a2 a3 a4 => ?_) e1 e2 hf e5 (by rw [e3]; exact List.getElem?_eq_getElem hlt)
      (ent_under (f := w.path) (by cases w <;> simp [Into.path]) (dep_last.mp hd)) ?_
    · have := List.all_eq_true.mp hmay a (List.mem_filter.mpr ⟨a1, by simp [a2, a3]⟩)
      simp only [Bool.or_eq_true, decide_eq_true_eq] at this
      obtain ⟨k, hk⟩ := Option.isSome_iff_exists.mp (this.resolve_left (by have : a.x < C.G.length := a4; omega))
      exact ⟨k, live_some hk⟩
    · cases w with
      | place | buffer =>
        unfold Spot.In; unfold Spot.Fits at e4
        split at e4
        · rename_i hd; simp only [Spot.aim, hd, Bool.true_or, ite_true]; exact e4.trans (List.prefix_append _ _)
        · rename_i hd; simp [Spot.aim, hd, e4]
      | mutex => exact Spot.In.of_deep (by simp [Spot.aim]) (e4.pre.trans (List.prefix_append _ _))

/-- The old value is freed, and the new one takes its place. -/
theorem Storing.store {C : Ctx} {B Γ : Env} {i : Info} {s : St} {v : Val} {pl : Place} {l : Loc} {F : Trail}
    {T : List Spot} {u : Val} {t : Ty} {old : Option (List Spot)} (h : Storing C B Γ i s v pl .place l F T u t old)
    (henv : EnvOk 0 (C.conc B)) : ∃ m, u.free s.mem = some m ∧ Inv s.n (C.conc B) { s.write l v with mem := m } := by
  have hv : v.wt false t := of_decide_eq_true h.ty ▸ h.wt
  have hc : ∀ c, sumN s.n (fun x => (s.vals x).cnt c) + v.cnt c = if s.mem c then 1 else 0 := fun c => by
    rw [← hold_cnt]; exact h.inv.cnt c
  obtain ⟨m, h1, h2, h3⟩ := free_exact u s.mem (fun c => sumN s.n (fun x => (s.vals x).cnt c) + v.cnt c - u.cnt c)
    (fun c => by
      have h4 := hc c
      have h5 := cnt_at c h.at_
      have h6 := le_sumN (fun x => (s.vals x).cnt c) h.reach.lt
      omega)
  refine ⟨m, h1, h.inv.write (nx := s.next) (Nat.le_of_eq h.len) henv h.size h.get h.reach.room h.at_ h.uwt hv
    (fun r b0 ρ0 => b0 = Γ.length ∧ ρ0 = r) (fun r q hq => ⟨Γ.length, r, ⟨rfl, rfl⟩, ?_, .inl rfl, fun thr x P hd => ?_⟩)
    (fun r r' b0 ρ0 h4 h5 => h4.2.symm.trans h5.2) (fun c => ?_) (fun c hc' => h3 c (h.inv.fresh c hc')) (Nat.le_refl _)⟩
  · refine (live_hold h.len).mpr (.inr ⟨rfl, ?_, hq⟩)
    exact h.good
  · simpa [Into.path] using h.dep hq thr x P hd
  · have h4 := hc c
    have h5 := h2 c
    have h6 := cnt_at c h.at_
    have h7 := le_sumN (fun x => (s.vals x).cnt c) h.reach.lt
    omega

/-- The value becomes the last item of a new buffer that replaces the old one. -/
theorem Storing.push {C : Ctx} {B Γ : Env} {i : Info} {s : St} {v : Val} {pl : Place} {l : Loc} {F : Trail}
    {T : List Spot} {t' : Ty} {c : Nat} {xs : Val} {t : Ty} {old : Option (List Spot)}
    (h : Storing C B Γ i s v pl .buffer l F T (.own c t' xs) t old)
    (henv : EnvOk 0 (C.conc B)) (hm : s.mem c = true) :
    Inv s.n (C.conc B) { s.write l (.own s.next t' (xs.add v)) with
      mem := (s.mem.set c false).set s.next true, next := s.next + 1 } := by
  obtain ⟨e, hty, he⟩ := Into.fits_buffer h.ty
  have hw := h.uwt
  rw [hty] at hw
  simp only [Val.wt] at hw
  obtain ⟨rfl, hxs⟩ := hw
  obtain ⟨hadd, hcnt, hget⟩ := add_ok hxs (he ▸ h.wt)
  have hnew : s.mem s.next = false := h.inv.fresh _ (Nat.le_refl _)
  have hcn : c ≠ s.next := by rintro rfl; rw [hnew] at hm; cases hm
  have hlt := h.reach.lt
  have hln : l.root ≠ Γ.length := by have := h.len; omega
  refine h.inv.write (u := .own c t' xs) (Nat.le_of_eq h.len) henv h.size h.get h.reach.room h.at_ h.uwt
    (by rw [hty]; exact ⟨rfl, hadd⟩)
    (fun r b0 ρ0 => (r = .inn :: (itemPath xs.count ++ ρ0) ∧ b0 = Γ.length) ∨
      ∃ r', r = .inn :: r' ∧ b0 = l.root ∧ ρ0 = l.path ++ .inn :: r')
    (fun r q hq => ?_) (fun r r' b0 ρ0 h4 h5 => ?_) (fun a => ?_) (fun a ha => ?_) (Nat.le_succ _)
  · obtain ⟨r, rfl, hq⟩ : ∃ r', r = .inn :: r' ∧ (xs.add v).get r' = some (.ptr q) := by
      rcases r with _ | ⟨a, r⟩
      · cases hq
      · cases a <;> simp only [Val.get, reduceCtorEq] at hq; exact ⟨r, rfl, hq⟩
    rcases hget r q hq with ⟨r', rfl, hq'⟩ | hq'
    · refine ⟨Γ.length, r', .inl ⟨rfl, rfl⟩, (live_hold h.len).mpr (.inr ⟨rfl, h.good, hq'⟩), .inl rfl, fun thr x P hd => ?_⟩
      obtain ⟨j, h1, h2⟩ := h.dep hq' thr x P hd
      exact ⟨j, h1, h2.same (by simp [Into.path])⟩
    · have hl : Live (Γ ++ [i]) (s.hold v) q l.root (l.path ++ .inn :: r) := by
        refine ⟨h.reach.good, ?_⟩
        rw [show (s.hold v).vals l.root = s.vals l.root from ite_eq_right (Nat.ne_of_lt hlt), get_append, at_get h.at_]
        exact hq'
      refine ⟨l.root, _, .inr ⟨r, rfl, rfl, rfl⟩, hl, .inr ⟨rfl, List.prefix_append _ _⟩, fun thr x P hd => ?_⟩
      have hlB : l.root < (C.conc B).length := by rw [h.size, ← h.len]; exact hlt
      obtain ⟨j, h1, _, _, _, _, _, h2⟩ := h.get (List.getElem?_eq_getElem hlB)
      obtain ⟨j', h3, h4⟩ := (dep_old (h.len ▸ hlt)).mp hd
      rw [h1] at h3; cases h3
      exact ⟨_, List.getElem?_eq_getElem hlB, h4.mono h2⟩
  · rcases h4 with ⟨rfl, h4⟩ | ⟨r1, rfl, h4, h6⟩ <;> rcases h5 with ⟨rfl, h5⟩ | ⟨r2, rfl, h5, h7⟩
    · rfl
    · exact absurd (h5.symm.trans h4) hln
    · exact absurd (h4.symm.trans h5) hln
    · rw [h6] at h7; simpa using h7
  · simp only [Mem.set]
    by_cases h1 : a = s.next
    · subst h1
      simp [Val.cnt, hcnt, hnew, hcn]; omega
    · by_cases h2 : a = c
      · subst h2
        simp [Val.cnt, hcnt, hm, h1, Ne.symm h1]; omega
      · simp [Val.cnt, hcnt, h1, h2, Ne.symm h1, Ne.symm h2]
  · simp only [Mem.set]
    rw [ite_eq_right (by omega)]
    split
    · rfl
    · exact h.inv.fresh a (by simp only [hold_next]; omega)

/-- The new value takes the place of the old one, which is held now. -/
theorem Storing.swap {C : Ctx} {B Γ : Env} {i : Info} {s : St} {v : Val} {pl : Place} {l : Loc} {F : Trail}
    {T L : List Spot} {u : Val} {t : Ty} (h : Storing C B Γ i s v pl .place l F T u t (some L))
    (henv : EnvOk 0 (C.conc B ++ [.new t (C.spots L)])) :
    Inv s.n (C.conc B ++ [.new t (C.spots L)]) ((s.write l v).hold u) :=
  h.inv.swap (Nat.le_of_eq h.len) h.good henv h.size h.get h.reach.room h.at_ h.uwt (of_decide_eq_true h.ty ▸ h.wt)
    rfl rfl rfl (fun r q hq thr x P hd => by simpa [Into.path] using h.dep hq thr x P hd) fun _ _ hq => h.was rfl hq

/-- The value goes into the mutex, if that is locked. -/
theorem Storing.unlock {C : Ctx} {B Γ : Env} {i : Info} {s : St} {v : Val} {pl : Place} {l : Loc} {F : Trail}
    {T : List Spot} {u : Val} {t : Ty} {old : Option (List Spot)} (h : Storing C B Γ i s v pl .mutex l F T u t old)
    (henv : EnvOk 0 (C.conc B)) : ∃ t' xs, u = .mutex t' xs ∧
      (xs = .nil → Inv s.n (C.conc B) (s.write l (.mutex t' (.cons v .nil)))) := by
  obtain ⟨e, rfl, he⟩ := Into.fits_mutex h.ty
  have hw := h.uwt
  cases u <;> simp only [Val.wt] at hw
  rename_i t' xs
  obtain ⟨rfl, _⟩ := hw
  refine ⟨t', xs, rfl, ?_⟩
  rintro rfl
  refine h.inv.write (w := .mutex t' (.cons v .nil)) (nx := s.next) (m' := s.mem)
    (Nat.le_of_eq h.len) henv h.size h.get (h.reach.mutex h.inv) h.at_ h.uwt
    ⟨rfl, he ▸ h.wt, trivial⟩ (fun r b0 ρ0 => b0 = Γ.length ∧ r = .lock :: .hd :: ρ0) (fun r q hq => ?_)
    (fun r r' b0 ρ0 h4 h5 => h4.2.trans h5.2.symm) (fun c => by simp only [Val.cnt]; omega) h.inv.fresh (Nat.le_refl _)
  obtain ⟨r', rfl, hq'⟩ : ∃ r', r = .lock :: .hd :: r' ∧ v.get r' = some (.ptr q) := by
    rcases r with _ | ⟨a, _ | ⟨b, r⟩⟩
    · cases hq
    · cases a <;> cases hq
    · cases a <;> cases b <;> simp only [Val.get, reduceCtorEq] at hq
      · exact ⟨r, rfl, hq⟩
      · cases r with
        | nil => cases hq
        | cons c r => cases c <;> cases hq
  exact ⟨Γ.length, r', ⟨rfl, rfl⟩, (live_hold h.len).mpr (.inr ⟨rfl, h.good, hq'⟩), .inl rfl,
    fun thr x P hd => by simpa [Into.path] using h.dep hq' thr x P hd⟩

/-- The value goes into a mutex that other tasks can reach. -/
theorem checkUnlock_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {pl : Place} {y : Nat} (h : Inv s.n (C.conc A) s)
    (hc : checkUnlock C.G A (pl.shift C.m) (C.m + y) = some B) :
    C.Fix B ∧ EnvOk 0 (C.conc B) ∧ s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧
      ∃ l F t k v m, (s.setVal (C.b + y) .moved).loadAt false (pl.shift C.b) = some ⟨l, F, .cell t k⟩ ∧
        s.send (C.b + y) = some (v, { s.setVal (C.b + y) .moved with mem := m }) ∧ v.wt false t.open ∧ t.open.noRef = true ∧
        Inv s.n (C.conc B) { s.setVal (C.b + y) .moved with mem := m } := by
  simp only [checkUnlock, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨A1, h1, ⟨A3, t, T⟩, h3, ⟨A4, i⟩, h4, A5, h5, h6⟩ := hc
  dsimp only at h4 h5 h6
  split at h6
  case h_2 => cases h6
  rename_i e
  obtain ⟨hcond, hB⟩ := Option.ite_none_right_eq_some.mp h6
  cases hB
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hcond
  obtain ⟨⟨hty, hnr⟩, hpl⟩ := hcond
  obtain ⟨rfl, hok⟩ := grab_some h4
  obtain ⟨rfl, e4, f4⟩ := norm_fix h5
  obtain ⟨_, _, A1', i0, _, l1, _, _, _, rfl, t1, inv1⟩ := takeVar_ok hC h h1
  have hlen : B.length = A.length := by
    have h7 := usePlace_len h3
    have h9 := l1.len
    simp only [List.length_append, List.length_set, List.length_singleton] at h7
    omega
  have hsn : s.n = (C.conc B).length := by rw [h.len, conc_len, conc_len, hlen]
  have hx : C.b + pl.x < s.n := by
    simp only [Place.shift] at hpl
    rw [hsn, conc_len]; omega
  obtain ⟨g1, g2, g3, inv, l, F, u, hl, hat, hu, hr⟩ := usePlace_ok (s0 := s.setVal (C.b + y) .moved) hC inv1 (.refl _)
    (fun l hl => by
      unfold St.load
      rw [show ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals l.root = _ from ite_eq_right (Nat.ne_of_lt hl)]
      simp only [hold_n, setVal_n, hold_mem, hold_slot, hl, Nat.lt_succ_of_lt hl, true_and]) rfl hx h3
  rw [conc_append (Ctx.Fix.len f4)] at inv
  have hlast : (C.conc B ++ [C.info i])[(C.conc B).length]? = some (C.info i) := get_last
  have hwt := inv.wt hlast (good_of_ok hok) (inv.here hlast hok)
  rw [show ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals (C.conc B).length = s.vals (C.b + y) by
    rw [← hsn]; exact ite_eq_left rfl] at hwt
  replace hwt : (s.vals (C.b + y)).wt false i.ty := hwt
  cases u <;> simp only [Val.wt] at hu
  subst hu
  obtain ⟨m, h7, h8⟩ := inv.dropHeld (k' := s.n) (conc_ok hC e4) fun _ h _ => h
  refine ⟨f4, conc_ok hC e4, t1, l, F, _, _, s.vals (C.b + y), m, hl, ?_, hty ▸ hwt, hty ▸ hnr, h8⟩
  simp only [St.send, t1, Option.bind_some, canSend_ok hwt hnr, ite_true]
  rw [show (s.vals (C.b + y)).free (s.setVal (C.b + y) .moved).mem = some m from h7]
  rfl

/-- The arguments of a new task are given away. -/
theorem checkSend_ok {C : Ctx} (hC : C.Ok) (ys : List Nat) : ∀ {ps : List Info} {A B : Env} {s : St}, C.Fix A → EnvOk 0 (C.conc A) →
    Inv s.n (C.conc A) s → checkSend C.G (ys.map (C.m + ·)) ps A = some B →
    ∃ vs s', s.sendAll (ys.map (C.b + ·)) = some (vs, s') ∧ ArgsOk vs ps ∧ C.Fix B ∧ EnvOk 0 (C.conc B) ∧ s'.n = s.n ∧
      Inv s'.n (C.conc B) s' := by
  induction ys with
  | nil =>
    intro ps A B s hA eA h hc
    cases ps <;> simp only [List.map_nil, checkSend, Option.some.injEq, reduceCtorEq] at hc
    subst hc
    exact ⟨[], s, rfl, trivial, hA, eA, rfl, h⟩
  | cons y ys ih =>
    intro ps A B s hA _ h hc
    cases ps <;> simp only [List.map_cons, checkSend, Option.bind_eq_bind, Option.bind_eq_some_iff, reduceCtorEq] at hc
    obtain ⟨⟨A1, t⟩, h1, h2⟩ := hc
    dsimp only at h2
    split at h2
    case isFalse => cases h2
    rename_i ht
    subst ht
    obtain ⟨g1, e1, _, hnr, _, v, s1, t1, hw, hn, inv⟩ := giveAway_ok hC hA h h1
    obtain ⟨vs, s', b1, b2, b3, b4, b5, b6⟩ := ih g1 e1 (hn.symm ▸ inv) h2
    refine ⟨v :: vs, s', ?_, ⟨hw, hnr, b2⟩, b3, b4, b5.trans hn, b6⟩
    simp only [List.map_cons, St.sendAll, t1, Option.bind_some, b1, Option.map_some]

/-! ## Calls -/

/-- Moving the arguments into the function. -/
theorem pass_ok {C : Ctx} (hC : C.Ok) (ys : List Nat) : ∀ {A B : Env} {s : St}, C.Fix A → EnvOk 0 (C.conc A) →
    Inv s.n (C.conc A) s → checkArgs C.G (ys.map (C.m + ·)) A = some B →
    ∃ s', St.pass (ys.map (C.b + ·)) s = .ok s' ∧ Inv s'.n (C.conc B) s' ∧ s.n ≤ s'.n := by
  induction ys with
  | nil =>
    intro A B s _ _ h hc
    simp only [List.map_nil, checkArgs, Option.some.injEq] at hc
    subst hc
    exact ⟨s, rfl, h, Nat.le_refl _⟩
  | cons y ys ih =>
    intro A B s hA _ h hc
    simp only [List.map_cons, checkArgs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, A1, h3, h4⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    obtain ⟨⟨f1, e1⟩, _, f3, f4⟩ := give_ok hC g1 h3
    have a2 := inv.reshape (w := s.vals (C.b + y)) (j := .new i.ty _) (m' := s.mem) (nx := s.next) (Nat.le_of_eq hn)
      (good_of_ok hok) rfl hw f3 (fun _ => rfl) h.fresh (Nat.le_refl _) Eq (fun r q hq => ⟨r, rfl, hq, fun _ _ _ hd =>
        ent_part (f := []) rfl hd (refAt_ptr hw hq) (ptr_plain hw hq)⟩) fun h1 h2 => h1.trans h2.symm
    rw [← f4] at a2
    obtain ⟨s', b1, b2, b3⟩ := ih (s := (s.setVal (C.b + y) .moved).declare (s.vals (C.b + y))) f1 e1
      (a2.declare (Nat.le_refl _) e1) h4
    refine ⟨s', ?_, b2, Nat.le_trans (Nat.le_succ _) b3⟩
    simp only [List.map_cons, St.pass, t1, need, Out.bind]
    exact b1

/-- What a call looks like from the inside. -/
def Ctx.call (C : Ctx) (O : Env) (F : Fn) (γ : List (List Spot)) : Ctx :=
  ⟨C.conc O, F.ghosts, fun g => C.spots (look γ g)⟩

theorem call_spots {C : Ctx} {O : Env} {F : Fn} {γ : List (List Spot)} (hO : C.m ≤ O.length) (l : List Spot) :
    C.spots (instL (look γ) F.ghosts.length O.length l) = (C.call O F γ).spots l := by
  obtain ⟨k, hk⟩ : ∃ k, O.length = C.m + k := ⟨O.length - C.m, by omega⟩
  have : (C.conc O).length = C.b + k := by rw [conc_len, hk]; omega
  rw [hk, spots_instL, ← this]
  rfl

/-- The caller's facts and the function's facts about a call are the same facts. -/
theorem call_conc {C : Ctx} {O : Env} {F : Fn} {γ : List (List Spot)} (hO : C.m ≤ O.length) (l : List Info) :
    C.conc (O ++ l.map (·.inst (look γ) F.ghosts.length O.length)) = (C.call O F γ).conc (F.ghosts ++ l) := by
  rw [conc_append hO, List.map_map]
  simp only [Ctx.conc, Ctx.call, List.drop_left]
  congr 1
  refine List.map_congr_left fun i _ => ?_
  simp only [Function.comp, Ctx.info, Info.inst]
  exact congrArg (fun l => (⟨i.ty, i.ok, l, i.out, i.lent, i.gone⟩ : Info)) (call_spots hO i.tgt)

theorem part_append {t : Ty} {f g : List Step} : t.part (f ++ g) = (t.part f).bind (·.part g) := by
  induction f generalizing t with
  | nil => simp [Ty.part]
  | cons s f ih => cases t <;> cases s <;> simp only [List.cons_append, Ty.part, Option.bind_none, ih]

theorem holds_iff {e : Spot} {T t : Ty} : e.holds T t = true ↔ ∃ u, T.part e.f = some u ∧
    (e.deep = false → u = t) ∧ (t.noRef = false → u.noRef = false) ∧ (t.plain = false → u.plain = false) := by
  refine ⟨holds_part, fun ⟨u, h1, h2, h3, h4⟩ => ?_⟩
  unfold Spot.holds
  rw [h1]
  dsimp only
  split
  · cases h5 : u.noRef <;> cases h6 : t.noRef <;> cases h7 : u.plain <;> cases h8 : t.plain <;> simp_all
  · rename_i hd; simpa using h2 (by simpa using hd)

/-- A place in a place. -/
theorem holds_over {y a : Spot} {T K t : Ty} (hy : y.holds T K = true) (ha : a.holds K t = true) :
    (y.over a).holds T t = true := by
  obtain ⟨u, h1, h2, h3, h4⟩ := holds_iff.mp hy
  obtain ⟨w, g1, g2, g3, g4⟩ := holds_iff.mp ha
  have k1 : t.noRef = false → K.noRef = false := fun h => by
    cases hK : K.noRef with
    | false => rfl
    | true => have := at_noRef (part_at g1) hK; rw [g3 h] at this; cases this
  have k2 : t.plain = false → K.plain = false := fun h => by
    cases hK : K.plain with
    | false => rfl
    | true => have := at_plain (part_at g1) hK; rw [g4 h] at this; cases this
  cases hd : y.deep with
  | true =>
    exact holds_iff.mpr ⟨u, by simpa [Spot.over, Spot.sub, hd] using h1, fun h => by simp [Spot.over, hd] at h, h3 ∘ k1, h4 ∘ k2⟩
  | false =>
    obtain rfl := h2 hd
    exact holds_iff.mpr ⟨w, by simp [Spot.over, Spot.sub, hd, part_append, h1, g1],
      fun h => g2 (by simpa [Spot.over, hd] using h), g3, g4⟩

theorem call_ok {C : Ctx} (hC : C.Ok) {O : Env} (hO : C.Fix O) (henv : EnvOk C.m O) {F : Fn} {γ : List (List Spot)}
    (hg : ∀ i, i ∈ F.ghosts → i.good = true ∧ i.lent = []) (hl : linkOk C.G O F γ = true) : (C.call O F γ).Ok := by
  have key : ∀ {g : Nat} {i : Info} {y : Spot}, F.ghosts[g]? = some i → y ∈ look γ g →
      ∃ j : Info, O[y.x]? = some j ∧ j.good = true ∧ (y.flat = false → y.thru = false →
        (∃ l, content O i.ty [y] = some l ∧ Cov l (instL (look γ) F.ghosts.length O.length i.tgt)) ∧ (i.ok = true →
          (C.m ≤ y.x ∨ j.ok = true) ∧ Cov ((instL (look γ) F.ghosts.length O.length i.tgt).map y.into) j.tgt)) := by
    intro g i y h1 h2
    have := List.all_eq_true.mp hl g (List.mem_range.mpr (lookup_lt h1))
    simp only [h1] at this
    have := List.all_eq_true.mp this y h2
    split at this
    · cases this
    · rename_i j h3
      simp only [Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq, Bool.not_eq_true', cov_iff] at this
      refine ⟨j, h3, this.1, fun hy hy' => ?_⟩
      obtain ⟨h4, h5⟩ := this.2.resolve_left (by simp [hy, hy'])
      refine ⟨?_, fun hi => h5.resolve_left (by simp [hi])⟩
      split at h4
      · exact ⟨_, by assumption, cov_iff.mp h4⟩
      · cases h4
  have one : ∀ {y a : Spot} {l : List Spot}, a ∈ l → y ∈ C.spots [a] → y ∈ C.spots l := fun ha hy => by
    obtain ⟨b, h1, h2⟩ := spots_mem.mp hy
    rw [List.mem_singleton.mp h1] at h2; exact spots_mem.mpr ⟨_, ha, h2⟩
  have pick : ∀ {y : Spot} {l : List Spot}, y ∈ C.spots l → ∃ a, a ∈ l ∧ y ∈ C.spots [a] := fun hy => by
    obtain ⟨b, h1, h2⟩ := spots_mem.mp hy
    exact ⟨b, h1, spots_mem.mpr ⟨b, List.mem_singleton.mpr rfl, h2⟩⟩
  have clean : ∀ {y a : Spot}, y ∈ C.spots [a] → y.flat = false → y.thru = false → a.flat = false ∧ a.thru = false := by
    intro y a hy h1 h2
    obtain ⟨b, h3, ⟨_, z, _, rfl⟩ | ⟨v, _, rfl⟩⟩ := spots_mem.mp hy
    · obtain ⟨_, h5, _, h6⟩ := over_false h2 h1
      rw [List.mem_singleton.mp h3] at h5 h6; exact ⟨h6, h5⟩
    · rw [List.mem_singleton.mp h3] at h1 h2; exact ⟨h1, h2⟩
  refine ⟨conc_ok hC henv, fun h => hg _ (List.mem_of_getElem? h), fun {g y} h1 h2 => ?_,
    fun {g i j y} h1 h2 h3 h4 h5 h6 => ?_, fun {g i j y} h1 h2 h3 h4 h5 ρ π thr x P nr m h6 h7 h8 h9 h10 => ?_,
    fun {g i j y} h1 h0 h2 h3 h4 h5 => ?_⟩
  · refine conc_bor hC (l := look γ g) (fun e he => ?_) y h2
    obtain ⟨j, h3, h4, _⟩ := key (List.getElem?_eq_getElem h1) he
    exact goodAt_of h3 h4
  · obtain ⟨a, a1, a2⟩ := pick h2
    obtain ⟨a3, a4⟩ := clean a2 h3 h4
    obtain ⟨k, b1, _, b2⟩ := key h1 a1
    obtain ⟨⟨l, b3, _⟩, _⟩ := b2 a3 a4
    obtain ⟨_, b4, _⟩ := content_some b3 h6 a (List.mem_singleton.mpr rfl)
    obtain ⟨k', b5, b6, _⟩ := contentAt_some b4 a4 a3
    rw [b1] at b5; cases b5
    obtain ⟨b, c1, c2⟩ := spots_mem.mp a2
    rw [List.mem_singleton.mp c1] at c2
    rcases c2 with ⟨c3, z, c4, rfl⟩ | ⟨v, c3, rfl⟩
    · obtain ⟨d1, _, d2, _⟩ := over_false h4 h3
      rw [hO.get c3] at b1
      change (C.conc O)[z.x]? = some j at h5
      rw [conc_old (goodAt_lt (hC.good c3 c4))] at h5
      refine holds_over (hC.holds b1 c4 d2 d1 h5 ?_) b6
      cases hn : k.ty.noRef with
      | false => rfl
      | true =>
        obtain ⟨u, d3, _, d4, _⟩ := holds_iff.mp b6
        have := at_noRef (part_at d3) hn; rw [d4 h6] at this; cases this
    · simp only [Ctx.call] at h5
      rw [conc_new, ← c3, b1] at h5
      cases h5; exact b6
  · obtain ⟨a, a1, a2⟩ := pick h2
    obtain ⟨a3, a4⟩ := clean a2 h3 h4
    obtain ⟨k, b1, _, b2⟩ := key h1 a1
    obtain ⟨⟨l, b3, b4⟩, _⟩ := b2 a3 a4
    rw [← call_spots hO.len]
    exact (conc_content hC hO b3 a2 h4 h3 h5 h6 h7 h8 h9 h10 nofun).mono (conc_cov b4)
  · obtain ⟨a, a1, a2⟩ := pick h2
    obtain ⟨a3, a4⟩ := clean a2 h3 h4
    obtain ⟨k, b1, _, b2⟩ := key h1 a1
    obtain ⟨b3, b4⟩ := (b2 a3 a4).2 h0
    have b4 := conc_cov (C := C) b4
    rw [spots_into, call_spots hO.len] at b4
    obtain ⟨b, c1, c2⟩ := spots_mem.mp a2
    rw [List.mem_singleton.mp c1] at c2
    rcases c2 with ⟨c3, z, c4, rfl⟩ | ⟨v, c3, rfl⟩
    · obtain ⟨d1, _, d2, _⟩ := over_false h4 h3
      rw [hO.get c3] at b1
      change (C.conc O)[z.x]? = some j at h5
      rw [conc_old (goodAt_lt (hC.good c3 c4))] at h5
      have hw := (cov_into b4 z).trans (hC.write b1 (b3.resolve_left (by omega)) c4 d2 d1 h5)
      refine fun e he => hw e ?_
      rw [List.map_map]
      refine (List.map_congr_left fun b _ => ?_) ▸ he
      rcases Bool.eq_false_or_eq_true z.deep with hy | hy <;> rcases Bool.eq_false_or_eq_true a.deep with ha | ha <;>
        simp [Spot.into, Spot.over, Spot.sub, hy, ha]
    · simp only [Ctx.call] at h5
      rw [conc_new, ← c3, b1] at h5
      cases h5; exact b4

theorem lends_le {g0 : Nat} (ls : List Nat) (f : Nat → Nat) (g : Spot → Bool) :
    ∀ Γ, EnvLe g0 Γ (ls.foldl (fun Δ k => lend Δ (f k) g) Γ) := by
  induction ls with
  | nil => exact fun Γ => .refl Γ
  | cons a ls ih => exact fun Γ => (lend_le _ _ _).trans (ih _)

/-! ## Statements -/

/-- `s'` matches what `B` says, and still has every variable that `s` has. -/
def Fits (C : Ctx) (B : Env) (s s' : St) : Prop :=
  (C.Fix B ∧ EnvOk 0 (C.conc B)) ∧ Inv s'.n (C.conc B) s' ∧ s.n ≤ s'.n

theorem Fits.weaken {C : Ctx} (hC : C.Ok) {B D : Env} {s s' : St} (h : Fits C B s s') (hle : EnvLe C.m B D)
    (hD : C.Fix D) (hD' : EnvOk 0 (C.conc D)) : Fits C D s s' :=
  ⟨⟨hD, hD'⟩, h.2.1.weaken (conc_le hC hD hle) hD', h.2.2⟩

/-- Running a statement works, and the state matches what the checker says: `B` if the end is reached, and
one of `X` if it is left early. -/
def Good (fns : List Fn) (C : Ctx) (B : Env) (X : Exits) (s : St) (r : Out St) : Prop :=
  r.All (Event.Good fns) (Fits C B s) fun j s' => ∃ D, (j, D) ∈ X ∧ Fits C D s s'

theorem Good.weaken {C : Ctx} (hC : C.Ok) {B D : Env} {X Y : Exits} {s : St} {r : Out St} (h : Good fns C B X s r)
    (hle : EnvLe C.m B D) (hD : C.Fix D) (hD' : EnvOk 0 (C.conc D)) (hX : ∀ x, x ∈ X → x ∈ Y) : Good fns C D Y s r :=
  Out.All.imp h (fun _ h => h.weaken hC hle hD hD') fun _ _ ⟨E, h1, h2⟩ => ⟨E, hX _ h1, h2⟩

/-- It began earlier. -/
theorem Good.since {C : Ctx} {B : Env} {X : Exits} {s s0 : St} {r : Out St} (h : Good fns C B X s0 r) (h0 : s.n ≤ s0.n) :
    Good fns C B X s r :=
  Out.All.imp h (fun _ h => ⟨h.1, h.2.1, Nat.le_trans h0 h.2.2⟩)
    fun _ _ ⟨E, h1, h2⟩ => ⟨E, h1, h2.1, h2.2.1, Nat.le_trans h0 h2.2.2⟩

/-- One statement after another. -/
theorem Good.bind {C : Ctx} {A B : Env} {X Y : Exits} {s : St} {r : Out St} {f : St → Out St} (h : Good fns C A X s r)
    (hf : ∀ s', Fits C A s s' → Good fns C B Y s' (f s')) : Good fns C B (X ++ Y) s (r.bind f) :=
  Out.All.bind h (fun s' h1 => ((hf s' h1).since h1.2.2).imp (fun _ h => h) fun _ _ ⟨D, h2, h3⟩ =>
    ⟨D, List.mem_append_right _ h2, h3⟩) fun _ _ ⟨D, h2, h3⟩ => ⟨D, List.mem_append_left _ h2, h3⟩

theorem Out.All.arrive {E : Event → Prop} {P Q : St → Prop} {L L' : Nat → St → Prop} {o : Out St} (h : o.All E P L)
    (hP : ∀ s, P s → Q s) (h0 : ∀ s, L 0 s → Q s) (hs : ∀ j s, L (j + 1) s → L' j s) : o.arrive.All E Q L' := by
  induction o with
  | ok a => exact hP a h
  | left j s => cases j with
    | zero => exact h0 s h
    | succ j => exact hs j s h
  | ask e _ go ih => exact ⟨h.1, fun a ha => ih a (h.2 a ha)⟩
  | fault => exact h
  | _ => trivial

theorem Out.All.done {α} {E : Event → Prop} {P : α → Prop} {L L' : Nat → St → Prop} {o : Out α} (h : o.All E P L)
    (hL : ∀ j s, ¬ L j s) : o.done.All E P L' := by
  induction o with
  | ok a => exact h
  | left j s => exact absurd h (hL j s)
  | ask e _ go ih => exact ⟨h.1, fun a ha => ih a (h.2 a ha)⟩
  | fault => exact h
  | _ => trivial

/-- Free the variables of a scope. `s` is how it began. -/
theorem Fits.leave {C : Ctx} (hC : C.Ok) {A B D : Env} {s s' : St} (hA : C.Fix A) (hs : s.n = (C.conc A).length)
    (h : Fits C B s s') (hl : leave C.G B A.length = some D) : ∃ s'', St.leave s.n s' = .ok s'' ∧ Fits C D s s'' := by
  obtain ⟨_, h1, h3⟩ := h
  obtain ⟨k, hk⟩ : ∃ k, A.length = C.m + k := ⟨A.length - C.m, by have := hA.len; omega⟩
  have hn : s.n = C.b + k := by rw [hs, conc_len, hk]; omega
  obtain ⟨s'', h4, h5, h6, h7, h8⟩ := leave_ok hC h1 (hk ▸ hl) (by omega)
  exact ⟨s'', by simp only [St.leave, hn, h4, need], ⟨h5, h6⟩, h7, by omega⟩

/-- End a scope. `s0` is how it began, and has all the variables that `A` knows, and maybe more. -/
theorem block_ok {C : Ctx} (hC : C.Ok) {A B D : Env} {X : Exits} {s s0 : St} {r : Out St} (hA : C.Fix A)
    (hs : s.n = (C.conc A).length) (h0 : s.n ≤ s0.n) (hr : Good fns C B X s0 r) (hl : leave C.G B A.length = some D) :
    Good fns C D X s (r.bind (St.leave s.n)) :=
  Out.All.bind (hr.since h0) (fun s' h => by
    obtain ⟨s'', h1, h2⟩ := Fits.leave hC (s := s) hA hs h hl
    rw [h1]; exact h2) fun _ _ h => h

theorem mem_further {j : Nat} {D : Env} {X : Exits} (h : (j + 1, D) ∈ X) : (j, D) ∈ further X := by
  induction X with
  | nil => cases h
  | cons x X ih =>
    obtain ⟨_ | i, E⟩ := x
    · simp only [further]; exact ih (by simpa using h)
    · simp only [further, List.mem_cons, Prod.mk.injEq] at h ⊢
      exact h.imp (fun h => ⟨by omega, h.2⟩) ih

/-- What is known after a scope is true however its end was reached. -/
theorem arrive_ok {G : Env} {n : Nat} {X : Exits} : ∀ {B D : Env}, B.take G.length = G → EnvOk G.length B →
    arrive G n B X = some D → EnvLe G.length B D ∧ D.take G.length = G ∧ EnvOk G.length D ∧
      ∀ E, (0, E) ∈ X → ∃ E', leave G E n = some E' ∧ EnvLe G.length E' D := by
  induction X with
  | nil =>
    intro B D h1 h2 h
    simp only [arrive, Option.some.injEq] at h
    subst h
    exact ⟨.refl _, h1, h2, fun _ h => by cases h⟩
  | cons x X ih =>
    intro B D h1 h2 h
    obtain ⟨_ | i, F⟩ := x
    · simp only [arrive, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
      obtain ⟨F', h3, J, h4, h5⟩ := h
      obtain ⟨g1, g2, g3, g4⟩ := joinEnv_ok h4
      obtain ⟨k1, k2, k3, k4⟩ := ih g4 g3 h5
      refine ⟨g1.trans k1, k2, k3, fun E hE => ?_⟩
      rcases List.mem_cons.mp hE with hE | hE
      · cases hE; exact ⟨F', h3, g2.trans k1⟩
      · exact k4 E hE
    · simp only [arrive] at h
      obtain ⟨k1, k2, k3, k4⟩ := ih h1 h2 h
      exact ⟨k1, k2, k3, fun E hE => k4 E (by simpa using hE)⟩

/-- `when` on an enum in a variable: what was in the enum becomes a new variable. -/
theorem payload_ok {C : Ctx} {A : Env} {i : Info} {s : St} {v x : Val} {k : Nat} {t : Ty} {d : Step}
    (h : Inv k (C.conc A ++ [C.info i]) (s.hold v)) (hk : k ≤ (C.conc A).length) (hn : s.n = (C.conc A).length) (hi : i.ok = true)
    (hb : bare [d] = [d]) (hx : x.wt false t) (hg : ∀ r, v.get (d :: r) = x.get r) (hc : ∀ c, v.cnt c = x.cnt c)
    (henv : EnvOk 0 (C.conc A ++ [.new t (C.spots (part t [d] false i.tgt))])) :
    Inv (s.n + 1) (C.conc A ++ [.new t (C.spots (part t [d] false i.tgt))]) (s.declare x) :=
  (h.reshape (w := x) (m' := s.mem) (nx := s.next) hk (good_of_ok hi) rfl hx henv (fun c => by rw [hc]) h.fresh (Nat.le_refl _)
    (fun r r0 => r0 = d :: r) (fun r q hq => ⟨_, rfl, (hg r).trans hq, fun _ _ _ hd =>
      ent_part hb hd (refAt_ptr hx hq) (ptr_plain hx hq)⟩)
    (fun h1 h2 => by have := h1.symm.trans h2; simpa using this)).declare (hn ▸ hk) henv

theorem checkFn_ok {fns : List Fn} {F : Fn} (h : checkFn fns F = true) :
    (∀ i, i ∈ F.ghosts → i.good = true ∧ i.lent = []) ∧ ∃ B D, check fns F.ghosts (F.ghosts ++ F.frame)
      (F.body.shift F.ghosts.length) = some (B, []) ∧ leave F.ghosts B (F.ghosts.length + 1) = some D ∧
      EnvLe F.ghosts.length D (F.ghosts ++ [F.ret]) := by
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

/-- A new variable with nothing in it. -/
theorem Inv.empty {Γ : Env} {s : St} (h : Inv s.n Γ s) {t : Ty} (henv : EnvOk 0 (Γ ++ [.empty t])) :
    Inv (s.n + 1) (Γ ++ [.empty t]) (s.declare .moved) :=
  (h.give (m' := s.mem) (nx := s.next) (j := .empty t) (w := .moved) (Nat.le_of_eq h.len) henv (fun h => by cases h)
    (fun h => absurd rfl h) (fun c => by simp [Val.cnt]) h.fresh (Nat.le_refl _) (fun _ _ h => by cases h) fun _ => rfl).declare
    (Nat.le_refl _) henv

theorem envOk_relabel {Γ : Env} (h : EnvOk 0 Γ) {x : Nat} {i j : Info} (hx : Γ[x]? = some i) (hg : j.good = i.good)
    (ht : j.tgt = i.tgt) : EnvOk 0 (Γ.set x j) := by
  have good : ∀ b, goodAt (Γ.set x j) b = goodAt Γ b := fun b => by
    unfold goodAt
    rw [List.getElem?_set]
    by_cases hb : x = b
    · subst hb; rw [ite_eq_left rfl, ite_eq_left (lookup_lt hx), hx]; exact hg
    · rw [ite_eq_right hb]
  intro b k hb hk e he
  rw [good]
  rcases set_get hb with ⟨rfl, rfl⟩ | ⟨_, h1⟩
  · exact h hx (hg ▸ hk) e (ht ▸ he)
  · exact h h1 hk e he

theorem loadBuf_var {s : St} {m : Bool} {x : Nat} {r : Buf} (h : s.loadBuf m ⟨x, []⟩ = some r) :
    s.vals x = .own r.c r.t r.items ∧ s.mem r.c = true := by
  simp only [St.loadBuf, St.loadAt, St.walk, Option.bind_some, Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
  obtain ⟨_, ⟨v, h1, rfl⟩, h2⟩ := h
  unfold St.load at h1
  split at h1
  case isFalse => cases h1
  simp only [Val.at] at h1
  split at h1
  · cases h1
  · rename_i heq
    simp only [Option.some.injEq, Prod.mk.injEq] at heq
    obtain ⟨rfl, rfl⟩ := heq
    simp only [ite_true, Option.some.injEq] at h1
    subst h1
    split at h2
    · rename_i hv
      split at h2
      · cases h2; exact ⟨hv, by assumption⟩
      · cases h2
    · cases h2
  · cases h1

/-- Every function is checked, and so is every pair of a function and a function type. -/
structure Checked (fns : List Fn) : Prop where
  fn : ∀ F, F ∈ fns → checkFn fns F = true
  pairs : pairsOk fns = true

/-- Statements are safe for this much fuel, inside any function. -/
def ExecOk (fns : List Fn) (fuel : Nat) : Prop :=
  ∀ (st : Stmt) {C : Ctx} (_ : C.Ok) {A B : Env} {X : Exits} {s : St}, C.Fix A → EnvOk 0 (C.conc A) →
    Inv s.n (C.conc A) s → check fns C.G A (st.shift C.m) = some (B, X) →
    Good fns C B X s (exec (fns.map (·.body)) fuel (st.shift C.b) s)

/-! ## Calls, also through a function value -/

/-- `b` does what the signature of `S` says, whoever calls it: if the arguments are as `S` says, then so is the result.
`S` can be the signature that `b` was checked with, or a function type that says less. -/
def Runs (fns : List Fn) (fuel : Nat) (b : Stmt) (S : Fn) : Prop :=
  ∀ {C : Ctx} {s : St}, C.G = S.ghosts → C.Ok → C.b + 1 ≤ s.n → EnvOk 0 (C.conc (S.ghosts ++ S.frame)) → Inv s.n (C.conc (S.ghosts ++ S.frame)) s →
    EnvOk 0 (C.conc (S.ghosts ++ [S.ret])) →
    ((exec (fns.map (·.body)) fuel (b.shift C.b) s).done.bind (St.leave (C.b + 1))).All (Event.Good fns)
      (fun s' => Inv s'.n (C.conc (S.ghosts ++ [S.ret])) s') fun _ _ => False

/-- A function does what its own signature says. -/
theorem runs_self {fns : List Fn} {fuel : Nat} (ih : ExecOk fns fuel) {F : Fn} (h : checkFn fns F = true) :
    Runs fns fuel F.body F := by
  intro C s hG hC hn e1 h1 e2
  obtain ⟨_, D, D', d1, d2, d3⟩ := checkFn_ok h
  obtain ⟨O, G, γ⟩ := C
  cases hG
  have hb := ih F.body hC (A := F.ghosts ++ F.frame) (B := D) (List.take_left ..) e1 h1 d1
  refine Out.All.bind (Out.All.done (L' := fun _ _ => False) hb fun _ _ ⟨_, h, _⟩ => by cases h)
    (fun s2 ⟨_, b1, b2⟩ => ?_) fun _ _ h => h.elim
  -- Everything but the result is dropped.
  obtain ⟨s3, c1, _, _, c4, _⟩ := leave_ok hC (k := 1) b1 d2 (by omega)
  simp only [St.leave, c1, need]
  exact c4.weaken (conc_le hC (List.take_left ..) d3) e2

/-- **A function can be used where a type says less.** This is only about the two signatures. Seen from the caller, it
is a call to `F` from a function with the signature of `S`, which has nothing of its own but the arguments. -/
theorem runs_fitsBy {fns : List Fn} {fuel : Nat} {b : Stmt} {S F : Fn} (hF : ∀ i, i ∈ F.ghosts → i.good = true ∧ i.lent = [])
    {δ : List (List Spot)} (hf : fitsBy S F δ = true) (h : Runs fns fuel b F) : Runs fns fuel b S := by
  intro C s hG hC hn e1 h1 e2
  obtain ⟨O, G, γ⟩ := C
  cases hG
  generalize hCd : (⟨O, S.ghosts, γ⟩ : Ctx) = C at *
  have hG : C.G = S.ghosts := by rw [← hCd]
  have hm : C.m = S.ghosts.length := by rw [← hCd]
  simp only [fitsBy, Bool.and_eq_true] at hf
  obtain ⟨⟨⟨⟨⟨k1, k2⟩, k3⟩, k4⟩, k5⟩, k6⟩ := hf
  have fO : C.Fix S.ghosts := by unfold Ctx.Fix; rw [hG, hm]; exact List.take_length ..
  have fA : ∀ l, C.Fix (S.ghosts ++ l) := fun l => by unfold Ctx.Fix; rw [hG, hm]; exact List.take_left ..
  rw [← hm] at k1 k2 k3 k4 k6
  have hC2 : (C.call S.ghosts F δ).Ok := call_ok hC fO (envOk_iff k1) hF (hG ▸ k5)
  have hb : (C.call S.ghosts F δ).b = C.b := by
    show (C.conc S.ghosts).length = C.b
    rw [conc_len, hm]; omega
  have e3 : EnvOk 0 (C.conc (S.ghosts ++ F.frame.map (·.inst (look δ) F.ghosts.length S.ghosts.length))) := by
    rw [← hm]; exact conc_ok hC (envOk_iff k2)
  have h3 := h1.weaken (conc_le hC (fA _) (envLe_iff k4)) (hm ▸ e3)
  rw [hm] at h3
  have e4 : EnvOk 0 (C.conc (S.ghosts ++ [F.ret.inst (look δ) F.ghosts.length S.ghosts.length])) := by
    rw [← hm]; exact conc_ok hC (envOk_iff k3)
  have hret : C.conc (S.ghosts ++ [F.ret.inst (look δ) F.ghosts.length S.ghosts.length])
      = (C.call S.ghosts F δ).conc (F.ghosts ++ [F.ret]) := call_conc fO.len [F.ret]
  rw [call_conc fO.len] at e3 h3
  have := h rfl hC2 (by rw [hb]; exact hn) e3 h3 (hret ▸ e4)
  rw [hb] at this
  refine this.imp (fun s' h' => ?_) fun _ _ h => h
  rw [← hret] at h'
  rw [← hm] at h'
  exact h'.weaken (conc_le hC (fA _) (envLe_iff k6)) e2

theorem runs_fits {fns : List Fn} {fuel : Nat} {b : Stmt} {S F : Fn} (hF : ∀ i, i ∈ F.ghosts → i.good = true ∧ i.lent = [])
    (hf : fits S F = true) (h : Runs fns fuel b F) : Runs fns fuel b S := by
  simp only [fits, Bool.or_eq_true] at hf
  rcases hf with hf | hf <;> exact runs_fitsBy hF hf h

/-- Whatever function a value of type `n` has, its body does what the type says. -/
theorem runs_value {fns : List Fn} (hF : Checked fns) {fuel : Nat} (ih : ExecOk fns fuel) {f n : Nat} {S : Fn}
    (h : Defs.Fits f n) (hS : fns[n]? = some S) : ∃ F, fns[f]? = some F ∧ Runs fns fuel F.body S := by
  induction h generalizing S with
  | self => exact ⟨S, hS, runs_self ih (hF.fn S (List.mem_of_getElem? hS))⟩
  | step _ hp ih' =>
    have := List.all_eq_true.mp hF.pairs _ hp
    dsimp only at this
    split at this
    · rename_i F1 S1 h1 h2
      rw [hS] at h2; cases h2
      obtain ⟨F, g1, g2⟩ := ih' h1
      exact ⟨F, g1, runs_fits (checkFn_ok (hF.fn F1 (List.mem_of_getElem? h1))).1 this g2⟩
    · cases this

/-- A call that was checked with the signature of `F` can run any body that does what `F` says. -/
theorem runCall_ok {fns : List Fn} {fuel : Nat} {F : Fn} {b : Stmt} (hg : ∀ i, i ∈ F.ghosts → i.good = true ∧ i.lent = [])
    (hr : Runs fns fuel b F) {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {ys : List Nat} (hA : C.Fix A)
    (h : Inv s.n (C.conc A) s) (hc : checkCall C.G A F (ys.map (C.m + ·)) = some B) :
    Good fns C B [] s ((St.pass (ys.map (C.b + ·)) (s.declare .moved)).bind fun s1 =>
      (exec (fns.map (·.body)) fuel (b.shift s.n) s1).done.bind (St.leave (s.n + 1))) := by
  simp only [checkCall, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨A0, h1, A1, h2, A2, h3, O, h4, T, h5, h6⟩ := hc
  generalize hγ : (guess F A2 A.length).2 = γ at h5 h6
  obtain ⟨hcond, hB⟩ := Option.ite_none_right_eq_some.mp h6
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hcond
  obtain ⟨⟨hlen, hle⟩, hlink⟩ := hcond
  obtain ⟨rfl, e0, f0⟩ := norm_fix h1
  have hlends : EnvLe C.m A1 A2 := by obtain ⟨rfl, _, _⟩ := norm_fix h3; exact lends_le _ _ _ _
  obtain ⟨hO, eO, fO⟩ := norm_fix h4
  rw [← hO] at eO fO
  have fO : C.Fix O := fO
  obtain ⟨rfl, eT, fT⟩ := norm_fix h5
  obtain ⟨rfl, eB, fB⟩ := norm_fix hB
  have hC2 := call_ok hC fO eO hg hlink
  -- The arguments move in.
  have e0' : EnvOk 0 (C.conc (A ++ [.empty F.ret.ty])) := conc_ok hC e0
  have hs0 : Inv (s.declare .moved).n (C.conc (A ++ [.empty F.ret.ty])) (s.declare .moved) := by
    rw [conc_append hA.len] at e0' ⊢; exact h.empty e0'
  obtain ⟨s1, p1, p3, p4⟩ := pass_ok hC ys f0 e0' hs0 h2
  have eT' : EnvOk 0 (C.conc (O ++ F.frame.map (·.inst (look γ) F.ghosts.length A.length))) := conc_ok hC eT
  have hs1 := p3.weaken (conc_le hC fT (hlends.trans (envLe_iff hle))) eT'
  rw [← hlen, call_conc fO.len] at hs1 eT'
  -- The body runs.
  have hn : (C.call O F γ).b = s.n := by
    rw [h.len, conc_len, ← hlen]; exact conc_len
  have hret : C.conc (O ++ [F.ret.inst (look γ) F.ghosts.length A.length])
      = (C.call O F γ).conc (F.ghosts ++ [F.ret]) := by
    rw [← hlen]; exact call_conc fO.len [F.ret]
  have eB' : EnvOk 0 (C.conc (O ++ [F.ret.inst (look γ) F.ghosts.length A.length])) := conc_ok hC eB
  have p4' : s.n + 1 ≤ s1.n := p4
  have hb := hr rfl hC2 (by rw [hn]; exact p4') eT' hs1 (hret ▸ eB')
  rw [hn] at hb
  simp only [p1, Out.bind]
  refine hb.imp (fun s' h' => ⟨⟨fB, eB'⟩, hret ▸ h', ?_⟩) fun _ _ h => h.elim
  have := h'.len
  rw [conc_len, hn] at this
  omega

/-- Every statement, inside any function. -/
theorem exec_ok {fns : List Fn} (hF : Checked fns) (fuel : Nat) : ExecOk fns fuel := by
  induction fuel with
  | zero => intro st C hC A B X s hA eA h hc; trivial
  | succ fuel ih =>
    intro st C hC A B X s hA eA h hc
    cases st with
    | skip =>
      simp only [Stmt.shift, check, Option.some.injEq, Prod.mk.injEq] at hc
      obtain ⟨rfl, rfl⟩ := hc
      exact ⟨⟨hA, eA⟩, h, Nat.le_refl _⟩
    | seq a b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨A1, X1⟩, h1, ⟨A2, X2⟩, h2, h3⟩ := hc
      cases h3
      simp only [Stmt.shift, exec]
      exact (ih a hC hA eA h h1).bind fun s' ⟨⟨g1, g2⟩, g3, _⟩ => ih b hC g1 g2 g3 h2
    | letv r =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B, hc, h0⟩ := hc
      cases h0
      obtain ⟨f1, _, g2⟩ := eval_ok hC hA h hc
      simp only [Stmt.shift, exec]
      exact Out.All.bind g2 (fun a ⟨a1, a2⟩ => ⟨f1, a2.declare (Nat.le_of_eq a1.symm) f1.2, by simp only [St.declare]; omega⟩)
        fun _ _ h => h.elim
    | decl t =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B, hc, h0⟩ := hc
      cases h0
      obtain ⟨rfl, henv, f1⟩ := norm_fix hc
      have henv' : EnvOk 0 (C.conc (A ++ [.empty t])) := conc_ok hC henv
      refine ⟨⟨f1, henv'⟩, ?_, Nat.le_succ _⟩
      rw [conc_append hA.len] at henv' ⊢
      exact h.empty henv'
    | assign x y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨A1, h1, A2, h2, ⟨A3, i⟩, h3, j, h4, h5⟩ := hc
      split at h5
      case isFalse => cases h5
      rename_i hq
      obtain ⟨_, h5', h0⟩ := Option.bind_eq_some_iff.mp h5
      cases h0
      clear h5
      obtain ⟨rfl, e2, f2⟩ := norm_fix h2
      obtain ⟨h6, hok⟩ := grab_some h3
      obtain ⟨rfl, henv, f3⟩ := norm_fix h5'
      obtain ⟨_, _, A1', i0, _, l1, _, _, _, rfl, t1, inv1⟩ := takeVar_ok hC h h1
      have hle := drop_le (g0 := C.m) (A1'.set (C.m + y) i0.taken ++ [i0]) fun z _ => z == C.m + x
      have hinv := inv1.weaken (conc_le hC f2 hle) (conc_ok hC e2)
      have hlen : A3.length = A.length := by
        have h7 := hle.len
        have h8 := l1.len
        rw [h6] at h7
        simp only [List.length_append, List.length_set, List.length_singleton] at h7
        omega
      have hsn : s.n = (C.conc A3).length := by rw [h.len, conc_len, conc_len, hlen]
      rw [h6, conc_append (by rw [hlen]; exact hA.len)] at hinv
      have hx : C.b + x < (C.conc A3).length := by
        have h9 : C.m + x < A3.length := lookup_lt h4
        rw [conc_len]; omega
      have hdead : goodAt (C.conc A3) (C.b + x) = false := by
        rw [conc_goodAt]
        cases hg : goodAt A3 (C.m + x) with
        | false => rfl
        | true =>
          obtain ⟨j', k1, k2⟩ := goodAt_iff.mp hg
          obtain ⟨_, _, k3, _⟩ := drop_get (x := C.m + x) (j := j') (by rw [h6, get_old (lookup_lt k1)]; exact k1) k2
          simp at k3
      have henv' : EnvOk 0 (C.conc (A3.set (C.m + x) i)) := conc_ok hC henv
      have hc3 := conc_set (C := C) A3 x i
      obtain ⟨m, b1, b2⟩ := hinv.put (x := C.b + x) (Nat.le_of_eq hsn) hx hdead (hc3 ▸ henv')
      have hqx := hinv.quiet (x := C.b + x) (i := C.info j) (by rw [get_old hx, conc_new, h4]; rfl) hq
      rw [hold_vals, ite_eq_right (show C.b + x ≠ (s.setVal (C.b + y) .moved).n from Nat.ne_of_lt (hsn ▸ hx))] at hqx
      replace b1 := drop_of hqx b1
      simp only [Stmt.shift, exec, t1, need, Out.bind, setVal_n, show C.b + x < s.n from hsn ▸ hx, ite_true, b1]
      exact ⟨⟨f3, henv'⟩, hc3 ▸ b2, Nat.le_refl _⟩
    | store pl y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨B, t, old⟩, hc, h0⟩ := hc
      obtain ⟨hq, h0⟩ := Option.ite_none_right_eq_some.mp h0
      cases h0
      obtain ⟨f1, f2, a1, Γ, i, l, F, T, u, a2⟩ := checkStore_ok hC h hc
      obtain ⟨m, b1, b2⟩ := a2.store f2
      replace b1 := drop_of (quiet_ok a2.uwt hq) b1
      have hl : (s.setVal (C.b + y) .moved).loadAt true (pl.shift C.b) = _ := a2.load
      simp only [Stmt.shift, exec, a1, need, Out.bind, hl, b1]
      exact ⟨⟨f1, f2⟩, b2, Nat.le_refl _⟩
    | swap pl y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B, hc, h0⟩ := hc
      cases h0
      cases h1 : checkSwap C.G A (pl.shift C.m) (C.m + y) with
      | none =>
        rw [h1] at hc
        obtain ⟨f1, a1, l, F, u, a2, a3⟩ := checkPut_ok hC h (show checkPut C.G A (pl.shift C.m) (C.m + y) = some B from hc)
        simp only [Stmt.shift, exec, a1, need, Out.bind, a2]
        exact ⟨f1, a3, Nat.le_succ _⟩
      | some r =>
      rw [h1] at hc
      cases hc
      simp only [checkSwap, Option.bind_eq_bind, Option.bind_eq_some_iff] at h1
      obtain ⟨⟨B1, t, old⟩, hc, L, hL, h1⟩ := h1
      dsimp only at hL h1
      subst hL
      obtain ⟨f1, f2, a1, Γ, i, l, F, T, u, a2⟩ := checkStore_ok hC h hc
      obtain ⟨g1, _, g3, g4⟩ := give_ok hC f1 h1
      have hl : (s.setVal (C.b + y) .moved).loadAt true (pl.shift C.b) = _ := a2.load
      simp only [Stmt.shift, exec, a1, need, Out.bind, hl]
      refine ⟨g1, ?_, Nat.le_succ _⟩
      rw [g4]
      exact (a2.swap g3).declare (Nat.le_refl _) g3
    | push pl y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨B, t, old⟩, hc, h0⟩ := hc
      cases h0
      obtain ⟨f1, f2, a1, Γ, i, l, F, T, u, a2⟩ := checkStore_ok hC h hc
      obtain ⟨e, rfl, _⟩ := Into.fits_buffer a2.ty
      have hat : (((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals l.root).at (s.slot l.root) l.path =
          some (u, l.stamp) := by
        rw [show ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals l.root = _ from
          ite_eq_right (Nat.ne_of_lt a2.reach.lt)]
        exact a2.at_
      obtain ⟨c, xs, rfl, _, hm, hbuf⟩ := buf_ok (m := true) (s0 := s.setVal (C.b + y) .moved) a2.inv rfl a2.reach a2.load hat a2.uwt
      simp only [Stmt.shift, exec, a1, need, Out.bind, hbuf]
      exact ⟨⟨f1, f2⟩, a2.push f2 hm, Nat.le_refl _⟩
    | unlock pl y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B, hc, h0⟩ := hc
      cases h0
      cases h1 : checkStore C.G A (pl.shift C.m) (C.m + y) .mutex with
      | none =>
        rw [h1] at hc
        replace hc : checkUnlock C.G A (pl.shift C.m) (C.m + y) = some B := hc
        obtain ⟨f1, f2, a1, l, F, t, k, v, m, a2, a3, a4, a5, a6⟩ := checkUnlock_ok hC h hc
        simp only [Stmt.shift, exec, a1, need, Out.bind, a2, a3]
        exact ⟨⟨a4, a5⟩, fun _ _ => ⟨⟨f1, f2⟩, a6, Nat.le_refl _⟩⟩
      | some r =>
      obtain ⟨B', t, old⟩ := r
      rw [h1] at hc
      cases hc
      obtain ⟨f1, f2, a1, Γ, i, l, F, T, u, a2⟩ := checkStore_ok hC h h1
      obtain ⟨t', xs, rfl, b2⟩ := a2.unlock f2
      have hl : (s.setVal (C.b + y) .moved).loadAt false (pl.shift C.b) = _ := a2.load
      simp only [Stmt.shift, exec, a1, need, Out.bind, hl]
      cases xs with
      | nil => exact ⟨⟨f1, f2⟩, b2 rfl, Nat.le_refl _⟩
      | _ => trivial
    | block b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨A1, X⟩, h1, B, h2, h0⟩ := hc
      cases h0
      simp only [Stmt.shift, exec]
      exact block_ok hC hA h.len (Nat.le_refl _) (ih b hC hA eA h h1) h2
    | ite c a b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨A1, h1, ⟨B1, X1⟩, h2, B1', h3, ⟨B2, X2⟩, h4, B2', h5, D, h6, h0⟩ := hc
      cases h0
      obtain ⟨f1, _, e1, hinv, n, hn⟩ := checkInt_ok hC h h1
      obtain ⟨j1, j2, j3, j4⟩ := joinEnv_ok h6
      have ha := ih (.block a) (B := B1') (X := X1) hC f1 (conc_ok hC e1) hinv (by
        simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]; exact ⟨_, h2, _, h3, rfl⟩)
      have hb := ih (.block b) (B := B2') (X := X2) hC f1 (conc_ok hC e1) hinv (by
        simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]; exact ⟨_, h4, _, h5, rfl⟩)
      simp only [Stmt.shift] at ha hb
      simp only [Stmt.shift, exec, hn, need, Out.bind]
      split
      · exact ha.weaken hC j1 j4 (conc_ok hC j3) fun _ h => List.mem_append_left _ h
      · exact hb.weaken hC j2 j4 (conc_ok hC j3) fun _ h => List.mem_append_right _ h
    | «while» c b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨T, X1⟩, h1, B1, h2, h0⟩ := hc
      obtain ⟨rfl, rfl⟩ : B1 = B ∧ X1 = X := by cases h0; exact ⟨rfl, rfl⟩
      obtain ⟨g1, g2, fT, D, g3, g4⟩ := findInv_ok _ hA h1
      have eT : EnvOk 0 (C.conc T) := by
        rcases g2 with rfl | g2
        · exact eA
        · exact conc_ok hC g2
      have hT : Inv s.n (C.conc T) s := h.weaken (conc_le hC fT g1) eT
      obtain ⟨f1, _, e1, hinv, n, hn⟩ := checkInt_ok hC hT h2
      simp only [Stmt.shift, exec, hn, need, Out.bind]
      split
      case isFalse => exact ⟨⟨f1, conc_ok hC e1⟩, hinv, Nat.le_refl _⟩
      have g3' := g3
      simp only [Option.bind_eq_some_iff] at g3
      obtain ⟨A1, a1, ⟨Y, X1'⟩, a2, Y', a3, h0⟩ := g3
      obtain ⟨rfl, rfl⟩ : D = Y' ∧ X1 = X1' := by cases h0; exact ⟨rfl, rfl⟩
      obtain rfl : A1 = B1 := by rw [h2] at a1; exact (Option.some.inj a1).symm
      have hb := ih (.block b) (B := D) (X := X1) hC f1 (conc_ok hC e1) hinv (by
        simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]; exact ⟨_, a2, _, a3, rfl⟩)
      have hagain : check fns C.G T ((Stmt.while c b).shift C.m) = some (A1, X1) := by
        simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]
        refine ⟨(T, X1), ?_, _, h2, rfl⟩
        simp only [findInv, Option.bind_eq_bind, Option.bind_eq_some_iff]
        refine ⟨(D, X1), by simpa only [Option.bind_eq_some_iff] using g3', ?_⟩
        dsimp only
        rw [ite_eq_left g4]
      simp only [Stmt.shift] at hb
      refine (hb.bind (B := A1) (Y := X1) fun s' ⟨_, b1, _⟩ => ?_).weaken hC (.refl _) f1 (conc_ok hC e1) fun _ h => by simpa using h
      have hw := ih (.while c b) hC fT eT (b1.weaken (conc_le hC fT (envLe_iff g4)) eT) hagain
      simpa only [Stmt.shift] using hw
    | split y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
      obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
      dsimp only at h3
      split at h3
      case h_2 => cases h3
      rename_i ta tb ht
      simp only [Option.bind_eq_some_iff] at h3
      obtain ⟨B1, h3, _, h4, h0⟩ := h3
      cases h0
      obtain ⟨⟨f1, _⟩, _, _, f4⟩ := give_ok hC g1 h3
      obtain ⟨d1, _, d3, d4⟩ := give_ok hC f1 h4
      rw [f4] at d3 d4
      rw [ht] at hw
      generalize s.vals (C.b + y) = v at t1 hw inv
      cases v <;> simp only [Val.wt] at hw
      rename_i a b
      simp only [Stmt.shift, exec, t1, need, Out.bind]
      refine ⟨d1, ?_, by simp only [St.declare, setVal_n]; omega⟩
      rw [d4]
      refine (inv.split (Nat.le_of_eq hn) (good_of_ok hok) hw.1 hw.2 rfl rfl d3 (fun r q hq thr x P hd => ?_)
        fun r q hq thr x P hd => ?_).declare (Nat.le_succ _) d3
      · exact ent_part (f := [.fst]) (by simp) hd (refAt_ptr hw.1 hq) (ptr_plain hw.1 hq)
      · exact ent_part (f := [.snd]) (by simp) hd (refAt_ptr hw.2 hq) (ptr_plain hw.2 hq)
    | when y a b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
      obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
      dsimp only at h3
      split at h3
      case h_2 => cases h3
      rename_i ta tb ht
      simp only [Option.bind_eq_some_iff] at h3
      obtain ⟨X0, a1, ⟨X1, Z1⟩, a2, X, a3, Y0, b1, ⟨Y1, Z2⟩, b2, Y, b3, D, h6, h0⟩ := h3
      cases h0
      obtain ⟨j1, j2, j3, j4⟩ := joinEnv_ok h6
      rw [ht] at hw
      generalize s.vals (C.b + y) = v at t1 hw inv
      cases v <;> simp only [Val.wt] at hw <;> simp only [Stmt.shift, exec, t1, need, Out.bind]
      · obtain ⟨⟨f1, f2⟩, _, f3, f4⟩ := give_ok hC g1 a1
        have hd := payload_ok (d := .inl) inv (Nat.le_of_eq hn) hn hok (by simp) hw.2 (fun _ => rfl) (fun _ => rfl) f3
        have := ih a (s := (s.setVal (C.b + y) .moved).declare _) hC f1 f2 (f4 ▸ hd) a2
        exact (block_ok hC g1 hn (Nat.le_succ _) this a3).weaken hC j1 j4 (conc_ok hC j3) fun _ h => List.mem_append_left _ h
      · obtain ⟨⟨f1, f2⟩, _, f3, f4⟩ := give_ok hC g1 b1
        have hd := payload_ok (d := .inr) inv (Nat.le_of_eq hn) hn hok (by simp) hw.2 (fun _ => rfl) (fun _ => rfl) f3
        have := ih b (s := (s.setVal (C.b + y) .moved).declare _) hC f1 f2 (f4 ▸ hd) b2
        exact (block_ok hC g1 hn (Nat.le_succ _) this b3).weaken hC j2 j4 (conc_ok hC j3) fun _ h => List.mem_append_right _ h
    | peek m ta tb pl a b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨Γ1, t, T⟩, h1, h3⟩ := hc
      obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
      dsimp only at h3
      split at h3
      case isFalse => cases h3
      rename_i ht
      subst ht
      simp only [Option.bind_eq_some_iff] at h3
      obtain ⟨X0, a1, ⟨X1, Z1⟩, a2, X, a3, Y0, b1, ⟨Y1, Z2⟩, b2, Y, b3, D, h6, h0⟩ := h3
      cases h0
      obtain ⟨j1, j2, j3, j4⟩ := joinEnv_ok h6
      have hn := hinv.len
      cases u <;> simp only [Val.wt] at hw <;> simp only [Stmt.shift, exec, hl, need, Out.bind]
      · obtain ⟨⟨f1, f2⟩, _, f3, f4⟩ := give_ok hC g1 a1
        rw [spots_aim] at f3 f4
        have hr' := hr.into (w := [.inl]) (t1 := ta.open) (c' := l.stamp) (by rw [at_append, hat]; simp [Val.at]) hw.2
          (fun h => by simp only [noRef_sum, Bool.and_eq_true] at h; exact h.1) (by simp)
        have hd := (hinv.point (Nat.le_of_eq hn) hr' rfl (by rw [aim_aim]) f3).declare (Nat.le_refl _) f3
        have := ih a (s := St.declare { s with next := s.next + 1 } _) hC f1 f2 (f4 ▸ hd) a2
        exact (block_ok hC g1 hn (Nat.le_succ _) this a3).weaken hC j1 j4 (conc_ok hC j3) fun _ h => List.mem_append_left _ h
      · obtain ⟨⟨f1, f2⟩, _, f3, f4⟩ := give_ok hC g1 b1
        rw [spots_aim] at f3 f4
        have hr' := hr.into (w := [.inr]) (t1 := tb.open) (c' := l.stamp) (by rw [at_append, hat]; simp [Val.at]) hw.2
          (fun h => by simp only [noRef_sum, Bool.and_eq_true] at h; exact h.2) (by simp)
        have hd := (hinv.point (Nat.le_of_eq hn) hr' rfl (by rw [aim_aim]) f3).declare (Nat.le_refl _) f3
        have := ih b (s := St.declare { s with next := s.next + 1 } _) hC f1 f2 (f4 ▸ hd) b2
        exact (block_ok hC g1 hn (Nat.le_succ _) this b3).weaken hC j2 j4 (conc_ok hC j3) fun _ h => List.mem_append_right _ h
    | scope b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨B1, X1⟩, h1, B1', h2, B2, h3, h0⟩ := hc
      cases h0
      have hb := ih b hC hA eA h h1
      obtain ⟨rfl, k1, k2⟩ := norm_fix (leave_norm h2)
      obtain ⟨g1, g2, g3, g4⟩ := arrive_ok k2 k1 h3
      simp only [Stmt.shift, exec]
      refine Out.All.bind (P := fun s' => ∃ E E', leave C.G E A.length = some E' ∧ EnvLe C.m E' B ∧ Fits C E s s')
        (Out.All.arrive hb (fun s' h => ⟨_, _, h2, g1, h⟩) (fun s' ⟨E, a1, a2⟩ => ?_)
          fun j s' ⟨E, a1, a2⟩ => ⟨E, mem_further a1, a2⟩) (fun s' ⟨E, E', a1, a2, a3⟩ => ?_) fun _ _ h => h
      · obtain ⟨E', a3, a4⟩ := g4 E a1
        exact ⟨E, E', a3, a4, a2⟩
      · obtain ⟨s'', a4, a5⟩ := Fits.leave hC hA h.len a3 a1
        rw [a4]
        exact a5.weaken hC a2 g2 (conc_ok hC g3)
    | exit j =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B, _, h0⟩ := hc
      cases h0
      exact ⟨A, List.mem_singleton.mpr rfl, ⟨hA, eA⟩, h, Nat.le_refl _⟩
    | stop => trivial
    | call f ys =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨F, hf, B, hc, h0⟩ := hc
      cases h0
      have hk := hF.fn F (List.mem_of_getElem? hf)
      simp only [Stmt.shift, exec, List.getElem?_map, hf, Option.map_some]
      exact runCall_ok (checkFn_ok hk).1 (runs_self ih hk) hC hA h hc
    | callv y ys =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, Γ2, h3, h4⟩ := hc
      obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
      obtain ⟨rfl, e3, _⟩ := norm_fix h3
      dsimp only at h4
      split at h4
      case h_2 => cases h4
      rename_i n ht
      simp only [Option.bind_eq_some_iff] at h4
      obtain ⟨S, hS, B, hc, h0⟩ := h4
      cases h0
      obtain ⟨m0, a1, a2⟩ := inv.dropHeld (k' := s.n) (conc_ok hC e3) fun _ h _ => h
      rw [ht] at hw
      generalize s.vals (C.b + y) = v at t1 hw a1
      cases v <;> simp only [Val.wt] at hw
      obtain ⟨rfl, hw⟩ := hw
      cases a1
      -- The type says what the call needs, and the body does what the type says.
      obtain ⟨F, hf, hr⟩ := runs_value hF ih hw hS
      simp only [Stmt.shift, exec, t1, need, Out.bind, List.getElem?_map, hf, Option.map_some]
      have a2' : Inv (s.setVal (C.b + y) .moved).n (C.conc Γ2) (s.setVal (C.b + y) .moved) := a2
      exact runCall_ok (checkFn_ok (hF.fn S (List.mem_of_getElem? hS))).1 hr hC g1 a2' hc
    | spawn f ys =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨F, hf, hc⟩ := hc
      split at hc
      case isFalse => cases hc
      rename_i hsp
      obtain ⟨B1, h1, h0⟩ := Option.bind_eq_some_iff.mp hc
      cases h0
      obtain ⟨vs, s', b1, b2, b3, b4, b5, b6⟩ := checkSend_ok hC ys hA eA h h1
      simp only [Stmt.shift, exec, b1, need, Out.bind]
      exact ⟨⟨F, hf, hsp, b2⟩, fun _ _ => ⟨⟨b3, b4⟩, b6, Nat.le_of_eq b5.symm⟩⟩
    | close d y =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, Γ2, h3, h4⟩ := hc
      obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
      obtain ⟨rfl, e3, _⟩ := norm_fix h3
      dsimp only at h4
      split at h4
      case h_2 => cases h4
      rename_i f ht
      obtain ⟨m, a1, a2⟩ := inv.dropHeld (k' := s.n) (conc_ok hC e3) fun _ h _ => h
      rw [ht] at hw
      generalize s.vals (C.b + d) = v at t1 hw a1
      cases v <;> simp only [Val.wt] at hw
      subst hw
      rename_i g c
      obtain ⟨hm, h5⟩ := Option.ite_none_right_eq_some.mp a1
      cases h5
      replace hm : s.mem c = true := hm
      simp only [Stmt.shift, exec, t1, need, Out.bind, hm, ite_true]
      have := ih (.call g [y]) (s := { s.setVal (C.b + d) .moved with mem := s.mem.set c false, log := g :: s.log }) hC g1
        (conc_ok hC e3) a2.log
        (by simpa only [Stmt.shift, check, List.map_cons, List.map_nil, Option.bind_eq_bind] using h4)
      exact this.since (Nat.le_refl _)
    | given x b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨i, hx, hc⟩ := hc
      have hx' : (C.conc A)[C.b + x]? = some (C.info i) := by rw [conc_new, hx]; rfl
      simp only [Stmt.shift, exec, show C.b + x < s.n from h.len ▸ lookup_lt hx', ite_true]
      split at hc
      · rename_i hg
        cases hc
        rw [h.gone hx' hg]
        exact ⟨⟨hA, eA⟩, h, Nat.le_refl _⟩
      rename_i hg
      simp only [Option.bind_eq_some_iff] at hc
      obtain ⟨⟨D, Y⟩, h1, D', h2, hc⟩ := hc
      -- The checker's entry for `x` can say that it has a value or that it doesn't, whichever is true.
      have say : ∀ (j : Info), j.ty = i.ty → j.good = i.good → j.tgt = i.tgt → j.lent = i.lent →
          (j.ok = true → s.vals (C.b + x) ≠ .moved) → (j.gone = true → s.vals (C.b + x) = .moved) →
          C.Fix (A.set (C.m + x) j) ∧ EnvOk 0 (C.conc (A.set (C.m + x) j)) ∧ Inv s.n (C.conc (A.set (C.m + x) j)) s := by
        intro j j1 j2 j3 j4 j5 j6
        have hs := conc_set (C := C) A x j
        have he : EnvOk 0 (C.conc (A.set (C.m + x) j)) := by
          rw [hs]; exact envOk_relabel (j := C.info j) eA hx' j2 (congrArg C.spots j3)
        refine ⟨?_, he, ?_⟩
        · unfold Ctx.Fix; rw [List.take_set_of_le (Nat.le_add_right _ _)]; exact hA
        · rw [hs] at he ⊢; exact h.relabel (j := C.info j) hx' j1 j2 (congrArg C.spots j3) j4 j5 j6 he
      by_cases hm : s.vals (C.b + x) = .moved
      · have ho : i.ok = false := by
          cases ho : i.ok with
          | false => rfl
          | true => exact absurd hm (h.here hx' ho)
        rw [ho] at hc
        simp only [Bool.false_eq_true, ite_false, Option.bind_eq_some_iff] at hc
        obtain ⟨J, h3, h0⟩ := hc
        cases h0
        obtain ⟨j1, _, j3, j4⟩ := joinEnv_ok h3
        obtain ⟨k1, k2, k3⟩ := say { i with ok := false, gone := true } rfl (by simp [Info.good, ho]) rfl rfl
          (fun h => by cases h) fun _ => hm
        rw [hm]
        exact Fits.weaken hC ⟨⟨k1, k2⟩, k3, Nat.le_refl _⟩ j1 j4 (conc_ok hC j3)
      · obtain ⟨k1, k2, k3⟩ := say { i with ok := i.good, out := false } rfl (by simp [Info.good]) rfl rfl (fun _ => hm)
          fun h => absurd h hg
        have hb := ih (.block b) (B := D') (X := Y) hC k1 k2 k3 (by
          simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]
          exact ⟨_, h1, _, by rw [List.length_set]; exact h2, rfl⟩)
        split
        · exact absurd (by assumption) hm
        split at hc
        · cases hc; exact hb
        · obtain ⟨J, h3, h0⟩ := Option.bind_eq_some_iff.mp hc
          cases h0
          obtain ⟨_, j2, j3, j4⟩ := joinEnv_ok h3
          exact hb.weaken hC j2 j4 (conc_ok hC j3) fun _ h => h
    | free x =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨A2, h2, j, h4, h5⟩ := hc
      obtain ⟨hq, h6⟩ := Option.ite_none_right_eq_some.mp h5
      obtain ⟨_, h7, h0⟩ := Option.bind_eq_some_iff.mp h6
      cases h0
      obtain ⟨rfl, e2, f2⟩ := norm_fix h2
      obtain ⟨rfl, henv, f3⟩ := norm_fix h7
      have hle := drop_le (g0 := C.m) A fun z _ => z == C.m + x
      have hinv := h.weaken (conc_le hC f2 hle) (conc_ok hC e2)
      have hx : (C.conc (drop A fun z _ => z == C.m + x))[C.b + x]? = some (C.info j) := by rw [conc_new, h4]; rfl
      have hdead : goodAt (C.conc (drop A fun z _ => z == C.m + x)) (C.b + x) = false := by
        rw [conc_goodAt]
        cases hg : goodAt (drop A fun z _ => z == C.m + x) (C.m + x) with
        | false => rfl
        | true =>
          obtain ⟨j', k1, k2⟩ := goodAt_iff.mp hg
          obtain ⟨_, _, k3, _⟩ := drop_get k1 k2
          simp at k3
      have henv' : EnvOk 0 (C.conc ((drop A fun z _ => z == C.m + x).set (C.m + x) (.empty j.ty))) := conc_ok hC henv
      have hc3 := conc_set (C := C) (drop A fun z _ => z == C.m + x) x (.empty j.ty)
      have hheld := hinv.give (m' := s.mem) (nx := s.next) (j := .empty j.ty) (w := .moved) (Nat.le_of_eq hinv.len)
        (envOk_append_dead (conc_ok hC e2) fun i hi => by rw [List.mem_singleton.mp hi]; rfl) (fun h => by cases h)
        (fun h => absurd rfl h) (fun c => by simp [Val.cnt]) h.fresh (Nat.le_refl _) (fun _ _ h => by cases h) fun _ => rfl
      obtain ⟨m, b1, b2⟩ := hheld.put (x := C.b + x) (Nat.le_of_eq hinv.len) (lookup_lt hx) hdead (hc3 ▸ henv')
      replace b1 := drop_of (hinv.quiet hx hq) b1
      simp only [Stmt.shift, exec, show C.b + x < s.n from hinv.len ▸ lookup_lt hx, ite_true, b1, need, Out.bind]
      exact ⟨⟨f3, henv'⟩, hc3 ▸ b2, Nat.le_refl _⟩
    | first y a b =>
      simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
      obtain ⟨⟨Γ1, t, T⟩, h1, h3⟩ := hc
      dsimp only at h3
      split at h3
      case h_2 => cases h3
      rename_i t
      simp only [Option.bind_eq_some_iff] at h3
      obtain ⟨L, a0, X0, a1, ⟨X1, Z1⟩, a2, X, a3, B0, b0, ⟨Γ2, i⟩, b1, Γ2', b2, ⟨Y1, Z2⟩, b3, Y, b4, D, h6, h0⟩ := h3
      cases h0
      obtain ⟨j1, j2, j3, j4⟩ := joinEnv_ok h6
      obtain ⟨⟨l, F, c, t', xs⟩, c1, _, c2, c3⟩ := pullAt_ok (fns := fns) (pl := ⟨y, []⟩) hC h h1 a0 a1
      obtain ⟨g1, l1, _, hinv, _⟩ := usePlace_ok' (pl := ⟨y, []⟩) hC h h1
      replace c1 : s.loadBuf true ⟨C.b + y, []⟩ = _ := c1
      simp only [Stmt.shift, exec, c1, need, Out.bind]
      cases xs <;> simp only [Val.wt] at c2
      · -- The list is empty, so there is only the buffer to free.
        obtain ⟨g2, g3, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h b0 b1
        obtain ⟨rfl, e2, _⟩ := norm_fix b2
        obtain ⟨m, d1, d2⟩ := inv.dropHeld (k' := s.n) (conc_ok hC e2) fun _ h _ => h
        obtain ⟨hv, hm⟩ := loadBuf_var c1
        rw [hv] at d1
        obtain ⟨_, h5⟩ := Option.ite_none_right_eq_some.mp d1
        cases h5
        have hb := ih (.block b) (B := Y) (X := Z2) (s := { s.setVal (C.b + y) .moved with mem := s.mem.set c false })
          hC g2 (conc_ok hC e2) d2 (by
            simp only [Stmt.shift, check, Option.bind_eq_bind, Option.bind_eq_some_iff]; exact ⟨_, b3, _, b4, rfl⟩)
        exact (hb.since (Nat.le_refl _)).weaken hC j2 j4 (conc_ok hC j3) fun _ h => List.mem_append_right _ h
      · obtain ⟨⟨f1, f2⟩, f3, _, f4⟩ := c3 0 _ _ rfl
        have := ih a (s := (s.write l (.own c t' _)).declare _) hC f1 f2 (f4.declare (Nat.le_refl _) f2) a2
        exact (block_ok hC g1 hinv.len (Nat.le_succ _) this a3).weaken hC j1 j4 (conc_ok hC j3) fun _ h => List.mem_append_left _ h

/-! ## The results -/

/-- The start of a program: no variables, and no caller. -/
def Ctx.main : Ctx := ⟨[], [], fun _ => []⟩

theorem main_ok : Ctx.main.Ok := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro x i h; simp [Ctx.main] at h
  all_goals intros; simp_all [Ctx.main]

theorem Place.shift_zero (pl : Place) : pl.shift 0 = pl := by simp [Place.shift]

theorem Stmt.shift_zero (st : Stmt) : st.shift 0 = st := by
  induction st with
  | letv r => cases r <;> simp [Stmt.shift, Rhs.shift, Place.shift_zero]
  | _ => simp_all [Stmt.shift, Place.shift_zero]

theorem init_live {q : Ptr} {b : Nat} {ρ : List Step} : ¬ Live [] St.init q b ρ := fun h => by
  have := h.1; simp [goodAt] at this

theorem init_ok : Inv St.init.n (Ctx.main.conc []) St.init :=
  ⟨rfl, fun _ => rfl, fun _ _ => rfl, fun h => by simp [Ctx.main, Ctx.conc] at h, fun h => by simp [Ctx.main, Ctx.conc] at h,
    fun h => by simp [Ctx.main, Ctx.conc] at h,
    fun h => absurd h init_live, fun h => absurd h init_live, fun h => absurd h init_live, fun h => absurd h init_live,
    fun h => absurd h init_live, fun h => absurd h init_live, fun h => absurd h init_live, fun h => absurd h init_live,
    fun h => absurd h init_live, fun h => absurd h init_live, fun h => absurd h init_live, fun h => absurd h init_live⟩

/-- When nothing is left, all memory was freed. -/
theorem fits_empty {s s' : St} (h : Fits Ctx.main [] s s') (c : Nat) : s'.mem c = false := by
  obtain ⟨_, h1, _⟩ := h
  have hn : s'.n = 0 := h1.len
  have h3 := h1.cnt c
  rw [hn] at h3
  simp only [sumN] at h3
  cases hm : s'.mem c with
  | false => rfl
  | true => rw [hm] at h3; simp at h3

/-- What is true of every task: it never faults, it only gives values away that have the right type and no pointers,
and it has freed all its memory at the end. All of this is for every answer that it can get. -/
def Safe (fns : List Fn) (r : Out St) : Prop :=
  r.All (Event.Good fns) (fun s => ∀ c, s.mem c = false) fun _ _ => False

/-- The end of a task: every variable is freed. -/
theorem Good.safe {B D : Env} {s s0 : St} (hs : s.n = 0) {r : Out St} (hr : Good fns Ctx.main B [] s0 r)
    (hl : leave [] B 0 = some D) : Safe fns (r.done.bind (St.leave 0)) := by
  obtain rfl : D = [] := by obtain ⟨rfl, _⟩ := norm_fix (leave_norm hl); simp
  have h1 : Good fns Ctx.main B [] s0 r.done := Out.All.done hr fun _ _ ⟨_, h, _⟩ => by cases h
  have h2 := block_ok main_ok (A := []) (s := s) rfl (by rw [hs]; rfl) (by rw [hs]; exact Nat.zero_le _) h1 hl
  rw [hs] at h2
  exact h2.imp (fun _ h => fits_empty h) fun _ _ ⟨_, h, _⟩ => by cases h

theorem accepts_fn {fns : List Fn} {p : Stmt} (h : accepts fns p = true) : Checked fns := by
  simp only [accepts, Bool.and_eq_true] at h
  exact ⟨List.all_eq_true.mp h.1.1, h.1.2⟩

theorem accepted_safe {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) :
    Safe fns (run (fns.map (·.body)) fuel p) := by
  have hF := accepts_fn h
  simp only [accepts, Bool.and_eq_true] at h
  have h1 := h.2
  split at h1
  case h_2 => cases h1
  rename_i B hB
  have hB' := hB
  simp only [check, Option.bind_eq_bind, Option.bind_eq_some_iff] at hB'
  obtain ⟨_, _, D, h2, h3⟩ := hB'
  obtain rfl : D = B := by simpa using (Prod.mk.inj (Option.some.inj h3)).1
  obtain rfl : D = [] := by obtain ⟨rfl, _⟩ := norm_fix (leave_norm h2); simp
  have := exec_ok hF fuel (.block p) main_ok (A := []) rfl
    (fun {x i} h => by simp [Ctx.main, Ctx.conc] at h) init_ok
    (by rw [show Ctx.main.m = 0 from rfl, Stmt.shift_zero]; exact hB)
  rw [show Ctx.main.b = 0 from rfl, Stmt.shift_zero] at this
  exact Out.All.done (this.imp (fun _ h => fits_empty h) fun _ _ ⟨_, h, _⟩ => by cases h) fun _ _ h => h

/-- **Safety.** An accepted program never uses freed or moved memory, never follows a stale pointer,
and never frees a buffer twice. `fuel` limits how many steps are run, so this covers programs that
never finish too. `Tasks.lean` has the same for a program that starts other tasks. -/
theorem accepted_never_faults {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) :
    run (fns.map (·.body)) fuel p ≠ .fault := by
  intro hf
  have := accepted_safe h fuel
  rw [hf] at this
  exact this

/-- **No leaks.** When an accepted program finishes, no buffer is still allocated. -/
theorem accepted_never_leaks {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {s : St}
    (hs : run (fns.map (·.body)) fuel p = .ok s) (c : Nat) : s.mem c = false := by
  have := accepted_safe h fuel
  rw [hs] at this
  exact this c

end Kraken
