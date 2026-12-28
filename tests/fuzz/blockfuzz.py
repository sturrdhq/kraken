"""A function that moves a value out of its block of memory, and later puts one into a block, uses the same block again.

The random functions here take a tree apart and put it together again: a `Node` with a `Node?` on each side, or an enum that holds itself.
In between they return early, fail, leave a loop, call each other, crash, or move the value into a closure. Each time:
- the output has to be the one of the model in this script, which runs the same functions on lists of Python,
- every block has to be freed, and only once,
- the address sanitizer must not find anything.
Half of the programs catch a panic. In these, one check after the other fails on purpose (see crashhooks.py). Then at most one line of the
output can be another one, and everything has to be freed all the same. The other half starts no tasks, so it has no code for a panic.

A program is built in one file with the address sanitizer, and then without it, or as a large program from several files.

Usage: blockfuzz.py <kraken> <out> <seed> <count>"""
import concurrent.futures as cf, os, random, re, subprocess, sys
import crashfuzz
from ask import QUIET, ask
from crashhooks import TRACK, compile_whole
from jobs import JOBS

MOST = 40   # checks of one program that are tried
DEPTH = 4
PADS = crashfuzz.PADS.replace('check(n)', 'check(n != 0)')

class Panic(Exception): pass
class Fail(Exception): pass
class Return(Exception): pass

def node(key, left=None, right=None): return [key, left, right, f'n{key}']
def start(n):
    """The same as `start` in HEAD."""
    return None if n <= 0 else node(n, start(n - 2), start(n - 3))
def show(t): return '.' if t is None else f'({t[0]} {t[3]}{show(t[1])}{show(t[2])})'
def tree(n): return ('Leaf',) if n <= 0 else ('One', tree(n - 3)) if n % 3 == 0 else ('Fork', tree(n - 1), n, tree(n - 2))
def told(t): return '.' if t[0] == 'Leaf' else f'[{told(t[1])}]' if t[0] == 'One' else f'({t[2]}{told(t[1])}{told(t[3])})'
def total(t): return 0 if t is None else t[0] + total(t[1]) + total(t[2])

HEAD = '''struct Node {
    key: int
    name: str
    left: Node?
    right: Node?
}
enum Tree {
    Leaf
    One(Tree)
    Fork(Tree, int, Tree)
}
fn check(ok: bool) { assert(ok) }
fn knot(key: int, left: Node?, right: Node?) -> Node { return Node(key: key, name: f"n{key}", left: left, right: right) }
fn start(n: int) -> Node? {
    if n <= 0 { return none }
    return knot(n, start(n - 2), start(n - 3))
}
fn show(t: &(Node?)) -> str {
    let n = t else { return str(".") }
    return f"({n.key} {n.name}{show(&n.left)}{show(&n.right)})"
}
fn tree(n: int) -> Tree {
    if n <= 0 { return Tree.Leaf }
    if n % 3 == 0 { return Tree.One(tree(n - 3)) }
    return Tree.Fork(tree(n - 1), n, tree(n - 2))
}
fn told(t: &Tree) -> str {
    when t {
        Leaf { return str(".") }
        One(a) { return f"[{told(a)}]" }
        Fork(l, n, r) { return f"({n}{told(l)}{told(r)})" }
    }
}
fn total(t: &(Node?)) -> int {
    let n = t else { return 0 }
    return n.key + total(&n.left) + total(&n.right)
}
'''

class Maker:
    """One function on a `Node?`. Each piece gives its text, and what it does in the model: `m` has the variables."""
    def __init__(self, r, i, fns, catches):
        self.r, self.i, self.fns, self.catches, self.count = r, i, fns, catches, 0

    def name(self): self.count += 1; return f'x{self.count}'
    def when(self):
        a = self.r.choice([2, 3, 4, 5, 7]); b = self.r.randrange(a); return f'k % {a} == {b}', lambda m: m['k'] % a == b
    def number(self):
        n = self.r.randint(0, 5); return self.r.choice([(f'k + {n}', lambda m: m['k'] + n), (f'{n}', lambda m: n), ('node.key', lambda m: m['node'][0])])

    def value(self):
        """What a function can return early."""
        def fresh(m): return node(m['k'])
        def one(m): return m['node'][1]
        def other(m): return m['node'][2]
        return self.r.choice([('none', lambda m: None), ('knot(k, none, none)', fresh), ('node.left', one), ('node.right', other), ('node', lambda m: m['node']),
                              ('knot(k, node.left, none)', lambda m: node(m['k'], m['node'][1])), ('knot(1, node, none)', lambda m: node(1, m['node']))])

    def call(self, given, arg):
        """A call of another function. If that can fail, so can this one, or it goes on with something else."""
        j = self.r.randrange(len(self.fns)); fails = self.fns[j]['fails']; mine = self.fns[self.i]['fails']; text = f'f{j}({given}, {arg}, d - 1)'
        if not fails: return '', text, lambda m, t, k: self.fns[j]['run'](t, k, m['d'] - 1)
        if mine and self.r.random() < .7: return '', f'try {text}', lambda m, t, k: self.fns[j]['run'](t, k, m['d'] - 1)
        x = self.name(); back = self.r.choice(['none', 'knot(k, none, none)'])
        def run(m, t, k):
            try: return self.fns[j]['run'](t, k, m['d'] - 1)
            except Fail: raise Return(None if back == 'none' else node(m['k']))
        return f'let {x}: Node? = {text} else _e {{ return {back} }}\n', x, run

    def step(self, deep=0):
        r = self.r; kind = r.choice(['go'] * 6 + ['back'] * 3 + ['check'] * 2 + ['loop'] * 2 * (deep == 0) + ['swap', 'fail', 'second', 'held', 'text', 'part'])
        side = r.choice([1, 2]); at = ['', 'node.left', 'node.right'][side]
        if kind == 'go':
            k, kv = self.number(); before, text, run = self.call(at, k)
            def do(m): v = kv(m); t = m['node'][side]; m['node'][side] = run(m, t, v)
            return f'{before}{at} = {text}\n', do
        if kind == 'back':
            c, cv = self.when(); v, vv = self.value()
            def do(m):
                if cv(m): raise Return(vv(m))
            return f'if {c} {{ return {v} }}\n', do
        if kind == 'check' and self.catches:
            c, cv = self.when()
            def do(m):
                if cv(m): raise Panic()
            return f'check(!({c}))\n', do
        if kind == 'fail' and self.fns[self.i]['fails']:
            c, cv = self.when()
            def do(m):
                if cv(m): raise Fail(f'bad {m["k"]}')
            return f'if {c} {{ fail f"bad {{k}}" }}\n', do
        if kind == 'loop':
            i = self.name(); n, stop = r.randint(1, 4), r.randint(0, 3); how = r.choice(['break', 'continue', 'return none']); text, run = self.step(1)
            def do(m):
                for x in range(m['k'] % n + 1):
                    if x == stop:
                        if how == 'break': break
                        if how == 'continue': continue
                        raise Return(None)
                    m['node'][0] += x; run(m)
            return f'for {i} in 0..k % {n} + 1 {{\n    if {i} == {stop} {{ {how} }}\n    node.key += {i}\n{indent(text)}}}\n', do
        if kind == 'swap':
            x = self.name()
            def do(m): n = m['node']; n[1], n[2] = n[2], n[1]
            return f'let {x} = node.left\nnode.left = node.right\nnode.right = {x}\n', do
        if kind == 'second':   # a second value comes out of its block, and goes back with another key
            x, y = self.name(), self.name(); c, cv = self.when()
            def do(m):
                n = m['node']; low = n[side]
                if low is None: n[side] = node(m['k']) if cv(m) else None
                else: low[0] += 1; n[side] = low
            return f'let {x} = {at}\n{at} = none\nif let {y} = {x} {{\n    let mut low = {y}\n    low.key += 1\n    {at} = low\n}} else if {c} {{\n    {at} = knot(k, none, none)\n}}\n', do
        if kind == 'held' and self.catches:   # it moves into a closure
            x, y = self.name(), self.name(); j = r.randrange(len(self.fns)); f = self.fns[j]; text = f'f{j}({x}, k, d - 1)'
            def do(m):
                n = m['node']; t, n[side] = n[side], None
                try: got = total(f['run'](t, m['k'], m['d'] - 1))
                except Panic: got = -1
                except Fail: got = 5
                n[0] += got % 7 if got >= 0 else 9
            inner = f'let made: Node? = {text}{" else _e { return 5 }" if f["fails"] else ""}\n        return total(&made)'
            return f'let {x} = {at}\n{at} = none\nlet {y} = sync.catch_panic(|| {{\n        {inner}\n    }}) else -1\nnode.key += {y} >= 0 ? {y} % 7 : 9\n', do
        if kind == 'text':
            x = self.name(); return f'let {x} = f"{{node.name}} {{k}}"\nnode.key += {x}.len() as int\n', self.longer
        if kind == 'part':   # only one part of it goes on
            c, cv = self.when()
            def do(m):
                if cv(m): m['node'][side] = m['node'][3 - side]; m['node'][3 - side] = None
            other = ['', 'node.right', 'node.left'][side]
            return f'if {c} {{\n    {at} = {other}\n    {other} = none\n}}\n', do
        return 'node.key += 1\n', lambda m: m['node'].__setitem__(0, m['node'][0] + 1)

    @staticmethod
    def longer(m): m['node'][0] += len(f'{m["node"][3]} {m["k"]}')

    def last(self):
        def turn(m):
            n = m['node']; low = n[1]
            if low is None: return node(3)
            n[1] = low[2]; low[2] = n; return low
        return self.r.choice([('return node\n', lambda m: m['node'])] * 4 + [
            ('return knot(node.key + 1, node.right, node.left)\n', lambda m: node(m['node'][0] + 1, m['node'][2], m['node'][1])),
            ('return knot(k, node, none)\n', lambda m: node(m['k'], m['node'])), ('return node.left\n', lambda m: m['node'][1]), ('return none\n', lambda m: None),
            ('let from = node.left\nnode.left = none\nlet mut low = from else { return knot(3, none, none) }\nnode.left = low.right\nlow.right = node\nreturn low\n', turn)])

    def make(self):
        steps = [self.step() for _ in range(self.r.randint(1, 5))]; last, end = self.last(); empty = self.r.choice(['none', 'knot(k, none, none)'])
        fails = ' fails str' if self.fns[self.i]['fails'] else ''
        text = f'fn f{self.i}(at: Node?, k: int, d: int) -> Node?{fails} {{\n    if d <= 0 {{ return at }}\n    let mut node = at else {{ return {empty} }}\n' + ''.join(indent(t) for t, _ in steps) + indent(last) + '}\n'
        def run(t, k, d):
            if d <= 0: return t
            if t is None: return None if empty == 'none' else node(k)
            m = {'node': t, 'k': k, 'd': d}
            try:
                for _, do in steps: do(m)
                return end(m)
            except Return as x: return x.args[0]
        self.fns[self.i]['run'] = run; return text

def indent(text): return ''.join(f'    {l}\n' for l in text.splitlines())

def tree_fn(r, i, fns, catches):
    """One function on a `Tree`. Each arm takes one or two values out, and gives one that needs 0 to 3 blocks."""
    def arm(names):
        lines = []; does = []; have = dict(zip(names, names))
        for _ in range(r.randint(0, 3)):
            kind = r.choice(['go', 'go', 'back', 'check']); x = r.choice([n for n in names if n != 'n'])
            a = r.choice([2, 3, 5]); b = r.randrange(a)
            if kind == 'go':
                j = r.randrange(len(fns)); new = f'{x}{len(lines)}'; old = have[x]; have[x] = new; lines.append(f'let {new} = t{j}({old}, k + {b}, d - 1)')
                does.append(lambda m, j=j, new=new, old=old, b=b: m.__setitem__(new, fns[j]['tree'](m[old], m['k'] + b, m['d'] - 1)))
            elif kind == 'back':
                old = have[x]; lines.append(f'if k % {a} == {b} {{ return {old} }}')
                def do(m, old=old, a=a, b=b):
                    if m['k'] % a == b: raise Return(m[old])
                does.append(do)
            elif catches:
                lines.append(f'check(k % {a} != {b})')
                def do(m, a=a, b=b):
                    if m['k'] % a == b: raise Panic()
                does.append(do)
        one = have[r.choice([n for n in names if n != 'n'])]; ends = [(f'Tree.One({one})', lambda m: ('One', m[one])), (one, lambda m: m[one]), (f'Tree.One(Tree.One({one}))', lambda m: ('One', ('One', m[one]))), (f'Tree.Fork({one}, k, Tree.Leaf)', lambda m: ('Fork', m[one], m['k'], ('Leaf',)))]
        if 'n' in names: l, h = have['l'], have['r']; ends += [(f'Tree.Fork({l}, n, {h})', lambda m: ('Fork', m[l], m['n'], m[h]))] * 4 + [(f'Tree.Fork({h}, k, {l})', lambda m: ('Fork', m[h], m['k'], m[l]))]
        end, value = r.choice(ends)
        def run(m):
            for do in does: do(m)
            return value(m)
        return ''.join(f'            {l}\n' for l in lines) + f'            return {end}\n', run
    (a, one), (b, fork) = arm(['a']), arm(['l', 'n', 'r'])
    def run(t, k, d):
        if d <= 0: return t
        try: return ('One', ('Leaf',)) if t[0] == 'Leaf' else one({'a': t[1], 'k': k, 'd': d}) if t[0] == 'One' else fork({'l': t[1], 'n': t[2], 'r': t[3], 'k': k, 'd': d})
        except Return as x: return x.args[0]
    fns[i]['tree'] = run
    return f'fn t{i}(t: Tree, k: int, d: int) -> Tree {{\n    if d <= 0 {{ return t }}\n    when t {{\n        Leaf {{ return Tree.One(Tree.Leaf) }}\n        One(a) {{\n{a}        }}\n        Fork(l, n, r) {{\n{b}        }}\n    }}\n}}\n'

def program(seed):
    """The program, its output, and whether it catches a panic."""
    r = random.Random(seed); catches = r.random() < .5; fns = [{'fails': r.random() < .4} for _ in range(r.randint(2, 4))]
    text = ('import "std/sync"\n' if catches else '') + HEAD
    for i in range(len(fns)): text += Maker(r, i, fns, catches).make() + tree_fn(r, i, fns, catches)
    main = 'fn main() {\n'; want = []
    for i, f in enumerate(fns):
        text += f'fn r{i}(k: int) -> str {{\n    let made: Node? = f{i}(start(7), k, {DEPTH})' + (' else e { return f"error {e}" }' if f['fails'] else '') + f'\n    return f"{{show(&made)}} {{told(&t{i}(tree(6), k, {DEPTH}))}}"\n}}\n'
        for k in r.sample(range(30), 6):
            way = r.choice(['here', 'task']) if catches else ''
            try: line = f'{show(f["run"](start(7), k, DEPTH))} {told(f["tree"](tree(6), k, DEPTH))}'
            except Panic: line = 'caught'
            except Fail as x: line = f'error {x}'
            want.append(line)
            if way == 'task': main += f'    let task{len(want)} = sync.spawn(|| r{i}({k}))\n    print(sync.catch_panic(|| task{len(want)}.wait()) else "caught")\n'
            else: main += f'    print(sync.catch_panic(|| r{i}({k})) else "caught")\n' if way else f'    print(r{i}({k}))\n'
    return text + main + '    print("main goes on")\n}\n', want + ['main goes on'], catches

def build(f, c, b, how, catches):
    if how.startswith('pieces'):
        main = 'fn main() {\n'; before, after = open(f).read().split(main)
        open(f, 'w').write(before + PADS + main + '    let none_here: [int] = []\n    if none_here.len() > 0 { pads() }\n' + after)
        return crashfuzz.build(f, b, how)
    how = crashfuzz.BUILDS[how]
    if catches: return compile_whole(c, b, how)
    open(b + '.c', 'w').write(c)
    x = subprocess.run(['clang', '-std=c11', '-fwrapv', *QUIET, '-fexceptions', '-include', TRACK, *how, b + '.c', '-o', b, '-lm', '-lpthread'], capture_output=True, text=True)
    return f'C ERROR {x.stderr[:300]}' if x.returncode else ''

def go(b, n=0):
    try: return subprocess.run([b], capture_output=True, text=True, errors='replace', timeout=60, env={**os.environ, 'KR_FAIL_AT': str(n)})
    except subprocess.TimeoutExpired: return None

def judge(x, want, others):
    if x is None: return 'does not end'
    bad = re.findall(r'(?:ERROR: |runtime error: |LEAKED ).*', x.stderr)
    if bad: return 'MEMORY ' + bad[0][:200]
    got = x.stdout.splitlines()
    if len(got) != len(want): return f'NO OUTPUT after line {len(got)}, exit {x.returncode} {x.stderr[:200]!r}'
    wrong = [i for i in range(len(want)) if got[i] != want[i]]
    return f'OUTPUT want {want[wrong[0]]!r}, but it is {got[wrong[0]]!r}' if len(wrong) > others else ''

def one(seed):
    """What went wrong, or None if the compiler refused the program, with the number of functions that keep a block, and of checks that failed."""
    f = f'{OUT}/{seed}.kr'; b = f[:-3]; text, want, catches = program(seed); open(f, 'w').write(text)
    q, wrong = ask(KRAKEN, 'emit-c', f)
    if wrong: return [wrong], 0, 0
    if q.returncode: return None, 0, 0
    keeps = len({m.group(1) for m in re.finditer(r'^KR_UNUSED static \w+ (kr_fn_[ft]\d+)\([^\n]*\{\n(?:(?!^\}).*\n)*?.*\bkept\d+_\d+ = NULL;', q.stdout, re.M)}); bads = []; tried = 0
    for how in ('whole', random.Random(seed).choice(['whole, fast', 'pieces', 'pieces, fast'])):
        w = build(f, q.stdout, b, how, catches)
        if w: bads.append(f'{f} {w}'); break
        x = go(b); w = judge(x, want, 0)
        if w: bads.append(f'{f} [{how}] {w}'); break
        checks = int(re.search(r'CHECKS (\d+)', x.stderr).group(1)) if catches else 0
        for n in sorted(random.Random(seed).sample(range(1, checks + 1), min(MOST, checks))):
            w = judge(go(b, n), want, 1); tried += 1
            if w: bads.append(f'{f} [{how}] with check {n}: {w}'); break
    for e in (b, b + '.c') + (() if bads else (f,)):
        if os.path.exists(e): os.remove(e)
    return bads, keeps, tried

def main():
    global KRAKEN, OUT
    KRAKEN, OUT = map(os.path.abspath, sys.argv[1:3]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); crashfuzz.prepare(KRAKEN, OUT)
    sys.setrecursionlimit(10000); ran = keeps = tried = bad = 0
    with cf.ThreadPoolExecutor(JOBS) as ex:
        for seed, (bads, k, t) in zip(range(SEED, SEED + COUNT), ex.map(one, range(SEED, SEED + COUNT))):
            ran += bads is not None; keeps += k; tried += t; bad += bool(bads)
            for x in bads or []: print(seed, x, flush=True)
    print(f'{ran} of {COUNT} programs accepted, {keeps} functions that keep a block, {tried} checks failed on purpose; {bad} programs with a problem')

if __name__ == '__main__': main()
