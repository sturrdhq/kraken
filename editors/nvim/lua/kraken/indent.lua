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

-- What `depth` is inside of text over several lines.
local IN_TEXT = -1

-- Where the `"""` ends that comes after `i`, if it is on this line.
local function end_of_long_text(line, i)
  while i <= #line do
    if line:sub(i, i + 2) == '"""' then
      return i + 2
    end
    i = i + (line:sub(i, i) == "\\" and 2 or 1)
  end
end

-- The brackets in a line from left to right, and the line without its comments. Brackets in text and
-- in comments don't count. `depth` says how many `/*` are open before the line, and the last result
-- how many are open after it.
local function read(line, depth)
  local found, code = {}, {}
  local i = 1
  while i <= #line do
    local two = line:sub(i, i + 1)
    local is_long = depth == 0 and line:sub(i, i + 2) == '"""'
    if is_long or depth == IN_TEXT then
      local last = end_of_long_text(line, is_long and i + 3 or i)
      depth = last and 0 or IN_TEXT
      if is_long or last then
        code[#code + 1] = '"""'
      end
      i = (last or #line) + 1
    elseif two == "/*" then
      depth = depth + 1
      i = i + 2
    elseif depth > 0 then
      depth = depth - (two == "*/" and 1 or 0)
      i = i + (two == "*/" and 2 or 1)
    elseif two == "//" then
      break
    else
      local last = skip(line, i)
      if line:find("^[%[%](){}]", i) then
        found[#found + 1] = line:sub(i, i)
      end
      code[#code + 1] = line:sub(i, last)
      i = last + 1
    end
  end
  return found, (table.concat(code):gsub("%s+$", "")), depth
end

-- How many `/*` are open at the start of each line, or `IN_TEXT`. Indenting a line doesn't change that,
-- so Neovim asks for a whole file and this reads it once.
local cache = {}

local function depths()
  local buffer, tick = vim.api.nvim_get_current_buf(), vim.b.changedtick
  if cache.buffer ~= buffer or cache.tick ~= tick then
    cache = { buffer = buffer, tick = tick }
    local depth = 0
    for row, line in ipairs(vim.api.nvim_buf_get_lines(0, 0, -1, false)) do
      cache[row] = depth
      if line:find("/*", 1, true) or line:find("*/", 1, true) or line:find('"""', 1, true) then
        depth = select(3, read(line, depth))
      end
    end
  end
  return cache
end

-- The closest line with code, from `row` up.
local function code_line(row)
  while row >= 1 do
    local found, code = read(vim.fn.getline(row), depths()[row])
    if code:find("%S") then
      return row, found, code
    end
    row = row - 1
  end
end

-- How far a line is indented. After a comment of several lines, `b */ if true {` goes by the line
-- where the comment starts. The same goes for what comes after a long text.
local function indent_of(row)
  while depths()[row] ~= 0 do
    row = row - 1
  end
  return vim.fn.indent(row)
end

-- The line with the bracket around what comes after `row`, without the first `closed` ones. For the
-- `{` in `if (a &&` and `b) {`, that is the line with the `if`. The second result is true for a `{` that
-- isn't inside of another bracket on its line.
local function opening_line(row, closed)
  local at, found, code = code_line(row)
  while at do
    for i = #found, 1, -1 do
      closed = closed + (closers[found[i]] and 1 or -1)
      if closed < 0 then
        -- How many brackets in front of it on this line close one from above.
        local before, inside = 0, false
        for j = i - 1, 1, -1 do
          before = before + (closers[found[j]] and 1 or -1)
          inside = inside or before < 0
          before = math.max(before, 0)
        end
        local line = before > 0 and opening_line(at - 1, before - 1) or at
        return line, found[i] == "{" and not inside
      end
    end
    -- Nothing is open around a line that starts at the edge, unless it closes something.
    if closed == 0 and code:find("^%w") and depths()[at] == 0 then
      return nil
    end
    at, found, code = code_line(at - 1)
  end
end

local function starts_with_closer(row)
  local _, code = read(vim.fn.getline(row), depths()[row])
  return code:find("^%s*[%]%)}]") ~= nil
end

-- Whether a line belongs to the statement above it: `.name()`, or what comes after an operator.
local function goes_on(row)
  local _, code = read(vim.fn.getline(row), depths()[row])
  if code:find("^%s*%.%f[^.]") then
    return true
  end
  local _, _, above = code_line(row - 1)
  return above ~= nil and above:find("%s[-+*/%%&|^<>=!?:]+$") ~= nil
end

-- The line where the statement starts that `{` belongs to. In `for a in b +` and `c {`, that is the line
-- with the `for`.
local function header_line(row)
  local first = row
  while first do
    local _, code = read(vim.fn.getline(first), depths()[first])
    for _, word in ipairs({ "if", "for", "while", "when" }) do
      if code:find("%f[%w_]" .. word .. "%f[^%w_]") then
        return first
      end
    end
    if not goes_on(first) then
      break
    end
    first = code_line(first - 1)
    if first and starts_with_closer(first) then
      first = opening_line(first - 1, 0)
    end
  end
  return row
end

function M.get(row)
  row = row or vim.v.lnum
  -- The rest of a `/* */` or of a long text stays as it is. A new line below the first `"""` gets one
  -- step more than the line above.
  if depths()[row] ~= 0 then
    local is_first = depths()[row] == IN_TEXT and depths()[row - 1] ~= IN_TEXT
    if is_first and not vim.fn.getline(row):find("%S") then
      return indent_of(row - 1) + vim.fn.shiftwidth()
    end
    return -1
  end
  local open, is_block = opening_line(row - 1, 0)
  local around = open and indent_of(is_block and header_line(open) or open)
  if starts_with_closer(row) then
    return around or 0
  end
  local step = vim.fn.shiftwidth()
  local indent = around and around + step or 0
  -- Where the statement starts. In `f(a &&`, the bracket already moves the next line.
  local first = row
  while goes_on(first) do
    first = code_line(first - 1)
    if first and starts_with_closer(first) then
      first = opening_line(first - 1, 0)
    end
    if not first or first == open then
      return indent
    end
  end
  return first == row and indent or indent + step
end

return M
