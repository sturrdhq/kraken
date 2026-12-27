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

## Give it more to work with

A function value can't use variables from around it. There are no closures. Pass what it needs as one more argument:

```kraken
fn at_least(n: int, limit: int) -> bool { return n >= limit }

fn keep(numbers: &[int], test: fn(int, int) -> bool, value: int) -> [int] {
    let mut out: [int] = []
    for n in numbers {
        if test(n, value) { out.push(n) }
    }
    return out
}

fn main() {
    print(keep(&[5, 12, 8, 20], at_least, 10))
}
//> [12, 20]
```

The library does the same. For example, [`Mutex.update_with`](std-sync.md#mutexupdate_with) takes a function and a value for it.

All details: [Function Types](ref-function-types.md)

## Next

[Modules and Imports](modules-and-imports.md): programs with more than one file.
