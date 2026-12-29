# Random functions that use text-keyed maps with every kind of key. Accepted ones run under ASan with leak tracking.
import random,subprocess,sys,os,re,concurrent.futures as cf
from collections import Counter
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
from jobs import JOBS
from ask import QUIET,lost
K,out,seed,n=os.path.abspath(sys.argv[1]),os.path.abspath(sys.argv[2]),int(sys.argv[3]),int(sys.argv[4]); os.makedirs(out,exist_ok=True)
TR=os.path.dirname(os.path.abspath(__file__))+'/track.h'
PRE='''struct U {
    name: str
    tags: [str]
    nick: str?
    n: int
}
struct O {
    mi: [str: int]
    mu: [str: U]
    ml: [str: [str]]
    ms: [str: str]
}
struct R {
    mi: &mut [str: int]
    mu: &mut [str: U]
    ml: &mut [str: [str]]
    ms: &mut [str: str]
}
fn mk(n: int) -> str { return n % 3 == 0 ? str("alpha-key-alpha") : (n % 3 == 1 ? str("beta-key-beta-b") : str("gamma-key-gamma")) }
fn eat(s: str) -> int { return s.len() as int }
fn eatu(u: U) -> int { return u.n + u.name.len() as int }
fn echo(s: str) -> str { return s }
fn view(s: &str) -> &str { return s }
fn ln(s: &str) -> int { return s.len() as int }
fn add(p: &mut int, n: int) { *p += n }
fn setn(p: &mut str, s: &str) { *p = s.copy() }
fn mku(n: int) -> U { return U(name: mk(n), tags: [mk(n), mk(n + 1)], nick: n % 2 == 0 ? mk(n) : none, n: n) }
fn size(m: &[str: U]) -> int { return m.len() as int }
fn grow(m: &mut [str: int], n: int) -> int { for i in 0..n { m[mk(i).copy()] = i }; return n }
'''
INIT='''    let mut mi: [str: int] = [mk(0): 1, mk(1): 2, mk(2): 3]
    let mut mu: [str: U] = [mk(0): mku(0), mk(1): mku(1), mk(2): mku(2)]
    let mut ml: [str: [str]] = [mk(0): [mk(0), mk(1)], mk(1): [mk(1), mk(2)], mk(2): [mk(2), mk(0)]]
    let mut ms: [str: str] = [mk(0): mk(1), mk(1): mk(2), mk(2): mk(0)]
    let mut k = mk(0)
    let j = mk(1)
    let u = mku(2)
    let ks = [mk(0), mk(2)]
'''
def cp(x): return f'({x}).copy()' if x[0]=='&' else f'{x}.copy()'   # `&a.copy()` is a pointer to the copy
def own(x): return x if re.fullmatch(r'"[^"]*"|k|j|u\.name|mk\(\d\)',x) else cp(x)   # a new key of a map, or a `str` to give away
def gen(sd):
    r=random.Random(sd)
    def lit(): return r.choice(['"alpha-key-alpha"','"beta-key-beta-b"','"gamma-key-gamma"'])
    def key(d=2):
        o=[lit,lambda:'k',lambda:'j',lambda:'&k',lambda:'u.name',lambda:f'mk({r.randint(0,5)})',lambda:f'mk({r.randint(0,5)}).trim()',lambda:'k.trim()',lambda:f'ks[{r.randint(0,1)}]',lambda:'view(&j)']
        if d: o+=[lambda:f'mu[{key(d-1)}].name',lambda:f'ml[{key(d-1)}][{r.randint(0,1)}]',lambda:f'ms[{key(d-1)}]',lambda:f'(ms.get({key(d-1)}) else {lit()})',lambda:f'({cond(d-1)} ? {view(d-1)} : {view(d-1)})',lambda:f'(mu[{key(d-1)}].nick else {lit()})']*2
        return r.choice(o)()
    def view(d): return r.choice([lit(),'k.trim()','&k','&j',f'mk({r.randint(0,5)}).trim()',f'&ms[{key(d)}]',f'&mu[{key(d)}].name'])
    def cond(d): return r.choice([f'mi.contains({key(d)})',f'mi[{key(d)}] > 2','ln(&k) > 3',f'{view(d)} == {view(d)}'])
    def I(d=2):
        o=[lambda:str(r.randint(0,9)),lambda:'eat(k)',lambda:'eat(j)',lambda:'eatu(u)',lambda:'ln(&k)',lambda:'k.len() as int',lambda:'grow(&mut mi, 3)']
        if d:o+=[lambda:f'mi[{key(d-1)}]',lambda:f'(mi.get({key(d-1)}) else 0)',lambda:f'(mi.remove({key(d-1)}) else 7)',lambda:f'mu[{key(d-1)}].n',lambda:f'eat(ms.remove({key(d-1)}) else mk(1))',lambda:f'ln(&ms[{key(d-1)}])',lambda:f'ml[{key(d-1)}].len() as int']
        return r.choice(o)()
    def S(d=2): return r.choice([lambda:'k',lambda:'j',lambda:f'mk({I(1)})',lambda:f'echo({own(key(1))})',lambda:f'ms[{key(1)}].copy()',lambda:f'(ms.remove({key(1)}) else mk(2))',lambda:f'(ml[{key(1)}].pop() else mk(0))',lambda:cp(key(1)),lambda:'u.name'])()
    def st(d=1):
        c=[lambda:f'print({r.choice(["k","j","u.name","ks[0]",key()])}, {I()}, {I()})',lambda:f'print({r.choice(["k","j","u.name"])} {r.choice(["==","!=","<",">="])} {S()})',lambda:f'print(ks == [{S()}, {S()}], ml[{key()}] == [{S()}, {S()}])',lambda:f'print({view(1)} == view(&{r.choice(["k","j"])}), ms[{key()}] == {S()})',lambda:f'mi[{key()}] += {I()}',lambda:f'mi[{S()}] = {I()}',lambda:f'mu[{key()}].name = {S()}',lambda:f'mu[{key()}].n += {I()}',lambda:f'mu[{key()}].nick = {r.choice(["none",S()])}',lambda:f'mu[{key()}].tags[0] = {S()}',lambda:f'mu[{key()}].tags = [{S()}, {S()}]',lambda:f'ml[{key()}].push({S()})',lambda:f'ml[{key()}][{r.randint(0,1)}] = {S()}',lambda:f'ml[{own(key())}] = [{S()}, {S()}]',lambda:f'ms[{S()}] = {S()}',lambda:f'add(&mut mi[{key()}], {I()})',lambda:f'setn(&mut ms[{key()}], {view(1)})',lambda:f'print({key()}, {I()})',lambda:f'print(mi.contains({key()}), &mi[{key()}], {I()})',lambda:f'k = {S()}',lambda:f'mu[mk({r.randint(0,5)})] = mku({I()})']
        if d and r.random()<.15: return f'if {cond(1)} {{ {st(0)} }}'
        if d and r.random()<.1: return f'for i in 0..3 {{ {st(0)} }}'
        return r.choice(c)()
    b=[st() for _ in range(r.randint(1,4))]
    b=[re.sub(r'^(m[iuls]\[[^=]*\] \+= )(.*)$',lambda m:m[1]+f'if {cond(1)} {{ {st(0)}; {I()} }} else {{ {m[2]} }}',x) if r.random()<.3 and not x.startswith(('if','for')) else x for x in b]
    init=INIT; md=sd%3
    if md:
        b=[re.sub(r'\b(m[iuls])\b',r'b.\1',x) for x in b]
        if md==2: b=[re.sub(r'&(mut )?(b\.m[iuls])\b(?!\[)',r'\2',x) for x in b]
        init+=('    let mut b = O(mi: mi, mu: mu, ml: ml, ms: ms)\n' if md==1 else '    let mut b = R(mi: &mut mi, mu: &mut mu, ml: &mut ml, ms: &mut ms)\n')
    return 'fn NAME() {\n'+init+''.join(f'    {x}\n' for x in b)+('    print(b.mi.len(), b.mu.len(), b.ml.len(), b.ms.len())\n}\n' if md else '    print(mi.len(), mu.len(), ml.len(), ms.len())\n}\n')
def chk(sd):
    f=f'{out}/c{sd}.kr'; b=gen(sd); open(f,'w').write(PRE+b.replace('NAME','t')+'fn main() { t() }\n')
    c=subprocess.run([K,'check',f],capture_output=True,text=True,timeout=10); os.remove(f)
    if c.returncode==0:return sd,b,''
    if c.returncode!=1 or 'panicked' in c.stderr or 'error: ' not in c.stderr:return sd,None,f'CRASH exit {c.returncode} '+c.stderr[:200]
    return sd,None,re.sub(r'`[^`]*`','`_`',(re.search('error: .*',c.stderr+c.stdout) or ['?'])[0])
def run(b):
    # Each function runs in its own process (argument = number), so a missing-key panic stops only that one.
    name,fs=b; f=f'{out}/{name}.kr'
    open(f,'w').write(PRE+''.join(x.replace('NAME',f't{sd}') for sd,x in fs)+'fn main() {\n'+''.join(f'    t{sd}()\n' for sd,_ in fs)+'    print("end")\n}\n')
    e=subprocess.run([K,'emit-c',f],capture_output=True,text=True)
    if e.returncode:return [f'{name} EMIT '+(e.stderr+e.stdout)[:200]]
    c=e.stdout
    for sd,_ in fs: c=re.sub(rf'^(\s+)(kr_fn_t{sd}\(\));',rf'\1if (atoi(getenv("T")) == {sd}) \2;',c,flags=re.M)
    open(f'{out}/{name}.c','w').write(c)
    x=subprocess.run(['/usr/bin/clang','-std=c11','-fwrapv',*QUIET,'-include','stdlib.h','-include',TR,'-O1','-fsanitize=address,undefined','-fno-sanitize-recover=undefined','-o',f'{out}/{name}.bin',f'{out}/{name}.c'],capture_output=True,text=True)
    if x.returncode:return [f'{name} CERR '+' | '.join(re.findall('error: .*',x.stderr)[:2])]
    res=[]
    for sd,_ in fs:
        a=subprocess.run([f'{out}/{name}.bin'],capture_output=True,text=True,errors='replace',timeout=30,env={**os.environ,'T':str(sd),'ASAN_OPTIONS':'detect_leaks=0:symbolize=0'})
        if 'kraken panic' in a.stderr and 'AddressSan' not in a.stderr: res.append('panic'); continue
        m=re.search(r'AddressSanitizer: ([\w-]+)|runtime error.*|LEAKED.*',a.stderr)
        if lost(a): res.append(f't{sd} '+lost(a)); continue
        res.append(f't{sd} {m[0]}' if m else ('ran' if a.returncode==0 else f't{sd} exit {a.returncode} {a.stderr[:80]}'))
    return res
with cf.ThreadPoolExecutor(JOBS) as ex:
    rs=list(ex.map(chk,range(seed,seed+n))); ok=[(s,b) for s,b,_ in rs if b]; print(f'{len(ok)} of {n} accepted')
    for s,_,e in rs:
        if e.startswith('CRASH'): print(s,e)
    for m,c in Counter(e for _,b,e in rs if not b).most_common(14): print(f'  {c:5} {m}')
    r=[y for x in ex.map(run,[(f'b{seed}_{i}',ok[i:i+25]) for i in range(0,len(ok),25)]) for y in x]
    print('accepted plain, in struct, behind pointers:',[sum(x%3==i for x,_ in ok) for i in range(3)]); c=Counter(y for y in r if y in('ran','panic')); print(dict(c)); bad=[y for y in r if y not in('ran','panic')]; print(len(bad),'bad'); print('\n'.join(bad[:25]))
