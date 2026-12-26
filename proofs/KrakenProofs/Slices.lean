import KrakenProofs.Lists

/-! # Parts of lists: `xs[a..b]`

In Kraken, `xs[a..b]` is a `&[T]`: the address of item `a`, and a length. Here a `&[T]` is a list with a `&` to each item of the
part. Nothing is lost by that, because "the address plus `i`" is the pointer to item `a + i`, and nothing else is ever done with the
address. Every item of the part can go stale by itself, for example if the list grows and its items move. So the two results
(never a `fault`, never a leak) also cover a `&[T]`.

- `xs[a..b]` is `all`, and then `slice`, which keeps the items from `a` up to `b`. A range outside of the list stops the program.
- A part of a part is `clone`, and then `slice`. Kraken copies the address and the length, and here all pointers are copied.
- A `&[T; N]` that is used as a `&[T]` is a list with a `&` to each field, because a fixed array is a struct here.

A part keeps all of `xs` locked, as every pointer to an item does: the checker doesn't know which items are in it. -/

namespace Kraken.Examples
open Rhs Stmt

/-- `let v = pl[i..j]`, where the next variable is `n`. This adds four variables, and `v` is `n + 3`. -/
def cut (t : Ty) (pl : Place) (i j : Int) (n : Nat) : List Stmt := [letv (int i), letv (int j), letv (all false t pl), letv (slice (n + 2) n (n + 1))]
/-- The same for a `&[T]` in variable `v`: `let w = v[i..j]` -/
def cutPart (v : Nat) (i j : Int) (n : Nat) : List Stmt := [letv (int i), letv (int j), letv (clone (var v [])), letv (slice (n + 2) n (n + 1))]
/-- `v[i].len()`, where the items are texts. This adds three variables. -/
def lenAt (v : Nat) (i : Int) (n : Nat) : List Stmt := [letv (int i), letv (item false (.ref false str) (var v []) n), letv (len (deref (n + 1) [go]))]
/-- `for x in v { out.push(x.copy()) }`, where `out` is the last new variable. This adds one variable. -/
def copied (v n : Nat) : List Stmt := [letv (new str), .block (prog [letv (clone (var v [])), letv (int 1),
  .scope (.while (n + 2) (.scope (.first (n + 1) (prog [letv (clone (deref (n + 3) [])), push (var n []) (n + 4)]) (.exit 1))))])]

/-! ## What is in a part

`xs` is `["1", "2", "3"]`, in variable 0. The next variable is 7. -/

#guard makes (three ++ cut str (var 0 []) 0 2 7 ++ copied 10 11) 11 [[1], [2]]
#guard makes (three ++ cut str (var 0 []) 1 3 7 ++ copied 10 11) 11 [[2], [3]]
#guard makes (three ++ cut str (var 0 []) 0 3 7 ++ copied 10 11) 11 [[1], [2], [3]]
#guard [0, 1, 3].all fun i => makes (three ++ cut str (var 0 []) i i 7 ++ copied 10 11) 11 []
-- a range outside of the list stops the program: xs[2..9], xs[3..2], xs[-1..2], xs[4..4]
#guard [(2, 9), (3, 2), (-1, 2), (4, 4)].all fun p => accepts [] (prog (three ++ cut str (var 0 []) p.1 p.2 7)) &&
  run [] (prog (three ++ cut str (var 0 []) p.1 p.2 7)) == .stop
-- xs[1..3][1..2], and xs[1..3][0..3], which is outside of the part, but not of the list
#guard makes (three ++ cut str (var 0 []) 1 3 7 ++ cutPart 10 1 2 11 ++ copied 14 15) 15 [[3]]
#guard accepts [] (prog (three ++ cut str (var 0 []) 1 3 7 ++ cutPart 10 0 3 11)) &&
  run [] (prog (three ++ cut str (var 0 []) 1 3 7 ++ cutPart 10 0 3 11)) == .stop
-- v[1] and v[2] of a part with two items
#guard good (three ++ cut str (var 0 []) 1 3 7 ++ lenAt 10 1 11)
#guard run [] (prog (three ++ cut str (var 0 []) 1 3 7 ++ lenAt 10 2 11)) == .stop

/-! ## The list stays locked -/

/-- let v = xs[0..2], in variable 10. The next variable is 11. -/
def part2 : List Stmt := three ++ cut str (var 0 []) 0 2 7
-- `xs` and its items can be read, and other parts can be made
#guard good (part2 ++ [letv (len (var 0 []))] ++ cut str (var 0 []) 1 3 12 ++ lenAt 10 0 16 ++ lenAt 15 0 19)
-- xs.push(str()); v[0].len(): the items may have moved
#guard bad (part2 ++ [letv (new .int), push (var 0 []) 11] ++ lenAt 10 0 12) .fault
-- xs = []; v[0].len()
#guard bad (part2 ++ [letv (new str), assign 0 11] ++ lenAt 10 0 12) .fault
-- let ys = move xs; v[0].len()
#guard bad (part2 ++ [letv (move 0)] ++ lenAt 10 0 12) .fault
-- xs.pop(); v[0].len(). The item that went away isn't in the part, but the checker doesn't know that.
#guard bad (part2 ++ [letv (pop (var 0 []))] ++ lenAt 10 0 12) .clean
#guard bad (part2 ++ [letv (pop (var 0 [])), letv (pop (var 0 []))] ++ lenAt 10 1 13) .fault
-- xs[2] = str(); v[0].len(): it doesn't look at the numbers
#guard bad (part2 ++ [letv (int 2), letv (item true str (var 0 []) 11), letv (new .int), store (deref 12 []) 13] ++ lenAt 10 0 14) .clean
-- when `v` isn't used any more, `xs` is free again
#guard good (part2 ++ lenAt 10 0 11 ++ [letv (new .int), push (var 0 []) 14])
-- { let ys = move xs; v = ys[0..2] }; v[0].len(): the list ends before the part
#guard bad (part2 ++ [.block (prog ([letv (move 0)] ++ cut str (var 11 []) 0 2 12 ++ [assign 10 15]))] ++ lenAt 10 0 11) .fault

/-! ## What is made from a part -/

-- a part of a part, a copy of the pointer to it, and `&v[0]` lock `xs`, and not `v`: v = xs[2..3]; w[0].len()
#guard good (part2 ++ cutPart 10 0 1 11 ++ cut str (var 0 []) 2 3 15 ++ [assign 10 18] ++ lenAt 14 0 19)
#guard bad (part2 ++ cutPart 10 0 1 11 ++ [letv (new .int), push (var 0 []) 15] ++ lenAt 14 0 16) .fault
/-- let p = &v[0], in variable 13 -/
def firstItem : List Stmt := part2 ++ [letv (int 0), letv (item false (.ref false str) (var 10 []) 11), letv (copy (deref 12 []))]
#guard good (firstItem ++ [letv (move 10), .free 14, letv (len (deref 13 [])), letv (len (var 0 []))])
#guard bad (firstItem ++ [letv (new .int), push (var 0 []) 14, letv (len (deref 13 []))]) .fault
-- struct Holder { v: &[str], n: int }, and [xs[0..2], xs[1..3]]
#guard good (part2 ++ [letv (int 1), letv (pair 10 11), letv (int 0), letv (item false (.ref false str) (var 12 [a]) 13), letv (len (deref 14 [go]))])
#guard bad (part2 ++ [letv (int 1), letv (pair 10 11), letv (new str), assign 0 13, letv (int 0), letv (item false (.ref false str) (var 12 [a]) 14),
  letv (len (deref 15 [go]))]) .fault
#guard good (part2 ++ cut str (var 0 []) 1 3 11 ++ [letv (new (.own (.ref false str))), push (var 15 []) 10, push (var 15 []) 14, letv (int 1),
  letv (item false (.own (.ref false str)) (var 15 []) 16), letv (len (deref 17 []))])
-- a loop over a part: for x in xs[0..2] { out.push(x) }; out[0].len(), and then xs.push(str()); out[0].len()
def keepPart : List Stmt := part2 ++ [letv (new (.ref false str)), .block (prog [letv (clone (var 10 [])), letv (int 1),
  .scope (.while 13 (.scope (.first 12 (push (var 11 []) 14) (.exit 1))))])]
#guard good (keepPart ++ lenAt 11 1 12)
#guard bad (keepPart ++ [letv (new .int), push (var 0 []) 12] ++ lenAt 11 0 13) .fault
-- for x in xs[0..2] { xs.push(str()) }
#guard bad (part2 ++ [.block (prog [letv (clone (var 10 [])), letv (int 1),
  .scope (.while 12 (.scope (.first 11 (prog [letv (len (deref 13 [])), letv (new .int), push (var 0 []) 15]) (.exit 1))))])]) .fault

/-! ## Functions -/

abbrev textPart := Ty.own (.ref false str)
/-- What a `&[str]` parameter depends on: something in ghost 0. -/
def from0 : List Spot := [{ within 0 with src := [.inn, .hd] }]
-- fn rest(v: &[str]) -> &[str] { return v[1..2] }
def restOf : Fn where
  ghosts := [kept strs []]
  ret := .new textPart from0
  params := [.new textPart from0]
  body := prog (cutPart 1 1 2 2 ++ [assign 0 5])
#guard checkFn [] restOf
-- let w = rest(xs[0..2]); w[0].len(), and then xs.push(str()); w[0].len()
#guard goodF [restOf] (part2 ++ [call 0 [10]] ++ lenAt 11 0 12 ++ [letv (new .int), push (var 0 []) 15])
#guard badF [restOf] (part2 ++ [call 0 [10], letv (new .int), push (var 0 []) 12] ++ lenAt 11 0 13) .fault
-- fn own() -> &[str] { let ys = ..; return ys[0..0] }: a part of a list that ends with the function
#guard !checkFn [] { restOf with body := prog ([letv (new str)] ++ cut str (var 2 []) 0 0 3 ++ [assign 0 6]) }
-- fn put(out: &mut [&[str]] from xs, xs: &mut [str]) { out.push(xs[0..1]) }: `xs` stays locked
def putPart : Fn where
  ghosts := [kept strs [], kept (.own textPart) [{ within 0 with src := [.inn, .hd, .inn, .hd] }]]
  ret := nothing
  params := [.new (.ref true (.own textPart)) [⟨1, [], false, false, true, false, []⟩], .new (.ref true strs) [mut0 0]]
  body := prog (cut str (deref 2 []) 0 1 3 ++ [push (deref 1 []) 6])
#guard checkFn [] putPart
def putIt : List Stmt := three ++ [letv (new textPart), letv (borrow true (.own textPart) (var 7 [])), letv (borrow true strs (var 0 [])), call 0 [8, 9]]
/-- out[0][0].len() -/
def firstPut (n : Nat) : List Stmt := [letv (int 0), letv (item false textPart (var 7 []) n), letv (item false (.ref false str) (deref (n + 1) []) n), letv (len (deref (n + 2) [go]))]
#guard goodF [putPart] (putIt ++ firstPut 11)
#guard badF [putPart] (putIt ++ [letv (new .int), push (var 0 []) 11] ++ firstPut 12) .fault

/-! ## Fixed arrays, and items that close or can change -/

/-- let fixed: [str; 2] = [..], in variable 2; let v: &[str] = &fixed, in variable 3 -/
def arrayPart : List Stmt := [letv (new .int), letv (new .int), letv (pair 0 1), letv (new (.ref false str)), letv (borrow false str (var 2 [a])),
  push (var 3 []) 4, letv (borrow false str (var 2 [b])), push (var 3 []) 5]
#guard good (arrayPart ++ lenAt 3 1 6 ++ cutPart 3 1 2 9 ++ lenAt 12 0 13)
-- fixed[1] = str(); v[1].len(): refused, although there is a new text at the same address
#guard bad (arrayPart ++ [letv (new .int), store (var 2 [b]) 6] ++ lenAt 3 1 7) .clean
-- move fixed; v[0].len()
#guard bad (arrayPart ++ [letv (move 2)] ++ lenAt 3 0 7) .fault

-- `&mut` parts don't exist in Kraken yet. The proof covers them too: let v = &mut xs[0..2]; v[0].push(n), and then xs.len()
#guard good (three ++ [letv (int 0), letv (int 2), letv (all true str (var 0 [])), letv (slice 9 7 8), letv (int 0),
  letv (item true (.ref true str) (var 10 []) 11), letv (int 5), push (deref 12 [go]) 13, letv (len (var 0 []))])
#guard badLast (three ++ [letv (int 0), letv (int 2), letv (all true str (var 0 [])), letv (slice 9 7 8), letv (len (var 0 [])), letv (int 0),
  letv (item true (.ref true str) (var 10 []) 12)])
-- only a list of pointers can lose items like this: other items would have to be freed
#guard bad (three ++ [letv (int 0), letv (int 2), letv (slice 0 7 8)]) .fault

end Kraken.Examples
