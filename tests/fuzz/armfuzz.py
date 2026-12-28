"""An arm of a `when` that can never run changes nothing.

    when w { One(a) { f(a) } _ { w = Way.Not } }        when w { One(a) { f(a) } _ { w = Way.Not } Two(b) { let zq = b; w = Way.Not } }

This takes the programs of other tests, right and wrong ones: storefuzz, deepfuzz, forfuzz, newfuzz, libfuzz, jumpfuzz and letfuzz. It also
writes some itself: a `when` with a value that holds pointers, and arms that change, move or close what they point at. Then it puts arms into
them that can never run: variants after `_`, a second `_`, a number or a text after `_`, or a `_` after all variants. Such an arm is empty or
has the same body as another one. A new arm only takes something out of the value if another arm does that too, and leaves the value without it.
Else the value would be gone after the `when`, or in the next round of a loop, and that is an error, in Rust too.
- No version of a wrong program loses an error, and no version of a right one gets one.
- What is right prints the same, closes the same values in the same order, and frees everything.

Usage: armfuzz.py <kraken> <out> <seed> <count> [-v]. With `-v`, it says which versions had another answer."""
import collections, concurrent.futures as cf, os, random, re, sys

from jobs import JOBS
from storefuzz import build_and_run
from traitfuzz import SOURCES, Version, after_text, answer, base, close_of, compare_parts, owners, split

VERSIONS = 3
KRAKEN = '''struct Tag {
    text: &str

    auto fn close(self) { print("close", self.text) }
}
enum Way { One(Tag), Two(Tag, int), Three([&str]), Not }
fn long(k: int) -> str { return f"a text that is long enough for the heap {k}" }
fn yes() -> bool { return true }
'''


def program(r, i):
    """One function of its own. Many of them are wrong."""
    n = iter(range(100)); text = lambda: r.choice(['text', 'text', 'text', 'more'])
    def value():
        return r.choice([f'Way.One(Tag(text: &{text()}))', f'Way.Two(Tag(text: &{text()}), {r.randrange(9)})', f'Way.Three([&{text()}, &{text()}])', 'Way.Not'])
    def does(names, most):
        out = []
        for _ in range(r.randint(0, most)):
            k = r.randrange(11); v = f'v{next(n)}'; a = r.choice(names) if names else None
            if k < 3: out.append(f'{text()} = long({r.randrange(10, 99)})')
            elif k == 3: out.append(f"{text()}.push('x')")
            elif k == 4: out.append(f'let {v} = {text()}')
            elif k < 7: out.append(r.choice(['w = Way.Not', f'w = {value()}']))
            elif k == 7: out.append(f'print({text()})')
            elif k == 8: out.append(f'let {v} = {value()}')
            elif k == 9 and most > 1: out.append(r.choice(['if yes() { return }', 'if !yes() { return }', 'return']))
            elif a: out.append(r.choice([f'print({a})', f'let {v} = {a}', f'kept.push({a})']) if a[0] == 'n' else r.choice([f'print({a}.text)', f'let {v} = {a}', f'tags.push({a})']) if a[0] == 't' else f'print({a}.len())')
            if out and out[-1] == 'return': break
        return out
    a, b, c = f't{next(n)}', f't{next(n)}', f'l{next(n)}'; hide = lambda x: x if r.random() < .8 else '_'; arms = []
    for p, v in r.sample([('One({})', a), ('Two({}, _)', b), ('Three({})', c)], r.choice([1, 1, 2, 3])): v = hide(v); arms.append((p.format(v), [v] if v != '_' else []))
    if r.random() < .3: arms.append(('Not', []))
    if len(arms) < 4: arms.append(('_', []))
    if r.random() < .3:
        # A text or a number, with every arm once, also what a new arm asks for.
        texts = r.random() < .7; names = ['"one"', '"two"', '"three"'] if texts else ['1', '2 | 3', '4']; some = r.sample(names, r.randint(1, 3)) + ['_']; k = iter(range(100, 200)); v = f'n{next(n)}'
        loop = f'for {v} in ' + ('["two", "zd", "one", "four", "three"]' if texts else '[2, 60, 1, 7, 4, 3]') + ' {'
        body = [loop, f'    print(when {v} {{ {" ".join(f"{p} {{ {next(k)} }}" for p in some)} }})', f'    when {v} {{'] + [f'        {p} {{ {"; ".join([f"print({next(k)})", *does([], 2)])} }}' for p in some] + ['    }', '}'] + does([], 2)
        return f'fn go_{i}() {{\n' + ''.join(f'    {l}\n' for l in ['let mut text = long(1)', 'let mut more = long(2)', f'let mut w = {value()}', *body]) + '}\n'
    how = r.choice(['w'] * 5 + ['&w', '&mut w', value()]); body = [f'when {how} {{'] + [f'    {p} {{ {"; ".join(does(names, 3))} }}' for p, names in arms] + ['}'] + does([], 2)
    if r.random() < .3: body = ['for _ in 0..2 {'] + ['    ' + l for l in body] + ['}']
    joined = '\n'.join(body); lists = [f'let mut {x}: [{t}] = []' for x, t in (('kept', '&str'), ('tags', 'Tag')) if x + '.' in joined]
    return f'fn go_{i}() {{\n' + ''.join(f'    {l}\n' for l in ['let mut text = long(1)', 'let mut more = long(2)', *lists, f'let mut w = {value()}', *body]) + '}\n'


SOURCES['arms'] = KRAKEN, lambda r, i: (program(r, i), program(r, i + 1))
NAME = re.compile(r'(?<![\w.])[a-z]\w*\b(?!\()')


def skip(t, i):
    """The next place after the bracket or the text that starts at `i`, or after this one character."""
    if t[i] in '([{': return close_of(t, i) + 1
    if t[i] == '"': return after_text(t, i)[0]
    if m := re.compile(r"'(?:\\.|[^'\\])'|//.*").match(t, i): return m.end()
    return i + 1


def last(t, i, end):
    """The last statement of a body: what stands after the last `;` or new line outside of all brackets."""
    s = i
    while i < end:
        if t[i] in ';\n': i += 1; s = i if t[i:end].strip() else s
        else: i = skip(t, i)
    return t[s:end].strip()


def whens(t):
    """All `when`s in the code: the place of its value, of the bracket that ends it, and its arms. An arm is the place of its pattern, of its
    `{` and of its `}`."""
    out = []; i = 0
    while m := re.compile(r'"|//.*|\'(?:\\.|[^\'\\])\'|\bwhen (?=[^{])').search(t, i):
        i = m.end()
        if m[0] == '"': i = after_text(t, m.start())[0]; continue
        if m[0] != 'when ': continue
        a = i
        while t[a] != '{': a = skip(t, a)
        end = close_of(t, a); arms = []; p = a + 1
        while p < end:
            if t[p].isspace(): p += 1; continue
            if t.startswith('//', p): p = skip(t, p); continue
            b = p
            while t[b] != '{': b = skip(t, b)
            arms.append((p, b, close_of(t, b))); p = arms[-1][2] + 1
        out.append((i, end, arms))
    return out


def variants(t):
    """The place of each enum, and its variants with the types of the values that each one has."""
    out = []
    for m in re.finditer(r'^enum \w+(?:\[[^\]]*\])? \{', t, re.M):
        a = m.end() - 1; b = close_of(t, a); i = a + 1; vs = {}
        while i < b:
            w = re.compile(r'[A-Z]\w*').match(t, i)
            if t.startswith('fn ', i) or t.startswith('auto fn ', i):
                while t[i] != '{': i = skip(t, i)
                i = skip(t, i); continue
            if not w: i = skip(t, i); continue
            i = w.end(); vs[w[0]] = []
            if t[i] == '(': vs[w[0]] = [t[x:y] for x, y in split(t, i + 1, close_of(t, i))]; i = skip(t, i)
        out.append((m.start(), vs))
    return out


COPIED = re.compile(r'&(?!mut\b).*|int|uint|bool|char|byte|float|[iu]size|[iuf]\d+', re.S)


def leaves_a_hole(t, value, arm, vs):
    """Does this arm take something out of the variable `value`, so that a part of it is missing after the `when`?"""
    p, b, e = arm; m = re.fullmatch(r'([A-Z]\w*)\((.*)\)', t[p:b].strip(), re.S); body = t[b:e]
    if not m or m[1] not in vs or re.search(rf'\b{value}\b|\b(?:return|break|continue|fail|try)\b', body): return False
    names = [t[x:y] for x, y in split(t, p + m.start(2), p + m.end(2))]
    return any(re.fullmatch(r'[a-z]\w*', x) and not COPIED.fullmatch(kind) and re.search(rf'\blet \w+ = {x}\b(?!\.)', body) for x, kind in zip(names, vs[m[1]]))


def loosen(t, r):
    """In some `when`s with all variants, one of them goes away, and the last arm becomes a `_`."""
    for a, end, arms in sorted(whens(t), key=lambda w: -w[1]):
        patterns = [t[p:b].strip() for p, b, _ in arms]
        if len(arms) < 3 or not re.fullmatch(r'[A-Z]\w*', patterns[-1]) or r.random() < .4: continue
        p, b, _ = arms[-1]; q, _, e = arms[r.randrange(1, len(arms) - 1)]; t = t[:q] + t[e + 1:p] + '_ ' + t[b:]
    return t


class Dead(Version):
    """The text with more arms. Everything in a new arm stands for the place that it was copied from."""
    def __init__(self, t, r, share):
        self.t, self.out, self.src, self.exact, self.starts, self.size = t, [], [], [], [], 0; self.names = set(); self.kinds = collections.Counter(); enums = variants(t); i = 0; self.new = []
        for a, end, arms in sorted(whens(t), key=lambda w: w[1]):
            if r.random() > share: continue
            value = t[a:arms[0][0]].rstrip(' \n{') if arms else ''
            kind, new = self.arms(r, value, arms, enums)
            if not new: continue
            self.kinds[kind] += 1; self.put(t[i:end], i, True); i = end; at = self.size
            for pattern, first, body in new:
                self.put(f' {pattern} {{ {first}', end)
                if body: _, b, e = body; self.put(t[b + 1:e], b + 1, True)
                self.put('} ', end)
            self.new.append((at, self.size))
        self.put(t[i:], i, True); self.text = ''.join(self.out); self.lines = [0]
        for l in self.text.split('\n'): self.lines.append(self.lines[-1] + len(l) + 1)

    def is_new(self, line, column):
        """Is this place in one of the new arms?"""
        at = self.lines[line - 1] + column - 1
        return any(a <= at < b for a, b in self.new)

    def arms(self, r, value, arms, enums):
        """What kind of arms come to this `when`, and for each one its pattern, what stands before the copied body, and the arm that has this body."""
        t = self.t; patterns = [t[p:b].strip() for p, b, _ in arms]
        if not patterns: return '', []
        plain = [x for x, p in zip(arms, patterns) if not NAME.search(re.sub(r'"(?:\\.|[^"\\])*"|\b(?:none|true|false)\b', '', p))]
        if '_' not in patterns: return '_ at the end', [('_', '', r.choice(plain))] if plain else []
        rest = arms[patterns.index('_')]; seen = {w for p in patterns for w in re.findall(r'\b[A-Z]\w*', p)}
        gives = [x for _, b, e in arms if (x := last(t, b + 1, e)) and not x.endswith((';', '}')) and not re.match(r'(?:let |return\b|break\b|continue\b|print\(|[\w.*()]+ = |[\w.]+\.push\()[^;\n]*$', x)]
        # The other arms can give a variable its value back, or leave. Then an empty one would need another error after this `when`.
        if not gives and not re.search(r'\b(return|break|continue)\b', t[rest[1]:rest[2]]) and not re.search(r'[^=!<>]=(?![=>])', re.sub(r'\blet (?:mut )?\w+(?:: [^=]*)? =', '', t[rest[1] + 1:rest[2]])) and r.random() < .6: rest = None
        # What another arm does, so the output tells which one ran. Not for an enum: in the arm of another variant, more can be borrowed.
        elif re.match(r'["\d-]', patterns[0]) and r.random() < .5: rest = r.choice(plain)
        if seen and r.random() < .8:
            # The last enum before this place that has all of them.
            fits = [vs for at, vs in enums if seen <= set(vs) and at < arms[0][0]]; free = [(v, len(kinds)) for v, kinds in (fits[-1] if fits else {}).items() if v not in seen]; out = []; took = False
            may_take = len(plain) < len(arms)
            if may_take and (m := re.fullmatch(r'([a-z]\w*)(?:\.\w+)*', value)):
                may_take = any(leaves_a_hole(t, m[1], x, fits[-1]) for x in arms) and not (rest and re.search(rf'\b{m[1]}\b', t[rest[1]:rest[2]])) if fits else False
            for v, n in free if r.random() < .6 else r.sample(free, min(1, len(free))):
                names = [f'zd{k}' if may_take and r.random() < .8 else '_' for k in range(n)]; used = [x for x in names if x != '_']; took |= bool(used)
                out.append((v + (f'({", ".join(names)})' if n else ''), ''.join(f'let _ = {x}; ' if r.random() < .3 else f'let zq{x} = {x}; ' for x in used), rest))
            if out: return 'variants that take' if took else 'variants', out
        if re.fullmatch(r'-?\d+(?: \| -?\d+)*', patterns[0]): return 'a number', [(str(r.randrange(50, 99)), '', rest)]
        if patterns[0].startswith('"'): return 'a text', [('"zd"', '', rest)]
        return 'a second _', [('_', '', rest)]


def errors(K, path, text):
    """An empty new arm moves nothing. So what "was already moved" without it only "may have already been moved"."""
    got, wrong = answer(K, path, text, ())
    return [(l, c, m.replace('was already moved', 'may have already been moved')) for l, c, m in got], wrong


def one(K, D, seed, source):
    r = random.Random(f'{seed} {source}'); n = collections.Counter(); bad = []; seen = []; _, programs = base(source, r); t, programs = base(source, r, None, {i: loosen(p, r) for i, p in programs.items()}); f = f'{D}/{seed}_{source}'; of = owners(t)
    first, wrong = errors(K, f + '.kr', t); n['functions'] = len(programs)
    if wrong: return n, [f'{seed} {wrong}'], seen
    refused = {int(m[1]) for l, _, _ in first if (m := re.search(r'_(\d+)$', of[l] or ''))}; n['refused'] = len(refused)
    if lost := [(l, m) for l, _, m in first if not re.search(r'_\d+$', of[l] or '')]: return n, [f'{seed} STUCK, line {lost[0][0]} of {f}.kr is in no program, and it has "{lost[0][1]}"'], seen
    wrong_ones = {of[l] for l, _, _ in first}; want = {(l, m) for l, _, m in first if not m.endswith('is not exhaustive')}   # a new `_` repairs that
    for k in range(VERSIONS):
        v = Dead(t, r, [1, .3, .6][k % 3]); g = f'{f}_{k}.kr'; got, wrong = errors(K, g, v.text); n.update({f'arm {k}': c for k, c in v.kinds.items()}); n['arms'] += sum(v.kinds.values())
        if wrong: bad.append(f'{seed} {wrong}'); continue
        inside = {(v.at(l, c), m): l for l, c, m in got if v.is_new(l, c)}; got = {(v.at(l, c), m): l for l, c, m in got if not v.is_new(l, c)}; got.update((x, l) for x, l in inside.items() if x not in want)
        got = {x: l for x, l in got.items() if x in want or of[x[0]] not in wrong_ones}   # one more error in a wrong program is fine
        if want == set(got): os.remove(g); continue
        l, m = min(want ^ set(got)); seen.append((source, m)); bad.append(f'{seed} ANOTHER ANSWER for {of[l]}, line {l} of {f}.kr' + (f' and line {got[l, m]} of {g}: only the second' if (l, m) in got else f': only it, and not {g},') + f' has "{m}"')
    good = [i for i in programs if i not in refused]
    while good:   # one error can hide another
        t2, _ = base(source, r, good, programs); again, wrong = answer(K, f + '_run.kr', t2, ())
        if wrong: return n, bad + [f'{seed} {wrong}'], seen
        if not again: break
        less = [i for i in good if i not in {int(m[1]) for l, _, _ in again if (m := re.search(r'_(\d+)$', owners(t2)[l] or ''))}]; good = less if len(less) < len(good) else []
    if good:
        v = Dead(t2, r, 1); n['arms'] += sum(v.kinds.values()); g = f'{f}_run.kr'; h = f'{f}_run_dead.kr'; open(g, 'w').write(t2); open(h, 'w').write(v.text); (out, wrong), (out2, wrong2) = build_and_run(K, g), build_and_run(K, h)
        if wrong: bad.append(f'{seed} {wrong} in {g}')
        elif wrong2 or out2 != out and (source != 'for' or compare_parts(lambda: build_and_run(K, g)[0], out, out2)[0]):
            a, b = out.split('\n'), out2.split('\n'); k = next((k for k, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b))); at = [l for l in a[:k + 1] if l.startswith('@')][-1:]
            bad.append(f'{seed} ANOTHER OUTPUT of {h} in {"".join(at)}: {wrong2 or repr(b[k:k + 2])}, but {g} prints {a[k:k + 2]!r} in line {k + 1}')
        else: n['ran'] += len(good); os.remove(g); os.remove(h)
    if not bad: os.remove(f + '.kr')
    return n, bad, seen


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda x: one(K, D, *x), [(s, k) for s in range(SEED, SEED + COUNT) for k in SOURCES if k != 'closing']))
    n = sum((x for x, _, _ in results), collections.Counter()); bad = [b for _, bs, _ in results for b in bs]
    for b in bad: print(b)
    if '-v' in sys.argv:
        for w, k in collections.Counter(w for _, _, ws in results for w in ws).most_common(): print(k, *w)
        for k, c in sorted(n.items()): print(f'{c:6} {k}')
    print(f'{n["ran"]} of {n["functions"]} programs run the same with arms that never run, {n["refused"]} have the same errors; {n["arms"]} such arms, {n["arm variants that take"]} times they take something out; {len(bad)} problems')
