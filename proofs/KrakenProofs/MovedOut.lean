import KrakenProofs.Soundness
import KrakenProofs.Examples
/-! # Values that a function moves out of a `&mut`

A function with a `&mut [Pair]` can move a `Pair` out of the list. The `Pair` keeps the pointers it had, but it doesn't
point into the list, so the caller can go on using the list. In a function's signature, `ret` and `ghosts` say that by
leaving out the list. Then nothing new has to be trusted: the checker compares the function's body with its signature, and
a caller only knows the signature. -/
namespace Kraken

/-- A whole program has no signature, so nothing in it stands for something else. -/
theorem main_conc (B : Env) : Ctx.main.conc B = B := by
  have h : ∀ l : List Spot, instL (fun _ => []) 0 0 l = l := fun l => by
    induction l with
    | nil => rfl
    | cons e l ih => rw [instL, List.flatMap_cons, ← instL, ih]; simp [Spot.inst]
  have h1 : ∀ i : Info, Ctx.main.info i = i := fun i => by
    show { i with tgt := instL (fun _ => []) 0 0 i.tgt } = i
    rw [h]
  show [] ++ (B.drop 0).map Ctx.main.info = B
  rw [List.map_congr_left fun i _ => h1 i]; simp

/-- **The checker knows where every pointer leads.** Run a part of a program that the checker accepts, and look at a pointer
in a variable that can still be used. The checker has a place in the same variable `q.root` in its list. So a value that a
function moved out of a list doesn't point into that list, if the function's signature doesn't say so. -/
theorem pointers_known {fns : List Fn} (hF : ∀ F, F ∈ fns → checkFn fns F = true) {p : Stmt} {B : Env} {X : Exits}
    (hc : check fns [] [] p = some (B, X)) {fuel : Nat} {s : St} (hr : exec (fns.map (·.body)) fuel p .init = .ok s)
    {x : Nat} {i : Info} (hx : B[x]? = some i) (hi : i.good = true) {ρ : List Step} {q : Ptr}
    (hq : (s.vals x).get ρ = some (.ptr q)) : ∃ e, e ∈ i.tgt ∧ e.thru = false ∧ e.x = q.root ∧ e.src <+: bare ρ := by
  have h := exec_ok hF fuel p main_ok (A := []) rfl (fun {x i} h => by simp [Ctx.main, Ctx.conc] at h) init_ok
    (by rw [show Ctx.main.m = 0 from rfl, Stmt.shift_zero]; exact hc)
  rw [show Ctx.main.b = 0 from rfl, Stmt.shift_zero, hr] at h
  obtain ⟨_, h, _⟩ := h
  rw [main_conc] at h
  obtain ⟨j, h1, e, h2, h3, h4, _, _, h5, _⟩ := (h.dep ⟨goodAt_iff.mpr ⟨i, hx, hi⟩, hq⟩).2
  obtain rfl : i = j := Option.some.inj (hx.symm.trans h1)
  exact ⟨e, h2, h3, h4, h5⟩

namespace Examples
open Rhs Stmt

/-! ## Moving a value out of a list

struct Pair { view: &[int], owned: [int] }
struct Queue { items: [Pair], name: [int] }                                                                     -/

abbrev pairT := Ty.pair (.ref false str) str
abbrev queue := Ty.pair (.own pairT) str
/-- A pointer to all of `g`, for part `src` of a value. -/
def seenAt (g : Nat) (src : List Step) : Spot := { at0 g with src := src }
/-- The pointer in every item of a list. -/
abbrev each : List Step := [.inn, .hd, a]

-- fn next(q: &mut Queue) -> Pair { return q.items.pop() }
def nextOf : Fn where
  ghosts := [kept queue [seenAt 1 (a :: each)], seen str []]
  ret := .new pairT [seenAt 1 [a]]
  params := [.new (.ref true queue) [toAll 0 []]]
  body := prog [letv (pop (deref 1 [a])), assign 0 2]
-- the same signature, but it returns `Pair(view: &q.name, owned: [])`
def nextNew : Fn := { nextOf with
  body := prog [letv (borrow false str (deref 1 [b])), letv (new .int), letv (pair 2 3), assign 0 4] }
-- ... which is fine with `-> Pair from q.name`
def header : Fn := { nextNew with ret := .new pairT [seenAt 1 [a], { seenAt 0 [a] with f := [b] }] }
#guard checkFn [] nextOf && !checkFn [] nextNew && checkFn [] header

-- let text = []; let mut queue = Queue(items: [Pair(view: &text, owned: [])], name: []); let first = next(&mut queue)
def firstOf (more : List Stmt) : List Stmt := [letv (new .int), letv (borrow false str (var 0 [])), letv (new .int), letv (pair 1 2),
  letv (new pairT), push (var 4 []) 3, letv (new .int), letv (pair 4 5), letv (borrow true queue (var 6 [])), call 0 [7]] ++ more
/-- `first.view.len()` -/
def useFirst : Stmt := letv (len (var 8 [a, go]))
/-- `queue.items.push(Pair(view: &text, owned: []))` -/
def pushMore : List Stmt := [letv (borrow false str (var 0 [])), letv (new .int), letv (pair 9 10), push (var 6 [a]) 11]

-- the queue can change while `first` is in use, and it can go away
#guard goodF [nextOf] (firstOf (pushMore ++ [useFirst]))
#guard goodF [nextOf] (firstOf [letv (move 6), useFirst])
-- `text` can't
#guard badF [nextOf] (firstOf [letv (move 0), useFirst]) .fault
-- with the wrong body, the same caller would use freed memory
#guard run [nextNew] (prog (firstOf [letv (move 6), useFirst])) == .fault
-- `header` only locks the name
#guard goodF [header] (firstOf (pushMore ++ [useFirst]))
#guard badLastF [header] (firstOf [letv (int 1), push (var 6 [b]) 9, useFirst])
#guard badF [header] (firstOf [letv (move 6), useFirst]) .fault

/-- The variables that a variable points at after some statements, going by the checker. -/
def leadsTo (fns : List Fn) (l : List Stmt) (x : Nat) : Option (List Nat) :=
  (check fns [] [] (prog l)).bind fun r => r.1[x]?.map fun i => i.tgt.map (·.x)
-- `first` only points at `text`, and `pointers_known` says that this is right
#guard leadsTo [nextOf] (firstOf []) 8 == some [0] && leadsTo [header] (firstOf []) 8 == some [0, 6]

-- fn first(q: &mut Queue) -> &[int] { return &q.name }: this pointer isn't part of a `Pair`, so it can lead into the queue
def nameOf : Fn := { nextOf with
  ret := .new (.ref false str) [at0 1, within 0], body := prog [letv (borrow false str (deref 1 [b])), assign 0 2] }
#guard checkFn [] nameOf && !checkFn [] { nameOf with ret := .new (.ref false str) [at0 1] }

-- fn out(p: &mut Pair?) -> Pair? { return p.take() }
def takeOut_ : Fn where
  ghosts := [kept (opt pairT) [seenAt 1 [.inr, a]], seen str []]
  ret := .new (opt pairT) [seenAt 1 [.inr, a]]
  params := [.new (.ref true (opt pairT)) [toAll 0 []]]
  body := prog [letv (.take pairT (deref 1 [])), assign 0 2]
#guard checkFn [] takeOut_

/-! ## Moving a value to another parameter -/

abbrev pairs := Ty.own pairT
-- fn shift(out: &mut [Pair] from q, q: &mut [Pair]) { out.push(q.pop()) }
def shift_ : Fn where
  ghosts := [kept pairs [seenAt 1 each, seenAt 3 each], seen str [], kept pairs [seenAt 3 each], seen str []]
  ret := nothing
  params := [.new (.ref true pairs) [toAll 0 []], .new (.ref true pairs) [toAll 2 []]]
  body := prog [letv (pop (deref 2 [])), push (deref 1 []) 3]
/-- `let p = &q[0].owned` is variable 5. -/
def ownedOf : List Stmt := [letv (int 0), letv (item false pairT (deref 2 []) 3), letv (borrow false str (deref 4 [b]))]
-- it stores `Pair(view: &q[0].owned, owned: [])`
def shiftNew : Fn := { shift_ with body := prog (ownedOf ++ [letv (new .int), letv (pair 5 6), push (deref 1 []) 7]) }
#guard checkFn [] shift_ && !checkFn [] shiftNew

-- let text = []; let mut q = [Pair(view: &text, owned: [])]; let mut l = []; shift(&mut l, &mut q)
def shifted (more : List Stmt) : List Stmt := [letv (new .int), letv (borrow false str (var 0 [])), letv (new .int), letv (pair 1 2),
  letv (new pairT), push (var 4 []) 3, letv (new pairT), letv (borrow true pairs (var 5 [])), letv (borrow true pairs (var 4 [])),
  call 0 [6, 7]] ++ more
/-- `l[0].view.len()` -/
def useMoved : List Stmt := [letv (int 0), letv (item false pairT (var 5 []) 9), letv (len (deref 10 [a, go]))]
-- `q` is gone while `l` is in use
#guard goodF [shift_] (shifted (useMoved ++ [letv (move 4), letv (len (deref 10 [a, go]))]))
#guard badLastF [shift_] (shifted (useMoved ++ [letv (move 0), letv (len (deref 10 [a, go]))]))
#guard run [shiftNew] (prog (shifted (useMoved ++ [letv (move 4), letv (len (deref 10 [a, go]))]))) == .fault

-- fn point(p: &mut Pair from q, q: &mut [Pair]) { p.view = &q[0].owned }
-- `p` leads to a `Pair` itself, so the function can store a new pointer in it. So the signature has to have the list.
def point_ : Fn where
  ghosts := [kept pairT [seenAt 1 [a], seenAt 3 [a], { within 2 with src := [a] }], seen str [], kept pairs [seenAt 3 each], seen str []]
  ret := nothing
  params := [.new (.ref true pairT) [toAll 0 []], .new (.ref true pairs) [toAll 2 []]]
  body := prog (ownedOf ++ [store (deref 1 [a]) 5])
def pointNot : Fn := { point_ with
  ghosts := [kept pairT [seenAt 1 [a], seenAt 3 [a]], seen str [], kept pairs [seenAt 3 each], seen str []] }
#guard checkFn [] point_ && !checkFn [] pointNot

/-! ## Values with a `&mut`

struct Slot { to: &mut [int], own: [int] }
struct Holder { slot: Slot, name: [int] }                                                                       -/

abbrev slot := Ty.pair strm str
abbrev holder := Ty.pair slot str

-- fn nextSlot(q: &mut [Slot]) -> Slot { return q.pop() }
def nextSlot : Fn where
  ghosts := [kept (.own slot) [toStr 1 each], kept str []]
  ret := .new slot [toStr 1 [a]]
  params := [.new (.ref true (.own slot)) [toAll 0 []]]
  body := prog [letv (pop (deref 1 [])), assign 0 2]
#guard checkFn [] nextSlot
-- let mut q = [Slot(to: &mut text, own: [])]; let s = nextSlot(&mut q); drop q; s.to.push(1); text.len()
def slotOf (more : List Stmt) : List Stmt := [letv (new .int), letv (borrow true str (var 0 [])), letv (new .int), letv (pair 1 2),
  letv (new slot), push (var 4 []) 3, letv (borrow true (.own slot) (var 4 [])), call 0 [5], letv (int 1)] ++ more
#guard goodF [nextSlot] (slotOf [letv (move 4), push (var 6 [a, go]) 7, letv (len (var 0 []))])
#guard badLastF [nextSlot] (slotOf [letv (len (var 0 [])), push (var 6 [a, go]) 7])

-- fn again(h: &mut Holder) -> Slot { return Slot(to: &mut *h.slot.to, own: []) }
-- The new `Slot` doesn't point into `h`, but it was made from the `&mut` there. So Kraken keeps `h` locked: with two of
-- them, both could change the same list.
def again_ : Fn where
  ghosts := [kept holder [toStr 1 [a, a]], kept str []]
  ret := .new slot [toStr 1 [a], through 0 [a, a, go] [a]]
  params := [.new (.ref true holder) [toAll 0 []]]
  body := prog [letv (borrow true str (deref 1 [a, a, go])), letv (new .int), letv (pair 2 3), assign 0 4]
#guard checkFn [] again_ && !checkFn [] { again_ with ret := .new slot [toStr 1 [a]] }
def heldSlot (more : List Stmt) : List Stmt := [letv (new .int), letv (borrow true str (var 0 [])), letv (new .int), letv (pair 1 2),
  letv (new .int), letv (pair 3 4), letv (borrow true holder (var 5 [])), call 0 [6], letv (int 1), letv (int 1)] ++ more
#guard goodF [again_] (heldSlot [push (var 5 [b]) 8, push (var 7 [a, go]) 9, letv (len (var 0 []))])
#guard badLastF [again_] (heldSlot [push (var 5 [a, a, go]) 8, push (var 7 [a, go]) 9])

end Examples
end Kraken
