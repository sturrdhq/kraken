#!/usr/bin/env python3
"""Runs a command for scripts/remote-linux.sh and keeps a record of it: who ran it, how long it took, and the result.

    remote_runs.py <machine> <the command as the caller wrote it> -- <command...>

Everything is in ~/Library/Logs/kraken-runs, or in the folder that KRAKEN_RUNS names. Open index.html there to look
through it. agents.json gives names to sessions: {"<session id>": "Pair 1"}. If the record can't be written, the command
still runs, and its output and exit code are the same.
"""
import datetime
import fcntl
import json
import os
import re
import secrets
import select
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUNS = Path(os.environ.get("KRAKEN_RUNS") or Path.home() / "Library/Logs/kraken-runs")
TAIL = 200  # lines of output that the page shows
USAGE_AGE = 300  # seconds before Blacksmith is asked again how much was used


told = []


def careful(what, *args):
    """The record must never stop a run."""
    try:
        return what(*args)
    except Exception as error:
        if not told:
            print(f"remote_runs.py: this run may be missing in the list: {error}", file=sys.stderr)
        told.append(error)


def read(path):
    """What a JSON file has, or {} without the file or with a mistake in it. One bad file must not hide the others."""
    try:
        found = json.loads(path.read_text(encoding="utf-8"))
        return found if isinstance(found, dict) else {}
    except (OSError, ValueError):
        return {}


def write(path, text):
    new = path.with_name(f".{path.name}.{os.getpid()}")
    new.write_text(text, encoding="utf-8")
    new.replace(path)


def script(value):
    """A value as JavaScript. The page is opened as a file, where it can load scripts but not JSON."""
    return json.dumps(value, ensure_ascii=True)


def git(*args):
    done = subprocess.run(["git", *args], capture_output=True, text=True, timeout=20)
    return done.stdout.strip()


def begin(machine, command):
    for name in ("runs", "logs", "tails"):
        (RUNS / name).mkdir(parents=True, exist_ok=True)
    now = time.time()
    return {
        "id": datetime.datetime.fromtimestamp(now).strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3),
        "session": os.environ.get("CLAUDE_CODE_SESSION_ID", ""),
        "machine": machine,
        "command": command,
        "folder": os.getcwd(),
        "branch": "",
        "commit": "",
        "changed": 0,
        "start": now,
        "pid": os.getpid(),
        "state": "running",
    }


saving = threading.Lock()


def save(run, over=False):
    with saving:
        if over or "end" not in run:
            write(RUNS / "runs" / f"{run['id']}.json", json.dumps(run, indent=1))


def describe(run):
    """What can take a while. It happens next to the run, so the run never waits for it."""
    save(run)
    careful(build_page)
    run["branch"] = git("branch", "--show-current")
    run["commit"] = git("log", "-1", "--format=%h %s")
    run["changed"] = len(git("--no-optional-locks", "status", "--porcelain").splitlines())
    save(run)
    ask_usage()
    build_page()


def is_alive(run):
    shown = subprocess.run(["ps", "-o", "command=", "-p", str(run["pid"])], capture_output=True, text=True)
    return "remote_runs.py" in shown.stdout


def ask_usage():
    """What Blacksmith counted since the first of the month. Machines count when they stop."""
    path = RUNS / "usage.json"
    known = read(path)
    if time.time() - known.get("asked", 0) > USAGE_AGE:
        now = datetime.datetime.now(datetime.timezone.utc)
        first = now.replace(day=1, hour=0, minute=0, second=0)
        window = [f"{moment:%Y-%m-%dT%H:%M:%SZ}" for moment in (first, now)]
        try:
            shown = subprocess.run(
                ["blacksmith", "usage", "--start-time", window[0], "--end-time", window[1]],
                capture_output=True,
                text=True,
                timeout=8,
            )
            summary = json.loads(shown.stdout)["summary"]
            known = {"minutes": summary["billing_minutes"] + 0, "dollars": summary["cost_usd"] + 0}
        except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired):
            pass  # The older numbers stay.
        known["asked"] = time.time()
        write(path, json.dumps(known))


def build_page():
    with open(RUNS / ".lock", "w") as lock:
        for left in range(20, -1, -1):
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if not left:
                    return  # The next run builds the page.
                time.sleep(0.1)
        names = read(RUNS / "agents.json")
        runs = []
        for path in sorted((RUNS / "runs").glob("*.json"), reverse=True):
            run = read(path)
            if not {"id", "state", "session", "pid", "start"} <= run.keys():
                continue
            if run["state"] == "running" and not is_alive(run):
                run["state"] = "lost"
                write(path, json.dumps(run, indent=1))
            run["agent"] = names.get(run["session"]) or run["session"][:8] or "Terminal"
            runs.append(run)
        known = read(RUNS / "usage.json")
        write(RUNS / "runs.js", f"show({script({'runs': runs, 'usage': known, 'built': time.time()})})\n")
        page = HERE / "remote-runs.html"
        if page.exists():
            shutil.copyfile(page, RUNS / ".index.html")
            (RUNS / ".index.html").replace(RUNS / "index.html")


def finish(run, code, stopped, whole):
    """`stopped`: by a signal, or because nobody read the output any more. `whole`: the log has all of the output."""
    run["end"] = time.time()
    run["code"] = code
    text = (RUNS / "logs" / f"{run['id']}.txt").read_text(encoding="utf-8", errors="replace")
    lines = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text).splitlines()
    results, failures, wrong = [], set(), False
    for line in lines:
        if len(line) > 1000:
            continue
        if line.startswith("test result: "):
            wrong |= "FAILED" in line
            results += re.findall(r"(\d+) passed; (\d+) failed; (\d+) ignored", line)
        elif line.startswith("test ") and line.endswith(" ... FAILED"):
            failures.add(line.split()[1])
        elif re.match(r"error(\[E\d+\])?: ", line):
            wrong = True
    if results:
        run["passed"], run["failed"], run["ignored"] = (sum(int(r[i]) for r in results) for i in range(3))
    if failures:
        run["failures"] = sorted(failures)
    # `cargo test | tail` ends with 0 although tests failed, so 0 alone does not mean that anything passed.
    if stopped:
        run["state"] = "stopped"
    elif code or wrong or failures or run.get("failed"):
        run["state"] = "failed"
    else:
        run["state"] = "passed" if results and whole else "ended"
    write(RUNS / "tails" / f"{run['id']}.js", f"tail({script(run['id'])}, {script(lines[-TAIL:])})\n")
    save(run, over=True)
    build_page()


def main():
    machine, command, dashes, *real = sys.argv[1:]
    if dashes != "--" or not real:
        sys.exit(__doc__)
    run = careful(begin, machine, command)
    log = careful(lambda: open(RUNS / "logs" / f"{run['id']}.txt", "wb", buffering=0)) if run else None
    child, stopped, left, cut = None, [], [], []

    def stop(number, _frame):
        stopped.append(number)
        # Ctrl-C in a terminal goes to the command too, without our help.
        if child and not (number == signal.SIGINT and sys.stdin and sys.stdin.isatty()):
            child.send_signal(number)

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        if signal.getsignal(number) != signal.SIG_IGN:  # As after `nohup`.
            signal.signal(number, stop)

    # With `2>&1` there is one pipe for both, so that their order stays.
    here, there = os.fstat(1), os.fstat(2)
    both = (here.st_dev, here.st_ino) == (there.st_dev, there.st_ino)
    child = subprocess.Popen(
        real,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT if both else subprocess.PIPE,
        env={**os.environ, "KRAKEN_REMOTE_RUN": "1"},
    )
    if stopped:
        child.send_signal(stopped[-1])
    ended = threading.Event()

    def pass_on(source, target):
        last = b""
        while True:
            # Something that the command started can keep the output open after it has ended. Then only what is there counts.
            over = ended.is_set()
            if not select.select([source], [], [], 0 if over else 0.2)[0]:
                if over:
                    return
                continue
            data = os.read(source, 65536)
            if not data:
                return
            if log and not cut:
                try:
                    if log.write(data) != len(data):
                        cut.append(True)
                except OSError:
                    cut.append(True)
            if run and "ready" not in run:
                last = last[-100:] + data
                if re.search(rb"^(Changes synced|No changes detected)", last, re.M):
                    run["ready"] = time.time()
            try:
                while data:
                    data = data[os.write(target, data) :]
            except OSError:
                # Nobody reads the output any more. The command has to learn this, as it would without the record.
                left.append(True)
                os.close(source)
                return

    pairs = [(child.stdout, 1)] + ([] if both else [(child.stderr, 2)])
    threads = [threading.Thread(target=pass_on, args=(pipe.fileno(), to), daemon=True) for pipe, to in pairs]
    if run:
        about = threading.Thread(target=careful, args=(describe, run), daemon=True)
        about.start()
    for thread in threads:
        thread.start()
    code = child.wait()
    ended.set()
    for thread in threads:
        # A slow reader still gets everything, unless somebody stops the run.
        while thread.is_alive():
            thread.join(timeout=0.2)
            if stopped:
                thread.join(timeout=0.5)
                break
    if code < 0:
        code = 128 - code
    if run:
        about.join(timeout=2)
        careful(finish, run, code, bool(stopped or left), bool(log) and not cut)
    os._exit(code)


if __name__ == "__main__":
    main()
