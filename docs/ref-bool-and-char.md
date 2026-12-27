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
