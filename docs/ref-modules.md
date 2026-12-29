# Modules

A module is a file or a folder of files. `import` uses another one, and `pub` says what others can see.

## Which files are a module

```text
src/
├── main.kr           the program
├── shapes.kr         module "shapes"
└── app/users/        module "app/users"
    ├── user.kr
    └── find.kr
```

- The folder of the file you run, or of the `entry` in [`kraken.toml`](tool-project.md), is the top folder.
- A file in the top folder is a module of its own.
- In every folder below, all `.kr` files directly inside are one module. They see each other's items without an import.
- Names of files and folders have letters, digits and `_`. Large and small letters have to be the same as in the `import`, on every system.
- `math.kr` and a folder `math/` with `.kr` files can't both be there.

```kraken project
// file: main.kr
import "shapes"
import { User, find as find_user } from "app/users"

fn main() {
    print(shapes.area(&shapes.Circle(radius: 2.0)))
    print(find_user(&[User.new("Ada")], "Ada"))
}
// file: shapes.kr
pub struct Circle { pub radius: float }

pub fn area(circle: &Circle) -> float { return 3.0 * circle.radius * circle.radius }
// file: app/users/user.kr
pub struct User {
    pub name: str

    pub fn new(name: &str) -> User { return User(name: name.copy()) }
}
// file: app/users/find.kr
pub fn find(users: &[User], name: &str) -> bool {
    for user in users {
        if user.name == name { return true }
    }
    return false
}
//> 12
//> true
```

## Imports

Imports stand at the top of a file and count for that file only. The path always starts at the top folder.

| Import | Use it as |
| :--- | :--- |
| `import "net/http"` | `http.Client` |
| `import "net/http" as web` | `web.Client` |
| `import Client from "net/http"` | `Client` |
| `import Client as Web from "net/http"` | `Web` |
| `import { Client, get as fetch } from "net/http"` | `Client`, `fetch` |

- Structs, enums, traits, functions and constants can be imported. Methods and variants come with their type. The functions of a [trait](ref-traits.md#in-other-modules) can be called where the trait is imported.
- Paths that start with `std/` are the [library](std-overview.md) of Kraken.
- `import "colors"` can also be [a library of your own](libraries.md), if `kraken.toml` names it.
- An import can't have the name of something else in the module. Use `as`.
- Two modules can't import each other, also not through a third one.
- The compiler warns about an import that isn't used. `kraken lint --fix` removes it.

## pub

Everything is private to its module, unless it has a `pub`. It goes before `struct`, `enum`, `trait`, `fn`, `const`, a field or a method.

```kraken project-error
// file: main.kr
import "bank"

fn main() {
    let account = bank.open()
    print(account.balance)
}
// file: bank.kr
pub struct Account { balance: int }

pub fn open() -> Account { return Account(balance: 5) }
```

```text
error: field `balance` of `bank.Account` is private
  = help: make it public with `pub` where `balance` is declared
```

- The variants of a `pub enum` can always be seen.
- A struct with a private field can't be made with `Account(...)` in another module. Give it a method such as `new`.
- `==`, `.copy()` and `print` work everywhere, also with private fields.
- A `pub` item can't show a private type in its signature.
- [Generic code](ref-generics.md) follows the rules of the module it stands in. If a function of another module reads `x.name` and `T` is your `User`, then `name` has to be `pub`.
