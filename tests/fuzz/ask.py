"""Runs the compiler for a random test, and tells a crash or an endless loop apart from an ordinary refusal."""
import re, subprocess

# For clang: hides its warnings, but a pointer of the wrong type is an error, as in `kraken build`. On Linux, the runtime needs
# _GNU_SOURCE, and it has to be there before the first system header.
QUIET = ['-D_GNU_SOURCE=1', '-Wno-everything', '-Werror=incompatible-pointer-types', '-Wno-incompatible-pointer-types-discards-qualifiers', '-Werror=int-conversion']

def ask(kraken, what, file, limit=60):
    """Run `kraken <what> <file>`. Gives the result and what is wrong with it. That is '' if the compiler accepted the program,
    or refused it with an error."""
    try: q = subprocess.run([kraken, what, file], capture_output=True, text=True, errors='replace', timeout=limit)
    except subprocess.TimeoutExpired: return None, f'CHECKER HANGS: `{what}` gave no answer in {limit} s for {file}'
    refused = q.returncode == 1 and re.search(r'^error: ', q.stderr, re.M)
    if 'panicked' in q.stderr or q.returncode != 0 and not refused:
        return q, f'CHECKER CRASH: `{what}` ended with {q.returncode} for {file} {q.stderr[:300]}'
    return q, ''

def ends(text):
    """The program, but `main` prints `end` at the end, also after a `return`. `lost` needs that."""
    assert text.count('fn main() {') == 1, text
    return text.replace('fn main() {', 'fn main_() {') + '\nfn main() {\n    main_()\n    print("end")\n}\n'

def lost(x):
    """What is wrong if a program ended well, but didn't print `end`. Without its output, a test can miss that an answer is wrong."""
    return 'THE END OF THE OUTPUT IS MISSING' if x.returncode == 0 and not x.stdout.endswith('end\n') else ''

def run(program, limit=60):
    """Run a compiled program. Gives the result and '', or None and what is wrong if it doesn't end."""
    try: return subprocess.run([program], capture_output=True, text=True, errors='replace', timeout=limit), ''
    except subprocess.TimeoutExpired: return None, f'RUN did not end in {limit} s: {program}'
