r"""Random functions in Kraken and the same ones in Rust, about closures that are kept.

A function has function values in variables, lists, maps, optionals, structs and enums. Some are functions with a name, others are closures
that own files, texts, lists and other function values. It copies, calls, replaces and gives them away: in branches, in loops, in
closures inside of closures. In every third program they run in tasks as well, and in another third some of them crash. Rust has an
`Arc<dyn Fn>` for them. A few functions have a mistake, such as using what a closure owns, or changing something in a closure.

- What rustc refuses, Kraken has to refuse as well, and the other way around.
- What both take has to run cleanly with the address checker, and as a release build. Each of them prints the same and closes the same
  files at the same place. No block of memory may be left at the end. With tasks, the order isn't compared.

Usage: heldfuzz.py <kraken> <out> <seed> <count>, with 20 functions for each of `count`. It needs `rustc`."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from storefuzz import build_and_run, build_as_users_do, errors, write
from taskfuzz import rust_errors
from jobs import JOBS

EACH, TIMES = 20, 3   # each function runs with k = 0, 1 and 2
KRAKEN = '''import "std/sync"
struct File {
    n: int
    name: str
    auto fn close(self) { print(f"closed {self.n}") }
}
struct Box { f: fn(int) -> int, g: fn(&str) -> str, file: File }
enum Act { Nothing, One(fn(int) -> int), Two(fn(int) -> int, int), Keep(File) }
fn file(n: int) -> File { return File(n: n, name: f"file {n} has a text of its own") }
fn inc(x: int) -> int { return x + 1 }
fn dbl(x: int) -> int { return x * 2 % 1000 }
fn risky(x: int) -> int {
    let l = [5, 6, 7]
    return l[(x % 4) as usize]
}
fn same(t: &str) -> str { return str(t) }
fn look(f: &File, x: int) -> int { return f.n + x + f.name.len() as int }
fn look_text(s: &str, x: int) -> int { return s.len() as int + x }
fn look_box(b: &Box, x: int) -> int { return b.f(x) + b.file.n }
fn look_list(l: &[fn(int) -> int], x: int) -> int {
    let mut sum = x
    for f in l { sum = f(sum) % 1000 }
    return sum
}
fn look_act(a: &Act, x: int) -> int {
    return when a {
        Nothing { x }
        One(f) { f(x) }
        Two(f, n) { f(n) + x }
        Keep(file) { file.n }
    }
}
fn eat(f: File) { print(f"gave {f.n}") }
fn eat_box(b: Box) { print(f"gave box {b.f(1)}") }
fn eat_list(l: [fn(int) -> int]) { print(f"gave list {l.len()}") }
fn eat_act(a: Act) -> (fn(int) -> int) {
    return when a {
        Nothing { inc }
        One(f) { f }
        Two(f, n) { |x| f(x) + n }
        Keep(file) { |x| look(&file, x) }
    }
}
fn at(l: &[fn(int) -> int], i: int) -> (fn(int) -> int) { return l.len() > 0 ? l[i as usize % l.len()] : inc }
fn twice(f: fn(int) -> int) -> (fn(int) -> int) { return |x| f(f(x)) }
fn choose(c: bool, f: fn(int) -> int, g: fn(int) -> int) -> (fn(int) -> int) { return c ? f : g }
fn adder(n: int) -> (fn(int) -> int) { return |x| x + n }
fn holder(file: File) -> (fn(int) -> int) { return |x| look(&file, x) }
fn run(f: fn(int) -> int, x: int) -> int { return f(x) + 1 }
fn change(f: &mut (fn(int) -> int), g: fn(int) -> int) { *f = g }
fn under(m: &[str: fn(int) -> int], key: &str) -> (fn(int) -> int) {
    let f = m.get(key) else { return dbl }
    return *f
}
fn call_it(f: fn(int) -> int) -> int { return f(3) }
'''
RUST = r'''#![allow(warnings)]
use std::{collections::HashMap, panic::{catch_unwind, AssertUnwindSafe}, sync::Arc};
type F1 = Arc<dyn Fn(i64) -> i64 + Send + Sync>;
type F2 = Arc<dyn Fn(&str) -> String + Send + Sync>;
type F3 = Arc<dyn Fn(i64) -> F1 + Send + Sync>;
fn fn1(f: impl Fn(i64) -> i64 + Send + Sync + 'static) -> F1 { Arc::new(f) }
fn fn2(f: impl Fn(&str) -> String + Send + Sync + 'static) -> F2 { Arc::new(f) }
fn fn3(f: impl Fn(i64) -> F1 + Send + Sync + 'static) -> F3 { Arc::new(f) }
struct File { n: i64, name: String }
impl Drop for File { fn drop(&mut self) { println!("closed {}", self.n) } }
struct Box_ { f: F1, g: F2, file: File }
enum Act { Nothing, One(F1), Two(F1, i64), Keep(File) }
fn file(n: i64) -> File { File { n, name: format!("file {n} has a text of its own") } }
fn inc(x: i64) -> i64 { x + 1 }
fn dbl(x: i64) -> i64 { x * 2 % 1000 }
fn risky(x: i64) -> i64 { let l = vec![5, 6, 7]; l[(x % 4) as usize] }
fn same(t: &str) -> String { t.to_string() }
fn look(f: &File, x: i64) -> i64 { f.n + x + f.name.len() as i64 }
fn look_text(s: &str, x: i64) -> i64 { s.len() as i64 + x }
fn look_box(b: &Box_, x: i64) -> i64 { (b.f)(x) + b.file.n }
fn look_list(l: &Vec<F1>, x: i64) -> i64 { let mut sum = x; for f in l { sum = f(sum) % 1000 } sum }
fn look_act(a: &Act, x: i64) -> i64 { match a { Act::Nothing => x, Act::One(f) => f(x), Act::Two(f, n) => f(*n) + x, Act::Keep(file) => file.n } }
fn eat(f: File) { println!("gave {}", f.n) }
fn eat_box(b: Box_) { println!("gave box {}", (b.f)(1)) }
fn eat_list(l: Vec<F1>) { println!("gave list {}", l.len()) }
fn eat_act(a: Act) -> F1 { match a { Act::Nothing => fn1(inc), Act::One(f) => f, Act::Two(f, n) => fn1(move |x| f(x) + n), Act::Keep(file) => fn1(move |x| look(&file, x)) } }
fn at(l: &Vec<F1>, i: i64) -> F1 { if l.len() > 0 { l[i as usize % l.len()].clone() } else { fn1(inc) } }
fn twice(f: F1) -> F1 { fn1(move |x| f(f(x))) }
fn choose(c: bool, f: F1, g: F1) -> F1 { if c { f } else { g } }
fn adder(n: i64) -> F1 { fn1(move |x| x + n) }
fn holder(file: File) -> F1 { fn1(move |x| look(&file, x)) }
fn run(f: F1, x: i64) -> i64 { f(x) + 1 }
fn change(f: &mut F1, g: F1) { *f = g }
fn under(m: &HashMap<String, F1>, key: &str) -> F1 { m.get(key).cloned().unwrap_or(fn1(dbl)) }
fn call_it(f: F1) -> i64 { f(3) }
'''
TYPES = {'f': ('fn(int) -> int', 'F1'), 'g': ('fn(&str) -> str', 'F2'), 'm': ('fn(int) -> (fn(int) -> int)', 'F3'), 'o': ('(fn(int) -> int)?', 'Option<F1>')}
COPIED = 'nfgmo'      # numbers and function values, also in an optional; all others move


class Var:
    def __init__(self, name, kind, loop, closure): self.name, self.kind, self.loop, self.closure, self.gone = name, kind, loop, closure, False


class Function:
    """Writes one function in both languages. An expression is a pair, for Kraken and for Rust. A closure in Rust takes copies of the
    function values that it uses, which Kraken does by itself."""
    def __init__(self, r, number, way):
        self.r, self.number, self.way, self.count, self.loop, self.closure = r, number, way, 0, 0, 0
        self.vars, self.used, self.busy = [], [], ()   # `busy` is what a statement changes: its new value can't use that
        self.kraken, self.rust = [f'fn go_{number}(k: int) {{'], [f'fn go_{number}(k: i64) {{']
        for _ in range(r.randint(2, 4)): self.declare(1)
        self.block(1, r.randint(5, 11), new=False)
        self.kraken.append('}'); self.rust.append('}')

    def write(self, depth, kraken, rust): self.kraken.append('    ' * depth + kraken); self.rust.append('    ' * depth + rust)
    def name(self, kind): self.count += 1; return f'{kind}{self.count}'
    def maybe(self, p): return self.r.random() < p

    def find(self, kinds, moving=False):
        """A variable of one of these kinds that is still there. One in a hundred is not."""
        def fits(v):
            if v.kind not in kinds or v.name in self.busy: return False
            if self.maybe(0.01): return True
            return not v.gone and not (moving and v.kind not in COPIED and (v.loop != self.loop or v.closure != self.closure))
        found = [v for v in self.vars if fits(v)]
        if not found: return None
        v = self.r.choice(found); self.used.append(v); return v

    def number_(self):
        v = self.find('n')
        if v and self.maybe(0.6): return v.name, v.name
        if self.maybe(0.3): return 'k', 'k'
        n = str(self.r.randint(0, 9)); return n, n

    def condition(self):
        n = self.r.randint(0, 2); op = self.r.choice(['==', '>', '<', '!=']); left = self.number_()
        return tuple(f'{side} % 3 {op} {n}' for side in left)

    # Function values

    def closure_of(self, params, rust_params, wrap, body):
        """A closure. `body` makes its text, and what that uses goes into the closure."""
        outer_used, outer_vars, outer_loop = self.used, self.vars, self.loop
        self.used, self.closure = [], self.closure + 1
        self.vars = [*outer_vars]; own = [Var(name, kind, self.loop, self.closure) for name, kind in params if kind]
        self.vars += own
        kraken, rust = body()
        taken = {v.name: v for v in self.used if v in outer_vars}
        self.used, self.vars, self.closure = outer_used, outer_vars, self.closure - 1
        copies = ''
        for v in taken.values():
            self.used.append(v)
            if v.kind in COPIED: copies += f'let {v.name} = {v.name}.clone(); ' if v.kind != 'n' else ''
            else: v.gone = True
        names = ', '.join(name for name, _ in params)
        rust = f'{wrap}(move |{rust_params}| {rust})'
        return f'|{names}| {kraken}', f'{{ {copies}{rust} }}' if copies else rust

    def taken_whole(self, kinds):
        """A value that moves into the closure that is written here, and is only read there."""
        found = [v for v in self.vars if v.kind in kinds and not v.gone and v.loop == self.loop and v.closure == self.closure - 1 and v.name not in self.busy]
        if self.maybe(0.01): found = [v for v in self.vars if v.kind in kinds]
        if not found: return None
        v = self.r.choice(found); self.used.append(v); return v

    def int_body(self, depth):
        """What a closure gives for `x`."""
        r = self.r; way = r.randint(0, 11)
        if way <= 1: n = self.number_(); return f'x + {n[0]}', f'x + {n[1]}'
        if way <= 5:
            v = self.taken_whole('FSLBA')
            if v:
                look = {'F': 'look', 'S': 'look_text', 'L': 'look_list', 'B': 'look_box', 'A': 'look_act'}[v.kind]
                return (f'{look}(&{v.name}, x)',) * 2
            way = 6
        if way <= 7:
            f = self.f_value(depth + 1); return (f'run({f[0]}, x)', f'run({f[1]}, x)') if f[0].startswith('|') else (f'{f[0]}(x) + 1', f'({f[1]})(x) + 1')
        if way == 8:
            f = self.f_value(depth + 1); n = self.number_()
            return (f'{{\n        let mut s = x\n        for i in 0..3 {{ s = run({f[0]}, s + i) % 1000 }}\n        return s + {n[0]}\n    }}',
                    f'{{ let mut s = x; for i in 0..3 {{ s = run({f[1]}, s + i) % 1000 }} s + {n[1]} }}')
        if way == 9:
            c, f, n = self.condition(), self.f_value(depth + 1), self.number_()
            return (f'{{\n        if {c[0]} {{ return {n[0]} }}\n        let h = {f[0]}\n        return h(h(x))\n    }}' if not f[0].startswith('|') else f'{{\n        if {c[0]} {{ return {n[0]} }}\n        let h: fn(int) -> int = {f[0]}\n        return h(h(x))\n    }}',
                    f'{{ if {c[1]} {{ return {n[1]} }} let h = {f[1]}; h(h(x)) }}')
        if way == 10 and self.way == 'crash' and self.maybe(0.5): return 'risky(x)', 'risky(x)'
        if way == 11 and self.maybe(0.08):   # a mistake
            v = self.taken_whole('F')
            if v: return f'{{\n        eat({v.name})\n        return x\n    }}', f'{{ eat({v.name}); x }}'
            v = self.find('n')
            if v: return f'{{\n        {v.name} += 1\n        return x\n    }}', f'{{ {v.name} += 1; x }}'
        g = self.find('g')
        if g: return f'{g.name}("abc").len() as int + x', f'{g.name}("abc").len() as i64 + x'
        return 'x * 3 % 1000', 'x * 3 % 1000'

    def f_value(self, depth=0):
        """A `fn(int) -> int`."""
        r = self.r; way = r.randint(0, 17)
        if way <= 4:
            v = self.find('f')
            if v: return v.name, f'{v.name}.clone()'
        if way == 5: name = 'risky' if self.way == 'crash' and self.maybe(0.5) else r.choice(['inc', 'dbl']); return name, f'fn1({name})'
        if way == 6:
            v = self.find('B')
            if v and v.closure == self.closure: return f'{v.name}.f', f'{v.name}.f.clone()'
        if way == 7:
            v = self.find('L')
            if v and v.closure == self.closure: i = self.number_(); return f'at(&{v.name}, {i[0]})', f'at(&{v.name}, {i[1]})'
        if way == 8:
            v = self.find('o')
            if v: return f'({v.name} else inc)', f'{v.name}.clone().unwrap_or(fn1(inc))'
        if way == 9:
            v = self.find('M')
            if v and v.closure == self.closure: key = r.choice('ab'); return (f'under(&{v.name}, "{key}")',) * 2
        if way == 10: n = self.number_(); return f'adder({n[0]})', f'adder({n[1]})'
        if way == 11:
            v = self.find('m')
            if v: n = self.number_(); return f'{v.name}({n[0]})', f'{v.name}({n[1]})'
        if way == 12: n = r.randint(20, 90); return f'holder(file({n}))', f'holder(file({n}))'
        if depth < 3:
            if way == 13: f = self.f_value(depth + 1); return f'twice({f[0]})', f'twice({f[1]})'
            if way == 14:
                c, a, b = self.condition(), self.f_value(depth + 1), self.f_value(depth + 1)
                return f'choose({c[0]}, {a[0]}, {b[0]})', f'choose({c[1]}, {a[1]}, {b[1]})'
            if way == 15:
                c, a = self.condition(), self.f_value(depth + 1); b = r.choice(['inc', 'dbl'])
                if not a[0].startswith('|'): return f'({c[0]} ? {a[0]} : {b})', f'if {c[1]} {{ {a[1]} }} else {{ fn1({b}) }}'
            if way == 16:
                v = self.find('A', moving=True)
                if v and not self.closure: v.gone = True; return f'eat_act({v.name})', f'eat_act({v.name})'
            return self.closure_of([('x', None)], 'x', 'fn1', lambda: self.int_body(depth))
        return 'inc', 'fn1(inc)'

    def new_value(self, v, can_use_it=False):
        """A `fn(int) -> int` for the variable `v` or a part of it."""
        self.busy = () if can_use_it or self.maybe(0.03) else (v.name,); f = self.f_value(); self.busy = (); return f

    def g_value(self):
        """A `fn(&str) -> str`."""
        v = self.find('g')
        if v and self.maybe(0.4): return v.name, f'{v.name}.clone()'
        if self.maybe(0.2): return 'same', 'fn2(same)'
        def body():
            v = self.taken_whole('SF')
            if v and v.kind == 'S': return f'f"{{t}}{{{v.name}}}"', f'format!("{{}}{{}}", t, {v.name})'
            if v: return f'f"{{t}}{{look(&{v.name}, 1)}}"', f'format!("{{}}{{}}", t, look(&{v.name}, 1))'
            f = self.find('f')
            if f: return f'f"{{t}}{{{f.name}(2)}}"', f'format!("{{}}{{}}", t, {f.name}(2))'
            return 'f"{t}!"', 'format!("{}!", t)'
        return self.closure_of([('t', None)], 't: &str', 'fn2', body)

    def m_value(self):
        """A function that gives a `fn(int) -> int`."""
        if self.maybe(0.2): return 'adder', 'fn3(adder)'
        def outer():
            def inner():
                f = self.find('f')
                if f: return f'{f.name}(x) + n', f'{f.name}(x) + n'
                if self.maybe(0.05):
                    v = next((v for v in self.vars if v.kind == 'F' and not v.gone and v.loop == self.loop and v.closure == 0), None)   # a mistake: the outer closure would give it away
                    if v: self.used.append(v); return f'look(&{v.name}, x) + n', f'look(&{v.name}, x) + n'
                return 'x * n % 1000', 'x * n % 1000'
            return self.closure_of([('x', None)], 'x', 'fn1', inner)
        return self.closure_of([('n', None)], 'n', 'fn3', outer)

    # Statements

    def value(self, kind):
        r = self.r
        if kind == 'n': return (str(r.randint(0, 9)),) * 2
        if kind == 'f': return self.f_value()
        if kind == 'g': return self.g_value()
        if kind == 'm': return self.m_value()
        if kind == 'F': return (f'file({r.randint(100, 999)})',) * 2
        if kind == 'S': n = r.randint(1, 99); return f'f"text {{{n}}}"', f'format!("text {{}}", {n})'
        if kind == 'o':
            if self.maybe(0.25): return 'none', 'None'
            f = self.f_value(); return f[0], f'Some({f[1]})'
        if kind == 'L':
            v = self.find('L')
            if v and self.maybe(0.25): return f'{v.name}.copy()', f'{v.name}.clone()'
            fs = [self.f_value() for _ in range(r.randint(0, 3))]; return f'[{", ".join(f[0] for f in fs)}]', f'vec![{", ".join(f[1] for f in fs)}]'
        if kind == 'M':
            f = self.f_value(); return f'["a": {f[0]}]', f'HashMap::from([("a".to_string(), {f[1]})])'
        if kind == 'B':
            f, g, n = self.f_value(), self.g_value(), r.randint(100, 999)
            return f'Box(f: {f[0]}, g: {g[0]}, file: file({n}))', f'Box_ {{ f: {f[1]}, g: {g[1]}, file: file({n}) }}'
        f, n = self.f_value(), self.number_()
        return r.choice([(f'Act.One({f[0]})', f'Act::One({f[1]})'), (f'Act.Two({f[0]}, {n[0]})', f'Act::Two({f[1]}, {n[1]})')]) if self.maybe(0.8) else (f'Act.Keep(file({r.randint(100, 999)}))',) * 2

    TYPE = {**TYPES, 'L': ('[fn(int) -> int]', 'Vec<F1>'), 'M': ('[str: fn(int) -> int]', 'HashMap<String, F1>')}

    def declare(self, depth, kind=None):
        kind = kind or self.r.choice('nfffggmoFFSLLMBA'); value = self.value(kind)
        if kind == 'A' and value[0].startswith('Act.Keep'): value = (value[0], value[0].replace('.', '::', 1))
        name = self.name(kind.lower() + ('_' if kind.isupper() else '')); ty = self.TYPE.get(kind)
        self.write(depth, f'let mut {name}{f": {ty[0]}" if ty else ""} = {value[0]}', f'let mut {name}{f": {ty[1]}" if ty else ": i64" if kind == "n" else ""} = {value[1]};')
        self.vars.append(Var(name, kind, self.loop, self.closure))

    def block(self, depth, length, new=True):
        there = len(self.vars)
        for _ in range(length): self.statement(depth)
        if new: del self.vars[there:]

    def say(self, depth, value): self.write(depth, f'print("saw", {value[0]})', f'println!("saw {{}}", {value[1]});')

    def statement(self, depth):
        r = self.r; way = r.randint(0, 29); x = r.randint(0, 5)
        if way <= 4: return self.declare(depth)
        if way <= 7:
            f = self.f_value()
            if f[0].startswith('|'): return self.say(depth, (f'run({f[0]}, {x})', f'run({f[1]}, {x})'))
            return self.say(depth, (f'{f[0]}({x})', f'({f[1]})({x})'))
        if way == 8:
            v = self.find('g')
            if v: return self.say(depth, (f'{v.name}("q")', f'{v.name}("q")'))
        if way == 9:
            v = self.find('f')
            if v: f = self.new_value(v, self.maybe(0.5)); return self.write(depth, f'{v.name} = {f[0]}', f'{v.name} = {f[1]};')
        if way == 10:
            v = self.find('f')
            if v: f = self.new_value(v); return self.write(depth, f'change(&mut {v.name}, {f[0]})', f'change(&mut {v.name}, {f[1]});')
        if way in (11, 12):
            v = self.find('L')
            if v:
                f, i = self.new_value(v), r.randint(0, 2); L = v.name
                return self.write(depth, *r.choice([
                    (f'{L}.push({f[0]})', f'{L}.push({f[1]});'), (f'{L}.insert(0, {f[0]})', f'{L}.insert(0, {f[1]});'),
                    (f'if {L}.len() > {i} {{ {L}[{i}] = {f[0]} }}', f'if {L}.len() > {i} {{ {L}[{i}] = {f[1]} }}')]))
        if way == 13:
            v = self.find('L')
            if v:
                L = v.name
                return self.write(depth, *r.choice([
                    (f'{L}.clear()', f'{L}.clear();'), (f'if {L}.len() > 1 {{ {L}.swap(0, 1) }}', f'if {L}.len() > 1 {{ {L}.swap(0, 1) }}'),
                    (f'if {L}.len() > 0 {{ {L}.remove(0) }}', f'if {L}.len() > 0 {{ {L}.remove(0); }}'), (f'{L}.reverse()', f'{L}.reverse();'), (f'{L}.truncate(1)', f'{L}.truncate(1);')]))
        if way == 14:
            v = self.find('L')
            if v:
                name = self.name('o'); self.write(depth, f'let mut {name} = {v.name}.pop()', f'let mut {name} = {v.name}.pop();')
                self.vars.append(Var(name, 'o', self.loop, self.closure)); return
        if way == 15:
            v = self.find('o')
            if v:
                f = self.new_value(v)
                return self.write(depth, *r.choice([
                    (f'{v.name} = {f[0]}', f'{v.name} = Some({f[1]});'), (f'{v.name} = none', f'{v.name} = None;'),
                    (f'print("saw", {v.name}.take() != none)', f'println!("saw {{}}", {v.name}.take().is_some());'),
                    (f'if let h = {v.name} {{ print("saw", h({x})) }}', f'if let Some(h) = {v.name}.clone() {{ println!("saw {{}}", h({x})) }}')]))
        if way == 16:
            v = self.find('B')
            if v:
                f = self.new_value(v)
                if self.maybe(0.6): return self.write(depth, f'{v.name}.f = {f[0]}', f'{v.name}.f = {f[1]};')
                name = self.name('f'); self.write(depth, f'let mut {name} = replace(&mut {v.name}.f, {f[0]})', f'let mut {name} = std::mem::replace(&mut {v.name}.f, {f[1]});')
                self.vars.append(Var(name, 'f', self.loop, self.closure)); return
        if way == 17:
            v = self.find('B')
            if v: return self.say(depth, r.choice([(f'{v.name}.f({x})', f'({v.name}.f)({x})'), (f'{v.name}.g("w")', f'({v.name}.g)("w")')]))
        if way == 18:
            v = self.find('M')
            if v:
                f, key = self.new_value(v), r.choice('ab')
                return self.write(depth, *r.choice([(f'{v.name}["{key}"] = {f[0]}', f'{v.name}.insert("{key}".to_string(), {f[1]});'), (f'{v.name}.remove("{key}")', f'{v.name}.remove("{key}");')]))
        if way in (19, 20):
            v = self.find('FBL', moving=True)
            if v:
                v.gone = True; eat = {'F': 'eat', 'B': 'eat_box', 'L': 'eat_list'}[v.kind]
                return self.write(depth, f'{eat}({v.name})', f'{eat}({v.name});')
        if way in (21, 22, 23) and depth < 4:
            c = self.condition(); self.write(depth, f'if {c[0]} {{', f'if {c[1]} {{'); self.block(depth + 1, r.randint(1, 3))
            if self.maybe(0.2):
                self.write(depth + 1, *r.choice([('return', 'return;'), ('break', 'break;') if self.loop else ('return', 'return;'), ('continue', 'continue;') if self.loop else ('return', 'return;')]))
            if self.maybe(0.5): self.write(depth, '} else {', '} else {'); self.block(depth + 1, r.randint(1, 3))
            return self.write(depth, '}', '}')
        if way in (24, 25) and depth < 3:
            i = self.name('i'); self.write(depth, f'for {i} in 0..3 {{', f'for {i} in 0..3i64 {{'); there = len(self.vars); outer = self.loop
            self.count += 1; self.loop = self.count; self.vars.append(Var(i, 'n', -1, self.closure)); self.block(depth + 1, r.randint(1, 4))
            del self.vars[there:]; self.loop = outer; return self.write(depth, '}', '}')
        if way == 26:
            v = self.find('L')
            if v:
                h = self.name('h')
                if self.maybe(0.5): return self.write(depth, f'for {h} in &{v.name} {{ print("saw", {h}({x})) }}', f'for {h} in &{v.name} {{ println!("saw {{}}", {h}({x})) }}')
                # In Kraken, a list of what is copied by itself is still there after such a loop.
                self.write(depth, f'for {h} in {v.name} {{', f'for {h} in {v.name}.clone() {{'); self.say(depth + 1, (f'{h}({x})',) * 2)
                if self.maybe(0.4): self.write(depth + 1, 'break', 'break;')
                return self.write(depth, '}', '}')
        if way == 27:
            v = self.find('A')
            if v: return self.say(depth, (f'look_act(&{v.name}, {x})',) * 2)
        f = self.f_value()
        if self.way == 'tasks' and not self.loop:
            name = self.name('f'); self.write(depth, f'let mut {name}: fn(int) -> int = {f[0]}', f'let mut {name}: F1 = {f[1]};'); self.vars.append(Var(name, 'f', self.loop, self.closure))
            if self.maybe(0.5): return self.write(depth, f'print("saw", sync.spawn(|| {name}({x})).wait())', f'println!("saw {{}}", {{ let {name} = {name}.clone(); std::thread::spawn(move || {name}({x})).join().unwrap() }});')
            return self.write(depth, f'sync.spawn_os(|| print("saw", {name}({x}))).wait()', f'{{ let {name} = {name}.clone(); std::thread::spawn(move || println!("saw {{}}", {name}({x}))).join().unwrap(); }}')
        if self.way == 'crash': return self.write(depth, f'print("saw", sync.catch_panic(call_it, {f[0]}) else -1)', f'println!("saw {{}}", {{ let f = {f[1]}; catch_unwind(AssertUnwindSafe(move || call_it(f))).unwrap_or(-1) }});')
        self.say(depth, (f'run({f[0]}, {x})', f'run({f[1]}, {x})'))


def text_of(functions, in_kraken, way):
    """The program, and the line where each function starts."""
    out = KRAKEN if in_kraken else RUST; starts = {}
    for f in functions: starts[f.number] = out.count('\n') + 1; out += '\n'.join(f.kraken if in_kraken else f.rust) + '\n'
    say, end = ('print', '') if in_kraken else ('println!', ';'); starts[None] = out.count('\n') + 1; calls = ''
    for f in functions:
        for k in range(TIMES):
            go = f'go_{f.number}({k})'
            if way == 'crash': go = f'sync.catch_panic(go_{f.number}, {k})' if in_kraken else f'let _ = catch_unwind(|| go_{f.number}({k}))'
            calls += f'    {say}("@{f.number} {k}"){end}\n    {go}{end}\n'
    # `spawn_os(..).wait()` goes on before the thread has freed its last block, and at the end of the program that block would count as lost.
    if way == 'tasks' and in_kraken: calls += '    let _ = sync.wait_all(10000)\n'
    return out + 'fn main() {\n' + calls + f'    {say}("@end"){end}\n}}\n', starts


def seen_in(output, in_order):
    """What each call wrote. Files that are closed one after the other can have any order."""
    calls = {}
    for part in output.split('@')[1:]:
        call, _, rest = part.partition('\n'); lines = rest.splitlines(); out = []
        for line in lines if in_order else sorted(lines):
            if line.startswith('closed') and out and out[-1].startswith('closed'): out[-1] = ' '.join(['closed', *sorted([*out[-1].split()[1:], line.split()[1]])])
            else: out.append(line)
        calls[call] = out
    return calls


def one(kraken, out, seed, at):
    r = random.Random(f'{seed}/{at}'); way = ['', 'crash', 'tasks'][at % 3]; bad = []; name = f'{out}/{at}'; n = collections.Counter(all=EACH)
    functions = [Function(r, i + 1, way) for i in range(EACH)]
    def report(what, f, why): bad.append(f'{what} {why}\n    ' + '\n    '.join(f.kraken if f else [name]))
    text, starts = text_of(functions, True, way); wrong, crashed, _ = errors(kraken, write(f'{name}.kr', text), starts)
    text, starts = text_of(functions, False, way); refused, _ = rust_errors(write(f'{name}.rs', text), starts)
    if crashed or None in wrong or None in refused: report('NO ANSWER', None, crashed or str(wrong.get(None) or refused.get(None))[:300]); return n, bad
    for f in functions:
        ours, theirs = ' '.join(wrong.get(f.number, [])), refused.get(f.number)
        if theirs and not ours: report('ACCEPTED', f, f'what Rust refuses: {theirs}')
        if ours and not theirs: report('REFUSED', f, f'what Rust takes: {ours[:200]}')
        n['both refuse'] += bool(ours and theirs)
    good = [f for f in functions if f.number not in wrong and f.number not in refused]
    if not good: return n, bad
    text, _ = text_of(good, False, way); rs = write(f'{name}.rs', text); x = subprocess.run(['rustc', '--edition', '2021', '-o', name + '_rust', rs], capture_output=True, text=True)
    if x.returncode: report('NO ANSWER', None, x.stderr[:300]); return n, bad
    want = seen_in(subprocess.run([name + '_rust'], capture_output=True, text=True, timeout=120).stdout, way != 'tasks'); os.remove(name + '_rust')
    text, _ = text_of(good, True, way); kr = write(f'{name}.kr', text)
    for how, (got, why) in (('with the address checker', build_and_run(kraken, kr)), ('as a release build', build_as_users_do(kraken, kr))):
        # After a crash that was caught, a program that got to its end stops with 1.
        ended = way == 'crash' and '@end' in got and re.match(r'STOPPED (?:--release with 1:|panic: list index out)', why)
        if why and (not ended or 'LEAKED' in why): report('STOPPED', None, f'{how}: {why}'); continue
        got = seen_in(got, way != 'tasks')
        for f in good:
            calls = [f'{f.number} {k}' for k in range(TIMES)]; first = next((c for c in calls if got.get(c) != want[c]), None)
            if first: report('OUTPUT', f, f'differs {how}, k = {first.split()[1]}:\n  Kraken {got.get(first)}\n  Rust   {want[first]}'); break
    n['taken'] = len(good)
    if not bad: os.remove(kr); os.remove(rs)
    return n, bad


def main():
    kraken, out, seed, count = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3], int(sys.argv[4]); os.makedirs(out, exist_ok=True)
    n = collections.Counter(); bad = []
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for at, (some, found) in enumerate(pool.map(lambda at: one(kraken, out, seed, at), range(count))): n += some; bad += [f'{at} {b}' for b in found]
    for b in bad: print(b)
    print(f'{n["taken"]} of {n["all"]} functions taken by both and run, {n["both refuse"]} refused by both; {len(bad)} programs with a problem')


if __name__ == '__main__': main()
