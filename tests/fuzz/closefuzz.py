"""Random programs where some structs have an `auto fn close(self)`. Each one is trimmed until the compiler accepts it, then
it runs with the address sanitizer and a count of what was never freed.

Every such struct prints a line when it is made and another one when it closes, so a value that closes twice or never is
found too. With `-l`, the program also goes through the proven checker, and has to close everything in the order that the
proof's model of the language says.

usage: closefuzz.py <kraken> <out> <seed> <count> [-l <the compare binary>]"""
import concurrent.futures as cf, os, subprocess, sys
from collections import Counter
from padfuzz import run
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'proofs', 'compare', 'compare.py')).read()
exec(src[:src.rindex('\nmain()')])

def unordered(t, seen=()):
    """Closing has no fixed order inside a map, or inside a type that contains itself."""
    if t in seen: return True
    if t[0] == 'k': return closing(t)
    return t[0] not in 'irm' and closing(t) and any(unordered(u, seen + (t,)) for u in ([t[1]] if t[0] == 'o' else fields(t)))
def types(p):
    """The type of every value that is kept somewhere in the program."""
    for f in [*p.close.values(), *p.fns]: yield from [t for _, t in f.params] + [t for t in (f.ret, f.err) if t]
    for b in p.bodies():
        for n in nodes(b):
            if n[0] == 'let': yield n[2]
            if n[0] == 'pop': yield n[2]
def judge(p, f, lean):
    """What went wrong with an accepted program, or how it ended, and what closed."""
    source = Kr(p, True); open(f, 'w').write(source.text()[0]); names = list(p.close)
    if subprocess.run([KRAKEN, 'check', f], capture_output=True).returncode: return 'CRASH printing a line made the compiler refuse it', []
    s, out = run(KRAKEN, f); lines = out.split('\n'); closed = [l[7:] for l in lines if l[:7] == 'closes ']
    if s == 'known': return s, []
    if s not in ('ran', 'panic'): return ('CRASH never ends' if s == 'endless loop' else s), closed
    made, ended = Counter(l[6:] for l in lines if l[:6] == 'makes '), Counter(closed)
    if s == 'ran' and source.sure and made != ended: return f'DIFF makes {dict(made)}, but closes {dict(ended)}', closed
    if not lean: return s, closed
    x = prove(lean, [p])[0].strip().split(' ')
    if x[0] not in ('accept', 'reject') or x[1] in ('fault', 'leak'): return 'DIFF the proof says ' + ' '.join(x)[:300], closed
    if s == 'ran' and x[1] == 'clean':
        want = [names[int(k)] for k in x[2].split(',') if k] if len(x) > 2 else []
        if sorted(want) != sorted(closed) or want != closed and not any(map(unordered, types(p))):
            return f'DIFF closes {" ".join(closed)}, but the proof says {" ".join(want)}', closed
    elif s == 'ran' and x[1] == 'stop' or s == 'panic' and x[1] == 'clean': return f'DIFF {s}, but the proof says {x[1]}', closed
    return (s if x[0] == 'accept' else 'refused by the proof ' + ' '.join(x)[:300]), closed
def one(seed):
    f = f'{OUT}/{seed}.kr'; p = accepted(KRAKEN, f, seed, True, seed % 4 == 0)
    if isinstance(p, str): return seed, p, []
    s, closed = judge(p, f, LEAN)
    if s in ('ran', 'panic', 'known'): os.remove(f)
    return seed, s, closed

if __name__ == '__main__':
    KRAKEN, OUT = map(os.path.abspath, sys.argv[1:3]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4])
    LEAN = os.path.abspath(sys.argv[sys.argv.index('-l') + 1]) if '-l' in sys.argv else None
    os.makedirs(OUT, exist_ok=True); try_slices(KRAKEN, OUT)
    with cf.ThreadPoolExecutor(6) as ex: rs = list(ex.map(one, range(SEED, SEED + COUNT)))
    for seed, s, _ in rs:
        if s not in ('ran', 'panic', 'known'): print(seed, s)
    print(dict(Counter(s.split(' ')[0] for _, s, _ in rs)), '|', len(rs), 'programs,', sum(len(c) for _, _, c in rs), 'values closed')
