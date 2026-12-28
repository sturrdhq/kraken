"""Programs with several steps in a row. Each step takes a pointer out of what the step before gave, makes a `&` out of it, or puts it in another field, a list or a variable.
At the end a `&[int]` is kept, and everything in between is gone. No form is written by hand: the types and the steps are chosen at random. The program runs once and prints
which list the `&` leads to. Then it gets a line that changes exactly this list before the `&` is read, or the list ends before it is read, and both have to be refused.
In some programs all structs have open types, such as `G2[&mut [int], int]`, and methods for their fields. Some run as a closure in a task. In every fourth batch, the types and the helper functions are in a second file.
Usage: chainfuzz.py <kraken> <out> <seed> <count> [-v] [--old <kraken>]   (--old: also counts programs without the change that only the other compiler accepts)"""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from ask import ask, run, QUIET
from storefuzz import build_and_run, write
from jobs import JOBS
OLD = os.path.abspath(sys.argv[sys.argv.index('--old') + 1]) if '--old' in sys.argv else None
PROGRAMS = 60
SHORT = 'ends before'
D = ('D',); R = ('ref', D); M = ('mut', D); O = ('other',); N = ('int',); E = ('maybe', M); F = ('maybe', O)   # O: a `&mut` to a text, that has nothing to do with the lists
AB = 'ABC'


def struct(n):
    """A struct with `n` open types, and methods that lend, take, store and swap each field."""
    G = f'G{n}[{", ".join(AB[:n])}]'; given = ', '.join(f'p{k}: {t}' for k, t in enumerate(AB[:n])); out = [f'struct {G} {{', *(f'    p{k}: {t}' for k, t in enumerate(AB[:n]))]
    out.append(f'    fn new({given}) -> {G} {{ return G{n}({", ".join(f"p{k}: p{k}" for k in range(n))}) }}')
    for k, t in enumerate(AB[:n]):
        out += [f'    fn get{k}(&self) -> &{t} {{ return &self.p{k} }}', f'    fn mut{k}(&mut self) -> &mut {t} {{ return &mut self.p{k} }}', f'    fn into{k}(self) -> {t} {{ return self.p{k} }}']
        out += [f'    fn set{k}(&mut self from v, v: {t}) {{ self.p{k} = v }}', f'    fn swap{k}(&mut self from v, v: {t}) -> {t} {{ return replace(&mut self.p{k}, v) }}']
    return '\n'.join([*out, '}']) + '\n'


SHARED = '''fn call(f: &mut fn()) { f() }
fn same[T](x: T) -> T { return x }
fn unbox[T](b: G1[T]) -> T { return b.p0 }
fn boxed[T](x: T) -> G1[T] { return G1.new(x) }
fn one_of[T](x: T, y: T) -> T from x, y { let o: T? = x; return o else y }
''' + ''.join(struct(n) for n in (1, 2, 3))


class No(Exception): pass


def r_choice(r, weighted): return r.choices([x for x, _ in weighted], [w for _, w in weighted])[0]


def flat(e):
    """Whether each bracket in `e` is closed in it."""
    n = 0
    for c in e:
        n += (c in '([') - (c in ')]')
        if n < 0: return False
    return n == 0


def bare(e):
    """`*x` instead of `(*x)`, where nothing follows."""
    return e[1:-1] if e.startswith('(*') and e.endswith(')') else e


class Program:
    def __init__(self, r, i):
        self.r, self.i, self.structs, self.fns, self.top, self.body, self.n = r, i, {}, [], [], [], 0
        # What the program tries most. deep: three to five pointers in a row, few steps, and each function hands on what it gets. turns: a function takes a struct out of a list and turns
        # the `&mut` in it into a `&`. loose: most `&` are written as `&mut`, and most steps give a struct with room for a `&mut`. nested: a struct in a struct, with the same names.
        # tree: a struct with a list of itself, and a function that moves a pointer of its caller further down.
        self.style = r.choices(['', 'deep', 'turns', 'loose', 'nested', 'tree'], [5, 3, 3, 3, 2, 2])[0]; self.deep, self.turns, self.loose, self.nested, self.tree = (self.style == x for x in ('deep', 'turns', 'loose', 'nested', 'tree')); self.branches = r.random() < 0.3; self.jumps = r.random() < 0.35; self.generic = not self.tree and r.random() < 0.25; self.task = r.random() < 0.15
        self.lists, self.changes = 9, {}   # each list has a number of its own as its items, so the output says which one is read

    def data(self): self.lists += 1; return f'[{self.lists}, {self.lists}]'

    def new(self, name): self.n += 1; return f'{name}{self.n}'

    # Types
    def text(self, t):
        if t == D: return '[int]'
        if t == O: return '&mut str'
        if t == N: return 'int'
        if t[0] in ('maybe', 'opt'): return f'({self.text(t[1])})?'
        if t[0] in ('ref', 'mut'): to = self.text(t[1]); return ('&' if t[0] == 'ref' else '&mut ') + (f'({to})' if to.endswith('?') else to)   # `&T?` would be an optional `&T`
        if t[0] == 'list': return f'[{self.text(t[1])}]'
        if t[0] == 'map': return f'[int: {self.text(t[1])}]'
        if t[0] == 'tree':
            if (key := ('tree', t[2])) not in self.structs: self.structs[key] = f'T{len(self.structs)}_{self.i}'
            return self.structs[key]
        if self.generic and t[0] == 'st': return f'G{len(t[1])}[{", ".join(self.text(f) for f in t[1])}]'
        if t not in self.structs: self.structs[t] = ''; self.structs[t] = f'{"E" if t[0] == "enum" else "S"}{len(self.structs)}_{self.i}'; [self.text(f) for f in (t[1] if t[0] == 'st' else t[1:])]
        return self.structs[t]

    def pointer(self, deep):
        k = self.r.random()
        if deep == 0 or k < 0.35: return self.r.choice([R, R, M, M, self.r.choice([O, E, F, F])])
        return (self.r.choice(['ref', 'mut']), self.holder(deep - 1))

    def tower(self, steps):
        """Data behind this many pointers, most of them `&mut`, with something around each."""
        r, t = self.r, r_choice(self.r, [(('mut', D), 5), (('ref', D), 1)])
        for k in range(steps):
            t = r_choice(r, [(('st', (t,)), 4), (('list', t), 3), (('map', t), 1), (('opt', t), 1), (('enum', t), 1), (('st', (t, r.choice([R, M, O, F]))), 2), (t, 2)])
            if k < steps - 1: t = (r_choice(r, [('mut', 6), ('ref', 1)]), t)
        return t if t[0] not in ('ref', 'mut') else ('st', (t,))

    def holder(self, deep):
        if deep > 2: return self.tower(deep)
        k = self.r.random(); p = lambda: self.pointer(deep)
        if k < 0.4: return ('list', p())
        if k < 0.5: return ('map', p())
        if k < 0.55: return ('list', D)
        return ('st', (p(),) if k < 0.7 else (p(), p()))

    # What can be reached from an expression: (expression, type, 'own' | 'mut' | 'ref')
    def places(self, e, t, mode, deep=0):
        if t == N: return
        yield e, t, mode
        if t[0] == 'ref': yield from self.places(f'(*{e})', t[1], 'ref')
        elif t[0] == 'mut': yield from self.places(f'(*{e})', t[1], 'ref' if mode == 'ref' else 'mut')
        elif t[0] in ('list', 'map'): yield from self.places(f'{e}[{"0" if t[0] == "list" else "1"}]', t[1], mode)
        elif t[0] == 'st':
            for k, f in enumerate(t[1]): yield from self.places(f'{e}.p{k}', f, mode)
        elif t[0] == 'tree':
            yield from self.places(f'{e}.p0', t[2], mode)
            if t[1] > 1: yield from self.places(f'{e}.p1[0]', ('tree', t[1] - 1, t[2]), mode)

    def lists_in(self, e, t, mode, to=lambda s: s):
        """Every list in the same order as `root` makes them, also in an optional or an enum: the place, how it is reached, and how a statement gets there."""
        if t == D: yield e, mode, to
        elif t[0] in ('ref', 'mut'): yield from self.lists_in(f'(*{e})', t[1], 'ref' if t[0] == 'ref' or mode == 'ref' else 'mut', to)
        elif t[0] in ('list', 'map'): yield from self.lists_in(f'{e}[{"0" if t[0] == "list" else "1"}]', t[1], mode, to)
        elif t[0] == 'st':
            for k, f in enumerate(t[1]): yield from self.lists_in(f'{e}.p{k}', f, mode, to)
        elif t[0] == 'tree':
            yield from self.lists_in(f'{e}.p0', t[2], mode, to)
            if t[1] > 1: yield from self.lists_in(f'{e}.p1[0]', ('tree', t[1] - 1, t[2]), mode, to)
        elif t[0] in ('opt', 'enum'):
            v = self.new('c'); into = (lambda s: to(f'if let {v} = &mut {e} {{ {s} }}')) if t[0] == 'opt' else (lambda s: to(f'when &mut {e} {{\n    Yes({v}) {{ {s} }}\n    No {{}}\n}}'))
            yield from self.lists_in(v if t[0] == 'opt' and t[1][0] in ('ref', 'mut') else f'(*{v})', t[1], mode, into)

    def want(self, y, at, spare):
        """An expression of type `y`, and whether it is made from one of the places `at`."""
        pick = []
        if y[0] in ('ref', 'mut') and self.r.random() < 0.85:
            for e, t, mode in at:
                plain = bare(e)
                if y[0] == 'ref':
                    if t == y[1]: pick += [f'&{plain}'] + [f'&mut {plain}'] * (mode != 'ref')   # a `&mut` where a `&` is expected becomes one
                    if t == y: pick.append(e)
                    if t == ('mut', y[1]): pick += [f'&*{e}'] + [e] * (mode == 'own')
                elif mode != 'ref':
                    if t == y[1]: pick.append(f'&mut {plain}')
                    if t == y: pick.append(f'&mut *{e}' if mode == 'mut' else self.r.choice([e, f'&mut *{e}']))
        if pick: return self.r.choice(pick), True
        if y == R: return spare(R), False
        if y == M: return spare(M), False
        if y == O: return spare(O), False
        if y[0] == 'maybe': return ('none', False) if self.r.random() < 0.6 else self.want(y[1], at, spare)
        if y == D: return '[5]', False
        if y == N: return '1', False
        if y[0] in ('list', 'map'): e, is_from = self.want(y[1], at, spare); return ('[' if y[0] == 'list' else '[1: ') + e + ']', is_from
        if y[0] == 'opt': return self.want(y[1], at, spare)
        if y[0] == 'tree': e, is_from = self.want(y[2], at, spare); more, _ = self.want(('tree', y[1] - 1, y[2]), at, spare) if y[1] > 1 else ('', 0); return f'{self.text(y)}(p0: {e}, p1: [{more}])', is_from
        if y[0] == 'enum': e, is_from = self.want(y[1], at, spare); return f'{self.text(y)}.Yes(v: {e})', is_from
        if y[0] == 'st':
            all_ = [self.want(f, at, spare) for f in y[1]]; name = self.text(y)
            return f'{name}({", ".join(f"p{k}: {e}" for k, (e, _) in enumerate(all_))})', any(f for _, f in all_)
        if spare != self.outer: raise No()
        v = self.new('h'); e, _ = self.want(y[1], [], spare); self.top.append(f'let {"mut " if y[0] == "mut" else ""}{v}: {self.text(y[1])} = {e}'); return ('&' if y[0] == 'ref' else '&mut ') + v, False

    def outer(self, y):
        if y == O: v = self.new('w'); self.top.append(f'let mut {v} = str("w")'); return f'&mut {v}'
        v = self.new('o'); self.top.append(f'let mut {v} = {self.data()}'); self.changes[self.lists] = f'{v} = [7, 8, 9, 10]'; return ('&mut ' if y == M else '&') + v

    def made(self, y, at, spare):
        """The same, but it has to be made from one of the places."""
        for _ in range(12):
            try: e, is_from = self.want(y, at, spare)
            except No: continue
            if not is_from: continue
            if self.branches and self.r.random() < 0.35: e = self.branch(y, e, at, spare)
            return self.by_a_method(y, e, at, spare) if self.generic and '\n' not in e else e
        raise No()

    def by_a_method(self, y, e, at, spare):
        """The same value, but a method gives the field, or it goes through a generic function or a struct with an open type."""
        r = self.r; m = re.match(r'&(mut )?([\w.\[\]()*]+)\.p(\d)$', e)
        if m and flat(m[2]) and r.random() < 0.5: e = f'{m[2]}.{"mut" if m[1] else "get"}{m[3]}()'
        if r.random() < 0.7: return e
        box = f'G1[{self.text(y)}].new({e})'; how = r.randrange(6)
        if how == 0: return f'same({e})'
        if how == 1: return f'unbox(boxed({e}))'
        if how == 2: return f'G1.new({e}).into0()'
        if how == 3: return f'{box}.into0()'
        if how == 4 and y[0] == 'ref': return f'(*{box}.get0())'
        return f'one_of({e}, {self.want(y, at, spare)[0]})'

    def branch(self, y, e, at, spare):
        """The same value out of an `if`, a `when` or a `? :`, often with a variable of the block on the way. The other branch never runs, and can have a `&mut` where this one has a `&`."""
        r = self.r; q = self.new('b'); other, _ = self.want(y, at, spare); out = [q]
        if y[0] == 'ref': out += [f'&*{q}'] + [f'&mut *{q}'] * 2 * e.startswith('&mut ')
        if y[0] == 'mut': out += [f'&mut *{q}'] * 2
        here = f'let {q} = {e}; {r.choice(out)}' if r.random() < 0.7 else e; how = r.choice(['if', 'if', 'else', 'when', '?'])
        if how == '?' and here == e: return f'(1 < 2 ? {e} : {other})'
        if how == 'when': return f'when 1 < 2 {{ true {{ {here} }}\n        false {{ {other} }} }}'
        return f'if 2 < 1 {{ {other} }} else {{ {here} }}' if how == 'else' else f'if 1 < 2 {{ {here} }} else {{ {other} }}'

    def around(self, lines, jumps, other=()):
        """The statements in a loop that is left out of a branch, after one round. `jumps`: what can stand at their end, or '' if they end with a `return`. Sometimes a second branch jumps
        too. It never runs, and it can do `other` before."""
        r = self.r; n = self.new('n'); jump = r.choice(jumps); loop = r.choice(['for', 'for', 'for', 'over', 'while', 'while', 'true']); before = [f'let mut {n} = 0 - 1'] if loop in ('while', 'true') else []
        if loop == 'true' and jump == 'continue': jump = 'break'
        run = [*lines, jump] if jump else [*lines]; second = lambda: [f'if {n} == 7 {{', *other, r.choice(['break', 'break', 'continue']), '}'] if r.random() < 0.3 else []
        if r.random() < 0.3: run = ['if 1 < 2 {', *run, '}']
        how = r.choice(['if', 'if', 'if', 'else', 'when', 'itself', 'let else'] if run[-1] != '}' else ['if', 'if', 'else', 'when', 'itself'])
        if how in ('itself', 'let else') and jump == 'continue': how = 'if'   # else they run twice
        if how == 'if': run = [*second(), f'if {n} == 0 {{', *run, '}', *second()]
        if how == 'else': run = [*second(), f'if {n} == 1 {{', '} else {', *run, '}', *second()]
        if how == 'when': run = [*second(), f'when {n} {{', '0 {', *run, '}', '_ { }', '}', *second()]
        if how == 'let else': before.append(f'let o{n}: int? = none'); run = [*second(), f'let g{n} = o{n} else {{', *run, '}', f'if g{n} == 7 {{', 'break', '}']
        head = {'for': [f'for {n} in 0..2 {{'], 'over': [f'for {n} in [0, 1] {{'], 'while': [f'while {n} < 1 {{', f'{n} += 1'], 'true': ['while true {', f'{n} += 1']}[loop]; all_ = [*before, *head, *run, '}']
        return [f'for m{n} in 0..2 {{', *all_, 'break', '}'] if r.random() < 0.12 else all_

    def one_line(self, lines):
        """The statements as the body of a function, in one line if that is possible."""
        if any('\n' in l or l.startswith('when') for l in lines): return '\n'.join(lines)
        out = ''
        for l in lines: out += ('' if not out else ' ' if out.endswith('{') or l.startswith('}') else '; ') + l
        return out

    def taken(self, cur, own=0.3, whole=False):
        """What a function gets out of `cur`: all of it, or a pointer to a part of it."""
        if self.loose and self.r.random() < 0.5:   # a pointer to something that has a `&mut` is handed on as it is
            there = [(e, t) for e, t, m in self.places(*cur) if t[0] == 'ref' and t != R]
            if there: e, t = self.r.choice(there); return t, e
        for _ in range(20):
            if self.r.random() < own and cur[2] == 'own': return cur[1], cur[0]
            at = list(self.places(*cur)); e, t, mode = at[0] if whole and self.r.random() < 0.5 else self.r.choice(at)
            if t[0] in ('ref', 'mut') and self.r.random() < 0.6: a = t if mode != 'ref' or t[0] == 'ref' else ('ref', t[1])
            else: a = (self.r.choice(['ref', 'mut']) if mode != 'ref' else 'ref', t)
            if a[1] == D and a[0] == 'ref' and self.r.random() < 0.7: continue
            if self.loose and t[0] not in ('ref', 'mut') and mode != 'ref' and self.r.random() < 0.7: return ('ref', t), f'&mut {bare(e)}'
            try: return a, self.made(a, [(e, t, mode)], self.outer)
            except No: pass
        raise No()

    def near(self, cur):
        """A pointer to something that `cur` leads to, alone or together with another one."""
        ts = [t for _, t, _ in self.places(*cur) if t[0] in ('list', 'map', 'st', 'opt', 'enum', 'tree', 'D', 'mut')] or [D]; far = [t for t in ts if 'mut' in str(t)]; t = self.r.choice(far if far and self.r.random() < 0.6 else ts); p = (self.r.choice(['ref', 'ref', 'mut']), t)
        other = self.r.choice([F, E, self.pointer(0)]); return self.r.choice([p, p, p, ('st', (p, other)), ('st', (other, p)), ('list', p)])

    def near_data(self):
        """Data behind a `&mut` with a `&` next to it, and maybe something around both."""
        r = self.r; t = ('st', tuple(r.sample([M, R], 2)) + (r.choice([M, R, O, F]),) * (r.random() < 0.3)); return r.choice([t, t, ('list', t), ('map', t), ('list', ('mut', t)), ('st', (('mut', t),)), ('st', (('mut', t), R))])

    def far_data(self):
        """A struct with data behind two `&mut`, that lie in something."""
        r = self.r; t = ('mut', r.choice([M, M, ('st', (M,)), ('list', M)])); t = r.choice([('list', t), ('list', t), ('map', t), ('st', (t,)), t]); return ('st', (t,) if r.random() < 0.5 else tuple(r.sample([t, r.choice([M, R, O, F])], 2)))

    def in_a_struct(self):
        """A struct in a struct, and only the inner one leads to the data. All fields are called p0, p1 .., so both have the same names."""
        r = self.r; other = lambda: r.choice([N, N, R, M, O, F]); t = r.choice([M, M, ('mut', ('st', (D,))), ('mut', ('st', (D, N))), ('list', M)])
        for _ in range(r.choice([1, 1, 2])): t = ('st', tuple(r.sample([t, other()], 2)))
        t = ('st', tuple(r.sample([t, other()], 2))); return r.choice([t, t, t, ('list', t), ('st', (('mut', t),))])

    def with_tree(self): r = self.r; t = ('tree', r.choice([2, 2, 3]), r.choice([D, D, D, M])); return r.choice([t, t, t, ('st', (t, r.choice([N, R]))), ('list', t)])

    def down(self, cur):
        """A function gets a `&mut` to a pointer at a tree, and moves this pointer further down. The pointer is a variable, or it lies in a struct."""
        r = self.r; k = self.new(''); trees = [(e, t) for e, t, _ in self.places(*cur) if t[0] == 'tree' and t[1] > 1]
        if not trees: raise No()
        e, t = r.choice(trees); less = r.randint(1, t[1] - 1); to = ('ref', ('tree', t[1] - less, t[2])); T, way = self.text(t), '.p1[0]' * less; f = f's{k}_{self.i}'; new = lambda x: f'&{x}{way}' if r.random() < 0.5 else f'&(*{x}){way}'
        go = lambda *ls: self.one_line(self.around(ls, ['break', 'break', 'return', 'continue'])) if self.jumps else '; '.join(ls)
        if r.random() < 0.5:
            self.fns.append(f'fn {f}(x: &mut &{T}) {{ ' + r.choice([lambda: go(f'*x = {new("(*x)")}'), lambda: go('let y = *x', f'*x = {new("y")}')])() + ' }'); self.body += [f'let mut c{k} = &{bare(e)}', f'{f}(&mut c{k})']; return f'c{k}', to, 'own'
        P = ('st', (('ref', t), ('ref', t))); at = r.choice(['p0', 'p1']); self.fns.append(f'fn {f}(t: &mut {self.text(P)}) {{ ' + go(f't.{at} = {new("t.p0")}') + ' }')
        self.body += [f'let mut c{k} = {self.text(P)}(p0: &{bare(e)}, p1: &{bare(e)})', f'{f}(&mut c{k})']; return f'c{k}.{at}', to, 'own'

    def turn(self, cur, kept=None):
        """A function takes a struct out of a list or an optional, or gets it, takes the `&mut` out of it, makes a `&` out of that, stores it in the field next to it, and puts the struct back.
        Or it puts it into a list next to the struct, which is `kept` or a new one."""
        r = self.r; k = self.new(''); beside = [(e, t) for e, t, m in self.places(*cur) if t[0] == 'st' and M in t[1] and R in t[1] and m != 'ref']; e, t = r.choice(beside) if beside and r.random() < 0.8 else ('', 0)
        a, given = (('mut', t), f'&mut {e}') if t else self.taken(cur, whole=r.random() < 0.5); y = R if r.random() < 0.8 else self.near(('x', a, 'own'))
        if a[0] != 'mut': raise No()
        def none(t): raise No()
        S = ('st', (('maybe', a), y)); first, _ = self.want(y, [], self.outer)
        if kept or r.random() < 0.3:
            if kept or r.random() < 0.5: y = R
            many = r.random() < 0.4; S = ('st', (('list' if many else 'maybe', a), y)); P = ('st', (('mut', ('list', y)), ('mut', S) if r.random() < 0.8 else S)); f = f's{k}_{self.i}'; own = P[1][1] == S; e = self.made(y, list(self.places('w', a, 'own')), none)
            if r.random() < 0.4: g = self.new('in'); self.fns.append(f'fn {g}_{self.i}(w: {self.text(a)}) -> {self.text(y)} {{ return {e} }}'); e = f'{g}_{self.i}(w)'
            if own: by, lines = '', ['let mut s = t.p1', 'let to = t.p0']
            else: by, lines = r.choice(['', '', '&mut ']), []
            at, to = ('s', 'to') if own else ('t.p1', 't.p0'); lines += [f'let w = {f"{at}.p0.pop()" if many else f"{at}.p0.take()" if r.random() < 0.5 else f"replace(&mut {at}.p0, none)"} else {{ return }}', f'{to}.push({e})']
            self.fns.append(f'fn {f}(t: {by}{self.text(P)}) {{\n    ' + '\n    '.join(lines) + '\n}'); given = f'[{given}]' if many else given
            new = f'{self.text(S)}(p0: {given}, p1: {first})'; do = [] if own else [f'let mut l{k} = {new}']; to = kept or f'&mut t{k}'; lit = f'{self.text(P)}(p0: {to}, p1: {new if own else f"&mut l{k}"})'
            do += [f'{f}({lit})'] if not by else [f'let mut u{k} = {lit}', f'{f}(&mut u{k})']
            if kept: return do
            self.body += [f'let mut t{k}: [{self.text(y)}] = []', *do]; return f't{k}[0]', y, 'own'
        place = r.choice(['list', 'list', 'list', 'opt', 'own']); f = f's{k}_{self.i}'; t = S if place == 'own' else (place, S)
        out, back, old = {'list': ('let mut old = k.pop() else { return }', 'k.push(old)', 'old'), 'opt': ('let mut old = replace(&mut *k, none) else { return }', '*k = old', 'old'), 'own': ('', '', 'k')}[place]
        take = f'replace(&mut {old}.p0, none) else {{ return }}'; e = self.made(y, list(self.places('w', a, 'own')), none); lines = [out]
        if r.random() < 0.7:   # another function makes the `&`
            g = self.new('in'); self.fns.append(f'fn {g}_{self.i}(w: {self.text(a)}) -> {self.text(y)} {{ return {e} }}'); e = f'{g}_{self.i}(w)'
            if r.random() < 0.6: e, take = f'{g}_{self.i}({take})', ''
        if take: lines.append(f'let w = {take}')
        lines += [f'{old}.p1 = {e}' if place == 'own' or r.random() < 0.7 else f'old = {self.text(S)}(p0: none, p1: {e})', back]
        self.fns.append(f'fn {f}(k: &mut {"(" * (place == "opt")}{self.text(t)}{")" * (place == "opt")}) {{\n    ' + '\n    '.join(l for l in lines if l) + '\n}')
        new = f'{self.text(S)}(p0: {given}, p1: {first})'; self.body += [f'let mut l{k}: {self.text(t)} = {f"[{new}]" if place == "list" else new}', f'{f}(&mut l{k})']; return f'l{k}', t, 'own'

    def step(self, cur, last, kept=None):
        """With `kept`, the `&` goes straight into that list, and the statements that do it are given back."""
        r = self.r; y = R if last or r.random() < 0.25 else r.choice([self.pointer(1), self.holder(1), self.near(cur), self.near(cur), self.near(cur), ('st', (R, r.choice([F, F, E, self.pointer(1)])))]); k = self.new('')
        if self.loose and not last and r.random() < 0.6: y = ('st', tuple(r.sample([self.near(cur), F], 2)))
        if self.nested and not last and r.random() < 0.6: y = r.choice([('ref', t) for _, t, _ in self.places(*cur) if t[0] in ('st', 'list')] or [y])
        how = 'jump' if self.jumps and not kept and r.random() < 0.4 else r.choice(['inline', 'gives', 'gives', 'function value', 'closure gives', 'closure', 'field', 'field', 'field', 'far', 'far', 'far by value', 'two', 'closure stores', 'method', 'inline store'] if not kept else ['two', 'far', 'far by value', 'far by value']) if not (self.loose or self.nested) or r.random() < 0.4 else 'far by value' if self.nested and not last else 'far'
        spares = []
        def spare(t):
            v = f'm{len(spares)}'; spares.append((v, t)); return v if t == R else v
        wrap = [lambda body, back: body]
        def inside(name, t, mode='own'):
            """The places a function gets to. It can open an optional or an enum on the way, and then its body lies in there."""
            at = list(self.places(name, t, mode)); closed = [x for x in at if x[1][0] in ('opt', 'enum')]
            if not closed: return at
            e, u, m = r.choice(closed); v = self.new('q'); how = 'ref' if m == 'ref' or r.random() < 0.3 else 'mut'; what = ('&' if how == 'ref' else '&mut ') + e
            wrap[0] = (lambda body, back: f'if let {v} = {what} {{ {body} }}{back}') if u[0] == 'opt' else (lambda body, back: f'when {what} {{\n    Yes({v}) {{ {body} }}\n    No {{}}\n}}{back}')
            return list(self.places(v, u[1] if u[0] == 'opt' and u[1][0] == 'ref' else (how, u[1][1]) if u[0] == 'opt' and u[1][0] == 'mut' else (how, u[1]), 'own'))   # `if let` on a `&mut T` in an optional gives a `&T` or `&mut T`
        def through(at):
            """What a function makes, sometimes with the help of another one."""
            if r.random() < (0.3 if self.deep else 0.55): return self.made(y, at, spare)
            def none(t): raise No()
            for _ in range(8):
                e, t, m = at[0] if r.random() < (0.7 if self.deep else 0.4) else r.choice(at)
                if m == 'own' and t[0] == 'st' and r.random() < 0.6: a, given = t, e
                elif t[0] in ('ref', 'mut') and (m != 'ref' or t[0] == 'ref'): a = t; given = e if m == 'own' or t[0] == 'ref' else f'&mut *{e}'
                else: a = ('ref' if m == 'ref' or r.random() < 0.4 else 'mut', t); given = ('&' if a[0] == 'ref' else '&mut ') + e
                try: inner = self.made(y, list(self.places('x', a, 'own')), none)
                except No: continue
                f = self.new('in'); self.fns.append(f'fn {f}_{self.i}(x: {self.text(a)}) -> {self.text(y)} {{ return {inner} }}'); return f'{f}_{self.i}({given})'
            raise No()
        def params(): return ''.join(f', {v}: {self.text(t)}' for v, t in spares)
        def kept_from(): return ' from ' + ', '.join(v for v, _ in spares) if spares else ''
        def args(): return ''.join(f', {self.outer(t)}' for _, t in spares)
        if how == 'inline': e = self.made(y, list(self.places(*cur)), self.outer); self.body.append(f'let mut v{k} = {e}'); return (f'v{k}', y, 'own')
        if how == 'jump':   # a variable, a list or a field gets it in a loop, through variables of the loop's own
            a, given = self.taken(cur); q = f'j{k}'; first, _ = self.want(y, [], self.outer); into = r.choice(['variable', 'variable', 'list', 'field']); Y = self.text(y); t = f't{k}'
            e = self.made(y, list(self.places(q, a, 'own')), self.outer); lines = [f'let mut {q}: {self.text(a)} = {given}'] + ([f'let mut i{k}{"" if y[0] in ("ref", "mut") else ": " + Y} = {e}'] if r.random() < 0.6 else []); e = f'i{k}' if len(lines) == 2 else e; P = ('st', (y, N))
            start, at, put = {'variable': (f'let mut {t}: {Y} = {first}', t, lambda x: f'{t} = {x}'), 'list': (f'let mut {t}: [{Y}] = []', f'{t}[0]', lambda x: f'{t}.push({x})'), 'field': (f'let mut {t} = {self.text(P)}(p0: {first}, p1: 1)', f'{t}.p0', lambda x: f'{t}.p0 = {x}')}[into]
            (self.top if r.random() < 0.3 else self.body).append(start); self.body.append('\n'.join(self.around([*lines, put(e)], ['break', 'break', 'break', 'continue'], [put(self.want(y, [], self.outer)[0])] if r.random() < 0.6 else []))); return at, y, 'own'
        a, given = self.taken(cur, whole=kept)
        if r.random() < (0.6 if self.deep else 0.3):   # the pointer travels in something of its own
            around = r.choice(['st', 'st', 'st', 'list', 'map', 'opt', 'enum']); inner, a = a, ('st', (a,)) if around == 'st' else (around, a)
            given = {'st': f'{self.text(a)}(p0: {given})', 'list': f'[{given}]', 'map': f'[1: {given}]', 'opt': given, 'enum': f'{self.text(a)}.Yes(v: {given})'}[around]
        A, Y = self.text(a), self.text(y); f = f's{k}_{self.i}'; loops = self.jumps and how != 'closure' and r.random() < 0.5
        def stored(e): body = wrap[0](e, ''); return self.one_line(self.around([body], ['break', 'break', 'return', 'continue'])) if loops else body
        if how in ('gives', 'function value', 'closure gives', 'closure'):
            e = through(inside('x', a)); back = f'\n    return {self.want(y, [], spare)[0]}' if loops or '%' in wrap[0]('%', '')[1:] else ''; body = self.one_line(self.around([wrap[0](f'return {e}', '')], [''])) + back if loops else wrap[0](f'return {e}', back)
            if how == 'closure gives': self.fns.append(f'fn {f}(g: &mut fn() -> {A}{params()}) -> {Y} {{ let {"mut " * (a[0] not in ("ref", "mut"))}x = g(); {body} }}'); use = f'{f}(|| {given}{args()})'
            elif how == 'closure' and not spares and not back: self.body.append(f'let f{k} = |x: {A}| {e}'); use = f'f{k}({given})'
            else:
                self.fns.append(f'fn {f}(x: {A}{params()}) -> {Y} {{ {body} }}'); use = f'{f}({given}{args()})'
                if how == 'function value': self.body.append(f'let f{k} = {f}'); use = f'f{k}({given}{args()})'
            self.body.append(f'let mut v{k} = {use}'); return (f'v{k}', y, 'own')
        # It is stored: in the field next to it, or behind a `&mut` that lies next to it.
        first, _ = ('', 0) if kept else self.want(y, [], self.outer); target = f't{k}'; to = kept or f'&mut {target}'
        where = self.top if r.random() < 0.3 else self.body
        if how == 'inline store': where.append(f'let mut {target}: {Y} = {first}'); self.body.append(f'{target} = {self.made(y, list(self.places(*cur)), self.outer)}'); return (target, y, 'own')
        if how in ('field', 'method'):
            p = ('st', (y, a)); P = self.text(p); mode = 'mut'
            e = through(inside('t.p1', a, 'mut')); self.fns.append(f'fn {f}(t: &mut {P}{kept_from()}{params()}) {{ {stored(f"t.p0 = {e}")} }}')
            self.body += [f'let mut {target} = {P}(p0: {first}, p1: {given})', f'{f}(&mut {target}{args()})']; return (target, p, 'own') if r.random() < 0.6 else (f'{target}.p0', y, 'own')
        is_list = kept or r.random() < 0.5; into = ('mut', ('list', y) if is_list else y); I = self.text(into)
        if not kept: where.append(f'let mut {target}: {self.text(into[1])} = {f"[{first}]" if is_list and r.random() < 0.3 else "[]" if is_list else first}')
        at = (f'{target}[{target}.len() - 1]' if is_list else target, y, 'own'); put = (lambda w, e: f'{w}.push({e})') if is_list else (lambda w, e: f'*{w} = {e}')
        if how == 'closure stores': e = self.made(y, list(self.places(*cur)), self.outer); self.body.append('call(|| ' + (put(target, e) if is_list else f'{target} = {e}') + ')'); return at
        if how == 'two': e = through(inside('x', a)); self.fns.append(f'fn {f}(a: {I} from {", ".join(["x"] + [v for v, _ in spares])}, x: {A}{params()}) {{ {stored(put("a", e))} }}'); do = [f'{f}({to}, {given}{args()})']; self.body += [] if kept else do; return do if kept else at
        p = ('st', (into, a)); P = self.text(p); by_value = how == 'far by value'
        e = through(inside('t.p1', a, 'own' if by_value else 'mut')); self.fns.append(f'fn {f}(t: {"" if by_value else "&mut "}{P}{"" if by_value else kept_from()}{params()}) {{ {stored(put("t.p0", e))} }}')
        lit = f'{P}(p0: {to}, p1: {given})'
        do = [f'{f}({lit}{args()})'] if by_value else [f'let mut u{k} = {lit}', f'{f}(&mut u{k}{args()})']; self.body += [] if kept else do; return do if kept else at

    def root(self, t):
        if t == D: return self.data()
        if t == O: return self.outer(O)
        if t == N: return '4'
        if t[0] == 'maybe': return 'none'
        if t[0] in ('list', 'map'): return ('[' if t[0] == 'list' else '[1: ') + self.root(t[1]) + ']'
        if t[0] == 'opt': return self.root(t[1])
        if t[0] == 'tree': e = self.root(t[2]); return f'{self.text(t)}(p0: {e}, p1: [{self.root(("tree", t[1] - 1, t[2])) if t[1] > 1 else ""}])'
        if t[0] == 'enum': return f'{self.text(t)}.Yes(v: {self.root(t[1])})'
        if t[0] == 'st': return f'{self.text(t)}({", ".join(f"p{k}: {self.root(f)}" for k, f in enumerate(t[1]))})'
        v = self.new('d'); e = self.root(t[1]); self.top.append(f'let {"mut " if t[0] == "mut" else ""}{v}{": " + self.text(t[1]) if t[1][0] == "opt" else ""} = {e}'); return ('&' if t[0] == 'ref' else '&mut ') + v

    def make(self):
        """The program without a change, and what gives the one that changes a list."""
        r = self.r; kind = r.choice(['', '', '', 'parameter', 'value', 'stores', 'gives', 'closure'] if not self.loose else ['parameter', 'parameter', 'stores', 'gives', '', 'value'])   # where the steps are: next to the data, or in a function that gets it
        root = '(*root)' if kind in ('parameter', 'stores', 'gives') else 'root'
        while True:
            t = self.near_data() if self.turns and r.random() < 0.8 else self.far_data() if self.loose and r.random() < 0.7 else self.in_a_struct() if self.nested else self.with_tree() if self.tree else self.holder(r.choice([3, 3, 4, 5] if self.deep else [2, 2, 3] if self.loose else [0, 1, 1, 2, 2, 3])); lists = list(self.lists_in('root', t, 'own'))
            if any(mode != 'ref' for _, mode, _ in lists): break
        self.top.append(f'let mut root{": " + self.text(t) if t[0] == "opt" else ""} = {self.root(t)}'); assert self.lists == 9 + len(lists)
        made = len(self.top); T = self.text(t); there = 'root' if kind in ('stores', 'gives') else root
        for k, (e, mode, to) in enumerate(self.lists_in(there, t, 'own')):
            if mode != 'ref': self.changes[10 + k] = to(f'{bare(e)} = [7, 8, 9, 10]')
        short = kind in ('', 'closure', 'stores', 'gives') and r.random() < (0.6 if self.deep else 0.35)   # nothing is changed, but everything the `&` leads to ends before it is read
        a, e = self.taken((root, t, 'mut'), 0); self.body.append(f'let mut v0 = {e}'); cur = ('v0', a, 'own')
        if r.random() < (0.7 if self.loose else 0.3): self.body.pop(); cur = (root, t, 'mut')   # the first step gets it directly
        last = None
        if self.turns and kind != 'gives' and r.random() < 0.25: last = self.turn(cur, '&mut *kept' if kind == 'stores' else '&mut kept')
        elif self.turns: cur = self.turn(cur)
        if self.tree: cur = self.down(cur)
        for _ in range(0 if last else r.choice([0, 0, 0, 1] if self.deep or self.turns or self.tree else [1, 1, 2] if self.loose or self.nested else [0, 1, 1, 2, 2, 3])): cur = self.step(cur, False)
        if not last and kind != 'gives' and r.random() < (0.7 if self.deep or self.turns or self.loose else 0.4): last = self.step(cur, True, '&mut *kept' if kind == 'stores' else '&mut kept')
        if not last and (cur[1] != R or r.random() < 0.5): cur = self.step(cur, True)
        if not last and cur[1] != R: raise No()
        self.other = '&other' if short else self.outer(R); push = lambda x: f'kept.push({x})'; keep_ = ''
        if r.random() < 0.6 or short and kind == 'gives':   # a function puts it there
            pair = self.text(('st', (('mut', ('list', R)), R))); mut, given = r.choice([('&mut ', 'let mut last = {}; keep(&mut last)'), ('&mut ', 'let mut last = [{}]; keep(&mut last[0])'), ('', 'keep({})')])
            self.fns.append(f'fn keep_{self.i}(t: {mut}{pair}) {{ t.p0.push(t.p1) }}'); to = '&mut *kept' if kind == 'stores' else '&mut kept'; push = keep_ = lambda x: given.replace('keep', f'keep_{self.i}').format(f'{pair}(p0: {to}, p1: {x})')
        values = {l.split(' = ')[1] for l in self.body if re.match(r'let f\d+ = \w+$', l)}; self.fns = [f if f.split('(')[0][3:] in values else generic(r, f) for f in self.fns]; TYPES = [f'struct {n} {{ p0: {self.text(s[1])}, p1: [{n}] }}' if s[0] == 'tree' else f'enum {n} {{ No, Yes(v: {self.text(s[1])}) }}' if s[0] == 'enum' else f'struct {n} {{ {", ".join(f"p{k}: {self.text(f)}" for k, f in enumerate(s[1]))} }}' for s, n in list(self.structs.items())]
        if kind in ('stores', 'gives'): self.other = 'other'
        if kind == 'gives': push = lambda x: f'return {x}'
        cut, loop = None, None
        if self.jumps and r.random() < 0.6:
            cut = r.choice([0, 0, 0, r.randint(0, len(self.body))]); seed = r.random(); n = self.n
            def loop(lines):   # the same loop each time the program is written
                self.r, self.n = random.Random(seed), n; out = self.around(lines, [''] if kind == 'gives' else ['break', 'break', 'break', 'continue'] + ['return'] * 2 * (kind in ('stores', 'closure'))); self.r, self.n = r, max(n, self.n); return out + ['return other'] * (kind == 'gives')
        if self.generic and r.random() < 0.5: self.fns = [re.sub(r'\b(t|old|k)\.p(\d) = ([^;\n{}]+?)( \}|;|\n|$)', lambda m: f'{m[1]}.set{m[2]}({m[3]}){m[4]}' if flat(m[3]) else m[0], f) for f in self.fns]
        head = f'fn go_{self.i}() {{'; kept, end = 'let mut kept: [&[int]] = []', 'print(kept[0])'
        def whole(change, keep=True):
            steps = [*self.body, *(last if last and keep else [push(cur[0] if keep else self.other)])]
            if loop: steps = [*steps[:cut], *loop(steps[cut:])]
            steps = ['if true {', *('    ' + b for b in steps), '}']; first, then = self.top[:made], self.top[made:]
            # The change is after the call. The caller only goes by the `from`, so there it doesn't name the data, and the function itself has to be refused.
            if kind in ('stores', 'gives') or loop and not cut and change != [SHORT]: steps = steps[1:-1]
            named = 'other' if change else 'root, other'
            if change == [SHORT]:
                block = {'closure': ('call(|| {', '})')}.get(kind, ('if true {', '}')); got = f'in_{self.i}(&mut root, &other)'; made_in = [*first, *then, *steps[1:-1]]
                if kind == 'stores': made_in = [*first, f'in_{self.i}(&mut kept, &mut root, &other)']
                if kind == 'gives': made_in = [*first, keep_(got)]
                fns = [[head, 'let other = [9, 9]', kept, block[0], *made_in, block[1], end]]
                if kind == 'stores': fns.insert(0, [f'fn in_{self.i}(kept: &mut [&[int]] from {named}, root: &mut {T}, other: &[int]) {{', *then, *steps])
                if kind == 'gives': fns.insert(0, [f'fn in_{self.i}(root: &mut {T}, other: &[int]) -> &[int] from {named} {{', *then, *steps])
            elif kind == '': fns = [[head, *['let other = [9, 9]'] * short, *first, *then, kept, *steps, *change, end]]
            elif kind == 'closure': fns = [[head, *['let other = [9, 9]'] * short, *first, *then, kept, 'call(|| {', *(steps if loop and not cut else steps[1:-1]), '})', *change, end]]
            elif kind in ('parameter', 'value'):
                if kind == 'parameter': top, given = [f'fn in_{self.i}(root: &mut {T}) {{'], '&mut root'
                else: top, given = [f'fn in_{self.i}(given: {T}) {{', 'let mut root = given'], 'root'
                fns = [[*top, *then, kept, *steps, *change, end], [head, *first, f'in_{self.i}({given})']]
            elif kind == 'stores': fns = [[f'fn in_{self.i}(kept: &mut [&[int]] from {named}, root: &mut {T}, other: &[int]) {{', *then, *steps], [head, *first, 'let other = [9, 9]', kept, f'in_{self.i}(&mut kept, &mut root, &other)', *change, end]]
            else: fns = [[f'fn in_{self.i}(root: &mut {T}, other: &[int]) -> &[int] from {named} {{', *then, *steps], [head, *first, 'let other = [9, 9]', f'let kept = [in_{self.i}(&mut root, &other)]', *change, end]]
            if self.task: fns = [[head, 'let task = sync.spawn(|| {', *f[1:], '})', 'task.wait()'] if f[0] == head else f for f in fns]
            return '\n'.join([*TYPES, *self.fns, *('\n'.join([f[0], *('    ' + l for l in f[1:]), '}']) for f in fns)]) + '\n'
        return whole, {k: SHORT for k in range(10, self.lists + 1)} if short else self.changes


def generic(r, f):
    """The function for any type instead of `[int]`, if it can be written like that."""
    m = re.match(r'(fn \w+)(\(.*?)( \{ .*)$', f)
    if not m or r.random() < 0.7 or '[int]' not in m[2] or re.search(r'\b[SET]\d', m[2]) or re.search(r'\[5\]|\b[SET]\d', m[3]): return f
    return f'{m[1]}[T]{m[2].replace("[int]", "T")}{m[3]}'


def program(r, i):
    while True:
        try: return Program(r, i).make()
        except No: pass


def in_two_files(name): return int(name.split('_')[0]) % 4 == 3


def parts(text): return [x.rstrip('\n') for x in re.split(r'^(?=(?:struct|enum|fn) )', text, flags=re.M) if x.strip()]


def public(x):
    first, *more = x.split('\n')
    if first.startswith('struct'): first = re.sub(r'\bp(\d): ', r'pub p\1: ', first); more = [re.sub(r'^    (?=p\d|fn\b)', '    pub ', l) for l in more]
    return '\n'.join(['pub ' + first, *more])


def all_of(D_, name, programs):
    """One program with all of them, in one file or in two. Gives the name of its main file, and the lines where each of them starts, in the second file and in the main one."""
    task = ['import "std/sync"'] * any('sync.spawn' in t for t in programs.values()); shared = parts(SHARED); lib, main, starts, two = [], [], {}, in_two_files(name); lines = lambda xs: sum(x.count('\n') + 1 for x in xs)
    if two: lib = [public(x) for x in shared]; names = [re.match(r'\w+ (\w+)', x)[1] for x in shared]
    else: main = [*task, *shared]
    for i, text in programs.items():
        mine = parts(text); there = [x for x in mine if not re.match(rf'fn go_{i}\b', x) and (i % 2 or not re.match(rf'fn in_{i}\b', x))] if two else []; starts[i] = (lines(lib) + 1, lines(main) + 1 + two * (1 + len(task)))
        if two: lib += [public(x) for x in there]; names += [re.match(r'\w+ (\w+)', x)[1] for x in there]
        main += [x for x in mine if x not in there]
    main += ['fn main() {', *(f'    print("@{i}")\n    go_{i}()' for i in programs), '    print("@end")', '}']
    if not two: return write(f'{D_}/{name}.kr', '\n'.join(main) + '\n'), starts
    os.makedirs(f'{D_}/{name}', exist_ok=True); write(f'{D_}/{name}/lib.kr', '\n'.join(lib) + '\n')
    return write(f'{D_}/{name}/main.kr', '\n'.join([*task, f'import {{ {", ".join(names)} }} from "lib"', *main]) + '\n'), starts


def errors(K, f, starts):
    """The errors by program, as in storefuzz.py, but also for those in the second file."""
    q, wrong = ask(K, 'check', f); found = collections.defaultdict(list)
    for e in re.split(r'^(?=error: )', q.stderr if q else '', flags=re.M)[1:]:
        at = re.findall(rf'^ *(?:-->|:::) (?:.*/)?(lib\.kr|{re.escape(os.path.basename(f))}):(\d+):', e, re.M); own = None
        for file, line in at: own = own if own is not None else next((i for i, s in reversed(starts.items()) if s[file != 'lib.kr'] <= int(line)), None)
        found[own].append(e.split('\n')[0][7:])
    return found, wrong, bool(q) and q.returncode == 0


def accepted(K, D_, name, all_):
    """The programs that are accepted, the first error of each one that is refused, and where the compiler stops with a crash. That isn't a refusal: it can hide that the program is accepted."""
    left, why = dict(all_), {}
    while left:
        f, starts = all_of(D_, name, left); found, wrong, ok = errors(K, f, starts)
        if ok: break
        if wrong or not any(i in left for i in found):
            if len(left) == 1: return {}, why, {next(iter(left)): f'THE COMPILER STOPS at {f}: {wrong or dict(found)}'[:400].replace('\n', ' ')}
            # It stops at one of them. The others are checked without it.
            ids = list(left); a, b = (accepted(K, D_, f'{name}_{k}', {i: left[i] for i in half}) for k, half in enumerate((ids[:len(ids) // 2], ids[len(ids) // 2:])))
            # If it stops at neither half, it only stops at several programs together. All of them are checked then, but the crash has to show.
            return {**a[0], **b[0]}, {**why, **a[1], **b[1]}, {**a[2], **b[2]} or {name: f'THE COMPILER STOPS at {f}, but not at one half of it: {wrong or dict(found)}'[:400].replace('\n', ' ')}
        for i in found:
            if i in left: left.pop(i); why[i] = found[i][0]
    return left, why, {}


def output(K, f):
    """What a file of safe programs prints. Built as fast as possible."""
    q, wrong = ask(K, 'emit-c', f); b = f[:-3]
    if wrong or q.returncode: return '', wrong or f'EMIT FAIL {q.stderr[:300]}'
    x = subprocess.run(['clang', '-std=c11', '-fwrapv', '-fexceptions', *QUIET, '-O0', write(b + '.c', q.stdout), '-o', b, '-lm', '-lpthread'], capture_output=True, text=True, errors='replace')
    if x.returncode: return '', f'C ERROR {" ".join(re.findall(r"error: .*", x.stderr))[:300]}'
    x, wrong = run(b); os.remove(b); os.remove(b + '.c'); return (x.stdout, '' if x.returncode == 0 else f'EXIT {x.returncode} {x.stderr[:200]}') if x else ('', wrong)


def one(K, D_, seed):
    r = random.Random(seed); ps = {i: program(r, i) for i in range(PROGRAMS)}; bad = []; n = collections.Counter(programs=len(ps)); quiet = {i: p[0]([]) for i, p in ps.items()}
    def stopped_at(stops): n['stops'] += len(stops); bad.extend(f'{seed} {s}' for s in stops.values())
    safe, why, stops = accepted(K, D_, f'{seed}_safe', quiet); n['safe'] += len(safe); stopped_at(stops)
    if not safe: return n, bad, why
    f, _ = all_of(D_, f'{seed}_run', safe); out, stopped = output(K, f)
    if stopped: bad.append(f'{seed} STOPPED without a change, {f}: {stopped[:150]}')
    # Which list the kept `&` leads to. That one is changed.
    read = {int(i): int(k) for i, k in re.findall(r'@(\d+)\n\[(\d+), ', out)}
    changed = {i: ps[i][0]([ps[i][1][read[i]]]) for i in safe if read.get(i) in ps[i][1]}
    # Something else can stand in the way of the change too. Then the program says nothing, so it has to be accepted if another `&` is kept.
    alone, _, stops = accepted(K, D_, f'{seed}_alone', {i: ps[i][0]([ps[i][1][read[i]]], False) for i in changed}); changed = {i: t for i, t in changed.items() if i in alone}; stopped_at(stops)
    if OLD:
        old, _, _ = accepted(OLD, D_, f'{seed}_old', quiet); lost = {i: quiet[i] for i in old if i in why}; n['lost'] += len(lost); n['new'] += sum(i not in old for i in safe)
        for i, t in lost.items(): f, _ = all_of(D_, f'{seed}_lost_{i}', {i: t}); bad.append(f'{seed} LOST {f}: {why[i]}')
    wrong, _, stops = accepted(K, D_, f'{seed}_wrong', changed); n['tested'] += len(changed.keys() - stops.keys()); stopped_at(stops)
    for i in wrong:
        f, _ = all_of(D_, f'{seed}_wrong_{i}', {i: changed[i]}); out, stopped = build_and_run(K, f)
        bad.append(f'{seed} ACCEPTED a wrong program, {f}: {stopped[:70] or "no memory error, output " + out[:40]!r}'); n['holes'] += 1
    return n, bad, why


if __name__ == '__main__':
    K, D_, SEED, COUNT = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D_, exist_ok=True); total = collections.Counter(); whys = collections.Counter(); failed = 0
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for n, bad, why in pool.map(lambda s: one(K, D_, s), range(SEED, SEED + COUNT)):
            total += n; failed += len(bad); [print(b, flush=True) for b in bad]; whys.update(re.sub(r'`[^`]*`', '_', w)[:90] for w in why.values())
    if '-v' in sys.argv: [print(f'{c:6} {w}') for w, c in whys.most_common(25)]
    print(f"{total['tested']} of {total['programs']} programs say something, {total['safe']} accepted without a change" + (f", {total['lost']} only by the other compiler and {total['new']} only by this one" if OLD else '') + f", the compiler stops at {total['stops']}; {failed} programs with a problem")
    sys.exit(1 if failed else 0)
