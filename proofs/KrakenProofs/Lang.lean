import KrakenProofs.Value
/-!
# The language and how it runs

A small version of Kraken where every step has a name. `exec` runs a program and reports a `fault`
for every memory mistake: using a freed or moved value, following a stale pointer, changing something
through a `&`, freeing a buffer twice, or freeing a value that still has to close. The value in a mutex is the one thing that can be changed through
a `&`. An index out of range is a clean `stop`.

This file is about one task. When a task needs something from outside, such as a value from a mutex that other
tasks can reach, the result of `exec` is a question, and what the task does with each answer. `Tasks.lean`
answers the questions, and runs many tasks at once.
-/

namespace Kraken

/-- A place in a program, like `w.r.a`: a variable, and a path that can go through fields (`fst` and
`snd`), pointers (`go`), boxes and `Shared` values (`inn`). If `r` is a pointer variable, `*r` is `⟨r, [go]⟩`. -/
structure Place where
  x : Nat
  f : List Step
  deriving DecidableEq, Repr

/-- The same place in a frame that starts at variable `k`. -/
def Place.shift (k : Nat) (pl : Place) : Place := ⟨k + pl.x, pl.f⟩

/-- How long a task waits: not at all, until a time limit is over, or as long as it takes. -/
inductive Wait
  | no | limit | long
  deriving DecidableEq, Repr

inductive Rhs
  | int (n : Int)
  | add (y z : Nat)
  /-- An empty buffer: `[]` or `str("")`. -/
  | new (t : Ty)
  /-- Take a variable's whole value. -/
  | move (y : Nat)
  /-- Read a number, a function or a shared pointer. -/
  | copy (pl : Place)
  /-- `.copy()`: a full copy. -/
  | clone (pl : Place)
  /-- `&pl` or `&mut pl`. -/
  | borrow (m : Bool) (t : Ty) (pl : Place)
  /-- `&pl[i]` or `&mut pl[i]`. -/
  | item (m : Bool) (t : Ty) (pl : Place) (i : Nat)
  /-- A new list with a pointer to each item of the list at `pl`. `for x in &mut pl` takes them out one by one. -/
  | all (m : Bool) (t : Ty) (pl : Place)
  /-- Keep the items from `i` up to `j` of a list of pointers. A Kraken `&[T]` is such a list here, with a `&` to each item
  of the part. After `all`, this is `xs[i..j]`, and after `clone`, it is a part of a part. -/
  | slice (y i j : Nat)
  /-- `.pop()`. -/
  | pop (pl : Place)
  /-- Take item `i` out. The items after it move up. -/
  | pull (pl : Place) (i : Nat)
  /-- `.take()` on a `T?`, where `t` is `T`. The place gets `none`. -/
  | take (t : Ty) (pl : Place)
  | len (pl : Place)
  /-- `a == b` for two numbers or two strings: 1 if they are the same, and 0 if not. -/
  | eq (a b : Place)
  /-- Build a struct from two variables. -/
  | pair (y z : Nat)
  /-- Build an enum from a variable. `t` is the type that the other case has. -/
  | inl (t : Ty) (y : Nat)
  | inr (t : Ty) (y : Nat)
  /-- Move a variable's value into a new box, where `t` is its type. -/
  | box (t : Ty) (y : Nat)
  /-- Move the value out of a box, and free the box. -/
  | unbox (y : Nat)
  /-- `Mutex(y)`: move a variable's value into a new mutex, where `t` is its type. -/
  | mutex (t : Ty) (y : Nat)
  /-- Take the value out of a mutex, which can be behind a `&`. The mutex is locked until `unlock` puts a value
  back. Locking it again before that waits forever, so here it ends the program. `m.lock()` in Kraken gives a
  `MutexGuard`: a struct of a `&` to the mutex and this value. -/
  | lock (pl : Place)
  /-- `Mutex(y)` again, for a mutex that other tasks can reach. The value can't have pointers in it. -/
  | cell (t : Ty) (y : Nat)
  /-- `Shared(y)`: move a variable's value into a new `Shared[T]`. The value can't have pointers in it. -/
  | shared (t : Ty) (y : Nat)
  /-- `.share()`: another `Shared[T]` with the same value, or the same mutex or end of a channel once more. Kraken calls it
  `.clone_handle()`. -/
  | share (pl : Place)
  /-- `Channel[T].new(y)`: a new channel that has room for `y` values of type `t`. They can't have pointers in them. Gives
  both ends, the sender first. -/
  | chan (t : Ty) (y : Nat)
  /-- Put a variable's value in a channel. Its sender is at `pl`, which can be behind a `&`. Gives a `T?`, where `t` is `T`:
  `none` if the value is in the channel now. If not, this is the value itself, because all receivers are gone, or because
  the channel was full for too long. `pl.send(y)` in Kraken lets go of it then. `try_send` and `send_timeout` fail with it. -/
  | send (w : Wait) (t : Ty) (pl : Place) (y : Nat)
  /-- `pl.recv()`: take the oldest value out of a channel. Gives a `T?`, where `t` is `T`. It is `none` if the channel
  is empty and all senders are gone, or if it was empty for too long. -/
  | recv (w : Wait) (t : Ty) (pl : Place)
  /-- `pl.has_ended()` for a receiver: 1 if nothing more will come, and 0 if not. -/
  | ended (pl : Place)
  /-- `sync.wait_all(..)`: wait until all other tasks have finished. Gives 0 if that took too long. Only the main program
  can do it. Another task stops. -/
  | waitAll (w : Wait)
  /-- The part of a new struct that says that it still has to close, with function `f`. -/
  | due (f : Nat)
  /-- Function `f` as a value of type `n`. -/
  | fn (f n : Nat)
  /-- The function value in `y`, now as a value of type `n`. Nothing happens when this runs. -/
  | recast (y n : Nat)
  deriving Repr

def Rhs.shift (k : Nat) : Rhs → Rhs
  | .int n => .int n
  | .add y z => .add (k + y) (k + z)
  | .new t => .new t
  | .move y => .move (k + y)
  | .copy pl => .copy (pl.shift k)
  | .clone pl => .clone (pl.shift k)
  | .borrow m t pl => .borrow m t (pl.shift k)
  | .item m t pl i => .item m t (pl.shift k) (k + i)
  | .all m t pl => .all m t (pl.shift k)
  | .slice y i j => .slice (k + y) (k + i) (k + j)
  | .pop pl => .pop (pl.shift k)
  | .pull pl i => .pull (pl.shift k) (k + i)
  | .take t pl => .take t (pl.shift k)
  | .len pl => .len (pl.shift k)
  | .eq a b => .eq (a.shift k) (b.shift k)
  | .pair y z => .pair (k + y) (k + z)
  | .inl t y => .inl t (k + y)
  | .inr t y => .inr t (k + y)
  | .box t y => .box t (k + y)
  | .unbox y => .unbox (k + y)
  | .mutex t y => .mutex t (k + y)
  | .lock pl => .lock (pl.shift k)
  | .cell t y => .cell t (k + y)
  | .shared t y => .shared t (k + y)
  | .share pl => .share (pl.shift k)
  | .chan t y => .chan t (k + y)
  | .send w t pl y => .send w t (pl.shift k) (k + y)
  | .recv w t pl => .recv w t (pl.shift k)
  | .ended pl => .ended (pl.shift k)
  | .waitAll w => .waitAll w
  | .due f => .due f
  | .fn f n => .fn f n
  | .recast y n => .recast (k + y) n

inductive Stmt
  | skip
  | seq (a b : Stmt)
  | letv (r : Rhs)
  /-- A new variable with nothing in it yet. The result of a block or a call goes here. -/
  | decl (t : Ty)
  /-- `x = y`, where `x` may be empty. -/
  | assign (x y : Nat)
  /-- `*r = y`, `x.f = y` or `r.f = y`. The old value is freed. -/
  | store (pl : Place) (y : Nat)
  /-- The same, but the old value goes into a new variable, because it still has to close. -/
  | swap (pl : Place) (y : Nat)
  | push (pl : Place) (y : Nat)
  /-- Put `y`'s value in a mutex, which can be behind a `&`, and unlock it. This is what happens to a `MutexGuard`
  at the end of its life. -/
  | unlock (pl : Place) (y : Nat)
  | block (b : Stmt)
  | ite (c : Nat) (a b : Stmt)
  | while (c : Nat) (b : Stmt)
  /-- Take a struct apart: two new variables get its two parts. -/
  | split (y : Nat)
  /-- `when y { .. }` for an enum in a variable. The enum is moved, and each branch starts with a new
  variable that has what was in it. -/
  | when (y : Nat) (a b : Stmt)
  /-- `when &pl { .. }` or `when &mut pl { .. }`. Each branch starts with a new variable that points at
  what is in the enum. `ta` and `tb` are the types there. -/
  | peek (m : Bool) (ta tb : Ty) (pl : Place) (a b : Stmt)
  /-- A block that can be left early. The variables from inside it are freed either way. -/
  | scope (b : Stmt)
  /-- Leave the innermost `scope`, or the one that is `j` further out. This is what `return`, `break` and
  `continue` do. `return x` first puts `x` in the variable for the result. -/
  | exit (j : Nat)
  /-- End the program. -/
  | stop
  /-- `let r = f(ys)`. In the function's body, variable 0 is where the result goes, and the
  arguments start at variable 1. -/
  | call (f : Nat) (ys : List Nat)
  /-- `let r = y(ys)`, where `y` has a function value. This runs the body of that function, as `call` does. -/
  | callv (y : Nat) (ys : List Nat)
  /-- `spawn f(ys)`: a new task runs the call, and this one goes on. The arguments are moved there. -/
  | spawn (f : Nat) (ys : List Nat)
  /-- Close a value. `d` is the part of the struct that says that it still has to close, and `y` has its fields. This
  uses up `d`, and calls its function with `y`. Nothing else can use up `d`, so every value closes exactly once. -/
  | close (d y : Nat)
  /-- Run `b` if `x` still has its value. Kraken keeps a flag at run time for a variable that may have been moved. -/
  | given (x : Nat) (b : Stmt)
  /-- `x` ends here: its value is freed. -/
  | free (x : Nat)
  /-- If the list in `y` has an item, `a` starts with a new variable that has the first one. If not, the list is freed,
  and `b` runs. -/
  | first (y : Nat) (a b : Stmt)
  deriving Repr

/-- The same code in a frame that starts at variable `k`. -/
def Stmt.shift (k : Nat) : Stmt → Stmt
  | .skip => .skip
  | .seq a b => .seq (a.shift k) (b.shift k)
  | .letv r => .letv (r.shift k)
  | .decl t => .decl t
  | .assign x y => .assign (k + x) (k + y)
  | .store pl y => .store (pl.shift k) (k + y)
  | .swap pl y => .swap (pl.shift k) (k + y)
  | .push pl y => .push (pl.shift k) (k + y)
  | .unlock pl y => .unlock (pl.shift k) (k + y)
  | .block b => .block (b.shift k)
  | .ite c a b => .ite (k + c) (a.shift k) (b.shift k)
  | .while c b => .while (k + c) (b.shift k)
  | .split y => .split (k + y)
  | .when y a b => .when (k + y) (a.shift k) (b.shift k)
  | .peek m ta tb pl a b => .peek m ta tb (pl.shift k) (a.shift k) (b.shift k)
  | .scope b => .scope (b.shift k)
  | .exit j => .exit j
  | .stop => .stop
  | .call f ys => .call f (ys.map (k + ·))
  | .callv y ys => .callv (k + y) (ys.map (k + ·))
  | .spawn f ys => .spawn f (ys.map (k + ·))
  | .close d y => .close (k + d) (k + y)
  | .given x b => .given (k + x) (b.shift k)
  | .free x => .free (k + x)
  | .first y a b => .first (k + y) (a.shift k) (b.shift k)

structure St where
  /-- Number of variables. The newest has the highest number. -/
  n : Nat
  vals : Nat → Val
  slot : Nat → Nat
  mem : Mem
  next : Nat
  /-- The functions that closed something, the last one first. Nothing depends on this. It shows the order. -/
  log : List Nat

def St.init : St := ⟨0, fun _ => .moved, fun _ => 0, fun _ => false, 0, []⟩

/-- What a task can ask for. Mutexes are numbered separately for each type `t` of the value in them. -/
inductive Event
  /-- A new mutex with `v` in it. The answer is the mutex. -/
  | cell (t : Ty) (v : Val)
  /-- The value in mutex `k`. There is no answer until it is unlocked, so the task waits. -/
  | lock (t : Ty) (k : Nat)
  /-- Put `v` in mutex `k`, and unlock it. -/
  | unlock (t : Ty) (k : Nat) (v : Val)
  /-- A new task that calls function `f`. -/
  | spawn (f : Nat) (vs : List Val)
  /-- A new channel with room for `cap` values. The answer is a pair of its sender and its receiver. -/
  | chan (t : Ty) (cap : Nat)
  /-- Put `v` in channel `k`. The answer is a `u?`: `none` if it is in there now, and `v` if not. While the channel is full,
  there is no answer, so the task waits. -/
  | send (t : Ty) (k : Nat) (v : Val) (u : Ty) (w : Wait)
  /-- The oldest value in channel `k`, as a `u?`. While the channel is empty, there is no answer. -/
  | recv (t : Ty) (k : Nat) (u : Ty) (w : Wait)
  /-- Is channel `k` empty, with no sender left? -/
  | ended (t : Ty) (k : Nat)
  /-- Have all other tasks finished? There is no answer until they have. Only the main program gets one. -/
  | waitAll (w : Wait)

inductive Out (α : Type)
  | ok (a : α)
  /-- On the way out to a `scope` that is `j` further out. -/
  | left (j : Nat) (s : St)
  | stop
  | fault
  | timeout
  /-- The task asks `e`, and goes on with the answer. `now` is what it has while it waits. The task itself doesn't look at
  that. `World` does, to see which ends of a channel are still there. -/
  | ask (e : Event) (now : St) (go : Val → Out α)

def Out.bind {α β} : Out α → (α → Out β) → Out β
  | .ok a, f => f a
  | .left j s, _ => .left j s
  | .stop, _ => .stop
  | .fault, _ => .fault
  | .timeout, _ => .timeout
  | .ask e s go, f => .ask e s fun a => (go a).bind f

/-- The end of a `scope`. -/
def Out.arrive : Out St → Out St
  | .left 0 s => .ok s
  | .left (j + 1) s => .left j s
  | .ask e s go => .ask e s fun a => (go a).arrive
  | r => r

/-- The end of a function or a program. There is nothing further out to leave. -/
def Out.done {α} : Out α → Out α
  | .left _ _ => .fault
  | .ask e s go => .ask e s fun a => (go a).done
  | r => r

/-- A failed memory check is a fault. -/
def need {α} : Option α → Out α
  | some a => .ok a
  | none => .fault

structure Loc where
  root : Nat
  path : List Step
  stamp : Nat

def St.setVal (s : St) (x : Nat) (v : Val) : St :=
  { s with vals := fun y => if y = x then v else s.vals y }

/-- Read a location. This fails if the variable is gone, a buffer on the way was freed, the
location now belongs to another buffer, or the value was moved away. -/
def St.load (s : St) (l : Loc) : Option Val :=
  if l.root < s.n ∧ (s.vals l.root).pathLive s.mem l.path then
    match (s.vals l.root).at (s.slot l.root) l.path with
    | some (.moved, _) => none
    | some (v, c) => if c = l.stamp then some v else none
    | none => none
  else none

/-- The same trail, where the path goes on with `w`. -/
def Trail.on (o : Trail) (w : List Step) : Trail := o.map fun e => (e.1, e.2 ++ w)

/-- The trail after following `p`. Going through a `&` starts again from how that `&` was made: what is
behind a `&` can't change, and the `&` could have been copied out of the place it was in. -/
def Ptr.pass (p : Ptr) (o : Trail) : Trail := (if p.mutable then (p.id, []) :: o.on [.go] else []) ++ p.via

/-- Follow the rest of a place's path from `l`. Every pointer on the way is read from memory. To change
something (`m`), each of them has to be a `&mut`. What is in a `Shared[T]` can't be changed. -/
def St.walk (s : St) (m : Bool) : List Step → Loc → Trail → Option (Loc × Trail)
  | [], l, o => some (l, o)
  | .go :: f, l, o => match s.load l with
    | some (.ptr p) => if m && !p.mutable then none else s.walk m f ⟨p.root, p.path, p.stamp⟩ (p.pass o)
    | _ => none
  | .inn :: f, l, o => match s.load l with
    | some (.own c _ _) => s.walk m f ⟨l.root, l.path ++ [.inn], c⟩ (o.on [.inn])
    | some (.shared c _ _) => if m then none else s.walk m f ⟨l.root, l.path ++ [.inn], c⟩ (o.on [.inn])
    | _ => none
  | a :: f, l, o => s.walk m f { l with path := l.path ++ [a] } (o.on [a])

/-- What was found at a place. -/
structure Found where
  loc : Loc
  via : Trail
  val : Val

def St.loadAt (s : St) (m : Bool) (pl : Place) : Option Found :=
  (s.walk m pl.f ⟨pl.x, [], s.slot pl.x⟩ []).bind fun r => (s.load r.1).map fun v => ⟨r.1, r.2, v⟩

structure Buf where
  loc : Loc
  via : Trail
  c : Nat
  t : Ty
  items : Val

/-- Read a buffer, which must still be allocated. -/
def St.loadBuf (s : St) (m : Bool) (pl : Place) : Option Buf :=
  (s.loadAt m pl).bind fun r =>
    match r.val with
    | .own c t xs => if s.mem c then some ⟨r.loc, r.via, c, t, xs⟩ else none
    | _ => none

def St.loadInt (s : St) (x : Nat) : Option Int :=
  (s.loadAt false ⟨x, []⟩).bind fun r => match r.val with | .int n => some n | _ => none

/-- The numbers in a list. A string is a list of numbers. -/
def Val.ints : Val → List Int
  | .cons (.int n) b => n :: b.ints
  | _ => []

/-- Read a number or a string. A string's buffer must still be allocated. -/
def St.loadKey (s : St) (pl : Place) : Option (List Int) :=
  (s.loadAt false pl).bind fun r => match r.val with
    | .int n => some [n]
    | .own c _ xs => if s.mem c then some xs.ints else none
    | _ => none

def St.write (s : St) (l : Loc) (v : Val) : St :=
  s.setVal l.root ((s.vals l.root).set l.path v)

/-- Take a variable's value and leave it empty. -/
def St.take (s : St) (y : Nat) : Option (Val × St) :=
  if y < s.n then
    match s.vals y with
    | .moved => none
    | v => some (v, s.setVal y .moved)
  else none

def Val.itemAt : Val → Nat → Option (List Step)
  | .cons _ _, 0 => some [.hd]
  | .cons _ b, i + 1 => (b.itemAt i).map (.tl :: ·)
  | _, _ => none

/-- A pointer to each item of a list: `p i k` is the one to item `i`, and `k` is its number. The first item here is item
`i`. Also gives the next free number. -/
def Val.points (p : Nat → Nat → Ptr) : Val → Nat → Nat → Val × Nat
  | .cons _ b, i, k => let r := b.points p (i + 1) (k + 1); (.cons (.ptr (p i k)) r.1, r.2)
  | _, _, k => (.nil, k)

/-- Take item `i` out of a list. Gives the item, and the list without it. -/
def Val.pull : Val → Nat → Option (Val × Val)
  | .cons a b, 0 => some (a, b)
  | .cons a b, i + 1 => (b.pull i).map fun r => (r.1, .cons a r.2)
  | _, _ => none

/-- The items from item `i` on, and at most `n` of them. -/
def Val.slice : Val → Nat → Nat → Val
  | .cons _ b, i + 1, n => b.slice i n
  | .cons a b, 0, n + 1 => .cons a (b.slice 0 n)
  | _, _, _ => .nil

/-- Every item is a pointer, so nothing has to be freed if some of them go away. -/
def Val.onlyPtrs : Val → Bool
  | .cons (.ptr _) b => b.onlyPtrs
  | .nil => true
  | _ => false

def Val.count : Val → Nat
  | .cons _ b => b.count + 1
  | _ => 0

/-- The list with one more item at the end. -/
def Val.add : Val → Val → Val
  | .cons a b, v => .cons a (b.add v)
  | _, v => .cons v .nil

/-- A full copy whose buffers are numbered from `next`. Also gives the next free number. -/
def Val.clone : Val → Nat → Val × Nat
  | .own _ t xs, k => let r := xs.clone (k + 1); (.own k t r.1, r.2)
  | .pr a b, k => let r := a.clone k; let r' := b.clone r.2; (.pr r.1 r'.1, r'.2)
  | .cons a b, k => let r := a.clone k; let r' := b.clone r.2; (.cons r.1 r'.1, r'.2)
  | .inl t a, k => let r := a.clone k; (.inl t r.1, r.2)
  | .inr t b, k => let r := b.clone k; (.inr t r.1, r.2)
  | .mutex t xs, k => let r := xs.clone k; (.mutex t r.1, r.2)
  | .shared _ t v, k => let r := v.clone (k + 1); (.shared k t r.1, r.2)
  | .due f _, k => (.due f k, k + 1)
  | v, k => (v, k)

/-- `.copy()` can copy this value: there is no `&mut` in it, nothing for tasks, and nothing that closes. -/
def Val.canCopy : Val → Bool
  | .ptr p => !p.mutable
  | .own _ _ xs => xs.canCopy
  | .pr a b => a.canCopy && b.canCopy
  | .cons a b => a.canCopy && b.canCopy
  | .inl _ a => a.canCopy
  | .inr _ b => b.canCopy
  | .mutex _ _ | .cell _ _ | .shared _ _ _ | .chan _ _ _ | .due _ _ => false
  | _ => true

/-- This value can go to another task: there is no pointer in it, and no mutex that only one task can use. -/
def Val.canSend : Val → Bool
  | .ptr _ => false
  | .own _ _ xs => xs.canSend
  | .pr a b => a.canSend && b.canSend
  | .cons a b => a.canSend && b.canSend
  | .inl _ a => a.canSend
  | .inr _ b => b.canSend
  | .shared _ _ v => v.canSend
  | .mutex _ _ => false
  | _ => true

/-- A value like `v`, in new buffers of this task. -/
def St.recv (s : St) (v : Val) : Val × St :=
  let r := v.clone s.next
  (r.1, { s with mem := fun c => if s.next ≤ c ∧ c < r.2 then true else s.mem c, next := r.2 })

/-- Take a variable's value, and give it away. Its buffers don't belong to this task any more. -/
def St.send (s : St) (y : Nat) : Option (Val × St) :=
  (s.take y).bind fun p => if p.1.canSend then (p.1.free p.2.mem).map fun m => (p.1, { p.2 with mem := m }) else none

def eval : Rhs → St → Out (Val × St)
  | .int n, s => .ok (.int n, s)
  | .add y z, s =>
    (need (s.loadInt y)).bind fun a => (need (s.loadInt z)).bind fun b => .ok (.int (a + b), s)
  | .new t, s => .ok (.own s.next t .nil, { s with mem := s.mem.set s.next true, next := s.next + 1 })
  | .move y, s => need (s.take y)
  | .copy pl, s =>
    (need (s.loadAt false pl)).bind fun r =>
      match r.val with
      | .int n => .ok (.int n, s)
      | .fn f n => .ok (.fn f n, s)
      | .ptr p => if p.mutable then .fault else .ok (.ptr p, s)
      | _ => .fault
  | .clone pl, s =>
    (need (s.loadAt false pl)).bind fun r =>
      if r.val.canCopy then .ok (s.recv r.val) else .fault
  | .borrow m t pl, s =>
    (need (s.loadAt m pl)).bind fun r =>
      .ok (.ptr ⟨m, r.loc.root, r.loc.path, r.loc.stamp, t, s.next, r.via⟩, { s with next := s.next + 1 })
  | .item m t pl i, s =>
    (need (s.loadInt i)).bind fun i => (need (s.loadBuf m pl)).bind fun b =>
      if i < 0 then .stop else
        match b.items.itemAt i.toNat with
        | some p => .ok (.ptr ⟨m, b.loc.root, b.loc.path ++ .inn :: p, b.c, t, s.next, b.via.on (.inn :: p)⟩,
            { s with next := s.next + 1 })
        | none => .stop
  | .all m t pl, s =>
    (need (s.loadBuf m pl)).bind fun b =>
      let to (i k : Nat) : Ptr := ⟨m, b.loc.root, b.loc.path ++ .inn :: itemPath i, b.c, t, k, b.via.on (.inn :: itemPath i)⟩
      let r := b.items.points to 0 (s.next + 1)
      .ok (.own s.next (.ref m t) r.1, { s with mem := s.mem.set s.next true, next := r.2 })
  | .slice y i j, s =>
    (need (s.loadInt i)).bind fun i => (need (s.loadInt j)).bind fun j => (need (s.take y)).bind fun a =>
      match a.1 with
      | .own c t xs => if s.mem c && xs.onlyPtrs then
          if 0 ≤ i ∧ i ≤ j ∧ j ≤ xs.count then .ok (.own c t (xs.slice i.toNat (j - i).toNat), a.2) else .stop
        else .fault
      | _ => .fault
  | .pop pl, s =>
    (need (s.loadBuf true pl)).bind fun b =>
      match b.items.pull (b.items.count - 1) with
      | some (a, rest) => .ok (a, s.write b.loc (.own b.c b.t rest))
      | none => .stop
  | .pull pl i, s =>
    (need (s.loadInt i)).bind fun i => (need (s.loadBuf true pl)).bind fun b =>
      if i < 0 then .stop else
        match b.items.pull i.toNat with
        | some (a, rest) => .ok (a, s.write b.loc (.own b.c b.t rest))
        | none => .stop
  | .take t pl, s =>
    (need (s.loadAt true pl)).bind fun r =>
      match r.val with
      | .inl _ _ | .inr _ _ => .ok (r.val, s.write r.loc (.inl t (.int 0)))
      | _ => .fault
  | .len pl, s => (need (s.loadBuf false pl)).bind fun b => .ok (.int b.items.count, s)
  | .eq a b, s =>
    (need (s.loadKey a)).bind fun x => (need (s.loadKey b)).bind fun y => .ok (.int (if x = y then 1 else 0), s)
  | .pair y z, s =>
    (need (s.take y)).bind fun a => (need (a.2.take z)).bind fun b => .ok (.pr a.1 b.1, b.2)
  | .inl t y, s => (need (s.take y)).bind fun a => .ok (.inl t a.1, a.2)
  | .inr t y, s => (need (s.take y)).bind fun a => .ok (.inr t a.1, a.2)
  | .box t y, s =>
    (need (s.take y)).bind fun a =>
      .ok (.own s.next t a.1, { a.2 with mem := s.mem.set s.next true, next := s.next + 1 })
  | .unbox y, s =>
    (need (s.take y)).bind fun a =>
      match a.1 with
      | .own c _ v => if s.mem c then .ok (v, { a.2 with mem := s.mem.set c false }) else .fault
      | _ => .fault
  | .mutex t y, s => (need (s.take y)).bind fun a => .ok (.mutex t (.cons a.1 .nil), a.2)
  | .lock pl, s =>
    (need (s.loadAt false pl)).bind fun r =>
      match r.val with
      | .mutex t (.cons a rest) => .ok (a, s.write r.loc (.mutex t rest))
      | .mutex _ _ => .stop
      | .cell t k => .ask (.lock t k) s fun a => .ok (s.recv a)
      | _ => .fault
  -- No task would close what is in these, because none of them knows if it is the last one.
  | .cell t y, s => (need (s.send y)).bind fun a =>
    if a.1.quiet then .ask (.cell t a.1) a.2 fun v => .ok (v, a.2) else .fault
  | .shared t y, s =>
    (need (s.take y)).bind fun a => if a.1.canSend && a.1.quiet then
      .ok (.shared s.next t a.1, { a.2 with mem := s.mem.set s.next true, next := s.next + 1 }) else .fault
  | .share pl, s =>
    (need (s.loadAt false pl)).bind fun r =>
      match r.val with
      | .shared _ _ _ | .cell _ _ | .chan _ _ _ => .ok (s.recv r.val)
      | _ => .fault
  -- A channel without room for any value is a mistake that ends the task.
  | .chan t y, s =>
    (need (s.loadInt y)).bind fun n => if 0 < n then .ask (.chan t n.toNat) s fun a => .ok (s.recv a) else .stop
  | .send w u pl y, s =>
    (need (s.send y)).bind fun a => (need (a.2.loadAt false pl)).bind fun r =>
      match r.val with
      | .chan .sender t k => .ask (.send t k a.1 u w) a.2 fun b => .ok (a.2.recv b)
      | _ => .fault
  | .recv w t pl, s =>
    (need (s.loadAt false pl)).bind fun r =>
      match r.val with
      | .chan .receiver t' k => .ask (.recv t' k t w) s fun a => .ok (s.recv a)
      | _ => .fault
  | .ended pl, s =>
    (need (s.loadAt false pl)).bind fun r =>
      match r.val with
      | .chan .receiver t k => .ask (.ended t k) s fun a => .ok (s.recv a)
      | _ => .fault
  | .waitAll w, s => .ask (.waitAll w) s fun a => .ok (s.recv a)
  | .due f, s => .ok (.due f s.next, { s with mem := s.mem.set s.next true, next := s.next + 1 })
  | .fn f n, s => .ok (.fn f n, s)
  | .recast y n, s =>
    (need (s.take y)).bind fun a =>
      match a.1 with
      | .fn f _ => .ok (.fn f n, a.2)
      | _ => .fault

/-- Add a variable. Its slot gets a number that was never used, so old pointers don't match it. -/
def St.declare (s : St) (v : Val) : St :=
  { s with
    n := s.n + 1
    vals := fun y => if y = s.n then v else s.vals y
    slot := fun y => if y = s.n then s.next else s.slot y
    next := s.next + 1 }

/-- End the scope of the newest `k` variables. What has to close must be gone already. -/
def St.dropVars : Nat → St → Option St
  | 0, s => some s
  | k + 1, s =>
    match s.n with
    | 0 => some s
    | n + 1 => ((s.vals n).drop s.mem).bind fun m => St.dropVars k { s with n := n, mem := m }

/-- Move the arguments into new variables. -/
def St.pass : List Nat → St → Out St
  | [], s => .ok s
  | y :: ys, s => (need (s.take y)).bind fun p => St.pass ys (p.2.declare p.1)

/-- Give the arguments of a new task away. -/
def St.sendAll : List Nat → St → Option (List Val × St)
  | [], s => some ([], s)
  | y :: ys, s => (s.send y).bind fun p => (St.sendAll ys p.2).map fun q => (p.1 :: q.1, q.2)

/-- End the scope of every variable from `n` on. -/
def St.leave (n : Nat) (s : St) : Out St := need (St.dropVars (s.n - n) s)

/-- Run a statement. `fns` has the body of every function. -/
def exec (fns : List Stmt) : Nat → Stmt → St → Out St
  | 0, _, _ => .timeout
  | _ + 1, .skip, s => .ok s
  | k + 1, .seq a b, s => (exec fns k a s).bind (exec fns k b)
  | _ + 1, .letv r, s => (eval r s).bind fun p => .ok (p.2.declare p.1)
  | _ + 1, .decl _, s => .ok (s.declare .moved)
  | _ + 1, .assign x y, s =>
    (need (s.take y)).bind fun p =>
      if x < s.n then
        (need ((p.2.vals x).drop p.2.mem)).bind fun m => .ok { p.2.setVal x p.1 with mem := m }
      else .fault
  | _ + 1, .store pl y, s =>
    (need (s.take y)).bind fun p => (need (p.2.loadAt true pl)).bind fun l =>
      (need (l.val.drop p.2.mem)).bind fun m => .ok { p.2.write l.loc p.1 with mem := m }
  | _ + 1, .swap pl y, s =>
    (need (s.take y)).bind fun p => (need (p.2.loadAt true pl)).bind fun l => .ok ((p.2.write l.loc p.1).declare l.val)
  | _ + 1, .push pl y, s =>
    (need (s.take y)).bind fun p => (need (p.2.loadBuf true pl)).bind fun b =>
      -- Growing a buffer may move it, so it gets a new number and the old one is freed.
      .ok { p.2.write b.loc (.own p.2.next b.t (b.items.add p.1)) with
        mem := (p.2.mem.set b.c false).set p.2.next true, next := p.2.next + 1 }
  | _ + 1, .unlock pl y, s =>
    (need (s.take y)).bind fun p => (need (p.2.loadAt false pl)).bind fun l =>
      match l.val with
      | .mutex t .nil => .ok (p.2.write l.loc (.mutex t (.cons p.1 .nil)))
      -- It isn't locked. Kraken never does this, because only a `MutexGuard` can unlock.
      | .mutex _ _ => .stop
      | .cell t k => (need (s.send y)).bind fun q => .ask (.unlock t k q.1) q.2 fun _ => .ok q.2
      | _ => .fault
  | k + 1, .block b, s =>
    (exec fns k b s).bind (St.leave s.n)
  | k + 1, .ite c a b, s =>
    (need (s.loadInt c)).bind fun n => exec fns k (.block (if n ≠ 0 then a else b)) s
  | k + 1, .while c b, s =>
    (need (s.loadInt c)).bind fun n =>
      if n ≠ 0 then (exec fns k (.block b) s).bind (exec fns k (.while c b)) else .ok s
  | _ + 1, .split y, s =>
    (need (s.take y)).bind fun p => match p.1 with
      | .pr a b => .ok ((p.2.declare a).declare b)
      | _ => .fault
  | k + 1, .when y a b, s =>
    (need (s.take y)).bind fun p => match p.1 with
      | .inl _ v => (exec fns k a (p.2.declare v)).bind (St.leave s.n)
      | .inr _ v => (exec fns k b (p.2.declare v)).bind (St.leave s.n)
      | _ => .fault
  | k + 1, .peek m ta tb pl a b, s =>
    (need (s.loadAt m pl)).bind fun r =>
      let point (t : Ty) (d : Step) : St := { s with next := s.next + 1 }.declare
        (.ptr ⟨m, r.loc.root, r.loc.path ++ [d], r.loc.stamp, t, s.next, r.via.on [d]⟩)
      match r.val with
      | .inl _ _ => (exec fns k a (point ta .inl)).bind (St.leave s.n)
      | .inr _ _ => (exec fns k b (point tb .inr)).bind (St.leave s.n)
      | _ => .fault
  | k + 1, .scope b, s => (exec fns k b s).arrive.bind (St.leave s.n)
  | _ + 1, .exit j, s => .left j s
  | _ + 1, .stop, _ => .stop
  | k + 1, .call f ys, s =>
    match fns[f]? with
    | none => .fault
    | some b =>
      (St.pass ys (s.declare .moved)).bind fun s1 => (exec fns k (b.shift s.n) s1).done.bind (St.leave (s.n + 1))
  -- The value is read before the arguments are moved. Only its function counts, not its type.
  | k + 1, .callv y ys, s =>
    (need (s.take y)).bind fun p => match p.1 with
      | .fn f _ => match fns[f]? with
        | none => .fault
        | some b =>
          (St.pass ys (p.2.declare .moved)).bind fun s1 => (exec fns k (b.shift s.n) s1).done.bind (St.leave (s.n + 1))
      | _ => .fault
  | _ + 1, .spawn f ys, s => (need (s.sendAll ys)).bind fun p => .ask (.spawn f p.1) p.2 fun _ => .ok p.2
  | k + 1, .close d y, s =>
    (need (s.take d)).bind fun p => match p.1 with
      | .due f c => if s.mem c then exec fns k (.call f [y]) { p.2 with mem := s.mem.set c false, log := f :: s.log } else .fault
      | _ => .fault
  | k + 1, .given x b, s =>
    if x < s.n then match s.vals x with
      | .moved => .ok s
      | _ => exec fns k (.block b) s
    else .fault
  | _ + 1, .free x, s =>
    if x < s.n then (need ((s.vals x).drop s.mem)).bind fun m => .ok { s.setVal x .moved with mem := m } else .fault
  | k + 1, .first y a b, s =>
    (need (s.loadBuf true ⟨y, []⟩)).bind fun r => match r.items with
      | .cons v rest => (exec fns k a ((s.write r.loc (.own r.c r.t rest)).declare v)).bind (St.leave s.n)
      | _ => exec fns k (.block b) { s.setVal y .moved with mem := s.mem.set r.c false }

/-- Run a whole program. -/
def run (fns : List Stmt) (fuel : Nat) (p : Stmt) : Out St := (exec fns fuel (.block p) .init).done

end Kraken
