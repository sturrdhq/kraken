# Floats

Numbers with a decimal point. `float` is the usual one.

## Types

| Type | Bits | Digits that are exact |
| :--- | ---: | :--- |
| `f64`, `float` | 64 | about 15 |
| `f32` | 32 | about 6 |

`float` is another name for `f64`. Both follow IEEE 754, as in other languages, so `0.1 + 0.2` is not exactly `0.3`.

## Literals

`3.14`, `1e-5`, `2.0`, and `1.5f32` for an `f32`. A float literal needs a `.` or an `e`: `2` is an integer. Without a type, it is a `float`.

```kraken body
let half = 0.5
let small: f32 = 1e-3
print(half, small, 2.0)
//> 0.5 0.001 2
```

## Constants of the type

| Name | Value |
| :--- | :--- |
| `float.max`, `float.min` | The largest and the smallest number |
| `float.inf`, `-float.inf` | Infinity, such as from `1.0 / 0.0` |
| `float.nan` | Not a number, such as from `0.0 / 0.0` |

`std/math` has [`PI`](std-math.md#pi), [`E`](std-math.md#e) and others.

## The same result everywhere

`+` `-` `*` `/` `%` and the methods below give the same result on every processor and in every build. The functions of [`std/math`](std-math.md) that the system calculates, such as `sin` and `pow`, can differ in the last digit.

## Methods

### abs

```api
fn abs(self) -> T
```

The number without its sign.

### sqrt

```api
fn sqrt(self) -> T
```

The square root. It is `nan` for a number below zero.

### floor

```api
fn floor(self) -> T
```

The next whole number below, as a float.

### ceil

```api
fn ceil(self) -> T
```

The next whole number above, as a float.

### round

```api
fn round(self) -> T
```

The nearest whole number, as a float. A half goes away from zero: `2.5` becomes `3.0`, and `-2.5` becomes `-3.0`.

### trunc

```api
fn trunc(self) -> T
```

The number without the part after the point.

```kraken body
print(2.5.floor(), 2.5.ceil(), 2.5.round(), (-2.5).round(), (-2.7).trunc())
print((-9.0).abs().sqrt())
//> 2 3 3 -3 -2
//> 3
```

### min

```api
fn min(self, other: T) -> T
```

The smaller one of two numbers. If one is `nan`, the result is the other one.

### max

```api
fn max(self, other: T) -> T
```

The larger one of two numbers. If one is `nan`, the result is the other one.

### clamp

```api
fn clamp(self, low: T, high: T) -> T
```

The number itself, or `low` if it is smaller, or `high` if it is larger. A `nan` stays a `nan`. A panic if `low` is above `high`.

### is_nan

```api
fn is_nan(self) -> bool
```

Whether it is `nan`. `x == float.nan` is always `false`, so use this.

### is_inf

```api
fn is_inf(self) -> bool
```

Whether it is infinity, with either sign.

### is_finite

```api
fn is_finite(self) -> bool
```

Whether it is a normal number, so neither infinity nor `nan`.

```kraken body
let bad = 0.0 / 0.0
print(bad.is_nan(), bad == bad, (1.0 / 0.0).is_inf(), 1.5.is_finite())
//> true false true true
```

## See also

- [Conversions](ref-conversions.md) to whole numbers
- [`parse_float`](ref-text.md#parse_float) reads a number from text
- [Formatted text](ref-formatted-text.md#options) for a fixed number of digits
