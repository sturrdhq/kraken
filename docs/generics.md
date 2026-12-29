# Generics

Write a function or a type once, and use it with any type. The name in `[ ]` stands for that type.

## A function for any type

```kraken
fn largest[T](items: &[T]) -> &T? {
    if items.is_empty() { return none }
    let mut top = &items[0]
    for item in items {
        if *item > *top { top = item }
    }
    return top
}

fn main() {
    print(largest(&[3, 9, 4]))
    print(largest(&[2.5, 1.5]))
}
//> 9
//> 2.5
```

The compiler sees from the call that `T` is `int` or `float`. It makes a fast version for each of them. For lists, [`max`](ref-lists.md#max) does the same already.

## A type for any type

```kraken
struct Stack[T] {
    items: [T]

    fn new() -> Stack[T] { return Stack(items: []) }
    fn push(&mut self from item, item: T) { self.items.push(item) }
    fn pop(&mut self) -> T? { return self.items.pop() }
}

fn main() {
    let mut numbers = Stack[int].new()
    numbers.push(1)
    numbers.push(2)
    print(numbers.pop(), numbers.pop(), numbers.pop())
}
//> 2 1 none
```

`Stack.new()` alone doesn't show which type it is for. So write `Stack[int].new()`, or give the variable a type.

Why the `from item`? `T` could also be a borrow, such as `&str`. Then the stack points to what was pushed. For an `int`, it changes nothing. See [Where Borrows Come From](from-clauses.md).

## What can T do?

You don't have to write down what `T` needs. If the function uses `>`, it works with every type that has `>`. For any other type, the compiler shows the line that doesn't work, and the call:

```kraken error
struct User { name: str }

fn bigger[T](a: &T, b: &T) -> bool { return *a > *b }

fn main() {
    print(bigger(&User(name: "a"), &User(name: "b")))
}
```

```text
error: cannot compare `User` and `User` with `>`
 --> main.kr:3:45
  |
3 | fn bigger[T](a: &T, b: &T) -> bool { return *a > *b }
  |                                             ^^^^^^^
...
6 |     print(bigger(&User(name: "a"), &User(name: "b")))
  |           ------ called here
  = note: in `bigger[User]` (`T` is `User`)
```

To call a function of your own, such as `area` for circles and squares, use a [trait](ref-traits.md). `[T: Shape]` says that `T` must have it:

```kraken
trait Shape { fn area(&self) -> float }

struct Square { side: float }

impl Shape for Square {
    fn area(&self) -> float { return self.side * self.side }
}

fn total[T: Shape](shapes: &[T]) -> float {
    let mut sum = 0.0
    for shape in shapes { sum += shape.area() }
    return sum
}

fn main() { print(total(&[Square(side: 1.0), Square(side: 2.0)])) }
//> 5
```

Now a wrong type is an error at the call of `total`, and not inside of it.

## Read a value

In generic code, a loop gives you a borrow of each item, also if `T` is a number. `==` compares two of them. Write `*item` to calculate with it, and `item.copy()` to keep one:

```kraken
fn count[T](items: &[T], wanted: &T) -> int {
    let mut n = 0
    for item in items {
        if item == wanted { n += 1 }
    }
    return n
}

fn main() {
    print(count(&[1, 2, 1], &1), count(&["a", "b"], &"b"))
}
//> 2 1
```

All details: [Generics](ref-generics.md)

## Next

[Function Values](function-values.md): passing functions around.
