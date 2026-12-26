"""Programs of the other generators, divided over more than one file. The errors and the output have to stay the same.

A generator such as newfuzz.py writes the programs, right ones and wrong ones, with the types and functions that they share. The same is
written once as one file, and once as a project:

    main.kr          calls every program
    shared.kr        the types and functions, all of them `pub`
    work/one.kr      half of the programs. They import what they need by name, or write `shared.keep(..)`.
    work/two.kr      the other half

For each project:
- The compiler has to refuse the same programs, with the same text in the first error.
- What is left of right programs has to print the same as the one file, with the address checker or as a release build.
- `kraken test` has to run a `test` block for each program, and count one that fails on purpose.
- Without one of the `pub`, a program that uses that name has to be refused: once for a type, a trait, a function and a constant each.

The shared code also gets a few constants, and every program uses one. In half of the projects, functions of both stand in an `impl` of a
trait. So a call finds its trait through an import, and an `impl` in work/ is for a type of shared.kr.

Usage: splitfuzz.py <kraken> <out> <seed> <count>, with one project for each of `count`."""
import collections, concurrent.futures as cf, importlib, os, random, re, shutil, subprocess, sys
from storefuzz import build_and_run, build_as_users_do, errors, write
from jobs import JOBS
from traitfuzz import Version

NAMES = r'^(?:pub )?(?:struct|enum|trait|fn|const) (\w+)'

CONSTANTS = 'const ROUNDS: int = 3\nconst HELLO: &str = "hello"\nconst SMALL: usize = 2\n'
USES = ['print(ROUNDS)', 'print(HELLO, HELLO.len())', 'for i9 in 0..ROUNDS { print(HELLO, i9) }', 'let c9 = [ROUNDS, 7]; print(c9[0] + ROUNDS)', 'if HELLO.len() > SMALL { print(HELLO) }', 'print([5, 6, 7][SMALL])', 'print(f"{HELLO} {ROUNDS}")']


def public(text):
    """Every type, field, method and function gets a `pub`."""
    text = re.sub(r'^(struct|enum|trait|fn|const) ', r'pub \1 ', text, flags=re.M); out = []; inside = ''
    for l in text.split('\n'):
        m = re.match(r'pub (struct|enum) ', l)
        if m and l.rstrip().endswith('{'): inside = m[1]
        elif m and m[1] == 'struct': head, fields = l.split('{', 1); l = head + '{' + re.sub(r'(^|, ) ?(?=\w+: )', lambda c: (c[1] or ' ') + 'pub ', fields)
        elif l.startswith('}'): inside = ''
        elif inside and re.match(r'    (auto )?fn ', l) or inside == 'struct' and re.match(r'    \w+: ', l): l = '    pub ' + l[4:]
        out.append(l)
    return '\n'.join(out)


def programs_of(r):
    """The shared code of one of the generators, its imports, and some of its programs."""
    name = r.choice(['newfuzz', 'newfuzz', 'forfuzz', 'jumpfuzz', 'rustfuzz', 'libfuzz']); g = importlib.import_module(name); out = {}
    if name in ('jumpfuzz', 'rustfuzz'): shared = g.KRAKEN; out = {i: g.Program(r).write(i)[0] for i in range(24)}
    else:
        shared = g.SHARED
        for i in range(12): wrong, safe, _ = g.programs(g.pick(r)); out[2 * i] = wrong(2 * i); out[2 * i + 1] = safe[0][1](2 * i + 1)
    # A constant in each program, right after its first line. A program of jumpfuzz.py that can fail stands in `run_1`, and `go_1` calls it.
    for i, t in out.items(): out[i] = re.sub(rf'(?m)^(fn (?:go|run)_{i}\(.*\{{)\n', lambda m: f'{m[1]}\n    {r.choice(USES)}\n', t, count=1); assert out[i] != t, t
    shared += CONSTANTS
    imports = ''.join(re.findall(r'^import .*\n', shared, re.M)); shared = re.sub(r'^import .*\n', '', shared, flags=re.M)
    if r.random() < .5:
        text = Version(shared + ''.join(f'//@{i}\n{t}' for i, t in out.items()), r, share=.7, shared=len(shared)).text
        shared, *rest = re.split(r'^//@(\d+)\n', text, flags=re.M); out = {int(i): t for i, t in zip(rest[::2], rest[1::2])}; name += '_traits'
    return name, imports, shared, out


def one_file(D, imports, shared, programs):
    out = imports + shared; starts = {}
    for i, t in programs.items(): starts[i] = out.count('\n') + 1; out += t
    return write(D + '_one.kr', out + 'fn main() {\n' + ''.join(f'    print("@{i}")\n    go_{i}()\n' for i in programs) + '}\n'), starts


def project(D, r, imports, shared, programs, qualified):
    """Writes the project, and gives its main file and where each program starts."""
    shutil.rmtree(D, ignore_errors=True); os.makedirs(D + '/work'); names = re.findall(NAMES, shared, re.M); starts = {}; write(D + '/shared.kr', imports + public(shared))
    halves = {'one': [i for i in programs if i % 4 < 2], 'two': [i for i in programs if i % 4 >= 2]}
    for file, mine in halves.items():
        q = qualified[file]; out = imports + ('import "shared"\n' if q else f'import {{ {", ".join(names)} }} from "shared"\n')
        for i in mine:
            t = re.sub(r'^fn go_', 'pub fn go_', programs[i], flags=re.M)
            # Not in a text that starts and ends in the same line, and not after a point (but after `..`) or as the name of an argument.
            if q: t = re.sub(rf'(?<!\w)(?<!(?<!\.)\.)({"|".join(names)})\b(?!: |_)', r'shared.\1', t)
            starts[i] = file, out.count('\n') + 1; out += t
        write(f'{D}/work/{file}.kr', out)
    calls = ', '.join(f'go_{i}' for i in programs)
    write(D + '/main.kr', (f'import {{ {calls} }} from "work"\n' if programs else '') + 'fn main() {\n' + ''.join(f'    print("@{i}")\n    go_{i}()\n' for i in programs) + '}\n')
    return D + '/main.kr', starts


def project_errors(K, main, starts):
    """The first error of each program."""
    x = subprocess.run([K, 'check', main], capture_output=True, text=True, errors='replace', timeout=120); found = {}
    if 'panicked' in x.stderr or x.returncode not in (0, 1): return found, f'CHECKER CRASH: {x.stderr[:300]}', False
    for e in re.split(r'^(?=error: )', x.stderr, flags=re.M)[1:]:
        at = re.search(r'^ *(?:-->|:::) (?:.*/)?work/(one|two)\.kr:(\d+):', e, re.M); own = [i for i, (f, s) in starts.items() if at and f == at[1] and s <= int(at[2])]
        found.setdefault(own[-1] if own else None, e.split('\n')[0][7:])
    return found, '', x.returncode == 0


def one(K, D, seed):
    r = random.Random(seed); name, imports, shared, programs = programs_of(r); bad = []; n = collections.Counter(); D = f'{D}/{seed}_{name}'
    qualified = {f: r.random() < .5 for f in ('one', 'two')}; strip = lambda e: e.replace('shared.', '')
    # An error in one program can hide another, so both sides go on without the refused ones until nothing is refused.
    def refused(errors_of):
        left = dict(programs); out = {}
        while left:
            found, wrong, ok = errors_of(left)
            if ok or wrong: return out, left, wrong
            if not any(i in left for i in found): return out, left, f'REFUSED without an error in one of the programs: {list(found.values())[:2]}'
            for i in found:
                if i in left: out[i] = found[i] if isinstance(found[i], str) else found[i][0]; left.pop(i)
        return out, left, ''
    a, left, wrong = refused(lambda p: errors(K, *one_file(D, imports, shared, p)))
    if wrong: return n, [f'{seed} {wrong} in {D}_one.kr']
    b, left2, wrong = refused(lambda p: project_errors(K, *project(D, r, imports, shared, p, qualified)))
    if wrong: return n, [f'{seed} {wrong} in {D}']
    for i in programs:
        if strip(a.get(i, '')) == strip(b.get(i, '')): n['refused' if i in a else 'accepted'] += 1; continue
        f, _ = project(f'{D}_{i}', r, imports, shared, {i: programs[i]}, qualified); bad.append(f'{seed} DIFFERS in {f}: one file: {a.get(i, "accepted")!r}, a project: {b.get(i, "accepted")!r}')
    # The programs that are left can still be wrong (the generator knows that), so they only run if both sides accept them and nothing stops.
    both = {i: programs[i] for i in left if i in left2}
    if both and not bad:
        run = build_and_run if r.random() < .5 else build_as_users_do; f, _ = one_file(D, imports, shared, both); out, end = run(K, f); g, _ = project(D, r, imports, shared, both, qualified); out2, end2 = run(K, g)
        place = lambda e: re.sub(r'0x[0-9a-f]+|/\S+', '', e)
        # Maps have another order in each run.
        if (sorted(out.split('\n')), place(end)[:40]) != (sorted(out2.split('\n')), place(end2)[:40]): bad.append(f'{seed} DIFFERS in the output, {f} and {g}: {end or "ends"}, {end2 or "ends"}')
        if not end and not end2:
            # `kraken test` with a block for each, and one that fails.
            t = open(g).read(); write(g, t + ''.join(f'test "go {i}" {{ go_{i}() }}\n' for i in both) + 'test "wrong" { assert(1 == 2) }\n')
            x = subprocess.run([K, 'test', g], capture_output=True, text=True, errors='replace', timeout=300); said = x.stdout + x.stderr
            if x.returncode == 0 or not re.search(rf'\b{len(both)} passed', said) or not re.search(r'\b1 failed', said): bad.append(f'{seed} TEST: {len(both)} have to pass and 1 to fail in {g}: {said[-200:]!r}')
            else: n['tests'] += len(both)
            write(g, t)
        # Without the `pub` of a name that a program uses: a type, a trait, a function and a constant.
        used = [m for m in re.findall(NAMES.replace('?:pub )?(?:', '?:pub )?('), shared, re.M) if any(re.search(rf'(?<![\w."]){m[1]}\b', p) for p in both.values())]; s = f'{D}/shared.kr'; t = open(s).read()
        for kind in ('struct', 'enum'), ('trait',), ('fn',), ('const',):
            names = [m for k, m in used if k in kind]
            if not names: continue
            m = r.choice(names); write(s, re.sub(rf'^pub (struct|enum|trait|fn|const) {m}\b', rf'\1 {m}', t, flags=re.M)); x = subprocess.run([K, 'check', g], capture_output=True, text=True, errors='replace')
            if x.returncode != 1 or m not in x.stderr or 'panicked' in x.stderr: bad.append(f'{seed} ACCEPTED a use of {m}, which is not `pub`, in {g}'); break
            n['private'] += 1; write(s, t)
    return n, bad


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT)))
    n = sum((x for x, _ in results), collections.Counter()); bad = [b for _, bs in results for b in bs]
    for b in bad: print(b)
    print(f'{n["accepted"]} programs accepted and {n["refused"]} refused in the same way in more than one file, {n["tests"]} ran in `kraken test`, {n["private"]} private names refused; {len(bad)} problems')
