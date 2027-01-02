# Compiler Errors

What each error means, an example that gives it, and how to fix it. To find one, press `/` and type a few words of its message.

The short names are the `code` of an error in [`kraken check --error-format=json`](tool-cli.md#errors-as-json). They never change, also if a message gets better words. To see all mistakes of a program with advice, run [`kraken lint`](tool-lint.md).

## Names

### unknown-variable

There is no variable with this name here. It can be misspelled, or its block has already ended.

```kraken body error
print(total)
```

```text
error: cannot find variable `total`
```

**Fix:** Check the spelling, or declare it with `let` in a block around this one.

### unknown-function

There is no function with this name.

```kraken body error
save(1)
```

```text
error: cannot find function `save`
```

**Fix:** Check the spelling, or [import](ref-modules.md#imports) it.

### unknown-type

There is no type with this name.

```kraken error
fn show(user: User) {}

fn main() {}
```

```text
error: cannot find type `User`
```

**Fix:** Check the spelling, or [import](ref-modules.md#imports) it. [`Self`](ref-traits.md#self) only works in a trait and an `impl`.

### no-such-member

The type has no field, method or constant with this name.

```kraken error
struct User { name: str }

fn main() {
    let user = User(name: "Ada")
    print(user.nmae)
}
```

```text
error: `User` has no field `nmae`
  = help: did you mean `name`?
```

**Fix:** The message shows a similar name if there is one.

### duplicate-declaration

Two things in a module have the same name.

```kraken error
fn save() {}
fn save() {}

fn main() { save() }
```

```text
error: there are two functions called `save`
```

**Fix:** Rename one.

### duplicate

The same name or value is there twice, where each can only be there once.

```kraken body error
let n = 1
when n {
    1 { print("one") }
    1 { print("again") }
    _ {}
}
```

```text
error: there are two arms for `1`
```

**Fix:** Remove one.

### type-parameter-name

A type parameter has the name of a type.

```kraken error
struct User { name: str }

fn show[User](x: &User) {}

fn main() {}
```

```text
error: type parameter `User` has the same name as a type
```

**Fix:** Use another name, such as `T`.

### type-parameter-twice

A method declares a type parameter that its type already has.

```kraken error
struct Box[T] {
    value: T

    fn swap[T](&self) {}
}

fn main() {}
```

```text
error: type parameter `T` is already declared on the enclosing type
```

**Fix:** Remove it, or use another name.

### method-named-copy

Every type already has a built-in `.copy()`.

```kraken error
struct User {
    name: str

    fn copy(&self) -> str { return self.name.copy() }
}

fn main() {}
```

```text
error: cannot define a method named `copy`
```

**Fix:** Use another name for the method.

### loop-names

The loop has more names than each round has values, or the same name twice.

```kraken body error
for i, c in "abc" { print(i, c) }
```

```text
error: a loop over text can't count, because it could be the number of the character or its place in bytes: count with a variable of your own
```

**Fix:** Use one name. Two are for a [map](ref-loops.md#for) and for the [number of an item](ref-loops.md#count-the-items) in a list.

## Types

### type-mismatch

A value has another type than the place where it goes.

```kraken body error
let age: int = "36"
```

```text
error: type mismatch: expected `int`, found `&str`
```

**Fix:** Change one of the two, or [convert](ref-conversions.md) the value.

### missing-copy

A `str` is needed, but the text is a `&str`, which only points at a text. Only [text in quotes](ref-text.md#where-a-str-is-needed) becomes a `str` by itself.

```kraken error
struct User { name: str }

fn main() {
    let line = "Ada admin"
    let user = User(name: line[0..3])
    print(user.name)
}
```

```text
error: type mismatch: expected `str`, found `&str`
  = note: a `str` has a text of its own, and a `&str` only points to one
  = help: copy the text:
              let user = User(name: line[0..3].copy())
```

**Fix:** Copy the text, as the message shows. `kraken lint --fix` does it in the whole program. If the function or the struct only reads the text, it can also take a `&str`.

### cannot-apply

The operator doesn't work for these types. Two number types never mix by themselves.

```kraken body error
let a: u8 = 1
let b: int = 2
print(a + b)
```

```text
error: cannot apply `+` to `u8` and `int`
  = help: numbers of different types never mix by themselves, so convert it with `as int`:
              print(a as int + b)
```

**Fix:** Convert one side with [`as`](ref-conversions.md).

### operand-type

The operator, or the function, needs a value of another kind. A `*` only works on a [pointer](ref-borrowing.md), `!` on a `bool`, `~` on an integer, and `-` on a number.

```kraken error
fn main() {
    let x = 5
    print(*x)
}
```

```text
error: cannot use `*` on `x`, because it isn't a pointer
  = help: `x` is the `int` itself, so leave out the `*`:
              print(x)
```

**Fix:** Leave the operator out, or give it a value that it works with.

### cannot-compare

These two values can't be compared.

```kraken error
struct Point { x: int }

fn main() { print(Point(x: 1) < Point(x: 2)) }
```

```text
error: cannot compare `Point` and `Point` with `<`
```

**Fix:** Compare a field, or give the type an [`equals`](ref-methods.md#equals).

### cannot-cast

`as` only converts numbers, characters and `bool`.

```kraken body error
print("5" as int)
```

```text
error: cannot cast `&str` to `int`
```

**Fix:** See [Conversions](ref-conversions.md#conversions-that-can-fail) for text.

### cannot-infer

The compiler can't see the type of an empty list, an empty map or `none`.

```kraken body error
let xs = []
print(xs.len())
```

```text
error: nothing says what this `[]` will hold
  = help: say it with a type, such as:
              let xs: [int] = []
```

**Fix:** Write the type.

### condition-type

A condition has to be a `bool`.

```kraken body error
let n = 1
if n { print("yes") }
```

```text
error: `if` condition must be `bool`, found `int`
```

**Fix:** Compare with something: `if n != 0`.

### branch-types

The two sides give different types.

```kraken body error
let n = 1
print(n > 0 ? "yes" : 0)
```

```text
error: branch types do not match: `&str` vs `int`
```

**Fix:** Make them the same.

### no-value

This gives nothing, but a value is needed.

```kraken error
fn log() { print("log") }

fn main() { let x = log() }
```

```text
error: `log` does not return a value
```

**Fix:** Call it on a line of its own.

### unused-value

A line is only a value, and [nothing uses it](ref-syntax.md#lines-that-do-nothing).

```kraken body error
let mut count = 0
count == 1
print(count)
```

```text
error: nothing uses this comparison
  = help: to give `count` a new value, write `=` instead of `==`
```

**Fix:** Do what the message says for this line. Often an operator such as `||` or `-` has to go to the end of the line before.

### range-value

A range only works in a `for` loop and as an index.

```kraken body error
let r = 0..3
```

```text
error: a range is not a value
  = help: use it in a `for` loop, or as an index like `xs[0..3]`
```

**Fix:** Write it there.

### not-a-value

This can only be called and not stored.

```kraken body error
let f = print
```

```text
error: `print` is built in, so it can only be called
```

**Fix:** Write a function around it, and use that one.

### cannot-format

Formatted text can't show an optional, because it can be `none`.

```kraken body error
let port: int? = none
print(f"port {port}")
```

```text
error: cannot format `int?` in formatted text
  = help: it can be `none`: write `{x else ...}`, or handle the `none` first
```

**Fix:** Say what to show for `none`: `{port else 80}`.

### map-key-type

Integers, `bool`, `char` and text can be [keys of a map](ref-maps.md#which-types-can-be-keys), and structs, enums, optionals and arrays made of these.

```kraken body error
let prices = [1.5: "low"]
```

```text
error: `float` cannot be used as a map key
  = note: decimal numbers can be a tiny bit apart, as `0.1 + 0.2` and `0.3` are, so a map couldn't find its keys again
  = help: use a whole number, such as hundredths, instead, with `(x * 100.0).round() as int` as the key
```

**Fix:** Do what the message says for this type. Here, count in cents: `[150: "low"]`. For a struct, the message names the field that is wrong. An [`impl Hashable`](ref-maps.md#say-what-counts) can say that only the other fields count.

### array-length

The length of a fixed array has to be known when the program is built.

```kraken body error
let n = 3
let xs = [0; n]
```

```text
error: the length of an array must be a constant, but `n` is a variable
  = help: use a list such as `[int]`, or make `n` a `const` outside the function
```

**Fix:** Use a number or a [constant](ref-variables.md#const), or a [list](ref-lists.md).

### constant-overflow

The result of a constant doesn't fit in its type.

```kraken error
const LIMIT: u8 = 200 + 100

fn main() { print(LIMIT) }
```

```text
error: integer overflow in a constant: `200 + 100` does not fit in `u8`
```

**Fix:** Use a larger type.

### changed-constant

A constant can't change.

```kraken error
const LIMIT = 5

fn main() { LIMIT = 6 }
```

```text
error: cannot assign to constant `LIMIT`
```

**Fix:** Use a `let mut` variable.

### type-size

A fixed array is too large for the stack.

```kraken body error
let big = [0u8; 10000000]
print(big.len())
```

```text
error: fixed array `[u8; 10000000]` is too large for the stack (10000000 bytes, limit is 2097152)
  = help: use a dynamic list `[u8]` instead
```

**Fix:** Use a [list](ref-lists.md).

### recursive-type

A struct contains itself directly, so it would have no end.

```kraken error
struct Node { next: Node }

fn main() {}
```

```text
error: recursive struct `Node` has infinite size
  = help: break the cycle with `Node?`, `[Node]`, or an `enum`
```

**Fix:** Use [`Node?` or `[Node]`](ref-structs.md#a-struct-in-itself).

### no-next

A `for` loop can only go over your own type if it has a method `next`.

```kraken error
struct Team { names: [str] }

fn main() {
    let team = Team(names: ["Ada"])
    for name in &team { print(name) }
}
```

```text
error: cannot iterate over `&Team`
```

**Fix:** Go over a field, as in `&team.names`, or write [`next`](ref-iterators.md).

### iterate-over-pointer

The loop gets a pointer to a pointer.

```kraken body error
let numbers = [1, 2]
let all = &numbers
for n in &all { print(n) }
```

```text
error: cannot iterate over `&&[int]`
```

**Fix:** Leave out one `&`.

## Calls

### argument-count

The call has too many or too few arguments.

```kraken error
fn add(a: int, b: int) -> int { return a + b }

fn main() { print(add(1)) }
```

```text
error: `add` takes 2 arguments, found 1
```

If the function has [default values](ref-functions.md#default-values), the message names the parameter that is missing:

```kraken error
fn connect(host: &str, port: int = 8080) { print(host, port) }

fn main() { connect() }
```

```text
error: `connect` needs `host`
```

**Fix:** Compare it with the signature. Only a parameter with a default value can be left out.

### default-value

This can't be a default value, or it can't stand here.

```kraken error
fn read(size: int, limit: int = size * 2) { print(size, limit) }

fn main() { read(1) }
```

```text
error: a default value can't use another parameter, here `size`
```

**Fix:** Use an optional, as in the help: `limit: int? = none`, and `let limit = limit else size * 2` in the function. For a field of a struct, leave the default value out, and calculate it in a function that makes the struct, such as `new`. See [Default values](ref-functions.md#default-values).

### missing-field

A struct needs a value for every field without a [default value](ref-structs.md#default-values).

```kraken error
struct User { name: str, age: int }

fn main() { print(User(name: "Ada")) }
```

```text
error: `User` needs `age`
```

**Fix:** Add it.

### variant-arguments

The variant needs values.

```kraken error
enum Shape { Circle(r: float) }

fn main() { print(Shape.Circle) }
```

```text
error: `Shape.Circle` takes 1 argument, found 0
```

**Fix:** Write them in parentheses.

### not-callable

This isn't a function.

```kraken body error
let n = 1
print(n())
```

```text
error: `n` has type `int` and cannot be called
```

**Fix:** Remove the parentheses.

### takes-self

This is a method, and it needs a value.

```kraken error
struct User {
    name: str

    fn greet(&self) { print(self.name) }
}

fn main() { User.greet() }
```

```text
error: `greet` takes `self`
  = help: call it on a value: `value.greet(...)`
```

**Fix:** Call it on a value: `user.greet()`.

### takes-no-self

This function belongs to the type and not to a value.

```kraken error
struct User {
    name: str

    fn new() -> User { return User(name: "Ada") }
}

fn main() {
    let user = User.new()
    print(user.new())
}
```

```text
error: `new` does not take `self`
  = help: call it as `User.new(...)`
```

**Fix:** Call it on the type: `User.new()`.

### self-by-value

The method takes the value, but here is only a pointer to it.

```kraken error
struct Job {
    id: int

    fn finish(self) { print(self.id) }
}

fn end(job: &Job) { job.finish() }

fn main() { end(&Job(id: 1)) }
```

```text
error: `.finish()` takes `self` by value, not a borrow
  = help: copy it first with `.copy()`
```

**Fix:** Call it on a value you own, or on a copy.

### missing-return

A path through the function has no `return`. That is also so if the last line is only the value, because a function never gives it back [by itself](ref-functions.md#return).

```kraken error
fn next(n: int) -> int { n + 1 }

fn main() { print(next(1)) }
```

```text
error: `next` can finish without returning a value
  = help: a function only gives back a value with `return`, so write it before the value:
              fn next(n: int) -> int { return n + 1 }
```

Or it returns only in some cases:

```kraken error
fn sign(n: int) -> int {
    if n > 0 { return 1 }
}

fn main() { print(sign(1)) }
```

```text
error: `sign` can finish without returning a value
  = help: add a `return` with a value of type `int` after the `if`
```

**Fix:** Write `return` before the value, or add a `return` at the end.

For a closure, see [closure-return](#closure-return).

### missing-return-value

The function needs a result, but the `return` has none.

```kraken error
fn one() -> int { return }

fn main() { print(one()) }
```

```text
error: missing return value: expected `int`
```

**Fix:** Return a value.

### assign-to-function

A function can't get a new value.

```kraken error
fn save() {}

fn main() { save = 1 }
```

```text
error: `save` is a function, so nothing can be assigned to it
```

**Fix:** Use a variable with a [function type](ref-function-types.md).

### return-in-void

The function has no result, but the `return` gives one.

```kraken error
fn save() { return 1 }

fn main() { save() }
```

```text
error: `save` returns nothing, so `return` cannot take a value
```

**Fix:** Add `-> int` to the signature, or remove the value.

### cannot-iterate

A `for` loop can't go over this value.

```kraken body error
for x in 5 { print(x) }
```

```text
error: cannot iterate over `int`
```

**Fix:** See [what a loop can go over](ref-loops.md#for).

### outside-loop

`break` and `continue` only work in a loop.

```kraken body error
break
```

```text
error: `break` can only be used inside a loop
```

**Fix:** Use `return` to leave a function.

## Enums and when

### missing-variants

The `when` doesn't handle every variant.

```kraken error
enum Light { Red, Green }

fn main() {
    when Light.Red {
        Red { print("stop") }
    }
}
```

```text
error: `when` does not cover every variant of `Light`
  = help: add an arm for `Green`, or add a `_` arm to match the rest
```

**Fix:** Add an arm for each missing one, or a `_`.

### missing-cases

The `when` doesn't handle every value.

```kraken body error
when 5 {
    1 { print("one") }
}
```

```text
error: `when` on `int` is not exhaustive
  = help: add a `_` arm to match the rest
```

**Fix:** Add a `_` arm for all others.

### pattern-type

The pattern doesn't fit the value.

```kraken body error
when 5 {
    Red { print("red") }
    _ {}
}
```

```text
error: cannot find constant `Red`
  = help: write `_` for all other values
```

**Fix:** Use a value or a [constant](ref-when.md#constants) of the same type, or a variant of the enum. For all other values, write `_`. A name never makes a new variable there.

### letter-range

A range between two letters without its end. `'a'..'z'` would leave out the `z`, and nobody means that.

```kraken body error
for c in 'a'..'z' { print(c) }
```

```text
error: `..` leaves out the end, so `'z'` isn't in `'a'..'z'`
  = help: write `'a'..='z'`
```

**Fix:** Write `..=`, which has the end in it.

### pattern-names

In an arm with `|`, every side has to name the same values.

```kraken error
enum Event { Open(id: int), Close(id: int) }

fn main() {
    when Event.Open(1) {
        Open(a) | Close(b) { print("x") }
    }
}
```

```text
error: `a` is missing from this side of the `|`
  = help: use the same names on every side, or `_` for a value that you don't need
```

**Fix:** Use the same names, or `_`.

### field-count

The pattern has too many or too few names for the variant.

```kraken error
enum Shape { Rect(w: int, h: int) }

fn main() {
    when Shape.Rect(1, 2) {
        Rect(w) { print(w) }
    }
}
```

```text
error: `Shape.Rect` has 2 fields, found 1
error: cannot find variable `w`
```

**Fix:** Use `_` for a value that you don't need.

## Optionals and errors

### optional-value

An [optional](ref-optionals.md) is used as if it always had a value.

```kraken error
struct User { name: str }

fn main() {
    let user: User? = none
    print(user.name)
}
```

```text
error: cannot access `.name` on optional value `user`
  = help: say what happens if it is `none`, such as `let user = ... else { return }`
```

**Fix:** Get the value with `else` or `if let` first.

### always-none

This is `none` in every case.

```kraken body error
let x = none else 5
```

```text
error: this is always `none`
  = help: use only the part after `else`
```

**Fix:** Remove the check, or give it a value that can be there.

### wrong-else

`else` is used on a value that is always there, its block hides an error, or its block goes on without a value.

```kraken body error
let n = 5 else 0
print(n)
```

```text
error: `else` requires an optional (`T?`) or `fails` expression, found `int`
```

A block that goes on has to say that there was an error:

```kraken error
fn save() fails str { fail "disk full" }

fn main() {
    save() else { print("not saved") }
}
```

```text
error: this block goes on, but doesn't say that there was an error
  = help: write `else err { ... }` to use the error, or `else _ { ... }` if it doesn't matter
```

It's the same after [`if let`](ref-if.md#if-let-with-a-call-that-can-fail):

```kraken error
fn load(n: int) -> int fails str { return n }

fn main() {
    if let size = load(1) { print(size) } else { print("none") }
}
```

```text
error: this block goes on, but doesn't say that there was an error
  = help: write `else err { ... }` to use the error, or `else _ { ... }` if it doesn't matter:
              if let size = load(1) { print(size) } else _ { print("none") }
```

**Fix:** Remove the `else`, or name the error with `else err { ... }` or `else _ { ... }`. If a value is needed, write it in the last line of the block, or leave with `return`, `fail`, `break` or `continue`.

### ambiguous-else

The call can give an error and `none`, and one `else` can't say which one is meant.

```kraken error
fn load() -> int? fails str { return none }

fn main() { print(load() else 0) }
```

```text
error: ambiguous `else` on `int? fails str`
  = help: handle the error first with `else err { ... }`
```

**Fix:** Handle the error first, then the [optional](ref-optionals.md#an-optional-and-an-error).

### unhandled-error

The call can fail, and nothing handles the error.

```kraken error
fn save() fails str { fail "disk full" }

fn main() { save() }
```

```text
error: unhandled error from `save`
  = help: say what happens if it fails:
              fn main() { save() else err { print(err) } }
```

An [`if let`](ref-if.md#if-let-with-a-call-that-can-fail) needs an `else` for the error:

```kraken error
fn load(n: int) -> int fails str { return n }

fn main() {
    if let size = load(1) { print(size) }
}
```

```text
error: unhandled error from `load`
  = help: say what happens if it fails:
              if let size = load(1) { print(size) } else err { print(err) }
```

With a second condition, the call can't fail there, so give it another value for that case:

```kraken error
fn file_size(name: &str) -> int fails str { return name.len() as int }

fn main() {
    if let size = file_size("a.txt"); size > 1000 { print(size) }
}
```

```text
error: unhandled error from `file_size`
  = help: say what happens if it fails:
              if let size = file_size("a.txt") else 0; size > 1000 { print(size) }
```

If that value would make the condition true, ask for the condition inside:

```kraken error
fn file_size(name: &str) -> int fails str { return name.len() as int }

fn main() {
    if let size = file_size("a.txt"); size < 1000 { print(size) }
}
```

```text
error: unhandled error from `file_size`
  = help: ask for the condition inside, because there is no `size` if the call fails:
              if let size = file_size("a.txt") {
                  if size < 1000 { print(size) }
              } else err { print(err) }
```

If a call can fail and can also give `none`, one `if let` isn't enough:

```kraken error
fn find(id: int) -> int? fails str { return id }

fn main() {
    if let x = find(3) { print(x) }
}
```

```text
error: this can give `none` and can also fail, so one `if let` isn't enough
  = help: handle the error first, then ask for the value:
              let found = find(3) else err { print(err); return }
              if let x = found { print(x) }
```

**Fix:** Use [`try`](ref-errors.md#try) or [`else`](ref-errors.md#else).

### lost-task-error

A [task](concurrency.md) whose function can fail is started, and nothing waits for it.

```kraken error
import "std/sync"

fn save() fails str { fail "disk full" }

fn main() {
    sync.spawn(save)
}
```

```text
error: nobody would see the error of this task
  = help: keep the task and write `try task.wait()`, or handle the error inside of the task
```

**Fix:** Keep the task and [wait for it](std-sync.md#wait-for-a-result), or handle the error in the function itself.

### wrong-fail

`fail` stands in a function that has no `fails`.

```kraken error
fn save() { fail str("no") }

fn main() {}
```

```text
error: cannot use `fail` in `save` because it does not declare `fails`
  = help: add `fails str` to `save`
```

**Fix:** Add `fails str` after the result.

### optional-has-no-error

For an optional there is no error to name.

```kraken body error
let n = "x".parse_int() else err { return }
print(n)
```

```text
error: optional `else` cannot bind an error variable
  = help: use `else { ... }` without a name
```

**Fix:** Write `else { ... }` without a name.

### no-error-here

There is a name after the `else` of an `if`, but nothing can fail there.

```kraken body error
let x = 3
if x > 5 { print(x) } else err { print("no") }
```

```text
error: a condition can't fail, so this `else` gets no error
  = help: leave out the `err`:
              if x > 5 { print(x) } else { print("no") }
```

An [optional](ref-optionals.md) can be `none`, but that is no error either:

```kraken error
fn find(id: int) -> int? { return id }

fn main() {
    if let x = find(3) { print(x) } else err { print("no") }
}
```

```text
error: this can give `none`, but it can't fail, so this `else` gets no error
  = help: leave out the `err`:
              if let x = find(3) { print(x) } else { print("no") }
```

**Fix:** Write `else { ... }` without a name.

### wrong-try

`try` is used on something that can't fail, or the error can't become the one of this function.

```kraken error
fn read() -> int fails str { return 1 }
fn load() -> int fails int { return try read() }

fn main() {}
```

```text
error: `try` error type `str` does not match `load`'s `fails int`
  = help: handle the error here with `else err { ... }`
```

**Fix:** An error becomes a `str` if its type has an `impl Debug`, and an own type with an `impl From`. See [To another type of error](ref-errors.md#to-another-type-of-error).

### main-error-type

`main` can only fail with a `str`.

```kraken error
fn main() fails int { fail 1 }
```

```text
error: `main` can only fail with `str`, found `int`
  = help: write `fails str`, and turn other errors into text
```

**Fix:** Change it to `fn main() fails str`.

## Changing values

### not-mutable

The variable was declared without `mut`.

```kraken body error
let n = 1
n = 2
```

```text
error: cannot change `n`, because it was made without `mut`
  = help: write `let mut`:
              let mut n = 1
```

**Fix:** Write `let mut`.

### read-only-borrow

The value is behind a `&`, or in a variable without `mut`.

```kraken error
fn add(xs: &[int]) { xs.push(1) }

fn main() { add(&[1]) }
```

```text
error: cannot change what `xs` points at with `.push()`, because `xs` is a `&`
  = help: take `xs: &mut [int]`, and pass it with `&mut`
```

**Fix:** Take a `&mut`, or write `let mut`.

### read-only-text

A `&str` can't change.

```kraken body error
let mut name = "Ada"
name.push('!')
```

```text
error: cannot call `.push()` on `&str`
  = help: make an owned `str` first with `str(...)`
```

**Fix:** Make a [`str`](ref-text.md#str-and-str) with `str(text)`.

### read-only-part

A [part of a list](ref-list-parts.md) can only be read.

```kraken body error
let mut xs = [1, 2, 3]
let part = &mut xs[0..2]
```

```text
error: this part is a `&[int]`, so it can only be read
  = help: change the items through the list itself
```

**Fix:** Change the list itself: `xs[i] = value`.

### borrowed-temporary

A pointer leads to a new value that is gone after its statement.

```kraken error
fn names() -> [str] { return ["Ada"] }

fn main() {
    let first = names().get(0) else { return }
    print(first)
}
```

```text
error: this value is gone after this statement, but `first` still needs it
  = help: keep the value in a variable first:
          let list = names()
          let first = list.get(0) else { .. }
```

**Fix:** Keep the value in a variable first, or [copy](ref-ownership.md#values-without-a-name) the part you need.

### take-from-fixed

`.take()` changes the optional, so the variable has to be `mut`.

```kraken body error
let name: str? = "Ada"
print(name.take())
```

```text
error: cannot change `name` with `.take()`, because `name` was made without `mut`
  = help: write `let mut`:
              let mut name: str? = "Ada"
```

**Fix:** Write `let mut`.

### text-index

`text[i]` doesn't exist, because a character can have several bytes.

```kraken body error
let name = "Ada"
print(name[0])
```

```text
error: cannot index `&str` with `int`
  = help: slice strings with a range like `0..5`, or use `.byte(i)` for a byte
```

**Fix:** Use [`byte`](ref-text.md#byte), a [range](ref-text.md#parts-of-a-text) or a loop.

### cannot-index

Only lists, arrays and maps have an index.

```kraken body error
let n = 5
print(n[0])
```

```text
error: cannot index value of type `int`
```

**Fix:** Use a field or a method.

### extra-ref

A range already gives a pointer.

```kraken body error
let xs = [1, 2, 3]
let part: &[int] = &xs[0..2]
```

```text
error: this part is already a `&[int]`
  = help: leave out the `&`
```

**Fix:** Remove the `&`.

### changed-temporary

The value has no variable, so nobody could see the change.

```kraken error
fn numbers() -> [int] { return [1, 2] }

fn main() { numbers()[0] = 5 }
```

```text
error: cannot assign to a temporary value
  = help: write `let mut list = numbers()` first, and then assign to `list[0]`
```

**Fix:** Store it in a `let mut` first.

### loop-item-change

A loop over a `&mut` map can change the values, and not the keys. The characters of a text can't be changed in a loop either.

```kraken body error
let mut ages = [1: 30]
for key in &mut ages { print(key) }
```

```text
error: the keys of a map cannot be changed: write `for key, value in` to change the values, or loop over a `&`
```

**Fix:** Write `for key, value in &mut ages`, or go over a `&`.

## Moves

### use-after-move

The value moved somewhere else, so this name has nothing any more.

```kraken error
fn save(name: str) {}

fn main() {
    let name = str("Ada")
    save(name)
    print(name)
}
```

```text
error: `name` was already moved
  = note: each `str` has one owner at a time, and since then that isn't `name` any more
  = help: write `&name` there if it only has to be read, or give a copy away:
              save(name.copy())
```

**Fix:** Pass `&name`, or a copy. See [Ownership](ref-ownership.md#moves).

### use-after-conditional-move

The value moves in one branch or in an earlier round of the loop.

```kraken error
fn save(name: str) {}

fn main() {
    let name = str("Ada")
    if name.len() > 2 { save(name) }
    print(name)
}
```

```text
error: `name` may have already been moved
  = note: each `str` has one owner at a time, and since then that isn't `name` any more
  = help: write `&name` there if it only has to be read, or give a copy away:
              if name.len() > 2 { save(name.copy()) }
```

**Fix:** Pass `&name` or a copy, or give the variable a new value.

### use-partially-moved

One field moved out, so the whole struct can't be used.

```kraken error
struct User { name: str, city: str }

fn main() {
    let user = User(name: "Ada", city: "London")
    let name = user.name
    print(name, user)
}
```

```text
error: cannot use `user` because `user.name` was moved out of it
  = help: borrow `user.name` with `&`, or copy it with `.copy()` instead
```

**Fix:** Give the field a new value first, or use the other fields.

### assign-in-moved

The struct has moved, so its fields can't get new values.

```kraken error
struct User { name: str }
struct App { user: User }

fn main() {
    let mut app = App(user: User(name: "Ada"))
    let user = app.user
    app.user.name = "Grace"
    print(user)
}
```

```text
error: cannot assign to `app.user.name` because `app.user` was moved
  = help: assign a new value to `app.user` first
```

**Fix:** Give the whole variable a new value.

### move-out-of-container

A value can't leave a list or map like this, because a hole would be left.

```kraken body error
let names = [str("Ada")]
let first = names[0]
```

```text
error: cannot move `str` out of a container
  = help: borrow it with `&`, copy it with `.copy()`, or use `.pop()`, `.remove(...)`, or `replace(...)`
```

**Fix:** Borrow it with `&`, copy it, or use [`pop`](ref-lists.md#pop), [`remove`](ref-lists.md#remove) or [`replace`](ref-built-in-functions.md#replace).

### move-through-pointer

A value can't be moved out of what a pointer leads to.

```kraken error
struct User { name: str }

fn name_of(user: &User) -> str { return user.name }

fn main() {}
```

```text
error: cannot move `str` through a pointer
  = help: borrow it through the pointer, or copy it with `.copy()`
```

**Fix:** Copy it, or use [`replace`](ref-built-in-functions.md#replace) or [`take`](ref-optionals.md#take).

### move-out-of-closing

A struct that [closes itself](ref-closing.md) keeps all of its fields.

```kraken error
struct File {
    path: str

    auto fn close(self) { print("close") }
}

fn main() {
    let file = File(path: "a")
    let path = file.path
}
```

```text
error: cannot move a field out of `File` because it has `auto fn close(self)`
  = help: borrow it with `&`, copy it with `.copy()`, or use `replace(...)`
```

**Fix:** Use `replace`, or an optional field with `take`.

### move-while-closing

`close` can use its value but not give it away.

```kraken error
struct File {
    path: str

    auto fn close(self) { keep(self) }
}

fn keep(file: File) {}

fn main() {}
```

```text
error: cannot move `self` inside `auto fn close(self)`
```

**Fix:** Pass `&self`, or a field.

### cannot-copy

A `&mut` and a type that closes itself can't be copied.

```kraken error
struct File {
    path: str

    auto fn close(self) { print("close") }
}

fn main() {
    let file = File(path: "a")
    let second = file.copy()
}
```

```text
error: cannot copy `File`
```

**Fix:** Move the value, or pass a pointer.

## Borrows

### borrow-conflict

The value changes while a pointer to it is still in use, or it is borrowed twice at once.

```kraken body error
let mut xs = [1, 2, 3]
let first = &xs[0]
xs.push(4)
print(first)
```

```text
error: cannot push into `xs` while it is borrowed
  = help: finish using `first` before calling `xs.push`, or copy the element with `let first = xs[0]`
```

**Fix:** Use the pointer before the change, or keep a copy. See [Solve a borrow error](ref-borrowing.md#solve-a-borrow-error).

### receiver-borrow

An argument points into the value that the method changes.

```kraken body error
let mut name = str("Ada")
name.push_str(&name)
```

```text
error: cannot borrow `name` while `.push_str()` mutably borrows it
```

**Fix:** Take a copy for the argument.

### return-local-borrow

The function returns a pointer to its own variable, which is gone afterwards.

```kraken error
fn name() -> &str {
    let name = str("Ada")
    return &name
}

fn main() { print(name()) }
```

```text
error: cannot return a borrow of local variable `name`
  = help: give back the `str` itself, and not a pointer to it:
              fn name() -> str {
                  let name = str("Ada")
                  return name
```

**Fix:** Return the value itself.

### return-formatted

[Formatted text](ref-formatted-text.md) is new text, and as a `&str` nobody would own it.

```kraken error
fn hello(name: &str) -> &str { return f"hello {name}" }

fn main() { print(hello("Ada")) }
```

```text
error: cannot return formatted text as `&str`
  = help: change the return type to `-> str`
```

**Fix:** Return a `str`.

### text-in-view

Formatted text can't be kept as a `&str`.

```kraken body error
let line: &str = f"{1 + 1}"
```

```text
error: cannot bind formatted text to `&str`
  = help: remove the `&str` annotation so `let` owns the `str`
```

**Fix:** Remove the `&str`.

### fail-borrows-local

The error points to a variable of the function.

```kraken error
fn load() fails &str {
    let text = str("no file")
    fail &text
}

fn main() {}
```

```text
error: cannot `fail` with a borrow of local variable `text`
```

**Fix:** Fail with a `str`.

### block-borrows-local

The block gives a pointer to its own variable.

```kraken body error
let name = if true {
    let text = str("Ada")
    text.trim()
} else { "" }
print(name)
```

```text
error: block result borrows data that is dropped at the end of this block
error: cannot borrow a temporary value
  = help: bind the value to a variable with `let` first
```

**Fix:** Declare the variable before the block.

### short-lived-store

A pointer is stored where it lives longer than its value.

```kraken body error
let mut longest = ""
if true {
    let name = str("Ada")
    longest = &name
}
print(longest)
```

```text
error: cannot assign a shorter-lived borrow into `longest`
  = help: store owned data in `longest` instead of borrows
```

**Fix:** Store a copy, or declare the value earlier.

### self-borrow

A value can't hold a pointer to itself, because it could move.

```kraken error
struct Text { all: str, first: &str }

fn main() {
    let mut text = Text(all: "one two", first: "")
    text.first = text.all[0..3]
}
```

```text
error: cannot store a borrow of `text` into `text` itself
```

**Fix:** Store a position, or keep the two parts in separate variables.

### try-borrows-local

The error of the call points to a variable of this function.

```kraken error
fn check(text: &str) fails &str { fail text }

fn load() fails &str {
    let text = str("abc")
    try check(&text)
}

fn main() {}
```

```text
error: cannot propagate error with `try` because it may borrow a local variable
  = help: handle the error here with `else err { ... }` instead
```

**Fix:** Handle it here with `else err { ... }`.

### closing-order

A value that closes itself still points to something that is gone by then.

```kraken error
struct Log {
    line: &str

    auto fn close(self) { print(self.line) }
}

fn main() {
    let mut log: Log? = none
    let text = str("hello")
    log = Log(line: &text)
}
```

```text
error: `log` closes after `text` is already dropped
  = help: declare `text` before `log`
```

**Fix:** Declare what it points at before it.

### new-pointer

One statement makes a borrow of a value, and then replaces that value.

```kraken body error
let zero = 0
let mut numbers = [1, 2, 3]
let mut first = &zero
numbers = if zero == 0 { first = &numbers[0]; [4] } else { [5] }
print(*first)
```

```text
error: cannot modify `numbers` while `first` keeps a borrow of it from the same statement
```

**Fix:** Split it into two statements.

### pinned-pointer

One statement uses what a pointer points to, and also makes it point somewhere else.

```kraken error
struct Slot { value: &int }

fn main() {
    let a = 1
    let b = 2
    let mut one = Slot(value: &a)
    let mut two = Slot(value: &a)
    let mut slot = &mut one
    slot.value = if a == 1 { slot = &mut two; &b } else { &a }
    print(*one.value, *two.value)
}
```

```text
error: cannot modify `slot` while this statement still uses what it points to
```

**Fix:** Work out the new value first, and store it in a variable.

### loop-too-complex

A loop passes borrows on through so many variables that the compiler stops checking.

```text
error: this loop passes borrows through too many variables to check
```

**Fix:** Move a part of the loop into a function, or store copies.

## From

### missing-result-from

The result can point into a parameter that the signature doesn't name.

```kraken error
fn longer(a: &str, b: &str) -> &str from a {
    return a.len() > b.len() ? a : b
}

fn main() {}
```

```text
error: `longer` can return a borrow from `b`
  = help: update the signature to `-> &str from a, b`
```

**Fix:** Add it to the [`from`](ref-from.md).

### missing-param-from

The function stores a pointer in one of its parameters, and the signature doesn't say so.

```kraken error
fn add(out: &mut [&str], text: &str) { out.push(text) }

fn main() {}
```

```text
error: `add` stores a borrow from `text` in `out`
  = help: update the parameter to `out: &mut [&str] from text`
```

**Fix:** Add the [`from`](ref-from.md#store-a-pointer) of the message.

### from-unknown-parameter

There is no parameter with this name.

```kraken error
fn first(text: &str) -> &str from txt { return text }

fn main() {}
```

```text
error: `first` has no parameter `txt`
  = help: did you mean `text`?
```

**Fix:** Check the spelling.

### from-twice

The same source is there twice.

```kraken error
fn first(a: &str, b: &str) -> &str from a, a { return a }

fn main() {}
```

```text
error: `a` is listed twice in `from`
```

**Fix:** Remove one.

### from-cannot-hold

The type can't have such a pointer in it.

```kraken error
fn size(text: &str) -> int from text { return 1 }

fn main() {}
```

```text
error: a returned `int` cannot hold a borrow from `text`
```

**Fix:** Remove the `from`.

### from-not-mutable

Only a `&mut` parameter can store something.

```kraken error
fn show(xs: &[&str] from text, text: &str) {}

fn main() {}
```

```text
error: `xs` is not `&mut`, so it cannot use `from`
  = help: remove this `from`
```

**Fix:** Remove the `from`, or make it a `&mut`.

### from-own-borrow

A parameter always keeps its own pointers.

```kraken error
fn add(xs: &mut [&str] from xs) {}

fn main() {}
```

```text
error: `xs` already keeps its own borrows
  = help: remove `xs` from this `from`
```

**Fix:** Remove it from its own `from`.

### from-through-pointer

`from` names a field that is behind a second pointer. The caller can't see what is there.

```kraken error
struct Doc { title: str }
struct View { doc: &Doc }

fn title(view: &View) -> &str from view.doc.title { return &view.doc.title }

fn main() {}
```

```text
error: `from` cannot look through pointer `view.doc`
  = help: write `from view.doc`
```

**Fix:** Name the pointer itself, here `view.doc`.

### points-into-moved

A function takes something out of a `&mut`, but the result still points into it.

```kraken error
struct Pair { view: &str, owned: str }

fn make(items: &mut [Pair]) -> Pair {
    return Pair(view: &items[0].owned, owned: "z")
}

fn main() {}
```

```text
error: `make` returns a borrow of `items` instead of moving out of `items`
  = help: copy that data instead, or take `items` as a `&` borrow
```

**Fix:** Copy that data, or take a `&`.

## Methods with a special meaning

### equals-signature

`equals` has to have one exact [signature](ref-methods.md#equals).

```kraken error
struct Point {
    x: int

    fn equals(&self, x: int) -> bool { return self.x == x }
}

fn main() { print(Point(x: 1) == Point(x: 1)) }
```

```text
error: `equals` has the wrong signature for `==`
  = help: write `fn equals(&self, other: &Point) -> bool`
```

**Fix:** Write `fn equals(&self, other: &Type) -> bool`.

### endless-equals

`equals` compares the two whole values, which calls it again.

```kraken error
struct Point {
    x: int

    fn equals(&self, other: &Point) -> bool { return self == other }
}

fn main() { print(Point(x: 1) == Point(x: 1)) }
```

```text
error: `equals` calls itself directly, which would loop forever
  = help: compare the fields instead. To ask whether both are the same value in memory, write `same_place(self, other)`
```

**Fix:** Compare the fields: `return self.x == other.x`.

### next-signature

`next` has to be `fn next(&mut self) -> T?` for a [`for` loop](ref-iterators.md).

```kraken error
struct Walk {
    n: int

    fn next(&mut self) -> int { return self.n }
}

fn main() { for x in Walk(n: 1) { print(x) } }
```

```text
error: cannot iterate over `Walk` because its `next` has the wrong signature
  = help: change `next` to `fn next(&mut self) -> T?`
```

**Fix:** Change the signature.

### next-needs-mut

The loop changes the iterator, but here is only a `&`.

```kraken error
struct Walk {
    n: int

    fn next(&mut self) -> int? { return none }
}

fn main() {
    let walk = Walk(n: 1)
    for x in &walk { print(x) }
}
```

```text
error: cannot iterate over read-only `&Walk`
  = help: borrow it mutably with `&mut` because `next` modifies the iterator
```

**Fix:** Write `for x in walk` or `for x in &mut walk`.

### auto-close-signature

`auto fn close` only takes `self`.

```kraken error
struct File {
    id: int

    auto fn close(self, now: bool) {}
}

fn main() {}
```

```text
error: `auto fn close(self)` cannot take other parameters or return a value
```

**Fix:** Remove the other parameters and the result.

### caller-holds-closed

A parameter closes when the function ends, but the caller gets a pointer that goes through it.

```kraken error
struct Batch {
    items: &mut [int]

    auto fn close(self) { *self.items = [] }
}

fn first(batch: Batch, out: &mut [&int] from batch) { out.push(&batch.items[0]) }

fn main() {}
```

```text
error: caller can still use this pointer after `batch` closes
```

**Fix:** Take the parameter as a `&mut`, so that it closes later.

### closes-own-data

A value has a pointer to its own data. Its `close` could change that data and then use the pointer.

```kraken error
struct Slot { list: &mut [int] }

struct Batch {
    slot: &mut Slot
    items: [int]

    auto fn close(self) { self.slot.list.push(self.items[0]) }
}

fn main() {
    let mut other: [int] = []
    let mut slot = Slot(list: &mut other)
    let mut batch = Batch(slot: &mut slot, items: [7])
    batch.slot.list = &mut batch.items
}
```

```text
error: `batch` still holds a pointer to its own data when it closes
  = help: point to data outside `batch` instead
```

**Fix:** Let the pointer lead to another value.

## Traits

### unknown-trait

There is no [trait](ref-traits.md) with this name.

```kraken error
trait Shape { fn area(&self) -> float }

struct Circle { r: float }

impl Shapes for Circle {
    fn area(&self) -> float { return 3.0 * self.r * self.r }
}

fn main() {}
```

```text
error: cannot find trait `Shapes`
  = help: did you mean `Shape`?
```

**Fix:** Correct the name, or [import](ref-modules.md#imports) the trait. The trait goes before `for`, and the type after it.

### impl-type

This type can't have an `impl`.

```kraken error
trait Total { fn total(&self) -> int }

impl Total for [int] {
    fn total(&self) -> int { return 0 }
}

fn main() {}
```

```text
error: an `impl` can't be for `[int]`
  = help: it can be for a struct, an enum, a number, `bool`, `char` or `str`
```

**Fix:** Put the list in a struct, and write the `impl` for that. For a generic type, write it for all versions: `Pair[T]`.

### duplicate-impl

A type has the same trait twice. That is an error wherever the two are in the program.

```kraken error
trait Size { fn size(&self) -> int }

impl Size for int { fn size(&self) -> int { return 1 } }

impl Size for i64 { fn size(&self) -> int { return 2 } }

fn main() { print(5.size()) }
```

```text
error: there are two `impl Size for int`
```

**Fix:** Remove one. `int` and `i64` are the same type, and so are `float` and `f64`.

### missing-in-impl

An `impl` doesn't have all functions of the trait.

```kraken error
trait Shape {
    fn area(&self) -> float
    fn name(&self) -> str
}

struct Circle { r: float }

impl Shape for Circle {
    fn area(&self) -> float { return 3.0 * self.r * self.r }
}

fn main() { print(Circle(r: 1.0).area()) }
```

```text
error: `name` of the trait `Shape` is missing in this `impl`
  = help: write `fn name(&self) -> str { ... }` in it
```

**Fix:** Write the missing function.

### not-in-trait

An `impl` has a function that the trait doesn't have.

```kraken error
trait Shape { fn area(&self) -> float }

struct Circle { r: float }

impl Shape for Circle {
    fn area(&self) -> float { return 3.0 * self.r * self.r }

    fn radius(&self) -> float { return self.r }
}

fn main() { print(Circle(r: 1.0).area()) }
```

```text
error: the trait `Shape` has no function `radius`
```

**Fix:** Put the function in the type itself, or add it to the trait.

### impl-signature

A function in an `impl` is different from the one in the trait.

```kraken error
trait Shape { fn area(&self) -> float }

struct Square { side: int }

impl Shape for Square {
    fn area(&self) -> int { return self.side * self.side }
}

fn main() { print(Square(side: 2).area()) }
```

```text
error: `area` doesn't fit the trait `Shape`: it gives `int`, but the trait says `float`
```

**Fix:** Use the signature of the trait. This also counts for `self`, `fails`, [`from`](ref-traits.md#the-signature-has-to-fit) and the names of the parameters.

### own-key

What the `key` of an [`impl Hashable`](ref-traits.md#hashable) gives can't be the key of a map itself.

```kraken error
struct Temp { c: float }

impl Hashable for Temp {
    fn key(&self) -> float { return self.c }
}

fn main() { print(Temp(c: 1.5).key()) }
```

```text
error: `key` can't give a `float`
  = note: decimal numbers can be a tiny bit apart, as `0.1 + 0.2` and `0.3` are, so a map couldn't find its keys again
```

**Fix:** Give a number, a text, a pointer to one, or a struct with these. The message says how for this type. An empty `impl Hashable` has this error too, if one of the fields can't be a key.

### built-in-impl

This type already has the trait, and there can't be a second rule.

```kraken error
impl Equatable for int {
    fn equals(&self, other: &int) -> bool { return self % 10 == other % 10 }
}

fn main() { print(1 == 11) }
```

```text
error: `int` already has the trait `Equatable`
  = help: only a struct or an enum can say itself when two of its values are equal
```

**Fix:** Write a struct with the number in it, and give that one the `impl`.

### impl-elsewhere

An `impl` of [`Equatable`](ref-traits.md#equatable) or [`Hashable`](ref-traits.md#hashable) stands in another file than its type. Two files could each give the type another rule.

```kraken project-error
// file: main.kr
import { User } from "users"

impl Hashable for User {
    fn key(&self) -> int { return self.id }
}

fn main() { print(User(id: 1, score: 1.5).id) }
// file: users.kr
pub struct User { pub id: int, pub score: float }
```

```text
error: `impl Hashable for users.User` has to be in the module of `users.User`
  = help: write it next to the type `User`
```

**Fix:** Move the `impl` to the type. If the type isn't yours, put it in a struct of your own.

### trait-as-value

A trait is used like a type or a value.

```kraken error
trait Shape { fn area(&self) -> float }

fn main() { print(Shape) }
```

```text
error: `Shape` is a trait, so there is no value of it
```

**Fix:** Name a type, or write [generic](ref-traits.md#in-generic-code) code. For values of different types, use an [enum](ref-traits.md#different-types-in-one-list).

### lacks-trait

The type has no `impl` for this trait.

```kraken error
trait Shape { fn area(&self) -> float }

struct Circle { r: float }

fn main() { print(Shape.area(&Circle(r: 1.0))) }
```

```text
error: `Circle` doesn't have the trait `Shape`
  = help: write `impl Shape for Circle { ... }`
```

**Fix:** Write an `impl Shape for Circle`. For a [limit](ref-traits.md#in-generic-code) such as `[T: Shape]`, the `T` in the call needs it. A pointer doesn't have the traits of its value.

### beyond-limits

Generic code gives a `T` to a function that needs more than the [limit](ref-traits.md#in-generic-code) says.

```kraken error
trait Shape { fn area(&self) -> float }

fn double[U](u: U) -> U { return u + u }

fn twice[T: Shape](shape: T) -> T { return double(shape) }

fn main() {}
```

```text
error: `double` uses `+`, which `Shape` doesn't have
```

**Fix:** Add the function that you need to the trait, or leave out the limit.

### cannot-construct

Generic code can't make a value of a `T` that has a limit, because nobody knows its fields.

```kraken error
trait Shape { fn area(&self) -> float }

fn unit[T: Shape]() -> T { return T(side: 1.0) }

fn main() {}
```

```text
error: a `T` can't be made here
```

**Fix:** Add a function without `self` to the trait, such as `fn unit() -> int`, or take the value as an argument.

### ambiguous-method

Two traits give the type a function with this name.

```kraken error
trait Short { fn text(&self) -> str }

trait Long { fn text(&self) -> str }

impl Short for int { fn text(&self) -> str { return f"{*self}" } }

impl Long for int { fn text(&self) -> str { return f"number {*self}" } }

fn main() { print(5.text()) }
```

```text
error: two traits give `int` a function `text`
  = help: say which one: `Short.text(&value)`
```

**Fix:** Say which one: `Short.text(&5)`.

### own-name

A type has its own function with this name, and one from a trait. Generic code without a limit would use the wrong one.

```kraken error
trait Named { fn name(&self) -> str }

struct Dog {
    n: int

    fn name(&self) -> int { return self.n }
}

impl Named for Dog {
    fn name(&self) -> str { return "dog" }
}

fn show[T](x: &T) { print(x.name()) }

fn greet[T: Named](x: &T) { show(x) }

fn main() { greet(&Dog(n: 7)) }
```

```text
error: `show` uses the own `name` of `Dog`, not the one of `Named`
  = help: give `show` the limit `T: Named`, or write `Named.name(..)` in it
```

**Fix:** Give the function the same limit, here `fn show[T: Named]`.

### trait-not-imported

The function belongs to a trait that this file doesn't know.

```kraken project-error
// file: main.kr
import Circle from "shapes"

fn main() { print(Circle(r: 1.0).area()) }
// file: shapes.kr
pub trait Shape { fn area(&self) -> float }

pub struct Circle { pub r: float }

impl Shape for Circle {
    fn area(&self) -> float { return 3.0 * self.r * self.r }
}
```

```text
error: `area` is a function of the trait `Shape`, which isn't imported in this file
  = help: add `import Shape from "shapes"`
```

**Fix:** Import the trait too.

## Generics

### needs-type-arguments

A generic type needs its types.

```kraken error
struct Stack[T] { items: [T] }

fn show(stack: &Stack) {}

fn main() {}
```

```text
error: `Stack` is generic and requires type arguments
  = help: specify them in brackets: `Stack[...]`
```

**Fix:** Write them: `Stack[int]`.

### type-argument-count

The number of types in the brackets is wrong.

```kraken error
struct Pair[A, B] { a: A, b: B }

fn show(pair: &Pair[int]) {}

fn main() {}
```

```text
error: `Pair` takes 2 type arguments, found 1
```

**Fix:** Compare it with the declaration.

### unknown-type-argument

Nothing says which type `T` is.

```kraken error
fn make[T]() -> [T] { return [] }

fn main() { let xs = make() }
```

```text
error: nothing says what `T` is in this call of `make`
  = help: specify it in brackets: `make[...]`
```

**Fix:** Write it: `make[int]()`.

### not-generic

The type has no type parameters.

```kraken error
struct User { name: str }

fn show(user: &User[int]) {}

fn main() {}
```

```text
error: `User` is not generic and takes no type arguments
```

**Fix:** Remove the brackets.

### endless-versions

The function needs a new version of itself forever.

```kraken error
fn grow[T](x: T, n: int) {
    if n > 0 { grow([x], n - 1) }
}

fn main() { grow(1, 3) }
```

```text
error: `grow` requires infinitely many generic versions
```

**Fix:** Make the call with the same type.

### type-parameter-default

The default of a type parameter uses another one.

```kraken error
fn both[T, U = [T]](x: T) -> T { return x }

fn main() {}
```

```text
error: a default can't use a type parameter
  = help: write a type that doesn't depend on the call, such as `int`
```

**Fix:** Write a type such as `int`, or leave the default out.

## JSON

### no-json

The type can't be written or read as [JSON](std-json.md#which-types).

```kraken error
import "std/json"

struct Job { name: str, run: fn() -> int }

fn five() -> int { return 5 }

fn main() { print(json.stringify(&Job(name: "n", run: five))) }
```

```text
error: `Job` can't be written as JSON because of its field `run`
```

**Fix:** Leave the field out with [`Field.Omit`](std-json.md#other-names-and-fields-that-arent-always-written), or use a struct that has only the data. An enum needs an [`impl Codable`](std-json.md#a-form-of-its-own) with `encode` and `decode`. In generic code with limits, add `Codable`: `[T: Shape + Codable]`.

### json-fields

Something is wrong in the list of `fields()`.

```kraken error
import { Codable, Field } from "std/json"
import "std/json"

struct User { id: int }

impl Codable for User {
    fn fields() -> [&str: [Field]] { return ["id": [Field.OmitEmpty]] }
}

fn main() { print(json.stringify(&User(id: 1))) }
```

```text
error: this `OmitEmpty` does nothing
```

**Fix:** The names have to be fields of the struct, each flag needs an effect, and the list is written out in one `return`.

### codable-without-impl

Generic code calls `fields()` on a `T: Codable`. A type also has `Codable` without an `impl`, and then it has no such function.

```kraken error
import Codable from "std/json"

fn count[T: Codable]() -> usize { return T.fields().len() }

fn main() {}
```

```text
error: `fields` can't be called on a `T`
```

**Fix:** Call it on a type that has an `impl Codable`, such as `User.fields()`.

### own-json

Something about [`encode` and `decode`](std-json.md#a-form-of-its-own) can't work together.

```kraken error
import { Codable, Field } from "std/json"

struct Level { n: int }

impl Codable for Level {
    fn fields() -> [&str: [Field]] { return ["n": [Field.Name("level")]] }

    fn encode(&self) -> int { return self.n }

    fn decode(n: int) -> Level { return Level(n: n) }
}

fn main() {}
```

```text
error: `fields` does nothing next to `encode` and `decode`
```

**Fix:** Keep one of them. The error also comes if two `impl`s say the same about a type, or if the type has its own JSON already, such as `int`.

### private-field-in-json

The struct has a private field, and this is another module.

```kraken project-error
// file: main.kr
import User from "users"
import "std/json"

fn main() { print(json.stringify(&User.new("Ada"))) }
// file: users.kr
pub struct User {
    name: str

    pub fn new(name: &str) -> User { return User(name: str(name)) }
}
```

```text
error: `users.User` can't be written as JSON here
```

**Fix:** Name the field in [`fields()`](std-json.md#private-fields), or write the JSON in the module of the struct.

## Closures

### closure-return

A closure with `{ }` gives a value only with [`return`](ref-closures.md#syntax), as a function does.

```kraken error
fn main() {
    let double = |x: int| { x * 2 }
    print(double(4))
}
```

```text
error: this value isn't returned
  = help: a closure with `{ }` only gives back a value with `return`. For one value alone, leave out the `{ }`
```

If the last line is a call, and something uses the closure, the compiler can't know whether you want the result of that call:

```kraken error
import "std/sync"

fn work() -> int { return 1 }

fn main() {
    let task = sync.spawn(|| { work() })
    task.wait()
}
```

```text
error: this closure doesn't say whether it gives back the value of its last line
  = help: to give it back, write `return` before it. If nobody needs it, write `let _ =` before it
```

**Fix:** Write `return work()` to get the result, or `let _ = work()` if nobody needs it. In older programs, [`kraken lint --fix`](tool-lint.md#use-it) writes the `return`, because that is what they did before.

### closure-changes

The function only takes a [closure](ref-closures.md#what-it-may-do) that reads. A closure that is kept can't change what is around it either.

```kraken error
fn total(xs: &[int], f: &fn(int) -> int) -> int {
    let mut sum = 0
    for x in xs { sum += f(x) }
    return sum
}

fn main() {
    let mut seen = 0
    print(total(&[1, 2], |x| { seen += 1; return x }), seen)
}
```

```text
error: this closure can't change `seen`
  = help: only a function that takes a `&mut fn(..)` lets a closure change something
```

**Fix:** If the function is yours, let it take a `&mut fn(..)`. For a closure that is kept, use a [`Mutex`](std-sync.md#mutex-1).

### closure-changes-copy

A task has its own copy of a number, so a change in there would be lost.

```kraken error
import "std/sync"

fn main() {
    let mut count = 1
    let task = sync.spawn(|| { count += 1 })
    task.wait()
    print(count)
}
```

```text
error: this closure can't change `count`, because it has a copy of it
  = help: give the new value back as the result of the closure
```

**Fix:** Give the new value back, `let count = sync.spawn(|| count + 1).wait()`, or share a [`Mutex`](std-sync.md#mutex-1).

### closure-moves

A closure can run more than once, but a value can only be given away once.

```kraken error
fn twice(f: &fn()) {
    f()
    f()
}

fn save(name: str) { print(name) }

fn main() {
    let name = str("Ada")
    twice(|| save(name))
}
```

```text
error: this closure can't give `name` away
  = help: use a pointer to it, or a `.copy()`
```

**Fix:** Pass a pointer or a `.copy()`. Only a closure that [runs once](ref-closures.md#in-a-lock) can give something away: in a lock, a task or `catch_panic`.

### closure-gives

What the closure gives doesn't fit. Here, it would point into a value that the closure owns.

```kraken error
fn main() {
    let name = str("Ada")
    let first: fn() -> &str = || name[0..1]
    print(first())
}
```

```text
error: this closure can't give a pointer to what it owns
  = help: give a text of its own: `str(..)`
```

**Fix:** Give a value of its own, such as `str(name[0..1])` with the type `fn() -> str`.

### closure-stores

The closure stores a pointer in the data that it was given. That data can be used after the closure is gone.

```kraken error
fn fill(f: &fn(&mut [&str])) {
    let mut names: [&str] = []
    f(&mut names)
    print(names)
}

fn main() {
    let name = str("Ada")
    fill(|names| names.push(&name))
}
```

```text
error: this closure can't store a pointer to `name` in its parameter
  = help: store a copy, or do it in a loop instead of a closure
```

**Fix:** Store a copy, or use a loop.

### closure-params

The closure has more or fewer parameters than the function gives it.

```kraken error
fn call(f: &fn(int) -> int) -> int { return f(1) }

fn main() { print(call(|a, b| a + b)) }
```

```text
error: this closure has 2 parameters, but it gets 1
  = help: it has to fit `fn(int) -> int`
```

**Fix:** Write one name for each value.

### closure-place

A closure for a `&fn(..)` only lasts for the call, so it can't be kept there. This also comes for the old form of a [pointer to a function variable](ref-closures.md#a-pointer-to-a-function-variable).

```kraken error
fn half(n: int) -> int { return n / 2 }

fn swap(f: &mut fn(int) -> int) { *f = half }

fn main() {}
```

```text
error: the function behind a `&fn(..)` can only be called
  = help: call it without the `*`, or write `&mut (fn(int) -> int)` for a pointer to a variable that holds a function
```

**Fix:** Keep the closure itself, with the type `fn(int) -> int`. For a pointer to a variable, write `&mut (fn(int) -> int)`.

### chain-points-into-nothing

[`filter`](ref-lists.md#filter) and [`find`](ref-lists.md#find) point into the list, but nothing keeps this list.

```kraken error
fn load() -> [str] { return ["a", "bb"] }

fn main() {
    let long = load().filter(|x| x.len() > 1)
    print(long)
}
```

```text
error: the result of `filter` would point into a value that is gone by then
  = help: give that value a name in a line before this one, or copy what you need from it
```

**Fix:** Give the list a name first: `let all = load()`.

## Tasks

### borrow-in-task

A [task](concurrency.md) can run longer than the value that a pointer leads to.

```kraken error
import "std/sync"

fn show(text: &str) { print(text) }

fn main() {
    let name = str("Ada")
    sync.spawn1(show, &name)
}
```

```text
error: cannot send `&str` across tasks
  = help: send owned data without borrows instead
```

**Fix:** Send the value itself, a copy, or a [`Shared`](std-sync.md#shared).

### borrow-out-of-lock

A pointer into a [`Mutex`](std-sync.md#mutex) can't leave the lock.

```kraken error
import "std/sync"

fn first(names: &mut [str]) -> &str { return &names[0] }

fn main() {
    let names = sync.mutex([str("Ada")])
    print(names.with_lock(first))
}
```

```text
error: cannot return `&str` from a mutex lock
  = help: return owned data without borrows instead
```

**Fix:** Return a copy.

### borrow-in-catch

What is behind a `&mut` could be half changed after a panic.

```kraken error
import "std/sync"

fn add(xs: &mut [int]) -> int { return 1 }

fn main() {
    let mut xs = [1]
    print(sync.catch_panic(add, &mut xs))
}
```

```text
error: `&mut [int]` can't be changed inside `catch_panic`
  = help: move the value into the function, and return it together with the result
```

**Fix:** Pass the value itself.

### closure-ref

A closure is passed as it is, without a `&`.

```kraken error
fn call(f: &fn(int) -> int) -> int { return f(1) }

fn main() { print(call(&|x| x + 1)) }
```

```text
error: a closure is passed without `&`
  = help: leave it out: `call(|x| x + 1)`
```

**Fix:** Leave the `&` out. `kraken lint --fix` does it.

### needs-a-result

The function works with [any result](ref-closures.md#errors) of a closure, but it uses the result itself. So the closure has to give one, or has to be able to fail.

```kraken error
fn show[R](f: &fn() -> R) -> R from f {
    let result = f()
    print("got", result)
    return result
}

fn main() {
    show(|| { let _ = 1 })
}
```

```text
error: `show` only works with a function that gives a value
```

**Fix:** Give a result with `return`, or use another function.

## Modules

### unknown-module

There is no file or folder for this path.

```kraken error
import "shapes"

fn main() {}
```

```text
error: cannot find module "shapes"
```

**Fix:** The path starts at the folder of the main file. See [Modules](ref-modules.md). For a [library](libraries.md), name its folder in `[dependencies]`.

### private-field

The field of a type from another module has no `pub`.

```text
error: field `name` of `tool.User` is private
  = help: make it public with `pub` where `name` is declared
```

**Fix:** Use a method of the type, or write `pub` before the field.

### private-method

The method of a type from another module has no `pub`.

```text
error: method `hide` of `tool.User` is private
  = help: make it public with `pub` where `hide` is declared
```

**Fix:** Use another method, or write `pub` before this one.

### private-field-in-constructor

A value can only be made with its fields if you can see all of them.

```kraken error
import Values from "std/template"

fn main() { let values = Values(items: [:]) }
```

```text
error: cannot construct `std/template.Values` here because field `items` is private
  = help: use `std/template.Values.new(...)` instead
```

**Fix:** Use the function that makes one, usually `new`.

### private-item

Something in another module has no `pub`.

```text
error: function `parse` is private to "tool"
  = help: make it public in "tool" with `pub fn parse`
```

**Fix:** Write `pub` before it.

### private-type-in-public

A public function or field has a type that others can't name.

```kraken error
struct Secret { code: int }

pub fn open(secret: Secret) {}

fn main() {}
```

```text
error: `open` is `pub`, but the struct `Secret` in it is private
  = help: make `Secret` public with `pub struct Secret`, or remove `pub` from `open`
```

**Fix:** Make the type `pub`, or the function not.

### self-import

A module imports itself.

```text
error: module "tool" cannot import itself
```

**Fix:** Leave out the import. Files in one folder see each other without it.

### import-cycle

Two modules import each other, directly or through others.

```text
error: import cycle: "a" leads back to "b"
```

**Fix:** Move what both need into a third module.

### ambiguous-module

There is a file and a folder with this name.

```text
error: ambiguous module "tool": both `tool.kr` and `tool/` exist
  = help: rename one of them, or move `tool.kr` into `tool/`
```

**Fix:** Rename one, or move the file into the folder. If one of them is a [library](libraries.md), you can also use another word for it in `[dependencies]`.

### empty-module

The folder has no Kraken files.

```text
error: folder `tool` has no `.kr` files
```

**Fix:** Add one, or import a folder inside it.

### not-a-module

`std` has modules in it, but isn't one.

```kraken error
import "std"

fn main() {}
```

```text
error: `std` is the standard library, not a module
  = help: import a module inside it instead, such as `import "std/c"`
```

**Fix:** Name the [module](std-overview.md) that you need.

### module-path

The text after `import` can't be the path of a module.

```kraken error
import "tools.kr"

fn main() {}
```

```text
error: module path cannot end with `.kr`
```

**Fix:** Write it without `.kr`, and starting from the folder of the program. See [Imports](ref-modules.md#imports).

### unreadable-file

The file can't be read, or isn't text.

```text
error: could not read `main.kr`: file is not valid UTF-8 text
```

**Fix:** Check its rights, and store it as UTF-8.

## C

Mistakes in an [`extern "C"`](ref-c.md) block and with C files. `c-header`, `c-declaration`, `c-source`, `c-link` and `c-names` come up while the C code is built, so only `kraken build`, `run` and `test` show them.

### c-type

C doesn't have this type, or it can't be used like this.

```kraken error
extern "C" from "string.h" {
    fn strlen(text: str) -> usize
}

fn main() {}
```

```text
error: C doesn't know the type `str`
  = help: write `*u8`, and pass a text that `c.text(...)` of "std/c" made
```

**Fix:** Write the type that C uses. See [Types](ref-c.md#types).

These messages have the same name:

| Message | Fix |
| :--- | :--- |
| ``C could put null into this `*mut node` `` | Write a `?` after it, `*mut node?`. Then null is `none` |
| ``C doesn't get `step.data` `` | Write `step.data` as a parameter too, [where C takes the `void *`](ref-c-callbacks.md#a-closure-with-variables) |
| ``C doesn't keep `step`, so there is nothing to free`` | Leave out the `&` if [C keeps the closure](ref-c-callbacks.md#if-c-keeps-the-closure). If not, leave out `step.free` |
| ``C doesn't give `step.free` back`` | Write `step.free` as a parameter of the C function, not in the type of `step` |

### c-function

C can't get this function. It only takes an address, so nothing can come along.

```kraken error
extern "C" from "stdlib.h" {
    fn atexit(f: fn()) -> i32
}

fn main() {
    let name = "Ada"
    atexit(|| print("bye", name))
}
```

```text
error: this closure can't use `name`
```

**Fix:** Give C the name of a function, or a closure that uses nothing from outside. If the C function has a `void *` for the variables, declare it as [`f.data`](ref-c-callbacks.md#a-closure-with-variables).

### c-constant

The value of a C constant is needed before the header is read. That is so for the length of an array and for the value of another `const`.

```kraken error
extern "C" from "limits.h" {
    const PATH_MAX: i32
}

const TWICE: i32 = PATH_MAX * 2

fn main() { print(TWICE) }
```

```text
error: the value of `PATH_MAX` is in a C header, so it isn't known yet here
  = help: work it out in a function, or write a constant with the number itself
```

**Fix:** Calculate it in a function, or write a constant with the number itself.

### c-struct-value

A struct of C that is declared without its fields can only be used through a pointer.

```kraken error
extern "C" from "stdio.h" {
    struct FILE
    fn fclose(file: FILE) -> i32
}

fn main() {}
```

```text
error: `FILE` is a struct of C, so only a pointer to it can be used
  = help: write `*mut FILE`, or `*FILE` if C only reads it
```

**Fix:** Write `*mut FILE`, or `*FILE` if C only reads it. If you need what is in it, declare [its fields](ref-c-structs.md).

### c-pointer-read

Kraken can't read through a C pointer. It can only copy what is there.

```kraken error
extern "C" from "time.h" {
    struct tm { tm_year: i32, .. }
    fn gmtime(seconds: *i64) -> *mut tm
}

fn main() { print(gmtime(&0).tm_year) }
```

```text
error: `*mut tm` is a pointer of C, so the value has to be copied first
  = help: write `c.read(p)` with the pointer itself, so without a `*`, and `import "std/c"`
```

**Fix:** Copy the value with [`c.read`](std-c.md#structs-and-numbers): `c.read(gmtime(&0)).tm_year`.

If the struct is declared without its fields, there is another message:

```kraken error
extern "C" from "stdio.h" {
    struct FILE
    fn tmpfile() -> *mut FILE
}

fn main() { let file = *tmpfile() }
```

```text
error: only C can read what `*mut FILE` points to
  = help: write the fields that you need in the `extern` block, such as `struct FILE { .. }`, or pass it to a C function
```

**Fix:** Declare [the fields that you need](ref-c-structs.md#only-some-fields). If only C knows them, pass the pointer to a C function that gives the value.

### c-pointer-in-task

A C pointer goes to another task. Many C libraries can't work with that.

```kraken error
import "std/sync"

extern "C" from "stdio.h" {
    struct FILE
    fn tmpfile() -> *mut FILE
}

fn work(_file: *mut FILE) {}

fn main() { sync.spawn1(work, tmpfile()) }
```

```text
error: cannot send `*mut FILE` across tasks
  = help: make the value in the task that uses it
```

**Fix:** Make the value in the task that uses it.

### c-pointer-in-public

Something public has a C pointer in its type.

```kraken error
pub fn length(_text: *u8) -> int { return 0 }

fn main() {}
```

```text
error: `length` is `pub`, but it has a C pointer in it
  = help: put the pointer in a private field of a struct, and make the struct `pub`
```

**Fix:** Put the pointer in a private field of a struct, and make the struct `pub`. A pointer to a struct of C that is [`pub`](ref-c.md#use-it-in-other-files) is fine.

### c-in-another-file

A C function, struct or constant is used in another file of the same module, and it isn't `pub`.

```text
error: the C function `sqrt` can only be used in the file that declares it
  = help: write `pub` in front of it, or call it from a Kraken function in that file
```

**Fix:** Write [`pub`](ref-c.md#use-it-in-other-files) in front of it, or call it from a Kraken function in that file.

### c-header

The header isn't there, or has a mistake.

```kraken build error
extern "C" from "nothing.h" {
    fn nothing()
}

fn main() { nothing() }
```

```text
error: the C header "nothing.h" wasn't found
  = help: install the library that it belongs to, or add its folder to `include` in `[c]` inside `kraken.toml`
```

**Fix:** Install the library, or add its folder to [`include`](tool-project.md#c).

### c-declaration

What the block says about a function, struct or constant is different in the header.

```kraken build error
extern "C" from "stdlib.h" {
    fn atexit(f: fn(i32)) -> i32
}

fn main() {}
```

```text
error: `atexit` is different in "stdlib.h"
  = help: write `fn atexit(f: fn()) -> i32`
```

For a constant, the value has to fit in the type:

```kraken build error
extern "C" from "limits.h" {
    const INT_MAX: i16
}

fn main() {}
```

```text
error: `INT_MAX` is 2147483647 in C, and that doesn't fit in `i16`
  = help: write `const INT_MAX: i32`
```

**Fix:** Write what the help says. If the header doesn't have the name, check the spelling, and which header the C documentation names for it.

### c-source

`clang` found a mistake in a `.c` or `.m` file of the project. Its own message follows.

```text
error: could not build the C file `c/steps.c`:
```

**Fix:** Correct the file.

### c-link

A function is declared, but its code isn't there.

```text
error: the code of the C function `zlibVersion` wasn't found, only its declaration in "zlib.h"
help: add its library to `link`, or its C file to `sources`, in `[c]` inside `kraken.toml`
```

**Fix:** Name its library, C file or [framework](tool-project.md#c) in `kraken.toml`.

A C file with a `main` of its own gives this error too, because the program starts in the `main` of Kraken. Give the one in C another name.

### c-names

The C functions of a [library](libraries.md#c-code-in-a-library) are only for the library itself. Here, a C file of the program calls one of them.

```text
error: C code of this program needs `tally_add`, and only the library `tally` has it
help: the C functions of a library are only for the library itself. Call it from Kraken, or name the C library that has this function in `link` in `[c]`
```

**Fix:** Call the library from Kraken. If the function belongs to a C library of the system, name that one in `link`.

It also comes up in two other cases:

- **The C code of a library needs a function that only the program has.** Give the one in the program another name, or write `static` in front of it.
- **Two Objective-C classes have the same name,** one in the program and one in a library, or in two libraries. macOS finds a class by its name, so there can be only one. Rename one of them.

## The project file

Mistakes in [`kraken.toml`](tool-project.md).

| Name | Message | Fix |
| :--- | :--- | :--- |
| `invalid-toml` | ``expected a value after `=` `` | Correct the TOML at this place |
| `missing-table` | ``missing `[package]` table`` | Add `[package]` with `name` and `version` |
| `missing-key` | ``missing `version` in `[package]` `` | Add it |
| `unknown-key` | ``unknown key `entri` in `[package]` `` | Check the spelling, or remove it |
| `duplicate-key` | ``duplicate key `name` `` | Remove one |
| `invalid-version` | ``invalid package version `1`: expected `major.minor.patch` `` | Write three numbers, such as `0.1.0` |
| `entry-file` | ``entry file `start.kr` does not exist`` | Name a `.kr` file inside the project |
| `wrong-value` | `` `link` needs only the name of a library`` | Write `"z"`, and not `"libz.so"` |
| `needs-newer-kraken` | ``the library `colors` needs Kraken 0.8, and this is Kraken 0.7.1`` | Install a newer Kraken |
| `only-on-a-mac` | `` `mac/looks.m` is Objective-C, which can only be built on a Mac`` | Build it there. `kraken check` works everywhere |

And with [libraries](libraries.md):

| Name | Message | Fix |
| :--- | :--- | :--- |
| `library-path` | ``the folder `../colours` does not exist`` | Correct the `path`. It starts at the folder of this `kraken.toml` |
| `library-name` | ``a library can't be called `std` `` | Use another word in `[dependencies]` |
| `library-files` | `` `../colors` is a program and not a library, because it has `../colors/src/main.kr` `` | A library has no `main.kr`, no links, and only [plain names](libraries.md#what-a-library-cant-do) |
| `library-with-c` | ``tally contains C code, and Kraken can't check it`` | If you trust it, add `--allow c` |
| `library-with-c` | ``the C header "../x.h" can't be a part of a library`` | Keep all [C code of a library](libraries.md#c-code-in-a-library) in a folder inside of it |
| `library-setting` | ``a library can't have `[build]`, because the program decides this`` | Remove it there |
| `library-address` | ``an address has nothing in front of the host, write it as `example.com/ada/colors` `` | Leave out `https://` and `.git` |
| `library-download` | ``example.com/ada/colors has no version 1.5.0: there is no tag `v1.5.0` `` | Name a version that has a tag |
| `library-cache` | The folder for the downloads can't be used | Read the rest of the message |
| `wrong-lock` | ``there is no `kraken.lock`, which says what each library has to be`` | Run [`kraken add`](tool-cli.md#kraken-add) |
| `library-reach` | ``example.com/ada/colors 1.5.0 wants something new: the network`` | Look at the place that it names, and then accept it with [`--allow`](tool-reach.md#when-a-library-wants-something-new) |
| `library-reach` | `` `kraken.lock` doesn't say that `settings` 1.0.0 can reach files `` | Take `kraken.lock` from git again if somebody changed it. If not, run [`kraken add`](tool-reach.md#when-a-library-wants-something-new), which asks |

## When the system stops something

A program that the system stops can't say anything itself, so Kraken does it.

### no-memory

`clang` was stopped while it built the program. Linux does that when the memory is full.

```text
error: `clang` was stopped by signal 9 (SIGKILL), most likely because there was not enough memory
help: close other programs, then build again
```

**Fix:** Close other programs, or build on a computer with more memory.

Where programs only get so much memory or processor time, as in the [playground](../playground.html) or with `ulimit`, the message says which limit `clang` reached. Then make the program smaller, or build it on your own computer.

### stopped

Your program was stopped during [`kraken run`](tool-cli.md#kraken-run).

```text
error: the program was stopped by signal 9 (SIGKILL)
help: the system does that if there is not enough memory, and so does `kill -9`
```

**Fix:** With signal 9, the program probably needs too much memory. Signal 11 (SIGSEGV) means that it used memory that isn't its own. That is mostly a mistake in [C code](ref-c.md).

## More errors

A mistake in the syntax, such as a missing `)`, has no short name. Its message says what was expected, and [Grammar](ref-grammar.md) shows all forms.
