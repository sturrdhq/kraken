import KrakenProofs.Eval
/-!
# Accepted expressions never fault

`eval_ok` covers every form of expression. The value it gives matches what the checker says.
-/

namespace Kraken

variable [Defs]

theorem usePlace_ok' {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} (h : Inv s.n (C.conc A) s) {m : Bool} {pl : Place}
    {t : Ty} {T : List Spot} (hu : usePlace C.G A m (pl.shift C.m) = some (B, t, T)) :
    C.Fix B ∧ EnvLe C.m A B ∧ EnvOk C.m B ∧ Inv s.n (C.conc B) s ∧ ∃ l F u, s.loadAt m (pl.shift C.b) = some ⟨l, F, u⟩ ∧
      (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp) ∧ u.wt false t ∧
      Reach s.n (C.conc B) s m [] l F (C.spots T) t := by
  refine usePlace_ok hC h (.refl _) (fun _ _ => rfl) rfl ?_ hu
  have h1 := usePlace_lt hu
  simp only [Place.shift] at h1
  rw [h.len, conc_len]; omega

theorem checkInt_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} (h : Inv s.n (C.conc A) s) {x : Nat}
    (hc : checkInt C.G A (C.m + x) = some B) :
    C.Fix B ∧ EnvLe C.m A B ∧ EnvOk C.m B ∧ Inv s.n (C.conc B) s ∧ ∃ n, s.loadInt (C.b + x) = some n := by
  simp only [checkInt, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨⟨B', t, T⟩, h1, h2⟩ := hc
  dsimp only at h2
  split at h2
  case isFalse => cases h2
  rename_i ht
  cases h2; subst ht
  obtain ⟨h3, h4, h5, h6, l, F, u, h7, hat, h8, hr⟩ := usePlace_ok' (pl := ⟨x, []⟩) hC h h1
  refine ⟨h3, h4, h5, h6, ?_⟩
  cases u <;> simp only [Val.wt] at h8
  rename_i n
  simp only [Place.shift] at h7
  exact ⟨n, by simp [St.loadInt, h7]⟩

/-- Take a variable's value and hold it. -/
theorem takeVar_ok {C : Ctx} (hC : C.Ok) {A B : Env} {k : Nat} {s : St} (h : Inv k (C.conc A) s) {y : Nat}
    (ht : takeVar C.G A (C.m + y) = some B) :
    C.Fix B ∧ EnvOk C.m B ∧ ∃ A1 i, C.Fix A1 ∧ EnvLe C.m A A1 ∧ A1[C.m + y]? = some i ∧ i.ok = true ∧ i.lent = [] ∧
      B = A1.set (C.m + y) i.taken ++ [i] ∧
      s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧
      Inv k (C.conc B) ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))) := by
  simp only [takeVar, Option.bind_eq_bind, Option.bind_eq_some_iff] at ht
  obtain ⟨A1, h1, i, h2, h3⟩ := ht
  split at h3
  case isFalse => cases h3
  rename_i hfree
  obtain ⟨rfl, he, hf⟩ := norm_fix h1
  obtain ⟨hy, hyo⟩ := live_some h2
  obtain ⟨rfl, henv, hf'⟩ := norm_fix h3
  have hle := kill_le (g0 := C.m) true A (C.m + y) []
  have hlent : i.lent = [] := by
    cases hl : i.lent with
    | nil => rfl
    | cons a l => simp [Info.free, hl, meets] at hfree
  have hinv := h.weaken (conc_le hC hf hle) (conc_ok hC he)
  have hcB : C.conc ((kill true A (C.m + y) []).set (C.m + y) i.taken ++ [i]) =
      (C.conc (kill true A (C.m + y) [])).set (C.b + y) (C.info i).taken ++ [C.info i] := by
    rw [conc_append (by simpa using Ctx.Fix.len hf), conc_set]; rfl
  have henv' : EnvOk 0 (C.conc ((kill true A (C.m + y) []).set (C.m + y) i.taken ++ [i])) := conc_ok hC henv
  rw [hcB] at henv'
  have := hinv.take (y := C.b + y) (iy := C.info i) (by rw [conc_new, hy]; rfl) hyo hlent (fun {b ib} hb hg e he hx => by
    rcases conc_cases hb with ⟨_, h4⟩ | ⟨v, j, _, h4, rfl⟩
    · exact old_ne hC h4 hg _ e he hx
    · obtain ⟨a, a1, a2, rfl⟩ := spots_frame hC he hx
      exact (kill_get h4 hg a a1 a2 (.inl rfl)).2 List.nil_prefix) henv'
  refine ⟨hf', henv, _, i, hf, hle, hy, hyo, hlent, rfl, this.1, ?_⟩
  rw [hcB]; exact this.2

/-! ## New values -/

theorem give_ok {C : Ctx} (hC : C.Ok) {A B : Env} (hA : C.Fix A) {t : Ty} {l : List Spot}
    (h : give C.G A t l = some B) : (C.Fix B ∧ EnvOk 0 (C.conc B)) ∧ B.length = A.length + 1 ∧ EnvOk 0 (C.conc A ++ [.new t (C.spots l)]) ∧
      C.conc B = C.conc A ++ [.new t (C.spots l)] := by
  obtain ⟨rfl, h1, h2⟩ := norm_fix h
  have h3 : C.conc (A ++ [.new t l]) = C.conc A ++ [.new t (C.spots l)] := by rw [conc_append hA.len]; rfl
  exact ⟨⟨h2, conc_ok hC h1⟩, by simp, h3 ▸ conc_ok hC h1, h3⟩

/-- A value with no pointers and no buffers. -/
theorem Inv.giveInt {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {l : List Spot} (n : Int)
    (henv : EnvOk 0 (Γ ++ [.new .int l])) : Inv k (Γ ++ [.new .int l]) (s.hold (.int n)) :=
  h.give (m' := s.mem) (nx := s.next) hk henv (fun _ => by simp) (fun _ => trivial) (fun c => by simp [Val.cnt]) h.fresh
    (Nat.le_refl _) fun ρ q _ hq => by
      cases ρ with
      | nil => cases hq
      | cons a ρ => cases a <;> cases hq

theorem Inv.giveFn {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {l : List Spot} {f n : Nat}
    (hf : Defs.Fits f n) (henv : EnvOk 0 (Γ ++ [.new (.fn n) l])) : Inv k (Γ ++ [.new (.fn n) l]) (s.hold (.fn f n)) :=
  h.give (m' := s.mem) (nx := s.next) hk henv (fun _ => by simp) (fun _ => ⟨rfl, hf⟩) (fun c => by simp [Val.cnt]) h.fresh
    (Nat.le_refl _) fun ρ q _ hq => by
      cases ρ with
      | nil => cases hq
      | cons a ρ => cases a <;> cases hq

/-- One more step to a wider function type. -/
theorem fits_step {f k n : Nat} (h : Defs.Fits f k) (hn : (k = n || Defs.pairs.contains (k, n)) = true) : Defs.Fits f n := by
  simp only [Bool.or_eq_true, decide_eq_true_eq, List.contains_iff_mem] at hn
  rcases hn with rfl | hn
  · exact h
  · exact h.step hn

/-- The checker knows what a stored pointer depends on. -/
theorem stored {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {k : Nat} {s : St} (h : Inv k (C.conc A) s) {t : Ty}
    {T L : List Spot} {ty : Bool} (hc : content A t T ty = some L) {e : Spot} (he : e ∈ C.spots T) (h1 : e.thru = false)
    (h2 : e.flat = false) {q : Ptr} {ρ π : List Step} (hl : Live (C.conc A) s q e.x π) (ht : t.refAt ρ)
    (hin : e.In ρ π) (hm : q.mutable = true → t.plain = false) {thr : Bool} {x : Nat} {P : List Step}
    (hd : Dep (C.conc A) q e.x π thr x P) (hty : ty = true → t.isRef = true → t = .ref q.mutable q.ty) :
    Ent (C.spots L) thr x P ρ q.to.noRef q.mutable := by
  obtain ⟨j, h3, h4⟩ := hd
  have hw := h.wt h3 (goodAt_get hl.1 h3) hl.ne_moved
  exact conc_content hC hA hc he h1 h2 h3 ht hin (refAt_ptr hw hl.2) hm h4 fun k1 k2 _ _ k3 k4 k5 =>
    (leaf_ptr hw hl.2 k3 k4 k5).trans (hty k1 k2).symm

theorem ptr_plain {v : Val} {t : Ty} {ρ : List Step} {q : Ptr} (hv : v.wt false t) (hq : v.get ρ = some (.ptr q))
    (hm : q.mutable = true) : t.plain = false := by
  cases h : t.plain with
  | false => rfl
  | true => have := at_plain (wt_ptr hv hq) h; simp [hm] at this

/-- The pointers in the value at a place that was reached. -/
theorem Reach.stored {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {k : Nat} {s : St} (h : Inv k (C.conc A) s)
    {m : Bool} {l : Loc} {F : Trail} {T L : List Spot} {t : Ty} (hr : Reach k (C.conc A) s m [] l F (C.spots T) t) {ty : Bool}
    (hc : content A t T ty = some L) {u : Val} (hu : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp))
    (hw : u.wt false t) {q : Ptr} {ρ : List Step} (hq : u.get ρ = some (.ptr q)) :
    Live (C.conc A) s q l.root (l.path ++ ρ) ∧ ∀ thr x P, Dep (C.conc A) q l.root (l.path ++ ρ) thr x P →
      Ent (C.spots L) thr x P ρ q.to.noRef q.mutable := by
  have hl : Live (C.conc A) s q l.root (l.path ++ ρ) := ⟨hr.good, by rw [get_append, at_get hu]; exact hq⟩
  have ht : t.refAt ρ := refAt_ptr hw hq
  obtain ⟨e, h1, h2, h3, h4, _, _, h5, _⟩ := hr.dep
  have hf : e.flat = false := by
    cases hf : e.flat with
    | false => rfl
    | true => have := h5 hf; rw [ht.noRef] at this; cases this
  refine ⟨hl, fun thr x P hd => Kraken.stored hC hA h hc h1 h2 hf (h3 ▸ hl) ht ?_ (ptr_plain hw hq) (h3 ▸ hd)
    fun _ k => (leaf_ptr hw hq List.nil_prefix (s := []) (by cases t <;> rfl) k)⟩
  unfold Spot.In; unfold Spot.Fits at h4
  split at h4
  · rename_i hd; rw [ite_eq_left hd]; exact h4.trans (List.prefix_append _ _)
  · rename_i hd; rw [ite_eq_right hd, h4]

/-- Everything there is to know about a full copy: it owns each new buffer once, and nothing else. -/
theorem clone_ok (v : Val) (k : Nat) :
    k ≤ (v.clone k).2 ∧ (∀ b t, v.wt b t → (v.clone k).1.wt b t) ∧
    (∀ ρ p, (v.clone k).1.get ρ = some (.ptr p) → v.get ρ = some (.ptr p)) ∧
    (∀ c, (k ≤ c ∧ c < (v.clone k).2 ∧ (v.clone k).1.cnt c = 1) ∨
      (¬ (k ≤ c ∧ c < (v.clone k).2) ∧ (v.clone k).1.cnt c = 0)) := by
  induction v generalizing k with
  | own c0 t xs ih | shared c0 t xs ih =>
    obtain ⟨h1, h2, h3, h4⟩ := ih (k + 1)
    simp only [Val.clone]
    refine ⟨by omega, fun b t' h => ?_, fun ρ p h => ?_, fun c => ?_⟩
    · cases b <;> cases t' <;> simp only [Val.wt] at h ⊢ <;> exact ⟨h.1, h2 _ _ h.2⟩
    · cases ρ with
      | nil => simp [Val.get] at h
      | cons a ρ => cases a <;> simp only [Val.get, reduceCtorEq] at h ⊢; exact h3 _ _ h
    · have := h4 c
      simp only [Val.cnt]; split <;> omega
  | inl t a ih | inr t a ih | mutex t a ih =>
    obtain ⟨h1, h2, h3, h4⟩ := ih k
    simp only [Val.clone]
    refine ⟨h1, fun b t' h => ?_, fun ρ p h => ?_, h4⟩
    · cases b <;> cases t' <;> simp only [Val.wt] at h ⊢; exact ⟨h.1, h2 _ _ h.2⟩
    · cases ρ with
      | nil => simp [Val.get] at h
      | cons a ρ => cases a <;> simp only [Val.get, reduceCtorEq] at h ⊢; exact h3 _ _ h
  | pr a b iha ihb =>
    obtain ⟨h1, h2, h3, h4⟩ := iha k
    obtain ⟨g1, g2, g3, g4⟩ := ihb (a.clone k).2
    simp only [Val.clone]
    refine ⟨by omega, fun b t' h => ?_, fun ρ p h => ?_, fun c => ?_⟩
    · cases b <;> cases t' <;> simp only [Val.wt] at h ⊢; exact ⟨h2 _ _ h.1, g2 _ _ h.2⟩
    · cases ρ with
      | nil => simp [Val.get] at h
      | cons a ρ =>
        cases a <;> simp only [Val.get, reduceCtorEq] at h ⊢
        · exact h3 _ _ h
        · exact g3 _ _ h
    · have := h4 c; have := g4 c
      simp only [Val.cnt]; omega
  | cons a b iha ihb =>
    obtain ⟨h1, h2, h3, h4⟩ := iha k
    obtain ⟨g1, g2, g3, g4⟩ := ihb (a.clone k).2
    simp only [Val.clone]
    refine ⟨by omega, fun b t' h => ?_, fun ρ p h => ?_, fun c => ?_⟩
    · cases b <;> simp only [Val.wt] at h ⊢; exact ⟨h2 _ _ h.1, g2 _ _ h.2⟩
    · cases ρ with
      | nil => simp [Val.get] at h
      | cons a ρ =>
        cases a <;> simp only [Val.get, reduceCtorEq] at h ⊢
        · exact h3 _ _ h
        · exact g3 _ _ h
    · have := h4 c; have := g4 c
      simp only [Val.cnt]; omega
  | due f c0 =>
    simp only [Val.clone]
    refine ⟨Nat.le_succ _, fun b t h => by cases b <;> cases t <;> exact h, fun ρ p h => ?_, fun c => ?_⟩
    · cases ρ with
      | nil => simp [Val.get] at h
      | cons a ρ => cases a <;> simp [Val.get] at h
    · simp only [Val.cnt]; split <;> omega
  | _ =>
    simp only [Val.clone]
    refine ⟨Nat.le_refl _, fun _ _ h => h, fun _ _ h => h, fun c => .inr ⟨by omega, rfl⟩⟩

/-- A value of a type without `&mut`, anything for tasks, and anything that closes can be copied. -/
theorem canCopy_ok {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) (ht : t.plain) : v.canCopy = true := by
  induction v generalizing b t with
  | ptr p => cases b <;> cases t <;> simp_all [Val.wt, Val.canCopy]
  | own c t' xs ih =>
    cases b <;> cases t <;> simp only [Val.wt, plain_own, plain_box] at h ht <;> exact ih h.2 (plain_open ht)
  | mutex | cell | shared | chan | due =>
    cases b <;> cases t <;> simp only [Val.wt, plain_mutex, plain_cell, plain_shared, plain_chan, plain_due, Bool.false_eq_true] at h ht
  | inl u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, plain_sum, Bool.and_eq_true] at h ht
    exact ih h.2 ht.1
  | inr u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, plain_sum, Bool.and_eq_true] at h ht
    exact ih h.2 ht.2
  | pr x y ihx ihy =>
    cases b <;> cases t <;> simp only [Val.wt, Val.canCopy, plain_pair, Bool.and_eq_true] at h ht ⊢
    exact ⟨ihx h.1 ht.1, ihy h.2 ht.2⟩
  | cons x y ihx ihy =>
    cases b <;> simp only [Val.wt, Val.canCopy, Bool.and_eq_true] at h ⊢
    exact ⟨ihx h.1 ht, ihy h.2 ht⟩
  | _ => rfl

/-- A value of a type without pointers can go to another task. -/
theorem canSend_ok {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) (ht : t.noRef) : v.canSend = true := by
  induction v generalizing b t with
  | ptr p => cases b <;> cases t <;> simp_all [Val.wt, Ty.noRef, Ty.noRefBy]
  | own c t' xs ih =>
    cases b <;> cases t <;> simp only [Val.wt, noRef_own, noRef_box] at h ht <;> exact ih h.2 (noRef_open ht)
  | shared c t' xs ih => cases b <;> cases t <;> simp only [Val.wt, noRef_shared] at h ht; exact ih h.2 (noRef_open ht)
  | mutex => cases b <;> cases t <;> simp only [Val.wt, noRef_mutex, Bool.false_eq_true] at h ht
  | inl u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, noRef_sum, Bool.and_eq_true] at h ht
    exact ih h.2 ht.1
  | inr u x ih =>
    cases b <;> cases t <;> simp only [Val.wt, noRef_sum, Bool.and_eq_true] at h ht
    exact ih h.2 ht.2
  | pr x y ihx ihy =>
    cases b <;> cases t <;> simp only [Val.wt, Val.canSend, noRef_pair, Bool.and_eq_true] at h ht ⊢
    exact ⟨ihx h.1 ht.1, ihy h.2 ht.2⟩
  | cons x y ihx ihy =>
    cases b <;> simp only [Val.wt, Val.canSend, Bool.and_eq_true] at h ⊢
    exact ⟨ihx h.1 ht, ihy h.2 ht⟩
  | _ => rfl

theorem noRef_get {v : Val} {b : Bool} {t : Ty} (h : v.wt b t) (ht : t.noRef = true) {ρ : List Step} {q : Ptr} :
    v.get ρ ≠ some (.ptr q) := fun hq => noRef_hasP h ht q (get_hasP hq)

theorem itemAt_ok {xs : Val} {t : Ty} (h : xs.wt true t) {n : Nat} {p : List Step}
    (hp : xs.itemAt n = some p) (c : Nat) : ∃ u, xs.at c p = some (u, c) ∧ u.wt false t ∧ .lock ∉ p := by
  induction xs generalizing n p with
  | cons a b _ ih =>
    simp only [Val.wt] at h
    cases n with
    | zero =>
      simp only [Val.itemAt, Option.some.injEq] at hp; subst hp
      exact ⟨a, by simp [Val.at], h.1, by simp⟩
    | succ n =>
      simp only [Val.itemAt, Option.map_eq_some_iff] at hp
      obtain ⟨q, hq, rfl⟩ := hp
      obtain ⟨u, h1, h2, h3⟩ := ih h.2 hq
      exact ⟨u, by simpa [Val.at] using h1, h2, by simpa using h3⟩
  | _ => cases n <;> simp [Val.itemAt] at hp

/-- Every pointer in the list of pointers to the items of `xs`, and where it is. -/
theorem points_ok (p : Nat → Nat → Ptr) (xs : Val) (i k : Nat) : k ≤ (xs.points p i k).2 ∧ (∀ c, (xs.points p i k).1.cnt c = 0) ∧
    (∀ m t, (∀ i k, (p i k).mutable = m ∧ (p i k).ty = t) → (xs.points p i k).1.wt true (.ref m t)) ∧
    ∀ ρ q, (xs.points p i k).1.get ρ = some (.ptr q) → ∃ n, ρ = itemPath n ∧ q = p (i + n) (k + n) ∧ k + n < (xs.points p i k).2 ∧
      xs.itemAt n = some (itemPath n) := by
  induction xs generalizing i k with
  | cons a b _ ih =>
    obtain ⟨h1, h2, h3, h4⟩ := ih (i + 1) (k + 1)
    refine ⟨by simp only [Val.points]; omega, fun c => by simp [Val.points, Val.cnt, h2], fun m t h => ⟨h i k, h3 m t h⟩, fun ρ q hq => ?_⟩
    rcases ρ with _ | ⟨s, ρ⟩
    · cases hq
    · cases s <;> simp only [Val.points, Val.get, reduceCtorEq] at hq
      · obtain ⟨rfl, h5⟩ := ptr_get hq
        cases h5; exact ⟨0, rfl, rfl, by simp only [Val.points]; omega, rfl⟩
      · obtain ⟨n, rfl, rfl, h5, h6⟩ := h4 ρ q hq
        refine ⟨n + 1, by simp [itemPath, List.replicate_succ], by congr 1 <;> omega, by simp only [Val.points]; omega, ?_⟩
        simp [Val.itemAt, h6, itemPath, List.replicate_succ]
  | _ => exact ⟨Nat.le_refl _, fun _ => rfl, fun _ _ _ => trivial, fun ρ q hq => by cases ρ <;> simp [Val.points, Val.get] at hq⟩

/-- Two items of a list are in separate places. -/
theorem itemPath_apart {i j : Nat} (h : i ≠ j) : Apart (itemPath i) (itemPath j) := by
  induction i generalizing j with
  | zero =>
    cases j with
    | zero => exact absurd rfl h
    | succ j => simp only [itemPath, List.replicate_succ, List.replicate_zero, List.nil_append, List.cons_append, Apart.cons]; simp
  | succ i ih =>
    cases j with
    | zero => simp only [itemPath, List.replicate_succ, List.replicate_zero, List.nil_append, List.cons_append, Apart.cons]; simp
    | succ j =>
      have := ih (j := j) fun h1 => h (by rw [h1])
      simpa only [itemPath, List.replicate_succ, List.cons_append, Apart.cons, true_implies] using this

theorem itemPath_inj {i j : Nat} (h : itemPath i = itemPath j) : i = j :=
  Classical.byContradiction fun hne => (itemPath_apart hne).1 (h ▸ List.prefix_refl _)

/-- A part of a list of pointers is one too. It has nothing to free, and each pointer in it is in the list, `i` items further on. -/
theorem slice_ok {xs : Val} {m : Bool} {t : Ty} (h : xs.wt true (.ref m t)) (i n : Nat) : (xs.slice i n).wt true (.ref m t) ∧
    (∀ c, xs.cnt c = 0) ∧ (∀ c, (xs.slice i n).cnt c = 0) ∧ xs.onlyPtrs = true ∧
    ∀ ρ q, (xs.slice i n).get ρ = some (.ptr q) → ∃ k, ρ = itemPath k ∧ xs.get (itemPath (i + k)) = some (.ptr q) := by
  have next : ∀ {a b : Val} {k : Nat}, (Val.cons a b).get (itemPath (k + 1)) = b.get (itemPath k) := fun {a b k} => by
    simp [itemPath, List.replicate_succ, Val.get]
  induction xs generalizing i n with
  | cons a b _ ih =>
    simp only [Val.wt] at h
    obtain ⟨ha, hb⟩ := h
    cases a <;> simp only [Val.wt] at ha
    rename_i p
    cases i with
    | succ i =>
      obtain ⟨h1, h2, h3, h4, h5⟩ := ih hb i n
      refine ⟨h1, fun c => by simp [Val.cnt, h2], h3, h4, fun ρ q hq => ?_⟩
      obtain ⟨k, h6, h7⟩ := h5 ρ q hq
      exact ⟨k, h6, by rw [show i + 1 + k = i + k + 1 by omega, next]; exact h7⟩
    | zero => cases n with
      | zero =>
        obtain ⟨_, h2, _, h4, _⟩ := ih hb 0 0
        exact ⟨trivial, fun c => by simp [Val.cnt, h2], fun _ => rfl, h4, fun ρ q hq => by cases ρ <;> simp [Val.slice, Val.get] at hq⟩
      | succ n =>
        obtain ⟨h1, h2, h3, h4, h5⟩ := ih hb 0 n
        refine ⟨⟨ha, h1⟩, fun c => by simp [Val.cnt, h2], fun c => by simp [Val.slice, Val.cnt, h3], h4, fun ρ q hq => ?_⟩
        rcases ρ with _ | ⟨s, ρ⟩
        · cases hq
        · cases s <;> simp only [Val.slice, Val.get, reduceCtorEq] at hq
          · obtain ⟨rfl, h6⟩ := ptr_get hq
            cases h6; exact ⟨0, rfl, rfl⟩
          · obtain ⟨k, rfl, h6⟩ := h5 ρ q hq
            exact ⟨k + 1, by simp [itemPath, List.replicate_succ], by rw [← Nat.add_assoc, next]; exact h6⟩
  | nil => exact ⟨trivial, fun _ => rfl, fun _ => rfl, rfl, fun ρ q hq => by cases ρ <;> simp [Val.slice, Val.get] at hq⟩
  | _ => simp only [Val.wt] at h

/-- Something in a list or an enum that was reached. -/
theorem Reach.into {k : Nat} {Γ : Env} {s : St} {m : Bool} {l : Loc} {F : Trail} {T : List Spot} {t t1 : Ty}
    (hr : Reach k Γ s m [] l F T t) {w : List Step} {u : Val} {c' : Nat}
    (hat : (s.vals l.root).at (s.slot l.root) (l.path ++ w) = some (u, c')) (hw : u.wt false t1)
    (hn : t.noRef = true → t1.noRef = true) (hl : .lock ∉ w) :
    Reach k Γ s m [] ⟨l.root, l.path ++ w, c'⟩ (F.on w) (T.map (·.aim m t1.noRef true)) t1 := by
  refine hr.on (rest := []) hat hw hl (fun Q hQ => ?_) fun thr x Q hQ => ?_
  · rw [List.append_nil] at hQ ⊢; exact apart_shorter hQ
  · refine ent_inside w _ (fun _ => rfl) (fun _ => rfl) (fun _ => rfl) (fun _ => rfl) (fun e => ?_) (fun e h => ?_)
      (fun _ _ h => h) hQ hn
    · simp [Spot.aim]
    · simpa [Spot.aim] using h

theorem aim_aim (l : List Spot) (m b it : Bool) :
    (l.map (·.aim m b it)).map (·.aim m b false) = l.map (·.aim m b it) := by
  rw [List.map_map]; exact List.map_congr_left fun e _ => by simp [Spot.aim]

/-! ## Every expression -/

/-- The arguments of a new task are what the function takes, and have no pointers in them. -/
def ArgsOk : List Val → List Info → Prop
  | [], [] => True
  | v :: vs, p :: ps => v.wt false p.ty ∧ p.ty.noRef = true ∧ ArgsOk vs ps
  | _, _ => False

/-- What a task gives away when it asks `e`: it has the right type, and has no pointers in it. -/
def Event.Good (fns : List Fn) : Event → Prop
  | .cell t v => v.wt false t.open ∧ t.open.noRef = true
  | .lock _ _ => True
  | .unlock t _ v => v.wt false t.open ∧ t.open.noRef = true
  | .spawn f vs => ∃ F, fns[f]? = some F ∧ F.canSpawn = true ∧ ArgsOk vs F.params
  | .chan _ _ | .ended _ _ | .waitAll _ => True
  | .send t _ v u _ => v.wt false t.open ∧ t.open.noRef = true ∧ t.open = u
  | .recv t _ u _ => t.open = u

/-- The type of the answer. -/
def Event.ans : Event → Ty
  | .cell t _ => .cell t
  | .lock t _ => t.open
  | .chan t _ => .pair (.chan .sender t) (.chan .receiver t)
  | .recv _ _ u _ | .send _ _ _ u _ => .sum .int u
  | _ => .int

/-- It never faults. If it gets to the end, `P` is true of the result, and `L` if it leaves a scope. Everything
that it asks is `E`. All of this is for every answer of the right type. -/
def Out.All {α} (E : Event → Prop) (P : α → Prop) (L : Nat → St → Prop) : Out α → Prop
  | .ok a => P a
  | .left j s => L j s
  | .stop => True
  | .timeout => True
  | .fault => False
  | .ask e _ go => E e ∧ ∀ a, a.wt false e.ans → (go a).All E P L

theorem Out.All.bind {α β} {E : Event → Prop} {P : α → Prop} {Q : β → Prop} {L L' : Nat → St → Prop} {o : Out α}
    {f : α → Out β} (h : o.All E P L) (hf : ∀ a, P a → (f a).All E Q L') (hl : ∀ j s, L j s → L' j s) :
    (o.bind f).All E Q L' := by
  induction o with
  | ok a => exact hf a h
  | left j s => exact hl j s h
  | ask e _ go ih => exact ⟨h.1, fun a ha => ih a (h.2 a ha)⟩
  | fault => exact h
  | _ => trivial

theorem Out.All.imp {α} {E : Event → Prop} {P Q : α → Prop} {L L' : Nat → St → Prop} {o : Out α} (h : o.All E P L)
    (hf : ∀ a, P a → Q a) (hl : ∀ j s, L j s → L' j s) : o.All E Q L' := by
  induction o with
  | ok a => exact hf a h
  | left j s => exact hl j s h
  | ask e _ go ih => exact ⟨h.1, fun a ha => ih a (h.2 a ha)⟩
  | fault => exact h
  | _ => trivial

variable {fns : List Fn}

/-- The value is held, and the checker has it as the newest entry. -/
def EvalOk (fns : List Fn) (C : Ctx) (A B : Env) (s : St) (o : Out (Val × St)) : Prop :=
  (C.Fix B ∧ EnvOk 0 (C.conc B)) ∧ B.length = A.length + 1 ∧
    o.All (Event.Good fns) (fun r => r.2.n = s.n ∧ Inv s.n (C.conc B) (r.2.hold r.1)) fun _ _ => False

theorem grab_some {Γ Δ : Env} {i : Info} (h : grab Γ = some (Δ, i)) : Γ = Δ ++ [i] ∧ i.ok = true := by
  unfold grab at h
  split at h
  case h_2 => cases h
  rename_i j hj
  split at h
  case isFalse => cases h
  rename_i ho
  simp only [Option.some.injEq, Prod.mk.injEq] at h
  obtain ⟨rfl, rfl⟩ := h
  refine ⟨?_, ho⟩
  obtain ⟨l, rfl⟩ := List.getLast?_eq_some_iff.mp hj
  simp

/-- Take a variable's value, to make something else out of it. -/
theorem takeOut_ok {C : Ctx} (hC : C.Ok) {A B0 Γ1 : Env} {s : St} (hA : C.Fix A) (h : Inv s.n (C.conc A) s) {y : Nat} {i : Info}
    (h1 : takeVar C.G A (C.m + y) = some B0) (h2 : grab B0 = some (Γ1, i)) :
    C.Fix Γ1 ∧ Γ1.length = A.length ∧ i.ok = true ∧
      s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧ (s.vals (C.b + y)).wt false i.ty ∧
      s.n = (C.conc Γ1).length ∧
      Inv s.n (C.conc Γ1 ++ [C.info i]) ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))) := by
  obtain ⟨g1, _, A1, _, g2, g3, _, _, _, rfl, t1, inv⟩ := takeVar_ok hC h h1
  obtain ⟨h3, hok⟩ := grab_some h2
  obtain ⟨rfl, h4⟩ := List.append_inj' h3 rfl
  cases h4
  have hlen : (A1.set (C.m + y) i.taken).length = A.length := by simp [g3.len]
  have hm : C.m ≤ (A1.set (C.m + y) i.taken).length := hlen ▸ hA.len
  have hfix : C.Fix (A1.set (C.m + y) i.taken) := by
    have h9 := g1
    unfold Ctx.Fix at h9 ⊢; rwa [List.take_append_of_le_length hm] at h9
  rw [conc_append hm] at inv
  have hn : s.n = (C.conc (A1.set (C.m + y) i.taken)).length := by rw [h.len, conc_len, conc_len, hlen]
  refine ⟨hfix, hlen, hok, t1, ?_, hn, inv⟩
  have h5 := inv.here (x := (C.conc (A1.set (C.m + y) i.taken)).length) (i := C.info i) (by simp) hok
  have h6 := inv.wt (x := (C.conc (A1.set (C.m + y) i.taken)).length) (i := C.info i) (by simp) (good_of_ok hok) h5
  rw [hold_vals, ite_eq_left (by exact hn.symm)] at h6
  exact h6

/-- Give a variable's value away. -/
theorem giveAway_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} (hA : C.Fix A) (h : Inv s.n (C.conc A) s) {y : Nat} {t : Ty}
    (hc : giveAway C.G A (C.m + y) = some (B, t)) :
    C.Fix B ∧ EnvOk 0 (C.conc B) ∧ B.length = A.length ∧ t.noRef = true ∧ s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧
      ∃ v s', s.send (C.b + y) = some (v, s') ∧ v.wt false t ∧ s'.n = s.n ∧ Inv s.n (C.conc B) s' := by
  simp only [giveAway, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
  obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
  dsimp only at h3
  split at h3
  case isFalse => cases h3
  rename_i ht
  simp only [Option.bind_eq_some_iff, Option.some.injEq, Prod.mk.injEq] at h3
  obtain ⟨B', h3, rfl, rfl⟩ := h3
  obtain ⟨rfl, h4, _⟩ := norm_fix h3
  obtain ⟨m, h5, h6⟩ := inv.dropHeld (k' := s.n) (conc_ok hC h4) fun _ h _ => h
  refine ⟨g1, conc_ok hC h4, g2, ht, t1, _, { s.setVal (C.b + y) .moved with mem := m }, ?_, hw, rfl, h6⟩
  simp only [St.send, t1, Option.bind_some, canSend_ok hw ht, ite_true]
  rw [show (s.vals (C.b + y)).free (s.setVal (C.b + y) .moved).mem = some m from h5]
  rfl

/-- A value that comes from another task is put in new buffers. -/
theorem recv_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} (hA : C.Fix A) (h : Inv s.n (C.conc A) s) {v : Val} {t : Ty}
    (hw : v.wt false t) (ht : t.noRef = true) (hg : give C.G A t [] = some B) :
    Inv s.n (C.conc B) ((s.recv v).2.hold (s.recv v).1) := by
  obtain ⟨_, _, f3, f4⟩ := give_ok hC hA hg
  obtain ⟨c1, c2, _, c4⟩ := clone_ok v s.next
  rw [f4]
  refine h.give (w := (v.clone s.next).1) (m' := fun c => if s.next ≤ c ∧ c < (v.clone s.next).2 then true else s.mem c)
    (nx := (v.clone s.next).2) (Nat.le_of_eq h.len) f3 (fun _ => wt_not_moved (c2 _ _ hw)) (fun _ => c2 _ _ hw) (fun c => ?_)
    (fun c hc => ?_) c1 fun ρ q _ hq => absurd hq (noRef_get (c2 _ _ hw) ht)
  · have h4 := c4 c
    by_cases h5 : s.next ≤ c ∧ c < (v.clone s.next).2
    · have := h.fresh c h5.1; simp only [h5, this]; simp; omega
    · simp only [h5, ite_false]; omega
  · rw [ite_eq_right (by omega)]; exact h.fresh c (by omega)

/-- What a mutex depends on has everything that the value in it depends on. -/
theorem ent_whole {C : Ctx} {l : List Spot} {thr : Bool} {x : Nat} {P ρ ρ' : List Step} {nr m : Bool}
    (h : Ent (C.spots l) thr x P ρ nr m) : Ent (C.spots (whole l)) thr x P ρ' nr m := by
  obtain ⟨e, h1, h2, h3, h4, h5, _, h8⟩ := h
  refine ⟨{ e with src := [] }, ?_, h2, h3, h4, h5, List.nil_prefix, h8⟩
  unfold whole
  rw [spots_src C l fun _ => []]; exact List.mem_map.mpr ⟨e, h1, rfl⟩

/-- What is known about a pointer, once its value is the part `f` of another one. -/
theorem ent_under {C : Ctx} {l : List Spot} {thr : Bool} {x : Nat} {f P ρ : List Step} {nr m : Bool} (hb : bare f = f)
    (h : Ent (C.spots l) thr x P ρ nr m) : Ent (C.spots (under f l)) thr x P (f ++ ρ) nr m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8⟩ := h
  refine ⟨{ e with src := f ++ e.src }, ?_, h2, h3, h4, h5, ?_, h8⟩
  · rw [spots_under]; exact List.mem_map.mpr ⟨e, h1, rfl⟩
  · rw [bare_append, hb]; exact (List.prefix_append_right_inj _).mpr h6

/-- What is known about a pointer in a part of a value. -/
theorem ent_part {C : Ctx} {t : Ty} {l : List Spot} {f ρ P : List Step} {thr nr m : Bool} {x : Nat} (hb : bare f = f)
    (h : Ent (C.spots l) thr x P (f ++ ρ) nr m) (ht : t.refAt ρ) (hm : m = true → t.plain = false) :
    Ent (C.spots (part t f false l)) thr x P ρ nr m :=
  fit_ent (a := { Spot.var 0 with f := f }) h ht (by simp [Spot.In, Spot.var]) hb hm

/-- Taking an item out of the buffer at a place. -/
theorem pullAt_ok {C : Ctx} (hC : C.Ok) {A Γ1 B : Env} {s : St} {pl : Place} {t : Ty} {T L : List Spot}
    (h : Inv s.n (C.conc A) s) (h1 : usePlace C.G A true (pl.shift C.m) = some (Γ1, .own t, T))
    (h2 : content Γ1 (.own t) T = some L) (h3 : give C.G Γ1 t.open (part t.open [.inn, .hd] false L) = some B) :
    ∃ b, s.loadBuf true (pl.shift C.b) = some b ∧ EvalOk fns C A B s .stop ∧ b.items.wt true t.open ∧ ∀ y a rest, b.items.pull y = some (a, rest) →
      EvalOk fns C A B s (.ok (a, s.write b.loc (.own b.c b.t rest))) := by
  obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
  obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
  obtain ⟨c, xs, rfl, hxs, _, hbuf⟩ := buf_ok hinv rfl hr hl hat hw
  refine ⟨_, hbuf, ⟨f1, by rw [f2, l1.len], trivial⟩, hxs, fun y a rest hp => ⟨f1, by rw [f2, l1.len], rfl, ?_⟩⟩
  rw [f4]
  have hk : s.n ≤ (C.conc Γ1).length := Nat.le_of_eq hinv.len
  obtain ⟨p1, _, _, p4, _⟩ := pull_ok hxs hp
  refine hinv.pull hk hr.room hp hat rfl f3 rfl rfl fun r q hq thr x P hd => ?_
  have hq' : (Val.own c t xs).get (.inn :: (itemPath y ++ r)) = some (.ptr q) := (p4 r).trans hq
  exact ent_part (f := [.inn, .hd]) (by simp) (((hr.stored hC g1 hinv h2 hat hw hq').2 thr x P hd).same (by simp))
    (refAt_ptr p1 hq) (ptr_plain p1 hq)

/-- Reading a number or a string at a place. -/
theorem loadKey_ok {C : Ctx} (hC : C.Ok) {A Γ1 : Env} {s : St} {pl : Place} {t : Ty} {T : List Spot}
    (h : Inv s.n (C.conc A) s) (h1 : usePlace C.G A false (pl.shift C.m) = some (Γ1, t, T)) (ht : t.isKey = true) :
    ∃ x, s.loadKey (pl.shift C.b) = some x := by
  obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
  unfold Ty.isKey at ht
  split at ht
  · cases u <;> simp only [Val.wt] at hw
    simp [St.loadKey, hl]
  · obtain ⟨c, xs, rfl, _, hm, _⟩ := buf_ok hinv rfl hr hl hat hw
    simp [St.loadKey, hl, hm]
  · cases ht

theorem eval_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {r : Rhs} (hA : C.Fix A) (h : Inv s.n (C.conc A) s)
    (hc : checkRhs C.G A (r.shift C.m) = some B) : EvalOk fns C A B s (eval (r.shift C.b) s) := by
  have hk : ∀ {A' : Env}, Inv s.n (C.conc A') s → s.n ≤ (C.conc A').length := fun h => Nat.le_of_eq h.len
  cases r with
  | int n =>
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC hA hc
    exact ⟨f1, f2, rfl, f4 ▸ h.giveInt (hk h) n f3⟩
  | add y z =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ1, h1, Γ2, h2, _, _, h3⟩ := hc
    obtain ⟨_, l1, _, i1, a, ha⟩ := checkInt_ok hC h h1
    obtain ⟨g2, l2, _, i2, b, hb⟩ := checkInt_ok hC i1 h2
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g2 h3
    simp only [Rhs.shift, eval, ha, hb, need, Out.bind]
    exact ⟨f1, by rw [f2, ← l2.len, ← l1.len], rfl, f4 ▸ i2.giveInt (hk i2) _ f3⟩
  | new t =>
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC hA hc
    refine ⟨f1, f2, rfl, ?_⟩
    rw [f4]
    refine h.give (hk h) f3 (fun _ => by simp) (fun _ => ⟨rfl, trivial⟩) (fun c => ?_) (fun c hc => ?_)
      (Nat.le_succ _) fun ρ q _ hq => ?_
    · by_cases hc : c = s.next
      · subst hc; simp [Val.cnt, Mem.set, h.fresh _ (Nat.le_refl _)]
      · simp [Val.cnt, Mem.set, hc, Ne.symm hc]
    · simp only [Mem.set]; rw [ite_eq_right (by omega)]; exact h.fresh c (by omega)
    · rcases ρ with _ | ⟨a, _ | ⟨b, ρ⟩⟩
      · cases hq
      · cases a <;> cases hq
      · cases a <;> cases b <;> cases hq
  | move y =>
    obtain ⟨f1, f2, A1, i, _, l1, _, _, _, rfl, h2, h3⟩ := takeVar_ok hC h hc
    simp only [Rhs.shift, eval, h2, need]
    exact ⟨⟨f1, conc_ok hC f2⟩, by simp [l1.len], rfl, h3⟩
  | copy pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t, T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    dsimp only at h2
    split at h2
    · obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h2
      cases u <;> simp only [Val.wt] at hw
      exact ⟨f1, by rw [f2, l1.len], rfl, f4 ▸ hinv.giveInt (hk hinv) _ f3⟩
    · obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h2
      cases u <;> simp only [Val.wt] at hw
      obtain ⟨rfl, hw⟩ := hw
      exact ⟨f1, by rw [f2, l1.len], rfl, f4 ▸ hinv.giveFn (hk hinv) hw f3⟩
    · simp only [Option.bind_eq_some_iff] at h2
      obtain ⟨L, h2, h3⟩ := h2
      obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
      cases u <;> simp only [Val.wt] at hw
      rename_i p
      simp only [hw.1, Bool.false_eq_true, ite_false]
      refine ⟨f1, by rw [f2, l1.len], rfl, ?_⟩
      rw [f4]
      refine hinv.give (m' := s.mem) (nx := s.next) (hk hinv) f3 (fun _ => by simp) (fun _ => hw)
        (fun c => by simp [Val.cnt]) hinv.fresh (Nat.le_refl _) fun ρ q _ hq => ?_
      obtain ⟨h4, h5⟩ := hr.stored hC g1 hinv h2 hat hw hq
      obtain ⟨_, h6⟩ := ptr_get hq
      cases h6
      exact ⟨hw.1, _, _, h4, h5⟩
    · cases h2
  | clone pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t, T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    dsimp only at h2
    split at h2
    case isFalse => cases h2
    rename_i hpl
    simp only [Option.bind_eq_some_iff] at h2
    obtain ⟨L, h2, h3⟩ := h2
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    obtain ⟨c1, c2, c3, c4⟩ := clone_ok u s.next
    rw [ite_eq_left (canCopy_ok hw hpl)]
    refine ⟨f1, by rw [f2, l1.len], rfl, ?_⟩
    rw [f4]
    refine hinv.give (w := (u.clone s.next).1) (m' := fun c => if s.next ≤ c ∧ c < (u.clone s.next).2 then true else s.mem c)
      (nx := (u.clone s.next).2) (hk hinv) f3 (fun _ => wt_not_moved (c2 _ _ hw)) (fun _ => c2 _ _ hw) (fun c => ?_) (fun c hc => ?_)
      c1 fun ρ q _ hq => ?_
    · have h4 := c4 c
      by_cases h5 : s.next ≤ c ∧ c < (u.clone s.next).2
      · have := h.fresh c h5.1; simp only [h5, this]; simp; omega
      · simp only [h5, ite_false]; omega
    · rw [ite_eq_right (by omega)]; exact h.fresh c (by omega)
    · obtain ⟨h4, h5⟩ := hr.stored hC g1 hinv h2 hat hw (c3 _ _ hq)
      refine ⟨?_, _, _, h4, h5⟩
      cases hm : q.mutable with
      | false => rfl
      | true => rw [ptr_plain hw (c3 _ _ hq) hm] at hpl; cases hpl
  | borrow m t pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case isFalse => cases h2
    rename_i ht
    subst ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h2
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    refine ⟨f1, by rw [f2, l1.len], rfl, ?_⟩
    rw [spots_aim] at f3 f4
    rw [f4]
    exact hinv.point (hk hinv) hr rfl rfl f3
  | item m t pl y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ0, h0, ⟨Γ1, t', T⟩, h1, _, _, h2⟩ := hc
    obtain ⟨_, l0, _, hinv0, n, hn⟩ := checkInt_ok hC h h0
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC hinv0 h1
    dsimp only at h2
    split at h2
    case isFalse => cases h2
    rename_i ht
    subst ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h2
    obtain ⟨c, xs, rfl, hxs, _, hbuf⟩ := buf_ok hinv rfl hr hl hat hw
    refine ⟨f1, by rw [f2, ← l1.len, ← l0.len], ?_⟩
    simp only [Rhs.shift, eval, hn, hbuf, need, Out.bind]
    by_cases hneg : n < 0
    · simp only [hneg, ite_true]; trivial
    simp only [hneg, ite_false]
    cases hp : xs.itemAt n.toNat with
    | none => trivial
    | some p =>
      refine ⟨rfl, ?_⟩
      rw [spots_aim] at f3 f4
      rw [f4]
      obtain ⟨u, h5, h6, h7⟩ := itemAt_ok hxs hp c
      refine hinv.point (hk hinv) (hr.into (w := .inn :: p) (t1 := t.open) (by rw [at_append, hat]; simpa [Val.at] using h5) h6
        (fun h => noRef_open (t := t) h) (by simpa using h7)) rfl ?_ f3
      rw [aim_aim]
  | all m t pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case isFalse => cases h2
    rename_i ht
    subst ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h2
    obtain ⟨c, xs, rfl, hxs, _, hbuf⟩ := buf_ok hinv rfl hr hl hat hw
    simp only [Rhs.shift, eval, hbuf, need, Out.bind]
    refine ⟨f1, by rw [f2, l1.len], rfl, ?_⟩
    rw [f4]
    generalize hto : (fun i k => (⟨m, l.root, l.path ++ .inn :: itemPath i, c, t, k, F.on (.inn :: itemPath i)⟩ : Ptr)) = to
    obtain ⟨p1, p2, p3, p4⟩ := points_ok to xs 0 (s.next + 1)
    have get : ∀ {ρ q}, (Val.own s.next (.ref m t) (xs.points to 0 (s.next + 1)).1).get ρ = some (.ptr q) →
        ∃ n, ρ = .inn :: itemPath n ∧ q = to n (s.next + 1 + n) ∧ s.next + 1 + n < (xs.points to 0 (s.next + 1)).2 ∧
          xs.itemAt n = some (itemPath n) := fun {ρ q} hq => by
      rcases ρ with _ | ⟨a, ρ⟩
      · cases hq
      · cases a <;> simp only [Val.get, reduceCtorEq] at hq
        obtain ⟨n, h5, h6, h7⟩ := p4 ρ q hq
        exact ⟨n, by rw [h5], by rw [h6, Nat.zero_add], h7⟩
    refine hinv.points (hk hinv) (m := m) (t := t.open) (m' := s.mem.set s.next true) ⟨fun hq => ?_, fun hq => ?_, fun hq hq' hne => ?_⟩
      ⟨rfl, p3 m t fun _ _ => by subst hto; exact ⟨rfl, rfl⟩⟩ rfl rfl (fun c' => ?_) (fun c' hc' => ?_) (by omega) f3
    · obtain ⟨n, _, rfl, h7, _⟩ := get hq
      subst hto; exact ⟨rfl, rfl, by dsimp only; omega, h7⟩
    · obtain ⟨n, rfl, rfl, _, h8⟩ := get hq
      obtain ⟨u, h5, h6, h7⟩ := itemAt_ok hxs h8 c
      subst hto
      refine ⟨_, hr.into (w := .inn :: itemPath n) (t1 := t.open) (by rw [at_append, hat]; simpa [Val.at] using h5) h6
        (fun h => noRef_open (t := t) h) (by simpa using h7), fun thr x P he => ?_⟩
      have := ent_under (f := [.inn, .hd]) (by simp) (ρ := []) (by rwa [← spots_aim] at he)
      exact this.same (by rw [List.append_nil]; simp)
    · obtain ⟨n, rfl, rfl, _⟩ := get hq
      obtain ⟨n', rfl, rfl, _⟩ := get hq'
      have h5 : n ≠ n' := fun h => hne (by rw [h])
      subst hto
      refine ⟨by dsimp only; omega, (Apart.under _).mpr (Apart.cons.mpr fun _ => itemPath_apart h5), fun i r hi => ?_⟩
      obtain ⟨r0, _, h6⟩ := mem_on hi
      exact ⟨_, on_mem h6 _⟩
    · by_cases h5 : c' = s.next
      · subst h5; simp [Val.cnt, p2, Mem.set, h.fresh _ (Nat.le_refl _)]
      · simp [Val.cnt, p2, Mem.set, h5, Ne.symm h5]
    · simp only [Mem.set]; rw [ite_eq_right (by omega)]; exact h.fresh c' (by omega)
  | slice y i j =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ1, h1, Γ2, h2, B0, h3, ⟨Γ3, inf⟩, h4, h5⟩ := hc
    obtain ⟨e1, l1, _, inv1, n1, hn1⟩ := checkInt_ok hC h h1
    obtain ⟨e2, l2, _, inv2, n2, hn2⟩ := checkInt_ok hC inv1 h2
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC e2 inv2 h3 h4
    dsimp only at h5
    split at h5
    case h_2 => cases h5
    rename_i m t ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h5
    rw [ht] at hw
    generalize s.vals (C.b + y) = v at t1 hw inv
    cases v <;> simp only [Val.wt] at hw
    rename_i c t' xs
    obtain ⟨rfl, hw⟩ := hw
    have hc : s.mem c = true := inv.buffer (x := (C.conc Γ3).length) (P := []) (c0 := 0) (c1 := 0) (t := .ref m t) (xs := xs) (by simp) (by
      rw [hold_vals, ite_eq_left (by exact hn.symm)]; rfl)
    obtain ⟨w1, w2, w3, w4, w5⟩ := slice_ok hw n1.toNat (n2 - n1).toNat
    simp only [Rhs.shift, eval, hn1, hn2, t1, need, Out.bind, hc, w4, Bool.and_self, ite_true]
    refine ⟨f1, by rw [f2, g2, ← l2.len, ← l1.len], ?_⟩
    split
    case isFalse => trivial
    refine ⟨rfl, ?_⟩
    rw [f4]
    refine inv.reshape (w := .own c _ _) (j := .new inf.ty _) (m' := s.mem) (nx := s.next) (Nat.le_of_eq hn) (good_of_ok hok) rfl
      (by rw [ht]; exact ⟨rfl, w1⟩) f3 (fun _ => by simp only [Val.cnt, w2, w3]; rfl) h.fresh (Nat.le_refl _)
      (fun r r0 => ∃ k, r = .inn :: itemPath k ∧ r0 = .inn :: itemPath (n1.toNat + k)) (fun r q hq => ?_) ?_
    · rcases r with _ | ⟨a, r⟩
      · cases hq
      · cases a <;> simp only [Val.get, reduceCtorEq] at hq
        obtain ⟨k, rfl, h6⟩ := w5 r q hq
        exact ⟨_, ⟨k, rfl, rfl⟩, h6, fun _ _ _ hd => hd.same (by simp)⟩
    · rintro _ _ _ ⟨k, rfl, h6⟩ ⟨k', rfl, h7⟩
      have := itemPath_inj (List.cons.inj (h6.symm.trans h7)).2
      rw [show k = k' by omega]
  | pop pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    dsimp only at h2
    split at h2
    case h_2 => cases h2
    simp only [Option.bind_eq_some_iff] at h2
    obtain ⟨L, h2, h3⟩ := h2
    obtain ⟨b, h4, h6, _, h5⟩ := pullAt_ok hC h h1 h2 h3
    simp only [Rhs.shift, eval, h4, need, Out.bind]
    cases hp : b.items.pull (b.items.count - 1) with
    | none => exact h6
    | some r => exact h5 _ r.1 r.2 hp
  | pull pl y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ0, h0, ⟨Γ1, t', T⟩, h1, _, _, h2⟩ := hc
    obtain ⟨_, l0, _, hinv0, n, hn⟩ := checkInt_ok hC h h0
    dsimp only at h2
    split at h2
    case h_2 => cases h2
    simp only [Option.bind_eq_some_iff] at h2
    obtain ⟨L, h2, h3⟩ := h2
    obtain ⟨b, h4, ⟨e1, e2, _⟩, _, h5⟩ := pullAt_ok hC hinv0 h1 h2 h3
    simp only [Rhs.shift, eval, hn, h4, need, Out.bind]
    by_cases hneg : n < 0
    · simp only [hneg, ite_true]; exact ⟨e1, by rw [e2, l0.len], trivial⟩
    simp only [hneg, ite_false]
    cases hp : b.items.pull n.toNat with
    | none => exact ⟨e1, by rw [e2, l0.len], trivial⟩
    | some r => obtain ⟨g1, g2, g3⟩ := h5 _ r.1 r.2 hp; exact ⟨g1, by rw [g2, l0.len], g3⟩
  | take t pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case isFalse => cases h2
    rename_i ht
    subst ht
    simp only [Option.bind_eq_some_iff] at h2
    obtain ⟨L, h2, h3⟩ := h2
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    refine ⟨f1, by rw [f2, l1.len], ?_⟩
    have := hinv.swapOut (w := .inl t (.int 0)) (hk hinv) hr.room hat ⟨rfl, trivial⟩ (fun r q hq => by
      cases r with
      | nil => cases hq
      | cons a r => cases a <;> simp only [Val.get, reduceCtorEq] at hq; cases r with
        | nil => cases hq
        | cons b r => cases b <;> cases hq) (fun _ => rfl) rfl f3 rfl rfl
      fun r q hq => (hr.stored hC g1 hinv h2 hat hw hq).2
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    cases u <;> simp only [Val.wt] at hw <;> exact ⟨rfl, f4 ▸ this⟩
  | inl t y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    simp only [Rhs.shift, eval, t1, need, Out.bind]
    refine ⟨f1, by rw [f2, g2], rfl, ?_⟩
    rw [f4]
    refine inv.reshape (w := .inl t _) (j := .new (.sum i.ty t) _) (m' := s.mem) (nx := s.next) (Nat.le_of_eq hn)
      (good_of_ok hok) rfl ⟨rfl, hw⟩ f3 (fun _ => rfl) h.fresh (Nat.le_refl _) (fun r r0 => r = .inl :: r0) (fun r q hq => ?_) fun h1 h2 => h1.trans h2.symm
    cases r with
    | nil => cases hq
    | cons a r => cases a <;> simp only [Val.get, reduceCtorEq] at hq; exact ⟨r, rfl, hq, fun _ _ _ => ent_under (f := [.inl]) (by simp)⟩
  | inr t y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    simp only [Rhs.shift, eval, t1, need, Out.bind]
    refine ⟨f1, by rw [f2, g2], rfl, ?_⟩
    rw [f4]
    refine inv.reshape (w := .inr t _) (j := .new (.sum t i.ty) _) (m' := s.mem) (nx := s.next) (Nat.le_of_eq hn)
      (good_of_ok hok) rfl ⟨rfl, hw⟩ f3 (fun _ => rfl) h.fresh (Nat.le_refl _) (fun r r0 => r = .inr :: r0) (fun r q hq => ?_) fun h1 h2 => h1.trans h2.symm
    cases r with
    | nil => cases hq
    | cons a r => cases a <;> simp only [Val.get, reduceCtorEq] at hq; exact ⟨r, rfl, hq, fun _ _ _ => ent_under (f := [.inr]) (by simp)⟩
  | box t y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    dsimp only at h3
    split at h3
    case isFalse => cases h3
    rename_i ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    simp only [Rhs.shift, eval, t1, need, Out.bind]
    refine ⟨f1, by rw [f2, g2], rfl, ?_⟩
    rw [f4]
    refine inv.reshape (w := .own s.next t _) (j := .new (.box t) _) (Nat.le_of_eq hn) (good_of_ok hok) rfl
      ⟨rfl, ht ▸ hw⟩ f3 (fun c => ?_) (fun c hc => ?_)
      (Nat.le_succ _) (fun r r0 => r = .inn :: r0) (fun r q hq => ?_) fun h1 h2 => h1.trans h2.symm
    · by_cases hc : c = s.next
      · subst hc; simp [Val.cnt, Mem.set, h.fresh _ (Nat.le_refl _)]; omega
      · simp [Val.cnt, Mem.set, hc, Ne.symm hc]; rfl
    · simp only [Mem.set]; rw [ite_eq_right (by omega)]; exact h.fresh c (by omega)
    cases r with
    | nil => cases hq
    | cons a r => cases a <;> simp only [Val.get, reduceCtorEq] at hq; exact ⟨r, rfl, hq, fun _ _ _ hd =>
      (ent_under (f := [.inn]) (by simp) hd).mono (conc_cov (.cut _ _))⟩
  | unbox y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    dsimp only at h3
    split at h3
    case h_2 => cases h3
    rename_i t ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    rw [ht] at hw
    generalize s.vals (C.b + y) = v at t1 hw inv
    cases v <;> simp only [Val.wt] at hw
    rename_i c t' v
    obtain ⟨rfl, hw⟩ := hw
    have hc : s.mem c = true := inv.buffer (x := (C.conc Γ1).length) (P := []) (c0 := 0) (c1 := 0) (t := t') (xs := v) (by simp) (by
      rw [hold_vals, ite_eq_left (by exact hn.symm)]; rfl)
    simp only [Rhs.shift, eval, t1, need, Out.bind, hc, ite_true]
    refine ⟨f1, by rw [f2, g2], rfl, ?_⟩
    rw [f4]
    refine inv.reshape (nx := s.next) (Nat.le_of_eq hn) (good_of_ok hok) rfl hw f3 (fun a => ?_) (fun a ha => ?_)
      (Nat.le_refl _) (fun r r0 => r0 = .inn :: r) (fun r q hq => ⟨_, rfl, hq, fun _ _ _ hd => ?_⟩) fun h1 h2 => by
        have := h1.symm.trans h2; simpa using this
    · by_cases hac : a = c
      · subst hac; simp [Val.cnt, Mem.set, hc]; omega
      · simp [Val.cnt, Mem.set, hac, Ne.symm hac]; rfl
    · simp only [Mem.set]; split
      · rfl
      · exact h.fresh a ha
    · exact ent_part (f := [.inn]) (by simp) hd (refAt_ptr hw hq) (ptr_plain hw hq)
  | mutex t y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    dsimp only at h3
    split at h3
    case isFalse => cases h3
    rename_i ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    simp only [Rhs.shift, eval, t1, need, Out.bind]
    refine ⟨f1, by rw [f2, g2], rfl, ?_⟩
    rw [f4]
    refine inv.reshape (w := .mutex t (.cons _ .nil)) (j := .new (.mutex t) _) (m' := s.mem) (nx := s.next) (Nat.le_of_eq hn)
      (good_of_ok hok) rfl ⟨rfl, ht ▸ hw, trivial⟩ f3 (fun _ => by simp only [Val.cnt, Nat.add_zero]; rfl) h.fresh (Nat.le_refl _) (fun r r0 => r = .lock :: .hd :: r0) (fun r q hq => ?_) fun h1 h2 => h1.trans h2.symm
    rcases r with _ | ⟨a, _ | ⟨b, r⟩⟩
    · cases hq
    · cases a <;> cases hq
    · cases a <;> cases b <;> simp only [Val.get, reduceCtorEq] at hq
      · exact ⟨r, rfl, hq, fun _ _ _ => ent_whole⟩
      · cases r with
        | nil => cases hq
        | cons c r => cases c <;> cases hq
  | lock pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case h_3 => cases h2
    case h_2 =>
      split at h2
      case isFalse => cases h2
      rename_i t ht
      obtain ⟨f1, f2, _⟩ := give_ok hC g1 h2
      cases u <;> simp only [Val.wt] at hw
      subst hw
      simp only [Rhs.shift, eval, hl, need, Out.bind]
      exact ⟨f1, by rw [f2, l1.len], trivial, fun a ha => ⟨rfl, recv_ok hC g1 hinv ha (noRef_open ht) h2⟩⟩
    rename_i t
    simp only [Option.bind_eq_some_iff] at h2
    obtain ⟨L, h2, h3⟩ := h2
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    cases u <;> simp only [Val.wt] at hw
    rename_i t' xs
    obtain ⟨rfl, hxs⟩ := hw
    refine ⟨f1, by rw [f2, l1.len], ?_⟩
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    cases xs with
    | cons a rest =>
      refine ⟨rfl, ?_⟩
      rw [f4]
      refine hinv.lock (hk hinv) (hr.mutex hinv) hat rfl f3 rfl rfl fun r q hq thr x P hd => ?_
      simp only [Val.wt] at hxs
      have ht : t'.open.refAt r := refAt_ptr hxs.1 hq
      obtain ⟨e, h1, h2', h3', h4, _, _, h5, _⟩ := hr.dep
      have hf : e.flat = false := by
        cases hf : e.flat with
        | false => rfl
        | true => cases h5 hf
      have hlv : Live (C.conc Γ1) s q l.root (l.path ++ .lock :: .hd :: r) :=
        ⟨hr.good, by rw [get_append, at_get hat]; exact hq⟩
      refine stored hC g1 hinv h2 (e := e.aim true false true) ?_ h2' (by simp [Spot.aim, hf]) (h3' ▸ hlv) ht ?_
        (ptr_plain hxs.1 hq) (h3' ▸ hd) nofun
      · rw [spots_aim]; exact List.mem_map.mpr ⟨e, h1, rfl⟩
      · unfold Spot.In; simp only [Spot.aim, Bool.or_true, ite_true]; exact h4.pre.trans (List.prefix_append _ _)
    | _ => trivial
  | cell t y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, u⟩, h1, h2⟩ := hc
    obtain ⟨g1, _, g2, hu, _, v, s', t1, hw, hn, inv⟩ := giveAway_ok hC hA h h1
    dsimp only at h2
    split at h2
    case isFalse => cases h2
    rename_i ht
    simp only [Bool.and_eq_true, decide_eq_true_eq] at ht
    obtain ⟨⟨rfl, hr⟩, hq⟩ := ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h2
    simp only [Rhs.shift, eval, t1, need, Out.bind, quiet_ok hw (quiet_open hq), ite_true]
    refine ⟨f1, by rw [f2, g2], ⟨hw, hu⟩, fun a ha => ⟨hn, ?_⟩⟩
    rw [f4]
    refine inv.give (m' := s'.mem) (nx := s'.next) (Nat.le_of_eq (hn ▸ inv.len)) f3 (fun _ => wt_not_moved ha) (fun _ => ha) (fun c => ?_)
      inv.fresh (Nat.le_refl _) fun ρ q _ hq => absurd hq (noRef_get (t := .cell t) ha hr)
    cases a <;> simp only [Event.ans, Val.wt] at ha
    simp [Val.cnt]
  | shared t y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    dsimp only at h3
    split at h3
    case isFalse => cases h3
    rename_i ht
    simp only [Bool.and_eq_true, decide_eq_true_eq] at ht
    obtain ⟨⟨ht, hr⟩, hqt⟩ := ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    have hr' : i.ty.noRef = true := ht ▸ noRef_open hr
    simp only [Rhs.shift, eval, t1, need, Out.bind, canSend_ok hw hr', quiet_ok hw (ht ▸ quiet_open hqt), Bool.and_self, ite_true]
    refine ⟨f1, by rw [f2, g2], rfl, ?_⟩
    rw [f4]
    refine inv.reshape (w := .shared s.next t _) (j := .new (.shared t) _) (Nat.le_of_eq hn) (good_of_ok hok) rfl
      ⟨rfl, ht ▸ hw⟩ f3 (fun c => ?_) (fun c hc => ?_)
      (Nat.le_succ _) (fun r r0 => r = .inn :: r0) (fun r q hq => ?_) fun h1 h2 => h1.trans h2.symm
    · by_cases hc : c = s.next
      · subst hc; simp [Val.cnt, Mem.set, h.fresh _ (Nat.le_refl _)]; omega
      · simp [Val.cnt, Mem.set, hc, Ne.symm hc]; rfl
    · simp only [Mem.set]; rw [ite_eq_right (by omega)]; exact h.fresh c (by omega)
    cases r with
    | nil => cases hq
    | cons a r => cases a <;> simp only [Val.get, reduceCtorEq] at hq; exact absurd hq (noRef_get hw hr')
  | share pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t, T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case h_4 => cases h2
    all_goals
      split at h2
      case isFalse => cases h2
      rename_i t ht
      obtain ⟨f1, f2, _⟩ := give_ok hC g1 h2
      have hw' := hw
      cases u <;> simp only [Val.wt] at hw
      simp only [Rhs.shift, eval, hl, need, Out.bind]
      exact ⟨f1, by rw [f2, l1.len], rfl, recv_ok hC g1 hinv hw' ht h2⟩
  | chan t y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ1, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, n, hl⟩ := checkInt_ok hC h h1
    split at h2
    case isFalse => cases h2
    rename_i ht
    obtain ⟨f1, f2, _⟩ := give_ok hC g1 h2
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    refine ⟨f1, by rw [f2, l1.len], ?_⟩
    split
    · exact ⟨trivial, fun a ha => ⟨rfl, recv_ok hC g1 hinv ha (by simp [Event.ans, ht]) h2⟩⟩
    · trivial
  | send w u' pl y =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, u⟩, h1, ⟨Γ2, t', T⟩, h2, h3⟩ := hc
    obtain ⟨g1, _, g2, hu, _, v, s', t1, hw, hn, inv⟩ := giveAway_ok hC hA h h1
    rw [← hn] at inv
    obtain ⟨g3, l1, _, hinv, l, F, x, hl, _, hx, _⟩ := usePlace_ok' hC inv h2
    dsimp only at h3
    split at h3
    case h_2 => cases h3
    split at h3
    case isFalse => cases h3
    rename_i t ht
    simp only [Bool.and_eq_true, decide_eq_true_eq] at ht
    obtain ⟨⟨rfl, rfl⟩, hr⟩ := ht
    obtain ⟨f1, f2, _⟩ := give_ok hC g3 h3
    cases x <;> simp only [Val.wt] at hx
    obtain ⟨rfl, rfl⟩ := hx
    simp only [Rhs.shift, eval, t1, hl, need, Out.bind]
    refine ⟨f1, by rw [f2, ← l1.len, g2], ⟨hw, hu, rfl⟩, fun a ha => ⟨hn, ?_⟩⟩
    exact hn ▸ recv_ok hC g3 hinv (t := .sum .int _) ha (by simp [hu]) h3
  | recv w t pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case h_2 => cases h2
    split at h2
    case isFalse => cases h2
    rename_i t' ht
    simp only [Bool.and_eq_true, decide_eq_true_eq] at ht
    obtain ⟨rfl, ht⟩ := ht
    obtain ⟨f1, f2, _⟩ := give_ok hC g1 h2
    cases u <;> simp only [Val.wt] at hw
    obtain ⟨rfl, rfl⟩ := hw
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    exact ⟨f1, by rw [f2, l1.len], rfl, fun a ha => ⟨rfl, recv_ok hC g1 hinv (t := .sum .int _) ha (by simp [noRef_open ht]) h2⟩⟩
  | ended pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case h_2 => cases h2
    obtain ⟨f1, f2, _⟩ := give_ok hC g1 h2
    cases u <;> simp only [Val.wt] at hw
    obtain ⟨rfl, rfl⟩ := hw
    simp only [Rhs.shift, eval, hl, need, Out.bind]
    exact ⟨f1, by rw [f2, l1.len], trivial, fun a ha => ⟨rfl, recv_ok hC g1 hinv ha rfl h2⟩⟩
  | waitAll w =>
    simp only [Rhs.shift, checkRhs] at hc
    obtain ⟨f1, f2, _⟩ := give_ok hC hA hc
    exact ⟨f1, f2, trivial, fun a ha => ⟨rfl, recv_ok hC hA h ha rfl hc⟩⟩
  | due f =>
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC hA hc
    refine ⟨f1, f2, rfl, ?_⟩
    rw [f4]
    refine h.give (hk h) f3 (fun _ => by simp) (fun _ => rfl) (fun c => ?_) (fun c hc => ?_)
      (Nat.le_succ _) fun ρ q _ hq => ?_
    · by_cases hc : c = s.next
      · subst hc; simp [Val.cnt, Mem.set, h.fresh _ (Nat.le_refl _)]
      · simp [Val.cnt, Mem.set, hc, Ne.symm hc]
    · simp only [Mem.set]; rw [ite_eq_right (by omega)]; exact h.fresh c (by omega)
    · cases ρ with
      | nil => cases hq
      | cons a ρ => cases a <;> cases hq
  | fn f n =>
    simp only [Rhs.shift, checkRhs] at hc
    split at hc
    case isFalse => cases hc
    rename_i hn
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC hA hc
    exact ⟨f1, f2, rfl, f4 ▸ h.giveFn (hk h) (fits_step .self hn) f3⟩
  | recast y n =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨B0, h1, ⟨Γ1, i⟩, h2, h3⟩ := hc
    obtain ⟨g1, g2, hok, t1, hw, hn, inv⟩ := takeOut_ok hC hA h h1 h2
    dsimp only at h3
    split at h3
    case h_2 => cases h3
    rename_i k ht
    split at h3
    case isFalse => cases h3
    rename_i hp
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h3
    rw [ht] at hw
    generalize s.vals (C.b + y) = v at t1 hw inv
    cases v <;> simp only [Val.wt] at hw
    obtain ⟨rfl, hw⟩ := hw
    simp only [Rhs.shift, eval, t1, need, Out.bind]
    refine ⟨f1, by rw [f2, g2], rfl, ?_⟩
    rw [f4]
    exact inv.reshape (w := .fn _ n) (j := .new (.fn n) _) (m' := s.mem) (nx := s.next) (Nat.le_of_eq hn) (good_of_ok hok) rfl
      ⟨rfl, fits_step hw hp⟩ f3 (fun _ => rfl) h.fresh (Nat.le_refl _) (fun _ _ => False) (fun r q hq => by
        cases r with
        | nil => cases hq
        | cons a r => cases a <;> cases hq) fun h _ => h.elim
  | len pl =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t', T⟩, h1, h2⟩ := hc
    obtain ⟨g1, l1, _, hinv, l, F, u, hl, hat, hw, hr⟩ := usePlace_ok' hC h h1
    dsimp only at h2
    split at h2
    case h_2 => cases h2
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g1 h2
    obtain ⟨c, xs, rfl, hxs, _, hbuf⟩ := buf_ok hinv rfl hr hl hat hw
    simp only [Rhs.shift, eval, hbuf, need, Out.bind]
    exact ⟨f1, by rw [f2, l1.len], rfl, f4 ▸ hinv.giveInt (hk hinv) _ f3⟩
  | eq a b =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨⟨Γ1, t, T⟩, h1, ⟨Γ2, t', T'⟩, h2, h3⟩ := hc
    dsimp only at h2 h3
    split at h3
    case isFalse => cases h3
    rename_i ht
    simp only [Bool.and_eq_true, decide_eq_true_eq] at ht
    obtain ⟨rfl, ht⟩ := ht
    obtain ⟨g1, l1, _, i1, _⟩ := usePlace_ok' hC h h1
    obtain ⟨g2, l2, _, i2, _⟩ := usePlace_ok' hC i1 h2
    obtain ⟨x, hx⟩ := loadKey_ok hC h h1 ht
    obtain ⟨y, hy⟩ := loadKey_ok hC i1 h2 ht
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC g2 h3
    simp only [Rhs.shift, eval, hx, hy, need, Out.bind]
    exact ⟨f1, by rw [f2, ← l2.len, ← l1.len], rfl, f4 ▸ i2.giveInt (hk i2) _ f3⟩
  | pair y z =>
    simp only [Rhs.shift, checkRhs, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
    obtain ⟨Γ1, h1, Γ2, h2, ⟨Γ3, iz⟩, h3, ⟨Γ4, iy⟩, h4, h5⟩ := hc
    dsimp only at h4 h5
    obtain ⟨_, _, A1, i1, _, l1, hi1, _, _, rfl, t1, inv1⟩ := takeVar_ok hC h h1
    obtain ⟨g2, _, A2, i2, _, l2, hi2, _, _, rfl, t2, inv2⟩ := takeVar_ok hC inv1 h2
    obtain ⟨h6, hoz⟩ := grab_some h3
    obtain ⟨h7, h8⟩ := List.append_inj' h6 rfl
    cases h8
    obtain ⟨rfl, hoy⟩ := grab_some h4
    have hlen : Γ4.length = A.length := by
      have := congrArg List.length h7
      have h8 := l1.len
      have h9 := l2.len
      simp only [List.length_append, List.length_set, List.length_singleton] at this h9
      omega
    have hg4 : C.Fix Γ4 := by
      have h9 : ((Γ4 ++ [iy]) ++ [iz]).take C.m = C.G := h7 ▸ g2
      rw [List.append_assoc, List.take_append_of_le_length (by rw [hlen]; exact hA.len)] at h9
      exact h9
    have hn : s.n = C.b + (A.length - C.m) := by rw [h.len, conc_len]
    -- `z` isn't the value that was just taken.
    have hz : C.b + z ≠ s.n := fun hz => by
      have h9 : C.m + z = Γ4.length := by have := hA.len; omega
      have h10 : (A2.set (C.m + z) iz.taken)[C.m + z]? = some iz.taken := by
        rw [List.getElem?_set, ite_eq_left rfl, ite_eq_left (lookup_lt hi2)]
      rw [h7, h9, get_last] at h10
      cases h10; cases hoy
    obtain ⟨f1, f2, f3, f4⟩ := give_ok hC hg4 h5
    have hs : (((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).setVal (C.b + z) .moved) =
        ((s.setVal (C.b + y) .moved).setVal (C.b + z) .moved).hold (s.vals (C.b + y)) := by
      unfold St.hold St.setVal
      simp only [St.mk.injEq, and_true, true_and]
      funext x
      split
      · rename_i hx; rw [ite_eq_right (fun h => hz (hx ▸ h))]
      · rfl
    have hzl : C.b + z < s.n := by
      have h9 := lookup_lt hi2
      have h10 := l2.len
      have h11 := l1.len
      simp only [List.length_append, List.length_set, List.length_singleton] at h10
      have := hA.len
      omega
    have ht2 : (s.setVal (C.b + y) .moved).take (C.b + z) = some ((s.setVal (C.b + y) .moved).vals (C.b + z),
        (s.setVal (C.b + y) .moved).setVal (C.b + z) .moved) := by
      have hv : ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals (C.b + z) =
        (s.setVal (C.b + y) .moved).vals (C.b + z) := ite_eq_right hz
      have h12 : (s.setVal (C.b + y) .moved).vals (C.b + z) ≠ .moved := fun h13 => by
        simp only [St.take, hv, h13, ite_self, reduceCtorEq] at t2
      unfold St.take
      rw [ite_eq_left (by exact hzl)]
      split
      · exact absurd (by assumption) h12
      · rfl
    simp only [Rhs.shift, eval, t1, ht2, need, Out.bind]
    refine ⟨f1, by rw [f2, hlen], rfl, ?_⟩
    rw [f4]
    have hv : ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals (C.b + z) =
        (s.setVal (C.b + y) .moved).vals (C.b + z) := ite_eq_right hz
    rw [h7, conc_append (by simp [hlen]; have := hA.len; omega), conc_append (by rw [hlen]; exact hA.len), hs, hv] at inv2
    refine Inv.pair inv2 (by rw [conc_len, hlen, hn]; exact Nat.le_refl _) hoy hoz rfl rfl rfl f3 (fun e he => ?_) fun e he => ?_
    · simp only [Info.new, spots_append]
      refine List.mem_append_left _ ?_
      rw [spots_under]; exact List.mem_map.mpr ⟨e, he, rfl⟩
    · simp only [Info.new, spots_append]
      refine List.mem_append_right _ ?_
      rw [spots_under]; exact List.mem_map.mpr ⟨e, he, rfl⟩

end Kraken
