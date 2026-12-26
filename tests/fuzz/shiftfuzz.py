"""The answer of the compiler for a function can't depend on how many parameters it has, or on variables that nobody uses.

This takes the programs of other tests, right and wrong ones: storefuzz, deepfuzz, forfuzz, newfuzz and libfuzz. It also has some of its own,
in which a value closes after or before the one that it points into. Then it writes them again, with things in between that change nothing:
- 0 to 4 more parameters in front of each function, which get a 1 in each call,
- 0 to 3 unused variables after each `let`,
- an unused pointer to the new variable after each `let`,
- 0 to 3 more structs, enums and functions at the start.
The compiler numbers all of these. If it takes one number for another, an error comes or goes, but only at certain distances. So all versions
of a program need the same errors in the same lines. This needs no answer from Rust, and no model of what is right.

Usage: shiftfuzz.py <kraken> <out> <seed> <count> [-v], with 480 functions in eight versions for each of `count`. With `-v`, it says
which versions had another answer."""
import collections, concurrent.futures as cf, os, random, re, sys

import deepfuzz, forfuzz, libfuzz, newfuzz, storefuzz
from ask import ask
from jobs import JOBS

# More parameters, and more variables after each `let`. A mistake showed at a small difference between the two.
DISTANCES = [(1, 0), (2, 0), (3, 0), (4, 0), (0, 1), (1, 1), (2, 1), (0, 2), (3, 2), (1, 3)]
VERSIONS = 8


def of_pairs(module):
    """For the tests that write a wrong and a right program for each choice."""
    def make(r, i):
        c = module.pick(r); return module.program(c, 'wrong', i)[0], module.program(c, 'beside', i + 1)[0]
    return module.SHARED, make


def of_choices(module):
    """For the tests with the main function of forfuzz.py."""
    def make(r, i):
        wrong, safe, _ = module.programs(module.pick(r)); return wrong(i), safe[0][1](i + 1)
    return module.SHARED, make


CLOSING = '''struct Keeps {
    p: &str

    auto fn close(self) { print("close", self.p) }
}
struct Fills {
    p: &mut [str]

    auto fn close(self) { self.p.push(str("one more text that goes to the heap")) }
}
struct Both {
    s: str
    p: &mut Keeps

    auto fn close(self) { print("both", self.s, self.p.p) }
}
struct Holds[T] { v: T, n: int }
enum Either[T] {
    Has(v: T)
    Nil
}
fn keep(k: &mut Keeps from p, p: &str) { k.p = p }
fn fill(k: &mut Fills from p, p: &mut [str]) { k.p = p }
fn give[T](k: &mut T from v, v: T) { *k = v }
'''
# How the closing value is stored, from an early pointer on: its first value, the new one, and its use at the end. `K` makes one.
IN = [('K(A)', '{ x.p = B }', 'x.p.len()'), ('K(A)', 'x = K(B)', 'x.p.len()'), ('K(A)', 'set(&mut x, B)', 'x.p.len()'), ('K(A)', '{ let q = &mut x; q.p = B }', 'x.p.len()'), ('K(A)', 'give(&mut x, K(B))', 'x.p.len()'),
      ('[K(A)]', 'x.push(K(B))', 'x.len()'), ('[K(A)]', 'x[0].p = B', 'x.len()'), ('Holds(v: K(A), n: 1)', 'x.v.p = B', 'x.n'), ('Holds(v: [K(A)], n: 1)', 'x.v.push(K(B))', 'x.n'), ('[1: K(A)]', 'x[2] = K(B)', 'x.len()'),
      ('Either.Has(K(A))', 'x = Either.Has(K(B))', '1'), ('[Holds(v: K(A), n: 2)]', 'for h in &mut x { h.v = K(B); break }', 'x.len()'), ('[K(A)]', 'if m > 0 { x.push(K(B)) }', 'x.len()'), ('[K(A)]', '{ let _ = replace(&mut x[0], K(B)) }', 'x.len()')]


def closing(r, i):
    """A value that closes after the one that it points into, and one that closes before it."""
    if r.random() < .15:
        # A pointer to its own data, behind a pointer to another value.
        head = ['let early = str("early text on the heap")', 'let mut k = Keeps(p: &early)', 'let mut other = str("other text on the heap")', 'let mut x = Both(s: str("own text on the heap"), p: &mut k)']
        return [f'fn go_{n}() {{\n' + ''.join(f'    {l}\n' for l in head[:1 + (n == i)] + (head[2:3] + head[1:2] + head[3:] if n > i else head[2:]) + [f'x.p.p = &{"other" if n > i else "x.s"}', 'print(x.s)']) + '}\n' for n in (i, i + 1)]
    first, store, use = r.choice(IN); kind, end = r.choice([('Keeps', '&'), ('Keeps', '&'), ('Fills', '&mut ')]); value = 'str("text on the heap")' if kind == 'Keeps' else '[str("text on the heap")]'
    fill = lambda s: re.sub(r'\bset\b', 'keep' if kind == 'Keeps' else 'fill', re.sub(r'\b[AB]\b', lambda m: end + {'A': 'early', 'B': 'late'}[m[0]], re.sub(r'\bK\(', f'{kind}(p: ', s)))
    gap = [f'let mut g{k} = {r.choice(["str(\"gap\")", "[1, 2]", str(k)])}' for k in range(r.choice([0, 0, 1, 2]))]; late = [f'let mut late = {value}']; x = [f'let mut x = {fill(first)}']; before = r.random() < .5; out = []
    for n in (i, i + 1):
        lines = [f'let mut early = {value}', 'let mut m = 1'] + (late + gap + x if n > i else x + gap + late) + (['if m > 5 { return }'] if before else []) + [fill(store), f'print({use})']; out.append(f'fn go_{n}() {{\n' + ''.join(f'    {l}\n' for l in lines) + '}\n')
    return out


SOURCES = {'store': of_pairs(storefuzz), 'deep': of_pairs(deepfuzz), 'for': of_choices(forfuzz), 'new': of_choices(newfuzz), 'lib': of_choices(libfuzz), 'closing': (CLOSING, closing)}


def can_shift(text):
    """The functions that are only called, and never used as a value. A name that is also a method, or a word in a text, stays as it is."""
    names = set(re.findall(r'^fn (\w+)', text, re.M)) - {'main'} - set(re.findall(r'^ +fn (\w+)', text, re.M)) - set(re.findall(r'\.(\w+)', text)); out = []
    for n in sorted(names):
        if len(re.findall(rf'\b{n}\b', text)) == len(re.findall(rf'\b{n}(?:\[[^\]()]*\])?\(', text)): out.append(n)
    return out


def whole(line, after):
    """This line is all of a `let`."""
    if not re.match(r' +let (?:mut )?\w', line) or re.match(r' *(?:\.|else\b|[)\]}])', after): return False
    depth = 0
    for c in re.sub(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'', '', line):
        depth += (c in '([{') - (c in ')]}')
        if depth < 0: return False
    return depth == 0 and not line.rstrip().endswith((',', '=', '.', '&&', '||'))


def shifted(text, names, params, gap, look, tops):
    """This version of the text, and which line each of its lines was before."""
    if params:
        ps, ones = ', '.join(f'zp{i}: int' for i in range(params)), ', '.join('1' * params)
        def more(m): new = ps if m[1] else ones; return f'{m[1] or ""}{m[2]}{m[3] or ""}({new}' + (')' if m[4] else ', ')
        text = re.sub(rf'(\bfn )?\b({"|".join(names)})(\[[^\]()]*\])?\((\))?', more, text)
    lines = text.split('\n'); out = []; at = []
    first = max([i for i, l in enumerate(lines) if l.startswith('import ')], default=-1)
    start = [x for k in range(tops) for x in (f'struct Zs{k} {{ a: int }}', f'enum Ze{k} {{ Za{k}(int), Zb{k} }}', f'fn zf{k}(a: int) -> int {{ return a }}')]
    for i, l in enumerate(lines):
        if i == first + 1: out += start; at += [i] * len(start)
        out.append(l); at.append(i); new = []
        if (gap or look) and whole(l, lines[i + 1] if i + 1 < len(lines) else ''):
            space = re.match(' +', l)[0]; name = re.match(r' +let (?:mut )?(\w+)', l)[1]
            new = [f'{space}let zv{i}_{k} = {k}' for k in range(gap)]
            if look and name != '_' and ';' not in l: new.insert(0, f'{space}let zr{i} = &{name}')
        out += new; at += [i] * len(new)
    return '\n'.join(out), at


def answer(K, f, text, at):
    """The errors and their lines, as they were before, and what is wrong with the answer."""
    open(f, 'w').write(text); q, wrong = ask(K, 'check', f)
    if wrong: return None, wrong
    found = collections.Counter()
    for e in re.split(r'^(?=error: )', q.stderr, flags=re.M)[1:]:
        # An error in the code of the library also shows the call, after `:::`.
        l = re.search(rf'^ *(?:-->|:::) (?:.*/)?{re.escape(os.path.basename(f))}:(\d+):', e, re.M); found[at[int(l[1]) - 1] if l else -1, e.split('\n')[0][7:]] += 1
    if bool(found) != bool(q.returncode) or any(l < 0 for l, _ in found): return None, f'CAN NOT PLACE the errors of {f}: {q.stderr[:200]}'
    return found, ''


def one(K, D, seed, source):
    """Gives the number of functions, how many of them have an error, and what is wrong."""
    r = random.Random(f'{seed} {source}'); shared, make = SOURCES[source]; ids = []; text = shared
    for i in range(0, 80, 2): text += ''.join(make(r, i)); ids += [i, i + 1]
    text += 'fn main() {\n' + ''.join(f'    go_{i}()\n' for i in ids) + '}\n'; f = f'{D}/{seed}_{source}'; lines = text.split('\n'); names = can_shift(text); of = {}; now = None
    for i, l in enumerate(lines):
        if m := re.match(r'fn (\w+)', l): now = m[1]
        of[i] = now
        if l == '}': now = None
    want, wrong = answer(K, f + '.kr', text, range(len(lines)))
    if wrong: return 0, 0, [f'{seed} {wrong}'], []
    refused = {of[l] for l, _ in want if of[l]}; bad = []; seen = []
    for p, k in r.sample(DISTANCES, VERSIONS):
        v = p, k, int(r.random() < .3), r.choice([0, 0, 1, 2, 3])
        g = f'{f}_{"".join(map(str, v))}.kr'; new, at = shifted(text, names, *v); got, wrong = answer(K, g, new, at)
        if wrong: bad.append(f'{seed} {wrong}'); continue
        if got == want: os.remove(g); continue
        l, m = min((want - got) + (got - want)); more = got[l, m] > want[l, m]; seen.append((source, v, m))
        bad.append(f'{seed} ANOTHER ANSWER for {of[l]}, line {l + 1} of {f}.kr and line {at.index(l) + 1} of {g}: ' + ('only the second has ' if more else 'only the first has ') + f'"{m}"')
    if not bad: os.remove(f + '.kr')
    return len(ids), len({n for n in refused if n}), bad, seen


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda x: one(K, D, *x), [(s, k) for s in range(SEED, SEED + COUNT) for k in SOURCES]))
    bad = [b for *_, bs, _ in results for b in bs]
    for b in bad: print(b)
    if '-v' in sys.argv:
        for _, _, _, ws in results:
            for w in ws: print(*w)
    print(f'{sum(x[1] for x in results)} of {sum(x[0] for x in results)} functions have an error, each in {VERSIONS} more versions; {len(bad)} programs with a problem')
