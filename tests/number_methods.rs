//! A number can have a method that changes it, from an `impl` for it. A loop that checks its positions once before it starts
//! has to see such a call. If it doesn't, it reads or writes outside of the list.

mod common;

use common::{Source, blocks_left, text};

const PROGRAM: &str = include_str!("number_methods/main.kr");
const PRINTS: &str = include_str!("number_methods/main.txt");

/// The same program without the method. Each line keeps its length, so that a crash has the same place.
fn with_assignments() -> String {
    let changes = [
        ("y.step()", "y += 2  "),
        ("at.step()", "at += 2  "),
        ("from.step()", "from += 2  "),
        ("end.step()", "end += 2  "),
        ("p.step()", "*p += 2 "),
    ];
    changes.iter().fold(PROGRAM.to_string(), |code, (call, assignment)| {
        assert!(code.contains(call), "{call}");
        code.replace(call, assignment)
    })
}

/// What a program prints, and its messages with their places.
fn run(code: &str, how: &str) -> (String, String) {
    let out = Source::new("number_methods", code).kraken(&["run", how]);
    (text(&out.stdout), text(&out.stderr))
}

#[test]
fn a_method_that_changes_a_number_counts_like_an_assignment() {
    for how in ["--debug", "--release"] {
        let (printed, messages) = run(PROGRAM, how);
        assert_eq!(printed, PRINTS, "{how}\n{messages}");
        assert_eq!((printed, messages), run(&with_assignments(), how), "{how}");
    }
}

#[test]
fn nothing_outside_of_a_list_is_used() {
    assert_eq!(blocks_left(PROGRAM), (PRINTS.to_string(), 0));
}
