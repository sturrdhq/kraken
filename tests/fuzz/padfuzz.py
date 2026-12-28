"""Random programs with branches, each written twice: as it is, and with unused variables such as `let pad1 = 0`
in some of its blocks. That can't change what a program does, so the compiler must give the same errors for both.
usage: padfuzz.py <kraken> <out> <seed> <count> [-r run the accepted ones]"""
import concurrent.futures as cf, os, random, re, subprocess, sys
from collections import Counter
from ask import QUIET, ends, lost
from jobs import JOBS

TRACK = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'tools', 'track.h')
HEAD = 'struct W { r: &mut [int] }\nstruct R { e: &int }\n'
PAD = '@'     # a line where unused variables can go

class Gen:
    """`env` has the variables in reach and their kinds: L [int], M &mut [int], MM &mut &mut [int], W, E &int, R."""
    def __init__(g, r): g.r = r; g.n = 0; g.left = r.randint(5, 11)
    def new(g, p): g.n += 1; return f'{p}{g.n}'
    def pick(g, env, kind):
        q = [v for v, k in env if k == kind]; return g.r.choice(q) if q else None
    def one_of(g, env, forms):
        q = [(g.pick(env, k), text) for k, text in forms]; return g.r.choice([text.format(v) for v, text in q if v])
    def list_ptr(g, env): return g.one_of(env, [('L', '&mut {}'), ('L', '&mut {}'), ('M', '&mut *{}'), ('MM', '&mut **{}'), ('W', '&mut *{}.r')])
    def item_ptr(g, env): return g.one_of(env, [('L', '&{}[0]'), ('M', '&{}[0]'), ('E', '{}'), ('E', '&*{}'), ('R', '{}.e'), ('W', '&{}.r[0]')])
    def block(g, env, d, value=None, leave=False):
        env = list(env); o = [PAD]
        for _ in range(g.r.randint(0 if value else 1, 3)):
            if g.left > 0: o += g.stmt(env, d)
        if leave: o.append('return')
        if value: o.append(value(env))
        return ['    ' + l for l in o]
    def branches(g, env, d, value=None):
        r = g.r; c = r.randint(0, 1); x = r.random(); a, b = x < .15, .15 <= x < .36   # which branch leaves the function
        a = g.block(env, d + 1, None if a else value, a); b = g.block(env, d + 1, None if b else value, b)
        if r.random() < .7: return [f'if c == {c} {{'] + a + ['} else {'] + b + ['}']
        arms = [('1', a)] + [('2', g.block(env, d + 1, value))] * (r.random() < .4) + [('_', b)]
        return ['when c {'] + [l for k, body in arms for l in [f'    {k} {{'] + ['    ' + l for l in body] + ['    }']] + ['}']
    def let(g, env, prefix, kind, text):
        v = g.new(prefix); env.append((v, kind)); return [text.format(v)]
    def stmt(g, env, d):
        r = g.r; g.left -= 1; k = r.random(); m = g.pick(env, 'M'); e = g.pick(env, 'E'); lists = '&mut [int]'
        if k < .10: return g.let(env, 'n', 'L', f'let mut {{}} = [{r.randint(1, 9)}, 7]')
        if k < .22: return g.let(env, 'q', 'M', f'let mut {{}}: {lists} = {g.list_ptr(env)}')
        if k < .28 and m: return g.let(env, 'r', 'MM', f'let mut {{}} = &mut {m}')
        if k < .33: return g.let(env, 'w', 'W', f'let mut {{}} = W(r: {g.list_ptr(env)})')
        if k < .43: return g.let(env, 'e', 'E', f'let mut {{}}: &int = {g.item_ptr(env)}')
        if k < .46: return g.let(env, 'h', 'R', f'let mut {{}} = R({g.item_ptr(env)})')
        if k < .56 and m: return [f'{m} = {g.list_ptr(env)}']
        if k < .62 and e: return [f'{e} = {g.item_ptr(env)}']
        if k < .72: return [f'{g.pick(env, r.choice("LLM"))}.push({r.randint(1, 9)})']
        if k < .76: return [f'{g.pick(env, "L")} = [3, 4]']
        if k < .84 or d >= 3: return [f'print(*{g.item_ptr(env)})'.replace('*&*', '*').replace('*&', '')]
        if k < .93: return g.branches(env, d)
        if k < .985:
            value, kind, t = (g.list_ptr, 'M', lists) if k < .96 else (g.item_ptr, 'E', '&int')
            x = g.branches(env, d, value); x[0] = g.let(env, 'v', kind, f'let mut {{}}: {t} = ')[0] + x[0]; return x
        return ['while true {'] + g.block(env, d + 1) + ['    break', '}']
    def program(g):
        r = g.r; env = [('a', 'L'), ('b', 'L'), ('p', 'M')]
        o = ['let mut a = [1, 2]', 'let mut b = [3, 4]', 'let mut p: &mut [int] = &mut a']
        while g.left > 0: o += g.stmt(env, 0)
        if r.random() < .7: o += g.branches(env, 0)
        for _ in range(r.randint(1, 3)): g.left = 1; o += g.stmt(env, 9)
        v, k = r.choice(env); o.append(f"print({dict(W='{}.r[0]', E='*{}', R='*{}.e').get(k, '{}[0]').format(v)})")
        return HEAD + 'fn f(c: int) {\n' + '\n'.join('    ' + l for l in o) + '\n}\nfn main() { f(0); f(1); f(2) }\n'

def errors(f):
    c = subprocess.run([KRAKEN, 'check', f], capture_output=True, text=True, timeout=20)
    if c.returncode not in (0, 1) or 'panicked' in c.stderr: return ['CRASH ' + c.stderr[:300]]
    es = [l for l in c.stderr.split('\n') if l.startswith('error')]
    return es if es or not c.returncode else ['CRASH refused without an error']
def run(kraken, f, seconds=20):
    """Run an accepted program with the address sanitizer, and look for memory that was never freed.
    Gives what happened, and what it printed. 'panic' is a stop by Kraken itself, such as an index out of range.
    'endless loop' means that it was still running after so many seconds."""
    t = open(f).read(); open(f + '.kr', 'w').write(ends(t))
    try: c = subprocess.run([kraken, 'emit-c', f + '.kr'], capture_output=True, text=True)
    finally: os.remove(f + '.kr')
    if c.returncode: return 'CRASH emit-c ' + c.stderr[-300:], ''
    open(f + '.c', 'w').write(c.stdout)
    c = subprocess.run(['/usr/bin/clang', '-std=c11', '-include', TRACK, *QUIET, *(['-fexceptions'] if 'needs the flag -fexceptions' in c.stdout else []), '-fwrapv', '-O1', '-fsanitize=address,undefined', '-o', f + '.bin', f + '.c', '-lm'], capture_output=True, text=True)
    if c.returncode: return 'C ERROR ' + c.stderr[:300], ''
    try: c = subprocess.run([f + '.bin'], capture_output=True, text=True, timeout=seconds, env={**os.environ, 'ASAN_OPTIONS': 'detect_leaks=0:symbolize=0'})
    except subprocess.TimeoutExpired: return 'endless loop', ''
    finally: os.remove(f + '.bin'); os.remove(f + '.c')
    if any(x in c.stderr for x in ('Sanitizer', 'LEAKED', 'runtime error')): return 'MEMORY ' + c.stderr[:300], c.stdout
    if c.returncode and 'kraken panic' not in c.stderr: return f'EXIT {c.returncode} ' + c.stderr[:300], c.stdout
    if lost(c): return 'EXIT ' + lost(c), c.stdout
    return 'panic' if c.returncode else 'ran', c.stdout.removesuffix('end\n')
def one(seed):
    r = random.Random(seed); lines = Gen(r).program().split('\n'); k = 0; padded = []
    for l in lines:
        if l.strip() != PAD: padded.append(l)
        elif r.random() < .5:
            for _ in range(r.randint(1, 3)): k += 1; padded.append(f'let pad{k} = 0')
    fa, fb = f'{OUT}/{seed}_a.kr', f'{OUT}/{seed}_b.kr'
    open(fa, 'w').write('\n'.join(l for l in lines if l.strip() != PAD)); open(fb, 'w').write('\n'.join(padded))
    a, b = errors(fa), errors(fb); crash = [e for e in a + b if e.startswith('CRASH')]
    if crash: return seed, crash[0]
    if a != b: return seed, f'DIFF\n  as it is: {a[:3]}\n  with unused variables: {b[:3]}'
    s = 'refused' if a else 'ok'
    if RUN and not a:
        (sa, ta), (s, tb) = run(KRAKEN, fa), run(KRAKEN, fb)
        if 'endless loop' in (sa, s): s = 'EXIT never. None of these programs has an endless loop'
        elif sa not in ('ran', 'panic'): s = sa
        elif s in ('ran', 'panic') and (sa, ta) != (s, tb): s = f'DIFF\n  as it is: {sa}, prints {ta[:200]!r}\n  with unused variables: {s}, prints {tb[:200]!r}'
    if s in ('refused', 'ok', 'ran', 'panic'): os.remove(fa); os.remove(fb)
    return seed, s

if __name__ == '__main__':
    KRAKEN, OUT = map(os.path.abspath, sys.argv[1:3]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); RUN = '-r' in sys.argv
    os.makedirs(OUT, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as ex: rs = list(ex.map(one, range(SEED, SEED + COUNT)))
    print(dict(Counter(s.split('\n')[0][:12] for _, s in rs)), '|', len(rs), 'pairs compared')
    for seed, s in rs:
        if s not in ('refused', 'ok', 'ran', 'panic'): print(seed, s)
