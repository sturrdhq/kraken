import KrakenProofs.Order
/-! # Values without a name

`for x in [&xs[0]] { .. }` makes a list that has no name. The small language has no such values: here it is a variable in a block
around the statement. So it lasts until the whole statement is over, and what it borrows is needed that long. Nothing new had to be
proven for this, the theorems are about every block.

Kraken's compiler made five mistakes with such values. In three places it forgot what they borrow, in one that a name in a pattern
ends with its arm, and in one that a condition can leave its loop. Here is one program for each. As in `Order.lean`, the program has its steps as they run, where
the proven checker refuses it. After it come the steps as the compiler saw them, and those are accepted.

`compare.py` writes such values into its random programs, with `with_` around them. -/
namespace Kraken.Examples
open Rhs Stmt

/-- `s` with new values that have no name: `make` puts them in variables, and they end together with `s`. -/
def with_ (make s : List Stmt) : Stmt := block (prog (make ++ s))
/-- A pointer that is in `*p` or in the variable `y`, read once. It adds two variables, and the first one is `n`. -/
def readAt (pl : Place) (n : Nat) : List Stmt := [letv (copy pl), read n]

/-! ## 1. A loop that takes a new list

for x in [&xs[0], &xs[0]] {
    x.len()
    xs = []
}

Each round takes the next item out of the list. The second one reads a text that is gone. -/

/-- `[&xs[0], &xs[0]]` is variable 7 -/
def twoOf : List Stmt := [look0, look0, letv (new sight), push (var 7 []) 5, push (var 7 []) 6]
/-- The loop ends when the list is empty. The item is variable 9, and the next one in the body is 10. -/
def takeAll (body : List Stmt) : List Stmt := [letv (int 1), .scope (.while 8 (.first 7 (prog body) (.exit 0)))]
#guard bad (start 0 ++ [with_ twoOf (takeAll ([read 9] ++ clear 11))]) .fault
-- the change comes first: this goes wrong in the first round
#guard bad (start 0 ++ [with_ twoOf (takeAll (clear 10 ++ [read 9]))]) .fault
-- nothing changes `xs` in the loop, or only after it
#guard good (start 0 ++ [with_ twoOf (takeAll [read 9])] ++ clear 5)
-- what the compiler saw: the list borrows nothing, as if its pointers led to `other`
def others : List Stmt := [letv (borrow false str (var 2 [])), letv (borrow false str (var 2 [])), letv (new sight), push (var 7 []) 5, push (var 7 []) 6]
#guard good (start 0 ++ [with_ others (takeAll ([read 9] ++ clear 11))])

/-! ## 2. `when` on a new enum

when &Some(&xs[0]) {
    Some(p) { xs = []; p.len() }
    None { }
}  -/

/-- `Some(&xs[0])` is variable 6 -/
def someOf : List Stmt := [look0, letv (inr .int 5)]
/-- In the arm, variable 7 points at what is in the enum. -/
def inEnum (arm : List Stmt) : List Stmt := [peek false .int sight (var 6 []) skip (prog arm)]
#guard bad (start 0 ++ [with_ someOf (inEnum (clear 8 ++ readAt (deref 7 []) 9))]) .fault
#guard good (start 0 ++ [with_ someOf (inEnum (readAt (deref 7 []) 8 ++ clear 10))])
-- `when Some(&xs[0])` moves the enum, and then variable 7 is the pointer itself. The compiler had this one right.
#guard bad (start 0 ++ [with_ someOf [.when 6 skip (prog (clear 8 ++ [read 7]))]]) .fault
-- what the compiler saw: nothing in the arm needs `xs`
#guard good (start 0 ++ [with_ someOf (inEnum (clear 8))])

/-! ## 3. A call that gets a pointer to a new value

fn out(l: &[&str]) -> &str { return l[0] }
show(out(&[&xs[0]]), change(&mut xs))

The result leads into `xs`, and not into the list. `show` still needs it when `change` runs. -/

def out_ : Fn where
  ghosts := [seen refs [within 1], seen str []]
  ret := .new sight [within 1]
  params := [.new (.ref false refs) [⟨0, [], false, false, false, false, []⟩]]
  body := prog [letv (int 0), letv (item false sight (deref 1 []) 2), letv (copy (deref 3 [])), assign 0 4]
#guard checkFn [] out_
/-- `[&xs[0]]` is variable 6 -/
def listOf : List Stmt := [look0, letv (new sight), push (var 6 []) 5]
/-- `out(&[&xs[0]])` is variable 8 -/
def called : List Stmt := [letv (borrow false refs (var 6 [])), call 0 [7]]
#guard badF [out_] (start 0 ++ [with_ listOf (called ++ clear 9 ++ [read 8])]) .fault
#guard goodF [out_] (start 0 ++ [with_ listOf (called ++ [read 8] ++ clear 10)])
-- the result may be used when the list is gone, because it doesn't lead there
#guard goodF [out_] (start 0 ++ [letv (borrow false str (var 2 [])),
  block (prog [look0, letv (new sight), push (var 7 []) 6, letv (borrow false refs (var 7 [])), call 0 [8], assign 5 9]), read 5])
-- what the compiler saw: nothing needs the result any more
#guard goodF [out_] (start 0 ++ [with_ listOf (called ++ clear 9)])

/-! ## 4. A name that a pattern takes out

show(when Some(str()) { Some(s) { &s } None { &other } })

`s` has the text now, and `s` ends with its arm. That is before `show` runs. -/

/-- `Some(str())` is variable 6, and the value of the `when` goes to 7. -/
def someText : List Stmt := [letv (new .int), letv (inr .int 5), decl sight]
/-- `{ &s }` for the text in `pl`. The next variable is `n`. -/
def lendTo (pl : Place) (n : Nat) : Stmt := prog [letv (borrow false str pl), assign 7 n]
#guard bad (start 0 ++ [with_ someText [.when 6 (lendTo (var 2 []) 9) (lendTo (var 8 []) 9), read 7]]) .fault
-- the arm reads `s` itself, or gives a pointer to something else
#guard good (start 0 ++ [with_ someText [.when 6 (lendTo (var 2 []) 9) (prog [letv (len (var 8 [])), letv (borrow false str (var 2 [])), assign 7 10]), read 7]])
-- what the compiler saw: `s` is still in the enum, and that lasts until the statement is over. This is `when &Some(str())`
#guard good (start 0 ++ [with_ someText [peek false .int str (var 6 []) (lendTo (var 2 []) 9) (lendTo (deref 8 []) 9), read 7]])

/-! ## 5. A condition that leaves its loop

while { let t = xs; if c { break }; xs = t; c } { }
xs.len()

After the `break`, nothing is in `xs`. The compiler refuses `break` and `continue` in a condition now. -/

/-- `c` is variable 4. The condition is the start of each round. After the first round, `c` is false. -/
def leaves_ (jump : Stmt) : Stmt := .scope (.while 4 (prog [letv (move 0), ite 4 jump skip, assign 0 5, letv (int 0), assign 4 6]))
#guard badLast (start 1 ++ [leaves_ (.exit 0), letv (len (var 0 []))]) &&
  run [] (prog (start 1 ++ [leaves_ (.exit 0), letv (len (var 0 []))])) == .fault
-- `xs` gets a new list before anything reads it
#guard good (start 1 ++ [leaves_ (.exit 0)] ++ renew 5 ++ [letv (len (var 0 []))])
-- what the compiler saw: every round goes on to its end
#guard good (start 1 ++ [leaves_ skip, letv (len (var 0 []))])

end Kraken.Examples
