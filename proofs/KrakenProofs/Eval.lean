import KrakenProofs.Frames
/-!
# Expressions

If the checker accepts an expression, evaluating it never faults, and the value it gives matches
what the checker says about it.
-/

namespace Kraken

/-! ## Using a place -/

/-- What the checker verified about a use of `pl.f`. -/
structure Use (Γ Δ : Env) (m : Bool) (pl : Place) (f : Fields) (i : Info) (t : Ty) : Prop where
  le : EnvLe Γ Δ
  env : EnvOk Δ
  kill : m = true → ∀ (b : Nat) (ib : Info), Δ[b]? = some ib → ib.good = true →
    ∀ e, e ∈ ib.tgt → e.x = pl.base → Apart e.f.path f.path
  killMut : ∀ (b : Nat) (ib : Info), Δ[b]? = some ib → ib.good = true → ib.ty.isMutRef = true →
    ∀ e, e ∈ ib.tgt → e.x = pl.base → Apart e.f.path f.path
  base : Δ[pl.base]? = some i
  baseOk : i.ok = true
  ty : ∃ t', placeTy i m pl = some t' ∧ fieldTy t' f = some t
  plain : t.plain = true

theorem kill_none {Γ : Env} {m : Bool} {x : Nat} {f : Fields} :
    (m = true → ∀ (b : Nat) (ib : Info), (kill m Γ x f)[b]? = some ib → ib.good = true →
      ∀ e, e ∈ ib.tgt → e.x = x → Apart e.f.path f.path) ∧
    ∀ (b : Nat) (ib : Info), (kill m Γ x f)[b]? = some ib → ib.good = true → ib.ty.isMutRef = true →
      ∀ e, e ∈ ib.tgt → e.x = x → Apart e.f.path f.path := by
  constructor
  · rintro rfl b ib hb hbo; exact killWrite_none hb hbo
  · intro b ib hb hbo hbm
    cases m with
    | true => exact killWrite_none hb hbo
    | false => exact killRead_none hb hbo hbm

theorem usePlace_use {G Γ Δ : Env} {m : Bool} {pl : Place} {f : Fields} {i : Info} {t : Ty}
    (hu : usePlace G Γ m pl f = some (Δ, i, t)) : Use Γ Δ m pl f i t ∧ Δ.take G.length = G := by
  simp only [usePlace, Option.bind_eq_bind, Option.bind_eq_some_iff] at hu
  obtain ⟨Γ1, h1, i1, h2, t1, h3, t2, h4, h5⟩ := hu
  split at h5
  case isFalse => cases h5
  rename_i hpl
  simp only [Option.some.injEq, Prod.mk.injEq] at h5
  obtain ⟨rfl, rfl, rfl⟩ := h5
  obtain ⟨rfl, he, hf⟩ := norm_fix h1
  obtain ⟨hb, hbo⟩ := live_some h2
  exact ⟨⟨kill_le m Γ pl.base f, he, kill_none.1, kill_none.2, hb, hbo, ⟨t1, h3, h4⟩, hpl⟩, hf⟩

theorem checkInt_use {G Γ Δ : Env} {x : Nat} (hc : checkInt G Γ x = some Δ) :
    (∃ i, Use Γ Δ false (.var x) [] i .int) ∧ Δ.take G.length = G := by
  simp only [checkInt, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨Γ1, h1, i, h2, h3⟩ := hc
  split at h3
  case isFalse => cases h3
  rename_i hty
  cases h3
  obtain ⟨rfl, he, hf⟩ := norm_fix h1
  obtain ⟨hb, hbo⟩ := live_some h2
  exact ⟨⟨i, kill_le false Γ x [], he, (kill_none (m := false)).1, (kill_none (m := false)).2, hb, hbo,
    ⟨i.ty, rfl, by rw [hty]; rfl⟩, rfl⟩, hf⟩

/-- What the checker verified inside a function is true of the whole program. -/
theorem Use.conc {C : Ctx} (hC : C.Ok) {A B : Env} {m : Bool} {pl : Place} {f : Fields} {i : Info} {t : Ty}
    (h : Use A B m (pl.shift C.m) f i t) (hB : C.Fix B) :
    Use (C.conc A) (C.conc B) m (pl.shift C.b) f (C.info i) t := by
  have key : ∀ (b : Nat) (ib : Info), (C.conc B)[b]? = some ib → ib.good = true →
      (∀ (b' : Nat) (ib' : Info), B[b']? = some ib' → ib'.good = true → ib'.ty = ib.ty →
        ∀ e, e ∈ ib'.tgt → e.x = (pl.shift C.m).base → Apart e.f.path f.path) →
      ∀ e, e ∈ ib.tgt → e.x = (pl.shift C.b).base → Apart e.f.path f.path := by
    intro b ib hb hg hk e he hx
    rw [shift_base] at hx
    rcases conc_cases hb with ⟨_, h2⟩ | ⟨v, j, rfl, h2, rfl⟩
    · exact absurd hx (old_ne hC h2 hg _ e he)
    · refine spots_frame hC (P := fun e => Apart e.f.path f.path) (fun e he hx => ?_) e he hx
      exact hk _ j h2 hg rfl e he (hx.trans (shift_base _ _).symm)
  refine ⟨conc_le hC hB h.le, conc_ok hC h.env, fun hm b ib hb hg => ?_, fun b ib hb hg hbm => ?_, ?_,
    h.baseOk, ?_, h.plain⟩
  · exact key b ib hb hg fun b' ib' h1 h2 _ => h.kill hm b' ib' h1 h2
  · exact key b ib hb hg fun b' ib' h1 h2 h3 => h.killMut b' ib' h1 h2 (h3 ▸ hbm)
  · have := h.base
    rw [shift_base] at this
    rw [shift_base, conc_new, this]; rfl
  · obtain ⟨t', h1, h2⟩ := h.ty
    exact ⟨t', by cases pl <;> exact h1, h2⟩

/-- `pl.f` was accepted, and it holds the value `u`: in variable `x`, at path `P` followed by the
fields. No other usable pointer gets in the way. -/
structure Access (Γ : Env) (s : St) (m : Bool) (pl : Place) (f : Fields) (i : Info) (t : Ty)
    (x : Nat) (ix : Info) (P : List Step) (c0 : Nat) (u : Val) : Prop where
  base : Γ[pl.base]? = some i
  baseOk : i.ok = true
  root : Γ[x]? = some ix
  rootOk : ix.good = true
  rootTy : ix.ty.isMutRef = false ∨ pl = .var x
  roots : t.noRef = false → x ∈ pl.roots i
  loc : (pl = .var x ∧ P = []) ∨ ∃ r p, pl = .deref r ∧ s.vals r = .ptr p ∧
    p.mutable = i.ty.isMutRef ∧ (m = true → p.mutable = true) ∧ p.root = x ∧ p.path = P ∧ (p.ty.noRef = true → t.noRef = true)
  load : s.loadAt pl f = some (⟨x, P ++ f.path, c0⟩, u)
  at_ : (s.vals x).at (s.slot x) (P ++ f.path) = some (u, c0)
  wt : u.wt false t
  plain : t.plain = true
  kill : m = true → ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true →
    ∀ e, e ∈ ib.tgt → e.x = pl.base → Apart e.f.path f.path
  killMut : ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true → ib.ty.isMutRef = true →
    ∀ e, e ∈ ib.tgt → e.x = pl.base → Apart e.f.path f.path

theorem Access.here {Γ : Env} {s : St} {m : Bool} {pl : Place} {f : Fields} {i : Info} {t : Ty}
    {x : Nat} {ix : Info} {P : List Step} {c0 : Nat} {u : Val}
    (ha : Access Γ s m pl f i t x ix P c0 u) : s.vals x ≠ .moved :=
  at_ne_moved ha.at_ (wt_not_moved ha.wt)

theorem noRef_field {t t' : Ty} {f : Fields} (hf : fieldTy t f = some t') (h : t.noRef = true) :
    t'.noRef = true := by
  induction f generalizing t with
  | nil => simp only [fieldTy, Option.some.injEq] at hf; exact hf ▸ h
  | cons b f ih =>
    cases t <;> cases b <;> simp only [fieldTy, reduceCtorEq] at hf <;>
      simp only [Ty.noRef, Bool.and_eq_true] at h
    · exact ih hf h.1
    · exact ih hf h.2

theorem field_at {v : Val} {t t' : Ty} {f : Fields} (hv : v.wt false t)
    (hf : fieldTy t f = some t') (c : Nat) :
    ∃ u, v.at c f.path = some (u, c) ∧ u.wt false t' := by
  induction f generalizing v t with
  | nil => simp only [fieldTy, Option.some.injEq] at hf; subst hf; exact ⟨v, by simp [Fields.path, Val.at], hv⟩
  | cons b f ih =>
    cases t <;> cases b <;> simp only [fieldTy, reduceCtorEq] at hf
    all_goals
      cases v <;> simp only [Val.wt] at hv
      first
        | (obtain ⟨u, h1, h2⟩ := ih hv.1 hf; exact ⟨u, by simpa [Fields.path, Val.at] using h1, h2⟩)
        | (obtain ⟨u, h1, h2⟩ := ih hv.2 hf; exact ⟨u, by simpa [Fields.path, Val.at] using h1, h2⟩)

theorem Use.ok {Γ Δ : Env} {s : St} {e : Val} (h : Inv Γ s e) {m : Bool} {pl : Place}
    {f : Fields} {i1 : Info} {t2 : Ty} (hu : Use Γ Δ m pl f i1 t2) :
    Inv Δ s e ∧ ∃ x ix P c0 u, Access Δ s m pl f i1 t2 x ix P c0 u := by
  have hinv := h.weaken hu.le hu.env
  refine ⟨hinv, ?_⟩
  have hk1 := hu.kill
  have hk2 := hu.killMut
  have hb := hu.base
  have hbo := hu.baseOk
  have hpl := hu.plain
  obtain ⟨t1, h3, h4⟩ := hu.ty
  have hv := hinv.val hb hbo
  have hlt : pl.base < s.n := hinv.len ▸ lookup_lt hb
  cases pl with
  | var x =>
    simp only [Place.base] at hv hlt hb
    simp only [placeTy, Option.some.injEq] at h3; subst h3
    obtain ⟨u, h6, h7⟩ := field_at hv.wt h4 (s.slot x)
    refine ⟨x, i1, [], s.slot x, u, hb, hbo, hb, good_of_ok hbo, .inr rfl, fun _ => by simp [Place.roots],
      .inl ⟨rfl, rfl⟩, ?_, by simpa using h6, h7, hpl, hk1, hk2⟩
    have hl := load_ok hinv hb (l := ⟨x, [] ++ f.path, s.slot x⟩) rfl (by simpa using h6) h7
    simp [St.loadAt, St.loc, hlt, hl] at hl ⊢
  | deref r =>
    simp only [placeTy] at h3
    split at h3
    case h_2 => cases h3
    rename_i m' t0 hty
    split at h3
    · cases h3
    rename_i hmm
    simp only [Option.some.injEq] at h3; subst h3
    have hw := hv.wt
    simp only [Place.base] at hw hv hlt hb
    have hvt := hinv.env.ty hb (good_of_ok hbo)
    rw [hty] at hw hvt
    cases hval : s.vals r <;> rw [hval] at hw <;> simp only [Val.wt] at hw
    rename_i p
    have hp := hv.ptrs p (by rw [hval]; rfl)
    obtain ⟨v0, h6, h7⟩ := hp.target
    rw [hw.2] at h7
    obtain ⟨u, h8, h9⟩ := field_at h7 h4 p.stamp
    obtain ⟨ix, h10, h11⟩ := hp.root (hinv.env.bor hb (good_of_ok hbo))
    have h12 := hinv.root_plain hp (hw.2 ▸ hvt) h10 h11
    have hat : (s.vals p.root).at (s.slot p.root) (p.path ++ f.path) = some (u, p.stamp) := by
      rw [at_append, h6]; exact h8
    obtain ⟨e, he1, he2, _, he4⟩ := hp.mem
    have hnr : p.ty.noRef = true → t2.noRef = true := fun h => noRef_field h4 (hw.2 ▸ h)
    refine ⟨p.root, ix, p.path, p.stamp, u, hb, hbo, h10, h11, .inl h12,
      fun hn => List.mem_map.mpr ⟨e, List.mem_filter.mpr ⟨he1, by
        cases hf : e.flat with
        | false => rfl
        | true => rw [hnr (he4 hf)] at hn; cases hn⟩, he2⟩,
      .inr ⟨r, p, rfl, hval, by rw [hw.1, hty]; rfl, fun hm => ?_, rfl, rfl, hnr⟩, ?_, hat, h9, hpl, hk1, hk2⟩
    · rw [hw.1]; simpa [hm] using hmm
    · have hl := load_ok hinv h10 (l := ⟨p.root, p.path ++ f.path, p.stamp⟩) rfl hat h9
      simp [St.loadAt, St.loc, hlt, hval, hl]

theorem usePlace_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {e : Val} (h : Inv (C.conc A) s e)
    {m : Bool} {pl : Place} {f : Fields} {i : Info} {t : Ty}
    (hu : usePlace C.G A m (pl.shift C.m) f = some (B, i, t)) :
    C.Fix B ∧ EnvLe A B ∧ Inv (C.conc B) s e ∧ ∃ x ix P c0 u,
      Access (C.conc B) s m (pl.shift C.b) f (C.info i) t x ix P c0 u ∧
      (t.noRef = false → Cov ix.tgt (C.spots ((pl.shift C.m).content B i))) := by
  obtain ⟨h1, h2⟩ := usePlace_use hu
  obtain ⟨h3, x, ix, P, c0, u, h4⟩ := (h1.conc hC h2).ok h
  exact ⟨h2, h1.le, h3, x, ix, P, c0, u, h4,
    fun hn => conc_content hC h2 h1.base h4.root (h4.roots hn) h4.rootTy⟩

/-- Every buffer that a usable variable owns is still allocated. -/
theorem Inv.buffer {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {x : Nat} {ix : Info}
    (hx : Γ[x]? = some ix) {P : List Step} {c0 c1 c : Nat} {t : Ty} {xs : Val}
    (hat : (s.vals x).at c0 P = some (.own c t xs, c1)) : s.mem c = true := by
  have hlt : x < s.n := h.len ▸ lookup_lt hx
  have h1 := cnt_at c hat
  have h2 := le_sumN (fun y => (s.vals y).cnt c) hlt
  have h3 := h.cnt c
  simp only [Val.cnt, ite_true] at h1 h2
  split at h3
  · assumption
  · omega

theorem Access.buf {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {m : Bool} {pl : Place} {f : Fields} {i : Info}
    {t : Ty} {x : Nat} {ix : Info} {P : List Step} {c0 : Nat} {u : Val}
    (ha : Access Γ s m pl f i (.own t) x ix P c0 u) :
    ∃ c xs, u = .own c t xs ∧ xs.wt true t ∧ s.mem c = true ∧
      s.loadBuf pl f = some ⟨⟨x, P ++ f.path, c0⟩, c, t, xs⟩ := by
  have hw := ha.wt
  cases u <;> simp only [Val.wt] at hw
  rename_i c t' xs
  obtain ⟨rfl, hw⟩ := hw
  have hm := h.buffer ha.root ha.at_
  have hl := ha.load
  exact ⟨c, xs, rfl, hw, hm, by simp [St.loadBuf, hl, hm]⟩

/-! ## Describing the result -/

theorem held_simple {Γ : Env} {s : St} {i : Info} {v : Val} (ht : i.ty.varOk = true)
    (hb : BorOk Γ i.tgt) (hw : v.wt false i.ty) (hp : ∀ p, ¬ v.hasP p) : Held Γ s i v :=
  ⟨ht, hb, ⟨hw, fun p h => absurd h (hp p)⟩,
    fun _ _ _ _ p _ h => absurd h (hp p), fun _ _ _ _ _ q _ _ h => absurd h (hp q)⟩

theorem held_int {Γ : Env} {s : St} (n : Int) : Held Γ s ⟨.int, true, [], false⟩ (.int n) :=
  held_simple rfl (fun _ h => by cases h) trivial fun _ h => h

/-- A value whose pointers were all copied out of variable `x`. -/
theorem held_from {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {x : Nat} {ix i : Info}
    (hx : Γ[x]? = some ix) (hxo : ix.good = true) (hxm : s.vals x ≠ .moved) {v : Val} (hw : v.wt false i.ty)
    (hpl : i.ty.plain = true) (ht : i.ty.varOk = true) (hb : BorOk Γ i.tgt)
    (hp : ∀ p, v.hasP p → (s.vals x).hasP p ∧ Cov ix.tgt i.tgt) : Held Γ s i v := by
  have hxv := h.live x ix hx hxo hxm
  refine ⟨ht, hb, ⟨hw, fun p h' => (hxv.ptrs p (hp p h').1).mono (hp p h').2⟩, ?_, ?_⟩
  · intro _ _ _ _ p _ h1 h2
    have := plain_shared hw hpl h1; simp_all
  · intro a ia hal hao p q h1 h2 h3 h4
    have hq := plain_shared hw hpl h3
    by_cases hax : a = x
    · subst hax
      obtain rfl : ix = ia := by rw [hx] at hal; exact Option.some.inj hal
      obtain ⟨_, _, h5⟩ := mutRef_of hxv (h.env.ty hx hxo) h1 h2
      have h6 := (hp q h3).1
      rw [h5] at h6; simp only [Val.hasP] at h6; subst h6; simp_all
    · rcases h.excl a x ia ix hal hx hao hxo hax p q h1 h2 (hp q h3).1 h4 with h' | h' | h'
      · exact .inl (h'.mono (hp q h3).2)
      · exact .inr h'
      · simp_all

theorem Fits.root_apart {e : Spot} {f : Fields} {q Q : List Step} (h : e.Fits [] q)
    (ha : Apart e.f.path f.path) : Apart (([] : List Step) ++ f.path ++ Q) q := by
  have := (ha.left (by simpa using h.pre)).symm.append Q
  simpa using this

/-- A new pointer to a place that was accepted, or to an item of the buffer there. -/
theorem held_ptr {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {m : Bool} {pl : Place} {f : Fields}
    {i : Info} {t t' : Ty} {x : Nat} {ix : Info} {P Q : List Step} {c0 st : Nat} {u v : Val} {it : Bool}
    (ha : Access Γ s m pl f i t x ix P c0 u) (hnr : t.noRef = true → t'.noRef = true)
    (hplain : t'.plain = true) (hQ : Rest it Q) (hb : BorOk Γ (pl.tgts i f it t'.noRef))
    (hat : (s.vals x).at (s.slot x) (P ++ f.path ++ Q) = some (v, st)) (hv : v.wt false t') :
    Held Γ s ⟨.ref m t', true, pl.tgts i f it t'.noRef, false⟩ (.ptr ⟨m, x, P ++ f.path ++ Q, st, t'⟩) := by
  have hbv := h.val ha.base ha.baseOk
  have hbg := good_of_ok ha.baseOk
  have hlt : x < s.n := h.len ▸ lookup_lt ha.root
  -- What was made from the base pointer is also a source of the new pointer.
  have sub : ∀ {r : Nat} (p0 : Ptr) {b : Nat} {q : Ptr}, pl = .deref r → p0.path = P →
      Made i.tgt b q p0 → Made (pl.tgts i f it t'.noRef) b q ⟨m, x, P ++ f.path ++ Q, st, t'⟩ := by
    rintro r p0 b q rfl rfl ⟨e, h1, h2, h3⟩
    exact ⟨e.sub f it t'.noRef, List.mem_append_right _ (List.mem_map.mpr ⟨e, h1, rfl⟩), h2, h3.sub f _ hQ⟩
  have via : ∀ {r : Nat} (p0 : Ptr), pl = .deref r → p0.path = P → i.ty.isMutRef = true →
      Made (pl.tgts i f it t'.noRef) r p0 ⟨m, x, P ++ f.path ++ Q, st, t'⟩ := by
    rintro r p0 rfl rfl hm
    exact ⟨⟨r, f, it, t'.noRef⟩, List.mem_append_left _ (by rw [ite_eq_left hm]; exact List.mem_singleton.mpr rfl), rfl,
      fits_new r f _ hQ _⟩
  refine ⟨hplain, hb, ⟨⟨rfl, rfl⟩, fun p hp => ?_⟩, ?_, ?_⟩
  · simp only [Val.hasP] at hp; subst hp
    refine ⟨?_, hlt, v, hat, hv⟩
    rcases ha.loc with ⟨rfl, rfl⟩ | ⟨r, p, rfl, h1, _, _, rfl, rfl, h9⟩
    · exact ⟨⟨x, f, it, t'.noRef⟩, List.mem_singleton.mpr rfl, rfl, fits_new x f _ hQ [], id⟩
    · obtain ⟨e, h2, h3, h4, h5⟩ := (hbv.ptrs p (by simp only [Place.base, h1]; rfl)).mem
      refine ⟨e.sub f it t'.noRef, List.mem_append_right _ (List.mem_map.mpr ⟨e, h2, rfl⟩), h3, h4.sub f _ hQ,
        fun h => ?_⟩
      simp only [sub_flat, Bool.or_eq_true] at h
      exact h.elim (fun h => hnr (h9 (h5 h))) id
  · intro b ib hbl hbo p q hp hpm hq hr
    simp only [Val.hasP] at hp; subst hp
    simp only at hpm hr ⊢; subst hpm
    have hqo := (h.live b ib hbl hbo (hasP_not_moved hq)).ptrs q hq
    rcases ha.loc with ⟨rfl, rfl⟩ | ⟨r, p0, rfl, h1, h0, h2, h3, h4, _⟩
    · obtain ⟨e, g1, g2, g3, _⟩ := hqo.mem
      exact .inl (Fits.root_apart g3 (ha.kill rfl b ib hbl hbo e g1 (g2.trans hr.symm)))
    · by_cases hbb : b = r
      · subst hbb
        rw [h1] at hq; simp only [Val.hasP] at hq; subst hq
        exact .inr ⟨h2 rfl, via p0 rfl h4 (h0 ▸ h2 rfl)⟩
      · rcases h.excl r b i ib ha.base hbl ha.baseOk hbo (Ne.symm hbb) p0 q (by rw [h1]; rfl)
          (h2 rfl) hq (h3.trans hr) with ⟨e, g1, g2, g3⟩ | h' | h'
        · exact .inl (((((ha.kill rfl b ib hbl hbo e g1 g2).under P).left (h4 ▸ g3.pre)).symm).append Q)
        · exact .inl (((h4 ▸ h').append f.path).append Q)
        · exact .inr ⟨h'.1, sub p0 rfl h4 h'.2⟩
  · intro a ia hal hao p q hp hpm hq hr
    simp only [Val.hasP] at hq; subst hq
    simp only at hr ⊢
    have hav := h.val hal hao
    have hag := good_of_ok hao
    have hmut : ia.ty.isMutRef = true := by
      obtain ⟨_, h1, _⟩ := mutRef_of hav (h.env.ty hal hag) hp hpm
      rw [h1]; rfl
    rcases ha.loc with ⟨rfl, rfl⟩ | ⟨r, p0, rfl, h1, h0, _, h3, h4, _⟩
    · obtain ⟨e, g1, g2, g3, _⟩ := (hav.ptrs p hp).mem
      exact .inr (Fits.root_apart g3 (ha.killMut a ia hal hag hmut e g1 (g2.trans hr))).symm
    · by_cases hab : a = r
      · subst hab
        rw [h1] at hp; simp only [Val.hasP] at hp; subst hp
        exact .inl (via p0 rfl h4 (h0 ▸ hpm))
      · rcases h.excl a r ia i hal ha.base hao hbg hab p p0 hp hpm (by simp only [h1]; rfl)
          (hr.trans h3.symm) with h' | h' | ⟨_, e, g1, g2, g3⟩
        · exact .inl (sub p0 rfl h4 h')
        · exact .inr ((((h4 ▸ h'.symm).append f.path).append Q)).symm
        · exact .inr (((((ha.killMut a ia hal hag hmut e g1 g2).under P).left (h4 ▸ g3.pre)).symm).append Q).symm

/-! ## New memory -/

/-- Allocating fresh buffers for a new value `v`. -/
theorem Inv.alloc {Γ : Env} {s : St} (h : Inv Γ s .moved) {v : Val} {m' : Mem} {nx : Nat}
    (hold : ∀ c, c < s.next → m' c = s.mem c) (hlow : ∀ c, c < s.next → v.cnt c = 0)
    (hnew : ∀ c, s.next ≤ c → v.cnt c = if m' c then 1 else 0)
    (hf : ∀ c, nx ≤ c → m' c = false) : Inv Γ { s with mem := m', next := nx } v := by
  refine ⟨h.len, h.env, fun c => ?_, hf, fun x i hx hi hm => ?_, h.here, h.excl⟩
  · have h1 := h.cnt c
    simp only [Val.cnt] at h1
    show sumN s.n (fun x => (s.vals x).cnt c) + v.cnt c = if m' c then 1 else 0
    by_cases hc : c < s.next
    · rw [hlow c hc, hold c hc]; exact h1
    · rw [h.fresh c (by omega)] at h1
      have := hnew c (by omega)
      simp only [Bool.false_eq_true, ite_false] at h1
      omega
  · exact (h.live x i hx hi hm).transfer (Nat.le_refl _) fun _ _ _ => ⟨rfl, rfl⟩

/-- Everything there is to know about a full copy: it owns each new buffer once, and nothing else. -/
theorem clone_ok (v : Val) (k : Nat) :
    k ≤ (v.clone k).2 ∧ (∀ b t, v.wt b t → (v.clone k).1.wt b t) ∧
    (∀ p, (v.clone k).1.hasP p → v.hasP p) ∧
    (∀ c, (k ≤ c ∧ c < (v.clone k).2 ∧ (v.clone k).1.cnt c = 1) ∨
      (¬ (k ≤ c ∧ c < (v.clone k).2) ∧ (v.clone k).1.cnt c = 0)) := by
  induction v generalizing k with
  | own c0 t xs ih =>
    obtain ⟨h1, h2, h3, h4⟩ := ih (k + 1)
    simp only [Val.clone]
    refine ⟨by omega, fun b t' h => ?_, fun p h => h3 p h, fun c => ?_⟩
    · cases b <;> cases t' <;> simp only [Val.wt] at h ⊢; exact ⟨h.1, h2 _ _ h.2⟩
    · have := h4 c
      simp only [Val.cnt]; split <;> omega
  | pr a b iha ihb =>
    obtain ⟨h1, h2, h3, h4⟩ := iha k
    obtain ⟨g1, g2, g3, g4⟩ := ihb (a.clone k).2
    simp only [Val.clone]
    refine ⟨by omega, fun b t' h => ?_, fun p h => h.imp (h3 p) (g3 p), fun c => ?_⟩
    · cases b <;> cases t' <;> simp only [Val.wt] at h ⊢; exact ⟨h2 _ _ h.1, g2 _ _ h.2⟩
    · have := h4 c; have := g4 c
      simp only [Val.cnt]; omega
  | cons a b iha ihb =>
    obtain ⟨h1, h2, h3, h4⟩ := iha k
    obtain ⟨g1, g2, g3, g4⟩ := ihb (a.clone k).2
    simp only [Val.clone]
    refine ⟨by omega, fun b t' h => ?_, fun p h => h.imp (h3 p) (g3 p), fun c => ?_⟩
    · cases b <;> simp only [Val.wt] at h ⊢; exact ⟨h2 _ _ h.1, g2 _ _ h.2⟩
    · have := h4 c; have := g4 c
      simp only [Val.cnt]; omega
  | _ =>
    simp only [Val.clone]
    refine ⟨Nat.le_refl _, fun _ _ h => h, fun _ h => h, fun c => .inr ⟨by omega, rfl⟩⟩

theorem itemAt_ok {xs : Val} {t : Ty} (h : xs.wt true t) {n : Nat} {p : List Step}
    (hp : xs.itemAt n = some p) (c : Nat) : ∃ u, xs.at c p = some (u, c) ∧ u.wt false t := by
  induction xs generalizing n p with
  | cons a b _ ih =>
    simp only [Val.wt] at h
    cases n with
    | zero =>
      simp only [Val.itemAt, Option.some.injEq] at hp; subst hp
      exact ⟨a, by simp [Val.at], h.1⟩
    | succ n =>
      simp only [Val.itemAt, Option.map_eq_some_iff] at hp
      obtain ⟨q, hq, rfl⟩ := hp
      obtain ⟨u, h1, h2⟩ := ih h.2 hq
      exact ⟨u, by simpa [Val.at] using h1, h2⟩
  | _ => cases n <;> simp [Val.itemAt] at hp

end Kraken
