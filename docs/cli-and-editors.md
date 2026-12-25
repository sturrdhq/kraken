# CLI and Editor Setup

Everything in Kraken ships inside one `kraken` binary: compiler, runner, formatter, linter, and language server.

---

## The `kraken` CLI

```sh
kraken run <file.kr> [--debug]          # compile to a temp binary and run immediately
kraken build <file.kr> [-o bin]         # compile and keep the native binary (--release default, or --debug)
kraken check <file.kr>                  # type-check and borrow-check without building
kraken fmt [paths]                      # format files in place (--check, --stdin)
kraken lint [paths]                     # find errors and untidy code (--fix applies safe fixes)
kraken lsp                              # run the language server over stdio (used by editors)
```

### Compiler inspection commands

If you want to inspect what the compiler is doing at each stage:

```sh
kraken lex <file.kr>      # print tokens and source spans
kraken ast <file.kr>      # print the parsed AST
kraken ir <file.kr>       # print typed Middle IR (kIR) with explicit drops
kraken emit-c <file.kr>   # print the generated C11 source to stdout
```

### Formatter and linter notes

- **`kraken fmt`** has one standard style and zero config knobs — run `kraken fmt --check` in CI to verify formatting.
- **`kraken lint`** runs the full type and borrow checker plus style/correctness warnings. Passing `--fix` applies only safe fixes that never change program behavior. To silence a specific warning rule on a line, add `// lint: allow(rule_name)`.

---

## Language Server (`kraken lsp`)

`kraken lsp` powers editor support across VS Code, Neovim, and Zed with:

- Live type, borrow, and lint diagnostics as you type
- Quick fixes for safe lint rules
- Format on save
- Autocomplete (keywords, symbols, methods, fields, and imports)
- Hover docs (reads `///` doc comments right above functions, structs, enums, fields, and methods)
- Inlay hints for inferred local variable types
- Document outline and workspace symbol search
- Code folding for functions, types, comments, and imports
- Go to definition and cross-file rename
- Semantic syntax highlighting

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

---

## Neovim

Plugin folder: `editors/nvim/` (requires **Neovim 0.11+**)

Add the folder to your `runtimepath`:

```lua
vim.opt.runtimepath:append("/path/to/kraken/editors/nvim")
```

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
```

---

## Zed

Plugin folder: `editors/zed/` (requires Rust from `rustup`, since Zed compiles dev extensions locally)

1. Run `./install.sh` inside `editors/zed/`.
2. In Zed, open the command palette, run `zed: install dev extension`, and select the folder printed by the script.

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
  }
}
```
