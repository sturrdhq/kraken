#!/usr/bin/env python3
"""Makes regex/unicode.kr out of the Unicode data that Python has: python3 make_unicode.py

The tables have the Unicode version of the Python that runs this. run_tests.py checks them against its own Python."""

import functools
import os
import unicodedata

HERE = os.path.dirname(os.path.abspath(__file__))
LAST = 0x10FFFF

# Letters that aren't in a category for letters: the ones in circles and squares. The last two join letters, such as in Persian.
EXTRA_WORD = [*range(0x24B6, 0x24EA), *range(0x1F130, 0x1F14A), *range(0x1F150, 0x1F16A), *range(0x1F170, 0x1F18A), 0x200C, 0x200D]
# Each of these two is the same as the other, but they have no capital or small letter in common that is one character.
EXTRA_PAIRS = [(0x390, 0x1FD3), (0x3B0, 0x1FE3), (0xFB05, 0xFB06)]


def is_word(code):
    """What Unicode recommends for `\\w` (UTS 18, annex C): letters, marks, digits, `_` and its relatives."""
    category = unicodedata.category(chr(code))
    return category[0] in "LM" or category in ("Nd", "Nl", "Pc") or code in EXTRA_WORD


@functools.cache
def word_ranges():
    """Returns the first and the last character of each part of `\\w`."""
    ranges = []
    for code in range(LAST + 1):
        if is_word(code):
            if ranges and ranges[-1][1] == code - 1:
                ranges[-1][1] = code
            else:
                ranges.append([code, code])
    return tuple(map(tuple, ranges))


@functools.cache
def same_letters():
    """Returns all others that are the same letter, for each character that has some."""
    parent = {}

    def root(code):
        while parent.get(code, code) != code:
            code = parent[code]
        return code

    pairs = list(EXTRA_PAIRS)
    for code in range(LAST + 1):
        for other in (chr(code).lower(), chr(code).casefold()):
            if len(other) == 1 and ord(other) != code:
                pairs.append((code, ord(other)))
    for a, b in pairs:
        parent.setdefault(a, a)
        parent.setdefault(b, b)
        parent[root(a)] = root(b)
    groups = {}
    for code in sorted(parent):
        groups.setdefault(root(code), []).append(code)
    return {code: [other for other in group if other != code] for group in groups.values() for code in group}


def case_runs():
    """Puts characters together that are the same number away from their other case: (first, last, step, other).
    `other` is what belongs to the first one."""
    runs = []
    open_runs = {}
    for code, others in sorted(same_letters().items()):
        for other in others:
            distance = other - code
            for step in (1, 2):
                run = open_runs.get((distance, code - step))
                if run and (run[2] == step or run[0] == run[1]):
                    break
            else:
                run = [code, code, 1, other]
                runs.append(run)
            if run[1] != code:
                run[1], run[2] = code, step
            open_runs[distance, code] = run
    return sorted(runs)


def table(name, numbers):
    lines, line = [], "   "
    for number in numbers:
        text = f" {number:#x},"
        if len(line) + len(text) > 100:
            lines.append(line)
            line = "   "
        line += text
    return [f"const {name}: [u32; {len(numbers)}] = [", *lines, line, "]"]


def make():
    words = [x for low, high in word_ranges() for x in (low, high)]
    cases = [x for run in case_runs() for x in run]
    return "\n".join(
        [
            f"// Made by make_unicode.py from Unicode {unicodedata.unidata_version}. Don't change it by hand.",
            "",
            "/// All characters of `\\w`: the first and the last one of each part, in order. These are the letters, marks and",
            "/// digits of all languages, and `_` with its relatives.",
            *table("WORD", words),
            "",
            "/// Characters that are the same letter as another one if capital letters make no difference. Each part has four",
            "/// numbers: the first one, the last one, the step from one to the next, and what belongs to the first one. The",
            "/// others are as far away from theirs. The parts are in the order of their first one.",
            *table("CASES", cases),
            "",
        ]
    )


if __name__ == "__main__":
    with open(os.path.join(HERE, "regex", "unicode.kr"), "w", encoding="utf-8") as f:
        f.write(make())
