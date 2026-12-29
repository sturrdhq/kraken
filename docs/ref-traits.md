# Traits

A trait is a list of functions that different types can have, each with its own code. Other languages call this an interface.

## Syntax

```kraken
trait Shape {
    fn area(&self) -> float
    fn grow(&mut self, by: float)
}

struct Circle { r: float }

impl Shape for Circle {
    fn area(&self) -> float { return 3.0 * self.r * self.r }

    fn grow(&mut self, by: float) { self.r *= by }
}

struct Square { side: float }

impl Shape for Square {
    fn area(&self) -> float { return self.side * self.side }

    fn grow(&mut self, by: float) { self.side *= by }
}

fn main() {
    let mut circle = Circle(r: 1.0)
    circle.grow(2.0)
    print(circle.area(), Square(side: 3.0).area())
}
//> 12 9
```

- `trait` has the signatures. It can also have [code](#functions-with-code) that every type gets.
- `impl Shape for Circle` has the code for one type. It stands outside of the type, in any file.
- Calls look like those of any other [method](ref-methods.md), and cost the same. Which `area` it is, is known when the program is built.

## Which types

| | Example |
| :--- | :--- |
| A struct or enum | `impl Shape for Circle` |
| A type from another module | `impl Shape for geo.Rect` |
| A number, `bool`, `char` or `str` | `impl Shape for float` |
| All versions of a generic type | `impl Shape for Pair[T]` |

So a trait can give new functions to types that you didn't write:

```kraken
trait Label {
    fn label(&self) -> str
}

impl Label for int {
    fn label(&self) -> str { return f"no. {*self}" }
}

impl Label for bool {
    fn label(&self) -> str { return str(*self ? "yes" : "no") }
}

struct Pair[T] { a: T, b: T }

impl Label for Pair[T] {
    fn label(&self) -> str { return f"{self.a} and {self.b}" }
}

fn main() {
    let n = 7
    print(n.label(), true.label(), Pair(a: 1, b: 2).label())
}
//> no. 7 yes 1 and 2
```

- Lists, maps, optionals and pointers can't have an `impl`, and neither can one version alone, such as `Pair[int]`.
- There can be one `impl` for each trait and type in the whole program. `int` and `i64` are the same type, and so are `float` and `f64`.
- An `impl` can't use the [private](ref-modules.md#pub) fields of a type from another module.

## In generic code

A [generic](ref-generics.md) function can say which trait its type must have, as in `[T: Shape]`. This is called a limit. The code can then use the functions of the trait:

```kraken
trait Shape {
    fn area(&self) -> float
}

struct Square { side: float }

impl Shape for Square {
    fn area(&self) -> float { return self.side * self.side }
}

fn total[T: Shape](shapes: &[T]) -> float {
    let mut sum = 0.0
    for shape in shapes { sum += shape.area() }
    return sum
}

fn main() {
    print(total(&[Square(side: 1.0), Square(side: 2.0)]))
}
//> 5
```

A type without the trait is an error at the call. Nobody has to read the code of `total` to understand it:

```kraken error
trait Shape {
    fn area(&self) -> float
}

fn total[T: Shape](shapes: &[T]) -> float {
    let mut sum = 0.0
    for shape in shapes { sum += shape.area() }
    return sum
}

fn main() { print(total(&["a"])) }
```

```text
error: `&str` doesn't have the trait `Shape`
```

| Limit | Meaning |
| :--- | :--- |
| `fn total[T: Shape]` | A function, for types with the trait |
| `struct Sorted[T: Shape]` | A struct or enum, and all of its methods |
| `[T: Shape + Named]` | Both traits |
| `[A: Shape, B]` | A limit for `A`, and none for `B` |
| `impl Shape for Pair[T: Shape]` | A `Pair` has the trait if its `T` has it |

The last one gives a trait to a type that is made of others:

```kraken
trait Shape {
    fn area(&self) -> int
}

impl Shape for int {
    fn area(&self) -> int { return *self * *self }
}

struct Pair[T] { a: T, b: T }

impl Shape for Pair[T: Shape] {
    fn area(&self) -> int { return self.a.area() + self.b.area() }
}

fn show[T: Shape](shape: &T) { print("area", shape.area()) }

fn main() {
    show(&3)
    show(&Pair(a: 1, b: 2))
}
//> area 9
//> area 5
```

What a `T` with a limit can do:

- It has the functions of its traits. A field, `+`, `<` or any other function is an error in the generic code itself, also if nobody calls it.
- What works for every type still works: moving, borrowing, storing, `==`, `.copy()` and printing. To be the key of a map, it needs the limit [`Hashable`](#hashable).
- It can go to another generic function if that one needs no more than the limit says. A function without a limit, such as `fn double[U](u: U) -> U { return u + u }`, needs a `+`, so it is refused.
- `x.area()` is always the function of the trait, also if the type has another one with that name.
- A pointer doesn't have the traits of its value. In `total(&[&circle])`, `T` would be `&Circle`.

A limit costs nothing at run time. Without one, a `T` can use everything, and the compiler checks [each type](ref-generics.md#what-a-t-can-do) that it is called with.

## Functions with code

A function in a trait can have a body. Then every type has it, and an `impl` only writes its own if it should be different:

```kraken
trait Shape {
    fn area(&self) -> int

    fn text(&self) -> str { return f"area {self.area()}" }
}

struct Square { side: int }

impl Shape for Square {
    fn area(&self) -> int { return self.side * self.side }
}

struct Dot {}

impl Shape for Dot {
    fn area(&self) -> int { return 0 }

    fn text(&self) -> str { return "a dot" }
}

fn main() {
    print(Square(side: 3).text())
    print(Dot().text())
}
//> area 9
//> a dot
```

- The code can only use what the trait has, as with a limit. `self.side` or a `+` is an error in the trait.
- If a function is there more than once, the one in the `impl` counts. After that comes one with the same signature in the type itself, and then the one in the trait.

## Self

`Self` is the type that an `impl` is for. So a trait can have functions that take or give a value of the same type:

```kraken
trait Entry {
    fn parse(line: &str) -> Self fails str

    fn is_before(&self, other: &Self) -> bool
}

struct Day { n: int }

impl Entry for Day {
    fn parse(line: &str) -> Self fails str {
        let n = line.parse_int() else { fail f"not a day: {line}" }
        return Self(n: n)
    }

    fn is_before(&self, other: &Self) -> bool { return self.n < other.n }
}

fn latest[T: Entry](first: T, lines: &[str]) -> T fails str {
    let mut found = first
    for line in lines {
        let next = try T.parse(line)
        if found.is_before(&next) { found = next }
    }
    return found
}

fn main() {
    let day = latest(Day(n: 3), &["9", "5"]) else err {
        print(err)
        return
    }
    print(day.n)
}
//> 9
```

- In an `impl`, `Self` is a short name for its type: `Self(n: 1)`, `Self.parse("1")` or `Self.Red`.
- Everywhere else, write the name of the type, also in the methods inside of a struct.
- With `fn parse(line: &str) -> Self`, the result can't point into `line`. If types should be able to do that, the trait says `-> Self from line`. See [From](ref-from.md).

## Different types in one list

A trait is not a type, so there is no `[Shape]`. Use an [enum](ref-enums.md) with a variant for each type. It can have the trait too:

```kraken
trait Shape {
    fn area(&self) -> float
}

struct Circle { r: float }

struct Square { side: float }

impl Shape for Circle {
    fn area(&self) -> float { return 3.0 * self.r * self.r }
}

impl Shape for Square {
    fn area(&self) -> float { return self.side * self.side }
}

enum Figure {
    Round(circle: Circle)
    Flat(square: Square)
}

impl Shape for Figure {
    fn area(&self) -> float {
        return when self {
            Round(circle) { circle.area() }
            Flat(square) { square.area() }
        }
    }
}

fn main() {
    let figures = [Figure.Round(Circle(r: 1.0)), Figure.Flat(Square(side: 2.0))]
    for figure in &figures { print(figure.area()) }
}
//> 3
//> 4
```

## Functions that the type already has

If the type has a function with the same name and signature, the trait uses it. Then the `impl` leaves it out:

```kraken
trait Named {
    fn name(&self) -> &str
}

struct User {
    id: str

    fn name(&self) -> &str { return &self.id }
}

impl Named for User {}

fn main() { print(User(id: "ada").name()) }
//> ada
```

Writing it again in the `impl` is an error.

## Say which trait

`Shape.area(&circle)` is the long form of `circle.area()`. It is needed if two traits give a type a function with the same name:

```kraken
trait Short { fn text(&self) -> str }

trait Long { fn text(&self) -> str }

struct Day { n: int }

impl Short for Day { fn text(&self) -> str { return f"{self.n}" } }

impl Long for Day { fn text(&self) -> str { return f"day {self.n}" } }

fn main() {
    let day = Day(n: 3)
    print(Short.text(&day), Long.text(&day))
}
//> 3 day 3
```

What the type has itself comes first in `x.name()`. In generic code with a [limit](#in-generic-code), it is always the function of the trait. This also goes for what the language gives to its types, such as `len` of a `str`, and for the variants of an enum.

## Functions without self

A function in a trait doesn't need a `self`. It is called on the type, and in generic code on the `T`:

```kraken
trait Limit {
    fn limit() -> int
}

struct Photo { bytes: int }

struct Video { bytes: int }

impl Limit for Photo { fn limit() -> int { return 10 } }

impl Limit for Video { fn limit() -> int { return 500 } }

fn limit_of[T: Limit](_file: &T) -> int { return T.limit() }

fn main() { print(Photo.limit(), limit_of(&Video(bytes: 80))) }
//> 10 500
```

## Functions with type parameters

A function in a trait can be [generic](ref-generics.md) too, with or without limits:

```kraken
trait Sink {
    fn put(&mut self, text: &str)
}

trait Write {
    fn write_to[W: Sink](&self, out: &mut W)
}

struct Page { text: str }

impl Sink for Page {
    fn put(&mut self, text: &str) { self.text.push_str(text) }
}

struct Size { bytes: usize }

impl Sink for Size {
    fn put(&mut self, text: &str) { self.bytes += text.len() }
}

impl Write for int {
    fn write_to[W: Sink](&self, out: &mut W) { out.put(&f"<{*self}>") }
}

fn main() {
    let mut page = Page(text: "")
    let mut size = Size(bytes: 0)
    7.write_to(&mut page)
    7.write_to(&mut size)
    print(page.text, size.bytes)
}
//> <7> 3
```

In the `impl`, the type parameter can have another name and fewer limits, but no other ones.

## Debug

The trait `Debug` says how a type is shown. Every type has it: without an `impl`, a struct shows its name and fields. Every file knows it without an import.

```kraken
struct Point { x: int, y: int }

impl Debug for Point {
    fn string(&self) -> str { return f"{self.x}/{self.y}" }
}

struct Line { start: Point, end: Point }

fn main() {
    let start = Point(x: 1, y: 2)
    print(start, f"at {start}", start.string().len())
    print([start.copy()])
    print(Line(start: start, end: Point(x: 3, y: 4)))
}
//> 1/2 at 1/2 3
//> [1/2]
//> Line(start: 1/2, end: 3/4)
```

- It counts wherever the value is shown: with `print`, in formatted text, in a list, and as a field of another type.
- `return f"..."` is fast, because its parts go straight to where they are shown. Another way, such as `push_str`, makes a text of its own first.
- Numbers, `bool`, `char`, text, lists and maps can't have an own one.
- The limit `[T: Debug]` fits every type. A `T` without it can be shown too.
- `string` can't show `self`, because it would call itself forever:

```kraken error
struct Point { x: int, y: int }

impl Debug for Point {
    fn string(&self) -> str { return f"point {self}" }
}

fn main() { print(Point(x: 1, y: 2)) }
```

```text
error: `string` shows `self`, so it calls itself forever
  = help: show the fields: `{self.x}`
```

A type without an `impl Debug` can have a function `string` of its own. `print` doesn't use that one.

## Equatable

The trait `Equatable` says when two values are equal. Without an `impl`, `==` compares every field. Every file knows it without an import.

```kraken
struct User { id: int, name: str }

impl Equatable for User {
    fn equals(&self, other: &User) -> bool { return self.id == other.id }
}

fn position[T: Equatable](items: &[T], wanted: &T) -> int? {
    for i, item in items {
        if item.equals(wanted) { return i as int }
    }
    return none
}

fn main() {
    let ada = User(id: 1, name: "Ada")
    let ben = User(id: 2, name: "Ben")
    let renamed = User(id: 2, name: "Benjamin")
    print(ben == renamed, ben == ada)
    print(position(&[ada, ben], &renamed), position(&[1, 2], &5))
}
//> true false
//> 1 none
```

- `==`, `!=`, [`contains`](ref-lists.md#contains) and [`index_of`](ref-lists.md#index_of) use it, also for values inside of lists, maps, optionals and other structs.
- The limit `[T: Equatable]` takes every type that `==` can compare, also without an `impl`. In that code, `a.equals(b)` compares two of them, and so does `==`.
- A function [`equals`](ref-methods.md#equals) in the type itself does the same as the `impl`. A type can only have one of the two.
- Only a struct or an enum can have an `impl`. Numbers, text, lists and maps have their rule already.

## Hashable

The trait `Hashable` says what counts of a value when it is the [key of a map](ref-maps.md#which-types-can-be-keys) or in a [`Set`](std-collections.md#set). Without an `impl`, every field counts. Its function `key` gives what counts instead:

```kraken
import { Set } from "std/collections"

struct Song { title: str, artist: str, seconds: float }

struct SongKey { title: &str, artist: &str }

impl Hashable for Song {
    fn key(&self) -> SongKey { return SongKey(title: &self.title, artist: &self.artist) }
}

fn count_each[T: Hashable](items: [T]) -> [T: int] {
    let mut counts: [T: int] = [:]
    for item in items { *counts.get_or_insert(item.copy(), 0) += 1 }
    return counts
}

fn main() {
    let studio = Song(title: "One", artist: "Ada", seconds: 181.5)
    let live = Song(title: "One", artist: "Ada", seconds: 240.0)
    let mut heard: Set[Song] = Set.new()
    print(heard.insert(studio.copy()), heard.insert(live.copy()))
    print(count_each([studio, live]).len(), count_each([5, 5, 7])[5])
}
//> true false
//> 1 2
```

- `key` can give a number, a `bool`, a `char`, a text, a pointer to a field as in `-> &str`, or a small struct with some of the fields. It can't give a `float` or a list, because [those can't be keys](ref-maps.md#which-types-can-be-keys).
- Each type gives something else there, so the trait itself has no function in it. An `impl` with another function than `key` is an error.
- `key` can also make a new text, as in `return self.name.to_lower()`. That happens at each search in the map, so it is slower.
- An empty `impl Hashable for Point {}` says that every field counts, and is an error if one of them can't. So if somebody adds such a field later, the error is at the type.
- The limit `[T: Hashable]` takes every type that can be a key, also without an `impl`. Only with it can a `T` with a limit be the key of a map. For both traits, write `[T: Equatable + Hashable]`.
- `==` doesn't change. If it should follow the same rule, write an `impl Equatable` too.
- The `impl` has to stand in the file of the type, and the same goes for `Equatable`.

Two keys can be the same and still differ in the other fields. `map[key] = value` puts the new key into the map, and [`get_or_insert`](ref-maps.md#get_or_insert) keeps the old one. A `Set` keeps the value that was there first.

## In other modules

A trait has to be in the file of the call: declared in its module, or [imported](ref-modules.md#imports). Importing the module of the trait is enough too.

```kraken project
// file: main.kr
import { Shape, Circle } from "shapes"

fn main() { print(Circle.new(2.0).area()) }
// file: shapes.kr
pub trait Shape {
    fn area(&self) -> float
}

pub struct Circle {
    r: float

    pub fn new(r: float) -> Circle { return Circle(r: r) }
}

impl Shape for Circle {
    fn area(&self) -> float { return 3.0 * self.r * self.r }
}
//> 12
```

- `pub` goes before `trait`. The functions in a trait and an `impl` are as public as the trait, so they have no `pub`.
- An `impl` counts everywhere, and is never imported itself.

## The signature has to fit

A function in an `impl` has the same `self`, types and `fails` as in the trait. A [default value](ref-functions.md#default-values) stands only in the trait, and counts for every type. The parameters have the same names too, because a call can use them, as in `circle.grow(by: 2.0)`. If the code doesn't use one, put a `_` before it. The call still says `by`:

```kraken
trait Counter {
    fn add(&mut self, by: int)
}

struct Clicks { n: int }

impl Counter for Clicks {
    fn add(&mut self, _by: int) { self.n += 1 }
}

fn main() {
    let mut clicks = Clicks(n: 0)
    clicks.add(by: 5)
    print(clicks.n)
}
//> 1
```

What a result [can point into](ref-from.md), and what a function can store, has to be allowed by the trait. The `impl` can do less, but not more, because whoever calls it only sees the trait:

```kraken
trait Log {
    fn add(&mut self from line, line: &str)
}

struct Lines { all: [&str] }

impl Log for Lines {
    fn add(&mut self from line, line: &str) { self.all.push(line) }
}

struct Count { n: int }

impl Log for Count {
    fn add(&mut self, line: &str) { self.n += line.len() as int }
}

fn main() {
    let mut lines = Lines(all: [])
    let mut count = Count(n: 0)
    lines.add("one")
    count.add("one")
    print(lines.all, count.n)
}
//> ["one"] 3
```

## Not there yet

- Type parameters for a trait of your own, such as `trait Into[T]`. Only [`From`](ref-errors.md#to-another-type-of-error) of the library has one
- Traits that change `<` and loops. For loops, there is [`next`](ref-iterators.md)
