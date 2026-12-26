"""Random programs with values that change while an `if let`, a `when` or an `else` looks at them, in Kraken and in Rust.

    if let a3 = o1 { eat(a3) } else { let p4 = &mut o1; *p4 = note(5) }
    when w2 { One(a5) { w2 = Way.Both(a5, note(1)) } _ { print("else"); w2 = Way.Not } }

There are variables of the types `Note`, `Note?` and `Way`, an enum. An `if let`, a `when` or an `else` moves out of one, points into it, or
gets a new value. Then the branches and the condition give new values to the same variables: by name, through a pointer, in a function, or
only inside. Half of the programs are small, so that nothing else hides a mistake. In the others, all of it can stand in loops, in each other
and in the middle of an expression. The branches can jump out, as in jumpfuzz.py.

Rust gets the same program, as in jumpfuzz.py: it decides whether the program is right, what it prints, and which values close. A value that
closes twice or never is a difference.
Two things are right in Rust, and refused by Kraken: after `let x = o else { .. }`, `o` is gone in the `else` too, and after `when w { One(a) { .. }
Not { .. } }`, `w` is gone in the arm of `Not` too. Only a new value for the whole variable is right there. So this is rare here.

Usage: letfuzz.py <kraken> <out> <seed> <count> [-v], with 60 programs for each of `count`. It needs `rustc`."""
import re

import jumpfuzz

KRAKEN = jumpfuzz.KRAKEN + '''fn put(o: &mut (Note?), v: Note?) { print("put"); *o = v }
fn turn(w: &mut Way, v: Way) { print("turn"); *w = v }
fn at(xs: &[Note], n: int) -> &Note? { print("at", n); return n < 0 ? none : xs.get(n) }
fn num(o: &(Note?)) -> int { let x = o else { return -1 }; return x.n }
fn size(w: &Way) -> int { return when w { One(a) { a.n } Both(a, b) { a.n * 100 + b.n } Not { -1 } } }
'''
RUST = jumpfuzz.RUST + '''fn put(o: &mut Option<Note>, v: Option<Note>) { println!("put"); *o = v }
fn turn(w: &mut Way, v: Way) { println!("turn"); *w = v }
fn at(xs: &[Note], n: i64) -> Option<&Note> { println!("at {n}"); if n < 0 { None } else { xs.get(n as usize) } }
fn num(o: &Option<Note>) -> i64 { let Some(x) = o else { return -1 }; x.n }
fn size(w: &Way) -> i64 { match w { Way::One(a) => a.n, Way::Both(a, b) => a.n * 100 + b.n, Way::Not => -1 } }
'''


def uses(text, v): return re.search(rf'\b{v}\b', text)


class Program(jumpfuzz.Program):
    def __init__(self, r):
        super().__init__(r); self.left = r.choice([1, 2, 3]); self.opts = []; self.ways = []; self.muts = []; self.lets = 0; self.small = r.random() < .5

    def others(self): return self.opts + self.ways + self.muts
    def block(self, *a, **b):
        before = list(self.opts), list(self.ways), list(self.muts); super().block(*a, **b); self.opts, self.ways, self.muts = before
    def movable_of(self, names): return [v for v in self.usable(names) if v not in self.outer or self.r.random() < .04]

    def change(self, d, v=None):
        """A statement that gives a variable another value."""
        r = self.r; all_ = self.opts * 3 + self.ways * 2 + [n for n in self.notes if n not in self.fixed] + self.muts * 2; w = r.randrange(6)
        if not v and not all_: return 'm += 1', 'm += 1;'
        v = v or r.choice(all_)
        if v in self.muts:   # a `&mut Note`
            if w < 2: k, s = self.int(d - 1); return f'{v}.n += {k}', f'{v}.n += {s};'
            if w < 4: k, s = self.int(d - 1); return f'print({v}.bump({k}))', f'println!("{{}}", {v}.bump({s}));'
            k, s = self.note(d - 1); return f'*{v} = {k}', f'*{v} = {s};'
        make = self.opt if v in self.opts else self.way if v in self.ways else self.note; e, t = make(d - 1); gone = v in self.gone
        if v in self.opts and (r.random() < .5 or e in (v, f'{v}.take()')): e, t = self.note(d - 1); t = f'Some({t})'
        if w > 1 and (gone or uses(e, v)) and r.random() < .95: w = 0
        if w < 2: self.gone.discard(v); return f'{v} = {e}', f'{v} = {t};'
        if w == 2: p = self.name('p'); return f'let {p} = &mut {v}; *{p} = {e}', f'let {p} = &mut {v}; *{p} = {t};'
        if v in self.opts:
            if w == 3: a = self.name('p'); k, s = self.note(d - 1); return f'if let {a} = &mut {v} {{ *{a} = {k} }}', f'if let Some({a}) = &mut {v} {{ *{a} = {s}; }}'
            if w == 4: return f'let _ = {v}.take()', f'let _w = {v}.take();'
            return f'put(&mut {v}, {e})', f'put(&mut {v}, {t});'
        if v in self.ways: return f'turn(&mut {v}, {e})', f'turn(&mut {v}, {t});'
        return f'let _ = replace(&mut {v}, {e})', f'let _w = std::mem::replace(&mut {v}, {t});'

    def opt(self, d, known=True):
        """A value of the type `Note?`. With `known`, the place where it goes gives its type."""
        r = self.r; w = r.randrange(14) if d > 0 else r.choice([0, 2, 4, 5, 10, 10]); mine = self.movable_of(self.opts); there = self.usable(self.opts)
        if w < 2 and mine: v = r.choice(mine); self.gone.add(v); return v, v
        if w < 4 and there: v = r.choice(there); return f'{v}.take()', f'{v}.take()'
        if w == 4 and known: return 'none', 'None'
        if w < 8 or not known and w in (10, 11): (k, s), (k2, s2) = self.note(d - 1), self.int(d - 1); return f'some({k}, {k2})', f'some({s}, {s2})'
        if w == 8 and there and not uses((ks := self.opt(d - 1))[0], v := r.choice(there)): return f'replace(&mut {v}, {ks[0]})', f'std::mem::replace(&mut {v}, {ks[1]})'
        if w == 8: w = 9
        if w == 9: k, s = self.note(d - 1); return f'[{k}].pop()', f'vec![{s}].pop()'
        if w < 12: k, s = self.note(d - 1); return (k, f'Some({s})') if known else (f'some({k}, 1)', f'some({s}, 1)')
        (a, b), (k, s) = self.change(d), self.opt(d - 1, False); return f'{{ {a}; {k} }}', f'{{ {b} {s} }}'

    def way(self, d):
        r = self.r; mine = self.movable_of(self.ways); w = r.random()
        if mine and w < .25: v = r.choice(mine); self.gone.add(v); return v, v
        if w > .85 and d > 0 and (there := self.usable(self.ways)): v = r.choice(there); k, s = super().way(d - 1); return f'replace(&mut {v}, {k})', f'std::mem::replace(&mut {v}, {s})'
        return super().way(d)

    def int(self, d):
        r = self.r
        if d > 0 and r.random() < .15:
            if r.random() < .5: (a, b), (k, s) = self.change(d), super().int(d - 1); return f'{{ {a}; {k} }}', f'{{ {b} {s} }}'
            vs = [f'num(&{v})' for v in self.usable(self.opts)] + [f'size(&{v})' for v in self.usable(self.ways)]
            if vs: v = r.choice(vs); return v, v
        return super().int(d)

    def either(self, make, d):
        """`if let`, `else` and `when` as values, too."""
        if self.r.random() < .5: k, s = self.steps(make, d, True); return f'({k})', f'({s})'
        return super().either(make, d)

    def steps(self, make, d, first=False):
        """An `if let` with a value, or an `if`. Its `else` can have the next one, also without a block around it."""
        r = self.r
        if first or r.random() < .7:
            self.lets += 1; k, s, new, back = self.look_at(d); k, s = f'if let {new[0]} = {k}', f'if let Some({new[0]}) = {s}'
            a, b = self.new_ones(new, back, lambda: self.changed(make, d)); gone, self.gone = self.gone, set(self.gone) - back
        else: k, s = self.bool(d - 1); k, s, back, before = f'if {k}', f'if {s}', (), set(self.gone); a, b = self.changed(make, d); gone, self.gone = self.gone, before
        if r.random() < .5: c, e = self.steps(make, d)
        else: c, e = self.changed(make, d, back); c, e = f'{{ {c} }}', f'{{ {e} }}'
        self.gone |= gone; return f'{k} {{ {a} }} else {c}', f'{s} {{ {b} }} else {e}'

    def note(self, d):
        if d > 0 and self.r.random() < .12: k, s = self.opt(d, False); (a, b) = self.branches(lambda: None, lambda: self.note(d - 1))[1]; a = f'({a})' if a[0] == '{' else a; return f'({k} else {a})', f'(match {s} {{ Some(x) => x, None => {b} }})'
        if d > 0 and self.r.random() < (.4 if self.small else .1): k, s = self.steps(lambda: self.note(d - 1), d, True); return f'({k})', f'({s})'
        return super().note(d)

    def changed(self, make, d, back=()):
        """A value, and most of the time a change in front of it."""
        r = self.r; back = [v for v in back if r.random() < .8]
        if not back and r.random() < .5: return make()
        (a, b), (k, s) = self.change(d, *back[:1]), make(); return f'{a}; {k}', f'{b} {s}'

    def look_at(self, d):
        """What stands behind `if let x =`: both forms, the kind and name of the new variable, and what is still there in the `else`."""
        r = self.r; there = self.usable(self.opts); w = r.randrange(8)
        if w < 3 and there: v = r.choice(there); self.gone.add(v); return v, v, (r.choice(['', 'mut ']) + self.name('a'), 'own'), {v}
        if w == 3 and there: v = r.choice(there); return f'&{v}', f'&{v}', (self.name('x'), 'ref'), {v}
        if w < 6 and there: v = r.choice(there); return f'&mut {v}', f'&mut {v}', (self.name('x'), 'mut'), {v}
        if w == 6: (k, s), (k2, s2), (k3, s3) = self.note(d - 1), self.note(d - 1), self.int(d - 1); return f'at(&[{k}, {k2}], {k3})', f'at(&vec![{s}, {s2}], {s3})', (self.name('x'), 'ref'), set()
        k, s = self.opt(d, False); return k, s, (r.choice(['', 'mut ']) + self.name('a'), 'own'), set()

    def point(self, new, kind, back):
        """Where one of these points into a variable, only one of them is used. The other way round, both are wrong most of the time."""
        if kind == 'own' or self.r.random() < .75:
            self.notes += new; self.muts += new if kind == 'mut' else ()
            if kind != 'own': self.opts = [v for v in self.opts if v not in back]; self.ways = [v for v in self.ways if v not in back]
    def new_ones(self, new, back, make):
        """`make` with the new variable of an `if let`, which is only there in its block."""
        v = new[0].split()[-1]; before = list(self.notes), list(self.muts), set(self.fixed), list(self.opts); self.point([v], new[1], back)
        if new[1] != 'own' or 'mut' not in new[0]: self.fixed.add(v)
        out = make(); self.notes, self.muts, self.fixed, self.opts = before; self.gone.discard(v); return out

    def body(self, k, s, d, back=(), own=None):
        """The lines of one branch. Most of them begin or end with a change."""
        r = self.r; self.line(k, s); self.depth += 1; before = list(self.notes), list(self.lists), list(self.ints), set(self.fixed), list(self.opts), list(self.ways)
        def change(*v): self.line(*self.change(d, *v))
        if own and self.opts and r.random() < .3: self.line(*(lambda v, w: (f'{v} = {w}', f'{v} = Some({w});'))(r.choice(self.opts), own)); self.gone.add(own); self.gone.discard(self.k[-1].split()[0])
        if back and r.random() < .7 and back[0] in self.opts + self.ways: change(*back)
        for _ in range(r.choice([0, 0, 1] if self.small else [0, 1, 1, 2])): self.statement()
        if r.random() < .5: change()
        self.depth -= 1; self.notes, self.lists, self.ints, self.fixed, self.opts, self.ways = before

    def after(self, back):
        """What was moved out of a variable from outside of a loop has to come back for the next round. And one more look at it."""
        for v in back:
            if v in self.gone and (v in self.outer or self.r.random() < .4): self.line(*self.set(v))
            if v not in self.gone and self.r.random() < .5: f = 'num' if v in self.opts else 'size'; self.line(f'print({f}(&{v}))', f'println!("{{}}", {f}(&{v}));')
    def set(self, v):
        k, s = self.opt(1) if v in self.opts else self.way(1); self.gone.discard(v); return f'{v} = {k}', f'{v} = {s};'

    def if_let(self, d):
        """`if let x = o { } else if let y = p { } else { }`"""
        r = self.r; ends = []; all_ = set(); start = ''
        for i in range(r.choice([1, 1, 1, 2, 3])):
            k, s, new, back = self.look_at(d); all_ |= back; before = set(self.gone)
            self.new_ones(new, back, lambda: self.body(f'{start}if let {new[0]} = {k} {{', f'{start}if let Some({new[0]}) = {s} {{', d, own=new[0].split()[-1] if new[1] == 'own' else None)); ends.append(self.gone); start = '} else '
            self.gone = before - back if r.random() < .97 else before   # in the `else`, the value wasn't moved
        if r.random() < .85: self.body('} else {', '} else {', d, sorted(back)[:1])
        self.line('}', '}'); self.gone = self.gone.union(*ends); self.after(sorted(all_))

    def when(self, d):
        r = self.r; self.lets += 1
        if self.opts and r.random() < .3:
            v = r.choice(self.opts); there = self.usable([v]); k, s = (v, v) if there else self.opt(d, False); back = {v} if there else set(); arms = [('none', 'None', []), ('_', 'Some(_)' if r.random() < .5 else '_', [])]; kind = 'own'
        else:
            there = self.usable(self.ways); w = r.randrange(6); a, b, c = self.name('a'), self.name('a'), self.name('a'); back = set(); kind = 'own'
            if w < 5 and there:
                v = r.choice(there); back = {v}; kind = ['own', 'own', 'own', 'mut', 'ref'][w]; p = {'own': '', 'mut': '&mut ', 'ref': '&'}[kind]; k = s = p + v
                if kind != 'own': a, b, c = (x.replace('a', 'x') for x in (a, b, c))
            else: k, s = self.way(d)
            arms = [(f'One({a})', f'Way::One({a})', [a]), (f'Both({b}, {c})', f'Way::Both({b}, {c})', [b, c]), ('Not', 'Way::Not', [])]
            if r.random() < .4: arms[r.randrange(1, 3):] = [('_', '_', [])]
        self.line(f'when {k} {{', f'match {s} {{'); self.depth += 1; before = set(self.gone); ends = []
        for k, s, new in arms:
            # Rust only moves in the branches with a new variable, and Kraken in all of them. So all of them give it a new value first.
            self.gone = before | (back if kind == 'own' and (new or arms[0][0] != 'none') and (new or r.random() < .97) else set()); old = list(self.notes), list(self.muts), set(self.fixed), list(self.ways); self.point(new, kind, back if new else ()); self.fixed |= set(new)
            self.body(f'{k} {{', f'{s} => {{', d, [v for v in sorted(back) if v in self.ways + self.opts and r.random() < .8], r.choice(new) if new and kind == 'own' else None); self.line('}', '}'); self.notes, self.muts, self.fixed, self.ways = old; ends.append(self.gone - set(new))
        self.depth -= 1; self.line('}', '}'); self.gone = set().union(*ends); self.after(sorted(back))

    def let_else(self, d):
        """`let x = o else { o = ..; return }`"""
        # In Rust, the variable is still there in this `else`, as it is after an `if let` in Kraken. Kraken only lets it get a new value here.
        r = self.r; k, s, new, back = self.look_at(d)
        while k[:3] == 'at(': k, s, new, back = self.look_at(d)   # that value is gone after this statement
        gone = self.gone; self.gone = gone - back if r.random() < .03 else set(gone); ks, ss = [], []
        for _ in range(self.r.choice([0, 1, 1, 2])): a, b = self.change(d, *(back if self.r.random() < .6 else ())); ks.append(a); ss.append(b)
        a, b = self.jump(); self.line(f'let {new[0]} = {k} else {{ {"; ".join(ks + [a[2:]])}', f'let Some({new[0]}) = ({s}) else {{ {" ".join(ss + [b[2:]])};'); self.gone = gone; v = new[0].split()[-1]; self.notes.append(v)
        if 'mut' not in new[0]: self.fixed.add(v)
        if new[1] == 'own': self.after(sorted(back))

    def statement(self):
        r = self.r; w = r.randrange(16 if self.small else 20); d = r.choice([0, 0, 1] if self.small else [1, 1, 2]); deep = self.depth > 3 or self.left < -3
        if w < 7 and not deep: self.left -= 1; self.lets += 1; self.if_let(d)
        elif w < 10 and not deep: self.left -= 1; self.when(d)
        elif w == 10: self.lets += 1; self.let_else(d)
        elif w < 14: self.line(*self.change(d))
        elif w == 14: v = self.name('o'); k, s = self.opt(d); self.line(f'let mut {v}: Note? = {k}', f'let mut {v}: Option<Note> = {s};'); self.opts.append(v)
        elif w == 15: v = self.name('w'); k, s = self.way(d); self.line(f'let mut {v} = {k}', f'let mut {v} = {s};'); self.ways.append(v)
        else: super().statement()

    def write(self, i):
        self.line('let mut m = 4', 'let mut m: i64 = 4;'); self.ints.append('m'); self.line('let mut a0 = note(20)', 'let mut a0 = note(20);'); self.notes.append('a0'); self.jumps = 1; r = self.r
        for v, a, b in ('o1', 'none', 'None'), ('o2', 'note(21)', 'Some(note(21))'):
            if r.random() < .5: a, b = 'none', 'None'
            self.line(f'let mut {v}: Note? = {a}', f'let mut {v}: Option<Note> = {b};'); self.opts.append(v)
        k, s = r.choice([('Way.Not', 'Way::Not'), ('Way.One(note(22))', 'Way::One(note(22))'), ('Way.Both(note(23), note(24))', 'Way::Both(note(23), note(24))')]); self.line(f'let mut w3 = {k}', f'let mut w3 = {s};'); self.ways.append('w3'); self.n = 3
        while self.left > 0 or not self.lets: self.statement()
        for v in self.opts + self.ways:
            if v not in self.gone: f = 'num' if v in self.opts else 'size'; self.line(f'print("{v}", {f}(&{v}))', f'println!("{v} {{}}", {f}(&{v}));')
        return self.whole(i)


if __name__ == '__main__': jumpfuzz.run_all(Program, KRAKEN, RUST)
