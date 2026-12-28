#!/usr/bin/env python3
"""Like compare.py, but the structs are made at random too: compare.py only has a fixed table of them.

    python3 structs.py <kraken> <compare> <output folder> <seed> <count>

Each of `count` tables has its own types, and 30 programs use them. A struct holds a `&mut` to something with a list of `&[int]`, and
a pointer to something with an `[int]`. Up to three layers lie around that `[int]`: a `&mut`, a list or a struct. A function gets the
struct, alone or in something else, and stores a pointer to the `[int]` in the list. Then the program changes the `[int]` or a layer
around it, and reads the list. The compiler has to refuse that, so it is trimmed like the programs of compare.py until it is accepted.
The proven checker then has to accept it too. This is the shape of the holes that were found on 2026-12-28.

It ends with 1 if a program differs, or if fewer than one in twenty stores the pointer and still has the change or the reading.

Options: -m also puts a `&mut` in front of the list, -s prints the first program that differs, -v counts the compiler's error messages."""
import collections, concurrent.futures as cf, os, random, sys
OPTIONS = {a for a in sys.argv[1:] if a[:1] == '-'}; KRAKEN, LEAN, OUT = map(os.path.abspath, sys.argv[1:4]); SEED, COUNT = int(sys.argv[4]), int(sys.argv[5]); EACH = 30
HERE = os.path.dirname(os.path.abspath(__file__)); ARGV, sys.argv = sys.argv, ['compare.py']   # it reads its own options when it is loaded
c = {'__name__': 'compare'}; exec(compile(open(os.path.join(HERE, 'compare.py')).read().rsplit('\nmain()', 1)[0], 'compare.py', 'exec'), c)
I, L, RL, LR, own, ref, mut, STRUCTS, Gen, Fn = (c[x] for x in ('I', 'L', 'RL', 'LR', 'own', 'ref', 'mut', 'STRUCTS', 'Gen', 'Fn')); FIXED = dict(STRUCTS)
sys.argv = ARGV


class Shape:
    """Types around each other, from the outside in: 'm' is a `&mut`, 'o' is a list, 0 and 1 are the field of a struct that leads on. `types[i]` is the type before layer i."""
    def __init__(s, r, name, layers, inner):
        s.layers, s.types = layers, [inner]
        for i, x in reversed(list(enumerate(layers))):
            t = s.types[0]
            if x == 'm': t = mut(t)
            elif x == 'o': t = own(t)
            else: n = f'{name}{i}'; f = r.choice([I, I, L]); STRUCTS[n] = (t, f) if x == 0 else (f, t); t = ('p', n)
            s.types.insert(0, t)


# `sink` leads to the list, `spine` to the `[int]`, and `start` is the layer that the pointer in the struct `two` points at. `kind` is `ref` or `mut` for this pointer.
# `home` has the outside of both, and `wrap` lies around the struct when the function gets it.
Table = collections.namedtuple('Table', 'sink spine start two order kind home wrap')


def table(r):
    """New structs. They replace those of the table before."""
    STRUCTS.clear(); STRUCTS.update(FIXED); some = lambda most, of: [r.choice(of) for _ in range(r.randint(0, most))]
    sink = Shape(r, 'Ra', some(1, [0, 1] + ['m'] * ('-m' in OPTIONS)), LR)
    while True:
        layers = some(3, ['m', 'm', 0, 1, 'o']); spine = Shape(r, 'Rb', layers, L)
        if 'm' in layers or r.random() < 0.2: break
    start = r.randint(0, len(layers)); kind = r.choice([ref, ref, mut]); order = r.random() < 0.7; pair = mut(sink.types[0]), kind(spine.types[start])
    STRUCTS['Two'] = pair if order else pair[::-1]; STRUCTS['Home'] = sink.types[0], spine.types[0]
    # A `&mut` behind a `&` can't be used, so only these can lie around a struct with a `&mut` in it.
    around = [[], ['m'], ['m'], ['o'], ['m', 'o'], [0], ['m', 1]] if kind is ref else [[], [], [0], [1]]
    return Table(sink, spine, start, ('p', 'Two'), order, kind, ('p', 'Home'), Shape(r, 'Rw', r.choice(around), ('p', 'Two')))


def walk(x, place, path, t, layers, change):
    """From a place of the type `t` through these layers. Gives the statements, the place, the path in it, and its type."""
    s = []
    for layer in layers:
        if layer == 'm': path += ('*',); change = change and t[0] == 'm'; t = t[1]
        elif layer == 'o':
            a, i = x.let(I, ('int', 0)); b, n = x.let((mut if change else ref)(t[1]), ('item', int(change), t[1], place, path, i)); s += a + b; place, path, t = ('d', n), (), t[1]
        else: path += (layer,); t = STRUCTS[t[1]][layer]
    return s, place, path, t


def build(x, t):
    """A new value. What a pointer in it leads to gets a variable of its own."""
    if t == I: return x.let(I, ('int', x.r.choice([1, 2])))
    if t == LR: return x.let(LR, ('new', RL), True)
    if t[0] == 'o': a, i = build(x, t[1]); b, n = x.let(t, ('new', t[1]), True); return a + b + [('push', ('v', n), (), i)], n
    if t[0] in 'mr': a, i = build(x, t[1]); b, n = x.let(t, ('borrow', int(t[0] == 'm'), t[1], ('v', i), ()), True); return a + b, n
    fields = [build(x, u) for u in STRUCTS[t[1]]]; b, n = x.let(t, ('pair', *(n for _, n in fields)), True); return fields[0][0] + fields[1][0] + b, n


def program(T, seed):
    """A program with the structs of the table `T`."""
    r = random.Random(seed); now = c['now']; now.closers = now.generic = (); now.tasks = now.leaky = False; fns = []; a, b = (0, 1) if T.order else (1, 0)

    def function(params, ret):
        f = Fn(f'f{len(fns)}', [], ret); f.params = [(f'{f.name}_p{i}', t) for i, t in enumerate(params)]; x = Gen(r, fns, f'{f.name}_v', f, True, False, False, {}); x.scopes[0] += f.params; fns.append(f); return f, x

    # The function that stores the pointer.
    store, x = function([T.wrap.types[0]], None); place, s = ('v', store.params[0][0]), []
    if T.wrap.layers[:1] == ['o']: s, n = x.let(T.wrap.types[0], ('move', store.params[0][0]), True); place = ('v', n)
    more, place, path, _ = walk(x, place, (), T.wrap.types[0], T.wrap.layers, True); s += more; at = T.spine.types[T.start]
    if T.kind is ref: more, n = x.let(ref(at), ('copy', place, path + (b,))); s += more; data, way = ('d', n), ()   # a copy of the `&` leads to the data itself, and not to the struct
    else: data, way = place, path + (b, '*')
    more, data, way, _ = walk(x, data, way, at, T.spine.layers[T.start:], False); s += more; more, kept = x.let(RL, ('borrow', 0, L, data, way)); s += more
    more, place, path, _ = walk(x, place, path + (a, '*'), T.sink.types[0], T.sink.layers, True); store.body = s + more + [('push', place, path, kept)]

    # Another function can make the `&` out of a `&mut`, and one more can make the whole struct.
    view = make = None
    if T.kind is ref and r.random() < 0.5: view, x = function([mut(at)], ref(at)); view.body, view.out = x.let(ref(at), ('borrow', 0, at, ('d', view.params[0][0]), ()))

    def aim(x, one, two):
        """The struct with the two pointers, from the places of the list and of the outermost layer of the `[int]`."""
        s, i = x.let(mut(T.sink.types[0]), ('borrow', 1, T.sink.types[0], *one)); more, place, path, _ = walk(x, *two, T.spine.types[0], T.spine.layers[:T.start], T.kind is mut or view is not None); s += more
        if view: more, z = x.let(mut(at), ('borrow', 1, at, place, path)); y = x.fresh(ref(at)); s += more + [('call', y, view, [z])]
        else: more, y = x.let(T.kind(at), ('borrow', int(T.kind is mut), at, place, path)); s += more
        more, z = x.let(T.two, ('pair', *((i, y) if T.order else (y, i))), True); return s + more, z

    together = r.random() < 0.5
    if together and r.random() < 0.5: make, x = function([mut(T.home)], T.two); home = ('d', make.params[0][0]); make.body, make.out = aim(x, (home, (0,)), (home, (1,)))
    x = Gen(r, fns, muts=True, rich=False, dics=False, close={}); s, i = build(x, T.sink.types[0]); more, j = build(x, T.spine.types[0]); s += more; one, two = (('v', i), ()), (('v', j), ())
    if together: more, h = x.let(T.home, ('pair', i, j), True); s += more; one, two = (('v', h), (0,)), (('v', h), (1,))

    # In a block of its own: the struct, what lies around it, and the call.
    x.scopes.append([])
    if make: block, z = x.let(mut(T.home), ('borrow', 1, T.home, ('v', h), ())); y = x.fresh(T.two); block = block + [('call', y, make, [z])]
    else: block, y = aim(x, one, two)
    for layer, t in reversed(list(zip(T.wrap.layers, T.wrap.types))):
        if layer == 'm': more, y = x.let(t, ('borrow', 1, t[1], ('v', y), ()))
        elif layer == 'o': more, n = x.let(t, ('new', t[1]), True); more = more + [('push', ('v', n), (), y)]; y = n
        else: first, other = build(x, STRUCTS[t[1]][1 - layer]); more, y = x.let(t, ('pair', *((y, other) if layer == 0 else (other, y))), True); more = first + more
        block = block + more
    x.scopes.pop(); s.append(('block', block + [('call', None, store, [y])]))

    # The change: the `[int]` gets a new value, or a layer around it. Then the list is read.
    deep = r.choice([len(T.spine.layers)] * 2 + list(range(len(T.spine.layers) + 1))); more, place, path, t = walk(x, *two, T.spine.types[0], T.spine.layers[:deep], True); new, n = build(x, t); s += new + more + [('store', place, path, n)]
    more, place, path, _ = walk(x, *one, T.sink.types[0], T.sink.layers, False); zero, i = x.let(I, ('int', 0)); item, n = x.let(ref(RL), ('item', 0, RL, place, path, i))
    return c['Prog'](fns, s + more + zero + item + x.let(I, ('len', ('d', n), ('*',)))[0], {}, ())


def one(k):
    """All programs of one table: how the proven checker answered, how many still store the pointer, and what to print."""
    T = table(random.Random(k)); Gen.whole = staticmethod(lambda seed, close=False, short=False: program(T, seed)); why, tally, out, good, stored = collections.Counter(), collections.Counter(), [], [], 0
    for seed in range(k * EACH, (k + 1) * EACH):
        x = c['accepted'](KRAKEN, f'{OUT}/{seed}.kr', seed, False, False, why, False)
        if isinstance(x, str): out.append(f'{seed} {x[:300]}'); tally['no program'] += 1
        else: good.append((seed, x))
    for (seed, x), answer in zip(good, c['prove'](LEAN, [x for _, x in good])):
        # Without the push, the call, the change or the read, nothing can go wrong. The proven checker is stricter there: it already refuses
        # a call that lets data point into itself. Kraken and Rust allow it, and then nothing of that data can be used any more.
        main = list(c['nodes'](x.main)); stores = any(n[0] == 'push' for n in c['nodes'](x.fns[0].body)) and any(n[0] == 'call' and n[2] is x.fns[0] for n in main)
        after = any(n[0] == 'store' for n in main) + any(n[0] == 'let' and n[2] == ref(RL) and n[3][0] == 'item' for n in main); whole = stores and after == 2
        said, end = answer.split(' ')[:2]; stored += stores and after > 0; tally[f'{said} {end}' + ', but nothing can go wrong' * (said != 'accept' and not whole)] += 1
        if end in ('clean', 'stop') and (said == 'accept' or not whole): os.remove(f'{OUT}/{seed}.kr')
        else: out.append(f'{seed} {answer[:200]}' + ('\n' + '\n'.join(c['Kr'](x).lines) if '-s' in OPTIONS else ''))
    return tally, stored, why, out


if __name__ == '__main__':
    os.makedirs(OUT, exist_ok=True)
    with cf.ProcessPoolExecutor(c['JOBS']) as pool: results = list(pool.map(one, range(SEED, SEED + COUNT)))
    tally, why = (sum((x[k] for x in results), collections.Counter()) for k in (0, 2)); stored = sum(x[1] for x in results); differ = [line for x in results for line in x[3]]
    for line in differ[:1] if '-s' in OPTIONS else differ: print(line)
    if '-v' in OPTIONS:
        for e, n in why.most_common(20): print(n, e)
    few = stored * 20 < COUNT * EACH; print(f'{COUNT} tables, {COUNT * EACH} programs; {stored} of them store the pointer, and then change the data or read the pointer. Proven checker: {dict(tally)}' + '. TOO FEW: a compiler that is wrong there looks right' * few)
    sys.exit(1 if differ or few else 0)
