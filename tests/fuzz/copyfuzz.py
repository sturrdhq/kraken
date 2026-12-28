"""Random programs in which a copy and the value that it was made from are both still in use: one of them changes while a
pointer, a `&mut` or a closure still leads to the other one. The compiler makes one variable out of two if it can, and lets
a value stay inside of an optional, a result or an enum, and here none of that may show.

The values are arrays, arrays of arrays and optionals of arrays, which copy themselves, and structs, enums and optionals of
them, which move. Some of the structs say when they close. There are branches, loops, choices, `when`, `else`, functions that change what they get, and crashes in the middle.
A small interpreter in this file says what each program prints. If there is an older compiler to compare with, both have to
print the same as that one too.

usage: copyfuzz.py <kraken> <out> <seed> <count> [--old PATH]"""
import concurrent.futures as cf, copy, os, random, re, subprocess, sys
from padfuzz import run
from jobs import JOBS

class Crash(Exception): pass
class Break(Exception): pass
class Continue(Exception): pass
class Return(Exception):
    def __init__(s, value): s.value = value

# How the types are called in Kraken. `L` says when it closes, `P` doesn't. `E` and `S` have values inside, and
# those of an `S` never close.
TYPES = {'A': '[int; 4]', 'B': '[[int; 3]; 2]', 'C': '[int; 3]', 'O': '[int; 4]?', 'L': 'Loud', 'M': 'Loud?', 'P': 'Plain', 'Q': 'Plain?', 'E': 'Kind', 'N': 'Kind?', 'S': 'Shape', 'R': 'Shape?'}
# The optionals, and what is in them.
INSIDE = {'O': 'A', 'M': 'L', 'Q': 'P', 'N': 'E', 'R': 'S'}
COPIED = 'ABCO'
HEAD = '''import "std/sync"

struct Loud {
    name: str
    data: [int; 4]
    auto fn close(self) { print("closes", self.name, self.data[0]) }
}

struct Plain {
    data: [int; 4]
    n: int
}

enum Kind {
    One([int; 4])
    Two([int; 4], [int; 4])
    Own(Loud, int)
    Nothing
}

enum Shape {
    Flat([int; 4])
    Both(Plain, [int; 4])
    Empty
}

fn make_a(n: int) -> [int; 4] { return [n, n + 1, n + 2, n + 3] }

fn make_b(n: int) -> [[int; 3]; 2] { return [[n, n + 1, n + 2], [n + 10, n + 20, n + 30]] }

fn make_o(n: int) -> [int; 4]? {
    if n % 3 == 0 { return none }
    return make_a(n)
}

fn tried(n: int) -> [int; 4] fails [int; 4] {
    if n % 4 == 1 { fail make_a(n + 100) }
    return make_a(n)
}

fn changed(own: [int; 4], n: int) -> [int; 4] {
    let mut own = own
    own[0] += n
    own[2] = own[0] + own[3]
    return own
}

fn bump(all: &mut [int; 4], n: int) {
    all[1] += n
    all[3] = all[1]
}

fn sum(all: &[int; 4]) -> int { return all[0] + all[1] * 2 + all[2] * 3 + all[3] * 4 }

fn loud(name: &str, n: int) -> Loud { return Loud(name: str(name), data: make_a(n)) }

fn same(it: Loud) -> Loud { return it }

fn louder(it: Loud) -> Loud {
    let mut it = it
    it.data[0] += 1000
    return it
}

fn maybe(name: &str, n: int) -> Loud? {
    if n % 3 == 0 { return none }
    return loud(name, n)
}

fn plain(n: int) -> Plain { return Plain(data: make_a(n), n: n) }

fn grown(it: Plain) -> Plain {
    let mut it = it
    it.data[1] += 5
    it.n += it.data[0]
    return it
}

fn maybe_plain(n: int) -> Plain? {
    if n % 3 == 0 { return none }
    return plain(n)
}

fn maybe_kind(name: &str, n: int) -> Kind? {
    if n % 5 == 0 { return none }
    return kind(name, n)
}

fn in_o(o: &([int; 4]?)) -> int {
    let all = o else { return -1 }
    return all[0] * 2 + all[1] * 3 + all[2] * 4 + all[3]
}

fn in_p(it: &Plain) -> int { return sum(&it.data) + it.n }

fn in_q(o: &(Plain?)) -> int {
    let it = o else { return -1 }
    return in_p(it)
}

fn in_l(it: &Loud) -> int { return sum(&it.data) }

fn in_m(o: &(Loud?)) -> int {
    let it = o else { return -1 }
    return in_l(it)
}

fn in_e(e: &Kind) -> int {
    when e {
        One(a) { return sum(&a) }
        Two(a, b) { return sum(&a) * 2 + sum(&b) }
        Own(it, _) { return in_l(it) }
        Nothing { return -1 }
    }
}

fn shape(n: int) -> Shape {
    if n % 3 == 0 { return Shape.Flat(make_a(n)) }
    if n % 3 == 1 { return Shape.Both(plain(n), make_a(n * 3)) }
    return Shape.Empty
}

fn maybe_shape(n: int) -> Shape? {
    if n % 5 == 0 { return none }
    return shape(n)
}

fn in_s(e: &Shape) -> int {
    when e {
        Flat(a) { return sum(&a) }
        Both(it, b) { return in_p(it) * 2 + sum(&b) }
        Empty { return -1 }
    }
}

fn in_r(o: &(Shape?)) -> int {
    let it = o else { return -2 }
    return in_s(it)
}

fn in_n(o: &(Kind?)) -> int {
    let it = o else { return -2 }
    return in_e(it)
}

fn kind(name: &str, n: int) -> Kind {
    if n % 4 == 0 { return Kind.One(make_a(n)) }
    if n % 4 == 1 { return Kind.Two(make_a(n), make_a(n * 2)) }
    if n % 4 == 2 { return Kind.Own(loud(name, n), n) }
    return Kind.Nothing
}

'''
def make_a(n): return [n, n + 1, n + 2, n + 3]
def make_b(n): return [[n, n + 1, n + 2], [n + 10, n + 20, n + 30]]
def rem(a, b): return abs(a) % b * (1 if a >= 0 else -1)
def make_o(n): return None if rem(n, 3) == 0 else make_a(n)
def changed(own, n): own = own[:]; own[0] += n; own[2] = own[0] + own[3]; return own
def shown(v): return 'none' if v is None else str(v)

class Loud:
    def __init__(s, name, data): s.name, s.data = name, data
class Plain:
    def __init__(s, data, n): s.data, s.n = data, n
def plain(n): return Plain(make_a(n), n)
def grown(it): d = it.data; return Plain([d[0], d[1] + 5] + d[2:], it.n + d[0])
def maybe_plain(n): return None if rem(n, 3) == 0 else plain(n)
def total(a): return sum((i + 1) * x for i, x in enumerate(a))
def inside(type, v):
    """The same as `in_o`, `in_p` and so on in the program."""
    if v is None: return -2 if type in 'NR' else -1
    if type == 'O': return v[0] * 2 + v[1] * 3 + v[2] * 4 + v[3]
    if type in 'PQ': return total(v.data) + v.n
    if type in 'LM': return total(v.data)
    if type in 'SR': return total(v[1]) if v[0] == 'Flat' else (total(v[1].data) + v[1].n) * 2 + total(v[2]) if v[0] == 'Both' else -1
    return total(v[1]) if v[0] == 'One' else total(v[1]) * 2 + total(v[2]) if v[0] == 'Two' else total(v[1].data) if v[0] == 'Own' else -1
def loud(name, n): return Loud(name, make_a(n))
def maybe(name, n): return None if rem(n, 3) == 0 else loud(name, n)
def kind(name, n):
    k = rem(n, 4)
    return ('One', make_a(n)) if k == 0 else ('Two', make_a(n), make_a(n * 2)) if k == 1 else ('Own', loud(name, n), n) if k == 2 else ('Nothing',)
def maybe_kind(name, n): return None if rem(n, 5) == 0 else kind(name, n)
def shape(n): k = rem(n, 3); return ('Flat', make_a(n)) if k == 0 else ('Both', plain(n), make_a(n * 3)) if k == 1 else ('Empty',)
def maybe_shape(n): return None if rem(n, 5) == 0 else shape(n)
def louds(v):
    """What closes with the value `v`."""
    return [v] if isinstance(v, Loud) else [x for x in v if isinstance(x, Loud)] if isinstance(v, tuple) else []

class Env:
    """The variables of one call, with the blocks around the place where the program is."""
    def __init__(s, out): s.vars, s.blocks, s.out = {}, [], out
    def let(s, name, value): s.vars[name] = value; s.blocks[-1].append(name)
    def close(s, value): s.out.extend(f'closes {x.name} {x.data[0]}' for x in louds(value))
    def take(s, name): value = s.vars[name]; s.vars[name] = None; return value
    def block(s, steps, first=()):
        s.blocks.append([])
        for name, value in first: s.let(name, value)
        try:
            for step in steps: step(s)
        finally:
            for name in reversed(s.blocks.pop()): s.close(s.vars.pop(name))

class Gen:
    """Each part of the program is its text, and a function that does the same in Python."""
    def __init__(s, seed): s.r, s.count, s.env, s.loops = random.Random(seed), 0, [], 0
    def name(s, start='v'): s.count += 1; return f'{start}{s.count}'
    def some(s, kinds, change=False, move=False):
        """A variable that can be read, or changed, or moved away."""
        ok = lambda v: v['type'] in kinds and not v['hidden'] and not v['gone'] and (not change or v['mut'] and not v['frozen']) and (not move or not v['frozen'] and v['loops'] == s.loops)
        found = [v for v in s.env if ok(v)]
        return s.r.choice(found[-6:]) if found else None
    def new(s, type, mut=False, name=None):
        v = dict(name=name or s.name(), type=type, mut=mut, hidden=False, frozen=0, gone=False, loops=s.loops); s.env.append(v); return v
    def number(s):
        r = s.r; k = r.random(); n = r.randint(0, 9)
        if k < .3: return str(n), lambda e: n
        if k < .5: return f'n + {n}', lambda e: e.vars['n'] + n
        if v := s.some('AO' if k > .97 else 'A'):
            name, i = v['name'], r.randint(0, 3)
            if v['type'] == 'A' and k > .85: return f'sum(&{name})', lambda e: sum((j + 1) * x for j, x in enumerate(e.vars[name]))
            if v['type'] == 'A': return f'{name}[{i}]', lambda e: e.vars[name][i]
        if k > .9 and (v := s.some('LMOPQENSR')): name, type = v['name'], v['type']; return f'in_{type.lower()}(&{name})', lambda e: inside(type, e.vars[name])
        if k > .7 and (v := s.some('LP')): name, i = v['name'], r.randint(0, 3); return f'{name}.data[{i}]', lambda e: e.vars[name].data[i]
        if v := s.some('B'): name, i, j = v['name'], r.randint(0, 1), r.randint(0, 2); return f'{name}[{i}][{j}]', lambda e: e.vars[name][i][j]
        return f'n * {n}', lambda e: e.vars['n'] * n
    def value(s, type, depth=0):
        r = s.r; k = r.random(); word = s.name('w')
        if type in COPIED and k < .5 and (v := s.some(type)): name = v['name']; return name, lambda e: copy.deepcopy(e.vars[name])
        if type not in COPIED and k < .4 and (v := s.some(type, move=True)): v['gone'] = True; name = v['name']; return name, lambda e: e.take(name)
        if k < .62 and depth < 2 and type in COPIED:
            (c, cond), (a, left), (b, right) = s.number(), s.value(type, depth + 1), s.value(type, depth + 1); return f'({c} > n + 4 ? {a} : {b})', lambda e: left(e) if cond(e) > e.vars['n'] + 4 else right(e)
        t, n = s.number()
        if type == 'A':
            if k < .72 and depth < 2: a, f = s.value('A', depth + 1); return f'changed({a}, {t})', lambda e: changed(f(e), n(e))
            if k < .8: u, m = s.number(); return f'[{t}, {u}, 7, {t}]', lambda e: [n(e), m(e), 7, n(e)]
            return f'make_a({t})', lambda e: make_a(n(e))
        if type == 'B': return f'make_b({t})', lambda e: make_b(n(e))
        if type == 'C':
            if v := s.some('B'): name, i = v['name'], r.randint(0, 1); return f'{name}[{i}]', lambda e: e.vars[name][i][:]
            return f'[{t}, 1, 2]', lambda e: [n(e), 1, 2]
        if type == 'O':
            if k < .75 and depth < 2: return s.value('A', depth + 1)
            return f'make_o({t})', lambda e: make_o(n(e))
        if type == 'L':
            if k < .55 and depth < 2: a, f = s.value('L', depth + 1); return f'same({a})', f
            if k < .7 and depth < 2:
                a, f = s.value('L', depth + 1)
                def more(e): x = f(e); return Loud(x.name, [x.data[0] + 1000] + x.data[1:])
                return f'louder({a})', more
            return f'loud("{word}", {t})', lambda e: loud(word, n(e))
        if type == 'P':
            if k < .6 and depth < 2: a, f = s.value('P', depth + 1); return f'grown({a})', lambda e: grown(f(e))
            if k < .8 and depth < 2: a, f = s.value('A', depth + 1); return f'Plain(data: {a}, n: {t})', lambda e: Plain(f(e), n(e))
            return f'plain({t})', lambda e: plain(n(e))
        if type == 'Q':
            if k < .55 and depth < 2: return s.value('P', depth + 1)
            return f'maybe_plain({t})', lambda e: maybe_plain(n(e))
        if type == 'S':
            if k < .55: a, f = s.value('A', 1); return f'Shape.Flat({a})', lambda e: ('Flat', f(e))
            if k < .8: (a, f), (b, g) = s.value('P', 1), s.value('A', 1); return f'Shape.Both({a}, {b})', lambda e: ('Both', f(e), g(e))
            return f'shape({t})', lambda e: shape(n(e))
        if type == 'R':
            if k < .55 and depth < 2: return s.value('S', depth + 1)
            return f'maybe_shape({t})', lambda e: maybe_shape(n(e))
        if type == 'N':
            if k < .55 and depth < 2: return s.value('E', depth + 1)
            return f'maybe_kind("{word}", {t})', lambda e: maybe_kind(word, n(e))
        if type == 'M':
            if k < .55 and depth < 2: return s.value('L', depth + 1)
            return f'maybe("{word}", {t})', lambda e: maybe(word, n(e))
        if k < .55: (a, f), (b, g) = s.value('A', 1), s.value('A', 1); return f'Kind.Two({a}, {b})', lambda e: ('Two', f(e), g(e))
        if k < .62: a, f = s.value('L', 1); return f'Kind.Own({a}, {t})', lambda e: ('Own', f(e), n(e))
        return f'kind("{word}", {t})', lambda e: kind(word, n(e))
    def let(s):
        type = s.r.choice('AAAABCOOLLMEPPQNSSRR'); a, f = s.value(type); v = s.new(type, s.r.random() < .6); name = v['name']
        return [f'let {"mut " if v["mut"] else ""}{name}: {TYPES[type]} = {a}'], lambda e: e.let(name, f(e))
    def show(s):
        if s.r.random() < .6 and (v := s.some('ABCO')): name = v['name']; return [f'print("{name}", {name})'], lambda e: e.out.append(f'{name} {shown(e.vars[name])}')
        if v := s.some('LMOPQENSR'): name, type = v['name'], v['type']; return [f'print("{name}", in_{type.lower()}(&{name}))'], lambda e: e.out.append(f'{name} {inside(type, e.vars[name])}')
        t, n = s.number(); return [f'print({t})'], lambda e: e.out.append(str(n(e)))
    def set(s, again=False):
        type = s.r.choice('AAABCOOLMEPQNSR'); v = s.some(type, change=True)
        # Its value is somewhere else now, for example in a variable of the `when` around this. Here it gets a new one.
        empty = [v for v in s.env if v['gone'] and v['mut'] and not v['hidden'] and not v['frozen']]
        if empty and (again or s.r.random() < .7): v = s.r.choice(empty); type = v['type']
        if not v: return s.show()
        name = v['name']; a, f = s.value(type)
        # What moves away in its own new value is there again.
        v['gone'] = False
        def go(e): value = f(e); e.close(e.vars[name]); e.vars[name] = value
        return [f'{name} = {a}'], go
    def change(s, name=None, type=None, behind=False):
        """A part of a variable gets another value. `behind`: `name` is a `&mut` to it."""
        r = s.r
        if not name:
            v = s.some('AAABCLP', change=True)
            if not v: return s.let()
            name, type = v['name'], v['type']
        # `bump(&mut v, v[0])` is refused.
        own = [v for v in s.env if v['name'] == name]; was = [v['hidden'] for v in own]
        for v in own: v['hidden'] = True
        t, n = s.number()
        for v, hidden in zip(own, was): v['hidden'] = hidden
        i, j, k = r.randint(0, 2), r.randint(0, 3), r.random(); real = s.real.get(name, name); at = lambda e: e.vars[real]
        if type == 'A':
            if k < .15 and not behind: return [f'bump(&mut {name}, {t})'], lambda e: (at(e).__setitem__(1, at(e)[1] + n(e)), at(e).__setitem__(3, at(e)[1]))
            if k < .3 and not behind: return [f'for x in &mut {name} {{ *x += {i} }}'], lambda e: at(e).__setitem__(slice(None), [x + i for x in at(e)])
            if k < .45: return [f'{name}.swap({i}, {j})'], lambda e: at(e).__setitem__(slice(None), [at(e)[{i: j, j: i}.get(m, m)] for m in range(4)])
            if k < .6: return [f'{name}[{j}] += {t}'], lambda e: at(e).__setitem__(j, at(e)[j] + n(e))
            if k < .75: return [f'{name}[(n % 2) as usize] = {t}'], lambda e: at(e).__setitem__(rem(e.vars['n'], 2), n(e))
            return [f'{name}[{j}] = {t}'], lambda e: at(e).__setitem__(j, n(e))
        if type == 'B':
            if k < .3 and not behind: a, f = s.value('C', 1); return [f'{name}[{j % 2}] = {a}'], lambda e: at(e).__setitem__(j % 2, f(e))
            return [f'{name}[{j % 2}][{i}] {"+" if k < .6 else ""}= {t}'], lambda e: at(e)[j % 2].__setitem__(i, n(e) + (at(e)[j % 2][i] if k < .6 else 0))
        if type == 'C': return [f'{name}[{i}] = {t}'], lambda e: at(e).__setitem__(i, n(e))
        return [f'{name}.data[{0 if k < .5 else j}] = {t}'], lambda e: at(e).data.__setitem__(0 if k < .5 else j, n(e))
    def look(s):
        """A pointer or a closure that something still uses after some more steps."""
        r = s.r; k = r.random(); q = s.name('q'); lines, steps = [], []
        def add(part): lines.extend(part[0]); steps.append(part[1])
        if k < .3 and (v := s.some('ABLP', change=True)):
            # Nobody else can use it until the last use of the `&mut`.
            name, type = v['name'], v['type']; s.real[q] = name; add([[f'let {q} = &mut {name}'], lambda e: None]); v['hidden'] = True
            for _ in range(r.randint(1, 3)): add(s.step(1))
            add(s.change(q, type, True)); v['hidden'] = False; return lines, lambda e: [step(e) for step in steps]
        if k < .5 and (v := s.some('OMQNRR', change=True, move=True)): return s.taken(v)
        v = s.some('AAABCO' if r.random() < .65 else 'LMPQENSR')
        if not v: return s.let()
        name, type = v['name'], v['type']; v['frozen'] += 1; i = r.randint(0, 2)
        k = r.random()
        if type in 'OLMPQENSR': made, use, value = f'&{name}', f'in_{type.lower()}({q})', lambda e: inside(type, e.vars[name])
        elif type == 'B': made, use, value = (f'&{name}[1]', f'{q}[{i}]', lambda e: e.vars[name][1][i]) if k < .6 else (f'&{name}', f'{q}[1][{i}]', lambda e: e.vars[name][1][i])
        elif k < .5: made, use, value = f'|| {name}[{i}] + 1', f'{q}()', lambda e: e.vars[name][i] + 1
        elif k < .6: made, use, value = f'{name}[1..]', f'{q}[{i}]' if type == 'A' else f'{q}[0]', lambda e: e.vars[name][1:][i if type == 'A' else 0]
        elif k < .7: made, use, value = f'&{name}[{i}]', f'*{q}', lambda e: e.vars[name][i]
        else: made, use, value = f'&{name}', f'{q}[{i}]', lambda e: e.vars[name][i]
        add([[f'let {q} = {made}'], lambda e: None])
        if type in 'ABCO' and r.random() < .75:
            # This is what it is all about: a copy that changes. Often only the pointer leads to the old one from here on.
            if r.random() < .6: v['hidden'] = True
            if type == 'O' and r.random() < .7: add(s.out_of(name, 'O', True, 1)); add(s.change(s.env[-1]['name'], 'A'))
            else:
                w = s.new(type, True); at = w['name']; add([[f'let mut {at} = {name}'], lambda e: e.let(at, copy.deepcopy(e.vars[name]))])
                if type != 'O': add(s.change(at, type))
        for _ in range(r.randint(1, 4)): add(s.step(1))
        add([[f'print("{q}", {use})'], lambda e: e.out.append(f'{q} {value(e)}')]); v['frozen'] -= 1; return lines, lambda e: [step(e) for step in steps]
    def taken(s, v):
        """What is in an optional goes into a variable, and the optional gets another value while somebody uses that variable."""
        r = s.r; name, type = v['name'], v['type']; lines, steps = [], []; v['gone'] = type != 'O'
        def add(part): lines.extend(part[0]); steps.append(part[1])
        add(s.out_of(name, type, r.random() < .5, 1)); own = s.env[-1]; at, kind = own['name'], own['type']; q = s.name('q')
        if own['mut'] and kind in 'ALP' and r.random() < .5: add(s.change(at, kind))
        # What is in the enum is two steps inside of the optional then.
        if kind in 'ES' and r.random() < .7: own['gone'] = True; add(s.when(1, own)); return lines, lambda e: [step(e) for step in steps]
        looks = r.random() < .7
        if looks: own['frozen'] += 1; add([[f'let {q} = &{at}'], lambda e: None])
        if r.random() < .7: add(s.set(True))
        for _ in range(r.randint(0, 2)): add(s.step(1))
        use = q if looks else f'&{at}'; use, value = (f'sum({use})', lambda e: total(e.vars[at])) if kind == 'A' else (f'in_{kind.lower()}({use})', lambda e: inside(kind, e.vars[at]))
        if looks or not own['gone']: add([[f'print("{q}", {use})'], lambda e: e.out.append(f'{q} {value(e)}')])
        own['frozen'] -= looks; return lines, lambda e: [step(e) for step in steps]
    def out_of(s, name, type, mut, depth):
        """`let v = name else { .. }`"""
        lines, steps = s.block(s.r.randint(0, 1), depth + 1, leave=True); v = s.new(INSIDE[type], mut); own = v['name']
        def go(e):
            x = copy.deepcopy(e.vars[name]) if type == 'O' else e.take(name)
            if x is None: e.block(steps)
            e.let(own, x)
        return [f'let {"mut " if mut else ""}{own} = {name} else {{', *lines, '}'], go
    def block(s, count, depth, first=(), leave=None, use=False):
        """The lines and steps of a block, which has its own variables. `leave` is how it has to end."""
        before = len(s.env); gone = [v['gone'] for v in s.env]; lines, steps = [], []
        for v in first: s.env.append(v)
        if use and s.r.random() < .5: part = s.set(True); lines += part[0]; steps.append(part[1])
        for _ in range(count): part = s.step(depth); lines += part[0]; steps.append(part[1])
        if use and first and s.r.random() < .7 and not (v := s.r.choice(first))['gone']:
            at, type, i = v['name'], v['type'], s.r.randint(0, 3); lines.append(f'print("{at}", {at}{".data" if type in "LP" else ""}[{i}])')
            steps.append(lambda e: e.out.append(f'{at} {(e.vars[at].data if type in "LP" else e.vars[at])[i]}'))
        if leave: part = s.leave(); lines += part[0]; steps.append(part[1])
        del s.env[before:]
        # A new value in here may not be there after the block.
        for v, was in zip(s.env, gone): v['gone'] = v['gone'] or was
        return ['    ' + line for line in lines], steps
    def leave(s):
        k = s.r.random()
        if s.loops and s.in_loop and k < .7:
            if k < .35: return ['break'], lambda e: (_ for _ in ()).throw(Break())
            return ['continue'], lambda e: (_ for _ in ()).throw(Continue())
        a, f = s.value('A', 1)
        def go(e): raise Return(f(e))
        return [f'return {a}'], go
    def branch(s, depth):
        t, n = s.number(); k = s.r.randint(0, 9); left = s.block(s.r.randint(1, 3), depth + 1, leave=s.r.random() < .2); right = s.block(s.r.randint(0, 2), depth + 1)
        lines = [f'if {t} > {k} {{', *left[0]] + (['} else {', *right[0]] if right[0] else []) + ['}']
        return lines, lambda e: e.block(left[1] if n(e) > k else right[1])
    def loop(s, depth):
        i, k = s.name('i'), s.r.randint(1, 3); s.loops += 1; was, s.in_loop = s.in_loop, True; lines, steps = s.block(s.r.randint(2, 5), depth + 1); s.loops -= 1; s.in_loop = was
        def go(e):
            for at in range(k):
                e.out.append(f'{i} {at}')
                try: e.block(steps)
                except Break: break
                except Continue: pass
        return [f'for {i} in 0..{k} {{', f'    print("{i}", {i})', *lines, '}'], go
    def otherwise(s, depth):
        """A value out of an optional or a result, or a way out."""
        r = s.r; k = r.random(); mut = r.random() < .6; word = 'mut ' if mut else ''
        if k < .4:
            t, n = s.number(); err = s.name('err'); own = dict(name=err, type='A', mut=False, hidden=False, frozen=0, gone=False, loops=s.loops)
            lines, steps = s.block(r.randint(0, 2), depth + 1, [own], True); v = s.new('A', mut); name = v['name']
            def go(e):
                x = n(e)
                if rem(x, 4) == 1: e.block(steps, [(err, make_a(x + 100))])
                e.let(name, make_a(x))
            return [f'let {word}{name} = tried({t}) else {err} {{', *lines, '}'], go
        type = r.choice('OOMQNR')
        if (v := s.some(type, move=type != 'O')) and r.random() < .7: v['gone'] = type != 'O'; return s.out_of(v['name'], type, mut, depth)
        (t, n), w = s.number(), s.name('w')
        a, f = {'O': (f'make_o({t})', lambda e: make_o(n(e))), 'M': (f'maybe("{w}", {t})', lambda e: maybe(w, n(e))), 'Q': (f'maybe_plain({t})', lambda e: maybe_plain(n(e))), 'N': (f'maybe_kind("{w}", {t})', lambda e: maybe_kind(w, n(e))), 'R': (f'maybe_shape({t})', lambda e: maybe_shape(n(e)))}[type]
        lines, steps = s.block(r.randint(0, 2), depth + 1, leave=True); v = s.new(INSIDE[type], mut); name = v['name']
        def go(e):
            x = f(e)
            if x is None: e.block(steps)
            e.let(name, x)
        return [f'let {word}{name} = {a} else {{', *lines, '}'], go
    def when(s, depth, of=None):
        r = s.r; type = of['type'] if of else r.choice('ES'); a, f = (of['name'], lambda e: e.take(of['name'])) if of else s.value(type); arms = {}; lines = [f'when {a} {{']
        for arm, types in (('One', 'A'), ('Two', 'AA'), ('Own', 'L'), ('Nothing', '')) if type == 'E' else (('Flat', 'A'), ('Both', 'PA'), ('Empty', '')):
            own = [dict(name=s.name(), type=t, mut=False, hidden=False, frozen=0, gone=False, loops=s.loops) for t in types]
            names = [v['name'] for v in own] + ['_'] * (arm == 'Own'); body = s.block(r.randint(1, 3), depth + 1, own, use=True); arms[arm] = own, body[1]
            lines += [f'    {arm}{"(" + ", ".join(names) + ")" if names else ""} {{', *['    ' + line for line in body[0]], '    }']
        def go(e): x = f(e); own, steps = arms[x[0]]; e.block(steps, [(v['name'], value) for v, value in zip(own, x[1:])])
        return lines + ['}'], go
    def crash(s):
        t, n = s.number(); k = s.r.randint(3, 30)
        def go(e):
            if abs(n(e)) >= k: raise Crash()
            e.out.append('fine')
        return [f'check({t}, {k})'], go
    def step(s, depth):
        k = s.r.random()
        if k < .22: return s.let()
        if k < .34: return s.set()
        if k < .50: return s.change()
        if k < .60: return s.show()
        if k < .64: return s.crash()
        if k < .80: return s.look()
        if depth > 2: return s.show()
        return s.otherwise(depth) if k < .86 else s.when(depth) if k < .92 else s.branch(depth) if k < .96 else s.loop(depth)
    def program(s):
        s.real, s.in_loop, functions, runs = {}, False, [], []
        for i in range(3):
            # With more than 16 values to close, all of them are in one struct, and none of them can stay in another one.
            s.env = []; s.new('A', name='a'); lines, steps = s.block(s.r.randint(6, 12) if i == 0 else s.r.randint(2, 4), 0 if i == 0 else 1, [s.env.pop()], True)
            functions.append([f'// lint: allow(unused-variable, unused-assignment)\nfn go{i}(n: int, a: [int; 4]) -> [int; 4] {{', *lines, '}\n']); runs.append(steps)
        check = 'fn check(n: int, most: int) {\n    let all = [0, 1]\n    if n >= most || n <= -most { print(all[(n - n + 2) as usize]) }\n    print("fine")\n}\n'
        calls = [f'        print("go{i}", n, sync.catch_panic(|| go{i}(n, make_a(n))))' for i in range(3)]
        text = HEAD + check + '\n' + '\n'.join('\n'.join(f) for f in functions) + '\nfn main() {\n    for n in 0..5 {\n' + '\n'.join(calls) + '\n    }\n}\n'
        want = []
        for n in range(5):
            for i, steps in enumerate(runs):
                e = Env(want); e.vars['n'] = n
                try: e.block(steps, [('a', make_a(n))]); got = 'nothing'
                except Return as back: got = shown(back.value)
                except Crash: got = 'none'
                want.append(f'go{i} {n} {got}')
        return text, want

def one(seed):
    f = f'{OUT}/{seed}.kr'; text, want = Gen(seed).program(); open(f, 'w').write(text)
    c = subprocess.run([K, 'check', f], capture_output=True, text=True, timeout=60)
    if c.returncode: return seed, ('refused ' if re.search('^error: ', c.stderr, re.M) else 'CHECKER ') + c.stderr[:700], 0
    how, out = run(K, f, 30)
    # After a panic that was caught, the program goes on to its end, but the exit code is 1.
    if how not in ('ran', 'panic'): return seed, how, 0
    outs = [('', out)]
    for mode, kraken in ((('--release', K), ('--release', OLD)) if OLD else ()):
        b = subprocess.run([kraken, 'build', mode, f, '-o', f + '.x'], capture_output=True, text=True)
        if b.returncode: return seed, 'BUILD ' + b.stderr[:300], 0
        outs.append((f' from {kraken}', subprocess.run([f + '.x'], capture_output=True, text=True, timeout=60).stdout)); os.remove(f + '.x')
    for name, out in outs:
        got = out.strip().split('\n')
        if got != want:
            i = next((i for i, (a, b) in enumerate(zip(got, want)) if a != b), min(len(got), len(want)))
            return seed, f'DIFFERS{name} in line {i + 1}: got {got[max(0, i - 2):i + 3]}, want {want[max(0, i - 2):i + 3]}', 0
    os.remove(f); return seed, 'ok', len(want)
if __name__ == '__main__':
    OLD = os.path.abspath(sys.argv[sys.argv.index('--old') + 1]) if '--old' in sys.argv else None
    K, OUT = map(os.path.abspath, sys.argv[1:3]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(OUT, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as ex: rs = list(ex.map(one, range(SEED, SEED + COUNT)))
    refused = [x for x in rs if x[1].startswith('refused')]; bad = [x for x in rs if x[1] != 'ok' and x not in refused]
    for seed, s, _ in bad + (refused if len(refused) * 4 > COUNT else [])[:5]: print(seed, s[:700])
    print(f'{COUNT - len(refused) - len(bad)} of {COUNT} programs printed what they should, {sum(n for _, _, n in rs)} lines; {len(refused)} refused; {len(bad)} programs with a problem')
    sys.exit(bool(bad) or len(refused) * 4 > COUNT)
