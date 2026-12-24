import KrakenProofs.Eval
/-!
# Accepted expressions never fault

`eval_ok` covers every form of expression. The value it gives matches what the checker says.
-/

namespace Kraken

theorem checkInt_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {e : Val} {x : Nat} (h : Inv (C.conc A) s e)
    (hc : checkInt C.G A (C.m + x) = some B) :
    C.Fix B ∧ EnvLe A B ∧ Inv (C.conc B) s e ∧ ∃ n, s.loadInt (C.b + x) = some n := by
  obtain ⟨⟨i, h1⟩, h2⟩ := checkInt_use hc
  obtain ⟨h3, x', ix, P, c0, u, h4⟩ := (Use.conc (pl := .var x) hC h1 h2).ok h
  refine ⟨h2, h1.le, h3, ?_⟩
  have hl := h4.load
  have hw := h4.wt
  cases u <;> simp only [Val.wt] at hw
  rename_i n
  simp only [Place.shift] at hl
  exact ⟨n, by simp [St.loadInt, hl]⟩

/-- What the checker verified about taking the value of `y`. -/
structure Take (Γ Γ1 Δ : Env) (y : Nat) (i : Info) : Prop where
  le : EnvLe Γ Γ1
  env1 : EnvOk Γ1
  get : Γ1[y]? = some i
  ok : i.ok = true
  none : ∀ (b : Nat) (ib : Info), Γ1[b]? = some ib → ib.good = true → ∀ e, e ∈ ib.tgt → e.x ≠ y
  eq : Δ = Γ1.set y i.taken
  env : EnvOk Δ
  bor : BorOk Δ i.tgt

theorem takeVar_use {G Γ Δ : Env} {y : Nat} {i : Info} (ht : takeVar G Γ y = some (Δ, i)) :
    ∃ Γ1, Take Γ Γ1 Δ y i ∧ Γ1.take G.length = G ∧ Δ.take G.length = G := by
  simp only [takeVar, Option.bind_eq_bind, Option.bind_eq_some_iff] at ht
  obtain ⟨Γ1, h1, i1, h2, Γ2, h3, h4⟩ := ht
  split at h4
  case isFalse => cases h4
  rename_i hin
  simp only [Option.some.injEq, Prod.mk.injEq] at h4
  obtain ⟨rfl, rfl⟩ := h4
  obtain ⟨rfl, he, hf⟩ := norm_fix h1
  obtain ⟨hy, hyo⟩ := live_some h2
  obtain ⟨rfl, henv, hf'⟩ := norm_fix h3
  exact ⟨_, ⟨drop_le Γ _, he, hy, hyo, fun _ _ => killWrite_whole, rfl, henv, (infoOk_iff hin).2⟩, hf, hf'⟩

theorem Take.conc {C : Ctx} (hC : C.Ok) {A A1 B : Env} {y : Nat} {i : Info} (h : Take A A1 B (C.m + y) i)
    (hA : C.Fix A1) : Take (C.conc A) (C.conc A1) (C.conc B) (C.b + y) (C.info i) := by
  refine ⟨conc_le hC hA h.le, conc_ok hC h.env1, by rw [conc_new, h.get]; rfl, h.ok, fun b ib hb hg => ?_,
    by rw [h.eq, conc_set]; rfl, conc_ok hC h.env, conc_bor hC h.bor⟩
  rcases conc_cases hb with ⟨_, h2⟩ | ⟨v, j, rfl, h2, rfl⟩
  · exact old_ne hC h2 hg _
  · exact spots_ne hC (h.none _ j h2 hg)

theorem Take.ok' {Γ Γ1 Δ : Env} {s : St} {e : Val} {y : Nat} {i : Info} (h : Inv Γ s e)
    (ht : Take Γ Γ1 Δ y i) :
    EnvLe Γ Δ ∧ s.take y = some (s.vals y, s.setVal y .moved) ∧
    (∀ e' : Val, (∀ c, e'.cnt c = e.cnt c + (s.vals y).cnt c) → Inv Δ (s.setVal y .moved) e') ∧
    Held Δ (s.setVal y .moved) i (s.vals y) ∧
    (∀ (j j' : Info) (v : Val), Held Γ s j v → j'.ty = j.ty → Keeps Δ j.tgt j'.tgt →
      (∀ e, e ∈ j'.tgt → e.x ≠ y) → BorOk Δ j'.tgt → Held Δ (s.setVal y .moved) j' v) := by
  obtain ⟨hl, he, hy, hyo, hk, rfl, henv, hb⟩ := ht
  have h1' := h.weaken hl he
  have hyg := good_of_ok hyo
  have hle := hl.trans (set_taken_le hy hyg)
  refine ⟨hle, ?_, fun e' he => (h1'.take hy hyo hk henv he).2, h1'.held_take hy hyo hk hb,
    fun j j' v hj hty hjk hjy hjb => ?_⟩
  · exact (h1'.take (e' := .pr e (s.vals y)) hy hyo hk henv fun c => rfl).1
  · have h5 := hj.weaken h hle hty hjk hjb
    refine ⟨h5.ty, h5.bor, ?_, ?_, ?_⟩
    · refine h5.val.transfer (Nat.le_refl _) fun z hz _ => ?_
      simp [hjy z hz]
    · intro b ib hb hib p q hp hpm hq hr
      refine h5.muts b ib hb hib p q hp hpm ?_ hr
      simp only [setVal_vals] at hq; split at hq
      · exact hq.elim
      · exact hq
    · intro a ia ha hia p q hp hpm hq hr
      refine h5.any a ia ha hia p q ?_ hpm hq hr
      simp only [setVal_vals] at hp; split at hp
      · exact hp.elim
      · exact hp

theorem takeVar_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {e : Val} {y : Nat} {i : Info}
    (h : Inv (C.conc A) s e) (ht : takeVar C.G A (C.m + y) = some (B, i)) :
    C.Fix B ∧ i.ok = true ∧ EnvLe A B ∧
    s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧
    (∀ e' : Val, (∀ c, e'.cnt c = e.cnt c + (s.vals (C.b + y)).cnt c) →
      Inv (C.conc B) (s.setVal (C.b + y) .moved) e') ∧
    Held (C.conc B) (s.setVal (C.b + y) .moved) (C.info i) (s.vals (C.b + y)) ∧
    (∀ (j j' : Info) (v : Val), Held (C.conc A) s j v → j'.ty = j.ty → Keeps (C.conc B) j.tgt j'.tgt →
      (∀ e, e ∈ j'.tgt → e.x ≠ C.b + y) → BorOk (C.conc B) j'.tgt →
      Held (C.conc B) (s.setVal (C.b + y) .moved) j' v) := by
  obtain ⟨A1, h1, h2, h3⟩ := takeVar_use ht
  have hle : EnvLe A B := by
    rw [h1.eq]; exact h1.le.trans (set_taken_le h1.get (good_of_ok h1.ok))
  obtain ⟨_, a2, a3, a4, a5⟩ := (h1.conc hC h2).ok' h
  exact ⟨h3, h1.ok, hle, a2, a3, a4, a5⟩

theorem tgtFor_mem {t : Ty} {b : Bool} {v : Val} {l : List Spot} (hv : v.wt b t) {p : Ptr}
    (hp : v.hasP p) {l' : List Spot} (h : t.noRef = false → Cov l' l) :
    Cov l' (tgtFor t l) := by
  unfold tgtFor
  split
  · exact absurd hp (noRef_hasP hv (by assumption) p)
  · exact h (by simpa using (by assumption : ¬ t.noRef = true))

/-- A held value with no `&mut` in it isn't affected by a change to `x` that it can't see. -/
theorem Held.afterWrite {Γ : Env} {s : St} {i : Info} {v new : Val} (h : Held Γ s i v) {x : Nat}
    (hpl : i.ty.plain = true) (hr : ∀ q, v.hasP q → q.root ≠ x)
    (hnew : ∀ p, new.hasP p → (s.vals x).hasP p) :
    Held Γ (s.setVal x new) i v := by
  refine ⟨h.ty, h.bor, ⟨h.val.wt, fun p hp => ?_⟩, ?_, ?_⟩
  · exact (h.val.ptrs p hp).transfer (Nat.le_refl _) (by simp [hr p hp]) rfl
  · intro _ _ _ _ p _ h1 h2
    have := plain_shared h.val.wt hpl h1; simp_all
  · intro a ia ha hia p q hp hpm hq hrt
    refine h.any a ia ha hia p q ?_ hpm hq hrt
    simp only [setVal_vals] at hp
    split at hp
    · rename_i hax; exact hax ▸ hnew p hp
    · exact hp

def EvalOk (Δ : Env) (i : Info) (s : St) : Out (Val × St) → Prop
  | .ok (v, s') => Inv Δ s' v ∧ Held Δ s' i v ∧ s'.n = s.n
  | .stop => True
  | _ => False

/-- Holding a value with no buffers changes nothing. -/
theorem Inv.hold {Γ : Env} {s : St} (h : Inv Γ s .moved) {v : Val} (hv : ∀ c, v.cnt c = 0) :
    Inv Γ s v :=
  { h with cnt := fun c => by have := h.cnt c; simp only [Val.cnt] at this; rw [hv c]; exact this }

theorem clone_step {Γ : Env} {s : St} (h : Inv Γ s .moved) {pl : Place} {f : Fields} {i : Info}
    {t : Ty} {x : Nat} {ix : Info} {P : List Step} {c0 : Nat} {u : Val}
    (ha : Access Γ s false pl f i t x ix P c0 u) {l : List Spot} (hl : t.noRef = false → Cov ix.tgt l)
    (hb : BorOk Γ (tgtFor t l)) :
    let v := u.clone s.next
    let s' : St := { s with
      mem := fun c => if s.next ≤ c ∧ c < v.2 then true else s.mem c, next := v.2 }
    Inv Γ s' v.1 ∧
      Held Γ s' ⟨t, true, tgtFor t l, false⟩ v.1 := by
  obtain ⟨c1, c2, c3, c4⟩ := clone_ok u s.next
  have h' : Inv Γ { s with
      mem := fun c => if s.next ≤ c ∧ c < (u.clone s.next).2 then true else s.mem c,
      next := (u.clone s.next).2 } (u.clone s.next).1 := by
    refine h.alloc (fun c hc => ?_) (fun c hc => ?_) (fun c hc => ?_) (fun c hc => ?_)
    · exact ite_eq_right (fun h => by omega)
    · have := c4 c; omega
    · by_cases h1 : c < (u.clone s.next).2
      · have := c4 c; simp [hc, h1]; omega
      · have := c4 c; simp [h1, h.fresh c hc]; omega
    · rw [ite_eq_right (fun h => by omega)]; exact h.fresh c (by omega)
  refine ⟨h', ?_⟩
  have hw := c2 _ _ ha.wt
  have hv : t.varOk = true := by
    have := ha.plain
    cases t with
    | ref m t => simp only [Ty.plain, Bool.and_eq_true] at this; exact this.2
    | _ => exact this
  exact held_from h' ha.root ha.rootOk ha.here hw ha.plain hv hb fun p hp =>
    ⟨hasP_at ha.at_ (c3 p hp), tgtFor_mem hw hp hl⟩

theorem new_step {Γ : Env} {s : St} (h : Inv Γ s .moved) {t : Ty} (ht : t.plain = true) :
    let s' : St := { s with mem := s.mem.set s.next true, next := s.next + 1 }
    Inv Γ s' (.own s.next t .nil) ∧
      Held Γ s' ⟨.own t, true, [], false⟩ (.own s.next t .nil) := by
  constructor
  · refine h.alloc (fun c hc => ?_) (fun c hc => ?_) (fun c hc => ?_) (fun c hc => ?_)
    · simp [Mem.set, Nat.ne_of_lt hc]
    · simp [Val.cnt]; omega
    · by_cases hcn : c = s.next
      · subst hcn; simp [Val.cnt, Mem.set]
      · simp [Val.cnt, Mem.set, hcn, h.fresh c hc, Ne.symm hcn]
    · simp only [Mem.set]
      rw [ite_eq_right (by omega)]; exact h.fresh c (by omega)
  · exact held_simple ht (fun _ h => by cases h) ⟨rfl, trivial⟩ fun _ h => h

/-- The place that was accepted is the one that `Inv.write` changes. -/
theorem Access.dest {Γ : Env} {s : St} {pl : Place} {f : Fields} {i : Info} {t : Ty} {x : Nat} {ix : Info}
    {P : List Step} {c0 : Nat} {u : Val} (ha : Access Γ s true pl f i t x ix P c0 u) :
    (x = pl.base ∧ P ++ f.path = f.path) ∨ ∃ p, s.vals pl.base = .ptr p ∧ p.mutable = true ∧
      p.root = x ∧ P ++ f.path = p.path ++ f.path := by
  rcases ha.loc with ⟨rfl, rfl⟩ | ⟨r, p, rfl, h1, _, h2, h3, h4, _⟩
  · exact .inl ⟨rfl, rfl⟩
  · exact .inr ⟨p, h1, h2 rfl, h3, by rw [h4]⟩

theorem set_same {Γ : Env} {x : Nat} {ix : Info} (hx : Γ[x]? = some ix) :
    Γ.set x { ix with tgt := ix.tgt ++ [] } = Γ := by
  rw [List.append_nil]
  refine List.ext_getElem? fun y => ?_
  rw [List.getElem?_set]
  split
  · rename_i h; subst h; rw [ite_eq_left (lookup_lt hx)]; exact hx.symm
  · rfl

theorem pop_step {Γ : Env} {s : St} (h : Inv Γ s .moved) {pl : Place} {f : Fields} {i : Info} {t : Ty}
    {x : Nat} {ix : Info} {P : List Step} {c0 c : Nat} {a rest : Val}
    (ha : Access Γ s true pl f i (.own t) x ix P c0 (.own c t (.cons a rest)))
    {l : List Spot} (hl : t.noRef = false → Cov ix.tgt l) (hb : BorOk Γ (tgtFor t l)) :
    Inv Γ (s.write ⟨x, P ++ f.path, c0⟩ (.own c t rest)) a ∧
    Held Γ (s.write ⟨x, P ++ f.path, c0⟩ (.own c t rest)) ⟨t, true, tgtFor t l, false⟩ a := by
  have hat := ha.at_
  have hw := ha.wt
  simp only [Val.wt, true_and] at hw
  have hxv := h.live x ix ha.root ha.rootOk ha.here
  have hpl : t.plain = true := ha.plain
  have hsub : ∀ q, (Val.own c t rest).hasP q → (Val.own c t (.cons a rest)).hasP q :=
    fun q hq => .inr hq
  have hinv := h.write (T := .own t) (w := .own c t rest) (e' := a) (m' := s.mem) (tg := [])
    (nx := s.next) ha.base ha.baseOk (ha.kill rfl) ha.root ha.rootOk ha.dest hat ha.wt ha.plain ⟨rfl, hw.2⟩
    (fun _ h => by cases h) (fun _ h => by cases h) (fun q hq => .inl (hsub q hq))
    (fun c' => by simp only [Val.cnt]; omega) h.fresh
  rw [set_same ha.root] at hinv
  refine ⟨hinv, ?_⟩
  have hap : ∀ p, a.hasP p → (s.vals x).hasP p := fun p hp => hasP_at hat (.inl hp)
  refine Held.afterWrite (held_from h ha.root ha.rootOk ha.here hw.1 hpl ?_ hb (fun p hp => ?_))
    hpl (fun q hq hqx => ?_) (fun p hp => ?_)
  · cases t with
    | ref m t => simp only [Ty.plain, Bool.and_eq_true] at hpl; exact hpl.2
    | _ => exact hpl
  · exact ⟨hap p hp, tgtFor_mem hw.1 hp hl⟩
  · have hqx : q.root = x := hqx
    obtain ⟨e, h1, h2, _⟩ := (hxv.ptrs q (hap q hq)).mem
    exact h.env.self ha.root ha.rootOk e h1 (h2.trans hqx)
  · rcases hasP_set hp with h1 | h1
    · exact h1
    · exact hasP_at hat (hsub p h1)

/-- Only the type and the places matter for a held value. -/
theorem Held.to {Γ : Env} {s : St} {i j : Info} {e : Val} (h : Held Γ s i e) (h1 : j.ty = i.ty)
    (h2 : j.tgt = i.tgt) : Held Γ s j e := by
  obtain ⟨a, b, ⟨c, d⟩, m, n⟩ := h
  rw [← h1] at a c
  rw [← h2] at b d m n
  exact ⟨a, b, ⟨c, d⟩, m, n⟩

/-- A value whose type has no pointers points at nothing. -/
theorem Held.tgtFor {Γ : Env} {s : St} {i : Info} {e : Val} (h : Held Γ s i e) :
    Held Γ s { i with tgt := tgtFor i.ty i.tgt } e := by
  unfold Kraken.tgtFor
  split
  · exact held_simple h.ty (fun _ h => by cases h) h.val.wt (noRef_hasP h.val.wt (by assumption))
  · exact h

/-- Every form of expression, inside any function. -/
theorem eval_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {r : Rhs} {i : Info}
    (hA : C.Fix A) (h : Inv (C.conc A) s .moved)
    (hc : checkRhs C.G A (r.shift C.m) = some (B, i)) (hi : infoOk B i = true) :
    C.Fix B ∧ A.length = B.length ∧ i.ok = true ∧ EvalOk (C.conc B) (C.info i) s (eval (r.shift C.b) s) := by
  obtain ⟨hity, hibor⟩ := infoOk_iff hi
  have hibor := conc_bor hC hibor
  cases r with
  | int n =>
    simp only [Rhs.shift, checkRhs, Option.some.injEq, Prod.mk.injEq] at hc
    obtain ⟨rfl, rfl⟩ := hc
    exact ⟨hA, rfl, rfl, h.hold fun _ => rfl, held_int n, rfl⟩
  | add y z =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ1, h1, Γ2, h2, _, _, h3⟩ := hc
    simp only [Option.some.injEq, Prod.mk.injEq] at h3
    obtain ⟨rfl, rfl⟩ := h3
    obtain ⟨_, l1, i1, a, ha⟩ := checkInt_ok hC h h1
    obtain ⟨f2, l2, i2, b, hb⟩ := checkInt_ok hC i1 h2
    simp only [Rhs.shift, eval, ha, hb, need, Out.bind]
    exact ⟨f2, l1.len.trans l2.len, trivial, i2.hold fun _ => rfl, held_int _, rfl⟩
  | new t =>
    simp only [Rhs.shift, checkRhs] at hc
    split at hc
    case isFalse => cases hc
    rename_i ht
    simp only [Option.some.injEq, Prod.mk.injEq] at hc
    obtain ⟨rfl, rfl⟩ := hc
    exact ⟨hA, rfl, rfl, (new_step h ht).1, (new_step h ht).2, rfl⟩
  | move y =>
    obtain ⟨f1, h1, l1, h2, h3, h4, _⟩ := takeVar_ok hC h hc
    simp only [Rhs.shift, eval, h2, need]
    exact ⟨f1, l1.len, h1, h3 _ fun c => by simp [Val.cnt], h4, rfl⟩
  | copy pl f =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, i1, t⟩, h1, h2⟩ := hc
    obtain ⟨f1, l1, hinv, x, ix, P, c0, u, ha, hl⟩ := usePlace_ok hC h h1
    have hw := ha.wt
    simp only [Rhs.shift, eval, ha.load, need, Out.bind]
    dsimp only at h2
    split at h2
    · simp only [Option.some.injEq, Prod.mk.injEq] at h2
      obtain ⟨rfl, rfl⟩ := h2
      cases u <;> simp only [Val.wt] at hw
      exact ⟨f1, l1.len, rfl, hinv.hold fun _ => rfl, held_int _, rfl⟩
    · simp only [Option.some.injEq, Prod.mk.injEq] at h2
      obtain ⟨rfl, rfl⟩ := h2
      cases u <;> simp only [Val.wt] at hw
      rename_i p
      simp only [hw.1, Bool.false_eq_true, ite_false]
      refine ⟨f1, l1.len, trivial, hinv.hold fun _ => rfl, ?_, rfl⟩
      exact held_from hinv ha.root ha.rootOk ha.here hw ha.plain hity hibor
        (fun q hq => ⟨hasP_at ha.at_ hq, hl rfl⟩)
    · cases h2
  | clone pl f =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, i1, t⟩, h1, h2⟩ := hc
    obtain ⟨f1, l1, hinv, x, ix, P, c0, u, ha, hl⟩ := usePlace_ok hC h h1
    simp only [Option.some.injEq, Prod.mk.injEq] at h2
    obtain ⟨rfl, rfl⟩ := h2
    simp only [spots_tgtFor] at hibor
    simp only [Rhs.shift, eval, ha.load, need, Out.bind]
    have := clone_step hinv ha hl hibor
    exact ⟨f1, l1.len, trivial, this.1, this.2.to rfl (spots_tgtFor C _ _), rfl⟩
  | borrow m t pl f =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, i1, t'⟩, h1, h2⟩ := hc
    obtain ⟨f1, l1, hinv, x, ix, P, c0, u, ha, _⟩ := usePlace_ok hC h h1
    split at h2
    case isFalse => cases h2
    rename_i ht
    subst ht
    simp only [Option.some.injEq, Prod.mk.injEq] at h2
    obtain ⟨rfl, rfl⟩ := h2
    simp only [spots_tgts] at hibor
    simp only [Rhs.shift, eval, ha.load, need, Out.bind]
    have := held_ptr hinv ha (Q := []) (it := false) id ha.plain (by simp [Rest]) hibor (by simpa using ha.at_) ha.wt
    rw [List.append_nil] at this
    exact ⟨f1, l1.len, trivial, hinv.hold fun _ => rfl, this.to rfl (spots_tgts C pl i1 f false _), rfl⟩
  | item m t pl f y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ0, h0, ⟨Γ1, i1, t'⟩, h1, _, _, h2⟩ := hc
    obtain ⟨_, l0, hinv0, n, hn⟩ := checkInt_ok hC h h0
    obtain ⟨f1, l1, hinv, x, ix, P, c0, u, ha, _⟩ := usePlace_ok hC hinv0 h1
    split at h2
    case isFalse => cases h2
    rename_i ht
    subst ht
    simp only [Option.some.injEq, Prod.mk.injEq] at h2
    obtain ⟨rfl, rfl⟩ := h2
    simp only [spots_tgts] at hibor
    obtain ⟨c, xs, rfl, hxs, _, hbuf⟩ := ha.buf hinv
    refine ⟨f1, l0.len.trans l1.len, rfl, ?_⟩
    simp only [Rhs.shift, eval, hn, hbuf, need, Out.bind]
    split
    · trivial
    split
    · rename_i p hp
      obtain ⟨v, h3, h4⟩ := itemAt_ok hxs hp c
      refine ⟨hinv.hold fun _ => rfl, ?_, rfl⟩
      have := held_ptr (t' := t) hinv ha (Q := .inn :: p) (it := true) id ha.plain ⟨p, rfl⟩ hibor (by
        rw [at_append, ha.at_]; exact h3) h4
      exact this.to rfl (spots_tgts C pl i1 f true _)
    · trivial
  | pop pl f =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, i1, t⟩, h1, h2⟩ := hc
    obtain ⟨f1, l1, hinv, x, ix, P, c0, u, ha, hl⟩ := usePlace_ok hC h h1
    dsimp only at h2
    split at h2
    case h_2 => cases h2
    simp only [Option.some.injEq, Prod.mk.injEq] at h2
    obtain ⟨rfl, rfl⟩ := h2
    simp only [spots_tgtFor] at hibor
    obtain ⟨c, xs, rfl, hxs, _, hbuf⟩ := ha.buf hinv
    refine ⟨f1, l1.len, rfl, ?_⟩
    simp only [Rhs.shift, eval, hbuf, need, Out.bind]
    cases xs with
    | cons a rest =>
      have := pop_step hinv ha hl hibor
      exact ⟨this.1, this.2.to rfl (spots_tgtFor C _ _), rfl⟩
    | _ => trivial
  | len pl f =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, i1, t⟩, h1, h2⟩ := hc
    obtain ⟨f1, l1, hinv, x, ix, P, c0, u, ha, _⟩ := usePlace_ok hC h h1
    dsimp only at h2
    split at h2
    case h_2 => cases h2
    simp only [Option.some.injEq, Prod.mk.injEq] at h2
    obtain ⟨rfl, rfl⟩ := h2
    obtain ⟨c, xs, rfl, hxs, _, hbuf⟩ := ha.buf hinv
    simp only [Rhs.shift, eval, hbuf, need, Out.bind]
    exact ⟨f1, l1.len, trivial, hinv.hold fun _ => rfl, held_int _, rfl⟩
  | pair y z =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, iy⟩, h1, ⟨Γ2, iz⟩, h2, h3⟩ := hc
    split at h3
    case isFalse => cases h3
    rename_i hok
    simp only [Bool.and_eq_true] at hok
    simp only [Option.some.injEq, Prod.mk.injEq] at h3
    obtain ⟨rfl, rfl⟩ := h3
    obtain ⟨_, _, l1, a2, a3, a4, _⟩ := takeVar_ok hC h h1
    have hinv := a3 (s.vals (C.b + y)) fun c => by simp [Val.cnt]
    obtain ⟨f2, _, l2, b2, b3, b4, b5⟩ := takeVar_ok hC hinv h2
    have hy := b5 (C.info iy) (C.info (iy.trim Γ2)) _ a4 rfl (conc_keeps hC f2 (Keeps.trim _ _))
      (spots_ne hC (all_ne hok.2)) (conc_bor hC (infoOk_iff hok.1).2)
    simp only [spots_append] at hibor
    simp only [Rhs.shift, eval, a2, b2, need, Out.bind]
    refine ⟨f2, l1.len.trans l2.len, trivial, b3 _ fun c => rfl, ?_, rfl⟩
    have hw : ((s.vals (C.b + y)).pr ((s.setVal (C.b + y) .moved).vals (C.b + z))).wt false (.pair iy.ty iz.ty) :=
      ⟨hy.val.wt, b4.val.wt⟩
    have hl : Cov (C.spots (iy.trim Γ2).tgt) (C.spots (iy.trim Γ2).tgt ++ C.spots iz.tgt) :=
      .of_sub fun _ h => List.mem_append_left _ h
    have hr' : Cov (C.spots iz.tgt) (C.spots (iy.trim Γ2).tgt ++ C.spots iz.tgt) :=
      .of_sub fun _ h => List.mem_append_right _ h
    suffices Held (C.conc Γ2) ((s.setVal (C.b + y) .moved).setVal (C.b + z) .moved)
        ⟨.pair iy.ty iz.ty, true, C.spots (iy.trim Γ2).tgt ++ C.spots iz.tgt, false⟩
        ((s.vals (C.b + y)).pr ((s.setVal (C.b + y) .moved).vals (C.b + z))) by
      exact this.to rfl (spots_append C _ _)
    refine ⟨hity, hibor, ⟨hw, fun p hp => ?_⟩, ?_, ?_⟩
    · rcases hp with hp | hp
      · exact (hy.val.ptrs p hp).mono hl
      · exact (b4.val.ptrs p hp).mono hr'
    · intro _ _ _ _ p _ h1 h2
      have := plain_shared hw hity h1; simp_all
    · intro a ia ha hia p q hp hpm hq hr
      rcases hq with hq | hq
      · exact (hy.any a ia ha hia p q hp hpm hq hr).imp (·.mono hl) id
      · exact (b4.any a ia ha hia p q hp hpm hq hr).imp (·.mono hr') id

end Kraken
