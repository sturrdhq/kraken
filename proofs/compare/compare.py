#!/usr/bin/env python3
"""Test the real compiler against the proven checker.

    python3 compare.py <kraken> <compare> <output folder> <seed> <count>

Makes random programs. Each one is trimmed until the real compiler accepts it. The proven checker
should then accept it too. If it doesn't, one of the two is wrong, or the proven checker is stricter
in that case; the program is saved so a person can look.

Programs also have random functions. Both checkers look at a call from its signature alone.

The programs use structs, enums, `T?`, recursive types, lists, and both kinds of pointer. Every third
program has no enums and no `T?`.

Options: -f gives every function `from` lists that may leave something out, -s shrinks each program that differs (for 20 seconds in all) and prints it, -v counts the compiler's error messages.
"""
import concurrent.futures as cf, os, random, re, subprocess, sys, time
from collections import Counter

I = 'i'
def own(t): return ('o', t)
def ref(t): return ('r', t)
def mut(t): return ('m', t)
L = own(I)
LL = own(L)
RL = ref(L)
ML = mut(L)
def opt(t): return ('q', t)
P, Q, R, S, M, T, W, H, N, K, C, V, O, U, A, B = (('p', n) for n in 'PQRSMTWHNKCVOUAB')
E, X, Y, Z = (('e', n) for n in 'EXYZ')
LP, LR, LRR, LML, LM = own(P), own(RL), own(R), own(ML), own(M)
OL, OR, ON, OM = opt(L), opt(RL), opt(N), opt(ML)
# N, K, C, V, A and Z are recursive.
STRUCTS = {'P': (L, I), 'Q': (LL, L), 'R': (RL, L), 'S': (P, LP),
           'M': (ML, ML), 'T': (mut(P), RL), 'W': (mut(M), L), 'H': (LR, ML),
           'N': (L, ON), 'K': (L, own(K)), 'C': (L, opt(mut(C))), 'V': (RL, opt(V)), 'O': (OL, OR), 'U': (OM, E), 'A': (L, opt(ref(A))), 'B': (mut(E), ref(Z))}
ENUMS = {'E': (('E1', (L,)), ('E2', (L, L)), ('E3', ())), 'X': (('X1', (RL,)), ('X2', (RL, L))),
         'Y': (('Y1', (ML,)), ('Y2', ())), 'Z': (('Z1', (L,)), ('Z2', (Z, Z)), ('Z3', ()))}
NAMES = [N, K, C, V, A, Z]     # the types that the small language has to look up by name
BOXED = {N, V, Z}           # types that would have themselves inline, so Kraken puts them in a box
PLAIN = [L, L, LL, LL, LP, LR, P, P, Q, R, S, LRR]
MUTS = [M, M, T, W, W, H, LML, LM]   # values with a `&mut` in them
RICH = [E, E, X, Z, Z, OL, OL, OR, ON, N, N, K, V, A, A, O, own(E), own(OL), own(Z), own(N)]
RICH_MUTS = [Y, Y, C, U, OM, B, B, own(Y)]

def kr(t):
    if t == I: return 'int'
    if t[0] in 'pe': return t[1]
    if t[0] == 'q': return kr(t[1]) + '?'
    return {'o': '[%s]', 'r': '&%s', 'm': '&mut %s'}[t[0]] % (f'({kr(t[1])})' if t[0] in 'rm' and t[1][0] == 'q' else kr(t[1]))
def core_ty(t, held=False):
    """The type in the small language. `held`: it is right inside a list, a box or a pointer."""
    if t == I: return 'i'
    if held and t in NAMES: return f'n {NAMES.index(t)}'
    if t[0] == 'p': return 'p %s %s' % tuple(map(core_ty, STRUCTS[t[1]]))
    if t[0] == 'e': return cases([payload(fs) for _, fs in ENUMS[t[1]]])
    if t[0] == 'q': return f's i {part(t[1])}'
    return t[0] + ' ' + core_ty(t[1], True)
def part(t):
    """A type inside an enum or a `T?`."""
    return 'b ' + core_ty(t, True) if t in BOXED else core_ty(t)
def payload(fs): return 'i' if not fs else part(fs[0]) if len(fs) == 1 else f'p {part(fs[0])} {part(fs[1])}'
def cases(l): return l[0] if len(l) == 1 else f's {l[0]} {cases(l[1:])}'
def fields(t):
    """The types right inside a struct, an enum or a `T?`."""
    return STRUCTS[t[1]] if t[0] == 'p' else [f for _, fs in ENUMS[t[1]] for f in fs] if t[0] == 'e' else [t[1]] if t[0] == 'q' else []
def has_mut(t, seen=()):
    if t in seen: return False
    return t != I and (t[0] == 'm' or t[0] in 'or' and has_mut(t[1], seen + (t,)) or any(has_mut(u, seen + (t,)) for u in fields(t)))
def copies(t): return t == I or t[0] == 'r' or t[0] == 'q' and copies(t[1])

def paths(t, write=False, pre=()):
    """Everything that can be reached from a value without an index. '*' follows a pointer."""
    yield pre, t
    if t[0] == 'p':
        for k, u in enumerate(STRUCTS[t[1]]): yield from paths(u, write, pre + (k,))
    if t[0] == 'm' or t[0] == 'r' and not write: yield from paths(t[1], write, pre + ('*',))

class Fn:
    def __init__(f, name, params, ret): f.name, f.params, f.ret, f.body, f.out, f.lists = name, params, ret, [], None, None

class Gen:
    def __init__(g, rnd, fns=(), name='v', fn=None, muts=False, rich=False):
        g.muts = muts; g.rich = rich; g.r = rnd; g.plain = PLAIN + RICH * rich; g.muts_ = MUTS + RICH_MUTS * rich; g.k = 0; g.scopes = [[]]; g.fns = list(fns); g.name = name; g.fn = fn; g.lent = []
    def fresh(g, t, keep=True):
        g.k += 1; n = f'{g.name}{g.k}'
        if keep: g.scopes[-1].append((n, t))
        return n
    def vars(g): return [v for s in g.scopes for v in s]
    def places(g, t, write=False):
        o = []
        for n, u in g.vars():
            for f, w in paths(u, write):
                if w == t: o += [(('d', n), f[1:]) if f[:1] == ('*',) else (('v', n), f)] * (1 + ('*' in f))
        return o
    def call(g, f, keep, d=0):
        s = []; a = []
        for _, t in f.params: b, x = g.val(t, d + 1); s += b; a.append(x)
        n = g.fresh(f.ret, keep) if f.ret else None
        return s + [('call', n, f, a)], n
    def let(g, t, rhs, keep=False):
        n = g.fresh(t, keep); return [('let', n, t, rhs)], n
    def val(g, t, d=0, keep=False):
        """Statements that make a new value, and the variable it is in."""
        r = g.r
        q = [f for f in g.fns if f.ret == t]
        if q and d < 2 and r.random() < .4: return g.call(r.choice(q), keep, d)
        if t == I:
            q = g.places(I)
            if q and r.random() < .3:
                pl, f = r.choice(q); return g.let(I, ('copy', pl, f), keep)
            return g.let(I, ('int', r.choice([0, 0, 0, 1])), keep)
        if t[0] == 'r':
            o = [('borrow', 0, t[1], pl, f) for pl, f in g.places(t[1])]
            o += [('copy', pl, f) for pl, f in g.places(t)]
            it = g.places(own(t[1]))
            if it and r.random() < .5: return g.item(0, t, *r.choice(it), keep)
            if not o:
                a, x = g.val(t[1], d, True); b, y = g.let(t, ('borrow', 0, t[1], ('v', x), ()), keep); return a + b, y
            return g.let(t, r.choice(o), keep)
        if t[0] == 'm':
            o = [('borrow', 1, t[1], pl, f) for pl, f in g.places(t[1], True)]
            it = g.places(own(t[1]), True)
            if it and r.random() < .5: return g.item(1, t, *r.choice(it), keep)
            if not o:
                a, x = g.val(t[1], d, True); b, y = g.let(t, ('borrow', 1, t[1], ('v', x), ()), keep); return a + b, y
            x = r.choice(o); g.lent.append(x[3:]); return g.let(t, x, keep)
        o = []
        cl = g.places(t); pp = g.places(own(t), True); mv = [n for n, u in g.vars() if u == t]
        tk = [x for x in g.places(t, True) if not (x[0][0] == 'd' and not x[1])] if t[0] == 'q' else []   # `(*p).take()` isn't Kraken
        if cl and not has_mut(t): o += ['clone'] * 2
        if pp: o += ['pop'] * 2
        if mv: o += ['move'] * 2
        if tk: o += ['take'] * 3
        if t[0] == 'o': o += ['new'] * 2
        elif t[0] == 'q': o += ['none'] + ['some'] * 3 * (d < 3)
        elif t[0] == 'e': o += ['make'] * 3
        elif d < 3: o += ['pair'] * 2
        k = r.choice(o or ['none' if t[0] == 'q' else 'pair'])
        if k == 'take': return g.let(t, ('take', *r.choice(tk)), keep)
        if k == 'none': return g.let(t, ('none',), keep)
        if k == 'some': a, x = g.val(t[1], d + 1); b, y = g.let(t, ('some', x), keep); return a + b, y
        if k == 'make':
            q = [i for i, (_, fs) in enumerate(ENUMS[t[1]]) if d < 2 or t not in fs]
            i = r.choice(q); s = []; xs = []
            for u in ENUMS[t[1]][i][1]: a, x = g.val(u, d + 1); s += a; xs.append(x)
            a, y = g.let(t, ('make', i, tuple(xs)), keep); return s + a, y
        if k == 'clone': pl, f = r.choice(cl); return g.let(t, ('copy' if copies(t) else 'clone', pl, f), keep)
        if k == 'pop': pl, f = r.choice(pp); s = g.fill(t, pl, f, d); a, n = g.let(t, ('pop', pl, f), keep); return s + a, n
        if k == 'move': return g.let(t, ('move', r.choice(mv)), keep)
        if k == 'new':
            s, n = g.let(t, ('new', t[1]), keep)
            if d < 2 and r.random() < .5:
                a, x = g.val(t[1], d + 1); s += a + [('push', ('v', n), (), x)]
            return s, n
        A, B = STRUCTS[t[1]]
        a, x = g.val(A, d + 1); b, y = g.val(B, d + 1); c, z = g.let(t, ('pair', x, y), keep)
        return a + b + c, z
    def item(g, m, t, pl, f, keep):
        s = g.fill(t[1], pl, f, 1); a, i = g.let(I, ('int', 0)); b, n = g.let(t, ('item', m, t[1], pl, f, i), keep); return s + a + b, n
    def fill(g, t, pl, f, d):
        """Often put something in a list before it is used, so that fewer programs stop at an empty list."""
        if d > 1 or g.r.random() < .5 or (pl, f) not in g.places(own(t), True): return []
        s, x = g.val(t, d + 1); return s + [('push', pl, f, x)]
    def use(g):
        q = [x for t in g.plain if t[0] == 'o' for x in g.places(t)]
        if not q: return []
        d = [x for x in q if x[0][0] == 'd' or '*' in x[1]]
        return g.let(I, ('len', *g.r.choice(d if d and g.r.random() < .5 else q)))[0]
    def body(g, n, d, uses=0):
        g.scopes.append([]); b = [x for _ in range(uses) for x in g.use()]
        b += [x for _ in range(n) for x in g.stmt(d)]; g.scopes.pop(); return b
    def branch(g, names, n, d, at=None):
        """A block that starts with some new variables. They can't be changed, so often move them first."""
        g.scopes.append(list(names)); b = []
        for p, t in names:
            if t[0] not in 'rmi' and g.r.random() < .5: b += g.let(t, ('move', p), True)[0]; g.scopes[-1].remove((p, t))
            elif g.r.random() < .3: b += g.use()
        if g.r.random() < .4: b += g.clash([x for x in names if x in g.scopes[-1]], at)
        b += [x for _ in range(n) for x in g.stmt(d)] + g.use(); g.scopes.pop(); return b
    def clash(g, names, at):
        """Change what was opened, or a list, and then use the new variables."""
        s = []; q = g.places(L, True); lent = [x for x in g.lent[-8:] if x in q]
        if lent and g.r.random() < .7: q = lent
        if at and at[1][0] == 'e' and g.r.random() < .4: s.append(g.when(*at, lambda *_: []))
        elif at and at[0] in g.places(at[1], True) and g.r.random() < .5:
            (pl, f), t = at[:2]; s, y = g.val(t, 2); s.append(('store', pl, f, y) if pl[0] == 'd' or f else ('assign', pl[1], y))
        else:
            for pl, f in g.r.sample(q, min(3, len(q))): a, y = g.val(I); s += a + [('push', pl, f, y)]
        for n, t in names:
            u = [('len', ('d', n) if f[:1] == ('*',) else ('v', n), f[f[:1] == ('*',):]) for f, w in paths(t) if w == L]
            s += g.let(I, g.r.choice(u))[0] if u else g.let(ref(t), ('borrow', 0, t, ('v', n), ()))[0]
        return s
    def behind(g, pl, f):
        """The kind of pointer that a place is right behind, and the type of the place."""
        t = next(t for n, t in g.vars() if n == pl[1]); k = None
        for x in ('*',) * (pl[0] == 'd') + tuple(f):
            if x == '*': k, t = int(t[0] == 'm'), t[1]
            else: k, t = None, STRUCTS[t[1]][x]
        return k, t
    def new_name(g): g.k += 1; return f'{g.name}{g.k}'
    def open(g, d):
        """Look inside an enum or a `T?`."""
        r = g.r; kinds = sorted({t for t in RICH + (RICH_MUTS if g.muts else []) if t[0] in 'eq'}, key=repr)
        m = r.choice(['own', 0, 1, 1]); s = []
        if m == 'own': q = [(n, t) for n, t in g.vars() if t in kinds]
        else: q = [((pl, f), t) for t in kinds for pl, f in g.places(t, bool(m)) if t[0] == 'e' or pl[0] == 'd' or f]
        if q and r.random() < .7: x, t = r.choice(q)
        else:
            t = r.choice(kinds)
            tk = [x for x in g.places(t, True) if x[1]] if t[0] == 'q' else []
            if tk and r.random() < .5: s, x = g.let(t, ('take', *r.choice(tk)), True)
            elif t[0] == 'q': a, y = g.val(t[1], 1); s, x = g.let(t, ('some', y), True); s = a + s
            else: s, x = g.val(t, 0, True)
            if m != 'own' and t[0] == 'q': m = 'own'
            if m != 'own': x = (('v', x), ())
        def seen(u):   # the type that a variable for `u` gets
            if m == 'own' or copies(u): return u
            if t[0] == 'q' and u[0] == 'm': return (u if m else ref(u[1]))
            return mut(u) if m else ref(u)
        if t[0] == 'q':
            if m == 1 and copies(t[1]): m = 0
            y = g.new_name(); return s + [('unwrap', m, x, t, y, seen(t[1]), g.branch([(y, seen(t[1]))], r.randint(1, 4), d - 1, m != 'own' and (x, t, m)))]
        return s + [g.when(x, t, m, lambda ys, fs: g.branch([(y, seen(u)) for y, u in zip(ys, fs)], r.randint(0, 3), d - 1, m != 'own' and (x, t, m)))]
    def taken(g, d):
        """Put a pointer in an enum or a `T?`, maybe in a struct, and take it out again."""
        s, p = g.val(ML)
        if g.r.random() < .4:
            a, y = g.let(Y, ('make', 0, (p,)), True)
            return s + a + [g.when(y, Y, 'own', lambda ys, fs: g.branch(list(zip(ys, fs)), g.r.randint(0, 2), d - 1))]
        a, o = g.let(OM, ('some', p), True); s += a; pl = (('v', o), ())
        if g.r.random() < .5: a, e = g.val(E, 2); b, u = g.let(U, ('pair', o, e), True); s += a + b; g.scopes[-1].remove((o, OM)); pl = (('v', u), (0,))
        a, x = g.let(OM, ('take', *pl), True); y = g.new_name()
        return s + a + [('unwrap', 'own', x, OM, y, ML, g.branch([(y, ML)], g.r.randint(0, 2), d - 1))]
    def when(g, x, t, m, branch):
        names = tuple(tuple(g.new_name() for _ in fs) for _, fs in ENUMS[t[1]])
        given = m != 'own' and g.behind(*x) == (m, t) and g.r.random() < .5   # `when p` instead of `when &mut *p`
        return ('when', (m, given), x, t, names, *(branch(ys, fs) for ys, (_, fs) in zip(names, ENUMS[t[1]])))
    def stmt(g, d):
        r = g.r
        if d and g.rich and g.muts and r.random() < .06: return g.taken(d)
        if d and g.rich and r.random() < .22: return g.open(d)
        k = r.random()
        if d and k < .22:
            h = r.choice(['block', 'if', 'if', 'while', 'while'])
            n = r.randint(2, 5)
            if h == 'block': return [('block', g.body(n, d - 1))]
            if h == 'if':
                s, c = g.let(I, ('int', r.choice([0, 1]))); return s + [('if', c, g.body(n, d - 1), g.body(r.randint(0, 3), d - 1))]
            s, c = g.let(I, ('int', 2)); b = g.body(n, d - 1, r.randint(0, 3))
            s1, m = g.let(I, ('int', -1)); s2, e = g.let(I, ('add', c, m))
            return s + [('while', c, b + s1 + s2 + [('assign', c, e)])]
        if k < .5:
            t = r.choice(g.plain + [ref(r.choice(g.plain)), ref(L), mut(r.choice(g.plain)), mut(r.choice([L, LL, LR, P])), mut(r.choice(g.plain)), RL])
            if g.muts and r.random() < .5: t = r.choice(g.muts_ + [ref(r.choice(g.muts_)), mut(r.choice(g.muts_)), mut(r.choice(g.muts_)), mut(ML), ML])
            return g.val(t, 0, True)[0]
        if k < .62: return g.use()
        q = g.fns
        if k < .74 and q: return g.call(r.choice(q), True)[0]
        vs = g.vars()
        if k < .75:
            if not vs: return []
            x, t = r.choice(vs)
            if t == I: return []
            s, y = g.val(t); return s + [('assign', x, y)]
        if k < .84:
            kinds = sorted(set(g.plain + (g.muts_ + [ML, ML, mut(P), mut(M)] if g.muts else [])), key=repr)
            q = [(pl, f, t) for t in kinds for pl, f in g.places(t, True) if pl[0] == 'd' or f]
            rq = [(pl, f, RL) for pl, f in g.places(RL, True) if pl[0] == 'd' or f]   # a pointer kept in a field
            mq = [x for x in q if x[2][0] == 'm']
            if rq and r.random() < .4: q = rq
            elif mq and r.random() < .4: q = mq
            if not q: return []
            pl, f, t = r.choice(q); s, y = g.val(t); return s + [('store', pl, f, y)]
        q = [(pl, f, t) for t in sorted(set(g.plain + (g.muts_ if g.muts else [])), key=repr) if t[0] == 'o' for pl, f in g.places(t, True)]
        if not q: return []
        pl, f, t = r.choice(q); s, y = g.val(t[1]); return s + [('push', pl, f, y)]
    def store_param(g, to, x):
        """Put one parameter's data in another's list, or in a new list."""
        r = g.r; t = g.fn.params[0][1]; t = t[1] if t[0] in 'rm' else t; e = t[1]; s = []
        dst = ('d', to) if g.fn.params[0][1][0] in 'rm' else ('v', to)
        if dst[0] == 'v' and r.random() < .7: s, n = g.let(t, ('move', to)); dst = ('v', n)
        if g.fn.params[0][1][0] == 'r' or r.random() < .5:
            for _ in range(r.randint(1, 2)): b, n = g.let(t, ('new', e)); s += b; dst = ('v', n)
        if g.fn.params[1][1] != e:   # the item is in the second parameter's list
            b, x = g.let(e, ('pop', ('d' if g.fn.params[1][1][0] == 'm' else 'v', x), ())); s += b
        q = [f for f in g.fns if [u for _, u in f.params] == [mut(t), e] and not f.ret]
        if q and r.random() < .5: b, m = g.let(mut(t), ('borrow', 1, t, dst, ())); return s + b + [('call', None, r.choice(q), [m, x])]
        return s + [('push', dst, (), x)]
    @staticmethod
    def function(rnd, k, fns, muts=False, rich=False):
        r = rnd; ps = [L, LL, P, ref(L), ref(LL), ref(P), RL, mut(L), mut(L), mut(LL), mut(LL), mut(P), mut(LR), mut(R), mut(LP), mut(LRR), R, LR, I]
        rets = [None, None, L, L, LL, P, RL, RL, mut(L), R, LR]
        if muts:
            ps += [M, W, T, H, mut(M), mut(M), mut(W), mut(T), mut(H), ref(M), ref(W), ref(H), mut(LML), mut(LM), LML, ML, ML, ML, RL, RL, mut(ML)]
            rets += [ML, ML, ML, ML, RL, RL, M, mut(P), mut(M), H]
        if rich:
            ps += [E, ref(E), mut(E), X, mut(X), N, ref(N), mut(N), mut(K), Z, ref(Z), mut(Z), V, mut(V), A, ref(A), ref(A), mut(A), OL, OR, mut(OL), mut(O), mut(OR)]
            rets += [E, X, N, Z, OL, OL, OR, OR, V, mut(E), mut(N)]
            if muts: ps += [Y, mut(Y), OM, mut(U), mut(OM), ref(C), ref(C)]; rets += [Y, OM, OM]
        f = Fn(f'f{k}', [(f'f{k}_p{i}', r.choice(ps)) for i in range(r.randint(1, 3))], r.choice(rets))
        mixes = r.random() < (.15 if muts else .3)
        if mixes:
            c = r.choice([LL, LL, LP, LR]); e = c[1]
            f.params = [(f'f{k}_p0', r.choice([c, c, ref(c), mut(c)])), (f'f{k}_p1', r.choice([e, e, e, mut(c)]))]; f.ret = r.choice([None, None, None, L])
        g = Gen(rnd, fns, f'f{k}_v', f, muts, rich); g.scopes[0] += f.params
        if mixes: f.body += g.store_param(*[p for p, _ in f.params]); g.scopes[0].clear()
        for p, t in f.params if not mixes else []:   # a parameter can't be changed itself, so often move it to a variable
            if t[0] in 'opeq' and r.random() < .6: f.body += g.let(t, ('move', p), True)[0]; g.scopes[0].remove((p, t))
        for _ in range(r.randint(1, 4)): f.body += g.stmt(1)
        own_data = [(p, t[1]) for p, t in f.params if t in (mut(R), mut(own(R)))]
        if own_data and not mixes and r.random() < .15:   # store a pointer to a parameter's own data in that parameter
            p, t = r.choice(own_data)
            if t == R:
                b, x = g.let(RL, ('borrow', 0, L, ('d', p), (1,))); f.body += b + [('store', ('d', p), (0,), x)]
        if f.ret: b, f.out = g.val(f.ret); f.body += b
        return f
    @staticmethod
    def whole(seed):
        rnd = random.Random(seed); fns = []; muts = seed % 4 != 0; rich = seed % 3 != 0
        for k in range(rnd.randint(0, 5)): fns.append(Gen.function(rnd, k, fns, muts, rich))
        return Prog(fns, Gen(rnd, fns, muts=muts, rich=rich).program())
    def program(g):
        b = [x for _ in range(3) for x in g.val(g.r.choice(g.plain), 0, True)[0]]
        if g.muts: b += [x for _ in range(2) for x in g.val(g.r.choice(g.muts_), 0, True)[0]]
        b += [x for _ in range(g.r.randint(5, 11)) for x in g.stmt(3)]
        for _ in range(4): b += g.use()
        return b

class Prog:
    def __init__(p, fns, main): p.fns, p.main = fns, main
    def bodies(p): return [f.body for f in p.fns] + [p.main]
    def map(p, go, gone=()):
        """Change every body, and leave out the functions in `gone` with their calls."""
        new = {}
        def calls(b):
            o = []
            for n in b:
                if n[0] == 'call':
                    if n[2].name not in new: continue
                    n = (*n[:2], new[n[2].name], n[3])
                o.append(tuple(calls(x) if isinstance(x, list) and n[0] != 'call' else x for x in n))
            return o
        fs = []
        for f in p.fns:
            if f in gone: continue
            h = Fn(f.name, f.params, f.ret); h.body = calls(go(f.body)); h.out = f.out; h.lists = f.lists; fs.append(h); new[f.name] = h
        return Prog(fs, calls(go(p.main)))

# ---- Kraken source ----
def kr_place(pl, f, method=False):
    f = (('*',) if pl[0] == 'd' else ()) + tuple(f); stars = 0
    while f and f[-1] == '*': f = f[:-1]; stars += 1
    return '*' * (0 if method else stars) + pl[1] + ''.join('.' + 'ab'[k] for k in f if k != '*')
def inline(t, seen=None):
    """Every type that is inside `t` without following a pointer."""
    seen = set() if seen is None else seen
    if t in seen: return
    seen.add(t); yield t
    for u in [t[1]] if t[0] == 'o' else fields(t): yield from inline(u, seen)
def pointers(t, src=(), listed=False, seen=()):
    """The pointers in a value: which part of it has them, if they are `&mut`, and what they point at."""
    if (t, src) in seen: return
    seen += ((t, src),)
    if t[0] in 'rm': yield src, int(t[0] == 'm'), t[1]
    if t[0] == 'p':
        for k, u in enumerate(STRUCTS[t[1]]): yield from pointers(u, src if listed else src + (k,), listed, seen)
    if t[0] in 'oeq':
        for u in [t[1]] if t[0] == 'o' else fields(t): yield from pointers(u, src, True, seen)
class Ghost:
    """The data that a parameter can reach. `kept`: only through `&mut` pointers. `thru`: the `&mut`
    pointers that it is reached through."""
    def __init__(g, t, param, kept, thru, l, up=()):
        g.t, g.param, g.kept, g.thru, g.ix = t, param, kept, thru, len(l); l.append(g); up += (g,); g.next = []
        for src, m, u in dict.fromkeys(pointers(t)):
            # In `struct C { b: &mut C? }`, one ghost stands for every `C` on the way.
            h = next((h for h in up if h.t == u and h.kept == (kept and m)), None)
            if h and m: h.thru.append((g.ix, src))
            g.next.append((src, m, h or Ghost(u, param, kept and m, thru + [(g.ix, src)] if m else [], l, up)))
def ghosts(f):
    l = []; ps = [[(src, m, Ghost(u, n, m, [], l)) for src, m, u in pointers(t)] for n, t in f.params]
    return l, ps
def fitting(f, n, t):
    """The parameters that `n` can store a borrow from."""
    l, _ = ghosts(f)
    want = {w for g in l if g.param == n and g.kept for _, _, w in pointers(g.t)}
    return [m for m, _ in f.params if m != n and any(h.param == m and w in want for h in l for w in inline(h.t))]
def sources(f, n, t):
    """` from a, b`: everything that fits, or the shorter list this function was given."""
    q = [m for m in fitting(f, n, t) if not f.lists or m in f.lists[n]]
    return ' from ' + ', '.join(q) if q else ''
def returns(f):
    """Where a result can come from, by its type: the parameters whose places it can point at."""
    l, _ = ghosts(f)
    return [n for n, _ in f.params if any(h.param == n and w in inline(h.t) and (h.kept or not m) for h in l for _, m, w in pointers(f.ret))]
def shorten(prog, rnd):
    """Give every function shorter `from` lists."""
    for f in prog.fns:
        some = lambda q: [m for m in q if rnd.random() < .5]
        f.lists = {n: some(fitting(f, n, t)) for n, t in f.params}
        q = returns(f) if f.ret else []
        f.lists['return'] = some(q) or q[:1]
def one_way(prog, rnd):
    """Choose an order for the parameters of most functions, so that no two can store from each other."""
    for f in prog.fns:
        if rnd.random() < .1: continue
        at = {n: rnd.random() for n, _ in f.params}
        f.lists = {n: [m for m in fitting(f, n, t) if at[m] < at[n]] for n, t in f.params} | {'return': None}
def reach(f, n):
    """Everything that can end up in `n`: what is listed, and what is stored in that during the call."""
    seen = set(f.lists[n]); todo = list(seen)
    while todo:
        for m in f.lists[todo.pop()]:
            if m not in seen: seen.add(m); todo.append(m)
    return seen
def enums():
    return [f"enum {n} {{ {', '.join(v + (f'({chr(44).join(map(kr, fs))})' if fs else '') for v, fs in vs)} }}" for n, vs in ENUMS.items()]
class Kr:
    def __init__(s, prog):
        s.lines = []; s.at = {}; s.fn = None
        for f in prog.fns:
            s.fn = f; ps = ', '.join(f'{n}: {kr(t)}{sources(f, n, t)}' for n, t in f.params)
            s.out(0, f"fn {f.name}({ps}){' -> ' + kr(f.ret) if f.ret else ''}{' from ' + ', '.join(f.lists['return']) if f.lists and f.lists['return'] else ''} {{", f)
            s.block(f.body, 1)
            if f.ret: s.out(1, f'return {f.out}', f)
            s.out(0, '}')
        s.fn = None; s.out(0, 'fn main() {'); s.block(prog.main, 1); s.out(0, '}')
    def out(s, d, text, node=None):
        s.lines.append('    ' * d + text)
        if node is not None: s.at[len(s.lines)] = node
    def default(s, t):
        if t == I: return '0'
        if t[0] == 'o': return '[]'
        if t[0] == 'q': return 'none'
        if t[0] == 'e' and not ENUMS[t[1]][-1][1]: return f'{t[1]}.{ENUMS[t[1]][-1][0]}'
        if t[0] == 'p':
            a, b = map(s.default, STRUCTS[t[1]]); return a and b and f'{t[1]}(a: {a}, b: {b})'
        return next((n for n, u in s.fn.params if u == t), None)
    def leave(s):
        if not s.fn or not s.fn.ret: return 'return'
        return f'return {s.default(s.fn.ret) or "nothing"}'
    def rhs(s, t, r):
        k = r[0]
        if k == 'int': return str(r[1])
        if k == 'add': return f'{r[1]} + {r[2]}'
        if k == 'new': return '[]'
        if k == 'move': return r[1]
        if k == 'copy': return kr_place(r[1], r[2])
        if k == 'clone': x = kr_place(r[1], r[2]); return (f'({x})' if x[0] == '*' else x) + '.copy()'
        if k == 'borrow': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4])
        if k == 'item': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4], True) + f'[{r[5]}]'
        if k == 'pop': return f'{kr_place(r[1], r[2], True)}.pop() else {{ {s.leave()} }}'
        if k == 'len': return f'{kr_place(r[1], r[2], True)}.len() as int'
        if k == 'none': return 'none'
        if k == 'some': return r[1]
        if k == 'make': v = ENUMS[t[1]][r[1]][0]; return f'{t[1]}.{v}' + (f"({', '.join(r[2])})" if r[2] else '')
        if k == 'take': return kr_place(r[1], r[2]) + '.take()'
        if k == 'pair': return f'{t[1]}(a: {r[1]}, b: {r[2]})'
    def block(s, b, d):
        for n in b:
            k = n[0]
            if k == 'let': s.out(d, f'let mut {n[1]}: {kr(n[2])} = {s.rhs(n[2], n[3])}', n)
            elif k == 'call': s.out(d, (f'let mut {n[1]}: {kr(n[2].ret)} = ' if n[1] else '') + f"{n[2].name}({', '.join(n[3])})", n)
            elif k == 'assign': s.out(d, f'{n[1]} = {n[2]}', n)
            elif k == 'store': s.out(d, f'{kr_place(n[1], n[2])} = {n[3]}', n)
            elif k == 'push': s.out(d, f'{kr_place(n[1], n[2], True)}.push({n[3]})', n)
            elif k == 'block': s.out(d, '{'); s.block(n[1], d + 1); s.out(d, '}')
            elif k == 'if': s.out(d, f'if {n[1]} != 0 {{', n); s.block(n[2], d + 1); s.out(d, '} else {'); s.block(n[3], d + 1); s.out(d, '}')
            elif k == 'while': s.out(d, f'while {n[1]} != 0 {{', n); s.block(n[2], d + 1); s.out(d, '}')
            elif k == 'unwrap':
                x = n[2] if n[1] == 'own' else ('&mut ' if n[1] else '') + kr_place(*n[2])
                s.out(d, '{'); s.out(d + 1, f'let {n[4]}: {kr(n[5])} = {x} else {{ {s.leave()} }}', n); s.block(n[6], d + 1); s.out(d, '}')
            elif k == 'when':
                m, given = n[1]; x = n[2] if m == 'own' else kr_place(*n[2])
                s.out(d, 'when ' + (x if m == 'own' else x[1:] if given else ('&mut ' if m else '&') + x) + ' {', n)
                for (v, _), ys, b2 in zip(ENUMS[n[3][1]], n[4], n[5:]):
                    s.out(d + 1, v + (f"({', '.join(ys)})" if ys else '') + ' {', n); s.block(b2, d + 2); s.out(d + 1, '}')
                s.out(d, '}')
    def text(s):
        pre = ''.join(f'struct {n} {{\n    a: {kr(a)}\n    b: {kr(b)}\n}}\n' for n, (a, b) in STRUCTS.items())
        pre += ''.join(l + '\n' for l in enums())
        return pre + '\n'.join(s.lines) + '\n', pre.count('\n')

# ---- The small language ----
class Unknown(Exception): pass
def core_path(f): return f"{len(f)} {''.join('ab'[k] + ' ' if k in (0, 1) else k + ' ' for k in f)}"
def flat(t): return int(not any(True for _ in pointers(t)))
def spot(g, f, deep, w, m, thru, src): return f'{g} {core_path(f)}{deep} {flat(w)} {m} {thru} {core_path(src)}'
def text_info(t, ok, spots, out): return f"{core_ty(t)} {ok} {len(spots)} {''.join(spots)}{out}"
def signature(f):
    """What the types alone say: a result can point at anything that fits, and so can what is stored."""
    l, ps = ghosts(f)
    held = lambda t: [spot(h.ix, (), 0, h.t, m, 0, src) for src, m, h in t]
    # Data that a `&mut` in another parameter may point at by the end, so any part of it can be reached that way.
    moved = {g.ix for g in l for k in l if k.kept and k.param != g.param and (not f.lists or g.param in reach(f, k.param)) and any(m and w == g.t for _, m, w in pointers(k.t))}
    def fits(src, m, w, ok):
        """Every place that a pointer to `w` can lead to, and the `&mut` pointers on the way."""
        o = []
        for h in l:
            if ok(h) and w in inline(h.t) and (h.kept or not m):
                o += [spot(h.ix, (), 1, w, m, 0, src)] + [spot(g, () if g in moved else s, 1, w, m, 1, src) for g, s in h.thru]
        return list(dict.fromkeys(o))
    infos = []
    for g in l:
        o = held(g.next)
        if g.kept:
            names = reach(f, g.param) if f.lists else None
            for src, m, w in pointers(g.t):
                o += fits(src, m, w, lambda h: h.param != g.param and (names is None or h.param in names))
                # A pointer that the parameter already had can move to another part of it.
                o += [spot(h.ix, (), int(not h.kept) or flat(w), w, m, 0, src) for h in l if h.param == g.param and h is not g and (h.kept or not m) and w in ([h.t] if h.kept else inline(h.t))]
        infos.append(text_info(g.t, int(bool(g.kept)), list(dict.fromkeys(o)), int(not g.kept)))
    names = reach(f, 'return') if f.ret and f.lists and f.lists['return'] else None
    ret = text_info(f.ret, 1, [x for q in pointers(f.ret) for x in fits(*q, lambda h: names is None or h.param in names)], 0) if f.ret else text_info(I, 0, [], 0)
    each = lambda l: f'{len(l)} ' + ' '.join(l)
    return ' '.join([each(infos), ret, each([text_info(t, 1, held(q), 0) for (_, t), q in zip(f.params, ps)])])
def core_prog(p):
    ids = {f.name: k for k, f in enumerate(p.fns)}; o = [str(len(NAMES)), *map(core_ty, NAMES), str(len(p.fns))]
    for f in p.fns:
        o += [signature(f), core(f.body + ([('assign', '', f.out)] if f.ret else []), ids, ('',) + tuple(n for n, _ in f.params))]
    return ' '.join(o + [core(p.main, ids)])
def core(b, ids, env=()):
    env = list(env); o = []
    def ix(n):
        if n not in env: raise Unknown(n)
        return str(len(env) - 1 - env[::-1].index(n))
    pl = lambda p, f: ix(p[1]) + ' ' + core_path((('*',) if p[0] == 'd' else ()) + tuple(f)).strip()
    def let(text, name=None):
        """A new variable. Without a name, the program can't use it."""
        env.append(name or f' {len(env)}'); o.append('let ' + text); return env[-1]
    def held(x, t):
        """Move `x` into an enum or a `T?`. Some types need a box there."""
        return let(f'box {core_ty(t, True)} {ix(x)}') if t in BOXED else x
    def tag(x, i, l, name):
        """Case `i` of an enum. `l` has what each case holds."""
        for j in range(i, -1, -1):
            if j < len(l) - 1: x = let(f'inl {cases(l[j + 1:])} {ix(x)}' if j == i else f'inr {l[j]} {ix(x)}')
        env[env.index(x)] = name; return name
    def sub(names, go):
        """A branch that starts with new variables."""
        k = len(env); saved = o[:]; o.clear(); env.extend(names); go(); text = ' '.join('; ' + x for x in o) + ' skip'
        o[:] = saved; del env[k:]; return text
    def body(b2): o.append(core(b2, ids, env))
    def look(m, h, f, t, deref, name):
        """A pointer to what the enum has at `f`, where `h` points at the whole payload."""
        if copies(t): return let(f'clone {ix(h)} {core_path(("*",) + f)}', name)
        if t in BOXED: f += ('i',)
        if t[0] == 'm' and deref: f += ('*',); t = t[1]
        return let(f'borrow {m} {core_ty(t, True)} {ix(h)} {core_path(("*",) + f)}', name)
    for n in b:
        k = n[0]
        if k == 'let':
            r = n[3]; q = r[0]; t = n[2]
            if q == 'none': tag(let('int 0'), 0, ['i', part(t[1])], n[1])
            elif q == 'take' and r[1][0] == 'v' and not r[2]:   # the variable has no pointers any more
                let(f'move {ix(r[1][1])}', n[1]); y = tag(let('int 0'), 0, ['i', part(t[1])], f' {len(env)}'); o.append(f'assign {ix(r[1][1])} {ix(y)}')
            elif q == 'some': tag(held(r[1], t[1]), 1, ['i', part(t[1])], n[1])
            elif q == 'make':
                fs = ENUMS[t[1]][r[1]][1]; xs = [held(x, u) for x, u in zip(r[2], fs)]
                x = let('int 0') if not fs else let(f'pair {ix(xs[0])} {ix(xs[1])}') if len(fs) == 2 else xs[0]
                tag(x, r[1], [payload(f) for _, f in ENUMS[t[1]]], n[1])
            else:
                let({'int': lambda: f'int {r[1]}', 'add': lambda: f'add {ix(r[1])} {ix(r[2])}', 'new': lambda: f'new {core_ty(r[1], True)}',
                     'move': lambda: f'clone {ix(r[1])} 0' if copies(t) else f'move {ix(r[1])}', 'copy': lambda: f"{'clone' if t[0] == 'q' else 'copy'} {pl(r[1], r[2])}", 'clone': lambda: f'clone {pl(r[1], r[2])}',
                     'borrow': lambda: f'borrow {r[1]} {core_ty(r[2], True)} {pl(r[3], r[4])}', 'item': lambda: f'item {r[1]} {core_ty(r[2], True)} {pl(r[3], r[4])} {ix(r[5])}',
                     'pop': lambda: f'pop {pl(r[1], r[2])}', 'len': lambda: f'len {pl(r[1], r[2])}', 'pair': lambda: f'pair {ix(r[1])} {ix(r[2])}',
                     'take': lambda: f'take {part(t[1])} {pl(r[1], r[2])}'}[q](), n[1])
        elif k == 'call':
            o.append(f"call {ids[n[2].name]} {len(n[3])} {' '.join(map(ix, n[3]))}"); env.append(n[1] or ' ')
        elif k == 'assign': o.append(f'assign {ix(n[1])} {ix(n[2])}')
        elif k in ('store', 'push'): o.append(f'{k} {pl(n[1], n[2])} {ix(n[3])}')
        elif k == 'block': o.append('block ' + core(n[1], ids, env))
        elif k == 'if': o.append(f'if {ix(n[1])} {core(n[2], ids, env)} {core(n[3], ids, env)}')
        elif k == 'while': o.append(f'while {ix(n[1])} {core(n[2], ids, env)}')
        elif k == 'unwrap':
            _, m, x, t, y, _, b2 = n; u = t[1]
            if m == 'own' or copies(u):
                if m != 'own' or copies(u): x = let(f"clone {pl(*x) if m != 'own' else ix(x) + ' 0'}")
                h = f' {len(env)}'
                go = lambda: (let(f'unbox {ix(h)}', y) if u in BOXED else None, body(b2))
                o.append(f"when {ix(x)} ; stop skip {sub([h if u in BOXED else y], go)}")
            else:
                h = f' {len(env)}'
                go = lambda: (look(m, h, (), u, True, y), body(b2))
                o.append(f'peek {m} i {part(u)} {pl(*x)} ; stop skip {sub([h], go)}')
        elif k == 'when':
            _, (m, _), x, t, names, *bs = n; l = [payload(f) for _, f in ENUMS[t[1]]]
            def arm(i, h):
                fs = ENUMS[t[1]][i][1]; ys = names[i]
                if m != 'own':
                    for j, (y, u) in enumerate(zip(ys, fs)): look(m, h, (j,) if len(fs) == 2 else (), u, False, y)
                else:
                    if len(fs) == 2: o.append(f'split {ix(h)}'); hs = [f' {len(env)}', f' {len(env) + 1}']; env.extend(hs)
                    else: hs = [h]
                    for z, y, u in zip(hs, ys, fs): let(f'unbox {ix(z)}' if u in BOXED else f'move {ix(z)}', y)
                body(bs[i])
            def pick(i, h):
                """Look at case `i` and the ones after it. `h` is a variable, or a place."""
                if i == len(l) - 1: return arm(i, h)
                w = f'when {ix(h)}' if m == 'own' else f'peek {m} {l[i]} {cases(l[i + 1:])} ' + (pl(*h) if i == 0 else ix(h) + ' 1 *')
                v = f' {len(env)}'
                o.append(f'{w} {sub([v], lambda: arm(i, v))} {sub([v], lambda: pick(i + 1, v))}')
            pick(0, x)
    return ' '.join('; ' + x for x in o) + ' skip'

def drop(b, gone):
    o = []
    for n in b:
        if any(n == g for g in gone): continue
        o.append(tuple(drop(x, gone) if isinstance(x, list) and n[0] != 'call' else x for x in n))
    return o

def nodes(b):
    for n in b:
        yield n
        for x in n:
            if isinstance(x, list) and n[0] != 'call': yield from nodes(x)

def unwrap(b, g):
    o = []
    for n in b:
        if n == g: o += next(x for x in n if isinstance(x, list)); continue
        o.append(tuple(unwrap(x, g) if isinstance(x, list) and n[0] != 'call' else x for x in n))
    return o

def shrink(kraken, lean, f, ast, want, end):
    """Remove statements while the two checkers still disagree in the same way, until the time `end`."""
    def same(a):
        try: c = core_prog(a)
        except Unknown: return False
        l = subprocess.run([lean], input=c + '\n', capture_output=True, text=True).stdout.split(' ')
        if l[:len(want)] != want: return False
        open(f, 'w').write(Kr(a).text()[0])
        return subprocess.run([kraken, 'check', f], capture_output=True, timeout=20).returncode == 0
    again = True
    while again:
        again = False
        tries = [lambda f=f: ast.map(lambda b: b, [f]) for f in ast.fns]
        for b in ast.bodies()[::-1]:
            for n in list(nodes(b))[::-1]:
                tries.append(lambda n=n: ast.map(lambda b: drop(b, [n])))
                if n[0] in ('block', 'if', 'while', 'when', 'unwrap'): tries.append(lambda n=n: ast.map(lambda b: unwrap(b, n)))
        for t in tries:
            if time.time() > end: again = False; break
            a = t()
            if same(a): ast = a; again = True; break
    open(f, 'w').write(Kr(ast).text()[0])
    return ast

def main():
    kraken, lean, out = map(os.path.abspath, sys.argv[1:4]); seed, count = int(sys.argv[4]), int(sys.argv[5])
    os.makedirs(out, exist_ok=True)
    why = Counter()
    def make(sd):
        ast = Gen.whole(sd); f = f'{out}/{sd}.kr'
        (shorten if '-f' in sys.argv else one_way)(ast, random.Random(sd + 1))
        for _ in range(90):
            k = Kr(ast); text, base = k.text(); open(f, 'w').write(text)
            try: c = subprocess.run([kraken, 'check', f], capture_output=True, text=True, timeout=20)
            except subprocess.TimeoutExpired: return sd, f'SLOW: checking {f} took over 20 seconds'
            if c.returncode == 0: return sd, ast
            if c.returncode != 1 or 'panicked' in c.stderr: return sd, 'CRASH ' + c.stderr[:300]
            for e in re.findall(r'error: (.*)', c.stderr): why[re.sub(r'`[^`]*`', '`_`', e)] += 1
            ls = {int(x) - base for x in re.findall(r'--> [^\n]*?:(\d+):\d+', c.stderr)}
            gone = [k.at[l] for l in ls if l in k.at]
            if not gone: return sd, 'STUCK ' + c.stderr[:300]
            ast = ast.map(lambda b: drop(b, gone), [f for f in gone if isinstance(f, Fn)])
        return sd, 'STUCK after 90 tries'
    with cf.ThreadPoolExecutor(6) as ex: rs = list(ex.map(make, range(seed, seed + count)))
    good = [(sd, a) for sd, a in rs if isinstance(a, Prog)]
    for sd, a in rs:
        if isinstance(a, str): print(sd, a)
    x = subprocess.run([lean], input='\n'.join(core_prog(a) for _, a in good) + '\n', capture_output=True, text=True)
    res = x.stdout.split('\n'); tally = Counter()
    for (sd, a), l in zip(good, res):
        w = l.split(' ', 2); tally[' '.join(w[:2])] += 1
        if w[0] == 'accept' and w[1] in ('clean', 'stop'): os.remove(f'{out}/{sd}.kr')
        else: print(sd, l)
    if '-s' in sys.argv:
        bad = [(sd, a, l.split(' ')) for (sd, a), l in zip(good, res) if not l.startswith('accept') or l.split(' ')[1] in ('fault', 'leak')]
        end = time.time() + 20
        with cf.ThreadPoolExecutor(6) as ex:
            for sd, a, l in ex.map(lambda b: (b[0], shrink(kraken, lean, f'{out}/{b[0]}.kr', b[1], b[2][:1] if b[2][1] not in ('fault', 'leak') else b[2][:2], end), b[2]), bad):
                print(f'\n--- {sd} {" ".join(l[:2])}'); print(Kr(a).text()[0].split('}\n', len(STRUCTS) + len(ENUMS))[-1])
    print(sum(len(a.fns) for _, a in good), 'functions,', sum(n[0] == 'call' for _, a in good for b in a.bodies() for n in nodes(b)), 'calls')
    print(len(good), 'programs that the real compiler accepts;', sum(len(core_prog(a).split(';')) for _, a in good) // max(1, len(good)), 'statements each')
    print('proven checker:', dict(tally))
    if '-v' in sys.argv:
        for e, n in why.most_common(40): print(n, e)
main()
