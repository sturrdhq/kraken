# Syntax

How the text of a program is put together: comments, statements, line breaks and names.

## A program

A program is a file that ends in `.kr` and has a function `main`. At the top level there can be imports, constants, structs, enums, functions, tests and `extern "C"` blocks, in any order. Only imports have to come first.

```kraken
import "std/clock"

const LIMIT = 3

fn main() {
    print(LIMIT, clock.now_ms() > 0)
}
//> 3 true
```

A function or type can be used before the line that declares it.

## Comments

| Form | Meaning |
| :--- | :--- |
| `// text` | A comment up to the end of the line |
| `/* text */` | A comment over any number of lines. One can be inside another |
| `/// text` | Describes the function, type, field or method below it. Editors show it. In a library, its [examples](libraries.md#examples-in-comments) are tested |

```kraken
/// Adds the tax to a price.
fn with_tax(price: float) -> float {
    return price * 1.2 // 20 percent
}

/* This is a comment. /* So is this. */ And this. */
fn main() {
    print(with_tax(10.0))
}
//> 12
```

## Statements

A statement ends at the end of its line. A `;` also ends one, which is only needed to put two on the same line.

```kraken body
let a = 1; let b = 2
print(a + b)
//> 3
```

## Line breaks

A statement can go on in the next line in these places:

- inside `( )` and `[ ]`
- after an operator such as `+` or `&&`
- before a `.`, so that a chain of calls can have one call on each line

```kraken body
let total = 1 +
    2
let name = "  Ada Lovelace  "
    .trim()
    .to_upper()
print(total, name)
//> 3 ADA LOVELACE
```

At the start of a line, an operator doesn't go on with the line before. The line is then a value of its own that nothing uses, and that is an [error](ref-compiler-errors.md#unused-value). So put the operator at the end:

```kraken body error
let total = 1
    - 2
print(total)
```

```text
error: this line does nothing
  = help: to go on with the line before, put the `-` at its end:
              let total = 1 -
                  2
```

It's the same for a condition:

```kraken error
fn may_enter(age: int, name: &str) -> bool {
    if age > 18
        || name == "Ada" {
        return true
    }
    return false
}

fn main() { print(may_enter(20, "Bo")) }
```

```text
error: the condition ends on the line before the `||`
  = help: to go on with the line before, put the `||` at its end:
              if age > 18 ||
                  name == "Ada" {
```

## Lines that do nothing

A line that is only a value has to be used. `count == 1`, `x + 1` or a name on a line of its own is an error, because it does nothing. A call is fine, also with `try`, `else` or `? :` around it:

```kraken
fn log(text: &str) -> int {
    print(text)
    return text.len() as int
}

fn main() {
    log("start")
    let count = "12".parse_int() else 0
    count > 10 ? log("many") : log("few")
}
//> start
//> many
```

The last line of a block that gives a value, such as in an [`if`](ref-if.md), is its result. A function needs a `return` for that, and so does a [closure](ref-closures.md) with `{ }`.

## Blocks

Code between `{` and `}` is a block. A variable exists until the end of the block it is in, and then its value is [freed](ref-ownership.md).

```kraken body
{
    let inside = 1
    print(inside)
}
//> 1
```

## Names

A name starts with a letter from `a` to `z` or `A` to `Z`, or with `_`. After that it can also have digits. A [keyword](ref-keywords.md) can't be a name.

| Kind | Style |
| :--- | :--- |
| Variables, functions, methods, fields, modules | `snake_case` |
| Structs, enums and variants | `PascalCase` |
| Constants | `UPPER_CASE` |

The compiler accepts other styles, and [`kraken lint`](tool-lint.md#naming) points them out. A name that starts with `_` is for something that isn't used, so there is no warning for it. `_` alone is not a name: `let _ = f()` says that the result isn't needed.

## Invisible characters

A character that nobody can see, such as a no-break space, is an error outside comments and texts. Marks that turn the direction of text, such as U+202E, are an error there too, because the code could look different from what it does. In a text, write `\u{202E}`. `kraken lint --fix` repairs both.
