import KrakenProofs.Closing
/-! # The order inside one statement

`xs = { r = &xs[0]; [str()] }` is one statement, but a lot happens in it: the block runs, then the old list is freed, then the new
one goes in its place. The small language here has no such statements. Each part is a step of its own, in the order in which Kraken
runs them, and a part that only sometimes runs is in an `ite` or a `when`. So the theorems hold for the order inside a statement too.
`compare.py` writes the steps of each statement in this order.

Kraken's compiler checked some of these parts in another order, or as if they always run. That gave five kinds of programs that used
freed memory. Here is one of each. Every program has its steps in the right order, where the proven checker refuses it. After it come
the same steps as the compiler saw them, and those are accepted: the checker was right about them, but they weren't what ran.

A text is a list of numbers here. `xs = []` frees the texts in `xs`, and then a pointer to one of them leads nowhere. -/
namespace Kraken.Examples
open Rhs Stmt

/-- let mut xs = [str()]; let other = str(); let c = ..
`xs` is variable 0, `other` is 2, 3 has the number 0 for `xs[0]`, `c` is 4, and the next variable is 5. -/
def start (c : Int) : List Stmt := [letv (new str), letv (new .int), push (var 0 []) 1, letv (new .int), letv (int 0), letv (int c)]
/-- `&xs[0]`, in a new variable -/
def look0 : Stmt := letv (item false str (var 0 []) 3)
/-- `xs = []`, where the next variable is `n`. It adds one variable. -/
def clear (n : Nat) : List Stmt := [letv (new str), assign 0 n]
/-- `xs = [str()]`. It adds two variables. -/
def renew (n : Nat) : List Stmt := [letv (new str), letv (new .int), push (var n []) (n + 1), assign 0 n]
/-- `r.len()` -/
def read (r : Nat) : Stmt := letv (len (deref r []))

/-! ## 1. A part that may not run

let mut r = &xs[0]
let b = c && { r = &other; true }
xs = []
r.len()

If `c` is false, `r` still points into `xs`. -/

/-- `{ r = &other; true }`, where `r` is variable 5. The value goes to variable `b`, and the next variable is `n`. -/
def other_ (b n : Nat) : Stmt := prog [letv (borrow false str (var 2 [])), assign 5 n, letv (int 1), assign b (n + 1)]
/-- The part that runs in place of it: the value is `v`. -/
def without (v : Int) (b n : Nat) : Stmt := prog [letv (int v), assign b n]
/-- `r` is variable 5, and `b` is 6 -/
def andThen (c : Int) : List Stmt := start c ++ [look0, decl .int, ite 4 (other_ 6 7) (without 0 6 7)]
def orThen (c : Int) : List Stmt := start c ++ [look0, decl .int, ite 4 (without 1 6 7) (other_ 6 7)]
-- with `c = false`, `c && ..` leaves the old pointer, and the checker refuses the program for every `c`
#guard badLast (andThen 0 ++ clear 7 ++ [read 5]) && run [] (prog (andThen 0 ++ clear 7 ++ [read 5])) == .fault
#guard badLast (andThen 1 ++ clear 7 ++ [read 5]) && run [] (prog (andThen 1 ++ clear 7 ++ [read 5])) == .clean
-- `c || ..` is the other way around
#guard bad (orThen 1 ++ clear 7 ++ [read 5]) .fault && bad (orThen 0 ++ clear 7 ++ [read 5]) .clean
-- let b = q else { r = &other; true }, where `q` is a `bool?` in variable 6, and `b` is 7
def orValue (q : Rhs) : List Stmt := start 1 ++ [look0, letv q, decl .int, .when 6 (other_ 7 9) (assign 7 8)]
#guard bad (orValue (inr .int 4) ++ clear 8 ++ [read 5]) .fault && bad (orValue (inl .int 4) ++ clear 8 ++ [read 5]) .clean
-- without `r.len()`, or if both parts change `r`, all is fine
#guard [0, 1].all fun c => good (andThen c ++ clear 7) && good (orThen c ++ clear 7)
#guard [0, 1].all fun c => good (start c ++ [look0, decl .int, ite 4 (other_ 6 7) (other_ 6 7)] ++ clear 7 ++ [read 5])
-- what the compiler saw: the right side always runs
#guard good (start 0 ++ [look0, decl .int, block (other_ 6 7)] ++ clear 7 ++ [read 5])

/-! ## 2. A pointer to the target, made after the target was checked

let mut r = &other
xs = { r = &xs[0]; [str()] }
r.len() -/

/-- `r` is variable 5. The write comes last. -/
def intoTarget : List Stmt := start 0 ++ [letv (borrow false str (var 2 [])),
  block (prog ([look0, assign 5 6] ++ renew 7))]
#guard badLast (intoTarget ++ [read 5]) && run [] (prog (intoTarget ++ [read 5])) == .fault
-- xs.push({ r = &xs[0]; str() }): the items may move
def intoPush : List Stmt := start 0 ++ [letv (borrow false str (var 2 [])), block (prog [look0, assign 5 6, letv (new .int), push (var 0 []) 7])]
#guard good intoPush && badLast (intoPush ++ [read 5])
-- what the compiler saw: first the write, and then the pointer
#guard good (start 0 ++ [letv (borrow false str (var 2 [])),
  block (prog (renew 6 ++ [look0, assign 5 8])), read 5])

/-! ## 3. The pointer in the target changes before the write

let mut p1 = &other
let mut p2 = &other
let mut r = &mut p1
*r = { r = &mut p2; &xs[0] }
xs = []
p2.len()

The write goes to `p2`, because `r` leads there by then. -/

/-- `p1` is variable 5, `p2` is 6, and `r` is 7 -/
def twoPointers : List Stmt := start 0 ++ [letv (borrow false str (var 2 [])), letv (borrow false str (var 2 [])),
  letv (borrow true sight (var 5 []))]
def changesFirst : List Stmt := twoPointers ++ [block (prog [letv (borrow true sight (var 6 [])), assign 7 8, look0, store (deref 7 []) 9])]
#guard good (changesFirst ++ clear 8) && bad (changesFirst ++ clear 8 ++ [read 6]) .fault
-- `p1` didn't get the pointer. It may be used.
#guard good (changesFirst ++ clear 8 ++ [read 5])
-- what the compiler saw: the write goes to `p1`, and then `r` changes
def writesFirst : List Stmt := twoPointers ++ [block (prog [look0, store (deref 7 []) 8, letv (borrow true sight (var 6 [])), assign 7 9])]
#guard good (writesFirst ++ clear 8 ++ [read 6]) && bad (writesFirst ++ clear 8 ++ [read 5]) .fault

/-! ## 4. A value closes after its target changed

struct Look { list: &str, auto fn close(self) { print(self.list.len()) } }
xs = fresh(&Look(&xs[0]))

The `Look` has no name, so it closes at the end of the statement. That is after the write, which freed the text that `close` reads. -/

/-- `Look(&xs[0])`. The next variable is `n`, and the new value is in `n + 2`. -/
def lookAt (n : Nat) : Stmt := prog [letv (due 0), look0, letv (pair n (n + 1))]
#guard refused LK (start 0 ++ [block (prog (lookAt 5 :: renew 8))]) .fault
-- xs.push(text(&Look(&xs[0]))): the items may move
#guard !acceptsAuto [] LK (prog (start 0 ++ [block (prog [lookAt 5, letv (new .int), push (var 0 []) 8])]))
-- xs = { fresh(&Look(&xs[0])) }: now the `Look` closes at the end of its own block, before the write
#guard closes LK (start 0 ++ [block (prog [decl strs, block (prog [lookAt 6, letv (new str), assign 5 9]), assign 0 5])]) [0]
-- xs = fresh(&Look(&other)): it reads another text
#guard closes LK (start 0 ++ [block (prog (newLook 2 5 :: renew 8))]) [0]
-- what the compiler saw: the value closes, and then the write
#guard closes LK (start 0 ++ [block (lookAt 5), block (prog (renew 5))]) [0]

/-! ## 5. A block ends in the middle of a statement

first(&xs[0], { 0 }, change(&mut xs))

`first` still needs `&xs[0]` when `change` runs. The end of `{ 0 }` only ends the pointers that were made in that block, but the
compiler forgot all pointers of the statement there. -/

/-- `{ 0 }`, which goes to variable 6 -/
def zero_ : Stmt := block (prog [letv (int 0), assign 6 7])
/-- `change(&mut xs)`: this puts a new list in `xs`. The next variable is 7, and the last new one is 9. -/
def change : List Stmt := [letv (new str), letv (new .int), push (var 7 []) 8, letv (borrow true strs (var 0 [])), store (deref 9 []) 7]
/-- `&xs[0]` is in variable 5, and the value of `{ 0 }` in 6. Then `change` runs. -/
def inBetween : List Stmt := [look0, decl .int, zero_] ++ change
#guard bad (start 0 ++ [block (prog (inBetween ++ [read 5]))]) .fault
-- first({ 0 }, change(&mut xs), &xs[0]): the pointer is made after the change
#guard good (start 0 ++ [block (prog ([letv (int 0), decl .int, zero_] ++ change ++ [look0, read 10]))])
-- what the compiler saw: nothing needs the pointer any more
#guard good (start 0 ++ [block (prog inBetween)])

end Kraken.Examples
