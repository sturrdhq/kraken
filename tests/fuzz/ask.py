"""Runs the compiler for a random test, and tells a crash or an endless loop apart from an ordinary refusal."""
import re, subprocess

def ask(kraken, what, file, limit=60):
    """Run `kraken <what> <file>`. Gives the result and what is wrong with it. That is '' if the compiler accepted the program,
    or refused it with an error."""
    try: q = subprocess.run([kraken, what, file], capture_output=True, text=True, errors='replace', timeout=limit)
    except subprocess.TimeoutExpired: return None, f'CHECKER HANGS: `{what}` gave no answer in {limit} s for {file}'
    refused = q.returncode == 1 and re.search(r'^error: ', q.stderr, re.M)
    if 'panicked' in q.stderr or q.returncode != 0 and not refused:
        return q, f'CHECKER CRASH: `{what}` ended with {q.returncode} for {file} {q.stderr[:300]}'
    return q, ''

def run(program, limit=60):
    """Run a compiled program. Gives the result and '', or None and what is wrong if it doesn't end."""
    try: return subprocess.run([program], capture_output=True, text=True, errors='replace', timeout=limit), ''
    except subprocess.TimeoutExpired: return None, f'RUN did not end in {limit} s: {program}'
