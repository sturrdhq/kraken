# Random functions with fixed-size arrays, pointers into them, nested blocks, loops and arenas.
import random,subprocess,sys,os,re,concurrent.futures as cf
from collections import Counter
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
from jobs import JOBS
from ask import QUIET,lost
K,out,seed,n=os.path.abspath(sys.argv[1]),os.path.abspath(sys.argv[2]),int(sys.argv[3]),int(sys.argv[4]); os.makedirs(out,exist_ok=True)
TR=os.path.dirname(os.path.abspath(__file__))+'/track.h'
PRE='''struct B {
    l: [str]
    o: str?
    n: str
}
struct N {
    l: [str]
    n: str
    next: N?
}
struct W {
    xs: &mut [str]
}
fn mk(n: int) -> str { return n % 2 == 0 ? str("alpha-text-alpha") : str("beta-text-beta-b") }
fn mkl(n: int) -> [str] { return [mk(n), mk(n + 1)] }
fn mkb(n: int) -> B { return B(l: mkl(n), o: mk(n), n: mk(n)) }
fn popv(a: &mut [str]) -> str { return a.pop() else mk(4) }
fn popo(a: &mut [str]) -> str? { return a.pop() }
fn popf(a: &mut [str]) -> str { return popv(a) }
fn popw(w: W) -> str { return w.xs.pop() else mk(1) }
fn popl(a: &mut [[str]]) -> [str] { return a.pop() else mkl(2) }
fn popb(b: &mut B) -> str { return b.l.pop() else mk(3) }
fn takb(b: &mut B) -> str? { return b.o.take() }
fn popn(b: &mut N) -> str { return b.l.pop() else mk(3) }
fn rem(m: &mut [int: str]) -> str { return m.remove(1) else mk(3) }
fn mvv(a: &mut [str], b: &mut [str]) { b.push(a.pop() else { return }) }
fn mvb(a: &mut B, b: &mut [str]) { b.push(a.l.pop() else { return }) }
fn mvo(a: &mut [str], b: &mut B) { b.o = a.pop() }
fn put(a: str, b: &mut [str]) { b.push(a) }
fn other(a: str) -> str { return mk(a.len() as int) }
fn same(a: str) -> str { return a }
fn wrap(a: str) -> [str] { return [a, mk(1)] }
fn nm(b: &mut B) -> str { return b.n.copy() }
fn eor(a: &mut [str]) -> int fails str { let x = a.pop() else { return 1 }; fail x }
fn eoo(a: str) -> int fails str { fail mk(a.len() as int) }
fn aid(a: str) -> str { return a }
fn acp(a: &str) -> str { return a.copy() }
fn awr(a: str) -> [str] { return [a.copy(), str("delta-text-delta")] }
fn anw(a: str) -> N { return N(l: [a.copy()], n: str("n-text-n-text-n"), next: none) }
fn alb(q: str) -> str { let l = [q.copy()]; return l.len() > 0 ? q : str("z") }
'''
class G:
    def __init__(s,sd): s.r=random.Random(sd); s.c=0; s.sc=[[]]; s.ar=0; s.loop=0; s.dp=0
    def new(s,t): s.c+=1; v=f'v{s.c}'; s.sc[-1].append((v,t)); return v
    def pick(s,*ts):
        c=[v for q in s.sc for v,x in q if x in ts]; return s.r.choice(c) if c else None
    def leave(s): return s.r.choice(['break','continue','return']) if s.loop else 'return'
    def L(s):   # the inside of a `&mut` that points at a [str]
        o=[]; l=s.pick('l'); b=s.pick('b'); n=s.pick('n'); q=s.pick('ll'); r=s.pick('rl')
        if l:o+=[f'&mut {l}']*3
        if b:o+=[f'&mut {b}.l']
        if n:o+=[f'&mut {n}.l']
        if q:o+=[f'&mut {q}[0]']
        if r:o+=[r]*2
        return s.r.choice(o) if o else None
    def own(s):
        r=s.r; o=[lambda:f'mk({r.randint(0,5)})']*2; l=s.L(); b=s.pick('b'); n=s.pick('n'); m=s.pick('m'); x=s.pick('s')
        if s.ar:o+=[lambda:'str("gamma-text-gamma")']*4+[lambda:'acp("eps-text-epsilon")']
        if l:o+=[lambda:f'popv({l})']*2+[lambda:f'popf({l})',lambda:f'(popo({l}) else {{ {s.leave()} }})']
        if l and l[0]=='&':o+=[lambda:f'popw(W(xs: {l}))',lambda:f'({l[5:]}.pop() else {{ {s.leave()} }})']
        if l and l[0]!='&':o+=[lambda:f'({l}.pop() else {{ {s.leave()} }})']*2
        if b:o+=[lambda:f'popb(&mut {b})',lambda:f'(takb(&mut {b}) else mk(2))',lambda:f'({b}.o.take() else {{ {s.leave()} }})',lambda:f'nm(&mut {b})']
        if n:o+=[lambda:f'popn({n})']
        if m:o+=[lambda:f'rem(&mut {m})',lambda:f'({m}.remove(0) else {{ {s.leave()} }})']
        if x:o+=[lambda:x,lambda:f'{x}.copy()']
        if s.dp<2 and r.random()<.35:
            s.dp+=1; q=s.own(); s.dp-=1; return r.choice([f'other({q})',f'same({q})']+([f'aid({q})',f'alb({q})']*2 if s.ar else []))
        return r.choice(o)()
    def ownl(s):
        r=s.r; o=[lambda:f'mkl({r.randint(0,3)})',lambda:f'[{s.own()}]',lambda:f'[{s.own()}, {s.own()}]',lambda:f'wrap({s.own()})']; q=s.pick('ll')
        if s.ar:o+=[lambda:f'awr({s.own()})',lambda:'[str("zeta-text-zeta-z")]',lambda:'[str("zeta-text-zeta-z")]']
        if q:o+=[lambda:f'popl(&mut {q})']*2
        if s.dp<2 and r.random()<.2:
            s.dp+=1; a,b=s.ownl(),s.ownl(); s.dp-=1; return f'(i0 > {r.randint(0,1)} ? {a} : {b})'
        return r.choice(o)()
    def st(s,d):
        r=s.r; k=r.random()
        if d and k<.3:
            h=r.choice(['{','{','if true {','if true {','if true {','if i0 < 5 {','for q in 0..2 {']); s.sc.append([]); s.ar+=h=='if true {'; s.loop+=h[0]=='f'
            b=[x for _ in range(r.randint(2,5)) for x in s.st(d-1)]
            s.ar-=h[0]=='a'; s.loop-=h[0]=='f'; s.sc.pop(); return [h]+['    '+x for x in b]+['}']
        if k<.55:
            t=r.choice(['s','s','s','l','l','l','b','m','ll','rl']+(['n','n'] if s.ar else []))
            if t=='rl':
                l=s.pick('l')
                if not l:t='l'
            e={'s':s.own,'l':s.ownl,'b':lambda:r.choice([f'mkb({r.randint(0,3)})',f'B(l: {s.ownl()}, o: {s.own()}, n: {s.own()})',f'B(l: [], o: none, n: {s.own()})']),'m':lambda:f'[1: {s.own()}]','ll':lambda:f'[{s.ownl()}, {s.ownl()}]','rl':lambda:f'&mut {l}','n':lambda:r.choice([f'anw({s.own()})',f'N(l: {s.ownl()}, n: {s.own()}, next: none)'])}[t]()
            return [f'let mut {s.new(t)} = {e}']
        x=s.pick('s'); l=s.L(); l2=s.L(); b=s.pick('b'); o=[]; ll=s.pick('ll'); n=s.pick('n')
        if x:o+=[lambda:f'v0 = &{x}']*3+[lambda:f'{x} = {s.own()}']*3+[lambda:f'print({x})']
        o+=[lambda:'print(v0)',lambda:f'o0 = {s.own()}',lambda:f'o0 = {s.own()}',lambda:f'ol.push({s.own()})',lambda:f'ob.n = {s.own()}']
        if l and l[0]=='&':o+=[lambda:f'{l[5:]}.push({s.own()})']*2+[lambda:f'if {l[5:]}.len() > 0 {{ v0 = &{l[5:]}[0] }}']*2
        vl=s.pick('l')
        if vl:o+=[lambda:f'{vl}.push(str("theta-text-theta"))']*2+[lambda:f'let mut {s.new("s")} = str("iota-text-iota-i")',lambda:f'o0 = str("kappa-text-kappa")',lambda:f'put(str("lamb-text-lambda"), &mut {vl})',lambda:f'{vl}.push({s.own()})']
        if l:o+=[lambda:f'mvv({l}, &mut ol)',lambda:f'mvv(&mut ol, {l})',lambda:f'put({s.own()}, {l})',lambda:f'mvo({l}, &mut ob)',lambda:f'let {s.new("i")} = eor({l}) else e {{ o0 = e; {s.leave()} }}',lambda:f'let {s.new("i")} = eoo({s.own()}) else e {{ v0 = &e; {s.leave()} }}']
        if l and l2 and l!=l2:o+=[lambda:f'mvv({l}, {l2})']*3
        if b and l:o+=[lambda:f'mvb(&mut {b}, {l})',lambda:f'mvo({l}, &mut {b})']
        if ll:o+=[lambda:f'{ll}.push({s.ownl()})',lambda:f'ol = popl(&mut {ll})']
        if n:o+=[lambda:f'v0 = &{n}.n',lambda:f'{n}.n = {s.own()}']
        return [r.choice(o)()]
def gen(sd):
    g=G(sd); b=['let i0 = 1','let mut v0: &str = "start"','let mut o0 = mk(1)','let mut ol: [str] = mkl(1)','let mut ob = mkb(0)']
    g.sc[0]+=[('o0','s'),('ol','l'),('ob','b')]
    for _ in range(g.r.randint(2,4)): b+=g.st(2)
    if 'if true' not in ' '.join(b):
        g.sc.append([]); g.ar=1; b+=['if true {']+['    '+x for _ in range(5) for x in g.st(1)]+['}']; g.ar=0; g.sc.pop()
    b+=[g.r.choice(['print(v0)','print(o0)']),'print(ol)','print(ob.n, ob.o == none)']
    return 'fn NAME() {\n'+''.join(f'    {x}\n' for x in b)+'}\n'
def chk(sd):
    # Remove each line the checker rejects and try again, so the program ends up just inside the rules.
    f=f'{out}/c{sd}.kr'; b=gen(sd).split('\n'); base=PRE.count('\n'); why=''
    for _ in range(25):
        open(f,'w').write(PRE+'\n'.join(b).replace('NAME','t')+'fn main() { t() }\n')
        try: c=subprocess.run([K,'check',f],capture_output=True,text=True,timeout=10)
        except subprocess.TimeoutExpired: return sd,None,'SLOW'
        if c.returncode==0:
            os.remove(f); return sd,'\n'.join(b),''
        if c.returncode!=1 or 'panicked' in c.stderr: return sd,None,'CRASH '+c.stderr[:200]
        why=(re.search('error: .*',c.stderr) or ['?'])[0]
        ls=sorted({int(x)-base-1 for x in re.findall(r'--> [^ ]*?:(\d+):\d+',c.stderr)},reverse=True)
        n=len(b)
        for l in ls:
            if 0<l<len(b)-2 and b[l].strip() not in ('}','') and not b[l].rstrip().endswith('{'): del b[l]
        if len(b)==n: break
    os.remove(f); return sd,None,re.sub(r'`[^`]*`','`_`',why)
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
    rs=list(ex.map(chk,range(seed,seed+n))); ok=[(s,b) for s,b,_ in rs if b]; print(f'{len(ok)} of {n} accepted,')
    for s,_,e in rs:
        if e.startswith('CRASH'): print(s,e)
    for m,c in Counter(e for _,b,e in rs if not b).most_common(12): print(f'  {c:5} {m}')
    r=[y for x in ex.map(run,[(f'b{seed}_{i}',ok[i:i+25]) for i in range(0,len(ok),25)]) for y in x]
    c=Counter(y for y in r if y in('ran','panic')); print(dict(c)); bad=[y for y in r if y not in('ran','panic')]; print(len(bad),'bad'); print('\n'.join(bad[:25]))
