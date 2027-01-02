# Operators

Every operator, what it works on, and which one goes first.

## Which goes first

From the ones that hold together most tightly to the ones that do so least. Operators in the same row go from left to right, except for `? :`, which goes from right to left.

| | Operators | Name |
| ---: | :--- | :--- |
| 1 | `f(x)` `xs[i]` `a.b` | call, index, field |
| 2 | `-x` `!x` `~x` `*p` `&x` `&mut x` `try x` | before a value |
| 3 | `as` | conversion |
| 4 | `*` `/` `%` | multiply, divide, remainder |
| 5 | `+` `-` | add, subtract |
| 6 | `<<` `>>` | shift |
| 7 | `&` | bits: and |
| 8 | `^` | bits: either, but not both |
| 9 | `\|` | bits: or |
| 10 | `==` `!=` `<` `<=` `>` `>=` | compare |
| 11 | `&&` | and |
| 12 | `\|\|` | or |
| 13 | `..` `..=` | range |
| 14 | `? :` | one of two values |
| 15 | `else` | a value instead of `none` or an error |

```kraken body
print(1 + 2 * 3, (1 + 2) * 3)
print(6 & 3 == 2)          // the same as (6 & 3) == 2
print(-3 as u8 == 253)     // the same as ((-3) as u8) == 253
//> 7 9
//> true
//> true
```

`=` and `+=` are statements and not operators, so they have no value: `if (a = b)` is an error.

## Arithmetic

`+` `-` `*` `/` `%` work on two numbers of the same type and give that type. Numbers of different types [never mix](ref-conversions.md) by themselves.

- `/` on integers drops the part after the point: `-7 / 2` is `-3`.
- `%` has the sign of the left side: `-7 % 3` is `-1`. It works for floats too, and is always exact.
- Dividing an integer by zero is a [panic](ref-panics.md). For a float it gives `inf` or `nan`.
- When the result of an integer operation doesn't fit, see [Overflow](ref-integers.md#overflow).

`+` doesn't join text. Use [formatted text](ref-formatted-text.md), [`push_str`](ref-text.md#push_str) or [`join`](ref-lists.md#join).

```kraken body
print(7 / 2, -7 / 2, -7 % 3)
print(7.0 / 2.0, -7.5 % 2.0, 1.0 / 0.0)
//> 3 -3 -1
//> 3.5 -1.5 inf
```

## Comparison

`==` `!=` `<` `<=` `>` `>=` give a `bool`.

- `==` compares the content: every field of a struct, every item of a list, every entry of a map. A type can have [its own rule](ref-methods.md#equals).
- `<` and the others work on numbers, characters and text. Text is compared byte by byte.
- `str` and `&str` can be compared with each other: `name == "Ada"`.
- Two pointers are equal if their values are: `&a == &b` gives the same as `a == b`. That also goes for pointers in a list, a struct or a map. [`same_place`](ref-built-in-functions.md#same_place) asks if two pointers lead to the same place in memory.
- `nan` isn't equal to anything, also not to itself. Use [`is_nan`](ref-floats.md#is_nan).

```kraken
struct Point { x: int, y: int }

fn main() {
    let a = Point(x: 1, y: 2)
    let b = Point(x: 1, y: 2)
    let pa = &a
    let pb = &b
    print(a == b, pa == pb, same_place(pa, pb), same_place(pa, pa))
}
//> true true false true
```

## Logic

`&&` is true if both sides are, `||` if at least one is, and `!` turns a `bool` around. The right side only runs if the left side doesn't already decide the result.

```kraken body
let xs: [int] = []
print(xs.len() > 0 && xs[0] == 1)   // `xs[0]` never runs
//> false
```

## Bits

`&` `|` `^` `<<` `>>` and `~` work on integers. `>>` keeps the sign of a signed number. For a shift by as many bits as the type has or more, see [Overflow](ref-integers.md#overflow). To count bits, a number has [`count_ones`](ref-integers.md#count_ones), `leading_zeros` and `trailing_zeros`.

```kraken body
print(6 & 3, 6 | 3, 6 ^ 3, ~5)
print(1 << 4, -16 >> 2)
//> 2 7 5 -6
//> 16 -4
```

## One of two values

`condition ? a : b` gives `a` if the condition is true and `b` if not. Only that one runs. Both need the same type.

```kraken body
let n = 1
print(n == 1 ? "file" : "files")
//> file
```

## Assignment

`=` gives a variable, field or item a new value. `+=` `-=` `*=` `/=` `%=` `&=` `|=` `^=` `<<=` `>>=` calculate with the old one. The left side has to be something that [can change](ref-variables.md#let-mut).

```kraken body
let mut n = 10
n += 5
n %= 4
print(n)
//> 3
```

## Pointers

| Form | What it gives |
| :--- | :--- |
| `&x` | A pointer to read `x`, see [Borrowing](ref-borrowing.md) |
| `&mut x` | A pointer to change `x` |
| `*p` | What `p` points at |

`.` goes through a pointer by itself, so `p.name` works and `(*p).name` isn't needed.

## Range

`a..b` is every whole number from `a` up to `b`, without `b`. It is used in a [`for` loop](ref-loops.md#ranges) and for a [part of a list](ref-list-parts.md) or [of a text](ref-text.md#parts-of-a-text), where one end or both can be left out.
