r"""A function can make the pointer of its caller point at something else: at a part of the same data, or at data behind it. A step down a tree does that,
and so does a parser that goes to the next line. Afterwards, the caller reads through that pointer, and then the data changes while the `&` is
still in use. The compiler has to refuse that. If it locks the wrong part of the data, it doesn't.

There are three groups:
- `ordinary`: small programs as people write them, in moved_pointers.txt. Each one is wrong as it stands there. The same program where the `&` is used
  before the data changes has to be accepted. Everything after `// until here` also goes into a block of its own, which ends before the change.
- `parts`: a function stores a `&` to a part of `outer`, in every way that there is. `outer` and its part have fields with the same names or with
  other names, because a path of names can fit the wrong one.
- `moves`: a function moves a pointer that is already in a variable. In a tree, all names and types are the same on each level.

Nothing here is random. Usage: movedpointer.py <kraken> <out> [--quick]. With --quick, it takes all of `ordinary`, and one form for each way of the others."""
import collections, concurrent.futures as cf, os, re, sys
from ask import ask
from jobs import JOBS

HERE = os.path.dirname(os.path.abspath(__file__))


def ordinary():
    """The programs of moved_pointers.txt, as they are and with a block around the pointers."""
    for part in open(os.path.join(HERE, 'moved_pointers.txt')).read().split('=== ')[1:]:
        name, text = part.split('\n', 1); types, main = text.split('fn main() {\n'); data, rest = main.rstrip()[:-1].split('    // until here\n')
        before, after = rest.split('    let kept = ', 1); value, change = after.split('\n', 1); show = '    print(kept)\n'
        assert change.endswith(show), name
        change = change[:-len(show)]; used = {False: show + change, True: change + show}
        for wrong in (False, True):
            yield 'ordinary', name, wrong, f'{types}fn main() {{\n{data}{before}    let kept = {value}\n{used[wrong]}}}\n'
            block = f'    let mut kept: &str = "nothing"\n    if true {{\n{before}    kept = {value}\n    }}\n'
            yield 'ordinary', name + ', in a block', wrong, f'{types}fn main() {{\n{data}{block}{used[wrong]}}}\n'


# `outer.PART` is the part. The names ITEMS and X are `items` and `x` as in the part itself, or other ones.
PART_TYPES = '''struct Data { items: [int], n: int }
struct Inner { items: [int], x: &mut Data, n: int }
OUTER
struct Two {
    a: &mut [&Inner]
    b: &Outer
    fn go(self) { self.a.push(&self.b.PART) }
}
struct Three { a: &mut [&Inner], b: &Outer, c: &Outer }
struct TwoFar { a: &mut [&Inner], b: &&Outer }
struct TwoView { a: &mut [&Inner], b: &mut Outer }
struct Hold { v: &Inner, n: int }
struct ToHold { a: &mut Hold, b: &Outer }
struct ToOpt { a: &mut ((&Inner)?), b: &Outer }
struct ToMap { a: &mut [int: &Inner], b: &Outer }
struct Both { a: &Outer, b: &Inner }
struct Both2 { b: &Inner, a: &Outer }
struct Auto {
    a: &mut [&Inner]
    b: &Outer
    auto fn close(self) { self.a.push(&self.b.PART) }
}
enum Arg {
    One(a: &mut [&Inner], b: &Outer)
    No
}
trait Go { fn run(self) }
impl Go for Two { fn run(self) { self.a.push(&self.b.PART) } }
struct End { a: &mut [&[int]], b: &Data }
struct EndInner { a: &mut [&[int]], b: &Inner }
'''
# Only the functions that a program needs stand in it.
PART_FUNCTIONS = '''fn last(p: &mut End) { p.a.push(&p.b.items) }
fn lasti(p: &mut EndInner) { p.a.push(&p.b.items) }
fn first(p: Two) { p.a.push(&p.b.PART) }
fn firstm(p: &mut Two) { p.a.push(&p.b.PART) }
fn first3(p: Three) { p.a.push(&p.c.PART) }
fn firstf(p: TwoFar) { p.a.push(&p.b.PART) }
fn firstv(p: TwoView) { p.a.push(&p.b.PART) }
fn hold(p: ToHold) { p.a.v = &p.b.PART }
fn opt(p: ToOpt) { *p.a = &p.b.PART }
fn map(p: ToMap) { p.a[1] = &p.b.PART }
fn on(p: Two) { first(p) }
fn onm(p: Two) {
    let mut q = p
    firstm(&mut q)
}
fn perhaps(q: Two?) { if let p = q { p.a.push(&p.b.PART) } }
fn arg(q: Arg) {
    when q {
        One(a, b) { a.push(&b.PART) }
        No { }
    }
}
fn anygo[T: Go](p: T) { p.run() }
fn turn(t: &mut Both) { t.b = &t.a.PART }
fn turn2(t: &mut Both2) { t.b = &t.a.PART }
fn turned(t: Both) -> Both { return Both(a: t.a, b: &t.a.PART) }
fn put(k: &mut Hold from o, o: &Outer) { k.v = &o.PART }
fn putlist(k: &mut [&Inner] from o, o: &Outer) { k.push(&o.PART) }
fn piece(o: &Outer) -> &Inner { return &o.PART }
fn two(o: &Outer) -> Both { return Both(a: o, b: &o.PART) }
fn call(f: &mut fn() -> &Inner) -> &Inner { return f() }
fn give(p: Two, f: &fn(Two)) { f(p) }
'''
SOME, T = 'let mut some: [&Inner] = []\n', 'Two(a: &mut some, b: &outer)'
# How the `&` to the part is stored, and where it is afterwards.
PART_WAYS = {
    'by value': (SOME + f'first({T})', 'some[0]'),
    'by value, a variable': (SOME + f'let t = {T}\nfirst(t)', 'some[0]'),
    'by &mut': (SOME + f'let mut t = {T}\nfirstm(&mut t)', 'some[0]'),
    'self by value': (SOME + f'{T}.go()', 'some[0]'),
    'trait, self by value': (SOME + f'{T}.run()', 'some[0]'),
    'trait, T': (SOME + f'anygo({T})', 'some[0]'),
    'handed on': (SOME + f'on({T})', 'some[0]'),
    'handed on by &mut': (SOME + f'onm({T})', 'some[0]'),
    'three pointers': (SOME + 'first3(Three(a: &mut some, b: &outer2, c: &outer))', 'some[0]'),
    'pointer to a pointer': (SOME + 'let o = &outer\nfirstf(TwoFar(a: &mut some, b: &o))', 'some[0]'),
    'out of a &mut, a &': (SOME + 'firstv(TwoView(a: &mut some, b: &mut outer))', 'some[0]'),
    'into a field': ('let mut h = Hold(v: &zero, n: 1)\nhold(ToHold(a: &mut h, b: &outer))', 'h.v'),
    'into an optional': ('let mut o: (&Inner)? = none\nopt(ToOpt(a: &mut o, b: &outer))\nlet g = o else { return }', 'g'),
    'into a map': ('let mut m: [int: &Inner] = [:]\nmap(ToMap(a: &mut m, b: &outer))', 'm[1]'),
    'optional struct': (SOME + f'perhaps({T})', 'some[0]'),
    'enum': (SOME + 'arg(Arg.One(a: &mut some, b: &outer))', 'some[0]'),
    'function value': (SOME + f'let f = first\nf({T})', 'some[0]'),
    'given to a function value': (SOME + f'give({T}, first)', 'some[0]'),
    'closes by itself': (SOME + 'if true { let c = Auto(a: &mut some, b: &outer) }', 'some[0]'),
    'closed': (SOME + 'let c = Auto(a: &mut some, b: &outer)\nc.close()', 'some[0]'),
    'two fields, moved by a function': ('let mut t = Both(a: &outer, b: &zero)\nturn(&mut t)', 't.b'),
    'two fields the other way round': ('let mut t = Both2(a: &outer, b: &zero)\nturn2(&mut t)', 't.b'),
    'two fields, by value and back': ('let t = turned(Both(a: &outer, b: &zero))', 't.b'),
    'two fields, moved, only b taken': ('let mut t = Both(a: &outer, b: &zero)\nturn(&mut t)\nlet g = t.b', 'g'),
    'both at once': ('let t = Both(a: &outer, b: &outer.PART)', 't.b'),
    'both at once, other order': ('let t = Both2(b: &outer.PART, a: &outer)', 't.b'),
    'both, one after the other': ('let mut t = Both(a: &outer, b: &zero)\nt.b = &outer.PART', 't.b'),
    'both, a function made it': ('let t = two(&outer)', 't.b'),
    'both in a list': ('let ts = [Both(a: &outer, b: &outer.PART)]', 'ts[0].b'),
    'from': ('let mut h = Hold(v: &zero, n: 1)\nput(&mut h, &outer)', 'h.v'),
    'from, a list': (SOME + 'putlist(&mut some, &outer)', 'some[0]'),
    'result': ('let g = piece(&outer)', 'g'),
    'result of a closure': ('let g = call(|| &outer.PART)', 'g'),
    'closure with a parameter': ('let f = |o: &Outer| &o.PART\nlet g = f(&outer)', 'g'),
    'map': ('let os = [&outer]\nfor g in os.map(|o| &o.PART) {', 'g'),
    'filter and map': ('let os = [&outer]\nfor g in os.filter(|o| true).map(|o| &o.PART) {', 'g'),
    'for': ('let os = [&outer]\nfor o in os {\nlet g = &o.PART', 'g'),
    'replace': ('let mut h = Hold(v: &zero, n: 1)\nreplace(&mut h.v, &outer.PART)', 'h.v'),
    'push': (SOME + 'some.push(&outer.PART)', 'some[0]'),
    'if let': ('let o: (&Outer)? = &outer\nif let p = o {\nlet g = &p.PART', 'g'),
    'swapped lists': (SOME + f'first({T})\nlet other = replace(&mut some, [])', 'other[0]'),
    'copied': (SOME + f'first({T})\nlet h = Hold(v: some[0], n: 1)', 'h.v'),
    'twice': (SOME + f'let mut far: [&Inner] = []\nfirst({T})\nfor s in some {{ far.push(s) }}', 'far[0]'),
}
# How it is read, and what changes in the part.
PART_READS = {
    'behind': ('kept.push(&G.x.items)', 'x.items'),
    'lent on': ('let mut e = End(a: &mut kept, b: &*G.x)\nlast(&mut e)', 'x.items'),
    'items': ('kept.push(&G.items)', 'items'),
    'lent on, items': ('let mut e = EndInner(a: &mut kept, b: &*G)\nlasti(&mut e)', 'items'),
    'named': ('let h: &Inner = G\nkept.push(&h.items)', 'items'),
}


def needed(functions, main):
    """The functions that `main` gets to."""
    all_ = {re.match(r'fn (\w+)', f)[1]: f for f in re.split(r'\n(?=fn )', functions.rstrip('\n'))}; found = []; texts = [main]
    while texts:
        text = texts.pop()
        for name, f in all_.items():
            if name not in found and re.search(r'(?<![.\w])' + name + r'\b', text): found.append(name); texts.append(f.split('(', 1)[1])
    return ''.join(all_[name] + '\n' for name in all_ if name in found)


def parts(quick):
    for way, (lines, g) in PART_WAYS.items():
        # A `for` or an `if let` is still open here.
        ends = ['}'] * (lines.count('{') - lines.count('}') + 1)
        for read, (use, at) in PART_READS.items():
            if quick and read != 'behind': continue
            for names in ('same names',) if quick else ('same names', 'other names'):
                items, x = ('items', 'x') if names == 'same names' else ('things', 'y')
                for part in ('inner',) if quick else ('inner', 'mid.inner'):
                    inner = lambda data: f'Inner(items: [1, 2, 3], x: &mut {data}, n: 1)'; own = f'{items}: 4, {x}: 4'
                    make = lambda data: f'Outer({own}, inner: {inner(data)})' if part == 'inner' else f'Outer({own}, mid: Mid({own}, inner: {inner(data)}))'
                    outer = f'struct Outer {{ {items}: int, {x}: int, inner: Inner }}' if part == 'inner' else f'struct Mid {{ {items}: int, {x}: int, inner: Inner }}\nstruct Outer {{ {items}: int, {x}: int, mid: Mid }}'
                    start = [f'let mut data{k} = Data(items: [1, 2, 3], n: 1)' for k in (1, 2, 3)] + [f'let zero = {inner("data1")}', f'let outer2 = {make("data2")}', f'let mut outer = {make("data3")}']
                    for wrong in (False, True):
                        change, show = f'outer.{part}.{at} = [7, 8, 9]', 'print(kept[0][0])'
                        main = '\n'.join(start + ['let mut kept: [&[int]] = []', 'if true {', lines, use.replace('G', g)] + ends + ([change, show] if wrong else [show, change]))
                        text = PART_TYPES.replace('OUTER', outer) + needed(PART_FUNCTIONS, main) + f'fn main() {{\n{main}\n}}\n'
                        yield 'parts', f'{way}, {read}, {names}, {part}', wrong, text.replace('PART', part)


MOVE_TYPES = '''struct Node { items: [int], kids: [Node], named: [str: Node] }
struct Cursor { at: &Node }
struct Pair { root: &Node, at: &Node }
struct Walk { c: Cursor, n: int }
struct Step { a: &mut &Node }
struct StepCursor { a: &mut Cursor }
fn same(x: &Node) -> &[int] { return &x.items }
'''
# How a function gets the pointer: the function, the variable, the call, and where the pointer is afterwards. PUT(place) moves the one in `place`.
MOVE_WAYS = {
    'pointer': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut at = &tree', 'go(&mut at)', 'at'),
    'cursor': ('fn go(c: &mut Cursor) { PUT(c.at) }', 'let mut c = Cursor(at: &tree)', 'go(&mut c)', 'c.at'),
    'cursor with a root': ('fn go(c: &mut Pair) { PUT(c.at) }', 'let mut c = Pair(root: &tree, at: &tree)', 'go(&mut c)', 'c.at'),
    'cursor in a struct': ('fn go(w: &mut Walk) { PUT(w.c.at) }', 'let mut w = Walk(c: Cursor(at: &tree), n: 1)', 'go(&mut w)', 'w.c.at'),
    'only the cursor of a struct': ('fn go(c: &mut Cursor) { PUT(c.at) }', 'let mut w = Walk(c: Cursor(at: &tree), n: 1)', 'go(&mut w.c)', 'w.c.at'),
    'only the field': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut c = Cursor(at: &tree)', 'go(&mut c.at)', 'c.at'),
    'list': ('fn go(l: &mut [&Node]) { PUT(l[0]) }', 'let mut l: [&Node] = [&tree]', 'go(&mut l)', 'l[0]'),
    'list, pushed': ('fn go(l: &mut [&Node]) {\nlet mut at = l[0]\nPUT(at)\nl.push(at) }', 'let mut l: [&Node] = [&tree]', 'go(&mut l)', 'l[1]'),
    'item of a list': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut l: [&Node] = [&tree]', 'go(&mut l[0])', 'l[0]'),
    'map': ('fn go(m: &mut [int: &Node]) {\nlet mut at = m[1]\nPUT(at)\nm[1] = at }', 'let mut m: [int: &Node] = [1: &tree]', 'go(&mut m)', 'm[1]'),
    'array': ('fn go(l: &mut [&Node; 1]) { PUT(l[0]) }', 'let mut l: [&Node; 1] = [&tree]', 'go(&mut l)', 'l[0]'),
    'two steps': ('fn go(at: &mut &Node) { PUT(*at) }\nfn on(at: &mut &Node) { go(at) }', 'let mut at = &tree', 'on(&mut at)', 'at'),
    'through a variable': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut at = &tree\nlet p = &mut at', 'go(p)', 'at'),
    'through another &mut': ('fn go(at: &mut &mut &Node) { PUT(**at) }', 'let mut at = &tree\nlet mut p = &mut at', 'go(&mut p)', 'at'),
    'struct by value': ('fn go(s: Step) { PUT(*s.a) }', 'let mut at = &tree', 'go(Step(a: &mut at))', 'at'),
    'struct by value, cursor': ('fn go(s: StepCursor) { PUT(s.a.at) }', 'let mut c = Cursor(at: &tree)', 'go(StepCursor(a: &mut c))', 'c.at'),
    'closes by itself': ('struct Auto {\n    a: &mut &Node\n    auto fn close(self) { PUT(*self.a) }\n}', 'let mut at = &tree', 'if true { let s = Auto(a: &mut at) }', 'at'),
    'function value': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut at = &tree\nlet f = go', 'f(&mut at)', 'at'),
    'given to a function': ('fn go(at: &mut &Node) { PUT(*at) }\nfn run(at: &mut &Node, f: &fn(&mut &Node)) { f(at) }', 'let mut at = &tree', 'run(&mut at, go)', 'at'),
    'closure given on': ('fn run(f: &mut fn()) { f() }', 'let mut at = &tree', 'run(|| { PUT(at) })', 'at'),
    'T': ('trait Go { fn go(&mut self) }\nimpl Go for Cursor { fn go(&mut self) { PUT(self.at) } }\nfn on[X: Go](x: &mut X) { x.go() }', 'let mut c = Cursor(at: &tree)', 'on(&mut c)', 'c.at'),
    'trait method': ('trait Go { fn go(&mut self) }\nimpl Go for Cursor { fn go(&mut self) { PUT(self.at) } }', 'let mut c = Cursor(at: &tree)', 'c.go()', 'c.at'),
    'optional': ('fn go(o: &mut ((&Node)?)) {\nlet mut at = *o else { return }\nPUT(at)\n*o = at }', 'let mut o: (&Node)? = &tree', 'go(&mut o)\nlet at = o else { return }', 'at'),
    'result': ('fn go(at: &Node) -> &Node {\nlet mut x = at\nPUT(x)\nreturn x }', '', 'let at = go(&tree)', 'at'),
    'here': ('', 'let mut at = &tree', 'PUT(at)', 'at'),
    'here, in a loop': ('', 'let mut at = &tree', 'for i in 0..1 { PUT(at) }', 'at'),
    'here, in an if': ('', 'let mut at = &tree', 'if yes { PUT(at) }', 'at'),
    'item of a for': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut l: [&Node] = [&tree]', 'for x in &mut l { go(x) }', 'l[0]'),
    'when': ('enum Way {\n    At(n: &Node)\n    No\n}\nfn go(at: &mut &Node) { PUT(*at) }', 'let mut w = Way.At(n: &tree)\nlet mut l: [&Node] = []', 'when &mut w {\n    At(n) { go(n) }\n    No { }\n}\nwhen w {\n    At(n) { l.push(n) }\n    No { }\n}', 'l[0]'),
    'fails': ('fn go(at: &mut &Node) fails str {\n    if at.kids.len() == 0 { fail "none".copy() }\n    PUT(*at)\n}', 'let mut at = &tree', 'go(&mut at) else { return }', 'at'),
    'function in a struct': ('struct Steps { go: fn(&mut &Node) }\nfn down(at: &mut &Node) { PUT(*at) }', 'let mut at = &tree\nlet s = Steps(go: down)\nlet g = s.go', 'g(&mut at)', 'at'),
    'functions in a list': ('fn down(at: &mut &Node) { PUT(*at) }', 'let mut at = &tree\nlet all: [fn(&mut &Node)] = [down]', 'for f in all { f(&mut at) }', 'at'),
    'for, next moves it': ('struct It {\n    at: &Node\n    left: int\n    fn next(&mut self) -> int? {\n        if self.left == 0 { return none }\n        self.left -= 1\n        PUT(self.at)\n        return self.left\n    }\n}', 'let mut it = It(at: &tree, left: 1)', 'for i in &mut it { print(i) }', 'it.at'),
    'two fields': ('fn go(p: &mut Pair) {\n    let mut at = p.root\n    PUT(at)\n    p.at = at\n}', 'let mut p = Pair(root: &tree, at: &tree)', 'go(&mut p)', 'p.at'),
    'in one branch': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut at = &tree', 'if yes { go(&mut at) } else { print("no") }', 'at'),
    'in a loop': ('fn go(at: &mut &Node) { PUT(*at) }', 'let mut at = &tree', 'for i in 0..1 {\n    print(at.items.len())\n    go(&mut at)\n}', 'at'),
}
# What PUT does with the place P, and what changes later.
MOVES = {
    'kid': ('P = &P.kids[0]', 'tree.kids[0].items'),
    'last kid': ('let n0 = P\nfor k in n0.kids { P = k }', 'tree.kids[0].items'),
    'kid of a map': ('P = &P.named["a"]', 'tree.named["a"].items'),
    'two levels': ('P = &P.kids[0].kids[0]', 'tree.kids[0].kids[0].items'),
}
MOVE_READS = {'read': '&G.items', 'lent on': 'same(G)', 'named': 'let h: &Node = G\n&h.items', 'copied': 'let mut other = [G]\n&other[0].items'}


def moves(quick):
    small = 'Node(items: [1, 2, 3], kids: [], named: [:])'; node = lambda items, kid: f'Node(items: {items}, kids: [{kid}], named: ["a": {small}])'
    for way, (function, var, call, g) in MOVE_WAYS.items():
        for move, (put, at) in MOVES.items():
            # Reading a field needs no `*`, and assigning to all of it does.
            place = lambda m: re.sub(r'\bP\b', lambda p: m[1] if re.match(r' = ', p.string[p.end():]) else m[1].lstrip('*') if p.string[p.end():p.end() + 1] == '.' else m[1], put)
            fill = lambda text: re.sub(r'PUT\(([^()]*)\)', place, text)
            for read, use in MOVE_READS.items():
                if quick and (move, read) != ('kid', 'read'): continue
                for block in (False, True):
                    *more, value = use.replace('G', g).split('\n'); start = ['let yes = true', f'let mut tree = {node("[1]", node("[1, 2, 3]", small))}']; do = [fill(var), fill(call)] + more
                    body = start + ['let mut kept: [&[int]] = []', 'if true {'] + do + [f'kept.push({value})', '}'] if block else start + do + [f'let kept = {value}']
                    for wrong in (False, True):
                        change, show = f'{at} = [7, 8, 9]', 'print(kept[0])'
                        main = '\n'.join(body + ([change, show] if wrong else [show, change]))
                        yield 'moves', f'{way}, {move}, {read}' + ', in a block' * block, wrong, f'{MOVE_TYPES}{fill(function)}\nfn main() {{\n{main}\n}}\n'


def main():
    kraken, out = sys.argv[1:3]; quick = '--quick' in sys.argv[3:]; os.makedirs(out, exist_ok=True)
    def check(job):
        i, (group, name, wrong, text) = job; file = os.path.join(out, f'{group}_{i}.kr'); open(file, 'w').write(text); q, problem = ask(kraken, 'check', file)
        return group, name, wrong, file, problem, q is not None and q.returncode == 0, re.findall(r'^error: (.*)', q.stderr, re.M) if q else []
    jobs = list(enumerate([*ordinary(), *parts(quick), *moves(quick)])); correct = collections.Counter(); tried = collections.Counter(); holes = collections.Counter(); problems = []
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for group, name, wrong, file, problem, passed, found in pool.map(check, jobs):
            if problem: problems.append(problem)
            elif wrong and passed: holes[group] += 1; problems.append(f'WRONG PROGRAM ACCEPTED: {group}: {name}: {file}')
            # The compiler is too careful with some of the generated ones, and those say nothing.
            elif not wrong and not passed and group == 'ordinary': problems.append(f'A CORRECT PROGRAM IS REFUSED: {name}: {file}: {found[0]}')
            tried[group, wrong] += 1; correct[group] += passed and not wrong
    for group in ('ordinary', 'parts', 'moves'): print(f'{group}: {correct[group]} of {tried[group, False]} correct ones accepted, and {holes[group]} of {tried[group, True]} wrong ones')
    print(f'{sum(correct.values())} of {len(jobs) // 2} correct programs were accepted')
    print('\n'.join(problems)); sys.exit(bool(problems))


if __name__ == '__main__': main()
