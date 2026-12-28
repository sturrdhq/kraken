"""Random `when` arms with several patterns, such as `A(x, _) | B(_, x) { ... }`. Each function is written twice: once like that, and
once with an arm of its own for every pattern, with the same body. The compiler must accept both or refuse both, and both must print
the same, also if an arm panics. All of it runs with memory checks and a count of what was never freed.
The enums have structs that close themselves, text, lists, optionals, pointers, and values of the same enum. Some functions are generic.
Usage: whenfuzz.py <kraken> <out> <seed> <count> [-v], with 40 functions for each of `count`. `-v` shows why functions were refused."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from ask import ask, run, QUIET
from jobs import JOBS

HERE = os.path.dirname(os.path.abspath(__file__)); N = 40
ENUMS = {   # The names of the variants, with the types of their fields.
    'E': dict(A=['Log'], B=['Log', 'int'], C=['int', 'Log'], D=['Log', 'Log'], F=['str', 'Log'], G=['Log', 'str'], H=['str'], I=['int', 'str', 'int'], J=['int'], K=[], L=['[Log]'], M=['[Log]', 'Log'], O=['Log?'], P=['Log?', 'str']),
    'V': dict(A=['&str'], B=['int', '&str'], C=['&str', 'Log'], D=['&mut str'], F=['&mut str', '&str'], G=['str', '&mut str'], H=['Log'], J=['[&str]'], L=['int', '[&str]'], K=[], M=['&str', '&str'], O=['str', 'int']),
    'R': dict(A=['Log'], B=['R'], C=['R', 'R'], D=['R', 'Log'], F=['Log', 'R'], G=['R', 'int'], K=[], H=['str', 'R'], J=['int']),
    'G[T]': dict(A=['T'], B=['T', 'int'], C=['int', 'T'], D=['T', 'T'], F=['[T]'], G=['[T]', 'T'], H=['T?', 'T'], J=['T?'], K=[]),
}
NEW = {'Log': 'log({k})', 'str': 'long({k})', 'int': '{k}', '[Log]': '[log({k}), log({k} + 50)]', 'Log?': 'log({k})', 'R': 'R.C(R.A(log({k})), R.H(long({k}), R.K))'}
HEAD = '''import "std/sync"
struct Log {
    name: str

    auto fn close(self) { print("close", self.name) }
}
fn long(k: int) -> str { return f"a text that is long enough for the heap {k}" }
fn log(k: int) -> Log { return Log(name: long(k)) }
fn any() -> bool { return true }
''' + '\n'.join(f'enum {n} {{ ' + ', '.join(v + (f'({", ".join(t)})' if t else '') for v, t in vs.items()) + ' }' for n, vs in ENUMS.items()) + '''
struct Has { e: E, n: int }
struct HasR { e: R, n: int }
fn make_E(way: int) -> E { return when way { ''' + ' '.join(f'{i} {{ E.{v}' + (f'({", ".join(NEW[t].format(k=10 * i + j) for j, t in enumerate(ts))})' if ts else '') + ' }' for i, (v, ts) in enumerate(ENUMS['E'].items())) + ''' _ { E.K } } }
fn make_R(way: int) -> R { return when way { ''' + ' '.join(f'{i} {{ R.{v}' + (f'({", ".join(NEW[t].format(k=10 * i + j) for j, t in enumerate(ts))})' if ts else '') + ' }' for i, (v, ts) in enumerate(ENUMS['R'].items())) + ''' _ { R.K } } }
fn make_V(way: int, a: &str, b: &str, m: &mut str) -> V from a, b, m { return when way {
    0 { V.A(a) } 1 { V.B(1, b) } 2 { V.C(a, log(2)) } 3 { V.D(m) } 4 { V.F(m, b) } 5 { V.G(long(5), m) } 6 { V.H(log(6)) } 7 { V.J([a, b]) } 8 { V.L(8, [b]) } 9 { V.K } 10 { V.M(a, b) } _ { V.O(long(11), 11) } } }
fn make_G[T](way: int, xs: &mut [T]) -> G[T] {
    let a = xs.pop() else { return G.K }
    let b = xs.pop() else { return G.A(a) }
    return when way { 0 { G.A(a) } 1 { G.B(a, 1) } 2 { G.C(2, a) } 3 { G.D(a, b) } 4 { G.F([a, b]) } 5 { G.G([a], b) } 6 { G.H(a, b) } 7 { G.J(a) } _ { G.K } }
}
fn show_E(e: &E) -> str { return when e { A(l) { l.name.copy() } B(l, _) { l.name.copy() } D(_, l) { l.name.copy() } H(s) { s.copy() } F(s, l) { f"{s} {l.name}" } J(n) { f"{n}" } O(_) { str("O") } L(ls) { f"{ls.len()}" } _ { str("other") } } }
fn show_R(e: &R) -> str { return when e { A(l) { l.name.copy() } B(r) { show_R(r) } C(r, s) { f"{show_R(r)} {show_R(s)}" } D(r, l) { f"{show_R(r)} {l.name}" } F(l, r) { f"{l.name} {show_R(r)}" } G(r, n) { f"{show_R(r)} {n}" } H(s, r) { f"{s} {show_R(r)}" } J(n) { f"{n}" } K { str("K") } } }
fn show_V(e: &V) -> str { return when e { A(s) { s.copy() } B(_, s) { s.copy() } C(s, l) { f"{s} {l.name}" } J(ss) { f"{ss.len()}" } O(s, _) { s.copy() } M(s, t) { f"{s} {t}" } _ { str("other") } } }
fn look[T](x: &T) -> &T { return x }
fn take_log(l: Log) { print("took", l.name) }
'''
# What an arm can do with a name, by the type of the name. `{n}` is the name, `{t}` a new one, and `{k}` a number.
OWNED = {
    'Log': ['kept.push({n})'] * 3 + ['if way % 2 == 0 {{ kept.push({n}) }}', 'print({n}.name)', 'let {t} = {n}', 'last = {n}', 'take_log({n})', 'let {t} = {n}; print({t}.name)', 'views.push(&{n}.name)', 'if any() {{ last = {n} }} else {{ kept.push({n}) }}', 'print(look(&{n}).name)', 'let {t} = E.A({n}); print(show_E(&{t}))'],
    'str': ['texts.push({n})'] * 3 + ['print({n})', 'let {t} = {n}', 'if way % 2 == 1 {{ texts.push({n}) }}', 'views.push(&{n})', 'let {t} = E.H({n}); print(show_E(&{t}))'],
    'int': ['print({n})', 'count += {n}', 'if {n} > 3 {{ {leave} }}'],
    '[Log]': ['kept.append({n})', 'print({n}.len())', 'let {t} = {n}', 'kept.append({n})', 'for {t} in {n} {{ print({t}.name) }}', 'let mut {t} = {n}; if way % 2 == 0 {{ kept.push({t}.pop() else {{ {leave} }}) }}', 'let mut {t} = {n}; {t}.push(log({k})); let {t}b = {t}.pop() else {{ {leave} }}; kept.push({t}b)'],
    'Log?': ['let {t} = {n} else {{ {leave} }}; kept.push({t})', 'print({n}.is_some())', 'last = {n}', 'when {n} {{ none {{ print("none") }} _ {{ print("some") }} }}', 'let {t} = &{n} else {{ {leave} }}; print({t}.name)'],
    '&str': ['views.push({n})'] * 3 + ['print({n})', 'view = {n}'],
    '&mut str': ["{n}.push('x')", 'muts.push({n})', 'print({n})', "let {t} = {n}; {t}.push('y')", 'views.push({n})'],
    '[&str]': ['for {t} in {n} {{ views.push({t}) }}', 'print({n})', 'views.append({n})', 'let {t} = {n}'],
    'R': ['rs.push({n})', 'print(show_R(&{n}))', 'let {t} = {n}', 'let {t} = R.B({n}); print(show_R(&{t}))', 'if way % 2 == 0 {{ rs.push({n}) }}', 'WHEN {n}', 'WHEN {n}'],
    'T': ['ts.push({n})'] * 3 + ['let {t} = {n}', 'let {t} = look(&{n}).copy(); ts.push({t})', 'if way % 2 == 0 {{ ts.push({n}) }}', 'print({n})', 'seen.push(&{n})'],
    '[T]': ['ts.append({n})', 'for {t} in {n} {{ ts.push({t}.copy()) }}', 'print({n})', 'let {t} = {n}', 'let mut {t} = {n}; ts.push({t}.pop() else {{ {leave} }})'],
    'T?': ['let {t} = {n} else {{ {leave} }}; ts.push({t})', 'print({n}.is_some())', 'let {t} = {n}'],
}
VIEWED = {
    'Log': ['logs.push({n})', 'print({n}.name)', 'views.push(&{n}.name)', 'let {t} = {n}; views.push({t}.name[1..])', 'view = &{n}.name'], 'str': ['views.push({n})', 'print({n})', 'view = {n}[2..]', 'texts.push({n}.copy())'], 'int': OWNED['int'],
    '[Log]': ['for {t} in {n} {{ logs.push({t}) }}', 'print({n}.len())', 'if {n}.len() > 0 {{ logs.push(&{n}[0]) }}', 'for {t} in {n}[1..] {{ views.push(&{t}.name) }}'], 'Log?': ['let {t} = {n} else {{ {leave} }}; logs.push({t})', 'print({n}.is_some())', 'when {n} {{ none {{ print("none") }} _ {{ print("some") }} }}'],
    '&str': ['views.push({n})', 'print({n})', 'view = {n}'], '&mut str': ['print({n})', 'print({n}.len())'], '[&str]': ['for {t} in {n} {{ views.push({t}) }}', 'print({n})', 'if {n}.len() > 0 {{ views.push({n}[0]) }}'],
    'R': ['print(show_R({n}))', 'seen_r.push({n})', 'WHEN {n}'], 'T': ['seen.push({n})', 'print({n})', 'ts.push({n}.copy())', 'let {t} = {n}; seen.push({t})'], '[T]': ['for {t} in {n} {{ seen.push({t}) }}', 'print({n})', 'if {n}.len() > 0 {{ seen.push(&{n}[0]) }}'], 'T?': ['let {t} = {n} else {{ {leave} }}; seen.push({t})', 'print({n}.is_some())'],
}
CHANGED = {
    'Log': ["{n}.name.push('y')", '*{n} = log({k})', 'kept.push(replace({n}, log({k})))', 'mlogs.push({n})', 'muts.push(&mut {n}.name)', 'print({n}.name)', 'views.push(&{n}.name)'], 'str': ["{n}.push('z')", 'muts.push({n})', '*{n} = long({k})', 'texts.push(replace({n}, long({k})))', 'views.push({n})', 'print({n})'],
    'int': ['*{n} += 1', 'print(*{n})', 'count += *{n}'], '[Log]': ['{n}.push(log({k}))', '{n}.clear()', 'for {t} in {n} {{ mlogs.push({t}) }}', 'kept.append(replace({n}, []))', 'if {n}.len() > 0 {{ mlogs.push(&mut {n}[0]) }}'], 'Log?': ['*{n} = none', 'last = {n}.take()', '*{n} = log({k})', 'let {t} = &mut *{n} else {{ {leave} }}; mlogs.push({t})', 'print({n}.is_some())'],
    '&str': ['views.push(*{n})', '*{n} = "new"', 'print(*{n})', '*{n} = &a'], '&mut str': ["{n}.push('w')", 'muts.push(*{n})', 'print({n})'], '[&str]': ['{n}.push(&b)', '{n}.clear()', 'for {t} in &*{n} {{ views.push({t}) }}', 'print({n})'],
    'R': ['*{n} = R.K', 'rs.push(replace({n}, R.J({k})))', 'print(show_R({n}))', 'WHEN {n}'], 'T': ['mts.push({n})', 'ts.push({n}.copy())', 'print({n})'], '[T]': ['{n}.clear()', 'for {t} in {n} {{ mts.push({t}) }}', 'ts.append(replace({n}, []))'], 'T?': ['*{n} = none', 'print({n}.is_some())'],
}
AFTER = ['for v in &views { print(v) }', 'print(view)', "for m in &mut muts { m.push('!') }", 'for l in &logs { print(l.name) }', "for l in &mut mlogs { l.name.push('?') }", 'print(kept.len(), texts.len(), count)', 'kept.clear()', 'print(last.is_some())', 'for r in &seen_r { print(show_R(r)) }', 'texts = []']
AFTER_T = ['for v in &seen { print(v) }', 'print(ts)', 'for m in &mut mts { print(m) }', 'print(ts.len(), count)', 'ts.clear()']

class Gen:
    """The same `seed` gives the same function for `joined` and not joined: only the arms with several patterns are written differently."""
    def __init__(g, seed, joined): g.r = random.Random(seed); g.joined = joined; g.count = 0; g.reversed = False
    def name(g, start): g.count += 1; return f'{start}{g.count}'
    def does(g, names, kind, loop, depth):
        """Random statements that use these names."""
        table = {'own': OWNED, 'view': VIEWED, 'change': CHANGED}[kind]; out = []; r = g.r
        leave = lambda: r.choice(['return', 'continue', 'break'] if loop else ['return'])
        for n, t in r.sample(names, len(names)):
            for _ in range(r.choice([0, 1, 1, 1, 2])):
                s = r.choice(table[t]).format(n=n, t=g.name('t'), k=r.randrange(100, 200), leave=leave())
                if s.startswith('WHEN'):
                    if depth: s = f'print(show_R({"&" if kind == "own" else ""}{n}))'
                    else: s = g.when('R', n, kind, loop, depth + 1)
                out.append(s)
        if r.random() < .12: out.append(f'if way % 3 == 0 {{ {leave()} }}')
        if r.random() < .12: out.append(f'assert(way % 3 != {r.randrange(3)})')   # a panic also closes everything
        if r.random() < .25: out.append(f'print("arm {r.randrange(9)}")')
        return '; '.join(out)
    def arms(g, enum):
        """The patterns of each arm, and the names with their types. The names of an arm have the same types in all of its patterns."""
        r = g.r; vs = ENUMS[enum]; left = r.sample(list(vs), len(vs)); arms = []
        if r.random() < .5: left = left[:r.randint(2, len(left))]
        plain = [v for v in vs if all(t in ('int', '&str') for t in vs[v])]; short = plain and r.random() < .15
        if short:   # one arm and a `_`. Its first pattern has nothing that moves, and another one does.
            first = r.choice(plain); left = [first] + r.sample([v for v in vs if v not in plain], r.randint(1, 2))
        rest = len(left) < len(vs)
        while left:
            if short: side, left = left, []; first = side[0]
            else: first = left.pop(); side = [first]
            # Mostly variants that have a type in common.
            for v in left[:]:
                if len(side) < 4 and r.random() < (.6 if set(vs[v]) & set(vs[first]) or not vs[first] else .08): side.append(v); left.remove(v)
            common = collections.Counter(vs[first])
            for v in side[1:]: common &= collections.Counter(vs[v])
            names = [(g.name('n'), t) for t in common.elements() if r.random() < .85]; patterns = []; orders = set()
            for v in side:
                at = {}
                for n, t in r.sample(names, len(names)): at[next(i for i in r.sample(range(len(vs[v])), len(vs[v])) if vs[v][i] == t and i not in at)] = n
                patterns.append(v + (f'({", ".join(at.get(i, "_") for i in range(len(vs[v])))})' if vs[v] else '')); orders.add(tuple(at[i] for i, t in enumerate(vs[v]) if i in at and t not in ('int', '&str', '&mut str', '[&str]')))
            # The first pattern decides in which order the names close. If another one has them in another order, two separate arms close them differently.
            g.reversed |= len(orders) > 1
            arms.append((patterns, names))
        return arms, rest
    def when(g, enum, what, kind, loop, depth, value=None):
        arms, rest = g.arms(enum); r = g.r; out = []
        def end(names):
            """The value of an arm, if the whole `when` gives one."""
            if not value: return ''
            good = [n for n, t in names if t == value and kind == 'own' or value == '&str' and (t == '&str' and kind != 'change' or t == 'str' and kind == 'view') or value == 'T' and t == 'T' and kind == 'own']
            return '; ' + (r.choice(good) if good and r.random() < .8 else {'Log': 'log(77)', '&str': 'view', 'str': 'long(78)', 'int': '7', 'T': 'spare.copy()'}[value])
        for patterns, names in arms:
            body = g.does(names, kind, loop, depth) + end(names); body = body.lstrip('; ')
            out += [f'{" | ".join(patterns)} {{ {body} }}'] if g.joined else [f'{p} {{ {body} }}' for p in patterns]
        if rest: out.append(f'_ {{ {(g.does([], kind, loop, depth) + end([])).lstrip("; ")} }}')
        return f'when {what} {{\n        ' + '\n        '.join(out) + '\n    }'
    def function(g, i):
        r = g.r; enum = r.choice(['E', 'E', 'E', 'V', 'V', 'R', 'R', 'G[T]', 'G[T]']); e = enum[0]; kind = r.choice(['own', 'own', 'own', 'view', 'change']); generic = e == 'G'
        l = ['let mut count = 0', 'let mut view = "a view"' if not generic else 'count += 0']
        # Only what is used is declared at the end, so that a list of pointers that nobody uses locks nothing.
        have = {'kept': '[Log]', 'texts': '[str]', 'views': '[&str]', 'muts': '[&mut str]', 'logs': '[&Log]', 'mlogs': '[&mut Log]', 'last': 'Log?', 'rs': '[R]', 'seen_r': '[&R]', 'ts': '[T]', 'seen': '[&T]', 'mts': '[&mut T]'}
        if e == 'V': l.append('let a = long(1000); let b = long(1001); let mut m1 = long(1002); let mut m2 = long(1003)')
        make = {'E': 'make_E(way)', 'R': 'make_R(way)', 'V': 'make_V(way, &a, &b, &mut m1)', 'G': 'make_G(way, xs)'}[e]; again = {'E': 'make_E((way + 3) % 14)', 'R': 'make_R((way + 3) % 9)', 'V': 'make_V((way + 3) % 12, &a, &b, &mut m2)', 'G': 'make_G((way + 3) % 9, xs)'}[e]
        how = r.random(); loop = 0; before = []; first = ''; close = ''
        if how < .45:
            before = [f'let mut e = {make}']; first = {'own': 'e', 'view': r.choice(['&e', 'p']), 'change': r.choice(['&mut e', 'q'])}[kind]
            if first in 'pq': before.append(f'let {first} = {"&" if first == "p" else "&mut "}e')
            if kind == 'own' and r.random() < .25: first = r.choice([make, f'replace(&mut e, {e}.K)'])
        elif how < .6 and e in 'ER': before = [f'let mut h = Has{"R" * (e == "R")}(e: {make}, n: 1)']; first = {'own': 'h.e', 'view': '&h.e', 'change': '&mut h.e'}[kind]
        elif how < .8: before = [f'let mut es = [{make}, {again}]']; first = 'x'; loop = 1; close = {'own': 'for _ in 0..3 { let x = es.pop() else { break };', 'view': 'for x in &es', 'change': 'for x in &mut es'}[kind]
        else:
            before = [f'let mut es = [{make}, {again}]']; first = {'own': r.choice(['(es.pop() else { return })', 'x']), 'view': '&es[1]', 'change': '&mut es[0]'}[kind]
            if first == 'x': before.append('let x = es.pop() else { return }')
            if r.random() < .3 and first != 'x': loop = 1; close = 'for _ in 0..2'
        value = r.choice([None] * 3 + (['T'] if generic else ['Log', '&str', 'str', 'int'])); w = g.when(enum, first, kind, loop, 0, value)
        if value and not generic: w = f'let got = {w}; print(got{".name" if value == "Log" else ""})' if r.random() < .6 else f'let got = {w}' if value != 'Log' else f'kept.push({w})'
        elif value: w = f'let got = {w}; ts.push(got)'
        after = r.sample(AFTER_T if generic else AFTER, r.randint(0, 3)); place = next((p for p in ('h.e', 'es[0]', 'e') if before and p.split('.')[0].split('[')[0] in before[-1 if first not in ('p', 'q') else 0].split('=')[0].split()), 'e')
        if place != 'es[0]' and r.random() < .35 and 'mut e ' in before[0]: after.insert(r.randrange(len(after) + 1), f'e = {again}')
        if r.random() < .3 and not generic and 'mut e ' in before[0]: after.insert(r.randrange(len(after) + 1), f'print(show_{e}(&e))')
        body = [f'{close} {w} }}' if '{' in close else f'{close} {{ {w} }}' if close else w] + after; text = '\n    '.join(body)
        l += [f'let mut {n}: {t} = {"none" if t[-1] == "?" else "[]"}' for n, t in have.items() if re.search(rf'\b{n}\b', text)]
        head = f'fn {{0}}{i}[T](way: int, xs: &mut [T], spare: &T)' if generic else f'fn {{0}}{i}(way: int)'
        return head.format('j' if g.joined else 's') + ' {\n    ' + '\n    '.join(l + before + body) + '\n}\n', e
def call(i, e, which, way):
    if e != 'G': return f'let _ = sync.catch_panic(|| {which}{i}({way}))'
    return '; '.join(f'let _ = sync.catch_panic(|| {{ let mut xs = {xs}; {which}{i}({way}, &mut xs, &{one}) }})' for xs, one in [('[1, 2, 3, 4]', '9'), ('[long(1), long(2), long(3), long(4)]', 'long(9)'), ('["a", "b", "c", "d"]', '"e"')])
def main(ids, e, only=''):
    if only: return 'fn main() {\n' + ''.join(call(i, e[i], only, '0') + '\n' for i in ids) + '}\n'
    return 'fn main() {\n' + ''.join(f'for way in 0..{len(next(v for k, v in ENUMS.items() if k[0] == e[i]))} {{ for joined in [true, false] {{ print("@{i}", way, joined); if joined {{ {call(i, e[i], "j", "way")} }} else {{ {call(i, e[i], "s", "way")} }} }} }}\n' for i in ids) + 'print("@end")\n}\n'

def one(K, D, seed):
    """Gives how many functions there were, how many ran, what is wrong, and the reasons for the refusals."""
    b = f'{D}{seed}'; both = {}; e = {}; rev = {}; why = collections.Counter(); bads = []
    for joined in (True, False):
        for i in range(N): g = Gen(seed * 1000 + i, joined); both[i, joined], e[i] = g.function(i); rev[i] = g.reversed
    refused = {}
    for joined in (True, False):   # which functions does the compiler refuse?
        text = HEAD; at = []
        for i in range(N): at.append((text.count('\n') + 1, i)); text += both[i, joined]
        at.append((text.count('\n') + 1, None))   # an error in `main` is a mistake of this test
        f = f'{b}_{"joined" if joined else "split"}.kr'; open(f, 'w').write(text + main(range(N), e, 'j' if joined else 's')); q, wrong = ask(K, 'check', f, 120)
        if wrong: return N, 0, [wrong], why
        errors = [(m, max(((a, i) for a, i in at if a <= int(l)), default=(0, None))[1]) for m, l in re.findall(r'^error: (.*)\n\s+--> .*?:(\d+):\d+', q.stderr, flags=re.M)]
        if q.returncode and not errors or any(i is None for _, i in errors): return N, 0, [f'STUCK {f} {q.stderr[:300]}'], why
        refused[joined] = {i: m for m, i in reversed(errors)}
    for i in range(N):
        a, c = refused[True].get(i), refused[False].get(i)
        if a: why[re.sub('`[^`]*`', '_', a)[:100]] += 1
        if bool(a) != bool(c): f = f'{b}_differs{i}.kr'; open(f, 'w').write(HEAD + both[i, True] + both[i, False] + main([i], e)); bads.append(f'DIFFERENT ANSWERS {f}: {"joined arms refused: " + a if a else "only separate arms refused: " + c}')
    ids = [i for i in range(N) if i not in refused[True] and i not in refused[False]]; good = len(ids)
    def test(ids, b):
        """Runs these functions. Gives what is wrong, and with which function if that is known."""
        open(b + '.kr', 'w').write(HEAD + ''.join(both[i, j] for i in ids for j in (True, False)) + main(ids, e)); q, wrong = ask(K, 'emit-c', b + '.kr', 120)
        if wrong or q.returncode: return wrong or 'EMIT ' + q.stderr[:300], None
        open(b + '.c', 'w').write(q.stdout)
        c = subprocess.run(['clang', '-std=c11', '-fwrapv', '-fexceptions', *QUIET, '-O1', '-include', 'stdlib.h', '-include', 'stdio.h', '-include', os.path.join(HERE, 'tools', 'track.h'), '-fsanitize=address,undefined', '-fno-sanitize-recover=all', b + '.c', '-o', b, '-lm'], capture_output=True, text=True)
        if c.returncode: return 'CLANG ' + c.stderr[:400], None
        x, wrong = run(b, 120)
        if wrong: return wrong, None
        ended = x.stdout.endswith('@end\n')   # a program that caught a panic ends with 1
        parts = re.split(r'^@(\d+) (\d+) (true|false)\n', x.stdout.removesuffix('@end\n'), flags=re.M)[1:]; runs = [(int(parts[k]), parts[k + 1], parts[k + 2], parts[k + 3]) for k in range(0, len(parts), 4)]
        wrong = ' '.join(re.findall(r'(?:ERROR: |runtime error: ).*', x.stderr))[:200]
        if wrong or not ended or x.returncode not in (0, 1): return wrong or f'EXIT {x.returncode} {x.stderr[-200:]}', runs[-1][0] if runs else None
        lost = set(ids) - {r[0] for r in runs}
        if lost: return 'NOTHING PRINTED', min(lost)
        for (i, way, _, j), (_, _, _, s) in zip(runs[::2], runs[1::2]):
            if j != s and not (rev[i] and sorted(j.split('\n')) == sorted(s.split('\n'))): return f'DIFFERENT OUTPUT with way = {way}', i
        return ('LEAK' if 'LEAKED' in x.stderr else ''), None
    while ids and len(bads) < 8:
        w, k = test(ids, b)
        if not w: break
        if k is None:   # which half has it?
            some = ids
            while len(some) > 1:
                half = some[:len(some) // 2]; some = half if test(half, b + '_h')[0] else some[len(some) // 2:]
            k = some[0]
            if not test([k], b + '_h')[0]: bads.append(f'{w} {b}.kr, but no function has it alone'); break
        ids = [i for i in ids if i != k]; f = f'{b}_bad{k}.kr'; open(f, 'w').write(HEAD + both[k, True] + both[k, False] + main([k], e))
        bads.append(f'{"MEMORY " if "ERROR" in w else ""}{w} {f}')
    for x in ('.kr', '.c', '', '_h', '_h.kr', '_h.c', '_joined.kr', '_split.kr'):
        if os.path.exists(b + x): os.remove(b + x)
    return N, good, bads, why

def tests():
    K, D, SEED, COUNT = sys.argv[1], sys.argv[2] + '/', int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    tried = good = bad = 0; why = collections.Counter()
    with cf.ThreadPoolExecutor(JOBS) as ex:
        for sd, (n, ran, bads, w) in zip(range(SEED, SEED + COUNT), ex.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT))):
            tried += n; good += ran; bad += bool(bads); why += w
            for x in bads: print(sd, x)
    if '-v' in sys.argv:
        for m, n in why.most_common(40): print(n, m)
    print(f'{good} of {tried} functions accepted; {bad} programs with a problem')

if __name__ == '__main__': tests()
