"""A type can have a function of its own with the same name as one from a trait. Where a limit is meant, the trait's one has to be called.

    struct Dog { .. fn name(&self) -> int }        impl Named for Dog { fn name(&self) -> str }
    fn helper[T](x: &T) { print(x.name()) }        fn all[T: Named](x: &T) { helper(x) }        all(&dog)

`helper` has no limit, so `x.name()` is the type's own one there. But it is reached through a limit, and that says `Named`. So this is an
error, and it is the only one. Each program has 3 to 9 functions, with and without a limit, that give their value on, or a fixed `Dog` or
`Cat`. Which helpers need an error is worked out here on the calls, without Kraken. Right programs print what they should. Each program is
written in two orders. (The idea and the first version are from Pair 5.)

Usage: ownfuzz.py <kraken> <out> <seed> <count>"""
import concurrent.futures as cf, os, random, re, sys

from ask import ask
from jobs import JOBS
from storefuzz import build_and_run

HEAD = '''trait Named { fn name(&self) -> str }
struct Dog {
    n: int

    fn name(&self) -> int { return self.n }
}
impl Named for Dog { fn name(&self) -> str { return str("dog") } }
struct Cat { n: int }
impl Named for Cat { fn name(&self) -> str { return str("cat") } }
'''
GIVES = {'x': 'x', 'dog': '&Dog(n: 1)', 'cat': '&Cat(n: 1)'}


class Program:
    def __init__(self, seed):
        r = random.Random(f'own {seed}'); n = r.randint(3, 9); share = r.choice([.2, .4]); self.limit = [r.random() < share for _ in range(n)]
        # A function only calls later ones, so every program ends.
        self.calls = [[(r.randrange(i + 1, n), r.choice(['x', 'x', 'x', 'dog', 'cat'])) for _ in range(r.randint(0, 3) if i < n - 1 else 0)] for i in range(n)]
        self.says = [r.choice(['own', 'own', 'trait', '']) for _ in range(n)]; self.mains = [(r.randrange((n + 1) // 2), r.choice(['dog', 'dog', 'cat'])) for _ in range(r.randint(1, 4))]
        self.out = []; reached = set()
        def run(i, x):
            reached.add((i, x)); self.out.append({'own': ('dog' if self.limit[i] else '1') if x == 'dog' else 'cat', 'trait': x, '': str(i)}[self.says[i]])
            for j, y in self.calls[i]: run(j, x if y == 'x' else y)
        for i, x in self.mains: run(i, x)
        self.wrong = set()
        for i, x in reached:
            todo = [i] if self.limit[i] and x == 'dog' else []; seen = set()
            while todo:
                at = todo.pop()
                if at in seen: continue
                seen.add(at); todo += [j for j, y in self.calls[at] if y == 'x']
                if self.says[at] == 'own' and not self.limit[at]: self.wrong.add(at)

    def text(self, r):
        fs = []
        for i, calls in enumerate(self.calls):
            body = [{'own': 'print(x.name())', 'trait': 'print(Named.name(x))', '': f'print({i})'}[self.says[i]]] + [f'f{j}({GIVES[y]})' for j, y in calls]
            fs.append(f'fn f{i}[T{": Named" if self.limit[i] else ""}](x: &T) {{ {"; ".join(body)} }}\n')
        r.shuffle(fs); return HEAD + ''.join(fs) + f'fn main() {{ {"; ".join(f"f{i}({GIVES[x]})" for i, x in self.mains)} }}\n'


def one(K, D, seed):
    p = Program(seed); r = random.Random(seed)
    for k in range(2):
        f = f'{D}/{seed}_{k}.kr'; open(f, 'w').write(p.text(r)); q, bad = ask(K, 'check', f)
        if bad: return len(p.wrong), 0, f'{seed} {bad}'
        errors = re.findall(r'^error: (.*)', q.stderr, re.M); got = [re.match(r'`f(\d+)` uses the own `name` of `Dog`, not the one of `Named`', e) for e in errors]
        if None in got: return len(p.wrong), 0, f'{seed} ANOTHER ERROR in {f}: {errors[got.index(None)][:200]}'
        if sorted(int(m[1]) for m in got) != sorted(p.wrong): return len(p.wrong), 0, f'{seed} ANOTHER ANSWER for {f}: errors for {sorted(int(m[1]) for m in got)}, but {sorted(p.wrong)} are wrong'
    if not p.wrong:
        printed, bad = build_and_run(K, f)
        if bad or printed.split() != p.out: return 0, 0, f'{seed} {bad or "ANOTHER OUTPUT"} in {f}'
    for k in range(2): os.remove(f'{D}/{seed}_{k}.kr')
    return len(p.wrong), not p.wrong, ''


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT)))
    bad = [b for *_, b in results if b]
    for b in bad: print(b)
    print(f'{sum(not b for *_, b in results)} of {COUNT} programs have the right errors: {sum(x[0] for x in results)} helpers refused, {sum(x[1] for x in results)} programs ran; {len(bad)} problems')
