//! Copies of texts that are written with `.copy()`.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, programs, text, wrong_ones};

const RUN: &str = include_str!("programs/text_copies_run.txt");

#[test]
fn copies_of_texts_give_the_right_values() {
    must_run(RUN, 5);
}

#[test]
fn a_text_needs_its_copy() {
    must_be_refused(include_str!("programs/text_copies_refused.txt"), 4);
}

#[test]
fn every_copy_is_freed_once() {
    let wrong = wrong_ones(&programs(RUN), |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (printed.lines().ne(want.iter().copied()) || blocks != 0).then(|| format!("{blocks} blocks left, printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// The map only makes the copy in `m.get_or_insert(word.copy(), 0)` if the key is new, so the function has none. It has none
/// either for a text that it gives away.
#[test]
fn a_known_key_is_not_copied() {
    let keys = ["word.copy()", "yes ? word.copy() : \"x\"", "if yes { word.copy() } else { \"x\" }", "own", "\"x\""];
    for (key, has_copy) in keys.map(|key| (key, false)).into_iter().chain([("yes ? word.copy() : f\"{yes}\"", true)]) {
        let code = format!(
            "fn count(yes: bool, word: &str, own: str, m: &mut [str: int]) {{ *m.get_or_insert({key}, 0) += 1 }}\n\n\
             fn main() {{\n    let mut m: [str: int] = [:]\n    count(true, \"a\", \"b\", &mut m)\n    count(false, \"a\", \"b\", &mut m)\n    print(m.len())\n}}\n"
        );
        let out = Source::new("known_key", &code).kraken(&["emit-c"]);
        let c = text(&out.stdout);
        let start = c.rfind("void kr_fn_count(").unwrap_or_else(|| panic!("{key}: {}", text(&out.stderr)));
        let function = c[start..].split("\n}").next().expect("the function");
        assert_eq!(function.contains("kr_str_from_view("), has_copy, "{key}: {function}");
    }
}

/// Each level once took twice as long as the one inside of it.
#[test]
fn keys_inside_of_keys_are_checked_fast() {
    let levels = 60;
    let call = (0..levels).fold("0".to_string(), |call, i| format!("*m{i}.get_or_insert(word.copy(), {call})"));
    let maps: String = (0..levels).map(|i| format!("    let mut m{i}: [str: int] = [:]\n")).collect();
    let code = format!("fn main() {{\n    let word = \"a\"\n{maps}    print({call})\n}}\n");
    let began = std::time::Instant::now();
    let out = Source::new("nested_keys", &code).kraken(&["check"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(began.elapsed().as_secs() < 20, "{:?}", began.elapsed());
}

/// `kraken lint --fix` puts in the copies that the compiler made by itself until 0.6.0. A function that only reads its
/// text takes a `&str` afterwards, and then the call needs no copy.
#[test]
fn old_programs_get_their_copies() {
    let program = |lines: &str, greet: &str| {
        format!(
            "struct User {{ name: str, nick: str? }}\n\nfn greet(name: {greet}) -> str {{ return f\"hi {{name}}\" }}\n\n\
             fn keep(name: str) -> User {{ return User(name: name, nick: none) }}\n\n\
             fn main() {{\n    let word = \"Ada\"\n    let own = str(\"Bob\")\n    let names = [str(\"x\"), str(\"y\")]\n    \
             let mut m: [str: int] = [:]\n    m[\"start\"] = 1\n    {lines}\n    print(word, own, names, m.len())\n}}\n"
        )
    };
    for (old, new) in [
        ("print(keep(word).name, keep(&own).name)", "print(keep(word.copy()).name, keep(own.copy()).name)"),
        ("print(keep(word[1..]).name)", "print(keep(word[1..].copy()).name)"),
        ("let user = User(name: word, nick: word); print(user)", "let user = User(name: word.copy(), nick: word.copy()); print(user)"),
        ("let all: [str] = [\"a\", word]; print(all)", "let all: [str] = [\"a\", word.copy()]; print(all)"),
        ("m[word] = 1; m[word] += 1", "m[word.copy()] = 1; m[word] += 1"),
        ("*m.get_or_insert(word, 0) += 1", "*m.get_or_insert(word.copy(), 0) += 1"),
        // Until 0.6.0, a map only read a key of its own type, and copied it.
        ("*m.get_or_insert(own, 0) += 1", "*m.get_or_insert(own.copy(), 0) += 1"),
        ("for _ in 0..2 { *m.get_or_insert(own, 0) += 1 }", "for _ in 0..2 { *m.get_or_insert(own.copy(), 0) += 1 }"),
        ("let p = &own; *m.get_or_insert(*p, 0) += 1", "let p = &own; *m.get_or_insert((*p).copy(), 0) += 1"),
        ("*m.get_or_insert(names[0], 0) += 1", "*m.get_or_insert(names[0].copy(), 0) += 1"),
        (
            "let part = own[..1]; *m.get_or_insert(own, 0) += 1; print(part)",
            "let part = own[..1]; *m.get_or_insert(own.copy(), 0) += 1; print(part)",
        ),
        ("let one: str = names.get(0) else \"n\"; print(one)", "let one: str = names.get(0).copy() else \"n\"; print(one)"),
        ("let one: str = names.get(0) else word; print(one)", "let one: str = (names.get(0) else word).copy(); print(one)"),
        ("let one: str = own.is_empty() ? \"n\" : word; print(one)", "let one: str = own.is_empty() ? \"n\" : word.copy(); print(one)"),
        (
            "let mut a = str(\"a\"); for t in &[&mut a] { print(keep(t).name) }",
            "let mut a = str(\"a\"); for t in &[&mut a] { print(keep(t.copy()).name) }",
        ),
        ("for name in &names { print(keep(name).name) }", "for name in &names { print(keep(name.copy()).name) }"),
    ] {
        assert_eq!(fixed(&program(old, "&str")), program(new, "&str"));
    }
    for line in ["print(greet(word), greet(&own))", "for name in &names { print(greet(name)) }"] {
        assert_eq!(fixed(&program(line, "str")), program(line, "&str"));
    }
}

/// The program after `kraken lint --fix`. It has to compile then.
fn fixed(code: &str) -> String {
    let source = Source::new("old_copies", code);
    source.kraken(&["lint", "--fix"]);
    let out = source.kraken(&["check"]);
    let after = std::fs::read_to_string(source.0.join("main.kr")).expect("the program");
    assert!(out.status.success(), "{after}: {}", text(&out.stderr));
    after
}
