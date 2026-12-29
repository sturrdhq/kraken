# Random functions with fixed-size arrays, pointers into them, nested blocks, loops and arenas.
import random,subprocess,sys,os,re,concurrent.futures as cf
from collections import Counter
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
from jobs import JOBS
from ask import QUIET,lost
K,out,seed,n=os.path.abspath(sys.argv[1]),os.path.abspath(sys.argv[2]),int(sys.argv[3]),int(sys.argv[4]); os.makedirs(out,exist_ok=True)
TR=os.path.dirname(os.path.abspath(__file__))+'/track.h'
PRE='''struct U {
    name: str
    tags: [str; 2]
    n: int
}
struct V {
    a: [&str; 2]
}
enum E {
    A(xs: [str; 2])
    B
}
fn mk(n: int) -> str { return n % 2 == 0 ? str("alpha-text-alpha") : str("beta-text-beta-b") }
fn mku(n: int) -> U { return U(name: mk(n), tags: [mk(n), mk(n + 1)], n: n) }
fn mk2(n: int) -> [str; 2] { return [mk(n), mk(n + 1)] }
fn eat2(a: [str; 2]) -> int { return a[0].len() as int }
fn eatu(u: U) -> int { return u.n }
fn eat(s: str) -> int { return s.len() as int }
fn opt(n: int) -> str? { return n % 3 == 0 ? none : mk(n) }
fn may(n: int) -> str fails &str {
    if n % 3 == 0 { fail "no" }
    return mk(n)
}
fn pick(a: &[str; 2], i: int) -> &str { return a.get(i) else &a[0] }
fn picku(a: &[U; 2]) -> &U { return &a[1] }
fn tagof(u: &U) -> &str { return &u.tags[1] }
fn setv(v: &mut V from s, s: &str) { v.a[1] = s }
fn put(a: &mut [str; 2], s: &str) { a[1] = s.copy() }
fn popv(a: &mut [str]) -> str { return a.pop() else mk(4) }
fn popo(a: &mut [str]) -> str? { return a.pop() }
fn popa(a: &mut [[str; 2]]) -> [str; 2] { return a.pop() else mk2(3) }
fn mvv(a: &mut [str], b: &mut [str]) { b.push(a.pop() else { return }) }
fn mva(a: &mut [[str; 2]], b: &mut [[str; 2]]) { b.push(a.pop() else { return }) }
fn other(a: str) -> str { return mk(a.len() as int) }
fn same(a: str) -> str { return a }
fn eorv(a: &mut [str]) -> str fails str { let x = a.pop() else { return mk(1) }; fail x }
fn aid(a: str) -> str { return a }
fn aw(a: str) -> [str; 2] { return [a, str("delta-text-delta")] }
fn ln(s: &str) -> int { return s.len() as int }
fn am(s: &str) -> [str; 2] { return [s.copy(), mk(1).copy()] }
fn av(a: &[str; 2]) -> &str { let c = a.copy(); return c[0].len() > 90 ? &a[0] : &a[1] }
'''
def cp(x): return f'({x}).copy()' if x[0]=='&' else f'{x}.copy()'   # `&a.copy()` is a pointer to the copy
class G:
    def __init__(s,sd): s.r=random.Random(sd); s.c=0; s.sc=[[]]; s.ar=0; s.loop=0; s.dp=0
    def new(s,t): s.c+=1; v=f'v{s.c}'; s.sc[-1].append((v,t)); return v
    def pick(s,t):
        c=[v for q in s.sc for v,x in q if x==t]; return s.r.choice(c) if c else None
    def ix(s): return s.r.choice(['0','1','0','1','i0 % 2','j0'])
    def S(s,d=2):   # a place holding text
        o=[]
        for t,f in (('s','{}'),('a','{}[%s]'),('u','{}.name'),('u','{}.tags[%s]'),('au','{}[%s].name'),('au','{}[%s].tags[%s]'),('al','{}[%s][0]'),('l','{}[0]'),('la','{}[0][%s]'),('an','{}[%s][%s]')):
            v=s.pick(t)
            if v: 
                p=f.format(v)
                while '%s' in p: p=p.replace('%s',s.ix(),1)
                o.append(p)
        return s.r.choice(o) if o else None
    def A(s):   # a place holding [str; 2]
        o=[]
        for t,f in (('a','{}'),('u','{}.tags'),('au','{}[%s].tags'),('la','{}[0]'),('an','{}[%s]')):
            v=s.pick(t)
            if v: p=f.format(v); o.append(p.replace('%s',s.ix()))
        return s.r.choice(o) if o else None
    def view(s):
        r=s.r; o=[lambda:'"lit"']; p=s.S(); a=s.A(); v=s.pick('v'); w=s.pick('V'); au=s.pick('au'); u=s.pick('u')
        if p:o+=[lambda:f'&{p}',lambda:f'{p}.trim()',lambda:f'&{p}']
        if a:o+=[lambda:f'pick(&{a}, {s.ix()})',lambda:f'({a}.get({r.randint(0,3)}) else "none")']*2+([lambda:f'av(&{a})'] if s.ar else [])
        if v:o+=[lambda:v]
        if w:o+=[lambda:f'{w}.a[{s.ix()}]']
        if au:o+=[lambda:f'&picku(&{au}).name',lambda:f'tagof(&{au}[{s.ix()}])']
        if u:o+=[lambda:f'tagof(&{u})']
        return r.choice(o)()
    def own(s):
        r=s.r; o=[lambda:f'mk({r.randint(0,5)})']*3+[lambda:f'(opt({r.randint(0,5)}) else {{ {s.leave()} }})',lambda:f'(may({r.randint(0,5)}) else e {{ {s.leave()} }})',lambda:f'{cp(s.view())}']
        x=s.pick('s')
        l=s.L(); al=s.L()
        if l:o+=[lambda:f'popv(&mut {l})']*2+[lambda:f'(popo(&mut {l}) else {{ {s.leave()} }})',lambda:f'({l}.pop() else {{ {s.leave()} }})',lambda:f'(eorv(&mut {l}) else e {{ e }})']
        if r.random()<.3 and s.dp<3:
            s.dp+=1; q=s.own(); s.dp-=1; o=[lambda:f'other({q})',lambda:f'same({q})']+([lambda:f'aid({q})']*2 if s.ar else [])
            return r.choice(o)()
        if s.ar and r.random()<.5: o=o+[lambda:'str("gamma-text-gamma")',lambda:f'{cp(s.view())}']
        if x:o+=[lambda:x]
        return r.choice(o)()
    def L(s):   # a place holding [str]
        o=[]
        for t,f in (('l','{}'),('l','{}'),('al','{}[%s]')):
            v=s.pick(t)
            if v:o.append(f.format(v).replace('%s',s.ix()))
        return s.r.choice(o) if o else None
    def leave(s): return s.r.choice(['break','continue','return']) if s.loop else 'return'
    def own2(s):
        r=s.r
        if s.ar and r.random()<.6: return f'[{s.own()}, {s.own()}]'
        a=s.A(); o=[lambda:f'[{s.own()}, {s.own()}]']*3+[lambda:f'mk2({r.randint(0,5)})']
        if a:o+=[lambda:f'{a}.copy()',lambda:a]
        la=s.pick('la')
        if la:o+=[lambda:f'popa(&mut {la})',lambda:f'({la}.pop() else {{ {s.leave()} }})']
        if s.ar:o+=[lambda:f'aw({s.own()})']
        if s.ar:o+=[lambda:f'am({s.view()})']*2
        return r.choice(o)()
    def ownu(s): return f'U(name: {s.own()}, tags: [{s.own()}, {s.own()}], n: 2)' if s.ar and s.r.random()<.75 else s.r.choice([f'mku({s.r.randint(0,5)})',f'U(name: {s.own()}, tags: {s.own2()}, n: 1)'])
    def I(s):
        r=s.r; o=[lambda:str(r.randint(0,9)),lambda:f'ln({s.view()})']; a=s.pick('a'); u=s.pick('u'); x=s.pick('s'); n=s.pick('n')
        if a:o+=[lambda:f'eat2({a})']
        if u:o+=[lambda:f'eatu({u})']
        if x:o+=[lambda:f'eat({x})']
        if n:o+=[lambda:f'{n}[{s.ix()}]']
        return r.choice(o)()
    def st(s,d):
        r=s.r; k=r.random()
        if d and k<.3:
            s.sc.append([]); h=r.choice(['{','if true {','if true {','if i0 < 5 {','for q in 0..2 {']); s.ar+=h=='if true {'; s.loop+=h[:1]=='f'
            if h[:1]=='a' and s.loop: pass
            b=[x for _ in range(r.randint(2,4)) for x in s.st(d-1)]
            s.ar-=h[:1]=='a'; s.loop-=h[:1]=='f'; s.sc.pop(); return [h]+['    '+x for x in b]+['}']
        if k<.62:
            t=r.choice(['a','au','al','u','V','v','v','la','s','s','s','l','l','l','l'])
            e={'a':s.own2,'au':lambda:f'[{s.ownu()}, {s.ownu()}]','al':lambda:f'[[{s.own()}], [{s.own()}, {s.own()}]]','an':lambda:f'[{s.own2()}, {s.own2()}]','u':s.ownu,'n':lambda:f'[{s.I()}; 3]','V':lambda:f'V(a: [{s.view()}, {s.view()}])','v':s.view,'la':lambda:f'[{s.own2()}]','s':s.own,'l':lambda:f'[{s.own()}, {s.own()}]'}[t]()
            ty={'a':': [str; 2]','au':': [U; 2]','al':': [[str]; 2]','an':': [[str; 2]; 2]','v':': &str','la':': [[str; 2]]','l':': [str]'}.get(t,'')
            return [f'let mut {s.new(t)}{ty} = {e}']
        o=[lambda:f'print({s.view()}, {s.I()})']; v=s.pick('v'); w=s.pick('V'); p=s.S(); a=s.A(); al=s.pick('al'); au=s.pick('au'); nn=s.pick('n'); la=s.pick('la')
        if v:o+=[lambda:f'{v} = {s.view()}']*4+[lambda:f'print({v})']
        if w:o+=[lambda:f'{w}.a[{s.ix()}] = {s.view()}',lambda:f'setv(&mut {w}, {s.view()})',lambda:f'print({w}.a[0], {w}.a[1])']
        if p:o+=[lambda:f'{p} = {s.own()}']*2+[lambda:f'print({p}, {s.I()})',lambda:f'print({p} == {s.own()})']
        if a:o+=[lambda:f'for x in {a} {{ print(x, {s.I()}) }}']+([lambda:f'for x in {a} {{ {v} = x }}']*2 if v else [])
        if a:o+=[lambda:f'{a} = {s.own2()}',lambda:f'put(&mut {a}, {s.view()})',lambda:f'print({a}, {s.I()})',lambda:f'for x in &{a} {{ print(x, {s.I()}) }}',lambda:f'print({a} == {s.own2()})',lambda:f'for x in &mut {a} {{ *x = mk(1) }}']+([lambda:f'for x in &{a} {{ {v} = x }}']*2 if v else [])
        l,l2,la2=s.L(),s.L(),s.pick('la')
        if l:o+=[lambda:f'{l}.push({s.own()})']*2
        if l and l2 and l!=l2:o+=[lambda:f'mvv(&mut {l}, &mut {l2})']*4
        if la and la2 and la!=la2:o+=[lambda:f'mva(&mut {la}, &mut {la2})']*3
        if al:o+=[lambda:f'{al}[{s.ix()}].push({s.own()})']
        if au:o+=[lambda:f'{au}[{s.ix()}] = {s.ownu()}']+([lambda:f'for x in &{au} {{ {v} = &x.tags[0] }}'] if v else [])
        if la:o+=[lambda:f'{la}.push({s.own2()})']
        if nn:o+=[lambda:f'{nn}[{s.ix()}] += {s.I()}']
        return [r.choice(o)()]
def helper(sd):
    # A function that returns a pointer or an array, sometimes an `arena fn`.
    g=G(sd*7+3); r=g.r; g.ar=ar=r.random()<.6; g.c=100
    k=r.choice(['&str','&str','&U','&U','[str; 2]']); dead={'&str':'return w','&U':'return pu','[str; 2]':'return [w.copy(), w.copy()]'}[k]; g.leave=lambda:r.choice(['break','continue',dead]) if g.loop else dead
    g.sc[0]+=[('*p','a'),('q','s'),('w','v'),('*pu','u')]; b=['let i0 = 1','let j0 = 0']; e=g.own(); b.append(f'let mut {g.new("a")}: [str; 2] = [w.copy(), {e}]')
    if k=='&U': e=f'[{g.ownu()}, {g.ownu()}]'; b.append(f'let mut {g.new("au")}: [U; 2] = {e}')
    for _ in range(r.randint(0,3)): b+=g.st(1)
    if r.random()<.35: b.append(f'if i0 > {r.randint(0,1)} {{ {dead} }}')
    if k=='&U' and r.random()<.4: b.append(f'for x in {r.choice(["","&"])}{g.pick("au")} {{ return x }}')
    if k=='&str' and r.random()<.25 and g.A(): b.append(f'for x in {r.choice(["","&"])}{g.A()} {{ return x }}')
    if k=='&str': e=g.view()
    elif k=='[str; 2]': e=g.own2()
    else:
        x=g.pick('au'); e=r.choice(['pu',f'&{x}[{g.ix()}]',f'picku(&{x})',f'({x}.get(i0) else pu)'])
    b.append(f'return {e}')
    body=''.join(f'    {x}\n' for x in b).replace('&*p','p').replace('&*pu.','&pu.').replace('&*p[','&p[').replace('&*pu','pu').replace('*pu.','pu.').replace('*p.','p.').replace('*p[','p[')
    return ''+f'fn NAMEh(p: &[str; 2], pu: &U, q: str, w: &str) -> {k} {{\n{body}}}\n',k,ar
def gen(sd):
    if sd%2: return gen0(sd)
    h,k,ar=helper(sd); call='NAMEh(&a, &u, mk(1), "w-text")'
    use={'&str':'print(x)','&U':'print(x.name, x.tags[1])','[str; 2]':'print(x[0], x[1])'}[k]
    l=['let a = mk2(1)','let u = mku(2)']
    if ar and sd%4: l+=['let mut keep: [str] = []',f'let x = {call}','let y = mk2(0)',use,'print(y[0])']
    elif ar: l+=['if true {',f'let x = {call}',f'let z = {call}','let y = mk2(0)',use,'print(y[0])','}']
    else: l+=[f'let x = {call}',f'let z = {call}',use]
    return h+'fn NAME() {\n'+''.join(f'    {x}\n' for x in l)+'}\n'
def gen0(sd):
    g=G(sd); b=['let i0 = 1','let j0 = 0']
    b.append(f'let mut {g.new("v")}: &str = "start"'); b.append(f'let mut {g.new("a")}: [str; 2] = mk2(1)')
    for _ in range(g.r.randint(3,6)): b+=g.st(2)
    v=g.pick('v'); w=g.pick('V'); b.append(f'print({v}, {w}.a[1])' if w else f'print({v})')
    return 'fn NAME() {\n'+''.join(f'    {x}\n' for x in b)+'}\n'
def chk(sd):
    f=f'{out}/c{sd}.kr'; b=gen(sd); open(f,'w').write(PRE+b.replace('NAME','t')+'fn main() { t() }\n')
    try: c=subprocess.run([K,'check',f],capture_output=True,text=True,timeout=10)
    except subprocess.TimeoutExpired: return sd,None,'SLOW'
    os.remove(f)
    if c.returncode==0:return sd,b,''
    if c.returncode!=1 or 'panicked' in c.stderr or 'error: ' not in c.stderr:return sd,None,f'CRASH exit {c.returncode} '+c.stderr[:200]
    return sd,None,re.sub(r'`[^`]*`','`_`',(re.search('error: .*',c.stderr+c.stdout) or ['?'])[0])
def run(b):
    name,fs=b; f=f'{out}/{name}.kr'
    open(f,'w').write(PRE+''.join(x.replace('NAME',f't{sd}') for sd,x in fs)+'fn main() {\n'+''.join(f'    t{sd}()\n' for sd,_ in fs)+'    print("end")\n}\n')
    e=subprocess.run([K,'emit-c',f],capture_output=True,text=True)
    if e.returncode:return [f'{name} EMIT '+(e.stderr+e.stdout)[:200]]
    c=e.stdout
    for sd,_ in fs: c=re.sub(rf'^(\s+)(kr_fn_t{sd}\(\));',rf'\1if (atoi(getenv("T")) == {sd}) \2;',c,flags=re.M)
    open(f'{out}/{name}.c','w').write(c); B=f'{out}/{name}'
    for tag,fl in (('bin',['-include',TR,'-O1','-fsanitize=address,undefined','-fno-sanitize-recover=undefined']),('o3',['-O3'])):
        x=subprocess.run(['/usr/bin/clang','-std=c11','-fwrapv',*QUIET,'-include','stdlib.h',*fl,'-o',f'{B}.{tag}',f'{B}.c','-lm'],capture_output=True,text=True)
        if x.returncode:return [f'{name} CERR '+' | '.join(re.findall('error: .*',x.stderr)[:2])]
    res=[]
    for sd,_ in fs:
        env={**os.environ,'T':str(sd),'ASAN_OPTIONS':'detect_leaks=0:symbolize=0:detect_stack_use_after_return=1'}
        a=subprocess.run([f'{B}.bin'],capture_output=True,text=True,errors='replace',timeout=30,env=env)
        if 'kraken panic' in a.stderr and 'AddressSan' not in a.stderr: res.append('panic'); continue
        m=re.search(r'AddressSanitizer: ([\w-]+)|runtime error.*|LEAKED.*',a.stderr)
        if lost(a): res.append(f't{sd} '+lost(a)); continue
        o=subprocess.run([f'{B}.o3'],capture_output=True,text=True,errors='replace',timeout=30,env=env)
        res.append(f't{sd} {m[0]}' if m else (f't{sd} O3 DIFFERS' if o.stdout!=a.stdout else 'ran') if a.returncode==0 or m else f't{sd} exit {a.returncode} {a.stderr[:80]}')
    return res
if __name__=='__main__':
  with cf.ThreadPoolExecutor(JOBS) as ex:
    rs=list(ex.map(chk,range(seed,seed+n))); ok=[(s,b) for s,b,_ in rs if b]; print(f'{len(ok)} of {n} accepted,',sum(x%2==0 for x,_ in ok),'with a returned pointer or array')
    for s,_,e in rs:
        if e.startswith('CRASH'): print(s,e)
    for m,c in Counter(e for _,b,e in rs if not b).most_common(16): print(f'  {c:5} {m}')
    r=[y for x in ex.map(run,[(f'b{seed}_{i}',ok[i:i+25]) for i in range(0,len(ok),25)]) for y in x]
    c=Counter(y for y in r if y in('ran','panic')); print(dict(c)); bad=[y for y in r if y not in('ran','panic')]; print(len(bad),'bad'); print('\n'.join(bad[:25]))
