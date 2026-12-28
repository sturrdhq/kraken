"""Random programs with blocks after `else` that go on, in Kraken and in Rust.

    let a4 = got(a0, 3) else e { print(e.n); o1 = note(5); if yes(m) { break }; a2 }
    save(note(7), m) else e5 { eat(e5) }

A block gives a value, or nothing if nobody needs one. Before that it does what letfuzz.py does in its branches: it moves variables, gives
them new values, or uses pointers to them. In some blocks a part of the ways leaves. The value can be the error itself, an own variable, a
new value, a pointer or another `else`. What can be missing is an optional or an error, or both. The errors print when they close.

Rust gets the same program with a `match`, as in jumpfuzz.py: it decides whether the program is right, what it prints and which values close.

Usage: elsefuzz.py <kraken> <out> <seed> <count> [-v], with 60 programs for each of `count`. It needs `rustc`."""
import re

import jumpfuzz, letfuzz

KRAKEN = letfuzz.KRAKEN + '''struct Bad {
    n: int

    auto fn close(self) { print("close", self.n) }
}
struct Maybe { a: Note?, b: Note? }
fn bad(n: int) -> Bad { print("bad", n); return Bad(n: n) }
fn got(a: Note, n: int) -> Note fails Bad { print("got", a.n, n); if n % 3 == 0 { fail bad(a.n) }; return a }
fn back(a: Note, n: int) -> Note fails Note { print("back", a.n, n); if n % 3 == 0 { fail a }; return a }
fn count(n: int) -> int fails Bad { print("count", n); if n % 3 == 0 { fail bad(n) }; return n }
fn save(a: Note, n: int) fails Note { print("save", a.n, n); if n % 3 == 0 { fail a } }
fn both(a: Note, n: int) -> Note? fails Bad { print("both", a.n, n); if n % 3 == 0 { fail bad(n) }; return n % 3 == 1 ? none : a }
fn pick(a: &Note, n: int) -> &Note? { print("pick", n); return n % 3 == 0 ? none : a }
fn this(a: &Note, n: int) -> &Note fails &Note { print("this", n); if n % 3 == 0 { fail a }; return a }
fn mine(a: &mut Note, n: int) -> &mut Note? { print("mine", n); if n % 3 == 0 { return none }; return a }
fn is_there(o: Note?) -> bool { return o.is_some() }
'''
RUST = letfuzz.RUST + '''struct Bad { n: i64 }
impl Drop for Bad { fn drop(&mut self) { println!("close {}", self.n) } }
struct Maybe { a: Option<Note>, b: Option<Note> }
fn bad(n: i64) -> Bad { println!("bad {n}"); Bad { n } }
fn got(a: Note, n: i64) -> Result<Note, Bad> { println!("got {} {}", a.n, n); if n % 3 == 0 { return Err(bad(a.n)) } Ok(a) }
fn back(a: Note, n: i64) -> Result<Note, Note> { println!("back {} {}", a.n, n); if n % 3 == 0 { return Err(a) } Ok(a) }
fn count(n: i64) -> Result<i64, Bad> { println!("count {n}"); if n % 3 == 0 { return Err(bad(n)) } Ok(n) }
fn save(a: Note, n: i64) -> Result<(), Note> { println!("save {} {}", a.n, n); if n % 3 == 0 { return Err(a) } Ok(()) }
fn both(a: Note, n: i64) -> Result<Option<Note>, Bad> { println!("both {} {}", a.n, n); if n % 3 == 0 { return Err(bad(n)) } Ok(if n % 3 == 1 { None } else { Some(a) }) }
fn pick(a: &Note, n: i64) -> Option<&Note> { println!("pick {n}"); if n % 3 == 0 { None } else { Some(a) } }
fn this(a: &Note, n: i64) -> Result<&Note, &Note> { println!("this {n}"); if n % 3 == 0 { return Err(a) } Ok(a) }
fn mine(a: &mut Note, n: i64) -> Option<&mut Note> { println!("mine {n}"); if n % 3 == 0 { return None } Some(a) }
fn is_there(o: Option<Note>) -> bool { o.is_some() }
'''


class Program(letfuzz.Program):
    def __init__(self, r): super().__init__(r); self.kinds = []; self.blocks = 0; self.nested = 0

    def kind(self, name, make, d):
        self.kinds.append((name, d)); out = make(d); self.kinds.pop(); return out
    def int(self, d): return self.kind('int', super().int, d)

    def note(self, d):
        r = self.r; w = r.randrange(12) if d > 0 and self.nested < 3 else 9
        if w > 3: return self.kind('note', super().note, d)
        if w == 3 and (there := self.usable(self.opts)):
            v = r.choice(there); self.gone.add(v); return self.go_on(v, v, lambda _: self.note(d - 1), 'none', back={v})
        f, kind = r.choice([('got', 'Bad'), ('back', 'Note')]); (k, s), (k2, s2) = self.note(d - 1), self.int(d - 1)
        return self.go_on(f'{f}({k}, {k2})', f'{f}({s}, {s2})', lambda e: (e, e) if e and kind == 'Note' and (e not in self.gone or r.random() < .1) and r.random() < .4 else self.note(d - 1), kind)

    def or_jump(self, k, s):
        """The places of jumpfuzz.py with `may(..)`, `some(..)` and `.pop()`: here most blocks go on."""
        name, d = self.kinds[-1]; r = self.r
        if r.random() < .15 or self.nested > 2: return super().or_jump(k, s)
        make = self.int if name == 'int' else self.note
        if name == 'int' and r.random() < .4: k2, s2 = self.int(d - 1); return self.go_on(f'count({k2})', f'count({s2})', lambda e: (f'{e}.n',) * 2 if e and r.random() < .3 else make(d - 1), 'Bad')
        return self.go_on(k, s, lambda _: make(d - 1), 'none')

    def go_on(self, k, s, value, kind, back=()):
        """`kind` is the type of the error, or 'none' for an optional. `value` makes the last line, with the name of the error or none."""
        r = self.r; self.blocks += 1; self.nested += 1; e = self.name('e') if kind != 'none' and r.random() < .7 else None
        before = list(self.notes), set(self.fixed); gone = set(self.gone); self.gone -= set(back)
        if e and kind == 'Note': self.notes.append(e); self.fixed |= {e} if r.random() < .8 else set()
        ks, ss = self.first(e, kind, sorted(back)); (a, b) = value(e); self.notes, self.fixed = before; self.gone = (self.gone | gone) - {e}; self.nested -= 1
        name = '' if kind == 'none' else (e or '_') + ' '; way = {'none': 'None'}.get(kind, f'Err({e or "_"})'); found = 'Some' if kind == 'none' else 'Ok'
        return f'({k} else {name}{{ {"; ".join(ks + [a])} }})', f'(match {s} {{ {found}(x) => x, {way} => {{ {" ".join(ss + [b])} }} }})'

    def first(self, e, kind, back=()):
        """What a block does before its last line."""
        r = self.r; ks, ss = [], []
        for _ in range(r.choice([0, 1, 1, 2])):
            w = r.randrange(9); mine = self.movable(); there = self.usable(self.notes)
            if w == 0 and e and (e not in self.gone or r.random() < .1): a, b = f'print({e}.n)', f'println!("{{}}", {e}.n);'
            elif w < 3 and mine: v = r.choice(mine); self.gone.add(v); a, b = f'eat({v})', f'eat({v});'
            elif w == 3 and mine: v = r.choice(mine); n = self.name('a'); self.gone.add(v); a, b = f'let {n} = {v}; print({n}.n)', f'let {n} = {v}; println!("{{}}", {n}.n);'
            elif w == 4 and there: v = r.choice(there); a, b = f'print({v}.n)', f'println!("{{}}", {v}.n);'
            elif w == 5 and (own := [v for v in self.notes if v not in self.fixed]): v = r.choice(own); k, s = self.note(0); self.gone.discard(v); a, b = f'{v} = {k}', f'{v} = {s};'
            elif w == 6 and self.lists and (l := r.choice(self.lists)) not in self.fixed: k, s = self.note(0); a, b = f'{l}.push({k})', f'{l}.push({s});'
            elif w == 7:
                (c, c2), gone = self.bool(0), set(self.gone); a, b = self.jump(); self.gone = gone; a, b = f'if {c} {a}', f'if {c2} {b}'
            else: a, b = self.change(0, *(back[:1] if r.random() < .6 else ()))
            ks.append(a); ss.append(b)
        return ks, ss

    def save(self):
        """A statement whose block gives nothing, with whole statements in it."""
        r = self.r; d = r.choice([0, 1]); (k, s), (k2, s2) = self.note(d), self.int(d); self.blocks += 1; f, kind = r.choice([('save', 'Note')] * 3 + [('got', 'Bad'), ('some', 'none')])
        e = self.name('e') if kind != 'none' and r.random() < .75 else None; own = [e] if e and kind == 'Note' else []; name = '' if kind == 'none' else (e or '_') + ' '
        if r.random() < .3:
            before = set(self.gone); notes = list(self.notes); fixed = set(self.fixed); self.notes += own; self.fixed |= set(own); ks, ss = self.first(e, kind); self.notes, self.fixed = notes, fixed; self.gone = (self.gone | before) - {e}
            if own and r.random() < .3 and not any(re.search(rf'\b{e}\b(?!\.n)', x) for x in ks): ks.append(f'eat({e})'); ss.append(f'eat({e});')
            return self.line(f'{f}({k}, {k2}) else {name}{{ {"; ".join(ks)} }}', f'if let {"None" if kind == "none" else f"Err({e or chr(95)})"} = {f}({s}, {s2}) {{ {" ".join(ss)} }}')
        before = set(self.gone); self.block(f'{f}({k}, {k2}) else {name}{{', f'if let {"None" if kind == "none" else f"Err({e or chr(95)})"} = {f}({s}, {s2}) {{', notes=own); self.gone |= before; self.gone.discard(e); self.line('}', '}')

    def pointer(self):
        """`let x = pick(&a0, m) else { eat(a1); &a2 }`"""
        r = self.r; there = self.usable(self.notes); free = [v for v in there if v not in self.fixed]
        if not there: return self.line('m += 1', 'm += 1;')
        ref = lambda v: v if v[0] == 'x' else f'&{v}'; x = self.name('x'); k, s = self.int(1); w = r.randrange(5); a, b = r.choice(there), r.choice(there)
        self.nested += 1; self.blocks += 1; gone = set(self.gone); e = self.name('x')
        if w == 0 and free:
            a, b = r.choice(free), r.choice(free); ks, ss = self.first(None, 'none'); self.gone |= gone; self.nested -= 1
            self.line(f'let {x} = mine(&mut {a}, {k}) else {{ {"; ".join(ks + ["&mut " + b])} }}', f'let {x} = match mine(&mut {a}, {s}) {{ Some(x) => x, None => {{ {" ".join(ss + ["&mut " + b])} }} }};'); self.notes.append(x); self.muts.append(x); self.fixed.add(x)
        elif w < 3:
            ks, ss = self.first(None, 'none'); self.gone |= gone; self.nested -= 1; c = d = ref(b)
            if r.random() < .15: v = self.name('a'); q, t = self.note(0); ks.append(f'let {v} = {q}'); ss.append(f'let {v} = {t};'); c = d = f'&{v}'
            self.line(f'let {x} = pick({ref(a)}, {k}) else {{ {"; ".join(ks + [c])} }}', f'let {x} = match pick({ref(a)}, {s}) {{ Some(x) => x, None => {{ {" ".join(ss + [d])} }} }};'); self.notes.append(x); self.fixed.add(x)
        else:
            notes, fixed = list(self.notes), set(self.fixed); self.notes.append(e); self.fixed.add(e); ks, ss = self.first(e, 'ref'); last = r.choice([e, ref(b)]); self.notes, self.fixed = notes, fixed; self.gone |= gone; self.nested -= 1
            self.line(f'let {x} = this({ref(a)}, {k}) else {e} {{ {"; ".join(ks + [last])} }}', f'let {x} = match this({ref(a)}, {s}) {{ Ok(x) => x, Err({e}) => {{ {" ".join(ss + [last])} }} }};'); self.notes.append(x); self.fixed.add(x)
        if r.random() < .6: self.line(f'print({x}.n)', f'println!("{{}}", {x}.n);')
        if r.random() < .5: self.notes.remove(x); self.muts = [v for v in self.muts if v != x]

    def statement(self):
        r = self.r; w = r.randrange(16); deep = self.depth > 3 or self.left < -3
        if w < 3 and not deep: self.left -= 1; self.save()
        elif w == 3: self.left -= 1; self.pointer()
        elif w < 6: self.left -= 1; v = self.name('a'); k, s = self.note(2); self.line(f'let mut {v} = {k}', f'let mut {v} = {s};'); self.notes.append(v)
        elif w == 6:
            # An optional that can fail: a plain block after it is for the error, and gives an optional.
            self.left -= 1; v = self.name('o'); (k, s), (k2, s2) = self.note(1), self.int(1); k, s = self.go_on(f'both({k}, {k2})', f'both({s}, {s2})', lambda e: self.opt(1), 'Bad')
            self.line(f'let mut {v}: Note? = {k}', f'let mut {v}: Option<Note> = {s};'); self.opts.append(v)
        elif w == 7:
            # A field is only read, so it stays where it is.
            self.left -= 1; v, x = self.name('t'), self.name('x'); (k, s), (k2, s2) = self.opt(1), self.opt(1); there = self.usable(self.notes); self.line(f'let {v} = Maybe(a: {k}, b: {k2})', f'let {v} = Maybe {{ a: {s}, b: {s2} }};')
            if there:
                b = r.choice(there); b = b if b[0] == 'x' else f'&{b}'; self.blocks += 1; gone = set(self.gone); ks, ss = self.first(None, 'none'); self.gone |= gone
                self.line(f'let {x} = {v}.a else {{ {"; ".join(ks + [b])} }}', f'let {x} = match &{v}.a {{ Some(x) => x, None => {{ {" ".join(ss + [b])} }} }};'); self.line(f'print({x}.n)', f'println!("{{}}", {x}.n);')
        else: super().statement()

    def write(self, i):
        while True:
            out = super().write(i)
            if self.blocks: return out
            self.__init__(self.r)


if __name__ == '__main__': jumpfuzz.run_all(Program, KRAKEN, RUST)
