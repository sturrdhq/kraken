"""Random programs that jump out of the middle of an expression, in Kraken and in Rust.

    for i in 0..3 {
        xs.push(join(a, note(may(i) else { print("leave"); continue }), note(4)))
    }

`else { break }`, `else { continue }`, `else { return }` and `else { fail .. }` stand in every place where a value can stand: arguments,
items, fields, the range and the list of a `for`, the condition of an `if`, the value of a `when`, blocks that give a value, both sides
of an operator, assignments. On the way there are new values that print when they close, variables that are moved, borrowed or replaced,
and the block of the `else` can use them once more before it jumps.

The same program is written in Rust, and Rust decides whether it is right and what it prints:
- Rust accepts it and Kraken too: both have to print the same, and close the same values. So each value has to close exactly once, also
  when the expression was left before the value was used. The address checker looks at Kraken's program. Only the place of the closes is
  not compared: a new value in a branch or in an operand of `||` closes right there in Rust, and at the end of the statement in Kraken.
- Rust refuses it and Kraken accepts it: reported.
- Rust accepts it and Kraken refuses it: counted by the text of the error, and shown with `-v`.
A jump in the condition of a `while` is always wrong. Such programs are written on their own, one in twelve. In one in eight, a
value moves in a loop just before a jump, so it is gone in the next round or after the loop. If it gets a new value first, it is there.

Usage: jumpfuzz.py <kraken> <out> <seed> <count> [-v], with 60 programs for each of `count`. It needs `rustc`."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from rustfuzz import file_of, parts
from storefuzz import build_and_run, build_as_users_do, errors
from jobs import JOBS

EACH = 60
KRAKEN = '''struct Note {
    n: int

    fn see(&self, n: int) -> int { print("see", self.n, n); return n }
    fn bump(&mut self, n: int) -> int { self.n = (self.n + n) % 1000000; print("bump", self.n); return n }
    fn into(self, n: int) -> int { print("into", self.n, n); return self.n }
    auto fn close(self) { print("close", self.n) }
}
struct Two { a: Note, b: int, c: Note }
enum Way {
    One(a: Note)
    Both(a: Note, b: Note)
    Not
}
fn note(n: int) -> Note { print("make", n); return Note(n: n) }
fn may(n: int) -> int? { print("may", n); return n % 3 != 0 ? n : none }
fn some(a: Note, n: int) -> Note? { print("some", a.n, n); return n % 3 != 0 ? a : none }
fn join(a: Note, b: Note, n: int) -> Note { print("join", a.n, b.n, n); return Note(n: (a.n + b.n) % 1000000) }
fn see(a: &Note, n: int) -> int { print("see", a.n, n); return n }
fn bump(a: &mut Note, n: int) -> int { a.n = (a.n + n) % 1000000; print("bump", a.n); return n }
fn sum(xs: &[Note], n: int) -> int { let mut s = n; for x in xs { s = (s + x.n) % 1000000 }; print("sum", s); return s }
fn eat(a: Note) { print("eat", a.n) }
fn yes(n: int) -> bool { return n % 2 == 0 }
fn step(w: &mut int) -> bool { *w += 1; print("step", *w); return *w < 4 }
'''
RUST = r'''#![allow(warnings)]
struct Note { n: i64 }
impl Note {
    fn see(&self, n: i64) -> i64 { println!("see {} {}", self.n, n); n }
    fn bump(&mut self, n: i64) -> i64 { self.n = (self.n + n) % 1000000; println!("bump {}", self.n); n }
    fn into(self, n: i64) -> i64 { println!("into {} {}", self.n, n); self.n }
}
impl Drop for Note { fn drop(&mut self) { println!("close {}", self.n) } }
struct Two { a: Note, b: i64, c: Note }
enum Way { One(Note), Both(Note, Note), Not }
fn note(n: i64) -> Note { println!("make {n}"); Note { n } }
fn may(n: i64) -> Option<i64> { println!("may {n}"); if n % 3 != 0 { Some(n) } else { None } }
fn some(a: Note, n: i64) -> Option<Note> { println!("some {} {}", a.n, n); if n % 3 != 0 { Some(a) } else { None } }
fn join(a: Note, b: Note, n: i64) -> Note { println!("join {} {} {}", a.n, b.n, n); Note { n: (a.n + b.n) % 1000000 } }
fn see(a: &Note, n: i64) -> i64 { println!("see {} {}", a.n, n); n }
fn bump(a: &mut Note, n: i64) -> i64 { a.n = (a.n + n) % 1000000; println!("bump {}", a.n); n }
fn sum(xs: &[Note], n: i64) -> i64 { let mut s = n; for x in xs { s = (s + x.n) % 1000000 } println!("sum {s}"); s }
fn eat(a: Note) { println!("eat {}", a.n) }
fn yes(n: i64) -> bool { n % 2 == 0 }
fn step(w: &mut i64) -> bool { *w += 1; println!("step {}", *w); *w < 4 }
'''


class Program:
    def __init__(self, r):
        self.r = r; self.k = []; self.s = []; self.depth = 1; self.n = 0; self.left = r.choice([4, 6, 9]); self.loops = 0; self.notes = []; self.lists = []; self.ints = []; self.gone = set(); self.fixed = set()
        self.outer = set(); self.jumps = 0; self.fails = r.random() < .3; self.in_while = False

    def line(self, k, s): self.k.append('    ' * self.depth + k); self.s.append('    ' * self.depth + s)
    def name(self, kind): self.n += 1; return f'{kind}{self.n}'
    def movable(self):
        """The variables that can be moved here. What is from outside of a loop would be gone in the next round."""
        return [v for v in self.usable(self.notes) if v not in self.fixed and (v not in self.outer or self.r.random() < .04)]
    def others(self): return []   # letfuzz.py has variables of more types
    def usable(self, names): return [v for v in names if v not in self.gone or self.r.random() < .04]

    def jump(self):
        """What stands in the block of the `else`. It can use a variable once more."""
        r = self.r; self.jumps += 1; ks, ss = [], []; gone = set(self.gone); out = [v for v in self.usable(self.notes) if v not in self.fixed]
        if r.random() < .5:
            w = r.randrange(5)
            if w == 0 or not out: ks, ss = ['print("leave")'], ['println!("leave");']
            elif w == 1 and (out := [v for v in self.movable() if v in out]): v = r.choice(out); ks, ss = [f'eat({v})'], [f'eat({v});']
            elif w == 2: v = r.choice(out); ks, ss = [f'{v} = note(70)'], [f'{v} = note(70);']
            elif w == 3 and out: v = r.choice(out); ks, ss = [f'print("last", {v}.n)'], [f'println!("last {{}}", {v}.n);']
            else: ks, ss = ['let last = note(80)', 'print(last.n)'], ['let last = note(80);', 'println!("{}", last.n);']
        ways = ['break', 'continue'] * 3 * (self.loops > 0 or self.in_while) + ['return'] + ['fail'] * self.fails; w = r.choice(ways)
        if self.in_while: w = r.choice(['break', 'continue'])
        if w == 'fail': n, m = self.int(0); ks.append(f'fail {n}'); ss.append(f'return Err({m})')
        else: ks.append(w); ss.append('return Ok(())' if w == 'return' and self.fails else w)
        self.gone = gone
        return '{ ' + '; '.join(ks) + ' }', '{ ' + ' '.join(ss) + ' }'

    def or_jump(self, k, s):
        a, b = self.jump(); return f'({k} else {a})', f'(match {s} {{ Some(x) => x, None => {b} }})'

    def branches(self, *makes):
        """Values of which only one is made. What one of them moves is gone after them."""
        before = set(self.gone); after = set(); out = []
        for make in makes: self.gone = set(before); out.append(make()); after |= self.gone
        self.gone = after; return out

    def int(self, d):
        r = self.r; notes = self.usable(self.notes); w = r.randrange(22 if d > 0 else 3); sub = lambda: self.int(d - 1)
        if w < 1 or d <= 0 and w < 2: n = str(r.randrange(10)); return n, n
        if w < 3: v = r.choice(self.ints) if self.ints else '4'; return v, v
        if w < 8: return self.or_jump(*(lambda a: (f'may({a[0]})', f'may({a[1]})'))(sub()))
        if w == 8 and notes: v = r.choice(notes); return f'{v}.n', f'{v}.n'
        if w < 11 and notes:
            # The name in a `for` is a pointer already.
            v = r.choice(notes); (k, s) = sub(); o = r.randrange(4); free = v not in self.fixed; p = v if v[0] == 'x' else f'&{v}'
            return [(f'see({p}, {k})', f'see({p}, {s})'), (f'{v}.see({k})', f'{v}.see({s})'), (f'bump(&mut {v}, {k})', f'bump(&mut {v}, {s})') if free else (f'see({p}, {k})', f'see({p}, {s})'),
                    (f'{v}.bump({k})', f'{v}.bump({s})') if free else (f'{v}.see({k})', f'{v}.see({s})')][o]
        if w == 11: (k, s), (k2, s2) = self.note(d - 1), sub(); return f'see(&{k}, {k2})', f'see(&{s}, {s2})'
        if w == 12: (k, s), (k2, s2) = self.note(d - 1), sub(); return f'{k}.into({k2})', f'{s}.into({s2})'
        if w == 13: (k, s), (k2, s2), o = sub(), sub(), r.choice('+-*'); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w == 14: k, s = self.note(d - 1); return f'{k}.n', f'{s}.n'
        if w == 15 and self.lists: v = r.choice(self.lists); k, s = sub(); return f'sum(&{v}, {k})', f'sum(&{v}, {s})'
        if w == 16: (k, s), (k2, s2), (k3, s3) = self.note(d - 1), self.note(d - 1), sub(); return f'sum(&[{k}, {k2}], {k3})', f'sum(&vec![{s}, {s2}], {s3})'
        if w == 17: v = self.name('b'); k, s = self.note(d - 1); k2, s2 = self.within([v], sub); return f'{{ let mut {v} = {k}; {v}.n + {k2} }}', f'{{ let mut {v} = {s}; {v}.n + {s2} }}'
        if w == 18: (k, s), (k2, s2), (k3, s3) = self.note(d - 1), sub(), self.note(d - 1); return f'Two(a: {k}, b: {k2}, c: {k3}).b', f'(Two {{ a: {s}, b: {s2}, c: {s3} }}).b'
        if w == 19: k, s = self.way(d - 1); return f'(when {k} {{ One(q) {{ q.n }} Both(p, q) {{ p.n - q.n }} Not {{ 5 }} }})', f'(match {s} {{ Way::One(q) => {{ q.n }} Way::Both(p, q) => {{ p.n - q.n }} Way::Not => {{ 5 }} }})'
        return self.either(sub, d)

    def within(self, names, make):
        """A value made in a block with these new variables."""
        notes, gone = list(self.notes), self.gone; self.notes = self.notes + names; out = make(); self.notes = notes; self.gone -= set(names); return out

    def bool(self, d):
        r = self.r; w = r.randrange(5)
        if w == 0 and d > 0:
            # What is on the right may not run.
            (k, s), o = self.bool(d - 1), r.choice(['&&', '||']); (_, (k2, s2)) = self.branches(lambda: None, lambda: self.bool(d - 1)); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w == 1: (k, s), (k2, s2), o = self.int(d - 1), self.int(d - 1), r.choice(['<', '==', '>=']); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        k, s = self.int(d - 1); return f'yes({k})', f'yes({s})'

    def either(self, make, d):
        r = self.r; w = r.randrange(4)
        if w < 2:
            c, c2 = self.bool(d - 1); (k, s), (k2, s2) = self.branches(make, make)
            return (f'({c} ? {k} : {k2})' if w else f'(if {c} {{ {k} }} else {{ {k2} }})'), f'(if {c2} {{ {s} }} else {{ {s2} }})'
        if w == 2:
            c, c2 = self.int(d - 1); (k, s), (k2, s2), (k3, s3) = self.branches(make, make, make)
            return f'(when {c} {{ 1 | 2 {{ {k} }} 4 {{ {k2} }} _ {{ {k3} }} }})', f'(match {c2} {{ 1 | 2 => {{ {s} }} 4 => {{ {s2} }} _ => {{ {s3} }} }})'
        v = self.name('b'); k, s = self.note(d - 1)
        if r.random() < .5:
            # `if let x = value; condition` is the same as a block with a `let` and an `if`. The condition can use the variable, and move it.
            def both(): c, c2 = self.bool(d - 1); (k, s), (k2, s2) = self.branches(make, make); return f'{c} {{ {k} }} else {{ {k2} }}', f'if {c2} {{ {s} }} else {{ {s2} }}'
            k2, s2 = self.within([v], both); return f'(if let mut {v} = {k}; {k2})', f'{{ let mut {v} = {s}; {s2} }}'
        k2, s2 = self.within([v], make); return f'{{ let mut {v} = {k}; {k2} }}', f'{{ let mut {v} = {s}; {s2} }}'

    def note(self, d):
        """A value of the type `Note`."""
        r = self.r; mine = self.movable(); w = r.randrange(16 if d > 0 else 4)
        if w < 2 and mine: v = r.choice(mine); self.gone.add(v); return v, v
        if w < 4: k, s = self.int(max(d - 1, 0)); return f'note({k})', f'note({s})'
        if w < 7: (k, s), (k2, s2), (k3, s3) = self.note(d - 1), self.note(d - 1), self.int(d - 1); return f'join({k}, {k2}, {k3})', f'join({s}, {s2}, {s3})'
        if w < 9: (k, s), (k2, s2) = self.note(d - 1), self.int(d - 1); return self.or_jump(f'some({k}, {k2})', f'some({s}, {s2})')
        if w == 9 and mine:
            v = r.choice([v for v in self.usable(self.notes) if v not in self.fixed] or mine); k, s = self.note(d - 1); return f'replace(&mut {v}, {k})', f'std::mem::replace(&mut {v}, {s})'
        if w == 10: (k, s), (k2, s2) = self.note(d - 1), self.note(d - 1); return self.or_jump(f'[{k}, {k2}].pop()', f'vec![{s}, {s2}].pop()')
        if w == 11 and self.lists and (v := r.choice(self.lists)) not in self.fixed: return self.or_jump(f'{v}.pop()', f'{v}.pop()')
        if w == 12: (k, s), (k2, s2), (k3, s3) = self.note(d - 1), self.int(d - 1), self.note(d - 1); f = r.choice('ac'); return f'Two(a: {k}, b: {k2}, c: {k3}).{f}', f'(Two {{ a: {s}, b: {s2}, c: {s3} }}).{f}'
        if w == 13:
            k, s = self.way(d - 1); a, b = self.jump(); return f'(when {k} {{ One(q) {{ q }} Both(p, q) {{ q }} Not {a} }})', f'(match {s} {{ Way::One(q) => {{ q }} Way::Both(p, q) => {{ q }} Way::Not => {b} }})'
        return self.either(lambda: self.note(d - 1), d)

    def way(self, d):
        r = self.r; w = r.randrange(5)
        if w < 2: k, s = self.note(d); return f'Way.One({k})', f'Way::One({s})'
        if w < 4: (k, s), (k2, s2) = self.note(d), self.note(d); return f'Way.Both({k}, {k2})', f'Way::Both({s}, {s2})'
        return 'Way.Not', 'Way::Not'

    def block(self, k, s, loop=False, notes=(), ints=(), fixed=()):
        self.line(k, s); self.depth += 1; before = list(self.notes), list(self.lists), list(self.ints), set(self.fixed), self.outer; self.loops += loop
        if loop: self.outer = {*self.notes, *self.others()}
        self.notes += notes; self.ints += ints; self.fixed |= {*notes, *fixed}
        for _ in range(self.r.choice([1, 1, 2, 3])): self.statement()
        self.depth -= 1; self.notes, self.lists, self.ints, self.fixed, self.outer = before; self.loops -= loop

    def statement(self):
        r = self.r; self.left -= 1; w = r.randrange(20); d = r.choice([1, 2, 2, 3])
        if self.left < 0 or self.depth > 3: w = r.randrange(11)
        free = [v for v in self.notes if v not in self.fixed]
        if w < 2: k, s = self.int(d); self.line(f'print({k})', f'println!("{{}}", {s});')
        elif w < 5: v = self.name('a'); k, s = self.note(d); self.line(f'let mut {v} = {k}', f'let mut {v} = {s};'); self.notes.append(v)
        elif w < 7 and free: v = r.choice(free); k, s = self.note(d); self.line(f'{v} = {k}', f'{v} = {s};'); self.gone.discard(v)
        elif w == 7 and (ls := [v for v in self.lists if v not in self.fixed]): v = r.choice(ls); k, s = self.note(d); self.line(f'{v}.push({k})', f'{v}.push({s});')
        elif w == 8: k, s = self.note(d); self.line(f'eat({k})', f'eat({s});')
        elif w == 9: v = r.choice([v for v in self.ints if v[0] == 'm']); (k, s), o = self.int(d), r.choice(['=', '+=']); self.line(f'{v} {o} {k}', f'{v} {o} {s};')
        elif w == 10: v = self.name('l'); (k, s), (k2, s2) = self.note(d - 1), self.note(d - 1); self.line(f'let mut {v} = [{k}, {k2}]', f'let mut {v} = vec![{s}, {s2}];'); self.lists.append(v)
        elif w < 13:
            # Jumps in the range belong to the loop outside.
            i = self.name('i'); (k, s), (k2, s2) = r.choice([('0', '0'), self.int(d - 1)]), self.int(d - 1); k2, s2 = f'({k2}).min(3)', f'({s2}).min(3)'
            self.block(f'for {i} in {k}..{k2} {{', f'for {i} in {s}..{s2} {{', True, ints=[i]); self.line('}', '}')
        elif w == 13:
            x = self.name('x'); (k, s), (k2, s2) = self.note(d - 1), self.note(d - 1); self.block(f'for {x} in [{k}, {k2}] {{', f'for {x} in &vec![{s}, {s2}] {{', True, notes=[x]); self.line('}', '}')
        elif w == 14 and self.lists: x = self.name('x'); v = r.choice(self.lists); self.block(f'for {x} in &{v} {{', f'for {x} in &{v} {{', True, notes=[x], fixed=[v] if r.random() < .95 else []); self.line('}', '}')
        elif w == 15: self.while_(d)
        elif w < 18:
            # Half of them have a variable in front of the condition, which is there until the last `}`.
            v = self.name('a') if r.random() < .5 else ''; notes = list(self.notes); front = ''
            if v: k, s = self.note(d); front = f'let mut {v} = {k}; '; self.line('', f'{{ let mut {v} = {s};'); self.notes.append(v)
            c, c2 = self.bool(d); before = set(self.gone); self.block(f'if {front}{c} {{', f'if {c2} {{'); one = self.gone; self.gone = before
            if r.random() < .6: self.block('} else {', '} else {')
            self.gone = self.gone | one; self.line('}', '} }' if v else '}'); self.notes = notes
        elif w == 18:
            c, c2 = self.int(d); before = set(self.gone); self.line(f'when {c} {{', f'match {c2} {{'); self.depth += 1; self.block('1 | 2 {', '1 | 2 => {'); one = self.gone; self.gone = before; self.line('}', '}')
            self.block('_ {', '_ => {'); self.line('}', '}'); self.gone |= one; self.depth -= 1; self.line('}', '}')
        else: k, s = self.way(d); self.line(f'let _ = {k}', f'let _w = {s};')   # `let _ = x` closes `x` at once in Rust, and at the end of the block in Kraken

    def while_(self, d, wrong=False):
        w = self.name('w'); self.line(f'let mut {w} = 0', f'let mut {w} = 0;'); before = self.r, self.in_while
        # No jump in the condition, or one in there on purpose.
        while True:
            state = self.jumps, set(self.gone), self.n; self.in_while = wrong; k, s = self.bool(d); self.in_while = before[1]
            if (self.jumps > state[0]) == wrong and (not wrong or re.search(r'\b(break|continue) \}', k)): break
            self.jumps, self.gone, self.n = state
        # The condition can also be only a call, or begin with `!`. A call that counts ends the loop.
        o = self.r.randrange(6); step = f'step(&mut {w})'
        if o < 2 or wrong: self.line(f'while {w} < 3 && {k} {{', f'while {w} < 3 && {s} {{'); self.depth += 1; self.line(f'{w} += 1', f'{w} += 1;'); self.depth -= 1
        else: a, b = [[step, f'!!{step}', f'{step} && ({c} || !{c})', f'!(!{step} || {c})'][o - 2] for c in (k, s)]; self.line(f'while {a} {{', f'while {b} {{')
        self.block('', '', True); self.line('}', '}')

    def moved_before_jump(self):
        r = self.r; two = lambda k, s=None: self.line(k, k + ';' if s is None else s); loop = r.randrange(4); n = self.name('i')
        if r.random() < .3: self.statement()
        if loop < 2: head = f'for {n} in 0..3 {{'; two(head, head)
        elif loop == 2: self.line(f'let mut {n} = 0', f'let mut {n} = 0;'); two(f'while {n} < 3 {{', f'while {n} < 3 {{')
        else: two(f'let xs{n} = [1, 2, 3]', f'let xs{n} = vec![1, 2, 3];'); two(f'for {n} in xs{n} {{', f'for {n} in xs{n} {{')
        self.depth += 1
        if loop == 2: two(f'{n} += 1')
        look = lambda text: ('print("%s", a0.n)' % text, 'println!("%s {}", a0.n);' % text)
        if r.random() < .3: self.line(*look('before'))
        ks, ss = r.choice([('eat(a0)', 'eat(a0);'), ('let b = a0; print(b.n)', 'let b = a0; println!("{}", b.n);'), ('print(a0.into(1))', 'println!("{}", a0.into(1));'), ('print(sum(&[a0], 2))', 'println!("{}", sum(&vec![a0], 2));')])
        if r.random() < .2: ks += '; a0 = note(30)'; ss += ' a0 = note(30);'
        jump = r.choice(['continue'] * 5 + ['break', 'return']); ks += '; ' + jump; ss += ' return Ok(())' if jump == 'return' and self.fails else ' ' + jump; way = r.randrange(4)
        if way < 2: self.line(f'if yes({n}) {{ {ks} }}', f'if yes({n}) {{ {ss} }}')
        elif way == 2: self.line(f'let q = may({n}) else {{ {ks} }}', f'let Some(q) = may({n}) else {{ {ss} }};'); self.line('print(q)', 'println!("{}", q);')
        else: self.line(f'when {n} {{ 1 {{ {ks} }} _ {{ print("another") }} }}', f'match {n} {{ 1 => {{ {ss} }} _ => {{ println!("another") }} }}')
        if r.random() < .2: self.line(*look('later'))
        self.depth -= 1; self.line('}', '}'); after = r.randrange(3)
        if after < 2: self.line(*[look('after'), ('eat(a0)', 'eat(a0);')][after])

    def write(self, i):
        self.line('let mut m = 4', 'let mut m: i64 = 4;'); self.ints.append('m'); self.line('let mut a0 = note(20)', 'let mut a0 = note(20);'); self.notes.append('a0')
        way = self.r.randrange(24)
        if way < 2: self.while_(2, True)
        elif way < 5: self.moved_before_jump()
        else:
            while self.left > 0 or not self.jumps: self.statement()
        return self.whole(i)

    def whole(self, i):
        self.line('print("end", m)', 'println!("end {}", m);'); k, s = '\n'.join(self.k), '\n'.join(self.s)
        if self.fails:
            return f'fn run_{i}() fails int {{\n{k}\n}}\nfn go_{i}() {{ run_{i}() else err {{ print("failed", err); return }} }}\n', f'fn run_{i}() -> Result<(), i64> {{\n{s}\n    Ok(())\n}}\nfn go_{i}() {{ if let Err(e) = run_{i}() {{ println!("failed {{e}}") }} }}\n'
        return f'fn go_{i}() {{\n{k}\n}}\n', f'fn go_{i}() {{\n{s}\n}}\n'


def rust_errors(f, starts):
    """What Rust says about each program, and the output of the ones that are right."""
    x = subprocess.run(['rustc', '--edition', '2024', '--emit', 'metadata', '-o', f[:-3] + '.rmeta', f], capture_output=True, text=True, errors='replace'); found = {}
    for e in re.split(r'^(?=error)', x.stderr, flags=re.M)[1:]:
        at = re.search(r'^ *--> .*\.rs:(\d+):', e, re.M); own = [i for i, s in starts.items() if at and s <= int(at.group(1))]
        if own: found.setdefault(own[-1], []).append(e.split('\n')[0])
    return found, x.returncode


def one(K, D, seed, make, KRAKEN, RUST):
    r = random.Random(seed); all_ = {i: make(r).write(i) for i in range(EACH)}; bad = []; n = collections.Counter(); why = []
    # Rust stops after the first kind of mistake: jumps in the condition of a `while` come before moves and borrows.
    wrong_in_rust = {}; left = dict(all_)
    while left:
        f, starts = file_of(f'{D}/{seed}.rs', RUST, left, 1); found, code = rust_errors(f, starts)
        if not code: break
        if not found: return n, [f'{seed} RUST refuses {f} without a place'], why
        for i, e in found.items():
            wrong_in_rust[i] = e[0]; left.pop(i)
            if not re.search(r'E0(382|384|499|50[0-9]|59[04-7]|71[0-9]|267|268|381)', e[0]): bad.append(f'{seed} RUST has another error in {i} of {f}: {e[0]}')
    right = {}
    if left:
        b = f'{D}/{seed}_rust'; x = subprocess.run(['rustc', '--edition', '2024', '-o', b, f], capture_output=True, text=True, errors='replace')
        if x.returncode: return n, [f'{seed} RUST refuses {f}: {x.stderr[:200]}'], why
        try: x = subprocess.run([b], capture_output=True, text=True, timeout=60)
        except subprocess.TimeoutExpired: return n, [f'{seed} RUST does not end in 60 s: {f}'], why
        finally: os.remove(b)
        right = parts(x.stdout)
        if x.returncode: return n, [f'{seed} RUST stops in {f}: {x.stderr[:200]}'], why
    # Kraken gets all of them, and what it accepts runs. An error can hide another one, so what is accepted is checked again without the rest.
    mine = dict(all_); refused = {}
    while mine:
        f, starts = file_of(f'{D}/{seed}.kr', KRAKEN, mine, 0); found, wrong, ok = errors(K, f, starts)
        if wrong or ok: break
        if not any(i in mine for i in found): wrong = f'REFUSED without an error in one of the programs of {f}'; break
        for i in found:
            if i in mine: refused[i] = found[i][0]; mine.pop(i)
    if wrong: return n, bad + [f'{seed} {wrong}'], why
    save = lambda i: file_of(f'{D}/{seed}_{i}.kr', KRAKEN, {i: all_[i]}, 0)[0]
    for i, e in refused.items():
        if i in wrong_in_rust: n['refused by both'] += 1
        else: n['only refused by Kraken'] += 1; why.append((re.sub(r'`[^`]*`', '_', e)[:100], save(i)))
    fine = [i for i in mine if i not in wrong_in_rust]
    for i in mine:
        if i in wrong_in_rust: g = save(i); out, end = build_and_run(K, g); file_of(g[:-3] + '.rs', RUST, {i: all_[i]}, 1); bad.append(f'{seed} ACCEPTED a program that Rust refuses, {g}: {wrong_in_rust[i]}; ' + (end or 'it ran to the end'))
    if fine:
        f, _ = file_of(f'{D}/{seed}.kr', KRAKEN, {i: mine[i] for i in fine}, 0); out, wrong = build_and_run(K, f); got = parts(out)
        # A release build has to print exactly the same.
        other, stop = build_as_users_do(K, f)
        if stop: bad.append(f'{seed} {stop} in {f}')
        elif not wrong and other != out: bad.append(f'{seed} DIFFERS as a release build: {f}')
        if wrong: bad.append(f'{seed} {wrong} in {f}, after the start of {list(got)[-1] if got else "nothing"}')
        for i in fine:
            a, b = got.get(str(i), ''), right[str(i)]
            rest = lambda p: [l for l in p.split('\n') if not l.startswith('close ')]
            if rest(a) == rest(b) and sorted(a.split('\n')) == sorted(b.split('\n')): n['the same'] += 1; continue
            if wrong and (str(i) not in got or str(i) == list(got)[-1]): continue
            a, b = a.split('\n'), b.split('\n'); at = next((k for k, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b))); file_of(f'{D}/{seed}_{i}.rs', RUST, {i: all_[i]}, 1)
            bad.append(f'{seed} DIFFERS in {save(i)}, line {at + 1}: {a[at:at + 3]}, but Rust prints {b[at:at + 3]}')
    return n, bad, why


def run_all(make, kraken, rust):
    """Also for letfuzz.py, with its own programs."""
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s, make, kraken, rust), range(SEED, SEED + COUNT)))
    n = sum((x for x, _, _ in results), collections.Counter()); bad = [b for _, bs, _ in results for b in bs]
    for b in bad: print(b)
    if '-v' in sys.argv:
        seen = collections.defaultdict(list)
        for _, _, ws in results:
            for e, g in ws: seen[e].append(g)
        for e, gs in sorted(seen.items(), key=lambda x: -len(x[1])): print(f'{len(gs)} refused only by Kraken: {e}, such as {gs[0]}')
    print(f'{n["the same"]} of {COUNT * EACH} programs print the same as in Rust, {n["refused by both"]} are refused by both, {n["only refused by Kraken"]} only by Kraken; {len(bad)} problems')


if __name__ == '__main__': run_all(Program, KRAKEN, RUST)
