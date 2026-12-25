# Kraken Website Server

Pure-Kraken HTTP/1.1 server for the Kraken website, pre-rendered docs, SQLite FTS5 search, and live Playground (`Run`, `Format`, and expiring `Share` links).

## Features

- **Landing page, Playground, and Docs**: Pre-renders `site/index.html`, `site/playground.html`, and every chapter in `docs/SUMMARY.md` at startup with `ETag` / `If-None-Match` `304` caching and strict security headers (`CSP`, `nosniff`, `DENY`, `same-origin`).
- **SQLite 3.55 + FTS5 Search**: Indexes every docs chapter section-by-section into an SQLite FTS5 virtual table at startup and serves ranked results at `GET /search?q=...`.
- **Expiring Playground Shares**: Stores temporary snippets (`POST /api/share`, `GET /api/share/:id`) in SQLite with 128-bit base64url IDs, 60 s–24 h TTL (default 3 hours), and automatic expiry cleanup.
- **Playground Run & Format**: Executes `POST /api/run` and `POST /api/fmt` via `std/exec` + `std/fs` with strict body limits (64 KiB / 5,000 lines), timeouts, temp-directory cleanup, and optional Linux `sandbox` isolation (`KRAKEN_SANDBOX`).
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
| `KRAKEN_SANDBOX` | `--sandbox` | *(empty)* | Optional path to compiled `docker/sandbox/sandbox` binary |
| `KRAKEN_GITHUB` | `--github` | `https://github.com/kraken-lang/kraken` | URL substituted for `{{github}}` |

## Deploying on Pier

Pier sets `PORT` automatically and checks `GET /health`. In a Pier container, bind to all interfaces and enable the Linux sandbox binary from `docker/sandbox/`:

```sh
KRAKEN_HOST=0.0.0.0 \
KRAKEN_DB_PATH=/data/kraken-site.db \
KRAKEN_BIN=/usr/local/bin/kraken \
KRAKEN_SANDBOX=/usr/local/bin/sandbox \
./kraken-site
```

## Test, Format, and Lint

```sh
kraken test server/
kraken fmt --check server/
kraken lint server/
```
