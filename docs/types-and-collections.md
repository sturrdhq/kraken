# Types and Collections

Numbers, text, lists, maps and loops: what nearly every program is made of. Each part ends with a link to all the details.

## Variables

```kraken
fn main() {
    let limit = 3
    let mut count = 0
    count += 1
    let ratio: float = 0.5
    print(limit, count, ratio)
}
//> 3 1 0.5
```

- `let` makes a variable that can't change, and `let mut` one that can.
- The compiler finds the type from the value. You can write it after a `:`.
- A line ends a statement. You only need `;` between two statements on the same line.

A value that is known before the program runs can be a `const`, outside of all functions:

```kraken
const RETRIES = 3
const PRIMES: [int; 4] = [2, 3, 5, 7]

fn main() {
    print(RETRIES, PRIMES[3])
}
//> 3 7
```

All details: [Variables and Constants](ref-variables.md)

## Numbers

Use `int` for whole numbers and `float` for all others. For special needs, there are types with a fixed size, such as `u8` for a byte. `usize` is the type of a length or a position.

```kraken
fn main() {
    let items = 7
    let price = 2.5
    let total = (items as float) * price
    print(total, total as int, items / 2, items % 2)

    let byte: u8 = 255
    print(byte.checked_add(1), byte.wrapping_add(1), u8.max)
}
//> 17.5 17 3 1
//> none 0 255
```

- Two types never mix by themselves. `as` converts between them.
- Dividing whole numbers cuts off the fraction.
- A result that is too large is a [panic](ref-panics.md) in debug builds. In release builds, it starts again at the other end. Where that could happen, use `checked_add`, which gives `none`.

All details: [Integers](ref-integers.md), [Floats](ref-floats.md), [Conversions](ref-conversions.md)

## Text

There are two types of text:

- `str` owns its text. It can grow, and it is freed together with its owner.
- `&str` only looks at text that somebody else owns. Text in quotes, such as `"hi"`, is a `&str`. [Where a `str` is needed](ref-text.md#where-a-str-is-needed), it becomes one by itself. Any other `&str` needs a `.copy()` there.

For a parameter that is only read, use `&str`. For a field that keeps the text, use `str`.

```kraken
struct User { name: str }

fn greet(name: &str) -> str { return f"Hello, {name}" }

fn main() {
    let user = User(name: "Ada")
    let mut line = greet(&user.name)
    line.push_str("!")
    print(line, line.len())

    let parts = "red, green".split(", ")
    print(parts[1].to_upper(), parts.join("+"))
}
//> Hello, Ada! 11
//> GREEN red+green
```

`f"..."` puts values into a text. After a `:` you say how: `{ratio:.2}` has two digits after the point.

For a text with several lines, use `"""`. The spaces before the closing `"""` are taken off every line:

```kraken body
let help = """
    Usage: notes <command>
      add    write a note
      list   show all notes
    """
print(help)
//> Usage: notes <command>
//>   add    write a note
//>   list   show all notes
```

`len` counts bytes, and not letters: `ü` has two. To go through the characters, use a loop: `for c in "abc"`.

All details: [Text](ref-text.md), [Text over several lines](ref-text.md#over-several-lines), [Formatted Text](ref-formatted-text.md)

## Lists

```kraken
fn main() {
    let mut scores = [10, 30]
    scores.push(40)
    scores.insert(1, 20)
    print(scores, scores.len(), scores[0])

    let last = scores.pop() else 0
    print(last, scores.contains(30), scores.get(99))
    print(scores[1..3])
}
//> [10, 20, 30, 40] 4 10
//> 40 true none
//> [20, 30]
```

- All items have the same type. The type of a list of `int` is `[int]`.
- `scores[99]` would be a panic. `scores.get(99)` gives `none`.
- An empty list needs its type: `let mut names: [str] = []`.

A function that reads a list takes a `&[int]`. It also accepts a part of a list, and a fixed array:

```kraken
fn sum(numbers: &[int]) -> int {
    let mut total = 0
    for n in numbers { total += n }
    return total
}

fn main() {
    let list = [1, 2, 3, 4]
    let fixed: [int; 2] = [10, 20]
    print(sum(&list), sum(list[1..3]), sum(&fixed))
}
//> 10 5 30
```

A fixed array, such as `[int; 2]`, always has the same length and needs no memory of its own.

All details: [Lists](ref-lists.md), [Parts of Lists](ref-list-parts.md), [Fixed Arrays](ref-arrays.md). To sort a list, see [`std/collections`](std-collections.md#sort-and-search).

## Maps

A map finds a value by its key.

```kraken
fn main() {
    let mut ages: [str: int] = [:]
    ages["Ada"] = 36
    ages["Grace"] = 85

    print(ages["Ada"], ages.contains("Alan"))
    print(ages.get("Alan").copy() else 0)
    print(ages.remove("Ada") else 0, ages.len())
}
//> 36 false
//> 0
//> 36 1
```

- `ages["Alan"]` would be a panic, because there is no such key. `get` gives `none`.
- A map has no order, and it is different in every run. For keys in order, use a [`BTreeMap`](std-collections.md#btreemap).

All details: [Maps](ref-maps.md)

## If

```kraken
fn main() {
    let score = 92
    if score > 90 {
        print("great")
    } else {
        print("good")
    }

    let grade = if score > 90 { "A" } else { "B" }
    print(grade, score >= 50 ? "passed" : "failed")
}
//> great
//> A passed
```

An `if` can also give a value. For short ones, there is `a ? b : c`.

All details: [If](ref-if.md)

## Loops

```kraken
fn main() {
    for i in 0..3 { print(i) }

    let mut prices = [10, 20]
    for price in &mut prices { *price += 1 }
    print(prices)

    let mut n = 100
    while n > 10 { n /= 2 }
    print(n)
}
//> 0
//> 1
//> 2
//> [11, 21]
//> 6
```

| Loop | Goes over |
| :--- | :--- |
| `for i in 0..n` | The numbers from 0 to `n - 1` |
| `for x in &list` | The items, to read them |
| `for x in &mut list` | The items, to change them |
| `for i, x in list` | The number of each item, from 0, and the item |
| `for k, v in &map` | The keys and values |
| `for c in text` | The characters |
| `while a > b` | As long as something is true |

You can't add to a list or take something out of it while a loop goes over it. The compiler says so.

All details: [Loops](ref-loops.md)

## Look at a value

`print` can show every value, also lists, maps and your own types. That helps to find mistakes.

```kraken
struct Player { name: str, health: int }

fn main() {
    let players = [Player(name: "Kai", health: 100)]
    print(players)
}
//> [Player(name: "Kai", health: 100)]
```

## Next

[Structs and Enums](structs-enums-and-recursion.md): types of your own.
