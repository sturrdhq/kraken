//! Lists that are written with fixed values: which ones stay in the program, and that nobody can see a difference.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, programs, text, wrong_ones};

const RUN: &str = include_str!("programs/fixed_tables_run.txt");
/// Each function gives C a list in another way, and C changes it.
const C_WRITES: &str = include_str!("programs/fixed_tables_in_c.kr");

/// The C code of a program.
fn c_code(code: &str) -> String {
    let out = Source::new("tables", code).kraken(&["emit-c"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    text(&out.stdout)
}

/// The lines in the C code that begin a table.
fn tables(c: &str) -> Vec<&str> {
    c.lines().filter(|line| line.contains(" _kr_table_") && line.contains("static const")).collect()
}

#[test]
fn a_list_is_the_same_at_every_call() {
    must_run(RUN, 12);
}

#[test]
fn a_list_is_the_same_at_every_call_in_a_release_build() {
    let wrong = wrong_ones(&programs(RUN), |name, code, want| {
        let out = Source::new(name, code).kraken(&["run", "--release"]);
        let printed = text(&out.stdout);
        (printed.lines().ne(want.iter().copied())).then(|| format!("printed {printed}{}", text(&out.stderr)))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn no_list_leaves_memory() {
    let wrong = wrong_ones(&programs(RUN), |_, code, _| {
        let (_, blocks) = blocks_left(code);
        (blocks != 0).then(|| format!("{blocks} blocks stay"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// Whatever changes a list, takes it over or closes something in it gets a new one at each call.
#[test]
fn only_a_list_that_is_read_stays_in_the_program() {
    let wrong = wrong_ones(&programs(RUN), |name, code, _| {
        let has_table = c_code(code).contains(" _kr_table_");
        (has_table != name.starts_with("kept")).then(|| format!("has a table: {has_table}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn a_kept_list_takes_no_memory() {
    let code = "fn sum(f: &fn(int) -> int) -> int {
    let mut n = 0
    for row in [[1, 2], [3, 4]] { for x in row { n += f(x) } }
    return n
}

fn main() { print(sum(|x| x + 1), sum(|x| x * 2)) }
";
    let c = c_code(code);
    let functions = &c[c.find("/* Forward function declarations */").expect("the functions of the program")..];
    assert!(functions.contains(" _kr_table_") && !functions.contains("malloc("), "{functions}");
}

/// A build only compiles again what has other C code, so the names in a function must not depend on the ones before it.
#[test]
fn the_tables_of_each_function_are_counted_from_the_start() {
    let c = c_code(
        "fn one(n: int) -> int { return [3, 4, 5][n] }
fn other(n: int) -> int { return [6, 7, 8][n] + [1, 2][n] }
fn main() { print(one(0), other(1)) }
",
    );
    let number = |line: &&str| line.split_once("_kr_table_")?.1.split_once('[').map(|(number, _)| number.to_string());
    let names: Vec<_> = tables(&c).iter().filter_map(number).collect();
    assert_eq!(names, ["0", "0", "1"], "{:?}", tables(&c));
}

/// The source has a name for the values and writes them once. A table has them once for each place of the name.
/// clang knows the numbers of a table and does several divisions by them at once. On ARM, a loop that needs each result for
/// the next division would take longer that way. In `sum /= d`, it can't do several at once.
#[test]
fn the_result_of_a_division_by_a_table_is_in_a_register() {
    let program = |list: &str, body: &str| {
        format!("fn go(n: int, m: int) -> int {{\n    let by = {list}\n    let mut sum = n\n    {body}\n    return sum\n}}\n\nfn main() {{ print(go(90, 7)) }}\n")
    };
    for (list, body, want, kept) in [
        ("[2, 3, 5]", "for d in by { sum += n / d }", "183\n", 1),
        ("[2, 3, 5]", "for d in by { sum /= d }", "3\n", 0),
        ("[2, 3, 5]", "for d in by { if n % d == 0 { sum += 1 } }", "93\n", 1),
        ("[2, 3, 5]", "for d in by { let r = n % d; sum += r + r * m }", "90\n", 1),
        ("[[2, 3], [5]]", "for row in by { for d in row { sum += n / (d + 1) } }", "157\n", 1),
        ("[2, 3, 5]", "for d in by { sum += n * d }", "990\n", 0),
        ("[2, 3, 5]", "for d in by { sum += d / m }", "90\n", 0),
        ("[2, 3, 5]", "for d in by { sum += d + n / 7 }", "136\n", 0),
        ("[2, 3, m]", "for d in by { sum += n / d }", "177\n", 0),
    ] {
        let code = program(list, body);
        let out = Source::new("divided", &code).kraken(&["run", "--release"]);
        assert_eq!(text(&out.stdout), want, "{code}{}", text(&out.stderr));
        assert_eq!(c_code(&code).matches("__asm__(\"\" : \"+r\"(v").count(), kept, "{code}");
    }
}

/// clang 18 for ARM would calculate `min` and `max` of a table itself, and take the wrong zero.
#[test]
fn a_list_with_a_minus_zero_is_built_at_each_call() {
    let program = |list: &str, value: &str, zero: &str| {
        let loops = format!("let mut least = {zero}\n    for _ in 0..n {{ for x in &numbers {{ least = least.min({value}) }} }}");
        format!(
            "const MINUS = -0.0\n\nstruct Point {{\n    x: float\n    y: float\n}}\n\nfn go(n: int) -> str {{\n    \
             let numbers = {list}\n    {loops}\n    return f\"{{least}}\"\n}}\n\nfn main() {{ print(go(1)) }}\n"
        )
    };
    let zeros = |minus: &str| format!("[0.0, {minus}, {}]", ["0.0"; 14].join(", "));
    for (list, value, zero, want, kept) in [
        (zeros("-0.0"), "x", "0.0", "-0\n", 0),
        (zeros("-0.0f32").replace("0.0,", "0.0f32,"), "x", "0.0f32", "-0\n", 0),
        (zeros("MINUS"), "x", "0.0", "-0\n", 0),
        ("[Point(x: 0.0, y: 1.5), Point(x: -0.0, y: 2.5)]".into(), "x.x", "0.0", "-0\n", 0),
        ("[[0.0, 1.0], [2.0, -0.0]]".into(), "x[1]", "0.0", "-0\n", 0),
        (zeros("0.0"), "x", "0.0", "0\n", 1),
        (zeros("-0.5"), "x", "0.0", "-0.5\n", 1),
    ] {
        let code = program(&list, value, zero);
        for build in ["--debug", "--release"] {
            let out = Source::new("minus_zero", &code).kraken(&["run", build]);
            assert_eq!(text(&out.stdout), want, "{build} {list}{}", text(&out.stderr));
        }
        assert_eq!(tables(&c_code(&code)).len(), kept, "{list}");
    }
}

#[test]
fn a_table_does_not_repeat_many_values() {
    let numbers: Vec<String> = (0..600).map(|n| n.to_string()).collect();
    let array = format!("BIG: [int; 600] = [{}]", numbers.join(", "));
    let program = |top: &str, first: &str, lists: &str, value: &str| {
        format!("{top}\nfn go(i: usize) -> int {{\n    {first}\n    {lists}\n    return {value}\n}}\n\nfn main() {{ print(go(1)) }}\n")
    };
    let local = format!("let {}", array.replace("BIG", "big"));
    let global = format!("const {array}");
    for (code, want, kept) in [
        (program(&global, "", "let rows = [BIG]", "rows[i - 1][i]"), "1\n", 1),
        (program(&global, "", "let rows = [BIG, BIG]", "rows[i][i]"), "1\n", 0),
        (program("", &local, "let rows = [big, big]", "rows[i][i]"), "1\n", 1),
        (program("", &local, "let rows = [big, big, big]", "rows[i][i]"), "1\n", 0),
        (program("", &local, "let rows = [[big], [big]]", "rows[i][0][i]"), "1\n", 3),
        (program("", &local, "let a = [big, big]\n    let b = [big, big]", "a[i][i] + b[i][i]"), "2\n", 1),
    ] {
        let short = code.replace(&numbers.join(", "), "...");
        let out = Source::new("repeated", &code).kraken(&["run"]);
        assert_eq!(text(&out.stdout), want, "{short}{}", text(&out.stderr));
        assert_eq!(tables(&c_code(&code)).len(), kept, "{short}");
    }
}

#[test]
fn an_address_in_a_kept_list_ends_with_it() {
    must_be_refused(include_str!("programs/fixed_tables_refused.txt"), 2);
}

/// Kraken gives C a `const` pointer, but C can still write there: `memchr` turns it into another one.
#[test]
fn c_gets_a_list_of_its_own() {
    let out = Source::new("in_c", C_WRITES).kraken(&["run"]);
    let line = "2 9 2 9 2 9 2 9 2 9 2 9 2 9 2 9 2 9 2 9 2 9 2 9 4 6\n";
    assert_eq!(text(&out.stdout), line.repeat(2), "{}", text(&out.stderr));
    let c = c_code(C_WRITES);
    let tables = tables(&c);
    // Only `only_read` has one, with two lists in it.
    assert_eq!(tables.len(), 3, "{tables:?}");
}

/// A value that becomes a `Json` begins where the call in it begins, and both are noted as calls. Their order came from
/// a hash map, so two functions changed places from one build to the next.
#[test]
fn a_program_gives_the_same_c_code_each_time() {
    const PROGRAM: &str = r#"import { Json } from "std/json"
struct User { tags: [str] }
fn each[T, U](values: &[T], show: fn(&T) -> [U]) -> [U] {
    let mut shown: [U] = []
    for value in values { shown.append(show(value)) }
    return shown
}
fn main() {
    let all = [User(tags: ["a"])]
    let tags: Json = each(&all, |u| u.tags.copy())
    print(tags.to_text())
}
"#;
    let first = c_code(PROGRAM);
    assert!((0..15).all(|_| c_code(PROGRAM) == first), "the same program gave two different ones");
}
