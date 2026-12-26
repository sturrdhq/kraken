"""Random programs that move fields out of structs, in branches and loops and on ways out of a function.

A small interpreter in this file says what each program prints, with every value that closes, in order. It stops at a
use of something that was moved away. So an accepted program has to print the same and may never stop there, and a program
without branches has to be refused if the interpreter stops.

usage: movefuzz.py <kraken> <out> <seed> <count> [--whole]     --whole moves only whole variables"""
import concurrent.futures as cf, os, random, re, subprocess, sys
from padfuzz import run
from jobs import JOBS
WHOLE = '--whole' in sys.argv
BITS = 3

class Gone(Exception): pass
class Unknown(Exception): pass
class Leave(Exception): pass
class Break(Exception): pass
class Continue(Exception): pass

# ---- values: ['N', name] | ['S', text] | ['O', value or None] | ['L', [values]] | [struct name, {field: value or None}]
class Gen:
    def __init__(s, seed):
        r = s.r = random.Random(seed); s.straight = seed % 3 == 0; s.count = 0; s.bit = 0; s.rounds = []; s.gone = set(); s.types = {}; s.careful = r.random() < .85
        s.structs = {}
        for i in range(r.randint(2, 4)):
            known = ['N', 'N', 'S', 'O', 'L'] + list(s.structs) * 3
            s.structs[f'T{i}'] = ([(f, r.choice(known)) for f in 'abcd'[:r.randint(2, 4)]], r.random() < .15)
        s.env = []; s.params = []
        for i in range(r.randint(1, 2)): s.params.append((f'p{i}', r.choice(list(s.structs))))
        s.env = [(n, t, False) for n, t in s.params]; s.types = dict(s.params)
        first = [s.fresh() for _ in range(r.randint(1, 3))]
        s.main = first + s.block(r.randint(5, 10), 0, False)
    def fresh(s):
        """A variable with a new struct."""
        t = s.r.choice(list(s.structs)); e = ('make', t, s.name()); n = s.name(); s.new(n, t); return ('let', n, t, e)
    def name(s): s.count += 1; return f'v{s.count}'
    def paths(s, t, movable):
        """Every path to a `t`. Through a struct that closes itself only for reading."""
        out = []
        def walk(p, u, ok, depth):
            if (t is None or u == t) and (ok or not movable): out.append((p, u))
            if u in s.structs and depth < 4 and not (WHOLE and movable):
                fields, closes = s.structs[u]
                for f, v in fields: walk(p + [f], v, ok and not closes, depth + 1)
        for n, u, _ in s.env: walk([n], u, True, 0)
        return out
    def there(s, p, around=False):
        """Whether nothing at `p` may have moved, or with `around`, nothing that `p` is in."""
        p = tuple(p); over = lambda g: p[:len(g)] == g
        return not s.careful or not any((over(g) and len(g) < len(p)) if around else (over(g) or g[:len(p)] == p) for g in s.gone)
    def expr(s, t, depth=0):
        r = s.r; k = r.random()
        if k < .74 and (ps := [p for p in s.paths(t, True) if s.there(p[0])]):
            deep = [p for p in ps if len(p[0]) > 1]
            p = r.choice(deep if deep and r.random() < .75 else ps)[0]; s.gone.add(tuple(p)); return ('path', p, t)
        if depth < 2:
            if k > .94: return ('id', t, s.expr(t, depth + 1))
            if k > .90 and not s.straight: return ('if', s.cond(), s.expr(t, depth + 1), s.expr(t, depth + 1))
            if k > .84 and t in s.structs: return ('new', t, [(f, s.expr(u, depth + 1)) for f, u in s.structs[t][0]])
            if k > .72 and not WHOLE:
                own = [(u, f) for u, (fs, c) in s.structs.items() for f, v in fs if v == t and not c]
                if own:
                    u, f = r.choice(own); return ('method' if r.random() < .4 else 'part', s.expr(u, depth + 1) if r.random() < .3 else ('make', u, s.name()), f, t, u)
        return ('make', t, s.name())
    def cond(s):
        """A parameter, which stays the same in the whole call, or something that changes with the round of a loop."""
        if s.rounds and s.r.random() < .6: v, n = s.r.choice(s.rounds); return f'{v} == {s.r.randrange(n)}'
        s.bit = (s.bit + 1) % BITS; return f'k{s.bit if s.r.random() < .8 else s.r.randrange(BITS)}'
    def block(s, n, depth, loop, first=False):
        saved = len(s.env); out = [s.fresh()] if first else []; out += [s.stmt(depth, loop) for _ in range(n)]; del s.env[saved:]; return out
    def new(s, n, t): s.env.append((n, t, True)); s.types[n] = t
    def back(s, p): s.gone = {g for g in s.gone if g[:len(p)] != tuple(p)}
    def type_at(s, p):
        t = s.types[p[0]]
        for f in p[1:]: t = dict(s.structs[t][0])[f]
        return t
    def branches(s, *gens):
        before, after = set(s.gone), set(); out = []
        for g in gens:
            s.gone = set(before); b = g(); out.append(b)
            if not (b and b[-1][0] in ('return', 'break', 'continue')): after |= s.gone
        s.gone = after or before; return out
    def stmt(s, depth, loop):
        r = s.r; k = r.random(); 
        def anyt():
            ps = [t for p, t in s.paths(None, True) if len(p) > 1 and s.there(p)]
            return r.choice(ps) if ps and r.random() < .8 else r.choice(list(s.structs) * 2 + ['N', 'S', 'O', 'L'])
        if not s.straight and depth < 3:
            if k < .18: c = s.cond(); a, b = s.branches(lambda: s.block(r.randint(1, 3), depth + 1, loop), lambda: s.block(r.randint(0, 2), depth + 1, loop)); return ('ifs', c, a, b)
            if k < .28:
                n = r.randint(1, 3); s.count += 1; v = f'i{s.count}'; s.rounds.append((v, n)); before = set(s.gone); outside = {n for n, _, m in s.env if m}; b = s.block(r.randint(2, 5), depth + 1, True, r.random() < .7)
                for g in sorted(s.gone - before):
                    # What moved out of a variable outside has to come back for the next round.
                    if g[0] in outside and s.there(g, True): b.append(('set', list(g), s.type_at(g), ('make', s.type_at(g), s.name()))); s.back(g)
                s.rounds.pop(); return ('for', v, n, b)
            if k < .32 and loop: return ('ifs', s.cond(), [(r.choice(['break', 'continue']),)], [])
            if k < .33: return ('ifs', s.cond(), [('return',)], [])
        if k < .48:
            t = anyt(); e = s.expr(t); n = s.name(); s.new(n, t); return ('let', n, t, e)
        if k < .70:
            ps = [p for p in s.paths(None, False) if next(m for n, _, m in s.env if n == p[0][0]) and (not WHOLE or len(p[0]) == 1)]
            ps = [p for p in ps if s.there(p[0], True)]; lost = [p for p in ps if tuple(p[0]) in s.gone]
            if ps: p, t = r.choice(lost if lost and r.random() < .5 else ps); e = s.expr(t); s.back(p); return ('set', p, t, e)
        if k < .78: t = anyt(); return ('eat', t, s.expr(t))
        if k < .84: t, u = anyt(), anyt(); return ('two', t, u, s.expr(t), s.expr(u))
        if k < .88: t = anyt(); return ('try', t, s.expr(t), s.cond())
        if k < .91 and not s.straight: t = anyt(); return ('and', s.cond(), t, s.expr(t))
        if k < .93:
            ps = [p for p in s.paths(None, False) if next(m for n, _, m in s.env if n == p[0][0])]
            ps = [p for p in ps if s.there(p[0])]
            if ps: p, t = r.choice(ps); n = s.name(); e = s.expr(t); s.new(n, t); return ('replace', n, p, t, e)
        ps = [p for p in s.paths('N', False) + s.paths('S', False) if s.there(p[0])]
        if ps: return ('show', *r.choice(ps))
        return ('eat', 'N', ('make', 'N', s.name()))

# ---- as text, one statement per line where possible, so that a refused line can go
TY = {'N': 'N', 'S': 'str', 'O': 'N?', 'L': '[N]'}
ty = lambda t: TY.get(t, t)
class Text:
    def __init__(s, g):
        s.g = g; s.lines = []; s.owner = []
        for l in ['struct N { name: str', '    auto fn close(self) { print("close", self.name) }', '}', 'fn mkN(t: &str) -> N { return N(name: str(t)) }',
                  'fn mkS(t: &str) -> str { return str(t) }', 'fn mkO(t: &str) -> N? { return mkN(t) }', 'fn mkL(t: &str) -> [N] { return [mkN(f"{t}[0]"), mkN(f"{t}[1]")] }',
                  'fn id[Q](v: Q) -> Q { return v }', 'fn may(bad: bool) -> int fails str { if bad { fail str("no") }; return 2 }']: s.put(l)
        for t, (fs, closes) in g.structs.items():
            s.put(f'struct {t} {{ ' + ', '.join(f'{f}: {ty(u)}' for f, u in fs))
            if closes: s.put(f'    auto fn close(self) {{ print("close {t}") }}')
            elif not WHOLE:
                for f, u in fs: s.put(f'    fn take_{f}(self) -> {ty(u)} {{ return self.{f} }}')
            s.put('}'); s.put(f'fn mk{t}(t: &str) -> {t} {{ return {t}(' + ', '.join(f'{f}: mk{u}(f"{{t}}.{f}")' for f, u in fs) + ') }')
        for t in [*TY, *g.structs]:
            s.put(f'fn eat{t}(v: {ty(t)}) -> bool {{ print("eat {t}"); return true }}'); s.put(f'fn eatk{t}(v: {ty(t)}, k: int) {{ print("eatk {t}", k) }}')
        for t, u in sorted({(x[1], x[2]) for x in nodes(g.main) if x[0] == 'two'}): s.put(f'fn two{t}{u}(v: {ty(t)}, w: {ty(u)}) {{ print("two {t} {u}") }}')
        bits = ', '.join(f'k{i}: bool' for i in range(BITS)); s.put('fn go(' + ', '.join(f'{n}: {t}' for n, t in g.params) + f', {bits}) -> int fails str {{')
        s.body(g.main, 1); s.put('    print("end")'); s.put('    return 1'); s.put('}'); s.put('fn main() {')
        for k in range(2 ** BITS):
            args = ', '.join([f'mk{t}("{n}")' for n, t in g.params] + [str(bool(k >> i & 1)).lower() for i in range(BITS)]); s.put(f'    print(go({args}) else 0)')
        s.put('}')
    def put(s, l, owner=None): s.lines.append(l); s.owner.append(owner)
    def body(s, b, d):
        for i, x in enumerate(b):
            pad, own = '    ' * d, (b, x); e = s.e
            if x[0] == 'ifs':
                s.put(f'{pad}if {x[1]} {{', own); s.body(x[2], d + 1)
                if x[3]: s.put(pad + '} else {', own); s.body(x[3], d + 1)
                s.put(pad + '}', own)
            elif x[0] == 'for': s.put(f'{pad}for {x[1]} in 0..{x[2]} {{', own); s.body(x[3], d + 1); s.put(pad + '}', own)
            else: s.put(pad + {'break': lambda: 'break', 'continue': lambda: 'continue', 'return': lambda: 'return 7',
                    'let': lambda: f'let mut {x[1]} = {e(x[3])}', 'set': lambda: f'{".".join(x[1])} = {e(x[3])}', 'eat': lambda: f'eat{x[1]}({e(x[2])})',
                    'two': lambda: f'two{x[1]}{x[2]}({e(x[3])}, {e(x[4])})', 'try': lambda: f'eatk{x[1]}({e(x[2])}, try may({x[3]}))',
                    'and': lambda: f'print({x[1]} && eat{x[2]}({e(x[3])}))', 'replace': lambda: f'let mut {x[1]} = replace(&mut {".".join(x[2])}, {e(x[4])})',
                    'show': lambda: f'print({".".join(x[1])}{".name" if x[2] == "N" else ""})'}[x[0]](), own)
    def e(s, x):
        e = s.e
        return {'path': lambda: '.'.join(x[1]), 'make': lambda: f'mk{x[1]}("{x[2]}")', 'id': lambda: f'id({e(x[2])})', 'if': lambda: f'({x[1]} ? {e(x[2])} : {e(x[3])})',
                'new': lambda: f'{x[1]}(' + ', '.join(f'{f}: {e(v)}' for f, v in x[2]) + ')', 'part': lambda: f'{e(x[1])}.{x[2]}', 'method': lambda: f'{e(x[1])}.take_{x[2]}()'}[x[0]]()
def nodes(b):
    for x in b:
        yield x
        for y in x:
            if isinstance(y, list): yield from (z for z in nodes([w for w in y if isinstance(w, tuple)]))

# ---- the interpreter
class Run:
    def __init__(s, g, k): s.g = g; s.k = k; s.out = []; s.scopes = []; s.temps = []; s.rounds = {}
    def bit(s, c):
        if c[0] == 'k': return s.k >> int(c[1:]) & 1
        v, n = c.split(' == '); return s.rounds[v] == int(n)
    def make(s, t, n):
        if t in 'NS': return [t, n]
        if t == 'O': return ['O', ['N', n]]
        if t == 'L': return ['L', [['N', n + '[0]'], ['N', n + '[1]']]]
        return [t, {f: s.make(u, f'{n}.{f}') for f, u in s.g.structs[t][0]}]
    def close(s, v):
        if v is None or v[0] == 'S': return
        if v[0] == 'N': s.out.append(f'close {v[1]}')
        elif v[0] == 'O': s.close(v[1])
        elif v[0] == 'L': [s.close(x) for x in v[1]]
        else:
            if s.g.structs[v[0]][1]: s.out.append(f'close {v[0]}')
            for x in v[1].values(): s.close(x)
    def whole(s, v):
        if v is None: raise Gone
        if v[0] in s.g.structs: [s.whole(x) for x in v[1].values()]
    def at(s, path):
        """The box that holds the value at `path`, and its key there. Everything around it has to be there."""
        box = next((b for b in reversed(s.scopes) if path[0] in b), None); key = path[0]
        if box is None: raise Unknown
        for f in path[1:]:
            if box[key] is None: raise Gone
            box, key = box[key][1], f
        return box, key
    def temp(s, v): cell = [v]; s.temps[-1].append(cell); return cell
    def use(s, cell): v = cell[0]; cell[0] = None; return v
    def end(s, temps):
        for c in reversed(temps): s.close(c[0]); c[0] = None
    def e(s, x):
        k = x[0]
        if k == 'path':
            box, key = s.at(x[1]); s.whole(box[key]); v = box[key]; box[key] = None; return s.temp(v)
        if k == 'make': return s.temp(s.make(x[1], x[2]))
        if k == 'id': return s.temp(s.use(s.e(x[2])))
        if k == 'if': return s.temp(s.use(s.e(x[2] if s.bit(x[1]) else x[3])))
        if k == 'new': cells = [(f, s.e(v)) for f, v in x[2]]; return s.temp([x[1], {f: s.use(c) for f, c in cells}])
        if k == 'part':
            if x[1][0] == 'path': return s.e(('path', x[1][1] + [x[2]], x[3]))
            if x[1][0] == 'part':
                chain = []; y = x
                while y[0] == 'part': chain.insert(0, y[2]); y = y[1]
                if y[0] == 'path': return s.e(('path', y[1] + chain, x[3]))
                v = s.e(y)[0]
                for f in chain[:-1]: v = v[1][f]
                w = v[1][chain[-1]]; v[1][chain[-1]] = None; return s.temp(w)
            v = s.e(x[1])[0]; w = v[1][x[2]]; v[1][x[2]] = None; return s.temp(w)
        if k == 'method': v = s.use(s.e(x[1])); w = v[1][x[2]]; v[1][x[2]] = None; s.close(v); return s.temp(w)
    def stmt(s, x):
        k = x[0]; bit = s.bit
        if k == 'ifs': return s.block(x[2] if bit(x[1]) else x[3])
        if k == 'for':
            for i in range(x[2]):
                s.rounds[x[1]] = i
                try: s.block(x[3])
                except Break: break
                except Continue: pass
            return
        if k == 'break': raise Break
        if k == 'continue': raise Continue
        if k == 'return': raise Leave(7)
        s.temps.append([]); new = None
        try:
            if k == 'let': new = (x[1], s.use(s.e(x[3])))
            elif k == 'set':
                box, key = s.at(x[1]); c = s.e(x[3]); box, key = s.at(x[1]); s.close(box[key]); box[key] = s.use(c)
            elif k == 'eat': v = s.use(s.e(x[2])); s.out.append(f'eat {x[1]}'); s.close(v)
            elif k == 'two': a = s.e(x[3]); b = s.e(x[4]); v, w = s.use(a), s.use(b); s.out.append(f'two {x[1]} {x[2]}'); s.close(w); s.close(v)
            elif k == 'try':
                a = s.e(x[2])
                if bit(x[3]): raise Leave(0)
                s.out.append(f'eatk {x[1]} 2'); s.close(s.use(a))
            elif k == 'and':
                if bit(x[1]):
                    s.temps.append([]); v = s.use(s.e(x[3])); s.out.append(f'eat {x[2]}'); s.close(v); s.end(s.temps.pop())
                s.out.append(str(bool(bit(x[1]))).lower())
            elif k == 'replace':
                box, key = s.at(x[2]); s.whole(box[key]); c = s.e(x[4]); box, key = s.at(x[2]); s.whole(box[key]); old = box[key]; box[key] = s.use(c); new = (x[1], old)
            elif k == 'show':
                box, key = s.at(x[1]); s.whole(box[key]); s.out.append(box[key][1])
        finally: s.end(s.temps.pop())
        if new: s.scopes[-1][new[0]] = new[1]
    def block(s, b):
        s.scopes.append({})
        try:
            for x in b: s.stmt(x)
        finally: s.leave(s.scopes.pop())
    def leave(s, scope):
        for v in reversed(list(scope.values())): s.close(v)
    def go(s):
        s.scopes = [{n: s.make(t, n) for n, t in s.g.params}]; r = 1
        try: s.block_flat(s.g.main); s.out.append('end')
        except Leave as l: r = l.args[0]
        s.leave(s.scopes.pop()); s.out.append(str(r)); return s.out
    def block_flat(s, b):
        for x in b: s.stmt(x)
def want(g):
    out = []
    for k in range(2 ** BITS): out += Run(g, k).go()
    return out

def errors(f):
    c = subprocess.run([K, 'check', f], capture_output=True, text=True, timeout=60)
    if c.returncode not in (0, 1) or 'panicked' in c.stderr: return ['CRASH ' + c.stderr[:300]], []
    es = re.findall(r'^(error: .*)\n +--> .*?:(\d+):\d+', c.stderr, re.M)
    return ([m for m, _ in es] or (['CRASH no error'] if c.returncode else [])), [int(l) for _, l in es]
def one(seed):
    g = Gen(seed); f = f'{OUT}/{seed}.kr'; first = True; notes = []
    for _ in range(60):
        t = Text(g); open(f, 'w').write('\n'.join(t.lines) + '\n'); es, ls = errors(f)
        if es and es[0].startswith('CRASH'): return seed, es[0], 0
        if g.straight:
            try: want(g); fine = True
            except Gone: fine = False
            except Unknown: fine = None
            if fine and es: return seed, 'FALSE REFUSAL ' + es[0], 0
            if fine is False and not es: return seed, 'MISSED a use of something moved', 0
        if not es: break
        own = t.owner[ls[0] - 1]
        if not own: return seed, 'STRANGE ' + es[0], 0
        b, x = own; del b[next(i for i, y in enumerate(b) if y is x)]
    else: return seed, 'gave up', 0
    try: w = want(g)
    except Gone: return seed, 'MISSED a use of something moved', 0
    s, out = run(K, f, 30)
    if s != 'ran': return seed, s, 0
    got = out.strip().split('\n')
    if got != w:
        i = next((i for i, (a, b) in enumerate(zip(got, w)) if a != b), min(len(got), len(w)))
        return seed, f'DIFF line {i + 1}: got {got[max(0, i - 2):i + 4]}, want {w[max(0, i - 2):i + 4]}', 0
    os.remove(f); text = '\n'.join(t.lines[t.lines.index(next(l for l in t.lines if l.startswith("fn go"))):])
    return seed, 'ok', len(re.findall(r'[=(:?] ?[pv]\d+\.[a-d.]+', text))
if __name__ == '__main__':
    K, OUT = map(os.path.abspath, sys.argv[1:3]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(OUT, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as ex: rs = list(ex.map(one, range(SEED, SEED + COUNT)))
    for seed, s, _ in rs:
        if s != 'ok': print(seed, s[:400])
    good = sum(s == 'ok' for _, s, _ in rs)
    print(f'{good} of {COUNT} programs ran and printed what they should, with {sum(n for _, _, n in rs)} fields moved or read; {COUNT - good} programs with a problem')
