"""Random choices between different kinds of pointers, like `let w: &[int] = way == 0 ? &array : &mut list`. The branches of `?`, `if`
and `when` can be a `&T`, a `&mut T`, a `&` to a fixed array, a part of a list, or a pointer with and without a `?`. Each function is
written twice: once with the choice as a value, and once with an `if` that stores one of them in a new variable. The compiler must accept
both or refuse both, and both must print the same. All of it runs with memory checks.
Before and after the choice, the functions change what the pointers lead to, keep the pointers in lists and structs, and return them.
Usage: choicefuzz.py <kraken> <out> <seed> <count> [-v], with 40 functions for each of `count`. `-v` shows why functions were refused."""
import random, re, sys
import whenfuzz as frame

INTS, INT, TEXT, TEXTS, MAYBE, MAYBE_INT = '&[int]', '&int', '&str', '&[str]', '&[int]?', '&int?'
# What a branch can be, for each wanted type. The first ones have exactly this type.
SAME = {
    INTS: ['&l', '&m', 'l[1..]', 'a[..1]', 'v', '&*p', 'h.v', '&h.l', 'same(&l)', 'k[0]', '&grid[0]'],
    INT: ['&n', '&l[0]', '&a[1]', 'r', '&*q', '&h.n', 'same(&n)', '&grid[0][0]'],
    TEXT: ['&s', '"text"', 't', '&*u', '&h.s', '&ss[0]', '&sa[1]', 'same(&s)'],
    TEXTS: ['&ss', 'ss[1..]', 'sa[..1]', 'vs', 'same(&ss)'],
    MAYBE: ['o', 'l.slice(0, 1)', 'same(&o).copy()'],
    MAYBE_INT: ['l.get(1)', 'a.get(0)', 'oi'],
}
OTHER = {
    INTS: ['&a', '&b', 'same(&a)', '&mut l', '&mut m', '&mut a', 'p', '&mut *p', '&mut h.l', 'fa', 'pm', '&mut grid[0]', '&mut l[..1]', '&h.f', '&mut h.f'],
    INT: ['&mut n', '&mut l[0]', '&mut a[1]', 'q', '&mut *q', '&mut h.n', '&mut grid[0][0]'],
    TEXT: ['&mut s', 'u', '&mut *u', '&mut h.s', '&mut ss[0]', '&mut sa[0]'],
    TEXTS: ['&sa', '&mut ss', '&mut sa'],
    MAYBE: ['none', '&l', '&mut l', '&a', 'v', 'p', '&mut m', 'l[1..]', '&h.l'],
    MAYBE_INT: ['none', '&n', '&mut n', 'q', 'r', '&l[0]', '&mut a[0]'],
}
INNER = {INTS: ['&c', '&mut c', '&d', '&mut d', 'd[..1]'], INT: ['&c[0]', '&mut d[0]', '&e', '&mut e'], TEXT: ['&g', '&mut g'], TEXTS: ['&gs', '&mut gs', 'gs[..1]'], MAYBE: ['&c', '&mut d', 'd.slice(0, 1)'], MAYBE_INT: ['&e', '&mut e', 'd.get(0)']}
PASSED = {INTS: ['v', 'p', '&mut *p', '&*p'], INT: ['r', 'q', '&mut *q', '&*q'], TEXT: ['t', 'u', '&mut *u', '&*u', '"text"'], TEXTS: ['vs'], MAYBE: ['none', 'v', 'p', '&mut *p'], MAYBE_INT: ['none', 'r', 'q']}   # what a function can return
BASE = {INTS: 'v', INT: 'r', TEXT: 't', TEXTS: 'vs', MAYBE: 'none', MAYBE_INT: 'none'}
CHANGES = {   # By the variable that is changed.
    'l': ['l.push(9)', 'l = [91, 92, 93]', 'l[0] = 94'], 'm': ['m.push(9)', 'm = [95]'], 'a': ['a[0] = 9', 'a = [96, 97]', 'a.swap(0, 1)'], 'b': ['b[2] = 9'], 'n': ['n = 9', 'n += 1'],
    's': ['s = long(9)', 's = str("short")'], 'ss': ['ss.push(long(8))', 'ss = [long(5), long(6)]', 'ss[0] = long(4)'], 'sa': ['sa[0] = long(7)', 'sa[1] = long(3)'],
    'h': ['h.l.push(9)', 'h.n = 9', 'h.v = v', 'h.s = long(2)', 'h.f[1] = 9', 'h.l = [98]'], 'p': ['p.push(9)', 'p[0] = 9'], 'q': ['*q = 9'], 'u': ['*u = long(1)'], 'grid': ['grid.push([99])', 'grid[0].push(9)', 'grid[0] = [90]'],
    'k': ['k.push(v)', 'k = [v]'], 'o': ['o = none', 'o = v'], 'oi': ['oi = none'], 'fa': ['fa = &b2'], 'pm': ['pm.push(9)'],
}
LOCALS = [('l', 'let mut l = [1, 2, 3]'), ('m', 'let mut m = [4]'), ('a', 'let mut a: [int; 2] = [5, 6]'), ('b', 'let mut b: [int; 3] = [7, 8, 9]'), ('n', 'let mut n = 10'), ('s', 'let mut s = long(11)'),
          ('ss', 'let mut ss = [long(12), long(13)]'), ('sa', 'let mut sa: [str; 2] = [long(14), long(15)]'), ('h', 'let mut h = Has(v: v, l: [16, 17], n: 18, s: long(19), f: [20, 21])'), ('grid', 'let mut grid = [[22, 23], [24]]'),
          ('k', 'let mut k: [&[int]] = [v]'), ('o', 'let mut o: &[int]? = v'), ('oi', 'let mut oi: &int? = r'), ('b2', 'let b2: [int; 2] = [25, 26]'), ('fa', 'let mut fa: &[int; 2] = &b2'), ('m2', 'let mut m2 = [27]'), ('pm', 'let mut pm: &mut [int] = &mut m2')]
HEAD = '''struct Has { v: &[int], l: [int], n: int, s: str, f: [int; 2] }
struct Keep[T] { it: T, n: int }
fn long(k: int) -> str { return f"a text that is long enough for the heap {k}" }
fn same[T](x: &T) -> &T { return x }
'''
words = lambda text: set(re.findall(r'(?<![\w.])[a-z]\w*', re.sub(r'"[^"]*"', '', text)))

class Gen:
    reversed = False
    def __init__(g, seed, joined): g.r = random.Random(seed); g.joined = joined; g.k = 0; g.made = []; g.used = []
    def branches(g, t, inner, typed, out):
        """What the branches are. Without a type, there are two, and one of them has exactly the wanted one."""
        r = g.r; count = r.choice([2, 2, 2, 3]) if typed else 2; old = [x for x, u in g.made if u == t]
        def any_(): return r.choice(INNER[t]) if inner and r.random() < .12 else r.choice(PASSED[t]) if out and r.random() < .85 else r.choice(OTHER[t]) if r.random() < .65 else exact()
        def exact(): return ('o' if t == MAYBE else 'oi' if t == MAYBE_INT else PASSED[t][0]) if out else r.choice(old) if old and r.random() < .2 else r.choice(SAME[t])
        xs = [any_() for _ in range(count)]
        if not typed: xs[r.randrange(2)] = exact()
        g.used += xs; return xs
    def choice(g, xs, value):
        """The choice between them. With `value`, each branch is a statement that does something with it."""
        r = g.r; way = r.choice(['?', 'if', 'when']); put = value or (lambda x: x); last = len(xs) - 1
        if way == 'when': return 'when way { ' + ' '.join(f'{i if i < last else "_"} {{ {put(x)} }}' for i, x in enumerate(xs)) + ' }'
        if way == '?' and not value:
            o = xs[-1]
            for i in range(last - 1, -1, -1): o = f'way == {i} ? {xs[i]} : ' + (f'({o})' if ' ? ' in o else o)
            return o
        return ' else '.join(f'if way == {i} {{ {put(x)} }}' for i, x in enumerate(xs[:-1])) + f' else {{ {put(xs[-1])} }}'
    def change(g):
        r = g.r; near = sorted(words(' '.join(g.used)) & set(CHANGES)); return r.choice(CHANGES[r.choice(near) if near and r.random() < .75 else r.choice(sorted(CHANGES))])
    def look(g): return f'print({g.r.choice(g.made)[0]})' if g.made else 'print(way)'
    def pick(g, ret, inner=False):
        """Statements with one choice."""
        r = g.r; t = ret if ret and r.random() < .5 else r.choice([INTS, INTS, INTS, INT, TEXT, TEXTS, MAYBE, MAYBE_INT]); g.k += 1; w = f'w{g.k}'
        how = r.choice(['let', 'let', 'let', 'no type', 'argument', 'struct', 'list'] + ['push', 'field'] * (t == INTS) + ['assign'] * 2 + ['return'] * 2 * (ret == t)); typed = how not in ('no type', 'struct', 'argument', 'list'); before = []
        old = [x for x, u in g.made if u == t and x[0] == 'w']
        if inner or how == 'assign' and not old: before = [f'let mut {w}: {t} = {BASE[t]}']; how = 'assign'; typed = True
        elif how == 'assign': w = r.choice(old)
        xs = g.branches(t, inner, typed, ret == t); c = f'c{g.k}'
        if how == 'return': return ([f'return {g.choice(xs, None)}'] if g.joined else [g.choice(xs, lambda x: f'return {x}')]) if not inner else []
        if g.joined: value = g.choice(xs, None); s = []
        elif how in ('let', 'no type'): s = [f'let mut {w}: {t} = {BASE[t]}', g.choice(xs, lambda x: f'{w} = {x}')]
        else: s = [f'let mut {c}: {t} = {BASE[t]}', g.choice(xs, lambda x: f'{c} = {x}')]; value = c
        if g.joined or how not in ('let', 'no type'):
            s.append({'let': lambda: f'let mut {w}: {t} = {value}', 'no type': lambda: f'let mut {w} = {value}', 'assign': lambda: f'{w} = {value}', 'argument': lambda: f'let {w} = same({"&" if "?" in t else ""}({value}))' if "?" not in t else f'let {w} = Keep(it: {value}, n: 1).it',
                      'struct': lambda: f'let {w} = Keep(it: {value}, n: 1).it', 'list': lambda: f'let {w} = [{value}]', 'push': lambda: f'k.push({value})', 'field': lambda: f'h.v = {value}'}[how]())
        g.made.append(('k', '') if how == 'push' else ('h.v', '') if how == 'field' else (w, '' if how == 'list' else t))
        if how == 'argument': g.made[-1] = (w, t if '?' in t else '')
        return before, s
    def function(g, i):
        r = g.r; ret = r.choice([None, None, INTS, INT, TEXT, MAYBE]); l = []
        for _ in range(r.choice([1, 1, 2])):
            if r.random() < .3: l.append(g.change())
            inner = r.random() < .25; s = g.pick(ret, inner)
            if isinstance(s, list): l += s; break   # it returns in every branch
            before, s = s; l += before
            if inner:
                s = [x for x in ['let mut c: [int; 2] = [31, 32]', 'let mut d = [33, 34]', 'let mut e = 35', 'let mut g = long(36)', 'let mut gs = [long(37)]'] if x.split()[2].strip(':') in words(' '.join(s))] + s
                if r.random() < .6: s.append(g.look())
                s = ['if way >= 0 {', *['    ' + x for x in s], '}']
            l += s
            for _ in range(r.choice([0, 1, 1, 2])): l.append(g.change() if r.random() < .55 else g.look())
            if r.random() < .7: l.append(g.look())
        if ret and not l[-1].startswith(('return', 'when way { 0 { return', 'if way == 0 { return')): old = [x for x, u in g.made if u == ret]; l.append(f'return {r.choice(old) if old else BASE[ret]}')
        need = set(); todo = words(' '.join(l))
        while todo - need: need |= todo; todo = {w for n, x in LOCALS if n in need for w in words(x)}
        l = [x for n, x in LOCALS if n in need] + l
        return f'fn {"j" if g.joined else "s"}{i}(way: int, v: &[int], p: &mut [int], q: &mut int, r: &int, t: &str, u: &mut str, vs: &[str]){" -> " + ret if ret else ""} {{\n    ' + '\n    '.join(l) + '\n}\n', ret
def call(i, e, which, way):
    x = f'{which}{i}({way}, &v, &mut p, &mut q, &r, "t", &mut u, &vs)'
    return '{ let v = [101, 102]; let mut p = [103, 104]; let mut q = 105; let r = 106; let mut u = long(107); let vs = [long(108)]; ' + (f'print({x})' if e else x) + '; print(p, q, u) }'
def main(ids, e, only=''):
    if only: return 'fn main() {\n' + ''.join(call(i, e[i], only, '0') + '\n' for i in ids) + '}\n'
    return 'fn main() {\n' + ''.join(f'for way in 0..3 {{ for joined in [true, false] {{ print("@{i}", way, joined); if joined {{ {call(i, e[i], "j", "way")} }} else {{ {call(i, e[i], "s", "way")} }} }} }}\n' for i in ids) + 'print("@end")\n}\n'

frame.HEAD, frame.Gen, frame.main = HEAD, Gen, main
if __name__ == '__main__': frame.tests()
