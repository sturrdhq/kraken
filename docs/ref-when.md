# When

`when` compares a value with several patterns and runs the code of the one that fits.

## Syntax

```kraken
enum Event {
    Key(char)
    Click(x: int, y: int)
    Close
}

fn main() {
    for event in [Event.Key('q'), Event.Click(3, 4), Event.Close] {
        when event {
            Key(c) { print("key", c) }
            Click(x, y) { print("click", x, y) }
            Close { print("bye") }
        }
    }
}
//> key q
//> click 3 4
//> bye
```

Each arm is a pattern and a block. Only one arm runs, and there is no `break`.

## Patterns

| Pattern | Fits |
| :--- | :--- |
| `Close` | This variant of an [enum](ref-enums.md). The name of the enum isn't needed |
| `Click(x, y)` | This variant, and gives names to its values. `_` leaves one out |
| `1`, `"yes"`, `'a'`, `true` | A value that is equal |
| `LEFT`, `keys.LEFT` | The value of a [constant](#constants) |
| `1 \| 2 \| 3` | One of several |
| `'a'..='z'`, `200..300` | A range of whole numbers or letters. `..=` has its end in it, and `..` hasn't |
| `none` | An [optional](ref-optionals.md) without a value |
| `_` | Everything else. Put it last, because nothing after it can run |

```kraken body
for n in [0, 2, 9] {
    let size = when n {
        0 { "none" }
        1 | 2 | 3 { "few" }
        _ { "many" }
    }
    print(size)
}
//> none
//> few
//> many
```

Ranges and single values can stand in one arm:

```kraken
fn kind(b: u8) -> &str {
    return when b {
        '0'..='9' { "digit" }
        'a'..='z' | 'A'..='Z' { "letter" }
        ' ' | '\n' { "space" }
        128..=255 { "part of a longer character" }
        _ { "sign" }
    }
}

fn main() {
    for b in "a1 é+".bytes() { print(kind(b)) }
}
//> letter
//> digit
//> space
//> part of a longer character
//> part of a longer character
//> sign
```

If two ranges overlap, the first arm that fits is used. An arm that can never run is an error. Between two letters, only `..=` is allowed, because `'a'..'z'` would leave out the `z`.

Text works in the same way, also a `str` in a variable or a list. `when` only reads it, so there is no `&` to write, and you can use the text afterwards:

```kraken
fn answer(method: str) -> str {
    let code = when method {
        "GET" | "HEAD" { 200 }
        "POST" { 201 }
        _ { 405 }
    }
    return f"{method}: {code}"
}

fn main() {
    print(answer("GET"))
    print(answer("PUT"))
}
//> GET: 200
//> PUT: 405
```

Pointers and optionals make no difference: `5` also fits an `int?` or a `&int` with a 5 in it, and `"yes"` a `str?`. `none` is there for no value:

```kraken
fn meaning(answer: str?) -> &str {
    return when answer {
        "yes" | "y" { "go on" }
        none { "no answer" }
        _ { "stop" }
    }
}

fn main() {
    print(meaning("y"), meaning(none), meaning("never"))
}
//> go on no answer stop
```

A `bool` is complete with `true` and `false`, and a `bool?` with `none` as well.

If several variants stand in one arm, each side needs the same names with the same types: `Opened(n) | Closed(n) { n }`.

## Constants

A [constant](ref-variables.md#const) can be an arm too, also one of another module, `keys.LEFT`, or one [from a C header](ref-c.md#constants):

```kraken
const LEFT = 37
const RIGHT = 39

fn step(key: int) -> int {
    return when key {
        LEFT { -1 }
        RIGHT { 1 }
        _ { 0 }
    }
}

fn main() {
    print(step(37), step(39), step(13))
}
//> -1 1 0
```

A name in an arm never makes a new variable. If there is no constant with this name, that is an error:

```kraken error
const LEFT = 37

fn main() {
    when 37 {
        LEFTT { print("left") }
        _ {}
    }
}
```

```text
error: cannot find constant `LEFTT`
  = help: did you mean `LEFT`?
```

## Nothing can be missing

The arms have to cover every case. For an enum, that is every variant. For numbers and text, there has to be a `_`, unless the ranges have every value of the type, such as `0..=127` and `128..=255` for a `u8`. So when you add a variant, the compiler shows every `when` that has to change.

```kraken error
fn main() {
    let n = 2
    when n {
        1 { print("one") }
    }
}
```

```text
error: `when` on `int` is not exhaustive
  = help: add a `_` arm to match the rest
```

Two arms for the same value are an error too, also if they are two constants with one value.

## As a value

A `when` can give a value: the last line of the arm that runs. All arms need the same type.

```kraken body
let day = 6
let kind = when day {
    6 | 7 { "weekend" }
    _ { "work" }
}
print(kind)
//> weekend
```

## Pointers

| Form | The names in a pattern are |
| :--- | :--- |
| `when value` | The values themselves, moved out of it if it is a new value or a variable |
| `when &value` | Pointers to read them |
| `when &mut value` | Pointers to change them |

If `value` is already a pointer, such as a `&Shape` parameter or `self`, write `when value`. Numbers and other small values are copied.

```kraken
enum Answer { Text(str), Empty }

fn length(answer: &Answer) -> usize {
    return when answer {
        Text(text) { text.len() }
        Empty { 0 }
    }
}

fn main() {
    let mut answer = Answer.Text("yes")
    when &mut answer {
        Text(text) { text.push('!') }
        Empty {}
    }
    print(length(&answer))
}
//> 4
```
