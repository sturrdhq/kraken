"""Reads what the standard library offers from its source: the modules in stdlib/ and the ones in src/stdlib.rs."""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from pathlib import Path

from std_notes import note

ROOT = Path(__file__).resolve().parent.parent
ITEM = re.compile(r"^(\s*)pub (?:auto )?(fn|struct|enum|trait|const) ([A-Za-z_]\w*)")


@dataclass
class Item:
    kind: str                      # fn, struct, enum, trait, const, field or variant
    name: str
    signature: str                 # as in the source, without `pub` and without the body
    text: str                      # the comment above it
    owner: str = ""                # the type around it
    parts: list["Item"] = field(default_factory=list)


@dataclass
class Module:
    name: str
    text: str
    items: list[Item]


# `website` is only for the tests. What people need of `traits` is in every file without an import: see ref-traits.md.
INTERNAL = ("website", "traits")


def sources() -> dict[str, list[tuple[str, str]]]:
    """The files of each module, by its name."""
    found: dict[str, list[tuple[str, str]]] = {}
    for folder in sorted((ROOT / "stdlib").iterdir()):
        if folder.is_dir() and folder.name not in INTERNAL and not folder.name.startswith((".", "_")):
            files = [(p.name, p.read_text(encoding="utf-8")) for p in sorted(folder.glob("*.kr"))]
            if files:
                found[folder.name] = files
    rust = (ROOT / "src" / "stdlib.rs").read_text(encoding="utf-8")
    texts = dict(re.findall(r'^(?:const|static) (STD_\w+): &str = r#"(.*?)"#;', rust, re.S | re.M))
    listed = rust[re.search(r"^(?:const|static) RUNTIME_FILES", rust, re.M).start():]
    for module, file, const in re.findall(r'\("(\w+)", "([\w.]+)", (STD_\w+)\)', listed[: listed.index("];")]):
        found.setdefault(module, []).append((file, texts[const]))
    return dict(sorted(found.items()))


def comment_above(lines: list[str], at: int) -> str:
    out: list[str] = []
    while at > 0 and lines[at - 1].strip().startswith("///"):
        at -= 1
        out.append(lines[at].strip()[3:].removeprefix(" "))
    if not out:                          # some fields and variants have a comment with two slashes
        while at > 0 and re.match(r"^\s+//(?!/)", lines[at - 1]):
            at -= 1
            out.append(lines[at].strip()[2:].strip())
    return "\n".join(reversed(out)).strip()


def signature(lines: list[str], at: int) -> tuple[str, int]:
    """The signature that starts in this line, and the line after it. It ends before the `{` of the body."""
    out, depth = [], 0
    for i in range(at, len(lines)):
        line, cut = lines[i], None
        for j, c in enumerate(line):
            if c in "([":
                depth += 1
            elif c in ")]":
                depth -= 1
            elif c == "{" and depth == 0:
                cut = j
                break
        out.append((line if cut is None else line[:cut]).strip())
        if cut is not None or depth == 0:
            break
    text = out[0]
    for part in out[1:]:
        text += part if text.endswith("(") or part.startswith(")") else " " + part
    text = text.replace(",)", ")").replace(", )", ")").rstrip()
    return re.sub(r"\bpub ", "", text), i + 1


def end_of_block(lines: list[str], at: int, indent: str) -> int:
    """The line of the `}` that closes the block which starts in this line."""
    if lines[at].rstrip().endswith("}") or "{" not in "".join(lines[at:at + 12]):
        return at
    for i in range(at, len(lines)):
        if lines[i].rstrip() == indent + "}":
            return i
    return len(lines) - 1


def read_items(text: str) -> list[Item]:
    lines = text.split("\n")
    items: list[Item] = []
    i = 0
    while i < len(lines):
        m = ITEM.match(lines[i])
        if not m or m.group(1):
            i += 1
            continue
        kind, name = m.group(2), m.group(3)
        head, after = signature(lines, i)
        item = Item(kind, name, head, comment_above(lines, i))
        items.append(item)
        if kind in ("struct", "enum", "trait"):
            end = end_of_block(lines, i, "")
            item.parts = read_parts(lines, i + 1, end, name, kind)
            i = end
        elif kind == "fn":
            i = max(after - 1, end_of_block(lines, i, ""))
        i += 1
    return items


def read_parts(lines: list[str], start: int, end: int, owner: str, kind: str) -> list[Item]:
    parts: list[Item] = []
    i = start
    while i < end:
        line = lines[i]
        m = ITEM.match(line)
        if m and m.group(1) == "    ":
            head, after = signature(lines, i)
            parts.append(Item("fn", m.group(3), head, comment_above(lines, i), owner))
            i = max(after - 1, end_of_block(lines, i, "    "))
        elif kind == "trait" and (f := re.match(r"^    fn (\w+)", line)):   # as public as the trait
            head, after = signature(lines, i)
            parts.append(Item("fn", f.group(1), head, comment_above(lines, i), owner))
            i = max(after - 1, end_of_block(lines, i, "    ") if "{" in lines[after - 1] else 0)
        elif re.match(r"^    fn |^    auto fn ", line):
            name = re.match(r"^    (?:auto )?fn (\w+)", line).group(1)
            if name in ("equals", "next"):   # these work everywhere, also without a `pub`
                head, _ = signature(lines, i)
                if name == "next":
                    parts.append(Item("fn", name, head, comment_above(lines, i), owner))
            i = end_of_block(lines, i, "    ")
        elif kind == "struct" and (f := re.match(r"^    pub (\w+): (.+?),?$", line)):
            parts.append(Item("field", f.group(1), f"{f.group(1)}: {f.group(2)}", comment_above(lines, i), owner))
        elif kind == "enum" and (v := re.match(r"^    ([A-Z]\w*)(\(.*\))?(?:\s*//.*)?$", line)):
            parts.append(Item("variant", v.group(1), line.strip(), comment_above(lines, i), owner))
        i += 1
    return parts


def modules() -> list[Module]:
    out = []
    for name, files in sources().items():
        items: list[Item] = []
        about = ""
        for _, text in files:
            first = re.match(r"((?:///.*\n)+)\n", text) or re.match(r"((?:///.*\n)+)//[^/]", text)
            if first and not about:
                about = "\n".join(l[3:].strip() for l in first.group(1).strip().split("\n"))
            items += read_items(text)
        for item in items:
            for x in [item, *item.parts]:
                x.text = x.text or note(name, x.owner, x.name)
        out.append(Module(name, about, items))
    return out


if __name__ == "__main__":
    for m in modules():
        print(f"{m.name:12} {len(m.items):3} items {sum(len(i.parts) for i in m.items):4} parts")
        for i in m.items:
            for x in [i, *i.parts]:
                if not x.text:
                    print("    no text:", x.owner + "." if x.owner else "", x.signature[:120])
