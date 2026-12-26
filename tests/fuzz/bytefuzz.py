"""Random programs written three times: with `&str`, with `&[u8]` made by `.bytes()`, and with a `&u8` to the first byte. The
compiler must find the same mistakes in all of them. usage: bytefuzz.py <kraken> <out> <seed> <count>"""
import os, sys
from jobs import JOBS
HERE = os.path.dirname(os.path.abspath(__file__))
src = open(os.path.join(HERE, '..', '..', 'proofs', 'compare', 'compare.py')).read()
args = sys.argv; sys.argv = [args[0], '-b']; exec(src[:src.rindex('\nmain()')]); sys.argv = args
from ask import ask
from padfuzz import run

def check(ast, f, as_bytes):
    """The errors, each with its statement, or None and what is wrong."""
    now.bytes = as_bytes; source = Kr(ast); text, base = source.text(); open(f, 'w').write(text); c, wrong = ask(KRAKEN, 'check', f)
    if wrong: return None, wrong
    return [(m, source.at.get(int(l) - base)) for m, l in messages(c.stderr)], ''
def make(sd):
    ast = Gen.whole(sd, sd % 2 == 0); same = 0; ways = {'&str': False, '&[u8]': True, '&u8': 'one'}; files = {w: f'{OUT}/{sd}_{k}.kr' for k, w in enumerate(ways)}
    (shorten if sd % 4 < 2 else one_way)(ast, random.Random(sd + 1)); methods(ast, random.Random(sd + 2)); narrow(ast, random.Random(sd + 4))
    def done(end): [os.remove(f) for f in files.values()]; return sd, '', same, end
    for k in range(90):
        found = {}
        for w, how in ways.items():
            found[w], wrong = check(ast, files[w], how)
            if wrong: return sd, wrong, same, False
        at = {w: {id(n) for _, n in es} for w, es in found.items()}; es = found['&str']
        for w in ways:
            if at[w] == at['&str'] and None not in [n for _, n in found[w]]: continue
            only = lambda a, b: ' | '.join(sorted({m for m, n in found[a] if n is None or id(n) not in at[b]}))[:300]
            return sd, f'DIFFERENT ERRORS {files["&str"]} {files[w]}\n  &str: {only("&str", w)}\n  {w}: {only(w, "&str")}', same, False
        same += 1
        if not es:
            for w in ('&[u8]', '&u8'):
                s = run(KRAKEN, files[w], 3)[0]
                if s not in ('ran', 'panic', 'endless loop'): return sd, f'MEMORY {s} {files[w]}', same, False
            return done(True)
        ast = repair(ast, es, k)
    return done(False)

if __name__ == '__main__':
    KRAKEN, OUT = map(os.path.abspath, sys.argv[1:3]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); os.makedirs(OUT, exist_ok=True)
    with cf.ThreadPoolExecutor(JOBS) as ex: rs = list(ex.map(make, range(SEED, SEED + COUNT)))
    for sd, w, *_ in rs:
        if w: print(sd, w)
    print(f'{sum(r[3] for r in rs)} of {COUNT} programs compared to the end, {sum(r[2] for r in rs)} versions with the same errors; {sum(bool(r[1]) for r in rs)} programs with a problem')
