# Parts of Lists

`&[T]` looks at a list, a fixed array or a part of one, without copying it.

## Syntax

`xs[a..b]` has the items from position `a` up to `b`, without `b`. `xs[a..=b]` has the item at `b` too, and `xs[a..]`, `xs[..b]` and `xs[..]` leave out an end. The result is already a pointer, so there is no `&` before it.

```kraken body
let xs = [1, 2, 3, 4]
print(xs[1..3], xs[1..=3], xs[2..], xs[..1])
//> [2, 3] [2, 3, 4] [3, 4] [1]
```

A range outside the list is a [panic](ref-panics.md). [`xs.slice(a, b)`](ref-lists.md#slice) gives `none` instead.

To take a part out of the list, use [`xs.remove_range(a, b)`](ref-lists.md#remove_range).

## As a parameter

A function that only reads a list should take a `&[T]`. Then all of these fit:

```kraken
fn spread(xs: &[int]) -> int {
    return (xs.max() else 0) - (xs.min() else 0)
}

fn main() {
    let list = [1, 2, 3, 4]
    let fixed: [int; 2] = [10, 20]
    print(spread(&list), spread(&fixed), spread(list[1..3]))
}
//> 3 10 1
```

Both sides of `? :`, or the blocks of an `if`, can give different ones: `let xs: &[int] = found ? &fixed : list[1..]`.

A `&[T]` is a pointer and a length. Making one costs nothing, and a loop over it is as fast as one over the list.

## What it can do

It has `[i]`, `==`, `for` loops, and the methods of a list that only read: [`len`](ref-lists.md#len), [`is_empty`](ref-lists.md#is_empty), [`get`](ref-lists.md#get), [`first`](ref-lists.md#first), [`last`](ref-lists.md#last), [`sum`](ref-lists.md#sum), [`min`](ref-lists.md#min), [`max`](ref-lists.md#max), [`slice`](ref-lists.md#slice), [`contains`](ref-lists.md#contains), [`index_of`](ref-lists.md#index_of) and [`copy`](ref-lists.md#copy), which gives a list.

`==` between two of them compares the items.

## Limits

- **It can only be read.** There is no `&mut xs[a..b]`. To change a list, pass the whole list as a `&mut [T]`, and the positions.
- **The list stays borrowed** while the part is in use, so it can't grow in between:

```kraken error
fn main() {
    let mut xs = [1, 2, 3]
    let rest = xs[1..]
    xs.push(4)
    print(rest)
}
```

```text
error: cannot push into `xs` while it is borrowed
  = help: finish using `rest` before calling `xs.push`
```

See [Borrowing](ref-borrowing.md) for how to solve this.
