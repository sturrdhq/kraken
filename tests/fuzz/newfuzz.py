"""Random programs with a new value that holds a borrow, in any place where a value can stand. A pointer is read out of it, and somewhere
on the way what it was borrowed from is changed.

    let mut a = str("one")
    when &made(&a) {        // a new value without a name, and `p` leads to the text of `a`
        Has(p) { a = str("new"); print(p) }
        Nil { }
    }

The value has up to three layers around the pointer: a struct, a list, an optional, an enum, a map, or a struct that closes itself.
The program goes through them one by one. Each step is an expression around the last one (a field, an index, a method, an `else`, a
`when` with a value, a function), or it opens a `when`, a `for` or a block and goes on in there with a new name. The change comes after
any of the steps: as a statement, as a later argument, item or field of the same expression, or at the end, when the pointer was kept in
a variable, a list, a map or a field outside.

Each choice gives a wrong program, which the compiler has to refuse, and two safe ones that it has to accept:
- beside: the same, but the change is made to another value.
- before: the change is made before the value is made.

Usage: newfuzz.py <kraken> <out> <seed> <count> [-v] [-s], with 40 choices for each of `count`. `-v` shows why safe programs were refused.
`-s` makes each wrong program that was accepted as small as it can, and shows each form once."""
import random, re
from forfuzz import main

SHARED = '''struct Sx[T] {
    v: T

    fn look(&self) -> &T { return &self.v }
    fn take(self) -> T { return self.v }
    fn with(self, n: int) -> T { return self.v }
}
struct Cx[T] {
    v: T
    text: &str

    fn look(&self) -> &T { return &self.v }

    auto fn close(self) { print("closed", self.text) }
}
struct Two[T] { v: T, w: int }
struct At {
    t: &str

    fn text(&self) -> &str from self.t { return self.t }
    fn show(&self, n: int) { print("<", self.t) }
}
struct Edit {
    t: &mut str

    fn text(&self) -> &str { return &*self.t }
}
enum Ex[T] {
    Has(v: T)
    Nil
}
struct Shut {
    text: &mut str

    auto fn close(self) { self.text.push_str(more()) }
}
fn more() -> &str { return " and more text, so that all of it needs another place on the heap" }
fn yes() -> bool { return true }
fn change(t: &mut str) -> int { *t = f"another text that goes to the heap {t.len()}"; return 1 }
fn same[T](x: T) -> T from x { return x }
fn keep[T](x: T, n: int) -> T from x { return x }
fn late[T](n: int, x: T) -> T from x { return x }
fn may[T](x: T) -> T? from x { return x }
fn try_it[T](x: T) -> T from x fails int { return x }
fn show(t: &str, n: int) { print("<", t) }
'''
# The layers: the type of one, and a new value of it. V is what is in it.
LAYERS = {
    'struct': ('Sx[V]', 'Sx(v: V)'),
    'closes': ('Cx[V]', 'Cx(v: V, text: P)'),
    'list': ('[V]', '[V]'),
    'optional': ('(V)?', 'may(V)'),
    'enum': ('Ex[V]', 'Ex.Has(V)'),
    'map': ('[int: V]', '[1: V]'),
}
# The steps through a layer. E is the value so far. It is either `new`, a value without a name or a variable that owns it, or it is a
# `pointer`. Each step says what it needs and gives. With a `{` at its end, it opens a block, and X is the name of the value in there.
STEPS = {
    'struct': [('new', 'E.v', 'new'), ('new', 'E.take()', 'new'), ('new', '(&E.v)', 'pointer'), ('any', 'E.look()', 'pointer'), ('pointer', '(&E.v)', 'pointer')],
    'closes': [('new', '(&E.v)', 'pointer'), ('any', 'E.look()', 'pointer'), ('pointer', '(&E.v)', 'pointer')],
    'list': [('any', '(&E[0])', 'pointer'), ('no name', '(E.pop() else { return })', 'new'), ('any', 'for X in E {', 'pointer'), ('new', 'for X in &E {', 'pointer'),
             ('any', 'for X in E[..] {', 'pointer'), ('any', '(&E[..][0])', 'pointer')],
    'optional': [('any', '(E else { return })', None), ('new', '((&E) else { return })', 'pointer'), ('any', 'let X = E else { return }; if yes() {', None)],
    'enum': [('any', 'when E { Nil { } Has(X) {', None), ('new', 'when &E { Nil { } Has(X) {', 'pointer'), 
             ('any', '(when E { Nil { return } Has(X) { X } })', None), ('new', '(when &E { Nil { return } Has(X) { X } })', 'pointer')],
    'map': [('any', '(&E[1])', 'pointer'), ('any', 'for _, X in E {', 'pointer'), ('new', 'for _, X in &E {', 'pointer'), ('no name', '(E.remove(1) else { return })', 'new')],
}
# These change nothing about the value.
WRAPS = ['same(E)', 'same({ let q = E; q })', '(if yes() { E } else { E })', '(yes() ? E : E)', 'Two(v: E, w: 1).v', '([E].pop() else { return })', '(may(E) else { return })',
         '(try_it(E) else { return })', '(when Ex.Has(E) { Has(q) { q } Nil { return } })', '{ let X = E; {', 'if yes() { let X = E; {']
# The change after the value was made, in the same expression. C is the change, and I the change as an `int`.
LATE = ['keep(E, I)', 'Sx(v: E).with(I)', 'Two(v: E, w: I).v', 'same({ let q = E; C; q })', '(when Ex.Has(E) { Has(q) { C; q } Nil { return } })', 'keep(x: E, n: I)',
        'same({ let q = E; if yes() { C }; q })', 'same({ let q = E; for _ in 0..2 { C }; q })', 'keep(E, { let y = 1; C; y })']
CHANGES = ['L = str("a new text that goes to the heap")', 'L = str("")', 'O.push_str(more())', 'let q9 = M; q9.push_str(more())', 'if true { let _c = Shut(text: M) }',
           'if true { let _old = replace(M, str("a new text that goes to the heap")) }', 'let _ = change(M)', 'let _ = change(M)']
# Where the text is: what makes it, and then the text, a pointer to it, a `&mut` to it, and what gets a new value.
PLACES = {
    'variable': ('let mut a = V', ('a', '&a', '&mut a', 'a')),
    'field': ('let mut a = Sx(v: V)', ('a.v', '&a.v', '&mut a.v', 'a.v')),
    'item': ('let mut a = [V, str("b")]', ('a[0]', '&a[0]', '&mut a[0]', 'a[0]')),
    'map item': ('let mut a = [5: V]', ('a[5]', '&a[5]', '&mut a[5]', 'a[5]')),
    'pointer': ('let mut a0 = V; let a = &mut a0', ('a', '&*a', '&mut *a', '*a')),
    'field of a pointer': ('let mut a0 = Sx(v: V); let a = &mut a0', ('a.v', '&a.v', '&mut a.v', 'a.v')),
}
OTHER = ('z', '&z', '&mut z', 'z')
# Where the pointer is kept until the end: what makes the place, the store of K, and what reads it.
KEPT = {
    'variable': ('let mut k: &str = "none"', 'k = K', 'k'),
    'list': ('let mut k: [&str] = []', 'k.push(K)', 'k[0]'),
    'item': ('let mut k: [&str] = ["none"]', 'k[0] = K', 'k[0]'),
    'map': ('let mut k: [int: &str] = [:]', 'k[1] = K', 'k[1]'),
    'field': ('let mut k = Sx(v: "none")', 'k.v = K', 'k.v'),
    'optional': ('let mut k: &str? = none', 'k = K', '(k else { return })'),
    'pointer': ('let mut k0: &str = "none"; let k = &mut k0', '*k = K', '*k'),
}
# What reads the pointer K at once, and after the change.
TEXT = 'the first text that goes to the heap'
READS = ['let k = K; C; print("<", k)', 'show(K, I)', 'print("<", keep(K, I))', 'let k = [K, "x"]; C; print("<", k[0])', 'let k = Sx(v: K); C; print("<", k.v)',
         'let k = Two(v: K, w: I); print("<", k.v)', 'let k = [K: I]; for y in k { print("<", y) }', 'At(t: K).show(I)', 'if K != f"{(I)}" { print("<", "' + TEXT + '") }']


def pick(r):
    layers = r.choices(list(LAYERS), [3, 1, 3, 2, 3, 2], k=r.choice([1, 1, 2, 2, 3])); c = {'layers': layers, 'core': r.choice(['&str', '&str', 'At', 'At', 'Edit']), 'place': r.choice(list(PLACES)), 'change': r.choice(CHANGES)}
    if c['core'] == 'Edit': layers[:] = ['struct' if l == 'closes' else l for l in layers]   # there is only one `&mut`
    # A function that makes it, or all of it in the program itself.
    c['made'] = r.choice(['function', 'here', 'method'])
    # `state` is what comes after each step: is it a pointer, and does it have a name? A pointer without one leads into a new value that is
    # gone at the end of the statement, so no variable can keep it. `twice` is a pointer to a `&str`.
    steps = []; of = []; pointer = named = twice = False; states = [(pointer, named)]; short = lambda s: 'let ' in s or 'q }' in s or 'if ' in s
    for at, l in enumerate(layers):
        # An `else` on something that can fail and is an optional too would have two meanings.
        for w in r.choices([w for w in WRAPS if l != 'optional' or 'try_it' not in w], k=r.choice([0, 0, 0, 1, 1, 2])):
            if pointer and not named and short(w): continue
            steps.append(w); of.append((at, True)); named = named and pointer or w.endswith('{'); states.append((pointer, named))
        _, s, gives = r.choice([s for s in STEPS[l] if not (s[0] == 'new' and pointer or s[0] == 'pointer' and not pointer or s[0] == 'no name' and (pointer or named) or pointer and not named and short(s[1]))])
        if gives: pointer = gives == 'pointer'
        twice = s.startswith('(&') and ' else ' not in s or s.endswith('.look()'); named = named and pointer or s.endswith('{'); steps.append(s); of.append((at, False)); states.append((pointer, named))
    c['steps'] = steps; c['of'] = of; c['pointer'] = pointer
    # The change comes after one of the steps (0 is right after the value was made), when the pointer is read, at the end, when it is kept, or
    # after the pointer was read for the last time, when the value may still be there and read the text once more as it closes.
    c['when'] = r.choice(['step'] * 2 * len(steps) + ['read', 'kept', 'kept', 'end']); c['step'] = r.randrange(len(steps)) if c['when'] == 'step' else None
    c['late'] = r.choice([l for l in LATE if c['step'] is None or states[c['step']] != (True, False) or not short(l)]); c['read'] = r.choice(READS); c['kept'] = r.choice(list(KEPT))
    c['get'] = 'E.text()' if c['core'] == 'Edit' else r.choice(['E.t', 'E.t', 'E.text()']) if c['core'] == 'At' else '(*E)' if twice else 'E'
    return c


def program(c, kind, i):
    V = lambda t, l: re.sub(r'\bV\b', lambda _: t, l); T = c['core']; e = {'&str': 'P', 'At': 'At(t: P)', 'Edit': 'Edit(t: P)'}[T]
    for l in reversed(c['layers']): T = V(T, LAYERS[l][0]); e = V(e, LAYERS[l][1])
    make, here = PLACES[c['place']]; place = here if kind == 'wrong' else OTHER; fill = lambda t, p: re.sub(r'\b[OPML]\b', lambda m: p['OPML'.index(m[0])], t)
    C = fill(c['change'], place); I = 'change(%s)' % place[2] if 'change' in c['change'] else f'{{ {C}; 1 }}'
    if kind == 'before': before, C, I = [fill(c['change'], here), here[3] + f' = str("{TEXT}")'], 'm += 1', 'm'
    else: before = []
    put = lambda t, **k: re.sub(r'\b[EXCIK]\b', lambda m: k.get(m[0], m[0]), t)
    top = ''; T0 = c['core']; PT, SELF = ('&mut str', 'self') if T0 == 'Edit' else ('&str', '&self')
    if T0 == 'Edit': here = (here[0], here[2], here[2], here[3])   # it holds a `&mut` to the text
    if c['made'] == 'function': top = f'fn made(p: {PT}) -> {T} {{ return {e.replace("P", "p")} }}\n'; e = f'made({here[1]})'
    elif c['made'] == 'method': top = f'struct Maker {{\n    p: {PT}\n\n    fn made({SELF}) -> {T} from self.p {{ return {e.replace("P", "self.p")} }}\n}}\n'; e = f'Maker(p: {here[1]}).made()'
    else: e = fill(e, here)
    lines = ['let mut m = 0', V(f'str("{TEXT}")', make), 'let mut z = str("another text that goes to the heap")', *before]; kept, store, read = KEPT[c['kept']]
    if c['when'] == 'kept': lines.append(kept)
    ends = []; name = None
    def late():
        nonlocal e
        if e == name: lines.append(C)
        else: e = put(c['late'], E=e, C=C, I=I)
    if c['when'] == 'step' and c['step'] == 0: late()
    for k, s in enumerate(c['steps']):
        if s.endswith('{'): name = f'x{k}'; lines.append(put(s, E=e, X=name)); ends.append(' }' * (s.count('{') - s.count('}'))); e = name
        else: e = put(s, E=e, X='x')
        if c['when'] == 'step' and c['step'] == k + 1: late()
    e = put(c['get'], E=e)
    if c['when'] in ('step', 'end'): lines.append(f'print("<", {e})'); lines += [C] * (c['when'] == 'end')
    elif c['when'] == 'read': lines.append(put(c['read'], K=e, C=C, I=I))
    else: lines.append(put(store, K=e))
    lines += ends[::-1]
    if c['when'] == 'kept': lines += [C, f'print("<", {read})']
    lines.append('print("m", m, z)'); text = top + 'fn go() {\n' + ''.join(f'    {l.strip()}\n' for l in lines) + '}\n'
    return re.sub(r'\b(go|made|Maker)\b', rf'\1_{i}', text)


def fits(out):
    seen = [l[2:] for l in out.splitlines() if l.startswith('< ')]
    return '' if seen == [TEXT] else f'it printed {seen}'
def programs(c):
    # What is read through a pointer into the new value can't be kept for longer than the pointer, although the text would still be there.
    sure = c['when'] in ('step', 'end') or not c['pointer'] and c['core'] != 'Edit'
    # An `else` on a field gives a pointer into the value, so the value needs a name.
    sure = sure and not re.search(r'\.v\)* else ', program(c, 'beside', 0))
    # With the change at the end, the program can be right. Then it only has to run without a problem.
    return lambda i: program(c, 'wrong', i), [(k, lambda i, k=k: program(c, k, i), sure, fits) for k in ('beside', 'before')], c['when'] != 'end'
def smaller(c):
    """The same choice with one thing less, or with one part that is simpler."""
    def without(gone, **more):
        left = [k for k in range(len(c['steps'])) if k not in gone]; step = c['step'] and sum(k < c['step'] for k in left)
        return {**c, 'steps': [c['steps'][k] for k in left], 'of': [c['of'][k] for k in left], 'step': step, **more}
    for k, (_, is_wrap) in enumerate(c['of']):
        if is_wrap: yield without([k])
    for l in range(len(c['layers'])):
        if len(c['layers']) == 1: break
        d = without([k for k, (at, _) in enumerate(c['of']) if at == l], layers=c['layers'][:l] + c['layers'][l + 1:]); d['of'] = [(at - (at > l), w) for at, w in d['of']]
        yield d
        yield from ({**d, 'get': g} for g in ('E', '(*E)') if d['core'] == '&str' and g != d['get'])
    yield from ({**c, 'core': '&str', 'get': g} for g in ('E', '(*E)') if c['core'] == 'At')
    for part, simple in (('place', 'variable'), ('change', CHANGES[0]), ('made', 'here'), ('kept', 'variable'), ('read', READS[0]), ('late', LATE[0])):
        if c[part] != simple: yield {**c, part: simple}


if __name__ == '__main__': main(SHARED, pick, programs, smaller)
