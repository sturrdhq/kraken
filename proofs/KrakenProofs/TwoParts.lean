import KrakenProofs.Examples

/-! # Two pointers into one value

A struct can have two pointers that lead into the same value, for example to its list and to its text. A function that gets
the struct can store one behind the other. Then the value points into itself, or a list points into it, and the caller has
to know that. Kraken's compiler missed this in some cases: the struct came out of a function, or it was in a list, in a
`T?`, in a map, or behind a pointer. The programs here are those cases, and the proven checker refuses all of them.

A text is a list with one item here. The pointer leads to the item, so a new text frees what the pointer leads to. -/

namespace Kraken.Examples
open Rhs Stmt

/-! ## A pointer to a number, and one to a text behind another pointer

struct H { n: int, r: &mut str }
struct G { n: &mut int, item: &str }
struct F { list: &mut [&str], g: G }                                                                            -/

abbrev hN := Ty.pair .int (.ref true strs)
abbrev gN := Ty.pair (.ref true .int) (.ref false str)
abbrev fN := Ty.pair (.ref true refs) gN
/-- Somewhere behind the `&mut` at `f` in ghost `g`, for the `&` at `src`. -/
def readThrough (g : Nat) (f src : List Step) : Spot := { through g f src with deep := true, mutable := false }

-- fn mk(h: &mut H) -> G { return G(n: &mut h.n, item: &*h.r) }
def mk : Fn where
  ghosts := [kept hN [toStr 1 [b]], kept strs []]
  ret := .new gN [{ toStr 0 [a] with f := [a] }, { within 1 with src := [b] }, readThrough 0 [b, go] [b]]
  params := [.new (.ref true hN) [toAll 0 []]]
  body := prog [letv (borrow true .int (deref 1 [a])), letv (int 0), letv (item false str (deref 1 [b, go]) 3), letv (pair 2 4), assign 0 5]
/-- What `mix` says about its parameter: a `t` with the list at `l`, the number at `n`, and the text at `i`. -/
def mixes (t : Ty) (l n i : List Step) (body : List Stmt) : Fn where
  ghosts := [kept t [toAll 1 l, toStr 2 n, { at0 3 with src := i }], kept refs [at0 3], kept .int [], seen str []]
  ret := nothing
  params := [.new (.ref true t) [toAll 0 []]]
  body := prog body
-- fn mix(f: &mut F) { f.list.push(f.g.item) }
def mixN : Fn := mixes fN [a] [b, a] [b, b] [letv (copy (deref 1 [b, b])), push (deref 1 [a, go]) 2]
#guard checkFn [] mk && checkFn [] mixN
-- `mix` has to say that it stores the text
#guard !checkFn [] { mixN with ghosts :=
  [kept fN [toAll 1 [a], toStr 2 [b, a], { at0 3 with src := [b, b] }], kept refs [], kept .int [], seen str []] }

/-- let mut s = str(); let mut out: [&str] = []; let mut h = H(n: 0, r: &mut s), in variable 5 -/
def newH : List Stmt := [letv (new str), letv (new .int), push (var 0 []) 1, letv (new (.ref false str)), letv (int 0),
  letv (borrow true strs (var 0 [])), letv (pair 3 4)]
/-- `out[0].len()`, where the next variable is `n` -/
def readOut (n : Nat) : List Stmt := [letv (int 0), letv (item false (.ref false str) (var 2 []) n), letv (copy (deref (n + 1) [])),
  letv (len (deref (n + 2) []))]
/-- `h.r` gets a new text. The next variable is `n`. -/
def newText (n : Nat) (r : Place) : List Stmt := [letv (new str), store r n]

-- let mut f = F(list: &mut out, g: mk(&mut h)); mix(&mut f)
def fromCall : List Stmt := newH ++ [letv (borrow true hN (var 5 [])), call 0 [6], letv (borrow true refs (var 2 [])), letv (pair 8 7),
  letv (borrow true fN (var 9 [])), call 1 [10]]
#guard goodF [mk, mixN] (fromCall ++ readOut 12) && goodF [mk, mixN] (fromCall ++ newText 12 (var 5 [b, go]))
-- *h.r = str(..); out[0].len()
#guard badF [mk, mixN] (fromCall ++ newText 12 (var 5 [b, go]) ++ readOut 13) .fault

-- struct F { list: &mut [&str], g: &mut G }
abbrev fP := Ty.pair (.ref true refs) (.ref true gN)
-- fn mix(f: &mut F) { f.list.push(f.g.item) }
def mixP : Fn where
  ghosts := [kept fP [toAll 1 [a], toAll 2 [b]], kept refs [at0 4], kept gN [toStr 3 [a], { at0 4 with src := [b] }], kept .int [], seen str []]
  ret := nothing
  params := [.new (.ref true fP) [toAll 0 []]]
  body := prog [letv (copy (deref 1 [b, go, b])), push (deref 1 [a, go]) 2]
-- let mut g = mk(&mut h); let mut f = F(list: &mut out, g: &mut g); mix(&mut f)
def twoSteps : List Stmt := newH ++ [letv (borrow true hN (var 5 [])), call 0 [6], letv (borrow true refs (var 2 [])),
  letv (borrow true gN (var 7 [])), letv (pair 8 9), letv (borrow true fP (var 10 [])), call 1 [11]]
#guard checkFn [] mixP && goodF [mk, mixP] (twoSteps ++ readOut 13)
#guard badF [mk, mixP] (twoSteps ++ newText 13 (var 5 [b, go]) ++ readOut 14) .fault

-- fn go(h: &mut H) { let mut out: [&str] = []; let mut f = F(list: &mut out, g: mk(h)); mix(&mut f); <then> }
def goN (more : List Stmt) : Fn := { mk with ret := nothing, body := prog ([letv (new (.ref false str)), letv (borrow true hN (deref 1 [])),
  call 0 [3], letv (borrow true refs (var 2 [])), letv (pair 5 4), letv (borrow true fN (var 6 [])), call 1 [7]] ++ more) }
#guard checkFn [mk, mixN] (goN (readOut 9)) && checkFn [mk, mixN] (goN (newText 9 (deref 1 [b, go])))
#guard !checkFn [mk, mixN] (goN (newText 9 (deref 1 [b, go]) ++ readOut 10))
#guard run [mk, mixN, goN (newText 9 (deref 1 [b, go]) ++ readOut 10)] (prog (newH ++ [letv (borrow true hN (var 5 [])), call 2 [6]])) == .fault

-- struct F { list: &mut [&str], g: [G] }
abbrev fL := Ty.pair (.ref true refs) (.own gN)
-- fn mix(f: &mut F) { let g = f.g.pop() else { return }; f.list.push(g.item) }
def mixL : Fn := mixes fL [a] [b, .inn, .hd, a] [b, .inn, .hd, b] [letv (pop (deref 1 [b])), letv (copy (var 2 [b])), push (deref 1 [a, go]) 3]
-- let mut f = F(list: &mut out, g: [mk(&mut h)]); mix(&mut f)
def inAList : List Stmt := newH ++ [letv (borrow true hN (var 5 [])), call 0 [6], letv (new gN), push (var 8 []) 7,
  letv (borrow true refs (var 2 [])), letv (pair 9 8), letv (borrow true fL (var 10 [])), call 1 [11]]
#guard checkFn [] mixL && goodF [mk, mixL] (inAList ++ readOut 13)
#guard badF [mk, mixL] (inAList ++ newText 13 (var 5 [b, go]) ++ readOut 14) .fault

-- struct K { r: &mut str, n: int }    struct H { k: &mut K, n: int }
abbrev kK := Ty.pair (.ref true strs) .int
abbrev hK := Ty.pair (.ref true kK) .int
-- fn mk(h: &mut H) -> G { return G(n: &mut h.n, item: &*h.k.r) }
def mkK : Fn where
  ghosts := [kept hK [toAll 1 [a]], kept kK [toStr 2 [a]], kept strs []]
  ret := .new gN [{ toStr 0 [a] with f := [b] }, { within 2 with src := [b] }, readThrough 0 [a, go, a, go] [b], readThrough 1 [a, go] [b]]
  params := [.new (.ref true hK) [toAll 0 []]]
  body := prog [letv (borrow true .int (deref 1 [b])), letv (int 0), letv (item false str (deref 1 [a, go, a, go]) 3), letv (pair 2 4), assign 0 5]
-- let mut k = K(r: &mut s, n: 0); let mut h = H(k: &mut k, n: 0); let mut f = F(list: &mut out, g: mk(&mut h)); mix(&mut f)
def behindTwo : List Stmt := [letv (new str), letv (new .int), push (var 0 []) 1, letv (new (.ref false str)), letv (borrow true strs (var 0 [])),
  letv (int 0), letv (pair 3 4), letv (borrow true kK (var 5 [])), letv (int 0), letv (pair 6 7), letv (borrow true hK (var 8 [])), call 0 [9],
  letv (borrow true refs (var 2 [])), letv (pair 11 10), letv (borrow true fN (var 12 [])), call 1 [13]]
#guard checkFn [] mkK && goodF [mkK, mixN] (behindTwo ++ readOut 15)
#guard badF [mkK, mixN] (behindTwo ++ newText 15 (var 8 [a, go, a, go]) ++ readOut 16) .fault

-- fn mix(f: F?) { let f = f else { return }; f.list.push(f.g.item) }
def mixQ : Fn where
  ghosts := [kept refs [at0 2], kept .int [], seen str []]
  ret := nothing
  params := [.new (opt fN) [toAll 0 [.inr, a], toStr 1 [.inr, b, a], { at0 2 with src := [.inr, b, b] }]]
  body := .when 1 skip (prog [letv (copy (var 2 [b, b])), push (var 2 [a, go]) 3])
-- let f: F? = F(list: &mut out, g: mk(&mut h)); mix(f)
def inAnOptional : List Stmt := newH ++ [letv (borrow true hN (var 5 [])), call 0 [6], letv (borrow true refs (var 2 [])), letv (pair 8 7),
  letv (inr .int 9), call 1 [10]]
#guard checkFn [] mixQ && goodF [mk, mixQ] (inAnOptional ++ readOut 12)
#guard badF [mk, mixQ] (inAnOptional ++ newText 12 (var 5 [b, go]) ++ readOut 13) .fault

-- fn mix(m: &mut [int: F]) { let f = &mut m[0]; f.list.push(f.g.item) }
def mixM : Fn := mixes (.own (.pair .int fN)) [.inn, .hd, b, a] [.inn, .hd, b, b, a] [.inn, .hd, b, b, b]
  [letv (int 0), seek .int fN (deref 1 []) (var 2 []) 3, ite 3 (prog [letv (item true (.pair .int fN) (deref 1 []) 4),
    letv (copy (deref 5 [b, b, b])), push (deref 5 [b, a, go]) 6]) stop]
-- let mut m: [int: F] = [:]; m[0] = F(list: &mut out, g: mk(&mut h)); mix(&mut m)
-- A new key adds an item. `setKey` could also replace one. Then the checker doesn't know in which field the pointers are,
-- and it refuses the call to `mix`, also in a program that is safe.
def inAMap : List Stmt := newH ++ [letv (borrow true hN (var 5 [])), call 0 [6], letv (borrow true refs (var 2 [])), letv (pair 8 7),
  letv (new (.pair .int fN)), letv (int 0), letv (pair 11 9), push (var 10 []) 12, letv (borrow true (.own (.pair .int fN)) (var 10 [])), call 1 [13]]
#guard checkFn [] mixM && goodF [mk, mixM] (inAMap ++ readOut 15)
#guard badF [mk, mixM] (inAMap ++ newText 15 (var 5 [b, go]) ++ readOut 16) .fault

/-! ## A pointer to an item

`&mut fs[0]` leads to a struct in a list. The checker doesn't keep the fields of that struct apart, but it knows the types of
the pointers in it. -/

-- struct F { list: &mut [&str], x: &str, y: &T }
-- fn first(fs: &mut [F]) { let f = &mut fs[0]; f.list.push(f.x) }, where the list may only get what is in `more`
abbrev xy (t : Ty) := Ty.pair (.ref true refs) (.pair (.ref false str) (.ref false t))
def first_ (t : Ty) (more : List Spot) : Fn where
  ghosts := [kept (.own (xy t)) [toAll 1 [.inn, .hd, a], { at0 2 with src := [.inn, .hd, b, a] }, { at0 3 with src := [.inn, .hd, b, b] }],
    kept refs more, seen str [], seen t []]
  ret := nothing
  params := [.new (.ref true (.own (xy t))) [toAll 0 []]]
  body := prog [letv (int 0), letv (item true (xy t) (deref 1 []) 2), letv (copy (deref 3 [b, a])), push (deref 3 [a, go]) 4]
-- `f.y` has another type, so it can't be what is stored
#guard checkFn [] (first_ strs [at0 2]) && !checkFn [] (first_ strs [at0 3]) && !checkFn [] (first_ strs [])
-- with two pointers of the same type, it could be either, so the list has to allow both
#guard !checkFn [] (first_ str [at0 2]) && checkFn [] (first_ str [at0 2, at0 3])

end Kraken.Examples
