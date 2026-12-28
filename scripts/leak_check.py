#!/usr/bin/env python3
"""Runs compiled Kraken programs under AddressSanitizer, UndefinedBehaviorSanitizer
and LeakSanitizer, and fails if one of them leaks or breaks a memory rule.

    scripts/leak_check.py target/release/kraken

LeakSanitizer needs Linux. The programs are tests/programs/methods_run.txt and
empty_variants_run.txt, examples/*.kr, and random ones from tests/fuzz/tools.
"""
import glob
import os
import re
import subprocess
import sys
import tempfile
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
JOBS = min(6, os.cpu_count() or 1)
CLANG = ["clang", "-std=c11", "-fwrapv", "-fexceptions", "-w", "-O1", "-g", "-fsanitize=address,undefined"]
ENV = {**os.environ, "ASAN_OPTIONS": "detect_leaks=1"}
PROBLEM = re.compile(r"(?:ERROR: (?:Address|Leak)Sanitizer|runtime error|LeakSanitizer has enc).*")
LEAKY = """#include <stdlib.h>
void *volatile kept;
int main(void) {
    for (int i = 0; i < 100; i++) kept = malloc(24);
    kept = 0;
    return 0;
}
"""


def run_all(commands, timeout):
    """Runs commands side by side and returns (code, stdout, stderr) for each.

    Uses one thread, because Python can freeze when several threads start
    programs under an emulator."""
    results = [None] * len(commands)
    waiting = list(enumerate(commands))[::-1]
    running = []
    while waiting or running:
        while waiting and len(running) < JOBS:
            i, cmd = waiting.pop()
            out, err = tempfile.TemporaryFile(), tempfile.TemporaryFile()
            p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=out, stderr=err, env=ENV)
            running.append((i, p, out, err, time.monotonic() + timeout))
        still = []
        for i, p, out, err, deadline in running:
            code = p.poll()
            if code is None and time.monotonic() > deadline:
                p.kill()
                p.wait()
                code = "timed out"
            if code is None:
                still.append((i, p, out, err, deadline))
                continue
            texts = []
            for f in (out, err):
                f.seek(0)
                texts.append(f.read().decode(errors="replace"))
                f.close()
            results[i] = (code, *texts)
        running = still
        time.sleep(0.01)
    return results


def split_programs(path):
    """Reads a file of programs that each start with `=== name`."""
    programs, name = {}, None
    for line in open(path):
        if line.startswith("=== "):
            name = line[4:].strip()
            programs[name] = ""
        elif name and not line.startswith("//>"):
            programs[name] += line
    return programs


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: scripts/leak_check.py target/release/kraken")
    kraken = os.path.abspath(sys.argv[1])
    if not os.path.isfile(kraken):
        sys.exit(f"{kraken} does not exist. Build it with: cargo build --release")
    with tempfile.TemporaryDirectory(prefix="kraken-leaks-") as tmp:
        # A check that cannot find a leak would pass every program.
        leaky = os.path.join(tmp, "leaky")
        open(leaky + ".c", "w").write(LEAKY)
        subprocess.run([*CLANG, "-o", leaky, leaky + ".c"], check=True)
        found = subprocess.run([leaky], capture_output=True, text=True, env=ENV)
        if "detected memory leaks" not in found.stderr:
            sys.exit("LeakSanitizer does not work here:\n" + found.stderr[:500])

        programs = {}
        for path in sorted(glob.glob(os.path.join(REPO, "examples", "*.kr"))):
            programs["example_" + os.path.basename(path)[:-3]] = open(path).read()
        kept = {"run": "methods_run.txt", "empty": "empty_variants_run.txt"}
        sources = {prefix: os.path.join(REPO, "tests", "programs", file) for prefix, file in kept.items()}
        for tool in ("loopfuzz", "recfuzz"):
            sources[tool] = os.path.join(tmp, tool + ".txt")
            script = os.path.join(REPO, "tests", "fuzz", "tools", tool + ".py")
            subprocess.run([sys.executable, script, sources[tool], "7", "40"], check=True)
        for prefix, path in sources.items():
            for name, body in split_programs(path).items():
                programs[f"{prefix}_{name}"] = body

        base = {name: os.path.join(tmp, name) for name in programs}
        for name, body in programs.items():
            open(base[name] + ".kr", "w").write(body)

        names = list(programs)
        emitted = run_all([[kraken, "emit-c", base[n] + ".kr"] for n in names], 30)
        accepted, failed, refused = [], [], 0
        for name, (code, c_source, err) in zip(names, emitted):
            if code == 0:
                accepted.append(name)
                open(base[name] + ".c", "w").write(c_source)
            elif code == 1 and "panicked" not in err and name.startswith(("loopfuzz_x_", "recfuzz_x_")):
                refused += 1  # the generators make these to be refused
            else:
                failed.append(f"{name}: kraken: {code}: {err[:300]}")

        built = run_all([[*CLANG, "-o", base[n], base[n] + ".c", "-lm"] for n in accepted], 120)
        for name, (code, _, err) in zip(accepted, built):
            if code != 0:
                failed.append(f"{name}: clang: {code}: {err[:300]}")
        ready = [n for n, r in zip(accepted, built) if r[0] == 0]
        clean = stopped = 0
        for name, (code, _, err) in zip(ready, run_all([[base[n]] for n in ready], 60)):
            problem = PROBLEM.search(err)
            if problem:
                failed.append(f"{name}: {problem[0]}\n{err[:1500]}")
            elif "kraken panic" in err:
                stopped += 1
            elif code != 0:
                failed.append(f"{name}: exit {code}: {err[:300]}")
            else:
                clean += 1

    for line in failed:
        print("FAILED", line)
    print(
        f"{clean} programs ran with no leaks, {len(failed)} failed, "
        f"{stopped} stopped with a panic, {refused} refused as they should be"
    )
    # Most programs must run, or this checked very little.
    if failed or clean < len(programs) // 2:
        sys.exit(1)


if __name__ == "__main__":
    main()
