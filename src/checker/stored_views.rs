//! A `&` that comes from a `&mut` goes into a list that lives longer. Then the data behind the `&mut` changes, and the list is read.
//! The checker has to refuse that wherever the `&mut` is, however the `&` came from it, and however it got into the list.

use super::check;
use crate::{lexer, parser};

/// What every program has.
const SHARED: &str = "fn view(p: &mut [int]) -> &[int] { return p }
struct Two { a: &mut [&[int]], b: &[int] }
fn put(t: &mut Two) { let v = t.b; t.a.push(v) }";

/// Where the `&mut [int]` is: name, types, what is made before, the start of the block that uses it, the `&mut [int]` itself, the end
/// of the block, and the change afterwards.
const PLACES: &[[&str; 7]] = &[
    ["a variable", "", "let mut data = [1, 2, 3]\nlet mut way = &mut data", "", "way", "", "*way = [7, 8, 9, 10]"],
    ["an item of a list", "", "let mut data = [1, 2, 3]\nlet mut ways = [&mut data]", "", "ways[0]", "", "*ways[0] = [7, 8, 9, 10]"],
    ["an item of a list that is given away", "fn eat(w: [&mut [int]]) { *w[0] = [7, 8, 9, 10] }", "let mut data = [1, 2, 3]\nlet mut ways = [&mut data]", "", "ways[0]", "", "eat(ways)"],
    ["an item of an array", "", "let mut data = [1, 2, 3]\nlet mut ways: [&mut [int]; 1] = [&mut data]", "", "ways[0]", "", "*ways[0] = [7, 8, 9, 10]"],
    ["a value of a map", "", "let mut data = [1, 2, 3]\nlet mut m = [1: &mut data]", "", "m[1]", "", "*m[1] = [7, 8, 9, 10]"],
    ["a field of a value of a map", "struct S { w: &mut [int], n: int }", "let mut data = [1, 2, 3]\nlet mut m = [1: S(w: &mut data, n: 1)]", "", "m[1].w", "", "*m[1].w = [7, 8, 9, 10]"],
    ["an item in a loop", "", "let mut data = [1, 2, 3]\nlet mut ways = [&mut data]", "for w in &mut ways {", "*w", "}", "*ways[0] = [7, 8, 9, 10]"],
    ["a field in an optional", "struct S { w: &mut [int], n: int }", "let mut data = [1, 2, 3]\nlet mut o: S? = S(w: &mut data, n: 1)", "if let s = &mut o {", "s.w", "}", "if let s = &mut o { *s.w = [7, 8, 9, 10] }"],
    ["an optional", "", "let mut data = [1, 2, 3]\nlet mut o: (&mut [int])? = &mut data", "if let s = &mut o {", "s", "}", "if let s = &mut o { *s = [7, 8, 9, 10] }"],
    ["an optional field", "struct S { w: (&mut [int])?, n: int }", "let mut data = [1, 2, 3]\nlet mut o = S(w: &mut data, n: 1)", "if let s = &mut o.w {", "s", "}", "if let s = &mut o.w { *s = [7, 8, 9, 10] }"],
    ["an enum", "enum N { None, Some(w: &mut [int]) }", "let mut data = [1, 2, 3]\nlet mut o = N.Some(w: &mut data)", "when &mut o {\nSome(s) {", "*s", "}\nNone {}\n}", "when &mut o {\nSome(s) { **s = [7, 8, 9, 10] }\nNone {}\n}"],
    ["a field", "struct S { w: &mut [int], n: int }", "let mut data = [1, 2, 3]\nlet mut s = S(w: &mut data, n: 1)", "", "s.w", "", "*s.w = [7, 8, 9, 10]"],
    ["a field of an item", "struct S { w: &mut [int], n: int }", "let mut data = [1, 2, 3]\nlet mut l = [S(w: &mut data, n: 1)]", "", "l[0].w", "", "*l[0].w = [7, 8, 9, 10]"],
    ["an item of a list in a field", "struct S { l: [&mut [int]], n: int }", "let mut data = [1, 2, 3]\nlet mut s = S(l: [&mut data], n: 1)", "", "s.l[0]", "", "*s.l[0] = [7, 8, 9, 10]"],
    ["an item of a list in a field that a method changes", "struct S {\nl: [&mut [int]]\nn: int\nfn set(&mut self) { *self.l[0] = [7, 8, 9, 10] }\n}", "let mut data = [1, 2, 3]\nlet mut s = S(l: [&mut data], n: 1)", "", "s.l[0]", "", "s.set()"],
    ["an item behind a `&mut`", "", "let mut data = [1, 2, 3]\nlet mut l = [&mut data]\nlet p = &mut l", "", "(*p)[0]", "", "*(*p)[0] = [7, 8, 9, 10]"],
    ["an item of an item", "", "let mut data = [1, 2, 3]\nlet mut l = [[&mut data]]", "", "l[0][0]", "", "*l[0][0] = [7, 8, 9, 10]"],
    ["a `&mut` behind an item", "", "let mut data = [1, 2, 3]\nlet mut x = &mut data\nlet mut y = [&mut x]", "", "*y[0]", "", "**y[0] = [7, 8, 9, 10]"],
    ["a field of a struct behind an item", "struct R { l: [int], n: int }", "let mut data = R(l: [1, 2, 3], n: 1)\nlet mut ways = [&mut data]", "", "&mut ways[0].l", "", "ways[0].l = [7, 8, 9, 10]"],
    ["a list in a list", "", "let mut l = [[1, 2, 3]]", "", "&mut l[0]", "", "l[0] = [7, 8, 9, 10]"],
    ["a list in a map", "", "let mut m = [1: [1, 2, 3]]", "", "&mut m[1]", "", "m[1] = [7, 8, 9, 10]"],
    ["a list in an optional", "", "let mut o: [int]? = [1, 2, 3]", "if let s = &mut o {", "s", "}", "o = none"],
];

/// How a `&` comes from it: name, functions, what happens before, and the `&[int]`. `DATA` is the `&mut [int]`, and `AGAIN` a new one to the same data.
const VIEWS: &[[&str; 4]] = &[
    ["a function", "", "", "view(DATA)"],
    ["a function, into a variable", "", "let v = view(DATA)", "v"],
    ["a generic function", "fn same[T](p: &mut T) -> &T { return p }", "", "same(DATA)"],
    ["a function, and a generic one with the `&`", "fn id[T](t: T) -> T { return t }", "", "id(view(DATA))"],
    ["a function that gives an optional", "fn find(p: &mut [int]) -> (&[int])? { return p }", "let v = find(DATA) else { return }", "v"],
    ["a function that gives a struct", "struct V1 { v: &[int], n: int }\nfn wrap(p: &mut [int]) -> V1 { return V1(v: p, n: 1) }", "", "wrap(DATA).v"],
    ["a function that gives a struct with a `&mut` too", "struct V2 { v: &[int], n: &mut int }\nfn wrap2(p: &mut [int], n: &mut int) -> V2 { return V2(v: p, n: n) }", "let v = wrap2(DATA, &mut num)", "v.v"],
    ["a method", "struct W {\np: &mut [int]\nfn get(&mut self) -> &[int] { return &*self.p }\n}", "let mut wr = W(p: AGAIN)", "wr.get()"],
    ["a function that gets the function", "fn via(f: fn(&mut [int]) -> &[int], p: &mut [int]) -> &[int] from p { return f(p) }", "", "via(view, DATA)"],
    ["a closure", "fn run[T](f: &mut fn() -> T) -> T { return f() }", "", "run(|| view(DATA))"],
    ["a method of a trait", "struct W { p: &mut [int] }\ntrait Gives { fn get(&mut self) -> &[int] }\nimpl Gives for W { fn get(&mut self) -> &[int] { return &*self.p } }", "let mut wr = W(p: AGAIN)", "wr.get()"],
    ["a function, into a list", "", "let vs = [view(DATA)]", "vs[0]"],
    ["no call", "", "", "&*(DATA)"],
];

/// How the `VIEW` gets into `kept`: name, types and functions, and the call.
const STORES: &[[&str; 3]] = &[
    ["a struct with both", "", "let mut t = Two(a: &mut kept, b: VIEW)\nput(&mut t)"],
    ["a method of a struct with both", "struct Own {\na: &mut [&[int]]\nb: &[int]\nfn put(&mut self) { self.a.push(self.b) }\n}", "let mut t = Own(a: &mut kept, b: VIEW)\nt.put()"],
    ["a struct with both, given away", "fn eat2(t: Two) { t.a.push(t.b) }", "eat2(Two(a: &mut kept, b: VIEW))"],
    ["a struct with both, from a function", "fn two(a: &mut [&[int]], b: &[int]) -> Two { return Two(a: a, b: b) }", "let mut t = two(&mut kept, VIEW)\nput(&mut t)"],
    ["such a struct in a list", "", "let mut ts = [Two(a: &mut kept, b: VIEW)]\nput(&mut ts[0])"],
    ["such a struct in a map", "", "let mut ts = [1: Two(a: &mut kept, b: VIEW)]\nput(&mut ts[1])"],
    ["such a struct in an optional", "", "let mut ts: Two? = Two(a: &mut kept, b: VIEW)\nif let t = &mut ts { put(t) }"],
    ["such a struct in another one", "struct Deep { t: Two, n: int }\nfn putd(d: &mut Deep) { let v = d.t.b; d.t.a.push(v) }", "let mut d = Deep(t: Two(a: &mut kept, b: VIEW), n: 1)\nputd(&mut d)"],
    ["a generic struct with both", "struct Pair[A, B] { a: A, b: B }\nfn putp(t: &mut Pair[&mut [&[int]], &[int]]) { let v = t.b; t.a.push(v) }", "let mut t = Pair(a: &mut kept, b: VIEW)\nputp(&mut t)"],
    ["an enum with both", "enum Un { No, Yes(a: &mut [&[int]], b: &[int]) }\nfn pute(t: &mut Un) {\nwhen t {\nYes(a, b) { a.push(*b) }\nNo {}\n}\n}", "let mut t = Un.Yes(a: &mut kept, b: VIEW)\npute(&mut t)"],
    ["a trait", "trait Puts { fn go(&mut self) }\nimpl Puts for Two { fn go(&mut self) { self.a.push(self.b) } }\nfn run2[T: Puts](t: &mut T) { t.go() }", "let mut t = Two(a: &mut kept, b: VIEW)\nrun2(&mut t)"],
    ["a closure that calls the function", "fn call(f: &mut fn()) { f() }", "let mut t = Two(a: &mut kept, b: VIEW)\ncall(|| put(&mut t))"],
    ["a closure", "fn call(f: &mut fn()) { f() }", "let v0 = VIEW\ncall(|| kept.push(v0))"],
    ["a struct with two lists", "struct Tw { a: &mut [&[int]], b: &mut [&[int]] }\nfn mv(t: &mut Tw) { t.a.push(t.b[0]) }", "let mut other = [VIEW]\nlet mut t = Tw(a: &mut kept, b: &mut other)\nmv(&mut t)"],
    ["a function that gets both", "fn put2(a: &mut [&[int]] from b, b: &[int]) { a.push(b) }", "put2(&mut kept, VIEW)"],
    ["no call", "", "kept.push(VIEW)"],
];

/// These are refused by another rule, also without the change: the place, the view and the store.
const ALWAYS_REFUSED: [[&str; 3]; 2] = [
    ["an item in a loop", "a function that gets the function", "a function that gets both"],
    ["an item in a loop", "a method", "a function that gets both"],
];

/// The program, with the change or without it.
fn program(form: Form, with_change: bool) -> String {
    let ([_, types, made, open, data, close, change], [_, gives, before, view], [_, takes, store]) = form;
    // A `&mut` that lies somewhere can only be lent.
    let again = if data.starts_with('&') { data.to_string() } else { format!("&mut *{data}") };
    let with_data = |text: &str| text.replace("DATA", data).replace("AGAIN", &again);
    let (before, store) = (with_data(before), store.replace("VIEW", &with_data(view)));
    let change = if with_change { change } else { "" };
    let start = "let mut num = 1\nlet mut kept: [&[int]] = []";
    let main = [start, made, "if true {", open, &before, &store, close, "}", change, "print(kept[0], num)"].join("\n");
    [SHARED, types, gives, takes, "fn main() {", &main, "}"].join("\n")
}

type Form = (&'static [&'static str; 7], &'static [&'static str; 4], &'static [&'static str; 3]);

/// Every two of a place, a view and a store together, with the third one in turn.
fn forms() -> Vec<Form> {
    let (places, views, stores) = (PLACES.len(), VIEWS.len(), STORES.len());
    let first = (0..places).flat_map(|p| (0..views).map(move |v| (p, v, p + v)));
    let second = (0..places).flat_map(|p| (0..stores).map(move |s| (p, p + s, s)));
    let third = (0..views).flat_map(|v| (0..stores).map(move |s| (v + s, v, s)));
    let all = first.chain(second).chain(third);
    all.map(|(p, v, s)| (&PLACES[p % places], &VIEWS[v % views], &STORES[s % stores])).collect()
}

/// The first error, or `None` if the program is accepted.
fn first_error(src: &str) -> Option<String> {
    let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
    let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
    check(&prog).err().map(|errors| errors[0].message.clone())
}

/// What is wrong with this form, if anything is.
fn problem(form: Form) -> Option<String> {
    let names = [form.0[0], form.1[0], form.2[0]];
    let name = names.join(" | ");
    let (changed, unchanged) = (program(form, true), program(form, false));
    let (error, other_error) = (first_error(&changed), first_error(&unchanged));
    if ALWAYS_REFUSED.contains(&names) {
        let same = error.is_some() && error == other_error;
        return (!same).then(|| format!("{name}: should be refused with and without the change: {error:?}, {other_error:?}"));
    }
    match (error, other_error) {
        (None, _) => Some(format!("{name}: must be refused:\n{changed}")),
        (Some(error), _) if !error.contains("borrowed") => Some(format!("{name}: another error, {error}:\n{changed}")),
        (_, Some(error)) => Some(format!("{name}: must be accepted, {error}:\n{unchanged}")),
        _ => None,
    }
}

#[test]
fn data_stays_as_it_is_while_a_stored_pointer_leads_to_it() {
    let forms = forms();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let problems: Vec<String> = std::thread::scope(|scope| {
        let part = |i| forms.iter().skip(i).step_by(threads);
        let parts: Vec<_> = (0..threads).map(|i| scope.spawn(move || part(i).map(|form| problem(*form)).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|part| part.join().unwrap()).flatten().collect()
    });
    assert!(problems.is_empty(), "{} of {} forms, the first is {}", problems.len(), forms.len(), problems[0]);
}
