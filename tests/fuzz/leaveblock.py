r"""A pointer can leave a block after its variables are gone: as the value of the block, or in a variable outside of it, and then with `break` or
`continue`. It got to its data through a variable of that block. The compiler has to forget that variable, and to keep the data locked.

Each program changes the data while the pointer is still in use, so the compiler has to refuse it. The same program where the pointer is used first
has to be accepted. In both, the compiler may not stop with an error of its own.

Usage: leaveblock.py <kraken> <out> [--quick[=TURN]]. With --quick, it takes only a few of the ways to get to the data. Another TURN
takes others."""
import collections, concurrent.futures as cf, os, re, sys
from ask import ask
from jobs import JOBS

TYPES = '''struct Node { items: [int], kids: [Node] }
struct Work { at: &mut Node }
struct Deep { work: &mut Work }
struct Look { at: &Node }
struct Best { at: &Node, total: usize }
struct Perhaps { found: &Node, at: (&mut Node)? }
struct Both { all: &mut [&Node], at: &mut Node }
enum Way {
    At(at: &mut Node)
    No
}
fn first(at: &mut Node) -> &mut Node { return &mut at.kids[0] }
fn look(at: &Node) -> &Node { return &at.kids[0] }
fn down(at: &mut &Node) { *at = &at.kids[0] }
fn give(work: Work) -> &mut Node { return work.at }
fn keep(all: &mut [&Node] from at, at: &Node) { all.push(&at.kids[0]) }
fn nothing(both: Both) { }
fn nothing_perhaps(p: &mut Perhaps) { }
fn no_node(at: &Node) -> (&Node)? { return none }
fn bad_node(at: &Node) -> &Node fails int { fail 1 }
fn no_int() -> int? { return none }
fn no_mut(at: &mut Node) -> (&mut Node)? { return none }
'''
# What stands in the block, and the pointer that leaves it.
WAYS = {
    'a pointer': ('let q = &mut tree', '&mut *q'),
    'two pointers': ('let q = &mut tree\nlet r = &mut *q', '&mut r.kids[0]'),
    'a list, popped': ('let mut l = [&mut tree]\nlet x = l.pop() else { return }', '&mut x.kids[0]'),
    'a pointer to read, moved down': ('let mut at = &tree\ndown(&mut at)', '&*at'),
    'a part': ('let q = &mut tree', '&mut q.kids[0]'),
    'the pointer itself': ('let q = &mut tree\nlet r = &mut *q', 'r'),
    'three pointers': ('let q = &mut tree\nlet r = &mut q.kids\nlet s = &mut r[0]', '&mut *s'),
    'a struct': ('let w = Work(at: &mut tree)', '&mut *w.at'),
    'a struct, a part': ('let w = Work(at: &mut tree)', '&mut w.at.kids[0]'),
    'a struct, its field': ('let w = Work(at: &mut tree)', 'w.at'),
    'a struct in a struct': ('let mut w = Work(at: &mut tree)\nlet d = Deep(work: &mut w)', '&mut *d.work.at'),
    'a list': ('let l = [&mut tree]', '&mut *l[0]'),
    'an array': ('let l: [&mut Node; 1] = [&mut tree]', '&mut l[0].kids[0]'),
    'an optional': ('let o: (&mut Node)? = &mut tree\nlet x = o else { return }', '&mut *x'),
    'an enum': ('let w = Way.At(at: &mut tree)\nlet mut l: [&mut Node] = []\nwhen w {\n    At(at) { l.push(at) }\n    No { }\n}\nlet x = l.pop() else { return }', '&mut *x'),
    'a result': ('let q = first(&mut tree)', '&mut *q'),
    'a result of the pointer': ('let q = &mut tree', 'first(q)'),
    'a struct given to a function': ('let w = Work(at: &mut tree)', 'give(w)'),
    'to read': ('let q = &tree', '&q.kids[0]'),
    'a &mut, to read': ('let q = &mut tree', '&*q'),
    'a &mut, a part to read': ('let q = &mut tree', '&q.kids[0]'),
    'a struct, to read': ('let w = Work(at: &mut tree)', '&w.at.kids[0]'),
    'kept in a list': ('let q = &mut tree\nlet mut l: [&Node] = []\nkeep(&mut l, q)', 'l[0]'),
    'a result to read': ('let q = &mut tree', 'look(q)'),
    'changed before': ('let q = &mut tree\nlet r = &mut q.kids\nr.push(Node(items: [4], kids: []))\nlet n = r.len()', '&mut r[n - 1]'),
    'changed before, to read': ('let q = &mut tree\nlet r = &mut q.items\nr.push(4)\nlet n = r.len()\nq.items[n - 1] += 1', '&*q'),
}
# With --quick, only each 7th way. Not some that stand side by side: they are alike, and a mistake can be in none of them.
QUICK = 7
# The block has a value. BLOCK is what stands in it, with the pointer at its end.
VALUES = {
    'if': 'let v = if yes {\nBLOCK\n} else { &other }',
    'else': 'let v = if no { &other } else {\nBLOCK\n}',
    'both branches': 'let v: &Node = if yes {\nBLOCK\n} else {\nlet z = &mut other\n&mut *z\n}',
    'else if': 'let v = if no { &other } else if yes {\nBLOCK\n} else { &other }',
    'if in an if': 'let v = if yes {\nlet t = if yes {\nBLOCK\n} else { &other }\n&*t\n} else { &other }',
    'when': 'let v = when way {\n1 {\nBLOCK\n}\n_ { &other }\n}',
    'when, the last': 'let v = when way {\n2 { &other }\n_ {\nBLOCK\n}\n}',
    'field of a struct': 'let l = Look(at: if yes {\nBLOCK\n} else { &other })\nlet v = l.at',
    'argument': 'let v = look(if yes {\nBLOCK\n} else { &other })',
    'item of a list': 'let mut all: [&Node] = []\nall.push(if yes {\nBLOCK\n} else { &other })\nlet v = all[0]',
    'assigned': 'let mut v = &other\nv = if yes {\nBLOCK\n} else { &other }',
    'an optional': 'let o: (&Node)? = if yes {\nBLOCK\n} else { none }\nlet v = o else { return }',
    'after else': 'let v = no_node(&other) else {\nBLOCK\n}',
    'after else, with an error': 'let v = bad_node(&other) else e {\nprint(e)\nBLOCK\n}',
    'after else, not used at once': 'let v = look(bad_node(&other) else _ {\nBLOCK\n})',
    'after else, assigned': 'let mut v = &other\nv = no_node(&other) else {\nBLOCK\n}',
    'after else in else': 'let v = no_node(&other) else { bad_node(&other) else _ {\nBLOCK\n} }',
    'an if after else': 'let v = no_node(&other) else { if yes {\nBLOCK\n} else { &other } }',
}
# The same, and a function gets the `&mut` afterwards. It keeps nothing, but its types say that it could.
KEPT = {
    'and a function could keep it, after else': 'let m = no_mut(&mut other) else {\nBLOCK\n}\nlet mut all: [&Node] = [&more]\nnothing(Both(all: &mut all, at: m))\nlet v = all[0]',
    'and a function could keep it': 'let m = if yes {\nBLOCK\n} else { &mut other }\nlet mut all: [&Node] = [&more]\nnothing(Both(all: &mut all, at: m))\nlet v = all[0]',
    'and it could stay in a struct': 'let m = if yes {\nBLOCK\n} else { &mut other }\nlet mut p = Perhaps(found: &more, at: m)\nnothing_perhaps(&mut p)\nlet v = p.found',
}
# The pointer goes to a variable outside, and JUMP leaves the block.
LOOPS = {
    'after else, goes on': 'no_int() else {\nBLOCK\n}',
    'after else with a value': 'let n = no_int() else {\nBLOCK\n3\n}\nprint(n)',
    'after else in a loop': 'for i in 0..2 {\nlet n = no_int() else {\nBLOCK\ni\n}\nif n == 0 { JUMP }\n}',
    'for': 'for i in 0..2 {\nif i == 0 {\nBLOCK\nJUMP\n}\n}',
    'for, else': 'let o: int? = none\nfor i in 0..2 {\nlet n = o else {\nBLOCK\nJUMP\n}\n}',
    'for, when': 'for i in 0..2 {\nwhen i {\n0 {\nBLOCK\nJUMP\n}\n_ { }\n}\n}',
    'for over a list': 'for n in more.items {\nif n == 2 {\nBLOCK\nJUMP\n}\n}',
    'for, not in a block': 'for i in 0..2 {\nBLOCK\nJUMP\n}',
    'for in a for': 'for k in 0..2 {\nfor i in 0..2 {\nif i == 0 {\nBLOCK\nJUMP\n}\n}\n}',
    'for in a while': 'let mut k = 0\nwhile k < 2 {\nk += 1\nfor i in 0..2 {\nif i == 0 {\nBLOCK\nJUMP\n}\n}\n}',
    'while': 'let mut i = 0\nwhile i < 2 {\ni += 1\nif i == 1 {\nBLOCK\nJUMP\n}\n}',
    'while in a for': 'for k in 0..2 {\nlet mut i = 0\nwhile i < 2 {\ni += 1\nif i == 1 {\nBLOCK\nJUMP\n}\n}\n}',
    'no loop': 'if yes {\nBLOCK\n}',
}
# The variable outside, what stands at the end of the block, and the pointer afterwards.
PLACES = {
    'a variable': ('let mut v: &Node = &other', 'v = POINTER', ''),
    'a new struct': ('let mut best = Best(at: &other, total: 0)', 'best = Best(at: POINTER, total: more.items.len())', 'let v = best.at'),
    'a field': ('let mut kept = Look(at: &other)', 'kept.at = POINTER', 'let v = kept.at'),
    'a list': ('let mut all: [&Node] = [&other]', 'all.push(POINTER)', 'let v = all[all.len() - 1]'),
}


def programs(turn=None):
    """The name of each one, whether it is wrong, and its text."""
    small = 'Node(items: [1, 2, 3], kids: [])'; node = f'Node(items: [1, 2, 3], kids: [{small}])'; tree = f'Node(items: [1, 2, 3], kids: [{node}])'
    start = ['let yes = true', 'let no = false', 'let way = 1', f'let mut tree = {tree}', f'let mut other = {tree}', f'let more = {tree}']
    def both(name, body):
        for wrong in (False, True):
            change, show = f'tree = {tree}', 'print(v.items[0])'
            yield name, wrong, TYPES + '\n'.join(['fn main() {', *start, body, *([change, show] if wrong else [show, change]), '}']) + '\n'
    for i, (way, (block, pointer)) in enumerate(WAYS.items()):
        if turn is not None and (i - turn) % QUICK: continue
        is_mut = not re.search(r'\bto read', way) and way != 'kept in a list'
        for form, text in [*VALUES.items(), *(KEPT.items() if is_mut else ())]:
            yield from both(f'{way}, {form}', text.replace('BLOCK', f'{block}\n{pointer}'))
        for loop, text in LOOPS.items():
            for jump in ('break', 'continue') if 'JUMP' in text else ('',):
                # Where the block can run again, a list or a field would still hold the first `&mut`. The first two places
                # get a whole new value instead.
                again = jump == 'continue' or ' in a ' in loop
                for place, (before, store, after) in list(PLACES.items())[:2 if again else None]:
                    inside = block + '\n' + store.replace('POINTER', pointer)
                    yield from both(f'{way}, to {place}, {loop} {jump}', f'{before}\n{text.replace("BLOCK", inside).replace("JUMP", jump)}\n{after}')


def main():
    kraken, out = sys.argv[1:3]; os.makedirs(out, exist_ok=True)
    turn = int(sys.argv[3].partition('=')[2] or 0) if sys.argv[3:] and sys.argv[3].startswith('--quick') else None
    jobs = list(enumerate(programs(turn))); count = collections.Counter(); problems = []
    def check(job):
        i, (name, wrong, text) = job; file = os.path.join(out, f'l{i}.kr'); open(file, 'w').write(text); q, problem = ask(kraken, 'check', file)
        return name, wrong, file, problem, q is not None and q.returncode == 0, re.findall(r'^error: (.*)', q.stderr, re.M) if q else []
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for name, wrong, file, problem, passed, found in pool.map(check, jobs):
            count[wrong] += passed
            if problem: problems.append(problem)
            elif wrong and passed: problems.append(f'WRONG PROGRAM ACCEPTED: {name}: {file}')
            elif not wrong and not passed: problems.append(f'A CORRECT PROGRAM IS REFUSED: {name}: {file}: {found[0]}')
    print(f'{count[False]} of {len(jobs) // 2} correct programs were accepted, and {count[True]} of the same number of wrong ones')
    print('\n'.join(problems)); sys.exit(bool(problems))


if __name__ == '__main__': main()
