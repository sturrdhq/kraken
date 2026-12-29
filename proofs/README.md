# Kraken's memory rules, proven in Lean

This folder has a small version of Kraken, a checker for it, and a proof that the checker is right.

## What is proven

If the checker accepts a program, then however long the program runs:

- it never uses memory that was freed or moved, never frees anything twice, and never follows a bad
  pointer (`accepted_never_faults`)
- when it finishes, it has freed everything it allocated (`accepted_never_leaks`)

Both are in `KrakenProofs/Soundness.lean`. `KrakenProofs/Auto.lean` proves the same for programs with structs that close
themselves (`auto fn close(self)`): no value closes twice, and at the end every value has closed (`auto_never_faults`,
`auto_never_leaks`). A program can start other tasks with `spawn`. `KrakenProofs/Tasks.lean`
proves the same for all of them, in whatever order they run (`tasks_never_fault`, `tasks_never_leak`). It also proves
that no pointer ever goes from one task to another (`sent_without_pointers`, `cells_have_no_pointers`,
`channels_have_no_pointers`), and that a channel gives every value to one task, in the order they were sent
(`channels_keep_order`). A value that can't be sent comes back to its task (`send_back`).
`KrakenProofs/MovedOut.lean` proves that the checker always knows where a pointer leads: every place that a usable
variable points at is one that the checker has listed for it (`pointers_known`).
`KrakenProofs/FnValues.lean` is about function values. A value of a function type always has a function in it that does
what the type says (`value_has_function`). So a call through a value is as safe as a direct call.

The proofs use no `sorry`, and only Lean's three standard axioms.

The small language has numbers, strings, lists, structs, enums, `T?`, recursive types, `&` and `&mut` pointers, moving,
copying, `push`, `pop`, `take()`, `if`, `when`, `while`, a pointer to every item of a list, a part of a list, nested blocks,
`return`, `break` and `continue` anywhere, and functions, which may call themselves. A function can also be a value: in a
variable, a field or a list, as an argument, or as a result. `fails`, `fail`, `try` and `else err` are written with these (see "Leaving early" and
"Errors" below). So are `for` loops, `replace`, `insert` and more (see "Loops over a list" and "List methods"). A struct can
close itself. It also has `Mutex[T]`, `Shared[T]`, `Channel[T]` and `spawn`. Both kinds of
pointer can be kept anywhere: in a struct, in a list, in an enum, in a `T?`, in a mutex, or behind another pointer.

Changing something through a `&`, or copying a `&mut` or a mutex, also counts as an error when the program
runs. So does sending a pointer to another task, or changing what is in a `Shared[T]`. So the proof shows that an
accepted program never does any of that either. Only the value in a mutex can be changed through a `&`.

## The rules it proves

- **Separate fields.** `&mut p.a` and `&mut p.b` can be used at the same time, also when `p` is a
  `&mut` pointer. Two places overlap if one field path leads through the other. All items of a list
  count as one place, and so does everything inside them.
- **What a pointer depends on.** The place it points at, and every `&mut` it was made from. If `w.r` is
  a `&mut` to `s`, then `&mut w.r.a` depends on both `s.a` and `w.r.a`. While it is in use, neither can be
  changed. What is reached through a `&` depends only on the place it points at.
- **Which field has the pointer.** If a struct has several pointers, the checker knows which places each
  one may point at. So `w.a` and `w.b` can be used at the same time. This is also so if the struct is in an enum, a `T?`, a
  box or a list, where all items count as one. With a pointer to an item, as in `let f = &mut fs[0]`, it only knows the types
  of the pointers in there. So `f.list.push(f.item)` stores an `&str` from the struct, but it could be any `&str` in it.
- **A `&mut` is never copied.** It can be moved with the struct or list it is in, or used to make a new
  pointer. A struct with a `&mut` in it has no `.copy()`.
- **Behind a `&`, everything is read-only,** also what a `&mut` in there points at.
- **Enums, `T?` and boxes.** An enum counts as one place, with everything in it. So does a `T?`.
  `when &mut e` gives pointers to what is inside, and they depend on all of `e`. While one is in use, `e`
  can't be changed. The pointers from one case can be used together, and also after the `when`.
- **`when e` on a variable** moves `e`. What was inside belongs to the new variables.
- **`take()`** needs a `&mut` to the `T?`, or the variable itself, and nothing may point into it. It leaves
  `none`. A pointer that comes out still depends on what it depended on before.
- **Recursive types.** A type can hold itself in a list, a box or a pointer: `struct Node { next: Node? }`,
  `enum Tree { Leaf, Fork(Tree, Tree) }`, `struct Chain { up: &mut Chain? }`. A loop can follow them.
- **Leaving early.** `return`, `break` and `continue` free everything declared in the blocks they leave,
  newest first. The code after a loop has to be right for the normal end and for every `break`. The next
  round has to be right after every `continue`. Moving `s` and then doing `break` is fine inside the loop,
  but `s` can't be used after it.
- **A branch that leaves,** such as `else { return }`, has no effect on the code right after it.
- **A block after `else` that goes on,** as in `load() else err { print(err); 0 }`, is a branch like any other and needs no rule of its
  own. After it, the value can point at everything that one of the two ways points at, and what one of them moved is gone.
- **Errors.** `fn f(..) -> T from a fails E from b`: the result depends only on `a`, and the error only
  on `b`. A `fail` with a pointer to a local variable is rejected, and so is a `try` that could pass one on.
- **Unusable variables.** When a variable becomes unusable, so does everything that points into it. The
  exception is a `&mut` that ends: pointers made from it can still be used.
- **Calls.** A call is checked from the function's signature alone, and each function is checked once,
  without knowing who calls it.
- **`from` on a result.** `fn pick(names: &[str], key: &str) -> &str from names`: the caller treats the
  result as pointing into `names`. The body is rejected if it can return anything else.
  `from p.text` names one field, so the other fields stay free.
- **`from` on a `&mut` parameter.** `fn put(out: &mut [&str] from a, a: &str)`: the function may store
  `a` in `out`, and nothing else. The caller counts `a` as stored in `out` before the call.
- **Values moved out of a `&mut`.** `fn next(q: &mut Queue) -> Pair`, where a `Queue` holds a list of `Pair`s: the `Pair`
  was moved out of the list. It has the pointers it already had, but it doesn't point into the queue. So the caller can
  change `q` while it uses the `Pair`. A body that returns a new `Pair` with a pointer into `q` is rejected, unless the
  signature says `from q.name`. The same goes for `fails`, and for what a function stores in another `&mut` parameter.
- **Function values.** A call through a value is checked from the type of the value, because nobody knows which function is
  in it. So a function only fits a type that says at least as much as the function does (`fits`):
  - The parameters, the result and the error have the same types.
  - Every place that the result or the error can point into is in the type. `fn(a: &[str], b: &str) -> &str` can have a
    `pick` with `from a` in it, but not the other way around.
  - Everything that the function stores in a `&mut` parameter is in the type.
  - If the type says that a result was moved out of a `&mut`, the function can't return a pointer into it.

  A value can go on to a type that says more. Inside a list or behind a `&mut`, the two types have to be the same.
  Otherwise someone could put a function in there that does more than the first type says.
- **Traits.** The signature in a trait is for its `impl`s what a function type is for its functions, so the same `fits` decides which
  `impl` is right. A caller only knows what the trait says. The compiler knows the type, so it calls the function of the `impl`
  directly: `trait_call_ok` proves that this is safe. `resolve_any_order` proves that the order of the `impl`s in a program doesn't
  matter if no two are for the same trait and the same type. The proof has no names, no modules and no type parameters: each version
  of a generic `impl` is a function of its own there.
- **Saving a pointer for the caller.** If a function stores a pointer somewhere the caller can see, and
  made it from one of its own `&mut` parameters, that part of the parameter is locked until the function
  ends. After saving a `&mut w.a[0]`, the function can't use `w.a`. After saving a `&w.a[0]`, it can still
  read it. The other fields of `w` stay free.
- **Moving in a loop** is allowed if the variable gets a new value before the next round.
- **Moving a `&mut` pointer along** is allowed: `let q = &mut *c`, then `c = q`.
- **Loops over a list.** `for x in &mut xs` gives a `&mut` to each item. These can be kept, in a list or in a variable from
  outside the loop, because each one leads to a different item. The list can't be used while one of them is in use, in the loop
  or after it. A `&mut` that is made in the loop, like `&mut xs[i]`, can't be kept this way, because the next round could make
  the same one again. `for x in &xs` works the same with `&`.
- **Keeping a part of an item,** as in `for x in &mut xs { kept.push(&mut x.s) }`, or an item of a list in it, with a loop in the
  loop. At the end of a round, `x` is gone, and what was kept only depends on `xs`. So `xs` stays locked as long as it is used,
  also after a `break` or a `continue`. In one round, `x.s` can't be kept twice, and `x.s` can't be changed after it was kept. An
  inner loop like `for i in 0..2 { kept.push(&mut x.s) }` is refused, because `x` is the same item in each of its rounds.
- **`replace(&mut p, v)`** puts `v` in `p` and gives back the old value. The old value keeps the pointers it had, but it doesn't
  point into `p`. So `p` can be used and changed while the old value is there. Nothing may point into `p` when it is replaced.
- **List methods.** `insert`, `append`, `remove`, `truncate`, `clear` and `reverse` change the list, so nothing may point into it.
  `insert` and `append` store a value in the list, like `push`. What `remove` gives back has the pointers it had, and doesn't
  point into the list. After `clear` on a variable, the list has no pointers any more, and what they led to is free.

### Parts of lists

`xs[a..b]` is a `&[T]`: the address of item `a`, and a length. `Slices.lean` has a small program for every rule below.

- **How it is modelled.** A `&[T]` is a list with a `&` to each item of the part. "The address plus `i`" is the pointer to item
  `a + i`, and the program never uses the address in another way. Each of these pointers can go bad by itself, for example when
  the list grows and its items move. So the two results also hold for a `&[T]`: a program never reads an item that is gone.
- **`xs[a..b]`** makes a pointer to every item, and then keeps those from `a` up to `b` (`slice`). A range that isn't in the list
  stops the program. `xs.slice(a, b)` gives `none` then. A copy of a `&[T]`, or a part of it, has the same pointers.
- **All of the list stays locked** while a part is used, because the checker doesn't know which items are in it. The list can be
  read, but it can't grow, change, move or end. `xs.pop()` is refused, also if the last item isn't in the part.
- **A part of a part** depends on the list, and not on the first part. So the first one can get a new value or end. The same goes
  for a pointer to an item, `&v[0]`, and for what a function returns.
- **`&fixed`,** where a `&[T]` is wanted, is a list with a pointer to each field: a fixed array is a struct in the small language.
- **`&mut` parts** don't exist in Kraken. The proof covers them too: `slice` also works for a list of `&mut`.

### Moving a field out of a struct

`let name = user.name` moves one field out. The other fields can still be used, and `user` as a whole can't, until
`user.name = ..` puts a new value there. `MovedFields.lean` has a small program for every rule below.

- **How it is modelled.** A number takes the place of the field, and the type of the variable says so. So the checker sees
  from the type which fields are gone. At the end of the block, the struct is freed as usual, and a number is nothing to free.
  It also forgets what the pointers in the old value depended on. Otherwise that list gets longer in every round of a loop.
- **A field that only one branch moves.** Kraken has a flag for each moved field at run time (`src/parts.rs`). In the small language,
  such a field is a `T?` from then on, and its tag is the flag: `none` once the value was moved. After the `if`, the field can't be
  used, because nobody knows if it is there. It can get a new value: then the old one is freed, if there still is one.
- **Loops and early exits.** At the start of every round, the fields have to be as they were in the first one. A field that
  moves in a loop needs a new value before the next round, or the loop has to end.
- **Pointers.** A pointer to `user.text` can still be used after `user.name` was moved. One to `user.name`, or to all of
  `user`, can't.
- **A new value for all of `user`** frees what was left in the old one. After that, every field is there again.
- **Fields that close themselves.** The value that was moved out closes where it is then, and the struct closes the rest. With
  a flag, each value still closes exactly once. Nothing can be moved out of a struct that has its own `close`, because `close`
  gets all of it.

The two results cover all of this. So a moved field is never used, freed twice or forgotten, for every way through the
program. Only a field of a variable can be moved out this way, also a field in a field. For what is in a list or
behind a pointer, the proof and the compiler both need `replace`, `pop` or `take()`.

### The order inside one statement

In Kraken, `xs = { r = &xs[0]; [str()] }` is one statement. The small language has no such statements. Each part is a step
of its own, in the order in which it runs. So the two results also hold for the order inside a statement, if the steps are
written down in the right order. `compare.py` does that. This is the order in Kraken:

- The new value and the arguments come first, from left to right. The old value is freed after that, and the new one goes in
  its place. So a pointer to the old value that was made on the way can't be used any more.
- The right side of `&&`, `||` and `else`, and each side of an `if`, only runs sometimes. After it, a variable can have what
  it had before, or what it got there. A pointer keeps everything locked that it could lead to.
- A value without a name that closes itself closes at the end of the statement, after the write. In a nested `{ }`, it closes
  at the end of that block.
- The end of a nested block only ends what was made in that block. The pointers that the rest of the statement needs stay.

The compiler had a bug in each of these. `Order.lean` has them as small programs: the steps in the right order, where the
checker refuses them, and the steps as the compiler saw them, where it accepts them.

### Values without a name

`for x in [&xs[0]] { .. }` makes a list that has no name. In the small language, every value is in a variable. So the list is
one more variable, in a block around the whole statement. Nothing new had to be proven for this, because the two results hold for
every block. These rules follow from it:

- **It lasts until the statement is over.** For a `for` or a `when`, that is after the body. What it borrows stays locked that long.
  In the condition of an `if` or a `while`, it ends before the body starts.
- **A pointer that was read out of it** leads to what the value borrowed, and not into the value. So it can be used after the
  statement, and keeps the same things locked: `kept = out(&View(&text))` locks `text`.
- **A name in a pattern** that takes something out, as in `when Some(str()) { Some(s) { .. } .. }`, ends with its arm. So the arm
  can't give back a pointer to `s`. With `when &Some(str())`, `s` is a pointer into the value, and that lasts longer.
- **A condition runs in every round of a `while`.** It is written as the first statement of the round. If it could leave the loop,
  a value that it moved would be gone after the loop. The compiler refuses `break` and `continue` there.

The rules were right in each of these cases, but the compiler had a bug in all of them. `Unnamed.lean` has them as small programs, in
the same way as `Order.lean`.

### Structs that close themselves

`auto fn close(self)` runs by itself when a value ends. The order is the one in DESIGN.md 5.1. The last variable closes
first. A value closes before its own fields, those close in the order they are written, and the items of a list from first
to last. `Closing.lean` has a small program for every rule below.

- **How it is modelled.** Each value that has to close has its own number in memory. Only closing it gives the number
  back. Freeing a value that still has its number is an error when the program runs, and so is closing it a second
  time (`unclosed_not_freed`, `closing_twice_faults`). So the two results above cover closing too.
- **Where values close.** A value that nobody keeps gets a block of its own, so it closes at the end of its statement.
  `Auto` puts the closing into a program that is written without it: at the end of a block and of a function, before
  `return`, `break`, `continue`, `fail` and `try` leave, and when a variable, a field or an item gets a new value. The
  checker then looks at the result like at any other program. So nothing depends on `Auto` being right. If it forgot a
  value, the program would be refused.
- **Closing is a use of everything the value points at.** So that data has to be there still, and declared before the
  value. If `close` changes it, nothing else can use it before the value has closed.
- **What `close` does is in its signature,** like for any other function. In the compiler there are three kinds: it
  reads, it changes, or it can store a pointer (`Closing::Reads`, `Changes`, `Stores`). The proof needs no extra rule
  for them. If a struct has a `&mut [&str]` and a `&str`, closing may put the second in the first. So the data behind
  the `&str` has to live as long as the list.
- **`close` can't store a pointer to the value's own data.** That data is gone when `close` ends.
- **`x.close()` uses up `x`.** Then `x` doesn't close again, and what it pointed at is free. If that happens in only
  one branch, a flag says at run time if `x` still has to close (`given`).
- **A new value for a variable, a field or an item:** the old one closes first. So the new one can't point into the
  old one.
- **What a function returns** can't point at something that changes when its parameters close.

### `Mutex` and its guard

In the proof, `m.lock()` takes a `&Mutex[T]` and gives a `MutexGuard[T]`. Kraken has no guards. There, `m.update(f)` and
`m.with_lock(f)` lock the mutex, call `f` with a `&mut T`, and unlock it. That is one use of these rules: nothing that `f`
returns or keeps can point into the value.

- **The guard depends on the mutex.** It has the `&` that was used to lock it. While the guard is in use, the
  mutex can't be moved, replaced, freed or borrowed with `&mut`, and neither can the struct it is in.
- **Pointers into the value depend on the guard.** `&mut *g` and `&g[0]` end when the guard ends or is moved.
- **The end of the guard's life is a use of it.** That is when the mutex is unlocked. So a mutex that was moved
  while there was still a guard is an error at the end of the guard's scope, also if the guard isn't used again.
  The same goes for `return`, `break`, `continue`, `fail` and `try`.
- **A guard ends in its turn, newest variable first.** With `let mut o: MutexGuard[T]? = none`, then `let m = ..`,
  then `o = m.lock()`, the block frees `m` before `o`, so the guard would unlock a mutex that is gone. That is an
  error. The compiler has to check the end of every value that has a guard in it, also when it is overwritten, and
  only after the newer variables have been freed.
- **Other `&` to the mutex stay usable,** also while it is locked. Locking it twice waits forever. That is a bug,
  but not a memory error, so it is accepted.
- **Nothing can point into a mutex without a guard,** and a mutex can't be copied. A `&Mutex` can, and so can a struct
  with a `&Mutex` in it.
- **Pointers can be kept in a mutex.** After `m.lock().push(&s)`, `m` depends on `s`, also when it was locked
  through a `&` in another variable. What comes out of the mutex still depends on `s`.
- **A `&mut` in a mutex** is moved back at the end of the guard. So every pointer made from it has to end before
  that, also a `&` like `&**g`. This isn't like a `&mut` variable that ends, where such a pointer stays usable. The
  next one to lock the mutex gets the same `&mut`.
- **A `&Mutex` parameter needs `from`, like a `&mut` one.** `fn add(m: &Mutex[[&str]] from a, a: &str)` may store
  `a` in `m`. Without `from a`, the body is rejected, although `m` is only a `&`.
- **Two parameters can be the same mutex.** In `fn f(x: &Mutex[[&str]] from a, y: &Mutex[[&str]], a: &str) -> &str
  from y`, the result can be `a` if the caller passes one mutex as both `x` and `y`. The caller has to count what
  is stored in `x` before it looks at what `y` has.

### `spawn`, `Shared`, `Mutex` and `Channel` between tasks

- **`spawn f(x)` moves `x`,** like a call does. It can't be used after that, and nothing may still point into it.
- **No pointers.** A type can go to another task if there is no `&`, `&mut` or `MutexGuard[T]` anywhere in it: not in a
  struct, a list, a box, an enum or a `T?` either. The compiler can decide this from the type alone.
- **`Mutex[T]` can go to another task if `T` can.** `Mutex[&str]` is fine in one task, but can't be sent. Kraken is
  stricter: it refuses a `Mutex` or a `Channel` with pointers in it, also in one task.
- **`Shared[T]` needs a `T` that can go to another task.** `Shared(&s)` is an error, and so is a `Shared` of a
  `Mutex[&str]`.
- **What is in a `Shared[T]` can only be read.** It can't be changed, replaced or moved out, and `&mut c.a` is an error.
  A mutex in it can be locked, because that only needs a `&`.
- **`c.clone_handle()` gives another `Shared[T]`.** `.copy()` on it is an error, but `.copy()` on what is in it is fine.
- **A pointer into a `Shared[T]` depends on the variable it was made from.** With `let p = &c.name`, `spawn f(c)` ends
  `p`, and `spawn f(c.clone_handle())` doesn't. A guard for a mutex in `c` depends on `c` in the same way.

- **`Channel[T]` is a struct with two parts,** a `Sender[T]` and a `Receiver[T]`. Each part can move out alone, as with any
  struct. `T` has to be a type that can go to another task, and then both ends can go to another task too. `Channel[&str]` is
  an error. A `Sender[T]` can be sent itself, also into its own channel.
- **`s.send(v)` moves `v`,** also if it can't be sent. `s.try_send(v)` and `s.send_timeout(v, ms)` fail then, and the error has
  the value. In the small language, all three give a `T?` with what came back. So a value that closes itself can be sent: it
  is either in the channel, or its task has it again and has to close it.
- **`r.recv()` gives a `T?`,** and the value in it belongs to the task that got it.
- **A `&` to an end is enough** to send or to receive, to ask `r.has_ended()`, and to get another handle with
  `clone_handle()`. Nothing can point into a channel, so these don't end any pointer.
- **`s.close()` moves the end away.** It is the same as the end of its variable.

Why no two tasks can change the same data at the same time: each task has its own memory in the proof, and using
anything else is an error. Nothing that a task sends has a pointer in it, and what is in a `Shared[T]` never changes.
What is in a mutex is with one task at a time: the others wait until it is unlocked (`lock_waits`,
`locked_until_unlock`). What is in a channel isn't with any task.

What a channel does, for every program, also one that the checker rejects:

- What was taken out of it, then what is still in it, and then what was left when the last receiver went away, is what was
  put in, in the same order (`channels_keep_order`). So nothing gets lost in it or comes out twice. While there is a
  receiver, nothing is left over (`nothing_left`).
- It never has more values in it than it has room for (`channels_have_room`).
- `send` waits while it is full, and `recv` while it is empty (`send_waits`, `recv_waits`).
- When no task has a sender any more, the receivers still get what is in it (`recv_gives`), and then `none` from `recv` and
  `NoSender` from the other two, without waiting (`last_sender`, `recv_ends`). A sender that is in a mutex, or on its way
  in a channel, still counts.
- When no task has a receiver any more, nobody can put anything in. `send` doesn't wait, and the value comes back
  (`last_receiver`, `send_back`). It also comes back when the channel is full and the task doesn't want to wait, or its time
  is over (`full_back`, `late_back`).
- A task that has finished or crashed has no end of a channel any more (`over_has_nothing`). A side that is gone never
  comes back (`gone_stays`).
- `try_send` and `try_recv` never wait. `send_timeout` and `recv_timeout` may also stop waiting at any moment, because the
  proof has no clock.
- `sync.wait_all(ms)` waits while another task still runs (`waitAll_waits`), and goes on when all of them are over
  (`waitAll_ends`), or when its time is. Only the main program can wait like that. Another task that tries it stops at once
  (`waitAll_stops`).

Two tasks that wait for each other wait forever. That is a bug, but not a memory error, so it is accepted.

## What is not proven

- **The Rust compiler.** The proof is about the checker written here. `compare/` tests that the two agree.
- **How `from` becomes a signature.** In the proof, a signature lists the places that the arguments
  point at (its `ghosts`) and says which of them the result and the stored values may use. Turning
  Kraken's written signatures into that form isn't part of the proof. `compare.py` does it for tests.
- **How `fails` is written in the small language.** It has no `fails` of its own. A function that can fail
  returns an enum with two cases, the error and the value. `try` and `else err` are a `when` on it. `compare.py` does it
  this way. `Examples.lean` uses a pair of an `E?` and a `T?` instead. The compiler does it differently in C, and that
  isn't covered.
- **Where a locked value is.** In the proof, `lock` moves the value out of the mutex and into the guard, and the
  end of the guard moves it back. In a real program it stays where it is, and the guard points at it. The rules
  above cover both: a pointer into the value ends when the guard does, and the guard ends when the mutex is moved,
  changed or freed.
- **When a guard's life ends.** Unlocking isn't done like closing: each example writes the unlock out. The compiler has to
  put it at every place where a guard is freed.
- **Some details of closing:**
  - Where the compiler puts the call to `close` in the C code. `closefuzz.py` compares the order with the proof.
  - A value that closes itself can't be in a `Mutex` or a `Shared` in the proof, and a new task can't return one. Kraken
    allows all of these. It can be in a channel. `close` runs in the task that took it out, or that got it back. If nobody
    takes it out, it closes with the channel in Kraken, and the proof doesn't say anything about that.
  - Inside `close`, `self` has a type of its own, without the number. So a `close` that passes `&self` to a function that
    takes a `&` to the struct isn't covered.
  - A `close` that fails with an error that has to close something itself. Other errors are covered: `else err` gets them
    after an early `x.close()`, and they are freed when the value closes by itself.
  - When something gets a new value, the proof puts the new value there first, and then closes the old one. `close` can't
    see the difference, because the checker doesn't let it reach that place.
  - The order inside a map, and inside a type that contains itself. Kraken has no fixed order there either.
- **How values go from one task to another.** In the proof, a task that gets a value has a copy of it in its own
  memory, and the sender doesn't have it any more. In a real program the value stays where it is.
- **The count in a `Shared[T]`.** In a real program all `Shared[T]` of one value point at the same memory, and the last
  one frees it. In the proof each one has its own copy. That makes no difference to the program, because nobody can
  change it. But the proof doesn't show that the count is right.
- **When a mutex between tasks is freed.** What is in it isn't in any task's memory, so `tasks_never_leak` says nothing
  about it. A real program frees it with the last `Shared[T]` that leads to it. If a value in a mutex has a `Shared[T]`
  that leads back to the same mutex, that never happens.
- **Two kinds of mutex.** The small language has a `mutex` for one task, which can have pointers in it, and a `cell` that
  other tasks can reach. Kraken has one `Mutex[T]`, which is a `cell` if `T` has no pointers.
- **When a channel is freed.** The same as for a mutex: what nobody took out isn't in any task's memory. A real program frees
  it with the last receiver. In the proof, it is on the list of what was left over then.
- **How a program knows that one side is gone.** A real program counts the handles of each side. The proof looks at everything
  that each task still has, before each turn. So it doesn't show that the counts are right. `crashfuzz.py` and `fillfuzz.py`
  test that.
- **Why a value came back.** In Kraken, the error says whether the channel was full, the time was over, or no receiver was
  there. The proof only has the value.
- **A task that crashes.** In the proof, a task that stops early ends without closing or freeing anything, and the other
  tasks go on. In Kraken it closes what it had. `crashfuzz.py` tests that.
- **When a task gets its turn.** The proof covers every order, but it doesn't say that a task that could go on ever does.
- `select`.
- **How a map is stored.** The proof has no hash table. A map is a list of keys and values, and a lookup goes
  through that list and compares the keys. `Examples.lean` and `compare.py` write `m.get(k)`, `m[k] = v` and
  `m.remove(k)` this way. `Examples.lean` also has a loop over a map, which `compare.py` doesn't make yet. So the rules for
  pointers into a map and for keys that are pointers are covered, but the C code for the table isn't.
- **Which values count as moved out of a `&mut`.** Kraken decides this from the types in the signature. In Lean, a signature
  says directly where a result can point, and the body has to fit. `compare.py` works out such a signature from the types
  (`taken`), with its own version of Kraken's rule. It has no generic functions. For those, `../tests/fuzz/takefuzz2.py`
  runs what the compiler accepts with memory checks.
- **Function types that lead back to themselves,** such as a struct with a function in it that takes the same struct. The
  proof covers them, but `compare.py` doesn't make them, so they aren't tested against the compiler.
- **How the list methods work in C.** `Lists.lean` writes `insert`, `append`, `remove`, `truncate`, `clear` and `reverse` with
  small steps that move one item at a time. The C code moves many at once. `../tests/fuzz/listfuzz.py` checks what that code
  does. It compares the results with Python's lists, and uses memory checks. It also covers `map.next_key`, which isn't in the
  proof.
- **How a `&[T]` is stored.** The C code has an address and a length, and the proof has a list of pointers.
  `../tests/fuzz/slicefuzz.py` checks what the C code does. It compares the results with Python's lists, and uses memory checks.
- **Fixed arrays.** The proof has no arrays of its own. A fixed array is like a struct where all fields have the same type, but in
  Kraken all items count as one place. `compare.py` doesn't make any. `slicefuzz.py` does.
- The C code that the compiler writes.

## Build it

Install Lean with [elan](https://github.com/leanprover/elan). Then, in this folder:

    lake build

Lean's version is in `lean-toolchain`. No other packages are needed.

## Compare it with the real compiler

    cargo build
    cd proofs && lake build
    python3 compare/compare.py ../target/debug/kraken .lake/build/bin/compare /tmp/compare 1 500 -s

This makes 500 random programs, starting from seed 1. Each one is cut down until the real compiler
accepts it. The proven checker should accept it too.

- `accept` means they agree.
- `reject` means they differ. Either the compiler has a bug, or the proven checker is too strict.
  `-s` prints a short version of the program so you can tell which.
- `clean` means that the program ran to the end, and `stop` that it ended early, for example because an
  index was too large. `waits` is explained below. `timeout` is for a program with more steps than the test allows.
- `fault` or `leak` next to `accept` would mean that the proof is wrong. It should never happen.
- `fault` or `leak` next to `reject` means that the compiler accepts a program with a real memory error.
- `SLOW proof` means that the proven checker needs over 20 seconds of computing time for that program. It says nothing about
  the program, but the checker should be fixed.

The programs use lists, structs, enums, `T?`, recursive types, and both kinds of pointer, also inside each other. They loop
over lists, often keep the items, and use them after the loop. They also call `replace`, `insert`, `append`, `remove`,
`truncate`, `clear`, `reverse` and `extend`. They leave functions, loops and `else` blocks early, and nearly half of the functions can
fail. Every third program has no enums and no `T?`. Two of every five also have strings and maps, with `int`, `str` or `&str`
as keys. Most functions with a struct or an enum as a parameter become methods, and are called on a variable, a field, a list
item, a map value or a pointer. In most functions the parameters get an order, and each can store from the ones before it
(`from`). Add `-f` to give parameters and results a shorter, random `from` instead. Some entries only name a field, as in
`from p.a`. About a third of the functions with a parameter move values out of a `&mut`, and the caller then changes that
data while it uses the value. Code that can never run, such as what follows a `return`, isn't given to the proven checker.

Some programs have structs with two pointers into one value, and a function that stores one behind the other. After that,
the value points into itself, or a list points into it. These programs then change what the pointer leads to, and read it.
The struct is made from a `&mut`, from an item of a list or a map, or by another function. It is passed on as it is, behind a
`&mut`, or in a list, a map or a `T?`. One of its pointers can also go through a `&mut` field of the value.
In some of them, the struct has a `&` to a list with a `&mut` in it, and the function stores a `&` to what that `&mut` leads to.
Then the list has to stay as it is, also if a function made that `&` from a `&mut`. The compiler once forgot this. Such a value is never
an item of a list here: the proven checker refuses to give a function an item with a list of `&mut` in it, although that is safe.

In more than half of the programs, statements have other statements in them. A value, an argument, an index or a condition is a
`{ }`, an `if`, or the right side of `&&`, `||` or `else`. It changes data or pointers on the way, makes values that
close at the end of the statement, or leaves the function. Many of these programs also have one of the five cases of
`Order.lean`, in a random form. In a sixth case, a loop or a new struct uses a list behind `m`, and `m` gets another list in
the middle of it, often in one branch only. After that, the first list changes. The compiler once forgot there that the first
list was still in use.

Five more cases have new values without a name, which hold a pointer into a list. A `for` takes such a list or looks into it, a
`when` opens such an enum and may give back a pointer (each arm its own), a call gets a pointer to one and reads the inner pointer
out of it, and the condition of an `if` or a `while` does that too. The list changes in the middle of all this, or after it, and
then something may read the pointer.
Four of the five bugs in `Unnamed.lean` can come up here. The fifth, a condition that leaves its loop, can't: `compare.py`
doesn't write that, because the compiler refuses all such programs now.

About a third of the programs have tasks. They start some with `spawn`, and use channels, mutexes and `Shared` values, also in
structs, lists and other channels: move one end out of a channel, send, receive, close, lock, swap, take another handle, and
point at what is in a `Shared`.
Some of these programs try to do it with types that have pointers in them, which the compiler has to refuse. In the small
language, all tasks run, one step at a time, and the result is that of `main`. `waits` means that `main` waits for something
that never comes, for example because it sends to a full channel. What `try_send` or `send_timeout` couldn't send is often used
again, or the function returns in the `else`. Values that close themselves are sent too, and so is a sender of the same channel.

Many programs move fields out of structs: in one branch, in both, in a loop, or right before a `break` or a `return`. Then they
use the fields that are left, and often give the field or the whole struct a new value. `compare.py` works out which
fields may be gone, and writes the flags into the small program. If it gets a field wrong, the types don't fit, and the
proven checker refuses the program. With `-m`, the programs are shorter and mostly do this.

Most programs use parts of lists: `xs[a..b]` and `xs.slice(a, b)` of a list, or of another part. The
parts are kept in variables, structs, lists and `T?`, passed to functions, returned, copied and looped over. Many loops also keep
a field of an item, or an item of a list in it. In these programs, a `&[T]` that is a `&` to a whole list stays a `&` in the small
program, and one that can be a part is a list of pointers there. `../tests/fuzz/keepfuzz.py` has more loops that keep parts of
items, and runs them with memory checks.

Often two cases of an enum have the same code. Kraken writes them as one arm, such as `E1(x) | E2(_, x) { .. }`, and the small
language has two branches with the same statements. So the proof already covers such arms. The same goes for `p else { .. }`, where
`p` is a `&(T?)` or a `&mut (T?)`: in the small language, all of these look at the optional through the pointer. In `../tests/fuzz`,
`whenfuzz.py` and `optfuzz.py` test only these two, with more types, and run the programs with memory checks.

An arm of `when v` that takes nothing out, such as `E1(_)`, `E3` or `_`, leaves the value in `v`, and the arm can use `v` again. The same
goes for the block in `let x = v else { .. }`. In the small language, `when` always takes `v` apart. So `compare.py` looks at `v`
through a pointer first, and only the arms that take something out have a `when v` in them, with a `stop` in the branches for the other
cases. If the cases of an arm have no pointer in them, `v` holds none there, although its type has some: the compiler lets go of
everything that `v` borrowed. For that, the small program takes `v` apart and stores the same value in it again. An arm that
only copies a `&` out leaves the value in `v` too, and `v` still borrows what the `&` leads to.

A choice can have different kinds of pointers in its branches: in `let w: &[int] = c ? p : v`, `p` can be a `&mut [int]` and `v` a
`&[int]`. In the small language, the branch with the `&mut` ends with a new `&` to the same place, so the proof needs no rule for
this. A compiler older than `4c60734` refuses such a choice, and then `compare.py` leaves it out. Mostly, both branches point to
something from outside, because the compiler refuses a pointer to what is made in the branch. `compare.py` prints how many choices
are left in the programs: without any, it can't find a mistake there. `../tests/fuzz/choicefuzz.py` tests only choices, also with
`&` to fixed arrays and with a `?` in one branch, and runs the programs with memory checks.

With `-b`, every `&str` is a `&[u8]` instead, made with `text.bytes()`. The small language has one type for a text and a list of
numbers, so its rules for pointers into a text are the ones for a list. These programs put many such pointers in lists, structs and
`T?`, and then change the text. They need a compiler with `bytes` (`60fc153` or later). `../tests/fuzz/bytefuzz.py` writes the same
programs with `&str`, with `&[u8]`, and with a `&u8` to the first byte. The compiler has to find the same mistakes in all three.

In half of the programs, some calls go through a function value. It is in a variable, a field, behind a `&`, or in a list with
another function, or it comes from a parameter or a result. Its type often says more than the function does.

In every second program, some structs close themselves. Closing reads, changes or stores what the struct points at,
can fail, and happens at every kind of exit, on overwrites, and early with `x.close()`. Some of these structs are
generic, and some have other ones inside.

`../tests/fuzz/closefuzz.py` runs such programs. It uses the address sanitizer, counts what was never freed, and checks that
every value that was made closes exactly once. With `-l`, it also checks that they close in the order that the proof gives:

    python3 ../tests/fuzz/closefuzz.py ../target/debug/kraken /tmp/close 1 100 -l .lake/build/bin/compare

`run_all.py` in the same folder runs it too, and takes the last path as `--proof`.

With `-t`, `compare.py` only tests which functions fit in which function types:

    python3 compare/compare.py ../target/debug/kraken .lake/build/bin/compare /tmp/fits 1 100 -t

For each of the 100 seeds, it makes up to five functions and five types for each, and compares the compiler's answer with
`fits` in Lean. `compiler says yes, the proof says no` could be a bug in the compiler. Add `-v` to see the other differences
too. There the proof is less strict, for example because it knows that a `&mut` can't come from a `&`. About three in 1,000
pairs have a known cause: the type lets the function store more in a parameter than the function does. The proven checker then
assumes that all of it could be there from the start (see below). `run_all.py --proof` runs this test too.

The proven checker needs more in a function's signature than Kraken has. `compare.py` tries up to six signatures, and the
program counts as proven if the checker accepts any of them. The proof holds for each. They differ in three ways:

- Which field of a struct a stored pointer is in: exactly, or only roughly.
- What a parameter holds. The proven checker has one description of that, for the start and the end of the function. With
  `fn f(a: &mut Pair from b, b: &mut [Pair]) -> Pair { return a.copy() }`, it assumes that `a` could point into `b` from
  the start. The compiler knows that nothing was stored yet. So the second signature says that the result can point into
  `b`. The same goes for `from a.view`, when the function could store a pointer from another field of `a` in it.
- If a function that only reads can move a pointer from one part of a parameter to another. The types allow it, but the
  compiler sees that the function doesn't do it.

All functions of a program get the same kind of signature. A few safe programs are rejected because two of their functions need
different ones.

About ten in 1,000 programs are rejected although they are safe. In all of these the proven
checker is stricter than the compiler. The known causes:

- Two parameters can store from each other: `fn f(a: &mut A from b, b: &mut B from a)`,
  also through a third one. This is more common with function values, because a type can say it even if the function doesn't.
- A function goes into a type that lets it store more in a parameter than it does: `f(a: &mut [&[int]], b: &[int])` in a type with
  `a: &mut [&[int]] from b`. The proven checker assumes that all of it could be in `a` from the start.
- An argument can lead to one of several structs, and the function it is passed to may store in it. The
  proven checker assumes that the function could store parts of one struct in the other.
- A function stores something behind a pointer in a struct: `*p.a = x`, with `p: &mut W from q, x`. Because of
  `from q`, the proven checker assumes that `p.a` could already point at something of `q`'s, and `q` isn't
  allowed to get `x`. The same happens with `p.a.x = &mut *q.a.x`.
- One branch of an `if` stores `&w.b` in a list, and the other changes what `w.a` points at. After the `if`,
  the proven checker no longer lets you use the list, because it treats `w` as unusable.
- A value closes in only one branch of an `if`, and that branch then changes what the value pointed at. After the `if`,
  the proven checker doesn't know that these two belong together, so it doesn't let the value close at the end.
- One branch of an `if` moves a field out of a struct, and one of the two changes what the struct points at. `compare.py`
  writes the flag at the end of each branch. If the struct can't be used there any more, it tries again with the flag
  after the last use of the struct. In a few programs neither works, because a pointer into the field is still needed there, or
  because one branch needs the first way and another branch the second.
- A struct has a field that closes itself next to a field with a pointer that doesn't, and what the pointer leads to is
  gone or changed when the struct ends. The compiler sees that closing doesn't use that pointer. The proven checker only
  knows if a variable can be used as a whole. The random programs have this in one of 20 programs that close something.
- A function may store what it finds in a list or an enum of `&mut` pointers, and gets an empty one from a
  local variable. The compiler sees that there is nothing in it to store. The proven checker doesn't.
- A pointer leads to a struct in a list, a map, a `T?`, an enum or a box, and the struct has several pointers in it. The proven
  checker knows their types, but not which field each one is in. So it can't tell two pointers of the same type apart. If a
  function gets the pointer to the struct, as in `mix(&mut fs[0])`, it doesn't use the types either.
- `fs[0] = v`, or `m[k] = v` on a map that could already have the key, where `v` is a struct with several pointers in it. From
  then on, the proven checker only knows that they are somewhere in the list or the map. So it refuses a call that stores one
  of them behind another.
- A local struct has a `&mut` in it, as in `let g = G(list: &mut *p, n: 0)`. A function gets `&mut g`, and stores a pointer
  to an item of `p` behind another parameter. The proven checker assumes that the stored pointer still depends on `g`.

In the last 2,000 random programs, 17 were rejected. All 17 run without an error in the small language. 15 of them have one of
these causes. In one, two functions need different kinds of signature. The last one isn't clear yet, and neither are four
programs from earlier runs. In one of those four, one branch of a `when` stores one pointer of a struct behind the other one. In
the other three and in the new one, a method gets a list of structs with a `&` in them, it or a method that it calls can store a
pointer between that list and `self`, and it then reads another field of `self`.

In 1,270 random programs for a compiler with parts of lists (`8b2095b`), 10 were rejected. All of them have one of these causes, or
two functions that need different kinds of signature. None of them comes from parts of lists.

In 1,440 random programs for the compilers at `0c17bba`, `324ac9d` and `60fc153`, 1,000 of them with `-b`, 13 were rejected. All
13 run without an error in the small language. Eleven have one of these causes, or two functions that need different kinds of
signature. Two aren't clear yet. In both, a struct with two pointers closes itself. One has two pointers into another struct. The
other one puts its second pointer in the list behind the first one, with `replace`. None of the 13 comes from arms with `|`, from
`else` on a pointer or from bytes.

In 780 random programs for the compiler at `ada7a96`, about a third of them with tasks, 8 were rejected. All 8 run without an
error in the small language. One showed that `compare.py` didn't know that a result can point into a `Shared`, and is accepted
now. Four have one of these causes. Three aren't clear yet. One of those three is like the three above: a method can store a
pointer between a list and `self`. None of the seven comes from tasks, channels, mutexes or `Shared`.

The random programs leave out two more cases that the compiler allows and the proven checker doesn't:

- Calling a function with a parameter of type `&mut Chain`, where `Chain` has a `&mut Chain?` in it.
- Passing a `[&str: &mut [int]]` to a function. The small language has one type for `str` and `[int]`, and it doesn't
  keep the keys of a map apart from the values. So it assumes that a key could point at the same thing as a value.

To check that the test finds bugs, switch off one of the compiler's rules in a copy and run it again. Some programs should
then say `reject`. Seven rules for loops, `replace` and the list methods were tested this way, for example that the list
stays locked while its items are kept. Each mistake was found within 120 programs. Older compilers work too. Two of them let
a function store one pointer of a struct behind the other one. With the seeds 10000 to 10119, the test rejects 59 programs of
the compiler at `47acf9b` and 50 at `0762c9e`. 14 and nine of them have a `fault`. With the compiler at `e416ac8`, it rejects
one safe program, and none has a `fault`.

Seven rules about tasks were switched off in a copy of the compiler at `ada7a96`: no type is checked, only `spawn` or only
`with_lock` isn't, `Shared`, `Channel` or `Mutex` isn't, or only a `&` itself is found and not one inside a struct or a list.
For six of them, 40 programs that try such types were enough, and 8 to 26 of them were rejected. For `with_lock`, 6 of 60
programs with tasks were. The correct compiler had none in either.

When channels got two ends, 239 random programs with tasks were compared on a compiler at `d1f1485`. 236 were accepted, and
the other three have one of the causes above. With the rule for `Channel`, `Sender` and `Receiver` switched off, one of 30
programs was enough to find it.

Three rules for arms that leave the value in its variable were switched off in a copy of the compiler at `3b8abe0`: an arm that takes
something out counts as one that doesn't, the variable never holds a pointer afterwards, and only the first case of an arm such as
`E3 | E2(_, _)` counts for that. Of 120 programs, 7 found the first one, 35 the second and 5 the third. The correct compiler had none.
40 programs find each of them most of the time, but not always: the third one was missed once in three such runs.

The five rules for the order inside a statement were switched off in a copy of the compiler at `222d4f4`, one at a time. Each time,
100 programs were enough to find the mistake, with at least one `fault`.

Two rules for moved fields were tested the same way, with `-m`: that nothing may point into a field when it moves, and that a
field can't be used if one branch moved it. 60 programs were enough for each, with one `fault` for the first rule and 14 for the
second.

Five rules for parts of lists, and for loops that keep parts of items, were switched off in a copy of the compiler at `8b2095b`:

- What a loop keeps of its items locks the list.
- A part locks its list.
- A pointer that is copied out of a part locks the data that it points at.
- A part can't stay longer than its list.
- A part can't be made while the list is changed through a `&mut`.

80 programs were enough to find each of them. `slicefuzz.py` finds the last four too, and `keepfuzz.py` the first two.

Six parts of the rule that a `&[u8]` or a `&u8` can point into a text were switched off in a copy of the compiler at `324ac9d`.
`bytefuzz.py` finds each of them within 40 programs.

`compare.py` has a fixed table of structs. `structs.py` makes them at random, with up to three layers of `&mut`, list and struct
around the data, and takes the same arguments:

    python3 compare/structs.py ../target/debug/kraken .lake/build/bin/compare /tmp/structs 1 100

Each of these 100 tables has 30 programs. In each one a function stores a pointer to data that its parameter leads to, and the
program then changes this data and reads the pointer. The proven checker also refuses some programs in which the change or the reading
is missing. Nothing can go wrong there, so they are only counted.

## Files

| File | What it has |
| --- | --- |
| `Value.lean` | types, values, and paths into values |
| `Lang.lean` | the language, and what running one task does |
| `World.lean` | running many tasks, and what is in the mutexes and channels that they share |
| `Check.lean` | the checker |
| `Examples.lean` | programs that must be accepted or rejected |
| `TwoParts.lean` | the same for structs with two pointers into one value, where the compiler once had a bug |
| `Lists.lean` | `for` loops, `replace` and the list methods, written with small steps, with good and bad uses of each |
| `Slices.lean` | parts of lists, `xs[a..b]`: what is in them, and what they keep locked |
| `Channels.lean` | programs with channels, in one task and between tasks |
| `Invariant.lean` | what is always true while an accepted program runs, and why it is safe to know less |
| `Steps.lean` | the basic steps: take, store, free, make one pointer or many, `pop`, `take()`, `lock`, open an enum |
| `Frames.lean` | how facts about one function become facts about the whole program |
| `Eval.lean` | following a path like `w.r.a` through several pointers |
| `Fields.lean` | why a field of a struct can get a value of another type, which is how a field is moved out |
| `Expr.lean`, `Soundness.lean` | every expression and statement, calls, and the two results |
| `Auto.lean` | puts the closing of values into a program, and the results for such programs |
| `Closing.lean` | programs with values that close themselves, and the order in which they close |
| `MovedFields.lean` | programs that move fields out of structs, also in only one branch or in a loop |
| `Order.lean` | the order inside one statement: five bugs that the compiler had, as small steps |
| `Unnamed.lean` | the same for values without a name: five more bugs that the compiler had |
| `ElseBlocks.lean` | a block after `else` that goes on: what the value points at, and what the block moves |
| `MovedOut.lean` | where a pointer can lead, and programs with values that a function moves out of a `&mut` |
| `FnValues.lean` | what a function value can do, and programs that call functions through one |
| `Traits.lean` | calls through a trait, and which `impl` counts |
| `Tasks.lean` | the results for programs with many tasks |

## Add something new to the language

1. Add it to `Rhs` or `Stmt` in `Lang.lean`, and say what running it does.
2. Add its rule to `Check.lean`, with good and bad programs in `Examples.lean`.
3. Run `lake build`. Lean stops at each place in the proof that has to cover the new case. A result about all programs has to
   say `[Defs]`. Without it, the result would only be about the types in `Examples.lean`, and the build stops.
4. Add it to `Compare.lean` and `compare/compare.py`, so it is tested against the real compiler.
