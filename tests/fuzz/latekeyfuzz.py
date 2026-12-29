r"""Random keys of a map that end in `.copy()`, against a dict of Python.

    *m.get_or_insert(if yes { own.trim().copy() } else { v.copy() }, 0) += 1
    m.get_or_insert((no ? p : &u.name).copy(), { p.push('x')
        7 })

A map copies such a key only if it isn't there yet. So a key can be a pointer for a while, and that must never show: not if its parts have different
types, not if there are branches in it, and not if the value changes the text that the key came from.

- Each function prints its map and every variable. Both have to be as in the model, so no `.copy()` gave a variable away.
- With the address checker, nothing is read or freed after its end, and on Linux no block stays.

Usage: latekeyfuzz.py <kraken> <out> <seed> <count>"""
import concurrent.futures as cf, os, random, subprocess, sys
from ask import QUIET, ask, ends, lost
from jobs import JOBS

LONG = '-long-enough-to-live-on-the-heap'
EACH = 12  # functions in one program


class Function:
    def __init__(self, r, name):
        self.r, self.have = r, {}
        self.type = {'own': 'str', 'spaces': 'str', 'v': '&str', 'q': '&str', 'p': '&mut str', 'vv': '&&str', 'l[0]': 'str', 'l[1]': 'str', 'u.name': 'str'}
        self.now = {'own': 'own' + LONG, 'spaces': '  spaces' + LONG + ' ', 'v': 'v' + LONG, 'q': 'short', 'p': 'p' + LONG, 'l[0]': 'l0' + LONG, 'l[1]': 'l1', 'u.name': 'name' + LONG}
        self.changes = r.random() < .5  # with a pointer to `p`, nobody may change `p`
        if not self.changes: self.type |= {'pp': '&&mut str', 'mm': '&mut &mut str'}; self.now['mm'] = 'm' + LONG
        lines = [f'let {"mut " * (n in ("own", "l", "u"))}{n} = {x}' for n, x in (
            ('own', f'str("{self.now["own"]}")'), ('spaces', f'str("{self.now["spaces"]}")'), ('l', f'[str("{self.now["l[0]"]}"), "l1"]'), ('u', f'User(name: "{self.now["u.name"]}")'),
            ('from', f'str("{self.now["v"]}")'), ('v', '&from'), ('vv', '&v'), ('q', '"short"'), ('way', 'Way.One'), ('other', 'Way.Two'))]
        lines += [f'let mut change = str("{self.now["p"]}")', 'let p = &mut change']
        if not self.changes: lines += ['let pp = &p', f'let mut third = str("{self.now["mm"]}")', 'let mut mid = &mut third', 'let mm = &mut mid']
        lines.append('let mut m: [str: int] = [:]')
        for _ in range(r.randint(2, 4)):
            key = self.key()
            for _ in range(r.choice([1, 1, 2])): lines += self.use(*key) if not self.changes else self.use(*self.key())
        lines += ['for k, c in &m { print(k, c) }', 'print("and", own, spaces, v, vv, q, p, l, u.name, way == Way.One, other == Way.One)']
        x = self.now; self.want = sorted(f'{k} {c}' for k, c in self.have.items()), f'and {x["own"]} {x["spaces"]} {x["v"]} {x["v"]} short {x["p"]} ["{x["l[0]"]}", "{x["l[1]"]}"] {x["u.name"]} true false'
        self.code = f'fn {name}(yes: bool, no: bool, n: int) {{\n' + ''.join(f'    {l}\n' for l in lines) + '}\n'

    def leaf(self, pointer):
        """A text, and what it is now. With `pointer`, it is one that can stand next to a `&str`."""
        n = self.r.choice(list(self.type)); t = self.type[n]; x = self.now[{'vv': 'v', 'pp': 'p'}.get(n, n)]; k = self.r.random()
        if k < .2: return f'{n}.trim()', x.strip()
        if k < .3: return f'{n}[1..]', x[1:]
        if k < .38: return '"quoted"', 'quoted'
        if pointer and t != '&str': return (f'&{n}', x) if t == 'str' else (f'{n}.trim()', x.strip())
        return n, x

    def inside(self):
        e, x = self.leaf(self.r.random() < .3); return (f'({e})' if e[0] == '&' else e) + '.copy()', x

    def tree(self, deep, leaf):
        r = self.r
        if deep == 0 or r.random() < .25: return leaf()
        c, on = r.choice([('yes', True), ('no', False), ('n > 1', True), ('n > 9', False), ('from.len() > 3', True), ('l.len() == 1', False)])
        a, b = self.tree(deep - 1, leaf), self.tree(deep - 1, leaf); k = r.random()
        if k < .4: return f'({c} ? {a[0]} : {b[0]})', a[1] if on else b[1]
        if k < .8: return f'if {c} {{ {a[0]} }} else {{ {b[0]} }}', a[1] if on else b[1]
        return f'when {"way" if on else "other"} {{ One {{ {a[0]} }} Two {{ {b[0]} }} }}', a[1] if on else b[1]

    def key(self):
        deep = self.r.choice([0, 1, 1, 2, 3])
        if self.r.random() < .5: return self.tree(deep, self.inside)
        e, x = self.tree(deep, lambda: self.leaf(True)); return f'({e}).copy()', x

    def value(self, number):
        """The number, and maybe a change of a text on the way. The key was read before."""
        if not self.changes or self.r.random() < .4: return str(number)
        n = self.r.choice(['own', 'p', 'l[0]', 'l[1]', 'u.name']); how = self.r.randrange(3 if n != 'p' else 2); t = '*p' if n == 'p' else n
        if how == 1 and len(self.now[n]) < 2: how = 0  # `[1..]` of an empty text is a panic
        if how == 0: do = f"{n}.push('x')"; self.now[n] += 'x'
        elif how == 1: do = f'{t} = {n}[1..].copy()'; self.now[n] = self.now[n][1:]
        else: do = f'{t} = "new"'; self.now[n] = 'new'
        return f'{{ {do}\n        {number} }}'

    def use(self, e, x):
        k = self.r.randrange(4); have = self.have
        if k == 0: line = f'*m.get_or_insert({e}, {self.value(0)}) += 1'; have[x] = have.get(x, 0) + 1
        elif k == 1: line = f'm.get_or_insert({e}, {self.value(7)})'; have.setdefault(x, 7)
        elif k == 2: line = f'm[{e}] = {self.value(3)}'; have[x] = 3
        else: self.at = getattr(self, 'at', 0) + 1; have[x] = have.get(x, 1) + 1; return [f'let k{self.at}: str = {e}', f'*m.get_or_insert(k{self.at}, 1) += 1']
        return [line]


def one(args):
    kraken, out, seed = args; r = random.Random(seed); base = os.path.join(out, f'late{seed}'); all_ = [Function(r, f'f{i}') for i in range(EACH)]
    text = 'enum Way { One, Two }\n\nstruct User { name: str }\n\n' + '\n'.join(f.code for f in all_) + '\nfn main() {\n' + ''.join(f'    f{i}(true, false, 2)\n' for i in range(EACH)) + '}\n'
    open(base + '.kr', 'w').write(ends(text)); c, wrong = ask(kraken, 'emit-c', base + '.kr')
    if wrong: return seed, 'CRASH', wrong
    if c.returncode != 0: return seed, 'refused', c.stderr[:600]
    open(base + '.c', 'w').write(c.stdout)
    built = subprocess.run(['clang', '-std=c11', '-fwrapv', *QUIET, '-O1', '-g', '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-DKR_PLAIN_MALLOC', '-o', base, base + '.c', '-lm', '-lpthread'], capture_output=True, text=True)
    if built.returncode != 0: return seed, 'C ERROR', built.stderr[:900]
    ran = subprocess.run([base], capture_output=True, text=True, timeout=60, env=dict(os.environ, ASAN_OPTIONS='detect_leaks=' + ('1' if sys.platform == 'linux' else '0')))
    if ran.returncode != 0 or lost(ran): return seed, 'MEMORY BUG' if 'Sanitizer' in ran.stderr or 'runtime error' in ran.stderr else 'CRASH', ran.stderr[:900] or lost(ran)
    at = []; got = []
    for line in ran.stdout.split('\n'):
        if line.startswith('and '): got.append((sorted(at), line)); at = []
        else: at.append(line)
    for i, f in enumerate(all_):
        if got[i:i + 1] != [f.want]: return seed, 'DIFF', f'f{i} in {base}.kr: {got[i:i + 1]} and not {f.want}'
    for end in ('', '.c', '.kr'): os.remove(base + end)
    return seed, 'same', ''


def main():
    kraken, out, seed, count = os.path.abspath(sys.argv[1]), sys.argv[2], int(sys.argv[3]), int(sys.argv[4]); os.makedirs(out, exist_ok=True); found = {}
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for s, what, why in pool.map(one, [(kraken, out, seed + i) for i in range(count)]):
            found[what] = found.get(what, 0) + 1
            if what != 'same' and found[what] <= 5: print(f'{what} seed {s}: {why}')
    print(f'{found.get("same", 0)} of {count} programs give the answers of a map in Python: {found}'); sys.exit(found.get('same', 0) != count)


if __name__ == '__main__': main()
