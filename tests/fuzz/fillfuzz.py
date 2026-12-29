"""Finds programs that `kraken check` accepts and that `kraken build` can't build, because clang refuses the C code.

Each function uses one generic type or function of the library or of the language, such as `Deque`, `Shared`, `sort_by`, `spawn2`,
`replace` or a list, with random types filled in: numbers, texts, lists, arrays, maps, optionals, structs, enums, function values,
pointers, types that contain themselves, and other generic types of the library. It knows what most of the answers have to be.

Lines that the checker refuses are left out. What is left is tested in two ways:
- Each function is a program of its own, which clang has to accept without a warning. This finds the most: in a larger
  program, a missing definition in C can come from another function.
- All functions together are one program. It is built once with memory checks and once with `kraken build`. Both have to run,
  give the right answers, and print the same.

Usage: fillfuzz.py <kraken> <out> <seed> <count> [-v] [-1], with 40 functions for each of `count`. `-v` shows why lines were refused.
`-1` leaves out the large programs."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from ask import ask, run, QUIET
from jobs import JOBS

HERE = os.path.dirname(os.path.abspath(__file__))
# The warnings that `kraken build` asks for. The C code has none, so a new one counts as a mistake too.
# Only `x == x` in the program itself can lead to one.
FLAGS = ['-std=c11', '-fwrapv', '-fexceptions', '-Wall', '-Wextra', '-Werror', '-Wno-tautological-compare']
MODULES = [
    ('std/collections', ['BTreeMap', 'BTreeIter', 'Deque', 'DequeIter', 'Entry', 'Handle', 'Pool', 'PoolIter', 'Set', 'binary_search', 'is_sorted', 'sort', 'sort_by']),
    ('std/sync', ['Channel', 'Mutex', 'NotReceived', 'NotSent', 'Receiver', 'Sender', 'Shared']),
    ('std/http', ['Match', 'Method', 'Request', 'Response', 'Router', 'ServerWith', 'Status']),
    ('std/net', ['TcpListener', 'TcpStream', 'UnixStream', 'WakeReason']),
    ('std/tls', ['TlsStream']),
]
# These are only there if a function uses them.
HELPERS = {
    'same': 'fn same[T](a: &T, b: &T) -> bool { return *a == *b }',
    'keep': 'fn keep[T](x: T) -> T { return x }',
    'never': 'fn never[T](_a: &T, _b: &T) -> bool { return false }',
    'tried': 'fn tried[T](s: &Sender[T], x: T) -> NotSent[T]? {\n    s.try_send(x) else no { return no }\n    return none\n}',
    'waited': 'fn waited[T](s: &Sender[T], x: T, limit: int) -> NotSent[T]? {\n    s.send_timeout(x, limit) else no { return no }\n    return none\n}',
    'back': 'fn back[T](s: &Sender[T], x: T) -> T? {\n    s.try_send(x) else no { return no.value() }\n    return none\n}',
    'came': 'fn came[T](r: &Receiver[T]) -> NotReceived? {\n    r.try_recv() else no { return no }\n    return none\n}',
    'came_in': 'fn came_in[T](r: &Receiver[T], limit: int) -> NotReceived? {\n    r.recv_timeout(limit) else no { return no }\n    return none\n}',
    'wrong': 'fn wrong(place: int) { print("WRONG", place) }',
}


class Ty:
    """A type. `make(f, k)` gives an expression for value number `k`, and adds the lines it needs to the function `f`. `of` has the types
    that are inside it. `by_place` is true if `==` compares addresses somewhere in it, so two values with the same number can differ.
    `raw` is true if `print` shows an address."""
    def __init__(t, text, make, *of, card=99, by_place=False, raw=False):
        t.text, t.make, t.card, t.by_place, t.raw = text, make, card, by_place or raw or any(x.by_place for x in of), raw or any(x.raw for x in of)
    @property
    def opt(t): return f'({t.text})?' if t.text[0] == '&' or t.text.startswith('fn') or t.text[-1] == '?' else t.text + '?'
    @property
    def held(t): return f'({t.text})' if t.text[-1] == '?' or t.text.startswith('fn') else t.text   # after a `&`


INTS = ['i8', 'u8', 'i16', 'u16', 'i32', 'u32', 'int', 'u64', 'i128', 'u128', 'isize', 'usize']
def number(n): return Ty(n, lambda f, k: f'{k}' if n == 'int' else f'{k}{n}')
NUMBERS = [number(n) for n in INTS]
FLOAT, F32 = Ty('float', lambda f, k: f'{k}.5'), Ty('f32', lambda f, k: f'{k}.5f32')
BOOL, CHAR = Ty('bool', lambda f, k: 'true' if k % 2 else 'false', card=2), Ty('char', lambda f, k: f"'{chr(97 + k % 26)}'", card=26)
STR, TEXT = Ty('str', lambda f, k: f'str("s{k:02}")'), Ty('&str', lambda f, k: f'"s{k:02}"')
SIMPLE = {'int': [number('int')], 'number': NUMBERS, 'float': [FLOAT, F32], 'bool': [BOOL], 'char': [CHAR], 'str': [STR], '&str': [TEXT]}
LIB = ['Deque', 'Set', 'BTreeMap', 'Pool', 'Channel', 'Sender', 'Receiver', 'NotSent', 'Mutex', 'Shared', 'Handle', 'Router', 'DequeIter', 'Match']   # the last two have pointers
HANDLE = Ty('Handle', lambda f, k: f.handle())


def not_sent(t, why): return Ty(f'NotSent[{t.text}]', lambda f, k: f'NotSent[{t.text}].{why}(value: {t.make(f, k)})', t)

class Group:
    """Some lines of a function. If one of them is refused, all of them go, and with a `step` also everything after it."""
    def __init__(g, step): g.step, g.lines, g.tops = step, [], []


class Fn:
    """The function `go<i>` and what comes with it: `tops` are the types and functions that it needs."""
    def __init__(f, r, i, first):
        f.r, f.i, f.first, f.count, f.tops, f.groups = r, i, first, 0, [], [Group(True)]
        f.lines = f.groups[0].lines; f.solo = False
    def name(f, start): f.count += 1; return f'{start}{f.i}_{f.count}'
    def var(f): f.count += 1; return f'v{f.count}'
    def add(f, line): f.lines.append(line)
    def let(f, ty, value, mut=False): v = f.var(); f.add(f'let {"mut " if mut else ""}{v}: {ty} = {value}'); return v
    def step(f): f.groups.append(Group(True)); f.lines = f.groups[-1].lines
    def look(f): f.groups.append(Group(False)); f.lines = f.groups[-1].lines
    def top(f, text): (f.tops if len(f.groups) == 1 else f.groups[-1].tops).append(text)
    def inside(f, start, make, end):
        """A function of its own. `make` adds its lines."""
        old, f.lines = f.lines, []; make(); body, f.lines = f.lines, old
        f.top(start + ' {\n' + ''.join(f'    {l}\n' for l in body) + (f'    {end()}\n' if end else '') + '}')

    def val(f, t, k):
        """An expression for value `k` of type `t`, sometimes in a variable first."""
        return t.make(f, k) if f.r.random() < .3 else f.let(t.text, t.make(f, k))
    def handle(f):
        p = f.let('Pool[int]', 'Pool.new()', True); return f'{p}.insert(1)'

    # What to do with a value.
    def use(f, e, t, k, ref=False):
        """Uses the expression `e`, which is value `k` of type `t` or a pointer to it. `k` is None if it can be any value."""
        way = f.r.choice(['drop', 'under', 'print', 'let', 'copy', 'keep'] + ['same', 'inline'] * 2 * (k is not None and not t.by_place) + ['shown'] * 2 * (k is not None and not t.raw)); f.look()
        if way == 'drop': f.add(e)
        elif way == 'under': f.add(f'let _ = {e}')
        elif way == 'print': f.add(f'print({e})')
        elif way == 'let': f.let(('&' if ref else '') + (t.held if ref else t.text), e)
        elif way == 'copy': f.add(f'let {f.var()} = {e}.copy()')
        elif way == 'keep': f.add(f'let {f.var()} = keep({e})')
        else:
            want, got = f.let(t.text, t.make(f, k)), f.var(); f.add(f'let {got} = {e}')
            if way == 'shown': f.add('print("=")'); f.add(f'print({got})'); f.add(f'print({want})'); return   # `parts_of` compares the two lines
            f.add(f'if !same({"" if ref else "&"}{got}, &{want}) {{ wrong({f.i}) }}' if way == 'same' else f'if {"*" if ref else ""}{got} != {want} {{ wrong({f.i}) }}')
    def use_opt(f, e, t, k, ref=''):
        """The same for an optional. It has to be `none` if `k` is None. `ref` is '&' or '&mut ' if it has a pointer in it."""
        way = f.r.choice(['drop', 'under', 'print', 'let', 'some', 'some', 'none', 'when', 'else', 'else']); f.look()
        if way == 'drop': f.add(e)
        elif way == 'under': f.add(f'let _ = {e}')
        elif way == 'print': f.add(f'print({e})')
        elif way == 'let': f.let(f'({ref}{t.held})?' if ref else t.opt, e)
        elif way == 'some': f.add(f'if {e}.is_some() {{ {"wrong" if k is None else "print"}({f.i}) }}')
        elif way == 'none': f.add(f'if {e}.is_none() {{ {"print" if k is None else "wrong"}({f.i}) }}')
        elif way == 'when': a, b = ('print', 'wrong')[::1 if k is None else -1]; f.add(f'when {e} {{ none {{ {a}({f.i}) }} _ {{ {b}({f.i}) }} }}')
        elif k is None: f.add(f'if {e}.is_some() {{ wrong({f.i}) }}')
        else:
            v = f.var(); f.add(f'let {v} = {e} else {{ wrong({f.i}); return }}')
            if f.r.random() < .6: f.use(v, t, k, bool(ref))
    def is_len(f, e, n): f.look(); f.add(f'if {e}.len() != {n} {{ wrong({f.i}) }}')
    def same_whole(f, x, empty):
        """`==`, `copy` and `print` on the whole thing."""
        way = f.r.choice(['copy', 'equal', 'print', 'both']); f.look()
        if way == 'print': f.add(f'print({x})')
        elif way == 'copy': f.add(f'let {f.var()} = {x}.copy()')
        elif way == 'equal': f.add(f'if {x} != {x} {{ wrong({f.i}) }}')
        else: v = f.var(); f.add(f'let {v} = {x}.copy()'); f.add(f'if {v} != {x} {{ wrong({f.i}) }}')

    # Types.
    def simple(f): return f.r.choice([number('int')] * 3 + NUMBERS + [FLOAT, F32, BOOL, CHAR] + [STR] * 4 + [TEXT] * 2)
    def key(f): return f.r.choice(SIMPLE[f.first]) if f.first else f.r.choice([number('int'), STR, STR, TEXT, BOOL, CHAR] + NUMBERS)
    def ordered(f): return f.r.choice(SIMPLE[f.first]) if f.first else f.r.choice([number('int'), STR, STR, TEXT, CHAR, FLOAT, F32] + NUMBERS)
    def ty(f, deep=None, owned=False):
        if f.first:   # the type that this function is there to test
            k, f.first = f.first, None; d = f.r.choice([0, 0, 1, 1, 2])
            if k in SIMPLE: return f.r.choice(SIMPLE[k])
            return f.ty_lib(d, owned, k) if k in LIB else f.ty_ref(d, owned, k) if k[0] == '&' else getattr(f, 'ty_' + k)(d, owned)
        if deep is None: deep = f.r.choice([0, 1, 1, 2, 2, 3])
        if deep <= 0: t = f.simple(); return STR if owned and t is TEXT else t
        kind = f.r.choice(['list'] * 3 + ['array'] * 2 + ['map', 'opt', 'opt', 'struct', 'struct', 'struct', 'enum', 'enum', 'self', 'boxed', 'generic', 'generic', 'fn', 'lib', 'lib', 'lib'] + ['ref'] * 3 * (not owned))
        return getattr(f, 'ty_' + kind)(deep - 1, owned)
    def ty_list(f, d, owned):
        t = f.ty(d, owned); n = f.r.choice([0, 1, 2, 2, 3])
        return Ty(f'[{t.text}]', lambda f, k: '[' + ', '.join(t.make(f, k + j) for j in range(n)) + ']', t)
    def ty_array(f, d, owned):
        t = f.ty(d, owned); n = f.r.choice([0, 1, 2, 3, 3, 5])
        return Ty(f'[{t.text}; {n}]', lambda f, k: '[' + ', '.join(t.make(f, k + j) for j in range(n)) + ']', t)
    def ty_map(f, d, owned):
        a, t = f.key(), f.ty(d, owned); a = STR if owned and a is TEXT else a; n = f.r.choice([0, 1, 1])
        return Ty(f'[{a.text}: {t.text}]', lambda f, k: f'[{a.make(f, k)}: {t.make(f, k)}]' if n else '[:]', t)
    def ty_opt(f, d, owned):
        t = f.ty(d, owned); return Ty(t.opt, lambda f, k: 'none' if k % 4 == 3 else t.make(f, k), t)
    def ty_ref(f, d, owned, way=None):
        t = f.ty(d); way = way or f.r.choice(['&', '&', '&mut '])
        def make(f, k):
            v = f.let(t.text, t.make(f, k), way != '&')
            return f'{way}{v}' if t.text[0] != '[' or ';' in t.text or ':' in t.text or way != '&' or f.r.random() < .7 else f'{v}[..]'
        by_place = t is not STR and (t.text[0] != '[' or ';' in t.text or ':' in t.text) or way != '&'
        return Ty(way + t.held, make, t, by_place=by_place)
    def ty_view(f, d, owned):
        """A pointer to a list. In C, it is a struct with the address and the length."""
        t = f.ty_list(d, owned)
        return Ty('&' + t.text, lambda f, k: f'&{f.let(t.text, t.make(f, k))}', t)
    def ty_struct(f, d, owned):
        n = f.name(f.r.choice(['It', 'It', 'S_', 'L_a__b', 'O_str', 'int'])); fields = [f.ty(d, owned) for _ in range(f.r.choice([0, 1, 1, 2, 3]))]
        names = f.r.sample(['a', 'len', 'data', 'val', 'int', 'double', 'static', 'x', 'is_some', 'tag'], len(fields))
        more = f.r.choice([''] * 4 + ['close', 'equals', 'method']); body = [f'{x}: {t.text}' for x, t in zip(names, fields)]
        if more == 'close': body.append(f'auto fn close(self) {{ }}')
        if more == 'equals': body.append(f'fn equals(&self, other: &{n}) -> bool {{ return true }}')
        if more == 'method': body.append(f'fn me(&self) -> &{n} {{ return self }}')
        f.top(f'struct {n} {{\n' + ''.join(f'    {b}\n' for b in body) + '}')
        return Ty(n, lambda f, k: f'{n}(' + ', '.join(f'{x}: {t.make(f, k + j)}' for j, (x, t) in enumerate(zip(names, fields))) + ')', *fields)
    def ty_enum(f, d, owned):
        n = f.name(f.r.choice(['En', 'En', 'E_', 'R_a__'])); arms = []; of = []
        for j in range(f.r.choice([1, 2, 3, 4])):
            ts = [f.ty(d, owned) for _ in range(f.r.choice([0, 0, 1, 1, 2]))]; named = f.r.random() < .3
            of += ts; arms.append((f'{f.r.choice(["A", "None", "Some", "NULL", "true_"])}{j}', ts, named))
        f.top(f'enum {n} {{\n' + ''.join(f'    {a}' + (f'({", ".join((f"p{j}: " if named else "") + t.text for j, t in enumerate(ts))})' if ts else '') + '\n' for a, ts, named in arms) + '}')
        def make(f, k):
            a, ts, _ = arms[k % len(arms)]; return f'{n}.{a}' + (f'({", ".join(t.make(f, k + j) for j, t in enumerate(ts))})' if ts else '')
        return Ty(n, make, *of)
    def ty_boxed(f, d, owned):
        """One that contains itself through a `?`. In C, a `T?` of it is a pointer."""
        return f.ty_self(d, owned, f.r.choice(['opt', 'opt', 'opts']))
    def ty_self(f, d, owned, way=None):
        """A struct or an enum that contains itself."""
        n = f.name('Me'); ways = {
            'opt': ('{}?', 'none'), 'list': ('[{}]', '[]'), 'map': ('[int: {}]', '[:]'), 'deque': ('Deque[{}]', 'Deque.new()'), 'pool': ('Pool[{}]', 'Pool.new()'),
            'tree': ('BTreeMap[int, {}]', 'BTreeMap.new()'), 'channel': ('Channel[{}]', 'Channel.new(1)'), 'channel2': ('Channel[{}]?', 'none'), 'sender': ('Sender[{}]?', 'none'), 'receiver': ('[Receiver[{}]]', '[]'), 'not sent': ('NotSent[{}]?', 'none'), 'mutex': ('Mutex[{}]?', 'none'),
            'shared': ('Shared[{}]?', 'none'), 'lists': ('[[{}]?]', '[none]'), 'array': ('[[{}]; 2]', '[[], []]'), 'fn': ('(fn({}) -> {})?', 'none'), 'opts': ('[{}?; 2]', '[none, none]')}
        way = way or f.r.choice(list(ways)); (ty, empty), more, by = ways[way], f.simple(), way == 'channel'; more = STR if more is TEXT else more
        # Some values have another one inside.
        inside = {'opt': '{}', 'list': '[{}]', 'opts': '[{}, none]', 'map': '[1: {}]', 'lists': '[[{}], none]', 'array': '[[], [{}]]'}.get(way)
        if f.r.random() < .5:
            f.top(f'struct {n} {{\n    v: {more.text}\n    up: {ty.format(n, n)}\n}}'); leaf = lambda f, k, up=empty: f'{n}(v: {more.make(f, k)}, up: {up})'
            return Ty(n, lambda f, k: leaf(f, k, inside.format(leaf(f, k + 1))) if inside and k % 3 == 1 else leaf(f, k), raw=by)
        f.top(f'enum {n} {{\n    Up({ty.format(n, n)})\n    Leaf({more.text})\n}}'); leaf = lambda f, k: f'{n}.Leaf({more.make(f, k)})'
        return Ty(n, lambda f, k: leaf(f, k) if k % 2 else f'{n}.Up({inside.format(leaf(f, k)) if inside and k % 4 == 0 else empty})', raw=by)
    def ty_generic(f, d, owned):
        """A generic type of the program itself."""
        a, b = f.ty(d, owned), f.ty(d, owned); way = f.r.choice(['Pair', 'Either', 'Maybe', 'Many']); n = f.name(way)
        if way == 'Pair': f.top(f'struct {n}[A, B] {{\n    a: A\n    b: B\n}}'); return Ty(f'{n}[{a.text}, {b.text}]', lambda f, k: f'{n}(a: {a.make(f, k)}, b: {b.make(f, k)})', a, b)
        if way == 'Either': f.top(f'enum {n}[A, B] {{\n    L(A)\n    R(B)\n}}'); return Ty(f'{n}[{a.text}, {b.text}]', lambda f, k: f'{n}.R({b.make(f, k)})' if k % 2 else f'{n}.L({a.make(f, k)})', a, b)
        if way == 'Maybe': f.top(f'struct {n}[T] {{\n    v: T?\n}}'); return Ty(f'{n}[{a.text}]', lambda f, k: f'{n}(v: {a.make(f, k)})', a)
        f.top(f'struct {n}[T] {{\n    v: [T]\n    w: [T; 2]\n}}'); return Ty(f'{n}[{a.text}]', lambda f, k: f'{n}(v: [], w: [{a.make(f, k)}, {a.make(f, k + 1)}])', a)
    def ty_fn(f, d, owned):
        a, b = f.ty(d, owned=True), f.ty(d, owned=True); n = f.name('give'); way = f.r.choice(['give', 'same', 'void', 'fails'])
        if way == 'same': f.top(f'fn {n}(x: {a.text}) -> {a.text} {{ return x }}'); return Ty(f'fn({a.text}) -> {a.text}', lambda f, k: n)
        if way == 'void': f.top(f'fn {n}(_x: {a.text}, _y: &{b.held}) {{ }}'); return Ty(f'fn({a.text}, &{b.held})', lambda f, k: n)
        e = f' fails {f.ty(0, owned=True).text}' if way == 'fails' else ''; end = []
        f.inside(f'fn {n}(_x: {a.text}) -> {b.text}{e}', lambda: end.append(b.make(f, 1)), lambda: f'return {end[0]}')
        return Ty(f'fn({a.text}) -> {b.text}{e}', lambda f, k: n)
    def ty_lib(f, d, owned, way=None):
        way = way or f.r.choice(LIB[:-2] if owned else LIB)
        if way == 'Handle': return HANDLE
        if way == 'Set':
            t = f.key(); t = STR if owned and t is TEXT else t
            return Ty(f'Set[{t.text}]', lambda f, k: f'Set[{t.text}].of(&{f.let(f"[{t.text}]", f"[{t.make(f, k)}]")})')
        t = f.ty(d, owned or way in ('Channel', 'Sender', 'Receiver', 'Mutex', 'Shared')); full = f.r.random() < .7
        if way == 'BTreeMap': a = f.ordered(); a = STR if owned and a is TEXT else a; return Ty(f'BTreeMap[{a.text}, {t.text}]', lambda f, k: f.filled(f'BTreeMap[{a.text}, {t.text}]', 'insert', (a, k), (t, k), full=full), t)
        if way == 'Deque': return Ty(f'Deque[{t.text}]', lambda f, k: f.filled(f'Deque[{t.text}]', 'push_back', (t, k), full=full), t)
        if way == 'Pool': return Ty(f'Pool[{t.text}]', lambda f, k: f.filled(f'Pool[{t.text}]', 'insert', (t, k), full=full), t)
        if way == 'Channel': return Ty(f'Channel[{t.text}]', lambda f, k: f.filled(f'Channel[{t.text}]', 'sender.send', (t, k), new='2', full=full), raw=True)
        if way in ('Sender', 'Receiver'): return Ty(f'{way}[{t.text}]', lambda f, k: f.filled(f'Channel[{t.text}]', 'sender.send', (t, k), new='2', full=full) + '.' + way.lower(), raw=True)
        if way == 'NotSent': return not_sent(t, f.r.choice(['Full', 'TimedOut', 'NoReceiver']))
        if way == 'DequeIter': return Ty(f'DequeIter[{t.text}]', lambda f, k: f.filled(f'Deque[{t.text}]', 'push_back', (t, k), full=full) + '.iter()', by_place=True)
        if way == 'Router': return Ty(f'Router[{t.text}]', lambda f, k: 'Router.new()', t)
        if way == 'Match': return Ty(f'Match[{t.text}]', lambda f, k: 'Match.NotFound')
        return Ty(f'{way}[{t.text}]', lambda f, k: f'{way}[{t.text}].new({t.make(f, k)})', raw=True)
    def filled(f, ty, add, *values, new='', full):
        """A new `Deque` or something like it, with one item if it is `full`."""
        v = f.let(ty, f'{ty}.new({new})', True)
        if full: f.add(f'{v}.{add}({", ".join(t.make(f, k) for t, k in values)})')
        return v


# The uses. Each of them fills in one function.
def use_deque(f):
    t = f.ty(); q = f.let(f'Deque[{t.text}]', 'Deque.new()', True); m = []; k = 0
    for _ in range(f.r.randrange(5, 14)):
        way = f.r.choice(['back', 'back', 'front', 'pops', 'see', 'see', 'see', 'mut', 'iter', 'whole', 'len', 'clear']); r = f.r
        if way in ('back', 'front'):
            f.step(); f.add(f'{q}.push_{way}({f.val(t, k)})'); m.insert(len(m) if way == 'back' else 0, k); k += 1
        elif way == 'pops':
            front = r.random() < .5; x = m.pop(0 if front else -1) if m else None; end = 'front' if front else 'back'
            # The step itself can't be refused, so the model stays right.
            f.step(); v = f.var(); f.add(f'let {v} = {q}.pop_{end}()'); f.use_opt(v, t, x)
        elif way == 'see':
            i = r.randrange(4); e, x = r.choice([('front()', m[0] if m else None), ('back()', m[-1] if m else None), (f'get({i})', m[i] if i < len(m) else None)])
            f.use_opt(f'{q}.{e}', t, x, '&')
        elif way == 'mut':
            i = r.randrange(4); e, i = r.choice([('front_mut()', 0), ('back_mut()', len(m) - 1), (f'get_mut({i})', i)])
            if 0 <= i < len(m) and r.random() < .5:
                f.step(); new = f.val(t, k); v = f.var(); f.add(f'let {v} = {q}.{e} else {{ wrong({f.i}); return }}'); f.add(f'*{v} = {new}'); m[i] = k; k += 1
            else: f.use_opt(f'{q}.{e}', t, m[i] if 0 <= i < len(m) else None, '&mut ')
        elif way == 'iter': loop(f, f'{q}.iter()', t, len(m))
        elif way == 'whole': f.same_whole(q, not m)
        elif way == 'len': f.is_len(q, len(m))
        elif r.random() < .3: f.step(); f.add(f'{q}.clear()'); m = []

def loop(f, e, t, n):
    """A loop over pointers to `n` values, in any order."""
    way = f.r.choice(['count', 'print', 'keep', 'next']); f.look()
    if way == 'print': f.add(f'for x in {e} {{ print(x) }}')
    elif way == 'next': v = f.var(); f.add(f'let mut {v} = {e}'); f.add(f'if {v}.next().is_some() != {"true" if n else "false"} {{ wrong({f.i}) }}')
    elif way == 'keep': v = f.let(f'[&{t.held}]', '[]', True); f.add(f'for x in {e} {{ {v}.push(x) }}'); f.add(f'if {v}.len() != {n} {{ wrong({f.i}) }}')
    else: v = f.let('int', '0', True); f.add(f'for _ in {e} {{ {v} += 1 }}'); f.add(f'if {v} != {n} {{ wrong({f.i}) }}')

def use_pool(f):
    t = f.ty(); p = f.let(f'Pool[{t.text}]', 'Pool.new()', True); m = {}; gone = []; k = 0
    for _ in range(f.r.randrange(5, 13)):
        way = f.r.choice(['insert', 'insert', 'see', 'see', 'mut', 'remove', 'iter', 'whole', 'len', 'clear']); h = f.r.choice(list(m) + gone + [None])
        if way == 'insert' or h is None and way in ('see', 'mut', 'remove'): f.step(); e = f.val(t, k); h = f.var(); f.add(f'let {h} = {p}.insert({e})'); m[h] = k; k += 1
        elif way == 'see': f.use_opt(f'{p}.get(&{h})', t, m.get(h), '&')
        elif way == 'mut': f.use_opt(f'{p}.get_mut(&{h})', t, m.get(h), '&mut ')
        elif way == 'remove': f.step(); v = f.var(); f.add(f'let {v} = {p}.remove(&{h})'); f.use_opt(v, t, m.pop(h, None)); gone.append(h)
        elif way == 'iter':
            f.look(); v = f.let('int', '0', True); f.add(f'for e in {p}.iter() {{ {v} += 1; {f.r.choice(["print(e.value)", "print(e.handle)", "print(e)", ""])} }}'); f.add(f'if {v} != {len(m)} {{ wrong({f.i}) }}')
        elif way == 'whole': f.same_whole(p, not m)
        elif way == 'len': f.is_len(p, len(m))
        elif f.r.random() < .3: f.step(); f.add(f'{p}.clear()'); gone += m; m = {}

def use_set(f):
    t = f.key(); ty = f'Set[{t.text}]'; m = [set(), set()]; r = f.r
    s = [f.let(ty, 'Set.new()', True), f.let(ty, 'Set.new()', True)]; num = lambda k: k % t.card
    for _ in range(r.randrange(4, 12)):
        i, k = r.randrange(2), r.randrange(6); way = r.choice(['insert'] * 4 + ['remove', 'has', 'has', 'two', 'two', 'ask', 'iter', 'whole', 'len', 'clear']); q = s[i]
        if way in ('insert', 'remove'):
            f.step(); e = f.val(t, k); e = e if way == 'insert' else '&' + (e if e[0] == 'v' else f.let(t.text, e)); v = f.var(); f.add(f'let {v} = {q}.{way}({e})')
            f.look(); f.add(f'if {v} != {"true" if (num(k) in m[i]) == (way == "remove") else "false"} {{ wrong({f.i}) }}'); (m[i].add if way == 'insert' else m[i].discard)(num(k))
        elif way == 'has': f.look(); v = f.let(t.text, t.make(f, k)); f.add(f'if {q}.contains(&{v}) != {"true" if num(k) in m[i] else "false"} {{ wrong({f.i}) }}')
        elif way == 'two':
            op, want = r.choice([('union', m[i] | m[1 - i]), ('intersection', m[i] & m[1 - i]), ('difference', m[i] - m[1 - i])]); f.look(); v = f.var()
            f.add(f'let {v} = {q}.{op}(&{s[1 - i]})'); f.add(f'if {v}.len() != {len(want)} {{ wrong({f.i}) }}')
        elif way == 'ask':
            op, want = r.choice([('is_subset', m[i] <= m[1 - i]), ('same_as', m[i] == m[1 - i])]); f.look(); f.add(f'if {q}.{op}(&{s[1 - i]}) != {"true" if want else "false"} {{ wrong({f.i}) }}')
        elif way == 'iter': loop(f, f'{q}.iter()', t, len(m[i]))
        elif way == 'whole': f.same_whole(q, not m[i])
        elif way == 'len': f.is_len(q, len(m[i]))
        elif r.random() < .3: f.step(); f.add(f'{q}.clear()'); m[i] = set()

def pair(f, key):
    """The types of a key and a value. The first type of the function is one of the two."""
    if f.use_name.endswith('key'): a = key(); return a, f.ty()
    t = f.ty(); return key(), t

def use_btree(f):
    a, t = pair(f, f.ordered); ty = f'BTreeMap[{a.text}, {t.text}]'; q = f.let(ty, 'BTreeMap.new()', True); m = {}; k = 0; r = f.r
    key = lambda j: f.let(a.text, a.make(f, j))
    for _ in range(r.randrange(5, 14)):
        way = r.choice(['insert'] * 4 + ['remove', 'get', 'get', 'mut', 'has', 'ends', 'iter', 'range', 'list', 'whole', 'len', 'clear']); j = r.randrange(7)
        if way == 'insert': f.step(); x = key(j); e = f.val(t, k); v = f.var(); f.add(f'let {v} = {q}.insert({x}, {e})'); f.use_opt(v, t, m.get(j)); m[j] = k; k += 1
        elif way == 'remove': f.step(); x = key(j); v = f.var(); f.add(f'let {v} = {q}.remove(&{x})'); f.use_opt(v, t, m.pop(j, None))
        elif way in ('get', 'mut'): f.step(); x = key(j); f.use_opt(f'{q}.get{"_mut" if way == "mut" else ""}(&{x})', t, m.get(j), '&' if way == 'get' else '&mut ')
        elif way == 'has': f.look(); x = key(j); f.add(f'if {q}.contains(&{x}) != {"true" if j in m else "false"} {{ wrong({f.i}) }}')
        elif way == 'ends':
            f.step(); v, e = f.var(), r.choice(['min', 'max']); f.add(f'let {v} = {q}.{e}() else {{ {"wrong" if m else "print"}({f.i}); return }}')
            if not m: return
            j = min(m) if e == 'min' else max(m); f.use(f'{v}.key', a, j, True); f.use(f'{v}.value', t, m[j], True)
        elif way in ('iter', 'range'):
            f.look(); lo, hi = sorted([r.randrange(8), r.randrange(8)]); lo, hi = r.choice([None, lo]), r.choice([None, hi])
            e = f'{q}.iter()' if way == 'iter' else f'{q}.range_iter({", ".join("none" if x is None else "&" + key(x) for x in (lo, hi))})'
            n = len(m) if way == 'iter' else sum((lo is None or x >= lo) and (hi is None or x < hi) for x in m); v = f.let('int', '0', True)
            f.add(f'for e in {e} {{ {v} += 1; {r.choice(["print(e.key)", "print(e.value)", "print(e)", ""])} }}'); f.add(f'if {v} != {n} {{ wrong({f.i}) }}')
        elif way == 'list': f.look(); v = f.var(); f.add(f'let {v} = {q}.{r.choice(["entries()", "range(none, none)"])}'); f.add(f'if {v}.len() != {len(m)} {{ wrong({f.i}) }}'); f.add(r.choice([f'print({v})', f'print({v}.len())', f'print({v}.copy())']))
        elif way == 'whole': f.same_whole(q, not m)
        elif way == 'len': f.is_len(q, len(m))
        elif r.random() < .3: f.step(); f.add(f'{q}.clear()'); m = {}

def use_sort(f):
    way = f.use_name; r = f.r; t = f.ordered() if way == 'sort' else f.ty(); ks = [r.randrange(7) for _ in range(r.choice([0, 1, 3, 5]))]
    xs = f.let(f'[{t.text}]', '[' + ', '.join(t.make(f, k) for k in ks) + ']', True); f.step()
    if way == 'sort': f.add(f'sort(&mut {xs})'); ks.sort()
    else:
        b = f.name('before')
        if r.random() < .5: b = 'never'
        else: f.top(f'fn {b}(_a: &{t.held}, _b: &{t.held}) -> bool {{ return false }}')
        f.add(f'sort_by(&mut {xs}, {b})')
    for i, k in enumerate(ks): f.use(f'&{xs}[{i}]', t, k, True)
    if way == 'sort':
        if r.random() < .5: f.look(); f.add(f'if !is_sorted(&{xs}) {{ wrong({f.i}) }}')
        if r.random() < .7: f.look(); j = r.randrange(7); x = f.let(t.text, t.make(f, j)); f.add(f'if binary_search(&{xs}, &{x}).is_some() != {"true" if j in ks else "false"} {{ wrong({f.i}) }}')
    f.is_len(xs, len(ks))

def use_channel(f):
    """`m` has what is in the channel. After the last receiver, nothing can be sent. After the last sender, the receivers get what is left."""
    t = f.ty(owned=f.r.random() < .95); r = f.r; cap = r.choice([1, 2, 4]); m = []; k = 0
    c = f.let(f'Channel[{t.text}]', r.choice(['Channel.new({})', f'Channel[{t.text}].new({{}})', f'sync.channel[{t.text}]({{}})', 'sync.channel({})']).format(cap), r.random() < .3)
    ins, outs = [f'{c}.sender'], [f'{c}.receiver']
    for ends in ins, outs:
        if r.random() < .4: v = f.var(); f.add(f'let {v} = {ends[0]}'); ends[0] = v
    for _ in range(r.randrange(7, 16)):
        way = r.choice(['send'] * 4 + ['recv'] * 3 + ['ended', 'close', 'clone', 'print'])
        if way == 'send' and ins:
            op = r.choice(['send', 'try_send', 'send_timeout', 'tried', 'waited', 'back']); fits = len(m) < cap and bool(outs); s = r.choice(ins); limit = r.choice([0, 0, 1])
            if not fits and (outs and op == 'send' or op in ('try_send', 'send_timeout')): continue   # it would wait forever, or it has to leave the function
            f.step(); e = f.val(t, k)
            if op == 'send': v = f.var(); f.add(f'let {v} = {s}.send({e})'); f.look(); f.add(f'if {v} != {"true" if fits else "false"} {{ wrong({f.i}) }}')
            elif op in ('try_send', 'send_timeout'): f.add(f'{s}.{op}({e}{f", {limit}" * (op == "send_timeout")}) else {r.choice(["", "no "])}{{ wrong({f.i}); return }}')
            elif op == 'back': v = f.var(); f.add(f'let {v} = back(&{s}, {e})'); f.use_opt(v, t, None if fits else k)
            else: v = f.var(); f.add(f'let {v} = {op}(&{s}, {e}{f", {limit}" * (op == "waited")})'); f.use_opt(v, not_sent(t, 'NoReceiver' if not outs else 'Full' if op == 'tried' else 'TimedOut'), None if fits else k)
            if fits: m.append(k)
            k += 1
        elif way == 'recv' and outs:
            op = r.choice(['recv()', 'try_recv()', 'recv_timeout(0)', 'recv_timeout(1)']); at = r.choice(outs)
            if not m and ins and op == 'recv()': continue
            why = 'NoSender' if not ins else 'Empty' if op == 'try_recv()' else 'TimedOut'
            f.step(); v = f.var()
            if op == 'recv()': f.add(f'let {v} = {at}.{op}'); f.use_opt(v, t, m.pop(0) if m else None)
            elif r.random() < .4:   # only the reason
                f.add(f'let {v} = ' + (f'came(&{at})' if op == 'try_recv()' else f'came_in(&{at}, {op[-2]})')); f.use_opt(v, Ty('NotReceived', lambda f, k: f'NotReceived.{why}'), None if m else 0); m = m[1:]
            elif m:
                f.add(f'let {v} = {at}.{op} else {r.choice(["no", "_"])} {{ wrong({f.i}); return }}'); f.use(v, t, m.pop(0))
            else: f.add(f'{at}.{op} else no {{ if no != NotReceived.{why} {{ wrong({f.i}) }} }}')
        elif way == 'ended' and outs: f.look(); f.add(f'if {r.choice(outs)}.has_ended() != {"false" if m or ins else "true"} {{ wrong({f.i}) }}')
        elif way in ('close', 'clone') and (ends := r.choice([x for x in (ins, outs) if x] or [None])):
            f.step(); e = r.choice(ends)
            if way == 'clone': v = f.var(); f.add(f'let {v} = {e}.clone_handle()'); ends.append(v); continue
            ends.remove(e); f.add(r.choice([f'{e}.close()', f'keep({e})', f'if true {{ let _last = {e} }}', f'if true {{ let _ = keep({e}) }}']))   # `let _` keeps it until the block ends
            if not outs: m = []
        elif way == 'print' and ins + outs: f.same_whole(r.choice(ins + outs), False)

def handler(f, t, extra, back):
    """A function for a `Mutex` with a `t` in it, which gets `extra` too and gives a `back`. Both can be None."""
    n = f.name('work'); way = f.r.choice(['nothing', 'print', 'set', 'copy']); end = []
    def body():
        if way == 'print' and t.text[:2] != 'fn': f.add('print(v)')
        if way == 'set': f.add(f'*v = {t.make(f, 9)}')
        if way == 'copy' and t in (STR, FLOAT): f.add('let _c = v.copy()')
        if back: end.append(back.make(f, 5))
    f.inside(f'fn {n}(v: &mut {t.held}{f", _a: {extra.text}" if extra else ""})' + (f' -> {back.text}' if back else ''), body, (lambda: f'return {end[0]}') if back else None)
    return n, way == 'set'

def use_mutex(f):
    t = f.ty(owned=f.r.random() < .95); r = f.r; k = 0; now = 0
    v = f.val(t, 0); m = f.let(f'Mutex[{t.text}]', r.choice(['Mutex.new({})', f'Mutex[{t.text}].new({{}})', 'sync.mutex({})']).format(v))
    for _ in range(r.randrange(4, 11)):
        way = r.choice(['update', 'update_with', 'with_lock', 'with_lock', 'with_lock_with', 'set', 'swap', 'swap', 'clone', 'print']); k += 1
        if way in ('update', 'update_with', 'with_lock', 'with_lock_with'):
            f.step(); extra = f.ty(owned=True) if way.endswith('_with') else None; back = f.ty(owned=r.random() < .95) if way.startswith('with') else None; n, sets = handler(f, t, extra, back)
            call = f'{m}.{way}({f.val(extra, 1) + ", " if extra else ""}{n})'
            if back: v = f.var(); f.add(f'let {v} = {call}'); f.use(v, back, 5)
            else: f.add(call)
            if sets: now = 9
        elif way == 'set': f.step(); f.add(f'{m}.set({f.val(t, k)})'); now = k
        elif way == 'swap': f.step(); e = f.val(t, k); v = f.var(); f.add(f'let {v} = {m}.swap({e})'); f.use(v, t, now); now = k
        elif way == 'clone': f.step(); v = f.var(); f.add(f'let {v} = {m}.clone_handle()'); m = r.choice([m, v])
        else: f.same_whole(m, False)

def is_map(text):
    """The type is `[K: V]`, and not a list of maps."""
    depth = 0
    for c in text:
        if c == ':' and depth == 1 and text[0] == '[': return True
        depth += (c in '[(') - (c in ')]')
    return False

def use_shared(f):
    t = f.ty(owned=f.r.random() < .95); r = f.r
    s = f.let(f'Shared[{t.text}]', r.choice(['Shared.new({})', f'Shared[{t.text}].new({{}})', 'sync.shared({})']).format(f.val(t, 2)))
    for _ in range(r.randrange(1, 6)):
        way = r.choice(['get'] * 4 + ['clone', 'print', 'items'])
        if way == 'get': f.use(f'{s}.get()', t, 2, True)
        elif way == 'clone': f.step(); v = f.var(); f.add(f'let {v} = {s}.clone_handle()'); s = r.choice([s, v])
        elif way == 'items':
            f.look(); v = f.var(); f.add(f'let {v} = {s}.get()')
            f.add(r.choice([f'print({v}.len())', f'for x in {v} {{ print(x) }}', f'print({v}.is_some())', f'print({v}.is_empty())', f'print({s}.get().len())', f'for x in {s}.get() {{ print(x) }}', f'let _ = *{v}'] + [f'if {v}.len() > 0 {{ print({s}.get()[0]) }}', f'if {v}.len() > 0 {{ print(&{v}[0]) }}'] * (not is_map(t.text))))   # a map may have no key 0
        else: f.same_whole(s, False)

def use_spawn(f):
    r = f.r; n = r.choice([1, 1, 2, 3]); ts = [f.ty(owned=r.random() < .97) for _ in range(n)]; work = f.name('task'); os_ = r.choice(['', '', '_os']); back = r.random() < .4 and n < 3
    def body():
        for i, t in enumerate(ts):
            if r.random() < .5 and not t.text.startswith('fn'): f.add(r.choice([f'print(a{i})', f'let _b{i} = a{i}']))
        if back: f.add('let _ = out.send(a0)')
    f.inside(f'fn {work}(' + ', '.join([f'a{i}: {t.text}' for i, t in enumerate(ts)] + [f'out: Sender[{ts[0].text}]'] * back) + ')', body, None); f.step()
    c = '' if not back else f.let(f'Channel[{ts[0].text}]', 'Channel.new(1)')
    f.add(f'sync.spawn{os_}{n + back}({work}, ' + ', '.join([f.val(t, i) for i, t in enumerate(ts)] + [f'{c}.sender' + r.choice(['', '.clone_handle()'])] * back) + ')')
    if back: v = f.var(); f.add(f'let {v} = {c}.receiver.recv()'); f.use_opt(v, ts[0], 0)
    f.add(f'if !sync.wait_all(20000) {{ wrong({f.i}) }}')

def use_park(f):
    t = f.ty(owned=True); n = f.name('woken'); s = f.r.choice(['TcpStream', 'TcpStream', 'UnixStream', 'TlsStream'])
    f.top(f'fn {n}(_s: {s}, _a: {t.text}, _why: WakeReason) {{ {"print(_a)" if f.r.random() < .3 and not t.text.startswith("fn") else ""} }}')
    if s != 'TcpStream':   # Nothing calls this function, so it only goes through clang. The library for TLS takes long to build.
        f.solo = s == 'TlsStream'; v = []; f.inside(f'fn {f.name("wait")}(s: {s}) fails str', lambda: v.append(f.val(t, 1)), lambda: f's.park_with(1, {v[0]}, {n})'); return
    l = f.var(); f.add(f'let {l} = net.TcpListener.bind("127.0.0.1", 0u16) else {{ return }}'); c = f.var(); f.add(f'let {c} = net.TcpStream.connect("127.0.0.1", {l}.port(), 5000) else {{ return }}')
    f.step(); e = f.val(t, 1); f.add(f'{c}.park_with(1, {e}, {n})'); f.add(f'if !sync.wait_all(20000) {{ wrong({f.i}) }}')

def use_router(f):
    t = f.ty(); r = f.r; q = f.let(f'Router[{t.text}]', 'Router.new()', True); m = {}
    for k in range(r.choice([0, 1, 2, 3])): f.step(); e = f.val(t, k); m[f'/{"abc"[k]}'] = k; f.add(f'{q}.add(Method.Get, "/{"abc"[k]}", {e}) else {{ wrong({f.i}); return }}')
    for _ in range(r.choice([1, 2])):
        a = r.choice(['/a', '/b', '/c']); v = f.var(); f.step(); f.add(f'let {v} = Request.new(Method.Get, "{a}") else {{ wrong({f.i}); return }}'); f.look()
        way = r.choice(['when', 'when', 'print', 'let']); a, b = ('wrong', 'print') if a in m else ('print', 'wrong')
        if way == 'print': f.add(f'print({q}.find(&{v}))')
        elif way == 'let': f.let(f'Match[{t.text}]', f'{q}.find(&{v})')
        else: f.add(f'when {q}.find(&{v}) {{ Route(h, _p) {{ {r.choice([f"{b}({f.i})", "print(h)", "let _ = h"])} }} WrongMethod(_m) {{ {a}({f.i}) }} NotFound {{ {a}({f.i}) }} }}')

def use_server(f):
    t = f.ty(owned=True); n = f.name('page'); r = f.r; print_ = 'print(s)' if r.random() < .3 and not t.text.startswith('fn') else ''
    f.top(f'fn {n}({"s" if print_ else "_s"}: &{t.held}, _r: &Request) -> Response {{ {print_}; return Response.error(Status.NotFound) }}' if print_ else f'fn {n}(_s: &{t.held}, _r: &Request) -> Response {{ return Response.error(Status.NotFound) }}')
    q = f.let(f'ServerWith[{t.text}]', f'ServerWith.new({f.val(t, 1)})', True); f.step(); f.add(f'{q}.{r.choice(["get", "post"])}("/a", {n}) else {{ wrong({f.i}); return }}')
    if r.random() < .3: f.add(f'{q}.not_found({n})')
    if r.random() < .5: f.top(f'fn {f.name("listen")}(s: ServerWith[{t.text}]) fails str {{ try s.listen("127.0.0.1", 0u16) }}')   # nothing calls it
    v = f.var(); f.step(); f.add(f'let mut {v} = Request.new(Method.Get, "/{r.choice("ab")}") else {{ wrong({f.i}); return }}'); f.look(); f.add(f'let _ = {q}.handle(&mut {v})')

def use_list(f):
    t = f.ty(); r = f.r; m = [r.randrange(5) for _ in range(r.randrange(4))]; xs = f.let(f'[{t.text}]', '[' + ', '.join(t.make(f, k) for k in m) + ']', True); k = 5
    for _ in range(r.randrange(3, 10)):
        way = r.choice(['push', 'push', 'insert', 'pop', 'remove', 'append', 'extend', 'truncate', 'reverse', 'swap', 'get', 'get', 'at', 'has', 'part', 'for', 'for', 'replace', 'set', 'whole', 'len']); n = len(m); k += 1
        if way == 'push': f.step(); f.add(f'{xs}.push({f.val(t, k)})'); m.append(k)
        elif way == 'insert': i = r.randrange(n + 1); f.step(); f.add(f'{xs}.insert({i}, {f.val(t, k)})'); m.insert(i, k)
        elif way == 'pop': f.step(); v = f.var(); f.add(f'let {v} = {xs}.pop()'); f.use_opt(v, t, m.pop() if m else None)
        elif way == 'remove': i = r.randrange(n + 1); f.step(); v = f.var(); f.add(f'let {v} = {xs}.remove({i})'); f.use_opt(v, t, m.pop(i) if i < n else None)
        elif way in ('append', 'extend'): f.step(); v = f.let(f'[{t.text}]', f'[{t.make(f, k)}]'); f.add(f'{xs}.{way}({"&" if way == "extend" else ""}{v})'); m.append(k)
        elif way == 'truncate': f.step(); f.add(f'{xs}.truncate(2)'); m = m[:2]
        elif way == 'reverse': f.step(); f.add(f'{xs}.reverse()'); m.reverse()
        elif way == 'swap' and n: i, j = r.randrange(n), r.randrange(n); f.step(); f.add(f'{xs}.swap({i}, {j})'); m[i], m[j] = m[j], m[i]
        elif way == 'get': i = r.randrange(n + 1); f.use_opt(f'{xs}.get({i})', t, m[i] if i < n else None, '&')
        elif way == 'at' and n: i = r.randrange(n); f.use(f'&{xs}[{i}]', t, m[i], True)
        elif way == 'has': f.look(); v = f.let(t.text, t.make(f, 3)); f.add(r.choice([f'if {xs}.contains(&{v}) {{ print(1) }}', f'if {xs}.index_of({v}).is_some() {{ print(1) }}', f'print({xs}.index_of(&{v}))']))
        elif way == 'part' and n: f.look(); f.add(r.choice([f'let {f.var()}: &[{t.text}] = {xs}[1..]', f'print({xs}[..{n}])', f'let {f.var()} = {xs}[..1].copy()', f'if {xs}[1..] == {xs}[..{n - 1}] {{ print(1) }}', f'for x in {xs}[1..] {{ print(x) }}', f'print({xs}[1..].len())', f'print({xs}[1..].get(0))']))
        elif way == 'for': f.look(); f.add(r.choice([f'for x in &{xs} {{ print(x) }}', f'for _ in &{xs} {{ print(1) }}', f'for x in &mut {xs} {{ print(x) }}', f'for x in &mut {xs} {{ let _y = x }}', f'let mut {f.var()} = 0; for _x in &mut {xs} {{ print(1) }}']))
        elif way == 'replace' and n: i = r.randrange(n); f.step(); e = f.val(t, k); v = f.var(); f.add(f'let {v} = replace(&mut {xs}[{i}], {e})'); f.use(v, t, m[i]); m[i] = k
        elif way == 'set' and n: i = r.randrange(n); f.step(); f.add(f'{xs}[{i}] = {f.val(t, k)}'); m[i] = k
        elif way == 'whole': f.same_whole(xs, not m)
        elif way == 'len': f.is_len(xs, n)

def use_array(f):
    t = f.ty(); r = f.r; n = r.choice([0, 1, 2, 3, 3, 4]); m = [r.randrange(5) for _ in range(n)]; again = n and r.random() < .3
    if again: m = m[:1] * n
    xs = f.let(f'[{t.text}; {n}]', f'[{t.make(f, m[0])}; {n}]' if again else '[' + ', '.join(t.make(f, k) for k in m) + ']', True); k = 5
    for _ in range(r.randrange(2, 8)):
        way = r.choice(['get', 'get', 'at', 'at', 'swap', 'has', 'part', 'for', 'replace', 'set', 'whole', 'len', 'view']); k += 1
        if way == 'get': i = r.randrange(n + 1); f.use_opt(f'{xs}.get({i})', t, m[i] if i < n else None, '&')
        elif way == 'at' and n: i = r.randrange(n); f.use(f'&{xs}[{i}]', t, m[i], True)
        elif way == 'swap' and n: i, j = r.randrange(n), r.randrange(n); f.step(); f.add(f'{xs}.swap({i}, {j})'); m[i], m[j] = m[j], m[i]
        elif way == 'has': f.look(); v = f.let(t.text, t.make(f, 3)); f.add(r.choice([f'if {xs}.contains(&{v}) {{ print(1) }}', f'print({xs}.index_of({v}))']))
        elif way == 'part' and n: f.look(); f.add(r.choice([f'let {f.var()}: &[{t.text}] = {xs}[1..]', f'print({xs}[..1])', f'let {f.var()} = {xs}[..1].copy()']))
        elif way == 'view': f.look(); v = f.let(f'&[{t.text}]', f'&{xs}'); f.add(r.choice([f'print({v}.len())', f'print({v})', f'let {f.var()} = {v}.copy()', f'if {v} != {v} {{ wrong({f.i}) }}']))
        elif way == 'for': f.look(); f.add(r.choice([f'for x in &{xs} {{ print(x) }}', f'for _ in &{xs} {{ print(1) }}', f'for x in &mut {xs} {{ let _y = x }}']))
        elif way == 'replace' and n: i = r.randrange(n); f.step(); e = f.val(t, k); v = f.var(); f.add(f'let {v} = replace(&mut {xs}[{i}], {e})'); f.use(v, t, m[i]); m[i] = k
        elif way == 'set' and n: i = r.randrange(n); f.step(); f.add(f'{xs}[{i}] = {f.val(t, k)}'); m[i] = k
        elif way == 'whole': f.same_whole(xs, not m)
        elif way == 'len': f.is_len(xs, n)

def use_map(f):
    a, t = pair(f, f.key); r = f.r; q = f.let(f'[{a.text}: {t.text}]', '[:]', True); m = {}; k = 0; key = lambda j: f.let(a.text, a.make(f, j))
    for _ in range(r.randrange(3, 10)):
        way = r.choice(['set'] * 4 + ['remove', 'get', 'get', 'at', 'has', 'for', 'for', 'next', 'replace', 'whole', 'len']); j = r.randrange(5) % a.card; k += 1
        if way == 'set': f.step(); x = key(j); f.add(f'{q}[{x}] = {f.val(t, k)}'); m[j] = k
        elif way == 'remove': f.step(); x = key(j); v = f.var(); f.add(f'let {v} = {q}.remove({x})'); f.use_opt(v, t, m.pop(j, None))
        elif way == 'get': f.step(); x = key(j); f.use_opt(f'{q}.get({x})', t, m.get(j), '&')
        elif way == 'at' and m: j = r.choice(list(m)); f.step(); x = key(j); f.use(f'&{q}[{x}]', t, m[j], True)
        elif way == 'has': f.look(); x = key(j); f.add(f'if {q}.contains({x}) != {"true" if j in m else "false"} {{ wrong({f.i}) }}')
        elif way == 'for': f.look(); f.add(r.choice([f'for a in &{q} {{ print(a) }}', f'for a, b in &{q} {{ print(a, b) }}', f'for _, b in &mut {q} {{ let _c = b }}', f'for _, b in &{q} {{ let _c = b }}', f'for a, _ in &mut {q} {{ print(a) }}']))
        elif way == 'next': f.look(); v = f.let('usize', '0', True); f.add(f'if {q}.next_key(&mut {v}).is_some() != {"true" if m else "false"} {{ wrong({f.i}) }}')
        elif way == 'replace' and m: j = r.choice(list(m)); f.step(); x = key(j); e = f.val(t, k); v = f.var(); f.add(f'let {v} = replace(&mut {q}[{x}], {e})'); f.use(v, t, m[j]); m[j] = k
        elif way == 'whole': f.same_whole(q, not m)
        elif way == 'len': f.is_len(q, len(m))

def use_optional(f):
    t = f.ty(); r = f.r; k = 0; now = r.choice([None, 0]); o = f.let(t.opt, 'none' if now is None else f.val(t, 0), True)
    some = t.text[-1] != '?' or t.text.startswith('fn')   # `none` in a `(T?)?` could be either of two things
    for _ in range(r.randrange(2, 8)):
        way = r.choice(['set', 'none', 'take', 'replace', 'see', 'see', 'ptr', 'whole', 'when']); k += 1
        if not some: now = None if way == 'none' else now
        if way == 'set': f.step(); f.add(f'{o} = {f.val(t, k)}'); now = k
        elif way == 'none': f.step(); f.add(f'{o} = none'); now = None
        elif way == 'take': f.step(); v = f.var(); f.add(f'let {v} = {o}.take()'); f.use_opt(v, t, now) if some else None; now = None
        elif way == 'replace': f.step(); e = f.let(t.opt, f.val(t, k)); v = f.var(); f.add(f'let {v} = replace(&mut {o}, {e})'); f.use_opt(v, t, now) if some else None; now = k
        elif way == 'see' and some: f.use_opt(f'(&{o})', t, now, '&')
        elif way == 'ptr': f.look(); v = f.let(f'{r.choice(["&", "&mut "])}({t.opt})', f'&mut {o}'); f.add(r.choice([f'print({v})', f'print({v}.is_some())', f'let _ = {v} else {{ return }}', f'let {f.var()} = {v}.copy()']))
        elif way == 'when': f.look(); f.add(f'when {r.choice(["&", "&mut ", ""])}{o} {{ none {{ print(0) }} _ {{ print(1) }} }}')
        elif way == 'whole': f.same_whole(o, False)

def use_value(f):
    """A value of a type on its own: in variables, `replace`, generic functions, and functions that can fail."""
    t = f.ty(f.r.choice([1, 2, 3, 3])); r = f.r; v = f.let(t.text, f.val(t, 1), True); k = 1
    for _ in range(r.randrange(2, 7)):
        way = r.choice(['see', 'see', 'replace', 'set', 'fails', 'fails', 'error', 'when', 'whole', 'swap', 'show']); k += 1
        if way == 'see': f.use(f'&{v}', t, None, True)
        elif way == 'replace': f.step(); e = f.val(t, k); x = f.var(); f.add(f'let {x} = replace(&mut {v}, {e})'); f.use(x, t, None)
        elif way == 'set': f.step(); f.add(f'{v} = {f.val(t, k)}')
        elif way in ('fails', 'error'):
            # The value itself or the error has the type.
            u = f.ty(1, owned=True); u2 = f.ty(1, owned=True); n = f.name('may'); f.step(); other = t if t.text[0] not in '&' and '&' not in t.text else u2; a, b = (other, u) if way == 'fails' else (u, other); no = way == 'error'; end = []
            f.inside(f'fn {n}(no: bool) -> {a.text} fails {b.text}', lambda: end.extend([b.make(f, 1), a.make(f, 1)]), lambda: f'if no {{ fail {end[0]} }}; return {end[1]}')
            x = f.var(); f.look(); f.add(r.choice([f'let {x} = {n}({"true" if no else "false"}) else err {{ print(err); return }}', f'let {x} = {n}({"true" if no else "false"}) else {{ print({f.i}); return }}', f'let {x} = {n}({"true" if no else "false"}) else _err {{ return }}']))
            if r.random() < .5: m = f.name('pass'); f.top(f'fn {m}() -> {a.text} fails {b.text} {{\n    let x = try {n}(false)\n    return x\n}}'); f.look(); f.add(f'let _ = {m}() else {{ return }}')
        elif way == 'when': f.look(); f.add(f'when {r.choice(["&", ""])}{v} {{ _ {{ print(1) }} }}')
        elif way == 'swap': f.look(); x, y = f.let(f'[{t.text}]', f'[{f.val(t, 1)}, {f.val(t, 2)}]', True), f.var(); f.add(f'{x}.swap(0, 1)')
        elif way == 'show': f.look(); f.add(f'print([&{v}])')
        else: f.same_whole(v, False)


USES = {'deque': use_deque, 'pool': use_pool, 'set': use_set, 'btree': use_btree, 'btree key': use_btree, 'sort': use_sort, 'sort_by': use_sort, 'channel': use_channel, 'mutex': use_mutex, 'shared': use_shared, 'spawn': use_spawn,
        'park': use_park, 'router': use_router, 'server': use_server, 'list': use_list, 'array': use_array, 'map': use_map, 'map key': use_map, 'optional': use_optional, 'value': use_value}
KEYS = ['int', 'number', 'bool', 'char', 'str', '&str']
def firsts(use):
    if use in ('set', 'map key'): return KEYS
    if use in ('sort', 'btree key'): return [k for k in SIMPLE if k != 'bool']
    pointers = ['&str', '&', 'view', '&mut ', 'DequeIter', 'Match'] if use not in ('channel', 'mutex', 'shared', 'spawn', 'park', 'server') else []
    return [k for k in list(SIMPLE) + LIB if k not in ('&str', 'DequeIter', 'Match')] + ['list', 'array', 'map', 'opt', 'struct', 'enum', 'self', 'boxed', 'generic', 'fn'] + pointers
# Every use with every kind of type. The seed says where to start, so a run with enough functions has them all.
PAIRS = [(u, k) for u in USES for k in firsts(u)]; random.Random(1).shuffle(PAIRS)

class Case:
    """A function of the test: its lines, and which of them are still there."""
    def __init__(c, r, i, pair):
        c.i = i; use, first = pair; f = Fn(r, i, first); f.use_name = use; c.kind = f'{use} of {first}'; USES[use](f)
        c.tops, c.groups, c.solo, c.size = f.tops, f.groups, f.solo, len(f.groups); c.last = r.random() < .5
    def text(c):
        """The text, and for each line the group it belongs to. That is None for the lines that everything needs."""
        out = []; tops = [(t, None) for t in c.tops] + [(t, g) for g in c.groups for t in g.tops]
        body = [(f'fn go{c.i}() {{', None)] + [('    ' + l, g) for g in c.groups for l in g.lines] + [('}', None)]
        for t, g in (body if c.last else []) + [(l, g) for t, g in tops for l in t.split('\n')] + ([] if c.last else body): out.append((t, g))
        return out
    def refuse(c, group): i = c.groups.index(group); c.groups = c.groups[:i] + ([] if group.step else c.groups[i + 1:])

def program(cases):
    """The whole program, and for each line of it the case and the group."""
    parts = [(c, c.text()) for c in cases]; words = set(re.findall(r'\w+', '\n'.join(l for _, p in parts for l, _ in p))); words |= set(re.findall(r'\w+', ' '.join(h for n, h in HELPERS.items() if n in words))); out = []
    for m, names in MODULES:
        used = [n for n in names if n in words]
        if used: out.append((f'import {{ {", ".join(used)} }} from "{m}"', None, None))
        if m in ('std/sync', 'std/net') and re.search(rf'\b{m[4:]}\.', '\n'.join(l for _, p in parts for l, _ in p)): out.append((f'import "{m}"', None, None))
    out += [(l, None, None) for n, h in HELPERS.items() if n in words for l in h.split('\n')]
    for c, p in parts: out += [(l, c, g) for l, g in p]
    out.append(('fn main() {', None, None)); out += [(f'    print("@{c.i}"); go{c.i}()', None, None) for c in cases]; out.append(('}', None, None))
    return '\n'.join(l for l, _, _ in out) + '\n', out

def write(name, text): open(name, 'w').write(text); return name

def clang(args): return subprocess.run(['clang'] + args, capture_output=True, text=True, errors='replace')

def alone(K, D, seed, c, why):
    """Tests one case as a program of its own. Gives what is wrong with it, or '', or None if the checker refuses it."""
    f = f'{D}{seed}_{c.i}.kr'
    for _ in range(40):
        text, lines = program([c]); write(f, text); q, wrong = ask(K, 'emit-c', f)   # this checks the program too
        if wrong: return wrong
        if q.returncode == 0: break
        found = q.stderr; again, wrong = ask(K, 'check', f)
        if wrong or again.returncode == 0: return wrong or f'EMIT FAIL {f} `check` accepts it, `emit-c` says {found[:300]}'
        groups = []
        for block in re.split(r'^(?=error: )', found, flags=re.M):
            if not block.startswith('error: '): continue
            at = [int(n) for n in re.findall(rf'(?:-->|:::) {re.escape(f)}:(\d+)', block)]
            if not at: os.remove(f); return None
            why[re.sub(r'`[^`]*`', '_', block.split('\n')[0])[:110]] += 1; g = lines[at[0] - 1]
            groups.append(g[2])
        if not groups: return f'UNREADABLE {f} {found[:200]}'
        for g in groups:
            if g is None or g is c.groups[0]: os.remove(f); return None
        for g in groups:
            if g in c.groups: c.refuse(g)   # an earlier one can have taken it away already
    else: return f'STUCK {f}'
    x = clang(FLAGS + ['-fsyntax-only', write(f[:-3] + '.c', q.stdout)])
    if x.returncode: return f'C ERROR {f} [{c.kind}] {" ".join(re.findall(r"error: (.*)", x.stderr)[:1] or [x.stderr])[:200]}'
    os.remove(f); os.remove(f[:-3] + '.c'); return ''

def parts_of(out):
    """What each function printed. Addresses are left out, because they are different each time. The order in a map is too, so texts are
    compared without their order."""
    p = re.split(r'^@(\d+)$', re.sub(r'\braw: \d+', 'raw', out), flags=re.M); return dict(zip(map(int, p[1::2]), p[2::2]))

def together(K, D, seed, cases, how, printed=None):
    """Tests all cases in one program. Gives what went wrong, and the number of the case if that is known. `printed` gets what each printed."""
    b = f'{D}{seed}_all'; text, _ = program(cases); f = write(b + '.kr', text)
    if how:
        try: q = subprocess.run([K, 'build', f, '-o', b, *how], capture_output=True, text=True, errors='replace', timeout=300, env={**os.environ, 'XDG_CACHE_HOME': os.path.abspath(D) + '/cache'})
        except subprocess.TimeoutExpired: return f'TIMEOUT kraken build {" ".join(how)}', None
        if q.returncode: return f'C ERROR kraken build {" ".join(how)}: {" ".join(re.findall(r"error: .*", q.stderr))[:300] or q.stderr[:300]}', None
    else:
        q, wrong = ask(K, 'emit-c', f)
        if wrong or q.returncode: return wrong or f'EMIT FAIL {q.stderr[:300]}', None
        x = clang(['-std=c11', '-fwrapv', '-fexceptions', *QUIET, '-O1', '-include', os.path.join(HERE, 'tools', 'track.h'), '-fsanitize=address,undefined', '-fno-sanitize-recover=all', write(b + '.c', q.stdout), '-o', b, '-lm'])
        if x.returncode: return f'C ERROR {" ".join(re.findall(r"error: .*", x.stderr))[:300]}', None
    x, wrong = run(b, 120)
    if wrong: return wrong, None
    k = re.findall(r'^@(\d+)$', x.stdout, flags=re.M); last = int(k[-1]) if k else None; m = re.search(r'^WRONG (\d+)$', x.stdout, re.M)
    if x.returncode: return 'STOPPED ' + (' '.join(re.findall(r'(?:ERROR: |runtime error: |kraken panic: |panic: ).*', x.stderr))[:200] or f'EXIT {x.returncode} {x.stderr[:200]}'), last
    if m: return 'WRONG answer', int(m.group(1))
    parts = parts_of(x.stdout); lost = [c.i for c in cases if c.i not in parts]
    if lost: return 'NOTHING PRINTED', lost[0]
    for i, text in parts.items():
        lines = text.split('\n')
        for l, got, want in zip(lines, lines[1:], lines[2:]):
            if l == '=' and sorted(got) != sorted(want): return f'WRONG text: {got[:80]} instead of {want[:80]}', i
    if printed is not None: printed.append(parts)
    # At the end, the runtime can still have a few blocks for connections that were parked. They aren't lost.
    return ('LEAK' if 'LEAKED' in x.stderr and not any(c.kind[:4] == 'park' for c in cases) else ''), None

def one(K, D, seed, only_alone):
    r = random.Random(seed); tried = 40; why = collections.Counter(); bads = []; good = []; kept = lines = 0
    for i in range(tried):
        for _ in range(4):   # if a function is refused as a whole, another one with the same pair takes its place
            c = Case(random.Random(r.random()), i, PAIRS[(seed * tried + i) % len(PAIRS)]); w = alone(K, D, seed, c, why)
            if w is not None: break
        else: continue
        kept += len(c.groups); lines += c.size
        if w: bads.append(w)
        else: good.append(c)
    accepted = len(good) + len(bads); whole = [c for c in good if not c.solo]; printed = []
    for how in ([] if only_alone else [[], r.choice([['--debug'], ['--release'], ['--release', '--overflow=check']])]):
        cases = [c for c in whole if c.kind[:4] != 'park'] if not how and r.random() < .7 else whole
        while cases and len(bads) < 12:
            w, k = together(K, D, seed, cases, how, printed)
            if not w: break
            if k is None:   # Which function is it? This halves them until one is left.
                q = cases
                while len(q) > 1:
                    half = q[:len(q) // 2]
                    if together(K, D, seed, half, how)[0]: q = half
                    elif together(K, D, seed, q[len(q) // 2:], how)[0]: q = q[len(q) // 2:]
                    else: break
                if len(q) > 1: bads.append(f'{w}, only with several functions: {write(f"{D}{seed}_several.kr", program(q)[0])}'); break
                k = q[0].i
            c = next(c for c in cases if c.i == k); f = write(f'{D}{seed}_bad{k}.kr', program([c])[0]); bads.append(f'{w} {f} [{c.kind}] {" ".join(how)}'); cases = [x for x in cases if x is not c]; whole = [x for x in whole if x is not c]
    if len(printed) == 2:   # Both builds have to print the same.
        for c in good:
            a, b = (p.get(c.i) for p in printed)
            if a is not None and b is not None and sorted(a) != sorted(b): bads.append(f'NOT THE SAME TEXT in both builds {write(f"{D}{seed}_bad{c.i}.kr", program([c])[0])} [{c.kind}]')
    for e in ('.kr', '.c', ''):
        if os.path.exists(f'{D}{seed}_all{e}'): os.remove(f'{D}{seed}_all{e}')
    return seed, tried, accepted, kept, lines, bads, why

def main():
    K, D, SEED, COUNT = sys.argv[1], sys.argv[2] + '/', int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    tried = ran = kept = lines = bad = 0; why = collections.Counter()
    with cf.ThreadPoolExecutor(JOBS) as ex:
        for sd, t, n, a, b, bads, w in ex.map(lambda s: one(K, D, s, '-1' in sys.argv), range(SEED, SEED + COUNT)):
            tried += t; ran += n; kept += a; lines += b; bad += bool(bads); why += w
            for x in bads: print(sd, x, flush=True)
    if '-v' in sys.argv:
        for m, n in why.most_common(40): print(n, m)
        print(f'{kept} of {lines} steps are left in the accepted functions')
    print(f'{ran} of {tried} functions accepted; {bad} programs with a problem')

if __name__ == '__main__': main()
