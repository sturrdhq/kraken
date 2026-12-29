r"""Functions with a mistake in their declaration, and closures in them that use the parameters.

    trait Tt0 { fn one(&self) -> int }
    impl Tt0 for Host0 {
        fn one(&self) -> int { return 1 }
        fn f0(&mut self from it, it: &Item) { run1(|x| self.bag.items.push(it)) }     // the trait has no `f0`
    }

The compiler still checks the body of such a function, but its declaration doesn't count, so nobody knows its signature. This takes a program with
some random functions, and writes one mistake into the declaration of one to three of them: a trait or a type that doesn't exist, a function that the trait
doesn't have, a second type or function with the same name, a wrong `from`, and others.

- The compiler may not stop with an error of its own, neither with the mistakes nor without them.
- It has to name each mistake.
- A function without a signature gets no other errors than the ones that it has with a right declaration.

Usage: declfuzz.py <kraken> <out> <seed> <count> [-v]"""
import collections, concurrent.futures as cf, os, random, re, sys
from ask import ask
from jobs import JOBS

TYPES = '''struct Item { id: int, name: str }
struct Bag { items: [&Item], best: (&Item)?, own: [Item], n: int }
struct Two { bag: &mut Bag, it: &Item }
fn run0(f: &mut fn()) { f() }
fn run1(f: &mut fn(int)) { f(1) }
fn run2(it: &Item, f: &mut fn(int, &Item)) { f(1, it) }
fn give(f: &mut fn(int) -> &Item) -> &Item { return f(0) }
fn number(f: &mut fn(int) -> int) -> int { return f(2) }
'''
# A parameter: its type, and how a body gets to a Bag that it can change, or to an Item.
PARAMS = {
    'bag': ('&mut Bag', ['bag'], []), 'more': ('&mut Bag', ['more'], []), 'two': ('&mut Two', ['two.bag'], ['two.it']), 'both': ('Two', ['both.bag'], ['both.it']),
    'it': ('&Item', [], ['it']), 'all': ('[&Item]', [], ['all[0]']), 'seen': ('&Bag', [], ['seen.items[0]', '&seen.own[0]']), 'n': ('int', [], []),
}
CALLS = ['run0(|| {})', 'run1(|x| {})', 'run2({it}, |x, y| {})', 'run0(|| run1(|x| {}))', 'run1(|x| run0(|| {}))', 'run2({it}, |x, y| run1(|z| {}))']


def body(r, params, has_self):
    bags = [bag for p in params for bag in PARAMS[p][1]] + ['self.bag'] * has_self; items = [it for p in params for it in PARAMS[p][2]]
    out = []
    for i in range(r.randint(1, 4)):
        if not bags: bags = ['mine']; out.append('let mut mine = Bag(items: [], best: none, own: [], n: 0)')
        if not items and bags == ['mine']: items = ['&lone']; out.append('let lone = Item(id: 1, name: str("a"))')
        # What a closure gets as its own parameter can't be stored outside, so that is rare.
        bag, it, way = r.choice(bags), r.choice(items or [f'{b}.items[0]' for b in bags]), r.choice([0, 1, 2, 3, 4, 6, 7, 8] * 3 + [5])
        if way == 0: out.append(f'let list{i} = &mut {bag}.items'); do = f'list{i}.push({it})'
        elif way == 1: out.append(f'let it{i} = {it}'); do = f'{bag}.best = it{i}'
        elif way == 2: out.append(f'let it{i} = give(|x| {it})'); items = [*items, f'it{i}']; continue
        elif way == 3: out.append(f'let it{i} = give(|x| {{ return {bag}.items[x] }})'); do = f'{r.choice(bags)}.items.push(it{i})'
        elif way == 4: out.append(f'print(number(|x| {bag}.n + x))'); continue
        elif way == 5: do = f'{bag}.items.push(y)'
        elif way == 6: out.append(f'let bag{i} = &mut *{bag}' if bag not in ('mine', 'self.bag') else f'let bag{i} = &mut {bag}'); do = f'bag{i}.items.push({it})'
        else: do = f'{bag}.items.push({it})' if way == 7 else f'{bag}.n += {it if it[0] != "&" else "(" + it + ")"}.id'
        calls = [c for c in CALLS if ', y|' in c] if way == 5 else CALLS
        out.append(r.choice(calls).replace('{it}', it).replace('{}', do))
    return out


def function(r, i):
    """The function `f<i>`: where it stands, its parameters with their types, its result and its body."""
    names = r.sample(sorted(PARAMS), r.randint(1, 4)); has_self = r.random() < 0.5
    params = []
    for p in names:
        others = [o for o in names if o != p and o != 'n']; listed = others if r.random() < 0.9 else r.sample(others, r.randint(0, len(others)))
        params.append((p, PARAMS[p][0], listed if PARAMS[p][0].startswith('&mut') else []))
    lent = [p for p in names if PARAMS[p][2]]; result = r.choice(lent) if lent and r.random() < 0.4 else None
    lines = body(r, names, has_self)
    if result: lines.append(f'return give(|x| {r.choice(PARAMS[result][2])})')
    return dict(i=i, has_self=has_self, params=params, result=result, lines=lines, in_trait=has_self and r.random() < 0.6)


def write(f, mistake):
    """The function in a program, with that mistake or with None. The body starts at a line that ends with `// f<i>`."""
    i = f['i']; params = list(f['params']); limit = ''; result = f' -> &Item from {f["result"]}' if f['result'] else ''; before = after = ''
    if mistake == 'the type of a parameter': params.append(('zz', f'Nope{i}', []))
    if mistake == 'a parameter twice': params.append(params[0])
    if mistake == 'the from': params.append(('zz', '&mut Bag', [f'nope{i}']))
    if mistake == 'the type of the result': result = f' -> Nope{i}'
    if mistake == 'the limit': limit = f'[T: Nope{i}]'; params.append(('zz', 'T', []))
    text = [f'{name}: {ty}' + (f' from {", ".join(sources)}' if sources else '') for name, ty, sources in params]
    lent = [p for p, ty, _ in f['params'] if ty != 'int']
    if f['has_self']: text.insert(0, '&mut self' + (f' from {", ".join(lent)}' if lent else ''))
    declared = f'fn f{i}{limit}({", ".join(text)}){result}'; name = f'Host{i}'
    if mistake == 'a type with this name': declared = declared.replace(f'fn f{i}', f'fn Name{i}'); before = f'struct Name{i} {{ n: int }}\n'
    if mistake == 'a second function': before = f'fn f{i}() {{ }}\n'
    if mistake == 'a second method': inside = f'    fn f{i}(&self) {{ }}\n'
    else: inside = ''
    code = '\n'.join(f'        {line}' for line in f['lines']); code = f'    {declared} {{ // f{i}\n{code}\n    }}\n'
    if not f['has_self']: return before + code
    host = f'struct {name} {{\n    bag: Bag\n'
    if not f['in_trait']:
        if mistake == 'a second type': before = f'struct {name} {{ bag: Bag }}\n'
        return f'{before}{host}{inside}{code}}}\n'
    known = f'    {declared}\n' if mistake != 'not in the trait' else ''
    if mistake == 'other parameters than in the trait': known = f'    fn f{i}(&mut self, a: int, b: int, c: int, d: int, e: int)\n'
    if mistake == 'a second type': before = f'struct {name} {{ bag: Bag }}\n'
    if mistake == 'a second impl': after = f'impl Tt{i} for {name} {{\n    fn one(&self) -> int {{ return 2 }}\n{code.replace(f"// f{i}", "// again")}}}\n'
    trait = f'trait Tt{i} {{\n    fn one(&self) -> int\n{known}}}\n'
    of = f'Nope{i}' if mistake == 'the trait' else f'Tt{i}'; to = f'Nope{i}' if mistake == 'the type' else name
    return f'{before}{trait}{host}}}\nimpl {of} for {to} {{\n    fn one(&self) -> int {{ return 1 }}\n{code}}}\n{after}'


# For each mistake: what an error has to say, which functions can have it, and whether the function has no signature then.
IN_TRAIT, METHOD, ALONE = (lambda f: f['in_trait']), (lambda f: f['has_self'] and not f['in_trait']), (lambda f: not f['has_self'])
MISTAKES = {
    'the trait': ('cannot find trait `Nope#`', IN_TRAIT, True), 'the type': ('cannot find type `Nope#`', IN_TRAIT, True),
    'not in the trait': ('the trait `Tt#` has no function `f#`', IN_TRAIT, True), 'other parameters than in the trait': ("`f#` doesn't fit the trait `Tt#`", IN_TRAIT, False),
    'a second impl': ('there are two `impl Tt# for Host#`', IN_TRAIT, False), 'a second type': ('there are two types called `Host#`', lambda f: f['has_self'], True),
    'a second method': ('there are two functions called `Host#.f#`', METHOD, True), 'a second function': ('there are two functions called `f#`', ALONE, True),
    'a type with this name': ('function `Name#` conflicts with existing type `Name#`', ALONE, True), 'the type of a parameter': ('cannot find type `Nope#`', lambda f: True, False),
    'a parameter twice': ('has two parameters called', lambda f: True, False), 'the from': ('has no parameter `nope#`', lambda f: True, False),
    'the type of the result': ('cannot find type `Nope#`', lambda f: True, False), 'the limit': ('cannot find trait `Nope#`', ALONE, False),
}


def errors(text, found):
    """Each error as the function whose body it is in, the line there, and what it says."""
    lines = text.split('\n'); starts = {n: m[1] for n, line in enumerate(lines, 1) if (m := re.search(r'// (\w+)$', line))}; out = []
    for message, at in re.findall(r'^error: (.*)\n(?: *--> .*?:(\d+):\d+)?', found, re.M):
        at = int(at or 0); start = max((n for n in starts if n < at), default=0); end = next((n for n in range(start, len(lines)) if lines[n].startswith('    }')), 0)
        out.append((starts.get(start) if at <= end else None, at - start, message))
    return out


def one(kraken, out, seed):
    r = random.Random(seed); fs = [function(r, i) for i in range(4)]; chosen = {}
    for f in r.sample(fs, r.randint(1, 3)):
        # Every second time one without a signature, because there are more of the others.
        can = [m for m, (_, fits, _) in MISTAKES.items() if fits(f)]; without = [m for m in can if MISTAKES[m][2]]
        chosen[f['i']] = r.choice(without if without and r.random() < 0.7 else can)
    texts = []
    for name, mistakes in (('right', {}), ('wrong', chosen)):
        text = TYPES + ''.join(write(f, mistakes.get(f['i'])) for f in fs) + 'fn main() { }\n'; file = os.path.join(out, f'd{seed}_{name}.kr'); open(file, 'w').write(text)
        q, problem = ask(kraken, 'check', file)
        if problem: return chosen, False, [problem.replace('\n', ' ')]
        texts.append((q.returncode, errors(text, q.stderr), file))
    (code, before, _), (wrong_code, after, file) = texts; problems = []
    if wrong_code == 0: problems.append(f'WRONG PROGRAM ACCEPTED: {list(chosen.values())}: {file}')
    for i, mistake in chosen.items():
        said = MISTAKES[mistake][0].replace('#', str(i))
        if not any(said in message for _, _, message in after): problems.append(f'THE MISTAKE IS MISSING: {mistake}: {said}: {file}')
        elif MISTAKES[mistake][2]:
            more = [e for e in after if e[0] == f'f{i}' and e not in before and said not in e[2]]
            if more: problems.append(f'ANOTHER ERROR, ONLY BECAUSE OF THE MISTAKE: {mistake}: {more[0]}: {file}')
    return chosen, code == 0, problems


def main():
    kraken, out, seed, count = os.path.abspath(sys.argv[1]), sys.argv[2], int(sys.argv[3]), int(sys.argv[4]); os.makedirs(out, exist_ok=True)
    used = collections.Counter(); right = 0; problems = []
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for chosen, accepted, found in pool.map(lambda s: one(kraken, out, s), range(seed * 1000, seed * 1000 + count)): used.update(chosen.values()); right += accepted; problems += found
    print(f'{right} of {count} programs are right without the mistakes; {sum(used.values())} mistakes of {len(used)} kinds; {len(problems)} problems')
    if '-v' in sys.argv: print(used.most_common())
    print('\n'.join(p[:600] for p in problems)); sys.exit(bool(problems))


if __name__ == '__main__': main()
