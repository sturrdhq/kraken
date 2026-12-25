# Kraken Diagnostics Voice Guide

This guide defines how Kraken compiler errors are written and laid out. Every error message in the lexer, parser, module loader, name resolver, and type/borrow checker follows these rules.

## Core Principles

1. **Answers first.** State what went wrong in plain English on the first line, then show the code that caused it, then give a concrete next step.
2. **Warm, plain, and calm.** Write like a helpful teammate sitting next to the programmer. Never scold, never joke, never talk down, and never pad with filler.
3. **100% deterministic.** The same source code must always produce the exact same bytes. Never vary phrasing, never add random quips, and always order files, lines, labels, and suggestions deterministically.
4. **Show the whole story in the code.** Use `^^^` on the error site and `---` on the earlier move, borrow, declaration, signature, or call site so the programmer sees the cause without hunting through files.
5. **Only suggest fixes that compile.** Never suggest `try` inside `fn main()` (which cannot declare `fails`), never suggest `.copy()` on a type with `auto fn close(self)`, and omit `help` when there is no reliable fix rather than guessing.
6. **Keep simple errors short.** Do not add `= note:`, `= help:`, or filler labels for self-evident mistakes like a missing variable, a plain type mismatch (`int` vs `bool`), missing `mut`, or an unclosed delimiter whose opening token is already underlined. If the headline and span labels already say everything the programmer needs, stop there. Save `= note:` and `= help:` for cases where they give genuinely new information (a typo suggestion, a borrow/move fix, a missing `from`, `try`/`else`, or cross-file `pub`).

## Tone and Vocabulary

- **Avoid:** jokes or chatty openers (`Oops`, `Uh oh`, `Hmm`), scolding (`you forgot`, `illegal`, `invalid`), textbook jargon (`non-Copy binding`, `referent does not live long enough`, `violates aliasing invariants`), pluralization hacks (`variant(s)` — use real singular/plural), and anthropomorphism (code and types do not "want", "like", "know", or "complain").
- **Quote syntax consistently:**
  - Code, names, keywords, types, and operators go in backticks: `` `names` ``, `` `let mut` ``, `` `&str` ``, `` `)` ``.
  - Module paths go in double quotes, matching `import`: `"net/http"`.
- **Use Kraken's vocabulary consistently:**

| Prefer | Avoid |
| :--- | :--- |
| borrow / borrowed | reference / referent (in prose; use `&T` / `&mut T` in code) |
| moved / copied | non-Copy / moved out of binding |
| variable | binding / identifier |
| returns nothing | unit / void value (use `` `void` `` only when quoting the type) |
| dropped when `f` returns | lifetime expires / does not live long enough |
| cannot find variable `` `x` `` | undefined identifier `` `x` `` |
| not mutable | immutable binding (use `not mutable` in prose) |

## Diagnostic Layout

All errors render through `src/diagnostics.rs` with this exact structure:

```text
error: <headline>
  --> <primary-file>:<line>:<col>
   |
 3 |     <earlier source line>
   |                 ----- <short label>
...
12 |     <primary source line>
   |           ^^^^^ <short label>
   |
 ::: <other-file>:<line>:<col>
   |
 2 | <source line in other file>
   |             ----- <short label>
   = note: <fact or reason>
   = help: <concrete next step>
```

### Part-by-Part Rules

- **Headline (`error: <message>`)**
  - One line, lowercase start (except capitalized names in backticks), no trailing period.
  - Name the concrete variable, type, function, or token when known.
  - State the problem only — put the fix in `help`, not in parentheses at the end of the headline.
  - `Diagnostic::code` (such as `"use-after-move"`) is stored for tests, LSP, and future docs, and is **not printed** in CLI output.
- **Spans and labels (`^^^` and `---`)**
  - `-->` always points to the primary span (`^^^`). Secondary files use `:::` pointing to the earliest span shown in that file, separated from the previous file by an empty ` |` line.
  - Lines inside one file appear in source order. One skipped line between two marked lines is shown verbatim; two or more collapse to `...`.
  - On the same line, the rightmost non-colliding label sits next to its marks; earlier labels hang below with `|`.
  - Multi-line spans underline only their first line.
  - Labels are short lowercase fragments (2 to 6 words), no trailing period, because they share a line with the code. Omit the primary label when there are no secondary spans and the headline already says the exact same thing.
- **Note (`= note:`)**
  - Optional — omit by default. Use only when a fact is not already obvious from the headline and span labels (such as why a borrow rule applies, or which type argument was substituted in generic code).
  - Lowercase start, no trailing period for a single clause. Appears directly after the last code line with no empty ` |` separator.
  - Individual errors use 0 or 1 `note`. Layered context (like generic instantiation) may add a second `= note:` line (`notes: Vec<String>` in Phase 2).
- **Help (`= help:`)**
  - Optional — omit when the headline and spans already make the fix obvious (such as `let mut`, missing `)`, or an undefined variable with no close match). At most one per error (may span multiple lines for a short code snippet).
  - Always appears after `= note:`.
  - Uses the programmer's own names and concrete Kraken syntax.
- **Rendering guarantees**
  - Tabs expand to 4 spaces; CJK and emoji count as 2 columns; control and bidi-override characters render as `U+FFFD`.
  - Colors apply only on a terminal when `NO_COLOR` is unset or empty and `CLICOLOR` is not `0`.

## Typo Suggestions (`did you mean ...?`)

Name lookups use `diagnostics::suggest_similar` (case- and `_`-insensitive, deterministic tie-breaking; max edits by shorter folded length: 1 -> none, 2 -> case/`_` only, 3–5 -> 1 edit, 6–8 -> 2 edits, 9+ -> 3 edits).

- Always place the suggestion in ``= help: did you mean `<name>`?`` (never `= note:`), ending with `?`.
- When the suggested declaration is in scope in the project, point a secondary `---` label at it.
- When `suggest_similar` returns `None`, omit the suggestion line.

| Kind | Headline | Help (when a close match exists) |
| :--- | :--- | :--- |
| Variable | ``cannot find variable `usr_name` `` | ``did you mean `user_name`?`` |
| Field | `` `User` has no field `emial` `` | ``did you mean `email`?`` |
| Method | `` `User` has no method `firs_name` `` | ``did you mean `first_name`?`` |
| Type | ``cannot find type `Usre` `` | ``did you mean `User`?`` |
| Enum variant | `` `Status` has no variant `Peding` `` | ``did you mean `Pending`?`` |

## Phase 2 Plumbing Prerequisites

Before compiler passes emit their own `note`, `help`, and `labels`, land these three plumbing updates from Phase 1 review:

1. Change `Diagnostic::note: Option<String>` to `notes: Vec<String>` so generic instantiation (`src/checker/generics.rs`) appends its type-substitution note instead of overwriting an inner error's note.
2. Extend `names::show` (`src/names.rs`) to rewrite internal `module::Name` paths in `notes`, `help`, and every `label.message`.
3. Update `src/lint.rs` to print `= note:` before `= help:` and render `file.errors` with `project.render_with(error, style)`.

---

## Before and After Mockups

Each **Before** block is the exact output of the current Kraken compiler. Each **After** block is the target Phase 2 output under this guide.

### 1. Moved value (use-after-move)

```kraken
fn main() {
    let names = [str("Ada"), str("Grace")]
    let other = names
    print(names)
}
```

**Before**
```text
error: use of moved value `names`
 --> main.kr:4:11
  |
4 |     print(names)
  |           ^^^^^
```

**After**
```text
error: `names` was already moved
 --> main.kr:4:11
  |
3 |     let other = names
  |                 ----- moved here
4 |     print(names)
  |           ^^^^^ used here after move
  = help: borrow it with `&names`, or copy it with `names.copy()`
```

### 2. Borrow conflict (mutate while borrowed)

```kraken
fn main() {
    let mut scores = [10, 20, 30]
    let first = &scores[0]
    scores.push(40)
    print(*first)
}
```

**Before**
```text
error: cannot push into `scores` while it is borrowed
 --> main.kr:4:5
  |
4 |     scores.push(40)
  |     ^^^^^^^^^^^^^^^
```

**After**
```text
error: cannot push into `scores` while it is borrowed
 --> main.kr:4:5
  |
3 |     let first = &scores[0]
  |                 ---------- borrow starts here
4 |     scores.push(40)
  |     ^^^^^^^^^^^^^^^ modified here
5 |     print(*first)
  |           ------ borrow is still used here
  = help: finish using `first` before calling `scores.push`, or copy the element with `let first = scores[0]`
```

### 3. Misspelled variable

```kraken
fn main() {
    let user_name = "Ada"
    print(usr_name)
}
```

**Before**
```text
error: undefined variable `usr_name`
 --> main.kr:3:11
  |
3 |     print(usr_name)
  |           ^^^^^^^^
```

**After (when a close match exists)**
```text
error: cannot find variable `usr_name`
 --> main.kr:3:11
  |
2 |     let user_name = "Ada"
  |         --------- declared here
3 |     print(usr_name)
  |           ^^^^^^^^
  = help: did you mean `user_name`?
```

*(When no close match exists, show only the headline and `^^^^^^^^` with no label, no `= note:`, and no `= help:`.)*

### 4. Misspelled field

```kraken
struct User {
    name: str
    email: str
}

fn show(user: &User) {
    print(user.emial)
}
```

**Before**
```text
error: struct `User` has no field `emial`
 --> main.kr:7:16
  |
7 |     print(user.emial)
  |                ^^^^^
```

**After**
```text
error: `User` has no field `emial`
 --> main.kr:7:16
  |
3 |     email: str
  |     ----- defined here
...
7 |     print(user.emial)
  |                ^^^^^
  = help: did you mean `email`?
```

*(When no close match exists, omit the secondary span and `= help:`. Misspelled methods, types, and enum variants follow the same shape using the headline templates in the Typo Suggestions table above.)*

### 5. Missing `mut`

```kraken
fn main() {
    let count = 0
    count = count + 1
    print(count)
}
```

**Before**
```text
error: cannot assign to immutable variable `count` (declare with `let mut`)
 --> main.kr:3:5
  |
3 |     count = count + 1
  |     ^^^^^
```

**After**
```text
error: cannot assign to `count` because it is not mutable
 --> main.kr:3:5
  |
2 |     let count = 0
  |         ----- declared without `mut`
3 |     count = count + 1
  |     ^^^^^
```

*(No `= note:` or `= help:` needed: pointing at the declaration without `mut` already shows the fix.)*

### 6. Type mismatch

```kraken
fn greet(name: str) {
    print(name)
}

fn main() {
    greet("Ada")
}
```

**Before**
```text
error: type mismatch: expected `str`, found `&str`
 --> main.kr:6:11
  |
6 |     greet("Ada")
  |           ^^^^^
```

**After**
```text
error: type mismatch: expected `str`, found `&str`
 --> main.kr:6:11
  |
1 | fn greet(name: str) {
  |          --------- parameter takes `str`
...
6 |     greet("Ada")
  |           ^^^^^ expected `str`, found `&str`
  = help: pass an owned string with `str("Ada")`, or change `name` to `&str`
```

*(Emit `help` on type mismatches only when a known conversion applies, such as `&str` to `str` via `str(...)`, numeric widths via `as`, or `T` to `&T` via `&`. For plain mismatches like `int` vs `bool`, omit both `= note:` and `= help:`.)*

### 7. Non-exhaustive `when`

```kraken
enum Status {
    Pending
    Active
    Closed
}

fn label(status: &Status) -> &str {
    when status {
        Pending { return "pending" }
        Active { return "active" }
    }
}
```

**Before**
```text
error: non-exhaustive `when` on enum `Status`: missing variant(s): Closed
 --> main.kr:8:5
  |
8 |     when status {
  |     ^^^^^^^^^^^^^
```

**After**
```text
error: `when` does not cover every variant of `Status`
 --> main.kr:8:5
  |
4 |     Closed
  |     ------ not handled
...
8 |     when status {
  |     ^^^^^^^^^^^^^ missing `Closed`
  = help: add an arm for `Closed`, or add a `_` arm to match the rest
```

*(When 1 to 3 variants are missing, point `---` at each missing variant; when 4 or more are missing, point `---` at `enum Status` and list the first few in the label.)*

### 8. Returning a local borrow

```kraken
fn greeting() -> &str {
    let msg = str("hello")
    return &msg
}
```

**Before**
```text
error: cannot return a value that borrows a local variable (use `.copy()` to return an owned copy)
 --> main.kr:3:12
  |
3 |     return &msg
  |            ^^^^
```

**After**
```text
error: cannot return a borrow of local variable `msg`
 --> main.kr:3:12
  |
2 |     let msg = str("hello")
  |         --- dropped when `greeting` returns
3 |     return &msg
  |            ^^^^ returns a borrow of `msg`
  = help: return an owned `str` instead: change the return type to `-> str` and write `return msg`
```

### 9. Missing `from` clause

```kraken
struct Cache {
    items: [&str]

    fn add(&mut self, item: &str) {
        self.items.push(item)
    }
}
```

**Before**
```text
error: this stores a borrow from `item` in `self`, so the signature has to say so: `&mut self from item`
 --> main.kr:5:25
  |
5 |         self.items.push(item)
  |                         ^^^^
```

**After**
```text
error: `add` stores a borrow from `item` in `self`
 --> main.kr:5:25
  |
4 |     fn add(&mut self, item: &str) {
  |            --------- signature does not list `item`
5 |         self.items.push(item)
  |                         ^^^^ borrow from `item` stored in `self`
  = note: a function that stores a borrow in a `&mut` parameter must list its source with `from`
  = help: update the parameter to `&mut self from item`
```

### 10. Unhandled `fails`

```kraken
fn load_config(path: &str) -> str fails &str {
    return try read_file(path)
}

fn startup() fails &str {
    let text = load_config("app.cfg")
}
```

**Before**
```text
error: unhandled error on `str fails &str`: handle it with `else` or propagate with `try`
 --> main.kr:6:16
  |
6 |     let text = load_config("app.cfg")
  |                ^^^^^^^^^^^^^^^^^^^^^^
```

**After**
```text
error: unhandled error from `load_config`
 --> main.kr:6:16
  |
1 | fn load_config(path: &str) -> str fails &str {
  |                                   ---------- can fail with `&str`
...
6 |     let text = load_config("app.cfg")
  |                ^^^^^^^^^^^^^^^^^^^^^^ error is not handled here
  = help: use `try load_config("app.cfg")` to pass the error to the caller, or `else err { ... }` to handle it here
```

*(Inside `fn main()`, which cannot declare `fails`, suggest `else err { ... }` only — do not suggest `try`.)*

### 11. Unwrapped `T?`

```kraken
struct User {
    name: str
}

fn find_user(id: int) -> User? {
    return none
}

fn main() {
    let user = find_user(42)
    print(user.name)
}
```

**Before**
```text
error: cannot access field `.name` on optional `User?`; handle `none` with `else` first
  --> main.kr:11:16
   |
11 |     print(user.name)
   |                ^^^^
```

**After**
```text
error: cannot access `.name` on optional value `user`
  --> main.kr:11:16
   |
10 |     let user = find_user(42)
   |         ---- has type `User?` (may be `none`)
11 |     print(user.name)
   |                ^^^^ unwrap `user` before reading `.name`
   = help: handle `none` with `else`: `let user = find_user(42) else { return }`
```

### 12. Private member or import (cross-file)

```kraken
// main.kr
import "net/http"

fn main() {
    http.build_headers()
}

// net/http/client.kr
fn build_headers() -> &str {
    return "Accept: */*"
}
```

**Before**
```text
error: the function `build_headers` is private to "net/http"
 --> main.kr:4:10
  |
4 |     http.build_headers()
  |          ^^^^^^^^^^^^^
  = note: to use it outside its module, write `pub fn build_headers` where it is declared
```

**After**
```text
error: function `build_headers` is private to "net/http"
 --> main.kr:4:10
  |
4 |     http.build_headers()
  |          ^^^^^^^^^^^^^ private function
  |
 ::: net/http/client.kr:1:4
  |
1 | fn build_headers() -> &str {
  |    ------------- defined here without `pub`
  = help: make it public in "net/http" with `pub fn build_headers`
```

### 13. Syntax error

```kraken
fn main() {
    let total = (1 + 2
    print(total)
}
```

**Before**
```text
error: expected `)`, found `print`
 --> main.kr:3:5
  |
3 |     print(total)
  |     ^^^^^
```

**After**
```text
error: unclosed `(`
 --> main.kr:3:5
  |
2 |     let total = (1 + 2
  |                 - opened here
3 |     print(total)
  |     ^^^^^ expected `)` before `print`
```

*(No `= help:` needed: the opening `(` and expected `)` already show the fix.)*

### 14. `void` used as a value

```kraken
fn log_ready() {
    print("ready")
}

fn main() {
    let status = log_ready()
    print(status)
}
```

**Before**
```text
error: `log_ready` returns nothing, so there is no value to use
 --> main.kr:6:18
  |
6 |     let status = log_ready()
  |                  ^^^^^^^^^^^
```

**After**
```text
error: `log_ready` does not return a value
 --> main.kr:6:18
  |
1 | fn log_ready() {
  | -------------- returns nothing
...
6 |     let status = log_ready()
  |                  ^^^^^^^^^^^
```

### 15. Error inside generic code (same-line spans and call-site origin)

```kraken
fn duplicate[T](x: T) -> [T] {
    return [x, x]
}

fn main() {
    let xs = duplicate(str("hi"))
    print(xs)
}
```

**Before**
```text
error: use of moved value `x`
 --> main.kr:2:16
  |
2 |     return [x, x]
  |                ^
  = note: `T` is `str`, because of main.kr:6:14
```

**After**
```text
error: `x` was already moved
 --> main.kr:2:16
  |
2 |     return [x, x]
  |             -  ^ used here after move
  |             |
  |             moved here
...
6 |     let xs = duplicate(str("hi"))
  |              -------------------- called here
  = note: in `duplicate[str]` (`T` is `str`)
  = help: copy it with `x.copy()`, or take `&T` if you only need to read `x`
```
