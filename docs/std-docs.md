# std/docs

Makes the pages of a manual from Markdown files and a `SUMMARY.md`. The pages you are reading are made with it.

## Example

```kraken
import Docs from "std/docs"
import Values from "std/template"

fn main() {
    let summary = "## Start\n\n- [Getting Started](start.md)\n- [A Tour](tour.md)\n"
    let docs = Docs.read(summary) else err {
        print(err)
        return
    }

    let tour = docs.find("tour.html") else { return }
    print("pages:", docs.list().len(), tour.file, docs.find("../secret.html").is_none())

    let md = "# A Tour\n\nSee [Getting Started](start.md#install).\n\n## Basics\n\nHello.\n"
    let mut tmpl = str("<title>{{title}} - {{site}}</title>\nsection={{section}}\n")
    tmpl.push_str("prev={{previous}}\nnext={{next}}\n")
    tmpl.push_str("intro={{intro}}content={{content}}toc={{toc}}sidebar={{sidebar}}")
    let mut values = Values.new()
    values.text("site", "Kraken")

    let out = docs.render(tour, md, &tmpl, &values) else err {
        print(err)
        return
    }
    let lines = out.lines()
    print(lines[0])
    print(lines[1])
    print(lines[2])
    print(out.contains("href=\"start.html#install\""), out.contains("aria-current=\"page\""))
}
//> pages: 2 tour.md true
//> <title>A Tour - Kraken</title>
//> section=Start
//> prev=<a href="start.html" rel="prev"><span>Previous</span>Getting Started</a>
//> true true
```

The places that a template can have are listed at [`Docs.render`](#docsrender).

## Reference

Everything in `std/docs`:

| Name | What it is |
| :--- | :--- |
| [`Docs`](#docs) | The pages of a manual, in the order and the groups of a `SUMMARY.md` |
| [`DocsPage`](#docspage) | One page of the manual. |

## Docs

```api
struct Docs
```

The pages of a manual, in the order and the groups of a `SUMMARY.md`:

```api
## Start

- [Getting Started](getting-started.md) — what comes after the link isn't used
```

### Docs.read

```api
fn read(summary: &str) -> Docs fails str
```

Reads a `SUMMARY.md`. Each group is a heading with `##`, and each page is a point in a list that
starts with a link.

It fails if a page is there twice, or if a link doesn't go to a `.md` file in the same folder. The
names can have small and capital letters from `a` to `z`, digits, `-` and `_`.

### Docs.list

```api
fn list(&self) -> &[DocsPage]
```

All pages, in the order of the summary.

### Docs.find

```api
fn find(&self, address: &str) -> &DocsPage?
```

Returns the page with this address, such as `tour.html`. Only pages in the summary are found, so
its `file` is safe to open, also if the address comes from a visitor.

### Docs.render

```api
fn render(&self, page: &DocsPage, text: &str, template: &str, values: &Values) -> str fails str
```

Makes the whole page. `text` is what is in its file, and these places of the template get a value:

- `title`: the title of the page, for the `<title>` tag
- `section`: the title of its group
- `sidebar`: a heading and a list of links for each group
- `intro`: the page up to its first heading with `##`
- `content`: the rest of the page
- `toc`: a list item with a link for each heading with `##`
- `previous` and `next`: links to the pages around this one, or nothing

`values` has the values for all other places. Links to `.md` files in the summary become links to
the pages. It fails if the template has other places than these, see `fill`.

## DocsPage

```api
struct DocsPage
```

One page of the manual.

| Field | Meaning |
| :--- | :--- |
| `file: str` | The name of its file, such as `tour.md`. |
| `address: str` | The address of the page, such as `tour.html`. |
| `title: str` | The title in the summary, as HTML. |
| `group: str` | The title of its group, as HTML. It is empty for pages before the first group. |
