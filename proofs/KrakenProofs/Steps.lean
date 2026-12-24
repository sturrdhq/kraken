import KrakenProofs.Invariant
/-!
# Each basic step keeps the invariant

Every statement is built from a few steps: take a variable's value, put a value into a variable,
write through a place, and end a scope. This file proves each one once.
-/

namespace Kraken

@[simp] theorem setVal_vals (s : St) (x y : Nat) (v : Val) :
    (s.setVal x v).vals y = if y = x then v else s.vals y := rfl
@[simp] theorem setVal_n (s : St) (x : Nat) (v : Val) : (s.setVal x v).n = s.n := rfl
@[simp] theorem setVal_slot (s : St) (x : Nat) (v : Val) : (s.setVal x v).slot = s.slot := rfl
@[simp] theorem setVal_mem (s : St) (x : Nat) (v : Val) : (s.setVal x v).mem = s.mem := rfl
@[simp] theorem setVal_next (s : St) (x : Nat) (v : Val) : (s.setVal x v).next = s.next := rfl

/-- A pointer only depends on the variable it points into. -/
theorem PtrOk.transfer {s s' : St} {b : List Spot} {p : Ptr} (h : PtrOk s b p) (hn : s.n ≤ s'.n)
    (hv : s'.vals p.root = s.vals p.root) (hs : s'.slot p.root = s.slot p.root) :
    PtrOk s' b p :=
  ⟨h.mem, Nat.lt_of_lt_of_le h.lt hn, by rw [hv, hs]; exact h.target⟩

theorem ValOk.transfer {s s' : St} {i : Info} {v : Val} (h : ValOk s i v) (hn : s.n ≤ s'.n)
    (hv : ∀ e, e ∈ i.tgt → e.x < s.n → s'.vals e.x = s.vals e.x ∧ s'.slot e.x = s.slot e.x) :
    ValOk s' i v where
  wt := h.wt
  ptrs p hp := by
    have := h.ptrs p hp
    obtain ⟨e, h1, h2, _⟩ := this.mem
    have h3 := h2 ▸ hv e h1 (h2 ▸ this.lt)
    exact this.transfer hn h3.1 h3.2

theorem lookup_lt {Γ : Env} {x : Nat} {i : Info} (h : Γ[x]? = some i) : x < Γ.length :=
  (List.getElem?_eq_some_iff.mp h).1

/-! ## Taking a value out of a variable -/

theorem set_get {Γ : Env} {y x : Nat} {i0 i : Info} (h : (Γ.set y i0)[x]? = some i) :
    (x = y ∧ i = i0) ∨ (x ≠ y ∧ Γ[x]? = some i) := by
  rw [List.getElem?_set] at h
  split at h
  · split at h <;> cases h; exact .inl ⟨Eq.symm (by assumption), rfl⟩
  · exact .inr ⟨Ne.symm (by assumption), h⟩

theorem set_ty {Γ : Env} {y : Nat} {iy i' : Info} (hy : Γ[y]? = some iy) (ht : iy.ty = i'.ty)
    (x : Nat) (j : Info) (hx : (Γ.set y i')[x]? = some j) : ∃ i : Info, Γ[x]? = some i ∧ i.ty = j.ty := by
  rcases set_get hx with ⟨rfl, rfl⟩ | ⟨_, hx⟩
  · exact ⟨iy, hy, ht⟩
  · exact ⟨j, hx, rfl⟩

theorem set_taken_le {Γ : Env} {y : Nat} {iy : Info} (hy : Γ[y]? = some iy) (hg : iy.good = true) :
    EnvLe Γ (Γ.set y iy.taken) := by
  refine ⟨by simp, set_ty hy rfl, fun x i j hi hx hj => ?_⟩
  rcases set_get hx with ⟨rfl, rfl⟩ | ⟨_, hx⟩
  · rw [hy] at hi; cases hi; exact ⟨hg, (fun h => by cases h), Keeps.refl⟩
  · rw [hi] at hx; cases hx; exact ⟨hj, id, Keeps.refl⟩

theorem Inv.take {Γ : Env} {s : St} {e e' : Val} (h : Inv Γ s e) {y : Nat} {iy : Info}
    (hy : Γ[y]? = some iy) (hok : iy.ok = true)
    (hkill : ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true → ∀ e, e ∈ ib.tgt → e.x ≠ y)
    (henv : EnvOk (Γ.set y iy.taken)) (he : ∀ c, e'.cnt c = e.cnt c + (s.vals y).cnt c) :
    s.take y = some (s.vals y, s.setVal y .moved) ∧ Inv (Γ.set y iy.taken) (s.setVal y .moved) e' := by
  have hlt : y < s.n := h.len ▸ lookup_lt hy
  have hv := h.val hy hok
  constructor
  · unfold St.take
    rw [ite_eq_left hlt]
    have := h.here y iy hy hok
    split
    · contradiction
    · rfl
  · refine ⟨by simpa using h.len, henv, fun c => ?_, h.fresh, ?_, ?_, ?_⟩
    · have h1 := sumN_update (fun x => (s.vals x).cnt c) 0 hlt
      have h2 := h.cnt c
      have h3 := he c
      have h4 : sumN s.n (fun x => ((s.setVal y .moved).vals x).cnt c)
          = sumN s.n (fun x => if x = y then 0 else (s.vals x).cnt c) :=
        sumN_congr fun x _ => by simp only [setVal_vals]; split <;> simp [Val.cnt]
      show sumN s.n (fun x => ((s.setVal y .moved).vals x).cnt c) + e'.cnt c
        = if s.mem c then 1 else 0
      rw [h4]; omega
    · intro x i hx hi hm
      rcases set_get hx with ⟨rfl, _⟩ | ⟨hne, hx⟩
      · simp at hm
      · simp only [setVal_vals, hne, ite_false] at hm ⊢
        refine (h.live x i hx hi hm).transfer (Nat.le_refl _) fun z hz _ => ?_
        simp [hkill x i hx hi z hz]
    · intro x i hx hi
      rcases set_get hx with ⟨_, rfl⟩ | ⟨hne, hx⟩
      · cases hi
      · simp only [setVal_vals, hne, ite_false]; exact h.here x i hx hi
    · intro a b ia ib ha hb hia hib hab p q hp hpm hq hr
      rcases set_get ha with ⟨rfl, rfl⟩ | ⟨ha', ha⟩
      · cases hia
      rcases set_get hb with ⟨rfl, _⟩ | ⟨hb', hb⟩
      · simp only [setVal_vals, ite_true] at hq; exact hq.elim
      simp only [setVal_vals, ha', hb', ite_false] at hp hq
      exact h.excl a b ia ib ha hb hia hib hab p q hp hpm hq hr

theorem Inv.held_take {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {y : Nat} {iy : Info}
    (hy : Γ[y]? = some iy) (hok : iy.ok = true)
    (hkill : ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true → ∀ e, e ∈ ib.tgt → e.x ≠ y)
    (hbor : BorOk (Γ.set y iy.taken) iy.tgt) :
    Held (Γ.set y iy.taken) (s.setVal y .moved) iy (s.vals y) := by
  have hg := good_of_ok hok
  refine ⟨h.env.ty hy hg, hbor, ?_, ?_, ?_⟩
  · refine (h.val hy hok).transfer (Nat.le_refl _) fun z hz _ => ?_
    simp [hkill y iy hy hg z hz]
  · intro b ib hb hib p q hp hpm hq hr
    rcases set_get hb with ⟨rfl, _⟩ | ⟨hne, hb⟩
    · simp only [setVal_vals, ite_true] at hq; exact hq.elim
    simp only [setVal_vals, hne, ite_false] at hq
    rcases h.excl y b iy ib hy hb hok hib (Ne.symm hne) p q hp hpm hq hr with h' | h' | h'
    · obtain ⟨e, h1, h2, _⟩ := h'; exact absurd h2 (hkill b ib hb hib e h1)
    · exact .inl h'
    · exact .inr h'
  · intro a ia ha hia p q hp hpm hq hr
    rcases set_get ha with ⟨rfl, rfl⟩ | ⟨hne, ha⟩
    · cases hia
    simp only [setVal_vals, hne, ite_false] at hp
    rcases h.excl a y ia iy ha hy hia hg hne p q hp hpm hq hr with h' | h' | h'
    · exact .inl h'
    · exact .inr h'
    · obtain ⟨e, h1, h2, _⟩ := h'.2; exact absurd h2 (hkill a ia ha (good_of_ok hia) e h1)

/-- A held value isn't affected when another variable it doesn't point into is taken. -/
theorem Held.take {Γ : Env} {s : St} {i j : Info} {e e' : Val} (h : Held Γ s i e) (hinv : Inv Γ s e')
    {z : Nat} {iz : Info} (hz : Γ[z]? = some iz) (hg : iz.good = true) (hty : j.ty = i.ty)
    (hk : Keeps (Γ.set z iz.taken) i.tgt j.tgt) (hzi : ∀ e, e ∈ j.tgt → e.x ≠ z)
    (hbor : BorOk (Γ.set z iz.taken) j.tgt) : Held (Γ.set z iz.taken) (s.setVal z .moved) j e := by
  have h' := h.weaken hinv (set_taken_le hz hg) hty hk hbor
  refine ⟨h'.ty, h'.bor, ?_, ?_, ?_⟩
  · refine h'.val.transfer (Nat.le_refl _) fun y hy _ => ?_
    simp [hzi y hy]
  · intro b ib hb hib p q hp hpm hq hr
    refine h'.muts b ib hb hib p q hp hpm ?_ hr
    simp only [setVal_vals] at hq; split at hq
    · exact hq.elim
    · exact hq
  · intro a ia ha hia p q hp hpm hq hr
    refine h'.any a ia ha hia p q ?_ hpm hq hr
    simp only [setVal_vals] at hp; split at hp
    · exact hp.elim
    · exact hp

/-! ## Putting a value into a variable -/

/-- The old value is freed. That always works, even if the checker calls the variable unusable. -/
theorem Inv.put {Γ : Env} {s : St} {e : Val} {i : Info} (h : Inv Γ s e) (hh : Held Γ s i e)
    {x : Nat} (hx : x < s.n) (hi : i.ok = true)
    (hkill : ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true → b ≠ x → ∀ e, e ∈ ib.tgt → e.x ≠ x)
    (hxi : ∀ e, e ∈ i.tgt → e.x ≠ x)
    (henv : EnvOk (Γ.set x i)) :
    ∃ m, (s.vals x).free s.mem = some m ∧
      Inv (Γ.set x i) { s.setVal x e with mem := m } .moved := by
  have hlen : x < Γ.length := h.len ▸ hx
  obtain ⟨m, h1, h2, h4⟩ := free_exact (s.vals x) s.mem
    (fun c => sumN s.n (fun y => if y = x then 0 else (s.vals y).cnt c) + e.cnt c)
    (fun c => by
      have h1 := sumN_update (fun y => (s.vals y).cnt c) 0 hx
      have := h.cnt c
      omega)
  refine ⟨m, h1, ?_⟩
  have look : ∀ {z : Nat} {j : Info}, (Γ.set x i)[z]? = some j → (z = x ∧ j = i) ∨ (z ≠ x ∧ Γ[z]? = some j) :=
    fun h => set_get h
  have keep : ∀ (j : Info) (v : Val), ValOk s j v → (∀ e, e ∈ j.tgt → e.x ≠ x) →
      ValOk { s.setVal x e with mem := m } j v := fun j v hv hnx => by
    refine hv.transfer (Nat.le_refl _) fun y hy _ => ?_
    simp [hnx y hy]
  refine ⟨by simpa using h.len, henv, fun c => ?_, fun c hc => h4 c (h.fresh c hc), ?_, ?_, ?_⟩
  · have h5 := sumN_update (fun y => (s.vals y).cnt c) 0 hx
    have h6 := sumN_update (fun y => (s.vals y).cnt c) (e.cnt c) hx
    have h7 := h2 c
    have h8 : sumN s.n (fun y => (if y = x then e else s.vals y).cnt c)
        = sumN s.n (fun y => if y = x then e.cnt c else (s.vals y).cnt c) :=
      sumN_congr fun y _ => by split <;> rfl
    simp only [setVal_vals, setVal_n, Val.cnt]
    rw [h8]; omega
  · intro z j hz hj hm
    rcases look hz with ⟨rfl, rfl⟩ | ⟨hne, hz⟩
    · simp only [setVal_vals, ite_true]; exact keep _ _ hh.val hxi
    · simp only [setVal_vals, hne, ite_false] at hm ⊢
      exact keep _ _ (h.live z j hz hj hm) (hkill z j hz hj hne)
  · intro z j hz hj
    rcases look hz with ⟨rfl, rfl⟩ | ⟨hne, hz⟩
    · simp only [setVal_vals, ite_true]; exact wt_not_moved hh.val.wt
    · simp only [setVal_vals, hne, ite_false]; exact h.here z j hz hj
  · intro a b ia ib ha hb hia hib hab p q hp hpm hq hr
    rcases look ha with ⟨rfl, rfl⟩ | ⟨hna, ha'⟩ <;> rcases look hb with ⟨rfl, rfl⟩ | ⟨hnb, hb'⟩
    · exact absurd rfl hab
    · simp only [setVal_vals, ite_true, hnb, ite_false] at hp hq
      exact .inr (hh.muts b ib hb' hib p q hp hpm hq hr)
    · simp only [setVal_vals, ite_true, hna, ite_false] at hp hq
      exact (hh.any a ia ha' hia p q hp hpm hq hr).imp id .inl
    · simp only [setVal_vals, hna, hnb, ite_false] at hp hq
      exact h.excl a b ia ib ha' hb' hia hib hab p q hp hpm hq hr

/-! ## Declaring a variable -/

theorem lookup_append {Γ : Env} {d j : Info} {x : Nat} (h : (Γ ++ [d])[x]? = some j) :
    (x < Γ.length ∧ Γ[x]? = some j) ∨ (x = Γ.length ∧ j = d) := by
  rw [List.getElem?_append] at h
  split at h
  · exact .inl ⟨by assumption, h⟩
  · have hx := lookup_lt h
    simp only [List.length_singleton] at hx
    have : x = Γ.length := by omega
    subst this; simp at h; exact .inr ⟨rfl, h.symm⟩

theorem BorOk.append {Γ : Env} {b : List Spot} (h : BorOk Γ b) (d : Info) : BorOk (Γ ++ [d]) b :=
  fun e he => by
    obtain ⟨iy, h1, h2⟩ := h e he
    exact ⟨iy, by rw [List.getElem?_append_left (lookup_lt h1)]; exact h1, h2⟩

theorem declare_old {s : St} {y : Nat} (hy : y < s.n) :
    (s.declare .moved).vals y = s.vals y ∧ (s.declare .moved).slot y = s.slot y := by
  simp [St.declare, Nat.ne_of_lt hy]

theorem ValOk.declare {s : St} {j : Info} {v : Val} (h : ValOk s j v) :
    ValOk (s.declare .moved) j v :=
  h.transfer (Nat.le_succ _) fun _ _ hy => declare_old hy

theorem lookup_append_good {Γ : Env} {d j : Info} {x : Nat} (hd : d.good = false)
    (hx : (Γ ++ [d])[x]? = some j) (hj : j.good = true) : Γ[x]? = some j := by
  rcases lookup_append hx with ⟨_, h⟩ | ⟨_, rfl⟩
  · exact h
  · rw [hd] at hj; cases hj

/-- Add a variable with nothing in it. -/
theorem Inv.declareEmpty {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {d : Info}
    (hd : d.good = false) : Inv (Γ ++ [d]) (s.declare .moved) e := by
  have hlen := h.len
  have hvals : ∀ y, y < s.n → _ := fun y hy => declare_old (s := s) hy
  have old : ∀ {x : Nat} {j : Info}, (Γ ++ [d])[x]? = some j → j.good = true → Γ[x]? = some j :=
    lookup_append_good hd
  refine ⟨by simp [St.declare, hlen], ⟨?_, ?_, ?_⟩, fun c => ?_, fun c hc => h.fresh c ?_,
    ?_, ?_, ?_⟩
  · exact fun hx hj => h.env.ty (old hx hj) hj
  · exact fun hx hj => (h.env.bor (old hx hj) hj).append _
  · exact fun hx hj => h.env.self (old hx hj) hj
  · simp only [St.declare, sumN, ite_true, Val.cnt]
    rw [sumN_congr (g := fun x => (s.vals x).cnt c) fun x hx => by simp [Nat.ne_of_lt hx]]
    exact h.cnt c
  · simp only [St.declare] at hc; omega
  · intro x j hx hj hm
    have hx := old hx hj
    rw [(hvals x (hlen ▸ lookup_lt hx)).1] at hm ⊢
    exact (h.live x j hx hj hm).declare
  · intro x j hx hj
    have hx := old hx (good_of_ok hj)
    rw [(hvals x (hlen ▸ lookup_lt hx)).1]
    exact h.here x j hx hj
  · intro a b ia ib ha hb hia hib hab p q hp hpm hq hr
    have ha := old ha (good_of_ok hia)
    have hb := old hb hib
    rw [(hvals a (hlen ▸ lookup_lt ha)).1] at hp
    rw [(hvals b (hlen ▸ lookup_lt hb)).1] at hq
    exact h.excl a b ia ib ha hb hia hib hab p q hp hpm hq hr

theorem Inv.declare {Γ : Env} {s : St} {e : Val} {i : Info} (h : Inv Γ s e) (hh : Held Γ s i e)
    (hi : i.ok = true) (henv : EnvOk (Γ ++ [i])) : Inv (Γ ++ [i]) (s.declare e) .moved := by
  -- First declare an empty variable, then put the value in it.
  have hlen := h.len
  have hvals : ∀ y, y < s.n → _ := fun y hy => declare_old (s := s) hy
  have old : ∀ {x : Nat} {j : Info}, (Γ ++ [i.dead])[x]? = some j → j.good = true → Γ[x]? = some j :=
    lookup_append_good rfl
  have h0 := h.declareEmpty (d := i.dead) rfl
  have hh0 : Held (Γ ++ [i.dead]) (s.declare .moved) i e := by
    refine ⟨hh.ty, hh.bor.append _, hh.val.declare, ?_, ?_⟩
    · intro b ib hb hib p q hp hpm hq hr
      have hb := old hb hib
      rw [(hvals b (hlen ▸ lookup_lt hb)).1] at hq
      exact hh.muts b ib hb hib p q hp hpm hq hr
    · intro a ia ha hia p q hp hpm hq hr
      have ha := old ha (good_of_ok hia)
      rw [(hvals a (hlen ▸ lookup_lt ha)).1] at hp
      exact hh.any a ia ha hia p q hp hpm hq hr
  have hset : (Γ ++ [i.dead]).set s.n i = Γ ++ [i] := by rw [hlen]; simp
  have fresh_n : ∀ {b : List Spot}, BorOk Γ b → ∀ e, e ∈ b → e.x ≠ s.n := fun hb e hm he => by
    obtain ⟨iy, h1, _⟩ := hb e hm
    have := lookup_lt h1; omega
  obtain ⟨m, h1, h2⟩ := h0.put hh0 (x := s.n) (by simp [St.declare]) hi
    (fun b ib hb hib _ => fresh_n (h.env.bor (old hb hib) hib)) (fresh_n hh.bor)
    (by rw [hset]; exact henv)
  simp only [St.declare, ite_true, Val.free, Option.some.injEq] at h1
  subst h1
  rw [hset] at h2
  have : ({ (s.declare .moved).setVal s.n e with mem := s.mem } : St) = s.declare e := by
    simp only [St.declare, St.setVal]
    congr 1
    funext y
    split <;> simp_all
  rw [← this]; exact h2

/-! ## Writing through a place -/

theorem set_ptr {v w : Val} {c : Nat} {P : List Step} {r : Val × Nat} (hat : v.at c P = some r)
    {q : Ptr} (h : v.set P w = .ptr q) : w = .ptr q := by
  cases P with
  | nil => simpa only [Val.set] using h
  | cons s P => cases v <;> cases s <;> simp [Val.at, Val.set] at hat h

theorem Ty.varOk.plain_of {t T : Ty} {v u : Val} {c c' : Nat} {P : List Step} (ht : t.varOk = true)
    (hv : v.wt false t) (hat : v.at c P = some (u, c')) (hu : u.wt false T) (hT : T.plain = true) :
    t.plain = true := by
  rcases varOk_plain ht with h | ⟨r, rfl⟩
  · exact h
  · cases v <;> simp only [Val.wt] at hv
    cases P with
    | nil =>
      simp only [Val.at, Option.some.injEq, Prod.mk.injEq] at hat
      obtain ⟨rfl, _⟩ := hat
      cases T <;> simp only [Val.wt] at hu
      simp_all [Ty.plain]
    | cons s P => cases s <;> simp [Val.at] at hat

/-- Change the value at a place from `u` to `w`. The place is field `fl` of `hd`, which is either the
changed variable itself, or a `&mut` pointer to it. No usable pointer leads into that field. The
pointers in `w` may be new here, and point at `tg`. -/
theorem Inv.write {Γ : Env} {s : St} {e : Val} (h : Inv Γ s e) {hd : Nat} {ih : Info}
    (hhd : Γ[hd]? = some ih) (hhok : ih.ok = true) {fl : Fields}
    (hkill : ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true →
      ∀ e, e ∈ ib.tgt → e.x = hd → Apart e.f.path fl.path)
    {x : Nat} {ix : Info} {P : List Step} {u : Val} {c0 : Nat} {T : Ty}
    (hx : Γ[x]? = some ix) (hxok : ix.good = true)
    (hloc : (x = hd ∧ P = fl.path) ∨
      ∃ p, s.vals hd = .ptr p ∧ p.mutable = true ∧ p.root = x ∧ P = p.path ++ fl.path)
    (hat : (s.vals x).at (s.slot x) P = some (u, c0)) (hu : u.wt false T) (hT : T.plain = true)
    {w e' : Val} {m' : Mem} {nx : Nat} (hw : w.wt false T) {tg : List Spot}
    (htx : ∀ e, e ∈ tg → e.x ≠ x) (htb : BorOk Γ tg)
    (hwp : ∀ q, w.hasP q → u.hasP q ∨ (PtrOk s tg q ∧ ∀ (a : Nat) (ia : Info), Γ[a]? = some ia → ia.ok = true →
      ∀ p, (s.vals a).hasP p → p.mutable = true → p.root = q.root →
        Made tg a p q ∨ Apart p.path q.path))
    (hc : ∀ c, w.cnt c + e'.cnt c + (if s.mem c then 1 else 0)
      = u.cnt c + e.cnt c + (if m' c then 1 else 0))
    (hf : ∀ c, nx ≤ c → m' c = false) :
    Inv (Γ.set x { ix with tgt := ix.tgt ++ tg })
      { s.setVal x ((s.vals x).set P w) with mem := m', next := nx } e' := by
  have hlt : x < s.n := h.len ▸ lookup_lt hx
  have hxv := h.live x ix hx hxok (at_ne_moved hat (wt_not_moved hu))
  have hplain := Ty.varOk.plain_of (h.env.ty hx hxok) hxv.wt hat hu hT
  have hwt' : ((s.vals x).set P w).wt false ix.ty := wt_set hxv.wt hat hu hw
  have hgood : ∀ {b : List Spot}, BorOk Γ b → BorOk (Γ.set x { ix with tgt := ix.tgt ++ tg }) b := by
    intro b hb e he
    obtain ⟨j, h1, h2⟩ := hb e he
    rw [List.getElem?_set]
    split
    · rename_i hxe
      subst hxe
      rw [hx] at h1; cases h1
      rw [ite_eq_left (lookup_lt hx)]; exact ⟨_, rfl, h2⟩
    · exact ⟨j, h1, h2⟩
  -- Pointers into variables other than `x` are unaffected.
  have away : ∀ (b : List Spot) (q : Ptr), PtrOk s b q → q.root ≠ x →
      PtrOk { s.setVal x ((s.vals x).set P w) with mem := m', next := nx } b q :=
    fun b q hq hne => hq.transfer (Nat.le_refl _) (by simp [hne]) rfl
  -- A pointer to a place at or above the changed one still works.
  have above : ∀ (b : List Spot) (q : Ptr), PtrOk s b q → q.root = x → q.path <+: P →
      PtrOk { s.setVal x ((s.vals x).set P w) with mem := m', next := nx } b q := by
    rintro b q ⟨h1, h2, v, h3, h4⟩ rfl ⟨r, rfl⟩
    refine ⟨h1, h2, v.set r w, ?_, ?_⟩
    · simp only [setVal_vals, setVal_slot, ite_true]; exact at_set_below _ _ _ _ _ _ _ h3
    · rw [at_append, h3] at hat
      exact wt_set h4 hat hu hw
  have beside : ∀ (b : List Spot) (q : Ptr), PtrOk s b q → q.root = x → Apart P q.path →
      PtrOk { s.setVal x ((s.vals x).set P w) with mem := m', next := nx } b q := by
    rintro b q ⟨h1, h2, v, h3, h4⟩ rfl hap
    exact ⟨h1, h2, v, by simp only [setVal_vals, setVal_slot, ite_true]
                         rw [at_set_apart _ _ _ _ _ hap]; exact h3, h4⟩
  have self := h.env.self hx hxok
  refine ⟨by simpa using h.len, ⟨fun hz hj => ?_, fun hz hj => ?_, fun hz hj => ?_⟩, fun c => ?_, hf,
    ?_, ?_, ?_⟩
  · rcases set_get hz with ⟨rfl, rfl⟩ | ⟨_, hz⟩
    · exact h.env.ty (i := ix) hx hxok
    · exact h.env.ty hz hj
  · rcases set_get hz with ⟨rfl, rfl⟩ | ⟨_, hz⟩
    · refine hgood fun e he => ?_
      rcases List.mem_append.mp he with he | he
      · exact h.env.bor hx hxok e he
      · exact htb e he
    · exact hgood (h.env.bor hz hj)
  · rcases set_get hz with ⟨rfl, rfl⟩ | ⟨_, hz⟩
    · intro e he
      rcases List.mem_append.mp he with he | he
      · exact self e he
      · exact htx e he
    · exact h.env.self hz hj
  · have h1 := h.cnt c
    have h2 := hc c
    have h3 := cnt_set (s.vals x) w u c _ _ P hat
    have h4 := sumN_update (fun y => (s.vals y).cnt c) (((s.vals x).set P w).cnt c) hlt
    have h5 : sumN s.n (fun y => (if y = x then (s.vals x).set P w else s.vals y).cnt c)
        = sumN s.n (fun y => if y = x then ((s.vals x).set P w).cnt c else (s.vals y).cnt c) :=
      sumN_congr fun y _ => by split <;> rfl
    simp only [setVal_vals, setVal_n]
    rw [h5]; omega
  · intro z j hz hj hzm
    rcases set_get hz with ⟨rfl, rfl⟩ | ⟨hzx, hz⟩
    · simp only [setVal_vals, ite_true]
      refine ⟨hwt', fun q hq => ?_⟩
      have hq' : PtrOk s (ix.tgt ++ tg) q := by
        have old : ∀ q, (s.vals z).hasP q → PtrOk s (ix.tgt ++ tg) q := fun q h' =>
          (hxv.ptrs q h').mono (.of_sub fun _ h => List.mem_append_left _ h)
        rcases hasP_set hq with h' | h'
        · exact old q h'
        · rcases hwp q h' with h' | h'
          · exact old q (hasP_at hat h')
          · exact h'.1.mono (.of_sub fun _ h => List.mem_append_right _ h)
      refine away _ _ hq' fun he => ?_
      obtain ⟨e, h1, h2, _⟩ := hq'.mem
      rcases List.mem_append.mp h1 with h1 | h1
      · exact self e h1 (h2.trans he)
      · exact htx e h1 (h2.trans he)
    · simp only [setVal_vals, hzx, ite_false] at hzm ⊢
      have hzv := h.live z j hz hj hzm
      refine ⟨hzv.wt, fun q hq => ?_⟩
      have hq' := hzv.ptrs q hq
      by_cases hqx : q.root = x
      · rcases hloc with ⟨rfl, rfl⟩ | ⟨p, hp, hpm, hpr, rfl⟩
        · obtain ⟨e, h1, h2, h3, _⟩ := hq'.mem
          have := hkill z j hz hj e h1 (h2.trans hqx)
          exact beside _ _ hq' hqx (this.left (by simpa using h3.pre)).symm
        · by_cases hzh : z = hd
          · subst hzh
            rw [hp] at hq; simp only [Val.hasP] at hq; subst hq
            exact above _ _ hq' hqx (List.prefix_append _ _)
          · rcases h.excl hd z ih j hhd hz hhok hj (Ne.symm hzh) p q (by rw [hp]; rfl) hpm hq
              (hpr.trans hqx.symm) with ⟨e, h1, h2, h3⟩ | h' | ⟨_, e, h1, h2, h3⟩
            · exact beside _ _ hq' hqx (((hkill z j hz hj e h1 h2).under p.path).left h3.pre).symm
            · exact beside _ _ hq' hqx (h'.append _)
            · exact above _ _ hq' hqx (((List.prefix_append _ _).trans h3.pre).trans (List.prefix_append _ _))
      · exact away _ _ hq' hqx
  · intro z j hz hj
    rcases set_get hz with ⟨rfl, rfl⟩ | ⟨hzx, hz⟩
    · simp only [setVal_vals, ite_true]; exact wt_not_moved hwt'
    · simp only [setVal_vals, hzx, ite_false]; exact h.here z j hz hj
  · intro a b ia ib ha hb hia hib hab p q hp hpm hq hr
    simp only [setVal_vals] at hp hq
    rcases set_get ha with ⟨rfl, rfl⟩ | ⟨hax, ha'⟩
    · simp only [ite_true] at hp
      have := plain_shared hwt' hplain hp; simp_all
    simp only [hax, ite_false] at hp
    rcases set_get hb with ⟨rfl, rfl⟩ | ⟨hbx, hb'⟩
    · simp only [ite_true] at hq
      have hold : (s.vals b).hasP q → _ := fun h' =>
        (h.excl a b ia ix ha' hx hia hxok hab p q hp hpm h' hr).imp
          (fun h : Made ix.tgt a p q => h.mono (b' := ix.tgt ++ tg) (.of_sub fun _ h => List.mem_append_left _ h)) id
      rcases hasP_set hq with h' | h'
      · exact hold h'
      · rcases hwp q h' with h' | h'
        · exact hold (hasP_at hat h')
        · exact (h'.2 a ia ha' hia p hp hpm hr).imp
            (fun h => h.mono (.of_sub fun _ h => List.mem_append_right _ h)) .inl
    · simp only [hbx, ite_false] at hq
      exact h.excl a b ia ib ha' hb' hia hib hab p q hp hpm hq hr

/-! ## Ending a scope -/

theorem Inv.dropVar {Γ : Env} {i : Info} {s : St} {n : Nat} (h : Inv (Γ ++ [i]) s .moved)
    (hn : s.n = n + 1)
    (hkill : ∀ (b : Nat) (ib : Info), Γ[b]? = some ib → ib.good = true →
      ∀ e, e ∈ ib.tgt → e.x ≠ n) (henv : EnvOk Γ) :
    ∃ m, (s.vals n).free s.mem = some m ∧ Inv Γ { s with n := n, mem := m } .moved := by
  have hlen : n = Γ.length := by have := h.len; simp at this; omega
  have up : ∀ {x : Nat} {j : Info}, Γ[x]? = some j → (Γ ++ [i])[x]? = some j := fun hx => by
    rw [List.getElem?_append_left (lookup_lt hx)]; exact hx
  obtain ⟨m, h1, h2, h4⟩ := free_exact (s.vals n) s.mem
    (fun c => sumN n (fun y => (s.vals y).cnt c)) (fun c => by
      have := h.cnt c
      rw [hn] at this; simp only [sumN, Val.cnt] at this; omega)
  refine ⟨m, h1, hlen, henv, fun c => by simpa [Val.cnt] using h2 c, fun c hc => h4 c (h.fresh c hc),
    fun x j hx hj hm => ?_, fun x j hx hj => h.here x j (up hx) hj,
    fun a b ia ib ha hb => h.excl a b ia ib (up ha) (up hb)⟩
  have hv := h.live x j (up hx) hj hm
  refine ⟨hv.wt, fun p hp => ?_⟩
  have := hv.ptrs p hp
  obtain ⟨e, h5, h6, _⟩ := this.mem
  have hne : p.root ≠ n := fun h' => hkill x j hx hj e h5 (h6.trans h')
  have hlt := this.lt
  exact ⟨this.mem, by simp only; omega, this.target⟩

end Kraken
