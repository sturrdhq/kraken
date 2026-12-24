import KrakenProofs.Check
/-! # Small programs, checked and run by Lean every time the proofs are built -/
namespace Kraken.Examples
open Rhs Stmt

/-- `x`, and field `f` of it. In a path, `a` and `b` are the two fields of a struct. -/
def var (x : Nat) (f : List Step) : Place := ⟨x, f⟩
/-- What the pointer `x` points at, and field `f` of that. -/
def deref (x : Nat) (f : List Step) : Place := ⟨x, .go :: f⟩
abbrev a := Step.fst
abbrev b := Step.snd
abbrev go := Step.go

/-! The named types. Each one can mention every name, also its own. -/

/-- `T?`: `none` is a case with a number. -/
abbrev opt (t : Ty) := Ty.sum .int t
/-- `struct Node { text: [int], next: Node? }`. Kraken puts the next node in a box. -/
abbrev node := Ty.pair (.own .int) (opt (.box (.name 0)))
/-- `struct Link { text: [int], up: &Link? }` -/
abbrev link := Ty.pair (.own .int) (opt (.ref false (.name 1)))
/-- `struct Chain { text: [int], up: &mut Chain? }` -/
abbrev chain := Ty.pair (.own .int) (opt (.ref true (.name 2)))
/-- `enum Tree { Leaf([int]), Fork(Tree, Tree) }` -/
abbrev tree := Ty.sum (.own .int) (.pair (.box (.name 3)) (.box (.name 3)))
instance : Defs := .of [node, link, chain, tree]

#guard (Ty.name 0).noRef && (Ty.name 0).plain && (Ty.name 1).plain && !(Ty.name 1).noRef && !(Ty.name 2).plain

def prog : List Stmt → Stmt
  | [] => .skip
  | [a] => a
  | a :: l => .seq a (prog l)

/-- What running a program shows: a memory fault, or a leak at the end. -/
inductive Result | clean | leak | stop | fault | timeout
  deriving DecidableEq, Repr

def run (fns : List Fn) (p : Stmt) : Result :=
  match Kraken.run (fns.map (·.body)) 400 p with
  | .ok s => if (List.range s.next).all fun c => !s.mem c then .clean else .leak
  | .stop => .stop
  | .fault | .left _ _ => .fault
  | .timeout => .timeout

abbrev str := Ty.own .int
abbrev strs := Ty.own str
abbrev pr := Ty.pair str str

/-- Accepted and runs cleanly. -/
def good (l : List Stmt) : Bool := accepts [] (prog l) && run [] (prog l) == .clean
/-- Rejected, and it really would go wrong. -/
def bad (l : List Stmt) (r : Result) : Bool := !accepts [] (prog l) && run [] (prog l) == r

/-- Rejected because of the last statement. -/
def badLast (l : List Stmt) : Bool := accepts [] (prog l.dropLast) && !accepts [] (prog l)

-- Variables are numbered in the order they are declared, starting at 0.

-- let l = []; let s = str(); l.push(s); let p = &l[0]; let n = p.len()
#guard good [letv (new str), letv (new .int), push (var 0 []) 1, letv (int 0),
  letv (item false str (var 0 []) 2), letv (len (deref 3 []))]

-- use after move
#guard bad [letv (new .int), letv (move 0), letv (len (var 0 []))] .fault
-- push while an item is borrowed, then use the pointer
#guard bad [letv (new str), letv (new .int), push (var 0 []) 1, letv (int 0),
  letv (item false str (var 0 []) 2), letv (new .int), push (var 0 []) 4,
  letv (len (deref 3 []))] .fault
-- the same, but the pointer isn't used again
#guard good [letv (new str), letv (new .int), push (var 0 []) 1, letv (int 0),
  letv (item false str (var 0 []) 2), letv (new .int), push (var 0 []) 4]
-- a pointer that outlives its variable
#guard bad [letv (new .int), letv (borrow false str (var 0 [])),
  block (prog [letv (new .int), letv (borrow false str (var 2 [])), assign 1 3]),
  letv (len (deref 1 []))] .fault
-- a pointer made from a `&mut` that has ended is still fine
#guard good [letv (new .int), letv (borrow false str (var 0 [])),
  block (prog [letv (borrow true str (var 0 [])), letv (borrow false str (deref 2 [])), assign 1 3]),
  letv (len (deref 1 []))]
-- moved in only one branch, then used
#guard !accepts [] (prog [letv (new .int), letv (int 1), ite 1 (letv (move 0)) skip,
  letv (len (var 0 []))])
-- moved in only one branch, and never used: freed exactly once
#guard good [letv (new .int), letv (int 1), ite 1 (letv (move 0)) skip]
#guard good [letv (new .int), letv (int 0), ite 1 (letv (move 0)) skip]
-- moved inside a loop
#guard bad [letv (new .int), letv (int 2),
  .while 1 (prog [letv (move 0), letv (int (-1)), letv (add 1 3), assign 1 4])] .fault
-- fill a list in a loop
#guard good [letv (new str), letv (int 3),
  .while 1 (prog [letv (new .int), push (var 0 []) 2, letv (int (-1)), letv (add 1 3), assign 1 4])]
-- a pointer to a struct field
#guard good [letv (new .int), letv (int 7), letv (pair 0 1),
  letv (borrow true str (var 2 [a])), letv (int 5), push (deref 3 []) 4, letv (len (deref 3 []))]
-- two `&mut` to the same variable
#guard !accepts [] (prog [letv (new .int), letv (borrow true str (var 0 [])),
  letv (borrow true str (var 0 [])), letv (len (deref 1 []))])

/-! ### Separate fields -/

-- let mut p = P(a: [], b: []); let q = &mut p.a; let r = &mut p.b; q.push(1); r.push(1); q.push(1)
#guard good [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 1), letv (int 1),
  letv (borrow true str (var 2 [a])), letv (borrow true str (var 2 [b])),
  push (deref 6 []) 3, push (deref 7 []) 4, push (deref 6 []) 5]
-- the same through a `&mut`
#guard good [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 1), letv (int 1),
  letv (borrow true pr (var 2 [])),
  letv (borrow true str (deref 6 [a])), letv (borrow true str (deref 6 [b])),
  push (deref 7 []) 3, push (deref 8 []) 4, push (deref 7 []) 5]
-- change one field while the other is borrowed
#guard good [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1),
  letv (borrow false str (var 2 [a])), push (var 2 [b]) 3, letv (len (deref 4 []))]
-- change the same field
#guard bad [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 0),
  push (var 2 [a]) 3, letv (int 1), letv (item false .int (var 2 [a]) 4),
  push (var 2 [a]) 6, letv (copy (deref 7 []))] .fault
-- a pointer to a field, then change the whole struct
#guard bad [letv (new .int), letv (new .int), letv (pair 0 1), letv (int 1), letv (int 0),
  push (var 2 [a]) 3, letv (item false .int (var 2 [a]) 4),
  letv (new .int), letv (new .int), letv (pair 7 8), assign 2 9, letv (copy (deref 6 []))] .fault
-- What a field's data points at isn't part of the struct: moving `text` away ends `n` too.
-- let text = []; let xs = [&text]; let p = (xs, []); let q = &mut p; let n = &q.a[0]; let t = text; n.len()
#guard bad [letv (new .int), letv (new (.ref false str)), letv (borrow false str (var 0 [])), push (var 1 []) 2,
  letv (new .int), letv (pair 1 4), letv (borrow true (.pair (.own (.ref false str)) str) (var 5 [])),
  letv (int 0), letv (item false (.ref false str) (deref 6 [a]) 7), letv (copy (deref 8 [])),
  letv (move 0), letv (len (deref 9 []))] .fault
-- walk down with one `&mut` variable: let mut c = &mut xs; let q = &mut *c; c = q; c.len()
#guard good [letv (new .int), letv (borrow true str (var 0 [])), letv (borrow true str (deref 1 [])),
  assign 1 2, letv (len (deref 1 []))]

/-! ### `&mut` pointers inside structs, lists and other pointers -/

abbrev strm := Ty.ref true str

-- let s = []; let t = []; let w = (&mut s, &mut t)
def two : List Stmt := [letv (new .int), letv (new .int), letv (borrow true str (var 0 [])),
  letv (borrow true str (var 1 [])), letv (pair 2 3), letv (int 1), letv (int 1), letv (int 1), letv (int 0)]

-- w.a.push(1); w.b.push(1); s.len()
#guard good (two ++ [push (var 4 [a, go]) 5, push (var 4 [b, go]) 6, letv (len (var 0 []))])
-- let p = &mut *w.a; let q = &mut *w.b; p.push(1); q.push(1); p.push(1); w.a.push(1)
#guard good (two ++ [letv (borrow true str (var 4 [a, go])), letv (borrow true str (var 4 [b, go])),
  push (deref 9 []) 5, push (deref 10 []) 6, push (deref 9 []) 7, push (var 4 [a, go]) 8])
-- let p = &w.a[0]; w.b.push(1); *p
#guard good (two ++ [push (var 4 [a, go]) 5, letv (item false .int (var 4 [a, go]) 8), push (var 4 [b, go]) 6,
  letv (copy (deref 9 []))])
-- let p = &w.a[0]; w.a.push(1); *p
#guard bad (two ++ [push (var 4 [a, go]) 5, letv (item false .int (var 4 [a, go]) 8), push (var 4 [a, go]) 6,
  letv (copy (deref 9 []))]) .fault
-- let p = &w.a[0]; s.push(1); *p
#guard bad (two ++ [push (var 4 [a, go]) 5, letv (item false .int (var 4 [a, go]) 8), push (var 0 []) 6,
  letv (copy (deref 9 []))]) .fault
-- w = (&mut s, &mut s) can't be used
#guard badLast [letv (new .int), letv (borrow true str (var 0 [])), letv (borrow true str (var 0 [])),
  letv (pair 1 2)]
-- s.push(1) ends `w`
#guard badLast (two ++ [push (var 0 []) 5, push (var 4 [a, go]) 6])
-- let v = w, then `w` is empty
#guard bad (two ++ [letv (move 4), push (var 4 [a, go]) 5]) .fault
#guard good (two ++ [letv (move 4), push (var 9 [a, go]) 5, letv (len (var 0 []))])
-- a struct with a `&mut` can't be copied
#guard badLast (two ++ [letv (clone (var 4 []))])
-- the pointer outlives the struct it was made through
#guard good (two ++ [letv (new .int), letv (borrow true str (var 9 [])),
  block (prog [letv (move 4), letv (borrow true str (var 11 [a, go])), assign 10 12]), push (deref 10 []) 5])
-- w.a = &mut u; the old pointer is gone
#guard good (two ++ [letv (new .int), letv (borrow true str (var 9 [])), store (var 4 [a]) 10, push (var 4 [a, go]) 5,
  letv (len (var 9 []))])

-- let p = &mut w; let q = &mut *p.a; ...: a pointer to a pointer, and a chain through both
abbrev duo := Ty.pair strm strm
#guard good (two ++ [letv (borrow true duo (var 4 [])), push (deref 9 [a, go]) 5,
  letv (borrow true str (deref 9 [a, go])), push (deref 10 []) 6, push (var 4 [a, go]) 7])
-- let p = &mut w; let x = &p.a[0]; w.a.push(1); *x
#guard bad (two ++ [letv (borrow true duo (var 4 [])), push (deref 9 [a, go]) 5,
  letv (item false .int (deref 9 [a, go]) 8), push (var 4 [a, go]) 6, letv (copy (deref 10 []))]) .fault
-- let x = &p.a[0]; p.a.push(1); *x
#guard bad (two ++ [letv (borrow true duo (var 4 [])), push (deref 9 [a, go]) 5,
  letv (item false .int (deref 9 [a, go]) 8), push (deref 9 [a, go]) 6, letv (copy (deref 10 []))]) .fault
-- let p = &w: only reading, and `w` can be read at the same time
#guard good (two ++ [letv (borrow false duo (var 4 [])), letv (borrow false str (deref 9 [a, go])),
  letv (len (var 4 [a, go])), letv (len (deref 10 []))])
#guard badLast (two ++ [letv (borrow false duo (var 4 [])), push (deref 9 [a, go]) 5])
#guard badLast (two ++ [letv (borrow false duo (var 4 [])), letv (borrow true str (deref 9 [a, go]))])
-- let p = &w; w.a.push(1); p.a.len()
#guard badLast (two ++ [letv (borrow false duo (var 4 [])), push (var 4 [a, go]) 5, letv (len (deref 9 [a, go]))])

-- a list of `&mut`: l.push(&mut s); let p = &mut l[0]; (*p).push(1); let q = l.pop(); q.push(1); s.len()
#guard good [letv (new .int), letv (new strm), letv (borrow true str (var 0 [])), push (var 1 []) 2, letv (int 1),
  letv (int 1), letv (int 0), letv (item true strm (var 1 []) 5), push (var 6 [go, go]) 3, letv (pop (var 1 [])),
  push (deref 7 []) 4, letv (len (var 0 []))]
-- let p = &mut *l[0]; l.pop(); s.push(1); p.push(1)
#guard badLast [letv (new .int), letv (new strm), letv (borrow true str (var 0 [])), push (var 1 []) 2,
  letv (int 1), letv (int 1), letv (int 0), letv (item true strm (var 1 []) 5), letv (borrow true str (var 6 [go, go])),
  letv (pop (var 1 [])), push (var 0 []) 3, push (deref 7 []) 4]

-- A pointer that is kept in the data it points at.
-- let h = ([], &mut s); h.a.push(&h.b[0]); h.b.push(1); *h.a[0]
#guard bad [letv (new .int), letv (int 1), letv (int 1), letv (int 0), push (var 0 []) 1, letv (new (.ref false .int)),
  letv (borrow true str (var 0 [])), letv (pair 5 4), letv (item false .int (var 7 [b, go]) 3), push (var 7 [a]) 8,
  push (var 7 [b, go]) 2, letv (item false (.ref false .int) (var 7 [a]) 3), letv (copy (var 9 [go, go]))] .fault

-- a `&` can't be used to change something, also when nothing else points there
#guard bad [letv (new .int), letv (borrow false str (var 0 [])), letv (int 1), push (deref 1 []) 2] .fault
#guard bad (two ++ [letv (borrow false duo (var 4 [])), push (deref 9 [a, go]) 5]) .fault
#guard bad (two ++ [letv (clone (var 4 []))]) .fault

/-! ### Enums, `T?` and `when` -/

-- let o = some([]); when o { some(s) { s.len() } none { } }
#guard good [letv (new .int), letv (inr .int 0), .when 1 skip (letv (len (var 2 [])))]
-- `when` moves `o`
#guard bad [letv (new .int), letv (inr .int 0), .when 1 skip skip, .when 1 skip skip] .fault
-- when &mut o { some(s) { s.push(1) } none { } }; then `o` can still be used
#guard good [letv (new .int), letv (inr .int 0), letv (int 1), peek true .int str (var 1 []) skip (push (deref 3 []) 2),
  .when 1 stop (prog [letv (int 0), letv (item false .int (var 3 []) 4)])]
-- when &o { some(s) { s.push(1) } none { } }
#guard bad [letv (new .int), letv (inr .int 0), letv (int 1),
  peek false .int str (var 1 []) skip (push (deref 3 []) 2)] .fault

-- let o = some([]); let p = &o else { return }: `p` can be used after the block
def inside : List Stmt := [letv (new .int), letv (inr .int 0), decl (.ref false str),
  peek false .int str (var 1 []) stop (assign 2 3)]
#guard good (inside ++ [letv (len (deref 2 []))])
-- ... but not after `o = none`
#guard bad (inside ++ [letv (int 0), letv (inl str 3), assign 1 4, letv (len (deref 2 []))]) .fault
-- ... or after `o.take()`
#guard bad (inside ++ [letv (take str (var 1 [])), letv (len (deref 2 []))]) .fault
#guard good (inside ++ [letv (len (deref 2 [])), letv (take str (var 1 [])), .when 4 stop (letv (len (var 5 [])))])
-- after `o.take()`, `o` is `none`
#guard good [letv (new .int), letv (inr .int 0), letv (take str (var 1 [])), .when 1 skip stop]
-- `take()` needs a `&mut`
#guard good [letv (new .int), letv (inr .int 0), letv (borrow true (opt str) (var 1 [])), letv (take str (deref 2 []))]
#guard bad [letv (new .int), letv (inr .int 0), letv (borrow false (opt str) (var 1 [])), letv (take str (deref 2 []))] .fault

-- a `&mut [int]?` in a struct: let q = w.a.take(); q.push(1); s.len()
def maybe : List Stmt := [letv (new .int), letv (borrow true str (var 0 [])), letv (inr .int 1), letv (new .int), letv (pair 2 3),
  letv (int 1), letv (take strm (var 4 [a]))]
#guard good (maybe ++ [.when 6 stop (push (deref 7 []) 5), letv (len (var 0 []))])
-- s.push(1) ends `q`
#guard badLast (maybe ++ [push (var 0 []) 5, .when 6 stop (push (deref 7 []) 5)])

-- let (x, y) = (s, t)
#guard good [letv (new .int), letv (new .int), letv (pair 0 1), split 2, letv (int 1), push (var 3 []) 5, letv (len (var 4 []))]
#guard bad [letv (new .int), letv (new .int), letv (pair 0 1), split 2, letv (len (var 2 [a]))] .fault

-- `s` is moved, but only where the program ends: let x = o else { move s; return }; s.len()
#guard good [letv (new .int), letv (inr .int 0), letv (new .int), .when 1 (.seq (letv (move 2)) stop) skip, letv (len (var 2 []))]
#guard accepts [] (prog [letv (int 0), letv (inl str 0), letv (new .int), .when 1 (.seq (letv (move 2)) stop) skip,
  letv (len (var 2 []))])
#guard bad [letv (int 0), letv (inl str 0), letv (new .int), .when 1 (letv (move 2)) skip, letv (len (var 2 []))] .fault

/-! ### Recursive types -/

-- let n = Node(text: [], next: Node(text: [], next: none)); let one = 1
def nodes : List Stmt := [letv (int 0), letv (inl (.box (.name 0)) 0), letv (new .int), letv (pair 2 1), letv (box (.name 0) 3),
  letv (inr .int 4), letv (new .int), letv (pair 6 5), letv (int 1)]
#guard good nodes
-- `let m = &mut n.next else { return }`, where `m` is variable 9
def next (t : List Stmt) : Stmt := peek true .int (.box (.name 0)) (var 7 [b]) stop
  (prog (letv (borrow true (.name 0) (deref 9 [.inn])) :: t))
-- m.text.push(1); n.text.push(1); m.text.push(1)
#guard good (nodes ++ [next [letv (int 1), letv (int 1), push (deref 10 [a]) 8, push (var 7 [a]) 11, push (deref 10 [a]) 12]])
#guard good (nodes ++ [next [letv (borrow true str (var 7 [a])), push (deref 10 [a]) 8, letv (int 1), push (deref 11 []) 12]])
-- n.next = none; m.text.len()
#guard bad (nodes ++ [next [letv (int 0), letv (inl (.box (.name 0)) 11), store (var 7 [b]) 12, letv (len (deref 10 [a]))]]) .fault
-- let m = n.next.take(): then `m` owns the second node, and `n` can change
#guard good (nodes ++ [letv (take (.box (.name 0)) (var 7 [b])), .when 9 stop (prog [letv (unbox 10), push (var 7 [a]) 8,
  letv (len (var 11 [a]))])])
-- let c = n.copy(); n can be moved away
#guard good (nodes ++ [letv (clone (var 7 [])), letv (move 7), letv (len (var 9 [a]))])

-- let t = Fork(Leaf([]), Leaf([])); let u = t.copy(); when t { Leaf(s) { } Fork(l, r) { let l = l; } }
def fork : List Stmt := [letv (new .int), letv (inl (.pair (.box (.name 3)) (.box (.name 3))) 0), letv (box (.name 3) 1),
  letv (new .int), letv (inl (.pair (.box (.name 3)) (.box (.name 3))) 3), letv (box (.name 3) 4), letv (pair 2 5), letv (inr str 6)]
#guard good (fork ++ [letv (clone (var 7 [])), .when 7 stop (prog [split 9, letv (unbox 10)])])

-- let x = Link([], none); let y = Link([], &x); y.up.text.len()
def links : List Stmt := [letv (int 0), letv (inl (.ref false (.name 1)) 0), letv (new .int), letv (pair 2 1),
  letv (borrow false (.name 1) (var 3 [])), letv (inr .int 4), letv (new .int), letv (pair 6 5)]
#guard good (links ++ [peek false .int (.ref false (.name 1)) (var 7 [b]) stop (letv (len (var 8 [go, go, a])))])
-- `x` can't be moved while `y` is used
#guard bad (links ++ [letv (move 3), peek false .int (.ref false (.name 1)) (var 7 [b]) stop (letv (len (var 9 [go, go, a])))]) .fault
-- x.up = &x
#guard badLast (links ++ [letv (borrow false (.name 1) (var 3 [])), letv (inr .int 8), store (var 3 [b]) 9])

-- let x = Chain([], none); let y = Chain([], &mut x); let p = &mut y; loop { let q = &mut p.up else { return }; p = &mut **q }
def climb (more : List Stmt) : List Stmt := [letv (int 0), letv (inl (.ref true (.name 2)) 0), letv (new .int), letv (pair 2 1),
  letv (borrow true (.name 2) (var 3 [])), letv (inr .int 4), letv (new .int), letv (pair 6 5), letv (int 1),
  letv (borrow true (.name 2) (var 7 [])),
  .while 8 (prog [push (deref 9 [a]) 8, letv (int 1), assign 8 10, letv (int 1), peek true .int (.ref true (.name 2)) (deref 9 [b])
    (prog [letv (int 0), assign 8 13]) (prog [letv (borrow true (.name 2) (var 12 [go, go])), assign 9 13])])] ++ more
#guard good (climb [])
-- both links got an item: y.text[0] and x.text[0]
#guard good (climb [letv (int 0), letv (item false .int (var 7 [a]) 10), letv (item false .int (var 3 [a]) 10)])
-- x.text.push(1) while `p` is used
#guard badLast (climb [letv (int 1), push (var 3 [a]) 10, letv (len (deref 9 [a]))])

/-! ### Loops -/

-- let mut s = []; while n { let t = s; s = t }: moved, and set again before the next round
#guard good [letv (new .int), letv (int 2), .while 1 (prog [letv (move 0), assign 0 2,
  letv (int (-1)), letv (add 1 3), assign 1 4]), letv (len (var 0 []))]

/-! ### Leaving early: `return`, `break` and `continue`

`return` leaves the `scope` around the function's body, `break` the one around the loop, and `continue` the one
around the loop's body. Everything declared inside is freed on the way out, newest first. -/

-- let s = []; { let t = []; { let u = [[]]; return } }: all three are freed
#guard good [.scope (prog [letv (new .int), block (prog [letv (new .int), letv (new .int), letv (new str), push (var 3 []) 2,
  .exit 0])])]
-- the same without a scope around it is never accepted
#guard !accepts [] (.exit 0) && !accepts [] (.scope (.exit 1))

/-- `n -= 1`. The new variables are `x` and `x + 1`. -/
def less (n x : Nat) : Stmt := prog [letv (int (-1)), letv (add n x), assign n (x + 1)]
/-- `while n { n -= 1; .. }`, where `break` is `exit 1` and `continue` is `exit 0` in the body. The body's first
variable is `x + 2`. -/
def loop (n x : Nat) (l : List Stmt) : Stmt := .scope (.while n (.scope (prog (less n x :: l))))

-- while n { let t = []; if c { break } }, and with `continue`: `t` is freed both ways
#guard good [letv (int 2), letv (int 1), loop 0 2 [letv (new .int), ite 1 (.exit 1) skip]]
#guard good [letv (int 2), letv (int 1), loop 0 2 [letv (new .int), ite 1 (.exit 0) skip, letv (len (var 4 []))]]
-- let s = []; while n { let t = s; break }: moved only once, so this is fine, but `s` can't be used after it
#guard good [letv (new .int), letv (int 2), loop 1 2 [letv (move 0), .exit 1]]
#guard bad [letv (new .int), letv (int 2), loop 1 2 [letv (move 0), .exit 1], letv (len (var 0 []))] .fault
-- with `continue`, the next round moves it again
#guard bad [letv (new .int), letv (int 2), loop 1 2 [letv (move 0), .exit 0]] .fault
-- moved just before `return`: the other way on can still use it
#guard good [letv (new .int), letv (int 0), .scope (prog [ite 1 (prog [letv (move 0), .exit 0]) skip, letv (len (var 0 []))])]
-- let p = &s; while n { let t = []; p = &t; break }; p.len()
#guard bad [letv (new .int), letv (borrow false str (var 0 [])), letv (int 1),
  loop 2 3 [letv (new .int), letv (borrow false str (var 5 [])), assign 1 6, .exit 1], letv (len (deref 1 []))] .fault
-- let p = &s; while n { if c { p = &t; break }; t.push(1) }: `t` is only borrowed after the loop
def aimed : List Stmt := [letv (new .int), letv (new .int), letv (borrow false str (var 0 [])), letv (int 1), letv (int 1),
  loop 3 5 [ite 4 (prog [letv (borrow false str (var 1 [])), assign 2 7, .exit 1]) skip, push (var 1 []) 5]]
#guard good (aimed ++ [letv (len (deref 2 []))])
#guard badLast (aimed ++ [letv (int 1), push (var 1 []) 5, letv (len (deref 2 []))])
-- with `continue` in place of `break`, the push in the next round comes while `p` is in use
#guard !accepts [] (prog [letv (new .int), letv (new .int), letv (borrow false str (var 0 [])), letv (int 1), letv (int 1),
  loop 3 5 [ite 4 (prog [letv (borrow false str (var 1 [])), assign 2 7, .exit 0]) skip, push (var 1 []) 5], letv (len (deref 2 []))])
-- code after `break` never runs, and what it does isn't counted after the loop
#guard good [letv (new .int), letv (int 1), loop 1 2 [ite 1 skip skip, .exit 1]]

/-! ### Functions and `from` -/

/-- The same as `good` and `bad`, with functions. -/
def goodF (fns : List Fn) (l : List Stmt) : Bool := accepts fns (prog l) && run fns (prog l) == .clean
def badF (fns : List Fn) (l : List Stmt) (r : Result) : Bool :=
  fns.all (checkFn fns) && !accepts fns (prog l) && run fns (prog l) == r

/-- Rejected because of the last statement. -/
def badLastF (fns : List Fn) (l : List Stmt) : Bool := accepts fns (prog l.dropLast) && !accepts fns (prog l)

/-- A ghost that can only be read, and one that things can be stored in. -/
def seen (t : Ty) (tgt : List Spot) : Info := ⟨t, false, tgt, true, []⟩
def kept (t : Ty) (tgt : List Spot) : Info := .new t tgt
/-- `&g`, `&mut g`, and a pointer to somewhere in `g`, for data with no pointers in it. -/
def at0 (g : Nat) : Spot := ⟨g, [], false, true, false, false, []⟩
def mut0 (g : Nat) : Spot := ⟨g, [], false, true, true, false, []⟩
def within (g : Nat) : Spot := ⟨g, [], true, true, false, false, []⟩
def nothing : Info := .empty .int
/-- An `int` parameter. -/
def num : Info := .new .int []

-- fn first(names: &[str]) -> &str from names { return &names[0] }
def first : Fn where
  ghosts := [seen strs []]
  ret := .new (.ref false str) [within 0]
  params := [.new (.ref false strs) [at0 0]]
  body := prog [letv (int 0), letv (item false str (deref 1 []) 2), assign 0 3]

-- fn pick(names: &[str], key: &str) -> &str from names { return &names[0] }
def pick : Fn where
  ghosts := [seen strs [], seen str []]
  ret := .new (.ref false str) [within 0]
  params := [.new (.ref false strs) [at0 0], .new (.ref false str) [at0 1]]
  body := prog [letv (int 0), letv (item false str (deref 1 []) 3), assign 0 4]

-- the same signature, but the body returns `key`
def pickKey : Fn := { pick with body := assign 0 2 }

#guard checkFn [] first && checkFn [] pick && !checkFn [] pickKey

-- let names = [str()]; let key = str(); let p = pick(&names, &key); move key; p.len()
#guard goodF [pick] [letv (new str), letv (new .int), push (var 0 []) 1, letv (new .int),
  letv (borrow false strs (var 0 [])), letv (borrow false str (var 2 [])), call 0 [3, 4],
  letv (move 2), letv (len (deref 5 []))]
-- ... but `names` can't change while `p` is in use
#guard badF [pick] [letv (new str), letv (new .int), push (var 0 []) 1, letv (new .int),
  letv (borrow false strs (var 0 [])), letv (borrow false str (var 2 [])), call 0 [3, 4],
  letv (new .int), push (var 0 []) 6, letv (len (deref 5 []))] .fault

-- fn put(out: &mut [&str] from a, a: &str, note: &str) { out.push(a) }
abbrev refs := Ty.own (.ref false str)
def put : Fn where
  ghosts := [kept refs [at0 1, at0 2], seen str [], seen str [], seen str []]
  ret := nothing
  params := [.new (.ref true refs) [⟨0, [], false, false, true, false, []⟩], .new (.ref false str) [at0 2],
    .new (.ref false str) [at0 3]]
  body := push (deref 1 []) 2
-- it stores `note`, which the signature doesn't say
def putNote : Fn := { put with body := push (deref 1 []) 3 }
#guard checkFn [] put && !checkFn [] putNote

-- let a = str(); let note = str(); let l = []; put(&mut l, &a, &note); move note; let p = l[0]; p.len()
#guard goodF [put] [letv (new .int), letv (new .int), letv (new (.ref false str)),
  letv (borrow true refs (var 2 [])), letv (borrow false str (var 0 [])),
  letv (borrow false str (var 1 [])), call 0 [3, 4, 5], letv (move 1), letv (int 0),
  letv (item false (.ref false str) (var 2 []) 8), letv (copy (deref 9 [])), letv (len (deref 10 []))]
-- ... but `a` can't be moved
#guard badF [put] [letv (new .int), letv (new .int), letv (new (.ref false str)),
  letv (borrow true refs (var 2 [])), letv (borrow false str (var 0 [])),
  letv (borrow false str (var 1 [])), call 0 [3, 4, 5], letv (move 0), letv (int 0),
  letv (item false (.ref false str) (var 2 []) 8), letv (copy (deref 9 [])), letv (len (deref 10 []))] .fault

-- a function that changes something and gives the same `&mut` back
-- fn grow(l: &mut str) -> &mut str { l.push(1); return l }
def grow : Fn where
  ghosts := [kept str []]
  ret := .new (.ref true str) [mut0 0]
  params := [.new (.ref true str) [mut0 0]]
  body := prog [letv (int 1), push (deref 1 []) 2, assign 0 1]
-- a function that calls another one twice
def growTwice : Fn := { grow with body := prog [letv (borrow true str (deref 1 [])), call 0 [2],
  call 0 [3], assign 0 4] }
-- a function that calls itself: fn again(l: &mut str, n: int) -> &mut str
def again : Fn where
  ghosts := [kept str []]
  ret := .new (.ref true str) [mut0 0]
  params := [.new (.ref true str) [mut0 0], .new .int []]
  body := prog [letv (int (-1)), letv (add 2 3), letv (copy (var 2 [])), letv (int 9),
    push (deref 1 []) 6, ite 5 (prog [letv (move 1), letv (move 4), call 2 [7, 8], assign 0 9]) (assign 0 1)]
def growing : List Fn := [grow, growTwice, again]
#guard growing.all (checkFn growing)
#guard goodF growing [letv (new .int), letv (borrow true str (var 0 [])), call 1 [1],
  letv (len (deref 2 [])), letv (int 5), call 2 [2, 4], letv (len (deref 5 [])), letv (len (var 0 []))]
-- passing the same variable twice, once with `&mut`
#guard !accepts [put] (prog [letv (new .int), letv (new (.ref false str)),
  letv (borrow true refs (var 1 [])), letv (borrow true refs (var 1 [])), letv (borrow false str (var 0 [])),
  call 0 [2, 4, 4]])

-- fn title(p: &(str, str)) -> &str from p.0
def title : Fn where
  ghosts := [seen pr []]
  ret := .new (.ref false str) [⟨0, [a], true, true, false, false, []⟩]
  params := [.new (.ref false pr) [at0 0]]
  body := prog [letv (borrow false str (deref 1 [a])), assign 0 2]
def titleWrong : Fn := { title with body := prog [letv (borrow false str (deref 1 [b])), assign 0 2] }
#guard checkFn [] title && !checkFn [] titleWrong
-- the other field can change while the result is in use
#guard goodF [title] [letv (new .int), letv (new .int), letv (pair 0 1), letv (borrow false pr (var 2 [])),
  call 0 [3], letv (int 5), push (var 2 [b]) 5, letv (len (deref 4 []))]
#guard !accepts [title] (prog [letv (new .int), letv (new .int), letv (pair 0 1), letv (borrow false pr (var 2 [])),
  call 0 [3], letv (int 5), push (var 2 [a]) 5, letv (len (deref 4 []))])

-- fn keep(out: &mut [&str] from a, a: &mut [str]) { out.push(&a[0]) }
def keep : Fn where
  ghosts := [kept refs [at0 1, within 2], seen str [], kept strs []]
  ret := nothing
  params := [.new (.ref true refs) [⟨0, [], false, false, true, false, []⟩], .new (.ref true strs) [mut0 2]]
  body := prog [letv (int 0), letv (item false str (deref 2 []) 3), push (deref 1 []) 4]
-- ... and then a.pop(), which would leave the caller with a pointer to freed memory
def keepPop : Fn := { keep with body := .seq keep.body (letv (pop (deref 2 []))) }
-- ... or a.len(), which only reads
def keepLen : Fn := { keep with body := .seq keep.body (letv (len (deref 2 []))) }
#guard checkFn [] keep && !checkFn [] keepPop && checkFn [] keepLen
#guard run [keepPop] (prog [letv (new str), letv (new .int), push (var 0 []) 1, letv (new (.ref false str)),
  letv (borrow true refs (var 2 [])), letv (borrow true strs (var 0 [])), call 0 [3, 4], letv (int 0),
  letv (item false (.ref false str) (var 2 []) 6), letv (copy (deref 7 [])), letv (len (deref 8 []))]) == .fault

-- returning a pointer to the function's own variable
#guard !checkFn [] { first with body := prog [letv (new .int), letv (borrow false str (var 2 [])), assign 0 3] }

/-! ### Functions and structs with a `&mut` -/

abbrev mduo := Ty.ref true duo
/-- A pointer to all of `g`, in part `src`, for data that can have pointers in it. -/
def toAll (g : Nat) (src : List Step) : Spot := ⟨g, [], false, false, true, false, src⟩
def toStr (g : Nat) (src : List Step) : Spot := ⟨g, [], false, true, true, false, src⟩
/-- Made from the `&mut` at `f` in ghost `g`. -/
def through (g : Nat) (f src : List Step) : Spot := ⟨g, f, false, true, true, true, src⟩

-- fn left(w: &mut Duo) -> &mut [int] from w.a { return &mut *w.a }
def left : Fn where
  ghosts := [kept duo [toStr 1 [a], toStr 2 [b]], kept str [], kept str []]
  ret := .new strm [toStr 1 [], through 0 [a, go] []]
  params := [.new mduo [toAll 0 []]]
  body := prog [letv (borrow true str (deref 1 [a, go])), assign 0 2]
def leftWrong : Fn := { left with body := prog [letv (borrow true str (deref 1 [b, go])), assign 0 2] }
#guard checkFn [] left && !checkFn [] leftWrong

-- let p = &mut w; let q = left(p); w.b.push(1); q.push(1); s.len()
#guard goodF [left] (two ++ [letv (borrow true duo (var 4 [])), call 0 [9], push (var 4 [b, go]) 5,
  push (deref 10 []) 6, letv (len (var 0 []))])
-- let x = &w.a[0]; ...: `w.a` can't be used while `q` is
#guard badLastF [left] (two ++ [letv (borrow true duo (var 4 [])), call 0 [9], push (var 4 [a, go]) 5,
  push (deref 10 []) 6])
-- ... and neither can `s`, even after `w` is gone
#guard badLastF [left] (two ++ [letv (borrow true duo (var 4 [])), call 0 [9], letv (move 4), push (var 0 []) 5,
  push (deref 10 []) 6])

-- fn take(w: Duo) -> &mut [int] from w.a { return &mut *w.a }
def take : Fn where
  ghosts := [kept str [], kept str []]
  ret := .new strm [toStr 0 []]
  params := [.new duo [toStr 0 [a], toStr 1 [b]]]
  body := prog [letv (borrow true str (var 1 [a, go])), assign 0 2]
#guard goodF [take] (two ++ [letv (move 4), call 0 [9], push (var 1 []) 5, push (deref 10 []) 6, letv (len (var 0 []))])
#guard badLastF [take] (two ++ [letv (move 4), call 0 [9], push (var 0 []) 5, push (deref 10 []) 6])

-- fn aim(w: &mut Duo from s, s: &mut [int]) { w.a = s }
def aim : Fn where
  ghosts := [kept duo [toStr 1 [a], toStr 2 [b], toStr 3 [a]], kept str [], kept str [], kept str []]
  ret := nothing
  params := [.new mduo [toAll 0 []], .new strm [toStr 3 []]]
  body := store (deref 1 [a]) 2
-- it goes on to use `s`
def aimUse : Fn := { aim with body := prog [letv (borrow true str (deref 2 [])), store (deref 1 [a]) 3, letv (len (deref 2 []))] }
#guard checkFn [] aim && !checkFn [] aimUse
-- let u = []; aim(&mut w, &mut u); s.push(1) is still refused, but u.len() is fine after the last use of `w`
#guard goodF [aim] (two ++ [letv (new .int), letv (borrow true duo (var 4 [])), letv (borrow true str (var 9 [])),
  call 0 [10, 11], push (var 4 [a, go]) 5, letv (len (var 9 []))])
#guard badLastF [aim] (two ++ [letv (new .int), letv (borrow true duo (var 4 [])), letv (borrow true str (var 9 [])),
  call 0 [10, 11], push (var 9 []) 5, push (var 4 [a, go]) 6])

-- fn save(out: &mut [&mut [int]] from w.a, w: &mut Duo) { out.push(&mut *w.a) }
def save (more : List Stmt) : Fn where
  ghosts := [kept (.own strm) [toStr 1 [], toStr 3 [], through 2 [a, go] []], kept str [], kept duo [toStr 3 [a], toStr 4 [b]],
    kept str [], kept str []]
  ret := nothing
  params := [.new (.ref true (.own strm)) [toAll 0 []], .new mduo [toAll 2 []]]
  body := prog ([letv (int 1), letv (borrow true str (deref 2 [a, go])), push (deref 1 []) 4] ++ more)
-- then `w.b` can still be used, but `w.a` can't even be read
#guard checkFn [] (save []) && checkFn [] (save [push (deref 2 [b, go]) 3])
#guard !checkFn [] (save [letv (len (deref 2 [a, go]))]) && !checkFn [] (save [push (deref 2 [a, go]) 3])
-- fn show(out: &mut [&[int]] from w.a, w: &mut Duo) { out.push(&*w.a) }
def showA (more : List Stmt) : Fn where
  ghosts := [kept (.own (.ref false str)) [at0 1, at0 3, { through 2 [a, go] [] with mutable := false }], seen str [],
    kept duo [toStr 3 [a], toStr 4 [b]], kept str [], kept str []]
  ret := nothing
  params := [.new (.ref true (.own (.ref false str))) [toAll 0 []], .new mduo [toAll 2 []]]
  body := prog ([letv (int 1), letv (borrow false str (deref 2 [a, go])), push (deref 1 []) 4] ++ more)
-- then `w.a` can be read, but not changed
#guard checkFn [] (showA [push (deref 2 [b, go]) 3]) && checkFn [] (showA [letv (len (deref 2 [a, go]))])
#guard !checkFn [] (showA [push (deref 2 [a, go]) 3])

-- fn show(l: &mut [&[int]] from w, w: &mut Duo), and a function that passes its own parameters on to it.
-- What it stores comes from a field of `*w`, so nothing in `*w` can be changed after the call.
def showIn : Fn where
  ghosts := [kept (.own (.ref false str)) [at0 1, at0 3, at0 4, { through 2 [a, go] [] with mutable := false },
    { through 2 [b, go] [] with mutable := false }], seen str [], kept duo [toStr 3 [a], toStr 4 [b]], kept str [], kept str []]
  ret := nothing
  params := [.new (.ref true (.own (.ref false str))) [toAll 0 []], .new mduo [toAll 2 []]]
  body := prog [letv (borrow false str (deref 2 [a, go])), push (deref 1 []) 3]
def showOn (more : List Stmt) : Fn := { showIn with
  body := prog ([letv (int 1), letv (borrow true (.own (.ref false str)) (deref 1 [])), letv (borrow true duo (deref 2 [])),
    call 0 [4, 5]] ++ more) }
#guard checkFn [] showIn && checkFn [showIn] (showOn [])
#guard !checkFn [showIn] (showOn [push (deref 2 [a, go]) 3])

/-! ### `fails` and `try`

A function that can fail returns a pair: an `E?` with the error, and a `T?` with the result. `fail x` fills in the
first, `return x` the second. The caller takes the pair apart and looks at the error first. -/

/-- `-> T fails E` -/
abbrev orFail (e t : Ty) := Ty.pair (opt e) (opt t)
/-- `fail x` or `return x`, when the function's body is `out` scopes further out. The new variables start at `n`. -/
def failWith (t : Ty) (x n out : Nat) : Stmt :=
  prog [letv (inr .int x), letv (int 0), letv (inl t (n + 1)), letv (pair n (n + 2)), assign 0 (n + 3), .exit out]
def returnOk (e : Ty) (x n out : Nat) : Stmt :=
  prog [letv (inr .int x), letv (int 0), letv (inl e (n + 1)), letv (pair (n + 2) n), assign 0 (n + 3), .exit out]
/-- `let v = <x> else err { handler }`, where `x` is the pair. The two parts are `n` and `n + 1`, and `v` is `n + 2`.
`err` is `n + 2` in the handler. -/
def orElse (t : Ty) (x n : Nat) (handler : Stmt) : Stmt :=
  prog [split x, .when n skip handler, decl t, .when (n + 1) stop (assign (n + 2) (n + 3))]
/-- `let v = try <x>` in a function with the same error and the result `u`. -/
def tryIt (t u : Ty) (x n out : Nat) : Stmt := orElse t x n (failWith u (n + 2) (n + 3) out)

-- fn pick(x: &[int], y: &[int], c: int) -> &[int] from x fails &[int] from y { if c { fail y }; return x }
def choose (yes no : Nat) : Fn where
  ghosts := [seen str [], seen str []]
  ret := .new (orFail (.ref false str) (.ref false str)) [{ at0 0 with src := [b] }, { at0 1 with src := [a] }]
  params := [.new (.ref false str) [at0 0], .new (.ref false str) [at0 1], num]
  body := .scope (prog [letv (new .int), ite 3 (failWith (.ref false str) no 5 0) skip,
    returnOk (.ref false str) yes 5 0])
#guard checkFn [] (choose 1 2) && !checkFn [] (choose 1 1) && !checkFn [] (choose 2 2)

-- let r = pick(&x, &y, c) else err { ..; return }
def picked (c : Int) (handler : List Stmt) : List Stmt := [letv (new .int), letv (new .int), letv (int 1), letv (int c),
  letv (borrow false str (var 0 [])), letv (borrow false str (var 1 [])), call 0 [4, 5, 3],
  orElse (.ref false str) 6 7 (prog (handler ++ [.exit 0]))]
/-- As a whole program, with one scope around it. -/
def goodS (fns : List Fn) (l : List Stmt) : Bool := goodF fns [.scope (prog l)]
def badS (fns : List Fn) (l : List Stmt) : Bool := fns.all (checkFn fns) && !accepts fns (.scope (prog l))
-- the error only depends on `y`, and the result only on `x`
#guard [0, 1].all fun c => goodS [choose 1 2] (picked c [push (var 0 []) 2, letv (len (deref 9 []))] ++
  [push (var 1 []) 2, letv (len (deref 9 []))])
#guard badS [choose 1 2] (picked 1 [push (var 1 []) 2, letv (len (deref 9 []))])
#guard badS [choose 1 2] (picked 0 [] ++ [push (var 0 []) 2, letv (len (deref 9 []))])

-- fn pass(x: &[int], y: &[int], c: int) -> int fails &[int] from y { let r = try pick(x, y, c); return 1 }
def pass (from_ : Nat) : Fn where
  ghosts := [seen str [], seen str []]
  ret := .new (orFail (.ref false str) .int) [{ at0 from_ with src := [a] }]
  params := (choose 1 2).params
  body := .scope (prog [call 0 [1, 2, 3], tryIt (.ref false str) .int 4 5 0, letv (int 1),
    returnOk (.ref false str) 8 9 0])
#guard checkFn [choose 1 2] (pass 1) && !checkFn [choose 1 2] (pass 0)

-- fn local(c: int) -> int fails &[int] { let s = []; fail &s }
def failLocal : Fn where
  ghosts := []
  ret := .new (orFail (.ref false str) .int) []
  params := [num]
  body := .scope (prog [letv (new .int), letv (borrow false str (var 2 [])), failWith .int 3 4 0])
#guard !checkFn [] failLocal

-- fn half(s: [int], c: int) -> [int] fails [int] { let t = []; if c { fail s }; return t }: nothing leaks
def half : Fn where
  ghosts := []
  ret := .new (orFail str str) []
  params := [.new str [], num]
  body := .scope (prog [letv (new .int), ite 2 (failWith str 1 4 0) skip, returnOk str 3 4 0])
#guard [0, 1].all fun c => goodS [half] [letv (new .int), letv (int c), call 0 [0, 1], orElse str 2 3 (.exit 0),
  letv (len (var 5 []))]

end Kraken.Examples
