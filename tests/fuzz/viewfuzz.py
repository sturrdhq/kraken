"""Random functions that take a struct with two pointers out of where it is kept, and put one pointer behind the other.

    struct Pair { views: &mut [&[int]], data: &mut [int] }

    fn go(pairs: &mut [Pair]) {
        let p = pairs.pop() else { return }
        p.views.push(p.data)                    // the `&mut [int]` becomes a `&[int]` here, without a word
    }

Nothing in the signature says that. The caller has made the pair from two fields of one value or from two variables, changes the data when
the pair is gone, and reads the views. A choice is made of these parts:
- PAIRS: the types of the two pointers, and how the second one changes its type when it is stored: to a `&`, a `&str`, a slice of a whole
  array or an optional. Some have a third pointer, one is an enum and one is generic.
- STORES: `push`, `insert`, `append`, `=`, a key or a value of a map, a new struct, both sides of a `?`, an `else`.
- MAKES: written out, by a function, or by a method.
- KEEPS: a list, a map, an optional, an enum, a Deque, a struct, or some of these in each other.
- TAKES: with `pop`, `remove`, `take`, `replace`, `if let`, a loop, or as an item that stays there.
- WAYS: what happens to the struct before the store: nothing, two variables, a new struct, a function, or back into the list first.
- CALLS: a function, a function value, a method, a function in between, or no function at all.
- OWNERS: the data of two variables, or two fields of one.

A BTreeMap, a Mutex and a channel refuse such a pair, and in a function that gets the data as a parameter the caller's side is refused too.

Each choice gives a wrong program, which the compiler has to refuse, and a safe one:
- changes: the function changes the data through the second pointer instead of storing it. The compiler accepts about three in four of
  these. For the others, it still takes the two pointers for one that leads to itself.

Usage: viewfuzz.py <kraken> <out> <seed> <count> [-v] [-s], with 40 choices for each of `count`. The options are those of forfuzz.py."""
import re
from forfuzz import main

SHARED = '''import { Deque } from "std/collections"

struct Spot {
    x: int
    name: str

    fn shown(&self) -> &str { return self.name.trim() }
}

struct Slot { v: &[int], o: &[int]? }

struct Nums { a: &mut [&[int]], b: &mut [int] }

struct InSlot { a: &mut Slot, b: &mut [int] }

struct InMap { a: &mut [int: &[int]], b: &mut [int] }

struct Texts { a: &mut [&str], b: &mut str }

struct Keys { a: &mut [&str: int], b: &mut str }

struct Spots { a: &mut [&Spot], b: &mut Spot }

struct Threes { a: &mut [&[int]], b: &mut [int; 3] }

struct Three { a: &mut [&[int]], b: &mut [int], c: &[int] }

struct Bytes { a: &mut [&[u8]], b: &mut str }

struct Spotted { a: &mut [&str], b: &mut Spot }

struct Any[A, B] { a: A, b: B }

enum Has { Both(a: &mut [&[int]], b: &mut [int]), Nothing }

struct In[T] { it: T, n: int }

struct Two[T] { one: T?, two: T? }

struct Bag[T] { items: [T], name: str }

enum Full[T] { Yes(it: T), No }

const NO_NUMS: [int; 1] = [0]

fn none_yet() -> &[int] { return NO_NUMS[..] }

fn yes() -> bool { return true }

fn same[T](x: T) -> T { return x }
'''
# Each with its type, the method of `Store` that makes it, the same written out, the ways to store `B` behind `A`, a change through `B`,
# the change of the data afterwards, and what reads the first pointer.
LISTS = ['A.push(B)', 'A.insert(0, B)', 'A.append([B])', 'A.push(yes() ? B : none_yet())', 'A.push(false ? none_yet() : B)', 'A.push(none else B)', 'let v = Slot(v: B, o: none); A.push(v.v)', 'let l: [&[int]] = [B]; A.append(l)', 'A.push(none_yet()); A[0] = B', 'A.extend(&[B])']
NUMS, DEEP = 'S.nums = []', 'S.deep = []'
PAIRS = {
    'nums': ('Nums', 'nums_of', 'Nums(a: &mut S.lists, b: &mut S.nums)', LISTS, 'B.push(9)', NUMS, 'print(S.lists[0])', 'print(S.nums)'),
    'deep': ('Nums', 'deep_of', 'Nums(a: &mut S.lists, b: &mut S.deep[0])', LISTS, 'B.push(9)', DEEP, 'print(S.lists[0])', 'print(S.deep)'),
    'slot': ('InSlot', 'slot_of', 'InSlot(a: &mut S.slot, b: &mut S.nums)', ['A.v = B', 'A.o = B', '*A = Slot(v: B, o: none)', '*A = Slot(v: none_yet(), o: B)'], 'B.push(9)', NUMS, 'print(S.slot.v, S.slot.o)', 'print(S.nums)'),
    'map': ('InMap', 'map_of', 'InMap(a: &mut S.map, b: &mut S.nums)', ['A[1] = B', 'A[1] = yes() ? B : none_yet()'], 'B.push(9)', NUMS, 'print(S.map[1])', 'print(S.nums)'),
    'text': ('Texts', 'text_of', 'Texts(a: &mut S.texts, b: &mut S.text)', ['A.push(B)', 'A.insert(0, B)', 'A.append([B])', 'A.push(yes() ? B : "")', 'A.push(""); A[0] = B'], 'B.push_str("!")', 'S.text = str("another text that is long enough for the heap")', 'print(S.texts[0])', 'print(S.text)'),
    'key': ('Keys', 'key_of', 'Keys(a: &mut S.keys, b: &mut S.text)', ['A[B] = 1'], 'B.push_str("!")', 'S.text = str("another text that is long enough for the heap")', 'print(S.keys)', 'print(S.text)'),
    'spot': ('Spots', 'spot_of', 'Spots(a: &mut S.spots, b: &mut S.spot)', ['A.push(B)', 'A.insert(0, B)', 'A.append([B])'], 'B.x += 9', 'S.spot = Spot(x: 2, name: str("another name that is long enough for the heap"))', 'print(S.spots[0].name)', 'print(S.spot.x)'),
    'array': ('Threes', 'array_of', 'Threes(a: &mut S.lists, b: &mut S.threes[0])', ['A.push(B)', 'A.insert(0, B)', 'A.append([B])', 'A.push(yes() ? B : none_yet())'], 'B[0] += 9', 'S.threes = []', 'print(S.lists[0])', 'print(S.threes)'),
    'three': ('Three', 'three_of', 'Three(a: &mut S.lists, b: &mut S.nums, c: &S.other)', LISTS, 'B.push(9)', NUMS, 'print(S.lists[0])', 'print(S.nums)'),
    'harmless': ('Three', 'harmless_of', 'Three(a: &mut S.lists, b: &mut S.nums, c: none_yet())', LISTS, 'B.push(9)', NUMS, 'print(S.lists[0])', 'print(S.nums)'),
    'bytes': ('Bytes', 'bytes_of', 'Bytes(a: &mut S.bytes, b: &mut S.text)', ['A.push(B.bytes())', 'A.append([B.bytes()])'], 'B.push_str("!")', 'S.text = str("another text that is long enough for the heap")', 'print(S.bytes[0])', 'print(S.text)'),
    'field': ('Spotted', 'field_of', 'Spotted(a: &mut S.names, b: &mut S.spot)', ['A.push(&B.name)', 'A.push(&mut B.name)', 'A.insert(0, &B.name)', 'A.push(B.shown())'], 'B.x += 9', 'S.spot = Spot(x: 2, name: str("another name that is long enough for the heap"))', 'print(S.names[0])', 'print(S.spot.x)'),
    'any': ('Any[&mut [&[int]], &mut [int]]', 'any_of', 'Any(a: &mut S.lists, b: &mut S.nums)', LISTS, 'B.push(9)', NUMS, 'print(S.lists[0])', 'print(S.nums)'),
    'enum': ('Has', 'enum_of', 'Has.Both(&mut S.lists, &mut S.nums)', LISTS, 'B.push(9)', NUMS, 'print(S.lists[0])', 'print(S.nums)'),
}
# The type that keeps a T, how it is made from the value X, and the ways to take the struct out of `p`, a pointer to it, as `f`. `R` leaves.
KEEPS = {
    'list': ('[T]', ['let mut l: [T] = []', 'l.push(X)'], ['let f = p.pop() else { R }', 'let f = p.remove(0) else { R }', 'let mut q = replace(p, [])\nlet f = q.pop() else { R }', 'while p.len() > 0 { let f = p.pop() else { R }; USE }', 'if let f = p.pop() { USE }', 'let f = &mut p[0]', 'for f in &mut *p { USE }']),
    'map': ('[int: T]', ['let mut l: [int: T] = [:]', 'l[0] = X'], ['let f = p.remove(0) else { R }', 'let mut all = replace(p, [:])\nlet f = all.remove(0) else { R }', 'let f = &mut p[0]']),
    'optional': ('(T?)', ['let mut l: T? = X'], ['let f = p.take() else { R }', 'let q = replace(p, none)\nlet f = q else { R }', 'if let f = p.take() { USE }', 'if let f = &mut *p { USE }']),
    'enum': ('Full[T]', ['let mut l: Full[T] = Full.Yes(X)'], ['when replace(p, Full.No) { Yes(f) { USE } _ {} }', 'when &mut *p { Yes(f) { USE } _ {} }']),
    'deque': ('Deque[T]', ['let mut l: Deque[T] = Deque.new()', 'l.push_back(X)'], ['let f = p.pop_front() else { R }', 'let f = p.pop_back() else { R }', 'let f = p.front_mut() else { R }']),
    'lists': ('[[T]]', ['let mut l: [[T]] = [[]]', 'l[0].push(X)'], ['let f = p[0].pop() else { R }', 'let mut q = p.pop() else { R }\nlet f = q.pop() else { R }', 'for q in &mut *p { let f = q.pop() else { R }; USE }']),
    'in a struct': ('[In[T]]', ['let mut l: [In[T]] = []', 'l.push(In(it: X, n: 1))'], ['let q = p.pop() else { R }\nlet f = q.it', 'let q = p.pop() else { R }\nlet f = same(q.it)']),
    'two': ('Two[T]', ['let mut l: Two[T] = Two(one: X, two: none)'], ['let f = p.one.take() else { R }', 'p.two = p.one.take()\nlet f = p.two.take() else { R }', 'let f = replace(&mut p.one, none) else { R }']),
    'bag': ('Bag[T]', ['let mut l: Bag[T] = Bag(items: [], name: str("a bag"))', 'l.items.push(X)'], ['let f = p.items.pop() else { R }', 'let m = &mut p.items\nlet f = m.pop() else { R }']),
    'alone': ('T', ['let mut l: T = X'], ['let f = &mut *p']),
}
WAYS = {
    'as it is': ('', 'f.a', 'f.b'),
    'two variables': ('let a = f.a\nlet b = f.b', 'a', 'b'),
    'a new struct': ('let g = NEW', 'g.a', 'g.b'),
    'a function': ('let g = same(f)', 'g.a', 'g.b'),
    'a struct around it': ('let g = In(it: f, n: 1)', 'g.it.a', 'g.it.b'),
    'a list': ('let mut m = [f]\nlet g = m.pop() else { R }', 'g.a', 'g.b'),
    'an optional': ('let m = yes() ? f : none\nlet g = m else { R }', 'g.a', 'g.b'),
}
CALLS = ['function', 'function', 'function value', 'method', 'in between', 'none']
OWNERS = ['one variable', 'one variable', 'one variable', 'two variables']


FIELDS = {
    'lists': ('[&[int]]', '[]'), 'texts': ('[&str]', '[]'), 'spots': ('[&Spot]', '[]'), 'bytes': ('[&[u8]]', '[]'), 'names': ('[&str]', '[]'), 'slot': ('Slot', 'Slot(v: none_yet(), o: none)'), 'map': ('[int: &[int]]', '[:]'), 'keys': ('[&str: int]', '[:]'),
    'nums': ('[int]', '[1, 2, 3]'), 'deep': ('[[int]]', '[[4, 5, 6]]'), 'threes': ('[[int; 3]]', '[[7, 8, 9]]'), 'text': ('str', 'str("a text that is long enough for the heap")'),
    'spot': ('Spot', 'Spot(x: 1, name: str("a name that is long enough for the heap"))'), 'other': ('[int]', '[0]'),
}


def store(pair):
    """The struct whose data the pair leads to. It has only the fields that the pair needs: with a field more, the caller can refuse a wrong
    program for another reason, and nobody sees that the function was accepted."""
    ty, method, written, *_ = PAIRS[pair]; fields = list(dict.fromkeys(re.findall(r'S\.(\w+)', written))); name = f'For_{pair}'
    return (f'\nstruct {name} {{\n' + ''.join(f'    {f}: {FIELDS[f][0]}\n' for f in fields) + f'\n    fn {method}(&mut self) -> {ty} {{ return {written.replace("S.", "self.")} }}\n}}\n'
            f'\nfn new_{pair}() -> {name} {{ return {name}({", ".join(f"{f}: {FIELDS[f][1]}" for f in fields)}) }}\n')


SHARED += ''.join(map(store, PAIRS))


def pick(r):
    pair = r.choice(list(PAIRS)); keep = r.choice(list(KEEPS))
    c = {'pair': pair, 'store': r.choice(PAIRS[pair][3]), 'make': r.choice(['function', 'method']), 'keep': keep, 'take': r.choice(KEEPS[keep][2]), 'way': r.choice(['as it is'] * 4 + list(WAYS)), 'call': r.choice(CALLS), 'owner': r.choice(OWNERS)}
    # Two fields of one variable can't both be lent out here, only by a function. And no function takes two variables.
    if c['owner'] == 'two variables': c['make'] = 'written out'
    if any(stays in c['take'] for stays in ('&mut', '_mut(')) and 'p.items' not in c['take']: c['way'] = 'as it is'   # it can't be moved from there
    return c


def with_type(text, ty): return re.sub(r'\bT\b', lambda _: ty, text)


def indent(text, by): return ''.join(' ' * by + l + '\n' for l in text.split('\n') if l.strip())


def body(c, use, leave):
    """What the function does with `p`. `use` works with A and B."""
    way, a, b = WAYS[c['way']]
    if c['pair'] == 'enum': use = 'when f { Both(a, b) { ' + use.replace('A', 'a').replace('B', 'b') + ' } _ {} }' if c['way'] == 'as it is' else 'let g = same(f)\nwhen g { Both(a, b) { ' + use.replace('A', 'a').replace('B', 'b') + ' } _ {} }'
    else: use = way.replace('NEW', PAIRS[c['pair']][0].split('[')[0] + '(a: f.a, b: f.b' + ', c: f.c' * (c['pair'] in ('three', 'harmless')) + ')') + '\n' + use.replace('A', a).replace('B', b)
    take = c['take']; use = use.strip('\n').replace('; ', '\n')
    text = take.replace('USE', '\n' + use + '\n').replace('; ', '\n') if 'USE' in take else take + '\n' + use
    return text.replace('{ R }', '{ ' + leave + ' }')


def program(c, kind, i):
    ty, method, written, _, change, after, read, seen = PAIRS[c['pair']]; Store = f'For_{c["pair"]}'; new = f'new_{c["pair"]}()'; kept, made, _ = KEEPS[c['keep']]
    use = change if kind == 'changes' else c['store']; kept = with_type(kept, ty)
    mine = c['owner'] == 'one variable'; at = 's.' if mine else ''
    x = {'written out': written.replace('S.', at), 'function': f'made_{i}(&mut s)', 'method': f's.{method}()'}[c['make']]
    out = f'fn made_{i}(s: &mut {Store}) -> {ty} {{ return {written.replace("S.", "s.")} }}\n' if c['make'] == 'function' else ''
    does = body(c, use, 'return')
    if c['call'] == 'none': call = f'let p = &mut l\n{does}'
    else:
        out += f'fn use_{i}(p: &mut {kept}) {{\n{indent(does, 4)}}}\n'; call = f'use_{i}(&mut l)'
        if c['call'] == 'function value': call = f'let go = use_{i}\ngo(&mut l)'
        elif c['call'] == 'in between': out += f'fn between_{i}(p: &mut {kept}) {{ use_{i}(p) }}\n'; call = f'between_{i}(&mut l)'
        elif c['call'] == 'method': out += f'struct W_{i} {{\n    kept: {kept}\n\n    fn go(&mut self) {{ use_{i}(&mut self.kept) }}\n}}\n'; call = f'let mut w = W_{i}(kept: l)\nw.go()'
    steps = '\n'.join(re.sub(r'\bX\b', lambda _: x, with_type(l, ty)) for l in made) + '\n' + call
    # The pair and what keeps it are gone when the data changes. A `return` in this block leaves nothing in the views, so the end isn't needed.
    end = seen if kind == 'changes' else after + '\n' + read
    own = [f'let mut s = {new}'] if mine else [f'let mut {f}: {FIELDS[f][0]} = {FIELDS[f][1]}' for f in dict.fromkeys(re.findall(r'S\.(\w+)', written))]
    return out + f'fn go_{i}() {{\n' + ''.join(f'    {l}\n' for l in own) + f'    if yes() {{\n{indent(steps, 8)}    }}\n{indent(end.replace("S.", at), 4)}}}\n'


SEEN = {'B.push(9)': '9]', 'B.push_str("!")': '!', 'B.x += 9': '10', 'B[0] += 9': '16'}


def programs(c):
    """The wrong program, and the safe one. The compiler doesn't accept every safe one."""
    want = SEEN[PAIRS[c['pair']][4]]; sure = False
    return lambda i: program(c, 'wrong', i), [('changes', lambda i: program(c, 'changes', i), sure, lambda out: '' if want in out else f'the change is missing in {out!r}')], True


def smaller(c):
    simple = {'way': 'as it is', 'call': 'function', 'owner': 'one variable', 'make': 'method', 'keep': 'list', 'take': 'let f = p.pop() else { R }', 'pair': 'nums', 'store': 'A.push(B)'}
    for part in ('way', 'call', 'owner', 'make'):
        if c[part] != simple[part]: yield {**c, part: simple[part]}
    if c['keep'] != 'list': yield {**c, 'keep': 'list', 'take': simple['take']}
    elif c['take'] != simple['take']: yield {**c, 'take': simple['take']}
    if c['pair'] != 'nums': yield {**c, 'pair': 'nums', 'store': 'A.push(B)'}
    elif c['store'] != 'A.push(B)': yield {**c, 'store': 'A.push(B)'}


if __name__ == '__main__': main(SHARED, pick, programs, smaller)
