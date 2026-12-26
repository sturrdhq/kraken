use std::collections::{HashMap, HashSet};
struct Bell;
impl Drop for Bell {
    fn drop(&mut self) {
        println!("ring");
    }
}
#[derive(Clone, PartialEq)]
struct Empty;
fn show(name: &str, n: usize) {
    println!("{name} {n}");
}
fn new_one(bell: &mut Bell) {
    *bell = Bell;
}
fn bells() {
    let mut m: HashMap<i64, Bell> = HashMap::new();
    for i in 0..3 {
        m.insert(i, Bell);
    }
    show("three", m.len());
    m.insert(1, Bell);
    show("replaced", m.len());
    new_one(m.get_mut(&1).unwrap());
    show("through a reference", m.len());
    let was_there = m.remove(&2).is_some();
    println!("removed {was_there}");
    let Some(taken) = m.remove(&0) else { return };
    show("taken", m.len());
    let _kept = taken;
    println!("missing {}", m.remove(&7).is_some());
}
fn texts() {
    let mut m: HashMap<String, Bell> = HashMap::new();
    for i in 0..20 {
        m.insert(format!("a key on the heap, number {i}"), Bell);
    }
    show("twenty", m.len());
    m = HashMap::new();
    show("cleared", m.len());
}
fn empties() {
    let mut m: HashMap<String, Empty> = HashMap::new();
    m.insert("one".into(), Empty);
    m.insert("two".into(), Empty);
    let other = m.clone();
    println!(
        "{} {} {} {} {}",
        m == other,
        m.len(),
        m.contains_key("one"),
        m.get("three").is_none(),
        m.get("two").is_some()
    );
    m.insert("three".into(), Empty);
    println!("{}", m == other);
    let mut n = 0;
    for (key, _) in &m {
        n += key.len();
    }
    println!("{n}");
    if m.remove("one").is_some() {
        println!("gone {}", m.len());
    }
}
fn sets() {
    let mut s: HashSet<String> = HashSet::new();
    for i in 0..1000 {
        s.insert(format!("text {}", i % 300));
    }
    println!(
        "{} {} {} {} {} {}",
        s.len(),
        s.insert("text 5".into()),
        s.insert("new".into()),
        s.contains("new"),
        s.remove("new"),
        s.remove("new")
    );
    let big = HashSet::from([1, 2, 3, 3]);
    let small = HashSet::from([3, 4]);
    println!(
        "{} {} {} {}",
        big.len(),
        big.union(&small).count(),
        big.intersection(&small).count(),
        big.difference(&small).count()
    );
    println!(
        "{} {}",
        big == HashSet::from([3, 2, 1]),
        HashSet::from([1, 2]).is_subset(&big)
    );
}
fn main() {
    println!("bells");
    bells();
    println!("texts");
    texts();
    println!("empties");
    empties();
    println!("sets");
    sets();
}
