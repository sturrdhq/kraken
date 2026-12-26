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
* `channels_have_no_pointers`: the same for what is in a channel.
* `channels_keep_order`: what tasks took out of a channel, and then what is still in it, is what was put in, in the same
  order. So no value gets lost in it, comes out twice, or comes before an older one. `channels_have_room` says that a
  channel never has more values in it than it has room for.
* `send_waits`, `recv_waits` and `waitAll_waits`: a task waits while a channel is full or empty, or while other tasks
  still run. `shut_drops` and `shut_ends`: nobody waits for a closed channel, and nothing can be put in.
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
theorem startTask_safe {fns : List Fn} (hF : Checked fns) (fuel : Nat) {f : Nat} {vs : List Val}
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

/-- Every task is safe, and the mutexes and channels only have values of the right type, without pointers. -/
structure World.Ok (fns : List Fn) (W : World) : Prop where
  tasks : ∀ r, r ∈ W.tasks → Safe fns r
  cells : ∀ t v, some v ∈ W.cells t → v.wt false t.open ∧ t.open.noRef = true
  chans : ∀ t c, c ∈ W.chans t → ∀ v, v ∈ c.queue → v.wt false t.open ∧ t.open.noRef = true

theorem World.Ok.answer {fns : List Fn} {W : World} (h : W.Ok fns) {i : Nat} {a : Val} {e : Event} {go : Val → Out St}
    (hi : W.tasks[i]? = some (.ask e go)) (ha : a.wt false e.ans) : (W.answer i a go).Ok fns :=
  ⟨fun r hr => (List.mem_or_eq_of_mem_set hr).elim (h.tasks r) fun hr => hr ▸ (h.tasks _ (List.mem_of_getElem? hi)).2 a ha, h.cells, h.chans⟩

theorem World.Ok.put {fns : List Fn} {W : World} (h : W.Ok fns) {t : Ty} {l : List (Option Val)}
    (hl : ∀ v, some v ∈ l → v.wt false t.open ∧ t.open.noRef = true) : (W.put t l).Ok fns := by
  refine ⟨h.tasks, fun u v hv => ?_, h.chans⟩
  simp only [World.put] at hv
  split at hv
  · rename_i hu; subst hu; exact hl v hv
  · exact h.cells u v hv

theorem World.Ok.putChans {fns : List Fn} {W : World} (h : W.Ok fns) {t : Ty} {l : List Chan}
    (hl : ∀ c, c ∈ l → ∀ v, v ∈ c.queue → v.wt false t.open ∧ t.open.noRef = true) : (W.putChans t l).Ok fns := by
  refine ⟨h.tasks, h.cells, fun u c hc => ?_⟩
  simp only [World.putChans] at hc
  split at hc
  · rename_i hu; subst hu; exact hl c hc
  · exact h.chans u c hc

theorem World.Ok.setChan {fns : List Fn} {W : World} (h : W.Ok fns) {t : Ty} {k : Nat} {c : Chan}
    (hc : ∀ v, v ∈ c.queue → v.wt false t.open ∧ t.open.noRef = true) : (W.setChan t k c).Ok fns :=
  h.putChans fun d hd => (List.mem_or_eq_of_mem_set hd).elim (h.chans t d) fun e => e ▸ hc

theorem World.Ok.step {fns : List Fn} (hF : Checked fns) {fuel : Nat} {W : World} (h : W.Ok fns)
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
    refine ⟨fun r hr => ?_, h1.cells, h1.chans⟩
    rcases List.mem_append.mp hr with hr | hr
    · exact h1.tasks r hr
    · rw [List.mem_singleton.mp hr]; exact startTask_safe hF fuel hg
  · rename_i t cap go hi
    refine (h.putChans fun c hc => ?_).answer hi rfl
    rcases List.mem_append.mp hc with hc | hc
    · exact h.chans t c hc
    · cases List.mem_singleton.mp hc; exact fun _ h => by cases h
  · rename_i t k v w go hi
    have hg := (h.tasks _ (List.mem_of_getElem? hi)).1
    split
    · rename_i c hc
      have hq := h.chans t c (List.mem_of_getElem? hc)
      split
      · exact h.answer hi trivial
      · split
        · refine (h.setChan fun u hu => ?_).answer hi trivial
          rcases List.mem_append.mp hu with hu | hu
          · exact hq u hu
          · cases List.mem_singleton.mp hu; exact hg
        · split
          · exact h.answer hi trivial
          · exact h
    · exact h
  · rename_i t k u w go hi
    have hg : t.open = u := (h.tasks _ (List.mem_of_getElem? hi)).1
    split
    · rename_i c hc
      have hq := h.chans t c (List.mem_of_getElem? hc)
      split
      · rename_i v q e
        rw [e] at hq
        refine (h.setChan fun u hu => hq u (List.mem_cons_of_mem _ hu)).answer hi ?_
        exact ⟨rfl, hg ▸ (hq v List.mem_cons_self).1⟩
      · split
        · exact h.answer hi ⟨rfl, trivial⟩
        · exact h
    · exact h
  · rename_i t k go hi
    split
    · rename_i c hc
      exact (h.setChan (c := { c with shut := true }) (h.chans t c (List.mem_of_getElem? hc))).answer hi (a := .int 0) trivial
    · exact h
  · rename_i w go hi
    split
    · exact ⟨fun r hr => (List.mem_or_eq_of_mem_set hr).elim (h.tasks r) fun e => e ▸ trivial, h.cells, h.chans⟩
    · split
      · exact h.answer hi trivial
      · split
        · exact h.answer hi trivial
        · exact h
  · exact h

theorem World.Ok.late {fns : List Fn} {W : World} (h : W.Ok fns) (i : Nat) : (W.late i).Ok fns := by
  unfold World.late
  split
  · rename_i hi; exact h.answer hi trivial
  · rename_i hi; split
    · exact h
    · exact h.answer hi trivial
  · rename_i hi; exact h.answer hi ⟨rfl, trivial⟩
  · exact h

theorem World.Ok.turn {fns : List Fn} (hF : Checked fns) {fuel : Nat} {W : World} (h : W.Ok fns) :
    ∀ a, (W.turn (fns.map (·.body)) fuel a).Ok fns
  | .run i => h.step hF i
  | .late i => h.late i

/-- Everything in this file follows from this: whatever order the tasks run in, all of them stay safe. -/
theorem accepted_world {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) (order : List Turn) :
    ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).Ok fns := by
  have hs : (World.start (fns.map (·.body)) fuel p).Ok fns :=
    ⟨fun r hr => by rw [List.mem_singleton.mp hr]; exact accepted_safe h fuel, fun _ _ h => (by cases h), fun _ _ h => (by cases h)⟩
  generalize World.start (fns.map (·.body)) fuel p = W at hs
  unfold World.steps
  induction order generalizing W with
  | nil => exact hs
  | cons a order ih => exact ih _ (hs.turn (accepts_fn h) a)

/-! ## The results -/

/-- **Safety.** No task of an accepted program ever faults, in any order. -/
theorem tasks_never_fault {fns : List Fn} {p : Stmt} (h : accepts fns p = true) (fuel : Nat) (order : List Turn) :
    .fault ∉ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).tasks :=
  (accepted_world h fuel order).tasks _

/-- **No leaks.** When a task finishes, no buffer of it is still allocated. -/
theorem tasks_never_leak {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {order : List Turn} {s : St}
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
theorem sent_without_pointers {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {order : List Turn}
    {f : Nat} {vs : List Val} {go : Val → Out St}
    (ha : .ask (.spawn f vs) go ∈ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).tasks) :
    ∀ v, v ∈ vs → ∀ q, ¬ v.hasP q :=
  have ⟨_, _, _, h1⟩ := ((accepted_world h fuel order).tasks _ ha).1
  h1.noPtr

/-- What is in a mutex that several tasks can reach has the right type, and no pointers. -/
theorem cells_have_no_pointers {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {order : List Turn}
    {t : Ty} {v : Val} (hv : some v ∈ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).cells t) :
    v.wt false t.open ∧ ∀ q, ¬ v.hasP q :=
  have h1 := (accepted_world h fuel order).cells t v hv
  ⟨h1.1, noRef_hasP h1.1 h1.2⟩

/-- What is in a channel has the right type, and no pointers. -/
theorem channels_have_no_pointers {fns : List Fn} {p : Stmt} (h : accepts fns p = true) {fuel : Nat} {order : List Turn}
    {t : Ty} {c : Chan} {v : Val}
    (hc : c ∈ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).chans t) (hv : v ∈ c.queue) :
    v.wt false t.open ∧ ∀ q, ¬ v.hasP q :=
  have h1 := (accepted_world h fuel order).chans t c hc v hv
  ⟨h1.1, noRef_hasP h1.1 h1.2⟩

omit [Defs]

/-- A task that asks for the value in a locked mutex waits: nothing happens when it is its turn. -/
theorem lock_waits {fns : List Stmt} {fuel : Nat} {W : World} {i k : Nat} {t : Ty} {go : Val → Out St}
    (hi : W.tasks[i]? = some (.ask (.lock t k) go)) (hk : (W.cells t)[k]? = some none) : W.step fns fuel i = W := by
  simp only [World.step, hi, hk]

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
  all_goals (repeat' split) <;> exact .inl hk

/-! ### Channels -/

/-- What was taken out, and then what is still in it, is what was put in. There is never more in it than it has room for. -/
def Chan.Fair (c : Chan) : Prop := c.got ++ c.queue = c.sent ∧ c.queue.length ≤ c.cap

def World.Fair (W : World) : Prop := ∀ t c, c ∈ W.chans t → c.Fair

theorem World.Fair.setChan {W : World} (h : W.Fair) {t : Ty} {k : Nat} {c : Chan} (hc : c.Fair) : (W.setChan t k c).Fair := by
  intro u d hd
  simp only [World.setChan, World.putChans] at hd
  split at hd
  · rename_i hu; subst hu; exact (List.mem_or_eq_of_mem_set hd).elim (h u d) fun e => e ▸ hc
  · exact h u d hd

theorem World.Fair.step {fns : List Stmt} {fuel : Nat} {W : World} (h : W.Fair) (i : Nat) : (W.step fns fuel i).Fair := by
  unfold World.step
  split
  case h_5 t cap go hi =>
    intro u d hd
    simp only [World.answer, World.putChans] at hd
    split at hd
    · rename_i hu; subst hu
      rcases List.mem_append.mp hd with hd | hd
      · exact h u d hd
      · cases List.mem_singleton.mp hd; exact ⟨rfl, Nat.zero_le _⟩
    · exact h u d hd
  case h_6 t k v w go hi =>
    split
    · rename_i c hc
      have hf := h t c (List.mem_of_getElem? hc)
      split
      · exact h
      · split
        · rename_i hl
          exact h.setChan ⟨by simp only [Chan.put]; rw [← List.append_assoc, hf.1], by simp only [Chan.put, List.length_append, List.length_singleton]; omega⟩
        · split <;> exact h
    · exact h
  case h_7 t k u w go hi =>
    split
    · rename_i c hc
      have hf := h t c (List.mem_of_getElem? hc)
      split
      · rename_i v q e
        have h1 := hf.1; have h2 := hf.2
        rw [e] at h1 h2
        exact h.setChan ⟨by simpa using h1, by simp only [List.length_cons] at h2 ⊢; omega⟩
      · split <;> exact h
    · exact h
  case h_8 t k go hi =>
    split
    · rename_i c hc
      exact h.setChan (c := { c with shut := true }) (h t c (List.mem_of_getElem? hc))
    · exact h
  all_goals (repeat' split) <;> exact h

theorem World.Fair.late {W : World} (h : W.Fair) (i : Nat) : (W.late i).Fair := by
  unfold World.late; split <;> first | exact h | (split <;> exact h)

/-- This is true of every program, also of one that the checker refuses. -/
theorem world_fair (fns : List Stmt) (fuel : Nat) (p : Stmt) (order : List Turn) :
    ((World.start fns fuel p).steps fns fuel order).Fair := by
  have hs : (World.start fns fuel p).Fair := fun _ _ h => by cases h
  generalize World.start fns fuel p = W at hs
  unfold World.steps
  induction order generalizing W with
  | nil => exact hs
  | cons a order ih =>
    refine ih _ ?_
    cases a with
    | run i => exact hs.step i
    | late i => exact hs.late i

/-- **In order.** What tasks took out of a channel, and then what is still in it, is what was put in, in the same order. -/
theorem channels_keep_order {fns : List Stmt} {fuel : Nat} {p : Stmt} {order : List Turn} {t : Ty} {c : Chan}
    (hc : c ∈ ((World.start fns fuel p).steps fns fuel order).chans t) : c.got ++ c.queue = c.sent :=
  (world_fair fns fuel p order t c hc).1

/-- A channel never has more values in it than it has room for. -/
theorem channels_have_room {fns : List Stmt} {fuel : Nat} {p : Stmt} {order : List Turn} {t : Ty} {c : Chan}
    (hc : c ∈ ((World.start fns fuel p).steps fns fuel order).chans t) : c.queue.length ≤ c.cap :=
  (world_fair fns fuel p order t c hc).2

variable {fns : List Stmt} {fuel : Nat} {W : World} {i k : Nat} {t : Ty} {c : Chan} {go : Val → Out St}

/-- A task that puts something in a full channel waits, also if it has a time limit that isn't over yet. -/
theorem send_waits {v : Val} {w : Wait} (hi : W.tasks[i]? = some (.ask (.send t k v w) go)) (hc : (W.chans t)[k]? = some c)
    (hs : c.shut = false) (hl : c.cap ≤ c.queue.length) (hw : w ≠ .no) : W.step fns fuel i = W := by
  simp only [World.step, hi, hc, hs, Bool.false_eq_true, ite_false, hw]
  rw [ite_eq_right (by omega)]

/-- A task that takes something out of an empty channel waits. -/
theorem recv_waits {u : Ty} {w : Wait} (hi : W.tasks[i]? = some (.ask (.recv t k u w) go)) (hc : (W.chans t)[k]? = some c)
    (hs : c.shut = false) (hq : c.queue = []) (hw : w ≠ .no) : W.step fns fuel i = W := by
  simp only [World.step, hi, hc, hs, hq, Bool.false_eq_true, false_or, hw, ite_false]

/-- Nothing can be put in a closed channel. The task goes on at once, with 0. -/
theorem shut_drops {v : Val} {w : Wait} (hi : W.tasks[i]? = some (.ask (.send t k v w) go)) (hc : (W.chans t)[k]? = some c)
    (hs : c.shut = true) : W.step fns fuel i = W.answer i (.int 0) go := by
  simp only [World.step, hi, hc, hs, ite_true]

/-- Nobody waits for a closed channel that is empty: the task gets `none`. -/
theorem shut_ends {u : Ty} {w : Wait} (hi : W.tasks[i]? = some (.ask (.recv t k u w) go)) (hc : (W.chans t)[k]? = some c)
    (hs : c.shut = true) (hq : c.queue = []) : W.step fns fuel i = W.answer i (.inl u (.int 0)) go := by
  simp only [World.step, hi, hc, hs, hq, true_or, ite_true]

/-- `wait_all` waits while another task still runs. -/
theorem waitAll_waits {j : Nat} {r : Out St} {w : Wait} (hi : W.tasks[0]? = some (.ask (.waitAll w) go)) (hj : W.tasks[j]? = some r)
    (hr : r.over = false) (hij : j ≠ 0) (hw : w ≠ .no) : W.step fns fuel 0 = W := by
  have : W.alone 0 = false := by
    refine List.all_eq_false.mpr ⟨j, List.mem_range.mpr (List.getElem?_eq_some_iff.mp hj).1, ?_⟩
    simp [hj, hr, hij]
  simp only [World.step, hi, this, Bool.false_eq_true, ite_false, hw, ne_eq, not_true_eq_false]

/-- It goes on when all other tasks are over. -/
theorem waitAll_ends {w : Wait} (hi : W.tasks[0]? = some (.ask (.waitAll w) go))
    (ho : ∀ (j : Nat) (r : Out St), W.tasks[j]? = some r → j ≠ 0 → r.over = true) : W.step fns fuel 0 = W.answer 0 (.int 1) go := by
  have : W.alone 0 = true := by
    refine List.all_eq_true.mpr fun j hj => ?_
    have hj := List.mem_range.mp hj
    by_cases h : j = 0
    · simp [h]
    · simp [List.getElem?_eq_getElem hj, ho j _ (List.getElem?_eq_getElem hj) h]
  simp only [World.step, hi, this, ite_true, ne_eq, not_true_eq_false, ite_false]

/-- Only the main program can wait for all tasks. Another task that tries it stops. -/
theorem waitAll_stops {w : Wait} (hi : W.tasks[i]? = some (.ask (.waitAll w) go)) (h : i ≠ 0) :
    W.step fns fuel i = { W with tasks := W.tasks.set i .stop } := by
  simp only [World.step, hi, ne_eq, h, not_false_eq_true, ite_true]

/-- What is still in a channel can be taken out, also after it was closed. -/
theorem recv_gives {u : Ty} {w : Wait} {v : Val} {q : List Val} (hi : W.tasks[i]? = some (.ask (.recv t k u w) go))
    (hc : (W.chans t)[k]? = some c) (hq : c.queue = v :: q) :
    W.step fns fuel i = (W.setChan t k { c with queue := q, got := c.got ++ [v] }).answer i (.inr .int v) go := by
  simp only [World.step, hi, hc, hq]

end Kraken
