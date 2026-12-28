# Text

Text has two types. `str` owns its text and can grow. `&str` points at text that is somewhere else and can only be read.

## str and &str

| | `str` | `&str` |
| :--- | :--- | :--- |
| Owns the text | Yes, and frees it at the end | No |
| Can change | Yes, with `let mut` | No |
| Costs when made | Memory for a copy | Nothing |
| Comes from | `text.copy()`, `f"..."`, or text in quotes [where a `str` is needed](#where-a-str-is-needed) | `"hi"`, `"""` over several lines, `&name`, `name[0..3]`, `name.trim()` |

A function that only reads text should take a `&str`, because `&name` and `"hi"` both fit.

```kraken
fn greet(name: &str) -> str {
    return f"Hello {name}"
}

fn main() {
    let owned = str("Ada")
    print(greet(&owned), greet("Grace"))
    let part: &str = owned[0..2]
    print(part, owned == "Ada")
}
//> Hello Ada Hello Grace
//> Ad true
```

Text is always UTF-8. All positions and lengths count bytes and not characters, so `"é".len()` is 2. To go over the characters, use a [`for` loop](ref-loops.md#collections).

## Where a str is needed

Text in quotes becomes a `str` by itself wherever one is needed. Every other `&str` needs a `.copy()`, so you can see where text is copied:

```kraken
struct User { name: str, nick: str?, tags: [str] }

fn title(user: &User) -> str {
    if user.tags.is_empty() { return "guest" }
    return user.tags[0].copy()
}

fn main() {
    let line = "Ada admin editor"
    let mut user = User(name: line[0..3].copy(), nick: none, tags: ["new"])
    for word in line[4..].split(" ") { user.tags.push(word.copy()) }
    user.nick = "Countess"
    print(title(&user), user.tags, user.nick else "no nickname")
}
//> new ["new", "admin", "editor"] Countess
```

- **Text in quotes** can be an argument, a field, an item of a list or map, the value after `return` or `else`, and the value of an `if` or `when`. It can also [stand on several lines](#over-several-lines).
- **Everything else** needs the `.copy()`: a variable, a parameter, a field, a constant, a part such as `line[0..3]`, and the result of a call. Without it, you get [an error](ref-compiler-errors.md#type-mismatch) that shows your line with the `.copy()` in it.
- **To keep using a `str`,** also write `save(name.copy())`. `save(name)` gives it away.
- **Without a type, text in quotes is a `&str`:** `let x = "a"` and `["a", "b"]`. For text that changes later, write `let mut out = str("")` or `let mut out: str = ""`. For a list, `let names: [str] = ["Ada", "Grace"]`.
- **Text that is only read needs no copy,** as in `name == word`, `ages[word]`, `ages.get(word)` and `print(word)`, or for a parameter that is a `&str`.
- `str(word)` does the same as `word.copy()`.

## Literals

`"text"` stands on one line. The [escapes](ref-bool-and-char.md#escapes) are `\n`, `\t`, `\"`, `\\` and a few more. `{` has no meaning in it, only in [formatted text](ref-formatted-text.md).

### Over several lines

Put `"""` before and after a text that has several lines. The code can stay indented, because the spaces in front aren't part of the text.

```kraken body
let page = """
    <p>
      Hello "you"
    </p>
    """
print(page)
//> <p>
//>   Hello "you"
//> </p>
```

- **Where it starts and ends:** the text starts on the line after the first `"""`. The closing `"""` stands on a line of its own.
- **Indentation:** the spaces and tabs before the closing `"""` are taken off every line. What a line has more than that stays, such as the two spaces before `Hello`. A line with less is an error, except an empty one.
- **Type:** it is a `&str`, and becomes a `str` by itself [where one is needed](#where-a-str-is-needed), like `"hi"`.
- **The end:** the last line break isn't part of the text. For one at the end, leave an empty line before the closing `"""`.
- **Signs:** `"` needs no `\`. The other [escapes](ref-bool-and-char.md#escapes) work as in short text, and `\"""` writes three quotes.

`f"""` does the same with [values in it](ref-formatted-text.md), and gives a `str`:

```kraken body
let name = "Ada"
let count = 3
let mail = f"""
    Hello {name},

    you have {count} new messages.
    """
print(mail)
//> Hello Ada,
//>
//> you have 3 new messages.
```

A line that starts further left than the closing `"""` is an error:

```kraken error
fn main() {
    let list = """
        one
      two
        """
    print(list)
}
```

```text
error: this line is indented less than the closing `"""`
```

## Parts of a text

`text[a..b]` is a `&str` with the bytes from `a` up to `b`, without `b`. It copies nothing. `text[a..]`, `text[..b]` and `text[..]` leave out an end.

A position outside the text, or in the middle of a character, is a [panic](ref-panics.md). For a position that could be wrong, use [`slice`](#slice).

```kraken body
let line = "name=Ada"
let at = line.find("=") else 0
print(line[..at], line[at + 1..])
//> name Ada
```

## Read

### len

```api
fn len(&self) -> usize
```

How many bytes the text has.

### is_empty

```api
fn is_empty(&self) -> bool
```

Whether it has no bytes.

### byte

```api
fn byte(&self, index: int) -> u8?
```

The byte at a position, or `none` after the end.

### bytes

```api
fn bytes(&self) -> &[u8]
```

All bytes, without copying them.

### slice

```api
fn slice(&self, start: int, end: int) -> &str?
```

The same as `text[start..end]`, but `none` instead of a panic if a position is wrong.

```kraken body
let text = "hé"
print(text.len(), text.byte(0), text.slice(0, 1), text.slice(0, 2), text.slice(0, 9))
//> 3 104 "h" none none
```

## Search

### contains

```api
fn contains(&self, text: &str) -> bool
```

Whether `text` is somewhere in it.

### starts_with

```api
fn starts_with(&self, text: &str) -> bool
```

Whether it begins with `text`.

### ends_with

```api
fn ends_with(&self, text: &str) -> bool
```

Whether it ends with `text`.

### find

```api
fn find(&self, text: &str) -> usize?
```

The position where `text` first starts, or `none`. It is always safe to cut there. An empty `text` is found at 0.

```kraken body
let file = "photo.png"
print(file.contains("oto"), file.starts_with("p"), file.ends_with(".png"), file.find("."))
//> true true true 5
```

For patterns, use [`std/regex`](std-regex.md).

## Cut

These copy no text. The parts point into the original, which stays [borrowed](ref-borrowing.md) while they are in use.

### trim

```api
fn trim(&self) -> &str
```

The text without white space at both ends.

### strip_prefix

```api
fn strip_prefix(&self, text: &str) -> &str?
```

The rest after `text`, or `none` if it doesn't begin with `text`. It takes `text` away once, and not again if the rest begins with it too.

```kraken body
let line = "name: Ada"
if let name = line.strip_prefix("name: ") { print(name) }
print(line.strip_prefix("age: "))
//> Ada
//> none
```

### strip_suffix

```api
fn strip_suffix(&self, text: &str) -> &str?
```

The part before `text`, or `none` if it doesn't end with `text`.

```kraken body
let file = "photo.png"
let name = file.strip_suffix(".png") else file
print(name)
//> photo
```

### split

```api
fn split(&self, separator: &str) -> [&str]
```

The parts between each `separator`. With an empty separator, the whole text is one part.

### lines

```api
fn lines(&self) -> [&str]
```

The lines, without their line ends. Both `\n` and `\r\n` end a line.

```kraken body
print("  hi  ".trim(), "a,b,,c".split(","), "one\ntwo\n".lines())
//> hi ["a", "b", "", "c"] ["one", "two"]
```

`split` and `lines` only make a list if you keep it. A loop, `s.split(",").len()` and `s.split(",")[1]` go from part to part and need no memory. `s.split("")` gives the whole text as one part.

[`join`](ref-lists.md#join) on a list puts parts together again.

## Make new text

### replace

```api
fn replace(&self, from: &str, to: &str) -> str
```

New text with every `from` replaced by `to`. An empty `from` changes nothing.

### to_lower

```api
fn to_lower(&self) -> str
```

New text with `a` to `z` for `A` to `Z`. Other characters stay the same.

### to_upper

```api
fn to_upper(&self) -> str
```

New text with `A` to `Z` for `a` to `z`. Other characters stay the same.

### copy

```api
fn copy(&self) -> str
```

A `str` with the same text. `str(text)` does the same for a `&str`.

```kraken body
print("a-b-c".replace("-", "+"), "Ada".to_upper(), "Ada".to_lower())
//> a+b+c ADA ada
```

## Change

These need a `str` in a `let mut` variable, or a `&mut str`.

### push

```api
fn push(&mut self, c: char)
```

Adds one character at the end.

### push_str

```api
fn push_str(&mut self, text: &str)
```

Adds text at the end. A text can't be added to itself, because it can move while it grows: write `s.push_str(&s.copy())`.

### reserve

```api
fn reserve(&mut self, more: usize)
```

Gets memory for `more` bytes at once. This is only for speed, when you know how much will be added.

```kraken body
let mut out = str("")
for word in ["one", "two"] {
    if !out.is_empty() { out.push(' ') }
    out.push_str(word)
}
print(out)
//> one two
```

## Numbers and bytes

### parse_int

```api
fn parse_int(&self) -> int?
```

The whole number in the text, or `none`. All of the text has to be the number, so no spaces and no `_`.

### parse_float

```api
fn parse_float(&self) -> float?
```

The number in the text, or `none`. It also gives `none` for `inf`, for `nan` and for a number that is too large, such as `1e400`.

```kraken body
let port = "8080".parse_int() else 80
print(port, "80 ".parse_int(), "2.5".parse_float())
//> 8080 none 2.5
```

### str.from_utf8

```api
fn str.from_utf8(bytes: &[u8]) -> str?
fn str.from_utf8(bytes: [u8]) -> str fails [u8]
```

Text from bytes, if they are valid UTF-8. To only look at the bytes as text, without a copy, use [`data.text()`](ref-bytes.md#text-1). Here, you get a `str` of its own, and there are two forms:

- **With a `&`,** it copies the bytes. If they aren't valid UTF-8, you get `none`.
- **With a list that you own,** it takes the list over, so you can't use the list after that. If the bytes aren't valid UTF-8, the error is the list, so nothing is lost.

```kraken body
let bytes: [u8] = [72, 105]
print(str.from_utf8(&bytes))
let text = str.from_utf8(bytes) else "?"
print(text)

let wrong: [u8] = [72, 255]
let other = str.from_utf8(wrong) else back {
    print("not a text:", back)
    return
}
print(other)
//> "Hi"
//> Hi
//> not a text: [72, 255]
```

Take the form with your own list if you don't need the bytes any more, for example after reading a file or a message. For a long text, that saves a copy and the memory for it.

An array such as `[u8; 4]` needs the `&`, and a part of a list such as `bytes[..4]` is borrowed already. So both are always copied.

## Mistakes

A part can't outlive the text it points into:

```kraken error
fn first(line: str) -> &str {
    return line[0..1]
}

fn main() {
    print(first(str("abc")))
}
```

```text
error: cannot return a borrow of local variable `line`
  = help: return an owned value with `.copy()`
```

Take a `&str` instead of a `str`, or return a `str`.
