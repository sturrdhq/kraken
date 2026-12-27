"""Random programs with a new value that holds a borrow, in any place where a value can stand. A pointer is read out of it, and somewhere
on the way what it was borrowed from is changed.

    let mut a = str("one")
    when &made(&a) {        // a new value without a name, and `p` leads to the text of `a`
        Has(p) { a = str("new"); print(p) }
        Nil { }
    }

The value has up to three layers around the pointer: a struct, a list, an optional, an enum, a map, or a struct that closes itself.
The program goes through them one by one. Each step is an expression around the last one (a field, an index, a method, an `else`, a
`when` with a value, a function), or it opens a `when`, a `for` or a block and goes on in there with a new name. The change comes after
any of the steps: as a statement, as a later argument, item or field of the same expression, or at the end, when the pointer was kept in
a variable, a list, a map or a field outside.

A function can make the value and give it back in many ways: with `return`, with `return try ..`, as an optional, or as an error with
`fail`. The mistake can also be in there: the value points to a text of the function itself, or the text is changed before the value
goes back, or the `from` names another parameter. What was read at the end is printed, or it leaves with `return` or `fail` as a text.
In some programs the new value owns its text, and the mistake is to keep a pointer to it until the value is gone. Or the value lives
only in a branch, because a `when` takes it out of its enum or a block gives it a name, and a pointer into it leaves as the value of the
branch and is used at once: `show(when make() { Has(q) { &q.v } Nil { "" } })`.
And in some, the value is one of several: a `when`, an `if`, a `? :` or an `else` gives it, and only one of the arms, the first, a middle
or the last one, has the pointer to the text that changes. The others give another pointer or a plain text, or they leave:
`let t = when n { 1 { "text" } _ { &a } }; a = str("new"); print(t)`.

Each choice gives a wrong program, which the compiler has to refuse, and two safe ones that it has to accept:
- beside: the same, but the change is made to another value, or the function has no mistake.
- before: the change is made before the value is made.
For a pointer that leaves a branch, beside is the same with a pointer to a value outside, and before gives a copy of the text.

Usage: newfuzz.py <kraken> <out> <seed> <count> [-v] [-s], with 40 choices for each of `count`. `-v` shows why safe programs were refused.
`-s` makes each wrong program that was accepted as small as it can, and shows each form once."""
import random, re
from forfuzz import main

SHARED = '''struct Sx[T] {
    v: T

    fn look(&self) -> &T { return &self.v }
    fn take(self) -> T { return self.v }
    fn with(self, n: int) -> T { return self.v }
}
struct Cx[T] {
    v: T
    text: &str

    fn look(&self) -> &T { return &self.v }

    auto fn close(self) { print("closed", self.text) }
}
struct Two[T] { v: T, w: int }
struct At {
    t: &str

    fn text(&self) -> &str from self.t { return self.t }
    fn show(&self, n: int) { print("<", self.t) }
    fn plus(&self, n: int) -> &str from self.t { return self.t }
}
struct Edit {
    t: &mut str

    fn text(&self) -> &str { return &*self.t }
}
enum Ex[T] {
    Has(v: T)
    Nil
}
struct Shut {
    text: &mut str

    auto fn close(self) { self.text.push_str(more()) }
}
fn more() -> &str { return " and more text, so that all of it needs another place on the heap" }
fn yes() -> bool { return true }
fn change(t: &mut str) -> int { *t = f"another text that goes to the heap {t.len()}"; return 1 }
fn same[T](x: T) -> T from x { return x }
fn keep[T](x: T, n: int) -> T from x { return x }
fn late[T](n: int, x: T) -> T from x { return x }
fn may[T](x: T) -> T? from x { return x }
fn try_it[T](x: T) -> T from x fails str { return x }
fn bad[T](x: T) -> int fails T from x { fail x }
fn show(t: &str, n: int) { print("<", t) }
fn gives[T](x: T, yes: bool) -> T? from x { return yes ? x : none }
fn tries[T](x: T, yes: bool) -> T from x fails str { if !yes { fail str("nothing") }; return x }
enum Arm { One, Two, Three }
fn arm(n: int) -> Arm { return when n { 0 { Arm.One } 1 { Arm.Two } _ { Arm.Three } } }
fn word(n: int) -> &str { return when n { 0 { "one" } 1 { "two" } _ { "three" } } }
'''
# The layers: the type of one, and a new value of it. V is what is in it.
LAYERS = {
    'struct': ('Sx[V]', 'Sx(v: V)'),
    'closes': ('Cx[V]', 'Cx(v: V, text: P)'),
    'list': ('[V]', '[V]'),
    'optional': ('(V)?', 'may(V)'),
    'enum': ('Ex[V]', 'Ex.Has(V)'),
    'map': ('[int: V]', '[1: V]'),
}
# The steps through a layer. E is the value so far. It is either `new`, a value without a name or a variable that owns it, or it is a
# `pointer`. Each step says what it needs and gives. With a `{` at its end, it opens a block, and X is the name of the value in there.
STEPS = {
    'struct': [('new', 'E.v', 'new'), ('new', 'E.take()', 'new'), ('new', '(&E.v)', 'pointer'), ('any', 'E.look()', 'pointer'), ('pointer', '(&E.v)', 'pointer')],
    'closes': [('new', '(&E.v)', 'pointer'), ('any', 'E.look()', 'pointer'), ('pointer', '(&E.v)', 'pointer')],
    'list': [('any', '(&E[0])', 'pointer'), ('no name', '(E.pop() else { return })', 'new'), ('any', 'for X in E {', 'pointer'), ('new', 'for X in &E {', 'pointer'),
             ('any', 'for X in E[..] {', 'pointer'), ('any', '(&E[..][0])', 'pointer'), ('any', 'for X in try try_it(E) {', 'pointer'), ('any', 'for X in try_it(E) else { return } {', 'pointer')],
    'optional': [('any', '(E else { return })', None), ('new', '((&E) else { return })', 'pointer'), ('any', 'let X = E else { return }; if yes() {', None),
                 ('any', 'if let X = E {', None), ('new', 'if let X = &E {', 'pointer')],
    'enum': [('any', 'when E { Nil { } Has(X) {', None), ('new', 'when &E { Nil { } Has(X) {', 'pointer'), 
             ('any', '(when E { Nil { return } Has(X) { X } })', None), ('new', '(when &E { Nil { return } Has(X) { X } })', 'pointer')],
    'map': [('any', '(&E[1])', 'pointer'), ('any', 'for _, X in E {', 'pointer'), ('new', 'for _, X in &E {', 'pointer'), ('any', 'for _, X in try try_it(E) {', 'pointer'), ('no name', '(E.remove(1) else { return })', 'new')],
}
# These change nothing about the value.
WRAPS = ['same(E)', 'same({ let q = E; q })', '(if yes() { E } else { E })', '(yes() ? E : E)', 'Two(v: E, w: 1).v', '([E].pop() else { return })', '(may(E) else { return })',
         '(try_it(E) else { return })', '(try try_it(E))', '(try_it(E) else err { fail err })', '(may(E) else { fail f"nothing {1 + 1}" })', '(when Ex.Has(E) { Has(q) { q } Nil { return } })', '{ let X = E; {', 'if yes() { let X = E; {',
         'if let X = E; yes() {', 'if let X = E; !yes() { } else {', '(if let q = E; yes() { q } else { return })', '(if let n = 1; n > 0 { E } else { return })',
         'if let X = may(E) {', '(if let q = may(E) { q } else { return })']
# How a function gives the value E back: what comes after the type, what its body does, and what the caller writes around the call. After
# `fail` the value is the error, so it has a name in the block of the caller.
LEAVES = {
    'return': ('', 'return E', ['E']), 'early': ('', 'if yes() { return E }; return E', ['E']), 'late': ('', 'let q2 = E; return q2', ['E']),
    'try': (' fails str', 'return try try_it(E)', ['(E else { return })', '(try E)', '(E else err { fail err })']),
    'let try': (' fails str', 'let q2 = try try_it(E); return q2', ['(E else { return })', '(try E)']),
    'else': (' fails str', 'return try_it(E) else err { fail err }', ['(E else { return })', '(try E)']),
    'optional': ('?', 'return may(E) else { return none }', ['(E else { return })', '(E else { fail str("nothing") })']),
    'fail': ('fails', 'fail E', ['E']), 'fail try': ('fails', 'return try bad(E)', ['E']), 'fail let': ('fails', 'let q2 = try bad(E); return q2', ['E']),
    'fail else': ('fails', 'return bad(E) else err { fail err }', ['E']), 'fail in else': ('fails', 'let q2 = bad(1) else { fail E }; return q2', ['E']),
}
# The mistakes in that function: it points to a text of its own, or to one without a name, it changes the text after the value was made,
# or its `from` names another parameter (then the caller makes the change).
FAULTS = ['own text', 'new text', 'changed', 'from']
# How the text K that was read leaves in the end. All but the first need a function that can fail.
LAST = ['print("<", K)', 'fail f"< {(K)}"', 'return f"< {(K)}"', 'fail keep(f"< {(K)}", 1)']
# The change after the value was made, in the same expression. C is the change, and I the change as an `int`.
LATE = ['keep(E, I)', 'Sx(v: E).with(I)', 'Two(v: E, w: I).v', 'same({ let q = E; C; q })', '(when Ex.Has(E) { Has(q) { C; q } Nil { return } })', 'keep(x: E, n: I)', 'Two(v: Sx(v: E), w: 1).v.with(I)',
        'same({ let q = E; if yes() { C }; q })', 'same({ let q = E; for _ in 0..2 { C }; q })', 'keep(E, { let y = 1; C; y })']
CHANGES = ['L = str("a new text that goes to the heap")', 'L = str("")', 'O.push_str(more())', 'let q9 = M; q9.push_str(more())', 'if true { let _c = Shut(text: M) }',
           'if true { let _old = replace(M, str("a new text that goes to the heap")) }', 'let _ = change(M)', 'let _ = change(M)']
# Where the text is: what makes it, and then the text, a pointer to it, a `&mut` to it, and what gets a new value.
PLACES = {
    'variable': ('let mut a = V', ('a', '&a', '&mut a', 'a')),
    'field': ('let mut a = Sx(v: V)', ('a.v', '&a.v', '&mut a.v', 'a.v')),
    'item': ('let mut a = [V, str("b")]', ('a[0]', '&a[0]', '&mut a[0]', 'a[0]')),
    'map item': ('let mut a = [5: V]', ('a[5]', '&a[5]', '&mut a[5]', 'a[5]')),
    'pointer': ('let mut a0 = V; let a = &mut a0', ('a', '&*a', '&mut *a', '*a')),
    'field of a pointer': ('let mut a0 = Sx(v: V); let a = &mut a0', ('a.v', '&a.v', '&mut a.v', 'a.v')),
}
OTHER = ('z', '&z', '&mut z', 'z')
# Where the pointer is kept until the end: what makes the place, the store of K, and what reads it.
KEPT = {
    'variable': ('let mut k: &str = "none"', 'k = K', 'k'),
    'list': ('let mut k: [&str] = []', 'k.push(K)', 'k[0]'),
    'item': ('let mut k: [&str] = ["none"]', 'k[0] = K', 'k[0]'),
    'map': ('let mut k: [int: &str] = [:]', 'k[1] = K', 'k[1]'),
    'field': ('let mut k = Sx(v: "none")', 'k.v = K', 'k.v'),
    'optional': ('let mut k: &str? = none', 'k = K', '(k else { return })'),
    'pointer': ('let mut k0: &str = "none"; let k = &mut k0', '*k = K', '*k'),
}
# What reads the pointer K at once, and after the change.
TEXT = 'the first text that goes to the heap'
READS = ['let k = K; C; print("<", k)', 'show(K, I)', 'print("<", keep(K, I))', 'let k = [K, "x"]; C; print("<", k[0])', 'let k = Sx(v: K); C; print("<", k.v)',
         'let k = Two(v: K, w: I); print("<", k.v)', 'let k = [K: I]; for y in k { print("<", y) }', 'At(t: K).show(I)', 'if K != f"{(I)}" { print("<", "' + TEXT + '") }',
         # A variable in front of a condition. The change is in the condition or in one of the blocks.
         'if let k = K; (I) >= 0 { print("<", k) }', 'if let k = K; (I) < 0 { } else { print("<", k) }', 'if let k = K; yes() { C; print("<", k) }', 'if let k = [K]; !yes() { } else if (I) >= 0 { print("<", k[0]) }',
         'print("<", (if let k = K; (I) >= 0 { k } else { "" }))', 'if let k = K; k.starts_with("the") { let n = I; print("<", k); m += n - n }',
         'if let k = may(K) { C; print("<", k) }', 'print("<", (if let k = may(K) { C; k } else { "" }))',
         # The text methods and `when` over a text, with the change in an argument, or with a part of the text that is kept.
         'print("<", K.replace("zz", f"{(I)}"[..]))', 'print("<", K.replace(keep("zz", I), ""))', 'print("<", [K, keep("", I)].join(""))', 'print("<", [K, ""].join(keep("", I)))',
         'print("<", K.split(keep("zz", I))[0])', 'let k = K.trim(); C; print("<", k)', 'let k = K.split("zz"); C; print("<", k[0])', 'let k = K.lines(); C; for y in k { print("<", y) }',
         'let k = K.slice(0, 36) else ""; C; print("<", k)', 'print("<", keep(K.trim(), I))', 'for y in K.split("zz") { C; print("<", y) }', 'if K.starts_with(keep("the", I)) { print("<", "' + TEXT + '") }',
         'if K.ends_with(f"{(I)}"[..].slice(1, 1) else "") { print("<", "' + TEXT + '") }', 'when keep(K, I) { "' + TEXT + '" { print("<", "' + TEXT + '") } _ { print("<", "another") } }',
         'when K[..] { "" { } _ { let k = K; C; print("<", k) } }', 'print("<", (K == keep("' + TEXT + '", I) ? "' + TEXT + '" : "another"))'] + 3 * [
         # A method of something in a new value, with the change in its argument.
         'Two(v: At(t: K), w: 1).v.show(I)', 'same(Two(v: Sx(v: At(t: K)), w: 1)).v.v.show(I)', '[At(t: K)][0].show(I)', '[1: At(t: K)][1].show(I)', 'print("<", Two(v: At(t: K), w: 1).v.plus(I))', '(&Sx(v: At(t: K)).v).show(I)']

# A branch in which the value E gets the name X, and B is what leaves it. The first two need an enum. `$` is what the other branch gives.
BRANCHES = ['(when E { Has(X) { B } Nil { $ } })', '(when E { Nil { return } Has(X) { let b = B; b } })', '(when Ex.Has(E) { Has(X) { B } Nil { $ } })', '(when Ex.Has(E) { Nil { $ } Has(X) { let b = B; b } })',
            '(when Ex.Has(Ex.Has(E)) { Has(o) { when o { Has(X) { B } Nil { $ } } } Nil { $ } })', '{ let X = E; B }', '(if yes() { let X = E; B } else { $ })', '(yes() ? { let X = E; B } : $)', '(when m { 0 { let X = E; B } _ { $ } })',
            '(yes() ? (when Ex.Has(E) { Has(X) { B } Nil { $ } }) : $)', '(when (may(Ex.Has(E)) else { return }) { Has(X) { B } Nil { $ } })', '(if let X = E; yes() { B } else { $ })', '(if let X = E; !yes() { $ } else { B })',
            '(if let n = 0; n > 0 { $ } else if let X = E; n == 0 { B } else { $ })', '(if let X = may(E) { B } else { $ })']
# More readers for what comes out of a branch.
DIRECT = ['show(K, I)', 'print("<", K)', 'print("<", same(K))', 'print("<", (yes() ? K : ""))', 'for c in K { if c == \'t\' { print("<", "' + TEXT + '") }; break }', 'if K == "' + TEXT + '" { print("<", "' + TEXT + '") }', 'let k = [K]; print("<", k[0])']


def branch_program(c, kind, i):
    """A pointer into a value that lives only in a branch."""
    V = lambda t, l: re.sub(r'\bV\b', lambda _: t, l); e = f'str("{TEXT}")'; T = 'str'; put = lambda t, **k: re.sub(r'\b[EXCIKB]\b', lambda m: k.get(m[0], m[0]), t)
    for l in reversed(c['layers']): e = V(e, LAYERS[l][1]).replace('text: P', 'text: "x"'); T = V(T, LAYERS[l][0])
    top = '' if c['made'] == 'here' else f'fn made_{i}() -> {T} {{ return {e} }}\n'; e = f'made_{i}()' if top else e; layers = c['layers'][c['branch'] < 2:]
    def inner(e, ptr, k):
        # Goes from `e` through the layers from `k` on, to the text. `ptr` says that `e` is a pointer.
        for k in range(k, len(layers)):
            l, n, at = layers[k], c['ways'][k], lambda: e if ptr else f'&{e}'
            if l in ('struct', 'closes'): e, ptr = (f'{e}.look()', True) if n % 3 == 0 else (f'{e}.v', False)
            elif l == 'list': e, ptr = f'{e}[0]' if n % 3 else f'{e}[..][0]', False
            elif l == 'map': e, ptr = f'{e}[1]', False
            elif l == 'optional': e, ptr = f'(({at()}) else {{ return }})', True
            else: return f'(when {at()} {{ Has(r{k}) {{ {inner(f"r{k}", True, k + 1)} }} Nil {{ "" }} }})'
        n = c['ways'][-1]; return [f'{e}[..]', f'{e}[..]', e if ptr else f'&{e}', f'{e}.trim()', f'{e}.split("zz")[0]', f'({e}.slice(0, 36) else "")'][n]
    lines = ['let mut m = 0', 'let mut z = 1']
    if kind == 'beside' or c['outside']: lines.append(f'let own = {e}'); e = '&own' if kind == 'beside' else 'own'
    b = inner('x', kind == 'beside', 0); other = '""'
    if kind == 'before': b, other = f'str({b})', 'str("")'
    K = put(BRANCHES[c['branch']], E=e, X='x', B=b).replace('$', other)
    if kind == 'before': lines.append(f'let copy = {K}'); K = 'copy[..]'
    K = put(c['wrap'], E=K, X='x')
    lines += [put(c['read'], K=K, C='m += 1', I='m'), 'print("m", m, z)']
    return top + f'fn go_{i}() {{\n' + ''.join(f'    {l}\n' for l in lines) + '}\n'

# A value that is one of two or three. `s` says which one it is.
JOINS = ['(when s { 0 { A } _ { B } })', '(when s { 0 { A } 1 { B } _ { C } })', '(when arm(s) { One { A } Two { B } Three { C } })', '(when word(s) { "one" { A } "two" { B } _ { C } })', '(when (s == 0) { true { A } false { B } })',
         '(when (s == 0 ? Ex.Has(s) : Ex.Nil) { Has(n) { A } Nil { B } })', '(when &(s != 0 ? Ex.Has(s) : Ex.Nil) { Nil { A } Has(n) { B } })', '(when s { 0 | 7 { A } 1 | 8 { B } _ { C } })',
         '(if s == 0 { A } else { B })', '(if s == 0 { A } else if s == 1 { B } else { C })', '(if let n = s; n == 0 { A } else { B })', '(if let n = s; n == 0 { A } else if let j = n; j == 1 { B } else { C })',
         '(s == 0 ? A : B)', '(s == 0 ? A : (s == 1 ? B : C))', '(gives(A, s == 0) else B)', '(gives(A, s == 0) else ({ B }))', '(gives(A, s == 0) else (gives(B, s == 1) else C))', '(tries(A, s == 0) else B)', '(tries(A, s == 0) else ({ B }))',
         '(if let n = gives(A, s == 0) { n } else { B })', '(if let n = gives(A, s == 0) { n } else if let k = gives(B, s == 1) { k } else { C })']
arms = lambda j: re.findall(r'\b[ABC]\b', JOINS[j])
in_braces = lambda j: all(f'{{ {a} }}' in JOINS[j] for a in arms(j))


def join_program(c, kind, i):
    """A value from one of several arms. The one at `arm` leads to the text that changes."""
    V = lambda t, l: re.sub(r'\bV\b', lambda _: t, l); T = c['core']; fill = lambda t, p: re.sub(r'\b[OPML]\b', lambda m: p['OPML'.index(m[0])], t); put = lambda t, **k: re.sub(r'\b[EXCIK]\b', lambda m: k.get(m[0], m[0]), t)
    make, here = PLACES[c['place']]; own, plain = ('y', '&y', '&mut y', 'y'), (None, f'"{TEXT}"', '&mut y', None); inside = c['use'] == 'function'; e = {'&str': 'P', 'At': 'At(t: P)', 'Edit': 'Edit(t: M)'}[T]
    for l in reversed(c['layers']): T = V(T, LAYERS[l][0]); e = V(e, LAYERS[l][1]).replace('text: P', 'text: "x"')
    def join(level):
        """The arms at this level. The one with the pointer can have another join in it."""
        j, at, others, named = c['joins'][level]; o = JOINS[j]
        for k, name in enumerate(arms(j)):
            if k == at: v = join(level + 1) if level + 1 < len(c['joins']) else fill(e, ('p',) * 4 if inside else here)
            else: how = others[k]; v = fill(e, ('o',) * 4 if inside else own) if how == 'other' else 'return' if how == 'return' else fill(e, ('o',) * 4 if inside and c['core'] == 'Edit' else plain)
            if c['use'] == 'statement': v = v[1:-1] if k == at and level + 1 < len(c['joins']) else v if v == 'return' else f'x = {v}'
            elif named == k and f'{{ {name} }}' in o and v != 'return': v = f'let q{level} = {v}; q{level}'
            o = re.sub(rf'\b{name}\b', lambda _: v, o, count=1)
        return re.sub(r'\bs\b', f's{level}', o).replace('(n)', f'(n{level})')
    place = here if kind == 'wrong' and not inside else OTHER; C = fill(c['change'], place); I = 'change(%s)' % place[2] if 'change' in c['change'] else f'{{ {C}; 1 }}'; before = []; top = ''
    if kind == 'before': before, C, I = [fill(c['change'], here), here[3] + f' = str("{TEXT}")'], 'm += 1', 'm'
    s = [f'let s{level} = {at}' for level, (_, at, _, _) in enumerate(c['joins'])]
    if inside:
        P = '&mut str' if c['core'] == 'Edit' else '&str'; top = f'fn join_{i}(p: {P}, o: {P}, {", ".join(f"s{k}: int" for k in range(len(s)))}) -> {T} from {"o" if kind == "wrong" else "o, p"} {{ return {join(0)} }}\n'
        E = f'join_{i}({fill("M" if c["core"] == "Edit" else "P", here)}, {"&mut y" if c["core"] == "Edit" else "&y"}, {", ".join(f"s{k}" for k in range(len(s)))})'
    else: E = join(0)
    lines = ['let mut m = 0', V(f'str("{TEXT}")', make), f'let mut y = str("{TEXT}")', 'let mut z = str("another text that goes to the heap")', *before, *s]
    if c['use'] == 'statement': lines += [f'let mut x = {fill(e, plain)}', E[1:-1]]; E = 'x'
    elif c['use'] == 'named' or inside: lines.append(f'let x = {E}'); E = 'x'
    for l in c['layers']: E = {'struct': f'{E}.v', 'closes': f'{E}.v', 'list': f'{E}[0]', 'map': f'{E}[1]', 'optional': f'({E} else {{ return }})', 'enum': f'(when {E} {{ Has(r) {{ r }} Nil {{ return }} }})'}[l]
    E += {'&str': '', 'At': '.t', 'Edit': '.text()'}[c['core']]
    if c['use'] == 'direct': lines.append(put(c['read'], K=E, C=C, I=I))
    elif c['use'] == 'kept': kept, store, read = KEPT[c['kept']]; lines += [kept, put(store, K=E), C, f'print("<", {read})']
    else: lines += [C, f'print("<", {E})']
    return top + f'fn go_{i}() {{\n' + ''.join(f'    {l}\n' for l in lines) + '    print("m", m, z, y)\n}\n'


def pick(r):
    if r.random() < .15:
        # An `else` on an optional that can fail has two meanings. An arm that leaves needs braces.
        layers = r.choices(['struct', 'closes', 'list', 'map'], [3, 1, 3, 1], k=r.choice([0, 0, 1, 1, 2])); layers = r.choice([[], [], [], ['optional'], ['enum']]) + layers; use = r.choice(['named', 'named', 'direct', 'direct', 'kept', 'statement', 'function']); joins = []
        core = r.choice(['&str', '&str', 'At', 'Edit'] if use in ('named', 'statement', 'function') else ['&str', 'At'])
        if core == 'Edit': layers = ['struct' if l == 'closes' else l for l in layers]
        for _ in range(1 if core == 'Edit' and use == 'function' else r.choice([1, 1, 1, 2])):   # a function can give its `&mut` only once
            j = r.choice([j for j in range(len(JOINS)) if not (use == 'statement' and not in_braces(j) or 'tries' in JOINS[j] and layers[:1] == ['optional'] or core == 'Edit' and JOINS[j].count('gives(') > 1)]); n = len(arms(j))   # there, one `&mut` would go to two
            joins.append((j, r.randrange(n), [r.choice(['text', 'text', 'other', 'other', 'return'] if in_braces(j) and use != 'function' else ['text', 'other']) for _ in range(n)], r.choice([None, None, *range(n)])))
        return {'when': 'join', 'layers': layers, 'core': core, 'joins': joins, 'use': use, 'place': r.choice(list(PLACES)), 'change': r.choice(CHANGES), 'read': r.choice(READS), 'kept': r.choice(list(KEPT))}
    if r.random() < .15:
        layers = r.choices(list(LAYERS), [3, 1, 2, 2, 3, 1], k=r.choice([0, 1, 1, 2, 2, 3])); branch = r.randrange(len(BRANCHES)) if layers and layers[0] == 'enum' else r.randrange(2, len(BRANCHES))
        return {'when': 'branch', 'layers': layers, 'branch': branch, 'ways': [r.randrange(6) for _ in range(4)], 'made': r.choice(['here', 'function']), 'outside': r.random() < .3,
                'wrap': r.choice(['E', 'E', 'E', 'same(E)', 'keep(E, 1)', '(may(E) else { return })', '(yes() ? E : "")', 'Two(v: E, w: 1).v']), 'read': r.choice(READS + DIRECT * 3)}
    layers = r.choices(list(LAYERS), [3, 1, 3, 2, 3, 2], k=r.choice([1, 1, 2, 2, 3])); c = {'layers': layers, 'core': r.choice(['&str', '&str', '&str', 'At', 'At', 'At', 'Edit', 'Edit', 'str']), 'place': r.choice(list(PLACES)), 'change': r.choice(CHANGES)}
    if c['core'] == 'Edit': layers[:] = ['struct' if l == 'closes' else l for l in layers]   # there is only one `&mut`
    # A function that makes it, or all of it in the program itself.
    c['made'] = r.choice(['function', 'function', 'here', 'method']); c['fault'] = r.choice(FAULTS) if c['made'] != 'here' and c['core'] != 'str' and r.random() < .25 else None
    if c['fault'] == 'new text' and c['core'] == 'Edit': c['fault'] = 'own text'
    c['leave'] = r.choice(list(LEAVES)); calls = LEAVES[c['leave']][2]; c['call'] = r.choice([w for w in calls if layers[0] != 'optional' or 'fails' not in LEAVES[c['leave']][0] or 'else' not in w])
    c['last'] = r.choice(LAST[:1] * 5 + LAST[1:])
    # `state` is what comes after each step: is it a pointer, and does it have a name? A pointer without one leads into a new value that is
    # gone at the end of the statement, so no variable can keep it. `twice` is a pointer to a `&str`. `part` is a field of a value with a
    # name, which can't change, because no name here has a `mut`.
    steps = []; of = []; pointer = twice = part = False; named = c['made'] != 'here' and LEAVES[c['leave']][0] == 'fails'; states = [(pointer, named)]; short = lambda s: 'let ' in s or 'q }' in s or 'if ' in s   # `if let X = E; ..` too
    for at, l in enumerate(layers):
        # An `else` on something that can fail and is an optional too would have two meanings.
        for w in r.choices([w for w in WRAPS if l != 'optional' or 'try_it(E) else' not in w], k=r.choice([0, 0, 0, 1, 1, 2])):
            if pointer and not named and short(w): continue
            steps.append(w); of.append((at, True)); named = named and pointer or w.endswith('{'); part = False; states.append((pointer, named))
        _, s, gives = r.choice([s for s in STEPS[l] if not (s[0] == 'new' and pointer or s[0] == 'pointer' and not pointer or s[0] == 'no name' and (pointer or named or part) or pointer and not named and short(s[1]))])
        part = (named or part) and not pointer and s == 'E.v'
        if gives: pointer = gives == 'pointer'
        twice = s.startswith('(&') and ' else ' not in s or s.endswith('.look()'); named = named and pointer or s.endswith('{'); steps.append(s); of.append((at, False)); states.append((pointer, named))
    c['steps'] = steps; c['of'] = of; c['pointer'] = pointer
    # The change comes after one of the steps (0 is right after the value was made), when the pointer is read, at the end, when it is kept, or
    # after the pointer was read for the last time, when the value may still be there and read the text once more as it closes.
    c['when'] = r.choice(['step'] * 2 * len(steps) + ['read', 'kept', 'kept', 'end']); c['step'] = r.randrange(len(steps)) if c['when'] == 'step' else None
    if c['core'] == 'str': c['when'], c['step'] = 'gone', None
    elif c['fault'] and c['fault'] != 'from': c['when'], c['step'] = 'maker', None
    c['late'] = r.choice([l for l in LATE if c['step'] is None or states[c['step']] != (True, False) or not short(l)]); c['read'] = r.choice(READS); c['kept'] = r.choice(list(KEPT))
    c['get'] = 'E[..]' if c['core'] == 'str' else 'E.text()' if c['core'] == 'Edit' else r.choice(['E.t', 'E.t', 'E.text()']) if c['core'] == 'At' else '(*E)' if twice else 'E'
    return c


def program(c, kind, i):
    V = lambda t, l: re.sub(r'\bV\b', lambda _: t, l); T = c['core']; e = {'&str': 'P', 'str': 'str(P)', 'At': 'At(t: P)', 'Edit': 'Edit(t: P)'}[T]
    for l in reversed(c['layers']): T = V(T, LAYERS[l][0]); e = V(e, LAYERS[l][1])
    make, here = PLACES[c['place']]; place = here if kind == 'wrong' else OTHER; fill = lambda t, p: re.sub(r'\b[OPML]\b', lambda m: p['OPML'.index(m[0])], t)
    C = fill(c['change'], place); I = 'change(%s)' % place[2] if 'change' in c['change'] else f'{{ {C}; 1 }}'
    if kind == 'before': before, C, I = [fill(c['change'], here), here[3] + f' = str("{TEXT}")'], 'm += 1', 'm'
    else: before = []
    put = lambda t, **k: re.sub(r'\b[EXCIK]\b', lambda m: k.get(m[0], m[0]), t)
    if c['when'] in ('maker', 'gone'): before, C, I = [], 'm += 1', 'm'
    top = ''; T0 = c['core']; fault = c['fault'] if c['made'] != 'here' else None; PT, SELF = ('&mut str', 'self') if T0 == 'Edit' or fault == 'changed' else ('&str', '&self')
    if PT == '&mut str': here = (here[0], here[2], here[2], here[3])   # it holds a `&mut` to the text
    if c['made'] != 'here':
        # In the function, `p` is what it got, and `o` is another text.
        method = c['made'] == 'method'; p, o = ('self.p', 'self.o') if method else ('p', 'o'); P = p; first = ''; gives, body, call = (*LEAVES[c['leave']][:2], c['call'])
        if PT == '&mut str' and T0 != 'Edit': P = f'&*{p}'
        if fault == 'own text' and kind == 'wrong': first = f'let mut q0 = str(&*{p}); '; P = '&mut q0' if T0 == 'Edit' else '&q0'
        if fault == 'new text' and kind == 'wrong': P = f'f"{{{p}}}!"[..]'
        e = re.sub(r'\bP\b', lambda _: P, e)
        if fault == 'changed':
            change = fill(c['change'], (p, f'&*{p}', f'&mut *{p}', f'*{p}'))
            if kind == 'wrong': first = f'let q1 = {e}; {change}; '; e = 'q1'
            else: first = f'{change}; *{p} = str("{TEXT}"); '
        origin = o if fault == 'from' and kind == 'wrong' else p; origin = f' from {origin}' if T0 != 'str' and (fault == 'from' or LEAVES[c['leave']][0]) else ''
        type_ = {'': f'{T}{origin}', '?': f'({T})?{origin}', 'fails': f'int fails {T}{origin}'}.get(gives, f'{T}{origin}{gives}')
        more = fault == 'from'; body = f'{{ {first}{put(body, E=e)} }}'
        if method:
            top = f'struct Maker {{\n    p: {PT}\n' + '    o: &str\n' * more + f'\n    fn made({SELF}) -> {type_} {body}\n}}\n'; e = f'Maker(p: {here[1]}{", o: M".replace("M", chr(34) * 2) if more else ""}).made()'
        else: top = f'fn made(p: {PT}{", o: &str" * more}) -> {type_} {body}\n'; e = f'made({here[1]}{", M".replace("M", chr(34) * 2) if more else ""})'
        e = put(call, E=e)
    else: e = fill(e, here)
    lines = ['let mut m = 0', V(f'str("{TEXT}")', make), 'let mut z = str("another text that goes to the heap")', *before]; kept, store, read = KEPT[c['kept']]
    if c['when'] in ('kept', 'gone'): lines.append(kept)
    ends = []; name = None
    if c['made'] != 'here' and LEAVES[c['leave']][0] == 'fails': name = 'x9'; lines.append(f'for _ in 0..1 {{ let _ = {e} else x9 {{'); ends.append('continue } }'); e = name
    def late():
        nonlocal e
        if e == name: lines.append(C)
        else: e = put(c['late'], E=e, C=C, I=I)
    if c['when'] == 'step' and c['step'] == 0: late()
    for k, s in enumerate(c['steps']):
        if s.endswith('{'): name = f'x{k}'; lines.append(put(s, E=e, X=name)); ends.append(' }' * (s.count('{') - s.count('}'))); e = name
        else: e = put(s, E=e, X='x')
        if c['when'] == 'step' and c['step'] == k + 1: late()
    e = put(c['get'], E=e)
    last = lambda k: put(c['last'] if c['when'] != 'end' else LAST[0], K=k)
    if c['when'] in ('step', 'end', 'maker') or c['when'] == 'gone' and kind != 'wrong': lines.append(last(e)); lines += [C] * (c['when'] == 'end')
    elif c['when'] == 'read': lines.append(put(c['read'], K=e, C=C, I=I))
    else: lines.append(put(store, K=e))
    lines += ends[::-1]
    if c['when'] in ('kept', 'gone') and (c['when'] == 'kept' or kind == 'wrong'): lines += [C, last(read)]
    lines.append('print("m", m, z)'); body = ''.join(f'    {l.strip()}\n' for l in lines)
    if re.search(r'\b(try|fail) |\breturn f"', body):
        # Something in it can fail, or the text leaves with the function. `go` prints what comes out.
        body = body.replace('{ return }', '{ fail str("nothing") }'); text = top + f'fn run() -> str fails str {{\n{body}    return str("")\n}}\nfn go() {{\n    let t = run() else err {{ print(err); return }}\n    print(t)\n}}\n'
    else: text = top + f'fn go() {{\n{body}}}\n'
    return re.sub(r'\b(go|run|made|Maker)\b', rf'\1_{i}', text)


def fits(out):
    seen = [l[2:] for l in out.splitlines() if l.startswith('< ')]
    return '' if seen == [TEXT] else f'it printed {seen}'
def programs(c):
    if c['when'] == 'join': return lambda i: join_program(c, 'wrong', i), [(k, lambda i, k=k: join_program(c, k, i), True, fits) for k in ('beside', 'before')], True
    if c['when'] == 'branch': return lambda i: branch_program(c, 'wrong', i), [(k, lambda i, k=k: branch_program(c, k, i), True, fits) for k in ('beside', 'before')], True
    # What is read through a pointer into the new value can't be kept for longer than the pointer, although the text would still be there.
    sure = c['when'] in ('step', 'end', 'maker', 'gone') or not c['pointer'] and c['core'] != 'Edit'
    # An `else` on a field gives a pointer into the value, so the value needs a name.
    text = program(c, 'beside', 0); sure = sure and not re.search(r'\.v\)* else ', text)
    # The last statement can use its value twice. If that value is a variable that moves, the second use is wrong.
    sure = sure and not re.search(r'\(if let n = 1; n > 0 \{ (x\d+) \}.*\(if let n = 1; n > 0 \{ \1 \}|\(if let q = (x\d+); .*\(if let q = \2; ', text)
    # `if let x = value.v` gives a pointer, and a `when` doesn't look through two pointers, as in `when &x`.
    sure = sure and not re.search(r'if let x\d+ = .*\.v \{(.|\n)*when &', text)
    # With the change at the end, or with a value that owns its text and has a name, the program can be right. Then it only has to run
    # without a problem.
    return lambda i: program(c, 'wrong', i), [(k, lambda i, k=k: program(c, k, i), sure, fits) for k in ('beside', 'before')], c['when'] not in ('end', 'gone')
def smaller(c):
    """The same choice with one thing less, or with one part that is simpler."""
    if c['when'] == 'join':
        yield from ({**c, 'layers': c['layers'][:k] + c['layers'][k + 1:]} for k in range(len(c['layers'])))
        if len(c['joins']) > 1: yield from ({**c, 'joins': [j]} for j in c['joins'])
        for k, (j, at, others, named) in enumerate(c['joins']):
            less = lambda *new: {**c, 'joins': [*c['joins'][:k], new, *c['joins'][k + 1:]]}
            if named is not None: yield less(j, at, others, None)
            if set(others) != {'text'}: yield less(j, at, ['text'] * len(others), named)
            if j != 0: yield less(0, min(at, 1), others[:2], named if named in (0, 1) else None)
        for part, simple in (('core', '&str'), ('place', 'variable'), ('change', CHANGES[0]), ('kept', 'variable'), ('read', READS[0]), ('use', 'named')):
            if c[part] != simple: yield {**c, part: simple}
        return
    if c['when'] == 'branch':
        for k in range(len(c['layers'])):
            d = {**c, 'layers': c['layers'][:k] + c['layers'][k + 1:], 'ways': c['ways'][:k] + c['ways'][k + 1:] + [1]}
            if c['branch'] > 1 or d['layers'][:1] == ['enum']: yield {**d, 'ways': [*d['ways'][:3], c['ways'][-1]]}
        for part, simple in (('branch', 2), ('branch', 5), ('ways', [1, 1, 1, 0]), ('made', 'here'), ('outside', False), ('wrap', 'E'), ('read', DIRECT[0])):
            if c[part] != simple and not (part == 'branch' and c['branch'] in (2, 5)): yield {**c, part: simple}
        return
    def without(gone, **more):
        left = [k for k in range(len(c['steps'])) if k not in gone]; step = c['step'] and sum(k < c['step'] for k in left)
        return {**c, 'steps': [c['steps'][k] for k in left], 'of': [c['of'][k] for k in left], 'step': step, **more}
    for k, (_, is_wrap) in enumerate(c['of']):
        if is_wrap: yield without([k])
    for l in range(len(c['layers'])):
        if len(c['layers']) == 1: break
        d = without([k for k, (at, _) in enumerate(c['of']) if at == l], layers=c['layers'][:l] + c['layers'][l + 1:]); d['of'] = [(at - (at > l), w) for at, w in d['of']]
        yield d
        yield from ({**d, 'get': g} for g in ('E', '(*E)') if d['core'] == '&str' and g != d['get'])
    yield from ({**c, 'core': '&str', 'get': g} for g in ('E', '(*E)') if c['core'] == 'At')
    for part, simple in (('place', 'variable'), ('change', CHANGES[0]), ('made', 'function' if c['fault'] else 'here'), ('last', LAST[0]), ('kept', 'variable'), ('read', READS[0]), ('late', LATE[0])):
        if c[part] != simple: yield {**c, part: simple}
    if LEAVES[c['leave']][0] != 'fails' and c['leave'] != 'return': yield {**c, 'leave': 'return', 'call': 'E'}
    if c['fault'] == 'from': yield {**c, 'fault': None}


if __name__ == '__main__': main(SHARED, pick, programs, smaller)
