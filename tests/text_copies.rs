//! Copies of texts that are written with `.copy()`.

mod common;

use common::{Source, must_run, text};

#[test]
fn copies_of_texts_give_the_right_values() {
    must_run(include_str!("programs/text_copies_run.txt"), 1);
}

/// The map only makes the copy in `m.get_or_insert(word.copy(), 0)` if the key is new, so the function has none.
#[test]
fn a_known_key_is_not_copied() {
    let keys = ["word.copy()", "yes ? word.copy() : \"x\"", "if yes { word.copy() } else { \"x\" }"];
    for (key, has_copy) in keys.map(|key| (key, false)).into_iter().chain([("yes ? word.copy() : f\"{yes}\"", true)]) {
        let code = format!(
            "fn count(yes: bool, word: &str, m: &mut [str: int]) {{ *m.get_or_insert({key}, 0) += 1 }}\n\n\
             fn main() {{\n    let mut m: [str: int] = [:]\n    count(true, \"a\", &mut m)\n    count(false, \"a\", &mut m)\n    print(m.len())\n}}\n"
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
