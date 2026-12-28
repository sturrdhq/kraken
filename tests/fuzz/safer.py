"""Safe programs of deepfuzz.py that one compiler accepts and another one refuses. Each of them also has to run and print the right value.
Usage: safer.py <kraken before> <kraken now> <out> <seed> <count> [-v]"""
import collections, concurrent.futures as cf, os, random, re, sys
import deepfuzz as d
from storefuzz import build_and_run, errors
from jobs import JOBS
OLD, NEW, D = map(os.path.abspath, sys.argv[1:4]); SEED, COUNT = int(sys.argv[4]), int(sys.argv[5]); os.makedirs(D, exist_ok=True)


def accepted(K, name, all_):
    """The programs that are accepted, and the first error of the others."""
    left, why = dict(all_), {}
    while left:
        f, starts = d.all_of(D, name, {i: t for i, (t, _) in left.items()}); found, wrong, ok = errors(K, f, starts)
        if ok: break
        if wrong or not any(i in left for i in found):
            # A crash of the compiler is no refusal, and it can't be compared.
            if len(left) == 1: print('THE COMPILER STOPS', K, f, str(wrong or dict(found))[:200].replace('\n', ' ')); return {}, why
            ids = list(left); a, b = (accepted(K, f'{name}_{k}', {i: left[i] for i in half}) for k, half in enumerate((ids[:len(ids) // 2], ids[len(ids) // 2:]))); return {**a[0], **b[0]}, {**why, **a[1], **b[1]}
        for i in found:
            if i in left: left.pop(i); why[i] = found[i][0]
    return left, why


def one(seed):
    r = random.Random(seed); cs = [d.pick(r) for _ in range(d.CHOICES)]; n = collections.Counter(); lost = []
    for kind in ('beside', 'before'):
        all_ = {i: d.program(c, kind, i) for i, c in enumerate(cs)}
        old, _ = accepted(OLD, f'{seed}_{kind}_old', all_); new, why = accepted(NEW, f'{seed}_{kind}_new', all_)
        n[kind, 'all'] += len(all_); n[kind, 'before'] += len(old); n[kind, 'now'] += len(new); n[kind, 'only now'] += len(new.keys() - old.keys())
        for i in old.keys() & why.keys():
            f, _ = d.all_of(D, f'{seed}_{kind}_lost_{i}', {i: all_[i][0]}); out, wrong = build_and_run(OLD, f)
            safe = not wrong and out == f'@{i}\n{all_[i][1]}\n@end\n'; lost.append((kind, safe, why[i], f, cs[i]))
    return n, lost


if __name__ == '__main__':
    with cf.ThreadPoolExecutor(JOBS) as pool: results = list(pool.map(one, range(SEED, SEED + COUNT)))
    n = sum((x for x, _ in results), collections.Counter()); lost = [x for _, l in results for x in l]
    for kind in ('beside', 'before'): print(f"{kind}: {n[kind, 'all']} safe programs, accepted before {n[kind, 'before']}, now {n[kind, 'now']}; refused only now {sum(x[0] == kind for x in lost)}, accepted only now {n[kind, 'only now']}")
    print('refused only now, but NOT safe when they run:', sum(not x[1] for x in lost)); groups = collections.defaultdict(list)
    for kind, safe, why, f, c in lost: groups[kind, safe, re.sub(r'`[^`]*`', '_', why)[:80], c['make'], c['conv'] if c['make'] == 'changed' else ''].append(f)
    for k, fs in sorted(groups.items(), key=lambda x: -len(x[1])): print(len(fs), *k, fs[0], sep=' | ')
