# The Kraken website

Plain HTML, CSS and a little JavaScript. There is no build step and nothing loads from another server.
The designs are on Glassine board `m20utsgz91fa`.

| File | What it is |
| :--- | :--- |
| `index.html` | The landing page |
| `playground.html` | The playground page. It needs a server for Run, Format and temporary links |
| `templates/docs.html` | The template for every docs page |
| `docs/ownership-and-borrowing.html` | That template filled in with `docs/ownership-and-borrowing.md`, as an example of what the server sends. The other docs pages are not in this folder |
| `examples/*.kr` | The programs in the playground's Examples menu |
| `css/site.css` | Fonts, colours, top bar, buttons, code and footer. Every page uses it |
| `css/landing.css`, `css/docs.css`, `css/playground.css` | The rest, one file for each kind of page |
| `js/theme.js` | Light and dark, on every page. The dark colours are in `css/site.css`. A page follows the computer's setting until somebody uses the button in the top bar |
| `js/site.js` | The menu button and the tabs |
| `js/code.js` | Colours for Kraken code and compiler errors |
| `js/editor.js` | Changing Kraken code in a text area, and running it on the server. The docs and the playground use it |
| `js/docs.js` | The docs pages: links from code to the reference, the examples with Edit, Copy and Run, and the lists at both sides |
| `js/docs-search.js` | The search on the docs pages |
| `js/docs-index.json` | What those two know: every heading, keyword, type and library function, with its place. `scripts/build-docs.py` makes it |
| `js/playground.js` | The playground |
| `fonts/` | M PLUS 2, M PLUS 1 Code and Titan One, all under the licence in `fonts/OFL.txt` |

To look at it: `python3 -m http.server --directory site`, then open <http://localhost:8000>.

## What the server fills in

Every page has `{{github}}`, the address of the repository.

`templates/docs.html` also has these. The values are HTML, except `title`.

| Name | Value |
| :--- | :--- |
| `title` | The page title as plain text |
| `section` | The group the page is in, such as `Learn the language`. Shown on phones, in the button for the list of pages |
| `sidebar` | For each group in `docs/SUMMARY.md`: `<h2>Group</h2><ul><li><a href="tour.html">...</a></li></ul>`. The link to the current page also gets `aria-current="page"` |
| `intro` | The page from `<h1>` up to the first `<h2>` |
| `content` | The rest of the page, from the first `<h2>` |
| `toc` | One `<li><a href="#id">Heading</a></li>` for each `<h2>`. The first `<li>` gets `class="on"` |
| `previous`, `next` | `<a href="tour.html" rel="prev"><span>Previous</span>Title</a>` and the same with `rel="next"` and `Next`. Empty on the first and last page |

Links between docs pages end in `.html`, so `/docs/:slug` should accept the slug with that ending.

## What the Markdown renderer should produce

Ordinary HTML without classes: `h1` to `h4`, `p`, `ul`, `ol`, `table` with `thead` and `tbody`, `blockquote`, `code` and `pre`.

- Headings need an `id`: the text in lower case, without punctuation, with `-` for spaces.
- A code block is `<pre><code class="language-kraken">`. Only the first word after the three backticks goes into the class.
- `<`, `>` and `&` in code must be escaped.

The CSS and `js/docs.js` do the rest:

- Kraken programs get colours, line numbers, and the buttons Edit, Copy and Run. Lines that start with `//>` become the output panel under the program.
- A click in a program changes it right there, and Run shows the result under it. Command or Ctrl and a click follows a link to the reference instead. Reset brings back what the page says.
- A program without `fn main` runs inside one that the page adds. Errors still get the line numbers of the page.
- Programs with several files, C functions, files, other programs or the network can't run on the server, so they only have Copy.
- A `text` block that starts with `error` right after a program joins that program, and the line it points at is marked.
- Words in a program link to their place in the reference. Under the program is a row with the most important ones.
- A block with the word `api` is the signature of a function or type.

## The four parts of the docs

The tabs at the top are Guide, Reference, Library and Tools. The start of a file name says where a page belongs: `ref-`, `std-` and `tool-`, and everything else is the Guide. `css/docs.css` uses this to show only the pages of one part in the list at the left. The groups and their order are in `docs/SUMMARY.md`.

After a change in `docs/` or in the public functions of `stdlib/`, run:

```sh
python3 scripts/build-docs.py     # the reference of each module, All Methods, A to Z, and the search
python3 scripts/check-docs.py     # compiles every program and follows every link
```

Then start the server again, because it reads the pages only once.

| File | What it is |
| :--- | :--- |
| `scripts/std_source.py`, `scripts/std_notes.py` | Read the public functions of the library, and add what their comments don't say |
| `scripts/docs-terms.txt` | Where each keyword, symbol and built-in type is explained, and other words that people search for |

Without JavaScript the pages can still be read, but without colours and line numbers. On phones the menus then stay closed.

### The coral arm beside a program

This is optional. `data-arms` on the `<pre>` draws who owns a value, and for how long:

```html
<pre data-arms="own 14-16, own 19-23 20 21 22, lent 3-5">
```

- `own 14-16`: a value is created on line 14 and freed or moved away on line 16.
- `own 19-23 20 21 22`: the same for lines 19 to 23, and the value is lent out on lines 20, 21 and 22.
- `lent 3-5`: a borrow that starts on line 3 and is used for the last time on line 5.

## What the pages ask the server for

The server side is in `stdlib/website`. Change both sides together.

Run and Format both send `{ "file": "moved.kr", "code": "..." }`. The file name is the one that error messages should show.

| Address | Answer |
| :--- | :--- |
| `POST /api/run` | `{ "result": "ok", "output": "...", "error": "", "cut": false }`. `result` is `ok`, `compile_error`, `runtime_error` or `timeout`. `cut` is `true` when the output was too long |
| `POST /api/fmt` | `{ "code": "..." }`, or `{ "error": "..." }` when the code has a syntax error |
| `POST /api/share` | Keeps a program for a while. See below |
| `GET /api/share/<id>` | The program that was kept. See below |
| `GET /search?q=...` | A page with search results |

`stdlib/website/pages.kr` makes the search page and the error pages, such as the one for 404. They use the same `css/docs.css`, in the part at its end. That part depends on the HTML there, so change both together.

The playground page uses addresses without a slash in front (`api/run`, `css/site.css`), and the docs pages use `../api/run`, so the site also works in a subfolder. Serve the page as `/playground` or `/playground.html`. With a slash at the end, `/playground/`, the browser would look for `/playground/api/run`, so redirect that to `/playground`.

When Run or Format fails, status 429 or 503 shows "The server is busy right now." Status 413 says that the program is too large, and any other failure shows "Can't reach the server."

### Share links

There are two kinds of links. Both put everything after the `#`, so the page can be a plain file.

| Link | Where the program is | How long it works |
| :--- | :--- | :--- |
| `playground#share=<id>` | On the server | 1, 3 or 24 hours. The visitor chooses, and 3 hours is chosen at first |
| `playground#code=<program>` | In the link itself, compressed. The server never sees it | It does not expire |

Share makes the first kind. If that fails, the page says why and offers the second kind with its own button. It never copies a link that does not expire unless the visitor asks for it. Without a server, for example with `python3 -m http.server`, only the second kind works.

`POST /api/share` gets:

```json
{ "file": "moved.kr", "code": "...", "ttl": 10800 }
```

`ttl` is how many seconds to keep the program, from 1 to 86400 (24 hours). Without it, the server keeps the program for 10800 seconds (3 hours). The request needs `Content-Type: application/json`.

| Status | Answer |
| :--- | :--- |
| 201 | `{ "id": "...", "expires": 1798210800 }`. `id` has up to 64 letters, digits, `-` and `_`. `expires` is in seconds since the start of 1970 |
| 400, 415 | `{ "error": "..." }`. Something in the request is wrong |
| 413 | The program is over 64 KB or 5,000 lines |
| 429, 503 | Too many requests, or the server is busy |

`GET /api/share/<id>` answers with `{ "file": "moved.kr", "code": "...", "expires": 1798210800 }`. It answers with 404 if the program has expired or never existed. The two look the same.

Programs are never stored permanently. The server has to delete them once they expire, or soon after. Everybody who has a link can read the program, so the `id` has to be long and random.

Programs over 64 KB or 5,000 lines cannot be shared with either kind, and the page does not open `#code=` links that hold more than that.
