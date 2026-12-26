"""Random `else` and `when` on pointers to optionals: `o else d`, `let v = o else { return }` and `when o { none {} _ {} }`, where `o` is
a `&(T?)`, a `&mut (T?)` or a pointer to one of these. The optional is a variable, a field, an item of a list, a map or an array, or
what a function gives. There are nine types for `T`: text, structs that close themselves, lists, enums, numbers and pointers.
A third of the functions know the right answers from a model in Python. The others keep what they found, change the optionals, and use
what they kept. The compiler refuses many of those, and the rest run with memory checks.
Usage: optfuzz.py <kraken> <out> <seed> <count> [-v], with 80 functions for each of `count`. `-v` shows why functions were refused."""
import re

import eightways

HEAD = '''struct Log {
    name: str

    auto fn close(self) { if self.name.len() == 0 { print("a closed value without a name") } }
}
struct It { s: str, ys: [int], o: str?, l: Log? }
enum E { A(Log), B(str, int), C }
fn long(k: int) -> str { let mut s = str("a text that is long enough for the heap: "); for i in 0..k { s.push('.') }; return s }
fn size(s: &str) -> int { return s.starts_with("a text") ? s.len() as int - 41 : -1000 }
fn is_on(way: int, bit: int) -> bool { return way / bit % 2 == 1 }
fn same(got: &[int], want: &[int], f: int, way: int) {
    if got != want { print("WRONG in", f, way, got, "and not", want); assert(false) }
}
fn swap[T](a: &mut T, b: &mut T) { let mut t = [a.copy()]; t.clear() }
'''
# For each T: its name, the type, what `else` gives, a new value, its number, and a change that adds one to the number.
class Kind:
    def __init__(k, n, ty, view, new, number, more, inside=''):
        k.n, k.ty, k.view, k.new, k.number, k.more, k.inside = n, ty, view, new, number, more, inside
        k.opt = f'({ty})?' if ty[0] == '&' else ty + '?'
        k.is_int, k.is_ref = ty == 'int', ty[0] == '&'
    def look(k, x): return f'num_{k.n}({x})'
    def head(k):
        n, o, v = k.n, k.opt, k.view
        # `keep` is what a new value borrows from: nothing, or the texts and items that the pointers lead to.
        have, src = ('', '') if not k.is_ref else ((', at: &[str]', ' from at') if n == 'r' else (', at: &mut It', ' from at'))
        some = f'fn some_{n}(way: int, bit: int, k: int{have}) -> {o}{src} {{ if !is_on(way, bit) {{ return none }}; return {"&at[k]" if n == "r" else "at" if n == "m" else f"new_{n}(k)"} }}\n'
        new = '' if k.is_ref else f'fn new_{n}(k: int) -> {k.ty} {{ return {k.new} }}\n'
        to = lambda *a: '' if k.is_int else ' from ' + ', '.join(a)
        return new + some + f'''fn num_{n}(v: {v}) -> int {{ return {k.number} }}
struct H{n} {{ o: {o}, q: {o} }}
struct U{n} {{ o: &({o}), q: &mut ({o}) }}
fn look_{n}(o: &({o}), d: {v}) -> {v}{to("o", "d")} {{ return o else d }}
fn lookm_{n}(o: &mut ({o}), d: {v}) -> {v}{to("o", "d")} {{ let v = o else {{ return d }}; return v }}
fn both_{n}(o: &({o}), p: &({o}), d: {v}) -> {v}{to("o", "p", "d")} {{ return o else (p else d) }}
fn inside_{n}(u: &U{n}, d: {v}) -> {v}{to("u.o", "u.q", "d")} {{ return u.o else (u.q else d) }}
fn pick_{n}(log: &mut [int], xs: &[{o}], i: int) -> &({o}) from xs {{ log.push(i); return &xs[i] }}
fn change_{n}(log: &mut [int], xs: &mut [{o}], i: int) -> &mut ({o}) from xs {{ log.push(i); return &mut xs[i] }}
fn first_{n}(ps: &[&({o})], o: &({o})) -> &({o}) from ps, o {{ if ps.len() == 0 {{ return o }}; return ps[0] }}
fn other_{n}(log: &mut [int], d: {v}) -> {v}{to("d")} {{ log.push(50); return d }}
'''
KINDS = [
    Kind('s', 'str', '&str', 'long(k)', 'size(v)', "{w}.push('x')"),
    Kind('l', 'Log', '&Log', 'Log(name: long(k))', 'size(&v.name)', "{w}.name.push('x')"),
    Kind('i', 'It', '&It', 'It(s: long(k), ys: [k, k], o: long(1), l: Log(name: long(2)))', 'size(&v.s) + v.ys.len() as int - 2', '{w}.ys.push(4)'),
    Kind('y', '[str]', '&[str]', '[long(k), long(0)]', 'size(&v[0]) + v.len() as int - 2', '{w}.push(long(1))'),
    Kind('e', 'E', '&E', 'k % 2 == 0 ? E.B(long(1), k) : E.A(Log(name: long(k)))', 'when v { A(l) { size(&l.name) } B(s, n) { n + size(s) - 1 } C { 0 } }', '*{w} = E.B(long(2), {k})'),
    Kind('n', 'int', 'int', 'k', 'v', '*{w} += 1'),
    Kind('r', '&str', '&str', '', 'size(v)', ''),
    Kind('m', '&mut It', '&It', '', 'size(&v.s) + v.ys.len() as int - 2', '{w}.ys.push(4)'),
    Kind('g', '[[int]]', '&[[int]]', '[[k], [1, 2]]', 'v[0][0] + v.len() as int - 2', '{w}.push([5])'),
]
HEAD = HEAD.replace('fn swap[T](a: &mut T, b: &mut T) { let mut t = [a.copy()]; t.clear() }\n', '') + ''.join(k.head() for k in KINDS)

SLOTS = ['a', 'b', 'xs0', 'xs1', 'h.o', 'h.q', 'm1', 'arr0', 'arr1']   # where the optionals are
PLACE = {'xs0': 'xs[0]', 'xs1': 'xs[1]', 'm1': 'm[1]', 'arr0': 'arr[0]', 'arr1': 'arr[1]'}
def place(s): return PLACE.get(s, s)

class Case:
    def __init__(g, r):
        g.r = r; g.k = r.choice(KINDS); g.count = 0
    def name(g, start): g.count += 1; return f'{start}{g.count}'
    def start(g):
        """The variables of a function. Bit by bit, `way` decides which optionals have a value. Value `k` of a slot has the number `k`."""
        k = g.k; n = k.n; bits = g.bits = {s: g.r.choice([1, 2, 4]) for s in SLOTS}; g.first = {s: i + 1 for i, s in enumerate(SLOTS)}
        def some(s):
            have = '' if not k.is_ref else ', &texts' if n == 'r' else f', &mut i{g.first[s]}'
            return f'some_{n}(way, {bits[s]}, {g.first[s]}{have})'
        l = ['let mut log: [int] = []; let mut out: [int] = []']
        if n == 'r': l.append('let texts = [' + ', '.join(f'long({i})' for i in range(12)) + ']; let d = texts[11][..]; let mut d2 = &texts[10]')
        elif n == 'm': l += [f'let mut i{i} = new_i({i})' for i in range(1, len(SLOTS) + 1)] + ['let d = new_i(11); let mut d2 = new_i(10)']
        else: l.append(f'let d = new_{n}(11); let mut d2 = new_{n}(10)')
        return l + [f'let mut a = {some("a")}; let mut b = {some("b")}', f'let mut xs = [{some("xs0")}, {some("xs1")}]; let mut h = H{n}(o: {some("h.o")}, q: {some("h.q")})',
                    f'let mut m = [1: {some("m1")}]; let mut arr: [{k.opt}; 2] = [{some("arr0")}, {some("arr1")}]']
    def default(g):
        """What is after `else`, and its number."""
        amp = '' if g.k.is_int or g.k.n == 'r' else '&'
        return g.r.choice([(f'{amp}d', 11), (f'{amp}d2', 10), (f'other_{g.k.n}(&mut log, {amp}d)', 11.5)])

    # Functions with known answers: each step is some code, and what it does in the model.
    def pointer(g, change=False):
        """A pointer to a random optional: code that comes first, the pointer, the slot, and what this writes to `log`."""
        s = g.r.choice(SLOTS); p = place(s); i = s[-1:]; n = g.k.n; at = g.name('p')
        kinds = [(f'let {at} = &mut {p}; ', at, [])] * 3
        if s[:2] == 'xs': kinds.append(('', f'change_{n}(&mut log, &mut xs, {i})', [int(i)]))
        if not change:
            kinds += [('', f'(&{p})', [])] * 3 + [(f'let {at}b = &{p}; let {at} = &{at}b; ', at, []), (f'let mut {at}b = &mut {p}; let {at} = &{at}b; ', at, [])]
            if s[:2] == 'xs': kinds += [('', f'pick_{n}(&mut log, &xs, {i})', [int(i)])] * 2
        first, code, log = g.r.choice(kinds); return first, code, s, log
    def step(g):
        r, k = g.r, g.k; n = k.n; c = r.random(); num = k.look
        def answer(st, s, d, logged=()):
            """What `o else d` gives. The value after `else` is only worked out if there is nothing in the optional."""
            st['log'] += logged
            if st[s] is not None: return st[s]
            if d == 11.5: st['log'].append(50)
            return int(d)
        if c < .34:
            first, o, s, lg = g.pointer(); d, dn = g.default(); wrap = lambda c: f'{{ {first}{c} }}' if first else c
            if 'log' in o and 'log' in d: d, dn = d.replace(f'other_{n}(&mut log, ', '').rstrip(')'), 11
            if r.random() < .3 and 'log' not in o + d:
                f = 'both' if first.count('&') < 2 and r.random() < .4 else 'lookm' if '= &mut' in first and first.count('&') < 2 else 'look'
                code = f'both_{n}({o}, {o}, {d})' if f == 'both' else f'{f}_{n}({"*" * (first.count("&") > 1)}{o}, {d})'
                return wrap(f'out.push({num(code)})'), lambda st: st['out'].append(answer(st, s, dn))
            v = g.name('v')
            code = r.choice([f'out.push({num(f"{o} else {d}")})', f'let {v} = {o} else {d}; out.push({num(v)})', f'{{ let p = {o}; let {v} = p else {d}; out.push({num(v)}) }}'])
            return wrap(code), lambda st: st['out'].append(answer(st, s, dn, lg))
        if c < .5:
            first, o, s, lg = g.pointer(); v = g.name('v')
            def run(st):
                st['log'] += lg; st['out'].append(90 if st[s] is None else st[s])
            return f'for _ in 0..1 {{ {first}let {v} = {o} else {{ out.push(90); {r.choice(["continue", "break"])} }}; out.push({num(v)}) }}', run
        if c < .62:
            first, o, s, lg = g.pointer(); wrap = lambda c: f'{{ {first}{c} }}' if first else c
            def run(st, few=()):
                st['log'] += lg; x = st[s]; st['out'].append(91 if x is None else 93 if x in few else 92)
            if k.is_int and r.random() < .7:
                few = r.sample(range(1, 14), 4); join = r.random() < .5
                arms = f'none {{ out.push(91) }} {few[0]} | {few[1]} {{ out.push(93) }}' if join else f'{few[0]} | {few[1]} {{ out.push(93) }} none {{ out.push(91) }}'
                return wrap(f'when {o} {{ {arms} {few[2]} | {few[3]} {{ out.push(93) }} _ {{ out.push(92) }} }}'), lambda st: run(st, few)
            return wrap(f'out.push(when {o} {{ none {{ 91 }} _ {{ 92 }} }})' if r.random() < .5 else f'when {o} {{ none {{ out.push(91) }} _ {{ out.push(92) }} }}'), run
        if c < .72:   # all items of a list
            d, dn = g.default(); how = r.choice(['&xs', '&mut xs', 'xs[..]', '&arr', '&mut arr']); at = ['arr0', 'arr1'] if 'arr' in how else ['xs0', 'xs1']
            def run(st):
                for s in at: st['out'].append(answer(st, s, dn))
            return f'for x in {how} {{ out.push({num(f"x else {d}")}) }}', run
        if c < .8:
            s, t = r.choice(SLOTS), r.choice(SLOTS); o, p, d, dn = f'(&{place(s)})', f'(&{place(t)})', '' if k.is_int or n == 'r' else '&', 11; d += 'd'
            def run(st): st['out'].append(next((st[x] for x in (s, t) if st[x] is not None), dn))
            return f'out.push({num(r.choice([f"both_{n}({o}, {p}, {d})", f"{o} else ({p} else {d})", f"{o} else {p} else {d}"]))})', run
        # Changes, through a pointer or not.
        first, o, s, lg = g.pointer(True); wrap = lambda c: f'{{ {first}{c} }}' if first else c; new = r.randrange(12); have = 'none' if k.is_ref else f'new_{n}({new})'
        if c < .86:
            def run(st): st['log'] += lg; st[s] = None if k.is_ref or empty else new
            empty = r.random() < .4
            return wrap(f'*{o} = {"none" if empty else have}' if r.random() < .6 else f'{{ let p = {o}; *p = {"none" if empty else have} }}'), run
        if c < .92:
            def run(st): st['log'] += lg; st['out'].append(0 if st[s] is None else 1); st[s] = None
            return wrap(f'out.push({o}.take().is_some() ? 1 : 0)'), run
        if not k.more or n == 'e': return g.step()
        w = g.name('w'); p = place(s); more = k.more.format(w=w, k=new)
        def run(st):
            if st[s] is None: st['out'].append(94)
            else: st[s] += 1; st['out'].append(st[s])
        view = f'*{w}' if k.is_int else w
        return f'for _ in 0..1 {{ let {w} = &mut {p} else {{ out.push(94); continue }}; {more}; out.push({num(view)}) }}', run
    def answers(g, i):
        l = g.start(); steps = [g.step() for _ in range(g.r.randint(4, 9))]; want = []
        for way in range(8):
            st = {s: g.first[s] if way // g.bits[s] % 2 else None for s in SLOTS}; st.update(out=[], log=[])
            for _, run in steps: run(st)
            want.append(st['out'] + [-1] + st['log'])
        l += [c for c, _ in steps]
        return l + ['out.push(-1); out.append(log)', f'let want: [[int]] = [{", ".join(str(w) for w in want)}]; same(&out, &want[way], {i}, way)']

    # Random functions, without known answers. Most of a function is about two of the optionals, so that what was found in one is
    # often still used when that one changes.
    def some_place(g): return place(g.r.choice(g.hot if g.r.random() < .8 else SLOTS))
    def any_pointer(g, x=None):
        n = g.k.n; p = g.some_place(); r = g.r
        some = [f'&{p}'] * 6 + ['p', 'q', 'p', 'q', 'q', '*pp', '*pp', 'u.o', 'u.q', f'first_{n}(&ps, &b)', '&*p', '*&q', f'pick_{n}(&mut log, &xs, 1)', f'change_{n}(&mut log, &mut xs, 0)', f'(way > 3 ? p : &{p})', f'(way > 3 ? &{p} : &b)', '&h.o']
        return r.choice(some + [x] * 14 if x else some)
    def any_default(g, depth=0):
        amp = '' if g.k.is_int or g.k.n == 'r' else '&'; r = g.r
        some = [f'{amp}d'] * 4 + [f'{amp}d2'] * 3 + [f'other_{g.k.n}(&mut log, {amp}d2)'] + g.views[-2:]
        if not g.k.is_ref: some += [f'{amp}new_{g.k.n}(3)']
        if depth < 2: some += [f'({g.any_pointer()} else {g.any_default(depth + 1)})']
        return r.choice(some)
    def leave(g, loop):
        new = 'none' if g.k.is_ref or g.r.random() < .5 else f'new_{g.k.n}(4)'; last = g.r.choice(['return', 'continue', 'break'] if loop else ['return'])
        return '{ ' + g.r.choice(['', '', '', f'a = {new}; ', f'h.o = {new}; ', f'xs = [{new}, none]; ', 'print(vs.len()); ', f'*q = {new}; ']) + last + ' }'
    def change(g):
        k = g.k; r = g.r; p = g.some_place(); new = 'none' if k.is_ref or r.random() < .5 else f'new_{k.n}({r.randrange(9)})'
        some = [f'{p} = {new}'] * 12 + [f'*q = {new}', f'let {g.name("t")} = q.take()', f'let {g.name("t")} = {p}.take()', f'let {g.name("t")} = replace(&mut {p}, {new})', f'xs.clear(); xs.push({new}); xs.push(none)', f'xs = [{new}, none]', f'xs.push({new})', f'let {g.name("t")} = m.remove(1); m[1] = {new}', 'm = [1: none]', f'm[1] = {new}',
                f'h = H{k.n}(o: {new}, q: none)', f'let {g.name("t")} = a', f'let {g.name("t")} = xs', f'let {g.name("t")} = h', f'arr = [none, {new}]', 'vs.clear()', 'ps.clear()', 'ws.clear()', 'last = none', f'u.q = &mut {p}', f'u.o = &{p}', f'q = &mut {p}', f'p = &{p}']
        if k.is_int: some += ['d2 = 4']
        elif not k.is_ref: some += [f'd2 = new_{k.n}(2)', f'let {g.name("t")} = d2']
        return r.choice(some)
    def use(g):
        n = g.k.n; some = [f'for v in &vs {{ print(num_{n}(v)) }}'] * 3 + [f'let {(z := g.name("z"))} = last else {{ return }}; print(num_{n}({z}))', f'print(p.is_some())', 'print(q.is_some())', 'for x in &ps { print(x.is_none()) }', 'print(u.o.is_some(), u.q.is_some())']
        if g.k.more: some += [f'for w in &mut ws {{ {g.k.more.format(w="*w" if n == "e" else "w" if not g.k.is_int else "*w", k=3)} }}'.replace('*{w}', '**w')] * 2
        return g.r.choice(some + [f'print({g.k.look(v)})' for v in g.views[-3:]] * 3)
    def statements(g, count, loop=0, x=None):
        out = []; r = g.r; k = g.k; n = k.n
        for _ in range(count):
            c = r.random(); before = len(g.views); o = g.any_pointer(x)
            if c < .17: v = g.name('v'); out.append(f'let {v} = {o} else {g.leave(loop)}'); g.views.append(v)
            elif c < .3: v = g.name('v'); out.append(f'let {v} = {o} else {g.any_default()}'); g.views.append(v)
            elif c < .36: v = g.name('v'); f = r.choice(['look', 'lookm', 'both', 'inside']); out.append(f'let {v} = ' + {'look': f'look_{n}({o}, {g.any_default()})', 'lookm': f'lookm_{n}({r.choice(["q", "&mut a", "&mut xs[0]"])}, {g.any_default()})', 'both': f'both_{n}({o}, {g.any_pointer()}, {g.any_default()})', 'inside': f'inside_{n}(&u, {g.any_default()})'}[f]); g.views.append(v)
            elif c < .45: out.append(f'vs.push({o} else {g.any_default()})')
            elif c < .5: out.append(f'last = {o} else {g.any_default()}')
            elif c < .54: out.append(f'ps.push({o})')
            elif c < .59 and k.more:
                w = g.name('w'); p = g.some_place(); q = g.some_place()
                out.append(r.choice([f'let {w} = &mut {p} else {g.leave(loop)}; ws.push({w})', f'ws.push(&mut {p} else &mut d2)', f'let {w} = &mut {p} else (&mut {q} else &mut d2); ws.push({w})', f'let {w} = &mut *q else &mut d2; ws.push({w})']))
            elif c < .67 and loop < 2:
                a, b = (g.statements(r.randint(0, 2), loop, x) for _ in '12'); arms = [f'none {{ {a} }}', f'_ {{ {b} }}']
                if k.is_int: arms.insert(1, f'3 | 4 {{ {g.statements(1, loop, x)} }}')
                out.append(f'when {o} {{ {" ".join(arms)} }}')
            elif c < .72 and loop < 2: out.append(f'if way % 2 == 0 {{ {g.statements(r.randint(1, 2), loop, x)} }}')
            elif c < .8 and loop < 2:
                y = g.name('x'); how = r.choice([f'{y} in &xs', f'{y} in &mut xs', f'{y} in &arr', f'{y} in &mut arr', f'_, {y} in &mut m', f'_, {y} in &m', f'{y} in xs[1..]', f'{y} in &ps'])
                out.append(f'for {how} {{ {g.statements(r.randint(1, 3), loop + 1, y)} }}')
            elif c < .83 and loop < 2 and not k.is_ref:   # an optional that is gone before what was found in it
                y = g.name('y'); v = g.name('v'); keep = r.choice([f'vs.push({v})', f'last = {v}', f'vs.push(&{y} else {g.any_default()})', f'ps.push(&{y})', f'last = look_{n}(&{y}, {g.any_default()})', g.use()])
                out.append(f'{{ let mut {y} = some_{n}(way, 1, 5); let {v} = &{y} else {g.any_default()}; {keep}; {g.statements(r.randint(0, 1), loop, y and "&" + y)} }}')
            elif c < .93: out.append(g.change())
            else: out.append(g.use())
            if loop or c >= .59: g.views = g.views[:before]
        return '; '.join(out)
    def look_change_use(g):
        """What is found in an optional is used after that optional changed. The compiler has to refuse most of these."""
        r = g.r; k = g.k; n = k.n; s = g.some_place(); o, v, y = g.name('o'), g.name('v'), g.name('y'); new = 'none' if k.is_ref or r.random() < .4 else f'new_{n}(3)'; d = g.any_default(2)
        point = r.choice([f'let {o} = &{s}; ', f'let {o} = &mut {s}; ', f'let {o}a = &{s}; let {o} = &{o}a; ', f'let {o}u = U{n}(o: &{s}, q: &mut {g.some_place()}); let {o} = {o}u.o; '] + [''] * 2); o = o if point else f'&{s}'
        look, use = r.choice([(f'let {v} = {o} else {d}', v), (f'let {v} = {o} else {d}', v), (f'let {v} = {o} else {{ return }}', v), (f'let {v} = look_{n}(&{s}, {d})', v), (f'let {v} = both_{n}(&{g.some_place()}, &{s}, {d})', v), (f'vs.push({o} else {d})', ''), (f'last = {o} else {d}', 'last'),
                              (f'let {v}a = {o} else {d}; let {v}b = [{v}a]', f'{v}b[0]' if k.is_int or n == 'r' or k.view == '&str' else f'{v}b[0]')])
        use = f'for x in &vs {{ print(num_{n}(x)) }}' if not use else f'let {v}l = last else {{ return }}; print(num_{n}({v}l))' if use == 'last' else f'print(num_{n}({use}))'
        change = r.choice([f'{s} = {new}'] * 4 + [f'let {y} = {s}.take()', f'let {y} = replace(&mut {s}, {new})', f'xs = [{new}, none]', f'h = H{n}(o: {new}, q: none)', 'm = [1: none]', f'arr = [none, {new}]', f'let {y} = &mut {s}; *{y} = {new}'] + ([f'*{o} = {new}', f'let {y} = {o}.take()'] if '= &mut' in point else []))
        if r.random() < .25 and not k.is_ref: return f'{{ let mut {y} = some_{n}(way, 1, 5); {look.replace("&" + s, "&" + y) if not point else point.replace("&" + s, "&" + y).replace("&mut " + s, "&mut " + y) + look} }}; {use}' if 'let' not in look else g.look_change_use()
        return f'{point}{look}; {change}; {use}'
    def anything(g, i):
        k = g.k; n = k.n; g.views = []; l = g.start(); g.hot = g.r.sample(SLOTS, 2)
        l += [f'let mut vs: [{k.view}] = []; let mut last: {"int?" if k.is_int else f"({k.view})?"} = none; let mut ps: [&({k.opt})] = []']
        l += [f'let mut ws: [&mut {"It" if n == "m" else k.ty}] = []'] if k.more else ['let mut ws: [int] = []']
        # Only what is used: a pointer that nobody uses would keep nothing locked, and one that is used keeps a lot locked.
        if g.r.random() < .4: body = '; '.join([g.statements(1)] * (g.r.random() < .4) + [g.look_change_use()])
        else: body = g.statements(g.r.randint(2, 6)) + '; ' + '; '.join(g.use() for _ in range(g.r.randint(1, 3)))
        if 'vs.push' in body: body += f'; for v in &vs {{ print(num_{n}(v)) }}'
        if 'last = ' in body: body += f'; let end = last else {{ return }}; print(num_{n}(end))'
        far = [place(s) for s in g.hot] + [place(s) for s in g.r.sample(['a', 'b', g.r.choice(['xs0', 'xs1']), g.r.choice(['h.o', 'h.q']), 'm1', g.r.choice(['arr0', 'arr1'])], 2)]
        has = lambda w: re.search(rf'(?<![\w.]){w}\b', body)
        if has('p') or has('pp'): l.append(f'let mut p = &{far[0]}')
        if has('pp'): l.append('let pp = &p')
        if has('q'): l.append(f'let mut q = &mut {far[1]}')
        if has('u'): l.append(f'let mut u = U{n}(o: &{far[2]}, q: &mut {far[3]})')
        return l + [body]
    def make(g, i):
        body = g.answers(i) if g.r.random() < .33 else g.anything(i)
        return f'fn go{i}(way: int) {{\n' + '\n'.join(body) + '\n}\n'

eightways.test(HEAD, lambda r, i: Case(r).make(i))
