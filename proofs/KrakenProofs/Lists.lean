import KrakenProofs.Examples

/-! # Loops over a list, `replace`, and the methods that change a list

`for x in &mut xs` starts with a pointer to every item, in a list of its own (`Rhs.all`), and each round takes one out of it. So `x` is another
pointer in every round, and the body can keep it. `xs` stays locked as long as one of them is in use.

The methods need no steps of their own. They are written here with `push`, `pull` and loops, so the proof covers them. Every
one is run here, and its result is compared with what Kraken's DESIGN.md says. -/

namespace Kraken.Examples
open Rhs Stmt

/-- `for x in &mut pl { .. }` or `for x in &pl { .. }`, where the next variable is `n`, and `x` is `n + 2`. In the body, `break` is
`exit 1`, and `continue` is `exit 0`. -/
def forIn (m : Bool) (t : Ty) (pl : Place) (n : Nat) (body : List Stmt) : Stmt :=
  .block (prog [letv (all m t pl), letv (int 1), .scope (.while (n + 1) (.scope (.first n (prog body) (.exit 1))))])

/-- What is in the list `x` at the end, if it is a list of texts. -/
def texts (fns : List Fn) (l : List Stmt) (x : Nat) : Option (List (List Int)) :=
  let rec go : Val → List (List Int)
    | .cons (.own _ _ v) r => v.ints :: go r
    | _ => []
  match exec (fns.map (·.body)) 400 (prog l) .init with
  | .ok s => match s.vals x with | .own _ _ xs => some (go xs) | _ => none
  | _ => none
/-- Accepted, runs cleanly, and then the list `x` has these texts. -/
def makes (l : List Stmt) (x : Nat) (r : List (List Int)) : Bool := good l && texts [] l x == some r

/-- let xs = ["1", "2", "3"], in variable 0. The next variable is 7. -/
def three : List Stmt := [letv (new str), letv (int 1), letv (new .int), push (var 2 []) 1, push (var 0 []) 2, letv (int 2), letv (new .int),
  push (var 4 []) 3, push (var 0 []) 4, letv (int 3), letv (new .int), push (var 6 []) 5, push (var 0 []) 6]
#guard makes three 0 [[1], [2], [3]]

/-! ## Items of a `&mut` loop -/

/-- [&mut str] -/
abbrev muts := Ty.own (.ref true str)
/-- let kept: [&mut str] = [], in variable 7; let n = 9 -/
def keeper : List Stmt := three ++ [letv (new (.ref true str)), letv (int 9)]
/-- for x in &mut xs { kept.push(x) } -/
def keepAll : List Stmt := keeper ++ [forIn true str (var 0 []) 9 [push (var 7 []) 11]]
/-- kept[i].push(n), where the next variable is `k` -/
def useKept (i : Int) (k : Nat) : List Stmt := [letv (int i), letv (item true (.ref true str) (var 7 []) k), push (deref (k + 1) [go]) 8]

-- for x in &mut xs { x.push(n) }
#guard makes (keeper ++ [forIn true str (var 0 []) 9 [letv (int 9), push (deref 11 []) 12]]) 0 [[1, 9], [2, 9], [3, 9]]
-- the kept items are used in another order, and then `xs`
#guard makes (keepAll ++ useKept 2 9 ++ [letv (int 8), letv (item true (.ref true str) (var 7 []) 9), letv (int 0),
  letv (item true (.ref true str) (var 7 []) 13), push (deref 14 [go]) 11, letv (len (var 0 []))]) 0 [[1, 8], [2], [3, 9]]
#guard good (keepAll ++ [letv (new .int), push (var 0 []) 9])
-- `xs` is locked while `kept` is used: xs.push(str()); kept[0].push(n)
#guard bad (keepAll ++ [letv (new .int), push (var 0 []) 9] ++ useKept 0 10) .fault
-- xs = []; kept[0].push(n)
#guard bad (keepAll ++ [letv (new str), assign 0 9] ++ useKept 0 10) .fault
-- reading `xs` also ends them: xs.len(); kept[0].push(n)
#guard badLast (keepAll ++ [letv (len (var 0 [])), letv (int 0), letv (item true (.ref true str) (var 7 []) 10)])
-- `xs` can't end before `kept`: { let ys = move xs; for y in &mut ys { kept.push(y) } }; kept[0].push(n)
#guard bad (keeper ++ [.block (prog [letv (move 0), forIn true str (var 9 []) 10 [push (var 7 []) 12]])] ++ useKept 0 9) .fault
-- twice in one round: for x in &mut xs { kept.push(x); more.push(x) }
#guard bad (keeper ++ [letv (new (.ref true str)), forIn true str (var 0 []) 10 [push (var 7 []) 12, push (var 9 []) 12]]) .fault
-- for x in &mut xs { kept.push(x); x.len() }
#guard bad (keeper ++ [forIn true str (var 0 []) 9 [push (var 7 []) 11, letv (len (deref 11 []))]]) .fault
-- changing `xs` in the loop: for x in &mut xs { x.len(); xs.push(str()) }
#guard bad (keeper ++ [forIn true str (var 0 []) 9 [letv (len (deref 11 [])), letv (new .int), push (var 0 []) 13]]) .fault
-- `break` after the first, and `continue` for all of them
#guard makes (keeper ++ [forIn true str (var 0 []) 9 [push (var 7 []) 11, .exit 1]] ++ useKept 0 9) 0 [[1, 9], [2], [3]]
#guard makes (keeper ++ [forIn true str (var 0 []) 9 [.exit 0]]) 0 [[1], [2], [3]]
-- the last one: let last: &mut str? = none; for x in &mut xs { last = x }; when last { none {} some(p) { p.push(n) } }
#guard makes (keeper ++ [letv (int 0), letv (inl (.ref true str) 9), forIn true str (var 0 []) 11 [letv (inr .int 13), assign 10 14],
  when 10 skip (push (deref 11 []) 8)]) 0 [[1], [2], [3, 9]]
-- something made from `x` can be kept too, because `x` is another pointer in the next round: for x in &mut xs { kept.push(&mut *x) }
#guard makes (keeper ++ [forIn true str (var 0 []) 9 [letv (borrow true str (deref 11 [])), push (var 7 []) 12]] ++ useKept 1 9) 0 [[1], [2, 9], [3]]
-- but only once: for x in &mut xs { kept.push(&mut *x); kept.push(&mut *x) }; kept[0].push(n)
#guard badLast (keeper ++ [forIn true str (var 0 []) 9 [letv (borrow true str (deref 11 [])), push (var 7 []) 12,
  letv (borrow true str (deref 11 [])), push (var 7 []) 13]])
-- a `&` loop: for x in &xs { more.push(x); more.push(x) }; more[0].len(), and `xs` can be read
#guard good (three ++ [letv (new (.ref false str)), forIn false str (var 0 []) 8 [letv (copy (var 10 [])), push (var 7 []) 10, push (var 7 []) 11],
  letv (len (var 0 [])), letv (int 0), letv (item false (.ref false str) (var 7 []) 9), letv (len (deref 10 [go]))])
-- xs.push(str()); more[0].len()
#guard bad (three ++ [letv (new (.ref false str)), forIn false str (var 0 []) 8 [push (var 7 []) 10], letv (new .int), push (var 0 []) 8,
  letv (int 0), letv (item false (.ref false str) (var 7 []) 9), letv (len (deref 10 [go]))]) .fault

-- fn all(xs: &mut [str], out: &mut [&mut str] from xs) { for x in &mut *xs { out.push(x) } }
def allOf : Fn where
  ghosts := [kept strs [], kept muts [{ mut0 0 with deep := true, src := [.inn, .hd] }]]
  ret := nothing
  params := [.new (.ref true strs) [mut0 0], .new (.ref true muts) [⟨1, [], false, false, true, false, []⟩]]
  body := forIn true str (deref 1 []) 3 [push (deref 2 []) 5]
#guard checkFn [] allOf
-- all(&mut xs, &mut kept); kept[2].push(n), and then xs.push(str()); kept[2].push(n)
def callAll : List Stmt := keeper ++ [letv (borrow true strs (var 0 [])), letv (borrow true muts (var 7 [])), call 0 [9, 10]]
#guard goodF [allOf] (callAll ++ useKept 2 12 ++ [letv (len (var 0 []))])
#guard badF [allOf] (callAll ++ [letv (new .int), push (var 0 []) 12] ++ useKept 2 13) .fault
-- without `from xs` in the signature, the body is refused
#guard !checkFn [] { allOf with ghosts := [kept strs [], kept muts []], params := [.new (.ref true strs) [mut0 0], .new (.ref true muts) [⟨1, [], false, false, true, false, []⟩]] }

/-! ## Fields of the items of a `&mut` loop

`for x in &mut xs { kept.push(&mut x.s) }`. At the end of a round, `x` is gone. What `kept` has was made from `x`, but it points
into `xs`, and so only `xs` stays locked. The next `x` is another item. -/

/-- struct Item { s: str, n: int } -/
abbrev row := Ty.pair str .int
/-- let xs = [Item("", 1), Item("", 2)], in variable 0; let kept: [&mut str] = [], in variable 7; let n = 9 -/
def rows : List Stmt := [letv (new row), letv (new .int), letv (int 1), letv (pair 1 2), push (var 0 []) 3, letv (new .int), letv (int 2),
  letv (pair 4 5), push (var 0 []) 6, letv (new (.ref true str)), letv (int 9)]
/-- kept.push(&mut x.s), where the next variable is `n` -/
def keepS (x n : Nat) : List Stmt := [letv (borrow true str (deref x [a])), push (var 7 []) n]
/-- for x in &mut xs { body }, where `x` is variable 11 -/
def overRows (body : List Stmt) : List Stmt := rows ++ [forIn true row (var 0 []) 9 body]
/-- kept[i].push(5), where the next variable is `k`. This adds three variables. -/
def useS (i : Int) (k : Nat) : List Stmt := [letv (int i), letv (item true (.ref true str) (var 7 []) k), letv (int 5), push (deref (k + 1) [go]) (k + 2)]
/-- xs[i].s.len(). This adds three variables too. -/
def readS (i : Int) (k : Nat) : List Stmt := [letv (int i), letv (item false row (var 0 []) k), letv (len (deref (k + 1) [a]))]

#guard good (overRows (keepS 11 12) ++ useS 1 9 ++ useS 0 12 ++ readS 0 15 ++ readS 1 18)
-- the list, while parts of its items are kept: xs = []; kept[0].push(n)
#guard bad (overRows (keepS 11 12) ++ [letv (new row), assign 0 9] ++ useS 0 10) .fault
-- also after a `break`, which can only come after a part was kept
#guard good (overRows (keepS 11 12 ++ [.exit 1]) ++ useS 0 9 ++ readS 0 12)
#guard bad (overRows (keepS 11 12 ++ [.exit 1]) ++ [letv (new row), assign 0 9] ++ useS 0 10) .fault
-- if x.n .. { kept.push(&mut x.s); continue }; kept.push(&mut x.s)
#guard good (overRows [letv (copy (deref 11 [b])), ite 12 (prog (keepS 11 13 ++ [.exit 1])) skip, prog (keepS 11 13)] ++ useS 0 9)
#guard good (overRows [letv (copy (deref 11 [b])), .ite 12 (prog (keepS 11 13 ++ [.exit 0])) skip, prog (keepS 11 13)] ++ useS 1 9)
-- the same part twice in one round: kept.push(&mut x.s); kept.push(&mut x.s)
#guard badLast (overRows (keepS 11 12 ++ keepS 11 13))
-- an inner loop has the same `x`: for i in 0..2 { kept.push(&mut x.s) }
#guard badLast (overRows [letv (int 2), .while 12 (prog (keepS 11 13 ++ [letv (int (-1)), letv (add 12 14), assign 12 15]))])
-- changing `x` after a part was kept: kept.push(&mut x.s); x.s.push(n)
#guard badLast (overRows (keepS 11 12 ++ [push (deref 11 [a]) 8]))
-- two parts of each item: kept.push(&mut x.s); more.push(&mut x.n)
#guard good (rows ++ [letv (new (.ref true .int)), forIn true row (var 0 []) 10 (keepS 12 13 ++ [letv (borrow true .int (deref 12 [b])), push (var 9 []) 14])]
  ++ useS 1 10 ++ [letv (int 0), letv (item true (.ref true .int) (var 9 []) 13), store (deref 14 [go]) 8] ++ readS 1 15)
-- a `&` loop: for x in &xs { more.push(&x.s); more.push(&x.s) }, and then xs[0].s.len()
#guard good (rows ++ [letv (new (.ref false str)), forIn false row (var 0 []) 10 [letv (borrow false str (deref 12 [a])), push (var 9 []) 13,
  letv (borrow false str (deref 12 [a])), push (var 9 []) 14]] ++ readS 0 10 ++ [letv (item false (.ref false str) (var 9 []) 10), letv (len (deref 13 [go]))])

/-- let ys = [move xs], in variable 9. `Item` lists in a list. -/
def grid : List Stmt := rows ++ [letv (new (.own row)), push (var 9 []) 0]
/-- for x in &mut ys { for y in &mut *x { kept.push(&mut y.s) }; after } -/
def overGrid (after : List Stmt) : List Stmt := grid ++ [forIn true (.own row) (var 9 []) 10 (forIn true row (deref 12 []) 13 (keepS 15 16) :: after)]
#guard good (overGrid [] ++ useS 1 10 ++ [letv (len (var 9 []))])
#guard bad (overGrid [] ++ [letv (new (.own row)), assign 9 10] ++ useS 0 11) .fault
-- *x = [], while parts of the items in it are kept
#guard bad (overGrid [letv (new row), store (deref 12 []) 13] ++ useS 0 10) .fault

-- fn all(xs: &mut [Item], out: &mut [&mut str] from xs) { for x in &mut *xs { out.push(&mut x.s) } }
def allS : Fn where
  ghosts := [kept (.own row) [], kept muts [{ mut0 0 with deep := true, src := [.inn, .hd] }]]
  ret := nothing
  params := [.new (.ref true (.own row)) [mut0 0], .new (.ref true muts) [⟨1, [], false, false, true, false, []⟩]]
  body := forIn true row (deref 1 []) 3 [letv (borrow true str (deref 5 [a])), push (deref 2 []) 6]
#guard checkFn [] allS
#guard goodF [allS] (rows ++ [letv (borrow true (.own row) (var 0 [])), letv (borrow true muts (var 7 [])), call 0 [9, 10]] ++ useS 1 12 ++ readS 1 15)

-- fn next(self: &mut Item) -> &mut Item gives the same item every time: loop { let x = next(&mut it); kept.push(&mut x.s) }
def sameItem : Fn where
  ghosts := [kept row []]
  ret := .new (.ref true row) [mut0 0]
  params := [.new (.ref true row) [mut0 0]]
  body := .seq (letv (borrow true row (deref 1 []))) (assign 0 2)
#guard checkFn [] sameItem
#guard goodF [sameItem] [letv (new .int), letv (int 1), letv (pair 0 1), letv (int 2), .while 3 (prog [letv (borrow true row (var 2 [])), call 0 [4],
  letv (len (deref 5 [a])), letv (int (-1)), letv (add 3 7), assign 3 8])]
#guard badF [sameItem] (rows ++ [letv (new .int), letv (int 1), letv (pair 9 10), letv (int 2), .while 12 (prog ([letv (borrow true row (var 11 [])), call 0 [13]] ++
  keepS 14 15 ++ [letv (int (-1)), letv (add 12 16), assign 12 17]))] ++ useS 0 13 ++ useS 1 16) .clean

/-! ## `replace(&mut place, value)`

For a place in a list or behind a pointer, this is `Stmt.swap`. For a variable `x`, it is `let old = x; x = value`. -/

/-- let s = str(); let t = str(); let l: [&str] = [&s] -/
def viewList : List Stmt := [letv (new .int), letv (new .int), letv (new (.ref false str)), letv (borrow false str (var 0 [])), push (var 2 []) 3,
  letv (int 1)]
/-- let old = replace(&mut l[0], &t), where `old` is variable 8 -/
def replaced : List Stmt := viewList ++ [letv (int 0), letv (item true (.ref false str) (var 2 []) 5), letv (borrow false str (var 1 [])),
  .swap (deref 6 []) 7]
-- `old` keeps its pointers, and `l` isn't locked: l = []; old.len()
#guard good (replaced ++ [letv (new (.ref false str)), assign 2 9, letv (len (deref 8 []))])
-- move s; old.len()
#guard bad (replaced ++ [letv (move 0), letv (len (deref 8 []))]) .fault
-- move t; l[0].len()
#guard bad (replaced ++ [letv (move 1), letv (int 0), letv (item false (.ref false str) (var 2 []) 10), letv (len (deref 11 [go]))]) .fault
-- let p = &s; let old = replace(&mut p, &t); move s; p.len()
def moved : List Stmt := [letv (new .int), letv (new .int), letv (borrow false str (var 0 [])), letv (borrow false str (var 1 [])),
  letv (move 2), assign 2 3]
#guard good (moved ++ [letv (move 0), letv (len (deref 2 []))])
-- move s; old.len()
#guard badLast (moved ++ [letv (move 0), letv (len (deref 4 []))])
-- Two items change places through two pointers from one loop: let b = kept.pop(); let a = kept[0];
-- let o = replace(a, str()); let q = replace(b, o); replace(a, q)
#guard makes (keepAll ++ [letv (pop (var 7 [])), letv (int 0), letv (pull (var 7 []) 10), letv (new .int), .swap (deref 11 []) 12,
  .swap (deref 9 []) 13, .swap (deref 11 []) 14]) 0 [[3], [2], [1]]

/-! ## The methods -/

/-- `c` starts as the number of items, and `k` as `i`. They count down together until one of them is 0. Then `c` is the number of items from
`i` on. If `i` is negative or bigger than the length, `k` isn't 0. `c` is variable `n`, and `k` is `n + 1`. -/
def countTo (pl : Place) (i n : Nat) : Stmt := prog [letv (len pl), letv (copy (var i [])),
  .scope (.while n (ite (n + 1) (prog [less n (n + 2), less (n + 1) (n + 4)]) (.exit 0)))]
/-- `c -= 1`, and then `l`, as long as `c` isn't 0. The next variable is `x`, and it is `x + 2` in `l`. -/
def repeats (c x : Nat) (l : List Stmt) : Stmt := .while c (prog (less c x :: l))

/-- `pl.insert(i, y)`: put `y` at the end, and then move the items from `i` on behind it. A bad `i` stops the program. -/
def insertAt (pl : Place) (i y n : Nat) : Stmt := .block (prog [countTo pl i n, ite (n + 1) .stop skip, push pl y,
  repeats n (n + 2) [letv (pull pl i), push pl (n + 4)]])
/-- `let r = pl.remove(i)`, which is `none` if there is no item `i`. `r` is variable `n`. -/
def removeAt (t : Ty) (pl : Place) (i n : Nat) : Stmt := .seq (.decl (opt t)) (.block (prog [countTo pl i (n + 1),
  ite (n + 1) (prog [letv (pull pl i), letv (inr .int (n + 3)), assign n (n + 4)]) (prog [letv (int 0), letv (inl t (n + 3)), assign n (n + 4)])]))
/-- `pl.append(y)`, for a list `y` -/
def appendAll (pl : Place) (y n : Nat) : Stmt := .block (prog [letv (int 1), .scope (.while n (.scope (.first y (push pl (n + 1)) (.exit 1))))])
/-- `pl.truncate(i)` -/
def truncateTo (pl : Place) (i n : Nat) : Stmt := .block (prog [countTo pl i n, repeats n (n + 2) [letv (pull pl i)]])
/-- `pl.reverse()` -/
def reverseAll (pl : Place) (n : Nat) : Stmt := .block (prog [letv (len pl), repeats n (n + 1) [letv (pull pl n), push pl (n + 3)]])

/-- let i = ..; let y = "7" in variable 9 -/
def at_ (i : Int) : List Stmt := three ++ [letv (int i), letv (int 7), letv (new .int), push (var 9 []) 8]
#guard makes (at_ 0 ++ [insertAt (var 0 []) 7 9 10]) 0 [[7], [1], [2], [3]]
#guard makes (at_ 1 ++ [insertAt (var 0 []) 7 9 10]) 0 [[1], [7], [2], [3]]
#guard makes (at_ 3 ++ [insertAt (var 0 []) 7 9 10]) 0 [[1], [2], [3], [7]]
#guard [4, 9, -1].all fun i => run [] (prog (at_ i ++ [insertAt (var 0 []) 7 9 10])) == .stop
#guard makes (at_ 1 ++ [removeAt str (var 0 []) 7 10]) 0 [[1], [3]]
#guard makes (at_ 2 ++ [removeAt str (var 0 []) 7 10, when 10 skip (push (var 0 []) 11)]) 0 [[1], [2], [3]]
#guard [3, 9, -1].all fun i => makes (at_ i ++ [removeAt str (var 0 []) 7 10]) 0 [[1], [2], [3]]
#guard makes (at_ 0 ++ [letv (new str), push (var 10 []) 9, letv (clone (var 0 [])), appendAll (var 10 []) 0 12]) 10 [[7], [1], [2], [3]]
#guard [(0, []), (2, [[1], [2]]), (3, [[1], [2], [3]]), (9, [[1], [2], [3]])].all fun p => makes (at_ p.1 ++ [truncateTo (var 0 []) 7 10]) 0 p.2
#guard makes (three ++ [reverseAll (var 0 []) 7]) 0 [[3], [2], [1]] && makes [letv (new str), reverseAll (var 0 []) 1] 0 []

-- What comes out of a list doesn't lock it, and what goes in brings its pointers: let l = [&s]; l.insert(0, &t)
def inserted : List Stmt := viewList ++ [letv (int 0), letv (borrow false str (var 1 [])), insertAt (var 2 []) 5 6 7]
#guard good (inserted ++ [letv (item false (.ref false str) (var 2 []) 5), letv (len (deref 7 [go]))])
-- move t; l[0].len()
#guard bad (inserted ++ [letv (move 1), .free 7, letv (item false (.ref false str) (var 2 []) 5), letv (len (deref 8 [go]))]) .fault
-- let r = l.remove(0); l.push(&t); when r { none {} some(p) { p.len() } }
#guard good (viewList ++ [letv (int 0), removeAt (.ref false str) (var 2 []) 5 6, letv (borrow false str (var 1 [])), push (var 2 []) 7,
  when 6 skip (letv (len (deref 8 [])))])
-- let r = l.remove(0); move s; when r { none {} some(p) { p.len() } }
#guard bad (viewList ++ [letv (int 0), removeAt (.ref false str) (var 2 []) 5 6, letv (move 0), .free 7,
  when 6 skip (letv (len (deref 8 [])))]) .fault
-- A pointer to an item ends when the list changes: let p = &xs[0]; xs.reverse(); p.len()
#guard badLast (at_ 0 ++ [letv (item false str (var 0 []) 7), reverseAll (var 0 []) 11, letv (len (deref 10 []))])
#guard badLast (at_ 0 ++ [letv (item false str (var 0 []) 7), insertAt (var 0 []) 7 9 11, letv (len (deref 10 []))])
#guard badLast (at_ 0 ++ [letv (item false str (var 0 []) 7), truncateTo (var 0 []) 7 11, letv (len (deref 10 []))])

end Kraken.Examples
