import KrakenProofs.Expr
/-!
# Moving a field out of a struct

`let name = user.name` leaves `user` without its name, and `user.name = x` can give it a new one. In the small language this
is `swap` with a value of another type: `checkPut` puts a number in the field, and the type of the variable says so. So the
whole struct can't be used until the field has a value of its own type again, and nothing is freed twice.
-/

namespace Kraken

variable [Defs]

theorem walk_fields {s : St} {m : Bool} {f : List Step} (hf : fieldPath f = true) (l : Loc) :
    s.walk m f l [] = some ({ l with path := l.path ++ f }, []) := by
  induction f generalizing l with
  | nil => simp [St.walk]
  | cons a f ih =>
    simp only [fieldPath, List.all_cons, Bool.and_eq_true] at hf
    have h1 := ih hf.2 { l with path := l.path ++ [a] }
    cases a <;> simp at hf <;> simpa [St.walk, Trail.on, fieldPath] using h1

/-- A value has the new type after a field got a value of another type. -/
theorem wt_put {v u w : Val} {t u' : Ty} {f : List Step} (hf : fieldPath f = true) (h : v.wt false t) (hg : v.get f = some u)
    (hw : w.wt false u') : (v.set f w).wt false (t.put f u') := by
  induction f generalizing v t with
  | nil => cases v <;> cases t <;> simpa [Val.set, Ty.put] using hw
  | cons a f ih =>
    simp only [fieldPath, List.all_cons, Bool.and_eq_true] at hf
    have hf' : fieldPath f = true := hf.2
    replace hf := hf.1
    cases a <;> simp at hf <;> cases v <;> simp only [Val.get, reduceCtorEq] at hg <;> cases t <;>
      simp only [Val.wt] at h <;> simp only [Val.set, Ty.put, Val.wt]
    · exact ⟨ih hf' h.1 hg, h.2⟩
    · exact ⟨h.1, ih hf' h.2 hg⟩

theorem fieldPath_bare {f : List Step} (hf : fieldPath f = true) : bare f = f := by
  refine List.filter_eq_self.mpr fun a ha => ?_
  have := List.all_eq_true.mp hf a ha
  cases a <;> simp_all

/-- A path that starts like the one to a field leads into the field. -/
theorem field_prefix {v u w : Val} {f ρ : List Step} (hf : fieldPath f = true) (hu : v.get f = some u) (hw : v.get ρ = some w)
    (h : f <+: bare ρ) : f <+: ρ := by
  induction f generalizing v ρ with
  | nil => exact List.nil_prefix
  | cons a f ih =>
    simp only [fieldPath, List.all_cons, Bool.and_eq_true] at hf
    have hf' : fieldPath f = true := hf.2
    replace hf := hf.1
    cases ρ with
    | nil => simp at h
    | cons b ρ =>
      cases a <;> simp at hf <;> cases v <;> simp only [Val.get, reduceCtorEq] at hu <;> cases b <;>
        simp only [Val.get, reduceCtorEq] at hw <;> simp [List.cons_prefix_cons] at h ⊢ <;> exact ih hf' hu hw h

/-- What is known about a pointer that isn't in the field doesn't come from the entries for the field. -/
theorem ent_rest {C : Ctx} {l : List Spot} {thr : Bool} {x : Nat} {f P ρ : List Step} {nr m : Bool} (hf : ¬ f <+: bare ρ)
    (h : Ent (C.spots l) thr x P ρ nr m) : Ent (C.spots (l.filter fun a => !f.isPrefixOf a.src)) thr x P ρ nr m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8⟩ := h
  obtain ⟨a, h9, h10⟩ := spots_mem.mp h1
  have hs : e.src = a.src := by rcases h10 with ⟨_, y, _, rfl⟩ | ⟨v, _, rfl⟩ <;> rfl
  refine ⟨e, spots_mem.mpr ⟨a, List.mem_filter.mpr ⟨h9, ?_⟩, h10⟩, h2, h3, h4, h5, h6, h8⟩
  simp only [Bool.not_eq_true', ← Bool.not_eq_true, List.isPrefixOf_iff_prefix]
  exact fun h => hf (h.trans (hs ▸ h6))

theorem checkPut_ok {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {pl : Place} {y : Nat} (h : Inv s.n (C.conc A) s)
    (hc : checkPut C.G A (pl.shift C.m) (C.m + y) = some B) :
    (C.Fix B ∧ EnvOk 0 (C.conc B)) ∧ s.take (C.b + y) = some (s.vals (C.b + y), s.setVal (C.b + y) .moved) ∧ ∃ l F u,
      (s.setVal (C.b + y) .moved).loadAt true (pl.shift C.b) = some ⟨l, F, u⟩ ∧
      Inv (s.n + 1) (C.conc B) (((s.setVal (C.b + y) .moved).write l (s.vals (C.b + y))).declare u) := by
  simp only [checkPut, Option.bind_eq_bind, Option.bind_eq_some_iff] at hc
  obtain ⟨A1, h1, ⟨A3, t, T⟩, h3, L, hL, ⟨A4, i⟩, h4, A5, h5, j, hj, h6⟩ := hc
  dsimp only at hL h4 h5 hj h6
  obtain ⟨hf, h7⟩ := Option.ite_none_right_eq_some.mp h6
  obtain ⟨A6, h7, h8⟩ := Option.bind_eq_some_iff.mp h7
  obtain ⟨rfl, hok⟩ := grab_some h4
  obtain ⟨rfl, _, f4⟩ := norm_fix h5
  obtain ⟨rfl, e6, f6⟩ := norm_fix h7
  simp only [Place.shift] at hf hj h8 f6 e6
  obtain ⟨_, _, A1', i0, _, l1, _, _, _, rfl, t1, inv1⟩ := takeVar_ok hC h h1
  have hlen : A5.length = A.length := by
    have h7 := usePlace_len h3
    have h9 := l1.len
    simp only [List.length_append, List.length_set, List.length_singleton] at h7
    omega
  have hsn : s.n = (C.conc A5).length := by rw [h.len, conc_len, conc_len, hlen]
  have hx : C.b + pl.x < s.n := by have := lookup_lt hj; rw [hsn, conc_len]; omega
  have hold : ∀ {x : Nat}, x < s.n → ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals x =
      (s.setVal (C.b + y) .moved).vals x := fun {x} hx => ite_eq_right (Nat.ne_of_lt hx)
  obtain ⟨g1, g2, g3, inv, l, F, u, hl, hat, hu, hr⟩ := usePlace_ok (s0 := s.setVal (C.b + y) .moved) hC inv1 (.refl _)
    (fun l hl => by
      unfold St.load
      rw [hold hl]
      simp only [hold_n, setVal_n, hold_mem, hold_slot, hl, Nat.lt_succ_of_lt hl, true_and]) rfl hx h3
  -- The place is right in the variable, so no pointer was followed on the way.
  obtain ⟨rfl, rfl⟩ : l = ⟨C.b + pl.x, pl.f, s.slot (C.b + pl.x)⟩ ∧ F = [] := by
    have h9 := hl
    simp only [St.loadAt, Place.shift, walk_fields hf, Option.bind_some, List.nil_append, Option.map_eq_some_iff,
      Found.mk.injEq] at h9
    obtain ⟨_, _, h10, h11, _⟩ := h9
    exact ⟨h10.symm, h11.symm⟩
  have hcA : C.conc (A5 ++ [i]) = C.conc A5 ++ [C.info i] := conc_append (Ctx.Fix.len f4) _
  have hwas := fun r q (hq : u.get r = some (.ptr q)) => (hr.stored hC g1 inv hL hat hu hq).2
  rw [hcA] at inv hr hwas
  have hlast : (C.conc A5 ++ [C.info i])[(C.conc A5).length]? = some (C.info i) := get_last
  have hvl : ((s.setVal (C.b + y) .moved).hold (s.vals (C.b + y))).vals (C.conc A5).length = s.vals (C.b + y) := by
    rw [← hsn]; exact ite_eq_left rfl
  have hwt := inv.wt hlast (good_of_ok hok) (inv.here hlast hok)
  rw [hvl] at hwt
  replace hat := (hold (x := C.b + pl.x) hx) ▸ hat
  obtain ⟨b1, _, b3, b4⟩ := give_ok hC f6 h8
  refine ⟨b1, t1, _, _, _, hl, ?_⟩
  rw [b4]
  have hjc : (C.conc A5)[C.b + pl.x]? = some (C.info j) := by rw [conc_new, hj]; rfl
  have hget := conc_set (C := C) A5 pl.x { j with
    ty := j.ty.put pl.f i.ty, tgt := (j.tgt.filter fun a : Spot => !pl.f.isPrefixOf a.src) ++ under pl.f i.tgt } ▸
      (List.getElem?_set_self (lookup_lt hjc) : ((C.conc A5).set (C.b + pl.x) _)[C.b + pl.x]? = some _)
  refine (inv.swapTo (Nat.le_of_eq hsn) (good_of_ok hok) b3 (by simp [conc_len]) (fun {b k} hb => ?_) hr.room
    (fun {b ρ i' k w} hi hb hn hw => ?_) hat hu
    (wt_not_moved hwt) (fun {b k} hb hm => ?_) (fun {q b ρ} hq h1 => ?_) rfl (fun r q hq thr x P hd => ?_)
    fun r q hq => hwas r q hq).declare (Nat.le_refl _) b3
  · rcases (Decidable.em (b = C.b + pl.x)).symm with hne | rfl
    · rw [conc_set, List.getElem?_set, ite_eq_right (Ne.symm hne)] at hb
      exact ⟨k, hb, rfl, rfl, rfl, rfl⟩
    · rw [hget] at hb; cases hb
      exact ⟨C.info j, hjc, rfl, rfl, rfl, rfl⟩
  · intro thr x P nr m he
    rcases (Decidable.em (b = C.b + pl.x)).symm with hne | rfl
    · rw [conc_set, List.getElem?_set, ite_eq_right (Ne.symm hne)] at hb
      cases hi.symm.trans hb; exact he
    · rw [hget] at hb; cases hb
      cases hi.symm.trans hjc
      exact (ent_rest (fun h => hn ⟨rfl, field_prefix hf (at_get hat) hw h⟩) he).mono
        (conc_cov (.of_sub fun _ h => List.mem_append_left _ h))
  · rcases (Decidable.em (b = C.b + pl.x)).symm with hne | rfl
    · rw [conc_set, List.getElem?_set, ite_eq_right (Ne.symm hne)] at hb
      have hvo : ((s.setVal (C.b + y) .moved).write ⟨C.b + pl.x, pl.f, s.slot (C.b + pl.x)⟩ (s.vals (C.b + y))).vals b =
          (s.setVal (C.b + y) .moved).vals b := by simp [St.write, hne]
      have hb' := lookup_lt hb
      rw [hvo, ← hold (hsn ▸ hb')] at hm ⊢
      exact inv.typed ((get_old hb').trans hb) hm
    · rw [hget] at hb; cases hb
      have hvx : ((s.setVal (C.b + y) .moved).write ⟨C.b + pl.x, pl.f, s.slot (C.b + pl.x)⟩ (s.vals (C.b + y))).vals (C.b + pl.x) =
          ((s.setVal (C.b + y) .moved).vals (C.b + pl.x)).set pl.f (s.vals (C.b + y)) := by simp [St.write]
      rw [hvx]
      refine wt_put hf ?_ (at_get hat) hwt
      have h9 := inv.typed ((get_old (lookup_lt hjc)).trans hjc)
      rw [hold hx] at h9
      exact h9 (get_ne_moved (at_get hat) (wt_not_moved hu))
  · obtain ⟨w, h9, h10⟩ := h1
    refine ⟨w, ?_, h10⟩
    by_cases hr' : q.root = C.b + pl.x
    · have ha : Apart q.path pl.f := Classical.byContradiction fun ha => by
        obtain ⟨_, _, h11, _⟩ := hr.above hq (.inl rfl) hr' (by simpa using ha)
        cases h11
      simp only [St.write, setVal_vals, setVal_slot, hr', ite_true] at h9 ⊢
      rw [at_set_apart _ _ _ _ _ ha.symm]; exact h9
    · simpa [St.write, hr'] using h9
  · refine (dep_of hget).mpr ((ent_under (fieldPath_bare hf) (dep_last.mp hd)).mono (conc_cov (.of_sub fun _ h =>
      List.mem_append_right _ h)))

end Kraken
