# Modules and Imports

A program can have many files and folders. Each one is a module. Everything in it is private, until you write `pub` in front.

## A program with three files

```kraken project
// file: shapes.kr
pub struct Circle {
    pub radius: float
}

pub fn area(c: &Circle) -> float {
    return 3.14159 * c.radius * c.radius
}

// file: app/users/user.kr
pub struct User {
    pub name: str
    visits: int

    pub fn new(name: str) -> User {
        return User(name: name, visits: 0)
    }
}

// file: app/users/find.kr
pub fn find(users: &[User], target: &str) -> bool {
    for u in users {
        if u.name == target { return true }
    }
    return false
}

// file: main.kr
import "shapes"
import { User, find as find_user } from "app/users"

fn main() {
    let c = shapes.Circle(radius: 2.0)
    print(shapes.area(&c))

    let u = User.new("Ada")
    print(u.name, find_user(&[u.copy()], "Ada"))
}
//> 12.56636
//> Ada true
```

- `pub` lets other modules use something.
- All paths start at the folder of `main.kr`, also in files that are deeper.
- The files in a folder are **one** module together. They see each other without an import.

## Ways to import

| Import | Then you write |
| :--- | :--- |
| `import "app/users"` | `users.find()` |
| `import "app/users" as people` | `people.find()` |
| `import User from "app/users"` | `User` |
| `import { User, find as search } from "app/users"` | `User`, `search()` |

Imports stand at the top and count for that file only. The [library](std-overview.md) starts with `std/`, as in `import "std/json"`.

Two modules can't import each other. Put what both need into a third one.

## Private fields

A field without `pub` can only be used in its own module. That way, nobody can bring a value into a wrong state from outside:

```kraken project-error
// file: secret.kr
pub struct Boxed {
    value: int

    pub fn make(v: int) -> Boxed { return Boxed(value: v) }
}

// file: main.kr
import Boxed from "secret"

fn main() {
    let b = Boxed.make(42)
    print(b.value)
}
```

```text
error: field `value` of `secret.Boxed` is private
 --> main.kr:5:13
  |
5 |     print(b.value)
  |             ^^^^^ private field
  |
 ::: secret.kr:2:5
  |
2 |     value: int
  |     ----- defined here without `pub`
  = help: make it public with `pub` where `value` is declared
```

If a struct has a private field, other modules can't make one with `Boxed(...)`. They need a function for it, such as `Boxed.make`.

All details: [Modules](ref-modules.md). To share code between several programs, make a [library](libraries.md). For the name, version and C files of a program, see [Project File](tool-project.md).

## Next

You know the whole language now. Go on with the [Cookbook](cookbook.md), or build a [web app](building-web-apps.md).
