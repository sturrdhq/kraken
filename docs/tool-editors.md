# Editors

There are plugins for VS Code, Neovim and Zed. They all use the language server in `kraken`, so `kraken` has to be on your `PATH`.

## What you get

- Errors and warnings while you type, with repairs
- Completion for names, fields, methods and imports
- The documentation of a function when you point at it
- Types behind variables that have none written
- Go to the definition, all uses, and who calls a function
- Rename in all files
- Formatting, and sorted imports, when you save
- An outline of the file, folding and colours

After an install, the editor uses the new version by itself a few seconds later.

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
