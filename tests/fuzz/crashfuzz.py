"""When a check fails inside a task or inside `catch_panic`, only that has to end, and it has to give back all it had.

A third of the random programs are those of closefuzz.py, where some structs have an `auto fn close(self)`. Another third are functions of
fillfuzz.py, which use the generic types and functions of the library. In the others, tasks and threads pass values on through channels and
wait for each other. They all run in tasks, in threads, or in `catch_panic`, in different ways.
A program gets a check before each statement. Then one of its checks fails on purpose, and in the next run another one. For that,
crashhooks.py changes the C code. It also counts there how many of these structs are made and closed. Each time:
- `main` has to go on, and the exit code must not be 0,
- `catch_panic` has to say what happened,
- everything that was made has to close, and only once,
- tasks that wait for the one that crashed have to go on, because its ends of the channels are gone,
- nothing may stay allocated, and the address sanitizer must not find anything. Some of the programs run without it, but with -O3.

A check that fails inside of a `close` that runs by itself, or while a `Mutex` is locked, has to end the whole program instead.

Some of the programs are so large that `kraken build` compiles them in several pieces.

Usage: crashfuzz.py <kraken> <out> <seed> <count> [-only <word>]. With `-only`, it takes only ways to run or build with this word."""
import concurrent.futures as cf, os, random, re, shutil, subprocess, sys
from collections import Counter
import fillfuzz
from ask import ask
from crashhooks import SANITIZE, compile_whole
from jobs import JOBS

HERE = os.path.dirname(os.path.abspath(__file__)); COMPARE = os.path.join(HERE, '..', '..', 'proofs', 'compare', 'compare.py')
src = open(COMPARE).read(); compare = {'__file__': COMPARE}; exec(src[:src.rindex('\nmain()')], compare); accepted, Kr = compare['accepted'], compare['Kr']

MOST = 150   # checks of one program that are tried
CATCH = '''    if sync.catch_panic({0}_void, [1, 2]) {{ print("ended") }} else {{ print("caught") }}\n'''
RESULT = '''    when sync.catch_panic({0}_list, [1, 2]) {{ none {{ print("caught") }} _ {{ print("ended") }} }}\n'''
# How `main` runs a function, and the functions that this needs.
RUNS = {
    'task': ('', '    sync.spawn({0})\n    sync.wait_all(-1)\n'),
    'thread': ('', '    sync.spawn_os({0})\n    sync.wait_all(-1)\n'),
    'catch': ('fn {0}_void(_n: [int]) {{ {0}() }}\n', CATCH),
    'catch a result': ('fn {0}_list(n: [int]) -> [int] {{\n    {0}()\n    return n\n}}\n', RESULT),
    'catch in a task': ('fn {0}_void(_n: [int]) {{ {0}() }}\nfn {0}_task(n: [int]) {{\n' + CATCH + '    print("the task goes on", n.len())\n}}\n', '    sync.spawn1({0}_task, [1, 2])\n    sync.wait_all(-1)\n'),
    # A crash after `catch_panic` has to end the program here, as before it.
    'catch in a close': ('fn {0}_void(_n: [int]) {{ {0}() }}\nstruct Late_{0} {{\n    a: [int]\n    b: int\n    auto fn close(self) {{\n        print("closes Late")\n    ' + CATCH + '        check(1)\n    }}\n}}\n'
                         'fn {0}_task(n: [int]) {{\n    if n.len() > 0 {{\n        let late = Late_{0}(a: n, b: 1)\n        print(late.a.len())\n    }}\n    print("the task goes on")\n}}\n', '    sync.spawn1({0}_task, [1, 2])\n    sync.wait_all(-1)\n'),
    'catch with a lock': ('fn {0}_void(_n: [int]) {{ {0}() }}\nfn {0}_held(list: &mut [int]) {{\n' + CATCH + '    check(1)\n    list.push(1)\n}}\n'
                          'fn {0}_task(m: sync.Mutex[[int]]) {{\n    m.update({0}_held)\n    print("the task goes on")\n}}\n', '    let m_{0} = sync.mutex([1, 2])\n    sync.spawn1({0}_task, m_{0}.clone_handle())\n    sync.wait_all(-1)\n'),
    'catch in a catch': ('fn {0}_list(n: [int]) -> [int] {{\n    {0}()\n    return n\n}}\nfn {0}_outer(n: [int]) -> str {{\n' + RESULT + '    return str("outer")\n}}\n', '    when sync.catch_panic({0}_outer, [3]) {{ none {{ print("no result") }} _ {{ print("the outer one goes on") }} }}\n'),
}
BUILDS = {'whole': SANITIZE + ['-O1'], 'whole, fast': ['-O3'], 'pieces': ['--debug'], 'pieces, fast': ['--release']}
# `main` could call these, but it doesn't. The program is large enough for several pieces then.
PADS = ''.join(f'fn pad{i}(n: int) -> int {{\n    check(n)\n    return n + {i}\n}}\n' for i in range(70)) + 'fn pads() {\n' + ''.join(f'    print(pad{i}(1))\n' for i in range(70)) + '}\n'

def program(text, names, way, large):
    """The program, but its functions `names` run in this way, with a check before each statement."""
    text = re.sub(r'(?m)^( +)(?=(?:let|return|fail|if|while|for|when|break|continue)\b|print\()', r'\1check(1)\n\1', text); more, call = RUNS[way]
    main = 'fn main() {\n' + ('    let none_here: [int] = []\n    if none_here.len() > 0 { pads() }\n' if large else '') + ''.join(call.format(n) for n in names) + '    sync.wait_all(-1)\n    print("main goes on")\n}\n'
    has = '\nimport "std/sync"\n' in '\n' + text
    return ('' if has else 'import "std/sync"\n') + text + 'fn check(n: int) { assert(n != 0) }\n' + (PADS if large else '') + ''.join(more.format(n) for n in names) + main

def closing(f, seed):
    """A program of closefuzz.py, or why there is none. Its lists have items: closing an empty one twice, or never, does nothing. With
    items, fewer programs stop early too, because of a missing item."""
    p = accepted(KRAKEN, f, seed, True, False)
    if isinstance(p, str): return p, None
    text = Kr(p, True).text()[0]; assert text.count('\nfn main() {') == 1
    text = re.sub(r'(?m)(: \[int\] = )\[\]$', r'\1[7, 8]', text); text = re.sub(r'(?m)(: \[\[int\]\] = )\[\]$', r'\1[[7], [8, 9]]', text)
    return text.replace('\nfn main() {', '\nfn start() {'), ['start']

def filled(f, seed):
    """A program with functions of fillfuzz.py. In one that starts tasks itself, another task could wait for the one that crashed."""
    r = random.Random(seed); cases = []; pairs = [p for p in fillfuzz.PAIRS if p[0] not in ('spawn', 'park', 'server')]
    while len(cases) < 8:
        c = fillfuzz.Case(random.Random(r.random()), len(cases), r.choice(pairs))
        if fillfuzz.alone(KRAKEN, f[:-3] + '_', seed, c, Counter()) == '': cases.append(c)
    text = fillfuzz.program(cases)[0]; return text[:text.index('\nfn main() {') + 1], [f'go{c.i}' for c in cases]

WAITING = '''import "std/sync"
struct Job {
    a: [int]
    b: int
    auto fn close(self) { print("closes Job") }
}
struct Ends {
    a: sync.Receiver[Job]
    b: sync.Sender[Job]
    seen: sync.Mutex[[int]]
    with: sync.Shared[[int]]
    auto fn close(self) { print("closes Ends") }
}
struct Source {
    b: sync.Sender[Job]
    seen: sync.Mutex[[int]]
    auto fn close(self) { print("closes Source") }
}
struct Loop {
    a: Job
    again: sync.Sender[Loop]?
}
struct Ask {
    a: sync.Sender[Job]
    b: Job
    auto fn close(self) { print("closes Ask") }
}
fn note(list: &mut [int], n: int) {
    let more = [n]
    list.push(more[0])
}
fn noted(list: &mut [int], n: int) -> [int] {
    let more = [n, list.len() as int]
    list.push(n)
    return more
}
fn change(j: Job) -> Job {
    let k = j.b * 10 + 1
    let list = [k, j.a.len() as int]
    return Job(a: list, b: k)
}
fn look(j: &Job) -> Job {
    let k = j.b * 10 + 1
    return Job(a: [k], b: k)
}
fn answer(q: Ask) {
    let r = look(&q.b)
    print(q.a.send(r))
}
fn wait_for() -> int {
    let n = [-1]
    return n[0]
}
fn push(s: &sync.Sender[Job], job: Job) -> bool {
    let mut mine = job
    while true {
        s.try_send(mine) else no {
            when no {
                Full(back) {
                    mine = back
                    sync.yield_now()
                    continue
                }
                TimedOut(back) {
                    print("WRONG", back.b)
                    return false
                }
                NoReceiver(back) {
                    print("not sent", back.b)
                    return false
                }
            }
        }
        return true
    }
    return false
}
fn give(s: &sync.Sender[Job], job: Job) -> bool {
    let n = job.b
    s.send_timeout(job, wait_for()) else no {
        let back = no.value()
        if back.b != n { print("WRONG") }
        return false
    }
    return true
}
fn soon(s: &sync.Sender[Job], job: Job) -> bool {
    let mut mine = job
    while true {
        s.send_timeout(mine, 1) else no {
            when no {
                TimedOut(back) {
                    mine = back
                    continue
                }
                _ { return false }
            }
        }
        return true
    }
    return false
}
fn feed(e: Source) {
    for i in 1..ITEMS {
        let job = Job(a: [i], b: i)
        if !SEND(e.b, job) { break }
    }
}
'''
# What a task does with `job` to get `next`.
STEPS = {
    'plain': '        let next = change(job)\n',
    'catch': '        let next = sync.catch_panic(change, job) else { continue }\n',
    # The other task has the only sender. If it crashes, `recv` gives none.
    'ask': '        let back = sync.channel[Job](1)\n        sync.SPAWN1(answer, Ask(a: back.sender, b: job))\n        let next = back.receiver.recv() else { continue }\n',
    'ask with a clone': '        let back = sync.channel[Job](1)\n        sync.SPAWN1(answer, Ask(a: back.sender.clone_handle(), b: job))\n        back.sender.close()\n        let next = back.receiver.recv() else { continue }\n',
    # This task has a sender too, so `recv` would wait forever after a crash.
    'late': '        let back = sync.channel[Job](1)\n        sync.SPAWN1(answer, Ask(a: back.sender.clone_handle(), b: job))\n        let next = back.receiver.recv_timeout(200) else { continue }\n',
    # The channel has a sender of itself in it. Some of what was sent is still there at the end.
    'loop': '''        let ring = sync.channel[Loop](3)
        ring.sender.send(Loop(a: change(job), again: ring.sender.clone_handle()))
        for _ in 0..EXTRA { ring.sender.send(Loop(a: Job(a: [7], b: 7), again: ring.sender.clone_handle())) }
        ring.sender.close()
        let first = ring.receiver.recv() else { continue }
        let again = first.again else { continue }
        again.send(Loop(a: first.a, again: none))
        for _ in 0..EXTRA {
            let other = ring.receiver.recv() else { break }
            print(other.a.b)
        }
        let last = ring.receiver.recv() else { continue }
        if last.again.is_some() { print("WRONG") }
        let next = last.a
''',
}
# How a value is sent. All but `send` give it back if nobody can take it any more.
SENDS = ['X.send(Y)', 'X.send(Y)', 'push(&X, Y)', 'give(&X, Y)', 'soon(&X, Y)']
def sending(r, text): return re.sub(r'SEND\(([\w.]+), (\w+)\)', lambda m: r.choice(SENDS).replace('X', m[1]).replace('Y', m[2]), text)
AROUND = ['', '        sync.yield_now()\n', '        sync.sleep_ms(1)\n', '        e.seen.update_with(job.b, note)\n', '        let pair = e.seen.with_lock_with(job.b, noted)\n        print(pair.len())\n',
          '        e.seen.set([job.b, job.b])\n', '        let old = e.seen.swap([job.b])\n        print(old.len() > 9)\n', '        print(e.with.get()[0])\n']

def waiting(f, seed):
    """Tasks and threads in a row. Each takes values from the one before it, and gives them to the next one. The function itself is the last one.
    Each has only the ends that it needs, so all of them end when the first one does, or when one of them crashes."""
    r = random.Random(seed); steps = [r.choice(list(STEPS)) for _ in range(r.randint(1, 4))]; items = r.randint(2, 5); spawn = lambda: r.choice(['spawn', 'spawn', 'spawn_os']); text = WAITING.replace('ITEMS', str(items + 1))
    for i, s in enumerate(steps):
        text += f'fn step{i}(e: Ends) {{\n    while true {{\n        let job = e.a.{r.choice(["recv()", "recv()", "recv_timeout(-1)"])} else {{ break }}\n{r.choice(AROUND)}{STEPS[s].replace("SPAWN", spawn()).replace("EXTRA", str(r.randint(0, 2)))}'
        text += '        if !SEND(e.b, next) { break }\n    }\n}\n'
    text = sending(r, text); n = len(steps) + 1; lines = []; after = []; twice = False
    def end(name, clone):
        """This end of a channel, or a clone of it. Then the first one has to close, because the others wait until all are gone."""
        if not clone: return name
        close = r.choice([f'    {name}.close()\n', f'    if true {{ let _last = {name} }}\n'])
        if close not in after and not any(name in a for a in after): after.append(close)
        return f'{name}.clone_handle()'
    lines.append(f'    sync.{spawn()}1(feed, Source(b: {end("c0.sender", r.random() < .5)}, seen: seen.clone_handle()))\n')
    for i in range(n - 1):
        # Two tasks can do the same step. The order of the answers is not known then.
        tasks = r.choice([1, 1, 1, 2]); twice = twice or tasks > 1; a, b = r.random() < .5 or tasks > 1, r.random() < .5 or tasks > 1
        for _ in range(tasks): lines.append(f'    sync.{spawn()}1(step{i}, Ends(a: {end(f"c{i}.receiver", a)}, b: {end(f"c{i + 1}.sender", b)}, seen: seen.clone_handle(), with: conf.clone_handle()))\n')
    text += 'fn start() {\n    let seen: sync.Mutex[[int]] = sync.Mutex.new([])\n    let conf: sync.Shared[[int]] = sync.Shared.new([4, 5])\n' + ''.join(f'    let c{i}: sync.Channel[Job] = {r.choice(["sync.Channel.new", "sync.channel"])}({r.randint(1, 3)})\n' for i in range(n))
    text += '    let mut got: [int] = []\n'
    r.shuffle(lines); r.shuffle(after)
    want = [int(str(i) + '1' * len(steps)) for i in range(1, items + 1)]
    # The answers have to come in the right order, but those of jobs that crashed are missing.
    text += ''.join(lines + after) + f'''    while true {{
        let job = c{n - 1}.receiver.recv() else {{ break }}
        got.push(job.b)
    }}
    if !c{n - 1}.receiver.has_ended() {{ print("WRONG") }}
{"    sort(&mut got)" if twice else ""}
    let want = {want}
    let mut at: usize = 0
    for v in got {{
        while at < want.len() && want[at] != v {{ at += 1 }}
        if at == want.len() {{
            print("WRONG")
            break
        }}
        at += 1
    }}
    if got.len() != want.len() {{ print("{'fewer, maybe because of the time' if 'late' in steps else 'fewer'}") }}
}}
'''
    return ('import { sort } from "std/collections"\n' if twice else '') + text, ['start']

def build(f, b, how):
    """Gives what went wrong."""
    if how.startswith('whole'):
        q, wrong = ask(KRAKEN, 'emit-c', f)
        return wrong or (f'REFUSED {q.stderr[:200]}' if q.returncode else compile_whole(q.stdout, b, BUILDS[how]))
    # Pieces that are the same are in the cache, with the changes for this script.
    env = {**os.environ, 'PATH': f'{OUT}/bin:' + os.environ['PATH'], 'KR_CLANG': shutil.which('clang'), 'KRAKEN_NO_PCH': '1', 'XDG_CACHE_HOME': f'{OUT}/cache {how}'}
    if how == 'pieces': env['KR_SAN'] = '1'
    q = subprocess.run([KRAKEN, 'build', f, '-o', b, *BUILDS[how]], capture_output=True, text=True, errors='replace', env=env)
    return f'C ERROR {q.stderr[:300]}' if q.returncode else ''

def prepare(kraken, out):
    """For `build`: the compiler, and the folder for the programs."""
    global KRAKEN, OUT
    KRAKEN, OUT = kraken, out; os.makedirs(OUT + '/bin', exist_ok=True)
    open(OUT + '/bin/clang', 'w').write(f'#!/bin/sh\nexec "{sys.executable}" "{HERE}/crashhooks.py" "$@"\n'); os.chmod(OUT + '/bin/clang', 0o755)

def go(b, n):
    try: return subprocess.run([b], capture_output=True, text=True, errors='replace', timeout=60, env={**os.environ, 'KR_FAIL_AT': str(n)})
    except subprocess.TimeoutExpired: return None

def judge(x, n, kind, way, count):
    """What is wrong with a run where check `n` failed, or with a run without that if `n` is 0. `kind`: the function that made the program.
    `count`: how many functions `main` runs."""
    if x is None: return 'does not end'
    bad = re.findall(r'(?:ERROR: |runtime error: ).*', x.stderr)
    if bad: return bad[0][:200]
    # `print` writes the line break after the text, so the lines of two threads can be mixed, but not the texts.
    says = x.stdout.count; on = 'main goes on' in x.stdout; crashed = x.stderr.count('kraken panic')
    if re.search('CRASH (in close|with a lock)', x.stderr): return 'main goes on after a crash in a close or with a lock' if on or not x.returncode else ''
    if not on: return f'main does not go on, exit {x.returncode} {x.stderr[:120]!r}'
    # Maps have a random order, so a run can have fewer checks than the first one.
    if n and not crashed and int(re.search(r'CHECKS (\d+)', x.stderr).group(1)) >= n: return 'the message is missing'
    if bool(crashed) != bool(x.returncode): return f'the exit code is {x.returncode}'
    caught = says('caught')   # in `waiting`, another task can crash
    if way.startswith('catch') and (caught + says('ended') != count or caught > crashed or caught < crashed and kind != waiting): return f'{crashed} of {count} crashed, but catch_panic says {caught}'
    if 'the task goes on' in RUNS[way][0] and says('the task goes on') != count: return 'a task does not go on'
    if way == 'catch in a catch' and says('the outer one goes on') != count: return 'the outer catch_panic has no result'
    if 'WRONG' in x.stdout: return 'wrong answer'
    if not n and 'fewer\n' in x.stdout: return 'answers are missing'
    if kind == filled: return ''.join(re.findall('LEAKED.*', x.stderr))
    if not n and says('closes ') != int(re.search(r'CLOSED (\d+)', x.stderr).group(1)): return 'this script counts wrong'
    return '; '.join(re.findall('UNEVEN.*|LEAKED.*', x.stderr))

def one(seed):
    """What went wrong, the number of checks that failed on purpose, how many of these had to end the program, and how the program ran."""
    r = random.Random(seed); f = f'{OUT}/{seed}.kr'; b = f[:-3]; makes = [closing, filled, waiting]
    ways = lambda makes: [x for m in makes for w in RUNS for h in BUILDS if ONLY in f'{m.__name__}, {w}, {h}' and (x := (m, w, h))]
    make, way, how = r.choice(ways([makes[seed % 3]]) or ways(makes))
    text, names = make(f, seed); tried = ends = 0; kind = f'{make.__name__}, {way}, {how}'
    if not names: return [text], 0, 0, kind
    open(f, 'w').write(program(text, names, way, how.startswith('pieces'))); w = build(f, b, how)
    if w: return [f'{f} [{kind}] {w}'], 0, 0, kind
    x = go(b, 0); w = judge(x, 0, make, way, len(names)); m = x and re.search(r'CHECKS (\d+)', x.stderr); bads = [f'WITHOUT A CRASH ON PURPOSE {f} [{kind}] {w}'] if w else []
    numbers = range(1, int(m.group(1)) + 1 if m else 1)
    for n in sorted(r.sample(numbers, min(MOST, len(numbers)))):
        x = go(b, n); w = judge(x, n, make, way, len(names)); tried += 1; ends += bool(x and 'CRASH outside' not in x.stderr)
        if w: bads.append(f'CHECK {n} of {f} [{kind}] {w}')
        if len(bads) > 2: break
    for e in (b, b + '.c') + (() if bads else (f,)):
        if os.path.exists(e): os.remove(e)
    return bads, tried, ends, kind

def main():
    global ONLY
    prepare(*map(os.path.abspath, sys.argv[1:3])); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4])
    ONLY = sys.argv[sys.argv.index('-only') + 1] if '-only' in sys.argv else ''
    tried = ends = bad = 0; kinds = Counter()
    with cf.ThreadPoolExecutor(JOBS) as ex:
        for seed, (bads, t, e, kind) in zip(range(SEED, SEED + COUNT), ex.map(one, range(SEED, SEED + COUNT))):
            tried += t; ends += e; bad += bool(bads); kinds[kind] += bool(t)
            for x in bads: print(seed, x, flush=True)
    if '-v' in sys.argv: print(dict(kinds))
    print(f'{sum(kinds.values())} of {COUNT} programs ran, {tried} checks failed on purpose, {ends} of them had to end the program; {bad} programs with a problem')

if __name__ == '__main__': main()
