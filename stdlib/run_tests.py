#!/usr/bin/env python3
"""Tests the standard library in this folder.

    python3 stdlib/run_tests.py [--kraken PATH] [--seed N] [--rounds N]

It runs these checks side by side:
- `kraken fmt --check` and `kraken lint` on every .kr file
- each test_*.kr, which has to print what is after `//>` in the file
- each program in refused.txt, which has to be refused with the message after `//>`
- fuzz_driver.kr, which gets random steps. The right answers come from Python.

Programs run with the address and undefined behaviour sanitizers. The tests and the driver also run
with -O3 and a check that every freed block has the size it was made with. Memory leaks are found by
the leak sanitizer on Linux and by `leaks` on a Mac.

Each run starts from a new seed and prints it. Pass --seed to repeat a run.
"""
import argparse
import concurrent.futures
import glob
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections import deque

HERE = os.path.dirname(os.path.abspath(__file__))
MAC = sys.platform == "darwin"
BASE = ["clang", "-std=c11", "-fwrapv", "-w"]
SANITIZED = [*BASE, "-O1", "-g", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined"]
FAST = [*BASE, "-O3", "-DKR_CHECK_ALLOC_SIZE"]
PLAIN = [*BASE, "-O1", "-DKR_PLAIN_MALLOC"]
ENV = {**os.environ, "ASAN_OPTIONS": f"detect_leaks={0 if MAC else 1}"}


def run(command, cwd=HERE, timeout=120):
    try:
        p = subprocess.run(
            command, cwd=cwd, env=ENV, capture_output=True, text=True, errors="replace", timeout=timeout
        )
    except subprocess.TimeoutExpired:
        return "timed out", "", f"took longer than {timeout} seconds"
    return p.returncode, p.stdout, p.stderr


def sections(path):
    """Yields (name, program, expected) for a file of programs that each start with `=== name`."""
    for part in open(path).read().split("\n=== ")[1:]:
        name, _, body = part.partition("\n")
        lines = body.splitlines()
        code = "\n".join(line for line in lines if not line.startswith("//>")) + "\n"
        yield name, code, expected(lines)


def expected(lines):
    return [line[3:].removeprefix(" ") for line in lines if line.startswith("//>")]


def difference(want, got):
    """Describes the first line that differs, or returns None."""
    for i in range(max(len(want), len(got))):
        a = want[i] if i < len(want) else "<nothing>"
        b = got[i] if i < len(got) else "<nothing>"
        if a != b:
            return f"line {i + 1}: expected {a!r}, got {b!r}"
    return None


# ----------------------------------------------------------------------------------------------
# Random steps, with the answers worked out in Python
# ----------------------------------------------------------------------------------------------


def text(n):
    return f"{n}" if n % 3 == 0 else f"{n} longer than one block"


SHOW = {
    "int": str,
    "str": text,
    "view": text,
    "float": str,
    "job": lambda n: f"{text(n)}/{n + 1}",
}


def yes(value):
    return "true" if value else "false"


def order(kind):
    """The sorting key of a number's value. `nan` is made from 0 and comes last."""
    if kind == "float":
        return lambda n: (n == 0, n)
    # Text is compared byte by byte.
    return (lambda n: n) if kind == "int" else (lambda n: text(n).encode())


def set_steps(rng, kind):
    show = SHOW[kind]
    a, b, steps, out = [], [], [], []
    size = rng.choice([4, 12, 60, 900])

    def line(values):
        return f"{len(values)} {yes(not values)}:" + "".join(f" {show(n)}" for n in values)

    codes = "iiiiiijjjrrrrcccsp" + rng.choice(["", "undx", "und"])
    for _ in range(rng.choice([10, 60, 400])):
        code, n = rng.choice(codes), rng.randrange(size)
        if code == "u" and rng.random() < 0.5:
            code = "i"
        steps.append(f"{code}{n}")
        if code in "ij":
            group = a if code == "i" else b
            out.append(yes(n not in group))
            if n not in group:
                group.append(n)
        elif code == "r":
            out.append(yes(n in a))
            if n in a:
                a[a.index(n)] = a[-1]
                a.pop()
        elif code == "c":
            out.append(yes(n in a))
        elif code == "s":
            out.append(f"{yes(set(a) <= set(b))} {yes(set(a) == set(b))} true")
        elif code == "u":
            a += [m for m in b if m not in a]
        elif code == "n":
            a = [m for m in a if m in b]
        elif code == "d":
            a = [m for m in a if m not in b]
        elif code == "x":
            a = []
        else:
            out.append(line(a))
    return steps, out + [line(a), line(b)]


def deque_steps(rng, kind):
    show = SHOW[kind]
    a, steps, out = deque(), [], []
    # Some runs mostly grow, some stay small and go round the ring many times.
    codes = "bfBFgep" + rng.choice(["bbbff", "bbF", "ffB", "bbbbbbbffffffBF", "bfx"])

    def at(i):
        return show(a[i]) if -len(a) <= i < len(a) else "none"

    for _ in range(rng.choice([10, 60, 400])):
        code, n = rng.choice(codes), rng.randrange(1000)
        if code == "g":
            n = rng.randrange(len(a) + 2)
        steps.append(f"{code}{n}")
        if code == "b":
            a.append(n)
        elif code == "f":
            a.appendleft(n)
        elif code in "BF":
            out.append(show(a.pop() if code == "B" else a.popleft()) if a else "none")
        elif code == "g":
            out.append(at(n))
        elif code == "e":
            out.append(f"{at(0)} {at(-1)}")
        elif code == "x":
            a.clear()
        else:
            out.append(f"{len(a)} {yes(not a)}:" + "".join(f" {show(n)}" for n in a))
    return steps, out


def pool_steps(rng, kind):
    show = SHOW[kind]
    values, made, steps, out = {}, 0, [], []
    codes = "gm" + rng.choice(["iiir", "ir", "iirr", "iiiiiirrrrrr"])
    for _ in range(rng.choice([10, 60, 400])):
        code = rng.choice(codes)
        if code == "i" or made == 0:
            n = rng.randrange(1000)
            steps.append(f"i{n}")
            values[made] = n
            made += 1
            out.append(f"{len(values)} false")
            continue
        # Often a handle that still works, sometimes any handle.
        handle = rng.choice(list(values)) if values and rng.random() < 0.6 else rng.randrange(made)
        steps.append(f"{code}{handle}")
        there = handle in values
        if code == "g":
            out.append(f"{yes(there)} {show(values[handle]) if there else 'none'}")
        elif code == "r":
            out.append(show(values.pop(handle)) if there else "none")
            out[-1] += f" {len(values)}"
        elif there:
            values[handle] = handle + 1
        else:
            out.append("none")
    return steps, out


def hard_for_quicksort(length):
    """An order that makes this quicksort split off as few values as it can each time.

    Every value starts out as large as possible, and is only decided when the sort looks at it. The
    idea is from "A Killer Adversary for Quicksort" by M. D. McIlroy."""
    decided = {}
    last_looked_at = None

    def less(a, b):
        nonlocal last_looked_at
        if a not in decided and b not in decided:
            decided[a if a == last_looked_at else b] = len(decided)
        if a not in decided:
            last_looked_at = a
        elif b not in decided:
            last_looked_at = b
        return decided.get(a, length) < decided.get(b, length)

    # The same steps as `split` and `middle_of_three` in sort.kr.
    v = list(range(length))
    low, high = 0, length
    while high - low > 16:
        a, b, c = low, low + (high - low) // 2, high - 1
        if less(v[a], v[b]):
            middle = b if less(v[b], v[c]) else c if less(v[a], v[c]) else a
        else:
            middle = a if less(v[a], v[c]) else c if less(v[b], v[c]) else b
        v[low], v[middle] = v[middle], v[low]
        i, j = low + 1, high - 1
        while True:
            while i <= j and less(v[i], v[low]):
                i += 1
            while i <= j and less(v[low], v[j]):
                j -= 1
            if i >= j:
                break
            v[i], v[j] = v[j], v[i]
            i, j = i + 1, j - 1
        v[low], v[j] = v[j], v[low]
        if j - low < high - j - 1:
            low = j + 1
        else:
            high = j
    return [decided.get(i, length) for i in range(length)]


def sort_steps(rng, kind):
    show, key = SHOW[kind], order(kind)
    length = rng.choice([0, 1, 2, 3, 15, 16, 17, 18, 40, 200, 800])
    size = rng.choice([2, 10, 1000])
    values = [rng.randrange(size) for _ in range(length)]
    shape = rng.randrange(6)
    if shape == 0:
        values.sort(key=key)
    elif shape == 1:
        values.sort(key=key, reverse=True)
    elif shape == 2:
        half = sorted(values[: length // 2], key=key)
        values = half + half[::-1]
    elif shape == 3 and length > 16:
        values = hard_for_quicksort(length)
        if kind in ("str", "view"):
            # Text has another order, so give the smallest number the first text, and so on.
            texts = sorted(range(1000), key=key)
            values = [texts[n] for n in values]
    after = sorted(values, key=key)
    out = [f"{yes([key(n) for n in values] == [key(n) for n in after])} true", *map(show, after)]
    wanted = [rng.choice([rng.randrange(size), *values[:20]]) for _ in range(10)]
    for n in wanted:
        # `nan` isn't equal to anything, so it is never found.
        found = n in after and not (kind == "float" and n == 0)
        out.append(str(after.index(n)) if found else "none")
    return [f"v{n}" for n in values] + [f"q{n}" for n in wanted], out


STEPS = {"set": set_steps, "deque": deque_steps, "pool": pool_steps, "sort": sort_steps}
KINDS = [
    *["set int", "set str", "set view"],
    *["deque int", "deque str", "deque view", "deque job"],
    *["pool int", "pool str", "pool job"],
    *["sort int", "sort float", "sort str", "sort view"],
]


def write_steps(folder, seed):
    """Writes `ops.txt`, and returns the lines that a driver has to print."""
    rng = random.Random(seed)
    ops, want = [], []
    for _ in range(12):
        for title in KINDS:
            name, kind = title.split()
            steps, out = STEPS[name](rng, kind)
            ops += [title, *steps, ""]
            want += [f"# {title}", *out]
    with open(os.path.join(folder, "ops.txt"), "w") as f:
        f.write("\n".join(ops) + "\n")
    return want


def fuzz(programs, seed):
    """Runs one file of random steps with each program, and compares it with Python."""
    with tempfile.TemporaryDirectory() as folder:
        want = write_steps(folder, seed)
        for program in programs:
            code, got, err = run([program], cwd=folder)
            problem = difference(want, got.splitlines())
            if code != 0 or problem:
                keep = os.path.join(tempfile.gettempdir(), f"kraken-collections-{seed}.txt")
                shutil.copy(os.path.join(folder, "ops.txt"), keep)
                name = os.path.basename(program)
                return f"{name}, steps in {keep}: exit {code}, {problem}\n{err[:2000]}"
    return None


# ----------------------------------------------------------------------------------------------
# The other checks
# ----------------------------------------------------------------------------------------------


def tidy(kraken, command):
    code, out, err = run([kraken, *command, HERE])
    return None if code == 0 else out + err


def build(kraken, path, out, flags):
    """Compiles a program, and returns what went wrong."""
    code, c_source, err = run([kraken, "emit-c", path])
    if code != 0:
        return err or c_source
    with open(f"{out}.c", "w") as f:
        f.write(c_source)
    code, _, err = run([*flags, f"{out}.c", "-o", out, "-lm"])
    return None if code == 0 else f"clang: {err[:2000]}"


def example(kraken, path, folder, mode, flags):
    program = os.path.join(folder, f"{os.path.basename(path)[:-3]}-{mode}")
    problem = build(kraken, path, program, flags)
    if problem:
        return problem
    if mode == "leaks":
        return leaks(program, folder)
    code, out, err = run([program])
    problem = difference(expected(open(path).read().splitlines()), out.splitlines())
    if code != 0 or problem:
        return f"exit {code}, {problem}\n{err[:2000]}"
    return None


def leaks(program, folder):
    code, out, err = run(["leaks", "--quiet", "--atExit", "--", program], cwd=folder)
    return None if code == 0 else f"exit {code}\n{(out + err)[-2000:]}"


def leaks_with_steps(program, seed):
    with tempfile.TemporaryDirectory() as folder:
        write_steps(folder, seed)
        return leaks(program, folder)


def refused(kraken, folder, name, code, want):
    own = os.path.join(folder, name)
    shutil.copytree(os.path.join(HERE, "collections"), os.path.join(own, "collections"))
    path = os.path.join(own, "main.kr")
    with open(path, "w") as f:
        f.write(code)
    status, out, err = run([kraken, "check", path])
    if status == 0:
        return "this was accepted"
    if any(line not in out + err for line in want):
        return f"expected {want}, got:\n{out + err}"
    return None


def main():
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    args.add_argument("--kraken", default="kraken")
    args.add_argument("--seed", type=int, default=random.randrange(1 << 30))
    args.add_argument("--rounds", type=int, default=40, help="files of random steps (default 40)")
    args = args.parse_args()
    kraken = shutil.which(args.kraken) or sys.exit(f"can't find {args.kraken}")
    kraken = os.path.abspath(kraken)
    started = time.monotonic()
    print(f"seed {args.seed}")

    modes = {"sanitized": SANITIZED, "fast": FAST}
    if MAC and shutil.which("leaks"):
        modes["leaks"] = PLAIN
    failed = 0
    with tempfile.TemporaryDirectory() as folder, concurrent.futures.ThreadPoolExecutor(
        max(2, (os.cpu_count() or 2) - 2)
    ) as pool:
        jobs = {
            "format": pool.submit(tidy, kraken, ["fmt", "--check"]),
            "lint": pool.submit(tidy, kraken, ["lint"]),
        }
        driver = os.path.join(HERE, "fuzz_driver.kr")
        programs = {mode: os.path.join(folder, f"driver-{mode}") for mode in modes}
        builds = {m: pool.submit(build, kraken, driver, programs[m], modes[m]) for m in modes}
        for path in sorted(glob.glob(os.path.join(HERE, "test_*.kr"))):
            for mode, flags in modes.items():
                name = f"{os.path.basename(path)} ({mode})"
                jobs[name] = pool.submit(example, kraken, path, folder, mode, flags)
        for name, code, want in sections(os.path.join(HERE, "refused.txt")):
            jobs[f"refused {name}"] = pool.submit(refused, kraken, folder, name, code, want)
        jobs |= {f"driver ({mode})": job for mode, job in builds.items()}
        if not any(job.result() for job in builds.values()):
            checked = [programs["sanitized"], programs["fast"]]
            for i in range(args.rounds):
                jobs[f"random steps {i + 1}"] = pool.submit(fuzz, checked, args.seed + i)
            if "leaks" in programs:
                jobs["random steps (leaks)"] = pool.submit(leaks_with_steps, programs["leaks"], args.seed)
        for name, job in jobs.items():
            problem = job.result()
            if problem:
                failed += 1
                print(f"FAILED  {name}: {problem}")
    took = time.monotonic() - started
    print(f"{len(jobs) - failed} of {len(jobs)} passed in {took:.0f} seconds")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
