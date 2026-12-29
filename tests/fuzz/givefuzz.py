"""Values with an owner in loops in loops: texts, lists, large structs, optionals and enums that an inner loop replaces, gives away, takes back or
only sometimes puts into a variable, with `break` and `continue` in between, also in closures. Is each one
closed once, and not too early? Python runs the same functions.
Usage: givefuzz.py <kraken> <out> <seed> <count>, with 30 functions for each of `count`."""
import random
import against_python
HEAD = '''struct Big { a: int, b: int, c: int, d: int, e: int, f: int, name: str }
struct Num { a: int, b: int, c: int, d: int, e: int, f: int, g: int }
enum Got { Nothing, One(str), Two(int, Big) }
fn each(rows: &[[int]], f: &mut fn(&[int])) { for row in rows { f(row) } }
// Reads each letter, and not only the length, which isn't in the memory of the text.
fn letters(t: &str) -> int { let mut h = t.len() as int
    for b in t.bytes() { h = (h * 31 + b as int) % 1009 }
    return h }
fn parts(b: &Big) -> int { return b.a + b.b * 1000 + b.c * 100 + b.d * 10 + b.e + b.f * 2 + letters(&b.name) }
fn numbers(n: &Num) -> int { return n.a + n.b * 10000 + n.c * 1000 + n.d * 100 + n.e * 10 + n.f + n.g * 2 }
fn big(x: int) -> Big { return Big(a: x, b: 1, c: 2, d: 3, e: 4, f: x + 5, name: f"b{x}") }
fn num(x: int) -> Num { return Num(a: x, b: 1, c: 2, d: 3, e: 4, f: 5, g: x + 6) }
fn size(t: str) -> int { return letters(&t) }
fn weight(b: Big) -> int { return parts(&b) * 3 + 1 }
fn older(b: Big) -> Big { return Big(a: (b.a * 5 + 1) % 97, b: b.b, c: b.c, d: b.d, e: b.e, f: b.f, name: b.name) }
fn turned(n: Num) -> Num { return Num(a: n.g % 91, b: n.b, c: n.c, d: n.d, e: n.e, f: n.f, g: n.a + 3) }
fn may(x: int) -> str? { if x % 3 == 0 { return none }
    return f"m{x}" }
fn may_big(x: int) -> Big? { if x % 3 == 1 { return none }
    return big(x) }
fn got(x: int) -> Got { if x % 3 == 0 { return Got.Nothing }
    if x % 3 == 1 { return Got.One(f"g{x}") }
    return Got.Two(x, big(x + 1)) }
'''
PY = '''def big(x): return [x, x + 5, f"b{x}"]
def num(x): return [x, x + 6]
def letters(t):
    h = len(t)
    for b in t.encode(): h = (h * 31 + b) % 1009
    return h
def parts(b): return b[0] + 1234 + b[1] * 2 + letters(b[2])
def numbers(n): return n[0] + 12345 + n[1] * 2
def weight(b): return parts(b) * 3 + 1
def older(b): return [(b[0] * 5 + 1) % 97, b[1], b[2]]
def turned(n): return [n[1] % 91, n[0] + 3]
def may(x): return None if x % 3 == 0 else f"m{x}"
def may_big(x): return None if x % 3 == 1 else big(x)
def got(x): return None if x % 3 == 0 else f"g{x}" if x % 3 == 1 else (x, big(x + 1))
'''
KINDS = ['text', 'list', 'big', 'num', 'opt', 'optbig', 'got']
START = {'text': ('"s".copy()', '"s"'), 'list': ('[1, 2]', '[1, 2]'), 'big': ('big(1)', 'big(1)'), 'num': ('num(1)', 'num(1)'), 'opt': ('may(1)', 'may(1)'), 'optbig': ('may_big(2)', 'may_big(2)'), 'got': ('got(1)', 'got(1)')}
class F:
    def __init__(s, r, n): s.r = r; s.k = []; s.p = []; s.n = 0; s.vars = [(f'v{i}', r.choice(KINDS)) for i in range(r.randint(2, 4))]; s.name = f'f{n}'; s.closed = 0
    def out(s, d, k, p): s.k.append('    ' * d + k); s.p.append('    ' * d + p)
    def end(s, d, more=''): s.k.append('    ' * d + '}' + more)
    def new(s): s.n += 1; return s.n
    def new_value(s, t, x):
        """A new value out of the number x, which looks the same in both languages."""
        a = f'f"{{{x}}}{"ab" * s.r.randint(0, 6)}"' if t == 'text' else {'list': f'[{x}, {x} + 1]', 'big': f'big({x})', 'num': f'num({x})', 'opt': f'may({x})', 'optbig': f'may_big({x})', 'got': f'got({x})'}[t]; return a, a
    def look(s, d, v, t):  # reads it without a change
        c = {'text': (f'letters(&{v})', f'letters({v})'), 'list': (f'({v}.len() as int) * 7 + {v}[0] + {v}[1] * 5', f'len({v}) * 7 + {v}[0] + {v}[1] * 5'), 'big': (f'parts(&{v})', f'parts({v})'), 'num': (f'numbers(&{v})', f'numbers({v})')}.get(t)
        if c: s.out(d, f'sum = (sum * 3 + {c[0]}) % 100003', f'sum = (sum * 3 + {c[1]}) % 100003')
        elif t == 'opt': g = f'g{s.new()}'; s.out(d, f'if let {g} = &{v} {{ sum = (sum * 3 + letters({g})) % 100003 }}', f'if {v} is not None: sum = (sum * 3 + letters({v})) % 100003')
        elif t == 'optbig': g = f'g{s.new()}'; s.out(d, f'if let {g} = &{v} {{ sum = (sum * 3 + parts({g})) % 100003 }}', f'if {v} is not None: sum = (sum * 3 + parts({v})) % 100003')
        else: g = s.new(); s.out(d, f'when &{v} {{ Nothing {{ sum += 1 }}\n One(t{g}) {{ sum += letters(t{g}) }}\n Two(a{g}, b{g}) {{ sum += a{g} + parts(b{g}) }} }}', f'sum += 1 if {v} is None else letters({v}) if isinstance({v}, str) else {v}[0] + parts({v}[1])')
    def give(s, d, v, t, x):  # gives the value away and puts another one there, at once or later
        n = s.new(); w = f'w{n}'; a = s.new_value(t, x)
        if t == 'text': s.out(d, f'sum += size({v})', f'sum += letters({v})')
        elif t == 'big' and s.r.random() < .5: s.out(d, f'{v} = older({v})', f'{v} = older({v})'); return
        elif t == 'num' and s.r.random() < .6: s.out(d, f'{v} = turned({v})', f'{v} = turned({v})'); return
        elif t == 'big': s.out(d, f'sum += weight({v})', f'sum += weight({v})')
        elif t == 'opt': s.out(d, f'if let {w} = {v} {{ sum += size({w}) }} else {{ sum += 2 }}', f'sum += 2 if {v} is None else letters({v})')
        elif t == 'optbig': s.out(d, f'let {w} = {v} else big(4)', f'{w} = big(4) if {v} is None else {v}'); s.out(d, f'sum += weight({w})', f'sum += weight({w})')
        elif t == 'got': s.out(d, f'when {v} {{ Nothing {{ sum += 1 }}\n One(t{n}) {{ sum += size(t{n}) }}\n Two(a{n}, b{n}) {{ sum += a{n} * 2 + weight(b{n}) }} }}', f'sum += 1 if {v} is None else letters({v}) if isinstance({v}, str) else {v}[0] * 2 + weight({v}[1])')
        else: s.out(d, f'let {w} = {v}', f'{w} = {v}'); s.look(d, w, t)
        if s.r.random() < .4: s.out(d, f'sum = (sum * 5 + {x}) % 100003', f'sum = (sum * 5 + {x}) % 100003')
        s.out(d, f'{v} = {a[0]}', f'{v} = {a[1]}')
    def step(s, d, xs, loop, deep):
        v, t = s.r.choice(s.vars); x = s.r.choice(xs); c = s.r.random(); a = s.new_value(t, x)
        if c < .22: s.out(d, f'{v} = {a[0]}', f'{v} = {a[1]}')
        elif c < .42: s.look(d, v, t)
        elif c < .60 and not s.closed: s.give(d, v, t, x)
        elif c < .75:
            m = s.r.randint(2, 4); r = s.r.randrange(m); s.out(d, f'if ({x} + sum) % {m} == {r} {{', f'if ({x} + sum) % {m} == {r}:')
            for _ in range(s.r.randint(1, 2)): s.step(d + 1, xs, loop, deep + 1)
            if loop and s.r.random() < .35: w = s.r.choice(['break', 'continue']); s.out(d + 1, w, w)
            s.end(d)
        elif c < .85:  # a value of its own that goes into the variable only sometimes
            n = f'n{s.new()}'; m = s.r.randint(2, 3); s.out(d, f'let {n} = {a[0]}', f'{n} = {a[1]}')
            if loop and s.r.random() < .3: s.out(d, f'if sum % 7 == 1 {{ continue }}', f'if sum % 7 == 1: continue')
            s.out(d, f'if ({x} + sum) % {m} == 0 {{ {v} = {n} }} else {{ sum += 1 }}', f'if ({x} + sum) % {m} == 0: {v} = {n}'); s.out(d, '', 'else: sum += 1')
        elif deep < 2: s.loop(d, xs, deep + 1)
        else: s.out(d, f'sum = (sum + {x}) % 100003', f'sum = (sum + {x}) % 100003')
    def loop(s, d, xs, deep):
        n = s.new(); x = f'x{n}'; k = s.r.random(); first = d; tail = ''
        if k < .3: vals = [s.r.randint(0, 20) for _ in range(s.r.randint(1, 4))]; s.out(d, f'for {x} in {vals} {{', f'for {x} in {vals}:')
        elif k < .5: h = s.r.randint(1, 4); s.out(d, f'for {x} in 0..{h} {{', f'for {x} in range({h}):')
        elif k < .75 or s.closed > 1: s.out(d, f'for r{n} in rows {{', f'for r{n} in rows:'); d += 1; s.out(d, f'for {x} in r{n} {{', f'for {x} in r{n}:')
        else: s.closed += 1; s.out(d, f'each(rows, |r{n}| {{', f'for r{n} in rows:'); d += 1; s.out(d, f'for {x} in r{n} {{', f'for {x} in r{n}:'); tail = ')'
        for _ in range(s.r.randint(1, 4)): s.step(d + 1, xs + [x], True, deep)
        while d >= first: s.end(d, tail if d == first else ''); d -= 1
        if tail: s.closed -= 1
    def make(s):
        s.out(0, f'fn {s.name}(rows: &[[int]]) -> int {{', f'def {s.name}(rows):'); s.out(1, 'let mut sum = 0', 'sum = 0')
        for v, t in s.vars: s.out(1, f'let mut {v} = {START[t][0]}', f'{v} = {START[t][1]}')
        for _ in range(s.r.randint(2, 3)): s.loop(1, ['sum % 19'], 0)
        for v, t in s.vars: s.look(1, v, t)
        s.out(1, 'return sum', 'return sum'); s.end(0)
def write(seed):
    """A program with 30 functions, and the same one for Python."""
    r = random.Random(seed); rows = [[r.randint(0, 20) for _ in range(r.randint(1, 4))] for _ in range(r.randint(2, 4))]; kr = [HEAD]; py = [PY]; calls = []
    for i in range(30): f = F(r, i); f.make(); kr += f.k; py += [*f.p, f'print({i}, f{i}({rows}))']; calls.append(f'    print({i}, f{i}(&rows))')
    return '\n'.join([*kr, 'fn main() {', f'    let rows = {rows}', *calls, '}', '']), '\n'.join(py)

if __name__ == '__main__': against_python.main(write)
