# Enums

An enum is one of several variants. Each variant can carry values of its own.

## Syntax

```kraken
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
    Dot
}

fn area(shape: &Shape) -> float {
    return when shape {
        Circle(r) { 3.14 * r * r }
        Rect(w, h) { w * h }
        Dot { 0.0 }
    }
}

fn main() {
    let shape = Shape.Rect(w: 2.0, h: 3.0)
    print(area(&shape), area(&Shape.Dot), shape)
}
//> 6 0 Rect(2, 3)
```

- A variant is written after the name of its enum: `Shape.Dot`.
- The values can have names or not: `Circle(r: float)` or `Circle(float)`. When you make one, the names can be left out: `Shape.Circle(1.5)`.
- Variants stand on lines of their own, or on one line with commas.
- [Methods](ref-methods.md) stand after the variants.

## Read a variant

[`when`](ref-when.md) runs the code for the variant that is there, and gives names to its values. The compiler checks that no variant is missing.

```kraken error
enum Light { Red, Green }

fn main() {
    let light = Light.Red
    when light {
        Red { print("stop") }
    }
}
```

```text
error: `when` does not cover every variant of `Light`
  = help: add an arm for `Green`, or add a `_` arm to match the rest
```

## Change the values in a variant

`when &mut` gives a `&mut` to each value.

```kraken
enum Shape { Circle(r: float), Dot }

fn main() {
    let mut shape = Shape.Circle(1.0)
    when &mut shape {
        Circle(r) { *r *= 2.0 }
        Dot {}
    }
    print(shape)
}
//> Circle(2)
```

## Compare and copy

`==` is true if both are the same variant with equal values. `.copy()` makes a second value. Like structs, enums [move](ref-ownership.md) when they are given away.

```kraken
enum Light { Red, Green }

fn main() {
    let light = Light.Green
    print(light == Light.Green, light == Light.Red)
}
//> true false
```

## An enum in itself

A variant can contain the enum itself. The compiler stores the inner ones on the heap.

```kraken
enum Expr {
    Num(int)
    Add(Expr, Expr)

    fn value(&self) -> int {
        return when self {
            Num(n) { n }
            Add(a, b) { a.value() + b.value() }
        }
    }
}

fn main() {
    let sum = Expr.Add(Expr.Num(1), Expr.Add(Expr.Num(2), Expr.Num(3)))
    print(sum.value())
}
//> 6
```

At least one variant must not contain the enum, or no value could ever be made.
