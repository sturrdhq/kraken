use super::*;
use crate::modules::tests::project_in;
use crate::{lexer, parser};

fn check_ok(src: &str) -> TypeRegistry {
    let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("lex failed: {e:?}"));
    let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("parse failed: {e:?}"));
    let registry = check(&prog).unwrap_or_else(|e| panic!("expected check ok, got errors: {e:?}"));
    crate::codegen_c::tests::must_compile(&prog, &registry);
    registry
}

fn check_err(src: &str, needle: &str) {
    let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("lex failed: {e:?}"));
    let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("parse failed: {e:?}"));
    let errs = check(&prog).expect_err(&format!("expected check error containing `{needle}`"));
    assert!(
        errs.iter().any(|d| d.message.contains(needle)),
        "expected error containing `{needle}`, got:\n{errs:?}"
    );
}

fn check_any_err(src: &str, label: &str) {
    let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("{label}: lex failed: {e:?}"));
    let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("{label}: parse failed: {e:?}"));
    assert!(
        check(&prog).is_err(),
        "{label}: expected check error, but program passed!"
    );
}

/// The programs in a file under `tests/programs`: name, source, and what comes after `//>`.
pub(crate) fn programs(file: &str) -> Vec<(&str, String, String)> {
    let program = |text| {
        let (name, body): (&str, &str) = str::split_once(text, '\n').expect("a name");
        let (want, code): (Vec<&str>, Vec<&str>) =
            body.trim_end().lines().partition(|l| l.starts_with("//>"));
        let line = |l: &&'_ str| l[3..].strip_prefix(' ').unwrap_or(&l[3..]).to_string();
        let want: Vec<String> = want.iter().map(line).collect();
        (name, code.join("\n"), want.join("\n"))
    };
    // Code can have a `===` too, and some files start with the first program.
    let parts = file.split("\n=== ").enumerate();
    parts.filter_map(|(i, part)| if i == 0 { part.strip_prefix("=== ") } else { Some(part) }).map(program).collect()
}

/// Every way we know to hide where a borrow comes from: through a method, a `from` that
/// leaves something out, a struct that holds an output pointer, a value stored in itself, or a
/// loop that needs many rounds to pass a borrow along.
#[test]
fn methods_and_from_refuse_unsafe_programs() {
    let mut all = programs(include_str!("../../tests/programs/methods_refused.txt"));
    all.extend(programs(include_str!("../../tests/programs/borrows_refused.txt")));
    assert!(all.len() > 340);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

fn refused(src: &str) -> Vec<Diagnostic> {
    let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("{e:?}"));
    let prog = match parser::parse(&tokens) {
        Ok(prog) => prog,
        Err(errors) => return errors,
    };
    let mut errors = check(&prog).expect_err(src);
    for error in &mut errors {
        crate::names::show_types_as_written(error, |_| (src, 0));
    }
    errors
}

#[test]
fn generics_refuse_wrong_programs() {
    let all = programs(include_str!("../../tests/programs/generics_refused.txt"));
    assert!(all.len() > 50);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

#[test]
fn missing_and_wrong_values_are_refused() {
    let all = programs(include_str!("../../tests/programs/values_refused.txt"));
    assert!(all.len() > 15);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

#[test]
fn closures_are_checked() {
    let mut all = programs(include_str!("../../tests/programs/closures_refused.txt"));
    all.extend(programs(include_str!("../../tests/programs/stored_closures_refused.txt")));
    assert!(all.len() > 76, "{}", all.len());
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want.lines().next().unwrap(), "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// A closure in `{ }` gives a value only with `return`, as a function does. Where its place takes a closure with a value and
/// one without, and something uses the call, the message shows both ways.
#[test]
fn a_closure_in_brackets_needs_a_return() {
    const NOT: &str = "this value isn't returned";
    const BOTH: &str = "this closure doesn't say whether it gives back the value of its last line";
    let head = "import \"std/os\"\nimport { spawn, Mutex } from \"std/sync\"\nfn work() -> int { return 1 }\nfn quiet() { print(1) }\nfn risky(x: int) -> int fails str { if x > 5 { fail \"big\" }; return x }\nfn each(xs: &[int], f: &fn(int)) { for x in xs { f(x) } }\nfn pick(x: int, f: &fn(int) -> int) -> int { return f(x) }\nfn main() {\n    let xs = [1, 2]\n    let c = xs.len() > 1\n    let names = Mutex.new([1])\n";
    for (name, lines, want) in [
        ("short", "print(pick(1, |x| x * 2))", ""),
        ("with return", "print(pick(1, |x| {\n        let y = x * 2\n        return y + 1\n    }))", ""),
        ("one line", "print(pick(1, |x| { x * 2 }))", NOT),
        ("two lines", "print(pick(1, |x| {\n        let y = x * 2\n        y + 1\n    }))", NOT),
        ("map", "print(xs.map(|x| {\n        let y = x * 2\n        y + 1\n    }).len())", NOT),
        ("call, a value is needed", "print(pick(1, |x| {\n        quiet()\n        work()\n    }))", NOT),
        ("nothing is needed", "each(&xs, |x| { print(x) })", ""),
        ("nothing is needed, a call with a value", "each(&xs, |x| {\n        print(x)\n        work()\n    })", ""),
        ("lock alone", "names.with_lock(|all| { all.pop() })", ""),
        ("spawn alone", "spawn(|| { work() })", ""),
        ("lock, used", "let n = names.with_lock(|all| { all.pop() })\n    print(n else 0)", BOTH),
        ("spawn, used", "let task = spawn(|| { work() })\n    print(task.wait())", BOTH),
        ("spawn, used, gives nothing", "let task = spawn(|| { quiet() })\n    task.wait()", ""),
        ("closure with a name, a call", "let f = |x: int| {\n        print(x)\n        work()\n    }\n    print(f(1))", BOTH),
        ("closure with a name, a sum", "let f = |x: int| {\n        print(x)\n        x + 1\n    }\n    print(f(1))", NOT),
        ("if with values", "print(pick(1, |x| {\n        print(x)\n        if x > 1 { 1 } else { 2 }\n    }))", NOT),
        ("if, one arm returns", "print(pick(1, |x| {\n        print(x)\n        if x > 1 { return 1 } else { 2 }\n    }))", NOT),
        ("else if, one arm returns", "print(pick(1, |x| {\n        print(x)\n        if x > 3 { 3 } else if x > 1 { return 1 } else { 2 }\n    }))", NOT),
        ("when with values", "print(pick(1, |x| {\n        print(x)\n        when x {\n            1 { 5 }\n            _ { 6 }\n        }\n    }))", NOT),
        ("if without { } of the closure", "print(pick(1, |x| if x == 1 {\n        let a = 5\n        a + 1\n    } else { 0 }))", ""),
        ("error not handled", "print(pick(1, |x| {\n        print(x)\n        risky(x)\n    }))", "unhandled error from `risky`"),
        ("fail and value", "let f = |x: int| {\n        if x > 1 { fail \"big\" }\n        x + 1\n    }\n    print(f(1) else 0)", NOT),
        ("panic at the end", "print(pick(1, |x| {\n        print(x)\n        os.exit(1)\n    }))", ""),
        ("return, then panic", "print(pick(1, |x| {\n        if x > 0 { return 5 }\n        os.exit(1)\n    }))", ""),
        ("return, then nothing", "print(pick(1, |x| {\n        if x > 0 { return 5 }\n        print(x)\n    }))", "this closure has to give a `int`"),
        ("nested, inner one", "print(pick(1, |x| {\n        return pick(x, |y| {\n            print(y)\n            y + 1\n        })\n    }))", NOT),
        ("nested, both", "print(pick(1, |x| {\n        print(x)\n        pick(x, |y| {\n            print(y)\n            y + 1\n        })\n    }))", NOT),
        ("empty", "spawn(|| {})", ""),
        ("comment before the value", "print(pick(1, |x| {\n        print(x)\n        // the next one\n        x + 1\n    }))", NOT),
        ("line break inside", "print(pick(1, |x| {\n        print(x)\n        x +\n            1\n    }))", NOT),
    ] {
        let project = project_in(&format!("--- main.kr\n{head}    {lines}\n    print(c)\n}}\n"));
        let found: Vec<String> = project.check().2.into_iter().map(|error| error.message).collect();
        match want {
            "" => assert_eq!(found, Vec::<String>::new(), "{name}"),
            _ => assert!(!found.is_empty() && found.iter().all(|message| message == want), "{name}: {found:?}"),
        }
    }
}

#[test]
fn a_closure_that_cannot_fail_makes_a_call_that_cannot_fail() {
    let all = programs(include_str!("../../tests/programs/closure_errors_refused.txt"));
    assert!(all.len() > 25);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

#[test]
fn list_functions_are_checked() {
    let all = programs(include_str!("../../tests/programs/list_functions_refused.txt"));
    assert!(all.len() > 25);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// Nothing says that `f` stores something in its first parameter, so no form of a closure can do that. Without braces, the
/// body once had the same place as its only statement, and the checker took one for the other.
#[test]
fn no_closure_stores_in_a_parameter() {
    let forms = [
        "|l, s| STORE",
        "|l, s| (STORE)",
        "|l, s| { STORE }",
        "|l, s| if n > 0 { STORE }",
        "|l, s| if n > 9 { print(s) } else { STORE }",
        "|l, s| if let _ = maybe { STORE }",
        "|l, s| when n {\n        1 { STORE }\n        _ {}\n    }",
        "|l, s| call(|| STORE)",
        "|l, s| call(|| { STORE })",
        "|l, s| {\n        for _ in 0..2 { STORE }\n    }",
        "|l, s| {\n        if n > 0 { STORE }\n        print(s)\n    }",
    ];
    let stores = ["l.names.push(VALUE)", "l.names.insert(0, VALUE)", "add(&mut l.names, VALUE)", "l.first = VALUE", "l.by[1] = VALUE"];
    for form in forms {
        for store in stores {
            // `(l.first = s)` isn't an expression.
            if form.contains("(STORE)") && store.contains(" = ") {
                continue;
            }
            for value in ["s", "same(s)", "&outside", "view"] {
                let closure = form.replace("STORE", &store.replace("VALUE", value));
                let src = format!(
                    "struct Names {{ names: [&str], first: &str, by: [int: &str] }}\n\n\
                     fn add(l: &mut [&str] from s, s: &str) {{ l.push(s) }}\n\n\
                     fn same(s: &str) -> &str {{ return s }}\n\n\
                     fn call(f: &mut fn()) {{ f() }}\n\n\
                     fn fill(f: &fn(&mut Names, &str)) {{\n    let mut l = Names(names: [], first: \"\", by: [:])\n    \
                     f(&mut l, \"a\")\n    print(l.first)\n}}\n\n\
                     fn main() {{\n    let n = 1\n    let maybe: int? = 1\n    let outside = str(\"b\")\n    \
                     let view: &str = &outside\n    fill({closure})\n    print(n, maybe, view)\n}}\n"
                );
                let errs = refused(&src);
                assert!(errs.iter().all(|e| e.code == Some("closure-stores")), "{closure}: {errs:?}");
            }
        }
    }
}

/// Leaving a closure doesn't leave what is around it. A `return` in there was once taken for the end of the loop outside, and
/// then the closure could change the list that the loop goes over.
#[test]
fn a_closure_changes_nothing_that_is_still_used_around_it() {
    let around = [
        ("for w in words { DO }", "words.clear()"),
        ("for w in &words { DO }", "words.push(\"b\")"),
        ("for i, w in words { DO }", "words = []"),
        ("for part in text.split(\"b\") { DO }", "text = str(\"\")"),
        ("for w in words { while n < 3 { DO } }", "words.clear()"),
        ("for w in words {\n        for _ in 0..2 { DO }\n    }", "words.clear()"),
        ("for w in words {\n        if n > 0 { DO }\n    }", "words.clear()"),
        ("for w in words {\n        when n {\n            1 { DO }\n            _ {}\n        }\n    }", "words.clear()"),
        ("for w in words {\n        DO\n        continue\n    }", "words.clear()"),
        ("if let word = &maybe {\n        DO\n        print(word)\n    }", "maybe = none"),
        ("when &shape {\n        Named(name) {\n            DO\n            print(name)\n        }\n        Dot {}\n    }", "shape = Shape.Dot"),
        ("let first = &words[0]\n    while n < 3 {\n        DO\n        print(first)\n    }", "words.clear()"),
        ("let mut last: &str = \"\"\n    while n < 3 {\n        print(last)\n        last = &words[0]\n        DO\n    }", "words.clear()"),
        ("for w in words { call(|| { DO }) }", "words.clear()"),
    ];
    let leave = [
        "call(|| { CHANGE })",
        "call(|| {\n CHANGE\n return\n })",
        "call(|| {\n if n > 0 {\n CHANGE\n return\n }\n print(n)\n })",
        "call(|| {\n if n > 5 { return }\n CHANGE\n })",
        "call(|| {\n for _ in 0..2 {\n CHANGE\n return\n }\n })",
        "call(|| {\n for _ in 0..2 {\n CHANGE\n break\n }\n })",
        "call(|| {\n CHANGE\n let m = none_yet() else { return }\n print(m)\n })",
        "can_fail(|| {\n CHANGE\n fail \"x\"\n })",
        "can_fail(|| {\n CHANGE\n try check()\n return\n })",
        "can_fail(|| {\n CHANGE\n if n > 0 { fail \"x\" }\n try check()\n })",
    ];
    for (outside, change) in around {
        for form in leave {
            let body = outside.replace("DO", &form.replace("CHANGE", change));
            let src = format!(
                "enum Shape {{ Named(name: str), Dot }}\n\n\
                 fn call(f: &mut fn()) {{ f() }}\n\n\
                 fn can_fail(f: &mut fn() fails str) {{ f() else {{ return }} }}\n\n\
                 fn check() fails str {{ return }}\n\n\
                 fn none_yet() -> int? {{ return none }}\n\n\
                 fn main() {{\n    let mut words = [str(\"a\"), str(\"b\")]\n    let mut text = str(\"abc\")\n    \
                 let mut maybe: str? = str(\"c\")\n    let mut shape = Shape.Named(str(\"d\"))\n    let n = 1\n    \
                 {body}\n    print(words, text, maybe, n)\n    shape = Shape.Dot\n}}\n"
            );
            let errs = refused(&src);
            assert!(errs.iter().all(|e| e.code == Some("borrow-conflict")), "{body}: {errs:?}");
        }
    }
}

#[test]
fn functions_used_as_values_are_checked() {
    let all = programs(include_str!("../../tests/programs/functions_refused.txt"));
    assert!(all.len() > 46);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// Values that a function moves out of a `&mut` parameter don't lock it, and can't point into it.
#[test]
fn values_moved_out_are_checked() {
    let all = programs(include_str!("../../tests/programs/taken_refused.txt"));
    assert!(all.len() > 20);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// A struct with pointers can't store one behind the other after a function moved it to another place either.
#[test]
fn moved_structs_are_checked() {
    let all = programs(include_str!("../../tests/programs/moved_refused.txt"));
    assert!(all.len() > 15);
    for (name, src, want) in all {
        // Each call that could store it has an error of its own.
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

/// A call that gets two pointers into separate parts of one value can't store one part in the other.
#[test]
fn pointers_to_parts_of_one_value_are_checked() {
    let all = programs(include_str!("../../tests/programs/parts_refused.txt"));
    assert!(all.len() > 95);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

/// The methods of text that are written in C follow the rules for declared functions.
#[test]
fn text_methods_are_checked() {
    let all = programs(include_str!("../../tests/programs/text_refused.txt"));
    assert!(all.len() > 50);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// Moving a field out of a struct, and using what is left of it.
#[test]
fn moved_fields_are_checked() {
    let all = programs(include_str!("../../tests/programs/fields_refused.txt"));
    assert!(all.len() > 50);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

/// Each field has its own pointers, but a pointer can move from one field to another in many ways.
#[test]
fn pointers_that_move_between_fields_are_checked() {
    let all = programs(include_str!("../../tests/programs/pointer_fields_refused.txt"));
    assert!(all.len() > 65);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// A pointer that goes through a `&mut` in some other value keeps this value as it is, and one that was only held there doesn't.
#[test]
fn the_way_to_a_kept_pointer_stays_as_it_is() {
    let all = programs(include_str!("../../tests/programs/view_locks_refused.txt"));
    assert!(all.len() > 50, "{}", all.len());
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

/// A function stores a `&` that was made out of a `&mut` in a list, a map, an optional or an enum.
#[test]
fn stored_views_lock_the_way_to_their_data() {
    let all = programs(include_str!("../../tests/programs/stored_views_refused.txt"));
    assert!(all.len() > 90, "{}", all.len());
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

/// A function can turn a pointer into one to a part of the same data. A field of that part can have the name of a field of
/// the whole, and in a tree the part has the same type.
#[test]
fn a_call_can_make_a_pointer_to_a_part() {
    let all = programs(include_str!("../../tests/programs/pointers_to_parts_refused.txt"));
    assert!(all.len() > 31, "{}", all.len());
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

/// A function that stores a pointer where it can't is no reason to leave out a mistake in another one.
#[test]
fn a_wrong_store_hides_no_other_mistake() {
    let src = r#"struct F { list: &mut [&str], text: &mut str }

struct Own { items: [int], view: &[int] }

fn change(f: &mut F from t, t: &mut str) { f.text = t }

fn wrong(o: &mut Own) { o.view = &o.items }

fn main() {
    let mut s = str("some text")
    let mut other = str("other text")
    let mut out: [&str] = []
    if true {
        let mut f = F(list: &mut out, text: &mut s)
        change(&mut f, &mut other)
    }
    s.push_str(" that grows")
    print(out.len())
}
"#;
    let mut found: Vec<String> = refused(src).into_iter().map(|d| d.message).collect();
    found.sort();
    assert_eq!(found, ["cannot mutably borrow `s` while it is borrowed", "cannot store a borrow of `o` into `o` itself"]);
}

/// The variables of a block are gone when it ends, and what a pointer from there leads to stays locked.
#[test]
fn pointers_that_leave_a_block_forget_its_variables() {
    let all = programs(include_str!("../../tests/programs/branch_values_refused.txt"));
    assert!(all.len() > 9, "{}", all.len());
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

/// Something that may not have run, and pointers made after their target was checked.
#[test]
fn parts_that_run_sometimes_or_later_are_checked() {
    let all = programs(include_str!("../../tests/programs/order_refused.txt"));
    assert!(all.len() > 109);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

#[test]
fn only_a_text_in_quotes_becomes_a_str() {
    let all = programs(include_str!("../../tests/programs/quoted_refused.txt"));
    assert!(all.len() > 10);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

#[test]
fn if_with_a_variable_is_checked() {
    let all = programs(include_str!("../../tests/programs/if_let_refused.txt"));
    assert!(all.len() > 14);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

#[test]
fn arms_with_several_values_and_pointers_to_optionals_are_checked() {
    let all = programs(include_str!("../../tests/programs/patterns_refused.txt"));
    let pointers = programs(include_str!("../../tests/programs/optional_refused.txt"));
    assert!(all.len() > 11 && pointers.len() > 7);
    for (name, src, want) in all.into_iter().chain(pointers) {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

#[test]
fn letters_where_they_do_not_fit_are_refused() {
    let all = programs(include_str!("../../tests/programs/letters_refused.txt"));
    assert!(all.len() > 27);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

#[test]
fn bytes_and_text_that_do_not_fit_are_refused() {
    let all = programs(include_str!("../../tests/programs/bytes_text_refused.txt"));
    assert!(all.len() > 31);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

#[test]
fn ranges_that_cannot_be_right_are_refused() {
    let all = programs(include_str!("../../tests/programs/ranges_refused.txt"));
    assert!(all.len() > 34);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

#[test]
fn blocks_after_else_that_go_on_are_checked() {
    let all = programs(include_str!("../../tests/programs/else_refused.txt"));
    assert!(all.len() > 39);
    for (name, src, want) in all {
        assert_eq!(refused(&src)[0].message, want, "{name}:\n{src}");
    }
}

#[test]
fn changes_to_lists_and_places_are_checked() {
    let all = programs(include_str!("../../tests/programs/lists_refused.txt"));
    assert!(all.len() > 73);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// `view(&a)[grow(&mut a)]`: the object is worked out first, and no variable holds it. What it points
/// at must stay as it is until the index or the arguments are ready too.
#[test]
fn an_index_or_argument_cannot_change_what_the_object_points_at() {
    const PRE: &str = r#"
        fn grow(s: &mut str) -> usize { *s = str("zz"); return 0 }
        fn gkey(s: &mut str) -> str { *s = str("zz"); return str("k") }
        struct T { v: &str, l: [&str], p: &str, n: [T2] }
        struct T2 { v: &str }
        fn view(s: &str) -> &str { return s }
        fn views(s: &str) -> [&str] { return [s, s] }
        fn arr(s: &str) -> [&str; 2] { return [s, s] }
        fn nest(s: &str) -> [[&str]] { return [[s, s]] }
        fn map(s: &str) -> [str: &str] { let mut m: [str: &str] = [:]; m[str("k")] = s; return m }
        fn mk(s: &str) -> T { return T(v: s, l: [s], p: s, n: [T2(v: s)]) }
        fn some(s: &str) -> &str? { return s }
        struct W { v: &str, n: int
            fn cut(&self, to: usize) -> &str { return self.v[0..to] }
            fn eat(self, to: usize) -> &str { return self.v[0..to] }
        }
        struct WW { w: W, ws: [W] }
        fn w(s: &str) -> W { return W(v: s, n: 1) }
        fn ww(s: &str) -> WW { return WW(w: W(v: s, n: 1), ws: [W(v: s, n: 1)]) }
        fn pt(t: &WW) -> &WW { return t }
        fn ptw(t: &W) -> &W { return t }
        fn pl(l: &[&str]) -> &[&str] { return l }
        fn ps(s: &&str) -> &&str { return s }
        fn cut(s: &str, to: usize) -> &str from s { return s[0..to] }
        fn cut2(to: usize, s: &str) -> &str from s { return s[0..to] }
    "#;
    for (first, expr) in [
        ("", "view(&a).slice(0, grow(&mut a) + 20) else \"none\""),
        ("", "view(&a)[0..grow(&mut a) + 20]"),
        ("", "view(&a).trim().slice(0, grow(&mut a) + 20) else \"none\""),
        ("", "mk(&a).v.slice(0, grow(&mut a) + 20) else \"none\""),
        ("", "mk(&a).v[0..grow(&mut a) + 20]"),
        ("", "views(&a)[grow(&mut a)]"),
        ("", "arr(&a)[grow(&mut a)]"),
        ("", "nest(&a)[grow(&mut a)][0]"),
        ("", "nest(&a)[0][grow(&mut a)]"),
        ("", "map(&a)[&gkey(&mut a)]"),
        ("", "mk(&a).l[grow(&mut a)]"),
        ("", "mk(&a).n[grow(&mut a)].v"),
        ("", "view(&a).lines()[grow(&mut a)]"),
        ("", "[view(&a), view(&a)][grow(&mut a)]"),
        ("", "(some(&a) else \"x\").slice(0, grow(&mut a) + 20) else \"none\""),
        ("", "(some(&a) else \"x\")[0..grow(&mut a) + 20]"),
        ("", "(a.len() > 0 ? view(&a) : \"x\")[0..grow(&mut a) + 20]"),
        ("", "(&a)[0..grow(&mut a) + 20]"),
        ("", "(&a).slice(0, grow(&mut a) + 20) else \"none\""),
        ("", "w(&a).cut(grow(&mut a) + 20)"),
        ("", "w(&a).eat(grow(&mut a) + 20)"),
        ("", "ww(&a).w.cut(grow(&mut a) + 20)"),
        ("", "ww(&a).ws[0].cut(grow(&mut a) + 20)"),
        ("", "ww(&a).ws[grow(&mut a)].cut(20)"),
        ("", "ww(&a).ws[grow(&mut a)].v[0..20]"),
        ("", "cut(view(&a), grow(&mut a) + 20)"),
        ("let t = ww(&a)", "t.w.v[0..grow(&mut a) + 20]"),
        ("let t = ww(&a)", "pt(&t).w.v[0..grow(&mut a) + 20]"),
        ("let t = ww(&a)", "pt(&t).ws[grow(&mut a)].v"),
        ("let t = ww(&a)", "pt(&t).w.cut(grow(&mut a) + 20)"),
        ("let t = ww(&a)", "ptw(&pt(&t).w).v.slice(0, grow(&mut a) + 20) else \"none\""),
        ("let l = views(&a)", "pl(&l)[grow(&mut a)]"),
        ("let l = views(&a)", "pl(&l).get(grow(&mut a)) else { return }"),
        ("let l = views(&a)", "l[grow(&mut a)]"),
        ("let mut l = views(&a)", "(l.pop() else \"x\")[0..grow(&mut a) + 20]"),
        ("let v = view(&a)", "ps(&v)[0..grow(&mut a) + 20]"),
        ("let t = ww(&a)", "(&t).w.v[0..grow(&mut a) + 20]"),
        ("", "view(&a) == cut2(grow(&mut a), \"abc\")"),
        ("", "W(v: view(&a), n: grow(&mut a) as int).v"),
        ("", "[view(&a), cut2(grow(&mut a), \"abc\")][0]"),
        ("", "f\"{view(&a)} {grow(&mut a)}\""),
    ] {
        let main = format!("fn main() {{\n    let mut a = str(\"abcdefghijklmnopqrstuvwxyz\")\n    {first}\n    let x = {expr}\n}}");
        let errs = refused(&format!("{PRE}{main}"));
        let is_borrow = |e: &Diagnostic| {
            e.message.starts_with("cannot mutably borrow `a` while")
                || e.message.starts_with("cannot borrow `a` more than once")
        };
        assert!(errs.iter().any(is_borrow), "{expr}: {errs:?}");
    }
}

/// `xs[1..3]`, `xs.slice(1, 3)`, and a fixed array where a `&[T]` is wanted.
#[test]
fn parts_of_lists_are_checked() {
    let all = programs(include_str!("../../tests/programs/slices_refused.txt"));
    assert!(all.len() > 85);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// Without the order of the bytes, the help names both functions. With the order and another mistake, only the right one.
#[test]
fn the_help_names_both_orders_of_bytes() {
    for (call, want) in [
        ("read_u32(0)", "did you mean `read_u32_le` or `read_u32_be`?"),
        ("write_u16(0, 1)", "did you mean `write_u16_le` or `write_u16_be`?"),
        ("rad_u32_le(0)", "did you mean `read_u32_le`?"),
    ] {
        for data in ["[u8]", "[u8; 4]"] {
            let errs = refused(&format!("fn main() {{\n    let mut data: {data} = [1, 2, 3, 4]\n    data.{call}\n}}\n"));
            assert_eq!(errs[0].help.as_deref(), Some(want), "{call} of {data}: {errs:?}");
        }
    }
}

/// `text.bytes()` points into the text, also behind other pointers. And `xs.extend(&ys)` only reads `ys`.
#[test]
fn bytes_of_texts_are_checked() {
    let all = programs(include_str!("../../tests/programs/bytes_refused.txt"));
    assert!(all.len() > 60);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// Rewrites a program so that it uses the bytes of texts where it had a `&str`, and checks it. `None` if
/// adding `.bytes()` where a `&[u8]` is missing isn't enough for that.
fn with_bytes(src: &str) -> Option<(String, Vec<Diagnostic>)> {
    let mut src = src.replace("&str", "&[u8]");
    // Every round adds one.
    for _ in 0..40 {
        let tokens = lexer::lex(&src).ok()?;
        let errs = check(&parser::parse(&tokens).ok()?).err().unwrap_or_default();
        // An error about borrowing never names the type.
        let Some(wrong) = errs.iter().find(|d| d.message.contains("[u8]")) else {
            return src.contains(".bytes()").then_some((src, errs));
        };
        let found = wrong.message.strip_prefix("type mismatch: expected `&[u8]")?.trim_start_matches('?');
        if !["`, found `str`", "`, found `&str`", "`, found `&mut str`"].contains(&found) {
            return None;
        }
        let (start, end) = (wrong.span.start, wrong.span.end);
        let text = &src[start..end];
        let text = text.strip_prefix("&*").or(text.strip_prefix('&')).unwrap_or(text);
        src = format!("{}({text}).bytes(){}", &src[..start], &src[end..]);
    }
    None
}

/// Rewrites a program so that its texts are bytes, and a `&str` points into them with `.text()`, and checks it. `None` if
/// adding that where a `&str` is missing isn't enough.
fn with_text(src: &str) -> Option<(String, Vec<Diagnostic>)> {
    let mut out = String::new();
    let mut rest = src;
    // `str(x)` becomes `str(x).bytes().copy()`, and the type `str` becomes `[u8]`. A `&str` stays.
    while let Some(at) = rest.find("str") {
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let (before, after) = (&rest[..at], &rest[at + 3..]);
        out.push_str(before);
        rest = after;
        if before.ends_with(|c: char| is_word(c) || c == '&' || c == '"') || after.starts_with(|c: char| is_word(c) || c == '.') {
            out.push_str("str");
        } else if after.starts_with('(') {
            let mut open = 0;
            let end = after.find(|c| {
                open += i32::from(c == '(') - i32::from(c == ')');
                open == 0
            })?;
            out.push_str(&format!("str{}.bytes().copy()", &after[..=end]));
            rest = &after[end + 1..];
        } else {
            out.push_str("[u8]");
        }
    }
    let mut src = out + rest;
    // Every round adds one.
    for _ in 0..40 {
        let tokens = lexer::lex(&src).ok()?;
        let errs = check(&parser::parse(&tokens).ok()?).err().unwrap_or_default();
        // An error about borrowing never names the type.
        let Some(wrong) = errs.iter().find(|d| d.message.contains("u8")) else {
            return src.contains(".text()").then_some((src, errs));
        };
        let found = wrong.message.strip_prefix("type mismatch: expected `&str")?.trim_start_matches('?');
        if !["`, found `[u8]`", "`, found `&[u8]`", "`, found `&mut [u8]`"].contains(&found) {
            return None;
        }
        let (start, end) = (wrong.span.start, wrong.span.end);
        let bytes = &src[start..end];
        let bytes = bytes.strip_prefix("&*").or(bytes.strip_prefix('&')).unwrap_or(bytes);
        src = format!("{}(({bytes}).text() else \"\"){}", &src[..start], &src[end..]);
    }
    None
}

/// Programs that are refused, and ones that are fine. In most of them, a `&str` points into a `str`.
fn programs_with_texts() -> ([&'static str; 18], [&'static str; 12]) {
    let refused = [
        include_str!("../../tests/programs/borrows_refused.txt"),
        include_str!("../../tests/programs/closing_refused.txt"),
        include_str!("../../tests/programs/closures_refused.txt"),
        include_str!("../../tests/programs/list_functions_refused.txt"),
        include_str!("../../tests/programs/fields_refused.txt"),
        include_str!("../../tests/programs/functions_refused.txt"),
        include_str!("../../tests/programs/generics_refused.txt"),
        include_str!("../../tests/programs/lists_refused.txt"),
        include_str!("../../tests/programs/loops_refused.txt"),
        include_str!("../../tests/programs/methods_refused.txt"),
        include_str!("../../tests/programs/order_refused.txt"),
        include_str!("../../tests/programs/parts_refused.txt"),
        include_str!("../../tests/programs/pointer_fields_refused.txt"),
        include_str!("../../tests/programs/slices_refused.txt"),
        include_str!("../../tests/programs/stored_closures_refused.txt"),
        include_str!("../../tests/programs/closure_errors_refused.txt"),
        include_str!("../../tests/programs/taken_refused.txt"),
        include_str!("../../tests/programs/moved_refused.txt"),
    ];
    let fine = [
        include_str!("../../tests/programs/closing_run.txt"),
        include_str!("../../tests/programs/fields_run.txt"),
        include_str!("../../tests/programs/functions_run.txt"),
        include_str!("../../tests/programs/generics_run.txt"),
        include_str!("../../tests/programs/lists_run.txt"),
        include_str!("../../tests/programs/loops_run.txt"),
        include_str!("../../tests/programs/methods_run.txt"),
        include_str!("../../tests/programs/order_run.txt"),
        include_str!("../../tests/programs/parts_run.txt"),
        include_str!("../../tests/programs/pointer_fields_run.txt"),
        include_str!("../../tests/programs/taken_run.txt"),
        include_str!("../../tests/programs/moved_run.txt"),
    ];
    (refused, fine)
}

/// The name of a program, its new source, the messages that its file wants, and what the checker says to the new one.
type Translated = (&'static str, String, String, Vec<Diagnostic>);

/// Another form of a program and what the checker says to it, or `None` if there is no such form.
type OtherForm = fn(&str) -> Option<(String, Vec<Diagnostic>)>;

fn translated(files: &[&'static str], with: OtherForm) -> Vec<Translated> {
    let all = files.iter().flat_map(|file| programs(file)).filter(|(_, src, _)| src.contains("&str"));
    all.filter_map(|(name, src, want)| with(&src).map(|(src, errs)| (name, src, want, errs))).collect()
}

/// The bytes of a text are a pointer into it, just like a `&str`. So a program that is refused with a `&str`
/// must also be refused with a `&[u8]`, and one that is fine must stay fine.
#[test]
fn bytes_follow_the_rules_of_text() {
    let (refused, fine) = programs_with_texts();
    let refused = translated(&refused, with_bytes);
    assert!(refused.len() > 300, "{}", refused.len());
    for (name, src, _, errs) in refused {
        assert!(!errs.is_empty(), "{name}: this program must be refused:\n{src}");
    }
    let fine = translated(&fine, with_bytes);
    assert!(fine.len() > 80, "{}", fine.len());
    for (name, src, _, errs) in fine {
        assert!(errs.is_empty(), "{name}: {errs:?}\n{src}");
    }
}

/// The other way round: a `&str` from `bytes.text()` is a pointer into the bytes, with the same rules.
#[test]
fn text_of_bytes_follows_the_rules_of_text() {
    let (refused, fine) = programs_with_texts();
    let mut refused = translated(&refused, with_text);
    // `.text()` repairs a `str` where a `&str` belongs.
    refused.retain(|(_, _, want, _)| !want.starts_with("type mismatch"));
    assert!(refused.len() > 400, "{}", refused.len());
    for (name, src, _, errs) in refused {
        assert!(!errs.is_empty(), "{name}: this program must be refused:\n{src}");
    }
    let fine = translated(&fine, with_text);
    assert!(fine.len() > 80, "{}", fine.len());
    for (name, src, _, errs) in fine {
        assert!(errs.is_empty(), "{name}: {errs:?}\n{src}");
    }
}

/// Loops over maps, text and types with their own `next`.
#[test]
fn loops_are_checked() {
    let all = programs(include_str!("../../tests/programs/loops_refused.txt"));
    assert!(all.len() > 35);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// The help shows the loop as the program has it, and not the variable that the compiler adds.
#[test]
fn a_loop_over_something_that_is_gone_shows_what_to_write() {
    let walk = "struct Walk { of: &[int]\n fn next(&mut self) -> int? { return none } }\nfn walk(of: &[int]) -> Walk { return Walk(of: of) }\nfn make() -> [int] { return [1, 2] }";
    for names in ["x", "i, x"] {
        let errs = refused(&format!("{walk}\nfn main() {{ for {names} in walk(&make()) {{ print(x) }} }}"));
        let want = format!("keep the value in a variable first:\nlet list = make()\nfor {names} in walk(&list) {{ .. }}");
        assert_eq!(errs[0].help.as_deref(), Some(&want[..]), "{errs:?}");
        assert!(errs[0].notes.is_empty() && errs.len() == 1, "{errs:?}");
    }
}

/// These have no error with other names for the fields, so they aren't among the programs where a test gives everything
/// another name.
#[test]
fn an_iterator_with_keys_has_no_numbers() {
    let entry = "struct Entry { key: str, value: int }\nstruct Count { i: int\n fn next(&mut self) -> Entry? { return none } }";
    let of_any = "struct Entry[K, V] { key: K, value: V }\nstruct Count[K, V] { all: [Entry[K, V]]\n fn next(&mut self) -> &Entry[K, V]? { return self.all.get(0) } }";
    for (src, item) in [
        (format!("{entry}\nfn main() {{ for k, v in Count(i: 0) {{ print(k, v) }} }}"), "Entry"),
        (
            format!("{of_any}\nfn show[K, V](all: Count[K, V]) {{ for k, v in all {{}} }}\nfn main() {{ show(Count(all: [Entry(key: 1, value: 2)])) }}"),
            "&Entry[K, V]",
        ),
    ] {
        let errs = refused(&src);
        assert_eq!(errs[0].message, format!("each round gives one `{item}`, with a `key` and a `value`"));
        assert_eq!(errs.len(), 1, "{errs:?}");
    }
}

#[test]
fn equals_is_checked() {
    let all = programs(include_str!("../../tests/programs/equality_refused.txt"));
    assert!(all.len() > 8);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// Closing is a use of the value, at the end of its block. These programs break something then: they
/// use data that is gone, or data that closing can change.
#[test]
fn closing_is_checked_as_a_use() {
    let all = programs(include_str!("../../tests/programs/closing_refused.txt"));
    assert!(all.len() > 62);
    for (name, src, want) in all {
        let errs = refused(&src);
        assert_eq!(errs[0].message, want, "{name}:\n{src}");
        assert_eq!(errs.len(), 1, "{name}: one mistake, one error: {errs:?}");
    }
}

/// A mistake that depends on the type points at the generic code, and says which call led there.
#[test]
fn errors_in_a_version_name_the_type_and_the_call() {
    let src = "fn less[T](a: &T, b: &T) -> bool { return *a < *b }
fn outer[T](a: &T) -> bool { return less(a, a) }
struct User { age: int }
fn main() {
    let u = User(age: 1)
    print(outer(&1), outer(&u), outer(&u))
}";
    let errs = refused(src);
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!(errs[0].message, "cannot compare `User` and `User` with `<`");
    assert_eq!(&src[errs[0].span.start..errs[0].span.end], "*a < *b");
    assert_eq!(errs[0].notes, ["in `less[User]` (`T` is `User`)"]);
    assert_eq!(errs[0].origin.map(|o| &src[o.start..o.end]), Some("outer"));
}

/// Unused generic code is checked too, but only for mistakes that are wrong for every type.
#[test]
fn unused_generic_code_only_shows_certain_mistakes() {
    check_ok(
        "fn f[T](a: T, b: &T) -> bool { let c = a + a; return c > *b && a.age == 3 && a.name() == T.max }
fn g[T](xs: T) -> int { for x in xs { print(x) }; return 1 as T }
fn main() {}",
    );
}

/// `r` and `s` hold pointers of two types. A `&A` has no field `a` that is an `A`, so the paths of
/// what they borrow can't get longer in every round.
#[test]
fn borrow_paths_stay_short_in_loops() {
    let step = |to: &str, from: &str| {
        let one = |x: &str| format!("if i % 2 == 0 {{ let t = {from}.p; {to}.q = &t.{x} }}\n");
        one("a") + &one("b")
    };
    let body = step("r", "s") + &step("s", "r");
    let src = format!(
        "struct A {{ a: int, b: int }}
struct B {{ a: A, b: A }}
struct C {{ a: B, b: B }}
struct R {{ p: &B, q: &A }}
fn f(c: &C, n: int) {{
    let mut r = R(p: &c.a, q: &c.a.a)
    let mut s = R(p: &c.b, q: &c.b.b)
    let mut i = 0
    while i < n {{
        let mut j = 0
        while j < n {{
{body}
            j += 1
        }}
        i += 1
    }}
    print(r.q.a, s.q.b)
}}
fn main() {{}}
"
    );
    check_ok(&src);
}

/// The arguments of a call are checked once per round, or the work doubles with every level.
#[test]
fn nested_generic_calls_stay_fast() {
    let nest = |open: &str, middle: &str, close: &str| {
        format!(
            "enum L[T] {{ Nil, Cons(L[T]) }}
struct B[T] {{ v: T }}
fn id[T](x: T) -> T {{ return x }}
fn main() {{ let a = {}{middle}{} }}",
            open.repeat(16),
            close.repeat(16)
        )
    };
    check_ok(&nest("id(B(v: ", "1", "))"));
    check_err(&nest("L.Cons(id(", "L.Nil", "))"), "nothing says what `T` is in this call of `L`");
}

/// With a limit that is far too low, a program either gets the same result as without it, or the error
/// about the limit after some of its other errors. It never passes with less checked, and there are no
/// errors that only follow from a version that is missing.
#[test]
fn a_program_over_the_limit_says_so() {
    let mut all = programs(include_str!("../../tests/programs/generics_refused.txt"));
    all.extend(programs(include_str!("../../tests/programs/methods_refused.txt")));
    all.extend(programs(include_str!("../../tests/programs/closing_refused.txt")));
    all.extend(programs(include_str!("../../tests/programs/generics_run.txt")));
    let result = |src: &str, limit: Option<usize>| {
        let tokens = lexer::lex(src).expect("the program lexes");
        let program = parser::parse(&tokens).expect("the program parses");
        let written = limit.map_or(0, |limit| generics::MAX_WRITTEN - limit);
        let mut checker = ProgramChecker { written, ..ProgramChecker::default() };
        checker.check_program(&program);
        checker.diagnostics
    };
    let (mut same, mut stopped) = (0, 0);
    for (name, src, _) in all {
        let real = result(&src, None);
        for limit in [0, 400, 700, 1000, 1500, 2000, 3000, 5000, 8000, 12000, 20000] {
            let mut found = result(&src, Some(limit));
            if found == real {
                same += 1;
                continue;
            }
            stopped += 1;
            let last = found.pop().unwrap_or_else(|| panic!("{name}, {limit}: no error, but {real:?}"));
            assert_eq!(last.message, "the program requires too many generic versions", "{name}, {limit}");
            assert_ne!(last.span, Span::default(), "{name}, {limit}");
            let new = found.iter().find(|d| !real.iter().any(|r| (r.span, &r.message) == (d.span, &d.message)));
            assert!(new.is_none(), "{name}, {limit}: {new:?} is new, there were {real:?}");
        }
    }
    assert!(same > 300 && stopped > 300, "{same} {stopped}");
}

#[test]
fn generic_types_have_limits() {
    let deep = format!("fn main() {{ let a: {}int{} = [] }}", "[".repeat(60), "]".repeat(60));
    check_ok(&deep);
    let wrap = "struct W[T] { v: T }\n";
    let nested = |n: usize| format!("{wrap}fn f(x: &{}int{}) {{}}\nfn main() {{}}", "W[".repeat(n), "]".repeat(n));
    check_ok(&nested(40));
    check_err(&nested(60), "`W` requires infinitely many generic versions");
}

// -------------------------------------------------------------------------
// Positive tests
// -------------------------------------------------------------------------

#[test]
fn showcase_checks_cleanly() {
    let src = include_str!("../../examples/showcase.kr");
        let reg = check_ok(src);
        assert_eq!(reg.structs.len(), 3);
        assert_eq!(reg.enums.len(), 1);
        assert_eq!(reg.functions.len(), 6);
    }

    #[test]
    fn sized_primitives_constants_ranges_and_casts() {
        check_ok(
            r#"
fn main() {
let a: i8 = -128
let b: i8 = 127
let c: u8 = 255
let d: u8 = 1 + c
let e: i64 = -9223372036854775808
let f: f32 = 1.5
let g: f64 = -float.inf
let ch: char = c as char
let ok = g.is_inf() && !f.is_nan() && (a as i32) < (b as i32)
let m = u8.max
let n = i128.min
let mut xs: [int] = [1, 2, 3]
for i in 0..xs.len() {
    print(xs[i], d, e, ok, m, n, ch)
}
}
"#,
    );
}

#[test]
fn if_and_when_expressions_infer_value_types() {
    check_ok(
        r#"
enum Mode { Fast, Slow }

fn pick(flag: bool, m: &Mode) -> int {
    let n = if flag { 10 } else { 20 }
    let extra = when m {
        Mode.Fast { 1 }
        Mode.Slow { 2 }
    }
    return n + extra
}
"#,
    );
}

#[test]
fn nll_unlocks_after_last_use_and_allows_reinit_after_move() {
    check_ok(
        r#"
struct User { name: str, age: int }

fn store(u: User) { print(&u.name) }

fn main() {
    let mut users = [User(name: str("Alice"), age: 25)]
    let u: &mut User = &mut users[0]
    u.age += 1
    print(u.age)
    users.push(User(name: str("Bob"), age: 30))

    let mut alice = User(name: str("Alice"), age: 25)
    store(alice)
    alice = User(name: str("New"), age: 1)
    print(&alice.name)
}
"#,
    );
}

#[test]
fn add_copy_and_outer_counter_mutation() {
    check_ok(
        r#"
struct Shape { r: f64 }

fn describe(s: &Shape) -> &str {
    return "circle"
}

fn add_copy(names: &mut [str], name: &str) {
    names.push(name.copy())
}

fn main() {
    let mut shape = Shape(r: 3.0)
    let label = describe(&shape)
    shape.r = 5.0
    print(label, shape.r)

    let mut names: [str] = []
    let mut count = 0
    {
        let text = str("Eve")
        add_copy(&mut names, &text)
        count += 1
    }
    print(&names[0], count)
}
"#,
    );
}

#[test]
fn recursive_node_optional_borrow_mut_borrow_and_take() {
    check_ok(
        r#"
struct Node {
    value: int
    next: Node?
}

fn main() {
    let n2 = Node(value: 2, next: none)
    let mut n1 = Node(value: 1, next: n2)
    let second = n1.next else { return }
    print(second.value)

    let m = &mut n1.next else { return }
    m.value = 20
    print(m.value)

    let mut detached = n1.next.take() else { return }
    detached.value = 30
    let view: &Node = &n1
    let other: &Node = view
    print(view.value, other.value, detached.value)
}
"#,
    );
}

#[test]
fn optional_plus_fails_unwrapped_in_order() {
    check_ok(
        r#"
struct User { age: int }

fn find_user(id: int) -> User? fails &str {
    if id < 0 { fail "bad id" }
    return User(age: 20)
}

fn load(id: int) -> User fails &str {
    let maybe = try find_user(id)
    return maybe else User(age: 0)
}

fn main() {
    let u = load(1) else err {
        print(err)
        return
    }
    print(u.age)
}
"#,
    );
}

#[test]
fn diverging_if_branch_keeps_variable_available() {
    check_ok(
        r#"
struct User { name: str }
fn store(u: User) { print(&u.name) }

fn demo(flag: bool) {
    let alice = User(name: str("Alice"))
    if flag {
        store(alice)
        return
    }
    print(&alice.name)
}
"#,
    );
}

#[test]
fn supports_optional_if_branches_and_for_mut_loop() {
    check_ok(
        r#"
struct User { age: int }

fn pick(a: bool, b: bool) -> int? {
    let x = if a { 1 } else if b { none } else { 2 }
    return x
}

fn bump_all(users: &mut [User]) {
    for u in users {
        u.age += 1
    }
}
"#,
    );
}

#[test]
fn valid_idioms_views_reborrows_two_phase_and_block_values() {
    // ok01: chained trim + slice on `&str` param
    check_ok("fn f(s: &str) -> &str { return s.trim().slice(0, 3) else \"\" }\n");

    // ok02: `parse_users` returning views into `text`
    check_ok(
        r#"
struct UserView { name: &str, age: int }
fn parse_users(text: &str) -> [UserView] {
    let mut users: [UserView] = []
    for line in text.lines() {
        let name = line.slice(0, 5) else line
        users.push(UserView(name: name, age: 20))
    }
    return users
}
"#,
    );

    // ok03 & ok04: shrinking `&str` view repeatedly and in a loop
    check_ok(
        r#"
fn shrink(s: &str) -> &str {
    let mut v = s
    v = v.trim()
    v = v.trim()
    let mut i = 0
    while i < 3 {
        v = v.trim()
        i += 1
    }
    return v
}
"#,
    );

    // ok05: returning field borrow through a local copy of a `&User` param
    check_ok(
        r#"
struct User { name: str }
fn get_name(u: &User) -> &str {
    let r = u
    return &r.name
}
"#,
    );

    // ok06 & ok07: two-phase `xs.push(xs.len() as int)` and `xs.push(xs[0])`
    check_ok(
        r#"
fn demo() {
    let mut xs = [1, 2, 3]
    xs.push(xs.len() as int)
    xs.push(xs[0])
}
"#,
    );

    // ok08 & ok09: reusing `&mut User` across calls (`show(u)` then `edit(u)`, `edit(u)` twice)
    check_ok(
        r#"
struct User { age: int }
fn show(u: &User) { print(u.age) }
fn edit(u: &mut User) { u.age += 1 }
fn demo() {
    let mut users = [User(age: 10)]
    let u = &mut users[0]
    show(u)
    edit(u)
    edit(u)
}
"#,
    );

    // ok10, ok11, ok12: `&str` canonicalization across `for`, `when`, and ternary
    check_ok(
        r#"
enum Msg { Text(body: str), Empty }
fn demo(xs: &[str], m: &Msg, flag: bool) {
    for s in xs {
        if s == "hi" {
            let pick = flag ? s : "other"
            print(pick)
        }
    }
    when m {
        Text(body) {
            if body == "hello" { print(body) }
        }
        Empty {}
    }
}
"#,
    );

    // ok13: list declared inside an inner block holding inner-block local refs
    check_ok(
        r#"
fn ok(cond: bool) {
    if cond {
        let y = 10
        let mut xs: [&int] = []
        xs.push(&y)
        print(*xs[0])
    }
}
"#,
    );

    // ok16 & ok17: moving local bindings out of `when` / `if` expression arms (must never panic!)
    check_ok(
        r#"
enum Msg { Text(s: str), Empty }
fn pick(m: Msg, flag: bool) -> str {
    let a = when m {
        Text(s) { s }
        Empty { str("empty") }
    }
    let b = if flag {
        let tmp = str("yes")
        tmp
    } else {
        a
    }
    return b
}
"#,
    );
}

// -------------------------------------------------------------------------
// Negative safety tests (every rule in DESIGN.md, PLAN.md, and soundness audits)
// -------------------------------------------------------------------------

#[test]
fn rejects_numeric_overflow_and_implicit_mixing() {
    check_err("fn f() { let x: u8 = 256 }", "does not fit in `u8`");
    check_err("fn f() { let x: i8 = -129 }", "does not fit in `i8`");
    check_err("fn f() { let x: u8 = -1 }", "cannot negate unsigned");
    check_err(
        "fn f(a: u8, b: i32) { let c = a + b }",
        "cannot apply `+` to `u8` and `i32`",
    );
    check_err(
        "fn f(a: int, b: float) { let c = a + b }",
        "cannot apply `+` to `i64` and `f64`",
    );
    check_err("fn f(a: float, b: int) { let c = a % b }", "cannot apply `%` to `f64` and `i64`");
    check_err("fn f(a: f32, b: float) { let c = a % b }", "cannot apply `%` to `f32` and `f64`");
    check_err("fn f(a: bool, b: bool) { let c = a % b }", "cannot apply `%` to `bool` and `bool`");
    check_err("fn f(a: float) { let mut n = 5; n %= a }", "cannot apply `%=` to `i64` and `f64`");
    check_err("fn f(a: float, b: float) { let c = a & b }", "cannot apply `&` to `f64` and `f64`");
    check_err("fn f(a: float) { let mut x = a; x |= a }", "cannot apply `|=` to `f64` and `f64`");
    check_err("const A: int = 5 % 2.0", "cannot apply `%`");
}

#[test]
fn rejects_recursive_infinite_size_struct_deterministically() {
    check_err("struct Bad { next: Bad }", "infinite size");
    let src = "struct A { b: B }\nstruct B { a: A }\n";
    let tokens = lexer::lex(src).unwrap();
    let prog = parser::parse(&tokens).unwrap();
    let first = check(&prog).unwrap_err();
    for _ in 0..8 {
        let again = check(&prog).unwrap_err();
        assert_eq!(first, again, "cycle errors must be deterministic");
    }
}

#[test]
fn rejects_invalid_top_level_decls_void_mapkey_and_main_sig() {
    check_err("fn bad(x: void) {}", "`void` cannot be used as a value type");
    check_err(
        "struct S { m: [float: int] }",
        "cannot be used as a map key",
    );
    check_err("fn main(x: int) {}", "`main` cannot take parameters");
    check_err("fn main() -> int { return 0 }", "`main` must return `void`");
    check_err("fn main() fails int { fail 1 }", "`main` can only fail with `str`, found `i64`");
    check_err(
        "struct A { x: int }\nstruct A {}\nfn f() { let a = A(1) }\n",
        "there are two types called `A`",
    );
    check_err(
        "struct A { x: int }\nfn A() -> int { return 1 }\n",
        "conflicts with existing type `A`",
    );
    // Unknown type in signature reported once, not duplicated.
    let dup2_tokens = lexer::lex("fn f(s: &Nope) -> int { return 1 }\nfn main() {}\n").unwrap();
    let dup2_prog = parser::parse(&dup2_tokens).unwrap();
    let dup2_errs = check(&dup2_prog).unwrap_err();
    assert_eq!(dup2_errs.len(), 1, "expected single error, got: {dup2_errs:?}");
}

#[test]
fn rejects_returning_borrow_of_local_or_owned_param() {
    check_err(
        "fn bad() -> &str { let s = str(\"hello\"); return &s }",
        "cannot return a borrow of local variable `s`",
    );
    // bad01 & bad02: owned parameters are destroyed on return!
    check_err("fn bad(s: str) -> &str { return &s }", "cannot return a borrow of local variable");
    check_err("fn bad(x: int) -> &int { return &x }", "cannot return a borrow of local variable");
    // bad26 & bad27: local stack header / stack pointer escape!
    check_err(
        "fn bad() -> &[int] { let xs = [1, 2]; return &xs }",
        "cannot return a borrow of local variable",
    );
    check_err(
        "struct W { p: &int }\nfn bad() -> W { let x = 1; return W(p: &x) }",
        "cannot return a borrow of local variable",
    );
}

#[test]
fn rejects_escaping_if_block_borrow_via_first_word() {
    check_err(
        r#"
fn first_word(s: &str) -> &str {
    return s[0..5]
}

fn bad(ready: bool) {
    let mut name: &str = ""
    if ready {
        let text = str("hello world")
        name = first_word(&text)
    }
    print(name)
}
"#,
        "cannot assign a shorter-lived borrow into",
    );
}

#[test]
fn rejects_returned_borrow_violated_by_push() {
    check_err(
        r#"
struct User { age: int }

fn oldest(users: &[User]) -> &User {
    return &users[0]
}

fn bad() {
    let mut users = [User(age: 20)]
    let u = oldest(&users)
    users.push(User(age: 30))
    print(u.age)
}
"#,
        "while it is borrowed",
    );
}

#[test]
fn rejects_borrowing_if_scoped_string_through_helper() {
    check_err(
        r#"
struct UserView { name: &str }

fn parse_users(text: &str) -> [UserView] {
    let mut users: [UserView] = []
    users.push(UserView(name: text))
    return users
}

fn bad(ready: bool, raw: &str) {
    let mut users: [UserView] = []
    if ready {
        let text = raw.copy()
        users = parse_users(&text)
    }
    print(users[0].name)
}
"#,
        "cannot assign a shorter-lived borrow into",
    );
}

#[test]
fn rejects_moving_out_of_list_or_through_pointer() {
    check_err(
        r#"
struct User { name: str }
fn bad(users: &[User]) {
    let u = users[0]
    print(&u.name)
}
"#,
        "cannot move `User` out of a container",
    );
    check_err(
        r#"
struct User { name: str }
fn bad(p: &User) {
    let u = *p
    print(&u.name)
}
"#,
        "cannot move `User` through a pointer",
    );
}

#[test]
fn rejects_mut_borrow_through_immutable_ref_and_nested_refs() {
    check_err(
        r#"
struct Node { value: int }
fn bad(p: &Node) {
    let q = &mut p.value
    *q = 10
}
"#,
        "cannot use `&mut` on what `p` points at, because `p` is a `&`",
        );
        check_err(
            r#"
struct Node { value: int }
fn bad(p: &&mut Node) {
p.value = 10
}
"#,
        "cannot change this, because it is behind a `&`",
        );
    }

    #[test]
    fn rejects_local_borrow_conflicts_including_same_statement() {
        check_err(
            r#"
struct User { age: int }
fn bad() {
let mut users = [User(age: 1)]
let u: &mut User = &mut users[0]
users.push(User(age: 2))
print(u.age)
}
"#,
        "while it is mutably borrowed",
    );
    check_err(
        r#"
struct User { age: int }
fn bad() {
    let mut users = [User(age: 1)]
    let u: &mut User = &mut users[0]
    users.push(u.copy())
}
"#,
        "while it is mutably borrowed",
    );
    check_err(
        r#"
fn bad() {
    let mut x = 1
    let p = &mut x
    let y = x
    *p = 2
    print(y, *p)
}
"#,
        "while it is mutably borrowed",
    );
}

#[test]
fn rejects_call_site_aliasing_and_for_loop_mutation() {
    check_err(
        r#"
fn swap(a: &mut int, b: &mut int) {}
fn bad() {
    let mut x = 1
    swap(&mut x, &mut x)
}
"#,
        "cannot borrow `x` more than once in the same call",
    );
    check_err(
        r#"
fn cmp(a: &mut int, b: &int) {}
fn bad() {
    let mut x = 1
    cmp(&mut x, &x)
}
"#,
        "cannot borrow `x` more than once in the same call",
    );
    check_err(
        r#"
fn bad() {
    let mut xs = [1, 2, 3]
    for x in &xs {
        xs.push(4)
        print(x)
    }
}
"#,
        "while it is borrowed",
    );
}

#[test]
fn rejects_use_after_move_conditional_move_and_loop_move() {
    check_err(
        r#"
struct User { name: str }
fn store(u: User) {}
fn bad() {
    let a = User(name: str("A"))
    store(a)
    print(&a.name)
}
"#,
        "`a` was already moved",
    );
    check_err(
        r#"
struct User { name: str }
fn store(u: User) {}
fn bad(flag: bool) {
    let a = User(name: str("A"))
    if flag {
        store(a)
    }
    print(&a.name)
}
"#,
        "`a` may have already been moved",
    );
    check_err(
        r#"
struct User { name: str }
fn store(u: User) {}
fn bad() {
    let a = User(name: str("A"))
    for i in 0..3 {
        store(a)
    }
}
"#,
        "`a` may have already been moved",
    );
}

#[test]
fn rejects_copying_mut_ptr_and_mutating_after_freeze() {
    check_err(
        r#"
struct Node { v: int }
fn bad() {
    let mut node = Node(v: 1)
    let n = &mut node
    let c = n.copy()
    print(c.v)
}
"#,
        "cannot copy exclusive borrow `&mut Node`",
    );
    check_err(
        r#"
struct Node { v: int }
fn bad() {
    let mut node = Node(v: 1)
    let n = &mut node
    let view: &Node = n
    n.v = 2
    print(view.v)
}
"#,
        "`n` was already moved",
    );
}

#[test]
fn rejects_optional_direct_access_ambiguous_else_and_non_exhaustive_when() {
    check_err(
        r#"
struct User { age: int }
fn bad(u: User?) {
    print(u.age)
}
"#,
        "cannot access `.age` on optional value `u`",
    );
    check_err(
        r#"
struct User { age: int }
fn find() -> User? fails &str { return none }
fn bad() {
    let u = find() else User(age: 0)
    print(u.age)
}
"#,
        "ambiguous `else`",
    );
    check_err(
        r#"
enum Shape { Circle(r: f64), Rect(w: f64, h: f64) }
fn bad(s: &Shape) -> f64 {
    when s {
        Circle(r) { return r }
    }
}
"#,
        "`when` does not cover every variant of `Shape`",
    );
    check_err(
        r#"
fn f() -> int fails &str { return 1 }
fn bad() {
    let x = f()
    print(x)
}
"#,
        "unhandled error",
        );
    }

    #[test]
    fn rejects_missing_return_else_without_a_value_and_bad_break() {
        check_err(
            "fn bad(flag: bool) -> int {\n  if flag { return 1 }\n}\n",
        "can finish without returning a value",
    );
    check_err(
        "fn bad(x: int?) {\n  let y = x else { print(1) }\n  print(y)\n}\n",
        "this block has to give a value of type `i64`, or leave",
    );
    check_err("fn bad() { break }\n", "only be used inside a loop");
}

#[test]
fn rejects_shadowed_inner_block_mutation_and_owned_enum_move() {
    check_err(
        r#"
fn bad() {
    let mut xs = [1, 2]
    let p = &xs[0]
    {
        let p = 99
        xs.push(3)
        print(p)
    }
    print(*p)
}
"#,
        "while it is borrowed",
    );
    check_err(
        r#"
enum Msg { Text(body: str), Empty }
fn bad(m: Msg) {
    when m {
        Text(body) { print(&body) }
        Empty {}
    }
    print(&m)
}
"#,
        "`m` may have already been moved",
    );
    check_err(
        r#"
struct User { name: str }
struct Wrap { u: User }
fn bad() {
    let w = Wrap(u: User(name: str("a")))
    let x = w.u
    print(&x.name, &w.u.name)
}
"#,
        "`w.u` was already moved",
    );
}

#[test]
fn rejects_all_round2_audit_bugs() {
    check_err(
        r#"
struct User { age: int }
fn oldest_mut(users: &mut [User]) -> &mut User {
    return &mut users[0]
}
fn bad() {
    let mut users = [User(age: 1)]
    let u = oldest_mut(&mut users)
    print(users[0].age)
    u.age = 5
}
"#,
        "while it is mutably borrowed",
    );

    check_ok(
        r#"
fn ok() -> int fails &str {
    let text = try read_file("a.log")
    return text.len() as int
}
"#,
    );

    check_err(
        r#"
fn mutate_idx(xs: &mut [int]) -> usize {
    xs.push(99)
    return 0
}
fn bad() {
    let mut xs = [1, 2]
    xs[mutate_idx(&mut xs)] = 10
}
"#,
        "while it is borrowed",
    );

    check_err(
        r#"
fn mutate_val(xs: &mut [int]) -> int {
    xs.push(99)
    return 1
}
fn bad() {
    let mut xs = [1, 2]
    xs.push(mutate_val(&mut xs))
}
"#,
        "while it is borrowed",
    );

    check_err(
        r#"
fn bad() {
    let mut x = 1
    print(&mut x, &mut x)
}
"#,
        "cannot borrow `x` more than once in the same call",
    );
}

#[test]
fn rejects_all_round3_soundness_audit_cases() {
    // bad03: push local ref then return list
    check_any_err(
        "fn bad() -> [&str] { let t = str(\"hi\"); let mut xs: [&str] = []; xs.push(&t); return xs }",
        "bad03_push_local_then_return_list",
    );
    // bad04: field assign local ref then return struct
    check_any_err(
        "struct V { s: &str }\nfn bad() -> V { let t = str(\"hi\"); let mut v = V(s: \"a\"); v.s = &t; return v }",
        "bad04_field_assign_local_then_return",
    );
    // bad05: helper call stores local ref then return list
    check_any_err(
        "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn bad() -> [&str] { let t = str(\"hi\"); let mut xs: [&str] = []; add(&mut xs, &t); return xs }",
        "bad05_call_stores_local_then_return",
    );
    // bad06: store inner-block field into struct then return
    check_any_err(
        "struct V { s: &str }\nfn bad() -> V { let mut v = V(s: \"a\"); { let t = str(\"hi\"); v.s = &t }; return v }",
        "bad06_block_field_then_return",
    );
    // bad07: `.copy()` on types containing borrows
    check_any_err(
        "struct V { s: &str }\nfn bad() -> V { let t = str(\"hi\"); let v = V(s: &t); return v.copy() }",
        "bad07_copy_struct_with_view",
    );
    // bad09, bad10, bad11, bad49: double-move / move-out-of-list in ternary, if, when
    check_any_err(
        "fn bad(c: bool) { let a = str(\"a\"); let b = str(\"b\"); let x = c ? a : b; print(&a, &x) }",
        "bad09_ternary_double_move",
    );
    check_any_err(
        "fn bad(c: bool) { let a = str(\"a\"); let b = str(\"b\"); let x = if c { a } else { b }; print(&a, &x) }",
        "bad10_if_expr_double_move",
    );
    check_any_err(
        "fn bad(c: bool) { let xs = [str(\"a\")]; let b = str(\"b\"); let x = c ? xs[0] : b; print(&x) }",
        "bad11_ternary_moves_out_of_list",
    );
    check_any_err(
        "fn bad(n: int) { let a = str(\"a\"); let b = str(\"b\"); let x = when n { 1 { a } _ { b } }; print(&a, &x) }",
        "bad49_when_expr_double_move",
    );
    // bad12, bad13, bad51: invalid casts
    check_any_err(
        "fn bad() { let s = str(\"hi\"); let b = s as str; print(&s, &b) }",
        "bad12_cast_same_type_copies_str",
        );
        check_any_err(
            "fn bad() -> &int { let x = 1; return (&x) as &int }",
        "bad13_cast_drops_lifetime",
    );
    check_any_err(
        "fn bad(x: int) -> char { return x as char }",
        "bad51_int_as_char",
        );
        // bad14: `else err` borrowing local escapes
        check_any_err(
            "fn f(s: &str) -> int fails &str { fail s }\nfn bad() -> &str { let m = str(\"e\"); let x = f(&m) else err { return err }; print(x); return \"ok\" }",
        "bad14_else_err_escapes",
    );
    // bad15: overwriting `&mut` enum while payload binding is live
    check_any_err(
        "enum E { A(s: str), B }\nfn bad(e: &mut E) { when e { A(s) { *e = E.B; print(s) } B {} } }",
        "bad15_when_mut_overwrite_payload",
    );
    // bad16 & bad17: write / push through inner `&mut` pointer inside wrapper struct
    check_any_err(
        "struct W { p: &mut &str }\nfn bad() { let mut s: &str = \"a\"; if true { let w = W(p: &mut s); let local = str(\"b\"); *w.p = &local }; print(s) }",
        "bad16_write_through_inner_pointer",
        );
        check_any_err(
            "struct W { xs: &mut [&str] }\nfn bad() { let mut xs: [&str] = []; if true { let w = W(xs: &mut xs); let local = str(\"b\"); w.xs.push(&local) }; print(xs[0]) }",
        "bad17_push_through_inner_pointer",
        );
        // bad18 & bad19: aliasing/forwarding `&mut` parameter
        check_any_err(
            "fn bad(a: &mut [&str]) { let p = &mut *a; let t = str(\"hi\"); p.push(&t) }",
        "bad18_alias_param_then_store_local",
    );
    check_any_err(
        "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn bad(xs: &mut [&str]) { let t = str(\"hi\"); add(xs, &t) }",
        "bad19_forward_param_to_storing_fn",
    );
    // bad21: `.take()` must preserve borrow lock
    check_any_err(
        "fn bad() { let mut x = 1; let mut opt: &mut int? = &mut x; let p = opt.take() else { return }; x = 2; print(*p) }",
        "bad21_take_drops_lock",
    );
    // bad22: `for` over `&mut [T]` parameter then push
    check_any_err(
        "fn bad(xs: &mut [int]) { for x in xs { xs.push(1); *x += 1 } }",
        "bad22_for_over_mut_param_then_push",
    );
    // bad23, bad24, bad25, bad48: loop back-edge, break, continue, while-cond move
    check_any_err(
        "fn bad() { let mut a = str(\"a\"); let mut r: &str = \"init\"; let mut i = 0; while i < 2 { print(r); r = &a; a = str(\"b\"); i += 1 } }",
        "bad23_loop_back_edge",
    );
    check_any_err(
        "fn bad(c: bool) { let mut a = str(\"a\"); let mut r: &str = \"init\"; while true { if c { r = &a; break } }; a = str(\"b\"); print(r) }",
        "bad24_break_drops_borrow",
    );
    check_any_err(
        "fn check_s(s: str) -> bool { return true }\nfn bad() { let s = str(\"a\"); while check_s(s) {} }",
        "bad25_move_in_while_condition",
    );
    check_any_err(
        "fn bad(c: bool) { let mut a = str(\"a\"); let mut r: &str = \"init\"; let mut i = 0; while i < 2 { if c { r = &a; i += 1; continue }; a = str(\"b\"); print(r); i += 1 } }",
        "bad48_continue_drops_borrow",
    );
    // bad28: `p.push(&s)` losing lock on `s` once `p` ends
    check_any_err(
        "fn drop_s(s: str) {}\nfn bad() { let mut xs: [&str] = []; let p = &mut xs; let s = str(\"hi\"); p.push(&s); drop_s(s); print(xs[0]) }",
        "bad28_p_push_loses_lock",
    );
    // bad29, bad30, bad31: dangling borrows of temporary owned strings & lists
    check_any_err(
        "fn bad() -> &str { return str(\"hi\").trim() }",
        "bad29_temp_trim_returned",
    );
    check_any_err(
        "fn bad() -> &str { return str(\"hi\")[0..2] }",
        "bad30_temp_slice_returned",
    );
    check_any_err(
        "struct U { s: str }\nfn make() -> [U] { return [U(s: str(\"a\"))] }\nfn bad() { let mut saved: &U? = none; for u in make() { saved = u }; let s = saved else { return }; print(&s.s) }",
        "bad31_loop_over_temp_escapes",
    );
    // bad33 & bad34: map key borrow escape and move tracking
    check_any_err(
        "fn bad() -> [&str: int] { let k = str(\"a\"); let mut m: [&str: int] = [:]; m[&k] = 1; return m }",
        "bad33_map_key_borrow",
    );
    check_any_err(
        "fn bad() { let k = str(\"a\"); let mut m: [str: int] = [:]; m[k] = 1; print(&k) }",
        "bad34_map_key_not_moved",
    );
    // bad35 (both by-value struct holding `&mut` AND temporary struct field mutation)
    check_any_err(
        "struct W { xs: &mut [&str] }\nfn sneak(w: W, s: &str) { w.xs.push(s) }\nfn bad() -> [&str] { let mut xs: [&str] = []; let t = str(\"hi\"); sneak(W(xs: &mut xs), &t); return xs }",
        "bad35_mut_field_by_value_struct",
    );
    check_any_err(
        "struct S { x: int }\nfn bad() { S(x: 1).x = 2 }",
        "bad35_temp_struct_field_assign",
    );
    // bad36 & bad37: push / mut-for through shared `&Holder` containing `&mut [int]`
    check_any_err(
        "struct H { xs: &mut [int] }\nfn bad(h: &H) { h.xs.push(1) }",
        "bad36_push_through_shared_ref",
    );
    check_any_err(
        "struct H { xs: &mut [int] }\nfn bad(h: &H) { for x in h.xs { *x = 1 } }",
        "bad37_for_mut_through_shared_ref",
    );
    // bad38: `&mut` stored through helper call must retain mutable lock
    check_any_err(
        "struct B { p: &mut int? }\nfn put(b: &mut B, p: &mut int) { b.p = p }\nfn bad() { let mut x = 1; let mut b = B(p: none); put(&mut b, &mut x); print(x); let q = &mut b.p else { return }; *q = 2 }",
        "bad38_mut_stored_as_shared_lock",
    );
    // bad39, bad40, bad41, bad42, bad43, bad46: cross-argument and RHS aliasing
    check_any_err(
        "fn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn f(a: &int, b: int) {}\nfn bad() { let mut xs = [1]; f(&xs[0], grow(&mut xs)) }",
        "bad39_arg_borrow_then_grow",
    );
    check_any_err(
        "fn consume(s: str) -> int { return 1 }\nfn f(a: &str, b: int) {}\nfn bad() { let s = str(\"a\"); f(&s, consume(s)) }",
        "bad40_arg_borrow_then_move",
    );
    check_any_err(
        "struct P { a: &int, b: int }\nfn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn bad() { let mut xs = [1]; let p = P(a: &xs[0], b: grow(&mut xs)); print(*p.a) }",
        "bad41_ctor_borrow_then_grow",
    );
    check_any_err(
        "fn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn bad() { let mut xs = [1]; print(&xs[0], grow(&mut xs)) }",
        "bad42_print_borrow_then_grow",
    );
    check_any_err(
        "fn mut_s(s: &mut str) -> usize { *s = str(\"x\"); return 1 }\nfn bad() { let mut s = str(\"hello\"); let sub = s.slice(0, mut_s(&mut s)) else \"\"; print(sub) }",
        "bad43_slice_arg_mutates_receiver",
        );
        check_any_err(
            "fn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn bad() { let mut xs = [1]; xs[0] = grow(&mut xs) }",
        "bad46_assign_index_rhs_grows",
    );
    // bad44: lock through reborrow
    check_any_err(
        "fn bad() { let mut xs = [1]; let p = &mut xs; let r = &(*p)[0]; p.push(2); print(*r) }",
        "bad44_lock_through_reborrow",
    );
    // bad47: two-target `&mut` pointer invariance (both escape and secondary-target borrow lock)
    check_any_err(
        "fn bad(c: bool) { let mut outer: [&str] = []; if true { let mut inner: [&str] = []; let t = str(\"hi\"); let mut p = &mut inner; if c { p = &mut outer }; p.push(&t) }; print(outer[0]) }",
        "bad47_two_target_pointer",
        );
        check_any_err(
            "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn drop_s(s: str) {}\nfn bad(c: bool) { let mut a: [&str] = []; let mut b: [&str] = []; let t = str(\"x\"); let p = c ? &mut a : &mut b; add(p, &t); drop_s(t); print(b[0]) }",
        "bad47_two_target_pointer_ternary_lock",
    );
    check_any_err(
        "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn bad(c: bool) { let mut b: [&str] = []; if true { let mut a: [&str] = []; let t = str(\"x\"); let p = c ? &mut a : &mut b; add(p, &t) }; print(b[0]) }",
        "bad47_two_target_pointer_ternary_escape",
    );
}

#[test]
fn rejects_temp_moves_and_handles_deep_nested_loops_fast() {
    // Stage 4/5b NEW 1: moving an item out of a temporary must be rejected, or a field if the temporary
    // closes itself (same rule as moving out of a variable's field/index).
    check_any_err(
        "struct U { n: str\n auto fn close(self) {} }\nfn mku() -> U { return U(n: str(\"a\")) }\nfn main() { let v = mku().n; print(&v) }",
        "mv_tmp_field",
    );
    check_any_err(
        "fn mkl() -> [str] { return [str(\"a\")] }\nfn main() { let v = mkl()[0]; print(&v) }",
        "mv_tmp_index",
    );
    check_any_err(
        "enum K { A(s: str), C }\nstruct U { k: K\n auto fn close(self) {} }\nfn mku() -> U { return U(k: K.A(str(\"a\"))) }\nfn main() { when mku().k { A(s) { print(&s) } C {} } }",
        "mv_tmp_when_field",
    );
    check_any_err(
        "struct U { n: str? }\nfn mku() -> U { return U(n: str(\"a\")) }\nfn main() { let v = mku().n else str(\"x\"); print(&v) }",
        "mv_tmp_field_else_owned",
    );

    // Stage 4/5b NEW 2: `let` must not store a reference/view unwrapped from a temporary place.
    check_any_err(
        "struct U { n: str? }\nfn mku() -> U { return U(n: str(\"a\")) }\nfn main() { let v = mku().n else { return }; print(v) }",
        "let_from_tmp_optfield_blk",
    );
    check_any_err(
        "fn mko() -> [str?] { return [str(\"a\"), none] }\nfn main() { let v = mko()[0] else { return }; print(v) }",
        "let_from_tmp_index_blk",
    );
    check_any_err(
        "struct U { n: str? }\nstruct W { u: U }\nfn mkw() -> W { return W(u: U(n: str(\"a\"))) }\nfn main() { let v = mkw().u.n else { return }; print(v) }",
        "let_from_tmp_nested_blk",
    );

    // 14 deeply nested loops with per-level borrow mutations must complete well under a second.
    let mut src = String::from("fn main() {\nlet s = str(\"a\")\nlet mut w0: &str = \"a\"\n");
    let depth = 14;
    for k in 0..depth {
        src.push_str(&format!(
            "for i{k} in 0..3 {{\nw{k} = &s\nprint(w{k})\nlet mut w{} : &str = \"a\"\n",
            k + 1
        ));
    }
    for _ in 0..depth {
        src.push_str("}\n");
    }
    src.push_str("print(w0)\n}\n");
    check_ok(&src);
}

#[test]
fn str_keyed_maps_accept_strview_keys() {
    check_ok(
        r#"
fn main() {
    let mut m: [str: int] = [str("a"): 10, str("b"): 20]
    let k = str("a")
    let has_v = m.contains("a")
    let has_s = m.contains(k)
    let v = m.get("a") else { return }
    print(has_v, has_s, v)
    m["a"] += 5
    let removed = m.remove("b") else -1
    print(m["a"], removed, &k)
}
"#,
    );
    // Inserting needs a `str`: a text in quotes, or a copy.
    check_ok("fn main() { let mut m: [str: int] = [:]; m[\"c\"] = 3 }");
    check_ok("fn main() { let mut m: [str: int] = [:]; let k = \"c\"; m[k.copy()] = 3; m[k.trim().copy()] = 4; m[k] += 1 }");
    check_any_err("fn main() { let mut m: [str: int] = [:]; let k = \"c\"; m[k] = 3 }", "map_insert_needs_a_copy");
    // Removing with a `&str` borrowed from the same map must still be rejected while locked.
    check_any_err(
        "fn main() { let mut m: [str: str] = [str(\"a\"): str(\"a\")]; let v = m.get(\"a\") else { return }; let _ = m.remove(v) }",
        "map_remove_with_self_borrow",
    );

    // Map key borrow-lock regressions: moving a key (or its owner) while the map place is used must fail.
    for (label, bad_src) in [
        (
            "map_key_compound_eat",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a-long-key\"): 1]; let k = str(\"a-long-key\"); m[k] += eat(k); print(m[\"a-long-key\"]) }",
        ),
        (
            "map_key_ref_compound_eat",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a-long-key\"): 1]; let k = str(\"a-long-key\"); m[&k] += eat(k) }",
        ),
        (
            "map_key_trim_compound_eat",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a-long-key\"): 1]; let k = str(\"a-long-key\"); m[k.trim()] += eat(k) }",
        ),
        (
            "map_key_field_assign_eat",
            "struct U { n: int }\nfn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: U] = [str(\"a\"): U(n: 1)]; let k = str(\"a\"); m[k].n = eat(k) }",
        ),
        (
            "map_key_list_push_eat",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: [int]] = [str(\"a\"): []]; let k = str(\"a\"); m[k].push(eat(k)) }",
        ),
        (
            "map_key_index_assign_eat",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: [int]] = [str(\"a\"): [1]]; let k = str(\"a\"); m[k][0] = eat(k) }",
        ),
        (
            "map_key_owner_field_eat",
            "struct U { name: str }\nfn eatu(u: U) -> int { return u.name.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a\"): 1]; let u = U(name: str(\"a\")); m[u.name] += eatu(u) }",
        ),
        (
            "map_key_mut_ref_field_push_eat",
            "struct B { xs: &mut [int] }\nfn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut nums = [1]; let mut m: [str: B] = [str(\"a\"): B(xs: &mut nums)]; let k = str(\"a\"); m[k].xs.push(eat(k)) }",
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn print_and_comparisons_lock_non_copy_operands_while_later_operands_run() {
    for (label, bad_src) in [
        (
            "x_print_eaten",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); print(j, eat(j)) }",
        ),
        (
            "x_print_field_eaten",
            "struct U { name: str }\nfn eatu(u: U) -> int { return u.name.len() as int }\nfn main() { let u = U(name: str(\"a-long-text-value\")); print(u.name, eatu(u)) }",
        ),
        (
            "x_print_item_eaten",
            "fn eatl(l: [str]) -> int { return l.len() as int }\nfn main() { let l = [str(\"a-long-text-value\")]; print(l[0], eatl(l)) }",
        ),
        (
            "x_print_item_popped",
            "fn main() { let mut l = [str(\"a-long-text-value\")]; print(l[0], (l.pop() else str(\"q\")).len()) }",
        ),
        (
            "x_print_map_removed",
            "fn main() { let mut m: [int: str] = [1: str(\"a-long-text-value\")]; print(m[1], (m.remove(1) else str(\"q\")).len()) }",
        ),
        (
            "x_print_reassigned",
            "fn main() { let mut j = str(\"a-long-text-value\"); print(j, if j.len() > 3 { j = str(\"other\"); 1 } else { 2 }) }",
        ),
        (
            "x_print_setmut",
            "fn chg(s: &mut str) -> int { *s = str(\"another-value\"); return 1 }\nfn main() { let mut j = str(\"a-long-text-value\"); print(j, chg(&mut j)) }",
        ),
        (
            "x_print_view_eaten",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); print(j.trim(), eat(j)) }",
        ),
        (
            "x_print_box_deref",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); let r = &j; print(*r, eat(j)) }",
        ),
        (
            "x_eq_eaten",
            "fn echo(s: str) -> str { return str(\"a-long-text-value\") }\nfn main() { let j = str(\"a-long-text-value\"); print(j == echo(j)) }",
        ),
        (
            "x_eq_field_eaten",
            "struct U { name: str }\nfn eatu(u: U) -> str { return str(\"a-long-text-value\") }\nfn main() { let u = U(name: str(\"a-long-text-value\")); print(u.name == eatu(u)) }",
        ),
        (
            "x_eq_list_eaten",
            "fn eatl(l: [str]) -> [str] { return [str(\"a-long-text-value\")] }\nfn main() { let l = [str(\"a-long-text-value\")]; print(l == eatl(l)) }",
        ),
        (
            "x_eq_struct_eaten",
            "struct U { name: str }\nfn eatu(u: U) -> U { return U(name: str(\"a-long-text-value\")) }\nfn main() { let u = U(name: str(\"a-long-text-value\")); print(u == eatu(u)) }",
        ),
        (
            "x_eq_map_eaten",
            "fn eatm(m: [str: int]) -> [str: int] { return [str(\"a-long-text-value\"): 1] }\nfn main() { let m: [str: int] = [str(\"a-long-text-value\"): 1]; print(m == eatm(m)) }",
        ),
        (
            "x_eq_opt_eaten",
            "fn eato(m: str?) -> str? { return str(\"a-long-text-value\") }\nfn main() { let m: str? = str(\"a-long-text-value\"); print(m == eato(m)) }",
        ),
        (
            "x_lt_eaten",
            "fn echo(s: str) -> str { return str(\"a-long-text-value\") }\nfn main() { let j = str(\"a-long-text-value\"); print(j < echo(j)) }",
        ),
        (
            "x_eq_popped",
            "fn main() { let mut l = [str(\"a-long-text-value\")]; print(l[0] == (l.pop() else str(\"q\")).copy()) }",
        ),
        (
            "x_eq_reassigned",
            "fn main() { let mut j = str(\"a-long-text-value\"); print(j == if j.len() > 3 { j = str(\"other\"); str(\"z\") } else { str(\"y\") }) }",
        ),
        (
            "x_eq_and_eaten",
            "fn eat(s: str) -> bool { return s.len() > 3 }\nfn main() { let j = str(\"a-long-text-value\"); let k = eat(j) && j == str(\"b\"); print(k) }",
        ),
        (
            "x_call_auto_borrow",
            "fn eat(s: str) -> int { return s.len() as int }\nfn two(a: &str, n: int) { print(a, n) }\nfn main() { let j = str(\"a-long-text-value\"); two(j, eat(j)) }",
        ),
        (
            "x_call_auto_borrow_list",
            "fn eatl(s: [str]) -> int { return s.len() as int }\nfn two(a: &[str], n: int) { print(a[0], n) }\nfn main() { let j = [str(\"a-long-text-value\")]; two(j, eatl(j)) }",
        ),
        (
            "x_lit_struct_view",
            "struct V { s: &str, n: int }\nfn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); let v = V(s: j, n: eat(j)); print(v.s) }",
        ),
        (
            "x_lit_list_view",
            "fn echo(s: str) -> &str { return \"q\" }\nfn main() { let j = str(\"a-long-text-value\"); let v: [&str] = [j, echo(j)]; print(v[0]) }",
        ),
        (
            "x_when_scrut_eaten",
            "fn eat(s: str) -> int { return s.len() as int }\nenum E { A(s: str), B }\nfn eate(e: E) -> int { return 1 }\nfn main() { let e = E.A(str(\"a-long-text-value\")); when e { A(s) { eate(e); print(s) } B { print(0) } } }",
        ),
        (
            "x_when_str_eaten_then_used",
            "fn eat(s: str) -> bool { return s.len() > 3 }\nfn main() { let j = str(\"a-long-text-value\"); when &j { \"x\" { print(1) } _ { let _ = eat(j); print(j) } } }",
        ),
        (
            "x_for_eaten",
            "fn eatl(l: [str]) -> int { return l.len() as int }\nfn main() { let l = [str(\"a-long-text-value\"), str(\"b\")]; for x in &l { eatl(l); print(x) } }",
        ),
        (
            "x_else_eaten",
            "fn eato(m: str?) -> &str { return \"q\" }\nfn two(a: &str, b: &str) { print(a, b) }\nfn main() { let m: str? = str(\"a-long-text-value\"); two(m else \"z\", eato(m)) }",
        ),
        (
            "x_slice_eaten",
            "fn eatn(s: str) -> usize { return 3 }\nfn main() { let j = str(\"a-long-text-value\"); print(j.slice(0, eatn(j)) else \"n\") }",
        ),
        (
            "x_contains_eaten",
            "fn echo(s: str) -> str { return s }\nfn eatm(m: [str: int]) -> str { return str(\"a\") }\nfn main() { let m: [str: int] = [str(\"a-long-text-value\"): 1]; print(m.contains(eatm(m))) }",
        ),
        (
            "x_index_eaten",
            "fn eatl(l: [str]) -> usize { return 0 }\nfn main() { let l = [str(\"a-long-text-value\")]; print(l[eatl(l)]) }",
        ),
        (
            "x_concat",
            "fn eat(s: str) -> &str { return \"q\" }\nfn main() { let j = str(\"a-long-text-value\"); print(j.trim() == eat(j)) }",
        ),
        (
            "x_tern_print",
            "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); print(j.len() > 2 ? j.trim() : \"n\", eat(j)) }",
        ),
        (
            "x_field_of_field",
            "struct A { b: B }\nstruct B { name: str }\nfn eatb(b: A) -> int { return 1 }\nfn main() { let a = A(b: B(name: str(\"a-long-text-value\"))); print(a.b.name, eatb(a)) }",
        ),
        (
            "x_int_deref",
            "fn eatl(l: [int]) -> int { return l.len() as int }\nfn main() { let l = [5, 6]; let p = &l[0]; print(*p + eatl(l), 1); print(*p) }",
        ),
        (
            "x_is_none",
            "fn eato(m: str?) -> bool { return true }\nfn main() { let m: str? = str(\"a-long-text-value\"); print(m != none && eato(m), m == none) }",
        ),
        (
            "x_param_mut_deref_print",
            "fn chg(s: &mut str) -> int { *s = str(\"other-long-str\"); return 1 }\nfn f(r: &mut str) { print(*r, chg(r)) }\nfn main() { let mut s = str(\"a-long-text-value\"); f(&mut s) }",
        ),
        (
            "x_param_mut_deref_eq",
            "fn chg(s: &mut str) -> str { *s = str(\"other-long-str\"); return str(\"x\") }\nfn f(r: &mut str) { print(*r == chg(r)) }\nfn main() { let mut s = str(\"a-long-text-value\"); f(&mut s) }",
        ),
        (
            "x_opt_ref_eq_eaten",
            "fn eat(s: str) -> &str? { return none }\nfn main() { let j = str(\"a-long-text-value\"); let r: &str? = &j; print(r == eat(j)) }",
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn fixed_arrays_enforce_stack_borrows_sizes_and_moves() {
    // Valid array idioms
    check_ok(
        r#"
struct Holder { name: str, nums: [int; 2] }
fn sum3(a: &[int; 3]) -> int {
    let mut s = 0
    for x in a { s += x }
    return s
}
fn add_to(arr: &mut [[str]; 2], s: &str) {
    arr[0].push(s.copy())
}
fn main() {
    let a: [int; 3] = [1, 2, 3]
    let b = a
    print(sum3(&a), sum3(&b))
    let buf = [0u8; 256]
    let empty: [int; 0] = []
    print(buf.len(), empty.is_empty())
    let opt: [int; 2]? = none
    let fb = opt else [4, 5]
    print(fb)
    let opt_elems: [int?; 3] = if true { [none; 3] } else { [1, 2, 3] }
    print(opt_elems.len())
    {
        let arr: [str; 2] = [str("a"), str("b")]
        let mut xs: [[str; 2]] = []
        xs.push(arr)
    }
    let mut lists: [[str]; 2] = [[], []]
    add_to(&mut lists, "hi")
}
"#,
    );

    // All unsafe or invalid array patterns must be rejected
    for (label, bad_src) in [
        (
            "arr_stack_escape_int",
            "fn main() { let mut r: &int? = none; if true { let a: [int; 2] = [1, 2]; r = &a[0] }; print(r) }",
        ),
        (
            "arr_stack_escape_user",
                "struct U { name: str }\nfn main() { let mut r: &U? = none; if true { let a: [U; 1] = [U(name: str(\"hi\"))]; r = &a[0] }; print(r) }",
        ),
        (
            "arr_stack_escape_str",
                "fn main() { let mut r: &str = \"\"; if true { let a: [str; 2] = [str(\"hi\"), str(\"yo\")]; r = &a[0] }; print(r) }",
        ),
        (
            "arr_stack_escape_get",
            "fn main() { let mut r: &str? = none; if true { let a: [str; 2] = [str(\"hi\"), str(\"yo\")]; r = a.get(0) }; print(r) }",
        ),
        (
            "arr_stack_escape_for_ref",
            "fn main() { let mut r: &str = \"\"; if true { let a: [str; 2] = [str(\"hi\"), str(\"yo\")]; for s in &a { r = s } }; print(r) }",
        ),
        (
            "arr_stack_escape_for_mut",
            "fn main() { let mut r: &int? = none; if true { let mut a: [int; 2] = [1, 2]; for x in &mut a { r = x } }; print(r) }",
        ),
        (
            "arr_return_local_ref",
            "fn bad() -> &int { let a: [int; 2] = [1, 2]; return &a[0] }\nfn main() {}",
        ),
        (
            "arr_move_while_borrowed",
            "fn eat(a: [str; 2]) -> usize { return a.len() }\nfn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; let r = &a[0]; let _ = eat(a); print(r) }",
        ),
        (
            "arr_repeat_non_copy_str",
                "fn main() { let a = [str(\"hi\"); 2]; print(a) }",
        ),
        (
            "arr_repeat_non_copy_struct",
            "struct S { x: int }\nfn main() { let a = [S(x: 1); 2]; print(a.len()) }",
        ),
        (
            "arr_repeat_non_copy_mut_ref",
            "fn main() { let mut x = 1; let a = [&mut x; 2]; print(a.len()) }",
        ),
        (
            "arr_move_elem_out",
            "fn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; let s = a[0]; print(s) }",
        ),
        (
            "arr_print_elem_eat",
            "fn eat(a: [str; 2]) -> usize { return a.len() }\nfn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; print(a[0], eat(a)) }",
        ),
        (
            "arr_eq_eat",
            "fn echo(a: [str; 2]) -> [str; 2] { return [str(\"x\"), str(\"y\")] }\nfn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; print(a == echo(a)) }",
        ),
        (
            "arr_assign_eat",
            "fn eat(a: [str; 2]) -> str { return str(\"x\") }\nfn main() { let mut a: [str; 2] = [str(\"a\"), str(\"b\")]; a[0] = eat(a) }",
        ),
        (
            "arr_compound_mut_self",
            "fn mut_a(a: &mut [int; 3]) -> int { a[0] = 9; return 1 }\nfn main() { let mut a: [int; 3] = [1, 2, 3]; a[0] += mut_a(&mut a) }",
        ),
        (
            "arr_const_oob",
            "fn main() { let a: [int; 3] = [1, 2, 3]; print(a[3]) }",
        ),
        (
            "arr_const_oob_zero",
            "fn main() { let a: [int; 0] = []; print(a[0]) }",
        ),
        (
            "arr_wrong_len",
            "fn main() { let a: [int; 2] = [1, 2, 3]; print(a) }",
        ),
        (
            "arr_infinite_size_direct",
            "struct N { xs: [N; 2] }\nfn main() {}",
        ),
        (
            "arr_infinite_size_indirect",
            "struct A { b: B }\nstruct B { xs: [A; 2] }\nfn main() {}",
        ),
        (
            "arr_too_large_nested",
            "fn main() { let a = [[0u8; 2048]; 2048]; print(a.len()) }",
        ),
        (
            "arr_too_large_struct",
            "struct Big { d: [u8; 65536] }\nfn f(x: &[Big; 100]) { print(x.len()) }\nfn main() {}",
        ),
        (
            "arr_ref_to_list_ref",
            "fn f(xs: &mut [int]) { xs.push(1) }\nfn main() { let mut a: [int; 3] = [1, 2, 3]; f(&mut a) }",
        ),
        (
            "arr_no_push",
            "fn main() { let mut a: [int; 2] = [1, 2]; a.push(3) }",
        ),
        (
            "arr_repeat_borrow_lock",
            "fn eat(s: str) -> usize { return s.len() }\nfn main() { let s = str(\"long\"); let a = [&s; 2]; let _ = eat(s); print(a[0]) }",
        ),
        (
            "arr_struct_total_too_big",
            "struct S { a: [u8; 2000000], b: [u8; 2000000], c: [u8; 2000000], d: [u8; 2000000], e: [u8; 2000000] }\nfn main() {}",
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn borrow_stored_in_callers_data_stays_locked_until_the_function_ends() {
    const PRE: &str = "struct Holder { view: &int }\nstruct Out { to: &mut [&int] }\nfn put(l: &[int], out: &mut [&int] from l) { out.push(&l[0]) }\nfn first(v: &mut [&int]) -> &mut &int { return &mut v[0] }\n";
    for (label, func) in [
        ("push", "fn f(l: &mut [int], out: &mut [&int] from l) { out.push(&l[0]); l.push(1) }"),
        ("whole list", "fn f(l: &mut [int], out: &mut [&[int]] from l) { out.push(&*l); l.push(1) }"),
        ("pop", "fn f(l: &mut [[int]], out: &mut [&[int]] from l) { out.push(&l[0]); let x = l.pop() else { return }; print(x.len()) }"),
        ("field", "fn f(l: &mut [int], out: &mut Holder from l) { out.view = &l[0]; l.push(1) }"),
        ("map", "fn f(l: &mut [int], out: &mut [int: &int] from l) { out[1] = &l[0]; l.push(1) }"),
        ("call", "fn f(l: &mut [int], out: &mut [&int] from l) { put(l, out); l.push(1) }"),
        ("moved pointer", "fn f(l: &mut [int], out: &mut [&int] from l) { let o = out; o.push(&l[0]); l.push(1) }"),
        ("inner block", "fn f(l: &mut [int], out: &mut [&int] from l) { if true { let o = &mut *out; o.push(&l[0]) }; l.push(1) }"),
        ("by value", "fn f(l: &mut [int], o: Out from l) { o.to.push(&l[0]); l.push(1) }"),
        ("returned pointer", "fn f(l: &mut [int], out: &mut [&int] from l) { let s = first(out); *s = &l[0]; l.push(1) }"),
        ("mutable", "fn f(l: &mut [int], out: &mut [&mut int] from l) { out.push(&mut l[0]); l[0] = 5 }"),
    ] {
        let src = format!("{PRE}{func}\nfn main() {{}}").replace("; ", "\n").replace("{ ", "{\n");
        check_any_err(&src, label);
    }
    for func in [
        "fn f(l: &mut [int], out: &mut [&int] from l) { l.push(1); out.push(&l[0]); print(l.len()) }",
        "fn f(l: &mut [int], out: &mut [&int] from l) { if l.len() > 3 { out.push(&l[0]); return }; l.push(1) }",
        "fn f(l: &mut [str], out: &mut [str]) { out.push(l[0].copy()); l.push(\"b\".copy()) }",
        "fn f(l: &[int], out: &mut [&int] from l) { out.push(&l[0]); out.push(&l[1]); print(l.len()) }",
    ] {
        check_ok(&format!("{PRE}{func}\nfn main() {{}}").replace("}; ", "}\n").replace("; ", "\n").replace("{ ", "{\n"));
    }
    check_ok(
        "struct B { n: str }\nfn touch(b: &mut B) { b.n = str(\"ok\") }\nfn main() { let mut ob = B(n: str(\"x\")); if true { let mut v1 = [str(\"a\")]; let v2 = &mut v1; ob.n = v2.pop() else { return } }; touch(&mut ob) }",
    );
}

#[test]
fn recursive_types_loop_reassign_and_self_move() {
    // 1. All valid automatic recursive types + loop move-then-reassign
    let reg = check_ok(
        r#"
struct Node { value: int, next: Node? }
struct BTree { value: int, left: BTree?, right: BTree? }
struct Tree { n: int, kids: [Tree] }
struct MNode { v: int, next: [int: MNode] }
struct PairArr { xs: [PairArr?; 2] }
struct MutA { b: MutB }
struct MutB { a: MutA? }
struct Arg { val: Expr }
enum Expr {
    Num(int),
    Add(Expr, Expr),
    Opt(Expr?),
    Call([Arg]),
    Pair([Expr; 2]),
}

fn grow(s: str) -> str { return s }

fn main() {
    let mut head: Node? = none
    for i in 0..5 {
        head = Node(value: i, next: head)
    }
    let mut t = Tree(n: 0, kids: [])
    for i in 1..5 {
        t = Tree(n: i, kids: [t])
    }
    let mut s = str("hi")
    for i in 0..3 {
        s = grow(s)
    }
    let mut cur = head.take()
    while cur.is_some() {
        let mut node = cur.take() else { break }
        cur = node.next.take()
    }
    let e = Expr.Add(Expr.Num(1), Expr.Opt(Expr.Call([Arg(val: Expr.Pair([Expr.Num(2), Expr.Num(3)]))])))
    let a = MutA(b: MutB(a: none))
    let pa = PairArr(xs: [none, none])
    let mn = MNode(v: 1, next: [:])
    let bt = BTree(value: 1, left: none, right: none)
    print(s, t.n, a.b.a.is_none(), pa.xs.len(), mn.v, bt.value, e == e)
}
"#,
    );
    // Verify boxing policy: `Tree?` and `MNode?` are NOT boxed because they recurse through `[T]`/`[K: T]`.
    assert!(reg.is_boxed_optional(&Type::Struct("Node".into())));
    assert!(reg.is_boxed_optional(&Type::Struct("BTree".into())));
    assert!(reg.is_boxed_optional(&Type::Struct("PairArr".into())));
        assert!(reg.is_boxed_optional(&Type::Struct("MutA".into())));
    assert!(reg.is_boxed_optional(&Type::Enum("Expr".into())));
        assert!(!reg.is_boxed_optional(&Type::Struct("Tree".into())));
    assert!(!reg.is_boxed_optional(&Type::Struct("MNode".into())));
    assert!(!reg.is_boxed_optional(&Type::Ref {
        mutable: false,
        inner: Box::new(Type::Struct("Node".into())),
    }));

    // 2. Unconstructible recursive types (no base case) and unbreakable inline cycles must be rejected
    for (label, bad_src) in [
        ("uninhabited_enum_self", "enum E { X(E) }\nfn main() {}"),
        ("uninhabited_enum_arr", "enum E { A([E; 2]) }\nfn main() {}"),
        ("uninhabited_mutual", "struct A { e: E }\nenum E { X(A) }\nfn main() {}"),
        ("infinite_size_direct", "struct Bad { x: Bad }\nfn main() {}"),
        ("infinite_size_mutual", "struct A { b: B }\nstruct B { a: A }\nfn main() {}"),
        ("infinite_size_arr", "struct N { n: [N; 2] }\nfn main() {}"),
    ] {
        check_any_err(bad_src, label);
    }

    // 3. Self-cycles via assignment/push/map must be rejected (cannot move container into itself)
    for (label, bad_src) in [
        (
            "self_assign_next",
            "struct Node { v: int, next: Node? }\nfn main() { let mut n = Node(v: 1, next: none); n.next = n }",
        ),
        (
            "self_push_tree",
            "struct Tree { n: int, kids: [Tree] }\nfn main() { let mut t = Tree(n: 1, kids: []); t.kids.push(t) }",
        ),
        (
            "self_map_set",
            "struct MNode { v: int, next: [int: MNode] }\nfn main() { let mut m = MNode(v: 1, next: [:]); m.next[0] = m }",
        ),
    ] {
        check_any_err(bad_src, label);
    }

    // 4. `when` on `&mut Expr` must reject overwriting `*e` while payload binding `a` or `b` is live
    check_any_err(
        r#"
enum Expr { Num(int), Add(Expr, Expr) }
fn bad(e: &mut Expr) {
    when e {
        Add(a, b) {
            *e = Expr.Num(0)
            print(a == b)
        }
        Num(n) { print(n) }
    }
}
fn main() {}
"#,
        "when_mut_expr_overwrite_while_bound",
    );
    // Overwriting `*e` AFTER `a` and `b` are no longer used is safe (NLL)!
    check_ok(
        r#"
enum Expr { Num(int), Add(Expr, Expr) }
fn ok(e: &mut Expr) {
    when e {
        Add(a, b) {
            print(a == b)
            *e = Expr.Num(0)
        }
        Num(n) { print(n) }
    }
}
fn main() {}
"#,
    );

    // 5. `while` condition moving a variable even when body reassigns it must be rejected
    // because when the condition returns `false`, the body does not run!
    check_any_err(
        r#"
fn stop(s: str) -> bool { return s.len() > 100 }
fn main() {
    let mut s = str("hi")
    while stop(s) {
        s = str("reborn")
    }
    print(s)
}
"#,
        "while_cond_move_used_after_loop",
    );
}

#[test]
fn separate_struct_field_borrows_and_mut_cursor_stepping() {
    // 1. Valid separate-field borrows, reborrows through &mut / &, nested structs, and linked-list walk
    check_ok(
        r#"
struct Counter { items: [int], total: int }
struct User { name: str, nick: str?, age: int }
struct Inner { x: int, y: int }
struct Outer { inner: Inner, other: int }
struct Pair { a: [int], b: [int] }
struct Node { v: int, next: Node? }
struct View { name: &str, count: int }
struct StrPair { a: [&str], b: int }
enum Kind { A([int]), B }
struct Tagged { kind: Kind, other: int }

fn both(a: &mut [int], b: &mut [int]) {
    a.push(1)
    b.push(2)
}
fn first(xs: &[int]) -> &int { return &xs[0] }
fn bump(n: &mut int) -> int { *n += 1; return *n }
fn echo_bump(n: &mut int) -> str { *n += 1; return str("hi") }

fn main() {
    // Separate fields in `for` loops (read and mut)
    let mut c = Counter(items: [1, 2, 3], total: 0)
    for x in &c.items {
        c.total += x
    }
    for x in &mut c.items {
        *x += 1
        c.total += *x
    }

    // Borrow one field while mutating another (direct, .trim(), optional unwrap)
    let mut u = User(name: str("Ada"), nick: str("A"), age: 30)
    let name_ref = &u.name
    u.age += 1
    print(name_ref)
    let trimmed = u.name.trim()
    u.age += 1
    print(trimmed)
    let nick_ref = u.nick else { return }
    u.age += 1
    print(nick_ref)

    // Both fields passed mutably in one call (direct AND through `&mut`)
    let mut p = Pair(a: [1], b: [2])
    both(&mut p.a, &mut p.b)
    let q = &mut p
    both(&mut q.a, &mut q.b)
    let r1 = &mut q.a
    let r2 = &mut q.b
    r1.push(3)
    r2.push(4)
    print(q.a.len(), q.b.len())

    // Rule 6: once `&mut` variable `q2` ends, its broader lock releases while `r3` keeps only `p.a` locked
    let q2 = &mut p
    let r3 = &mut q2.a
    p.b.push(5)
    r3.push(6)

    // Immutable `&` reborrow does not lock the `&` variable itself
    let p2 = Pair(a: [10], b: [20])
    let mut s = &p
    let ra = &s.a
    s = &p2
    p.b.push(7)
    print(ra.len(), s.b.len())

    // Nested struct fields
    let mut o = Outer(inner: Inner(x: 1, y: 2), other: 3)
    let ox = &mut o.inner.x
    o.inner.y += 1
    o.other += 1
    *ox += 1

    // Returned borrow from a field locks only that field
    let fref = first(&p.a)
    p.b.push(*fref)
    print(*fref)

    // Separate fields in print, ==, and two-phase push
    print(u.name, bump(&mut u.age))
    print(u.name == echo_bump(&mut u.age))
    c.items.push(bump(&mut c.total))

    // `when &mut` on one field while mutating a sibling field
    let mut tg = Tagged(kind: Kind.A([1]), other: 0)
    when &mut tg.kind {
        A(v) {
            tg.other += 1
            v.push(2)
        }
        B {}
    }

    // Rule 7: `&mut` cursor reassignment and linked-list walk in a loop
    let mut x = 1
    let mut y = 2
    let mut ptr = &mut x
    let qx = &mut *ptr
    ptr = &mut y
    print(*qx, *ptr)

    let mut head = Node(v: 1, next: Node(v: 2, next: Node(v: 3, next: none)))
    let mut cur = &mut head
    while true {
        cur.v += 10
        let next = &mut cur.next else { break }
        cur = next
    }
    print(head.v)

    // Non-borrow field read out of a struct holding a borrow escapes inner block
    let mut saved_count = 0
    {
        let local = str("temp")
        let vw = View(name: &local, count: 42)
        saved_count = vw.count
    }
    print(saved_count)

    // Copying `&str` out of `q.a[0]` locks `text`, NOT `sp`
    let text = str("hello")
    let mut sp = StrPair(a: [&text], b: 0)
    let spq = &mut sp
    let copied_view = spq.a[0]
    sp.b += 1
    sp.a.push("world")
    print(copied_view)
}
"#,
    );

    // 2. Rejected overlapping field borrows, Rule 4, self-borrows, shadowing, and &mut aliasing
    for (label, bad_src) in [
        (
            "same_field_twice",
            "struct Pair { a: [int], b: [int] }\nfn both(x: &mut [int], y: &mut [int]) {}\nfn main() { let mut p = Pair(a: [], b: []); both(&mut p.a, &mut p.a) }",
        ),
        (
            "prefix_field_overlap",
            "struct Inner { x: int, y: int }\nstruct Outer { inner: Inner, other: int }\nfn main() { let mut o = Outer(inner: Inner(x: 1, y: 2), other: 3); let a = &mut o.inner; print(o.inner.x); a.x = 5 }",
        ),
        (
            "field_vs_whole_move",
            "struct User { name: str, age: int }\nfn eat(u: User) {}\nfn main() { let u = User(name: str(\"a\"), age: 1); let r = &u.name; eat(u); print(r) }",
        ),
        (
            "two_list_items_in_same_field",
            "struct P { a: [int], b: int }\nfn both(x: &mut int, y: &mut int) {}\nfn main() { let mut p = P(a: [1, 2], b: 0); both(&mut p.a[0], &mut p.a[1]) }",
        ),
        (
            "list_item_then_push_same_field",
            "struct P { a: [int], b: int }\nfn main() { let mut p = P(a: [1, 2], b: 0); let r = &p.a[0]; p.a.push(3); print(*r) }",
        ),
        (
            "rule4_inner_borrow_not_narrowed",
            "struct SP { a: [&str], b: int }\nfn eat(s: str) {}\nfn main() { let text = str(\"hello-long\"); let mut p = SP(a: [&text], b: 0); let q = &mut p; let n = q.a[0]; eat(text); print(n) }",
        ),
        (
            "transitive_liveness_via_reborrow_push",
            "struct SP { a: [&str], b: int }\nfn eat(s: str) {}\nfn main() { let text = str(\"hello-long\"); let mut p = SP(a: [], b: 0); let q = &mut p; let r = &mut q.a; r.push(&text); eat(text); print(q.a[0]) }",
        ),
        (
            "same_block_shadow_keeps_referenced_borrow_alive",
            "struct V { name: &str }\nfn eat(s: str) {}\nfn main() { let s = str(\"hello-long\"); let v = V(name: &s); let p = &v; let v = V(name: \"x\"); eat(s); print(p.name, v.name) }",
        ),
        (
            "self_borrow_field_assign",
            "struct R { a: &[int], b: [int] }\nfn main() { let x = [1]; let mut r = R(a: &x, b: [2]); r.a = &r.b; print(r.a.len()) }",
        ),
        (
            "self_borrow_through_mut_ref",
            "struct R { a: &[int], b: [int] }\nfn main() { let x = [1]; let mut r = R(a: &x, b: [2]); let q = &mut r; q.a = &q.b; print(q.a.len()) }",
        ),
        (
            "reassign_mut_ref_while_slot_borrowed",
            "fn main() { let mut x = 1; let mut y = 2; let mut p = &mut x; let pp = &p; p = &mut y; print(**pp) }",
        ),
        (
            "reassign_mut_ref_to_same_target_while_reborrowed",
            "fn main() { let mut x = 1; let mut p = &mut x; let q = &mut *p; p = &mut x; print(*q, *p) }",
        ),
        (
            "for_field_mutate_same_field",
            "struct C { items: [int], total: int }\nfn main() { let mut c = C(items: [1, 2], total: 0); for x in &c.items { c.items.push(x) } }",
        ),
        (
            "when_field_overwrite_same_field",
            "enum K { A([int]), B }\nstruct T { k: K, o: int }\nfn main() { let mut t = T(k: K.A([1]), o: 0); when &mut t.k { A(v) { t.k = K.B; v.push(2) } B {} } }",
        ),
        (
            "print_deref_field_while_eating_owner",
                "struct U { name: str, age: int }\nfn eat(u: U) -> int { return u.age }\nfn main() { let mut u = U(name: str(\"hello-long\"), age: 1); let q = &mut u; print(q.name, eat(u)) }",
        ),
        (
            "cmp_deref_field_while_eating_owner",
                "struct U { name: str, age: int }\nfn echo(u: U) -> str { return str(\"hello-long\") }\nfn main() { let mut u = U(name: str(\"hello-long\"), age: 1); let q = &mut u; print(q.name == echo(u)) }",
        ),
        (
            "wrap_struct_holding_mut_ref_locks_target",
            "struct P { a: int, b: int }\nstruct W { r: &mut P }\nfn main() { let mut p = P(a: 1, b: 2); let mut w = W(r: &mut p); let x = &mut w.r.b; p.b += 1; *x += 1 }",
        ),
        (
            "write_ptr_var_through_mut_ref_direct",
            "struct P { n: int, tag: str }\nfn main() { let a = [P(n: 1, tag: str(\"a\"))]; let mut b = [P(n: 2, tag: str(\"b\"))]; let mut v = &a[0]; if true { let r = &mut v; *r = &b[0] }; for i in 0..100 { b.push(P(n: i, tag: str(\"new\"))) }; print(v.n) }",
        ),
        (
            "write_ptr_var_through_mut_ref_call",
            "struct P { n: int, tag: str }\nfn set(r: &mut &P, b: &P) { *r = b }\nfn main() { let a = [P(n: 1, tag: str(\"a\"))]; let mut b = [P(n: 2, tag: str(\"b\"))]; let mut v = &a[0]; set(&mut v, &b[0]); for i in 0..100 { b.push(P(n: i, tag: str(\"new\"))) }; print(v.n) }",
        ),
        (
            "write_ptr_var_through_mut_ref_in_for_loop",
            "struct P { n: int, tag: str }\nfn main() { let a = [P(n: 1, tag: str(\"a\"))]; let mut b = [P(n: 2, tag: str(\"b\"))]; let mut v = &a[0]; for i in 0..1 { let r = &mut v; *r = &b[i]; b.push(P(n: i, tag: str(\"new\"))) }; print(v.n) }",
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn finished_if_condition_borrows_and_swap_method() {
    // 1. Finished condition borrows in if, else-if, else, ternary, when, else-block, and inner-loop vars
    check_ok(
        r#"
fn grow(xs: &mut [int]) -> int {
    xs.push(99)
    return xs.len() as int
}
fn check_val(n: int) -> int? {
    if n > 0 { return n }
    return none
}
fn main() {
    let mut xs = [1, 2]
    let f = &xs[0]
    if *f == 1 {
        xs.push(3)
    }

    let f2 = &xs[0]
    if *f2 == 1 {
        xs.push(4)
    } else {
        print(*f2)
    }

    let f3 = &xs[0]
    if *f3 == 1 {
        print(*f3)
        xs.push(5)
    }

    let f4 = &xs[0]
    if *f4 == 9 {
        xs.push(6)
    } else if *f4 == 1 {
        xs.push(7)
    } else {
        xs.push(8)
    }

    let f5 = &xs[0]
    let y = *f5 == 1 ? grow(&mut xs) : *f5
    print(y)

    let f6 = &xs[0]
    when *f6 {
        1 { xs.push(9) }
        _ { print(*f6) }
    }

    for i in 0..3 {
        let fi = &xs[0]
        if *fi == 1 {
            xs.push(i)
        }
    }

    let f7 = &xs[0]
    let v = check_val(*f7) else {
        xs.push(10)
        return
    }
    print(v)
}
"#,
    );

    // 2. Rejected condition-borrow escapes
    for (label, bad_src) in [
        (
            "used_after_if",
            "fn main() { let mut xs = [1, 2]; let f = &xs[0]; if *f == 1 { xs.push(3) }; print(*f) }",
        ),
        (
            "used_later_in_then",
            "fn main() { let mut xs = [1, 2]; let f = &xs[0]; if *f == 1 { xs.push(3); print(*f) } }",
        ),
        (
            "used_after_if_expr_in_binary",
            "fn main() { let mut xs = [1, 2]; let f = &xs[0]; let y = (if *f == 1 { xs.push(3); 1 } else { 2 }) + *f; print(y) }",
        ),
        (
            "used_after_ternary_in_binary",
            "fn grow(xs: &mut [int]) -> int { xs.push(3); return 1 }\nfn main() { let mut xs = [1, 2]; let f = &xs[0]; let y = (*f == 1 ? grow(&mut xs) : 0) + *f; print(y) }",
        ),
        (
            "outer_borrow_in_for_loop_if",
            "fn main() { let mut xs = [1, 2]; let f = &xs[0]; for i in 0..3 { if *f == 1 { xs.push(3) } } }",
        ),
        (
            "outer_borrow_in_while_cond",
            "fn main() { let mut xs = [1, 2]; let f = &xs[0]; while *f == 1 { xs.push(3) } }",
        ),
        (
            "else_if_cond_mutates_before_using_f",
            "fn grow(xs: &mut [int]) -> int { xs.push(3); return 1 }\nfn main() { let mut xs = [1, 2]; let f = &xs[0]; if *f == 9 { } else if grow(&mut xs) == *f { } }",
        ),
    ] {
        check_any_err(bad_src, label);
    }

    // 3. `.swap(i, j)` valid & rejected cases
    check_ok(
        r#"
struct Boxed { items: [str], arr: [int; 3], count: int }
fn swap_via_ref(xs: &mut [int], a: &mut [int; 3]) {
    xs.swap(0, 1)
    a.swap(0, 2)
}
fn main() {
    let mut xs = [10, 20, 30]
    xs.swap(0, xs.len() - 1)
    let mut b = Boxed(items: [str("a"), str("b")], arr: [1, 2, 3], count: 0)
    let cr = &mut b.count
    b.items.swap(0, 1)
    b.arr.swap(0, 2)
    *cr += 1
    let mut r = &mut xs
    let pp = &mut r
    pp.swap(0, 1)
    swap_via_ref(&mut xs, &mut b.arr)
}
"#,
    );

    for (label, bad_src) in [
        (
            "swap_immutable_list",
            "fn main() { let xs = [1, 2]; xs.swap(0, 1) }",
        ),
        (
            "swap_immutable_array",
            "fn main() { let a: [int; 2] = [1, 2]; a.swap(0, 1) }",
        ),
        (
            "swap_while_borrowed",
            "fn main() { let mut xs = [1, 2]; let r = &xs[0]; xs.swap(0, 1); print(*r) }",
        ),
        (
            "swap_mutating_arg",
            "fn grow(xs: &mut [int]) -> usize { xs.push(9); return 0 }\nfn main() { let mut xs = [1, 2]; xs.swap(0, grow(&mut xs)) }",
        ),
        (
            "swap_wrong_arity",
            "fn main() { let mut xs = [1, 2]; xs.swap(0) }",
        ),
        (
            "swap_non_int_arg",
            "fn main() { let mut xs = [1, 2]; xs.swap(0, true) }",
        ),
        (
            "swap_array_const_oob",
            "fn main() { let mut a: [int; 3] = [1, 2, 3]; a.swap(0, 3) }",
        ),
        (
            "swap_array_const_neg",
            "fn main() { let mut a: [int; 3] = [1, 2, 3]; a.swap(-1, 0) }",
        ),
        (
            "swap_zero_array_const",
            "fn main() { let mut a: [int; 0] = []; a.swap(0, 0) }",
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn when_indirect_ref_multi_binding_keeps_all_borrows() {
    for (label, bad_src) in [
        (
            "when_mut_field_first_binding",
            r#"
enum Shape { Pair(a: [int], b: [int]), Size(w: int, h: int) }
struct Holder { shape: &mut Shape }
fn change(h: Holder) { *h.shape = Shape.Size(4096, 9) }
fn main() {
    let mut shape = Shape.Pair([1, 2, 3], [4])
    let h = Holder(shape: &mut shape)
    when h.shape {
        Pair(a, b) {
            change(h)
            a.push(7)
            print(a[0])
        }
        Size(w, v) {}
    }
}
"#,
        ),
        (
            "when_imm_field_first_binding",
            r#"
enum Shape { Pair(a: [int], b: [int]), Size(w: int, h: int) }
struct Holder { shape: &Shape }
fn main() {
    let mut shape = Shape.Pair([1, 2, 3], [4])
    let h = Holder(shape: &shape)
    when h.shape {
        Pair(a, b) {
            shape = Shape.Size(4096, 9)
            print(a[0])
        }
        Size(w, v) {}
    }
}
"#,
        ),
        (
            "when_mut_list_elem_first_binding",
            r#"
enum Shape { Pair(a: [int], b: [int]), Size(w: int, h: int) }
fn main() {
    let mut s = Shape.Pair([1, 2, 3], [4])
    let mut xs = [&mut s]
    when xs[0] {
        Pair(a, b) {
            *xs[0] = Shape.Size(4096, 9)
            a.push(7)
            print(a[0])
        }
        Size(w, v) {}
    }
}
"#,
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn when_mut_binds_all_payloads_and_enforces_soundness() {
    // Positive cases: Copy primitives, multiple fields, recursive enum, NLL, &mut params, read-only &s unchanged
    check_ok(
        r#"
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
    Flag(ok: bool, tag: char, count: int)
    Point
}

enum Expr {
    Num(int)
    Add(Expr, Expr)
}

enum Boxed[T] {
    Full(T)
    Empty
}

struct Wrapper {
    shape: Shape
    other: int
}

fn scale(x: &mut float, k: float) { *x *= k }
fn read_f(x: &float) -> float { return *x }
fn swap_f(a: &mut float, b: &mut float) {
    let tmp = *a
    *a = *b
    *b = tmp
}

fn area(s: &Shape) -> float {
    return when s {
        Circle(r) { 3.14 * r * r }
        Rect(w, h) { w * h }
        Flag(_ok, _tag, count) { count as float }
        Point { 0.0 }
    }
}

fn grow_shape(s: &mut Shape) {
    when s {
        Circle(r) {
            *r *= 2.0
            scale(r, 1.5)
            let _v = read_f(r)
        }
        Rect(w, h) {
            *w += 1.0
            *h *= 2.0
            swap_f(w, h)
        }
        Flag(ok, tag, count) {
            *ok = !*ok
            *tag = 'Z'
            *count += 5
        }
        Point {}
    }
}

fn circle_radius(s: &mut Shape) -> &mut float? {
    when s {
        Circle(r) { return r }
        _ { return none }
    }
}

fn double_expr(e: &mut Expr) {
    when e {
        Num(n) { *n *= 2 }
        Add(a, b) {
            double_expr(a)
            double_expr(b)
        }
    }
}

fn bump_boxed[T](b: &mut Boxed[T] from replacement, replacement: T) {
    when b {
        Full(v) { *v = replacement }
        Empty {}
    }
}

fn main() {
    let mut c = Shape.Circle(2.0)
    when &mut c {
        Circle(r) { *r *= 2.0 }
        Rect(w, h) { *w += *h }
        Flag(ok, _tag, _n) { *ok = false }
        Point {}
    }
    // NLL: mutating c after last use of r is allowed
    when &mut c {
        Circle(r) {
            *r += 1.0
            c = Shape.Point
        }
        _ {}
    }
    let mut r = Shape.Rect(3.0, 5.0)
    grow_shape(&mut r)
    let _a = area(&r)

    let mut c2 = Shape.Circle(4.0)
    let rad = circle_radius(&mut c2) else { return }
    *rad += 1.0
    print(area(&c2))

    // Disjoint struct sibling field mutation while enum field payload is mutably borrowed
    let mut wrap = Wrapper(shape: Shape.Circle(3.0), other: 0)
    when &mut wrap.shape {
        Circle(rad2) {
            wrap.other += 1
            *rad2 *= 2.0
        }
        _ {}
    }

    let mut expr = Expr.Add(Expr.Num(1), Expr.Num(2))
    double_expr(&mut expr)

    let mut bi = Boxed.Full(10)
    bump_boxed(&mut bi, 20)
    let mut bs = Boxed.Full(str("a"))
    bump_boxed(&mut bs, str("b"))
}
"#,
    );

    // Soundness refusals with `when &mut` on Copy primitives and recursive payloads
    for (label, bad_src) in [
        (
            "mutate_enum_while_prim_payload_live",
            r#"
enum Shape { Circle(r: float), Point }
fn main() {
    let mut s = Shape.Circle(2.0)
    when &mut s {
        Circle(r) {
            s = Shape.Point
            *r = 3.0
        }
        Point {}
    }
}
"#,
        ),
        (
            "mutate_enum_while_second_prim_payload_live",
            r#"
enum Shape { Rect(w: float, h: float), Point }
fn main() {
    let mut s = Shape.Rect(2.0, 3.0)
    when &mut s {
        Rect(w, h) {
            *w = 1.0
            s = Shape.Point
            *h = 4.0
        }
        Point {}
    }
}
"#,
        ),
        (
            "read_enum_while_prim_payload_live",
            r#"
enum Shape { Circle(r: float), Point }
fn peek(s: &Shape) -> int { return 0 }
fn main() {
    let mut s = Shape.Circle(2.0)
    when &mut s {
        Circle(r) {
            let _ = peek(&s)
            *r = 3.0
        }
        Point {}
    }
}
"#,
        ),
        (
            "return_prim_payload_ref_past_local_enum",
            r#"
enum Shape { Circle(r: float), Point }
fn leak() -> &mut float {
    let mut s = Shape.Circle(2.0)
    when &mut s {
        Circle(r) { return r }
        Point {
            let mut f = 0.0
            return &mut f
        }
    }
}
fn main() { let _ = leak() }
"#,
        ),
        (
            "store_prim_payload_ref_in_outer_scope",
            r#"
enum Shape { Circle(r: float), Point }
fn main() {
    let mut base = 1.0
    let mut out = &mut base
    if true {
        let mut s = Shape.Circle(2.0)
        when &mut s {
            Circle(r) { out = r }
            Point {}
        }
    }
    print(*out)
}
"#,
        ),
        (
            "alias_same_binding_twice_in_call",
            r#"
enum Shape { Rect(w: float, h: float), Point }
fn swap_f(a: &mut float, b: &mut float) { let t = *a; *a = *b; *b = t }
fn main() {
    let mut s = Shape.Rect(2.0, 3.0)
    when &mut s {
        Rect(w, _h) { swap_f(w, w) }
        Point {}
    }
}
"#,
        ),
        (
            "mutate_recursive_enum_while_child_live",
            r#"
enum Expr { Num(int), Add(Expr, Expr) }
fn bump(e: &mut Expr) {
    when e {
        Num(n) { *n += 1 }
        Add(a, b) { bump(a); bump(b) }
    }
}
fn main() {
    let mut e = Expr.Add(Expr.Num(1), Expr.Num(2))
    when &mut e {
        Add(a, _b) {
            e = Expr.Num(0)
            bump(a)
        }
        Num(_) {}
    }
}
"#,
        ),
        (
            "mutate_enum_while_returned_ref_from_helper_live",
            r#"
enum Shape { Circle(r: float), Point }
fn circle_r(s: &mut Shape) -> &mut float? {
    when s {
        Circle(r) { return r }
        Point { return none }
    }
}
fn main() {
    let mut s = Shape.Circle(2.0)
    let r = circle_r(&mut s) else { return }
    s = Shape.Point
    *r = 9.0
}
"#,
        ),
        (
            "mutate_enum_while_when_expr_ref_live",
            r#"
enum Shape { Circle(r: float), Point }
fn main() {
    let mut fallback = 0.0
    let mut s = Shape.Circle(2.0)
    let r = when &mut s {
        Circle(rad) { rad }
        Point { &mut fallback }
    }
    s = Shape.Point
    *r = 5.0
}
"#,
        ),
        (
            "when_mut_on_immutable_enum",
            r#"
enum Shape { Circle(r: float), Point }
fn main() {
    let s = Shape.Circle(2.0)
    when &mut s {
        Circle(r) { *r = 3.0 }
        Point {}
    }
}
"#,
        ),
        (
            "store_shorter_lived_ref_into_enum_ref_payload",
            r#"
enum RefE { Val(&int), Empty }
fn main() {
    let outer = 1
    let mut e = RefE.Val(&outer)
    if true {
        let inner = 2
        when &mut e {
            Val(r) { *r = &inner }
            Empty {}
        }
    }
}
"#,
        ),
        (
            "mutate_param_enum_while_prim_payload_live",
            r#"
enum Shape { Circle(r: float), Point }
fn bad(s: &mut Shape) {
    when s {
        Circle(r) {
            *s = Shape.Point
            *r = 5.0
        }
        Point {}
    }
}
fn main() { let mut s = Shape.Circle(1.0); bad(&mut s) }
"#,
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn assert_builtin_checking_and_shadowing() {
    check_ok(
        r#"
fn main() {
    let x = 5
    assert(x == 5)
    assert(x > 0, "must be positive")
    let msg = str("owned message")
    assert(x > 0, msg)
    assert(x > 0, &msg)
    let mut m = str("mut message")
    let mr = &mut m
    assert(x > 0, mr)
    mr.push_str("!")
    assert(x > 0, f"got {x} and {msg}")
    print(msg, m)
}
"#,
    );

    // User-defined `fn assert` shadows built-in `assert`
    check_ok(
        r#"
fn assert(x: int) -> int { return x + 1 }
fn main() {
    let y: int = assert(41)
    let f: fn(int) -> int = assert
    print(y, f(1))
}
"#,
    );

    // Generic user-defined `fn assert[T]` shadows built-in `assert`
    check_ok(
        r#"
fn assert[T](x: T) -> T { return x }
fn main() {
    let a: int = assert(7)
    let b: &str = assert("ok")
    print(a, b)
}
"#,
    );

    // Local variable shadows built-in `assert`
    check_ok(
        r#"
fn main() {
    let assert = 10
    print(assert)
}
"#,
    );

    for (label, bad_src) in [
        ("assert_no_args", "fn main() { assert() }"),
        ("assert_three_args", "fn main() { assert(true, \"a\", \"b\") }"),
        ("assert_named_arg", "fn main() { assert(cond: true) }"),
        ("assert_non_bool_cond", "fn main() { assert(123) }"),
        ("assert_non_str_msg", "fn main() { assert(true, 123) }"),
        ("assert_as_value", "fn main() { let f = assert }"),
        ("assert_returns_void", "fn main() { let x: int = assert(true) }"),
        (
            "assert_msg_violates_active_borrow",
            r#"
fn main() {
    let mut s = str("a")
    let p = &s
    assert(true, { s = str("b"); "fail" })
    print(p)
}
"#,
        ),
        (
            "assert_msg_reads_mutably_borrowed_str",
            r#"
fn main() {
    let mut s = str("a")
    let p = &mut s
    assert(true, s)
    p.push_str("!")
}
"#,
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

#[test]
fn numeric_math_and_overflow_methods_checked() {
    check_ok(
        r#"
fn main() {
    let f: float = -3.5
    let rf = &f
    let _a: float = f.abs()
    let _b: float = f.sqrt()
    let _c: float = f.floor()
    let _d: float = f.ceil()
    let _e: float = f.round()
    let _g: float = f.min(2.0)
    let _h: float = rf.max(1.0)

    let mut f32v: f32 = -2.25
    let rf32 = &mut f32v
    let _fb: f32 = rf32.min(5.0)
    let _fa: f32 = f32v.abs().sqrt().floor().ceil().round().min(1.0).max(0.0)

    let s8: i8 = -5
    let s16: i16 = -5
    let s32: i32 = -5
    let s64: int = -5
    let sis: isize = -5
    let s128: i128 = -5
    print(s8.abs(), s16.abs(), s32.abs(), s64.abs(), sis.abs(), s128.abs())
    print(s8.min(1), s16.max(1), s32.min(1), s64.max(1), sis.min(1), s128.max(1))

    let u8v: u8 = 5
    let u16v: u16 = 5
    let u32v: u32 = 5
    let u64v: u64 = 5
    let usv: usize = 5
    let u128v: u128 = 5
    print(u8v.min(1), u16v.max(1), u32v.min(1), u64v.max(1), usv.min(1), u128v.max(1))

    let _wa: i8 = s8.wrapping_add(1)
    let _ws: u8 = u8v.wrapping_sub(10)
    let _wm: i128 = s128.wrapping_mul(2)
    let _ca: i8? = s8.checked_add(1)
    let _cs: u128? = u128v.checked_sub(10)
    let _cm: usize? = usv.checked_mul(2)
    let _sa: i64 = s64.saturating_add(1)
    let _ss: u16 = u16v.saturating_sub(10)
    let _sm: isize = sis.saturating_mul(2)
}
"#,
    );

    for (label, bad_src) in [
        ("unsigned_u8_no_abs", "fn main() { let x: u8 = 5; let _ = x.abs() }"),
        ("unsigned_u64_no_abs", "fn main() { let x: u64 = 5; let _ = x.abs() }"),
        ("unsigned_usize_no_abs", "fn main() { let x: usize = 5; let _ = x.abs() }"),
        ("unsigned_u128_no_abs", "fn main() { let x: u128 = 5; let _ = x.abs() }"),
        ("float_no_wrapping_add", "fn main() { let x = 1.0; let _ = x.wrapping_add(1.0) }"),
        ("float_no_checked_add", "fn main() { let x = 1.0; let _ = x.checked_add(1.0) }"),
        ("float_no_saturating_add", "fn main() { let x = 1.0; let _ = x.saturating_add(1.0) }"),
        ("int_no_sqrt", "fn main() { let x = 4; let _ = x.sqrt() }"),
        ("int_no_floor", "fn main() { let x = 4; let _ = x.floor() }"),
        ("float_min_type_mismatch", "fn main() { let a: f64 = 1.0; let b: f32 = 2.0; let _ = a.min(b) }"),
        ("int_min_type_mismatch", "fn main() { let a: i32 = 1; let b: i64 = 2; let _ = a.min(b) }"),
        ("wrapping_type_mismatch", "fn main() { let a: u8 = 1; let b: u16 = 2; let _ = a.wrapping_add(b) }"),
        ("checked_type_mismatch", "fn main() { let a: i8 = 1; let b: u8 = 2; let _ = a.checked_mul(b) }"),
        ("abs_extra_arg", "fn main() { let a = -1; let _ = a.abs(1) }"),
        ("min_missing_arg", "fn main() { let a = 1; let _ = a.min() }"),
        ("min_named_arg", "fn main() { let a = 1; let _ = a.min(other: 2) }"),
        ("float_min_named_arg", "fn main() { let a = 1.0; let _ = a.min(other: 2.0) }"),
        (
            "int_min_mutates_receiver_in_arg",
            "fn bump(x: &mut int) -> int { *x += 1; return *x }\nfn main() { let mut x = 1; let _ = x.min(bump(&mut x)) }",
        ),
        (
            "float_max_mutates_receiver_in_arg",
            "fn bump(x: &mut float) -> float { *x += 1.0; return *x }\nfn main() { let mut x = 1.0; let _ = x.max(bump(&mut x)) }",
        ),
    ] {
        check_any_err(bad_src, label);
    }
}

/// Everything that `kraken check` writes about a mistake: the places, the notes and the help. The other
/// files in `tests/programs` only have the message itself.
#[test]
fn mistakes_come_with_places_and_help() {
    let all = programs(include_str!("../../tests/programs/messages.txt"));
    assert!(all.len() > 30);
    for (name, src, want) in all {
        let first = if src.starts_with("--- ") { "" } else { "--- main.kr\n" };
        let project = project_in(&format!("{first}{src}"));
        // What the parser says comes alone, as in `kraken check`.
        let mut errors: Vec<Diagnostic> = project.errors().cloned().collect();
        if errors.is_empty() {
            errors = project.check().2;
        }
        let errors: Vec<String> = errors.iter().map(|error| project.render(error)).collect();
        let text = errors.join("\n\n").replace("/no-such-folder/", "");
        let text: Vec<&str> = text.lines().map(str::trim_end).collect();
        assert_eq!(text.join("\n"), want, "{name}");
    }
}

/// A value that ends up pointing into itself is found wherever it is declared: with 0 to 5 parameters in
/// front of it, and 0 to 6 other variables between it and the pointer to it.
#[test]
fn a_pointer_into_itself_is_found_at_every_distance() {
    let head = r#"
struct T { a: [&str], b: [str] }
struct F { a: &mut [&str], b: &[str] }
fn new_t() -> T { return T(a: [], b: [str("a text that is long enough for the heap")]) }
fn view(t: &mut T) -> F from t { return F(a: &mut t.a, b: &t.b) }
fn keep(f: &mut F) { f.a.push(&f.b[0]) }
"#;
    let wrong = [
        "f = view(&mut t)\n keep(&mut f)",
        "f = view(&mut t)\n let g = &mut f\n keep(g)",
        "f = F(a: &mut t.a, b: &t.b)\n keep(&mut f)",
    ];
    let right = "f = F(a: &mut t.a, b: &other.b)\n keep(&mut f)";
    for params in 0..6 {
        for between in 0..7 {
            let params: Vec<String> = (0..params).map(|i| format!("p{i}: int")).collect();
            let between: String = (0..between).map(|i| format!(" let v{i} = {i}\n")).collect();
            let program = |store: &str| {
                format!(
                    "{head}fn go({}) {{\n let other = new_t()\n let mut first = new_t()\n let mut f = view(&mut first)\n\
                     {between} let mut t = new_t()\n {store}\n t.b[0] = str(\"other\")\n print(t.a[0])\n}}\nfn main() {{}}\n",
                    params.join(", "),
                )
            };
            for store in wrong {
                let src = program(store);
                assert_eq!(refused(&src)[0].message, "cannot store a borrow of `t` into `t` itself", "{src}");
            }
            let src = program(right);
            let tokens = lexer::lex(&src).unwrap();
            let found = check(&parser::parse(&tokens).unwrap());
            assert!(found.is_ok(), "{:?}\n{src}", found.err());
        }
    }
}

/// The language gives constants, functions and methods to its own types. A trait can have functions with the same
/// names, and then the ones of the language still count: in the file of the trait, in one that imports it, and in one
/// that doesn't know it.
#[test]
fn an_impl_never_takes_a_built_in_name() {
    let found = |src: &str| {
        let (program, errors) = crate::names::join(&project_in(src));
        assert!(errors.is_empty(), "{errors:?}\n{src}");
        check_with_recovery(&program).1.into_iter().map(|d| d.message).collect::<Vec<String>>()
    };
    let mut names = 0;
    for ty in BUILTIN_TYPES {
        let of_values = wording::built_in_type(ty).expect("it is built in");
        let value = match of_values {
            Type::Str => "str(\"a\")",
            Type::Char => "'a'",
            Type::Bool => "true",
            Type::Float(_) => "1.5",
            _ => "5",
        };
        // `max` is a constant of `int` and also a method of its values, `inf` is only a constant.
        let of_type = crate::types::built_in_members(ty);
        // The methods of a letter are the exception, see `method_by_trait`. The programs in letters_run.txt have own ones.
        let gives_way = |name: &str| crate::types::LetterOp::method(name).is_some();
        let methods = wording::built_in_methods(&of_values).filter(|name| *name != "copy" && !gives_way(name));
        let methods: HashSet<String> = methods.map(str::to_string).collect();
        for name in of_type.iter().chain(&methods).collect::<HashSet<_>>() {
            names += 1;
            // There is no `x()`, so the messages have the type of each value.
            let on_type = format!("    {ty}.{name}.x()\n    {ty}.{name}(65).x()\n");
            let on_value = format!("    let v: {ty} = {value}\n    v.{name}().x()\n");
            let on_value = if methods.contains(name) { on_value } else { String::new() };
            let uses = format!("pub fn uses() {{\n{on_type}{on_value}}}\n");
            let main = "fn main() {}\n";
            let alone = found(&format!("--- main.kr\n{uses}\n{main}"));
            assert!(alone.len() > 1, "{uses}\n{alone:?}");
            for form in ["", "&self"] {
                let shared = format!(
                    "pub struct Mark {{}}\n\npub trait Same {{ fn {name}({form}) -> Mark }}\n\n\
                     impl Same for {ty} {{ fn {name}({form}) -> Mark {{ return Mark() }} }}\n"
                );
                let same = format!("--- same.kr\n{shared}");
                for (place, src) in [
                    ("its file", format!("--- main.kr\n{shared}\n{uses}\n{main}")),
                    ("a file with it", format!("--- main.kr\nimport \"same\"\n\n{uses}\n{main}{same}")),
                    (
                        "a file without it",
                        format!("--- main.kr\nimport \"same\"\nimport \"uses\"\n\n{main}--- uses.kr\n{uses}\n{same}"),
                    ),
                ] {
                    assert_eq!(found(&src), alone, "`{name}({form})` for `{ty}` in {place}");
                }
            }
        }
    }
    assert!(names > 150, "only {names}");
    // `T.max` is the constant too, for a version where `T` is `int`.
    check_ok(
        "trait Lim { fn max(&self) -> int }\nimpl Lim for int { fn max(&self) -> int { return 7 } }\n\
         fn big[T](x: T) -> T { return x < T.max ? T.max : x }\nfn main() { print(big(3)) }",
    );
}

/// `Type.name` can be something else than the function of the trait, and then it is no help.
#[test]
fn the_help_never_names_something_else() {
    let help = |src: &str| {
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        let found = check_with_recovery(&program).1.remove(0);
        (found.message, found.help)
    };
    for (ty, name, owner, value, is_other) in [
        ("float", "inf", "f64", "1.5", true),
        ("Way", "Near", "Way", "Way.Here", true),
        ("float", "create", "f64", "1.5", false),
        ("Way", "create", "Way", "Way.Here", false),
    ] {
        let src = format!(
            "enum Way {{\n    Near(int)\n    Here\n}}\n\ntrait Make {{ fn {name}() -> int }}\n\n\
             impl Make for {ty} {{ fn {name}() -> int {{ return 1 }} }}\n\nfn main() {{ {value}.{name}() }}\n"
        );
        let want = (!is_other).then(|| format!("call it as `{owner}.{name}(...)`"));
        assert_eq!(help(&src), (format!("`{name}` does not take `self`"), want), "{src}");
    }
}

/// A loop doesn't use the `next` of an `impl` yet, so the message says what to write instead.
#[test]
fn a_loop_over_a_type_with_next_from_a_trait_says_what_to_do() {
    let found = |src: &str| {
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        let found = check_with_recovery(&program).1.remove(0);
        (found.message, found.notes, found.help)
    };
    let call = "call it yourself: `while true { let x = value.next() else { break } .. }`";
    let note = "a loop only uses a `next` that is written in the type, and this one is from the trait `Steps`";
    let steps = "trait Steps { fn next(&mut self) -> int? }\nstruct Walk[T] { at: T }\n";
    for (code, over, help) in [
        (
            "impl Steps for Walk[T] { fn next(&mut self) -> int? { return none } }\n\
             fn main() { for x in Walk(at: 1) { print(x) } }",
            "Walk[i64]",
            format!("write it in `Walk` instead of the `impl`, or {call}"),
        ),
        ("fn all[T: Steps](from: T) { for x in from { print(x) } }\nfn main() {}", "T", call.to_string()),
        ("fn all[T: Steps](from: &mut T) { for x in from { print(x) } }\nfn main() {}", "&mut T", call.to_string()),
    ] {
        let want = (format!("cannot iterate over `{over}`"), vec![note.to_string()], Some(help));
        assert_eq!(found(&format!("{steps}{code}")), want, "{code}");
    }
    // This `next` fits no loop, wherever it is written.
    let (_, notes, help) = found(
        "trait Steps { fn next(&mut self, by: int) -> int? }\nstruct Walk { at: int }\n\
         impl Steps for Walk { fn next(&mut self, by: int) -> int? { return by } }\n\
         fn main() { for x in Walk(at: 1) { print(x) } }",
    );
    assert_eq!((notes, help), (vec!["custom iterators need `fn next(&mut self) -> T?`".to_string()], None));
}

/// A generic function that nobody calls is checked by itself, and a mistake that is about its `T` is left out there. A mistake
/// that is one for every type still has to be said, also where a better message takes the place of the first one.
#[test]
fn mistakes_with_pointers_are_said_before_a_generic_function_is_called() {
    let around = "struct Box[T] { value: T }
struct Held[T] { place: &mut T }
fn give[T](v: T) -> T { return v }
fn change[T](r: &mut T from v, v: T) { *r = v }
fn main() { print(1) }";
    let errors = |function: &str| project_in(&format!("--- main.kr\n{around}\n{function}\n")).check().2;
    assert_eq!(errors("").len(), 0);
    let wrong = r#"
    (v: T) -> T { return &mut v }
    (v: T) -> T { return give[T](&mut v) }
    (v: &T) -> T { return &mut *v }
    (v: T) { let u: T = &mut v; give(u) }
    (v: T) { let mut u: T = &mut v; give(u) }
    (v: &[T]) -> T { return &mut v[0] }
    (v: Box[T]) -> T { return &mut v.value }
    (v: &Box[T]) -> Box[T] { return &mut *v }
    (v: [T]) { let u: [T] = &mut v; print(u.len()) }
    (v: T) -> Box[T] { return Box[T](value: &mut v) }
    (xs: [T], v: T) { for x in xs { x = v } }
    (xs: &[T], v: T) { for x in xs { x = v } }
    (xs: &mut [T], v: T) { for x in xs { x = v } }
    (xs: &mut [T], v: T) { for i, x in xs { x = v } }
    (m: &mut [str: T], v: T) { for k, x in m { x = v } }
    (o: T?, v: T) { if let x = o { x = v } }
    (o: &mut T?, v: T) { o = v }
    (o: &mut (T?), v: T) { o = v }
    (o: &mut (T?)) { o = none }
    (r: &mut T, v: T) { r = v }
    (r: &mut T, v: &T) { r = v }
    (r: &mut T, v: &mut T) { r = v }
    (r: &T, v: T) { r = v }
    (b: &mut Box[T], v: T) { b = Box[T](value: v) }
    (b: &Box[T], v: T) { b.value = v }
    (h: &Held[T], v: T) { h.place = v }
    (r: &mut T, v: T) { let q = r; q = v }
    (r: &mut [T]) { r = [] }
    (v: T, w: T) { change[T](&mut v, w) }
    (v: T) { v = v }
    (xs: [T]) { for i, x in xs { i = 5; print(i) } }
    (a: int, xs: [T]) { a = 5; print(xs.len()) }
    (a: &mut int, xs: [T]) { a = 5; print(xs.len()) }
    (a: &mut float, xs: [T]) { a += 5.0; print(xs.len()) }
    (n: int, xs: [T]) -> int { return &mut n }
    (n: int, xs: [T]) { let m: int = &mut n; print(m) }
    (v: T) -> &T { return &v }
    (v: T) -> &mut T { return &mut v }"#;
    for function in wrong.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let method = format!("struct Own[T] {{\n    own: T\n    fn f(&self, {}\n}}", &function[1..]);
        for function in [format!("fn f[T]{function}"), method] {
            assert!(!errors(&function).is_empty(), "accepted: {function}");
        }
    }
}

/// Every suggestion in a message is real code: this makes the change that the help shows, and compiles the program. Where the
/// help says it in words, the file has the program that somebody would write then, with all code from the help in it.
#[test]
fn suggestions_can_be_compiled() {
    let all = programs(include_str!("../../tests/programs/suggestions.txt"));
    assert!(all.len() > 17);
    for (name, src, want) in all {
        let (src, after) = src.split_once("\n//=\n").map_or((src.as_str(), None), |(src, after)| (src, Some(after)));
        let project = project_in(&format!("--- main.kr\n{src}"));
        let errors = project.check().2;
        let said: Vec<String> = errors.iter().map(|error| project.render(error)).collect();
        let said = said.join("\n\n").replace("/no-such-folder/", "");
        let said: Vec<&str> = said.lines().map(str::trim_end).collect();
        assert_eq!(said.join("\n"), want, "{name}");
        let Some(after) = after else {
            assert!(errors.iter().all(|error| !error.change.is_empty()), "{name}: a mistake without a change");
            compiles(name, &with_changes(src, &errors));
            continue;
        };
        follows(name, after, &errors);
    }
}

fn compiles(name: &str, src: &str) {
    let (program, registry, errors) = project_in(&format!("--- main.kr\n{src}")).check_all();
    assert!(errors.is_empty(), "{name}: {:?}\n{src}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    crate::codegen_c::tests::must_compile(&program, &registry);
}

/// Compiles the program that somebody writes after reading `errors`. All code from their helps has to be in it.
fn follows(name: &str, after: &str, errors: &[Diagnostic]) {
    compiles(name, after);
    for help in errors.iter().filter_map(|error| error.help.as_ref()) {
        let (code, text): (Vec<&str>, Vec<&str>) = help.lines().partition(|line| line.starts_with("    "));
        let text = text.join("\n");
        let in_text = text.split('`').skip(1).step_by(2);
        let missing = code.into_iter().map(str::trim).chain(in_text).find(|part| part.split("...").any(|part| !after.contains(part.trim())));
        assert_eq!(missing, None, "{name}: this isn't in the program that does what the help says");
    }
}

/// Mistakes of people who come from another language. Each program is repaired by copying the lines that the messages show,
/// until it compiles. Where one of them says it in words, the file has the program that somebody would write then.
#[test]
fn slips_lead_to_a_program() {
    let all = programs(include_str!("../../tests/programs/slips.txt"));
    assert!(all.len() > 8);
    for (name, src, want) in all {
        let (src, after) = src.split_once("\n//=\n").map_or((src.as_str(), None), |(src, after)| (src, Some(after)));
        let (mut src, mut said) = (src.to_string(), Vec::new());
        loop {
            let project = project_in(&format!("--- main.kr\n{src}"));
            let mut errors: Vec<Diagnostic> = project.errors().cloned().collect();
            if errors.is_empty() {
                let (program, registry, found) = project.check_all();
                if found.is_empty() {
                    crate::codegen_c::tests::must_compile(&program, &registry);
                    break;
                }
                errors = found;
            }
            said.extend(errors.iter().map(|error| project.render(error)));
            if let Some(after) = after {
                follows(name, after, &errors);
                break;
            }
            let copied = with_shown_lines(&src, &errors);
            assert!(copied != src, "{name}: nothing to copy\n{}", said.join("\n\n"));
            src = copied;
        }
        let said = said.join("\n\n").replace("/no-such-folder/", "");
        let said: Vec<&str> = said.lines().map(str::trim_end).collect();
        assert_eq!(said.join("\n"), want, "{name}");
    }
}

/// The program after somebody copied each line that a message shows over the line that it marks.
fn with_shown_lines(src: &str, errors: &[Diagnostic]) -> String {
    let mut lines: Vec<String> = src.lines().map(str::to_string).collect();
    for error in errors {
        let help = error.help.as_deref().unwrap_or_default();
        let shown: Vec<&str> = help.lines().filter_map(|line| line.strip_prefix("    ")).collect();
        let line = &mut lines[src[..error.span.start].matches('\n').count()];
        if let [new] = shown[..] {
            *line = format!("{}{}", " ".repeat(line.len() - line.trim_start().len()), new.trim());
        }
    }
    lines.join("\n")
}

/// The program after all changes that the messages suggest.
fn with_changes(src: &str, errors: &[Diagnostic]) -> String {
    let mut changes: Vec<(Span, String)> = errors.iter().flat_map(|error| error.change.clone()).collect();
    changes.sort_by_key(|(span, _)| std::cmp::Reverse((span.start, span.end)));
    // Two mistakes can have one repair, such as one `mut`.
    changes.dedup();
    changes.into_iter().fold(src.to_string(), |mut out, (span, text)| {
        out.replace_range(span.start..span.end, &text);
        out
    })
}

/// A line that is only a value which nobody uses is a mistake: the end of a long expression on a line of its own, which
/// is then a closure or a calculation of its own, or `==` written for `=`.
#[test]
fn a_line_with_a_value_that_nobody_uses_is_refused() {
    let program = |line: &str| {
        format!(
            "struct Point {{ x: int }}\nfn small(x: int) -> bool {{ return x < 10 }}\n\
             fn main() {{\n    let mut count = 0\n    let x = 5\n    let p = Point(x: 1)\n    let found = small(x)\n{line}\n    \
             print(found, count, x, p.x)\n}}\n"
        )
    };
    let other = "leave it out, or use it".to_string();
    for (line, what, help) in [
        ("    count == 1", "comparison", "to give `count` a new value, write `=` instead of `==`".to_string()),
        ("    p.x == 2", "comparison", "to give `p.x` a new value, write `=` instead of `==`".to_string()),
        // An item of a list that is made on the spot, and a call, can't get a new value.
        ("    [x][0] == 2", "comparison", other.clone()),
        ("    small(x) == true", "comparison", other.clone()),
        ("    small", "name", "to call it, write its values in `( )` after `small`".to_string()),
        ("    (x + 1) * 2", "calculation", other.clone()),
        ("    [x, 1]", "list", other.clone()),
        ("    [\"a\": x]", "map", other.clone()),
        ("    x", "name", other.clone()),
        ("    p.x", "field", other.clone()),
        ("    \"text\"", "text", other.clone()),
        ("    f\"{x}\"", "text", other.clone()),
        ("    x as float", "calculation", other.clone()),
        ("    |y: int| y + x", "closure", other.clone()),
        ("    x > 1 && found", "condition", other.clone()),
        ("    found ? 1 : 2", "calculation", other.clone()),
        // The first line of a block has no line before it to go on with.
        ("    if found {\n        -x\n    }", "calculation", other.clone()),
        ("    if found { 1 } else { 2 }", "value", other.clone()),
    ] {
        let src = program(line);
        let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
        let errors = check(&program).expect_err(&src);
        let found: Vec<_> = errors.iter().filter(|e| e.code == Some("unused-value")).collect();
        assert!(!found.is_empty(), "{line}: {errors:?}");
        assert_eq!((&found[0].message[..], found[0].help.as_deref()), (&format!("nothing uses this {what}")[..], Some(&help[..])), "{line}");
    }
    // A line that starts with an operator was probably meant as the end of the line before. The lines to copy are the
    // two with the operator at the end of the first one.
    let all = |src: &str| {
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        check(&program).expect_err(src)
    };
    let changed = |src: &str, found: &Diagnostic| {
        let mut out = src.to_string();
        let mut change = found.change.clone();
        change.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
        change.iter().for_each(|(span, new)| out.replace_range(span.start..span.end, new));
        out
    };
    // In `- x * 2`, the `-` belongs to the first value only.
    for (line, op) in [
        ("        || small(x + 1)", "||"),
        ("        - x", "-"),
        ("        &x", "&"),
        ("        * x", "*"),
        ("        - x * 2", "-"),
        ("        - x + 1", "-"),
        ("        - (x + 1) * 2", "-"),
        ("        - x as float", "-"),
    ] {
        let src = program(line);
        let found = all(&src).into_iter().find(|e| e.code == Some("unused-value")).expect(line);
        assert_eq!((&found.message[..], found.help.as_deref()), ("this line does nothing", Some(&format!("to go on with the line before, put the `{op}` at its end")[..])), "{line}");
        let labels: Vec<_> = found.labels.iter().map(|l| (&src[l.span.start..l.span.end], &l.message[..])).collect();
        assert_eq!(labels, [(line.trim_start(), "so this is a line of its own"), (")", "the line ends here")], "{line}");
        let joined = format!("    let found = small(x) {op}\n        {}", line.trim_start().strip_prefix(op).unwrap().trim_start());
        assert!(changed(&src, &found).contains(&joined), "{line}: {}", changed(&src, &found));
    }
    // Joining helps only if the line before can go on: not after a value alone such as `print(x)`, whose line would
    // then do nothing either, nor after `break` or a loop. But a line that is the end of the one before it can go on.
    for (before, want) in [
        ("    print(x)", "nothing uses this calculation"),
        ("    for i in 0..2 { print(i) }", "nothing uses this calculation"),
        ("    if found { print(x) }", "nothing uses this calculation"),
        ("        - 1", "this line does nothing"),
    ] {
        let src = program(&format!("{before}\n        - x"));
        let found: Vec<_> = all(&src).into_iter().filter(|e| e.code == Some("unused-value")).map(|e| e.message).collect();
        assert_eq!(found.last().map(String::as_str), Some(want), "{before}");
    }
    // A `*` at the start of such a line is that of a product, so it doesn't need a pointer. After a line that can't go
    // on, it does.
    let first = |src: &str| all(src).remove(0).message;
    assert_eq!(first(&program("    print(x)\n        * x")), "cannot use `*` on `x`, because it isn't a pointer");
    // A `||` there is that of a condition, also if what comes after it uses a pointer from outside, which a closure that
    // is kept couldn't take along.
    let src = "fn ok(age: int, name: &str) -> bool {\n    let ok = age > 18\n        || name == \"Ada\"\n    return ok\n}\n\
               fn main() { print(ok(20, \"Bo\")) }\n";
    let found = all(src);
    assert_eq!(found.iter().map(|e| &e.message[..]).collect::<Vec<_>>(), ["this line does nothing"]);
    assert!(changed(src, &found[0]).contains("    let ok = age > 18 ||\n        name == \"Ada\""), "{}", changed(src, &found[0]));
    // The last line of a function that gives a value needs a `return`. The error that a `return` is missing says so,
    // once, and this one is quiet. But if the function can't get to its end, that error doesn't come, and this one does.
    let codes = |src: &str| all(src).into_iter().map(|e| e.code).collect::<Vec<_>>();
    let main = "\nfn main() { print(f(1, true)) }\n";
    for (body, want) in [
        ("    let y = x * 2\n    y + 1", "missing-return"),
        ("    if x > 1 { x } else if x < 0 { 0 - x } else { 1 }", "missing-return"),
        ("    if c { 5 } else { 6 }", "missing-return"),
        ("    x > 1 ? x : 1", "missing-return"),
        ("    return 3\n    if c { 5 }", "unused-value"),
    ] {
        assert_eq!(codes(&format!("fn f(x: int, c: bool) -> int {{\n{body}\n}}{main}")), [Some(want)], "{body}");
    }
    // After a line that leaves, a `return` in front of the line would never be reached: it goes on with the line before.
    for (head, body, joined, call) in [
        ("fn f(x: int) -> int {", "    return x * 2\n        - 1", "    return x * 2 -\n        1", "f(1)"),
        ("fn f(x: int) -> int fails int {", "    fail 3\n        - 1", "    fail 3 -\n        1", "f(1) else 0"),
    ] {
        let src = format!("{head}\n{body}\n}}\nfn main() {{ print({call}) }}\n");
        let found = all(&src);
        assert_eq!(found.iter().map(|e| (&e.message[..], e.help.as_deref())).collect::<Vec<_>>(), [("this line does nothing", Some("to go on with the line before, put the `-` at its end"))], "{body}");
        assert!(changed(&src, &found[0]).contains(joined), "{body}: {}", changed(&src, &found[0]));
    }
    // The same after a value that ends with `}`, but then there are no lines to copy.
    let found = all("fn main() {\n    let x = 5\n    let y = if x > 1 { 1 } else { 2 }\n        - x\n    print(y)\n}\n");
    assert_eq!((&found[0].message[..], found[0].change.len()), ("this line does nothing", 0));
    // After a line that leaves, nobody gets the value of the last line of a block either.
    for src in [
        "fn main() {\n    let f = |x: int| {\n        return x * 2\n            - 1\n    }\n    print(f(1))\n}\n",
        "fn f(c: bool) -> int {\n    let y = if c {\n        return 5\n            - 1\n    } else { 2 }\n    return y\n}\nfn main() { print(f(true)) }\n",
    ] {
        let found: Vec<_> = all(src).into_iter().map(|e| e.message).collect();
        assert_eq!(found, ["this line does nothing"], "{src}");
    }
    // A constant and a function can't get a new value. In a test, a comparison alone was meant as a check.
    let errors = |src: &str| all(src).into_iter().map(|e| (e.message, e.help)).collect::<Vec<_>>();
    let first_help = |src: &str| errors(src).remove(0).1;
    let constant = first_help("const N: int = 1\nfn main() {\n    print(N)\n    N == 1\n}\n");
    assert_eq!(constant.as_deref(), Some("leave it out, or use it"));
    let call = first_help("fn go() { print(1) }\nfn main() {\n    go\n}\n");
    assert_eq!(call.as_deref(), Some("to call it, write `go()`"));
    for line in ["a == 1", "a != 1", "a > 1 && a < 3", "!(a > 1)"] {
        let test = first_help(&format!("fn main() {{}}\ntest \"one\" {{\n    let a = 1\n    {line}\n}}\n"));
        assert_eq!(test.as_deref(), Some("to check it, write `assert(` in front of it and `)` after it"), "{line}");
    }
    // A value of another type gets the same error alone, which says to add a `return` after it.
    let found = errors("fn f(x: int) -> int {\n    print(x)\n    \"one\"\n}\nfn main() { print(f(1)) }\n");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0.contains("can finish without returning a value"), "{found:?}");
    // `none` alone, and a last line with `;` in an `else` block that has to give a value, have errors of their own that
    // say more.
    let first = |src: &str| errors(src).remove(0);
    let none = first("fn main() {\n    let mut n = 0\n    n += 1\n    none\n    print(n)\n}\n");
    assert_eq!(none.0, "nothing says what could be here instead of `none`");
    let with_semi = "fn may() -> int fails int { fail 1 }\nfn main() {\n    let mut a = 1\n    let n = may() else e {\n        a = e\n        0;\n    }\n    print(a, n)\n}\n";
    assert_eq!(errors(with_semi).into_iter().map(|e| e.0).collect::<Vec<_>>(), ["this block has to give a value of type `i64`, or leave"]);
    // Without the `;`, the last line is the value of the block.
    check_ok(&with_semi.replace("0;", "0"));
    // A value that closes itself doesn't close on such a line either, but at the end of its block.
    let src = "struct Lock {\n    id: int\n    auto fn close(self) { print(self.id) }\n}\nstruct Holder { lock: Lock }\n\
               fn main() {\n    let a = Lock(id: 1)\n    let h = Holder(lock: Lock(id: 2))\n    a\n    h.lock\n    print(3)\n}\n";
    let found: Vec<String> = errors(src).into_iter().map(|e| e.0).collect();
    assert_eq!(found, ["nothing uses this name", "nothing uses this field"]);
    // In a closure, the last line is the value already.
    check_ok("fn main() {\n    let f = |x: int| {\n        let y = x * 2\n        return y + 1\n    }\n    print(f(1))\n}\n");
    // A call does something, also with `try`, `else` or `? :` around it, and so does the value that a block gives.
    check_ok(
        "fn note(x: int) -> int {\n    print(x)\n    return x\n}\nfn ready(x: int) -> bool { return note(x) > 0 }\n\
         fn half(x: int) -> int fails str {\n    if x % 2 == 1 { fail \"odd\" }\n    return x / 2\n}\n\
         fn twice(x: int) -> int fails str {\n    try half(x)\n    note(x)\n    return x * 2\n}\n\
         fn main() {\n    let found = note(1) > 0\n    note(2)\n    found ? note(3) : note(4)\n    found && ready(5)\n    \
         \"7\".parse_int() else 0\n    let y = if found { 1 } else { 2 }\n    let z = when y {\n        1 { \"one\" }\n        _ { \"other\" }\n    }\n    \
         let add = |a: int| a + y\n    if found { note(6) } else { note(7) }\n    print(z, add(1), twice(2) else 0)\n}\n",
    );
}

/// The memory of a text starts with this length. These are texts of that length, with 5 digits for a number and 8 letters for a
/// text. An enum has the average of its variants.
#[test]
fn the_usual_length_of_json_is_known() {
    let src = "import \"std/json\"\nimport { Codable, Encodable, Field, Json } from \"std/json\"\n\
        struct Id { id: int }\n\
        struct None {}\n\
        struct Many { a: str, b: bool, c: float, d: char, e: [int], f: [str: int], g: int?, h: [Id; 2], i: Json, k: Kind }\n\
        struct Said { long_name: int, left_out: int, maybe: str?, tags: [int] }\n\
        impl Codable for Said {\n\
            fn fields() -> [&str: [Field]] {\n\
                return [\"long_name\": [Field.Name(\"q\\\"\")], \"left_out\": [Field.Omit], \"maybe\": [Field.OmitNone], \"tags\": [Field.OmitEmpty]]\n\
            }\n\
        }\n\
        enum Kind { Large, Small }\n\
        enum Shape { Circle(radius: int), Line(int, bool), One(Id) }\n\
        struct Tree { left: [Tree], next: Id?, up: Way }\n\
        enum Way { Up(tree: [Tree]), Down }\n\
        struct Day { n: int }\n\
        impl Encodable for Day { fn encode(&self) -> str { return f\"{self.n}\" } }\n\
        struct Days { first: Day, by: [Day] }\n\
        struct Color { of: [u8; 3] }\n\
        fn main() {}\n";
    let (_, registry, errors) = project_in(&format!("--- main.kr\n{src}")).check();
    assert!(errors.is_empty(), "{errors:?}");
    let usual: [(&str, &[&str]); 10] = [
        ("Id", &[r#"{"id":12345}"#]),
        ("None", &["{}"]),
        ("Many", &[concat!(
            r#"{"a":"abcdefgh","b":false,"c":12.3456,"d":"a","e":[1,2,3,45],"f":{"a":1234},"g":null,"#,
            r#""h":[{"id":12345},{"id":12345}],"i":null,"k":"Large"}"#
        )]),
        ("Said", &[r#"{"q\"":12345}"#]),
        ("Kind", &[r#""Large""#, r#""Small""#]),
        ("Shape", &[
            r#"{"type":"Circle","radius":12345}"#,
            r#"{"type":"Line","value":[12345,false]}"#,
            r#"{"type":"One","value":{"id":12345}}"#,
        ]),
        // What is inside of itself counts as nothing.
        ("Way", &[r#"{"type":"Up","tree":[{},{},{}]}"#, r#"{"type":"Down"}"#]),
        ("Tree", &[r#"{"left":[{},{},{}],"next":null,"up":{"type":"Down","a":123}}"#]),
        ("Days", &[r#"{"first":"abcdefgh","by":[1,2,3,45]}"#]),
        ("Color", &[r#"{"of":[255,128,100]}"#]),
    ];
    for (name, texts) in usual {
        let ty = if registry.structs.contains_key(name) { Type::Struct(name.into()) } else { Type::Enum(name.into()) };
        let length = texts.iter().map(|text| text.len()).sum::<usize>() / texts.len();
        assert_eq!(super::json::usual_length(&registry, &ty, &mut HashMap::new()), length, "{name}: {texts:?}");
    }
}

/// The functions of a trait whose name is taken already don't count. A second trait with a body is checked with the limits
/// of all traits, and that looks each of them up.
#[test]
fn a_trait_with_a_name_that_is_taken() {
    let types = [
        "struct Out { n: int }",
        "struct Out[T] { n: T }",
        "enum Out { Alone }",
        "enum Out[T] { Some(T) }",
        "trait Out { fn go(&mut self) }",
        "trait Out { fn come(&mut self) {} }",
        "trait Out { fn show[U: Debug](&self, u: &U) }",
    ];
    let others = [
        "",
        "trait Visitor { fn opened(&mut self) {} }",
        "trait Visitor { fn opened(&mut self) {} }\nimpl Visitor for Out { fn opened(&mut self) {} }",
        "fn same[Self](s: Self) -> Self { return s }",
        "fn use_it[T: Out](t: &T) {}\nimpl Out for int { fn go(&mut self) {} }",
    ];
    let says = |src: &str, expected: &str| {
        let found = refused(src);
        assert!(found.iter().any(|d| d.message.starts_with(expected)), "{src}\n{found:?}");
    };
    for other in others {
        for (i, one) in types.iter().enumerate() {
            for two in &types {
                says(&format!("{one}\n{two}\n{other}\nfn main() {{}}"), "there are two types called `Out`");
            }
            for (name, is_trait) in [("int", i > 3), ("print", i > 3)] {
                let expected = if is_trait { format!("`{name}` is built in, so a trait can't have that name") } else { "cannot redefine built-in".to_string() };
                says(&format!("{one}\n{other}\nfn main() {{}}").replace("Out", name), &expected);
            }
        }
    }
}
