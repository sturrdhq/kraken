#!/usr/bin/env python3
"""Test the real compiler against the proven checker.

    python3 compare.py <kraken> <compare> <output folder> <seed> <count>

Makes random programs. Each one is trimmed until the real compiler accepts it. The proven checker
should then accept it too. If it doesn't, one of the two is wrong, or the proven checker is stricter
in that case; the program is saved so a person can look.

Programs also have random functions, and some of them are methods. Both checkers look at a call from its signature alone.

The programs use structs, enums, `T?`, recursive types, lists, and both kinds of pointer. Every third
program has no enums and no `T?`. Two of every five also have strings and maps. If the compiler has `xs[a..b]`, the
programs use that too, and their loops keep parts of the items.

-t compares something smaller instead: in each round, which random functions fit in which random function types.
-t -i asks the compiler the same twice: does the function fit the type, and does it fit a trait with that signature? It doesn't need
the proven checker, so <compare> can be `-`.

-m makes shorter programs that mostly move fields out of structs.

Options: -f gives every function `from` lists that may leave something out, -s shrinks each program that differs (for 20 seconds in all) and prints it, -v counts the compiler's error messages.
"""
import concurrent.futures as cf, os, random, re, subprocess, sys, threading, time
from collections import Counter
JOBS = max(1, int(os.environ.get('KRAKEN_FUZZ_JOBS') or 3))   # programs at the same time, as in ../../tests/fuzz/jobs.py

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
def chan(t): return ('c', t)   # `Sender[T]`
def recv(t): return ('n', t)   # `Receiver[T]`
def ends(t): return ('p', f'Ch_{CHANS.index(t)}')   # `Channel[T]`, a struct with one of each
def shared(t): return ('h', t)
def two_ends(t): return t[0] == 'p' and t[1][:3] == 'Ch_'
def mutex(t): return ('x', t)
def span(t): return ('z', t)   # a `&[T]` that can be a part of a list: `xs[a..b]`. In the small language it is a list with a `&` to each item
class Items(tuple):
    """A list, seen from such a `&[T]`. A pointer in there leads to an item, and not to the whole list."""
def data(t): return Items(own(t[1])) if t[0] == 'z' else t[1] if t[0] in 'rm' else t   # what a pointer leads to, or the type itself
def many(t): return t[0] == 'z' or t[0] == 'q' and many(t[1])   # Kraken copies it, but the small language would move the list with the pointers
STR = ('s',)                # `str`
VIEW = ref(STR)             # `&str`
P, Q, R, S, M, T, W, H, N, K, C, V, O, U, A, B, D, J, G = (('p', n) for n in 'PQRSMTWHNKCVOUABDJG')
SV, SW, SM = (('p', n) for n in ('SV', 'SW', 'SM'))
E, X, Y, Z = (('e', n) for n in 'EXYZ')
LP, LR, LRR, LML, LM = own(P), own(RL), own(R), own(ML), own(M)
OL, OR, ON, OM = opt(L), opt(RL), opt(N), opt(ML)
F, NP, KR, PR, FQ, MO, RQ, MQ, HL, FM, GV, FV, GN, FG, FP, FL, IM, KI, HT, IT, FB, HB, FO, GB, HC = (('p', n) for n in ('F', 'NP', 'KR', 'PR', 'FQ', 'MO', 'RQ', 'MQ', 'HL', 'FM', 'GV', 'FV', 'GN', 'FG', 'FP', 'FL', 'IM', 'KI', 'HT', 'IT', 'FB', 'HB', 'FO', 'GB', 'HC'))
class Table(dict):
    """`P_` is the type of `self` inside `close`: it has the fields of `P`, but nothing has to close it any more."""
    def __missing__(s, k):
        if k[:4] == 'Has_': return ('f', k[4:]), I   # a struct with a function in a field
        if k[:3] == 'Ch_': return chan(CHANS[int(k[3:])]), recv(CHANS[int(k[3:])])
        if k[-1:] != '_': raise KeyError(k)
        return s[k[:-1]]
# N, K, C, V, A, J, Z, NP and KR are recursive.
STRUCTS = Table({'P': (L, I), 'Q': (LL, L), 'R': (RL, L), 'S': (P, LP),
           'M': (ML, ML), 'T': (mut(P), RL), 'W': (mut(M), L), 'H': (LR, ML),
           'N': (L, ON), 'K': (L, own(K)), 'C': (L, opt(mut(C))), 'V': (RL, opt(V)), 'O': (OL, OR), 'U': (OM, E), 'A': (L, opt(ref(A))), 'B': (mut(E), ref(Z)),
           'D': (dic(I, L), VIEW), 'J': (L, dic(I, J)), 'G': (mut(dic(VIEW, L)), STR),
           'F': (mut(LR), RL), 'NP': (P, opt(NP)), 'KR': (R, own(KR)), 'PR': (P, R), 'FQ': (F, opt(Q)),
           'MO': (ML, L), 'RQ': (LRR, L), 'MQ': (own(MO), L),
           'HL': (LR, L), 'FM': (mut(LR), ML), 'GV': (ML, RL), 'FV': (mut(LR), GV),
           'GN': (mut(I), RL), 'FG': (mut(LR), GN), 'FP': (mut(LR), mut(GN)), 'FL': (mut(LR), own(GN)),
           'SV': (span(I), L), 'SW': (span(L), RL), 'SM': (mut(own(span(I))), L),
           'CL': (chan(L), L), 'CS': (shared(P), RL), 'CM': (mutex(L), LL), 'CR': (recv(L), P), 'CY': (opt(chan(('p', 'CY'))), L),   # only for programs with tasks
           'HT': (LR, LL), 'FB': (mut(LR), ref(LML)), 'HB': (LR, LML), 'FO': (mut(LR), GB), 'GB': (mut(I), ref(LML)), 'HC': (I, LML), 'IM': (I, ML), 'IT': (I, mut(LL)), 'KI': (mut(IM), I)})
ENUMS = {'E': (('E1', (L,)), ('E2', (L, L)), ('E3', ())), 'X': (('X1', (RL,)), ('X2', (RL, L))),
         'Y': (('Y1', (ML,)), ('Y2', (L, ML)), ('Y3', ())), 'Z': (('Z1', (L,)), ('Z2', (Z, Z)), ('Z3', (L, Z)), ('Z4', ()))}
CY = ('p', 'CY')            # it can hold a sender of the channel that it is sent to
NAMES = [N, K, C, V, A, Z, J, NP, KR, CY]    # the types that the small language has to look up by name
FAILS = True                # make functions that can fail
BOXED = {N, V, Z, NP}       # types that would have themselves inline, so Kraken puts them in a box
PLAIN = [L, L, LL, LL, LP, LR, P, P, Q, R, S, LRR]
MUTS = [M, M, T, W, W, H, LML, LM]   # values with a `&mut` in them
RICH = [E, E, X, Z, Z, OL, OL, OR, ON, N, N, K, V, A, A, O, own(E), own(OL), own(Z), own(N)]
RICH_MUTS = [Y, Y, C, U, OM, B, B, own(Y)]
DICS = [dic(I, L), dic(I, L), dic(I, RL), dic(I, RL), dic(STR, L), dic(STR, P), dic(STR, VIEW), dic(VIEW, L), dic(VIEW, L),
        dic(VIEW, I), dic(VIEW, VIEW), dic(I, LL), dic(I, N), dic(I, E), J, J, D]
DIC_MUTS = [dic(I, ML), dic(I, ML), dic(VIEW, ML), dic(STR, M), G, G]
# With `-b`, every `&str` is written as a `&[u8]`, made with `.bytes()`. A map can't have such keys, and `.copy()` of one isn't a `str`.
BYTES = '-b' in sys.argv; keyed = lambda l: [t for t in l if not BYTES or t[0] != 'k' or t[1] != VIEW]
if BYTES:
    DICS, DIC_MUTS = keyed(DICS), keyed(DIC_MUTS); STRUCTS.update(G=(mut(dic(STR, L)), STR), SW=(span(L), VIEW), T=(mut(P), VIEW), TX=(VIEW, STR), TM=(mut(STR), VIEW))
    TX, TM = ('p', 'TX'), ('p', 'TM'); DIC_MUTS += [TM, TM, TM, TM, own(TM), mut(TX), mut(TX), mut(STR), mut(STR), mut(own(VIEW)), mut(own(VIEW))]
    DICS += [TX] * 9 + [own(TX)] * 6 + [VIEW] * 12 + [own(VIEW)] * 12 + [STR] * 9 + [own(STR)] * 4 + [opt(VIEW)] * 3 + [dic(I, VIEW)] * 2 + [span(VIEW)] * 3
STRS = [STR, STR, own(STR), own(VIEW)]
# Values that several tasks can use. What is in them can't have pointers. A `T?` has a box for some recursive types, which a channel doesn't have,
# so those aren't here. `LEAKY`: with pointers in them. The compiler has to refuse all of these.
TASKS = False               # make programs with tasks. The other fuzzers that use this file don't, because they run their programs
CL, CS, CM, CR = (('p', n) for n in ('CL', 'CS', 'CM', 'CR')); WITH = [L, L, I, P, LL, STR, E, K, own(P), opt(L)]
CHANS = [L, I, P, LL, STR, E, K, own(P), opt(L), CY, chan(L)]   # what is sent
SYNC = [*map(ends, [L] * 5 + CHANS), *map(chan, [L, L, *CHANS]), *map(recv, [L, L, *CHANS]), *map(shared, WITH), shared(mutex(L)), mutex(L), mutex(L), *map(mutex, WITH), own(chan(L)), own(recv(L)), opt(shared(P)), CL, CL, CR, CR, CS, CS, CM, CM, CY]
IMPORTS = ['import "std/sync"', 'import { Channel, Mutex, Receiver, Sender, Shared } from "std/sync"',   # methodfuzz.py needs them too
    # In the proof, all three ways to receive give a `T?`.
    'fn taken_now[Any](from: &Receiver[Any]) -> Any? { return from.try_recv() else _ { return none } }',
    'fn taken_soon[Any](from: &Receiver[Any]) -> Any? { return from.recv_timeout(1) else _ { return none } }']
LEAKY = [chan(RL), chan(R), recv(ML), recv(own(RL)), shared(RL), shared(R), shared(V), mutex(RL), mutex(ML), mutex(X), chan(opt(RL)), recv(M)]
CHANS += [u for w, u in LEAKY if w in 'cn']
CAN = [*'PQRSMTHWOUGDBFFF', 'PR', 'FQ', 'MO', 'FM', 'FM', 'FG']    # the structs that can get an `auto fn close(self)`. Closing an `F` can store its pointer in its list
OP, OF = opt(P), opt(F)
HOLD, HOLD_MUTS = [NP, NP, KR, OP, OP, own(OP), LRR, PR, PR, own(PR)], [F, F, F, OF, OF, own(F), W, FQ, FQ, own(FQ)]   # more types for programs where something closes
SPANS, SPAN_MUTS = [span(I)] * 3 + [span(L)] * 3 + [span(P), span(RL), SV, SV, SW, own(span(I)), own(span(L)), opt(span(I)), opt(SV)], [SM, SM, SM, span(M)]
# Data with values in it that have a pointer, and also something that such a pointer could point at. A function that has a `&mut`
# to it can move those values out, and then they don't point into it.
FULL, FULL_RICH, FULL_MUTS, FULL_DICS = [LRR, LRR, opt(R), RQ, RQ, KR], [own(X), opt(X)], [own(MO), own(MO), MQ, MQ, opt(MO)], [dic(I, R), dic(I, R), dic(STR, R)]
# Structs with two pointers into one value. `JOINS`: a struct with a list and something that can be stored in it, and the struct
# with two pointers that it is made of: itself, or a `GN` or `GV` next to a list from somewhere else. `HOMES`: the values that the
# pointers can point into. A function that gets both pointers can store one behind the other, and then the value points
# into itself, or a list points into it. The compiler has to see that, also after the struct came out of a function or a list.
# In an `FB` and a `GB`, a `&` leads to a list with a `&mut` in it. A `&` to what that one points at can be stored, and then the list has to stay as it is.
JOINS = [(F, F), (F, F), (FM, FM), (FM, FM), (FB, FB), (FO, GB), (FO, GB), (FV, GV), (FG, GN), (FG, GN), (FP, GN), (FL, GN)]
HOMES = {F: [HL, HT, HT, H], FB: [HB], GB: [HC], FM: [HL, HT, HT, H], GV: [MO, W, M], GN: [IM, KI, IT, IT]}
class Kit:
    """Functions for this. `mix` stores one pointer behind the other in its parameter. `make` makes the struct with two pointers
    from a `&mut` to the value, or is None. `go` does everything with a value from its caller."""
    def __init__(k, t, two, home): k.t, k.two, k.home = t, two, home; k.make = k.go = None
class Now(threading.local):
    """About the program that this thread works on: the structs that close themselves, those that are generic, the
    types of its variables, and its functions and function types (`sigs`, by name). `ids` has the number of each of those in
    the small language, and `pairs` has the functions that are used as a value, each with its type. `half`: a struct may have a field that closes itself next to one with pointers that doesn't.
    The proven checker often refuses that, so it is rare. `bytes`: write `&[u8]` instead of `&str`,
    or a pointer to the first byte if it is 'one'."""
    closers = (); generic = (); types = {}; sigs = {}; ids = {}; pairs = {}; half = False; takes = True; moves = False; soon = False; bytes = BYTES; tasks = False; leaky = False; kinds = {}
now = Now()
MAPS = sorted({t for t in DICS + DIC_MUTS + FULL_DICS + [dic(I, J)] if t[0] == 'k'}, key=repr)

def kr(t):
    if t == I: return 'int'
    if two_ends(t): return f'Channel[{kr(STRUCTS[t[1]][0][1])}]'
    if t[0] in 'pe': n = t[1].rstrip('_'); return f"{n}[{', '.join(map(kr, STRUCTS[n]))}]" if n in now.generic else n
    if t == STR: return 'str'
    if t == VIEW and now.bytes: return '&u8' if now.bytes == 'one' else '&[u8]'
    if t[0] == 'k': return f'[{kr(t[1])}: {kr(t[2])}]'
    if t[0] == 'q': return kr(t[1]) + '?'
    if t[0] == 'f': return fn_type(now.sigs[t[1]])
    if t[0] == 'z': return f'&[{kr(t[1])}]'
    if t[0] in 'cnhx': return {'c': 'Sender', 'n': 'Receiver', 'h': 'Shared', 'x': 'Mutex'}[t[0]] + f'[{kr(t[1])}]'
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
    if t[0] == 'f': return f'f {now.ids[t[1]]}'
    if t[0] == 'z': return 'o r ' + core_ty(t[1], True)
    return {'c': 'cs', 'n': 'cr'}.get(t[0], t[0]) + ' ' + core_ty(t[1], True)
def entry(t):
    """A key and a value of a map. A value of a recursive type is in a box here."""
    return f"p {core_ty(t[1])} {'b ' + core_ty(t[2], True) if t[2] in NAMES else core_ty(t[2])}"
def part(t):
    """A type inside an enum or a `T?`."""
    return 'b ' + core_ty(t, True) if t in BOXED else core_ty(t)
def payload(fs): return 'i' if not fs else part(fs[0]) if len(fs) == 1 else f'p {part(fs[0])} {part(fs[1])}'
def cases(l): return l[0] if len(l) == 1 else f's {l[0]} {cases(l[1:])}'
def parts(t):
    """The types right inside a value."""
    return [t[1]] if t[0] == 'o' else [] if t == I or t[0] in 'rmz' else fields(t)
def fields(t):
    """The types right inside a struct, an enum, a `T?` or a map."""
    return t[1:] if t[0] == 'k' else STRUCTS[t[1]] if t[0] == 'p' else [f for _, fs in ENUMS[t[1]] for f in fs] if t[0] == 'e' else [t[1]] if t[0] == 'q' else []
def has_mut(t, seen=()):
    if t in seen: return False
    return t != I and (t[0] == 'm' or t[0] in 'orz' and has_mut(t[1], seen + (t,)) or any(has_mut(u, seen + (t,)) for u in fields(t)))
def closing(t, seen=()):
    """Something closes itself when a value of this type goes away."""
    if t in seen or t == I or t[0] in 'rmz': return False
    return t[0] == 'p' and t[1] in now.closers or any(closing(u, seen + (t,)) for u in ([t[1]] if t[0] in 'ohx' else fields(t)))   # what is in a channel isn't with any task
def shuts(t, seen=()):
    """There is a `Shared` or a `Mutex` in a `t`, or in what it sends, and something in that closes itself. The proof doesn't have these."""
    return t not in seen and (t[0] in 'hx' and closing(t[1]) or any(shuts(u, (*seen, t)) for u in ([t[1]] if t[0] in 'cnhx' else parts(t))))
def leads(t, seen=()):
    """The types of what the pointers in a `t` lead to."""
    if t[0] in 'rmz': return [own(t[1]) if t[0] == 'z' else t[1]]
    if t[0] in 'pe': return [] if t in seen else [u for v in parts(t) for u in leads(v, (*seen, t))]
    return leads(t[1], seen) if t[0] in 'oq' else leads(t[2], seen) if t[0] == 'k' else []
def sync(t, seen=()): return t not in seen and (t[0] in 'cnhx' or any(sync(u, (*seen, t)) for u in parts(t)))
def copies(t): return t == I or t[0] in 'rfz' or t[0] == 'q' and copies(t[1])

def paths(t, write=False, pre=()):
    """Everything that can be reached from a value without an index. '*' follows a pointer."""
    yield pre, t
    if t[0] == 'p':
        for k, u in enumerate(STRUCTS[t[1]]): yield from paths(u, write, pre + (k,))
    if t[0] == 'm' or t[0] == 'r' and not write: yield from paths(t[1], write, pre + ('*',))

class Fn:
    """`ret` and `err` are the types of the result and of the error, or None. The first parameter of a method is `self`."""
    method = closes = lib = False
    def __init__(f, name, params, ret, err=None): f.name, f.params, f.ret, f.err, f.body, f.out, f.lists, f.tries, f.end = name, params, ret, err, [], None, None, 0, ('out', f)
def library(name, t):
    """A method of `std/sync`. What `try_send` and `send_timeout` can't send is the error, so its type is `T`. In Kraken, it is in a `NotSent[T]`."""
    f = Fn(name, [('self', t)] if name == 'close' else [('self', ref(chan(t))), ('value', t)], None, None if name == 'close' else t); f.method = f.lib = True; return f
class FnType(Fn):
    """A function type. It has the parameters and the `from` lists of a function, but no body. `at`: the place that has the
    function, for a call through it. A place is a variable and a path, or a list and the variable with the index."""
    def __init__(h, name, f, at): super().__init__(name, f.params, f.ret, f.err); h.lists = says(f); h.at = at

# ---- Statements with other statements inside ----
# ('in', x, t, body): the last statement of the body makes `x`, or is what this is about, and the values before it are written
# inside it: `f(&xs[0], { xs.push(1); 0 })`. The other three are values that a body makes: ('pick', x, t, c, body, body) is
# `if c != 0 { .. } else { .. }`, ('both', x, '&&', c, body) is `c != 0 && { .. }` as a number, and ('or', x, t, o, body) is `o else { .. }`.
# ('match', x, t, m, e, u, names, body, ..) is `when e { .. }` for an enum of type `u`, with a value at the end of each arm.
INSIDE = ('in', 'pick', 'both', 'or', 'match')
HEADS = ('for', 'when', 'match')   # these can begin with a new value: `for x in &[p] { .. }`. It has no name, and lasts until all of this is over
def maker(n):
    """The variable that this statement makes, if its value could also be written without one."""
    return n[1] if n[0] in ('let', 'call', *INSIDE) or n[0] == 'fcall' and n[4] == 'try' else None
def named(n, x):
    """The same statement, but it makes `x`. So do the ends of its bodies."""
    return (n[0], x, *(y[:-1] + [named(y[-1], x)] if n[0] in INSIDE and isinstance(y, list) else y for y in n[2:]))
def operands(n):
    """The variables that this statement reads as a whole, in the order of their places in the text."""
    k = n[0]; root = lambda pl: [pl[1]]
    if k == 'let':
        r = n[3]; q = r[0]
        if q == 'add': return [*r[1:3]]
        if q in ('move', 'some', 'shared', 'sync'): return [r[1]]
        if q == 'pair': return [*r[1:3]]
        if q == 'make': return [*r[2]]
        if q == 'list': return [*r[1]]
        if q in ('swap', 'cut'): return root(r[1]) + [r[3]]
        if q in ('copy', 'clone', 'len', 'take', 'range', 'slice', 'copied'): return root(r[1])
        if q == 'borrow': return root(r[3])
        if q in ('item', 'at'): return root(r[3]) + [r[5]]
        if q in ('get', 'remove', 'has'): return root(r[2]) + [r[4]]
        return []
    if k in ('call', 'fcall'): return [] if any(isinstance(x, tuple) for x in n[3]) else [*n[3]]
    if k == 'assign': return [n[2]]
    if k in ('store', 'push'): return root(n[1]) + [n[3]]
    if k == 'put': return root(n[2]) + [*n[4:6]]
    if k == 'set': return root(n[2]) + [*n[4:6]]
    if k == 'change': return root(n[2]) + [*n[4:]]
    if k == 'for': return root(n[4])
    if k in ('when', 'match'): (m, _), x = n[1:3] if k == 'when' else n[3:5]; return [x] if m == 'own' else root(x[0])
    return [n[3]] if k in ('pick', 'both', 'or') else []
def times(x, n): return sum(times(x, y) for y in n) if isinstance(n, (tuple, list)) else int(n == x)
def written_in(b, k, x):
    """Can the value of `b[k]` be written in the next statement that uses `x`, without a variable?"""
    n = b[k]
    if maker(n) != x or sum(times(x, m) for m in b[k + 1:]) != 1: return False
    if n[0] == 'let' and (n[2][0] == 'f' or n[3][0] == 'lend' or n[3][0] == 'int' and n[3][1] < 0): return False
    user = next(m for m in b[k + 1:] if times(x, m)); r = user[3] if user[0] == 'let' else [*user, *(p[0] for p in user if user[0] in HEADS and isinstance(p, tuple) and p)]; at = next((p for p in r if isinstance(p, tuple) and p[:1] in (('v',), ('d',)) and p[1:] == (x,)), None)
    if not at: return not (user[0] == 'or' and n[0] == 'let' and n[3][0] in ('some', 'none'))   # Otherwise a place starts with it: `f(y).a`, or `&P(..)` for a value that closes at the end of the statement.
    new = n[0] in ('call', 'fcall', *INSIDE) or n[0] == 'let' and n[3][0] in ('pair', 'make', 'list', 'clone', 'swap', 'range')
    return new and (at[0] == 'd' or user[0] in HEADS or user[0] == 'let' and (r[0] in ('copy', 'clone', 'len') or r[0] == 'borrow' and not r[1] or n[3][0] == 'range' and r[0] in ('item', 'range', 'slice', 'copied')))
def tree(b, k):
    """The statements that can be written inside `b[k]`: those right before it that make what it reads, in the same order. Gives them
    by name, each with its own, and the number of the last statement that isn't one of them."""
    got = {}; j = k - 1
    for x in reversed(operands(b[k])):
        if j < 0 or not written_in(b, j, x): break
        m = b[j]; sub, j = tree(b, j); got[x] = (m, sub)
    return got, j
def ends_in(n):
    """The bodies of a statement that make its value."""
    return [x for x in n[1:] if isinstance(x, list)] if n[0] in INSIDE else []

class Gen:
    kit = None; nests = False; help = {}
    def __init__(g, rnd, fns=(), name='v', fn=None, muts=False, rich=False, dics=False, close=None):
        g.close = close or {}; g.muts = muts; g.rich = rich; g.dics = dics; g.r = rnd; g.plain = PLAIN + RICH * rich + (DICS + STRS) * dics + SPANS + [t for t in SYNC + LEAKY * now.leaky if not shuts(t)] * now.tasks; g.muts_ = MUTS + RICH_MUTS * rich + DIC_MUTS * dics + SPAN_MUTS; g.k = 0; g.scopes = [[]]; g.fns = list(fns); g.name = name; g.fn = fn; g.lent = []; g.moved = []; g.loops = 0; g.leaving = 0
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
        if t[0] in 'rmzcnhx' or g.leaving < 2 and g.r.random() < .3: return g.val(t, 2)
        if t == I: return g.let(I, ('int', 0))
        if t[0] in 'ok': return g.let(t, ('new', t[1]))
        if t == STR: return g.let(t, ('text', ''))
        if t[0] == 'q': return g.let(t, ('none',))
        if t[0] == 'e':
            i, fs = next((i, fs) for i, (_, fs) in enumerate(ENUMS[t[1]]) if t not in fs); b = [g.quick(u) for u in fs]
            s, x = g.let(t, ('make', i, tuple(y for _, y in b)))
        elif two_ends(t): return g.let(t, ('chan', 1))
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
            o += [('copy', pl, f) for pl, f in g.places(t)] + [('inside', pl, f) for pl, f in g.places(shared(t[1])) * 2]
            it = g.places(own(t[1])) + g.places(span(t[1]))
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
        if t[0] == 'z':
            o = [('range', *x) for x in g.places(own(t[1])) * 2 + g.places(t)] + [('copy', *x) for x in g.places(t)]; s = []
            if not o: s, x = g.val(own(t[1]), d, True); o = [('range', ('v', x), ())]
            x = r.choice(o)
            if x[0] == 'copy': return g.let(t, x, keep)
            for _ in range(r.randint(0, 2)): s += g.fill(t[1], *x[1:], 1)
            g.lent.append(x[1:]); a, y = g.let(t, (*x, *g.range(x[1:] in g.places(own(t[1])))), keep); return s + a, y
        if t[0] in 'cnhx':   # one more handle, or a new one
            cl = g.places(t); mv = [n for n, u in g.vars() if u == t]; q = g.owned(t); k = r.choice(['new'] + ['share'] * 3 * bool(cl) + ['move'] * bool(mv) + ['part'] * 3 * bool(q))
            if k == 'share': return g.let(t, ('share', *r.choice(cl)), keep)
            if k == 'move': return g.let(t, ('move', r.choice(mv)), keep)
            if k == 'part': return g.let(t, g.part(*r.choice(q)), keep)
            if t[0] in 'cn': a, c = g.let(ends(t[1]), ('chan', r.choice([1, 1, 2])), True); x = (int(t[0] == 'n'),); b, y = g.let(t, g.part(c, x) if r.random() < .6 else ('share', ('v', c), x), keep); return a + b, y
            a, x = g.val(t[1], d + 1); b, y = g.let(t, ('sync', x), keep); return a + b, y
        o = []
        cl = g.places(t); pp = g.places(own(t), True); mv = [n for n, u in g.vars() if u == t]
        tk = [x for x in g.places(t, True) if not (x[0][0] == 'd' and not x[1])] if t[0] == 'q' else []   # `(*p).take()` isn't Kraken
        if cl and not has_mut(t) and not closing(t) and not sync(t): o += ['clone'] * 2
        if pp and g.leaving < 2: o += ['pop'] * 2
        if mv: o += ['move'] * 2
        if tk: o += ['take'] * 3
        sw = g.places(t, True) if d < 2 else []; cut = g.places(own(t[1]), True) if t[0] == 'q' else []
        if sw: o += ['swap']
        rc = g.places(recv(t[1])) if t[0] == 'q' and now.tasks else []; ms = g.places(mutex(t)) if d < 2 and now.tasks else []
        if rc: o += ['recv'] * 4
        if ms: o += ['mswap'] * 2
        if cut: o += ['cut'] * 2
        sl = [x for w in (own(t[1][1]), t[1]) for x in g.places(w)] if t[0] == 'q' and t[1][0] == 'z' else []; sp = g.places(span(t[1])) if t[0] == 'o' and not has_mut(t) and not closing(t) else []
        if sl: o += ['slice'] * 4
        if sp: o += ['copied'] * 2
        gone = g.held_in(t[1], True) if g.dics and t[0] == 'q' else []
        if gone: o += ['remove'] * 3
        if g.owned(t): o += ['part'] * 2
        if t[0] in 'ok': o += ['new'] * 2
        elif t == STR: o += ['text'] * 2
        elif t[0] == 'q': o += ['none'] + ['some'] * 3 * (d < 3)
        elif t[0] == 'e': o += ['make'] * 3
        elif two_ends(t): o += ['chan'] * 2
        elif d < 3: o += ['pair'] * 2
        k = r.choice(o or ['none' if t[0] == 'q' else 'pair'])
        if k == 'recv': return g.let(t, ('recv', g.wait(), *r.choice(rc)), keep)
        if k == 'chan' or k == 'pair' and two_ends(t): return g.let(t, ('chan', r.choice([1, 1, 2])), keep)
        if k == 'mswap': pl, f = r.choice(ms); a, x = g.val(t, d + 1); b, n = g.let(t, ('mswap', pl, f, x), keep); return a + b, n
        if k == 'text': return g.let(t, ('text', r.choice(['a', 'a', 'a', 'b', ''])), keep)
        if k == 'slice': pl, f = r.choice(sl); g.lent.append((pl, f)); s = g.fill(t[1][1], pl, f, 1); a, n = g.let(t, ('slice', pl, f, r.choice([0, 0, 1, 2]), r.choice([0, 1, 1, 2])), keep); return s + a, n
        if k == 'copied': return g.let(t, ('copied', *r.choice(sp)), keep)
        if k == 'take': return g.let(t, ('take', *r.choice(tk)), keep)
        if k == 'part': return g.let(t, g.part(*r.choice(g.owned(t))), keep)
        if k == 'swap': pl, f = r.choice(sw); a, x = g.val(t, d + 1); b, n = g.let(t, ('swap', pl, f, x), keep); return a + b, n
        if k == 'cut': pl, f = r.choice(cut); s = g.fill(t[1], pl, f, d); a, i = g.let(I, ('int', r.choice([0, 0, 0, 1, -1]))); b, n = g.let(t, ('cut', pl, f, i), keep); return s + a + b, n
        if k == 'remove':
            dt, pl, f = r.choice(gone); s = g.fill_dic(dt, pl, f); a, x, kt = g.key(dt[1]); b, n = g.let(t, ('remove', dt, pl, f, x, kt), keep); return s + a + b, n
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
    def wait(g):
        """How long a task waits for a channel, in the small language."""
        return g.r.choice(['no', 'limit', 'long'])
    def tasks(g):
        """Something with a channel or a mutex, or a new task. Often the value that it takes is used again after it."""
        r = g.r; vs = [(pl, f, t) for t in {u: 0 for u in SYNC + LEAKY * now.leaky if u[0] in 'cnx' and not shuts(u)} for pl, f in g.places(t)]; go = [f for f in g.fns if not f.err and len(f.params) < 4]
        q = [f for f in go if len(f.params) == 1 and f.params[0][1][0] == 'm' and f.ret and leads(f.ret) and flat(f.params[0][1][1]) and not closing(f.params[0][1][1])]
        if q and r.random() < .25:   # a pointer to what is in a mutex. The compiler has to refuse that
            f = r.choice(q); a, x = g.val(f.params[0][1][1]); b, m = g.let(mutex(f.params[0][1][1]), ('sync', x), True); y = g.fresh(f.ret)
            return a + b + [('locked', y, f, ('v', m), ())] + g.look([(y, f.ret)])
        q = [f for f in go if not f.ret and (now.leaky or all(flat(t) for _, t in f.params))]
        if q and (not vs or r.random() < .4):
            f = r.choice(q); s = []; xs = []
            for _, t in f.params: b, x = g.val(t, 1); s += b; xs.append(x)
            return s + [('spawn', None, f, tuple(xs))] + g.again(s, xs)
        if not vs: return g.val(r.choice([t for t in g.plain if sync(t)] or [L]), 0, True)[0]
        pl, f, t = r.choice(vs); k = r.random(); u = t[1]
        if t[0] in 'cn':
            if k > .92: return g.let(I, ('waitall',))[0]
            if k > .8 and pl[0] == 'v' and not f: return [('call', None, library('close', t), [pl[1]])]
            if t[0] == 'n':
                if k > .65: return g.let(I, ('ended', pl, f))[0]
                s, x = g.let(opt(u), ('recv', g.wait(), pl, f), True); return s + g.look([(x, opt(u))])
            s, x = g.val(u, 1)
            if k < .2: return s + g.let(I, ('send', pl, f, x))[0] + g.again(s, [x])
            to = library(r.choice(['try_send', 'send_timeout']), u); a, p = g.let(ref(t), ('borrow', 0, t, pl, f)); s += a
            if k < .5: return s + g.call(to, False, how='else', args=[p, x])[0] + g.again(s, [x])
            # Kraken has no `else` here that goes on, so this is a loop with one round. What comes back is used after it.
            a, back = g.let(opt(u), ('none',), True); b, one = g.let(I, ('int', 1)); e, y = g.new_name(), g.new_name()
            return s + a + b + [('while', one, [('fcall', None, to, (p, x), 'else', e, [('let', y, opt(u), ('some', e)), ('assign', back, y), ('break',)]), ('break',)])] + g.look([(back, opt(u))]) + g.again(s, [x])
        q = [h for h in go if [w for _, w in h.params] == [mut(u)]]
        if q and k < .5: h = r.choice(q); x = g.fresh(h.ret) if h.ret else None; return [('locked', x, h, pl, f)] + (g.look([(x, h.ret)]) if x else [])
        s, x = g.val(u, 1)
        if k < .75: return s + [('change', 'set', pl, f, x)] + g.again(s, [x])
        b, y = g.let(u, ('mswap', pl, f, x), True); return s + b + g.look([(y, u)])
    def again(g, s, xs):
        """Sometimes use what a statement took. The compiler has to refuse that, unless it is a copy."""
        t = {n[1]: n[2] for n in s if n[0] == 'let'}; return g.look([(x, t[x]) for x in xs if x in t and g.r.random() < .15])
    def range(g, whole):
        """The two ends of a range. Without a number, it goes up to the end of the list. ('&', None) is `&xs`, and that is only for a list."""
        return g.r.choice([(None, None), (0, None), (0, None), (None, 0), (None, 1), (None, 1), (0, 1), (0, 1), (1, None), (1, None), (1, 1), (0, 2), (1, 2)] + [('&', None)] * 3 * whole)
    def owned(g, t):
        """The fields with a `t` that can be moved out of a variable. Nothing can be moved out of a struct that closes itself. Of a
        field and a field in it, only one ever moves."""
        def go(u, f):
            if f and u == t: yield f
            if u[0] == 'p' and u[1] not in now.closers and u[1][-1] != '_':
                for k, w in enumerate(STRUCTS[u[1]]): yield from go(w, f + (k,))
        return [] if copies(t) else [(n, f) for n, u in g.vars() if u[0] == 'p' for f in go(u, ()) if not any(f != h and f[:len(h)] == h[:len(f)] for m, h in g.moved if m == n)]
    def part(g, n, f): g.moved.append((n, f)); return ('part', n, f)
    def apart(g, d):
        """Move a field out of a struct, often only in one branch or in a loop. Use what is left, and maybe give the field a new value."""
        r = g.r; s = []; has = lambda x: [(t, f) for t in {w: 0 for f, w in paths(x[1]) if f and '*' not in f and not copies(w)} for n, f in g.owned(t) if n == x[0]]
        q = [x for x in g.vars() if x[1][0] == 'p' and has(x)]
        if q and r.random() < .6: x = r.choice(q)
        else:
            q = [t for t in g.plain + g.muts_ * g.muts if t[0] == 'p' and t[1] not in now.closers and g.may(t)]
            if not q: return s
            s, n = g.val(r.choice(q), 0, True); x = (n, dict(g.vars())[n])
            if not has(x): return s
        n = x[0]; t, f = r.choice(has(x)); more = lambda k=2: [y for _ in range(r.randint(0, k)) for y in g.stmt(max(0, d - 1))]
        def take():
            b, y = g.let(t, g.part(n, f)); return b + g.look([(y, t)]) * (r.random() < .5)
        def put(): b, y = g.val(t, 1); return b + [('store', ('v', n), f, y)]
        def inside(go): g.scopes.append([]); b = go(); g.scopes.pop(); return b
        rest = lambda: [y for p, w in paths(x[1]) if w in (L, STR) and '*' not in p and r.random() < .5 for y in g.let(I, ('len', ('v', n), p))[0]]
        def branch(): return take() + more(1) + (put() if r.random() < .25 else []) + (g.leave() if r.random() < .25 else [])
        def cond(): a, c = g.let(I, ('int', r.choice([0, 1]))); s.extend(a); return c
        k = r.random()
        if k < .2: s += take()
        elif k < .6:
            c = cond(); a, b = inside(branch), inside(lambda: branch() if r.random() < .3 else more(1)); s.append(('if', c, *((a, b) if r.random() < .5 else (b, a))))
        elif k < .7: s.append(('block', inside(branch)))
        else:   # in a loop, the field has to get a new value, or the loop ends
            a, c = g.let(I, ('int', 2)); s += a; g.loops += 1
            def go():
                s1, m = g.let(I, ('int', -1)); s2, e = g.let(I, ('add', c, m)); b = s1 + s2 + [('assign', c, e)] + more(1); h = r.random()
                if h < .35: return b + take() + more(1) + put() + more(1)
                if h < .7: s3, i = g.let(I, ('int', r.choice([0, 1]))); return b + s3 + [('if', i, inside(lambda: take() + [(r.choice(['break', 'break', 'continue']),)]), [])] + more(1)
                return b + put() + more(1) + take()
            b = inside(go); g.loops -= 1; s.append(('while', c, b))
        s += rest() + (put() + g.look([x]) if r.random() < .5 else more(1) + rest())
        if r.random() < .2: b, y = g.val(x[1], 1); s += b + [('assign', n, y)] + g.look([x])
        return s
    def ends(g, home, two):
        """Two separate parts of a `home` that the pointers in a `two` can point at."""
        A, B = STRUCTS[two[1]]; at = lambda u: [f for f, w in paths(home, u[0] == 'm') if w in (u[1], own(u[1]))]
        return g.r.choice([(x, y) for x in at(A) for y in at(B) if x[:len(y)] != y and y[:len(x)] != x])
    def aim(g, two, home, pl, f, x, y):
        """Make a struct with a pointer to `x` and one to `y`, both in the `home` at a place. If there is a list of what a pointer
        can point at, it points at the first item."""
        s = []; n = []
        for u, p in zip(STRUCTS[two[1]], (x, y)):
            if dict(paths(home))[p] == u[1]: a, m = g.let(u, ('borrow', int(u[0] == 'm'), u[1], pl, f + p))
            else: a, i = g.let(I, ('int', 0)); b, m = g.let(u, ('item', int(u[0] == 'm'), u[1], pl, f + p, i)); a += b
            s += a; n.append(m)
        a, z = g.let(two, ('pair', *n), True); return s + a, z
    def mixing(g, k, p, w):
        """What `mix` does with its parameter `p`, which has a `k.t` in it somewhere."""
        s = []; pl, f, t = ('v', p), (), w
        if t[0] == 'm': pl, t = ('d', p), t[1]
        if t[0] == 'q': y = g.new_name(); s.append(('unwrap', 'own', p, t, y, t[1], [], [('ret', None)])); inside = s[0][6]; pl, t = ('v', y), t[1]
        else: inside = s
        def one(pl, f, t, deep=False):   # get to an item of the list or the map at a place
            if t[0] == 'k': a, i = g.let(I, ('int', 0)); b, n = g.let(mut(t[2]), ('at', 1, t, pl, f, i, I)); return a + b, ('d', n), (), t[2]
            if (pl[0] == 'v' or not deep) and g.r.random() < .5: n = g.fresh(t[1]); return [('pop', n, t[1], pl, f, [('ret', None)])], ('v', n), (), t[1]
            a, i = g.let(I, ('int', 0)); b, n = g.let(mut(t[1]), ('item', 1, t[1], pl, f, i)); return a + b, ('d', n), (), t[1]
        if t[0] in 'ok':
            if pl[0] == 'v': a, n = g.let(t, ('move', p), True); inside += a; pl = ('v', n)   # a parameter can't be changed itself
            a, pl, f, t = one(pl, f, t); inside += a
        to = pl, f + (0, '*')
        if t[1] in ('FG', 'FV', 'FO'): f += (1,)
        if t[1] == 'FP': f += (1, '*')
        if t[1] == 'FL':
            if pl[0] == 'v' and (pl[1] == p or w[0] == 'q'): a, n = g.let(t, ('move', pl[1]), True); inside += a; pl = ('v', n); to = pl, (0, '*')
            a, q, f, _ = one(pl, f + (1,), own(GN), w not in (FL, mut(FL))); inside += a
        else: q = pl
        if t[1] in ('FB', 'FO'):
            a, i = g.let(I, ('int', 0)); b, y = g.let(ref(ML), ('item', 0, ML, q, f + (1, '*'), i)); c, x = g.let(RL, ('borrow', 0, L, ('d', y), ('*',)))
            inside += a + b + c + [('push', *to, x)]; return s
        a, x = g.let(RL, ('copy', q, f + (1,)) if t[1] != 'FM' and g.r.random() < .85 else ('borrow', 0, L, q, f + (1, '*'))); inside += a + [('push', *to, x)]; return s
    def joins(g, k, home=None):
        """Give two pointers into one value to a function that stores one behind the other. Then change what it points at, and
        use the list that it is in. `home`: a parameter that leads to the value."""
        r = g.r; H = k.home; x, y = g.ends(H, k.two); s = []; how = 'param' if home else r.choice(['var', 'var', 'item', 'item', 'map', 'place'])
        if H in (HB, HC) and how in ('item', 'map'): how = 'var'   # a function that gets an item with a list of `&mut` in it: the proven checker refuses the call
        q = g.places(H, True) if how == 'place' else []
        if home: at = ('d', home), ()
        elif q: at = r.choice(q)
        else:
            if H in (HB, HC): c, m = g.val(L, 2, True); s += c
            c, n = g.val(H, 2, True); s += c; at = ('v', n), ()
            if H in (HB, HC): c, z = g.let(ML, ('borrow', 1, L, ('v', m), ())); s += c + [('push', *at[:1], (1,), z)]
        for p, w in paths(H, True):   # items to point at
            if w == LL and dict(paths(H, True))[y] == LL: a, m = g.let(L, ('new', I)); c, i = g.val(I); s += a + c + [('push', ('v', m), (), i), ('push', at[0], at[1] + p, m)]
        if not home and not q:
            if how in ('item', 'map'):
                t = own(H) if how == 'item' else dic(I, H); a, l = g.let(t, ('new', H), True); s += a
                if how == 'item': s.append(('push', ('v', l), (), n))
                else: a, i = g.let(I, ('int', 0)); s += a + [('set', t, ('v', l), (), i, n)]
                g.scopes[-1].remove((n, H))
        def reach():   # a place with the value, from here
            if home or q or how in ('var', 'place'): return [], *at
            a, i = g.let(I, ('int', 0)); b, n = g.let(mut(H), ('item', 1, H, ('v', l), (), i) if how == 'item' else ('at', 1, t, ('v', l), (), i, I)); return a + b, ('d', n), ()
        out = None
        if k.t != k.two: a, out = g.let(LR, ('new', RL), True); s += a
        b, pl, f = reach(); g.scopes.append([])
        if k.make and r.random() < .7: a, h = g.let(mut(H), ('borrow', 1, H, pl, f)); z = g.fresh(k.two); b += a + [('call', z, k.make, [h])]
        else: a, z = g.aim(k.two, H, pl, f, x, y); b += a
        u = k.t
        if u != k.two:
            if u in (FP, FL):
                a, m = g.let(mut(GN), ('borrow', 1, GN, ('v', z), ())) if u == FP else g.let(own(GN), ('new', GN)); b += a
                if u == FL: b.append(('push', ('v', m), (), z))
                z = m
            a, c = g.let(mut(LR), ('borrow', 1, LR, ('v', out), ())); b += a; a, z = g.let(u, ('pair', c, z), True); b += a
        if not (u[1] in g.close and r.random() < .5):   # else it closes itself, and `close` may store it
            w = k.mix.params[0][1]; v = w[1] if w[0] == 'm' else w
            if v[0] == 'q': a, z = g.let(v, ('some', z), True); b += a
            if v[0] == 'o': a, c = g.let(v, ('new', v[1]), True); b += a + [('push', ('v', c), (), z)]; z = c
            if v[0] == 'k': a, c = g.let(v, ('new', v[1]), True); a1, i = g.let(I, ('int', 0)); b += a + a1 + [('set', v, ('v', c), (), i, z)]; z = c
            if w[0] == 'm': a, z = g.let(w, ('borrow', 1, v, ('v', z), ())); b += a
            b.append(('call', None, k.mix, [z]))
        g.scopes.pop()
        if r.random() < .7: s.append(('block', b))
        else: a, c = g.let(I, ('int', 1)); s += a + [('if', c, b, [])]
        a, pl, f = reach(); w = dict(paths(H))[y]
        if H in (HB, HC) and r.random() < .7: s += a; a, i = g.let(I, ('int', 0)); b, z = g.let(mut(ML), ('item', 1, ML, pl, f + y, i)); s += a + b; a, pl, f, y, w = [], ('d', z), (), ('*',), L
        new = r.random() < .6; c, n = g.let(w, ('new', w[1])) if new else g.val(w[1], 2)
        s += a + c + [('store' if new else 'push', pl, f + y, n)]
        a, pl, f = (([], ('v', out), ()) if out else reach()); s += a; a, i = g.let(I, ('int', 0)); s += a
        a, n = g.let(ref(RL), ('item', 0, RL, pl, f + (() if out else x), i)); return s + a + g.let(I, ('len', ('d', n), ('*',)))[0]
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
            q = [(n, u) for n, u in g.vars() if u == STR or u == VIEW and not BYTES]
            if q and r.random() < .6: return [], *r.choice(q)
            if not BYTES: t = VIEW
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
    def extend(g, t, pl, f):
        """`xs.extend(&items)`. Sometimes with the list itself, which is a mistake."""
        k = g.r.random(); s = []
        if k < .7:   # another list: a copy of this one, or a new one with one or two items
            s, y = g.let(t, ('clone', pl, f)) if k < .25 else g.let(t, ('new', t[1]))
            for _ in range(g.r.randint(1, 2)): a, x = g.val(t[1], 1); s += a + [('push', ('v', y), (), x)]
            pl_, f_ = ('v', y), ()
        a, x = g.let(span(t[1]), ('range', *((pl_, f_) if k < .7 else (pl, f)), '&', None)) if k < .8 else g.val(span(t[1]), 1); return s + a + [('change', 'extend', pl, f, x)]
    def texts(g):
        """Make pointers into texts, keep them in lists and structs, change a text, and use the pointers."""
        r = g.r; s = []; mine = lambda: [(n, t) for n, t in g.vars() if any(w == VIEW for w in inline(t)) or t[0] in 'rm' and VIEW in inline(t[1])]
        for _ in range(r.randint(2, 5)):
            k = r.random(); t = r.choice([own(VIEW), own(VIEW), own(TX)]); q = g.places(STR if k < .3 else VIEW if k < .4 else t, True)
            if k < .4 and q: s += g.change(STR if k < .3 else VIEW, *r.choice(q))
            elif k < .7:
                if q and r.random() < .8: pl, f = r.choice(q)
                else: a, x = g.val(t, 0, True); s += a; pl, f = ('v', x), ()
                a, x = g.val(t[1], 1); s += a + [('push', pl, f, x)] if r.random() < .4 else g.extend(t, pl, f)
            else: s += g.val(r.choice([VIEW, VIEW, VIEW, STR, TX, TX, t, opt(VIEW), ref(TX), mut(TX), mut(STR)] + [TM, TM] * g.muts), 0, True)[0]
            if (l := mine()) and r.random() < .5: s += g.look([r.choice(l[-6:])])
        return s + g.look(l[-3:] if (l := mine()) else [])
    def lists(g, d):
        """Loop over a list, or change it with one of its methods."""
        r = g.r; s = []; kinds = sorted({t for t in g.plain + g.muts_ * g.muts if t[0] == 'o' and g.may(t)}, key=repr); q = [(t, *x) for t in kinds for x in g.places(t, True)]
        if q and r.random() < .8: t, pl, f = r.choice(q)
        else: t = r.choice(kinds); s, x = g.val(t, 0, True); pl, f = ('v', x), ()
        for _ in range(r.randint(0, 2)): s += g.fill(t[1], pl, f, 1)
        k = r.choice(['for'] * 6 + ['insert', 'append', 'truncate', 'clear'] * 2 + ['reverse', 'cut', 'cut', 'swap'] + ['extend'] * 3 * (not has_mut(t) and not closing(t)))
        if k == 'for': return s + g.each(t, pl, f, d)
        a, i = g.let(I, ('int', r.choice([0, 1, 1, 2, -1] if k == 'truncate' else [0] * 6 + [1] * 2 + [-1] * (k == 'cut')))); s += a
        x = None
        if k in ('insert', 'append'): a, x = g.val(t[1] if k == 'insert' else t, 1); s += a
        if k == 'extend': return s + g.extend(t, pl, f)
        if k == 'swap':
            a, x = g.val(t[1], 1); b, p = g.let(mut(t[1]), ('item', 1, t[1], pl, f, i)); c, n = g.let(t[1], ('swap', ('d', p), (), x), True); s += a + b + c; u = t[1]
        elif k == 'cut': a, n = g.let(opt(t[1]), ('cut', pl, f, i), True); s += a; u = opt(t[1])
        else:
            s.append(('change', k, pl, f, *{'insert': (i, x), 'append': (x,), 'truncate': (i,)}.get(k, ())))
            if flat(t[1]) or r.random() < .2: return s
            if k == 'clear': return s + g.clash([], None)
            a, n = g.pop(t[1], pl, f, True); s += a; u = t[1]   # is it still known what is in the list?
        return s + (g.clash([(n, u)], ((pl, f), t, 1)) if r.random() < .6 else [])
    def slices(g, d):
        """Make a part of a list, or a part of a part. Then loop over it, or change something before it is used."""
        r = g.r; s = []; u = r.choice([u for u in [I, I, L, L, L, P, RL, RL, RL, R, R, STR] + [M] * g.muts if g.may(u)]); t = span(u); q = g.places(own(u), True)
        if q and r.random() < .7: pl, f = r.choice(q)
        else: s, x = g.val(own(u), 0, True); pl, f = ('v', x), ()
        for _ in range(r.randint(0, 3)): s += g.fill(u, pl, f, 1)
        g.lent.append((pl, f)); at = ((pl, f), own(u), 1); k = r.random()
        if k < .2:
            a, o = g.let(opt(t), ('slice', pl, f, r.choice([0, 0, 1, 2]), r.choice([0, 1, 1, 2]))); y = g.new_name(); b = g.leave()
            return s + a + [('unwrap', 'own', o, opt(t), y, t, g.branch([(y, t)], r.randint(0, 2), d - 1, at), b)]
        a, x = g.let(t, ('range', pl, f, *g.range(True)), True); s += a; names = [(x, t)]
        if k < .4: a, x = g.let(t, ('range', ('v', x), (), *g.range(False)), True); s += a; names.append((x, t))
        if k > .7: s += g.each(t, ('v', x), (), d)
        elif k > .6: a, y = g.item(0, ref(u), ('v', x), (), True); s += a; names.append((y, ref(u)))
        out = [(w, h) for w, h in paths(u) if '*' not in w and h[0] in 'rz']
        if out and r.random() < .6:   # a pointer that is in the list. It needs what it points at, but not the list
            w, h = r.choice(out); a, y = g.item(0, ref(u), ('v', x), (), True); c, z = g.let(h, ('copy', ('d', y), w), True); return s + a + c + g.clash([(z, h)], r.choice([None, None, at]))
        if r.random() < .3: a, _ = g.let(t, ('range', pl, f, *g.range(True))); s += a + [('assign', x, _)]   # the other names may still have the old one
        return s + g.clash(r.sample(names, r.randint(1, len(names))), at) if r.random() < .8 else s
    def loop_parts(g, d):
        """A loop over a list whose items have more than one part, so that the loop can keep one of them."""
        t = own(g.r.choice([u for u in [P, P, R, LL, LL, Q, SV, L, own(P)] + [M, T, W, H] * g.muts if g.may(u)])); s, x = g.val(t, 0, True)
        for _ in range(g.r.randint(1, 3)): s += g.fill(t[1], ('v', x), (), 1)
        return s + g.each(t, ('v', x), (), d)
    def way(g, m, u, d=0):
        """Which part of an item a loop keeps: the path to it, maybe with a loop over a list in it. Also gives its type."""
        q = [(f, v) for f, v in paths(u, bool(m))]; into = [(f, v) for f, v in q if v[0] == 'o' and (m or not copies(v[1]))]
        if d < 2 and into and g.r.random() < .4: f, v = g.r.choice(into); more, x = g.way(m, v[1], d + 1); return [(f, v), *more], x
        f, v = g.r.choice(q); return [(f, None)], v
    def each(g, t, pl, f, d):
        """A loop over a list, or over a `&[T]`. It often keeps its items, or a part of each, and uses them after the loop."""
        r = g.r; u = t[1]; m = None if t[0] == 'z' else int(r.random() < .75); w = mut(u) if m else u if copies(u) else ref(u); s = []; y = g.new_name(); how = r.choice(['push'] * 3 + ['last', 'no', 'no']) if w != I else 'no'; item = w; way = None
        if how != 'no' and w[0] in 'rm' and r.random() < .8: way, v = g.way(m, u); w = mut(v) if m else ref(v)
        if how == 'push': s, k = g.let(own(w), ('new', w), True)
        if how == 'last': s, k = g.let(opt(w), ('none',), True)
        def keep(y=y, way=way):
            if way and way[0][1]:
                (f, v), *more = way; x = g.new_name(); g.loops += 1; b = keep(x, more) + (g.leave() if r.random() < .1 else []); g.loops -= 1; return [('for', int(bool(m)), x, mut(v[1]) if m else ref(v[1]), ('d', y), f, b)]
            a = []
            if way: a, y = g.let(w, ('borrow', int(bool(m)), w[1], ('d', y), way[0][0]))
            if how == 'push': return a + [('push', ('v', k), (), y)]
            b, o = g.let(opt(w), ('some', y)); return a + b + [('assign', k, o)]
        inside = lambda names, n: g.branch(names, r.randint(*n), d - 1, ((pl, f), t, 1)); g.loops += 1; g.lent.append((pl, f)); c = r.random()
        if how == 'no': b = inside([(y, item)], (1, 3))
        elif c < .5: b = keep() + inside([(y, item)] * bool(way), (0, 2))
        elif c < .8: b = inside([(y, item)], (0, 2)) + keep()
        else: a, i = g.let(I, ('int', r.choice([0, 1]))); b = a + [('if', i, keep(), inside([(y, item)], (0, 1)))]
        g.loops -= 1; s.append(('for', m, y, item, pl, f, b)); g.lent.append((pl, f))
        if how == 'no': return s
        if r.random() < .3 and (pl, f) in g.places(t, True): s += g.change(t, pl, f)
        if how == 'push':
            if r.random() < .3: s.append(('change', 'reverse', ('v', k), ()))
            a, n = g.pop(w, ('v', k), (), True); return s + a + g.clash([(n, w)], ((pl, f), t, 1))
        z = g.new_name(); b = g.leave(); return s + [('unwrap', 'own', k, opt(w), z, w, g.branch([(z, w)], r.randint(0, 2), d - 1, ((pl, f), t, 1)), b)]
    def use(g):
        q = [x for t in g.plain if t[0] in 'oksz' for x in g.places(t)]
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
        return s + g.look(names)
    def look(g, names):
        """Use some variables."""
        s = []
        for n, t in names:
            if t[0] == 'z' and t[1] != I and g.r.random() < .6: y = g.new_name(); w = t[1] if copies(t[1]) else ref(t[1]); s.append(('for', None, y, w, ('v', n), (), g.look([(y, w)]))); continue
            u = [('len', ('d', n) if f[:1] == ('*',) else ('v', n), f[f[:1] == ('*',):]) for f, w in paths(t) if w in (L, STR) or w[0] == 'z']
            s += g.let(I, g.r.choice(u))[0] if u else g.let(ref(t), ('borrow', 0, t, ('v', n), ()))[0]
        return s
    def change(g, t, pl, f):
        """Change the data at a place."""
        if t == L: s, x = g.val(I); return s + [('push', pl, f, x)]
        if t == STR:
            if pl[0] == 'v' and not f and g.r.random() < .5: return g.let(t, ('move', pl[1]))[0]
            s, x = g.let(t, ('text', 'b')); return s + [('store', pl, f, x) if pl[0] == 'd' or f else ('assign', pl[1], x)]
        if t[0] == 'o' and g.r.random() < .6: s, x = g.val(t[1], 1); return s + [('push', pl, f, x)]
        if t[0] != 'k': s, x = g.val(t, 1); return s + [('store', pl, f, x) if pl[0] == 'd' or f else ('assign', pl[1], x)]
        if g.r.random() < .5: return g.set(t, pl, f)
        s, x, kt = g.key(t[1]); return s + g.let(opt(t[2]), ('remove', t, pl, f, x, kt))[0]
    def reuse(g, d):
        """Call a function that moves values out of data. Then change that data, and use the values."""
        r = g.r; fs = [f for f in g.fns if any(moves_out(f, k, t) for k, t in [('return', f.ret), ('fail', f.err), *((n, t[1]) for n, t in f.params if t[0] == 'm')] if t)]
        if not fs: return []
        f = r.choice(fs); k = len(g.lent); s, n = g.call(f, True, new=r.random() < .7); lent = [x for x in g.lent[k:] if x[0][1] in dict(g.vars())]
        def more(names):
            o = []
            for pl, p in r.sample(lent, min(2, len(lent))):
                t = g.behind(pl, p)[1]
                if (pl, p) in g.places(t, True) and t != I: o += g.change(t, pl, p)
            if r.random() < .3: o += g.call(f, True)[0]
            old = [(x[0][1], g.behind(*x)[1]) for x in lent if x[0][0] == 'v' and not x[1]]
            return o + g.look([x for x in names + r.sample(old, min(2, len(old))) if x[1] != I])
        if n and f.ret[0] == 'q' and r.random() < .7:
            y = g.new_name(); b = g.leave(); g.scopes.append([(y, f.ret[1])]); c = more([(y, f.ret[1])]); g.scopes.pop()
            return s + [('unwrap', 'own', n, f.ret, y, f.ret[1], c, b)]
        return s + more([(n, f.ret)] if n else [])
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
        r = g.r; kinds = sorted({t for t in RICH + SPANS + (RICH_MUTS if g.muts else []) + (HOLD + HOLD_MUTS * g.muts if g.close else []) if t[0] in 'eq' and g.may(t)}, key=repr)
        m = r.choice(['own', 0, 1, 1]); s = []
        if m == 'own': q = [(n, t) for n, t in g.vars() if t in kinds]
        else: q = [((pl, f), t) for t in kinds for pl, f in g.places(t, bool(m))]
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
    def left(g, d):
        """An arm for two cases, one of them with a pointer in it. It takes nothing out, changes what the pointer leads to, and uses the enum again.
        Or an arm for one case with a `&` in it, which only copies the `&`."""
        if g.r.random() < .5:
            s, l = g.let(L, ('new', I), True); a, p = g.let(RL, ('borrow', 0, L, ('v', l), ()), True); g.scopes[-1].remove((p, RL)); b, y = g.let(X, ('make', 0, (p,)), True)
            names = tuple(tuple(g.new_name() for _ in fs) for _, fs in ENUMS['X']); first = g.change(L, ('v', l), ()) * (g.r.random() < .8) + g.look([(y, X)])
            return s + a + b + [('when', ('own', False), y, X, names, first, g.branch(list(zip(names[1], ENUMS['X'][1][1])), g.r.randint(0, 2), d - 1))]
        s, l = g.let(L, ('new', I), True); a, p = g.let(ML, ('borrow', 1, L, ('v', l), ()), True); b, y = g.let(Y, ('make', 0, (p,)), True); names = tuple(tuple(g.new_name() for _ in fs) for _, fs in ENUMS['Y'])
        body = g.change(L, ('v', l), ()) * (g.r.random() < .8) + g.look([(y, Y)])
        return s + a + b + [('when', ('own', False), y, Y, names, g.branch(list(zip(names[0], ENUMS['Y'][0][1])), g.r.randint(0, 2), d - 1), body, again(body))]
    def taken(g, d):
        """Put a pointer in an enum or a `T?`, maybe in a struct, and take it out again."""
        s, p = g.val(ML)
        if g.r.random() < .4:
            a, y = g.let(Y, ('make', 0, (p,)), True)
            return s + a + [g.when(y, Y, 'own', lambda ys, fs: g.branch(list(zip(ys, fs)), g.r.randint(0, 2), d - 1))]
        a, o = g.let(OM, ('some', p), True); s += a; pl = (('v', o), ())
        if g.r.random() < .5 and g.may(U): a, e = g.val(E, 2); b, u = g.let(U, ('pair', o, e), True); s += a + b; g.scopes[-1].remove((o, OM)); pl = (('v', u), (0,))
        a, x = g.let(OM, ('take', *pl), True); y = g.new_name(); b = g.leave()
        return s + a + [('unwrap', 'own', x, OM, y, ML, g.branch([(y, ML)], g.r.randint(0, 2), d - 1), b)]
    def when(g, x, t, m, branch):
        """A branch for each variant. Often two of them have the same body, and a variable in common. `Kr` makes one arm of these:
        `E1(x) | E2(_, x) { .. }`. The small language has two branches."""
        vs = ENUMS[t[1]]; names = [[g.new_name() for _ in fs] for _, fs in vs]
        both = [(i, a, j, b) for i, (_, fs) in enumerate(vs) for j in range(i) for a, u in enumerate(fs) for b, w in enumerate(vs[j][1]) if u == w]; same = ()
        if both and g.r.random() < .6:
            i, a, j, b = g.r.choice(both); names[i][a] = names[j][b]; body = branch(names[j][b:b + 1], vs[j][1][b:b + 1]); same = {i: body, j: again(body)}
        names = tuple(map(tuple, names))
        given = m != 'own' and g.behind(*x) == (m, t) and g.r.random() < .5   # `when p` instead of `when &mut *p`
        return ('when', (m, given), x, t, names, *(same[k] if k in same else branch(ys, fs) for k, (ys, (_, fs)) in enumerate(zip(names, vs))))
    def shut(g):
        """Close a variable early, or give one a new value that is made from its old one."""
        r = g.r; vs = [(n, t) for n, t in g.vars() if t[0] == 'p']
        q = [x for x in vs if x[1][1] in g.close]
        if q and r.random() < .5: n, t = r.choice(q); return g.call(g.close[t[1]], False, args=[n])[0]
        q = [x for x in vs if any(u[0] == 'm' for u in STRUCTS[x[1][1]]) and all(u[0] in 'mr' or g.may(u) for u in STRUCTS[x[1][1]])]
        if not q: return []
        n, t = r.choice(q); s = []; xs = []
        for k, u in enumerate(STRUCTS[t[1]]):
            a, x = g.let(u, ('borrow', int(u[0] == 'm'), u[1], ('v', n), (k, '*'))) if u[0] in 'mr' and (r.random() < .6 or not g.may(u)) else g.val(u)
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
        return all(g.may(u, seen + (t,)) for u in ([t[1]] if t[0] in 'ormzcnhx' and len(t) > 1 else fields(t)))
    def side(g):
        """Something that happens in the middle of another statement."""
        r = g.r; k = r.random(); q = [x for x in g.lent[-6:] if x[0][1] in dict(g.vars())]
        if k < .45 and q:
            pl, f = r.choice(q); t = g.behind(pl, f)[1]
            if t != I and (pl, f) in g.places(t, True): return g.change(t, pl, f)
        return g.clash([], None) if k < .6 else g.stmt(0)
    def inner(g, t, d):
        """A value for the middle of a statement. It can be a block, or have a part that doesn't always run."""
        r = g.r; k = r.random()
        if t[0] == 'r' and t[1][0] in 'opeqsk' and k < .25:   # a pointer to a new value, which goes away when the whole statement ends
            a, x = g.inner(t[1], d) if r.random() < .4 else g.val(t[1], 2); b, y = g.let(t, ('borrow', 0, t[1], ('v', x), ())); return a + b, y
        if d < 1 or k < .45: return g.val(t, 2)
        n = g.new_name()
        def body(make=None):
            g.scopes.append([]); b = g.side() if r.random() < .8 else []; s, x = make() if make else g.inner(t, d - 1)
            if r.random() < .06: b.append(('if', flag(), g.leave(), []))
            s = s[:-1] + [named(s[-1], n)] if s and maker(s[-1]) == x else s + [('let', n, t, ('move', x))]
            g.scopes.pop(); return b + s
        def flag(): a, c = g.let(I, ('int', r.choice([0, 1]))); g.before += a; return c
        if t == I and r.random() < .4: return [('both', n, r.choice(['&&', '||']), flag(), body(lambda: g.let(I, ('int', r.choice([0, 1])))))], n
        if t[0] not in 'qf' and k < .55: a, o = g.val(opt(t), 1); return a + [('or', n, t, o, body())], n
        if k < (.6 if t[0] in 'rz' else .75): return [('in', n, t, body())], n
        def far(make):
            """A value with pointers to what is outside of the branch. The compiler refuses one to what is made in it, because that goes away at its end."""
            def go(): inside = g.scopes.pop(); x = make(); g.scopes.append(inside); return x
            return go
        out = leads(t) and r.random() < .85
        for u in leads(t) if out else []:   # something for them to lead to, made before the whole statement
            if not g.places(u, True) or r.random() < .5: old = g.scopes; g.scopes = old[:g.first]; g.before += g.val(u, 2, True)[0]; g.scopes = old
        # Sometimes a `&mut T` in one branch and a `&T` in the other one.
        def shared(): a, x = g.val(mut(t[1] if t[0] == 'r' else own(t[1])), 2 if out else 1); b, y = g.let(t, ('shared', x)); return a + b, y
        usual = lambda: g.val(t, 2)
        other = [far(usual)] * 2 if out else [None, None]
        if t[0] in 'rz' and (t != VIEW or not BYTES) and r.random() < .6: other[0] = far(shared) if out else shared
        r.shuffle(other)
        return [('pick', n, t, flag(), body(other[0]), body(other[1]))], n
    def nested(g, d):
        """A statement with blocks and new values in the middle of it."""
        r = g.r; g.before = []; g.scopes += [[], []]; g.first = len(g.scopes) - 1   # one for what is made before the statement, one for the rest
        s = []; t = None; k = r.random(); y = None
        def add(t): a, x = g.inner(t, 2); s.extend(a); return x
        kinds = g.plain + g.muts_ * g.muts; q = [f for f in g.fns if f.params and not (f.err and (not g.fn or g.fn.err != f.err))]; fs = [f for f in q if len(f.params) > 1] * 3 + q
        spots = lambda ok: [(t, pl, f) for t in sorted(set(kinds), key=repr) if ok(t) and g.may(t) for pl, f in g.places(t, True)]
        def near(l): m = [x for x in l if x[1:] in g.lent[-8:]]; return r.choice(m if m and r.random() < .6 else l)
        if fs and k < .5:
            f = r.choice(fs); xs = [add(u) for _, u in f.params]; t = f.ret; y = g.new_name() if t else None
            s.append(('fcall', y, f, tuple(xs), 'try', g.new_name(), []) if f.err else ('call', y, f, xs))
        elif k < .6:
            t = r.choice([t for t in kinds if t[0] == 'p' and g.may(t)]); xs = [add(u) for u in STRUCTS[t[1]]]; y = g.new_name(); s.append(('let', y, t, ('pair', *xs)))
        elif k < .85 and (q := spots(lambda t: t[0] == 'o')):
            t_, pl, f = near(q); how = r.choice(['push', 'push', 'put', 'put', 'insert', 'append', 'cut'])
            if how == 'push': s.append(('push', pl, f, add(t_[1])))
            elif how == 'append' and not has_mut(t_) and not closing(t_) and r.random() < .5: s.append(('change', 'extend', pl, f, add(span(t_[1]))))
            elif how == 'append': s.append(('change', how, pl, f, add(t_)))
            else:
                i = add(I)
                if how == 'cut': t = opt(t_[1]); y = g.new_name(); s.append(('let', y, t, ('cut', pl, f, i)))
                else: x = add(t_[1]); s.append(('put', t_[1], pl, f, i, x) if how == 'put' else ('change', how, pl, f, i, x))
        elif k < .92 and g.dics and (q := spots(lambda t: t[0] == 'k')): t_, pl, f = near(q); s.append(('set', t_, pl, f, add(t_[1]), add(t_[2])))
        elif q := spots(lambda t: t != I):
            t_, pl, f = near(q); x = add(t_)
            if r.random() < .3: t = t_; y = g.new_name(); s.append(('let', y, t, ('swap', pl, f, x)))
            else: s.append(('store', pl, f, x) if pl[0] == 'd' or f else ('assign', pl[1], x))
        del g.scopes[-2:]
        if not s: return g.before
        o = g.before + [('in', y, t, s)]
        if y: g.scopes[-1].append((y, t))
        return o + (g.clash([(y, t)] if y and t != I else [], None) if r.random() < .6 else [])
    def choice(g):
        """A choice between pointers to two variables. One of these changes, or goes away, and then the pointer is used."""
        r = g.r; u = r.choice([u for u in g.plain if g.may(u)]); s = []; y = g.new_name(); xs = []
        t = span(u[1]) if u[0] == 'o' and u != STR and not BYTES and r.random() < .4 else ref(u)
        def new(): a, x = g.val(u, 1, True); xs.append(x); return a + (g.fill(u[1], ('v', x), (), 1) if u[0] == 'o' else [])
        short = r.random() < .3   # the second one is in a block of its own
        s += new()
        if short: last = g.new_name(); s.append(('let', last, t, ('range', ('v', xs[0]), (), None, None) if t[0] == 'z' else ('borrow', 0, u, ('v', xs[0]), ()))); outer = s; s = []; g.scopes.append([])
        s += new(); r.shuffle(xs); a, c = g.let(I, ('int', r.choice([0, 1]))); s += a
        def way(x, change):
            if change: a, z = g.let(mut(u), ('borrow', 1, u, ('v', x), ())); return a + [('let', y, t, ('shared', z))]
            return [('let', y, t, ('range', ('v', x), (), None, None) if t[0] == 'z' else ('borrow', 0, u, ('v', x), ()))]
        how = r.choice([(0, 0), (0, 1), (1, 0), (1, 1)]) if t != VIEW or not BYTES else (0, 0)
        s.append(('in', y, t, [('pick', y, t, c, way(xs[0], how[0]), way(xs[1], how[1]))]))
        if short: g.scopes.pop(); return outer + [('block', s + [('assign', last, y)])] + g.look([(last, t)])
        g.scopes[-1].append((y, t)); g.lent += [(('v', x), ()) for x in xs]
        return s + (g.change(u, ('v', r.choice(xs)), ()) if u != I and r.random() < .8 else []) + g.look([(y, t)])
    def ordered(g):
        """One statement where the order of its parts matters: a pointer into a list is made, moved or read on the way, and the list
        changes. Most of these are wrong, and the compiler has to see it. The first five are the cases of `Order.lean`."""
        r = g.r; o = []; coin = lambda: r.random() < .5
        def make(b, t, rhs, keep=False): a, x = g.let(t, rhs, keep); b.extend(a); return x
        def new(b): return make(b, L, ('new', I))
        def look(b, keep=False): i = make(b, I, ('int', 0)); return make(b, RL, ('item', 0, L, ('v', xs), (), i), keep)   # `&xs[0]`
        def to(b, x, keep=False): return make(b, RL, ('borrow', 0, L, ('v', x), ()), keep)
        def some(b): return look(b) if coin() else to(b, y)
        def change(b, v, i=None):
            """`xs` changes, with the new item `v`."""
            k = r.choice(['push', 'put', 'insert', 'renew']); i = i or k in ('put', 'insert') and make(b, I, ('int', 0))
            if k == 'push' and not i: b.append(('push', ('v', xs), (), v))
            elif k == 'renew' and not i: z = make(b, LL, ('new', L)); b.append(('assign', xs, z))
            else: b.append(('put', L, ('v', xs), (), i, v) if k == 'put' else ('change', 'insert', ('v', xs), (), i, v))
        def block(go, x=None): b = []; go(b); return b[:-1] + [named(b[-1], x)] if x else b
        def value(b, t, go): x = g.new_name(); b.append(('in', x, t, block(go, x))); return x   # a block that ends with a value
        def one(go):
            o.append(('in', None, None, block(go)))
            if k in (7, 8) and kept: change(o, new(o)); o.extend(read([kept] * (r.random() < .8)))
        def read(l): return [y for x in l for y in g.look([(x, RL)])]
        xs = make(o, LL, ('new', L), True); o.append(('push', ('v', xs), (), new(o))); y = make(o, L, ('new', I), True)
        def fresh(b): make(b, L, ('new', I))
        closers = [n for n in g.close if RL in STRUCTS[n]]; k = r.choice([1, 2, 3, 5, 6] + [4] * bool(closers) + [7, 8, 9, 10, 11] * 2)
        def call(b, how, x): f = g.help[how]; y = g.new_name(); b.append(('call', y, f, [x])); return y
        def hold(b, t, p):
            """A new value of type `t` with the pointer `p` in it."""
            if t == LR and g.help and coin(): return call(b, 'hold', p)
            if t in (LRR, own(X)): return make(b, t, ('list', (hold(b, t[1], p),)))
            if t == LR: return make(b, t, ('list', (p,) if coin() else (p, to(b, y))))
            if t == X: return make(b, t, ('make', 0, (p,)) if coin() else ('make', 1, (p, new(b))))
            return make(b, t, ('pair', p, new(b)))
        def out_of(b, p):
            """The pointer `p`, put into a new value and read out of it again."""
            if g.help and coin(): return call(b, 'out', make(b, ref(R), ('borrow', 0, R, ('v', hold(b, R, p)), ())))
            if g.help and coin(): q = call(b, 'first', make(b, ref(LR), ('borrow', 0, LR, ('v', hold(b, LR, p)), ()))); return make(b, RL, ('copy', ('d', q), ()))
            return make(b, RL, ('copy', ('v', hold(b, R, p)), (0,)))
        kept = to(o, y, True) if k in (7, 8) and r.random() < .4 else None   # a pointer that something reads after the statement
        def later(b, l):
            """`xs` changes, and then something reads what is in `l`. Or a pointer in `l` is kept for later."""
            q = [n for n, t in l if t == RL and kept]
            if q: b.append(('assign', kept, make(b, RL, ('copy', ('v', r.choice(q)), ()))))
            if r.random() < (.2 if q else .8): change(b, new(b))
            if r.random() < .8: b.extend(g.look(l))
        def opened(b, own_, kind):
            """`when E` or `when &E` for a new enum. `kind` writes an arm, with the names of the arm that have a pointer or a list,
            or with the enum itself: an arm that takes nothing out can use it again."""
            u = X if not own_ or coin() else E; h = hold(b, X, some(b)) if u == X else make(b, E, ('make', 0, (new(b),))); m = 'own' if own_ else 0; vs = ENUMS[u[1]]; names = tuple(tuple(g.new_name() for _ in fs) for _, fs in vs)
            return (m, False), h if own_ else (('v', h), ()), u, names, *(block(lambda b2: kind(b2, [(h, u)] if own_ and r.random() < .3 else [(n, t if m == 'own' or copies(t) else ref(t)) for n, t in zip(ns, fs)], u)) for ns, (_, fs) in zip(names, vs))
        if k == 7:   # a loop over a new list: the list has no name, and the loop needs it until it is over
            t = r.choice([LR, LR, LRR, own(X)]); w = g.new_name(); m = r.choice([0, 'own']); wt = t[1] if m == 'own' or copies(t[1]) else ref(t[1])
            def go(b): h = hold(b, t, some(b)); b.append(('for', m, w, wt, ('v', h), (), block(lambda b2: later(b2, [(w, wt)]))))
            g.loops += 1; one(go); g.loops -= 1; return o
        if k == 8:   # `when` on a new enum, or on a pointer to one
            one(lambda b: b.append(('when', *opened(b, coin(), lambda b2, l, _: later(b2, l))))); return o
        if k == 9:   # a `when` that gives back a pointer. It leads into `xs`, or into what the arm took out of the enum
            def arm(b, l, u):
                q = [(n, t) for n, t in l if t in (L, RL, ref(L))]; n, t = r.choice(q) if q and r.random() < .7 else (y, L)   # not every arm leads to the same place
                if t == L: to(b, n)
                elif coin(): make(b, RL, ('copy', ('v', n), ()))
                else: make(b, RL, ('borrow', 0, L, ('d', n), ()))
            def go(b):
                x = g.new_name(); how = opened(b, r.random() < .7, lambda b2, l, u: arm(b2, l, u)); how = (*how[:4], *([*a[:-1], named(a[-1], x)] for a in how[4:])); b.append(('match', x, RL, *how))
                if r.random() < .3: b.append(('let', g.new_name(), I, ('len', ('d', x), ())))
                else: z = value(b, L, lambda b: (change(b, new(b)) if r.random() < .8 else None, fresh(b))); b.append(('let', g.new_name(), ('p', 'R'), ('pair', x, z)))
            one(go); return o
        if k == 11:   # the condition of an `if` or a `while` reads a pointer. Its new values are gone before the body, the pointer may be needed in the next round
            loop = coin(); short = coin(); c = make(o, I, ('int', 2 if loop else r.choice([0, 1])), True)
            if short: n = new(o); o.append(('push', ('v', n), (), make(o, I, ('int', 7)))); i = make(o, I, ('int', 0)); o.append(('put', L, ('v', xs), (), i, n))
            p = look(o, True) if r.random() < .7 else to(o, y, True); x = g.new_name()
            def go(b):
                q = out_of(b, make(b, RL, ('copy', ('v', p), ())) if r.random() < .7 else some(b)) if r.random() < .8 else p; n = ('len', ('d', q), ())
                b.append(('let', x, I, n if short else ('add', make(b, I, n), c)))
            def down(b): m = make(b, I, ('int', -1)); b.append(('assign', c, make(b, I, ('add', c, m))))
            def body(b): later(b, []); b.append(('if', c, block(down), [('break',)])) if short else down(b)
            if loop: g.loops += 1; o.append(('loop', x, block(go), block(body))); g.loops -= 1
            else: o.append(('test', x, block(go), block(lambda b: later(b, [(p, RL)])), block(lambda b: later(b, [(p, RL)]))))
            return o
        if k == 10 and g.help and coin():   # a call gets a pointer to a new value that has a pointer into `xs`, and the list changes before the call
            def go(b):
                q = make(b, ref(LR), ('borrow', 0, LR, ('v', hold(b, LR, some(b))), ())); q = call(b, 'same', q) if r.random() < .7 else q
                z = value(b, L, lambda b: (change(b, new(b)), fresh(b))); b.append(('call', None, g.help['show'], [q, z]))
            one(go); return o
        if k == 10:   # a pointer that is read out of a new value, and then the list changes, but something still uses the pointer
            p = g.fresh(('p', 'R'), False)
            def go(b):
                x = out_of(b, some(b))
                z = value(b, L, lambda b: (change(b, new(b)), fresh(b))); b.append(('let', p, ('p', 'R'), ('pair', x, z)))
            o.append(('in', p, ('p', 'R'), block(go))); g.scopes[-1].append((p, ('p', 'R'))); return o + g.look([(p, ('p', 'R'))]) * (r.random() < .8)
        if k == 1:   # a part that only runs sometimes gives `p` a new value
            p = look(o, True); at = lambda b: b.append(('assign', p, to(b, y))); x = g.new_name()
            if coin(): c = make(o, I, ('int', r.choice([0, 1]))); one(lambda b: b.append(('both', x, r.choice(['&&', '||']), c, block(lambda b: (at(b), make(b, I, ('int', 1))), x))))
            else:
                q = make(o, opt(L), ('some', new(o)) if coin() else ('none',)); one(lambda b: b.append(('or', x, L, q, block(lambda b: (at(b), fresh(b)), x))))
            one(lambda b: change(b, new(b))); return o + read([p] * (r.random() < .8))
        if k == 2:   # `p` gets a pointer into the list that changes
            p = to(o, y, True); at = lambda b: b.append(('assign', p, some(b)))
            if coin(): one(lambda b: b.append(('assign', xs, value(b, LL, lambda b: (at(b), make(b, LL, ('new', L)))))))
            else: one(lambda b: change(b, value(b, L, lambda b: (at(b), fresh(b)))))
            return o + read([p] * (r.random() < .8))
        if k == 3:   # `m` leads to another place when the value is ready
            p = to(o, y, True); q = to(o, y, True); m = make(o, mut(RL), ('borrow', 1, RL, ('v', p), ()), True)
            def go(b): z = make(b, mut(RL), ('borrow', 1, RL, ('v', q), ())); b.append(('assign', m, z)); look(b)
            one(lambda b: b.append(('store', ('d', m), (), value(b, RL, go)))); one(lambda b: change(b, new(b))); return o + read(r.sample([p, q], r.choice([1, 1, 2])))
        if k == 4:   # a value that closes at the end of the statement still reads the list
            t = r.choice(closers); fs = STRUCTS[t]; at = fs.index(RL)
            def go(b): x = [some(b) if j == at else None for j in (0, 1)]; x = [v or new(b) if u == L or v else b.extend(w := g.quick(u)) or w[0][-1][1] for v, u in zip(x, fs)]; c = make(b, ('p', t), ('pair', *x)); n = make(b, I, ('len', ('v', c), (at, '*'))); change(b, new(b), n)
            if fs[1 - at] in (L, RL, I): one(go)
            return o
        if k == 6:   # a loop or a new struct uses the list behind `m`. `m` leads to another list then, but maybe only in one branch
            zs = make(o, LL, ('new', L), True); m = make(o, mut(LL), ('borrow', 1, LL, ('v', xs), ()), True); c = make(o, I, ('int', r.choice([0, 1])), True)
            def turn(b): b.append(('assign', m, make(b, mut(LL), ('borrow', 1, LL, ('v', zs) if r.random() < .8 else ('d', m), ()))))
            def go(b):
                if r.random() < .75: x, y = block(turn), block(lambda b: turn(b) if r.random() < .2 else None); b.append(('if', c, *((x, y) if coin() else (y, x))))
                else: turn(b)
                if coin(): b.append(('push', ('d', m), (), new(b)))
                else: b.append(('store', ('d', m), (), make(b, LL, ('new', L))))
            if coin(): w = g.new_name(); g.loops += 1; b = g.look([(w, RL)]) * coin() + block(go) + g.look([(w, RL)]) * (r.random() < .7); g.loops -= 1; return o + [('for', 0, w, RL, ('d', m), (), b)]
            def go2(b): i = make(b, I, ('int', 0)); x = make(b, RL, ('item', 0, L, ('d', m), (), i)); z = value(b, L, lambda b: (go(b), fresh(b))); b.append(('let', p, ('p', 'R'), ('pair', x, z)))
            p = g.fresh(('p', 'R'), False); o.append(('in', p, ('p', 'R'), block(go2))); g.scopes[-1].append((p, ('p', 'R'))); return o + g.look([(p, ('p', 'R'))]) * (r.random() < .8)
        def go(b):   # a block ends in the middle of the statement, and then the list changes
            x = some(b); z = value(b, L, lambda b: (b.append(('block', block(lambda b: make(b, I, ('int', 0))))), change(b, new(b)), fresh(b))); b.append(('let', p, ('p', 'R'), ('pair', x, z)))
        p = g.fresh(('p', 'R'), False); o.append(('in', p, ('p', 'R'), block(go))); g.scopes[-1].append((p, ('p', 'R'))); return o + g.look([(p, ('p', 'R'))]) * (r.random() < .8)
    def stmt(g, d):
        r = g.r
        if BYTES and r.random() < .3: return g.texts()
        if d and g.nests and r.random() < .3: return g.ordered() if r.random() < .2 else g.nested(d)
        if g.close and r.random() < .1: return g.shut()
        if now.tasks and r.random() < .25: return g.tasks()
        if d and g.muts and r.random() < .04: return g.choice()
        if d and g.fns and r.random() < .1: return g.reuse(d)
        if d and g.rich and g.muts and r.random() < .06: return g.taken(d)
        if d and g.muts and r.random() < .06: return g.left(d)
        if d and g.rich and r.random() < .22: return g.open(d)
        if d and g.dics and r.random() < .22: return g.dic(d)
        if d and r.random() < .18: return g.lists(d)
        if d and r.random() < .25: return g.slices(d) if r.random() < .7 else g.loop_parts(d)
        if d and r.random() < .1: return g.apart(d)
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
            t = r.choice(g.plain + [ref(r.choice(g.plain)), ref(L), mut(r.choice(g.plain)), mut(r.choice([u for u in [L, LL, LR, P] if g.may(u)])), mut(r.choice(g.plain)), RL])
            if g.muts and r.random() < .5: t = r.choice(g.muts_ + [ref(r.choice(g.muts_)), mut(r.choice(g.muts_)), mut(r.choice(g.muts_)), mut(ML), ML])
            return g.val(t, 0, True)[0]
        if g.kit and d and r.random() < .03: return g.joins(g.kit)
        if k < .62: return g.use()
        q = g.fns
        if k < .74 and q:
            f = r.choice(q + [f for f in q if f.err and not flat(f.err)] * 2); s, n = g.call(f, True, new=r.random() < .5)
            return s + (g.clash([(n, f.ret)], None) if n and not flat(f.ret) and r.random() < (.8 if f.err else .5) else [])
        vs = g.vars()
        if k < .75:
            if not vs: return []
            x, t = r.choice(vs)
            if t == I or not g.may(t): return []
            s, y = g.val(t); return s + [('assign', x, y)]
        if k < .84:
            kinds = sorted(set(g.plain + (g.muts_ + [t for t in [ML, ML, mut(P), mut(M)] if g.may(t)] if g.muts else [])), key=repr)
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
            maps = keyed([dic(I, L), dic(I, RL), dic(STR, L), dic(STR, VIEW), dic(VIEW, L), dic(VIEW, VIEW)])
            ps += [VIEW, VIEW, VIEW, STR, mut(STR), mut(own(VIEW)), ref(J), mut(J), D, mut(D), *maps, *map(ref, maps), *map(mut, maps), *map(mut, maps)]
            rets += [VIEW, VIEW, VIEW, STR, opt(RL), opt(VIEW), D, *keyed([dic(I, RL), dic(VIEW, L)]), mut(dic(I, L))]
            if BYTES: ps += [TX, mut(TX), mut(TX), ref(TX), own(TX), mut(STR), mut(own(VIEW)), *[TM, mut(TM), mut(TM)] * muts]; rets += [VIEW, VIEW, TX, TX, own(VIEW), *[TM] * muts]
            if muts: ps += [dic(I, ML), mut(dic(I, ML)), mut(dic(STR, M)), ref(dic(I, ML)), G, mut(G)]; rets += [G, dic(I, ML)]   # not `[&str: &mut [int]]`, see the README
        ps += [span(I)] * 4 + [span(L)] * 4 + [span(P), span(RL), SV, SW, mut(SV), mut(own(span(I))), mut(own(span(L))), ref(SV)]; rets += [span(I)] * 3 + [span(L)] * 3 + [opt(span(I)), SV, SW, own(span(I)), span(P)]
        if muts: ps += [SM, SM, mut(SM), span(M)]; rets += [SM]
        if close: ps += [P, R, NP, OP, KR, mut(NP), mut(R), mut(OP), Q]; rets += [P, R, NP, OP, R]
        if now.tasks:
            ok = lambda l: [t for t in l if not shuts(t[1] if t[0] in 'rm' and sync(t[1]) else t)]
            ps += ok([chan(L), chan(L), recv(L), recv(L), ref(chan(L)), ref(chan(L)), ref(recv(L)), ref(recv(L)), mut(chan(L)), ends(L), ref(ends(L)), mut(ends(L)), chan(P), ref(chan(P)), ref(recv(P)), CR, ref(CR), CY, ref(CY), ref(mutex(L)), ref(mutex(L)), mutex(L), shared(P), ref(shared(P)), ref(shared(P)), CL, ref(CL), mut(CL), CS, ref(CS), CM, ref(CM)]) * 2 + ok(LEAKY) * now.leaky
            rets += ok([chan(L), recv(L), ends(L), CR, CY, opt(P), opt(chan(L)), shared(P), ref(P), ref(P), opt(L), opt(L), CL, CS])
        for t in [('p', n) for n in now.closers]:
            if muts or not has_mut(t): ps += [t, t, t, mut(t), mut(t), ref(t), opt(t), own(t)]; rets += [t, t, t, opt(t), own(t)]
        if close and muts: ps += [F, F, F, M, M, H, T, mut(F), mut(F), ref(F), mut(own(F)), OF, mut(OF)]; rets += [F, F, M, OF, H]
        f = Fn(f'f{k}', [(f'f{k}_p{i}', r.choice(ps)) for i in range(r.randint(1, 3))], r.choice(rets))
        full = FULL + FULL_RICH * rich + FULL_MUTS * muts + FULL_DICS * dics; takes = r.random() < .3; shifts = None
        if takes:   # it has a `&mut` to data that holds such values, and gives one, or stores one in another parameter
            t = r.choice(full); us = [u for u in {v: 0 for v in inline(t) if v[0] in 'pe'} if u != t]; f.params[0] = (f.params[0][0], mut(t))
            q = [u for u in us if moves_out(Fn('', [('a', mut(own(u))), ('b', mut(t))], None), 'a', own(u))]
            if q and r.random() < .5: shifts = r.choice(q); f.params = [(f'f{k}_p0', mut(own(shifts))), (f'f{k}_p1', mut(t))]
            else: f.ret = r.choice([w for u in us for w in (u, u, opt(u), own(u)) if moves_out(f, 'return', w)] or [f.ret])
        mixes = not takes and r.random() < (.15 if muts else .3)
        if mixes:
            c = r.choice([LL, LL, LP, LR, LRR, LRR] + [own(X)] * rich + [own(MO)] * 2 * muts); e = c[1]
            f.params = [(f'f{k}_p0', r.choice([c, c, ref(c), mut(c)])), (f'f{k}_p1', r.choice([e, e, e, mut(c)]))]; f.ret = r.choice([None, None, None, L])
        if FAILS and not mixes and r.random() < .5: f.err = r.choice([h.err for h in fns if h.err] * 3 + [L, E if rich else P, RL, RL, OL if rich else I] + [ML, ML] * muts + [STR, VIEW, VIEW] * dics + [f.ret] * 6 * bool(f.ret and not flat(f.ret)))
        q = [h for h in fns if h.err]; h = q and not mixes and not shifts and r.random() < .4 and r.choice(q)
        if h: f.err = h.err; f.params = [(f'f{k}_p{i}', t) for i, (_, t) in enumerate(h.params)]
        g = Gen(rnd, fns, f'f{k}_v', f, muts, rich, dics, close); g.scopes[0] += f.params
        if h: f.body += g.call(h, True, how='try')[0]   # pass the parameters on
        if mixes: f.body += g.store_param(*[p for p, _ in f.params]); g.scopes[0].clear(); f.tries = 9   # its parameters are used up
        for p, t in f.params if not mixes else []:   # a parameter can't be changed itself, so often move it to a variable
            if t[0] in 'opeqks' and r.random() < .6: f.body += g.let(t, ('move', p), True)[0]; g.scopes[0].remove((p, t))
        for i in range(r.randint(1, 4)):
            if shifts and r.random() < .6: b, x = g.val(shifts); f.body += b + [('push', ('d', f'f{k}_p0'), (), x)]
            f.body += g.stmt(1)
        own_data = [(p, t[1]) for p, t in f.params if t in (mut(R), mut(own(R)))]
        if own_data and not mixes and r.random() < .15:   # store a pointer to a parameter's own data in that parameter
            p, t = r.choice(own_data)
            if t == R:
                b, x = g.let(RL, ('borrow', 0, L, ('d', p), (1,))); f.body += b + [('store', ('d', p), (0,), x)]
        if f.ret: b, f.out = g.result(f.ret, g.val); f.body += b
        return f
    @staticmethod
    def task(rnd, k, fns, muts, rich, dics):
        """A function for `spawn`, or for the value in a mutex. Its parameters have no pointers, or it gets a `&mut` to one value."""
        f = Fn(f'f{k}', [], None); ps = [chan(L), chan(L), recv(L), recv(L), chan(P), recv(P), CR, chan(CY), recv(CY), ends(L), mutex(L), mutex(L), shared(P), shared(P), CL, CM, L, L, P, I, I, recv(I), LL, E, K, chan(chan(L)), recv(chan(L)), shared(mutex(L))]
        if rnd.random() < .35: ts = [mut(rnd.choice([L, L, L, P, LL]))]; f.ret = rnd.choice([None, None, L, I, RL, ref(ts[0][1])])
        else: ts = rnd.choices([t for t in ps + [RL, R, M] * now.leaky if not shuts(t)], k=rnd.choice([1, 2, 2, 3]))
        f.params = [(f'f{k}_p{i}', t) for i, t in enumerate(ts)]; g = Gen(rnd, fns, f'f{k}_v', f, muts, rich, dics); g.scopes[0] += f.params
        for _ in range(rnd.randint(1, 3)): f.body += g.tasks() if rnd.random() < .6 else g.stmt(1)
        if f.ret: b, f.out = g.result(f.ret, g.val); f.body += b
        return f
    @staticmethod
    def helpers(n):
        """Functions that put a pointer into a new value, or read one out of it."""
        def one(k, t, ret, *body): f = Fn(f'f{n + k}', [(f'f{n + k}_p0', t)], ret); f.body = [*body]; f.out = ret and f'f{n + k}_v1'; return f
        a, b, c, d, e = (f'f{n + k}_p0' for k in range(5)); v, w, x, y, z = (f'f{n + k}_v1' for k in range(5))
        show = one(4, ref(LR), None, ('let', z + 'i', I, ('int', 0)), ('let', z, ref(RL), ('item', 0, RL, ('d', e), (), z + 'i')), ('let', z + 'n', I, ('len', ('d', z), ('*',)))); show.params.append((e + 'b', L))
        return {'hold': one(0, RL, LR, ('let', v, LR, ('new', RL)), ('push', ('v', v), (), a)), 'out': one(1, ref(R), RL, ('let', w, RL, ('copy', ('d', b), (0,)))),
                'first': one(2, ref(LR), ref(RL), ('let', x + 'i', I, ('int', 0)), ('let', x, ref(RL), ('item', 0, RL, ('d', c), (), x + 'i'))),
                'same': one(3, ref(LR), ref(LR), ('let', y, ref(LR), ('copy', ('v', d), ()))), 'show': show}
    @staticmethod
    def new_kit(rnd, fns, muts, rich, dics, close):
        """Functions for a struct with two pointers into one value."""
        t, two = rnd.choice(JOINS); it = Kit(t, two, rnd.choice(HOMES[two])); n = len(fns)
        def start(ps, ret): f = Fn(f'f{n + len(new)}', [], ret); f.params = [(f'{f.name}_p{i}', u) for i, u in enumerate(ps)]; g = Gen(rnd, fns, f'{f.name}_v', f, muts, rich, dics, close); g.scopes[0] += f.params; new.append(f); return f, g
        new = []; f, g = start([rnd.choice([t, t, mut(t), mut(t), opt(t), own(t), mut(own(t)), mut(dic(I, t))])], None); it.mix = f; f.body = g.mixing(it, *f.params[0])
        if rnd.random() < .8:
            f, g = start([mut(it.home)], two); it.make = f; p = f.params[0][0]; f.body, f.out = g.aim(two, it.home, ('d', p), (), *g.ends(it.home, two))
        if rnd.random() < .3: f, g = start([mut(it.home)], None); it.go = f; f.body = g.joins(it, f.params[0][0])
        return it, new
    @staticmethod
    def whole(seed, close=False, short=False):
        """With `close`, some of the structs close themselves. With `short`, the program mostly moves fields out of structs."""
        rnd = random.Random(seed); fns = []; muts = seed % 4 != 0; rich = seed % 3 != 0; dics = BYTES or seed % 5 in (1, 2); shut = {}; now.closers = now.generic = (); few = random.Random(seed + .75); now.tasks = TASKS and not short and few.random() < .35; now.leaky = now.tasks and few.random() < .2
        if close:
            muts = seed // 7 % 4 != 0; some = rnd.sample(CAN, rnd.randint(2, 7)) + rnd.choice([[], [], ['P', 'R'], ['F', 'Q']]) + ['R'] * (random.Random(seed + .25).random() < .3)   # both fields of a `PR` or an `FQ`
            now.closers = tuple(sorted(sorted(set(some)), key=lambda _: rnd.random()))
            now.generic = tuple(n for n in now.closers if rnd.random() < .2); now.half = rnd.random() < .05
            for n in now.closers:
                f = shut[n] = Fn('close_' + n, [(f'c{n}_self', ('p', n + '_'))], None, None if n in now.generic else rnd.choice([None] * 5 + [STR, E, L]))
                f.method = f.closes = True; f.lists = {f'c{n}_self': [], 'return': None, 'fail': None}
        for k in range(rnd.randint(0, 5)): fns.append(Gen.function(rnd, k, fns, muts, rich, dics, shut))
        for _ in range(few.randint(1, 3) if now.tasks else 0): fns.append(Gen.task(few, len(fns), fns, muts, rich, dics))
        g = Gen(rnd, fns, muts=muts, rich=rich, dics=dics, close=shut); pick = random.Random(seed + .5)
        if muts and pick.random() < .5: g.kit, new = Gen.new_kit(pick, fns, muts, rich, dics, shut); fns += new; g.fns += new
        g.nests = pick.random() < .6
        if g.nests and pick.random() < .7: g.help = Gen.helpers(len(fns)); fns += g.help.values(); g.fns += g.help.values()
        main = g.moving() if short else g.program(); before = {}
        for n, f in shut.items():
            if n not in now.generic:
                g = Gen(rnd, (), f'c{n}_v', f, muts, rich, dics, before); g.plain = [t for t in g.plain if g.may(t)]; g.muts_ = [t for t in g.muts_ if g.may(t)]
                f.body = g.closing_body(f)
                for x in nodes(f.body):   # otherwise closing could go on forever
                    assert x[0] != 'let' or x[3][0] != 'pair' or x[2][1] not in now.closers or x[2][1] in before, f'seed {seed}: closing {n} makes {x[2]}'
            f.body = [('say', f'closes {n}')] + f.body; before = {**before, n: f}
        return Prog(fns, main, shut, now.generic)
    def moving(g):
        b = [x for _ in range(2) for x in g.val(g.r.choice(g.plain), 0, True)[0]]
        for _ in range(g.r.randint(1, 3)): b += g.apart(1)
        return b + g.use() + g.use()
    def program(g):
        b = [x for _ in range(3) for x in g.val(g.r.choice(g.plain), 0, True)[0]]
        if g.muts: b += [x for _ in range(2) for x in g.val(g.r.choice(g.muts_), 0, True)[0]]
        first = g.r.random() < .6   # before anything else, because many programs stop early
        if g.kit and first: b += g.joins(g.kit)
        if g.nests and first: b += [x for _ in range(g.r.choice([1, 2, 3])) for x in g.ordered()]
        b += [x for _ in range(g.r.randint(5, 11)) for x in g.stmt(3)]
        if g.kit and not first: b += g.joins(g.kit)
        for _ in range(4): b += g.use()
        return b

class Prog:
    """`close` has the function `close` of each struct that closes itself. Those in `generic` are written as generic structs."""
    def __init__(p, fns, main, close=None, generic=(), types=()): p.fns, p.main, p.close, p.generic, p.types = fns, main, close or {}, generic, types; p.use()
    def use(p): now.closers = tuple(p.close); now.generic = p.generic; now.sigs = {f.name: f for f in [*p.close.values(), *p.fns, *p.types]}
    def bodies(p): return [f.body for f in [*p.close.values(), *p.fns]] + [p.main]
    def map(p, go, gone=()):
        """Change every body, and leave out the functions in `gone` with their calls."""
        new = {}
        def calls(b):
            o = []
            for n in b:
                if n[0] in ('call', 'fcall', 'spawn', 'locked') and not isinstance(n[2], FnType) and not n[2].lib:
                    if n[2].name not in new: continue
                    n = (*n[:2], new[n[2].name], *n[3:])
                if any(r[0] == 'fn' and r[1] not in new for r in values(n)): continue
                o.append(tuple(calls(x) if isinstance(x, list) and n[0] != 'call' else x for x in n))
            return o
        fs = []; close = {}
        for f in [*p.close.values(), *p.fns]:
            if f in gone: continue
            h = Fn(f.name, f.params, f.ret, f.err); h.body = calls(go(f.body)); h.out = f.out; h.lists = f.lists; h.tries = f.tries; h.method = f.method; h.closes = f.closes; new[f.name] = h
            if f.closes: close[f.name[6:]] = h
            else: fs.append(h)
        return Prog(fs, calls(go(p.main)), close, tuple(n for n in p.generic if n in close), p.types)

# ---- Kraken source ----
def kr_place(pl, f, method=False):
    f = (('*',) if pl[0] == 'd' else ()) + tuple(f); stars = 0
    while f and f[-1] == '*': f = f[:-1]; stars += 1
    text = pl[1]; t = now.kinds.get(pl[1], I)
    for k in f:
        if k != '*': text += '.' + (('sender', 'receiver') if two_ends(t) else 'ab')[k]
        t = I if t == I else t[1] if k == '*' else STRUCTS[t[1]][k]
    return '*' * (0 if method else stars) + text
def type_at(p, f):
    """The type of what is at a place."""
    t = now.types[p[1]]
    for x in (('*',) if p[0] == 'd' else ()) + tuple(f): t = t[1] if x == '*' else STRUCTS[t[1]][x]
    return t
def types_in(prog):
    """The types of all variables."""
    o = {n: t for f in [*prog.close.values(), *prog.fns] for n, t in f.params}
    for n in (n for b in prog.bodies() for n in nodes(b)):
        k = n[0]
        if k in ('let', 'pop', *INSIDE): o[n[1]] = I if k == 'both' else n[2]
        elif k in ('call', 'fcall', 'locked') and n[1]: o[n[1]] = n[2].ret
        elif k == 'for': o[n[2]] = n[3]
        elif k == 'unwrap': o[n[4]] = n[5]
        if k in ('when', 'match'):
            (m, _), _, u_, names = n[1:5] if k == 'when' else n[3:7]
            for ys, (_, fs) in zip(names, ENUMS[u_[1]]): o.update((y, u if m == 'own' or copies(u) else mut(u) if m else ref(u)) for y, u in zip(ys, fs))
        if k == 'fcall' and n[4] != 'try': o[n[5]] = n[2].err
    return o
def inline(t, seen=None):
    """Every type that is inside `t` without following a pointer."""
    seen = set() if seen is None else seen
    if t in seen: return
    seen.add(t); yield t
    for u in [t[1]] if t[0] == 'o' else fields(t): yield from inline(u, seen)
def behind(t, m=0):
    """The same, and what is in a `Shared` too, for a `&`. Nothing can have a `&mut` to that."""
    for u in inline(t):
        yield u
        if u[0] == 'h' and not m: yield from behind(u[1])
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
    if t[0] == 'z': yield src if leaf else src + ('i', 'h'), 0, data(t)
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
    pointers that it is reached through. `first`: the first pointer on the way that is in the parameter's data, as a path.
    It is None for that data itself, which is what a parameter that is a pointer points at."""
    def __init__(g, t, param, kept, thru, l, first=None, up=()):
        g.t, g.param, g.kept, g.thru, g.ix = t, param, kept, thru, len(l); l.append(g); g.first = first; up += (g,); g.next = []
        for src, m, u in dict.fromkeys(pointers(t)):
            # In `struct C { b: &mut C? }`, one ghost stands for every `C` on the way.
            h = next((h for h in up if h.t == u and h.kept == (kept and m)), None)
            if h and m: h.thru.append((g.ix, src))
            g.next.append((src, m, h or Ghost(u, param, kept and m, thru + [(g.ix, src)] if m else [], l, src if first is None else first, up)))
def ghosts(f):
    l = []; ps = [[(src, m, Ghost(u, n, m, [], l, None if t[0] in 'rmz' else src)) for src, m, u in pointers(t)] for n, t in f.params]
    return l, ps
def fitting(f, n, t):
    """The parameters that `n` can store a borrow from."""
    l, _ = ghosts(f)
    want = {(k, w) for g in l if g.param == n and g.kept for _, k, w in pointers(g.t)}
    return [m for m, _ in f.params if m != n and any(h.param == m and w in behind(h.t, k) for h in l for k, w in want)]
def sources(f, n, t):
    """` from a, b`: everything that fits, or the shorter list this function was given."""
    return said([x for m in fitting(f, n, t) for x in (f.lists[n] if f.lists else [m]) if whole(x)[0] == m])
def whole(x):
    """What an entry of a `from` list stands for: a parameter, and the path to a field of it. A name alone is all of it."""
    return x if isinstance(x, tuple) else (x, ())
def said(l):
    """` from a, b.a`"""
    return ' from ' + ', '.join(n + ''.join('.' + 'ab'[k] for k in p) for n, p in map(whole, l)) if l else ''
def data_of(f, x):
    """The type of the data that an entry of a `from` list stands for."""
    n, p = whole(x); t = data(dict(f.params)[n])
    for k in p: t = STRUCTS[t[1]][k]
    return t
def lends(t, want, seen=()):
    """A pointer to one of the types in `want` can lead to something in a `t`, or behind a pointer in it."""
    return t not in seen and (t in want or any(lends(u, want, seen + (t,)) for u in ([data(t)] if t[0] in 'rmz' else [t[1]] if t[0] == 'h' else parts(t))))
def wants(k, t):
    """What the pointers in a result, an error or a parameter point at. `k` is 'return', 'fail' or the parameter."""
    return {w for _, _, w in pointers(data(t) if k not in ('return', 'fail') else t)} if t else ()
def a_field(f, n, want):
    """The fields of a parameter that such a pointer can lead to."""
    return [(n, (i,)) for i in (0, 1) if data_of(f, n)[0] == 'p' and lends(STRUCTS[data_of(f, n)[1]][i], want)]
def narrow(prog, rnd, often=.4):
    """Write only a field of a parameter in some of the `from` lists: `-> &[int] from p.a`."""
    for f in prog.fns:
        for k, t in [('return', f.ret), ('fail', f.err), *f.params]:
            want = wants(k, t)
            if not want or not f.lists or rnd.random() > often: continue
            def part(n): q = a_field(f, n, want); return rnd.choice(q) if q and rnd.random() < .5 else n
            f.lists[k] = [part(x) for x in (f.lists[k] or [x for x in given(f, k) or () if x in returns(f, t)] if k in ('return', 'fail') else f.lists[k])] or f.lists[k]
def returns(f, t):
    """Where a result of type `t` can come from: the parameters whose places it can point at."""
    l, _ = ghosts(f)
    return [n for n, _ in f.params if any(h.param == n and w in behind(h.t, m) and (h.kept or not m) for h in l for _, m, w in pointers(t))]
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
    return t if t[0] in 'pe' and not two_ends(t) else None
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
    def go(b, last=False):
        lets = {n[1]: n for n in b if n[0] == 'let' and n[3][0] in ('borrow', 'item', 'at', 'move', 'copy', 'range') + new * bool(prog.close) and count[n[1]] == 2}; o = []; gone = []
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
            end = last and n is b[-1]; n = tuple(go(x, n[0] in INSIDE) if isinstance(x, list) and n[0] != 'call' else x for x in n); more = []
            if n[0] == 'spawn' and n[2].method: xs = list(n[3]); n = (*n[:3], (xs.pop(first[n[2]]), *xs))   # `self` comes first
            if n[0] in ('call', 'fcall'):
                f = n[2]; xs = list(n[3]); me = [inside(xs.pop(first.get(f, 0)), .7, True)] if f.method else []
                n = (*n[:3], type(n[3])(me + [own(me and me[0], inside(x, .4), t) for x, (_, t) in zip(xs, f.params[len(me):])]), *n[4:])
                x, t = me[0] if me else None, f.params[0][1] if me else None
                if isinstance(x, str) and t[0] == 'm' and rnd.random() < .4: more = [('let', x + 'again', ref(t[1]), ('borrow', 0, t[1], ('d', x), ()))]
                if isinstance(x, str) and t[0] == 'r' and rnd.random() < .5:   # a pointer to `x`, which is used again after the call
                    m = rnd.randint(0, 1); o.append(('let', x + 'at', ('rm'[m], t), ('borrow', m, t, ('v', x), ()))); more = [('let', x + 'again', t, ('copy', ('d', x + 'at'), ()))]
            o += [n] + more * (not end)
        return [n for n in o if not (n[0] in ('let', 'fcall') and n[1] in gone)]
    for f in prog.fns: f.body = go(f.body)
    prog.main = go(prog.main)
def unkept(prog, rnd):
    """Write some of the new values that nothing uses without a variable, so that they close at once."""
    count = Counter(re.findall(r'\w+', Kr(prog).text()[0]))
    def go(b, last=False):
        o = []; l = [tuple(go(x, n[0] in INSIDE) if isinstance(x, list) and n[0] != 'call' else x for x in n) for n in b]
        for n in l:
            t = n[2] if n[0] == 'let' and n[3][0] in ('pair', 'swap', 'cut') else n[2].ret if n[0] in ('call', 'fcall') and n[1] else None
            o.append(('bare', [n]) if t and closing(t) and count[n[1]] == 1 and not (last and n is l[-1]) and rnd.random() < .5 else n)
        return o
    for f in prog.fns: f.body = go(f.body)
    prog.main = go(prog.main)
def messages(text):
    """The errors that the compiler wrote, each with the line it is about. What it says to do comes after the message, in brackets."""
    for one in re.split(r'(?m)^error: ', text)[1:]:
        at = re.match(r'(.*)\n *--> [^\n]*?:(\d+):\d+', one); help = re.search(r'(?m)^ *= help: (.*)', one)
        if at: yield at[1] + (f' ({help[1]})' if help else ''), at[2]
def listed(prog, error, k):
    """Change a `from` list, if the compiler says what has to be in it. `k` is how many times the program was repaired already."""
    m = re.match(r'`(?:\w+\.)?(\w+)` can (return|fail) .*?a? ?borrow from `(\w+)((?:\.[ab])*)`', error)
    w = not m and random.Random(f'{error} {k}').random() < .7 - k / 20 and re.match(r'`(?:\w+\.)?(\w+)` (returns|fails|stores) .* instead of moving out of `(\w+)` \(update the \w+ to `(.*)`\)$', error)
    f = (m or w) and next((f for f in prog.fns if f.name == (m or w)[1]), None)
    if not f: return False
    me = lambda n: f.params[0][0] if n == 'self' else n
    if w:   # a value has a new pointer into the data that such values are moved out of, and here is the field that it points at
        k = {'returns': 'return', 'fails': 'fail'}.get(w[2]) or me(re.search(r'(\w+)(?::|$)', w[4].rsplit(' from ', 1)[0])[1])
        new = [(me(x), tuple('ab'.index(c) for c in p)) for x, *p in (y.split('.') for y in w[4].rsplit(' from ', 1)[1].split(', '))]; new = [n if p else n[0] for n in new for p in [n[1]]]
        f.lists = f.lists or {n: fitting(f, n, t) for n, t in f.params} | {'return': None, 'fail': None}
        if new == f.lists[k]: return False
        f.lists[k] = new; return True
    if not f.lists: return False
    k = m[2]; n = me(m[3]); old = given(f, k); x = (n, tuple('ab'.index(c) for c in m[4].split('.')[1:])) if m[4] else n
    if not old or x in old: return False
    f.lists[k] = [y for y in f.lists[k] or [y for y in old if whole(y)[0] in returns(f, f.ret if k == 'return' else f.err)] if m[4] or whole(y)[0] != n] + [x]; return True
def reach(f, n):
    """Everything that can end up in `n`: what is listed, and what is stored in that during the call. Without a list, a result
    can come from every parameter."""
    if not f.lists: return {m for m, _ in f.params}
    seen = set(given(f, n) or [m for m, _ in f.params if n in ('return', 'fail')]); todo = list(seen)
    while todo:
        for m in f.lists[whole(todo.pop())[0]]:
            if m not in seen: seen.add(m); todo.append(m)
    return seen
# ---- Function values ----
def values(n):
    """The values that this statement makes, also as arguments of a call."""
    return [n[3]] if n[0] == 'let' else [x[1] for x in n[3] if isinstance(x, tuple)] if n[0] in ('call', 'fcall') else []
def says(f):
    """Everything that a function type has to say about `f`, with a list for each parameter. A type without a list for the
    result says that it can borrow from every parameter."""
    return {n: [x for m in fitting(f, n, t) for x in (f.lists[n] if f.lists else [m]) if whole(x)[0] == m] for n, t in f.params} | {k: [x for x in given(f, k) or () if whole(x)[0] in returns(f, t)] or None if f.lists and t else None for k, t in [('return', f.ret), ('fail', f.err)]}
def fn_type(f):
    """The type of a function, with the same `from` lists as its signature."""
    l = says(f); ps = ', '.join(f'{n}: {kr(t)}{said(l[n])}' for n, t in f.params)
    return f"fn({ps}){' -> ' + kr(f.ret) + said(l['return']) if f.ret else ''}{' fails ' + kr(f.err) + said(l['fail']) if f.err else ''}"
def other_lists(f, rnd, less=2, keep=.3):
    """Lists for a type that may say more than `f`, or less. Two parameters rarely store from each other: the proven checker is
    stricter about that. `less`: how often a list is a random one, which often leaves something out."""
    old = says(f); h = FnType('', f, None); h.lists = l = dict(old); loops = rnd.random() < .1
    for k, t in [*f.params, ('return', f.ret), ('fail', f.err)]:
        last = k in ('return', 'fail'); most = (returns(f, t) if t else []) if last else fitting(f, k, t); how = rnd.choice(['all'] + ['more'] * 4 + ['some'] * less)
        if not last and not loops: most = [m for m in most if m in {whole(x)[0] for x in old[k]} or k not in reach(h, m)]
        if not most or rnd.random() < keep: continue
        if how == 'all': l[k] = None if last else most
        elif how == 'more': l[k] = [x if rnd.random() < .5 else whole(x)[0] for x in l[k] or most]; l[k] += [m for m in most if m not in {whole(x)[0] for x in l[k]} and rnd.random() < .4]
        else: l[k] = [m for m in most if rnd.random() < .6] or (l[k] if last else [])
        if l[k] and less > 2: l[k] = [y for x in l[k] for q in [a_field(f, whole(x)[0], wants(k, t))] for y in [rnd.choice(q) if q and rnd.random() < .3 else x]]
        if l[k]: l[k] = list(dict.fromkeys(l[k]))
    return l
def by_value(prog, rnd):
    """Make some calls through a function value: a variable, an item, a field, a parameter, or the result of a function.
    Its type may say something else than the function. If the compiler refuses that, `repair` makes the type right."""
    more = []; types = []
    def typed(f, at, exact=.3):
        h = FnType(f'T{len(types)}', f, at); types.append(h)
        if rnd.random() > exact: h.lists = other_lists(f, rnd)
        return h
    def passes_on(name, f, sig, first=()):
        """A function that calls `f` with its own parameters. It has the same lists as `sig`."""
        to = {n: f'{name}_{n}' for n, _ in f.params}; new = lambda l: l and [(to[whole(x)[0]], whole(x)[1]) if whole(x)[1] else to[x] for x in l]
        w = Fn(name, [*first, *((to[n], t) for n, t in f.params)], f.ret, f.err); l = says(sig); w.lists = {n: [] for n, _ in first} | {to.get(k, k): new(v) for k, v in l.items()}
        r = name + '_r' if f.ret else None; args = [(t, ('lend', to[n])) if t[0] == 'm' else (t, ('copy', ('v', to[n]), ())) if t[0] == 'r' else to[n] for n, t in f.params]
        w.body = [('fcall', r, f, tuple(args), 'try', name + '_e', []) if f.err else ('call', r, f, args)]; w.out = r; more.append(w); return w
    def go(b):
        o = []; ready = {}
        for n in b:
            n = tuple(go(x) if isinstance(x, list) and n[0] != 'call' else x for x in n)
            if n[0] not in ('call', 'fcall') or n[2].closes or n[2].lib or rnd.random() > .5 or any(t in LEAKY for _, t in n[2].params): o.append(n); continue
            f = n[2]; me = n[3][0] if f.method else None; t = f.params[0][1] if me else I
            if isinstance(me, str) and t[0] in 'rm': n = (*n[:3], type(n[3])([(t, ('lend', me) if t[0] == 'm' else ('copy', ('v', me), ())), *n[3][1:]]), *n[4:])   # a method call only lends it
            g = f'g{len(types)}'; way = rnd.choice(['plain', 'typed', 'typed', 'twice', 'item', 'field', 'field', 'param', 'param', 'result'])
            fn = lambda x, h: ('let', x, ('f', h.name), ('fn', f.name))
            if f.name in ready and rnd.random() < .5: o.append((*n[:2], ready[f.name], *n[3:])); continue   # the same value again
            if way == 'plain': h = FnType(g + 'T', f, (('v', g), ())); h.same = f.name; types.append(h); o.append(fn(g, h))
            if way == 'typed': h = typed(f, (('v', g), ())); o.append(fn(g, h))
            if way == 'twice':
                k = typed(f, None); h = typed(k, (('v', g), ())); o += [fn(g + 'a', k), ('let', g, ('f', h.name), ('copy', ('v', g + 'a'), ()))]
            if way == 'item':
                h = typed(f, ('item', g, g + 'i')); t = ('f', h.name); o.append(('let', g, own(t), ('new', t)))
                for c, u in zip('ab', (f, passes_on(g + 'twin', f, f))): o += [('let', g + c, t, ('fn', u.name)), ('push', ('v', g), (), g + c)]
                o.append(('let', g + 'i', I, ('int', rnd.randint(0, 1))))
            if way == 'field':
                r = rnd.random() < .5; h = typed(f, (('d', g + 'r') if r else ('v', g), (0,))); u = ('p', 'Has_' + h.name)
                o += [fn(g + 'a', h), ('let', g + 'b', I, ('int', 0)), ('let', g, u, ('pair', g + 'a', g + 'b'))]
                if r: o.append(('let', g + 'r', ref(u), ('borrow', 0, u, ('v', g), ())))
            if way == 'param':
                h = typed(f, (('v', g + 'p'), ())); w = passes_on(g + 'via', f, h, [(g + 'p', ('f', h.name))]); w.body = [(*x[:2], h, *x[3:]) for x in w.body]
                x = (('f', h.name), ('fn', f.name))
                if rnd.random() < .4: o.append(fn(g, h)); x = g
                o.append((*n[:2], w, type(n[3])([x, *n[3]]), *n[4:])); continue
            if way == 'result':
                h = typed(f, (('v', g), ())); w = Fn(g + 'get', [], ('f', h.name)); w.lists = {'return': None, 'fail': None}; w.body = [fn(g + 'x', h)]; w.out = g + 'x'; more.append(w)
                o.append(('call', g, w, []))
            ready[f.name] = h; o.append((*n[:2], h, *n[3:]))
        return o
    for f in prog.fns: f.body = go(f.body)
    prog.main = go(prog.main); prog.fns += more; prog.types = tuple(types); prog.use()
def right_type(prog, e, n):
    """A function doesn't fit in the type that it gets here. Make the type say what the function does."""
    if not re.match(r'type mismatch: expected `\(?fn\(', e): return False
    for t, r in [n[2:]] if n[0] == 'let' else [x for x in n[3] if isinstance(x, tuple)] if n[0] in ('call', 'fcall') else []:
        if t[0] != 'f' or r[0] not in ('fn', 'copy'): continue
        h = now.sigs[t[1]]; f = now.sigs[r[1] if r[0] == 'fn' else f'T{int(t[1][1:]) - 1}']; to = {a: b for (a, _), (b, _) in zip(f.params, h.params)}
        h.tries += 1
        if h.tries > 4 or hasattr(h, 'same'): return False
        h.lists = {to.get(k, k): l and [(to[x[0]], x[1]) if isinstance(x, tuple) else to[x] for x in l] for k, l in says(f).items()}; return True
    return False
def enums():
    return [f"enum {n} {{ {', '.join(v + (f'({chr(44).join(map(kr, fs))})' if fs else '') for v, fs in vs)} }}" for n, vs in ENUMS.items()]
class Kr:
    """With `makes`, the program also prints `makes P` just before it makes a `P` that closes itself. `sure` is false if an
    argument that can fail may leave the function first."""
    makes, sure = False, True
    def __init__(s, prog, makes=False):
        prog.use(); now.kinds = types_in(prog); now.types = dict(now.kinds) if BYTES else {}; s.makes = makes; s.lines = []; s.at = {}; s.fn = None; s.types = []
        for h in prog.types: s.types.append(f'struct Has_{h.name} {{\n    a: {fn_type(h)}\n    b: int\n}}')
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
        text = '\n'.join(s.lines + [t for t in s.types if t.startswith('struct Has_')]); s.types = [t for t in s.types if t[:9] not in ('struct CL', 'struct CS', 'struct CM', 'struct CR', 'struct CY') or re.search(rf'\b{t[7:9]}\b', text)]
        if re.search(r'\bC[LSMRY]\b|(Channel|Sender|Receiver|Shared|Mutex)\[|sync\.', text): s.types[:0] = IMPORTS
    def func(s, f, d):
        s.fn = f; start = len(s.lines); q = lambda k: said(f.lists and f.lists[k])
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
        if BYTES and k in ('clone', 'len', 'borrow', 'item', 'at'):   # does it look into a text, or is it a `&[u8]` already?
            place = r[1:3] if k in ('clone', 'len') else r[3:5]; f = (('*',) if place[0][0] == 'd' else ()) + tuple(place[1])
            held = f[-1:] == ('*',) and place[0][1] in now.types and type_at(('v', place[0][1]), f[:-1]) == VIEW; one = now.bytes == 'one'; x = held and kr_place(('v', place[0][1]), f[:-1])
            if k == 'borrow' and t == VIEW and held: return x   # `&*d.b` locks `d.b` as well if it isn't a `&str`
            if k == 'clone' and t == STR and held and now.bytes: return f'(str.from_utf8({f"&[*{x}]" if one else x}) else str(""))'
            if k == 'len' and held and one: return f'*{x} as int'
            if k not in ('clone', 'len') and t == VIEW and not held and now.bytes: return '&' * one + kr_place(*place, True) + (f'[{r[5]}]' if k != 'borrow' else '') + '.bytes()' + '[0]' * one
        if k == 'int': return str(r[1])
        if k == 'fn': return s.name(now.sigs[r[1]])
        if k == 'chan': return f'sync.channel[{kr(STRUCTS[t[1]][0][1])}]({r[1]})'
        if k == 'sync': return f"sync.{'shared' if t[0] == 'h' else 'mutex'}({r[1]})"
        if k == 'share': return kr_place(r[1], r[2], True) + '.clone_handle()'
        if k == 'inside': return kr_place(r[1], r[2], True) + '.get()'
        if k == 'send': return f'{kr_place(r[1], r[2], True)}.send({r[3]}) as int'
        if k == 'ended': return f'{kr_place(r[1], r[2], True)}.has_ended() as int'
        if k == 'recv': return kr_place(r[2], r[3], True) + '.recv()' if r[1] == 'long' else f"taken_{'now' if r[1] == 'no' else 'soon'}(&{kr_place(r[2], r[3])})"
        if k == 'mswap': return f'{kr_place(r[1], r[2], True)}.swap({r[3]})'
        if k == 'waitall': return 'sync.wait_all(1) as int'
        if k == 'add': return f'{r[1]} + {r[2]}'
        if k == 'list': return f"[{', '.join(r[1])}]"
        if k == 'new': return '[:]' if t[0] == 'k' else '[]'
        if k == 'text': return f'str("{r[1]}")'
        if k == 'at': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4], True) + f'[{r[5]}]'
        if k in ('get', 'remove'): return f'{kr_place(r[2], r[3], True)}.{k}({r[4]})'
        if k == 'has': return f'{kr_place(r[2], r[3], True)}.contains({r[4]}) as int'
        if k in ('move', 'lend', 'shared'): return r[1]
        if k == 'copy': return kr_place(r[1], r[2])
        if k == 'clone': x = kr_place(r[1], r[2]); return (f'({x})' if x[0] == '*' else x) + '.copy()'
        if k == 'borrow': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4])
        if k == 'item': return ('&mut ' if r[1] else '&') + kr_place(r[3], r[4], True) + f'[{r[5]}]'
        if k == 'len': return f'{kr_place(r[1], r[2], True)}.len() as int'
        if k == 'range': return '&' + kr_place(r[1], r[2]) if r[3] == '&' else f"{kr_place(r[1], r[2], True)}[{'' if r[3] is None else r[3]}..{'' if r[4] is None else r[4]}]"
        if k == 'slice': return f'{kr_place(r[1], r[2], True)}.slice({r[3]}, {r[4]})'
        if k == 'copied': return f'{kr_place(r[1], r[2], True)}.copy()'
        if k == 'none': return 'none'
        if k == 'some': return r[1]
        if k == 'make': v = ENUMS[t[1]][r[1]][0]; return f'{t[1]}.{v}' + (f"({', '.join(r[2])})" if r[2] else '')
        if k == 'take': return kr_place(r[1], r[2]) + '.take()'
        if k == 'part': return kr_place(('v', r[1]), r[2])
        if k == 'swap': return f'replace(&mut {kr_place(r[1], r[2])}, {r[3]})'
        if k == 'cut': return f'{kr_place(r[1], r[2], True)}.remove({r[3]})'
        if k == 'pair': return f'{t[1]}(a: {r[1]}, b: {r[2]})'
        if k == 'try': return 'try ' + s.called((0, 0, *r[1:]))
    def name(s, f): return (base(f.params[0][1])[1] + '.' if f.method else '') + f.name
    def called(s, n):
        f = n[2]; args = [x if isinstance(x, str) else s.rhs(*x) for x in n[3]]
        if isinstance(f, FnType): return (f'{f.at[1]}[{f.at[2]}]' if f.at[0] == 'item' else kr_place(*f.at, True)) + f"({', '.join(args)})"
        if not f.method: return f"{f.name}({', '.join(args)})"
        if isinstance(n[3][0], tuple): q = n[3][0][1]; args[0] = kr_place(q[1], q[2], True) if q[0] == 'copy' else q[1] if q[0] == 'lend' else kr_place(q[3], q[4], True) + (f'[{q[5]}]' if q[0] != 'borrow' else '')
        return f"{args[0]}.{'close' if f.closes else f.name}({', '.join(args[1:] + ['1'] * (f.lib and f.name == 'send_timeout'))})"
    def made(s, n):
        """The structs that this statement makes, if they close themselves."""
        if n[0] in ('call', 'fcall'): args = [x for x in n[3] if isinstance(x, tuple)]
        elif n[0] == 'let': args = [n[2:]]
        else: return
        for t, r in args:
            if r[0] == 'pair' and t[1] in now.closers: yield t[1]
            if r[0] == 'try': s.sure = s.sure and n[0] == 'let'; yield from s.made(('call', None, *r[1:]))
    def inside(s, go):
        """The lines that `go` writes, each with its statement."""
        old = s.lines, s.at; s.lines, s.at = [], {}; go(); new = [(l, s.at.get(i + 1)) for i, l in enumerate(s.lines)]; s.lines, s.at = old; return new
    def plain(s, n):
        """A statement or a value on one line."""
        k = n[0]
        if k == 'let': return s.rhs(n[2], n[3])
        if k == 'call': return s.called(n)
        if k == 'fcall': return 'try ' + s.called(n)
        if k == 'assign': return f'{n[1]} = {n[2]}'
        if k == 'store': return f'{kr_place(n[1], n[2])} = {n[3]}'
        if k == 'put': return f'{kr_place(n[2], n[3], True)}[{n[4]}] = {n[5]}'
        if k == 'set': return f'{kr_place(n[2], n[3], True)}[{n[4]}] = {n[5]}'
        if k == 'push': return f'{kr_place(n[1], n[2], True)}.push({n[3]})'
        if k == 'change': return f"{kr_place(n[2], n[3], True)}.{n[1]}({', '.join(n[4:])})"
        raise Unknown(k)
    def whole(s, n, sub, d, at):
        """The lines of a statement or a value, with the values in `sub` written in it. `at` is the statement that a line is about."""
        def cat(*xs):
            o = [('', at)]
            for x in xs: x = [(x, at)] if isinstance(x, str) else x; o[-1] = (o[-1][0] + x[0][0], o[-1][1] or x[0][1]); o += x[1:]
            return o
        k = n[0]; put = lambda text: cat(*[fit(x, text) if i % 2 else x for i, x in enumerate(re.split(r'\b(' + '|'.join(sub) + r')\b', text) if sub else [text])])
        def fit(x, text):
            l = s.whole(*sub[x], d, sub[x][0] if sub[x][0][0] in INSIDE else at); i = re.search(rf'\b{x}\b', text); a, b = text[:i.start()], text[i.end():]
            alone = (not a or a[-2:] in ('= ', ', ', ': ') or a[-1] in '([') and (not b or b[0] in ',)]')
            return l if alone or len(l) == 1 and re.fullmatch(r'[\w.\[\], ]*\w\([^()]*\)', l[0][0]) else cat('(', l, ')')
        if k == 'in': return s.braces(n[3], d, n)
        if k == 'pick': return cat(put(f'if {n[3]} != 0 '), s.braces(n[4], d, n), ' else ', s.braces(n[5], d, n))
        if k == 'both': return cat(put(f'({n[3]} != 0 {n[2]} '), s.braces(n[4], d, n, ' != 0'), ') as int')
        if k == 'or': return cat(put(f'{n[3]} else ('), s.braces(n[4], d, n), ')')
        lines = lambda b, d: [('{', at), *s.inside(lambda: s.block(b, d + 1)), ('    ' * d + '}', at)]
        if k == 'for' and not (now.bytes and n[3] == VIEW): return cat(put(f"for {n[2]} in {'' if n[1] in (None, 'own') else '&mut ' if n[1] else '&'}{kr_place(n[4], n[5])} "), lines(n[6], d))
        if k in ('when', 'match'):
            (m, given), x, u, names, *bs = n[1:] if k == 'when' else n[3:]; o = cat(put(f'when {s.opened(m, given, x)} '), '{')
            for (v, _), ys, b in zip(ENUMS[u[1]], names, bs): o += cat('    ' * (d + 1) + v + (f"({', '.join(ys)}) " if ys else ' '), lines(b, d + 1) if k == 'when' else s.braces(b, d + 1, n))
            return o + [('    ' * d + '}', at)]
        return put(s.plain(n))
    def tail(s, b, d, at):
        """Write a body up to its last statement. Gives the lines of that one, and of the values in it."""
        if not b: return [('', at)]
        sub, j = tree(b, len(b) - 1); s.block(b[:j + 1], d)
        for n in b[j + 1:] if s.makes else ():
            for c in s.made(n): s.out(d, f'print("makes {c}")')
        try: return s.whole(b[-1], sub, d, at)
        except Unknown: s.block(b[j + 1:], d); return [('', at)]
    def opened(s, m, given, x):
        """What stands behind `when`."""
        if m == 'own': return x
        x = kr_place(*x); return x[1:] if given else ('&mut ' if m else '&') + x
    def condition(s, word, n, d):
        """`if` or `while`, with a whole statement as its condition."""
        _, x, b = n[:3]; sub, j = tree(b, len(b) - 1) if b else ({}, -1); l = s.braces(b, d, n) if j >= 0 or not b or maker(b[-1]) != x or s.makes else s.whole(b[-1], sub, d, n)
        l = [(f'{word} (' + l[0][0], n), *l[1:]]; l[-1] = (l[-1][0] + ') != 0 {', l[-1][1]); l[0] = ('    ' * d + l[0][0], n)
        for text, m in l: s.lines.append(text); s.at[len(s.lines)] = m or n
    def braces(s, b, d, at, after=''):
        """`{ .. }` with a value at its end."""
        end = []; l = s.inside(lambda: end.extend(s.tail(b, d + 1, at)))
        if maker(b[-1]) != at[1] if b else True: end = [(at[1], at)]   # what made the value is gone
        end[-1] = (end[-1][0] + after, end[-1][1])
        if not l and len(end) == 1: return [('{ ' + end[0][0] + ' }', at)]
        end[0] = ('    ' * (d + 1) + end[0][0], end[0][1]); return [('{', at), *l, *end, ('    ' * d + '}', at)]
    def nest(s, n, d):
        """A statement with others inside it."""
        if any(m[0] in ('ret', 'fail', 'break', 'continue', 'fcall', 'pop', 'unwrap') for m in nodes([n])): s.sure = False
        _, x, t, b = n if n[0] == 'in' else (0, n[1], I if n[0] == 'both' else n[2], [n]); sub, j = tree(b, len(b) - 1) if b else ({}, -1)
        if x: l = s.braces(b, d, n) if j >= 0 or not b or maker(b[-1]) != x or s.makes else s.whole(b[-1], sub, d, n); l[0] = (f'let mut {x}: {kr(t)} = ' + l[0][0], n)
        elif not b: return
        elif j < 0 and not s.makes: l = s.tail(b, d, n)
        else:
            end = []; l = s.inside(lambda: end.extend(s.tail(b, d + 1, n))); end[0] = ('    ' * (d + 1) + end[0][0], end[0][1]); l = [('{', n), *l, *end, ('    ' * d + '}', n)]
        l[0] = ('    ' * d + l[0][0], n)
        for text, m in l: s.lines.append(text); s.at[len(s.lines)] = m or n
    def block(s, b, d, bare=False):
        let = lambda x, t: '' if bare or not x else f'let mut {x} = ' if t[0] == 'f' and hasattr(now.sigs[t[1]], 'same') else f'let mut {x}: {kr(t)} = '
        for n in b:
            k = n[0]
            for c in s.made(n) if s.makes else (): s.out(d, f'print("makes {c}")')
            if k == 'let': s.out(d, let(n[1], n[2]) + s.rhs(n[2], n[3]), n)
            elif k == 'call': s.out(d, let(n[1], n[2].ret) + s.called(n), n)
            elif k == 'say': s.out(d, f'print("{n[1]}")', n)
            elif k == 'spawn': s.out(d, f"sync.spawn{len(n[3]) or ''}({', '.join([s.name(n[2]), *n[3]])})", n)
            elif k == 'locked': s.out(d, let(n[1], n[2].ret) + f"{kr_place(n[3], n[4], True)}.{'with_lock' if n[2].ret else 'update'}({s.name(n[2])})", n)
            elif k == 'bare': s.block(n[1], d, True)
            elif k in INSIDE: s.nest(n, d)
            elif k == 'put': s.out(d, s.plain(n), n)
            elif k == 'fcall':
                x = let(n[1], n[2].ret) + 'try ' * (n[4] == 'try') + s.called(n)
                if n[4] == 'try': s.out(d, x, n)
                else: s.out(d, f'{x} else {n[5]}{"_" * n[2].lib} {{', n); n[2].lib and s.out(d + 1, let(n[5], n[2].err) + n[5] + '_.value()', n); s.block(n[6], d + 1); s.out(d, '}')
            elif k == 'pop': s.out(d, f'let mut {n[1]}: {kr(n[2])} = {kr_place(n[3], n[4], True)}.pop() else {{', n); s.block(n[5], d + 1); s.out(d, '}')
            elif k in ('ret', 'fail'): s.out(d, {'ret': 'return', 'fail': 'fail'}[k] + (f' {n[1]}' if n[1] else ''), n)
            elif k in ('break', 'continue'): s.out(d, k, n)
            elif k == 'assign': s.out(d, f'{n[1]} = {n[2]}', n)
            elif k == 'store': s.out(d, f'{kr_place(n[1], n[2])} = {n[3]}', n)
            elif k == 'set': s.out(d, f'{kr_place(n[2], n[3], True)}[{n[4]}] = {n[5]}', n)
            elif k == 'push': s.out(d, f'{kr_place(n[1], n[2], True)}.push({n[3]})', n)
            elif k == 'change': s.out(d, f"{kr_place(n[2], n[3], True)}.{n[1]}({', '.join(n[4:])})", n)
            elif k == 'for' and now.bytes and n[3] == VIEW and n[4][1] in now.types and type_at(n[4], n[5])[1] == STR:   # it gives a `&str`
                s.out(d, f"for {n[2]}_ in {'&' if n[1] == 0 else ''}{kr_place(n[4], n[5])} {{ let {n[2]} = {'&' if now.bytes == 'one' else ''}{n[2]}_.bytes(){'[0]' if now.bytes == 'one' else ''}", n); s.block(n[6], d + 1); s.out(d, '}')
            elif k == 'for': s.out(d, f"for {n[2]} in {'' if n[1] in (None, 'own') else '&mut ' if n[1] else '&'}{kr_place(n[4], n[5])} {{", n); s.block(n[6], d + 1); s.out(d, '}')
            elif k == 'block': s.out(d, '{'); s.block(n[1], d + 1); s.out(d, '}')
            elif k == 'if': s.out(d, f'if {n[1]} != 0 {{', n); s.block(n[2], d + 1); s.out(d, '} else {'); s.block(n[3], d + 1); s.out(d, '}')
            elif k == 'test': s.condition('if', n, d); s.block(n[3], d + 1); s.out(d, '} else {'); s.block(n[4], d + 1); s.out(d, '}')
            elif k == 'loop': s.condition('while', n, d); s.block(n[3], d + 1); s.out(d, '}')
            elif k == 'while': s.out(d, f'while {n[1]} != 0 {{', n); s.block(n[2], d + 1); s.out(d, '}')
            elif k == 'unwrap':
                x = n[2] if n[1] == 'own' else kr_place(*n[2])
                # `p else {` and `&*p else {` do the same as `*p else {`. A variable without `&` would move.
                if n[1] != 'own': how = int(re.search(r'\d+$', n[4])[0]) % 3; x = '&mut ' + x if n[1] else x[1:] if x[0] == '*' and how else '&' + x if not how or n[2][0][0] == 'v' and not n[2][1] else x
                s.out(d, '{'); s.out(d + 1, f'let {n[4]}: {kr(n[5])} = {x} else {{', n); s.block(n[7], d + 2); s.out(d + 1, '}'); s.block(n[6], d + 1); s.out(d, '}')
            elif k == 'when':
                s.out(d, f'when {s.opened(*n[1], n[2])} {{', n)
                all_ = list(written(n))
                for one, b2 in all_:
                    # The last arm is often `_`, if it uses nothing.
                    rest = one is all_[-1][0] and len(all_) > 1 and all(y == '_' for _, _, ys in one for y in ys) and len(repr(b2)) % 3
                    s.out(d + 1, '_ {' if rest else ' | '.join(v + (f"({', '.join(ys)})" if ys else '') for _, v, ys in one) + ' {', n); s.block(b2, d + 2); s.out(d + 1, '}')
                s.out(d, '}')
    def text(s):
        pre = ''.join(t + '\n' for t in s.types); return pre + '\n'.join(s.lines) + '\n', pre.count('\n')

def written(n):
    """The arms of a `when` as they are written: variants with the same body are one arm, with a `_` for what it doesn't use. An arm for one
    variant has a `_` for about half of what it doesn't use. The variants of an arm come in both orders."""
    arms = list(zip(range(len(n[4])), [v for v, _ in ENUMS[n[3][1]]], n[4], n[5:]))
    while arms:
        b = arms[0][3]; one = [a for a in arms if a is arms[0] or a[3] == b and (b or len(arms) == 2)]; arms = [a for a in arms if a not in one]
        used = strings(b) | {y for a in one for y in a[2] if len(one) == 1 and int(re.sub(r'\D', '', y) or 1) % 2}; one = [(i, v, [y if y in used else '_' for y in ys]) for i, v, ys, _ in one]; yield one[::-1] if len(repr(b)) % 2 else one, b

# ---- The small language ----
def stays(x, kinds, names, bodies, n):
    """The arms of `when x` that take nothing out, if that makes a difference: the value is still in `x` there, and after the `when` if all
    other arms leave. It makes none if nobody uses `x` in such an arm or later. Then `x` can also be a new value without a name.
    An arm takes nothing out if it only has a `_` or names for what is copied, such as a `&`. For each of these arms, the result says whether
    its cases have no pointer in them. `names` has the cases of each arm, with their names."""
    arms = {i: not any(pointers(u) for j, _ in one for u in kinds[j][1]) for one in names if all(y == '_' or copies(u) for j, ys in one for y, u in zip(ys, kinds[j][1])) for i, _ in one}
    later = now.text.count(repr(x)) - repr(n).count(repr(x)) > (x not in now.params)
    return arms if later or any(x in strings(bodies[i]) for i in arms) else {}
class Unknown(Exception): pass
def core_path(f): return f"{len(f)} {''.join('ab'[k] + ' ' if k in (0, 1) else k + ' ' for k in f)}"
def flat(t): return int(not any(True for _ in pointers(t)))
def spot(g, f, deep, w, m, thru, src): return f'{g} {core_path(f)}{deep} {flat(w)} {m} {thru} {core_path(src)}'
def all_of(t, w):
    """A `w` in a `t` is all of it, not a part."""
    return w == t and not isinstance(w, Items) and not isinstance(t, Items) and not any(w in inline(u) for u in ([w[1]] if w[0] == 'o' else fields(w)))
def text_info(t, ok, spots, out): return f"{core_ty(t)} {ok} {len(spots)} {''.join(spots)}{out}"
def loose(t, skip, seen=()):
    """What the pointers in a value point at, without those in values of the types in `skip`."""
    if t in skip or t in seen: return
    if t[0] in 'rmz': yield data(t)
    else:
        for u in parts(t): yield from loose(u, skip, seen + (t,))
def taken(f, k, t, x):
    """True if a value of type `t` was moved out of the data that the entry `x` of a `from` list stands for, going by the
    signature alone. The data holds values of some types, and those in `t` keep the pointers they had. Any other pointer can
    point into the data. `k`: what gets the value, which is 'return', 'fail' or a parameter."""
    u = data_of(f, x)
    if not now.takes or dict(f.params)[whole(x)[0]][0] != 'm': return False
    held = {v for w in parts(u) for v in inline(w) if v[0] in 'pe'}
    if k not in ('return', 'fail'):   # the function can also store a new pointer right in the parameter's own type
        if dict(f.params)[k] != mut(t) or any(v[0] == 'm' for v in inline(t)): return False
        held.discard(t)
    data = set(inline(u)); return not any(w in data for w in loose(t, held))
def moves_out(f, k, t):
    """A value of type `t` was moved out of a parameter, and without this rule it could point into that parameter's data."""
    return any(u[0] == 'm' and n != k and any(w in inline(u[1]) for w in loose(t, ())) and taken(f, k, t, n) for n, u in f.params)
def only_reads(f, seen=()):
    """Nothing in `f` stores a pointer anywhere, and neither does a function that it calls."""
    if isinstance(f, FnType) or f.name in seen: return False
    return not any(n[0] in ('store', 'push', 'put', 'set', 'change', 'fcall') or n[0] == 'let' and n[3][0] == 'swap' or
        n[0] == 'call' and (any(isinstance(x, tuple) and x[1][0] == 'try' for x in n[3]) or not only_reads(n[2], (*seen, f.name))) for n in nodes(f.body))
def signature(f, exact, sure, body=False):
    """What the types alone say: a result can point at anything that fits, and so can what is stored. Values that were moved out
    of a parameter don't point at its own data.
    `sure`: that also goes for a parameter whose data can be stored in another one, and `from p.a` only means that field. The
    proven checker has one description of what a parameter holds, for the start and the end of the function. So it takes what
    a parameter or a field held at the start for something that can point at what is stored there later.
    And a function can't store a `&` to what a `&mut` in a parameter points at in that parameter, unless it is a struct that is
    passed by value, or the `&mut` is behind a `&`. Kraken refuses that.
    `exact`: a pointer stored behind a `&mut` can only be in one place in a list item, a box or an enum. The proven checker
    refuses this if the function stores through a pointer to something inside the item, because it can't tell where that is.
    `body`: a function that only reads doesn't move a pointer from one part of a parameter to another. The compiler looks at
    the body for this too, because `from` can't say it."""
    l, ps = ghosts(f); moving = not (body and only_reads(f))
    held = lambda t: [spot(h.ix, (), int(isinstance(h.t, Items)), h.t, m, 0, src) for src, m, h in t]
    names = lambda k: {whole(x)[0] for x in reach(f, k)}
    froms = lambda k: sorted(reach(f, k), key=whole)
    # Data that a `&mut` in another parameter may point at by the end, so any part of it can be reached that way.
    moved = {g.ix for g in l for k in l if k.kept and k.param != g.param and g.param in names(k.param) and any(m and w == g.t for _, m, w in pointers(k.t))}
    def fits(src, m, w, froms, out):
        """Every place in `froms` that a pointer to `w` can lead to, and the `&mut` pointers on the way. It can't lead to the
        parameter's own data for those in `out`."""
        o = []
        for x in froms:
            n, p = whole(x); p = real(data(dict(f.params)[n]), p)
            for h in l:
                if h.param != n or m and not h.kept or sure and h.first is not None and h.first[:len(p)] != p: continue
                u, at = (data_of(f, x), p) if h.first is None else (h.t, ())
                if w in behind(u, m) and not (h.first is None and x in out): o.append(spot(h.ix, at, int(not all_of(u, w)), w, m, 0, src))
                if w in inline(h.t): o += [spot(g, () if g in moved else plain_part(s), 1, w, m, 1, src) for g, s in h.thru]
        return list(dict.fromkeys(o))
    def lent(n, to):
        """The function can store a pointer to the own data of `n` in the data behind `to`."""
        data = set(inline(data_of(f, n))); return n in names(to) and any(g.param == to and g.kept and any(w in data for _, _, w in pointers(g.t)) and (g.first is not None or not taken(f, to, g.t, n)) for g in l)
    def moves(k, t, froms): return [x for x in froms for n in [whole(x)[0]] if n != k and taken(f, k, t, x) and (sure or not any(lent(n, to) for to, _ in f.params if to not in (k, n)))]
    infos = []
    for g in l:
        part_of = plain_part if g.kept and not exact else tuple
        o = held([(part_of(src), m, h) for src, m, h in g.next])
        if g.kept:
            q = [x for x in froms(g.param) if whole(x)[0] != g.param]; out = moves(g.param, g.t, q) if g.first is None else []
            strict = sure and dict(f.params)[g.param][0] != 'p'
            for src, m, w in pointers(g.t):
                src = part_of(src); o += fits(src, m, w, q, out)
                # A pointer that the parameter already had can move to another part of it.
                # A `&` to what a `&mut` behind a `&` leads to: everything on the way from that `&` on has to stay as it is.
                o += [spot(k, plain_part(s), 1, w, 0, 1, src) for h in l if moving and not m and h.param == g.param and not h.kept and w in inline(h.t) for k, s in h.thru]
                o += [spot(h.ix, (), int((not h.kept or flat(w)) and not all_of(h.t, w)), w, m, 0, src) for h in l if moving and h.param == g.param and h is not g and (m if h.kept and strict else h.kept or not m) and w in ([h.t] if h.kept else inline(h.t))]
        infos.append(text_info(g.t, int(bool(g.kept)), list(dict.fromkeys(o)), int(not g.kept)))
    def result(k, t, *part): return [x for q in pointers(t, *part) for x in fits(*q, froms(k), moves(k, t, froms(k)))]
    def failing(i, k, t): return result(k, t, (i,) + ('i',) * (t in BOXED), t in BOXED)
    if f.err: q = failing('l', 'fail', f.err) + failing('r', 'return', f.ret or I); ret = f"{fallible(f)} 1 {len(q)} {''.join(q)}0"
    else: ret = text_info(f.ret, 1, result('return', f.ret), 0) if f.ret else text_info(I, 0, [], 0)
    each = lambda l: f'{len(l)} ' + ' '.join(l)
    return ' '.join([each(infos), ret, each([text_info(t, 1, held(q), 0) for (_, t), q in zip(f.params, ps)])])
def fallible(f):
    """The result of a function that can fail is an enum: the error, or the value."""
    return f's {part(f.err)} {part(f.ret or I)}'
def core_prog(p, exact=False, sure=True, body=False, soon=False):
    """`soon`: a branch writes the flags of a struct's fields when it doesn't use the struct any more, and not at its end. At the end, the
    struct may not be usable. But before that, a pointer into the field may still be in use."""
    now.soon = soon; p.use(); now.pairs = {}; now.moves = any(n[0] == 'let' and n[3][0] == 'part' for b in p.bodies() for n in nodes(b)); end = {t: Fn(f'end_{t[1]}', [(f'end_{t[1]}_x', t)], None) for t in NAMES if closing(t)}   # closes a value of a recursive type
    fns = [*p.close.values(), *end.values(), *p.fns]; ids = now.ids = {f.name: k for k, f in enumerate([*fns, *p.types])}; now.types = {n: t for f in fns for n, t in f.params}
    ids |= {h.name: ids[h.same] for h in p.types if getattr(h, 'same', None) in ids}
    o = [str(len(NAMES)), *(str(ids[end[t].name]) if t in end else '0' for t in NAMES), str(len(fns) + len(p.types))]
    for f in fns:
        b = f.body + [('ret', f.out)]; now.text = repr(b); now.params = dict(f.params); ways = {'ret': meet(follow(b, {})[1]['ret'])}
        o += [signature(f, exact, sure, body), 'scope ' + core(b, ids, ('',) + tuple(n for n, _ in f.params), (f, 1, 0, ways))]
    now.text = repr(p.main); now.params = ()
    o += [signature(h, exact, sure) + ' stop' for h in p.types] + ['scope ' + core(p.main, ids)]
    return ' '.join([str(len(NAMES)), *map(core_ty, NAMES), str(len(now.pairs)), *(f'{f} {h}' for f, h in now.pairs)] + o)
def ask(lean, lines):
    """What the proven checker says about each line. It gets 20 seconds of computing time, and one more for each line. If that isn't
    enough, each half gets its own run, until only the slow one is left."""
    r = subprocess.run(['sh', '-c', 'ulimit -t "$0"; exec "$1"', str(20 + len(lines)), lean], input=''.join(l + '\n' for l in lines), capture_output=True, text=True)
    if r.returncode not in (-24, -9): return r.stdout.split('\n')
    if len(lines) == 1: return ['SLOW proof needs over 20 seconds of computing time']
    return [l for part in (lines[:len(lines) // 2], lines[len(lines) // 2:]) for l in ask(lean, part)[:len(part)]]
def prove(lean, progs):
    """What the proven checker says about each program. A function's signature is part of the program, so any that it accepts will do."""
    res = [''] * len(progs); left = list(range(len(progs))); hows = (True, True, False), (False, True, False), (True, False, False), (False, False, False), (True, True, True), (False, True, True)
    for how in [(*h, soon) for soon in (False, True) for h in hows]:
        if how == (*hows[0], True): left = [i for i in left if any(n[0] == 'let' and n[3][0] == 'part' for b in progs[i].bodies() for n in nodes(b))]
        if not left: break
        out = ask(lean, [core_prog(progs[i], *how) for i in left])
        for i, l in zip(left, out):
            if not res[i] or l.startswith('accept'): res[i] = l
        left = [i for i in left if not res[i].startswith('accept')]
    return res
def early(p):
    """`p` makes the `&mut` for the `self` of a method call. That comes before the arguments, but they can still read what it leads
    to. So there is a `&` first. It has to be good after the arguments too, and then the `&mut` is made. Gives both parts."""
    _, x, t, r = p
    if t[0] != 'm' or r[0] not in ('borrow', 'item', 'at', 'lend'): return [], [p]
    look = ('borrow', 0, t[1], ('d', r[1]), ()) if r[0] == 'lend' else (r[0], 0, *r[2:])
    return [('let', x + ' s', ref(t[1]), look)], [('let', x + ' t', ref(t[1]), ('copy', ('v', x + ' s'), ())), p]
def self_last(b):
    """The same for a method call at the end of a body, if its `self` is written in the call."""
    if not b or b[-1][0] not in ('call', 'fcall') or isinstance(b[-1][2], FnType) or not b[-1][2].method or not isinstance(b[-1][3][0], str): return b
    x = b[-1][3][0]; i = next((i for i, n in enumerate(b) if n[0] == 'let' and n[1] == x), None)
    if i is None or x not in tree(b, len(b) - 1)[0]: return b
    first, last = early(b[i]); return [*b[:i], *first, *b[i + 1:-1], *last, b[-1]]
def pointed(n, pre=' '):
    """Give each argument that isn't a variable one. A method call makes its own pointer to `self`. A condition is a statement of its
    own, before the `if`, or at the start of each round."""
    if n[0] == 'test': return [('in', n[1], I, n[2]), ('if', n[1], n[3], n[4])]
    if n[0] == 'loop': one = n[1] + ' one'; return [('let', one, I, ('int', 1)), ('while', one, [('in', n[1], I, n[2]), ('if', n[1], n[3], [('break',)])])]
    if n[0] not in ('call', 'fcall'): return [n]
    f = n[2]; new = []; args = [x if isinstance(x, str) else f'{pre}{i}' for i, x in enumerate(n[3])]
    if isinstance(f, FnType):   # the function is read before the arguments
        t = ('f', f.name); h = pre + f.name; at = f.at
        new = [('let', h + 'at', ref(t), ('item', 0, t, ('v', at[1]), (), at[2])), ('let', h, t, ('copy', ('d', h + 'at'), ()))] if at[0] == 'item' else [('let', h, t, ('copy', *at))]
    for i, x in enumerate(n[3]):
        if isinstance(x, tuple): new += pointed(('fcall', args[i], *x[1][1:], 'try', args[i] + 'err', []), args[i] + '.') if x[1][0] == 'try' else [('let', args[i], *x)]
    if isinstance(f, FnType): return [*new, (*n[:3], [h, *args], *n[4:])]
    if f.method:
        x = n[3][0]; t = f.params[0][1]
        if isinstance(x, tuple): p, new = new[:1], new[1:]
        elif t[0] in 'rm': p = [('let', pre + '0', t, ('borrow', 1, t[1], ('d', x), ()) if t[0] == 'm' else ('copy', ('v', x), ()))]; args[0] = pre + '0'
        else: p = []
        first, last = early(p[0]) if p and new else ([], p); new = first + new + last
    return new + [(*n[:3], args, *n[4:])]
def unused(b):
    """The same body where nobody uses the value at the end. So it can point at a variable of the body. A variable doesn't move then."""
    if b and b[-1][0] == 'let' and (b[-1][3][0] in ('move', 'part') or b[-1][3][0] == 'copy' and b[-1][3][1][0] == 'v'): return b[:-1]
    return [*b[:-1], (b[-1][0], None, *b[-1][2:])] if b and b[-1][0] in ('in', 'pick', 'or', 'match') else b
def takes(n):
    """The variables that this statement takes as a whole, and other names."""
    k = n[0]; r = n[3] if k == 'let' else ()
    if k == 'let': l = [] if r[0] in ('part', 'lend', 'fn') else [y for y in r[1:] if isinstance(y, str)] + [z for y in r[1:] if r[0] in ('make', 'list') and isinstance(y, tuple) for z in y]
    else: l = n[1:2] if k in ('ret', 'fail') else n[2:3] if k in ('assign', 'when', 'unwrap') else n[3:4] if k in ('store', 'push', 'or') else n[4:5] if k == 'match' else n[4:] if k in ('put', 'set', 'change') else n[3] if k in ('call', 'fcall', 'spawn') else ()
    return [x for x in l if isinstance(x, str)]
def spent(n):
    """The structs that this statement moves as a whole."""
    return [x for x in takes(n) if now.types.get(x, I)[0] == 'p']
def meet(ends):
    """What is known about the moved fields where these ways come together. A way that ends before is None. `fields` has the state of
    each field that isn't there for sure, by its variable and path: 'gone', or 'maybe'. The path of a whole variable is None."""
    ends = [e for e in ends if e is not None]; o = {}
    if not ends: return None
    for k in {k: 0 for e in ends for k in e}:
        x = {e.get(k) for e in ends if k[1] is None or e.get((k[0], None)) != 'gone'}
        o[k] = 'gone' if x == {'gone'} else 'maybe'
    return o
def without(fields, x, f=()):
    """`x`, or its field `f`, has a new value."""
    return {k: v for k, v in fields.items() if k[0] != x or f and (k[1] is None or k[1][:len(f)] != f)}
def follow(b, fields, names=()):
    """The moved fields at the end of a body, and at each way out of it."""
    out = {'break': [], 'continue': [], 'ret': []}; names = {*names}
    for n in [y for x in b for y in pointed(x)]:
        if fields is None: break
        if n[0] in ('let', 'pop', 'call', 'fcall', 'locked', *INSIDE) and n[1]: names.add(n[1])
        fields, more, _, _ = gone_after(n, fields)
        for k in out: out[k] += more[k]
    def old(e): return e and {k: v for k, v in e.items() if k[0] not in names}
    return old(fields), {k: [old(e) for e in l] for k, l in out.items()}
def gone_after(n, fields):
    """The same for one statement. Also gives what is known where the bodies in it start, and at their ends. For a loop, these are the
    start of each round and the end of the loop."""
    out = {'break': [], 'continue': [], 'ret': []}; k = n[0]
    if not now.moves: return (None if leaves(n) else fields), out, fields, fields
    def go(b, start, names=()):
        end, more = follow(b, start, names)
        for x in out: out[x] += more[x]
        return end
    if k in ('for', 'while'):
        b, names = (n[2], ()) if k == 'while' else (n[6], (n[2],)); start = fields
        while True:
            end, more = follow(b, start, names); new = meet([start, end, *more['continue']])
            if new == start: break
            start = new
        out['ret'] = more['ret']; end = meet([start, *more['break']]); return end, out, start, end
    for x in spent(n): fields = {**without(fields, x), (x, None): 'gone'}
    if k in ('let', 'pop', 'call', 'fcall', 'assign', *INSIDE) and n[1]: fields = without(fields, n[1])
    if k == 'let' and n[3][0] == 'part': fields = {**fields, n[3][1:3]: 'gone'}
    if k == 'store' and n[1][0] == 'v' and '*' not in n[2]: fields = without(fields, n[1][1], tuple(n[2]))
    value = lambda b: self_last(b if n[1] else unused(b)); start = end = fields
    if k in ('block', 'bare'): end = go(n[1], start)
    elif k == 'in': end = go(value(n[3]), start)
    elif k == 'if': end = meet([go(n[2], start), go(n[3], start)])
    elif k == 'pick': end = meet([go(value(n[4]), start), go(value(n[5]), start)])
    elif k in ('both', 'or'): end = meet([start, go(value(n[4]), start)])
    elif k == 'pop': end = meet([start, go(n[5], start)])
    elif k == 'unwrap': end = meet([go(n[6], start, (n[4],)), go(n[7], start)])
    elif k == 'when': end = meet([go(b, start, ys) for ys, b in zip(n[4], n[5:])])
    elif k == 'match': end = meet([go(value(b), start, ys) for ys, b in zip(n[6], n[7:])])
    elif k == 'fcall' and n[4] == 'try': out['ret'].append(start)
    elif k == 'fcall': end = meet([start, go(n[6], start, (n[5],))])
    elif k in ('ret', 'fail'): out['ret'].append(start); end = None
    elif k in ('break', 'continue'): out[k].append(start); end = None
    return end, out, start, end
def exits(b):
    """The ways out of a body before its end."""
    for n in b:
        if n[0] in ('ret', 'fail') or n[0] == 'fcall' and n[4] == 'try': yield 'ret'
        if n[0] in ('break', 'continue'): yield n[0]
        for x in n: yield from (k for k in exits(x) if k == 'ret' or n[0] not in ('for', 'while', 'loop')) if isinstance(x, list) and n[0] != 'call' else ()
def leaves(n):
    """The code after this statement can never run."""
    k = n[0]; ends = lambda b: any(map(leaves, b))
    return k in ('ret', 'fail', 'break', 'continue') or k == 'block' and ends(n[1]) or k == 'unwrap' and ends(n[6]) or k in ('if', 'when') and all(ends(b) for b in n[2 if k == 'if' else 5:]) or k == 'in' and ends(n[3]) or k == 'pick' and ends(n[4]) and ends(n[5]) or k == 'match' and all(map(ends, n[7:])) or k == 'test' and (ends(n[2]) or ends(n[3]) and ends(n[4]))
def core(b, ids, env=(), at=(None, 1, 0, {}), to=None, fields={}, end=None):
    """`at` has the function, the number of scopes around this block, the number of the scope that `break` leaves, and the moved fields at
    each way out. `to`: the place in `env` of a variable that gets the value of the last statement. `fields` are the moved fields at the
    start, and `end` those that the code after this block starts with."""
    env = list(env); size = len(env); o = []; fn, depth, loop, ways = at; gone = False; empty = set()   # maps that were just made in this block
    def ix(n):
        if n not in env: raise Unknown(n)
        return str(len(env) - 1 - env[::-1].index(n))
    pl = lambda p, f: ix(p[1]) + ' ' + core_path(real(now.types[p[1]], (('*',) if p[0] == 'd' else ()) + tuple(f))).strip()
    def let(text, name=None):
        """A new variable. Without a name, the program can't use it."""
        env.append(name or f' {len(env)}'); o.append('let ' + text); return env[-1]
    def given(x):
        """What another task can get: `x`, or a copy of a number."""
        return ix(let(f'copy {ix(x)} 0') if now.types[x] == I else x)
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
    def turn(now_, then):
        """The type of a variable says which of its fields are gone: a number is there then. A field that may be gone is a `T?`. So a field
        gets another type here, if it moved on another way to the same place."""
        for (x, f), v in (then or {}).items() if now_ is not None else ():
            if f is None or v != 'maybe' or now_.get((x, f)) == v or now_.get((x, None)) == 'gone': continue
            t = now.types[x]
            for i in f: t = STRUCTS[t[1]][i]
            y = let('int 0'); p = pl(('v', x), f)
            if (x, f) not in now_: o.append(f'swap {p} {ix(y)}'); env.append(f' {len(env)}'); y = tag(env[-1], 1, ['i', core_ty(t)], f' {len(env)}o')
            else: y = tag(y, 0, ['i', core_ty(t)], f' {len(env)}o')
            o.append(f'swap {p} {ix(y)}'); env.append(f' {len(env)}')
    def body(b2): o.append(core(b2, ids, env, at, None, start, end_))
    def none(t): return tag(let('int 0'), 0, ['i', part(t)], f' {len(env) + 1}')
    def dup(p, t, name=None):
        """Copy an `int`, a `&T`, a `&T?` or a `&[T]` from the place `p`."""
        return let(('clone ' if t[0] in 'qz' else 'copy ') + p, name)
    def twice(n):
        """The same statement, but it takes a copy of each `&[T]`. The variable can be used again after it."""
        for x in dict.fromkeys(takes(n)) if n[0] not in ('unwrap', 'when', 'or') else ():
            if x not in now.types or x not in env or not many(now.types[x]): continue
            y = dup(ix(x) + ' 0', now.types[x], f'{x} {len(env)}'); now.types[y] = now.types[x]
            put = lambda m: y if isinstance(m, str) and m == x else tuple(map(put, m)) if isinstance(m, tuple) else m
            n = (*n[:3], [put(m) for m in n[3]], *n[4:]) if n[0] in ('call', 'fcall') else (n[0], n[1] if n[0] in ('let', 'assign') else put(n[1]), *map(put, n[2:]))
        return n
    def ranged(p, t, a, b, name):
        """`p[a..b]`, where `t` is the type of `p`: a pointer to every item, and then only those in the range. '&' is `&p`."""
        every = lambda name=None: let(f'clone {p}' if t[0] == 'z' else f'all 0 {core_ty(t[1], True)} {p}', name)
        if a == '&': return every(name)
        i = let(f'int {a or 0}'); j = let(f'len {p}' if b is None else f'int {b}'); x = every(); return let(f'slice {ix(x)} {ix(i)} {ix(j)}', name)
    def sliced(name, u, p, t, a, b):
        """`p.slice(a, b)`, which is `none` if the list has no such part."""
        o.append('decl ' + core_ty(opt(u))); env.append(name); done = lambda x: o.append(f'assign {ix(name)} {ix(x)}')
        def go():
            _, k = after(p, let(f'int {b}')); there = lambda: done(tag(ranged(p, t, a, b, None), 1, ['i', part(u)], f' {len(env)}some'))
            o.append(f'if {ix(k)} {sub([], lambda: done(none(u)))} {sub([], there)}')
        o.append('block ' + sub([], go if a <= b else lambda: done(none(u))))
    def copied(name, t, p):
        """A new list with a copy of every item of the `&[T]` at `p`."""
        let('new ' + core_ty(t[1], True), name)
        def go():
            ps = let(f'clone {p}'); one = let('int 1'); x = f' {len(env)}'
            o.append(f"scope while {ix(one)} scope first {ix(ps)} {sub([x], lambda: o.append(f'push {ix(name)} 0 ' + ix(let(f'clone {ix(x)} 1 *'))))} exit 1")
        o.append('block ' + sub([], go))
    def run(f, args):
        """Call a function. `x.close()` takes `x` apart first."""
        if isinstance(f, FnType): o.append(f"callv {ix(args[0])} {len(args) - 1} {' '.join(map(ix, args[1:]))}")
        elif f.lib: o.extend(['block ' + sub([], lambda: let(f'move {ix(args[0])}')), 'let int 0'])   # an end of a channel closes. A call always has a result here
        elif f.closes: o.append(f'split {ix(args[0])}'); d = f' {len(env)}'; env.extend([d, d + 'fields']); o.append(f"close {ix(d)} {ix(d + 'fields')}")
        else: o.append(f"call {ids[f.name]} {len(args)} {' '.join(map(ix, args))}")
    def finish(k, x):
        """Return from a function that can fail, with an error or a value."""
        x = tag(x, int(k == 'ret'), [part(fn.err), part(fn.ret or I)], f' {len(env)}r'); o.append(f"assign {ix('')} {ix(x)}"); turn(start, ways.get('ret')); o.append(f'exit {depth - 1}')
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
    def set_key(t, p, key, val, empty):
        """`empty`: nothing is in the map yet, so this adds an item. Otherwise it can also replace one."""
        def go():
            y = let(f'box {core_ty(t[2], True)} {ix(val)}') if t[2] in NAMES else val
            if not empty: found, at = seek(t, p, key, t[1])
            x = key if t[1] == STR else let(f'copy {ix(key)} 0')
            if empty: o.append(f'push {p} ' + ix(let(f'pair {ix(x)} {ix(y)}'))); return
            def there():
                i = let(f'item 1 {entry(t)} {p} {ix(at)}'); o.append(f"store {ix(i)} {core_path(('*', 1))} {ix(y)}"); let(f'move {ix(x)}')
            o.append(f"if {ix(found)} {sub([], there)} {sub([], lambda: o.append(f'push {p} ' + ix(let(f'pair {ix(x)} {ix(y)}'))))}")
        o.append('block ' + sub([], go))
    def repeat(c, step):
        """Do this as often as `c` says. It counts down to 0."""
        o.append(f'while {ix(c)} {sub([], lambda: (less(c), step()))}')
    def less(c): x = let('int -1'); x = let(f'add {ix(c)} {ix(x)}'); o.append(f'assign {ix(c)} {ix(x)}')
    def after(p, i):
        """The number of items from item `i` on, and a number that isn't 0 if the list has no such place."""
        c = let(f'len {p}'); k = let(f'copy {ix(i)} 0'); o.append(f"scope while {ix(c)} if {ix(k)} {sub([], lambda: (less(c), less(k)))} exit 0"); return c, k
    def change(how, pl_, f, *xs):
        """The methods that change a list, as in `Lists.lean`."""
        p = pl(pl_, f)
        if how == 'set': x = given(xs[0]); let(f'lock {p}'); o.append(f'unlock {p} {x}')
        again = lambda i: o.append(f'push {p} ' + ix(let(f'pull {p} {ix(i)}')))
        if how == 'insert': c, k = after(p, xs[0]); o.append(f'if {ix(k)} stop skip'); o.append(f'push {p} {ix(xs[1])}'); repeat(c, lambda: again(xs[0]))
        if how == 'append': one = let('int 1'); x = f' {len(env)}'; o.append(f"scope while {ix(one)} scope first {ix(xs[0])} {sub([x], lambda: o.append(f'push {p} {ix(x)}'))} exit 1")
        if how == 'extend': xs = let(f'clone {ix(xs[0])} 0'); one = let('int 1'); x = f' {len(env)}'; o.append(f"scope while {ix(one)} scope first {ix(xs)} {sub([x], lambda: o.append(f'push {p} ' + ix(let(f"{'clone' if (u := type_at(pl_, f)[1])[0] in 'qz' or not copies(u) else 'copy'} {ix(x)} 1 *"))))} exit 1")
        if how == 'truncate': c, _ = after(p, xs[0]); repeat(c, lambda: let(f'pull {p} {ix(xs[0])}'))
        if how == 'clear' and pl_[0] == 'v' and not f: x = let('new ' + core_ty(now.types[pl_[1]][1], True)); o.append(f'assign {ix(pl_[1])} {ix(x)}')   # the variable has no pointers any more
        elif how == 'clear': c = let(f'len {p}'); z = let('int 0'); repeat(c, lambda: let(f'pull {p} {ix(z)}'))
        if how == 'reverse': c = let(f'len {p}'); repeat(c, lambda: again(c))
    def cut(name, u, p, i):
        """`p.remove(i)`"""
        o.append('decl ' + core_ty(opt(u))); env.append(name)
        def go():
            c, _ = after(p, i); done = lambda x: o.append(f'assign {ix(name)} {ix(x)}')
            o.append(f"if {ix(c)} {sub([], lambda: done(tag(held(let(f'pull {p} {ix(i)}'), u), 1, ['i', part(u)], f' {len(env)}some')))} {sub([], lambda: done(none(u)))}")
        o.append('block ' + sub([], go))
    def each(m, y, w, pl_, f, b2):
        """A loop over a list: first a pointer to every item, and then each round takes the next one."""
        u = type_at(pl_, f)
        if m == 'own': ps = pl_[1]; m = 1   # it takes the list, and each round gets an item itself
        else: ps = let(f'clone {pl(pl_, f)}' if m is None else f'all {m} {core_ty(u[1], True)} {pl(pl_, f)}')
        one = let('int 1'); x = y if m or not copies(u[1]) else f' {len(env)}'
        def go():
            if x != y: dup(f'{ix(x)} 1 *', u[1], y)
            o.append(core(b2, ids, env, (fn, depth + 2, depth + 1, {**ways, 'break': end_, 'continue': start}), None, start, start))
        last = 'exit 1' if end_ == start else sub([], lambda: (turn(start, end_), o.append('exit 1')))
        o.append(ending(f'while {ix(one)} scope first {ix(ps)} {sub([x], go)} {last}'))
    def arms(how, x, t, names, bs, body, stays={}):
        """`when x`: one arm after the other, and `body` writes what is in it."""
        m = how[0]; l = [payload(f) for _, f in ENUMS[t[1]]]
        def arm(i, h):
            fs = ENUMS[t[1]][i][1]; ys = names[i]; now.types |= {y: u if m == 'own' or copies(u) else mut(u) if m else ref(u) for y, u in zip(ys, fs)}
            if m != 'own':
                for j, (y, u) in enumerate(zip(ys, fs)): look(m, h, (j,) if len(fs) == 2 else (), u, False, y)
            else:
                if len(fs) == 2: o.append(f'split {ix(h)}'); hs = [f' {len(env)}', f' {len(env) + 1}']; env.extend(hs)
                else: hs = [h]
                for z, y, u in zip(hs, ys, fs): let(f'unbox {ix(z)}' if u in BOXED else f'move {ix(z)}', y)
            body(bs[i])
        def pick(i, h, m=m, arm=arm):
            """Look at case `i` and the ones after it. `h` is a variable, or a place."""
            if i == len(l) - 1: return arm(i, h)
            w = f'when {ix(h)}' if m == 'own' else f'peek {m} {l[i]} {cases(l[i + 1:])} ' + (pl(*h) if i == 0 else ix(h) + ' 1 *')
            v = f' {len(env)}'
            o.append(f'{w} {sub([v], lambda: arm(i, v))} {sub([v], lambda: pick(i + 1, v, m, arm))}')
        if not stays: return pick(0, x)
        # Look first. An arm in `stays` takes nothing out, so the value is still in `x`. Every other arm takes `x` apart.
        # If the cases of the arm have no pointer in them, `x` has none there, whatever its type says: the same value goes in once more.
        def apart(i, go): pick(0, x, 'own', lambda j, h: go(h) if j == i else o.append('stop'))
        def there(i, h):
            fs = ENUMS[t[1]][i][1]
            for j, (y, u) in enumerate(zip(names[i], fs)):
                if copies(u): now.types[y] = u; look(0, h, (j,) if len(fs) == 2 else (), u, False, y)
            if stays[i]: apart(i, lambda h: o.append(f"assign {ix(x)} {ix(tag(h, i, l, f' {len(env)}same'))}"))
            body(bs[i])
        pick(0, (('v', x), ()), 0, lambda i, h: there(i, h) if i in stays else apart(i, lambda h: arm(i, h)))
    def still(x, u, none_, some):
        """`x else { .. }`, where the block uses `x` again. Nothing was taken out of it there. `some` gets the name of what was in it."""
        h = f' {len(env)}'
        def there(): k = f' {len(env)}'; o.append(f"when {ix(x)} {sub([k], lambda: o.append('stop'))} {sub([k], lambda: some(k))}")
        o.append(f"peek 0 i {part(u)} {pl(('v', x), ())} {sub([h], none_)} {sub([h], there)}")
    def ending(loop_):
        """A loop, in the scope that `break` leaves."""
        return 'scope ' + (loop_ if end_ == start else sub([], lambda: (o.append(loop_), turn(start, end_))))
    def settle(rest):
        """The rest of this block doesn't use a struct any more: the flags of its fields can be written now."""
        text = repr(rest); out = {*exits(rest)}; mine = lambda x: fn is None or x not in dict(fn.params)   # nobody needs it after a `return`
        soon = {(x, f): v for (x, f), v in end.items() if f is not None and v == 'maybe' != fields.get((x, f)) and (x, None) not in fields and repr(x) not in text
                and all(k == 'ret' and mine(x) or (ways.get(k) or {}).get((x, f)) == v for k in out)}
        turn(fields, soon); return {**fields, **soon}
    steps = [y for x in b for y in pointed(x)]
    for i, n in enumerate(steps):
        if gone: break
        if now.soon and end: fields = settle(steps[i:])
        if n[0] == 'let': now.types[n[1]] = n[2]
        n = twice(n); k = n[0]; gone = leaves(n); then, _, start, end_ = gone_after(n, fields)
        if end and end_:   # `n` sometimes moves all of `x`, and the code after this block needs another type for a field of `x`: `n` has to see to it
            late = {(x, f): v for (x, f), v in end.items() if f is not None and v == 'maybe' != end_.get((x, f)) and end_.get((x, None)) == 'maybe'}
            end_ = {**end_, **late}; then = then and {**then, **late}
        first = k == 'set' and n[2][1] in empty and n[2:4] == (('v', n[2][1]), ())
        if empty: text = repr(n); empty = {x for x in empty if repr(x) not in text}
        if k == 'let' and n[2][0] == 'k' and n[3][0] == 'new': empty.add(n[1])
        if k == 'let':
            r = n[3]; q = r[0]; t = now.types[n[1]] = n[2]
            if t[0] == 'f':
                if q == 'copy': ix(r[1][1])
                had = r[1] if q == 'fn' else now.types[r[1][1]][1] if r[1][0] == 'v' and not r[2] else t[1]
                if ids[had] != ids[t[1]]: now.pairs[ids[had], ids[t[1]]] = 1
                if q == 'fn': let(f'fn {ids[had]} {ids[t[1]]}', n[1])
                else: x = dup(pl(r[1], r[2]), t, n[1] if ids[had] == ids[t[1]] else None); ids[had] == ids[t[1]] or let(f'recast {ix(x)} {ids[t[1]]}', n[1])
            elif q == 'none': tag(let('int 0'), 0, ['i', part(t[1])], n[1])
            elif q == 'chan': x = let(f'int {r[1]}'); let(f'chan {core_ty(STRUCTS[t[1]][0][1], True)} {ix(x)}', n[1])
            elif q == 'send':
                x = given(r[3]); h = let(f'send long {core_ty(type_at(r[1], r[2])[1])} {pl(r[1], r[2])} {x}', f' {len(env)}sent'); o.append('decl i'); env.append(n[1]); e = h + 'e'
                o.append(f"when {ix(h)} " + ' '.join(sub([e], lambda: o.append(f'assign {ix(n[1])} {ix(let(f"int {v}"))}')) for v in (1, 0)))
            elif q == 'inside': let(f"borrow 0 {core_ty(t[1], True)} {ix(r[1][1])} {core_path(real(now.types[r[1][1]], (('*',) if r[1][0] == 'd' else ()) + tuple(r[2])) + ('i',))}", n[1])
            elif q == 'mswap': p = pl(r[1], r[2]); x = given(r[3]); let(f'lock {p}', n[1]); o.append(f'unlock {p} {x}')
            elif q == 'take' and r[1][0] == 'v' and not r[2]:   # the variable has no pointers any more
                let(f'move {ix(r[1][1])}', n[1]); y = tag(let('int 0'), 0, ['i', part(t[1])], f' {len(env)}'); o.append(f'assign {ix(r[1][1])} {ix(y)}')
            elif q == 'swap' and r[1][0] == 'v' and not r[2]:   # the variable only has the new pointers
                let(f'move {ix(r[1][1])}', n[1]); o.append(f'assign {ix(r[1][1])} {ix(r[3])}')
            elif q == 'swap': o.append(f'swap {pl(r[1], r[2])} {ix(r[3])}'); env.append(n[1])
            elif q == 'shared' and t[0] == 'z': ranged(ix(r[1]) + ' 1 *', own(t[1]), '&', None, n[1])
            elif q == 'range': ranged(pl(r[1], r[2]), type_at(*r[1:3]), *r[3:], n[1])
            elif q == 'slice': sliced(n[1], t[1], pl(r[1], r[2]), type_at(*r[1:3]), *r[3:])
            elif q == 'copied': copied(n[1], t, pl(r[1], r[2]))
            elif q == 'item' and type_at(r[3], r[4])[0] == 'z': x = let(f'item 0 {core_ty(t, True)} {pl(r[3], r[4])} {ix(r[5])}'); let(f'copy {ix(x)} 1 *', n[1])
            elif q == 'part': y = let('int 0'); o.append(f"swap {pl(('v', r[1]), r[2])} {ix(y)}"); env.append(n[1])
            elif q == 'cut': cut(n[1], t[1], pl(r[1], r[2]), r[3])
            elif q == 'new' and t[0] == 'k': let('new ' + entry(t), n[1])
            elif q == 'list':
                let('new ' + core_ty(t[1], True), n[1])
                for x in r[1]: o.append(f'push {ix(n[1])} 0 {ix(x)}')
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
                     'move': lambda: f'move {ix(r[1])}', 'shared': lambda: f'borrow 0 {core_ty(t[1], True)} {ix(r[1])} 1 *', 'lend': lambda: f'borrow 1 {core_ty(t[1], True)} {ix(r[1])} 1 *', 'clone': lambda: f'clone {pl(r[1], r[2])}',
                     'borrow': lambda: f'borrow {r[1]} {core_ty(r[2], True)} {pl(r[3], r[4])}', 'item': lambda: f'item {r[1]} {core_ty(r[2], True)} {pl(r[3], r[4])} {ix(r[5])}',
                     'len': lambda: f'len {pl(r[1], r[2])}', 'pair': lambda: f'pair {ix(r[1])} {ix(r[2])}',
                     'take': lambda: f'take {part(t[1])} {pl(r[1], r[2])}',
                     'sync': lambda: f"{'shared' if t[0] == 'h' else 'cell'} {core_ty(t[1], True)} {given(r[1])}", 'share': lambda: f'share {pl(r[1], r[2])}', 'waitall': lambda: 'waitall limit',
                     'ended': lambda: f'ended {pl(r[1], r[2])}', 'recv': lambda: f'recv {r[1]} {core_ty(t[1])} {pl(r[2], r[3])}'}[q](), n[1])
        elif k == 'say': pass
        elif k == 'spawn': xs = [*map(given, n[3])]; o.append(f"spawn {ids[n[2].name]} {len(xs)} {' '.join(xs)}")
        elif k == 'locked':   # the function gets a `&mut` to the value, while the mutex is locked
            if n[1]: now.types[n[1]] = n[2].ret; o.append('decl ' + core_ty(n[2].ret)); env.append(n[1])
            def go():
                u = data(n[2].params[0][1]); p = pl(n[3], n[4]); x = let(f'lock {p}'); y = let(f'borrow 1 {core_ty(u, True)} {ix(x)} 0')
                run(n[2], [y]); env.append(f' {len(env)}'); z = env[-1]; o.append(f'unlock {p} {ix(x)}'); n[1] and o.append(f'assign {ix(n[1])} {ix(z)}')
            o.append('block ' + sub([], go))
        elif k in INSIDE:
            x = n[1]; t = I if k == 'both' else n[2]; to_ = None
            if x: now.types[x] = t; o.append('decl ' + core_ty(t)); env.append(x); to_ = len(env) - 1
            into = lambda b2: core(self_last(b2 if x else unused(b2)), ids, env, at, to_, start, end_)
            if k == 'in': o.append('block ' + into(n[3]))
            if k == 'match': arms(*n[3:7], n[7:], lambda b2: o.append('block ' + into(b2)), stays(n[4], ENUMS[n[5][1]], [[x] for x in enumerate(n[6])], n[7:], n) if n[3][0] == 'own' else {})
            if k == 'pick': o.append(f'if {ix(n[3])} {into(n[4])} {into(n[5])}')
            if k == 'both': l = [into(n[4]), sub([], lambda: (o.append(f"assign {ix(x)} {ix(let(f'int {int(n[2] == chr(124) * 2)}'))}"), turn(start, end_)))]; o.append(f"if {ix(n[3])} {' '.join(l if n[2] == '&&' else l[::-1])}")
            if k == 'or':
                y = dup(ix(n[3]) + ' 0', opt(t)) if copies(t) else n[3]; h = f' {len(env)}'
                if not copies(t) and n[3] in strings(n[4]): still(n[3], t, lambda: o.append('block ' + into(n[4])), lambda h: (x and o.append(f'assign {ix(x)} ' + ix(let(f'unbox {ix(h)}') if t in BOXED else h)), turn(start, end_)))
                else: o.append(f"when {ix(y)} {sub([h], lambda: o.append('block ' + into(n[4])))} {sub([h], lambda: (x and o.append(f'assign {ix(x)} ' + ix(let(f'unbox {ix(h)}') if t in BOXED else h)), turn(start, end_)))}")
        elif k == 'put': p = let(f'item 1 {core_ty(n[1], True)} {pl(n[2], n[3])} {ix(n[4])}'); o.append(f'store {ix(p)} 1 * {ix(n[5])}')
        elif k == 'bare': o.append('block ' + core(n[1], ids, env, at, None, start, end_))
        elif k == 'call': run(n[2], n[3]); env.append(n[1] or ' '); now.types[n[1]] = n[2].ret
        elif k == 'fcall':
            _, x, f, args, how, err, b2 = n; h = f' {len(env)}'; now.types |= {x: f.ret, err: f.err}
            if f.lib: x_ = given(args[1]); o.append(f"let send {'no' if f.name == 'try_send' else 'limit'} {core_ty(f.err)} {ix(args[0])} 1 * {x_}")
            else: run(f, args)
            env.append(h); e = h + 'e'
            if x: o.append('decl ' + core_ty(f.ret)); env.append(x)
            def failed():
                if how == 'try': finish('fail', e)
                else: let(f'unbox {ix(e)}' if f.err in BOXED else f'move {ix(e)}', err); body(b2)
            def worked():
                if x: o.append(f'assign {ix(x)} ' + ix(let(f'unbox {ix(e)}') if f.ret in BOXED else e))
                turn(start, end_)
            o.append(f"when {ix(h)} {' '.join(sub([e], go) for go in ((worked, failed) if f.lib else (failed, worked)))}")   # `send` gives what it couldn't send
        elif k == 'pop':
            now.types[n[1]] = n[2]; c = let(f'len {pl(n[3], n[4])}'); o.append(f'if {ix(c)} {sub([], lambda: turn(start, end_))} {core(n[5], ids, env, at, None, start, end_)}'); let(f'pop {pl(n[3], n[4])}', n[1])
        elif k in ('ret', 'fail'):
            if fn and fn.err:
                finish(k, held(n[1] or let('int 0'), (fn.err if k == 'fail' else fn.ret) or I))
            else:
                if n[1]: o.append(f"assign {ix('')} {ix(n[1])}")
                turn(start, ways.get('ret')); o.append(f'exit {depth - 1}')
        elif k == 'break': turn(start, ways['break']); o.append(f'exit {depth - loop}')
        elif k == 'continue': turn(start, ways['continue']); o.append(f'exit {depth - loop - 1}')
        elif k == 'assign': o.append(f'assign {ix(n[1])} {ix(n[2])}')
        elif k == 'set': set_key(n[1], pl(n[2], n[3]), n[4], n[5], first)
        elif k == 'store' and n[1][0] == 'v' and any(x == n[1][1] and f and f[:len(n[2])] == tuple(n[2]) for x, f in fields):   # this field, or a field in it, was gone. What is there has another type
            o.append('block ' + sub([], lambda: (o.append(f'swap {pl(n[1], n[2])} {ix(n[3])}'), env.append(f' {len(env)}'))))
        elif k in ('store', 'push'): o.append(f'{k} {pl(n[1], n[2])} {ix(n[3])}')
        elif k == 'change': o.append('block ' + sub([], lambda: change(*n[1:])))
        elif k == 'for': now.types[n[2]] = n[3]; turn(fields, start); o.append('block ' + sub([], lambda: each(*n[1:])))
        elif k == 'block': o.append('block ' + core(n[1], ids, env, at, None, start, end_))
        elif k == 'if': o.append(f'if {ix(n[1])} {core(n[2], ids, env, at, None, start, end_)} {core(n[3], ids, env, at, None, start, end_)}')
        elif k == 'while':
            turn(fields, start); inner = core(n[2], ids, env, (fn, depth + 2, depth + 1, {**ways, 'break': end_, 'continue': start}), None, start, start)
            o.append(ending(f'while {ix(n[1])} scope {inner}'))
        elif k == 'unwrap':
            _, m, x, t, y, w, b2, b3 = n; u = t[1]; now.types[y] = w; other = lambda: sub([f' {len(env)}'], lambda: body(b3))
            if m == 'own' and not copies(u) and x in strings(b3): still(x, u, lambda: body(b3), lambda h: (let(f'{"unbox" if u in BOXED else "move"} {ix(h)}', y), body(b2)))
            elif m == 'own' or copies(u):
                if m != 'own' or copies(u): x = dup(pl(*x) if m != 'own' else ix(x) + ' 0', t)
                h = f' {len(env)}'
                go = lambda: (let(f'unbox {ix(h)}', y) if u in BOXED else None, body(b2))
                o.append(f"when {ix(x)} {other()} {sub([h if u in BOXED else y], go)}")
            else:
                h = f' {len(env)}'
                go = lambda: (look(m, h, (), u, True, y), body(b2))
                o.append(f'peek {m} i {part(u)} {pl(*x)} {other()} {sub([h], go)}')
        elif k == 'when': arms(*n[1:5], n[5:], body, stays(n[2], ENUMS[n[3][1]], [[(i, ys) for i, _, ys in one] for one, _ in written(n)], n[5:], n) if n[1][0] == 'own' else {})
        fields = then
    if to is not None and not gone:
        if not b or maker(b[-1]) != env[to]: raise Unknown(env[to])
        o.append(f'assign {to} {ix(b[-1][1])}')
    text = ' '.join('; ' + x for x in o) + ' skip'
    if end is None or fields is None: return text
    o.clear(); del env[size:]; turn(fields, end)   # what was made in this block closes before that, and may still use the field
    return f"; block {text} {' '.join('; ' + x for x in o)} skip" if o else text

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
    elif t[0] in 'cn': return [('let', name + 'c', ends(t[1]), ('chan', 1)), ('let', name, t, ('part', name + 'c', (int(t[0] == 'n'),)))]
    elif two_ends(t): r = ('chan', 1)
    elif t[0] in 'hx': a = simple(t[1], name + 'a'); return a and a + [('let', name, t, ('sync', name + 'a'))]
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
def ease(n, x, rnd):
    """The compiler refuses a statement with others inside it. Gives one of those to remove, or the one that uses `x`, or all of it."""
    if x: return next((m for m in [*nodes(ends_in_all(n))][::-1] if x in strings([y for y in m[1:] if m[0] == 'call' or not isinstance(y, list)]) and m[1] != x), n)
    q = [m for m in nodes(ends_in_all(n)) if not maker(m) and m[0] not in ('ret', 'fail', 'break', 'continue')]
    q = [m for m in q if m != n[3][-1:][0]] if n[0] == 'in' and n[3] else q
    return rnd.choice(q) if q and rnd.random() < .8 else n
def ends_in_all(n): return [m for b in ends_in(n) for m in b]
def repair(prog, errors, k):
    """Remove or change what the compiler refuses. `errors` has the messages and the statements they are about."""
    gone = []; new = []
    for e, n in errors:
        if listed(prog, e, k) or right_type(prog, e, n): continue
        v = re.match('cannot find variable `([^`]*)`', e)
        if not isinstance(n, Fn) and n[0] in INSIDE: n = ease(n, v and v[1], random.Random(f'{e} {k}'))
        a = not isinstance(n, Fn) and n[0] in ('call', 'fcall') and v and v[1] in n[3] and argument(n[2].params[n[3].index(v[1])][1], v[1])
        if a: new.append((n, a))
        elif e.startswith('cannot send ') and not isinstance(n, Fn) and n[0] == 'let': gone += users(prog.bodies(), n)   # a variable of this type can't get another value either
        elif isinstance(n, Fn) or n[0] != 'out': gone.append(n)
        elif n[1].tries < 4 and n[1].ret[0] != 'f': redo(n[1])
        else: gone.append(n[1])
    return mend(prog.map(lambda b: drop(before(b, new), gone), [f for f in gone if isinstance(f, Fn)]), 100 * k)
def again(b):
    """A copy of these statements."""
    return [tuple((list(x) if n[0] == 'call' else again(x)) if isinstance(x, list) else x for x in n) for n in b]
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

def strings(x): return {x} if isinstance(x, str) else set().union(*map(strings, x)) if isinstance(x, (tuple, list)) else set()
def users(bodies, n):
    """A statement, and every statement that can't stay without it, because it uses the variable."""
    all_ = [m for b in bodies for m in nodes(b)]; gone = [n]; names = set()
    while True:
        more = {m[1] for m in gone if m[0] in ('let', 'pop', 'call', 'fcall', 'locked', *INSIDE) and isinstance(m[1], str)} - names
        if not more: return gone
        names |= more; gone += [m for m in all_ if m not in gone and strings([x for x in m[1:] if m[0] == 'call' or not isinstance(x, list)]) & more]
def shrink(kraken, lean, f, ast, want, end):
    """Remove statements while the two checkers still disagree in the same way, until the time `end`."""
    def same(x):
        a, k = x
        if time.time() > end: return False
        try: l = prove(lean, [a])[0].split(' ')
        except (Unknown, KeyError): return False
        if l[:len(want)] != want: return False
        part = f'{f[:-3]}_part{k}.kr'; open(part, 'w').write(Kr(a).text()[0])
        try: return subprocess.run([kraken, 'check', part], capture_output=True, timeout=20).returncode == 0
        except subprocess.TimeoutExpired: return False
        finally: os.remove(part)
    def change(how, n):
        if how == 'fn': return ast.map(lambda b: b, [g for g in [*ast.fns, *ast.close.values()] if g.name == n.name])
        if how == 'open': return ast.map(lambda b: unwrap(b, n))
        gone = [n] if how == 'drop' else [m for x in n for m in users(ast.bodies(), x)]; return ast.map(lambda b: drop(b, gone))
    size = lambda a: len(Kr(a).lines); most = 64; before = 0
    while (most > 1 or size(ast) != before) and time.time() < end:   # first many statements at once, then one at a time
        before = size(ast); all_ = [n for b in ast.bodies()[::-1] for n in list(nodes(b))[::-1] if n[0] != 'say']; most = max(1, most // 2)
        tries = [('fn', g) for g in [*ast.fns, *ast.close.values()]] + [('users', all_[i:i + most]) for i in range(0, len(all_), most)]
        if most == 1: tries += [x for n in all_ for x in [('drop', n)] + [('open', n)] * (n[0] in ('block', 'if', 'while', 'for', 'when', 'unwrap', 'test', 'loop', *INSIDE))]
        for i in range(0, len(tries), 4):
            if time.time() > end: break
            old = size(ast); q = [a for a in (change(*x) for x in tries[i:i + 4]) if size(a) < old]
            with cf.ThreadPoolExecutor(JOBS) as ex: q = [a for a, ok in zip(q, ex.map(same, zip(q, range(4)))) if ok]
            if q: ast = min(q, key=size)
    ast.use(); open(f, 'w').write(Kr(ast).text()[0])
    return ast

def accepted(kraken, f, sd, close, short, why=None, moving=False):
    """A random program, trimmed until the compiler accepts it, or a string that says what went wrong. It is in the file `f`."""
    ast = Gen.whole(sd, close, moving); (shorten if short else one_way)(ast, random.Random(sd + 1)); methods(ast, random.Random(sd + 2)); narrow(ast, random.Random(sd + 4))
    rnd = random.Random(sd + 5)
    if rnd.random() < .5: by_value(ast, rnd)
    if close: unkept(ast, random.Random(sd + 3))
    for k in range(90):
        source = Kr(ast); text, base = source.text(); open(f, 'w').write(text)
        try: c = subprocess.run([kraken, 'check', f], capture_output=True, text=True, timeout=20)
        except subprocess.TimeoutExpired: return f'SLOW: checking {f} took over 20 seconds'
        if c.returncode == 0: return ast
        if c.returncode != 1 or 'panicked' in c.stderr: return 'CRASH ' + c.stderr[:300]
        errors = [(e, source.at.get(int(x) - base)) for e, x in messages(c.stderr)]
        if why is not None:
            for e, _ in errors: why[re.sub(r'`[^`]*`', '`_`', e).split(' (')[0]] += 1
        if not errors or not all(n for _, n in errors): return 'STUCK ' + c.stderr[:300]
        ast = repair(ast, errors, k)
    return 'STUCK after 90 tries'

def stores_more(h, f):
    """The type `h` lets a function store something in a parameter that `f` doesn't, or two parameters can store from each other.
    The proven checker is stricter then: it assumes that all of it could be there from the start."""
    old = says(f); had = lambda n, x: any(whole(y)[0] == whole(x)[0] and whole(x)[1][:len(whole(y)[1])] == whole(y)[1] for y in old[n])
    return any(n in {whole(x)[0] for x in reach(h, n)} or not all(had(n, x) for x in h.lists[n]) for n, _ in f.params)
FORMS = 'more', 'self', 'all', 'own'
def as_impls(kraken, file, text, ts):
    """The same pairs, but the type is the signature in a trait, and the function stands in an `impl`: with a `self` that nobody uses (of a
    plain type, or of one with a type parameter), or with the first parameter as `self`, if that is a struct. Or it is a method of the type
    itself, and the `impl` is empty. Gives the pairs that the compiler accepts, or what went wrong.
    A method without a `from` list for its result means `self`, and a trait knows no fields of `self`. So such signatures are left out."""
    lines = text[:text.index('\nfn main() {')].split('\n') + ['struct Zp {}', 'struct Zg[Tz] { v: Tz }']; at = {}; every = set(); start = len(lines)
    for i, h in enumerate(ts):
        for form in FORMS:
            f = h.of; names = [n for n, _ in f.params]; args = names; sig = lambda g: fn_type(g)[3:]
            if form != 'self': ty = {'more': 'Zp', 'all': 'Zg[Tz]', 'own': f'Zo{i}'}[form]; sig = lambda g: '(&self' + ', ' * bool(names) + fn_type(g)[3:]
            elif names and (m := re.fullmatch(r'(&mut |&)?([A-Z]\w*)', kr(f.params[0][1]))) and f'struct {m[2]} {{' in text:
                ty = m[2]; args = ['self', *names[1:]]; sig = lambda g: re.sub(rf'\b{names[0]}\b', 'self', fn_type(g)[2:].replace(f'{names[0]}: {m[0]}', (m[1] or '') + 'self', 1))
            else: continue
            if 'self.' in sig(h) or any(t and pointers(t) and not g.lists[k] for g in (f, h) for k, t in (('return', f.ret), ('fail', f.err))): continue
            call = f'{f.name}({", ".join(args)})'; body = ('return ' if f.ret else '') + ('try ' if f.err else '') + call; k = (i, form); every.add(k)
            fn = f'fn m{sig(f)} {{ {body} }}'; lines += [f'trait Z{form}{i} {{ fn m{sig(h)} }}', f'struct {ty} {{ {fn} }}' if form == 'own' else '', f'impl Z{form}{i} for {ty} {{ {"" if form == "own" else fn} }}']
            at |= {len(lines) - j: k for j in range(3)}
    open(file, 'w').write('\n'.join([*lines, 'fn main() {', '}', '']))
    try: c = subprocess.run([kraken, 'check', file], capture_output=True, text=True, timeout=20)
    except subprocess.TimeoutExpired: return f'CRASH the checker gave no answer in 20 s for {file}'
    errors = list(messages(c.stderr))
    if c.returncode not in (0, 1) or 'panicked' in c.stderr or bool(errors) != bool(c.returncode): return f'CRASH {c.stderr[:300]}'
    errors = [(e, x) for e, x in errors if int(x) > start]
    if odd := [e for e, x in errors if int(x) not in at]: return f'STUCK {odd[0]} in {file}'
    every -= {at[int(x)] for e, x in errors if "doesn't fit the trait" not in e}   # wrong by itself, so there is nothing to compare
    return every, every - {at[int(x)] for _, x in errors}
def pairs(kraken, lean, out, seed):
    """Random functions, and random types for each of them. Which types does a function fit in? Gives the function, the type, both
    answers for each pair, and if a stricter answer from the proof has a known cause. A function only calls itself here, so that its body is right for any signature."""
    rnd = random.Random(seed); now.closers = now.generic = (); fs = []; ts = []
    for k in range(5):
        f = Gen.function(rnd, k, [], seed % 4 != 0, seed % 3 != 0, seed % 5 in (1, 2)); args = [n for n, _ in f.params]; r = 'r' if f.ret else None; f.out = r
        f.body = [('fcall', r, f, tuple(args), 'try', 'e', []) if f.err else ('call', r, f, args)]; fs.append(f)
    prog = Prog(fs, []); (shorten if seed % 2 else one_way)(prog, rnd)
    for f in fs: f.lists = f.lists or says(f)
    narrow(prog, rnd, .8)
    for f in fs:   # a new pointer into data that values are moved out of
        for k, t in ('return', f.ret), ('fail', f.err):
            q = [x for n, _ in f.params if t and taken(f, k, t, n) for x in a_field(f, n, wants(k, t)) if not taken(f, k, t, x)]
            if q and rnd.random() < .5: f.lists[k] = [rnd.choice(q)]
    for f in fs:
        for _ in range(5): h = FnType(f'T{len(ts)}', f, None); h.lists = other_lists(f, rnd, 6, .1); h.of = f; ts.append(h)
    if '-i' in sys.argv:
        for g in fs + ts: g.lists = {k: returns(g, dict(g.params, **{'return': g.ret, 'fail': g.err})[k]) if l is None and {'return': g.ret, 'fail': g.err}.get(k) else l for k, l in g.lists.items()}
    prog.main = [('let', 'g' + h.name, ('f', h.name), ('fn', h.of.name)) for h in ts]; prog.types = tuple(ts); prog.use()
    source = Kr(prog); text, base = source.text(); file = f'{out}/pairs{seed}.kr'; open(file, 'w').write(text)
    try: c = subprocess.run([kraken, 'check', file], capture_output=True, text=True, timeout=20)
    except subprocess.TimeoutExpired: return [f'{seed} CRASH the checker gave no answer in 20 s for {file}']
    if c.returncode not in (0, 1) or 'panicked' in c.stderr: return [f'{seed} CRASH {c.stderr[:300]}']
    errors = [(e, source.at.get(int(x) - base)) for e, x in messages(c.stderr)]
    if bool(errors) != bool(c.returncode) or not all(n for _, n in errors): return [f'{seed} STUCK {c.stderr[:300]}']
    bad = {n.name for _, n in errors if isinstance(n, Fn)} | {n[2].name for _, n in errors if not isinstance(n, Fn) and n[0] in ('call', 'fcall')}
    no = {n[1]: e for e, n in errors if not isinstance(n, Fn) and n[0] == 'let'}; ts = [h for h in ts if h.of.name not in bad]
    odd = [f'{seed} STUCK {e}' for e in no.values() if not e.startswith('type mismatch: expected `fn(') and "as a function value" not in e]
    if odd: return odd
    if '-i' in sys.argv:
        got = as_impls(kraken, f'{out}/impls{seed}.kr', text, ts)
        if isinstance(got, str): return [f'{seed} {got}']
        return [(seed, f'{h.of.name} ({form})', fn_type(h.of), fn_type(h), (i, form) in got[1], 'g' + h.name not in no, False) for i, h in enumerate(ts) for form in FORMS if (i, form) in got[0]]
    now.ids = {}; ok = set()
    for how in (True, True), (False, True):   # the other ways to write a signature take `from p.a` for all of `p`
        line = lambda h: ' '.join([str(len(NAMES)), *map(core_ty, NAMES), '1 0 1', str(len(NAMES)), *'0' * len(NAMES), '2', *(signature(f, *how) + ' stop' for f in (h.of, h)), 'skip'])
        res = subprocess.run([lean], input=''.join(line(h) + '\n' for h in ts), capture_output=True, text=True).stdout.split('\n')
        if any(l.split(' ')[0] not in ('accept', 'reject') for l in res[:len(ts)]): return [f'{seed} UNREADABLE']
        ok |= {h.name for h, l in zip(ts, res) if l.startswith('accept')}
    return [(seed, h.of.name, fn_type(h.of), fn_type(h), 'g' + h.name not in no, h.name in ok, stores_more(h, h.of)) for h in ts]

def main():
    global TASKS; TASKS = True
    kraken, lean, out = map(os.path.abspath, sys.argv[1:4]); seed, count = int(sys.argv[4]), int(sys.argv[5])
    os.makedirs(out, exist_ok=True)
    if '-t' in sys.argv:
        with cf.ThreadPoolExecutor(JOBS) as ex: rs = [x for l in ex.map(lambda sd: pairs(kraken, lean, out, sd), range(seed, seed + count)) for x in l]
        for x in rs:
            if isinstance(x, str): print(x)
            elif '-i' in sys.argv and x[4] != x[5]: print(*x[:2], 'fits the trait, but not the type' if x[4] else 'fits the type, but not the trait', '\n  function', x[2], '\n  type    ', x[3])
            elif x[4] and not x[5] and not x[6] or '-v' in sys.argv and x[4] != x[5]: print(*x[:2], 'compiler says yes, the proof says no' if x[4] else 'compiler says no, the proof says yes', '\n  function', x[2], '\n  type    ', x[3])
        n = Counter(x[4:6] if x[4] == x[5] or not x[4] or not x[6] else 'known' for x in rs if isinstance(x, tuple))
        if '-i' in sys.argv: return print(f'{sum(n.values())} pairs of an `impl` and a trait: {n[True, True]} fit, {n[False, False]} do not, and {n[True, False] + n[False, True]} have another answer than a function type')
        return print(f'{sum(n.values())} pairs of a function and a type: both say yes {n[True, True]}, both say no {n[False, False]}, only the compiler says yes {n[True, False]} and {n['known']} more with a known cause, only the proof says yes {n[False, True]}')
    why = Counter()
    def make(sd): return sd, accepted(kraken, f'{out}/{sd}.kr', sd, sd % 2 == 0, '-f' in sys.argv, why, '-m' in sys.argv)
    with cf.ThreadPoolExecutor(JOBS) as ex: rs = list(ex.map(make, range(seed, seed + count)))
    good = [(sd, a) for sd, a in rs if isinstance(a, Prog)]
    for sd, a in rs:
        if isinstance(a, str): print(sd, a)
    res = prove(lean, [a for _, a in good]); tally = Counter()
    for (sd, a), l in zip(good, res):
        w = l.split(' ', 2); tally[' '.join(w[:2])] += 1
        if w[0] == 'accept' and w[1] in ('clean', 'stop', 'waits'): os.remove(f'{out}/{sd}.kr')
        else: print(sd, l)
    if '-s' in sys.argv:
        bad = [(sd, a, l.split(' ')) for (sd, a), l in zip(good, res) if not l.startswith('accept') or l.split(' ')[1] in ('fault', 'leak')]
        end = time.time() + 20
        with cf.ThreadPoolExecutor(JOBS) as ex:
            for sd, a, l in ex.map(lambda b: (b[0], shrink(kraken, lean, f'{out}/{b[0]}.kr', b[1], b[2][:1] if b[2][1] not in ('fault', 'leak') else b[2][:2], end), b[2]), bad):
                print(f'\n--- {sd} {" ".join(l[:2])}'); print('\n'.join(Kr(a).lines))
    calls = [n for _, a in good for b in a.bodies() for n in nodes(b) if n[0] in ('call', 'fcall')]
    print(sum(len(a.fns) for _, a in good), 'functions,', len(calls), 'calls,', sum(n[2].method for n in calls), 'of them to methods')
    print(len(good), 'programs that the real compiler accepts;', sum(len(core_prog(a).split(';')) for _, a in good) // max(1, len(good)), 'statements each')
    picks = [n for _, a in good for b in a.bodies() for n in nodes(b) if n[0] == 'pick' and leads(n[2])]; mixed = [n for n in picks if any(m[0] == 'let' and m[3][0] == 'shared' for b in n[4:] for m in nodes(b))]
    print(len(picks), 'choices between two values with pointers,', len(mixed), 'of them between a `&mut` and a `&`' + '. TOO FEW: compilers that are wrong there look right' * (len(good) >= 50 and not mixed and '-m' not in sys.argv))
    shares = [n for _, a in good for b in a.bodies() for n in nodes(b) if n[0] in ('spawn', 'locked') or n[0] == 'let' and n[3][0] in ('send', 'recv', 'inside', 'mswap', 'share')]
    print(sum(n[0] == 'spawn' for n in shares), 'new tasks,', len(shares), 'uses of a channel, a mutex or a Shared')
    print('proven checker:', dict(tally))
    if '-v' in sys.argv:
        for e, n in why.most_common(40): print(n, e)
main()
