"""For crashfuzz.py. Changes the C code of a program so that one of its checks fails on purpose, and counts what is made and closed.

Run as a program, this is clang for `kraken build`, which compiles larger programs in several pieces: it changes each piece first. For
that, it is called `clang` in a folder at the start of PATH. KR_CLANG is the real one. With KR_SAN, it uses the address sanitizer."""
import os, re, subprocess, sys, tempfile, zlib
from ask import QUIET

TRACK = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'tools', 'track.h')
SANITIZE = ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
KINDS = 1 << 20   # so many that two structs of a program hardly get the same number
# `kr_trip` is asked before each check. It says yes once, for the check with the number in KR_FAIL_AT.
SHARED = f'''#define _GNU_SOURCE 1
#include <stdlib.h>
#include <stdio.h>
extern _Atomic long kr_checks, kr_made[{KINDS}], kr_closed[{KINDS}]; extern long kr_fail_at; extern char kr_closes[{KINDS}];
int* kr_closing_here(void);   /* how many automatic calls of `close` the task is in. It can move to another thread meanwhile. */
#define kr_closing (*kr_closing_here())
static inline int kr_trip(void) {{ return ++kr_checks == kr_fail_at; }}
'''
ONCE = f'''_Atomic long kr_checks, kr_made[{KINDS}], kr_closed[{KINDS}]; long kr_fail_at; char kr_closes[{KINDS}];
static void kr_count(void) {{
    long made = 0, closed = 0; for (int i = 0; i < {KINDS}; i++) if (kr_closes[i]) made += kr_made[i], closed += kr_closed[i];
    fprintf(stderr, "CHECKS %ld VALUES %ld CLOSED %ld\\n", (long)kr_checks, made, closed);
    for (int i = 0; i < {KINDS}; i++) if (kr_closes[i] && kr_made[i] != kr_closed[i]) fprintf(stderr, "UNEVEN %d made %ld closed %ld\\n", i, (long)kr_made[i], (long)kr_closed[i]);
}}
__attribute__((constructor)) static void kr_start(void) {{ char* n = getenv("KR_FAIL_AT"); if (n) kr_fail_at = atol(n); atexit(kr_count); }}
'''
# A call that ends the program because of a check in the Kraken code: its last argument is the place.
CALL = re.compile(r'\bkr_panic\w*\([^;]*(?:\bat|&kr_at_\w+\[\d+\])\);')
# A `close`, also one of a generic struct: its declaration, or the function itself. On x86-64 it gets the address of a large struct.
CLOSE = re.compile(r'^(?:[\w()]+ )*?kr_\w+close\((\w+) (?:v0|KR_ITS_OWN p0)\)( \{|;)')

def hooked(c):
    """The C code with a call of `kr_trip` in each check, and the checks where that didn't work."""
    lines = c.split('\n'); missed = []; labels = []
    for i, l in enumerate(lines):
        if not CALL.search(l) or 'KR_COLD' in l or '_Noreturn' in l or 'kr_panic_array_oob(idx, 0, at)' in l: continue   # an array without items always crashes
        up = i - 1
        if lines[up].startswith('#'):   # the same check with one call for fast code and one for the rest, between `#if` and `#endif`
            while lines[up].startswith('#') or CALL.search(lines[up]): up -= 1
        before = lines[up].strip()
        if 'if (' in l[:CALL.search(l).start()]: j = i
        elif before.endswith('{') and 'if (' in before: j = up
        elif m := re.match(r'(bb\d+):;', before): labels.append((i, m.group(1))); continue
        elif 'kr_panic_room(' in l:   # what `reserve` does if the system doesn't have so much memory: `if (kr_can_have(size)) return room;`
            j = next((k for k in range(i - 1, max(i - 9, -1), -1) if 'if (kr_can_have(' in lines[k]), None)
            if j is None: missed.append(l.strip())
            else: lines[j] = lines[j].replace('if (', 'if (!kr_trip() && ', 1)
            continue
        else: missed.append(l.strip()); continue
        if up != i - 1 and 'kr_trip()' in lines[j]: continue   # the second one of the two
        k = lines[j].rindex('if (', 0, CALL.search(l).start() if j == i else None) + 4; lines[j] = lines[j][:k] + 'kr_trip() || ' + lines[j][k:]
    for i, name in labels:   # `if (!ok) goto bb2;` somewhere before it in the same function
        j = i; found = False
        while j > 0 and lines[j] != '}':
            j -= 1
            if f'goto {name};' in lines[j] and 'if (' in lines[j] and 'else' not in lines[j]: lines[j] = lines[j].replace('if (', 'if (kr_trip() || ', 1); found = True
        if not found: missed.append(lines[i].strip())
    return '\n'.join(lines), missed

def kind(ty): return zlib.crc32(ty.encode()) % KINDS

def counted(c):
    """The C code, but it counts the structs of the program that close themselves, and knows if a task is in a `close` that runs by itself, or has a lock."""
    types = {}; own = {}; lines = c.split('\n')
    for i, l in enumerate(lines):
        # A piece only knows the functions that it calls. So each one counts what it makes, and the one with the `close` says that this kind closes.
        if (m := CLOSE.match(l)) and l.endswith('{') and 'std_F' not in l:
            n = kind(m.group(1)); lines[i] = f'__attribute__((constructor)) static void kr_closes_{n}(void) {{ kr_closes[{n}] = 1; }}\n{l} kr_closed[{n}]++;'
        elif re.search(r'\bkr_\w+close\(\*?v\);$', l): lines[i] = f'kr_closing++;\n{l}\nkr_closing--;'
        elif l == '} KrCrashes;': lines[i] = '    int closing, locks;\n} KrCrashes;'   # what the runtime keeps for each task
        # There is another one for programs that don't clean up, and those have no `KrCrashes`.
        elif re.search(r'^KR_CRASH_LINK .*\bkr_crash\(void\) \{$', l): lines[i] = 'int* kr_closing_here(void) { return &kr_crashes_here()->closing; }\n' + l + ' fprintf(stderr, "CRASH %s\\n", kr_closing ? "in close" : kr_crashes_here()->locks ? "with a lock" : "outside");'
        # This counts the locks itself. If the runtime counts them wrong, the test has to see that.
        elif re.search(r'\bkr_mutex_lock\(KrMutex m\) \{$', l): lines[i] += ' kr_crashes_here()->locks++;'
        elif re.search(r'\bkr_mutex_unlock\(KrMutex m\) \{$', l): lines[i] += ' kr_crashes_here()->locks--;'
        # A `catch_panic` counts from 0, whatever the runtime does with what it keeps for the task.
        elif l == '        run(arg);': lines[i] = '        here->closing = here->locks = 0;\n' + l
        # The lists of the tasks that wait with a time limit stay until the program ends.
        elif 'size_t room = l->room == 0 ?' in l: lines[i] += ' if (!l->room) kr_live -= 2;'
        elif l == '}': types = {}
        # A function with many values to close has them in a struct of its own, `kr_own`, and a value can be made right there.
        elif m := re.match(r'typedef struct \{ bool done\b[^;]*;(.*) \} KrOwn_(\w+);$', l): own[m.group(2)] = {v: ty for ty, v in re.findall(r' (\w+) (v\d+);', m.group(1))}
        elif m := re.search(r' KrOwn_(\w+) kr_own;$', l): types |= own[m.group(1)]
        elif m := re.match(r'\s+KR_UNUSED (\w+) (v\d+=.*);', l): types |= {v: m.group(1) for v in re.findall(r'v\d+', m.group(2))}
        # Each struct of the programs that are counted has the fields `a` and `b`.
        elif (m := re.match(r'\s+(v\d+)\.f_b = .*;$', l)) and 'std_F' not in types.get(m.group(1), 'std_F'): lines[i] += f' kr_made[{kind(types[m.group(1)])}]++;'
    c = '\n'.join(lines)
    for x in ('int closing, locks;', 'fprintf(stderr, "CRASH', '->locks++;', '->locks--;', 'here->closing = here->locks = 0;'):
        assert c.count(x) == ('KrCrashes;' in c), f'crashhooks.py has to change with the runtime: {x}'
    return c

def compile_whole(c, b, how):
    """Compile a program in one file. Gives what went wrong."""
    c, missed = hooked(counted(c)); open(b + '.c', 'w').write(SHARED + ONCE + c)
    if missed: return f'NO PLACE FOR kr_trip {missed[:3]}'
    x = subprocess.run(['clang', '-std=c11', '-fwrapv', *QUIET, '-fexceptions', '-include', TRACK, *how, b + '.c', '-o', b, '-lm', '-lpthread'], capture_output=True, text=True)
    return f'C ERROR {x.stderr[:300]}' if x.returncode else ''

def clang(args):
    real = os.environ['KR_CLANG']; more = SANITIZE if 'KR_SAN' in os.environ else []
    files = [a for a in args if a.endswith('.c')]; into = args[args.index('-I') + 1] if '-I' in args else None
    if '--version' in args: os.execv(real, [real, *args])
    with tempfile.TemporaryDirectory(prefix='kr_hook') as d:
        track = ['-DKR_TRACK_EXTERN', '-include', TRACK]
        if '-c' not in args:   # the last step gets one more file, with what all pieces share
            open(d + '/once.c', 'w').write(SHARED + ONCE)
            return subprocess.run([real, *QUIET, '-include', TRACK, '-DKR_TRACK_ONCE', d + '/once.c', *more, *args]).returncode
        header = open(into + '/kr_shared.h').read() if into else ''; missed = []
        for name, text in ([('kr_shared.h', header)] if into else []) + [(os.path.basename(f), open(f).read()) for f in files]:
            new, no = hooked(counted(text)); missed += no; open(f'{d}/{name}', 'w').write(new if name == 'kr_shared.h' else SHARED + new)
        if missed: print(f'NO PLACE FOR kr_trip {missed[:3]}', file=sys.stderr); return 1
        args = [f'{d}/{os.path.basename(a)}' if a in files else d if a == into else a for a in args]
        return subprocess.run([real, *track, *more, *args]).returncode

if __name__ == '__main__': sys.exit(clang(sys.argv[1:]))
