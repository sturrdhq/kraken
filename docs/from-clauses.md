# Where Borrows Come From

A function can return a borrow, for example a part of a text. Then the compiler has to know where it points, because that value must stay as long as the borrow is used. Often it finds out alone. If not, you write `from`.

## Without from

With one parameter, it is clear. The result can only point into `text`:

```kraken
fn first_word(text: &str) -> &str {
    return text.split(" ")[0]
}

fn main() {
    let line = str("hello world")
    print(first_word(&line))
}
//> hello
```

In a method, the result points into `self` if you write nothing else.

## Say it with from

With two parameters, the result could point into either of them. `from names` says that it is only `names`:

```kraken
fn find(names: &[str], start: &str) -> &str? from names {
    for name in names {
        if name.starts_with(start) { return name }
    }
    return none
}

fn main() {
    let names = [str("Ada"), str("Grace")]
    let mut start = str("Gr")
    let found = find(&names, &start) else { return }
    start.push_str("...")        // allowed: `found` has nothing to do with `start`
    print(found, start)
}
//> Grace Gr...
```

Without the `from`, this program wouldn't compile. `start` would have to stay as it is while `found` is used.

If you know lifetimes from Rust: this is what `'a` is for there. Here, you name the parameter instead.

## The compiler checks it

The `from` has to be true. If the function returns something else, you see it at once:

```kraken error
fn find(names: &[str], other: &str) -> &str from names {
    if names.is_empty() { return other }
    return &names[0]
}

fn main() {}
```

```text
error: `find` can return a borrow from `other`
 --> main.kr:2:34
  |
1 | fn find(names: &[str], other: &str) -> &str from names {
  |                                        ---- signature does not list `other`
2 |     if names.is_empty() { return other }
  |                                  ^^^^^ borrows from `other`
  = help: update the signature to `-> &str from names, other`
```

Fixed text, such as `"unknown"`, is always allowed. It is there as long as the program runs.

## Only one field

With `from self.text`, only this field counts. The rest of the struct can change, or go away:

```kraken
struct Reader {
    text: &str
    at: usize

    fn next_char(&mut self) -> &str from self.text {
        self.at += 1
        return self.text[self.at - 1..self.at]
    }
}

fn main() {
    let mut reader = Reader(text: "abc", at: 0)
    let a = reader.next_char()
    let b = reader.next_char()
    print(a, b)
}
//> a b
```

Without `.text`, `a` would block the whole reader, and the second call wouldn't compile.

## Put a borrow into a parameter

If a function stores a borrow in something that it got, the `from` stands at that parameter:

```kraken
fn collect(out: &mut [&str] from text, text: &str) {
    for word in text.split(" ") {
        if word.len() > 3 { out.push(word) }
    }
}

fn main() {
    let text = str("the quick brown fox")
    let mut long: [&str] = []
    collect(&mut long, &text)
    print(long)
}
//> ["quick", "brown"]
```

Now `text` can't change as long as `long` is used.

If this gets difficult, return copies instead: a list of `str` instead of `&str` needs no `from` at all.

All details: [From](ref-from.md)

## Next

[Methods, Iterators and Closing](methods-iterators-and-closing.md): functions inside types.
