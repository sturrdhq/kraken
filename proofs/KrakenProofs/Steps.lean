import KrakenProofs.Invariant
/-!
# Each basic step keeps the invariant

Every statement is built from a few steps: take a variable's value, put a value into a variable,
write through a place, make a pointer, and end a scope. This file proves each one once.

A value that is held between two steps counts as one more variable, at the end.
-/

namespace Kraken

variable [Defs]

@[simp] theorem setVal_vals (s : St) (x y : Nat) (v : Val) :
    (s.setVal x v).vals y = if y = x then v else s.vals y := rfl
@[simp] theorem setVal_n (s : St) (x : Nat) (v : Val) : (s.setVal x v).n = s.n := rfl
@[simp] theorem setVal_slot (s : St) (x : Nat) (v : Val) : (s.setVal x v).slot = s.slot := rfl
@[simp] theorem setVal_mem (s : St) (x : Nat) (v : Val) : (s.setVal x v).mem = s.mem := rfl
@[simp] theorem setVal_next (s : St) (x : Nat) (v : Val) : (s.setVal x v).next = s.next := rfl

/-- Hold a value. -/
def St.hold (s : St) (v : Val) : St :=
  { s with n := s.n + 1, vals := fun y => if y = s.n then v else s.vals y }

@[simp] theorem hold_vals (s : St) (y : Nat) (v : Val) : (s.hold v).vals y = if y = s.n then v else s.vals y := rfl
@[simp] theorem hold_n (s : St) (v : Val) : (s.hold v).n = s.n + 1 := rfl
@[simp] theorem hold_slot (s : St) (v : Val) : (s.hold v).slot = s.slot := rfl
@[simp] theorem hold_mem (s : St) (v : Val) : (s.hold v).mem = s.mem := rfl
@[simp] theorem hold_next (s : St) (v : Val) : (s.hold v).next = s.next := rfl

theorem hold_cnt (s : St) (v : Val) (c : Nat) :
    sumN (s.n + 1) (fun x => ((s.hold v).vals x).cnt c) = sumN s.n (fun x => (s.vals x).cnt c) + v.cnt c := by
  simp only [sumN, hold_vals, ite_true]
  rw [sumN_congr (g := fun x => (s.vals x).cnt c) fun x hx => by simp [Nat.ne_of_lt hx]]

theorem set_cnt {s : St} {x : Nat} (hx : x < s.n) (v : Val) (c : Nat) :
    sumN s.n (fun y => ((s.setVal x v).vals y).cnt c) + (s.vals x).cnt c
      = sumN s.n (fun y => (s.vals y).cnt c) + v.cnt c := by
  rw [← sumN_update (fun y => (s.vals y).cnt c) (v.cnt c) hx]
  congr 1
  exact sumN_congr fun y _ => by simp only [setVal_vals]; split <;> rfl

/-! ## Looking things up -/

theorem set_get {Γ : Env} {y x : Nat} {i0 i : Info} (h : (Γ.set y i0)[x]? = some i) :
    (x = y ∧ i = i0) ∨ (x ≠ y ∧ Γ[x]? = some i) := by
  rw [List.getElem?_set] at h
  split at h
  · split at h <;> cases h; exact .inl ⟨Eq.symm (by assumption), rfl⟩
  · exact .inr ⟨Ne.symm (by assumption), h⟩

theorem lookup_append {Γ : Env} {d j : Info} {x : Nat} (h : (Γ ++ [d])[x]? = some j) :
    (x < Γ.length ∧ Γ[x]? = some j) ∨ (x = Γ.length ∧ j = d) := by
  rw [List.getElem?_append] at h
  split at h
  · exact .inl ⟨by assumption, h⟩
  · have hx := lookup_lt h
    simp only [List.length_singleton] at hx
    have : x = Γ.length := by omega
    subst this; simp at h; exact .inr ⟨rfl, h.symm⟩

theorem get_old {Γ : Env} {l : Env} {x : Nat} (h : x < Γ.length) : (Γ ++ l)[x]? = Γ[x]? :=
  List.getElem?_append_left h

@[simp] theorem get_last {Γ : Env} {d : Info} : (Γ ++ [d])[Γ.length]? = some d := by simp

theorem goodAt_congr {Γ Δ : Env} {x : Nat} (h : Γ[x]? = Δ[x]?) : goodAt Γ x = goodAt Δ x := by
  unfold goodAt; rw [h]

theorem goodAt_old {Γ : Env} {l : Env} {x : Nat} (h : x < Γ.length) : goodAt (Γ ++ l) x = goodAt Γ x :=
  goodAt_congr (get_old h)

/-- A pointer is in a variable, or in the value that is held. -/
theorem live_hold {Γ : Env} {s : St} {i : Info} {v : Val} (hn : s.n = Γ.length) {q : Ptr} {b : Nat}
    {ρ : List Step} : Live (Γ ++ [i]) (s.hold v) q b ρ ↔ Live Γ s q b ρ ∨
      (b = Γ.length ∧ i.good = true ∧ v.get ρ = some (.ptr q)) := by
  unfold Live
  constructor
  · rintro ⟨h1, h2⟩
    obtain ⟨j, h3, h4⟩ := goodAt_iff.mp h1
    rcases lookup_append h3 with ⟨h5, h6⟩ | ⟨rfl, rfl⟩
    · refine .inl ⟨goodAt_of h6 h4, ?_⟩
      simpa [Nat.ne_of_lt (hn ▸ h5 : b < s.n)] using h2
    · exact .inr ⟨rfl, h4, by simpa [hn] using h2⟩
  · rintro (⟨h1, h2⟩ | ⟨rfl, h1, h2⟩)
    · have hb := goodAt_lt h1
      exact ⟨(goodAt_old hb).trans h1, by simpa [Nat.ne_of_lt (hn ▸ hb : b < s.n)] using h2⟩
    · exact ⟨goodAt_of get_last h1, by simpa [hn] using h2⟩

theorem dep_old {Γ : Env} {l : Env} {q : Ptr} {b : Nat} {ρ : List Step} {thr : Bool} {x : Nat} {P : List Step}
    (h : b < Γ.length) : Dep (Γ ++ l) q b ρ thr x P ↔ Dep Γ q b ρ thr x P := by
  unfold Dep; rw [get_old h]

theorem dep_last {Γ : Env} {i : Info} {q : Ptr} {ρ : List Step} {thr : Bool} {x : Nat} {P : List Step} :
    Dep (Γ ++ [i]) q Γ.length ρ thr x P ↔ Ent i.tgt thr x P ρ q.to.noRef q.mutable := by
  unfold Dep; simp

theorem dep_of {Γ : Env} {i : Info} {q : Ptr} {b : Nat} {ρ : List Step} {thr : Bool} {x : Nat} {P : List Step}
    (h : Γ[b]? = some i) : Dep Γ q b ρ thr x P ↔ Ent i.tgt thr x P ρ q.to.noRef q.mutable := by
  unfold Dep; simp [h]

theorem lent_old {Γ : Env} {l : Env} {a : Nat} {P : List Step} {m : Bool} (h : a < Γ.length) :
    Lent (Γ ++ l) a P m ↔ Lent Γ a P m := by
  unfold Lent; rw [get_old h]

theorem lent_get {Γ Δ : Env} {a : Nat} {P : List Step} {m : Bool} {i j : Info} (hi : Γ[a]? = some i)
    (hj : Δ[a]? = some j) (h : i.lent = j.lent) (hl : Lent Γ a P m) : Lent Δ a P m := by
  obtain ⟨i', h1, h2⟩ := hl
  rw [hi] at h1; cases h1
  exact ⟨j, hj, h ▸ h2⟩

/-- A pointer only depends on the variable it points into. -/
theorem Target.to {s s' : St} {q : Ptr} (h : Target s q) (hv : s'.vals q.root = s.vals q.root)
    (hs : s'.slot q.root = s.slot q.root) : Target s' q := by
  unfold Target; rw [hv, hs]; exact h

/-- `rebuild`, when everything that was known about a pointer is still known. -/
theorem Inv.move {k k' : Nat} {Γ Γ' : Env} {s s' : St} (h : Inv k Γ s) (henv : EnvOk 0 Γ')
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
      ∀ thr x P, Dep Γ q b0 ρ0 thr x P → Dep Γ' q b ρ thr x P)
    (inj : ∀ q b ρ b' ρ' b0 ρ0, Live Γ' s' q b ρ → q.mutable = true → Live Γ' s' q b' ρ' → R b ρ b0 ρ0 →
      R b' ρ' b0 ρ0 → b = b' ∧ ρ = ρ')
    (stay : ∀ p a π q b ρ r, Live Γ' s' p a π → p.mutable = true → Live Γ' s' q b ρ → (p.id, r) ∈ q.via →
      Live Γ s p a π) : Inv k' Γ' s' :=
  h.rebuild henv len cnt fresh next here typed gone hk hlent R (fun q b ρ hq =>
    let ⟨b0, ρ0, h1, h2, h3, h4⟩ := origin q b ρ hq
    ⟨b0, ρ0, h1, h2, h3, h4 _ _ _, fun _ _ _ _ hd => .inl (h4 _ _ _ hd)⟩) inj stay

/-! ## Taking a value out of a variable -/

theorem Inv.take {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {y : Nat} {iy : Info}
    (hy : Γ[y]? = some iy) (hok : iy.ok = true) (hl : iy.lent = [])
    (hkill : ∀ {b : Nat} {i : Info}, Γ[b]? = some i → i.good = true → ∀ e, e ∈ i.tgt → e.x ≠ y)
    (henv : EnvOk 0 (Γ.set y iy.taken ++ [iy])) :
    s.take y = some (s.vals y, s.setVal y .moved) ∧
      Inv k (Γ.set y iy.taken ++ [iy]) ((s.setVal y .moved).hold (s.vals y)) := by
  have hlt : y < s.n := h.len ▸ lookup_lt hy
  have hmv := h.here hy hok
  have hn : s.n = (Γ.set y iy.taken).length := by simpa using h.len
  have hn' : (s.setVal y .moved).n = (Γ.set y iy.taken).length := hn
  -- Where a pointer in the new state was before.
  have look : ∀ {q b ρ}, Live (Γ.set y iy.taken ++ [iy]) ((s.setVal y .moved).hold (s.vals y)) q b ρ →
      (b ≠ s.n ∧ b ≠ y ∧ Live Γ s q b ρ ∧ (Γ.set y iy.taken ++ [iy])[b]? = Γ[b]?) ∨ (b = s.n ∧ Live Γ s q y ρ) := by
    intro q b ρ hq
    rcases (live_hold hn').mp hq with ⟨h1, h2⟩ | ⟨h1, _, h2⟩
    · have hb := goodAt_lt h1
      simp only [setVal_vals] at h2
      split at h2
      · cases ρ with
        | nil => simp [Val.get] at h2
        | cons a ρ => cases a <;> simp [Val.get] at h2
      · rename_i hby
        have hg : (Γ.set y iy.taken)[b]? = Γ[b]? := by rw [List.getElem?_set, ite_eq_right (Ne.symm hby)]
        exact .inl ⟨by omega, hby, ⟨(goodAt_congr hg).symm.trans h1, h2⟩, (get_old hb).trans hg⟩
    · exact .inr ⟨h1.trans hn.symm, goodAt_of hy (good_of_ok hok), h2⟩
  have free : ∀ {p π q b ρ r}, Live Γ s p y π → p.mutable = true → Live Γ s q b ρ → (p.id, r) ∈ q.via → False := by
    intro p π q b ρ r hp hm hq hr
    rcases (h.made hp hm hq hr).2 with ⟨i, h1, e, h2, _, h3, _⟩ | ⟨i, h1, l, h2, _⟩
    · exact hkill h1 (goodAt_get hq.1 h1) e h2 h3
    · rw [hy] at h1; cases h1; rw [hl] at h2; cases h2
  constructor
  · unfold St.take
    rw [ite_eq_left hlt]
    split
    · contradiction
    · rfl
  · refine h.move henv (by simp [h.len]) (fun c => ?_) h.fresh (Nat.le_refl _) (fun hx hj => ?_)
      (fun hx hm => ?_) (fun hx hj => ?_) (fun _ h _ => h) (fun a P m _ _ ha hl' => ?_)
      (fun b ρ b0 ρ0 => ρ = ρ0 ∧ ((b ≠ s.n ∧ b ≠ y ∧ b0 = b) ∨ (b = s.n ∧ b0 = y))) (fun q b ρ hq => ?_)
      (fun q b ρ b' ρ' b0 ρ0 hq _ hq' h1 h2 => ?_) (fun p a π q b ρ r hp hm hq hr => ?_)
    · have h1 := hold_cnt (s.setVal y .moved) (s.vals y) c
      have h2 := set_cnt hlt .moved c
      have h3 := h.cnt c
      simp only [setVal_n, Val.cnt] at h1 h2
      show sumN (s.n + 1) _ = if s.mem c then 1 else 0
      omega
    · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
      · rcases set_get h2 with ⟨_, rfl⟩ | ⟨h3, h4⟩
        · cases hj
        · simpa [h3, Nat.ne_of_lt (hn ▸ h1)] using h.here h4 hj
      · simpa [h1, ← hn] using hmv
    · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
      · rcases set_get h2 with ⟨rfl, rfl⟩ | ⟨h3, h4⟩
        · simp [Nat.ne_of_lt hlt] at hm
        · simp only [hold_vals, setVal_n, setVal_vals, h3, Nat.ne_of_lt (hn ▸ h1), ite_false] at hm ⊢
          exact h.typed h4 hm
      · simp only [hold_vals, setVal_n, h1, ← hn, ite_true] at hm ⊢
        exact h.typed hy hm
    · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
      · rcases set_get h2 with ⟨rfl, rfl⟩ | ⟨h3, h4⟩
        · simp [Nat.ne_of_lt hlt]
        · simpa [h3, Nat.ne_of_lt (hn ▸ h1)] using h.gone h4 hj
      · exact absurd (h.gone hy hj) hmv
    · obtain ⟨i, h1, h2⟩ := hl'
      by_cases hay : a = y
      · subst hay; rw [hy] at h1; cases h1; rw [hl] at h2; obtain ⟨_, h2, _⟩ := h2; cases h2
      · exact ⟨i, by rw [get_old (by simpa using lookup_lt h1), List.getElem?_set, ite_eq_right (Ne.symm hay)]
                     exact h1, h2⟩
    · have tgt : ∀ {b0 ρ0}, Live Γ s q b0 ρ0 → Target ((s.setVal y .moved).hold (s.vals y)) q := fun hq0 => by
        obtain ⟨h1, i, h2, e, h3, _, h4, _⟩ := h.dep hq0
        have h5 := hkill h2 (goodAt_get hq0.1 h2) e h3
        have h6 := goodAt_lt h1
        refine (h.target hq0).to ?_ rfl
        simp [← h4, h5, Nat.ne_of_lt (h.len ▸ h4 ▸ h6 : e.x < s.n)]
      rcases look hq with ⟨h1, h2, h3, h4⟩ | ⟨rfl, h3⟩
      · refine ⟨b, ρ, ⟨rfl, .inl ⟨h1, h2, rfl⟩⟩, h3, tgt h3, fun _ _ _ hd => ?_⟩
        unfold Dep; rw [h4]; exact hd
      · refine ⟨y, ρ, ⟨rfl, .inr ⟨rfl, rfl⟩⟩, h3, tgt h3, fun _ _ _ hd => ?_⟩
        rw [hn]; exact dep_last.mpr ((dep_of hy).mp hd)
    · obtain ⟨rfl, h1⟩ := h1
      obtain ⟨rfl, h2⟩ := h2
      refine ⟨?_, rfl⟩
      omega
    · have hq0 : ∃ b0, Live Γ s q b0 ρ := by
        rcases look hq with ⟨_, _, h, _⟩ | ⟨_, h⟩
        · exact ⟨_, h⟩
        · exact ⟨_, h⟩
      obtain ⟨b0, hq0⟩ := hq0
      rcases look hp with ⟨_, _, h, _⟩ | ⟨_, h⟩
      · exact h
      · exact (free h hm hq0 hr).elim

/-! ## Putting a value into a variable -/

/-- The old value is freed. That always works, even if the checker calls the variable unusable. The new value may be
nothing at all. -/
theorem Inv.put {k : Nat} {Γ : Env} {s : St} {v : Val} {i : Info} (h : Inv k (Γ ++ [i]) (s.hold v))
    (hk : k ≤ Γ.length) {x : Nat} (hx : x < Γ.length) (hdead : goodAt Γ x = false)
    (henv : EnvOk 0 (Γ.set x i)) :
    ∃ m, (s.vals x).free s.mem = some m ∧ Inv k (Γ.set x i) { s.setVal x v with mem := m } := by
  have hn : s.n = Γ.length := by simpa using h.len
  have hxn : x < s.n := hn ▸ hx
  have hcnt : ∀ c, sumN s.n (fun x => (s.vals x).cnt c) + v.cnt c = if s.mem c then 1 else 0 := fun c => by
    rw [← hold_cnt]; exact h.cnt c
  have hset := fun c => set_cnt hxn v c
  obtain ⟨m, h1, h2, h4⟩ := free_exact (s.vals x) s.mem
    (fun c => sumN s.n (fun y => ((s.setVal x v).vals y).cnt c))
    (fun c => by have := hcnt c; have := hset c; omega)
  refine ⟨m, h1, ?_⟩
  have hset' : ∀ {b : Nat}, b ≠ x → (Γ.set x i)[b]? = Γ[b]? := fun hb => by
    rw [List.getElem?_set, ite_eq_right (Ne.symm hb)]
  have look : ∀ {q b ρ}, Live (Γ.set x i) { s.setVal x v with mem := m } q b ρ →
      (b ≠ x ∧ b < Γ.length ∧ Live (Γ ++ [i]) (s.hold v) q b ρ) ∨
        (b = x ∧ Live (Γ ++ [i]) (s.hold v) q Γ.length ρ) := by
    rintro q b ρ ⟨h1, h2⟩
    simp only [setVal_vals] at h2
    split at h2
    · rename_i hb
      have hgi : i.good = true := goodAt_get h1 (by rw [hb]; simp [hx])
      exact .inr ⟨hb, (live_hold hn).mpr (.inr ⟨rfl, hgi, h2⟩)⟩
    · rename_i hb
      rw [goodAt_congr (hset' hb)] at h1
      exact .inl ⟨hb, goodAt_lt h1, (live_hold hn).mpr (.inl ⟨h1, h2⟩)⟩
  refine h.move henv (by simpa using hn) (fun c => (h2 c)) (fun c hc => h4 c (h.fresh c hc)) (Nat.le_refl _)
    (fun hz hj => ?_) (fun hz hm => ?_) (fun hz hj => ?_) (fun _ h _ => h) (fun a P m' _ h0 ha hl => ?_)
    (fun b ρ b0 ρ0 => ρ = ρ0 ∧ ((b ≠ x ∧ b < Γ.length ∧ b0 = b) ∨ (b = x ∧ b0 = Γ.length))) (fun q b ρ hq => ?_)
    (fun q b ρ b' ρ' b0 ρ0 _ _ _ h1 h2 => ?_) (fun p a π q b ρ r hp hm hq hr => ?_)
  · rcases set_get hz with ⟨rfl, rfl⟩ | ⟨h5, h6⟩
    · simpa [hn] using h.here (x := Γ.length) get_last hj
    · have := h.here ((get_old (lookup_lt h6)).trans h6) hj
      simpa [h5, Nat.ne_of_lt (hn ▸ lookup_lt h6)] using this
  · rcases set_get hz with ⟨rfl, rfl⟩ | ⟨h5, h6⟩
    · have := h.typed (x := Γ.length) get_last (by simpa [hn] using hm)
      simpa [hn] using this
    · have := h.typed ((get_old (lookup_lt h6)).trans h6)
      simp only [setVal_vals, h5, ite_false] at hm ⊢
      simp only [hold_vals, Nat.ne_of_lt (hn ▸ lookup_lt h6), ite_false] at this
      exact this hm
  · rcases set_get hz with ⟨rfl, rfl⟩ | ⟨h5, h6⟩
    · simpa [hn] using h.gone (x := Γ.length) get_last hj
    · have := h.gone ((get_old (lookup_lt h6)).trans h6) hj
      simpa [h5, Nat.ne_of_lt (hn ▸ lookup_lt h6)] using this
  · by_cases hax : a = x
    · rw [hax, goodAt_old hx, hdead] at h0; cases h0
    · have ha' : a < Γ.length := by simpa using goodAt_lt ha
      unfold Lent; rw [hset' hax]; exact (lent_old ha').mp hl
  · have tgt : ∀ {b0 ρ0}, Live (Γ ++ [i]) (s.hold v) q b0 ρ0 → Target { s.setVal x v with mem := m } q := fun hq0 => by
      have h5 := (h.dep hq0).1
      have h3 : q.root < Γ.length := Nat.lt_of_lt_of_le (h.lt hq0) hk
      rw [goodAt_old h3] at h5
      have h2 : q.root ≠ x := fun he => by rw [he, hdead] at h5; cases h5
      refine (h.target hq0).to ?_ rfl
      simp [h2, Nat.ne_of_lt (hn ▸ h3)]
    rcases look hq with ⟨h1, h2, h3⟩ | ⟨rfl, h3⟩
    · refine ⟨b, ρ, ⟨rfl, .inl ⟨h1, h2, rfl⟩⟩, h3, tgt h3, fun _ _ _ hd => ?_⟩
      unfold Dep; rw [hset' h1]; exact (dep_old h2).mp hd
    · refine ⟨_, ρ, ⟨rfl, .inr ⟨rfl, rfl⟩⟩, h3, tgt h3, fun _ _ _ hd => ?_⟩
      exact (dep_of (i := i) (by simp [hx])).mpr (dep_last.mp hd)
  · obtain ⟨rfl, h1⟩ := h1
    obtain ⟨rfl, h2⟩ := h2
    exact ⟨by omega, rfl⟩
  · obtain ⟨b0, hq0⟩ : ∃ b0, Live (Γ ++ [i]) (s.hold v) q b0 ρ := by
      rcases look hq with ⟨_, _, h⟩ | ⟨_, h⟩ <;> exact ⟨_, h⟩
    rcases look hp with ⟨_, _, h3⟩ | ⟨_, h3⟩
    · exact h3
    · exact absurd (h.made h3 hm hq0 hr).1 (by omega)

/-! ## Values that are held -/

/-- Hold a value that has no `&mut` in it. Its pointers are copies of pointers in memory. -/
theorem Inv.give {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {j : Info} {w : Val} {m' : Mem}
    {nx : Nat} (henv : EnvOk 0 (Γ ++ [j])) (hj : j.ok = true → w ≠ .moved)
    (hw : w ≠ .moved → w.wt false j.ty)
    (hc : ∀ c, w.cnt c + (if s.mem c then 1 else 0) = if m' c then 1 else 0)
    (hf : ∀ c, nx ≤ c → m' c = false) (hnx : s.next ≤ nx)
    (orig : ∀ ρ q, j.good = true → w.get ρ = some (.ptr q) → q.mutable = false ∧ ∃ b0 ρ0, Live Γ s q b0 ρ0 ∧
      ∀ thr x P, Dep Γ q b0 ρ0 thr x P → Ent j.tgt thr x P ρ q.to.noRef q.mutable)
    (hg : j.gone = true → w = .moved := by intro h; cases h) :
    Inv k (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) := by
  have hn : ({ s with mem := m', next := nx } : St).n = Γ.length := h.len
  have hn' : s.n = Γ.length := h.len
  have look : ∀ {q b ρ}, Live (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) q b ρ →
      (b < Γ.length ∧ Live Γ s q b ρ) ∨ (b = Γ.length ∧ j.good = true ∧ w.get ρ = some (.ptr q)) := fun hq =>
    ((live_hold hn).mp hq).imp (fun h => ⟨h.lt, h⟩) id
  have tgt : ∀ {q b0 ρ0}, Live Γ s q b0 ρ0 → Target ({ s with mem := m', next := nx }.hold w) q := fun hq0 => by
    refine (h.target hq0).to ?_ rfl
    have := Nat.lt_of_lt_of_le (h.lt hq0) hk
    simp [Nat.ne_of_lt (hn' ▸ this)]
  refine h.move henv (by simp [hn']) (fun c => ?_) hf hnx (fun hx hi => ?_) (fun hx hm => ?_) (fun hx hi => ?_)
    (fun _ h _ => h) (fun a P m _ ha _ hl => (lent_old (goodAt_lt ha)).mpr hl)
    (fun b ρ b0 ρ0 => b < Γ.length → b0 = b ∧ ρ0 = ρ) (fun q b ρ hq => ?_)
    (fun q b ρ b' ρ' b0 ρ0 hq hm hq' h1 h2 => ?_) (fun p a π q b ρ r hp hm hq hr => ?_)
  · have h1 := hold_cnt { s with mem := m', next := nx } w c
    have h2 := h.cnt c
    have h3 := hc c
    show sumN (s.n + 1) _ = if m' c then 1 else 0
    simp only at h1
    omega
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
    · simpa [Nat.ne_of_lt (hn' ▸ h1)] using h.here h2 hi
    · simpa [h1, hn'] using hj hi
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
    · simp only [hold_vals, Nat.ne_of_lt (hn' ▸ h1), ite_false] at hm ⊢
      exact h.typed h2 hm
    · simp only [hold_vals, h1, hn', ite_true] at hm ⊢
      exact hw hm
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
    · simpa [Nat.ne_of_lt (hn' ▸ h1)] using h.gone h2 hi
    · simpa [h1, hn'] using hg hi
  · rcases look hq with ⟨h1, h2⟩ | ⟨rfl, h1, h2⟩
    · exact ⟨b, ρ, fun _ => ⟨rfl, rfl⟩, h2, tgt h2, fun _ _ _ hd => (dep_old h1).mpr hd⟩
    · obtain ⟨_, b0, ρ0, h3, h4⟩ := orig ρ q h1 h2
      exact ⟨b0, ρ0, fun h => absurd h (Nat.lt_irrefl _), h3, tgt h3, fun _ _ _ hd => dep_last.mpr (h4 _ _ _ hd)⟩
  · have old : ∀ {b ρ}, Live (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) q b ρ → b < Γ.length := fun hq => by
      rcases look hq with ⟨h1, _⟩ | ⟨rfl, h1, h2⟩
      · exact h1
      · rw [(orig _ q h1 h2).1] at hm; cases hm
    obtain ⟨rfl, rfl⟩ := h1 (old hq)
    obtain ⟨rfl, rfl⟩ := h2 (old hq')
    exact ⟨rfl, rfl⟩
  · rcases look hp with ⟨_, h1⟩ | ⟨rfl, h1, h2⟩
    · exact h1
    · rw [(orig _ p h1 h2).1] at hm; cases hm

/-- The held value becomes a new variable. -/
theorem Inv.declare {k : Nat} {Γ : Env} {s : St} {v : Val} (h : Inv k Γ (s.hold v)) (hk : k ≤ s.n)
    (henv : EnvOk 0 Γ) : Inv (s.n + 1) Γ (s.declare v) := by
  refine h.move henv h.len h.cnt (fun c hc => h.fresh c (Nat.le_of_succ_le hc)) (Nat.le_succ _) h.here h.typed h.gone
    (fun _ h _ => by omega) (fun _ _ _ _ _ _ h => h) (fun b ρ b0 ρ0 => b = b0 ∧ ρ = ρ0)
    (fun q b ρ hq => ⟨b, ρ, ⟨rfl, rfl⟩, hq, ?_, fun _ _ _ h => h⟩) ?_ (fun _ _ _ _ _ _ _ hp _ _ _ => hp)
  · refine (h.target hq).to rfl ?_
    have h1 := h.lt hq
    have : q.root ≠ s.n := by omega
    simp [St.declare, this]
  · rintro q b ρ b' ρ' b0 ρ0 _ _ _ ⟨rfl, rfl⟩ ⟨rfl, rfl⟩; exact ⟨rfl, rfl⟩

/-- The held value is freed. -/
theorem Inv.dropHeld {k k' : Nat} {Γ : Env} {i : Info} {s : St} {v : Val} (h : Inv k (Γ ++ [i]) (s.hold v))
    (henv : EnvOk 0 Γ) (hk : ∀ a, a < k → a < Γ.length → a < k') :
    ∃ m, v.free s.mem = some m ∧ Inv k' Γ { s with mem := m } := by
  have hn : s.n = Γ.length := by simpa using h.len
  obtain ⟨m, h1, h2, h4⟩ := free_exact v s.mem (fun c => sumN s.n (fun y => (s.vals y).cnt c))
    (fun c => by
      have h1 : sumN (s.n + 1) _ = if s.mem c then 1 else 0 := h.cnt c
      rw [hold_cnt] at h1; omega)
  have up : ∀ {x : Nat} {j : Info}, Γ[x]? = some j → (Γ ++ [i])[x]? = some j ∧ x ≠ s.n := fun hx =>
    ⟨(get_old (lookup_lt hx)).trans hx, by have := lookup_lt hx; omega⟩
  have live : ∀ {q b ρ}, Live Γ { s with mem := m } q b ρ → Live (Γ ++ [i]) (s.hold v) q b ρ := fun hq =>
    (live_hold hn).mpr (.inl hq)
  refine ⟨m, h1, h.move henv hn h2 (fun c hc => h4 c (h.fresh c hc)) (Nat.le_refl _) (fun hx hj => ?_)
    (fun hx hm => ?_) (fun hx hj => ?_) hk (fun a P m' _ _ ha hl => (lent_old (goodAt_lt ha)).mp hl)
    (fun b ρ b0 ρ0 => b = b0 ∧ ρ = ρ0) (fun q b ρ hq => ⟨b, ρ, ⟨rfl, rfl⟩, live hq, ?_,
      fun _ _ _ hd => (dep_old hq.lt).mp hd⟩) ?_ (fun _ _ _ _ _ _ _ hp _ _ _ => live hp)⟩
  · obtain ⟨h3, h5⟩ := up hx; simpa [h5] using h.here h3 hj
  · obtain ⟨h3, h5⟩ := up hx; simpa [h5] using h.typed h3 (by simpa [h5] using hm)
  · obtain ⟨h3, h5⟩ := up hx; simpa [h5] using h.gone h3 hj
  · have h3 := (h.dep (live hq)).2
    obtain ⟨j, g1, e, g2, _, g3, _⟩ := (dep_old hq.lt).mp h3
    have := goodAt_lt (henv g1 (goodAt_get hq.1 g1) e g2).1
    refine (h.target (live hq)).to ?_ rfl
    have : q.root ≠ s.n := by omega
    simp [this]
  · rintro q b ρ b' ρ' b0 ρ0 _ _ _ ⟨rfl, rfl⟩ ⟨rfl, rfl⟩; exact ⟨rfl, rfl⟩

/-- Two held values become one. -/
theorem Inv.pair {k : Nat} {Γ : Env} {iy iz j : Info} {s : St} {v w : Val}
    (h : Inv k ((Γ ++ [iy]) ++ [iz]) ((s.hold v).hold w)) (hk : k ≤ Γ.length) (hy : iy.ok = true) (hz : iz.ok = true)
    (hty : j.ty = .pair iy.ty iz.ty) (hok : j.ok = true) (hng : j.gone = false) (henv : EnvOk 0 (Γ ++ [j]))
    (h1 : ∀ e, e ∈ iy.tgt → { e with src := .fst :: e.src } ∈ j.tgt)
    (h2 : ∀ e, e ∈ iz.tgt → { e with src := .snd :: e.src } ∈ j.tgt) :
    Inv k (Γ ++ [j]) (s.hold (.pr v w)) := by
  have hn : s.n = Γ.length := by have := h.len; simp at this; omega
  have hn1 : (s.hold v).n = (Γ ++ [iy]).length := by simp [hn]
  have hgy := good_of_ok hy
  have hgz := good_of_ok hz
  have hgj := good_of_ok hok
  have get1 : ((Γ ++ [iy]) ++ [iz])[Γ.length]? = some iy := (get_old (by simp)).trans get_last
  have get2 : ((Γ ++ [iy]) ++ [iz])[Γ.length + 1]? = some iz := by simp
  have wv : v.wt false iy.ty := by
    have := h.wt get1 hgy (by simpa [hn] using h.here get1 hy); simpa [hn] using this
  have ww : w.wt false iz.ty := by
    have := h.wt get2 hgz (by simpa [hn] using h.here get2 hz); simpa [hn] using this
  -- Where a pointer in the new state was before.
  have look : ∀ {q b ρ}, Live (Γ ++ [j]) (s.hold (.pr v w)) q b ρ → (b < Γ.length ∧
        Live ((Γ ++ [iy]) ++ [iz]) ((s.hold v).hold w) q b ρ) ∨
      (b = Γ.length ∧ ∃ ρ', ρ = .fst :: ρ' ∧ Live ((Γ ++ [iy]) ++ [iz]) ((s.hold v).hold w) q Γ.length ρ') ∨
      (b = Γ.length ∧ ∃ ρ', ρ = .snd :: ρ' ∧ Live ((Γ ++ [iy]) ++ [iz]) ((s.hold v).hold w) q (Γ.length + 1) ρ') := by
    intro q b ρ hq
    rcases (live_hold hn).mp hq with h1 | ⟨h1, _, h2⟩
    · exact .inl ⟨h1.lt, (live_hold hn1).mpr (.inl ((live_hold hn).mpr (.inl h1)))⟩
    · cases ρ with
      | nil => simp [Val.get] at h2
      | cons a ρ =>
        cases a <;> simp only [Val.get, reduceCtorEq] at h2
        · exact .inr (.inl ⟨h1, ρ, rfl, (live_hold hn1).mpr (.inl ((live_hold hn).mpr (.inr ⟨rfl, hgy, h2⟩)))⟩)
        · exact .inr (.inr ⟨h1, ρ, rfl, (live_hold hn1).mpr (.inr ⟨by simp, hgz, h2⟩)⟩)
  have tgt : ∀ {q b0 ρ0}, Live ((Γ ++ [iy]) ++ [iz]) ((s.hold v).hold w) q b0 ρ0 → Target (s.hold (.pr v w)) q :=
    fun {q _ _} hq0 => by
      refine (h.target hq0).to ?_ rfl
      have := Nat.lt_of_lt_of_le (h.lt hq0) hk
      have h1 : q.root ≠ s.n := by omega
      have h2 : q.root ≠ s.n + 1 := by omega
      simp [h1, h2]
  refine h.move henv (by simp [hn]) (fun c => ?_) h.fresh (Nat.le_refl _) (fun hx hi => ?_) (fun hx hm => ?_)
    (fun hx hi => ?_) (fun _ h _ => h) (fun a P m h0 _ _ hl => (lent_old (by omega)).mpr ((lent_old (by omega)).mp ((lent_old (by simp; omega)).mp hl)))
    (fun b ρ b0 ρ0 => (b < Γ.length ∧ b0 = b ∧ ρ0 = ρ) ∨ (b = Γ.length ∧ ρ = .fst :: ρ0 ∧ b0 = Γ.length) ∨
      (b = Γ.length ∧ ρ = .snd :: ρ0 ∧ b0 = Γ.length + 1)) (fun q b ρ hq => ?_)
    (fun q b ρ b' ρ' b0 ρ0 _ _ _ h1 h2 => ?_) (fun p a π q b ρ r hp hm hq hr => ?_)
  · have h1 := hold_cnt s (.pr v w) c
    have h2 := hold_cnt (s.hold v) w c
    have h3 := hold_cnt s v c
    have h4 : sumN (s.n + 1 + 1) _ = if s.mem c then 1 else 0 := h.cnt c
    simp only [hold_n, Val.cnt] at h1 h2
    show sumN (s.n + 1) _ = if s.mem c then 1 else 0
    omega
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨hb, rfl⟩
    · have := h.here ((get_old (by simp; omega)).trans ((get_old h1).trans h2)) hi
      have h3 : ¬ _ = s.n := Nat.ne_of_lt (hn ▸ h1)
      have h4 : ¬ _ = s.n + 1 := Nat.ne_of_lt (Nat.lt_succ_of_lt (hn ▸ h1))
      simpa [h3, h4] using this
    · subst hb; simp [hn]
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨hb, rfl⟩
    · have := h.typed ((get_old (by simp; omega)).trans ((get_old h1).trans h2))
      have h3 : ¬ _ = s.n := Nat.ne_of_lt (hn ▸ h1)
      have h4 : ¬ _ = s.n + 1 := Nat.ne_of_lt (Nat.lt_succ_of_lt (hn ▸ h1))
      simp only [hold_vals, hold_n, h3, h4, ite_false] at this hm ⊢
      exact this hm
    · subst hb; rw [hold_vals, ite_eq_left hn.symm, hty]; exact ⟨wv, ww⟩
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨hb, rfl⟩
    · have := h.gone ((get_old (by simp; omega)).trans ((get_old h1).trans h2)) hi
      have h3 : ¬ _ = s.n := Nat.ne_of_lt (hn ▸ h1)
      have h4 : ¬ _ = s.n + 1 := Nat.ne_of_lt (Nat.lt_succ_of_lt (hn ▸ h1))
      simpa [h3, h4] using this
    · rw [hng] at hi; cases hi
  · rcases look hq with ⟨h3, h4⟩ | ⟨rfl, ρ', rfl, h4⟩ | ⟨rfl, ρ', rfl, h4⟩
    · refine ⟨b, ρ, .inl ⟨h3, rfl, rfl⟩, h4, tgt h4, fun _ _ _ hd => ?_⟩
      exact (dep_old h3).mpr ((dep_old h3).mp ((dep_old (by simp; omega)).mp hd))
    · refine ⟨_, ρ', .inr (.inl ⟨rfl, rfl, rfl⟩), h4, tgt h4, fun _ _ _ hd => dep_last.mpr ?_⟩
      obtain ⟨e, g1, g2, g3, g4, g5, g6, g8⟩ := (dep_of get1).mp hd
      exact ⟨_, h1 e g1, g2, g3, g4, g5, by simpa using g6, g8⟩
    · refine ⟨_, ρ', .inr (.inr ⟨rfl, rfl, rfl⟩), h4, tgt h4, fun _ _ _ hd => dep_last.mpr ?_⟩
      obtain ⟨e, g1, g2, g3, g4, g5, g6, g8⟩ := (dep_of get2).mp hd
      exact ⟨_, h2 e g1, g2, g3, g4, g5, by simpa using g6, g8⟩
  · rcases h1 with ⟨h1, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ <;>
      rcases h2 with ⟨h2, h3, rfl⟩ | ⟨rfl, rfl, h3⟩ | ⟨rfl, rfl, h3⟩ <;> first | exact ⟨by omega, rfl⟩ | omega
  · obtain ⟨b0, ρ0, hq0⟩ : ∃ b0 ρ0, Live ((Γ ++ [iy]) ++ [iz]) ((s.hold v).hold w) q b0 ρ0 := by
      rcases look hq with ⟨_, h⟩ | ⟨_, ρ', _, h⟩ | ⟨_, ρ', _, h⟩ <;> exact ⟨_, _, h⟩
    rcases look hp with ⟨_, h⟩ | ⟨_, ρ', _, h3⟩ | ⟨_, ρ', _, h3⟩
    · exact h
    · exact absurd (h.made h3 hm hq0 hr).1 (by omega)
    · exact absurd (h.made h3 hm hq0 hr).1 (by omega)

/-! ## Using a place

`Reach` is what is known after following a path to the location `l`, when `rest` of the path still has to
be followed. `F` has the `&mut` pointers on the way, `T` is what the checker says a pointer to `l` would
depend on, and `t` is the type there. `m` says that the place is changed or borrowed with `&mut`. -/

structure Reach (k : Nat) (Γ : Env) (s : St) (m : Bool) (rest : List Step) (l : Loc) (F : Trail) (T : List Spot)
    (t : Ty) : Prop where
  good : goodAt Γ l.root = true
  lt : l.root < k
  val : ∃ u, (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp) ∧ u.wt false t
  dep : Ent T false l.root l.path [] t.noRef m
  ids : ∀ e, e ∈ F → e.1 < s.next
  /-- A usable pointer to this place, or to something around it, was followed on the way here. -/
  above : ∀ {v b ρ}, Live Γ s v b ρ → (m = true ∨ v.mutable = true) → v.root = l.root →
    ¬ Apart v.path (l.path ++ rest) → v.mutable = true ∧ ∃ r, (v.id, r) ∈ F ∧ l.path = v.path ++ r
  /-- No usable pointer was made from a `&mut` that is in this place. -/
  loose : ∀ {h σ v b ρ r}, Live Γ s h l.root σ → h.mutable = true → Live Γ s v b ρ →
    (m = true ∨ v.mutable = true) → (h.id, r) ∈ v.via → Apart (σ ++ .go :: r) (l.path ++ rest)
  made : ∀ {h c σ r}, Live Γ s h c σ → h.mutable = true → (h.id, r) ∈ F → c < k ∧
    (Ent T true c (σ ++ .go :: r) [] t.noRef m ∨ Lent Γ c (σ ++ .go :: r) m)
  /-- None of the pointers on the way is in this place. -/
  loop : ∀ {h c σ r}, Live Γ s h c σ → h.mutable = true → (h.id, r) ∈ F → ¬ (l.root = c ∧ l.path <+: σ)
  over : ∀ {h c σ r p d τ}, Live Γ s h c σ → h.mutable = true → (h.id, r) ∈ F → Live Γ s p d τ → p.root = c →
    p.path <+: σ → (p.mutable = true ∨ m = true) →
    p.mutable = true ∧ ∃ r', (p.id, r') ∈ F ∧ p.path ++ r' = σ ++ .go :: r
  outside : .lock ∉ l.path
  shut : ∀ {h c σ r}, Live Γ s h c σ → h.mutable = true → (h.id, r) ∈ F → .lock ∉ σ

theorem Ent.aim {T : List Spot} {thr : Bool} {x : Nat} {P : List Step} {t : Ty} {m : Bool}
    (h : Ent T thr x P [] t.noRef m) :
    Ent (T.map (·.aim m t.noRef false)) thr x P [] (Ty.ref m t).noRef.not m ∧
      Ent (T.map (·.aim m t.noRef false)) thr x P [] t.noRef m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h7, h8, h9⟩ := h
  have h10 : (e.aim m t.noRef false).Fits P := by simpa [Spot.Fits, Spot.aim] using h4
  exact ⟨⟨_, List.mem_map.mpr ⟨e, h1, rfl⟩, h2, h3, h10, h5, h7, fun _ => rfl, fun h => h⟩,
    ⟨_, List.mem_map.mpr ⟨e, h1, rfl⟩, h2, h3, h10, h5, h7,
      fun h => by simpa [Spot.aim, or_iff_right_of_imp h8] using h, fun h => h⟩⟩

/-- What is known about a new value `w`, where every pointer in it is new. They all lead to a `t`, and are `&mut` if `m`.
They were made from the same pointers, and lead to separate places. -/
structure Points (k : Nat) (Γ : Env) (s : St) (m : Bool) (t : Ty) (w : Val) (nx : Nat) (tgt : List Spot) : Prop where
  kind : ∀ {q ρ}, w.get ρ = some (.ptr q) → q.mutable = m ∧ q.to = t ∧ s.next ≤ q.id ∧ q.id < nx
  reach : ∀ {q ρ}, w.get ρ = some (.ptr q) → ∃ T, Reach k Γ s m [] ⟨q.root, q.path, q.stamp⟩ q.via T t ∧
    ∀ thr x P, Ent T thr x P [] t.noRef m → Ent tgt thr x P ρ t.noRef m
  apart : ∀ {q q' ρ ρ'}, w.get ρ = some (.ptr q) → w.get ρ' = some (.ptr q') → ρ ≠ ρ' →
    q.id ≠ q'.id ∧ Apart q.path q'.path ∧ ∀ i r, (i, r) ∈ q.via → ∃ r', (i, r') ∈ q'.via

/-- Hold a value with new pointers. -/
theorem Inv.points {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {m : Bool} {t : Ty} {w : Val} {m' : Mem}
    {nx : Nat} {j : Info} (hP : Points k Γ s m t w nx j.tgt) (hw : w.wt false j.ty) (hg : j.good = true) (hng : j.gone = false)
    (hc : ∀ c, w.cnt c + (if s.mem c then 1 else 0) = if m' c then 1 else 0) (hf : ∀ c, nx ≤ c → m' c = false)
    (hnx : s.next ≤ nx) (henv : EnvOk 0 (Γ ++ [j])) : Inv k (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) := by
  have hn : ({ s with mem := m', next := nx } : St).n = Γ.length := h.len
  have hn' : s.n = Γ.length := h.len
  have look : ∀ {q b ρ}, Live (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) q b ρ →
      (b < Γ.length ∧ Live Γ s q b ρ) ∨ (b = Γ.length ∧ w.get ρ = some (.ptr q)) := fun hq =>
    ((live_hold hn).mp hq).imp (fun h1 => ⟨h1.lt, h1⟩) fun h1 => ⟨h1.1, h1.2.2⟩
  have tgt : ∀ {q : Ptr}, Target s q → q.root < k → Target ({ s with mem := m', next := nx }.hold w) q := fun {q} ht hlt => by
    refine ht.to ?_ rfl
    have : q.root ≠ s.n := by omega
    simp [this]
  -- The numbers of the new pointers are new.
  have new : ∀ {p q b π ρ r}, w.get π = some (.ptr p) → Live (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) q b ρ →
      (p.id, r) ∉ q.via := fun hp1 hl hm => by
    have h0 := (hP.kind hp1).2.2.1
    rcases look hl with ⟨_, h1⟩ | ⟨_, h1⟩
    · exact Nat.lt_irrefl _ (Nat.lt_of_lt_of_le ((h.ids h1).2 _ hm) h0)
    · obtain ⟨_, hr, _⟩ := hP.reach h1
      exact Nat.lt_irrefl _ (Nat.lt_of_lt_of_le (hr.ids _ hm) h0)
  refine ⟨by simp [hn'], fun c => ?_, hf, fun hx hi => ?_,
    fun hx hm => ?_, fun hx hi => ?_, fun hl => ?_, fun hl => ?_, fun hl => ?_, fun hl => ?_, fun hl => ?_, fun hp hl h1 h2 h3 => ?_,
    fun hp hl h1 h2 h3 h4 => ?_, fun hh h1 hl h2 => ?_, fun hh h1 hl h2 => ?_, fun hh h1 hl h2 hp h3 h4 h5 h6 => ?_,
    fun hl => ?_, fun hh h1 hl h2 => ?_⟩
  · have h1 := hold_cnt { s with mem := m', next := nx } w c
    have h2 := h.cnt c
    have h3 := hc c
    show sumN (s.n + 1) _ = if m' c then 1 else 0
    simp only at h1
    omega
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, _⟩
    · simpa [Nat.ne_of_lt (hn' ▸ h1)] using h.here h2 hi
    · simpa [h1, hn'] using wt_not_moved hw
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
    · simp only [hold_vals, Nat.ne_of_lt (hn' ▸ h1), ite_false] at hm ⊢
      exact h.typed h2 hm
    · simpa only [hold_vals, h1, hn', ite_true] using hw
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨h1, rfl⟩
    · simpa [Nat.ne_of_lt (hn' ▸ h1)] using h.gone h2 hi
    · rw [hng] at hi; cases hi
  · rcases look hl with ⟨_, h1⟩ | ⟨_, h1⟩
    · exact h.lt h1
    · obtain ⟨_, hr, _⟩ := hP.reach h1; exact hr.lt
  · rcases look hl with ⟨h1, h2⟩ | ⟨rfl, h2⟩
    · obtain ⟨h3, h4⟩ := h.dep h2
      exact ⟨(goodAt_old (goodAt_lt h3)).trans h3, (dep_old h1).mpr h4⟩
    · obtain ⟨_, hr, he⟩ := hP.reach h2
      obtain ⟨k1, k2, _⟩ := hP.kind h2
      refine ⟨(goodAt_old (goodAt_lt hr.good)).trans hr.good, dep_last.mpr ?_⟩
      rw [k1, k2]; exact he _ _ _ hr.dep
  · rcases look hl with ⟨_, h2⟩ | ⟨_, h2⟩
    · exact tgt (h.target h2) (h.lt h2)
    · obtain ⟨_, hr, _⟩ := hP.reach h2
      exact tgt (by unfold Target; rw [(hP.kind h2).2.1]; exact hr.val) hr.lt
  · rcases look hl with ⟨_, h2⟩ | ⟨rfl, h2⟩
    · exact h.self h2
    · obtain ⟨_, hr, _⟩ := hP.reach h2; exact Nat.ne_of_lt (Nat.lt_of_lt_of_le hr.lt hk)
  · rcases look hl with ⟨_, h2⟩ | ⟨_, h2⟩
    · obtain ⟨h3, h4⟩ := h.ids h2
      exact ⟨Nat.lt_of_lt_of_le h3 hnx, fun e he => Nat.lt_of_lt_of_le (h4 e he) hnx⟩
    · obtain ⟨_, hr, _⟩ := hP.reach h2
      exact ⟨(hP.kind h2).2.2.2, fun e he => Nat.lt_of_lt_of_le (hr.ids e he) hnx⟩
  · rcases look hp with ⟨_, g1⟩ | ⟨rfl, g1⟩ <;> rcases look hl with ⟨_, g2⟩ | ⟨rfl, g2⟩
    · exact h.uniq g1 g2 h1 h2 h3
    · have := (h.ids g1).1; have := (hP.kind g2).2.2.1; omega
    · have := (h.ids g2).1; have := (hP.kind g1).2.2.1; omega
    · exact ⟨rfl, Classical.byContradiction fun hne => (hP.apart g1 g2 hne).1 h3⟩
  · rcases look hp with ⟨_, g1⟩ | ⟨rfl, g1⟩ <;> rcases look hl with ⟨_, g2⟩ | ⟨rfl, g2⟩
    · exact h.sep g1 g2 h1 h2 h3 h4
    · obtain ⟨_, hr, _⟩ := hP.reach g2
      exact .inl (hr.above g1 (.inr h1) h3 (by rwa [List.append_nil])).2
    · obtain ⟨_, hr, _⟩ := hP.reach g1
      exact .inr (hr.above g2 (.inl ((hP.kind g1).1 ▸ h1)) h3.symm fun h5 => h4 (by rw [List.append_nil] at h5; exact h5.symm))
    · exact absurd (hP.apart g1 g2 fun hne => h2 ⟨rfl, hne⟩).2.1 h4
  · rcases look hh with ⟨_, g1⟩ | ⟨rfl, g1⟩
    · rcases look hl with ⟨g3, g2⟩ | ⟨rfl, g2⟩
      · obtain ⟨a1, a3⟩ := h.made g1 h1 g2 h2
        exact ⟨a1, a3.imp (dep_old g3).mpr (lent_old (by omega)).mpr⟩
      · obtain ⟨_, hr, he⟩ := hP.reach g2
        obtain ⟨k1, k2, _⟩ := hP.kind g2
        obtain ⟨a1, a3⟩ := hr.made g1 h1 h2
        refine ⟨a1, a3.imp (fun a => dep_last.mpr ?_) fun a => (lent_old (by omega)).mpr (k1 ▸ a)⟩
        rw [k1, k2]; exact he _ _ _ a
    · exact absurd h2 (new g1 hl)
  · rcases look hh with ⟨_, g1⟩ | ⟨rfl, g1⟩
    · rcases look hl with ⟨g3, g2⟩ | ⟨rfl, g2⟩
      · exact h.loop g1 h1 g2 h2
      · obtain ⟨_, hr, _⟩ := hP.reach g2; exact hr.loop g1 h1 h2
    · exact absurd h2 (new g1 hl)
  · rcases look hh with ⟨_, g1⟩ | ⟨rfl, g1⟩
    · rcases look hl with ⟨g3, g2⟩ | ⟨rfl, g2⟩ <;> rcases look hp with ⟨g4, g5⟩ | ⟨rfl, g5⟩
      · exact h.over g1 h1 g2 h2 g5 h3 h4 h5 h6
      · obtain ⟨_, hr, _⟩ := hP.reach g5
        subst h4
        have := hr.loose g1 h1 g2 (by rwa [← (hP.kind g5).1]) h2
        rw [List.append_nil] at this
        exact absurd (h5.trans (List.prefix_append _ _)) this.2
      · obtain ⟨_, hr, _⟩ := hP.reach g2; exact hr.over g1 h1 h2 g5 h4 h5 (by rwa [← (hP.kind g2).1])
      · -- Two new pointers were made from the same ones, and none of those is where a new one leads to.
        obtain ⟨_, hr, _⟩ := hP.reach g5
        obtain ⟨r', h7⟩ := (hP.apart g2 g5 fun hne => h3 ⟨rfl, hne.symm⟩).2.2 _ _ h2
        exact absurd ⟨h4, h5⟩ (hr.loop g1 h1 h7)
    · exact absurd h2 (new g1 hl)
  · rcases look hl with ⟨_, h1⟩ | ⟨_, h1⟩
    · exact h.outside h1
    · obtain ⟨_, hr, _⟩ := hP.reach h1; exact hr.outside
  · rcases look hh with ⟨_, g1⟩ | ⟨rfl, g1⟩
    · rcases look hl with ⟨_, g2⟩ | ⟨rfl, g2⟩
      · exact h.shut g1 h1 g2 h2
      · obtain ⟨_, hr, _⟩ := hP.reach g2; exact hr.shut g1 h1 h2
    · exact absurd h2 (new g1 hl)

/-- Make a pointer. -/
theorem Inv.point {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {m : Bool} {l : Loc} {F : Trail}
    {T : List Spot} {t t0 : Ty} (hr : Reach k Γ s m [] l F T t) {j : Info} (h0 : t0.open = t)
    (hj : j = .new (.ref m t0) (T.map (·.aim m t.noRef false))) (henv : EnvOk 0 (Γ ++ [j])) :
    Inv k (Γ ++ [j]) ({ s with next := s.next + 1 }.hold (.ptr ⟨m, l.root, l.path, l.stamp, t0, s.next, F⟩)) := by
  subst hj
  refine h.points hk (m := m) (t := t) (m' := s.mem) ⟨fun hq => ?_, fun hq => ?_, fun hq hq' hne => ?_⟩ ⟨rfl, rfl⟩ rfl rfl
    (fun c => by simp [Val.cnt]) (fun c hc => h.fresh c (Nat.le_of_succ_le hc)) (Nat.le_succ _) henv
  · obtain ⟨_, h1⟩ := ptr_get hq; cases h1; exact ⟨rfl, h0, Nat.le_refl _, Nat.lt_succ_self _⟩
  · obtain ⟨rfl, h1⟩ := ptr_get hq; cases h1; exact ⟨T, hr, fun _ _ _ h => h.aim.2⟩
  · exact absurd ((ptr_get hq).1.trans (ptr_get hq').1.symm) hne

/-! ## Writing through a place -/

/-- The value at `l` can be taken out or replaced. No usable pointer leads to something inside it, and none was
made from a `&mut` in it. -/
structure Room (k : Nat) (Γ : Env) (s : St) (l : Loc) (t : Ty) : Prop where
  good : goodAt Γ l.root = true
  lt : l.root < k
  val : ∃ u, (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp) ∧ u.wt false t
  around : ∀ {q b ρ}, Live Γ s q b ρ → q.root = l.root → ¬ Apart q.path l.path → q.path <+: l.path
  loose : ∀ {p σ q b ρ r}, Live Γ s p l.root (l.path ++ σ) → p.mutable = true → Live Γ s q b ρ → (p.id, r) ∈ q.via → False

/-- A place that was reached to change it. -/
theorem Reach.room {k : Nat} {Γ : Env} {s : St} {l : Loc} {F : Trail} {T : List Spot} {t : Ty}
    (hr : Reach k Γ s true [] l F T t) : Room k Γ s l t where
  good := hr.good
  lt := hr.lt
  val := hr.val
  around hq h1 h2 := by
    obtain ⟨_, r, _, h3⟩ := hr.above hq (.inl rfl) h1 (by simpa using h2)
    exact h3 ▸ List.prefix_append _ _
  loose hp hm hq h1 := by
    have := hr.loose hp hm hq (.inl rfl) h1
    rw [List.append_nil, List.append_assoc] at this
    exact this.2 (List.prefix_append _ _)

/-- What is in a mutex can be taken out or replaced too, even if the mutex was reached through a `&`. -/
theorem Reach.mutex {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {m : Bool} {l : Loc} {F : Trail} {T : List Spot} {t : Ty}
    (hr : Reach k Γ s m [] l F T (.mutex t)) : Room k Γ s l (.mutex t) := by
  obtain ⟨u, hu1, hu2⟩ := hr.val
  cases u <;> simp only [Val.wt] at hu2
  have into : ∀ {a : Step} {r : List Step} {x : Val}, (s.vals l.root).get (l.path ++ a :: r) = some x → a = .lock :=
    fun {a _ _} hx => by
      rw [get_append, at_get hu1] at hx
      cases a <;> simp [Val.get] at hx ⊢
  refine ⟨hr.good, hr.lt, hr.val, fun {q _ _} hq h1 h2 => ?_, fun {p σ _ _ _ _} hp hm hq h1 => ?_⟩
  · rcases not_apart h2 with h3 | ⟨r, h3⟩
    · exact h3
    · cases r with
      | nil => rw [← h3, List.append_nil]; exact List.prefix_refl _
      | cons a r =>
        obtain ⟨x, h4, _⟩ := h.target hq
        have h5 := at_get h4
        rw [h1, ← h3] at h5
        obtain rfl := into h5
        exact absurd (by rw [← h3]; simp) (h.outside hq)
  · cases σ with
    | nil =>
      have h2 := hp.2
      rw [List.append_nil, at_get hu1] at h2
      cases h2
    | cons a r =>
      obtain rfl := into hp.2
      exact absurd (by simp) (h.shut hp hm hq h1)

/-- After a change at `P` in `x`, a pointer to somewhere else, or to something around `P`, still works. -/
theorem Target.write {s : St} {q : Ptr} (h : Target s q) {l : Loc} {u w : Val} {T : Ty}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)) (hu : u.wt false T) (hw : w.wt false T)
    (hq : q.root = l.root → ¬ Apart q.path l.path → q.path <+: l.path) : Target (s.write l w) q := by
  obtain ⟨v, h1, h2⟩ := h
  by_cases hr : q.root = l.root
  · by_cases ha : Apart q.path l.path
    · refine ⟨v, ?_, h2⟩
      simp only [St.write, setVal_vals, setVal_slot, hr, ite_true]
      rw [at_set_apart _ _ _ _ _ ha.symm, ← hr]; exact h1
    · obtain ⟨r, hr'⟩ := hq hr ha
      refine ⟨v.set r w, ?_, ?_⟩
      · simp only [St.write, setVal_vals, setVal_slot, hr, ite_true]
        rw [← hr']; rw [hr] at h1; exact at_set_below _ _ _ _ _ _ _ h1
      · rw [hr] at h1; rw [← hr', at_append, h1] at hat
        exact wt_set h2 hat hu hw
  · exact ⟨v, by simpa [St.write, hr] using h1, h2⟩

theorem write_cnt {s : St} {l : Loc} (hl : l.root < s.n) {u w : Val} {c0 : Nat}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, c0)) (c : Nat) :
    sumN s.n (fun x => ((s.write l w).vals x).cnt c) + u.cnt c = sumN s.n (fun x => (s.vals x).cnt c) + w.cnt c := by
  have h1 := set_cnt hl ((s.vals l.root).set l.path w) c
  have h2 := cnt_set (s.vals l.root) w u c _ _ l.path hat
  show sumN s.n (fun x => ((s.setVal l.root ((s.vals l.root).set l.path w)).vals x).cnt c) + _ = _
  omega

/-- Put `w` in the place of `u`. The pointers in `w` come from the value that was held, or were in `u`.
`Rw` says where each was. -/
theorem Inv.write {k : Nat} {Γ Γ' : Env} {s : St} {v : Val} {i : Info} (h : Inv k (Γ ++ [i]) (s.hold v))
    (hk : k ≤ Γ.length) (henv : EnvOk 0 Γ') (hlen : Γ'.length = Γ.length)
    (hget : ∀ {b : Nat} {j : Info}, Γ'[b]? = some j → ∃ i : Info, Γ[b]? = some i ∧ i.ty = j.ty ∧ i.good = j.good ∧
      i.ok = j.ok ∧ i.lent = j.lent ∧ i.gone = j.gone ∧ Cov i.tgt j.tgt)
    {l : Loc} {t : Ty} (hr : Room k (Γ ++ [i]) (s.hold v) l t) {u w : Val}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)) (hu : u.wt false t) (hw : w.wt false t)
    (Rw : List Step → Nat → List Step → Prop)
    (orig : ∀ r q, w.get r = some (.ptr q) → ∃ b0 ρ0, Rw r b0 ρ0 ∧ Live (Γ ++ [i]) (s.hold v) q b0 ρ0 ∧
      (b0 = Γ.length ∨ (b0 = l.root ∧ l.path <+: ρ0)) ∧
      ∀ thr x P, Dep (Γ ++ [i]) q b0 ρ0 thr x P → Dep Γ' q l.root (l.path ++ r) thr x P)
    (inj : ∀ r r' b0 ρ0, Rw r b0 ρ0 → Rw r' b0 ρ0 → r = r') {m' : Mem} {nx : Nat}
    (hc : ∀ c, w.cnt c + (if s.mem c then 1 else 0) = u.cnt c + v.cnt c + (if m' c then 1 else 0))
    (hf : ∀ c, nx ≤ c → m' c = false) (hnx : s.next ≤ nx) :
    Inv k Γ' { s.write l w with mem := m', next := nx } := by
  have hn : s.n = Γ.length := by simpa using h.len
  have hl : l.root < Γ.length := Nat.lt_of_lt_of_le hr.lt hk
  have hln : l.root ≠ s.n := by omega
  have hgood : ∀ b, goodAt Γ' b = true → goodAt Γ b = true := fun b hb => by
    obtain ⟨j, h1, h2⟩ := goodAt_iff.mp hb
    obtain ⟨i, h3, _, h4, _⟩ := hget h1
    exact goodAt_of h3 (h4.trans h2)
  have hatg := at_get hat
  have hvx : (s.write l w).vals l.root = (s.vals l.root).set l.path w := by simp [St.write]
  have hvo : ∀ {b}, b ≠ l.root → (s.write l w).vals b = s.vals b := fun hb => by simp [St.write, hb]
  have up : ∀ {q b ρ}, Live Γ s q b ρ → Live (Γ ++ [i]) (s.hold v) q b ρ := fun hq => (live_hold hn).mpr (.inl hq)
  have look : ∀ {q b ρ}, Live Γ' { s.write l w with mem := m', next := nx } q b ρ →
      (b = l.root ∧ ∃ r, ρ = l.path ++ r ∧ w.get r = some (.ptr q)) ∨
        (¬ (b = l.root ∧ l.path <+: ρ) ∧ b < Γ.length ∧ Live (Γ ++ [i]) (s.hold v) q b ρ) := by
    rintro q b ρ ⟨h1, h2⟩
    have hb := hgood b h1
    by_cases hbl : b = l.root
    · subst hbl
      replace h2 : ((s.vals l.root).set l.path w).get ρ = some (.ptr q) := by rw [← hvx]; exact h2
      rcases get_set_ptr hatg h2 with h3 | ⟨h3, h4⟩
      · exact .inl ⟨rfl, h3⟩
      · exact .inr ⟨fun h => h3.1 h.2, goodAt_lt hb, up ⟨hb, h4⟩⟩
    · replace h2 : (s.vals b).get ρ = some (.ptr q) := by rw [← hvo hbl]; exact h2
      exact .inr ⟨fun h => hbl h.1, goodAt_lt hb, up ⟨hb, h2⟩⟩
  have tgt : ∀ {q b0 ρ0}, Live (Γ ++ [i]) (s.hold v) q b0 ρ0 →
      Target { s.write l w with mem := m', next := nx } q := fun {q _ _} hq0 => by
    have h1 := Nat.lt_of_lt_of_le (h.lt hq0) hk
    have h2 : Target s q := (h.target hq0).to (by simp [show q.root ≠ s.n by omega]) rfl
    exact h2.write hat hu hw (hr.around hq0)
  refine h.move henv (by simpa [St.write, hlen] using hn) (fun c => ?_) hf hnx (fun {x _} hx hj => ?_)
    (fun {x _} hx hm => ?_) (fun {x _} hx hj => ?_) (fun _ h _ => h) (fun a P m h1 h0 ha hl => ?_)
    (fun b ρ b0 ρ0 => (b = l.root ∧ ∃ r, ρ = l.path ++ r ∧ Rw r b0 ρ0 ∧
        (b0 = Γ.length ∨ (b0 = l.root ∧ l.path <+: ρ0))) ∨
      (¬ (b = l.root ∧ l.path <+: ρ) ∧ b < Γ.length ∧ b0 = b ∧ ρ0 = ρ)) (fun q b ρ hq => ?_)
    (fun q b ρ b' ρ' b0 ρ0 _ _ _ h1 h2 => ?_) (fun p a π q b ρ r hp hm hq hr' => ?_)
  · have h1 := write_cnt (hn ▸ hl) (w := w) hat c
    have h2 : sumN (s.n + 1) _ = if s.mem c then 1 else 0 := h.cnt c
    rw [hold_cnt] at h2
    have h3 := hc c
    show sumN s.n (fun x => ((s.write l w).vals x).cnt c) = if m' c then 1 else 0
    omega
  · obtain ⟨i', h1, _, _, h2, _⟩ := hget hx
    have h3 := lookup_lt h1
    have h4 := h.here ((get_old h3).trans h1) (h2.trans hj)
    rw [hold_vals, ite_eq_right (by omega)] at h4
    show (s.write l w).vals _ ≠ _
    by_cases hxl : x = l.root
    · subst hxl; rw [hvx]
      intro he
      have h5 := get_set (w := w) hatg
      rw [he] at h5
      exact get_ne_moved h5 (wt_not_moved hw) rfl
    · rw [hvo hxl]; exact h4
  · obtain ⟨i', h1, h0, _⟩ := hget hx
    have h3 := lookup_lt h1
    have h4 := h.typed ((get_old h3).trans h1)
    rw [hold_vals, ite_eq_right (by omega), h0] at h4
    replace hm : (s.write l w).vals _ ≠ _ := hm
    show ((s.write l w).vals _).wt _ _
    by_cases hxl : x = l.root
    · subst hxl; rw [hvx]
      exact wt_set (h4 (get_ne_moved hatg (wt_not_moved hu))) hat hu hw
    · rw [hvo hxl] at hm ⊢; exact h4 hm
  · obtain ⟨i', h1, _, _, _, _, h2, _⟩ := hget hx
    have h3 := lookup_lt h1
    have h4 := h.gone ((get_old h3).trans h1) (h2.trans hj)
    rw [hold_vals, ite_eq_right (by omega)] at h4
    show (s.write l w).vals _ = _
    by_cases hxl : x = l.root
    · subst hxl; exact absurd h4 (get_ne_moved hatg (wt_not_moved hu))
    · rw [hvo hxl]; exact h4
  · obtain ⟨j, h2⟩ : ∃ j, Γ'[a]? = some j := ⟨_, (goodAt_iff.mp ha).choose_spec.1⟩
    obtain ⟨i', h3, _, _, _, h4, _⟩ := hget h2
    exact lent_get h3 h2 h4 ((lent_old (by omega)).mp hl)
  · rcases look hq with ⟨rfl, r, rfl, h1⟩ | ⟨h1, h2, h3⟩
    · obtain ⟨b0, ρ0, h2, h3, h4, h5⟩ := orig r q h1
      exact ⟨b0, ρ0, .inl ⟨rfl, r, rfl, h2, h4⟩, h3, tgt h3, h5⟩
    · refine ⟨b, ρ, .inr ⟨h1, h2, rfl, rfl⟩, h3, tgt h3, fun _ _ _ hd => ?_⟩
      obtain ⟨i', g1, g2⟩ := (dep_old h2).mp hd
      obtain ⟨j, g3⟩ : ∃ j, Γ'[b]? = some j := ⟨_, (goodAt_iff.mp hq.1).choose_spec.1⟩
      obtain ⟨i'', g4, _, _, _, _, _, g5⟩ := hget g3
      rw [g1] at g4; cases g4
      exact ⟨j, g3, g2.mono g5⟩
  · rcases h1 with ⟨rfl, r, rfl, h1, h3⟩ | ⟨h1, h3, rfl, rfl⟩ <;>
      rcases h2 with ⟨rfl, r', rfl, h2, h4⟩ | ⟨h2, h4, h5, h6⟩
    · exact ⟨rfl, by rw [inj r r' _ _ h1 h2]⟩
    · subst h5; subst h6; exact absurd (h3.resolve_left (Nat.ne_of_lt h4)) h2
    · exact absurd (h4.resolve_left (Nat.ne_of_lt h3)) h1
    · exact ⟨h5, h6⟩
  · obtain ⟨b1, ρ1, hq0⟩ : ∃ b0 ρ0, Live (Γ ++ [i]) (s.hold v) q b0 ρ0 := by
      rcases look hq with ⟨_, r, _, h1⟩ | ⟨_, _, h3⟩
      · obtain ⟨b0, ρ0, _, h3, _⟩ := orig r q h1; exact ⟨_, _, h3⟩
      · exact ⟨_, _, h3⟩
    rcases look hp with ⟨rfl, r', rfl, h1⟩ | ⟨_, _, h3⟩
    · obtain ⟨b0, ρ0, _, h3, h4, _⟩ := orig r' p h1
      rcases h4 with rfl | ⟨rfl, h4⟩
      · exact absurd (h.made h3 hm hq0 hr').1 (by omega)
      · obtain ⟨σ, rfl⟩ := h4
        exact (hr.loose h3 hm hq0 hr').elim
    · exact h3

/-- Take a part out of the value at a place, and hold it. `w` is what stays there. `Rw` and `Ra` say where in
the old value `u` each pointer was. -/
theorem Inv.extract {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {l : Loc} {t : Ty}
    (hr : Room k Γ s l t) {u w a : Val}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)) (hwr : w.wt false t) {j : Info}
    (hwa : a.wt false j.ty) (henv : EnvOk 0 (Γ ++ [j])) (hgj : j.good = true) (hc : ∀ c, w.cnt c + a.cnt c = u.cnt c)
    (Rw Ra : List Step → List Step → Prop)
    (origw : ∀ r q, w.get r = some (.ptr q) → ∃ r0, Rw r r0 ∧ u.get r0 = some (.ptr q) ∧ ∀ thr x P,
      Dep Γ q l.root (l.path ++ r0) thr x P → Dep Γ q l.root (l.path ++ r) thr x P)
    (origa : ∀ r q, a.get r = some (.ptr q) → ∃ r0, Ra r r0 ∧ u.get r0 = some (.ptr q) ∧ ∀ thr x P,
      Dep Γ q l.root (l.path ++ r0) thr x P → Ent j.tgt thr x P r q.to.noRef q.mutable)
    (injw : ∀ {r r' r0}, Rw r r0 → Rw r' r0 → r = r') (inja : ∀ {r r' r0}, Ra r r0 → Ra r' r0 → r = r')
    (injwa : ∀ {r r' r0}, Rw r r0 → Ra r' r0 → False) (hng : j.gone = false := by rfl) :
    Inv k (Γ ++ [j]) ((s.write l w).hold a) := by
  have hn : s.n = Γ.length := h.len
  have hn1 : (s.write l w).n = Γ.length := hn
  have hl : l.root < Γ.length := Nat.lt_of_lt_of_le hr.lt hk
  have hatg := at_get hat
  obtain ⟨u', hv1, hv2⟩ := hr.val
  rw [hat] at hv1; cases hv1
  have hvx : (s.write l w).vals l.root = (s.vals l.root).set l.path w := by simp [St.write]
  have hvo : ∀ {b}, b ≠ l.root → (s.write l w).vals b = s.vals b := fun hb => by simp [St.write, hb]
  have inner : ∀ (r : List Step), (s.vals l.root).get (l.path ++ r) = u.get r := fun r => by
    rw [get_append, hatg]; rfl
  have look : ∀ {q b ρ}, Live (Γ ++ [j]) ((s.write l w).hold a) q b ρ →
      (b = l.root ∧ ∃ r, ρ = l.path ++ r ∧ w.get r = some (.ptr q)) ∨
      (b = Γ.length ∧ a.get ρ = some (.ptr q)) ∨
        (¬ (b = l.root ∧ l.path <+: ρ) ∧ b < Γ.length ∧ Live Γ s q b ρ) := by
    intro q b ρ hq
    rcases (live_hold hn1).mp hq with ⟨h1, h2⟩ | ⟨h1, _, h2⟩
    · by_cases hbl : b = l.root
      · subst hbl
        rw [hvx] at h2
        rcases get_set_ptr hatg h2 with h3 | ⟨h3, h4⟩
        · exact .inl ⟨rfl, h3⟩
        · exact .inr (.inr ⟨fun h => h3.1 h.2, hl, h1, h4⟩)
      · rw [hvo hbl] at h2; exact .inr (.inr ⟨fun h => hbl h.1, goodAt_lt h1, h1, h2⟩)
    · exact .inr (.inl ⟨h1, h2⟩)
  have was : ∀ {q r0}, u.get r0 = some (.ptr q) → Live Γ s q l.root (l.path ++ r0) := fun h1 =>
    ⟨hr.good, by rw [inner]; exact h1⟩
  have tgt : ∀ {q b0 ρ0}, Live Γ s q b0 ρ0 → Target ((s.write l w).hold a) q := fun {q _ _} hq0 => by
    have h1 := Nat.lt_of_lt_of_le (h.lt hq0) hk
    refine Target.to ((h.target hq0).write hat hv2 hwr (hr.around hq0)) ?_ rfl
    simp [St.write, show q.root ≠ s.n by omega]
  refine h.move henv (by simp [St.write, hn]) (fun x => ?_) h.fresh (Nat.le_refl _) (fun {x _} hx hi => ?_)
    (fun {x _} hx hm => ?_) (fun {x _} hx hi => ?_) (fun _ h _ => h) (fun a P m h1 _ _ hl => (lent_old (by omega)).mpr hl)
    (fun b ρ b0 ρ0 => (b = l.root ∧ b0 = l.root ∧ ∃ r r0, ρ = l.path ++ r ∧ ρ0 = l.path ++ r0 ∧ Rw r r0) ∨
      (b = Γ.length ∧ b0 = l.root ∧ ∃ r0, ρ0 = l.path ++ r0 ∧ Ra ρ r0) ∨
      (¬ (b = l.root ∧ l.path <+: ρ) ∧ b < Γ.length ∧ b0 = b ∧ ρ0 = ρ)) (fun q b ρ hq => ?_)
    (fun q b ρ b' ρ' b0 ρ0 _ _ _ h1 h2 => ?_) (fun p a' π q b ρ r hp hm hq hr' => ?_)
  · have h1 := write_cnt (hn ▸ hl) (w := w) hat x
    have h2 := h.cnt x
    have h3 := hold_cnt (s.write l w) a x
    have h4 := hc x
    show sumN (s.n + 1) _ = if s.mem x then 1 else 0
    change sumN (s.n + 1) _ = sumN s.n _ + _ at h3
    omega
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨rfl, _⟩
    · have h4 := h.here h2 hi
      rw [hold_vals, ite_eq_right (by omega)]
      by_cases hxl : x = l.root
      · subst hxl; rw [hvx]
        intro he
        have h5 := get_set (w := w) hatg
        rw [he] at h5
        exact get_ne_moved h5 (wt_not_moved hwr) rfl
      · rw [hvo hxl]; exact h4
    · rw [hold_vals, ite_eq_left (by omega)]; exact wt_not_moved hwa
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨rfl, rfl⟩
    · have h4 := h.typed h2
      rw [hold_vals, ite_eq_right (by omega)] at hm ⊢
      by_cases hxl : x = l.root
      · subst hxl; rw [hvx]
        exact wt_set (h4 (get_ne_moved hatg (wt_not_moved hv2))) hat hv2 hwr
      · rw [hvo hxl] at hm ⊢; exact h4 hm
    · rw [hold_vals, ite_eq_left (by omega)]; exact hwa
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨rfl, rfl⟩
    · have h4 := h.gone h2 hi
      rw [hold_vals, ite_eq_right (by omega)]
      by_cases hxl : x = l.root
      · subst hxl; exact absurd h4 (get_ne_moved hatg (wt_not_moved hv2))
      · rw [hvo hxl]; exact h4
    · rw [hng] at hi; cases hi
  · rcases look hq with ⟨rfl, r, rfl, h1⟩ | ⟨rfl, h1⟩ | ⟨h1, h2, h3⟩
    · obtain ⟨r0, h2, h3, h4⟩ := origw r q h1
      exact ⟨_, _, .inl ⟨rfl, rfl, r, r0, rfl, rfl, h2⟩, was h3, tgt (was h3), fun _ _ _ hd => (dep_old hl).mpr (h4 _ _ _ hd)⟩
    · obtain ⟨r0, h2, h3, h4⟩ := origa ρ q h1
      exact ⟨_, _, .inr (.inl ⟨rfl, rfl, r0, rfl, h2⟩), was h3, tgt (was h3), fun _ _ _ hd => dep_last.mpr (h4 _ _ _ hd)⟩
    · exact ⟨b, ρ, .inr (.inr ⟨h1, h2, rfl, rfl⟩), h3, tgt h3, fun _ _ _ hd => (dep_old h2).mpr hd⟩
  · rcases h1 with ⟨rfl, rfl, r, r0, rfl, rfl, h1⟩ | ⟨rfl, rfl, r0, rfl, h1⟩ | ⟨h1, h3, rfl, rfl⟩ <;>
      rcases h2 with ⟨rfl, h5, r', r1, rfl, h6, h2⟩ | ⟨rfl, h5, r1, h6, h2⟩ | ⟨h2, h4, h5, h6⟩
    · rw [List.append_cancel_left_eq] at h6; subst h6; exact ⟨rfl, by rw [injw h1 h2]⟩
    · rw [List.append_cancel_left_eq] at h6; subst h6; exact (injwa h1 h2).elim
    · subst h5; exact absurd ⟨rfl, h6 ▸ List.prefix_append _ _⟩ h2
    · rw [List.append_cancel_left_eq] at h6; subst h6; exact (injwa h2 h1).elim
    · rw [List.append_cancel_left_eq] at h6; subst h6; exact ⟨rfl, inja h1 h2⟩
    · subst h5; exact absurd ⟨rfl, h6 ▸ List.prefix_append _ _⟩ h2
    · subst h5; exact absurd ⟨rfl, h6 ▸ List.prefix_append _ _⟩ h1
    · subst h5; exact absurd ⟨rfl, h6 ▸ List.prefix_append _ _⟩ h1
    · exact ⟨h5, h6⟩
  · obtain ⟨b1, ρ1, hq0⟩ : ∃ b0 ρ0, Live Γ s q b0 ρ0 := by
      rcases look hq with ⟨_, r, _, h1⟩ | ⟨_, h1⟩ | ⟨_, _, h1⟩
      · obtain ⟨r0, _, h3, _⟩ := origw r q h1; exact ⟨_, _, was h3⟩
      · obtain ⟨r0, _, h3, _⟩ := origa ρ q h1; exact ⟨_, _, was h3⟩
      · exact ⟨_, _, h1⟩
    have bad : ∀ {r'}, Live Γ s p l.root (l.path ++ r') → False := fun h1 => hr.loose h1 hm hq0 hr'
    rcases look hp with ⟨_, r, _, h1⟩ | ⟨_, h1⟩ | ⟨_, _, h1⟩
    · obtain ⟨r0, _, h3, _⟩ := origw r p h1; exact (bad (was h3)).elim
    · obtain ⟨r0, _, h3, _⟩ := origa π p h1; exact (bad (was h3)).elim
    · exact h1

/-- Put the held value `v` in the place of `u`, and hold `u`. The type there can change, if `hwt` and `htgt` hold. `hdep` is
about the pointers that stay where they are. -/
theorem Inv.swapTo {k : Nat} {Γ Γ' : Env} {s : St} {v : Val} {i : Info} (h : Inv k (Γ ++ [i]) (s.hold v))
    (hk : k ≤ Γ.length) (hgi : i.good = true) {j : Info} (henv : EnvOk 0 (Γ' ++ [j])) (hlen : Γ'.length = Γ.length)
    (hget : ∀ {b : Nat} {j : Info}, Γ'[b]? = some j → ∃ i : Info, Γ[b]? = some i ∧ i.good = j.good ∧
      i.ok = j.ok ∧ i.lent = j.lent ∧ i.gone = j.gone)
    {l : Loc} {t : Ty} (hr : Room k (Γ ++ [i]) (s.hold v) l t) {u : Val}
    (hdep : ∀ {b ρ i j w}, Γ[b]? = some i → Γ'[b]? = some j → ¬ (b = l.root ∧ l.path <+: ρ) → (s.vals b).get ρ = some w →
      ∀ {thr x P nr m}, Ent i.tgt thr x P ρ nr m → Ent j.tgt thr x P ρ nr m)
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)) (hu : u.wt false j.ty) (hv : v ≠ .moved)
    (hwt : ∀ {b : Nat} {j : Info}, Γ'[b]? = some j → (s.write l v).vals b ≠ .moved → ((s.write l v).vals b).wt false j.ty)
    (htgt : ∀ {q b ρ}, Live (Γ ++ [i]) (s.hold v) q b ρ → Target s q → Target (s.write l v) q)
    (hng : j.gone = false)
    (dv : ∀ r q, v.get r = some (.ptr q) → ∀ thr x P, Dep (Γ ++ [i]) q Γ.length r thr x P →
      Dep Γ' q l.root (l.path ++ r) thr x P)
    (du : ∀ r q, u.get r = some (.ptr q) → ∀ thr x P, Dep (Γ ++ [i]) q l.root (l.path ++ r) thr x P →
      Ent j.tgt thr x P r q.to.noRef q.mutable) :
    Inv k (Γ' ++ [j]) ((s.write l v).hold u) := by
  have hn : s.n = Γ.length := by simpa using h.len
  have hn1 : (s.write l v).n = Γ'.length := hn.trans hlen.symm
  have hl : l.root < Γ.length := Nat.lt_of_lt_of_le hr.lt hk
  have hatg := at_get hat
  have hgood : ∀ b, goodAt Γ' b = true → goodAt Γ b = true := fun b hb => by
    obtain ⟨j, h1, h2⟩ := goodAt_iff.mp hb
    obtain ⟨i, h3, h4, _⟩ := hget h1
    exact goodAt_of h3 (h4.trans h2)
  have hvx : (s.write l v).vals l.root = (s.vals l.root).set l.path v := by simp [St.write]
  have hvo : ∀ {b}, b ≠ l.root → (s.write l v).vals b = s.vals b := fun hb => by simp [St.write, hb]
  have up : ∀ {q b ρ}, Live Γ s q b ρ → Live (Γ ++ [i]) (s.hold v) q b ρ := fun hq => (live_hold hn).mpr (.inl hq)
  have look : ∀ {q b ρ}, Live (Γ' ++ [j]) ((s.write l v).hold u) q b ρ →
      (b = l.root ∧ ∃ r, ρ = l.path ++ r ∧ v.get r = some (.ptr q)) ∨ (b = Γ.length ∧ u.get ρ = some (.ptr q)) ∨
        (¬ (b = l.root ∧ l.path <+: ρ) ∧ b < Γ.length ∧ Live (Γ ++ [i]) (s.hold v) q b ρ) := by
    intro q b ρ hq
    rcases (live_hold hn1).mp hq with ⟨h1, h2⟩ | ⟨h1, _, h2⟩
    · have hb := hgood b h1
      by_cases hbl : b = l.root
      · subst hbl
        rw [hvx] at h2
        rcases get_set_ptr hatg h2 with h3 | ⟨h3, h4⟩
        · exact .inl ⟨rfl, h3⟩
        · exact .inr (.inr ⟨fun h => h3.1 h.2, hl, up ⟨hb, h4⟩⟩)
      · rw [hvo hbl] at h2; exact .inr (.inr ⟨fun h => hbl h.1, goodAt_lt hb, up ⟨hb, h2⟩⟩)
    · exact .inr (.inl ⟨h1.trans hlen, h2⟩)
  have wasv : ∀ {q r}, v.get r = some (.ptr q) → Live (Γ ++ [i]) (s.hold v) q Γ.length r := fun h1 =>
    (live_hold hn).mpr (.inr ⟨rfl, hgi, h1⟩)
  have wasu : ∀ {q r}, u.get r = some (.ptr q) → Live (Γ ++ [i]) (s.hold v) q l.root (l.path ++ r) := fun h1 =>
    ⟨hr.good, by rw [hold_vals, ite_eq_right (by omega), get_append, hatg]; exact h1⟩
  have tgt : ∀ {q b0 ρ0}, Live (Γ ++ [i]) (s.hold v) q b0 ρ0 → Target ((s.write l v).hold u) q := fun {q _ _} hq0 => by
    have h1 := Nat.lt_of_lt_of_le (h.lt hq0) hk
    have h2 : Target s q := (h.target hq0).to (by simp [show q.root ≠ s.n by omega]) rfl
    exact Target.to (htgt hq0 h2) (by simp [St.write, show q.root ≠ s.n by omega]) rfl
  refine h.move henv (by simp [St.write, hn, hlen]) (fun c => ?_) h.fresh (Nat.le_refl _) (fun {x _} hx hi => ?_)
    (fun {x _} hx hm => ?_) (fun {x _} hx hi => ?_) (fun _ h _ => h) (fun a P m h1 _ ha hl' => ?_)
    (fun b ρ b0 ρ0 => (b = l.root ∧ b0 = Γ.length ∧ ρ = l.path ++ ρ0) ∨ (b = Γ.length ∧ b0 = l.root ∧ ρ0 = l.path ++ ρ) ∨
      (¬ (b = l.root ∧ l.path <+: ρ) ∧ b < Γ.length ∧ b0 = b ∧ ρ0 = ρ)) (fun q b ρ hq => ?_)
    (fun q b ρ b' ρ' b0 ρ0 _ _ _ h1 h2 => ?_) (fun p a π q b ρ r hp hm hq hr' => ?_)
  · have h1 := write_cnt (hn ▸ hl) (w := v) hat c
    have h2 : sumN (s.n + 1) _ = if s.mem c then 1 else 0 := h.cnt c
    rw [hold_cnt] at h2
    have h3 := hold_cnt (s.write l v) u c
    show sumN (s.n + 1) _ = if s.mem c then 1 else 0
    change sumN (s.n + 1) _ = sumN s.n _ + _ at h3
    omega
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨rfl, _⟩
    · obtain ⟨i', h3, _, h5, _⟩ := hget h2
      have h4 := h.here ((get_old (lookup_lt h3)).trans h3) (h5.trans hi)
      rw [hold_vals, ite_eq_right (by omega)] at h4
      rw [hold_vals, ite_eq_right (by have : (s.write l v).n = s.n := rfl; omega)]
      by_cases hxl : x = l.root
      · subst hxl; rw [hvx]
        intro he
        have h5 := get_set (w := v) hatg
        rw [he] at h5
        exact get_ne_moved h5 hv rfl
      · rw [hvo hxl]; exact h4
    · rw [hold_vals, ite_eq_left hn1.symm]; exact wt_not_moved hu
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨rfl, rfl⟩
    · rw [hold_vals, ite_eq_right (by have : (s.write l v).n = s.n := rfl; omega)] at hm ⊢
      exact hwt h2 hm
    · rw [hold_vals, ite_eq_left hn1.symm]; exact hu
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨rfl, rfl⟩
    · obtain ⟨i', h3, _, _, _, h5⟩ := hget h2
      have h4 := h.gone ((get_old (lookup_lt h3)).trans h3) (h5.trans hi)
      rw [hold_vals, ite_eq_right (by omega)] at h4
      rw [hold_vals, ite_eq_right (by have : (s.write l v).n = s.n := rfl; omega)]
      by_cases hxl : x = l.root
      · subst hxl; exact absurd h4 (get_ne_moved hatg (wt_not_moved hu))
      · rw [hvo hxl]; exact h4
    · rw [hng] at hi; cases hi
  · have ha' : a < Γ'.length := by omega
    obtain ⟨j', h2⟩ : ∃ j', Γ'[a]? = some j' := ⟨_, List.getElem?_eq_getElem ha'⟩
    obtain ⟨i', h3, _, _, h4, _⟩ := hget h2
    exact (lent_old ha').mpr (lent_get h3 h2 h4 ((lent_old (by omega)).mp hl'))
  · rcases look hq with ⟨rfl, r, rfl, h1⟩ | ⟨rfl, h1⟩ | ⟨h1, h2, h3⟩
    · exact ⟨_, r, .inl ⟨rfl, rfl, rfl⟩, wasv h1, tgt (wasv h1), fun _ _ _ hd =>
        (dep_old (by omega)).mpr (dv r q h1 _ _ _ hd)⟩
    · refine ⟨_, _, .inr (.inl ⟨rfl, rfl, rfl⟩), wasu h1, tgt (wasu h1), fun _ _ _ hd => ?_⟩
      rw [← hlen]; exact dep_last.mpr (du ρ q h1 _ _ _ hd)
    · refine ⟨b, ρ, .inr (.inr ⟨h1, h2, rfl, rfl⟩), h3, tgt h3, fun _ _ _ hd => (dep_old (by omega)).mpr ?_⟩
      obtain ⟨i', g1, g2⟩ := (dep_old h2).mp hd
      have g3 : Γ'[b]? = some Γ'[b] := List.getElem?_eq_getElem (by omega)
      have g4 := h3.2
      rw [hold_vals, ite_eq_right (by omega)] at g4
      exact ⟨_, g3, hdep g1 g3 h1 g4 g2⟩
  · rcases h1 with ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨h1, h3, rfl, rfl⟩ <;>
      rcases h2 with ⟨rfl, h5, h6⟩ | ⟨rfl, h5, h6⟩ | ⟨h2, h4, h5, h6⟩
    · exact ⟨rfl, h6.symm⟩
    · omega
    · omega
    · omega
    · exact ⟨rfl, by simpa using h6⟩
    · subst h5; exact absurd ⟨rfl, h6 ▸ List.prefix_append _ _⟩ h2
    · omega
    · subst h5; exact absurd ⟨rfl, h6 ▸ List.prefix_append _ _⟩ h1
    · exact ⟨h5, h6⟩
  · obtain ⟨b1, ρ1, hq0⟩ : ∃ b0 ρ0, Live (Γ ++ [i]) (s.hold v) q b0 ρ0 := by
      rcases look hq with ⟨_, r, _, h1⟩ | ⟨_, h1⟩ | ⟨_, _, h1⟩
      · exact ⟨_, _, wasv h1⟩
      · exact ⟨_, _, wasu h1⟩
      · exact ⟨_, _, h1⟩
    rcases look hp with ⟨_, r, _, h1⟩ | ⟨_, h1⟩ | ⟨_, _, h1⟩
    · exact absurd (h.made (wasv h1) hm hq0 hr').1 (by omega)
    · exact (hr.loose (wasu h1) hm hq0 hr').elim
    · exact h1

/-- Put the held value `v` in the place of `u`, and hold `u`. -/
theorem Inv.swap {k : Nat} {Γ Γ' : Env} {s : St} {v : Val} {i : Info} (h : Inv k (Γ ++ [i]) (s.hold v))
    (hk : k ≤ Γ.length) (hgi : i.good = true) {j : Info} (henv : EnvOk 0 (Γ' ++ [j])) (hlen : Γ'.length = Γ.length)
    (hget : ∀ {b : Nat} {j : Info}, Γ'[b]? = some j → ∃ i : Info, Γ[b]? = some i ∧ i.ty = j.ty ∧ i.good = j.good ∧
      i.ok = j.ok ∧ i.lent = j.lent ∧ i.gone = j.gone ∧ Cov i.tgt j.tgt)
    {l : Loc} {t : Ty} (hr : Room k (Γ ++ [i]) (s.hold v) l t) {u : Val}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)) (hu : u.wt false t) (hv : v.wt false t)
    (hj : j.ty = t) (_ : j.good = true) (hng : j.gone = false)
    (dv : ∀ r q, v.get r = some (.ptr q) → ∀ thr x P, Dep (Γ ++ [i]) q Γ.length r thr x P →
      Dep Γ' q l.root (l.path ++ r) thr x P)
    (du : ∀ r q, u.get r = some (.ptr q) → ∀ thr x P, Dep (Γ ++ [i]) q l.root (l.path ++ r) thr x P →
      Ent j.tgt thr x P r q.to.noRef q.mutable) :
    Inv k (Γ' ++ [j]) ((s.write l v).hold u) := by
  have hn : s.n = Γ.length := by simpa using h.len
  refine h.swapTo hk hgi henv hlen (fun hb => let ⟨i, h1, _, h2, h3, h4, h5, _⟩ := hget hb; ⟨i, h1, h2, h3, h4, h5⟩) hr
    (fun hi hb _ _ _ _ _ _ _ he => by obtain ⟨_, h1, _, _, _, _, _, h2⟩ := hget hb; cases hi.symm.trans h1; exact he.mono h2)
    hat (hj ▸ hu) (wt_not_moved hv)
    (fun {b j'} hb hm => ?_) (fun hq h1 => h1.write hat hu hv (hr.around hq)) hng dv du
  obtain ⟨i', h3, h5, _⟩ := hget hb
  have hb' := lookup_lt h3
  have h4 := h.typed ((get_old hb').trans h3)
  rw [hold_vals, ite_eq_right (by omega), h5] at h4
  by_cases hbl : b = l.root
  · subst hbl
    have hvx : (s.write l v).vals l.root = (s.vals l.root).set l.path v := by simp [St.write]
    rw [hvx]
    exact wt_set (h4 (get_ne_moved (at_get hat) (wt_not_moved hu))) hat hu hv
  · have hvo : (s.write l v).vals b = s.vals b := by simp [St.write, hbl]
    rw [hvo] at hm ⊢; exact h4 hm

/-- Only what is said about variable `x` having a value changes, and that is right. -/
theorem Inv.relabel {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {x : Nat} {i j : Info} (hx : Γ[x]? = some i)
    (hty : j.ty = i.ty) (hgood : j.good = i.good) (htgt : j.tgt = i.tgt) (hlent : j.lent = i.lent)
    (hok : j.ok = true → s.vals x ≠ .moved) (hgone : j.gone = true → s.vals x = .moved)
    (henv : EnvOk 0 (Γ.set x j)) : Inv k (Γ.set x j) s := by
  have get : ∀ {b : Nat} {j' : Info}, (Γ.set x j)[b]? = some j' →
      (b = x ∧ j' = j) ∨ (b ≠ x ∧ Γ[b]? = some j') := fun hb => set_get hb
  have good : ∀ b, goodAt (Γ.set x j) b = goodAt Γ b := fun b => by
    unfold goodAt
    rw [List.getElem?_set]
    by_cases hb : x = b
    · subst hb; rw [ite_eq_left rfl, ite_eq_left (lookup_lt hx), hx]; exact hgood
    · rw [ite_eq_right hb]
  have live : ∀ {q b ρ}, Live (Γ.set x j) s q b ρ → Live Γ s q b ρ := fun hq => ⟨(good _).symm.trans hq.1, hq.2⟩
  refine h.move henv (h.len.trans (by simp)) h.cnt h.fresh (Nat.le_refl _) (fun hb hj => ?_) (fun hb hm => ?_)
    (fun hb hj => ?_) (fun _ h _ => h) (fun a P m _ _ _ hl => ?_) (fun b ρ b0 ρ0 => b = b0 ∧ ρ = ρ0)
    (fun q b ρ hq => ⟨b, ρ, ⟨rfl, rfl⟩, live hq, h.target (live hq), fun _ _ _ hd => ?_⟩) ?_
    (fun _ _ _ _ _ _ _ hp _ _ _ => live hp)
  · rcases get hb with ⟨rfl, rfl⟩ | ⟨_, h1⟩
    · exact hok hj
    · exact h.here h1 hj
  · rcases get hb with ⟨rfl, rfl⟩ | ⟨_, h1⟩
    · rw [hty]; exact h.typed hx hm
    · exact h.typed h1 hm
  · rcases get hb with ⟨rfl, rfl⟩ | ⟨_, h1⟩
    · exact hgone hj
    · exact h.gone h1 hj
  · obtain ⟨i', h1, h2⟩ := hl
    by_cases hax : a = x
    · subst hax; rw [hx] at h1; cases h1
      exact ⟨j, by simp [lookup_lt hx], hlent ▸ h2⟩
    · exact ⟨i', by rw [List.getElem?_set, ite_eq_right (Ne.symm hax)]; exact h1, h2⟩
  · obtain ⟨i', h1, h2⟩ := hd
    by_cases hax : b = x
    · subst hax; rw [hx] at h1; cases h1
      exact ⟨j, by simp [lookup_lt hx], htgt ▸ h2⟩
    · exact ⟨i', by rw [List.getElem?_set, ite_eq_right (Ne.symm hax)]; exact h1, h2⟩
  · rintro q b ρ b' ρ' b0 ρ0 _ _ _ ⟨rfl, rfl⟩ ⟨rfl, rfl⟩; exact ⟨rfl, rfl⟩

/-- Where something in a list was before item `i` was taken out. -/
def skipItem : Nat → List Step → List Step
  | 0, r => .tl :: r
  | i + 1, .tl :: r => .tl :: skipItem i r
  | _ + 1, r => r

/-- For the checker, everything stays where it was. -/
@[simp] theorem bare_skipItem (i : Nat) (r : List Step) : bare (skipItem i r) = bare r := by
  induction i generalizing r with
  | zero => rfl
  | succ i ih =>
    rcases r with _ | ⟨x, r⟩
    · rfl
    · cases x <;> simp [skipItem, ih]

theorem skipItem_inj {i : Nat} {r r' : List Step} (h : skipItem i r = skipItem i r') : r = r' := by
  induction i generalizing r r' with
  | zero => simpa [skipItem] using h
  | succ i ih =>
    rcases r with _ | ⟨x, r⟩ <;> rcases r' with _ | ⟨y, r'⟩ <;> try cases x
    all_goals try cases y
    all_goals simp only [skipItem, List.cons.injEq, reduceCtorEq, true_and, false_and] at h ⊢
    all_goals first | exact ih h | exact h

theorem skipItem_ne {i : Nat} {r r' : List Step} (h : skipItem i r = itemPath i ++ r') : False := by
  induction i generalizing r with
  | zero => simp [skipItem, itemPath] at h
  | succ i ih =>
    have h1 : itemPath (i + 1) ++ r' = .tl :: (itemPath i ++ r') := by simp [itemPath, List.replicate_succ]
    rw [h1] at h
    rcases r with _ | ⟨x, r⟩ <;> try cases x
    all_goals simp only [skipItem, List.cons.injEq, reduceCtorEq, true_and, false_and] at h
    exact ih h

theorem pull_ok {xs : Val} {t : Ty} (h : xs.wt true t) {i : Nat} {a rest : Val} (hp : xs.pull i = some (a, rest)) :
    a.wt false t ∧ rest.wt true t ∧ (∀ c, rest.cnt c + a.cnt c = xs.cnt c) ∧ (∀ r, xs.get (itemPath i ++ r) = a.get r) ∧
      ∀ r q, rest.get r = some (.ptr q) → xs.get (skipItem i r) = some (.ptr q) := by
  induction xs generalizing i rest with
  | cons b ys _ ih =>
    simp only [Val.wt] at h
    cases i with
    | zero =>
      simp only [Val.pull, Option.some.injEq, Prod.mk.injEq] at hp
      obtain ⟨rfl, rfl⟩ := hp
      exact ⟨h.1, h.2, fun c => by simp only [Val.cnt]; omega, fun r => rfl, fun r q hq => hq⟩
    | succ i =>
      simp only [Val.pull, Option.map_eq_some_iff] at hp
      obtain ⟨⟨a', r'⟩, h1, h2⟩ := hp
      simp only [Prod.mk.injEq] at h2
      obtain ⟨rfl, rfl⟩ := h2
      obtain ⟨g1, g2, g3, g4, g5⟩ := ih h.2 h1
      refine ⟨g1, by simp only [Val.wt]; exact ⟨h.1, g2⟩, fun c => ?_, fun r => ?_, fun r q hq => ?_⟩
      · have := g3 c; simp only [Val.cnt]; omega
      · simpa [itemPath, List.replicate_succ, Val.get] using g4 r
      · cases r with
        | nil => simp [Val.get] at hq
        | cons x r =>
          cases x <;> simp only [Val.get, reduceCtorEq] at hq
          · simpa [skipItem, Val.get] using hq
          · simpa [skipItem, Val.get] using g5 r q hq
  | _ => cases i <;> simp [Val.pull] at hp

theorem add_ok {xs v : Val} {t : Ty} (h : xs.wt true t) (hv : v.wt false t) :
    (xs.add v).wt true t ∧ (∀ c, (xs.add v).cnt c = xs.cnt c + v.cnt c) ∧
      ∀ r q, (xs.add v).get r = some (.ptr q) →
        (∃ r', r = itemPath xs.count ++ r' ∧ v.get r' = some (.ptr q)) ∨ xs.get r = some (.ptr q) := by
  induction xs with
  | cons b ys _ ih =>
    simp only [Val.wt] at h
    obtain ⟨g1, g2, g3⟩ := ih h.2
    refine ⟨⟨h.1, g1⟩, fun c => by simp only [Val.add, Val.cnt, g2]; omega, fun r q hq => ?_⟩
    cases r with
    | nil => cases hq
    | cons x r =>
      cases x <;> simp only [Val.add, Val.get, reduceCtorEq] at hq
      · exact .inr hq
      · rcases g3 r q hq with ⟨r', rfl, h1⟩ | h1
        · exact .inl ⟨r', by simp [itemPath, List.replicate_succ, Val.count], h1⟩
        · exact .inr h1
  | nil =>
    refine ⟨⟨hv, trivial⟩, fun c => by simp [Val.add, Val.cnt], fun r q hq => ?_⟩
    cases r with
    | nil => cases hq
    | cons x r =>
      cases x <;> simp only [Val.add, Val.get, reduceCtorEq] at hq
      · exact .inl ⟨r, rfl, hq⟩
      · cases r <;> simp [Val.get] at hq
  | _ => simp [Val.wt] at h

/-- Take an item out of a buffer, and hold it. -/
theorem Inv.pull {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {l : Loc} {t : Ty}
    (hr : Room k Γ s l (.own t)) {c : Nat} {t' : Ty} {xs a rest : Val} {n : Nat} (hp : xs.pull n = some (a, rest))
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (.own c t' xs, l.stamp)) {j : Info}
    (hj : j.ty = t.open) (henv : EnvOk 0 (Γ ++ [j])) (hgj : j.good = true) (hng : j.gone = false)
    (hL : ∀ r q, a.get r = some (.ptr q) → ∀ thr x P, Dep Γ q l.root (l.path ++ .inn :: (itemPath n ++ r)) thr x P →
      Ent j.tgt thr x P r q.to.noRef q.mutable) :
    Inv k (Γ ++ [j]) ((s.write l (.own c t' rest)).hold a) := by
  obtain ⟨u, hv1, hv2⟩ := hr.val
  rw [hat] at hv1; cases hv1
  simp only [Val.wt] at hv2
  obtain ⟨p1, p2, p3, p4, p5⟩ := pull_ok hv2.2 hp
  refine h.extract hk hr hat (by simp only [Val.wt]; exact ⟨hv2.1, p2⟩) (hj ▸ p1) henv hgj
    (fun c => by have := p3 c; simp only [Val.cnt]; omega) (fun r r0 => ∃ r1, r = .inn :: r1 ∧ r0 = .inn :: skipItem n r1)
    (fun r r0 => r0 = .inn :: (itemPath n ++ r)) (fun r q hq => ?_) (fun r q hq => ⟨_, rfl, (p4 r).trans hq, hL r q hq⟩) ?_ ?_ ?_ hng
  · cases r with
    | nil => simp [Val.get] at hq
    | cons x r =>
      cases x <;> simp only [Val.get, reduceCtorEq] at hq
      refine ⟨_, ⟨r, rfl, rfl⟩, p5 r q hq, fun _ _ _ hd => ?_⟩
      obtain ⟨i, g1, e, g2, g3, g4, g5, g6, g7, g9⟩ := hd
      exact ⟨i, g1, e, g2, g3, g4, g5, g6, by simpa using g7, g9⟩
  · rintro _ _ _ ⟨r, rfl, rfl⟩ ⟨r', rfl, h⟩; simp only [List.cons.injEq, true_and] at h; rw [skipItem_inj h]
  · rintro r r' _ rfl h; simpa using h
  · rintro _ r' _ ⟨r, rfl, rfl⟩ h; simp only [List.cons.injEq, true_and] at h; exact skipItem_ne h

/-- Take the value out of a mutex, and hold it. -/
theorem Inv.lock {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {l : Loc} {t : Ty}
    (hr : Room k Γ s l (.mutex t)) {t' : Ty} {a rest : Val}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (.mutex t' (.cons a rest), l.stamp)) {j : Info}
    (hj : j.ty = t.open) (henv : EnvOk 0 (Γ ++ [j])) (hgj : j.good = true) (hng : j.gone = false)
    (hL : ∀ r q, a.get r = some (.ptr q) → ∀ thr x P, Dep Γ q l.root (l.path ++ .lock :: .hd :: r) thr x P →
      Ent j.tgt thr x P r q.to.noRef q.mutable) :
    Inv k (Γ ++ [j]) ((s.write l (.mutex t' rest)).hold a) := by
  obtain ⟨u, hv1, hv2⟩ := hr.val
  rw [hat] at hv1; cases hv1
  simp only [Val.wt] at hv2
  refine h.extract hk hr hat (by simp only [Val.wt]; exact ⟨hv2.1, hv2.2.2⟩) (hj ▸ hv2.2.1) henv hgj
    (fun c => by simp only [Val.cnt]; omega) (fun r r0 => ∃ r1, r = .lock :: r1 ∧ r0 = .lock :: .tl :: r1)
    (fun r r0 => r0 = .lock :: .hd :: r) (fun r q hq => ?_) (fun r q hq => ⟨_, rfl, hq, hL r q hq⟩) ?_ ?_ ?_ hng
  · cases r with
    | nil => simp [Val.get] at hq
    | cons x r =>
      cases x <;> simp only [Val.get, reduceCtorEq] at hq
      refine ⟨_, ⟨r, rfl, rfl⟩, hq, fun _ _ _ hd => ?_⟩
      obtain ⟨i, g1, e, g2, g3, g4, g5, g6, g7, g9⟩ := hd
      exact ⟨i, g1, e, g2, g3, g4, g5, g6, by simpa using g7, g9⟩
  · rintro _ _ _ ⟨r, rfl, rfl⟩ ⟨r', rfl, h⟩; simp only [List.cons.injEq, true_and] at h; rw [h]
  · rintro r r' _ rfl h; simpa using h
  · rintro _ r' _ ⟨r, rfl, rfl⟩ h; simp at h

/-- Take the whole value at a place, and put a value without pointers and buffers there. -/
theorem Inv.swapOut {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) (hk : k ≤ Γ.length) {l : Loc} {t : Ty}
    (hr : Room k Γ s l t) {u w : Val}
    (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp)) (hw : w.wt false t)
    (hw1 : ∀ r q, w.get r ≠ some (.ptr q)) (hw2 : ∀ c, w.cnt c = 0) {j : Info}
    (hj : j.ty = t) (henv : EnvOk 0 (Γ ++ [j])) (hgj : j.good = true) (hng : j.gone = false)
    (hL : ∀ r q, u.get r = some (.ptr q) → ∀ thr x P, Dep Γ q l.root (l.path ++ r) thr x P →
      Ent j.tgt thr x P r q.to.noRef q.mutable) :
    Inv k (Γ ++ [j]) ((s.write l w).hold u) := by
  obtain ⟨u', hv1, hv2⟩ := hr.val
  rw [hat] at hv1; cases hv1
  exact h.extract hk hr hat hw (hj ▸ hv2) henv hgj (fun c => by rw [hw2, Nat.zero_add]) (fun _ _ => False) (fun r r0 => r0 = r)
    (fun r q hq => absurd hq (hw1 r q)) (fun r q hq => ⟨_, rfl, hq, hL r q hq⟩) (fun h => h.elim)
    (fun h1 h2 => h1.symm.trans h2) (fun h => h.elim) hng

/-! ## Changing the shape of a held value -/

/-- A held value becomes another one with the same pointers and buffers, apart from a new or a freed buffer.
`R` says where each pointer was. -/
theorem Inv.reshape {k : Nat} {Γ : Env} {i j : Info} {s : St} {v w : Val} (h : Inv k (Γ ++ [i]) (s.hold v))
    (hk : k ≤ Γ.length) (hi : i.good = true) (hj : j.good = true) (hw : w.wt false j.ty) (henv : EnvOk 0 (Γ ++ [j]))
    {m' : Mem} {nx : Nat} (hc : ∀ c, w.cnt c + (if s.mem c then 1 else 0) = v.cnt c + (if m' c then 1 else 0))
    (hf : ∀ c, nx ≤ c → m' c = false) (hnx : s.next ≤ nx) (R : List Step → List Step → Prop)
    (orig : ∀ r q, w.get r = some (.ptr q) → ∃ r0, R r r0 ∧ v.get r0 = some (.ptr q) ∧ ∀ thr x P,
      Ent i.tgt thr x P r0 q.to.noRef q.mutable → Ent j.tgt thr x P r q.to.noRef q.mutable)
    (inj : ∀ {r r' r0}, R r r0 → R r' r0 → r = r') (hng : j.gone = false := by rfl) :
    Inv k (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) := by
  have hn : s.n = Γ.length := by simpa using h.len
  have hn1 : ({ s with mem := m', next := nx } : St).n = Γ.length := hn
  have look : ∀ {q b ρ}, Live (Γ ++ [j]) ({ s with mem := m', next := nx }.hold w) q b ρ →
      (b < Γ.length ∧ Live (Γ ++ [i]) (s.hold v) q b ρ) ∨ (b = Γ.length ∧ w.get ρ = some (.ptr q)) := fun hq => by
    rcases (live_hold hn1).mp hq with h1 | ⟨h1, _, h2⟩
    · exact .inl ⟨h1.lt, (live_hold hn).mpr (.inl h1)⟩
    · exact .inr ⟨h1, h2⟩
  have was : ∀ {q r0}, v.get r0 = some (.ptr q) → Live (Γ ++ [i]) (s.hold v) q Γ.length r0 := fun h1 =>
    (live_hold hn).mpr (.inr ⟨rfl, hi, h1⟩)
  have tgt : ∀ {q b0 ρ0}, Live (Γ ++ [i]) (s.hold v) q b0 ρ0 →
      Target ({ s with mem := m', next := nx }.hold w) q := fun {q _ _} hq0 => by
    refine (h.target hq0).to ?_ rfl
    have := Nat.lt_of_lt_of_le (h.lt hq0) hk
    simp [show q.root ≠ s.n by omega]
  refine h.move henv (by simp [hn]) (fun c => ?_) hf hnx (fun hx hi => ?_) (fun hx hm => ?_) (fun hx hi => ?_)
    (fun _ h _ => h) (fun a P m h0 _ _ hl => (lent_old (by omega)).mpr ((lent_old (by omega)).mp hl))
    (fun b ρ b0 ρ0 => (b < Γ.length ∧ b0 = b ∧ ρ0 = ρ) ∨ (b = Γ.length ∧ b0 = Γ.length ∧ R ρ ρ0)) (fun q b ρ hq => ?_)
    (fun q b ρ b' ρ' b0 ρ0 _ _ _ h1 h2 => ?_) (fun p a π q b ρ r hp hm hq hr => ?_)
  · have h1 := hold_cnt { s with mem := m', next := nx } w c
    have h2 : sumN (s.n + 1) _ = if s.mem c then 1 else 0 := h.cnt c
    rw [hold_cnt] at h2
    have h3 := hc c
    show sumN (s.n + 1) _ = if m' c then 1 else 0
    simp only at h1
    omega
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨hb, rfl⟩
    · have := h.here ((get_old h1).trans h2) hi
      have h3 : ¬ _ = s.n := Nat.ne_of_lt (hn ▸ h1)
      simpa [h3] using this
    · rw [hold_vals, ite_eq_left (hb.trans hn.symm)]; exact wt_not_moved hw
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨hb, rfl⟩
    · have := h.typed ((get_old h1).trans h2)
      have h3 : ¬ _ = s.n := Nat.ne_of_lt (hn ▸ h1)
      simp only [hold_vals, h3, ite_false] at this hm ⊢
      exact this hm
    · rw [hold_vals, ite_eq_left (hb.trans hn.symm)]; exact hw
  · rcases lookup_append hx with ⟨h1, h2⟩ | ⟨hb, rfl⟩
    · have := h.gone ((get_old h1).trans h2) hi
      have h3 : ¬ _ = s.n := Nat.ne_of_lt (hn ▸ h1)
      simpa [h3] using this
    · rw [hng] at hi; cases hi
  · rcases look hq with ⟨h1, h2⟩ | ⟨rfl, h1⟩
    · exact ⟨b, ρ, .inl ⟨h1, rfl, rfl⟩, h2, tgt h2, fun _ _ _ hd => (dep_old h1).mpr ((dep_old h1).mp hd)⟩
    · obtain ⟨r0, h2, h3, h4⟩ := orig ρ q h1
      exact ⟨_, r0, .inr ⟨rfl, rfl, h2⟩, was h3, tgt (was h3), fun _ _ _ hd => dep_last.mpr (h4 _ _ _ (dep_last.mp hd))⟩
  · rcases h1 with ⟨h1, rfl, rfl⟩ | ⟨rfl, rfl, h1⟩ <;> rcases h2 with ⟨h2, h3, h4⟩ | ⟨rfl, h3, h2⟩
    · exact ⟨h3, h4⟩
    · omega
    · omega
    · exact ⟨rfl, inj h1 h2⟩
  · obtain ⟨b0, ρ0, hq0⟩ : ∃ b0 ρ0, Live (Γ ++ [i]) (s.hold v) q b0 ρ0 := by
      rcases look hq with ⟨_, h1⟩ | ⟨_, h1⟩
      · exact ⟨_, _, h1⟩
      · obtain ⟨r0, _, h3, _⟩ := orig ρ q h1; exact ⟨_, _, was h3⟩
    rcases look hp with ⟨_, h1⟩ | ⟨_, h1⟩
    · exact h1
    · obtain ⟨r0, _, h3, _⟩ := orig π p h1
      exact absurd (h.made (was h3) hm hq0 hr).1 (by omega)

/-- A held struct becomes a new variable with its first part, and a held value with its second part. -/
theorem Inv.split {k : Nat} {Γ : Env} {i ja jb : Info} {s : St} {a b : Val} (h : Inv k (Γ ++ [i]) (s.hold (.pr a b)))
    (hk : k ≤ Γ.length) (hi : i.good = true) (hwa : a.wt false ja.ty) (hwb : b.wt false jb.ty)
    (hna : ja.gone = false) (hnb : jb.gone = false)
    (henv : EnvOk 0 ((Γ ++ [ja]) ++ [jb]))
    (ha : ∀ r q, a.get r = some (.ptr q) → ∀ thr x P, Ent i.tgt thr x P (.fst :: r) q.to.noRef q.mutable →
      Ent ja.tgt thr x P r q.to.noRef q.mutable)
    (hb : ∀ r q, b.get r = some (.ptr q) → ∀ thr x P, Ent i.tgt thr x P (.snd :: r) q.to.noRef q.mutable →
      Ent jb.tgt thr x P r q.to.noRef q.mutable) :
    Inv k ((Γ ++ [ja]) ++ [jb]) ((s.declare a).hold b) := by
  have hn : s.n = Γ.length := by simpa using h.len
  have hn1 : (s.declare a).n = (Γ ++ [ja]).length := by simp [St.declare, hn]
  have get1 : ((Γ ++ [ja]) ++ [jb])[Γ.length]? = some ja := (get_old (by simp)).trans get_last
  have get2 : ((Γ ++ [ja]) ++ [jb])[Γ.length + 1]? = some jb := by simp
  have v0 : ∀ {x}, x < Γ.length → ((s.declare a).hold b).vals x = s.vals x := fun {x} hx => by
    simp [St.declare, show x ≠ s.n by omega, show x ≠ s.n + 1 by omega]
  have v1 : ((s.declare a).hold b).vals Γ.length = a := by simp [St.declare, hn]
  have v2 : ((s.declare a).hold b).vals (Γ.length + 1) = b := by simp [St.declare, hn]
  have v3 : ∀ {x}, x < Γ.length → (s.hold (.pr a b)).vals x = s.vals x := fun {x} hx => by
    simp [show x ≠ s.n by omega]
  have look : ∀ {q x ρ}, Live ((Γ ++ [ja]) ++ [jb]) ((s.declare a).hold b) q x ρ →
      (x < Γ.length ∧ Live (Γ ++ [i]) (s.hold (.pr a b)) q x ρ) ∨ (x = Γ.length ∧ a.get ρ = some (.ptr q)) ∨
        (x = Γ.length + 1 ∧ b.get ρ = some (.ptr q)) := by
    rintro q x ρ ⟨h1, h2⟩
    have h3 := goodAt_lt h1
    simp only [List.length_append, List.length_singleton] at h3
    by_cases hx : x < Γ.length
    · rw [v0 hx] at h2
      rw [goodAt_old (by simp; omega), goodAt_old hx] at h1
      exact .inl ⟨hx, (goodAt_old hx).trans h1, by rw [v3 hx]; exact h2⟩
    · by_cases hx' : x = Γ.length
      · subst hx'; rw [v1] at h2; exact .inr (.inl ⟨rfl, h2⟩)
      · obtain rfl : x = Γ.length + 1 := by omega
        rw [v2] at h2; exact .inr (.inr ⟨rfl, h2⟩)
  have was : ∀ {q r0}, (Val.pr a b).get r0 = some (.ptr q) → Live (Γ ++ [i]) (s.hold (.pr a b)) q Γ.length r0 := fun h1 =>
    (live_hold hn).mpr (.inr ⟨rfl, hi, h1⟩)
  have wasa : ∀ {q r}, a.get r = some (.ptr q) → Live (Γ ++ [i]) (s.hold (.pr a b)) q Γ.length (.fst :: r) := fun h1 => was h1
  have wasb : ∀ {q r}, b.get r = some (.ptr q) → Live (Γ ++ [i]) (s.hold (.pr a b)) q Γ.length (.snd :: r) := fun h1 => was h1
  have tgt : ∀ {q b0 ρ0}, Live (Γ ++ [i]) (s.hold (.pr a b)) q b0 ρ0 → Target ((s.declare a).hold b) q :=
    fun {q _ _} hq0 => by
      have h1 := Nat.lt_of_lt_of_le (h.lt hq0) hk
      refine (h.target hq0).to ((v0 h1).trans (v3 h1).symm) ?_
      simp [St.declare, show q.root ≠ s.n by omega]
  refine h.move henv (by simp [St.declare, hn]) (fun c => ?_) (fun c hc => h.fresh c (Nat.le_of_succ_le hc)) (Nat.le_succ _)
    (fun {x _} hx hi => ?_) (fun {x _} hx hm => ?_) (fun {x _} hx hi => ?_) (fun _ h _ => h)
    (fun a P m h0 _ _ hl => (lent_old (by simp; omega)).mpr ((lent_old (by omega)).mpr ((lent_old (by omega)).mp hl)))
    (fun x ρ b0 ρ0 => (x < Γ.length ∧ b0 = x ∧ ρ0 = ρ) ∨ (x = Γ.length ∧ b0 = Γ.length ∧ ρ0 = .fst :: ρ) ∨
      (x = Γ.length + 1 ∧ b0 = Γ.length ∧ ρ0 = .snd :: ρ)) (fun q x ρ hq => ?_)
    (fun q x ρ x' ρ' b0 ρ0 _ _ _ h1 h2 => ?_) (fun p x π q y ρ r hp hm hq hr => ?_)
  · have h1 := hold_cnt (s.declare a) b c
    have h2 : sumN (s.n + 1) _ = sumN s.n _ + a.cnt c := hold_cnt s a c
    have h4 : sumN (s.n + 1) _ = if s.mem c then 1 else 0 := h.cnt c
    rw [hold_cnt] at h4
    simp only [Val.cnt] at h4
    change sumN (s.n + 1 + 1) _ = sumN (s.n + 1) (fun x => ((s.hold a).vals x).cnt c) + _ at h1
    show sumN (s.n + 1 + 1) _ = if s.mem c then 1 else 0
    omega
  · by_cases hx' : x < Γ.length
    · rw [get_old (by simp; omega), get_old hx'] at hx
      have := h.here ((get_old hx').trans hx) hi
      rw [v3 hx'] at this; rw [v0 hx']; exact this
    · have h3 := lookup_lt hx
      simp only [List.length_append, List.length_singleton] at h3
      by_cases hx'' : x = Γ.length
      · subst hx''; rw [v1]; exact wt_not_moved hwa
      · obtain rfl : x = Γ.length + 1 := by omega
        rw [v2]; exact wt_not_moved hwb
  · by_cases hx' : x < Γ.length
    · rw [get_old (by simp; omega), get_old hx'] at hx
      have := h.typed ((get_old hx').trans hx)
      rw [v3 hx'] at this; rw [v0 hx'] at hm ⊢; exact this hm
    · have h3 := lookup_lt hx
      simp only [List.length_append, List.length_singleton] at h3
      by_cases hx'' : x = Γ.length
      · subst hx''; rw [get1] at hx; cases hx; rw [v1]; exact hwa
      · obtain rfl : x = Γ.length + 1 := by omega
        rw [get2] at hx; cases hx; rw [v2]; exact hwb
  · by_cases hx' : x < Γ.length
    · rw [get_old (by simp; omega), get_old hx'] at hx
      have := h.gone ((get_old hx').trans hx) hi
      rw [v3 hx'] at this; rw [v0 hx']; exact this
    · have h3 := lookup_lt hx
      simp only [List.length_append, List.length_singleton] at h3
      by_cases hx'' : x = Γ.length
      · subst hx''; rw [get1] at hx; cases hx; rw [hna] at hi; cases hi
      · obtain rfl : x = Γ.length + 1 := by omega
        rw [get2] at hx; cases hx; rw [hnb] at hi; cases hi
  · rcases look hq with ⟨h1, h2⟩ | ⟨rfl, h1⟩ | ⟨rfl, h1⟩
    · exact ⟨x, ρ, .inl ⟨h1, rfl, rfl⟩, h2, tgt h2, fun _ _ _ hd =>
        (dep_old (by simp; omega)).mpr ((dep_old h1).mpr ((dep_old h1).mp hd))⟩
    · exact ⟨_, _, .inr (.inl ⟨rfl, rfl, rfl⟩), wasa h1, tgt (wasa h1), fun _ _ _ hd =>
        (dep_of get1).mpr (ha _ _ h1 _ _ _ (dep_last.mp hd))⟩
    · exact ⟨_, _, .inr (.inr ⟨rfl, rfl, rfl⟩), wasb h1, tgt (wasb h1), fun _ _ _ hd =>
        (dep_of get2).mpr (hb _ _ h1 _ _ _ (dep_last.mp hd))⟩
  · rcases h1 with ⟨h1, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ <;>
      rcases h2 with ⟨h2, h3, h4⟩ | ⟨rfl, h3, h4⟩ | ⟨rfl, h3, h4⟩ <;>
      first | exact ⟨h3, h4⟩ | omega | (cases h4; done) | (cases h4; exact ⟨rfl, rfl⟩)
  · obtain ⟨b0, ρ0, hq0⟩ : ∃ b0 ρ0, Live (Γ ++ [i]) (s.hold (.pr a b)) q b0 ρ0 := by
      rcases look hq with ⟨_, h1⟩ | ⟨_, h1⟩ | ⟨_, h1⟩
      · exact ⟨_, _, h1⟩
      · exact ⟨_, _, wasa h1⟩
      · exact ⟨_, _, wasb h1⟩
    rcases look hp with ⟨_, h1⟩ | ⟨_, h1⟩ | ⟨_, h1⟩
    · exact h1
    · exact absurd (h.made (wasa h1) hm hq0 hr).1 (by omega)
    · exact absurd (h.made (wasb h1) hm hq0 hr).1 (by omega)

end Kraken
