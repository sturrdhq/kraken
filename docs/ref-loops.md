# Loops

`for` goes over a range, a collection or an iterator. `while` runs as long as something is true.

## for

```kraken body
for name in ["Ada", "Grace"] {
    print(name)
}
//> Ada
//> Grace
```

| Loop | Each round gives |
| :--- | :--- |
| `for i in 0..n` | The next number, up to `n - 1` |
| `for i in 1..=n` | The next number, up to `n` |
| `for x in &list`, `for x in list` | A `&T`, or a copy for small values such as `int` |
| `for x in &mut list` | A `&mut T` |
| [`for i, x in list`](#count-the-items) | The number of the item, from 0, and the item |
| `for key in &map` | The key |
| `for key, value in &map` | The key and the value |
| `for key, value in &mut map` | The key, and a `&mut V` |
| `for c in &text`, `for c in "abc"` | The next character, a `char` |
| `for x in walk`, `for x in &mut walk` | What `walk.next()` gives, see [Iterators](ref-iterators.md) |
| [`for x in c.receiver`](#over-a-channel) | The next value of a [channel](std-sync.md#channel), until all senders are gone |

`_` leaves a name out: `for _, value in &map`, or `for _ in 0..3`.

## Ranges

`a..b` goes from `a` to `b - 1`. If `b` isn't larger than `a`, there are no rounds. The number has the type of the two ends. `a..=b` has `b` in it too.

```kraken body
let mut sum = 0
for i in 1..5 { sum += i }
print(sum)

for i in 0..3 { print(i) }
for c in 'a'..='c' { print(c) }
//> 10
//> 0
//> 1
//> 2
//> a
//> b
//> c
```

Between two letters, only `..=` is allowed, because `'a'..'z'` would leave out the `z`.

There is no form for other steps or for going down. Use `while`, or calculate inside the loop: `let i = n - 1 - k`.

## Count the items

With two names, the first one is the number of the item. It starts at 0:

```kraken body
let names = ["Ada", "Alan"]
for i, name in names { print(i, name) }

let mut points = [5, 5, 5]
for i, p in &mut points { *p += i as int }
print(points)

for i, line in "one\ntwo".lines() { print(i + 1, line) }
//> 0 Ada
//> 1 Alan
//> [5, 6, 7]
//> 1 one
//> 2 two
```

- It works for lists, arrays, [parts of a list](ref-list-parts.md), the parts of a text from `lines` and `split`, [iterators](ref-iterators.md), and [channels](#over-a-channel).
- `i` is a `usize`, as `len()` is. For an `int`, write `i as int`.
- It counts every item, also after a `continue`. It costs nothing.
- For a map, the first name is the key.
- A loop over the characters of a text can't count, because it could mean the character or the byte. The same goes for `tree.iter()` of a `BTreeMap`, where the first name could mean the key. Use a variable of your own there.

## Collections

```kraken body
let mut scores = [3, 5]
for score in &mut scores { *score += 1 }
print(scores)

let ages = ["Ada": 36]
for name, age in &ages { print(name, age) }

for c in "hé" { print(c) }
//> [4, 6]
//> Ada 36
//> h
//> é
```

- **The collection is borrowed during the loop,** so nothing can be added or removed in it:

```kraken error
fn main() {
    let mut xs = [1, 2, 3]
    for x in &xs {
        if x == 2 { xs.push(4) }
    }
}
```

```text
error: cannot push into `xs` while it is borrowed
```

- **Maps** give their entries in a random order. See [Maps](ref-maps.md#go-over-a-map).
- **Keys and characters can't be changed** in a loop.
- **The pointers of a `&mut` loop can be kept,** because each round gives another item: `for x in &mut xs { kept.push(x) }`. `xs` stays borrowed for as long as `kept` is used.

## Over a channel

`for x in c.receiver` reads a [channel](concurrency.md#send-values-through-a-channel). It waits for each value, and ends when all senders are gone and everything is read:

```kraken
import "std/sync"

fn main() {
    let lines = sync.channel[str](8)
    let sender = lines.sender
    sync.spawn(|| {
        for word in ["one", "two"] { let _ = sender.send(word.copy()) }
    })
    for i, line in lines.receiver { print(i, line) }
}
//> 0 one
//> 1 two
```

- It does the same as `while true` with `let x = c.receiver.recv() else { break }`, and costs the same.
- After a `break`, what wasn't read stays in the channel. The receiver still works after the loop.
- Several tasks can loop over the same channel, each with its own `share()`. Each value goes to one of them.
- In a `Channel[int?]`, a `none` that was sent is a value like any other. It doesn't end the loop.
- **A sender that stays open keeps the loop waiting.** If the function with the loop has one itself, write `c.sender.close()` before the loop. [`kraken lint`](tool-lint.md#waits-forever) finds this mistake.
- The receiver is borrowed during the loop, as a list is. If a method with `&mut self` is called in a loop over `self.jobs`, write `for job in self.jobs.share()`.

For a single value, or to do something else at the end, use [`recv`](std-sync.md#receiverrecv). To wait only for some time, use [`recv_timeout`](concurrency.md#send-values-through-a-channel).

## while

```kraken body
let mut n = 100
let mut steps = 0
while n > 1 {
    n /= 2
    steps += 1
}
print(steps)
//> 6
```

`while true` runs until a `break` or `return`. A function that ends with one, and has no `break` in it, needs no `return` after it.

There is no `while let`. Write `while true` with an `else`:

```kraken body
let mut stack = [1, 2, 3]
while true {
    let top = stack.pop() else { break }
    print(top)
}
//> 3
//> 2
//> 1
```

## break and continue

`break` ends the loop. `continue` goes to the next round. Both are for the innermost loop. To leave two at once, put them in a function and use `return`.

```kraken body
for i in 0..10 {
    if i % 2 == 0 { continue }
    if i > 6 { break }
    print(i)
}
//> 1
//> 3
//> 5
```
