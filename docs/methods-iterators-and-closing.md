# Methods, Iterators and Closing

Functions that belong to a type stand inside it. A trait gives the same function to different types. And three names have a special meaning: `equals`, `next` and `close`.

## Methods

The first parameter says what a method does with the value:

| First parameter | The method can |
| :--- | :--- |
| `&self` | Look at it |
| `&mut self` | Change it |
| `self` | Take it |
| None | It belongs to the type, such as `Counter.new()` |

```kraken
struct Counter {
    name: str
    value: int

    fn new(name: &str) -> Counter { return Counter(name: name.copy(), value: 0) }

    fn add(&mut self, n: int) { self.value += n }

    fn text(&self) -> str { return f"{self.name}: {self.value}" }
}

fn main() {
    let mut visits = Counter.new("visits")
    visits.add(3)
    visits.add(4)
    print(visits.text())
}
//> visits: 7
```

Enums can have methods too. You write `visits.add(3)`, and the borrow happens by itself.

All details: [Methods](ref-methods.md)

## The same function for different types

A `trait` is a list of functions, and each `impl` has the code for one type. Here, `[T: Priced]` says that `total` works with every type that has the trait:

```kraken
trait Priced {
    fn price(&self) -> int
}

struct Book { pages: int }

struct Ticket { zone: int }

impl Priced for Book {
    fn price(&self) -> int { return 5 + self.pages / 50 }
}

impl Priced for Ticket {
    fn price(&self) -> int { return 2 * self.zone }
}

fn total[T: Priced](items: &[T]) -> int {
    let mut sum = 0
    for item in items { sum += item.price() }
    return sum
}

fn main() {
    print(total(&[Book(pages: 200), Book(pages: 100)]))
    print(total(&[Ticket(zone: 3)]))
}
//> 16
//> 6
```

An `impl` stands outside of the type, so it can also be for a type that you didn't write, such as `int` or `str`. A function in a trait can have [code](ref-traits.md#functions-with-code), and then every type gets it.

All details: [Traits](ref-traits.md)

## Your own ==

`==` compares all fields. If that is wrong for a type, write a method called `equals`. Here, only the number counts:

```kraken
struct Tag {
    id: int
    note: str

    fn equals(&self, other: &Tag) -> bool { return self.id == other.id }
}

fn main() {
    let tags = [Tag(id: 7, note: "first")]
    let same = Tag(id: 7, note: "other")
    print(tags[0] == same, tags.contains(&same))
}
//> true true
```

As the key of a map, a type can say what counts too, with [`impl Hashable`](ref-traits.md#hashable).

## Your own for loop

A type with a method called `next` works in a `for` loop. It gives the next value, or `none` at the end:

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
    for n in Countdown(n: 3) { print(n) }
}
//> 3
//> 2
//> 1
```

All details: [Iterators](ref-iterators.md)

## Clean up at the end

A method called `auto fn close` runs by itself when a value goes away. Use it for everything that has to be given back, such as a file or a lock:

```kraken
struct Step {
    name: str

    auto fn close(self) { print("end of", self.name) }
}

fn work(fast: bool) {
    let _all = Step(name: "work")
    if fast { return }
    let _slow = Step(name: "slow part")
    print("working")
}

fn main() {
    work(true)
    work(false)
}
//> end of work
//> working
//> end of slow part
//> end of work
```

- It also runs after a `return`, `fail` or `break`, so you can't forget it.
- The newest value closes first.
- `step.close()` closes earlier.
- A value like this can't be copied, because it would then close twice.
- After a [panic](ref-panics.md) in a program without `catch_panic`, nothing closes any more.

The files, sockets and databases of the library already do this.

All details: [Automatic Closing](ref-closing.md)

## Next

[Generics](generics.md): code that works with any type.
