# Structs, Enums, and Recursive Types

Kraken keeps data modeling straightforward: plain structs with named fields, tagged enums with exhaustive `when` matching, and recursive types that work directly without `Box<T>` wrappers.

---

## Structs

Structs are plain value types. You construct them with `Name(field: value, ...)` so `{ ... }` is always reserved for code blocks:

```kraken
struct Point {
    x: float
    y: float
}

struct Line {
    start: Point
    end: Point
}

fn main() {
    let a = Point(x: 0.0, y: 0.0)
    let b = Point(x: 3.0, y: 4.0)
    let seg = Line(start: a, end: b)

    let same = seg.start == Point(x: 0.0, y: 0.0)
    print(seg.end.x, seg.end.y, same)
}
//> 3 4 true
```

- By default, `==` and `!=` compare every field structurally. (You can override that with a custom `equals` method — see [Methods, Iterators, and Automatic Closing](methods-iterators-and-closing.md).)
- Structs move on assignment or function calls unless borrowed (`&p` / `&mut p`) or explicitly copied with `.copy()`.
- Field access through `&Point` or `&mut Point` auto-dereferences (`p.x`, not `(*p).x`).

---

## Tagged enums and exhaustive `when`

Enums can carry typed data on each variant — either named fields (`Circle(r: float)`) or positional fields (`Num(int)`).

`when` matches every variant and checks exhaustiveness at compile time. It works as both a statement and an expression:

```kraken
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
    Point
}

fn area(s: &Shape) -> float {
    return when s {
        Circle(r) { 3.14159 * r * r }
        Rect(w, h) { w * h }
        Point { 0.0 }
    }
}

fn main() {
    let c = Shape.Circle(2.0)
    let r = Shape.Rect(3.0, 5.0)
    let p = Shape.Point
    print(area(&c), area(&r), area(&p))
}
//> 12.56636 15 0
```

Forget a variant, and `kraken lint` / `kraken check` catches it and tells you the exact arm to add:

```kraken error
enum Shape {
    Circle(r: f64)
    Rect(w: f64, h: f64)
}

fn area(s: &Shape) -> f64 {
    when s {
        Circle(r) { return 3.14159 * r * r }
    }
}
```

```text
error: non-exhaustive `when` on enum `Shape`: missing variant(s): Rect
 --> shape.kr:7:5
  |
7 |     when s {
  |     ^^^^^^^^
  = help: add a `Rect(w, h) { ... }` arm

1 error, 0 warnings
```

### Borrowing vs. moving in `when`

- `when &s` (or `when s` where `s` is already `&Shape`) borrows the payload fields read-only.
- `when &mut s` gives mutable borrows into the matched variant (locking `s` until those borrows end), so you can edit payloads in place:

```kraken
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
    Point
}

fn scale(s: &mut Shape, factor: float) {
    when s {
        Circle(r) { *r *= factor }
        Rect(w, h) {
            *w *= factor
            *h *= factor
        }
        Point {}
    }
}

fn main() {
    let mut s = Shape.Circle(2.0)
    when &mut s {
        Circle(r) { *r *= 2.0 }
        Rect(w, h) {
            *w *= 2.0
            *h *= 2.0
        }
        Point {}
    }
    scale(&mut s, 3.0)
    print(s)
}
//> Circle(12)
```

- `when s` on an owned variable moves `s` into the matched bindings.

---

## Automatic recursive types (no `Box` needed)

In Kraken, a struct or enum can hold itself directly — linked lists, expression trees, ASTs, and nested folders all work without manual pointer wrappers:

```kraken
struct Node {
    value: int
    next: Node?
}

enum Expr {
    Num(int)
    Add(Expr, Expr)
    Times(Expr, Expr)
}

struct Tree {
    label: str
    kids: [Tree]
}

fn eval(e: &Expr) -> int {
    when e {
        Num(n) { return n }
        Add(a, b) { return eval(a) + eval(b) }
        Times(a, b) { return eval(a) * eval(b) }
    }
}

fn count_nodes(t: &Tree) -> int {
    let mut n = 1
    for kid in &t.kids {
        n += count_nodes(kid)
    }
    return n
}

fn main() {
    // 1. Linked list via `Node?`
    let list = Node(value: 1, next: Node(value: 2, next: none))
    let second = list.next else { return }

    // 2. Recursive enum via `Expr`
    let expr = Expr.Times(Expr.Num(2), Expr.Add(Expr.Num(3), Expr.Num(4)))

    // 3. N-ary tree via `[Tree]`
    let root = Tree(
        label: str("root"),
        kids: [Tree(label: str("a"), kids: []), Tree(label: str("b"), kids: [])],
    )

    print(second.value, eval(&expr), count_nodes(&root))
}
//> 2 14 3
```

### How it works under the hood

- **Uniform boxing by type:** Whenever a type `T` participates in an inline recursive cycle (like `Node` via `Node?`), `T?` is stored everywhere as a single nullable owned heap pointer (`T*`, where `NULL` means `none`). Recursive enum payloads (like `Add(Expr, Expr)`) are boxed behind owned heap pointers automatically.
- **No extra indirection when unnecessary:** If a type only recurses through a heap container (`Tree { kids: [Tree] }` or `MNode { next: [int: MNode] }`), `Tree?` stays inline with zero extra pointer hop.
- **Stack-safe iterative cleanup:** Dropping, `.copy()`, and `==` on recursive types run **iteratively**, not recursively on the C call stack. Even a linked list or tree nested 1,000,000+ levels deep frees, copies, and compares cleanly without overflowing the stack (and `==` short-circuits at the first mismatch).

### Compile-time validity checks

The compiler still catches impossible recursive definitions before anything runs:

1. **Infinite-size inline cycles** with no optional or enum boundary (`struct Bad { x: Bad }`):

```kraken error
struct Bad {
    x: Bad
}
```

```text
error: recursive struct `Bad` has infinite size (use `Bad?`, `[Bad]`, or an `enum` for indirection)
```

2. **Recursive types with no constructible base case** (`enum Loop { Wrap(Loop) }`):

```kraken error
enum Loop {
    Wrap(Loop)
}
```

```text
error: recursive enum `Loop` cannot be constructed (no base case)
```
