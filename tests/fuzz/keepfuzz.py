"""Random loops that keep pointers into their items: `for x in &mut xs { kept.push(&mut x.s) }`. The items are structs in a list, a
map, a fixed array or a part of a list. What is kept is a field, an item of a list in the item, a part of such a list, the item
itself, or what a function makes of it. After the loop, the list changes, or what was kept is used, or both.
The compiler refuses some of the functions. The others run with memory checks and a count of what was never freed, each in a process of its own.
Usage: keepfuzz.py <kraken> <out> <seed> <count>, with 40 functions for each of `count`."""
import concurrent.futures as cf,os,random,re,subprocess,sys
from ask import ask,run, QUIET
from jobs import JOBS
K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True); N=40
TRACK=os.path.join(os.path.dirname(os.path.abspath(__file__)),'tools','track.h')
CC=['clang','-std=gnu11','-fwrapv',*QUIET,'-O1','-include','stdlib.h','-include',TRACK,'-fsanitize=address,undefined','-fno-sanitize-recover=all']
TOP='''struct In { t: str, k: int }
struct Item { s: str, n: int, ys: [int], ins: [In], o: str?, r: &mut [int] }
fn long(k: int) -> str { return f"a text that is long enough for the heap {k}" }
fn grow(xs: &mut [int]) { for i in 0..40 { xs.push(i) } }
fn sum(xs: &[int]) -> int { let mut t = 0; for x in xs { t += x }; return t }
fn give(x: &mut Item) -> &mut str { return &mut x.s }
fn view(x: &Item) -> &[int] { return x.ys[..] }
fn put(out: &mut [&mut str] from x, x: &mut Item) { out.push(&mut x.s) }
'''
KEEP=['ks.push(&mut {x}.s)','ks.push(give({x}))','put(&mut ks, {x})','kv.push(&{x}.s)','ki.push(&mut {x}.ys[0])','ki.push(&mut {x}.n)','kr.push(&{x}.ys[0])','kl.push(&mut {x}.ys)','kl.push(&mut *{x}.r)','kr.push(&{x}.r[0])',
      'kx.push({x})','kv.push(&{x}.ins[0].t)','ks.push(&mut {x}.ins[0].t)','let p = &mut {x}.s; ks.push(p)','last = &mut {x}.s','lastv = &{x}.s','let q = &mut {x}.o else {{ continue }}; ks.push(q)',
      'kp.push({x}.ys[..])','kp.push({x}.ys[1..])','kp.push(&{x}.ys)','kp.push(view({x}))','kp.push({x}.r[..1])','let w = {x}.ys[..]; kp.push(w[0..])','kr.push(&{x}.ys[..][0])','kn.push({x}.ins[..])']
CHANGE=['{x}.s = long(3)','{x}.ys = []','{x}.ys.push(4)','grow(&mut {x}.ys)','{x}.ins.clear()','{x}.o = none','{x}.n += 1','grow({x}.r)',"{x}.s.push('b')",'ks.clear()','ks = []','kv = []','ki = []','kl = []','kx = []','kr = []','kp = []','kn = []',
        'print({x}.s, {x}.n)','if {x}.n > 1 {{ break }}','if {x}.n == 1 {{ continue }}','last = none','lastv = none',"for k in &mut ks {{ k.push('c') }}",'print(kv)','print(kp)','for k in &mut kl {{ grow(*k) }}','for k in &mut ki {{ **k += 1 }}','let gone = {x}.ins.pop()','let old = replace(&mut {x}.s, str("n")); print(old)']
INSIDE=['ks.push(&mut {z}.t)','kv.push(&{z}.t)','ki.push(&mut {z}.k)','{z}.t = long(5)','{z}.k += 1','if {z}.k > 1 {{ break }}']
AFTER=['xs = []','xs.clear()','xs[0].s = long(9)','xs[0].ys = []','xs[1].ins.clear()','grow(&mut xs[0].ys)','grow(&mut a)','a = []','print(xs[0].s)','xs[1].o = none','for y in &mut xs { y.s = long(8) }','for y in &mut xs { y.ys = []; y.ins = [] }','let m2 = xs; print(m2.len())','m = [:]','arr[0].s = long(7)','xs.pop()','m.remove(1)']
USE=["for k in &mut ks { k.push('u') }",'print(ks.len()); for k in &ks { print(k.len()) }','for k in &kv { print(k.len()) }','for k in &mut ki { **k += 1 }','for k in &kr { print(*k) }','for k in &mut kl { k.push(9) }',"for k in &mut kx { k.s.push('x'); k.ys.push(1) }","if last != none { let l = last else { return }; l.push('l') }",'if lastv != none { let l = lastv else { return }; print(l.len()) }',
     'for k in kp { print(k, sum(k)) }','for k in kn { for i in k { print(i.t) } }']
def body(r,x,depth):
    """Random statements in a loop, where the items are called `x`."""
    out=[r.choice(KEEP if r.random()<.6 else CHANGE).format(x=x) for _ in range(r.randint(1,3))]
    if depth<2 and r.random()<.3:
        z=f'z{depth}'; inner='; '.join(r.choice(INSIDE).format(z=z) for _ in range(r.randint(1,2)))
        out.insert(r.randint(0,len(out)),r.choice([f'for {z} in &mut {x}.ins {{ {inner} }}',f'for {z} in &mut {x}.ys {{ ki.push({z}) }}',f'for {z} in 0..2 {{ {body(r,x,depth+2)} }}']))
    return '; '.join(out)
def function(r,i):
    new=lambda s,n,o,p: f'Item(s: long({s}), n: {n}, ys: [1, 2], ins: [In(t: long(1{s}), k: 1), In(t: long(2{s}), k: 2)], o: {o}, r: &mut {p})'
    l=['let mut a = [1, 2]; let mut b = [3, 4]; let mut c = [5]; let mut d = [6]; let mut e = [7]; let mut g = [8]',f'let mut xs = [{new(1,1,"long(20)","a")}, {new(2,2,"none","b")}]',f'let mut m = [1: {new(3,1,"none","c")}, 2: {new(4,2,"long(21)","d")}]',f'let mut arr: [Item; 2] = [{new(5,1,"none","e")}, {new(6,2,"none","g")}]',
       'let mut ks: [&mut str] = []; let mut kv: [&str] = []; let mut ki: [&mut int] = []; let mut kr: [&int] = []; let mut kl: [&mut [int]] = []; let mut kx: [&mut Item] = []; let mut last: (&mut str)? = none; let mut lastv: &str? = none; let mut kp: [&[int]] = []; let mut kn: [&[In]] = []']
    for _ in range(r.randint(1,2)):
        loop=f'for {r.choice(["x in &mut xs"]*4+["x in &mut arr","_, x in &mut m","_, x in &mut m","x in xs[r.len()..]".replace("r","c"),"x in &xs"])} {{ {body(r,"x",0)} }}'
        l.append(f'for i in 0..2 {{ {loop} }}' if r.random()<.12 else loop)
        if r.random()<.5: l.append(r.choice(AFTER))
    return f'fn f{i}() {{\n'+'\n'.join(l+r.sample(USE,r.randint(1,3)))+'\n}\n'
def one(seed):
    """Leave out what the compiler refuses, and run the rest. Gives how many functions ran, and what is wrong."""
    r=random.Random(seed); b=f'{D}{seed}'; fs=[(i,function(r,i)) for i in range(N)]
    for _ in range(6):
        text=TOP; at=[]
        for i,f in fs: at.append((text.count('\n')+1,i)); text+=f
        open(b+'.kr','w').write(text+'fn main() {\n'+''.join(f'f{i}()\n' for i,_ in fs)+'}\n'); q,wrong=ask(K,'emit-c',b+'.kr',120)
        if wrong: return 0,wrong
        if q.returncode==0: break
        lines=[int(x) for x in re.findall(r'^ *--> .*?:(\d+):\d+',q.stderr,re.M)]; bad={max((i for a,i in at if a<=x),default=None) for x in lines}
        if not bad or None in bad: return 0,f'STUCK {b}.kr '+q.stderr[:300]
        fs=[(i,f) for i,f in fs if i not in bad]
    else: return 0,f'STUCK {b}.kr is still refused without the functions that had errors: '+q.stderr[:300]
    call='    kr_fn_main();\n'
    if q.stdout.count(call)!=1: return 0,f'STUCK {b}.kr: the C code has no single call of main'
    each=''.join(f'    if (fork() == 0) {{ kr_fn_f{i}(); if (kr_live) fprintf(stderr, "LEAKED %ld blocks in f{i}\\n", kr_live); _exit(0); }}\n    wait(&st); if (st != 0) fprintf(stderr, "#%d f{i}\\n", st);\n' for i,_ in fs)
    open(b+'.c','w').write('#include <unistd.h>\n#include <sys/wait.h>\n'+q.stdout.replace(call,'    int st = 0;\n'+each)); c=subprocess.run(CC+[b+'.c','-o',b,'-lm'],capture_output=True,text=True)
    if c.returncode: return 0,f'CLANG {b}.c '+c.stderr[:300]
    g,wrong=run(b,120)
    if wrong: return 0,wrong
    if 'Sanitizer' in g.stderr or 'runtime error' in g.stderr: return 0,f'MEMORY {b}.kr in {re.findall("^#[0-9]+ (f[0-9]+)",g.stderr,re.M)}: '+g.stderr[:500]
    if 'LEAKED' in g.stderr: return 0,f'LEAK {b}.kr '+', '.join(re.findall('LEAKED.*',g.stderr))[:300]
    stops=len(re.findall(r'^#\d+ f',g.stderr,re.M))
    if g.returncode or stops!=g.stderr.count('kraken panic'): return 0,f'STOPPED {b}.kr ended with {g.returncode}: '+g.stderr[:300]
    for e in('.kr','.c',''): os.remove(b+e)
    return len(fs)-stops,''
bad=ran=0
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,(n,wrong) in zip(range(SEED,SEED+COUNT),ex.map(one,range(SEED,SEED+COUNT))):
        ran+=n; bad+=bool(wrong)
        if wrong: print(sd,wrong)
print(f'{ran} of {COUNT*N} functions accepted and ran to the end; {bad} programs with a problem')
