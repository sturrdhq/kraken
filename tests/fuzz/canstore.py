r"""What can a function that gets `w: &mut W` keep in `w` for longer than the call? The checker decides that for the caller from the types alone.

Rust is the judge. For each type there is a body in Rust that tries to keep a `&` to data behind a `&mut`, and Rust accepts it exactly when that
is possible. The same type stands in a program in Kraken. There, the function does nothing, so only the caller can refuse the program. Whatever is
possible in Rust has to be refused, when the data changes and when it is gone while the `&` is still in use. The same program without
that use has to be accepted, otherwise it would say nothing.

Each program comes in four ways: the data is a variable, or it is behind a pointer in a list, where the lock is on the way to it. And the `&`
leaves `w` by itself, or another function takes it out of a struct and keeps it.

Where Rust refuses the body, Kraken may refuse the program too, because the rule is on the safe side.

Nothing here is random. Usage: canstore.py <kraken> <out>. It needs `rustc`."""
import collections, concurrent.futures as cf, os, re, subprocess, sys
from ask import ask
from jobs import JOBS

RUST = '''#![allow(dead_code, unused)]
use std::collections::HashMap; use std::mem::{replace, swap};
type L = Vec<i64>;
struct S<'a> { m: &'a mut L }
struct Big { l: L, n: i64 }
struct Huge { b: Big, n: i64 }
struct Pair<'a> { m: &'a mut L, n: &'a mut L }
struct Round<'a> { b: &'a mut Big, s: S<'a> }
struct Many<'a> { a: Vec<&'a mut L>, v: &'a [i64] }
struct Opt<'a> { a: Option<&'a mut L>, v: &'a [i64] }
enum E<'a> { A(&'a mut L), B }
struct Mixed<'a> { l: L, v: &'a [i64] }
enum Any<'a> { A(L), B(&'a L) }
enum One<'a> { A(&'a mut L) }
struct Two<X, Y> { s: X, o: Y }
struct W<'a, X> { x: X, v: &'a [i64] }
struct Place<'a> { v: &'a [i64], n: i64 }
struct Inner<'b, 'a, X> { q: &'b mut Vec<Place<'a>>, p: X }
struct Val<'b, 'a, X> { q: &'b mut Vec<&'a [i64]>, p: X }
'''
KRAKEN = '''struct S { m: &mut [int] }
struct Big { l: [int], n: int }
struct Huge { b: Big, n: int }
struct Pair { m: &mut [int], n: &mut [int] }
struct Round { b: &mut Big, s: S }
struct Many { a: [&mut [int]], v: &[int] }
struct Opt { a: (&mut [int])?, v: &[int] }
enum E {
    A(m: &mut [int])
    B
}
struct Mixed { l: [int], v: &[int] }
enum Some {
    A(l: [int])
    B(v: &[int])
}
enum One { A(m: &mut [int]) }
struct Place { v: &[int], n: int }
struct Keep { a: &mut [&[int]], b: &[int] }
fn keep(t: &mut Keep) {
    let v = t.b
    t.a.push(v)
}
'''
S = 'S(m: DATA)'
FREE = 'let old = replace(&mut w.x.s.m, {}); w.v = old;'
# How the function gets the value: in a `w: &mut W` that has a place for the `&` too; in a struct by value, with a list for the `&` behind another
# pointer; the same with a list of structs; or as a second argument that is named in a `from`, next to a `w` with a plain struct.
BEHIND, BY_VALUE, IN_STRUCT, SECOND = 'behind a &mut', 'by value', 'by value, into a struct', 'second argument'
# The form, the name, the type in Kraken and in Rust, how the value is made in Kraken, and the body in Rust. For a type with `|`, the value has
# the two fields `s` and `o`. A closure that gives a pointer is only there to show that it is possible.
TYPES = [
    (BEHIND, 'a struct', 'S', "S<'a>", S, 'w.v = &*w.x.m;'),
    (BEHIND, 'two fields exchanged', 'Pair', "Pair<'a>", 'Pair(m: DATA, n: &mut other)', 'let x = &mut w.x; swap(&mut x.m, &mut x.n); w.v = &*x.m;'),
    (BEHIND, 'a fixed array', '[&mut [int]; 2]', "[&'a mut L; 2]", '[DATA, &mut other]', 'w.x.swap(0, 1); w.v = &*w.x[0];'),
    (BEHIND, 'a pointer to a struct', '&mut S', "&'a mut S<'a>", '&mut s', 'w.v = &*w.x.m;'),
    (BEHIND, 'an enum with one variant', 'One', "One<'a>", 'One.A(m: DATA)', 'match &mut w.x { One::A(m) => w.v = &**m }'),
    (BEHIND, 'an optional', 'S?', "Option<S<'a>>", S, 'if let Some(s) = w.x.take() { w.v = s.m }'),
    (BEHIND, 'a list', '[&mut [int]]', "Vec<&'a mut L>", '[DATA]', 'if let Some(s) = w.x.pop() { w.v = s }'),
    (BEHIND, 'a map', '[int: &mut [int]]', "HashMap<i64, &'a mut L>", '[1: DATA]', 'if let Some(s) = w.x.remove(&1) { w.v = s }'),
    (BEHIND, 'an enum', 'E', "E<'a>", 'E.A(m: DATA)', 'if let E::A(m) = replace(&mut w.x, E::B) { w.v = m }'),
    (BEHIND, 'an array of optionals', '[(&mut [int])?; 2]', "[Option<&'a mut L>; 2]", '[DATA, none]', 'if let Some(s) = w.x[0].take() { w.v = s }'),
    (BEHIND, 'an optional pointer to a struct', '(&mut S)?', "Option<&'a mut S<'a>>", '&mut s', 'if let Some(s) = w.x.take() { w.v = &*s.m }'),
    (BEHIND, 'a list of pointers to pointers', '[&mut &mut S]', "Vec<&'a mut &'a mut S<'a>>", '[&mut to_s]', 'if let Some(s) = w.x.pop() { w.v = &*s.m }'),
    (BEHIND, 'a free pointer to a bigger struct', 'S|(&mut Big)?', "Two<S<'a>, Option<&'a mut Big>>", f'{S}|&mut big', 'if let Some(b) = w.x.o.take() { ' + FREE.format('&mut b.l') + ' }'),
    (BEHIND, 'a free pointer with one more behind it', 'S|(&mut S)?', "Two<S<'a>, Option<&'a mut S<'a>>>", f'{S}|&mut s2', 'if let Some(b) = w.x.o.take() { ' + FREE.format('&mut *b.m') + ' }'),
    (BEHIND, 'a free pointer to a list of lists', 'S|(&mut [[int]])?', "Two<S<'a>, Option<&'a mut Vec<L>>>", f'{S}|&mut lists', 'if let Some(b) = w.x.o.take() { ' + FREE.format('&mut b[0]') + ' }'),
    (BEHIND, 'a free struct', 'S|[S]', "Two<S<'a>, Vec<S<'a>>>", f'{S}|[S(m: &mut other)]', 'if let Some(b) = w.x.o.pop() { let old = replace(&mut w.x.s, b); w.v = old.m; }'),
    (BEHIND, 'a free pointer to a list of structs', '&mut S|(&mut [S])?', "Two<&'a mut S<'a>, Option<&'a mut Vec<S<'a>>>>", '&mut s|&mut structs', 'if let Some(b) = w.x.o.take() { let old = replace(&mut w.x.s, &mut b[0]); w.v = &*old.m; }'),
    (BEHIND, 'two rounds', 'Round|(&mut Huge)?', "Two<Round<'a>, Option<&'a mut Huge>>", f'Round(b: &mut big, s: {S})|&mut huge', 'if let Some(b) = w.x.o.take() { let big = replace(&mut w.x.s.b, &mut b.b); let old = replace(&mut w.x.s.s.m, &mut big.l); w.v = old; }'),
    (BEHIND, 'a & to a struct', '&S', "&'a S<'a>", '&s', 'w.v = &*w.x.m;'),
    (BEHIND, 'a & to a pointer', '& &mut [int]', "&'a &'a mut L", '&to_data', 'w.v = &**w.x;'),
    (BEHIND, 'a & behind a pointer', '&mut &S', "&'a mut &'a S<'a>", '&mut look', 'w.v = &*w.x.m;'),
    (BEHIND, 'a free pointer to something else', 'S|(&mut str)?', "Two<S<'a>, Option<&'a mut String>>", f'{S}|&mut name', 'if let Some(b) = w.x.o.take() { b.clear(); } w.v = &*w.x.s.m;'),
    (BEHIND, 'a free &', 'S|(&[int])?', "Two<S<'a>, Option<&'a [i64]>>", f'{S}|&other', 'if let Some(b) = w.x.o.take() { w.v = b; } w.v = &*w.x.s.m;'),
    (BEHIND, 'a free pointer behind a &', 'S|&((&mut [int])?)', "Two<S<'a>, &'a Option<&'a mut L>>", f'{S}|&perhaps', 'if let Some(b) = w.x.o.take() { w.v = b; }'),
    (BY_VALUE, 'a struct', 'S', "S<'a>", S, 'b.q.push(b.p.m);'),
    (BY_VALUE, 'a pointer to a struct', '&mut S', "&'a mut S<'a>", '&mut s', 'b.q.push(&*b.p.m);'),
    (BY_VALUE, 'a struct, seen for a moment', '&mut S', "&'b mut S<'a>", '&mut s', 'b.q.push(&*b.p.m);'),
    (BY_VALUE, 'an optional, seen for a moment', '&mut Opt', "&'b mut Opt<'a>", '&mut opt', 'if let Some(a) = b.p.a.take() { b.q.push(a) }'),
    (IN_STRUCT, 'a struct', 'S', "S<'a>", 'S(m: DATA)', 'b.q.push(Place { v: b.p.m, n: 1 });'),
    (IN_STRUCT, 'an optional, seen for a moment', '&mut Opt', "&'b mut Opt<'a>", '&mut opt', 'if let Some(a) = b.p.a.take() { b.q.push(Place { v: a, n: 1 }) }'),
    (IN_STRUCT, 'a list, seen for a moment', '&mut Many', "&'b mut Many<'a>", '&mut many', 'if let Some(a) = b.p.a.pop() { b.q.push(Place { v: a, n: 1 }) }'),
    # If the second argument leads to no `&mut`, nothing in it can take the place of one.
    (SECOND, 'a text', '&str', "&'a str", '"a"', 'let mut t = vec![y.len() as i64]; let old = replace(&mut w.x.m, &mut t); w.v = old;'),
    (SECOND, 'a & of the same type', '&[int]', "&'a L", '&other', 'w.v = y; w.v = &*w.x.m;'),
    (SECOND, 'a struct with a &', 'Place', "Place<'a>", 'Place(v: &other, n: 1)', 'w.v = y.v; w.v = &*w.x.m;'),
    (SECOND, 'a & to a struct with a &', '&Place', "&'a Place<'a>", '&spot', 'w.v = y.v; w.v = &*w.x.m;'),
    (SECOND, 'an optional &', '(&[int])?', "Option<&'a L>", '&other', 'if let Some(l) = y { w.v = l } w.v = &*w.x.m;'),
    (SECOND, 'a list of &', '[&[int]]', "Vec<&'a L>", '[&other]', 'let mut y = y; if let Some(l) = y.pop() { w.v = l } w.v = &*w.x.m;'),
    (SECOND, 'a list with a & and what it owns', 'Mixed', "Mixed<'a>", 'Mixed(l: [1], v: &other)', 'let mut y = y; let old = replace(&mut w.x.m, &mut y.l); w.v = old;'),
    (SECOND, 'an enum of these', 'Some', "Any<'a>", 'Some.A(l: [1])', 'if let Any::A(mut l) = y { let old = replace(&mut w.x.m, &mut l); w.v = old; }'),
    (SECOND, 'a pointer', '&mut [int]', "&'a mut L", '&mut other', 'let old = replace(&mut w.x.m, y); w.v = old;'),
    (SECOND, 'a pointer to a bigger struct', '&mut Big', "&'a mut Big", '&mut big', 'let old = replace(&mut w.x.m, &mut y.l); w.v = old;'),
    (SECOND, 'a struct with a pointer', 'S', "S<'a>", 'S(m: &mut other)', 'let old = replace(&mut w.x.m, y.m); w.v = old;'),
    (SECOND, 'an optional pointer', '(&mut [int])?', "Option<&'a mut L>", '&mut other', 'if let Some(l) = y { let old = replace(&mut w.x.m, l); w.v = old; }'),
    (SECOND, 'a list of pointers', '[&mut [int]]', "Vec<&'a mut L>", '[&mut other]', 'let mut y = y; if let Some(l) = y.pop() { let old = replace(&mut w.x.m, l); w.v = old; }'),
    (SECOND, 'a pointer to a list of pointers', '&mut [&mut [int]]', "&'a mut Vec<&'a mut L>", '&mut several', 'if let Some(l) = y.pop() { let old = replace(&mut w.x.m, l); w.v = old; }'),
    (SECOND, 'a closure that gives a pointer', '&fn() -> &mut [int]', "&'a dyn Fn() -> &'a mut L", None, 'let old = replace(&mut w.x.m, y()); w.v = old;'),
]
# What a value can point into, made in this order. DATA is the pointer to the data.
PARTS = [('to_data', 'let to_data = DATA', []), ('perhaps', 'let perhaps: (&mut [int])? = &mut other', []), ('s2', 'let mut s2 = S(m: &mut other)', []), ('s', 'let mut s = S(m: DATA)', []),
         ('to_s', 'let mut to_s = &mut s', ['s']), ('look', 'let mut look = &s', ['s']), ('opt', 'let mut opt = Opt(a: DATA, v: &small)', []), ('structs', 'let mut structs = [S(m: &mut other)]', []),
         ('many', 'let mut many = Many(a: [DATA], v: &small)', []), ('spot', 'let spot = Place(v: &other, n: 1)', []), ('several', 'let mut several = [&mut other]', []), ('big', 'let mut big = Big(l: [0], n: 0)', []), ('huge', 'let mut huge = Huge(b: Big(l: [0], n: 0), n: 0)', []), ('lists', 'let mut lists = [[0]]', []), ('name', 'let mut name = "a".copy()', [])]


def rust(out):
    """What is possible: each body is a function of its own, and Rust reports the mistakes of all of them."""
    file = os.path.join(out, 'judge.rs'); text = RUST; first = {}
    for i, (form, name, _, ty, _, body) in enumerate(TYPES):
        first[text.count('\n') + 1] = (form, name)
        gets = {BEHIND: f"w: &'b mut W<'a, {ty}>", BY_VALUE: f"b: Val<'b, 'a, {ty}>", IN_STRUCT: f"b: Inner<'b, 'a, {ty}>", SECOND: f"w: &'b mut W<'a, S<'a>>, y: {ty}"}[form]
        text += f"fn f{i}<'b, 'a>({gets}) {{ {body} }}\n"
    open(file, 'w').write(text + 'fn main() {}\n')
    q = subprocess.run(['rustc', '--edition', '2021', '--emit=metadata', '--error-format=short', file, '-o', file + 'meta'], capture_output=True, text=True)
    bad = {}
    for line in q.stderr.split('\n'):
        m = re.match(r'.*judge\.rs:(\d+):\d+: error(\[E\d+\])?: (.*)', line)
        if m: bad.setdefault(first[int(m[1])], f'{m[2] or ""} {m[3]}')
    for name, why in bad.items():
        # Any other mistake means that the body is wrong, not that it is impossible.
        assert re.match(r' lifetime may not live|\[E0(499|502|505|506|515|596|597|716)\]', why), (name, why)
    assert q.returncode == 0 or bad, q.stderr
    return bad


def program(row, end, behind, taken):
    """`end` says what happens while the `&` is still in use: the data `changes`, it changes after everything between has ended (`ends first`),
    or it is `gone`. With `fine` in front, it is the twin that has to be accepted."""
    form, _, ty, _, value, _ = row; by_value = form in (BY_VALUE, IN_STRUCT); inner = form == IN_STRUCT; types = ty.split('|'); values = value.split('|')
    head = KRAKEN; x = types[0]; made = values[0]
    if len(types) == 2: head += f'struct Two {{ s: {types[0]}, o: {types[1]} }}\n'; x = 'Two'; made = f'Two(s: {values[0]}, o: {values[1]})'
    if by_value: head += f'struct W {{ q: &mut [{"Place" if inner else "&[int]"}], p: {x} }}\nfn f(b: W) {{ }}\n'; call = f'f(W(q: &mut q, p: {made}))\nlet g = q[0]{".v" if inner else ""}'
    else: head += f'struct W {{ x: {x}, v: &[int] }}\nfn f(w: &mut W) {{ }}\n'; call = f'let mut w = W(x: {made}, v: &small)\nf(&mut w)\nlet g = w.v'
    if form == SECOND:
        head = KRAKEN + f'struct W {{ x: S, v: &[int], t: &str }}\nfn f(w: &mut W from y, y: {ty}) {{ }}\n'
        call = f'let mut w = W(x: S(m: DATA), v: &small, t: "")\nf(&mut w, {value})\nlet g = w.v'
    need = set(re.findall(r'\b\w+\b', value)); need |= {b for a, _, more in PARTS if a in need for b in more}
    data = ['let mut data = [1, 2, 3]'] + ['let mut one = [&mut data]'] * behind; parts = [line for n, line, _ in PARTS if n in need]
    if form == SECOND: data, parts = data + parts, []
    made = ['let mut q = [Place(v: &small, n: 1)]' if inner else 'let mut q: [&[int]] = [&small]'] * by_value; keeps = 'let mut kept: [&[int]] = []'; place = '*one[0]' if behind else 'data'
    call += '\nlet mut t = Keep(a: &mut kept, b: g)\nkeep(&mut t)' if taken else '\nkept.push(g)'
    lines = ['fn main() {', 'let small = [0]', 'let mut other = [0]']; change = f'{place} = [7, 8, 9, 10]'
    if end == 'changes': lines += data + parts + made + [keeps, 'if true {', call, '}', change, 'print(kept[0])']
    if end == 'fine changes': lines += data + parts + made + [keeps, 'if true {', call, 'print(kept[0])', '}', change, f'print({place})']
    if end == 'ends first': lines += data + [keeps, 'if true {'] + parts + made + [call, '}', change, 'print(kept[0])']
    if end == 'fine ends first': lines += data + ['if true {'] + parts + made + [keeps, call, 'print(kept[0])', '}', change, f'print({place})']
    if end == 'gone': lines += [keeps, 'if true {'] + data + parts + made + [call, '}', 'print(kept[0])']
    if end == 'fine gone': lines += ['if true {'] + data + parts + made + [keeps, call, 'print(kept[0])', '}']
    text = '\n'.join(lines + ['}']) + '\n'
    return (head + text).replace('DATA', f'&mut {place}')


def one(job):
    kraken, out, i, row, end, behind, taken = job; way = end + ' behind' * behind + ' taken' * taken
    file = os.path.join(out, f'c{i}_{way.replace(" ", "_")}.kr'); open(file, 'w').write(program(row, end, behind, taken))
    q, wrong = ask(kraken, 'check', file)
    return row, end, way, file, wrong, q is not None and q.returncode == 0, re.findall(r'^error: (.*)', q.stderr, re.M) if q else []


def main():
    kraken, out = sys.argv[1:3]; os.makedirs(out, exist_ok=True); impossible = rust(out); problems = []; accepted = collections.Counter(); tried = collections.Counter()
    ends = ['changes', 'ends first', 'gone']; ways = [(behind, taken) for behind in (False, True) for taken in (False, True)]
    jobs = [(kraken, out, i, row, end, *way) for i, row in enumerate(TYPES) if row[4] for end in ends + ['fine ' + end for end in ends] for way in ways]
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for row, end, way, file, wrong, passed, found in pool.map(one, jobs):
            possible = row[:2] not in impossible; is_twin = end.startswith('fine'); kind = 'twin' if is_twin else 'possible' if possible else 'impossible'
            tried[kind] += 1; accepted[kind] += passed; what = f'{row[1]}, {row[0]}, {way}: {file}'
            if wrong: problems.append(wrong)
            elif is_twin and not passed: problems.append(f'A CORRECT PROGRAM IS REFUSED: {what}: {found[0]}')
            elif kind == 'possible' and passed: problems.append(f'WRONG PROGRAM ACCEPTED: {what}')
    print(f'{len(TYPES)} types, and Rust says that a function can keep a `&` for {len(TYPES) - len(impossible)} of them')
    print(f'{accepted["twin"]} of {tried["twin"]} correct programs were accepted')
    print(f'{accepted["possible"]} of {tried["possible"]} wrong ones, and {accepted["impossible"]} of {tried["impossible"]} where Rust says that nothing can go wrong')
    print('\n'.join(problems)); sys.exit(bool(problems))


if __name__ == '__main__': main()
