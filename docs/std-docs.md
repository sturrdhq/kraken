# std/docs

Makes the pages of a manual from Markdown files and a `SUMMARY.md`, and pages about a library. The pages you are reading are made with it.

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

## Pages about a library

`kraken docs --json` describes a library: its version, its README, and everything that it offers. [`package_pages`](#package_pages) makes web pages from that, which work without a server. All texts of the author are escaped.

```kraken
import package_pages from "std/docs"

fn main() {
    let json = """
        {"name": "colors", "version": "1.0.0", "readme": "# colors\\n\\nNames for colors.",
         "modules": [{"import": "colors", "items": [
           {"kind": "fn", "name": "red", "code": "fn red() -> str", "text": "The name of red."}
         ]}]}
        """
    let pages = package_pages(json) else err {
        print(err)
        return
    }
    print(pages.len(), pages.contains("index.html"), pages.contains("colors.html"))
}
//> 2 true true
```

For pages in a design of your own, use [`Package`](#package) and a [template](std-template.md).

## Reference

Everything in `std/docs`:

| Name | What it is |
| :--- | :--- |
| [`harmless`](#harmless) | A text of a stranger that is safe to print. |
| [`package_pages`](#package_pages) | Makes all pages about a library from the JSON of `kraken docs --json`. |
| [`Docs`](#docs) | The pages of a manual, in the order and the groups of a `SUMMARY.md` |
| [`DocsPage`](#docspage) | One page of the manual. |
| [`Package`](#package) | A library as `kraken docs --json` describes it, and the pages about it. |
| [`PackageLinks`](#packagelinks) | Where the links on the pages of a library lead. |
| [`PackagePage`](#packagepage) | A page about a library in parts, for a template. |
| [`PagePlace`](#pageplace) | A heading on a page about a library. |

## Functions

### harmless

```api
fn harmless(text: &str) -> str
```

A text of a stranger that is safe to print. Signs that do something in a terminal, such as start a colour or move the
cursor, are left out. Those that turn the text behind them around, so that code looks like other code, are written as
`[U+202E]` and the like. Lines stay lines.

### package_pages

```api
fn package_pages(json: &str) -> [str: str] fails str
```

Makes all pages about a library from the JSON of `kraken docs --json`. It gives the name of each file and its HTML. The
one to open first is `index.html`. They belong in one folder and need nothing else, so they also work from the disk.

It fails if the text isn't from `kraken docs --json`.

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

## Package

```api
struct Package
```

A library as `kraken docs --json` describes it, and the pages about it. `package_pages` makes all of them at once.

All of it comes from the author of the library, so none of it is trusted: every text is escaped, a picture becomes a
link, and a link leads to the web or into the repository of the library.

| Field | Meaning |
| :--- | :--- |
| `name: str` | Such as `colors`. |
| `version: str` | Such as `1.2.0`. |
| `description: str` | One sentence from its `kraken.toml`, or nothing. |
| `listed: bool` | False if the author doesn't want it in lists. |
| `readme: str` | Its README, as Markdown. |
| `address: str?` | Such as `github.com/ada/colors`, or none for a folder on this computer. The links to the source lead there, so a website has to make sure that it is the address that it has asked for. |

### Package.read

```api
fn read(text: &str) -> Package fails str
```

Reads the JSON. It fails if that isn't from `kraken docs --json`: names have only the signs that they can have in
Kraken.

### Package.summary

```api
fn summary(&self) -> str
```

The description, or what stands first in the README if there is none. It is one line, without signs that do
something in a terminal, because `kraken search` prints it there.

### Package.names

```api
fn names(&self) -> str
```

The names of everything that it offers, with spaces between them, for a search.

### Package.overview

```api
fn overview(&self, links: &PackageLinks, notes: &str, more: &str) -> PackagePage
```

The first page: what the library is, how to add it, what it can reach, and its README. `notes` comes below the
description and `more` at the end. Both are HTML, and get in as they are.

### Package.module

```api
fn module(&self, name: &str, links: &PackageLinks) -> PackagePage?
```

The page of one module, with everything in it. `name` is that of the module, such as `colors/names`, or of one of
its files, such as `src/names/names.kr`.

### Package.sidebar

```api
fn sidebar(&self, links: &PackageLinks, here: &str) -> str
```

The links to its pages, as HTML. `here` is the name of the module that is open, or nothing for the first page.

With more than 100 modules, it has only those around the open one, and a link to the list of all. Each page has
these links, so all pages together would become very large otherwise.

## PackageLinks

```api
struct PackageLinks
```

Where the links on the pages of a library lead.

| Field | Meaning |
| :--- | :--- |
| `docs: str` | The folder with the docs of Kraken, such as `../docs/`. |
| `packages: str` | The folder with the pages of all libraries, such as `../packages/`. If it is empty, other libraries get no links. |
| `first: str` | The first page of this library. |
| `own: str` | The folder with its modules. The page of `colors/names` has this name there too. If it is empty, all pages are in one folder, with names such as `colors-names.html`. |

## PackagePage

```api
struct PackagePage
```

A page about a library in parts, for a template. All but the title is HTML.

| Field | Meaning |
| :--- | :--- |
| `title: str` | For the `<title>` tag. |
| `intro: str` | The title and what stands before the first heading. |
| `content: str` | The rest of the page. |
| `places: [PagePlace]` | The larger headings on it. |
| `module: str` | The name of the module, or nothing for the first page. |

## PagePlace

```api
struct PagePlace
```

A heading on a page about a library.

| Field | Meaning |
| :--- | :--- |
| `id: str` | What comes after the `#` in a link to it. |
| `title: str` | Its text, as HTML. |
