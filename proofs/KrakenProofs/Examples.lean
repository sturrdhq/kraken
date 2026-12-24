import KrakenProofs.Check
/-! # Small programs, checked and run by Lean every time the proofs are built -/
namespace Kraken.Examples
open Rhs Stmt Place

def prog : List Stmt → Stmt
  | [] => .skip
  | [a] => a
  | a :: l => .seq a (prog l)

/-- What running a program shows: a memory fault, or a leak at the end. -/
inductive Result | clean | leak | stop | fault | timeout
  deriving DecidableEq, Repr

def run (fns : List Fn) (p : Stmt) : Result :=
  match exec (fns.map (·.body)) 400 (.block p) .init with
  | .ok s => if (List.range s.next).all fun c => !s.mem c then .clean else .leak
  | .stop => .stop
  | .fault => .fault
  | .timeout => .timeout

abbrev str := Ty.own .int
abbrev strs := Ty.own str
abbrev pr := Ty.pair str str

/-- Accepted and runs cleanly. -/
def good (l : List Stmt) : Bool := accepts [] (prog l) && run [] (prog l) == .clean
/-- Rejected, and it really would go wrong. -/
def bad (l : List Stmt) (r : Result) : Bool := !accepts [] (prog l) && run [] (prog l) == r

-- Variables are numbered in the order they are declared, starting at 0.

-- let l = []; let s = str(); l.push(s); let p = &l[0]; let n = p.len()
#guard good [letv (new str), letv (new .int), push (var 0) [] 1, letv (int 0),
  letv (item false str (var 0) [] 2), letv (len (deref 3) [])]

-- use after move
#guard bad [letv (new .int), letv (move 0), letv (len (var 0) [])] .fault
-- push while an item is borrowed, then use the pointer
#guard bad [letv (new str), letv (new .int), push (var 0) [] 1, letv (int 0),
  letv (item false str (var 0) [] 2), letv (new .int), push (var 0) [] 4,
  letv (len (deref 3) [])] .fault
-- the same, but the pointer isn't used again
#guard good [letv (new str), letv (new .int), push (var 0) [] 1, letv (int 0),
  letv (item false str (var 0) [] 2), letv (new .int), push (var 0) [] 4]
-- a pointer that outlives its variable
#guard bad [letv (new .int), letv (borrow false str (var 0) []),
  block (prog [letv (new .int), letv (borrow false str (var 2) []), assign 1 3]),
  letv (len (deref 1) [])] .fault
-- a pointer made from a `&mut` that has ended is still fine
#guard good [letv (new .int), letv (borrow false str (var 0) []),
  block (prog [letv (borrow true str (var 0) []), letv (borrow false str (deref 2) []), assign 1 3]),
  letv (len (deref 1) [])]
-- moved in only one branch, then used
#guard !accepts [] (prog [letv (new .int), letv (int 1), ite 1 (letv (move 0)) skip,
  letv (len (var 0) [])])
-- moved in only one branch, and never used: freed exactly once
#guard good [letv (new .int), letv (int 1), ite 1 (letv (move 0)) skip]
#guard good [letv (new .int), letv (int 0), ite 1 (letv (move 0)) skip]
-- moved inside a loop
#guard bad [letv (new .int), letv (int 2),
  .while 1 (prog [letv (move 0), letv (int (-1)), letv (add 1 3), assign 1 4])] .fault
-- fill a list in a loop
#guard good [letv (new str), letv (int 3),
  .while 1 (prog [letv (new .int), push (var 0) [] 2, letv (int (-1)), letv (add 1 3), assign 1 4])]
-- a pointer to a struct field
#guard good [letv (new .int), letv (int 7), letv (pair 0 1),
  letv (borrow true str (var 2) [false]), letv (int 5), push (deref 3) [] 4, letv (len (deref 3) [])]
-- two `&mut` to the same variable
#guard !accepts [] (prog [letv (new .int), letv (borrow true str (var 0) []),
  letv (borrow true str (var 0) []), letv (len (deref 1) [])])

/-! ### Separate fields -/

-- let mut p = P(a: [], b: []); let q = &mut p.a; let r = &mut p.b; q.push(1); r.push(1); q.push(1)
#guard good [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 1), letv (int 1),
  letv (borrow true str (var 2) [false]), letv (borrow true str (var 2) [true]),
  push (deref 6) [] 3, push (deref 7) [] 4, push (deref 6) [] 5]
-- the same through a `&mut`
#guard good [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 1), letv (int 1),
  letv (borrow true pr (var 2) []),
  letv (borrow true str (deref 6) [false]), letv (borrow true str (deref 6) [true]),
  push (deref 7) [] 3, push (deref 8) [] 4, push (deref 7) [] 5]
-- change one field while the other is borrowed
#guard good [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1),
  letv (borrow false str (var 2) [false]), push (var 2) [true] 3, letv (len (deref 4) [])]
-- change the same field
#guard bad [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 0),
  push (var 2) [false] 3, letv (int 1), letv (item false .int (var 2) [false] 4),
  push (var 2) [false] 6, letv (copy (deref 7) [])] .fault
-- a pointer to a field, then change the whole struct
#guard bad [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 0),
  push (var 2) [false] 3, letv (item false .int (var 2) [false] 4),
  letv (new .int), letv (new .int), letv (pair 7 8), assign 2 9, letv (copy (deref 6) [])] .fault
-- What a field's data points at isn't part of the struct: moving `text` away ends `n` too.
-- let text = []; let xs = [&text]; let p = (xs, []); let q = &mut p; let n = &q.a[0]; let t = text; n.len()
#guard bad [letv (new .int), letv (new (.ref false str)), letv (borrow false str (var 0) []), push (var 1) [] 2,
  letv (new .int), letv (pair 1 4), letv (borrow true (.pair (.own (.ref false str)) str) (var 5) []),
  letv (int 0), letv (item false (.ref false str) (deref 6) [false] 7), letv (copy (deref 8) []),
  letv (move 0), letv (len (deref 9) [])] .fault
-- walk down with one `&mut` variable: let mut c = &mut xs; let q = &mut *c; c = q; c.len()
#guard good [letv (new .int), letv (borrow true str (var 0) []), letv (borrow true str (deref 1) []),
  assign 1 2, letv (len (deref 1) [])]

/-! ### Loops -/

-- let mut s = []; while n { let t = s; s = t }: moved, and set again before the next round
#guard good [letv (new .int), letv (int 2), .while 1 (prog [letv (move 0), assign 0 2,
  letv (int (-1)), letv (add 1 3), assign 1 4]), letv (len (var 0) [])]

/-! ### Functions and `from` -/

/-- The same as `good` and `bad`, with functions. -/
def goodF (fns : List Fn) (l : List Stmt) : Bool := accepts fns (prog l) && run fns (prog l) == .clean
def badF (fns : List Fn) (l : List Stmt) (r : Result) : Bool :=
  fns.all (checkFn fns) && !accepts fns (prog l) && run fns (prog l) == r

/-- A ghost that can only be read, and one that things can be stored in. -/
def seen (t : Ty) (tgt : List Spot) : Info := ⟨t, false, tgt, true⟩
def kept (t : Ty) (tgt : List Spot) : Info := ⟨t, true, tgt, false⟩
def at0 (g : Nat) : Spot := ⟨g, [], false, true⟩
def within (g : Nat) : Spot := ⟨g, [], true, true⟩
def nothing : Info := ⟨.int, false, [], false⟩

-- fn first(names: &[str]) -> &str from names { return &names[0] }
def first : Fn where
  ghosts := [seen strs []]
  ret := ⟨.ref false str, true, [within 0], false⟩
  params := [⟨.ref false strs, true, [at0 0], false⟩]
  body := prog [letv (int 0), letv (item false str (deref 1) [] 2), assign 0 3]

-- fn pick(names: &[str], key: &str) -> &str from names { return &names[0] }
def pick : Fn where
  ghosts := [seen strs [], seen str []]
  ret := ⟨.ref false str, true, [within 0], false⟩
  params := [⟨.ref false strs, true, [at0 0], false⟩, ⟨.ref false str, true, [at0 1], false⟩]
  body := prog [letv (int 0), letv (item false str (deref 1) [] 3), assign 0 4]

-- the same signature, but the body returns `key`
def pickKey : Fn := { pick with body := assign 0 2 }

#guard checkFn [] first && checkFn [] pick && !checkFn [] pickKey

-- let names = [str()]; let key = str(); let p = pick(&names, &key); move key; p.len()
#guard goodF [pick] [letv (new str), letv (new .int), push (var 0) [] 1, letv (new .int),
  letv (borrow false strs (var 0) []), letv (borrow false str (var 2) []), call 0 [3, 4],
  letv (move 2), letv (len (deref 5) [])]
-- ... but `names` can't change while `p` is in use
#guard badF [pick] [letv (new str), letv (new .int), push (var 0) [] 1, letv (new .int),
  letv (borrow false strs (var 0) []), letv (borrow false str (var 2) []), call 0 [3, 4],
  letv (new .int), push (var 0) [] 6, letv (len (deref 5) [])] .fault

-- fn put(out: &mut [&str] from a, a: &str, note: &str) { out.push(a) }
abbrev refs := Ty.own (.ref false str)
def put : Fn where
  ghosts := [kept refs [at0 1, at0 2], seen str [], seen str [], seen str []]
  ret := nothing
  params := [⟨.ref true refs, true, [⟨0, [], false, false⟩], false⟩, ⟨.ref false str, true, [at0 2], false⟩,
    ⟨.ref false str, true, [at0 3], false⟩]
  body := push (deref 1) [] 2
-- it stores `note`, which the signature doesn't say
def putNote : Fn := { put with body := push (deref 1) [] 3 }
#guard checkFn [] put && !checkFn [] putNote

-- let a = str(); let note = str(); let l = []; put(&mut l, &a, &note); move note; let p = l[0]; p.len()
#guard goodF [put] [letv (new .int), letv (new .int), letv (new (.ref false str)),
  letv (borrow true refs (var 2) []), letv (borrow false str (var 0) []),
  letv (borrow false str (var 1) []), call 0 [3, 4, 5], letv (move 1), letv (int 0),
  letv (item false (.ref false str) (var 2) [] 8), letv (copy (deref 9) []), letv (len (deref 10) [])]
-- ... but `a` can't be moved
#guard badF [put] [letv (new .int), letv (new .int), letv (new (.ref false str)),
  letv (borrow true refs (var 2) []), letv (borrow false str (var 0) []),
  letv (borrow false str (var 1) []), call 0 [3, 4, 5], letv (move 0), letv (int 0),
  letv (item false (.ref false str) (var 2) [] 8), letv (copy (deref 9) []), letv (len (deref 10) [])] .fault

-- a function that changes something and gives the same `&mut` back
-- fn grow(l: &mut str) -> &mut str { l.push(1); return l }
def grow : Fn where
  ghosts := [kept str []]
  ret := ⟨.ref true str, true, [at0 0], false⟩
  params := [⟨.ref true str, true, [at0 0], false⟩]
  body := prog [letv (int 1), push (deref 1) [] 2, assign 0 1]
-- a function that calls another one twice
def growTwice : Fn := { grow with body := prog [letv (borrow true str (deref 1) []), call 0 [2],
  call 0 [3], assign 0 4] }
-- a function that calls itself: fn again(l: &mut str, n: int) -> &mut str
def again : Fn where
  ghosts := [kept str []]
  ret := ⟨.ref true str, true, [at0 0], false⟩
  params := [⟨.ref true str, true, [at0 0], false⟩, ⟨.int, true, [], false⟩]
  body := prog [letv (int (-1)), letv (add 2 3), letv (copy (var 2) []), letv (int 9),
    push (deref 1) [] 6, ite 5 (prog [letv (move 1), letv (move 4), call 2 [7, 8], assign 0 9]) (assign 0 1)]
def growing : List Fn := [grow, growTwice, again]
#guard growing.all (checkFn growing)
#guard goodF growing [letv (new .int), letv (borrow true str (var 0) []), call 1 [1],
  letv (len (deref 2) []), letv (int 5), call 2 [2, 4], letv (len (deref 5) []), letv (len (var 0) [])]
-- passing the same variable twice, once with `&mut`
#guard !accepts [put] (prog [letv (new .int), letv (new (.ref false str)),
  letv (borrow true refs (var 1) []), letv (borrow true refs (var 1) []), letv (borrow false str (var 0) []),
  call 0 [2, 4, 4]])

-- fn title(p: &(str, str)) -> &str from p.0
def title : Fn where
  ghosts := [seen pr []]
  ret := ⟨.ref false str, true, [⟨0, [false], true, true⟩], false⟩
  params := [⟨.ref false pr, true, [at0 0], false⟩]
  body := prog [letv (borrow false str (deref 1) [false]), assign 0 2]
def titleWrong : Fn := { title with body := prog [letv (borrow false str (deref 1) [true]), assign 0 2] }
#guard checkFn [] title && !checkFn [] titleWrong
-- the other field can change while the result is in use
#guard goodF [title] [letv (new .int), letv (new .int), letv (pair 0 1), letv (borrow false pr (var 2) []),
  call 0 [3], letv (int 5), push (var 2) [true] 5, letv (len (deref 4) [])]
#guard !accepts [title] (prog [letv (new .int), letv (new .int), letv (pair 0 1), letv (borrow false pr (var 2) []),
  call 0 [3], letv (int 5), push (var 2) [false] 5, letv (len (deref 4) [])])

-- fn keep(out: &mut [&str] from a, a: &mut [str]) { out.push(&a[0]) }
def keep : Fn where
  ghosts := [kept refs [at0 1, within 2], seen str [], kept strs []]
  ret := nothing
  params := [⟨.ref true refs, true, [⟨0, [], false, false⟩], false⟩, ⟨.ref true strs, true, [at0 2], false⟩]
  body := prog [letv (int 0), letv (item false str (deref 2) [] 3), push (deref 1) [] 4]
-- ... and then a.pop(), which would leave the caller with a pointer to freed memory
def keepPop : Fn := { keep with body := .seq keep.body (letv (pop (deref 2) [])) }
#guard checkFn [] keep && !checkFn [] keepPop
#guard run [keepPop] (prog [letv (new str), letv (new .int), push (var 0) [] 1, letv (new (.ref false str)),
  letv (borrow true refs (var 2) []), letv (borrow true strs (var 0) []), call 0 [3, 4], letv (int 0),
  letv (item false (.ref false str) (var 2) [] 6), letv (copy (deref 7) []), letv (len (deref 8) [])]) == .fault

-- returning a pointer to the function's own variable
#guard !checkFn [] { first with body := prog [letv (new .int), letv (borrow false str (var 2) []), assign 0 3] }

end Kraken.Examples
