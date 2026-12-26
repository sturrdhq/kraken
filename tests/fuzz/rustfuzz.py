r"""Random programs in Kraken and the same ones in Rust, which have to print the same.

Every expression is written in both languages at once: text methods (replace, to_lower, split, lines, join, parse_int, ..), `when` over
a text, a character, a bool or a number, the operators `| ^ & ~ << >>` and their compound assignments, casts between all number types,
float methods, and digits in formatted texts such as `{x:.2}` or `{n:08x}`. The programs also change texts while they read them, in the
ways that Rust allows, so that a mistake with memory shows too.

Kraken's program runs three times: with the address checker, as a debug build and as a release build. All three have to print what Rust
prints. Numbers with a point are compared by value, because Kraken writes very large ones in another way.

Where the languages differ, a small function in the Rust program does what Kraken does. The documentation has these: `split("")` gives
the whole text, `replace("", x)` changes nothing, and `:x` writes a `-` before a negative number. These are not in the documentation:
`trim()` removes only the spaces of ASCII, `lines()` also removes a `\r` at the very end of the text, and `parse_float()` gives none for a
number that is too large, for `inf` and for `nan`.

Usage: rustfuzz.py <kraken> <out> <seed> <count>, with 25 programs for each of `count`. It needs `rustc`."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from storefuzz import build_and_run, build_as_users_do, errors, write
from jobs import JOBS

EACH = 25
KRAKEN = '''fn kth(xs: [&str], k: usize) -> &str from xs { return k < xs.len() ? xs[k] : "" }
'''
RUST = r'''#![allow(warnings, arithmetic_overflow, unconditional_panic)]
fn split<'a>(t: &'a str, by: &str) -> Vec<&'a str> { if by.is_empty() { vec![t] } else { t.split(by).collect() } }
fn replace(t: &str, a: &str, b: &str) -> String { if a.is_empty() { t.to_string() } else { t.replace(a, b) } }
fn trim(t: &str) -> &str { t.trim_matches(|c| matches!(c, '\t'..='\r' | ' ')) }
fn lines(t: &str) -> Vec<&str> { t.split_inclusive('\n').map(|l| { let l = l.strip_suffix('\n').unwrap_or(l); l.strip_suffix('\r').unwrap_or(l) }).collect() }
fn parse_float(t: &str) -> Option<f64> { t.parse().ok().filter(|x: &f64| x.is_finite()) }
fn kth<'a>(xs: Vec<&'a str>, k: usize) -> &'a str { xs.get(k).copied().unwrap_or("") }
fn hex(n: i128, w: usize) -> String { if n < 0 { format!("-{:0w$x}", -n, w = w.saturating_sub(1)) } else { format!("{:0w$x}", n, w = w) } }
'''
INTS = {'int': ('i64', 64, True), 'u8': ('u8', 8, False), 'i8': ('i8', 8, True), 'u16': ('u16', 16, False), 'i16': ('i16', 16, True), 'i32': ('i32', 32, True),
        'u32': ('u32', 32, False), 'u64': ('u64', 64, False), 'usize': ('usize', 64, False)}
TEXTS = ['', 'a', 'b', ',', ' ', 'Ab cD', '  trim me\t\n', 'a,b,,c', 'x\ny\r\nz\n', '\n', '\r\n\r', 'é', 'Straße ÉCOLE', '日本語 日本', '🙂 ok 🙂', '\u00a0x\u3000', '-12', '+7', '007', '-0', '-',
         '9223372036854775807', '9223372036854775808', '-9223372036854775808', ' 12', '1_000', '0x10', '3.5', '-0.125', '1e3', '2.5E-3', '1.', '.5', '.', 'e5', '1e400', '+1.5',
         '0.1', '123456789.123456789', 'aaa', 'aa', 'abcabcabc', 'abc', '"\\"', '{}', 'word another word', 'WORD', 'o', 'the end']
CHARS = ['a', 'Z', '0', ' ', '\n', "'", '"', '\\', 'é', '日', '🙂', '{']
FLOATS = ['0.0', '1.0', '0.1', '2.5', '3.5', '0.5', '1.005', '1e21', '1e-7', '123456.789', '9007199254740993.0', '0.045', '1e300', '4.35', '1e15', '0.999999', '99.995']


def quoted(s, q='"'):
    return q + ''.join({'\n': '\\n', '\t': '\\t', '\r': '\\r', '\\': '\\\\', q: '\\' + q}.get(c, c) for c in s) + q


class Program:
    """Writes one function. Every method gives the same thing in Kraken and in Rust."""
    def __init__(self, r):
        self.r = r; self.k = []; self.s = []; self.depth = 1; self.vars = collections.defaultdict(list); self.locked = []; self.n = 0; self.left = 14

    def line(self, k, s): self.k.append('    ' * self.depth + k); self.s.append('    ' * self.depth + s)

    def name(self, kind):
        self.n += 1; return f'{kind}{self.n}'

    # Numbers
    def int_literal(self, T, low=None, high=None):
        rust, bits, signed = INTS[T]; least, most = (-1 << bits - 1, (1 << bits - 1) - 1) if signed else (0, (1 << bits) - 1)
        if low is None: n = self.r.choice([0, 1, 2, 7, 10, 100, 127, most, most - 1, least, least + 1, most // 3, self.r.randint(least, most)] + [-1, -2, -100] * signed)
        else: n = self.r.randint(low, min(high, most))
        if n == least and signed: return f'{T}.min', f'{rust}::MIN'
        return (f'({n}{T})' if T != 'int' else f'({n})'), f'({n}{rust})'

    def int(self, T, d):
        r = self.r; rust, bits, signed = INTS[T]; mine = self.vars[T]
        if d <= 0: return (lambda v: (v, v))(r.choice(mine)) if mine and r.random() < .7 else self.int_literal(T)
        a = lambda: self.int(T, d - 1); w = r.randrange(24)
        if w < 4: (k, s), (k2, s2) = a(), a(); o = r.choice('|^&'); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w == 4: k, s = a(); return f'(~{k})', f'(!{s})'
        if w < 7:
            (k, s), o = a(), r.choice(['<<', '>>'])
            if r.random() < .5: k2, s2 = self.int_literal(T, 0, bits - 1)
            else: k2, s2 = self.int(T, d - 2); k2, s2 = f'({k2} & {bits - 1})', f'({s2} & {bits - 1})'
            return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w < 9: (k, s), (k2, s2) = a(), a(); o = r.choice(['wrapping_add', 'wrapping_sub', 'wrapping_mul', 'saturating_add', 'saturating_sub', 'saturating_mul', 'min', 'max']); return f'{k}.{o}({k2})', f'{s}.{o}({s2})'
        if w == 9: (k, s), (k2, s2), (k3, s3) = a(), a(), a(); o = r.choice(['checked_add', 'checked_sub', 'checked_mul']); return f'({k}.{o}({k2}) else {k3})', f'{s}.{o}({s2}).unwrap_or({s3})'
        if w == 10: (k, s), (k2, s2), o = a(), self.int_literal(T, 1, 60000), r.choice('/%'); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w == 11: (k, s), (k2, s2), (k3, s3) = a(), self.int_literal(T, 0, 50), self.int_literal(T, 51, 60000); return f'{k}.clamp({k2}, {k3})', f'{s}.clamp({s2}, {s3})'
        if w < 14: U = r.choice([t for t in INTS if t != T]); k, s = self.int(U, d - 1); return f'({k} as {T})', f'({s} as {rust})'
        if w == 14: k, s = self.float(d - 1); return f'({k} as {T})', f'({s} as {rust})'
        if w == 15: k, s = self.char(d - 1); return f'(({k} as u32) as {T})', f'(({s} as u32) as {rust})'
        if w < 21:
            (k, s), (k2, s2) = self.text(d - 1), self.text(d - 2); i = r.randrange(9)
            k, s = [(f'{k}.len()', f'{s}.len()'), (f'({k}.find({k2}) else 99)', f'{s}.find({s2}).unwrap_or(99)'), (f'({k}.byte({i}) else 7u8)', f'{s}.as_bytes().get({i}).copied().unwrap_or(7)'),
                    (f'({k}.parse_int() else 5)', f'{s}.parse::<i64>().unwrap_or(5)'), (f'{k}.split({k2}).len()', f'split({s}, {s2}).len()'), (f'{k}.lines().len()', f'lines({s}).len()'),
                    (f'({k}.parse_int() else 5)', f'{s}.parse::<i64>().unwrap_or(5)')][r.randrange(7)]
            return f'({k} as {T})', f'({s} as {rust})'
        return self.either(a, d)

    def either(self, a, d):
        """One of two or more values of any type: a ternary, or a `when` over a bool, a number, a character or a text."""
        r = self.r; (k, s), (k2, s2), (k3, s3) = a(), a(), a(); w = r.randrange(6)
        if w < 2: b, c = self.bool(d - 1); return f'({b} ? {k} : {k2})', f'(if {c} {{ {s} }} else {{ {s2} }})'
        if w == 2: b, c = self.bool(d - 1); return f'(when {b} {{ true {{ {k} }} false {{ {k2} }} }})', f'(match {c} {{ true => {{ {s} }} false => {{ {s2} }} }})'
        (on, on2), one, two, three = self.arms(d)
        return f'(when {on} {{ {one} | {two} {{ {k} }} {three} {{ {k2} }} _ {{ {k3} }} }})', f'(match {on2} {{ {one} | {two} => {{ {s} }} {three} => {{ {s2} }} _ => {{ {s3} }} }})'

    def arms(self, d):
        r = self.r; w = r.randrange(4)
        if w == 0: T = r.choice(list(INTS)); return self.int(T, d - 1), *map(str, r.sample([0, 1, 2, 5, 7, 10, 100, 127], 3))
        if w == 1: return self.char(d - 1), *(quoted(c, "'") for c in r.sample(CHARS, 3))
        return self.text(d - 1), *(quoted(t) for t in r.sample(TEXTS, 3))

    def float(self, d):
        r = self.r; mine = self.vars['float']
        if d <= 0: return (lambda v: (v, v))(r.choice(mine)) if mine and r.random() < .6 else r.choice([(x, x + 'f64'), (f'(-{x})', f'(-{x}f64)')]) if (x := r.choice(FLOATS)) else None
        a = lambda: self.float(d - 1); w = r.randrange(10)
        if w < 3: (k, s), (k2, s2), o = a(), a(), r.choice('+-*/'); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w < 5: (k, s), o = a(), r.choice(['trunc', 'floor', 'ceil', 'round', 'abs', 'sqrt']); return f'{k}.{o}()', f'{s}.{o}()'
        if w == 5: (k, s), (k2, s2), o = a(), a(), r.choice(['min', 'max']); return f'{k}.{o}({k2})', f'{s}.{o}({s2})'
        if w == 6: T = r.choice(list(INTS)); k, s = self.int(T, d - 1); return f'({k} as float)', f'({s} as f64)'
        if w == 7: k, s = a(); return f'{k}.clamp(-2.5, 1e6)', f'{s}.clamp(-2.5, 1e6)'
        if w == 8: k, s = self.text(d - 1); return f'({k}.parse_float() else 0.25)', f'parse_float({s}).unwrap_or(0.25)'
        return self.either(a, d)

    def bool(self, d):
        r = self.r; mine = self.vars['bool']
        if d <= 0: return (lambda v: (v, v))(r.choice(mine)) if mine and r.random() < .6 else r.choice([('true', 'true'), ('false', 'false')])
        w = r.randrange(10); o = r.choice(['==', '!=', '<', '<=', '>', '>='])
        if w < 2: T = r.choice(list(INTS)); (k, s), (k2, s2) = self.int(T, d - 1), self.int(T, d - 1); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w < 5: (k, s), (k2, s2), o = self.text(d - 1), self.text(d - 1), r.choice(['contains', 'starts_with', 'ends_with']); return f'{k}.{o}({k2})', f'{s}.{o}({s2})'
        if w == 5: (k, s), (k2, s2) = self.text(d - 1), self.text(d - 1); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w == 6: k, s = self.text(d - 1); return f'{k}.is_empty()', f'{s}.is_empty()'
        if w == 7: (k, s), (k2, s2), o = self.bool(d - 1), self.bool(d - 1), r.choice(['&&', '||']); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w == 8: k, s = self.bool(d - 1); return f'(!{k})', f'(!{s})'
        (k, s), (o, o2) = self.float(d - 1), r.choice([('is_nan', 'is_nan'), ('is_finite', 'is_finite'), ('is_inf', 'is_infinite')]); return f'{k}.{o}()', f'{s}.{o2}()'

    def char(self, d):
        r = self.r; mine = self.vars['char']; w = r.randrange(5)
        if d <= 0 or w == 0: return (lambda v: (v, v))(r.choice(mine)) if mine and r.random() < .7 else (lambda c: (c, c))(quoted(r.choice(CHARS), "'"))
        if w < 3: k, s = self.int('u32', d - 1); return f"(char.from({k} & 0x1FFFF) else '?')", f"char::from_u32({s} & 0x1FFFF).unwrap_or('?')"
        return self.either(lambda: self.char(d - 1), d)

    # A text is always written as a view, a `&str`.
    def text(self, d):
        r = self.r; mine = self.vars['str']
        if d <= 0 or r.random() < .15: return (lambda v: (f'{v}[..]', f'(&{v}[..])'))(r.choice(mine)) if mine and r.random() < .7 else (lambda c: (c, c))(quoted(r.choice(TEXTS)))
        w = r.randrange(12); a = lambda: self.text(d - 1)
        if w < 6: k, s = self.owned(d); return f'{k}[..]', f'(&{s}[..])'
        if w < 8: k, s = a(); return f'{k}.trim()', f'trim({s})'
        if w == 8: (k, s), i, n = a(), r.randrange(6), r.randrange(12); return f'({k}.slice({i}, {n}) else "")', f'{s}.get({i}..{n}).unwrap_or("")'
        if w == 9: (k, s), (k2, s2), i = a(), self.text(d - 2), r.randrange(4); return f'kth({k}.split({k2}), {i})', f'kth(split({s}, {s2}), {i})'
        if w == 10: (k, s), i = a(), r.randrange(3); return f'kth({k}.lines(), {i})', f'kth(lines({s}), {i})'
        # A view of a new text can't leave a branch, so the branches give the text itself.
        k, s = self.either(lambda: self.owned(d - 1), d); return f'{k}[..]', f'(&{s}[..])'

    def owned(self, d):
        """A new `str`."""
        r = self.r; a = lambda: self.text(d - 1); w = r.randrange(9)
        if w < 2: (k, s), (k2, s2), (k3, s3) = a(), self.text(d - 2), self.text(d - 2); return f'{k}.replace({k2}, {k3})', f'replace({s}, {s2}, {s3})'
        if w < 4: (k, s), (o, o2) = a(), r.choice([('to_lower', 'to_ascii_lowercase'), ('to_upper', 'to_ascii_uppercase')]); return f'{k}.{o}()', f'{s}.{o2}()'
        if w == 4: (k, s), (k2, s2), (k3, s3) = a(), self.text(d - 2), self.text(d - 2); return f'{k}.split({k2}).join({k3})', f'split({s}, {s2}).join({s3})'
        if w == 5: (k, s), (k2, s2) = a(), a(); return f'[{k}, {k2}].join(", ")', f'[{s}, {s2}].join(", ")'
        if w == 6:
            T = r.choice(list(INTS)); (k, s), n = self.int(T, d - 1), r.choice([1, 4, 8, 20]); o = r.randrange(4)
            return [(f'f"{{({k}):x}}"', f'hex({s} as i128, 0)'), (f'f"{{({k}):X}}"', f'hex({s} as i128, 0).to_uppercase()'), (f'f"{{({k}):0{n}x}}"', f'hex({s} as i128, {n})'), (f'f"{{({k}):0{n}}}"', f'format!("{{:0{n}}}", {s})')][o]
        parts = [(('{(%s)}' % k), '{}', s) for k, s in (self.any(d - 1) for _ in range(r.choice([1, 2, 3])))]; between = r.choice(['', ' ', '|', 'é'])
        return 'f"' + between.join(k for k, _, _ in parts) + '"', 'format!("' + between.join(f for _, f, _ in parts) + '", ' + ', '.join(s for _, _, s in parts) + ')'

    def any(self, d):
        """Anything that is printed in the same way."""
        w = self.r.randrange(6)
        return self.text(d) if w < 3 else self.bool(d) if w == 3 else self.char(d) if w == 4 else self.int(self.r.choice(list(INTS)), d)

    # Statements
    def block(self, open_k, open_s, new=()):
        """A block with its own variables."""
        self.line(open_k, open_s); self.depth += 1; before = {k: list(v) for k, v in self.vars.items()}
        for T, v in new: self.vars[T].append(v)
        for _ in range(self.r.choice([1, 1, 2, 3])): self.statement()
        self.depth -= 1; self.vars = collections.defaultdict(list, before)

    def without(self, v, make):
        """An expression that doesn't read `v`."""
        while re.search(rf'\b{v}\b', (e := make())[0]): pass
        return e

    def statement(self):
        r = self.r; self.left -= 1; w = r.randrange(20); d = r.choice([1, 2, 2, 3])
        if self.left < 0 or self.depth > 3: w = r.randrange(9)
        # What a loop runs over, and the names it gives, stay as they are.
        free = [v for v in self.vars['str'] if v[0] == 'v' and v not in self.locked]; ints = [(T, v) for T in INTS for v in self.vars[T] if v[0] == 'v']
        if w < 2:
            n = r.choice([0, 1, 2, 3, 5, 9, 15]); k, s = self.float(d)
            if r.random() < .5: self.line(f'print("F", {k})', f'println!("F {{}}", {s});')
            else: self.line(f'print(f"P {{({k}):.{n}}}")', f'println!("P {{:.{n}}}", {s});')
        elif w < 4: k, s = self.any(d); self.line(f'print({k})', f'println!("{{}}", {s});')
        elif w < 6 and ints:
            T, v = r.choice(ints); o = r.choice(['|', '^', '&', '<<', '>>', '/', '%', '*'])
            if o == '*': self.line(f'{v} %= 11', f'{v} %= 11;'); k, s = self.int_literal(T, 0, 11)
            elif o in ('<<', '>>'): k, s = self.int_literal(T, 0, INTS[T][1] - 1)
            elif o in '/%': k, s = self.int_literal(T, 1, 1000)
            else: k, s = self.int(T, d)
            self.line(f'{v} {o}= {k}', f'{v} {o}= {s};')
        elif w < 9 and free:
            # The new text can be made from the old one.
            v = r.choice(free); o = r.randrange(6)
            if o < 2: k, s = self.owned(d); self.line(f'{v} = {k}', f'{v} = {s};')
            elif o == 2: k, s = self.text(d); self.line(f'{v} = str({k})', f'{v} = {s}.to_string();')
            elif o == 3: k, s = self.char(1); self.line(f'{v}.push({k})', f'{v}.push({s});')
            else: k, s = self.without(v, lambda: self.text(d)); self.line(f'{v}.push_str({k})', f'{v}.push_str({s});')
            # A text that is put into itself again and again would soon be too long.
            self.line(f'if {v}.len() > 60 {{ {v} = str("long") }}', f'if {v}.len() > 60 {{ {v} = "long".to_string(); }}')
        elif w < 12:
            T = r.choice([*INTS, 'float', 'bool', 'char', 'str', 'str', 'str']); v = self.name('v')
            k, s = self.int(T, d) if T in INTS else self.owned(d) if T == 'str' else getattr(self, T)(d)
            self.line(f'let mut {v} = {k}', f'let mut {v} = {s};'); self.vars[T].append(v)
        elif w < 14:
            k, s = self.bool(d); self.block(f'if {k} {{', f'if {s} {{')
            if r.random() < .5: self.block('} else {', '} else {')
            self.line('}', '}')
        elif w == 14:
            (k, s), one, two, three = self.arms(d); self.line(f'when {k} {{', f'match {s} {{'); self.depth += 1
            self.block(f'{one} | {two} {{', f'{one} | {two} => {{'); self.line('}', '}'); self.block(f'{three} {{', f'{three} => {{'); self.line('}', '}'); self.block('_ {', '_ => {'); self.line('}', '}')
            self.depth -= 1; self.line('}', '}')
        elif w < 18 and self.vars['str']:
            # A loop over parts of a text that has a name, or of a new one.
            v = r.choice(self.vars['str']); p = self.name('p'); o = r.randrange(4); by = quoted(r.choice(TEXTS[1:6])); new = r.random() < .3; before = self.locked
            if new: k, s = self.owned(d); k, s = f'{k}[..]', f'{s}[..]'
            else: k, s = v, v; self.locked = self.locked + [v]
            if o == 0: self.block(f'for {p} in {k}.split({by}) {{', f'for {p} in split(&{s}, {by}) {{', [('str', p)])
            elif o == 1: self.block(f'for {p} in {k}.lines() {{', f'for {p} in lines(&{s}) {{', [('str', p)])
            else: self.block(f'for {p} in {k} {{', f'for {p} in {s}.chars() {{', [('char', p)])
            self.line('}', '}'); self.locked = before
        else:
            i = self.name('j'); self.block(f'for {i} in 0..{(n := r.randrange(1, 4))} {{', f'for {i} in 0..{n}i64 {{', [('int', i)]); self.line('}', '}')

    def write(self, i):
        ks, ss, names = constants(self.r, i) if self.r.random() < .4 else ('', '', [])
        for n, T in names: self.vars[T].append(n)
        if ks: self.vars['str'].append(f'C{i}_text')
        for T in ('int', 'str', 'str', self.r.choice(list(INTS)), 'float'):
            v = self.name('v'); k, s = self.int_literal(T) if T in INTS else self.owned(1) if T == 'str' else self.float(0); self.line(f'let mut {v} = {k}', f'let mut {v} = {s};'); self.vars[T].append(v)
        while self.left > 0: self.statement()
        for T, vs in self.vars.items():
            for v in vs: self.line(f'print("{"F" if T == "float" else v}", {v})', f'println!("{"F" if T == "float" else v} {{}}", {v});')
        return tuple(c + f'fn go_{i}() {{\n' + '\n'.join(x) + '\n}\n' for c, x in ((ks, self.k), (ss, self.s)))


def constants(r, i):
    """Some `const` at the top of the file, also from other ones that come later. Rust can't call most methods there, so only operators."""
    p = Program(r); names = []; out = []
    def number(T, d):
        mine = [n for n, t in names if t == T]; rust, bits, _ = INTS[T]
        if d == 0: return (lambda v: (v, v))(r.choice(mine)) if mine and r.random() < .6 else p.int_literal(T)
        (k, s), (k2, s2), w = number(T, d - 1), number(T, d - 1), r.randrange(8)
        if w < 3: o = r.choice('|^&'); return f'({k} {o} {k2})', f'({s} {o} {s2})'
        if w == 3: return f'(~{k})', f'(!{s})'
        if w == 4: o, n = r.choice(['<<', '>>']), r.randrange(bits); return f'({k} {o} {n})', f'({s} {o} {n})'
        if w == 5: U = r.choice(list(INTS)); k, s = number(U, d - 1); return f'({k} as {T})', f'({s} as {rust})'
        if w == 6: o = r.choice(['<', '==', '>=', '!=']); k3, s3 = number(T, 0); return f'({k} {o} {k2} ? {k3} : {k2})', f'(if {s} {o} {s2} {{ {s3} }} else {{ {s2} }})'
        n = r.randrange(1, 100); o = r.choice('/%'); return f'({k} {o} {n})', f'({s} {o} {n})'
    for j in range(5): T = r.choice(list(INTS)); k, s = number(T, 3); n = f'C{i}_{j}'; out.append((f'const {n}: {T} = {k}\n', f'const {n}: {INTS[T][0]} = {s};\n')); names.append((n, T))
    T = r.choice(list(INTS)); items = [number(T, 1) for _ in range(3)]; n = f'C{i}_list'; out.append((f'const {n}: [{T}; 3] = [{", ".join(k for k, _ in items)}]\n', f'const {n}: [{INTS[T][0]}; 3] = [{", ".join(s for _, s in items)}];\n'))
    t = quoted(r.choice(TEXTS)); out.append((f'const C{i}_text: &str = {t}\n', f'const C{i}_text: &str = {t};\n')); out.append((f'const C{i}_item: {T} = {n}[{(at := r.randrange(3))}]\n', f'const C{i}_item: {INTS[T][0]} = {n}[{at}];\n'))
    # The order in the file makes no difference.
    r.shuffle(out); return ''.join(k for k, _ in out), ''.join(s for _, s in out), names + [(f'C{i}_item', T)]


def file_of(name, shared, programs, which):
    out = shared; starts = {}
    for i, p in programs.items(): starts[i] = out.count('\n') + 1; out += p[which]
    call = ('    print("@{0}")\n    go_{0}()\n', '    println!("@{0}");\n    go_{0}();\n')[which]
    return write(name, out + 'fn main() {\n' + ''.join(call.format(i) for i in programs) + '}\n'), starts


def parts(out): return dict(p.split('\n', 1) for p in re.split(r'^@', out, flags=re.M)[1:] if '\n' in p)


def same(a, b):
    """The first line that differs, or none."""
    a, b = a.split('\n'), b.split('\n')
    for x, y in zip(a, b):
        if x == y or x[:2] == y[:2] == 'P ' and x.lower() == y.lower(): continue
        if x[:2] == y[:2] == 'F ':
            p, q = float(x[2:]), float(y[2:])
            if p == q or p != p and q != q: continue
        return f'{x[:100]!r}, but Rust prints {y[:100]!r}'
    return None if len(a) == len(b) else f'{len(a)} lines, but Rust prints {len(b)}'


def one(K, D, seed):
    r = random.Random(seed); all_ = {i: Program(r).write(i) for i in range(EACH)}; bad = []
    # Rust first: what it refuses is a mistake of this generator.
    f, starts = file_of(f'{D}/{seed}.rs', RUST, all_, 1); b = f'{D}/{seed}_rust'
    x = subprocess.run(['rustc', '--edition', '2024', '-C', 'opt-level=1', '-o', b, f], capture_output=True, text=True, errors='replace')
    if x.returncode: return 0, [f'{seed} RUST refuses {f}: ' + ' '.join(re.findall(r'^error.*', x.stderr, re.M))[:300]]
    try: x = subprocess.run([b], capture_output=True, timeout=60)
    except subprocess.TimeoutExpired: return 0, [f'{seed} RUST does not end in 60 s: {f}']
    finally: os.remove(b)
    if x.returncode: return 0, [f'{seed} RUST stops in {f}: {x.stderr.decode(errors="replace")[:300]}']
    right = parts(x.stdout.decode()); left = dict(all_)
    # The output with the address checker is read as text, where Python makes one `\n` of each `\r\n` and `\r`.
    plain = {i: p.replace('\r\n', '\n').replace('\r', '\n') for i, p in right.items()}
    while left:
        f, starts = file_of(f'{D}/{seed}.kr', KRAKEN, left, 0); found, wrong, ok = errors(K, f, starts)
        if wrong or ok: break
        if not any(i in left for i in found): wrong = f'REFUSED without an error in one of the programs of {f}'; break
        for i in found:
            if i in left: g, _ = file_of(f'{D}/{seed}_{i}.kr', KRAKEN, {i: left.pop(i)}, 0); bad.append(f'{seed} REFUSED a program that Rust accepts, {g}: {found[i][0]}')
    if wrong: return 0, bad + [f'{seed} {wrong}']
    if not left: return 0, bad
    runs = {'with the address checker': build_and_run(K, f), **{how: build_as_users_do(K, f, how) for how in ('--release', '--debug')}}
    fine = set(left)
    for how, (out, wrong) in runs.items():
        if wrong: bad.append(f'{seed} {how}: {wrong} in {f}')
        got = parts(out)
        for i in left:
            # The last program before a stop is not complete.
            if wrong and got and str(i) == list(got)[-1]: fine.discard(i); continue
            if str(i) in got and (w := same(got[str(i)], (right if how[0] == '-' else plain)[str(i)])):
                if i in fine: g, _ = file_of(f'{D}/{seed}_{i}.kr', KRAKEN, {i: left[i]}, 0); bad.append(f'{seed} DIFFERS {how}, {g}: {w}')
                fine.discard(i)
            elif str(i) not in got: fine.discard(i)
    return len(fine), bad


if __name__ == '__main__':
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s), range(SEED, SEED + COUNT)))
    for _, bad in results:
        for b in bad: print(b)
    print(f'{sum(n for n, _ in results)} of {COUNT * EACH} programs print the same as in Rust; {sum(len(b) for _, b in results)} problems')
