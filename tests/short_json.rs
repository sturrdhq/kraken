//! `let answer: Json = ["ok": true, "sizes": [1, 2], "note": none]`: what stands where a `Json` is needed becomes one.

mod common;

use common::{blocks_left, must_run, programs, text, wrong_ones, Source};

const RUN: &str = include_str!("programs/short_json_run.txt");

#[test]
fn a_value_becomes_the_same_json_that_stringify_writes() {
    must_run(RUN, 20);
}

/// A text, a list or an object that is given to a `Json` closes with it, and only once.
#[test]
fn nothing_is_left_and_nothing_closes_twice() {
    let all = programs(RUN);
    let wrong = wrong_ones(&all, |_, code, want| {
        let (printed, left) = blocks_left(code);
        (left != 0 || printed.lines().ne(want.iter().copied())).then(|| format!("{left} blocks left, printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// Each mistake is there once, with all of these lines, and no message names what only the compiler writes.
#[test]
fn a_mistake_is_marked_at_its_value() {
    let all = programs(include_str!("programs/short_json_refused.txt"));
    assert!(all.len() > 30);
    let wrong = wrong_ones(&all, |name, code, want| {
        let out = Source::new(name, code).kraken(&["check"]);
        let found = text(&out.stderr);
        let is_once = found.lines().filter(|line| line.starts_with("error")).count() == 1;
        let has_all = want.iter().all(|line| found.contains(line));
        let hidden = ["json/short.kr", "_of(", "_of`", "_part", "_values", "_list", "#"].iter().any(|part| found.contains(part));
        (out.status.success() || !is_once || !has_all || hidden).then_some(found)
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// A function is nothing in JSON, so a `: Json` is no help for a map with one in it.
#[test]
fn a_map_that_is_no_json_gets_no_help_for_it() {
    let code = "import { Json } from \"std/json\"\n\nstruct Job { run: fn() -> int }\n\nfn one() -> int { return 1 }\n\n\
                fn main() {\n    let data = [\"a\": 1, \"b\": Job(run: one)]\n    print(data.len())\n}\n";
    let found = text(&Source::new("no_json", code).kraken(&["check"]).stderr);
    assert!(found.contains("expected `int`, found `Job`") && !found.contains("`Json`"), "{found}");
}

/// The code of a large value is cut into parts. What it calls still runs in the same order, and can still change what is
/// outside.
#[test]
fn a_large_value_calls_the_same_as_many_small_ones() {
    let row = |i: usize| {
        format!(
            "[\"a\": double({i}), \"b\": front(user.first(), {i}).copy(), \"c\": user.add({i}), \"d\": grow(list), \"e\": same[str](\"t\")],\n\
             [kept([\"deep\": {i}, \"none\": none]), n > {i} ? \"more\" : \"less\", list.map(|x| x * n + {i}).len(), f\"{{user.label(&word)}} {{n}}\"],\n\
             [\"moved\": str(\"{i}\"), \"tags\": user.tags.map(|t| [\"t\": t.copy(), \"w\": word.len()]), \"rest\": user.label(&word).len() + {i}]"
        )
    };
    let rows: Vec<String> = (0..40).map(row).collect();
    let pushed: Vec<String> = (0..40).flat_map(|i| row(i).split(",\n").map(|one| format!("    all.push({one})\n")).collect::<Vec<_>>()).collect();
    let arguments = "user: &mut User, list: &mut [int], word: str, n: int";
    let code = format!(
        "import {{ Json }} from \"std/json\"\n\n\
         struct User {{ name: str, tags: [str], n: int\n\n\
         \x20   fn label(&self, sign: &str) -> str {{ return f\"{{sign}}{{self.name}}\" }}\n\
         \x20   fn first(&self) -> &str {{ return &self.tags[0] }}\n\
         \x20   fn add(&mut self, by: int) -> int {{ self.n += by\n        return self.n }}\n}}\n\n\
         fn double(n: int) -> int {{ return n * 2 }}\n\n\
         fn front(a: &str, n: int) -> &str {{ return n > 3 ? a : \"few\" }}\n\n\
         fn same[T](value: T) -> T {{ return value }}\n\n\
         fn kept(data: Json) -> Json {{ return [\"in\": data] }}\n\n\
         fn grow(list: &mut [int]) -> int {{ list.push(1)\n    return list.len() as int }}\n\n\
         fn large({arguments}) -> Json {{\n    return [{},\n    [\"gone\": word]]\n}}\n\n\
         fn small({arguments}) -> Json {{\n    let mut all: [Json] = []\n{}    all.push([\"gone\": word])\n    return all\n}}\n\n\
         fn new() -> User {{ return User(name: \"Ada\", tags: [\"x\", \"yy\"], n: 0) }}\n\n\
         fn main() {{\n    let mut a = new()\n    let mut b = new()\n    let mut x = [1]\n    let mut y = [1]\n\
         \x20   let one = large(&mut a, &mut x, \"word\", 7)\n    let two = small(&mut b, &mut y, \"word\", 7)\n\
         \x20   print(one.to_text() == two.to_text(), one.to_text().len() > 5000, a.n, b.n, x.len(), y.len())\n}}\n",
        rows.join(",\n"),
        pushed.concat()
    );
    let (printed, left) = blocks_left(&code);
    assert_eq!((printed.as_str(), left), ("true true 780 780 41 41\n", 0), "{code}");
    let parts = text(&Source::new("large", &code).kraken(&["emit-c"]).stdout).matches("json__part").count();
    assert!(parts > 1, "the value isn't cut");
}

/// What closes itself still closes after the whole value, the last one first.
#[test]
fn a_large_value_closes_what_it_made_at_its_end() {
    let rows: Vec<String> = (0..120).map(|i| format!("[\"id\": {i}, \"size\": size(&Loud(n: {i}))]")).collect();
    let code = format!(
        "import {{ Json }} from \"std/json\"\n\nstruct Loud {{ n: int\n\n    auto fn close(self) {{ print(self.n) }}\n}}\n\n\
         fn size(loud: &Loud) -> int {{ return loud.n }}\n\n\
         fn main() {{\n    let all: Json = [{}]\n    print(all.to_text().len() > 1000)\n}}\n",
        rows.join(", ")
    );
    let (printed, left) = blocks_left(&code);
    let wanted: String = (0..120).rev().map(|i| format!("{i}\n")).collect();
    assert_eq!((printed, left), (wanted + "true\n", 0));
}

/// `kraken lint --fix` writes the short form. The program does the same after it, and nothing of the long form is left.
#[test]
fn the_long_form_becomes_the_short_one() {
    let old = r#"import { Json, Member, parse } from "std/json"

struct Page { title: str, more: Json, maybe: Json? }

fn page(title: str, n: int, x: float) -> Json {
    let head = Json.Object([
        Member.new("title", Json.Str(title.copy())),
        Member.new(&title, Json.Array([Json.Int(n), Json.Num(x), Json.Num(3.0), Json.Num(-0.5), Json.Null])),
        Member(name: str("quote \" here"), value: Json.Str(f"{title}: {n}")),
    ])
    return Json.Object([Member.new("head", head), Member.new("title", Json.Str(title)), Member.new("big", Json.Bool(n > 3))])
}

fn size(data: &Json) -> int {
    return when data {
        Json.Null | Json.Bool(_) { 1 }
        Json.Str(text) { text.len() as int }
        Json.Array(items) { items.len() as int * 10 }
        Json.Object(members) { members.len() as int * 100 }
        _ { 2 }
    }
}

fn names(data: &Json) {
    for member in data.as_object() else { return } {
        print(member.name, size(&member.value))
        for item in member.value.as_array() else { continue } { print("  item", size(item)) }
    }
}

fn main() {
    let made = page(str("Ada"), 5, 0.5)
    print(made.to_text(), size(&made))
    names(&made)
    let other: Json = parse("{\"a\":[1,null],\"b\":\"text\"}") else { return }
    names(&other)
    let all = Page(title: str("x"), more: Json.Array([]), maybe: Json.Null)
    print(all.more.to_text(), all.maybe == none)
    let mut list: [Json] = [Json.Object([])]
    list.push(Json.Null)
    print(Json.Array(list).to_text())
}
"#;
    let source = Source::new("long_form", old);
    let before = text(&source.kraken(&["run"]).stdout);
    let fixed = source.kraken(&["lint", "--fix"]);
    let new = std::fs::read_to_string(source.0.join("main.kr")).expect("the new program");
    assert_eq!(text(&source.kraken(&["run"]).stdout), before, "{new}");
    assert!(before.lines().count() == 10, "{before}");
    assert!(new.contains("    return when data.kind() {\n        Null | Bool(_) { 1 }\n        Str(text) { "), "{new}");
    // In `Json?`, a `none` would be no value at all. And nothing says that a `Json` is needed before `.to_text()`.
    let left: Vec<&str> = new.lines().filter(|line| line.contains("Json.") || line.contains("Member")).map(str::trim).collect();
    let stays = left.len() == 2 && left[0].contains("maybe: Json.Null") && left[1] == "print(Json.Array(list).to_text())";
    assert!(stays, "{left:?}\n{new}\n{}", text(&fixed.stdout));
}
