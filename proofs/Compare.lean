import KrakenProofs.Auto
import KrakenProofs.World
/-!
Reads one program per line in a simple text form, and prints whether the proven checker accepts it
what happens when it runs, and which functions closed a value, in order. `Auto` puts in the closing first.
`compare/compare.py` uses this to test the real compiler.
-/

open Kraken

abbrev P := StateT (List String) Option

def word : P String := fun l => match l with | [] => none | a :: l => some (a, l)
def nat : P Nat := do let w ← word; w.toNat?
def int : P Int := do let w ← word; w.toInt?
def flag : P Bool := do return (← nat) != 0

partial def ty : P Ty := do
  match ← word with
  | "i" => return .int
  | "o" => return .own (← ty)
  | "p" => return .pair (← ty) (← ty)
  | "r" => return .ref false (← ty)
  | "m" => return .ref true (← ty)
  | "s" => return .sum (← ty) (← ty)
  | "b" => return .box (← ty)
  | "n" => return .name (← nat)
  | "d" => return .due (← nat)
  | "f" => return .fn (← nat)
  | "x" => return .cell (← ty)
  | "h" => return .shared (← ty)
  | "cs" => return .chan .sender (← ty)
  | "cr" => return .chan .receiver (← ty)
  | _ => failure

def many {α} (p : P α) : P (List α) := do (List.replicate (← nat) ()).mapM fun _ => p

def step : P Step := do
  match ← word with
  | "a" => return .fst
  | "b" => return .snd
  | "*" => return .go
  | "i" => return .inn
  | "l" => return .inl
  | "r" => return .inr
  | "h" => return .hd
  | _ => failure

def place : P Place := do return ⟨← nat, ← many step⟩

def wait : P Wait := do
  match ← word with
  | "no" => return .no
  | "limit" => return .limit
  | "long" => return .long
  | _ => failure

def rhs : P Rhs := do
  match ← word with
  | "int" => return .int (← int)
  | "add" => return .add (← nat) (← nat)
  | "new" => return .new (← ty)
  | "move" => return .move (← nat)
  | "copy" => return .copy (← place)
  | "clone" => return .clone (← place)
  | "borrow" => return .borrow (← flag) (← ty) (← place)
  | "item" => return .item (← flag) (← ty) (← place) (← nat)
  | "all" => return .all (← flag) (← ty) (← place)
  | "slice" => return .slice (← nat) (← nat) (← nat)
  | "pop" => return .pop (← place)
  | "pull" => return .pull (← place) (← nat)
  | "len" => return .len (← place)
  | "eq" => return .eq (← place) (← place)
  | "pair" => return .pair (← nat) (← nat)
  | "take" => return .take (← ty) (← place)
  | "inl" => return .inl (← ty) (← nat)
  | "inr" => return .inr (← ty) (← nat)
  | "box" => return .box (← ty) (← nat)
  | "unbox" => return .unbox (← nat)
  | "due" => return .due (← nat)
  | "fn" => return .fn (← nat) (← nat)
  | "recast" => return .recast (← nat) (← nat)
  | "cell" => return .cell (← ty) (← nat)
  | "lock" => return .lock (← place)
  | "shared" => return .shared (← ty) (← nat)
  | "share" => return .share (← place)
  | "chan" => return .chan (← ty) (← nat)
  | "send" => return .send (← wait) (← ty) (← place) (← nat)
  | "recv" => return .recv (← wait) (← ty) (← place)
  | "ended" => return .ended (← place)
  | "waitall" => return .waitAll (← wait)
  | _ => failure

partial def stmt : P Stmt := do
  match ← word with
  | "skip" => return .skip
  | ";" => return .seq (← stmt) (← stmt)
  | "let" => return .letv (← rhs)
  | "decl" => return .decl (← ty)
  | "assign" => return .assign (← nat) (← nat)
  | "store" => return .store (← place) (← nat)
  | "push" => return .push (← place) (← nat)
  | "swap" => return .swap (← place) (← nat)
  | "first" => return .first (← nat) (← stmt) (← stmt)
  | "block" => return .block (← stmt)
  | "if" => return .ite (← nat) (← stmt) (← stmt)
  | "while" => return .while (← nat) (← stmt)
  | "call" => return .call (← nat) (← many nat)
  | "callv" => return .callv (← nat) (← many nat)
  | "split" => return .split (← nat)
  | "when" => return .when (← nat) (← stmt) (← stmt)
  | "peek" => return .peek (← flag) (← ty) (← ty) (← place) (← stmt) (← stmt)
  | "scope" => return .scope (← stmt)
  | "exit" => return .exit (← nat)
  | "stop" => return .stop
  | "close" => return .close (← nat) (← nat)
  | "unlock" => return .unlock (← place) (← nat)
  | "spawn" => return .spawn (← nat) (← many nat)
  | _ => failure

def spot : P Spot := do return ⟨← nat, ← many step, ← flag, ← flag, ← flag, ← flag, ← many step⟩

def info : P Info := do return ⟨← ty, ← flag, ← many spot, ← flag, [], false⟩

def fn : P Fn := do return ⟨← many info, ← info, ← many info, ← stmt⟩

section
variable [Defs]

/-- The first statement that isn't accepted. -/
def firstBad (fns : List Fn) (G Γ : Env) : Stmt → Option String
  | .seq a b => match check fns G Γ a with
    | none => firstBad fns G Γ a
    | some (Γ, _) => firstBad fns G Γ b
  | .block b | .scope b | .given _ b => if (check fns G Γ b).isNone then firstBad fns G Γ b else some "at the end of a scope"
  | .ite c a b => do
    let Γ ← checkInt G Γ c
    match check fns G Γ (.block a), check fns G Γ (.block b) with
    | none, _ => firstBad fns G Γ a
    | _, none => firstBad fns G Γ b
    | _, _ => some "the two branches don't fit together"
  | s => match check fns G Γ s with
    | some _ => none
    | none => some (((toString (repr s)).take 700).toString)

/-- The first function that isn't accepted, or what is wrong in the main program. -/
def why (fns : List Fn) (p : Stmt) : String :=
  match fns.zipIdx.find? fun f => !checkFn fns f.1 with
  | some (f, k) => s!"function {k}: " ++ (firstBad fns f.ghosts (f.ghosts ++ f.frame) (f.body.shift f.ghosts.length)).getD
      "the signature doesn't match"
  | none => match Defs.pairs.find? fun p => !(match fns[p.1]?, fns[p.2]? with | some F, some S => fits S F | _, _ => false) with
    | some (f, n) => s!"function {f} doesn't fit in type {n}"
    | none => (firstBad fns [] [] p).getD "at the end of a scope"

end

/-- The same world, faster to run. Each change of a variable or a channel puts one more function around the others, and
reading goes through all of them. Here they become tables again. What a task holds only matters for the question which
ends are still there. The arrays have to be made here: in a function that gives a function, each read would make them
again. -/
def Kraken.World.tidy (W : World) : World :=
  let cells := W.types.map fun t => (t, W.cells t)
  let chans := W.types.map fun t => (t, W.chans t)
  let tasks := W.tasks.map fun
    | .ask e s go =>
      let vals := (Array.range s.n).map s.vals
      .ask e { s with vals := fun x => vals.getD x .moved } go
    | r => r
  { W with
    cells := fun t => ((cells.find? (·.1 = t)).map (·.2)).getD []
    chans := fun t => ((chans.find? (·.1 = t)).map (·.2)).getD []
    tasks }

/-- Give every task a turn, over and over, until all are over. In every eighth round, the time limits run out. After `n`
rounds, the tasks that are left wait for each other. -/
def finish (fns : List Stmt) : Nat → World → World
  | 0, W => W
  | n + 1, W => if W.tasks.all (·.over) then W else
    -- The same as `W.steps`, but tidy after each turn.
    finish fns n (((List.range W.tasks.length).map (if n % 8 = 0 then .late else .run)).foldl (fun W t => (W.turn fns 2000 t).tidy) W)

/-- What happens in the main program, and what closed there. A fault or a leak counts in any task. -/
def result (fns : List Fn) (p : Stmt) : String :=
  let fns := fns.map (·.body)
  let ends := (finish fns 300 (World.start fns 2000 p)).tasks
  if ends.any fun | .fault => true | _ => false then "fault" else
  if ends.any fun | .ok s => (List.range s.next).any s.mem | _ => false then "leak" else
  match ends.headD .stop with
  | .ok s => "clean " ++ ",".intercalate (s.log.reverse.map toString)
  | .left _ _ => "left"
  | .stop => "stop"
  | .fault => "fault"
  | .timeout => "timeout"
  | .ask _ _ _ => "waits"

partial def loop (h : IO.FS.Stream) : IO Unit := do
  let l ← h.getLine
  if l.isEmpty then return
  let ws := (l.splitOn " ").map (fun w => (w.trimAscii).toString) |>.filter (· ≠ "")
  match (do return (← many ty, ← many (do return (← nat, ← nat)), ← many nat, ← many fn, ← stmt) :
      P (List Ty × List (Nat × Nat) × List Nat × List Fn × Stmt)) ws with
  | some ((types, pairs, ends, plain, q), []) =>
    let _ : Defs := .of types pairs
    let fns := autoFns ends plain
    let p := autoMain ends plain q
    let ok := accepts fns p
    let why := if ok then "" else (why fns p).replace "\n" " "
    IO.println s!"{if ok then "accept" else "reject"} {result fns p} {why}"
  | _ => IO.println "unreadable"
  loop h

def main : IO Unit := do loop (← IO.getStdin)
