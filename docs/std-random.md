# std/random

Random numbers for games, tests and simulations.

## Example

```kraken
import "std/random"

fn main() {
    let dice = random.int(1, 6)
    print(dice >= 1 && dice <= 6)

    let mut cards = [1, 2, 3, 4, 5]
    random.shuffle(&mut cards)
    print(cards.len())

    let names = ["Ada", "Grace", "Linus"]
    let winner = random.pick(&names) else { return }
    print(names.contains(winner))
}
//> true
//> 5
//> true
```

- Both ends of [`int`](#int) can come up, so `random.int(1, 6)` is a dice.
- [`float`](#float) gives a number from 0 up to 1. So `if random.float() < 0.3` is true in about 3 of 10 cases.
- [`pick`](#pick) gives `none` for an empty list.

## The same numbers each time

The numbers are different in each run. For a test that needs the same ones, make a [`Random`](#random) with a seed. It has the same functions:

```kraken
import { Random } from "std/random"

fn main() {
    let mut one = Random.with_seed(42)
    let mut two = Random.with_seed(42)
    print(one.int(1, 1000) == two.int(1, 1000))
    print(one.shuffled([1, 2, 3]) == two.shuffled([1, 2, 3]))
}
//> true
//> true
```

The same seed gives the same numbers on every computer. A new version of Kraken can give other ones, so don't store them for good.

## Not for secrets

Somebody who knows a few of these numbers can work out the next ones. For passwords, keys and tokens, use [`os.random_bytes`](std-os.md#random_bytes).

## Reference

Everything in `std/random`:

| Name | What it is |
| :--- | :--- |
| [`int`](#int) | A whole number from `low` to `high`. |
| [`float`](#float) | A number from 0 up to 1. |
| [`bool`](#bool) | `true` or `false`, each in half of the cases. |
| [`shuffle`](#shuffle) | Puts the items of a list in a random order. |
| [`shuffled`](#shuffled) | Gives a list back in a random order: `let cards = random.shuffled([1, 2, 3])`. |
| [`pick`](#pick) | One of the items, or `none` if there are none. |
| [`Random`](#random) | Makes random numbers. |

## Functions

### int

```api
fn int[T](low: T, high: T) -> T
```

A whole number from `low` to `high`. Both can come up, so `random.int(1, 6)` is a dice.

It works with every type of whole numbers. If `low` is above `high`, that is a panic.

### float

```api
fn float() -> float
```

A number from 0 up to 1. It can be 0, but not 1.

### bool

```api
fn bool() -> bool
```

`true` or `false`, each in half of the cases.

### shuffle

```api
fn shuffle[T](items: &mut [T])
```

Puts the items of a list in a random order.

### shuffled

```api
fn shuffled[T](items: [T]) -> [T]
```

Gives a list back in a random order: `let cards = random.shuffled([1, 2, 3])`.

### pick

```api
fn pick[T](items: &[T]) -> &T?
```

One of the items, or `none` if there are none.

## Random

```api
struct Random
```

Makes random numbers. `Random.with_seed(42)` gives the same ones in each run.

The functions of the module do the same without a `Random`.

### Random.new

```api
fn new() -> Random
```

Starts somewhere else in each run, as the functions of the module do.

### Random.with_seed

```api
fn with_seed(seed: u64) -> Random
```

Two with the same seed give the same numbers, on every computer. A new version of Kraken can give other ones.

### Random.int

```api
fn int[T](&mut self, low: T, high: T) -> T from low, high
```

A whole number from `low` to `high`. Both can come up, so `int(1, 6)` is a dice.

It works with every type of whole numbers. If `low` is above `high`, that is a panic.

### Random.float

```api
fn float(&mut self) -> float
```

A number from 0 up to 1. It can be 0, but not 1.

### Random.bool

```api
fn bool(&mut self) -> bool
```

`true` or `false`, each in half of the cases.

### Random.shuffle

```api
fn shuffle[T](&mut self, items: &mut [T])
```

Puts the items of a list in a random order.

### Random.shuffled

```api
fn shuffled[T](&mut self, items: [T]) -> [T] from items
```

Gives a list back in a random order: `let cards = dice.shuffled([1, 2, 3])`.

### Random.pick

```api
fn pick[T](&mut self, items: &[T]) -> &T? from items
```

One of the items, or `none` if there are none.
