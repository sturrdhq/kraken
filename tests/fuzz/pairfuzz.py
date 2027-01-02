r"""Random programs that pass around structs with two `&mut`, in Kraken and in Rust: does a pointer end up behind the other one?

    struct Pair { views: &mut [&[int]], data: &mut [int] }

A Pair leads into one Store, or into two. It goes into lists, maps, optionals, Deques, enums and other structs, functions take it out
again, and what `data` leads to is stored in `views`. After that the program changes some of the data and reads the views.
On the way, functions move it from one place to another: directly, through other functions, function values, methods and traits, in loops,
or with its whole list.

In Kraken the parts are functions. In Rust each function stands where it is called, so rustc sees the whole way of every pointer, and no
lifetimes have to be written. What rustc refuses there is really wrong, or very close to it. So:
- MEMORY: Kraken takes a program, and the address checker finds a mistake when it runs. That is a hole for sure.
- SUSPECT: Kraken takes it and rustc refuses it, but nothing happened in this run. Somebody has to read it.
- OUTPUT: both take it, and it prints something else than in Rust.
What Kraken refuses and Rust takes is only counted: Kraken sees no more of a function than its signature.

Usage: pairfuzz.py <kraken> <out> <seed> <count> [-v], with 60 programs for each of `count`. `-v` shows why safe programs were refused.
It needs `rustc`."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from ask import QUIET
from storefuzz import build_and_run, errors, write
from jobs import JOBS

EACH = 60
# What `data` leads to, and what `views` has pointers to. LEAF: owned type, pointer type, new value, change; in Kraken and in Rust.
LEAVES = {
    'list': (('[int]', 'Vec<i64>'), ('&[int]', "&'v [i64]"), lambda n: (f'[{n}, {n + 1}]', f'vec![{n}, {n + 1}]'), 'push({n})'),
    'text': (('str', 'String'), ('&str', "&'v str"), lambda n: (f'str("a long text on the heap {n}")', f'"a long text on the heap {n}".to_string()'), 'push_str("{n}")'),
}
# How the views are kept: type, empty value, put `{w}` into the place `{v}` (`{d}` is the place itself, also behind a pointer), show.
VIEWS = {
    'list': (('[W]', 'Vec<W>'), ('[]', 'vec![]'), ('{v}.push({w})', '{v}.push({w})'), ('for w in {r} {{ print(*w) }}', 'for w in {r}.iter() {{ println!("{{}}", say(w)) }}')),
    'optional': (('(W)?', 'Option<W>'), ('none', 'None'), ('{d} = {w}', '{d} = Some({w})'), ('if let w = *{r} {{ print(w) }}', 'if let Some(w) = {r} {{ println!("{{}}", say(w)) }}')),
    'map': (('[int: W]', 'HashMap<i64, W>'), ('[:]', 'HashMap::new()'), ('{v}[1] = {w}', '{v}.insert(1, {w})'), ('if let w = {r}.get(1) {{ print(*w) }}', 'if let Some(w) = {r}.get(&1) {{ println!("{{}}", say(w)) }}')),
    'struct': (('Hold', "Hold<'v>"), ('Hold(w: none)', 'Hold { w: None }'), ('{v}.w = {w}', '{v}.w = Some({w})'), ('if let w = {r}.w {{ print(w) }}', 'if let Some(w) = {r}.w {{ println!("{{}}", say(w)) }}')),
}
# Where Pairs wait: type, empty value, put in, take out, and how one of them is used where it is.
STORES = {
    'list': (('[Pair]', 'Vec<Pair>'), ('[]', 'vec![]'), ('{c}.push({p})',) * 2, ('{c}.pop()',) * 2),
    'optional': (('Pair?', 'Option<Pair>'), ('none', 'None'), ('{d} = {p}', '{d} = Some({p})'), ('{c}.take()',) * 2),
    'map': (('[int: Pair]', 'HashMap<i64, Pair>'), ('[:]', 'HashMap::new()'), ('{c}[1] = {p}', '{c}.insert(1, {p})'), ('{c}.remove(1)', '{c}.remove(&1)')),
    'deque': (('Deque[Pair]', 'VecDeque<Pair>'), ('Deque.new()', 'VecDeque::new()'), ('{c}.push_back({p})',) * 2, ('{c}.pop_front()',) * 2),
    'struct': (('Keep', 'Keep'), ('Keep(p: none, n: 1)', 'Keep { p: None, n: 1 }'), ('{c}.p = {p}', '{c}.p = Some({p})'), ('{c}.p.take()',) * 2),
    'lists': (('[[Pair]]', 'Vec<Vec<Pair>>'), ('[]', 'vec![]'), ('{c}.push([{p}])', '{c}.push(vec![{p}])'), ('last({m})',) * 2),
    'enums': (('[Slot]', 'Vec<Slot>'), ('[]', 'vec![]'), ('{c}.push(Slot.Full({p}))', '{c}.push(Slot::Full({p}))'), ('open({m})',) * 2),
    'bag': (('Bag', 'Bag'), ('Bag(l: [])', 'Bag { l: vec![] }'), ('{c}.l.push({p})',) * 2, ('{c}.out()',) * 2),
}


# The same without a function: what stands before and after the part that uses the Pair `{x}`, in Kraken and in Rust.
INLINE = {
    'lists': (['if let {x}l = {c}.pop() {{', '    let mut {x}m = {x}l', '    if let {x} = {x}m.pop() {{'], ['    }}', '}}'], 'if let Some(mut {x}l) = {c}.pop() {{ if let Some({x}) = {x}l.pop() {{', '}} }}'),
    'enums': (['if let {x}s = {c}.pop() {{', '    when {x}s {{', '        Full({x}) {{'], ['        }}', '        Empty {{ }}', '    }}', '}}'], 'if let Some(Slot::Full({x})) = {c}.pop() {{', '}}'),
}


def take_from(kind, name, is_pointer):
    """Takes a Pair out of a place, in both languages. Some places need a function for that, which is in every program."""
    kraken, rust = STORES[kind.split(':')[-1]][3]
    return kraken.format(c=name, m=name if is_pointer else f'&mut {name}'), rust.format(c=name, m=f'&mut *{name}' if is_pointer else f'&mut {name}')


class Program:
    """One program in both languages. Every name is new, so that the body of a function can stand at its call in Rust."""

    def __init__(self, r, number, leaf, views):
        self.r, self.number, self.names, self.gone = r, number, 0, set()
        self.leads = {}   # to which variables a Pair, or what it waits in, leads
        self.filled, self.taken, self.loops = set(), {}, 0   # where a Pair is
        self.wild = r.choice([0, .1, .3])
        self.leaf, self.views = LEAVES[leaf], VIEWS[views]
        self.functions, self.out, self.heads = [], [], {}
        known = []
        if r.random() < .7: self.route(known); return
        for _ in range(r.choice([1, 1, 2])): self.declare(known, 'S')
        for kind in ('L', 'V'):
            if r.random() < .35: self.declare(known, kind)
        if r.random() < .25: self.declare(known, 'C')
        for _ in range(r.randint(1, 2)):
            if r.random() < .75: self.part(known, r.randint(1, 5))
            else: self.call(known, 2)
        for _ in range(r.choice([0, 0, 1])): self.statement(known, 0)
        self.end(known)

    def add(self, kraken, rust): self.out.append((kraken, rust))
    def name(self, start): self.names += 1; return f'{start}{self.names}'
    def value(self): self.names += 1; return self.leaf[2](self.names * 10)

    def declare(self, known, kind):
        name = self.name(kind.lower())
        if kind == 'S':
            v, e = self.value(), self.views[1]
            self.add(f'let mut {name} = Store(views: {e[0]}, data: {v[0]})', f'let mut {name}: Store = Store {{ views: {e[1]}, data: {v[1]} }};')
        elif kind == 'L': v = self.value(); self.add(f'let mut {name} = {v[0]}', f'let mut {name} = {v[1]};')
        elif kind == 'V': t, e = self.views[:2]; self.add(f'let mut {name}: {self.w(t[0], 0)} = {e[0]}', f"let mut {name}: {self.w(t[1], 1)} = {e[1]};".replace("'v", "'_"))
        else:
            kind = 'C:' + self.r.choice(list(STORES)); t, e = STORES[kind[2:]][:2]
            self.add(f'let mut {name}: {t[0]} = {e[0]}', f'let mut {name}: {t[1]} = {e[1]};')
        known.append((name, kind)); return name

    def w(self, text, rust): return text.replace('W', self.leaf[1][rust])

    def places(self, known, kind):
        """Every place with a value of this kind: its text, and whether that is a pointer to it."""
        found = []
        for name, k in known:
            if name in self.gone: continue
            own = k.lstrip('&')
            if own == kind: found.append((name, k[0] == '&'))
            if kind in 'LV' and own == 'S': found.append((f'{name}.{"data" if kind == "L" else "views"}', False))
            if kind in 'LV' and own == 'P': found.append((f'{name}.{"data" if kind == "L" else "views"}', True))
        return found

    def pick(self, known, kind): found = self.places(known, kind); return self.r.choice(found) if found else None

    @staticmethod
    def to(place, mut):
        text, is_pointer = place; amp = '&mut ' if mut else '&'
        return (f'{amp}*{text}' if is_pointer else amp + text), (f'{amp}*{text}' if is_pointer else amp + text)

    def roots(self, place): name = place.split('.')[0]; return self.leads.get(name) or {name}

    def ends(self, place, but=()):
        """Nothing that leads to this place is used after this, or most of the time."""
        name = place.split('.')[0]
        for other, to in self.leads.items():
            if other != name and other not in but and name in to and self.r.random() >= self.wild: self.gone.add(other)

    def turned(self, text):
        """A `&mut` that becomes a `&`: by itself where the type is known, or written."""
        return text if self.r.random() < .6 else f'&*{text}'

    @staticmethod
    def itself(place): return f'*{place[0]}' if place[1] else place[0]

    def view(self, known):
        """A pointer to some data, or a copy of one."""
        old = [(n, n) for n, k in known if k == 'W' and n not in self.gone]
        data = self.pick(known, 'L')
        if old and (not data or self.r.random() < .25): w = self.r.choice(old); self.last = self.roots(w[0]); return w
        if data: self.ends(data[0]); self.last = self.roots(data[0])
        if data and data[1]: return self.turned(data[0]), f'&*{data[0]}'
        return self.to(data, False) if data else None

    def pair(self, known, new=.5):
        """A Pair that moves: one that is there, or a new one into one Store or two."""
        old = [n for n, k in known if k == 'P' and n not in self.gone]
        if old and self.r.random() > new: name = self.r.choice(old); self.gone.add(name); self.last = self.roots(name); return name, name
        stores = [n for n, k in known if k.lstrip('&') == 'S']
        views, data = self.pick(known, 'V'), self.pick(known, 'L')
        if stores and self.r.random() < .75: name = self.r.choice(stores); views, data = (name + '.views', False), (name + '.data', False)
        if not views or not data or views[0].split('.')[0] in [n for n, k in known if k == 'P']: return None
        self.last = self.roots(views[0]) | self.roots(data[0]); self.ends(views[0]); self.ends(data[0])
        v, d = self.to(views, True), self.to(data, True)
        return f'Pair(views: {v[0]}, data: {d[0]})', f'Pair {{ views: {v[1]}, data: {d[1]} }}'

    def function(self, params, body, result='', gives=None, generic=''):
        """Writes a function and gives the start of its call. `params` has name, type, and whether it can keep something."""
        name = f'part_{self.number}_{len(self.functions)}'; texts = []
        for n, t, keeps in params:
            others = [m for m, _, _ in params if m != n]
            texts.append(f'{n}: {t}' + (f' from {", ".join(others)}' if keeps and others and self.r.random() < .8 else ''))
        self.heads[name] = (texts, [n for n, _, _ in params], result, generic)
        self.functions.append([f'fn {name}{generic}({", ".join(texts)}){" -> " + result if result else ""} {{', *('    ' + l for l in body), *([f'    return {gives}'] if gives else []), '}'])
        return name

    def way_to(self, name, types=''):
        """What a call of this function says: the function itself, another one that calls it, or a variable that holds it. In Rust its body stands
        at the call, whatever is between."""
        r = self.r; texts, names, result, generic = self.heads[name]
        while r.random() < .3:
            outer = f'part_{self.number}_{len(self.functions)}'; self.heads[outer] = self.heads[name]
            lines = [f'let v = {name}{types}', f'{"return " if result else ""}v({", ".join(names)})'] if r.random() < .3 and (types or not generic) and not generic else [f'{"return " if result else ""}{name}({", ".join(names)})']
            self.functions.append([f'fn {outer}{generic}({", ".join(texts)}){" -> " + result if result else ""} {{', *('    ' + l for l in lines), '}']); name = outer
        if r.random() < .25: v = self.name('f'); self.add(f'let {v} = {name}{types}', ''); return v
        return name

    def move_on(self, place, new_place, pointer):
        """The Pair goes from one place to another one, in one of many ways. Returns the new place."""
        r = self.r; c, kind = place; a, b, x = self.name('q'), self.name('q'), self.name('x'); ways = ['function'] * 4 + ['in a loop', 'called in a loop']
        if kind == 'list': ways += ['any type'] * 2 + ['whole', 'whole by function', 'all of it']
        if kind in ('struct', 'bag'): ways += ['method'] * 2 + ['trait'] * 2 + ['trait, any type'] * 2
        way = r.choice(ways); there = take_from(kind, a, True); t = STORES[kind][0][0]
        if way in ('whole', 'whole by function'):
            n = self.name('c')
            if way == 'whole': self.add(f'let mut {n} = {c}', f'let mut {n} = {c};')
            else: f = self.way_to(self.function([(a, t, False)], [], t, a)); self.add(f'let mut {n} = {f}({c})', f'let mut {n} = {{ let {a} = {c}; {a} }};')
            return n, kind
        to = new_place('list' if way in ('any type', 'all of it', 'method', 'trait', 'trait, any type') else None); put = STORES[to[1]][2]; tt = STORES[to[1]][0][0]
        k, u = put[0].format(c=b, d='*' + b, p=x), put[1].format(c=b, d='*' + b, p=x) + ';'
        if way in ('method', 'trait', 'trait, any type'):
            call = {'method': f'{c}.give(&mut {to[0]})', 'trait': f'{c}.pass(&mut {to[0]})', 'trait, any type': f'{r.choice(["unload", "passes"])}(&mut {c}, &mut {to[0]})'}[way]
            self.add(call, f'if let Some({x}) = {c}.out() {{ {to[0]}.push({x}); }}'); return to
        if way == 'any type': params = [(a, '&mut [T]', False), (b, '&mut [T]', True)]
        elif way == 'all of it': params = [(a, t, False), (b, pointer(tt), True)]
        else: params = [(a, pointer(t), False), (b, pointer(tt), True)]
        lines, rust = [f'if let {x} = {there[0]} {{ {k} }}'], f'if let Some({x}) = {there[1]} {{ {u} }}'
        if way == 'all of it': lines, rust = [f'let mut {x}l = {a}', f'while true {{', f'    let {x} = {x}l.pop() else {{ return }}', f'    {k}', '}'], f'let mut {x}l = {a}; while let Some({x}) = {x}l.pop() {{ {u} }}'
        if way == 'in a loop': lines, rust = ['for _ in 0..2 {', '    ' + lines[0], '}'], f'for _ in 0..2 {{ {rust} }}'
        name = self.function(params, lines, '', None, '[T]' if way == 'any type' else ''); f = self.way_to(name, '[Pair]' if way == 'any type' else '')
        amp = '' if way == 'all of it' else '&mut '; kraken, rust = f'{f}({amp}{c}, &mut {to[0]})', f'{{ let {a} = {amp}{c}; let {b} = &mut {to[0]}; {rust} }}'
        if way == 'called in a loop': self.add('for _ in 0..2 {', 'for _ in 0..2 {'); self.add(kraken, rust); self.add('}', '}')
        else: self.add(kraken, rust)
        return to

    def route(self, known):
        """Follows one Pair: from where it is made, through places and functions, to where its data is stored in its views."""
        r = self.r; s = self.declare(known, 'S'); other = self.declare(known, r.choice('SL')); blocks = 0; safe = r.random() < .3
        data = s + '.data' if not safe else other + ('.data' if other[0] == 's' else ''); views = s + '.views'
        if r.random() < .8: self.add('if k > 0 {', 'if k > 0 {'); blocks += 1
        pointer = lambda t: f'&mut ({t})' if t.endswith('?') else f'&mut {t}'
        kinds = [k for k in STORES]
        def new_place(kind=None): kind = kind or r.choice(kinds); self.declare_as(kind, name := self.name('c')); return name, kind
        def put(place, p): kind = place[1]; t = STORES[kind][2]; return lambda c, d: (t[0].format(c=c, d=d, p=p), t[1].format(c=c, d=d, p=p) + ';')
        p = self.name('p')
        if r.random() < .7:
            # A function makes it, of one Store or of two.
            q, o = self.name('q'), self.name('q'); two = not data.startswith(s); od = o + '.data' if two and other[0] == 's' else o if two else q + '.data'
            params = [(q, '&mut Store', False)] + ([(o, '&mut Store' if other[0] == 's' else pointer(self.leaf[0][0]), False)] if two else [])
            f = self.function(params, [], 'Pair', f'Pair(views: &mut {q}.views, data: {"&mut " * (od != o)}{od})'); more = (f', &mut {other}', f' let {o} = &mut {other};') if two else ('', '')
            f = self.way_to(f)
            self.add(f'let mut {p} = {f}(&mut {s}{more[0]})', f'let mut {p} = {{ let {q} = &mut {s};{more[1]} Pair {{ views: &mut {q}.views, data: &mut {"*" * (od == o)}{od} }} }};')
        else: self.add(f'let mut {p} = Pair(views: &mut {views}, data: &mut {data})', f'let mut {p} = Pair {{ views: &mut {views}, data: &mut {data} }};')
        place = None
        # Often the way is short: into a place, on to one or two others, and out of it again for the last function. The random steps rarely do that.
        plan = ['in', *['moved on'] * r.choice([1, 1, 2])] if r.random() < .4 else [None] * r.choice([0, 1, 1, 2, 2, 3, 4, 5]); short = plan[:1] == ['in']
        for step in plan:
            if not place:
                to = step or r.choice(['in', 'in', 'in', 'through'])
                if to == 'in':
                    place = new_place(); c, kind = place; t = STORES[kind][0][0]
                    if short or r.random() < .7: self.add(*put(place, p)(c, c))
                    else:
                        a, b = self.name('q'), self.name('q'); k, u = put(place, b)(a, '*' + a); f = self.way_to(self.function([(a, pointer(t), True), (b, 'Pair', False)], [k]))
                        self.add(f'{f}(&mut {c}, {p})', f'{{ let {a} = &mut {c}; let {b} = {p}; {u} }}')
                else:
                    a, x = self.name('q'), self.name('p'); f = self.function([(a, 'T' if (g := r.random() < .4) else 'Pair', False)], [], 'T' if g else 'Pair', a, '[T]' if g else ''); f = self.way_to(f, '[Pair]' if g else '')
                    self.add(f'let mut {x} = {f}({p})', f'let mut {x} = {{ let {a} = {p}; {a} }};'); p = x
            else:
                c, kind = place; t = STORES[kind][0][0]; how = step or r.choice(['here', 'here', 'function', 'moved on', 'moved on', 'moved on']); x, a = self.name('x'), self.name('q')
                here, there = take_from(kind, c, False), take_from(kind, a, True)
                if how == 'moved on': place = self.move_on(place, new_place, pointer); continue
                got = here
                if how == 'function':
                    g = kind == 'list' and r.random() < .4; f = self.function([(a, '&mut [T]' if g else pointer(t), False)], [], 'T?' if g else 'Pair?', there[0], '[T]' if g else ''); f = self.way_to(f, '[Pair]' if g else '')
                    got = (f'{f}(&mut {c})', f'{{ let {a} = &mut {c}; {there[1]} }}')
                p = self.name('p'); self.add(f'if let {x} = {got[0]} {{', f'if let Some({x}) = {got[1]} {{'); self.add(f'let mut {p} = {x}', f'let mut {p} = {x};'); blocks += 1; place = None
        if place and (short or r.random() < .4):
            # Taken out here, so that a function can get the Pair itself.
            x = self.name('x'); got = take_from(place[1], place[0], False); p = self.name('p'); blocks += 1; place = None
            self.add(f'if let {x} = {got[0]} {{', f'if let Some({x}) = {got[1]} {{'); self.add(f'let mut {p} = {x}', f'let mut {p} = {x};')
        self.last_store(p, place, pointer)
        for _ in range(blocks): self.add('}', '}')
        changed = data if not safe or r.random() < .2 else s + '.data'   # in a safe one, nothing points at what changes
        self.change((changed, False)); self.show((views, False)); self.add(f'print({changed})', f'println!("{{}}", say(&{changed}));')

    def declare_as(self, kind, name): t, e = STORES[kind][:2]; self.add(f'let mut {name}: {t[0]} = {e[0]}', f'let mut {name}: {t[1]} = {e[1]};')

    def last_store(self, p, place, pointer):
        """Stores what `data` of the Pair leads to in its `views`: here or in a function, wherever the Pair is."""
        r = self.r; q, x = self.name('q'), self.name('x')
        def store(p):
            outer, self.out = self.out, []
            self.put_view((p + '.views', True), (self.turned(f'{p}.data'), f'&*{p}.data')); line = self.out[0]; self.out = outer; return line
        if place:
            c, kind = place; t = STORES[kind][0][0]; how = r.choice(['in a function', 'in a function', 'in a method', 'here', 'in its place'] if kind == 'list' else ['in a function', 'in a function', 'here'])
            if how == 'in its place': k, u = store(q); self.add(f'let {q} = &mut {c}[0]', f'let {q} = &mut {c}[0];'); self.add(k, u); return
            if how == 'in a method':
                k, u = store(x); own = f'Own_{self.number}_{len(self.functions)}'; b = self.name('b'); body = [f'let mut {x} = self.l.pop() else {{ return }}', k]; is_trait = r.random() < .5
                method = ['    fn keep(&mut self) {', *('        ' + l for l in body), '    }']
                self.functions.append([f'struct {own} {{', '    l: [Pair]', *(method if not is_trait else []), '}'] + ([f'impl Keeper for {own} {{', *method, '}'] if is_trait else []))
                call = r.choice([f'{b}.keep()', f'keeps(&mut {b})']) if is_trait else f'{b}.keep()'
                self.add(f'let mut {b} = {own}(l: {c})', f'let mut {b} = {c};'); self.add(call, f'if let Some(mut {x}) = {b}.pop() {{ {u} }}'); return
            a = q if how == 'in a function' else c; y = self.name('p'); k, u = store(y); take = take_from(kind, a, a == q)
            kraken = [f'if let {x} = {take[0]} {{', f'    let mut {y} = {x}', f'    {k}', '}']; rust = f'if let Some({x}) = {take[1]} {{ let mut {y} = {x}; {u} }}'
            if kind in INLINE and r.random() < .7:
                before, after, opens, closes = INLINE[kind]
                kraken = [l.format(x=x, c=a) for l in before] + [f'    let mut {y} = {x}', f'    {k}'] + [l.format() for l in after]
                rust = f'{opens.format(x=x, c=a)} let mut {y} = {x}; {u} {closes.format()}'
            if how == 'here':
                for l in kraken[:-1]: self.add(l.strip(), '')
                self.add('}', rust); return
            f = self.way_to(self.function([(q, pointer(t), False)], kraken)); self.add(f'{f}(&mut {c})', f'{{ let {q} = &mut {c}; {rust} }}'); return
        how = r.choice(['here', 'moves in', 'moves in', 'moves in', 'pointer'])
        if how == 'here': self.add(*store(p)); return
        k, u = store(q); f = self.way_to(self.function([(q, 'Pair' if how == 'moves in' else '&mut Pair', False)], [k]))
        self.add(f'{f}({p})' if how == 'moves in' else f'{f}(&mut {p})', f'{{ let {q} = {"" if how == "moves in" else "&mut "}{p}; {u} }}')

    def part(self, known, count):
        self.add('if k > 0 {', 'if k > 0 {'); self.inside(known, count, 2); self.add('}', '}')

    def inside(self, known, count, more):
        inner = list(known)
        if not any(k.startswith('C:') for _, k in inner) or self.r.random() < .4: self.declare(inner, 'C')
        for _ in range(count): self.statement(inner, more)

    def statement(self, known, more):
        r = self.r
        pairs, waits = [n for n, k in known if k in ('P', '&P') and n not in self.gone], [x for x in known if 'C:' in x[1] and x[0] not in self.gone]
        # Before anything is in there, taking something out never does anything. rustc doesn't look at that order.
        full = [x for x in waits if x[0] in self.filled or self.loops]
        what = ['new'] * 3 + ['put'] * 3 * bool(waits) + ['take'] * 6 * bool(full and more) + ['loop'] * bool(more and not self.loops) + ['store'] * 6 * bool(pairs) + ['store any', 'view', 'change', 'exchange'] + ['call'] * 5 * bool(more)
        do = r.choice(what)
        if do == 'new':
            p = self.pair(known, 1)
            if p: name = self.name('p'); self.add(f'let mut {name} = {p[0]}', f'let mut {name} = {p[1]};'); known.append((name, 'P')); self.leads[name] = self.last
        elif do == 'put':
            name, kind = r.choice(waits); p = self.pair(known)
            if p: self.put_pair(known, name, kind, p)
        elif do == 'take':
            name, kind = r.choice(full); self.taken[name] = kind; take = take_from(kind, name, kind[0] == '&'); p, x = self.name('p'), self.name('x'); self.leads[p] = self.leads.get(name) or {name}
            self.add(f'if let {x} = {take[0]} {{', f'if let Some({x}) = {take[1]} {{'); self.add(f'let mut {p} = {x}', f'let mut {p} = {x};')
            inner = known + [(p, 'P')]; self.store(inner, p, p) if r.random() < .7 else None
            for _ in range(r.randint(0, 2)): self.statement(inner, more - 1)
            self.add('}', '}')
        elif do == 'store': self.store(known, r.choice(pairs), r.choice(pairs) if r.random() < .3 else None)
        elif do == 'store any':
            v, w = self.pick(known, 'V'), self.view(known)
            if v and w: self.put_view(v, w)
        elif do == 'loop':
            self.add('for _ in 0..2 {', 'for _ in 0..2 {'); self.loops += 1; inner = list(known)
            for _ in range(r.randint(2, 4)): self.statement(inner, more - 1)
            # What was taken out in a loop has to come in there as well, for its next round.
            for name in [n for n in self.taken if n in dict(known) and n not in self.filled]:
                p = self.pair(inner, 1)
                if p: self.put_pair(inner, name, self.taken[name], p)
            self.loops -= 1; self.add('}', '}')
        elif do == 'view':
            w = self.view(known)
            if w: name = self.name('w'); self.add(f'let {name}: {self.leaf[1][0]} = {w[0]}', f'let {name} = {w[1]};'); known.append((name, 'W')); self.leads[name] = self.last
        elif do == 'change': self.change(self.pick(known, 'L'))
        elif do == 'exchange' and pairs:
            # A pointer of a Pair leads to something else from here on.
            p = r.choice(pairs); d = self.pick(known, 'L')
            if d and not d[0].startswith(p + '.'): to = self.to(d, True); self.ends(d[0], [p]); self.leads[p] = self.roots(p) | self.roots(d[0]); self.add(f'{p}.data = {to[0]}', f'{p}.data = {to[1]};')
        elif do == 'call': self.call(known, more)

    def put_pair(self, known, name, kind, p):
        self.filled.add(name); self.leads[name] = self.leads.get(name, set()) | self.last
        put = STORES[kind.split(':')[1]][2]; c = dict(c=name, d='*' + name if kind[0] == '&' else name)
        self.add(put[0].format(p=p[0], **c), put[1].format(p=p[1], **c) + ';')

    def store(self, known, p, q=None):
        """Puts what `data` of one Pair leads to into `views` of the same one, or of another one."""
        q = q or p; self.put_view((p + '.views', True), (self.turned(f'{q}.data'), f'&*{q}.data'))
        if self.r.random() >= self.wild: self.gone |= {p, q}

    def put_view(self, place, w):
        put = self.views[2]; names = dict(v=place[0], d=self.itself(place))
        if self.views is not VIEWS['list'] and self.views is not VIEWS['map'] and w[1][:2] == '&*': w = (w[1], w[1])
        kraken, rust = put[0].format(w=w[0], **names), put[1].format(w=w[1], **names) + ';'
        if self.views is VIEWS['list'] and self.r.random() < .25: kraken, rust = (t.replace('.push(', '.insert(0, ') for t in (kraken, rust))
        self.add(kraken, rust)

    def change(self, place):
        if not place: return
        self.ends(place[0])
        if self.r.random() < .7: v = self.value(); self.add(f'{self.itself(place)} = {v[0]}', f'{self.itself(place)} = {v[1]};')
        else: self.names += 1; self.add(f'{place[0]}.{self.leaf[3].format(n=self.names)}', f'{place[0]}.{self.leaf[3].format(n=self.names)};')

    def show(self, place):
        # Rust gets a pointer to what the place holds, and Kraken the same: `s.views` or `*v`.
        r = self.to(place, False); show = self.views[3]; name = self.name('r')
        self.add(f'let {name} = {r[0]}', f'let {name} = {r[1]};'); self.add(show[0].format(r=name), show[1].format(r=name))

    def end(self, known):
        """Frees some of the data, and reads the views."""
        own = [x for x in known if x[1] in 'SLV']
        for _ in range(self.r.randint(1, 2)):
            if self.r.random() < .85: self.change(self.pick(own, 'L'))
        for place in self.places(own, 'V'): self.show(place)
        for place in self.places(own, 'L'): self.add(f'print({place[0]})', f'println!("{{}}", say(&{place[0]}));')

    def call(self, known, more):
        """A new function, and a call of it. In Rust, its body stands here."""
        r = self.r; usable = [(n, k) for n, k in known if n not in self.gone]; r.shuffle(usable); params = []; asked = []; taken = []
        for name, kind in usable[:r.choice([1, 1, 2, 2, 3])]:
            if name in self.gone or any(self.roots(name) & self.roots(n) for n in taken) and r.random() >= self.wild: continue
            taken.append(name); to = self.name('q'); own = kind.lstrip('&')
            if own == 'P' and kind == 'P' and r.random() < .5: self.gone.add(name); params.append((to, 'P')); asked.append((name, name, to))
            elif own == 'L' and r.random() < .4: w = self.to((name, kind[0] == '&'), False); params.append((to, 'W')); asked.append((name if kind[0] == '&' else w[0], w[1], to)); self.leads[to] = self.roots(name)
            elif kind == 'W': params.append((to, 'W')); asked.append((name, name, to))
            else: a = self.to((name, kind[0] == '&'), True); self.ends(name); params.append((to, '&' + own)); asked.append((a[0], a[1], to)); self.filled |= {to} if name in self.filled else set(); self.leads[to] = self.roots(name) | {to}
        if not params: return
        types = {'S': 'Store', 'L': self.leaf[0][0], 'V': self.w(self.views[0][0], 0), 'P': 'Pair', 'W': self.leaf[1][0]}
        def written(kind):
            own = kind.lstrip('&'); t = STORES[own[2:]][0][0] if own.startswith('C:') else types[own]
            return ('&mut ' + (f'({t})' if t.endswith('?') else t)) if kind[0] == '&' else t
        texts = []
        for to, kind in params:
            others = [n for n, _ in params if n != to]; keeps = kind in ('&S', '&V', '&P') or kind.startswith('&C:')
            texts.append(f'{to}: {written(kind)}' + (f' from {", ".join(others)}' if keeps and others and r.random() < .5 else ''))
        number = len(self.functions); self.functions.append(None); name = f'part_{self.number}_{number}'
        outer, self.out = self.out, []; gone = set(self.gone); inner = list(params)
        for _ in range(r.randint(1, 4)): self.statement(inner, more - 1)
        gives, result = self.gives(inner); body, self.out, self.gone = self.out, outer, gone | {n for n in self.gone if n not in dict(params)}
        self.functions[number] = [f'fn {name}({", ".join(texts)}){" -> " + result if result else ""} {{', *('    ' + k for k, _ in body if k)] + ([f'    return {gives[0]}'] if gives else []) + ['}']
        to = self.name('p' if result != self.leaf[1][0] else 'w'); call = f'{name}({", ".join(a for a, _, _ in asked)})'
        kind = {'Pair': 'P', self.leaf[1][0]: 'W', 'Pair?': 'C:optional'}.get(result)
        self.add(f'let mut {to} = {call}' if kind else call, f'let mut {to} = {{' if kind else '{')
        for _, rust, param in asked: self.add('', f'let mut {param} = {rust};')
        for _, rust in body: self.add('', rust)
        self.add('', f'{gives[1]} }};' if kind else '}')
        self.filled |= {n for n, (_, _, q) in zip(taken, asked) if q in self.filled} | ({to} if kind == 'C:optional' else set())
        if kind: known.append((to, kind)); self.leads[to] = set().union(*(self.roots(n) for n in taken))
        for n in taken:
            if n in self.leads and dict(known).get(n) != 'W': self.leads[n] = set().union(*(self.roots(m) for m in taken))

    def gives(self, known):
        waits = [(n, k) for n, k in known if 'C:' in k and n in self.filled and n not in self.gone]
        way = self.r.choice(['nothing', 'pair', 'pair', 'taken', 'taken', 'view'])
        if way == 'pair': p = self.pair(known, .3); return (p, 'Pair') if p else (None, '')
        if way == 'taken' and waits: name, kind = self.r.choice(waits); return take_from(kind, name, kind[0] == '&'), 'Pair?'
        if way == 'view': w = self.view(known); return (w, self.leaf[1][0]) if w else (None, '')
        return None, ''


def header(leaf, views):
    (kl, rl), (kw, rw), _, _ = LEAVES[leaf]; (kv, rv) = (t.replace('W', w) for t, w in zip(VIEWS[views][0], (kw, rw)))
    kraken = f'''import {{ Deque }} from "std/collections"
struct Hold {{ w: ({kw})? }}
struct Store {{ views: {kv}, data: {kl} }}
struct Pair {{ views: &mut {"(" + kv + ")" if kv.endswith("?") else kv}, data: &mut {kl} }}
trait Place {{
    fn out(&mut self) -> Pair?
    fn pass(&mut self, r: &mut [Pair] from self)
}}
trait Keeper {{
    fn keep(&mut self)
}}
struct Keep {{
    p: Pair?
    n: int
    fn give(&mut self, r: &mut [Pair] from self) {{ if let x = self.p.take() {{ r.push(x) }} }}
}}
struct Bag {{
    l: [Pair]
    fn give(&mut self, r: &mut [Pair] from self) {{ if let x = self.l.pop() {{ r.push(x) }} }}
}}
impl Place for Keep {{
    fn out(&mut self) -> Pair? {{ return self.p.take() }}
    fn pass(&mut self, r: &mut [Pair] from self) {{ if let x = self.p.take() {{ r.push(x) }} }}
}}
impl Place for Bag {{
    fn out(&mut self) -> Pair? {{ return self.l.pop() }}
    fn pass(&mut self, r: &mut [Pair] from self) {{ if let x = self.l.pop() {{ r.push(x) }} }}
}}
fn unload[A: Place](a: &mut A, r: &mut [Pair] from a) {{ if let x = a.out() {{ r.push(x) }} }}
fn passes[A: Place](a: &mut A, r: &mut [Pair] from a) {{ a.pass(r) }}
fn keeps[A: Keeper](a: &mut A) {{ a.keep() }}
enum Slot {{
    Full(p: Pair)
    Empty
}}
fn last(c: &mut [[Pair]]) -> Pair? {{
    let mut l = c.pop() else {{ return none }}
    return l.pop()
}}
fn open(c: &mut [Slot]) -> Pair? {{
    let s = c.pop() else {{ return none }}
    when s {{
        Full(p) {{ return p }}
        Empty {{ return none }}
    }}
}}
'''
    rust = f'''#![allow(warnings)]
use std::collections::{{HashMap, VecDeque}};
fn say<T: std::fmt::Debug>(t: T) -> String {{ format!("{{:?}}", t).replace('"', "") }}
struct Hold<'v> {{ w: Option<{rw}> }}
struct Store<'v> {{ views: {rv}, data: {rl} }}
struct Pair<'p, 'd, 'v> {{ views: &'p mut {rv}, data: &'d mut {rl} }}
struct Keep<'p, 'd, 'v> {{ p: Option<Pair<'p, 'd, 'v>>, n: i64 }}
struct Bag<'p, 'd, 'v> {{ l: Vec<Pair<'p, 'd, 'v>> }}
impl<'p, 'd, 'v> Keep<'p, 'd, 'v> {{ fn out(&mut self) -> Option<Pair<'p, 'd, 'v>> {{ self.p.take() }} }}
impl<'p, 'd, 'v> Bag<'p, 'd, 'v> {{ fn out(&mut self) -> Option<Pair<'p, 'd, 'v>> {{ self.l.pop() }} }}
enum Slot<'p, 'd, 'v> {{ Full(Pair<'p, 'd, 'v>), Empty }}
fn last<'p, 'd, 'v>(c: &mut Vec<Vec<Pair<'p, 'd, 'v>>>) -> Option<Pair<'p, 'd, 'v>> {{ c.pop()?.pop() }}
fn open<'p, 'd, 'v>(c: &mut Vec<Slot<'p, 'd, 'v>>) -> Option<Pair<'p, 'd, 'v>> {{ match c.pop()? {{ Slot::Full(p) => Some(p), Slot::Empty => None }} }}
'''
    return kraken, rust


def indented(lines):
    depth, out = 1, []
    for line in lines:
        if line.startswith('}'): depth -= 1
        out.append('    ' * depth + line)
        if line.endswith('{') : depth += 1
    return '\n'.join(out) + '\n'


def text_of(p):
    kraken = ''.join('\n'.join(f) + '\n' for f in p.functions) + f'fn go_{p.number}(k: int) {{\n' + indented([k for k, _ in p.out if k]) + '}\n'
    rust = f'fn go_{p.number}(k: i64) {{\n' + '\n'.join('    ' + r for _, r in p.out) + '\n}\n'
    return kraken, rust


def file_of(programs, start, which):
    out = start; starts = {}; end = ';' if which else ''; say = 'println!' if which else 'print'
    for p in programs: starts[p.number] = out.count('\n') + 1; out += text_of(p)[which]
    starts[None] = out.count('\n') + 1
    return out + 'fn main() {\n' + ''.join(f'    {say}("@{p.number}"){end}\n    go_{p.number}(1){end}\n' for p in programs) + f'    {say}("@end"){end}\n}}\n', starts


def rustc(f): return subprocess.run(['rustc', '--edition', '2021', '--emit=metadata', '-o', f[:-3] + '.rmeta', f], capture_output=True, text=True)


def rust_errors(f, starts):
    x = rustc(f); found = {}
    for message, line in re.findall(r'^(error.*)\n +--> .*?:(\d+):', x.stderr, re.M):
        found.setdefault([n for n, s in starts.items() if s <= int(line)][-1], []).append(message)
    return found


def fields_apart(text):
    """The Rust program with two variables for each Store. rustc treats a variable as one thing: as long as one field of a Store is used,
    everything that its `views` ever led to stays borrowed. Kraken looks at each field, and so does rustc with this. What needs a whole Store
    doesn't compile any more, so it stays suspect."""
    text = re.sub(r'let mut (s\d+): Store = Store \{ views: (.*?), data: (.*) \};', r'let mut \1_views = \2; let mut \1_data = \3;', text)
    return re.sub(r'\b(s\d+)\.(views|data)\b', r'\1_\2', text)


def polonius(f, text):
    """What the newer borrow checker of rustc says, which looks at the order of the lines. It isn't finished, so it's only a hint for whoever reads the program."""
    x = subprocess.run(['rustc', '-Zpolonius=next', '--edition', '2021', '--emit=metadata', '-o', f + '.rmeta', '-'], input=text, capture_output=True, text=True, env=dict(os.environ, RUSTC_BOOTSTRAP='1'))
    return 'takes it' if x.returncode == 0 else 'refuses it' if re.search(r'^error\[E0', x.stderr, re.M) else 'gave no answer'


def parts(output): return {n: rest.strip() for n, _, rest in (p.partition('\n') for p in output.split('@')[1:])}


def one(kraken, out, seed, at):
    r = random.Random(f'{seed}/{at}'); leaf, views = r.choice(list(LEAVES)), r.choice(list(VIEWS)); start = header(leaf, views)
    n = collections.Counter(all=EACH); bad = []; why = collections.Counter(); name = f'{out}/{at}'
    programs = [Program(r, i + 1, leaf, views) for i in range(EACH)]
    def report(what, p, reason): bad.append(f'{what} {reason}\n' + (start[0] + text_of(p)[0] + '~~~ in Rust\n' + text_of(p)[1] if p else name))
    text, starts = file_of(programs, start[0], 0); wrong, crashed, _ = errors(kraken, write(f'{name}.kr', text), starts)
    text, starts = file_of(programs, start[1], 1); refused = rust_errors(write(f'{name}.rs', text), starts)
    # A borrow error only comes when all types are right, so a type error anywhere would hide them all.
    types = [(p, m) for p, l in refused.items() for m in l if not re.match(r'error\[E0(?:499|50[0-9]|597|716|515|521|381|382|594|596)\]', m) and 'aborting' not in m and 'lifetime may not' not in m]
    if crashed or None in wrong or types: report('NO ANSWER', None, str(crashed or wrong.get(None) or types)[:500]); return n, bad, why
    for p in programs:
        ours, theirs = wrong.get(p.number), refused.get(p.number)
        n['both refuse' if ours and theirs else 'only Kraken refuses' if ours else 'only Rust refuses' if theirs else 'both take'] += 1
        if ours and not theirs: why.update(re.sub(r'`[^`]*`', '`..`', m) for m in ours[:1])
    for some, is_safe in (([p for p in programs if p.number not in wrong and p.number not in refused], True), ([p for p in programs if p.number not in wrong and p.number in refused], False)):
        if not some: continue
        if is_safe:
            text, _ = file_of(some, start[1], 1); rs = write(f'{name}_safe.rs', text); x = subprocess.run(['rustc', '--edition', '2021', '-o', name + '_rust', rs], capture_output=True, text=True)
            if x.returncode: report('NO ANSWER', None, x.stderr[:300]); continue
            want = parts(subprocess.run([name + '_rust'], capture_output=True, text=True, timeout=60).stdout); os.remove(name + '_rust')
            text, _ = file_of(some, start[0], 0); got, problem = build_and_run(kraken, write(f'{name}_safe.kr', text))
            if problem: report('MEMORY', None, f'{name}_safe.kr: {problem}'); continue
            got = parts(got)
            for p in some:
                a, b = (re.sub(r'["\s]', '', x.get(str(p.number), '')) for x in (got, want))
                if a != b: report('OUTPUT', p, f'is {a[:200]}, and in Rust {b[:200]}')
        else:
            for p in some:
                in_rust, _ = file_of([p], start[1], 1); is_taken = rustc(write(f'{name}_{p.number}.rs', fields_apart(in_rust))).returncode == 0
                text, _ = file_of([p], start[0], 0); _, problem = build_and_run(kraken, write(f'{name}_{p.number}.kr', text))
                if is_taken and not problem: n['taken by rustc with the fields apart'] += 1; continue
                n['memory' if problem else 'suspect'] += 1
                report('MEMORY' if problem else 'SUSPECT', p, f'{problem[:160]} / {refused[p.number][0]} / Polonius (unfinished, only a hint) ' + polonius(f'{name}_{p.number}', in_rust))
    return n, bad, why


def main():
    kraken, out, seed, count = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3], int(sys.argv[4]); os.makedirs(out, exist_ok=True)
    n = collections.Counter(); bad = []; why = collections.Counter()
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for at, (some, found, reasons) in enumerate(pool.map(lambda at: one(kraken, out, seed, at), range(count))): n += some; why += reasons; bad += [f'{at} {b}' for b in found]
    for b in bad: print(b)
    if '-v' in sys.argv: print(*(f'{c:6} {m}' for m, c in why.most_common(20)), sep='\n')
    print(dict(n)); print(f'{n["both take"]} of {n["all"]} programs taken by both and run; {len(bad)} programs with a problem')


if __name__ == '__main__': main()
