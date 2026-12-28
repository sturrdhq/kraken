# Booleans and Characters

`bool` is true or false. `char` is one character of text.

## bool

The two values are `true` and `false`. Comparisons give a `bool`, and `if` and `while` need one. A number or a text is never true or false by itself.

```kraken body
let is_ready = 3 > 2
print(is_ready, !is_ready, is_ready && false)
//> true false false
```

```kraken error
fn main() {
    let n = 1
    if n { print("yes") }
}
```

```text
error: `if` condition must be `bool`, found `i64`
```

`&&`, `||` and `!` are on the page about [operators](ref-operators.md#logic).

## char

One Unicode character, in single quotes: `'a'`, `'é'`, `'🦀'`. It takes 4 bytes. A `u8` is one byte and something else.

```kraken body
let letter = 'k'
print(letter, letter as u32, 'a' < 'b')
for c in "hé" { print(c) }
//> k 107 true
//> h
//> é
```

## A letter as a byte

A letter that is one byte also fits where a [`u8`](ref-integers.md) is needed:

```kraken
fn number(digits: &[u8]) -> int {
    let mut n = 0
    for b in digits {
        if !b.is_digit() { break }
        n = n * 10 + (b - '0') as int
    }
    return n
}

fn main() {
    print(number("482 km"))
}
//> 482
```

That only counts for a letter that is written there. A variable `c` is still a `char`, and `c as u8` makes a number of it. A letter with more bytes doesn't fit:

```kraken body error
let b: u8 = 'é'
```

```text
error: `'é'` has 2 bytes, so it doesn't fit in a `u8`
```

## What kind of character

A `char` and a [`u8`](ref-integers.md) have these methods:

```kraken body
print('7'.is_digit(), 'é'.is_letter(), '中'.is_letter(), '\n'.is_space())
let b: u8 = 200
print(b.is_letter())
//> true true true true
//> false
```

- For a `char`, the letters and the white space of all languages count. `is_letter()` looks at one `char`, and words in some languages also have signs that aren't letters.
- For a `u8`, only the ones of ASCII count, because `é` has two bytes.

For letters and digits together, write `c.is_letter() || c.is_digit()`.

### is_digit

```api
fn is_digit(self) -> bool
```

Whether it is one of `0` to `9`.

### is_letter

```api
fn is_letter(self) -> bool
```

Whether it is a letter: of any language for a `char`, and only `a` to `z` and `A` to `Z` for a `u8`.

### is_space

```api
fn is_space(self) -> bool
```

Whether it is white space, such as a space, a tab or a new line.

## Escapes

These work in characters and in [text](ref-text.md):

| Escape | Character |
| :--- | :--- |
| `\n` | New line |
| `\r` | Carriage return |
| `\t` | Tab |
| `\\` | `\` |
| `\"`, `\'` | `"` and `'` |
| `\0` | Zero byte |
| `\u{1F980}` | The character with this number, in hexadecimal |

## char.from

```api
fn char.from(n: u32) -> char?
```

The character with a certain number, or `none` if there is no such character.

```kraken body
let letter = char.from(65) else '?'
print(letter, char.from(0xD800))
//> A none
```

The other way round is `'A' as u32`. A `u8` can become a character with [`as`](ref-conversions.md): `97u8 as char`.
