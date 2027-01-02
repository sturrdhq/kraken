# Changelog

Until Kraken 1.0, the middle number goes up with a change that breaks programs, and the last number with everything else, as Cargo does it for Rust. Each change that breaks programs is listed here with the old and the new form. The compiler has a message for the old form that says what to write, or this list says why it can't.

`kraken --version` shows the version, and the commit and day of the compiler: `kraken 0.2.0 (d9cdaff0, 2026-12-27)`.

## Next

What comes with the next version. Each branch adds its line here, and the heading gets the number when the version is made.

### New

- **`kraken test` checks the examples in the comments of a library.** An example is a block that begins with ` ```kraken ` in a `///` comment in `src`. It is a file of its own, with its imports, and its mistakes are shown with their line in the comment. It can be a whole program, or only some lines without `fn main`. If it has lines with `//>`, it also runs and has to print exactly these lines. `error`, `panic`, `lint`, `old`, `check`, `run` and `mac` behind `kraken` mean the same as in the pages of Kraken. ` ```text ` isn't checked. Programs have no such examples, because nobody can import them. `kraken publish` runs the tests, so it stops if an example is wrong.

### Faster

- **`==` of two `Json` takes much less time.** For equal objects with the names in another order, it's 24% to 81% less on a Mac with an M1 Pro, 29% to 86% less on Linux with an AMD processor, and 14% to 79% less with an ARM processor. In the same order, it's 41% to 82% less on all three. Nothing changes in the answers. A small program that compares `Json` gets about 30% larger, all others stay the same.
- **Requests have their turn sooner beside a large calculation in many tasks.** If a task starts others and waits for them, and each of these does the same, the program began far more of them at the same time than it needs, as soon as each one calculates for a while. Now it only begins as many as with short tasks. On a server with an AMD EPYC and four processors, requests that start two tasks each and come beside such a calculation take 45% to 80% less time in the middle, and the program needs about 30% less memory. The calculation itself takes as long as before.

### Repaired

- **`read_file` reads until the end, also if the system doesn't know the size of a file.** For files in `/proc` on Linux, the built-in `read_file` gave an empty text and no error, and for a pipe it failed. Now it reads both, as `fs.read_file` does, and a pipe can have up to 64 MiB. `fs.read_file` and `fs.read_bytes` gave only the first 16 bytes of some settings, such as `/proc/sys/net/ipv4/tcp_rmem`. Small files take less time with the built-in `read_file`: about 10% less on a Mac with an M1 Pro, and 20% to 25% less on an AMD EPYC with Linux.
- **`fs.read_file` needs much less stack on Linux.** Each call took 12 KB, so functions that call each other and read files only got 900 levels deep in our test. Now it's 29,000.
- **On a Mac, `kraken test` no longer leaves a folder behind for each file with tests.** They were in the folder for temporary files, with names such as `kraken_test_2592_1798879654211554000_0.dSYM`.
- **A safe program with a pointer to a pointer is no longer refused.** With a `&mut &mut [int]` in a struct, a function that got a `&mut [int]` from it counted as one that could keep something in the pointer on the way there. It only gets to the numbers, so the struct can be used again after the call. And the result of a method that is called through a pointer out of a list, as in `let x = &texts[0]` and then `x.split(" ")`, no longer keeps that list from changing.
- **The order of the texts in a closure no longer matters**: if one place in a closure gives or fails with a text in quotes and another one with a text that is built, such as `fail "not found"` and then `fail f"no {name}"`, the text in quotes becomes a `str` too. Before, that only worked if the built text came first.
- **The pages of a library have no empty columns any more.** If no field has a comment, the table of a struct only has its fields. The same counts for the variants of an enum, and for the list at the top of a module. That is for `kraken docs --html` and for the list of packages.

## 0.9.0

JSON is written as it looks, libraries can have C code, and there is a list of libraries that everybody can search. `kraken check` needs much less work for most programs. Three changes break programs, and all of them are about JSON.

### Changes that break programs

- **`==` of two `Json` ignores the order of the names in an object**: `["ok": true, "id": 1] == ["id": 1, "ok": true]` is true now. Of a name that is there twice, only the last value counts, as in `get`. The order in a list still counts. If your program needs the order, compare the texts: `a.to_text() == b.to_text()`.
- **`print` shows a `Json` as JSON**: `print(data)` and `f"{data}"` give `{"ok":true}`, and no longer `Json.Object([Member(..)])`. A struct with a `Json` in it shows JSON there too: `Page(id: 1, more: {"ok":true})`.
- **`Response.json` takes a `Json`**, and a text that is JSON already goes to `Response.json_text`. Before: `Response.json(Status.Ok, &text)`. Now: `Response.json_text(Status.Ok, &text)`, or with the values themselves: `Response.json(Status.Ok, ["ok": true])`. A text in `Response.json` is an error that shows the new line, because it would be sent in quotes.

### New

**JSON is written as it looks.** Where a `Json` is needed, `["ok": true]` is an object, `[1, "a"]` an array, and `none` is null. Numbers, texts, lists, maps, optionals and your own structs and enums become the same JSON that `json.stringify` writes for them. The names keep their order, the values can have different types, and the same name twice is an error:

```kraken
import { Json } from "std/json"

struct User { id: int, name: str }

fn answer(user: User, tags: &[str]) -> Json {
    return ["ok": true, "count": tags.len(), "user": user, "tags": tags.copy(), "note": none]
}

fn main() {
    print(answer(User(id: 1, name: "Ada"), &["a", "b"]).to_text())
}
```

Each value moves into the JSON, as into a list. So a text or a list from a variable that you still need gets a `.copy()`. Without a type that says `Json`, `["a": 1]` stays a map. The long form with `Json.Object([Member(..)])` still works in this version, and goes away in the one after it. `kraken lint` says so at each place (`old-json`), and `kraken lint --fix` writes the short form wherever the program does exactly the same with it.

It works in closures, in comparisons and in `json.stringify` too:

```kraken
import { Json } from "std/json"
import "std/json"

struct User { id: int, name: str }

fn main() {
    let users = [User(id: 1, name: "Ada")]
    let page: Json = ["users": users.map(|u| ["id": u.id, "name": u.name.copy()])]
    print(page == ["users": [["id": 1, "name": "Ada"]]])
    print(json.stringify(&["ok": true, "count": users.len()]))
}
```

If a map has values of different types and nothing says `Json`, the message shows where to write it. `kraken lint` has a new hint, `json-of-text`, for a text in a variable that becomes a whole `Json`: it is one JSON text, and isn't read as JSON.

A function of your own can have `Json` as the type for a value that nothing else says anything about: with `fn show[T = Json](value: &T)`, `show(&["a": 1])` now gets a `Json` and no map. So a `print` in it shows the JSON, and the names keep their order.

**JSON is read and changed without `Json.Object`.** `items()` gives the values of an array, and `members()` the names and values of an object. For anything else there are none, so a loop over them needs no check before it. `set`, `add`, `push`, `remove`, `get_mut` and `at_mut` change a value where it is:

```kraken
import { Json } from "std/json"

fn main() {
    let mut config: Json = ["port": 80, "hosts": ["a"]]
    config.set("port", 8080)
    if let hosts = config.get_mut("hosts") { hosts.push("b") }
    for member in config.members() { print(member.name, member.value) }
    print(config)
}
```

`kind()` is for a `when` over everything that a value can be, such as `when data.kind() { Int(n) { .. } Str(text) { .. } _ { .. } }`. `set`, `add` and `push` stop the program if the value is of another kind, as an index that is too large does. So ask `kind()` first if the JSON comes from somewhere else. `when data { Object(members) { .. } }` still works in this version, and `kraken lint --fix` writes the `kind()` into a `when` that only reads.

- **A library can have C code.** `[c]` in its `kraken.toml` and `extern "C"` work as in a program, so a library can bring C files, or use a C library of the system. Each one is built with its own headers. Everything in the folders of `sources` and `include` belongs to it, and these have to be inside of its own folder. `folders` is only for its own tests and examples: a program that uses the library says itself where a C library is.
  - C code can do everything, and Kraken can't check it. So `kraken add` and `kraken update` ask before they bring it into your program for the first time, also if another library needs it. Without a terminal, they need `--allow c`. `kraken.lock` and `kraken reach` show which library has C code. No part of a library runs while you build.
  - The C functions of each library are only for the library itself. So two libraries can have functions with the same names, or both bring the same C files, such as `stb_image.h`. A default that a library offers with `__attribute__((weak))` can be replaced by the C files of your program, as in C.
- **C code of a program can use the same C libraries as Kraken.** Kraken has copies of AWS-LC for `https`, of SQLite and of libdeflate. If a C file of your program had a function with the same name, such as `SHA256_Init`, or if you used the OpenSSL of the system, the program could call the wrong one and stop without a message. The functions in Kraken's copies now have names of their own.
- **`kraken docs --json`** writes everything about a library that a page about it needs: its public names with their exact code and comments, its README and license, and what it can reach. Nothing of the library runs for that.
- **`kraken docs --html`** makes the pages about your library from its code and its README, in `target/docs`. So you can read them before you publish it. What needs the address of the library is only on the website: links to the source, the line for `kraken add`, and relative links and pictures of the README.
- **`kraken search postgres`** finds libraries in the list at kraken.thesunset.live/packages, and **`kraken publish`** puts your own one there. You need no account. `kraken publish` checks that everything is there, runs the tests, and compares your files with the version that `kraken add` downloads. Then it sends the address of your repository, and nothing else. Kraken works without the list, too.
- **`take_body` of a `Call`** in `std/http` gives back the list that `body` took. So a program that sends many large pieces can fill the same list again, and needs much less memory.
- **A list of libraries at kraken.thesunset.live/packages**, with a page for each version. The pages are made from the code: everything public with its comments, the README, the license, and what the library can reach. Nothing of a library runs for that.
- **`std/docs` makes the same pages on your computer.** `package_pages` turns the output of `kraken docs --json` into HTML files that need nothing else.
- **`description`, `license` and `listed` in `[package]`** are for people who look for a library.
- **Whole numbers have `count_ones`, `leading_zeros` and `trailing_zeros`**, which count bits. The result has the type of the number, so `n >> n.trailing_zeros()` needs no conversion. If a trait of your own gives whole numbers a method with one of these names, a call now takes the built-in one, as with `abs`.
- **`kraken add example.com/ada/colors@2.0.0` changes the version** if your program has this library already. Before, it said that another library has that name.
- **`brew` and `apt` in `[c]`** name the packages with a C library, as in `brew = ["raylib"]` and `apt = ["libraylib-dev"]`. If it is missing, the message shows the command that installs it. On a Mac, Kraken also finds the headers and libraries of these Homebrew packages by itself, so nobody has to set `CPATH` and `LIBRARY_PATH`.

### Faster

- **Checking and building a program only looks at the functions of the library that it can call.** On a Mac with an M1 Pro, `kraken check` needs about 60% fewer instructions for a program with one HTTP call, 65% fewer for one that only sorts, 30% fewer for the server of our website, and 15% fewer for a small one that reads JSON. `kraken build` saves the same work before it starts `clang`. A program that uses nearly all of `std/json` needs up to 3% more, because that module has more functions now. The number of functions in `ok:` is smaller, because it only counts these.

### Repaired

- `xs.map(..)` in a call of a generic function gives what the parameter needs: `take(1, &[1, 2].map(|x| 3))` works if `take[T](v: T, xs: &[u8])` needs a `&[u8]`. Until now, this was an error about `&[int]`.
- **A trait with the name of a struct or an enum, or a built-in name such as `int`, no longer stops the compiler itself** if the program has another trait with a body. The message is that there are two types with this name.
- **A mistake in the `kraken.toml` of a library is shown in its tests and examples.** Until now, they only said that the module with the name of the library can't be found.
- The help for a function with default values that is used as a value shows a closure that works: with the name as the program writes it, and with a method called on its value.
- "Gone too early" marks the value that something still points into, also if the same value is copied next to it, and one mistake gives one message.
- **A value with `else` works as the argument of each call.** `str.from_utf8(load() else [])`, `data.contains(part else other)` with several bytes, a pointer for C with an `else`, and `total(&(two() else other))` with fixed lists for a `&[int]` stopped the build with an internal error.
- **A `Call` with a condition isn't sent a second time by itself.** If a server closes a connection that was used before, `PUT` and `DELETE` go out again over a new one. With a header such as `if-none-match` or `if-match`, the second one could fail because the first one had worked, and a program took its own file for one of somebody else. Now the call fails with `CallError.Broken`, as a `POST` does.
- **`a.equals(b)` works in generic code for every type that `T: Equatable` takes.** For a `Json`, a `Deque`, a `BTreeMap`, or a struct of another module with an `equals` without `pub`, it was an error that `equals` is private. `a == b` worked before, too.
- **In generic code, `T: Equatable` and `T: Debug` mean their own `equals` and `string`.** If a program also has a trait of its own with one of these names, `a.equals(b)` or `a.string()` could call the function of that trait, without an error.

## 0.8.0

Parameters and fields can have default values, `if let` works with functions that can fail, lists have `sum()`, `min()` and `max()`, and JSON and fixed lists are faster. One change breaks programs: a closure with a body in `{ }` needs `return` for its value.

### Changes that break programs

**A closure with a body in `{ }` needs `return` for its value**, as a function does. Until now, its last line was the value. Without the `{ }`, nothing changes: `|x| x * 2` still needs no `return`, and neither does `|x| if x > 0 { 1 } else { 2 }`. `kraken lint --fix` puts each missing `return` into your programs, so they do the same as before.

Before:

```kraken old
fn main() {
    let sums = [1, 2].map(|x| {
        let double = x * 2
        double + 1
    })
    print(sums)
}
```

Now:

```kraken
fn main() {
    let sums = [1, 2].map(|x| {
        let double = x * 2
        return double + 1
    })
    print(sums)
}
```

If the last line is a call such as `save(x)`, and something uses the call that the closure is for, as in `let task = spawn(|| { save(x) })`, the message shows both ways: `return` to give the result back, and `let _ =` if nobody needs it.

### New

- **`if let` works with functions that can fail.** `if let job = jobs.try_recv() { run(job) } else _ {}` runs the block if there is a value and does nothing if not, and `else err { print(err) }` gets the error. Without a name after `else`, the block has to leave, as after `let x = f() else { return }`. Before, the value had to be taken out in a line of its own.
- **Default values**, for the parameters of a function and the fields of a struct: with `fn connect(host: &str, port: int = 8080, tls: bool = false)`, you can write `connect("a")`, or `connect("a", tls: true)` to leave out only `port`. With `struct Options { host: str, port: int = 8080 }`, `Options(host: "a")` is enough. The value can be a number, a text, a constant, `none`, or a list, a map or a struct made of these, but no call of a function. The program is the same as with the value written out, so it costs nothing. In JSON, a field that is missing in the text gets its default value; if `fields()` says `OmitEmpty` or `OmitNone` for it, a missing one is still empty or `none`.
- **`sum()`, `min()` and `max()` for lists**, parts of lists and fixed arrays: `print(prices.sum(), prices.max() else 0)`. `sum()` adds up numbers with `+`, and is 0 for an empty list. `min()` and `max()` also work for `char` and text, and give `none` for an empty list. For numbers and `char` they give the value itself, for text a pointer into the list, as `first()` does. A `nan` doesn't count, as in `a.max(b)`. `users.map(|u| u.age).sum()` makes no list in between. For 1,000 `float`, `max()` takes about 80% less time than a loop by hand on an AMD EPYC, and more than 90% less on a Mac with an M1 Pro. For 1,000 `int`, it takes about 80% less on the AMD EPYC, and as long as the loop on the Mac. `sum()` takes as long as the loop.
- **A pointer to a number is read where a number is needed**: with `r: &int`, you can write `r + 1`, `xs[r]`, `if r > 3` and `let n: int = r`, or give `r` to a function that takes an `int`. The same goes for all other numbers, `bool` and `char`. `*r + 1` still works, and the program is the same. Changing the number still needs the `*`, as in `*n += 1`, so everybody sees that it changes something outside. Two pointers beside each other, as in `a == b`, stay pointers.
- **Formatted text in a branch is a `str` by itself**: `let made = if n == 0 { "none" } else { f"a{n}" }` was an error, because the text would have been gone after its block. The same goes for the arms of a `when`.
- **A condition that goes on with an operator on the next line says that it ends on the line before.** That is the case for `if`, `while`, `when` and `for`, and the message shows both lines with the operator at the end of the first one. Before, it was "expected `{`". It still is if the next line can be the first line of the block, as `*m = 3` after `if a > 1`. And `|| name == "Ada"` after a line that can go on says that the line does nothing, and no longer that a closure can't take `name` along.

### Faster

- **A fixed list in a function is no longer built again at each call.** In `let lines = [[0, 1, 2], [3, 4, 5], [6, 7, 8]]`, all values are written out. If the function only reads such a list, it is now a part of the program, as a `const` outside of the function is, and takes no memory while the program runs. That goes for numbers, `bool`, characters and texts in quotes, and for lists, arrays and structs of these. Only a list with a `-0.0` in it is built at each call, as before. On a Mac with an M1 Pro, checking a board of tic-tac-toe with a table of its lines takes about 75% less time, finding a word in a list of 35 words about 60% less, and reading one of 128 numbers in a list about 95% less. A program with 10,000 numbers in lists of lists is about 55% smaller. With one plain list it has the same size as before.
  - A list that the function changes, gives back, gives away or hands to a C function is built at each call, as before. The same goes for a list whose numbers another function divides by. So are lists with `str`, `none` or the cases of an enum in them.
  - A function with very many such lists is also built much faster: with 3,333 of them, in about 98% less time.
  - What got worse: on Linux with an AMD processor, a loop over a list of two to six small structs that does almost nothing else takes up to 15% longer, and a program that turns DNA text around about 3%.
- **Reading JSON of an unknown shape into a `Json` is faster and can need less memory.** On Linux with an AMD processor, a short message takes about 20% less time if it is given back before the next one is read, and about 10% less if all of them stay in memory. Files read as a whole take about 25% less time with many small objects, 35% less with many numbers in small objects, and 20% less with long texts. With an ARM processor, short messages take 5 to 15% less time. A list whose objects all have the same names needs up to 55% less memory. Writing a `Json` with many names takes about 10 to 15% less time. What got worse: reading a list of nothing but short numbers takes up to 5% more time. The values and the messages for wrong texts are the same.
- **Writing short values as JSON is faster.** The compiler works out from the type how long the text usually gets, so it rarely has to grow. This goes for `json.stringify` and `json.pretty`. On Linux with an AMD processor, a struct with 30 to 90 characters of JSON takes about 20 to 65% less time, `{"id":5}` about 50% less, a list of 3 to 10 whole numbers about 25 to 70% less, and a list of 5 to 30 `bool` about 15 to 25% less. Large files take the same time as before or a little less.
  - A program that keeps many such texts needs about 10 to 35% less memory for many structs, and no more than before for the others.
  - What got worse: a list with only two or three `bool` takes longer, up to 50% with two. And a program that writes many kinds of values as JSON gets larger: with 20 kinds, it was about 10 to 20%.

## 0.7.1

A loop can read a channel to its end, a program that stops says more clearly why, small maps are faster again, and freed memory is used for more. Nothing in this version breaks a program.

### New

- **More lines that start with an operator get the message about the line before.** That is also the case after a line that starts with `-`, `*`, `&` or `||` itself. A line with `?` and the line with `:` after it give one message and not two, and so does a line that goes on in brackets over more lines. And `* b` after `let y = a` says that the line does nothing, and no longer that `b` isn't a pointer.
- **`for x in c.receiver` reads a channel to its end.** The loop ends when all senders are closed and everything is read, as `while true` with `recv() else { break }` does. The receiver can still be used after the loop.
  - `kraken lint` says so if such a loop waits forever, because the same function still has a sender itself, and shows the line that closes it. It only does if that is certain.

### Easier to write

- **A program that stops says more clearly why.** `xs[i]` with an `i` of -1 now says `index -1` and not `index 18446744073709551615`. A part of a text says whether it is out of bounds, the wrong way round, or cuts a character in two, with its numbers: "text part 0..2 ends in the middle of `é` (bytes 1..3)". `xs[2..1]` says that it starts at 2, but ends at 1. And `assert(a > 3)` shows its condition: `assertion failed: a > 3`. A part with `..=` is shown as you wrote it, as in `0..=-1`. For a part of a text with `..=`, a release build leaves the numbers out, because they would make the loop around it slower. Everything else costs nothing while a program runs right, except for parts of texts with `..`: a loop on a Mac that does little else takes about 4% more time.
- **`kraken lint` finds a function that always calls itself**, as in `fn len(&self) -> usize { return self.len() }`. Such a function never returns, and a release build could run forever without a word.

### Faster, and with less memory

- **A map literal gets the table for all its entries at once**, so `["a": 1, "b": 2]` doesn't grow while it is filled. On Linux with x86-64, one with 8 or more entries takes about 40 to 60% less time. One with two entries takes up to 25% less time and about 25 to 40% less memory, and with three or four entries, a literal with texts as keys takes about 15% less time if it is given back right away. What got worse: a literal with 3 entries that stays in memory takes up to 7% more time.
- **Small maps take less time, and maps with two entries also less memory.** A map grows from one entry to two now, and not to four at once. If most maps with entries of the same size grow in a program, new ones begin with more room. On Linux with x86-64, building maps with two to four entries takes about 20 to 35% less time with numbers as keys, and about 5 to 30% less with texts. Maps with two entries take about 30% less memory, and trees whose nodes have two entries are looked up in up to 70% less time. What got worse: if most maps in a program have three entries and the others one, they take about 8 to 10% more memory, and about 10% less time. On Linux with x86-64, looking up trees with two or three entries in each node backwards takes about 10% more time. On a Mac, maps with one entry take about 6 to 10% more time in a program where other maps have grown, and in larger programs, copied maps that grow and maps that grow on another thread take about 4 to 7% more. On Linux with x86-64, maps with one entry take about 2 to 7% less. On Linux with ARM, maps that grow on another thread take about 5% more in small programs.
- **Freed memory is also used for values of another size.** The first time that many small maps grow in step, a program takes about 35 to 45% less memory for them. If it throws away many texts and then makes new ones of another length, it takes up to about 70% less memory.

### Repaired

- **JSON with an enum called `parser`, `level` or `name`:** the compiler stopped with a bug message, because the code that the library makes for JSON uses these names too. Now every name works.

## 0.7.0

Two pointers are equal if their values are, a line that does nothing is an error, and a channel says why nothing came. A type can say when two of its values are equal, and what counts when it is a key. Error messages say why, and show the line to write. Loops over tables, tasks that wait for others, `kraken check`, small maps and base64 are faster. A few programs need a small change: the first part says which.

### Changes that break programs

**`==` between two pointers compares the values**, as in Rust, and no longer the places in memory. So `&a == &b` is true if `a == b` is, with the `equals` of the type if it has one. The same goes for `!=`, for pointers in a list, a struct or a map, for `contains` and `index_of`, and in code for many types. To ask whether two pointers lead to the same place, write `same_place(a, b)`. In an `equals`, `self == other` would call itself, so it is an error that shows the new form. In a project whose `kraken.toml` names a Kraken before 0.7, `kraken lint` shows each place that means something else now, also where the pointers are inside other values: `a.next == b.next`, two lists of the type `[&User]`, or `all.contains(&user)`.

Before:

```kraken old
struct User {
    id: int
    fn equals(&self, other: &User) -> bool { return self == other || self.id == other.id }
}
```

Now:

```kraken
struct User {
    id: int
    fn equals(&self, other: &User) -> bool { return same_place(self, other) || self.id == other.id }
}
```

**A line that is only a value which nobody uses is an error**, such as a comparison, a calculation, a closure, a list or a name. Such a line did nothing, and was nearly always a mistake: a long expression whose next line starts with `||`, `-` or `&` ended before that line, and the rest was thrown away without a message. Below, `found` was only `small(77)`, and the second line was a closure that nobody called. A call stays allowed, also with `try`, `else` or `? :` around it, and so does the value that a block gives. For a line that starts with an operator, the help shows both lines with the operator at the end of the first one. That also goes for `&&`, `+`, `==` and the other operators that can't begin a value, where the message was "expected expression" before. In a test, the help says to write `assert`.

Before:

```kraken old
fn small(x: int) -> bool { return x < 10 }

fn main() {
    let found = small(77)
        || 77 == 77
    print(found)
}
```

Now:

```kraken
fn small(x: int) -> bool { return x < 10 }

fn main() {
    let found = small(77) ||
        77 == 77
    print(found)
}
//> true
```

**`try_recv` and `recv_timeout` say why no value came.** Before, both gave `none` when nothing had come yet, and also when all senders were gone. So a loop with `recv_timeout(100) else { break }` ended at the first pause, and what came after it was lost without a message. Now both fail with `NotReceived`: `Empty` if there is nothing now (only `try_recv`), `TimedOut` if nothing came in time (only `recv_timeout`), and `NoSender` if all senders are gone and nothing is left. `recv` still gives `none` at the end. Lines with `else { break }`, `else { return }` or `else 0` build as before and do the same, so look at each loop that ends at a pause. `if let`, `== none` and `is_none()` need the value first, and the error says what to write. In a channel of optional values, such as `Channel[int?]`, write `else _ { .. }`.

Before:

```kraken old
import "std/sync"

fn count(out: sync.Sender[int]) {
    for i in 1..4 {
        sync.sleep_ms(30)
        let _ = out.send(i)
    }
}

fn main() {
    let numbers = sync.channel[int](4)
    sync.spawn1(count, numbers.sender)
    while true {
        let n = numbers.receiver.recv_timeout(10)
        if n == none && numbers.receiver.has_ended() { break }
        if let n = n { print(n) }
    }
}
```

Now:

```kraken
import "std/sync"

fn count(out: sync.Sender[int]) {
    for i in 1..4 {
        sync.sleep_ms(30)
        let _ = out.send(i)
    }
}

fn main() {
    let numbers = sync.channel[int](4)
    sync.spawn1(count, numbers.sender)
    while true {
        let n = numbers.receiver.recv_timeout(10) else err {
            when err {
                NoSender { break }
                _ { continue }
            }
        }
        print(n)
    }
}
//> 1
//> 2
//> 3
```

- **Fields of a type that contains itself now close in the order in which they are written**, and items of a list from first to last, as the documentation promises. In `struct Tree { kids: [Tree], file: File }`, `file` closed before all the `kids`, and now it closes after them. Before, the lists, maps and optionals with more values of the same type came after all other fields, and the last of them came first. This only matters if you wrote a `close` for something inside, and one has to come before another. What is more than 64 levels deep still closes in the old order. Each value closes once, however deep it is.

### New

- **`first()` and `last()` for lists**, parts of lists and fixed arrays: `if let newest = names.last() { print(newest) }`. Like `get`, they give a pointer to the item, or `none` if the list is empty. For a number, write `xs.last().copy() else 0`. `xs[-1]` now has a help that shows both ways to the last item, and so does `xs.last() else 0`.
- **A type can say what counts when it is a key**: with `impl Hashable for User { fn key(&self) -> int { return self.id } }`, two users with the same `id` are the same key of a map or in a `Set`, whatever the other fields are. So a struct with a `float` or a list can be a key too. `key` can give a number, a text, a pointer to a field as in `-> &str`, or a small struct with some of the fields. In generic code, `[T: Hashable]` takes every type that can be a key. `==` stays as it is. A `Set` keeps the value that was there first, and `union` and `intersection` keep the one of the set that they are called on.
- **A type can say when two of its values are equal**: `impl Equatable for User { fn equals(&self, other: &User) -> bool { return self.id == other.id } }`. `==`, `!=`, `contains` and `index_of` use it, also inside of lists and other structs. In generic code, `[T: Equatable]` takes every type that `==` can compare, and `a.equals(b)` compares two of them. A function `equals` that is written in the type itself works as before.
- **Messages that say why, and show the line to write**: for a variable without `mut`, a type that doesn't fit, a `return` that is missing, a value that moved, a call that can fail and a value that can be `none`, the message has a reason and your own line with the change made. Words and signs from other languages are known too, such as `var x = 5`, `x++`, `elif`, `for (let i = 0; i < 3; i++)`, `len(xs)` and `text.toUpperCase()`: the message says what they are called in Kraken.

### Faster

- **Loops over tables of numbers take less time.** In `for j in 0..n { c[i][j] += x * b[k][j] }`, a program now looks up the rows `c[i]` and `b[k]` once before the loop and not again for each number. The same holds for lists in a struct, as in `self.weights[j]`. Short loops that only calculate gain the most: on an AMD EPYC, multiplying two tables with 512 rows takes about 75% less time that way, a step of a heat simulation that only calculates the new values about 70% less, and adding up a table about 55% less. Loops with more in them gain less or nothing: finding all shortest paths takes about 20% less, there and on a Mac with an M1 Pro. The results stay the same to the last digit, and so do the messages if a position is too large. A few very short loops take longer than before: on the AMD EPYC, one with four rounds took about 25% longer, and a sum with a single round about 90% longer.
- **Loops with `&&` and `||` can be much faster.** If the right side is short and only compares numbers that are in variables, a program now calculates both sides and needs no branch. Then clang can work on many items of a list at once. On x86-64, that goes for numbers of up to 32 bits and for decimal numbers, but not for `int`, and not if bytes are only counted in an `int`, because both are faster with a branch there. An example is a step of the game of life.
- **Tasks that start other tasks and wait for them are much faster and need less memory.** A task that somebody waits for now goes before the other new ones, so a large tree of tasks no longer has thousands of them open at the same time. With 4 processors of an AMD EPYC, 20 trees of 8,191 tasks each need about 80% less processor time and 75% less memory. A sort of 3,000,000 numbers that splits its list in two, with a task for each half, needs about 25% less time and 35% less memory. 20,000 channels with a receiver that closes early need about 70% less time.
  - Requests to a server that start two tasks each wait less when it is busy: with 4 processors that are busy 95% of the time, 99 of 100 are done in about 55 to 60% less time.
  - The order can change if a task starts others and waits for the last one first: that one now begins earlier. In Rust it does too. If a task waits for them in the order in which it started them, they still begin in that order.
  - One case gets a little slower: 1,000 times 1,000 tiny tasks, with a wait for all of their results each time, need about 2% more time. And after many requests that use much of their stack at once, a server gives a part of the memory back a little later than before.
- **`kraken check` needs about 25 to 50% less time for most larger programs**, and so do the first part of `kraken build` and the errors in the editor. On Linux, that is about 30% less for the server of the playground, 40% less for a program with 15,000 lines, and 93% less for one with 1,000 `if` in a row. The messages are the same, and the memory hardly changes.
- **`BTreeMap` is faster to read**: on Linux, the lookup of a number takes about 50% less time in a map with 10 keys, and 20% less with 300,000. There, a range of 10 keys takes about 45% less time, and a loop 35% less.
- **`Set` is faster in two places**: `Set.of` takes about 55% less time for a list of 300,000 numbers on a Mac. And `a.union(&b)` copies the larger one of both and adds the smaller one, whichever comes first: a set with 3,000 numbers and one with 300,000 take about 97% less time.
- **`std/path` is faster**: on Linux, `path.clean` takes about 45% less time for a path that is clean already, and 15 to 45% less for all other kinds of paths that we measured. For a path with 54 letters, `path.extension` takes about 92% less time, and `path.basename` 70% less.
- **On x86-64, an `if` on what a `&` points to can be faster**, above all if a loop looks at neighbours in an array. A borrow is always valid, so the program may read the value before it knows whether it needs it. On Linux, a hash map written in Kraken takes about 20% less time, a search on a board of 7 x 6 13% less, the game of life 6% less, and tic-tac-toe 5% less.
- **Base64 and hex** (`std/encoding`) are much faster: reading 1 MB of base64 takes about 98% less time on Linux with x86-64, and 83% less with ARM. On x86-64, writing it takes about 70% less, and writing 1 MB as hex 80% less. Short ones got faster as well, such as reading a key of 32 bytes, with about 65% less time. Only with fewer than 10 bytes it can take longer: with 3 bytes, base64 takes about 20% more time on x86-64, and 13% more on ARM. And the time no longer depends on what the bytes are, so it tells nobody anything about a key.
- **`parse_int` is faster for long numbers**, because it reads up to 8 digits at once. On Linux with x86-64, a number with 13 digits takes about 45% less time, and one with 19 digits 60% less. On ARM, that is 50% and 80% less. A number with 3 digits takes about 8% more on x86-64.
- **`join` is faster with short words**: on Linux, 1,000 words of up to 12 letters take about 65% less time with x86-64, and 35% less with ARM. Joining only two texts takes about 17% more time on ARM.
- **`checked_add` and `checked_mul` are faster on x86-64**: in a loop on Linux with an AMD processor, `checked_mul` of an `int` takes about 65% less time, and `checked_add` 35% less.
- **Writing CSV with short values in quotes is faster**: values of up to 8 bytes, such as `4"` or `a, b`, take about 35% less time on x86-64, and 20% less on a Mac. Values in quotes with 9 to 15 letters take up to 5% more.
- **Freeing a value that contains itself is faster**, such as a tree or a `Json`. On Linux with x86-64, freeing a tree of structs with lists takes 25 to 50% less time, and one with maps 40 to 85% less. Making and freeing it takes 5 to 25% less in all, and 55 to 60% less if each map has one entry or four, because those tables are smaller now too. So reading a JSON text of an unknown shape takes 5 to 15% less time too, but 3% more if very large and very small objects take turns. Freeing a chain of 100,000 levels, each in a list of the one before, takes about 40% longer on Linux with x86-64, about 35% longer with ARM, and about 10% longer on a Mac. A single value that holds no other of its kind is freed at once: on Linux with x86-64, putting a new one in its place takes 50 to 70% less time, for an enum and for a struct whose list or map is empty.
- **`/` and `%` of `u128` and `i128` are faster if the divisor is written in the program**, as in `a * b % 1000000007`, with the same results: up to 35% less time on Linux with x86-64, and up to 75% less on ARM. On ARM, most divisions by other numbers take 20 to 50% less time too, but with a divisor that only the running program knows, an `i128` can take 15% more, and a `u128` about 5% more if both numbers are large. On x86-64, calculating a gcd can take 3% more. `checked_mul` takes 40 to 55% less time on x86-64. The first build of a program with many different calculations of this kind takes about 10% longer.
- **Reading JSON with long decimal numbers is faster**: a list of numbers with 16 to 19 digits, such as `0.30000000000000004`, takes about 10% less time on Linux with x86-64 and on a Mac.
- Comparing two arrays of numbers with `==` is one step and no longer a loop, and two structs of more than 64 bytes are compared where they are, without a copy.
- **Maps with one or four entries need less memory and time.** The first entry gets a table with room for one, and not for four, and the next one has room for four. All of its places can be used, not only three. And when a map with up to four entries grows, its keys are not hashed again. On Linux with x86-64, making many maps with one entry takes about 40% less time, and they need about 40 to 45% less memory. With four entries, both are about 30% less. This helps trees most, where each node has a map of its children. With two or three entries, making a map takes up to 10% longer, and 10 to 30% longer if it is given back right away. Maps with small entries, such as from `i32` to `i32`, still start with room for four. The table of a map with two entries can lie in another place in memory than before. You only notice it in large trees whose nodes have maps with two children, if they don't fit into the cache together. On Linux with an AMD processor, looking up the children in the order in which they were added then takes 150 to 300% longer, and in the opposite order 40 to 70% less time. On a Mac and on ARM, the first one takes about as long as before. Going through all entries of such a tree can take less time or more, and that changes from run to run. Call `reserve(2)` on such a map before the first entry: then looking up the children in the order in which they were added takes about 50% less time than before on the AMD computer.
- **A loop that fills a list and empties it when it is full can be faster**: `if xs.len() >= 100 { xs.clear() }` with an `xs.push(x)`, and the same with `truncate`. On Linux with x86-64 it takes about 35 to 60% less time, and on a Mac about 40 to 60% less. A loop that also reads the full list before it empties it takes as long as before.
- **Programs are a little larger than with 0.6.0**, from all changes of this version together: on Linux, most programs that we measured by 3 to 7%, and one with many small calculations by 14%. On a Mac, it is 3 to 12%.

### Repaired

- **Two kinds of loops could give a wrong result, without a message.** If you have one of them, build the program again with 0.7.0. The first is a loop inside of another loop. If a variable is only used in the inner loop, but keeps its value from one round of the outer loop to the next, such as a number that counts something over all rows of a table, it could start again with an old value in a later round. All versions since 0.2.0 have this mistake. The second is a loop in a closure that only writes to a variable outside, as in `for x in row { last = x }`. The value could get lost, so that `last` was the same as before. All versions since 0.3.0, the first one with closures, have this mistake.
- **A loop up to the largest number of its type**, such as `for b in 0 as u8..=255`, stopped with "integer overflow" after its last round in a `--debug` build and with `--overflow=check`.
- **If `clang` reaches a limit** for processor time, memory or the size of a file, as in the playground or with `ulimit`, the message says which one, and that a smaller program helps. Before, it said to close other programs, which made no difference there.
- **Memory after many tasks have waited at once**: for each task that sleeps or waits with a time limit, a program needs a little memory in a list. These lists never got smaller. Now a large one is freed when it has been empty for a second after its last limit. On Linux the memory goes back to the system. On macOS the program keeps it and can use it again for something else.
- **The list of functions after a crash is complete in large release builds.** Since 0.4.0, functions could be missing in it, and some had no line: `called by closure 1 in main`, where `called by table at src/main.kr:21:12` belonged before it. It happened in programs so large that Kraken compiles them in several C files, when clang didn't put a small function into the one that calls it. `--debug` was right. If a call can't be found, the list now shows `...` there.
- **A busy program could say "timed out" although everything had come in time**: bytes, a new connection or a message that came before the limit, while the program was held up for a moment. Now it looks once more after the limit before it gives up. This holds for `std/net`, for servers and calls of `std/http`, and for encrypted connections. An encrypted message of 16 KB or more could also be missed when a program only asked whether something is there, without waiting.
- **A program whose tasks all wait for each other ends with a message.** At most 65,536 tasks can be open at the same time (16,384 on many Linux systems), or as many as `sync.set_task_limit` allows. If all of them waited for the end of another one, or to start one more, as in a recursion that starts a task at each level, the program stood still without a word. Now that is a panic with the line that wanted to start one more, and `sync.catch_panic` can catch it: `too many tasks: 65536 are open, and each of them waits for another one to end. Start fewer at the same time, or allow more with sync.set_task_limit`. As long as one of them can go on, because it calculates, sleeps, or waits for a channel, a lock or a connection, nothing changes: whoever wants to start one more waits until a place is free.
- **A crash in a long chain of tasks keeps its message visible.** If each task waits for the next one and the last one crashes, all of them crash. Now only the first 8 of them say `the task that this waits for has crashed`, and the last of those says that the others do so without a message. Before, 1,000 tasks printed that line 1,000 times after the message that says why.
- **A type that contains itself in a map with a struct, an enum, an optional or an array as its key**, such as `struct Room { doors: [Place: Room] }`, made C that `clang` refused, because `==` for it passed the key in the wrong way. 0.6.0 has this mistake.

## 0.6.1

This version changes one rule from 0.6.0 and repairs two mistakes. The rule breaks programs that copy texts without showing it, and `kraken lint --fix` puts the `.copy()` in.

### Changes that break programs

**Only text in quotes becomes a `str` by itself.** Any other `&str` needs a `.copy()` where a `str` is needed: a variable, a parameter, a field, a constant, a part such as `line[0..3]`, and the result of a call. So you can see in the code where text is copied. The error shows your line with the `.copy()` in it, and `kraken lint --fix` changes old programs. `m.get_or_insert(name, 0)` now takes a `str` of your own, as `m[name] = 0` does. If you still need `name`, write `m.get_or_insert(name.copy(), 0)`, which only makes a copy if the key is new.

Before:

```kraken old
struct User { name: str, tags: [str] }
fn main() {
    let line = "Ada admin"
    let mut user = User(name: line[0..3], tags: ["new"])
    for word in line[4..].split(" ") { user.tags.push(word) }
    print(user)
}
```

Now:

```kraken
struct User { name: str, tags: [str] }
fn main() {
    let line = "Ada admin"
    let mut user = User(name: line[0..3].copy(), tags: ["new"])
    for word in line[4..].split(" ") { user.tags.push(word.copy()) }
    print(user)
}
```

### Repaired

- **In a rare kind of loop, a program could read or write outside of a list**: when a method of your own changes a number that the loop uses as a position. 0.5.1 and 0.6.0 have this mistake.
- **With a new cache on a busy computer**, a program could be built without the list of functions that a crash shows, and a large program could fail to build with `could not write`.

## 0.6.0

Structs and enums can be keys of maps, an error can be ignored or handled on the spot, letters and bytes are easier to compare, and errors say why and show the line to write. Large values, small tasks, sorting and encryption are faster. A few programs need a small change: the first part says which.

### Changes that break programs

**A `&str` can point into bytes**, because of `bytes.text()`. So a function that gets both a `[u8]` and a text, and gives back a `&str` without a `from`, counts as if the result could come from the bytes. The same goes for a method of a struct that has both. This only matters if the bytes change while the result is still used. None of the 1,301 programs of our tests, docs, library and examples was affected.

Before:

```kraken old
struct Parser {
    text: &str
    buffer: [u8]
    fn word(&mut self) -> &str {
        self.buffer.push(1)
        return self.text[..1]
    }
}
fn two(parser: &mut Parser) -> bool {
    let first = parser.word()
    let second = parser.word()
    return first == second
}
```

Now:

```kraken
struct Parser {
    text: &str
    buffer: [u8]
    fn word(&mut self) -> &str from self.text {
        self.buffer.push(1)
        return self.text[..1]
    }
}
fn two(parser: &mut Parser) -> bool {
    let first = parser.word()
    let second = parser.word()
    return first == second
}
```

- Changed: for a parameter of the type `&(fn(int) -> int)`, a pointer to a variable that holds a function, a closure needs a name first: `let f = |x: int| x + 1`, and then `call(&f)`. Before, `call(&|x| x + 1)` worked there. The common type `&fn(int) -> int` takes a closure as before, without a `&`.

### Easier to write

- **Structs and enums can be keys of maps**: `let mut names: [Point: str] = [:]`, `names[Point(x: 1, y: 2)] = "home"`, and `Set[Point]`. There is nothing to write for it: two keys are the same if all of their fields are the same, as with `==`. The fields can be integers, `bool`, `char`, text, and other structs, enums, optionals and arrays of these. `int?` and `[u8; 4]` can be keys by themselves too, and a `Uuid`. Looking for a key only reads it. If a field can't be part of a key, such as a `float` or a list, the error names it.
- **Errors out of a closure**: a function can pass on the error of the closure that it gets, whatever its type is: `fn run[R, E](f: &fn() -> R fails E) -> R from f fails E from f { return try f() }`. If the closure can't fail, the call can't fail either, so `run(|| 5)` needs no `else`. If it gives nothing, the call gives nothing. Each kind of closure gets its own version of the function, so this costs nothing at run time.
- **Errors out of a lock and out of `catch_panic`**: `with_lock`, `with_lock_with`, `update`, `update_with` and `sync.catch_panic` pass on the error of their closure too: `let left = m.with_lock(|n| try take(n)) else err { .. }`. An error isn't a panic. So `catch_panic` gives the error, or the value, or `none` after a panic: `(try sync.catch_panic(|| try answer_to(&request))) else { .. }`.
- **`request.json()`** in `std/http` reads the body of a request into a type of your own: `let question: Question = request.json() else err { .. }`. The error says what is wrong and where, also if the body isn't text.
- **A `&` before a closure**, as in `call(&|x| x + 1)`, gets a message that shows the call without it, and `kraken lint --fix` takes it away. Before, there was an error in the C code. A closure that is called at once, such as `(|| 5)()`, and one that gives a closure without a type, such as `|| |x| x + 1`, no longer crash the compiler.
- **A block after `else` can go on**: `save() else err { print(err) }` and `let n = load() else err { print(err); 0 }`. Its last line is the value then, as in an `if`. Before, it had to leave with `return`, `fail`, `break` or `continue`. If the call can fail, the block has to name the error, or say with `else _ { .. }` that it doesn't matter. In front of a block, `if load() else { 0 } == 0 { .. }` now compares the result, as in a `let`. `kraken lint` suggests `else 0` for `else _ { 0 }`.
- **A letter fits a `u8`**: `if b == '0'`, `n = n * 10 + (b - '0') as int`, `out.push('\n')` and `when b { '+' | '-' { .. } _ { .. } }` need no `as u8` any more. It works wherever a `u8` is needed, and only for a letter that is written there. One with more bytes, such as `'é'`, is an error. `kraken lint --fix` takes the old `as u8` away. If you write `"a"` where a letter is needed, the message shows `'a'`.
- **Ranges with their end**: `'0'..='9'` and `200..300` can be an arm of a `when`, also with `|`. `for i in 1..=n`, `for c in 'a'..='z'` and `xs[1..=3]` work too. `..` still leaves out the end, and between two letters it is an error that shows `..=`. If the arms have every value of the type, such as `0..=127` and `128..=255` for a `u8`, no `_` is needed.
- **Bytes are as easy as text**: text in quotes fits a `&[u8]`, so `line[..3] == "GET"`, `out.extend("\r\n")` and `when method { "GET" { .. } _ { .. } }` need no `.bytes()`. Bytes also have `starts_with`, `ends_with`, `split`, `lines` and `trim`, and `contains` and `index_of` take one byte or several: `line.index_of(',')`, `line.index_of("\r\n")`. Two `&[u8]` can be compared with `<`. All of them are as fast as for text.
- **`is_digit()`, `is_letter()` and `is_space()`** for a `char` and a `u8`. For a `char`, the letters and white space of all languages count, and for a `u8` only the ones of ASCII. If your program has a trait with one of these names for `char` or `u8`, yours is still used.
- **`bytes.text()`** looks at bytes as text without copying them, and gives `none` if they aren't valid UTF-8: `let name = data[..n].text() else { return }`. It works for a `[u8]`, a `[u8; N]` and parts of them.
- **`kraken docs` finds more names without their type**: `kraken docs from_utf8` shows `str.from_utf8`. The fields of structs, the variants of enums and the short names of errors are there too, such as `handle_signals`, `NotTrusted` and `needs-newer-kraken`. For a typing mistake, only the beginning of a name or one word of it, it suggests the nearest ones: `from_utf` and `utf8` lead to `str.from_utf8`.
- **Clearer messages**: if a type can't be the key of a map, the message says why, and what to write instead: `[str: int]` with `f"{point}"`, or the `id` of a struct. For a `*`, a `&` or a `&mut` that is too much or missing, it says why, and shows your line without the mistake: `greet(&ada)`. A mistake with a type from the library, such as `Set[User]`, shows your own line first.
- **Messages say `int` and `float`** where the program does. Before, they said `i64` and `f64` in every program.
- If a value is still borrowed because the function that gave the borrow has no `from`, the error message says which `from` would help.

### Faster

- **Markdown pages are made in 50 to 90% less time**, and `escape_html` takes 50 to 98% less. Pages inside a template and a manual with `std/docs` gain from it too. The results are the same.
- **`std/csv` is faster with long values and many quotes**: it looks at 16 bytes at once for the next special one.
- **Short texts are put together faster on the Mac**: `push_str` with up to 16 letters, and `f".."` with short pieces, need 15 to 50% less time.
- `x as int` and the other conversions from a decimal number to a whole one are faster, with the same results. On ARM each one up to 64 bits is only a few instructions now, for an `int` a single one, as in Rust. In a loop over a list they take 50 to 95% less time. On x86-64, only the ones to `i128` and `u128` are faster, and the others stay as they were.
- **`return try f()`** hands on the result of `f` in one piece if both functions have the same types. Before, the value or the error was copied out of it and into a new one. On a Mac, three such functions in a row take about 80% less time, and a recursion needs 90% less stack. The same goes for `let x = try f()` right before `return x`, and for `try f()` at the end of a function that gives back nothing.
- **Large values are copied less often**: a struct, an array, an enum or an optional of more than 16 bytes goes straight from a function into its variable. One that comes out of a `T?`, a result or an enum stays where it is, if nothing else needs that place any more, as in `let user = find(id) else { .. }` or `when shape { Circle(c) { .. } }`. On Linux with x86-64, a function also gets such an argument without a copy. If clang can put a small function into the loop that calls it, this can save a lot: with an AMD processor and a struct of 72 bytes, `let user = try load()` takes about 75% less time there. A call that stays a call takes as long as before. Programs don't need more memory for it.
- **Many small tasks are faster**: on Linux, starting 200,000 tasks that only calculate a number and waiting for them needs about 35% less processor time, also if each of them sends its result through a channel of its own. Before, each new task was taken alone from a list that all threads share. One case gets a little slower: if a task wakes four others at once, again and again, that needs about 2% more time.
- **`std/crypto` is faster**, with the same results: on Linux with an AMD processor, `chacha20_poly1305_seal` takes about 65% less time for 1 MB, and 45% less for 200 bytes. `argon2id` takes about 55% less, `pbkdf2_hmac_sha256` with 1,000 rounds 35% less, and SHA-512 of 1 MB 15% less. On an ARM server, SHA-512 takes about 40% less for texts of any length. On x86-64, a program that uses all of `std/crypto` is a little larger.
- **`sort` for a list of texts takes about 40 to 60% less time** on x86-64: 55% less for 200,000 web addresses, 40% less for 200,000 words of 2 to 10 letters, and 60% less for 1,000 texts such as `word-1234567`. On ARM, the same three take about 40, 30 and 45% less. Lists with only a few different short texts got slower on ARM: 1,000 of them take about 20% more time, and 1,000 words that are in order already 10% more. It needs no more memory than before, and a program that uses it gets smaller. `list.sort_by` with texts takes up to 8% less time, because comparing two texts takes fewer steps.
- **`sort` for numbers and `char` is faster**, above all if the list has negative numbers, few different values, or `char`. On Linux with x86-64, 1,000 numbers between -200 and 399 take about 65% less time, 300,000 random `char` 85% less, 300,000 random `f64` 30% less, and lists with 32 numbers 75% less. Some lists got slower: 20 `int` take about 35% more time, 20 `f64` 110% more, 1,000 random `i32` 10% more, 300,000 `i128` that are in order already 40% more, 5 `int` that are in order already 40% more, and on ARM 5 random `i128` 20% more. A program that sorts numbers of several types gets smaller.

### Repaired

- If a mistake is in generic code, and a type there is nothing, the note says so: "`E` is nothing" instead of "`E` is `void`".
- **A method that puts something into a variant without fields**, called directly on it as in `Light.Red.turn()`, never freed it: memory stayed until the end of the program, and a file or connection in it stayed open. Now it is freed or closed at the end of the statement, as in Rust.
- **A memory error with a `&mut str` as the key of a map** is refused now: in `m[key].push(change(key))` and `m[key][change(key)]`, the map looked for the key after the call, and read freed memory if the call had changed the text. This was possible since 0.2.0 at least. Now `m[key]` follows the same rule as `m[*key]`: the key can't change in the same statement. So `m[key] += change(key)` is refused too. Write `let n = change(key)` before it.
- **A loop from a negative number has the type of its end**: with `c: i8`, `x` in `for x in -100..c` is an `i8`, as with a variable at the start. Before, it was an `int`.
- `A(_, x) | B(_, x) { .. }` closes its values in the same order as two separate arms, so `x` first. Before, the value of the `_` closed first if the second pattern matched.
- If a computer is short of memory for connections, a server of `std/http` could cut off a large answer although the visitor was reading, and `write_parts` of `std/net` could give up too early. Now it counts what has arrived at the other side. So nobody has to read 2 MB within `write_timeout_ms` any more. 500 KB are enough.
- After a borrow that doesn't live long enough is stored, as in `r = &c` where `c` ends first, Kraken no longer adds errors that only follow from it, such as `cannot borrow a temporary value` at a later `&r`. The program is still refused, with the one error that says what is wrong, as in Rust. Some safe programs that were refused that way are accepted now, such as a call that may store borrows from a short-lived value into a list that can only hold what that value points to.
- **`kraken fmt` never breaks a type while the parameters can still break.** If only the result was too long for the line, as in `) -> [[float; 4]] fails [[int; 4]] {`, it cut the line inside of the type. Now each parameter gets a line of its own there too. Without parameters, `()` stays on its line.

## 0.5.1

The compiler no longer crashes on some programs with a mistake, and large programs build faster. No change breaks programs.

- The compiler no longer crashes on a closure in a function with a mistake in its declaration, or with a name that is taken. It shows the mistake.
- After "cannot store a borrow of `x` into `x` itself", the mistakes in other functions are shown too. Some of them were left out until that one was repaired.
- **If clang is stopped, Kraken says why.** Linux stops large programs when the memory is full, and before, a build then ended with "`clang` failed:" and an empty line. Now the error names the signal and says that there was most likely not enough memory. `kraken run` names the signal that stopped your program, and `kraken test` the one that stopped a test.

### Faster

- **The first build of a program with 60 functions or more is shorter**: Kraken only compiles the copies, comparisons and drops of types that the program needs, and the program's files no longer wait until SQLite and the runtime are compiled.
- **A build with `--release` after a change in a large program is shorter**: a long C file is cut once more, so a changed function builds less code again.
- **`std/toml` and `std/csv` are faster**: on Linux, a TOML file with 3.4 MB of settings is read and written in about 75% less time, and the program needs 50% less memory for that. A usual CSV file is read in about 20% less time and written in 30% less, and one with 17 columns is read in 65% less. The results and messages are the same. `print` of a `DateTime` now shows `1979-05-27T07:32:00Z`, as `to_text()` does.

## 0.5.0

Programs can call web services, a page can send news to its visitors bit by bit, and files can stay open for writing. Three changes break programs.

### Changes that break programs

- Changed: `park`, `park_with` and `park_writing_with` of `TcpStream`, `UnixStream` and `TlsStream` can't fail any more. The function always runs exactly once, and if the connection was closed before or the system has no room to wait, it gets `WakeReason.Closed`. Before, what it should get was lost then. `stream.park_with(5000, state, go_on) else _ { return }` and `try stream.park(5000, go_on)` become `stream.park_with(5000, state, go_on)` and `stream.park(5000, go_on)`. `kraken lint --fix` does it. It leaves an `else` alone that does more than leaving, because the function has to do that now, when it gets `Closed`.
- Changed: a server of `std/http` that has to stop waits only for its visitors and for the tasks that its pages have started, such as one that sends a mail. Before, a task of `main` that never ends, such as one that cleans up once a minute, kept it for the whole `shutdown_timeout_ms`, and the program ended with an error. A task of `main` that has to finish its work, such as a queue, now ends together with `main`, unless you wait for it:

  ```kraken
  // Before:
  sync.spawn(|| work_on(jobs))
  try server.listen("127.0.0.1", 8080u16)

  // Now:
  let queue = sync.spawn(|| work_on(jobs))
  try server.listen("127.0.0.1", 8080u16)
  queue.wait()
  ```
- Changed: `Response` and `ServerConfig` have a new field each. A program that writes `Response(status: ..)` with all fields has to use `Response.new(status)` and set the others after it, and one that writes `ServerConfig(..)` uses `ServerConfig.standard()`.

### Calls to web services

- **Programs can call web services**: `http.get(address)` loads an address, and `http.Call` does everything else, such as `Call.post(address).bearer(&key).json(&question).read_json()`. Certificates are always checked, an answer such as 404 is an error with the whole answer in it, and each call has a limit for its time and its size.
- **The answer of a web service** can be read in pieces, while it arrives: `call.open()` gives an `http.Incoming` with `read`, `next_line`, and `next_event` for services that send events. `http.save(&call, path)` loads an answer into a file. Both need the same small amount of memory for any size.
- **Calls to web services** use a connection again: it stays open for the next call to the same server. There is nothing to set up for that.

### Web server and connections

- **`Response.stream(type, run)`** in `std/http`: a page can send its answer bit by bit, such as news for a browser with `text/event-stream`. `run` gets the `Connection` and writes until it returns. `kraken reach` counts it as the network too.
- **`Response.take_over(protocol, run)`** in `std/http`: a page can leave HTTP, such as for a WebSocket. The server answers with `101 Switching Protocols`, and `run` gets the `Connection`. A request that didn't ask for this protocol gets a 426, and if `max_taken_connections` of the `ServerConfig` are open already, normally 10,000, it gets a 503. `kraken reach` counts this function as the network.
- **`Connection.writer()`** in `std/http` gives a handle that can only write, a `ConnectionWriter`, for tasks that send something while another one reads, such as in a chat. Nobody can take bytes from the reader by mistake, and a parked connection wakes up faster than with a second handle from `share()`, which can read too.
- **`TcpStream.share()`** gives another handle for the same connection, so that one task can read while others write. It needs no second file of the system. `shutdown()` ends the connection for all handles at once. `TlsStream` has `shutdown()` and `wait(timeout_ms)` now too.
- `TcpStream.sending()` in `std/net`: `stream.sending().unconfirmed()` is how much of what was sent hasn't arrived yet. It also works while the stream waits without a task, after `park`.
- **`net.stopping_ms()`** in `std/net` says how many milliseconds ago the program was asked to stop, or `none` if nobody has asked. So a task that hears of it late can still count its time limit from the stop itself.
- `Trust.is_same(&other)` in `std/tls` says whether two handles belong to the same list of certificates.
- **Web server**: when the memory for waiting answers is full, a slow download isn't cut off any more just because others come again and again and read nothing. A visitor whose download makes no progress for 10 seconds can lose their answer to a new one. After 2 seconds, that only happens if the new answer has about the same size, or if all visitors who read nothing need at least as much memory together as the new ones. Before that, the server asks the system whether more of the answer has arrived, so somebody who reads slowly keeps theirs, but perhaps not somebody who reads very slowly (`max_waiting_bytes` in `std/http` says more). The old rule was in all versions since 0.2.0.
- If a page sends the header `upgrade`, the server now adds `Upgrade` to `connection`, as HTTP demands.

### C

- **C functions that take or give a struct itself**: `fn div(a: i32, b: i32) -> div_t`, and `DrawCircleV(ball.at, 10.0, red)`. C gets a copy, so `ball.at` stays where it is.
- A function that C calls can get a struct with fields or a union of C: `watch: fn(watch.data, &SDL_Event) -> bool`, or `&fn(&point, &point) -> i32` for `qsort`. It is the one of C itself, so nothing is copied, and with `&mut` the function can change it.
- A function that C only calls during the call can also be left out: `row: (&mut fn(row.data, i32) -> i32)?`. For `none`, C gets a null for the function and for its data, as `sqlite3_exec` wants it.
- **`c.read(p)`** in `std/c` copies what a pointer of C points to: `c.read(localtime(&now)).tm_hour`.

### Also new

- **`kraken docs split`** shows what the docs say about one name, without the internet: a method, a type with its methods, an error of the compiler, or a name from another language such as `HashMap`. `kraken docs` alone shows the language on one page. In a project, it also knows the public names of its libraries, with the `///` comments above them. If a program uses a name that Kraken doesn't have, such as `text.chars()`, the error names the entry with what to use: `kraken docs chars`.
- **`share()` is the new name of `clone_handle()`**, on every type of the library that has it: `sender.share()`, `count.share()` for a `Mutex`, and `trust.share()`. The old name stays valid and is the same function. `kraken lint` gives a tip, and `kraken lint --fix` changes it. If you have a trait of your own with a function called `share` for one of these types, `count.share()` now means the one of the library.
- **A file can stay open for writing**: `fs.create(path)` makes one, and `fs.open_append(path)` opens one to read it and to add to its end. A `fs.File` has `write_all`, `write_str`, `truncate` to cut off its end, and `sync`, which waits until everything is on the disk. Every write goes to the end of the file. For many small pieces, this is much faster than `fs.append_file`, which opens the file each time.
- **Several bytes as one number**: `data.read_u32_le(at)` reads 4 bytes of a `[u8]` or `[u8; N]` from `at` on, and `data.write_u64_be(at, n)` writes 8. The number is a `u16`, `u32` or `u64`, and `_le` (the smallest part first) or `_be` (the largest part first) is always in the name. If the bytes go past the end, the program stops: `list index out of bounds: 8 bytes at index 5, len 10`. In a loop such as `while end - at >= 8 { …; at += 8 }` or `for i in 0..n { … data.read_u32_le(i * 4) … }`, that is checked once before the loop and not for each number.
- **`str.from_utf8(bytes)`** takes over a list that you own, without copying it: `let text = str.from_utf8(bytes) else err { .. }`. Bytes that aren't valid UTF-8 come back in the error. With a `&[u8]` it copies and gives a `str?`, as before.
- **`xs.remove_range(a, b)`** removes the items of a list from `a` to just before `b`. It moves the ones after them in one go, so it is faster than a loop, for example to drop what has been read from the start of a buffer. A range outside of the list stops the program, as in `xs[a..b]`.

### Faster

- **A loop over the letters of a text is as fast in a long function as in a short one.** Before, `for c in text` could be much slower if it came after many `if`s. On Linux, such a loop takes about 75% less time now. In programs with fewer than 60 functions, a loop over `text.split(" ")` in a long function takes up to 20% less time too. In larger programs it stays as it was.
- **`collections.sort_by` takes up to 95% less time**: it uses the sort that the method `list.sort_by` has. On Linux, a million structs in random order take about 75% less time, a million that are in order already 95% less, and 300,000 texts 55% less. The program gets a little larger for each type that is sorted. With a closure, `list.sort_by(|a, b| ..)` is faster still, because no function is called for each comparison.
- **Large programs run about as fast as small ones.** From about 60 functions on, a program is compiled in several parts at the same time, and some loops took up to 100% more time there than the same code in a small program. Now each part gets what it needs for its loops. Of the eight programs that we measured on Linux, seven now take at most 5% longer there than on their own, and one about 10%. `--debug` is the same as before.
- **Trees and linked lists**, which are built with `T?`, change faster: a function that takes a value out, such as `let mut node = at else { .. }`, and later puts one back, such as `node.next = insert(node.next, x)`, uses the same block of memory again. Before, it freed one and took a new one at every level. Changing a list in the middle takes about 30% less time on a Mac and 45% less on Linux with an AMD processor. Inserting into a tree takes about 25% less on the Mac, but only 9% less on the AMD processor. The same goes for an enum that holds itself. A block that the function may not need again is freed as before.
- On Linux, a server with one or two processors answers more requests. On one processor with 50 visitors who ask again at once, it answers about 35% more on an AMD processor, and 55% more on an Intel. On two processors with 4 visitors, it answers about 55% more on the AMD, and 35% more on the Intel. With 50 visitors, it's 7 to 19% more. Before, one thread took in all requests and passed them on to the others.
- A task that has something new to do, such as a request to answer, goes before all tasks that let others go first with `sync.yield_now`. Before, up to 64 other tasks could have their turn first if all threads were busy. On Linux with one processor, next to a task that calls `yield_now` again and again, a visitor waits about 97% less.
- Reading much at once needs less processor time: about 25% less for an upload of 64 KB, and 35 to 50% less for one of 1 MB. `read` of `TcpStream` and `UnixStream` gives everything that has arrived, up to `max`, and no longer at most 16 KB. So a task that keeps its list for the next message needs more memory: about 125% more after a message of 64 KB. Only a `UnixStream` on a Mac still gives about 17 KB at most.
- Reading a lot of data over TLS, such as a large download, takes less processor time.
- **`std/crypto` is faster**: SHA-512, and HMAC with it, take about 25% less time. Signing with Ed25519 takes about 40% less on a Mac and 30% less on Linux with an AMD processor. Verifying takes about 40% less on the Mac and 35% less on Linux. A program that signs is a little larger, because it has a table for that.
- **Checking whether bytes are valid UTF-8** is faster, above all if the text isn't English: on Linux with x86-64, 1 MB of Chinese takes about 75% less time, and 1 MB of German 35% less. It looks at 16 bytes at a time. Short texts got faster as well, in all five languages we measured: making a `str` out of each word takes about 7% less time in English and 30% less in Chinese, on ARM Linux. `str.from_utf8`, `read_file`, `std/fs`, `std/os` and `std/sqlite` use it.
- **Shorter builds after a new function**: in a program with 60 functions or more, a new or renamed function only compiles the C files again that use it. Before, it was all of them. For the server of the playground, such a build takes about 70% less time now.
- On Linux with x86-64, a change in one place of a program hardly makes a loop in another function slower or faster any more. That happened because the loop was then at another place in memory. In our tests it was up to 15%, and now it is about 2%. Programs don't get faster by this on average, and their code gets about 2% larger. This was measured on processors from AMD, not on Intel.
- On a Mac, a server with TLS, or a program that only trusts its own certificates, starts faster and needs less memory: it no longer loads the part of macOS that checks certificates.
- On Linux, the first connection with the certificates of the system is faster and needs less memory: a certificate is only read when a server needs it.
- On Linux, many TLS connections at once need less memory: a program that makes 1,000 calls to web services at the same moment needs about 55% less, and a server with 1,000 waiting connections 15% less. Both also take 2 to 4% less processor time.
- A program only gets the library for TLS, and the frameworks of macOS for certificates, if a function that needs them can run. Before, a function for HTTPS that nothing calls was enough, for example in a library.
- `stream.park(0, go_on)`, which lets a connection wait without a task, starts `go_on` at once if the time limit is 0. Before, it had to wait until the timer saw it.

### Repaired

- **Some programs that used freed memory were accepted**, if a function or a closure made a `&` out of a `&mut`, or if a function moved a pointer to a part of the same data, as in `*at = &at.kids[0]` for a tree. Now the compiler refuses them.
- **Writing into a pipe whose reader has gone is an error now**, `Broken pipe`. This goes for `fs.write_file`, `fs.append_file`, `fs.copy_file` and an open `fs.File`. Before, the program ended without a message. `print` still ends it, as in `program | head`.
- On a Mac, a task that waits for a connection no longer sleeps on although something has arrived. This could happen if several tasks used the same connection at the same moment, for example a `TcpStream` in a `Shared`.
- Tasks that are ready keep their place in the line, also if the thread that should run them has to sleep. Before, tasks that were ready later could go first.
- A task that is ready no longer waits behind another one although a processor is free. This could happen, very rarely, if a thread took over tasks from another one in the moment when a third one went to sleep.
- If a task has collected the start of a line with `os.output()`, and the program panics while `print` shows the rest of it, for example in the `string` function of a value, the line of another task no longer gets between the two.
- On Linux with ARM, `min` and `max` of `0.0` and `-0.0` gave the wrong one of the two if both numbers were known when the program was built, as in `(-0.0).max(0.0)`. Only the sign of the zero was wrong. With clang 14 to 18, one rare case is left: a loop in which all numbers are known.
- A server of `std/http` on a computer that is very busy could cut off a large answer although the visitor was reading. That happened if the server got no turn for most of `write_timeout_ms`, just after it had sent the first part.

## 0.4.3

### Repaired

- **A program that used freed memory was accepted.** A function can get a `&mut` and give a `&` back: `fn view(h: &mut [&mut [int]]) -> &[&mut [int]] from h`. If a struct kept that `&`, and another function stored something in it that lies behind it, the list could still be changed, although the stored `&` led through it. The compiler now says `cannot mutate … while it is borrowed`, or `cannot store a borrow of … into … itself` if both are fields of one value. It only knows what a function says about its parameters, so it also refuses this if the function gets the struct as a `&mut` and stores nothing: let a function that only reads take it as a `&`.
- **After a panic that was caught or only ended a task, a `close` could read a list, a map or a text that was already freed**, if the function had more than 16 values to close; now everything closes in the same order as without a panic.

## 0.4.2

Repairs, two of them for security. A long text prints faster, and `print` loses nothing any more.

### Also new

- **`os.output()`** gives a writer that collects the output and writes it in large pieces, for programs that print a lot: `let mut out = os.output()`, and then `out.write_str(f"{n}\n")` or `out.write_all(&bytes)`. Nothing gets lost when the program ends, also not through `os.exit` or a panic, and a `print` in between comes in the right place. Lines of several tasks don't mix. `out.flush()` writes at once and says if something went wrong, such as a full disk. If nobody calls it, there is a message at the end, and the exit code isn't 0. `os.errors()` is the same for the error output.

### Smaller and faster

- **One `print` is one call to the system**, up to 64 KB, also with line breaks in it. Before, macOS wrote a text line by line. There, a text with 400,000 lines now takes about 97% less time into a pipe, and 99% less into a file. So lines of two programs that write into the same file don't mix either. A longer text or a longer list can take several calls, but the lines of tasks stay whole at any length. `os.eprint` no longer makes a copy of the text.

### Repaired

- **Security, for servers with `TlsServer`:** if a visitor said goodbye before TLS had started, the server used a whole processor core for them until the time limit of `accept`. So a few visitors could slow down a server. It was the same for a client whose server did that. Now the connection ends at once, with `The connection was cut off before its end`.
- **Security, for `std/crypto`:** `chacha20_poly1305_open` on x86-64, and `ed25519_sign` and `ed25519_public_key` everywhere, did slightly different steps for different secrets. Somebody who can measure the time very exactly could have learned something about a tag or a key. Now the steps are the same for every secret, and a test keeps it so. Signing takes up to 10% longer on Linux and about 3% on a Mac.
- `print` no longer loses output without a word. If the disk is full, the program stops with `can't write the output: No space left on device`, and in a task only the task, as with every other panic. If a pipe is full and never waits, or if a signal interrupts the call, `print` goes on until all is written. If nobody reads the output any more, as with `| head -1` or after the window of the terminal was closed, everything stays as it was.
- If a value crashes while `print` shows it, such as the last one of a list, everything before it is printed now, and then a line break. Before, up to 4 KB were missing, and with a short list the whole line.
- If a program closes a `TcpStream` while something from the other side is still unread, the other side now gets everything that was written before. Until now, a part of it could be lost. The web server of `std/http` already did this right.
- If a TLS connection fails, or the program closes it while something is still unread, the other side is told that it has ended. Before, a Mac at the other end could miss that and go on waiting until its own time limit.

## 0.4.1

### Also new

- A test can have a panic on purpose: if `sync.catch_panic` in the test catches it, the test doesn't fail any more, as in `assert(!sync.catch_panic(|| check(-1)))`. A panic that nobody catches still fails the test, also in a task or in the function of a visitor of `std/http`. The exit code of a program is still not 0 after any panic.
- The editor shows it at once when a library can reach more than `kraken.lock` says. Before, only `kraken add` and a build did.

### Smaller and faster

- `f"{value}"` is faster for a type with its own `string`: it takes the text that `string` made, and only copies it if it has room to spare. For a `Uuid`, that is about 15% less time on Linux.
- A program that knows the types of `std/tls` but never makes a connection, a server or a list of certificates no longer has the library for TLS in it. Its first build takes seconds less, too.

### Repaired

- A place of the type `u128` or `i128` that doesn't fit into 64 bits is no longer taken for another one: with `n` as 2^64, `list[n]` read and changed the first item and `list.get(n)` gave it. Now `list[n]` stops the program, and `list.get(n)` gives `none`. It was the same with arrays, `text.lines()[n]` and `text.split(..)[n]`.
- Changing a list directly in a `test` block works, with `clear`, `append`, `extend`, `insert`, `remove`, `truncate` and `reverse`, and so does a loop over `lines()`. Before, `kraken test` stopped with a message of clang such as `call to undeclared function 'kr_list_i64_truncate'`, if no function of the program did the same.
- **Linter and editor**: code after a `while true` is no longer "this code can never run" if the `break` is inside an expression, as in `all.push(next() else { break })`.
- `kraken reach` shows C code also for a module that uses the `pub` functions, structs or constants of C from another module. In 0.4.0, the C code is missing for such a module. Libraries can't use C, so none could hide something this way.
- `kraken reach` also shows a `test` that uses nothing but a built-in function such as `read_file`.
- If an import in `examples/` or `tests/` of a library isn't found because a folder there has the name of the library, the error says so.
- The compiler no longer crashes if a program adds a function without parameters to a type of `std/tls`, with a trait.
- The list of functions after a crash says `Point.string`, and no longer `Point.string$show`.

## 0.4.0

### Libraries

- **Libraries in a folder**: `colors = { path = "../colors" }` under `[dependencies]` in `kraken.toml`, then `import "colors"` and `import "colors/names"`. A library is a folder with a `kraken.toml` and code in `src`, but no `main.kr`. It says which Kraken it needs with `kraken = "0.4"` in `[package]`, and can need other libraries. Two libraries with the same name behind other ones don't get in each other's way. For now, a library can't use C, and a link in its `src` is an error. `kraken check`, `test`, `lint` and `fmt` work in its own folder.
- **Libraries from git**: `kraken add example.com/ada/colors` adds the newest version to `[dependencies]` in `kraken.toml`, and `kraken add example.com/ada/colors@1.4.0` a certain one. `--as paint` gives it another name. A version is a tag such as `v1.4.0`. `kraken.lock` gets the commit and a checksum of the files. Keep that file in git: every later build, on every computer, gets exactly the same code or stops. If several libraries need the same one, everybody gets the highest version that one of them asks for, and never a newer one. 1.x and 2.x can be in the same program. A build only downloads what this computer doesn't have yet, and nothing of a library runs while it is downloaded or built. `kraken doctor` shows where the files are.
- `kraken update` shows which libraries have newer versions, `kraken update colors` takes the newest 1.x, and `kraken remove colors` removes it. After a change in `kraken.toml` by hand, `kraken add` brings `kraken.lock` in line. `kraken add ../colors` adds a folder.
- **What a library can reach** is in `kraken.lock`: files, the network, other programs, C code or environment variables. `kraken add` shows it with the place in the code. If a new version of a library wants something that the old one didn't, `kraken add` and `kraken update` stop and change nothing until you say yes: `kraken update colors --allow net`. Every build compares the code with the lock again.
- `kraken reach` shows for each module of a program whether it can use files, the network, other programs, C code or environment variables, and where: `the network: std/net, in src/report.kr:9:15`. It follows the code through other modules, and counts code that nobody calls too. The C files, libraries and frameworks in `kraken.toml` are in the list as well, with their place there.
- Files in `examples/` and `tests/` of a library can import it by its own name, also `tests/colors.kr` in the library `colors`. Renaming something in the editor changes them too. A library called `my-colors` is `my_colors` in `import`.
- **`kraken = "0.4"`** in `[package]` also works in a program. From 0.4.0 on, a Kraken that is too old then stops with a message that says which one is needed. 0.3.0 stops too, but only says that it doesn't know the key `kraken`.

### C

- **Constants of C**: an `extern "C"` block can declare them, also macros and the values of an `enum`: `const SDL_INIT_VIDEO: u32`. The value comes from the header in every build, so nobody has to copy it. If the type doesn't fit, the message says which one does.
- **Structs of C with fields**: `struct SDL_FRect { x: f32, y: f32, w: f32, h: f32 }` in an `extern "C"` block. A program can make them, use their fields and pass them to C with `&r` and `&mut r`. The places of the fields come from the header, so nothing is copied, and a wrong field is an error that says what C has.
- **Only the fields that a program needs**: `struct SDL_KeyboardEvent { key: u32, repeat: bool, .. }`. With `..`, C has more fields, and they are zero in a new value: `SDL_KeyboardEvent(key: 1, ..)`.
- **Unions of C**: `union SDL_Event { type: u32, key: SDL_KeyboardEvent, .. }`. `SDL_Event(..)` makes one that is all zero, and `event.key.repeat` reads it as C does.
- **Names of C for other files**: `pub` in front of a function, struct, union or constant in an `extern "C"` block, such as `pub fn SDL_Quit()`. After `import "sdl"`, any file can write `sdl.SDL_Quit()`, so only one file has to declare a library.
- C can call functions of Kraken: `fn atexit(f: fn()) -> i32` in an `extern "C"` block takes the name of a function, or a closure that uses nothing from outside. `&fn(..)` is for a function that C only calls during the call, such as the one for `qsort`. clang compares both with the header. A function that C can keep and that can wait, for example for a lock, costs about 5 processor cycles more for each call, because it has to find its task first.
- A function that C can do without is `(fn(*mut u8, i32))?` in an `extern "C"` block, and a call can give `none`, as for `SDL_OpenAudioDeviceStream`.
- A closure that uses variables can go to C if C has a `void *` for it. In the declaration, that is `clicked.data`: `fn window_run(clicked: &mut fn(clicked.data, i32), clicked.data)`. The call is just `window_run(|id| { count += 1 })`. C can also keep a closure, with `clicked: fn(clicked.data, i32)`, and `clicked.free` is the function with which it frees that later.
- After a `&mut xs` for a C function, the other arguments can read `xs`: `memset(&mut xs, 0, xs.len())`. Before, the length needed a variable of its own.
- C macros that are a statement, such as `do { .. } while (0)`, can be declared as functions too. Before, the linker stopped with `Undefined symbols`. And mistakes in the declaration of a macro have clear messages.
- **Objective-C files** (`.m`) can be in a project on a Mac: `sources = ["mac/window.m"]` in `[c]` inside `kraken.toml`. They are built with ARC, and the frameworks that they import are linked by themselves. If a `.c` file or an `extern "C"` block uses a framework, name it: `frameworks = ["CoreGraphics"]`. On Linux, building such a project is an error that says so.
- Two `extern "C"` blocks in one file can be for the same header, also if the header has no guard against being included twice.
- `include = ["."]` and `folders = ["."]` in `[c]` mean the folder of the project. Before, the error was that this folder doesn't exist.
- A `bool` that C has written or given is always `true` or `false`, also if C uses another number for `true`. That includes the items of a list that C can change.
- The C files in `sources` are also built if the program has no `extern "C"` block. Before, a mistake in them gave no error then.

### Also new

- **`std/random`**: random numbers for games, tests and simulations. `random.int(1, 6)`, `random.float()`, `random.bool()`, `random.shuffle(&mut cards)`, `random.shuffled([1, 2, 3])` and `random.pick(&words)`. `Random.with_seed(42)` has the same functions and gives the same numbers in each run, on every computer, for tests. A new version of Kraken can give other ones for the same seed. Keys and passwords still need `os.random_bytes`.
- **`std/uuid`**: ids that are different on all computers. `uuid.v4()` is random, `uuid.v7()` begins with the time, so newer ones come later, and `uuid.parse(&text)` reads one. A `Uuid` prints as `0193f0c1-8d2a-7b14-a0c3-5e9d1f7b2c46` and is a text in JSON. As the key of a map, use its number: `users[id.number()] = user`.
- **Constants as arms of a `when`**: `when key { KEY_LEFT { left() } KEY_RIGHT { right() } _ {} }`, with constants of Kraken and of C. A name that isn't a constant is an error, and never a new variable.
- **Editors**: VS Code, Neovim and Zed colour blocks of C: `extern "C"`, structs with fields and `..`, `union`, constants without a value, and `clicked.data`. Zed also knows pointers such as `*mut u8`, closures, and types such as `sync.Task[int fails str]`. A text without its second quote ends with its line there.

### Faster

- In programs with 60 and more functions, small functions that call other small functions are now as fast as in a small program, if at most five are inside each other. Before, three were the limit.
- Checksums use the instructions that the processor has for SHA-256. A check with a library of 10 MB from git needs over 50% less processor time than before, and a build where nothing changed a little less.

### Repaired

- A line of `print` goes out in one piece, with its end, also if many tasks print at the same time. Before, lines could get into each other, such as `1234512345`. This also holds for several values, for long lists, and for a type whose `string` prints something itself, which now comes before the line. Long texts of `os.eprint` stay whole in a pipe as well.
- C code is compiled again if a header changes without another size or time, if `CPATH` changes, and if a header appears that clang finds before the old one: in an earlier folder of `include`, next to the Kraken file or in `/usr/local/include`. Before, the program kept the old code, and a declaration that had become wrong gave no error.
- If the linker finds a mistake in the C files of a project, the error names the file, such as `c/helper.c`, and not a name in the cache. A C file with a `main` of its own, as in each project of Xcode, has a clear error. On Linux, if a C function used something that is missing, the error said that the function itself was missing.
- Two modules can each have a function with the name of a built-in type, such as `int`. Before, that was an error, and one of them could be called without its module.
- In a release build, a loop that changes a list now sees what C does with its items, and C sees the changes of the loop. Before, one of them could have the old value if C had kept a pointer to an item.
- A closure in the `string` of an `impl Debug`, as in `return f"guarded {self.m.with_lock(|n| *n)}"`, works. Before, `kraken build` crashed, although `kraken check` had found no mistake.
- `count.get()` on a `Mutex` says what to write: `count.with_lock(|value| *value)`. Before, the message suggested `set`.

## 0.3.0

- **Closures**: functions without a name that can use the variables around them. `sum(&xs, |x| x * k)` works for a function with a parameter `f: &fn(int) -> int`, and with `f: &mut fn(int)` the closure can also change variables.
- **Closures that are kept**: a `fn(int) -> int` without a `&` can also be a closure, in a variable, a field, a list or a map, and a function can give one back: `fn adder(n: int) -> (fn(int) -> int) { return |x| x + n }`. It owns what it uses, and its copies share that, so it can only read it. Functions without such closures cost nothing more.
- **Lists**: `users.filter(|u| u.age > 17)`, and `map`, `find`, `any`, `all` and `count`. `filter` and `find` point into the list, and numbers are copied. A chain such as `users.filter(..).map(..)` makes one list, and none with a `for` loop or `.len()` after it. `users.sort_by(|a, b| a.age < b.age)` sorts the list, and `users.retain(|u| u.age > 17)` removes the others from it.
- A task can run a closure: `sync.spawn(|| count(&text))`. It owns what it uses, so `text` moves into the task, and numbers are copied. `spawn1`, `spawn2` and `spawn3` still work.
- `sync.catch_panic(|| ..)` takes a closure as well: `let answer = sync.catch_panic(|| answer_to(&request)) else { return }`. It can use what is around it, but not change it.
- `update` and `with_lock` of a `Mutex` take a closure, too, and it can use, change and give away what is around it: `users.update(|all| all.push(user))`. `update_with` and `with_lock_with` still work, but are hardly needed any more.
- **Changed, can break programs: `&fn(..)` now means a closure.** A pointer to a variable that holds a function is written `&(fn(..))`, and `&mut (fn(..))` to put another function in there. Before: `fn swap(f: &mut fn(int) -> int) { *f = half }`. Now: `fn swap(f: &mut (fn(int) -> int)) { *f = half }`. For the old form, the compiler says what to write.
- A struct with several pointers can be passed on: a function can lend it, put it into another struct and give it away, also if it has a `&mut` next to other pointers. `get_or_insert` and `replace` take one too. Before, many safe programs got `cannot store a borrow of x into x itself`.
- A `&str` works wherever a `str` is needed: `User(name: word)`, `names.push(word)`, `return line[1..]`. It is copied there, as with `str(word)`, which still works. Since 0.6.1, only text in quotes does this.
- `kraken lint` says where a text is copied for nothing: if the function only reads it, or if nothing uses the text afterwards. `--fix` repairs both.
- The folder with compiled parts, `~/.cache/kraken`, stays at about 1 GB. Before, it could grow to many times that. What no build has used for 5 days goes, then the oldest files. `kraken doctor` shows its size and where it is.
- If the disk is full, a build says so.

### Faster

- A `Mutex` that nobody else is using at the moment costs about 35% less on a Mac with an Apple processor, and 5% less on an ARM server with Linux.
- Programs with 60 and more functions can run faster: a loop over a `Deque` takes about 65% less time there, the same as in a small program. A second build of a large program after a small change takes much less time.
- In a program with tasks, functions with many values that have to be closed compile much faster and are smaller. In a test program with 100 texts in one function, `clang` needs about 85% less time, and the program has 75% less code. In another one, it is 70% less time.

### Repaired

- A crash in a function that never returns, such as a worker with `while true` and no `break`, now closes the values of this function. Before, they stayed open, and a receiver could wait forever for a task that had crashed.
- In release, a crash in `task.wait()` or `sync.wait_all(..)` named the wrong line, or none, if the call was the last thing in its function.
- `kraken lint` no longer says that a task on a line by itself, as in `sync.spawn(work)`, closes right away. It runs to its end.
- On Linux, building the same program twice gives the same bytes. Before, the name of a temporary file with the time in it was in a small program.
- `std/http` on Linux: when the memory for answers that nobody reads is full, somebody who reads slowly keeps their download. Before, they could lose it to others who had sent several requests at once and read nothing.

## 0.2.5

- After a crash, the message lists the functions that led there, each with file, line and column, in debug and in release: `called by receipt at src/main.kr:21:12`.
- `sync.spawn(f)` and `sync.spawn_os(f)` give a task, and `task.wait()` gives the result of `f`: `let n = sync.spawn(count).wait()`. If `f` can fail, so does `wait`: `try task.wait()`. `sync.wait_each(tasks)` waits for a whole list and gives all results in order. The type is `sync.Task[int]`, `sync.Task[int fails str]` or, for a function without a result, `sync.Task[void]`. Programs that don't wait are the same machine code as before.

### Repaired

- A `? :` inside of another one, with only calls that give nothing, didn't compile: `a ? f() : b ? g() : h()`.

## 0.2.4

### New

- `try` turns an error into the one of the function. With `fails str`, it takes a `&str` and every error with an `impl Debug`: `fn load(text: &str) -> [int] fails str { return try json.parse(text) }`. For an own error type, write the way once: `impl From[json.ParseError] for AppError { fn from(error: json.ParseError) -> Self { return AppError.Json(error) } }`.

### Faster

- Functions that can fail need fewer instructions while nothing fails.
- Channels of `std/sync` need less processor time if a thread sends faster than the others take, up to 25% less for many small values. With several senders and receivers at once, they wait less for each other.

### Programs that do something else now

- `print(err)` and `f"{err}"` show the text of an error of `json`, `toml`, `csv`, `regex` and `http`, such as `line 1, column 5: expected a value, but the text ended`. Before, they showed its fields. `err.to_text()` stays.

## 0.2.3

- A text in quotes works wherever a `str` is needed: `User(name: "Ada")`, `names.push("Bo")`, `return "none"`. `str("Ada")` still works.
- `when` works with a `str?`, a `&int`, a `bool?` and other optionals and pointers of texts, numbers, chars and bools.

### Repaired

- The compiler accepted some wrong programs that could read memory after it was freed. It refuses them now. If you have an older version, update.

## 0.2.2

### New

- Maps have `get_or_insert`: `*counts.get_or_insert(word, 0) += 1` counts with one search, and `groups.get_or_insert(name, []).push(user)` fills lists. The value goes in only if the key is missing, and a `str` key is copied only then. `kraken lint --fix` changes the long form `m[key] = (m.get(key).copy() else 0) + 1`.
- `for i, x in list` gives the number of each item too. It works for lists, arrays, slices, lines and parts of a text, and types with their own `next`.
- `kraken build --cpu=native` makes a program for the processor in this computer, which can be faster there, and `--cpu=<name>` one for another. The results stay the same. `kraken run` has it too.

### Faster

- Threads that build and free many small values at the same time get faster: trees on 8 threads need about 35% less processor time, with the same memory.

### Repaired

- More wrong programs are refused that take a struct with two `&mut` out of a list, an optional or a map, and store one pointer behind the other. A few correct programs are refused with them: give each struct to the function by value instead of the whole list. <!-- later -->

## 0.2.1

- `Deque` and `BTreeMap` are faster and need less memory: a `Deque` of a million numbers takes about 45% less. `insert` and `remove` on a list are faster when only a few items move.

### Repaired

- A function or a C pointer alone in formatted text, such as `f"{handler}"`, crashed the compiler. It shows `<fn>` now, as `print` does.

## 0.2.0

Everything since 24 December 2026, the first day of today's language in git. Before that, there was only 0.1.0.

### Changes that break programs

**A channel has two ends** (26 December). `sender` puts values in, `receiver` takes them out. The receiver gets `none` as soon as the last sender is gone, so nobody has to close the channel for that.

Before:

```kraken
import "std/sync"

fn work(out: sync.Channel[int]) {
    out.send(1)
    out.close_channel()
}

fn main() {
    let c = sync.channel[int](4)
    sync.spawn1(work, c.clone_handle())
    print(c.recv() else 0)
}
```

Now:

```kraken
import "std/sync"

fn work(out: sync.Sender[int]) {
    out.send(1)
}

fn main() {
    let c = sync.channel[int](4)
    sync.spawn1(work, c.sender)
    print(c.receiver.recv() else 0)
}
```

**`try_send` and `send_timeout` fail instead of giving `false`** (26 December). The error has the value that wasn't sent, so it isn't lost.

Before:

```kraken
import "std/sync"

fn main() {
    let c = sync.channel[str](1)
    if !c.try_send(str("a")) { print("full") }
}
```

Now:

```kraken
import "std/sync"

fn main() {
    let c = sync.channel[str](1)
    c.sender.try_send(str("a")) else err {
        print("full:", err.value())
        return
    }
}
```

**The body of an HTTP response is a `Body`** (26 December). It was a list of bytes. Now many responses can share one file without a copy.

Before:

```kraken
import "std/http"

fn main() {
    let mut r = http.Response.text(http.Status.Ok, "hello")
    print(http.to_text(&r.body) else str(""))
    r.body = "bye".bytes().copy()
}
```

Now:

```kraken
import "std/http"

fn main() {
    let mut r = http.Response.text(http.Status.Ok, "hello")
    print(http.to_text(r.body.bytes()) else str(""))
    r.body = http.Body.Bytes(content: "bye".bytes().copy())
}
```

**`when` on a `&mut` gives pointers to the values inside** (25 December), so an arm can change them. For the values themselves, write `when *step`.

Before:

```kraken
enum Step { Go(n: int), Done }

fn next(step: &mut Step) {
    when step {
        Go(n) { *step = n > 1 ? Step.Go(n: n - 1) : Step.Done }
        Done {}
    }
}

fn main() {
    let mut step = Step.Go(n: 2)
    next(&mut step)
}
```

Now:

```kraken
enum Step { Go(n: int), Done }

fn next(step: &mut Step) {
    when *step {
        Go(n) { *step = n > 1 ? Step.Go(n: n - 1) : Step.Done }
        Done {}
    }
}

fn main() {
    let mut step = Step.Go(n: 2)
    next(&mut step)
}
```

**A variable hides a function with the same name, also in a call** (24 December), because a variable can hold a function now.

Before:

```kraken
fn size() -> int { return 5 }

fn main() {
    let size = size()
    print(size, size())
}
```

Now:

```kraken
fn size() -> int { return 5 }

fn main() {
    let first = size()
    print(first, size())
}
```

**Constants have to fit** (26 December). A number that is too large for its type is an error. Before, only a part of it was left, here 44.

Before:

```kraken
const LIMIT: u8 = 200 + 100

fn main() { print(LIMIT) }
```

Now:

```kraken
const LIMIT: u16 = 200 + 100

fn main() { print(LIMIT) }
```

### Programs that do something else now

They are right in both versions, so the compiler can't say anything about them.

- **A value stays in its variable if no arm of a `when` takes something out of it** (27 December). It closes at the end of its block, and no longer after the `when`. This program printed `close a`, then `1`. Now it prints `1`, then `close a`. To close the value earlier, put it and its `when` into a function of their own.

  ```kraken
  struct Log {
      name: str

      auto fn close(self) { print("close", self.name) }
  }

  enum Event { Named(int, Log), Empty }

  fn main() {
      let event = Event.Named(1, Log(name: str("a")))
      let n = when event {
          Named(n, _) { n }
          Empty { 0 }
      }
      print(n)
  }
  ```

- **Some values of the library look different in `print`** (27 December). A `Mutex`, `Sender`, `Receiver` or `Db` shows `Mutex(..)`, without its address in memory. A `Shared` shows the value in it. A `Set` shows `{1, 2}`, a `Deque` `[1, 2]` and a `BTreeMap` `{1: "a"}`, where all their fields were before.
- **`trim` removes all white space of Unicode** (26 December), as in Rust. `"a\u{a0}".trim()` had 3 bytes and has 1 now.
- **Shifting by too many bits stops a debug build** (26 December). `1 << n` with an `n` of 70 was 64, and still is in a release build.
- **`print` shows what is in a value** (25 December). `print([1, 2])` printed `<[i64]>` and prints `[1, 2]` now.

Some unsafe programs were accepted by mistake, for example one that changes a text while a loop goes over its lines. They are errors now, and each error says where the two places are.

### New

**27 December**

- Traits can be limits: `fn show[T: Shape](shape: &T)`. They can use `Self`, and their functions can have a body.
- With `impl Debug`, a type has a text of its own for `print` and `f"{x}"`, and every value can stand in formatted text.
- `when` takes a `str` as well as a `&str`, and `s.strip_prefix("a")` and `s.strip_suffix("a")` give the rest of a text.
- JSON for your own structs without extra code: `let user: User = json.parse(text) else err { ... }` and `json.stringify(&user)`. With `impl Codable`, fields get other names or are left out, or a type gets a form of its own.
- Structs, enums and optionals are as small as in Rust, and lists need less memory.
- After an install, the server for the editor goes on as the new version. No restart is needed.
- On macOS, time limits use the clock that the system waits with, so nothing ends too early.

**26 December**

- `if let x = value { ... }`, traits with `impl Shape for Circle`, slices such as `xs[1..3]`, arms such as `A(n) | B(n)`, text over several lines with `"""`, constants as the length of an array, and `%` for decimal numbers.
- Programs can call C functions with `extern "C"`.
- New in the library: `std/tls`, `std/compress` and `std/c`. `std/http` has a complete server with routes and time limits.
- A crash ends only its own task, and its message says the file, line and column.
- Maps and sets need less memory. Decimal numbers as text are the same as in Rust.
- `kraken run app.kr -- a b` passes arguments to the program. `kraken lint --fix` repairs invisible characters.

**25 December**

- The library comes with the compiler: `collections`, `crypto`, `csv`, `encoding`, `exec`, `fs`, `hash`, `http`, `json`, `markdown`, `math`, `net`, `os`, `path`, `regex`, `sqlite`, `sync`, `template`, `toml` and more.
- Tasks with `sync.spawn`, channels, `Mutex` and `Shared`.
- `auto fn close`, `equals` for your own types, loops over maps, text and your own types, `const`, `test`, and `{x:.2}` in formatted text.
- `kraken new`, `kraken test`, `kraken doctor` and `kraken.toml`.
- Errors show the places in the code and what to write.

**24 December**

- Methods, generics such as `Stack[T]`, `from`, modules with `import` and `pub`, formatted text such as `f"{name}"`, and functions as values.
- Types that contain themselves need no `Box`, and there are no arenas any more.
