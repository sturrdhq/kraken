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
| `for x in &list`, `for x in list` | A `&T`, or a copy for small values such as `int` |
| `for x in &mut list` | A `&mut T` |
| `for key in &map` | The key |
| `for key, value in &map` | The key and the value |
| `for key, value in &mut map` | The key, and a `&mut V` |
| `for c in &text`, `for c in "abc"` | The next character, a `char` |
| `for x in walk`, `for x in &mut walk` | What `walk.next()` gives, see [Iterators](ref-iterators.md) |

`_` leaves a name out: `for _, value in &map`, or `for _ in 0..3`.

## Ranges

`a..b` goes from `a` to `b - 1`. If `b` isn't larger than `a`, there are no rounds. The number has the type of the two ends.

```kraken body
let mut sum = 0
for i in 1..5 { sum += i }
print(sum)

let xs = ["a", "b"]
for i in 0..xs.len() { print(i, xs[i]) }
//> 10
//> 0 a
//> 1 b
```

There is no form for other steps or for going down. Use `while`, or calculate inside the loop: `let i = n - 1 - k`.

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
