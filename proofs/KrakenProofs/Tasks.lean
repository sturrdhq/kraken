import KrakenProofs.Soundness
import KrakenProofs.World
/-!
# Accepted programs are safe with many tasks too

`World.lean` says how the tasks of a program run. This file proves that the checker is right about all of them.

The results to read are at the end:

* `tasks_never_fault`: in an accepted program no task ever faults, whatever order the tasks run in. Sending a pointer
  to another task is a fault, and so is changing what is in a `Shared[T]`. A task can't use memory that it doesn't
  own, because that is a fault too. So no two tasks can change the same data at the same time.
* `tasks_never_leak`: a task that has finished has freed all its memory.
* `sent_without_pointers`: what a new task is given never has a pointer in it. So it isn't a `&` or a `&mut`, and
  there is no `MutexGuard[T]` in it, because that has a `&`.
* `cells_have_no_pointers`: what is in a mutex that several tasks can reach never has a pointer in it.
* `lock_waits` and `locked_until_unlock`: a task that asks for a locked mutex waits, and the mutex stays locked until a
  task unlocks it. So the value in it is only ever with one task.
-/

namespace Kraken

variable [Defs]

/-- Entries without pointers never get in each other's way. -/
theorem norm_free {Γ : Env} (h : ∀ i, i ∈ Γ → i.tgt = []) : norm [] Γ = some Γ := by
  have : envOk 0 Γ = true := by
    refine List.all_eq_true.mpr fun x _ => ?_
    split
    · rename_i i hi; rw [h i (List.mem_of_getElem? hi)]; simp
    · rfl
  simp [norm, this]

theorem args_ok (vs : List Val) : ∀ {ps : List Info} {A : Env} {s : St}, (∀ i, i ∈ A → i.tgt = []) →
    Inv s.n (Ctx.main.conc A) s → ArgsOk vs ps →
    Inv (St.args vs s).n (Ctx.main.conc (A ++ ps.map fun p => .new p.ty [])) (St.args vs s) ∧ vs.length = ps.length := by
  induction vs with
  | nil =>
    intro ps A s _ h ha
    cases ps with
    | nil => simpa [St.args] using h
    | cons => exact ha.elim
  | cons v vs ih =>
    intro ps A s hA h ha
    cases ps with
    | nil => exact ha.elim
    | cons p ps =>
      obtain ⟨hw, hr, ha⟩ := ha
      have hB : ∀ i, i ∈ A ++ [Info.new p.ty []] → i.tgt = [] := fun i hi =>
        (List.mem_append.mp hi).elim (hA i) fun h => by rw [List.mem_singleton.mp h]; rfl
      have hg : give Ctx.main.G A p.ty [] = some (A ++ [.new p.ty []]) := norm_free hB
      obtain ⟨⟨_, e1⟩, _⟩ := give_ok main_ok (C := Ctx.main) (A := A) rfl hg
      have h1 := recv_ok main_ok (A := A) rfl h hw hr hg
      obtain ⟨h2, h3⟩ := ih (s := (s.recv v).2.declare (s.recv v).1) hB (h1.declare (Nat.le_refl _) e1) ha
      refine ⟨?_, by simp [h3]⟩
      rw [List.append_assoc] at h2
      exact h2

/-- A new task is as safe as the program that started it. -/
theorem startTask_safe {fns : List Fn} (hF : ∀ F, F ∈ fns → checkFn fns F = true) (fuel : Nat) {f : Nat} {vs : List Val}
    (h : (Event.spawn f vs).Good fns) : Safe fns (startTask (fns.map (·.body)) fuel f vs) := by
  obtain ⟨F, hf, hs, ha⟩ := h
  obtain ⟨h1, h2⟩ := args_ok vs (A := []) (s := .init) (fun _ h => by cases h) init_ok ha
  rw [List.nil_append] at h1
  obtain ⟨D, hD⟩ := Option.isSome_iff_exists.mp hs
  obtain ⟨B, hB, hl⟩ := Option.bind_eq_some_iff.mp hD
  have hT : ∀ i, i ∈ F.task → i.tgt = [] := fun i hi => by
    obtain ⟨p, _, rfl⟩ := List.mem_map.mp hi; rfl
  have eT : EnvOk 0 (Ctx.main.conc F.task) := conc_ok main_ok (norm_fix (norm_free hT)).2.1
  have := exec_ok hF fuel (.call f (List.range vs.length)) main_ok (A := F.task) (B := B) (X := []) rfl eT h1 (by
    rw [show Ctx.main.m = 0 from rfl, Stmt.shift_zero, h2]
    simp only [check, hf, Option.bind_eq_bind, Option.bind_some]
    rw [show Ctx.main.G = [] from rfl, hB]; rfl)
  rw [show Ctx.main.b = 0 from rfl, Stmt.shift_zero] at this
  exact this.safe (s := .init) rfl hl

/-- Every task is safe, and the mutexes only have values of the right type, without pointers. -/
structure World.Ok (fns : List Fn) (W : World) : Prop where
  tasks : ∀ r, r ∈ W.tasks → Safe fns r
  cells : ∀ t v, some v ∈ W.cells t → v.wt false t.open ∧ t.open.noRef = true

theorem World.Ok.answer {fns : List Fn} {W : World} (h : W.Ok fns) {i : Nat} {a : Val} {e : Event} {go : Val → Out St}
    (hi : W.tasks[i]? = some (.ask e go)) (ha : a.wt false e.ans) : (W.answer i a go).Ok fns :=
  ⟨fun r hr => (List.mem_or_eq_of_mem_set hr).elim (h.tasks r) fun hr => hr ▸ (h.tasks _ (List.mem_of_getElem? hi)).2 a ha, h.cells⟩

theorem World.Ok.put {fns : List Fn} {W : World} (h : W.Ok fns) {t : Ty} {l : List (Option Val)}
    (hl : ∀ v, some v ∈ l → v.wt false t.open ∧ t.open.noRef = true) : (W.put t l).Ok fns := by
  refine ⟨h.tasks, fun u v hv => ?_⟩
  simp only [World.put] at hv
  split at hv
  · rename_i hu; subst hu; exact hl v hv
  · exact h.cells u v hv

theorem World.Ok.step {fns : List Fn} (hF : ∀ F, F ∈ fns → checkFn fns F = true) {fuel : Nat} {W : World} (h : W.Ok fns)
    (i : Nat) : (W.step (fns.map (·.body)) fuel i).Ok fns := by
  unfold World.step
  split
  · rename_i t v go hi
    have hg := (h.tasks _ (List.mem_of_getElem? hi)).1
    refine (h.put fun w hw => ?_).answer hi rfl
    rcases List.mem_append.mp hw with hw | hw
    · exact h.cells t w hw
    · cases List.mem_singleton.mp hw; exact hg
  · rename_i t k go hi
    split
    · rename_i v hv
      refine (h.put fun w hw => ?_).answer hi (h.cells t v (List.mem_of_getElem? hv)).1
      exact (List.mem_or_eq_of_mem_set hw).elim (h.cells t w) fun hw => by cases hw
    · exact h
  · rename_i t k v go hi
    have hg := (h.tasks _ (List.mem_of_getElem? hi)).1
    refine (h.put fun w hw => ?_).answer hi trivial
    exact (List.mem_or_eq_of_mem_set hw).elim (h.cells t w) fun hw => by cases hw; exact hg
  · rename_i f vs go hi
    have hg := (h.tasks _ (List.mem_of_getElem? hi)).1
    have h1 := h.answer hi (a := .int 0) trivial
    refine ⟨fun r hr => ?_, h1.cells⟩
    rcases List.mem_append.mp hr with hr | hr
    · exact h1.tasks r hr
    · rw [List.mem_singleton.mp hr]; exact startTask_safe hF fuel hg
  · exact h

/-- Everything in this file follows from this: whatever order the tasks run in, all of them stay safe. -/
theorem accepted_world {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) (order : List Nat) :
    ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).Ok fns := by
  have hs : (World.start (fns.map (·.body)) fuel p).Ok fns :=
    ⟨fun r hr => by rw [List.mem_singleton.mp hr]; exact accepted_safe h fuel, fun _ _ h => by cases h⟩
  generalize World.start (fns.map (·.body)) fuel p = W at hs
  unfold World.steps
  induction order generalizing W with
  | nil => exact hs
  | cons i order ih => exact ih _ (hs.step (accepts_fn h) i)

/-! ## The results -/

/-- **Safety.** No task of an accepted program ever faults, in any order. -/
theorem tasks_never_fault {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) (order : List Nat) :
    .fault ∉ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).tasks :=
  (accepted_world h fuel order).tasks _

/-- **No leaks.** When a task finishes, no buffer of it is still allocated. -/
theorem tasks_never_leak {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {order : List Nat} {s : St}
    (hs : .ok s ∈ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).tasks) (c : Nat) :
    s.mem c = false :=
  (accepted_world h fuel order).tasks _ hs c

theorem ArgsOk.noPtr {vs : List Val} : ∀ {ps : List Info}, ArgsOk vs ps → ∀ v, v ∈ vs → ∀ q, ¬ v.hasP q := by
  induction vs with
  | nil => intro _ _ _ h; cases h
  | cons w vs ih =>
    intro ps h v hv
    cases ps with
    | nil => exact h.elim
    | cons p ps =>
      rcases List.mem_cons.mp hv with rfl | hv
      · exact noRef_hasP h.1 h.2.1
      · exact ih h.2.2 v hv

/-- When a task asks for a new one, the arguments have no pointers in them. -/
theorem sent_without_pointers {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {order : List Nat}
    {f : Nat} {vs : List Val} {go : Val → Out St}
    (ha : .ask (.spawn f vs) go ∈ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).tasks) :
    ∀ v, v ∈ vs → ∀ q, ¬ v.hasP q :=
  have ⟨_, _, _, h1⟩ := ((accepted_world h fuel order).tasks _ ha).1
  h1.noPtr

/-- What is in a mutex that several tasks can reach has the right type, and no pointers. -/
theorem cells_have_no_pointers {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {order : List Nat}
    {t : Ty} {v : Val} (hv : some v ∈ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).cells t) :
    v.wt false t.open ∧ ∀ q, ¬ v.hasP q :=
  have h1 := (accepted_world h fuel order).cells t v hv
  ⟨h1.1, noRef_hasP h1.1 h1.2⟩

omit [Defs] in
/-- A task that asks for the value in a locked mutex waits: nothing happens when it is its turn. -/
theorem lock_waits {fns : List Stmt} {fuel : Nat} {W : World} {i k : Nat} {t : Ty} {go : Val → Out St}
    (hi : W.tasks[i]? = some (.ask (.lock t k) go)) (hk : (W.cells t)[k]? = some none) : W.step fns fuel i = W := by
  simp only [World.step, hi, hk]

omit [Defs] in
/-- A locked mutex stays locked until a task unlocks it. -/
theorem locked_until_unlock {fns : List Stmt} {fuel : Nat} {W : World} {i k : Nat} {t : Ty}
    (hk : (W.cells t)[k]? = some none) : ((W.step fns fuel i).cells t)[k]? = some none ∨
      ∃ v go, W.tasks[i]? = some (.ask (.unlock t k v) go) := by
  have hlt : k < (W.cells t).length := (List.getElem?_eq_some_iff.mp hk).1
  unfold World.step
  split
  · rename_i u v go _
    simp only [World.answer, World.put]
    split
    · rename_i h; subst h; rw [List.getElem?_append_left hlt]; exact .inl hk
    · exact .inl hk
  · rename_i u j go _
    split
    · simp only [World.answer, World.put]
      split
      · rename_i h; subst h; rw [List.getElem?_set]; split
        · simp_all
        · exact .inl hk
      · exact .inl hk
    · exact .inl hk
  · rename_i u j v go hi
    simp only [World.answer, World.put]
    split
    · rename_i h; subst h; rw [List.getElem?_set]; split
      · rename_i h; subst h; exact .inr ⟨v, go, hi⟩
      · exact .inl hk
    · exact .inl hk
  · exact .inl hk
  · exact .inl hk

end Kraken
