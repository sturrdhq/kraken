import KrakenProofs.Auto
import KrakenProofs.Examples
/-! # Small programs with values that close themselves, checked and run by Lean every time the proofs are built

Each program is written without the closing. `Auto` puts it in. The comments show the program in Kraken. -/
namespace Kraken.Examples
open Rhs Stmt

/-- Accepted, runs without a fault or a leak, and closes in this order. Each number is the function that closed. -/
def closes (fns : List Fn) (l : List Stmt) (order : List Nat) (ends : List Nat := []) : Bool :=
  acceptsAuto ends fns (prog l) && match runAuto ends fns 900 (prog l) with
    | .ok s => (List.range s.next).all (fun c => !s.mem c) && s.log.reverse == order
    | _ => false

/-- The functions are fine, but the program isn't accepted. `r` is what happens if it runs anyway. -/
def refused (fns : List Fn) (l : List Stmt) (r : Result) (ends : List Nat := []) : Bool :=
  (autoFns ends fns).all (checkFn (autoFns ends fns)) && !acceptsAuto ends fns (prog l) &&
    ending (runAuto ends fns 900 (prog l)) == r

/-- Accepted without the last statement, but not with it. -/
def lastRefused (fns : List Fn) (l : List Stmt) : Bool := acceptsAuto [] fns (prog l.dropLast) && !acceptsAuto [] fns (prog l)

/-! ### Values without pointers

struct A { text: [int], auto fn close(self) { } }     // closed by function 0
struct B { a: A, b: A, auto fn close(self) { } }      // closed by function 1
-/

abbrev tA := Ty.pair (.due 0) str
abbrev tB := Ty.pair (.due 1) (.pair tA tA)
def closeA : Fn where
  ghosts := []
  ret := nothing
  params := [.new str []]
  body := skip
def closeB : Fn where
  ghosts := []
  ret := nothing
  params := [.new (.pair tA tA) []]
  body := skip
abbrev AB := [closeA, closeB]
/-- Three statements that make an `A`. It is in the last of the three new variables, and `x` is the first of them. -/
def newA (x : Nat) : Stmt := prog [letv (due 0), letv (new .int), letv (pair x (x + 1))]
/-- An `A` in `x + 2`, an `A` in `x + 5`, and a `B` made of them in `x + 8`. -/
def newB (x : Nat) : Stmt :=
  prog [newA x, newA (x + 3), letv (due 1), letv (pair (x + 2) (x + 5)), letv (pair (x + 6) (x + 7))]

#guard closes AB [newA 0] [0]
-- a value closes before its own fields
#guard closes AB [newB 0] [1, 0, 0]
-- the last variable closes first
#guard closes AB [newA 0, newB 3] [1, 0, 0, 0]
#guard closes AB [newB 0, newA 9] [0, 1, 0, 0]
-- without `Auto`, this isn't accepted, and the run ends with a fault
#guard !accepts AB (newA 0) && run AB (newA 0) == .fault

/-! ### Closing early, moving and overwriting -/

/-- `x.close()`. The new variables are `n`, `n + 1` and `n + 2`. -/
def shut (x n : Nat) : Stmt := prog [split x, close n (n + 1)]
-- let x = A(..); x.close(): it doesn't close again at the end
#guard closes AB [newA 0, shut 2 3] [0]
-- let x = A(..); let y = A(..); x.close()
#guard closes AB [newA 0, newB 3, shut 2 12] [0, 1, 0, 0]
-- x.close(); x.close()
#guard refused AB [newA 0, shut 2 3, shut 2 6] .fault
-- closing only the marker of a value that was closed already
#guard refused AB [newA 0, split 2, close 3 4, letv (new .int), close 3 6] .fault
-- if c { x.close() }: it closes once, whether `c` holds or not
#guard closes AB [newA 0, letv (int 1), ite 3 (shut 2 4) skip] [0] && closes AB [newA 0, letv (int 0), ite 3 (shut 2 4) skip] [0]
-- if c { let y = x; }: `y` closes at the end of its block, and `z` after that
#guard closes AB [newB 0, newA 9, letv (int 1), ite 12 (letv (move 8)) skip] [1, 0, 0, 0] &&
  closes AB [newB 0, newA 9, letv (int 0), ite 12 (letv (move 8)) skip] [0, 1, 0, 0]
-- x = A(..): the old value closes, and the new one at the end
#guard closes AB [newA 0, newA 3, assign 2 5] [0, 0]
-- let y = x; x = A(..): `x` has no old value
#guard closes AB [newA 0, letv (move 2), newA 4, assign 2 6] [0, 0]
-- z.a = A(..): the old `z.a` closes first, and `z` at the end
#guard closes AB [newB 0, newA 9, store (var 8 [b, a]) 11] [0, 1, 0, 0]
-- let r = &mut z; r.a = A(..)
#guard closes AB [newB 0, newA 9, letv (borrow true tB (var 8 [])), store (deref 12 [b, a]) 11] [0, 1, 0, 0]
-- a field can't be moved out of a value that still has to close
#guard refused AB [newB 0, split 8, split 10] .fault

/-! ### Inside other values -/

-- let x: A? = A(..), and `none`
#guard closes AB [newA 0, letv (inr .int 2)] [0] && closes AB [letv (int 0), letv (inl tA 0)] []
-- let y = x else { return }
#guard closes AB [.scope (prog [newA 0, letv (inr .int 2), .when 3 (.exit 0) skip, newB 4])] [0, 1, 0, 0]
-- let y = x.take()
#guard closes AB [newA 0, letv (inr .int 2), letv (Rhs.take tA (var 3 [])), newB 5] [1, 0, 0, 0]
-- a list closes its items from first to last: [A(..), B(..)]
#guard closes AB [newA 0, letv (inl tB 2), newB 4, letv (inr tA 12), letv (new (.sum tA tB)), push (var 14 []) 3, push (var 14 []) 13]
  [0, 1, 0, 0]
#guard closes AB [newA 0, letv (inl tB 2), newB 4, letv (inr tA 12), letv (new (.sum tA tB)), push (var 14 []) 13, push (var 14 []) 3]
  [1, 0, 0, 0]
-- an item that was taken out with `pop()` closes by itself
#guard closes AB [newA 0, newA 3, letv (new tA), push (var 6 []) 2, push (var 6 []) 5, block (letv (pop (var 6 []))), newB 7] [0, 1, 0, 0, 0]
-- a struct that doesn't close itself, but has a field that does
#guard closes AB [newA 0, letv (new .int), letv (pair 3 2)] [0]
/-- `fn end(x: Nest) { }`. It takes a value whose type contains itself, and does nothing, so everything in it closes. -/
def endNest : Fn where
  ghosts := []
  ret := nothing
  params := [.new nest []]
  body := skip
-- let n = Nest(A(..), Nest(A(..), none)), and `n.next = none`
def nests : List Stmt := [newA 0, letv (int 0), letv (inl (.box (.name 5)) 3), letv (pair 2 4), letv (box (.name 5) 5),
  letv (inr .int 6), newA 8, letv (pair 10 7)]
#guard closes [closeA, endNest] nests [0, 0] (ends := [0, 0, 0, 0, 0, 1])
#guard closes [closeA, closeB, endNest] (nests ++ [letv (int 0), letv (inl (.box (.name 5)) 12), store (var 11 [b]) 13, newB 14])
  [0, 1, 0, 0, 0] (ends := [0, 0, 0, 0, 0, 2])

/-! ### Functions -/

-- fn eat(x: A) { }: a parameter closes when the function ends
def eat : Fn where
  ghosts := []
  ret := nothing
  params := [.new tA []]
  body := skip
-- fn make() -> A { let other = B(..); return A(..) }: the result doesn't close here
def make : Fn where
  ghosts := []
  ret := .new tA []
  params := []
  body := .scope (prog [newB 1, newA 10, assign 0 12, .exit 0])
#guard closes [closeA, closeB, eat] [newA 0, call 2 [2], newB 4] [0, 1, 0, 0]
#guard closes [closeA, closeB, make] [call 2 [], newB 1] [1, 0, 0, 1, 0, 0, 0]

/-! ### Leaving early -/

-- let x = A(..); { let y = B(..); return }
#guard closes AB [.scope (prog [newA 0, block (prog [newB 3, .exit 0])])] [1, 0, 0, 0]
-- the same, but only `x` exists already
#guard closes AB [.scope (prog [newA 0, letv (int 1), ite 3 (.exit 0) skip, newB 4])] [0]
-- while n { n -= 1; let x = A(..); if c { break } }, then with `continue`, and with neither
#guard closes AB [letv (int 2), letv (int 1), loop 0 2 [newA 4, ite 1 (.exit 1) skip], newB 2] [0, 1, 0, 0]
#guard closes AB [letv (int 2), letv (int 1), loop 0 2 [newA 4, ite 1 (.exit 0) skip], newB 2] [0, 0, 1, 0, 0]
#guard closes AB [letv (int 2), letv (int 1), loop 0 2 [newA 4], newB 2] [0, 0, 1, 0, 0]
-- let y = try f(x): `x` closes if `f` fails, and `y` closes at the end if it doesn't
#guard closes AB [.scope (prog [newB 0, letv (int 0), letv (inl tA 9), .when 10 (.exit 0) skip])] [1, 0, 0]
#guard closes AB [.scope (prog [newB 0, newA 9, letv (inr .int 11), .when 12 (.exit 0) (assign 11 13)])] [0, 1, 0, 0]

/-! ### Values with pointers

Closing is a use of all the pointers in the value. What `close` does with them is in the signature of its function, so
the three kinds in `src/checker/closing.rs` don't need rules of their own here.

struct Look { list: &[int], auto fn close(self) { print(self.list.len()) } }            // 0: reads
struct Log { list: &mut [int], auto fn close(self) { self.list.push(1) } }               // 1: changes
struct Keep { list: &mut [&[int]], text: &[int], auto fn close(self) { self.list.push(self.text) } }   // 2: stores
-/

abbrev sight := Ty.ref false str
abbrev tLook := Ty.pair (.due 0) sight
abbrev tLog := Ty.pair (.due 1) strm
abbrev keepF := Ty.pair (.ref true refs) sight
def closeLook : Fn where
  ghosts := [seen str []]
  ret := nothing
  params := [.new sight [at0 0]]
  body := letv (len (deref 1 []))
def closeLog : Fn where
  ghosts := [kept str []]
  ret := nothing
  params := [.new strm [mut0 0]]
  body := prog [letv (int 1), push (deref 1 []) 2]
def closeKeep : Fn where
  ghosts := [kept refs [at0 1, at0 2], seen str [], seen str []]
  ret := nothing
  params := [.new keepF [toAll 0 [a], ⟨2, [], false, true, false, false, [b]⟩]]
  body := prog [letv (copy (var 1 [b])), push (var 1 [a, go]) 2]
abbrev LK := [closeLook, closeLog, closeKeep]
/-- `Look(&x)`, in variable `n + 2`. -/
def newLook (x n : Nat) : Stmt := prog [letv (due 0), letv (borrow false str (var x [])), letv (pair n (n + 1))]
/-- `Log(&mut x)`, in variable `n + 2`. -/
def newLog (x n : Nat) : Stmt := prog [letv (due 1), letv (borrow true str (var x [])), letv (pair n (n + 1))]
/-- `Keep(&mut list, &x)`, in variable `n + 4`. -/
def newKeep (list x n : Nat) : Stmt := prog [letv (due 2), letv (borrow true refs (var list [])), letv (borrow false str (var x [])),
  letv (pair (n + 1) (n + 2)), letv (pair n (n + 3))]

-- let s = []; let x = Look(&s)
#guard closes LK [letv (new .int), newLook 0 1] [0]
-- let x; let s = []; x = Look(&s): `s` is freed before `x` closes
#guard refused LK [decl tLook, letv (new .int), newLook 1 2, assign 0 4] .fault
-- ... which is fine if `x` closes early
#guard closes LK [decl tLook, letv (new .int), newLook 1 2, assign 0 4, shut 0 5] [0]
-- let x = Look(&s); let t = s
#guard refused LK [letv (new .int), newLook 0 1, letv (move 0)] .fault
-- let x = Look(&s); s.push(1): this could move the items that `x` still reads
#guard lastRefused LK [letv (new .int), newLook 0 1, letv (int 1), push (var 0 []) 4]
-- let x = Look(&s); s.len()
#guard closes LK [letv (new .int), newLook 0 1, letv (len (var 0 []))] [0]

-- let x = Log(&mut s); s.len(): `x` still changes `s`
#guard lastRefused LK [letv (new .int), newLog 0 1, letv (len (var 0 []))]
-- ... but not after x.close(), or after its block
#guard closes LK [letv (new .int), newLog 0 1, shut 3 4, letv (len (var 0 []))] [1]
#guard closes LK [letv (new .int), block (newLog 0 1), letv (len (var 0 []))] [1]
-- if c { x.close(); s.push(1) }: `x` is gone in that branch, and closes at the end in the other one
#guard closes LK [letv (new .int), newLog 0 1, letv (int 1), ite 4 (prog [shut 3 5, letv (int 1), push (var 0 []) 8]) skip] [1] &&
  closes LK [letv (new .int), newLog 0 1, letv (int 0), ite 4 (prog [shut 3 5, letv (int 1), push (var 0 []) 8]) skip] [1]
-- if c { x.close() }; s.push(1): `x` may still have to close
#guard refused LK [letv (new .int), newLog 0 1, letv (int 1), ite 4 (shut 3 5) skip, letv (int 1), push (var 0 []) 5] .clean
-- let p = &s[0] in the block of `x`, and used after it
#guard refused LK [letv (new .int), letv (int 5), push (var 0 []) 1, decl (.ref false .int),
  block (prog [newLog 0 4, letv (int 0), letv (item false .int (var 6 [b, go]) 7), assign 3 8]), letv (copy (deref 3 []))] .fault
-- x = Log(&mut *x.list): closing the old value changes what the new one points at
#guard !acceptsAuto [] LK (prog [letv (new .int), newLog 0 1, letv (due 1), letv (borrow true str (var 3 [b, go])), letv (pair 4 5), assign 3 6])
-- a list of them that all change the same data
#guard refused LK [letv (new .int), letv (new tLog), newLog 0 2, push (var 1 []) 4, newLog 0 5, push (var 1 []) 7] .clean

-- let l = []; let s = []; { let x = Keep(&mut l, &s) }; l[0].len(), with `l` declared first
def later (n : Nat) : Stmt := prog [letv (int 0), letv (item false sight (var 0 []) n), letv (copy (deref (n + 1) [])), letv (len (deref (n + 2) []))]
#guard closes LK [letv (new sight), letv (new .int), block (newKeep 0 1 2), later 2] [2]
-- { let s = []; let x = Keep(&mut l, &s) }; l[0].len(): `x` stores a pointer to `s`, which is gone
#guard refused LK [letv (new sight), block (prog [letv (new .int), newKeep 0 1 2]), later 1] .fault
-- ... also if it closes because it is overwritten, or at the end of a statement, or with an early `return`
#guard refused LK [letv (new sight), letv (new .int), newKeep 0 1 2,
  block (prog [letv (new .int), newKeep 0 7 8, shut 12 13]), later 7] .fault
#guard refused LK [letv (new sight), .scope (prog [letv (new .int), newKeep 0 1 2, .exit 0]), later 1] .fault
-- ... or if it is in a list
#guard refused LK [letv (new sight), block (prog [letv (new .int), letv (new (.pair (.due 2) keepF)), newKeep 0 1 3, push (var 2 []) 7]), later 1] .fault
-- `l` isn't used any more: fine
#guard closes LK [letv (new sight), block (prog [letv (new .int), newKeep 0 1 2])] [2]

/-! `close` can't store a pointer to the value's own data, because that data is gone when `close` ends.

struct Own { list: &mut [&[int]], text: [int], auto fn close(self) { self.list.push(&self.text) } } -/
def closeOwn : Fn where
  ghosts := [kept refs [at0 1], seen str []]
  ret := nothing
  params := [.new (.pair (.ref true refs) str) [toAll 0 [a]]]
  body := prog [letv (borrow false str (var 1 [b])), push (var 1 [a, go]) 2]
#guard !checkFn [] (Auto.fn ⟨[.int], []⟩ closeOwn)

/-! What a function returns can't point into something that closing its parameters changes.

fn view(x: Log) -> &mut [int] from x { return &mut *x.list }, and the same with `Look` -/
def view : Fn where
  ghosts := [kept str []]
  ret := .new strm [mut0 0]
  params := [.new tLog [toStr 0 [b]]]
  body := prog [letv (borrow true str (var 1 [b, go])), assign 0 2]
def viewLook : Fn where
  ghosts := [seen str []]
  ret := .new sight [at0 0]
  params := [.new tLook [⟨0, [], false, true, false, false, [b]⟩]]
  body := prog [letv (copy (var 1 [b])), assign 0 2]
#guard !(autoFns [] (LK ++ [view])).all (checkFn (autoFns [] (LK ++ [view])))
#guard (autoFns [] (LK ++ [viewLook])).all (checkFn (autoFns [] (LK ++ [viewLook])))
#guard closes (LK ++ [viewLook]) [letv (new .int), newLook 0 1, call 3 [3], letv (len (deref 4 []))] [0]
end Kraken.Examples
