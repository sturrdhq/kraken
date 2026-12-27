"""What a limit gives goes along through functions without one, also in circles.

    fn h3[A, B](a: &A, b: &B, n: int) { if n > 0 { h1(b, a, n - 1) } print(a.area()) }
    fn f0[T: Shape](x: &T) { h3(x, &1, 3) }

Each program has 2 to 14 functions without a limit that call each other as they like, with their two values in any order or one of them twice.
Some use something of a value: a function of the trait `Shape`, one of the trait `Weighed`, a `+` or a `<`. Then there are functions with a
limit, which come in at any place. A function with a limit needs an error of its own exactly if it leads to something that its limits don't
give. That can also be in the `close` of a value, or in an `impl` for a struct around it. It is worked out here on the graph, without Kraken. (The idea and the first version are from Pair 5.)
After that, the wrong ones are taken out. In every fourth program, the others run with a type that has both traits, and print what they should.

Usage: limitfuzz.py <kraken> <out> <seed> <count>"""
import concurrent.futures as cf, os, random, re, sys

from ask import ask
from jobs import JOBS
from storefuzz import build_and_run

HEAD = '''trait Shape { fn area(&self) -> int }
trait Weighed { fn weight(&self) -> int }
struct Box { n: int }
impl Shape for Box { fn area(&self) -> int { return self.n * 10 } }
impl Weighed for Box { fn weight(&self) -> int { return self.n * 100 } }
impl Shape for int { fn area(&self) -> int { return *self + 5 } }
impl Weighed for int { fn weight(&self) -> int { return *self + 6 } }
struct Shut[T] {
    v: &T

    auto fn close(self) { print(self.v.area()) }
}
struct Around[T] { v: &T }
impl Shape for Around[T] { fn area(&self) -> int { return self.v.area() * 3 } }
impl Weighed for Around[T] { fn weight(&self) -> int { return self.v.area() * 4 } }
fn passed[X: Shape](x: &X) { print(x.area()) }
'''
USES = {'area': 'print({}.area())', 'weight': 'print({}.weight())', '+': 'print(*{0} + *{0})', '<': 'print(*{0} < *{0})',
        # These use the function `area` too, although nobody writes it here: a value that closes, also in a list, and an `impl` without a limit.
        'close': 'let s = Shut(v: {})', 'close all': 'let s = [Shut(v: {0}), Shut(v: {0})]', 'around': 'print(Around(v: {}).area())', 'around, weight': 'print(Around(v: {}).weight())', 'passed on': 'passed(&Around(v: {}))'}
GIVES = {'Shape': {'area', 'close', 'close all', 'around', 'around, weight', 'passed on'}, 'Weighed': {'weight'}}


class Program:
    def __init__(self, seed):
        r = self.r = random.Random(f'limit {seed}'); n = r.randint(2, 14); some = r.choice([.1, .3, .5])
        # The calls of each function: which one, and which of the two values it gets for each parameter.
        self.calls = [[(r.randrange(n), *r.choice([(0, 1), (0, 1), (0, 1), (1, 0), (1, 0), (0, 0), (1, 1)])) for _ in range(r.randint(0, 3))] for _ in range(n)]
        self.uses = [[(r.choice(['area', 'area', 'weight', '+', '<', *list(USES)[4:]]), r.randrange(2)) for _ in range(r.random() < some)] for _ in range(n)]
        self.users = []
        for _ in range(r.randint(2, 10)):
            limits = [sorted(r.sample(['Shape', 'Weighed'], r.choice([1, 1, 2])), key=lambda _: r.random()) for _ in range(r.choice([1, 1, 2]))]
            # The values are the first type parameter, the second one, or an `int`.
            self.users.append((r.randrange(n), limits, r.choice([(0, None), (None, 0), (0, 0)]) if len(limits) == 1 else r.choice([(0, 1), (1, 0)])))

    def wrong(self, u):
        """Does this function lead to something that its limits don't give?"""
        start, limits, values = self.users[u]; todo = [(start, values)]; seen = set()
        while todo:
            at = todo.pop()
            if at in seen: continue
            seen.add(at); i, vs = at
            if any(vs[k] is not None and not any(use in GIVES[x] for x in limits[vs[k]]) for use, k in self.uses[i]): return True
            todo += [(j, (vs[a], vs[b])) for j, a, b in self.calls[i]]
        return False

    def text(self, users):
        fs = []
        for i, calls in enumerate(self.calls):
            body = [f"if n > {k} {{ h{j}({'ab'[a]}, {'ab'[b]}, n - 1) }}" for k, (j, a, b) in enumerate(calls)] + [USES[use].format('ab'[k]) for use, k in self.uses[i]] + ['print(n)']
            fs.append(f'fn h{i}[A, B](a: &A, b: &B, n: int) {{ {"; ".join(body)} }}\n')
        for u in users:
            i, limits, values = self.users[u]; names = 'TU'[:len(limits)]
            head = ', '.join(f'{t}: ' + ' + '.join(x) for t, x in zip(names, limits)); params = ', '.join(f'{t.lower()}: &{t}' for t in names); args = ', '.join('&1' if v is None else 'tu'[v] for v in values)
            fs.append(f'fn f{u}[{head}]({params}) {{ h{i}({args}, 3) }}\n')
        self.r.shuffle(fs); return HEAD + ''.join(fs)

    def runs(self, users):
        """The calls of these functions, and what they print."""
        out = []
        def h(i, vs, n):
            for k, (j, a, b) in enumerate(self.calls[i]):
                if n > k: h(j, (vs[a], vs[b]), n - 1)
            for use, k in self.uses[i]:
                box, x = vs[k]; area = x * 10 if box else x + 5
                if use not in ('close', 'close all'): out.append({'area': area, 'weight': x * 100 if box else x + 6, '+': 2 * x, '<': 'false', 'around': area * 3, 'around, weight': area * 4, 'passed on': area * 3}[use])
            out.append(n)
            for use, k in self.uses[i]:
                box, x = vs[k]; out.extend([x * 10 if box else x + 5] * {'close': 1, 'close all': 2}.get(use, 0))
        for u in users: i, _, values = self.users[u]; h(i, tuple((False, 1) if v is None else (True, u + 2 + v) for v in values), 3)
        boxes = lambda u: ', '.join(f'&Box(n: {u + 2 + k})' for k in range(len(self.users[u][1]))); main = '; '.join(f'f{u}({boxes(u)})' for u in users)
        return f'fn main() {{ {main} }}\n', out


def one(K, D, seed):
    p = Program(seed); us = range(len(p.users)); f = f'{D}/{seed}.kr'; text = p.text(us) + 'fn main() { }\n'; open(f, 'w').write(text); lines = text.split('\n')
    want = {u for u in us if p.wrong(u)}; q, bad = ask(K, 'check', f)
    if bad: return len(us), len(want), 0, f'{seed} {bad}'
    got = set()
    for e in re.split(r'^(?=error: )', q.stderr, flags=re.M)[1:]:
        m = re.search(r'--> .*?:(\d+):', e); at = m and re.match(r'fn f(\d+)\[', lines[int(m[1]) - 1])
        if not at: return len(us), len(want), 0, f'{seed} AN ERROR IN ANOTHER PLACE of {f}: {e[:200]!r}'
        got.add(int(at[1]))
    if got != want: return len(us), len(want), 0, f'{seed} {"ACCEPTED" if want - got else "REFUSED"} f{min(want ^ got)} in {f}'
    right = [u for u in us if u not in want]; ran = 0
    if right and seed % 4 == 0:
        main, out = p.runs(right); g = f'{D}/{seed}_run.kr'; open(g, 'w').write(p.text(right) + main); printed, bad = build_and_run(K, g)
        if bad or printed.split() != [str(x) for x in out]: return len(us), len(want), 0, f'{seed} {bad or "ANOTHER OUTPUT"} in {g}'
        ran = len(right); os.remove(g)
    os.remove(f); return len(us), len(want), ran, ''


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT)))
    bad = [b for *_, b in results if b]
    for b in bad: print(b)
    print(f'{sum(not b for *_, b in results)} of {COUNT} programs have the right errors: {sum(x[1] for x in results)} of {sum(x[0] for x in results)} functions with a limit refused, {sum(x[2] for x in results)} ran; {len(bad)} problems')
