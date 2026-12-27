# Function Values

A function is a value too. You can pass it to another function, or keep it in a list or a struct.

## Pass a function

```kraken
fn double(n: int) -> int { return n * 2 }
fn square(n: int) -> int { return n * n }

fn change(numbers: &mut [int], f: fn(int) -> int) {
    for n in numbers { *n = f(*n) }
}

fn main() {
    let mut numbers = [1, 2, 3]
    change(&mut numbers, double)
    change(&mut numbers, square)
    print(numbers)
}
//> [4, 16, 36]
```

The type looks like the function without its name: `fn(int) -> int`.

## In a list or a struct

```kraken
struct Command {
    name: &str
    run: fn(&str) -> str
}

fn hello(name: &str) -> str { return f"Hello, {name}" }
fn shout(name: &str) -> str { return name.to_upper() }

fn main() {
    let commands = [Command(name: "hello", run: hello), Command(name: "shout", run: shout)]
    for command in &commands { print(command.name, "->", command.run("Ada")) }
}
//> hello -> Hello, Ada
//> shout -> ADA
```

Methods work as well. If a struct `User` has a method `text(&self) -> str`, then `User.text` is a value of the type `fn(&User) -> str`.

## Write it where you need it

A closure is a function without a name. It stands right in the call, and can use the variables around it:

```kraken
fn keep(numbers: &[int], test: &fn(int) -> bool) -> [int] {
    let mut out: [int] = []
    for n in numbers {
        if test(n) { out.push(n) }
    }
    return out
}

fn main() {
    let limit = 10
    print(keep(&[5, 12, 8, 20], |n| n >= limit))
}
//> [12, 20]
```

`&fn` means that `keep` only uses the closure during the call. With `&mut fn`, the closure can change variables around it.

## Keep a closure

Without the `&`, a closure can be kept or given back. It then owns what it uses:

```kraken
fn greeter(greeting: str) -> (fn(&str) -> str) {
    return |name| f"{greeting}, {name}"
}

fn main() {
    let hello = greeter("Hello")
    print(hello("Ada"), hello("Alan"))
}
//> Hello, Ada Hello, Alan
```

All details: [Closures](ref-closures.md), [Function Types](ref-function-types.md)

## Next

[Modules and Imports](modules-and-imports.md): programs with more than one file.
