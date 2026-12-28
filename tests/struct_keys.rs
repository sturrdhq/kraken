//! Structs, enums, optionals and arrays as keys of maps, and the traits with which a type says what counts of it.

mod common;

use std::fs;

use common::{Source, blocks_left, must_be_refused, must_run, programs, text, wrong_ones};

const RUN: &str = concat!(include_str!("programs/struct_keys_run.txt"), "\n", include_str!("programs/struct_keys_library_run.txt"));
/// Types with their own `impl Hashable`.
const HASHABLE: &str = include_str!("programs/hashable_run.txt");

#[test]
fn keys_made_of_others_are_found_again() {
    must_run(RUN, 19);
}

#[test]
fn the_error_says_which_field_is_no_key() {
    must_be_refused(include_str!("programs/struct_keys_refused.txt"), 17);
}

#[test]
fn the_key_function_says_what_counts() {
    must_run(HASHABLE, 8);
}

#[test]
fn the_error_says_what_is_wrong_with_a_key_function() {
    must_be_refused(include_str!("programs/hashable_refused.txt"), 22);
}

#[test]
fn a_type_says_when_two_values_are_equal() {
    must_run(include_str!("programs/equatable_run.txt"), 4);
    must_run(include_str!("programs/pointer_equality_run.txt"), 6);
}

#[test]
fn the_error_says_what_is_wrong_with_an_equals() {
    must_be_refused(include_str!("programs/equatable_refused.txt"), 10);
    must_be_refused(include_str!("programs/pointer_equality_refused.txt"), 4);
}

/// A map owns its keys, and the ones that it doesn't keep are closed as well.
#[test]
fn every_key_is_freed_once() {
    let all = [programs(RUN), programs(HASHABLE)].concat();
    let wrong = wrong_ones(&all, |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// Of two equal values that nobody can tell apart, a `Set` keeps the new one and frees the old one, which is faster in a
/// program that fills large sets again and again. For all others, `hashable_run.txt` says that the first one stays.
#[test]
fn a_set_takes_the_new_value_only_where_nobody_can_tell() {
    let swaps = |types: &str, value: &str| {
        let code = format!(
            "import {{ Set }} from \"std/collections\"\n\n{types}\n\nfn main() {{\n    let first = {value}\n    let second = {value}\n    \
             let mut set = Set.new()\n    print(set.insert(first), set.insert(second))\n}}\n"
        );
        let made = Source::new("swaps", &code).kraken(&["emit-c"]);
        assert!(made.status.success(), "{code}{}", text(&made.stderr));
        text(&made.stdout).matches("old = m->entries[slot].key;").count()
    };
    let with_key = "struct User { id: int, note: str }\n\nimpl Hashable for User { fn key(&self) -> int { return self.id } }";
    assert_eq!(swaps("", "f\"text\""), 1);
    assert_eq!(swaps("struct Two { name: str, id: int }", "Two(name: \"a\", id: 1)"), 1);
    assert_eq!(swaps("", "5"), 0, "nothing is freed");
    assert_eq!(swaps("struct Two { name: str, at: &str }", "Two(name: \"a\", at: \"b\")"), 0, "`same_place` shows it");
    assert_eq!(swaps(with_key, "User(id: 1, note: \"a\")"), 0, "the note can be another one");
    assert_eq!(swaps(&format!("{with_key}\n\nstruct Team {{ lead: User }}"), "Team(lead: User(id: 1, note: \"a\"))"), 0);
}

/// From 60 functions on, a program is compiled in several parts, and the functions of a map are only in one of them.
#[test]
fn large_programs_find_their_keys_too() {
    let more: String = (0..70).map(|i| format!("fn more{i}(n: int) -> int {{ return n * {i} + 1 }}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    sum += more{i}(sum % 7)\n")).collect();
    let more = format!("{more}\nfn all_of_them() -> int {{\n    let mut sum = 1\n{calls}    return sum\n}}\n\nfn main() {{\n");
    let is_large = |all: &str| all.replace("fn main() {\n", &format!("{more}    if all_of_them() == 0 {{ print(\"no\") }}\n"));
    must_run(&is_large(RUN), 19);
    must_run(&is_large(HASHABLE), 8);
}

/// The hash of an enum has the fields of all of its variants in the code. Enums inside each other must not multiply that.
#[test]
fn enums_inside_enums_need_little_code() {
    let one = |name: &str, inner: &str| {
        let variants: String = (0..40).map(|i| format!("    V{i}({inner}, u8)\n")).collect();
        format!("enum {name} {{\n{variants}}}\n\n")
    };
    let code = one("C", "u8") + &one("B", "C") + &one("A", "B") + "fn main() {
    let mut names: [A: str] = [:]
    for i in 0u8..200u8 {
        let c = if i % 2 == 0 { C.V1(i, 5) } else { C.V39(i, 5) }
        names[A.V7(B.V8(c, 1), i % 4)] = f\"{i}\"
    }
    print(names.len(), names[A.V7(B.V8(C.V39(101, 5), 1), 1)], names.contains(A.V7(B.V8(C.V1(101, 5), 1), 1)))
}
";
    must_run(&format!("=== nested\n{code}//> 200 101 false\n"), 0);
    let made = Source::new("nested", &code).kraken(&["emit-c"]);
    assert!(made.status.success() && made.stdout.len() < 1_500_000, "{} bytes", made.stdout.len());
}

/// Pointers can also be inside the values that are compared. Then there is no short form for the old meaning, so it is only said.
#[test]
fn older_projects_hear_about_pointers_inside_other_values() {
    let code = "struct User { id: int }

struct Node { id: int, next: &User? }

struct Own {
    next: &User

    fn equals(&self, other: &Own) -> bool { return self.next.id == other.next.id }
}

fn count(a: &Node, b: &Node, all: &[&User], one: &User, ids: &[int]) -> int {
    let mut found = 0
    if *a == *b { found += 1 }
    if a.next == b.next { found += 1 }
    if all.contains(&one) { found += 1 }
    if all.index_of(&one) != none { found += 1 }
    if all == all[..1] { found += 1 }
    if a.next == none || ids == ids[..1] || ids.contains(&5) { found += 100 }
    return found
}

fn main() {
    let ada = User(id: 1)
    let ben = User(id: 1)
    let a = Node(id: 1, next: &ada)
    let b = Node(id: 1, next: &ben)
    print(count(&a, &b, &[&ada], &ben, &[1, 2]), Own(next: &ada) == Own(next: &ben))
}
";
    let source = Source::new("inside", code);
    fs::write(source.0.join("kraken.toml"), "[package]\nname = \"inside\"\nversion = \"0.1.0\"\nentry = \"main.kr\"\nkraken = \"0.6\"\n")
        .expect("the kraken.toml");
    let said = text(&source.kraken(&["lint"]).stdout);
    assert_eq!(said.matches("= rule: pointer-equality").count(), 5, "{said}");
    for what in ["`==` compares the values behind the pointers in a `Node`", "`contains` compares the values behind the pointers in a `[&User]`"] {
        assert!(said.contains(what), "{said}");
    }
    source.kraken(&["lint", "--fix"]);
    assert_eq!(fs::read_to_string(source.0.join("main.kr")).expect("the program"), code);
    assert_eq!(text(&source.kraken(&["run"]).stdout), "5 true\n");
}

/// `==` between two pointers asked for the same place before Kraken 0.7. In a project from then, `kraken lint --fix` writes
/// what keeps this meaning. In one that names 0.7, or none, the values are what somebody wants.
#[test]
fn older_projects_get_the_new_form_for_the_same_place() {
    let code = "struct User { id: int }

fn is_it(a: &User, b: &User, name: &str, items: &[int]) -> bool {
    return a == b || !(a != b) || name == \"ada\" || items == items[..0]
}

fn main() {
    let ada = User(id: 1)
    let ben = User(id: 1)
    print(is_it(&ada, &ben, \"ben\", &[1]), &ada == &ada)
}
";
    let now = code.replace("a == b || !(a != b)", "same_place(a, b) || !!same_place(a, b)");
    let now = now.replace("&ada == &ada", "same_place(&ada, &ada)");
    for (needed, want, prints) in [("0.6", &*now, "false true\n"), ("0.7", code, "true true\n"), ("", code, "true true\n")] {
        let source = Source::new("older", code);
        let needed = if needed.is_empty() { String::new() } else { format!("kraken = \"{needed}\"\n") };
        let toml = format!("[package]\nname = \"older\"\nversion = \"0.1.0\"\nentry = \"main.kr\"\n{needed}");
        fs::write(source.0.join("kraken.toml"), toml).expect("the kraken.toml");
        let said = text(&source.kraken(&["lint"]).stdout);
        assert_eq!(said.matches("pointer-equality").count(), if want == code { 0 } else { 3 }, "{needed}{said}");
        source.kraken(&["lint", "--fix"]);
        assert_eq!(fs::read_to_string(source.0.join("main.kr")).expect("the program"), want, "{needed}");
        // This compiler can be older than the version that the project names.
        if needed != "kraken = \"0.7\"\n" {
            assert_eq!(text(&source.kraken(&["run"]).stdout), prints);
        }
    }
}
