#!/usr/bin/env python3
"""Fetches libdeflate, the library behind `src/runtime/compress.h`, as one C file.

    scripts/runtime/libdeflate.py check     compare what is in the repository with the release
    scripts/runtime/libdeflate.py update    write it again, after changing VERSION and SHA256

Both download the release, or take it from `--release FILE`. Nothing is used before its
SHA-256 has been compared.

libdeflate has about 30 small files. This puts the text of each one where another one includes it,
and changes nothing else. After each part it removes the macros of that part, as if they were still
separate files.
"""

import argparse
import hashlib
import io
import os
import posixpath
import re
import sys
import tarfile
import urllib.request

VERSION = "1.27"
SHA256 = "ba2050017be82bac2b18b0bb0e27f1991fc2365cbe5ad5582e05371c617ab1cb"
URL = f"https://github.com/ebiggers/libdeflate/archive/refs/tags/v{VERSION}.tar.gz"

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "..", "src", "runtime", "libdeflate")

# What a normal build compiles. The first two set options for the headers of the system, so they
# have to come first.
PARTS = [
    "lib/arm/cpu_features.c",
    "lib/x86/cpu_features.c",
    "lib/utils.c",
    "lib/adler32.c",
    "lib/crc32.c",
    "lib/deflate_compress.c",
    "lib/deflate_decompress.c",
    "lib/gzip_compress.c",
    "lib/gzip_decompress.c",
    "lib/zlib_compress.c",
    "lib/zlib_decompress.c",
]
# Kraken does not run there.
LEFT_OUT = "lib/riscv/"

INCLUDE = re.compile(r'^\s*#\s*include\s+"([^"]+)"')
DEFINE = re.compile(r"^\s*#\s*define\s+([A-Za-z]\w*)", re.M)
GUARD = re.compile(r"^#ifndef (\w+_H)\n#define \1\b", re.M)


def release(path):
    """The files of the release: name -> text."""
    if path is None:
        print(f"downloading {URL}")
        with urllib.request.urlopen(URL, timeout=600) as r:
            data = r.read()
    else:
        with open(path, "rb") as f:
            data = f.read()
    found = hashlib.sha256(data).hexdigest()
    if found != SHA256:
        sys.exit(f"this is not the expected release:\n  expected {SHA256}\n  found    {found}")
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        for member in tar:
            if member.isfile() and member.name.endswith((".c", ".h", "/COPYING")):
                files[member.name.split("/", 1)[1]] = tar.extractfile(member).read().decode()
    return files


def find(files, name, by):
    """The file that `by` means with this name."""
    for folder in (posixpath.dirname(by), ""):
        path = posixpath.normpath(posixpath.join(folder, name))
        if path in files:
            return path
    sys.exit(f"{by} includes {name}, which is not in the release")


def reached(files, name, seen):
    """This file and all that it includes."""
    if name not in seen and not name.startswith(LEFT_OUT):
        seen.add(name)
        for line in files[name].splitlines():
            if found := INCLUDE.match(line):
                reached(files, find(files, found[1], name), seen)
    return seen


def one_file(files):
    of_part = {part: reached(files, part, set()) for part in PARTS}
    # These stay defined, because they are only here once.
    shared = {
        name
        for name in set().union(*of_part.values())
        if sum(name in names for names in of_part.values()) > 1
    }
    for name in shared:
        if not GUARD.search(files[name]):
            sys.exit(f"{name} is in several parts, but it is not made for that")
    done = set()
    out = []

    def add(name):
        if name.startswith(LEFT_OUT):
            out.append(f"#error \"{name} is not here\"")
            return
        if name in done:
            return
        if GUARD.search(files[name]):
            done.add(name)
        out.append(f"/* ==== {name} ==== */")
        for line in files[name].splitlines():
            if found := INCLUDE.match(line):
                add(find(files, found[1], name))
                out.append(f"/* ==== {name} goes on ==== */")
            else:
                out.append(line)

    for part in PARTS:
        add(part)
        own = {m for name in of_part[part] - shared for m in DEFINE.findall(files[name])}
        out += [f"#undef {macro}" for macro in sorted(own)]
    notice = "".join(f" * {line}".rstrip() + "\n" for line in files["COPYING"].splitlines())
    return (
        f"/* libdeflate {VERSION} in one file, made by scripts/runtime/libdeflate.py.\n"
        f" * Do not change it here.\n *\n{notice} */\n" + "\n".join(out) + "\n"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("what", choices=["check", "update"])
    parser.add_argument("--release", metavar="FILE", help="the .tar.gz, if it is already here")
    args = parser.parse_args()
    files = release(args.release)
    wanted = {"libdeflate.c": one_file(files), "LICENSE": files["COPYING"]}
    for name, text in wanted.items():
        path = os.path.join(OUT, name)
        if args.what == "update":
            os.makedirs(OUT, exist_ok=True)
            with open(path, "w") as f:
                f.write(text)
            print(f"wrote {name}, {len(text)} bytes")
            continue
        with open(path) as f:
            if f.read() != text:
                sys.exit(f"{name} is not what the release gives")
        print(f"{name} is right")


if __name__ == "__main__":
    main()
