# Modules and Imports

You can split a Kraken program across files and folders. Every file or folder is a module, and everything inside it is private by default until you mark it `pub`.

---

## How folders map to modules

```text
src/
├── main.kr           program entry: kraken run src/main.kr
├── shapes.kr         module "shapes"
└── app/users/        module "app/users"
    ├── user.kr
    └── find.kr
```

- **The top folder** is the folder of the file you run (`src/` above). Every `import` path starts from that top folder, no matter which file the import is written in.
- **Top-level files** (like `shapes.kr`) are each a module by themselves.
- **Subfolders** (like `app/users/`) group all `.kr` files directly inside them into **one** module. `user.kr` and `find.kr` see each other's items without importing anything.
- You can't have both `math.kr` and a folder `math/` containing `.kr` files at the same time.
- File and folder names use ASCII letters, digits, and `_`, and capitalization must match the `import` path exactly on every OS. `std` is reserved for the standard library.
- When `kraken check`, `kraken lint`, or your editor opens a file without `fn main`, Kraken walks upward to the nearest folder containing `main.kr` (stopping at `.git`) to find the top folder.

---

## A complete multi-file example

Here is a three-file program showing top-level modules, folder modules, `pub`, and imports:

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

    let u = User.new(str("Ada"))
    print(u.name, find_user(&[u.copy()], "Ada"))
}
//> 12.56636
//> Ada true
```

---

## Import forms

Imports go at the top of a file and apply only to that file:

| Import syntax | How you use it |
| :--- | :--- |
| `import "net/http"` | `http.Client`, `http.get(...)` |
| `import "net/http" as web` | `web.Client`, `web.get(...)` |
| `import Client from "net/http"` | `Client` |
| `import Client as Web from "net/http"` | `Web` |
| `import { Client, get as fetch } from "net/http"` | `Client`, `fetch` |

A few quick rules:

- You can import structs, enums, functions, and `pub const` constants. Methods and enum variants come along with their type.
- An import can't collide with another import, a built-in, or an item in the same module — rename it with `as` when you need to.
- A local variable shadows an import with the same name, just like it shadows a function or type.
- Circular imports between modules are rejected at compile time.

### Bundled standard library (`std/...`)

Sixteen standard library modules are embedded directly in the `kraken` binary and work from any folder with zero setup or manual copying:

- **Pure Kraken (10):** `"std/collections"`, `"std/docs"`, `"std/encoding"`, `"std/hash"`, `"std/http"`, `"std/json"`, `"std/markdown"`, `"std/path"`, `"std/template"`, `"std/toml"`.
- **C-runtime-backed (6):** `"std/clock"`, `"std/exec"`, `"std/fs"`, `"std/net"`, `"std/os"`, `"std/sqlite"`.

Cross-module stdlib imports resolve automatically and never collide with local files — for example, you can have your own `path.kr` (`import "path" as my_path`) in the same file as `import { join } from "std/path"`. Importing `"std"` on its own or mistyping a module name (like `"std/htp"`) prints the available `"std/..."` modules and suggests close matches. Concurrency (`std/sync`, `spawn`, `Channel[T]`, `Mutex[T]`, `Shared[T]`) is still being wired in.

---

## Visibility (`pub`)

Everything is private to its module unless marked `pub`. You can put `pub` on a `struct`, `enum`, `fn`, `const`, struct field, or method. All variants of a `pub enum` are automatically visible.

- Outside its module, a private field can't be read, mutated, borrowed, or named in a `from` clause.
- If a `pub struct` has any private field (like `visits` on `User` above), other modules can't construct it directly with `User(...)` — they have to call a `pub` constructor like `User.new(...)`. Built-in `==`, `.copy()`, and `print` still work.
- A `pub` item can't expose a private type in its parameters, return type, `fails` type, `pub` fields, or variants.
- Generic code obeys the module where it is written: if a library function reads `x.name` on your `User`, `name` has to be `pub`.

Trying to read a private field from another module is refused:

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
error: `value` is a private field of `secret.Boxed`, so only its module can use it
```

---

## Current v0.1 limits

Until `kraken.toml` arrives:

- A library folder with no `main.kr` above it treats each file you check standalone as its own top folder. (That's why `stdlib/` keeps a small `stdlib/main.kr` at its root so sibling files in `stdlib/collections/` see each other in the editor.)
- Any file with its own `fn main` acts as a standalone program with its own folder as the top folder; inside an imported module, `main` is just a regular private function.
- `import *` and re-exporting imports are planned for a later step.
