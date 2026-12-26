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


def careful(what, *args):
    """The record must never stop a run."""
    try:
        return what(*args)
    except Exception as error:
        print(f"remote_runs.py: this run may be missing in the list: {error}", file=sys.stderr)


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
    run = {
        "id": datetime.datetime.fromtimestamp(now).strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3),
        "session": os.environ.get("CLAUDE_CODE_SESSION_ID", ""),
        "machine": machine,
        "command": command,
        "folder": os.getcwd(),
        "branch": git("branch", "--show-current"),
        "commit": git("log", "-1", "--format=%h %s"),
        "changed": len(git("status", "--porcelain").splitlines()),
        "start": now,
        "pid": os.getpid(),
        "state": "running",
    }
    save(run)
    return run


def save(run):
    write(RUNS / "runs" / f"{run['id']}.json", json.dumps(run, indent=1))
    build_page()


def is_alive(run):
    shown = subprocess.run(["ps", "-o", "command=", "-p", str(run["pid"])], capture_output=True, text=True)
    return "remote_runs.py" in shown.stdout


def usage():
    """What Blacksmith counted since the first of the month. Machines count when they stop."""
    path = RUNS / "usage.json"
    known = json.loads(path.read_text()) if path.exists() else {}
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
            known = {"minutes": summary["billing_minutes"], "dollars": summary["cost_usd"]}
        except (OSError, ValueError, KeyError, subprocess.TimeoutExpired):
            pass  # The older numbers stay.
        known["asked"] = time.time()
        write(path, json.dumps(known))
    return known


def build_page():
    with open(RUNS / ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        names_file = RUNS / "agents.json"
        names = json.loads(names_file.read_text()) if names_file.exists() else {}
        runs = []
        for path in sorted((RUNS / "runs").glob("*.json"), reverse=True):
            run = json.loads(path.read_text())
            if run["state"] == "running" and not is_alive(run):
                run["state"] = "lost"
                write(path, json.dumps(run, indent=1))
            run["agent"] = names.get(run["session"]) or run["session"][:8] or "Terminal"
            runs.append(run)
        write(RUNS / "runs.js", f"show({script({'runs': runs, 'usage': usage(), 'built': time.time()})})\n")
        page = HERE / "remote-runs.html"
        if page.exists():
            shutil.copyfile(page, RUNS / ".index.html")
            (RUNS / ".index.html").replace(RUNS / "index.html")


def finish(run, code, stopped):
    run["end"] = time.time()
    run["code"] = code
    text = (RUNS / "logs" / f"{run['id']}.txt").read_text(encoding="utf-8", errors="replace")
    text = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text)
    results = re.findall(r"^test result: .*?(\d+) passed; (\d+) failed; (\d+) ignored", text, re.M)
    if results:
        run["passed"], run["failed"], run["ignored"] = (sum(int(r[i]) for r in results) for i in range(3))
        run["failures"] = sorted(set(re.findall(r"^test (\S+).* \.\.\. FAILED$", text, re.M)))
    # `cargo test | tail` ends with 0 although tests failed.
    run["state"] = "stopped" if stopped else "failed" if code or run.get("failed") else "passed"
    write(RUNS / "tails" / f"{run['id']}.js", f"tail({script(run['id'])}, {script(text.splitlines()[-TAIL:])})\n")
    save(run)


def main():
    machine, command, dashes, *real = sys.argv[1:]
    if dashes != "--" or not real:
        sys.exit(__doc__)
    run = careful(begin, machine, command)
    log = careful(lambda: open(RUNS / "logs" / f"{run['id']}.txt", "wb")) if run else None
    child = subprocess.Popen(
        real, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env={**os.environ, "KRAKEN_REMOTE_RUN": "1"}
    )
    stopped = []

    def stop(number, _frame):
        stopped.append(number)
        child.send_signal(number)

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, stop)

    def pass_on(source, target):
        for line in iter(source.readline, b""):
            if run and "ready" not in run and re.match(rb"(Changes synced|No changes detected)", line):
                run["ready"] = time.time()
            try:
                target.write(line)
                target.flush()
            except OSError:
                pass  # Nobody reads the output any more. The record goes on.
            if log:
                try:
                    log.write(line)
                    log.flush()
                except (OSError, ValueError):
                    pass

    threads = [
        threading.Thread(target=pass_on, args=pair, daemon=True)
        for pair in ((child.stdout, sys.stdout.buffer), (child.stderr, sys.stderr.buffer))
    ]
    for thread in threads:
        thread.start()
    code = child.wait()
    for thread in threads:
        # Something that the command started can keep the output open after it has ended.
        thread.join(timeout=0.5 if stopped else 5)
    if code < 0:
        code = 128 - code
    if run:
        careful(finish, run, code, bool(stopped))
    os._exit(code)


if __name__ == "__main__":
    main()
