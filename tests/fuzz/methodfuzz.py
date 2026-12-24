"""Random programs written twice: with plain functions, and with the same functions as methods.
The compiler must find the same mistakes in both. usage: methodfuzz.py <kraken> <out> <seed> <count> [-r run the accepted ones]"""
import sys,os,re,subprocess,concurrent.futures as cf
from collections import Counter
src=open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','..','proofs','compare','compare.py')).read()
exec(src[:src.rindex('\nmain()')])
KRAKEN,OUT=map(os.path.abspath,sys.argv[1:3]); SEED,COUNT=int(sys.argv[3]),int(sys.argv[4]); RUN='-r' in sys.argv; os.makedirs(OUT,exist_ok=True)
TR=os.path.join(os.path.dirname(os.path.abspath(__file__)),'tools','track.h')
def base(t): return t[1] if t[0]=='p' else t[1][1] if t[0] in 'rm' and t[1]!=I and t[1][0]=='p' else None
class Two(Kr):
    """methods=False prints `f(&mut x, y)`; methods=True prints `x.f(y)` with f inside its struct."""
    def __init__(s,prog,methods,rfrom,once=None):
        s.m=methods; s.rfrom=rfrom; s.once=once; s.lines=[]; s.at={}; s.fn=None; s.prog=prog
        for n in STRUCTS:
            a,b=STRUCTS[n]; s.out(0,f'struct {n} {{'); s.out(1,f'a: {kr(a)}'); s.out(1,f'b: {kr(b)}')
            if methods:
                for f in prog.fns:
                    if f.params and base(f.params[0][1])==n: s.func(f,1)
            s.out(0,'}')
        for l in enums(): s.out(0,l)
        for f in prog.fns:
            if not(methods and f.params and base(f.params[0][1])): s.func(f,0)
        s.fn=None; s.out(0,'fn main() {'); s.block(prog.main,1); s.out(0,'}')
    def func(s,f,d):
        s.fn=f; ps=[]
        for i,(n,t) in enumerate(f.params):
            fr=sources(f,n,t)
            if d and i==0: ps.append({'p':'self','r':'&self','m':'&mut self'}[t[0]]+fr)
            else: ps.append(f'{n}: {kr(t)}{fr}')
        q=s.rfrom.get(f.name,[]) if f.ret else []
        r=(f' -> {kr(f.ret)}'+(' from '+', '.join(q) if q else '')) if f.ret else ''
        a=len(s.lines); s.out(d,f"fn {f.name}({', '.join(ps)}){r} {{",f); s.block(f.body,d+1)
        if f.ret: s.out(d+1,f'return {f.out}',f)
        s.out(d,'}')
        if d:
            p=f.params[0][0]
            for i in range(a,len(s.lines)): s.lines[i]=re.sub(rf'\b{p}\b','self',s.lines[i])
    def block(s,b,d):
        lets={n[1]:n for n in b if n[0]=='let' and n[3][0] in('borrow','item','move')}
        inl={}
        if s.once is not None:
            for n in b:
                if n[0]=='call' and n[3] and base(n[2].params[0][1]) and n[3][0] in lets and s.once[n[3][0]]==2: inl[id(n)]=lets[n[3][0]]
        skip={id(n) for n in inl.values()}
        for n in b:
            if id(n) in skip: continue
            if n[0]=='call' and n[3] and base(n[2].params[0][1]):
                f=n[2]; t=f.params[0][1][0]; v=n[3][0]; let=inl.get(id(n)); rest=n[3][1:]
                if let is None: place=v; free={'p':v,'r':v,'m':f'&mut *{v}'}[t]
                else:
                    r=let[3]
                    if r[0]=='move': place=free=r[1]
                    elif r[0]=='borrow': place=kr_place(r[3],r[4],True); free=s.rhs(let[2],r)
                    else: place=kr_place(r[3],r[4],True)+f'[{r[5]}]'; free=s.rhs(let[2],r)
                    if r[0]=='move' and t=='m': free='&mut *'+free
                head=f'let mut {n[1]}: {kr(f.ret)} = ' if n[1] else ''
                s.out(d,head+(f"{place}.{f.name}({', '.join(rest)})" if s.m else f"{f.name}({', '.join([free]+rest)})"),n)
            elif n[0] in('block','if','while'):
                if n[0]=='block': s.out(d,'{'); s.block(n[1],d+1); s.out(d,'}')
                elif n[0]=='if': s.out(d,f'if {n[1]} != 0 {{',n); s.block(n[2],d+1); s.out(d,'} else {'); s.block(n[3],d+1); s.out(d,'}')
                else: s.out(d,f'while {n[1]} != 0 {{',n); s.block(n[2],d+1); s.out(d,'}')
            else: Kr.block(s,[n],d)
    def full(s): return '\n'.join(s.lines)+'\n'
def check(k,f):
    open(f,'w').write(k.full()); c=subprocess.run([KRAKEN,'check',f],capture_output=True,text=True,timeout=20)
    if c.returncode not in(0,1) or 'panicked' in c.stderr: return 'CRASH',c.stderr
    es=re.findall(r'error: (.*)\n\s*--> [^\n]*?:(\d+):\d+',c.stderr)
    if c.returncode and not es: return 'CRASH','refused without an error '+c.stderr
    return [(m,k.at.get(int(l))) for m,l in es],c.stderr
def make(sd):
    ast=Gen.whole(sd); same=0; meth=0; fa,fb=f'{OUT}/{sd}_a.kr',f'{OUT}/{sd}_b.kr'
    rfrom={f.name:[n for n,u in f.params] for f in ast.fns if f.ret}
    for _ in range(140):
        cnt=Counter(re.findall(r'\w+',Two(ast,False,rfrom).full()))
        a,b=Two(ast,False,rfrom,cnt),Two(ast,True,rfrom,cnt); ea,ta=check(a,fa)
        if ea=='CRASH': return sd,'CRASH a '+ta[:300],same,meth
        fixed=False
        for m,n in ea:
            q=re.match(r"a returned `.*` can't hold a borrow from `(\w+)`",m)
            if q and q[1] in rfrom[n.name]: rfrom[n.name].remove(q[1]); fixed=True
        if fixed: continue
        eb,tb=check(b,fb)
        if eb=='CRASH': return sd,'CRASH b '+tb[:300],same,meth
        ga,gb={id(n) for m,n in ea},{id(n) for m,n in eb}
        if (not ga)!=(not gb) or None in [n for _,n in ea+eb]:
            return sd,('DIFF\n  plain: '+' | '.join(sorted({m for m,n in ea if id(n) not in gb}))[:300]+'\n  method: '+' | '.join(sorted({m for m,n in eb if id(n) not in ga}))[:300]),same,meth
        same+=1; meth=sum('.f' in l for l in b.lines)
        if not ea:
            res='ok'
            if RUN and meth:
                c=subprocess.run([KRAKEN,'emit-c',fb],capture_output=True,text=True)
                if c.returncode: return sd,'CRASH emit-c '+c.stderr[-300:],same,meth
                open(fb+'.c','w').write(c.stdout)
                cc=subprocess.run(['/usr/bin/clang','-std=c11','-include',TR,'-w','-fwrapv','-O1','-fsanitize=address,undefined','-o',fb+'.bin',fb+'.c','-lm'],capture_output=True,text=True)
                if cc.returncode: return sd,'C ERROR '+cc.stderr[:300],same,meth
                try:
                    r=subprocess.run([fb+'.bin'],capture_output=True,text=True,timeout=3,env={**os.environ,'ASAN_OPTIONS':'detect_leaks=0:symbolize=0'})
                    if 'Sanitizer' in r.stderr or 'LEAKED' in r.stderr or 'runtime error' in r.stderr: return sd,'MEMORY '+r.stderr[:300],same,meth
                    res='ran'
                except subprocess.TimeoutExpired: res='endless loop'
                os.remove(fb+'.bin'); os.remove(fb+'.c')
            os.remove(fa); os.remove(fb); return sd,res,same,meth
        both=ga&gb or gb; gone=[n for _,n in ea+eb if id(n) in both]; ast=ast.map(lambda x: drop(x,gone),[f for f in gone if isinstance(f,Fn)])
    return sd,'not finished',same,meth
with cf.ThreadPoolExecutor(6) as ex: rs=list(ex.map(make,range(SEED,SEED+COUNT)))
t=Counter(r[1].split('\n')[0][:12] for r in rs); print(dict(t),'|',sum(r[2] for r in rs),'pairs compared,',sum(r[3] for r in rs),'method calls in the final programs')
for r in rs:
    if r[1] not in('ok','ran','endless loop','not finished'): print(r[0],r[1])
