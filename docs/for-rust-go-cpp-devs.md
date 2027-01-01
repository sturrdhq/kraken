# For Rust, Go and C++ Developers

What you already know, and what is different. For the syntax side by side, see the [Cheat Sheet](cheat-sheet.md).

## If you know Rust

Ownership, moves, `&` and `&mut` work as you expect.

| Rust | Kraken |
| :--- | :--- |
| `String`, `&str` | `str`, `&str` |
| `"hi".to_string()`, `"hi".into()` | [Nothing](ref-text.md#where-a-str-is-needed): text in quotes becomes a `str` where one is needed |
| `name.to_string()`, `name.into()` | `name.copy()` |
| `Vec<T>`, `&[T]` | `[T]`, `&[T]` |
| `*r + 1`, `takes(*r)` for `r: &i32` | [`r + 1`, `takes(r)`](ref-borrowing.md#a-pointer-to-a-number) for `r: &int`. Only a change needs the `*`: `*n += 1` |
| `HashMap<K, V>` | `[K: V]` |
| `Option<T>` | `T?` |
| `Result<T, E>` and `?` | `-> T fails E` and `try` |
| `*m.entry(key).or_insert(0) += 1` | [`*m.get_or_insert(key, 0) += 1`](ref-maps.md#get_or_insert) |
| `x.unwrap_or(0)`, `let Some(x) = y else {}` | `x else 0`, `let x = y else {}` |
| `x.unwrap_or_else(\|e\| { log(e); 0 })` | [`x else e { log(e); 0 }`](optionals-and-errors.md#go-on-after-an-error) |
| `if let Ok(x) = f() {} else {}`, `match` with `Ok` and `Err` | [`if let x = f() {} else err {}`](ref-if.md#if-let-with-a-call-that-can-fail) |
| `b'a'`, `b"GET"` | [`'a'`](ref-bool-and-char.md#a-letter-as-a-byte) and [`"GET"`](ref-bytes.md#text-in-quotes), where bytes are needed |
| `str::from_utf8(&data)` | [`data.text()`](ref-bytes.md#text-1) |
| `xs.iter().sum::<i64>()`, `xs.iter().max()` | [`xs.sum()`, `xs.max()`](ref-lists.md#sum) |
| `match` | `when` |
| `.clone()` | `.copy()` |
| `impl Default` and `..Default::default()`, or a builder | [Default values](ref-structs.md#default-values) for fields and [parameters](ref-functions.md#default-values): `port: int = 8080` |
| `Box<Node>` | Nothing: `next: Node?` just works |
| `impl Display` and `impl Debug` | One trait for both: [`impl Debug`](ref-traits.md#debug) with `fn string(&self) -> str` |
| `trait` and `impl Shape for Circle` | The same, also with `Self` and functions with code. See [Traits](ref-traits.md) |
| `fn total<T: Shape>(x: &[T])` | `fn total[T: Shape](x: &[T])` |
| `#[derive(PartialEq, Eq, Hash)]` | Nothing: `==` works with every struct, and [most can be keys](ref-maps.md#which-types-can-be-keys) |
| `impl PartialEq` | [`impl Equatable`](ref-traits.md#equatable) with `fn equals(&self, other: &User) -> bool` |
| `impl Hash` and `impl Eq`, for a key | [`impl Hashable`](ref-traits.md#hashable): one function says what counts, so the two can't disagree |
| `<T: Eq + Hash>` | `[T: Hashable]` |
| `#[derive(Serialize, Deserialize)]` | Nothing: [JSON](std-json.md) works with every struct |
| `impl Serialize`, `impl Deserialize` | `encode` and `decode` in an [`impl Codable`](std-json.md#a-form-of-its-own) |
| `impl From<X> for AppError` | [`impl From[X] for AppError`](ref-errors.md#to-another-type-of-error), which `try` uses as `?` does. An error with a text goes into `fails str` without it |
| `impl Drop` | `auto fn close(self)` |
| `thread::spawn(move \|\| f(x)).join()` | [`sync.spawn(\|\| f(x)).wait()`](std-sync.md#wait-for-a-result) |
| `RUST_BACKTRACE=1` | Nothing: a [panic](ref-panics.md#what-it-looks-like) always lists the functions |
| `Arc<T>`, `Mutex<T>` | `Shared[T]`, `Mutex[T]` |
| `for x in &rx` | [`for x in c.receiver`](ref-loops.md#over-a-channel). The receiver still works after it |
| `Arc::clone(&x)`, `tx.clone()` | [`x.share()`](std-sync.md#share), only on things that are made to be shared |
| `format!("{x}")` | `f"{x}"` |

**A function always needs `return`.** The last line isn't the result by itself: `fn next(n: int) -> int { return n + 1 }`. A closure with `{ }` needs it too, and `|x| x * 2` doesn't. A block that gives a value, such as in an `if`, ends with the value itself, as in Rust.

**No lifetimes.** Where Rust needs `'a`, you name the parameter that a borrow comes from:

```kraken
struct Doc { title: str, views: int }

fn headline(doc: &Doc, _other: &str) -> &str from doc.title { return &doc.title }

fn main() {
    let mut doc = Doc(title: "Kraken", views: 1)
    let title = headline(&doc, "")
    doc.views += 1          // allowed: only `doc.title` is borrowed
    print(title, doc.views)
}
//> Kraken 2
```

**Limits are optional.** `fn larger[T](a: T, b: T)` can use `>` without saying so, and the compiler checks each version. With `[T: Shape]`, it can only use what the trait has, as in Rust. There is no `dyn`. A type's own methods stand inside it, without an `impl`.

**Closures** look the same, but there is no `move`, and no `Fn`, `FnMut` or `Box<dyn Fn>`. The type of the parameter says it: `&fn(int)` only reads, `&mut fn(int)` can change, and `fn(int)` can be kept and owns what it uses. See [Closures](ref-closures.md).

**No `async`.** Every function can wait. See [Concurrency](concurrency.md).

**No `unwrap`.** Say what happens instead, with `else`. For a mistake in the program, there is `assert`.

## If you know Go

| Go | Kraken |
| :--- | :--- |
| `x := 1` | `let x = 1`, and `let mut x = 1` to change it |
| `(T, error)` and `if err != nil` | `-> T fails E` and `try` |
| `if x, err := f(); err == nil {} else {}` | [`if let x = f() {} else err {}`](ref-if.md#if-let-with-a-call-that-can-fail) |
| `nil` | `none`, only for types with a `?` |
| A struct with options, or `WithPort(443)` | [Default values](ref-functions.md#default-values): `fn serve(host: &str, port: int = 8080)` |
| `[]T`, `map[K]V` | `[T]`, `[K: V]` |
| `go f(x)` | `sync.spawn(\|\| f(x))` |
| `make(chan T, 8)` | `sync.channel[T](8)`, with a sender and a receiver |
| `for x := range ch`, `close(ch)` | [`for x in c.receiver`](ref-loops.md#over-a-channel), `c.sender.close()` |
| `defer f.Close()` | Nothing: a file closes itself |
| Capital letter to export | `pub` |
| `func Total[T Shape](x []T)` | `fn total[T: Shape](x: &[T])` |
| `json.Marshal`, `json.Unmarshal` | `json.stringify`, `json.parse`, see [`std/json`](std-json.md) |
| `` `json:"user_id,omitempty"` `` | [`Field.Name("user_id")`, `Field.OmitEmpty`](std-json.md#other-names-and-fields-that-arent-always-written) |
| `MarshalJSON`, `UnmarshalJSON` | `encode` and `decode` in an [`impl Codable`](std-json.md#a-form-of-its-own) |
| `func (p Point) String() string` | [`impl Debug`](ref-traits.md#debug) |
| Interfaces | [Traits](ref-traits.md), with an `impl` for each type. A trait is not a type, so for a list of different types use an [enum](ref-enums.md) |

**No garbage collector.** Every value has one owner, and is freed with it. Passing a value to a function gives it away. To lend it, write `&x`, or `&mut x` if the function should change it.

**No data races.** The compiler doesn't let two tasks have the same memory, so you don't need `-race`.

**You can't ignore an error by accident.** Then the program doesn't compile.

```kraken
fn parse_port(text: &str) -> int fails str {
    let n = text.parse_int() else { fail "not a number" }
    if n < 1 || n > 65535 { fail "out of range" }
    return n
}

fn address(host: &str, port: &str) -> str fails str {
    return f"{host}:{try parse_port(port)}"
}

fn main() {
    print(parse_port("bad") else 8080)
    print(address("127.0.0.1", "9000") else err { print(err); return })
}
//> 8080
//> 127.0.0.1:9000
```

## If you know C++

| C++ | Kraken |
| :--- | :--- |
| `std::string`, `std::string_view` | `str`, `&str` |
| `std::vector<T>`, `std::span<const T>` | `[T]`, `&[T]` |
| `std::unique_ptr<Node>` | Nothing: `next: Node?` just works |
| `const T&`, `T&` | `&T`, `&mut T` |
| `std::move(x)` | `x` |
| A copy, `T b = a` | `let b = a.copy()` |
| `~T()` | `auto fn close(self)` |
| `std::optional<T>` | `T?` |
| `throw` and `catch` | `fail`, `try` and `else` |
| `template <typename T>` | `fn name[T]` |
| `template <Shape T>` with a concept | `fn name[T: Shape]` with a [trait](ref-traits.md#in-generic-code) |
| `operator<<` for a type | [`impl Debug`](ref-traits.md#debug) |
| A class with virtual functions | A [trait](ref-traits.md), or an [enum](ref-enums.md) for different types in one list |
| `static_cast<int>(x)` | `x as int` |
| `std::accumulate`, `std::max_element` | [`xs.sum()`, `xs.max()`](ref-lists.md#sum) |
| `void serve(std::string_view host, int port = 8080)` | `fn serve(host: &str, port: int = 8080)`. A call can [leave out one in the middle](ref-functions.md#default-values): `serve("a", tls: true)` |

**Values move by default.** You can't use the old variable after that. The compiler says so.

**A reference never leads to nothing.** The compiler checks that a value lives longer than every borrow of it.

**An index is checked.** A wrong one stops the program with a [panic](ref-panics.md) instead of reading other memory.

**No headers.** A file or a folder is a module. See [Modules](modules-and-imports.md).

Cleaning up works as with a destructor, but you can also do it earlier:

```kraken
struct Lease {
    id: str

    auto fn close(self) { print("released", self.id) }
}

fn main() {
    let db = Lease(id: "db")
    let lock = Lease(id: "lock")
    lock.close()
    print("working with", db.id)
}
//> released lock
//> working with db
//> released db
```

## Next

- [Tour](tour.md): the language in a few minutes.
- [Ownership and Borrowing](ownership-and-borrowing.md) and [Where Borrows Come From](from-clauses.md): the part that is most different.
