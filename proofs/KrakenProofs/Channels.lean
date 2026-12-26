import KrakenProofs.Examples
/-!
# Programs with channels

`Channel[T]` is a queue that several tasks can reach. `c.send(v)` moves `v` into it, and `c.recv()` moves the oldest value
out. So only one task has a value at any time, and it can't have pointers in it. What these programs show about all
programs is proven in `Tasks.lean`. Every program here is run with its tasks in different orders.
-/

namespace Kraken.Examples.Channels
open Stmt Rhs

/-- `let c = Channel[[int]].new(cap); let v = []; let one = 1` -/
def ch (cap : Int) : List Stmt := [letv (int cap), letv (chan str 0), letv (new .int), letv (int 1)]
/-- `c.send(v)`, and `c.recv()` -/
def put (w : Wait) (y : Nat) : Stmt := letv (send w (var 1 []) y)
def got (w : Wait) : Stmt := letv (recv w str (var 1 []))
/-- The program is accepted, and ends like this in every order. -/
def allT (fns : List Fn) (l : List Stmt) (r : Result) : Bool := accepts fns (prog l) && orders.all fun o => runAll fns l o == r

-- v.push(1); c.send(v); when c.recv() { none {} some(x) { x.push(1) } }
#guard goodT [] (ch 2 ++ [push (var 2 []) 3, put .long 2, got .long, when 5 skip (prog [letv (int 1), push (var 6 []) 7])])
-- What is still in a channel at the end isn't in any task
#guard goodT [] (ch 2 ++ [put .long 2])
-- c.send(v); v.len()
#guard badT [] (ch 2 ++ [put .long 2, letv (len (var 2 []))]) .fault
-- let p = &v; c.send(v); p.len()
#guard badT [] (ch 2 ++ [letv (borrow false str (var 2 [])), put .long 2, letv (len (deref 4 []))]) .fault
-- It is moved also if the channel is closed or full: c.close_channel(); c.send(v); v.len()
#guard goodT [] (ch 2 ++ [letv (shut (var 1 [])), put .long 2])
#guard badT [] (ch 2 ++ [letv (shut (var 1 [])), put .no 2, letv (len (var 2 []))]) .fault

-- Pointers can't be sent: `Channel[&[int]]`, and one with a struct that has a pointer
#guard badT [] (ptrS ++ [letv (int 1), letv (chan (.ref false str) 2), letv (send .long (var 3 []) 1)]) .fault
#guard badT [] (ptrS ++ [letv (int 1), letv (int 1), letv (pair 1 2), letv (chan (.pair (.ref false str) .int) 3), letv (send .long (var 5 []) 4)]) .fault
-- a value of another type
#guard !accepts [] (prog (ch 2 ++ [put .long 3]))
#guard !accepts [] (prog (ch 2 ++ [letv (recv .long .int (var 1 []))]))
-- A value that closes itself. Kraken allows this, but it isn't in the proof.
#guard badT [] (ch 2 ++ [letv (due 0), letv (pair 4 2), letv (chan (.pair (.due 0) str) 3), letv (send .long (var 6 []) 5)]) .fault

-- A channel needs room for one value: `Channel[[int]].new(0)` ends the program
#guard allT [] (ch 0) .stop
-- c.send(v); c.send([]): it is full, and nobody takes anything out, so this waits forever. `try_send` doesn't wait.
#guard allT [] (ch 1 ++ [put .long 2, letv (new .int), put .long 5]) .waits
#guard goodT [] (ch 1 ++ [put .long 2, letv (new .int), put .no 5])
-- c.recv() of an empty channel, and `try_recv`
#guard allT [] (ch 1 ++ [got .long]) .waits
#guard goodT [] (ch 1 ++ [got .no, when 4 skip (push (var 5 []) 3)])
-- `send_timeout` and `recv_timeout` wait too, and go on when the time is over
def slow : List Stmt := ch 1 ++ [put .limit 2, letv (new .int), put .limit 5, got .limit, got .limit]
#guard allT [] slow .waits
#guard orders.all fun o => runAll [] slow (o ++ [.late 0] ++ o ++ [.late 0] ++ o) == .clean
-- The time can't be over for a task that doesn't wait
#guard orders.all fun o => runAll [] (ch 1 ++ [got .long]) (o ++ [.late 0]) == .waits

/-! Between tasks -/

/-- `Channel[[int]]` -/
abbrev strCh := Ty.chan str
/-- `while true { let x = c.recv() else { break }; one; .. }` in a task where `c` is at `pl`, `n` is the next variable, and
`one` has a 1 -/
def each (pl : Place) (one n : Nat) (l : List Stmt) : Stmt :=
  scope (.while one (scope (prog [letv (recv .long str pl), when n (exit 1) (prog l)])))

-- fn produce(out: Channel[[int]], n: int) { while n { out.send([n]) }; out.close_channel() }
def produce : Fn where
  ghosts := []
  ret := nothing
  params := [.new strCh [], num]
  body := prog [loop 2 3 [letv (new .int), letv (copy (var 2 [])), push (var 5 []) 6, letv (send .long (var 1 []) 5)], letv (shut (var 1 []))]
-- let c = Channel.new(1); spawn produce(c.share(), 3); for each x { x.push(1) }
def oneByOne : List Stmt := ch 1 ++ [letv (int 3), letv (share (var 1 [])), spawn 0 [5, 4], each (var 1 []) 3 6 [letv (int 1), push (var 7 []) 8]]
#guard goodT [produce] oneByOne
/-- What was taken out of the only channel, if it is closed and empty now. -/
def taken (W : World) : Option (List (List Int)) := match W.chans str with
  | [c] => if c.shut && c.queue.isEmpty then some (c.got.map fun | .own _ _ xs => xs.ints | _ => []) else none
  | _ => none
-- The values come in the order they were sent, whatever order the tasks run in
#guard orders.all fun o => taken (after [produce] oneByOne o) == some [[2], [1], [0]]
-- without `.share()`, `c` isn't there any more
#guard badT [produce] (ch 1 ++ [letv (int 3), spawn 0 [1, 4], got .long]) .fault
-- let p = &c; spawn produce(c, 3); p.recv()
#guard badT [produce] (ch 1 ++ [letv (int 3), letv (borrow false strCh (var 1 [])), spawn 0 [1, 4], letv (recv .long str (deref 5 []))]) .fault

-- fn consume(c: Channel[[int]]) { while true { let x = c.recv() else { break }; x.push(1) } }
def consume : Fn where
  ghosts := []
  ret := nothing
  params := [.new strCh []]
  body := prog [letv (int 1), each (var 1 []) 2 3 [letv (int 1), push (var 4 []) 5]]
-- two of them: each value goes to one of the two
def twoTake : List Stmt := ch 1 ++ [letv (int 3), letv (share (var 1 [])), letv (share (var 1 [])), spawn 1 [5], spawn 1 [6], spawn 0 [1, 4]]
#guard goodT [produce, consume] twoTake
#guard orders.all fun o => taken (after [produce, consume] twoTake o) == some [[2], [1], [0]]

-- fn put1(c: &Channel[[int]]) { c.send([]) } can be called, and a `&Channel` can't go to another task
def put1 : Fn where
  ghosts := [seen strCh []]
  ret := nothing
  params := [.new (.ref false strCh) [at0 0]]
  body := prog [letv (new .int), letv (send .long (deref 1 []) 2)]
def lent : List Stmt := ch 2 ++ [letv (borrow false strCh (var 1 []))]
#guard goodT [put1] (lent ++ [call 0 [4], got .long])
#guard badT [put1] (lent ++ [spawn 0 [4]]) .fault

-- A question with a channel for the answer: fn answer(asked: Channel[Channel[[int]]]) { when asked.recv() { some(c) { c.send([]) } } }
def answer : Fn where
  ghosts := []
  ret := nothing
  params := [.new (.chan strCh) []]
  body := prog [letv (recv .long strCh (var 1 [])), when 2 skip (prog [letv (new .int), letv (send .long (var 3 []) 4)])]
#guard goodT [answer] (ch 1 ++ [letv (chan strCh 3), letv (share (var 4 [])), spawn 0 [5], letv (share (var 1 [])),
  letv (send .long (var 4 []) 6), got .long])

-- A mutex has `.share()` too, without a `Shared` around it
#guard goodT [own_] (cu ++ [letv (share (var 1 [])), spawn 0 [3], lockC str (var 1 []) 4, push (var 6 [b]) 2, unlockIt 6 7])
-- but not one that only one task can use
#guard !accepts [] (prog [letv (new .int), letv (mutex str 0), letv (share (var 1 []))])

/-! `sync.wait_all(..)` -/

-- spawn add(m.share()); spawn add(m.share()); wait_all(-1); m.lock()
def waitBoth : List Stmt := cu ++ [letv (share (var 1 [])), letv (share (var 1 [])), spawn 0 [3], spawn 0 [4], letv (waitAll .long)]
#guard goodT [own_] waitBoth
-- When it is over, both have changed the list
#guard orders.all fun o => match (after [own_] waitBoth o).cells str with
  | [some (.own _ _ xs)] => xs.count == 2
  | _ => false
-- A task that crashes is over too: fn crash() { stop }
def crash : Fn := { ghosts := [], ret := nothing, params := [], body := stop }
#guard orders.all fun o => (after [crash] [spawn 0 [], letv (waitAll .long)] o).tasks.map ending == [.clean, .stop]
-- Only the main program can use it. In another task it ends that task, and then the main program doesn't wait for it any more.
def waiter (w : Wait) : Fn := { ghosts := [], ret := nothing, params := [], body := letv (waitAll w) }
#guard [.no, .limit, .long].all fun w => orders.all fun o =>
  (after [waiter w] [spawn 0 [], letv (waitAll .long)] o).tasks.map ending == [.clean, .stop]
-- The end of a time limit makes no difference
#guard orders.all fun o => (after [waiter .limit] [spawn 0 [], letv (waitAll .long)] (o.flatMap fun t => [t, .late 1])).tasks.map ending == [.clean, .stop]
-- fn wait(c: Channel[[int]]) { c.recv() }: nobody sends anything, so `wait_all` with a time limit goes on when that is over
def wait1 : Fn := { produce with params := [.new strCh []], body := letv (recv .long str (var 1 [])) }
#guard orders.all fun o => ((after [wait1] (ch 1 ++ [spawn 0 [1], letv (waitAll .limit)]) o).tasks.map ending == [.waits, .waits]) &&
  (after [wait1] (ch 1 ++ [spawn 0 [1], letv (waitAll .limit)]) (o ++ [.late 0] ++ o)).tasks.map ending == [.clean, .waits]

end Kraken.Examples.Channels
