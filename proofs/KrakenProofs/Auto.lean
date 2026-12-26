import KrakenProofs.Soundness
/-!
# Closing automatically

A struct with an `auto fn close(self)` closes by itself. `Auto` puts the statements that do this into a program that
doesn't have them. They are normal statements, and the checker looks at all of them. So nothing here has to be
trusted: if `Auto` puts one in the wrong place, or forgets one, the checker refuses the program, because a value that
still has to close can't be freed.

A struct that closes itself is a `pair (due f) fields`, where `f` is its function `close`, which gets the fields.

The order is the one in DESIGN.md 5.1:
* The last variable closes first. This is also so when a block is left early.
* A value closes before its own fields, those close in the order they are written, and items from first to last.
* An old value closes when its variable, field or item gets a new one.
* Variables that don't close anything are freed in the same order. So what a closing value can still reach has to be
  declared before it.
-/

namespace Kraken

variable [Defs]

/-! ## Types of places and expressions -/

def Ty.follow : Ty → List Step → Ty
  | t, [] => t
  | .pair a _, .fst :: f => a.follow f
  | .pair _ b, .snd :: f => b.follow f
  | .ref _ t, .go :: f | .box t, .inn :: f | .shared t, .inn :: f => t.open.follow f
  | _, _ => .int

/-- The type of a place, where `Γ` has the types of the variables. -/
def Place.ty (Γ : List Ty) (pl : Place) : Ty := ((Γ[pl.x]?).getD .int).follow pl.f

/-- The type of variable `x`. -/
def tyAt (Γ : List Ty) (x : Nat) : Ty := (Γ[x]?).getD .int

/-- What can be taken out of a list, a box or a mutex. -/
def Ty.item : Ty → Ty
  | .own t | .box t | .mutex t | .cell t => t.open
  | _ => .int

def Rhs.ty (Γ : List Ty) : Rhs → Ty
  | .int _ | .add _ _ | .len _ | .eq _ _ | .ended _ | .waitAll _ => .int
  | .new t => .own t
  | .move y | .slice y _ _ => tyAt Γ y
  | .copy pl | .clone pl | .share pl | .take _ pl => pl.ty Γ
  | .borrow m t _ | .item m t _ _ => .ref m t
  | .all m t _ => .own (.ref m t)
  | .pop pl | .pull pl _ | .lock pl => (pl.ty Γ).item
  | .pair y z => .pair (tyAt Γ y) (tyAt Γ z)
  | .inl t y => .sum (tyAt Γ y) t
  | .inr t y => .sum t (tyAt Γ y)
  | .box t _ => .box t
  | .unbox y => (tyAt Γ y).item
  | .mutex t _ => .mutex t
  | .cell t _ => .cell t
  | .shared t _ => .shared t
  | .chan t _ => .pair (.chan .sender t) (.chan .receiver t)
  | .recv _ t _ | .send _ t _ _ => .sum .int t
  | .due f => .due f
  | .fn _ n | .recast _ n => .fn n

/-! ## Closing one value -/

structure Auto where
  /-- What each function returns. -/
  rets : List Ty
  /-- For each named type: a function that takes such a value and does nothing else, so the value closes there. -/
  ends : List Nat

/-- Close what is in variable `x`, which has a `t`, if it still has it. There are `n` variables. -/
def Auto.glue (A : Auto) : Ty → (x n : Nat) → Stmt
  | .pair a b, x, n => if (Ty.pair a b).quiet then .skip else
    .given x (.seq (.split x) (match a with
      | .due _ => .close n (n + 1)
      | _ => .seq (A.glue a n (n + 2)) (A.glue b (n + 1) (n + 2))))
  | .sum a b, x, n => if (Ty.sum a b).quiet then .skip else
    .given x (.when x (A.glue a n (n + 1)) (A.glue b n (n + 1)))
  | .own t, x, n => if (Ty.own t).quiet then .skip else
    .given x (.scope (.seq (.letv (.int 1)) (.seq
      (.while n (.first x (A.glue t (n + 1) (n + 2)) (.exit 0))) .stop)))
  | .box t, x, n => if (Ty.box t).quiet then .skip else .given x (.seq (.letv (.unbox x)) (A.glue t n (n + 1)))
  | .name k, x, _ => if (Ty.name k).quiet then .skip else .given x (.call (A.ends[k]?.getD 0) [x])
  | _, _, _ => .skip

/-- The variables from `k` on end here, from the last one to the first. If none of them closes anything, there is
nothing to put in: they are freed together. -/
def Auto.leave (A : Auto) (Γ : List Ty) (k : Nat) (rest : Stmt) : Stmt :=
  let l := (List.range Γ.length).drop k
  if l.all fun x => (tyAt Γ x).quiet then rest else
  l.foldl (fun s x => .seq (if (tyAt Γ x).quiet then .free x else A.glue (tyAt Γ x) x Γ.length) s) rest

/-! ## Whole programs -/

/-- A block that starts when there are `k` variables. -/
def Auto.block (A : Auto) (k : Nat) (r : Stmt × List Ty) : Stmt :=
  if ((r.2.drop k).all Ty.quiet) then r.1 else .seq r.1 (A.leave r.2 k .skip)

/-- The end of this statement is never reached. -/
def Stmt.leaves : Stmt → Bool
  | .exit _ | .stop => true
  | .seq a b => a.leaves || b.leaves
  | .block b => b.leaves
  | .ite _ a b | .when _ a b | .peek _ _ _ _ a b | .first _ a b => a.leaves && b.leaves
  | _ => false

/-- The types of the variables in `Γ` after one of two branches. `a` and `b` are the branches and the types at their ends. A
branch that moves a field changes the type of its variable. The types are the same at both ends, except for a variable that
is gone at one of them: then the other one counts. -/
def Auto.meet (Γ : List Ty) (a b : Stmt × List Ty) : List Ty :=
  if a.1.leaves then b.2.take Γ.length else if b.1.leaves then a.2.take Γ.length else
    Γ.mapIdx fun x t => if tyAt a.2 x = t then tyAt b.2 x else tyAt a.2 x

/-- `S` has the number of variables at the start of each `scope` around this statement. Also gives the types of the
variables after the statement. -/
def Auto.stmt (A : Auto) : (S : List Nat) → (Γ : List Ty) → Stmt → Stmt × List Ty
  | S, Γ, .seq a b =>
    let (a, Γ) := A.stmt S Γ a
    let (b, Γ) := A.stmt S Γ b
    (.seq a b, Γ)
  | _, Γ, .letv r => (.letv r, Γ ++ [r.ty Γ])
  | _, Γ, .decl t => (.decl t, Γ ++ [t])
  -- The old value closes first.
  | _, Γ, .assign x y =>
    let t := tyAt Γ x
    (if t.quiet then .assign x y else .seq (A.glue t x Γ.length) (.assign x y), Γ.set x (tyAt Γ y))
  | _, Γ, .store pl y =>
    let t := pl.ty Γ
    (if t.quiet then .store pl y else .block (.seq (.swap pl y) (A.glue t Γ.length (Γ.length + 1))), Γ)
  -- The new value may have another type, if the place is a field of a variable.
  | _, Γ, .swap pl y => (.swap pl y, (if fieldPath pl.f then Γ.modify pl.x (·.put pl.f (tyAt Γ y)) else Γ) ++ [pl.ty Γ])
  | S, Γ, .block b => let b := A.stmt S Γ b; (.block (A.block Γ.length b), b.2.take Γ.length)
  | S, Γ, .ite c a b =>
    let a := A.stmt S Γ a
    let b := A.stmt S Γ b
    (.ite c (A.block Γ.length a) (A.block Γ.length b), Auto.meet Γ a b)
  | S, Γ, .while c b => (.while c (A.block Γ.length (A.stmt S Γ b)), Γ)
  | _, Γ, .split y => (.split y, Γ ++ match tyAt Γ y with | .pair a b => [a, b] | _ => [])
  | S, Γ, .when y a b =>
    let (ta, tb) := match tyAt Γ y with | .sum ta tb => (ta, tb) | _ => (.int, .int)
    let a := A.stmt S (Γ ++ [ta]) a
    let b := A.stmt S (Γ ++ [tb]) b
    (.when y (A.block Γ.length a) (A.block Γ.length b), Auto.meet Γ a b)
  | S, Γ, .peek m ta tb pl a b =>
    let a := A.stmt S (Γ ++ [.ref m ta]) a
    let b := A.stmt S (Γ ++ [.ref m tb]) b
    (.peek m ta tb pl (A.block Γ.length a) (A.block Γ.length b), Auto.meet Γ a b)
  | S, Γ, .scope b => let b := A.stmt (Γ.length :: S) Γ b; (.scope (A.block Γ.length b), b.2.take Γ.length)
  -- Everything in the blocks that are left closes.
  | S, Γ, .exit j => (A.leave Γ (S[j]?.getD 0) (.exit j), Γ)
  | _, Γ, .call f ys => (.call f ys, Γ ++ [A.rets[f]?.getD .int])
  | _, Γ, .callv y ys => (.callv y ys, Γ ++ [match tyAt Γ y with | .fn n => A.rets[n]?.getD .int | _ => .int])
  | _, Γ, .close d y => (.close d y, Γ ++ [match tyAt Γ d with | .due f => A.rets[f]?.getD .int | _ => .int])
  | S, Γ, .given x b => let b := A.stmt S Γ b; (.given x (A.block Γ.length b), b.2.take Γ.length)
  | S, Γ, .first y a b =>
    let a := A.stmt S (Γ ++ [(tyAt Γ y).item]) a
    let b := A.stmt S Γ b
    (.first y (A.block Γ.length a) (A.block Γ.length b), Auto.meet Γ a b)
  | _, Γ, s => (s, Γ)

/-- The parameters close at the end of a function. Variable 0 has the result, which goes to the caller. -/
def Auto.fn (A : Auto) (F : Fn) : Fn := { F with body := A.block 1 (A.stmt [] (F.frame.map (·.ty)) F.body) }

/-- `ends` is the same as in `Auto`. -/
def Auto.of (ends : List Nat) (fns : List Fn) : Auto := ⟨fns.map (·.ret.ty), ends⟩

def autoFns (ends : List Nat) (fns : List Fn) : List Fn := fns.map (Auto.of ends fns).fn
def autoMain (ends : List Nat) (fns : List Fn) (p : Stmt) : Stmt :=
  let A := Auto.of ends fns
  A.block 0 (A.stmt [] [] p)

/-- The checker's answer for a program where values close by themselves. -/
def acceptsAuto (ends : List Nat) (fns : List Fn) (p : Stmt) : Bool := accepts (autoFns ends fns) (autoMain ends fns p)
def runAuto (ends : List Nat) (fns : List Fn) (fuel : Nat) (p : Stmt) : Out St :=
  run ((autoFns ends fns).map (·.body)) fuel (autoMain ends fns p)

/-- **Closing by itself is safe.** An accepted program never uses freed memory, never closes a value twice, and never
frees a value that still has to close. All of these are faults in `exec`. -/
theorem auto_never_faults {ends : List Nat} {fns : List Fn} {p : Stmt} (h : acceptsAuto ends fns p = true) (fuel : Nat) :
    runAuto ends fns fuel p ≠ .fault := accepted_never_faults h fuel

/-- **Everything closes.** Each value that has to close has its own number in the memory, and only closing it gives the
number back. At the end, no number is left. -/
theorem auto_never_leaks {ends : List Nat} {fns : List Fn} {p : Stmt} (h : acceptsAuto ends fns p = true) {fuel : Nat}
    {s : St} (hs : runAuto ends fns fuel p = .ok s) (c : Nat) : s.mem c = false := accepted_never_leaks h hs c

/-! ## What makes a value close exactly once

These hold for every program, also for one that isn't accepted. -/

/-- A value that still has to close is never just freed. -/
theorem unclosed_not_freed {v : Val} (h : v.quiet = false) (m : Mem) : v.drop m = none := by simp [Val.drop, h]

/-- Closing the same value a second time is a fault, whatever else is in memory. -/
theorem closing_twice_faults (fns : List Stmt) (k d y f c : Nat) (s : St) (hd : d < s.n) (hv : s.vals d = .due f c)
    (hc : s.mem c = false) : exec fns (k + 1) (.close d y) s = .fault := by
  simp [exec, St.take, hd, hv, hc, need, Out.bind]

/-- Closing a value gives back its number, before its own function runs. -/
theorem closing_uses_up (fns : List Stmt) (k d y f c : Nat) (s : St) (hd : d < s.n) (hv : s.vals d = .due f c)
    (hc : s.mem c = true) : exec fns (k + 1) (.close d y) s =
      exec fns k (.call f [y]) { s.setVal d .moved with mem := s.mem.set c false, log := f :: s.log } := by
  simp [exec, St.take, hd, hv, hc, need, Out.bind]

end Kraken
