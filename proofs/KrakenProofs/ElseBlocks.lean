import KrakenProofs.Closing
/-! # A block after `else` that goes on

`let x = load() else err { print(err); 0 }`: the last line of the block is the value. This needs no rule of its own. It is a `when`
with two branches that both go on, and each of them gives `x` its value. So the theorems hold for it, and after the block the
checker knows what both ways have in common: `x` can point at everything that one of them points at, and what one of them moved
is gone. A block that leaves is the same `when` with a `return` in this branch. -/
namespace Kraken.Examples
open Rhs Stmt

/-- `let s = str()` in variable 0, and `o: str?` in variable 2, which is `none` or has a text. -/
def orNone (isNone : Bool) : List Stmt :=
  letv (new .int) :: if isNone then [letv (int 0), letv (inl str 1)] else [letv (new .int), letv (inr .int 1)]
def eitherWay (f : Bool → Bool) : Bool := f true && f false

/-! ## The value can point at two places -/

/-- `let p = &o else { &s }`, with `p` in variable 3 -/
def pointer (n : Bool) : List Stmt := orNone n ++ [decl (.ref false str),
  peek false .int str (var 2 []) (prog [letv (borrow false str (var 0 [])), assign 3 5]) (assign 3 4)]
#guard eitherWay fun n => good (pointer n ++ [letv (len (deref 3 []))])
-- after it, neither `s` nor `o` can change while `p` is in use, whichever way the program came
#guard eitherWay fun n => badLast (pointer n ++ [letv (int 1), push (var 0 []) 4, letv (len (deref 3 []))])
#guard eitherWay fun n => badLast (pointer n ++ [letv (int 0), letv (inl str 4), assign 2 5, letv (len (deref 3 []))])
#guard bad (pointer false ++ [letv (int 0), letv (inl str 4), assign 2 5, letv (len (deref 3 []))]) .fault
#guard eitherWay fun n => good (pointer n ++ [letv (len (deref 3 [])), letv (int 1), push (var 0 []) 5])
-- let p = &o else { let t = str(); &t }
#guard eitherWay fun n => badLast (orNone n ++ [decl (.ref false str),
  peek false .int str (var 2 []) (prog [letv (new .int), letv (borrow false str (var 5 [])), assign 3 6]) (assign 3 4), letv (len (deref 3 []))])

/-! ## The block moves something -/

/-- `let x = o else { s }`, with `x` in variable 3 -/
def moves (n : Bool) (more : List Stmt) : List Stmt := orNone n ++ [decl str, .when 2 (prog (assign 3 0 :: more)) (assign 3 4)]
#guard eitherWay fun n => good (moves n [] ++ [letv (len (var 3 []))])
-- `s` can be gone after it, and nothing is freed twice
#guard eitherWay fun n => badLast (moves n [] ++ [letv (len (var 0 []))])
#guard bad (moves true [] ++ [letv (len (var 0 []))]) .fault
-- let x = o else { let y = s; s = str(); y }
#guard eitherWay fun n => good (moves n [letv (new .int), assign 0 5] ++ [letv (len (var 3 [])), letv (len (var 0 []))])
-- the block leaves after the move: let x = o else { return s }
#guard good (moves false [stop] ++ [letv (len (var 0 []))])

/-! ## The error points at something -/

/-- `let n = check(&s) else err { .. }`: the error in variable 2 is a `&str` into `s`, and `n` is variable 3. -/
def points (block : List Stmt) : List Stmt := [letv (new .int), letv (borrow false str (var 0 [])), letv (inl .int 1), decl .int,
  .when 2 (prog block) (assign 3 4)]
-- { let n = err.len(); s.push(1); n }
#guard good (points [letv (len (deref 4 [])), letv (int 1), push (var 0 []) 6, assign 3 5] ++ [letv (len (var 0 []))])
-- { s.push(1); err.len() }
#guard !accepts [] (prog (points [letv (int 1), push (var 0 []) 5, letv (len (deref 4 [])), assign 3 6]))

end Kraken.Examples
