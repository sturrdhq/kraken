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
