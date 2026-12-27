# std/math

Sine and cosine, powers, logarithms and constants.

## Example

```kraken
import "std/math"

fn main() {
    print(math.sin(math.PI / 2.0), math.pow(2.0, 10.0), math.hypot(3.0, 4.0))
    print(math.ln(math.E), math.to_degrees(math.PI), math.lerp(0.0, 10.0, 0.25))
}
//> 1 1024 5
//> 1 180 2.5
```

- Angles are in radians. [`to_radians`](#to_radians) converts degrees.
- `abs`, `sqrt`, `floor`, `ceil`, `round`, `min`, `max` and `clamp` are [methods of the number](ref-floats.md#methods) and need no import.
- The functions ending in `_f32` do the same for an `f32`.
- The last digit of `sin`, `pow` and the like can differ from one system to another.

## Reference

Everything in `std/math`:

| Name | What it is |
| :--- | :--- |
| [`PI`](#pi) | Archimedes' constant (pi). |
| [`TAU`](#tau) | Full circle constant (2 * pi). |
| [`E`](#e) | Euler's number (e). |
| [`SQRT_2`](#sqrt_2) | Square root of 2. |
| [`LN_2`](#ln_2) | Natural logarithm of 2. |
| [`LN_10`](#ln_10) | Natural logarithm of 10. |
| [`sin`](#sin) | Computes the sine of `x` (in radians). |
| [`cos`](#cos) | Computes the cosine of `x` (in radians). |
| [`tan`](#tan) | Computes the tangent of `x` (in radians). |
| [`asin`](#asin) | Computes the arcsine of `x` (result in radians). |
| [`acos`](#acos) | Computes the arccosine of `x` (result in radians). |
| [`atan`](#atan) | Computes the arctangent of `x` (result in radians). |
| [`atan2`](#atan2) | Computes the four-quadrant arctangent of `y` and `x` (result in radians). |
| [`sinh`](#sinh) | Computes the hyperbolic sine of `x`. |
| [`cosh`](#cosh) | Computes the hyperbolic cosine of `x`. |
| [`tanh`](#tanh) | Computes the hyperbolic tangent of `x`. |
| [`exp`](#exp) | Computes `e^x`. |
| [`exp2`](#exp2) | Computes `2^x`. |
| [`ln`](#ln) | Computes the natural logarithm of `x`. |
| [`log2`](#log2) | Computes the base-2 logarithm of `x`. |
| [`log10`](#log10) | Computes the base-10 logarithm of `x`. |
| [`pow`](#pow) | Computes `base^exp`. |
| [`cbrt`](#cbrt) | Computes the cube root of `x`. |
| [`hypot`](#hypot) | Computes `sqrt(x*x + y*y)` without undue overflow or underflow. |
| [`trunc`](#trunc) | Returns the integer part of `x`, truncating toward zero. |
| [`fmod`](#fmod) | Computes the floating-point remainder of `x / y`. |
| [`sin_f32`](#sin_f32) | Computes the 32-bit sine of `x` (in radians). |
| [`cos_f32`](#cos_f32) | Computes the 32-bit cosine of `x` (in radians). |
| [`tan_f32`](#tan_f32) | Computes the 32-bit tangent of `x` (in radians). |
| [`atan2_f32`](#atan2_f32) | Computes the 32-bit four-quadrant arctangent of `y` and `x` (in radians). |
| [`pow_f32`](#pow_f32) | Computes 32-bit `base^exp`. |
| [`exp_f32`](#exp_f32) | Computes 32-bit `e^x`. |
| [`ln_f32`](#ln_f32) | Computes 32-bit natural logarithm of `x`. |
| [`hypot_f32`](#hypot_f32) | Computes 32-bit `sqrt(x*x + y*y)`. |
| [`to_radians`](#to_radians) | Converts degrees to radians. |
| [`to_degrees`](#to_degrees) | Converts radians to degrees. |
| [`fract`](#fract) | Returns the fractional part of `x` (`x - trunc(x)`). |
| [`clamp`](#clamp) | Clamps `x` to the range `[lo, hi]`. |
| [`lerp`](#lerp) | Linearly interpolates between `a` and `b` by factor `t`. |
| [`signum`](#signum) | Returns `-1.0` if `x < 0.0`, `1.0` if `x > 0.0`, or `x` (`0.0`, `-0.0`, or `NaN`). |

## Constants

### PI

```api
const PI: float = 3.14159265358979323846
```

Archimedes' constant (pi).

### TAU

```api
const TAU: float = 6.28318530717958647692
```

Full circle constant (2 * pi).

### E

```api
const E: float = 2.71828182845904523536
```

Euler's number (e).

### SQRT_2

```api
const SQRT_2: float = 1.41421356237309504880
```

Square root of 2.

### LN_2

```api
const LN_2: float = 0.69314718055994530942
```

Natural logarithm of 2.

### LN_10

```api
const LN_10: float = 2.30258509299404568402
```

Natural logarithm of 10.

## Functions

### sin

```api
fn sin(x: float) -> float
```

Computes the sine of `x` (in radians).

### cos

```api
fn cos(x: float) -> float
```

Computes the cosine of `x` (in radians).

### tan

```api
fn tan(x: float) -> float
```

Computes the tangent of `x` (in radians).

### asin

```api
fn asin(x: float) -> float
```

Computes the arcsine of `x` (result in radians).

### acos

```api
fn acos(x: float) -> float
```

Computes the arccosine of `x` (result in radians).

### atan

```api
fn atan(x: float) -> float
```

Computes the arctangent of `x` (result in radians).

### atan2

```api
fn atan2(y: float, x: float) -> float
```

Computes the four-quadrant arctangent of `y` and `x` (result in radians).

### sinh

```api
fn sinh(x: float) -> float
```

Computes the hyperbolic sine of `x`.

### cosh

```api
fn cosh(x: float) -> float
```

Computes the hyperbolic cosine of `x`.

### tanh

```api
fn tanh(x: float) -> float
```

Computes the hyperbolic tangent of `x`.

### exp

```api
fn exp(x: float) -> float
```

Computes `e^x`.

### exp2

```api
fn exp2(x: float) -> float
```

Computes `2^x`.

### ln

```api
fn ln(x: float) -> float
```

Computes the natural logarithm of `x`.

### log2

```api
fn log2(x: float) -> float
```

Computes the base-2 logarithm of `x`.

### log10

```api
fn log10(x: float) -> float
```

Computes the base-10 logarithm of `x`.

### pow

```api
fn pow(base: float, exp: float) -> float
```

Computes `base^exp`.

### cbrt

```api
fn cbrt(x: float) -> float
```

Computes the cube root of `x`.

### hypot

```api
fn hypot(x: float, y: float) -> float
```

Computes `sqrt(x*x + y*y)` without undue overflow or underflow.

### trunc

```api
fn trunc(x: float) -> float
```

Returns the integer part of `x`, truncating toward zero.

### fmod

```api
fn fmod(x: float, y: float) -> float
```

Computes the floating-point remainder of `x / y`.

### sin_f32

```api
fn sin_f32(x: f32) -> f32
```

Computes the 32-bit sine of `x` (in radians).

### cos_f32

```api
fn cos_f32(x: f32) -> f32
```

Computes the 32-bit cosine of `x` (in radians).

### tan_f32

```api
fn tan_f32(x: f32) -> f32
```

Computes the 32-bit tangent of `x` (in radians).

### atan2_f32

```api
fn atan2_f32(y: f32, x: f32) -> f32
```

Computes the 32-bit four-quadrant arctangent of `y` and `x` (in radians).

### pow_f32

```api
fn pow_f32(base: f32, exp: f32) -> f32
```

Computes 32-bit `base^exp`.

### exp_f32

```api
fn exp_f32(x: f32) -> f32
```

Computes 32-bit `e^x`.

### ln_f32

```api
fn ln_f32(x: f32) -> f32
```

Computes 32-bit natural logarithm of `x`.

### hypot_f32

```api
fn hypot_f32(x: f32, y: f32) -> f32
```

Computes 32-bit `sqrt(x*x + y*y)`.

### to_radians

```api
fn to_radians(deg: float) -> float
```

Converts degrees to radians.

### to_degrees

```api
fn to_degrees(rad: float) -> float
```

Converts radians to degrees.

### fract

```api
fn fract(x: float) -> float
```

Returns the fractional part of `x` (`x - trunc(x)`).

### clamp

```api
fn clamp(x: float, lo: float, hi: float) -> float
```

Clamps `x` to the range `[lo, hi]`.

### lerp

```api
fn lerp(a: float, b: float, t: float) -> float
```

Linearly interpolates between `a` and `b` by factor `t`.

### signum

```api
fn signum(x: float) -> float
```

Returns `-1.0` if `x < 0.0`, `1.0` if `x > 0.0`, or `x` (`0.0`, `-0.0`, or `NaN`).
