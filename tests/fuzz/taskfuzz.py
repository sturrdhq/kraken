r"""Random functions in Kraken and the same ones in Rust, about what tasks and closures take, give back and close.

A function has files, a user with two files, an optional and a list. It gives them away, gives them back, changes them and points at
them: in branches, in loops, in tasks inside of tasks, in closures that run twice, and in `catch_panic`. Some functions have a mistake, such
as using what a task has taken, or changing something in `catch_panic`. Every second program has tasks and closures that crash.

- What rustc refuses, Kraken has to refuse as well, and the other way around.
- What both take has to run cleanly with the address checker, and as a release build. In all of them the same files are seen and closed.
  Their order isn't compared, because tasks run at the same time.

There is one known difference: at the end of a closure, Kraken refuses an `if` with a different type in each branch, because it could be
the result. Rust has a `;` for that, and in Kraken a `return` after it does the same. So a function that is refused gets these, and then
it has to be taken.

Usage: taskfuzz.py <kraken> <out> <seed> <count>, with 30 functions for each of `count`. It needs `rustc`."""
import collections, concurrent.futures as cf, os, random, re, subprocess, sys
from storefuzz import build_and_run, build_as_users_do, errors, write
from jobs import JOBS

EACH, TIMES = 30, 3   # each function runs with k = 0, 1 and 2
KRAKEN = '''import "std/sync"
struct File {
    n: int
    name: str
    auto fn close(self) { print(f"closed {self.n}") }
}
struct User { f: File, g: File }
fn file(n: int) -> File { return File(n: n, name: f"file {n} has a text of its own") }
fn user(n: int) -> User { return User(f: file(n), g: file(n + 1)) }
fn drop_it(f: File) { print(f"gave {f.n}") }
fn drop_user(u: User) { print(f"gave {u.f.n} {u.g.n}") }
fn drop_opt(o: File?) { print(f"opt {o != none}") }
fn drop_list(l: [File]) { print(f"list {l.len()}") }
fn look(f: &File) { print(f"saw {f.n}") }
fn look_user(u: &User) { print(f"saw {u.f.n} {u.g.n}") }
fn look_list(l: &[File]) { for f in l { print(f"item {f.n}") } }
fn change(f: &mut File, g: File) { *f = g }
fn run(f: &mut fn()) { f(); f() }
fn crash(k: int) {
    let l = [0, 1]
    print(f"item {l[k as usize]}")
}
'''
RUST = r'''#![allow(warnings)]
use std::{panic::{catch_unwind, UnwindSafe}, sync::{atomic::{AtomicI64, Ordering::SeqCst}, mpsc}};
static LEFT: AtomicI64 = AtomicI64::new(0);
struct End;
impl Drop for End { fn drop(&mut self) { LEFT.fetch_sub(1, SeqCst); } }
struct Task<T>(mpsc::Receiver<T>);
impl<T> UnwindSafe for Task<T> {}
impl<T> Task<T> { fn wait(self) -> T { self.0.recv().unwrap() } }
fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    LEFT.fetch_add(1, SeqCst);
    let (give, take) = mpsc::channel();
    std::thread::spawn(move || { let end = End; let give = give; let _ = give.send(f()); });
    Task(take)
}
fn wait_all() { while LEFT.load(SeqCst) > 0 { std::thread::sleep(std::time::Duration::from_micros(50)) } }
struct File { n: i64 }
impl Drop for File { fn drop(&mut self) { println!("closed {}", self.n) } }
struct User { f: File, g: File }
fn file(n: i64) -> File { File { n } }
fn user(n: i64) -> User { User { f: file(n), g: file(n + 1) } }
fn drop_it(f: File) { println!("gave {}", f.n) }
fn drop_user(u: User) { println!("gave {} {}", u.f.n, u.g.n) }
fn drop_opt(o: Option<File>) { println!("opt {}", o.is_some()) }
fn drop_list(l: Vec<File>) { println!("list {}", l.len()) }
fn look(f: &File) { println!("saw {}", f.n) }
fn look_user(u: &User) { println!("saw {} {}", u.f.n, u.g.n) }
fn look_list(l: &Vec<File>) { for f in l { println!("item {}", f.n) } }
fn change(f: &mut File, g: File) { *f = g }
fn run(f: &mut dyn FnMut()) { f(); f() }
fn crash(k: i64) { let l = vec![0, 1]; println!("item {}", l[k as usize]) }
'''
SEEN = re.compile(r'(?:closed|gave|saw|opt|list|item) (?:\d+(?: \d+)?|true|false)')
root = lambda place: place.split('.')[0]


class Function:
    """Writes one function in both languages. `gone` has the places that were given away, so that most functions are right. In
    `catch_panic`, `fixed` has the variables outside, and only what it `gave` away can change."""

    def __init__(self, r, number, crashes):
        self.r, self.number, self.crashes = r, number, crashes
        self.kraken, self.rust, self.files, self.names = [], [], 0, 0
        self.ends = set()   # the last lines of closures without a result, if they end an `if`
        self.gone, self.dead, self.held, self.used, self.fixed, self.gave, self.points = set(), set(), set(), set(), set(), set(), {}
        self.wild = r.choice([0, 0, .04, .1])   # how often it takes any place, also one that is gone
        self.write(0, f'fn go_{number}(k: int) {{', f'fn go_{number}(k: i64) {{')
        known = []
        for name, kind in [('a', 'file'), ('b', 'file'), ('u', 'user'), ('o', 'optional'), ('l', 'list')]:
            if name == 'a' or r.random() < .65:
                of = {'optional': (': File?', ': Option<File>')}.get(kind, ('', ''))
                new = self.new(kind); self.write(1, f'let mut {name}{of[0]} = {new[0]}', f'let mut {name}{of[1]} = {new[1]};'); known.append((name, kind))
        self.block(1, known, 3, r.randint(3, 6), False, 'function'); self.write(0, '}')

    def write(self, depth, kraken, rust=None):
        self.kraken.append('    ' * depth + kraken); self.rust.append('    ' * depth + (rust or (kraken if kraken[-1] in '{}' else kraken + ';')))

    def name(self, start): self.names += 1; return f'{start}{self.names}'

    def new(self, kind='file'):
        """A new value in both languages. Every file has its own number."""
        n = self.number * 1000 + self.files; self.files += 2
        return {'file': (f'file({n})',) * 2, 'user': (f'user({n})',) * 2, 'optional': (f'file({n})', f'Some(file({n}))'),
                'list': (f'[file({n}), file({n + 1})]', f'vec![file({n}), file({n + 1})]')}[kind]

    def is_gone(self, place): return place in self.gone or root(place) in self.gone or any(g.startswith(place + '.') for g in self.gone)

    def is_fixed(self, place): return root(place) in self.fixed and not any((g + '.').startswith(place + '.') or (place + '.').startswith(g + '.') for g in self.gave)

    def pick(self, places, use):
        """One of the places that can be used like this: look, change, give or back. None if there is none."""
        def fits(p):
            if use in ('change', 'back') and self.is_fixed(p): return False
            if use == 'back': return p not in self.dead and root(p) not in self.dead and (root(p) == p or root(p) not in self.gone)
            return not self.is_gone(p) and (use != 'give' or root(p) not in self.held)
        found = places if self.r.random() < self.wild else [p for p in places if fits(p)]
        return self.r.choice(found) if found else None

    def did(self, place, use):
        self.used.add(place)
        if use != 'look': self.gone |= {p for p, to in self.points.items() if root(to) == root(place)}
        if use == 'give': self.gone.add(place); self.gave.add(place)
        if use == 'back': self.gone = {g for g in self.gone if g != place and not g.startswith(place + '.')}

    def inside(self, depth, known, more, count, in_loop, where, kind, gives=False):
        """Writes a part with `{ .. }` around it: a branch, a loop, a closure that runs twice, a task, or `catch_panic`."""
        before, dead, held, used, fixed, gave, names = set(self.gone), self.dead, self.held, self.used, self.fixed, self.gave, {n for n, _ in known}
        self.used = set()
        if kind == 'task': self.dead, self.held, self.fixed, self.gave = set(self.gone), set(), set(), set()
        if kind == 'catch': self.fixed, self.gave = names, set()
        if kind == 'closure': self.held = names
        self.block(depth, known, more, count, in_loop, where, gives)
        for place in sorted(self.gone - before) if kind in ('loop', 'closure') else []:
            of = dict(known).get(root(place))
            # What a loop gives away has to be back for its next round.
            if of in ('file', 'user', 'optional', 'list') and (root(place) == place or root(place) not in self.gone) and self.r.random() >= self.wild * 2:
                new = self.new('file' if '.' in place else of); self.write(depth, f'{place} = {new[0]}', f'{place} = {new[1]};'); self.did(place, 'back')
        # In Rust, the `;` says that a task doesn't give what its last line gives. In Kraken, a `return` after it does.
        if kind in ('task', 'catch') and not gives and self.kraken[-1].startswith(('    ' * depth + 'sync.', '    ' * depth + '})')): self.kraken.append('    ' * depth + 'return')
        if kind in ('task', 'catch') and not gives and self.kraken[-1] == '    ' * depth + '}': self.ends.add(len(self.kraken) - 1)
        after, mine = {p for p in self.gone if root(p) in names}, {p for p in self.used if root(p) in names}
        given = mine if kind == 'task' else {p for p in self.gave if root(p) in names}
        if kind in ('task', 'catch'): self.fixed, self.gave = fixed, gave | given; after |= given
        self.dead, self.held, self.used, self.gone = dead, held, used | mine, before | (given if kind == 'task' else after)
        return before, after

    def block(self, depth, known, more, count, in_loop, where, gives=False):
        known = list(known)
        for _ in range(count): self.statement(depth, known, more, in_loop, where)
        if gives:
            place = self.pick(self.files_of(known), 'give') if self.r.random() < .8 else None
            if place: self.did(place, 'give')
            self.write(depth, f'return {place or self.new()[0]}')

    def files_of(self, known): return [n for n, kind in known if kind == 'file'] + [f'{n}.{f}' for n, kind in known if kind == 'user' for f in 'fg']

    def statement(self, depth, known, more, in_loop, where):
        r = self.r; files = self.files_of(known); of = lambda *kinds: [n for n, kind in known if kind in kinds]
        what = ['give'] * 3 + ['look'] * 3 + ['back'] * 3 + ['move', 'point'] + ['user'] * 2 * bool(of('user')) + ['optional'] * 2 * bool(of('optional'))
        what += ['list'] * 3 * bool(of('list')) + ['through'] * 2 * bool(of('pointer')) + ['wait'] * 2 * bool(of('task', 'task of a file'))
        if more: what += ['if'] * 3 + ['loop'] * 2 + ['task'] * 8 + ['task with a result'] * 3 + ['closure'] * 2 + ['catch'] * 4 + ['catch with a result'] * 2 + ['if let'] * bool(of('optional'))
        if in_loop: what += ['break', 'continue']
        if where in ('function', 'task', 'catch'): what += ['return']
        if where.startswith(('task', 'catch')) and self.crashes: what += ['crash'] * 2
        leave = 'return' if where in ('function', 'task', 'catch') else 'break' if in_loop else None
        do = r.choice(what); cond = r.choice(['k == 0', 'k == 1', 'k < 2', 'k > 0']); size = r.randint(1, 3)

        if do in ('give', 'move', 'look', 'point', 'back'):
            use = {'move': 'give', 'point': 'look'}.get(do, do); place = self.pick(files, use)
            if not place: return
            to = self.name({'move': 'x', 'point': 'p'}.get(do, ''))
            changes = not self.is_gone(place) and r.random() < .4
            self.did(place, use)
            if do == 'move': self.write(depth, f'let mut {to} = {place}'); known.append((to, 'file'))
            elif do == 'point': self.write(depth, f'let {to} = &{place}'); known.append((to, 'pointer')); self.points[to] = place
            elif do == 'back': self.write(depth, f'change(&mut {place}, {self.new()[0]})' if changes else f'{place} = {self.new()[0]}')
            else: self.write(depth, f'drop_it({place})' if do == 'give' else f'look(&{place})')
        elif do in ('user', 'optional'):
            use = r.choice(['give', 'back', 'look' if do == 'user' else 'none']); place = self.pick(of(do), 'back' if use == 'none' else use)
            if not place: return
            new = self.new(do); short = 'user' if do == 'user' else 'opt'
            if use == 'back': self.write(depth, f'{place} = {new[0]}', f'{place} = {new[1]};')
            elif use == 'none': self.write(depth, f'{place} = none', f'{place} = None;')
            else: self.write(depth, f'drop_{short}({place})' if use == 'give' else f'look_user(&{place})')
            self.did(place, 'back' if use == 'none' else use)
        elif do == 'list':
            use = r.choice(['push', 'pop', 'give', 'back', 'look']); place = self.pick(of('list'), use if use in ('give', 'back', 'look') else 'change')
            if not place: return
            if use == 'pop' and not leave: return
            self.did(place, use if use in ('give', 'back') else 'look')
            if use == 'push':
                item = self.pick(files, 'give') if r.random() < .7 else None
                if item: self.did(item, 'give')
                self.write(depth, f'{place}.push({item or self.new()[0]})')
            elif use == 'pop':
                to = self.name('x'); known.append((to, 'file'))
                self.write(depth, f'let mut {to} = {place}.pop() else {{ {leave} }}', f'let Some(mut {to}) = {place}.pop() else {{ {leave} }};')
            elif use == 'back': new = self.new('list'); self.write(depth, f'{place} = {new[0]}', f'{place} = {new[1]};')
            else: self.write(depth, f'drop_list({place})' if use == 'give' else f'look_list(&{place})')
        elif do == 'through':
            place = self.pick(of('pointer'), 'look')
            if place: self.write(depth, f'look({place})')
        elif do == 'wait':
            place = self.pick(of('task', 'task of a file'), 'give')
            if not place: return
            self.did(place, 'give')
            if dict(known)[place] == 'task': self.write(depth, f'{place}.wait()')
            else: to = self.name('x'); self.write(depth, f'let mut {to} = {place}.wait()'); known.append((to, 'file'))
        elif do == 'if':
            self.write(depth, f'if {cond} {{'); before, one = self.inside(depth + 1, known, more - 1, size, in_loop, where, 'branch'); two = before
            if r.random() < .5:
                self.gone = set(before); self.write(depth, '} else {'); _, two = self.inside(depth + 1, known, more - 1, r.randint(1, 2), in_loop, where, 'branch')
            self.gone = one | two; self.write(depth, '}')
        elif do == 'if let':
            place = self.pick(of('optional'), 'give')
            if not place: return
            to = self.name('x'); self.did(place, 'give'); self.write(depth, f'if let {to} = {place} {{', f'if let Some({to}) = {place} {{')
            self.write(depth + 1, f'look(&{to})'); self.inside(depth + 1, known, more - 1, size - 1, in_loop, where, 'branch'); self.write(depth, '}')
        elif do == 'loop':
            self.write(depth, 'for _ in 0..2 {'); self.inside(depth + 1, known, more - 1, size, True, where, 'loop'); self.write(depth, '}')
        elif do == 'closure':
            # Waiting for a task gives it away, and a pointer could be to what the closure changes.
            mine = [(n, kind) for n, kind in known if kind not in ('task', 'task of a file', 'pointer')]
            self.write(depth, 'run(|| {', 'run(&mut || {'); self.inside(depth + 1, mine, more - 1, r.randint(1, 2), False, 'closure', 'closure'); self.write(depth, '})')
        elif do == 'catch':
            self.write(depth, 'sync.catch_panic(|| {', 'let _ = catch_unwind(|| {'); self.inside(depth + 1, known, more - 1, size, False, do, 'catch'); self.write(depth, '})')
        elif do == 'catch with a result':
            if not leave: return
            to = self.name('x'); self.write(depth, f'let mut {to} = sync.catch_panic(|| {{', f'let Ok(mut {to}) = catch_unwind(|| {{')
            self.inside(depth + 1, known, more - 1, size, False, do, 'catch', True); self.write(depth, f'}}) else {{ {leave} }}', f'}}) else {{ {leave} }};'); known.append((to, 'file'))
        elif do in ('task', 'task with a result'):
            # `wait()` would crash as well, so nobody waits in a program with crashes.
            gives = do != 'task'; waits = not self.crashes and r.random() < .5; keeps = r.random() < .5
            to = self.name('x' if gives and waits else 't'); let = f'let mut {to} = ' if gives and waits else f'let {to} = ' if keeps and not waits else ''
            self.write(depth, f'{let}sync.spawn(|| {{', f'{let}spawn(move || {{')
            self.inside(depth + 1, known, more - 1, size, False, 'task with a result' if gives else 'task', 'task', gives); self.write(depth, '}).wait()' if waits else '})')
            if gives and waits: known.append((to, 'file'))
            elif keeps and not waits and not self.crashes: known.append((to, 'task of a file' if gives else 'task'))
        elif do == 'crash': self.write(depth, 'crash(k)')
        else: self.write(depth, f'if {cond} {{ {do} }}')


def text_of(functions, in_kraken):
    """The program, and the line where each function starts."""
    out = KRAKEN if in_kraken else RUST; starts = {}
    for f in functions: starts[f.number] = out.count('\n') + 1; out += '\n'.join(f.kraken if in_kraken else f.rust) + '\n'
    say, wait = ('print', 'sync.wait_all(-1)') if in_kraken else ('println!', 'wait_all()'); end = '' if in_kraken else ';'
    starts[None] = out.count('\n') + 1
    calls = ''.join(f'    {say}("@{f.number} {k}"){end}\n    go_{f.number}({k}){end}\n    {wait}{end}\n' for f in functions for k in range(TIMES))
    return out + 'fn main() {\n' + calls + f'    {say}("@end"){end}\n}}\n', starts


def rust_errors(f, starts):
    x = subprocess.run(['rustc', '--edition', '2021', '--emit=metadata', '-o', f[:-3] + '.rmeta', f], capture_output=True, text=True); found = {}
    for message, line in re.findall(r'^(error.*)\n +--> .*?:(\d+):', x.stderr, re.M):
        found.setdefault([n for n, s in starts.items() if s <= int(line)][-1], message)
    return found, x.returncode == 0


def seen_in(output):
    """What each call wrote, sorted. A text and its line break are two writes, so tasks can mix them."""
    calls = (part.partition('\n') for part in output.split('@')[1:])
    return {call: sorted(SEEN.findall(rest)) for call, _, rest in calls}


def with_returns(kraken, f, name):
    """Whether Kraken takes the function with a `return` after every `if` at the end of a closure that gives nothing."""
    if not f.ends: return False
    lines = [part for i, line in enumerate(f.kraken) for part in ([line, 'return'] if i in f.ends else [line])]
    path = write(f'{name}_{f.number}.kr', KRAKEN + '\n'.join(lines) + '\n'); x = subprocess.run([kraken, 'check', path], capture_output=True, text=True)
    os.remove(path); return x.returncode == 0


def one(kraken, out, seed, at):
    r = random.Random(f'{seed}/{at}'); crashes = at % 2 == 1; bad = []; name = f'{out}/{at}'; n = collections.Counter(all=EACH)
    functions = [Function(r, i + 1, crashes) for i in range(EACH)]
    def report(what, f, why): bad.append(f'{what} {why}\n    ' + '\n    '.join(f.kraken if f else [name]))
    text, starts = text_of(functions, True); wrong, crashed, _ = errors(kraken, write(f'{name}.kr', text), starts)
    text, starts = text_of(functions, False); refused, _ = rust_errors(write(f'{name}.rs', text), starts)
    if crashed or None in wrong or None in refused: report('NO ANSWER', None, crashed or str(wrong.get(None) or refused.get(None))[:300]); return n, bad
    for f in functions:
        ours, theirs = ' '.join(wrong.get(f.number, [])), refused.get(f.number)
        if theirs and not ours: report('ACCEPTED', f, f'what Rust refuses: {theirs}')
        if ours and not theirs and not with_returns(kraken, f, name): report('REFUSED', f, f'what Rust takes: {ours[:200]}')
    good = [f for f in functions if f.number not in wrong and f.number not in refused]
    if not good: return n, bad
    text, _ = text_of(good, False); rs = write(f'{name}.rs', text); x = subprocess.run(['rustc', '--edition', '2021', '-o', name + '_rust', rs], capture_output=True, text=True)
    if x.returncode: report('NO ANSWER', None, x.stderr[:300]); return n, bad
    want = seen_in(subprocess.run([name + '_rust'], capture_output=True, text=True, timeout=120).stdout); os.remove(name + '_rust')
    text, _ = text_of(good, True); kr = write(f'{name}.kr', text)
    for way, (got, why) in (('with the address checker', build_and_run(kraken, kr)), ('as a release build', build_as_users_do(kraken, kr))):
        # After a crash in a task, a program that got to its end stops with 1.
        ended = crashes and '@end' in got and re.match(r'STOPPED (?:--release with 1:|panic: list index out)', why)
        if why and not ended: report('STOPPED', None, f'{way}: {why}'); continue
        got = seen_in(got)
        for f in good:
            calls = [f'{f.number} {k}' for k in range(TIMES)]; first = next((c for c in calls if got.get(c) != want[c]), None)
            if first: report('OUTPUT', f, f'differs {way}, k = {first.split()[1]}: Kraken {got.get(first)}, Rust {want[first]}'); break
    n['taken'] = len(good)
    if not bad: os.remove(kr); os.remove(rs)
    return n, bad


def main():
    kraken, out, seed, count = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3], int(sys.argv[4]); os.makedirs(out, exist_ok=True)
    n = collections.Counter(); bad = []
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for at, (some, found) in enumerate(pool.map(lambda at: one(kraken, out, seed, at), range(count))): n += some; bad += [f'{at} {b}' for b in found]
    for b in bad: print(b)
    print(f'{n["taken"]} of {n["all"]} functions taken by both and run; {len(bad)} programs with a problem')


if __name__ == '__main__': main()
