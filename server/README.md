# Kraken Website Server

Pure-Kraken HTTP/1.1 server for the Kraken website, pre-rendered docs, SQLite FTS5 search, and live Playground (`Run`, `Format`, and expiring `Share` links).

## Features

- **Landing page, Playground, and Docs**: Pre-renders `site/index.html`, `site/playground.html`, and every chapter in `docs/SUMMARY.md` at startup with `ETag` / `If-None-Match` `304` caching and strict security headers (`CSP`, `nosniff`, `DENY`, `same-origin`).
- **SQLite 3.55 + FTS5 Search**: Indexes every docs chapter section-by-section into an SQLite FTS5 virtual table at startup and serves ranked results at `GET /search?q=...`.
- **Expiring Playground Shares**: Stores temporary snippets (`POST /api/share`, `GET /api/share/:id`) in SQLite with 128-bit base64url IDs, 60 s–24 h TTL (default 3 hours), and automatic expiry cleanup.
- **Playground Run & Format**: Executes `POST /api/run` and `POST /api/fmt` via `std/exec` + `std/fs` with strict body limits (64 KiB / 5,000 lines) and timeouts. On the website, each program runs in a sandbox (`KRAKEN_SANDBOX`).
- **Package index**: `/packages` lists libraries from public git repositories, with a page for each version and module that is made from the code. Anybody can send in an address, without an account. `git.kr` talks to the git servers, `reader.kr` reads one package at a time on a thread of its own, and `packages.kr` keeps them in SQLite. `kraken search` and `kraken publish` use `/api/packages`.
- **Health Check & Graceful Shutdown**: Serves `GET /health` (`200 {"ok": true}`) and handles `SIGTERM`/`SIGINT` cleanly via `std/net.stop_on_signals()`.

## Build

```sh
kraken build --release server/main.kr -o kraken-site
```

## Run Locally

Run from the repository root (where `site/` and `docs/` live):

```sh
KRAKEN_BIN=./target/release/kraken ./kraken-site
```

Then open <http://127.0.0.1:8080>.

## Configuration

| Environment Variable | CLI Flag | Default | Purpose |
| :--- | :--- | :--- | :--- |
| `KRAKEN_HOST` | `--host` | `127.0.0.1` | Bind address (set `0.0.0.0` in containers) |
| `KRAKEN_PORT` or `PORT` | `--port` | `8080` | Listening TCP port (`PORT` is set automatically by Pier) |
| `KRAKEN_SITE_DIR` | `--site-dir` | `site` | Path to static site files and templates |
| `KRAKEN_DOCS_DIR` | `--docs-dir` | `docs` | Path to `SUMMARY.md` and Markdown chapters |
| `KRAKEN_DB_PATH` | `--db` | `kraken-site.db` | SQLite database file (or `:memory:`) |
| `KRAKEN_BIN` | `--kraken-bin` | `kraken` | Path to the `kraken` compiler binary |
| `KRAKEN_SANDBOX` | `--sandbox` | *(empty)* | The path of `ask-launcher` from `docker/sandbox/`, which runs programs in the sandbox. Without it, programs run without a sandbox. That is only for your own computer |
| `KRAKEN_PACKAGES_DB` or `DATABASE_PATH` | `--packages-db` | *(empty)* | The SQLite file of the package index (`DATABASE_PATH` is set by Pier after `pier db create --sqlite`). It has to last longer than the container. Without it, the website has no `/packages` |
| `KRAKEN_HOME` | `--home` | `https://kraken.thesunset.live` | The address of the website itself, for links in the answers to `kraken search` and `kraken publish` |
| `KRAKEN_DOWNLOAD_DIR` | `--download-dir` | *(empty)* | A folder with `install.sh` and the archives. The server keeps them in memory, for `/install.sh` and `/download/` |
| `KRAKEN_VISITOR_HEADER` | | *(empty)* | The header in which a proxy says who the visitor is, for the limits of each visitor. Only set it if the proxy replaces what visitors send themselves. Pier does that with `x-forwarded-for` |
| `KRAKEN_GITHUB` | `--github` | `https://github.com/lenajeremy/kraken-lang` | The address of the repository, for `{{github}}` in the pages. With `--github ""`, they have no link to it |

## What visitors can do

[SECURITY.md](SECURITY.md) says what the server lets strangers do, what stops them, and what is still open.

## Hiding a package

Only the owner of the server can do that, with a line in the table `hidden`. The key is the address in small letters:

```sql
INSERT INTO hidden (key, why) VALUES ('github.com/ada/colors', 'copies another package');
```

The package is gone from the list and the search at once, and its page answers `404`. Deleting the line brings it back.

## Deploying on Pier

```sh
scripts/deploy-site.sh --probe    # a preview that only attacks the sandbox
scripts/deploy-site.sh            # a preview of the website
scripts/deploy-site.sh --prod     # production
```

The script builds `kraken` for macOS and Linux on your computer (`scripts/build-downloads.sh`), and Pier builds the rest from `docker/site/Dockerfile`. Run the probe again after a change in `docker/sandbox/`, and before the first deployment on a new server.

- Pier sets `PORT`, and asks `GET /health` if the server is well.
- The container starts `launcher` as root, and `launcher` starts the server as a user without rights. See `docker/sandbox/README.md`.
- The playground refuses every program with the word `extern`, because C code doesn't follow the rules of Kraken.
- Share links are in a file inside the container, so a new version of the website forgets them. They are temporary anyway.

## Test, Format, and Lint

```sh
kraken test server/
kraken fmt --check server/
kraken lint server/
```
