vim.bo.commentstring = "// %s"
vim.bo.comments = ":///,://"
vim.bo.expandtab = true
vim.bo.shiftwidth = 4
vim.bo.softtabstop = 4
vim.bo.indentexpr = "v:lua.require'kraken.indent'.get()"
vim.bo.indentkeys = "0},0],0),0.,!^F,o,O"
