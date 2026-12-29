"""Random programs with an `if let` that gets a value or an error, in Kraken and in Rust.

    if let a4 = back(a0, 3) { eat(a4) } else e5 { print(e5.n); a1 = e5 }
    if yes(m) { m += 1 } else if let x6 = this(&note(7), m) { print(x6.n) } else e7 { print(e7.n) }
    let mut a8 = (if let a9 = got(a1, m) { a9 } else _ { note(1) })

Both blocks do what the blocks in letfuzz.py and elsefuzz.py do. The value and the error can be new, or point into a variable or into a new
value that was only made for the call. An `else` without a name leaves. Everything prints when it closes.

Rust gets a `match` for an `else` with a name, and an `if let` for one without. It decides whether the program is right, what it prints and
which values close, as in jumpfuzz.py.

Usage: iferrfuzz.py <kraken> <out> <seed> <count> [-v], with 60 programs for each of `count`. It needs `rustc`."""
import elsefuzz, jumpfuzz


class Program(elsefuzz.Program):
    def call(self, d):
        """A call that can fail: both forms, what its value is, and what its error is."""
        r = self.r; w = r.randrange(7); (n, m) = self.int(d - 1)
        if w < 2: k, s = self.note(d - 1); return f'got({k}, {n})', f'got({s}, {m})', 'own', 'Bad'
        if w < 4: k, s = self.note(d - 1); return f'back({k}, {n})', f'back({s}, {m})', 'own', 'Note'
        if w == 4: return f'count({n})', f'count({m})', 'int', 'Bad'
        there = self.usable(self.notes)
        if w == 5 and there: v = r.choice(there); k = s = v if v[0] == 'x' else f'&{v}'
        else: k, s = self.note(d - 1); k, s = f'&{k}', f'&{s}'
        return f'this({k}, {n})', f'this({s}, {m})', 'ref', 'ref'

    def with_name(self, name, kind, make):
        """`make`, where `name` is a value or an error."""
        before = list(self.notes), list(self.ints), set(self.fixed)
        if name and kind in ('own', 'Note', 'ref'): self.notes.append(name); self.fixed |= {name}
        if name and kind == 'own' and self.r.random() < .5: self.fixed.discard(name)
        if name and kind == 'int': self.ints.append(name)
        out = make(); self.notes, self.ints, self.fixed = before; self.gone.discard(name); return out

    def body(self, *lines, **more):
        muts = list(self.muts); super().body(*lines, **more); self.muts = muts

    def names(self, value, error):
        r = self.r; x = self.name({'own': 'a', 'int': 'i', 'ref': 'x'}[value]); e = self.name('x' if error == 'ref' else 'e') if r.random() < .75 else None
        return x, r.choice(['mut ', '']) if value == 'own' else '', e

    def if_error(self):
        """`if let x = f() { } else e { }`, sometimes at the end of a chain."""
        r = self.r; self.left -= 1; self.blocks += 1; d = r.choice([0, 1, 1, 2]); ends = []; k0 = s0 = ''; last = '}'
        if r.random() < .3:
            before = set(self.gone); c, c2 = self.bool(0); self.body(f'if {c} {{', f'if {c2} {{', 0); ends.append(self.gone); self.gone = before; k0, s0, last = '} else ', '} else { ', '} }'
        k, s, value, error = self.call(d); x, mut, e = self.names(value, error); before = set(self.gone); leaves = r.random() < .25
        head = f'{s0}if let Ok({mut}{x}) = {s} {{' if leaves else f'{s0}match {s} {{ Ok({mut}{x}) => {{'
        self.with_name(x, value, lambda: self.body(f'{k0}if let {mut}{x} = {k} {{', head, 0, own=x if value == 'own' else None)); ends.append(self.gone); self.gone = set(before)
        if leaves:
            self.body('} else {', '} else {', 0); a, b = self.jump(); self.depth += 1; self.line(a[2:-2], b[2:-2] + ';'); self.depth -= 1
        else:
            def body():
                self.body(f'}} else {e or "_"} {{', f'}} Err({e or "_"}) => {{', 0); self.depth += 1
                if e and r.random() < .4: self.line(f'print({e}.n)', f'println!("{{}}", {e}.n);')
                if e and error == 'Note' and e not in self.gone and r.random() < .3: self.line(f'eat({e})', f'eat({e});')
                self.depth -= 1
            self.with_name(e, error, body); last = '}' + last
        ends.append(self.gone if not leaves else set(before)); self.line('}', last); self.gone = set().union(*ends)

    def error_value(self, make, d):
        """The same as a value."""
        r = self.r; self.blocks += 1; self.nested += 1; k, s, value, error = self.call(d); x, mut, e = self.names(value, error); before = set(self.gone)
        def side(name, kind):
            ks, ss = self.first(name if kind in ('Note', 'Bad') else None, kind)
            if name and kind in ('own', 'Note') and make == self.note and name not in self.gone and r.random() < .5: a = b = name
            else: a, b = make(d - 1)
            return '; '.join(ks + [a]), ' '.join(ss + [b])
        a, b = self.with_name(x, value, lambda: side(x, value)); one = self.gone; self.gone = set(before); c, f = self.with_name(e, error, lambda: side(e, error)); self.gone |= one; self.nested -= 1
        return f'(if let {mut}{x} = {k} {{ {a} }} else {e or "_"} {{ {c} }})', f'(match {s} {{ Ok({mut}{x}) => {{ {b} }}, Err({e or "_"}) => {{ {f} }} }})'

    def note(self, d):
        if d > 0 and self.nested < 3 and self.r.random() < .2: return self.kind('note', lambda d: self.error_value(self.note, d), d)
        return super().note(d)

    def int(self, d):
        if d > 0 and self.nested < 3 and self.r.random() < .08: return self.kind('int', lambda d: self.error_value(self.int, d), d)
        return super().int(d)

    def statement(self):
        if self.r.random() < .35 and self.depth < 4 and self.left > -3: return self.if_error()
        super().statement()


if __name__ == '__main__': jumpfuzz.run_all(Program, elsefuzz.KRAKEN, elsefuzz.RUST)
