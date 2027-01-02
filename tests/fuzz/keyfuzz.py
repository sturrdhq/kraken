r"""Maps with random keys made of others, against a model.

    struct K0 { a: i8, b: K1?, c: [u16; 3] }
    enum K1 { A, B(str, bool), C(x: i128) }

Makes random types of structs, enums, optionals and arrays, and about 30 values of each. Many of them differ in only one field, by a little. The
program then does random steps with a `[K: int]`, and prints each answer. The model is a dict of Python with what counts of the value as its key.

Some of the types say themselves what counts, with an `impl Hashable`. They also have fields that can't be in a key, such as a list.

- Each answer has to be the same, also in a large program, which is compiled in several parts.
- With the address checker, no step may read or free memory a second time, and no block stays.

Usage: keyfuzz.py <kraken> <out> <seed> <count> [-v]"""
import concurrent.futures as cf, os, random, subprocess, sys
from jobs import JOBS

INTS = {'i8': (-128, 127), 'u8': (0, 255), 'i16': (-2**15, 2**15 - 1), 'u16': (0, 2**16 - 1), 'i32': (-2**31, 2**31 - 1), 'u32': (0, 2**32 - 1),
        'int': (-2**63 + 1, 2**63 - 1), 'u64': (0, 2**64 - 1), 'i128': (-2**127 + 1, 2**127 - 1), 'u128': (0, 2**128 - 1), 'usize': (0, 2**64 - 1)}
TEXTS = ['', 'a', 'b', 'ab', 'ba', 'a longer text that does not fit into a word', 'a longer text that does not fit into a wore', 'é', ' ']


def is_copied(t):
    """True if a loop gives a value of this type and not a pointer to it."""
    return t[0] in ('int', 'bool', 'char') or t[0] == 'opt' and is_copied(t[1])


class Program:
    def __init__(self, r): self.r, self.types, self.n = r, [], 0

    def type(self, deep):
        """A random type: ('int', name), ('bool',), ('char',), ('str',), ('opt', t), ('arr', t, n), ('struct', name, fields), ('enum', name, variants)"""
        r = self.r; way = r.choice(['int'] * 4 + ['bool', 'char', 'str', 'str'] + (['opt', 'arr', 'struct', 'struct', 'enum', 'enum'] if deep else []))
        if way == 'int': return ('int', r.choice(sorted(INTS)))
        if way == 'opt':
            inner = self.type(deep - 1)
            return inner if inner[0] == 'opt' else ('opt', inner)
        if way == 'arr': return ('arr', self.type(deep - 1), r.choice([1, 2, 3, 4, 9, 40]) if deep < 3 else r.choice([1, 2, 3]))
        if way == 'struct': return self.struct(deep)
        if way == 'enum': return self.enum(deep)
        return (way,)

    def struct(self, deep):
        r = self.r; fields = [self.type(deep - 1) for _ in range(r.choice([1, 1, 2, 2, 3, 4, 6]))]; count = None
        name = f'K{self.n}'; self.n += 1
        if r.random() < 0.3:
            count = r.sample(range(len(fields)), r.randint(1, len(fields)))
            for _ in range(r.randint(0, 2)):
                at = r.randint(0, len(fields)); fields.insert(at, r.choice([('float',), ('list',), ('str',)])); count = [i + (i >= at) for i in count]
        self.types.append(f'struct {name} {{ ' + ', '.join(f'f{i}: {self.text(t)}' for i, t in enumerate(fields)) + ' }')
        if count is None: return ('struct', name, fields)
        gives, value = self.text(fields[count[0]]), f'self.f{count[0]}'
        if len(count) == 1 and fields[count[0]] == ('str',) and r.random() < 0.6: gives, value = '&str', '&' + value
        elif len(count) == 1 and not is_copied(fields[count[0]]): gives, value = r.choice([('&' + gives, '&' + value), (gives, value + '.copy()')])
        elif len(count) > 1:
            inside = [('&str', f'&self.f{i}') if fields[i] == ('str',) and r.random() < 0.7 else (self.text(fields[i]), f'self.f{i}' + '.copy()' * (not is_copied(fields[i]))) for i in count]
            gives = f'By{name}'; value = f'{gives}(' + ', '.join(f'g{i}: {v}' for i, (_, v) in enumerate(inside)) + ')'
            self.types.append(f'struct {gives} {{ ' + ', '.join(f'g{i}: {t}' for i, (t, _) in enumerate(inside)) + ' }')
        self.types.append(f'impl Hashable for {name} {{ fn key(&self) -> {gives} {{ return {value} }} }}')
        return ('struct', name, fields, count)

    def enum(self, deep):
        variants = [[self.type(deep - 1) for _ in range(self.r.choice([0, 0, 1, 1, 2, 3]))] for _ in range(self.r.randint(1, 5))]
        name = f'K{self.n}'; self.n += 1
        self.types.append(f'enum {name} {{ ' + ', '.join(f'V{i}' + (f'({", ".join(f"x{j}: {self.text(t)}" for j, t in enumerate(v))})' if v else '') for i, v in enumerate(variants)) + ' }')
        if self.r.random() < 0.85: return ('enum', name, variants)
        self.types.append(f'impl Hashable for {name} {{ fn key(&self) -> u8 {{ when self {{ ' + ' '.join(f'V{i}{"(" + ", ".join("_" * len(v)) + ")" if v else ""} {{ return {i} }}' for i, v in enumerate(variants)) + ' } } }')
        return ('enum', name, variants, [])

    def text(self, t):
        if t[0] == 'int': return t[1]
        if t[0] == 'opt': return self.text(t[1]) + '?'
        if t[0] == 'arr': return f'[{self.text(t[1])}; {t[2]}]'
        if t[0] == 'list': return '[int]'
        return t[1] if t[0] in ('struct', 'enum') else t[0]

    def value(self, t):
        r = self.r
        if t[0] == 'int':
            low, high = INTS[t[1]]
            return r.choice([0, 1, 2, low, high, high - 1, max(low, -1), r.randint(low, high)])
        if t[0] == 'bool': return r.random() < 0.5
        if t[0] == 'char': return r.choice('abé🦀')
        if t[0] == 'str': return r.choice(TEXTS)
        if t[0] == 'float': return r.choice([0.5, 1.5, 2.0])
        if t[0] == 'list': return tuple(r.randint(0, 2) for _ in range(r.randint(0, 3)))
        if t[0] == 'opt': return None if r.random() < 0.4 else (self.value(t[1]),)
        if t[0] == 'arr': return tuple(self.value(t[1]) for _ in range(t[2]))
        if t[0] == 'struct': return tuple(self.value(f) for f in t[2])
        case = r.randrange(len(t[2])); return (case, *(self.value(f) for f in t[2][case]))

    def near(self, t, v):
        """`v` with one change."""
        r = self.r
        if t[0] == 'int':
            low, high = INTS[t[1]]; n = r.choice([v + 1, v - 1, v ^ 1 << r.randrange(high.bit_length()), -v, v >> 8, v << 8]); return n if low <= n <= high else v
        if t[0] == 'opt': return None if v is not None and r.random() < 0.3 else (self.near(t[1], v[0]) if v else self.value(t[1]),)
        if t[0] == 'enum' and (len(v) == 1 or r.random() < 0.3): return self.value(t)
        if t[0] in ('arr', 'struct', 'enum'):
            skip = t[0] == 'enum'; i = r.randrange(skip, len(v)); of = t[1] if t[0] == 'arr' else t[2][i] if t[0] == 'struct' else t[2][v[0]][i - 1]
            if len(v) > skip + 1 and r.random() < 0.3:
                j = r.randrange(skip, len(v)); other = t[1] if t[0] == 'arr' else t[2][j] if t[0] == 'struct' else t[2][v[0]][j - 1]
                if of == other: w = list(v); w[i], w[j] = w[j], w[i]; return tuple(w)
            return v[:i] + (self.near(of, v[i]),) + v[i + 1:]
        return self.value(t)

    def counts(self, t, v):
        """What counts of `v` when it is a key."""
        if t[0] == 'opt': return v and (self.counts(t[1], v[0]),)
        if t[0] == 'arr': return tuple(self.counts(t[1], w) for w in v)
        if t[0] == 'struct': return tuple(self.counts(t[2][i], v[i]) for i in (t[3] if len(t) > 3 else range(len(v))))
        if t[0] == 'enum': return v[:1] if len(t) > 3 else (v[0], *(self.counts(f, w) for f, w in zip(t[2][v[0]], v[1:])))
        return v

    def code(self, t, v):
        if t[0] in ('int', 'float'): return str(v)
        if t[0] == 'list': return str(list(v))
        if t[0] == 'bool': return 'true' if v else 'false'
        if t[0] == 'char': return f"'{v}'"
        if t[0] == 'str': return f'str("{v}")'
        if t[0] == 'opt': return 'none' if v is None else self.code(t[1], v[0])
        if t[0] == 'arr': return '[' + ', '.join(self.code(t[1], w) for w in v) + ']'
        if t[0] == 'struct': return f'{t[1]}(' + ', '.join(f'f{i}: {self.code(f, w)}' for i, (f, w) in enumerate(zip(t[2], v))) + ')'
        fields = t[2][v[0]]
        return f'{t[1]}.V{v[0]}' + (f'({", ".join(f"x{j}: {self.code(f, w)}" for j, (f, w) in enumerate(zip(fields, v[1:])))})' if fields else '')


def program(seed):
    r = random.Random(seed); p = Program(r); functions, main, want = [], [], []
    for k in range(3):
        t = r.choice([p.struct, p.enum])(r.randint(1, 3)) if r.random() < 0.85 else r.choice([('opt', p.struct(1)), ('arr', p.struct(1), 3), ('opt', ('int', 'int')), ('arr', ('str',), 2)])
        values = [p.value(t) for _ in range(8)]
        for _ in range(60): values.append(p.near(t, r.choice(values)))
        values = list(dict.fromkeys(values))[:30]
        arms = ''.join(f'        {i} {{ return {p.code(t, v)} }}\n' for i, v in enumerate(values[:-1]))
        functions.append(f'fn make{k}(n: int) -> {p.text(t)} {{\n    when n {{\n{arms}        _ {{ return {p.code(t, values[-1])} }}\n    }}\n}}')
        steps = [(r.choice([0, 0, 0, 1, 2, 2, 3, 3, 4, 5, 6, 7]), r.randrange(len(values))) for _ in range(300)]
        functions.append(f'''fn steps{k}(all: &[int]) {{
    let mut m: [{p.text(t)}: int] = [:]
    let mut n = 0
    for step in all {{
        n += 1
        let key = make{k}(step / 8)
        when step % 8 {{
            0 {{ m[key] = n }}
            1 {{ *m.get_or_insert(key, 100) += 1 }}
            2 {{ print(m.get(key).copy() else -1) }}
            3 {{ print(m.contains(key), m.len()) }}
            4 {{ print(m.remove(key) else -2) }}
            5 {{ if m.contains(&key) {{ m[key] += 3 }} }}
            6 {{
                let mut sum = 0
                for other, value in m {{ if {'other' if is_copied(t) else '*other'} == key {{ sum += value * 1000 }} else {{ sum += value }} }}
                print(sum)
            }}
            _ {{
                let copy = m.copy()
                print(copy == m, copy.len())
                m = copy
            }}
        }}
    }}
}}''')
        # For what counts of a key: which value is in the map as the key, and the number for it.
        model, n = {}, 0; counts = [p.counts(t, v) for v in values]
        for way, value in steps:
            n += 1; key = counts[value]; there, now = model.get(key, (value, None))
            if way == 0: model[key] = (value, n)
            elif way == 1: model[key] = (there, (100 if now is None else now) + 1)
            elif way == 2: want.append(str(-1 if now is None else now))
            elif way == 3: want.append(f'{str(key in model).lower()} {len(model)}')
            elif way == 4: want.append(str(-2 if now is None else now)); model.pop(key, None)
            elif way == 5:
                if key in model: model[key] = (there, now + 3)
            elif way == 6: want.append(str(sum(v * 1000 if i == value else v for i, v in model.values())))
            else: want.append(f'true {len(model)}')
        main.append(f'    steps{k}(&[{", ".join(str(key * 8 + way) for way, key in steps)}])')
    more = [f'fn more{i}(n: int) -> int {{ return n * {i} + 1 }}' for i in range(70)] if seed % 4 == 0 else []
    if more: functions += [*more, 'fn all_of_them() -> int {\n    let mut sum = 1\n' + ''.join(f'    sum += more{i}(sum % 7)\n' for i in range(70)) + '    return sum\n}']; main.append('    if all_of_them() == 0 { print("no") }')
    return '\n'.join(p.types) + '\n\n' + '\n\n'.join(functions) + '\n\nfn main() {\n' + '\n'.join(main) + '\n}\n', want


def one(args):
    kraken, out, seed = args; code, want = program(seed); base = os.path.join(out, f'key{seed}'); os.makedirs(base, exist_ok=True); path = os.path.join(base, 'main.kr')
    open(path, 'w').write(code)
    def run(cmd, **more):
        try: return subprocess.run(cmd, capture_output=True, text=True, timeout=300, **more)
        except subprocess.TimeoutExpired: return subprocess.CompletedProcess(cmd, 99, '', 'TIMEOUT')
    c = run([kraken, 'emit-c', path])
    if c.returncode != 0: return seed, 'refused', c.stderr[:600]
    open(base + '/main.c', 'w').write(c.stdout)
    # With `-g`, clang 18 took more than 14 GB for one of these programs (seed 777690748), and Linux killed it. The lines are enough.
    built = run(['clang', '-std=c11', '-fwrapv', '-w', '-O1', '-gline-tables-only', '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-DKR_PLAIN_MALLOC', '-o', base + '/safe', base + '/main.c', '-lm', '-pthread'])
    if built.returncode != 0: return seed, 'C ERROR', built.stderr[:900]
    for name, cmd in [('safe', [base + '/safe']), ('release', [kraken, 'run', '--release', path])]:
        env = dict(os.environ, ASAN_OPTIONS='detect_leaks=' + ('1' if sys.platform == 'linux' else '0')); ran = run(cmd, env=env); got = ran.stdout.split('\n')[:-1]
        if ran.returncode != 0: return seed, 'MEMORY BUG' if 'Sanitizer' in ran.stderr or 'runtime error' in ran.stderr else 'CRASH', name + ': ' + ran.stderr[:900]
        if got != want:
            at = next((i for i, (a, b) in enumerate(zip(got, want)) if a != b), min(len(got), len(want))); return seed, 'DIFF', f'{name}: answer {at}: {got[at:at + 1]} and not {want[at:at + 1]}, {len(got)} of {len(want)} answers'
    for name in ('/safe', '/main.c'): os.remove(base + name)
    return seed, 'same', ''


def main():
    kraken, out, seed, count = os.path.abspath(sys.argv[1]), sys.argv[2], int(sys.argv[3]), int(sys.argv[4]); os.makedirs(out, exist_ok=True); found = {}
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for s, what, why in pool.map(one, [(kraken, out, seed + i) for i in range(count)]):
            found[what] = found.get(what, 0) + 1
            if what != 'same' and found[what] <= 5: print(f'{what} seed {s}: {why}')
    print(f'{found.get("same", 0)} of {count} programs give the answers of a map in Python: {found}'); sys.exit(found.get('same', 0) != count)


if __name__ == '__main__': main()
