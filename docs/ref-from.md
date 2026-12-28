# From

`from` in a signature says which parameter a returned or stored pointer points into.

## Why it is needed

A pointer that a function returns points into something. That value has to stay alive and unchanged for as long as the pointer is in use. The compiler looks only at the signature to find out which value it is.

```kraken
fn pick(names: &[str], wanted: &str) -> &str from names {
    for name in names {
        if name == wanted { return name }
    }
    return "none"
}

fn main() {
    let names: [str] = ["Ada", "Alan"]
    let mut wanted = str("Alan")
    let found = pick(&names, &wanted)
    wanted = "someone else"      // fine, because `found` points into `names`
    print(found, wanted)
}
//> Alan someone else
```

## Without a from

| Function | The result can point into |
| :--- | :--- |
| Without `self` | Every parameter that could hold such a pointer |
| A method | `self` |

A `&str` can also point into bytes, because of [`data.text()`](ref-bytes.md#text-1). So a parameter with bytes, such as a `&[u8]`, counts for it too.

That is always safe, but it can be too careful. Without the `from` above, `wanted` couldn't change while `found` is in use. With one parameter, a `from` is never needed.

## Where it can stand

| Place | Example |
| :--- | :--- |
| After the result | `-> &str from text` |
| Several sources | `-> &str from a, b` |
| One field | `-> &str from self.text` |
| After the error | `-> &str from text fails &str from path` |
| On a `&mut` parameter that something is stored in | `out: &mut [&str] from text` |
| On `self` | `&mut self from text` |
| In a [function type](ref-function-types.md#borrows) | `fn(names: &[str], key: &str) -> &str from names` |

## Only one field

With `from self.text`, only that field stays borrowed. If the field is a pointer itself, the result can live longer than the struct:

```kraken
struct Parser {
    text: &str
    at: usize

    fn word(&mut self) -> &str from self.text {
        let rest = self.text[self.at..]
        let end = rest.find(" ") else rest.len()
        self.at = (self.at + end + 1).min(self.text.len())
        return rest[..end]
    }
}

fn main() {
    let mut parser = Parser(text: "let x", at: 0)
    let first = parser.word()
    let second = parser.word()        // fine, `first` doesn't borrow `parser`
    print(first, second)
}
//> let x
```

## Store a pointer

A function that puts a pointer into a `&mut` parameter has to say so on that parameter:

```kraken error
struct Words {
    all: [&str]

    fn add(&mut self, word: &str) { self.all.push(word) }
}

fn main() {
    let mut words = Words(all: [])
    words.add("hello")
}
```

```text
error: `add` stores a borrow from `word` in `self`
  = help: update the parameter to `&mut self from word`
```

```kraken
struct Words {
    all: [&str]

    fn add(&mut self from word, word: &str) { self.all.push(word) }
}

fn main() {
    let mut words = Words(all: [])
    words.add("hello")
    print(words.all)
}
//> ["hello"]
```

If the function stores a copy, as in `self.all.push(word)` into a `[str]`, no `from` is needed.

## The compiler checks it

A `from` that leaves something out is an error, and the message has the full list to write.

```kraken error
fn longer(a: &str, b: &str) -> &str from a {
    return a.len() > b.len() ? a : b
}

fn main() { print(longer("one", "three")) }
```

```text
error: `longer` can return a borrow from `b`
  = help: update the signature to `-> &str from a, b`
```

## Values that move out

A function with a `&mut` can also move a value out of what is behind it, such as `fn next(&mut self) -> Pair?` that takes a `Pair` out of a list. Such a value doesn't point into the list, so nothing stays borrowed, and no `from` is needed.

## In generic code

A `T` could be a pointer. So a function that stores or returns a `T` needs the same `from` as one with a `&str`: `fn push(&mut self from item, item: T)`. For types without pointers it has no effect.

For a longer explanation with more examples, see [Where Borrows Come From](from-clauses.md) in the guide.
