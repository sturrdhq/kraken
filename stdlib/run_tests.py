#!/usr/bin/env python3
"""Tests the standard library in this folder.

    python3 stdlib/run_tests.py [--kraken PATH] [--seed N] [--rounds N]

It runs these checks side by side:
- `kraken fmt --check` and `kraken lint` on every .kr file
- main.kr and each test_*.kr, which have to print what is after `//>` in the file
- each program in refused.txt, which has to be refused with the message after `//>`
- fuzz_driver.kr, which gets random steps for the collections. The right answers come from Python. Some
  rounds also check that the tree in `BTreeMap` keeps its shape.
- fuzz_path.kr, which gets every short path and random longer ones. The right answers come from Python
  and the C library.

Programs run with the address and undefined behaviour sanitizers. The tests and the drivers also run
with -O3 and a check that every freed block has the size it was made with. Memory leaks are found by
the leak sanitizer on Linux and by `leaks` on a Mac.

Each run starts from a new seed and prints it. Pass --seed to repeat a run.
"""
import argparse
import bisect
import concurrent.futures
import ctypes
import glob
import itertools
import os
import posixpath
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
MODULES = ["collections", "path"]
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


# Making these once saves much time, because a sorted list asks for them very often.
ENCODED = [text(n).encode() for n in range(3000)]
SHOW = {
    "int": str,
    "size": str,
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
    return (lambda n: n) if kind in ("int", "size") else ENCODED.__getitem__


def set_steps(rng, kind):
    show = SHOW[kind]
    a, b, steps, out = set(), set(), [], []
    size = rng.choice([4, 12, 60, 900])

    def line(values):
        shown = sorted((show(n) for n in values), key=str.encode)
        return f"{len(values)} {yes(not values)}:" + "".join(f" {x}" for x in shown)

    codes = "iiiiiijjjrrrrcccsp" + rng.choice(["", "undx", "und"])
    for _ in range(rng.choice([10, 60, 400])):
        code, n = rng.choice(codes), rng.randrange(size)
        if code == "u" and rng.random() < 0.5:
            code = "i"
        steps.append(f"{code}{n}")
        if code in "ij":
            group = a if code == "i" else b
            out.append(yes(n not in group))
            group.add(n)
        elif code == "r":
            out.append(yes(n in a))
            a.discard(n)
        elif code == "c":
            out.append(yes(n in a))
        elif code == "s":
            out.append(f"{yes(a <= b)} {yes(a == b)} true false {yes(a == b)}")
        elif code == "u":
            a = a | b
        elif code == "n":
            a = a & b
        elif code == "d":
            a = a - b
        elif code == "x":
            a = set()
        else:
            out.append(line(a))
    return steps, out + [line(a), line(b)]


def deque_steps(rng, kind):
    show = SHOW[kind]
    a, steps, out = deque(), [], []
    # Some runs mostly grow, some stay small and go round the ring many times.
    codes = "bfBFgepmoq" + rng.choice(["bbbff", "bbF", "ffB", "bbbbbbbffffffBF", "bfx"])

    def at(i):
        return show(a[i]) if -len(a) <= i < len(a) else "none"

    for _ in range(rng.choice([10, 60, 400])):
        code, n = rng.choice(codes), rng.randrange(999)
        if code in "gm":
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
        elif code == "m":
            if n < len(a):
                a[n] = n
        elif code == "o":
            if a:
                a[0] = n
                a[-1] = n + 1
        elif code == "e":
            out.append(f"{at(0)} {at(-1)}")
        elif code == "x":
            a.clear()
        elif code == "q":
            out.append("true true")
            if a:
                same = yes(a[n % len(a)] == n)
                out.append(f"{same} {same}")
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
        if rng.random() < 0.01:
            steps.append("x0")
            values = {}
            out.append("0 true")
            continue
        if rng.random() < 0.05:
            steps.append("l0")
            lines = sorted((f"{handle}={show(n)}" for handle, n in values.items()), key=str.encode)
            out += [str(len(lines)), *lines]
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


def map_steps(rng, kind):
    # A kind such as "view-str" names the keys and the values. The others name only the keys.
    kind, _, value_kind = kind.partition("-")
    show, key = SHOW[kind], order(kind)
    show_value = SHOW[value_kind or {"int": "str", "float": "int", "str": "job", "view": "view"}[kind]]
    # `keys` is always in order.
    values, keys, steps, out, low = {}, [], [], [], 0
    size = rng.choice([8, 100, 1000])
    if size == 1000 and kind != "view":
        size = 3000

    def entries(chosen):
        return [f"{show(n)}={show_value(values[n])}" for n in chosen]

    # Grow, stay as large, and get small again. Some runs add or remove the keys in order.
    in_order = rng.random() < 0.3
    phases = [("iiiiiiiir", size), ("iirrgmea", size // 2), ("rrrrrrrri", size)]
    if rng.random() < 0.3:
        phases = [phases[0], ("x", 1), *phases]
    for codes, count in phases:
        for turn in range(count):
            # Large maps are shown less often, because that takes long.
            code = rng.choice("azlhepq") if rng.random() < 4 / (size + 40) else rng.choice(codes)
            n = turn if in_order and code in "ir" else rng.randrange(size)
            if code == "r" and values and not in_order and rng.random() < 0.8:
                n = rng.choice(keys)
            value = len(steps) % 1000
            steps.append(f"{code}{n}")
            there = n in values
            if code == "i":
                out.append(show_value(values[n]) if there else "new")
                values[n] = value
                if not there:
                    bisect.insort(keys, n, key=key)
                out[-1] += f" {len(values)}"
            elif code == "r":
                out.append(show_value(values.pop(n)) if there else "none")
                if there:
                    keys.remove(n)
                out[-1] += f" {len(values)}"
            elif code == "g":
                out.append(f"{yes(there)} {show_value(values[n]) if there else 'none'}")
            elif code == "m":
                if there:
                    values[n] = value
            elif code == "e":
                ends = [keys[0], keys[-1]] if keys else []
                out.append(" ".join(f"{show(n)}={show_value(values[n])}" for n in ends) or "none none")
            elif code == "a":
                low = n
            elif code == "x":
                values, keys = {}, []
            elif code == "p":
                out += [f"{len(keys)} {yes(not keys)}", *entries(keys)]
            elif code == "q":
                # A map with a `nan` key isn't equal to anything, just as `nan` itself.
                equal = not (kind == "float" and 0 in values)
                still = equal and values.get(n) == value
                out += [f"{yes(equal)} {yes(not equal)} {len(keys)}", f"{yes(still)} {yes(still)}"]
            else:
                start = bisect.bisect_left(keys, key(low if code == "z" else n), key=key)
                end = bisect.bisect_left(keys, key(n), key=key)
                chosen = {"z": keys[start:end], "l": keys[:end], "h": keys[start:]}[code]
                count = len(chosen)
                out += [*entries(chosen), f"true {count}"] if code == "z" else [str(count), *entries(chosen)]
    return steps + ["p0"], out + [f"{len(keys)} {yes(not keys)}", *entries(keys)]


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


def order_steps(rng, kind):
    """Python keeps equal values in the order they had, and so does `sort_by`."""
    length = rng.choice([0, 1, 2, 3, 7, 8, 9, 31, 33, 200, 800])
    size = rng.choice([1, 2, 10, 1000])
    values = [rng.randrange(size) for _ in range(length)]
    if rng.random() < 0.3:
        values.sort(key=lambda n: text(n).encode(), reverse=rng.random() < 0.5)
    places = sorted(range(length), key=lambda i: text(values[i]).encode())
    return [f"v{n}" for n in values], [f"{text(values[i])}/{i}" for i in places]


STEPS = {
    "set": set_steps,
    "deque": deque_steps,
    "pool": pool_steps,
    "sort": sort_steps,
    "order": order_steps,
    "map": map_steps,
}
KINDS = [
    *["set int", "set str", "set view"],
    *["deque int", "deque str", "deque view", "deque job"],
    *["pool int", "pool str", "pool view", "pool job"],
    *["sort int", "sort float", "sort str", "sort view", "order job"],
    *["map int", "map float", "map str", "map view"],
    *["map view-str", "map str-view", "map size-size"],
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


def fuzz(programs, seed, write=write_steps, file="ops.txt"):
    """Runs one file of random steps with each program, and compares it with Python."""
    with tempfile.TemporaryDirectory() as folder:
        want = write(folder, seed)
        for program in programs:
            code, got, err = run([program], cwd=folder)
            problem = difference(want, got.split("\n")[:-1])
            if code != 0 or problem:
                keep = os.path.join(tempfile.gettempdir(), f"kraken-{seed}-{file}")
                shutil.copy(os.path.join(folder, file), keep)
                name = os.path.basename(program)
                return f"{name}, input in {keep}: exit {code}, {problem}\n{err[:2000]}"
    return None


# ----------------------------------------------------------------------------------------------
# Paths
# ----------------------------------------------------------------------------------------------


def c_path_function(name):
    """Returns `dirname` or `basename` from the C library, which follow POSIX."""
    # They can share one buffer, so only one thread may use them at a time. `PyDLL` takes care of that.
    library = ctypes.PyDLL(None)
    # On Linux, plain `basename` can be another function that doesn't follow POSIX.
    function = getattr(library, "__xpg_basename" if name == "basename" and not MAC else name)
    function.restype = ctypes.c_char_p

    def call(path):
        # Both can change the text they get. POSIX lets them give `//` where Kraken gives `/`.
        out = function(ctypes.create_string_buffer(path.encode())).decode()
        return "/" if out == "//" else out

    return call


def path_answers(folder, path):
    """The lines that fuzz_path.kr has to print."""
    # `normpath` keeps two slashes at the start, because POSIX gives them no fixed meaning.
    cleaned = posixpath.normpath(path)
    cleaned = cleaned[1:] if cleaned.startswith("//") else cleaned
    if "\0" in path:
        # The C functions stop at a zero byte, so give them another character there.
        name, parent = (f(path.replace("\0", "\1")).replace("\1", "\0") for f in (BASENAME, DIRNAME))
    else:
        name, parent = BASENAME(path), DIRNAME(path)
    stem, extension = posixpath.splitext(name)
    rest = path.lstrip("/")
    joined = f"{folder}{'' if folder.endswith('/') else '/'}{rest}" if folder and rest else folder or rest

    # Walk through the path, and see if it ever goes above where it starts.
    parts, inside = [], not path.startswith("/") and "\0" not in path
    for part in path.split("/"):
        if part == "..":
            inside = inside and bool(parts)
            parts = parts[:-1]
        elif part not in ("", "."):
            parts.append(part)
    if not inside:
        below = "not inside"
    elif not parts:
        below = folder or "."
    else:
        below = f"{folder}{'/' if folder and not folder.endswith('/') else ''}{'/'.join(parts)}"
    return [
        f"{yes(path.startswith('/'))}|{cleaned}|{parent}|{name}|{stem}",
        extension[1:] if extension else "no extension",
        joined,
        below,
    ]


def write_paths(folder, seed):
    """Writes `paths.txt`, and returns the lines that fuzz_path.kr has to print. Without a seed, the
    file has every path up to 7 characters."""
    folders = ["", "/", "a", "a/", "/a", "../a", ".", "a//"]
    if seed is None:
        paths = ["".join(p) for n in range(8) for p in itertools.product("/.a", repeat=n)]
        cases = [(folders[i % len(folders)], path) for i, path in enumerate(paths)]
        cases += [(f, "".join(p)) for f in folders for n in range(5) for p in itertools.product("/.a", repeat=n)]
    else:
        rng = random.Random(seed)
        pieces = ["/", "/", "/", ".", "..", "/../", "/./", "a", "b.txt", "é", "日本", "😀", " ", "\\", "\0", "%2e", "~"]
        cases = []
        for _ in range(2000):
            path = "".join(rng.choices(pieces, k=rng.choice([2, 5, 12, 40])))
            cases.append((rng.choice([*folders, "日本/x"]), path))
    with open(os.path.join(folder, "paths.txt"), "w") as f:
        f.writelines(f"{a}\n{b}\n" for a, b in cases)
    return [line for case in cases for line in path_answers(*case)]


BASENAME, DIRNAME = c_path_function("basename"), c_path_function("dirname")


# ----------------------------------------------------------------------------------------------
# The other checks
# ----------------------------------------------------------------------------------------------


# A tree with nodes that are too small still gives the right answers, only slower. So the driver also
# runs with a copy of `BTreeMap` that looks at the whole tree each time `len` is called.
LEN = "    pub fn len(&self) -> usize { return self.count }\n"
CHECKED_LEN = """
    pub fn len(&self) -> usize {
        self.root.check(true)
        return self.count
    }
"""
NODE = "    fn entry(&self, i: usize) -> Entry[K, V] {\n"
CHECK = """
    /// Returns how many levels there are from here down.
    fn check(&self, is_root: bool) -> int {
        let n = self.keys.len()
        if is_root && n == 0 && !self.kids.is_empty() { print("a root without keys") }
        if n > most_keys() || (!is_root && n < least_keys()) { print("wrong number of keys:", n) }
        if self.values.len() != n { print("wrong number of values") }
        if self.kids.is_empty() { return 1 }
        if self.kids.len() != n + 1 { print("wrong number of kids") }
        let levels = self.kids[0].check(false)
        for kid in &self.kids {
            if kid.check(false) != levels { print("some kids are deeper than others") }
        }
        return levels + 1
    }

"""


def build_checked(kraken, folder, out):
    """Builds the driver with the tree check in it."""
    copy = os.path.join(folder, "checked")
    shutil.copytree(HERE, copy)
    path = os.path.join(copy, "collections", "btree.kr")
    with open(path) as f:
        code = f.read()
    if code.count(LEN) != 1 or code.count(NODE) != 1:
        return "btree.kr has changed, so the tree check has to be changed too"
    with open(path, "w") as f:
        f.write(code.replace(LEN, CHECKED_LEN).replace(NODE, CHECK + NODE))
    return build(kraken, os.path.join(copy, "fuzz_driver.kr"), out, [*BASE, "-O2"])


def tidy(kraken, command):
    code, out, err = run([kraken, *command, HERE])
    # `kraken lint` also ends with 0 when it only has warnings.
    return None if code == 0 and "warning" not in out + err else out + err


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


def leaks_with_input(program, seed, write):
    with tempfile.TemporaryDirectory() as folder:
        write(folder, seed)
        return leaks(program, folder)


def refused(kraken, folder, name, code, want):
    own = os.path.join(folder, name)
    for module in MODULES:
        shutil.copytree(os.path.join(HERE, module), os.path.join(own, module))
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
    args.add_argument("--rounds", type=int, default=25, help="files of random steps (default 25)")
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
        programs, builds = {}, {}
        for driver in ("driver", "path"):
            for mode, flags in modes.items():
                name = f"{driver}-{mode}"
                programs[name] = os.path.join(folder, name)
                source = os.path.join(HERE, f"fuzz_{driver}.kr")
                builds[name] = pool.submit(build, kraken, source, programs[name], flags)
        programs["checked"] = os.path.join(folder, "driver-checked")
        builds["checked"] = pool.submit(build_checked, kraken, folder, programs["checked"])
        for path in [*sorted(glob.glob(os.path.join(HERE, "test_*.kr"))), os.path.join(HERE, "main.kr")]:
            for mode, flags in modes.items():
                name = f"{os.path.basename(path)} ({mode})"
                jobs[name] = pool.submit(example, kraken, path, folder, mode, flags)
        for name, code, want in sections(os.path.join(HERE, "refused.txt")):
            jobs[f"refused {name}"] = pool.submit(refused, kraken, folder, name, code, want)
        jobs |= {f"build {name}": job for name, job in builds.items()}
        if not any(job.result() for job in builds.values()):
            both = {d: [programs[f"{d}-sanitized"], programs[f"{d}-fast"]] for d in ("driver", "path")}
            for i in range(args.rounds):
                jobs[f"random steps {i + 1}"] = pool.submit(fuzz, both["driver"], args.seed + i)
            for i in range(args.rounds // 5 + 1):
                job = pool.submit(fuzz, both["path"], args.seed + i, write_paths, "paths.txt")
                jobs[f"random paths {i + 1}"] = job
            jobs["all short paths"] = pool.submit(fuzz, both["path"], None, write_paths, "paths.txt")
            # Looking at the whole tree after each step takes longer, so this has fewer rounds.
            for i in range(args.rounds // 10 + 1):
                job = pool.submit(fuzz, [programs["checked"]], args.seed + i)
                jobs[f"tree check {i + 1}"] = job
            if "leaks" in modes:
                for name, write in {"driver": write_steps, "path": write_paths}.items():
                    job = pool.submit(leaks_with_input, programs[f"{name}-leaks"], args.seed, write)
                    jobs[f"random input for {name} (leaks)"] = job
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
