import KrakenProofs.Closing
/-!
# Programs with channels

`Channel[T]` is a queue that several tasks can reach. It has two ends. `s.send(v)` moves `v` into it, where `s` is a
`Sender[T]`, and `r.recv()` moves the oldest value out, where `r` is a `Receiver[T]`. So only one task has a value at any
time, and it can't have pointers in it. When the last sender is gone, the receivers get what is left, and then `none`. When
the last receiver is gone, a value that is sent comes back. What these programs show about all programs is proven in
`Tasks.lean`. Every program here is run with its tasks in different orders.
-/

namespace Kraken.Examples.Channels
open Stmt Rhs

/-- `let c = Channel[[int]].new(cap); let s = c.sender; let r = c.receiver; let v = []; let one = 1`, in variables 2 to 5 -/
def ch (cap : Int) : List Stmt := [letv (int cap), letv (chan str 0), split 1, letv (new .int), letv (int 1)]
/-- `s.send(v)`, which gives the value back if it can't be sent, and `r.recv()` -/
def put (w : Wait) (y : Nat) : Stmt := letv (send w str (var 2 []) y)
def got (w : Wait) : Stmt := letv (recv w str (var 3 []))
/-- The end of variable `x`: it moves into a block. For an end of a channel, this is `x.close()`. -/
def gone (x : Nat) : Stmt := block (letv (move x))
/-- The program is accepted, and ends like this in every order. -/
def allT (fns : List Fn) (l : List Stmt) (r : Result) : Bool := accepts fns (prog l) && orders.all fun o => runAll fns l o == r

-- v.push(1); s.send(v); when r.recv() { none {} some(x) { x.push(1) } }
#guard goodT [] (ch 2 ++ [push (var 4 []) 5, put .long 4, got .long, when 7 skip (prog [letv (int 1), push (var 8 []) 9])])
-- What is still in a channel at the end isn't in any task
#guard goodT [] (ch 2 ++ [put .long 4])
-- s.send(v); v.len()
#guard badT [] (ch 2 ++ [put .long 4, letv (len (var 4 []))]) .fault
-- let p = &v; s.send(v); p.len()
#guard badT [] (ch 2 ++ [letv (borrow false str (var 4 [])), put .long 4, letv (len (deref 6 []))]) .fault

/-! ### One side is gone -/

-- r.close(); s.send(v): this doesn't wait, and `v` is gone also here. The value that comes back is another one.
#guard goodT [] (ch 1 ++ [gone 3, put .long 4])
#guard badT [] (ch 1 ++ [gone 3, put .long 4, letv (len (var 4 []))]) .fault
/-- `s.try_send(v) else .. { let x = e.value(); x.push(1) }`: this ends the program if the value was sent. -/
def back (n : Nat) : Stmt := when n stop (prog [letv (int 1), push (var (n + 1) []) (n + 2)])
#guard allT [] (ch 1 ++ [gone 3, put .long 4, back 6]) .clean && allT [] (ch 1 ++ [put .long 4, back 6]) .stop
-- s.close(); r.recv(): `none`, without waiting
#guard goodT [] (ch 1 ++ [gone 2, got .long, when 6 skip stop])
-- s.send(v); s.close(); r.recv(); r.recv(): first what is still in it, then `none`
def last : List Stmt := ch 1 ++ [put .long 4, gone 2, got .long, when 7 stop (prog []), got .long, when 8 skip stop]
#guard goodT [] last
-- While there is another sender, it waits: let s2 = s.clone_handle(); s.close(); r.recv()
#guard allT [] (ch 1 ++ [letv (share (var 2 [])), gone 2, got .long]) .waits
#guard goodT [] (ch 1 ++ [letv (share (var 2 [])), gone 2, gone 6, got .long, when 7 skip stop])
-- The same for receivers
#guard allT [] (ch 1 ++ [put .long 4, letv (share (var 3 [])), gone 3, letv (new .int), put .long 8]) .waits
#guard goodT [] (ch 1 ++ [put .long 4, letv (share (var 3 [])), gone 3, gone 7, letv (new .int), put .long 8, back 9])
-- r.has_ended()
def isOne (n : Nat) (yes no : Stmt) : Stmt := ite n yes no
#guard goodT [] (ch 1 ++ [letv (ended (var 3 [])), isOne 6 stop skip, gone 2, letv (ended (var 3 [])), isOne 7 skip stop])
#guard goodT [] (ch 1 ++ [put .long 4, gone 2, letv (ended (var 3 [])), isOne 7 stop skip, got .long, letv (ended (var 3 [])), isOne 9 skip stop])
-- The wrong end: r.send(v), s.recv(), s.has_ended()
#guard badT [] (ch 1 ++ [letv (send .long str (var 3 []) 4)]) .fault
#guard badT [] (ch 1 ++ [letv (recv .long str (var 2 []))]) .fault
#guard badT [] (ch 1 ++ [letv (ended (var 2 []))]) .fault

/-! ### What can be sent -/

-- Pointers can't be sent: `Channel[&[int]]`, and one with a struct that has a pointer
#guard badT [] (ptrS ++ [letv (int 1), letv (chan (.ref false str) 2), letv (send .long (.ref false str) (var 3 [a]) 1)]) .fault
#guard badT [] (ptrS ++ [letv (int 1), letv (int 1), letv (pair 1 2), letv (chan (.pair (.ref false str) .int) 3),
  letv (send .long (.pair (.ref false str) .int) (var 5 [a]) 4)]) .fault
-- a value of another type
#guard !accepts [] (prog (ch 2 ++ [put .long 5]))
#guard !accepts [] (prog (ch 2 ++ [letv (send .long .int (var 2 []) 4)]))
#guard !accepts [] (prog (ch 2 ++ [letv (recv .long .int (var 3 []))]))

/-! ### Waiting -/

-- A channel needs room for one value: `Channel[[int]].new(0)` ends the program
#guard allT [] (ch 0) .stop
-- s.send(v); s.send([]): it is full, and nobody takes anything out, so this waits forever. `try_send` doesn't wait.
#guard allT [] (ch 1 ++ [put .long 4, letv (new .int), put .long 7]) .waits
#guard goodT [] (ch 1 ++ [put .long 4, letv (new .int), put .no 7, back 8])
-- r.recv() of an empty channel, and `try_recv`
#guard allT [] (ch 1 ++ [got .long]) .waits
#guard goodT [] (ch 1 ++ [got .no, when 6 skip (push (var 7 []) 5)])
-- `send_timeout` and `recv_timeout` wait too, and go on when the time is over. The value comes back then.
def slow : List Stmt := ch 1 ++ [put .limit 4, letv (new .int), put .limit 7, back 8, got .limit, got .limit]
#guard allT [] slow .waits
#guard orders.all fun o => runAll [] slow (o ++ [.late 0] ++ o ++ [.late 0] ++ o) == .clean
-- The time can't be over for a task that doesn't wait
#guard orders.all fun o => runAll [] (ch 1 ++ [got .long]) (o ++ [.late 0]) == .waits

/-! ### Between tasks -/

/-- `Sender[[int]]` and `Receiver[[int]]` -/
abbrev sendT := Ty.chan .sender str
abbrev recvT := Ty.chan .receiver str
/-- `while true { let x = r.recv() else { break }; one; .. }` in a task where `r` is at `pl`, `n` is the next variable, and
`one` has a 1 -/
def each (pl : Place) (one n : Nat) (l : List Stmt) : Stmt :=
  scope (.while one (scope (prog [letv (recv .long str pl), when n (exit 1) (prog l)])))

-- fn produce(out: Sender[[int]], n: int) { while n { out.send([n]) } }: `out` closes at the end
def produce : Fn where
  ghosts := []
  ret := nothing
  params := [.new sendT [], num]
  body := loop 2 3 [letv (new .int), letv (copy (var 2 [])), push (var 5 []) 6, letv (send .long str (var 1 []) 5)]
-- spawn produce(s, 3); for each x { x.push(1) }
def oneByOne : List Stmt := ch 1 ++ [letv (int 3), spawn 0 [2, 6], each (var 3 []) 5 7 [letv (int 1), push (var 8 []) 9]]
#guard goodT [produce] oneByOne
/-- What was taken out of the only channel, if nothing more can come and nothing is in it. -/
def taken (W : World) : Option (List (List Int)) := match W.chans str with
  | [c] => if !c.senders && c.queue.isEmpty && c.lost.isEmpty then some (c.got.map fun | .own _ _ xs => xs.ints | _ => []) else none
  | _ => none
-- The values come in the order they were sent, whatever order the tasks run in
#guard orders.all fun o => taken (after [produce] oneByOne o) == some [[2], [1], [0]]
-- With another sender in the main program, the loop never ends: spawn produce(s.clone_handle(), 3); for each x {}
#guard allT [produce] (ch 1 ++ [letv (int 3), letv (share (var 2 [])), spawn 0 [7, 6], each (var 3 []) 5 8 []]) .waits
-- `s` isn't there any more
#guard badT [produce] (ch 1 ++ [letv (int 3), spawn 0 [2, 6], put .long 4]) .fault
-- let p = &s; spawn produce(s, 3); p.send(v)
#guard badT [produce] (ch 1 ++ [letv (int 3), letv (borrow false sendT (var 2 [])), spawn 0 [2, 6], letv (send .long str (deref 7 []) 4)]) .fault

-- fn consume(r: Receiver[[int]]) { while true { let x = r.recv() else { break }; x.push(1) } }
def consume : Fn where
  ghosts := []
  ret := nothing
  params := [.new recvT []]
  body := prog [letv (int 1), each (var 1 []) 2 3 [letv (int 1), push (var 4 []) 5]]
-- two of them: each value goes to one of the two
def twoTake : List Stmt := ch 1 ++ [letv (int 3), letv (share (var 3 [])), spawn 1 [3], spawn 1 [7], spawn 0 [2, 6]]
#guard goodT [produce, consume] twoTake
#guard orders.all fun o => taken (after [produce, consume] twoTake o) == some [[2], [1], [0]]

-- A receiver that takes only one value: fn takeOne(r: Receiver[[int]]) { r.recv() }. The sender doesn't wait forever.
def takeOne : Fn := { consume with body := letv (recv .long str (var 1 [])) }
def early : List Stmt := ch 1 ++ [letv (int 3), spawn 1 [3], spawn 0 [2, 6]]
#guard goodT [produce, takeOne] early
/-- What was taken out, and what was left when the receiver went away -/
def ends (W : World) : List (Nat × Nat × Nat) := (W.chans str).map fun c => (c.got.length, c.queue.length, c.lost.length)
#guard orders.all fun o => (ends (after [produce, takeOne] early o)).all fun (g, q, l) => g = 1 && q = 0 && l ≤ 1

-- A task that crashes lets go of its end too: fn dies(s: Sender[[int]]) { stop }, and the main program gets `none`
def dies (t : Ty) : Fn := { ghosts := [], ret := nothing, params := [.new t []], body := stop }
#guard orders.all fun o => (after [dies sendT] (ch 1 ++ [spawn 0 [2], got .long, when 6 skip stop]) o).tasks.map ending == [.clean, .stop]
-- The same with a receiver, while the main program waits in the second `send`: the value comes back
#guard orders.all fun o => (after [dies recvT] (ch 1 ++ [spawn 0 [3], put .long 4, letv (new .int), put .long 7, back 8]) o).tasks.map ending ==
  [.clean, .stop]

-- fn put1(s: &Sender[[int]]) { s.send([]) } can be called, and a `&Sender` can't go to another task
def put1 : Fn where
  ghosts := [seen sendT []]
  ret := nothing
  params := [.new (.ref false sendT) [at0 0]]
  body := prog [letv (new .int), letv (send .long str (deref 1 []) 2)]
def lent : List Stmt := ch 2 ++ [letv (borrow false sendT (var 2 []))]
#guard goodT [put1] (lent ++ [call 0 [6], got .long])
#guard badT [put1] (lent ++ [spawn 0 [6]]) .fault

-- A question with a sender for the answer: fn answer(asked: Receiver[Sender[[int]]]) { when asked.recv() { some(s) { s.send([]) } } }
def answer : Fn where
  ghosts := []
  ret := nothing
  params := [.new (.chan .receiver sendT) []]
  body := prog [letv (recv .long sendT (var 1 [])), when 2 skip (prog [letv (new .int), letv (send .long str (var 3 []) 4)])]
/-- The channel for questions is in variables 7 and 8. -/
def ask : List Stmt := ch 1 ++ [letv (chan sendT 5), split 6]
#guard goodT [answer] (ask ++ [spawn 0 [8], letv (send .long sendT (var 7 []) 2), got .long, when 10 stop skip])
-- Nobody answers, and the question is lost with its channel. Then the last sender for answers is gone too, so this ends.
#guard goodT [] (ask ++ [letv (send .long sendT (var 7 []) 2), gone 8, got .long, when 10 skip stop])
-- The same when the other task crashes. If that happens before the `send`, the question comes back, and ends here (`gone 9`).
#guard orders.all fun o => (after [dies (.chan .receiver sendT)] (ask ++ [spawn 0 [8], letv (send .long sendT (var 7 []) 2), gone 9, got .long, when 10 skip stop]) o).tasks.map ending ==
  [.clean, .stop]
-- While the question is still in its channel, there is a sender: this waits
#guard allT [] (ask ++ [letv (send .long sendT (var 7 []) 2), got .long]) .waits

/-! ### A sender in its own channel

`struct Loop { again: Sender[Loop]? }`. While such a sender is in the channel, there is a sender. So `recv` waits, also when
no task has one. A receiver can always take it out, and then the channel ends. -/

-- let c = Channel[Loop].new(1); s.send(Loop(s.clone_handle())); s.close(); r.recv()
def round (more : List Stmt) : List Stmt := [letv (int 1), letv (chan (.name 7) 0), split 1, letv (share (var 2 [])), letv (inr .int 4),
  letv (send .long loopT (var 2 []) 5), gone 2, letv (recv .long loopT (var 3 []))] ++ more
-- `x` has the last sender now. As long as it is there, the next `recv` waits: when r.recv() { some(x) { r.recv() } }
#guard allT [] (round [letv (recv .long loopT (var 3 []))]) .waits
-- After x.close(), it gives `none`
#guard goodT [] (round [when 7 stop skip, letv (recv .long loopT (var 3 [])), when 8 skip stop])
-- The receiver goes away while the sender is in its own channel: both are gone then
#guard goodT [] ([letv (int 1), letv (chan (.name 7) 0), split 1, letv (share (var 2 [])), letv (inr .int 4),
  letv (send .long loopT (var 2 []) 5), gone 2, gone 3])

/-! ### Values that close themselves

struct A { xs: [int], auto fn close(self) { } }, and a channel for it. A value in a channel isn't in any task, so no task
has to close it. When it can't be sent, it comes back, and then the task has to close it again. -/

/-- The program with everything that closes by itself, in every order. The numbers are the functions that closed in `main`. -/
def closesT (l : List Stmt) (order : List Nat) : Bool :=
  acceptsAuto [] AB (prog l) && orders.all fun o =>
    match ((World.start ((autoFns [] AB).map (·.body)) 400 (autoMain [] AB (prog l))).steps ((autoFns [] AB).map (·.body)) 400 o).tasks with
    | [.ok s] => (List.range s.next).all (fun c => !s.mem c) && s.log.reverse == order
    | _ => false
/-- let c = Channel[A].new(cap); let v = A(..), in variables 2, 3 and 6 -/
def chA (cap : Int) : List Stmt := [letv (int cap), letv (chan tA 0), split 1, newA 4]
def putA (w : Wait) (y : Nat) : Stmt := letv (send w tA (var 2 []) y)
def gotA : Stmt := letv (recv .long tA (var 3 []))
-- s.send(v): `main` doesn't close it
#guard closesT (chA 1 ++ [putA .long 6]) []
-- s.send(v); r.recv(): it closes once, where it was taken out
#guard closesT (chA 1 ++ [putA .long 6, gotA]) [0]
-- r.close(); s.send(v): it comes back, and closes once
#guard closesT (chA 1 ++ [gone 3, putA .long 6]) [0]
-- s.send(v); s.try_send(w): `w` comes back, and `v` stays in the channel
#guard closesT (chA 1 ++ [newA 7, putA .long 6, putA .no 9]) [0]
#guard closesT (chA 2 ++ [newA 7, putA .long 6, putA .no 9]) []
-- r.close(); when s.try_send(v) { x { x.close() } }
#guard closesT (chA 1 ++ [gone 3, putA .long 6, when 7 stop (shut 8 9)]) [0]

/-! ### What the programs here have in common with each other

A handle is a value like any other: a variable can lose it in one branch only. Then the last sender is gone only there. -/

-- if c { s.close() }; r.recv()
def maybeGone (c : Int) : List Stmt := ch 1 ++ [letv (int c), ite 6 (gone 2) skip, got .long]
#guard allT [] (maybeGone 1) .clean && allT [] (maybeGone 0) .waits

end Kraken.Examples.Channels
