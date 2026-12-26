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
* `channels_keep_order`: what tasks took out of a channel, then what is still in it, and then what was left when the last
  receiver went away, is what was put in, in the same order. So every value ends up in one of these places, and only once.
  No value comes out before an older one. `nothing_left`: only a channel without receivers has something left over.
  `channels_have_room` says that a channel never has more values in it than it has room for.
* `send_waits`, `recv_waits` and `waitAll_waits`: a task waits while a channel is full or empty, or while other tasks
  still run.
* `last_sender` and `last_receiver`: the next turn sees that no task has such an end any more. A task that is over has
  none (`over_has_nothing`), whether it has finished or crashed. This stays so (`gone_stays`).
* `send_back`, `full_back` and `late_back`: a value that can't be sent comes back to its task. So `tasks_never_leak` and
  `tasks_never_fault` are about it again: the task has to close it, exactly once.
* `recv_ends`: without a sender, nobody waits for an empty channel. `recv_gives`: but first, everything that is still in
  it comes out.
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

theorem World.Ok.answer {fns : List Fn} {W : World} (h : W.Ok fns) {i : Nat} {a : Val} {e : Event} {s : St} {go : Val → Out St}
    (hi : W.tasks[i]? = some (.ask e s go)) (ha : a.wt false e.ans) : (W.answer i a go).Ok fns :=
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

theorem World.Ok.know {fns : List Fn} {W : World} (h : W.Ok fns) (t : Ty) : (W.know t).Ok fns := ⟨h.tasks, h.cells, h.chans⟩

omit [Defs] in
/-- What is true of the start, and stays true with every item, is true at the end. -/
theorem foldl_keeps {α β} {P : α → Prop} {f : α → β → α} (h : ∀ a b, P a → P (f a b)) (l : List β) : ∀ a, P a → P (l.foldl f a) := by
  induction l with
  | nil => exact fun _ h => h
  | cons b l ih => exact fun a ha => ih _ (h a b ha)

theorem World.Ok.sweepChan {fns : List Fn} {W : World} (h : W.Ok fns) (t : Ty) (k : Nat) : (W.sweepChan t k).Ok fns := by
  unfold World.sweepChan
  split
  · rename_i c hc
    refine h.setChan fun v hv => ?_
    simp only [Chan.sweep] at hv
    split at hv
    · exact h.chans t c (List.mem_of_getElem? hc) v hv
    · cases hv
  · exact h

theorem World.Ok.sweepCell {fns : List Fn} {W : World} (h : W.Ok fns) (t : Ty) (k : Nat) : (W.sweepCell t k).Ok fns := by
  unfold World.sweepCell
  split
  · exact h
  · exact ⟨h.tasks, h.cells, h.chans⟩

theorem World.Ok.sweep {fns : List Fn} {W : World} (h : W.Ok fns) : W.sweep.Ok fns :=
  foldl_keeps (P := fun W : World => W.Ok fns) (fun _ t h => foldl_keeps (P := fun W : World => W.Ok fns) (fun _ k h => h.sweepCell t k) _ _
    (foldl_keeps (P := fun W : World => W.Ok fns) (fun _ k h => h.sweepChan t k) _ _ h)) _ _ h

theorem World.Ok.step {fns : List Fn} (hF : Checked fns) {fuel : Nat} {W : World} (h : W.Ok fns)
    (i : Nat) : (W.step (fns.map (·.body)) fuel i).Ok fns := by
  unfold World.step
  split
  · rename_i t v s go hi
    have hg := (h.tasks _ (List.mem_of_getElem? hi)).1
    refine ((h.know t).put fun w hw => ?_).answer hi rfl
    rcases List.mem_append.mp hw with hw | hw
    · exact h.cells t w hw
    · cases List.mem_singleton.mp hw; exact hg
  · rename_i t k s go hi
    split
    · rename_i v hv
      refine (h.put fun w hw => ?_).answer hi (h.cells t v (List.mem_of_getElem? hv)).1
      exact (List.mem_or_eq_of_mem_set hw).elim (h.cells t w) fun hw => by cases hw
    · exact h
  · rename_i t k v s go hi
    have hg := (h.tasks _ (List.mem_of_getElem? hi)).1
    refine (h.put fun w hw => ?_).answer hi trivial
    exact (List.mem_or_eq_of_mem_set hw).elim (h.cells t w) fun hw => by cases hw; exact hg
  · rename_i f vs s go hi
    have hg := (h.tasks _ (List.mem_of_getElem? hi)).1
    have h1 := h.answer hi (a := .int 0) trivial
    refine ⟨fun r hr => ?_, h1.cells, h1.chans⟩
    rcases List.mem_append.mp hr with hr | hr
    · exact h1.tasks r hr
    · rw [List.mem_singleton.mp hr]; exact startTask_safe hF fuel hg
  · rename_i t cap s go hi
    refine ((h.know t).putChans fun c hc => ?_).answer hi ⟨⟨rfl, rfl⟩, ⟨rfl, rfl⟩⟩
    rcases List.mem_append.mp hc with hc | hc
    · exact h.chans t c hc
    · cases List.mem_singleton.mp hc; exact fun _ h => by cases h
  · rename_i t k v u w s go hi
    have ⟨hw, hr, hg⟩ : v.wt false t.open ∧ t.open.noRef = true ∧ t.open = u := (h.tasks _ (List.mem_of_getElem? hi)).1
    split
    · rename_i c hc
      have hq := h.chans t c (List.mem_of_getElem? hc)
      split
      · exact h.answer hi ⟨rfl, hg ▸ hw⟩
      · split
        · refine (h.setChan fun x hx => ?_).answer hi ⟨rfl, trivial⟩
          rcases List.mem_append.mp hx with hx | hx
          · exact hq x hx
          · cases List.mem_singleton.mp hx; exact ⟨hw, hr⟩
        · split
          · exact h.answer hi ⟨rfl, hg ▸ hw⟩
          · exact h
    · exact h
  · rename_i t k u w s go hi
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
  · rename_i t k s go hi
    split
    · exact h.answer hi trivial
    · exact h
  · rename_i w s go hi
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
  · rename_i hi
    have ⟨hw, _, hg⟩ := (h.tasks _ (List.mem_of_getElem? hi)).1
    exact h.answer hi ⟨rfl, hg ▸ hw⟩
  · rename_i hi; split
    · exact h
    · exact h.answer hi trivial
  · rename_i hi; exact h.answer hi ⟨rfl, trivial⟩
  · exact h

theorem World.Ok.turn {fns : List Fn} (hF : Checked fns) {fuel : Nat} {W : World} (h : W.Ok fns) :
    ∀ a, (W.turn (fns.map (·.body)) fuel a).Ok fns
  | .run i => h.sweep.step hF i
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
    {f : Nat} {vs : List Val} {s : St} {go : Val → Out St}
    (ha : .ask (.spawn f vs) s go ∈ ((World.start (fns.map (·.body)) fuel p).steps (fns.map (·.body)) fuel order).tasks) :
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
theorem lock_waits {fns : List Stmt} {fuel : Nat} {W : World} {i k : Nat} {t : Ty} {s : St} {go : Val → Out St}
    (hi : W.tasks[i]? = some (.ask (.lock t k) s go)) (hk : (W.cells t)[k]? = some none) : W.step fns fuel i = W := by
  simp only [World.step, hi, hk]

/-- A locked mutex stays locked until a task unlocks it. -/
theorem locked_until_unlock {fns : List Stmt} {fuel : Nat} {W : World} {i k : Nat} {t : Ty}
    (hk : (W.cells t)[k]? = some none) : ((W.step fns fuel i).cells t)[k]? = some none ∨
      ∃ v s go, W.tasks[i]? = some (.ask (.unlock t k v) s go) := by
  have hlt : k < (W.cells t).length := (List.getElem?_eq_some_iff.mp hk).1
  unfold World.step
  split
  · rename_i u v s go _
    simp only [World.answer, World.put, World.know]
    split
    · rename_i h; subst h; rw [List.getElem?_append_left hlt]; exact .inl hk
    · exact .inl hk
  · rename_i u j s go _
    split
    · simp only [World.answer, World.put]
      split
      · rename_i h; subst h; rw [List.getElem?_set]; split
        · simp_all
        · exact .inl hk
      · exact .inl hk
    · exact .inl hk
  · rename_i u j v s go hi
    simp only [World.answer, World.put]
    split
    · rename_i h; subst h; rw [List.getElem?_set]; split
      · rename_i h; subst h; exact .inr ⟨v, s, go, hi⟩
      · exact .inl hk
    · exact .inl hk
  all_goals (repeat' split) <;> exact .inl hk

/-! ### Channels -/

/-- What was taken out, then what is still in it, and then what was left at the end, is what was put in. There is never more
in it than it has room for. Something is only left over after the last receiver, and then nothing is in it. -/
def Chan.Fair (c : Chan) : Prop :=
  c.got ++ c.queue ++ c.lost = c.sent ∧ c.queue.length ≤ c.cap ∧ if c.receivers then c.lost = [] else c.queue = []

theorem Chan.Fair.sweep {c : Chan} (h : c.Fair) (s r : Bool) : (c.sweep s r).Fair := by
  obtain ⟨h1, h2, h3⟩ := h
  cases hc : c.receivers <;> cases r <;> simp_all [Chan.Fair, Chan.sweep]

def World.Fair (W : World) : Prop := ∀ t c, c ∈ W.chans t → c.Fair

theorem World.Fair.setChan {W : World} (h : W.Fair) {t : Ty} {k : Nat} {c : Chan} (hc : c.Fair) : (W.setChan t k c).Fair := by
  intro u d hd
  simp only [World.setChan, World.putChans] at hd
  split at hd
  · rename_i hu; subst hu; exact (List.mem_or_eq_of_mem_set hd).elim (h u d) fun e => e ▸ hc
  · exact h u d hd

theorem World.Fair.sweep {W : World} (h : W.Fair) : W.sweep.Fair := by
  refine foldl_keeps (P := World.Fair) (fun W t h => foldl_keeps (P := World.Fair) (fun W k h => ?_) _ _
    (foldl_keeps (P := World.Fair) (fun W k h => ?_) _ _ h)) _ _ h
  · unfold World.sweepCell; split <;> exact h
  · unfold World.sweepChan; split
    · rename_i c hc; exact h.setChan ((h t c (List.mem_of_getElem? hc)).sweep _ _)
    · exact h

theorem World.Fair.step {fns : List Stmt} {fuel : Nat} {W : World} (h : W.Fair) (i : Nat) : (W.step fns fuel i).Fair := by
  unfold World.step
  split
  case h_5 t cap s go hi =>
    intro u d hd
    simp only [World.answer, World.putChans, World.know] at hd
    split at hd
    · rename_i hu; subst hu
      rcases List.mem_append.mp hd with hd | hd
      · exact h u d hd
      · cases List.mem_singleton.mp hd; exact ⟨rfl, Nat.zero_le _, rfl⟩
    · exact h u d hd
  case h_6 t k v u w s go hi =>
    split
    · rename_i c hc
      obtain ⟨h1, h2, h3⟩ := h t c (List.mem_of_getElem? hc)
      split
      · exact h
      · rename_i hr
        have hr : c.receivers = true := by simpa using hr
        rw [hr] at h3
        have h3 : c.lost = [] := h3
        split
        · rename_i hl
          refine h.setChan ⟨?_, by simp only [Chan.put, List.length_append, List.length_singleton]; omega, by simp [Chan.put, hr, h3]⟩
          simp only [Chan.put, h3, List.append_nil] at h1 ⊢; rw [← List.append_assoc, h1]
        · split <;> exact h
    · exact h
  case h_7 t k u w s go hi =>
    split
    · rename_i c hc
      obtain ⟨h1, h2, h3⟩ := h t c (List.mem_of_getElem? hc)
      split
      · rename_i v q e
        rw [e] at h1 h2 h3
        have hr : c.receivers = true := by cases hr : c.receivers <;> simp_all
        rw [hr] at h3
        exact h.setChan ⟨by simpa using h1, by simp only [List.length_cons] at h2 ⊢; omega, by simpa [hr] using h3⟩
      · split <;> exact h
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
    | run i => exact hs.sweep.step i
    | late i => exact hs.late i

/-- **In order, and nothing gets lost.** What tasks took out of a channel, then what is still in it, and then what was left
when the last receiver went away, is what was put in, in the same order. So each value is in one of these places, once. -/
theorem channels_keep_order {fns : List Stmt} {fuel : Nat} {p : Stmt} {order : List Turn} {t : Ty} {c : Chan}
    (hc : c ∈ ((World.start fns fuel p).steps fns fuel order).chans t) : c.got ++ c.queue ++ c.lost = c.sent :=
  (world_fair fns fuel p order t c hc).1

/-- While there is a receiver, nothing is left over: what was put in was taken out, or it is still there. -/
theorem nothing_left {fns : List Stmt} {fuel : Nat} {p : Stmt} {order : List Turn} {t : Ty} {c : Chan}
    (hc : c ∈ ((World.start fns fuel p).steps fns fuel order).chans t) (hr : c.receivers = true) : c.got ++ c.queue = c.sent := by
  obtain ⟨h1, _, h3⟩ := world_fair fns fuel p order t c hc
  rw [hr] at h3
  have h3 : c.lost = [] := h3
  simpa [h3] using h1

/-- A channel never has more values in it than it has room for. -/
theorem channels_have_room {fns : List Stmt} {fuel : Nat} {p : Stmt} {order : List Turn} {t : Ty} {c : Chan}
    (hc : c ∈ ((World.start fns fuel p).steps fns fuel order).chans t) : c.queue.length ≤ c.cap :=
  (world_fair fns fuel p order t c hc).2.1

variable {fns : List Stmt} {fuel : Nat} {W : World} {i k : Nat} {t : Ty} {c : Chan} {s : St} {go : Val → Out St}

/-- A task that puts something in a full channel waits, also if it has a time limit that isn't over yet. -/
theorem send_waits {v : Val} {u : Ty} {w : Wait} (hi : W.tasks[i]? = some (.ask (.send t k v u w) s go)) (hc : (W.chans t)[k]? = some c)
    (hs : c.receivers = true) (hl : c.cap ≤ c.queue.length) (hw : w ≠ .no) : W.step fns fuel i = W := by
  simp only [World.step, hi, hc, hs, Bool.not_true, Bool.false_eq_true, ite_false, hw]
  rw [ite_eq_right (by omega)]

/-- A task that takes something out of an empty channel waits. -/
theorem recv_waits {u : Ty} {w : Wait} (hi : W.tasks[i]? = some (.ask (.recv t k u w) s go)) (hc : (W.chans t)[k]? = some c)
    (hs : c.senders = true) (hq : c.queue = []) (hw : w ≠ .no) : W.step fns fuel i = W := by
  simp only [World.step, hi, hc, hs, hq, Bool.not_true, Bool.false_eq_true, false_or, hw, ite_false]

/-- **It comes back.** Without a receiver, nothing can be sent. The task goes on at once, and has the value again. -/
theorem send_back {v : Val} {u : Ty} {w : Wait} (hi : W.tasks[i]? = some (.ask (.send t k v u w) s go))
    (hc : (W.chans t)[k]? = some c) (hs : c.receivers = false) : W.step fns fuel i = W.answer i (.inr .int v) go := by
  simp only [World.step, hi, hc, hs, Bool.not_false, ite_true]

/-- `try_send` doesn't wait for room, and the value comes back too. -/
theorem full_back {v : Val} {u : Ty} (hi : W.tasks[i]? = some (.ask (.send t k v u .no) s go))
    (hc : (W.chans t)[k]? = some c) (hl : c.cap ≤ c.queue.length) : W.step fns fuel i = W.answer i (.inr .int v) go := by
  have : ¬ c.queue.length < c.cap := by omega
  simp only [World.step, hi, hc, this, ite_false, ite_true, ite_self]

/-- The same when the time of `send_timeout` is over. -/
theorem late_back {v : Val} {u : Ty} (hi : W.tasks[i]? = some (.ask (.send t k v u .limit) s go)) :
    W.late i = W.answer i (.inr .int v) go := by
  simp only [World.late, hi]

/-- Without a sender, nobody waits for an empty channel: the task gets `none`. -/
theorem recv_ends {u : Ty} {w : Wait} (hi : W.tasks[i]? = some (.ask (.recv t k u w) s go)) (hc : (W.chans t)[k]? = some c)
    (hs : c.senders = false) (hq : c.queue = []) : W.step fns fuel i = W.answer i (.inl u (.int 0)) go := by
  simp only [World.step, hi, hc, hs, hq, Bool.not_false, true_or, ite_true]

/-- A task that is over has no end of a channel any more, and nothing else. That is so after a crash too. -/
theorem over_has_nothing {r : Out St} (h : r.over = true) (p : Val → Bool) : r.has p = false := by
  cases r <;> first | rfl | cases h

theorem getElem?_set_self' {α} {l : List α} {k : Nat} {a b : α} (h : l[k]? = some a) : (l.set k b)[k]? = some b := by
  rw [List.getElem?_set, ite_eq_left rfl, ite_eq_left (List.getElem?_eq_some_iff.mp h).1]

theorem chans_setChan {c d : Chan} (hc : (W.chans t)[k]? = some c) : ((W.setChan t k d).chans t)[k]? = some d := by
  simp only [World.setChan, World.putChans, ite_true]; exact getElem?_set_self' hc

/-- When no task has a sender of channel `k` any more, and none is in a mutex or on its way in a channel, the next look at the
channel sees that. What is in it stays there. -/
theorem last_sender (hc : (W.chans t)[k]? = some c) (h : W.has (isEnd .sender t k) = false) :
    ∃ d, ((W.sweepChan t k).chans t)[k]? = some d ∧ d.senders = false ∧ (W.has (isEnd .receiver t k) = true → c.receivers = true → d.queue = c.queue) := by
  simp only [World.sweepChan, hc]
  exact ⟨_, chans_setChan hc, by simp [Chan.sweep, h], fun h1 h2 => by simp [Chan.sweep, h1, h2]⟩

/-- The same for the receivers. Then nothing stays in the channel: what is left goes away, once. -/
theorem last_receiver (hc : (W.chans t)[k]? = some c) (h : W.has (isEnd .receiver t k) = false) :
    ∃ d, ((W.sweepChan t k).chans t)[k]? = some d ∧ d.receivers = false ∧ d.queue = [] ∧ d.lost = c.lost ++ c.queue := by
  simp only [World.sweepChan, hc]
  exact ⟨_, chans_setChan hc, by simp [Chan.sweep, h], by simp [Chan.sweep, h], by simp [Chan.sweep, h]⟩

/-- Every channel of `W` is still there in `V`, and a side that was gone is gone there too. -/
def World.Before (W V : World) : Prop := ∀ (t : Ty) (k : Nat) (c : Chan), (W.chans t)[k]? = some c →
  ∃ d, (V.chans t)[k]? = some d ∧ (c.senders = false → d.senders = false) ∧ (c.receivers = false → d.receivers = false)

theorem World.Before.refl (W : World) : W.Before W := fun _ _ c h => ⟨c, h, id, id⟩

theorem World.Before.trans {W V U : World} (h : W.Before V) (h' : V.Before U) : W.Before U := fun t k c hc => by
  obtain ⟨d, hd, h1, h2⟩ := h t k c hc
  obtain ⟨e, he, h3, h4⟩ := h' t k d hd
  exact ⟨e, he, h3 ∘ h1, h4 ∘ h2⟩

theorem World.Before.setChan {d : Chan} (hc : (W.chans t)[k]? = some c)
    (h1 : c.senders = false → d.senders = false) (h2 : c.receivers = false → d.receivers = false) : W.Before (W.setChan t k d) := by
  intro u j e he
  simp only [World.setChan, World.putChans]
  split
  · rename_i hu; subst hu
    by_cases hj : k = j
    · subst hj
      cases hc.symm.trans he
      exact ⟨d, getElem?_set_self' hc, h1, h2⟩
    · exact ⟨e, by rw [List.getElem?_set, ite_eq_right hj]; exact he, id, id⟩
  · exact ⟨e, he, id, id⟩

theorem World.Before.sweep (W : World) : W.Before W.sweep := by
  refine foldl_keeps (P := W.Before) (fun V t h => foldl_keeps (P := W.Before) (fun V k h => h.trans ?_) _ _
    (foldl_keeps (P := W.Before) (fun V k h => h.trans ?_) _ _ h)) _ _ (.refl W)
  · unfold World.sweepCell; split <;> exact .refl _
  · unfold World.sweepChan; split
    · rename_i c hc; exact .setChan hc (fun h => by simp [Chan.sweep, h]) fun h => by simp [Chan.sweep, h]
    · exact .refl _

theorem World.Before.step (W : World) : W.Before (W.step fns fuel i) := by
  unfold World.step
  split
  case h_5 t cap s go hi =>
    intro u j e he
    simp only [World.answer, World.putChans, World.know]
    split
    · rename_i hu; subst hu
      exact ⟨e, by rw [List.getElem?_append_left (List.getElem?_eq_some_iff.mp he).1]; exact he, id, id⟩
    · exact ⟨e, he, id, id⟩
  case h_6 t k v u w s go hi =>
    split
    · rename_i c hc
      split
      · exact .refl W
      · split
        · exact World.Before.setChan hc id id
        · split <;> exact .refl W
    · exact .refl W
  case h_7 t k u w s go hi =>
    split
    · rename_i c hc
      split
      · exact World.Before.setChan hc id id
      · split <;> exact .refl W
    · exact .refl W
  all_goals (repeat' split) <;> exact .refl W

/-- **For good.** Once a channel has no sender, it never has one again, and the same goes for its receivers. -/
theorem gone_stays (order : List Turn) : W.Before (W.steps fns fuel order) := by
  unfold World.steps
  induction order generalizing W with
  | nil => exact .refl W
  | cons a order ih =>
    refine .trans ?_ ih
    cases a with
    | run i => exact (World.Before.sweep W).trans (.step _)
    | late i =>
      show W.Before (W.late i)
      unfold World.late
      (repeat' split) <;> exact fun _ _ c h => ⟨c, h, id, id⟩

/-- `wait_all` waits while another task still runs. -/
theorem waitAll_waits {j : Nat} {r : Out St} {w : Wait} (hi : W.tasks[0]? = some (.ask (.waitAll w) s go)) (hj : W.tasks[j]? = some r)
    (hr : r.over = false) (hij : j ≠ 0) (hw : w ≠ .no) : W.step fns fuel 0 = W := by
  have : W.alone 0 = false := by
    refine List.all_eq_false.mpr ⟨j, List.mem_range.mpr (List.getElem?_eq_some_iff.mp hj).1, ?_⟩
    simp [hj, hr, hij]
  simp only [World.step, hi, this, Bool.false_eq_true, ite_false, hw, ne_eq, not_true_eq_false]

/-- It goes on when all other tasks are over. -/
theorem waitAll_ends {w : Wait} (hi : W.tasks[0]? = some (.ask (.waitAll w) s go))
    (ho : ∀ (j : Nat) (r : Out St), W.tasks[j]? = some r → j ≠ 0 → r.over = true) : W.step fns fuel 0 = W.answer 0 (.int 1) go := by
  have : W.alone 0 = true := by
    refine List.all_eq_true.mpr fun j hj => ?_
    have hj := List.mem_range.mp hj
    by_cases h : j = 0
    · simp [h]
    · simp [List.getElem?_eq_getElem hj, ho j _ (List.getElem?_eq_getElem hj) h]
  simp only [World.step, hi, this, ite_true, ne_eq, not_true_eq_false, ite_false]

/-- Only the main program can wait for all tasks. Another task that tries it stops. -/
theorem waitAll_stops {w : Wait} (hi : W.tasks[i]? = some (.ask (.waitAll w) s go)) (h : i ≠ 0) :
    W.step fns fuel i = { W with tasks := W.tasks.set i .stop } := by
  simp only [World.step, hi, ne_eq, h, not_false_eq_true, ite_true]

/-- What is still in a channel can be taken out, also after the last sender is gone. -/
theorem recv_gives {u : Ty} {w : Wait} {v : Val} {q : List Val} (hi : W.tasks[i]? = some (.ask (.recv t k u w) s go))
    (hc : (W.chans t)[k]? = some c) (hq : c.queue = v :: q) :
    W.step fns fuel i = (W.setChan t k { c with queue := q, got := c.got ++ [v] }).answer i (.inr .int v) go := by
  simp only [World.step, hi, hc, hq]

end Kraken
