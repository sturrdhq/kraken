#!/usr/bin/env python3
"""Run all Kraken fuzzers and exit non-zero on any memory bug, C error,
O3 mismatch, output mismatch, method/function diff, or compiler crash.

Normal runtime stops (like `kraken panic: list index out of bounds`) are
treated as expected stops unless accompanied by a sanitizer or leak error.

A compiler that refuses everything finds no memory bugs either, and a fuzzer whose
programs all have the same mistake doesn't test anything. So each one also fails
if it tried fewer programs than it was asked to, or if the compiler accepted a lot
fewer of them than usual.

Each run starts from a new random seed and prints it. Pass --seed to repeat a run.

Each fuzzer works on 3 programs at the same time. KRAKEN_FUZZ_JOBS=N changes that for all of them, also when one runs alone.

Usage:
    python3 tests/fuzz/run_all.py [--kraken PATH] [--seed N] [--count N] [--quick]
                                    [--proof PATH] [--only NAME,NAME] [--keep-temp]
"""
import argparse
import ast
import os
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

FUZZ_DIR = os.path.dirname(os.path.abspath(__file__))
TOOLS_DIR = os.path.join(FUZZ_DIR, "tools")
REPO_DIR = os.path.abspath(os.path.join(FUZZ_DIR, "..", ".."))

# Hard failure indicators anywhere in fuzzer output.
HARD_FAIL_RE = re.compile(
    r"MEMORY BUG|MEMORY\b|AddressSanitizer|ASAN |UBSAN |runtime error:|"
    r"LEAKED|LEAK \d|C ERROR|CERR |EMIT FAIL|\bEMIT\b|\bCRASH\b|"
    r"O3 DIFFERS|OUTPUT want|panicked at|\bDIFF\b|\bTOOL\b|TIMEOUT|ACCEPTED|"
    r"OUTPUT IS MISSING|NOTHING PRINTED|NO OUTPUT"
)

# Normal Kraken runtime panics (not memory errors or compiler bugs).
NORMAL_PANIC_RE = re.compile(
    r"kraken panic: ("
    r"list index out of bounds|"
    r"array index out of bounds|"
    r"map key not found|"
    r"division by zero|"
    r"integer overflow|"
    r"index out of bounds|"
    r"slice"
    r")"
)


def run_cmd(cmd, cwd=None, timeout=600):
    """Runs a fuzzer. If it takes too long, what it had already printed still counts."""
    t0 = time.time()
    # In a group of its own, so that what it has started ends with it, also when this script is stopped.
    p = subprocess.Popen(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
    try:
        out, err = p.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        out, err = p.communicate()
        return 1, out, f"it did not end in {timeout} s\n{err}", time.time() - t0
    except BaseException:
        os.killpg(p.pid, signal.SIGKILL)
        raise
    return p.returncode, out, err, time.time() - t0


def check_output_for_failures(name, rc, out, err, extra_checks, count):
    problems = []
    if rc != 0:
        problems.append(f"process exited with code {rc}")
    if err.strip():
        problems.append(f"stderr: {err.strip()[:400]}")

    for line in out.splitlines():
        if HARD_FAIL_RE.search(line):
            problems.append(line.strip())

    problems.extend(p for p in extra_checks(out) + check_enough(name, out, count) if p not in problems)
    return problems


# For each fuzzer: its summary line, how many programs it writes for each of `count`, and which part of them at least has to be
# accepted, or compared. That is about a third of what is usual, and more where nearly all of them are.
# `all` is the number of programs, and `done` of those that say something. `left` are the others, and `counts` has both.
SOME, RESULTS = r"^(?P<done>\d+) of (?P<all>\d+) ", r"^(?P<counts>\{.*\}) \| \d+ "
USUAL = {
    "edgefuzz2": (r"^(?P<all>\d+) programs ", 1, 0),
    "genfuzz": (r"^(?P<all>\d+) programs ", 1, 0),
    "flowfuzz": (r"^(?P<done>\d+) ran clean, \d+ refused, (?P<all>\d+) in all$", 1, 0.1),
    "methodfuzz": (RESULTS, 1, 0.5),
    "fnfuzz": (RESULTS, 1, 0.5),
    "fnfits": (r"^(?P<all>\d+) pairs of a function and a type", 1, 0),
    "traitfits": (r"^(?P<all>\d+) pairs of an `impl` and a trait", 12, 0),
    "padfuzz": (RESULTS, 1, 0.05),
    "closefuzz": (RESULTS, 1, 0.5),
    "takefuzz2": (SOME, 40, 0.2),
    "movefuzz": (SOME, 1, 0.8),
    "copyfuzz": (SOME, 1, 0.8),
    "iterfuzz": (SOME, 40, 0.15),
    "eqfuzz": (SOME, 12, 0.8),
    "mixfuzz": (SOME, 80, 0.03),
    # It leaves out programs whose helpers the compiler refuses: 10 seeds gave 257 to 365.
    "camefuzz": (SOME, 15, 0.03),
    "listfuzz": (SOME, 12, 0.8),
    "orderfuzz": (SOME, 80, 0.1),
    "partfuzz": (SOME, 80, 0.2),
    "lockfuzz": (SOME, 80, 0.07),
    "keepfuzz": (SOME, 40, 0.1),
    "slicefuzz": (SOME, 14, 0.8),
    "shufflefuzz": (SOME, 1, 0.9),
    "optfuzz": (SOME, 80, 0.2),
    "whenfuzz": (SOME, 40, 0.25),
    "choicefuzz": (SOME, 40, 0.2),
    "bytefuzz": (SOME, 1, 0.5),
    "fillfuzz": (SOME, 40, 0.5),
    "crashfuzz": (SOME, 1, 1),
    "blockfuzz": (r"^(?P<done>\d+) of (?P<all>\d+) programs accepted, ", 1, 0.9),
    # These five and deepfuzz have a limit for the safe programs in their own check.
    "storefuzz": (SOME, 80, 0),
    "deepfuzz": (SOME, 40, 0),
    "chainfuzz": (SOME, 60, 0.15),
    "forfuzz": (SOME, 60, 0),
    "newfuzz": (SOME, 80, 0),
    "libfuzz": (SOME, 80, 0),
    "viewfuzz": (SOME, 40, 0),
    "jumpfuzz": (SOME, 60, 0.3),
    "letfuzz": (SOME, 60, 0.3),
    "elsefuzz": (SOME, 60, 0.3),
    "iferrfuzz": (SOME, 60, 0.3),
    "shiftfuzz": (SOME, 480, 0.3),
    "traitfuzz": (SOME, 440, 0.2),
    "limitfuzz": (SOME, 1, 1),
    "ownfuzz": (SOME, 1, 1),
    "armfuzz": (SOME, 440, 0.2),
    "keyfuzz": (SOME, 1, 1),
    "latekeyfuzz": (SOME, 1, 1),
    "rustfuzz": (SOME, 25, 0.9),
    "canstore": (r"^(?P<done>\d+) of (?P<all>\d+) correct programs were accepted", 1, 1),
    # In the long run, the compiler is too careful with some of the generated programs.
    "movedpointer": (r"^(?P<done>\d+) of (?P<all>\d+) correct programs were accepted", 1, 0.8),
    "leaveblock": (r"^(?P<done>\d+) of (?P<all>\d+) correct programs were accepted", 1, 1),
    "hiddenpointer": (r"^(?P<done>\d+) of (?P<all>\d+) correct programs were accepted", 1, 1),
    # The programs that are right without the mistakes.
    "declfuzz": (SOME, 1, 0.1),
    "taskfuzz": (SOME, 30, 0.3),
    "heldfuzz": (SOME, 20, 0.5),
    # Most of its programs are wrong, and both compilers refuse them.
    "pairfuzz": (SOME, 60, 0.02),
    "wholefuzz": (SOME, 60, 0.05),
    "splitfuzz": (r"^(?P<done>\d+) programs accepted and (?P<left>\d+) refused", 24, 0.3),
    "callfuzz": (SOME, 100, 0.9),
    "resultfuzz": (SOME, 30, 0.1),
    "nestfuzz": (SOME, 30, 0.9),
    "roundfuzz": (SOME, 30, 1),
    "givefuzz": (SOME, 30, 1),
    "arrfuzz3_na": (SOME, 1, 0.05),
    "fuzz2_na": (SOME, 1, 0.04),
    "mapfuzz3_na": (SOME, 1, 0.1),
    "takefuzz_na": (SOME, 1, 0.5),
    "loopfuzz": (r"^(?P<all>\d+) programs; (?P<done>\d+) ok", 1, 1),
    "recfuzz": (r"^(?P<all>\d+) programs; (?P<done>\d+) ok", 1, 1),
}


def check_enough(name, out, count):
    """It has tried as many programs as it should, and enough of them say something."""
    line, each, least = USUAL[name]
    m = re.search(line, out, re.M)
    if not m:
        return ["missing summary line"]
    found = m.groupdict()
    if "counts" in found:
        counts = ast.literal_eval(found["counts"])
        done, tried = sum(counts.get(k, 0) for k in ("ok", "ran", "panic", "endless loop")), sum(counts.values())
    else:
        done = int(found.get("done") or 0)
        tried = int(found["all"]) if "all" in found else done + int(found["left"])
    problems = []
    if tried < each * count:
        problems.append(f"it tried only {tried} programs, and not {each * count}")
    # Of a few programs, a good compiler may refuse nearly all by chance.
    if done < tried * least and (least >= 0.5 or tried >= ENOUGH):
        problems.append(f"only {done} of {tried} programs say something, and at least {least:.0%} should")
    return problems


# With fewer programs than this, a good compiler may refuse them all by chance: these fuzzers get
# about one in five accepted.
ENOUGH = 50


def check_accepted(accepted, tried):
    """At least one program has to be accepted."""
    if accepted == 0 and tried >= ENOUGH:
        return [f"none of the {tried} programs was accepted"]
    return []


def check_accepted_line(out):
    m = re.search(r"^(\d+) of (\d+) accepted", out, re.M)
    if not m:
        return ["missing '<N> of <M> accepted' line"]
    return check_accepted(int(m.group(1)), int(m.group(2)))


def check_bad_count(out):
    problems = check_accepted_line(out)
    m = re.search(r"^(\d+) bad$", out, re.M)
    if not m:
        problems.append("missing '<N> bad' summary line")
    elif int(m.group(1)) > 0:
        problems.append(f"reported {m.group(1)} bad items")
    return problems


def check_fuzz2(out):
    problems = check_accepted_line(out)
    for line in out.splitlines():
        if re.match(r"^b\d+_\d+\s+", line):
            if NORMAL_PANIC_RE.search(line) and not HARD_FAIL_RE.search(line):
                continue
            problems.append(line.strip())
    return problems


def check_edgefuzz(out):
    m = re.search(r"^\d+ programs (\{.*\}) average lines", out, re.M)
    if not m:
        return ["missing summary line"]
    counts = ast.literal_eval(m.group(1))
    problems = []
    # GEN and GEN2 mean that the compiler refused a program made only of parts it had accepted.
    bad = {k: n for k, n in counts.items() if k not in ("ok", "panic", "SLOW")}
    if bad:
        problems.append(f"failed programs: {bad}")
        problems += [l.strip() for l in out.splitlines() if re.match(r"^\d+\s+(%s)\b" % "|".join(bad), l)]
    if not counts.get("ok"):
        problems.append("no program was accepted and ran to the end")
    return problems


def check_flowfuzz(out):
    m = re.search(r"^(\d+) ran clean, \d+ refused, (\d+) in all$", out, re.M)
    if not m:
        return ["missing summary line"]
    problems = check_accepted(int(m.group(1)), int(m.group(2)))
    for line in out.splitlines():
        if re.match(r"^\d+\s+", line):
            if "panic kraken panic:" in line and NORMAL_PANIC_RE.search(line) and not HARD_FAIL_RE.search(line):
                continue
            if any(tag in line for tag in ("MEMORY BUG", "C ERROR", "CRASH", "TOOL", "EMIT", "main:", " panic ")):
                problems.append(line.strip())
    return problems


def check_pairs(out):
    """For the fuzzers that write each program twice."""
    problems = []
    m = re.search(r"^(\{.*\}) \| (\d+) pairs compared", out, re.M)
    if not m:
        problems.append("missing summary line")
    else:
        counts = ast.literal_eval(m.group(1))
        accepted = sum(counts.get(k, 0) for k in ("ok", "ran", "panic", "endless loop"))
        if "refused" in counts:
            problems += check_accepted(accepted, sum(counts.values()))
        elif not accepted:
            # The others cut their programs down until they are accepted.
            problems.append("no program was accepted")
        if int(m.group(2)) < accepted:
            problems.append(f"only {m.group(2)} pairs compared in {accepted} programs")
    for line in out.splitlines():
        if re.match(r"^\d+\s+(CRASH|DIFF|C ERROR|MEMORY|EXIT)", line):
            problems.append(line.strip())
    return problems


def check_closefuzz(out):
    m = re.search(r"^(\{.*\}) \| \d+ programs, (\d+) values closed$", out, re.M)
    if not m:
        return ["missing summary line"]
    counts = ast.literal_eval(m.group(1))
    problems = []
    # `refused` is a good program that only the proof refuses. Its known limits are in proofs/README.md.
    bad = {k: n for k, n in counts.items() if k not in ("ran", "panic", "refused", "SLOW:")}
    if bad:
        problems.append(f"failed programs: {bad}")
        problems += [l.strip() for l in out.splitlines() if re.match(r"^\d+ (?!refused|SLOW:)", l)]
    if not counts.get("ran"):
        problems.append("no program was accepted and ran to the end")
    if m.group(2) == "0":
        problems.append("no value was closed")
    return problems


def check_tried(out):
    """For the fuzzers that end with '<N> of <M> ...; <K> programs with a problem'."""
    m = re.search(r"^(\d+) of (\d+) .*?(?:and (\d+) of their (\d+) callers)?; (\d+) programs with a problem$", out, re.M)
    if not m:
        return ["missing summary line"]
    problems = check_accepted(int(m.group(1)), int(m.group(2)))
    if m.group(3):
        problems += check_accepted(int(m.group(3)), int(m.group(4)))
    if m.group(5) != "0":
        problems.append(f"{m.group(5)} programs with a problem")
        problems += [l.strip() for l in out.splitlines() if re.match(r"^\d+ [A-Z]", l)]
    return problems


def check_filled(out):
    """For fillfuzz.py. The compiler accepts nearly all of its functions."""
    problems = check_tried(out)
    m = re.search(r"^(\d+) of (\d+) functions accepted", out, re.M)
    if m and int(m.group(1)) * 2 < int(m.group(2)):
        problems.append(f"only {m.group(1)} of {m.group(2)} functions were accepted")
    return problems


def check_crashes(out):
    """For crashfuzz. Each program has to run, and some checks have to fail on purpose."""
    m = re.search(r"^(\d+) of (\d+) programs ran, (\d+) checks failed on purpose, .*; (\d+) programs with a problem$", out, re.M)
    if not m:
        return ["missing summary line"]
    ran, count, tried, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ ", l)]
    if ran != count or not tried:
        problems.append(f"{ran} of {count} programs ran, with {tried} checks that failed on purpose")
    return problems


def check_blocks(out):
    """For blockfuzz. A run without functions that keep a block, or without checks that fail, tests nothing."""
    m = re.search(r"^(\d+) of \d+ programs accepted, (\d+) functions that keep a block, (\d+) checks failed on purpose; (\d+) programs with a problem$", out, re.M)
    if not m:
        return ["missing summary line"]
    ran, keep, tried, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ /", l)]
    # Usually it is 4 to 5 for each program.
    if keep < ran * 2 or not tried:
        problems.append(f"only {keep} functions in {ran} programs keep a block, and {tried} checks failed on purpose")
    return problems


def check_stored(out, least=0.8):
    """For forfuzz.py, newfuzz.py and libfuzz.py, which write a wrong program and one or more safe ones for each choice."""
    m = re.search(r"^(\d+) of (\d+) safe programs accepted, and (\d+) wrong ones refused where .*; (\d+) programs with a problem$", out, re.M)
    if not m:
        return ["missing summary line"]
    accepted, safe, refused, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z]", l)]
    # More than nine in ten safe programs are accepted, and a lot fewer mean that the compiler has become stricter by accident. More than
    # half of the wrong ones have a safe twin that is accepted.
    if accepted < safe * least or refused * 10 < safe:
        problems.append(f"only {accepted} of {safe} safe programs were accepted, and only {refused} wrong ones say something")
    return problems


def check_stores(out):
    """For storefuzz.py and viewfuzz.py, where about three in four safe programs are accepted."""
    return check_stored(out, least=0.5)


def check_rust(out):
    """For rustfuzz.py, where every program is right in Rust too, so nearly all of them have to be accepted and print the same."""
    m = re.search(r"^(\d+) of (\d+) programs print the same as in Rust; (\d+) problems$", out, re.M)
    if not m:
        return ["missing summary line"]
    same, all_, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z\-]", l)]
    if same < all_ and not problems or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_jumps(out, most=0.05):
    """For jumpfuzz.py. About half of its programs are right, and one in a hundred right ones is refused only by Kraken."""
    m = re.search(r"^(\d+) of (\d+) programs print the same as in Rust, (\d+) are refused by both, (\d+) only by Kraken; (\d+) problems$", out, re.M)
    if not m:
        return ["missing summary line"]
    same, all_, both, only, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z\-]", l)]
    if same < all_ * 0.3 or both < all_ * 0.1 or only > all_ * most or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_lets(out):
    """For letfuzz.py, where about two in a hundred programs are refused only by Kraken."""
    return check_jumps(out, most=0.1)


def check_split(out):
    """For splitfuzz.py. Each project has 24 programs, and at least a third of them are right. Few of them print something else in each run."""
    m = re.search(r"^(\d+) programs accepted and (\d+) refused in the same way in more than one file, (\d+) ran in `kraken test`, (\d+) private names refused, "
        r"(\d+) calls of two traits with one name, (\d+) wrong `impl`s in another file refused, (\d+) programs with an order of their own; (\d+) problems$", out, re.M)
    if not m:
        return ["missing summary line"]
    accepted, refused, tests, private, two, wrong, own, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z]", l)]
    if accepted * 3 < accepted + refused or not tests or not private or not two or not wrong or own > 3 + accepted // 20 or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_shifted(out):
    """For shiftfuzz.py. Between half and three quarters of its functions have an error. The others have to be right, or it compares nothing there."""
    m = re.search(r"^(\d+) of (\d+) functions have an error, each in (\d+) more versions; (\d+) programs with a problem$", out, re.M)
    if not m:
        return ["missing summary line"]
    refused, all_, versions, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z]", l)]
    if refused > all_ * 0.9 or versions < 5 or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_arms(out):
    """For armfuzz.py. Half of its programs have an error, and it writes more new arms than there are programs.
    In 80 seeds, such an arm took something out at least 7 times for 100 programs."""
    m = re.search(
        r"^\d+ of (\d+) programs run the same with arms that never run, (\d+) have the same errors; (\d+) such arms, "
        r"(\d+) times they take something out; (\d+) problems$",
        out,
        re.M,
    )
    if not m:
        return ["missing summary line"]
    all_, refused, arms, take, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z]", l)]
    if refused > all_ * 0.8 or arms < all_ or take < all_ * 0.04 or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_traits(out):
    """For traitfuzz.py. Half of its programs have an error, and it moves about as many functions as there are programs."""
    m = re.search(
        r"^\d+ of (\d+) programs run the same with traits, (\d+) have the same errors; (\d+) functions in traits, "
        r"(\d+) times several together, (\d+) through a `\[T: \.\.\]`, (\d+) in a struct with a limit, (\d+) beside one with the same name, "
        r"(\d+) uses without a limit refused, (\d+) wrong `impl`s refused; (\d+) problems$",
        out,
        re.M,
    )
    if not m:
        return ["missing summary line"]
    all_, refused, moved, together, limited, wrapped, own, lost, wrong, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z]", l)]
    if refused > all_ * 0.8 or moved < all_ * 0.5 or not together or not all([limited, wrapped, own]) or lost < all_ * 0.08 or wrong < all_ * 0.08 or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_limits(out):
    """For limitfuzz.py. About two of five functions are wrong, and those that are right run in every fourth program."""
    m = re.search(r"^\d+ of (\d+) programs have the right errors: (\d+) of (\d+) functions with a limit refused, (\d+) ran; (\d+) problems$", out, re.M)
    if not m:
        return ["missing summary line"]
    tried, refused, all_, ran, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z]", l)]
    if tried >= ENOUGH and not (all_ * 0.2 < refused < all_ * 0.6 and ran > all_ * 0.05) or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_own(out):
    """For ownfuzz.py. About one of eight programs has a helper that is wrong."""
    m = re.search(r"^\d+ of (\d+) programs have the right errors: (\d+) helpers refused, (\d+) programs ran; (\d+) problems$", out, re.M)
    if not m:
        return ["missing summary line"]
    tried, refused, ran, bad = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if bad and re.match(r"^\d+ [A-Z]", l)]
    if tried >= ENOUGH and not (refused > tried * 0.04 and ran > tried * 0.4) or bad and not problems:
        problems.append(m.group(0))
    return problems


def check_deep(out):
    """For deepfuzz.py, which writes a safe and a wrong program for each choice. About two thirds of the safe ones are accepted."""
    return check_stored(out, least=0.3)


def check_same(out):
    """For bytefuzz.py, which writes each program in three ways and ends with how many of those had the same errors."""
    m = re.search(r"^(\d+) of (\d+) programs compared to the end, (\d+) versions with the same errors; (\d+) programs with a problem$", out, re.M)
    if not m:
        return ["missing summary line"]
    # It cuts its programs down until they are accepted, so even a few must get to the end.
    problems = [] if int(m.group(1)) else [f"none of the {m.group(2)} programs was compared to the end"]
    if m.group(4) != "0":
        problems.append(f"{m.group(4)} programs with a problem")
        problems += [l.strip() for l in out.splitlines() if re.match(r"^\d+ [A-Z]", l)]
    return problems


def check_trait_fits(out):
    """For compare.py -t -i, which asks the compiler twice: does a function fit in a type, and in a trait with the same signature?"""
    m = re.search(
        r"^(\d+) pairs of an `impl` and a trait: (\d+) fit, (\d+) do not, and (\d+) have another answer than a function type$",
        out,
        re.M,
    )
    if not m:
        return ["missing summary line"]
    _, yes, no, other = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if re.match(r"^\d+ (CRASH|STUCK|UNREADABLE|f\d+ fits)", l)]
    if other and not problems or not yes or not no:
        problems.append(m.group(0))
    return problems


def check_fits(out):
    """For compare.py -t, which compares the compiler with the proof on one rule: which functions fit in which function types."""
    m = re.search(
        r"^(\d+) pairs of a function and a type: both say yes (\d+), both say no (\d+), "
        r"only the compiler says yes (\d+) and (\d+) more with a known cause",
        out,
        re.M,
    )
    if not m:
        return ["missing summary line"]
    pairs, yes, no, only, known = map(int, m.groups())
    problems = [l.strip() for l in out.splitlines() if re.match(r"^\d+ (CRASH|STUCK|UNREADABLE|f\d+ compiler says yes)", l)]
    if only and not problems:
        problems.append(f"{only} functions fit in a type that the proof refuses")
    if not yes or not no:
        problems.append(f"the answer was always the same: yes {yes} times, no {no} times")
    if known > 5 + pairs // 50:
        problems.append(f"the known cause is behind {known} of {pairs} pairs, which is far more than usual")
    return problems


def check_recfuzz_runner(out):
    problems = []
    m = re.search(r"^(\d+) programs; (\d+) ok; (\d+) ran$", out, re.M)
    if not m:
        problems.append("missing '<N> programs; <M> ok; <K> ran' summary line")
    elif m.group(1) != m.group(2):
        for line in out.splitlines():
            if line and line != m.group(0):
                problems.append(line.strip())
    return problems


def check_loopfuzz_runner(out):
    # Every program that breaks no rule has to be accepted, and those that do have to be refused.
    problems = []
    m = re.search(r"^(\d+) programs; (\d+) ok; (\d+) ran$", out, re.M)
    if not m:
        problems.append("missing '<N> programs; <M> ok; <K> ran' summary line")
    for line in out.splitlines():
        if re.match(r"^(REJECTED|BAD|C ERROR|EMIT FAIL|TIMEOUT)\b", line):
            problems.append(line.strip())
    return problems


def main():
    ap = argparse.ArgumentParser(description="Run all Kraken fuzzers.")
    ap.add_argument(
        "--kraken",
        default=os.path.join(REPO_DIR, "target", "release", "kraken"),
        help="Path to the kraken binary (default: target/release/kraken)",
    )
    ap.add_argument("--seed", type=int, default=None, help="Base seed, to repeat a run (default: a new random one)")
    ap.add_argument(
        "--count",
        type=int,
        default=None,
        help="Override program count for every fuzzer",
    )
    ap.add_argument(
        "--quick",
        action="store_true",
        help="Small smoke counts to verify every fuzzer runs clean. That is about 6 minutes of processor time",
    )
    ap.add_argument(
        "--proof",
        help="Path to the `compare` binary of the Lean proof (proofs/.lake/build/bin/compare). closefuzz then "
        "also compares what each program closes with the proof, and fnfits compares which functions fit in which function types",
    )
    ap.add_argument("--only", help="Run only these fuzzers, by the names that a whole run prints: --only newfuzz,libfuzz")
    ap.add_argument(
        "--keep-temp",
        action="store_true",
        help="Keep temporary output directory after running",
    )
    args = ap.parse_args()
    # Ctrl-C raises an exception already. These two would end this script, and leave the fuzzer running.
    for stop in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(stop, lambda number, _: sys.exit(128 + number))

    kraken = os.path.abspath(args.kraken)
    if not os.path.isfile(kraken):
        print(f"error: kraken binary not found at {kraken}", file=sys.stderr)
        print("Build it first with: cargo build --release", file=sys.stderr)
        sys.exit(2)

    seed = args.seed if args.seed is not None else random.randrange(1, 10**9)
    py = sys.executable
    tmp = tempfile.mkdtemp(prefix="kraken-fuzz-")
    print(f"kraken: {kraken}")
    print(f"workdir: {tmp}")
    print(f"seed: {seed}", flush=True)
    # The compiler adds the name of a library function that it left out, but needed after all (names::note_missed).
    missed = os.environ["KRAKEN_MISSED"] = os.path.join(tmp, "missed.txt")

    def cnt(normal, quick):
        if args.count is not None:
            return args.count
        return quick if args.quick else normal

    suite = [
        (
            "edgefuzz2",
            [py, os.path.join(FUZZ_DIR, "edgefuzz2.py"), kraken, os.path.join(tmp, "edge2"), str(seed), str(cnt(40, 8)), "500"],
            check_edgefuzz,
        ),
        (
            "flowfuzz",
            [py, os.path.join(FUZZ_DIR, "flowfuzz.py"), kraken, os.path.join(tmp, "flow"), str(seed), str(cnt(60, 50))],
            check_flowfuzz,
        ),
        (
            "methodfuzz",
            [py, os.path.join(FUZZ_DIR, "methodfuzz.py"), kraken, os.path.join(tmp, "method"), str(seed), str(cnt(40, 8)), "-r"],
            check_pairs,
        ),
        (
            "fnfuzz",
            [py, os.path.join(FUZZ_DIR, "fnfuzz.py"), kraken, os.path.join(tmp, "fn"), str(seed), str(cnt(100, 20)), "-r"],
            check_pairs,
        ),
        *(
            [
                (
                    "fnfits",
                    [py, os.path.join(REPO_DIR, "proofs", "compare", "compare.py"), kraken, os.path.abspath(args.proof)]
                    + [os.path.join(tmp, "fits"), str(seed), str(cnt(100, 20)), "-t"],
                    check_fits,
                ),
            ]
            if args.proof
            else []
        ),
        (
            # Without the proof: `-i` compares the compiler with itself.
            "traitfits",
            [py, os.path.join(REPO_DIR, "proofs", "compare", "compare.py"), kraken, "-", os.path.join(tmp, "traitfits")]
            + [str(seed), str(cnt(60, 12)), "-t", "-i"],
            check_trait_fits,
        ),
        (
            "padfuzz",
            [py, os.path.join(FUZZ_DIR, "padfuzz.py"), kraken, os.path.join(tmp, "pad"), str(seed), str(cnt(400, 100)), "-r"],
            check_pairs,
        ),
        (
            "closefuzz",
            [py, os.path.join(FUZZ_DIR, "closefuzz.py"), kraken, os.path.join(tmp, "close"), str(seed), str(cnt(80, 12))]
            + (["-l", os.path.abspath(args.proof)] if args.proof else []),
            check_closefuzz,
        ),
        (
            "genfuzz",
            [py, os.path.join(FUZZ_DIR, "genfuzz.py"), kraken, os.path.join(tmp, "gen"), str(seed), str(cnt(40, 8)), "500"],
            check_edgefuzz,
        ),
        (
            "takefuzz2",
            [py, os.path.join(FUZZ_DIR, "takefuzz2.py"), kraken, os.path.join(tmp, "take2"), str(seed), str(cnt(40, 8))],
            check_tried,
        ),
        (
            "movefuzz",
            [py, os.path.join(FUZZ_DIR, "movefuzz.py"), kraken, os.path.join(tmp, "move"), str(seed), str(cnt(150, 25))],
            check_tried,
        ),
        (
            "copyfuzz",
            [py, os.path.join(FUZZ_DIR, "copyfuzz.py"), kraken, os.path.join(tmp, "copy"), str(seed), str(cnt(100, 15))],
            check_tried,
        ),
        (
            "iterfuzz",
            [py, os.path.join(FUZZ_DIR, "iterfuzz.py"), kraken, os.path.join(tmp, "iter"), str(seed), str(cnt(12, 3))],
            check_tried,
        ),
        (
            "eqfuzz",
            [py, os.path.join(FUZZ_DIR, "eqfuzz.py"), kraken, os.path.join(tmp, "eq"), str(seed), str(cnt(40, 10))],
            check_tried,
        ),
        (
            "mixfuzz",
            [py, os.path.join(FUZZ_DIR, "mixfuzz.py"), kraken, os.path.join(tmp, "mix"), str(seed), str(cnt(40, 8))],
            check_tried,
        ),
        (
            "camefuzz",
            [py, os.path.join(FUZZ_DIR, "camefuzz.py"), kraken, os.path.join(tmp, "came"), str(seed), str(cnt(40, 10))],
            check_tried,
        ),
        (
            "listfuzz",
            [py, os.path.join(FUZZ_DIR, "listfuzz.py"), kraken, os.path.join(tmp, "list"), str(seed), str(cnt(40, 10))],
            check_tried,
        ),
        (
            "orderfuzz",
            [py, os.path.join(FUZZ_DIR, "orderfuzz.py"), kraken, os.path.join(tmp, "order"), str(seed), str(cnt(40, 10))],
            check_tried,
        ),
        (
            "partfuzz",
            [py, os.path.join(FUZZ_DIR, "partfuzz.py"), kraken, os.path.join(tmp, "part"), str(seed), str(cnt(40, 10))],
            check_tried,
        ),
        (
            "lockfuzz",
            [py, os.path.join(FUZZ_DIR, "lockfuzz.py"), kraken, os.path.join(tmp, "lock"), str(seed), str(cnt(40, 10))],
            check_tried,
        ),
        (
            "keepfuzz",
            [py, os.path.join(FUZZ_DIR, "keepfuzz.py"), kraken, os.path.join(tmp, "keep"), str(seed), str(cnt(20, 5))],
            check_tried,
        ),
        (
            "slicefuzz",
            [py, os.path.join(FUZZ_DIR, "slicefuzz.py"), kraken, os.path.join(tmp, "slice"), str(seed), str(cnt(20, 5))],
            check_tried,
        ),
        (
            # 300 are more than one round over all programs.
            "shufflefuzz",
            [py, os.path.join(FUZZ_DIR, "shufflefuzz.py"), kraken, os.path.join(tmp, "shuffle"), str(seed), str(cnt(300, 20))],
            check_tried,
        ),
        (
            "optfuzz",
            [py, os.path.join(FUZZ_DIR, "optfuzz.py"), kraken, os.path.join(tmp, "opt"), str(seed), str(cnt(20, 5))],
            check_tried,
        ),
        (
            "whenfuzz",
            [py, os.path.join(FUZZ_DIR, "whenfuzz.py"), kraken, os.path.join(tmp, "when"), str(seed), str(cnt(20, 5))],
            check_tried,
        ),
        (
            "choicefuzz",
            [py, os.path.join(FUZZ_DIR, "choicefuzz.py"), kraken, os.path.join(tmp, "choice"), str(seed), str(cnt(20, 5))],
            check_tried,
        ),
        (
            "bytefuzz",
            [py, os.path.join(FUZZ_DIR, "bytefuzz.py"), kraken, os.path.join(tmp, "bytes"), str(seed), str(cnt(40, 10))],
            check_same,
        ),
        (
            "fillfuzz",
            [py, os.path.join(FUZZ_DIR, "fillfuzz.py"), kraken, os.path.join(tmp, "fill"), str(seed), str(cnt(13, 1))],
            check_filled,
        ),
        (
            "crashfuzz",
            [py, os.path.join(FUZZ_DIR, "crashfuzz.py"), kraken, os.path.join(tmp, "crash"), str(seed), str(cnt(12, 3))],
            check_crashes,
        ),
        (
            "blockfuzz",
            [py, os.path.join(FUZZ_DIR, "blockfuzz.py"), kraken, os.path.join(tmp, "block"), str(seed), str(cnt(60, 12))],
            check_blocks,
        ),
        (
            "storefuzz",
            [py, os.path.join(FUZZ_DIR, "storefuzz.py"), kraken, os.path.join(tmp, "store"), str(seed), str(cnt(4, 1))],
            check_stores,
        ),
        (
            "deepfuzz",
            [py, os.path.join(FUZZ_DIR, "deepfuzz.py"), kraken, os.path.join(tmp, "deep"), str(seed), str(cnt(20, 4))],
            check_deep,
        ),
        (
            "chainfuzz",
            [py, os.path.join(FUZZ_DIR, "chainfuzz.py"), kraken, os.path.join(tmp, "chain"), str(seed), str(cnt(100, 15))],
            check_tried,
        ),
        (
            "forfuzz",
            [py, os.path.join(FUZZ_DIR, "forfuzz.py"), kraken, os.path.join(tmp, "for"), str(seed), str(cnt(12, 2))],
            check_stored,
        ),
        (
            "newfuzz",
            [py, os.path.join(FUZZ_DIR, "newfuzz.py"), kraken, os.path.join(tmp, "new"), str(seed), str(cnt(15, 2))],
            check_stored,
        ),
        (
            "jumpfuzz",
            [py, os.path.join(FUZZ_DIR, "jumpfuzz.py"), kraken, os.path.join(tmp, "jump"), str(seed), str(cnt(12, 2))],
            check_jumps,
        ),
        (
            "letfuzz",
            [py, os.path.join(FUZZ_DIR, "letfuzz.py"), kraken, os.path.join(tmp, "let"), str(seed), str(cnt(12, 2))],
            check_lets,
        ),
        (
            "elsefuzz",
            [py, os.path.join(FUZZ_DIR, "elsefuzz.py"), kraken, os.path.join(tmp, "else"), str(seed), str(cnt(12, 2))],
            check_lets,
        ),
        (
            "iferrfuzz",
            [py, os.path.join(FUZZ_DIR, "iferrfuzz.py"), kraken, os.path.join(tmp, "iferr"), str(seed), str(cnt(12, 2))],
            check_lets,
        ),
        (
            "shiftfuzz",
            [py, os.path.join(FUZZ_DIR, "shiftfuzz.py"), kraken, os.path.join(tmp, "shift"), str(seed), str(cnt(6, 1))],
            check_shifted,
        ),
        (
            "traitfuzz",
            [py, os.path.join(FUZZ_DIR, "traitfuzz.py"), kraken, os.path.join(tmp, "trait"), str(seed), str(cnt(1, 1))],
            check_traits,
        ),
        (
            "limitfuzz",
            [py, os.path.join(FUZZ_DIR, "limitfuzz.py"), kraken, os.path.join(tmp, "limit"), str(seed), str(cnt(400, 100))],
            check_limits,
        ),
        (
            "ownfuzz",
            [py, os.path.join(FUZZ_DIR, "ownfuzz.py"), kraken, os.path.join(tmp, "own"), str(seed), str(cnt(200, 60))],
            check_own,
        ),
        (
            "armfuzz",
            [py, os.path.join(FUZZ_DIR, "armfuzz.py"), kraken, os.path.join(tmp, "arm"), str(seed), str(cnt(2, 1))],
            check_arms,
        ),
        (
            "keyfuzz",
            [py, os.path.join(FUZZ_DIR, "keyfuzz.py"), kraken, os.path.join(tmp, "key"), str(seed), str(cnt(60, 12))],
            lambda out: [],
        ),
        (
            "latekeyfuzz",
            [py, os.path.join(FUZZ_DIR, "latekeyfuzz.py"), kraken, os.path.join(tmp, "late"), str(seed), str(cnt(60, 8))],
            lambda out: [],
        ),
        (
            "libfuzz",
            [py, os.path.join(FUZZ_DIR, "libfuzz.py"), kraken, os.path.join(tmp, "lib"), str(seed), str(cnt(6, 1))],
            check_stored,
        ),
        (
            "viewfuzz",
            [py, os.path.join(FUZZ_DIR, "viewfuzz.py"), kraken, os.path.join(tmp, "view"), str(seed), str(cnt(6, 1))],
            check_stores,
        ),
        (
            "rustfuzz",
            [py, os.path.join(FUZZ_DIR, "rustfuzz.py"), kraken, os.path.join(tmp, "rust"), str(seed), str(cnt(12, 2))],
            check_rust,
        ),
        (
            "canstore",
            [py, os.path.join(FUZZ_DIR, "canstore.py"), kraken, os.path.join(tmp, "canstore")],
            lambda out: [],
        ),
        (
            "movedpointer",
            [py, os.path.join(FUZZ_DIR, "movedpointer.py"), kraken, os.path.join(tmp, "moved")] + ["--quick"] * args.quick,
            lambda out: [],
        ),
        (
            "leaveblock",
            [py, os.path.join(FUZZ_DIR, "leaveblock.py"), kraken, os.path.join(tmp, "leave")] + [f"--quick={seed}"] * args.quick,
            lambda out: [],
        ),
        (
            "hiddenpointer",
            [py, os.path.join(FUZZ_DIR, "hiddenpointer.py"), kraken, os.path.join(tmp, "hidden")] + [f"--quick={seed}"] * args.quick,
            lambda out: [],
        ),
        (
            "declfuzz",
            [py, os.path.join(FUZZ_DIR, "declfuzz.py"), kraken, os.path.join(tmp, "decl"), str(seed), str(cnt(400, 60))],
            lambda out: [],
        ),
        (
            "taskfuzz",
            [py, os.path.join(FUZZ_DIR, "taskfuzz.py"), kraken, os.path.join(tmp, "task"), str(seed), str(cnt(12, 2))],
            check_tried,
        ),
        (
            "heldfuzz",
            [py, os.path.join(FUZZ_DIR, "heldfuzz.py"), kraken, os.path.join(tmp, "held"), str(seed), str(cnt(12, 3))],
            check_tried,
        ),
        (
            "pairfuzz",
            [py, os.path.join(FUZZ_DIR, "pairfuzz.py"), kraken, os.path.join(tmp, "pair"), str(seed), str(cnt(20, 4))],
            check_tried,
        ),
        (
            "wholefuzz",
            [py, os.path.join(FUZZ_DIR, "wholefuzz.py"), kraken, os.path.join(tmp, "whole"), str(seed), str(cnt(12, 3))],
            check_tried,
        ),
        (
            "splitfuzz",
            [py, os.path.join(FUZZ_DIR, "splitfuzz.py"), kraken, os.path.join(tmp, "split"), str(seed), str(cnt(15, 4))],
            check_split,
        ),
        (
            "callfuzz",
            [py, os.path.join(FUZZ_DIR, "callfuzz.py"), kraken, os.path.join(tmp, "call"), str(seed), str(cnt(40, 10))],
            check_tried,
        ),
        (
            "resultfuzz",
            [py, os.path.join(FUZZ_DIR, "resultfuzz.py"), kraken, os.path.join(tmp, "result"), str(seed), str(cnt(60, 15))],
            check_tried,
        ),
        (
            "nestfuzz",
            [py, os.path.join(FUZZ_DIR, "nestfuzz.py"), kraken, os.path.join(tmp, "nest"), str(seed), str(cnt(80, 20))],
            check_tried,
        ),
        (
            "roundfuzz",
            [py, os.path.join(FUZZ_DIR, "roundfuzz.py"), kraken, os.path.join(tmp, "round"), str(seed), str(cnt(60, 15))],
            check_tried,
        ),
        (
            "givefuzz",
            [py, os.path.join(FUZZ_DIR, "givefuzz.py"), kraken, os.path.join(tmp, "give"), str(seed), str(cnt(60, 15))],
            check_tried,
        ),
        (
            "arrfuzz3_na",
            [py, os.path.join(TOOLS_DIR, "arrfuzz3_na.py"), kraken, os.path.join(tmp, "arr3"), str(seed), str(cnt(100, 50))],
            check_bad_count,
        ),
        (
            "fuzz2_na",
            [py, os.path.join(TOOLS_DIR, "fuzz2_na.py"), kraken, os.path.join(tmp, "fuzz2"), str(seed), str(cnt(60, 50))],
            check_fuzz2,
        ),
        (
            "mapfuzz3_na",
            [py, os.path.join(TOOLS_DIR, "mapfuzz3_na.py"), kraken, os.path.join(tmp, "map3"), str(seed), str(cnt(100, 50))],
            check_bad_count,
        ),
        (
            "takefuzz_na",
            [py, os.path.join(TOOLS_DIR, "takefuzz_na.py"), kraken, os.path.join(tmp, "take"), str(seed), str(cnt(100, 50))],
            check_bad_count,
        ),
    ]

    two_stage = [
        ("loopfuzz", "loopfuzz.py", "run_noexp.py", cnt(60, 15), check_loopfuzz_runner),
        ("recfuzz", "recfuzz.py", "run_fast.py", cnt(50, 10), check_recfuzz_runner),
    ]

    if args.only:
        only = args.only.split(",")
        names = [x[0] for x in suite + two_stage]
        if wrong := [n for n in only if n not in names]:
            os.rmdir(tmp)
            ap.error(f"--only doesn't know `{', '.join(wrong)}`. The names are: {', '.join(names)}")
        suite = [x for x in suite if x[0] in only]
        two_stage = [x for x in two_stage if x[0] in only]

    failed = []
    try:
        for name, cmd, checker in suite:
            rc, out, err, dt = run_cmd(cmd)
            # The number of programs comes after the seed.
            # A test without a seed always has the same programs.
            count = int(cmd[cmd.index(str(seed)) + 1]) if str(seed) in cmd else 1
            probs = check_output_for_failures(name, rc, out, err, checker, count)
            status = "FAIL" if probs else "PASS"
            summary = next((l.strip() for l in reversed(out.splitlines()) if l.strip()), "")
            print(f"[{status}] {name:12s} ({dt:5.1f}s)  {summary[:100]}", flush=True)
            if probs:
                failed.append((name, probs, out, err))

        # Two-stage fuzzers: loopfuzz -> run_noexp, recfuzz -> run_fast
        for name, gen_script, runner_script, n, checker in two_stage:
            progs_file = os.path.join(tmp, f"{name}.txt")
            out_dir = os.path.join(tmp, name)
            rc1, out1, err1, dt1 = run_cmd(
                [py, os.path.join(TOOLS_DIR, gen_script), progs_file, str(seed), str(n)]
            )
            if rc1 != 0:
                failed.append((name, [f"generator exited {rc1}: {err1[:300]}"], out1, err1))
                print(f"[FAIL] {name:12s} ({dt1:5.1f}s)  generator failed", flush=True)
                continue
            rc2, out2, err2, dt2 = run_cmd(
                [py, os.path.join(TOOLS_DIR, runner_script), kraken, progs_file, out_dir]
            )
            probs = check_output_for_failures(name, rc2, out2, err2, checker, n)
            status = "FAIL" if probs else "PASS"
            summary = next((l.strip() for l in reversed(out2.splitlines()) if l.strip()), "")
            print(f"[{status}] {name:12s} ({dt1 + dt2:5.1f}s)  {summary[:100]}", flush=True)
            if probs:
                failed.append((name, probs, out2, err2))

        if os.path.exists(missed):
            names = sorted(set(open(missed).read().split("\n")) - {""})
            failed.append(("left out", [f"the compiler left out `{name}`, but needed it" for name in names], "", ""))
        else:
            print("the compiler never had to check a program again")

        if failed:
            print(f"\n=== FAILURES === (repeat with --seed {seed})")
            for name, probs, out, err in failed:
                print(f"\n--- {name} ---")
                for p in probs[:20]:
                    print(" ", p)
            sys.exit(1)

        without = "" if args.proof else ", without the comparison with the Lean proof (--proof)"
        print(f"\nAll {len(suite) + len(two_stage)} fuzzers passed{without}.")
    finally:
        if not args.keep_temp and not failed:
            shutil.rmtree(tmp, ignore_errors=True)
        elif failed:
            print(f"\nKept temporary files for inspection at: {tmp}")


if __name__ == "__main__":
    main()
