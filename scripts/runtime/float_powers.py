#!/usr/bin/env python3
"""Makes the two tables of powers of ten in src/runtime/floats.h, and checks that they give every power exactly.

    scripts/runtime/float_powers.py          prints both tables
    scripts/runtime/float_powers.py check    compares them with the ones in the file
"""

import os
import re
import sys

STEP = 28
FIRST, LAST = -13, 11  # the large ones are 10^(FIRST * STEP) to 10^(LAST * STEP)


def highest_bits(power, count):
    """The highest `count` bits of 10^power, rounded down. A factor of 2 changes none of them, so 5 is enough."""
    above, below = (5**power, 1) if power >= 0 else (1, 5**-power)
    shift = count - above.bit_length() + below.bit_length()
    for shift in (shift - 1, shift, shift + 1):
        bits = (above << shift) // below if shift >= 0 else above // (below << -shift)
        if bits.bit_length() == count:
            return bits
    raise AssertionError(power)


def main():
    small = [highest_bits(power, 64) for power in range(STEP)]
    large = [highest_bits(STEP * at, 192) for at in range(FIRST, LAST + 1)]
    for power in range(-342, 325):
        both = large[power // STEP - FIRST] * small[power % STEP]
        assert both >> (both.bit_length() - 128) == highest_bits(power, 128), power

    parts = [[one >> move & (1 << 64) - 1 for move in (128, 64, 0)] for one in large]
    if sys.argv[1:] == ["check"]:
        path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../src/runtime/floats.h")
        numbers = [int(n, 16) for n in re.findall(r"\b0x[0-9a-f]{16}\b", open(path).read())]
        wanted = small + [n for part in parts for n in part]
        assert numbers[: len(wanted)] == wanted, "the tables in floats.h are not right"
        return
    for at in range(0, STEP, 4):
        print("    " + ", ".join(f"0x{n:016x}" for n in small[at : at + 4]) + ",")
    print()
    for at, part in enumerate(parts, FIRST):
        print("    {" + ", ".join(f"0x{n:016x}" for n in part) + f"}}, /* 10^{at * STEP} */")


main()
