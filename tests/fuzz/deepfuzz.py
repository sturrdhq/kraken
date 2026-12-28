"""Random programs like those of storefuzz.py, but the data is up to four layers deep behind a field of H, and a `&` leads to it.

    struct H { a: [&[int]], b: Sx[&mut [int]] }
    struct FM { a: &mut [&[int]], b: &Sx[&mut [int]] }
    fn take(x: FM) { x.a.push(&*x.b.v) }
    take(FM(a: &mut h.a, b: &h.b))      // now h.a[0] leads to the data behind the `&mut` in h.b
    *h.b.v = [7, 8, 9]                  // that data is freed
    print(h.a[0])

Each layer is a `&mut`, a struct, a list, a map, an optional or an enum, and at least one is a `&mut`. The `&` in the FM starts after
any of them, and the pointer that is stored leads to what is after the same layer or a later one.

The function that stores it gets the FM itself, or a `&mut` to it, or to something that has the FM in it. The FM is made in place, or by a
function that says which fields it takes the pointers from, or its `&` comes from a function that gets a `&mut`:

    fn conv(b: &mut Sx[&mut [int]]) -> &Sx[&mut [int]] from b { return b }

The function may also get a `&mut` that is itself in a list, a map, a struct or an optional, or that leads into one:

    let w = &mut (*h).b[0]; let q = conv(&mut **w)      // or conv(h.b[0]), or for w in &mut h.b { let q = conv(w); .. }

The place where it is stored may also be behind a `&mut` in a list or a struct, or come out of a function.

In place of an H there can also be two variables of their own, one for each field.

Some make a second FM out of a `&mut` to the first one, use it, and then use the first one again:

    let mut z = FM(..); let mut y = z.again(); y.shut(); z.shut()

Or the FM comes out of a struct that has a `&mut` for both. Then the data changes through that struct, while it still has them.

Each choice gives three programs:
- wrong: like the one above. The compiler has to refuse it.
- before: the same, but the pointer is read before the data changes, and never again. That is safe too. safer.py uses it.
- beside: the same, but `b` of the FM leads into another H. That is safe, so the compiler has to accept it, and it has to print the
  right value. The compiler is stricter than it has to be, and `is_sure` says which ones it has to accept.

Usage: deepfuzz.py <kraken> <out> <seed> <count> [-v], with 40 choices for each of `count`. `-v` shows why safe programs were refused."""
import collections, concurrent.futures as cf, os, random, re, sys
from storefuzz import build_and_run, errors, write
from jobs import JOBS

CHOICES = 40
SHARED = '''struct Sx[T] { v: T }
struct Sy[T] { n: int, v: T, w: str }
enum Ex[T] {
    Has(v: T)
    Nil
}
struct So[T] { v: [T], own: [[int]] }
fn into[T](a: &mut T) -> &mut T from a { return a }
fn gives[T](f: &mut fn() -> &mut T) -> &mut T { return f() }
'''
# A layer: its type, its value, and the way from a pointer P to a pointer to what is in it. REF is `&` or `&mut `, and OUT leaves the function.
LAYERS = {
    'mut': ('&mut ({})', None, 'REF**P'),
    'struct': ('Sx[{}]', 'Sx(v: {})', 'REFP.v'),
    'second': ('Sy[{}]', 'Sy(n: 1, v: {}, w: str("w"))', 'REFP.v'),
    'list': ('[{}]', '[{}]', 'REF(*P)[0]'),
    'map': ('[int: {}]', '[1: {}]', 'REF(*P)[1]'),
    'optional': ('({})?', '{}', '(REF*P) else { OUT }'),
    'enum': ('Ex[{}]', 'Ex.Has({})', 'when REF*P { Has(v) { v } Nil { OUT } }'),
}
LEAVES = {'optional', 'enum'}
# Where it is stored: the type (V is the type of the pointer), the first value, the store of NEW through a pointer A, and what gives the pointer back.
STORES = {
    'push': ('[V]', '[]', 'A.push(NEW)', 'A[0]'),
    'insert': ('[V]', '[]', 'A.insert(0, NEW)', 'A[0]'),
    'item': ('[V]', '[FIRST]', 'A[0] = NEW', 'A[0]'),
    'map': ('[int: V]', '[:]', 'A[3] = NEW', 'A[3]'),
    'optional': ('(V)?', 'none', '*A = NEW', 'A else { return }'),
    'field': ('Sx[(V)?]', 'Sx(v: none)', 'A.v = NEW', 'A.v else { return }'),
    # It also has data of its own, of the type that the pointer leads to.
    'beside its own': ('So[V]', 'So(v: [], own: [[0]])', 'A.v.push(NEW)', 'A.v[0]'),
}
# What stores it: the functions for it, and the use of them for the FM X. BODY stores it, with the pointers PA and PB.
RUN = 'fn run(f: &mut fn()) { f() }\n'   # only a closure that is used during a call can change something outside
TAKE = 'fn take(x: FM) { let a = x.a; let p = x.b; BODY }\n'
USES = {
    'function': (TAKE, 'take(X)'),
    'function value': (TAKE, 'let f: fn(FM) = take; f(X)'),
    'through two': (TAKE + 'fn outer(x: FM) { let y = x; take(y) }\n', 'outer(X)'),
    'generic': (TAKE + 'fn pass[T](x: T, f: fn(T)) { f(x) }\n', 'pass(X, take)'),
    'same': (TAKE + 'fn same[T](x: T) -> T from x { return x }\n', 'take(same(X))'),
    'list': (TAKE + 'fn all(xs: [FM]) { let mut ys = xs; let y = ys.pop() else { return }; take(y) }\n', 'all([X])'),
    'optional': (TAKE + 'fn may(x: FM?) { let y = x else { return }; take(y) }\n', 'may(X)'),
    'method': ('', 'X.shut()'),
    'close': ('', 'if true { let y = X }'),
    'closure': (TAKE, 'let f = |x: FM| take(x); f(X)'),
    'closure that gets it': (TAKE + 'fn give[T](x: T, f: &mut fn(T)) { f(x) }\n', 'give(X, |x| take(x))'),
    'two parameters': ('fn two(a: TA from p, p: TB) { BODY }\n', 'two(QA, QB)'),
}
# The same with a `&mut` to the FM, or to what has it in it.
TAKE_MUT = 'fn take(x: &mut FM) { let a = &mut *x.a; let p = x.b; BODY }\n'
BY_MUT = {
    'loop': (TAKE_MUT, 'let mut zs = [X]; for z in &mut zs { take(z) }'),
    'pointer': (TAKE_MUT, 'let mut z = X; take(&mut z)'),
    'pointer through two': (TAKE_MUT + 'fn outer(x: &mut FM) { take(x) }\n', 'let mut z = X; outer(&mut z)'),
    'pointer, same': (TAKE_MUT + 'fn same(x: &mut FM) -> &mut FM from x { return x }\n', 'let mut z = X; take(same(&mut z))'),
    'pointer, generic': (TAKE_MUT + 'fn pass[T](x: &mut T, f: fn(&mut T)) { f(x) }\n', 'let mut z = X; pass(&mut z, take)'),
    'pointer to a field': (TAKE_MUT, 'let mut z = Sx(v: X); take(&mut z.v)'),
    'pointer to an item': (TAKE_MUT, 'let mut z = [1: X]; take(&mut z[1])'),
    'pointer to a struct': ('fn take(y: &mut (Sx[FM])) { let a = &mut *y.v.a; let p = y.v.b; BODY }\n', 'let mut z = Sx(v: X); take(&mut z)'),
    'pointer to a list': ('fn take(y: &mut [FM]) { for x in y { let a = &mut *x.a; let p = x.b; BODY } }\n', 'let mut z = [X]; take(&mut z)'),
    'pointer to an optional': ('fn take(y: &mut (FM?)) { let x = (&mut *y) else { return }; let a = &mut *x.a; let p = x.b; BODY }\n', 'let mut z: FM? = X; take(&mut z)'),
    'helper': ('fn see(x: &mut FM) -> V from x.b { let p = x.b; WAY; return NEW }\nfn take(x: &mut FM) { let k = see(x); let a = &mut *x.a; STORE }\n',
               'let mut z = X; take(&mut z)'),
    'method by &mut': ('', 'let mut z = X; z.shut()'),
    'method of a trait': ('trait Out { fn shut(&mut self) }\nimpl Out for FM { fn shut(&mut self) { let a = &mut *self.a; let p = self.b; BODY } }\n', 'let mut z = X; z.shut()'),
    'closure that has it': (TAKE_MUT + RUN, 'let mut z = X; run(|| take(&mut z))'),
    'closure in a function': (TAKE_MUT + 'fn give[T](x: T, f: &mut fn(T)) { f(x) }\n', 'let mut z = X; give(&mut z, |x| take(x))'),
    'closure that gets a pointer': (TAKE_MUT, 'let mut z = X; let f = |x: &mut FM| take(x); f(&mut z)'),
    'closure gives it': (TAKE_MUT + 'fn give(f: &mut fn() -> FM) -> FM { return f() }\n', 'let mut z = give(|| X); take(&mut z)'),
    'made again': ('', 'let mut z = X; let mut y = z.again(); y.shut(); z.shut()'),
    'made again twice': ('', 'let mut z = X; for _ in 0..2 { let mut y = z.again(); y.shut(); let mut w = y.again(); w.shut(); y.shut() }; z.shut()'),
    'made again by a function': (TAKE_MUT + 'fn again(z: &mut FM) -> FM from z { return FM(a: &mut *z.a, b: z.bMORE) }\n',
                                 'let mut z = X; let mut y = again(&mut z); take(&mut y); take(&mut z)'),
}
USES.update(BY_MUT)
# The same, but a function only finds the pointer, and the store comes after the call.
VIEWS = {
    'view': ('fn view(p: TB) -> V from p { WAY; return NEW }\n', 'let k = view(QB); let a = QA; STORE'),
    'view, and a closure stores it': ('fn view(p: TB) -> V from p { WAY; return NEW }\n' + RUN, 'let k = view(QB); let a = QA; run(|| { STORE })'),
    'view for a closure': ('fn view(p: TB) -> V from p { WAY; return NEW }\nfn give[T](x: T, f: &mut fn(T)) { f(x) }\n', 'let a = QA; give(view(QB), |k| { STORE })'),
    'view in a closure': ('fn view(p: TB) -> V from p { WAY; return NEW }\n', 'let f = |p: TB| view(p); let k = f(QB); let a = QA; STORE'),
    'view of a method': ('struct R {\n    p: TB\n    fn see(self) -> V from self { let p = self.p; WAY; return NEW }\n}\n', 'let k = R(p: QB).see(); let a = QA; STORE'),
    'view that fails': ('struct Out { v: V }\nfn view(p: TB) -> Out from p fails int { WAY; return Out(v: NEW) }\n',
                        'let y = view(QB) else { return }; let k = y.v; let a = QA; STORE'),
    'view in a list': ('fn fill(t: &mut [V] from p, p: TB) { WAY; t.push(NEW) }\n',
                       'let mut t: [V] = []; fill(&mut t, QB); let k = t.pop() else { return }; let a = QA; STORE'),
}
# Where the H is: the type of it, its value for the H called NEW, and the way to it.
PLACES = {
    'variable': ('H', 'NEW', '&mut hs'),
    'here': ('H', 'NEW', '&mut hs'),   # all of it is in one function
    'list': ('[H]', '[NEW]', '&mut hs[0]'),
    'map': ('[int: H]', '[5: NEW]', '&mut hs[5]'),
    'optional': ('H?', 'NEW', '(&mut hs) else { return }'),
    'enum': ('Ex[H]', 'Ex.Has(NEW)', 'when &mut hs { Has(v) { v } Nil { return } }'),
    'pointer': ('W', 'W(h: &mut h0)', '&mut *hs.h'),
    'deep pointer': ('W', 'W(h: Sx(v: &mut h0))', '&mut *hs.h.v'),
    'two variables': ('', '', ''),   # no H at all: `ha` and `hb`
}
# How the function that makes the `&` out of a `&mut` does it. BEFORE is what it gets, AFTER what it gives, STEPS and LAST go from `b` to it.
CONVS = {
    'function': ('fn conv(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\n', 'let q = conv(GIVEN)LEAVE'),
    'two functions': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\nfn conv(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { return see0(b) }\n',
                      'let q = conv(GIVEN)LEAVE'),
    'gives a &mut': ('fn conv(b: &mut (BEFORE)) -> (&mut (AFTER))MAYBE from b { STEPS_MUT; return LAST }\n', 'let q0 = conv(GIVEN)LEAVE; let q = &*q0'),
    'method': ('struct See {\n    p: &mut (BEFORE)\n    fn see0(&mut self) -> (&(AFTER))MAYBE from self { let b = &*self.p; STEPS; return LAST }\n}\n',
               'let mut s = See(p: GIVEN); let q = s.see0()LEAVE'),
    'method that ends it': ('struct See {\n    p: &mut (BEFORE)\n    fn see0(self) -> (&(AFTER))MAYBE from self { let b = self.p; STEPS; return LAST }\n}\n',
                            'let q = See(p: GIVEN).see0()LEAVE'),
    'in a struct': ('struct Got { v: &(AFTER) }\nfn conv(b: &mut (BEFORE)) -> GotMAYBE from b { STEPS; return Got(v: LAST) }\n', 'let g = conv(GIVEN)LEAVE; let q = g.v'),
    'in a list': ('fn conv(b: &mut (BEFORE)) -> [&(AFTER)]MAYBE from b { STEPS; return [LAST] }\n', 'let g = conv(GIVEN)LEAVE; let q = g[0]'),
    # A closure gives the `&mut`, or a `&` that a function made out of it, or makes the `&` itself. Some are stored.
    'closure gives it': ('fn conv(f: &mut fn() -> &mut (BEFORE)) -> (&(AFTER))MAYBE { let b = f(); STEPS; return LAST }\n', 'let q = conv(|| GIVEN)LEAVE'),
    'closure gives it, two functions': ('fn see0(f: &mut fn() -> &mut (BEFORE)) -> (&(AFTER))MAYBE { let b = f(); STEPS; return LAST }\nfn conv(f: &mut fn() -> &mut (BEFORE)) -> (&(AFTER))MAYBE { return see0(f) }\n',
                                        'let q = conv(|| GIVEN)LEAVE'),
    'closure gives a &': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\nfn conv[T](f: &mut fn() -> T) -> T { return f() }\n', 'let q = conv(|| see0(GIVEN))LEAVE'),
    'closure turns it': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\nfn conv(b: &mut (BEFORE), f: &fn(&mut (BEFORE)) -> (&(AFTER))MAYBE) -> (&(AFTER))MAYBE { return f(b) }\n', 'let q = conv(GIVEN, |b| see0(b))LEAVE'),
    'closure in a variable': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\n', 'let f = |b: &mut (BEFORE)| see0(b); let q = f(GIVEN)LEAVE'),
    'function in a variable': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\n', 'let f: fn(&mut (BEFORE)) -> (&(AFTER))MAYBE = see0; let q = f(GIVEN)LEAVE'),
    'functions in a list': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\n', 'let fs: [fn(&mut (BEFORE)) -> (&(AFTER))MAYBE] = [see0]; let q = fs[0](GIVEN)LEAVE'),
    'closure in a field': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\nstruct See { f: fn(&mut (BEFORE)) -> (&(AFTER))MAYBE }\n', 'let s = See(f: |b| see0(b)); let q = s.f(GIVEN)LEAVE'),
    'closure in a field, method': ('fn see0(b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST }\nstruct See {\n    f: fn(&mut (BEFORE)) -> (&(AFTER))MAYBE\n    fn run(&self, b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { return self.f(b) }\n}\n',
                                   'let s = See(f: |b| see0(b)); let q = s.run(GIVEN)LEAVE'),
    'closure for a method': ('struct See {\n    n: int\n    fn run(&self, f: &mut fn() -> &mut (BEFORE)) -> (&(AFTER))MAYBE from f { let b = f(); STEPS; return LAST }\n}\n',
                             'let s = See(n: 1); let q = s.run(|| GIVEN)LEAVE'),
    'trait': ('struct See { p: &mut (BEFORE) }\ntrait Got { fn see0(&mut self) -> (&(AFTER))MAYBE from self }\nimpl Got for See { fn see0(&mut self) -> (&(AFTER))MAYBE from self { let b = &*self.p; STEPS; return LAST } }\n'
              'fn conv[T: Got](t: &mut T) -> (&(AFTER))MAYBE from t { return t.see0() }\n', 'let mut s = See(p: GIVEN); let q = conv(&mut s)LEAVE'),
    'trait with a parameter': ('struct See { n: int }\ntrait Got { fn see0(&self, b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b }\nimpl Got for See { fn see0(&self, b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { STEPS; return LAST } }\n'
                               'fn conv[T: Got](t: &T, b: &mut (BEFORE)) -> (&(AFTER))MAYBE from b { return t.see0(b) }\n', 'let s = See(n: 1); let q = conv(&s, GIVEN)LEAVE'),
    'trait with a closure': ('struct See { n: int }\ntrait Got { fn see0(&self, f: &mut fn() -> &mut (BEFORE)) -> (&(AFTER))MAYBE from f }\nimpl Got for See { fn see0(&self, f: &mut fn() -> &mut (BEFORE)) -> (&(AFTER))MAYBE from f { let b = f(); STEPS; return LAST } }\n'
                             'fn conv[T: Got](t: &T, f: &mut fn() -> &mut (BEFORE)) -> (&(AFTER))MAYBE from f { return t.see0(f) }\n', 'let s = See(n: 1); let q = conv(&s, || GIVEN)LEAVE'),
    'closure gives a struct': ('struct See { p: &mut (BEFORE) }\nfn conv(f: &mut fn() -> See) -> See { return f() }\nfn see0(s: See) -> (&(AFTER))MAYBE from s { let b = s.p; STEPS; return LAST }\n',
                               'let q = see0(conv(|| See(p: GIVEN)))LEAVE'),
    'generic': ('fn conv[T](b: &mut T) -> &T from b { return b }\n', 'let q = conv(GIVEN)'),   # only if there is nothing to go through
}
PLACE = {'mut': '(*P)', 'struct': 'P.v', 'second': 'P.v', 'list': 'P[0]', 'map': 'P[1]'}   # the way through a layer without a pointer to it
# The way to the place where it is stored, HA.
TARGETS = {
    'itself': ('', '&mut HA'),
    'function': ('', 'into(&mut HA)'),
    'in a list': ('let mut to = [&mut HA]', '&mut *to[0]'),
    'closure': ('', 'gives(|| &mut HA)'),
    'in a list, function': ('let mut to = [&mut HA]', 'into(to[0])'),
    'in a map': ('let mut to = [1: &mut HA]', '&mut *to[1]'),
    'in a struct': ('let mut to = Sx(v: &mut HA)', 'into(&mut *to.v)'),
}
NAMES = re.compile(r'\b(FM|FG|H|W|R|Out|See|see0|Got|make|conv|again|take|outer|all|may|two|view|see|fill|pass|same|put|go|run|give|each)\b')


def pick(r):
    """The choices for a wrong program and the safe one beside it."""
    n = r.choice([1, 2, 2, 3, 3, 3, 4]); layers = r.choices(list(LAYERS), [4, 1, 1, 1, 1, 1, 1], k=n)
    if 'mut' not in layers: layers[r.randrange(n)] = 'mut'
    for i in range(n - 1):   # `else` on a pointer in an optional gives the pointer itself, so there would be no such layer
        if layers[i] == 'optional' and layers[i + 1] in ('mut', 'optional'): layers[i] = r.choice(['struct', 'list', 'map', 'enum'])
    c = {'layers': layers, 'lent': r.randint(0, n)}   # the `&` in the FM leads to what is after this many layers
    c['kept'] = r.choice([n, n, n, r.randint(c['lent'], n)])   # and the pointer that is stored to what is after this many
    c['one int'] = c['kept'] == n and r.random() < 0.25
    c['store'] = r.choice([s for s in STORES if s != 'item' or c['kept'] == n])
    leaves = LEAVES & {*layers[c['lent']:c['kept']]}
    c['use'] = r.choice(['function', *(u for u in USES if u != 'helper' or not leaves), *([] if leaves else VIEWS)])
    if 'again' in c['use'] and r.random() < 0.5: c['store'] = 'beside its own'
    c['third'] = r.choices(['', 'first &mut', 'last &mut', 'first &', 'last &'], [8, 1, 1, 1, 1])[0]   # a field that also leads into the H
    # The FM is made where it is used, or in a function that says which fields it takes the pointers from, or takes them from all of the H.
    # Or a function makes a `&` out of a `&mut`, and the FM gets that. Or a struct with two `&mut` gives the FM back.
    c['make'] = r.choices(['here', 'variable', 'fields', 'all', 'changed', 'looked'], [2, 2, 3, 1, 3, 2 * ('X' in {**USES, **VIEWS}[c['use']][1])])[0]
    # The caller goes through so many layers itself, and gives the function what it finds there.
    c['through'] = r.choice([0, 0, c['lent'], c['lent'], r.randint(0, c['lent'])]); c['given'] = r.choice(['pointer', 'again', 'place', 'itself', 'loop'])
    c['target'] = r.choice(['itself', 'itself', 'itself', *TARGETS])
    c['conv'] = r.choice(['function', 'function', *(k for k in CONVS if k != 'generic' or c['through'] == c['lent'])])
    if c['given'] == 'itself' and (c['make'] == 'looked' or c['make'] == 'changed' and ('See(p' in CONVS[c['conv']][1] or '|| GIVEN' in CONVS[c['conv']][1])): c['given'] = 'place'   # a struct can't take it out of there
    c['place'] = r.choices(list(PLACES), [2, 4, 2, 2, 2, 2, 1, 1, 4])[0]
    if c['use'] == 'closure gives it': c['make'] = r.choice(['here', 'changed', 'changed'])
    if c['place'] == 'two variables' or c['make'] == 'looked': c['third'] = ''
    return c


def type_of(layers, data='[int]'):
    for l in reversed(layers): data = LAYERS[l][0].format(data)
    return data
def value_of(layers, k, name, lines):
    """A value with the list [k, k + 1, k + 2] behind `layers`. What is behind a `&mut` gets a variable."""
    v = f'[{k}, {k + 1}, {k + 2}]'
    for n, l in reversed(list(enumerate(layers))):
        if l == 'mut': lines.append(f'let mut {name}{n}: {type_of(layers[n + 1:])} = {v}'); v = f'&mut {name}{n}'
        else: v = LAYERS[l][1].format(v)
    return v
def way(layers, p, name, ref='&', out='return'):
    """The lines that go from the pointer `p` through `layers`, and the last pointer."""
    lines = []
    for n, l in enumerate(layers): lines.append(f'let {name}{n} = ' + LAYERS[l][2].replace('REF', ref).replace('OUT', out).replace('P', p)); p = f'{name}{n}'
    return lines, p


def given(layers, how, start):
    """The lines that go from `start` through `layers`, and a `&mut` to what is after them. A line that ends in `{` starts a loop."""
    if how == 'loop' and {'list', 'map'} & {*layers}:
        n = min(layers.index(l) for l in ('list', 'map') if l in layers); lines, last = way(layers[:n], 'w', 'w', ref='&mut ')
        more, p = way(layers[n + 1:], 'v', 'v', ref='&mut ')
        return [f'let w = &mut {start}', *lines, f'for {"_, " * (layers[n] == "map")}v in &mut *{last} {{', *more], p
    if how in ('place', 'itself') and not LEAVES & {*layers}:
        # A `&mut` that is in there can also be given as it is, without a `&mut` before it.
        if how == 'itself' and layers[-1:] == ['mut']: layers, ref = layers[:-1], ''
        else: ref = '&mut '
        for l in layers: start = PLACE[l].replace('P', start)
        return [], ref + start
    lines, last = way(layers, 'w', 'w', ref='&mut ')
    return [f'let w = &mut {start}', *lines], last if how in ('pointer', 'itself', 'loop') else f'&mut *{last}'


def program(c, kind, i):
    """The text of one program, without what all of them share, and what it has to print."""
    layers, lent, kept = c['layers'], c['lent'], c['kept']; whole = type_of(layers); beside = kind == 'beside'
    V = '&int' if c['one int'] else f'&({type_of(layers[kept:])})'; at, first, put, get = STORES[c['store']]; at = at.replace('V', V)
    TA, TB = f'&mut ({at})', f'&({type_of(layers[lent:])})'
    # From `p`, what the FM has, to the pointer that is stored in `a`.
    steps, last = way(layers[lent:kept], 'p', 's'); new = f'&(*{last})[1]' if c['one int'] else last; steps = '; '.join(steps); steps += '; ' * bool(steps)
    body = steps + put.replace('A', 'a').replace('NEW', new)
    third = c['third'].split() if c['use'] in USES and c['use'] != 'two parameters' else []; T3 = f'    c: {third[1]} ({whole})\n' if third else ''
    one_more = f', c: {"&mut *" * (third[1] == "&mut")}Z.c' if third else ''   # for the FM that is made out of another one, Z
    by_mut = c['use'] in ('method by &mut', 'made again', 'made again twice')
    in_fm = '    fn shut(&mut self)' if by_mut else {'method': '    fn shut(self)', 'close': '    auto fn close(self)'}.get(c['use'], '')
    if in_fm: in_fm += f' {{ let a = &mut *self.a; let p = {"&*self.b" if lent < len(layers) and not by_mut else "self.b"}; {body} }}\n'
    if by_mut and c['use'] != 'method by &mut': in_fm += f'    fn again(&mut self) -> FM from self {{ return FM(a: &mut *self.a, b: self.b{one_more.replace("Z", "self")}) }}\n'
    S = 'struct FM {\n' + T3 * (third[:1] == ['first']) + f'    a: {TA}\n    b: {TB}\n' + T3 * (third[:1] == ['last']) + in_fm + '}\n'
    S += f'struct H {{\n    a: {at}\n    b: {whole}\n' + f'    c: {whole}\n' * bool(third) + '}\n'
    if 'pointer' in c['place']: S += f'struct W {{ h: {"&mut H" if c["place"] == "pointer" else "Sx[&mut H]"} }}\n'
    text, use = ({**USES, **VIEWS}[c['use']][k].replace('STORE', put.replace('A', 'a').replace('NEW', 'k')) for k in (0, 1))
    S += text.replace('BODY', body).replace('MORE', one_more.replace('Z', 'z')).replace('WAY; ', steps).replace('NEW', new).replace('TA', TA).replace('TB', TB).replace('-> V', f'-> {V}').replace('v: V', f'v: {V}').replace('[V]', f'[{V}]')
    use = use.replace('TB', TB)
    # `made` are the lines that make the FM and use it, from the pointer `h` to the H, and `o` to the other one.
    # With two variables these are `ha` and `hb`, and `ob` is the other one.
    apart = c['place'] == 'two variables'; ha, hb = ('ha', 'ob' if beside else 'hb') if apart else ('h.a', 'o.b' if beside else 'h.b')
    b, own, value = f'let b = &{hb}', ', o' if beside else '', f'FM(a: &mut {ha}, b: Q{f", c: {third[1]} h.c" if third else ""})'
    to, target = (t.replace('HA', ha) for t in TARGETS['itself' if not apart and c['make'] in ('fields', 'all') and 'X' in use else c['target']]); to = [to] * bool(to)
    value = value.replace(f'&mut {ha}', target)
    leaves = LEAVES & {*layers[:lent]}; maybe, leave = ('?', ' else { return }') if leaves else ('', ''); mut = 'mut ' * (c['make'] in ('changed', 'looked'))
    through = c['through']; inside = LEAVES & {*layers[through:lent]}; maybe_in, leave_in = ('?', ' else { return }') if inside else ('', '')
    if c['make'] == 'looked':
        # The data changes and the pointer is read while the struct with the two `&mut` is still there.
        steps, g = given(layers[:through], c['given'], hb); there, q = way(layers[through:lent], 'b', 'm', out='return none' if inside else 'return'); there = ''.join(l + '; ' for l in there)
        S += f'struct FG {{\n    a: {TA}\n    b: &mut ({type_of(layers[through:])})\n    fn look(&mut self) -> FM{maybe_in} from self {{ let b = &*self.b; {there}return FM(a: &mut *self.a, b: {q}) }}\n}}\n'
        end, q = way(layers if beside else layers[through:], 'c', 'c', ref='&mut '); found, k = way(layers[kept:], 'k', 'k')
        change, read = [f'let c = &mut {("hb" if apart else "h.b") if beside else "*g.b"}', *end, f'*{q} = [7, 8, 9]'], ['let k = ' + get.replace('A', '(*g.a)'), *found, f'print({k})']
        made = [*to, *steps, f'let mut g = FG(a: {target}, b: {g})', f'if true {{ let x = g.look(){leave_in}; {use.replace("X", "x")} }}', *(read + change if kind == 'before' else change + read)]
    elif c['make'] == 'changed' or apart and c['make'] in ('fields', 'all') and 'X' in use:
        steps, g = given(layers[:through], c['given'], hb); there, q = way(layers[through:lent], 'b', 'm', out='return none' if inside else 'return'); there = ''.join(l + '; ' for l in there)
        if c['make'] == 'changed':
            if '|| ' in CONVS[c['conv']][1] and g.isidentifier(): g = f'&mut *{g}'   # a closure can't give a variable away
            by_mut, _ = way(layers[through:lent], 'b', 'm', ref='&mut ', out='return none' if inside else 'return'); by_mut = ''.join(l + '; ' for l in by_mut)
            text, call = (t.replace('BEFORE', type_of(layers[through:])).replace('AFTER', type_of(layers[lent:])).replace('STEPS_MUT; ', by_mut).replace('STEPS; ', there).replace('LAST', q)
                          .replace('GIVEN', g).replace('LEAVE', leave_in).replace('MAYBE', maybe_in) for t in CONVS[c['conv']])
            S += text; value = value.replace('Q', 'q'); q = 'q'; made = [*to, *steps, *call.split('; ')]
            if 'X' in use and '|| X' not in use: made.append(f'let x = {value}'); value = 'x'
            made.append(use.replace('X', value).replace('QA', target).replace('QB', q).replace('[V]', f'[{V}]'))
        else:
            S += f'fn make(a: {TA}, b: &mut ({type_of(layers[through:])})) -> FM{maybe_in} from a, b {{ {there}return FM(a: a, b: {q}) }}\n'
            made = [*to, *steps, f'let x = make({target}, {g}){leave_in}', use.replace('X', 'x')]
    elif c['make'] in ('fields', 'all') and 'X' in use:
        there, q = way(layers[:lent], 'b', 'm', out='return none' if leaves else 'return')
        fields = ('h' if third or c['make'] == 'all' else 'h.a') + own if beside else 'h' if third or c['make'] == 'all' else 'h.a, h.b'
        S += f'fn make(h: &mut H{", o: &H" if beside else ""}) -> FM{maybe} from {fields} {{ {"; ".join([b, *there])}; return {value.replace("Q", q)} }}\n'
        made = [f'let x = make(h{own}){leave}', use.replace('X', 'x')]
    else:
        there, q = way(layers[:lent], 'b', 'm'); value = value.replace('Q', q); made = [*to, b, *there]
        if c['make'] != 'here' and 'X' in use: made.append(f'let x = {value}'); value = 'x'
        made.append(use.replace('X', value).replace('QA', target).replace('QB', q).replace('[V]', f'[{V}]'))
    # The loops end after all of it.
    made = ['; '.join(made).replace('{; ', '{ ') + ' }' * sum(m.endswith('{') for m in made)]
    HS, hs, to_h = PLACES[c['place']]; lines = ['let first = [0, 0, 0]'] * ('FIRST' in first); first = first.replace('FIRST', '&first[0]' if c['one int'] else '&first')
    more = lambda k, name: f', c: {value_of(layers, k, name, lines)}' if third else ''
    far = '' if apart else f'H(a: {first}, b: {value_of(layers, 1, "far", lines)}{more(14, "thi")})'
    if beside and not apart: lines.append(f'let {mut}ot = H(a: {first}, b: {value_of(layers, 4, "oth", lines)}{more(24, "fou")})')
    if 'pointer' in c['place']: lines.append(f'let mut h0 = {far}')
    if not apart: lines.append(f'let mut hs: {HS} = {hs.replace("NEW", far)}')
    if apart:
        lines += [f'let mut ha: {at} = {first}', f'let mut hb: {whole} = {value_of(layers, 1, "far", lines)}']
        if beside: lines.append(f'let mut ob: {whole} = {value_of(layers, 4, "oth", lines)}')
        lines.append('if true { ' + '; '.join(made) + ' }')
    elif c['place'] == 'here': lines.append('if true { ' + '; '.join(['let h = &mut hs', *[f'let o = &{mut}ot'] * beside, *made]) + ' }')
    elif 'pointer' in c['place']:
        S += f'fn put(w: &mut W{f" from o, o: &{mut}H" if beside else ""}) {{ {"; ".join(["let h = " + to_h.replace("hs", "w"), *made])} }}\n'
        lines.append(f'put(&mut hs{f", &{mut}ot" if beside else ""})')
    else:
        S += f'fn put(h: &mut H{f" from o, o: &{mut}H" if beside else ""}) {{ {"; ".join(made)} }}\n'
        lines += [f'let h1 = {to_h}', f'put(h1{f", &{mut}ot" if beside else ""})']
    # Now the data gets a new value, and then the stored pointer is read.
    if c['make'] == 'looked':
        S += 'fn go() {\n    ' + '\n    '.join(lines) + '\n}\n'
        return NAMES.sub(rf'\1_{i}', S), ('2' if c['one int'] else '[1, 2, 3]') if kind == 'before' else '5' if c['one int'] else '[4, 5, 6]'
    there, q = way(layers, 'c', 'c', ref='&mut '); changed = [*there, f'*{q} = [7, 8, 9]']
    if apart: change, read = ['let c = &mut hb', *changed], ['let k = ' + get.replace('A', 'ha')]
    else: change, read = [f'let h2 = {to_h}', 'let c = &mut h2.b', *changed], [f'let h3 = {to_h}', 'let k = ' + get.replace('A', 'h3.a')]
    there, q = way(layers[kept:], 'k', 'k'); read += [*there, f'print({q})']; lines += read + change if kind == 'before' else change + read
    S += 'fn go() {\n    ' + '\n    '.join(lines) + '\n}\n'
    return NAMES.sub(rf'\1_{i}', S), ('2' if c['one int'] else '[1, 2, 3]') if kind == 'before' else '5' if c['one int'] else '[4, 5, 6]'


def is_sure(c):
    """Does the compiler have to accept the program beside it? It is stricter than it has to be for the others, and may accept them later."""
    if c['target'] == 'closure' or c['use'] == 'closure gives it': return False   # it doesn't know where a closure takes something from
    if c['use'] == 'view for a closure': return False   # what a closure gets can never be stored outside
    if c['given'] == 'loop' and c['through']: return False   # it refuses some loops over a map
    if c['make'] == 'changed' and c['conv'] not in ('function', 'two functions', 'generic'): return False
    if c['use'] in VIEWS or c['use'] == 'two parameters': return True   # these say in their first line which pointer is stored
    # For the others, the FM is all that the compiler knows. It refuses more if a pointer in there could lead to an H in some other way.
    # That is also so if the `&` in there was made out of a `&mut`.
    if c['third'] or c['make'] in ('all', 'changed', 'looked') or 'pointer' in c['place']: return False
    # A `&` to something with a `&mut` in it: after the call that stores something, the new FM could have kept a `&` to the old one.
    if 'made again' in c['use'] and 'mut' in c['layers'][c['lent']:]: return False
    # The pointer could also lead to the data that the H itself has beside its pointers.
    if c['store'] == 'beside its own' and (c['make'] == 'fields' or c['use'] == 'pointer to a list'): return False
    return c['use'] in ('function', 'function value', *BY_MUT) and not (c['one int'] and c['store'] == 'map')   # an `&int` could lead to a key


def all_of(D, name, programs):
    """One file with many programs. Gives its name, and the lines where each of them starts."""
    out = SHARED; starts = {}
    for i, text in programs.items(): starts[i] = out.count('\n') + 1; out += text
    return write(f'{D}/{name}.kr', out + 'fn main() {\n' + ''.join(f'    print("@{i}")\n    go_{i}()\n' for i in programs) + '    print("@end")\n}\n'), starts


def one(K, D, seed):
    r = random.Random(seed); cs = [pick(r) for _ in range(CHOICES)]; bad = []; n = collections.Counter(); why = []
    all_ = {i: program(c, 'beside', i) for i, c in enumerate(cs)}; left = dict(all_); n['safe'] = len(all_)
    while left:
        f, starts = all_of(D, f'{seed}_beside', {i: t for i, (t, _) in left.items()}); found, wrong, ok = errors(K, f, starts)
        if wrong or ok: break
        if not any(i in left for i in found): wrong = 'REFUSED without an error in one of the programs'; break
        for i in found:
            if i not in left: continue
            left.pop(i); why.append((cs[i], found[i][0], is_sure(cs[i])))
            if is_sure(cs[i]): g, _ = all_of(D, f'{seed}_beside_{i}', {i: all_[i][0]}); bad.append(f'{seed} REFUSED a safe program, {g}: {found[i][0]}')
    n['good'] = len(left)
    if wrong: bad.append(f'{seed} {wrong}')
    elif left:
        out, wrong = build_and_run(K, f); parts = dict(p.split('\n', 1) for p in out.split('@')[1:] if '\n' in p)
        if wrong: bad.append(f'{seed} {wrong} in {f}')
        elif 'end' not in parts: bad.append(f'{seed} NOTHING PRINTED at the end of {f}')
        else: bad += [f'{seed} WRONG answer in {i} of {f}: {parts.get(str(i), "")[:80]!r}, not {want!r}' for i, (_, want) in left.items() if parts.get(str(i)) != want + '\n']
    # Each of the wrong ones needs an error of its own. One without can be hidden by another error, so it is checked again by itself.
    all_ = {i: program(c, 'wrong', i)[0] for i, c in enumerate(cs)}; f, starts = all_of(D, f'{seed}_wrong', all_); found, wrong, _ = errors(K, f, starts)
    if wrong: bad.append(f'{seed} {wrong}')
    for i, text in all_.items():
        if i in found or wrong: n['wrong'] += i in left; continue
        g, starts = all_of(D, f'{seed}_wrong_{i}', {i: text}); again, crash, ok = errors(K, g, starts)
        if ok: out, end = build_and_run(K, g); bad.append(f'{seed} ACCEPTED a wrong program, {g}: ' + (end or 'it prints ' + repr(out[:80])))
        elif crash: bad.append(f'{seed} {crash}')
        else: os.remove(g); n['wrong'] += i in left
    return n, bad, why


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT)))
    n = sum((x for x, _, _ in results), collections.Counter()); bad = [b for _, bs, _ in results for b in bs]
    for b in bad: print(b)
    if '-v' in sys.argv:
        for c, e, sure in (w for _, _, ws in results for w in ws): print('refused', 'SURE' if sure else 'known', re.sub(r'`[^`]*`', '_', e)[:90], c)
    print(f'{n["good"]} of {n["safe"]} safe programs accepted, and {n["wrong"]} wrong ones refused where the same program with another variable is fine; {len(bad)} programs with a problem')
