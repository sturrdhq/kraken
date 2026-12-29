"""For the random tests that write each program twice, for Kraken and for Python: both have to print the same. No program here has a mistake, so a
refused one is a problem too. A third of the programs are release builds and a third debug builds. The others are built with the memory checks of
clang, and count the blocks that nobody gave back."""
import concurrent.futures as cf, os, shutil, subprocess, sys
from ask import QUIET, ask, run
from jobs import JOBS

TRACK = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'tools', 'track.h')
CHECKED = ['clang', '-std=gnu11', '-fwrapv', *QUIET, '-O1', '-include', 'stdlib.h', '-include', TRACK, '-fsanitize=address,undefined', '-fno-sanitize-recover=all']

def python(code):
    """What the Python code prints."""
    out = []; exec(code, {'print': lambda *all: out.append(' '.join(map(str, all)))}); return out

def one(write, kraken, folder, seed):
    """Builds and runs the program with this seed. Gives how many functions were compared, how many there are, and what is wrong."""
    b = os.path.join(folder, str(seed)); f = b + '.kr'; kind = ['--release', '--debug', 'checked'][seed % 3]; kr, py = write(seed); want = python(py)
    with open(f, 'w') as file: file.write(kr)
    q, wrong = ask(kraken, 'emit-c' if kind == 'checked' else 'check', f)
    if wrong or q.returncode: return 0, len(want), [wrong or f'REFUSED {f}: {q.stderr[:300]}']
    build = [kraken, 'build', f, '-o', b, kind]
    if kind == 'checked':
        with open(b + '.c', 'w') as file: file.write(q.stdout)
        build = [*CHECKED, b + '.c', '-o', b, '-lm']
    try: q = subprocess.run(build, capture_output=True, text=True, timeout=300)
    except subprocess.TimeoutExpired: return 0, len(want), [f'BUILD did not end: {f}']
    if q.returncode or not os.path.exists(b): return 0, len(want), [f'BUILD {kind} ended with {q.returncode}, for {f} {q.stderr[:300]}']
    x, wrong = run(b)
    if wrong: return 0, len(want), [wrong]
    got = x.stdout.splitlines(); bads = [f'RESULT {kind} it printed `{a}`, and it should be `{w}`: {f}' for a, w in zip(got, want) if a != w]
    if 'LEAKED' in x.stderr: bads.append(f'{x.stderr.strip()[-60:]}: {f}')
    if x.returncode: bads.append(f'END {kind} it ended with {x.returncode} `{x.stderr.strip()[:300]}`: {f}')
    elif len(got) != len(want): bads.append(f'OUTPUT IS MISSING {kind}: {len(got)} lines and not {len(want)}: {f}')
    shutil.rmtree(b + '.dSYM', ignore_errors=True)
    for file in ([] if bads else [f, b] + [b + '.c'] * (kind == 'checked')): os.remove(file)
    return len(want), len(want), bads

def main(write):
    kraken, folder, seed, count = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]); os.makedirs(folder, exist_ok=True)
    ran = tried = bad = 0
    with cf.ThreadPoolExecutor(JOBS) as ex:
        for seed, (n, t, bads) in zip(range(seed, seed + count), ex.map(lambda seed: one(write, kraken, folder, seed), range(seed, seed + count))):
            ran += n; tried += t; bad += bool(bads)
            for x in bads: print(seed, x)
    print(f'{ran} of {tried} functions compared; {bad} programs with a problem')
