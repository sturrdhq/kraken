# Structs and Enums

Types of your own: a struct for values that belong together, and an enum for one of several things.

## Make a struct

```kraken
struct Point { x: int, y: int }

struct Line {
    start: Point
    end: Point
}

fn main() {
    let mut line = Line(start: Point(x: 0, y: 0), end: Point(x: 3, y: 4))
    line.end.y += 1
    print(line.end.x, line.end.y)
    print(line.start == Point(x: 0, y: 0))
}
//> 3 5
//> true
```

- The fields stand on lines of their own, or with commas between them.
- To make a value, write the name of the struct and its values in `( )`.
- `==` compares all fields.
- `print` shows a struct with all of its fields.
- A field can have a value to start with, as in `port: int = 8080`. Then you can [leave it out](ref-structs.md#default-values).

Functions that belong to a struct go inside it. See [Methods](methods-iterators-and-closing.md).

All details: [Structs](ref-structs.md)

## Make an enum

Each variant can have values of its own.

```kraken
enum Shape {
    Circle(radius: float)
    Rect(width: float, height: float)
    Empty
}

fn area(shape: &Shape) -> float {
    return when shape {
        Circle(r) { 3.14 * r * r }
        Rect(w, h) { w * h }
        Empty { 0.0 }
    }
}

fn main() {
    let shapes = [Shape.Rect(width: 2.0, height: 3.0), Shape.Circle(radius: 1.0), Shape.Empty]
    for shape in &shapes { print(area(shape)) }
}
//> 6
//> 3.14
//> 0
```

`when` finds the variant and gives names to its values. It can also give a value itself, as here.

## Nothing gets forgotten

A `when` has to handle every variant. If you add one later, the compiler shows every place that needs it:

```kraken error
enum Shape {
    Circle(radius: float)
    Rect(width: float, height: float)
}

fn name(shape: &Shape) -> &str {
    return when shape {
        Circle(_) { "circle" }
    }
}

fn main() { print(name(&Shape.Circle(radius: 1.0))) }
```

```text
error: `when` does not cover every variant of `Shape`
 --> main.kr:7:12
  |
3 |     Rect(width: float, height: float)
  |     ---- not handled
...
7 |     return when shape {
  |            ^^^^^^^^^^^^ missing `Rect`
  = help: add an arm for `Rect`, or add a `_` arm to match the rest
```

`_` stands for all variants that aren't listed. With it, you don't get this help.

## Change the values in an enum

With `when &mut`, the names lead to the values themselves:

```kraken
enum Shape {
    Circle(radius: float)
    Empty
}

fn main() {
    let mut shape = Shape.Circle(radius: 2.0)
    when &mut shape {
        Circle(r) { *r *= 10.0 }
        Empty {}
    }
    print(shape)
}
//> Circle(20)
```

All details: [Enums](ref-enums.md), [When](ref-when.md)

## Types that contain themselves

Lists of nodes and trees need nothing special. In other languages, you would need a pointer or a `Box` here.

```kraken
struct Node {
    value: int
    next: Node?
}

enum Tree {
    Leaf(int)
    Branch(Tree, Tree)
}

fn sum(tree: &Tree) -> int {
    return when tree {
        Leaf(n) { n }
        Branch(left, right) { sum(left) + sum(right) }
    }
}

fn main() {
    let list = Node(value: 1, next: Node(value: 2, next: none))
    let tree = Tree.Branch(Tree.Leaf(3), Tree.Branch(Tree.Leaf(4), Tree.Leaf(5)))
    print(list)
    print(sum(&tree))
}
//> Node(value: 1, next: Node(value: 2, next: none))
//> 12
```

Freeing, copying and comparing also work for a list with a million nodes.

A struct can't contain itself without a `?`, because it would never end:

```kraken error
struct Bad { inside: Bad }

fn main() {}
```

```text
error: recursive struct `Bad` has infinite size
 --> main.kr:1:1
  |
1 | struct Bad { inside: Bad }
  | ^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: break the cycle with `Bad?`, `[Bad]`, or an `enum`
```

For values that point at each other in any way, as in a graph, use a [`Pool`](std-collections.md#pool).

## Next

[Optionals and Errors](optionals-and-errors.md): values that can be missing, and calls that can fail.
