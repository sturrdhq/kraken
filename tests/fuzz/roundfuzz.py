"""Does each round of a loop get what the round before left? Random functions with loops in loops, up to four, over rows, lists, ranges, structs, arrays,
texts and with `while`, with `if`, `when`, `break` and `continue` around and in them. Most inner loops have variables of their own, outside of all
loops: only this loop reads them, or only this loop writes them, so the only one that needs the value again is its next start or the end of
the function. In half of the programs, some of the loops are in closures. Everything that a function can change counts for its result. Python
runs the same functions.
Usage: roundfuzz.py <kraken> <out> <seed> <count>, with 30 functions for each of `count`."""
import random
import against_python
HEAD = '''fn each(rows: &[[int]], f: &mut fn(&[int])) { for row in rows { f(row) } }
fn run(f: &mut fn()) { f() }
fn apply(x: int, f: &mut fn(int)) { f(x) }
struct W { a: int, b: int }
struct T { rows: [[int]], n: int }
enum Kind { One, Two(int), Three }
fn kind(x: int) -> Kind {
    if x % 3 == 0 { return Kind.One }
    if x % 3 == 1 { return Kind.Two(x) }
    return Kind.Three
}
'''
class F:
    """A function: its lines in Kraken and in Python."""
    def __init__(s, r, i, read, closed): s.r = r; s.i = i; s.read = read; s.closed = closed; s.k = []; s.p = []; s.ints = [f's{j}' for j in range(r.randint(2, 4))]; s.bools = ['p0', 'p1'][:r.randint(0, 2)]; s.floats = ['f0'][:r.randint(0, 1)]; s.n = 0; s.own = []; s.tail = []
    def out(s, d, k, p): s.k.append('    ' * d + k); s.p.append('    ' * d + p)
    def expr(s, E, depth=0):
        c = s.r.random()
        if c < .4: v = s.r.choice(s.ints); return v, v
        if c < .7 and E: return s.r.choice(E)
        if c < .8 or depth > 1: n = str(s.r.randint(0, 9)); return n, n
        a, b = s.expr(E, depth + 1), s.expr(E, depth + 1); o = s.r.choice('+*+'); return f'({a[0]} {o} {b[0]})', f'({a[1]} {o} {b[1]})'
    def cond(s, E):
        c = s.r.random()
        if s.bools and c < .3: b = s.r.choice(s.bools); return (b, b) if s.r.random() < .5 else (f'!{b}', f'(not {b})')
        if s.floats and c < .4: return 'f0 > 3.0', 'f0 > 3.0'
        a = s.expr(E); n = s.r.randint(2, 4); q = s.r.randint(0, 1); r = (f'({a[0]}) % {n} == {q}', f'({a[1]}) % {n} == {q}')
        if c > .75: b = s.expr(E); m = s.r.randint(1, 400); w, x = s.r.choice([('&&', 'and'), ('||', 'or')]); return f'{r[0]} {w} {b[0]} < {m}', f'{r[1]} {x} {b[1]} < {m}'
        return r
    def stmt(s, d, E, W, deep=0, loop=True):
        c = s.r.random(); e = s.expr(E); v = s.r.choice(s.ints)
        if deep < 2 and s.r.random() < s.closed:
            if s.r.random() < .5: s.out(d, 'run(|| {', 'if True:'); F2 = E
            else: s.n += 1; g = f'g{s.n}'; s.out(d, f'apply({e[0]}, |{g}| {{', f'for {g} in [{e[1]}]:'); F2 = E + [(g, g)]
            for _ in range(s.r.randint(1, 2)): s.stmt(d + 1, F2, W, deep + 1, False)
            s.k.append('    ' * d + '})'); return
        if c < .35: s.out(d, f'{v} = ({v} * {(m := s.r.randint(1, 3))} + {e[0]}) % 1009', f'{v} = ({v} * {m} + {e[1]}) % 1009')
        elif c < .45: s.out(d, f'{v} = ({e[0]}) % 1009', f'{v} = ({e[1]}) % 1009')
        elif c < .52 and s.bools: q = s.cond(E); b = s.r.choice(s.bools); s.out(d, f'{b} = {q[0]}', f'{b} = {q[1]}')
        elif c < .57 and s.floats: s.out(d, f'f0 = f0 * 0.5 + ({e[0]} % 8) as float', f'f0 = f0 * 0.5 + ({e[1]} % 8)')
        elif c < .72 and W: t = s.r.choice(W); s.out(d, f'{t[0]} = ({t[0]} + {e[0]}) % 1009', f'{t[1]} = ({t[1]} + {e[1]}) % 1009')
        elif c < .76 and deep and loop: w = s.r.choice(['continue', 'break']) if loop == 2 else 'continue'; s.out(d, w, w); return True
        elif deep < 2:
            q = s.cond(E); s.out(d, f'if {q[0]} {{', f'if {q[1]}:')
            for _ in range(s.r.randint(1, 2)):
                if s.stmt(d + 1, E, W, deep + 1, loop): break
            if s.r.random() < .35:
                s.out(d, '} else {', 'else:')
                for _ in range(s.r.randint(1, 2)):
                    if s.stmt(d + 1, E, W, deep + 1, loop): break
            s.k.append('    ' * d + '}')
        else: s.out(d, f'{v} = ({v} + 1) % 1009', f'{v} = ({v} + 1) % 1009')
    def inner(s, d, E0, rowvar):
        s.n += 1; n = s.n; E = list(E0); W = []; kind = s.r.choice(['row', 'xs', 'range', 'range1', 'mut', 'structs', 'text', 'incl', 'matrix', 'matrix', 'while', 'both', 'arr'])
        i = f'i{n}'; x = f'x{n}'; mb = 2 if s.r.random() < .3 else 1; at = len(s.k), len(s.p)  # where the loop starts
        if kind == 'row' and not rowvar: kind = 'xs'
        if kind == 'row': s.out(d, f'for {x} in {rowvar} {{', f'for {x} in {rowvar}:'); E += [(x, x)]
        elif kind == 'xs': s.out(d, f'for {x} in xs {{', f'for {x} in xs:'); E += [(x, x)]
        elif kind == 'range':
            s.out(d, f'for {i} in 0..xs.len() {{', f'for {i} in range(len(xs)):'); E += [(f'xs[{i}]', f'xs[{i}]'), (f'{i} as int', i), (f'ys[{i}]', f'ys[{i}]')]; W += [(f'ys[{i}]', f'ys[{i}]')]
        elif kind == 'range1':
            s.out(d, f'for {i} in 1..ys.len() {{', f'for {i} in range(1, len(ys)):'); E += [(f'ys[{i} - 1]', f'ys[{i}-1]'), (f'ys[{i}]', f'ys[{i}]')]; W += [(f'ys[{i}]', f'ys[{i}]')]
        elif kind == 'mut': s.out(d, f'for {x} in ys {{', f'for {i} in range(len(ys)):'); E += [(f'*{x}', f'ys[{i}]')]; W += [(f'*{x}', f'ys[{i}]')]
        elif kind == 'structs': s.out(d, f'for {x} in ws {{', f'for {x} in ws:'); E += [(f'{x}.a', f'{x}[0]'), (f'{x}.b', f'{x}[1]')]; W += [(f'{x}.a', f'{x}[0]'), (f'{x}.b', f'{x}[1]')]
        elif kind == 'text': s.out(d, f'for {x} in text.bytes() {{', f'for {x} in text:'); E += [(f'({x} as int)', x)]
        elif kind == 'incl': m = s.r.randint(1, 7); s.out(d, f'for {x} in 1..={m} {{', f'for {x} in range(1, {m + 1}):'); E += [(x, x)]
        elif kind == 'arr': s.out(d, f'for {i} in 0..4 {{', f'for {i} in range(4):'); E += [(f'arr[{i}]', f'arr[{i}]')]; W += [(f'arr[{i}]', f'arr[{i}]')]
        elif kind == 'matrix':
            y = f'y{n}'; v = s.r.choice(s.ints); s.out(d, f'let {y} = ({v} % 3) as usize', f'{y} = {v} % 3'); at = len(s.k), len(s.p)
            s.out(d, f'for {i} in 0..tab[{y}].len() {{', f'for {i} in range(len(tab[{y}])):'); E += [(f'tab[{y}][{i}]', f'tab[{y}][{i}]')]; W += [(f'tab[{y}][{i}]', f'tab[{y}][{i}]')]
        elif kind == 'both': s.out(d, f'for {i}, {x} in xs {{', f'for {i}, {x} in enumerate(xs):'); E += [(x, x), (f'ys[{i}]', f'ys[{i}]')]; W += [(f'ys[{i}]', f'ys[{i}]')]
        elif kind == 'while':
            m = s.r.randint(2, 6); s.out(d, f'let mut {i} = 0', f'{i} = 0'); at = len(s.k), len(s.p); s.out(d, f'while {i} < {m} {{', f'while {i} < {m}:'); s.out(d + 1, f'{i} += 1', f'{i} += 1'); E += [(i, i)]
        # Variables that only this loop uses. In front of it, one can get a new value: always, sometimes, or not at all.
        mine = []
        for j in range(s.r.choice([0, 1, 1, 2, 3])):
            q = f'q{n}{"abc"[j]}'; t = s.r.choice(['int', 'int', 'i32', 'u8', 'usize', 'bool', 'float', 'char']); a = s.r.randint(0, 9); mine.append((q, t))
            s.own.append({'bool': (f'let mut {q} = false', f'{q} = False'), 'float': (f'let mut {q} = {a}.0', f'{q} = {a}.0'), 'char': (f"let mut {q} = 'a'", f'{q} = 97'), 'int': (f'let mut {q} = {a}', f'{q} = {a}')}.get(t, (f'let mut {q}: {t} = {a}', f'{q} = {a}')))
        def change(d, q, t):
            e = s.expr(E); m = s.r.randint(1, 3); z = s.r.choice([(q, t)] + mine)
            if t == 'bool': c = s.cond(E); w = s.r.choice([(f'!{q}', f'not {q}'), c]); s.out(d, f'{q} = {w[0]}', f'{q} = {w[1]}')
            elif t == 'float': s.out(d, f'{q} = {q} * 0.5 + ({e[0]} % 8) as float', f'{q} = {q} * 0.5 + ({e[1]} % 8)')
            elif t == 'char': s.out(d, f"{q} = ({e[0]}) % 2 == 0 ? 'b' : {q}", f'{q} = 98 if ({e[1]}) % 2 == 0 else {q}')
            elif t == 'int': s.out(d, f'{q} = ({q} * {m} + {e[0]} + 1) % 1009', f'{q} = ({q} * {m} + {e[1]} + 1) % 1009')
            else: s.out(d, f'{q} = ({q} * {m} + ({e[0]} % 50) as {t} + 1) % 60', f'{q} = ({q} * {m} + ({e[1]} % 50) + 1) % 60')
        value = lambda q, t: {'bool': (f'({q} ? 3 : 1)', f'(3 if {q} else 1)'), 'float': (f'({q} > 2.5 ? 5 : 2)', f'(5 if {q} > 2.5 else 2)'), 'char': (f"({q} == 'b' ? 4 : 6)", f'(4 if {q} == 98 else 6)'), 'int': (q, q)}.get(t, (f'({q} as int)', q))
        for q, t in mine:
            v = s.r.choice(s.ints); g = value(q, t); up = lambda: s.out(d + 1, f'{v} = ({v} + {g[0]}) % 1009', f'{v} = ({v} + {g[1]}) % 1009')
            if s.r.random() < .5: change(d + 1, q, t); up()
            else: up(); change(d + 1, q, t)
            E.append(g)
        for _ in range(s.r.randint(0 if mine else 1, 3)):
            if s.stmt(d + 1, E, W, 0, mb): break
            if mine and s.r.random() < .3: change(d + 1, *s.r.choice(mine))
        # A variable that this loop only writes. It is read at the end of the function.
        if s.r.random() < .45:
            z = f'z{n}'; t = s.r.choice(['int', 'int?', 'bool', 'float', 'char', 'u8', 'text', 'pair']); e = s.expr(E); c = s.cond(E) if s.r.random() < .5 else None; dd = d + 1
            if c: s.out(dd, f'if {c[0]} {{', f'if {c[1]}:'); dd += 1
            start, new, read = {'int': (('0', '0'), e, (z, z)), 'int?': (('none', 'None'), e, (f'({z} else 3)', f'(3 if {z} is None else {z})')), 'bool': (('false', 'False'), (f'({e[0]}) % 2 == 0', f'({e[1]}) % 2 == 0'), (f'({z} ? 3 : 1)', f'(3 if {z} else 1)')),
              'float': (('0.0', '0.0'), (f'(({e[0]}) % 50) as float', f'({e[1]}) % 50'), (f'({z} > 9.0 ? 3 : 1)', f'(3 if {z} > 9 else 1)')), 'char': (("'a'", '97'), (f"({e[0]}) % 3 == 0 ? 'b' : 'c'", f'98 if ({e[1]}) % 3 == 0 else 99'), (f"({z} == 'b' ? 5 : ({z} == 'a' ? 7 : 2))", f'(5 if {z} == 98 else 7 if {z} == 97 else 2)')),
              'u8': (('0', '0'), (f'(({e[0]}) % 90) as u8', f'({e[1]}) % 90'), (f'({z} as int)', z)), 'text': (('"no"', '"no"'), (f'({e[0]}) % 2 == 0 ? "even" : "o"', f'"even" if ({e[1]}) % 2 == 0 else "o"'), (f'({z}.len() as int)', f'len({z})')),
              'pair': (('W(a: 1, b: 2)', '(1, 2)'), (f'W(a: ({e[0]}) % 9, b: 5)', f'(({e[1]}) % 9, 5)'), (f'({z}.a * 10 + {z}.b)', f'({z}[0] * 10 + {z}[1])'))}[t]
            s.own.append((f'let mut {z}' + (f': {t}' if t in ('int?', 'u8') else '') + f' = {start[0]}', f'{z} = {start[1]}')); s.out(dd, f'{z} = {new[0]}', f'{z} = {new[1]}'); s.tail.append(read)
            if c: s.k.append('    ' * (d + 1) + '}')
        s.k.append('    ' * d + '}')
        if mine and s.r.random() < .3:
            # The reset goes in front of the loop, so it is made last and moved there.
            E = E0; a, b = len(s.k), len(s.p); q, t = s.r.choice(mine); c = s.cond(E0) if s.r.random() < .6 else None
            if c: s.out(d, f'if {c[0]} {{', f'if {c[1]}:'); change(d + 1, q, t); s.k.append('    ' * d + '}')
            else: change(d, q, t)
            k, p = s.k[a:], s.p[b:]; del s.k[a:]; del s.p[b:]; s.k[at[0]:at[0]] = k; s.p[at[1]:at[1]] = p
        elif mine and s.r.random() < .15: q, t = s.r.choice(mine); g = value(q, t); s.out(d, f's0 = (s0 + {g[0]}) % 1009', f's0 = (s0 + {g[1]}) % 1009')
    def lonely(s, d, row):
        # A loop that needs nothing from outside: only the item, variables next to it, and some that it writes.
        s.n += 1; n = s.n; x = f'x{n}'; l = f'l{n}'; m = f'm{n}'; zs = []; q = s.r.randint(0, 2); kind = s.r.choice(['row', 'own', 'index', 'mut'])
        s.out(d, f'let mut {l} = {q}', f'{l} = {q}'); s.out(d, f'let mut {m} = false', f'{m} = False'); lst = row
        if kind != 'row' or not row: lst = f'w{n}'; v = [s.r.randint(0, 30) for _ in range(s.r.randint(1, 5))]; s.out(d, f'let mut {lst} = {v}', f'{lst} = {v}'); kind = kind if kind != 'row' else 'own'
        for j in range(s.r.randint(1, 3)):
            t = s.r.choice(['int', 'int?', 'bool', 'float', 'char', 'u8', 'text', 'usize']); z = f'z{n}{"abc"[j]}'; zs.append((z, t))
            start = {'int': ('0', '0'), 'int?': ('none', 'None'), 'bool': ('false', 'False'), 'float': ('0.0', '0.0'), 'char': ("'a'", '97'), 'u8': ('0', '0'), 'usize': ('0', '0'), 'text': ('"no"', '"no"')}[t]
            read = {'int': (z, z), 'int?': (f'({z} else 3)', f'(3 if {z} is None else {z})'), 'bool': (f'({z} ? 3 : 1)', f'(3 if {z} else 1)'), 'float': (f'({z} > 9.0 ? 3 : 1)', f'(3 if {z} > 9 else 1)'), 'char': (f"({z} == 'b' ? 5 : ({z} == 'a' ? 7 : 2))", f'(5 if {z} == 98 else 7 if {z} == 97 else 2)'), 'text': (f'({z}.len() as int)', f'len({z})')}.get(t, (f'({z} as int)', z))
            s.own.append((f'let mut {z}' + (f': {t}' if t in ('int?', 'u8', 'usize') else '') + f' = {start[0]}', f'{z} = {start[1]}')); s.tail.append(read)
        E = [(l, l)]
        if kind == 'mut': s.out(d, f'for {x} in &mut {lst} {{', f'for i{n} in range(len({lst})):'); it = (f'*{x}', f'{lst}[i{n}]')
        elif kind == 'index': s.out(d, f'for i{n} in 0..{lst}.len() {{', f'for i{n} in range(len({lst})):'); it = (f'{lst}[i{n}]', f'{lst}[i{n}]')
        else: s.out(d, f'for {x} in {lst} {{', f'for {x} in {lst}:'); it = (x, x)
        s.out(d + 1, f'{l} = ({l} * 2 + {it[0]}) % 101', f'{l} = ({l} * 2 + {it[1]}) % 101')
        if s.r.random() < .4: s.out(d + 1, f'if {l} % 4 == 1 {{ {m} = !{m} }}', f'if {l} % 4 == 1: {m} = not {m}')
        if kind == 'mut' and s.r.random() < .6: s.out(d + 1, f'{it[0]} = {l}', f'{it[1]} = {l}')
        for z, t in zs:
            c = s.r.choice([('', ''), (f'if {l} % 3 == {q} ', f'if {l} % 3 == {q}: '), (f'if {m} ', f'if {m}: '), (f'if {it[0]} > 9 ', f'if {it[1]} > 9: ')]); e = s.r.choice([it, (l, l)])
            new = {'bool': (f'{e[0]} % 2 == 0', f'{e[1]} % 2 == 0'), 'float': (f'({e[0]}) as float', e[1]), 'char': (f"{e[0]} % 3 == 0 ? 'b' : 'c'", f'98 if {e[1]} % 3 == 0 else 99'), 'u8': (f'(({e[0]}) % 90) as u8', f'{e[1]} % 90'), 'usize': (f'({e[0]}) as usize', e[1]), 'text': (f'{e[0]} % 2 == 0 ? "even" : "o"', f'"even" if {e[1]} % 2 == 0 else "o"')}.get(t, e)
            s.out(d + 1, f'{c[0]}{{ {z} = {new[0]} }}' if c[0] else f'{z} = {new[0]}', f'{c[1]}{z} = {new[1]}')
        if s.r.random() < .15: s.out(d + 1, f'if {l} > 90 {{ break }}', f'if {l} > 90: break')
        s.k.append('    ' * d + '}')
        if s.r.random() < .3: v = s.r.choice(s.ints); s.out(d, f'{v} = ({v} + {l}) % 1009', f'{v} = ({v} + {l}) % 1009')
    def outer(s, d, E0, level):
        s.n += 1; n = s.n; row = None; E = list(E0); i = f'o{n}'; kind = s.r.choice(['rows', 'rows', 'range', 'xs', 'while', 'own'])
        end = '}'; first = d
        if kind == 'rows' and s.closed and s.r.random() < .6: row = f'row{n}'; end = '})'; s.out(d, f'each(rows, |{row}| {{', f'for {row} in rows:')
        elif kind == 'rows': row = f'row{n}'; s.out(d, f'for {row} in rows {{', f'for {row} in rows:')
        elif kind == 'range': s.out(d, f'for {i} in 0..{(m := s.r.randint(2, 4))} {{', f'for {i} in range({m}):'); E += [(i, i)]
        elif kind == 'xs': s.out(d, f'for {i} in xs {{', f'for {i} in xs:'); E += [(i, i)]
        elif kind == 'own': row = f'own{n}'; s.out(d, f'for {i} in 1..4 {{', f'for {i} in range(1, 4):'); s.out(d + 1, f'let {row} = [{i}, {i} + 1, {i} * 2]', f'{row} = [{i}, {i} + 1, {i} * 2]')
        else: s.out(d, f'let mut {i} = 0', f'{i} = 0'); s.out(d, f'while {i} < 3 {{', f'while {i} < 3:'); s.out(d + 1, f'{i} += 1', f'{i} += 1'); E += [(i, i)]
        def body(d):
            for _ in range(s.r.choice([0, 0, 1, 2])): s.stmt(d, E, [], 0, False)
            if level < 2 and s.r.random() < .25: s.outer(d, E, level + 1)
            elif s.closed and s.r.random() < .25: s.out(d, 'run(|| {', 'if True:'); s.inner(d + 1, E, row); s.k.append('    ' * d + '})')
            else: s.inner(d, E, row)
            for _ in range(s.r.choice([0, 0, 1])): s.stmt(d, E, [], 0, False)
            if s.r.random() < .5:
                if s.closed and s.r.random() < .4: s.out(d, 'run(|| {', 'if True:'); s.lonely(d + 1, row); s.k.append('    ' * d + '})')
                else: s.lonely(d, row)
        c = s.r.random(); d += 1
        if c < .15: q = s.cond(E); s.out(d, f'if {q[0]} {{', f'if {q[1]}:'); body(d + 1); s.out(d, '} else {', 'else:'); body(d + 1); s.k.append('    ' * d + '}')
        elif c < .3:
            v = s.r.choice(s.ints); s.n += 1; k_, got = f'k{s.n}', f'got{s.n}'; s.k.append('    ' * d + f'when kind({v}) {{'); s.p.append('    ' * d + f'{k_} = {v}')
            s.k.append('    ' * (d + 1) + 'One {'); s.p.append('    ' * d + f'if {k_} % 3 == 0:'); s.shift(lambda: body(d + 2)); s.k.append('    ' * (d + 1) + '}')
            E.append((got, k_)); s.k.append('    ' * (d + 1) + f'Two({got}) {{'); s.p.append('    ' * d + f'elif {k_} % 3 == 1:'); s.shift(lambda: body(d + 2)); s.k.append('    ' * (d + 1) + '}'); E.pop()
            s.k.append('    ' * (d + 1) + f'Three {{ {v} = ({v} + 1) % 1009 }}'); s.p.append('    ' * d + 'else:'); s.p.append('    ' * (d + 1) + f'{v} = ({v} + 1) % 1009'); s.k.append('    ' * d + '}')
        else: body(d)
        if s.r.random() < .3: s.inner(d, E, row)
        s.k.append('    ' * (d - 1) + end)
    def shift(s, make): at = len(s.p); make(); s.p[at:] = [l[4:] for l in s.p[at:]]
    def make(s):
        for v in s.ints: n = s.r.randint(0, 9); s.out(1, f'let mut {v} = {n}', f'{v} = {n}')
        for v in s.bools: b = s.r.random() < .5; s.out(1, f'let mut {v} = {str(b).lower()}', f'{v} = {b}')
        for v in s.floats: s.out(1, 'let mut f0 = 0.5', 'f0 = 0.5')
        top = (len(s.k), len(s.p)); s.outer(1, [], 0); s.own.append(('let mut s9 = 0', 's9 = 0')); s.k[top[0]:top[0]] = ['    ' + k for k, _ in s.own]; s.p[top[1]:top[1]] = ['    ' + p for _, p in s.own]
        give = [v for v in s.ints if s.r.random() < s.read] or [s.r.choice(s.ints)]
        if s.read == 1:
            for b in s.bools: s.out(1, f'if {b} {{ s0 = (s0 + 7) % 1009 }}', f'if {b}: s0 = (s0 + 7) % 1009')
            for f in s.floats: s.out(1, 'if f0 > 2.5 { s0 = (s0 + 5) % 1009 }', 'if f0 > 2.5: s0 = (s0 + 5) % 1009')
        for a, b in s.tail: s.out(1, f's9 = (s9 * 3 + {a}) % 100003', f's9 = (s9 * 3 + {b}) % 100003')
        give.append('s9')
        s.out(1, 'return ' + ' + '.join(f'{v} * {7 ** j}' for j, v in enumerate(give)), 'return ' + ' + '.join(f'{v} * {7 ** j}' for j, v in enumerate(give)))
        lists = 'rows: &[[int]], xs: &[int], ys: &mut [int], ws: &mut [W], tab: &mut [[int]], arr: &mut [int; 4], text: &str'
        return f'fn g{s.i}({lists}) -> int {{\n' + '\n'.join(s.k) + '\n}\n', f'def g{s.i}(rows, xs, ys, ws, tab, arr, text):\n' + '\n'.join(s.p) + '\n'
def go(r, i):
    """Calls function `i` and prints what it gives, and a number for everything that it could change."""
    n = lambda most, sizes: [r.randint(0, most) for _ in range(r.choice(sizes))]
    rows = [n(40, [0, 1, 2, 3, 5, 9]) for _ in range(r.randint(2, 5))]; xs = n(40, [1, 2, 3, 5, 17]); ys = n(40, [len(xs), len(xs) + 1, len(xs) + 2]); ws = [n(20, [2]) for _ in range(r.randint(1, 5))]; tab = [n(40, [1, 2, 4, 9]) for _ in range(3)]
    return f'''fn go{i}() {{
    let rows: [[int]] = {rows}
    let xs: [int] = {xs}
    let mut ys: [int] = {ys}
    let mut ws: [W] = [{', '.join(f'W(a: {a}, b: {b})' for a, b in ws)}]
    let mut tab: [[int]] = {tab}
    let mut arr: [int; 4] = [1, 2, 3, 4]
    let r = g{i}(&rows, &xs, &mut ys, &mut ws, &mut tab, &mut arr, "kraken {i}")
    let mut h = 0
    for y in &ys {{ h = (h * 31 + y) % 100003 }}
    for w in &ws {{ h = (h * 31 + w.a * 7 + w.b) % 100003 }}
    for t in &tab {{ for y in t {{ h = (h * 31 + y) % 100003 }} }}
    for a in 0..4 {{ h = (h * 31 + arr[a]) % 100003 }}
    print({i}, r, h)
}}
''', f'''ys = {ys}; ws = {ws}; tab = {tab}; arr = [1, 2, 3, 4]; r = g{i}({rows}, {xs}, ys, ws, tab, arr, b"kraken {i}"); h = 0
for y in [*ys, *(w[0] * 7 + w[1] for w in ws), *(y for t in tab for y in t), *arr]: h = (h * 31 + y) % 100003
print({i}, r, h)
'''
def write(seed):
    """A program with 30 functions, and the same one for Python."""
    r = random.Random(seed); read = r.choice([.05, .3, 1]); closed = r.choice([0, .06]); kr = [HEAD]; py = []
    for i in range(30):
        a, b = F(r, i, read, closed).make(); c, d = go(r, i); kr += [a, c]; py += [b, d]
    return ''.join(kr) + 'fn main() {\n' + ''.join(f'    go{i}()\n' for i in range(30)) + '}\n', ''.join(py)

if __name__ == '__main__': against_python.main(write)
