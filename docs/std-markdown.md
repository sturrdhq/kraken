# std/markdown

Turns Markdown into HTML, and makes text safe for HTML.

## Example

```kraken
import { escape_html, render } from "std/markdown"

fn main() {
    let md = "# Getting Started\n\nA *fast* language. <b>not raw html</b> and [nope](javascript:alert(1)).\n\n## Install & Run\n"
    let page = render(md)

    print(page.html.trim())
    for h in &page.headings {
        print(f"h{h.level}: {h.slug} -> {escape_html(&h.text)}")
    }
}
//> <h1 id="getting-started">Getting Started</h1>
//> <p>A <em>fast</em> language. &lt;b&gt;not raw html&lt;/b&gt; and [nope](javascript:alert(1)).</p>
//> <h2 id="install--run">Install &amp; Run</h2>
//> h1: getting-started -> Getting Started
//> h2: install--run -> Install &amp; Run
```

HTML in the Markdown isn't let through, so the result is safe for a page, also if a visitor wrote the text.

## Reference

Everything in `std/markdown`:

| Name | What it is |
| :--- | :--- |
| [`render`](#render) | Makes HTML from Markdown, as CommonMark describes it: headings, paragraphs, bold and italic text, code, links, images, lists, quotes and lines. |
| [`escape_html`](#escape_html) | Writes text so that HTML shows it as it is. |
| [`Page`](#page) | A page made from Markdown. |
| [`Heading`](#heading) | A heading on the page. |

## Functions

### render

```api
fn render(text: &str) -> Page
```

Makes HTML from Markdown, as CommonMark describes it: headings, paragraphs, bold and italic text, code,
links, images, lists, quotes and lines. It also knows the tables of GitHub.

The HTML is safe to put in a page, also if the text comes from someone else. HTML in the text is shown
as text and has no effect, and links that could run a script stay text.

A link can have its address after it, as in `[text](/address)`. It can also have a name, as in
`[text][name]` or just `[name]`, with the address in a line such as `[name]: /address` anywhere on the
page.

### escape_html

```api
fn escape_html(text: &str) -> str
```

Writes text so that HTML shows it as it is. It is safe between tags and in quotes.

## Page

```api
struct Page
```

A page made from Markdown.

| Field | Meaning |
| :--- | :--- |
| `html: str` | The page as HTML, safe to send to a browser. |
| `headings: [Heading]` | In the order they have on the page. A table of contents links to `#` and the slug of each. |

## Heading

```api
struct Heading
```

A heading on the page.

| Field | Meaning |
| :--- | :--- |
| `level: int` | 1 for the largest, up to 6. |
| `text: str` | The text without any tags. Use `escape_html` to put it in a page. |
| `slug: str` | The name for links to this heading, such as `getting-started`. No two on a page are the same. |
