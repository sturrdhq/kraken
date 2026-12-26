import KrakenProofs.Lang
/-!
# Many tasks at once

`exec` runs one task. This file runs all of them, in any order, and answers what they ask for. Each task has its
own variables and its own memory. A mutex that several tasks can reach isn't in any of them: what is in it belongs to
the `World`, until a task locks it. What is in a channel belongs to the `World` too, until a task takes it out.

A channel has two ends, and a task can give each of them to another task. The `World` looks which ends are still there: a
task that is over has none, whether it has finished or crashed. When the last sender is gone, the receivers get what is
left, and then `none`. When the last receiver is gone, what is left goes away, and every send gets its value back.
-/

namespace Kraken

/-- Make a variable for each argument, in the new task's own memory. -/
def St.args : List Val → St → St
  | [], s => s
  | v :: vs, s => St.args vs ((s.recv v).2.declare (s.recv v).1)

/-- What a new task does: call function `f`, and then free everything. -/
def startTask (fns : List Stmt) (fuel f : Nat) (vs : List Val) : Out St :=
  (exec fns fuel (.call f (List.range vs.length)) (St.args vs .init)).done.bind (St.leave 0)

structure Chan where
  /-- How many values it has room for. -/
  cap : Nat
  /-- What is in it now, the oldest value first. -/
  queue : List Val := []
  /-- Is there still a sender, and is there still a receiver? Once one of these is `false`, it stays so. -/
  senders : Bool := true
  receivers : Bool := true
  /-- What was left when the last receiver went away. In Kraken, these values close then. -/
  lost : List Val := []
  /-- All values that were ever put in, and all that were taken out, the oldest first. Nothing depends on these two. They
  are here to say what a channel does. -/
  sent : List Val := []
  got : List Val := []

def Chan.put (c : Chan) (v : Val) : Chan := { c with queue := c.queue ++ [v], sent := c.sent ++ [v] }

/-- `s` and `r` say whether there is still a sender and a receiver. -/
def Chan.sweep (c : Chan) (s r : Bool) : Chan :=
  { c with
    senders := c.senders && s
    receivers := c.receivers && r
    queue := if c.receivers && r then c.queue else []
    lost := if c.receivers && r then c.lost else c.lost ++ c.queue }

structure World where
  /-- The mutexes with a value of each type in them. `none` means that it is locked. -/
  cells : Ty → List (Option Val)
  /-- The channels for values of each type. -/
  chans : Ty → List Chan
  /-- The rest of what each task will do. -/
  tasks : List (Out St)
  /-- The types that have a mutex or a channel. -/
  types : List Ty := []
  /-- The mutexes that no task can reach any more. In Kraken, what is in them has closed. Here it stays in `cells`, but it
  doesn't count any more. -/
  dead : List (Ty × Nat) := []

def World.put (W : World) (t : Ty) (l : List (Option Val)) : World :=
  { W with cells := fun u => if u = t then l else W.cells u }

def World.putChans (W : World) (t : Ty) (l : List Chan) : World :=
  { W with chans := fun u => if u = t then l else W.chans u }

/-- Channel `k` is `c` now. -/
def World.setChan (W : World) (t : Ty) (k : Nat) (c : Chan) : World := W.putChans t ((W.chans t).set k c)

/-- This task has finished, or it has stopped. -/
def _root_.Kraken.Out.over {α} : Out α → Bool
  | .ask _ _ _ => false
  | _ => true

/-! ## Which ends are still there -/

/-- What a task gives away with this question. -/
def _root_.Kraken.Event.gives : Event → List Val
  | .cell _ v | .unlock _ _ v | .send _ _ v _ _ => [v]
  | .spawn _ vs => vs
  | _ => []

/-- A task that waits has a value like this in one of its variables, or gives one away. A task that is over has nothing. -/
def _root_.Kraken.Out.has (p : Val → Bool) : Out St → Bool
  | .ask e s _ => (List.range s.n).any (fun x => (s.vals x).any p) || e.gives.any (·.any p)
  | _ => false

/-- There is such a value in a task, in a mutex or in a channel. -/
def World.has (W : World) (p : Val → Bool) : Bool :=
  W.tasks.any (·.has p) || W.types.any fun t =>
    (W.cells t).zipIdx.any (fun | (some v, k) => (t, k) ∉ W.dead && v.any p | _ => false) ||
      (W.chans t).any fun c => c.queue.any (·.any p)

/-- This end of channel `k`. -/
def isEnd (e : End) (t : Ty) (k : Nat) : Val → Bool
  | .chan e' t' k' => e' = e && t' = t && k' = k
  | _ => false

def isCell (t : Ty) (k : Nat) : Val → Bool
  | .cell t' k' => t' = t && k' = k
  | _ => false

/-- Look which ends of channel `k` are gone. -/
def World.sweepChan (W : World) (t : Ty) (k : Nat) : World :=
  match (W.chans t)[k]? with
  | some c => W.setChan t k (c.sweep (W.has (isEnd .sender t k)) (W.has (isEnd .receiver t k)))
  | none => W

/-- What is in a mutex goes away with the last task that can reach it. There could be an end of a channel in it. -/
def World.sweepCell (W : World) (t : Ty) (k : Nat) : World :=
  if W.has (isCell t k) || (t, k) ∈ W.dead then W else { W with dead := (t, k) :: W.dead }

/-- Look at every channel and every mutex. What goes away here can have the last end of another channel in it, which counts
when the next task gets its turn. -/
def World.sweep (W : World) : World :=
  W.types.foldl (fun W t => (List.range (W.cells t).length).foldl (·.sweepCell t ·)
    ((List.range (W.chans t).length).foldl (·.sweepChan t ·) W)) W

/-- There is a mutex or a channel for this type now. -/
def World.know (W : World) (t : Ty) : World := { W with types := if t ∈ W.types then W.types else t :: W.types }

/-! ## One step -/

/-- All tasks but `i` are over. -/
def World.alone (W : World) (i : Nat) : Bool :=
  (List.range W.tasks.length).all fun j => j == i || (W.tasks[j]?.map Out.over).getD true

/-- Task `i` gets the answer `a`. -/
def World.answer (W : World) (i : Nat) (a : Val) (go : Val → Out St) : World :=
  { W with tasks := W.tasks.set i (go a) }

/-- Answer task `i`'s question, and run it up to the next one. If it has to wait, or has finished, nothing happens. -/
def World.step (fns : List Stmt) (fuel : Nat) (W : World) (i : Nat) : World :=
  match W.tasks[i]? with
  | some (.ask (.cell t v) _ go) => ((W.know t).put t (W.cells t ++ [some v])).answer i (.cell t (W.cells t).length) go
  | some (.ask (.lock t k) _ go) =>
    match (W.cells t)[k]? with
    | some (some v) => (W.put t ((W.cells t).set k none)).answer i v go
    | _ => W
  | some (.ask (.unlock t k v) _ go) => (W.put t ((W.cells t).set k (some v))).answer i (.int 0) go
  | some (.ask (.spawn f vs) _ go) =>
    let W := W.answer i (.int 0) go
    { W with tasks := W.tasks ++ [startTask fns fuel f vs] }
  | some (.ask (.chan t cap) _ go) =>
    let k := (W.chans t).length
    ((W.know t).putChans t (W.chans t ++ [{ cap }])).answer i (.pr (.chan .sender t k) (.chan .receiver t k)) go
  | some (.ask (.send t k v u w) _ go) =>
    match (W.chans t)[k]? with
    | some c =>
      if !c.receivers then W.answer i (.inr .int v) go
      else if c.queue.length < c.cap then (W.setChan t k (c.put v)).answer i (.inl u (.int 0)) go
      else if w = .no then W.answer i (.inr .int v) go
      else W
    | none => W
  | some (.ask (.recv t k u w) _ go) =>
    match (W.chans t)[k]? with
    | some c =>
      match c.queue with
      | v :: q => (W.setChan t k { c with queue := q, got := c.got ++ [v] }).answer i (.inr .int v) go
      | [] => if !c.senders ∨ w = .no then W.answer i (.inl u (.int 0)) go else W
    | none => W
  | some (.ask (.ended t k) _ go) =>
    match (W.chans t)[k]? with
    | some c => W.answer i (.int (if !c.senders && c.queue.isEmpty then 1 else 0)) go
    | none => W
  -- Only the main program can wait for all tasks. Another task that tries it stops.
  | some (.ask (.waitAll w) _ go) =>
    if i ≠ 0 then { W with tasks := W.tasks.set i .stop } else
    if W.alone i then W.answer i (.int 1) go else if w = .no then W.answer i (.int 0) go else W
  | _ => W

/-- If task `i` waits with a time limit, the limit is over now, and the task goes on. -/
def World.late (W : World) (i : Nat) : World :=
  match W.tasks[i]? with
  | some (.ask (.send _ _ v _ .limit) _ go) => W.answer i (.inr .int v) go
  -- Another task doesn't get an answer here either. It stops with its next step.
  | some (.ask (.waitAll .limit) _ go) => if i ≠ 0 then W else W.answer i (.int 0) go
  | some (.ask (.recv _ _ u .limit) _ go) => W.answer i (.inl u (.int 0)) go
  | _ => W

/-- What happens next: a task can go on, or its time limit is over. -/
inductive Turn
  | run (i : Nat)
  | late (i : Nat)
  deriving DecidableEq, Repr

instance (i : Nat) : OfNat Turn i := ⟨.run i⟩

def World.turn (fns : List Stmt) (fuel : Nat) (W : World) : Turn → World
  | .run i => W.sweep.step fns fuel i
  | .late i => W.late i

/-- Run the tasks in the order of this list. -/
def World.steps (fns : List Stmt) (fuel : Nat) (W : World) (order : List Turn) : World :=
  order.foldl (World.turn fns fuel) W

/-- The start of a program: no mutexes, no channels, and one task that runs `p`. -/
def World.start (fns : List Stmt) (fuel : Nat) (p : Stmt) : World := ⟨fun _ => [], fun _ => [], [run fns fuel p], [], []⟩

end Kraken
