#!/usr/bin/env python3
"""Tests the standard library in this folder.

    python3 stdlib/run_tests.py [--kraken PATH] [--seed N] [--rounds N] [--jobs N]

It runs these checks side by side:
- `kraken fmt --check` and `kraken lint` on every .kr file
- main.kr and each test_*.kr, which have to print what is after `//>` in the file
- each program in refused.txt, which has to be refused with the message after `//>`
- fuzz_driver.kr, which gets random steps for the collections. The right answers come from Python. Some
  rounds also check that the tree in `BTreeMap` keeps its shape.
- fuzz_path.kr, which gets every short path and random longer ones. The right answers come from Python
  and the C library.
- fuzz_json.kr, which gets every short text made of a few characters, and random JSON of which half is
  damaged. The right answers come from two parsers in Python.
- fuzz_toml.kr, which gets every short file made of a few statements about the same tables, a file with
  each odd character in each place, and random TOML. The right answers come from `tomllib` in Python.
- fuzz_markdown.kr, which has to make the pages in markdown_examples.txt. It also gets random Markdown
  with HTML and scripts in it, and very long texts. Those pages have to be safe and complete.
- fuzz_http.kr, which gets random requests, of which many are made to hide a second one, whole and in
  small pieces. It also makes responses, finds routes and decodes addresses. The right answers come from
  Python.
  It gets cookies and forms with files as well. Every odd text is tried in every place of a form.
- fuzz_calls.txt, which tests the parts of HTTP calls that need no network: addresses, and random answers and
  events, of which many are damaged, whole and in small pieces. The right answers come from run_calls.py.
- fuzz_csv.kr, which gets every short file made of a few characters, and random rows and files. The right
  answers come from a second reader, and from the module `csv` in Python.
- fuzz_regex.kr, which gets every short pattern made of a few characters, random patterns, and patterns and
  long texts that make other programs hang. The right answers come from a second version in Python, and from
  the module `re` for all patterns where both have the same rules.
- fuzz_bytes.kr, which gets bytes of every length around the blocks of SHA-256, texts that are almost
  hexadecimal digits or base64, and random keys. The right answers come from Python.
- fuzz_docs.kr, which gets random templates, summaries and pages. Python works out what has to be in
  each place. If the folders `docs` and `site` are next to this one, it also makes the real pages, and
  all of their links have to go somewhere.
- fuzz_server.kr, a server with real connections. Many visitors at the same time send random requests in
  small pieces. Others are too slow, never read, leave in the middle, or are still there when it stops.
- fuzz_website.kr, a server without sockets. It gets the bytes of random connections, and requests that
  try to get around each rule. Python has a second version of the website, and all bytes of the answers
  and all calls of functions have to be the same. If `docs` and `site` are there, it also follows each
  link on the real website.

Programs run with the address and undefined behaviour sanitizers. The tests and the drivers also run
with -O3 and a check that every freed block has the size it was made with, and with `--debug`, which
stops a program when a number gets too large for its type. Memory leaks are found by the leak sanitizer
on Linux and by `leaks` on a Mac.

Each run starts from a new seed and prints it. Pass --seed to repeat a run.
"""
import argparse
import atexit
import base64
import binascii
import bisect
import collections
import concurrent.futures
import csv
import ctypes
import datetime
import decimal
import email.utils
import fcntl
import functools
import glob
import hashlib
import hmac
import html
import html.parser
import io
import itertools
import json
import math
import os
import posixpath
import random
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import tomllib
import unicodedata
import urllib.parse
from collections import deque

import make_unicode
import run_calls

HERE = os.path.dirname(os.path.abspath(__file__))
MAC = sys.platform == "darwin"
# `kraken build` uses `-fexceptions` too. Without it, nothing is given back after `sync.catch_panic` has caught a panic.
BASE = ["clang", "-std=c11", "-fwrapv", "-fexceptions", "-w"]
SANITIZED = [*BASE, "-O1", "-g", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined"]
FAST = [*BASE, "-O3", "-DKR_CHECK_ALLOC_SIZE"]
PLAIN = [*BASE, "-O1", "-DKR_PLAIN_MALLOC"]
DEBUG = "kraken build --debug"
MODULES = ["collections", "csv", "docs", "http", "json", "markdown", "path", "regex", "template", "toml", "website"]
DRIVERS = ["driver", "bytes", "csv", "docs", "http", "json", "markdown", "path", "regex", "toml", "website", "server"]
ENV = {**os.environ, "ASAN_OPTIONS": f"detect_leaks={0 if MAC else 1}"}


def run(command, cwd=HERE, timeout=300):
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

    # Grow, stay as large, and get small again. Some runs add or remove the keys in order, or from the last one down.
    in_order = rng.random() < 0.4
    falling = rng.random() < 0.5
    phases = [("iiiiiiiir", size), ("iirrgmea", size // 2), ("rrrrrrrri", size)]
    if rng.random() < 0.3:
        phases = [phases[0], ("x", 1), *phases]
    for codes, count in phases:
        for turn in range(count):
            # Large maps are shown less often, because that takes long.
            code = rng.choice("azlhepq") if rng.random() < 4 / (size + 40) else rng.choice(codes)
            n = rng.randrange(size)
            if in_order and code in "ir":
                n = size - 1 - turn if falling else turn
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


def fuzz(programs, seed, write=write_steps, file="ops.txt", seconds=None):
    """Runs one file of random steps with each program, and compares it with Python. With `seconds`, a program can't use
    more processor time than that. This isn't the same as the time that passes, which is longer on a busy computer."""
    with tempfile.TemporaryDirectory() as folder:
        want = write(folder, seed)
        for program in programs:
            command = ["sh", "-c", f'ulimit -t {seconds}; exec "$0"', program] if seconds else [program]
            code, got, err = run(command, cwd=folder)
            problem = difference(want, got.split("\n")[:-1])
            if code != 0 or problem:
                keep = os.path.join(tempfile.gettempdir(), f"kraken-{getattr(seed, "__name__", seed)}-{file}")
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
# JSON
# ----------------------------------------------------------------------------------------------


MOST_LEVELS = 128
DIGITS = "0123456789"
# For each state of a number: which characters can come next, and the state after them.
NUMBER = {
    "start": {"-": "minus", "0": "zero", "123456789": "whole"},
    "minus": {"0": "zero", "123456789": "whole"},
    "zero": {".": "point", "eE": "e"},
    "whole": {DIGITS: "whole", ".": "point", "eE": "e"},
    "point": {DIGITS: "fraction"},
    "fraction": {DIGITS: "fraction", "eE": "e"},
    "e": {"+-": "sign", DIGITS: "power"},
    "sign": {DIGITS: "power"},
    "power": {DIGITS: "power"},
}


def number_end(text, i):
    """Returns where a number ends, and whether it is a whole number there."""
    state = "start"
    while i < len(text):
        after = next((s for cs, s in NUMBER[state].items() if text[i] in cs), None)
        if after is None:
            break
        state, i = after, i + 1
    complete = state in ("zero", "whole", "fraction", "power")
    # After a 0, another digit is not the end of the number but a mistake in it.
    return i, complete and not (state == "zero" and text[i : i + 1] in DIGITS and i < len(text))


def text_error(text, i):
    """Reads text in quotes from its first quote. Returns where it ends and where the error is."""
    i += 1
    while i < len(text):
        c = text[i]
        if c == '"':
            return i + 1, None
        if c < " ":
            return i, i
        if c != "\\":
            i += 1
            continue
        start, codes = i, []
        while True:
            if text[i + 1 : i + 2] != "u":
                if codes or text[i + 1 : i + 2] not in tuple('"\\/bfnrt'):
                    return i, start if codes else i + 1
                i += 2
                break
            for j in range(i + 2, i + 6):
                if text[j : j + 1] not in tuple("0123456789abcdefABCDEF"):
                    return j, j
            codes.append(int(text[i + 2 : i + 6], 16))
            i += 6
            if len(codes) == 2:
                if not 0xDC00 <= codes[1] < 0xE000:
                    return i, start
                break
            if not 0xD800 <= codes[0] < 0xE000:
                break
            if codes[0] >= 0xDC00 or text[i : i + 1] != "\\":
                return i, start
    return (i, None) if i < len(text) else (i, len(text))


def json_error(text):
    """Returns the position of the first character that can't be right, or None for good JSON.

    This goes through the text with a list of open brackets, not with a function for each kind of value
    as json/parse.kr does."""
    i, brackets, want = 0, [], "value"
    while True:
        while i < len(text) and text[i] in " \n\r\t":
            i += 1
        c = text[i : i + 1]
        if want == "end" and not brackets:
            return None if not c else i
        if want == "end":
            if c == ",":
                want = "value" if brackets[-1] == "[" else "name"
            elif c and c == {"[": "]", "{": "}"}[brackets[-1]]:
                brackets.pop()
            else:
                return i
            i += 1
        elif want in ("name", "name or }"):
            if c == "}" and want == "name or }":
                brackets.pop()
                i, want = i + 1, "end"
                continue
            if c != '"':
                return i
            i, error = text_error(text, i)
            if error is not None:
                return error
            want = ":"
        elif want == ":":
            if c != ":":
                return i
            i, want = i + 1, "value"
        elif c == "]" and want == "value or ]":
            brackets.pop()
            i, want = i + 1, "end"
        elif c == '"':
            i, error = text_error(text, i)
            if error is not None:
                return error
            want = "end"
        elif c and c in "[{":
            if len(brackets) == MOST_LEVELS:
                return i
            brackets.append(c)
            i, want = i + 1, "value or ]" if c == "[" else "name or }"
        elif c and c in "tfn":
            word = {"t": "true", "f": "false", "n": "null"}[c]
            if not text.startswith(word, i):
                return i
            i, want = i + len(word), "end"
        else:
            end, complete = number_end(text, i)
            if not complete:
                return end
            if re.search("[.eE]", text[i:end]) and math.isinf(float(text[i:end])):
                return i
            i, want = end, "end"


def kraken_float(x):
    """Writes a number as Kraken does."""
    digits = len(decimal.Decimal(repr(x)).normalize().as_tuple().digits)
    if x == int(x) and (abs(x) < 1e16 or abs(x) < 1e17 and digits == 17):
        return "-0" if str(x) == "-0.0" else str(int(x))
    return f"{decimal.Decimal(repr(x)):f}" if 1e-5 <= abs(x) < 1e-4 else repr(x)


class Members(list):
    """The names and values of an object, in order and with names that are there twice."""


class BigInt(str):
    """The digits of a whole number that doesn't fit in an `int`."""


def whole_number(text):
    if text == "-0":
        return -0.0
    # Python needs very long for a number with a million digits.
    if len(text) < 30 and -(1 << 63) <= int(text) < 1 << 63:
        return int(text)
    return BigInt(text)


def to_json(value, line):
    """Writes a value on one line if `line` is None. If not, `line` is a new line and the spaces after it."""
    if not isinstance(value, list):
        if isinstance(value, float):
            return kraken_float(value)
        return str(value) if isinstance(value, BigInt) else json.dumps(value, ensure_ascii=False)
    first, last = "{}" if isinstance(value, Members) else "[]"
    if not value:
        return first + last
    inside = None if line is None else line + "  "
    if isinstance(value, Members):
        colon = ":" if line is None else ": "
        parts = [f"{to_json(name, None)}{colon}{to_json(v, inside)}" for name, v in value]
    else:
        parts = [to_json(v, inside) for v in value]
    return f"{first}{inside or ''}{(',' + (inside or '')).join(parts)}{line or ''}{last}"


def number_answers(text, value):
    """The lines that fuzz_json.kr has to print about a number."""
    kind = {int: "Int", BigInt: "BigInt", float: "Num"}[type(value)]
    whole = value if kind == "Int" else None
    if kind == "Num" and abs(value) < 1 << 53 and value == int(value):
        whole = int(value)
    near = float(value)
    digits = re.fullmatch("-?[0-9]+", text)
    return [
        f"{kind} {'none' if whole is None else whole} {'null' if math.isinf(near) else kraken_float(near)}",
        f"from digits: {'none' if not digits else '0' if text == '-0' else text}",
    ]


def json_equal(a, b):
    """Compares two values as `==` does in Kraken. Python compares an `int` and a `float` exactly too. The order of the names
    in an object doesn't count, and of a name that is there twice, only the last one does."""
    if type(a) is not type(b):
        return {type(a), type(b)} == {int, float} and a == b
    if isinstance(a, Members):
        a, b = dict(a), dict(b)
        return a.keys() == b.keys() and all(json_equal(value, b[name]) for name, value in a.items())
    if isinstance(a, list):
        return len(a) == len(b) and all(map(json_equal, a, b))
    return a == b


def json_answers(text, before):
    """The lines that fuzz_json.kr has to print, and the value for the next text."""

    def refuse(name):
        raise ValueError(name)

    error = json_error(text)
    try:
        value = json.loads(
            text, object_pairs_hook=Members, parse_int=whole_number, parse_float=float, parse_constant=refuse
        )
        accepted = fits(value, 0)
    except ValueError:
        accepted = False
    if accepted != (error is None):
        return [f"the two parsers in Python don't agree about {text!r}: {error}"], before
    if error is None:
        lines = [to_json(value, None), *to_json(value, "\n").split("\n")]
        if type(value) in (int, BigInt, float):
            lines += number_answers(text, value)
        return [*lines, "equal" if json_equal(value, before) else "different"], value
    line_start = text.rfind("\n", 0, error) + 1
    return [f"error {text.count(chr(10), 0, error) + 1} {error - line_start + 1}"], before


def fits(value, level):
    """Tells if a `Json` can hold this. Python also accepts deeper values, infinity and half characters."""
    if isinstance(value, Members):
        return level < MOST_LEVELS and all(fits(name, 0) and fits(v, level + 1) for name, v in value)
    if isinstance(value, list):
        return level < MOST_LEVELS and all(fits(v, level + 1) for v in value)
    if isinstance(value, str):
        return not any("\ud800" <= c <= "\udfff" for c in value)
    return not isinstance(value, float) or math.isfinite(value)


def random_json_text(rng):
    simple = ['"', "\\", "/", "a", "b", " ", "é", "日", "😀", "\x7f", "\u2028", "0"]
    escapes = [r"\n", r"\r", r"\t", r"\b", r"\f", r"\/", r"\\", r"\"", r"\u0000", r"\u001F", r"\u00e9", r"\u4E2d"]
    escapes += [r"\ud83d\ude00", r"\uD800\uDC00", r"\udbff\udfff", r"\uffff", r"\u0041", r"\ud7ff", r"\ue000"]
    rare = [r"\ud83d", r"\ude00", r"\ud83d\u0041", r"\ud83dx", r"\ud83d\n", r"\x", r"\u12", r"\u12g4", "\n", "\0", "\x1f"]
    out = []
    for _ in range(rng.choice([0, 1, 3, 12])):
        pieces = rare if rng.random() < 0.01 else escapes if rng.random() < 0.3 else simple[2:]
        out.append(rng.choice(pieces))
    return f'"{"".join(out)}"'


def near_json_number(rng):
    """Numbers around the edges of `int` and `float`, each written in different ways. Many are the same number."""
    middle = rng.choice([0, 7, 1 << 53, (1 << 53) + 2, 10**16, 10**18, (1 << 63) - 512, 1 << 63, 1 << 64, 10**19, 10**20])
    value = rng.choice([1, 1, -1]) * (middle + rng.choice([0, 0, 0, 1, -1, 2, -2]))
    return rng.choice(["{}", "{}", "{}.0", "{}e0", "{}0e-1", "{}.00E+0"]).format(value)


def random_json_number(rng):
    if rng.random() < 0.2:
        return near_json_number(rng)
    if rng.random() < 0.3:
        return rng.choice(["0", "-0", "1", "-1", "0.1", "1e5", "1E+5", "12e-1", "0e0", "-0.0", "10"])
    if rng.random() < 0.1:
        return rng.choice(["1e308", "1.7976931348623157e308", "1.7976931348623159e308", "1e309", "-1e999"])
    if rng.random() < 0.2:
        # About as many digits as a float can hold, with the point somewhere.
        digits = str(rng.randrange(10 ** rng.randrange(14, 21)))
        at = rng.randrange(len(digits))
        return f"{rng.choice(['', '-'])}{digits[:at] or 0}.{digits[at:]}"
    if rng.random() < 0.1:
        # Exactly between two floats, or just next to that.
        middle = rng.randrange(1 << 53, 1 << 54) * 2 + 1
        return str(middle << rng.randrange(60)) + rng.choice(["", ".0", ".0000001"])
    digits = "".join(rng.choices(DIGITS, k=rng.choice([1, 3, 17, 25, 60])))
    number = rng.choice(["", "-"]) + (digits.lstrip("0") or "0")
    if rng.random() < 0.6:
        number += "." + "".join(rng.choices(DIGITS, k=rng.choice([1, 3, 17])))
    if rng.random() < 0.4:
        number += rng.choice("eE") + rng.choice(["", "+", "-"]) + str(rng.randrange(rng.choice([10, 340])))
    return number


def random_json(rng, level=0):
    def space():
        return "" if rng.random() < 0.7 else "".join(rng.choices(" \n\r\t", k=rng.randrange(1, 4)))

    kind = rng.random()
    if level > 5 or kind < 0.45:
        value = rng.choice([random_json_number, random_json_text, lambda _: rng.choice(["true", "false", "null"])])(rng)
    else:
        parts = [random_json(rng, level + 1) for _ in range(rng.choice([0, 1, 2, 5]))]
        if kind < 0.7:
            value = f"[{space() if not parts else ''}{','.join(parts)}]"
        else:
            names = [rng.choice(['"a"', '""', random_json_text(rng)]) for _ in parts]
            members = [f"{space()}{name}{space()}:{part}" for name, part in zip(names, parts)]
            value = f"{{{space() if not parts else ''}{','.join(members)}}}"
    return f"{space()}{value}{space()}"


def damaged(rng, text):
    for _ in range(rng.choice([1, 1, 1, 2, 4])):
        i, j = sorted((rng.randrange(len(text) + 1), rng.randrange(len(text) + 1)))
        j = min(j, i + rng.choice([1, 1, 4, 30]))
        piece = rng.choice([*'[]{},:"\\/-+.0123456789eEtfnu \n\r\t\0é日😀', "null", "tru", "NaN", "//", "\ufeff", "\xa0"])
        text = rng.choice(
            [
                text[:i],
                text[:i] + text[j:],
                text[:i] + piece + text[i:],
                text[:i] + piece + text[j:],
                text[:j] + text[i:],
            ]
        )
    return text


def deep(rng):
    levels = MOST_LEVELS + rng.choice([-1, 0, 0, 1, 1, 2, 300])
    brackets = [rng.choice(["[]", "{}"]) for _ in range(levels)]
    start = "".join("[" if b == "[]" else '{"a":' for b in brackets[:-1])
    ends = "".join(b[1] for b in reversed(brackets[:-1]))
    side = rng.choice(["", "", "[],"]) if brackets[0] == "[]" else ""
    return start[:1] + side + start[1:] + brackets[-1] + ends


def write_texts(folder, seed):
    """Writes `texts.txt`, and returns the lines that fuzz_json.kr has to print. Without a seed, the file
    has every short text made of a few characters."""
    if seed is None:
        sets = [('[]{},:"1 ', 5), ("-+01.e", 5), ('"\\u0n\n', 5)]
        texts = ["".join(p) for chars, n in sets for k in range(n + 1) for p in itertools.product(chars, repeat=k)]
        # Every one-byte character and some longer ones, by themselves and after a backslash.
        chars = [*map(chr, range(128)), "é", "日", "😀"]
        texts += [t for c in chars for t in (c, f'"{c}"', f'"\\{c}"', f'"\\u004{c}"', f"[1{c}]", f"1.{c}")]
        # Every escape at the edges of the two halves, by itself and in pairs.
        edges = ["0000", "007f", "0080", "07ff", "0800", "d7ff", "d800", "dbff", "dc00", "dfff", "e000", "ffff"]
        texts += [f'"\\u{a}"' for a in edges] + [f'"\\u{a}\\u{b}"' for a in edges for b in edges]
        # Whole numbers around the edges of `int` and `float`, and the same with one more digit. The last 64 bits
        # of the last one are the same as those of the smallest `int`.
        middles = [0, 1 << 53, 10**18, 1 << 63, 10**19, 1 << 64, 3 << 63]
        whole = [sign * (middle + more) for middle in middles for more in (-1, 0, 1) for sign in (1, -1)]
        texts += [f"{number}{end}" for number in whole for end in ("", "", ".0", "e0", "0", "1", "00")]
        # The same edges with the point in every place. The last ones don't fit in a `u64`.
        edges = [(1 << 53) + more for more in (-1, 0, 1, 2, 3)] + [10**19 - 1, (1 << 64) + 1, (10 << 64) + 5]
        texts += [f"{str(n)[:at]}.{str(n)[at:]}" for n in edges for at in range(1, len(str(n)))]
        texts += [f"-0.{'0' * zeros}{n}" for n in (1, *edges) for zeros in range(20)]
        # Each is compared to the one before it, and they only differ in one place.
        texts += ['{"a":1}', '{"b":1}', '{"b":2}', '{"b":2,"c":3}', '{"c":3,"b":2}', '{"c":3}', "[[1],2]", "[[1],3]", "[[4],3]"]
    else:
        rng = random.Random(seed)
        texts = []
        for _ in range(1500):
            if texts and rng.random() < 0.2:
                # The one before it, or almost. So there are values that are equal, also with other spaces.
                text = re.sub(rf"(?<=[\[,:{{]) *", lambda _: " " * rng.randrange(2), texts[-1])
                texts.append(text if rng.random() < 0.5 else damaged(rng, text))
                continue
            text = near_json_number(rng) if rng.random() < 0.2 else deep(rng) if rng.random() < 0.02 else random_json(rng)
            texts.append(damaged(rng, text) if rng.random() < 0.4 else text)
    return write_json_texts(folder, texts)


def long_json_numbers(folder, _):
    """Numbers that take far too long if the time grows faster than their length."""
    digits = "1234567890" * 100_000
    numbers = [digits, digits, digits[:-1] + "1", "-" + digits, "1" + "0" * 308, "2" + "0" * 308, "9" * 309, "0." + digits, "0." + digits, digits + "e-1000000"]
    return write_json_texts(folder, [*numbers, digits + ".5", digits + "e1", digits + "x", f"[{digits},{digits}]", f"[{digits},-{digits}]"])


def write_json_texts(folder, texts):
    with open(os.path.join(folder, "texts.txt"), "wb") as f:
        for text in texts:
            data = text.encode()
            f.write(b"%d\n%s\n" % (len(data), data))
    lines, before = [], None
    for text in texts:
        more, before = json_answers(text, before)
        lines += more
    return lines


# ----------------------------------------------------------------------------------------------
# Markdown
# ----------------------------------------------------------------------------------------------


SIGNS = {"·": " ", "→": "\t", "␍": "\r", "␀": "\0", "⍽": "\xa0"}
MARKDOWN = [
    *["*", "**", "***", "_", "__", "`", "``", "[", "](", "](/a)", '](/a "', "](<", ")", "![", "!", "<", ">", "\\", "|", ":"],
    *["\n", "\n", "\n\n", "\n    ", "\n\t", "  \n", "\\\n", "\r\n", " ", "  ", "é", "“", "日", "😀", "\xa0", "\0", "\x01", "\x7f"],
    *["\n# ", "\n## a\n", "\n===\n", "\n---\n", "\n- ", "\n* ", "\n1. ", "\n7) ", "\n> ", "\n>", "\n```", "\n~~~ ", "\n  "],
    *["\n|a|b|\n|-|:-:|\n|", "\n|--|\n", "a|b", "\\|", "&amp;", "&copy;", "&#106;", "&", "&lt;", "&quot;", '"', "'", '" onclick="a'],
    *["<script>", "</p>", "</code>", "<img src=x onerror=a>", "<!--", "-->", "<http://a", "<https://a.b>", "<a@b.c>"],
    *["javascript:", "JaVa\tScript:", "java&Tab;script:", "&#106;avascript:", "javascript&colon;", "%6aavascript:"],
    *["](javascript:a)", "](\x01javascript:a)", "](data:text/html,a)", "vbscript:", "<javascript:a>", "mailto:", "tel:", "//"],
    *["[a]", "[a]", "![a]", "[a][]", "[b][a]", "][a]", "][b]", "\n\n[a]: /a\n", '\n\n[b]: </b c>\n"b"\n', "\n[a]:", "\n[b]: b 'b"],
    *["\n\n[a]: javascript:a\n", "\n\n[b]: <\x01javascript:a>\n", "\n\n[b]: data:text/html,a\n"],
]
LINK = {"href", "title"}
ATTRIBUTES = {
    **{tag: set() for tag in "p ul li blockquote pre hr br em strong table thead tbody tr".split()},
    **{f"h{level}": {"id"} for level in range(1, 7)},
    **{"a": LINK, "img": {"src", "alt", "title"}, "ol": {"start"}, "code": {"class"}, "th": {"style"}, "td": {"style"}},
}


INLINE = {"a", "img", "strong", "em", "code", "br"}
BLOCKS = {"p", "ul", "ol", "blockquote", "pre", "hr", "table", *(f"h{level}" for level in range(1, 7))}
# The tags that can be directly in another tag. The page itself is "". Those that are not here can only
# have `INLINE` tags in them.
INSIDE = {
    **{"": BLOCKS, "blockquote": BLOCKS, "li": BLOCKS | INLINE, "ul": {"li"}, "ol": {"li"}},
    **{"pre": {"code"}, "code": set(), "table": {"thead", "tbody"}, "thead": {"tr"}, "tbody": {"tr"}},
    "tr": {"th", "td"},
}


class PageCheck(html.parser.HTMLParser):
    """Reads a page and collects what is wrong with it."""

    def __init__(self, page):
        super().__init__()
        self.open, self.ids, self.problems, self.words = [], [], [], ""
        self.feed(page)
        self.close()
        if self.open:
            self.problems.append(f"{self.open} not closed")
        if len(set(self.ids)) != len(self.ids) or "" in self.ids:
            self.problems.append(f"slugs {self.ids}")

    def handle_starttag(self, tag, attributes):
        for name, value in [("", ""), *attributes]:
            if tag not in ATTRIBUTES or (name and name not in ATTRIBUTES[tag]):
                self.problems.append(f"{name} in <{tag}>")
            elif name in ("href", "src"):
                # A browser skips these characters before it looks at what kind of address it is.
                address = re.sub(r"[\t\r\n]", "", value).lstrip("".join(map(chr, range(33))))
                kind = re.match(r"([^/?#:]*):", address)
                if kind and kind[1].lower() not in ("http", "https", "mailto", "tel"):
                    self.problems.append(f"address {value!r}")
            elif name == "style" and value not in ("text-align:left", "text-align:right", "text-align:center"):
                self.problems.append(f"style {value!r}")
            elif name == "id":
                self.ids.append(value)
            self.words += f" {value}"
        around = self.open[-1] if self.open else ""
        if tag not in INSIDE.get(around, INLINE) or (tag == "a" and "a" in self.open):
            self.problems.append(f"<{tag}> inside {self.open}")
        if tag not in ("br", "hr", "img"):
            self.open.append(tag)

    def handle_endtag(self, tag):
        if not self.open or self.open.pop() != tag:
            self.problems.append(f"</{tag}> in the wrong place")

    def handle_data(self, data):
        self.words += data

    def handle_other(self, data):
        self.problems.append(f"{data!r} was not made safe")

    handle_comment = handle_decl = handle_pi = unknown_decl = handle_other


def make_pages(program, texts, timeout=120):
    """Returns the HTML and the lines about the headings that fuzz_markdown.kr makes of each text."""
    with tempfile.TemporaryDirectory() as folder:
        with open(os.path.join(folder, "texts.txt"), "wb") as f:
            for text in texts:
                data = text.encode()
                f.write(b"%d\n%s\n" % (len(data), data))
        p = subprocess.run([program], cwd=folder, env=ENV, capture_output=True, timeout=timeout)
    pages, out, at = [], p.stdout, 0
    while p.returncode == 0 and at < len(out):
        end = out.index(b"\n", at)
        length, headings = map(int, out[at:end].split())
        at = end + 1 + length + 1
        lines = out[at:].split(b"\n", headings)[:headings] if headings else []
        pages.append((out[end + 1 : at - 1].decode(), [line.decode() for line in lines]))
        at += sum(len(line) + 1 for line in lines)
    if p.returncode != 0 or len(pages) != len(texts):
        raise RuntimeError(f"exit {p.returncode}, {len(pages)} of {len(texts)} pages\n{p.stderr.decode()[:2000]}")
    return pages


def markdown_examples(program):
    names, texts, want = [], [], []
    for part in open(os.path.join(HERE, "markdown_examples.txt")).read().split("\n=== ")[1:]:
        for sign, character in SIGNS.items():
            part = part.replace(sign, character)
        name, _, body = part.partition("\n")
        text, _, page = body.partition("=>\n")
        names.append(name)
        texts.append(text)
        want.append(page.strip("\n").replace("\0", "\ufffd"))
    for name, a, (b, _) in zip(names, want, make_pages(program, texts)):
        problem = difference(a.split("\n"), b.removesuffix("\n").split("\n"))
        if problem:
            return f"{name}: {problem}"
    return None


def random_markdown(rng):
    """Returns a text, and the words in it."""
    parts, words = [], []
    for _ in range(rng.choice([4, 10, 30])):
        parts.append(rng.choice(MARKDOWN))
        if rng.random() < 0.4:
            words.append(f"w{len(words)}w")
            parts.append(words[-1])
    return "".join(parts), words


def markdown_pages(programs, seed):
    """Checks that random Markdown gives a page that is safe and has all the words."""
    rng = random.Random(seed)
    texts = [random_markdown(rng) for _ in range(2000)]
    pages, *others = [make_pages(program, [text for text, _ in texts]) for program in programs]
    if any(other != pages for other in others):
        return "the programs made different pages"
    for (text, words), (page, headings) in zip(texts, pages):
        check = PageCheck(page)
        slugs = [line.split(" ", 2)[1] for line in headings]
        if slugs != check.ids:
            check.problems.append(f"headings {slugs}, but the page has {check.ids}")
        # Only the first word after ``` is kept, a table has no place for cells that are too many, and
        # lines such as `[a]: /b` are not shown.
        if not re.search(r"```|~~~|<table|\]:", text + page):
            check.problems += [f"{word} is missing" for word in words if word not in check.words]
        if check.problems:
            return f"{text!r} gave {page!r}: {check.problems}"
    return None


def long_markdown(program):
    """Checks that long texts take time in step with their length, also when they are made to be slow."""
    n = 50000
    starts = ["*a ", "*a **a ", "*a_ ", "[", "![", "[a](", "[a](<b", '[a](b "', "`a``b", "\\`", "<", "<http://a", "&a", "> ", "- "]
    texts = [start * n for start in starts]
    texts += ["*" * n + "a" + "*" * n, "[" * n + "a" + "](b)" * n, "[a](" + "(" * n + ")" * n, " " * n + "a" + " " * n]
    texts += ["".join("a" + "`" * i for i in range(600)), "".join("  " * (i % 90) + "- a\n" for i in range(n // 5))]
    texts += [line * n for line in ("- a\n\n", "# a\n", "a\n", "```\n\n", "    a\n", "\n", "=\n", "|-|-|\n", "a  \n")]
    texts += ["![" * n + "a" * n + "](b)" * n, "[a]: /b\n\n" + "![" * n + "a" + "][a]" * n, "[a][" * n, "[a]: " * n]
    texts += ["[a]: /b\n" * n + "\n" + "[a]" * n, "[a]: /" + "b" * n + "\n\n" + "[a]" * n, "[a]: /b\n===\n" * n]
    texts += ["".join(f"[a{i}]: /b\n" for i in range(n)) + "\n" + "".join(f"[A{i}]" for i in range(n)), "[a]: b\n'c\n" * n]
    texts += ["|a" * (n // 10) + "|\n" + "|-" * (n // 10) + "|\n" + "|\n" * (n // 10), "|a|b|\n|-|-|\n" + "|c|d|\n" * n]
    try:
        pages = make_pages(program, texts, 60)
    except subprocess.TimeoutExpired:
        return "took longer than 60 seconds"
    for text, (page, _) in zip(texts, pages):
        if len(page) > 30 * len(text) + 1000:
            return f"{text[:20]!r}... with {len(text)} characters gave a page with {len(page)}"
    return None


def write_markdown(folder, seed):
    rng = random.Random(seed)
    with open(os.path.join(folder, "texts.txt"), "wb") as f:
        for _ in range(500):
            data = random_markdown(rng)[0].encode()
            f.write(b"%d\n%s\n" % (len(data), data))


# ----------------------------------------------------------------------------------------------
# HTTP
# ----------------------------------------------------------------------------------------------

LIMITS = (8192, 32768, 100, 1048576)
METHODS = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]
TOKEN = rb"[!#$%&'*+\-.^_`|~0-9A-Za-z]+"
HOST = re.compile(rb"([A-Za-z0-9._-]+|\[[0-9A-Fa-f.]*:[0-9A-Fa-f:.]*\])(:([0-9]*))?")


class Refused(Exception):
    """The status that a request is refused with."""


class Unfinished(Exception):
    """The rest of a request is missing."""


def is_utf8(data):
    try:
        data.decode()
        return True
    except UnicodeDecodeError:
        return False


def is_host(value):
    match = HOST.fullmatch(value)
    return match is not None and int(match[3] or 0) <= 65535


def decoded(text, plus=False):
    """What percent_decode has to give for some bytes."""
    if plus:
        text = text.replace(b"+", b" ")
    parts = re.split(rb"%([0-9A-Fa-f]{2})", text)
    data = b"".join(bytes.fromhex(part.decode()) if i % 2 else part for i, part in enumerate(parts))
    if any(b"%" in part for part in parts[::2]) or b"\0" in data:
        return None
    try:
        return data.decode()
    except UnicodeDecodeError:
        return None


def query_line(text):
    pairs = [part.partition(b"=") for part in text.split(b"&") if part]
    pairs = [(decoded(name, True), decoded(value, True)) for name, _, value in pairs]
    if len(pairs) > 1000 or any(None in pair for pair in pairs):
        return None
    return "query" + "".join(f" {a.encode().hex()}={b.encode().hex()}" for a, b in pairs)


class HttpReader:
    """Does what RequestReader has to do, but with all bytes at once."""

    def __init__(self, data, limits):
        self.data, self.at, self.limits, self.lines = data, 0, limits, []
        # The limits that this input needs.
        self.most = [1, 1, 1, 1]

    def needs(self, i, size):
        self.most[i] = max(self.most[i], size)
        return size > self.limits[i]

    def line(self, most, status):
        text = re.compile(rb"[^\r\n]*").match(self.data, self.at)[0]
        if len(text) > most:
            raise Refused(status)
        if status == 414:
            self.needs(0, len(text))
        end = self.data[self.at + len(text) : self.at + len(text) + 2]
        if end in (b"", b"\r"):
            raise Unfinished
        if end != b"\r\n":
            raise Refused(400)
        self.at += len(text) + 2
        return text

    def header(self):
        """The limits come first, whatever is wrong in the line. HTTP leaves that open."""
        line = self.line(self.limits[1] - self.used, 431)
        if not line:
            return None
        self.used += len(line)
        self.count += 1
        self.needs(1, self.used)
        if self.needs(2, self.count):
            raise Refused(431)
        match = re.fullmatch(rb"(" + TOKEN + rb"):([^\x00-\x08\x0a-\x1f\x7f]*)", line)
        if not match or not is_utf8(line):
            raise Refused(400)
        return match[1].decode().lower(), match[2].strip(b" \t")

    def take(self, size):
        if len(self.data) - self.at < size:
            raise Unfinished
        self.at += size
        return self.data[self.at - size : self.at]

    def first_line(self):
        line = self.line(self.limits[0], 414) or self.line(self.limits[0], 414)
        match = re.fullmatch(rb"(" + TOKEN + rb") ([\x21-\x7e]*) HTTP/(\d\.\d)", line, re.A)
        if not match:
            raise Refused(400)
        method, target, version = match.groups()
        if version not in (b"1.0", b"1.1"):
            raise Refused(505)
        if method.decode() not in METHODS:
            raise Refused(501)
        full = re.fullmatch(rb"(?i:https?)://([^/?]*)([^#]*)", target)
        host = None
        if full and is_host(full[1]):
            host, target = full.groups()
            target = b"/" + target if target[:1] != b"/" else target
        elif target != b"*" or method != b"OPTIONS":
            if target[:1] != b"/" or b"#" in target:
                raise Refused(400)
        path, _, query = target.partition(b"?")
        if decoded(path) is None:
            raise Refused(400)
        return method.decode(), path, query, host, version == b"1.0"

    def body(self, headers, is_old):
        lengths = [value for name, value in headers if name == "content-length"]
        codings = [value for name, value in headers if name == "transfer-encoding"]
        if not codings:
            if not lengths:
                return b""
            if len(lengths) > 1 or not re.fullmatch(rb"[0-9]+", lengths[0]):
                raise Refused(400)
            if self.needs(3, int(lengths[0])):
                raise Refused(413)
            return int(lengths[0])
        codings = [word.strip(b" \t").lower() for word in b",".join(codings).split(b",")]
        if is_old or lengths or codings[-1] != b"chunked" or codings.count(b"chunked") > 1:
            raise Refused(400)
        if len(codings) > 1:
            raise Refused(501)
        return None

    def chunks(self):
        body = b""
        while True:
            line = self.line(self.limits[0], 431)
            match = re.fullmatch(rb"([0-9A-Fa-f]{1,16})((?:[ \t]*;[^\x00-\x08\x0a-\x1f\x7f]*)?)", line)
            if not match or not is_utf8(line):
                raise Refused(400)
            self.needs(0, len(line))
            self.used += len(match[2])
            if self.needs(1, self.used):
                raise Refused(431)
            size = int(match[1], 16)
            if self.needs(3, len(body) + size):
                raise Refused(413)
            if size == 0:
                while self.header():
                    pass
                return body
            body += self.take(size)
            for byte in b"\r\n":
                if self.take(1)[0] != byte:
                    raise Refused(400)

    def request(self):
        """Reads one request, and returns whether another one can follow."""
        self.used = self.count = 0
        method, path, query, host, is_old = self.first_line()
        headers = []
        while header := self.header():
            headers.append(header)
        hosts = [value for name, value in headers if name == "host"]
        if len(hosts) > 1 or (not hosts and not is_old) or any(h and not is_host(h) for h in hosts):
            raise Refused(400)
        if host:
            headers = [h for h in headers if h[0] != "host"] + [("host", host)]
        words = [w.strip(b" \t").lower() for name, v in headers if name == "connection" for w in v.split(b",")]
        keep = b"close" not in words and (not is_old or b"keep-alive" in words)
        body = self.body(headers, is_old)
        expect = [w.strip(b" \t").lower() for name, v in headers if name == "expect" for w in v.split(b",")]
        if not is_old and any(word != b"100-continue" for word in expect):
            raise Refused(417)
        body = self.chunks() if body is None else self.take(body) if body else b""
        fields = [decoded(path).encode().hex(), path.hex(), query.hex(), str(keep).lower(), body.hex()]
        self.lines.append(f"request {method} {' '.join(fields)}")
        self.lines += [f"header {name} {value.hex()}" for name, value in headers]
        self.lines.append(query_line(query) or "no query")
        return keep

    def answers(self):
        try:
            while True:
                start = self.at
                if not self.request():
                    return [*self.lines, "closed"]
        except Refused as status:
            return [*self.lines, f"refused {status}"]
        except Unfinished:
            # An empty line alone isn't a request yet.
            return [*self.lines, "done" if self.data[start:] in (b"", b"\r\n") else "cut off"]


def good_chunks(rng):
    """A body in chunks, and headers after it."""
    out = b""
    for _ in range(rng.randrange(4)):
        data = rng.choice([b"a", b"hello", b"\r\n0\r\n\r\n", b"GET / HTTP/1.1\r\n", bytes(range(240, 256)), b"x" * 40])
        size = rng.choice(["%x", "%X", "%04x", "%016x"]) % len(data)
        out += size.encode() + rng.choice([b"", b"", b"", b";a", b" ;a=b", b';a="b;c"']) + b"\r\n" + data + b"\r\n"
    return out + rng.choice([b"0", b"0", b"000", b"0;a"]) + b"\r\n" + rng.choice([b"", b"", b"Sum: 1\r\n"]) + b"\r\n"


# Texts that have hidden a request from some server before, and others that can go wrong.
ODD = [
    *[b"\r\n", b"\n", b"\r", b"\r\r\n", b"\n\r\n", b"\0", b"\t", b" ", b"  ", b"\x0b", b"\x0c", b"\x7f", b"\xa0", b"\xff"],
    *["é".encode(), b":", b",", b";", b"#", b"%", b"%0", b"%00", b"%2f", b"%c3%a9", b"%ff", b"+", b"-", b"0x", b"_", b"@", b"\\"],
    *[b"0\r\n\r\n", b"\r\n ", b"\r\n\t", b"\r\nX: y", b"\r\n\r\n", b"GET / HTTP/1.1\r\nHost: a\r\n\r\n", b"F" * 17],
]
TARGETS = [
    *["/", "/", "/a/b?c=d&e", "/a%20b/%C3%A9?q=%26+1", "/?a=%zz", "//a/../b", "/a|b[]?x[]={1}", "*", "/%2e%2e%2fb", "/a?b?c"],
    *["http://b.example/c?d", "HTTP://b.example:81", "https://[::1]:8080/", "http://", "http:///a", "http://a@b/", "a", "", "/#a"],
    *["ftp://a/", "/%", "/%00", "/%ff", "http://b.example?x", "http://b.example:99999/", "b.example:443"],
]
HOSTS = ["a.example", "a.example:8080", "127.0.0.1", "[::1]", "[::1]:80", "", "a_b", "a:b", "a:65536", "a,b", "a/b", "a@b", "[a", ":80", "a b", "[1]"]
LENGTHS = ["0", "5", "5", "05", "+5", "-5", "5 ", "5,5", "5, 5", "0x5", "5.0", "", "99", "1048577", "9" * 30, "1" + "0" * 20, "٥"]
CODINGS = ["chunked", "chunked", "Chunked", "\tchunked ", "gzip, chunked", "chunked, chunked", "chunked, gzip", "identity", "", "xchunked"]
CODINGS += ["chunked;q=1", "\x0bchunked", ",chunked", "chunked,", '"chunked"', "chun ked"]


def random_request(rng):
    def pick(good, all_of_them):
        return rng.choice(good if rng.random() < 0.93 else all_of_them)

    version = pick(["1.1"], ["1.0", "1.0", "1.0", "1.2", "2.0", "0.9", "11", "1.1 "])
    method = pick(METHODS, [*METHODS, "get", "TRACE", "CONNECT", "PRI", "G@T", "", "X-Y"])
    line = f"{method} {pick(TARGETS[:2], TARGETS)} HTTP/{version}"
    headers = [f"Host: {pick(HOSTS[:5], HOSTS)}"] if rng.random() < 0.97 else []
    more = ["X: 1", "Accept: */*", "Host: b", "Connection: close", "Connection: Keep-Alive", "connection: a, CLOSE", "Expect: 100-Continue", "Expect: x"]
    more += ["X: 1", "x: é", "X:", "X:\t1 \t", "A B: 1", "Content-Length : 5", " X: 1", ": 1", "X", "Cookie: a=b; c", "Transfer_Encoding: chunked"]
    headers += rng.choices(more, k=rng.choice([0, 0, 0, 1, 1, 2]))
    body = b""
    kind = rng.random()
    if kind < 0.35:
        length = pick(["5"], LENGTHS)
        body = b"x=%41"[: int(length) if length in ("0", "5") else 5]
        headers.append(f"{rng.choice(['Content-Length', 'content-length', 'CONTENT-LENGTH'])}: {length}")
    if kind > 0.65 or kind < 0.04:
        headers.append(f"{rng.choice(['Transfer-Encoding', 'TRANSFER-encoding'])}: {pick(['chunked'], CODINGS)}")
        body = good_chunks(rng)
    if rng.random() < 0.03:
        headers.append(rng.choice(headers or ["X: 1"]))
    rng.shuffle(headers)
    return "".join(line + "\r\n" for line in [line, *headers, ""]).encode() + body


def spoiled(rng, data):
    """The same bytes with something added, left out, repeated or cut off."""
    if rng.random() < 0.2:
        return data[: rng.randrange(len(data))]
    for _ in range(rng.choice([1, 1, 2, 3])):
        a, b = rng.randrange(len(data) + 1), rng.choice([0, 0, 1, 2, 8])
        data = data[:a] + rng.choice([rng.choice(ODD), rng.choice(ODD), b"", data[a : a + b] * 2]) + data[a + b :]
    return data


def random_step(rng):
    """One line of `http.txt`, with the lines that it has to print."""
    data = b"".join(rng.choice([b"", b"", b"", b"\r\n"]) + random_request(rng) for _ in range(rng.choice([1, 1, 2, 3])))
    if rng.random() < 0.4:
        data = spoiled(rng, data)
    reader = HttpReader(data, LIMITS)
    want, limits = reader.answers(), LIMITS
    if rng.random() < 0.3:
        # Limits that are just enough, or one too small. They have to fit in an `int`.
        limits = [min(most, (1 << 63) - 1) - (rng.random() < 0.2) for most in reader.most]
        want = HttpReader(data, limits).answers()
    # How the bytes are cut must not make a difference.
    cuts = [rng.choice([1, 2, 3, 7, 50]), 1 << 20]
    return [(f"read {' '.join(map(str, limits))} {cut} {data.hex()}", want) for cut in cuts]


def answer_step(rng):
    """A response with headers that can have line ends in them, and the bytes that have to be sent."""
    is_head, keep, code = rng.random() < 0.3, rng.random() < 0.5, rng.choice([200, 204, 304, 404])
    body = rng.choice([b"", b"hi", bytes(range(256))])
    names = ["X", "x", "Set-Cookie", "Content-Length", "CONNECTION", "Transfer-Encoding", "", "A B", "A:", "A\r\nB", "é", "A\0"]
    values = ["", "1", " a b\t", "é", "a\r\nX: y", "a\nb", "a\r", "\r\n\r\n<p>", "a\0", "\x1b", "\x7f", "a\tb", "\n"]
    given = [(rng.choice(names[: rng.choice([3, 12])]), rng.choice(values[: rng.choice([4, 13])])) for _ in range(rng.randrange(5))]
    want, headers = [], []
    for i, (name, value) in enumerate(given, 5):
        if not re.fullmatch(TOKEN, name.encode()) or re.search(r"[^\t -~é]", value):
            want.append(f"refused {i}")
            continue
        if i % 3 == 0:
            headers = [h for h in headers if h[0] != name.lower()]
        headers.append((name.lower(), value.strip(" \t")))
    reason = {200: "OK", 204: "No Content", 304: "Not Modified", 404: "Not Found"}[code]
    lines = [f"HTTP/1.1 {code} {reason}"]
    lines += [f"{a}: {b}" for a, b in headers if a not in ("content-length", "connection", "transfer-encoding")]
    lines += [f"content-length: {len(body)}"] if code not in (204, 304) else []
    lines += [f"connection: {'keep-alive' if keep else 'close'}", "", ""]
    sent = "\r\n".join(lines).encode() + (body if code in (200, 404) and not is_head else b"")
    fields = [f"{name.encode().hex()}={value.encode().hex()}" for name, value in given]
    step = ["answer", str(is_head).lower(), str(keep).lower(), str(code), body.hex(), *fields]
    return " ".join(step), [*want, sent.hex()]


def find_step(rng):
    """Some routes and a path, with the route that has to be found."""
    texts = ["", "a", "b", "a b", ":x", ":y", ":x", "*r", "*", ":", ":a-b", "é"]
    good = ["", "a", "b", ":x", ":y"]
    routes, want = [], []
    for i in range(rng.randrange(1, 8)):
        parts = [rng.choice(good if rng.random() < 0.9 else texts) for _ in range(rng.choice([1, 2, 2, 3]))]
        parts += ["*r"] if rng.random() < 0.3 else []
        path = rng.choice(["/"] * 30 + [""]) + "/".join(parts)
        routes.append((rng.choice(["GET", "GET", "POST", "HEAD"]), path))
    method = rng.choice(["GET", "GET", "POST", "HEAD", "PUT"])
    pieces = ["a", "b", "", "a%2Fb", "a%20b", "%C3%A9", "..", "%61", "a%2", "%00", "c"]
    path = rng.choice(["/"] * 30 + ["", "*"]) + "/".join(rng.choices(pieces[: rng.choice([3, 11])], k=rng.choice([1, 2, 2, 3])))

    added = []
    for i, (kind, route) in enumerate(routes):
        parts = route.split("/")
        names = [part[1:] for part in parts if part[:1] in (":", "*")]
        shape = [part[0] if part[:1] in (":", "*") else "/" + part for part in parts]
        fine = parts[0] == "" and len(parts) > 1 and "*" not in shape[:-1] and len(set(names)) == len(names)
        if not fine or not all(re.fullmatch("[A-Za-z0-9_]+", name) for name in names) or (kind, shape) in [a[:2] for a in added]:
            want.append(f"refused {i}")
            continue
        added.append((kind, shape, names, i))
    found = path.split("/")
    texts = [decoded(part.encode()) for part in found]
    fitting = []
    for kind, shape, names, i in added:
        pattern = "/".join({":": "([^/]+)", "*": "(.*)"}.get(part, re.escape(part[1:])) for part in shape)
        # An encoded `/` isn't the end of a part, so another character takes its place here.
        match = None if None in texts else re.fullmatch(pattern, "/".join(t.replace("/", "\1") for t in texts), re.S)
        if match:
            exact = [{":": 1, "*": 2}.get(part, 0) for part in shape]
            values = [value.replace("\1", "/") for value in match.groups()]
            fitting.append((exact, kind, i, "".join(f" {a.encode().hex()}={b.encode().hex()}" for a, b in zip(names, values))))
    best = [f for f in fitting if f[1] == method] or [f for f in fitting if f[1] == "GET" and method == "HEAD"]
    if best:
        _, _, i, values = min(best)
        want.append(f"route {i}{values}")
    elif fitting:
        kinds = {kind for _, kind, _, _ in fitting}
        kinds |= {"HEAD"} if "GET" in kinds else set()
        want.append(f"allow {', '.join(kind for kind in METHODS if kind in kinds)}")
    else:
        want.append("not found")
    return " ".join(["find", method, path.encode().hex(), *(f"{a}:{b.encode().hex()}" for a, b in routes)]), want


def text_steps(rng):
    """Texts to encode and decode."""
    pieces = [b"a", b"%41", b"%", b"%4", b"%zz", b"%00", b"%2B", b"+", b"&", b"=", "é".encode(), b"%C3%A9", b"%c3", b"%FF", b"\0", b"%25", b" "]
    text = b"".join(rng.choices(pieces[: rng.choice([2, 17])] + [b"=", b"&"], k=rng.randrange(8)))
    plain = decoded(text)
    yield f"decode {text.hex()}", ["none" if plain is None else f"text {plain.encode().hex()}"]
    yield f"query {text.hex()}", [query_line(text) or "none"]
    yield f"encode {text.hex()}", [urllib.parse.quote(text, safe="")]
    # Bytes at the edges of what UTF-8 allows.
    edges = [0x00, 0x41, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xE1, 0xED, 0xEF, 0xF0, 0xF1, 0xF4, 0xF5, 0xFF]
    data = bytes(rng.choices(edges, k=rng.randrange(6)))
    try:
        data.decode()
        yield f"text {data.hex()}", [f"text {data.hex()}"]
    except UnicodeDecodeError:
        yield f"text {data.hex()}", ["none"]


def long_requests():
    """Input that takes far too long if the reader looks at any byte again and again."""
    head = b"POST / HTTP/1.1\r\nHost: a\r\n"
    size = LIMITS[3]
    many = b"GET /a?b HTTP/1.1\r\nHost: a\r\n\r\n" * 30000
    body = head + b"Content-Length: %d\r\n\r\n" % size + b"a" * size
    chunks = head + b"Transfer-Encoding: chunked\r\n\r\n" + b"1\r\na\r\n" * (size // 4) + b"0\r\n\r\n"
    line = b"GET /" + b"a" * 8000 + b" HTTP/1.1\r\nHost: a\r\nX: " + b"b" * 32000 + b"\r\n\r\n"
    for data, cut in [(many, 1 << 30), (many, 1000), (body, 1 << 30), (body, 1), (chunks, 1 << 30), (chunks, 1), (line * 20, 1)]:
        yield f"read {' '.join(map(str, LIMITS))} {cut} {data.hex()}", HttpReader(data, LIMITS).answers()


def wrong_and_too_many():
    """A header that is wrong and also one too many. Each kind of mistake has to give the same answer, also if the
    bytes arrive one by one. The first request is one that a random run found."""
    found = b"DELETE / HTTP/1.1\r\nTRANSFER-encoding: chunked\r\nHost: a@b\r\nconnectio\xa0\r\nLOSE\r\n\r\n"
    head = b"GET / HTTP/1.1\r\nHost: a\r\nX: 1\r\n"
    wrong = [b"X: \xff", b"\xff: 1", b"X\xff", b"X: \0", b"X : 1", b" X: 1", b"X", b": 1"]
    chunked = b"POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n"
    for data in [found, *(start + line + b"\r\n\r\n" for start in (head, chunked) for line in wrong)]:
        for most, status in [(2, 431), (3, 400)]:
            for cut in [1, 7, 1 << 20]:
                yield f"read 18 60 {most} 48 {cut} {data.hex()}", [f"refused {status}"]


def every_byte():
    """Requests with each byte and some longer characters in each place, and every way to write those."""
    places = ["G%T / HTTP/1.1|Host: a||", "GET /% HTTP/1.1|Host: a||", "GET / HTTP/1.%|Host: a||", "GET /%41%HTTP/1.1|Host: a||"]
    places += ["GET / HTTP/1.1|Host: a%b||", "GET / HTTP/1.1|Host: [::%]||", "GET / HTTP/1.1|Host: [::1]%80||", "GET / HTTP/1.1|Host: a:1%||", "GET http://%/ HTTP/1.1|Host: a||"]
    places += ["GET / HTTP/1.1|Host: a|X%Y: 1||", "GET / HTTP/1.1|Host: a|X: 1%2||", "GET / HTTP/1.1|Host: a%|X: 1||", "GET / HTTP/1.1|Host: a|%X: 1||"]
    places += ["GET / HTTP/1.1|Host: a|Content-Length: 1%||abcdefghijklmnopqrst", "GET / HTTP/1.1|Host: a||%"]
    chunked = "GET / HTTP/1.1|Host: a|Transfer-Encoding: "
    places += [chunked + "chunked%||0||", chunked + "chunked||1%|a|0||", chunked + "chunked||1;a%|a|0||", chunked + "chunked||1|a%|0||"]
    places += [chunked + "chunked||1|a|0|%X: 1||", chunked + "chunked||0|X%: 1||"]
    for place in places:
        before, _, after = place.replace("|", "\r\n").encode().rpartition(b"%")
        for text in [*(bytes([byte]) for byte in range(256)), "é".encode(), "日".encode(), "😀".encode()]:
            data = before + text + after
            yield f"read {' '.join(map(str, LIMITS))} 1000 {data.hex()}", HttpReader(data, LIMITS).answers()
    for byte in range(128):
        yield f"encode {byte:02x}", [urllib.parse.quote(chr(byte), safe="")]
        plain = decoded(b"%4" + bytes([byte]))
        yield f"decode 2534{byte:02x}", ["none" if plain is None else f"text {plain.encode().hex()}"]
    starts = [0x7F, 0x80, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xE1, 0xEC, 0xED, 0xEE, 0xEF, 0xF0, 0xF1, 0xF3, 0xF4, 0xF5, 0xF7, 0xF8, 0xFF]
    seconds = [0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0]
    for data in itertools.product(starts, [None, *seconds], [None, 0x7F, 0x80, 0xBF, 0xC0], [None, 0x7F, 0x80, 0xBF, 0xC0]):
        data = bytes(byte for byte in data if byte is not None)
        try:
            data.decode()
            yield f"text {data.hex()}", [f"text {data.hex()}"]
        except UnicodeDecodeError:
            yield f"text {data.hex()}", ["none"]


def cookie_items(values):
    """The cookies in some headers. A name has to be right, and everything counts up to the next `;`."""
    for value in values:
        for part in value.split(";"):
            match = re.fullmatch(r"[ \t]*([^=]*?)[ \t]*=[ \t]*(.*?)[ \t]*", part, re.S)
            if match and re.fullmatch(TOKEN.decode(), match[1]):
                yield match[1], match[2]


def cookies_step(values):
    want = [f"refused {i}" for i, value in enumerate(values, 1) if re.search(r"[\x00-\x08\x0a-\x1f\x7f]", value)]
    items = cookie_items(value.strip(" \t") for value in values if not re.search(r"[\x00-\x08\x0a-\x1f\x7f]", value))
    line = "cookies" + "".join(f" {name.encode().hex()}={value.encode().hex()}" for name, value in items)
    return " ".join(["cookies", *(value.encode().hex() for value in values)]), [*want, line]


def browser_cookie(text):
    """Reads `Set-Cookie` as a browser does, which is in section 5.2 of RFC 6265."""
    first, *rest = text.split(";")
    name, _, value = first.partition("=")
    found = {"name": name.strip(" \t"), "value": value.strip(" \t")}
    for part in rest:
        name, _, value = part.partition("=")
        found[name.strip(" \t").lower()] = value.strip(" \t")
    return found


def cookie_step(name, value, path="/", domain=None, seconds=None, flags="hs", others="lax"):
    fields = [name.encode().hex(), value.encode().hex(), path.encode().hex(), "-" if domain is None else domain.encode().hex()]
    step = " ".join(["cookie", *fields, "-" if seconds is None else str(seconds), f"-{flags}", others])
    seen = r"[!-~]"
    low = name.lower()
    right = [
        re.fullmatch(TOKEN.decode(), name),
        re.fullmatch(rf'((?![",;\\]){seen})*', value) and len(name + value) <= 4096,
        re.fullmatch(rf"/((?!;){seen})*", path) and len(path) <= 1024,
        domain is None or (re.fullmatch(r"[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*", domain) and len(domain) <= 253),
        "s" in flags or (others != "none" and not low.startswith(("__secure-", "__host-"))),
        not low.startswith("__host-") or (path == "/" and domain is None),
    ]
    if not all(right):
        return step, ["refused"]
    want = {"name": name, "value": value, "path": path, "samesite": others.title()}
    want |= {"domain": domain} if domain is not None else {}
    want |= {"max-age": str(max(seconds, 0))} if seconds is not None else {}
    want |= {"httponly": ""} if "h" in flags else {}
    want |= {"secure": ""} if "s" in flags else {}
    names = {"path": "Path", "domain": "Domain", "max-age": "Max-Age", "httponly": "HttpOnly", "secure": "Secure", "samesite": "SameSite"}
    text = f"{name}={value}" + "".join(f"; {title}" + (f"={want[key]}" if want[key] else "") for key, title in names.items() if key in want)
    if browser_cookie(text) != want:
        raise ValueError(f"a browser reads {text!r} as {browser_cookie(text)}")
    return step, [f"cookie {text}"]


def field_of(text):
    """Reads a header such as `form-data; name="a"`. Returns None if it is wrong."""
    kind, _, rest = text.partition(";")
    params = {}
    while rest := rest.lstrip(" \t"):
        if rest[0] == ";":
            rest = rest[1:]
            continue
        match = re.match(rf'({TOKEN.decode()})=(?:"((?:\\["\\]|\\(?!["\\])|[^"\\])*)"|({TOKEN.decode()}))[ \t]*(?:;|$)', rest)
        if not match or match[1].lower() in params:
            return None
        params[match[1].lower()] = match[3] if match[2] is None else re.sub(r'\\(["\\])', r"\1", match[2])
        rest = rest[match.end() :]
    return kind.strip(" \t").lower(), params


def form_answer(content_type, body, limits):
    """The parts of a form, or a status. It cuts the body at all boundaries first, and Kraken goes step by step."""
    most, most_headers, most_part, most_body = limits
    field = field_of(content_type)
    if field is None:
        return 400
    if field[0] != "multipart/form-data":
        return 415
    boundary = field[1].get("boundary", "")
    if not re.fullmatch(r'((?!["\\])[ -~]){1,70}', boundary) or boundary.endswith(" "):
        return 400
    if len(body) > most_body:
        return 413
    mark = b"--" + boundary.encode()
    body = b"\r\n" + re.sub(rb"^(\r\n)*", b"", body)
    before, *pieces = body.split(b"\r\n" + mark)
    if before or not pieces:
        return 400
    parts = []
    for i, piece in enumerate(pieces):
        is_last = i == len(pieces) - 1
        if piece.startswith(b"--"):
            rest = (b"\r\n" + mark).join(pieces[i:])[2:]
            return parts if re.fullmatch(rb"(\r\n)*", rest) else 400
        # The line end before the next boundary can also be the one after this boundary, or end the headers.
        piece += b"" if is_last else b"\r\n"
        if not piece.startswith(b"\r\n"):
            return 400
        if len(parts) == most:
            return 413
        headers, left, piece = [], most_headers, piece[2:]
        while not piece.startswith(b"\r\n"):
            if piece.startswith(mark):
                return 400
            line, end, piece = piece.partition(b"\r\n")
            left -= len(line)
            if left < 0:
                return 413
            match = re.fullmatch(rb"(%s):((?:[\t -~]|[\x80-\xff])*)" % TOKEN, line)
            try:
                text = match and match[2].decode().strip(" \t")
            except UnicodeDecodeError:
                return 400
            if not end or not match:
                return 400
            headers.append((match[1].decode().lower(), text))
            if not piece:
                return 400
        if is_last:
            return 400
        content = piece[2:-2]
        if len(content) > most_part:
            return 413
        places = [value for name, value in headers if name == "content-disposition"]
        types = [value for name, value in headers if name == "content-type"]
        field = field_of(places[0]) if len(places) == 1 else None
        if field is None or field[0] != "form-data" or "name" not in field[1] or len(types) > 1:
            return 400
        codings = [word for name, value in headers if name == "content-transfer-encoding" for word in value.split(",")]
        if any(word.strip(" \t").lower() not in ("binary", "8bit", "7bit") for word in codings):
            return 415
        parts.append((field[1]["name"], field[1].get("filename"), types[0] if types else None, headers, content))
    return 400


FORM_LIMITS = (1000, 8192, 1048576, 1048576)


def form_step(content_type, body, limits=FORM_LIMITS):
    step = f"form {' '.join(map(str, limits))} {content_type.encode().hex()} {body.hex()}"
    parts = form_answer(content_type, body, limits)
    if isinstance(parts, int):
        return step, [f"refused {parts}"]
    text = lambda value: "-" if value is None else value.encode().hex()
    lines = [f"form {len(parts)}"]
    for name, filename, kind, headers, content in parts:
        lines.append(f"part {text(name)} {text(filename)} {text(kind)} {content.hex()}")
        lines += [f"header {name} {text(value)}" for name, value in headers]
    return step, lines


BOUNDARIES = ["b", "b", "--", "-", "a:b", "b--", "x" * 70, "----WebKitFormBoundary7MA4YWxkTrZu0gW", "a b", "b;c", "="]


def random_form(rng):
    """A form with parts that are almost boundaries, and what has to be read from it."""
    boundary = rng.choice(BOUNDARIES)
    mark = f"--{boundary}".encode()
    pieces = [b"\r\n", b"\r", b"\n", b"--", mark[:-1], mark[1:], b"\r\n" + mark[:-1], b"\n" + mark, b"\r" + mark, b" " + mark, b"a", b"\0", b"\xff", "é".encode()]
    quoted = rng.random() < 0.3 or not re.fullmatch(TOKEN.decode(), boundary)
    content_type = f'multipart/form-data; boundary="{boundary}"' if quoted else f"multipart/form-data; boundary={boundary}"
    body, parts = rng.choice([b"", b"", b"\r\n"]), []
    for _ in range(rng.randrange(4)):
        name = rng.choice(["a", "b", "", "é", "a b", "a;b", "a=b", "C:\\x", "%22"])
        filename = rng.choice([None, None, "", "a.txt", "../../a", "日本.png", "a\\b", "x;name=b"])
        kind = rng.choice([None, "text/plain", "image/png; a=b"])
        content = b"".join(rng.choices(pieces, k=rng.choice([0, 1, 2, 5, 9])))
        if (b"\r\n" + content).find(b"\r\n" + mark) >= 0:
            continue
        place = f'form-data; name="{name}"' + ("" if filename is None else f'; filename="{filename}"')
        headers = [("Content-Disposition", place)] + ([] if kind is None else [("content-TYPE", kind)])
        rng.shuffle(headers)
        lines = b"".join(f"{a}:{rng.choice(['', ' '])}{b}\r\n".encode() for a, b in headers)
        body += mark + b"\r\n" + lines + b"\r\n" + content + b"\r\n"
        parts.append((name, filename, kind, [(a.lower(), b) for a, b in headers], content))
    body += mark + b"--" + rng.choice([b"", b"\r\n", b"\r\n\r\n"])
    return content_type, body, parts


def random_form_step(rng):
    content_type, body, parts = random_form(rng)
    if form_answer(content_type, body, FORM_LIMITS) != parts:
        raise ValueError(f"the Python version of the form is wrong for {content_type!r} {body!r}")
    limits = FORM_LIMITS
    if rng.random() < 0.4:
        limits = tuple(rng.choice([most, rng.randrange(size)]) for most, size in zip(limits, [4, 90, 30, 300]))
    if rng.random() < 0.5:
        for _ in range(rng.randrange(1, 3)):
            i = rng.randrange(len(body) + 1)
            new = rng.choice([b"", b"", b"\r\n", b"\n", b"\r", b"-", b"--", b" ", b":", b'"', b";", b"b", b"\xc3", b"\0", body[: rng.randrange(99)]])
            body = body[:i] + new + body[i + rng.choice([0, 0, 1, 2, 9]) :]
    if rng.random() < 0.1:
        i = rng.randrange(len(content_type) + 1)
        content_type = content_type[:i] + rng.choice(["", ";", '"', " ", "=", "é", "\\", "a"]) + content_type[i + rng.randrange(2) :]
    return form_step(content_type, body, limits)


def cookies_and_forms(rng):
    names = ["a", "b", "session", "__Host-a", "__secure-b", "A", "", "a b", "é"]
    values = ["", "1", "a b", '"x"', "a=b", "é", "%20", "a,b", "\tx "]
    headers = []
    for _ in range(rng.randrange(4)):
        pairs = [rng.choice(names) + rng.choice(["=", "=", "=", " = ", ""]) + rng.choice(values) for _ in range(rng.randrange(5))]
        headers.append(rng.choice(["; ", ";", " ;  ", ";;"]).join(pairs))
    yield cookies_step(headers)
    yield cookie_step(
        rng.choice(names),
        rng.choice(["", "1", "abc", "a%20b", "a=b", "a b", "a;b", 'a"', "a\r\nb"]),
        rng.choice(["/", "/", "/a", "a", "", "/;", "/ "]),
        rng.choice([None, None, "example.com", "a.b.example", ".example.com", "a..b", "", "a b"]),
        rng.choice([None, 0, -5, 60, 1 << 40]),
        rng.choice(["", "h", "s", "hs"]),
        rng.choice(["strict", "lax", "none"]),
    )
    for _ in range(3):
        yield random_form_step(rng)


# The first three are what curl sent, and the next three what Chrome sent, but shorter. The last one has names
# without quotes and a `filename*`, as .NET writes them.
REAL_FORMS = [
    ("----------------------fH", '--{}\r\nContent-Disposition: form-data; name="title"\r\n\r\nGrüße\r\n--{}\r\nContent-Disposition: form-data; name="file"; filename="q%22uo te.txt"\r\nContent-Type: text/plain\r\n\r\na\r\nb\0\r\n--{}--\r\n'),
    ("----------------------8V", '--{}\r\nContent-Disposition: form-data; name="file"; filename="a\\\\b.txt"\r\nContent-Type: text/x\r\n\r\na\r\nb\0\r\n--{}--\r\n'),
    ("----------------------9a", '--{}\r\nContent-Disposition: form-data; name="empty"\r\n\r\n\r\n--{}--\r\n'),
    ("----WebKitFormBoundary26qJ", '--{}\r\nContent-Disposition: form-data; name="t"\r\n\r\nx\r\ny\r\n--{}\r\nContent-Disposition: form-data; name="f"; filename=""\r\nContent-Type: application/octet-stream\r\n\r\n\r\n--{}--\r\n'),
    ("----WebKitFormBoundaryvhfe", '--{}\r\nContent-Disposition: form-data; name="line%0D%0Aend"\r\n\r\n1\r\n2\r\n3\r\n--{}\r\nContent-Disposition: form-data; name=""; filename="na%22me\\x.bin"\r\nContent-Type: application/octet-stream\r\n\r\n\r\n--\r\n--{}--\r\n'),
    ("----WebKitFormBoundaryHCcs", "--{}--\r\n"),
    ("0a1b-2c", "--{}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: form-data; name=a; filename=b.txt; filename*=utf-8''b.txt\r\n\r\nx\r\n--{}--\r\n"),
]
ODD_TYPES = [
    *("", "multipart/form-data", "multipart/form-data;", "multipart/form-data; boundary=", 'multipart/form-data; boundary=""', "multipart/form-data; boundary=b"),
    *("MULTIPART/Form-Data ;; Boundary=b ;", 'multipart/form-data;boundary="b"', "multipart/form-data; boundary=b; boundary=b", "multipart/form-data; boundary=b; boundary=c"),
    *("multipart/form-data; boundary = b", "multipart/form-data; boundary=b b", 'multipart/form-data; boundary="b', 'multipart/form-data; boundary="b"b', "multipart/form-data, boundary=b"),
    *("multipart/form-data; charset=utf-8; boundary=b", "multipart/mixed; boundary=b", "text/plain", "application/x-www-form-urlencoded", 'multipart/form-data; boundary="b "'),
    *('multipart/form-data; boundary="\\b"', 'multipart/form-data; boundary="\\""', "multipart/form-data; boundary=é", 'multipart/form-data; boundary="é"', "multipart/form-data; boundary=*****"),
    *(f"multipart/form-data; boundary={'b' * size}" for size in (69, 70, 71)),
]


def odd_cookies_and_forms():
    for size in range(6):
        for letters in itertools.product("ab=; \t\"", repeat=size):
            yield cookies_step(["".join(letters)])
    yield cookies_step(["a=1", "b=2; a=3"])
    yield cookies_step(["a=\u00a0", "\u00a0a=1", "a=1\u2003;b=2"])
    for c in [*map(chr, range(128)), "\x80", "é", "😀"]:
        yield cookies_step([f"a{c}b=1; c={c}; d=x{c}y"])
        for text in (c, f"a{c}", f"{c}a", f"a{c}b"):
            yield from (cookie_step(text, "1"), cookie_step("a", text), cookie_step("a", "1", f"/{text}"), cookie_step("a", "1", "/", text))
    for name, flags, others, path, domain in itertools.product(
        ["a", "__Secure-a", "__secure-a", "__Host-a", "__HOST-a", "__Host", "_Host-a"], ["", "h", "s", "hs"], ["strict", "lax", "none"], ["/", "/a", ""], [None, "a.b"]
    ):
        yield cookie_step(name, "1", path, domain, None, flags, others)
    for size in (4095, 4096):
        yield cookie_step("a", "b" * size)
    for size in (1023, 1024):
        yield cookie_step("a", "b", "/" + "c" * size)
    for size in (253, 254):
        yield cookie_step("a", "b", "/", "a" * size)
    for seconds in (-(1 << 63), -1, 0, 1, (1 << 63) - 1):
        yield cookie_step("a", "1", "/", None, seconds)

    for boundary, text in REAL_FORMS:
        yield form_step(f"multipart/form-data; boundary={boundary}", text.replace("{}", boundary).encode())
    plain = b'--b\r\nContent-Disposition: form-data; name="a"\r\n\r\n1\r\n--b--'
    for kind in ODD_TYPES:
        yield form_step(kind, plain)
        yield form_step(f"multipart/form-data; {kind.partition(';')[2]}", plain)
    # Each character in the boundary, also if it is the same in the form.
    for c in [*map(chr, range(128)), "é", '\\"', "\\\\"]:
        for text in (f"a{c}b", c, f"a{c}", f"{c}b"):
            boundary = re.sub(r"\\(.)", r"\1", text)
            body = f"--{boundary}--".encode()
            yield form_step(f"multipart/form-data; boundary={text}", body)
            yield form_step(f'multipart/form-data; boundary="{text}"', body)
    # Two boundaries in a row, also where there are too many parts.
    part = b"--b\r\nContent-Disposition: form-data; name=a\r\n\r\n\r\n"
    for most in range(4):
        for parts in range(4):
            for count in range(1, 4):
                for end in ("", "--", "\r\n", "\r\n--b--"):
                    body = part * parts + b"\r\n".join([b"--b"] * count) + end.encode()
                    yield form_step("multipart/form-data; boundary=b", body, (most, 100, 100, 1000))
    # A header that is cut off exactly where it gets too long.
    for size in range(5):
        yield form_step("multipart/form-data; boundary=b", b"--b\r\nabc", (1, size, 1, 100))
    # Every odd text in every place, and each place where the form can be cut off.
    base = b'\r\n--b\r\nContent-Disposition: form-data; name="a"; filename=x\r\nContent-Type: c/d\r\n\r\n1\r\n2\r\n--b\r\nA: 1\r\ncontent-disposition: form-data;name=c\r\n\r\n\r\n--b--\r\n'
    odd = [b"", b"\r\n", b"\r", b"\n", b"--b", b"\r\n--b", b"\r\n--b--", b"\n--b", b"-", b"b", b" ", b"\t", b";", b"=", b":", b'"', b"\\", b'\\"', b"*", b"\0", b"\x7f", b"\xff", "é".encode()]
    for i in range(len(base) + 1):
        yield form_step("multipart/form-data; boundary=b", base[:i])
        for text in odd:
            yield form_step("multipart/form-data; boundary=b", base[:i] + text + base[i:])
            yield form_step("multipart/form-data; boundary=b", base[:i] + text + base[i + 1 :])
    # Each limit, from one less than the form needs to one more.
    needed = (2, max(len(b'Content-Disposition: form-data; name="a"; filename=xContent-Type: c/d'), 0), 4, len(base))
    for i in range(4):
        for more in (-1, 0, 1):
            limits = [*FORM_LIMITS]
            limits[i] = needed[i] + more
            yield form_step("multipart/form-data; boundary=b", base, limits)
    head = b'--b\r\nContent-Disposition: form-data; name="a"'
    for coding in ["binary", "8BIT", "7bit", "base64", "quoted-printable", "", "binary, base64", " Binary "]:
        yield form_step("multipart/form-data; boundary=b", head + f"\r\nContent-Transfer-Encoding: {coding}\r\n\r\n1\r\n--b--".encode())
    # These take far too long if any byte is looked at again and again.
    size = 1 << 20
    for text in [b"\r\n--", b"\r\n", b"\r", b"\r\n--" + b"x" * 69, b"--b"]:
        yield form_step(f"multipart/form-data; boundary={'x' * 70}", (head.replace(b"--b", b"--" + b"x" * 70) + b"\r\n\r\n" + text * (size // len(text)))[: size - 80] + b"\r\n--" + b"x" * 70 + b"--")
    many = b"".join(b";a%d=1" % i for i in range(100_000))
    yield form_step("multipart/form-data; boundary=b", head + many + b"\r\n\r\n1\r\n--b--", (1, 1 << 30, 1, 1 << 30))
    small = head + b"\r\n\r\n\r\n"
    yield form_step("multipart/form-data; boundary=b", small * 1000 + b"--b--")
    yield form_step("multipart/form-data; boundary=b", small * 1001 + b"--b--")
    for text in [b"a:\r\n" * 5000, b"a:" + b"b" * 9000, b"; a=1" * 1600, b'; a="' + b'\\"' * 3000 + b'"']:
        yield form_step("multipart/form-data; boundary=b", head + b"\r\n"[: 2 if text[:1] == b"a" else 0] + text + b"\r\n\r\n1\r\n--b--")


def write_http(folder, seed):
    """Writes `http.txt`, and returns the lines that fuzz_http.kr has to print. The seed can also be one of
    these functions, which give the same steps each time."""
    is_random = not callable(seed)
    rng = random.Random(seed if is_random else 0)
    steps = [] if is_random else [*seed()]
    for _ in range(1000 if is_random else 0):
        steps += random_step(rng)
        steps += [answer_step(rng), find_step(rng), *text_steps(rng), *cookies_and_forms(rng)]
    with open(os.path.join(folder, "http.txt"), "w") as f:
        f.writelines(line + "\n" for line, _ in steps)
    return [line for _, want in steps for line in want]


# ----------------------------------------------------------------------------------------------
# CSV
# ----------------------------------------------------------------------------------------------

DELIMITERS = {"comma": ",", "semicolon": ";", "tab": "\t", "pipe": "|"}
MARK = "\ufeff"


def csv_error(text, at, message):
    before = text[:at]
    return f"error line {before.count(chr(10)) + 1}, column {at - before.rfind(chr(10))}: {message}"


def csv_rows(text, delimiter):
    """The rows of a file, each with the place where it starts. If something is wrong, these are the rows
    before that, and the line that says what it is."""
    text = text.removeprefix(MARK)
    rows, i = [], 0
    while i < len(text):
        start, row = i, []
        while True:
            is_quoted = text[i : i + 1] == '"'
            if is_quoted:
                match = re.compile(r'"((?:[^"]|"")*)"(?!")').match(text, i)
                if not match:
                    return rows, csv_error(text, i, "this `\"` is never closed")
                value = match[1].replace('""', '"')
            else:
                match = re.compile(rf'[^"\r\n{re.escape(delimiter)}]*').match(text, i)
                value = match[0]
            i = match.end()
            row.append(value)
            next_one = text[i : i + 1]
            if next_one != delimiter:
                break
            i += 1
        if next_one in ("", "\n"):
            i += len(next_one)
        elif text[i : i + 2] == "\r\n":
            i += 2
        elif next_one == "\r":
            return rows, csv_error(text, i, "expected `\\n` after `\\r`")
        elif is_quoted:
            name = "a tab" if delimiter == "\t" else f"`{delimiter}`"
            return rows, csv_error(text, i, f"expected {name} or the end of the line after the closing `\"`")
        else:
            return rows, csv_error(text, i, "a value with a `\"` in it has to be in quotes")
        rows.append((start, row))
    return rows, None


def python_rows(text, delimiter):
    """What the module `csv` in Python reads from a file that is right. It has no values in an empty line."""
    csv.field_size_limit(1 << 30)
    reader = csv.reader(io.StringIO(text.removeprefix(MARK), newline=""), delimiter=delimiter, strict=True)
    return [row or [""] for row in reader]


def csv_text(rows, delimiter):
    special = re.compile(rf'["\r\n{re.escape(delimiter)}]|^{MARK}')
    out = []
    for row in filter(None, rows):
        is_empty = len(row) == 1 and not row[0]
        values = ['"' + value.replace('"', '""') + '"' if is_empty or special.search(value) else value for value in row]
        out.append(delimiter.join(values) + "\r\n")
    return "".join(out)


def rows_text(rows):
    return "/".join(",".join("x" + value.encode().hex() for value in row) for row in rows)


def table_answer(text, delimiter, rows, error):
    """The table in a file. The first mistake counts."""
    if not text:
        return [csv_error("", 0, "expected a line with the names of the columns")]
    columns = rows[0][1] if rows else []
    twice = [i for i, column in enumerate(columns) if column in columns[: min(i, 100)]]
    if twice:
        other = columns.index(columns[twice[0]])
        return [csv_error(text, 0, f"columns {other + 1} and {twice[0] + 1} have the same name")]
    found = [columns]
    for start, row in rows[1:]:
        if len(columns) > 1 and text[start] in "\r\n":
            continue
        if len(row) != len(columns):
            values = "1 value" if len(row) == 1 else f"{len(row)} values"
            there = "is 1 column" if len(columns) == 1 else f"are {len(columns)} columns"
            return [csv_error(text, start, f"the row has {values}, but there {there}")]
        found.append(row)
    if error:
        return [error]
    return [f"table {rows_text(found[:1])} {len(found) - 1} {rows_text(found[1:])}", f"text {csv_text(found, delimiter).encode().hex()}"]


def csv_step(kind, name, text):
    """A file to read, as rows or as a table."""
    delimiter = DELIMITERS[name]
    found, error = csv_rows(text, delimiter)
    rows = [row for _, row in found]
    if not error and rows != python_rows(text, delimiter):
        raise ValueError(f"Python reads {text!r} in another way")
    if kind == "table":
        want = table_answer(text.removeprefix(MARK), delimiter, found, error)
    else:
        want = [error] if error else [f"rows {len(rows)} {rows_text(rows)}", f"text {csv_text(rows, delimiter).encode().hex()}"]
    return f"{kind} {name} {text.encode().hex()}", want


def write_step(name, rows):
    return f"write {name} {rows_text(rows)}", [f"text {csv_text(rows, DELIMITERS[name]).encode().hex()}"]


def short_files():
    """Every file made of a few characters."""
    for size in range(7):
        for letters in itertools.product('a,"\n\r', repeat=size):
            yield csv_step("parse", "comma", "".join(letters))
            if size < 6:
                yield csv_step("table", "comma", "".join(letters))
    for size in range(5):
        for letters in itertools.product([*'aé,;\t|"\n ', MARK, "\0"], repeat=size):
            if size < 4 or letters[0] in ('"', MARK):
                yield csv_step("parse", rng_name(letters), "".join(letters))
    for size in range(4):
        for row in itertools.product(["", "a", ",", '"', "\r\n", MARK, " ", "é;\t|"], repeat=size):
            for name in DELIMITERS:
                yield write_step(name, [row, ("",), row])


def long_files():
    """Files that take far too long if any byte is looked at again and again."""
    many = 200_000
    for text in ["a,b\r\n" * many, "a\n" + "\n" * many, ",".join(map(str, range(many))), '"' + '""' * many + '"', '"' + '""' * many, "a\n" * many + '"', "é" * many]:
        yield csv_step("parse", "comma", text)
        yield csv_step("table", "comma", text)


def rng_name(letters):
    """Another delimiter for each file, but always the same for one file."""
    return list(DELIMITERS)[sum(map(ord, letters)) % 4]


def random_csv(rng):
    name = rng.choice(list(DELIMITERS))
    delimiter = DELIMITERS[name]
    pieces = ["a", "1", " ", "é", "😀", '"', '""', "\r", "\n", "\r\n", *DELIMITERS.values(), MARK, "\0", "=1", "-"]
    width = rng.choice([1, 2, 3, 5])
    rows = [["".join(rng.choices(pieces, k=rng.choice([0, 1, 1, 2, 6]))) for _ in range(width)] for _ in range(rng.randrange(6))]
    if rng.random() < 0.2:
        rows = [row[: rng.randrange(width + 1)] for row in rows]
    yield write_step(name, rows)
    text = rng.choice(["", "", MARK])
    for row in rows:
        quoted = ['"' + value.replace('"', '""') + '"' if rng.random() < 0.3 or re.search(rf'["\r\n{re.escape(delimiter)}]', value) else value for value in row]
        text += delimiter.join(quoted) + rng.choice(["\r\n", "\n", "\n", "\n\n"])
    if rng.random() < 0.3:
        text = text.rstrip("\r\n")
    if rng.random() < 0.4:
        i = rng.randrange(len(text) + 1)
        text = text[:i] + rng.choice(["", "", *pieces]) + text[i + rng.randrange(3) :]
    yield csv_step("parse", name, text)
    yield csv_step("table", name, text)


def write_csv(folder, seed):
    """The seed can also be `short_files` or `long_files`."""
    rng = random.Random(0 if callable(seed) else seed)
    steps = [*seed()] if callable(seed) else [step for _ in range(1500) for step in random_csv(rng)]
    with open(os.path.join(folder, "csv.txt"), "w") as f:
        f.writelines(line + "\n" for line, _ in steps)
    return [line for _, want in steps for line in want]


# ----------------------------------------------------------------------------------------------
# Hexadecimal digits, base64, hashes and signatures
# ----------------------------------------------------------------------------------------------


def from_hex(text):
    try:
        return binascii.unhexlify(text.encode())
    except binascii.Error:
        return None


def from_base64(text, url):
    """Python skips wrong signs and extra bits. So a text is only right if its bytes give the same text."""
    signs = b"-_" if url else b"+/"
    # Python 3.15 warns about these, because later versions will skip them as well.
    if url and ("+" in text or "/" in text):
        return None
    try:
        data = base64.b64decode(text.encode() + b"=" * (-len(text) % 4 if url else 0), signs)
    except binascii.Error:
        return None
    again = base64.b64encode(data, signs).decode()
    return data if (again.rstrip("=") if url else again) == text else None


def encode_step(data):
    url = base64.urlsafe_b64encode(data).decode().rstrip("=")
    usual = base64.b64encode(data).decode()
    return f"encode {data.hex()}", [f"hex {data.hex()}", f"base64 {usual}", f"url {url}"]


def decode_step(text):
    found = {"hex": from_hex(text), "base64": from_base64(text, False), "url": from_base64(text, True)}
    want = [f"{name} {'none' if data is None else data.hex()}" for name, data in found.items()]
    return f"decode {text.encode().hex()}", want


def hash_step(data, size):
    return f"hash {data.hex()} {size}", [f"hash {hashlib.sha256(data).hexdigest()}"]


def hmac_step(key, data):
    return f"hmac {key.hex()} {data.hex()}", [f"hmac {hmac.digest(key, data, 'sha256').hex()}"]


def same_step(a, b):
    return f"same {a.hex()} {b.hex()}", [f"same {'true' if a == b else 'false'}"]


def all_bytes():
    """Every length around the blocks of 64 bytes, and every short text of a few signs."""
    rng = random.Random(1)
    for n in range(200):
        data = rng.randbytes(n)
        yield encode_step(data)
        yield hash_step(data, n % 7 + 1)
        yield hash_step(data, 64)
        yield hmac_step(data, b"data")
        yield hmac_step(b"key", data)
        yield same_step(data, data)
        yield same_step(data, data + b"\0")
        # One wrong bit in each place.
        for i in range(n):
            yield same_step(data, data[:i] + bytes([data[i] ^ 1 << rng.randrange(8)]) + data[i + 1 :])
    for n in range(1, 131):
        yield hash_step(rng.randbytes(130), n)
    for length in range(6):
        for signs in itertools.product("Aaf9/_=" if length < 5 else "AQ-=", repeat=length):
            yield decode_step("".join(signs))
    # Each character in each place of a good text.
    for good in ["4bF0", "Zm9v", "Zm9vZg==", "Zm9vZm8=", "Zm9vZg", "Zm9vZm8"]:
        for i in range(len(good)):
            for n in [*range(0x180), 0x662, 0x2028, 0xFF10, 0xFF21, 0x1F991]:
                yield decode_step(good[:i] + chr(n) + good[i + 1 :])


def random_bytes(rng):
    data = rng.randbytes(rng.choice([rng.randrange(10), rng.randrange(300), rng.randrange(3000)]))
    key = rng.randbytes(rng.choice([rng.randrange(70), 63, 64, 65, rng.randrange(300)]))
    yield encode_step(data)
    # The driver hashes everything again after each piece, so a long input has at most 20 pieces.
    yield hash_step(data, max(len(data) // 20, rng.choice([1, 63, 64, 65, rng.randrange(1, 200)])))
    yield hmac_step(key, data)
    # Two lists that are the same, or have a few other bytes.
    other = bytearray(data)
    for _ in range(rng.randrange(3)):
        if other:
            other[rng.randrange(len(other))] = rng.randrange(256)
    yield same_step(data, bytes(other))
    # A good text, or one with a few mistakes.
    short = data[: rng.randrange(20)]
    make = rng.choice([bytes.hex, lambda b: b.hex().upper(), lambda b: base64.b64encode(b).decode()])
    text = list(rng.choice([make(short), base64.urlsafe_b64encode(short).decode().rstrip("=")]))
    for _ in range(rng.choice([0, 0, 1, 1, 2])):
        i = rng.randrange(len(text) + 1)
        text[i : i + rng.randrange(2)] = rng.choice(["", "=", "==", "A", "f", "9", "+", "/", "-", "_", " ", "\n", "é", "\0"])
    yield decode_step("".join(text))


class WrongPattern(Exception):
    """A pattern that can't be read, with the column of the mistake."""


REGEX_CLASSES = {"d": ((48, 57),), "s": ((9, 13), (32, 32))}
MOST_REGEX_STEPS = 10000
REGEX_CHECKS = {"b": "edge", "B": "no edge", "A": "start", "z": "end"}


def regex_class(letter):
    """Returns the ranges of `\\d`, `\\s` or `\\w`. Only `\\w` is for all languages."""
    return make_unicode.word_ranges() if letter == "w" else REGEX_CLASSES[letter]


class RegexReader:
    """Reads a pattern as std/regex does. Each part is a tuple:
    - ("set", ranges, is_not, ignore_case) for one character
    - ("check", kind)
    - ("repeat", part, least, most, is_lazy)
    - ("group", part, number)
    - ("join", parts) and ("either", parts)"""

    def __init__(self, text):
        self.text, self.at, self.groups, self.names = text, 0, 0, set()

    def read(self):
        flags = frozenset()
        start = re.match(r"\(\?([ims]+)\)", self.text)
        if start:
            flags, self.at = frozenset(start[1]), start.end()
        part = self.either(flags, 0)
        if self.at < len(self.text):
            self.wrong()
        return part

    def wrong(self, at=None):
        raise WrongPattern((self.at if at is None else at) + 1)

    def match(self, pattern):
        found = re.compile(pattern, re.ASCII).match(self.text, self.at)
        if found:
            self.at = found.end()
        return found

    def either(self, flags, depth):
        parts = [self.join(flags, depth)]
        while self.match(r"\|"):
            parts.append(self.join(flags, depth))
        return parts[0] if len(parts) == 1 else ("either", parts)

    def join(self, flags, depth):
        parts = []
        while self.at < len(self.text) and self.text[self.at] not in "|)":
            parts.append(self.repeated(self.part(flags, depth)))
        return ("join", parts)

    def part(self, flags, depth):
        ignore_case, start, c = "i" in flags, self.at, self.text[self.at]
        if c in "*+?{":
            self.wrong()
        if c == "(":
            return self.group(flags, depth)
        if c == "[":
            return self.set(ignore_case)
        if c == "\\":
            letter = self.text[start + 1 : start + 2]
            if letter and letter in "bBAz":
                self.at += 2
                return ("check", REGEX_CHECKS[letter])
            if letter and letter in "dDsSwW":
                self.at += 2
                return ("set", regex_class(letter.lower()), letter.isupper(), False)
            code = self.escaped()
            return ("set", ((code, code),), False, ignore_case)
        self.at += 1
        if c == ".":
            return ("set", () if "s" in flags else ((10, 10),), True, False)
        if c in "^$":
            return ("check", ("line " if "m" in flags else "") + ("start" if c == "^" else "end"))
        return ("set", ((ord(c), ord(c)),), False, ignore_case)

    def repeated(self, part):
        start = self.at
        sign = self.match(r"[*+?{]")
        if not sign:
            return part
        least, most = {"*": (0, None), "+": (1, None), "?": (0, 1), "{": (0, 0)}[sign[0]]
        if sign[0] == "{":
            least = most = self.count()
            if self.match(","):
                most = None if self.text[self.at : self.at + 1] == "}" else self.count()
            if not self.match("}"):
                self.wrong()
            if most is not None and most < least:
                self.wrong(start)
        if part[0] == "check":
            self.wrong(start)
        is_lazy = bool(self.match(r"\?"))
        if self.match(r"[*+?{]"):
            self.wrong(self.at - 1)
        return ("repeat", part, least, most, is_lazy)

    def count(self):
        start = self.at
        digits = self.match("[0-9]+")
        if not digits:
            self.wrong()
        if int(digits[0]) > 1000:
            self.wrong(start)
        return int(digits[0])

    def group(self, flags, depth):
        start, number = self.at, None
        if depth == 100:
            self.wrong()
        if self.match(r"\(\?(P<|<(?![=!]))"):
            at = self.at
            name = self.match(r"[a-zA-Z_]\w*")
            if not name:
                self.wrong()
            if self.text[self.at : self.at + 1] != ">":
                self.wrong()
            if name[0] in self.names:
                self.wrong(at)
            self.names.add(name[0])
            self.at += 1
            number = self.groups = self.groups + 1
        elif self.text.startswith("(?", start):
            found = self.match(r"\(\?([ims]*):")
            if not found:
                self.wrong()
            flags = flags | set(found[1])
        else:
            self.at += 1
            number = self.groups = self.groups + 1
        if self.groups > 100:
            self.wrong(start)
        part = self.either(flags, depth + 1)
        if not self.match(r"\)"):
            self.wrong(start)
        return part if number is None else ("group", part, number)

    def escaped(self):
        for pattern in (r"\\x([0-9a-fA-F]{2})", r"\\u\{([0-9a-fA-F]{1,6})\}"):
            start = self.at
            found = self.match(pattern)
            if found:
                code = int(found[1], 16)
                if code > 0x10FFFF or 0xD800 <= code < 0xE000:
                    self.wrong(start)
                return code
        found = self.match(r"\\([nrtfv]|[ -/:-@\[-`{-~])")
        if not found:
            self.wrong()
        return ord({"n": "\n", "r": "\r", "t": "\t", "f": "\f", "v": "\v"}.get(found[1], found[1]))

    def set(self, ignore_case):
        start = self.at
        is_not = self.match(r"\[(\^?)")[1] == "^"
        if self.text[self.at : self.at + 1] == "]":
            self.wrong()
        ranges, is_class = [], r"\\([dDsSwW])"
        while not self.match("]"):
            if self.at == len(self.text):
                self.wrong(start)
            if self.text.startswith("[:", self.at):
                self.wrong()
            item = self.at
            found = self.match(is_class)
            if found:
                ranges += self.class_ranges(found[1])
                if self.text.startswith("-", self.at) and not self.text.startswith("-]", self.at):
                    self.wrong()
                continue
            low = high = self.set_char()
            if self.match(r"-(?!\]|\Z)"):
                if re.compile(is_class).match(self.text, self.at):
                    self.wrong()
                high = self.set_char()
                if high < low:
                    self.wrong(item)
            ranges.append((low, high))
        return ("set", tuple(ranges), is_not, ignore_case)

    def class_ranges(self, letter):
        ranges = regex_class(letter.lower())
        if letter.islower():
            return ranges
        edges = [-1, *[edge for low, high in ranges for edge in (low, high)], 0x110000]
        return [(edges[i] + 1, edges[i + 1] - 1) for i in range(0, len(edges), 2)]

    def set_char(self):
        if self.text[self.at] == "\\":
            return self.escaped()
        self.at += 1
        return ord(self.text[self.at - 1])


@functools.lru_cache(100_000)
def is_in_ranges(ranges, codes):
    return any(low <= code <= high for low, high in ranges for code in codes)


def in_set(part, c):
    _, ranges, is_not, ignore_case = part
    codes = (ord(c), *(make_unicode.same_letters().get(ord(c), []) if ignore_case else []))
    return is_in_ranges(ranges, codes) != is_not


@functools.lru_cache(10_000)
def is_word(c):
    return make_unicode.is_word(ord(c))


def is_word_char(text, i):
    return 0 <= i < len(text) and is_word(text[i])


def holds(kind, text, i):
    return {
        "start": i == 0,
        "end": i == len(text),
        "line start": i == 0 or text[i - 1] == "\n",
        "line end": i == len(text) or text[i : i + 1] == "\n",
        "edge": is_word_char(text, i - 1) != is_word_char(text, i),
        "no edge": is_word_char(text, i - 1) == is_word_char(text, i),
    }[kind]


def regex_steps(part):
    """Turns the parts of a pattern into steps: ("set", ...), ("check", kind), ("keep", place), ("go", step), and
    ("try", step, step), which prefers the first one."""
    steps = []

    def add(part):
        if len(steps) >= MOST_REGEX_STEPS:
            # The whole pattern is too large, so this is not about a place in it.
            raise WrongPattern(1)
        kind = part[0]
        if kind in ("set", "check"):
            steps.append(part)
        elif kind == "group":
            steps.append(("keep", part[2] * 2))
            add(part[1])
            steps.append(("keep", part[2] * 2 + 1))
        elif kind == "join":
            for one in part[1]:
                add(one)
        elif kind == "either":
            ends = []
            for one in part[1][:-1]:
                start = len(steps)
                steps.append(None)
                add(one)
                ends.append(len(steps))
                steps.append(None)
                steps[start] = ("try", start + 1, len(steps))
            add(part[1][-1])
            for end in ends:
                steps[end] = ("go", len(steps))
        else:
            _, inner, least, most, is_lazy = part
            order = lambda more, stop: ("try", stop, more) if is_lazy else ("try", more, stop)
            for _ in range(least if most is not None else least - 1):
                start = len(steps)
                add(inner)
                if len(steps) == start:
                    # Nothing is still nothing if it is repeated a million times.
                    return
            maybe = []
            for _ in range(1 if most is None and least == 0 else (most or least) - least):
                maybe.append(len(steps))
                steps.append(None)
                if most is not None:
                    add(inner)
            if most is None:
                start = len(steps)
                add(inner)
                # As in Go: a loop around something that can match nothing is made in another way.
                is_plain = least == 0 and not can_be_empty(inner)
                steps.append(("go", start - 1) if is_plain else order(start, len(steps) + 1))
            for start in maybe:
                steps[start] = order(start + 1, len(steps))

    add(part)
    if len(steps) >= MOST_REGEX_STEPS:
        raise WrongPattern(1)
    return [*steps, ("done",)]


def find_with_steps(steps, text, start):
    """Tries one way after the other, but never the same step at the same place again. So it needs no more than
    a round through all steps for each character, and std/regex has to find the same."""
    seen = set()
    for first in range(start, len(text) + 1):
        open_ways = [(0, first, {})]
        while open_ways:
            step, i, places = open_ways.pop()
            if (step, i) in seen:
                continue
            seen.add((step, i))
            kind, *rest = steps[step]
            if kind == "done":
                groups = {place // 2: (places[place], places[place + 1]) for place in places if place % 2 == 0 and place + 1 in places}
                return {0: (first, i), **groups}
            if kind == "try":
                open_ways += [(rest[1], i, places), (rest[0], i, places)]
            elif kind == "go":
                open_ways.append((rest[0], i, places))
            elif kind == "keep":
                open_ways.append((step + 1, i, {**places, rest[0]: i}))
            elif kind == "check":
                if holds(rest[0], text, i):
                    open_ways.append((step + 1, i, places))
            elif i < len(text) and in_set(steps[step], text[i]):
                open_ways.append((step + 1, i + 1, places))
    return None


def can_be_empty(part):
    kind = part[0]
    if kind == "set":
        return False
    if kind == "repeat":
        return part[2] == 0 or can_be_empty(part[1])
    if kind == "group":
        return can_be_empty(part[1])
    if kind == "join":
        return all(can_be_empty(one) for one in part[1])
    return kind == "check" or any(can_be_empty(one) for one in part[1])


def has_empty_round(part):
    """Whether something is repeated that can match nothing. There, programs keep different groups."""
    if part[0] == "repeat":
        return can_be_empty(part[1]) or has_empty_round(part[1])
    if part[0] in ("join", "either"):
        return any(has_empty_round(one) for one in part[1])
    return part[0] == "group" and has_empty_round(part[1])


def python_pattern(part, chars):
    """Writes the pattern for `re`. `re` has other letters in `\\w`, so each set has only those of `chars` that are in
    it, which are all characters of the text."""
    kind = part[0]
    listed = lambda chosen: "[" + "".join(rf"\U{ord(c):08x}" for c in chosen) + "]" if chosen else "(?!)"
    if kind == "set":
        return listed([c for c in chars if in_set(part, c)])
    if kind == "check":
        word = listed([c for c in chars if is_word(c)])
        edge = f"(?:(?<={word})(?!{word})|(?<!{word})(?={word}))" if word != "(?!)" else word
        return {"start": r"\A", "end": r"\Z", "line start": "(?m:^)", "line end": "(?m:$)", "edge": edge, "no edge": f"(?!{edge})"}[part[1]]
    if kind == "group":
        return f"({python_pattern(part[1], chars)})"
    if kind == "join":
        return "".join(f"(?:{python_pattern(one, chars)})" if one[0] == "either" else python_pattern(one, chars) for one in part[1])
    if kind == "either":
        return "|".join(python_pattern(one, chars) for one in part[1])
    _, inner, least, most, is_lazy = part
    return f"(?:{python_pattern(inner, chars)}){{{least},{'' if most is None else most}}}{'?' if is_lazy else ''}"


def find_all_with(find, text):
    """All matches, where `find` gives the first one from a place on."""
    at, last = 0, None
    while at <= len(text):
        found = find(at)
        if found is None:
            return
        start, end = found[0]
        if start == end == last:
            at = end + 1
            continue
        yield found
        at = last = end


def regex_answer(pattern, text):
    """The lines that fuzz_regex.kr has to print."""
    reader = RegexReader(pattern)
    try:
        part = reader.read()
        steps = regex_steps(part)
    except WrongPattern as err:
        return [f"wrong {err}"]
    answer = [*find_all_with(lambda at: find_with_steps(steps, text, at), text)]
    # Where something is repeated that can match nothing, each program has its own rules. Here, the matches are
    # those of Go. For all other patterns, `re` has to find the same.
    if not has_empty_round(part):
        with_re = re.compile(python_pattern(part, sorted(set(text))), re.ASCII)

        def find(at):
            found = with_re.search(text, at)
            return found and {i: found.span(i) for i in range(reader.groups + 1) if found.span(i) != (-1, -1)}

        other = [*find_all_with(find, text)]
        if other != answer:
            raise ValueError(f"the two Python versions don't agree on {pattern!r} in {text!r}: {answer} {other}")
    size = [0]
    for c in text:
        size.append(size[-1] + len(c.encode()))
    show = lambda value: value.replace("\\", "\\\\").replace("\n", "\\n")
    lines = [f"found {len(answer)}"]
    for found in answer:
        line = f"{size[found[0][0]]} {size[found[0][1]]}"
        for number in range(1, 12):
            group = found.get(number)
            line += " -" if group is None else f" {size[group[1]] - size[group[0]]}:{show(text[group[0]:group[1]])}"
        lines.append(line)
    return lines


REGEX_PIECES = ["a", "a", "a", "b", "b", "ab", "c", "é", "É", "k", "ọ́", "[à-ÿ]", "日", "_", "-", "1", " ", "\n", ".", ".", "[ab]", "[^a]", "[a-c]", "[^\\n]", "[\\w-]", "[]", "[é-日]", "[!-é]", "[^é]", r"\d", r"\w", r"\s", r"\W", r"\D", r"\S", "[\\d\\s]", "[\\W_]", r"\.", r"\x61", r"\u{e9}", r"\n", "^", "$", r"\b", r"\B", r"\A", r"\z", "()", "(?:)"]
REGEX_OPEN = ["(", "(", "(", "(?:", "(?:", "(?i:", "(?ms:", "(?<n>", "(?P<m>"]
REGEX_REPEATS = ["*", "+", "?", "*?", "+?", "??", "{2}", "{0,1}", "{1,2}", "{0,2}?", "{2,}", "{1,}?", "{0}", "{0,}", "{1}"]


def random_regex(rng, depth=0):
    out = ""
    for _ in range(rng.choice([1, 1, 2, 2, 3, 4])):
        if depth < 3 and rng.random() < 0.35:
            out += rng.choice(REGEX_OPEN) + random_regex(rng, depth + 1) + ")"
        else:
            out += rng.choice(REGEX_PIECES if rng.random() < 0.6 else ["a", "b", "."])
        if rng.random() < 0.35:
            out += rng.choice(REGEX_REPEATS)
        if rng.random() < (0.25 if depth else 0.1):
            out += "|"
    if depth == 0 and rng.random() < 0.1:
        out = rng.choice(["(?i)", "(?m)", "(?s)", "(?ims)"]) + out
    return out


def damaged_regex(rng, pattern):
    for _ in range(rng.randrange(1, 3)):
        i = rng.randrange(len(pattern) + 1)
        pattern = pattern[:i] + rng.choice(["", "", *"()[]{}|*+?\\^$.-,:<>=!0129azbdPi", "(?", "{2,1}", "[^", "[:", "\\u{", "\\x4", "{1001}", "(?<n>"]) + pattern[i + rng.choice([0, 0, 1, 2]) :]
    return pattern


def random_regex_text(rng):
    letters = rng.choice(["ab", "ab", "abc", "aAbB", "ab \n", "aé日_1- \n", "abAé", "aé日😀", "aÉé kK\u212a", "aOọỌ\u0301 é"])
    return "".join(rng.choices(letters, k=rng.choice([0, 1, 2, 3, 4, 6, 9, 14])))


RARE_WORDS = ["zebra", "lion", "tiger", "Zoë", "ọlá", "kiwi", "@", "2026", "x=", "日本", "``{", "@@[", "q"]


def random_search(rng):
    """A pattern that needs rare characters, and a longer text. std/regex jumps over the parts where none of them are,
    and looks at 64 bytes at once for that. Here they are at all places of such a part, and there are near misses."""
    escaped = {word: re.sub(r"([{\[])", r"\\\1", word) for word in RARE_WORDS}
    pieces = [*escaped.values(), *escaped.values(), r"\d", r"\d\d", r"\w+", r"\w*", ".", "[A-Z]", "[xyz]", "[a-z]+", r"\b", "(l|z)", "^", "$", " "]
    ways = ["".join(rng.choices(pieces, k=rng.randint(1, 3))) for _ in range(rng.choice([1, 1, 2, 3]))]
    words = [word for word in RARE_WORDS if any(escaped[word] in way for way in ways)] or RARE_WORDS
    filler = rng.choice(["a", "e ", "lorem ipsum ", "é", "aé", "日", "zebrz lioo ", "tig zeb li", "12-", "\n"])
    text = []
    for _ in range(rng.randint(1, 5)):
        text.append((filler * 130)[: rng.choice([0, 1, rng.randint(0, 70), rng.randint(60, 130)])])
        word = rng.choice(words)
        text.append(rng.choice([word, word, word.upper(), word[:-1], word.swapcase() + "1", "".join(chr(ord(c) ^ 32) for c in word)]))
    return rng.choice(["", "", "(?i)", "(?m)"]) + "|".join(ways), "".join(text)


SIMPLE_PIECES = ["a", "b", "ab", "[ab]", "é", ".", "[^a]", "(a)", "(?:ab)", "(?:a|b)", "(?:a|bb)", "(?:|a)", r"\b", r"\w", "-"]
SIMPLE_REPEATS = ["", "", "+", "*", "?", "{2}", "{1,3}", "{2,}", "+?", "*?"]


def simple_piece(rng):
    piece = rng.choice(SIMPLE_PIECES)
    repeat = "" if piece == r"\b" else rng.choice(SIMPLE_REPEATS)
    return (f"(?:{piece})" if piece == "ab" and repeat else piece) + repeat


def simple_regex(rng):
    """A pattern and a text of only a few characters. They match often, and each loop can have more than one round."""
    ways = ["".join(simple_piece(rng) for _ in range(rng.randint(1, 4))) for _ in range(rng.choice([1, 1, 1, 1, 2]))]
    flags = rng.choice(["", "", "", "", "(?i)", "(?m)", "^"])
    end = rng.choice(["", "", "", "", "$"])
    text = "".join(rng.choices(rng.choice(["ab", "ab", "abé", "ab-", "aB\n", "ab-é"]), k=rng.randint(2, 20)))
    return flags + "|".join(ways) + end, text


def regex_step(pattern, text):
    return f"find {pattern.encode().hex()} {text.encode().hex()}", regex_answer(pattern, text)


def short_regexes():
    """Every short pattern made of a few characters or pieces, every single character, and the limits."""
    for before, letters, most in [("", "a()|*?[]^\\", 4), ("a{", "0129,}?", 3), ("(?", "P<n>:i)=!", 3), ("[", "a-]^\\d:[", 4)]:
        for size in range(most + 1):
            for chars in itertools.product(letters, repeat=size):
                yield regex_step(before + "".join(chars), "a-1b")
                if before == "(?":
                    yield regex_step(before + "".join(chars) + "a)", "a-A")
    # Patterns with something that can be left out before a place such as `\b` are rare in the random ones.
    pieces = ["a", "b", "a?", "b*?", "(a|)", r"[^\n]", ".", r"\b", r"\B", "^", "$", "|"]
    text = "".join(map("".join, itertools.product("ab-\n", repeat=2)))
    for size in range(1, 4):
        for chosen in itertools.product(pieces, repeat=size):
            yield regex_step("".join(chosen), text)
            if "^" in chosen or "$" in chosen:
                yield regex_step("(?m)" + "".join(chosen), text)
    # A loop with every kind of thing before and after it.
    pieces = [piece + repeat for piece in ["a", "b", "[ab]", "é", "."] for repeat in ["", "+", "*", "{2}", "{1,3}", "+?"]]
    for size in (2, 3):
        for chosen in itertools.product(pieces if size == 2 else [*pieces[:12:2], "é", ".*"], repeat=size):
            yield regex_step("".join(chosen), "aab-abb-éab-aaéé-bba-aaaab-b")
    # A search that goes on at a later place has to try all steps again there.
    many = "".join(random.Random(1).choices("ab", k=300))
    later = [
        # The round of a step that a loop has already seen before a jump.
        (r"(?:\bab)+\b-", "abxx ab-"),
        # The best way depends on a loop that comes before a check.
        (r"(\B|.{1,}?)*", " \u0301"),
        # All characters after ASCII are the same here, but not the same as the ones before.
        (r"[\x00-\x7f]+", "aé日b"),
        (r"[^\x00-\x7f]+", "aé日b"),
        # Only `\n` ends a line.
        ("(?m)^a$", "a\va\fa\ra\na"),
        # These have more than 32 states, and the last one has thousands.
        (r"(?:a|b)*?a[ab]{6}b", many),
        (r"a[ab]{7}b", many),
        (r"b[ab]{12}aa", many),
    ]
    for pattern, text in later:
        yield regex_step(pattern, text)
    # A search looks at 64 places at once for the first three bytes. Here there are four of each, and they all differ.
    words = ["zebra", "lion", "tug", "wand"]
    for before in range(131):
        for word in words:
            yield regex_step("|".join(words), "a" * before + word)
            yield regex_step("(?i)" + "|".join(words), "a" * before + word.upper() + "a" * 70)
    for pattern, text in [(r"a?\bb", "ac b"), (r"a?\Bb", "a -cb"), (r"(?:ab|[^\n]|)a", "ab\na"), ("(?m)a?^b", "ac\nb"), (r"(?m)a?$\n", "ab\n")]:
        yield regex_step(pattern, text)
    every = "".join(map(chr, range(128))) + "é日😀"
    for c in every:
        for pattern in (c, f"\\{c}", f"[{c}]", f"[\\{c}]", f"[^{c}]", f"(?i){c}", f"(?i)[{c}-é]", f"(?i:[^{c}])", f"[!-{c}]"):
            yield regex_step(pattern, every)
        yield f"escape {c.encode().hex()} {every.encode().hex()}", regex_answer(f"\\u{{{ord(c):x}}}", every)
    yield f"escape {every.encode().hex()} {(every * 2).encode().hex()}", ["found 2", "0 137" + " -" * 11, "137 274" + " -" * 11]
    for code in ("41", "4", "4g", "e9", "ff", "{41}"):
        yield regex_step(f"\\x{code}", "Aé4")
    for code in ("{41}", "{000041}", "{0000041}", "41", "{}", "{", "{41", "{D7FF}", "{D800}", "{DFFF}", "{E000}", "{10FFFF}", "{110000}", "{FFFFFF}"):
        yield regex_step(f"\\u{code}", "A\ud7ff\ue000\U0010ffff")
    # Loops in loops that can match nothing. Go was asked for these answers.
    for pattern, text in [(r"(\W*?)*[!-é]", "日éa"), (r"(\w*?)*b", "aab"), ("((?:b?a)*?)*b", "aab"), ("((?:b?a)*?)*[ab]c", "baaac"), ("((?:a(?:b|))*?)*b", "aaab")]:
        yield regex_step(pattern, text)
    yield regex_step(r"[^\x00-\u{10FFFE}]", "a\U0010fffe\U0010ffff")
    # The first and the last character of each size in UTF-8.
    edges = "\x7f\x80\u07ff\u0800\u0fff\u1000\uffff\U00010000\U0010ffff"
    for pattern in [".", "[^a]", "[^a]+", *(rf"\u{{{ord(c):X}}}" for c in edges), *(rf"[\u{{{ord(c):X}}}-\u{{10FFFF}}]" for c in edges)]:
        yield regex_step(pattern, edges)
    for size in (99, 100, 101):
        yield regex_step("(" * size + "a" + ")" * size, "a")
        yield regex_step("(?:" * size + "a" + ")" * size, "a")
        yield regex_step("(a)" * size, "a" * size)
    for count in (999, 1000, 1001, 99999999999999999999999):
        yield regex_step(f"a{{{count}}}", "a" * 1001)
        yield regex_step(f"a{{1,{count}}}", "a" * 1001)
    for size in (9998, 9999, 10000):
        yield regex_step("a" * size, "a")
    yield regex_step("(?:(?:(?:a{100}){100}){100}){100}", "a")
    yield regex_step("(?:(?:(?:(?:){1000}){1000}){1000}){1000}", "a")


def hard_regexes():
    """Patterns and long texts that take other programs very long. Here, trying one way after the other would need
    more time than the test has."""
    many = 200_000
    rng = random.Random(1)
    letters = "".join(rng.choices("ab", k=500)) + "a" + "".join(rng.choices("ab", k=4 * many))
    for pattern, text, places in [
        ("(a+)+$", "a" * many + "!", []),
        ("(a*)*b", "a" * many, []),
        ("(a|a)*b", "a" * many, []),
        ("(?:a|a?)+?b", "a" * many, []),
        (".*.*.*.*=", "a" * many, []),
        (r"\s+$", " " * many + "a", []),
        ("(?:a?){100}a{100}", "a" * 2050, [(i, i + 200) for i in range(0, 2000, 200)]),
        ("a" * 3000, "a" * 3000, [(0, 3000)]),
        # These have to look at the whole text to know that the first match is only one character long.
        ("a[^b]*b|a", "a" * many, [(i, i + 1) for i in range(many)]),
        (r"/\*[^!]*!|[/*]", "/*" * (many // 2), [(i, i + 1) for i in range(many)]),
        (r"(?:\w+ )*!|\w+", "a " * (many // 2), [(i, i + 1) for i in range(0, many, 2)]),
        # This one is so large that there is only room for the dead ends of a part of the text.
        ("a[^b]*b|a|(?:c{100}){90}", "a" * many, [(i, i + 1) for i in range(many)]),
        # The text that is in every match is long, and almost everywhere.
        ("@" * 9990 + "#", "@" * 20 * many, []),
        ("@" * 1000 + "#", "@" * 20_000 + "#x" + "@" * 1000 + "#", [(19_000, 20_001), (20_002, 21_003)]),
        ("z" * 9990 + "a", "z" * 20 * many, []),
        ("[bc]" + "@" * 9990, "x" * 80 * many + "@" * 10 * many, []),
        # To find the end is easy. On the way back to the start, almost every character needs a new state.
        ("c[ab]{500}a[ab]*", "c" + letters, [(0, 1 + len(letters))]),
    ]:
        groups = re.compile(pattern).groups
        assert not groups or not places
        lines = [f"{start} {end}{' -' * 11}" for start, end in places]
        yield f"find {pattern.encode().hex()} {text.encode().hex()}", [f"found {len(places)}", *lines]


def slow_regexes(program):
    """Each of the hard patterns may use 3 seconds of the processor. All of them need less than one."""
    for step in hard_regexes():

        def hard_regex():
            return [step]

        problem = fuzz([program], hard_regex, write_regex, "regex.txt", 3)
        if problem:
            return f"{bytes.fromhex(step[0].split()[1])[:50]}: {problem}"
    return None


def random_regexes(rng):
    for _ in range(3000):
        pattern = random_regex(rng)
        if rng.random() < 0.15:
            pattern = damaged_regex(rng, pattern)
        yield regex_step(pattern, random_regex_text(rng))
    for _ in range(3000):
        yield regex_step(*simple_regex(rng))
    for _ in range(300):
        yield regex_step(*random_search(rng))


def unicode_regexes():
    """All characters that this version of Python knows, in the order of their numbers."""
    known = [chr(c) for c in range(sys.maxunicode + 1) if unicodedata.category(chr(c)) not in ("Cn", "Cs", "Co")]
    parts = [(is_one, "".join(part)) for is_one, part in itertools.groupby(known, is_word)]
    edges = [0, *itertools.accumulate(len(part.encode()) for _, part in parts)]
    spans = [(is_one, *place) for (is_one, _), place in zip(parts, itertools.pairwise(edges))]
    text = "".join(known).encode().hex()
    for pattern, places in [
        (r"\w+", [(start, end) for is_one, start, end in spans if is_one]),
        (r"\W+", [(start, end) for is_one, start, end in spans if not is_one]),
        # The start and the end of the text are only edges if there is a letter.
        (r"\b", [(at, at) for at in edges[1 - parts[0][0] : len(edges) - 1 + parts[-1][0]]]),
        (r"[^\n]\B", None),
    ]:
        if places is None:
            # Every character except for `\n` that isn't directly before an edge.
            at, places = 0, []
            for c, after in zip(known, [*known[1:], "\n"]):
                size = len(c.encode())
                if c != "\n" and is_word(c) == is_word(after):
                    places.append((at, at + size))
                at += size
        lines = [f"{start} {end}{' -' * 11}" for start, end in places]
        yield f"find {pattern.encode().hex()} {text}", [f"found {len(places)}", *lines]
    # Each letter, with its other cases and what is next to them.
    letters = sorted(code for code in make_unicode.same_letters() if unicodedata.category(chr(code)) != "Cn")
    for code in letters:
        near = {other + i for other in [code, *make_unicode.same_letters()[code]] for i in (-1, 0, 1)}
        near = "".join(chr(c) for c in sorted(near) if unicodedata.category(chr(c)) not in ("Cn", "Cs"))
        yield regex_step(f"(?i){chr(code)}", near)
    rng = random.Random(1)
    for _ in range(300):
        low = rng.choice(letters) - rng.randint(0, 3)
        inside = range(low, low + rng.choice([0, 1, 2, 3, 10, 100, 1000]) + 1)
        near = {other for code in inside for other in make_unicode.same_letters().get(code, [])}
        near |= {inside[0] - 1, inside[-1] + 1, *rng.choices(letters, k=20), *rng.choices(inside, k=20)}
        near = [chr(c) for c in near if unicodedata.category(chr(c)) not in ("Cn", "Cs")]
        text = "".join(rng.sample(near, min(len(near), 100)))
        yield regex_step(f"(?i)[\\u{{{inside[0]:x}}}-\\u{{{inside[-1]:x}}}]", text)


def unicode_file():
    """The tables have to be exactly what make_unicode.py writes with the same version of Unicode."""
    with open(os.path.join(HERE, "regex", "unicode.kr"), encoding="utf-8") as f:
        code = f.read()
    if f"Unicode {unicodedata.unidata_version}." in code and code != make_unicode.make():
        return "regex/unicode.kr is not what make_unicode.py writes"
    return None


def write_regex(folder, seed):
    """Writes `regex.txt`, and returns the lines that fuzz_regex.kr has to print."""
    steps = [*seed()] if callable(seed) else [*random_regexes(random.Random(seed))]
    with open(os.path.join(folder, "regex.txt"), "w") as f:
        f.writelines(line + "\n" for line, _ in steps)
    return [line for _, want in steps for line in want]


# Other versions of std/regex, with numbers that are so small that the rare cases happen all the time.
OTHER_REGEXES = {
    # The table of a search is full after a few states, there is room for the dead ends of only a few places, and only
    # the shortest matches get their groups from a trace.
    "small-regex": {"MOST_WORK": 0, "LONG_TEXT": 0, "MOST_NUMBERS": 40, "MAX_DEAD_ENDS": 4, "MOST_TRIES": 30},
    # Each search makes its own table, and it never gives up.
    "own-regex": {"MOST_WORK": 0, "LONG_TEXT": 0, "MOST_NUMBERS": 200, "MOST_RESTARTS": 1000000},
    # There are no tables at all.
    "no-table-regex": {"MOST_CLASSES": 0, "MAX_DEAD_ENDS": 4},
}


def build_other_regex(kraken, folder, name, out):
    copy = os.path.join(folder, name)
    shutil.copytree(HERE, copy)
    left = dict(OTHER_REGEXES[name])
    for path in glob.glob(os.path.join(copy, "regex", "*.kr")):
        with open(path) as f:
            code = f.read()
        for constant in list(left):
            code, count = re.subn(rf"(const {constant}: usize = )\d+", rf"\g<1>{left[constant]}", code)
            if count:
                del left[constant]
        with open(path, "w") as f:
            f.write(code)
    if left:
        return f"std/regex has changed, so this has to be changed too: {left}"
    return build(kraken, os.path.join(copy, "fuzz_regex.kr"), out, [*BASE, "-O2"])


def write_bytes(folder, seed):
    """Writes `bytes.txt`, and returns the lines that fuzz_bytes.kr has to print. Without a seed, the file
    has all short inputs."""
    rng = random.Random(seed)
    steps = list(all_bytes()) if seed is None else [s for _ in range(1000) for s in random_bytes(rng)]
    with open(os.path.join(folder, "bytes.txt"), "w") as f:
        f.writelines(line + "\n" for line, _ in steps)
    return [line for _, want in steps for line in want]


# ----------------------------------------------------------------------------------------------
# Templates and docs
# ----------------------------------------------------------------------------------------------


SUMMARY = os.path.join(HERE, "..", "docs", "SUMMARY.md")
TEMPLATE = os.path.join(HERE, "..", "site", "templates", "docs.html")
# Text from a page can't have this in it, because every `<` is escaped there.
BETWEEN = "<!--next-->"
PLACES = ["title", "section", "sidebar", "intro", "content", "toc", "previous", "next"]
# Titles in Markdown and in HTML.
TITLES = [
    ("Start", "Start"),
    ("A & B", "A &amp; B"),
    ("Lists (`[T]`)", "Lists (<code>[T]</code>)"),
    ("*Very* `a < b`", "<em>Very</em> <code>a &lt; b</code>"),
    ("{{title}}", "{{title}}"),
    ("é 🦑", "é 🦑"),
    ("Two *lines\nof* text", "Two <em>lines\nof</em> text"),
]


class Outline(html.parser.HTMLParser):
    """Finds the first <h2> that is in no other tag, and what is in each <h2> without the links. It also
    checks that each tag is closed in the right place."""

    def __init__(self, page):
        super().__init__(convert_charrefs=False)
        self.lines = [0, *itertools.accumulate(len(line) + 1 for line in page.split("\n"))]
        self.open, self.cut, self.headings, self.inside = [], len(page), [], False
        self.is_closed = True
        self.feed(page)
        self.close()
        self.is_closed = self.is_closed and not self.open

    def add(self, text):
        if self.inside:
            self.headings[-1][1] += text

    def handle_starttag(self, tag, attributes):
        if tag == "h2":
            line, column = self.getpos()
            if not self.open:
                self.cut = min(self.cut, self.lines[line - 1] + column)
            self.headings.append([dict(attributes).get("id"), ""])
            self.inside = True
        elif tag != "a":
            self.add(self.get_starttag_text())
        if tag not in ("br", "hr", "img", "input", "link", "meta"):
            self.open.append(tag)

    def handle_endtag(self, tag):
        if not self.open or self.open.pop() != tag:
            self.is_closed = False
        if tag == "h2":
            self.inside = False
        elif tag != "a":
            self.add(f"</{tag}>")

    def handle_data(self, data):
        self.add(data)

    def handle_entityref(self, name):
        self.add(f"&{name};")

    def handle_charref(self, name):
        self.add(f"&#{name};")


def filled(template, values):
    """Returns the line that fuzz_docs.kr has to print for a template."""
    out, at, found = "", 0, set()
    for place in re.finditer(r"\{\{(?:([^\n]*?)\}\})?", template):
        line = template.count("\n", 0, place.start()) + 1
        if place[1] is None:
            return "refused " + f"line {line}: there is no `}}}}` after `{{{{`".encode().hex()
        if place[1] not in values:
            return "refused " + f"line {line}: `{place[0]}` has no value".encode().hex()
        out += template[at : place.start()] + values[place[1]]
        at = place.end()
        found.add(place[1])
    missing = sorted(set(values) - found, key=str.encode)
    if missing:
        return "refused " + f"the template has no `{{{{{missing[0]}}}}}`".encode().hex()
    return "filled " + (out + template[at:]).encode().hex()


def fill_step(rng):
    names = rng.sample(["a", "b", "title", "é", "a b"], k=rng.randrange(4))
    pieces = ["{{%s}}" % name for name in names] * 3 + ["x", "\n", "é", "}}", "{ {", "{"]
    pieces += [rng.choice(["{{", "{{a}}", "{{\n}}", "{{{a}}}", "{{}}", "{{ a }}"])] * (rng.random() < 0.3)
    template = "".join(rng.choices(pieces, k=rng.randrange(12)))
    step, values = f"fill {template.encode().hex()}", {}
    for name in names:
        if " " in name:
            continue
        kind, value = rng.choice(["text", "html"]), "".join(rng.choices(["{{a}}", "<b>", "&", '"', "'", "é", "x"], k=3))
        step += f" {name} {kind} {value.encode().hex()}"
        values[name] = html.escape(value).replace("&#x27;", "&#39;") if kind == "text" else value
    return step, filled(template, values)


def random_summary(rng):
    """Returns a summary, and its pages as (name, title, group), or the message if it is refused."""
    lines, pages, group, problem = [rng.choice(["", "# Docs\n", "Some text with a [link](x.md).\n"])], [], "", None
    names = rng.sample(["a", "tour", "from-clauses", "x_1", "B2", "index", "types"], k=rng.randrange(8))
    for name in names:
        if rng.random() < 0.4:
            plain, group = rng.choice([*TITLES, ("See [`x`](a.md) & y", "See <code>x</code> &amp; y")])
            lines.append(f"\n{plain}\n---\n" if "\n" in plain else f"\n## {plain}\n")
        plain, title = rng.choice(TITLES)
        address = f"{name}.md"
        if rng.random() < 0.02:
            address = rng.choice(["../a.md", "a/b.md", "https://a.example/b.md", "a.txt", "a", ".md", "a.b.md", "é.md", "%41.md"])
            problem = problem or f"`{address}` isn't the name of a page, such as `getting-started.md`"
        elif pages and rng.random() < 0.02:
            address = f"{pages[0][0]}.md"
            problem = problem or f"`{address}` is there twice"
        after = rng.choice(["", " — [more](other.md) & text", " `x`"])
        tip = rng.choice(["", "", ' "tip"', ' "a\nb"', " '\">\n<b>'"])
        lines.append(f"- [{plain}]({address}{tip}){after}" + rng.choice(["", "", "\n", "\n- Not a [page](no.md)"]))
        pages.append((name, title, group))
    return "\n".join(lines) + "\n", pages, problem


def random_page(rng):
    """Random Markdown with more headings and links to other pages."""
    text = random_markdown(rng)[0]
    more = ["\n\n## One\n\n", "\n\n> ## In a quote\n\n", "\n\n- a\n\n  ## In a list\n\n", "\n\nTwo\nlines\n---\n\n"]
    more += ["\n\n## `a < b` & [tour](tour.md)\n\n", "\n\n1. ## In numbers\n2. b\n\n", "\n\n5. a\n\n\n\n## After\n\n"]
    more += [f" [x]({address}) " for address in ("tour.md", "tour.md#a-b", "./a.md", "b/../a.md", "../a.md", "no.md", "#x", "a.md.md", "a", "/a.md", "https://a.example/a.md", "a.md?b", "")]
    return "".join(rng.choices([text, *more], k=rng.randrange(6)))


def expected_page(pages, name, plain):
    """Returns what has to be in each place, from the HTML that `markdown.render` made of the page."""
    outline = Outline(plain)
    names = [page[0] for page in pages]
    i = names.index(name)

    def new_link(match):
        page, sign, place = match[1].partition("#")
        page = posixpath.normpath(page) if page else ""
        known = page.endswith(".md") and page[:-3] in names
        return f'<a href="{page[:-3]}.html{sign}{place}"' if known else match[0]

    def turn(k, rel, label):
        return f'<a href="{names[k]}.html" rel="{rel}"><span>{label}</span>{pages[k][1]}</a>' if 0 <= k < len(names) else ""

    sidebar = ""
    for group, some in itertools.groupby(pages, lambda page: page[2]):
        sidebar += f"<h2>{group}</h2>\n<ul>\n" if group else "<ul>\n"
        for page, title, _ in some:
            here = ' aria-current="page"' if page == name else ""
            sidebar += f'<li><a href="{page}.html"{here}>{title}</a></li>\n'
        sidebar += "</ul>\n"
    toc = [f'<a href="#{slug}">{title}</a></li>\n' for slug, title in outline.headings]
    parts = [re.sub(r'<a href="([^"]*)"', new_link, part) for part in (plain[: outline.cut], plain[outline.cut :])]
    return [
        re.sub(r"<[^>]*>", "", pages[i][1]),
        pages[i][2],
        sidebar,
        *parts,
        "".join(("<li>" if k else '<li class="on">') + item for k, item in enumerate(toc)),
        turn(i - 1, "prev", "Previous"),
        turn(i + 1, "next", "Next"),
    ]


def page_problem(pages, name, line):
    kind, *made = line.split(" ")
    if kind != "page":
        return line
    page, plain = (bytes.fromhex(x).decode() for x in made)
    got, want = page.split(BETWEEN), expected_page(pages, name, plain)
    for place, a, b in zip(PLACES, want, got):
        if a != b:
            return f"{place} is {b!r}, not {a!r}"
        if not Outline(b).is_closed:
            return f"{place} has a tag that isn't closed: {b!r}"
    return None if len(got) == len(PLACES) else f"{len(got)} places"


def docs_steps(rng):
    """Steps with a function that returns what is wrong with the line for it."""
    for _ in range(300):
        step, want = fill_step(rng)
        yield step, lambda line, want=want: None if line == want else f"not {want}"
        summary, pages, problem = random_summary(rng)
        want = "pages" + "".join(f" {n}.md {n}.html {t.encode().hex()} {g.encode().hex()}" for n, t, g in pages)
        if problem:
            want = f"refused {problem.encode().hex()}"
        yield f"pages {summary.encode().hex()}", lambda line, want=want: None if line == want else f"not {want}"
        template = BETWEEN.join("{{%s}}" % place for place in PLACES).encode().hex()
        if problem or not pages:
            yield f"page {summary.encode().hex()} a.html {b'a'.hex()} {template}", lambda line, want=want: (
                None if line == (want if want[0] == "r" else "no page") else "not refused"
            )
            continue
        name = rng.choice(pages)[0]
        step = f"page {summary.encode().hex()} {name}.html {random_page(rng).encode().hex()} {template}"
        yield step, lambda line, pages=pages, name=name: page_problem(pages, name, line)


def write_docs(folder, seed):
    steps = list(docs_steps(random.Random(seed)))
    with open(os.path.join(folder, "docs.txt"), "w") as f:
        f.writelines(step + "\n" for step, _ in steps)
    return steps


def random_docs(programs, seed):
    with tempfile.TemporaryDirectory() as folder:
        steps = write_docs(folder, seed)
        for program in programs:
            code, out, err = run([program], cwd=folder)
            lines = out.split("\n")[:-1]
            for (step, check), line in zip(steps, lines):
                problem = check(line)
                if problem:
                    return f"{os.path.basename(program)}: {step} gave {line}: {problem}"
            if code != 0 or len(lines) != len(steps):
                return f"{os.path.basename(program)}: exit {code}, {len(lines)} of {len(steps)} lines\n{err[:2000]}"
    return None


def real_docs(program):
    """Makes each page in the folder `docs`, and follows all links between them."""
    files = {name: open(os.path.join(os.path.dirname(SUMMARY), name)).read() for name in os.listdir(os.path.dirname(SUMMARY)) if name.endswith(".md")}
    summary, template = files.pop("SUMMARY.md").encode().hex(), open(TEMPLATE).read().encode().hex()
    with tempfile.TemporaryDirectory() as folder:
        with open(os.path.join(folder, "docs.txt"), "w") as f:
            f.write(f"pages {summary}\n")
            for name, text in files.items():
                github = b"https://a.example/kraken".hex()
                f.write(f"page {summary} {name[:-3]}.html {text.encode().hex()} {template} github text {github}\n")
        code, out, err = run([program], cwd=folder)
    first, *lines = out.split("\n")[:-1]
    listed = first.split(" ")[1::4]
    if code != 0 or sorted(listed) != sorted(files):
        return f"exit {code}, the summary has {listed}, and the folder has {sorted(files)}\n{err[:2000]}"
    pages, problems = {}, []
    for name, line in zip(files, lines):
        if not line.startswith("page "):
            return f"{name}: {line}"
        pages[f"{name[:-3]}.html"] = bytes.fromhex(line.split(" ")[1]).decode()
    ids = {name: re.findall(r' id="([^"]*)"', page) for name, page in pages.items()}
    for name, page in pages.items():
        if len(set(ids[name])) != len(ids[name]):
            problems.append(f"{name} has an id twice")
        if not Outline(page).is_closed:
            problems.append(f"{name} has a tag that isn't closed")
        body = page[page.index('<div class="cols">') : page.index('<footer')]
        for address in re.findall(r'<a href="([^"]*)"', body):
            other, _, place = address.partition("#")
            other = other or name
            if re.match(r"https?:|\.\./", other):
                continue
            if other not in pages or (place and place not in ids[other]):
                problems.append(f"{name} has a link to {address}, which isn't there")
    return "\n".join(problems) or None


# ----------------------------------------------------------------------------------------------
# TOML
# ----------------------------------------------------------------------------------------------


BARE = re.compile(r"[A-Za-z0-9_-]+")
# Python can't hold these, so test_toml.kr has them: the second 60, the year 0 and very small parts of a second.
ONLY_KRAKEN = re.compile(r":\d\d:60|(?<!\d)0000-|\.\d{7}")
# These are the comments, texts, brackets and other parts of a file that is right.
TOML_TOKEN = re.compile(
    r"#[^\n]*"
    r'|"""(?:\\.|[^\\])*?"{3,5}|"(?:\\.|[^"\\])*"'
    r"|'''.*?'{3,5}|'[^']*'"
    r"|[\[\]{},\n]"
    r"""|[^#"'\[\]{},\n]+""",
    re.S,
)
NO_SECONDS = re.compile(r"(?<![-+:\d])\d\d:\d\d(?!:)")
# All of these are about the same few tables, so they often can't be together. The first ones are tried in
# groups of four, and all of them in groups of three.
STATEMENTS = [
    *("[a]", "[a.b]", "[a.b.c]", "[[a]]", "[[a.b]]", "a = {}", "b = 1", "b.c = 1", "b.d = 1", "a.b.c = 1", "a.b.d = 1"),
    *("[b]", "[[a.b.c]]", "a = 1", "a.b = 1", "a = []", "a = [{}]", "b = {c = 1}", "b = {c.d = 1, c.e = 2}", "a.b = {}", "c.d = 1"),
]
TOML_FILE = """# é
title = "a\\tb\\u00e9" # c
[owner.'x y']
at = 1979-05-27 07:32:00.5-08:00
n = [ 1_0, -0x1f, +1.5e-3, inf,
  'q', ] # d
s = \"\"\"
a \\
  b""\"\"\"
t = '''\r
c'd'''
[[p]]
"k" . b = { x = true, y.z = {} }
d = 07:32:00
"""
TOML_VALUES = [
    *("0", "-0", "+7", "1_000", "9223372036854775807", "-9223372036854775808", "9223372036854775808", "0x7fffffffffffffff", "0x8000000000000000"),
    *("0xDEAD_beef", "0o755", "0b1_0", "0x", "0b2", "0o8", "01", "1__0", "_1", "1_", "+0x1", "0.0", "-0.0", "1.5", "1e5", "1E+05", "6.626e-34"),
    *("1.", ".5", "1.e5", "1e", "1e999", "-1e999", "1e-400", "1_0.0_1", "1._5", "inf", "+inf", "-inf", "nan", "-nan", "+nan", "infinity"),
    *("true", "false", "True", "truee", "1979-05-27", "1979-05-27T07:32:00Z", "1979-05-27 07:32:00.25+01:30", "1979-05-27t07:32:00z", "07:32:00"),
    *("23:59:59.999999", "24:00:00", "07:60:00", "07:32", "1979-02-29", "2000-02-29", "1900-02-29", "1979-13-01", "1979-05-32", "1979-05-27T"),
    *("1979-05-27T07:32:00-23:59", "1979-05-27T07:32:00+24:00", "1979-05-27T07:32:00.Z", "07:32:00Z", "1979-05-27 ", "[]", "{}", '""', "''"),
    *("1979-05_27", "1979-05:27", "1979:05-27", "07:32_00", "07:32.00", "07-32:00", "1979-05-27T07:32:00+01:60", "1979-05-27T07:32:00+01:000"),
    *("1979-05-27T07:32:00+0100", "1979-05-27T07:32:00+01", "1979-05-27T07:32:00Z0", "1979-05-27T07:32:00-", "1979-05-27T07", "+1979-05-27"),
    *("[1, 2,]", "[,]", "[1,,2]", "[1 2]", "{a = 1,}", "{a = 1 b = 2}", "{a = 1, a = 2}", "{a = [\n1\n]}", "{\na = 1}", "[{a = 1}, {}]"),
    *('"\\u00e9\\U0001F600"', '"\\ud800"', '"\\U00110000"', '"\\x41"', '"\\e"', '"\\"', '"""a\\\n\n  b"""', '"""\\  x"""', '"""""a"""""', '"""a""""""'),
    *("'''a''b'''", "'''''''", "'a\\'", "'''\n\na'''", '"a\nb"', '"\x7f"', "'\t'", "'\x00'", '"""a\rb"""', '"""a\r\nb"""', "é", "", "1 # é", "1 # \x01"),
]
TOML_WORDS = ["", "a", "b c", "é", "\U0001f419", '"', "'", "\\", "\n", "\r", "\t", "\0", "\x1f", "\x7f", "#", "'''", '"""', "a\nb\n", "x" * 90, "-", "1"]
TOML_CHARACTERS = [
    *("a", "0", "1", "_", "-", "+", ".", ",", "=", "#", '"', "'", "\\", "[", "]", "{", "}", " ", "\t", "\n", "\r", "\r\n", ":"),
    *("\0", "\x7f", "é", "u", "e", "T", '"""', "'''", "[[", "]]", "true", "\ufeff"),
]


def date_text(value):
    """Writes a date, a time or both as Kraken does."""
    text = ""
    if isinstance(value, datetime.date):
        text = f"{value.year:04}-{value.month:02}-{value.day:02}"
        if not isinstance(value, datetime.datetime):
            return text
        text += "T"
    text += f"{value.hour:02}:{value.minute:02}:{value.second:02}"
    if value.microsecond:
        text += f".{value.microsecond:06}".rstrip("0")
    offset = value.utcoffset()
    if offset is not None:
        minutes = int(offset.total_seconds() // 60)
        text += f"{'-' if minutes < 0 else '+'}{abs(minutes) // 60:02}:{abs(minutes) % 60:02}" if minutes else "Z"
    return text


def float_text(value):
    return str(value) if math.isinf(value) or math.isnan(value) else kraken_float(value)


def toml_dump(value):
    """Writes a value with its kind, as fuzz_toml.kr does."""
    if isinstance(value, bool):
        return "yes" if value else "no"
    if isinstance(value, int):
        return f"i{value}"
    if isinstance(value, float):
        return f"f{float_text(value)}"
    if isinstance(value, str):
        return f"s{value.encode().hex()}"
    if isinstance(value, list):
        return f"[{''.join(toml_dump(item) + ',' for item in value)}]"
    if isinstance(value, dict):
        return f"{{{''.join(f'{name.encode().hex()}={toml_dump(item)},' for name, item in value.items())}}}"
    return f"d{date_text(value)}"


def toml_string(text):
    short = {"\\": "\\\\", '"': '\\"', "\n": "\\n", "\r": "\\r", "\t": "\\t", "\b": "\\b", "\f": "\\f"}
    inside = "".join(short.get(c) or (f"\\u{ord(c):04x}" if c < " " or c == "\x7f" else c) for c in text)
    return f'"{inside}"'


def toml_key(name):
    return name if BARE.fullmatch(name) else toml_string(name)


def toml_value(value):
    if isinstance(value, float):
        text = float_text(value)
        return text if re.search("[.en]", text) else f"{text}.0"
    if isinstance(value, str):
        return toml_string(value)
    if isinstance(value, list):
        return f"[{', '.join(map(toml_value, value))}]"
    if isinstance(value, dict):
        inside = ", ".join(f"{toml_key(name)} = {toml_value(item)}" for name, item in value.items())
        return f"{{ {inside} }}" if inside else "{}"
    return str(value).lower() if isinstance(value, int) else date_text(value)


def toml_file(table, path="", around=None):
    """The parts of a file that `Table.to_text` has to write."""
    tables = {n: v for n, v in table.items() if isinstance(v, dict) or (isinstance(v, list) and v and all(isinstance(i, dict) for i in v))}
    lines = []
    for name, value in table.items():
        if name in tables:
            continue
        text = toml_value(value)
        if isinstance(value, list) and len(text) > 80 and value:
            text = "[\n" + "".join(f"    {toml_value(item)},\n" for item in value) + "]"
        lines.append(f"{toml_key(name)} = {text}\n")
    is_item = isinstance(around, list)
    if path and (lines or is_item or not table):
        lines.insert(0, f"[[{path}]]\n" if is_item else f"[{path}]\n")
    parts = ["".join(lines)] if lines else []
    for name, value in tables.items():
        inside = f"{path}.{toml_key(name)}" if path else toml_key(name)
        for item in value if isinstance(value, list) else [value]:
            parts += toml_file(item, inside, value)
    return parts


def toml_levels(value):
    if isinstance(value, (dict, list)):
        return 1 + max(map(toml_levels, value.values() if isinstance(value, dict) else value), default=0)
    return 0


def is_newer_toml(text):
    """Whether a file that `tomllib` accepts needs TOML 1.1, which Python has since version 3.15.

    New in 1.1 are the escapes `\\e` and `\\x41`, times without seconds, and line ends and a last comma in `{}`.
    """
    open_brackets, last = [], ""
    for token in TOML_TOKEN.findall(text):
        if token.startswith('"'):
            if any(c in "ex" for c in re.findall(r"\\(.)", token, re.S)):
                return True
        elif token in ("[", "{"):
            open_brackets.append(token)
        elif token in ("]", "}"):
            if token == "}" and last == ",":
                return True
            open_brackets.pop()
        elif token == "\n" and open_brackets[-1:] == ["{"]:
            return True
        elif not token.startswith(("#", "'")) and NO_SECONDS.search(token):
            return True
        if not token.isspace():
            last = token
    return False


def read_toml(text):
    """Returns what is in a TOML 1.0 file, or None if it has to be refused."""

    def small_float(digits):
        value = float(digits)
        if math.isinf(value) and "inf" not in digits:
            raise ValueError("too large")
        return value

    def fits_in_int(value):
        if isinstance(value, (dict, list)):
            return all(map(fits_in_int, value.values() if isinstance(value, dict) else value))
        return not isinstance(value, int) or -(1 << 63) <= value < 1 << 63

    try:
        table = tomllib.loads(text, parse_float=small_float)
        fits = fits_in_int(table) and toml_levels(table) <= MOST_LEVELS + 1
        return table if fits and not is_newer_toml(text) else None
    except (ValueError, RecursionError):
        return None


def in_any_order(value):
    if isinstance(value, dict):
        return {name: in_any_order(value[name]) for name in sorted(value)}
    return [in_any_order(item) for item in value] if isinstance(value, list) else value


def toml_answers(program, texts):
    """Returns the lines that fuzz_toml.kr prints for each text."""
    with tempfile.TemporaryDirectory() as folder:
        with open(os.path.join(folder, "texts.txt"), "wb") as f:
            f.writelines(b"%d\n%s\n" % (len(text.encode()), text.encode()) for text in texts)
        code, out, err = run([program], cwd=folder)
    answers = []
    for line in out.split("\n")[:-1]:
        if line.startswith(("values ", "error ")):
            answers.append([])
        answers[-1].append(line)
    if code != 0 or len(answers) != len(texts):
        raise ValueError(f"exit {code}, {len(answers)} of {len(texts)} answers\n{err[:2000]}")
    return answers


def toml_problem(text, lines):
    """Says what is wrong with the answer to a text."""
    table = read_toml(text)
    if table is None or lines[0].startswith("error "):
        same = table is None and lines[0].startswith("error ") and len(lines) == 1
        return None if same else f"got {lines[0][:500]}, but Python reads {table}"
    if lines[0] != f"values {toml_dump(table)}":
        return f"got {lines[0][:900]}\nexpected {toml_dump(table)[:900]}"
    written = "\n".join(toml_file(table))
    if lines[1] != f"text {written.encode().hex()}":
        return f"wrote {bytes.fromhex(lines[1][5:]).decode()[:900]}\nexpected {written[:900]}"
    if toml_dump(in_any_order(read_toml(written))) != toml_dump(in_any_order(table)):
        return f"this has other values: {written[:900]}"
    # One more level doesn't fit if there are as many as possible.
    too_deep = toml_levels(table) == MOST_LEVELS + 1 and lines[2:] == [lines[2]] and "more than 128" in lines[2]
    return None if len(lines) == 2 or too_deep else f"more lines: {lines[2:]}"


def error_place(text, line):
    """Returns how many characters are before an error."""
    _, row, column, _ = line.split(" ", 3)
    return sum(len(part) + 1 for part in text.split("\n")[: int(row) - 1]) + int(column) - 1


def check_toml(programs, texts):
    texts = [text for text in texts if not ONLY_KRAKEN.search(text)]
    for program in programs:
        answers = toml_answers(program, texts)
        starts = []
        for text, lines in zip(texts, answers):
            problem = toml_problem(text, lines)
            if problem:
                return f"{os.path.basename(program)}: {text[:900]!r}: {problem}"
            if lines[0].startswith("error "):
                starts.append((text, lines[0], error_place(text, lines[0])))
        # Everything before an error is right. So without the rest, there is no error, or it is at the end.
        for (text, line, place), again in zip(starts, toml_answers(program, [t[:p] for t, _, p in starts])):
            if place > len(text) or (again[0].startswith("error ") and error_place(text[:place], again[0]) < place):
                return f"{os.path.basename(program)}: {text[:900]!r} has {line}, but {text[:place][-300:]!r} has {again[0]}"
    return None


def random_toml_word(rng):
    return rng.choice(TOML_WORDS) + rng.choice(["", rng.choice(TOML_WORDS)])


def random_toml_string(rng, text):
    """Writes a text in one of the four ways."""
    ways = [toml_string(text)]
    if not re.search(r"[\x00-\x08\x0a-\x1f\x7f']", text):
        ways.append(f"'{text}'")
    if not re.search(r"[\x00-\x08\x0b-\x1f\x7f]|'''|'$", text):
        ways.append(f"'''\n{text}'''")
    ways.append('"""' + rng.choice(["", "\n", "\\\n  \n\t"]) + toml_string(text)[1:-1].replace("\\n", "\n") + '"""')
    return rng.choice(ways if not text.startswith((" ", "\n", "\t")) else ways[:1])


def random_toml_key(rng):
    parts = [rng.choice(["a", "b", "c", "a", "b", random_toml_word(rng)]) for _ in range(rng.choice([1, 1, 1, 2, 3]))]
    quoted = [p if BARE.fullmatch(p) and rng.random() < 0.8 else rng.choice([toml_string(p), toml_string(p), f"'{p}'"]) for p in parts]
    return rng.choice([".", ".", " . ", "\t."]).join(quoted)


def random_toml_value(rng, level=0):
    kind = rng.randrange(12 if level < 3 else 9)
    if kind == 0:
        return str(rng.choice([1, -1]) * rng.randrange(1 << rng.choice([3, 30, 63, 64])))
    if kind == 1:
        return rng.choice([hex, oct, bin])(rng.randrange(1 << rng.choice([3, 30, 63, 64])))
    if kind == 2:
        return rng.choice([repr(rng.uniform(-10, 10) * 10.0 ** rng.randrange(-30, 30)), f"{rng.randrange(99)}.{rng.randrange(99)}"])
    if kind == 3:
        fraction = rng.choice(["", f".{rng.randrange(1000000):06}", f".{rng.randrange(10)}"])
        day = f"{rng.randrange(1, 10000):04}-{rng.randrange(1, 13):02}-{rng.randrange(1, 32):02}"
        time_of_day = f"{rng.randrange(24):02}:{rng.randrange(60):02}:{rng.randrange(60):02}{fraction}"
        offset = rng.choice(["", "Z", f"+{rng.randrange(25):02}:{rng.randrange(60):02}", "-08:00"])
        return rng.choice([day, time_of_day, f"{day}{rng.choice('Tt ')}{time_of_day}{offset}"])
    if kind <= 5:
        return rng.choice([value for value in TOML_VALUES])
    if kind <= 8:
        return random_toml_string(rng, random_toml_word(rng))
    space = lambda: rng.choice(["", " ", "\t"])
    if kind <= 10:
        line = lambda: rng.choice(["", " ", "\n", "\r\n  ", " # ] é\n"])
        items = [line() + random_toml_value(rng, level + 1) + line() for _ in range(rng.randrange(5))]
        return f"[{','.join(items)}{',' if items and rng.random() < 0.3 else ''}{line()}]"
    items = [f"{space()}{random_toml_key(rng)}{space()}={space()}{random_toml_value(rng, level + 1)}{space()}" for _ in range(rng.randrange(4))]
    return f"{{{','.join(items)}}}"


def random_toml(rng):
    lines = []
    for _ in range(rng.randrange(1, 9)):
        kind = rng.randrange(8)
        if kind == 0:
            line = rng.choice(["", "  ", "# é", "#", "\t# = ["])
        elif kind <= 2:
            line = f"[{random_toml_key(rng)}]"
        elif kind == 3:
            line = f"[[{random_toml_key(rng)}]]"
        else:
            line = f"{random_toml_key(rng)} = {random_toml_value(rng)}"
        lines.append(line + rng.choice(["", "", "", " ", " # x"]))
    text = rng.choice(["\n", "\n", "\r\n"]).join([*lines, ""])
    for _ in range(rng.choice([0, 0, 0, 1, 2])):
        i = rng.randrange(len(text) + 1)
        text = text[:i] + rng.choice(["", *TOML_CHARACTERS]) + text[i + rng.randrange(3) :]
    return text


def toml_texts(seed):
    if seed is not None:
        rng = random.Random(seed)
        return [random_toml(rng) for _ in range(3000)]
    texts = [f"x = {value}{end}" for value in TOML_VALUES for end in ["", "\n", " ]", "\r"]]
    texts += [f"{key} = 1" for key in [*TOML_VALUES, "a.b", "a..b", ".a", "a.", "a b", "a . 'b'.\"c\"", "\u00a0a"]]
    texts += [f"[{key}]" for key in [*TOML_VALUES, "a.b", "a..b", " a ", "[a] ", "[a", "[a]]", "[a] ]"]]
    days = itertools.product([1900, 2000, 2023, 2024], range(14), [0, 1, 28, 29, 30, 31, 32])
    texts += [f"x = {year}-{month:02}-{day:02}" for year, month, day in days]
    # Each character of a date in each place.
    for date in ["1979-05-27T07:32:00Z", "1979-05-27 07:32:00.5+01:30", "1979-05-27t07:32:00-01:30", "1979-05-27", "07:32:00.25"]:
        for i in range(len(date) + 1):
            texts.append(f"x = {date[:i]}{date[i + 1 :]}")
            for c in "012369Zz+-:.Tt_ ,#":
                texts += [f"x = {date[:i]}{c}{date[i:]}", f"x = {date[:i]}{c}{date[i + 1 :]}"]
    # Arrays that are almost too long for one line.
    texts += [f"x = ['{c * length}', 1]" for c in ["a", "é"] for length in range(65, 85)]
    for i in range(len(TOML_FILE) + 1):
        for c in TOML_CHARACTERS:
            texts += [TOML_FILE[:i] + c + TOML_FILE[i:], TOML_FILE[:i] + c + TOML_FILE[i + 1 :]]
        texts += [TOML_FILE[:i], TOML_FILE[i:]]
    # `parse` looks for a name one by one, and in a map if the table has more than 16.
    more = ["k0 = 1", "k{last} = 1", "k15 = 1", "k16 = 1", "[k{last}]", "k{n}.a = 1\nk{n}.b = 2\nk{n}.a = 3", "k{n}.a = 1\nk0.b = 2"]
    more += ["", "[k{n}]\n[k{n}.a]\n[k{n}]", "[[k{n}]]\na = 1\n[[k{n}]]\na = 1\n[k{n}.b]", "[k{n}.a]\n[k{n}.b]\n[k{n}]\n[k{n}.a]", "k{n} = 1\nk{n} = 2"]
    for n in range(14, 20):
        names = "\n".join(f"k{i} = {i}" for i in range(n))
        for end in more:
            text = f"{names}\n{end.format(n=n, last=n - 1)}"
            texts += [text, f"[t]\n{names}" if not end else f"x = {{{names.replace(chr(10), ', ')}}}\n{text}"]
    for depth in [126, 127, 128, 129, 1000]:
        dots = ".".join("a" * depth)
        texts += [f"x = {'[' * depth}{']' * depth}", f"[{dots}]", f"[[{dots}]]", f"{dots} = 1", f"{dots}.a = 1", f"{dots} = []"]
        texts += [f"x = {'{a=' * depth}1{'}' * depth}", f"[a.a]\nx = {'[' * (depth - 2)}{']' * (depth - 2)}", f"x = [[{{ {dots} = 1 }}]]"]
    return texts


def random_toml_files(programs, seed):
    return check_toml(programs, toml_texts(seed))


def toml_tables(programs, part, parts):
    files = [lines for count in range(1, 4) for lines in itertools.product(STATEMENTS, repeat=count)]
    files += itertools.product(STATEMENTS[:11], repeat=4)
    return check_toml(programs, ["\n".join(lines) for lines in files[part::parts]])


def write_toml(folder, seed):
    with open(os.path.join(folder, "texts.txt"), "wb") as f:
        f.writelines(b"%d\n%s\n" % (len(text.encode()), text.encode()) for text in toml_texts(seed))


# ----------------------------------------------------------------------------------------------
# The website
# ----------------------------------------------------------------------------------------------


ROOT = os.path.join(HERE, "..")
GITHUB = "https://a.example/kraken?a=1&b=\"2\""
VISITOR = "203.0.113.7"
STATIC = ["css", "js", "fonts", "img", "examples"]
# What `trim` removes. Python's `strip()` also takes U+001C to U+001F.
SPACES = "\t\n\v\f\r \x85\xa0\u1680" + "".join(map(chr, range(0x2000, 0x200B))) + "\u2028\u2029\u202f\u205f\u3000"
SAFETY = [
    (
        "content-security-policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; "
        "font-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
    ),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "same-origin"),
]
KINDS_OF_FILES = {
    "css": "text/css; charset=utf-8",
    "html": "text/html; charset=utf-8",
    "js": "text/javascript; charset=utf-8",
    "json": "application/json",
    "kr": "text/plain; charset=utf-8",
    "svg": "image/svg+xml",
    "txt": "text/plain; charset=utf-8",
    "woff2": "font/woff2",
}
REASONS = {
    200: "OK",
    201: "Created",
    302: "Found",
    304: "Not Modified",
    400: "Bad Request",
    404: "Not Found",
    405: "Method Not Allowed",
    413: "Content Too Large",
    415: "Unsupported Media Type",
    429: "Too Many Requests",
    500: "Internal Server Error",
    503: "Service Unavailable",
}
HELP = {
    400: "The search is too long, or its address is wrong.",
    404: "This page doesn't exist.",
    429: "That was a lot at once. Try again in a while.",
    503: "Too busy right now. Try again in a moment.",
}
TROUBLE = {"too many": 429, "busy": 503, "broken": 500}
# No answer can ever have this in it. It is in all files that aren't for visitors.
SECRET = "SECRET"
SMALL_SITE = {
    "site/index.html": '<!doctype html>\n<a href="{{github}}">code</a> <a href="{{github}}">é</a>\n',
    "site/playground.html": '<!doctype html>\n<a href="{{github}}">code</a>\n',
    "site/templates/docs.html": "\n".join(f"<div>{{{{{name}}}}}</div>" for name in [*PLACES, "github"]),
    "site/css/site.css": "body { color: red }\n",
    "site/css/deep/er.css": "a {}\n",
    "site/js/site.js": "// é\n",
    "site/js/empty.js": "",
    "site/fonts/a.woff2": bytes(range(256)),
    "site/fonts/OFL.txt": "free\n",
    "site/img/a.svg": "<svg/>",
    "site/img/no-type": "\0\1",
    "site/examples/moved.kr": "fn main() {}\n",
    "docs/SUMMARY.md": "# Summary\n\n- [Getting <started>](getting-started.md)\n- [Tour](tour.md)\n",
    "docs/getting-started.md": "# Getting started\n\nHello.\n\n## One\n\n[Next](tour.md#a)\n",
    "docs/tour.md": "# Tour\n\nHello.\n\n## A\n\n<script>no</script>\n",
    "docs/hidden.md": SECRET,
    "docs/hidden.html": SECRET,
    "site/README.md": SECRET,
    "site/secret.txt": SECRET,
    "site/docs/tour.html": SECRET,
    "site/css/.hidden": SECRET,
    "site/css/.git/config": SECRET,
    "site/csss/a.css": SECRET,
    "secret.txt": SECRET,
    "/secret.txt": SECRET,
}
SMALL_SITE = {name: text if isinstance(text, bytes) else text.encode() for name, text in SMALL_SITE.items()}


def tag_of(content):
    return f'"{hashlib.sha256(content).hexdigest()}"'


def docs_pages(program, files):
    """Makes the pages of the docs with fuzz_docs.kr, by their address."""
    summary, template = files["docs/SUMMARY.md"], files["site/templates/docs.html"].hex()
    names = re.findall(r"\]\(([a-z-]+)\.md\)", summary.decode())
    with tempfile.TemporaryDirectory() as folder:
        with open(os.path.join(folder, "docs.txt"), "w") as f:
            for name in names:
                text = files[f"docs/{name}.md"].hex()
                f.write(f"page {summary.hex()} {name}.html {text} {template} github text {GITHUB.encode().hex()}\n")
        lines = run([program], cwd=folder)[1].split("\n")
    return {f"{name}.html": bytes.fromhex(line.split(" ")[1]) for name, line in zip(names, lines)}


class WebsiteInPython:
    """Works out what the website has to answer, and what it can ask the functions around it."""

    def __init__(self, files, pages):
        self.files, self.now, self.snippets, self.calls = files, 1000, [], []
        self.pages = {f"docs/{name}": page for name, page in pages.items()}
        self.first = next(iter(pages))
        for name in ["index.html", "playground.html"]:
            github = html.escape(GITHUB, quote=True).encode()
            self.pages[name] = files[f"site/{name}"].replace(b"{{github}}", github)

    def connection(self, data):
        """Returns the answers to the bytes of a connection, as status, headers and body."""
        lines, answers = HttpReader(data, LIMITS).answers(), []
        self.calls = []
        for line in lines:
            kind, *rest = line.split(" ")
            if kind == "request":
                method, _, path, query, keep, *body = rest
                path, query = bytes.fromhex(path), bytes.fromhex(query)
                answers.append([method, path, query, keep == "true", bytes.fromhex("".join(body)), []])
            elif kind == "header":
                answers[-1][5].append((rest[0], bytes.fromhex("".join(rest[1:]))))
        out = []
        for method, path, query, keep, body, headers in answers:
            status, more, content = self.answer(method, path, query, headers, body)
            more = [*more, *SAFETY, ("connection", "keep-alive" if keep else "close")]
            if status != 304:
                more.append(("content-length", str(len(content))))
            out.append((status, sorted(more), b"" if method == "HEAD" else content))
        if lines[-1].startswith("refused "):
            out.append((int(lines[-1].split(" ")[1]), None, None))
        return out

    def answer(self, method, path, query, headers, body):
        self.path, self.query, self.headers, self.body = path.decode(), query, headers, body
        parts = [decoded(part) for part in path.split(b"/")]
        self.decoded_path = "/".join(part or "" for part in parts)
        if None in parts:
            return self.error(404)
        needed, act = self.place("/".join(parts[1:]) if parts[0] == "" else None, parts)
        if act is None:
            return self.error(404)
        if method != needed and (method, needed) != ("HEAD", "GET"):
            status, more, content = self.error(405)
            return status, [*more, ("allow", "GET, HEAD" if needed == "GET" else needed)], content
        return act()

    def place(self, address, parts):
        api = {"run": self.run, "fmt": self.format, "share": self.save}
        if len(parts) == 2 and address in ("", "index.html"):
            return "GET", lambda: self.page("index.html")
        if len(parts) == 2 and address in ("playground", "playground.html"):
            return "GET", lambda: self.page("playground.html")
        if parts == ["", "playground", ""]:
            return "GET", lambda: self.redirect("../playground")
        if parts == ["", "docs"]:
            return "GET", lambda: self.redirect(f"docs/{self.first}")
        if parts == ["", "docs", ""]:
            return "GET", lambda: self.redirect(self.first)
        if len(parts) == 3 and parts[1] == "docs":
            return "GET", lambda: self.doc(parts[2])
        if len(parts) >= 3 and parts[1] in STATIC:
            return "GET", lambda: self.file(parts[1], "/".join(parts[2:]))
        if len(parts) == 3 and parts[1] == "api" and parts[2] in api:
            return "POST", api[parts[2]]
        if len(parts) == 4 and parts[1:3] == ["api", "share"] and parts[3]:
            return "GET", lambda: self.load(parts[3])
        if parts == ["", "search"]:
            return "GET", self.search
        return None, None

    # Answers

    def html(self, status, to_top, title, body, words=""):
        page = f"""<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title} · Kraken</title>
  <link rel="icon" href="{to_top}img/mark.svg" type="image/svg+xml">
  <script src="{to_top}js/theme.js"></script>
  <link rel="stylesheet" href="{to_top}css/site.css">
  <link rel="stylesheet" href="{to_top}css/docs.css">
  <script src="{to_top}js/site.js" defer></script>
</head>
<body class="docs">
<header class="top"><div class="in">
  <a class="logo" href="{to_top}index.html"><img src="{to_top}img/logo.svg" width="186" height="40" alt="Kraken"></a>
  <div class="tools">
    <button class="find-btn" type="button" data-opens aria-label="Search the docs" aria-expanded="false" aria-controls="find"></button>
    <form class="find" id="find" action="{to_top}search" method="get" role="search">
      <input type="search" name="q" value="{words}" maxlength="200" placeholder="Search the docs" aria-label="Search the docs" autocomplete="off">
    </form>
  </div>
</div></header>
<main class="page"><div class="body start">
{body}</div></main>
</body>
</html>
"""
        return status, [("content-type", KINDS_OF_FILES["html"]), ("cache-control", "no-store")], page.encode()

    def json(self, status, *members):
        text = to_json(Members(members), None)
        return status, [("content-type", "application/json"), ("cache-control", "no-store")], text.encode()

    def error(self, status, message=None):
        if message or self.decoded_path.startswith("/api/"):
            return self.json(status, ("error", message or REASONS[status]))
        to_top = "../" * (self.path.count("/") - 1)
        body = f"<h1>{REASONS[status]}</h1>\n<p>{HELP.get(status, 'That didn' + chr(39) + 't work.')}</p>\n"
        body += f'<p><a href="{to_top}index.html">Go to the start page</a></p>\n'
        return self.html(status, to_top, REASONS[status], body)

    def redirect(self, address):
        more = [("content-type", KINDS_OF_FILES["txt"]), ("location", address), ("cache-control", "no-cache")]
        return 302, more, b"302 Found\n"

    def stored(self, name, content):
        kind = KINDS_OF_FILES.get(name.rpartition(".")[2], "application/octet-stream")
        slow = kind.startswith(("font/", "image/"))
        more = [("etag", tag_of(content)), ("cache-control", "public, max-age=86400" if slow else "no-cache")]
        known = [v.decode(errors="replace").split(",") for n, v in self.headers if n == "if-none-match"]
        known = [tag.strip(SPACES).removeprefix("W/") for value in known for tag in value]
        if tag_of(content) in known or "*" in known:
            return 304, more, b""
        return 200, [("content-type", kind), *more], content

    # Places

    def page(self, name):
        return self.stored(name, self.pages[name])

    def doc(self, name):
        if f"docs/{name}.html" in self.pages:
            return self.redirect(f"{name}.html")
        return self.page(f"docs/{name}") if f"docs/{name}" in self.pages else self.error(404)

    def file(self, folder, name):
        if any(part == "" or part[0] == "." for part in name.split("/")):
            return self.error(404)
        self.calls.append(f"read site/{folder}/{name}")
        content = self.files.get(f"site/{folder}/{name}")
        return self.error(404) if content is None else self.stored(name, content)

    def program(self):
        """Returns the values in the JSON of a request, or the answer that refuses it."""
        kinds = [value for name, value in self.headers if name == "content-type"]
        if len(kinds) != 1 or kinds[0].decode(errors="replace").split(";")[0].strip(SPACES).lower() != "application/json":
            return None, self.error(415, "the content type has to be application/json")
        try:
            text = self.body.decode()
        except UnicodeDecodeError:
            return None, self.error(400, "the text isn't valid UTF-8")
        if json_error(text) is not None:
            return None, self.error(400, "this isn't valid JSON")
        values = json.loads(text)
        values = values if isinstance(values, dict) else {}
        for name in ["file", "code"]:
            if not isinstance(values.get(name), str):
                return None, self.error(400, f"`{name}` has to be a text")
        if len(values["file"]) > 64 or not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_-]*\.kr", values["file"]):
            return None, self.error(400, "`file` has to be a simple name such as main.kr")
        code = values["code"].removesuffix("\n")
        if len(code.encode()) > 65536 or code.count("\n") >= 5000:
            return None, self.error(413, "the program is too long")
        return values, None

    def call(self, name, words):
        self.calls.append(f"{name} for {VISITOR}")
        return TROUBLE.get(words.strip(SPACES))

    def run(self):
        values, problem = self.program()
        if problem:
            return problem
        file, code = values["file"], values["code"]
        trouble = self.call(f"run {file} {len(code.encode())}", code)
        if trouble:
            return self.error(trouble, REASONS[trouble])
        results = {"wrong": "compile_error", "crash": "runtime_error", "slow": "timeout"}
        result = results.get(code.strip(SPACES), "ok")
        cut = code.startswith("long")
        return self.json(200, ("result", result), ("output", code), ("error", f"<{file}>"), ("cut", cut))

    def format(self):
        values, problem = self.program()
        if problem:
            return problem
        file, code = values["file"], values["code"]
        trouble = self.call(f"format {file} {len(code.encode())}", code)
        if trouble:
            return self.error(trouble, REASONS[trouble])
        if code.strip(SPACES) == "wrong":
            return self.json(200, ("error", f"error in {file}"))
        return self.json(200, ("code", f"// {code}"))

    def save(self):
        values, problem = self.program()
        if problem:
            return problem
        ttl = values.get("ttl", 10800)
        if isinstance(ttl, bool) or not isinstance(ttl, (int, float)) or ttl != int(ttl) or not 1 <= ttl <= 86400:
            return self.error(400, "`ttl` has to be a number of seconds from 1 to 86400")
        file, code, expires = values["file"], values["code"], self.now + int(ttl)
        trouble = self.call(f"save {file} until {expires}", code)
        if trouble:
            return self.error(trouble, REASONS[trouble])
        if code.strip(SPACES) == "wrong id":
            return self.error(500, REASONS[500])
        self.snippets.append((file, code, expires))
        return self.json(201, ("id", f"id-{len(self.snippets) - 1}"), ("expires", expires))

    def load(self, name):
        if len(name) <= 64 and re.fullmatch(r"[A-Za-z0-9_-]+", name):
            self.calls.append(f"load {name}")
            if name == "broken":
                return self.error(500, REASONS[500])
            names = [f"id-{i}" for i in range(len(self.snippets))]
            if name in names and self.snippets[names.index(name)][2] > self.now:
                file, code, expires = self.snippets[names.index(name)]
                return self.json(200, ("file", file), ("code", code), ("expires", expires))
        return self.error(404, "there is no such program")

    def search(self):
        line = query_line(self.query)
        if line is None:
            return self.error(400)
        pairs = [part.split("=") for part in line.split(" ")[1:]]
        words = [bytes.fromhex(value).decode() for name, value in pairs if name == b"q".hex()]
        words = (words or [""])[0].strip(SPACES)
        if len(words) > 200:
            return self.error(400)
        found = []
        if words:
            trouble = self.call(f"search {len(words.encode())}", words)
            if trouble:
                return self.error(trouble)
            if words != "nothing":
                found = [(name, "#a%20%22b%22", words, f"about {words}") for name in ["tour.html", "getting-started.html"]]
                found.append(("tour.html", "", "start", ""))
        safe = lambda text: html.escape(text).replace("&#x27;", "&#39;")
        body = '<h1>Search the docs</h1>\n'
        items = "".join(
            f'<li><a href="docs/{name}{place}">{safe(title)}</a><p>{safe(text)}</p></li>\n'
            for name, place, title, text in found
        )
        if items:
            body += f"<ul>\n{items}</ul>\n"
        elif words:
            body += f"<p>Nothing found for “{safe(words)}”.</p>\n"
        else:
            body += "<p>Type a word into the search field at the top.</p>\n"
        return self.html(200, "", "Search", body, safe(words))


def request_bytes(method, target, headers=(), body=None):
    lines = [f"{method} {target} HTTP/1.1", "Host: a.example", *headers]
    lines += [] if body is None else [f"Content-Length: {len(body)}"]
    return "\r\n".join([*lines, "", ""]).encode() + (body or b"")


def program_bytes(address, values, kind="application/json"):
    """What the page sends for Run and Format."""
    body = values if isinstance(values, bytes) else json.dumps(values).encode()
    return request_bytes("POST", address, [f"Content-Type: {kind}"] if kind else [], body)


OUTSIDE = [
    *("../README.md", "../templates/docs.html", "../secret.txt", "../../secret.txt", "../../docs/hidden.md", "../csss/a.css"),
    *(".hidden", ".git/config", "./site.css", "deep/../site.css", "/secret.txt", "//secret.txt", "/site.css", "site.css/", "", "/", "."),
    *("..", "...", "deep", "deep/", "deep//er.css", "deep/er.css", "../../../../../../../etc/passwd", "site.css\0.png", "..\\secret.txt"),
]
NAMES = [
    *("main.kr", "two-trees.kr", "A_1.kr", "a" * 61 + ".kr", "a" * 62 + ".kr", "main", "main.txt", ".kr", "", ".", "..", "-o.kr"),
    *("../main.kr", "a/b.kr", "/etc/a.kr", "a\\b.kr", "a\0.kr", "main.kr\0", "main.kr/", "main.kr\n", " main.kr", "a b.kr", "é.kr"),
    *("a;b.kr", "$(ls).kr", "a..kr", "a.b.kr", "~.kr", "main.KR", "<b>.kr", "`a`.kr", "a:b.kr", "\u202e.kr"),
]
WORDS = [
    *("<script>alert(1)</script>", '"><img src=x onerror=alert(1)>', "' onfocus='x", "&lt;b&gt;", "{{body}}", "{{title}}", "a\0b"),
    *("nothing", "too many", "busy", "broken", " ", "", "\u2028", "é" * 200, "é" * 201, " " * 300 + "a", "\U0001f419", "{{", "</title>"),
    *("\u3000nothing\xa0", "\x85busy\u2003", "\u205f\u202f \u1680", "\u200b", "\u3000" * 300 + "a"),
]
TIMES = [*range(-1, 3), 86399, 86400, 86401, 1.5, 60.0, 1e300, True, None, "60", [], {}, -0.0, 2**63, 2**64 + 1]
BROKEN_JSON = [
    *(b"", b"{", b"[]", b"null", b'""', b"1", b'{"file":"main.kr"}', b'{"code":"x"}', b'{"file":1,"code":"x"}', b"\xff", b'{"file":"main.kr","code":"\xff"}'),
    *(b'{"file":"main.kr","code":null}', b'{"file":"main.kr","code":["x"]}', b'{"file":"main.kr","code":"x",}', b"[" * 200000),
    *(b'{"file":"main.kr","code":"\\ud800"}', b'{"file":"main.kr","code":"x"} x', b"\xef\xbb\xbf{}", b'{"a":' * 5000, b"{'file':'main.kr'}"),
    *(b'{"file":"../a.kr","file":"main.kr","code":"x"}', b'{"file":"main.kr","file":"../a.kr","code":"x"}', b'{"file":"main.kr","code":"a\nb"}'),
]
JSON_KINDS = [
    *("Application/JSON", "application/json; charset=utf-8", "application/json;", " application/json ", "text/plain", "application/jsonp"),
    *("application/x-www-form-urlencoded", "multipart/form-data", "", None, "application/json, text/plain", "text/plain; application/json"),
    *("application/json\r\nContent-Type: text/plain", "\xa0application/json\u3000", "\u200bapplication/json"),
]


def hard_requests():
    """Requests that try to get around each rule."""
    for name in OUTSIDE:
        for quoted in {name, urllib.parse.quote(name, safe=""), urllib.parse.quote(name), name.replace(".", "%2e")}:
            for folder in ["css", "docs", "templates"]:
                yield request_bytes("GET", f"/{folder}/{quoted}")
    ok = {"file": "main.kr", "code": "x"}
    for name in NAMES:
        for address in ["/api/run", "/api/fmt", "/api/share"]:
            yield program_bytes(address, {"file": name, "code": "x"})
    for words in WORDS:
        yield request_bytes("GET", f"/search?q={urllib.parse.quote_plus(words)}")
        yield program_bytes("/api/run", {"file": "main.kr", "code": words})
        yield program_bytes("/api/fmt", {"file": "main.kr", "code": words})
        yield program_bytes("/api/share", {"file": "main.kr", "code": words})
    for query in ["", "?", "?q", "?q=%", "?q=%ff", "?q=a&q=b", "?Q=a", "?q=a+b%2Bc", "?q=" + "a" * 7000, "?" + "a&" * 1001]:
        yield request_bytes("GET", f"/search{query}")
    for text in BROKEN_JSON:
        yield program_bytes("/api/run", text)
        yield program_bytes("/api/share", text)
    for kind in JSON_KINDS:
        yield program_bytes("/api/run", ok, kind)
    for ttl in TIMES:
        yield program_bytes("/api/share", {**ok, "ttl": ttl})
    for size in [65535, 65536, 65537, 65538]:
        for end in ["", "\n", "\n\n", "\r\n"]:
            for letter in ["a", "é", "\1", "\U0001f419"]:
                code = letter * (size // len(letter.encode())) + "a" * (size % len(letter.encode()))
                yield program_bytes("/api/fmt", {"file": "main.kr", "code": code + end})
    for count in [4998, 4999, 5000, 5001]:
        for end in ["", "\n", "a"]:
            yield program_bytes("/api/run", {"file": "main.kr", "code": "\n" * count + end})
    for name in ["id-0", "id-999", "broken", "..", "../id-0", "a" * 64, "a" * 65, "é", "", "id-0/", "id-0%00", "%69d-0", "id%2F0"]:
        yield request_bytes("GET", f"/api/share/{name}")
    for address in ["/%61pi/run", "/api%2Frun", "/api/%72un", "/api/none", "/api/", "/api", "/%61pi/none", "/a/..%2Fapi/run"]:
        yield request_bytes("GET", address)
        yield program_bytes(address, ok)
    for address in ["/", "/docs/tour.html", "/docs/tour", "/css/site.css", "/api/run", "/api/share/id-0", "/search?q=a", "/nothing", "*"]:
        for method in METHODS:
            yield request_bytes(method, address)
            yield program_bytes(address, ok).replace(b"POST", method.encode(), 1)
    for name in ["css/site.css", "img/a.svg", "index.html"]:
        tag = tag_of(SMALL_SITE[f"site/{name}"].replace(b"{{github}}", html.escape(GITHUB).encode()))
        for tags in [tag, f"W/{tag}", f'"a", {tag}', f'"a",\t W/{tag} ,"b"', f'"a"\r\nIf-None-Match: {tag}', "*", ' "*"', tag[1:-1], f"w/{tag}", tag.upper(), f'{tag[:-2]}"', "", '"a";' + tag]:
            for method in ["GET", "HEAD"]:
                yield request_bytes(method, f"/{name}", [f"If-None-Match: {tags}"])
    # The HTTP reader refuses these, so they never get to the website.
    yield b"nonsense\r\n\r\n"
    yield request_bytes("GET", "/css/a b")
    yield request_bytes("GET", "/<script>")
    yield request_bytes("POST", "/api/run", ["Content-Length: 2000000"])
    yield program_bytes("/api/run", b" " * 1048577)
    yield program_bytes("/api/run", ok) + b"GET /README.md HTTP/1.1\r\n\r\n"


def random_target(rng, files, count):
    known = [name.removeprefix("site") for name in files if name.startswith("site/")]
    known += ["/", "/index.html", "/playground", "/playground.html", "/playground/", "/docs", "/docs/", "/docs/tour"]
    known += ["/docs/tour.html", "/docs/getting-started.html", "/search", "/api/run", "/api/fmt", "/api/share"]
    known += [f"/api/share/id-{rng.randrange(count + 2)}"] * 6
    known += [f"/search?q={urllib.parse.quote_plus(rng.choice(WORDS))}", f"/search?a=b&q=a+{rng.randrange(99)}"] * 2
    target = rng.choice(known)
    for _ in range(rng.choice([0, 0, 0, 1, 2, 4])):
        i = rng.randrange(len(target) + 1)
        change = rng.choice(["add", "cut", "quote", "swap"])
        if change == "add":
            extra = ["/", "..", "/../", ".", "%", "%2e", "%2F", "%00", "\\", "%5c", "?", "#", ";", "é", "%C3", "%c3%a9", "//", "css", " "]
            target = target[:i] + rng.choice(extra) + target[i:]
        elif change == "cut":
            target = target[:i] + target[i + rng.randrange(1, 4) :]
        elif change == "quote" and target[i:]:
            target = target[:i] + f"%{ord(target[i]) % 256:02x}" + target[i + 1 :]
        else:
            target = target.swapcase() if rng.random() < 0.2 else target
    return f"http://a.example{target}" if rng.random() < 0.05 else target


def random_connection(rng, files, tags, count):
    """The bytes of a connection with a few requests. `count` is how many programs are stored."""
    data = b""
    for _ in range(rng.randrange(1, 5)):
        headers = ["Connection: close"] if rng.random() < 0.05 else []
        if rng.random() < 0.3:
            some = [rng.choice([*tags, "*", '""', "W/" + rng.choice(tags), "x"]) for _ in range(rng.choice([1, 2, 20]))]
            headers.append("If-None-Match: " + rng.choice([", ", ",", " ,\t", "\xa0,\u3000"]).join(some))
        target = random_target(rng, files, count)
        if rng.random() < 0.4:
            values = {"file": rng.choice(["main.kr", "main.kr", "moved.kr", rng.choice(NAMES)])}
            words = ["wrong", "crash", "slow", "long text", *TROUBLE, "wrong id", "fn main() {}", rng.choice(WORDS)]
            values["code"] = rng.choice(words) + rng.choice(["", "\n", "\n\n", "\xa0\n"])
            if rng.random() < 0.5:
                values["ttl"] = rng.choice([1, 60, 600, 86400, rng.choice(TIMES)])
            body = json.dumps(values, ensure_ascii=rng.random() < 0.5)
            body = damaged(rng, body) if rng.random() < 0.1 else body
            target = target if rng.random() < 0.2 else rng.choice(["/api/run", "/api/fmt", "/api/share", "/api/share"])
            kind = rng.choice(JSON_KINDS) if rng.random() < 0.1 else "application/json"
            kind = [f"Content-Type: {kind}"] if kind else []
            method = "POST" if rng.random() < 0.95 else rng.choice(METHODS)
            data += request_bytes(method, target, [*headers, *kind], body.encode(errors="replace"))
        else:
            method = rng.choice(["GET", "GET", "GET", "GET", "HEAD", rng.choice(METHODS)])
            data += request_bytes(method, target, headers)
    return spoiled(rng, data) if rng.random() < 0.05 else data


def website_steps(files, seed, tags=()):
    """Steps for fuzz_website.kr: the time of the clock, or the bytes of a connection. Without a seed,
    these are the hard ones."""
    if seed is None:
        return [1000, program_bytes("/api/share", {"file": "main.kr", "code": "x"}), *hard_requests()]
    rng, steps, now = random.Random(seed), [], 1000
    tags = [*tags, *(tag_of(content) for content in files.values())]
    for i in range(400):
        if rng.random() < 0.1:
            now += rng.choice([1, 59, 60, 599, 600, 86400])
            steps.append(now)
        steps.append(random_connection(rng, files, tags, i // 5))
    return steps


def write_website_steps(folder, files, steps):
    with open(os.path.join(folder, "website.txt"), "w") as f:
        f.writelines(f"file {name} {content.hex()}\n" for name, content in files.items())
        f.write(f"start {GITHUB.encode().hex()}\n")
        f.writelines(f"time {step}\n" if isinstance(step, int) else f"connection {step.hex()}\n" for step in steps)


def write_website(folder, seed):
    write_website_steps(folder, SMALL_SITE, website_steps(SMALL_SITE, seed))


def read_answer(data):
    head, _, body = data.partition(b"\r\n\r\n")
    first, *headers = head.decode().split("\r\n")
    version, code, reason = first.split(" ", 2)
    if version != "HTTP/1.1" or reason != REASONS.get(int(code), reason):
        raise ValueError(first)
    return int(code), sorted(tuple(header.split(": ", 1)) for header in headers), body


def first_difference(want, got):
    """Shows only the part of the first wrong answer that isn't the same."""
    for w, g in itertools.zip_longest(want, got):
        if w == g:
            continue
        if w is None or g is None or w[0] != g[0] or w[2] == g[2]:
            headers = [sorted(set(a[1] or []) - set(b[1] or [])) for a, b in [(w, g), (g, w)]] if w and g else ["", ""]
            return f"expected {w and w[0]} {headers[0]}\nbut got {g and g[0]} {headers[1]}"
        at = len(os.path.commonprefix([w[2], g[2]]))
        return f"expected {w[2][max(at - 40, 0) : at + 200]}\nbut got {g[2][max(at - 40, 0) : at + 200]}"
    return "the answers are right"


def website_answers(program, files, pages, steps):
    """Runs all steps, and returns the answers to each connection. The second result says what is wrong."""
    model, name = WebsiteInPython(files, pages), os.path.basename(program)
    with tempfile.TemporaryDirectory() as folder:
        write_website_steps(folder, files, steps)
        code, out, err = run([program], cwd=folder)
        first, *lines = out.split("\n")[:-1] or [""]
        if first != f"started {len(pages) + 4} files read":
            return [], f"{name}: exit {code}, {first}\n{err[:2000]}"
        lines, all_answers = iter(lines), []
        for step in steps:
            if isinstance(step, int):
                model.now = step
                continue
            want, answers, calls = model.connection(step), [], []
            for line in itertools.takewhile(lambda line: line != "end", lines):
                kind, _, rest = line.partition(" ")
                if kind == "answer":
                    answers.append(read_answer(bytes.fromhex(rest)))
                else:
                    calls.append(rest)
            all_answers.append(answers)
            # The HTTP reader makes the answer to a request that it refuses, so only its status counts.
            same = [got[:1] + (None, None) if w[1] is None else got for w, got in zip(want, answers)]
            if want != same or len(want) != len(answers) or calls != model.calls:
                keep = os.path.join(tempfile.gettempdir(), "kraken-website.txt")
                shutil.copy(os.path.join(folder, "website.txt"), keep)
                calls = f"calls {calls}, expected {model.calls}"
                problem = f"{name}, input in {keep}: exit {code}, {step[:500]}\n{first_difference(want, same)}\n{calls[:900]}"
                return all_answers, problem
            if any(SECRET.encode() in body for _, _, body in answers):
                return all_answers, f"{name}: {step[:500]} got a file that isn't for visitors"
    if code != 0 or next(lines, None) is not None:
        return all_answers, f"{name}: exit {code}\n{err[:2000]}"
    return all_answers, None


def random_website(docs_program, programs, seed):
    pages = docs_pages(docs_program, SMALL_SITE)
    steps = website_steps(SMALL_SITE, seed, [tag_of(page) for page in pages.values()])
    for program in programs:
        problem = website_answers(program, SMALL_SITE, pages, steps)[1]
        if problem:
            return problem
    return None


def wrong_starts(program):
    """The website has to refuse files that don't fit together, and say what is wrong."""
    template = SMALL_SITE["site/templates/docs.html"]
    cases = [
        *((name, None, f"{name} is missing") for name in SMALL_SITE if name in (
            "site/index.html", "site/playground.html", "site/templates/docs.html", "docs/SUMMARY.md", "docs/tour.md"
        )),
        ("site/index.html", b"\xff", "site/index.html isn't valid UTF-8"),
        ("site/index.html", b"no link", "site/index.html: the template has no `{{github}}`"),
        ("site/index.html", b"{{github}}\n{{Github}}", "site/index.html: line 2: `{{Github}}` has no value"),
        ("docs/SUMMARY.md", b"# Summary\n", "docs/SUMMARY.md has no pages"),
        ("docs/SUMMARY.md", b"- [A](../a.md)\n", "docs/SUMMARY.md: `../a.md` isn't the name of a page, such as `getting-started.md`"),
        ("site/templates/docs.html", template + b"{{x}}", f"site/templates/docs.html: line {len(PLACES) + 1}: `{{{{x}}}}` has no value"),
        ("docs/tour.md", b"\xc3", "docs/tour.md isn't valid UTF-8"),
    ]
    problems = []
    for name, content, want in cases:
        files = {**SMALL_SITE, name: content}
        with tempfile.TemporaryDirectory() as folder:
            write_website_steps(folder, {n: c for n, c in files.items() if c is not None}, [request_bytes("GET", "/")])
            code, out, _ = run([program], cwd=folder)
        if code != 0 or out != f"refused {want}\nnot started\n":
            problems.append(f"{name}: exit {code}, expected {want!r}, got {out!r}")
    return "\n".join(problems) or None


# The website doesn't have these addresses. The server sends them, and has its own tests in the files of `server`.
FILES_OF_THE_SERVER = {"/install.sh": "scripts/install.sh", "/packages": "server/package_pages.kr"}


def real_website(docs_program, program):
    """Asks for every file in the folder `site`, and then follows each link on each page."""
    files = {}
    for top in ["site", "docs"]:
        for folder, _, names in os.walk(os.path.join(ROOT, top)):
            for name in names:
                path = os.path.join(folder, name)
                with open(path, "rb") as f:
                    files[os.path.relpath(path, ROOT)] = f.read()
    pages = docs_pages(docs_program, files)
    addresses = [name.removeprefix("site") for name in files] + [f"/{name}" for name in files]
    problem = website_answers(program, files, pages, [request_bytes("GET", a) for a in addresses])[1]
    if problem:
        return problem
    problems, seen, todo = [], {}, {"/": "the start"}
    while todo:
        answers, problem = website_answers(program, files, pages, [request_bytes("GET", a) for a in todo])
        if problem:
            return problem
        found = {}
        for (address, source), [(status, headers, body)] in zip(todo.items(), answers):
            headers = dict(headers)
            seen[address] = status
            kind = headers.get("content-type", "").split(";")[0]
            links = [headers["location"]] if status == 302 else []
            if status not in (200, 302):
                problems.append(f"{source} has a link to {address}, which gives {status}")
            if kind == "text/html" and status == 200:
                text = body.decode()
                links += re.findall(r'\s(?:href|src|action|data-run)="([^"]*)"', text)
                links += [f"examples/{name}" for name in re.findall(r'data-file="([^"]*)"', text)]
                # The safety headers forbid all of these, so a page with one of them wouldn't work.
                wrong = re.findall(r"<script(?![^>]*\ssrc=)[^>]*>|<style\b|<base\b|<iframe\b|<[^>]*\son[a-z]+=", text)
                wrong += [link for link in re.findall(r'<(?:script|img|link)[^>]*\s(?:src|href)="([^"]*)"', text) if ":" in link or link.startswith("//")]
                problems += [f"{address} has {part}, which a browser won't use" for part in wrong]
            if kind == "text/css":
                links += re.findall(r'url\("?([^")]*)"?\)', body.decode())
            for link in map(html.unescape, links):
                target = urllib.parse.urljoin(f"http://a.example{address}", link)
                if target.startswith("http://a.example/"):
                    target = target.removeprefix("http://a.example").partition("#")[0]
                    if target in FILES_OF_THE_SERVER:
                        if not os.path.isfile(os.path.join(ROOT, FILES_OF_THE_SERVER[target])):
                            problems.append(f"{address} has a link to {target}, but there is no {FILES_OF_THE_SERVER[target]}")
                    elif target not in seen and target not in todo:
                        found[target] = address
        todo = found
    missing = [name for name in [*(f"/docs/{name}" for name in pages), "/playground.html", "/search"] if name not in seen]
    problems += [f"no page has a link to {name}" for name in missing]
    # Where the scripts send a program to, such as `editor.run('api/run', ..)`, seen from a page that has the script. In
    # editor.js itself, the address is always a variable.
    scripts = [("playground.js", "/playground.html", 2), ("docs.js", f"/docs/{next(iter(pages))}", 1), ("editor.js", "/", 0)]
    for script, page, count in scripts:
        with open(os.path.join(ROOT, "site", "js", script)) as f:
            names = re.findall(r"\b(?:ask|run)\(\s*['\"`]([^'\"`]*)", f.read())
        asked = sorted({urllib.parse.urljoin(page, name) for name in names})
        calls = [program_bytes(address, {"file": "moved.kr", "code": "fn main() {}\n"}) for address in asked]
        answers, problem = website_answers(program, files, pages, calls) if calls else ([], None)
        got = [answer[0][0] for answer in answers]
        if problem or len(asked) != count or any(status != 200 for status in got):
            problems.append(f"{script} sends programs to {asked}, not to {count} addresses that work: {problem or got}")
    return "\n".join(problems) or None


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


LIBRARIES = threading.Lock()


def libraries(kraken, path, c_source):
    """Returns the C libraries for TLS and gzip, if the program needs them. They aren't in its own C code. `kraken build`
    makes them, and keeps them in its folder."""
    if "SSL_new(" not in c_source:
        return []
    top = os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache")
    with LIBRARIES, tempfile.TemporaryDirectory() as folder:
        run([kraken, "build", path, "-o", os.path.join(folder, "program")], timeout=1800)
        places = [os.path.join(top, "kraken", name) for name in ("libawslc-*", "libdeflate-*")]
        found = [max(glob.glob(place), key=os.path.getmtime) for place in places]
    # A Mac decides itself whom it trusts.
    asks_mac = MAC and "#define KR_TLS_SYSTEM" in c_source
    return [*found, *(["-framework", "Security", "-framework", "CoreFoundation"] if asks_mac else [])]


def who_loses_first(kraken, folder):
    """The rule for the memory of waiting data, with fixed times. `waiting_limit` tests the whole server."""
    copy = os.path.join(folder, "who-loses-first")
    run_calls.copy_files(HERE, copy)
    path = os.path.join(copy, "http", "waiting.kr")
    shutil.copy(os.path.join(HERE, "http", "waiting.kr"), path)
    with open(os.path.join(HERE, "http", "server.kr")) as server:
        part = re.search(r"^const PART_BYTES: usize = \d+$", server.read(), re.M)[0]
    with open(os.path.join(HERE, "waiting_tests.txt")) as tests, open(path, "a") as code:
        code.write(tests.read() + part + "\n")
    with open(os.path.join(copy, "main.kr"), "w") as main:
        main.write('import "http"\n\nfn main() {}\n')
    code, text, err = run([kraken, "test", path])
    return None if code == 0 and "16 passed, 0 failed" in text + err else text + err


def build(kraken, path, out, flags):
    """Compiles a program, and returns what went wrong."""
    if flags == DEBUG:
        # Only `kraken build` can add the checks for numbers that get too large, and `emit-c` can't.
        code, text, err = run([kraken, "build", path, "-o", out, "--debug"], timeout=1800)
        return None if code == 0 else err or text
    code, c_source, err = run([kraken, "emit-c", path])
    if code != 0:
        return err or c_source
    with open(f"{out}.c", "w") as f:
        f.write(c_source)
    # This takes 8 seconds at most, but many minutes on a computer that is busy with other things.
    more = libraries(kraken, path, c_source)
    code, _, err = run([*flags, f"{out}.c", "-o", out, *more, "-lm"], timeout=1800)
    return None if code == 0 else f"clang: {err[:2000]}"


# In these modules, the compiler puts C code of its own in the place of some functions, but only if a program asks for `std/csv`
# and not for the `csv` next to it.
HAS_C_CODE = re.compile(r'^(import|\}) .*"(collections|csv|docs|markdown)"$', re.M)


def with_library(path, folder):
    """Makes a copy that imports `std/csv` instead of `csv`, or returns None if that makes no difference."""
    text = open(path).read()
    if not HAS_C_CODE.search(text):
        return None
    copy = os.path.join(folder, f"library_{os.path.basename(path)}")
    with open(copy, "w") as f:
        f.write(re.sub(r'^((?:import|\}) [^"]*)"(?!std/)', r'\1"std/', text, flags=re.M))
    return copy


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


# ----------------------------------------------------------------------------------------------
# The HTTP server
# ----------------------------------------------------------------------------------------------


class RunningServer:
    """Runs fuzz_server.kr. The times are in milliseconds."""

    def __init__(self, program, read=600_000, write=600_000, shutdown=300_000, most=0, files=None, tasks=None, waiting=None):
        # 0 tasks are the usual number.
        more = (tasks or 0, waiting) if waiting else (tasks,) if tasks else ()
        command = [program, *map(str, (read, write, shutdown, most) + more)]
        if files:
            command = ["sh", "-c", f'ulimit -n {files}; exec "$0" "$@"', *command]
        self.has_leaks = program.endswith("-leaks")
        if self.has_leaks:
            command = ["leaks", "--quiet", "--atExit", "--", *command]
        self.process = subprocess.Popen(command, env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, errors="replace")
        # A test that fails halfway doesn't stop its server.
        atexit.register(self.process.kill)
        first = self.process.stdout.readline()
        if not first.strip().isdigit():
            raise RuntimeError(f"the server didn't start: {first + self.process.stderr.read()}")
        self.port = int(first)

    def connect(self, room=65536):
        """`room` is how many bytes the system should keep for this visitor, or None for what is normal."""
        visitor = socket.socket()
        # A computer that is busy with other things can take very long, and that is no mistake of the server.
        visitor.settimeout(100)
        # All connections of the computer share the memory of the system. If it is full, those who read get nothing for 10
        # seconds or more, from any server. macOS keeps up to 3.3 MB for somebody who doesn't read, and 0.7 MB with 65536.
        if room:
            visitor.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, room)
        visitor.connect(("127.0.0.1", self.port))
        return visitor

    def ask(self, request):
        """Sends all of this, and returns everything that comes back until the server ends the connection."""
        with self.connect() as visitor:
            visitor.sendall(request)
            return receive_all(visitor)

    def count(self):
        """Returns how many requests functions have answered, with this one."""
        return int(self.ask(b"GET /count HTTP/1.0\r\n\r\n").split(b"\r\n\r\n")[1])

    def wait_for_function(self, before):
        """Waits until one more function is being used. `before` is what `count` returned before that."""
        while (now := self.count()) == before + 1:
            before = now
            time.sleep(0.02)

    def end(self):
        """Waits for the end, and returns what went wrong."""
        try:
            out, err = self.process.communicate(timeout=310)
        except subprocess.TimeoutExpired:
            self.process.kill()
            return "it doesn't stop"
        # `leaks` also writes something if all is well.
        if self.process.returncode == 0 and (self.has_leaks or not err):
            return None
        return f"exit {self.process.returncode}\n{(out + err)[:2000]}"

    def stop(self):
        if self.has_leaks:
            # A signal would end `leaks` and not the server.
            self.ask(b"POST /stop HTTP/1.0\r\n\r\n")
        else:
            self.process.send_signal(signal.SIGTERM)
        return self.end()


def wait_for_arrival(visitors):
    """Waits until all that these visitors have sent is at the server. On a Mac, it can still be on its way when
    `sendall` returns, also within one computer."""
    end = time.monotonic() + 100
    for visitor in visitors:
        while visitor.getsockopt(socket.SOL_SOCKET, 0x1024) if MAC else waiting_bytes(visitor):
            if time.monotonic() > end:
                raise RuntimeError("the server's system doesn't take a request")
            time.sleep(0.001)


def waiting_bytes(visitor):
    return struct.unpack("i", fcntl.ioctl(visitor, termios.TIOCOUTQ, bytes(4)))[0]


def receive_all(visitor):
    got = bytearray()
    while part := visitor.recv(1_000_000):
        got += part
    return bytes(got)


DATE = re.compile(rb"date: (Mon|Tue|Wed|Thu|Fri|Sat|Sun), \d\d [A-Z][a-z][a-z] 20\d\d \d\d:\d\d:\d\d GMT\r\n")


def server_answer(status, body, stays, allow=None, is_head=False):
    """Returns the bytes of a response, with `DATE` in the place of the date."""
    lines = [f"HTTP/1.1 {status}", "content-type: text/plain; charset=utf-8", "x-content-type-options: nosniff"]
    lines += [f"allow: {allow}"] if allow else []
    lines += ["DATE", f"content-length: {len(body)}", f"connection: {'keep-alive' if stays else 'close'}", "", ""]
    return "\r\n".join(lines).encode() + (b"" if is_head else body)


def random_visit(rng, most):
    """Returns the bytes for one connection, all bytes that have to come back, and how many functions were used."""
    sent, want, used = b"", b"", 0
    count = rng.choice([1, 1, 2, 3, 6])
    for i in range(count):
        method = rng.choice(["GET", "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"])
        name = "".join(rng.choices("ab /?%é", k=rng.randrange(1, 5)))
        query = rng.choice(["", "", "a=1", "x=%20&y"])
        kind = rng.choice(["echo", "echo", "echo", "options", "nothing"])
        body = rng.randbytes(rng.choice([0, 1, 30, 3000])) if method not in ("GET", "HEAD") else b""
        is_last = i == count - 1
        asks_to_close = is_last or rng.random() < 0.1
        headers = [f"{method} /{kind}/{urllib.parse.quote(name, safe='')}{'?' if query else ''}{query} HTTP/1.1", "host: a"]
        headers += ["connection: close"] if asks_to_close else []
        if rng.random() < 0.3 and body:
            middle = rng.randrange(len(body))
            parts = [part for part in (body[:middle], body[middle:]) if part]
            headers.append("transfer-encoding: chunked")
            data = b"".join(b"%x\r\n%s\r\n" % (len(part), part) for part in parts) + b"0\r\n\r\n"
        else:
            headers += [f"content-length: {len(body)}"] if body or rng.random() < 0.3 else []
            data = body
        sent += "\r\n".join([*headers, "", ""]).encode() + data
        stays = not asks_to_close and i + 1 != most
        is_head = method == "HEAD"
        allowed = {"echo": "GET, HEAD, POST, PUT, PATCH, DELETE", "options": "OPTIONS", "nothing": ""}[kind]
        if kind == "nothing":
            want += server_answer("404 Not Found", b"404 Not Found\n", stays, is_head=is_head)
        elif method not in allowed.split(", "):
            want += server_answer("405 Method Not Allowed", b"405 Method Not Allowed\n", stays, allowed, is_head)
        else:
            used += 1
            answer = f"{method} {name} {query} 127.0.0.1 {len(body)}\n".encode() + body
            want += server_answer("200 OK", answer, stays, is_head=is_head)
        if not stays:
            break
    else:
        return sent, want, used
    # What comes after the end isn't read.
    return sent + rng.choice([b"", b"GET /count HTTP/1.1\r\nhost: a\r\n\r\n", b"\0"]), want, used


def random_visits(program, seed):
    """Many visitors at the same time, who send random requests in random pieces."""
    rng = random.Random(seed)
    most = rng.choice([0, 0, 1, 2, 4])
    server = RunningServer(program, most=most)
    visits = [random_visit(rng, most) for _ in range(120)]
    bad = []

    def visit(i):
        sent, want, _ = visits[i]
        own = random.Random(i)
        with server.connect() as visitor:
            at = 0
            while at < len(sent):
                size = own.choice([1, 7, 100, 5000, 1 << 20])
                visitor.sendall(sent[at : at + size])
                at += size
                if own.random() < 0.1:
                    time.sleep(0.01)
            got = receive_all(visitor)
        if DATE.sub(b"DATE\r\n", got) != want:
            bad.append(f"sent {sent}\nwanted {want}\ngot    {got}")

    with concurrent.futures.ThreadPoolExecutor(20) as pool:
        for job in [pool.submit(visit, i) for i in range(len(visits))]:
            job.result()
    used = sum(used for _, _, used in visits) + 1
    if not bad and server.count() != used:
        bad.append(f"the functions weren't used {used} times")
    problem = server.stop()
    return problem or (bad[0][:3000] if bad else None)


# Some programs send an empty line after a body. It isn't the start of a new request.
LINE_AFTER_BODY = b"POST /echo/a HTTP/1.1\r\nhost: a\r\ncontent-length: 2\r\n\r\nhi\r\n"
ANSWER_BEFORE_LINE = server_answer("200 OK", b"POST a  127.0.0.1 2\nhi", True)


def silent_visitor(program):
    """Asks for a large response and never takes it. The time is for each part, and not for each part again and again."""
    server = RunningServer(program, write=3000)
    before = server.count()
    with server.connect() as visitor:
        visitor.sendall(b"GET /large/20000000 HTTP/1.1\r\nhost: a\r\n\r\n")
        server.wait_for_function(before)
        started = time.monotonic()
        try:
            # This fails when the server has closed the connection.
            while time.monotonic() - started < 40:
                visitor.sendall(b"a")
                time.sleep(0.1)
            return server.stop() or "somebody who takes nothing can hold the connection"
        except OSError:
            return server.stop()


def slow_visitors(program):
    """Visitors who take too long. The server has to end their connections and go on."""
    server = RunningServer(program, read=2000, write=20)
    too_slow = server_answer("408 Request Timeout", b"408 Request Timeout\n", False)
    no_post = server_answer("405 Method Not Allowed", b"405 Method Not Allowed\n", True, "OPTIONS")

    def starts_with(data):
        """Connects and sends this. On a busy computer, that alone can take too long, and then it tries again."""
        while True:
            started = time.monotonic()
            visitor = server.connect()
            try:
                visitor.sendall(data)
            except OSError:
                # The server has closed the connection already. That is right if it took so long.
                if time.monotonic() - started < 1:
                    raise
            if time.monotonic() - started < 1:
                return visitor
            visitor.close()

    def stops_after(data, want):
        with starts_with(data) as visitor:
            got = DATE.sub(b"DATE\r\n", receive_all(visitor))
        return None if got == want else f"after {data} it sent {got}"

    def sends_a_little_at_a_time(pause):
        # Each byte comes in time, but the request takes too long.
        with starts_with(b"GET /echo/a HTTP/1.1\r\nhost: ") as visitor:
            visitor.settimeout(pause)
            for _ in range(10_000):
                try:
                    visitor.sendall(b"a")
                    got = DATE.sub(b"DATE\r\n", visitor.recv(1000))
                    return None if got == too_slow else f"somebody who sends one byte at a time got {got}"
                except TimeoutError:
                    pass
                except OSError:
                    return None
        return "somebody can send one byte at a time for ever"

    def waits_before_a_request():
        # The time for a request starts with its first byte, so this one arrives in time.
        while True:
            with server.connect() as visitor:
                started = time.monotonic()
                time.sleep(1.4)
                try:
                    visitor.sendall(b"GET /echo/a HTTP/1.0\r\n")
                    first = time.monotonic()
                    time.sleep(1.2)
                    visitor.sendall(b"\r\n")
                    last = time.monotonic()
                    got = receive_all(visitor)
                except OSError as e:
                    last, got = time.monotonic(), e
            # Otherwise the computer was too busy, and it was too late.
            if first - started < 1.8 and last - first < 1.8:
                return None if str(got).endswith("GET a  127.0.0.1 0\\n'") else f"somebody who waited first got {got}"

    def never_reads():
        before = server.count()
        with starts_with(b"GET /large/20000000 HTTP/1.1\r\nhost: a\r\n\r\n") as visitor:
            # The response is ready when the function counts as used. It has 0.4 seconds to get through.
            server.wait_for_function(before)
            time.sleep(5)
            size = 0
            try:
                size = len(receive_all(visitor))
            except OSError:
                pass
        return "somebody can take the response as late as they want" if size >= 20_000_000 else None

    with concurrent.futures.ThreadPoolExecutor(30) as pool:
        jobs = [
            pool.submit(stops_after, b"", b""),
            pool.submit(stops_after, b"GET /echo/a HT", too_slow),
            pool.submit(stops_after, b"POST /echo/a HTTP/1.1\r\nhost: a\r\ncontent-length: 5\r\n\r\nab", too_slow),
            pool.submit(stops_after, b"GET /options/a HTTP/1.1\r\nhost: a\r\n\r\n", no_post),
            pool.submit(stops_after, LINE_AFTER_BODY, ANSWER_BEFORE_LINE),
            *[pool.submit(sends_a_little_at_a_time, 0.01 + i * 0.002) for i in range(20)],
            pool.submit(waits_before_a_request),
            pool.submit(never_reads),
            pool.submit(silent_visitor, program),
        ]
        bad = [job.result() for job in jobs if job.result()]
    return server.stop() or ("\n".join(bad)[:3000] if bad else None)


def quiet_visitors(program):
    """Visitors who are quiet for so long that their connection waits without a task. Nothing may be different for them."""
    ask = b"GET /echo/a HTTP/1.1\r\nhost: a\r\n\r\n"
    post = b"POST /echo/a HTTP/1.1\r\nhost: a\r\ncontent-length: 100000\r\n\r\n" + b"b" * 100_000
    server = RunningServer(program, most=4)

    def answer(is_last, method=b"GET", body=b""):
        return server_answer("200 OK", method + b" a  127.0.0.1 %d\n" % len(body) + body, not is_last)

    def receives(visitor, want):
        got = b""
        while len(DATE.sub(b"DATE\r\n", got)) < len(want):
            part = visitor.recv(1 << 16)
            if not part:
                break
            got += part
        got = DATE.sub(b"DATE\r\n", got)
        return None if got == want else f"expected {want[:300]}, got {got[:300]}"

    def pauses(parts):
        """Sends each part after a pause. A part has what is sent at once, and the answers to all of it."""
        with server.connect() as visitor:
            for pause, sent, wants in parts:
                time.sleep(pause)
                for some in sent[:-1]:
                    visitor.sendall(some)
                    time.sleep(0.05)
                visitor.sendall(sent[-1])
                problem = receives(visitor, b"".join(wants))
                if problem:
                    return problem
            return "the connection is still open" if visitor.recv(1) else None

    one, last = answer(False), answer(True)
    # A task waits for 10 ms. The pauses are shorter and longer than that, about the same, and different ones.
    plans = [[(pause, [ask], [one])] * 3 + [(pause, [ask], [last])] for pause in (0, 0.003, 0.008, 0.009, 0.01, 0.011, 0.012, 0.03, 1)]
    plans += [[(0, [ask], [one]), (0, [ask], [one]), (0.5, [ask], [one]), (0, [ask], [last])]]
    plans += [
        # Two at once, a part of one, and an empty line before one.
        [(1, [ask + ask], [one, one]), (1, [ask + ask], [one, last])],
        [(1, [ask[:10], ask[10:]], [one]), (1, [b"\r\n" + ask], [one]), (1, [b"\r\n", ask], [one]), (1, [ask], [last])],
        [(1, [post], [answer(False, b"POST", b"b" * 100_000)]), (1, [post + b"\r\n"], [answer(False, b"POST", b"b" * 100_000)]), (1, [ask + ask], [one, last])],
        # No request can come after the last one.
        [(1, [ask * 6], [one, one, one, last])],
        [(0, [ask], [one]), (1, [b"GET / HTTP/3.0\r\n\r\n"], [server_answer("505 HTTP Version Not Supported", b"505 HTTP Version Not Supported\n", False)])],
    ]
    bad = []
    with concurrent.futures.ThreadPoolExecutor(60) as pool:
        bad += [problem for problem in pool.map(pauses, plans * 5) if problem]

    def leaves(is_rude):
        with server.connect() as visitor:
            visitor.sendall(ask)
            problem = receives(visitor, one)
            time.sleep(0.8)
            if is_rude:
                visitor.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            return problem

    # Many are quiet when the server has to stop, and some have left before.
    with concurrent.futures.ThreadPoolExecutor(60) as pool:
        bad += [problem for problem in pool.map(leaves, [False, True] * 30) if problem]
    visitors = [server.connect() for _ in range(200)]
    for i, visitor in enumerate(visitors):
        if i % 2:
            visitor.sendall(ask)
            bad += filter(None, [receives(visitor, one)])
    time.sleep(1)
    started = time.monotonic()
    problem = server.stop()
    if time.monotonic() - started > 60:
        bad.append("quiet visitors hold it up")
    for visitor in visitors:
        with visitor:
            if visitor.recv(1):
                bad.append("somebody got an answer without a request")

    # The time for a quiet connection is the same with and without a task, and starts again after each request.
    server = RunningServer(program, read=2000)

    def is_closed_in_time(requests):
        # The clock starts before the last thing that the server can count from. Otherwise a busy computer makes the time
        # look shorter than it was.
        started = time.monotonic()
        with server.connect() as visitor:
            for i in range(requests):
                if i:
                    time.sleep(1.2)
                started = time.monotonic()
                visitor.sendall(ask)
                try:
                    receives(visitor, one)
                except OSError:
                    return None
            try:
                got = visitor.recv(1000)
            except OSError as e:
                got = e
            took = time.monotonic() - started
        # It can take longer on a busy computer.
        return None if got == b"" and 2 <= took < 40 else f"after {requests} requests, the connection ended after {took} s with {got}"

    with concurrent.futures.ThreadPoolExecutor(60) as pool:
        bad += [problem for problem in pool.map(is_closed_in_time, [0, 1, 2, 3] * 10) if problem]
    problem = problem or server.stop()
    return problem or ("\n".join(bad)[:3000] if bad else None)


# How much `/shared` of fuzz_server.kr sends.
SHARED_BYTES = 3_000_000


def some_bytes(size):
    """What fuzz_server.kr sends."""
    return (bytes(range(251)) * (size // 251 + 1))[:size]


def shared_content(program):
    """Many visitors who get the same large content, and take it only later. They must not each need a copy."""
    server = RunningServer(program)
    before, memory = server.count(), resident_bytes(server.process.pid)
    # Real visitors have the normal size, so some here do too.
    visitors = [server.connect(None if i < 4 else 65536) for i in range(40)]
    for visitor in visitors:
        visitor.sendall(b"GET /shared HTTP/1.0\r\n\r\n")
    # Each `count` counts too.
    asked = 1
    while server.count() < before + len(visitors) + asked:
        asked += 1
        time.sleep(0.02)
    more = resident_bytes(server.process.pid) - memory
    bad = []
    if more > 40_000_000:
        bad.append(f"{len(visitors)} visitors who wait for the same {SHARED_BYTES} bytes need {more} bytes")
    for visitor in visitors:
        with visitor:
            if receive_all(visitor).split(b"\r\n\r\n", 1)[1] != some_bytes(SHARED_BYTES):
                bad.append("a wrong answer")
    problem = server.stop()
    return problem or ("\n".join(bad)[:3000] if bad else None)


def gets_less_room(process, visitor):
    """Makes the room of the server for its connection with this visitor smaller than what waits in it. Linux does the same
    if the memory for connections is short. Only on Linux, because only there a program can reach the connection."""
    call = ctypes.CDLL(None, use_errno=True).syscall
    pidfd_getfd = 438
    whole = os.pidfd_open(process.pid)
    try:
        for name in os.listdir(f"/proc/{process.pid}/fd"):
            fd = call(pidfd_getfd, whole, int(name), 0)
            if fd < 0:
                raise OSError(ctypes.get_errno(), "pidfd_getfd")
            try:
                connection = socket.socket(fileno=fd)
            except OSError:
                os.close(fd)
                continue
            with connection:
                try:
                    is_theirs = connection.getpeername() == visitor.getsockname()
                except OSError:
                    is_theirs = False
                if is_theirs:
                    connection.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 65536)
                    return
    finally:
        os.close(whole)
    raise RuntimeError("the server has no such connection")


def steady_visitor(program, is_late=False, less_room=False):
    """Somebody who takes a large response slowly, but never stops. The limit is 3 seconds for each part of it, and not
    for all of it. With `is_late`, the server gets no turn for longer than that, at the time when it has just sent the
    first part, as on a computer that is too busy. That isn't the visitor's fault. With `less_room`, there is no room for
    one more byte until they have read for longer than the limit."""
    server = RunningServer(program, write=3000)
    size = 8_000_000 if less_room else 20_000_000
    step = 60_000 if less_room else 1_000_000
    want = some_bytes(size)

    def reads(visitor):
        """Without MSG_WAITALL, because on Linux that doesn't wait for everything if the socket has a time limit."""
        part = bytearray()
        while len(part) < step and (more := visitor.recv(step - len(part))):
            part += more
        return part

    def stop_for_a_while():
        time.sleep(0.1)
        server.process.send_signal(signal.SIGSTOP)
        time.sleep(3.5)
        server.process.send_signal(signal.SIGCONT)
        return time.monotonic()

    problem = "the computer is too busy for this test"
    for _ in range(20):
        with server.connect() as visitor, concurrent.futures.ThreadPoolExecutor(1) as other:
            visitor.sendall(f"GET /large/{size} HTTP/1.0\r\n\r\n".encode())
            goes_on = other.submit(stop_for_a_while if is_late else float)
            got, longest, last, parts = bytearray(), 0, None, 0
            try:
                while part := reads(visitor):
                    got += part
                    parts += 1
                    if less_room and parts == 4:
                        gets_less_room(server.process, visitor)
                    # After 2.4 MB, there is enough room again.
                    if not less_room or parts < 40:
                        time.sleep(0.25)
                    now = time.monotonic()
                    # The time without a server doesn't count.
                    if goes_on.done():
                        longest = max(longest, now - max(last or now, goes_on.result()))
                    last = now
            except OSError:
                pass
        if got.partition(b"\r\n\r\n")[2] == want:
            problem = None
            break
        # Otherwise this program was too slow itself.
        if longest < 1.5:
            problem = f"somebody who reads slowly got only {len(got)} bytes"
            break
    return server.stop() or problem


def two_slow_answers(program):
    """Somebody asks for two large responses at once and reads slowly, but never stops. The system takes all that is left of
    the first one, so the second one begins long before anybody has read the first. The limit is 1 second, and 2 MB take
    2.5 seconds. So the bytes of the first one must not count as if they were still missing from the second."""
    server = RunningServer(program, write=1000)
    sizes = [2_000_000, 3_000_000]
    wants = [some_bytes(size) for size in sizes]
    problem = "the computer is too busy for this test"
    for _ in range(20):
        with server.connect() as visitor:
            visitor.sendall(b"".join(f"GET /large/{size} HTTP/1.1\r\nhost: a\r\n\r\n".encode() for size in sizes))
            got, start, longest = bytearray(), time.monotonic(), 0
            last = start
            try:
                while len(got) < sum(sizes) and (part := visitor.recv(20_000)):
                    got += part
                    time.sleep(max(0, start + len(got) / 800_000 - time.monotonic()))
                    now = time.monotonic()
                    longest, last = max(longest, now - last), now
                visitor.shutdown(socket.SHUT_WR)
                while part := visitor.recv(65536):
                    got += part
            except OSError:
                pass
        _, _, rest = got.partition(b"\r\n\r\n")
        second = rest[sizes[0]:].partition(b"\r\n\r\n")[2]
        if rest[:sizes[0]] == wants[0] and second == wants[1]:
            problem = None
            break
        # Otherwise this program was too slow itself.
        if longest < 0.3:
            problem = f"somebody who reads two answers slowly got only {len(got)} bytes"
            break
    return server.stop() or problem


def stuck_visitors(program):
    """Visitors who begin a request and then send nothing must not keep the others out, however many they are. Here only
    5 tasks can live at once, so that a few visitors are enough on every computer."""
    head, last = b"POST /echo/a HTTP/1.1\r\nhost: a\r\n", b"connection: close\r\n"
    # What they send at first, and what is missing.
    kinds = {
        "a part of the first line": (b"PO", head[2:] + last + b"content-length: 3\r\n\r\nabc"),
        "a part of a header": (head + b"x-some: th", b"ing\r\n" + last + b"content-length: 3\r\n\r\nabc"),
        "a part of the body": (head + last + b"content-length: 3\r\n\r\na", b"bc"),
        "a part of a chunk": (head + last + b"transfer-encoding: chunked\r\n\r\n3\r\nab", b"c\r\n0\r\n\r\n"),
        "an empty line": (b"\r\n", head + last + b"content-length: 3\r\n\r\nabc"),
        "a question": (head + last + b"expect: 100-continue\r\ncontent-length: 3\r\n\r\n", b"abc"),
    }
    server = RunningServer(program, tasks=5)
    normal, problem, stuck = b"GET /echo/b HTTP/1.0\r\n\r\n", None, []
    for name, (first, rest) in kinds.items():
        for _ in range(12):
            stuck.append((name, rest, server.connect()))
            stuck[-1][2].sendall(first)
        try:
            if not server.ask(normal).endswith(b"GET b  127.0.0.1 0\n"):
                problem = f"a wrong answer while others have only sent {name}"
        except OSError as err:
            problem = f"no answer while others have only sent {name}: {err}"
        if problem:
            server.process.kill()
            return problem
    # Visitors who send one byte after the other must not keep a task either. If they did, a longer pause of this program
    # would still free some tasks. So 50 others want an answer, which takes 3 seconds, and would take 35.
    dripping, is_over = [server.connect() for _ in range(100)], threading.Event()
    for visitor in dripping:
        visitor.sendall(head + b"content-length: 1000000\r\n\r\n")

    def drip():
        end = time.monotonic() + 20
        while not is_over.is_set() and time.monotonic() < end:
            for visitor in dripping:
                visitor.sendall(b"x")
            time.sleep(0.0005)
        is_over.set()

    dripper = threading.Thread(target=drip)
    dripper.start()
    for _ in range(50):
        time.sleep(0.05)
        if not is_over.is_set():
            server.ask(normal)
    if is_over.is_set():
        problem = "no answer while others send one byte after the other"
    is_over.set()
    dripper.join()
    for visitor in dripping:
        visitor.close()
    # The rest arrives in two pieces with a pause, so each of them has to wait twice.
    for _, rest, visitor in stuck:
        visitor.sendall(rest[:1])
    time.sleep(0.1)
    for name, rest, visitor in stuck:
        visitor.sendall(rest[1:])
        got = receive_all(visitor)
        visitor.close()
        if not got.endswith(b"POST a  127.0.0.1 3\nabc") or got.count(b" 200 OK\r\n") != 1:
            problem = f"a wrong answer after {name}: {got[:300]}"
    # Visitors who don't close after the last answer. The server waits 1 second for them. If each of them kept a task
    # for so long, this would take 75 seconds.
    quiet = []
    for _ in range(300):
        quiet.append(server.connect())
        quiet[-1].sendall(normal)
    start = time.monotonic()
    server.ask(normal)
    if time.monotonic() - start > 40:
        problem = problem or "visitors who don't close keep the others out"
    for visitor in quiet:
        visitor.close()
    return server.stop() or problem


def unread_replies(program):
    """Visitors who don't read their answer must not keep the others out, and the server closes their connections after
    the limit. Others who only read late get everything, also if the server has to stop."""
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        parts = [pool.submit(part, program) for part in (nobody_reads, some_read_late)]
        return next((part.result() for part in parts if part.result()), None)


def nobody_reads(program):
    limit, size, normal = 8, 8_000_000, b"GET /echo/b HTTP/1.0\r\n\r\n"
    server = RunningServer(program, write=limit * 1000, tasks=5)
    start, problem = time.monotonic(), None
    silent = [server.connect() for _ in range(30)]
    for visitor in silent:
        visitor.sendall(f"GET /large/{size} HTTP/1.0\r\n\r\n".encode())
    time.sleep(0.5)
    try:
        server.ask(normal)
    except OSError as err:
        problem = f"no answer while others don't read theirs: {err}"
    if time.monotonic() - start > limit:
        problem = "no answer while others don't read theirs"
    problem = problem or closed_in_time(server, silent, limit + 4)
    if not MAC and not problem:
        # A connection that is closed gives only what the system has kept.
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            whole = sum(len(answer) > size for answer in pool.map(receive_until_closed, silent))
        if whole:
            problem = f"{whole} of 30 visitors who read too late got everything"
    for visitor in silent:
        visitor.close()
    server.process.send_signal(signal.SIGTERM)
    return server.end() or problem


def unsent_by_system(server):
    """The connections that the server has open, by the number of the visitor, with how much the system still holds for each.
    None if the server doesn't listen any more. The second value is what the system said."""
    if MAC:
        command = ["lsof", "-nP", "-a", "-p", str(server.process.pid), "-iTCP", "-Tq", "-FnT"]
        found = subprocess.run(command, capture_output=True, text=True).stdout
        sizes = re.findall(r"->\S+:(\d+)\n(?:T.*\n)*?TQS=(\d+)", found)
        listens = f"n127.0.0.1:{server.port}\n" in found
        return {int(port): int(size) for port, size in sizes} if listens else None, found
    found = "".join(open(name).read() for name in ("/proc/net/tcp", "/proc/net/tcp6") if os.path.exists(name))
    # The number of the server, the one of the visitor, the state, and the bytes that nobody has taken yet. A connection that the
    # server has closed isn't in the state 01 any more.
    lines = re.findall(r"^ *\d+: \w+:(\w+) \w+:(\w+) (\w+) (\w+):", found, re.M)
    here = [(int(port, 16), state, int(size, 16)) for at, port, state, size in lines if int(at, 16) == server.port]
    listens = any(state == "0A" for _, state, _ in here)
    return {port: size for port, state, size in here if state == "01"} if listens else None, found


def closed_in_time(server, visitors, limit):
    """Waits until the server has closed all connections. As in the server, the time starts again for a connection if the
    system takes 64 KB more. macOS sometimes takes 1 MB more after 6 seconds, although nobody reads."""
    numbers = {visitor.getsockname()[1]: visitor for visitor in visitors}
    taken = {}
    while True:
        unsent, found = unsent_by_system(server)
        now = time.monotonic()
        # The server still listens. Otherwise the system gave no answer, and that doesn't mean that all are closed.
        if unsent is None:
            return f"the system doesn't show the server any more: {found[:300]}"
        unsent = {port: size for port, size in unsent.items() if port in numbers}
        if not taken and len(unsent) != len(visitors):
            return f"the system shows {len(unsent)} of {len(visitors)} connections at the beginning: {found[:300]}"
        if not unsent:
            return None
        for port, size in unsent.items():
            size += struct.unpack("i", fcntl.ioctl(numbers[port], termios.FIONREAD, bytes(4)))[0]
            before, since = taken.setdefault(port, (size, now))
            if size - before >= 65536:
                taken[port] = size, now
            elif now - since > limit:
                return f"{len(unsent)} of 30 connections were still open {limit} seconds after the last 64 KB, although nobody read"
        time.sleep(0.2)


def some_read_late(program):
    limit, size, want = 30, 8_000_000, some_bytes(8_000_000)
    large = f"GET /large/{size} HTTP/1.0\r\n\r\n".encode()
    server = RunningServer(program, write=limit * 1000, tasks=5)
    start, problem = time.monotonic(), None
    late = [server.connect() for _ in range(8)]
    for visitor in late:
        visitor.sendall(large)
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        time.sleep(limit / 5)
        begin = time.monotonic()
        got = list(pool.map(receive_until_closed, late))
        # Otherwise this program was too slow itself.
        if begin - start < limit / 2 and any(answer.partition(b"\r\n\r\n")[2] != want for answer in got):
            problem = f"somebody who reads late got only {min(map(len, got))} bytes"
        # Now the server has to stop while some still have to read.
        for visitor in late:
            visitor.close()
        last = [server.connect() for _ in range(8)]
        for visitor in last:
            visitor.sendall(large)
        firsts = [visitor.recv(1000) for visitor in last]
        time.sleep(0.2)
        server.process.send_signal(signal.SIGTERM)
        time.sleep(0.5)
        got = [first + rest for first, rest in zip(firsts, pool.map(receive_until_closed, last))]
        if any(answer.partition(b"\r\n\r\n")[2] != want for answer in got):
            problem = problem or f"at a stop, somebody got only {min(map(len, got))} bytes"
    for visitor in last:
        visitor.close()
    return server.end() or problem


def waiting_limit(program):
    """All answers that wait because nobody reads them have a limit together. Above it, new large ones become a 503, and
    after 2 seconds, those who have read nothing lose theirs. Somebody who reads gets everything, and those who need the
    most memory together lose something first."""
    with concurrent.futures.ThreadPoolExecutor(10) as pool:
        tasks = [pool.submit(part, program) for part in (large_answers_wait, small_answers_wait, requests_wait,
                                                        slow_uploads_stay, slow_download_stays, few_bytes_hold_nothing,
                                                        finished_gives_room, next_in_two_parts)]
        tasks += [pool.submit(whole_or_refused, program, *case) for case in ((0, 50_001_000), (400, 50_125_600))]
        return next((task.result() for task in tasks if task.result()), None)


def large_answers_wait(program):
    # The system takes smaller ones completely sometimes, although nobody reads, and then they don't wait.
    size = 8_000_000
    large, huge = (f"GET /large/{n} HTTP/1.0\r\n\r\n".encode() for n in (size, 60_000_000))
    normal, want, problem = b"GET /echo/b HTTP/1.0\r\n\r\n", some_bytes(size), None
    server = RunningServer(program, waiting=50_000_000)
    # One that is larger than the limit still goes out if no other waits.
    if len(server.ask(huge).partition(b"\r\n\r\n")[2]) != 60_000_000:
        problem = "an answer that is larger than the limit didn't arrive, although no other waited"

    def ask_silently(count):
        """Asks for so many large answers without reading them, and returns the visitors and how many got a 503."""
        visitors = [server.connect() for _ in range(count)]
        for visitor in visitors:
            visitor.sendall(large)
        return visitors, sum(visitor.recv(12)[9:] == b"503" for visitor in visitors)

    start = time.monotonic()
    silent, refused = ask_silently(20)
    # 6 have room. If this program is so slow that the first ones have been silent for long enough, more get in.
    if time.monotonic() - start < 1.9 and refused != 14:
        problem = problem or f"{refused} of 20 large answers were refused instead of 14"
    if not server.ask(normal).endswith(b"GET b  127.0.0.1 0\n"):
        problem = problem or "a wrong small answer while too many large ones wait"
    time.sleep(max(0, start + 3 - time.monotonic()))
    # These take the place of those who have been silent. They read, so they get everything.
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for _ in range(3):
            got = list(pool.map(server.ask, [large] * 4))
            if any(answer.partition(b"\r\n\r\n")[2] != want for answer in got):
                problem = problem or f"somebody who reads got only {min(map(len, got))} bytes while others are silent"
    more, _ = ask_silently(6)
    # At least some of the first ones have lost their answers for these, and all others get theirs.
    with concurrent.futures.ThreadPoolExecutor(20) as pool:
        lost = sum(len(got) < size for got in pool.map(receive_until_closed_or_quiet, silent))
    if lost <= refused:
        problem = problem or "nobody who was silent has lost an answer"
    # When they leave, there is room again.
    for visitor in silent + more:
        visitor.close()
    time.sleep(0.5)
    last, refused = ask_silently(3)
    if refused:
        problem = problem or "there is no room again after the others have left"
    for visitor in last:
        visitor.close()
    return server.stop() or problem


def slow_uploads_stay(program):
    # They have waited for longer than the large answers that nobody reads, but they need much less memory.
    server = RunningServer(program, waiting=50_000_000)
    slow = [server.connect() for _ in range(10)]
    for visitor in slow:
        visitor.sendall(b"POST /echo/a HTTP/1.1\r\nhost: a\r\nconnection: close\r\ncontent-length: 40000\r\n\r\n" + b"x" * 20_000)
    others = []
    # 6 have room. The last 4 only get some when the server drops something.
    for count in (6, 4):
        for _ in range(count):
            others.append(server.connect())
            others[-1].sendall(b"GET /large/8000000 HTTP/1.0\r\n\r\n")
        time.sleep(2.5)
    arrived = 0
    for visitor in slow:
        try:
            visitor.sendall(b"x" * 20_000)
            arrived += receive_until_closed(visitor)[9:12] == b"200"
        except OSError:
            pass  # The server has dropped it.
    for visitor in slow + others:
        visitor.close()
    return server.stop() or (None if arrived == 10 else f"only {arrived} of 10 slow uploads arrived while others read nothing")


def slow_download_stays(program):
    # The same the other way round: 62 smaller answers that nobody reads need more memory than this large one. With 250 of
    # 60 KB, two of these tests at once fill the memory that macOS has for all connections. When the 62 come, only the
    # download has been silent for 2 seconds, and it must not lose its place because of that. When the 15 come, the 62 have
    # been silent too.
    server = RunningServer(program, waiting=20_000_000)
    size, others = 8_000_000, []
    with server.connect() as slow:
        slow.sendall(f"GET /large/{size} HTTP/1.0\r\n\r\n".encode())
        got = slow.recv(100_000)
        time.sleep(2.5)
        for count in (62, 15):
            for _ in range(count):
                others.append(server.connect())
                others[-1].sendall(b"GET /large/240000 HTTP/1.1\r\nhost: a\r\n\r\n" * 38)
            time.sleep(2.5)
        got += receive_all(slow)
    for visitor in others:
        visitor.close()
    is_whole = got.partition(b"\r\n\r\n")[2] == some_bytes(size)
    return server.stop() or (None if is_whole else f"a slow download got only {len(got)} bytes while others read nothing")


def few_bytes_hold_nothing(program):
    # Somebody who reads a few bytes now and then is as silent as somebody who reads nothing. When another visitor needs the
    # room, they lose it after 2 seconds. This time begins when the memory is full, and on a busy computer that can take.
    server = RunningServer(program, waiting=20_000_000)
    others = [server.connect() for _ in range(100)]
    for visitor in others:
        visitor.sendall(b"GET /large/240000 HTTP/1.1\r\nhost: a\r\n\r\n" * 38)
    # A Mac has little memory for all its connections together. If other checks need it, this takes until they are done.
    end = time.monotonic() + 100
    while b" 503 " not in server.ask(b"GET /large/240000 HTTP/1.0\r\n\r\n")[:20]:
        if time.monotonic() > end:
            # While they are connected, the server waits for them for 5 minutes, and then that is what it says.
            for visitor in others:
                visitor.close()
            return server.stop() or "100 visitors with large answers don't fill the memory"
        time.sleep(0.05)
    for _ in range(6):
        time.sleep(0.5)
        for visitor in others:
            visitor.recv(100)
    got = server.ask(b"GET /large/8000000 HTTP/1.0\r\n\r\n")
    for visitor in others:
        visitor.close()
    is_whole = got.partition(b"\r\n\r\n")[2] == some_bytes(8_000_000)
    return server.stop() or (None if is_whole else f"no room next to visitors who read a few bytes: {got[:60]}")


def taken_in_two_steps():
    """Returns a size that the system doesn't take at once from a server, but 2 seconds later, although nobody reads. Linux
    does that. Elsewhere it is a size that waits."""
    with socket.create_server(("127.0.0.1", 0)) as listener, socket.socket() as visitor:
        visitor.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 65536)
        visitor.connect(listener.getsockname())
        server, _ = listener.accept()
        with server:
            server.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            server.setblocking(False)
            taken, steps = 0, []
            for wait in (0, 2):
                time.sleep(wait)
                try:
                    while True:
                        taken += server.send(bytes(8_000_000))
                except BlockingIOError:
                    steps.append(taken)
    return (steps[0] + steps[1]) // 2


def finished_gives_room(program):
    # The system takes the end of these answers by itself after 2 seconds. Their memory is free then, so somebody else can
    # have the room, also while the next function of these visitors still runs.
    size, count, want = taken_in_two_steps(), 8, some_bytes(1_500_000)
    server = RunningServer(program, waiting=count * (size + 400) + 200_000)
    others = [server.connect() for _ in range(count)]
    for visitor in others:
        visitor.sendall(f"GET /large/{size} HTTP/1.1\r\nhost: a\r\n\r\nGET /slow/6000 HTTP/1.1\r\nhost: a\r\n\r\n".encode())
    time.sleep(3)
    got = server.ask(b"GET /large/1500000 HTTP/1.0\r\n\r\n")
    for visitor in others:
        visitor.close()
    problem = None if got.partition(b"\r\n\r\n")[2] == want else f"no room behind {count} finished answers of {size} bytes: {got[:40]}"
    return server.stop() or problem


def next_in_two_parts(program):
    # A visitor alone has room for a large answer, and after it for the first part of the next request.
    size = taken_in_two_steps()
    server = RunningServer(program, waiting=size + 12_000)
    with server.connect() as visitor:
        visitor.sendall(f"GET /large/{size} HTTP/1.1\r\nhost: a\r\n\r\n".encode() +
                        b"GET /echo/b HTTP/1.1\r\nhost: a\r\nconnection: close\r\nx-long: " + b"y" * 7000)
        time.sleep(3)
        try:
            visitor.sendall(b"\r\n\r\n")
        except OSError:
            pass  # The server has ended the connection, and what has arrived says why.
        got = receive_until_closed(visitor)
    codes = re.findall(rb"HTTP/1\.1 (\d+)", got)
    return server.stop() or (None if codes == [b"200"] * 2 else f"a request in two parts behind an answer of {size} bytes: {codes}")


def whole_or_refused(program, behind, limit):
    """The headers count, and the requests that have already come behind it. So nine of these large answers have room, and
    the tenth becomes a 503 and never a part of an answer."""
    small = b"GET /echo/b HTTP/1.1\r\nhost: a\r\n\r\n"
    problem = None
    server = RunningServer(program, waiting=limit)
    visitors = [server.connect() for _ in range(10)]
    for visitor in visitors:
        visitor.sendall(b"GET /large/5000000 HTTP/1.1\r\nhost: a\r\n\r\n" + small * behind)
    time.sleep(0.5)
    with concurrent.futures.ThreadPoolExecutor(10) as pool:
        got = list(pool.map(receive_until_closed_or_quiet, visitors))
    codes = collections.Counter(answer[9:12] for answer in got)
    cut_off = sum(answer[9:12] == b"200" and answer.count(b"HTTP/1.1 200") != behind + 1 or
                  answer[9:12] == b"200" and len(answer) < 5_000_000 for answer in got)
    if cut_off or codes[b"200"] < 9:
        problem = f"{cut_off} of 10 large answers with {behind} requests behind them ended in the middle, {dict(codes)}"
    for visitor in visitors:
        visitor.close()
    return server.stop() or problem


def small_answers_wait(program):
    # Small answers count too, as soon as they have to wait. Here each visitor has one with 60 KB, and 16 have room.
    normal = b"GET /echo/b HTTP/1.0\r\n\r\n"
    problem = None
    server = RunningServer(program, waiting=1_000_000)
    visitors = [server.connect() for _ in range(40)]
    for visitor in visitors:
        visitor.sendall(b"GET /large/60000 HTTP/1.1\r\nhost: a\r\n\r\n" * 150)
    time.sleep(1)
    if not server.ask(normal).endswith(b"GET b  127.0.0.1 0\n"):
        problem = "a wrong small answer while too many small ones wait"
    with concurrent.futures.ThreadPoolExecutor(40) as pool:
        whole = sum(len(got) > 150 * 60_000 for got in pool.map(receive_until_closed_or_quiet, visitors))
    # Those who are read here stop waiting, and then others have room.
    if not 10 <= whole < 40:
        problem = problem or f"{whole} of 40 visitors who began to read late got all small answers"
    for visitor in visitors:
        visitor.close()
    return server.stop() or problem


def requests_wait(program):
    """Parts of requests count too. 22 of 40 large ones have room, and a normal request in two parts always has. If the server
    is slow because others keep the computer busy, some of the 22 can be done before it reads the last ones, and then there
    is room for more. So one good round of three is enough. If all three took too long, the number isn't known."""
    wrong = None
    for count in range(1, 4):
        problem, is_sure = requests_wait_once(program)
        if is_sure:
            return problem
        print(f"[NOTE] requests_wait, round {count} of 3 doesn't count: {problem or 'it took too long'}", flush=True)
        wrong = wrong or problem
    if not wrong:
        print("[NOTE] requests_wait: NOT CHECKED how many have room, all rounds took too long", flush=True)
    return wrong


def requests_wait_once(program):
    """Returns what is wrong, and whether that is sure."""
    problem = None
    server = RunningServer(program, waiting=20_000_000)
    start = time.monotonic()
    visitors = [server.connect() for _ in range(40)]
    for visitor in visitors:
        try:
            visitor.sendall(b"POST /echo/a HTTP/1.1\r\nhost: a\r\nconnection: close\r\ncontent-length: 1000000\r\n\r\n" + b"x" * 900_000)
        except OSError:
            pass  # It has got its 503 already.
    with server.connect() as visitor:
        visitor.sendall(b"GET /echo/b HT")
        time.sleep(0.2)
        visitor.sendall(b"TP/1.0\r\n\r\n")
        if not receive_all(visitor).endswith(b"GET b  127.0.0.1 0\n"):
            problem = "a wrong answer to a request in two parts while too many others wait"
    # The others must not get their room back before these 18 have been refused.
    until = time.monotonic() + 1
    while len(select.select(visitors, [], [], 0)[0]) < 18 and time.monotonic() < until:
        time.sleep(0.01)
    # After 2 seconds, the server can take the room of those who were silent.
    is_soon = time.monotonic() - start < 1.9
    codes = collections.Counter()
    for visitor in visitors:
        try:
            visitor.sendall(b"x" * 100_000)
        except OSError:
            pass
        codes[receive_until_closed(visitor)[9:12]] += 1
        visitor.close()
    # A 503 can get lost if the server closes the connection while this program still sends.
    problem = server.stop() or problem
    if problem:
        return problem, True
    if is_soon and codes[b"200"] != 22 or not codes[b"503"]:
        return f"40 large requests that waited got {dict(codes)} instead of 22 with 200", False
    return None, is_soon


def trickled_requests(program):
    """Somebody who sends one byte now and then can't keep the room for others. An upload that is really slow arrives
    if there is room."""
    head = b"POST /echo/a HTTP/1.1\r\nhost: a\r\nconnection: close\r\ncontent-length: %d\r\n\r\n"

    def upload_slowly():
        server = RunningServer(program, waiting=50_000_000)
        with server.connect() as visitor:
            visitor.sendall(head % 100_000)
            for _ in range(20):
                visitor.sendall(b"x" * 5000)
                time.sleep(0.2)
            got = receive_until_closed(visitor)
        return server.stop() or (None if got[9:12] == b"200" else f"a slow upload got {got[:40]}")

    def trickle():
        server = RunningServer(program, waiting=50_000_000)
        visitors = [server.connect() for _ in range(70)]
        for i in range(3):
            for visitor in visitors:
                try:
                    visitor.sendall(b"x" if i else head % 1_000_000 + b"x" * 900_000)
                except OSError:
                    pass  # It has got its 503 already.
            time.sleep(1.5)
        codes = collections.Counter()
        for _ in range(20):
            answer = server.ask(b"GET /large/1000000 HTTP/1.0\r\n\r\n")
            codes[answer[9:12] if len(answer) > 1_000_000 or answer[9:12] != b"200" else b"cut off"] += 1
        for visitor in visitors:
            visitor.close()
        wrong = codes != {b"200": 20} and f"20 answers got {dict(codes)} while others send one byte now and then"
        return server.stop() or wrong or None

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        tasks = [pool.submit(upload_slowly), pool.submit(trickle)]
        return next((task.result() for task in tasks if task.result()), None)


def receive_until_closed_or_quiet(visitor):
    """What arrives until the end, or until nothing has come for 3 seconds."""
    got, before = bytearray(), visitor.gettimeout()
    visitor.settimeout(3)
    try:
        while part := visitor.recv(1_000_000):
            got += part
    except OSError:
        pass
    visitor.settimeout(before)
    return bytes(got)


def receive_until_closed(visitor):
    """What arrives until the end, also if the other side has thrown the rest away."""
    got = bytearray()
    try:
        while part := visitor.recv(1_000_000):
            got += part
    except OSError:
        pass
    return bytes(got)


def stop_after_empty_lines(program):
    """Somebody who has only sent an empty line has no request, so the server doesn't wait for one when it stops."""
    server = RunningServer(program, shutdown=20_000)
    visitors = [server.connect() for _ in range(20)]
    server.count()
    # It finds the empty lines and the signal at the same time.
    server.process.send_signal(signal.SIGSTOP)
    for visitor in visitors:
        visitor.sendall(b"\r\n")
    time.sleep(0.2)
    server.process.send_signal(signal.SIGTERM)
    server.process.send_signal(signal.SIGCONT)
    problem = server.end()
    for visitor in visitors:
        visitor.close()
    return problem


def last_answers_at_stop(program):
    """Visitors have 1 second to read their last answer, also if the server has to stop in this time."""
    want = some_bytes(300_000)
    for _ in range(20):
        server = RunningServer(program)
        visitors, got = [server.connect() for _ in range(10)], []
        start = time.monotonic()
        for visitor in visitors:
            visitor.sendall(b"GET /large/300000 HTTP/1.0\r\n\r\n")
        firsts = [visitor.recv(1000) for visitor in visitors]
        time.sleep(0.2)
        server.process.send_signal(signal.SIGTERM)
        time.sleep(0.1)
        for first, visitor in zip(firsts, visitors):
            try:
                # If the connection is closed already, this makes the system throw away what they haven't read.
                visitor.sendall(b"x")
                time.sleep(0.01)
                got.append(first + receive_all(visitor))
            except OSError as err:
                got.append(str(err).encode())
        took = time.monotonic() - start
        for visitor in visitors:
            visitor.close()
        problem = server.end()
        if problem:
            return problem
        if all(answer.partition(b"\r\n\r\n")[2] == want for answer in got):
            return None
        # Otherwise this program was too slow itself.
        if took < 0.9:
            return f"the server stopped, and visitors got only {sorted(map(len, got))} bytes of their last answer"
    return "the computer is too busy for this test"


def resident_bytes(pid):
    if sys.platform == "linux":
        with open(f"/proc/{pid}/statm") as f:
            return int(f.read().split()[1]) * os.sysconf("SC_PAGE_SIZE")
    return int(subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout) * 1024


def rude_visitors(program, seed):
    """Visitors who leave at any time, and some who don't send HTTP. The others still have to get their answers."""
    rng = random.Random(seed)
    server = RunningServer(program)
    bad = []

    def leaves(seed):
        own = random.Random(seed)
        with server.connect() as visitor:
            if own.random() < 0.5:
                # Ends the connection in a way that the other side gets an error.
                visitor.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            request = own.choice([b"GET /large/3000000 HTTP/1.1\r\nhost: a\r\n\r\n", b"GET /shared HTTP/1.1\r\nhost: a\r\n\r\n", b"GET /slow/20 HTTP/1.1\r\nhost: a\r\n\r\n", own.randbytes(200)])
            try:
                visitor.sendall(request[: own.randrange(len(request) + 1)] if own.random() < 0.5 else request)
                if own.random() < 0.5:
                    # If the request isn't complete, no answer comes.
                    visitor.settimeout(0.5)
                    visitor.recv(own.choice([1, 1000, 100_000]))
            except OSError:
                pass

    def stays(size):
        got = server.ask(f"GET /{f'large/{size}' if size else 'shared'} HTTP/1.0\r\n\r\n".encode())
        if got.split(b"\r\n\r\n", 1)[1] != some_bytes(size or SHARED_BYTES):
            bad.append(f"a wrong answer for {size} bytes")

    with concurrent.futures.ThreadPoolExecutor(20) as pool:
        jobs = [pool.submit(leaves, rng.random()) for _ in range(150)]
        jobs += [pool.submit(stays, rng.choice([0, 1, 70_000, 2_000_000])) for _ in range(30)]
        for job in jobs:
            job.result()
    # Somebody who waits until the server says that it wants the body.
    with server.connect() as visitor:
        visitor.sendall(b"POST /echo/a HTTP/1.1\r\nhost: a\r\nexpect: 100-continue\r\nconnection: close\r\ncontent-length: 2\r\n\r\n")
        if visitor.recv(1000) != b"HTTP/1.1 100 Continue\r\n\r\n":
            bad.append("it doesn't ask for the body")
        visitor.sendall(b"hi")
        if not receive_all(visitor).endswith(b"POST a  127.0.0.1 2\nhi"):
            bad.append("a wrong answer after it asked for the body")
    for request, status in [(b"\0\r\n\r\n", b"400"), (b"GET / HTTP/2.0\r\n\r\n", b"505"), (b"POST / HTTP/1.0\r\ncontent-length: 1048577\r\n\r\n", b"413")]:
        got = server.ask(request)
        if not got.startswith(b"HTTP/1.1 " + status) or not DATE.search(got) or b"connection: close" not in got:
            bad.append(f"{request} got {got}")
    # Somebody who hangs up. The server has to end the connection too, and not look for more again and again.
    for sent in (b"", b"GET /echo/a HT", b"POST /echo/a HTTP/1.1\r\nhost: a\r\ncontent-length: 5\r\n\r\nab"):
        with server.connect() as visitor:
            visitor.sendall(sent)
            visitor.shutdown(socket.SHUT_WR)
            try:
                got = receive_all(visitor)
            except OSError as e:
                got = e
        if got != b"":
            bad.append(f"somebody who sent {sent} and hung up got {got}")
    if server.ask(b"GET /dated HTTP/1.0\r\n\r\n") != b"HTTP/1.1 204 No Content\r\ndate: yesterday\r\nconnection: close\r\n\r\n":
        bad.append("a wrong answer from a function with its own date")
    # The server keeps the text of the date for a second. It has to be right again after that.
    with server.connect() as visitor:
        for _ in range(3):
            before = int(time.time())
            visitor.sendall(b"GET /echo/a HTTP/1.1\r\nhost: a\r\n\r\n")
            found = DATE.search(visitor.recv(1000))
            date = found and email.utils.parsedate_to_datetime(found[0][6:].decode().strip()).timestamp()
            if not found or not before <= date <= time.time():
                bad.append(f"the date is {found and found[0]}, but the request was sent at {before}")
            time.sleep(1.1)
    problem = server.stop()
    return problem or ("\n".join(bad)[:3000] if bad else None)


def crowded_server(program):
    """More visitors than the server can have open files. It has to go on when they have left."""
    server = RunningServer(program, files=30)
    visitors = []

    def enter():
        try:
            visitors.append(server.connect())
            visitors[-1].sendall(b"GET /echo/a HTTP/1.1\r\nhost: a\r\n\r\n")
        except OSError:
            pass

    for _ in range(60):
        enter()
    # Now one leaves and another one comes, again and again. So there is room for a moment, and then none.
    for _ in range(150):
        if visitors:
            visitors.pop(0).close()
        enter()
        time.sleep(0.01)
    for visitor in visitors:
        visitor.close()
    works = False
    for _ in range(200):
        try:
            works = server.ask(b"GET /echo/a HTTP/1.0\r\n\r\n").endswith(b"GET a  127.0.0.1 0\n")
        except OSError:
            pass
        if works:
            break
        time.sleep(0.1)
    server.process.send_signal(signal.SIGTERM)
    try:
        _, err = server.process.communicate(timeout=310)
    except subprocess.TimeoutExpired:
        server.process.kill()
        return "it doesn't stop"
    if not works:
        return f"it doesn't answer any more\n{err[:2000]}"
    if server.process.returncode != 0 or not re.fullmatch(r"(the server can't take new connections: .*\n)+", err):
        return f"exit {server.process.returncode}\n{err[:2000]}"
    # It says it once a minute, also if it could take somebody in between.
    if err.count("\n") > 2:
        return f"it repeats the same message\n{err[:2000]}"
    return None


def memory_after_crashes(program):
    """What a function owned has to be given back after a crash, also when the program is optimized."""
    server = RunningServer(program)
    body = b"a" * 200_000

    def crash(way):
        got = server.ask(f"POST /crash/{way} HTTP/1.1\r\nhost: a\r\ncontent-length: {len(body)}\r\n\r\n".encode() + body)
        return None if got.startswith(b"HTTP/1.1 500 ") else f"{way} got {got}"

    def crash_all(count):
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            return [problem for problem in pool.map(crash, ["index", "text", "deep", "later"] * count) if problem]

    # The first ones also need memory that is used again.
    bad = crash_all(10)
    before = resident_bytes(server.process.pid)
    bad += crash_all(100)
    more = resident_bytes(server.process.pid) - before
    if more > 20_000_000:
        bad.append(f"400 crashes, each with a request of {len(body)} bytes, need {more} bytes")
    server.ask(b"POST /stop HTTP/1.0\r\n\r\n")
    server.process.communicate(timeout=310)
    return "\n".join(bad)[:3000] or None


def crashing_pages(program):
    """Functions with a mistake that the program notices. Only their own visitors get to know, and the server goes on."""
    server = RunningServer(program)
    bad = []
    error = server_answer("500 Internal Server Error", b"500 Internal Server Error\n", False)
    # The message of each, and how many visitors see it.
    ways = {"index": "index 3, len 3", "zero": "by zero", "text": "text part out of bounds: 0..", "assert": "a wrong count", "later": "index 3, len 3", "deep": "text part out of bounds: 0.."}

    def ask(way, method):
        body = b"" if method == "GET" else b"content-length: 0\r\n"
        request = f"{method} /crash/{way}?a=1 HTTP/1.1\r\nhost: a\r\n".encode() + body + b"\r\n"
        # What comes after a crash on the same connection is not answered.
        got = DATE.sub(b"DATE\r\n", server.ask(request + b"GET /echo/a HTTP/1.0\r\n\r\n"))
        want = error if method != "HEAD" else error.partition(b"\r\n\r\n")[0] + b"\r\n\r\n"
        if got != want:
            bad.append(f"{method} {way} got {got}")

    def others(name):
        got = server.ask(f"GET /echo/{name} HTTP/1.1\r\nhost: a\r\n\r\nGET /slow/20 HTTP/1.0\r\n\r\n".encode())
        if f"GET {name}  127.0.0.1 0".encode() not in got or not got.endswith(b"finished\n"):
            bad.append(f"somebody else got {got}")

    def send_json(body, want):
        """`data.set("seen", ..)` works for an object, and stops the function for everything else that a visitor sends."""
        got = server.ask(f"POST /crash/json HTTP/1.0\r\ncontent-length: {len(body)}\r\n\r\n{body}".encode())
        status, text = got.partition(b"\r\n")[0], got.partition(b"\r\n\r\n")[2]
        if want is None and b" 500 " not in status or want is not None and (b" 200 " not in status or text != want.encode()):
            bad.append(f"{body} got {got}")

    wrong_kinds = ["[1, 2]", "[]", "5", '"text"', "true"]
    with concurrent.futures.ThreadPoolExecutor(20) as pool:
        jobs = [pool.submit(ask, way, method) for way in ways for method in ("GET", "HEAD", "POST") for _ in range(5)]
        jobs += [pool.submit(send_json, body, None) for body in wrong_kinds for _ in range(3)]
        jobs += [pool.submit(send_json, '{"a": [1]}', '{"a":[1],"seen":10}') for _ in range(15)]
        jobs += [pool.submit(send_json, "null", '{"seen":4}') for _ in range(5)]
        jobs += [pool.submit(others, f"a{i}") for i in range(60)]
        for job in jobs:
            job.result()
    # A function can also catch a panic itself. Then its visitor gets a normal answer.
    if not server.ask(b"GET /crash/caught HTTP/1.0\r\n\r\n").endswith(b"\r\n\r\ntrue"):
        bad.append("a function can't catch a panic itself")
    before = server.count()
    if server.count() != before + 1:
        bad.append("the server doesn't count any more")
    server.ask(b"POST /stop HTTP/1.0\r\n\r\n")
    _, err = server.process.communicate(timeout=310)
    if server.process.returncode != 1:
        bad.append(f"the exit code is {server.process.returncode} after a crash")
    # The memory checkers also end the program with 1.
    if "Sanitizer" in err or "runtime error" in err:
        bad.append(f"a memory checker found something: {err[-2500:]}")
    # 15 visitors for each way, and the one that was caught.
    if (count := len(re.findall(r"^ +--> .*fuzz_server\.kr:\d+:\d+$", err, re.M))) != 15 * len(ways) + 1:
        bad.append(f"{count} messages say where it was: {err[-1500:]}")
    # With the wrong JSON, the library stops. A debug build also says who called it.
    in_json = r"^ +--> std/json/json\.kr:\d+:\d+$"
    if "called by" in err:
        in_json = in_json[:-1] + r"\n +in .*wrong_kind\n +called by .*Json\.set at .*\n +called by crash at .*fuzz_server\.kr:\d+:\d+$"
    if (count := len(re.findall(in_json, err, re.M))) != 3 * len(wrong_kinds):
        bad.append(f"{count} messages say where the library stopped: {err[-1500:]}")
    of_json = [f"`set` needs an object, but this JSON is {kind}" for kind in ("an array", "a number", "a text", "true or false")]
    bad += [f"no message has {text!r}: {err[-1500:]}" for text in [*ways.values(), *of_json] if text not in err]
    # While a `Mutex` is locked, what is in it can be half changed. So this ends the program.
    server = RunningServer(program)
    got = server.ask(b"GET /crash/locked HTTP/1.0\r\n\r\n")
    server.process.communicate(timeout=310)
    if got or server.process.returncode == 0:
        bad.append(f"after a crash with a locked mutex it goes on: {got}, {server.process.returncode}")
    return "\n".join(bad)[:3000] or None


def stopping_server(program, quick):
    """A server that is asked to stop while visitors are connected."""
    server = RunningServer(program)
    bad = []
    quiet, waiting, busy, line, only_line, late = (server.connect() for _ in range(6))
    waiting.sendall(b"GET /echo/a HTTP/1.1\r\nhost: a\r\n\r\n")
    if not waiting.recv(1000):
        bad.append("no answer")
    line.sendall(LINE_AFTER_BODY)
    if DATE.sub(b"DATE\r\n", line.recv(1000)) != ANSWER_BEFORE_LINE:
        bad.append("a wrong answer before an empty line")
    only_line.sendall(b"\r\n")
    # The server can't send all of the first response, so the second request has to wait.
    before = server.count()
    late.sendall(b"GET /large/8000000 HTTP/1.1\r\nhost: a\r\n\r\nGET /echo/b HTTP/1.1\r\nhost: a\r\n\r\n")
    server.wait_for_function(before)
    before = server.count()
    busy.sendall(b"GET /slow/5000 HTTP/1.1\r\nhost: a\r\n\r\nGET /echo/b HTTP/1.1\r\nhost: a\r\n\r\n")
    # The function counts as used before it waits.
    server.wait_for_function(before)
    started = time.monotonic()
    server.process.send_signal(signal.SIGTERM)
    got = DATE.sub(b"DATE\r\n", receive_all(busy))
    if got != server_answer("200 OK", b"finished\n", False):
        bad.append(f"somebody who was served got {got}")
    if any(receive_all(visitor) for visitor in (quiet, waiting, line, only_line)):
        bad.append("somebody got an answer without a request")
    got = receive_all(late)
    if len(got) < 8_000_000 or b"GET b" in got:
        bad.append(f"somebody who asked for a large response got {len(got)} bytes, and at the end {got[-20:]}")
    for visitor in (quiet, waiting, busy, line, only_line, late):
        visitor.close()
    problem = server.end()
    # Connections that nobody uses must not hold it up.
    if time.monotonic() - started > 60:
        bad.append("it took too long")
    try:
        server.connect().close()
        bad.append("it still takes visitors")
    except OSError:
        pass
    # Requests that have arrived before the server knows that it has to stop. They still get an answer.
    server = RunningServer(program)
    visitors = [server.connect() for _ in range(60)]
    ask = b"GET /echo/a HTTP/1.1\r\nhost: a\r\n\r\n"
    for visitor in visitors[:30]:
        visitor.sendall(ask)
        if not visitor.recv(1000):
            bad.append("no answer")
    # The server takes the connections in order, so now it has all of them.
    server.count()
    time.sleep(0.2)
    server.process.send_signal(signal.SIGSTOP)
    for visitor in visitors:
        visitor.sendall(ask)
    wait_for_arrival(visitors)
    server.process.send_signal(signal.SIGTERM)
    server.process.send_signal(signal.SIGCONT)
    # It can also answer before it gets the signal.
    want = [server_answer("200 OK", b"GET a  127.0.0.1 0\n", stays) for stays in (True, False)]
    answers = []
    for visitor in visitors:
        with visitor:
            try:
                answers.append(DATE.sub(b"DATE\r\n", receive_all(visitor)))
            except OSError as e:
                answers.append(repr(e))
    wrong = [answer for answer in answers if answer not in want]
    if wrong:
        bad.append(f"{len(wrong)} of {len(answers)} requests from before the end got {wrong[0]}")
    problem = problem or server.end()
    # Without any time for the others, connections without a request are still no problem. A computer that is
    # busy with other things can make it late, but not often.
    ends = []
    for _ in range(6):
        server = RunningServer(quick, shutdown=0)
        visitors = [server.connect() for _ in range(20)]
        server.count()
        ends.append(server.stop())
        for visitor in visitors:
            visitor.close()
    if sum(end is not None for end in ends) > 3:
        bad.append(f"it stopped with 20 quiet visitors and no time for others: {ends}")
    # If the time isn't enough, it says so.
    server = RunningServer(quick, shutdown=200)
    # That time only starts when somebody asks it to stop.
    time.sleep(1)
    before = server.count()
    with server.connect() as visitor:
        visitor.sendall(b"GET /slow/50000 HTTP/1.1\r\nhost: a\r\n\r\n")
        server.wait_for_function(before)
        server.process.send_signal(signal.SIGTERM)
        out, err = server.process.communicate(timeout=40)
    if server.process.returncode != 1 or err != "error: the server has stopped, but 200 ms weren't enough for all visitors, or for a task that a page has started\n":
        bad.append(f"exit {server.process.returncode}, {err}")
    return problem or ("\n".join(bad)[:3000] if bad else None)


def main():
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    args.add_argument("--kraken", default="kraken")
    args.add_argument("--seed", type=int, default=random.randrange(1 << 30))
    args.add_argument("--rounds", type=int, default=25, help="files of random steps (default 25)")
    jobs = max(2, (os.cpu_count() or 2) - 2)
    args.add_argument("--jobs", type=int, default=jobs, help=f"how many checks run side by side (default {jobs})")
    args = args.parse_args()
    kraken = shutil.which(args.kraken) or sys.exit(f"can't find {args.kraken}")
    kraken = os.path.abspath(kraken)
    started = time.monotonic()
    print(f"seed {args.seed}")

    modes = {"sanitized": SANITIZED, "fast": FAST, "debug": DEBUG}
    if MAC and shutil.which("leaks"):
        modes["leaks"] = PLAIN
    failed = 0
    with tempfile.TemporaryDirectory() as folder, concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        # The compiler adds the name of a library function that it left out, but needed after all (names::note_missed).
        missed = os.environ["KRAKEN_MISSED"] = os.path.join(folder, "missed.txt")
        jobs = {
            "format": pool.submit(tidy, kraken, ["fmt", "--check"]),
            "lint": pool.submit(tidy, kraken, ["lint"]),
            "Unicode tables": pool.submit(unicode_file),
            "who loses something first": pool.submit(who_loses_first, kraken, folder),
        }
        programs, builds = {}, {}
        for driver in DRIVERS:
            for mode, flags in modes.items():
                name = f"{driver}-{mode}"
                programs[name] = os.path.join(folder, name)
                source = os.path.join(HERE, f"fuzz_{driver}.kr")
                builds[name] = pool.submit(build, kraken, source, programs[name], flags)
            if copy := with_library(source, folder):
                programs[f"{driver}-library"] = os.path.join(folder, f"{driver}-library")
                builds[f"{driver}-library"] = pool.submit(build, kraken, copy, programs[f"{driver}-library"], SANITIZED)
        source = run_calls.copy_of_http(HERE, folder)
        jobs["format of fuzz_calls.txt"] = pool.submit(run_calls.is_tidy, kraken, source)
        for mode, flags in modes.items():
            name = f"calls-{mode}"
            programs[name] = os.path.join(folder, name)
            builds[name] = pool.submit(build, kraken, source, programs[name], flags)
        programs["checked"] = os.path.join(folder, "driver-checked")
        builds["checked"] = pool.submit(build_checked, kraken, folder, programs["checked"])
        for name in OTHER_REGEXES:
            programs[name] = os.path.join(folder, f"{name}-program")
            builds[name] = pool.submit(build_other_regex, kraken, folder, name, programs[name])
        for path in [*sorted(glob.glob(os.path.join(HERE, "test_*.kr"))), os.path.join(HERE, "main.kr")]:
            for mode, flags in modes.items():
                name = f"{os.path.basename(path)} ({mode})"
                jobs[name] = pool.submit(example, kraken, path, folder, mode, flags)
            if copy := with_library(path, folder):
                jobs[f"{os.path.basename(path)} (library)"] = pool.submit(example, kraken, copy, folder, "sanitized", SANITIZED)
        for name, code, want in sections(os.path.join(HERE, "refused.txt")):
            jobs[f"refused {name}"] = pool.submit(refused, kraken, folder, name, code, want)
        jobs |= {f"build {name}": job for name, job in builds.items()}
        concurrent.futures.wait(builds.values())
        # A program that couldn't be built counts as a failure. The others are still tested.
        tested = {
            d: [p for mode in ("sanitized", "fast", "debug", "library") if os.path.exists(p := programs.get(f"{d}-{mode}", ""))]
            for d in [*DRIVERS, "calls"]
        }
        regexes = [*tested["regex"], *(programs[name] for name in OTHER_REGEXES)]
        for i in range(args.rounds):
            jobs[f"random steps {i + 1}"] = pool.submit(fuzz, tested["driver"], args.seed + i)
            job = pool.submit(fuzz, tested["http"], args.seed + i, write_http, "http.txt")
            jobs[f"random HTTP {i + 1}"] = job
            job = pool.submit(fuzz, tested["calls"], args.seed + i, run_calls.write_calls, "calls.txt")
            jobs[f"random calls {i + 1}"] = job
        for i in range(args.rounds // 5 + 1):
            job = pool.submit(fuzz, tested["bytes"], args.seed + i, write_bytes, "bytes.txt")
            jobs[f"random bytes {i + 1}"] = job
            jobs[f"random docs {i + 1}"] = pool.submit(random_docs, tested["docs"], args.seed + i)
            job = pool.submit(fuzz, tested["csv"], args.seed + i, write_csv, "csv.txt")
            jobs[f"random CSV {i + 1}"] = job
            job = pool.submit(fuzz, tested["path"], args.seed + i, write_paths, "paths.txt")
            jobs[f"random paths {i + 1}"] = job
            job = pool.submit(fuzz, regexes, args.seed + i, write_regex, "regex.txt")
            jobs[f"random regexes {i + 1}"] = job
            job = pool.submit(fuzz, tested["json"], args.seed + i, write_texts, "texts.txt")
            jobs[f"random JSON {i + 1}"] = job
            jobs[f"random Markdown {i + 1}"] = pool.submit(markdown_pages, tested["markdown"], args.seed + i)
            job = pool.submit(random_website, programs["docs-fast"], tested["website"], args.seed + i)
            jobs[f"random website {i + 1}"] = job
        for i in range(args.rounds // 5 + 1):
            job = pool.submit(random_toml_files, tested["toml"], args.seed + i)
            jobs[f"random TOML {i + 1}"] = job
        for i in range(4):
            jobs[f"all short TOML files {i + 1}"] = pool.submit(toml_tables, tested["toml"], i, 4)
        jobs["odd characters in TOML"] = pool.submit(random_toml_files, tested["toml"], None)
        jobs["all short paths"] = pool.submit(fuzz, tested["path"], None, write_paths, "paths.txt")
        for name, make in [("all short CSV", short_files), ("long CSV", long_files)]:
            jobs[name] = pool.submit(fuzz, tested["csv"], make, write_csv, "csv.txt")
        jobs["all short regexes"] = pool.submit(fuzz, tested["regex"], short_regexes, write_regex, "regex.txt")
        jobs["all characters in regexes"] = pool.submit(fuzz, regexes, unicode_regexes, write_regex, "regex.txt")
        # The other builds are slower, and here only the time matters.
        jobs["hard regexes"] = pool.submit(slow_regexes, programs["regex-fast"])
        jobs["all short JSON"] = pool.submit(fuzz, tested["json"], None, write_texts, "texts.txt")
        jobs["long numbers in JSON"] = pool.submit(fuzz, [programs["json-fast"]], None, long_json_numbers, "texts.txt", 3)
        for program in tested["markdown"]:
            jobs[f"Markdown examples ({program.rsplit('-')[-1]})"] = pool.submit(markdown_examples, program)
        if os.path.exists(SUMMARY):
            jobs["real docs"] = pool.submit(real_docs, programs["docs-sanitized"])
            job = pool.submit(real_website, programs["docs-fast"], programs["website-sanitized"])
            jobs["real website"] = job
        else:
            print("docs and site aren't next to this folder, so the real pages are not checked")
        jobs["all lengths of bytes"] = pool.submit(fuzz, tested["bytes"], None, write_bytes, "bytes.txt")
        jobs["hard requests"] = pool.submit(random_website, programs["docs-fast"], tested["website"], None)
        jobs["wrong starts"] = pool.submit(wrong_starts, programs["website-sanitized"])
        fixed = [("every byte in HTTP", every_byte), ("wrong and too many headers", wrong_and_too_many)]
        fixed += [("long requests", long_requests), ("odd cookies and forms", odd_cookies_and_forms)]
        for name, make in fixed:
            jobs[name] = pool.submit(fuzz, tested["http"], make, write_http, "http.txt")
        for make in (run_calls.every_byte_in_an_answer, run_calls.long_answers, run_calls.odd_characters):
            name = make.__name__.replace("_", " ")
            jobs[name] = pool.submit(fuzz, tested["calls"], make, run_calls.write_calls, "calls.txt")
        # The other builds are slower, and here only the time matters.
        jobs["long lines"] = pool.submit(fuzz, [programs["calls-fast"]], run_calls.long_lines, run_calls.write_calls, "calls.txt", 1)
        for program in tested["server"]:
            kind = program.rsplit("-")[-1]
            for i in range(args.rounds // 10 + 1):
                jobs[f"random visitors {i + 1} ({kind})"] = pool.submit(random_visits, program, args.seed + i)
            jobs[f"crowded server ({kind})"] = pool.submit(crowded_server, program)
            jobs[f"slow visitors ({kind})"] = pool.submit(slow_visitors, program)
            jobs[f"steady visitor ({kind})"] = pool.submit(steady_visitor, program)
            jobs[f"steady visitor of a late server ({kind})"] = pool.submit(steady_visitor, program, True)
            if sys.platform == "linux":
                name = f"steady visitor with less room ({kind})"
                jobs[name] = pool.submit(steady_visitor, program, False, True)
            jobs[f"two slow answers ({kind})"] = pool.submit(two_slow_answers, program)
            jobs[f"stuck visitors ({kind})"] = pool.submit(stuck_visitors, program)
            jobs[f"unread replies ({kind})"] = pool.submit(unread_replies, program)
            jobs[f"limit for waiting answers ({kind})"] = pool.submit(waiting_limit, program)
            jobs[f"parts of requests that come very slowly ({kind})"] = pool.submit(trickled_requests, program)
            jobs[f"stop after empty lines ({kind})"] = pool.submit(stop_after_empty_lines, program)
            jobs[f"last answers at a stop ({kind})"] = pool.submit(last_answers_at_stop, program)
            jobs[f"crashing pages ({kind})"] = pool.submit(crashing_pages, program)
            jobs[f"quiet visitors ({kind})"] = pool.submit(quiet_visitors, program)
            if kind == "fast":
                # The others keep memory for some time to find mistakes.
                jobs["shared content"] = pool.submit(shared_content, program)
                jobs["memory after crashes"] = pool.submit(memory_after_crashes, program)
            jobs[f"rude visitors ({kind})"] = pool.submit(rude_visitors, program, args.seed)
            jobs[f"stopping server ({kind})"] = pool.submit(stopping_server, program, programs["server-fast"])
        jobs["long Markdown"] = pool.submit(long_markdown, programs["markdown-fast"])
        # Looking at the whole tree after each step takes longer, so this has fewer rounds.
        for i in range(args.rounds // 10 + 1):
            job = pool.submit(fuzz, [programs["checked"]], args.seed + i)
            jobs[f"tree check {i + 1}"] = job
        if "leaks" in modes:
            jobs["random visitors (leaks)"] = pool.submit(random_visits, programs["server-leaks"], args.seed)
            writers = [write_steps, write_bytes, write_csv, write_docs, write_http, write_texts, write_markdown, write_paths, write_regex, write_toml, write_website]
            for name, write in zip(DRIVERS, writers):
                job = pool.submit(leaks_with_input, programs[f"{name}-leaks"], args.seed, write)
                jobs[f"random input for {name} (leaks)"] = job
            job = pool.submit(leaks_with_input, programs["calls-leaks"], args.seed, run_calls.write_calls)
            jobs["random input for calls (leaks)"] = job
        for name, job in jobs.items():
            try:
                problem = job.result()
            except Exception as e:
                problem = f"{type(e).__name__}: {e}"
            if problem:
                failed += 1
                print(f"FAILED  {name}: {problem}")
        if os.path.exists(missed):
            failed += 1
            names = sorted(set(open(missed).read().split("\n")) - {""})
            print(f"FAILED  the compiler left out {', '.join(names)}, but needed it")
    took = time.monotonic() - started
    print(f"{len(jobs) + 1 - failed} of {len(jobs) + 1} passed in {took:.0f} seconds")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
