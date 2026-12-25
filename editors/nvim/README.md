# Kraken for Neovim

Needs Neovim 0.11 or newer, and `kraken` on your `PATH`. Add this folder to your config:

```lua
vim.opt.runtimepath:append("/path/to/kraken/editors/nvim")
```

To format on save:

```lua
vim.api.nvim_create_autocmd("BufWritePre", {
  pattern = "*.kr",
  callback = function() vim.lsp.buf.format() end,
})
```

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

To go to the type of a variable, call `vim.lsp.buf.type_definition()`. In Neovim 0.12 or newer, `an`
selects more step by step in visual mode, and `in` selects less.
