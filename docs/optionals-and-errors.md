# Optionals and Errors

There is no `null`, and there are no exceptions. The type says if a value can be missing or a call can fail, and the compiler makes sure that you handle it.

## A value that can be missing

`User?` is a `User` or `none`. `else` says what happens if it is `none`:

```kraken
struct User { name: str, age: int }

fn find(users: &[User], name: &str) -> &User? from users {
    for user in users {
        if user.name == name { return user }
    }
    return none
}

fn main() {
    let users = [User(name: "Ada", age: 36)]

    let ada = find(&users, "Ada") else {
        print("not there")
        return
    }
    print(ada.age)
}
//> 36
```

After the `else`, `ada` is a `&User` without the `?`. That is why the block has to leave: with `return`, `fail`, `break` or `continue`.

You can also give another value:

```kraken
fn main() {
    let ports = ["web": 80]
    print(ports.get("web").copy() else 8080)
    print(ports.get("api").copy() else 8080)
}
//> 80
//> 8080
```

## Only if it is there

`if let` runs a block when there is a value, and gives it a name:

```kraken
fn main() {
    let first = "42".parse_int()
    if let n = first { print("a number:", n) } else { print("no number") }
}
//> a number: 42
```

## Take a value out

`take` moves the value out and leaves `none` behind:

```kraken
fn main() {
    let mut waiting: str? = "job 1"
    let job = waiting.take() else { return }
    print(job, waiting.is_none())
}
//> job 1 true
```

All details: [Optionals](ref-optionals.md)

## A call that can fail

`fails` says which type the error has. `fail` ends the function with an error.

```kraken
fn half(n: int) -> int fails str {
    if n % 2 != 0 { fail f"{n} is odd" }
    return n / 2
}

fn quarter(n: int) -> int fails str {
    return try half(try half(n))
}

fn main() {
    print(half(10) else 0)

    let q = quarter(10) else err {
        print("failed:", err)
        return
    }
    print(q)
}
//> 5
//> failed: 5 is odd
```

There are three ways to call such a function:

| Way | What happens on an error |
| :--- | :--- |
| `try half(n)` | Your function ends with the same error, or with [one made out of it](ref-errors.md#to-another-type-of-error) |
| `half(n) else err { ... }` | The block runs, and `err` is the error |
| `half(n) else 0` | You get another value |

## Errors with more than a text

An error can have any type. With an enum, the caller can see what went wrong:

```kraken
enum LoginError {
    UnknownUser
    Locked(minutes: int)
}

fn login(name: &str) -> int fails LoginError {
    if name == "eve" { fail LoginError.Locked(minutes: 5) }
    if name != "ada" { fail LoginError.UnknownUser }
    return 1
}

fn main() {
    for name in ["ada", "eve", "bob"] {
        let id = login(name) else err {
            when err {
                Locked(minutes) { print("try again in", minutes, "minutes") }
                UnknownUser { print("no such user") }
            }
            continue
        }
        print("user", id)
    }
}
//> user 1
//> try again in 5 minutes
//> no such user
```

## Both at once

A search in a file can fail, or find nothing. That is `-> User? fails str`. Handle the error first, and then the `none`:

```kraken
fn find(id: int) -> str? fails str {
    if id < 0 { fail "bad id" }
    if id == 0 { return none }
    return "Ada"
}

fn show(id: int) fails str {
    let found = try find(id)
    let name = found else { print("nobody"); return }
    print(name)
}

fn main() {
    for id in [1, 0, -1] {
        show(id) else err { print("error:", err); continue }
    }
}
//> Ada
//> nobody
//> error: bad id
```

All details: [Errors](ref-errors.md)

## When to use which

| Situation | Use |
| :--- | :--- |
| Not there is normal, such as a search | `T?` |
| The caller should know why | `fails` |
| It can only happen through a mistake in the program | A [panic](ref-panics.md), for example with `assert` |

## Next

[Ownership and Borrowing](ownership-and-borrowing.md): who frees a value, and how to use it without owning it.
