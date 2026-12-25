import KrakenProofs.MovedOut
/-! # Function values

A function can be kept in a variable, a list or a struct, and be called from there. Whoever calls it only sees the type, and
a type can say more than the function does. `runs_fits` and `runs_value` in `Soundness.lean` prove that such a call is safe
if `fits` accepts the pair. The results about whole programs then hold for programs with function values too.

In the small language, a function type is an entry in the program's list of functions, where only the signature counts. The
pairs `(f, n)` of a function and a type that a program uses are listed next to it, and the checker looks at each of them. -/
namespace Kraken

/-- A value of a function type always has a function that is in the program, and its body does what the type says. So a call
through it finds something to run, whatever happened to the value on the way. -/
theorem value_has_function [Defs] {fns : List Fn} (hF : Checked fns) {fuel : Nat} {v : Val} {n : Nat} {S : Fn}
    (hv : v.wt false (.fn n)) (hS : fns[n]? = some S) : ∃ f F, v = .fn f n ∧ fns[f]? = some F ∧ Runs fns fuel F.body S := by
  cases v <;> simp only [Val.wt] at hv
  obtain ⟨rfl, hv⟩ := hv
  obtain ⟨F, h1, h2⟩ := runs_value hF (exec_ok hF fuel) hv hS
  exact ⟨_, F, rfl, h1, h2⟩

namespace Examples
open Rhs Stmt

/-- The type of a function. -/
def Fn.type (F : Fn) : Fn := { F with body := .stop }

/-- The same as `goodF`, `badF` and `badLastF`, for a program that uses these pairs of a function and a type. -/
def goodV (pairs : List (Nat × Nat)) (fns : List Fn) (l : List Stmt) : Bool :=
  let _ : Defs := .of [] pairs
  accepts fns (prog l) && run fns (prog l) == .clean
def badV (pairs : List (Nat × Nat)) (fns : List Fn) (l : List Stmt) (r : Result) : Bool :=
  let _ : Defs := .of [] pairs
  fns.all (checkFn fns) && !accepts fns (prog l) && run fns (prog l) == r
def badLastV (pairs : List (Nat × Nat)) (fns : List Fn) (l : List Stmt) : Bool :=
  let _ : Defs := .of [] pairs
  accepts fns (prog l.dropLast) && !accepts fns (prog l)

/-! ## What the result borrows from -/

-- fn either(names: &[str], key: &str) -> &str { return key }
def either : Fn := { pick with ret := .new (.ref false str) [within 0, at0 1], body := assign 0 2 }
/-- `fn(names: &[str], key: &str) -> &str from names`, and the same without `from`. -/
abbrev fromNames := Fn.type pick
abbrev fromBoth := Fn.type either
#guard fits fromNames pick && fits fromBoth pick && fits fromBoth either && !fits fromNames either

/-- Functions 0 and 1, and types 2 and 3. -/
def picks : List Fn := [pick, either, fromNames, fromBoth]
-- let names = [str()]; let key = str(); let f: <type n> = <function f>; let p = f(&names, &key)
def chosen (f n : Nat) (more : List Stmt) : List Stmt := [letv (new str), letv (new .int), push (var 0 []) 1, letv (new .int),
  letv (borrow false strs (var 0 [])), letv (borrow false str (var 2 [])), letv (fn f n), callv 5 [3, 4]] ++ more
/-- `move key; p.len()` -/
def dropKey : List Stmt := [letv (move 2), letv (len (deref 6 []))]

#guard goodV [(0, 2)] picks (chosen 0 2 dropKey)
-- if the type has no `from`, the caller has to keep `key`, whatever the function does
#guard badLastV [(0, 3)] picks (chosen 0 3 dropKey) && goodV [(0, 3)] picks (chosen 0 3 [letv (len (deref 6 []))])
-- `either` doesn't fit in the type with `from names`. With it, the caller would use freed memory
#guard badV [(1, 2)] picks (chosen 1 2 dropKey) .fault
-- a pair has to be in the list, and a function type isn't a function that can be used as something else
#guard badV [] picks (chosen 1 2 dropKey) .fault

/-! ## What is stored -/

/-- `fn(out: &mut [&str], a: &str, note: &str)`, which stores nothing. -/
def storesNot : Fn := { Fn.type put with ghosts := [kept refs [at0 1], seen str [], seen str [], seen str []] }
/-- `fn(out: &mut [&str] from a, note, a: &str, note: &str)` -/
def storesMore : Fn := { Fn.type put with ghosts := [kept refs [at0 1, at0 2, at0 3], seen str [], seen str [], seen str []] }
#guard fits (Fn.type put) put && fits storesMore put && !fits storesNot put && !fits put storesMore

-- let a = str(); let l = []; let f: <type n> = put; f(&mut l, &a, &a); let x = <then>; l[0].len()
def putThrough (n : Nat) (then_ : Rhs) : List Stmt := [letv (new .int), letv (new (.ref false str)), letv (borrow true refs (var 1 [])),
  letv (borrow false str (var 0 [])), letv (borrow false str (var 0 [])), letv (fn 0 n), callv 5 [2, 3, 4], letv then_,
  letv (int 0), letv (item false (.ref false str) (var 1 []) 8), letv (copy (deref 9 [])), letv (len (deref 10 []))]
#guard badV [(0, 1)] [put, storesNot] (putThrough 1 (move 0)) .fault
#guard goodV [(0, 1)] [put, storesMore] (putThrough 1 (int 0)) && badV [(0, 1)] [put, storesMore] (putThrough 1 (move 0)) .fault

/-! ## Values that were moved out of a `&mut`

`next` moves a `Pair` out of a queue, and `header` makes one that points at the queue's name. Both return a `Pair`. A caller
of `fn(&mut Queue) -> Pair` goes on using the queue, so only `next` fits there. -/

#guard fits (Fn.type nextOf) nextOf && !fits (Fn.type nextOf) header && fits (Fn.type header) nextOf
/-- `firstOf` with a function value, in variable 8. -/
def firstVia (f : Nat) : List Stmt := (firstOf []).dropLast ++ [letv (fn f 2), callv 8 [7], letv (move 6), letv (len (var 9 [a, go]))]
#guard goodV [(0, 2)] [nextOf, header, Fn.type nextOf] (firstVia 0)
#guard badV [(1, 2)] [nextOf, header, Fn.type nextOf] (firstVia 1) .fault

/-! ## Passing a function on -/

-- fn apply(f: fn(names: &[str], key: &str) -> &str from names, names: &[str], key: &str) -> &str from names { return f(names, key) }
def apply : Fn := { pick with params := .new (.fn 2) [] :: pick.params, body := prog [callv 1 [2, 3], assign 0 4] }
-- the same, but the type of `f` has no `from`
def applyAny : Fn := { apply with params := .new (.fn 3) [] :: pick.params }
#guard checkFn picks apply && !checkFn picks applyAny

-- let f: fn(..) -> &str from names = pick; let g: fn(..) -> &str = f; g(&names, &key)
def twice (n k : Nat) (more : List Stmt) : List Stmt := (chosen 0 n more).flatMap fun s => match s with
  | .callv y ys => [letv (recast y k), callv 6 ys]
  | s => [s]
#guard goodV [(0, 2), (2, 3)] picks (twice 2 3 [letv (len (deref 7 []))])
-- a type that says more can't become one that says less, although `pick` itself would fit
#guard badV [(0, 3), (3, 2)] picks (twice 3 2 [letv (len (deref 7 []))]) .clean

/-! ## In a list

A `&mut [fn(..) -> &str from names]` can't be used as a `&mut [fn(..) -> &str]`, although each function in the list could.
Something else could put `either` in, and the owner of the list would call it as if it only gave `names` back. -/

-- let l: [<type 2>] = []; let q: &mut [<type n>] = &mut l; q.push(either); let f = l[0]; let p = f(&names, &key); move key; p.len()
def inList (n : Nat) : List Stmt := [letv (new str), letv (new .int), push (var 0 []) 1, letv (new .int),
  letv (borrow false strs (var 0 [])), letv (borrow false str (var 2 [])),
  letv (new (.fn 2)), letv (borrow true (.own (.fn n)) (var 5 [])), letv (fn 1 n), push (deref 6 []) 7,
  letv (int 0), letv (item false (.fn 2) (var 5 []) 8), letv (copy (deref 9 [])), callv 10 [3, 4],
  letv (move 2), letv (len (deref 11 []))]
#guard badV [(1, 3)] picks (inList 3) .fault
-- with `pick` and the right type it works, and a function can be read from the list again and again
#guard goodV [(0, 2)] picks ((inList 2).map fun s => match s with | .letv (.fn _ n) => .letv (.fn 0 n) | s => s)

end Examples
end Kraken
