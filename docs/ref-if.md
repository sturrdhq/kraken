# If

`if` runs code only when something is true.

## Syntax

```kraken body
let score = 72
if score >= 90 {
    print("gold")
} else if score >= 50 {
    print("silver")
} else {
    print("none")
}
//> silver
```

The condition has to be a [`bool`](ref-bool-and-char.md#bool). It needs no parentheses, and the `{ }` can't be left out.

## As a value

An `if` can give a value: the last line of the block that runs. It needs an `else`, and all blocks need the same type.

```kraken body
let score = 72
let medal = if score >= 90 { "gold" } else { "silver" }
print(medal)
//> silver
```

If one block gives text in quotes and another one [formatted text](ref-formatted-text.md), the value is a `str`: `if n == 0 { "none" } else { f"{n} left" }`. It's the same with [`when`](ref-when.md#as-a-value).

For something short, there is `condition ? a : b`:

```kraken body
let n = 3
print(n == 1 ? "file" : "files")
//> files
```

A block can also leave with `return`, `break`, `continue` or `fail`. Then it needs no value.

## if let

`if let x = value { ... }` runs the block if an [optional](ref-optionals.md) has a value, and calls it `x`. For `none`, the part after `else` runs.

```kraken body
let ages = ["Ada": 36]
if let age = ages.get("Ada") {
    print("she is", age)
} else {
    print("unknown")
}
//> she is 36
```

- `x` only exists in the first block.
- A new value moves into `x`. A field such as `user.address` stays where it is, and `x` is a pointer to what is in it. For a pointer that can change it, write `if let x = &mut user.address { ... }`.
- A pointer to a number stays a pointer. With a type, `x` is [a number of its own](ref-borrowing.md#a-pointer-to-a-number): `if let age: int = ages.get("Ada") { ... }`.
- `if let x = o` moves the value out of the variable `o`, but only if there is one.

## if let with a call that can fail

For a call that can [fail](ref-errors.md), name the error after `else`:

```kraken
fn load(name: &str) -> str fails str {
    if name == "" { fail "no name" }
    return f"the text of {name}"
}

fn main() {
    for name in ["notes.txt", ""] {
        if let text = load(name) {
            print(text)
        } else err {
            print("not loaded:", err)
        }
    }
}
//> the text of notes.txt
//> not loaded: no name
```

If the call works, only the first block runs. If it fails, only the block after `else` runs. Then the program goes on after both.

- `text` only exists in the first block, and `err` only in the second one.
- If the reason doesn't matter, write `else _ { ... }`.
- The `else` can't be left out, so no error is lost by accident.
- It can give a value too: `let size = if let text = load(name) { text.len() } else _ { 0 }`.
- To pass the error on to the caller, use [`try`](ref-errors.md#try) instead.

If the rest of the function needs the value, [`let text = load(name) else err { ... }`](ref-errors.md#else) is shorter.

## if let with a condition

`if let x = value; condition { ... }` makes a variable only for this `if`. The variable can be used in the condition, in the block and after `else`.

```kraken body
let words = ["one", "two", "three"]
if let n = words.len(); n > 5 {
    print("many:", n)
} else {
    print("few:", n)
}
//> few: 3
```

Both forms can follow each other, and both can be used as a value:

```kraken body
let text = "42"
let size = if let n = text.parse_int() { n } else if let len = text.len() as int; len > 5 { len } else { 0 }
print(size)
//> 42
```

A variable can be `let mut` and can have a type: `if let n: u8 = 250; n > 100 { ... }`.
