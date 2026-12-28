"""A method counts the same if it stands in an `impl` of a trait.

    fn put(h: &mut H, s: &str) { h.a.push(s) }        trait Zt0 { fn put(&mut self from s, s: &str) }
    put(&mut h, s)                                    impl Zt0 for H { fn put(&mut self from s, s: &str) { self.a.push(s) } }
                                                      Zt0.put(&mut h, s)   or   h.put(s)

This takes the programs of other tests, right and wrong ones: storefuzz, deepfuzz, forfuzz, newfuzz, libfuzz, jumpfuzz and letfuzz. Then it
writes them again. Functions whose first parameter is a struct, an enum, a text or a number go into traits, and so do methods. One trait can
have several functions, or several types. The traits and the `impl`s stand before or after the code that uses them.
Some calls go through a generic function that takes every type with the trait. It has the same signature:

    fn zl_put[Zz: Zt0](zme: &mut Zz from s, s: &str) { zme.put(s) }        zl_put(&mut h, s)

- All versions of a program need the same errors in the same lines.
- What is right prints the same, closes the same values, and frees everything.
- In some versions the type has another function with the same name, which must never be called where the trait is meant. The generic function
  calls the trait's function directly, as `Zt0.put(..)`, or as a value, `Zz.put` or `Zt0.put`. And a value that is given away goes in a
  `struct Zw0[Zz: Zt0] { z: Zz }` first, which has the trait only for such types: `impl Zt0 for Zw0[Zz: Zt0] { .. }`.
- In some versions, the trait has the function with a body: `fn put(..) { self.zi_put(..) }`, and the types only have `zi_put`. Or the type has
  a function of its own instead, and the one in the trait would never end.
- Where a signature has the type itself, the trait can say `Self`: `fn less(&self, x: &Self) -> bool`. Then types with other types there can
  have the same trait. And a function that makes a `P` can become one without `self`: `fn made(k: int) -> Self`, called `P.made(1)`.
- With one mistake in each generic function, each needs an error of its own, although nobody calls it: something that the limit doesn't give, or
  a trait that doesn't exist. So does each call with a type that doesn't have the trait, or only one of two, or a struct with such a type in it.
  And so does the function without its `from`, or with a `&` for a `&mut`.
- Between the function with a limit and the trait's function, there can be one to four functions without a limit, also in a circle. A mistake
  in one of them is an error in the function with the limit. limitfuzz.py has more such programs.
- With one mistake in the signature of the trait, each `impl` needs an error of its own: another number of parameters, another type, another
  kind of `self`, another error, other names or swapped names of parameters, a function too many or too few, or a second `impl` for the same type.

Usage: traitfuzz.py <kraken> <out> <seed> <count> [-v] [-m]. With `-v`, it says which versions had another answer. With `-m`, the functions
become methods of their type instead, without a trait."""
import bisect, collections, concurrent.futures as cf, functools, os, random, re, sys

import jumpfuzz, letfuzz, shiftfuzz
from ask import ask
from jobs import JOBS
from storefuzz import build_and_run

VERSIONS = 3
SOURCES = {**shiftfuzz.SOURCES, 'jump': None, 'let': None}
WORD = re.compile(r'f"(?:\\.|[^"\\])*"|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'|//.*|[A-Za-z_]\w*')
# The language itself calls these, or decides something by them.
SPECIAL = {'main', 'equals', 'next', 'less', 'key', 'string', 'close'}
PLAIN = {'int', 'float', 'bool', 'str', 'char', 'byte'}


NEXT = re.compile(r'\'(?:\\.|[^\'\\])\'|["()\[\]{}]')


def close_of(t, i):
    """The place of the bracket that closes the one at `i`."""
    depth = 0
    while m := NEXT.search(t, i):
        i = m.end()
        if m[0] == '"': i = after_text(t, m.start())[0]; continue
        depth += (m[0] in '([{') - (m[0] in ')]}')
        if depth == 0: return m.start()
    raise ValueError('a bracket without an end')


def after_text(t, i):
    """The place after the text that starts with the quote at `i`, and the places of the code in it: `f"{one} {f(two)}"`."""
    codes = []; has_code = re.search(r'\bf$', t[max(0, i - 2):i]); i += 1
    while t[i] != '"':
        if has_code and t[i] == '{' and t[i + 1] != '{': b = close_of(t, i); codes.append((i + 1, b)); i = b + 1
        else: i += 2 if t[i] == '\\' or has_code and t[i] == '{' else 1
    return i + 1, codes


def split(t, a, b):
    """The places of the parts between the commas of t[a:b], without spaces around them."""
    out = []; i = start = a
    while i < b:
        if t[i] in '([{': i = close_of(t, i)
        elif t[i] == '"': i = after_text(t, i)[0] - 1
        elif t[i] == "'": i = re.compile(r"'(?:\\.|[^'\\])'|.").match(t, i).end() - 1
        elif t[i] == ',': out.append((start, i)); start = i + 1
        i += 1
    out.append((start, b)); return [(x + len(t[x:y]) - len(t[x:y].lstrip()), y - len(t[x:y]) + len(t[x:y].rstrip())) for x, y in out if t[x:y].strip()]


class Fn:
    """A function that can go into a trait: its place in the text, and its signature with `self`. `holds` says if its type has a pointer in it."""
    holds = True

    def __init__(self, t, m, owner=None, owner_params=()):
        self.start, self.name = m.start(), m['name']; own = [x.strip() for x in (m['tps'] or '')[1:-1].split(',') if x.strip()]; a = m.end() - 1; b = close_of(t, a)
        self.open = t.index('{', b) if '{' in t[b:t.index('\n', b)] else None; self.ok = False
        if self.open is None: return
        self.end = close_of(t, self.open) + 1; self.params = split(t, a + 1, b); self.after = t[b + 1:self.open].strip(); self.owner = owner; self.me = None
        if not self.params: return
        first = t[slice(*self.params[0])]; rest = [t[slice(*p)] for p in self.params[1:]]
        if owner:
            if not re.match(r'(?:&mut |&)?self\b', first) or own: return
            self.self_, self.type, args, params = first, owner, [], owner_params
        else:
            p = re.fullmatch(r'(\w+): (&mut |&)?\s*(\()?(\w+)(\[[\w, ]+\])?(?(3)\))((?: from .*)?)', first)
            if not p or not p[4][0].isupper() and p[4] not in PLAIN: return
            args = [x.strip() for x in (p[5] or '')[1:-1].split(',') if x.strip()]; self.me = p[1]; params = own
            if sorted(args) != sorted(own) or len(set(args)) < len(args): return
            self.self_, self.type = (p[2] or '') + 'self' + p[6], p[4]
            body = t[self.open:self.end]
            if re.search(rf'\b(?:let|for)(?: mut)? (?:\w+, )?{self.me}\b|\b{self.me}: |\w\((?:[\w, ]*, )?{self.me}\b[\w, ]*\) \{{', body): return
            as_self = lambda s: re.sub(rf'( from .*)', lambda m: re.sub(rf'\b{self.me}\b', 'self', m[1]), s)
            self.self_ = as_self(self.self_); rest = [as_self(x) for x in rest]; self.after = as_self(self.after)
        self.of_field = re.search(r' from [^{]*\bself\.', ' '.join([self.self_, *rest, self.after]))   # a trait knows no fields
        self.target = self.type + (f'[{", ".join(args or params)}]' if args or params else ''); self.rest = rest
        self.ok = not any(re.search(rf'\b{x}\b', ' '.join([*rest, self.after])) for x in params)

    def signature(self, name, change=lambda x: x):
        return f'fn {name}({", ".join([x for x in (self.self_, *map(change, self.rest)) if x])})' + (f' {change(self.after)}' if self.after else '')

    def with_self(self, s, share=1, r=random):
        """`Self` where this has the type itself, everywhere or in some places. For `str`, a `&Self` would be no `&str`. And Kraken refuses
        `-> Self from h.b` if `h.b` holds no pointer, as it does for `-> T from h.b`. Rust accepts that. For a type with pointers, `-> Self`
        needs a `from`, and `-> Part` doesn't."""
        return s if '[' in self.target or self.type == 'str' or s.startswith('->') and ' from ' not in s and self.holds or re.search(r' from .*\w\.\w', s) else re.sub(rf'\b{self.type}\b(?![\[:])', lambda m: 'Self' if share == 1 or r.random() < share else m[0], s)

    def names(self): return [x.split(':')[0].removeprefix('mut ') for x in self.rest]


class Made(Fn):
    """A function without `self`, for the type that it makes."""
    def __init__(self, t, m, simple):
        self.start, self.name = m.start(), m['name']; a = m.end() - 1; b = close_of(t, a); self.ok = False; self.open = t.index('{', b) if '{' in t[b:t.index('\n', b)] else None
        if self.open is None or m['tps']: return
        self.end = close_of(t, self.open) + 1; self.params = split(t, a + 1, b); self.after = t[b + 1:self.open].strip(); self.owner = self.me = self.of_field = None; self.self_ = ''
        ret = re.match(r'-> \[?(\w+)\]?\??(?= from | fails |$)', self.after); self.rest = [t[slice(*p)] for p in self.params]
        if ret and ret[1] in simple: self.type = self.target = ret[1]; self.ok = True


def functions(t, made=False):
    """All functions that can move, and the types with the names of what is in them. With `made`, also those that need no `self`."""
    out = []; types = collections.defaultdict(set); ends = {}
    for m in re.finditer(r'^(?:struct|enum) (\w+)(\[[^\]]*\])? \{', t, re.M):
        a = m.end() - 1; b = close_of(t, a); ends[m[1]] = b + 1; types[m[1]] |= set(re.findall(r'\bfn (\w+)|^ +(\w+):', t[a:b], re.M) and [x or y for x, y in re.findall(r'\bfn (\w+)|(\w+):', t[a:b])])
        params = [x.strip() for x in (m[2] or '')[1:-1].split(',') if x.strip()]
        out += [Fn(t, x, m[1], params) for x in re.compile(r'^    fn (?P<name>\w+)(?P<tps>\[[^\]]*\])?\(', re.M).finditer(t, a, b)]
    for x in re.finditer(r'^fn (?P<name>\w+)(?P<tps>\[[^\]]*\])?\(', t, re.M):
        f = Fn(t, x)
        if made and (not f.ok or made.random() < .3) and (g := Made(t, x, {k for k, e in ends.items() if re.search(rf'^(?:struct|enum) {k} \{{', t, re.M)})).ok: f = g
        out.append(f)
    # The types without a pointer in them, also not in another type there.
    inside = {}
    for k, e in ends.items():
        a = re.search(rf'^(?:struct|enum) {k}\b', t, re.M).start(); text = t[a:e]
        while m := re.search(r'\b(?:auto )?fn \w+(?:\[[^\]]*\])?\(', text): text = text[:m.start()] + text[close_of(text, text.index('{', close_of(text, m.end() - 1))) + 1:]
        inside[k] = text
    holds = {k for k, x in inside.items() if '&' in x}
    while more := {k for k, x in inside.items() if k not in holds and holds & set(re.findall(r'\w+', x))}: holds |= more
    out = [f for f in out if f.ok]
    for f in out: f.holds = f.type in holds
    names = collections.Counter(re.findall(r'\bfn (\w+)', t)); code = re.sub(r'"(?:\\.|[^"\\])*"', '""', t); callable_ = set(shiftfuzz.can_shift(code))
    free = lambda f: f.name in callable_ and f.name not in types[f.type] and (f.type in PLAIN or f.type in ends)
    return [f for f in out if f.name not in SPECIAL and names[f.name] == 1 and (f.owner or free(f))], ends


class Version:
    """The text with some functions in traits. `at` finds the place in the first text for a place in this one. With `shared`, each trait and
    `impl` stands next to its function or type, and only functions before that place come together in a trait. splitfuzz.py uses that.
    `limits` is the share of functions that are also called through a generic function. Those in `bad` have a `from` that can't be true. They
    get no body in the trait, because a call of such a function has errors of its own."""
    def __init__(self, t, r, methods=False, share=1.0, wrong=False, shared=None, limits=0, lost=False, bad=()):
        self.t, self.r, self.methods, self.out, self.src, self.exact, self.size = t, r, methods, [], [], [], 0; self.starts = []
        self.new = not methods and not wrong and not lost and shared is None   # these versions also have what came with step 2b of the traits
        fs, self.ends = functions(t, r if self.new else None); fs = [f for f in fs if r.random() < share and not (methods and (f.owner or f.type in PLAIN)) and (methods or not f.of_field)]
        self.moved = {f.name: (f, f'Zt{i}', f.name) for i, f in enumerate(fs)}; self.groups = {f'Zt{i}': [f] for i, f in enumerate(fs)}; self.wrong = []; self.many = 0
        if not methods and not wrong: self.group([f for f in fs if shared is None or f.end <= shared])
        # Most functions have only one parameter after `self`. So in half of the wrong versions there are more of them, in the trait and in the `impl`.
        for f in fs if wrong else []:
            for k in range(r.choice([0, 0, 1, 2])): f.rest.insert(r.randint(0, len(f.rest)), f'zp{k}: ' + r.choice(['int', '&[int]', '&mut [int]', '&str', '&mut str', '[char]', '&mut int']))
        # The signatures for the traits. One function for several types needs `Self` in all places.
        self.signs = {}; self.given = {}
        for zt, group in self.groups.items() if self.new else []:
            for f in group:
                k = self.moved[f.name][1:]
                if k in self.signs: continue
                share = 1 if sum(self.moved[g.name][2] == k[1] for g in group) > 1 else .6; self.signs[k] = [f.with_self(x, share, r) for x in f.rest], f.with_self(f.after, share, r)
                if r.random() < .3 and not any(g.name in bad for g in group if self.moved[g.name][2] == k[1]): self.given[k] = r.choice(['given', 'given', 'own'])
        # A `&str` is a type of its own and not a pointer to a `str`, so it doesn't fit in a `&T`.
        self.limited = {self.moved[f.name][1:]: f for f in fs if r.random() < limits and f.type != 'str'} if limits and not methods else {}
        self.lost = [] if lost else None; self.never = False; self.extra = []; types = {}; self.own = set(); self.wrapped = set(); more = limits and not methods and not wrong and not lost and shared is None
        for f in fs: types.setdefault(self.moved[f.name][1], set()).add(f.type)
        for f in fs if more else []:
            zt, name = self.moved[f.name][1:]
            # The type gets a function with this name too, which must not be called.
            if not f.owner and f.self_ and f.type in self.ends and r.random() < .4: self.own.add(f.name)
            # A value that is given away goes in a struct with a limit first.
            if (zt, name) in self.limited and re.match(r'self\b', f.self_) and r.random() < .6 and all(g.self_ and 'Self' not in str(self.signs[self.moved[g.name][1:]]) for g in self.groups[zt]): self.wrapped.add((zt, name))
        # Two limits, if the type has two traits.
        self.both = {k: r.choice(two) for k, f in self.limited.items() if k not in self.wrapped and types[k[0]] == {f.type} and r.random() < .4 and (two := sorted(z for z, x in types.items() if z != k[0] and f.type in x))}
        cut = sorted((f.start, f.end, f) for f in fs); blocks = collections.defaultdict(list); self.names = {f.name for f in fs} | {n for _, _, n in self.moved.values()} | {f'zl_{n}' for _, n in self.limited} | {f'zi_{n}' for _, n in self.given}
        first = max([m.end() + 1 for m in re.finditer(r'^import .*$', t, re.M)], default=0)
        for zt, group in self.groups.items():
            here = [f.start if f.owner is None else self.ends[f.type] for f in group]; places = [first, len(t), min(here), max(here)]
            if shared is not None: places = [t.index('\n', p) + 1 if p in self.ends.values() else p for p in places[2:]]
            if methods: blocks[self.ends[group[0].type] - 1].append(('method', zt, group)); continue
            for f in group:
                if f.name in self.own: blocks[self.ends[f.type] - 1].append(('decoy', zt, [f]))
            blocks[r.choice(places)].append(('trait', zt, group)); by_type = collections.defaultdict(list)
            for f in group: by_type[f.type].append(f)
            for x in by_type.values(): blocks[r.choice(places)].append(('impl', zt, x))
            if any(z == zt for z, _ in self.limited): blocks[r.choice(places)].append(('limit', zt, group))
            if any(z == zt for z, _ in self.wrapped) or lost and not methods and r.random() < .5: blocks[r.choice(places)].append(('wrap', zt, group))
        i = 0
        for p in sorted({*blocks, *(a for a, *_ in cut), len(t)}):
            if p < i: raise ValueError('a block inside of a function')
            self.code(i, p, None); i = p
            for kind, zt, group in blocks.get(p, []): getattr(self, kind)(zt, group, wrong)
            for a, b, f in cut:
                if a == p: i = b
        if self.never: self.new_line(len(t)); self.put('fn zo_never() -> bool { return false }\n', len(t))
        self.text = ''.join(self.out); line = lambda p: t.count('\n', 0, p) + 1; self.me = {l: f.me for f in fs if f.me for l in range(line(f.start), line(f.end) + 1)}

    def group(self, fs):
        """Several functions of one type in one trait, or one function for several types."""
        r = self.r; same = collections.defaultdict(list)
        for f in fs: same[f.type, f.target].append(f)
        for x in same.values():
            while len(x) > 1 and r.random() < .5: a, b = x.pop(), x.pop(); self.join(a, b); self.many += 1
        alike = collections.defaultdict(list)
        for f in fs:
            if len(self.groups.get(self.moved[f.name][1], ())) == 1: alike[f.signature('f', f.with_self) if self.new else f.signature('f')].append(f)
        for k, x in enumerate(alike.values()):
            seen = {}; x = [seen.setdefault(f.type, f) for f in x if f.type not in seen]
            if len(x) > 1 and r.random() < .8:
                self.many += 1
                for f in x[1:]: self.join(x[0], f)
                for f in x: self.moved[f.name] = (f, self.moved[f.name][1], f'zm_{k}')

    def join(self, a, b):
        zt = self.moved[a.name][1]; self.groups[zt].append(b); del self.groups[self.moved[b.name][1]]; self.moved[b.name] = (b, zt, b.name)

    def put(self, text, src, exact=False):
        if text: self.starts.append(self.size); self.out.append(text); self.src.append(src); self.exact.append(exact); self.size += len(text)

    def at(self, line, column):
        """The line in the first text for an error in this one."""
        p = [0, *(m.end() for m in re.finditer('\n', self.text))][line - 1] + column - 1; k = bisect.bisect_right(self.starts, p) - 1; src = self.src[k] + (p - self.starts[k] if self.exact[k] else 0)
        return self.t.count('\n', 0, src) + 1

    def code(self, a, b, me):
        """Copies this part of the text. The parameter `me` is `self` now, and calls go to the trait."""
        t = self.t; i = a
        for m in WORD.finditer(t, a, b):
            if m.start() < i: continue
            w = m[0]; before = t[max(a, m.start() - 1):m.start()]
            if w[0] == 'f' and w[1:2] == '"' and (me or self.moved):
                end, codes = after_text(t, m.start() + 1)
                for x, y in codes: self.put(t[i:x], i, True); self.code(x, y, me); i = y
                self.put(t[i:end], i, True); i = end; continue
            if before == '.' and w in self.moved and self.moved[w][0].owner and t[m.end():m.end() + 1] == '(': self.put(t[i:m.start()], i, True); self.put(self.moved[w][2], m.start()); i = m.end(); continue
            if not re.match(r'\w', w) or before == '.' and not t[max(a, m.start() - 2):m.start()] == '..': continue
            if w == me and not re.match(r': |:$', t[m.end():m.end() + 2]): self.put(t[i:m.start()], i, True); self.put('self', m.start()); i = m.end(); continue
            called = re.compile(r'(?:\[[^\]()]*\])?\(').match(t, m.end(), b)
            if w not in self.moved or self.moved[w][0].owner or not called: continue
            self.put(t[i:m.start()], i, True); end = close_of(t, called.end() - 1); args = split(t, called.end(), end); f, zt, name = self.moved[w]; i = end + 1
            if not f.self_:
                self.put(f'zl_{name}[{f.type}](' if (zt, name) in self.limited else f'{f.type}.{name}(', m.start())
                for k, x in enumerate(args): self.put(', ' if k else '', x[0]); self.code(*x, me)
                self.put(')', end); continue
            first = args[0]
            value = re.fullmatch(r'(?:&mut |&)?(.*)', t[slice(*first)], re.S)[1]; path = re.fullmatch(r'[a-z_][\w.]*|\(\*\w+\)', value)
            # Kraken refuses `x.a.f(x.b)` if both fields are a `&mut` into the same variable, and accepts `f(x.a, x.b)`. Rust accepts both.
            two = path and '.' in value and any(re.search(rf'\b{value.split(".")[0]}\.', t[slice(*x)]) for x in args[1:])
            if self.methods or path and not two and w not in self.own and self.r.random() < .5:
                # `(&mut x).f()` would lock all of `x`, and nobody writes that.
                if path: self.code(first[1] - len(value), first[1], me)
                else: self.put('(', first[0]); self.code(first[1] - len(value), first[1], me); self.put(')', first[1] - 1)
                self.put(f'.{name}(', m.start()); args = args[1:]
            else: self.put(f'zl_{name}(' if (zt, name) in self.limited else f'{zt}.{name}(', m.start())
            first_ = 0
            if (zt, name) in self.wrapped and args and args[0] is first: self.put(f'Zw{zt[2:]}(z: ', first[0]); self.code(*first, me); self.put(')', first[1] - 1); args = args[1:]; first_ = 1
            for k, x in enumerate(args, first_): self.put(', ' if k else '', x[0]); self.code(*x, me)
            self.put(')', end)
        self.put(t[i:b], i, True)

    def body(self, f, indent='    '):
        k = self.moved[f.name][1:]; name = f'zi_{k[1]}' if self.given.get(k) == 'given' else k[1]
        self.put(f'{indent}{f.signature(name, (lambda x: f.with_self(x, .5, self.r)) if self.new else lambda x: x)} ', f.start + (4 if f.owner else 0)); self.code(f.open, f.end, f.me); self.put('\n', f.end - 1)

    def method(self, zt, group, wrong):
        for f in group: self.put('\n', f.start); self.body(f)

    def trait(self, zt, group, wrong):
        f = group[0]; self.new_line(f.start); start = self.size; self.put(f'trait {zt} {{ ', f.start); names = []
        for g in group:
            name = self.moved[g.name][2]
            if name in names: continue
            names.append(name); k = zt, name
            if self.new:
                rest, after = self.signs[k]; s = lambda n: f'fn {n}({", ".join([x for x in (g.self_, *rest) if x])})' + (f' {after}' if after else '')
                if k in self.given:
                    # With a body. If the type has a function of its own instead, this one would never end.
                    inner = f'zi_{name}' if self.given[k] == 'given' else name; ret = 'return ' if after.startswith('->') else ''; fails = 'try ' if re.search(r'(?:^| )fails ', after) else ''
                    s = (f'{s(inner)}; ' if inner != name else '') + f'{s(name)} {{ {ret}{fails}{"self" if g.self_ else "Self"}.{inner}({", ".join(g.names())}) }}'
                else: s = s(name)
            else: s = self.mistake(g, name) if wrong else g.signature(name)
            self.put(s + ('' if g is group[-1] else '; '), g.start)
        self.put(' }\n', f.start)
        if any(z == zt for z, _ in self.given): self.extra.append((start, self.size))   # a trait is one line

    def new_line(self, src):
        if self.out and not self.out[-1].endswith('\n'): self.put('\n', src)

    def limit(self, zt, group, wrong):
        self.new_line(group[0].start)
        for (z, name), f in self.limited.items():
            if z != zt: continue
            rest, after = self.signs.get((z, name), (f.rest, f.after)); fails = 'try ' if re.search(r'(?:^| )fails ', f.after) else ''; names = f.names(); limit = zt + (f' + {self.both[z, name]}' if (z, name) in self.both else '')
            if not f.self_:
                zz = lambda s: re.sub(r'\bSelf\b', 'Zz', s); sig = ', '.join(map(zz, rest)); body = f'return {fails}Zz.{name}({", ".join(names)})' if self.r.random() < .7 else f'let zf = Zz.{name}; return {fails}zf({", ".join(names)})'
                a = self.size; self.put(f'fn zl_{name}[Zz: {limit}]({sig}) {zz(after)} {{ {body} }}\n', f.start); self.extra.append((a, self.size)); continue
            kind, _, more = f.self_.partition(' from '); me = lambda s: re.sub(r'\bself\b', 'zme', re.sub(r'\bSelf\b', 'Zz', s)); sig = ', '.join([f'zme: {kind.replace("self", "Zz")}' + (f' from {me(more)}' if more else ''), *(me(re.sub(r'( from .*)?$', lambda m: me(m[0]), x, count=1)) for x in rest)])
            way = self.r.random(); ret = 'return ' if f.after.startswith('->') else ''
            if way < .5: body = f'{ret}{fails}zme.{name}({", ".join(names)})'
            elif way < .7: body = f'{ret}{fails}{zt}.{name}({", ".join(["zme", *names])})'
            else:
                # As a value: the one of the type, or the one of the trait where the type of the function is known.
                known = f'Zz.{name}' if way < .85 else f'{zt}.{name}'; typed = '' if way < .85 else f': fn({sig})' + (f' {me(after)}' if after else '')
                body = f'let zf{typed} = {known}; {ret}{fails}zf({", ".join(["zme", *names])})'
            if self.lost is not None and ' from ' in ' '.join([f.self_, *f.rest]):
                # Without the `from` at a parameter, nobody can store there what the trait's function stores.
                bare = ', '.join(x.split(' from ')[0] for x in [f'zme: {kind.replace("self", "Zz")}', *f.rest]); self.put(f'fn zn_{name}[Zz: {limit}]({bare}){f" {me(after)}" if after else ""} {{ {body} }}\n', f.start); self.lost.append((f'fn zn_{name}[', 'no `from`'))
            if self.lost is not None and kind == '&mut self':
                self.put(f'fn zm_{name}[Zz: {limit}]({sig.replace("zme: &mut Zz", "zme: &Zz", 1)}){f" {me(after)}" if after else ""} {{ {body} }}\n', f.start); self.lost.append((f'fn zm_{name}[', 'a `&` for a `&mut`'))
            a = self.size; how = ''; end = f' {me(after)}' if f.after else ''
            if self.lost is not None:
                if self.r.random() < .4 and limit == zt:
                    how = self.gap(zt); self.lost.append((f'fn zl_{name}[', 'in a function without a limit'))
                else: limit, body = self.lose(zt, name, limit, body)
            if how or self.lost is None and self.r.random() < .3:
                # Without a limit, `zme.f()` means the type's own function, if it has one.
                if any(g.name in self.own and self.moved[g.name][2] == name for g in group): body = f'{ret}{fails}{zt}.{name}({", ".join(["zme", *names])})'
                body = self.chain(name, f'[Zz]({sig}){end}', ret, fails, names, body, how, f.start)
            self.put(f'fn zl_{name}[Zz: {limit}]({sig}){f" {me(after)}" if after else ""} {{ {body} }}\n', f.start); self.extra.append((a, self.size))
        if self.lost is not None:
            # A call with a type that doesn't have the trait.
            f = group[0]; have = {g.type for g in group}; v = self.r.choice([v for v, ty in (('[1]', '[int]'), ('true', 'bool'), ("'c'", 'char'), ('"text"', '&str'), ('&5', '&int'), ('Zn(n: 1)', 'Zn'), ('2.5', 'float')) if ty not in have])
            self.put(f'fn zb_{zt[2:]}[Zz: {zt}](zx: &Zz) {{ }}\nfn zc_{zt[2:]}() {{ let zy = {v}; zb_{zt[2:]}(&zy) }}\n', f.start); self.lost.append((f'fn zc_{zt[2:]}(', f'a call with {v}'))
            # A type that has only one of two traits.
            one = [(g, z) for g in group if '[' not in g.target and g.target != 'str' for z, gs in self.groups.items() if all(g.type != h.type for h in gs)]
            if one:
                g, z = self.r.choice(one); k = zt[2:]; two = ' + '.join(self.r.sample([zt, z], 2)); struct = self.r.random() < .4
                self.put((f'struct Zs{k}[Zz: {two}] {{ z: [Zz] }}\nfn ze_{k}(zy: Zs{k}[{g.target}]) {{ }}\n' if struct else f'fn zd_{k}[Zz: {two}](zx: &Zz) {{ }}\nfn ze_{k}(zy: &{g.target}) {{ zd_{k}(zy) }}\n'), f.start)
                self.lost.append((f'fn ze_{k}(', 'one of two traits' + ', in a struct' * struct))

    def chain(self, name, head, ret, fails, names, body, how, src):
        """One to four functions without a limit that call each other. The last one does the work, and `how` stands in one of them. In a circle,
        the last one can also call the first one again, but never does."""
        r = self.r; depth = r.choice([1, 2, 2, 3, 4]); at = r.randrange(depth); circle = r.random() < .4; self.never |= circle; call = lambda k: f'{ret}{fails}zu{k}_{name}({", ".join(["zme", *names])})'; texts = []
        for k in range(depth):
            text = call(k - 1) if k else (f'if zo_never() {{ {call(depth - 1)}{"" if ret else "; return"} }} ' if circle else '') + body
            texts.append(f'fn zu{k}_{name}{head} {{ {how + "; " if how and k == at else ""}{text} }}\n')
        r.shuffle(texts); self.put(''.join(texts), src); return call(depth - 1)

    def gap(self, zt):
        mine = {self.moved[g.name][2] for g in self.groups[zt]}; others = sorted({n for _, z, n in self.moved.values() if z != zt} - mine)
        return self.r.choice(['zme.zq_none()', 'let zx = zme.zq', 'let zx = zme + zme', 'let zx = zme < zme', 'let zx: int = zme', 'let zx = zme[0]', 'for zx in zme { }', 'zme()', 'let zx = Zz.zq_none', 'let zx = -zme'] + [f'zme.{x}()' for x in others[:1]] * 3)

    def lose(self, zt, name, limit, body):
        """Something that the limit doesn't give, in front of the rest."""
        how = 'no trait' if self.r.random() < .08 else self.gap(zt)
        self.lost.append((f'fn zl_{name}[', 'another trait' if re.fullmatch(r'zme\.(?!zq_)\w+\(\)', how) else how))
        return ('Zt9999', body) if how == 'no trait' else (limit, f'{how}; {body}')

    def decoy(self, zt, group, wrong):
        f = group[0]; self.put(f'\n    fn {self.moved[f.name][2]}(&self) -> [bool] {{ return [] }}\n', f.start)

    def wrap(self, zt, group, wrong):
        """A struct with a limit, and the trait for it."""
        f = group[0]; k = zt[2:]; self.new_line(f.start); a = self.size; free = self.lost is not None or self.r.random() < .5; self.put(f'struct Zw{k}[Zz{"" if free else f": {zt}"}] {{ z: Zz }}\nimpl {zt} for Zw{k}[Zz: {zt}] {{\n', f.start); done = set()
        for g in group:
            name = self.moved[g.name][2]
            if name in done: continue
            done.add(name); name = f'zi_{name}' if self.given.get((zt, name)) == 'given' else name; fails = 'try ' if re.search(r'(?:^| )fails ', g.after) else ''; ret = 'return ' if g.after.startswith('->') else ''
            self.put(f'    {g.signature(name)} {{ {ret}{fails}self.z.{name}({", ".join(x.split(":")[0].removeprefix("mut ") for x in g.rest)}) }}\n', g.start)
        self.put('}\n', f.start); self.extra.append((a, self.size))
        if self.lost is not None:   # the struct can have anything in it, but then it doesn't have the trait
            self.put(f'fn zg_{k}[Zz: {zt}](zx: &Zz) {{ }}\nfn zh_{k}() {{ let zy = Zw{k}(z: Zn(n: 1)); zg_{k}(&zy) }}\n', f.start); self.lost.append((f'fn zh_{k}(', 'a struct with a value that lacks the trait'))

    def impl(self, zt, group, wrong):
        f = group[0]; twice = wrong and self.r.random() < .1
        for _ in range(2 if twice else 1):
            self.put(f'impl {zt} for {f.target} {{\n', f.start)
            for g in group: self.body(g)
            self.put('}\n', f.start)

    def mistake(self, f, name):
        """The signature for the trait, with something that doesn't fit the `impl`."""
        r = self.r; kind = f.self_.split(' from ')[0]; kinds = ['self', '&self', '&mut self']; self.wrong.append(f); ret = re.match(r'-> (.*?)(?= from | fails |$)', f.after); s = f.signature(name); w = r.randrange(13)
        end = f' {f.after}' if f.after else ''; ps = ', '.join([f.self_, *f.rest])
        if w == 0: how, s = 'self', f'fn {name}({", ".join([r.choice([k for k in kinds if k != kind]), *(re.sub(" from .*", "", x) for x in f.rest)])})' + re.sub(r' from (?:(?! fails ).)*', '', end)
        elif w == 1: how, s = 'one more', f'fn {name}({ps}, zq: int){end}'
        elif w == 2 and f.rest: how, s = 'one less', f'fn {name}({", ".join(re.sub(" from .*", "", x) for x in [f.self_, *f.rest[:-1]])})' + re.sub(r' from (?:(?! fails ).)*', '', end)
        elif w == 3: how, s = 'other result', f'fn {name}({ps}) -> [char]' if not ret or ret[1] != '[char]' else f'fn {name}({ps})'
        elif w == 4: how, s = 'other error', f'fn {name}({ps})' + (re.sub(r' fails .*', '', end) if ' fails ' in end else f'{end} fails [char]')
        elif w == 5: how, s = 'too many', f'{s}; fn zq_{name}(&self)'
        elif w == 6: how, s = 'too few', f'fn zq_{name}(&self)'
        elif w > 10 and f.rest:
            # An `impl` has to use the names of the trait, in their order.
            names = [x.split(':')[0].removeprefix('mut ') for x in f.rest]; a = r.choice(names); b = r.choice([x for x in names if x != a] or [f'zq_{a}']) if r.random() < .5 else f'zq_{a}'
            how, s = 'swapped names' if b in names else 'other name', re.sub(rf'\b({a}|{b})\b', lambda m: b if m[0] == a else a, s)
        else:
            # Another type for any parameter or for the result. Mostly only `&` for `&mut`, or the other way round.
            k = r.randrange(-1 if ret else 0, len(f.rest)) if f.rest or ret else None; types = [x.split(': ', 1) for x in f.rest]; pure = lambda x: re.sub(r' from (?:(?! fails ).)*', '', x)
            if k is None: how, s = 'one more', f'fn {name}({ps}, zq: int){end}'
            else:
                old = ret[1] if k == -1 else types[k][1].split(' from ')[0]; m = re.match(r'&(mut )?(.*)$', old)
                if m and r.random() < .8: new = f'&{"" if m[1] else "mut "}{m[2]}'; keep = lambda x: x
                else: new = r.choice([x for x in ('[char]', 'bool', '&[char]', 'char') if x != old]); keep = pure
                how = f'`{new}` for `{old}` in {"the result" if k == -1 else f"parameter {k + 1}"}'
                rest = [keep(x if j != k else f'{types[k][0]}: {new}{types[k][1][len(old):]}') for j, x in enumerate(f.rest)]
                s = f'fn {name}({", ".join([keep(f.self_), *rest])})' + keep(end if k != -1 else f' -> {new}{f.after[3 + len(old):]}')
        f.how = how; return s


def answer(K, f, text, names):
    """The errors with their places, and what is wrong with the answer. Names of functions and traits count as the same one."""
    open(f, 'w').write(text); q, wrong = ask(K, 'check', f)
    if wrong: return None, wrong
    out = []
    for e in re.split(r'^(?=error: )', q.stderr, flags=re.M)[1:]:
        m = re.search(rf'^ *(?:-->|:::) (?:.*/)?{re.escape(os.path.basename(f))}:(\d+):(\d+)', e, re.M)
        if not m: return None, f'CAN NOT PLACE an error of {f}: {e[:200]}'
        out.append((int(m[1]), int(m[2]), e.split('\n')[0][7:]))
    return (out, '') if bool(out) == bool(q.returncode) else (None, f'NO ERROR to read for {f}: {q.stderr[:200]}')


def plain(message, names):
    """Without the names of functions, traits and `self`, which are others in each version, and without the kind of use: a `&mut` in front of
    the point isn't written. A second borrow in the same call has a text of its own."""
    message = re.sub(r'^cannot borrow (`.*?`) more than once in the same call when one borrow is `&mut`$', r'cannot use \1 while it is borrowed', message)
    message = re.sub(r'^cannot (?:use|move|mutate|reassign|borrow|mutably borrow) (`.*?`) while it is (?:mutably )?borrowed$', r'cannot use \1 while it is borrowed', message)
    message = re.sub(r'\ba returned `\w+`', 'a returned `_`', message)   # `Self`, or the name of the type
    return re.sub(r'`(?:Zt\d+\.)?(\w+)(\(\))?`', lambda m: '`_`' if m[1] in names else m[0], re.sub(r'\b(?:self|zme)\b', '_', message))


def without_gap(v, got):
    """`fn f(x: S) { g(x) }` is refused for some structs with pointers in several levels, although it is safe. Rust accepts it. The functions
    with a limit do just that, so this error in one of them doesn't count."""
    at = [0, *(m.end() for m in re.finditer('\n', v.text))]; inside = lambda l: any(a <= at[l - 1] < b for a, b in v.extra)
    return [(l, c, m) for l, c, m in got if not (re.fullmatch(r'cannot store a borrow of `(zme|self)` into `\1` itself', m) and inside(l))]


def base(source, r, ids=None, programs=None):
    """The first text of all versions, and its programs."""
    if programs is None:
        if source in ('jump', 'let'): make = jumpfuzz.Program if source == 'jump' else letfuzz.Program; programs = {i: make(r).write(i)[0] for i in range(40)}
        else: programs = {}; [programs.update({i: a, i + 1: b}) for i in range(0, 60, 2) for a, b in [SOURCES[source][1](r, i)]]
    shared = jumpfuzz.KRAKEN if source == 'jump' else letfuzz.KRAKEN if source == 'let' else SOURCES[source][0]; ids = [i for i in programs if ids is None or i in ids]
    call = (lambda i: jumpfuzz.call(i)) if source in ('jump', 'let') and hasattr(jumpfuzz, 'call') else lambda i: f'go_{i}()'
    return shared + ''.join(programs[i] if programs[i].endswith('\n') else programs[i] + '\n' for i in ids) + 'fn main() {\n' + ''.join(f'    print("@{i}")\n    {call(i)}\n' for i in ids) + '    print("@end")\n}\n', programs


def owners(t):
    """The function or the type that each line belongs to."""
    of = {}; now = None
    for i, l in enumerate(t.split('\n'), 1):
        if m := re.match(r'(?:fn|struct|enum) (\w+)', l): now = m[1]
        of[i] = now
    return of


def compare_parts(again, first, second):
    """For two versions of a program that printed something else. Gives the parts, each after a line such as `@7`, that really differ, and
    those that only have an order of their own: maps and sets have another order in each run, so a loop over one that leaves out the second
    item can print another item each time. `again` runs the first version once more. A part has an order of its own only if the first version
    also prints something else for it in one of 20 runs, and prints every line of the second version at least as often in some run."""
    def parts(out): _, *x = re.split(r'^@(\w+)$', out, flags=re.M); return {i: sorted(t.split('\n')) for i, t in zip(x[::2], x[1::2])}
    second = parts(second); seen = [parts(first)]; differ = {i for i in {*seen[0], *second} if seen[0].get(i) != second.get(i)}
    while len(seen) <= 20 and any(all(x.get(i) != second.get(i) for x in seen) for i in differ): seen.append(parts(again()))
    def most(i): return functools.reduce(lambda a, b: a | b, (collections.Counter(x.get(i, [])) for x in seen))
    own = {i for i in differ if i in second and any(x.get(i) != seen[0].get(i) for x in seen) and collections.Counter(second[i]) <= most(i)}
    return differ - own, own


def one(K, D, seed, source, methods):
    r = random.Random(f'{seed} {source}'); n = collections.Counter(); bad = []; seen = []; t, programs = base(source, r); f = f'{D}/{seed}_{source}'; of = owners(t)
    first, wrong = answer(K, f + '.kr', t, ()); n['functions'] = len(programs)
    if wrong: return n, [f'{seed} {wrong}'], seen
    refused = {int(m[1]) for l, _, _ in first if (m := re.search(r'_(\d+)$', of[l] or ''))}; n['refused'] = len(refused)
    def compare(v, g, want):
        got, wrong = answer(K, g, v.text, v.names)
        if wrong: bad.append(f'{seed} {wrong}'); return
        got = without_gap(v, got); a = {(l, plain(re.sub(rf'\b{v.me[l]}\b', 'self', m) if l in v.me else m, v.names)) for l, _, m in want}; b = {(v.at(l, c), plain(m, v.names)): l for l, c, m in got}; n['versions'] += 1; n['moved'] += len(v.moved); n['together'] += v.many; n['limited'] += len(v.limited); n['wrapped'] += len(v.wrapped); n['own'] += len(v.own)
        if a == set(b): os.remove(g); return
        l, m = min(a ^ set(b)); seen.append((source, m)); bad.append(f'{seed} ANOTHER ANSWER for {of[l]}, line {l} of {f}.kr' + (f' and line {b[l, m]}' if (l, m) in b else '') + f' of {g}: only the {"second" if (l, m) in b else "first"} has "{m}"')
    no_source = {of[l] for l, _, m in first if ' cannot hold a borrow from ' in m}
    for k in range(VERSIONS): compare(Version(t, r, methods, [1, .5, .8][k % 3], limits=[0, .7, 1][k % 3], bad=no_source), f'{f}_{k}.kr', first)
    good = [i for i in programs if i not in refused]
    while good:   # one error can hide another
        t2, _ = base(source, r, good, programs); again, wrong = answer(K, f + '_run.kr', t2, ())
        if wrong: return n, bad + [f'{seed} {wrong}'], seen
        if not again: break
        less = [i for i in good if i not in {int(m[1]) for l, _, _ in again if (m := re.search(r'_(\d+)$', owners(t2)[l] or ''))}]; good = less if len(less) < len(good) else []
    if good:
        v = Version(t2, r, methods, limits=.6); g = f'{f}_run.kr'; open(g, 'w').write(t2); want, wrong = build_and_run(K, g); h = f'{f}_run_trait.kr'
        errors, _ = answer(K, h, v.text, v.names)
        if errors and not without_gap(v, errors): v = Version(t2, r, methods, bad=set(owners(t2).values())); open(h, 'w').write(v.text)
        n['limited'] += len(v.limited); n['wrapped'] += len(v.wrapped); n['own'] += len(v.own); got, wrong2 = build_and_run(K, h)
        if wrong: bad.append(f'{seed} {wrong} in {g}')
        elif wrong2 or got != want and (source != 'for' or compare_parts(lambda: build_and_run(K, g)[0], want, got)[0]):
            a, b = want.split('\n'), got.split('\n'); k = next((k for k, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b))); bad.append(f'{seed} ANOTHER OUTPUT of {h}: {wrong2 or repr(b[k:k + 2])}, but {g} prints {a[k:k + 2]!r} in line {k + 1}')
        else: n['ran'] += len(good); os.remove(g); os.remove(h)
    if not methods:
        v = Version(t2 if good else t, r, wrong=True); g = f'{f}_wrong.kr'; got, wrong = answer(K, g, v.text, v.names)
        if wrong: return n, bad + [f'{seed} {wrong}'], seen
        places = {v.at(l, c) for l, c, _ in got}
        for x in v.wrong:
            a = v.t.count('\n', 0, x.start) + 1
            if a in places or a + 1 in places and x.owner: n['wrong'] += 1; n['wrong: ' + re.sub(r'`.*?`', '`..`', x.how)] += 1
            else: bad.append(f'{seed} ACCEPTED an `impl` that doesn\'t fit ({x.how}): `{x.name}` in {g}')
        v = Version(t2 if good else t, r, limits=1, lost=True); g = f'{f}_lost.kr'; got, wrong = answer(K, g, v.text + 'struct Zn { n: int }\n', v.names)
        if wrong: return n, bad + [f'{seed} {wrong}'], seen
        lines = v.text.split('\n'); places = [lines[l - 1] for l, _, _ in got if l <= len(lines)]
        for start, how in v.lost:
            if any(x.startswith(start) for x in places): n['lost'] += 1; n['lost: ' + how] += 1
            else: bad.append(f'{seed} ACCEPTED a use without a limit for it ({how}): `{start}..` in {g}')
    if not bad: os.remove(f + '.kr')
    return n, bad, seen


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda x: one(K, D, *x, '-m' in sys.argv), [(s, k) for s in range(SEED, SEED + COUNT) for k in SOURCES]))
    n = sum((x for x, _, _ in results), collections.Counter()); bad = [b for _, bs, _ in results for b in bs]
    for b in bad: print(b)
    if '-v' in sys.argv:
        for w, k in collections.Counter(w for _, _, ws in results for w in ws).most_common(): print(k, *w)
        for w, k in sorted(n.items()):
            if w.startswith(('wrong: ', 'lost: ')): print(k, w)
    print(f'{n["ran"]} of {n["functions"]} programs run the same with traits, {n["refused"]} have the same errors; {n["moved"]} functions in traits, {n["together"]} times several together, {n["limited"]} through a `[T: ..]`, {n["wrapped"]} in a struct with a limit, {n["own"]} beside one with the same name, {n["lost"]} uses without a limit refused, {n["wrong"]} wrong `impl`s refused; {len(bad)} problems')
