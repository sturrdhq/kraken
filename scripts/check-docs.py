#!/usr/bin/env python3
"""Extract and verify every Kraken code snippet in docs/ against the real kraken compiler."""

from __future__ import annotations

import argparse
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

FENCE_RE = re.compile(r"^```([^\n]*)$")
FILE_MARKER_RE = re.compile(r"^\s*//\s*file:\s*(\S+)\s*$")
OUTPUT_MARKER_RE = re.compile(r"^\s*//>\s?(.*)$")
EXPECT_ERR_RE = re.compile(r"^\s*//\s*expect-error:\s*(.+?)\s*$")


@dataclass
class Block:
    path: Path
    line: int
    lang: str
    tags: list[str]
    code: str
    next_output_block: str | None = None


def parse_blocks(md_path: Path) -> list[Block]:
    lines = md_path.read_text(encoding="utf-8").splitlines()
    raw_blocks: list[tuple[int, int, str, list[str], str]] = []
    i = 0
    while i < len(lines):
        m = FENCE_RE.match(lines[i])
        if not m:
            i += 1
            continue
        info = m.group(1).strip()
        parts = info.split() if info else []
        lang = parts[0].lower() if parts else ""
        tags = [p.lower() for p in parts[1:]]
        start_line = i + 1
        i += 1
        buf: list[str] = []
        while i < len(lines) and not lines[i].startswith("```"):
            buf.append(lines[i])
            i += 1
        end_line = i + 1
        i += 1
        raw_blocks.append((start_line, end_line, lang, tags, "\n".join(buf)))

    blocks: list[Block] = []
    for idx, (start_line, end_line, lang, tags, code) in enumerate(raw_blocks):
        if lang != "kraken":
            continue
        next_out = None
        if idx + 1 < len(raw_blocks):
            next_start, _, next_lang, _, next_code = raw_blocks[idx + 1]
            if next_lang in ("text", "output", "console"):
                between = [
                    ln.strip()
                    for ln in lines[end_line : next_start - 1]
                    if ln.strip()
                ]
                # Only attach immediately following output blocks (0-2 short caption lines between).
                if len(between) <= 2 and any(
                    ln.startswith(("error:", "warning:", "kraken panic:"))
                    for ln in next_code.splitlines()
                ):
                    next_out = next_code
        blocks.append(Block(md_path, start_line, lang, tags, code, next_out))
    return blocks


def extract_expected_stdout(code: str) -> list[str]:
    return [
        m.group(1)
        for ln in code.splitlines()
        if (m := OUTPUT_MARKER_RE.match(ln)) is not None
    ]


def extract_expected_errors(code: str, next_output_block: str | None) -> list[str]:
    expected = [
        m.group(1)
        for ln in code.splitlines()
        if (m := EXPECT_ERR_RE.match(ln)) is not None
    ]
    if next_output_block:
        for ln in next_output_block.splitlines():
            stripped = ln.strip()
            if stripped.startswith("error:"):
                expected.append(stripped)
            elif stripped.startswith("= help:"):
                expected.append(stripped)
    return expected


class TooSlow(Exception):
    """A command didn't end in time. That says nothing about the program if the computer is busy."""


seconds = 20    # for each command. Programs that need longer run again at the end, alone and with more time.


def run_cmd(cmd: list[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    p = subprocess.Popen(
        cmd,
        cwd=cwd,
        text=True,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    )
    try:
        out, err = p.communicate(timeout=seconds)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)    # also the program that `kraken run` has started, but not what that one started itself
        p.communicate()
        raise TooSlow(f"it didn't end after {seconds} seconds") from None
    return subprocess.CompletedProcess(cmd, p.returncode, out, err)


def verify_stdout(actual: str, expected_lines: list[str]) -> str | None:
    if not expected_lines:
        return None
    actual_lines = actual.splitlines()
    if actual_lines != expected_lines:
        return (
            f"stdout mismatch:\n"
            f"  expected: {expected_lines!r}\n"
            f"  actual:   {actual_lines!r}"
        )
    return None


def copy_stdlib(repo_root: Path, dest: Path) -> None:
    stdlib_dir = repo_root / "stdlib"
    if not stdlib_dir.is_dir():
        return
    for entry in sorted(stdlib_dir.iterdir()):
        if entry.is_dir() and not entry.name.startswith("."):
            shutil.copytree(entry, dest / entry.name)


def check_block(block: Block, kraken_bin: str, repo_root: Path) -> tuple[str, str | None]:
    tags = set(block.tags)
    if "ignore" in tags or "skip" in tags:
        return ("invalid-tag", "unverified ignore/skip tag is not allowed in docs/")

    with tempfile.TemporaryDirectory(prefix="kraken-doc-") as tmp:
        tmp_dir = Path(tmp)

        if "stdlib" in tags:
            copy_stdlib(repo_root, tmp_dir)

        if "project" in tags or "project-error" in tags:
            files: dict[str, list[str]] = {}
            current_file: str | None = None
            for ln in block.code.splitlines():
                m = FILE_MARKER_RE.match(ln)
                if m:
                    current_file = m.group(1)
                    files[current_file] = []
                else:
                    if current_file is None:
                        return ("project", "project block missing leading `// file: <name>` marker")
                    files[current_file].append(ln)
            if not files:
                return ("project", "project block has no files")
            for rel, flines in files.items():
                out_path = tmp_dir / rel
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_text("\n".join(flines) + "\n", encoding="utf-8")

            # With a `kraken.toml`, everything runs in its folder and without the name of a file. If there are several,
            # one belongs to the program, and the others to its libraries.
            tomls = [Path(rel).parent for rel in files if Path(rel).name == "kraken.toml"]
            programs = [folder for folder in tomls if (folder / "src/main.kr").as_posix() in files]
            if tomls:
                entry = []
                tmp_dir = tmp_dir / (programs or tomls)[0]
            else:
                entry = ["main.kr" if "main.kr" in files else next(iter(files))]
            if "project-error" in tags:
                # What clang finds in a header only comes when the program is built.
                subcmd = "build" if "build" in tags else "check"
                res = run_cmd([kraken_bin, subcmd, *entry], tmp_dir)
                combined = res.stdout + "\n" + res.stderr
                if res.returncode == 0:
                    return ("project-error", f"expected compiler error, but kraken {subcmd} succeeded")
                expected_errs = extract_expected_errors(block.code, block.next_output_block)
                if not expected_errs:
                    return (
                        "project-error",
                        "project-error block must assert at least one expected error (via a following text output block or `// expect-error:`)",
                    )
                for needle in expected_errs:
                    if needle not in combined:
                        return (
                            "project-error",
                            f"expected error substring not found: {needle!r}\nactual output:\n{combined}",
                        )
                return ("project-error", None)

            has_main = any("fn main(" in "\n".join(fl) for fl in files.values())
            # Objective-C and frameworks can only be built on a Mac. `kraken check` works everywhere.
            only_check = "check" in tags or ("mac" in tags and sys.platform != "darwin")
            subcmd = "run" if has_main and not only_check else "check"
            res = run_cmd([kraken_bin, subcmd, *entry], tmp_dir)
            if res.returncode != 0:
                return (
                    f"project-{subcmd}",
                    f"kraken {subcmd} failed (exit {res.returncode}):\n{res.stdout}{res.stderr}",
                )
            if subcmd == "run":
                err = verify_stdout(res.stdout, extract_expected_stdout(block.code))
                if err:
                    return ("project-run", err)
            return (f"project-{subcmd}", None)

        code = block.code
        if "body" in tags:
            indented = "\n".join(f"    {ln}" if ln.strip() else "" for ln in code.splitlines())
            code = f"fn main() {{\n{indented}\n}}\n"

        src_file = tmp_dir / "snippet.kr"
        src_file.write_text(code + "\n", encoding="utf-8")

        if "old" in tags:    # a program from before a change, in the changelog
            res = run_cmd([kraken_bin, "check", str(src_file)], tmp_dir)
            return ("old", None if res.returncode != 0 else "this program still compiles, so nothing broke it")

        if "error" in tags or "lint" in tags:
            # The page shows what people see first, which is the text of `kraken check`.
            # What clang finds in a header only comes when the program is built.
            subcmd = "lint" if "lint" in tags else "build" if "build" in tags else "check"
            res = run_cmd([kraken_bin, subcmd, str(src_file)], tmp_dir)
            combined = res.stdout + "\n" + res.stderr
            if res.returncode == 0:
                return ("error", f"expected kraken {subcmd} to fail, but it succeeded")
            expected_errs = extract_expected_errors(block.code, block.next_output_block)
            if not expected_errs:
                return (
                    "error",
                    "error/lint block must assert at least one expected error (via a following text output block or `// expect-error:`)",
                )
            for needle in expected_errs:
                if needle not in combined:
                    return (
                        "error",
                        f"expected error substring not found: {needle!r}\nactual output:\n{combined}",
                    )
            return ("error", None)

        has_main = "fn main(" in code
        if "check" in tags or (not has_main and "run" not in tags):
            res = run_cmd([kraken_bin, "check", str(src_file)], tmp_dir)
            if res.returncode != 0:
                return (
                    "check",
                    f"kraken check failed (exit {res.returncode}):\n{res.stdout}{res.stderr}",
                )
            return ("check", None)

        res = run_cmd([kraken_bin, "run", str(src_file)], tmp_dir)
        if "panic" in tags:
            if res.returncode == 0 or "kraken panic:" not in res.stderr:
                return ("panic", f"expected a panic (exit {res.returncode}):\n{res.stdout}{res.stderr}")
            for needle in (block.next_output_block or "").splitlines():
                if needle.startswith("kraken panic:") and needle not in res.stderr:
                    return ("panic", f"expected {needle!r}, got:\n{res.stderr}")
            return ("panic", verify_stdout(res.stdout, extract_expected_stdout(block.code)))
        if res.returncode != 0:
            return (
                "run",
                f"kraken run failed (exit {res.returncode}):\n{res.stdout}{res.stderr}",
            )
        err = verify_stdout(res.stdout, extract_expected_stdout(block.code))
        if err:
            return ("run", err)
        return ("run", None)


LINK_RE = re.compile(r"\[(?:[^\[\]]|\[[^\[\]]*\])+\]\(([^)#]+\.md)(?:#[^)]*)?\)")


def check_links_and_summary(docs_dir: Path, repo_root: Path) -> list[str]:
    errors: list[str] = []
    all_md = sorted(docs_dir.rglob("*.md"))
    summary_path = docs_dir / "SUMMARY.md"
    summary_links: set[Path] = set()

    for md_path in all_md:
        text = md_path.read_text(encoding="utf-8")
        # Strip fenced code blocks before checking links.
        in_fence = False
        for lineno, line in enumerate(text.splitlines(), 1):
            if line.startswith("```"):
                in_fence = not in_fence
                continue
            if in_fence:
                continue
            for m in LINK_RE.finditer(line):
                target = m.group(1)
                if target.startswith(("http://", "https://")):
                    continue
                resolved = (md_path.parent / target).resolve()
                if not resolved.exists():
                    rel = md_path.relative_to(repo_root)
                    errors.append(f"FAIL {rel}:{lineno} [link]\nbroken markdown link: {target}")
                elif md_path == summary_path:
                    summary_links.add(resolved)

    if summary_path.exists():
        for md_path in all_md:
            if md_path == summary_path:
                continue
            if md_path.resolve() not in summary_links:
                rel = md_path.relative_to(repo_root)
                errors.append(f"FAIL docs/SUMMARY.md [summary]\ndoc page not listed in SUMMARY.md: {rel}")
    return errors


def resolve_kraken(explicit: str | None, repo_root: Path) -> str:
    if explicit:
        return explicit
    env_bin = os.environ.get("KRAKEN_BIN")
    if env_bin:
        return env_bin
    found = shutil.which("kraken")
    if found:
        return found
    candidates = [
        Path.home() / ".cargo" / "bin" / "kraken",
        repo_root / "target" / "release" / "kraken",
        repo_root / "target" / "debug" / "kraken",
    ]
    for candidate in candidates:
        if candidate.is_file():
            return str(candidate)
    sys.exit("error: kraken binary not found on PATH, in ~/.cargo/bin/kraken, or in target/")


def check_all(blocks: list[Block], jobs: int, kraken_bin: str, repo_root: Path) -> list[tuple[str, str | None]]:
    global seconds

    def check(block: Block) -> tuple[str, str | None]:
        try:
            return check_block(block, kraken_bin, repo_root)
        except TooSlow as e:
            return ("slow", str(e))

    with ThreadPoolExecutor(jobs) as pool:
        results = list(pool.map(check, blocks))
    slow = [i for i, (mode, _) in enumerate(results) if mode == "slow"]
    if slow:
        print(f"{len(slow)} took longer than {seconds} seconds and run again, one after the other.", file=sys.stderr)
        seconds = 90
        for i in slow:
            results[i] = check(blocks[i])
    return results


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify all Kraken code snippets in docs/.")
    parser.add_argument("--kraken", help="Path to kraken compiler binary")
    parser.add_argument("--jobs", type=int, default=4, help="How many snippets to check at the same time")
    parser.add_argument("paths", nargs="*", help="Specific markdown files or directories to check")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    kraken_bin = resolve_kraken(args.kraken, repo_root)

    if args.paths:
        md_files: list[Path] = []
        for raw in args.paths:
            p = Path(raw)
            if p.is_dir():
                md_files.extend(sorted(p.rglob("*.md")))
            else:
                md_files.append(p)
    else:
        docs_dir = repo_root / "docs"
        if not docs_dir.is_dir():
            sys.exit(f"error: docs directory not found at {docs_dir}")
        md_files = sorted(docs_dir.rglob("*.md"))

    counts: dict[str, int] = {}
    failures: list[str] = []
    total = 0

    blocks = [block for md_path in md_files for block in parse_blocks(md_path)]
    for block, (mode, err) in zip(blocks, check_all(blocks, args.jobs, kraken_bin, repo_root)):
        total += 1
        counts[mode] = counts.get(mode, 0) + 1
        path = block.path
        rel = path.relative_to(repo_root) if path.is_relative_to(repo_root) else path
        if err:
            failures.append(f"FAIL {rel}:{block.line} [{mode}]\n{err}")

    if not args.paths:
        failures.extend(check_links_and_summary(repo_root / "docs", repo_root))

    if failures:
        for msg in failures:
            print(msg, file=sys.stderr)
            print("-" * 60, file=sys.stderr)
        print(f"FAILED: {len(failures)} of {total} snippets failed.", file=sys.stderr)
        return 1

    breakdown = ", ".join(f"{k}={v}" for k, v in sorted(counts.items()))
    print(f"OK: verified {total} Kraken snippets across {len(md_files)} docs files ({breakdown}).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
