"""Random programs where a value holds two pointers into one struct H, and stores one of them behind the other.

    struct H { a: [&[int]], b: &mut [int] }
    struct FM {
        a: &mut [&[int]]
        b: &mut [int]
        auto fn close(self) { self.a.push(&*self.b) }
    }
    if true { let x = make(&mut hs[0]) }     // now hs[0].a holds a pointer to the data behind hs[0].b
    *hs[0].b = [7, 8, 9]                     // that data is freed
    print(hs[0].a[0])

Each choice of types, places and functions gives three programs:
- wrong: like the one above. The compiler has to refuse it.
- beside: the same, but `b` of the FM leads to a variable of its own. That is safe, so the compiler has to accept it, and it has
  to print the right value. It has the same types and the same store, so the wrong one isn't refused for a mistake in those.
- number: `a` and `b` lead into one H, but `a` leads to something that can't hold a pointer to `b`. That is safe too.

The compiler is stricter than it has to be: it also refuses some of the safe ones. `is_sure` says which ones it has to accept. If it
refuses the `beside` program, the wrong one doesn't say much, so the last line counts only the others.

Usage: storefuzz.py <kraken> <out> <seed> <count> [-v], with 40 choices for each of `count`. `-v` shows why safe programs were refused."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from ask import ask, run, QUIET
from jobs import JOBS

HERE = os.path.dirname(os.path.abspath(__file__))
CHOICES = 40
SHARED = '''import { Deque, Pool, BTreeMap } from "std/collections"
fn long(k: int) -> str { return f"a text that is long enough for the heap {k}" }
struct Pair { s: str, n: int }
struct Sx[T] { v: T }
enum Maybe {
    One([int])
    None
}
'''
ints = lambda k: f'[{k}, {k + 1}, {k + 2}]'
text = lambda k: f'a text that is long enough for the heap {k}'
quoted = lambda k: f'"{text(k)}"'
# What `b` leads to: its type, its value for a number k, and the pointers into it that can be stored. Those have the expression for
# a place B, the type, and what they print, by themselves and in another value.
DATA = {
    'list': ('[int]', ints, [('&B', '&[int]', ints, ints), ('&B[0]', '&int', str, str), ('B[1..]', '&[int]', *[lambda k: f'[{k + 1}, {k + 2}]'] * 2), ('&mut B[0]', '&mut int', str, str)]),
    'str': ('str', lambda k: f'long({k})', [('&B', '&str', text, quoted)]),
    'lists': ('[[int]]', lambda k: f'[{ints(k)}]', [('&B[0]', '&[int]', ints, ints), ('&B[0][0]', '&int', str, str), ('&mut B[0]', '&mut [int]', ints, ints)]),
    'map': ('[int: [int]]', lambda k: f'[5: {ints(k)}]', [('&B[5]', '&[int]', ints, ints)]),
    'struct': ('Pair', lambda k: f'Pair(s: long({k}), n: {k})', [('&B.s', '&str', text, quoted), ('&B.n', '&int', str, str)]),
    'array': ('[str; 2]', lambda k: f'[long(0), long({k})]', [('&B[1]', '&str', text, quoted)]),
    'optional': ('[int]?', ints, [('((&B) else { return })', '&[int]', ints, ints)]),
    'enum': ('Maybe', lambda k: f'Maybe.One({ints(k)})', [('(when &B { One(v) { v } None { return } })', '&[int]', ints, ints)]),
}
# Where it is stored: the type (V is the type of the pointer), the first value, the store of NEW in a place A, what is printed, and that text.
STORES = {
    'list': ('[V]', '[]', 'A.push(NEW)', 'A[0]', lambda t, q: t),
    'optional': ('(V)?', 'none', 'A = NEW', 'A', lambda t, q: q),
    'map': ('[int: V]', '[:]', 'A[1] = NEW', 'A[1]', lambda t, q: t),
    'enum': ('Kept', 'Kept.None', 'A = Kept.Has(NEW)', 'A', lambda t, q: f'Has({q})'),
    'struct': ('Sx[(V)?]', 'Sx(v: none)', 'A.v = NEW', 'A', lambda t, q: f'Sx(v: {q})'),
    'lists': ('[[V]]', '[[]]', 'A[0].push(NEW)', 'A[0][0]', lambda t, q: t),
}
# The same for the programs of the kind `number`. A `&str` can't hold a pointer to data without a `str`.
NUMBERS = {
    'ints': ('[int]', '[]', 'A.push(41)', 'A[0]', '41'),
    'strs': ('[str]', '[]', 'A.push(long(1))', 'A[0]', text(1)),
    'int': ('int', '1', 'A = 42', 'A', '42'),
    'views': ('[&str]', '[]', 'A.push("word")', 'A[0]', 'word'),
}
# What can be around something: the type, the value, and the way from the place to what is in it.
AROUND = {
    'struct': ('Sx[{}]', 'Sx(v: {})', '{}.v'),
    'list': ('[{}]', '[{}]', '{}[0]'),
    'array': ('[{}; 1]', '[{}]', '{}[0]'),
    'map': ('[int: {}]', '[1: {}]', '{}[1]'),
    'mut': ('&mut ({})', None, '(*{})'),
}
# Where all of that is. HS is the type of it, and `at` leads to it.
PLACES = {
    'variable': ('HS', 'NEW', [], None),
    'recursive': ('Tree', 'Tree(v: [], kids: [Tree(v: [NEW], kids: [])])', [], 'hs.kids[0].v[0]'),
    'optional': ('(HS)?', 'NEW', [], '(&mut hs) else { return }'),
    'enum': ('Eh', 'Eh.Has(NEW)', [], 'when &mut hs { Has(h) { h } None { return } }'),
    'deque': ('Deque[HS]', 'Deque.new()', ['hs.push_back(NEW)'], 'hs.get_mut(0) else { return }'),
    'pool': ('Pool[HS]', 'Pool.new()', ['let id = hs.insert(NEW)'], 'hs.get_mut(&id) else { return }'),
    'btree': ('BTreeMap[int, HS]', 'BTreeMap.new()', ['let key = 1', 'let _ = hs.insert(1, NEW)'], 'hs.get_mut(&key) else { return }'),
}
# How the FM holds the two pointers PA and PB (of the types TA and TB): its definition, its type, its value, and STORE with the two of X.
HOLDERS = {
    'fields': ('struct FM {\n    a: TA\n    b: TB\nCLOSE}\n', 'FM', 'FM(a: PA, b: PB)', ('X.a', 'X.b'), 'STORE'),
    'structs': ('struct Ka { p: TA }\nstruct Kb { p: TB }\nstruct FM {\n    a: Ka\n    b: Kb\nCLOSE}\n', 'FM', 'FM(a: Ka(p: PA), b: Kb(p: PB))', ('X.a.p', 'X.b.p'), 'STORE'),
    'generic': ('struct FM[T] {\n    a: TA\n    b: T\n}\n', 'FM[TB]', 'FM(a: PA, b: PB)', ('X.a', 'X.b'), 'STORE'),
    'enums': ('enum Side {\n    L(TA)\n    R(TB)\n}\nstruct FM { a: Side, b: Side }\n', 'FM', 'FM(a: Side.L(PA), b: Side.R(PB))', ('a', 'b'),
              'when X.a { L(a) { when X.b { R(b) { STORE } _ { } } } _ { } }'),
    'lists': ('struct FM { a: [TA], b: [TB] }\n', 'FM', 'FM(a: [PA], b: [PB])', ('a', 'b'),
              'let mut all = X.a; let mut others = X.b; let a = all.pop() else { return }; let b = others.pop() else { return }; STORE'),
}
# What stores it, with E for the FM.
USES = {
    'close': 'if true { let x = E }', 'outer close': 'if true { let x = Outer(m: E) }', 'method': 'E.shut()', 'function': 'take(E)',
    'function value': 'if true { let f: fn(FMT) = take; f(E) }', 'two parameters': 'if true { let x = E; two(x.a, x.b) }',
}
# What `make` gives back, and how E comes out of the CALL.
RESULTS = {
    'value': ('FMT', '', 'return FMV', 'CALL', ''), 'optional': ('FMT?', '', 'return FMV', 'y', 'let y = CALL else { return }'),
    'fails': ('FMT', ' fails int', 'return FMV', 'y', 'let y = CALL else { return }'),
    'list': ('[FMT]', '', 'return [FMV]', 'y', 'let mut ys = CALL; let y = ys.pop() else { return }'),
}
NAMES = re.compile(r'\b(FM|Ka|Kb|Side|Outer|H|Eh|Kept|Tree|make|take|two|put|go)\b')

def pick(r):
    """The choices for one group of three programs."""
    some = lambda weights: r.choices([0, 1, 2], weights)[0]
    around = lambda n: [r.choices(list(AROUND), [2, 2, 2, 2, 1])[0] for _ in range(n)]
    c = {'data': r.choice(list(DATA)), 'store': r.choice(list(STORES))}
    c['number'] = r.choice([n for n in NUMBERS if n != 'views' or 'str' not in DATA[c['data']][0] and c['data'] != 'struct'])
    c['way'] = r.randrange(len(DATA[c['data']][2]))
    # Half of the time a field of H is a `&mut`: that makes a pointer into the item, and one that goes through it.
    for f in 'ab': c['in ' + f] = ['mut'] * (r.random() < (0.1 if f == 'a' else 0.6)) + around(some([6, 3, 1]))
    # The pointer in the FM leads to the first part of the way. The store goes the rest of it.
    for f in 'ab': c['cut ' + f] = 0 if not c['in ' + f] else 1 if c['in ' + f][0] == 'mut' and r.random() < 0.8 else r.randint(0, len(c['in ' + f]))
    c['holder'] = r.choices(list(HOLDERS), [6, 1, 1, 1, 1])[0]
    c['use'] = r.choice(['close', 'close', *USES] if c['holder'] == 'fields' else ['close', 'method', 'function'] if c['holder'] == 'structs' else ['function', 'function value'])
    c['result'] = r.choices(list(RESULTS), [5, 1, 1, 1])[0]; c['make'] = r.choices(['name', 'function value'], [4, 1])[0]
    c['place'] = r.choices(list(PLACES), [6, 1, 1, 1, 1, 1, 1])[0]; c['around'] = around(some([1, 4, 2]))
    # A pointer to the H that is in a variable makes the compiler stricter, but one that is a parameter doesn't.
    c['where'] = r.choices(['here', 'part', 'all'], [1, 6, 1] if gets_pointer(c) or 'mut' in c['around'] else [6, 3, 1])[0]
    c['view'] = '&mut' in DATA[c['data']][2][c['way']][1] or r.random() < 0.8
    if c['place'] == 'optional' and c['around'][:1] == ['mut']: c['place'] = 'enum'   # a pointer into it would be the `&mut` itself
    if c['where'] == 'all' and (not c['around'] or c['place'] != 'variable'): c['where'] = 'part'
    c['level'] = r.random(); c['again'] = r.random() < 0.3   # gets a new pointer after the store
    c['from h'] = r.random() < 0.3   # else `make` says which fields it takes the pointers from
    return c

def gets_pointer(c): return PLACES[c['place']][3] is not None and c['place'] != 'recursive'

def type_in(ways, t):
    for w in reversed(ways): t = AROUND[w][0].format(t)
    return t
def value_in(ways, t, v, name, lines):
    """The value `v` of the type `t` with all of `ways` around it. What is behind a `&mut` gets a variable."""
    for n, w in reversed(list(enumerate(ways))):
        if w == 'mut': lines.append(f'let mut {name}{n}: {t} = {v}'); v = f'&mut {name}{n}'
        elif w == 'struct' and ';' in t: lines.append(f'let {name}{n}: {t} = {v}'); v = f'Sx(v: {name}{n})'   # else it would be a list
        else: v = AROUND[w][1].format(v)
        t = AROUND[w][0].format(t)
    return v
def way_in(ways, place):
    for w in ways: place = AROUND[w][2].format(place)
    return place

def program(c, kind, i):
    """The text of one program, without what all of them share, and what it has to print."""
    bt, bv, points = DATA[c['data']]; B, V, shown, inside = points[c['way']]
    if kind == 'number': at, a1, put, read, want = NUMBERS[c['number']]
    else: at, a1, put, read, want = STORES[c['store']]; at = at.replace('V', V); want = want(shown(4), inside(4))
    ia, ib, ca, cb = c['in a'], c['in b'], c['cut a'], c['cut b']; lines = []
    ta, tb = type_in(ia[ca:], at), type_in(ib[cb:], bt); TA, TB = f'&mut ({ta})', ('&mut' if c['view'] else '&') + f' ({tb})'
    store = lambda a, b: put.replace('NEW', B.replace('B', way_in(ib[cb:], f'(*{b})'))).replace('A', way_in(ia[ca:], f'(*{a})'), 1)
    shape, FMT, FMV, two, body = HOLDERS[c['holder']]; held = lambda x: body.replace('X', x).replace('STORE', store(*[p.replace('X', x) for p in two]))
    use = c['use']; inner = {'close': '    auto fn close(self) { ' + held('self') + ' }\n', 'method': '    fn shut(self) { ' + held('self') + ' }\n'}.get(use, '')
    S = f'enum Kept {{\n    Has({V})\n    None\n}}\n' + shape.replace('CLOSE', inner).replace('TA', TA).replace('TB', TB); FMT = FMT.replace('TB', TB)
    if use == 'outer close': S += 'struct Outer {\n    m: FM\n    auto fn close(self) { ' + held('self.m') + ' }\n}\n'
    if use in ('function', 'function value'): S += f'fn take(x: {FMT}) {{ {held("x")} }}\n'
    if use == 'two parameters': S += f'fn two(a: {TA}{" from b" if kind != "number" else ""}, b: {TB}) {{ {store("a", "b")} }}\n'
    S += f'struct H {{\n    a: {type_in(ia, at)}\n    b: {type_in(ib, bt)}\n}}\n'
    HS = type_in(c['around'], 'H'); S += f'enum Eh {{\n    Has({HS})\n    None\n}}\nstruct Tree {{ v: [{HS}], kids: [Tree] }}\n'
    # The function that makes the FM. `o` is the variable of its own.
    beside = kind == 'beside'; rt, fails, back, E, before = RESULTS[c['result']]; rt = rt.replace('FMT', FMT)
    FMV = FMV.replace('PA', '&mut ' + way_in(ia[:ca], 'h.a')).replace('PB', 'o' if beside else TB.split(' (')[0] + ' ' + way_in(ib[:cb], 'h.b'))
    head = f'(h: &mut H{", o: " + TB if beside else ""}) -> {rt} from {"h.a, o" if beside else "h" if c["from h"] else "h.a, h.b"}{fails}'
    S += f'fn make{head} {{ {back.replace("FMV", FMV)} }}\n'
    # The use of it.
    def used(to, other):
        call = f'make({to}{", " + other if beside else ""})'; first = ''
        if c['make'] == 'function value': first = f'let m: fn{head} = make; '; call = 'm' + call[4:]
        text = USES[use].replace('FMT', FMT).replace('E', E); first += before + '; ' * bool(before)
        text = first.replace('CALL', call) + text.replace('CALL', call)
        return f'if true {{ {text} }}' if first else text
    mine = ('&mut' if c['view'] else '&') + ' other'
    if beside: lines.append(f'let mut other: {tb} = {value_in(ib[cb:], bt, bv(4), "far_o", lines)}')
    new = f'H(a: {value_in(ia, at, a1, "far_a", lines)}, b: {value_in(ib, bt, bv(1), "far_b", lines)})'; new = value_in(c['around'], 'H', new, 'far_h', lines)
    pt, pv, more, get = PLACES[c['place']]; lines.append(f'let mut hs: {pt.replace("HS", HS)} = {pv.replace("NEW", new)}'); lines += [m.replace('NEW', new) for m in more]
    def reach(n):
        """The place of the H, after a line that gets a pointer to it if it needs one."""
        if not get: return way_in(c['around'], 'hs')
        if c['place'] == 'recursive': return way_in(c['around'], get)
        if n == 1 or c['again']: lines.append(f'let at{n} = {get}')
        return way_in(c['around'], f'(*at{n if c["again"] else 1})')
    h = reach(1); own = ', o' if beside else ''; o = (' from o' if beside else '', f', o: {TB}' if beside else '')
    if c['where'] == 'here': lines.append(used('&mut ' + h, mine))
    elif c['where'] == 'part': S += f'fn put(h: &mut H{o[0]}{o[1]}) {{ {used("h", "o")} }}\n'; lines.append(f'put(&mut {h}{", " + mine if beside else ""})')
    else: S += f'fn put(hs: &mut ({HS}){o[0]}{o[1]}) {{ {used("&mut " + way_in(c["around"], "(*hs)"), "o")} }}\n'; lines.append(f'put(&mut hs{", " + mine if beside else ""})')
    # Now the data behind `b` gets a new value: all of it, or a part that has the data in it.
    last = max([n + 1 for n, w in enumerate(ib) if w == 'mut'], default=0); level = last + int(c['level'] * (len(ib) - last + 1))
    lines.append(f'{way_in(ib[:level], reach(2) + ".b")} = {value_in(ib[level:], bt, bv(7), "far_n", lines)}')
    lines.append('print(' + read.replace('A', way_in(ia, reach(3) + '.a'), 1) + ')')
    S += 'fn go() {\n    ' + '\n    '.join(lines) + '\n}\n'
    return NAMES.sub(rf'\1_{i}', S), want

def write(name, text): open(name, 'w').write(text); return name
def all_of(D, name, programs, main=True):
    """One file with many programs. Gives its name, and the lines where each of them starts."""
    out = SHARED; starts = {}
    for i, text in programs.items(): starts[i] = out.count('\n') + 1; out += text
    return write(f'{D}/{name}.kr', out + 'fn main() {\n' + ''.join(f'    print("@{i}")\n    go_{i}()\n' for i in programs if main) + '    print("@end")\n}\n'), starts
def errors(K, f, starts):
    """The errors of `kraken check` by program."""
    q, wrong = ask(K, 'check', f); found = collections.defaultdict(list)
    for e in re.split(r'^(?=error: )', q.stderr if q else '', flags=re.M)[1:]:
        # An error in the code of the library also shows the call, after `:::`.
        at = re.search(rf'^ *(?:-->|:::) (?:.*/)?{re.escape(os.path.basename(f))}:(\d+):', e, re.M)
        own = [i for i, s in starts.items() if at and s <= int(at.group(1))]; found[own[-1] if own else None].append(e.split('\n')[0][7:])
    return found, wrong, bool(q) and q.returncode == 0

def build_and_run(K, f):
    """Gives the output of the program, and what is wrong."""
    q, wrong = ask(K, 'emit-c', f); b = f[:-3]
    if wrong or q.returncode: return '', wrong or f'EMIT FAIL {q.stderr[:300]}'
    flags = ['-std=c11', '-fwrapv', '-fexceptions', *QUIET, '-O1', '-fsanitize=address,undefined', '-fno-sanitize-recover=all']
    x = subprocess.run(['clang', *flags, '-include', os.path.join(HERE, 'tools', 'track.h'), write(b + '.c', q.stdout), '-o', b, '-lm'], capture_output=True, text=True, errors='replace')
    if x.returncode: return '', f'C ERROR {" ".join(re.findall(r"error: .*", x.stderr))[:300]}'
    x, wrong = run(b); os.remove(b); os.remove(b + '.c')
    if wrong: return '', wrong
    if x.returncode: return x.stdout, 'STOPPED ' + (' '.join(re.findall(r'(?:ERROR: |runtime error: |panic: ).*', x.stderr))[:200] or f'EXIT {x.returncode} {x.stderr[:200]}') + ' LEAKED' * ('LEAKED' in x.stderr)
    return x.stdout, 'LEAK ' + x.stderr[:100] if 'LEAKED' in x.stderr else ''

def build_as_users_do(K, f, how='--release'):
    """The same for a program that `kraken build` makes, without the address checker. The output keeps its `\\r`."""
    b = f[:-3] + how
    try: q = subprocess.run([K, 'build', how, '-o', b, f], capture_output=True, text=True, errors='replace', timeout=300)
    except subprocess.TimeoutExpired: return '', f'BUILD {how} gave no answer in 300 s'
    if q.returncode: return '', f'BUILD {how} fails: {q.stderr[:300]}'
    try: x = subprocess.run([b], capture_output=True, timeout=60)
    except subprocess.TimeoutExpired: return '', f'RUN {how} did not end in 60 s'
    finally: os.remove(b)
    return x.stdout.decode(errors='replace'), f'STOPPED {how} with {x.returncode}: {x.stderr.decode(errors="replace")[:200]}' if x.returncode else ''


def is_sure(c, kind):
    """Does the compiler have to accept this safe program? It is stricter than it has to be for the others, and may accept them later."""
    points, two, part = DATA[c['data']][2][c['way']][1], c['use'] == 'two parameters', c['where'] == 'part'
    if 'mut' in c['in a'] or 'mut' in c['in b'][c['cut b']:] or c['place'] == 'btree': return False
    if c['place'] == 'deque' and c['in b'].count('mut') > 1: return False   # `push_back` can't take a `&mut` that leads to another one
    if not part and (c['where'] == 'all' or 'mut' in c['around'] or gets_pointer(c)): return False
    if kind == 'number': return c['number'] != 'views' or c['view'] and not (part and (two or c['from h']))
    if points == '&int' and 'map' in [c['store'], *c['in a']]: return False   # it could point to a key of that map
    # A new pointer after the store, when the H is behind a `&mut` in a place that needs a pointer: these two are refused
    if c['again'] and gets_pointer(c) and (points == '&int' and {'map', 'mut'} <= {*c['around']} or c['around'].count('mut') > 1): return False
    return not two and not ('&mut' in points and (part or c['cut a'] and (c['holder'] == 'enums' or 'list' in (c['result'], c['holder'][:4]))))

def one(K, D, seed):
    r = random.Random(seed); cs = [pick(r) for _ in range(CHOICES)]; bad = []; n = collections.Counter(); why = []; kept = {}
    for kind in ('beside', 'number'):
        all_ = {i: program(c, kind, i) for i, c in enumerate(cs)}; left = dict(all_); name = f'{seed}_{kind}'
        while left:
            f, starts = all_of(D, name, {i: t for i, (t, _) in left.items()}); found, wrong, ok = errors(K, f, starts)
            if wrong or ok: break
            if not any(i in left for i in found): wrong = 'REFUSED without an error in one of the programs'; break
            for i in found:
                if i not in left: continue
                sure = is_sure(cs[i], kind); left.pop(i); why.append((kind, cs[i], found[i][0], sure))
                if sure: g, _ = all_of(D, f'{name}_{i}', {i: all_[i][0]}); bad.append(f'{seed} REFUSED a safe program, {g}: {found[i][0]}')
        n[kind] = len(left); n['safe'] += len(all_); n['good'] += len(left); kept[kind] = left
        if wrong: bad.append(f'{seed} {wrong}'); continue
        if not left: continue
        out, wrong = build_and_run(K, f); parts = dict(p.split('\n', 1) for p in out.split('@')[1:] if '\n' in p)
        if wrong: bad.append(f'{seed} {wrong} in {f}')
        elif 'end' not in parts: bad.append(f'{seed} NOTHING PRINTED at the end of {f}')
        else: bad += [f'{seed} WRONG answer in {kind} {i} of {f}: {parts.get(str(i), "")[:80]!r}, not {want!r}' for i, (_, want) in left.items() if parts.get(str(i)) != want + '\n']
    # Each of the wrong ones needs an error of its own. One without can be hidden by another error, so it is checked again by itself.
    all_ = {i: program(c, 'wrong', i)[0] for i, c in enumerate(cs)}; f, starts = all_of(D, f'{seed}_wrong', all_); found, wrong, _ = errors(K, f, starts)
    if wrong: bad.append(f'{seed} {wrong}')
    for i, text in all_.items():
        if i in found or wrong: n['wrong'] += i in kept['beside']; continue
        g, starts = all_of(D, f'{seed}_wrong_{i}', {i: text}); again, crash, ok = errors(K, g, starts)
        if ok: out, end = build_and_run(K, g); bad.append(f'{seed} ACCEPTED a wrong program, {g}: ' + (end or 'it prints ' + repr(out[:80])))
        elif crash: bad.append(f'{seed} {crash}')
        else: os.remove(g); n['wrong'] += i in kept['beside']
    return n, bad, why

if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT)))
    n = sum((x for x, _, _ in results), collections.Counter()); bad = [b for _, bs, _ in results for b in bs]
    for b in bad: print(b)
    if '-v' in sys.argv:
        for kind, c, e, sure in (w for _, _, ws in results for w in ws): print('refused', 'SURE' if sure else 'known', kind, re.sub(r'`[^`]*`', '_', e)[:90], {k: v for k, v in c.items() if k not in ('level', 'way')})
    print(f'{n["good"]} of {n["safe"]} safe programs accepted, and {n["wrong"]} wrong ones refused where the same program with another variable is fine; {len(bad)} programs with a problem')
