# std/regex

Finds patterns in text. For a fixed text, [`find`](ref-text.md#find), [`contains`](ref-text.md#contains) and [`split`](ref-text.md#split) are simpler.

## Example

```kraken
import { Match, Regex } from "std/regex"

fn year(date: &Match) -> str { return str(date.group(1) else "") }

fn main() {
    let date = Regex.new("(\\d{4})-(\\d{2})") else err {
        print(err.to_text())
        return
    }
    let text = "from 2026-05 to 2027-06"

    let first = date.find(text) else { return }
    print(first.text(), first.start, first.group(2) else "")
    for found in date.matches(text) { print(found.text()) }
    print(date.replace_all(text, "?"))
    print(date.replace_with(text, year))
}
//> 2026-05 5 05
//> 2026-05
//> 2027-06
//> from ? to ?
//> from 2026 to 2027
```

[`matches`](#regexmatches) goes from match to match, and [`parts`](#regexparts) over what is between them. For a list, use [`find_all`](#regexfind_all) and [`split`](#regexsplit).

In a text, a `\` has to be written as `\\`. Make a `Regex` once and use it many times, because reading the pattern takes longer than a short search.

## Patterns from others

A search never takes longer than the length of the text allows, so no pattern can stop a server. To search for a text that somebody typed in, put it through [`escape`](#escape) first.

## Reference

Everything in `std/regex`:

| Name | What it is |
| :--- | :--- |
| [`escape`](#escape) | Returns a pattern that finds exactly this text, so characters such as `.` have no meaning in it. |
| [`ParseError`](#parseerror) | What is wrong with a pattern, and where. |
| [`Regex`](#regex) | A pattern to find something in a text, such as `\d+` for a number. |
| [`Matches`](#matches) | What `Regex.matches` returns. |
| [`Parts`](#parts) | What `Regex.parts` returns. |
| [`Match`](#match) | A place in a text where a pattern matches. |

## Functions

### escape

```api
fn escape(text: &str) -> str
```

Returns a pattern that finds exactly this text, so characters such as `.` have no meaning in it.
It can also be a part of a set, as in `[...]`.

## ParseError

```api
struct ParseError
```

What is wrong with a pattern, and where. The column is the number of the character, and starts at 1.

| Field | Meaning |
| :--- | :--- |
| `message: str` | What is wrong. |
| `column: int` | The character in the pattern. The first one is 1. |

### ParseError.to_text

```api
fn to_text(&self) -> str
```

The error as one line of text, with its place.

## Regex

```api
struct Regex
```

A pattern to find something in a text, such as `\d+` for a number.

```api
let date = try Regex.new("(?<year>\\d{4})-(\\d\\d)")
let found = date.find("on 2026-12-25") else { return }
print(found.text(), found.named("year") else "")     // 2026-12 2026
```

A search always takes time in step with the length of the text, and no pattern can make it hang. Most other
programs try one way through the pattern after the other, and a pattern such as `(a+)+$` can take them
longer than anybody can wait. This follows all ways at the same time, as Ken Thompson described it in 1968, and
keeps in a table what comes next, so most characters take only one look at the table.

### Regex.new

```api
fn new(pattern: &str) -> Regex fails ParseError
```

Reads a pattern. It can have:

- `.` for any character except `\n`, and sets such as `[a-z_]` and `[^,;]`
- `\w` for a letter, digit or `_`, in all languages. An accent that is a character of its own is one too, so
  `\w+` finds all of `Ọlá`, however it is written.
- `\d` for a digit from 0 to 9, and `\s` for a space, tab or line end. These are only for ASCII, because
  `parse_int` can't read the digits of other alphabets.
- `\W`, `\D` and `\S` for all characters that aren't in `\w`, `\d` and `\s`
- `*`, `+`, `?`, `{2}`, `{2,}` and `{2,5}`, which take as much as they can. With a `?` after them, they
  take as little as they can.
- `|` between two parts. The first one that fits wins, also if the other one is longer.
- `(...)` for a group, `(?<name>...)` for one with a name, and `(?:...)` for one that isn't kept
- `^` and `$` for the start and the end of the text, and `\b` and `\B` for the edge of a word or none
- `(?i)` at the start to treat `a` and `A` as the same, `(?m)` to have `^` and `$` for each line, and `(?s)`
  to have `.` for all characters. `(?i:...)` is only for this part. With `(?m)`, `\A` and `\z` are still for
  the whole text.
  `(?i)` is for the letters of all languages, so `(?i)zoë` finds `ZOË`. It compares one character with one
  other, so `ß` doesn't find `SS`.
- `\n`, `\t`, `\x41` and `\u{1F600}` for a character, and `\.` for a character that has a meaning

Two things that some others have are refused, because they can take very long: `\1` and `(?=...)`.

### Regex.is_match

```api
fn is_match(&self, text: &str) -> bool
```

Whether the pattern is anywhere in the text. Use `^` and `$` to check the whole text.

### Regex.find

```api
fn find(&self, text: &str) -> Match? from self, text
```

Finds the first match.

### Regex.matches

```api
fn matches(&self, text: &str) -> Matches from self, text
```

Goes over all matches, without a list of them. They don't overlap. One without any characters counts only if it
doesn't come directly after another one, so `a*` is three times in `baac`: before the `b`, the `aa`, and at the
end.

```api
for found in regex.matches(text) { print(found.start, found.text()) }
```

### Regex.find_all

```api
fn find_all(&self, text: &str) -> [Match] from self, text
```

A list with what `matches` gives.

### Regex.replace_all

```api
fn replace_all(&self, text: &str, new: &str) -> str
```

Puts a text in the place of each match. It is used as it is, and `$1` has no meaning in it.

### Regex.replace_with

```api
fn replace_with(&self, text: &str, new: fn(&Match) -> str) -> str
```

Puts what the function returns in the place of each match.

```api
fn swapped(found: &Match) -> str { return f"{found.group(2) else ""} {found.group(1) else ""}" }
let names = try Regex.new("(\\w+), (\\w+)")
print(names.replace_with("Lovelace, Ada", swapped))     // Ada Lovelace
```

### Regex.parts

```api
fn parts(&self, text: &str) -> Parts from self, text
```

Goes over the parts between the matches, without a list of them. There is always one more than there are matches.

### Regex.split

```api
fn split(&self, text: &str) -> [&str] from text
```

A list with what `parts` gives. The parts can stay when the pattern is gone.

## Matches

```api
struct Matches
```

What `Regex.matches` returns.

### Matches.next

```api
fn next(&mut self) -> Match? from self.regex, self.text
```

The next match, or `none` at the end. A `for` loop calls this.

## Parts

```api
struct Parts
```

What `Regex.parts` returns.

### Parts.next

```api
fn next(&mut self) -> &str? from self.text
```

The next part, or `none` at the end. A `for` loop calls this.

## Match

```api
struct Match
```

A place in a text where a pattern matches.

| Field | Meaning |
| :--- | :--- |
| `start: usize` | The place in bytes, so `text[found.start..found.end]` is the text of the match. |
| `end: usize` | The byte after the match. |

### Match.text

```api
fn text(&self) -> &str from self.full_text
```

The text that matched.

### Match.group

```api
fn group(&self, number: usize) -> &str? from self.full_text
```

Returns what a group matched. The groups have the numbers from 1 in the order of their `(`, and 0 is the
whole match. It is `none` if this group wasn't used, as one of the two in `(a)|(b)`, or if there is no
group with this number. For a group that matched more than once, this is the last time.

### Match.named

```api
fn named(&self, name: &str) -> &str? from self.full_text
```

Returns what the group with this name matched, or `none` as `group` does.
