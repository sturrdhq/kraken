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
| `Close` | This variant of an [enum](ref-enums.md), without the name of the enum |
| `Click(x, y)` | This variant, and gives names to its values. `_` leaves one out |
| `1`, `"yes"`, `'a'`, `true` | A value that is equal |
| `1 \| 2 \| 3` | One of several |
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

## Nothing can be missing

The arms have to cover every case. For an enum, that is every variant. For numbers and text, there has to be a `_`. So when you add a variant, the compiler shows every `when` that has to change.

```kraken error
fn main() {
    let n = 2
    when n {
        1 { print("one") }
    }
}
```

```text
error: `when` on `i64` is not exhaustive
  = help: add a `_` arm to match the rest
```

Two arms for the same value are an error too.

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
