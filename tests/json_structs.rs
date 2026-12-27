//! `json.parse` and `json.stringify` with types of the user: which types they take, who can see private fields, and
//! structs with many fields or many levels. `stdlib/test_json_structs.kr` has what they read and write.

use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Folder(PathBuf);

impl Folder {
    /// Writes files as `name: text` in a new folder.
    fn new(files: &[(&str, &str)]) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("kraken_json_{}_{number}", std::process::id()));
        for (name, text) in files {
            let file = path.join(name);
            fs::create_dir_all(file.parent().expect("a folder")).expect("create a folder");
            fs::write(file, text).expect("write a file");
        }
        Self(path)
    }

    fn kraken(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.args(args).current_dir(&self.0).output().expect("kraken runs")
    }

    /// The errors of `kraken check main.kr`, each with its labels and its help behind it.
    fn errors(&self) -> Vec<String> {
        let out = self.kraken(&["check", "main.kr"]);
        let text = String::from_utf8(out.stderr).expect("text");
        let mut found: Vec<String> = Vec::new();
        for line in text.lines() {
            if let Some(message) = line.strip_prefix("error: ") {
                found.push(message.to_string());
            } else if let Some(all) = found.last_mut() {
                let marks = line.split_once('|').map_or("", |(_, code)| code.trim_start());
                let label = marks.trim_start_matches(['^', '-']).trim();
                if marks.starts_with(['^', '-']) && !label.is_empty() {
                    write!(all, " | {label}").expect("a string");
                }
                if let Some(help) = line.trim_start().strip_prefix("= help: ") {
                    write!(all, " | help: {help}").expect("a string");
                }
            }
        }
        assert_eq!(out.status.success(), found.is_empty(), "{text}");
        found
    }

    /// What a program prints, and what it writes about a panic.
    fn output(&self, how: &str) -> (String, String) {
        let built = self.kraken(&["build", "main.kr", how, "-o", "program"]);
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let out = Command::new(self.0.join("program")).output().expect("the program runs");
        let text = |bytes| String::from_utf8(bytes).expect("text");
        (text(out.stdout), text(out.stderr))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn types_without_json() {
    const TYPES: &str = "import \"std/json\"
import { BTreeMap, Deque, Set } from \"std/collections\"
import { Mutex } from \"std/sync\"
enum Color { Red, Green }
struct Call { f: fn(int) -> int }
struct Calls { list: [Call] }
struct View { name: &str }
struct Flags { m: [bool: int] }
struct Views { m: [&str: int] }
struct Twice { x: int?? }
struct Painted { c: Color }
struct Long { a: [str; 100] }
struct Refs { r: [&int] }
struct Sorted { m: BTreeMap[str, int] }
struct Unique { s: Set[int]? }
struct Queue { q: [Deque[int]] }
struct Locked { l: Mutex[int] }
struct Small { a: [str; 32], b: [int; 100], m: [u8: [str: bool?]]? }
";
    let types = [
        (
            "Calls",
            "`Call` can't be read from JSON because of its field `f` | JSON has nothing for a `fn(i64) -> i64`",
            "`Call` can't be written as JSON because of its field `f` | JSON has nothing for a `fn(i64) -> i64`",
        ),
        (
            "View",
            "`View` can't be read from JSON because of its field `name` | a `&str` only points at a value | help: use `str`",
            "",
        ),
        (
            "Flags",
            "`Flags` can't be read from JSON because of its field `m` | names in JSON are text, and `[bool: i64]` has a `bool` as the key",
            "`Flags` can't be written as JSON because of its field `m` | names in JSON are text, and `[bool: i64]` has a `bool` as the key",
        ),
        (
            "Views",
            "`Views` can't be read from JSON because of its field `m` | the key of `[&str: i64]` only points at a text | help: use `str`",
            "",
        ),
        (
            "Twice",
            "`Twice` can't be read from JSON because of its field `x` | a `i64??` has two kinds of `none`, and JSON only has `null`",
            "`Twice` can't be written as JSON because of its field `x` | a `i64??` has two kinds of `none`, and JSON only has `null`",
        ),
        (
            "Painted",
            "`Painted` can't be read from JSON because of its field `c` | the enum `Color` has no JSON yet",
            "`Painted` can't be written as JSON because of its field `c` | the enum `Color` has no JSON yet",
        ),
        (
            "Long",
            "`Long` can't be read from JSON because of its field `a` | an array of more than 32 `str` can't be filled while it is read | help: use a list",
            "",
        ),
        (
            "Refs",
            "`Refs` can't be read from JSON because of its field `r` | a `&i64` only points at a value | help: use the type without the `&`",
            "",
        ),
        (
            "Sorted",
            "`Sorted` can't be read from JSON because of its field `m` | a `std/collections.BTreeMap[str, i64]` has no JSON yet | help: read a map, and insert its members into the `BTreeMap`",
            "`Sorted` can't be written as JSON because of its field `m` | a `std/collections.BTreeMap[str, i64]` has no JSON yet | help: write a map, or a list of its entries",
        ),
        (
            "Unique",
            "`Unique` can't be read from JSON because of its field `s` | a `std/collections.Set[i64]` has no JSON yet | help: read a list, and insert its items",
            "`Unique` can't be written as JSON because of its field `s` | a `std/collections.Set[i64]` has no JSON yet | help: write a list of its items",
        ),
        (
            "Queue",
            "`Queue` can't be read from JSON because of its field `q` | a `std/collections.Deque[i64]` has no JSON yet | help: read a list, and insert its items",
            "`Queue` can't be written as JSON because of its field `q` | a `std/collections.Deque[i64]` has no JSON yet | help: write a list of its items",
        ),
        (
            "Locked",
            "`Locked` can't be read from JSON because of its field `l` | a `std/sync.Mutex[i64]` has no JSON | help: read the values that it is made from",
            "`Locked` can't be written as JSON because of its field `l` | a `std/sync.Mutex[i64]` has no JSON | help: write only the values from it that you need",
        ),
        ("Small", "", ""),
        ("Color", "the enum `Color` has no JSON yet, so it can't be read from JSON", "the enum `Color` has no JSON yet, so it can't be written as JSON"),
        ("&str", "a `&str` only points at a value, so it can't be read from JSON | help: use `str`", ""),
    ];
    let read = |ty: &str, i: usize| format!("fn f{i}() {{\n    let x: {ty} = json.parse(\"\") else {{ return }}\n    print(1)\n}}\n");
    let write = |ty: &str, i: usize, how: &str| {
        let and = if ty.starts_with('&') { "" } else { "&" };
        format!("fn f{i}(x: {and}{ty}) -> str {{ return json.{how}(x) }}\n")
    };
    for how in ["parse", "stringify", "pretty"] {
        // The types that work are in a program of their own, because the code for them is only made without errors.
        for is_right in [true, false] {
            let mut src = format!("{TYPES}fn main() {{}}\n");
            let mut wanted = Vec::new();
            for (i, (ty, reading, writing)) in types.iter().enumerate() {
                let found = if how == "parse" { reading } else { writing };
                if found.is_empty() == is_right {
                    src += &if how == "parse" { read(ty, i) } else { write(ty, i, how) };
                    wanted.extend((!is_right).then_some(*found));
                }
            }
            assert_eq!(Folder::new(&[("main.kr", &src)]).errors(), wanted, "{src}");
        }
    }
}

/// Without a type, `parse` gives a `Json`. Whoever wanted a struct has to know how to get one.
#[test]
fn a_json_where_a_struct_is_wanted() {
    let src = "import \"std/json\"
struct User { id: int }
fn save(u: User) {}
fn main() {
    let u = json.parse(\"{}\") else { return }
    print(u.id)
    save(u)
}
";
    assert_eq!(
        Folder::new(&[("main.kr", src)]).errors(),
        [
            "`std/json.Json` has no field `id` | help: use `.get(\"id\")`, or read the text into a struct: `let value: User = json.parse(text) ...`",
            "type mismatch: expected `User`, found `std/json.Json` | parameter takes `User` | expected `User`, found `std/json.Json` | help: say the type where the text is read, and it becomes that: `let value: User = json.parse(text) ...`",
        ]
    );
}

const BANK: &str = "import \"std/json\"
import \"save\"
pub struct Account {
    pub owner: str
    password: str

    pub fn new(owner: str) -> Account { return Account(owner: owner, password: str(\"secret\")) }

    pub fn json(&self) -> str { return json.stringify(self) }

    pub fn by_save(&self) -> str { return save.save(self) }
}
pub struct Open { pub id: int, pub account: Account? }
";
const SAVE: &str = "import \"std/json\"
struct Box[T] { inner: T }
pub struct Key { code: int }
pub fn key() -> Key { return Key(code: 5) }
pub struct Two { a: Key, b: Key }
pub fn two() -> Two { return Two(a: key(), b: key()) }
pub fn save[T](value: &T) -> str { return json.stringify(value) }
pub fn boxed[T](value: T) -> str {
    let b = Box(inner: value)
    return json.stringify(&b)
}
pub fn load[T](text: &str) -> T fails json.ParseError { return try json.parse(text) }
";

/// JSON shows and sets every field. So somebody on the way from the call to `json` has to be able to do that too.
#[test]
fn private_fields() {
    let program = |main: &str| {
        let main = format!("import \"std/json\"\nimport \"bank\"\nimport \"save\"\n{main}");
        Folder::new(&[("main.kr", &main), ("bank/bank.kr", BANK), ("save/save.kr", SAVE)])
    };
    let right = program(
        "struct Mine { a: int }
struct Hidden { secret: save.Key }
fn main() {
    // This file can see `secret`, and the module that writes it can see what is in there.
    print(save.save(&Hidden(secret: save.key())))
    let a = bank.Account.new(str(\"ada\"))
    print(a.json(), a.by_save())
    print(save.save(&Mine(a: 1)), save.boxed(Mine(a: 2)))
    let m: Mine = save.load(\"{\\\"a\\\": 5}\") else { return }
    print(m)
}
",
    );
    let account = "{\"owner\":\"ada\",\"password\":\"secret\"}";
    let want = format!("{{\"secret\":{{\"code\":5}}}}\n{account} {account}\n{{\"a\":1}} {{\"inner\":{{\"a\":2}}}}\nMine(a: 5)\n");
    assert_eq!(right.output("--debug"), (want, String::new()));

    let private = "| `password` is private";
    let write = format!("`bank.Account` can't be written as JSON here {private}");
    let read = format!("`bank.Account` can't be read from JSON here {private}");
    for (code, want) in [
        ("print(json.stringify(&a))", write.clone()),
        ("print(json.pretty(&[a]))", write.clone()),
        ("let o: bank.Open = json.parse(\"\") else { return }", read.clone()),
        ("print(save.save(&a))", format!("{write} | written as JSON here")),
        ("print(save.boxed(a))", format!("{write} | written as JSON here")),
        ("let o: [bank.Account] = save.load(\"\") else { return }", format!("{read} | read from JSON here")),
    ] {
        let main = format!("fn main() {{\n    let a = bank.Account.new(str(\"ada\"))\n    {code}\n}}\n");
        assert_eq!(program(&main).errors(), [want], "{code}");
    }

    // Who sees the field `secret` doesn't see what is private in there. And one error is enough for one call.
    for (code, want) in [
        ("json.stringify(&h)", "`save.Key` can't be written as JSON here | `code` is private"),
        ("json.stringify(&[Outer(h: h)])", "`save.Key` can't be written as JSON here | `code` is private"),
        ("json.stringify(&save.two())", "`save.Two` can't be written as JSON here | `a` is private"),
    ] {
        let main = format!(
            "struct Hidden {{ secret: save.Key }}\nstruct Outer {{ h: Hidden }}
fn main() {{\n    let h = Hidden(secret: save.key())\n    print({code})\n}}\n"
        );
        assert_eq!(program(&main).errors(), [want], "{code}");
    }
}

/// Each struct with a list that can't be right, and what `kraken check` says about it.
#[test]
fn wrong_lists_of_fields() {
    let written_out = "this has to be written out | help: write it like this: `return [\"id\": [Field.Name(\"user_id\")]]`";
    let nothing = |flag: &str, why: &str| format!("this `{flag}` does nothing | the field is here | {why}");
    let fields = "name: str, note: str?, on: bool, at: [int; 3], sub: Sub, other: str";
    for (list, want) in [
        ("\"nam\": []", "`User` has no field `nam` | declared here | help: did you mean `name`?".to_string()),
        ("\"note\": [], \"note\": []", "the field `note` is there twice | the first one is here".to_string()),
        ("\"name\": [Field.OmitNone]", nothing("OmitNone", "`name` is never `none`")),
        ("\"note\": [Field.OmitNone, Field.Omit]", nothing("OmitNone", "`note` is never written, because of `Omit`")),
        ("\"note\": [Field.OmitNone, Field.OmitEmpty]", nothing("OmitNone", "`OmitEmpty` leaves out `none` too")),
        ("\"on\": [Field.OmitEmpty]", nothing("OmitEmpty", "`on` is never empty")),
        ("\"at\": [Field.OmitEmpty]", nothing("OmitEmpty", "`at` is never empty")),
        ("\"sub\": [Field.OmitEmpty]", nothing("OmitEmpty", "`sub` is never empty")),
        ("\"note\": [Field.Omit, Field.Omit]", nothing("Omit", "`note` has it already")),
        ("\"note\": [Field.Name(\"a\"), Field.Name(\"b\")]", nothing("Name", "`note` has it already")),
        ("\"name\": [Field.Name(\"on\")]", "two fields of `User` have the name `on` in JSON | the other one is here".to_string()),
        (
            "\"name\": [Field.Name(\"x\")], \"on\": [Field.Name(\"x\")]",
            "two fields of `User` have the name `x` in JSON | the other one is here".to_string(),
        ),
        ("\"name\": [Field.Name(NAME)]", written_out.to_string()),
        ("NAME: []", written_out.to_string()),
        ("\"name\": none_of_them()", written_out.to_string()),
        ("\"name\": [OMIT[0]]", written_out.to_string()),
        // Every way that is right. Two fields can swap their names.
        ("\"name\": [], \"note\": [Field.Omit, Field.OmitEmpty]", String::new()),
        ("\"name\": [Field.Name(\"other\")], \"other\": [json.Field.Name(\"name\"), Field.OmitEmpty]", String::new()),
    ] {
        // One field on each line, so that each line has at most one label.
        let lines = list.replace("], \"", "],\n\"");
        let main = format!(
            "import \"std/json\"\nimport {{ Codable, Field }} from \"std/json\"
const NAME: &str = \"name\"
const OMIT: [int; 1] = [1]
fn none_of_them() -> [Field] {{ return [] }}
struct Sub {{ x: int }}
struct User {{ {fields} }}
impl Codable for User {{\n    fn fields() -> [&str: [Field]] {{\n        return [{lines}]\n    }}\n}}
fn main() {{ print(NAME, OMIT, none_of_them()) }}\n"
        );
        let mut found = Folder::new(&[("main.kr", &main)]).errors();
        // `OMIT[0]` isn't a `Field` either.
        found.retain(|error| !error.starts_with("type mismatch"));
        assert_eq!(found, Vec::from_iter((!want.is_empty()).then_some(want)), "{list}");
    }

    for (code, want) in [
        ("return same()", written_out),
        ("let all: [&str: [Field]] = [:]\n        return all", written_out),
        ("return []", "type mismatch: expected `[&str: [std/json.Field]]`, found `[_]`"),
    ] {
        let main = format!(
            "import {{ Codable, Field }} from \"std/json\"\nstruct User {{ id: int }}\nfn same() -> [&str: [Field]] {{ return [:] }}
impl Codable for User {{\n    fn fields() -> [&str: [Field]] {{\n        {code}\n    }}\n}}\nfn main() {{ print(same()) }}\n"
        );
        let found = Folder::new(&[("main.kr", &main)]).errors();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with(want), "{found:?}");
    }

    let main = "import { Codable, Field } from \"std/json\"
enum Light { Red, Green }
impl Codable for Light { fn fields() -> [&str: [Field]] { return [:] } }
impl Codable for int { fn fields() -> [&str: [Field]] { return [:] } }
fn main() {}\n";
    let want = |name: &str| format!("`{name}` has no fields that `fields` could say something about | help: only a struct can have an `impl Codable` with `fields`");
    assert_eq!(Folder::new(&[("main.kr", main)]).errors(), [want("Light"), want("int")]);
}

/// A name in `fields()` opens a private field for JSON in every module. And the function itself is only in the program
/// if something calls it.
#[test]
fn private_fields_in_the_list() {
    const USERS: &str = "import { Codable, Field } from \"std/json\"

pub struct User { pub id: int, email: str, password: str
    pub fn new(id: int) -> User { return User(id: id, email: str(\"a@b\"), password: str(\"p\")) }
}
impl Codable for User { fn fields() -> [&str: [Field]] { return [\"email\": [], \"password\": [Field.Omit]] } }

pub struct Half { a: str, b: str
    pub fn new() -> Half { return Half(a: str(\"a\"), b: str(\"b\")) }
}
impl Codable for Half { fn fields() -> [&str: [Field]] { return [\"a\": []] } }

pub struct Key { code: int
    pub fn new() -> Key { return Key(code: 5) }
}
pub struct Door { pub name: str, pub key: Key, pub open: fn() -> int }
impl Codable for Door { fn fields() -> [&str: [Field]] { return [\"key\": [Field.Omit], \"open\": [Field.Omit]] } }

pub struct Shut { pub id: int, code: int }
";
    let program = |rest: &str| {
        let main = format!("import \"std/json\"\nimport {{ Codable, Field }} from \"std/json\"\nimport \"users\"\nfn one() -> int {{ return 1 }}\n{rest}");
        Folder::new(&[("main.kr", &main), ("users/users.kr", USERS)])
    };
    let read = "let u: users.User = json.parse(\"{\\\"id\\\":4,\\\"email\\\":\\\"x\\\",\\\"password\\\":\\\"q\\\"}\") else { return }";
    let door = "users.Door(name: str(\"n\"), key: users.Key.new(), open: one)";
    let main = format!("fn main() {{\n    {read}\n    print(u, json.stringify(&users.User.new(3)), json.stringify(&{door}))\n}}\n");
    let right = program(&main);
    let want = "User(id: 4, email: \"x\", password: \"q\") {\"id\":3,\"email\":\"a@b\"} {\"name\":\"n\"}\n";
    assert_eq!(right.output("--debug"), (want.to_string(), String::new()));
    let code = |folder: &Folder| String::from_utf8(folder.kraken(&["emit-c", "main.kr"]).stdout).expect("text");
    assert!(!code(&right).contains("Kfields"));
    let calls = program(&format!("{main}fn all() -> int {{ return users.User.fields().len() as int }}\n"));
    assert!(code(&calls).contains("Kfields"));

    let open = "add `\"b\": []` to the list if everybody can see it, or `Field.Omit`";
    let not_named = "`b` is private | `fields` doesn't name `b`";
    for (code, want) in [
        ("print(json.stringify(&users.Half.new()))", format!("`users.Half` can't be written as JSON here | {not_named} | help: {open}")),
        ("let h: [users.Half] = json.parse(\"\") else { return }", format!("`users.Half` can't be read from JSON here | {not_named} | help: {open}")),
        ("let k: users.Key = json.parse(\"\") else { return }", "`users.Key` can't be read from JSON here | `code` is private".to_string()),
        (
            "let d: users.Door = json.parse(\"\") else { return }",
            "`users.Door` can't be read from JSON because of its field `open` | JSON has nothing for a `fn() -> i64`".to_string(),
        ),
    ] {
        assert_eq!(program(&format!("fn main() {{\n    {code}\n}}\n")).errors(), [want], "{code}");
    }
    // Only the module of the struct can open a field.
    let other = "impl Codable for users.Shut { fn fields() -> [&str: [Field]] { return [\"code\": [], \"id\": [Field.Name(\"x\")]] } }\nfn main() {}\n";
    let want = "field `code` of `users.Shut` is private | defined here without `pub` | help: only an `impl` in the same module can say how it is written";
    assert_eq!(program(other).errors(), [want]);
}

/// More fields than one number has bits: each one can be missing, and each one can be there twice.
#[test]
fn structs_with_many_fields() {
    const COUNT: usize = 130;
    let fields: String = (0..COUNT).map(|i| format!("    f{i}: {}\n", if i % 3 == 0 { "str" } else { "int" })).collect();
    let main = format!(
        "import \"std/json\"
struct Many {{
{fields}}}
fn text(first: int, without: int, again: int) -> str {{
    let mut out = str(\"{{\")
    for i in 0..{COUNT} {{
        let at = (i + first) % {COUNT}
        if at == without {{ continue }}
        if out.len() > 1 {{ out.push(',') }}
        out.push_str(at % 3 == 0 ? f\"\\\"f{{at}}\\\":\\\"{{at}}\\\"\" : f\"\\\"f{{at}}\\\":{{at}}\")
    }}
    if again >= 0 {{ out.push_str(again % 3 == 0 ? f\",\\\"f{{again}}\\\":\\\"\\\"\" : f\",\\\"f{{again}}\\\":0\") }}
    out.push('}}')
    return out
}}
fn read(text: &str) -> str {{
    let all: Many = json.parse(text) else err {{ return err.message.copy() }}
    return json.stringify(&all)
}}
fn main() {{
    let right = text(0, -1, -1)
    for first in 0..{COUNT} {{ assert(read(&text(first, -1, -1)) == right, f\"from {{first}}\") }}
    for i in 0..{COUNT} {{
        assert(read(&text(i * 7, i, -1)) == f\"`f{{i}}` is missing\", f\"without {{i}}\")
        assert(read(&text(i * 7, -1, i)) == f\"`f{{i}}` is there twice\", f\"{{i}} twice\")
    }}
    print(right.len())
}}
"
    );
    let folder = Folder::new(&[("main.kr", &main)]);
    assert_eq!(folder.output("--debug"), ("1299\n".to_string(), String::new()));
}

/// A stranger's text has at most 128 levels, and a program can write what it read, also inside of something else. A
/// program that makes more than 5,000 itself gets a panic with a reason, before the stack of a task is full.
#[test]
fn many_levels() {
    let program = |levels: usize| {
        format!(
            r#"import "std/json"
import "std/sync"
import {{ Sender }} from "std/sync"

struct Node {{
    a: [[int]], b: [str: [int]], c: str?, d: [[str?]], e: [int; 4], f: [int: float]?, g: [[[int]]], h: [str: str]
    i: int?, j: char?, k: f32, l: i128, m: [str: str]?
    next: Node?
    all: [Node]
}}

struct Job {{ levels: int, done: Sender[str] }}

fn node(next: Node?) -> Node {{
    return Node(a: [], b: [:], c: none, d: [], e: [1, 2, 3, 4], f: none, g: [], h: [:], i: 5, j: none, k: 1.5f32, l: 5i128, m: none, next: next, all: [])
}}

fn work(job: Job) {{
    let mut top = node(none)
    for _ in 1..job.levels {{ top = node(top) }}
    let text = json.stringify(&top)
    let last = json.parse[Node](&text) else err {{
        job.done.send(f"{{text.len()}} {{err.message}}")
        return
    }}
    job.done.send(f"{{text.len()}} {{json.stringify(&[last]).len()}}")
}}

fn main() {{
    let answers = sync.channel[str](1)
    sync.spawn1(work, Job(levels: {levels}, done: answers.sender))
    print(answers.receiver.recv() else str("no answer"))
}}
"#
        )
    };
    let run = |levels: usize, how: &str| Folder::new(&[("main.kr", &program(levels))]).output(how);
    let size = |levels: usize| 123 * levels + 4;
    let deep = "more than 128 arrays and objects inside each other";
    for (levels, how, want) in [
        // The lists in the innermost value are one level more.
        (127, "--debug", format!("{} {}\n", size(127), size(127) + 2)),
        (127, "--release", format!("{} {}\n", size(127), size(127) + 2)),
        (128, "--debug", format!("{} {deep}\n", size(128))),
        (4900, "--release", format!("{} {deep}\n", size(4900))),
    ] {
        assert_eq!(run(levels, how), (want, String::new()), "{levels} {how}");
    }
    let (out, panic) = run(5100, "--release");
    assert_eq!(out, "no answer\n");
    assert!(panic.contains("more than 5000 values inside each other can't be written as JSON"), "{panic}");
}
