import KrakenProofs.Frames
/-!
# Using a place

If the checker accepts a place like `w.r.a`, following it in memory works, and `Reach` holds at the end:
the checker knows everything that the place depends on, and no usable pointer gets in the way.
-/

namespace Kraken

variable [Defs]

/-! ## One step of a path -/

theorem apart_shorter {P Q R : List Step} (h : ¬ Apart Q (P ++ R)) : ¬ Apart Q P := by
  rcases not_apart h with h | h
  · exact not_apart_of h (List.prefix_append _ _)
  · exact not_apart_of (List.prefix_refl _) ((List.prefix_append _ _).trans h)

theorem mem_on {F : Trail} {w r : List Step} {i : Nat} (h : (i, r) ∈ F.on w) : ∃ r0, r = r0 ++ w ∧ (i, r0) ∈ F := by
  obtain ⟨e, h1, h2⟩ := List.mem_map.mp h
  simp only [Prod.mk.injEq] at h2
  obtain ⟨rfl, rfl⟩ := h2
  exact ⟨e.2, rfl, h1⟩

theorem on_mem {F : Trail} {r : List Step} {i : Nat} (h : (i, r) ∈ F) (w : List Step) : (i, r ++ w) ∈ F.on w :=
  List.mem_map.mpr ⟨_, h, rfl⟩

theorem Reach.mono {k : Nat} {Γ : Env} {s : St} {m : Bool} {rest : List Step} {l : Loc} {F : Trail} {T T' : List Spot}
    {t : Ty} (h : Reach k Γ s m rest l F T t) (hT : Cov T T') : Reach k Γ s m rest l F T' t :=
  { h with
    dep := h.dep.mono hT
    made := fun h1 h2 h3 => let ⟨a, c⟩ := h.made h1 h2 h3; ⟨a, c.imp (·.mono hT) id⟩ }

/-- Follow fields, or go to something in a buffer or an enum. -/
theorem Reach.on {k : Nat} {Γ : Env} {s : St} {m : Bool} {w rest rest0 : List Step} {l : Loc} {F : Trail}
    {T T' : List Spot} {t t' : Ty} {u' : Val} {c' : Nat} (h : Reach k Γ s m rest0 l F T t)
    (hat : (s.vals l.root).at (s.slot l.root) (l.path ++ w) = some (u', c'))
    (hu : u'.wt false t') (hw : .lock ∉ w)
    (hrest : ∀ Q, ¬ Apart Q ((l.path ++ w) ++ rest) → ¬ Apart Q (l.path ++ rest0))
    (hT : ∀ thr x Q, Ent T thr x Q [] t.noRef m → Ent T' thr x (Q ++ w) [] t'.noRef m) :
    Reach k Γ s m rest ⟨l.root, l.path ++ w, c'⟩ (F.on w) T' t' where
  good := h.good
  lt := h.lt
  val := ⟨u', hat, hu⟩
  dep := hT _ _ _ h.dep
  ids e he := by obtain ⟨r, _, h1⟩ := mem_on (i := e.1) (r := e.2) he; exact h.ids (e.1, r) h1
  above hv hk hr ha := by
    obtain ⟨h1, r, h2, h3⟩ := h.above hv hk hr (hrest _ ha)
    exact ⟨h1, r ++ w, on_mem h2 w, by rw [h3, List.append_assoc]⟩
  loose hh hm hv hk hr := Classical.byContradiction fun ha => hrest _ ha (h.loose hh hm hv hk hr)
  made hh hm hr := by
    obtain ⟨r, rfl, h1⟩ := mem_on hr
    obtain ⟨h2, h4⟩ := h.made hh hm h1
    refine ⟨h2, h4.imp (fun h4 => ?_) fun h4 => h4.mono ?_ id⟩
    · have := hT _ _ _ h4; rwa [List.append_assoc] at this
    · rw [← List.cons_append, ← List.append_assoc]; exact List.prefix_append _ _
  loop hh hm hr := by
    obtain ⟨r, _, h1⟩ := mem_on hr
    exact fun h2 => h.loop hh hm h1 ⟨h2.1, (List.prefix_append _ _).trans h2.2⟩
  over hh hm hr hp h1 h2 h3 := by
    obtain ⟨r, rfl, h4⟩ := mem_on hr
    obtain ⟨h5, r', h6, h7⟩ := h.over hh hm h4 hp h1 h2 h3
    exact ⟨h5, r' ++ w, on_mem h6 w, by rw [← List.append_assoc, h7, List.append_assoc, List.cons_append]⟩
  outside h1 := (List.mem_append.mp h1).elim h.outside hw
  shut hh hm hr := by obtain ⟨r, _, h1⟩ := mem_on hr; exact h.shut hh hm h1

theorem ent_sub {T : List Spot} {thr : Bool} {x : Nat} {Q : List Step} {nr nr' m : Bool} (w : List Step)
    (hw : Clean w) (h : Ent T thr x Q [] nr m) (hn : nr = true → nr' = true) :
    Ent (T.map (·.sub w)) thr x (Q ++ w) [] nr' m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8, h9⟩ := h
  refine ⟨_, List.mem_map.mpr ⟨e, h1, rfl⟩, h2, h3, h4.sub w, ?_, h6, hn ∘ h8, h9⟩
  unfold Spot.sub
  split
  · exact h5
  · exact clean_append.mpr ⟨h5, hw⟩

/-- Something inside a list, a box or an enum at this place. -/
theorem ent_inside {T : List Spot} {thr : Bool} {x : Nat} {Q : List Step} {nr nr' m : Bool} (w : List Step)
    (f : Spot → Spot) (f1 : ∀ e, (f e).x = e.x) (f2 : ∀ e, (f e).f = e.f) (f3 : ∀ e, (f e).thru = e.thru)
    (f4 : ∀ e, (f e).src = e.src) (f5 : ∀ e, (f e).deep = true) (f6 : ∀ e, (f e).flat = true → e.flat = true ∨ nr' = true)
    (f7 : ∀ e, (m = true → e.mutable = true) → m = true → (f e).mutable = true) (h : Ent T thr x Q [] nr m)
    (hn : nr = true → nr' = true) : Ent (T.map f) thr x (Q ++ w) [] nr' m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8, h9⟩ := h
  refine ⟨_, List.mem_map.mpr ⟨e, h1, rfl⟩, (f3 e).trans h2, (f1 e).trans h3, ?_, f2 e ▸ h5, f4 e ▸ h6,
    fun h => (f6 e h).elim (hn ∘ h8) id, f7 e h9⟩
  unfold Spot.Fits
  rw [ite_eq_left (f5 e), f2]
  exact h4.pre.trans (List.prefix_append _ _)

theorem ent_go {T T' : List Spot} {thr : Bool} {x : Nat} {Q : List Step} {nr m : Bool}
    (h : Ent T thr x Q [] false m) (hT : ∀ e, e ∈ T → e.go ∈ T') : Ent T' true x (Q ++ [.go]) [] nr m := by
  obtain ⟨e, h1, h2, h3, h4, h5, h6, h8, h9⟩ := h
  refine ⟨_, hT e h1, rfl, h3, h4.sub [.go], ?_, h6, fun h => absurd (h8 h) (by simp), h9⟩
  unfold Spot.go Spot.sub
  split
  · exact h5
  · exact clean_append.mpr ⟨h5, clean_cons.mpr ⟨rfl, Clean.nil⟩⟩

/-- A path in a variable never goes through a pointer. -/
theorem noGo_prefix {σ r P : List Step} (hP : .go ∉ P) (h : ¬ Apart (σ ++ .go :: r) P) : P <+: σ := by
  rcases not_apart h with h | h
  · exact absurd (h.subset (by simp)) hP
  · rcases List.prefix_or_prefix_of_prefix h (List.prefix_append σ _) with h1 | ⟨x, rfl⟩
    · exact h1
    · rw [List.prefix_append_right_inj] at h
      cases x with
      | nil => simp
      | cons a x => rw [List.cons_prefix_cons] at h; exact absurd (by simp [h.1]) hP

/-- Follow the pointer that is at this place. -/
theorem Reach.go {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {m mu : Bool} {rest : List Step} {l : Loc} {F : Trail}
    {T T' : List Spot} {t : Ty} (hr : Reach k Γ s m (.go :: rest) l F T (.ref mu t)) (hm : m = true → mu = true)
    (hT : mu = true → ∀ e, e ∈ T → e.go ∈ T')
    (hL : ∀ p : Ptr, Live Γ s p l.root l.path → p.mutable = mu → p.ty = t → ∀ thr x P,
      Dep Γ p l.root l.path thr x P → Ent T' thr x P [] t.open.noRef m) :
    ∃ p, s.load l = some (.ptr p) ∧ p.mutable = mu ∧
      Reach k Γ s m rest ⟨p.root, p.path, p.stamp⟩ (p.pass F) T' t.open := by
  obtain ⟨u, hu1, hu2⟩ := hr.val
  have hld := load_ok h (goodAt_lt hr.good) hu1 hu2
  cases u <;> simp only [Val.wt] at hu2
  rename_i p
  obtain ⟨hpm, rfl⟩ := hu2
  have hl : Live Γ s p l.root l.path := ⟨hr.good, at_get hu1⟩
  have hlm : m = true → p.mutable = true := fun h => hpm.trans (hm h)
  have htg := h.target hl
  have hgo : .go ∉ p.path := by obtain ⟨_, h1, _⟩ := htg; exact get_noGo (at_get h1)
  have cases_pass : ∀ {i r}, (i, r) ∈ p.pass F → (p.mutable = true ∧ i = p.id ∧ r = []) ∨
      (p.mutable = true ∧ ∃ r0, r = r0 ++ [.go] ∧ (i, r0) ∈ F) ∨ (i, r) ∈ p.via := by
    intro i r hi
    unfold Ptr.pass at hi
    rcases List.mem_append.mp hi with hi | hi
    · split at hi
      · rename_i hp
        rcases List.mem_cons.mp hi with hi | hi
        · cases hi; exact .inl ⟨hp, rfl, rfl⟩
        · obtain ⟨r0, h1, h2⟩ := mem_on hi; exact .inr (.inl ⟨hp, r0, h1, h2⟩)
      · cases hi
    · exact .inr (.inr hi)
  have pass_via : ∀ {e}, e ∈ p.via → e ∈ p.pass F := fun he => List.mem_append_right _ he
  have pass_on : ∀ {i r}, p.mutable = true → (i, r) ∈ F → (i, r ++ [.go]) ∈ p.pass F := fun hp he => by
    unfold Ptr.pass; rw [ite_eq_left hp]
    exact List.mem_append_left _ (List.mem_cons_of_mem _ (on_mem he _))
  refine ⟨p, hld, hpm, (h.dep hl).1, h.lt hl, htg, hL p hl hpm rfl _ _ _ (h.dep hl).2, fun e he => ?_,
    fun {v b ρ} hv hk h1 ha => ?_, fun {h1 σ v b ρ r} hh hm1 hv hk h2 => ?_, fun {h1 c σ r} hh hm1 h2 => ?_,
    fun {h1 c σ r} hh hm1 h2 h3 => ?_,
    fun {h1 c σ r q d τ} hh hm1 h2 hq h3 h4 h5 => ?_, h.outside hl, fun {h1 c σ r} hh hm1 h2 => ?_⟩
  · rcases cases_pass (i := e.1) (r := e.2) he with ⟨_, h1, _⟩ | ⟨_, r0, _, h2⟩ | h1
    · rw [h1]; exact (h.ids hl).1
    · exact hr.ids (e.1, r0) h2
    · exact (h.ids hl).2 _ h1
  · -- above
    by_cases hs : b = l.root ∧ ρ = l.path
    · obtain ⟨rfl, rfl⟩ := hs
      obtain rfl := hv.same hl
      have hmu : v.mutable = true := hk.elim hlm id
      exact ⟨hmu, [], by unfold Ptr.pass; simp [hmu], by simp⟩
    · have ha' := apart_shorter ha
      cases hpm' : p.mutable with
      | true =>
        rcases h.sep hl hv hpm' (fun h => hs ⟨h.1.symm, h.2.symm⟩) h1.symm (fun h => ha' h.symm) with ⟨r, h2, h3⟩ | ⟨h2, r, h3, h4⟩
        · have h5 := hr.loose hl hpm' hv hk h2
          rw [Apart.under, Apart.cons] at h5
          rw [h3] at ha
          exact absurd ((Apart.under _).mpr (h5 rfl)) ha
        · exact ⟨h2, r, pass_via h3, h4⟩
      | false =>
        have hvm : v.mutable = true := hk.resolve_left fun h => by rw [hlm h] at hpm'; cases hpm'
        rcases h.sep hv hl hvm hs h1 ha' with ⟨r, h3, h4⟩ | ⟨h2, _⟩
        · exact ⟨hvm, r, pass_via h3, h4⟩
        · rw [h2] at hpm'; cases hpm'
  · -- loose
    refine Classical.byContradiction fun ha => ?_
    have hpre : p.path <+: σ := noGo_prefix hgo (apart_shorter ha)
    by_cases hs : l.root = b ∧ l.path = ρ
    · obtain ⟨rfl, rfl⟩ := hs
      obtain rfl := hv.same hl
      exact h.loop hh hm1 hl h2 ⟨rfl, hpre⟩
    · obtain ⟨h3, r', h4, h5⟩ := h.over hh hm1 hv h2 hl hs rfl hpre (hk.imp hlm id)
      have h6 := hr.loose hl h3 hv hk h4
      rw [Apart.under, Apart.cons] at h6
      refine ha ?_
      show Apart (σ ++ .go :: r) (p.path ++ rest)
      rw [← h5, Apart.under]; exact h6 rfl
  · -- made
    rcases cases_pass h2 with ⟨h3, h4, rfl⟩ | ⟨h3, r0, rfl, h4⟩ | h3
    · obtain ⟨rfl, rfl⟩ := h.uniq hh hl hm1 h3 h4
      obtain rfl := hh.same hl
      exact ⟨hr.lt, .inl (ent_go hr.dep (hT (hpm.symm.trans h3)))⟩
    · obtain ⟨h5, h7⟩ := hr.made hh hm1 h4
      refine ⟨h5, h7.imp (fun h7 => ?_) fun h7 => h7.mono ?_ id⟩
      · have := ent_go (nr := p.ty.open.noRef) h7 (hT (hpm.symm.trans h3)); rwa [List.append_assoc] at this
      · rw [← List.cons_append, ← List.append_assoc]; exact List.prefix_append _ _
    · obtain ⟨h5, h7⟩ := h.made hh hm1 hl h3
      exact ⟨h5, h7.imp (hL p hl hpm rfl _ _ _) fun h7 => h7.mono (List.prefix_refl _) hlm⟩
  · -- loop
    rcases cases_pass h2 with ⟨h4, h5, rfl⟩ | ⟨h4, r0, rfl, h5⟩ | h4
    · -- No variable has a pointer into itself.
      obtain ⟨rfl, rfl⟩ := h.uniq hh hl hm1 h4 h5
      exact h.self hl h3.1
    · -- `p` points around `h1`, so it was on the way too. But the place where `p` is doesn't have `p` on the way to it.
      obtain ⟨_, r', h6, _⟩ := hr.over hh hm1 h5 hl h3.1 h3.2 (.inl h4)
      exact hr.loop hl h4 h6 ⟨rfl, List.prefix_refl _⟩
    · exact h.loop hh hm1 hl h4 h3
  · -- over
    rcases cases_pass h2 with ⟨h6, h7, rfl⟩ | ⟨h6, r0, rfl, h7⟩ | h6
    · obtain ⟨rfl, rfl⟩ := h.uniq hh hl hm1 h6 h7
      obtain ⟨h8, r', h9, h10⟩ := hr.above hq h5.symm h3 (not_apart_of (h4.trans (List.prefix_append _ _)) (List.prefix_refl _))
      exact ⟨h8, r' ++ [.go], pass_on h6 h9, by rw [← List.append_assoc, ← h10]⟩
    · obtain ⟨h8, r', h9, h10⟩ := hr.over hh hm1 h7 hq h3 h4 h5
      exact ⟨h8, r' ++ [.go], pass_on h6 h9, by rw [← List.append_assoc, h10, List.append_assoc, List.cons_append]⟩
    · by_cases hs : d = l.root ∧ τ = l.path
      · obtain ⟨rfl, rfl⟩ := hs
        obtain rfl := hq.same hl
        exact absurd ⟨h3, h4⟩ (h.loop hh hm1 hl h6)
      · obtain ⟨h7, r', h8, h9⟩ := h.over hh hm1 hl h6 hq hs h3 h4 (h5.imp id hlm)
        exact ⟨h7, r', pass_via h8, h9⟩
  · -- shut
    rcases cases_pass h2 with ⟨h3, h4, rfl⟩ | ⟨_, r0, rfl, h4⟩ | h3
    · obtain ⟨rfl, rfl⟩ := h.uniq hh hl hm1 h3 h4
      exact hr.outside
    · exact hr.shut hh hm1 h4
    · exact h.shut hh hm1 hl h3

/-! ## The whole path -/

/-- Following a path that the checker accepted. `s0` is the state that really runs. It doesn't have the
values that are held. -/
theorem walk_ok {C : Ctx} (hC : C.Ok) {A : Env} (hA : C.Fix A) {k : Nat} {s s0 : St} (h : Inv k (C.conc A) s)
    (hs : ∀ l : Loc, l.root < k → s0.load l = s.load l) {m : Bool} (f : List Step) :
    ∀ {l : Loc} {F : Trail} {T T' : List Spot} {t t' : Ty}, Reach k (C.conc A) s m f l F (C.spots T) t →
      follow A m f t T = some (t', T') →
      ∃ l' F', s0.walk m f l F = some (l', F') ∧ Reach k (C.conc A) s m [] l' F' (C.spots T') t' := by
  induction f with
  | nil =>
    intro l F T T' t t' hr hf
    simp only [follow, Option.some.injEq, Prod.mk.injEq] at hf
    obtain ⟨rfl, rfl⟩ := hf
    exact ⟨l, F, rfl, hr⟩
  | cons a f ih =>
    intro l F T T' t t' hr hf
    obtain ⟨u, hu1, hu2⟩ := hr.val
    -- What is stored at the place, if it is a pointer.
    have inside : ∀ {mu : Bool} {t0 : Ty} {L T1 : List Spot}, t = .ref mu t0 → content A (.ref mu t0) T true = some L →
        (∀ e, e ∈ L → (mu = true → e.mutable = true) → e ∈ T1) → (m = true → mu = true) → ∀ p : Ptr, Live (C.conc A) s p l.root l.path → p.mutable = mu →
        p.ty = t0 → ∀ thr x P, Dep (C.conc A) p l.root l.path thr x P → Ent (C.spots T1) thr x P [] t0.open.noRef m := by
      rintro mu t0 L T1 rfl hL hsub hm p hp h1 rfl thr x P ⟨j, h2, h3⟩
      obtain ⟨e, h4, h5, h6, h7, _, _, h8, _⟩ := hr.dep
      have hfl : e.flat = false := by cases h : e.flat with
        | false => rfl
        | true => have := h8 h; cases this
      have hjt := h.wt h2 (goodAt_get hp.1 h2) hp.ne_moved
      obtain ⟨e', g1, g2⟩ := conc_content hC hA hL h4 h5 hfl (h6 ▸ h2) (ρ := []) (π := l.path) rfl
        (by unfold Spot.In; unfold Spot.Fits at h7; simpa using h7)
        (refAt_ptr hjt hp.2) (fun hm' => by simp [hm']) (h1 ▸ h3)
        (fun _ _ s u k1 k2 k3 => by rw [← h1]; exact leaf_ptr hjt hp.2 k1 k2 k3)
      obtain ⟨g3, g4, g5, g6, g7, g9, g10⟩ := g2
      refine ⟨e', ?_, g3, g4, g5, g6, g7, g9, g10 ∘ hm⟩
      obtain ⟨a, a1, a2⟩ := spots_mem.mp g1
      refine spots_mem.mpr ⟨a, hsub a a1 fun hm' => ?_, a2⟩
      rcases a2 with ⟨_, _, _, rfl⟩ | ⟨_, _, rfl⟩ <;> exact g10 hm'
    have field : ∀ {t1 : Ty} {u1 : Val}, (a = .fst ∨ a = .snd) → t.at false [a] = some (t1, false) →
        u.at l.stamp [a] = some (u1, l.stamp) → u1.wt false t1 → follow A m f t1 (T.map (·.sub [a])) = some (t', T') →
        s0.walk m (a :: f) l F = s0.walk m f { l with path := l.path ++ [a] } (F.on [a]) →
        ∃ l' F', s0.walk m (a :: f) l F = some (l', F') ∧ Reach k (C.conc A) s m [] l' F' (C.spots T') t' := by
      intro t1 u1 ha h1 h2 h3 h4 h5
      rw [h5]
      refine ih (hr.on (rest := f) (w := [a]) (c' := l.stamp) (u' := u1) ?_ h3 (by rcases ha with rfl | rfl <;> simp) (fun Q hQ => ?_) fun thr x Q hQ => ?_) h4
      · rw [at_append, hu1]; exact h2
      · rw [List.append_assoc] at hQ; exact hQ
      · rw [spots_sub]
        exact ent_sub [a] (by rcases ha with rfl | rfl <;> exact clean_cons.mpr ⟨rfl, Clean.nil⟩) hQ (at_noRef h1)
    cases a with
    | fst =>
      cases t <;> simp only [follow, reduceCtorEq] at hf
      cases u <;> simp only [Val.wt] at hu2
      exact field (.inl rfl) rfl (by simp [Val.at]) hu2.1 hf rfl
    | snd =>
      cases t <;> simp only [follow, reduceCtorEq] at hf
      cases u <;> simp only [Val.wt] at hu2
      exact field (.inr rfl) rfl (by simp [Val.at]) hu2.2 hf rfl
    | go =>
      cases t <;> try simp only [follow, reduceCtorEq] at hf
      rename_i mu t0
      cases mu with
      | true =>
        simp only [follow, Option.bind_eq_bind, Option.bind_eq_some_iff] at hf
        obtain ⟨L, h1, h2⟩ := hf
        obtain ⟨p, h3, hpm, h4⟩ := hr.go h (fun _ => rfl) (T' := C.spots (T.map (·.go) ++ L.filter (·.mutable)))
          (fun _ e he => by
            rw [spots_append, spots_go]; exact List.mem_append_left _ (List.mem_map.mpr ⟨e, he, rfl⟩))
          (inside rfl h1 (fun e he hm => List.mem_append_right _ (List.mem_filter.mpr ⟨he, hm rfl⟩)) fun _ => rfl)
        obtain ⟨l', F', h5, h6⟩ := ih h4 h2
        exact ⟨l', F', by simp only [St.walk, hs _ hr.lt, h3, hpm]; simpa using h5, h6⟩
      | false =>
        simp only [follow] at hf
        split at hf
        · cases hf
        rename_i hm
        simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hf
        obtain ⟨L, h1, h2⟩ := hf
        have hm' : m = true → false = true := fun h => absurd h hm
        obtain ⟨p, h3, hpm, h4⟩ := hr.go h hm' (T' := C.spots L) (fun h => by cases h)
          (inside rfl h1 (fun _ h _ => h) hm')
        obtain ⟨l', F', h5, h6⟩ := ih h4 h2
        exact ⟨l', F', by simp only [St.walk, hs _ hr.lt, h3, hpm]; simpa [hm] using h5, h6⟩
    | inn =>
      -- What is in a box or a `Shared`.
      have inner : ∀ {t0 : Ty} {c : Nat} {v : Val}, (t.noRef = true → t0.open.noRef = true) → u.at l.stamp [.inn] = some (v, c) →
          v.wt false t0.open → follow A m f t0.open (T.map (·.inside)) = some (t', T') →
          s0.walk m (.inn :: f) l F = s0.walk m f ⟨l.root, l.path ++ [.inn], c⟩ (F.on [.inn]) →
          ∃ l' F', s0.walk m (.inn :: f) l F = some (l', F') ∧ Reach k (C.conc A) s m [] l' F' (C.spots T') t' := by
        intro t0 c v h1 h2 h3 h4 h5
        rw [h5]
        exact ih (hr.on (rest := f) (w := [.inn]) (c' := c) (u' := v) (t' := t0.open)
          (T' := C.spots (T.map (·.inside))) (by rw [at_append, hu1]; exact h2) h3 (by simp)
          (fun Q hQ => by rw [List.append_assoc] at hQ; exact hQ) fun thr x Q hQ => by
            rw [spots_inside]; exact ent_inside [.inn] (·.inside) (fun _ => rfl) (fun _ => rfl) (fun _ => rfl) (fun _ => rfl)
              (fun _ => rfl) (fun _ => .inl) (fun _ h => h) hQ h1) h4
      have hld := load_ok h (goodAt_lt hr.good) hu1 hu2
      cases t <;> simp only [follow, reduceCtorEq] at hf <;> rename_i t0
      · cases u <;> simp only [Val.wt] at hu2
        rename_i c _ v
        exact inner (t0 := t0) (c := c) (v := v) (fun h => noRef_open (t := t0) h) (by simp [Val.at]) hu2.2 hf (by simp only [St.walk, hs _ hr.lt, hld])
      · split at hf
        case isTrue => cases hf
        rename_i hm
        cases u <;> simp only [Val.wt] at hu2
        rename_i c _ v
        exact inner (t0 := t0) (c := c) (v := v) (fun h => noRef_open (t := t0) h) (by simp [Val.at]) hu2.2 hf (by simp only [St.walk, hs _ hr.lt, hld, hm]; rfl)
    | _ => cases t <;> simp [follow] at hf

/-! ## Using a place -/

theorem usePlace_lt {G A B : Env} {m : Bool} {pl : Place} {t : Ty} {T : List Spot}
    (hu : usePlace G A m pl = some (B, t, T)) : pl.x < A.length := by
  simp only [usePlace, Option.bind_eq_bind, Option.bind_eq_some_iff] at hu
  obtain ⟨A1, h1, i, h2, _⟩ := hu
  obtain ⟨rfl, _, _⟩ := norm_fix h1
  rw [(kill_le (g0 := 0) m A pl.x pl.f).len]
  exact lookup_lt (live_some h2).1

theorem usePlace_len {G A B : Env} {m : Bool} {pl : Place} {t : Ty} {T : List Spot}
    (hu : usePlace G A m pl = some (B, t, T)) : A.length = B.length := by
  simp only [usePlace, Option.bind_eq_bind, Option.bind_eq_some_iff] at hu
  obtain ⟨A1, h1, i, h2, h3⟩ := hu
  obtain ⟨rfl, _, _⟩ := norm_fix h1
  split at h3
  case isFalse => cases h3
  simp only [Option.bind_eq_some_iff] at h3
  obtain ⟨_, _, h4⟩ := h3
  simp only [Option.some.injEq, Prod.mk.injEq] at h4
  exact h4.1 ▸ (kill_le (g0 := 0) m A pl.x pl.f).len

/-- `A0` is what was known before a value was released. -/
theorem usePlace_ok {C : Ctx} (hC : C.Ok) {A0 A B : Env} {k : Nat} {s s0 : St} (h : Inv k (C.conc A0) s)
    (h0 : EnvLe C.m A0 A) (hs : ∀ l : Loc, l.root < k → s0.load l = s.load l) (hslot : s0.slot = s.slot) {m : Bool} {pl : Place} {t : Ty}
    {T : List Spot} (hk : C.b + pl.x < k) (hu : usePlace C.G A m (pl.shift C.m) = some (B, t, T)) :
    C.Fix B ∧ EnvLe C.m A B ∧ EnvOk C.m B ∧ Inv k (C.conc B) s ∧ ∃ l F u, s0.loadAt m (pl.shift C.b) = some ⟨l, F, u⟩ ∧
      (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp) ∧ u.wt false t ∧
      Reach k (C.conc B) s m [] l F (C.spots T) t := by
  simp only [usePlace, Option.bind_eq_bind, Option.bind_eq_some_iff] at hu
  obtain ⟨A1, h1, i, h2, h3⟩ := hu
  split at h3
  case isFalse => cases h3
  rename_i hfree
  simp only [Option.bind_eq_some_iff] at h3
  obtain ⟨⟨t1, T1⟩, h3, h4⟩ := h3
  simp only [Option.some.injEq, Prod.mk.injEq] at h4
  obtain ⟨rfl, rfl, rfl⟩ := h4
  obtain ⟨rfl, henv, hfix⟩ := norm_fix h1
  obtain ⟨hi, hio⟩ := live_some h2
  have hle := kill_le (g0 := C.m) m A (pl.shift C.m).x (pl.shift C.m).f
  have hinv := h.weaken (conc_le hC hfix (h0.trans hle)) (conc_ok hC henv)
  refine ⟨hfix, hle, henv, hinv, ?_⟩
  simp only [Place.shift] at hi hfree hfix henv hinv h3 ⊢
  have hci : (C.conc (kill m A (C.m + pl.x) pl.f))[C.b + pl.x]? = some (C.info i) := by rw [conc_new, hi]; rfl
  -- No usable pointer that is still trusted conflicts with this use.
  have clear : ∀ {q : Ptr} {b : Nat} {ρ : List Step} {thr : Bool} {P : List Step},
      Live (C.conc (kill m A (C.m + pl.x) pl.f)) s q b ρ → (m = true ∨ q.mutable = true) →
      Dep (C.conc (kill m A (C.m + pl.x) pl.f)) q b ρ thr (C.b + pl.x) P → Apart P pl.f := by
    rintro q b ρ thr P hq hm ⟨j, g1, e, g2, _, g3, g4, _, _, _, g5⟩
    have hjg := goodAt_get hq.1 g1
    rcases conc_cases g1 with ⟨_, g6⟩ | ⟨v, j', _, g6, rfl⟩
    · exact absurd g3 (old_ne hC g6 hjg _ e g2)
    · obtain ⟨a, a1, a2, rfl⟩ := spots_frame hC g2 g3
      exact (kill_get g6 hjg a a1 a2 (hm.imp id g5)).left g4.pre
  have hbase : Reach k (C.conc (kill m A (C.m + pl.x) pl.f)) s m pl.f ⟨C.b + pl.x, [], s.slot (C.b + pl.x)⟩ []
      (C.spots [.var (C.m + pl.x)]) i.ty := by
    have hw := hinv.wt hci (good_of_ok hio) (hinv.here hci hio)
    refine ⟨goodAt_of hci (good_of_ok hio), hk, ⟨_, by simp [Val.at], hw⟩, ?_,
      fun _ h => (by cases h), fun hv hm hr ha => ?_, fun hh hm hv hm' hr => ?_, fun _ _ h => (by cases h),
      fun _ _ h => (by cases h), fun _ _ h => (by cases h), (by simp), fun _ _ h => (by cases h)⟩
    · rw [spots_var]
      exact ⟨_, List.mem_singleton.mpr rfl, rfl, rfl, by simp [Spot.Fits, Spot.var], Clean.nil, by simp [Spot.var],
        fun h => by simp [Spot.var] at h, fun _ => rfl⟩
    · have := (hinv.dep hv).2
      rw [hr] at this
      exact absurd (clear hv hm this) (by simpa using ha)
    · rw [List.nil_append]
      rcases (hinv.made hh hm hv hr).2 with h5 | ⟨j, g1, e, g2, g3, g4⟩
      · exact clear hv hm' h5
      · rw [hci] at g1; cases g1
        have := List.all_eq_true.mp hfree e g2
        simp only [Bool.not_eq_true', Bool.and_eq_false_iff, Bool.or_eq_false_iff] at this
        exact (apart_of_meets (this.resolve_left fun h => by
          rcases hm' with h' | h'
          · rw [h'] at h; cases h.1
          · rw [g4 h'] at h; cases h.2)).left g3
  obtain ⟨l, F, h5, h6⟩ := walk_ok hC hfix hinv hs pl.f hbase h3
  obtain ⟨u, h7, h8⟩ := h6.val
  have h9 := load_ok hinv (goodAt_lt h6.good) h7 h8
  refine ⟨l, F, u, ?_, h7, h8, h6.mono (conc_cov (tidy_cov _))⟩
  simp only [St.loadAt, hslot, h5, Option.bind_some, hs _ h6.lt, h9, Option.map_some]

/-- Every buffer that a usable variable owns is still allocated. -/
theorem Inv.buffer {k : Nat} {Γ : Env} {s : St} (h : Inv k Γ s) {x : Nat} (hx : x < Γ.length) {P : List Step}
    {c0 c1 c : Nat} {t : Ty} {xs : Val} (hat : (s.vals x).at c0 P = some (.own c t xs, c1)) : s.mem c = true := by
  have hlt : x < s.n := h.len ▸ hx
  have h1 := cnt_at c hat
  have h2 := le_sumN (fun y => (s.vals y).cnt c) hlt
  have h3 := h.cnt c
  simp only [Val.cnt, ite_true] at h1 h2
  split at h3
  · assumption
  · omega

theorem buf_ok {k : Nat} {Γ : Env} {s s0 : St} (h : Inv k Γ s) (hm : s0.mem = s.mem) {m : Bool} {l : Loc} {F : Trail}
    {T : List Spot} {t : Ty} {u : Val} (hr : Reach k Γ s m [] l F T (.own t)) {pl : Place}
    (hl : s0.loadAt m pl = some ⟨l, F, u⟩) (hat : (s.vals l.root).at (s.slot l.root) l.path = some (u, l.stamp))
    (hu : u.wt false (.own t)) : ∃ c xs, u = .own c t xs ∧ xs.wt true t.open ∧ s.mem c = true ∧
      s0.loadBuf m pl = some ⟨l, F, c, t, xs⟩ := by
  cases u <;> simp only [Val.wt] at hu
  rename_i c t' xs
  obtain ⟨rfl, hw⟩ := hu
  have h1 := h.buffer (goodAt_lt hr.good) hat
  exact ⟨c, xs, rfl, hw, h1, by simp [St.loadBuf, hl, hm, h1]⟩

end Kraken
