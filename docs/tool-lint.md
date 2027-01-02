# Linter

`kraken lint` shows all [errors](ref-compiler-errors.md) of a program, and warns about code that is allowed but probably wrong or untidy.

## Use it

```sh
kraken lint          # the whole project
kraken lint --fix    # repair what is safe to repair
```

`--fix` only makes changes that keep the program the same, such as removing an import that isn't used. Editors show the same warnings while you type, and offer more repairs.

It also repairs programs from before Kraken 0.6.1: it adds each [missing `.copy()`](ref-compiler-errors.md#missing-copy), so the program does what it did before. Because the program can't be built without them, they come first, and the other repairs come when none is missing any more.

In the same way, it writes the [`return` in a closure](ref-compiler-errors.md#closure-return) where an older program left it out.

## Turn a warning off

Write its name in a comment on the same line, or on the line above:

```kraken
fn main() {
    let count = 1 // lint: allow(unused-variable)
}
```

For something that isn't used on purpose, a name that starts with `_` does the same.

## Rules

### unused-variable

A variable or parameter that nothing reads. Remove it, or start its name with `_`.

### unused-function

A private function or method that nothing calls. A test counts as a use.

### unused-constant

A private constant that nothing uses.

### unused-import

An import that nothing in the file uses. `--fix` removes it.

### unused-mut

A `let mut` for something that never changes. `--fix` removes the `mut`.

### unused-type-parameter

A type parameter that appears nowhere in the function or type.

### naming

A name in another [style](ref-syntax.md#names): `like_this` for variables and functions, `LikeThis` for types, `LIKE_THIS` for constants.

### unreachable-code

Code that can never run, such as after a `return`.

### constant-condition

A condition that is always true or always false. `while true` is fine.

### bool-compare

`x == true` or `x == false`. Write `x` or `!x`.

### self-compare

A comparison of something with itself.

### self-assign

`x = x`, which does nothing.

### calls-itself

A function that calls itself on every way through it, so it never returns: `fn len(&self) -> usize { return self.len() }`. It needs a case that returns without the call. Often another function was meant, such as `self.items.len()`.

### duplicate-arm

An arm of a [`when`](ref-when.md) that never runs, because an earlier one covers it.

### divide-by-zero

A division by a literal zero.

### two-lookups

`m[key] = (m.get(key).copy() else 0) + 1`, which searches the map twice. [`*m.get_or_insert(key, 0) += 1`](ref-maps.md#get_or_insert) searches once. `--fix` changes it. For a text from a variable, that is `*m.get_or_insert(word.copy(), 0) += 1`, and the copy is only made for a new key.

### needless-copy

A `.copy()` of a text for a place that takes a `str`, but for nothing: the function only reads the text, as in `greet(name.copy())`, or nothing uses `word` afterwards, as in `User(name: word.copy())`. `--fix` takes a `&str` in the function, or gives the text away: `User(name: word)`. `str(word)` isn't reported.

### old-name

A function of the library that has a new name, such as `clone_handle`, which is called [`share`](std-sync.md#share) now. Both are the same function. `--fix` changes it.

### old-json

The long form of [JSON](std-json.md#json-without-a-struct), such as `Json.Object([Member.new("ok", Json.Bool(true))])`. Write `["ok": true]`. The long form goes away in the version after 0.9. `--fix` changes it where the result is the same.

### json-of-text

A text in a variable that becomes a whole `Json`: `let data: Json = text`. That is one JSON text with these letters, and nothing reads the JSON in it. To read it, write `json.parse(text)`.

### pointer-equality

`==` or `!=` between two pointers, in a project whose `kraken.toml` names a Kraken before 0.7. There, it asked if both lead to the same place in memory. Now it compares the values. `--fix` writes [`same_place(a, b)`](ref-built-in-functions.md#same_place), which does what `==` did before.

It also shows values with pointers inside, such as `a.next == b.next` for a field `next: &Node?`, or `users.contains(&user)` for a list of the type `[&User]`. These have no `--fix`: if you need the place, compare the pointers one by one.

If the values are what you want, write `kraken = "0.7"` in [`kraken.toml`](tool-project.md), and the warnings go away.

### long-else

A block after `else` that only gives a value: `load() else _ { 0 }`. Write `load() else 0`. `--fix` does it, if there is no comment in the block.

### letter-cast

A letter with an `as u8` that isn't needed: `b == '0' as u8`. A [letter of one byte](ref-bool-and-char.md#a-letter-as-a-byte) fits a `u8` by itself. `--fix` takes the `as u8` away.

### split-character

A range such as `text[i..i + 1]` that can cut a character with several bytes in half, which is a [panic](ref-panics.md). Use [`slice`](ref-text.md#slice).

### waits-forever

A loop over a channel that never ends, because the same function still has an open sender: `for x in c.receiver`, without `c.sender.close()` before it. The help shows the line to write. `--fix` doesn't write it, because only you know whether the loop should end. The warning only comes if it is certain.

### closes-right-away

A value that [closes itself](ref-closing.md) and is held by no variable, so it closes at once. Write `let _guard = ...` to keep it.
