# The Kraken website

Plain HTML, CSS and a little JavaScript. There is no build step and nothing loads from another server.
The designs are on Glassine board `m20utsgz91fa`.

| File | What it is |
| :--- | :--- |
| `index.html` | The landing page |
| `playground.html` | The playground page. It needs a server for Run and Format |
| `templates/docs.html` | The template for every docs page |
| `docs/ownership-and-borrowing.html` | That template filled in with `docs/ownership-and-borrowing.md`, as an example of what the server should send. The other docs pages are not in this folder |
| `examples/*.kr` | The programs in the playground's Examples menu |
| `css/site.css` | Fonts, colours, top bar, buttons, code and footer. Every page uses it |
| `css/landing.css`, `css/docs.css`, `css/playground.css` | The rest, one file for each kind of page |
| `js/site.js` | The menu button and the tabs |
| `js/code.js` | Colours for Kraken code and compiler errors |
| `js/docs.js`, `js/playground.js` | What only those pages need |
| `fonts/` | M PLUS 2, M PLUS 1 Code and Titan One, all under the licence in `fonts/OFL.txt` |

To look at it: `python3 -m http.server --directory site`, then open <http://localhost:8000>.

## What the server fills in

Every page has `{{github}}`, the address of the repository.

`templates/docs.html` also has these. The values are HTML, except `title`.

| Name | Value |
| :--- | :--- |
| `title` | The page title as plain text |
| `section` | The group the page is in, such as `Core Language`. Shown on phones |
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

- Kraken programs get colours and line numbers. Lines that start with `//>` become the output panel under the program.
- A `text` block that starts with `error` right after a program joins that program, and the line it points at is marked.
- A heading that ends in "in Lean 4" and the paragraph after it become the dark card.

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

This is a proposal. Change it here and in `js/playground.js` if the server needs something else.

Run and Format both send `{ "file": "moved.kr", "code": "..." }`. The file name is the one that error messages should show.

| Address | Answer |
| :--- | :--- |
| `POST /api/run` | `{ "result": "ok", "output": "...", "error": "", "cut": false }`. `result` is `ok`, `compile_error`, `runtime_error` or `timeout`. `cut` is `true` when the output was too long |
| `POST /api/fmt` | `{ "code": "..." }`, or `{ "error": "..." }` when the code has a syntax error |
| `GET /search?q=...` | A page with search results. It has no design yet |

The playground page uses addresses without a slash in front (`api/run`, `css/site.css`), so the site also works in a subfolder. Serve the page as `/playground` or `/playground.html`. With a slash at the end, `/playground/`, the browser would look for `/playground/api/run`, so redirect that to `/playground`.

Status 429 or 503 shows "Playground's busy right now." Any other failure shows "Can't reach the playground server."

Share links keep the code in the part after `#code=`, compressed. The server never sees it. Programs over 64 KB or 5,000 lines cannot be shared, and the page ignores links that hold more than that.
