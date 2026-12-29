"""Programs of the other generators, divided over more than one file. The errors and the output have to stay the same.

A generator such as newfuzz.py writes the programs, right ones and wrong ones, with the types and functions that they share. The same is
written once as one file, and once as a project:

    main.kr          calls every program
    shared.kr        the types and functions, all of them `pub`
    work/one.kr      half of the programs. They import what they need by name, or write `shared.keep(..)`.
    work/two.kr      the other half

For each project:
- The compiler has to refuse the same programs, with the same text in the first error.
- What is left of right programs has to print the same as the one file, with the address checker or as a release build. The last line counts
  those that print something else each time because of the order of a map or a set.
- `kraken test` has to run a `test` block for each program, and count one that fails on purpose.
- Without one of the `pub`, a program that uses that name has to be refused: once for a type, a trait, a function and a constant each.

The shared code also gets a few constants, and every program uses one. In half of the projects, functions of both stand in an `impl` of a
trait. So a call finds its trait through an import, and an `impl` in work/ is for a type of shared.kr.

Next to each project stand three small ones, each with two traits of the same name in two files and one type with an `impl` for each, in files
of their own. Each call has to find the function of its trait. Then one `impl` gets a mistake, and the error has to be in its file.

Usage: splitfuzz.py <kraken> <out> <seed> <count>, with one project for each of `count`."""
import collections, concurrent.futures as cf, importlib, os, random, re, shutil, subprocess, sys
from storefuzz import build_and_run, build_as_users_do, errors, write
from jobs import JOBS
from traitfuzz import Version, compare_parts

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


def with_file(t, names):
    """The program `t` with `shared.` before every name that comes from that file."""
    # Not for a variant in an arm, `{ Two { .. } Three { .. } }`, which can have the name of a type.
    # Not in a text that starts and ends in the same line, and not after a point (but after `..`) or as the name of an argument.
    return re.sub(rf'(?<!\w)(?<!(?<!\.)\.)({"|".join(names)})\b(?!: |_)', lambda m: m[0] if t.startswith(' {', m.end()) and re.search(r'([{}] |^ *)$', t[:m.start()].split('\n')[-1]) else f'shared.{m[1]}', t)


def project(D, r, imports, shared, programs, qualified):
    """Writes the project, and gives its main file and where each program starts."""
    shutil.rmtree(D, ignore_errors=True); os.makedirs(D + '/work'); names = re.findall(NAMES, shared, re.M); starts = {}; write(D + '/shared.kr', imports + public(shared))
    halves = {'one': [i for i in programs if i % 4 < 2], 'two': [i for i in programs if i % 4 >= 2]}
    for file, mine in halves.items():
        q = qualified[file]; out = imports + ('import "shared"\n' if q else f'import {{ {", ".join(names)} }} from "shared"\n')
        for i in mine:
            t = re.sub(r'^fn go_', 'pub fn go_', programs[i], flags=re.M)
            if q: t = with_file(t, names)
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


def two_traits(K, D, r):
    """Two traits with the same name in two files, and one type with an `impl` for each of them, in files of their own. A call has to find the
    function of the right one. Then one `impl` gets a mistake, and that file needs an error."""
    TYPES = {'int': '3', 'bool': 'true', '&str': '"abc"', '&[int]': '&[1, 2]', 'str': 'f"{n}"', '[int]': '[4, 5]'}; n = collections.Counter(); bad = []; D += '_two'; shutil.rmtree(D, ignore_errors=True); os.makedirs(D)
    name, kind, f = r.choice(['Shape', 'Reads']), r.choice(['struct', 'struct', 'enum']), r.choice(['area', 'put']); me = r.choice(['&self', '&self', '&mut self', 'self']); same = r.random() < .6
    params = {t: r.choices(list(TYPES), k=r.randint(1, 3)) for t in ('one', 'two')}
    if same: params['two'] = params['one']   # then only the name of the file tells which one it is
    sig = lambda ps, me=me, back=' -> int': f'fn {f}({", ".join([me, *(f"a{k}: {p}" for k, p in enumerate(ps))])}){back}'; number = {'one': r.randrange(100, 200), 'two': r.randrange(200, 300)}
    for t in ('one', 'two'): write(f'{D}/{t}.kr', f'pub trait {name} {{ {sig(params[t])} }}\n')
    write(D + '/kind.kr', 'pub struct Sq { pub n: int }\n' if kind == 'struct' else 'pub enum Sq { Has(int), Not }\n'); new = 'Sq(n: 5)' if kind == 'struct' else 'Sq.Has(5)'
    def impl(t, text):
        whole = r.random() < .5; return write(f'{D}/for_{t}.kr', ('import "' + t + '"\n' if whole else f'import {{ {name} }} from "{t}"\n') + f'import {{ Sq }} from "kind"\nimpl {t + "." if whole else ""}{name} for Sq {{ {text} {{ return {number[t]} }} }}\n')
    for t in ('one', 'two'): impl(t, sig(params[t]))
    how = {'&self': '&', '&mut self': '&mut ', 'self': ''}[me]; calls = []; want = []
    for t in r.choices(['one', 'two'], k=4): calls.append(f'    {{ let n = 1; let mut s = {new}; print({"one." if t == "one" else ""}{name}.{f}({", ".join([how + "s", *(TYPES[p] for p in params[t])])})) }}\n'); want.append(str(number[t]))
    # A file that imports only one of the two finds the function of that one with a point.
    t = r.choice(['one', 'two']); point = f'    {{ let n = 1; let mut s = {new}; print(s.{f}({", ".join(TYPES[p] for p in params[t])})) }}\n'
    write(D + '/point.kr', f'import {{ {name} }} from "{t}"\nimport {{ Sq }} from "kind"\npub fn go() {{\n{point}}}\n'); calls.append('    point.go()\n'); want.append(str(number[t]))
    main = write(D + '/main.kr', f'import "one"\nimport "point"\nimport "for_one"\nimport "for_two"\nimport {{ {name} }} from "two"\nimport {{ Sq }} from "kind"\nfn main() {{\n' + ''.join(calls) + '}\n'); out, end = build_and_run(K, main)
    if end or out.split() != want: return n, [f'TWO TRAITS with one name in {main}: {end or out.split()}, and it has to be {want}']
    n['two'] = len(calls); t = r.choice(['one', 'two']); ps = list(params[t]); w = r.randrange(5); k = r.randrange(len(ps)); back = ' -> int'; mine = me
    if w < 2: ps[k] = r.choice([x for x in ('int', 'bool', '&str', '&mut str', '&mut [int]', '&[int]', 'str') if x != params[t][k]])
    elif w == 2: ps = ps[:k] + ps[k + 1:] if r.random() < .5 else ps + ['int']
    elif w == 3: mine = r.choice([x for x in ('&self', '&mut self', 'self') if x != me])
    else: back = ' -> u8'
    file = impl(t, sig(ps, mine, back)); x = subprocess.run([K, 'check', main], capture_output=True, text=True, errors='replace')
    if x.returncode != 1 or 'panicked' in x.stderr or "doesn't fit the trait" not in x.stderr or f'for_{t}.kr:3:' not in x.stderr: bad.append(f'ACCEPTED an `impl` in {file} that doesn\'t fit the trait in {t}.kr, or no error there: {x.stderr[:200]!r}')
    else: n['wrong'] = 1; shutil.rmtree(D)
    return n, bad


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
        if place(end)[:40] != place(end2)[:40]: bad.append(f'{seed} DIFFERS in the end, {f} and {g}: {end or "ends"}, {end2 or "ends"}')
        elif out != out2:
            differ, own = compare_parts(lambda: run(K, f)[0], out, out2); n['own order'] += len(own)
            if differ: bad.append(f'{seed} DIFFERS in the output of {", ".join(f"go_{i}" for i in sorted(differ))}, {f} and {g}')
        if not end and not end2:
            # `kraken test` with a block for each, and one that fails.
            t = open(g).read(); write(g, t + ''.join(f'test "go {i}" {{ go_{i}() }}\n' for i in both) + 'test "wrong" { assert(1 == 2) }\n')
            x = subprocess.run([K, 'test', g], capture_output=True, text=True, errors='replace', timeout=300); said = x.stdout + x.stderr
            if x.returncode == 0 or not re.search(rf'\b{len(both)} passed', said) or not re.search(r'\b1 failed', said): bad.append(f'{seed} TEST: {len(both)} have to pass and 1 to fail in {g}: {said[-200:]!r}')
            else: n['tests'] += len(both)
            write(g, t)
        # Without the `pub` of a name that a program uses: a type, a trait, a function and a constant.
        named = re.findall(NAMES.replace('?:pub )?(?:', '?:pub )?('), shared, re.M); texts = [with_file(p, [m for _, m in named]) for p in both.values()]
        used = [m for m in named if any(re.search(rf'\bshared\.{m[1]}\b', p) for p in texts)]; s = f'{D}/shared.kr'; t = open(s).read()
        for kind in ('struct', 'enum'), ('trait',), ('fn',), ('const',):
            names = [m for k, m in used if k in kind]
            if not names: continue
            m = r.choice(names); write(s, re.sub(rf'^pub (struct|enum|trait|fn|const) {m}\b', rf'\1 {m}', t, flags=re.M)); x = subprocess.run([K, 'check', g], capture_output=True, text=True, errors='replace')
            if x.returncode != 1 or m not in x.stderr or 'panicked' in x.stderr: bad.append(f'{seed} ACCEPTED a use of {m}, which is not `pub`, in {g}'); break
            n['private'] += 1; write(s, t)
    for k in range(3): more, wrong = two_traits(K, f'{D}_{k}', r); n += more; bad += [f'{seed} {x}' for x in wrong]
    return n, bad


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT)))
    n = sum((x for x, _ in results), collections.Counter()); bad = [b for _, bs in results for b in bs]
    for b in bad: print(b)
    print(f'{n["accepted"]} programs accepted and {n["refused"]} refused in the same way in more than one file, {n["tests"]} ran in `kraken test`, {n["private"]} private names refused, {n["two"]} calls of two traits with one name, {n["wrong"]} wrong `impl`s in another file refused, {n["own order"]} programs with an order of their own; {len(bad)} problems')
