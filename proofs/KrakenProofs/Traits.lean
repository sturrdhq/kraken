import KrakenProofs.FnValues
/-! # Traits

`trait Named { fn name(&self, other: &str) -> &str from self }` says what a function can do, and `impl Named for Person` has
the function. Whoever writes `person.name("x")` only sees the signature in the trait. The compiler knows the type of `person`, so
it calls the function of the `impl` directly. There is no function value, and nothing to look up at run time.

In the small language, the signature in the trait is an entry in the list of functions, as for a function type. `Self` and the types of
the trait are already filled in, so there is one entry for each `impl`. The pair of the two is in `Defs.pairs`, and the checker looks at
it with `fits`. `trait_call_ok` then says that a call is safe that was checked with the signature in the trait. This is so for every function that
fits, so even the wrong `impl` for the same type couldn't touch freed memory. But the program would do something else than it says,
and `resolve_any_order` is about that. -/
namespace Kraken

/-- **A call through a trait.** The checker only used the signature `S` in the trait, and the program calls `f` from the `impl`.
What comes after the call then has what the checker says, and nothing in it touches freed or moved memory. -/
theorem trait_call_ok [Defs] {fns : List Fn} (hF : Checked fns) {f n : Nat} {S : Fn} (hf : (f, n) ∈ Defs.pairs)
    (hS : fns[n]? = some S) {C : Ctx} (hC : C.Ok) {A B : Env} {s : St} {ys : List Nat} (hA : C.Fix A)
    (h : Inv s.n (C.conc A) s) (hc : checkCall C.G A S (ys.map (C.m + ·)) = some B) (fuel : Nat) :
    Good fns C B [] s (exec (fns.map (·.body)) (fuel + 1) (.call f (ys.map (C.b + ·))) s) := by
  obtain ⟨F, h1, h2⟩ := runs_value hF (exec_ok hF fuel) (.step .self hf) hS
  simp only [exec, List.getElem?_map, h1, Option.map_some]
  exact runCall_ok (checkFn_ok (hF.fn S (List.mem_of_getElem? hS))).1 h2 hC hA h hc

/-- The examples below write such a call with a function value. It does the same as the direct call. -/
theorem value_is_direct {fns : List Stmt} {fuel y f n : Nat} {ys : List Nat} {s s' : St} (h : s.take y = some (.fn f n, s')) :
    exec fns (fuel + 1) (.callv y ys) s = exec fns (fuel + 1) (.call f ys) s' := by
  have hn : s'.n = s.n := by
    unfold St.take at h
    split at h
    · split at h
      · cases h
      · obtain rfl := (Prod.mk.inj (Option.some.inj h)).2; rfl
    · cases h
  simp only [exec, h, need, Out.bind, hn]

/-! ## Which `impl` counts

The checker and the code generator both look for the `impl` of a trait for a type. They have to find the same one, whatever order the
modules are in. That is so if no two are for the same trait and the same type, and the compiler refuses programs with two. -/

/-- `impl Shape for Circle`: the trait, the type and the functions, each as a number. -/
structure Impl where
  shape : Nat
  type : Nat
  fns : List Nat
  deriving DecidableEq, Repr

/-- The first `impl` in the list for this trait and this type. -/
def resolve (l : List Impl) (shape type : Nat) : Option Impl := l.find? fun i => i.shape == shape && i.type == type

/-- No two are for the same trait and the same type. -/
def OnePerPair (l : List Impl) : Prop := l.Pairwise fun a b => ¬(a.shape = b.shape ∧ a.type = b.type)

theorem resolve_mem {l : List Impl} (h : OnePerPair l) {i : Impl} (hi : i ∈ l) : resolve l i.shape i.type = some i := by
  induction l with
  | nil => cases hi
  | cons a l ih =>
    obtain ⟨h1, h2⟩ := List.pairwise_cons.mp h
    simp only [resolve, List.find?_cons]
    rcases List.mem_cons.mp hi with rfl | hi
    · simp
    · have : (a.shape == i.shape && a.type == i.type) = false := by
        simpa only [Bool.and_eq_false_iff, beq_eq_false_iff_ne, ne_eq, Decidable.not_and_iff_or_not] using h1 i hi
      simp only [this]
      exact ih h2 hi

theorem resolve_some {l : List Impl} {t u : Nat} {i : Impl} (h : resolve l t u = some i) : i ∈ l ∧ i.shape = t ∧ i.type = u := by
  refine ⟨List.mem_of_find?_eq_some h, ?_⟩
  simpa using List.find?_some h

/-- **The same one in any order.** -/
theorem resolve_any_order {l l' : List Impl} (h : OnePerPair l) (hp : l.Perm l') (t u : Nat) : resolve l t u = resolve l' t u := by
  have h' : OnePerPair l' := (hp.pairwise_iff fun hab hba => hab ⟨hba.1.symm, hba.2.symm⟩).mp h
  cases h1 : resolve l t u with
  | some i =>
    obtain ⟨a, rfl, rfl⟩ := resolve_some h1
    exact (resolve_mem h' (hp.mem_iff.mp a)).symm
  | none =>
    cases h2 : resolve l' t u with
    | none => rfl
    | some i =>
      obtain ⟨a, rfl, rfl⟩ := resolve_some h2
      rw [resolve_mem h (hp.mem_iff.mpr a)] at h1
      cases h1

namespace Examples
open Rhs Stmt

-- with two for the same pair, the order decides
#guard resolve [⟨0, 0, [1]⟩, ⟨0, 0, [2]⟩] 0 0 != resolve [⟨0, 0, [2]⟩, ⟨0, 0, [1]⟩] 0 0

-- trait Finds { fn find(&self, key: &str) -> &str from self }
-- impl Finds for Names { fn find(&self, key: &str) -> &str from self { return &self.all[0] } }
-- impl Finds for Echo { fn find(&self, key: &str) -> &str { return key } }
def finds : List Impl := [⟨0, 0, [0]⟩, ⟨0, 1, [1]⟩]
/-- `let p = <a value of type u>.find(&key)`. Both types are a list of texts here. -/
def findIn (u : Nat) (more : List Stmt) : List Stmt := match resolve finds 0 u with
  | some ⟨_, _, [f]⟩ => chosen f 2 more
  | _ => []
-- let p = names.find(&key); move key; p.len()
#guard goodV [(0, 2)] picks (findIn 0 dropKey)
-- the `impl` for `Echo` doesn't fit, because it gives `key` back. If the compiler took it, the same lines would use freed memory
#guard badV [(1, 2)] picks (findIn 1 dropKey) .fault
-- the caller doesn't know more than the trait says, although `find` of `Names` gives no pointer into `key`
#guard badLastV [(0, 3)] picks (chosen 0 3 dropKey)

-- trait Fills { fn fill(&mut self from a, a: &str, note: &str) }, and the same without `from`. The first can also stand over an `impl`
-- that stores nothing.
#guard fits (Fn.type put) put && fits (Fn.type put) { storesNot with body := .stop } && !fits storesNot put

-- trait Next { fn next(&mut self) -> Pair }. An `impl` that takes a `Pair` out fits, and one that makes a `Pair` with a pointer into
-- `self` doesn't: the caller goes on using `self`
#guard goodV [(0, 2)] [nextOf, header, Fn.type nextOf] (firstVia 0) && badV [(1, 2)] [nextOf, header, Fn.type nextOf] (firstVia 1) .fault

end Examples
end Kraken
