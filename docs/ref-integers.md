# Integers

Whole numbers. `int` is the usual one, and there are eleven others for a certain size.

## Types

| Signed | Unsigned | Bits | Largest value (signed, unsigned) |
| :--- | :--- | ---: | :--- |
| `i8` | `u8` | 8 | 127, 255 |
| `i16` | `u16` | 16 | 32 767, 65 535 |
| `i32` | `u32` | 32 | about 2.1 and 4.3 billion |
| `i64`, `int` | `u64` | 64 | about 9.2 and 18.4 × 10¹⁸ |
| `i128` | `u128` | 128 | about 1.7 and 3.4 × 10³⁸ |
| `isize` | `usize` | 64 | as `i64` and `u64` |

- `int` is another name for `i64`.
- `usize` is the type of every length and position: `xs.len()` gives one. An index can have any integer type.
- `u8.max` and `i32.min` are the largest and smallest value of a type.

```kraken body
print(u8.max, i8.min, int.max)
//> 255 -128 9223372036854775807
```

## Literals

| Form | Example |
| :--- | :--- |
| Decimal | `1000000`, `1_000_000` |
| Hexadecimal | `0xFF` |
| Binary | `0b1010_0101` |
| Octal | `0o755` |
| With a type | `255u8`, `100i32` |

A literal without a type takes the one that fits where it stands, and is an `int` if nothing decides. In `n + 1`, the `1` has the type of `n`.

```kraken body
let small: u8 = 0xFF
let n = 10usize
print(small, n + 1, 0b101, 1_000)
//> 255 11 5 1000
```

```kraken error
fn main() {
    let small: u8 = 256
}
```

```text
error: integer literal `256` does not fit in `u8`
```

## Overflow

When the result of `+`, `-`, `*` or `-x` doesn't fit in the type:

| Build | What happens |
| :--- | :--- |
| `--debug`, and tests | [Panic](ref-panics.md) |
| `--release`, which is the default of `build` and `run` | The number wraps around: `255u8 + 1` is `0` |
| `--overflow=check` | Panic, also with `--release` |
| `--overflow=wrap` | Wraps around, also with `--debug` |

The same goes for a shift by a negative number or by as many bits as the type has. A division by zero and `int.min / -1` are a panic in every build. In a [constant](ref-variables.md#const), all of these are errors when the program is built.

To choose for one calculation, use `checked_add`, `wrapping_add` or `saturating_add` and the methods like them. They do the same in every build.

## Methods

### min

```api
fn min(self, other: T) -> T
```

The smaller one of two numbers.

### max

```api
fn max(self, other: T) -> T
```

The larger one of two numbers.

### clamp

```api
fn clamp(self, low: T, high: T) -> T
```

The number itself, or `low` if it is smaller, or `high` if it is larger. A panic if `low` is above `high`.

```kraken body
let speed = 250
print(speed.min(100), speed.max(300), speed.clamp(0, 200))
//> 100 300 200
```

### abs

```api
fn abs(self) -> T
```

The number without its sign. Only signed types have it.

### checked_add

```api
fn checked_add(self, other: T) -> T?
fn checked_sub(self, other: T) -> T?
fn checked_mul(self, other: T) -> T?
```

The result, or `none` if it doesn't fit.

### wrapping_add

```api
fn wrapping_add(self, other: T) -> T
fn wrapping_sub(self, other: T) -> T
fn wrapping_mul(self, other: T) -> T
```

The result, which wraps around if it doesn't fit. Hashes and random numbers need this.

### saturating_add

```api
fn saturating_add(self, other: T) -> T
fn saturating_sub(self, other: T) -> T
fn saturating_mul(self, other: T) -> T
```

The result, or the largest or smallest value of the type if it doesn't fit.

```kraken body
let n = 250u8
print(n.checked_add(10), n.wrapping_add(10), n.saturating_add(10))
//> none 4 255
```

### count_ones

```api
fn count_ones(self) -> T
```

How many bits of the number are 1. A number above 0 is a power of two if it has only one of them.

### leading_zeros

```api
fn leading_zeros(self) -> T
```

How many zeros the number begins with in binary, from its highest bit. For 0, that is all the bits of the type. A negative number begins with a 1, so it has none.

### trailing_zeros

```api
fn trailing_zeros(self) -> T
```

How many zeros the number ends with in binary, which is also the place of its lowest 1. For 0, that is all the bits of the type.

```kraken body
let flags = 0b0010_1000u8
print(flags.count_ones(), flags.leading_zeros(), flags.trailing_zeros())
print(0u8.leading_zeros(), (-1i8).count_ones())
//> 2 2 3
//> 8 8
```

The result of all three has the type of the number, so `n >> n.trailing_zeros()` needs no conversion. This goes through all bits that are 1, from the lowest one:

```kraken body
let mut rest = 0b0010_1000u8
while rest != 0 {
    print(rest.trailing_zeros())
    rest = rest & (rest - 1)    // without its lowest 1
}
//> 3
//> 5
```

## See also

- [Conversions](ref-conversions.md) between number types
- [Operators](ref-operators.md)
- [`parse_int`](ref-text.md#parse_int) reads a number from text
- [Formatted text](ref-formatted-text.md#options) for hexadecimal output and leading zeros
- [`std/math`](std-math.md)
