# CLI and Editor Setup

Everything in Kraken ships inside one `kraken` binary: compiler, runner, formatter, linter, and language server.

---

## The `kraken` CLI

```sh
kraken new <name>                                                         # create a new Kraken project
kraken run <file.kr> [--debug | --release] [--overflow=auto|check|wrap]   # compile to a temp binary and run immediately
kraken build <file.kr> [-o bin] [--debug | --release] [--overflow=auto|check|wrap] [--error-format=human|json]
kraken check <file.kr> [--error-format=human|json]                        # type-check and borrow-check without building
kraken test [paths] [--filter <pattern> | -f <pattern>] [--debug | --release]  # discover and run test blocks
kraken fmt [paths]                                                        # format files in place (--check, --stdin)
kraken lint [paths] [--fix] [--error-format=human|json]                   # find errors and untidy code
kraken lsp                                                                # run the language server over stdio (used by editors)
kraken doctor                                                             # check kraken, clang, bundled stdlib, and smoke test
kraken --version                                                          # print compiler version (short form: -V)
```

### Built-in test runner (`kraken test`)

Write top-level `test "name" { ... }` blocks in any `.kr` file — either alongside `fn main()` or in a test-only file with no `main`:

```kraken
fn add(a: int, b: int) -> int {
    return a + b
}

test "addition works" {
    assert(add(2, 2) == 4)
}

test "negative numbers" {
    assert((-5).abs() == 5, "abs failed")
}
```

- **`test` is contextual:** Kraken stays at 23 reserved keywords, so functions and variables can still be named `test`.
- **Zero bloat in builds:** `kraken run` and `kraken build` strip `test` blocks completely; `kraken test` runs only `test` blocks and skips `fn main()`.
- **Isolated execution:** each test runs in its own subprocess so a failing `assert` or panic reports its output and still lets the remaining tests run.
- **Discovery and flags:** with no paths, `kraken test` walks `.` for `.kr` files containing `test` blocks (skipping hidden folders and `target/`). Use `--filter <pattern>` (or `-f <pattern>`) to match test names by substring. Tests default to `--debug` (overflow checks on); pass `--release` for optimized `-O3` test binaries.
- **Tooling support:** `kraken check` rejects duplicate test names in a file, `kraken fmt` formats test blocks, `kraken lint` counts calls inside tests as uses, and `kraken lsp` shows tests in the document outline with hover and go-to-definition.

### Environment checks, scaffolding, and JSON diagnostics

- **`kraken new <name>`** scaffolds `<name>/kraken.toml`, `<name>/src/main.kr`, and `<name>/.gitignore` (ASCII letters, digits, `_`, and `-` only; never overwrites an existing non-empty folder and cleans up on failure).
- **`kraken doctor`** checks your `kraken` version, `clang` availability, bundled standard library count, and compiles and runs a small smoke-test program — printing platform-specific install or linking instructions if anything is missing.
- **`kraken --version`** (or `-V`) prints `kraken 0.1.0`.
- **`--error-format=human|json`** works on `check`, `build`, and `lint`. Passing `--error-format=json` prints a single-line JSON array to stdout where each diagnostic object has `severity`, `message`, `file`, `line`, `column`, `end_line`, `end_column`, `labels`, `notes`, `help`, and `rule` — handy for CI and editor scripts.
- **Expression depth and nesting guard:** the parser caps syntactic nesting at 128 levels (parentheses, blocks, `if`/`else if` chains, unary chains, nested `?` types) and expression AST height at 3,500 nodes (long flat chains like thousands of `+` terms or `.field` accesses), returning clean parse errors across `check`, `build`, `lint`, `fmt`, and `ast` instead of overflowing the compiler stack.

### Integer overflow modes (`--overflow`)

Both `kraken run` and `kraken build` default to `--release` and `--overflow=auto`:

- **`--overflow=auto` (default):** panics on integer `+`, `-`, `*`, and unary `-` overflow in `--debug`, and wraps with two's-complement arithmetic in `--release`.
- **`--overflow=check`:** keeps overflow panics enabled even in `--release`.
- **`--overflow=wrap`:** wraps on overflow even in `--debug`.

Division/remainder by zero and signed `MIN / -1` or `MIN % -1` always panic regardless of `--overflow`.

### Compiler inspection commands

If you want to inspect what the compiler is doing at each stage:

```sh
kraken lex <file.kr>      # print tokens and source spans
kraken ast <file.kr>      # print the parsed AST
kraken ir <file.kr>       # print typed Middle IR (kIR) with explicit drops
kraken emit-c <file.kr>   # print the generated C11 source to stdout
```

### Formatter and linter notes

- **`kraken fmt`** has one standard style and zero config knobs (including keeping adjacent `const` declarations grouped when written together) — run `kraken fmt --check` in CI to verify formatting.
- **`kraken lint`** runs the full type and borrow checker plus style/correctness warnings. Passing `--fix` applies only safe fixes that never change program behavior. To silence a specific warning rule on a line, add `// lint: allow(rule_name)`.
  - Includes the `split-character` UTF-8 slicing check: warns on byte slicing like `s[i..i + 1]` when an index could land in the middle of a multi-byte character, with a quick fix rewriting it to `s.slice(i, i + 1) else ""` (parenthesized when needed).

---

## Language Server (`kraken lsp`)

`kraken lsp` powers editor support across VS Code, Neovim, and Zed with 17 language-server features:

- Live type, borrow, and lint diagnostics as you type
- Quick fixes for safe lint rules, plus adding missing `mut` and filling in missing `when` arms
- Organize imports (`source.organizeImports`) to sort imports and drop unused ones
- Format on save
- Autocomplete (keywords, symbols, methods, fields, and imports — including bundled `"std/..."` modules from any folder and completion after comments)
- Hover docs (reads `///` doc comments right above functions, structs, enums, fields, and methods, including hover on unfinished calls)
- Inlay hints for inferred local variable types
- Document outline and workspace symbol search
- Code folding for functions, types, comments, and imports
- Go to definition, go to type (`textDocument/typeDefinition`), references, and cross-file rename
  - Navigating into a bundled `"std/..."` module (definition, type definition, workspace symbols, or call hierarchy) opens a **read-only cached copy** of that standard library file on disk.
  - Rename refuses to edit standard library symbols (while still renaming your own local variables and local import aliases like `import Headers as Fields from "std/http"` or `import "std/http" as web`).
- Call hierarchy (`textDocument/prepareCallHierarchy`, `callHierarchy/incomingCalls`, `callHierarchy/outgoingCalls`) to see callers and callees
- Step-by-step selection expand/shrink (`textDocument/selectionRange`)
- Semantic syntax highlighting (including `const` and `test` syntax support across VS Code, Neovim, and Zed)

All three editor plugins expect `kraken` to be on your `PATH` (or pointed to explicitly in settings).

---

## VS Code

Plugin folder: `editors/vscode/`

Build and install the extension locally:

```sh
cd editors/vscode
npm install
npm run package
code --install-extension kraken-lang-0.1.0.vsix
```

Useful settings:

- **`kraken.path`**: set this if `kraken` isn't on your `PATH`.
- **Inlay hints**: enabled by default for variables without explicit type annotations (double-click a grey hint to insert the type into your file). Turn them off with `"editor.inlayHints.enabled": "off"`.
- **Organize imports on save**: add `"[kraken]": { "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }` to sort imports and remove unused ones on save.
- **Call hierarchy**: right-click any function name and choose **Show Call Hierarchy** to inspect callers and callees.
- **Standard library navigation**: jumping to any `"std/..."` symbol opens a read-only cached copy of its source file.

---

## Neovim

Plugin folder: `editors/nvim/` (requires **Neovim 0.11+**)

Add the whole `editors/nvim` folder to your `runtimepath` (it includes `lua/` for Kraken's indentation module as well as `ftplugin/`, `lsp/`, and `syntax/`):

```lua
vim.opt.runtimepath:append("/path/to/kraken/editors/nvim")
```

New lines automatically indent to match `kraken fmt`, and `gg=G` re-indents a whole file.

Optional extras you'll probably want in your config:

```lua
-- Format on save
vim.api.nvim_create_autocmd("BufWritePre", {
  pattern = "*.kr",
  callback = function() vim.lsp.buf.format() end,
})

-- Inlay type hints
vim.lsp.inlay_hint.enable()

-- LSP code folding (functions, types, comments, imports)
vim.o.foldmethod = "expr"
vim.o.foldexpr = "v:lua.vim.lsp.foldexpr()"
vim.o.foldlevel = 99

-- Organize imports (sort + drop unused)
vim.lsp.buf.code_action({ context = { only = { "source.organizeImports" }, diagnostics = {} }, apply = true })
```

Call `vim.lsp.buf.type_definition()` to jump to a variable's type, and `vim.lsp.buf.incoming_calls()` / `vim.lsp.buf.outgoing_calls()` on a function name for call hierarchy. Going to a `"std/..."` symbol opens a read-only cached copy of the standard library file. On Neovim 0.12+, use `an` and `in` in visual mode for step-by-step selection.

---

## Zed

Plugin folder: `editors/zed/` (requires Rust from `rustup`, since Zed compiles dev extensions locally)

1. Run `./install.sh` inside `editors/zed/`.
2. In Zed, open the command palette, run `zed: install dev extension`, and select the folder printed by the script.

Jumping into a bundled `"std/..."` module opens a read-only cached copy of its file.

Useful Zed settings:

```json
{
  "lsp": {
    "kraken": {
      "binary": {
        "path": "/path/to/kraken"
      }
    }
  },
  "inlay_hints": {
    "enabled": true
  },
  "languages": {
    "Kraken": {
      "code_actions_on_format": {
        "source.organizeImports": true
      }
    }
  }
}
```
