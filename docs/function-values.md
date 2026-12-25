# Function Values

Functions in Kraken are first-class values — you can store them in structs or lists, pass them to other functions, and return them.

---

## Writing a function type

A function's type looks just like its signature, minus the name:

```kraken
struct Request {
    path: str
}

struct Route {
    path: str
    handler: fn(&Request) -> str
}

fn home(r: &Request) -> str {
    return f"home {r.path}"
}

fn apply(f: fn(int) -> int, n: int) -> int {
    return f(n)
}

fn double(n: int) -> int {
    return n * 2
}

fn main() {
    let req = Request(path: str("/docs"))
    let route = Route(path: str("/"), handler: home)
    print(route.handler(&req))

    let ops = [double, double]
    print(apply(double, 4), ops[1](5))
}
//> home /docs
//> 8 10
```

Type syntax details:

- Full form: `fn(int, &str) -> bool fails str`.
- Parameter names are optional in function types and don't change the type (`fn(a: int) -> int` is the same type as `fn(int) -> int`).
- `?`, `fails`, and `from` attach to the nearest function type, so an optional function needs parentheses: `(fn(int) -> int)?`.

---

## What can be used as a function value

- Top-level functions (`double`)
- Imported module functions (`shapes.area`)
- Type-level functions (`User.new`)
- Methods (`User.is_empty` has type `fn(&User) -> bool`)
- Generic functions with explicit types (`first[int]`), or plain `first` when the expected type determines `T`

```kraken
struct User {
    name: str
    age: int

    fn is_adult(&self) -> bool {
        return self.age >= 18
    }
}

fn check_user(u: &User, pred: fn(&User) -> bool) -> bool {
    return pred(u)
}

fn main() {
    let ada = User(name: str("Ada"), age: 36)
    print(check_user(&ada, User.is_adult))
}
//> true
```

A few things to keep in mind:

- Built-in functions (like `print`), enum variants, and `main` can only be called directly — not stored as function values.
- Function values carry no captured state (no closures or anonymous lambdas yet). That means they auto-copy like numbers and never hold borrows.
- Functions can't be compared with `==`. Printing a function value shows its type (for example `<fn(i64) -> i64>`).

---

## Calling function values

Any expression that evaluates to a function can be called directly: `f(2)`, `handlers[i](&req)`, `route.handler(&req)`, or `pick("x")(2)`.

- Arguments are positional (no named arguments on function-value calls).
- The function expression is evaluated before its arguments.
- An optional function `(fn(int) -> int)?` has to be unwrapped with `else` before calling it.
- If a struct has both a method and a field with the same name, `r.name(...)` calls the method while `let f = r.name` reads the field. A local variable shadows a top-level function with the same name.

---

## `from` in function types

Without `from`, a function type returning a borrow is assumed to borrow from every compatible parameter — the same default as a normal `fn` signature.

To narrow it, name the parameters in the function type and add `from`. The same applies to `&mut` parameters that store a borrow:

```kraken
fn pick_first(names: &[str], key: &str) -> &str from names {
    for n in names {
        if n == key { return n }
    }
    return "none"
}

fn run_picker(
    picker: fn(names: &[str], key: &str) -> &str from names,
    names: &[str],
    key: &str,
) -> &str from names {
    return picker(names, key)
}

fn main() {
    let names = [str("Ada"), str("Grace")]
    let mut query = str("Grace")
    let found = run_picker(pick_first, &names, &query)
    query = str("other")   // allowed because `found` only borrows from `names`
    print(found, query)
}
//> Grace other
```

A function whose signature borrows or stores *less* than the expected function type can be passed directly (for example, a function returning a static `"ok"` fits a `fn(&str) -> &str`). Inside a container or mutable pointer (`[fn(...)]` or `&mut fn(...)`), the function type must match exactly.
