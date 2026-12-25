"""Random programs written twice: with plain calls, and with the same calls through function values.
The compiler must find the same mistakes in both. usage: fnfuzz.py <kraken> <out> <seed> <count> [-r run the accepted ones]"""
import os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
src = open(os.path.join(HERE, '..', '..', 'proofs', 'compare', 'compare.py')).read()
exec(src[:src.rindex('\nmain()')])
from padfuzz import run

def fn_type(f):
    """The type of a function, with the same `from` lists as its signature."""
    q = lambda k: said(f.lists and f.lists[k])
    ps = ', '.join(f'{n}: {kr(t)}{sources(f, n, t)}' for n, t in f.params)
    return f"fn({ps}){' -> ' + kr(f.ret) + q('return') if f.ret else ''}{' fails ' + kr(f.err) + q('fail') if f.err else ''}"

class ByValue(Kr):
    """Every call goes through a function value: a variable, a list, a struct field, or the result of a call."""
    def __init__(s, prog, seed): s.r = random.Random(seed); s.k = 0; s.name = {}; super().__init__(prog)
    def called(s, n): return f"{s.name[id(n)]}({', '.join(n[3])})"
    def block(s, b, d):
        for n in b:
            if n[0] in ('call', 'fcall'):
                f = n[2]; s.k += 1; g = f'g{s.k}'; way = s.r.choice(['typed', 'plain', 'list', 'field', 'result'])
                make = {'typed': f'let {g}: {fn_type(f)} = {f.name}', 'plain': f'let {g} = {f.name}', 'list': f'let {g} = [{f.name}, {f.name}]',
                        'field': f'let {g} = Has_{f.name}(call: {f.name})', 'result': ''}[way]
                if make: s.out(d, make)
                s.name[id(n)] = {'typed': g, 'plain': g, 'list': f'{g}[1]', 'field': f'{g}.call', 'result': f'get_{f.name}()'}[way]
            super().block([n], d)
    def helpers(s, prog):
        return ''.join(f'struct Has_{f.name} {{\n    call: {fn_type(f)}\n}}\nfn get_{f.name}() -> {fn_type(f)} {{\n    return {f.name}\n}}\n' for f in prog.fns)

KNOWN = "can't be used as a value, because its type can't say that it may return or store a pointer into its `&mut` parameter"
def check(source, f, more=''):
    text, base = source.text(); open(f, 'w').write(text + more)
    try: c = subprocess.run([KRAKEN, 'check', f], capture_output=True, text=True, timeout=20)
    except subprocess.TimeoutExpired: return 'CRASH', f'the checker gave no answer in 20 s for {f}'
    if c.returncode not in (0, 1) or 'panicked' in c.stderr: return 'CRASH', c.stderr[:300]
    es = [(m, source.at.get(int(l) - base)) for m, l in re.findall(r'error: (.*)\n\s*--> [^\n]*?:(\d+):\d+', c.stderr)]
    return ('CRASH', 'refused without an error') if c.returncode and not es else (es, '')
def make(sd):
    ast = Gen.whole(sd); same = calls = 0; fa, fb = f'{OUT}/{sd}_a.kr', f'{OUT}/{sd}_b.kr'
    (shorten if sd % 2 else one_way)(ast, random.Random(sd + 1)); narrow(ast, random.Random(sd + 4))
    for k in range(90):
        a, b = Kr(ast), ByValue(ast, sd); ea, ta = check(a, fa); eb, tb = check(b, fb, b.helpers(ast))
        if 'CRASH' in (ea, eb): return sd, f'CRASH {ta or tb}', same, calls
        ga, gb = {id(n) for _, n in ea}, {id(n) for _, n in eb}
        if ga != gb or None in [n for _, n in ea + eb]:   # an error outside every statement is one in the added lines
            # The compiler refuses some functions as a value although nothing is wrong: their result has no `from`, and they have a
            # parameter without pointers. That is a known bug, and safe. Take this out when it is fixed.
            if any(KNOWN in m for m, _ in eb): return sd, 'known refusal', same, calls
            only = lambda es, g: ' | '.join(sorted({m for m, n in es if id(n) not in g}))[:300]
            return sd, f'DIFF\n  plain: {only(ea, gb)}\n  by value: {only(eb, ga)}', same, calls
        same += 1; calls = b.k
        if not ea:
            s = run(KRAKEN, fb, 3)[0] if RUN and calls else 'ok'
            if s in ('ok', 'ran', 'panic', 'endless loop'): os.remove(fa); os.remove(fb)
            return sd, s, same, calls
        ast = repair(ast, ea, k)
    return sd, 'not finished', same, calls

if __name__ == '__main__':
    KRAKEN, OUT = map(os.path.abspath, sys.argv[1:3]); SEED, COUNT = int(sys.argv[3]), int(sys.argv[4]); RUN = '-r' in sys.argv
    os.makedirs(OUT, exist_ok=True)
    with cf.ThreadPoolExecutor(6) as ex: rs = list(ex.map(make, range(SEED, SEED + COUNT)))
    print(dict(Counter(r[1].split('\n')[0][:12] for r in rs)), '|', sum(r[2] for r in rs), 'pairs compared,', sum(r[3] for r in rs), 'calls by value in the final programs')
    for r in rs:
        if r[1] not in ('ok', 'ran', 'panic', 'endless loop', 'not finished', 'known refusal'): print(r[0], r[1])
