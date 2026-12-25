vim.filetype.add({ extension = { kr = "kraken" } })
vim.lsp.enable("kraken")

-- The buttons above `main` and above each test. The language server only names these commands. With
-- `project`, the folder of a `kraken.toml`, this runs the project, which has this file as its program.
local function run(uri, project, what, ...)
  local file = vim.uri_to_fname(uri)
  -- `kraken` reads the file from the disk.
  vim.api.nvim_buf_call(vim.uri_to_bufnr(uri), function() vim.cmd("silent update") end)
  local server = vim.lsp.config.kraken.cmd
  local kraken = type(server) == "table" and server[1] or "kraken"
  -- No shell reads this list, so a test can have any name.
  local call = project and { kraken, what, ... } or { kraken, what, file, ... }
  vim.cmd("botright new")
  vim.fn.jobstart(call, { term = true, cwd = project and vim.uri_to_fname(project) or nil })
end

vim.lsp.commands["kraken.run"] = function(command)
  run(command.arguments[1], command.arguments[2], "run")
end
vim.lsp.commands["kraken.runTest"] = function(command)
  run(command.arguments[1], nil, "test", "--filter", command.arguments[2], "--exact")
end
