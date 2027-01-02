-- Checks the indentation. In this folder, run `nvim --headless -u NONE -l test.lua`.
local here = vim.fs.dirname(vim.fs.abspath(debug.getinfo(1, "S").source:sub(2)))
vim.opt.runtimepath:append(here)
vim.o.swapfile = false
vim.cmd("syntax enable")
local mistakes = 0

local function open(command)
  vim.cmd(command)
  vim.bo.filetype = "kraken"
  vim.cmd("runtime! syntax/kraken.vim ftplugin/kraken.lua")
end

local function check(name, got, want)
  for i = 1, math.max(#got, #want) do
    if got[i] ~= want[i] then
      mistakes = mistakes + 1
      print(("%s:%d: `%s` should be `%s`"):format(name, i, got[i] or "", want[i] or ""))
      return
    end
  end
end

-- The library and the examples are formatted, so indenting them again changes nothing.
local files = 0
for _, folder in ipairs({ "stdlib", "examples" }) do
  for _, file in ipairs(vim.fn.globpath(here .. "/../../" .. folder, "**/*.kr", true, true)) do
    open("silent edit " .. vim.fn.fnameescape(file))
    local want = vim.api.nvim_buf_get_lines(0, 0, -1, false)
    vim.cmd("silent normal! gg=G")
    check(file, vim.api.nvim_buf_get_lines(0, 0, -1, false), want)
    vim.cmd("bwipeout!")
    files = files + 1
  end
end
if files == 0 then
  mistakes = mistakes + 1
  print("found no files")
end

-- Typing these lines without any spaces in front gives the same text.
local typed = [[
/// Text with a `{`.
struct Reader {
    text: str // (
    at: int?

    fn next(&mut self) -> char? {
        let open = '{'
        /* a [
        longer one */
        let all = [
            "(",
            '"',
        ]
        if self.at > 1 &&
            self.is_open(
                "}",
            ) &&
            open == '\\'
        {
            return none
        } else {
            print(f"{open} {{ \" {(self.is_open("\"{") ? "(" : "{")} \u{7b}", all)
        }
        if (self.is_open("a") ||
            self.is_open("b")) {
            return none
        }
        let size = self.text.len() > 2 ?
            1 :
            2
        if open == "*/" {
            print("/*")
        }
        if true { // ends with */ or /*
            print("//")
        }
        let one = 1 /* outer /* inner */ still { */
        /* a
        b */ if true {
            print(1 /* " */, "a /* b" /* ( */)
        }
        let two = one /* {
        " // */ + size(
            1,
        )
        let both = (self.is_open(
            "a",
        ) &&
            size == 1 &&
            true)
        let names = self.text
            .lines()
            .collect(|{
                1
            })
        when size {
            1 | 2 | 3 {}
            _ { print("//") }
        }
        for i in size +
            1..size +
            2 {
            // The first line of a block.
            print(i)
        }
        for name in self.text
            .lines()
            .names() {
            print(
                name,
            )
        }
        for name in self.text
            .lines()
            .split_items("for") {
            print(name)
        }
        if self.text
            .lines()
            .contains('"', "when") {
            print(1)
        }
        let first = self.text
            .lines()
            .first() else {
            return none
        }
        let last = size +
            if size > 1 {
                1
            } else {
                2
            }
        let block = size +
            {
                1
            }
        let part = self.items[size +
            size +
            1..]
        print(
            self.items[size +
                1..size * 2 + 1].len(),
            part,
        )
        for item in self.items[..size +
            1] {
            print(item)
        }
        let mixed = size ||
            size &&
                self.text
                    .lines()
                    .len() +
                    size *
                        2 ==
                    size(
                        1,
                    ) &&
                true ||
            false
        let sum = (size +
            1) *
            2
        for i in size..size +
            1 +
            2 {
            print(i)
        }
        if true {
            return none
        } else if self.is_open(
            "a",
        ) ||
            size == 1
        {
            return none
        } else if (size == 1 ||
            size == 2) {
            return none
        } else if self.text
            .lines()
            .is_empty() {
            return none
        }
        let kept = size +
            (if size > 1 { 1 } else { 2 }) +
            self.text.find("a") else {
            return none
        }
        let found = (if size > 1 { 1 } else { 2 }) +
            self.text.find(
                "a",
            ) else {
            return none
        }
        when size {
            1 |
                2 |
                3 {
                print(1)
            }
            4 | // a comment
                5 {
                print(2)
            }
            _ {}
        }
        let either = size ?
            self.text
                .lines()
                .len() :
            size +
                1
        if let count = self.text.len();
            count > 5
        {
            print(count)
        }
        if let count = self.text.len(); // a comment
            count > 5 &&
                count < size ||
                self.is_open(
                    "a",
                )
        {
            print(count)
        } else if let sum = size +
            size +
            1;
            sum > size && sum < count {
            print(sum)
        } else if let found = self.text.find("a") else {
            return none
        };
            found > 1
        {
            print(found)
        }
        let kind = if let sizes = [
            1,
            2,
        ];
            sizes[0] > 1 { 1 } else { 2 }
        if let a = size; a > 1 { print(a) };
        if let a = size; a > 1 {
            print(a)
        };
        if let found = self.text.find("b") {
            print(found);
            print(size)
        } else if let found = self.at {
            print(found);
            print(size)
        }
        if let text = self.load() {
            print(text)
        } else err {
            print(err)
        }
        if let found = self.text.find(
            "c",
        ) {
            print(found)
        }
        let after = kind;
        if let a = size; a > 1 {
        }
        self.at = none;
        return none
    }
}

fn main() {}]]
local want = vim.split(typed, "\n")
open("enew")
local keys = {}
for i, line in ipairs(want) do
  keys[i] = vim.trim(line)
end
vim.api.nvim_feedkeys("i" .. table.concat(keys, "\r") .. vim.keycode("<Esc>"), "xt", false)
check("typing", vim.api.nvim_buf_get_lines(0, 0, -1, false), want)

-- What is inside of a comment stays where it is, and the code after it is indented as if it wasn't there.
local commented = vim.split([[
if s == "*/" {
    let x = 1
}
if true { // ends with */
    let x = 1
}
let x = 1 /* outer /* inner */ still { */
let y = 2
/* a
   b */ if true {
    let x = 1
    /*
*/print(x)
    print(x)
/* c */ }
let z = 3]], "\n")
open("enew!")
vim.api.nvim_buf_set_lines(0, 0, -1, false, commented)
vim.cmd("silent normal! gg=G")
check("comments", vim.api.nvim_buf_get_lines(0, 0, -1, false), commented)

-- Text over several lines stays the same too, but not the code around it.
local text = vim.split([[
fn main() {
    let a = """
        if x {
      "{" /*
    // \"""
        """
    print(a, f"""
  <p class="a">{a else ""} {{
  """, """
  b
  """)
    let b = [
        """
            c
            """,
        1,
    ]
    let c = "" + "{"
    when a {
        """
        d
        """ | "e" {
            print(a)
        }
    }
    print(1)
}]], "\n")
open("enew!")
vim.api.nvim_buf_set_lines(0, 0, -1, false, text)
vim.cmd("silent normal! gg=G")
check("text", vim.api.nvim_buf_get_lines(0, 0, -1, false), text)
local function colour(row, column)
  return vim.fn.synIDattr(vim.fn.synID(row, column, 1), "name")
end
local colours = { colour(4, 8), colour(5, 6), colour(7, 5), colour(8, 14), colour(8, 17), colour(10, 3) }
local long = "krakenLongText"
check("colours of text", colours, { long, long, "krakenFunction", long, "krakenValue", long })
check("colour after text", { colour(18, 5), colour(23, 13) }, { "krakenKeyword", "krakenFunction" })

-- The first line is one step further in, and the others start below it.
open("enew!")
typed = "ifn f() {\rlet a = \"\"\"\rone\r  two\rthree\r" .. vim.keycode("<C-d>") .. "\"\"\"\rlet b = 1\r}"
vim.api.nvim_feedkeys(typed .. vim.keycode("<Esc>"), "xt", false)
check("typing text", vim.api.nvim_buf_get_lines(0, 0, -1, false), {
  "fn f() {",
  '    let a = """',
  "        one",
  "          two",
  "          three",
  '        """',
  "    let b = 1",
  "}",
})

-- Neovim starts reading in the middle of a long file, so it has to look for the start of a comment.
open("enew!")
local comment = { "/* long" }
for i = 2, 150 do
  comment[i] = "let x = " .. i
end
vim.api.nvim_buf_set_lines(0, 0, -1, false, comment)
check("comment", { colour(150, 1) }, { "krakenComment" })
comment[1] = 'let a = """'
comment[300] = '"""'
for i = 151, 299 do
  comment[i] = "let x = " .. i
end
comment[301] = "let b = 1"
open("enew!")
vim.api.nvim_buf_set_lines(0, 0, -1, false, comment)
check("long text", { colour(301, 1), colour(290, 1) }, { "krakenKeyword", "krakenLongText" })

-- Nothing above to go on from.
open("enew!")
vim.api.nvim_buf_set_lines(0, 0, -1, false, { ".name()", "}" })
vim.cmd("silent normal! gg=G")
check("alone", vim.api.nvim_buf_get_lines(0, 0, -1, false), { ".name()", "}" })

if vim.v.errmsg ~= "" then
  mistakes = mistakes + 1
  print(vim.v.errmsg)
end
print(mistakes == 0 and ("%d files and the typed example are right"):format(files) or mistakes .. " mistakes")
vim.cmd(mistakes == 0 and "qa!" or "cq")
