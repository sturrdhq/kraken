#!/usr/bin/env python3
"""Fetches AWS-LC, the library behind `src/runtime/tls.h`, and packs what Kraken needs.

    scripts/runtime/awslc.py check     compare what is in the repository with the release
    scripts/runtime/awslc.py update    pack it again, after changing VERSION and SHA256

Both download the release, or take it from `--release FILE`. Nothing is used before its
SHA-256 has been compared.

`update` also needs `cmake` and `ninja`, for example from `pip install cmake ninja`. AWS-LC's own
build then says which files belong to which platform. One computer is enough for all four.
"""

import argparse
import gzip
import hashlib
import io
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

VERSION = "5.19.0"
SHA256 = "c11806b5b53c781916d31e1e966ba68ee76d5c3ec30e0b11fab25702736a2929"
URL = f"https://github.com/aws/aws-lc/archive/refs/tags/v{VERSION}.tar.gz"

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "..", "src", "runtime", "awslc")

# Our name, the names for cmake, and the folder with the generated assembly.
PLATFORMS = [
    ("macos-aarch64", "Darwin", "arm64", "ios-aarch64"),
    ("macos-x86_64", "Darwin", "x86_64", "mac-x86_64"),
    ("linux-aarch64", "Linux", "aarch64", "linux-aarch64"),
    ("linux-x86_64", "Linux", "x86_64", "linux-x86_64"),
]

# Options that `src/runtime/awslc.rs` gives to all files of a kind. If a new version needs others,
# they appear next to the names in `files.txt`.
KNOWN = {
    "-DBORINGSSL_IMPLEMENTATION",
    "-DBORINGSSL_RELEASE_BUILD",  # nothing uses it
    "-DNDEBUG",
    "-DDISABLE_CPU_JITTER_ENTROPY",
    "-DAWS_LC_STDALIGN_AVAILABLE",
    "-DAWS_LC_BUILTIN_SWAP_SUPPORTED",
    "-DHAVE_LINUX_RANDOM_H",
    "-D_XOPEN_SOURCE=700",
    "-DS2N_BN_HIDE_SYMBOLS",
    "-DMY_ASSEMBLER_SUPPORTS_NEON_SHA3_EXTENSION",
}
OPTION = re.compile(r"-(D|U|m).+")

# Files that others include. Only these folders have some that are needed.
INCLUDED = re.compile(r"^(include|crypto|ssl|third_party/fiat|third_party/s2n-bignum)/.*\.(h|inc|inl)$")
# `bcm.c` includes all C files next to it.
INCLUDED_C = re.compile(r"^crypto/fipsmodule/.*\.c$")
TESTS = re.compile(r"(^|/)(tests?|testdata|perf)/|_tests?\.|/test_")


def release(path):
    """The files of the release: name -> bytes."""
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
            if member.isfile():
                name = member.name.split("/", 1)[1]
                files[name] = tar.extractfile(member).read()
    return files


def ask_cmake(source, build, system, processor):
    """The files that AWS-LC's own build compiles for this platform, and their options."""
    options = {
        "CMAKE_BUILD_TYPE": "Release",
        "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
        "BUILD_SHARED_LIBS": "OFF",
        "BUILD_TESTING": "OFF",
        "BUILD_TOOL": "OFF",
        "DISABLE_GO": "ON",
        "DISABLE_PERL": "ON",
        # Random numbers come from the system, as in Rust and Go.
        "DISABLE_CPU_JITTER_ENTROPY": "ON",
        "CMAKE_SYSTEM_NAME": system,
        "CMAKE_SYSTEM_PROCESSOR": processor,
        "CMAKE_C_COMPILER": "clang",
        "CMAKE_CXX_COMPILER": "clang++",
        "CMAKE_ASM_COMPILER": "clang",
        # Nothing can be linked for another system. The tests only need a compiler then.
        "CMAKE_TRY_COMPILE_TARGET_TYPE": "STATIC_LIBRARY",
        # cmake cannot find these out for another system: 8 bytes for a pointer, little-endian.
        "CMAKE_SIZEOF_VOID_P": "8",
        "HAVE_is_big": "1",
        "is_big": "0",
    }
    if system == "Darwin":
        options["CMAKE_OSX_ARCHITECTURES"] = processor
    else:
        for language in ("C", "CXX", "ASM"):
            options[f"CMAKE_{language}_COMPILER_TARGET"] = f"{processor}-linux-gnu"
    command = ["cmake", "-S", source, "-B", build, "-G", "Ninja"]
    command += [f"-D{k}={v}" for k, v in options.items()]
    done = subprocess.run(command, capture_output=True, text=True)
    if done.returncode != 0:
        sys.exit(f"cmake failed for {system} {processor}:\n{done.stderr[-3000:]}")
    with open(os.path.join(build, "compile_commands.json")) as f:
        return json.load(f)


def compiled(files):
    """What to compile: platform -> lines for `files.txt`."""
    if shutil.which("cmake") is None or shutil.which("ninja") is None:
        sys.exit("cmake and ninja are needed to find out which files belong to a platform")
    lists = {}
    with tempfile.TemporaryDirectory(prefix="awslc_") as folder:
        folder = os.path.realpath(folder)
        source = os.path.join(folder, "source")
        for name, data in files.items():
            path = os.path.join(source, name)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "wb") as f:
                f.write(data)
        for ours, system, processor, generated in PLATFORMS:
            build = os.path.join(folder, ours)
            names = set()
            for entry in ask_cmake(source, build, system, processor):
                path = os.path.realpath(entry["file"])
                if path.startswith(source + os.sep):
                    name = os.path.relpath(path, source)
                else:
                    # A copy of a generated file.
                    name = os.path.relpath(path, build)
                    if name == "crypto/err_data.c":
                        name = "generated-src/err_data.c"
                    else:
                        name = f"generated-src/{generated}/{name}"
                    with open(path, "rb") as f:
                        if files.get(name) != f.read():
                            sys.exit(f"{ours}: {name} is not what cmake uses")
                options = [o for o in shlex.split(entry["command"])[1:] if OPTION.fullmatch(o) and o not in KNOWN]
                names.add(" ".join([name, *dict.fromkeys(options)]))
            lists[ours] = names
            print(f"{ours}: {len(names)} files to compile")
    return lists


def list_text(lists):
    """`files.txt`: first what all platforms compile, then what each one adds."""
    common = set.intersection(*lists.values())
    text = f"# AWS-LC {VERSION}: what to compile, and options that only this file needs.\n"
    text += "# Made by scripts/runtime/awslc.py\n"
    for name, names in [("all", common)] + [(p, lists[p] - common) for p, *_ in PLATFORMS]:
        text += f"[{name}]\n" + "".join(f"{n}\n" for n in sorted(names))
    return text


def list_names(text):
    return {line.split()[0] for line in text.splitlines() if line and line[0] not in "#["}


def needed(files, names):
    """Everything that belongs into the archive."""
    extra = {n for n in files if (INCLUDED.match(n) or INCLUDED_C.match(n)) and not TESTS.search(n)}
    return sorted(set(names) | extra | {"LICENSE"})


def pack(files, names):
    """The same files always give the same archive, apart from the version of zlib."""
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name in names:
            info = tarfile.TarInfo(name)
            info.size = len(files[name])
            info.mode = 0o644
            tar.addfile(info, io.BytesIO(files[name]))
    out = io.BytesIO()
    with gzip.GzipFile(filename="", fileobj=out, mode="wb", compresslevel=9, mtime=0) as z:
        z.write(raw.getvalue())
    return out.getvalue()


def update(files):
    lists = compiled(files)
    text = list_text(lists)
    names = needed(files, list_names(text))
    archive = pack(files, names)
    os.makedirs(OUT, exist_ok=True)
    for name, data in (
        ("source.tar.gz", archive),
        ("files.txt", text.encode()),
        ("LICENSE", files["LICENSE"]),
    ):
        with open(os.path.join(OUT, name), "wb") as f:
            f.write(data)
    print(f"{len(names)} files, {sum(len(files[n]) for n in names) // 1024} KB, packed {len(archive) // 1024} KB")
    check(files)


def check(files):
    """Every file in the repository has to be the one from the release."""
    wrong = []
    with open(os.path.join(OUT, "files.txt")) as f:
        text = f.read()
    if f"AWS-LC {VERSION}:" not in text:
        wrong.append("files.txt is for another version")
    packed = {}
    with tarfile.open(os.path.join(OUT, "source.tar.gz"), mode="r:gz") as tar:
        for member in tar:
            if not member.isfile() or member.name in packed:
                wrong.append(f"{member.name}: not a file, or twice")
                continue
            packed[member.name] = tar.extractfile(member).read()
    for name, data in packed.items():
        if files.get(name) != data:
            wrong.append(f"{name}: not the same as in the release")
    for name in needed(files, list_names(text)):
        if name not in packed:
            wrong.append(f"{name}: missing")
    with open(os.path.join(OUT, "LICENSE"), "rb") as f:
        if f.read() != files["LICENSE"]:
            wrong.append("LICENSE: not the same as in the release")
    if wrong:
        sys.exit("\n".join(wrong))
    print(f"all {len(packed)} files are the same as in AWS-LC {VERSION}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["check", "update"])
    parser.add_argument("--release", metavar="FILE", help="the .tar.gz of the release, instead of downloading it")
    args = parser.parse_args()
    files = release(args.release)
    if args.what == "update":
        update(files)
    else:
        check(files)


if __name__ == "__main__":
    main()
