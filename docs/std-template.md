# std/template

Puts values into a page of HTML, in a way that text from visitors can't change the page.

## Example

```kraken
import render from "std/markdown"
import { Values, fill } from "std/template"

fn main() {
    let mut values = Values.new()
    values.text("title", "Ada & <Grace>")
    values.html("body", render("A *trusted* note.").html.trim())

    let html = fill("<h1 title=\"{{title}}\">{{title}}</h1>\n{{body}}", &values) else err {
        print(err)
        return
    }
    print(html)

    // Missing placeholders and unused values both fail instead of silently producing broken HTML
    for bad in ["<h1>{{typo}}</h1>{{body}}", "<h1>{{title}}</h1>"] {
        let _ = fill(bad, &values) else err {
            print("refused:", err)
            continue
        }
    }
}
//> <h1 title="Ada &amp; &lt;Grace&gt;">Ada &amp; &lt;Grace&gt;</h1>
//> <p>A <em>trusted</em> note.</p>
//> refused: line 1: `{{typo}}` has no value
//> refused: the template has no `{{body}}`
```

- A place is a name between two braces on each side, without spaces: `{{title}}`.
- [`text`](#valuestext) is for everything that is text. `<` and the like are made safe.
- [`html`](#valueshtml) is only for HTML that your program made itself.
- A place without a value is an error, so none is forgotten.

## Reference

Everything in `std/template`:

| Name | What it is |
| :--- | :--- |
| [`fill`](#fill) | Puts the values into the places of a template. |
| [`Values`](#values) | What goes into the places of a template, see `fill`. |

## Functions

### fill

```api
fn fill(template: &str, values: &Values) -> str fails str
```

Puts the values into the places of a template. A place is a name such as `{{title}}`, without spaces.
The same place can be there more than once.

It fails if a place has no value or a value has no place, so a wrong name can't go unnoticed. A `{{`
in a value stays as it is.

## Values

```api
struct Values
```

What goes into the places of a template, see `fill`.

### Values.new

```api
fn new() -> Values
```

Makes an empty set of values.

### Values.text

```api
fn text(&mut self, name: &str, value: &str)
```

Sets a value that is plain text. `<`, `&` and quotes have no effect in the page, so this is the
right one for everything that comes from somebody else.

It is safe between tags and in an attribute with quotes, but not in a `<script>`. For an address,
check first that it starts with `https://` or `/`: `javascript:` would run a script.

### Values.html

```api
fn html(&mut self, name: &str, value: &str)
```

Sets a value that is HTML, such as a page from `markdown.render`. It goes into the page as it is, so
never use it for a text from somebody else.
