vim.filetype.add({ extension = { kr = "kraken" } })
vim.lsp.enable("kraken")

-- The buttons above `main` and above each test. The language server only names these commands.
local function run(uri, ...)
  local file = vim.uri_to_fname(uri)
  -- `kraken` reads the file from the disk.
  vim.api.nvim_buf_call(vim.uri_to_bufnr(uri), function() vim.cmd("silent update") end)
  local server = vim.lsp.config.kraken.cmd
  local kraken = type(server) == "table" and server[1] or "kraken"
  local what, rest = ..., { select(2, ...) }
  vim.cmd("botright new")
  -- No shell reads this list, so a test can have any name.
  vim.fn.jobstart({ kraken, what, file, unpack(rest) }, { term = true })
end

vim.lsp.commands["kraken.run"] = function(command) run(command.arguments[1], "run") end
vim.lsp.commands["kraken.runTest"] = function(command)
  run(command.arguments[1], "test", "--filter", command.arguments[2])
end
