# Tour

The whole language in a few minutes. In each example, you can click a word to read about it, or press Run to change the code and try it.

## Variables

`let` makes a variable that keeps its value. With `mut`, it can change. The type is only needed if it isn't clear.

```kraken
fn main() {
    let app = "kraken"
    let mut count = 2
    count += 1

    let ratio = (count as float) / 4.0
    print(f"{app}: {count} items ({ratio:.2})")
}
//> kraken: 3 items (0.75)
```

Numbers of different types never mix by themselves. `count as float` converts.

More: [Variables](ref-variables.md), [Conversions](ref-conversions.md), [Formatted Text](ref-formatted-text.md)

## Lists, maps and loops

```kraken
fn main() {
    let mut names = ["Ada", "Grace"]
    names.push("Alan")
    for name in &names { print(name) }

    let mut ages = ["Ada": 36, "Grace": 85]
    ages["Alan"] = 41
    let mut total = 0
    for _, age in &ages { total += age }
    print(total, ages.contains("Bob"))
}
//> Ada
//> Grace
//> Alan
//> 162 false
```

More: [Lists](ref-lists.md), [Maps](ref-maps.md), [Loops](ref-loops.md)

## Structs and methods

A struct keeps values together. Its functions stand inside it.

```kraken
struct Counter {
    label: str
    value: int

    fn new(label: &str) -> Counter {
        return Counter(label: label.copy(), value: 0)
    }

    fn add(&mut self, n: int) { self.value += n }
}

fn main() {
    let mut hits = Counter.new("requests")
    hits.add(4)
    hits.add(6)
    print(hits)
}
//> Counter(label: "requests", value: 10)
```

More: [Structs](ref-structs.md), [Methods](ref-methods.md), and [Traits](ref-traits.md) for the same function in different types

## Enums and when

An enum is one of several things, and each can have values of its own. `when` looks which one it is. If you forget one, the program doesn't compile.

```kraken
enum Expr {
    Num(int)
    Add(Expr, Expr)
    Times(Expr, Expr)
}

fn eval(e: &Expr) -> int {
    return when e {
        Num(n) { n }
        Add(a, b) { eval(a) + eval(b) }
        Times(a, b) { eval(a) * eval(b) }
    }
}

fn main() {
    let sum = Expr.Add(Expr.Num(3), Expr.Num(4))
    print(eval(&Expr.Times(Expr.Num(2), sum)))
}
//> 14
```

More: [Enums](ref-enums.md), [When](ref-when.md)

## Values that can be missing

There is no `null`. A type with a `?` can also be `none`, and then you have to say what happens in that case.

```kraken
fn largest(nums: &[int]) -> int? {
    if nums.is_empty() { return none }
    let mut top = nums[0]
    for n in nums {
        if n > top { top = n }
    }
    return top
}

fn main() {
    let top = largest(&[3, 9, 4]) else { return }
    print(top, largest(&[]) else 0)
}
//> 9 0
```

More: [Optionals](ref-optionals.md)

## Errors

A function that can fail says so with `fails`. `try` passes the error on, and `else` handles it.

```kraken
fn divide(a: float, b: float) -> float fails str {
    if b == 0.0 { fail str("can't divide by zero") }
    return a / b
}

fn percent(a: float, b: float) -> float fails str {
    return try divide(a, b) * 100.0
}

fn main() {
    print(percent(3.0, 4.0) else 0.0)
    let bad = percent(1.0, 0.0) else err {
        print("failed:", err)
        return
    }
    print(bad)
}
//> 75
//> failed: can't divide by zero
```

More: [Errors](ref-errors.md)

## Ownership

Every value has one owner. When the owner goes away, the value is freed. So there is no garbage collector, and no `free`.

- `x` gives the value away.
- `&x` lets others read it.
- `&mut x` lets others change it.

```kraken
struct User { name: str }

fn read(user: &User) { print("reading", user.name) }
fn rename(user: &mut User) { user.name.push_str("!") }
fn keep(user: User) { print("keeping", user.name) }

fn main() {
    let mut user = User(name: str("Ada"))
    read(&user)
    rename(&mut user)
    keep(user)
}
//> reading Ada
//> keeping Ada!
```

After `keep(user)`, the variable `user` can't be used any more. The compiler checks this, so a program never reads memory that is already freed.

More: [Ownership and Borrowing](ownership-and-borrowing.md)

## Next

- Learn it step by step, from [Types and Collections](types-and-collections.md) on.
- Keep the [Cheat Sheet](cheat-sheet.md) open.
- See what the [Library](std-overview.md) has.
- Copy from the [Cookbook](cookbook.md).
