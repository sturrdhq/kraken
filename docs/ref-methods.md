# Methods

A method is a function that belongs to a type. It stands in the struct or enum, after the fields or variants.

## Syntax

```kraken
struct Counter {
    name: str
    count: int

    fn new(name: &str) -> Counter { return Counter(name: name.copy(), count: 0) }

    fn is_empty(&self) -> bool { return self.count == 0 }

    fn add(&mut self, by: int) { self.count += by }

    fn finish(self) -> str { return f"{self.name}: {self.count}" }
}

fn main() {
    let mut visits = Counter.new("visits")
    visits.add(3)
    print(visits.is_empty(), visits.count)
    print(visits.finish())
}
//> false 3
//> visits: 3
```

## self

The first parameter says how the method uses the value.

| | What the method does | Needs |
| :--- | :--- | :--- |
| `&self` | Reads it | Any value |
| `&mut self` | Changes it | `let mut`, or a `&mut` |
| `self` | Takes it, so it can't be used afterwards | A value you own |
| no `self` | Belongs to the type, and is called on its name: `Counter.new(...)` | |

`visits.add(3)` borrows `visits` by itself. There is no need for `(&mut visits).add(3)`.

## Rules

- A method works on a variable, a field, an item of a list and a pointer.
- A method can have the same name as a field. `x.name()` calls the method, and `x.name` reads the field.
- A method can't be called `copy`, because every type has a [`.copy()`](ref-ownership.md#copy) already.
- A function in an enum can't have the name of one of its variants.
- Methods stand in the type itself. To give new functions to a type that you didn't write, use a [trait](ref-traits.md).
- A method can have [type parameters](ref-generics.md) of its own.

## equals

`==` compares every field. A type can have its own rule instead:

```kraken
struct Name {
    text: str

    fn equals(&self, other: &Name) -> bool {
        return self.text.to_lower() == other.text.to_lower()
    }
}

fn main() {
    let a = Name(text: "Ada")
    let b = Name(text: "ADA")
    print(a == b, a != b, [a.copy()] == [b.copy()])
}
//> true false true
```

- The signature is always `fn equals(&self, other: &Type) -> bool`.
- It is also used for values inside others: in lists, maps, optionals, structs and enums, and by [`contains`](ref-lists.md#contains).
- `self == other` inside it is an error, because it would call itself forever.
- [`same_place(self, other)`](ref-built-in-functions.md#same_place) asks if both are the same value in memory, which is a quick first check for large values.
- It needs no `pub`. `==` works in every module.
- `impl Equatable for Name` with the same function does the same. [Generic code](ref-traits.md#equatable) can then ask for it with `[T: Equatable]`.
- A type with its own rule can't be the key of a map by itself. An [`impl Hashable`](ref-traits.md#hashable) says what counts there.

## Methods with a special meaning

| Method | What it is for |
| :--- | :--- |
| `fn equals(&self, other: &T) -> bool` | [`==`](#equals) |
| `fn next(&mut self) -> T?` | [`for` loops](ref-iterators.md) |
| `auto fn close(self)` | Runs [at the end](ref-closing.md) by itself |
