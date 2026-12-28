//! A function that moves a value out of its block of memory, and later puts one into a block, uses the same block again. It
//! frees it if it doesn't need it, whichever way it ends.

mod common;

use std::fs;
use std::process::Command;

use common::{blocks_left, text};

const EVERY_WAY: &str = include_str!("kept_blocks/every_way.kr");
const PRINTS: &str = include_str!("kept_blocks/every_way.txt");

/// The code in C of each function of a program.
fn in_c(name: &str, code: &str) -> Vec<(String, String)> {
    let dir = std::env::temp_dir().join(format!("kraken_kept_{name}_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.kr");
    fs::write(&file, code).unwrap();
    let made = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("emit-c").arg(&file).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(made.status.success(), "{}", text(&made.stderr));
    let c = text(&made.stdout);
    let pieces = c.split("\n}\n").filter_map(|piece| {
        let (head, body) = piece.split_once(") {\n")?;
        let name = head.rsplit_once("kr_fn_")?.1.split_once('(')?.0;
        Some((name.to_string(), body.to_string()))
    });
    pieces.collect()
}

/// The functions that keep a block.
fn keeping(functions: &[(String, String)]) -> Vec<&str> {
    functions.iter().filter(|(_, body)| body.contains(" = NULL;\n") && body.contains(" kept0_0")).map(|(name, _)| &name[..]).collect()
}

/// It returns early, fails, leaves a loop, has a panic that is caught, also in a task, and moves a value into a closure.
#[test]
fn every_block_is_freed_once_on_every_way() {
    assert_eq!(blocks_left(EVERY_WAY), (PRINTS.to_string(), 0));
}

/// Some of these loops are functions of their own in C, which can't use or free a block of this one.
#[test]
fn loops_over_lists() {
    let prints = include_str!("kept_blocks/loops.txt");
    assert_eq!(blocks_left(include_str!("kept_blocks/loops.kr")), (prints.to_string(), 0));
}

#[test]
fn a_block_is_only_kept_if_it_is_needed_again() {
    let functions = in_c("every_way", EVERY_WAY);
    let kept = keeping(&functions);
    for name in ["insert", "insert_new", "insert_try", "insert_panic", "change", "cut", "turned", "join", "grow"] {
        assert!(kept.contains(&name), "{name} keeps no block: {kept:?}");
    }
    // `sum` never needs one, and `late` has a loop in between that may end the function.
    for name in ["sum", "late", "total", "keys", "main"] {
        assert!(!kept.contains(&name), "{name} keeps a block");
    }
}

/// A call can take a lot of memory, and the ways after it may not need the block. Then it is freed before the call.
#[test]
fn a_call_gets_the_memory_of_a_block_that_may_not_be_needed() {
    let code = r#"struct Item { value: int, next: Item? }
fn list(n: int) -> Item? { return n > 0 ? Item(value: n, next: list(n - 1)) : none }
fn may(at: Item?) -> Item? {
    let item = at else { return list(3) }
    let rest = may(item.next)
    if item.value % 2 == 0 { return rest }
    return Item(value: item.value, next: rest)
}
fn must(at: Item?) -> Item? {
    let item = at else { return list(3) }
    let rest = must(item.next)
    return Item(value: item.value, next: rest)
}
fn before(at: Item?) -> Item? {
    let item = at else { return none }
    if item.value % 2 == 0 { return item.next }
    return Item(value: item.value, next: before(item.next))
}
fn main() {
    let made = before(must(may(list(9))))
    print(made == none)
}
"#;
    assert_eq!(keeping(&in_c("may", code)), ["must", "before"]);
    assert_eq!(blocks_left(code), ("false\n".to_string(), 0));
}

/// Four blocks are the most that a function keeps, and it needs one for each value that it puts back.
#[test]
fn several_blocks_at_once() {
    let code = r#"enum Tree {
    Leaf
    One(Tree)
    Fork(Tree, int, Tree)
}
fn made(n: int) -> Tree { return n <= 0 ? Tree.Leaf : Tree.Fork(made(n - 1), n, made(n - 2)) }
fn turned(t: Tree) -> Tree {
    when t {
        Leaf { return Tree.Leaf }
        One(a) { return Tree.One(Tree.One(turned(a))) }
        Fork(l, n, r) { return Tree.Fork(turned(r), n, turned(l)) }
    }
}
fn thin(t: Tree) -> Tree {
    when t {
        Leaf { return Tree.Leaf }
        One(a) { return Tree.One(thin(a)) }
        Fork(l, n, r) { return n % 2 == 0 ? Tree.One(thin(l)) : Tree.Fork(thin(r), n, Tree.Leaf) }
    }
}
fn shown(t: &Tree) -> str {
    when t {
        Leaf { return str(".") }
        One(a) { return f"[{shown(a)}]" }
        Fork(l, n, r) { return f"({shown(l)}{n}{shown(r)})" }
    }
}
fn main() {
    print(shown(&turned(made(4))))
    print(shown(&thin(turned(turned(made(5))))))
    print(shown(&turned(thin(made(5)))))
}
"#;
    let functions = in_c("several", code);
    assert_eq!(keeping(&functions), ["turned", "thin"]);
    let (_, turned) = functions.iter().find(|(name, _)| name == "turned").unwrap();
    assert!(turned.contains(" kept0_1 = NULL;\n") && !turned.contains(" kept0_2 "), "{turned}");
    let prints = "((.2(.1.))4((.1.)3(.2(.1.))))\n(((.1.)3.)5.)\n(.5(.3(.1.)))\n";
    assert_eq!(blocks_left(code), (prints.to_string(), 0));
}
