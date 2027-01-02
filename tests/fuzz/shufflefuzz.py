"""Puts the functions and methods of a program into another order, and compares the C code of each function. It has to stay the
same, because the order says nothing in Kraken. If it changes, something in the compiler is left over from the function before:
a loop once lost the test for its end that way, if the function before it ended with `return try f()`.
The programs are the ones of tests/programs that are right, and the tests of stdlib. Those with one file are small, so `TOGETHER`
of them become one program: then many more functions come right after each other. Each also gets some functions from `steps`.
Usage: shufflefuzz.py <kraken> <out> <seed> <count>, with one large program for each of `count`."""
import concurrent.futures as cf, difflib, glob, itertools, os, random, re, shutil, sys
from ask import ask
from jobs import JOBS

REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
KRAKEN, OUT, SEED, COUNT = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
TOGETHER = 6
STEPS = 40
START = re.compile(r"(?:pub |auto )*fn ")


def programs():
    """Each program with its name, its files, and the file with `main`."""
    found = []
    for path in sorted(glob.glob(os.path.join(REPO, "tests", "programs", "*_run.txt"))):
        with open(path, encoding="utf-8") as f:
            text = f.read()
        for part in re.split(r"(?m)^=== ", text)[1:]:
            name, body = part.split("\n", 1)
            body = re.sub(r"(?m)^//> ?.*\n?", "", body)
            pieces = re.split(r"(?m)^--- (.*)\n", body)
            files = dict(zip(pieces[1::2], pieces[2::2])) or {"main.kr": body}
            if "main.kr" in files:
                found.append((f"{os.path.basename(path)}: {name}", files, "main.kr"))
    for path in sorted(glob.glob(os.path.join(REPO, "stdlib", "test_*.kr"))):
        with open(path, encoding="utf-8") as f:
            found.append((os.path.basename(path), {os.path.basename(path): f.read()}, os.path.basename(path)))
    return [program for program in found if another_order(program[1], random.Random(0)) != program[1]]


def another_order(files, rnd):
    new = {}
    for file, text in files.items():
        for depth in (1, 0):
            text = shuffled(text, depth, rnd) if file.endswith(".kr") else text
        new[file] = text
    return new


# A comment, a character, or the start of a text.
QUIET = re.compile(r'//[^\n]*|\'(?:[^\'\\\n]|\\.[^\'\n]*)\'|(?:\bf)?(?:"""|")')


def quiet(text):
    """The text with a space for each sign of a comment, a character or a text: a brace in there opens nothing."""
    result, at = [], 0
    while found := QUIET.search(text, at):
        end = end_of(text, found)
        result += [text[at : found.start()], re.sub(r"[^\n]", " ", text[found.start() : end])]
        at = end
    return "".join(result) + text[at:]


def end_of(text, found):
    """Where the comment, the character or the text that starts here ends. In `f"{a("b")}"`, the code in braces has texts of its own."""
    at, sign = found.end(), found[0].lstrip("f")
    if not sign.startswith('"'):
        return at
    while at < len(text) and not text.startswith(sign, at):
        if text[at] == "\\" or (found[0][0] == "f" and text.startswith(("{{", "}}"), at)):
            at += 2
        elif found[0][0] == "f" and text[at] == "{":
            at = end_of_code(text, at + 1)
        else:
            at += 1
    return at + len(sign)


def end_of_code(text, at):
    """Where the code in the braces of a text ends."""
    level = 1
    while at < len(text) and level:
        if found := QUIET.match(text, at):
            at = end_of(text, found)
            continue
        level += (text[at] in "{([") - (text[at] in "})]")
        at += 1
    return at


def shuffled(text, depth, rnd):
    """The text with the functions at this depth in another order. If there are two, at least two of them move."""
    plain = quiet(text).split("\n")
    lines, level, places, start = text.split("\n"), 0, {}, None
    block = first = 0  # Methods only change places within one `struct` or `impl`.
    for at, line in enumerate(plain):
        if level == 0 and line.strip():
            block = None if line.startswith(("trait", "pub trait", "extern")) else at
        if level == depth and start is None and START.match(line.strip()) and block is not None:
            start = first = at
            while first > 0 and lines[first - 1].strip().startswith("//"):
                first -= 1
        level += sum(line.count(c) for c in "{([") - sum(line.count(c) for c in "})]")
        if start is not None and level == depth:
            places.setdefault(block if depth else 0, []).append((first, at + 1))
            start = None
    assert level == 0, "the braces of this program were read wrongly:\n" + text
    new = {}
    for parts in places.values():
        order = parts[:]
        while order == parts and len(parts) > 1:
            rnd.shuffle(order)
        new.update(zip(parts, order))
    result, at = [], 0
    for (a, b), (c, d) in sorted(new.items()):
        result += lines[at:a] + lines[c:d]
        at = b
    return "\n".join(result + lines[at:])


def functions(c):
    """The C code of each function and each table, by name. Without the line in the program, and the numbers of constants."""
    c = re.sub(r"\b(_kr_(?:lconst|aconst|quoted)_)\d+\b", r"\1N", c)
    c = re.sub(r'(\{"[^"\n]*", )\d+((?:, \d+)+\})', r"\1L\2", c)
    c = re.sub(r"(\.kr:)\d+", r"\1L", c)
    found = {}
    for m in re.finditer(r"^([^\s/#}][^\n;]*\{)\n.*?^\}", c, re.M | re.S):
        name = re.search(r"(\w+)(?:\(|\[\])", m[1])
        found.setdefault(name[1] if name else m[1], []).append(m[0])
    return {name: sorted(code) for name, code in found.items()}


def emit(folder, files, main):
    os.makedirs(folder, exist_ok=True)
    if main.startswith("test_"):
        for path in glob.glob(os.path.join(REPO, "stdlib", "*")):
            if os.path.isdir(path):
                os.symlink(os.path.abspath(path), os.path.join(folder, os.path.basename(path)))
    for name, text in files.items():
        path = os.path.join(folder, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
    q, wrong = ask(KRAKEN, "emit-c", os.path.join(folder, main))
    return q, wrong, functions(q.stdout.replace(folder, "")) if q and q.returncode == 0 else None


# What a function does in the middle, and how it ends. Each piece makes other blocks, loops and values to close.
MIDDLE = [
    "",
    "    for i in 0..xs.len() { xs[i] += n }\n",
    "    for x in &*xs { sum += x * n }\n",
    "    for i in 1..xs.len() {\n        if xs[i] > n { continue }\n        xs[i] = xs[i - 1] + n\n    }\n",
    "    let mut at = 0\n    while at < n {\n        sum += xs[at]\n        at += 2\n    }\n",
    "    let mut names: [str] = []\n    for i in 0..n { names.push(f\"{i} {n}\") }\n    sum += names.len() as int\n",
    "    let counts = [1: n, 2: sum]\n    for key, count in &counts { sum += key * count }\n",
    "    let add = |x: int| x + n\n    for x in &*xs { sum += add(x) }\n",
    "    let text = f\"{n}\"\n    for c in text { if c == '1' { sum += 1 } }\n",
]
END = [
    "    return try step{other}(xs, n - 1)\n",
    "    return try step{other}(xs, n - 1)\n",
    "    let last = try step{other}(xs, sum)\n    return last\n",
    "    let last = try step{other}(xs, sum)\n    return last + sum\n",
    "    return step{other}(xs, n) else sum\n",
    "    return sum\n",
    "    if sum > 9 { fail sum }\n    return n\n",
]


def steps(rnd, count=STEPS):
    """A program of functions with random numbers of blocks. Nobody runs it."""
    text = ""
    for i in range(count):
        text += f"fn step{i}(xs: &mut [int], n: int) -> int fails int {{\n    let mut sum = 0\n"
        text += "".join(f"    if n == {k} {{ return {k} }}\n" for k in range(rnd.randrange(4)))
        text += "".join(rnd.choices(MIDDLE, k=rnd.randrange(1, 3)))
        text += rnd.choice(END).replace("{other}", str(rnd.randrange(count))) + "}\n\n"
    calls = "".join(f"    print(step{i}(&mut xs, 1) else 0)\n" for i in range(count))
    return "steps", {"main.kr": f"{text}fn main() {{\n    let mut xs = [1, 2, 3]\n{calls}}}\n"}, "main.kr"


NAMES = re.compile(r"^(?:pub )?(?:auto )?(?:fn|struct|enum|trait|const|type|opaque|union) (\w+)", re.M)


def together(programs):
    """One program out of several with one file. Each gets its own names, also for `main`."""
    imports, texts = set(), []
    for i, (_, files, _) in enumerate(programs):
        text = files["main.kr"]
        for line in re.findall(r"^import .*$", text, re.M):
            imports.add(line)
        text = re.sub(r"^import .*\n", "", text, flags=re.M)
        names = "|".join(sorted(set(NAMES.findall(text)), key=len, reverse=True))
        texts.append(re.sub(rf"\b({names})\b", rf"\1_{i}", text))
    calls = "".join(f"    main_{i}()\n" for i in range(len(programs)))
    text = "\n".join(sorted(imports)) + "\n\n" + "\n".join(texts) + f"\nfn main() {{\n{calls}}}\n"
    return " + ".join(name for name, _, _ in programs), {"main.kr": text}, "main.kr"


def one(job):
    """How many programs could be compared, how many functions, and what is wrong. If the compiler refuses several programs in one,
    because they use the same name for two things, each one is compared alone."""
    i, programs = job
    some = steps(random.Random(f"{SEED} {i} steps"))
    result = compare(str(i), together([*programs, some])) if list(programs[0][1]) == ["main.kr"] else None
    if result:
        return len(programs), *result
    results = [compare(f"{i}_{k}", program) for k, program in enumerate(programs)]
    results = [result for result in results if result]
    done = len(results)
    if list(programs[0][1]) == ["main.kr"]:
        results.append(compare(f"{i}_steps", some) or (0, f"{i} THE COMPILER REFUSES THE FUNCTIONS OF `steps`"))
    return done, sum(n for n, _ in results), "\n".join(problem for _, problem in results if problem)


def compare(i, program):
    """How many functions the program has in C, and what is wrong. `None` if the compiler refuses it."""
    name, files, main = program
    folder = os.path.join(OUT, i)
    _, wrong, before = emit(os.path.join(folder, "a"), files, main)
    if wrong:
        return 0, f"{i} {wrong}"
    if before is None:
        shutil.rmtree(folder)
        return None
    q, wrong, after = emit(os.path.join(folder, "b"), another_order(files, random.Random(f"{SEED} {i}")), main)
    if after is None:
        return 0, f"{i} REFUSED IN ANOTHER ORDER: {wrong or q.stderr[:300]} in {folder}: {name}"
    if "fn step0" in files[main]:
        # The names stand in the order of the C code. Without this, the test could find nothing because it compares nothing.
        order, other = ([f for f in found if re.search(r"^kr_fn_step\d+(_\d+)?$", f)] for found in (before, after))
        if len(order) != STEPS or order == other:
            return 0, f"{i} NOTHING TO COMPARE: {len(order)} of {STEPS} functions found, in {'the same' if order == other else 'another'} order"
    bad = [f for f in sorted(before.keys() | after.keys()) if before.get(f) != after.get(f)]
    if not bad:
        shutil.rmtree(folder)
        return len(before), ""
    old, new = ("\n".join(code.get(bad[0], [])).split("\n") for code in (before, after))
    lines = [line for line in difflib.unified_diff(old, new, lineterm="", n=0) if not line.startswith(("---", "+++", "@@"))]
    return len(before), f"{i} OTHER CODE IN ANOTHER ORDER: {len(bad)} functions, {bad[0]}: {' | '.join(lines[:4])} in {folder}: {name}"


def jobs(all_):
    """All programs in a random order, again and again: those with one file in groups, the others alone."""
    rnd, i = random.Random(SEED), 0
    small = [program for program in all_ if list(program[1]) == ["main.kr"]]
    others = [[program] for program in all_ if list(program[1]) != ["main.kr"]]
    while True:
        rnd.shuffle(small)
        groups = [small[at : at + TOGETHER] for at in range(0, len(small), TOGETHER)] + others
        rnd.shuffle(groups)
        for group in groups:
            yield i, group
            i += 1


def main():
    all_ = programs()
    chosen = list(itertools.islice(jobs(all_), COUNT))
    with cf.ThreadPoolExecutor(JOBS) as pool:
        results = list(pool.map(one, chosen))
    tried = sum(len(group) for _, group in chosen)
    problems = [problem for _, _, problem in results if problem]
    print("\n".join(problems[:20]))
    print(f"{sum(done for done, _, _ in results)} of {tried} programs compared in another order, "
          f"{sum(n for _, n, _ in results)} functions in C; {len(problems)} programs with a problem")


if __name__ == "__main__":
    main()
