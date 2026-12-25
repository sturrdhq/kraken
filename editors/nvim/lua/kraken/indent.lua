-- How far to indent a line, the same as in `kraken fmt`: one step more than the line with the bracket
-- around it, and another step when the line goes on with what is above it.
local M = {}

local closers = { [")"] = true, ["]"] = true, ["}"] = true }

local skip_text

-- Where the text or the character that starts at `i` ends. For anything else, `i`.
local function skip(line, i)
  local c = line:sub(i, i)
  if c == '"' then
    return skip_text(line, i, line:find("^%f[%w_]f", i - 1) ~= nil)
  elseif c == "'" then
    -- One character, such as `'{'`, `'\''` or `'\u{7b}'`.
    local _, last = line:find("^'\\.[^']*'", i)
    if not last then
      _, last = line:find("^'[^']+'", i)
    end
    return last or i
  end
  return i
end

-- In formatted text, a value can have more text in it: `f"{name else "?"}"`.
function skip_text(line, start, is_formatted)
  local depth = 0
  local i = start + 1
  while i <= #line do
    local c = line:sub(i, i)
    if depth > 0 then
      i = skip(line, i)
      depth = depth + (c == "{" and 1 or c == "}" and -1 or 0)
    elseif c == '"' then
      return i
    elseif c == "\\" or is_formatted and line:find("^{{", i) then
      i = i + 1
    elseif is_formatted and c == "{" then
      depth = 1
    end
    i = i + 1
  end
  return #line
end

-- The brackets in a line from left to right, and the line without its comments. Brackets in text and
-- in comments don't count.
local function read(line)
  local found, code = {}, {}
  local i = 1
  while i <= #line do
    local c = line:sub(i, i)
    local last = skip(line, i)
    if line:find("^//", i) then
      break
    elseif line:find("^/%*", i) then
      local _, close = line:find("*/", i + 2, true)
      i = (close or #line) + 1
      goto next
    elseif c:find("[%[%](){}]") then
      found[#found + 1] = c
    end
    code[#code + 1] = line:sub(i, last)
    i = last + 1
    ::next::
  end
  return found, (table.concat(code):gsub("%s+$", ""))
end

-- The closest line with code, from `row` up. It goes past comments, also those of several lines.
local function code_line(row)
  while row >= 1 do
    local line = vim.fn.getline(row)
    local _, close = line:find("^.-%*/")
    if close and not line:sub(1, close):find("/*", 1, true) then
      local open = 1
      while open > 0 and row > 1 do
        row = row - 1
        local above = vim.fn.getline(row)
        open = open - select(2, above:gsub("/%*", "")) + select(2, above:gsub("%*/", ""))
      end
    end
    local found, code = read(vim.fn.getline(row))
    if code:find("%S") then
      return row, found, code
    end
    row = row - 1
  end
end

-- The line with the bracket around what comes after `row`, without the first `closed` ones. For the
-- `{` in `if (a &&` and `b) {`, that is the line with the `if`.
local function opening_line(row, closed)
  local at, found, code = code_line(row)
  while at do
    for i = #found, 1, -1 do
      closed = closed + (closers[found[i]] and 1 or -1)
      if closed < 0 then
        -- How many brackets in front of it on this line close one from above.
        local before = 0
        for j = i - 1, 1, -1 do
          before = math.max(before + (closers[found[j]] and 1 or -1), 0)
        end
        return before > 0 and opening_line(at - 1, before - 1) or at
      end
    end
    -- Nothing is open around a line that starts at the edge, unless it closes something.
    if closed == 0 and code:find("^%w") then
      return nil
    end
    at, found, code = code_line(at - 1)
  end
end

local function starts_with_closer(line)
  return line:find("^%s*[%]%)}]") ~= nil
end

-- Whether a line belongs to the statement above it: `.name()`, or what comes after an operator.
local function goes_on(row)
  if vim.fn.getline(row):find("^%s*%.%f[^.]") then
    return true
  end
  local _, _, above = code_line(row - 1)
  return above ~= nil and above:find("%s[-+*/%%&|^<>=!?:]+$") ~= nil
end

function M.get(row)
  row = row or vim.v.lnum
  local line = vim.fn.getline(row)
  for _, id in ipairs(vim.fn.synstack(row, 1)) do
    -- The rest of a `/* */` stays as it is.
    if vim.fn.synIDattr(id, "name"):find("Comment$") and not line:find("^/[/*]") then
      return -1
    end
  end
  local open = opening_line(row - 1, 0)
  if starts_with_closer(line) then
    return open and vim.fn.indent(open) or 0
  end
  local step = vim.fn.shiftwidth()
  local indent = open and vim.fn.indent(open) + step or 0
  -- Where the statement starts. In `f(a &&`, the bracket already moves the next line.
  local first = row
  while goes_on(first) do
    first = code_line(first - 1)
    if first and starts_with_closer(vim.fn.getline(first)) then
      first = opening_line(first - 1, 0)
    end
    if not first or first == open then
      return indent
    end
  end
  return first == row and indent or indent + step
end

return M
