"""Random programs that keep something borrowed from a value of the library, while that value is changed.

    let re = Regex.new("the [a-z ]+heap") else { return }
    let m = re.find(&a) else { return }     // points into `a` and `re`
    a = str("new")
    print(m.text())

The values come from regex, json, toml, csv, path and the collections. Each source is a row of steps that end at the same text. Between
two steps the value can get a name or not, go through a function of the program, or be kept in a list or a map. The readers and the
places where the pointer is kept are those of newfuzz.py.

Each choice gives a wrong program, which the compiler has to refuse, and safe ones that it has to accept:
- beside: the same change is made to another value of the same kind.
- before: the change is made before anything is read, and then the value is made again.

Usage: libfuzz.py <kraken> <out> <seed> <count> [-v] [-s], with 40 choices for each of `count`. The options are those of newfuzz.py."""
import re
from forfuzz import main
from newfuzz import KEPT, READS, TEXT, fits

SHARED = '''import { Regex } from "std/regex"
import { Json, Member, parse } from "std/json"
import "std/toml"
import "std/csv"
import "std/path"
import { Headers, Params, parse_query } from "std/http"
import { Docs } from "std/docs"
import { BTreeMap, Deque, Pool, Set, Entry } from "std/collections"

struct At {
    t: &str

    fn show(&self, n: int) { print("<", self.t) }
    fn plus(&self, n: int) -> &str from self.t { return self.t }
}
struct Sx[T] { v: T }
struct Two[T] { v: T, w: int }
struct Note { text: str, n: int }
fn more() -> &str { return " and more text, so that all of it needs another place on the heap" }
fn yes() -> bool { return true }
fn change(t: &mut str) -> int { *t = f"another text that goes to the heap {t.len()}"; return 1 }
fn same[T](x: T) -> T from x { return x }
fn keep[T](x: T, n: int) -> T from x { return x }
fn may[T](x: T) -> T? from x { return x }
fn show(t: &str, n: int) { print("<", t) }
fn json(t: &str) -> Json { return parse(f"{{\\"a\\": [1, {{\\"b\\": \\"{t}\\"}}], \\"c\\": \\"{t}\\", \\"{t}\\": null}}") else { return Json.Null } }
fn table(t: &str) -> csv.Table { return csv.Table.parse(f"n,{t}\\n1,{t}\\n") else { return csv.Table.new([str("n")]) else { return table(t) } } }
fn config(t: &str) -> toml.Table { return toml.parse(f"c = \\"{t}\\"\\nl = [1, \\"{t}\\"]\\n[s]\\nd = \\"{t}\\"\\n") else { return toml.Table.new() } }
fn headers(t: &str) -> Headers { let mut h = Headers.new(); h.add("a", t) else { return h }; h.add("b", t) else { return h }; return h }
fn query(t: &str) -> Params { return parse_query(f"a=1&b={t}&b={t}") else { return Params(items: []) } }
fn docs(t: &str) -> Docs { return Docs.read(f"# Docs\\n\\n- [{t}](one.md)\\n") else { return docs("no") } }
fn tree(t: &str) -> BTreeMap[int, str] { let mut m: BTreeMap[int, str] = BTreeMap.new(); for i in 1..40 { let _ = m.insert(i, str(t)) }; return m }
fn names(t: &str) -> BTreeMap[str, int] { let mut m: BTreeMap[str, int] = BTreeMap.new(); let _ = m.insert(str(t), 1); return m }
fn queue(t: &str) -> Deque[str] { let mut q: Deque[str] = Deque.new(); q.push_back(str(t)); q.push_front(str(t)); return q }
fn pool(t: &str) -> Pool[Note] { let mut p: Pool[Note] = Pool.new(); let _ = p.insert(Note(text: str(t), n: 1)); return p }
fn set(t: &str) -> Set[str] { return Set.of(&[str(t)]) }
'''
# Each source: what makes the value, its changes, and the rows of steps. O is the value and E what the last step gave. A step says what it
# gives: a `pointer`, or a `new` value that holds one. A step with a `{` at its end opens a block, and X is the name in there.
OUT = ' else { return }'
TEXTS = ['O = str("a new text that goes to the heap")', 'O.push_str(more())', 'O = str("")', 'let _ = change(&mut O)', 'let q9 = &mut O; q9.push_str(more())', 'if true { let _old = replace(&mut O, str("x")) }']
FIND = [('(E.find(&O)' + OUT + ')', 'new'), ('(&E.find_all(&O)[0])', 'inside'), ('for X in E.find_all(&O) {', 'pointer'), ('for X in &E.find_all(&O) {', 'pointer')]
MATCH = [('E.text()', 'pointer'), ('(E.group(0)' + OUT + ')', 'pointer'), ('(E.group(1)' + OUT + ')', 'pointer'), ('(E.named("w")' + OUT + ')', 'pointer')]
RE = 'let re = Regex.new("(?<w>the [a-z ]+heap)")' + OUT
SOURCES = {
    'regex, the text': (f'let mut O = str("V"); {RE}', TEXTS, [[('(&re)', 'pointer')], FIND, MATCH]),
    'regex, the pattern': ('let mut O = Regex.new("(?<w>the [a-z ]+heap)")' + OUT + '; let t = str("V")', ['O = Regex.new("x")' + OUT, 'let _ = replace(&mut O, Regex.new("x")' + OUT + ')'],
                           [[('(&O)', 'pointer')], [(s.replace('&O', '&t'), g) for s, g in FIND], MATCH]),
    'regex, split': ('let mut O = str("V"); let re = Regex.new("z+")' + OUT, TEXTS, [[('re.split(&O)[0]', 'pointer'), ('for X in re.split(&O) {', 'pointer'), ('(re.split(&O).pop()' + OUT + ')', 'pointer')]]),
    'json': ('let mut O = json("V")', ['O = Json.Null', 'let _ = replace(&mut O, Json.Null)', 'when &mut O { Object(ms) { ms.clear() } _ { } }', 'when &mut O { Object(ms) { ms[1].value = Json.Null; ms[0].value = Json.Null; ms[2].name = str("") } _ { } }'],
             [[('(O.get("c")' + OUT + ')', 'pointer'), ('(((O.get("a")' + OUT + ').at(1)' + OUT + ').get("b")' + OUT + ')', 'pointer'), ('(&(O.as_object()' + OUT + ')[1].value)', 'pointer'),
               ('(((O.get("a")' + OUT + ').as_array()' + OUT + ')[1].get("b")' + OUT + ')', 'pointer')],
              [('(E.as_str()' + OUT + ')', 'pointer'), ('when E { Str(X) {', 'json')]]),
    'json, a name': ('let mut O = json("V")', ['O = Json.Null', 'let _ = replace(&mut O, Json.Null)', 'when &mut O { Object(ms) { ms.clear() } _ { } }'],
                     [[('(O.as_object()' + OUT + ')', 'pointer')], [('E[2].name[..]', 'pointer'), ('(E.get(2)' + OUT + ').name[..]', 'pointer')]]),
    'toml': ('let mut O = config("V")', ['O = toml.Table.new()', 'O.set("c", toml.Toml.Int(1)); O.set("l", toml.Toml.Int(1)); O.set("s", toml.Toml.Int(1))'],
             [[('(O.get("c")' + OUT + ')', 'pointer'), ('((O.get("l")' + OUT + ').at(1)' + OUT + ')', 'pointer'), ('((O.get("s")' + OUT + ').get("d")' + OUT + ')', 'pointer'),
               ('(((O.get("s")' + OUT + ').as_table()' + OUT + ').get("d")' + OUT + ')', 'pointer'), ('(&O.list()[0].value)', 'pointer')], [('(E.as_str()' + OUT + ')', 'pointer')]]),
    'csv': ('let mut O = table("V")', ['O = csv.Table.new([str("n")])' + OUT, 'let _ = replace(&mut O, csv.Table.new([str("n")])' + OUT + ')'],
            [[('(O.get(0, "V")' + OUT + ')', 'pointer'), ('O.rows()[0][1][..]', 'pointer'), ('O.columns()[1][..]', 'pointer')]]),
    'csv, a new row': ('let mut O = table("V")', ['for _ in 0..20 { O.add([str("a"), str("b")])' + OUT + ' }'], [[('O.rows()', 'pointer')], [('E[0][1][..]', 'pointer')]]),
    'path': ('let mut O = str("V/V.V")', TEXTS, [[('path.stem(&O)', 'pointer'), ('(path.extension(&O)' + OUT + ')', 'pointer'), ('path.dirname(&O)', 'pointer'), ('path.stem(path.basename(&O))', 'pointer')]]),
    'headers': ('let mut O = headers("V")', ['O = Headers.new()', 'for _ in 0..20 { O.add("c", "x") else { return } }', 'let _ = replace(&mut O, Headers.new())'],
                [[('(O.get("b")' + OUT + ')', 'pointer'), ('O.all("b")[0]', 'pointer'), ('for X in O.all("a") {', 'last'), ('O.list()[1].value[..]', 'pointer'), ('(O.all("a").pop()' + OUT + ')', 'pointer')]]),
    'query': ('let mut O = query("V")', ['O = query("x")', 'O.items.clear()', 'O.items[1].value = str("x"); O.items[2].value = str("x")', 'for _ in 0..20 { let _ = replace(&mut O, query("x")) }'],
              [[('(O.get("b")' + OUT + ')', 'pointer'), ('O.all("b")[1]', 'pointer'), ('for X in O.all("b") {', 'last'), ('O.items[1].value[..]', 'pointer')]]),
    'docs': ('let mut O = docs("V")', ['O = docs("x")', 'let _ = replace(&mut O, docs("x"))'], [[('O.list()', 'pointer')], [('E[0].title[..]', 'pointer'), ('(E.get(0)' + OUT + ').title[..]', 'pointer')]]),
    'tree': ('let mut O = tree("V")', ['O.clear()', 'O = BTreeMap.new()', 'for i in 1..40 { let _ = O.remove(&i) }', 'for i in 1..40 { let _ = O.insert(i, str("x")) }', 'for i in 1..40 { (O.get_mut(&i)' + OUT + ').push_str(more()) }', 'let _ = replace(&mut O, BTreeMap.new())'],
             [[('(O.get(&7)' + OUT + ')', 'last'), ('(O.min()' + OUT + ')', 'new'), ('(O.max()' + OUT + ')', 'new'), ('O.entries()[3]', 'inside'), ('for X in O.entries() {', 'pointer'), ('for X in O.iter() {', 'new'), ('(O.range(&3, none).pop()' + OUT + ')', 'new')],
              [('E.value[..]', 'pointer')]]),
    'tree, a key': ('let mut O = names("V")', ['O.clear()', 'O = BTreeMap.new()', 'let _ = replace(&mut O, BTreeMap.new())'], [[('(O.min()' + OUT + ')', 'new'), ('for X in O.entries() {', 'pointer'), ('for X in O.iter() {', 'new')], [('E.key[..]', 'pointer')]]),
    'deque': ('let mut O = queue("V")', ['O.clear()', 'let _ = O.pop_front(); let _ = O.pop_back()', 'for _ in 0..20 { O.push_back(str("x")) }', 'O.push_front(str("x"))', 'O = Deque.new()', '(O.front_mut()' + OUT + ').push_str(more()); (O.back_mut()' + OUT + ').push_str(more())'],
              [[('(O.front()' + OUT + ')[..]', 'pointer'), ('(O.back()' + OUT + ')[..]', 'pointer'), ('(O.get(1)' + OUT + ')[..]', 'pointer'), ('for X in O.iter() {', 'last'), ('({ let mut it = O.iter(); it.next() }' + OUT + ')[..]', 'pointer')]]),
    'pool': ('let mut O = pool("V")', ['O.clear()', 'O = Pool.new()', 'for _ in 0..20 { let _ = O.insert(Note(text: str("x"), n: 2)) }', 'let _ = replace(&mut O, Pool.new())'],
             [[('for X in O.iter() {', 'new'), ('({ let mut it = O.iter(); it.next() }' + OUT + ')', 'new')], [('E.value.text[..]', 'pointer')]]),
    'set': ('let mut O = set("V")', ['O.clear()', 'O = Set.new()', 'let _ = O.remove(&str("V"))', 'let _ = O.insert(str("x"))', 'let _ = replace(&mut O, Set.new())'], [[('for X, _ in O.iter() {', 'last')]]),
}
WAYS = ['E', 'E', 'E', 'same(E)', '(may(E)' + OUT + ')', '(yes() ? E : E)', '(if yes() { E } else { E })', 'Two(v: E, w: 1).v', '([E].pop()' + OUT + ')']


def pick(r):
    source = r.choice(list(SOURCES)); _, changes, rows = SOURCES[source]; steps = []
    for row in rows:
        s, gives = r.choice(row); steps.append((s, gives, r.choice(WAYS), r.random() < .5))
        if gives == 'last': break
    # A change after a step is only wrong from the first step on that reads the value.
    return {'source': source, 'steps': steps, 'change': r.choice(changes), 'when': r.choice(['read', 'read', 'kept', 'step']), 'read': r.choice(READS), 'kept': r.choice(list(KEPT)), 'step': r.randrange(next(k for k, s in enumerate(steps) if re.search(r'\bO\b', s[0])), len(steps))}


def program(c, kind, i):
    make = SOURCES[c['source']][0].replace('V', TEXT); own = lambda t, o: re.sub(r'\bO\b', o, t).replace('"V"', f'"{TEXT}"'); put = lambda t, **k: re.sub(r'\b[EXCIK]\b', lambda m: k.get(m[0], m[0]), t)
    if c['source'].startswith('regex'): make = make.replace('"' + TEXT + '"', f'"zz ({TEXT}) zz"' if 'split' not in c['source'] else f'"{TEXT}"')
    changed = 'a' if kind == 'wrong' else 'b'; C = own(c['change'], changed); I = f'{{ {C}; 1 }}'; lines = ['let mut m = 0', own(make, 'a')]
    # The other value has names of its own. A change before everything is followed by the same value again.
    if kind == 'beside': lines.append('let mut b = same({ ' + own(make, 'a') + '; a })')
    if kind == 'before': first = own(make, 'a').split('; let ')[0]; lines += [own(c['change'], 'a'), first.replace('let mut a', 'a', 1)]; C, I = 'm += 1', 'm'
    kept, store, read = KEPT[c['kept']]; ends = []; e = ''; named = True
    if c['when'] == 'kept': lines.append(kept)
    for k, (s, gives, way, name) in enumerate(c['steps']):
        s = put(own(s, 'a'), E=e, X=f'x{k}')
        if s.endswith('{'): lines.append(s); ends.append('} _ { } }' if gives == 'json' else ' }' * (s.count('{') - s.count('}'))); e = f'x{k}'
        else: e = put(way, E=s) if gives in ('new', 'pointer', 'last') else s
        if gives == 'last': e += '[..]'
        if c['when'] == 'step' and c['step'] == k and name and not s.endswith('{') and gives != 'inside': lines += [f'let y{k} = {e}', C]; e = f'y{k}'
        elif c['when'] == 'step' and c['step'] == k: e = f'keep({e}, {I})'
        elif name and not s.endswith('{') and gives != 'inside': lines.append(f'let y{k} = {e}'); e = f'y{k}'
    if c['when'] == 'step': lines.append(f'print("<", {e})')
    elif c['when'] == 'read': lines.append(put(c['read'], K=e, C=C, I=I))
    else: lines.append(put(store, K=e))
    # A `for` over a tree goes through many values with the same text. One is enough.
    lines += ['break'] * any(s.startswith('for ') for s, *_ in c['steps']); lines += ends[::-1]
    if c['when'] == 'kept': lines += [C, f'print("<", {read})']
    lines.append('print("m", m)'); return f'fn go_{i}() {{\n' + ''.join(f'    {l.strip()}\n' for l in lines) + '}\n'


def programs(c):
    # A pointer that is read out of a new value without a name can't always be kept.
    unnamed = any(g == 'inside' or g == 'new' and not n for _, g, _, n in c['steps'][:-1])
    return lambda i: program(c, 'wrong', i), [(k, lambda i, k=k: program(c, k, i), not unnamed, fits) for k in ('beside', 'before')], True


def smaller(c):
    for k, (s, g, way, name) in enumerate(c['steps']):
        if way != 'E': yield {**c, 'steps': [*c['steps'][:k], (s, g, 'E', name), *c['steps'][k + 1:]]}
    for part, simple in (('kept', 'variable'), ('read', READS[0]), ('change', SOURCES[c['source']][1][0])):
        if c[part] != simple: yield {**c, part: simple}


if __name__ == '__main__': main(SHARED, pick, programs, smaller)
