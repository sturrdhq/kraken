# Kraken for Neovim

Needs Neovim 0.11 or newer, and `kraken` on your `PATH`. Add this folder to your config:

```lua
vim.opt.runtimepath:append("/path/to/kraken/editors/nvim")
```

After `kraken` was installed again, the editor uses the new version by itself a few seconds later, also
for files that aren't saved. If that isn't possible, a message says so. Then restart Neovim.

New lines are indented the same way as `kraken fmt` does it, and `gg=G` indents a whole file.

To format on save:

```lua
vim.api.nvim_create_autocmd("BufWritePre", {
  pattern = "*.kr",
  callback = function() vim.lsp.buf.format() end,
})
```

To format only some lines, select them and press `gq`.

To show the types of variables that don't say theirs:

```lua
vim.lsp.inlay_hint.enable()
```

To fold functions, types, comments and imports:

```lua
vim.o.foldmethod = "expr"
vim.o.foldexpr = "v:lua.vim.lsp.foldexpr()"
vim.o.foldlevel = 99 -- start with everything open
```

To sort the imports and remove the ones that nothing uses:

```lua
vim.lsp.buf.code_action({ context = { only = { "source.organizeImports" }, diagnostics = {} }, apply = true })
```

To run `main` or a test, put the cursor on it and call `vim.lsp.codelens.run()`, which is `grx` in
Neovim 0.12 or newer. It saves the file and runs it in a terminal. If the file is the program of a
project with a `kraken.toml`, this is the same as `kraken run` in the folder of the project. To show the
buttons for this:

```lua
-- Neovim 0.12 or newer:
vim.lsp.codelens.enable()

-- Neovim 0.11, where `run()` only knows the buttons after a refresh:
vim.api.nvim_create_autocmd({ "LspAttach", "BufEnter", "InsertLeave" }, {
  pattern = "*.kr",
  callback = function(event) vim.lsp.codelens.refresh({ bufnr = event.buf }) end,
})
```

To open the file behind an import, call `vim.lsp.buf.definition()` with the cursor on its path. In Neovim
0.12 or newer, `gx` does that too.

Going to something in the standard library opens a read-only copy of its file.

To list who calls a function, call `vim.lsp.buf.incoming_calls()` with the cursor on its name. For what
it calls, use `vim.lsp.buf.outgoing_calls()`.

To go to the type of a variable, call `vim.lsp.buf.type_definition()`. In Neovim 0.12 or newer, `an`
selects more step by step in visual mode, and `in` selects less.

After a change to the indentation, run its test in this folder:

```sh
nvim --headless -u NONE -l test.lua
```
