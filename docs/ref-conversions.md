# Conversions

Numbers of different types never mix by themselves. `value as Type` converts one.

## as

```kraken body
let small: u8 = 200
let big = small as int + 1000
print(big, 7 as float / 2.0, 3.99 as int)
//> 1200 3.5 3
```

```kraken error
fn main() {
    let a: u8 = 1
    let b: int = 2
    print(a + b)
}
```

```text
error: cannot apply `+` to `u8` and `int`
  = help: numbers of different types never mix by themselves, so convert it with `as int`:
              print(a as int + b)
```

## What each conversion does

| From | To | Result |
| :--- | :--- | :--- |
| integer | larger integer | The same number |
| integer | smaller integer | Only the lower bits: `300 as u8` is `44` |
| signed | unsigned | The same bits: `-1 as u8` is `255` |
| integer | float | The nearest float |
| float | integer | Without the part after the point. A number that is too large gives the largest one, and `nan` gives `0` |
| `f64` | `f32` | The nearest one |
| `char` | integer | The number of the character: `'a' as u32` is `97` |
| `u8` | `char` | The character with that number. The other way round, a letter in quotes [fits a `u8`](ref-bool-and-char.md#a-letter-as-a-byte) without `as` |
| `bool` | integer | `1` or `0` |

```kraken body
print(300 as u8, -1 as u8, -3.99 as int)
print(1e30 as int == int.max, float.nan as int)
print('a' as u32, 97u8 as char, true as int)
//> 44 255 -3
//> true 0
//> 97 a 1
```

## Conversions that can fail

`as` never fails, so it can lose something without a word. When that matters, check first, for example with `n <= u8.max as int`.

| To convert | Use |
| :--- | :--- |
| Text to a number | [`parse_int`](ref-text.md#parse_int), [`parse_float`](ref-text.md#parse_float) |
| A number to text | [`f"{n}"`](ref-formatted-text.md) |
| A `u32` to a `char` | [`char.from`](ref-bool-and-char.md#charfrom) |
| Bytes to text | [`data.text()`](ref-bytes.md#text-1) looks at them without a copy. [`str.from_utf8`](ref-text.md#strfrom_utf8) copies them, or takes over a list that you own |
| Text to bytes | [`bytes`](ref-text.md#bytes) |
| `&str` to `str` | `text.copy()` or [`str(text)`](ref-built-in-functions.md#str). Only text in quotes [needs nothing](ref-text.md#where-a-str-is-needed) |

## Literals

A literal has no fixed type yet, so it needs no conversion: `let a: u8 = 5` and `size + 1` work. See [Literals](ref-integers.md#literals).
