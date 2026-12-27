# Iterators

Any type with a method `next` works in a `for` loop.

## Syntax

`fn next(&mut self) -> T?` gives the next value, and `none` at the end.

```kraken
struct Countdown {
    n: int

    fn next(&mut self) -> int? {
        if self.n == 0 { return none }
        self.n -= 1
        return self.n + 1
    }
}

fn main() {
    for x in Countdown(n: 3) { print(x) }
}
//> 3
//> 2
//> 1
```

There is nothing else to declare. The loop is short for this:

```kraken
struct Countdown {
    n: int

    fn next(&mut self) -> int? {
        if self.n == 0 { return none }
        self.n -= 1
        return self.n + 1
    }
}

fn main() {
    let mut it = Countdown(n: 2)
    while true {
        let x = it.next() else { break }
        print(x)
    }
}
//> 2
//> 1
```

## Rules

- `next` has no other parameters and can't [fail](ref-errors.md). For one that fails, write the `while` loop with a `try`.
- `for x in walk` moves the iterator into the loop, and frees it at the end. `for x in &mut walk` borrows it, so it can go on later. `for x in &walk` is an error, because `next` changes it.
- In another [module](ref-modules.md), `next` has to be `pub`.

## Values that point into something

If `next` gives pointers, a [`from`](ref-from.md) says what they point into. Without it they point into the iterator, and each one has to be done with before the next round.

```kraken
struct Words {
    text: &str
    at: usize

    fn next(&mut self) -> &str? from self.text {
        if self.at >= self.text.len() { return none }
        let rest = self.text[self.at..]
        let end = rest.find(" ") else rest.len()
        self.at += end + 1
        return rest[..end]
    }
}

fn main() {
    let mut kept: [&str] = []
    for word in Words(text: "one two three", at: 0) { kept.push(word) }
    print(kept)
}
//> ["one", "two", "three"]
```

## In the library

[`Deque.iter`](std-collections.md#dequeiter), [`Set.iter`](std-collections.md#setiter), [`Pool.iter`](std-collections.md#pooliter) and [`BTreeMap.iter`](std-collections.md#btreeiter) give iterators. For a map of your own, see [`next_key`](ref-maps.md#next_key).
