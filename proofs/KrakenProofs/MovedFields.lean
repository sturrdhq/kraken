import KrakenProofs.Closing
/-! # Moving fields out of structs

`let name = user.name` takes the name, and the rest of `user` can still be used. In the small language a number takes the place of
the name, and the type of `user` says so (`checkPut`). So `user` as a whole can't be used, and neither can its name, until
`user.name` has a new value. At the end, what is left is freed: the number is nothing to free.

If only one branch moves the field, nobody knows at the end if it is still there. Kraken keeps a flag for the field at run time.
Here the field is a `T?` for that time: its tag is the flag. It is `none` once the value was moved, and closing or freeing the
struct looks at the tag. -/
namespace Kraken.Examples
open Rhs Stmt

/-- `struct User { name: str, text: str }`, in variable 2 -/
def user : List Stmt := [letv (new .int), letv (new .int), letv (pair 0 1)]
/-- `let x = user.f`, where the next variable is `n`. The value is in `n + 1`. -/
def takeAt (f : List Step) (n : Nat) : List Stmt := [letv (int 0), swap (var 2 f) n]
/-- `user.f = str()`. The next variable is `n`, and the last new one is `n + 1`. It has the old value. -/
def setAt (f : List Step) (n : Nat) : List Stmt := [letv (new .int), swap (var 2 f) n]
/-- `user.x.len()` -/
def size (f : List Step) : Stmt := letv (len (var 2 f))
/-- `&user` -/
def all_ : Stmt := letv (borrow false pr (var 2 []))

/-! ## One field moves, and the others stay -/

#guard good (user ++ takeAt [a] 3 ++ [size [b], letv (len (var 4 []))])
#guard good (user ++ takeAt [a] 3 ++ takeAt [b] 5 ++ [letv (len (var 4 [])), letv (len (var 6 []))])
-- the field is gone, and so `user` can't be used as a whole
#guard badLast (user ++ takeAt [a] 3 ++ [size [a]]) && bad (user ++ takeAt [a] 3 ++ [size [a]]) .fault
#guard badLast (user ++ takeAt [a] 3 ++ [all_])
-- let again = user.name
#guard badLast (user ++ takeAt [a] 3 ++ takeAt [a] 5 ++ [letv (len (var 6 []))])
-- user.name = str(): now all of it is there again
#guard good (user ++ takeAt [a] 3 ++ setAt [a] 5 ++ [all_, letv (len (deref 7 [a])), letv (len (var 4 []))])
#guard good (user ++ takeAt [a] 3 ++ takeAt [b] 5 ++ setAt [b] 7 ++ setAt [a] 9 ++ [letv (move 2), letv (len (var 11 [a]))])
#guard badLast (user ++ takeAt [a] 3 ++ takeAt [b] 5 ++ setAt [b] 7 ++ [letv (move 2), letv (len (var 9 [a]))])

/-! ## Pointers into the struct -/

-- let text = &user.text; let name = user.name; text.len()
#guard good (user ++ [letv (borrow false str (var 2 [b]))] ++ takeAt [a] 4 ++ [letv (len (deref 3 []))])
#guard good (user ++ [letv (borrow true str (var 2 [b]))] ++ takeAt [a] 4 ++ [letv (int 1), push (deref 3 []) 6])
-- a pointer to the field that moves, or to the whole struct
#guard badLast (user ++ [letv (borrow false str (var 2 [a]))] ++ takeAt [a] 4 ++ [letv (len (deref 3 []))])
#guard bad (user ++ [letv (borrow false str (var 2 [a]))] ++ takeAt [a] 4 ++ [letv (len (deref 3 []))]) .fault
#guard bad (user ++ [letv (borrow false pr (var 2 []))] ++ takeAt [a] 4 ++ [letv (len (deref 3 [a]))]) .fault
#guard badLast (user ++ [letv (borrow false pr (var 2 []))] ++ takeAt [a] 4 ++ [letv (len (deref 3 [b]))])

/-! ## Fields in fields

struct Page { user: User, title: str } -/

/-- `Page` in variable 4 -/
def page : List Stmt := user ++ [letv (new .int), letv (pair 2 3)]
def takeName (n : Nat) : List Stmt := [letv (int 0), swap (var 4 [a, a]) n]
#guard good (page ++ takeName 5 ++ [letv (len (var 4 [a, b])), letv (len (var 4 [b])), letv (len (var 6 []))])
-- the user in the page isn't whole any more, and neither is the page
#guard badLast (page ++ takeName 5 ++ [letv (borrow false pr (var 4 [a]))])
#guard badLast (page ++ takeName 5 ++ [letv (borrow false (.pair pr str) (var 4 []))])
-- page.user = User(..) brings back both
#guard good (page ++ takeName 5 ++ [letv (new .int), letv (new .int), letv (pair 7 8), swap (var 4 [a]) 9,
  letv (borrow false (.pair pr str) (var 4 [])), letv (len (deref 11 [a, a]))])

/-! ## Only one branch moves the field -/

/-- From here on, `user.f` may be gone: it is a `T?`. This adds four variables. -/
def mayGo (f : List Step) (n : Nat) : List Stmt := [letv (int 0), swap (var 2 f) n, letv (inr .int (n + 1)), swap (var 2 f) (n + 2)]
/-- `eat(user.f)`, where the field is there: its `T?` is `none` from now on. -/
def eatField (f : List Step) (n : Nat) : List Stmt := [letv (int 0), letv (inl str n), swap (var 2 f) (n + 1),
  .when (n + 2) stop (letv (len (var (n + 3) [])))]
/-- let c = ..; if c { eat(user.name) }. The next variable is 8. -/
def oneBranch (c : Int) : List Stmt := user ++ [letv (int c)] ++ mayGo [a] 4 ++ [ite 3 (prog (eatField [a] 8)) skip]

-- what is left is freed once, for every `c`
#guard [0, 1].all fun c => good (oneBranch c ++ [size [b]])
#guard [0, 1].all fun c => badLast (oneBranch c ++ [size [a]]) && badLast (oneBranch c ++ [all_])
-- without the flag, nobody knows what to free
#guard [0, 1].all fun c => bad (user ++ [letv (int c), ite 3 (prog (takeAt [a] 4)) skip]) .clean
#guard bad (user ++ [letv (int 1), ite 3 (prog (takeAt [a] 4)) skip, size [a]]) .fault
-- user.name = str() after the `if`: the old name is freed if it is still there, and `user` is whole again
#guard [0, 1].all fun c => good (oneBranch c ++ setAt [a] 8 ++ [all_, letv (len (deref 10 [a]))])
-- both branches move it, or the branch sets it again: no flag is needed
#guard [0, 1].all fun c => good (user ++ [letv (int c), ite 3 (prog (takeAt [a] 4)) (prog (takeAt [a] 4)), size [b]])
#guard [0, 1].all fun c => good (user ++ [letv (int c), ite 3 (prog (takeAt [a] 4 ++ setAt [a] 6)) skip, all_])

-- if c { eat(user.name) } else { let other = user }: the whole struct is gone in the other branch
#guard [0, 1].all fun c => good (user ++ [letv (int c), ite 3 (prog (takeAt [a] 4)) (letv (move 2))])
#guard [0, 1].all fun c => badLast (user ++ [letv (int c), ite 3 (prog (takeAt [a] 4)) (letv (move 2)), size [b]])
-- if c { eat(user.name); return }: nothing runs after that, so the name is still there after the `if`
#guard [0, 1].all fun c => good [.scope (prog (user ++ [letv (int c), ite 3 (prog (takeAt [a] 4 ++ [exit 0])) skip, all_]))]

/-! ## A new value for the whole struct -/

/-- `user = User(..)`. The next variable is `n`. -/
def renewAll (n : Nat) : List Stmt := [letv (new .int), letv (new .int), letv (pair n (n + 1)), assign 2 (n + 2)]
#guard good (user ++ takeAt [a] 3 ++ renewAll 5 ++ [all_, letv (len (deref 8 [a]))])
-- what was left of the old one is freed once, also if only one branch took the name
#guard [0, 1].all fun c => good (oneBranch c ++ renewAll 8 ++ [all_])
#guard [0, 1].all fun c => good (user ++ [letv (int c), ite 3 (prog (takeAt [a] 4 ++ renewAll 6)) skip, all_])

/-! ## Loops, and leaving early -/

/-- let mut more = 1; while more != 0 { body; more = 0 }. `body` starts with variable 4, and `n` is the next one after it. -/
def oneRound (body : List Stmt) (n : Nat) : List Stmt := user ++ [letv (int 1), .while 3 (prog (body ++ [letv (int 0), assign 3 n]))]
#guard good (oneRound (takeAt [a] 4 ++ setAt [a] 6) 8 ++ [all_])
-- without a new value, the field is gone in the second round
#guard bad (oneRound (takeAt [a] 4) 6) .clean
-- while true { eat(user.name); break }: at the end of the loop it may be gone
def leaves (body : List Stmt) : List Stmt := [.scope (.while 3 (prog (body ++ [exit 0])))]
#guard [0, 1].all fun c => good (user ++ [letv (int c)] ++ mayGo [a] 4 ++ leaves (eatField [a] 8) ++ [size [b]])
#guard [0, 1].all fun c => bad (user ++ [letv (int c)] ++ leaves (takeAt [a] 4)) .clean
-- a `break` before the field has its new value
#guard bad (user ++ [letv (int 1)] ++ [.scope (.while 3 (prog (takeAt [a] 4 ++ [.ite 3 (exit 0) skip] ++ setAt [a] 6)))] ++ [size [a]]) .fault

/-- `Item(link: &x, text: str())`, where `x` is variable 0 and the next variable is `n`. The value is in `n + 2`. -/
def item (n : Nat) : List Stmt := [letv (borrow false str (var 0 [])), letv (new .int), letv (pair n (n + 1))]
/-- `user.item` may be gone from here on. This adds four variables. `user` is in variable 5. -/
def itemMayGo (n : Nat) : List Stmt := [letv (int 0), swap (var 5 [a]) n, letv (inr .int (n + 1)), swap (var 5 [a]) (n + 2)]
/-- let mut user = User(item: Item(..), name: str()); let mut more = 1 -/
def withItem : List Stmt := [letv (new .int)] ++ item 1 ++ [letv (new .int), letv (pair 3 4), letv (int 1)]
-- while more != 0 { user.item = Item(..); more = 0 }: what the pointers in the field depend on doesn't add up from round to round
#guard good (withItem ++ itemMayGo 7 ++
  [.while 6 (prog (item 11 ++ [swap (var 5 [a]) 13] ++ itemMayGo 15 ++ [letv (int 0), assign 6 19])), letv (len (var 5 [b]))])

/-! ## Fields that close themselves

struct Two { x: A, y: A }, where `A` closes itself (see `Closing.lean`)

The value that moved out closes where it is then, and the struct closes the other one. If only one branch moved `x`, the tag says
if the struct still has to close it. -/

/-- A `Two` in variable 6 -/
def both_ : List Stmt := [newA 0, newA 3, letv (pair 2 5)]
/-- `let a = two.x`, where the next variable is `n`. The value is in `n + 1`. -/
def takeA (f : List Step) (n : Nat) : List Stmt := [letv (int 0), swap (var 6 f) n]
/-- `two.x` may be gone from here on. This adds four variables. -/
def mayGoA (n : Nat) : List Stmt := [letv (int 0), swap (var 6 [a]) n, letv (inr .int (n + 1)), swap (var 6 [a]) (n + 2)]
/-- `let a = two.x`, with the tag. It adds three variables, and the value closes at the end of the `when`. -/
def takeTag (n : Nat) : List Stmt := [letv (int 0), letv (inl tA n), swap (var 6 [a]) (n + 1), .when (n + 2) stop (letv (len (var (n + 3) [b])))]
/-- let c = ..; if c { let a = two.x }. The next variable is 12. -/
def oneBranchA (c : Int) : List Stmt := both_ ++ [letv (int c)] ++ mayGoA 8 ++ [ite 7 (prog (takeTag 12)) skip]
#guard closes AB both_ [0, 0]
#guard closes AB (both_ ++ takeA [a] 7) [0, 0]
#guard closes AB (both_ ++ takeA [a] 7 ++ takeA [b] 9) [0, 0]
-- { let a = two.x }: it closes at the end of the block, and the other one at the end
#guard closes AB (both_ ++ [block (prog (takeA [a] 7))]) [0, 0]
-- each `A` closes once, for every `c`
#guard [0, 1].all fun c => closes AB (oneBranchA c) [0, 0]
-- two.x = A(..): the old one closes there if nobody took it
#guard closes AB (oneBranchA 1 ++ [block (prog [newA 12, swap (var 6 [a]) 14])]) [0, 0, 0]
#guard closes AB (oneBranchA 0 ++ [block (prog [newA 12, swap (var 6 [a]) 14])]) [0, 0, 0]
-- a struct with its own `close` gets all of its fields, so nothing can be moved out of it
#guard closes AB [newB 0] [1, 0, 0]
#guard refused AB [newB 0, letv (int 0), swap (var 8 [b, a]) 9] .fault

end Kraken.Examples
