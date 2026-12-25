#!/usr/bin/env python3
"""Test the real compiler against the proven checker.

    python3 compare.py <kraken> <compare> <output folder> <seed> <count>

Makes random programs. Each one is trimmed until the real compiler accepts it. The proven checker
should then accept it too. If it doesn't, one of the two is wrong, or the proven checker is stricter
in that case; the program is saved so a person can look.

Programs also have random functions, and some of them are methods. Both checkers look at a call from its signature alone.

The programs use structs, enums, `T?`, recursive types, lists, and both kinds of pointer. Every third
program has no enums and no `T?`. Two of every five also have strings and maps.

Options: -f gives every function `from` lists that may leave something out, -s shrinks each program that differs (for 20 seconds in all) and prints it, -v counts the compiler's error messages.
"""
import concurrent.futures as cf, os, random, re, subprocess, sys, threading, time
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
def dic(k, v): return ('k', k, v)
STR = ('s',)                # `str`
VIEW = ref(STR)             # `&str`
P, Q, R, S, M, T, W, H, N, K, C, V, O, U, A, B, D, J, G = (('p', n) for n in 'PQRSMTWHNKCVOUABDJG')
E, X, Y, Z = (('e', n) for n in 'EXYZ')
LP, LR, LRR, LML, LM = own(P), own(RL), own(R), own(ML), own(M)
OL, OR, ON, OM = opt(L), opt(RL), opt(N), opt(ML)
F, NP, KR, PR, FQ = (('p', n) for n in ('F', 'NP', 'KR', 'PR', 'FQ'))
class Table(dict):
    """`P_` is the type of `self` inside `close`: it has the fields of `P`, but nothing has to close it any more."""
    def __missing__(s, k):
        if k[-1:] != '_': raise KeyError(k)
        return s[k[:-1]]
# N, K, C, V, A, J, Z, NP and KR are recursive.
STRUCTS = Table({'P': (L, I), 'Q': (LL, L), 'R': (RL, L), 'S': (P, LP),
           'M': (ML, ML), 'T': (mut(P), RL), 'W': (mut(M), L), 'H': (LR, ML),
           'N': (L, ON), 'K': (L, own(K)), 'C': (L, opt(mut(C))), 'V': (RL, opt(V)), 'O': (OL, OR), 'U': (OM, E), 'A': (L, opt(ref(A))), 'B': (mut(E), ref(Z)),
           'D': (dic(I, L), VIEW), 'J': (L, dic(I, J)), 'G': (mut(dic(VIEW, L)), STR),
           'F': (mut(LR), RL), 'NP': (P, opt(NP)), 'KR': (R, own(KR)), 'PR': (P, R), 'FQ': (F, opt(Q))})
ENUMS = {'E': (('E1', (L,)), ('E2', (L, L)), ('E3', ())), 'X': (('X1', (RL,)), ('X2', (RL, L))),
         'Y': (('Y1', (ML,)), ('Y2', ())), 'Z': (('Z1', (L,)), ('Z2', (Z, Z)), ('Z3', ()))}
NAMES = [N, K, C, V, A, Z, J, NP, KR]     # the types that the small language has to look up by name
FAILS = True                # make functions that can fail
BOXED = {N, V, Z, NP}       # types that would have themselves inline, so Kraken puts them in a box
PLAIN = [L, L, LL, LL, LP, LR, P, P, Q, R, S, LRR]
MUTS = [M, M, T, W, W, H, LML, LM]   # values with a `&mut` in them
RICH = [E, E, X, Z, Z, OL, OL, OR, ON, N, N, K, V, A, A, O, own(E), own(OL), own(Z), own(N)]
RICH_MUTS = [Y, Y, C, U, OM, B, B, own(Y)]
DICS = [dic(I, L), dic(I, L), dic(I, RL), dic(I, RL), dic(STR, L), dic(STR, P), dic(STR, VIEW), dic(VIEW, L), dic(VIEW, L),
        dic(VIEW, I), dic(VIEW, VIEW), dic(I, LL), dic(I, N), dic(I, E), J, J, D]
DIC_MUTS = [dic(I, ML), dic(I, ML), dic(VIEW, ML), dic(STR, M), G, G]
STRS = [STR, STR, own(STR), own(VIEW)]
CAN = [*'PQRSMTHWOUGDBFFF', 'PR', 'FQ']    # the structs that can get an `auto fn close(self)`. Closing an `F` can store its pointer in its list
OP, OF = opt(P), opt(F)
HOLD, HOLD_MUTS = [NP, NP, KR, OP, OP, own(OP), LRR, PR, PR, own(PR)], [F, F, F, OF, OF, own(F), W, FQ, FQ, own(FQ)]   # more types for programs where something closes
class Now(threading.local):
    """About the program that this thread works on: the structs that close themselves, those that are generic, and the
    types of its variables. `half`: a struct may have a field that closes itself next to one with pointers that doesn't.
    The proven checker often refuses that, so it is rare."""
    closers = (); generic = (); types = {}; half = False
now = Now()
MAPS = sorted({t for t in DICS + DIC_MUTS + [dic(I, J)] if t[0] == 'k'}, key=repr)

def kr(t):
    if t == I: return 'int'
    if t[0] in 'pe': n = t[1].rstrip('_'); return f"{n}[{', '.join(map(kr, STRUCTS[n]))}]" if n in now.generic else n
    if t == STR: return 'str'
    if t[0] == 'k': return f'[{kr(t[1])}: {kr(t[2])}]'
    if t[0] == 'q': return kr(t[1]) + '?'
    return {'o': '[%s]', 'r': '&%s', 'm': '&mut %s'}[t[0]] % (f'({kr(t[1])})' if t[0] in 'rm' and t[1][0] == 'q' else kr(t[1]))
def core_ty(t, held=False):
    """The type in the small language. `held`: it is right inside a list, a box or a pointer."""
    if t == I: return 'i'
    if t == STR: return 'o i'
    if t[0] == 'k': return 'o ' + entry(t)
    if held and t in NAMES: return f'n {NAMES.index(t)}'
    if t[0] == 'p': return (f'p d {now.closers.index(t[1])} ' if t[1] in now.closers else '') + 'p %s %s' % tuple(map(core_ty, STRUCTS[t[1]]))
    if t[0] == 'e': return cases([payload(fs) for _, fs in ENUMS[t[1]]])
    if t[0] == 'q': return f's i {part(t[1])}'
    return t[0] + ' ' + core_ty(t[1], True)
def entry(t):
    """A key and a value of a map. A value of a recursive type is in a box here."""
    return f"p {core_ty(t[1])} {'b ' + core_ty(t[2], True) if t[2] in NAMES else core_ty(t[2])}"
def part(t):
    """A type inside an enum or a `T?`."""
    return 'b ' + core_ty(t, True) if t in BOXED else core_ty(t)
def payload(fs): return 'i' if not fs else part(fs[0]) if len(fs) == 1 else f'p {part(fs[0])} {part(fs[1])}'
def cases(l): return l[0] if len(l) == 1 else f's {l[0]} {cases(l[1:])}'
def fields(t):
    """The types right inside a struct, an enum, a `T?` or a map."""
    return t[1:] if t[0] == 'k' else STRUCTS[t[1]] if t[0] == 'p' else [f for _, fs in ENUMS[t[1]] for f in fs] if t[0] == 'e' else [t[1]] if t[0] == 'q' else []
def has_mut(t, seen=()):
    if t in seen: return False
    return t != I and (t[0] == 'm' or t[0] in 'or' and has_mut(t[1], seen + (t,)) or any(has_mut(u, seen + (t,)) for u in fields(t)))
def closing(t, seen=()):
    """Something closes itself when a value of this type goes away."""
    if t in seen or t == I or t[0] in 'rm': return False
    return t[0] == 'p' and t[1] in now.closers or any(closing(u, seen + (t,)) for u in ([t[1]] if t[0] == 'o' else fields(t)))
def copies(t): return t == I or t[0] == 'r' or t[0] == 'q' and copies(t[1])

def paths(t, write=False, pre=()):
    """Everything that can be reached from a value without an index. '*' follows a pointer."""
    yield pre, t
    if t[0] == 'p':
        for k, u in enumerate(STRUCTS[t[1]]): yield from paths(u, write, pre + (k,))
    if t[0] == 'm' or t[0] == 'r' and not write: yield from paths(t[1], write, pre + ('*',))

class Fn:
    """`ret` and `err` are the types of the result and of the error, or None. The first parameter of a method is `self`."""
    method = closes = False
    def __init__(f, name, params, ret, err=None): f.name, f.params, f.ret, f.err, f.body, f.out, f.lists, f.tries, f.end = name, params, ret, err, [], None, None, 0, ('out', f)

class Gen:
    def __init__(g, rnd, fns=(), name='v', fn=None, muts=False, rich=False, dics=False, close=None):
        g.close = close or {}; g.muts = muts; g.rich = rich; g.dics = dics; g.r = rnd; g.plain = PLAIN + RICH * rich + (DICS + STRS) * dics; g.muts_ = MUTS + RICH_MUTS * rich + DIC_MUTS * dics; g.k = 0; g.scopes = [[]]; g.fns = list(fns); g.name = name; g.fn = fn; g.lent = []; g.loops = 0; g.leaving = 0
        if close:
            fits = lambda t: now.half or not any(u in inline(t) and x in now.closers and y not in now.closers for u, x, y in ((PR, 'P', 'R'), (FQ, 'Q', 'F')))
            g.plain = g.plain + [t for t in HOLD if fits(t)]; g.muts_ = g.muts_ + [t for t in HOLD_MUTS if fits(t)]
            for t in [('p', n) for n in now.closers]:
                l = [t] * 4 + [own(t), opt(t)]
                if has_mut(t): g.muts_ += l
                else: g.plain += l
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
    def call(g, f, keep, d=0, new=False, how=None, args=()):
        """`new`: every pointer that is passed leads to a new variable."""
        s = []; a = list(args)
        for _, t in f.params[len(a):]:
            if new and t[0] in 'rm':
                b, x = g.val(t[1], 1, True); s += b + (g.fill(t[1][1], ('v', x), (), 1) if t[1][0] == 'o' else g.fill_dic(t[1], ('v', x), ()) if t[1][0] == 'k' else []); g.lent.append((('v', x), ()))
                b, x = g.let(t, ('borrow', int(t[0] == 'm'), t[1], ('v', x), ()))
            else: b, x = g.val(t, d + 1)
            s += b; a.append(x)
        if f.err:
            how = how or ('try' if g.fn and g.fn.err == f.err and g.r.random() < .6 else 'else'); e = g.new_name(); b = []
            if how == 'else':
                g.scopes.append([(e, f.err)])
                if not flat(f.err) and g.r.random() < .8: b += g.clash([(e, f.err)], None)
                b += g.leave(); g.scopes.pop()
        n = g.fresh(f.ret, keep) if f.ret else None
        return s + [('fcall', n, f, tuple(a), how, e, b) if f.err else ('call', n, f, a)], n
    def leave(g):
        """Statements that end with a `return`, `fail`, `break` or `continue`."""
        r = g.r; g.scopes.append([]); g.leaving += 1; b = g.use() if r.random() < .3 else []
        k = r.choice(['ret'] * 2 + ['break', 'break', 'continue', 'continue'] * (g.loops > 0) + ['fail'] * 4 * bool(g.fn and g.fn.err))
        t = g.fn and (g.fn.err if k == 'fail' else g.fn.ret)
        if k in ('break', 'continue'): b.append((k,))
        elif not t: b.append((k, None))
        else: s, x = g.result(t, g.quick); b += s + [(k, x)]
        g.leaving -= 1; g.scopes.pop(); return b
    def result(g, t, make):
        """A value to return. A pointer often comes from a parameter: the caller can't use one to a local variable."""
        if flat(t) or g.r.random() < .3: return make(t)
        old = g.scopes; g.scopes = [[x for x in old[0] if x in g.fn.params], []]
        s, x = make(t); g.scopes = old; return s, x
    def quick(g, t):
        """Often a very simple value."""
        if t[0] in 'rm' or g.leaving < 2 and g.r.random() < .3: return g.val(t, 2)
        if t == I: return g.let(I, ('int', 0))
        if t[0] in 'ok': return g.let(t, ('new', t[1]))
        if t == STR: return g.let(t, ('text', ''))
        if t[0] == 'q': return g.let(t, ('none',))
        if t[0] == 'e':
            i, fs = next((i, fs) for i, (_, fs) in enumerate(ENUMS[t[1]]) if t not in fs); b = [g.quick(u) for u in fs]
            s, x = g.let(t, ('make', i, tuple(y for _, y in b)))
        else: b = [g.quick(u) for u in STRUCTS[t[1]]]; s, x = g.let(t, ('pair', b[0][1], b[1][1]))
        return [y for a, _ in b for y in a] + s, x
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
            it = g.dics and g.held_in(t[1])
            if it and r.random() < .5: return g.at(0, t, *r.choice(it), keep)
            if not o:
                a, x = g.val(t[1], d, True); b, y = g.let(t, ('borrow', 0, t[1], ('v', x), ()), keep); return a + b, y
            x = r.choice(o); g.lent += [x[3:]] * (x[0] == 'borrow'); return g.let(t, x, keep)
        if t[0] == 'm':
            o = [('borrow', 1, t[1], pl, f) for pl, f in g.places(t[1], True)]
            it = g.places(own(t[1]), True)
            if it and r.random() < .5: return g.item(1, t, *r.choice(it), keep)
            it = g.dics and g.held_in(t[1], True)
            if it and r.random() < .5: return g.at(1, t, *r.choice(it), keep)
            if not o:
                a, x = g.val(t[1], d, True); b, y = g.let(t, ('borrow', 1, t[1], ('v', x), ()), keep); return a + b, y
            x = r.choice(o); g.lent.append(x[3:]); return g.let(t, x, keep)
        o = []
        cl = g.places(t); pp = g.places(own(t), True); mv = [n for n, u in g.vars() if u == t]
        tk = [x for x in g.places(t, True) if not (x[0][0] == 'd' and not x[1])] if t[0] == 'q' else []   # `(*p).take()` isn't Kraken
        if cl and not has_mut(t) and not closing(t): o += ['clone'] * 2
        if pp and g.leaving < 2: o += ['pop'] * 2
        if mv: o += ['move'] * 2
        if tk: o += ['take'] * 3
        if t[0] in 'ok': o += ['new'] * 2
        elif t == STR: o += ['text'] * 2
        elif t[0] == 'q': o += ['none'] + ['some'] * 3 * (d < 3)
        elif t[0] == 'e': o += ['make'] * 3
        elif d < 3: o += ['pair'] * 2
        k = r.choice(o or ['none' if t[0] == 'q' else 'pair'])
        if k == 'text': return g.let(t, ('text', r.choice(['a', 'a', 'a', 'b', ''])), keep)
        if k == 'take': return g.let(t, ('take', *r.choice(tk)), keep)
        if k == 'none': return g.let(t, ('none',), keep)
        if k == 'some': a, x = g.val(t[1], d + 1); b, y = g.let(t, ('some', x), keep); return a + b, y
        if k == 'make':
            q = [i for i, (_, fs) in enumerate(ENUMS[t[1]]) if d < 2 or t not in fs]
            i = r.choice(q); s = []; xs = []
            for u in ENUMS[t[1]][i][1]: a, x = g.val(u, d + 1); s += a; xs.append(x)
            a, y = g.let(t, ('make', i, tuple(xs)), keep); return s + a, y
        if k == 'clone': pl, f = r.choice(cl); return g.let(t, ('copy' if copies(t) else 'clone', pl, f), keep)
        if k == 'pop': pl, f = r.choice(pp); s = g.fill(t, pl, f, d); a, n = g.pop(t, pl, f, keep); return s + a, n
        if k == 'move': return g.let(t, ('move', r.choice(mv)), keep)
        if k == 'new':
            s, n = g.let(t, ('new', t[1]), keep)
            if t[0] == 'k': return s + (g.fill_dic(t, ('v', n), (), d) if d < 2 else []), n
            if d < 2 and r.random() < (.9 if g.close else .5):
                a, x = g.val(t[1], d + 1); s += a + [('push', ('v', n), (), x)]
            return s, n
        A, B = STRUCTS[t[1]]
        a, x = g.val(A, d + 1); b, y = g.val(B, d + 1); c, z = g.let(t, ('pair', x, y), keep)
        return a + b + c, z
    def pop(g, t, pl, f, keep=False): b = g.leave(); n = g.fresh(t, keep); return [('pop', n, t, pl, f, b)], n
    def item(g, m, t, pl, f, keep):
        s = g.fill(t[1], pl, f, 1); a, i = g.let(I, ('int', 0)); b, n = g.let(t, ('item', m, t[1], pl, f, i), keep); return s + a + b, n
    def fill(g, t, pl, f, d):
        """Often put something in a list before it is used, so that fewer programs stop at an empty list."""
        if d > 1 or g.r.random() < (.1 if g.close else .5) or (pl, f) not in g.places(own(t), True): return []
        s, x = g.val(t, d + 1); return s + [('push', pl, f, x)]
    def key(g, t, new=False):
        """A key for a map with keys of type `t`, and its type. It is often one that is in the map. `new`: it goes into the map."""
        r = g.r
        if t == I: return (*(g.let(I, ('int', 0)) if r.random() < .8 else g.val(I)), I)
        if t == STR and not new:
            q = [(n, u) for n, u in g.vars() if u in (STR, VIEW)]
            if q and r.random() < .6: return [], *r.choice(q)
            t = VIEW
        q = [n for n, u in g.vars() if u == t]
        if q and r.random() < .3: return [], r.choice(q), t   # it may be used again, although a `str` has moved into the map
        if r.random() < .4: return (*g.val(t, 2), t)
        s, x = g.let(STR, ('text', 'a'), t == VIEW)
        if t == STR: return s, x, t
        g.lent.append((('v', x), ())); b, y = g.let(t, ('borrow', 0, STR, ('v', x), ())); return s + b, y, t
    def held_in(g, v, write=False):
        """The maps that have values of type `v`."""
        return [(t, *x) for t in MAPS if t[2] == v for x in g.places(t, write)]
    def at(g, m, t, dt, pl, f, keep):
        """`&d[k]` or `&mut d[k]`."""
        s = g.fill_dic(dt, pl, f); a, x, kt = g.key(dt[1]); g.lent.append((pl, f))
        b, n = g.let(t, ('at', m, dt, pl, f, x, kt), keep); return s + a + b, n
    def set(g, t, pl, f, d=1):
        """`d[k] = v`"""
        a, x, _ = g.key(t[1], True); b, y = g.val(t[2], d + 1); return a + b + [('set', t, pl, f, x, y)]
    def fill_dic(g, t, pl, f, d=1):
        """The same as `fill`, for a map."""
        return g.set(t, pl, f, d) if g.r.random() < .6 and (pl, f) in g.places(t, True) else []
    def dic(g, d):
        """Do something with a map."""
        r = g.r; s = []; q = [(t, *x) for t in MAPS for x in g.places(t, True)]
        if q and r.random() < .8: t, pl, f = r.choice(q)
        else: t = r.choice([t for t in g.plain + g.muts_ * g.muts if t[0] == 'k']); s, x = g.val(t, 0, True); pl, f = ('v', x), ()
        k = r.choice(['get'] * 4 + ['set', 'set', 'has', 'out', 'out'] + ['remove'] * 3)
        if k == 'set': return s + g.set(t, pl, f, 0)
        if k == 'out':   # move or copy the whole map, change what it points at, and use it
            s += g.fill_dic(t, pl, f); o = [('move', pl[1])] * (pl[0] == 'v' and not f) + [('clone', pl, f)] * (not has_mut(t) and not closing(t))
            if not o: return s
            a, x = g.let(t, r.choice(o), True); return s + a + g.clash([(x, t)], None)
        s += g.fill_dic(t, pl, f); a, x, kt = g.key(t[1]); s += a
        if k == 'has': return s + g.let(I, ('has', t, pl, f, x, kt))[0]
        if k == 'get': g.lent.append((pl, f))
        u = ref(t[2]) if k == 'get' else t[2]; a, o = g.let(opt(u), (k, t, pl, f, x, kt), True); s += a
        if r.random() < .2: return s
        if r.random() < .3: s += g.set(t, pl, f)
        y = g.new_name(); b = g.leave()
        if k == 'get' and copies(t[2]) and t[2] != I and r.random() < .6:   # copy the pointer that is in the map
            g.scopes.append([(y, u)]); c, x = g.let(t[2], ('copy', ('d', y), ()), True); c += g.clash([(x, t[2])], None); g.scopes.pop()
        else: c = g.branch([(y, u)], r.randint(0, 3), d - 1, ((pl, f), t, 1))
        return s + [('unwrap', 'own', o, opt(u), y, u, c, b)]
    def use(g):
        q = [x for t in g.plain if t[0] in 'oks' for x in g.places(t)]
        if not q: return []
        d = [x for x in q if x[0][0] == 'd' or '*' in x[1]]
        return g.let(I, ('len', *g.r.choice(d if d and g.r.random() < .5 else q)))[0]
    def body(g, n, d, uses=0):
        g.scopes.append([]); b = [x for _ in range(uses) for x in g.use()]
        b += [x for _ in range(n) for x in g.stmt(d)]
        if g.close: b += g.early()
        if g.r.random() < (.2 if g.fn or g.loops else .1): b += g.leave()
        g.scopes.pop(); return b
    def early(g):
        """Close some of this block's variables before it ends, or only in one branch. What they point at is free then."""
        r = g.r; b = []
        for n, t in [x for x in g.scopes[-1] if x[1][0] == 'p' and x[1][1] in g.close and r.random() < .4]:
            g.scopes[-1].remove((n, t)); shut = g.call(g.close[t[1]], False, args=[n])[0]
            more = lambda: [x for _ in range(r.randint(0, 2)) for x in g.stmt(0)]
            if r.random() < .6: b += shut + more(); continue
            s, c = g.let(I, ('int', r.choice([0, 1]))); g.scopes.append([]); shut += more(); g.scopes.pop()
            b += s + [('if', c, shut, []) if r.random() < .5 else ('if', c, [], shut)] + more()
        return b
    def branch(g, names, n, d, at=None):
        """A block that starts with some new variables. They can't be changed, so often move them first."""
        g.scopes.append(list(names)); b = []
        for p, t in names:
            if t[0] not in 'rmi' and g.r.random() < .5: b += g.let(t, ('move', p), True)[0]; g.scopes[-1].remove((p, t))
            elif g.r.random() < .3: b += g.use()
        if g.r.random() < .4: b += g.clash([x for x in names if x in g.scopes[-1]], at)
        b += [x for _ in range(n) for x in g.stmt(d)] + g.use()
        if g.r.random() < (.2 if g.fn or g.loops else .1): b += g.leave()
        g.scopes.pop(); return b
    def clash(g, names, at):
        """Change what was opened, or a list, and then use the new variables."""
        s = []; q = g.places(L, True); lent = [x for x in g.lent[-8:] if x in q]
        if lent and g.r.random() < .7: q = lent
        if at and at[1][0] == 'e' and g.r.random() < .4: s.append(g.when(*at, lambda *_: []))
        elif g.dics and g.r.random() < .8 and (ds := [(t, *x) for t in [L, STR, *MAPS] for x in g.places(t, True) if x in g.lent[-8:]]):
            s = [y for x in g.r.sample(ds, min(2, len(ds))) for y in g.change(*x)]
        elif at and at[0] in g.places(at[1], True) and g.r.random() < .5:
            (pl, f), t = at[:2]; s, y = g.val(t, 2); s.append(('store', pl, f, y) if pl[0] == 'd' or f else ('assign', pl[1], y))
        else:
            for pl, f in g.r.sample(q, min(3, len(q))): a, y = g.val(I); s += a + [('push', pl, f, y)]
        for n, t in names:
            u = [('len', ('d', n) if f[:1] == ('*',) else ('v', n), f[f[:1] == ('*',):]) for f, w in paths(t) if w in (L, STR)]
            s += g.let(I, g.r.choice(u))[0] if u else g.let(ref(t), ('borrow', 0, t, ('v', n), ()))[0]
        return s
    def change(g, t, pl, f):
        """Change a list, a map or a string."""
        if t == L: s, x = g.val(I); return s + [('push', pl, f, x)]
        if t == STR:
            if pl[0] == 'v' and not f and g.r.random() < .5: return g.let(t, ('move', pl[1]))[0]
            s, x = g.let(t, ('text', 'b')); return s + [('store', pl, f, x) if pl[0] == 'd' or f else ('assign', pl[1], x)]
        if g.r.random() < .5: return g.set(t, pl, f)
        s, x, kt = g.key(t[1]); return s + g.let(opt(t[2]), ('remove', t, pl, f, x, kt))[0]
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
        r = g.r; kinds = sorted({t for t in RICH + (RICH_MUTS if g.muts else []) + (HOLD + HOLD_MUTS * g.muts if g.close else []) if t[0] in 'eq' and g.may(t)}, key=repr)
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
            y = g.new_name(); b = g.leave(); return s + [('unwrap', m, x, t, y, seen(t[1]), g.branch([(y, seen(t[1]))], r.randint(1, 4), d - 1, m != 'own' and (x, t, m)), b)]
        return s + [g.when(x, t, m, lambda ys, fs: g.branch([(y, seen(u)) for y, u in zip(ys, fs)], r.randint(0, 3), d - 1, m != 'own' and (x, t, m)))]
    def taken(g, d):
        """Put a pointer in an enum or a `T?`, maybe in a struct, and take it out again."""
        s, p = g.val(ML)
        if g.r.random() < .4:
            a, y = g.let(Y, ('make', 0, (p,)), True)
            return s + a + [g.when(y, Y, 'own', lambda ys, fs: g.branch(list(zip(ys, fs)), g.r.randint(0, 2), d - 1))]
        a, o = g.let(OM, ('some', p), True); s += a; pl = (('v', o), ())
        if g.r.random() < .5: a, e = g.val(E, 2); b, u = g.let(U, ('pair', o, e), True); s += a + b; g.scopes[-1].remove((o, OM)); pl = (('v', u), (0,))
        a, x = g.let(OM, ('take', *pl), True); y = g.new_name(); b = g.leave()
        return s + a + [('unwrap', 'own', x, OM, y, ML, g.branch([(y, ML)], g.r.randint(0, 2), d - 1), b)]
    def when(g, x, t, m, branch):
        names = tuple(tuple(g.new_name() for _ in fs) for _, fs in ENUMS[t[1]])
        given = m != 'own' and g.behind(*x) == (m, t) and g.r.random() < .5   # `when p` instead of `when &mut *p`
        return ('when', (m, given), x, t, names, *(branch(ys, fs) for ys, (_, fs) in zip(names, ENUMS[t[1]])))
    def shut(g):
        """Close a variable early, or give one a new value that is made from its old one."""
        r = g.r; vs = [(n, t) for n, t in g.vars() if t[0] == 'p']
        q = [x for x in vs if x[1][1] in g.close]
        if q and r.random() < .5: n, t = r.choice(q); return g.call(g.close[t[1]], False, args=[n])[0]
        q = [x for x in vs if any(u[0] == 'm' for u in STRUCTS[x[1][1]])]
        if not q: return []
        n, t = r.choice(q); s = []; xs = []
        for k, u in enumerate(STRUCTS[t[1]]):
            a, x = g.let(u, ('borrow', int(u[0] == 'm'), u[1], ('v', n), (k, '*'))) if u[0] in 'mr' and r.random() < .6 else g.val(u)
            s += a; xs.append(x)
        a, z = g.let(t, ('pair', *xs)); return s + a + [('assign', n, z)]
    def closing_body(g, f):
        """What `close` does. It changes and reads what `self` has, and may store one of its pointers."""
        (me, t), = f.params; g.scopes = [[(me, t)]]; b = []; r = g.r
        for p, u in paths(t, True):
            if u[0] == 'o' and g.may(u) and r.random() < .5:
                a, x = g.val(u[1], 1); b += a + [('push', *((('d', me), p[1:]) if p[:1] == ('*',) else (('v', me), p)), x)]
        for p, u in paths(t):
            if u in (L, STR) and r.random() < .7: b += g.let(I, ('len', ('v', me), p))[0]
        return b + g.body(r.randint(0, 2), 1)
    def may(g, t, seen=()):
        """`close` of one struct can only make values of the structs before it, or it could go on forever."""
        if t in seen or t == I: return True
        if t[0] == 'p' and t[1] in now.closers and t[1] not in g.close: return False
        return all(g.may(u, seen + (t,)) for u in ([t[1]] if t[0] in 'orm' and len(t) > 1 else fields(t)))
    def stmt(g, d):
        r = g.r
        if g.close and r.random() < .1: return g.shut()
        if d and g.rich and g.muts and r.random() < .06: return g.taken(d)
        if d and g.rich and r.random() < .22: return g.open(d)
        if d and g.dics and r.random() < .22: return g.dic(d)
        k = r.random()
        if d and k < .22:
            h = r.choice(['block', 'if', 'if', 'while', 'while'])
            n = r.randint(2, 5)
            if h == 'block': return [('block', g.body(n, d - 1))]
            if h == 'if':
                s, c = g.let(I, ('int', r.choice([0, 1]))); return s + [('if', c, g.body(n, d - 1), g.body(r.randint(0, 3), d - 1))]
            s, c = g.let(I, ('int', 2)); g.loops += 1; b = g.body(n, d - 1, r.randint(0, 3)); g.loops -= 1
            s1, m = g.let(I, ('int', -1)); s2, e = g.let(I, ('add', c, m))
            return s + [('while', c, s1 + s2 + [('assign', c, e)] + b)]
        if k < .5:
            t = r.choice(g.plain + [ref(r.choice(g.plain)), ref(L), mut(r.choice(g.plain)), mut(r.choice([L, LL, LR, P])), mut(r.choice(g.plain)), RL])
            if g.muts and r.random() < .5: t = r.choice(g.muts_ + [ref(r.choice(g.muts_)), mut(r.choice(g.muts_)), mut(r.choice(g.muts_)), mut(ML), ML])
            return g.val(t, 0, True)[0]
        if k < .62: return g.use()
        q = g.fns
        if k < .74 and q:
            f = r.choice(q + [f for f in q if f.err and not flat(f.err)] * 2); s, n = g.call(f, True, new=r.random() < .5)
            return s + (g.clash([(n, f.ret)], None) if n and not flat(f.ret) and r.random() < (.8 if f.err else .5) else [])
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
            b, x = g.pop(e, ('d' if g.fn.params[1][1][0] == 'm' else 'v', x), ()); s += b
        q = [f for f in g.fns if [u for _, u in f.params] == [mut(t), e] and not f.ret]
        if q and r.random() < .5: b, m = g.let(mut(t), ('borrow', 1, t, dst, ())); return s + b + [('call', None, r.choice(q), [m, x])]
        return s + [('push', dst, (), x)]
    @staticmethod
    def function(rnd, k, fns, muts=False, rich=False, dics=False, close=None):
        r = rnd; ps = [L, LL, P, ref(L), ref(LL), ref(P), RL, mut(L), mut(L), mut(LL), mut(LL), mut(P), mut(LR), mut(R), mut(LP), mut(LRR), R, LR, I]
        rets = [None, None, L, L, LL, P, RL, RL, mut(L), R, LR]
        if muts:
            ps += [M, W, T, H, mut(M), mut(M), mut(W), mut(T), mut(H), ref(M), ref(W), ref(H), mut(LML), mut(LM), LML, ML, ML, ML, RL, RL, mut(ML)]
            rets += [ML, ML, ML, ML, RL, RL, M, mut(P), mut(M), H]
        if rich:
            ps += [E, ref(E), mut(E), X, mut(X), N, ref(N), mut(N), mut(K), Z, ref(Z), mut(Z), V, mut(V), A, ref(A), ref(A), mut(A), OL, OR, mut(OL), mut(O), mut(OR)]
            rets += [E, X, N, Z, OL, OL, OR, OR, V, mut(E), mut(N)]
            if muts: ps += [Y, mut(Y), OM, mut(U), mut(OM), ref(C), ref(C)]; rets += [Y, OM, OM]
        if dics:
            maps = [dic(I, L), dic(I, RL), dic(STR, L), dic(STR, VIEW), dic(VIEW, L), dic(VIEW, VIEW)]
            ps += [VIEW, VIEW, VIEW, STR, mut(STR), mut(own(VIEW)), ref(J), mut(J), D, mut(D), *maps, *map(ref, maps), *map(mut, maps), *map(mut, maps)]
            rets += [VIEW, VIEW, VIEW, STR, opt(RL), opt(VIEW), D, dic(I, RL), dic(VIEW, L), mut(dic(I, L))]
            if muts: ps += [dic(I, ML), mut(dic(I, ML)), mut(dic(STR, M)), ref(dic(I, ML)), G, mut(G)]; rets += [G, dic(I, ML)]   # not `[&str: &mut [int]]`, see the README
        if close: ps += [P, R, NP, OP, KR, mut(NP), mut(R), mut(OP), Q]; rets += [P, R, NP, OP, R]
        for t in [('p', n) for n in now.closers]:
            if muts or not has_mut(t): ps += [t, t, t, mut(t), mut(t), ref(t), opt(t), own(t)]; rets += [t, t, t, opt(t), own(t)]
        if close and muts: ps += [F, F, F, M, M, H, T, mut(F), mut(F), ref(F), mut(own(F)), OF, mut(OF)]; rets += [F, F, M, OF, H]
        f = Fn(f'f{k}', [(f'f{k}_p{i}', r.choice(ps)) for i in range(r.randint(1, 3))], r.choice(rets))
        mixes = r.random() < (.15 if muts else .3)
        if mixes:
            c = r.choice([LL, LL, LP, LR]); e = c[1]
            f.params = [(f'f{k}_p0', r.choice([c, c, ref(c), mut(c)])), (f'f{k}_p1', r.choice([e, e, e, mut(c)]))]; f.ret = r.choice([None, None, None, L])
        if FAILS and not mixes and r.random() < .5: f.err = r.choice([h.err for h in fns if h.err] * 3 + [L, E if rich else P, RL, RL, OL if rich else I] + [ML, ML] * muts + [STR, VIEW, VIEW] * dics + [f.ret] * 6 * bool(f.ret and not flat(f.ret)))
        q = [h for h in fns if h.err]; h = q and not mixes and r.random() < .4 and r.choice(q)
        if h: f.err = h.err; f.params = [(f'f{k}_p{i}', t) for i, (_, t) in enumerate(h.params)]
        g = Gen(rnd, fns, f'f{k}_v', f, muts, rich, dics, close); g.scopes[0] += f.params
        if h: f.body += g.call(h, True, how='try')[0]   # pass the parameters on
        if mixes: f.body += g.store_param(*[p for p, _ in f.params]); g.scopes[0].clear(); f.tries = 9   # its parameters are used up
        for p, t in f.params if not mixes else []:   # a parameter can't be changed itself, so often move it to a variable
            if t[0] in 'opeqks' and r.random() < .6: f.body += g.let(t, ('move', p), True)[0]; g.scopes[0].remove((p, t))
        for _ in range(r.randint(1, 4)): f.body += g.stmt(1)
        own_data = [(p, t[1]) for p, t in f.params if t in (mut(R), mut(own(R)))]
        if own_data and not mixes and r.random() < .15:   # store a pointer to a parameter's own data in that parameter
            p, t = r.choice(own_data)
            if t == R:
                b, x = g.let(RL, ('borrow', 0, L, ('d', p), (1,))); f.body += b + [('store', ('d', p), (0,), x)]
        if f.ret: b, f.out = g.result(f.ret, g.val); f.body += b
        return f
    @staticmethod
    def whole(seed, close=False):
        """With `close`, some of the structs close themselves."""
        rnd = random.Random(seed); fns = []; muts = seed % 4 != 0; rich = seed % 3 != 0; dics = seed % 5 in (1, 2); shut = {}; now.closers = now.generic = ()
        if close:
            muts = seed // 7 % 4 != 0; some = rnd.sample(CAN, rnd.randint(2, 7)) + rnd.choice([[], [], ['P', 'R'], ['F', 'Q']])   # both fields of a `PR` or an `FQ`
            now.closers = tuple(sorted(sorted(set(some)), key=lambda _: rnd.random()))
            now.generic = tuple(n for n in now.closers if rnd.random() < .2); now.half = rnd.random() < .05
            for n in now.closers:
                f = shut[n] = Fn('close_' + n, [(f'c{n}_self', ('p', n + '_'))], None, None if n in now.generic else rnd.choice([None] * 5 + [STR, E, L]))
                f.method = f.closes = True; f.lists = {f'c{n}_self': [], 'return': None, 'fail': None}
        for k in range(rnd.randint(0, 5)): fns.append(Gen.function(rnd, k, fns, muts, rich, dics, shut))
        main = Gen(rnd, fns, muts=muts, rich=rich, dics=dics, close=shut).program(); before = {}
        for n, f in shut.items():
            if n not in now.generic:
                g = Gen(rnd, (), f'c{n}_v', f, muts, rich, dics, before); g.plain = [t for t in g.plain if g.may(t)]; g.muts_ = [t for t in g.muts_ if g.may(t)]
                f.body = g.closing_body(f)
            f.body = [('say', f'closes {n}')] + f.body; before = {**before, n: f}
        return Prog(fns, main, shut, now.generic)
    def program(g):
        b = [x for _ in range(3) for x in g.val(g.r.choice(g.plain), 0, True)[0]]
        if g.muts: b += [x for _ in range(2) for x in g.val(g.r.choice(g.muts_), 0, True)[0]]
        b += [x for _ in range(g.r.randint(5, 11)) for x in g.stmt(3)]
        for _ in range(4): b += g.use()
        return b

class Prog:
    """`close` has the function `close` of each struct that closes itself. Those in `generic` are written as generic structs."""
    def __init__(p, fns, main, close=None, generic=()): p.fns, p.main, p.close, p.generic = fns, main, close or {}, generic; p.use()
    def use(p): now.closers = tuple(p.close); now.generic = p.generic
    def bodies(p): return [f.body for f in [*p.close.values(), *p.fns]] + [p.main]
    def map(p, go, gone=()):
        """Change every body, and leave out the functions in `gone` with their calls."""
        new = {}
        def calls(b):
            o = []
            for n in b:
                if n[0] in ('call', 'fcall'):
                    if n[2].name not in new: continue
                    n = (*n[:2], new[n[2].name], *n[3:])
                o.append(tuple(calls(x) if isinstance(x, list) and n[0] != 'call' else x for x in n))
            return o
        fs = []; close = {}
        for f in [*p.close.values(), *p.fns]:
            if f in gone: continue
            h = Fn(f.name, f.params, f.ret, f.err); h.body = calls(go(f.body)); h.out = f.out; h.lists = f.lists; h.tries = f.tries; h.method = f.method; h.closes = f.closes; new[f.name] = h
            if f.closes: close[f.name[6:]] = h
            else: fs.append(h)
        return Prog(fs, calls(go(p.main)), close, tuple(n for n in p.generic if n in close))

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
def real(t, f):
    """A path in the small language. The fields of a struct that closes itself are in its second part."""
    o = ()
    for k in f:
        if k == '*': t = t[1]; o += (k,)
        else: o += (1, k) if t[1] in now.closers else (k,); t = STRUCTS[t[1]][k]
    return o
def pointers(t, src=(), held=False, leaf=False, seen=()):
    """The pointers in a value: which part of it has them, if they are `&mut`, and what they point at. In a list, every
    item counts as the first one. What a name stands for counts as one part, and a name is only used for what is `held`
    right inside a list, a box or a pointer."""
    leaf = leaf or held and t in NAMES
    if (t, src) in seen or t in (I, STR): return
    seen += ((t, src),); go = lambda u, f, held=False: pointers(u, src if leaf else src + f, held, leaf, seen)
    def inside(u, f): return go(u, f + ('i',), True) if u in BOXED else go(u, f)
    if t[0] in 'rm': yield src, int(t[0] == 'm'), t[1]
    if t[0] == 'p':
        for k, u in enumerate(STRUCTS[t[1]]): yield from go(u, () if leaf else real(t, (k,)))
    if t[0] == 'o': yield from go(t[1], ('i', 'h'), True)
    if t[0] == 'k': yield from go(t[1], ('i', 'h', 0)); yield from go(t[2], ('i', 'h', 1) + ('i',) * (t[2] in NAMES), True)
    if t[0] == 'q': yield from inside(t[1], ('r',))
    if t[0] == 'e':
        l = [fs for _, fs in ENUMS[t[1]]]
        for k, fs in enumerate(l):
            for i, u in enumerate(fs): yield from inside(u, ('r',) * k + ('l',) * (k < len(l) - 1) + (i,) * (len(fs) > 1))
def plain_part(f):
    """The part of a value that `f` is in, without going into a list, an enum or a box."""
    return f[:next((i for i, k in enumerate(f) if k not in (0, 1)), len(f))]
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
def returns(f, t):
    """Where a result of type `t` can come from: the parameters whose places it can point at."""
    l, _ = ghosts(f)
    return [n for n, _ in f.params if any(h.param == n and w in inline(h.t) and (h.kept or not m) for h in l for _, m, w in pointers(t))]
def shorten(prog, rnd):
    """Give every function shorter `from` lists."""
    for f in prog.fns:
        some = lambda q: [m for m in q if rnd.random() < .5]
        f.lists = {n: some(fitting(f, n, t)) for n, t in f.params}
        for k, t in ('return', f.ret), ('fail', f.err):
            q = returns(f, t) if t else []; f.lists[k] = some(q) or q[:1]
def one_way(prog, rnd):
    """Choose an order for the parameters of most functions, so that no two can store from each other."""
    for f in prog.fns:
        if rnd.random() < .1: continue
        at = {n: rnd.random() for n, _ in f.params}
        f.lists = {n: [m for m in fitting(f, n, t) if at[m] < at[n]] for n, t in f.params} | {'return': None, 'fail': None}
def base(t):
    """The struct or enum that a function with this first parameter can be a method of."""
    if t[0] in 'rm': t = t[1]
    return t if t[0] in 'pe' else None
def given(f, k):
    """The `from` list of a parameter, the result or the error. Without one, a method's result can only borrow from `self`."""
    return f.lists[k] or ([f.params[0][0]] if f.method and k in ('return', 'fail') else f.lists[k])
def methods(prog, rnd):
    """Turn some functions into methods. `let x = &mut v.a`, and later `f(x, y)`, often become `v.a.f(y)` or `f(&mut v.a, y)`."""
    first = {}   # which parameter becomes `self`
    for f in prog.fns:
        q = [i for i, (_, t) in enumerate(f.params) if base(t) and base(t)[1] not in prog.generic]; f.method = bool(q) and rnd.random() < .8
        if not f.method: continue
        i = first[f] = rnd.choice(q); f.params.insert(0, f.params.pop(i)); me = f.params[0][0]
        f.lists = f.lists or {n: fitting(f, n, u) for n, u in f.params} | {'return': None, 'fail': None}
        for k in ('return', 'fail'):
            if f.lists[k] and me in f.lists[k] and rnd.random() < .5: f.lists[k] = None
    count = Counter(re.findall(r'\w+', Kr(prog).text()[0])); new = ('pair', 'make', 'some', 'new', 'text', 'none')   # new values as arguments
    def go(b):
        lets = {n[1]: n for n in b if n[0] == 'let' and n[3][0] in ('borrow', 'item', 'at', 'move', 'copy') + new * bool(prog.close) and count[n[1]] == 2}; o = []; gone = []
        if prog.close: lets |= {n[1]: (0, n[1], n[2].ret, ('try', n[2], n[3])) for n in b if n[0] == 'fcall' and n[4] == 'try' and n[1] and count[n[1]] == 2}
        def inside(x, p, me=False):
            """An argument is a variable, or its type and what would be in the variable."""
            if x not in lets or rnd.random() > p or me and lets[x][3][0] in new + ('try',): return x
            _, _, t, q = lets[x]; gone.append(x); return q[1] if me and q[0] == 'move' else (t, q)
        def own(me, x, t):
            """Sometimes pass a part of the object itself: `v.f(&v.a)`, `v.f(v.b)`."""
            if not isinstance(me, tuple) or me[1][0] != 'borrow' or not (t == I or t[0] in 'rm') or rnd.random() > .25: return x
            _, _, u, pl, f = me[1]; q = [g for g, w in paths(u, t[0] == 'm') if w == (t if t == I else t[1])]
            return x if not q else (t, ('copy', pl, f + rnd.choice(q)) if t == I else ('borrow', int(t[0] == 'm'), t[1], pl, f + rnd.choice(q)))
        for n in b:
            n = tuple(go(x) if isinstance(x, list) and n[0] != 'call' else x for x in n); more = []
            if n[0] in ('call', 'fcall'):
                f = n[2]; xs = list(n[3]); me = [inside(xs.pop(first.get(f, 0)), .7, True)] if f.method else []
                n = (*n[:3], type(n[3])(me + [own(me and me[0], inside(x, .4), t) for x, (_, t) in zip(xs, f.params[len(me):])]), *n[4:])
                x, t = me[0] if me else None, f.params[0][1] if me else None
                if isinstance(x, str) and t[0] == 'm' and rnd.random() < .4: more = [('let', x + 'again', ref(t[1]), ('borrow', 0, t[1], ('d', x), ()))]
                if isinstance(x, str) and t[0] == 'r' and rnd.random() < .5:   # a pointer to `x`, which is used again after the call
                    m = rnd.randint(0, 1); o.append(('let', x + 'at', ('rm'[m], t), ('borrow', m, t, ('v', x), ()))); more = [('let', x + 'again', t, ('copy', ('d', x + 'at'), ()))]
            o += [n] + more
        return [n for n in o if not (n[0] in ('let', 'fcall') and n[1] in gone)]
    for f in prog.fns: f.body = go(f.body)
    prog.main = go(prog.main)
def unkept(prog, rnd):
    """Write some of the new values that nothing uses without a variable, so that they close at once."""
    count = Counter(re.findall(r'\w+', Kr(prog).text()[0]))
    def go(b):
        o = []
        for n in b:
            n = tuple(go(x) if isinstance(x, list) and n[0] != 'call' else x for x in n)
            t = n[2] if n[0] == 'let' and n[3][0] == 'pair' else n[2].ret if n[0] in ('call', 'fcall') and n[1] else None
            o.append(('bare', [n]) if t and closing(t) and count[n[1]] == 1 and rnd.random() < .5 else n)
        return o
    for f in prog.fns: f.body = go(f.body)
    prog.main = go(prog.main)
def listed(prog, error):
    """Add a parameter to a `from` list, if the compiler says that a result or an error needs it."""
    m = re.match(r'`(?:\w+\.)?(\w+)` can (return|fail) .*?a? ?borrow from `(\w+)', error)
    f = m and next(f for f in prog.fns if f.name == m[1])
    if not f or not f.lists: return False
    k = m[2]; n = f.params[0][0] if m[3] == 'self' else m[3]; old = given(f, k)
    if not old or n in old: return False
    f.lists[k] = (f.lists[k] or [x for x in old if x in returns(f, f.ret if k == 'return' else f.err)]) + [n]; return True
def reach(f, n):
    """Everything that can end up in `n`: what is listed, and what is stored in that during the call."""
    seen = set(given(f, n)); todo = list(seen)
    while todo:
        for m in f.lists[todo.pop()]:
            if m not in seen: seen.add(m); todo.append(m)
    return seen
def enums():
    return [f"enum {n} {{ {', '.join(v + (f'({chr(44).join(map(kr, fs))})' if fs else '') for v, fs in vs)} }}" for n, vs in ENUMS.items()]
class Kr:
    """With `makes`, the program also prints `makes P` just before it makes a `P` that closes itself. `sure` is false if an
    argument that can fail may leave the function first."""
    makes, sure = False, True
    def __init__(s, prog, makes=False):
        prog.use(); s.makes = makes; s.lines = []; s.at = {}; s.fn = None; s.types = []
        for n, plain in zip([*STRUCTS, *ENUMS], [f'struct {n} {{\n    a: {kr(a)}\n    b: {kr(b)}\n}}' for n, (a, b) in STRUCTS.items()] + enums()):
            fs = [f for f in [*prog.close.values(), *prog.fns] if f.method and base(f.params[0][1])[1].rstrip('_') == n]
            if not fs: s.types.append(plain); continue
            some = n in now.generic
            s.out(0, f"{'struct' if n in STRUCTS else 'enum'} {n}{'[Ta, Tb]' * some} {{")
            for l in [f'{k}: {x if some else kr(t)}' for k, x, t in zip('ab', ('Ta', 'Tb'), STRUCTS.get(n, ()))] + [v + (f"({', '.join(map(kr, us))})" if us else '') for v, us in ENUMS.get(n, ())]: s.out(1, l)
            for f in fs: s.func(f, 1)
            s.out(0, '}')
        for f in prog.fns:
            if not f.method: s.func(f, 0)
        s.fn = None; s.out(0, 'fn main() {'); s.block(prog.main, 1); s.out(0, '}')
    def func(s, f, d):
        s.fn = f; start = len(s.lines); q = lambda k: ' from ' + ', '.join(f.lists[k]) if f.lists and f.lists[k] else ''
        ps = [({'r': '&', 'm': '&mut '}.get(t[0], '') + n if f.method and i == 0 else f'{n}: {kr(t)}') + sources(f, n, t) for i, (n, t) in enumerate(f.params)]
        s.out(d, f"{'auto fn close' if f.closes else 'fn ' + f.name}({', '.join(ps)}){' -> ' + kr(f.ret) + q('return') if f.ret else ''}{' fails ' + kr(f.err) + q('fail') if f.err else ''} {{", f)
        s.block(f.body, d + 1)
        if f.ret: s.out(d + 1, f'return {f.out}', f.end)
        s.out(d, '}')
        if f.method: s.lines[start:] = [re.sub(rf'\b{f.params[0][0]}\b', 'self', l) for l in s.lines[start:]]
    def out(s, d, text, node=None):
        s.lines.append('    ' * d + text)
        if node is not None: s.at[len(s.lines)] = node
    def rhs(s, t, r):
        k = r[0]
        if k == 'int': return str(r[1])
        if k == 'add': return f'{r[1]} + {r[2]}'
        if k == 'new': return '[:]' if t[0] == 'k' else '[]'
        if k == 'text': return f'str("{r[1]}")'
        if k == 'at': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4], True) + f'[{r[5]}]'
        if k in ('get', 'remove'): return f'{kr_place(r[2], r[3], True)}.{k}({r[4]})'
        if k == 'has': return f'{kr_place(r[2], r[3], True)}.contains({r[4]}) as int'
        if k == 'move': return r[1]
        if k == 'copy': return kr_place(r[1], r[2])
        if k == 'clone': x = kr_place(r[1], r[2]); return (f'({x})' if x[0] == '*' else x) + '.copy()'
        if k == 'borrow': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4])
        if k == 'item': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4], True) + f'[{r[5]}]'
        if k == 'len': return f'{kr_place(r[1], r[2], True)}.len() as int'
        if k == 'none': return 'none'
        if k == 'some': return r[1]
        if k == 'make': v = ENUMS[t[1]][r[1]][0]; return f'{t[1]}.{v}' + (f"({', '.join(r[2])})" if r[2] else '')
        if k == 'take': return kr_place(r[1], r[2]) + '.take()'
        if k == 'pair': return f'{t[1]}(a: {r[1]}, b: {r[2]})'
        if k == 'try': return 'try ' + s.called((0, 0, *r[1:]))
    def called(s, n):
        f = n[2]; args = [x if isinstance(x, str) else s.rhs(*x) for x in n[3]]
        if not f.method: return f"{f.name}({', '.join(args)})"
        if isinstance(n[3][0], tuple): q = n[3][0][1]; args[0] = kr_place(q[1], q[2], True) if q[0] == 'copy' else kr_place(q[3], q[4], True) + (f'[{q[5]}]' if q[0] != 'borrow' else '')
        return f"{args[0]}.{'close' if f.closes else f.name}({', '.join(args[1:])})"
    def made(s, n):
        """The structs that this statement makes, if they close themselves."""
        if n[0] in ('call', 'fcall'): args = [x for x in n[3] if isinstance(x, tuple)]
        elif n[0] == 'let': args = [n[2:]]
        else: return
        for t, r in args:
            if r[0] == 'pair' and t[1] in now.closers: yield t[1]
            if r[0] == 'try': s.sure = s.sure and n[0] == 'let'; yield from s.made(('call', None, *r[1:]))
    def block(s, b, d, bare=False):
        let = lambda x, t: '' if bare or not x else f'let mut {x}: {kr(t)} = '
        for n in b:
            k = n[0]
            for c in s.made(n) if s.makes else (): s.out(d, f'print("makes {c}")')
            if k == 'let': s.out(d, let(n[1], n[2]) + s.rhs(n[2], n[3]), n)
            elif k == 'call': s.out(d, let(n[1], n[2].ret) + s.called(n), n)
            elif k == 'say': s.out(d, f'print("{n[1]}")', n)
            elif k == 'bare': s.block(n[1], d, True)
            elif k == 'fcall':
                x = let(n[1], n[2].ret) + 'try ' * (n[4] == 'try') + s.called(n)
                if n[4] == 'try': s.out(d, x, n)
                else: s.out(d, f'{x} else {n[5]} {{', n); s.block(n[6], d + 1); s.out(d, '}')
            elif k == 'pop': s.out(d, f'let mut {n[1]}: {kr(n[2])} = {kr_place(n[3], n[4], True)}.pop() else {{', n); s.block(n[5], d + 1); s.out(d, '}')
            elif k in ('ret', 'fail'): s.out(d, {'ret': 'return', 'fail': 'fail'}[k] + (f' {n[1]}' if n[1] else ''), n)
            elif k in ('break', 'continue'): s.out(d, k, n)
            elif k == 'assign': s.out(d, f'{n[1]} = {n[2]}', n)
            elif k == 'store': s.out(d, f'{kr_place(n[1], n[2])} = {n[3]}', n)
            elif k == 'set': s.out(d, f'{kr_place(n[2], n[3], True)}[{n[4]}] = {n[5]}', n)
            elif k == 'push': s.out(d, f'{kr_place(n[1], n[2], True)}.push({n[3]})', n)
            elif k == 'block': s.out(d, '{'); s.block(n[1], d + 1); s.out(d, '}')
            elif k == 'if': s.out(d, f'if {n[1]} != 0 {{', n); s.block(n[2], d + 1); s.out(d, '} else {'); s.block(n[3], d + 1); s.out(d, '}')
            elif k == 'while': s.out(d, f'while {n[1]} != 0 {{', n); s.block(n[2], d + 1); s.out(d, '}')
            elif k == 'unwrap':
                x = n[2] if n[1] == 'own' else ('&mut ' if n[1] else '') + kr_place(*n[2])
                s.out(d, '{'); s.out(d + 1, f'let {n[4]}: {kr(n[5])} = {x} else {{', n); s.block(n[7], d + 2); s.out(d + 1, '}'); s.block(n[6], d + 1); s.out(d, '}')
            elif k == 'when':
                m, given = n[1]; x = n[2] if m == 'own' else kr_place(*n[2])
                s.out(d, 'when ' + (x if m == 'own' else x[1:] if given else ('&mut ' if m else '&') + x) + ' {', n)
                for (v, _), ys, b2 in zip(ENUMS[n[3][1]], n[4], n[5:]):
                    s.out(d + 1, v + (f"({', '.join(ys)})" if ys else '') + ' {', n); s.block(b2, d + 2); s.out(d + 1, '}')
                s.out(d, '}')
    def text(s):
        pre = ''.join(t + '\n' for t in s.types); return pre + '\n'.join(s.lines) + '\n', pre.count('\n')

# ---- The small language ----
class Unknown(Exception): pass
def core_path(f): return f"{len(f)} {''.join('ab'[k] + ' ' if k in (0, 1) else k + ' ' for k in f)}"
def flat(t): return int(not any(True for _ in pointers(t)))
def spot(g, f, deep, w, m, thru, src): return f'{g} {core_path(f)}{deep} {flat(w)} {m} {thru} {core_path(src)}'
def all_of(g, w):
    """A `w` in `g` is all of it, not a part."""
    return w == g.t and not any(w in inline(u) for u in ([w[1]] if w[0] == 'o' else fields(w)))
def text_info(t, ok, spots, out): return f"{core_ty(t)} {ok} {len(spots)} {''.join(spots)}{out}"
def signature(f, exact):
    """What the types alone say: a result can point at anything that fits, and so can what is stored.
    `exact`: a pointer stored behind a `&mut` can only be in one place in a list item, a box or an enum. The proven checker
    refuses this if the function stores through a pointer to something inside the item, because it can't tell where that is."""
    l, ps = ghosts(f)
    held = lambda t: [spot(h.ix, (), 0, h.t, m, 0, src) for src, m, h in t]
    # Data that a `&mut` in another parameter may point at by the end, so any part of it can be reached that way.
    moved = {g.ix for g in l for k in l if k.kept and k.param != g.param and (not f.lists or g.param in reach(f, k.param)) and any(m and w == g.t for _, m, w in pointers(k.t))}
    def fits(src, m, w, ok):
        """Every place that a pointer to `w` can lead to, and the `&mut` pointers on the way."""
        o = []
        for h in l:
            if ok(h) and w in inline(h.t) and (h.kept or not m):
                o += [spot(h.ix, (), int(not all_of(h, w)), w, m, 0, src)] + [spot(g, () if g in moved else plain_part(s), 1, w, m, 1, src) for g, s in h.thru]
        return list(dict.fromkeys(o))
    infos = []
    for g in l:
        part_of = plain_part if g.kept and not exact else tuple
        o = held([(part_of(src), m, h) for src, m, h in g.next])
        if g.kept:
            names = reach(f, g.param) if f.lists else None
            for src, m, w in pointers(g.t):
                src = part_of(src); o += fits(src, m, w, lambda h: h.param != g.param and (names is None or h.param in names))
                # A pointer that the parameter already had can move to another part of it.
                o += [spot(h.ix, (), int((not h.kept or flat(w)) and not all_of(h, w)), w, m, 0, src) for h in l if h.param == g.param and h is not g and (h.kept or not m) and w in ([h.t] if h.kept else inline(h.t))]
        infos.append(text_info(g.t, int(bool(g.kept)), list(dict.fromkeys(o)), int(not g.kept)))
    def result(k, t, *part):
        names = reach(f, k) if f.lists and given(f, k) else None
        return [x for q in pointers(t, *part) for x in fits(*q, lambda h: names is None or h.param in names)]
    def failing(i, k, t): return result(k, t, (i,) + ('i',) * (t in BOXED), t in BOXED)
    if f.err: q = failing('l', 'fail', f.err) + failing('r', 'return', f.ret or I); ret = f"{fallible(f)} 1 {len(q)} {''.join(q)}0"
    else: ret = text_info(f.ret, 1, result('return', f.ret), 0) if f.ret else text_info(I, 0, [], 0)
    each = lambda l: f'{len(l)} ' + ' '.join(l)
    return ' '.join([each(infos), ret, each([text_info(t, 1, held(q), 0) for (_, t), q in zip(f.params, ps)])])
def fallible(f):
    """The result of a function that can fail is an enum: the error, or the value."""
    return f's {part(f.err)} {part(f.ret or I)}'
def core_prog(p, exact=False):
    p.use(); end = {t: Fn(f'end_{t[1]}', [(f'end_{t[1]}_x', t)], None) for t in NAMES if closing(t)}   # closes a value of a recursive type
    fns = [*p.close.values(), *end.values(), *p.fns]; ids = {f.name: k for k, f in enumerate(fns)}; now.types = {n: t for f in fns for n, t in f.params}
    o = [str(len(NAMES)), *map(core_ty, NAMES), str(len(NAMES)), *(str(ids[end[t].name]) if t in end else '0' for t in NAMES), str(len(fns))]
    for f in fns:
        o += [signature(f, exact), 'scope ' + core(f.body + [('ret', f.out)], ids, ('',) + tuple(n for n, _ in f.params), (f, 1, 0))]
    return ' '.join(o + ['scope ' + core(p.main, ids)])
def prove(lean, progs):
    """What the proven checker says about each program. A function's signature is part of the program, so any that it accepts will do."""
    def run(ps, exact): return subprocess.run([lean], input=''.join(core_prog(p, exact) + '\n' for p in ps), capture_output=True, text=True).stdout.split('\n')
    res = run(progs, True)[:len(progs)]; res += [''] * (len(progs) - len(res))
    again = [i for i, l in enumerate(res) if not l.startswith('accept')]
    if again:
        for i, l in zip(again, run([progs[i] for i in again], False)):
            if l.startswith('accept'): res[i] = l
    return res
def pointed(n, pre=' '):
    """Give each argument that isn't a variable one. A method call makes its own pointer to `self`, after the other arguments."""
    if n[0] not in ('call', 'fcall'): return [n]
    f = n[2]; new = []; args = [x if isinstance(x, str) else f'{pre}{i}' for i, x in enumerate(n[3])]
    for i, x in enumerate(n[3]):
        if isinstance(x, tuple): new += pointed(('fcall', args[i], *x[1][1:], 'try', args[i] + 'err', []), args[i] + '.') if x[1][0] == 'try' else [('let', args[i], *x)]
    if f.method:
        x = n[3][0]; t = f.params[0][1]
        if isinstance(x, tuple): new = new[1:] + new[:1]
        elif t[0] in 'rm': new.append(('let', pre + '0', t, ('borrow', 1, t[1], ('d', x), ()) if t[0] == 'm' else ('copy', ('v', x), ()))); args[0] = pre + '0'
    return new + [(*n[:3], args, *n[4:])]
def leaves(n):
    """The code after this statement can never run."""
    k = n[0]; ends = lambda b: any(map(leaves, b))
    return k in ('ret', 'fail', 'break', 'continue') or k == 'block' and ends(n[1]) or k == 'unwrap' and ends(n[6]) or k in ('if', 'when') and all(ends(b) for b in n[2 if k == 'if' else 5:])
def core(b, ids, env=(), at=(None, 1, 0)):
    """`at` has the function, the number of scopes around this block, and the number of the scope that `break` leaves."""
    env = list(env); o = []; fn, depth, loop = at; gone = False
    def ix(n):
        if n not in env: raise Unknown(n)
        return str(len(env) - 1 - env[::-1].index(n))
    pl = lambda p, f: ix(p[1]) + ' ' + core_path(real(now.types[p[1]], (('*',) if p[0] == 'd' else ()) + tuple(f))).strip()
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
    def body(b2): o.append(core(b2, ids, env, at))
    def none(t): return tag(let('int 0'), 0, ['i', part(t)], f' {len(env) + 1}')
    def dup(p, t, name=None):
        """Copy an `int`, a `&T` or a `&T?` from the place `p`."""
        return let(('clone ' if t[0] == 'q' else 'copy ') + p, name)
    def run(f, args):
        """Call a function. `x.close()` takes `x` apart first."""
        if f.closes: o.append(f'split {ix(args[0])}'); d = f' {len(env)}'; env.extend([d, d + 'fields']); o.append(f"close {ix(d)} {ix(d + 'fields')}")
        else: o.append(f"call {ids[f.name]} {len(args)} {' '.join(map(ix, args))}")
    def finish(k, x):
        """Return from a function that can fail, with an error or a value."""
        x = tag(x, int(k == 'ret'), [part(fn.err), part(fn.ret or I)], f' {len(env)}r'); o.append(f"assign {ix('')} {ix(x)}"); o.append(f'exit {depth - 1}')
    def look(m, h, f, t, deref, name):
        """A pointer to what the enum has at `f`, where `h` points at the whole payload."""
        if copies(t): return dup(f'{ix(h)} {core_path(("*",) + f)}', t, name)
        if t in BOXED: f += ('i',)
        if t[0] == 'm' and deref: f += ('*',); t = t[1]
        return let(f'borrow {m} {core_ty(t, True)} {ix(h)} {core_path(("*",) + f)}', name)
    def seek(t, p, key, kt):
        """Look for a key in the map at `p`. The first variable is 1 if it is there, and the other one says where."""
        found = let('int 0', f' {len(env)}found'); at = let(f'len {p}', f' {len(env)}at'); go = ('*',) * (t[1] == VIEW)
        def step():
            x = let('int -1'); x = let(f'add {ix(at)} {ix(x)}'); o.append(f'assign {ix(at)} {ix(x)}'); x = let(f'item 0 {entry(t)} {p} {ix(at)}')
            x = let(f"eq {ix(x)} {core_path(('*', 0) + go)} {ix(key)} {core_path(('*',) * (kt == VIEW))}")
            o.append(f"if {ix(x)} {sub([], lambda: (o.append(f'assign {ix(found)} ' + ix(let('int 1'))), o.append('exit 1')))} skip")
        o.append(f'scope while {ix(at)} scope {sub([], step)}'); return found, at
    def value(m, t, p, at, name=None):
        """A pointer to a value in the map."""
        x = let(f'item {m} {entry(t)} {p} {ix(at)}')
        return let(f"borrow {m} {core_ty(t[2], True)} {ix(x)} {core_path(('*', 1) + ('i',) * (t[2] in NAMES))}", name)
    def lookup(name, q, t, p, key, kt):
        """`get` and `remove`"""
        u = ref(t[2]) if q == 'get' else t[2]; o.append('decl ' + core_ty(opt(u))); env.append(name)
        def go():
            found, at = seek(t, p, key, kt); done = lambda x: o.append(f'assign {ix(name)} {ix(x)}')
            def there():
                if q == 'get': x = value(0, t, p, at)
                else:
                    h = let(f'pull {p} {ix(at)}'); o.append(f'split {ix(h)}'); env.extend([h + 'k', h + 'v']); x = h + 'v'
                    if u in NAMES and u not in BOXED: x = let(f'unbox {ix(x)}')
                done(tag(x, 1, ['i', part(u)], f' {len(env)}some'))
            o.append(f'if {ix(found)} {sub([], there)} {sub([], lambda: done(none(u)))}')
        o.append('block ' + sub([], go))
    def set_key(t, p, key, val):
        def go():
            y = let(f'box {core_ty(t[2], True)} {ix(val)}') if t[2] in NAMES else val; found, at = seek(t, p, key, t[1])
            x = key if t[1] == STR else let(f'copy {ix(key)} 0')
            def there():
                i = let(f'item 1 {entry(t)} {p} {ix(at)}'); o.append(f"store {ix(i)} {core_path(('*', 1))} {ix(y)}"); let(f'move {ix(x)}')
            o.append(f"if {ix(found)} {sub([], there)} {sub([], lambda: o.append(f'push {p} ' + ix(let(f'pair {ix(x)} {ix(y)}'))))}")
        o.append('block ' + sub([], go))
    for n in [y for x in b for y in pointed(x)]:
        if gone: break
        k = n[0]; gone = leaves(n)
        if k == 'let':
            r = n[3]; q = r[0]; t = now.types[n[1]] = n[2]
            if q == 'none': tag(let('int 0'), 0, ['i', part(t[1])], n[1])
            elif q == 'take' and r[1][0] == 'v' and not r[2]:   # the variable has no pointers any more
                let(f'move {ix(r[1][1])}', n[1]); y = tag(let('int 0'), 0, ['i', part(t[1])], f' {len(env)}'); o.append(f'assign {ix(r[1][1])} {ix(y)}')
            elif q == 'new' and t[0] == 'k': let('new ' + entry(t), n[1])
            elif q == 'text':
                let('new i', n[1])
                for c in r[1]: o.append(f'push {ix(n[1])} 0 ' + ix(let(f'int {ord(c)}')))
            elif q in ('get', 'remove'): lookup(n[1], q, r[1], pl(r[2], r[3]), *r[4:])
            elif q == 'has': x = seek(r[1], pl(r[2], r[3]), *r[4:])[0]; env[env.index(x)] = n[1]
            elif q == 'at': p = pl(r[3], r[4]); found, at_ = seek(r[2], p, *r[5:]); o.append(f'if {ix(found)} skip stop'); value(r[1], r[2], p, at_, n[1])
            elif q == 'copy' or q == 'move' and copies(t): dup(pl(r[1], r[2]) if q == 'copy' else ix(r[1]) + ' 0', t, n[1])
            elif q == 'pair' and t[1] in now.closers:
                x = let(f'pair {ix(r[1])} {ix(r[2])}'); let(f"pair {ix(let(f'due {now.closers.index(t[1])}'))} {ix(x)}", n[1])
            elif q == 'some': tag(held(r[1], t[1]), 1, ['i', part(t[1])], n[1])
            elif q == 'make':
                fs = ENUMS[t[1]][r[1]][1]; xs = [held(x, u) for x, u in zip(r[2], fs)]
                x = let('int 0') if not fs else let(f'pair {ix(xs[0])} {ix(xs[1])}') if len(fs) == 2 else xs[0]
                tag(x, r[1], [payload(f) for _, f in ENUMS[t[1]]], n[1])
            else:
                let({'int': lambda: f'int {r[1]}', 'add': lambda: f'add {ix(r[1])} {ix(r[2])}', 'new': lambda: f'new {core_ty(r[1], True)}',
                     'move': lambda: f'move {ix(r[1])}', 'clone': lambda: f'clone {pl(r[1], r[2])}',
                     'borrow': lambda: f'borrow {r[1]} {core_ty(r[2], True)} {pl(r[3], r[4])}', 'item': lambda: f'item {r[1]} {core_ty(r[2], True)} {pl(r[3], r[4])} {ix(r[5])}',
                     'len': lambda: f'len {pl(r[1], r[2])}', 'pair': lambda: f'pair {ix(r[1])} {ix(r[2])}',
                     'take': lambda: f'take {part(t[1])} {pl(r[1], r[2])}'}[q](), n[1])
        elif k == 'say': pass
        elif k == 'bare': o.append('block ' + core(n[1], ids, env, at))
        elif k == 'call': run(n[2], n[3]); env.append(n[1] or ' '); now.types[n[1]] = n[2].ret
        elif k == 'fcall':
            _, x, f, args, how, err, b2 = n; h = f' {len(env)}'; now.types |= {x: f.ret, err: f.err}
            run(f, args); env.append(h); e = h + 'e'
            if x: o.append('decl ' + core_ty(f.ret)); env.append(x)
            def failed():
                if how == 'try': finish('fail', e)
                else: let(f'unbox {ix(e)}' if f.err in BOXED else f'move {ix(e)}', err); body(b2)
            def worked():
                if x: o.append(f'assign {ix(x)} ' + ix(let(f'unbox {ix(e)}') if f.ret in BOXED else e))
            o.append(f'when {ix(h)} {sub([e], failed)} {sub([e], worked)}')
        elif k == 'pop':
            now.types[n[1]] = n[2]; c = let(f'len {pl(n[3], n[4])}'); o.append(f'if {ix(c)} skip {core(n[5], ids, env, at)}'); let(f'pop {pl(n[3], n[4])}', n[1])
        elif k in ('ret', 'fail'):
            if fn and fn.err:
                finish(k, held(n[1] or let('int 0'), (fn.err if k == 'fail' else fn.ret) or I))
            else:
                if n[1]: o.append(f"assign {ix('')} {ix(n[1])}")
                o.append(f'exit {depth - 1}')
        elif k == 'break': o.append(f'exit {depth - loop}')
        elif k == 'continue': o.append(f'exit {depth - loop - 1}')
        elif k == 'assign': o.append(f'assign {ix(n[1])} {ix(n[2])}')
        elif k == 'set': set_key(n[1], pl(n[2], n[3]), n[4], n[5])
        elif k in ('store', 'push'): o.append(f'{k} {pl(n[1], n[2])} {ix(n[3])}')
        elif k == 'block': o.append('block ' + core(n[1], ids, env, at))
        elif k == 'if': o.append(f'if {ix(n[1])} {core(n[2], ids, env, at)} {core(n[3], ids, env, at)}')
        elif k == 'while': o.append(f'scope while {ix(n[1])} scope {core(n[2], ids, env, (fn, depth + 2, depth + 1))}')
        elif k == 'unwrap':
            _, m, x, t, y, w, b2, b3 = n; u = t[1]; now.types[y] = w; other = lambda: sub([f' {len(env)}'], lambda: body(b3))
            if m == 'own' or copies(u):
                if m != 'own' or copies(u): x = dup(pl(*x) if m != 'own' else ix(x) + ' 0', t)
                h = f' {len(env)}'
                go = lambda: (let(f'unbox {ix(h)}', y) if u in BOXED else None, body(b2))
                o.append(f"when {ix(x)} {other()} {sub([h if u in BOXED else y], go)}")
            else:
                h = f' {len(env)}'
                go = lambda: (look(m, h, (), u, True, y), body(b2))
                o.append(f'peek {m} i {part(u)} {pl(*x)} {other()} {sub([h], go)}')
        elif k == 'when':
            _, (m, _), x, t, names, *bs = n; l = [payload(f) for _, f in ENUMS[t[1]]]
            def arm(i, h):
                fs = ENUMS[t[1]][i][1]; ys = names[i]; now.types |= {y: u if m == 'own' or copies(u) else mut(u) if m else ref(u) for y, u in zip(ys, fs)}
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

def simple(t, name):
    """Statements that make a simple value without pointers, or None."""
    if t == I: r = ('int', 0)
    elif t[0] in 'ok': r = ('new', t[1])
    elif t == STR: r = ('text', '')
    elif t[0] == 'q': r = ('none',)
    elif t[0] == 'e' and not ENUMS[t[1]][-1][1]: r = ('make', len(ENUMS[t[1]]) - 1, ())
    elif t[0] == 'p':
        a, b = (simple(u, name + k) for u, k in zip(STRUCTS[t[1]], 'ab'))
        return a and b and a + b + [('let', name, t, ('pair', name + 'a', name + 'b'))]
    else: return None
    return [('let', name, t, r)]
def argument(t, name):
    """The same, or a pointer to a new variable with such a value."""
    if t[0] == 'p': t = ('p', t[1].rstrip('_'))
    if t[0] not in 'rm': return simple(t, name)
    s = flat(t[1]) and simple(t[1], name + 't'); return s and s + [('let', name, t, ('borrow', int(t[0] == 'm'), t[1], ('v', name + 't'), ()))]
def before(b, new):
    """Put new statements before some of the statements."""
    o = []
    for n in b: o += [x for m, l in new if [m] == (n[1] if n[0] == 'bare' else [n]) for x in l] + [n if n[0] == 'bare' else tuple(before(x, new) if isinstance(x, list) and n[0] != 'call' else x for x in n)]
    return o
def redo(f):
    """The value that a function returns at its end is refused, so return another one."""
    f.tries += 1; g = Gen(random.Random(f'{f.name} {f.tries}'), [], f'{f.name}_r{f.tries}x', f); g.scopes = [list(f.params)]
    s, f.out = g.result(f.ret, g.quick); f.body = f.body + s
def mend(prog, k):
    """Give every `else` block that lost its `return` a simple one. `k` makes the new names different."""
    for f in [*prog.close.values(), *prog.fns, None]:
        for n in nodes(f.body if f else prog.main):
            b = n[{'fcall': 6, 'pop': 5, 'unwrap': 7}[n[0]]] if n[0] in ('fcall', 'pop', 'unwrap') else [('ret', None)]
            if any(map(leaves, b)) or n[0] == 'fcall' and n[4] == 'try': continue
            if not f or not f.ret: b.append(('ret', None)); continue
            k += 1; name = f'{f.name}_e{k}x'
            for how, t in ('ret', f.ret), ('fail', f.err):
                s = t and simple(t, name)
                if s: b += s + [(how, name)]; break
    return prog
def repair(prog, errors, k):
    """Remove or change what the compiler refuses. `errors` has the messages and the statements they are about."""
    gone = []; new = []
    for e, n in errors:
        if listed(prog, e): continue
        v = re.match('undefined variable `(.*)`', e)
        a = not isinstance(n, Fn) and n[0] in ('call', 'fcall') and v and v[1] in n[3] and argument(n[2].params[n[3].index(v[1])][1], v[1])
        if a: new.append((n, a))
        elif isinstance(n, Fn) or n[0] != 'out': gone.append(n)
        elif n[1].tries < 4: redo(n[1])
        else: gone.append(n[1])
    return mend(prog.map(lambda b: drop(before(b, new), gone), [f for f in gone if isinstance(f, Fn)]), 100 * k)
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
        try: l = prove(lean, [a])[0].split(' ')
        except Unknown: return False
        if l[:len(want)] != want: return False
        open(f, 'w').write(Kr(a).text()[0])
        return subprocess.run([kraken, 'check', f], capture_output=True, timeout=20).returncode == 0
    size = lambda a: len(Kr(a).lines); again = True
    while again and time.time() < end:
        again = False
        tries = [('fn', g) for g in [*ast.fns, *ast.close.values()]]
        for b in ast.bodies()[::-1]:
            for n in list(nodes(b))[::-1]:
                if n[0] != 'say': tries += [('drop', n)] + [('open', n)] * (n[0] in ('block', 'if', 'while', 'when', 'unwrap'))
        for k, (how, n) in enumerate(tries):
            if time.time() > end: break
            a = ast.map(lambda b: b, [g for g in [*ast.fns, *ast.close.values()] if g.name == n.name]) if how == 'fn' else ast.map(lambda b: drop(b, [n]) if how == 'drop' else unwrap(b, n))
            if size(a) < size(ast) and same(a): ast = a; again = True
    open(f, 'w').write(Kr(ast).text()[0])
    return ast

def accepted(kraken, f, sd, close, short, why=None):
    """A random program, trimmed until the compiler accepts it, or a string that says what went wrong. It is in the file `f`."""
    ast = Gen.whole(sd, close); (shorten if short else one_way)(ast, random.Random(sd + 1)); methods(ast, random.Random(sd + 2))
    if close: unkept(ast, random.Random(sd + 3))
    for k in range(90):
        source = Kr(ast); text, base = source.text(); open(f, 'w').write(text)
        try: c = subprocess.run([kraken, 'check', f], capture_output=True, text=True, timeout=20)
        except subprocess.TimeoutExpired: return f'SLOW: checking {f} took over 20 seconds'
        if c.returncode == 0: return ast
        if c.returncode != 1 or 'panicked' in c.stderr: return 'CRASH ' + c.stderr[:300]
        errors = [(e, source.at.get(int(x) - base)) for e, x in re.findall(r'error: (.*)\n *--> [^\n]*?:(\d+):\d+', c.stderr)]
        if why is not None:
            for e, _ in errors: why[re.sub(r'`[^`]*`', '`_`', e)] += 1
        if not errors or not all(n for _, n in errors): return 'STUCK ' + c.stderr[:300]
        ast = repair(ast, errors, k)
    return 'STUCK after 90 tries'

def main():
    kraken, lean, out = map(os.path.abspath, sys.argv[1:4]); seed, count = int(sys.argv[4]), int(sys.argv[5])
    os.makedirs(out, exist_ok=True)
    why = Counter()
    def make(sd): return sd, accepted(kraken, f'{out}/{sd}.kr', sd, sd % 2 == 0, '-f' in sys.argv, why)
    with cf.ThreadPoolExecutor(6) as ex: rs = list(ex.map(make, range(seed, seed + count)))
    good = [(sd, a) for sd, a in rs if isinstance(a, Prog)]
    for sd, a in rs:
        if isinstance(a, str): print(sd, a)
    res = prove(lean, [a for _, a in good]); tally = Counter()
    for (sd, a), l in zip(good, res):
        w = l.split(' ', 2); tally[' '.join(w[:2])] += 1
        if w[0] == 'accept' and w[1] in ('clean', 'stop'): os.remove(f'{out}/{sd}.kr')
        else: print(sd, l)
    if '-s' in sys.argv:
        bad = [(sd, a, l.split(' ')) for (sd, a), l in zip(good, res) if not l.startswith('accept') or l.split(' ')[1] in ('fault', 'leak')]
        end = time.time() + 20
        with cf.ThreadPoolExecutor(6) as ex:
            for sd, a, l in ex.map(lambda b: (b[0], shrink(kraken, lean, f'{out}/{b[0]}.kr', b[1], b[2][:1] if b[2][1] not in ('fault', 'leak') else b[2][:2], end), b[2]), bad):
                print(f'\n--- {sd} {" ".join(l[:2])}'); print('\n'.join(Kr(a).lines))
    calls = [n for _, a in good for b in a.bodies() for n in nodes(b) if n[0] in ('call', 'fcall')]
    print(sum(len(a.fns) for _, a in good), 'functions,', len(calls), 'calls,', sum(n[2].method for n in calls), 'of them to methods')
    print(len(good), 'programs that the real compiler accepts;', sum(len(core_prog(a).split(';')) for _, a in good) // max(1, len(good)), 'statements each')
    print('proven checker:', dict(tally))
    if '-v' in sys.argv:
        for e, n in why.most_common(40): print(n, e)
main()
