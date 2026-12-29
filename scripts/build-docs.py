#!/usr/bin/env python3
"""Writes the parts of the docs that come from other files:

- the reference of each library module, in `docs/std-<module>.md` from the heading `## Reference` on
- `docs/ref-all-methods.md`, the methods of the built-in types
- `docs/ref-a-to-z.md`, the list of everything that has a name
- `docs/changelog.md`, from `CHANGELOG.md`
- `site/js/docs-index.json`, for the search and for the links in code examples
- the version of Kraken on the pages in VERSION, from `Cargo.toml`

Run it after a change in docs/, in the standard library or of the version. `--check` only says whether something is old, or whether
the website would show a measured number, see MEASURED.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

sys.dont_write_bytecode = True
from std_source import Item, Module, modules  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
MARK = "## Reference\n"

# The website shows no measured times, because nobody gets the same ones on another computer. It says how many percent
# less or more than in the version before, and on what kind of computer. Limits such as `at most 100 ms` and facts such
# as `16 bytes at a time` are fine.
COUNT = r"(?:\d[\d.,]*|two|three|four|five|six|seven|eight|nine|ten|several|many)"
MEASURED = re.compile("|".join([
    r"\d ?(?:ns|µs|us|cycles|[KMG]i?B/s)\b",
    r"(?<!at most )(?<!at least )(?<!after )(?<!every )(?<![\d.,])\d[\d.,]* ?ms\b",
    r"\d[^.;:]{0,20} instead of (?:about )?\d",
    rf"\b{COUNT} times (?:as|faster|slower|less|more|longer)\b|\btwice as\b",
    r"\bhalf (?:of )?the (?:time|memory|cycles)\b|\bhalf as (?:long|fast|much)\b|\b(?:third|quarter|fifth|tenth|twentieth)s? (?:of the (?:time|memory)|less|more|longer|faster)\b",
    r"\bRust(?: with \w+)?: \d|\d in Rust\b",
    r"\b(?:fast|faster|slow|slower|long|longer|less|more|much)\b[^.;:]{0,20}\b(?:as|than) (?:in )?Rust\b",
]))
# The pages that say which version this is, and how they say it. Only the first two numbers are on them.
VERSION = {
    "docs/status-and-roadmap.md": r"(?<=Kraken is at version )\d+\.\d+",
    "site/index.html": r"\bv\d+\.\d+",
    "site/playground.html": r"\bv\d+\.\d+",
}
KEYWORDS = "as break continue else enum fail fails false fn for if import in let mut none pub return struct true try when while".split()


def slug(text: str) -> str:
    """The name of a heading in a link, made as in stdlib/markdown/write.kr."""
    plain = re.sub(r"[`*]|\[([^\]]*)\]\([^)]*\)", lambda m: m.group(1) or "", text)
    return "".join("-" if c.isspace() else c for c in plain.strip() if c.isspace() or c in "-_" or c.isalnum()).lower() or "section"


def first_sentence(text: str) -> str:
    para = " ".join(text.split("\n\n")[0].split("\n"))
    para = re.split(r":(?=\s*(?:-|$))", para)[0]
    m = re.match(r"(.+?[.!?])(?=\s+[A-Z`(]|$)", para)
    out = (m.group(1) if m else para).strip()
    return out if out.endswith((".", "!", "?", "`", ")")) else out + "."


def cell(text: str) -> str:
    return text.replace("|", "\\|").replace("\n", " ")


def body(text: str) -> str:
    """A comment as Markdown for a page. Code in it gets its colours, but nobody compiles it."""
    out, code, fenced = [], False, False
    lines = text.split("\n")
    for i, line in enumerate(lines):
        if line.startswith("```"):
            fenced = not fenced
            line = "```api" if fenced and line.strip() == "```" or fenced and line.strip() == "```kraken" else line
        elif not fenced and not code and line.startswith("    ") and (i == 0 or not lines[i - 1].strip()):
            out.append("```api")
            code = True
        elif code and line.strip() and not line.startswith("    "):
            while out[-1] == "":
                out.pop()
            out += ["```", ""]
            code = False
        out.append(line[4:] if code else line)
    if code:
        out.append("```")
    return "\n".join(out)


def places_in(text: str) -> dict[str, str]:
    """The link of each name in the reference of a module. A name that is there twice gets a number."""
    out: dict[str, str] = {}
    start = text.index(MARK) if MARK in text else 0
    before = len(headings(text[:start]))
    for _, title, link, _ in headings(text)[before:]:
        out.setdefault(title, link)
    return out


def status_codes() -> dict[str, str]:
    text = (ROOT / "stdlib" / "http" / "status.kr").read_text(encoding="utf-8")
    return dict(re.findall(r"^\s+(\w+) \{ (\d{3}) \}", text, re.M))


def reference(m: Module, intro: str) -> str:
    codes = status_codes() if m.name == "http" else {}
    for item in m.items:
        for part in item.parts:
            if part.owner == "Status" and part.kind == "variant" and part.name in codes:
                part.text = codes[part.name]
    fns = [i for i in m.items if i.kind == "fn"]
    consts = [i for i in m.items if i.kind == "const"]
    types = [i for i in m.items if i.kind in ("struct", "enum", "trait")]
    out = [MARK, f"Everything in `std/{m.name}`:", ""]
    out += ["| Name | What it is |", "| :--- | :--- |"]
    for i in consts + fns + types:
        out.append(f"| [`{i.name}`](#@{i.name}) | {cell(first_sentence(i.text))} |")
    out.append("")
    if consts:
        out += ["## Constants", ""]
        for i in consts:
            out += [f"### {i.name}", "", f"```api\n{i.signature}\n```", "", body(i.text), ""]
    if fns:
        out += ["## Functions", ""]
        for i in fns:
            out += [f"### {i.name}", "", f"```api\n{i.signature}\n```", "", body(i.text), ""]
    for i in types:
        out += [f"## {i.name}", "", f"```api\n{i.signature}\n```", "", body(i.text), ""]
        shown = [p for p in i.parts if p.kind in ("field", "variant")]
        if shown:
            head = "Field" if i.kind == "struct" else "Variant"
            out += [f"| {head} | Meaning |", "| :--- | :--- |"]
            out += [f"| `{cell(p.signature)}` | {cell(p.text)} |" for p in shown]
            out.append("")
        for p in i.parts:
            if p.kind == "fn":
                out += [f"### {i.name}.{p.name}", "", f"```api\n{p.signature}\n```", "", body(p.text), ""]
    text = "\n".join(out).rstrip() + "\n"
    links = places_in(intro + text)
    return re.sub(r"\(#@(\w+)\)", lambda x: f"(#{links[x.group(1)]})", text)


# ---- The pages ----

def summary() -> list[tuple[str, str, str, str]]:
    """The group, title, file and description of each page."""
    group, pages = "", []
    for line in (DOCS / "SUMMARY.md").read_text(encoding="utf-8").splitlines():
        if line.startswith("## "):
            group = line[3:].strip()
        elif m := re.match(r"- \[(.+)\]\((\S+?\.md)\)(?: — (.*))?$", line):
            pages.append((group, m.group(1).replace("`", ""), m.group(2), m.group(3) or ""))
    return pages


def bare(text: str) -> str:
    """Text without the signs of Markdown."""
    text = re.sub(r"\[((?:[^\[\]]|\[[^\]]*\])*)\]\([^)]*\)", r"\1", text)
    return re.sub(r"`|\*\*", "", text)


def headings(text: str) -> list[tuple[int, str, str, str]]:
    """The level, title, link and first sentence of each heading."""
    out, fenced, taken = [], False, {}
    lines = text.split("\n")
    for n, line in enumerate(lines):
        if line.startswith("```"):
            fenced = not fenced
        m = None if fenced else re.match(r"(#{1,4}) (.+)$", line)
        if not m:
            continue
        start = name = slug(m.group(2))
        while name in taken:
            taken[start] += 1
            name = f"{start}-{taken[start]}"
        taken[name] = 0
        about, inside = "", False
        for after in lines[n + 1:n + 14]:
            if after.startswith("```"):
                inside = not inside
            elif after.startswith("#"):
                break
            elif not inside and after.strip() and not re.match(r"[|>\-*]|\d\.", after):
                about = first_sentence(after)
                break
        title = bare(m.group(2))
        about = bare(about)
        out.append((len(m.group(1)), title, name, about))
    return out


def terms_of(text: str) -> dict[str, str]:
    """`<!-- -->` isn't Markdown here, so the names that a page explains are in `scripts/docs-terms.txt`."""
    out = {}
    for line in text.splitlines():
        if line.strip() and not line.startswith(("#", "search ", "names ", "values ")):
            names, place = line.rsplit(" = ", 1)
            for name in names.split():
                out[name] = place.strip()
    return out


def words_of(text: str) -> list[list[str]]:
    """Other words for something, for the search: the words and the place."""
    return [line.split(" ", 1)[1].rsplit(" -> ", 1) for line in text.splitlines() if line.startswith(("search ", "names ", "values "))]


TYPES = {"ref-text": "Text", "ref-lists": "Lists", "ref-bytes": "Bytes", "ref-maps": "Maps", "ref-optionals": "Optionals",
         "ref-integers": "Integers", "ref-floats": "Floats", "ref-bool-and-char": "Characters"}


def built_in_methods() -> dict[str, list[tuple[str, str, str]]]:
    """For each method of a built-in type: the type, the place and the first sentence."""
    out: dict[str, list[tuple[str, str, str]]] = {}
    for page, kind in TYPES.items():
        text = (DOCS / f"{page}.md").read_text(encoding="utf-8")
        for level, title, link, about in headings(text):
            code = text.split(f"\n### {title}\n\n```api\n", 1)
            if level == 3 and title.isidentifier() and len(code) == 2:
                # `checked_sub` stands at `checked_add`.
                names = re.findall(r"^fn (\w+)", code[1].split("\n```", 1)[0], re.M)
                for name in dict.fromkeys([title, *names]):
                    out.setdefault(name, []).append((kind, f"{page}.html#{link}", about))
    return out


def methods_page(methods: dict[str, list[tuple[str, str, str]]]) -> str:
    out = ["# Methods of Built-in Types", "", "Text, lists, bytes, maps, optionals, numbers and characters have these methods without an import.", ""]
    for page, kind in TYPES.items():
        out += [f"## {kind}", "", "| Method | What it does |", "| :--- | :--- |"]
        out += [f"| [`.{name}`]({place.replace('.html', '.md')}) | {cell(about)} |"
                for name, rows in methods.items() for k, place, about in rows if k == kind]
        out.append("")
    out += ["## Methods that several types have", ""]
    for name in sorted(n for n, rows in methods.items() if len(rows) > 1):
        out += [f"### {name}", "", "| For | What it does |", "| :--- | :--- |"]
        out += [f"| [{kind}]({place.replace('.html', '.md')}) | {cell(about)} |" for kind, place, about in methods[name]]
        out.append("")
    return "\n".join(out).rstrip() + "\n"


def make_index(mods: list[Module]) -> tuple[dict, list[str]]:
    problems: list[str] = []
    entries: list[list[str]] = []                 # title, address, kind, text
    places: set[str] = set()
    known = {}
    for group, title, file, about in summary():
        page = file.replace(".md", ".html")
        known[file] = (group, title)
        text = (DOCS / file).read_text(encoding="utf-8")
        entries.append([title, page, "page", about])
        places.add(page)
        for level, name, link, first in headings(text):
            places.add(f"{page}#{link}")
            if level == 1:
                continue
            if file.startswith("std-") and MARK in text and text.index(MARK) <= text.find(f"\n{'#' * level} "):
                continue
            if file == "ref-compiler-errors.md" and level == 3:
                said = re.search(rf"^### {name}\n.*?^error: (.*?)$", text, re.M | re.S)
                first = said.group(1).replace("`", "") if said else first
            entries.append([name, f"{page}#{link}", title, first])
    std: dict[str, str] = {}
    for m in mods:
        page = f"std-{m.name}.html"
        links = places_in((DOCS / f"std-{m.name}.md").read_text(encoding="utf-8"))
        for i in m.items:
            std[f"{m.name}.{i.name}"] = f"{page}#{links[i.name]}"
            entries.append([f"{m.name}.{i.name}", f"{page}#{links[i.name]}", "fn" if i.kind == "fn" else i.kind, first_sentence(i.text)])
            for p in i.parts:
                if p.kind == "fn":
                    link = f"{page}#{links[i.name + '.' + p.name]}"
                    std[f"{m.name}.{i.name}.{p.name}"] = link
                    entries.append([f"{m.name}.{i.name}.{p.name}", link, "method", first_sentence(p.text)])
    # A heading in the reference of a module is already in the list above.
    seen, unique = set(), []
    for e in reversed(entries):
        if e[1] not in seen:
            seen.add(e[1])
            unique.append(e)
    unique.reverse()
    source = (ROOT / "scripts" / "docs-terms.txt").read_text(encoding="utf-8")
    terms, words = terms_of(source), words_of(source)
    for names, place in words:
        if place not in places:
            problems.append(f"scripts/docs-terms.txt: there is no `{place}` for `{names}`")
    for name, rows in built_in_methods().items():
        terms[f".{name}"] = rows[0][1] if len(rows) == 1 else f"ref-all-methods.html#{slug(name)}"
    for name, place in terms.items():
        if place not in places:
            problems.append(f"scripts/docs-terms.txt: there is no `{place}` for `{name}`")
    for word in KEYWORDS:
        if word not in terms:
            problems.append(f"scripts/docs-terms.txt: the keyword `{word}` has no page")
    for file in known:
        text = (DOCS / file).read_text(encoding="utf-8")
        plain = re.sub(r"```.*?\n```", "", text, flags=re.S)
        for target in re.findall(r"\]\(([\w-]*(?:\.md)?#[\w-]+)\)", plain):
            page, place = target.split("#")
            if f"{(page or file).replace('.md', '.html')}#{place}" not in places:
                problems.append(f"docs/{file}: there is no `{target}`")
    return {"entries": unique, "terms": terms, "std": std, "words": words}, problems


def a_to_z(index: dict) -> str:
    """Every name with a link, by its first letter."""
    rows: dict[str, tuple[str, str, str]] = {}
    about = {e[1]: e[3] for e in index["entries"]}
    for name, place in index["terms"].items():
        rows[name + "\0"] = (name, place, about.get(place, ""))
    for e in index["entries"]:
        if e[2] in ("fn", "struct", "enum", "trait", "const", "method"):
            module, rest = e[0].split(".", 1)
            rows[f"{rest}\0{module}"] = (f"{rest}", e[1], f"`std/{module}` · {e[3]}")
    groups: dict[str, list] = {}
    for key in sorted(rows, key=lambda k: (re.sub(r"^\.", "", k).lower(), k)):
        first = key.lstrip(".")[:1].upper()
        groups.setdefault(first if first.isalpha() else "Symbols", []).append(rows[key])
    out = ["# A to Z", "", "Every keyword, operator, type, function and method, with a link to where it is explained.", ""]
    for letter in sorted(groups, key=lambda g: (g != "Symbols", g)):
        out += [f"## {letter}", "", "| Name | What it is |", "| :--- | :--- |"]
        for name, place, text in groups[letter]:
            code = f"`` {name} ``" if "`" in name else f"`{cell(name)}`"
            out.append(f"| [{code}]({place.replace('.html', '.md')}) | {cell(text)} |")
        out.append("")
    return "\n".join(out).rstrip() + "\n"


def changelog() -> str:
    """The programs under "Before:" are errors today, so they get a tag that check-docs.py knows.

    What stands under "Next" isn't in any version yet, so it isn't on the page. An item with `<!-- later -->` at
    its end isn't there either, until somebody takes that note out."""
    text = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    text = re.sub(r"^- .*<!-- later -->\n", "", text, flags=re.M)
    text = re.sub(r"^### .*\n+(?=^##|\Z)", "", text, flags=re.M)
    text = re.sub(r"^## Next\n.*?(?=^## |\Z)", "", text, flags=re.M | re.S)
    return re.sub(r"^(\s*Before:\n\n\s*```kraken)$", r"\1 old", text, flags=re.M)


def with_version(path: str) -> tuple[str, str | None]:
    """The page with the version from `Cargo.toml`, and what is wrong if it doesn't say a version any more."""
    number = re.search(r'^version = "(\d+\.\d+)\.', (ROOT / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
    text, count = re.subn(VERSION[path], lambda m: ("v" if m[0][0] == "v" else "") + number, (ROOT / path).read_text(encoding="utf-8"))
    return text, None if count else f"{path} doesn't say which version this is. If that is on purpose, take it out of VERSION in scripts/build-docs.py"


def measured_numbers() -> list[str]:
    """The lines of the changelog, also those under "Next", and of the docs that have a measured number in their text."""
    found = []
    for path in [ROOT / "CHANGELOG.md", *sorted(DOCS.glob("*.md"))]:
        if path.name == "changelog.md":  # the same as CHANGELOG.md
            continue
        in_code = False
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if line.lstrip().startswith("```"):
                in_code = not in_code
            elif not in_code and (hit := MEASURED.search(re.sub(r"`[^`]*`", "``", line))):
                found.append(f"{path.relative_to(ROOT)}:{number}: `{hit[0].strip()}` is a measured number, and the website shows none. "
                             "Say it in percent of the version before, such as `takes about 45% less time on Linux with x86-64`")
    return found


def main() -> int:
    check = "--check" in sys.argv
    mods, old, problems = modules(), [], []

    def put(path: Path, text: str) -> None:
        if path.exists() and path.read_text(encoding="utf-8") == text:
            return
        old.append(str(path.relative_to(ROOT)))
        if not check:
            path.write_text(text, encoding="utf-8")

    for m in mods:
        path = DOCS / f"std-{m.name}.md"
        text = path.read_text(encoding="utf-8") if path.exists() else f"# `std/{m.name}`\n\n"
        intro = text.split(MARK)[0].rstrip() + "\n\n"
        put(path, intro + reference(m, intro))
        problems += [f"std/{m.name}: `{x.owner + '.' if x.owner else ''}{x.name}` has no description"
                     for i in m.items for x in [i, *i.parts] if not x.text]
    put(DOCS / "ref-all-methods.md", methods_page(built_in_methods()))
    put(DOCS / "changelog.md", changelog())
    for page in VERSION:
        text, missing = with_version(page)
        put(ROOT / page, text)
        problems += [missing] if missing else []
    if not (DOCS / "ref-a-to-z.md").exists() and not check:
        (DOCS / "ref-a-to-z.md").write_text("# A to Z\n", encoding="utf-8")
    measured = measured_numbers()
    for p in measured:
        print("error:", p)
    if check and old:                    # the index needs the pages as they should be
        print("error: run scripts/build-docs.py, because these are old:", ", ".join(old))
        return 1
    index, _ = make_index(mods)
    put(DOCS / "ref-a-to-z.md", a_to_z(index))
    index, found = make_index(mods)
    # These lists would only be in the way in the search.
    index["entries"] = [e for e in index["entries"] if not e[1].startswith(("ref-a-to-z.html#", "ref-all-methods.html#"))]
    put(ROOT / "site" / "js" / "docs-index.json", json.dumps(index, ensure_ascii=False, separators=(",", ":")) + "\n")
    problems += found
    for p in problems:
        print("error:", p)
    if check and old:
        print("error: run scripts/build-docs.py, because these are old:", ", ".join(old))
        return 1
    print(f"{len(index['entries'])} entries, {len(index['terms'])} terms, {len(index['std'])} names in the library;", "wrote" if old else "nothing new", ", ".join(old))
    return 1 if problems or measured else 0


if __name__ == "__main__":
    raise SystemExit(main())
