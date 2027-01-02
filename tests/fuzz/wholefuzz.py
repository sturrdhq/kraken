r"""Random programs with a struct that has a `&T` beside a `&mut T`, in Kraken and in Rust: is a `&mut` that was taken out put where the `&` was?

    struct Two { view: &str, data: &mut str }

A Two is alone, in one or two other structs, beside another one, or in a list. Functions get a pointer to it, take the whole Two or a struct around it
out with `replace`, put something else there, and set views from what they took out. Functions call other ones. At the end the program keeps a view, changes
some of the texts, and reads the view. In Rust each function stands where it is called, as in pairfuzz.py. That file also has the rest: what MEMORY, SUSPECT
and OUTPUT mean, and how the programs are run.

Usage: wholefuzz.py <kraken> <out> <seed> <count> [-v], with 60 programs for each of `count`."""
import re
import pairfuzz

INSIDE = {'Two': [], 'B': [('.w', 'Two')], 'C': [('.b', 'B')], 'D': [('.a', 'Two'), ('.b', 'Two')], 'L': [('.l[0]', 'Two')]}


def header(leaf, views):
    (kl, rl), (kw, rw), _, _ = pairfuzz.LEAVES[leaf]
    return f'''struct Two {{ view: {kw}, data: &mut {kl} }}
struct B {{ w: Two, n: int }}
struct C {{ b: B, other: {kw} }}
struct D {{ a: Two, b: Two }}
struct L {{ l: [Two], n: int }}
fn swap_in[T](a: &mut T from b, b: T) -> T from a {{ return replace(a, b) }}
''', f'''#![allow(warnings)]
use std::mem::replace;
fn say<T: std::fmt::Debug>(t: T) -> String {{ format!("{{:?}}", t).replace('"', "") }}
struct Two<'v, 'd> {{ view: {rw}, data: &'d mut {rl} }}
struct B<'v, 'd> {{ w: Two<'v, 'd>, n: i64 }}
struct C<'v, 'd, 'o> {{ b: B<'v, 'd>, other: {rw.replace("'v", "'o")} }}
struct D<'v, 'd, 'x, 'y> {{ a: Two<'v, 'd>, b: Two<'x, 'y> }}
struct L<'v, 'd> {{ l: Vec<Two<'v, 'd>>, n: i64 }}
'''


def inner(path, ty):
    yield path, ty
    for more, t in INSIDE[ty]: yield from inner(path + more, t)


class Program:
    def __init__(self, r, number, leaf, views):
        self.r, self.number, self.names = r, number, 0
        self.leaf, self.is_text = pairfuzz.LEAVES[leaf], leaf == 'text'
        self.functions, self.out, self.gone, self.wild = [], [], set(), r.choice([0, 0, .1, .3])
        known = {}
        for _ in range(r.choice([3, 4, 5])):
            n = self.name('s'); v = self.leaf[2](self.names * 10); self.add(f'let mut {n} = {v[0]}', f'let mut {n} = {v[1]};'); known[n] = ('T', False)
        own = list(known); hold = r.choice(['Two', 'B', 'B', 'C', 'D', 'L'])
        for _ in range(r.choice([1, 1, 1, 2])):
            ty = hold if r.random() < .7 else r.choice(list(INSIDE)); x = self.name('x'); m = self.make(known, ty, False)
            if m: self.add(f'let mut {x} = {m[0]}', f'let mut {x} = {m[1]};'); known[x] = (ty, False)
        for _ in range(r.choice([1, 1, 2, 2, 3])): self.call(known, 2)
        if r.random() < .2: self.statement(known, 0)
        views = []
        for path, _ in self.twos(known):
            if self.free(path + '.view') and r.random() < .7: v = self.name('v'); self.add(f'let {v} = {path}.view', f'let {v} = {path}.view;'); views.append(v)
        for n in r.sample(own, r.choice([1, 1, 2, 3])): self.change(n)
        for v in views: self.add(f'print({v})', f'println!("{{}}", say({v}));')
        for n in own:
            if r.random() < .5: self.add(f'print({n})', f'println!("{{}}", say(&{n}));')

    def add(self, kraken, rust): self.out.append((kraken, rust))
    def name(self, start): self.names += 1; return f'{start}{self.names}'
    def free(self, path): return not any(path == g or path.startswith(g + '.') or path.startswith(g + '[') or g.startswith(path + '.') or g.startswith(path + '[') for g in self.gone)
    def use(self, path):
        if self.r.random() >= self.wild: self.gone.add(path)

    def twos(self, known): return [(p, k[1]) for n, k in known.items() if k[0] in INSIDE for p, t in inner(n, k[0]) if t == 'Two' and self.free(n)]

    def data(self, known):
        """A `&mut T` that moves, or a new one."""
        ways = [(n, n, n) for n, k in known.items() if k[0] == 'M' and self.free(n)] * 3
        ways += [(f'{p}.data', f'{p}.data', f'{p}.data') for n, k in known.items() if k[0] in INSIDE and not k[1] and k[0] != 'L' for p, t in inner(n, k[0]) if t == 'Two' and self.free(p + '.data')]
        ways += [(f'&mut {n}', f'&mut {n}', n) for n, k in known.items() if k[0] == 'T' and self.free(n)]
        if not ways: return None
        a, b, path = self.r.choice(ways); self.gone.add(path) if a[0] != '&' else self.use(path); return a, b

    def view(self, known, taken=False):
        """A `&T`: a copy of one, one to a text here, or what a `&mut` leads to that nobody uses after this."""
        r = self.r; own = [(f'{p}.data', n) for n, k in known.items() if k[0] in INSIDE and not k[1] and n[0] == 'o' for p, t in inner(n, k[0]) if t == 'Two' and self.free(p + '.data')]
        if own and (taken or r.random() < .5): p = r.choice(own)[0]; self.use(p); return p, f'&*{p}'
        ways = [(n, n) for n, k in known.items() if k[0] == 'V'] * 2 + [(f'{p}.view', f'{p}.view') for p, _ in self.twos(known) if self.free(p + '.view')]
        ways += [(f'&{n}', f'&{n}') for n, k in known.items() if k[0] == 'T' and self.free(n)]
        moved = [n for n, k in known.items() if k[0] == 'M' and self.free(n)]
        if moved and r.random() < .3: n = r.choice(moved); self.use(n); return n, f'&*{n}'
        inside = [p for p, is_pointer in self.twos(known) if self.free(p + '.data')]
        if inside and r.random() < .08: p = r.choice(inside); self.use(p + '.data'); return f'{p}.data', f'&*{p}.data'
        if self.is_text and (not ways or r.random() < .3): return '"fixed"', '"fixed"'
        if not ways: return None
        w = r.choice(ways)
        if w[0][0] == '&': self.use(w[0][1:])
        return w

    def make(self, known, ty, old=True):
        whole = [p for n, k in known.items() if k[0] in INSIDE and not k[1] and k[0] != 'L' for p, t in inner(n, k[0]) if t == ty and self.free(p)] + [n for n, k in known.items() if k == ('L', False) and ty == 'L' and self.free(n)]
        if whole and old and self.r.random() < .4: p = self.r.choice(whole); self.gone.add(p); return p, p
        if ty == 'Two':
            d = self.data(known); v = d and self.view(known)
            return v and (f'Two(view: {v[0]}, data: {d[0]})', f'Two {{ view: {v[1]}, data: {d[1]} }}')
        if ty == 'D': a = self.make(known, 'Two', old); b = a and self.make(known, 'Two', old); return b and (f'D(a: {a[0]}, b: {b[0]})', f'D {{ a: {a[1]}, b: {b[1]} }}')
        a = self.make(known, {'B': 'Two', 'C': 'B', 'L': 'Two'}[ty], old)
        if not a: return None
        if ty == 'B': return f'B(w: {a[0]}, n: 1)', f'B {{ w: {a[1]}, n: 1 }}'
        if ty == 'L': return f'L(l: [{a[0]}], n: 1)', f'L {{ l: vec![{a[1]}], n: 1 }}'
        v = self.view(known); return v and (f'C(b: {a[0]}, other: {v[0]})', f'C {{ b: {a[1]}, other: {v[1]} }}')

    def change(self, n):
        if self.r.random() < .7: v = self.leaf[2](self.r.randrange(500, 999)); self.add(f'{n} = {v[0]}', f'{n} = {v[1]};')
        else: self.names += 1; self.add(f'{n}.{self.leaf[3].format(n=self.names)}', f'{n}.{self.leaf[3].format(n=self.names)};')

    def replace(self, known):
        """Takes a struct out of a place, and puts another one there."""
        r = self.r; places = [(p, t, k[1] and p == n) for n, k in known.items() if k[0] in INSIDE and self.free(n) for p, t in inner(n, k[0]) if self.free(p) and (k[1] or r.random() < .3)]
        if not places: return None
        p, t, is_pointer = r.choice(places); new = self.make({n: k for n, k in known.items() if n != p.split('.')[0].split('[')[0]}, t)
        if not new: return None
        o = self.name('o'); how = 'swap_in' if r.random() < .2 else 'replace'; self.add(f'let mut {o} = {how}({p if is_pointer else "&mut " + p}, {new[0]})', f'let mut {o} = replace(&mut {"*" if is_pointer else ""}{p}, {new[1]});')
        known[o] = (t, False); return p, o

    def statement(self, known, more):
        r = self.r; do = r.choice(['replace'] * 4 + ['view'] * 5 + ['data', 'field', 'whole', 'print', 'change', 'let'] + ['call'] * 2 * bool(more))
        twos = [p for p, _ in self.twos(known) if self.free(p + '.view')]
        if do == 'replace': self.replace(known)
        elif do == 'view' and twos:
            p = r.choice(twos); v = self.view(known, r.random() < .6)
            if v: self.add(f'{p}.view = {v[0]}', f'{p}.view = {v[1]};')
        elif do == 'data' and twos:
            p = r.choice(twos); d = self.data({n: k for n, k in known.items() if not p.startswith(n)})
            if d: self.add(f'{p}.data = {d[0]}', f'{p}.data = {d[1]};')
        elif do == 'field':
            here = [p for p, is_pointer in self.twos(known) if self.free(p + '.data')]
            if here:
                p = r.choice(here); d = self.data({n: k for n, k in known.items() if not p.startswith(n)})
                if d: m = self.name('m'); self.add(f'let {m} = replace(&mut {p}.data, {d[0]})', f'let {m} = replace(&mut {p}.data, {d[1]});'); known[m] = ('M', False)
        elif do == 'whole':
            n = r.choice([n for n, k in known.items() if k[0] in INSIDE and self.free(n)] or [None])
            m = n and self.make({a: k for a, k in known.items() if a != n}, known[n][0])
            if m: star = '*' if known[n][1] else ''; self.add(f'{star}{n} = {m[0]}', f'{star}{n} = {m[1]};')
        elif do == 'print' and twos: p = r.choice(twos); self.add(f'print({p}.view)', f'println!("{{}}", say({p}.view));')
        elif do == 'change':
            here = [p + '.data' for p, _ in self.twos(known) if self.free(p + '.data')]
            if here: p = r.choice(here); self.names += 1; t = f'{p}.{self.leaf[3].format(n=self.names)}'; self.add(t, t + ';')
        elif do == 'let' and twos: p = r.choice(twos); v = self.name('v'); self.add(f'let {v} = {p}.view', f'let {v} = {p}.view;'); known[v] = ('V', False)
        elif do == 'call': self.call(known, more - 1)

    def call(self, known, more):
        """A new function, and a call of it."""
        r = self.r; places = [(p, t, k[1] and p == n) for n, k in known.items() if k[0] in INSIDE and self.free(n) for p, t in inner(n, k[0]) if self.free(p)]
        if not places: return
        params, asked = {}, []; main = []
        for p, t, is_pointer in r.sample(places, min(len(places), r.choice([1, 1, 1, 2]))):
            if any(p.startswith(q) or q.startswith(p) for q in main): continue
            main.append(p); q = self.name('q'); params[q] = (t, True); asked.append((p if is_pointer else '&mut ' + p, f'&mut {"*" if is_pointer else ""}{p}'))
        others = {n: k for n, k in known.items() if not any(m.startswith(n) for m in main)}
        for kind in r.sample(['M', 'M', 'V', 'own'], r.choice([1, 2, 2, 3])):
            q = self.name({'M': 'm', 'V': 'w', 'own': 'o'}[kind]); t = 'Two' if kind == 'own' else kind; a = self.data(others) if kind == 'M' else self.view(others) if kind == 'V' else self.make(others, 'Two')
            if a: params[q] = (t, False); asked.append(a)
        texts = []; types = {'M': '&mut ' + self.leaf[0][0], 'V': self.leaf[1][0]}
        for q, (t, is_pointer) in params.items():
            rest = [n for n in params if n != q]; texts.append(f'{q}: {"&mut " if is_pointer else ""}{types.get(t, t)}' + (f' from {", ".join(rest)}' if is_pointer and rest and r.random() < .9 else ''))
        number = len(self.functions); self.functions.append(None); name = f'part_{self.number}_{number}'; outer, self.out = self.out, []; inner_known = dict(params); gives = None
        if r.random() < .6:
            # Most often: take something out, and set a view from it.
            got = self.replace(inner_known)
            if got:
                here = [p for p, is_pointer in self.twos(inner_known) if is_pointer]; v = here and self.view(inner_known, True)
                if v: p = r.choice(here); self.add(f'{p}.view = {v[0]}', f'{p}.view = {v[1]};')
        for _ in range(r.choice([0, 1, 2, 3])): self.statement(inner_known, more)
        olds = [(n, k[0]) for n, k in inner_known.items() if k[0] in INSIDE and not k[1] and self.free(n)]
        if olds and r.random() < .3: gives = r.choice(olds)
        body, self.out = self.out, outer; result = f' -> {gives[1]}' if gives else ''
        self.functions[number] = [f'fn {name}({", ".join(texts)}){result} {{', *('    ' + k for k, _ in body if k), *([f'    return {gives[0]}'] if gives else []), '}']
        f = name
        if r.random() < .15: f = self.name('f'); self.add(f'let {f} = {name}', '')
        o = self.name('o'); text = f'{f}({", ".join(a for a, _ in asked)})'
        self.add(f'let mut {o} = {text}' if gives else text, f'let mut {o} = {{' if gives else '{')
        for q, (_, a) in zip(params, asked): self.add('', f'let mut {q} = {a};')
        for _, b in body: self.add('', b)
        self.add('', f'{gives[0]} }};' if gives else '}')
        if gives: known[o] = (gives[1], False)


TWO = r'Two \{ view: "fixed", data: [^{}]+ \}'; WITH_B = rf'B \{{ w: {TWO}, n: 1 \}}'
FIXED = rf'{TWO}|{WITH_B}|C \{{ b: {WITH_B}, other: [^{{}}]+ \}}|D \{{ a: {TWO}, b: {TWO} \}}|L \{{ l: vec!\[{TWO}\], n: 1 \}}'


def in_order(text):
    """The Rust program for the second question to rustc, with a new variable in two places. rustc doesn't look at the order of the lines there: if a view was
    ever set from `data`, it counts everything that is in `data` at any time. Kraken sees the order, and so does rustc with a variable of its own.
    1. A whole struct gets a new value in which each view is a text in quotes: `x5 = B { w: Two { view: "fixed", data: &mut s2 }, n: 1 };`.
    2. `data` gets a pointer to another text: `let m7 = replace(&mut x5.w.data, &mut s2);` or `x5.w.data = &mut s2;`. The view has had its own before.
    The program does the same as before, and rustc still checks all of it, so what the view is set to later counts. The variables with an `x` are
    the ones of the program itself, and both only happen there outside of all blocks."""
    text = re.sub(rf'^    (x\d+ = (?:{FIXED});)$', r'    let mut \1', text, flags=re.M)
    return re.sub(r'^    ((?:let m\d+ = replace\(&mut )?(x\d+)[.\w\[\]]*\.data(?:, &mut s\d+\)| = &mut s\d+);)$', r'    let mut \2 = \2; \1', text, flags=re.M)


pairfuzz.header, pairfuzz.Program, pairfuzz.fields_apart = header, Program, in_order
if __name__ == '__main__': pairfuzz.main()
