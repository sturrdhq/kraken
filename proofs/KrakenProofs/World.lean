import KrakenProofs.Lang
/-!
# Many tasks at once

`exec` runs one task. This file runs all of them, in any order, and answers what they ask for. Each task has its
own variables and its own memory. A mutex that several tasks can reach isn't in any of them: what is in it belongs to
the `World`, until a task locks it.
-/

namespace Kraken

/-- Make a variable for each argument, in the new task's own memory. -/
def St.args : List Val → St → St
  | [], s => s
  | v :: vs, s => St.args vs ((s.recv v).2.declare (s.recv v).1)

/-- What a new task does: call function `f`, and then free everything. -/
def startTask (fns : List Stmt) (fuel f : Nat) (vs : List Val) : Out St :=
  (exec fns fuel (.call f (List.range vs.length)) (St.args vs .init)).done.bind (St.leave 0)

structure World where
  /-- The mutexes with a value of each type in them. `none` means that it is locked. -/
  cells : Ty → List (Option Val)
  /-- The rest of what each task will do. -/
  tasks : List (Out St)

def World.put (W : World) (t : Ty) (l : List (Option Val)) : World :=
  { W with cells := fun u => if u = t then l else W.cells u }

/-- Task `i` gets the answer `a`. -/
def World.answer (W : World) (i : Nat) (a : Val) (go : Val → Out St) : World :=
  { W with tasks := W.tasks.set i (go a) }

/-- Answer task `i`'s question, and run it up to the next one. If it has to wait, or has finished, nothing happens. -/
def World.step (fns : List Stmt) (fuel : Nat) (W : World) (i : Nat) : World :=
  match W.tasks[i]? with
  | some (.ask (.cell t v) go) => (W.put t (W.cells t ++ [some v])).answer i (.cell t (W.cells t).length) go
  | some (.ask (.lock t k) go) =>
    match (W.cells t)[k]? with
    | some (some v) => (W.put t ((W.cells t).set k none)).answer i v go
    | _ => W
  | some (.ask (.unlock t k v) go) => (W.put t ((W.cells t).set k (some v))).answer i (.int 0) go
  | some (.ask (.spawn f vs) go) =>
    let W := W.answer i (.int 0) go
    { W with tasks := W.tasks ++ [startTask fns fuel f vs] }
  | _ => W

/-- Run the tasks in the order of this list. -/
def World.steps (fns : List Stmt) (fuel : Nat) (W : World) (order : List Nat) : World :=
  order.foldl (World.step fns fuel) W

/-- The start of a program: no mutexes, and one task that runs `p`. -/
def World.start (fns : List Stmt) (fuel : Nat) (p : Stmt) : World := ⟨fun _ => [], [run fns fuel p]⟩

end Kraken
