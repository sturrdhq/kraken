"""Random loops over something that is borrowed, and a change of what it was borrowed from.

    let mut a = str("one,two,three")
    for x in a.split(",") {     // the list is a new value without a name, and its items lead to the text of `a`
        print(x)
        a = str("new")          // that text is freed, and the next round reads it
    }

A choice is made of these parts:
- SOURCES: what the loop goes over. A list, a map or an array of pointers, a type with `next`, characters, a list, a map or a collection.
- WRAPS: what the source comes out of, such as a block, an `if`, a field or a function.
- WAYS: `for` over the value itself or over a variable, by index, with `while`, with `pop`, and with `next` by hand.
- PLACES: where the borrowed value is. A variable, a field, an item, behind a `&mut`, or in `self`.
- CHANGES: what changes it. A new value, a method, a function, a pointer, or an `auto fn close`.
- AROUND: where in the body that is. Behind up to three of: `if`, `else`, `when`, an inner loop, `continue`, a condition, an index, ..
- MODES: in the body, after the loop when an item was kept, or after the loop inside another loop that uses the source again.

Each choice gives a wrong program, which the compiler has to refuse, and up to three safe ones:
- beside: the same, but the change is made to another value. The compiler has to accept it, and it has to print all items.
- leave: the change comes right before a `break` or a `return` that ends the loop.
- again: another loop goes around it, which makes the source again in each round, and the change comes after the inner loop.

Usage: forfuzz.py <kraken> <out> <seed> <count> [-v] [-s], with 40 choices for each of `count`. `-v` shows why safe programs were refused.
`-s` makes each wrong program that was accepted as small as it can, and shows each form once."""
import collections, concurrent.futures as cf, os, random, re, sys
from storefuzz import build_and_run, build_as_users_do, errors, write
from jobs import JOBS

CHOICES = 40
SHARED = '''import { Deque, Pool, BTreeMap, Set } from "std/collections"
struct Sx[T] { v: T }
struct Two[T] { v: T, w: T }
struct Part { w: &str }
enum Ex[T] {
    Has(v: T)
    Nil
}
enum Round { First, Later }
struct Words {
    text: &str
    n: usize

    fn next(&mut self) -> &str? from self.text {
        if self.n > 2 { return none }
        self.n += 1
        return self.text.split(",")[self.n - 1]
    }
}
struct Buffer {
    text: &str
    buf: str
    n: int

    fn next(&mut self) -> &str? {
        if self.n > 2 { return none }
        self.n += 1
        self.buf = str(self.text)
        return &self.buf
    }
}
struct Left[T] {
    items: [T]

    fn next(&mut self) -> T? from self.items { return self.items.pop() }
}
struct Each {
    items: &[str]
    n: usize

    fn next(&mut self) -> &str? from self.items {
        if self.n >= self.items.len() { return none }
        self.n += 1
        return &self.items[self.n - 1]
    }
}
struct Shut {
    text: &mut str

    auto fn close(self) { self.text.push_str(more()) }
}
struct ShutList {
    list: &mut [str]

    auto fn close(self) { self.list.push(str(more())) }
}
fn more() -> &str { return " and more text, so that all of it needs another place on the heap" }
fn yes() -> bool { return true }
fn no() -> int? { return none }
fn add(a: int, b: int) -> int { return a + b }
fn round(n: int) -> Round { return n == 1 ? Round.First : Round.Later }
fn same[T](x: T) -> T from x { return x }
fn may[T](x: T) -> T? from x { return x }
fn try_it[T](x: T) -> T from x fails int { return x }
fn parts(t: &str) -> [&str] { return t.split(",") }
fn structs(t: &str) -> [Part] {
    let mut out: [Part] = []
    for w in t.split(",") { out.push(Part(w: w)) }
    return out
}
fn array(t: &str) -> [&str; 3] {
    let w = t.split(",")
    return [w[0], w[1], w[2]]
}
fn by_number(t: &str) -> [int: &str] { return [1: t, 2: t, 3: t] }
fn by_text(t: &str) -> [&str: int] {
    let w = t.split(",")
    return [w[0]: 1, w[1]: 2, w[2]: 3]
}
fn words(t: &str) -> Words { return Words(text: t, n: 0) }
fn all(xs: &[str]) -> [&str] {
    let mut out: [&str] = []
    for x in xs { out.push(x) }
    return out
}
fn deque(xs: [str]) -> Deque[str] {
    let mut d: Deque[str] = Deque.new()
    for x in xs { d.push_back(str(x)) }
    return d
}
fn pool(xs: [str]) -> Pool[str] {
    let mut p: Pool[str] = Pool.new()
    for x in xs { let _ = p.insert(str(x)) }
    return p
}
fn btree(xs: [str]) -> BTreeMap[int, str] {
    let mut m: BTreeMap[int, str] = BTreeMap.new()
    for x in xs { let _ = m.insert(m.len() as int, str(x)) }
    return m
}
fn change_text(t: &mut str) -> int { *t = f"another text that goes to the heap {t.len()}"; return 1 }
fn change_list(t: &mut [str]) -> int { *t = [str("another text that goes to the heap")]; return 1 }
fn change_map(t: &mut [int: str]) -> int { *t = [7: str("another text that goes to the heap")]; return 1 }
fn change_deque(t: &mut Deque[str]) -> int { t.clear(); return 1 }
fn change_pool(t: &mut Pool[str]) -> int { t.clear(); return 1 }
fn change_btree(t: &mut BTreeMap[int, str]) -> int { t.clear(); return 1 }
fn change_set(t: &mut Set[str]) -> int { t.clear(); return 1 }
'''
word = lambda k, i: f'word {k + i} that goes to the heap'
NEW = 'str("a new text that goes to the heap")'
# What owns the data: its type, and its first value from three texts.
OWNERS = {
    'text': ('str', None),
    'list': ('[str]', '[{}]'),
    'map': ('[int: str]', None),
    'deque': ('Deque[str]', 'deque([{}])'),
    'pool': ('Pool[str]', 'pool([{}])'),
    'btree': ('BTreeMap[int, str]', 'btree([{}])'),
    'set': ('Set[str]', 'Set.of(&[{}])'),
}
# The owner, what kind of thing it is, the names of the loop, the source, what gives the text of the item x, and what the rounds print:
# the three words, the whole text three times, or something else. O is the owner, and P a pointer to it.
SOURCES = {
    'split': ('text', 'list', 'x', 'O.split(",")', 'x', 'words'),
    'lines': ('text', 'list', 'x', 'O.lines()', 'x', 'lines'),
    'literal': ('text', 'list', 'x', '[P, P, P]', 'x', 'whole'),
    'parts': ('text', 'list', 'x', 'parts(P)', 'x', 'words'),
    'structs': ('text', 'list', 'x', 'structs(P)', 'x.w', 'words'),
    'lists': ('text', 'list', 'x', '[[P], [P], [P]]', 'x[0]', 'whole'),
    'array': ('text', 'array', 'x', 'array(P)', 'x', 'words'),
    'map values': ('text', 'map', '_, x', 'by_number(P)', 'x', 'whole'),
    'map keys': ('text', 'map', 'x', 'by_text(P)', 'x', 'any order'),
    'iterator': ('text', 'iterator', 'x', 'Words(text: P, n: 0)', 'x', 'words'),
    'iterator from a function': ('text', 'iterator', 'x', 'words(P)', 'x', 'words'),
    'iterator with a buffer': ('text', 'iterator', 'x', 'Buffer(text: P, buf: str(""), n: 0)', 'x', 'whole'),
    'iterator with a list': ('text', 'iterator', 'x', 'Left(items: parts(P))', 'x', 'backwards'),
    'characters': ('text', 'view', 'x', 'O[..3]', 'x', 'characters'),
    'characters of an item': ('text', 'view', 'x', 'O.split(",")[0][..3]', 'x', 'characters'),
    'bytes': ('text', 'view', 'x', 'O.bytes()[..3]', 'x', 'bytes'),
    'items': ('list', 'view', 'x', 'P', 'x', 'words'),
    'items to change': ('list', 'mut view', 'x', 'M', 'x', 'words'),
    'part of a list': ('list', 'view', 'x', 'O[1..]', 'x', 'without the first'),
    'pointers to items': ('list', 'list', 'x', 'all(P)', 'x', 'words'),
    'iterator over a list': ('list', 'iterator', 'x', 'Each(items: P, n: 0)', 'x', 'words'),
    'map': ('map', 'map view', '_, x', 'P', 'x', 'same'),
    'map to change': ('map', 'mut view', '_, x', 'M', 'x', 'same'),
    'deque': ('deque', 'iterator', 'x', 'O.iter()', 'x', 'words'),
    'pool': ('pool', 'iterator', 'x', 'O.iter()', 'x.value', 'words'),
    'btree': ('btree', 'iterator', 'x', 'O.iter()', 'x.value', 'words'),
    'btree entries': ('btree', 'list', 'x', 'O.entries()', 'x.value', 'words'),
    'set': ('set', 'map view', 'x', 'O.iter()', 'x', 'any order'),
}
COPIED = {'characters', 'characters of an item', 'bytes'}   # nothing leads from the item to the data
# The source comes out of something. E is the source.
WRAPS = {
    'same': 'same(E)',
    'block': '{ let q = E; q }',
    'if': '(if yes() { E } else { E })',
    'ternary': '(yes() ? E : E)',
    'field': 'Sx(v: E).v',
    'item': '([E].pop() else { return })',
    'when': '(when Ex.Has(E) { Has(v) { v } Nil { return } })',
    'optional': '(may(E) else { return })',
    'fails': '(try_it(E) else { return })',
}
# How the loop goes: the lines before it, its first line, the first line of the body, and what it goes over. X are the names, and `y`
# is what the item is called if it isn't `x`.
WAYS = {
    'direct': ('', 'for X in E', '', 'list array map iterator view|mut view|map view'),
    'named': ('let l = E', 'for X in l', '', 'list array map iterator view|mut view|map view'),
    'named &': ('let l = E', 'for X in &l', '', 'list array map'),
    'named &mut': ('let mut l = E', 'for X in &mut l', '', 'list array iterator'),
    'part': ('let l = E', 'for X in l[..]', '', 'list array'),
    'index': ('let l = E', 'for i in 0..l.len()', 'let x = &l[i]', 'list array'),
    'index of a view': ('let l = E', 'for i in 0..l.len()', '', 'list array'),
    'while': ('let l = E; let mut i: usize = 0', 'while i < l.len()', 'i += 1; let x = &l[i - 1]', 'list array'),
    'pop': ('let mut l = E', 'while l.len() > 0', 'let x = l.pop() else { break }', 'list'),
    'by hand': ('let mut l = E', 'while true', 'let x = l.next() else { break }', 'iterator'),
}
AGAIN = {'named &', 'named &mut', 'part', 'index', 'index of a view', 'while'}   # these can use the source again after the loop
# Where the owner is: the lines that make it from the type T and the values V and W, the owner, a pointer to it, a `&mut` to it, and
# what gets a new value. The second one is another value of the same type, if a change of that is fine.
PLACES = {
    'variable': ('let mut a: T = V', ('a', '&a', '&mut a', 'a'), None),
    'field': ('let mut a: Two[T] = Two(v: V, w: W)', ('a.v', '&a.v', '&mut a.v', 'a.v'), ('a.w', '&a.w', '&mut a.w', 'a.w')),
    'deep field': ('let mut a: Two[Sx[T]] = Two(v: Sx(v: V), w: Sx(v: W))', ('a.v.v', '&a.v.v', '&mut a.v.v', 'a.v.v'), ('a.w.v', '&a.w.v', '&mut a.w.v', 'a.w.v')),
    'item': ('let mut a: [T] = [V, W]', ('a[0]', '&a[0]', '&mut a[0]', 'a[0]'), None),
    'map item': ('let mut a: [int: T] = [5: V, 6: W]', ('a[5]', '&a[5]', '&mut a[5]', 'a[5]'), None),
    'pointer': ('let mut a0: T = V; let a = &mut a0', ('a', '&*a', '&mut *a', '*a'), None),
    'field of a pointer': ('let mut a0: Two[T] = Two(v: V, w: W); let a = &mut a0', ('a.v', '&a.v', '&mut a.v', 'a.v'), ('a.w', '&a.w', '&mut a.w', 'a.w')),
    'optional': ('let mut a0: T? = V; let a = (&mut a0) else { return }', ('a', '&*a', '&mut *a', '*a'), None),
    'self': ('', ('self.v', '&self.v', '&mut self.v', 'self.v'), ('self.w', '&self.w', '&mut self.w', 'self.w')),
}
# What changes the owner. O is the owner, M a `&mut` to it, and L what gets a new value.
CHANGES = {
    'text': ['L = ' + NEW, 'L = str("")', 'O.push_str(more())', 'let q = M; q.push_str(more())', 'if true { let _c = Shut(text: M) }',
             'if true { let _old = replace(M, ' + NEW + ') }', 'L = f"{O.len()} is the length of the text that was here"'],
    'list': [f'L = [{NEW}]', 'L = []', f'O.push({NEW})', 'O.clear()', 'let _ = O.pop()', 'O.truncate(0)', f'O.insert(0, {NEW})', 'O.reverse()',
             'if true { let _c = ShutList(list: M) }', f'let q = M; q.push({NEW})', 'if O.len() > 0 { let _ = O.remove(0) }', f'if O.len() > 0 {{ O[0] = {NEW} }}'],
    'map': ['L = [:]', f'O[n + 10] = {NEW}', f'O[1] = {NEW}', 'let _ = O.remove(1)', f'let q = M; q[n + 10] = {NEW}'],
    'deque': ['L = Deque.new()', f'O.push_back({NEW})', 'let _ = O.pop_front()', 'O.clear()'],
    'pool': ['L = Pool.new()', f'let _ = O.insert({NEW})', 'O.clear()'],
    'btree': ['L = BTreeMap.new()', f'let _ = O.insert(n + 10, {NEW})', 'let _ = O.remove(&1)', 'O.clear()'],
    'set': ['L = Set.new()', f'let _ = O.insert({NEW})', 'O.clear()'],
}
# What is around the change in the body. C is the change, and I the change as an `int` that is 1. `n` counts the rounds.
AROUND = {
    'if': 'if n == 1 { C }',
    'else': 'if n > 90 { m += 1 } else { C }',
    'when': 'when round(n) { First { C } Later { m += 1 } }',
    'block': 'let _b = { C; 3 }',
    'while': 'let mut j = 0; while j < 2 { j += 1; C }',
    'for': 'for _ in 0..2 { C }',
    'for and break': 'for _ in 0..5 { C; break }',
    'for and continue': 'for j in 0..2 { if j == 0 { C; continue }; m += 1 }',
    'continue': 'if n == 1 { C; continue }',
    'else of a let': 'let _e = no() else { C; continue }',
    'condition': 'if I > 90 { m += 1 }',
    'second condition': 'if yes() && I > 90 { m += 1 }',
    'while condition': 'while I > 90 { m += 1 }',
    'for header': 'for _ in 0..I { m += 1 }',
    'when value': 'when round(I) { First { m += 1 } Later { m += 2 } }',
    'argument': 'm += add(I, 1)',
    'index': 'm += [1, 2][I]',
    'text': 'm += f"{(I)}".len() as int',
    'new value': 'm = I',
    'loop over the item twice': 'for y in [R[..], R[..]] { C; m += y.len() as int }',
    'loop over parts of the item': 'for y in R.split(" ") { C; m += y.len() as int }',
    'loop over characters of the item': 'for y in R[..2] { C; m += y as int }',
}
STRAIGHT = ['if', 'else', 'when', 'block']   # a `break` in these still ends the loop
NAMES = re.compile(r'\b(Me|go)\b')


def pick(r):
    """The choices for a wrong program and the safe ones beside it."""
    c = {'source': r.choice(list(SOURCES))}; owner, kind, _, _, _, _ = SOURCES[c['source']]
    c['mode'] = r.choices(['body', 'kept', 'around'], [8, 1, 1])[0]
    if c['mode'] == 'kept' and (c['source'] in COPIED or c['source'] == 'iterator with a buffer'): c['mode'] = 'body'
    ways = [w for w, (_, _, _, kinds) in WAYS.items() if re.search(rf'(^|[ |]){kind}($|[ |])', kinds)]
    if c['mode'] == 'around': ways = [w for w in ways if w in AGAIN or kind.endswith('view') and w == 'named' and kind != 'mut view']
    if not ways: c['mode'] = 'body'; ways = ['direct', 'named']
    c['way'] = 'direct' if 'direct' in ways and r.random() < 0.4 else r.choice(ways)
    c['wraps'] = [] if r.random() < 0.5 else r.choices(list(WRAPS), k=r.choice([1, 1, 2]))
    c['place'] = r.choice(list(PLACES)); c['change'] = r.choice([*CHANGES[owner], *['function'] * 2])
    text = c['source'] not in COPIED
    c['around'] = r.choices([a for a in AROUND if text or not re.search(r'\bR\b', AROUND[a])], k=r.choice([0, 0, 1, 1, 1, 2, 2, 3]))
    c['straight'] = r.choices(STRAIGHT, k=r.choice([0, 1, 1, 2]))   # for `leave`
    c['leave'] = r.choice(['break', 'return']); c['read'] = r.choice(['before', 'before', 'after', 'both'])
    c['skip'] = r.choice(['', '', '', 'if n > 90 { continue }', 'if n == 2 { continue }', 'if n > 90 { break }', 'if n > 90 { return }'])
    c['twice'] = r.random() < 0.15; c['again'] = r.random() < 0.2; c['after'] = r.random() < 0.3; c['sibling'] = r.random() < 0.5
    return c


def owner_value(owner, k, lines):
    texts = [f'str("{word(k, i)}")' for i in range(3)]
    if owner == 'text': return 'str("' + ('\\n' if lines else ',').join(word(k, i) for i in range(3)) + '")'
    if owner == 'map': return '[' + ', '.join(f'{i}: str("{word(k, 0)}")' for i in (1, 2, 3)) + ']'
    return OWNERS[owner][1].format(', '.join(texts))
def printed(c, k):
    """What the rounds print."""
    what = SOURCES[c['source']][5]; words = [word(k, i) for i in range(3)]
    out = {'whole': [','.join(words)] * 3, 'backwards': words[::-1], 'characters': list('wor'), 'bytes': [str(ord(x)) for x in 'wor'], 'without the first': words[1:], 'same': words[:1] * 3}
    out = out.get(what, words); return out[::-1] if c['way'] == 'pop' else out


def program(c, kind, i):
    """The text of one program, without what all of them share, and what its rounds have to print."""
    owner, _, names, source, read, _ = SOURCES[c['source']]; T = OWNERS[owner][0]; lines = c['source'] == 'lines'
    make, here, sibling = PLACES[c['place']]; other = sibling if sibling and c['sibling'] else ('z', '&z', '&mut z', 'z')
    values = {'T': T, 'V': owner_value(owner, 1, lines), 'W': owner_value(owner, 4, lines)}; make = re.sub(r'\b[TVW]\b', lambda m: values[m[0]], make)
    fill = lambda text, place: re.sub(r'\b[OPML]\b', lambda m: place['OPML'.index(m[0])], text)
    def change(place):
        text = f'let _ = change_{owner}(M)' if c['change'] == 'function' else c['change']; value = f'change_{owner}(M)' if c['change'] == 'function' else f'{{ {text}; 1 }}'
        return fill(text, place), fill(value, place)
    def around(parts, stop, place):
        """The change of `place` with `parts` around it, and `stop` behind it."""
        text, value = change(place); text += stop; leaves = False
        # After a `break` or a `return` that always comes, the 3 of a block would be a line that does nothing.
        gone = stop in ('; break', '; return')
        for a in parts:
            # The compiler refuses a `continue` for an outer loop in the condition of a `while`.
            if a == 'while condition' and leaves: continue
            if re.search(r'\bC\b', AROUND[a]): leaves = not re.search(r'\b(for|while)\b', AROUND[a]) and (leaves or 'continue' in AROUND[a])
            form = 'let _b: int = { C }' if a == 'block' and gone else AROUND[a]; gone = gone and a == 'block'
            new = form.replace('R', read); new = re.sub(r'\bI\b', lambda _: value, new); text = re.sub(r'\bC\b', lambda _: text, new); value = f'{{ {text}; 1 }}'
        return text
    e = fill(source, here)
    for w in c['wraps']: e = re.sub(r'\bE\b', lambda _: e, WRAPS[w])
    before, head, first, _ = WAYS[c['way']]; before, head = (re.sub(r'\bE\b', lambda _: e, t).replace('X', names) for t in (before, head))
    if c['way'] == 'index of a view': read = re.sub(r'\bx\b', 'l[i]', read)
    body = ['n += 1', *[first] * bool(first)]; place = here if kind == 'wrong' else other; mode = 'again' if kind == 'again' else c['mode']
    if c['read'] != 'after' or mode in ('kept', 'around', 'again'): body.append(f'print("<", {read})')
    if mode == 'kept': body.append(f'kept.push({read}[..])')
    if mode == 'body':
        if kind == 'leave': body.append(around(c['straight'], '; ' + c['leave'], here))
        else: body += [*[c['skip']] * bool(c['skip']), around(c['around'], '', place)]
        if c['read'] != 'before' and kind != 'leave': body.append(f'print(">", {read})')
    elif c['skip']: body.append(c['skip'])
    loop = [head + ' {', *['    ' + b for b in body], '}']; before = [*[before] * bool(before)]
    if mode == 'body': whole = ['let mut n = 0', *before, *loop, *[change(here)[0]] * (kind == 'beside' and c['after'])]
    elif mode == 'kept': whole = ['let mut n = 0', 'let mut kept: [&str] = []', *before, *loop, change(place)[0], 'for k in kept { print(">", k) }']
    elif mode == 'around': whole = ['let mut n = 0', *before, 'for _ in 0..2 {', *['    ' + l for l in loop], '    ' + change(place)[0], '}']
    else: whole = ['let mut n = 0', 'for _ in 0..2 {', *['    ' + l for l in [*before, *loop, change(here)[0], here[3] + ' = ' + values['V']]], '}']   # with the first value again
    twice = c['twice'] and mode == 'body' and kind != 'leave' and not c['after']
    if twice: whole = ['for _ in 0..2 {', *['    ' + l for l in whole], '}']
    z = f'let mut z: {T} = {owner_value(owner, 7, lines)}'; lines_ = ['let mut m = 0', *[make] * bool(make), z, *whole, 'print("m", m > 0, z)' if owner in ('text', 'list') else 'print("m", m > 0)']
    if c['place'] == 'self':
        text = f'struct Me {{\n    v: {T}\n    w: {T}\n\n    fn run(&mut self) {{\n' + ''.join(f'        {l}\n' for l in lines_) + '    }\n}\n'
        text += f'fn go() {{\n    let mut me = Me(v: {owner_value(owner, 1, lines)}, w: {owner_value(owner, 4, lines)})\n    me.run()\n}}\n'
    else: text = 'fn go() {\n' + ''.join(f'    {l}\n' for l in lines_) + '}\n'
    return NAMES.sub(rf'\1_{i}', text), (mode, twice)


def fits(c, kind, how, out):
    """What is wrong with the output of a safe program. '' if nothing is."""
    mode, twice = how; want = printed(c, 1); any_order = SOURCES[c['source']][5] == 'any order'
    seen = {m: [l[2:] for l in out.splitlines() if l.startswith(m + ' ')] for m in '<>'}
    if stray := [x for xs in seen.values() for x in xs if x not in want]: return f'{stray[0][:60]!r} is none of the items'
    if kind == 'leave': return '' if c['read'] == 'after' or len(seen['<']) == 1 else f'{len(seen["<"])} rounds instead of 1'
    at_end = mode == 'around' and (c['way'] == 'while' or c['way'] == 'named &mut' and SOURCES[c['source']][1] == 'iterator')   # the second time
    if (twice or mode in ('around', 'again')) and not at_end: want = want * 2
    if mode == 'body' and c['read'] == 'after': return ''
    if any_order: want = sorted(want); seen['<'].sort()
    return '' if seen['<'] == want else f'the rounds gave {[x[:20] for x in seen["<"]]}'


def programs(c):
    """The text of the wrong program, and of each safe one the kind, the text, whether the compiler has to accept it, and what is wrong
    with an output. All of them get a number. The last thing is whether the wrong one is wrong for sure."""
    safe = ['beside'] + ['leave'] * (c['mode'] == 'body') + ['again'] * (c['again'] and SOURCES[c['source']][0] == 'text')
    def one_safe(kind):
        how = program(c, kind, 0)[1]
        # What a loop goes over stays borrowed until its end, also if a `break` comes next.
        return kind, lambda i: program(c, kind, i)[0], kind != 'leave', lambda out: fits(c, kind, how, out)
    return lambda i: program(c, 'wrong', i)[0], [one_safe(k) for k in safe], True


def smaller(c):
    """The same choice with one thing less, or with one part that is simpler."""
    for part in ('wraps', 'around'):
        for k in range(len(c[part])): yield {**c, part: c[part][:k] + c[part][k + 1:]}
    owner = SOURCES[c['source']][0]
    for part, simple in (('place', 'variable'), ('change', CHANGES[owner][0]), ('skip', ''), ('twice', False), ('after', False), ('way', 'direct'), ('read', 'before')):
        if c[part] != simple: yield {**c, part: simple}


def all_of(D, name, shared, programs):
    """One file with many programs. Gives its name, and the lines where each of them starts."""
    out = shared; starts = {}
    for i, text in programs.items(): starts[i] = out.count('\n') + 1; out += text
    return write(f'{D}/{name}.kr', out + 'fn main() {\n' + ''.join(f'    print("@{i}")\n    go_{i}()\n' for i in programs) + '    print("@end")\n}\n'), starts


def accepts(K, D, seed, shared, wrong, safe, _):
    """Does the compiler accept both the wrong program and the safe one beside it?"""
    return errors(K, *all_of(D, f'{seed}_small', shared, {1: wrong(1), 2: safe[0][1](2)}))[2]


def one(K, D, seed, shared, pick, programs, smaller, shrink):
    r = random.Random(seed); cs = [(c, *programs(c)) for c in (pick(r) for _ in range(CHOICES))]; forms = []; bad = []; n = collections.Counter(); why = []
    safe = {10 * i + k: (c, *s) for i, (c, _, ss, _) in enumerate(cs) for k, s in enumerate(ss)}; left = {i: text(i) for i, (_, _, text, _, _) in safe.items()}; n['safe'] = len(left)
    while left:
        f, starts = all_of(D, f'{seed}_safe', shared, left); found, wrong, ok = errors(K, f, starts)
        if wrong or ok: break
        if not any(i in left for i in found): wrong = f'REFUSED without an error in one of the programs of {f}'; break
        for i in found:
            if i not in left: continue
            text = left.pop(i); c, kind, _, sure, _ = safe[i]; why.append((c, kind, found[i][0], sure))
            if sure: g, _ = all_of(D, f'{seed}_{kind}_{i}', shared, {i: text}); bad.append(f'{seed} REFUSED a safe program, {g}: {found[i][0]}')
    if wrong: bad.append(f'{seed} {wrong}'); left = {}
    n['good'] = len(left)
    if left:
        # With the address checker, and every third time also as a release build.
        for how in [build_and_run] + [build_as_users_do] * (seed % 3 == 0):
            out, wrong = how(K, f); parts = dict(p.split('\n', 1) for p in out.split('@')[1:] if '\n' in p)
            if wrong: bad.append(f'{seed} {wrong} in {f}')
            elif 'end' not in parts: bad.append(f'{seed} NOTHING PRINTED at the end of {f}')
            else: bad += [f'{seed} WRONG answer in {i} of {f}: {w}' for i in left if (w := safe[i][4](parts.get(str(i), '')))]
    # Each of the wrong ones needs an error of its own. One without can be hidden by another error, so it is checked again by itself.
    all_ = {10 * i: text(10 * i) for i, (_, text, _, _) in enumerate(cs)}; f, starts = all_of(D, f'{seed}_wrong', shared, all_); found, wrong, _ = errors(K, f, starts)
    if wrong: bad.append(f'{seed} {wrong}')
    for i, text in all_.items():
        if i in found or wrong: n['wrong'] += i in left; continue
        g, starts = all_of(D, f'{seed}_wrong_{i}', shared, {i: text}); again, crash, ok = errors(K, g, starts)
        if ok and not cs[i // 10][3]:
            if (end := build_and_run(K, g)[1]): bad.append(f'{seed} ACCEPTED a wrong program, {g}: {end}')
            else: os.remove(g)
            continue
        if ok and shrink:
            again = True
            while again: again = next((d for d in smaller(cs[i // 10][0]) if accepts(K, D, seed, shared, *programs(d))), None); cs[i // 10] = (again or cs[i // 10][0], *cs[i // 10][1:])
            forms.append(programs(cs[i // 10][0])[0](0))
        if ok: out, end = build_and_run(K, g); bad.append(f'{seed} ACCEPTED a wrong program, {g}: ' + (end or 'it prints ' + repr(out[:80])))
        elif crash: bad.append(f'{seed} {crash}')
        else: os.remove(g); n['wrong'] += i in left
    return n, bad, why, forms


def main(shared, pick, programs, smaller):
    K = os.path.abspath(sys.argv[1]); D = os.path.abspath(sys.argv[2]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(D, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(lambda s: one(K, D, s, shared, pick, programs, smaller, '-s' in sys.argv), range(SEED, SEED + COUNT)))
    n = sum((x for x, *_ in results), collections.Counter()); bad = [b for _, bs, _, _ in results for b in bs]
    for b in bad: print(b)
    if '-v' in sys.argv:
        for c, kind, e, sure in (w for _, _, ws, _ in results for w in ws): print('refused', 'SURE' if sure else 'known', kind, re.sub(r'`[^`]*`', '_', e)[:90], c)
    for form, k in collections.Counter(f for *_, fs in results for f in fs).most_common(): print(f'{k} times:\n{form}')
    print(f'{n["good"]} of {n["safe"]} safe programs accepted, and {n["wrong"]} wrong ones refused where the same program with another variable is fine; {len(bad)} programs with a problem')


if __name__ == '__main__': main(SHARED, pick, programs, smaller)
