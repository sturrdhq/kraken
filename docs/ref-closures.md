# Closures

A closure is a function without a name, written right where it is needed. It can use the variables around it. Other languages call it a lambda or an anonymous function.

## Syntax

```kraken
fn sum(xs: &[int], f: &fn(int) -> int) -> int {
    let mut total = 0
    for x in xs { total += f(x) }
    return total
}

fn each(xs: &[int], f: &mut fn(int)) {
    for x in xs { f(x) }
}

fn main() {
    let xs = [1, 2, 3]
    let k = 10
    print(sum(&xs, |x| x * k))

    let mut large: [int] = []
    each(&xs, |x| {
        if x < 2 { return }
        large.push(x * k)
    })
    print(large)
}
//> 60
//> [20, 30]
```

| Form | Meaning |
| :--- | :--- |
| `\|x\| x * 2` | One parameter, and the result |
| `\|a, b\| a + b` | Two parameters |
| `\|\| load()` | None |
| `\|x\| { ... }` | A block with several lines. Only `return` gives its result |
| `\|x: int\| x * 2` | With a type, which is only needed if nothing else says it |

`return` ends this one call of the closure, and not the function around it. `break` and `continue` can't leave it.

A closure with `{ }` gives its result only with `return`, like a function:

```kraken body
let half = |n: int| {
    if n % 2 != 0 { return 0 }
    return n / 2
}
print(half(8), half(7))
//> 4 0
```

Without the word, it is an error:

```kraken error
fn main() {
    let next = |n: int| {
        print("called")
        n + 1
    }
    print(next(1))
}
```

```text
error: this value isn't returned
```

A last line without a value, such as `print(x)`, needs no `return`. If it calls a function whose result may be meant or not, say which one: `return work()` or `let _ = work()`. A call such as `sync.spawn(|| { work() })`, whose task nobody uses, needs neither.

## What it may do

The function that takes the closure says so in its signature:

| Parameter | The closure |
| :--- | :--- |
| `f: &fn(int) -> bool` | Is used during the call, and only reads the variables around it |
| `f: &mut fn(int)` | Is used during the call, and can change them |
| `f: fn(int) -> bool` | [Can be kept](#keep-a-closure), and owns what it uses |

A function with a name fits everywhere too: `sum(&xs, double)`.

## Used during a call

With `&fn` and `&mut fn`, the closure borrows what it uses until the call ends, as if you had passed it with `&` or `&mut`. So the [rules for borrows](ref-borrowing.md) are the same:

```kraken error
fn each(xs: &[int], f: &mut fn(int)) {
    for x in xs { f(x) }
}

fn main() {
    let mut xs = [1, 2, 3]
    each(&xs, |x| xs.push(x))
}
```

```text
error: cannot push into `xs` while it is borrowed
```

- Only the field that is used is borrowed, and not the whole struct.
- It can't give a variable from outside away, because it can run more than once. A closure that [runs only once](#in-a-lock) can.
- The result can point at the variables outside, but not at those of the closure itself.
- To pass the closure on to another function, just give it `f`. It can't go into a field or a list.

## In a lock

[`update`](std-sync.md#mutexupdate) and [`with_lock`](std-sync.md#mutexwith_lock) of a `Mutex` run their closure exactly once. So it can also give away what is outside:

```kraken
import "std/sync"

struct User { name: str, age: int }

fn main() {
    let users = sync.mutex([User(name: "Ada", age: 36)])
    let user = User(name: "Bo", age: 9)
    users.update(|all| all.push(user))
    print(users.with_lock(|all| all.len()))
}
//> 2
```

`user` is gone after the call. This only works for a closure that is written right into the call. The same goes for [`spawn`](std-sync.md#spawn) and [`catch_panic`](std-sync.md#catch_panic), which also run their closure once.

Nothing that points into the locked value can get out, because another task can change it after the lock.

## Keep a closure

Without the `&`, a `fn(int) -> int` can be in a variable, a field, a list or a map, and a function can give it back:

```kraken
struct Button { name: str, pressed: fn(&str) -> str }

fn adder(n: int) -> (fn(int) -> int) { return |x| x + n }

fn main() {
    let add = adder(3)
    let twice = |x: int| x * 2
    print(add(1), twice(4))

    let title = f"Notes {1}"
    let button = Button(name: "save", pressed: |by| f"{title}, saved by {by}")
    print(button.pressed("Ada"))
}
//> 4 8
//> Notes 1, saved by Ada
```

- **It owns what it uses.** `title` moves into the closure and can't be used afterwards. If it only uses `user.name`, only that field moves, or the whole `user` if its type has a [`close`](ref-closing.md). Numbers, `bool`, functions and text in quotes are copied. That is also so for a [pointer to a number](ref-borrowing.md#a-pointer-to-a-number): with `n: &int`, `|x| x > n` keeps the number of now.
- **It can't take another borrow along,** because it can live longer. Make a copy before: `let name = user.name.copy()`.
- **It can only read what it owns,** because all copies of the closure share it. To change something, use a [`Mutex`](std-sync.md#mutex-1). It can't give away what it owns, and its result can't point into it.
- **It closes what it owns** when the last copy is gone.
- It can't call itself. Use a function with a name for that.

A closure for a [task](std-sync.md#wait-for-a-result) owns what it uses too. But a task runs it only once, so it can also give that away, as in `sync.spawn(|| save(name))`.

## A pointer to a function variable

`&fn(..)` always means a closure. For a pointer to a variable that holds a function, write parentheses:

```kraken
fn double(n: int) -> int { return n * 2 }
fn half(n: int) -> int { return n / 2 }

fn swap(f: &mut (fn(int) -> int)) { *f = half }

fn main() {
    let mut f = double
    swap(&mut f)
    print(f(10))
}
//> 5
```

Before 0.3.0, this was `&mut fn(int) -> int`. The compiler refuses the old form and says what to write.

## Errors

`try` and `fail` work in a closure if its type can fail:

```kraken
fn total(lines: &[str], f: &fn(&str) -> int fails str) -> int fails str {
    let mut sum = 0
    for line in lines { sum += try f(line) }
    return sum
}

fn number(text: &str) -> int fails str {
    return text.parse_int() else { fail f"`{text}` is not a number" }
}

fn main() {
    let sum = total(&["1", "x"], |line| try number(line) * 2) else err {
        print(err)
        return
    }
    print(sum)
}
//> `x` is not a number
```

A function can also take closures of every kind, and pass on whatever error they have. `R` stands for the result and `E` for the error:

```kraken
fn twice[R, E](f: &fn() -> R fails E) -> R from f fails E from f {
    try f()
    return try f()
}

fn number(text: &str) -> int fails str {
    return text.parse_int() else { fail f"`{text}` is not a number" }
}

fn main() {
    print(twice(|| 5))
    twice(|| print("hi"))
    let n = twice(|| try number("x")) else err { print(err); return }
    print(n)
}
//> 5
//> hi
//> hi
//> `x` is not a number
```

If the closure can't fail, the call can't fail either, so `twice(|| 5)` needs no `else`. If it gives nothing, the call gives nothing. The locks of a [`Mutex`](std-sync.md#change-a-value-from-several-tasks) and [`catch_panic`](ref-panics.md#go-on-after-a-panic) work like this too.

## Cost

- **Used during a call:** nothing is copied and no memory is needed. The compiler writes a version of the function for each closure, so it is mostly as fast as a loop written by hand.
- **Kept:** one block of memory for what it owns. A copy of the closure only counts up a number. Without variables from outside, it is an ordinary function, and one that never leaves its function mostly needs no block.
