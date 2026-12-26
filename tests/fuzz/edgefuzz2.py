"""Random programs at the edge of what the compiler accepts: one random statement is added at a time,
and kept only if the compiler still accepts the program. Each result runs under AddressSanitizer.
Usage: edgefuzz.py <kraken> <out> <seed> <count> [seconds]"""
import sys,os,re,random,subprocess,time
from concurrent.futures import ThreadPoolExecutor
from ask import QUIET,ends,lost
from jobs import JOBS
print('',end='')
K,OUT,SEED,N=sys.argv[1],sys.argv[2],int(sys.argv[3]),int(sys.argv[4]); LIMIT=float(sys.argv[5]) if len(sys.argv)>5 else 50
os.makedirs(OUT,exist_ok=True); T0=time.time()
F={'Bag':[('items','[str]'),('refs','[&str]')],'A':[('r','&mut str')],'L':[('xs','&mut [str]')],
 'P':[('o','&mut [&str]'),('r','&mut str'),('x','&mut [str]')],'W':[('a','&mut Bag'),('b','&mut Bag')],
 'D':[('p','&mut P'),('n','int')],'B':[('best','&str'),('xs','&mut [str]')],'M':[('ls','[&mut str]'),('t','&str')],
 'I':[('q','&A'),('g','&Bag')],'O':[('w','(&mut str)?'),('k','&str')],'U':[('in','A'),('s','str')]}
F['U']=[('inn','A'),('s','str')]
LONG='-long-enough-to-live-on-the-heap-for-sure'
class G:
    def __init__(s,seed):
        s.r=random.Random(seed); s.n=0; s.fns=[]
        s.use=s.r.sample(list(F),s.r.choice([1,2,2,3]))
        for t in list(s.use):
            for _,f in F[t]:
                f=f.replace('&mut ','').replace('&','')
                if f in F and f not in s.use: s.use.append(f)
    def new(s,p): s.n+=1; return f'{p}{s.n}'
    def text(s): return f'str("t{s.new("")}{LONG}")'
    def places(s,e,ty,d=0,mut=True):
        """Every place reachable from e, with its type and whether it can change."""
        out=[(e,ty,mut)]
        if d>5: return out
        if ty.startswith('&mut '): out+=s.places(f'(*{e})',ty[5:],d+1,mut)
        elif ty.startswith('&') and ty!='&str': out+=s.places(f'(*{e})',ty[1:],d+1,False)
        elif ty in F:
            for f,t in F[ty]: out+=s.places(f'{e}.{f}',t,d+1,mut)
        elif ty=='[&mut str]': out+=s.places(f'{e}[0]','&mut str',d+1,mut)
        return out
    def through(s,P):
        """Places reached through a call that hands back the pointer it was given."""
        out=[]
        for e,t,m in P:
            if m and t in IDS and s.r.random()<.25:
                out+=[p for p in s.places(f'{IDS[t]}(&mut {e})','&mut '+t,2) if p[0]!=f'{IDS[t]}(&mut {e})']
        return out
    def value(s,scope,ty,depth=0,arg=False):
        """An expression of type ty, or None. An argument can be a `&mut` that the call borrows by itself."""
        r=s.r; c=[]
        P=[p for v,t,m in scope for p in s.places(v,t,0,m)]
        if r.random()<.35: P+=s.through(P)
        if arg and ty.startswith('&'):
            t2={'&str':'&mut str'}.get(ty,ty if ty.startswith('&mut ') else '&mut '+ty[1:])
            q=[e for e,t,m in P if t==t2 and (m or not ty.startswith('&mut '))]
            if q and r.random()<.5: return r.choice(q)
        if ty=='&str':
            for e,t,m in P:
                if t=='str': c+=[f'&{e}']*3
                elif t=='[str]': c+=[f'&{e}[0]']*3
                elif t=='[&str]': c+=[f'{e}[0]']*2
                elif t=='&str': c+=[e]
        elif ty.startswith('&mut '):
            c+=[f'&mut {e}' for e,t,m in P if t==ty[5:] and m]*2+[e for e,t,m in P if t==ty and re.fullmatch(r'\w+',e)]
        elif ty.startswith('&'): c+=[f'&{e}' for e,t,m in P if t==ty[1:]]+[e for e,t,m in P if t==ty]
        elif ty in F and depth<2:
            if r.random()<.6:
                a=[(f,s.value(scope,t,depth+1)) for f,t in F[ty]]
                if all(x for _,x in a): c.append(f'{ty}('+', '.join(f'{f}: {x}' for f,x in a)+')')
            c+=[e for e,t,m in P if t==ty and re.fullmatch(r'\w+',e)]
        elif ty=='[&mut str]':
            a=s.value(scope,'&mut str',depth+1)
            if a: c.append(f'[{a}]')
        elif ty=='(&mut str)?': c.append(s.value(scope,'&mut str',depth+1) or 'none')
        elif ty=='int': c.append('1')
        elif ty=='str': c.append(s.text())
        if depth<2:
            for name,ps,ret,_ in s.fns:
                if ret==ty and r.random()<.7:
                    a=[s.value(scope,t,depth+1,True) for t in ps]
                    if all(a): c+=[f'{name}({", ".join(a)})']*(3+len(c))
        return r.choice(c) if c else None
    def attack(s,scope,ok):
        """Borrow from one variable, change what it leads to, then read the borrow. ok(lines) keeps lines that are accepted."""
        r=s.r; roots=[x for x in scope if not re.fullmatch(r'v\d',x[0]) and any(t in('str','[str]') and m for _,t,m in s.places(*x[:2],0,x[2]))]
        if not roots: return
        # what holds pointers is more interesting than what doesn't
        root=r.choice([x for x in roots if '&' in x[1] or x[1] in F and x[1]!='Bag'] or roots) if r.random()<.75 else r.choice(roots)
        v=r.choice(['v0','v1']); wrap=r.random()<.35; pre=[]; base=root
        if wrap:
            n=s.new('w'); hold=[t for t,fs in F.items() if any(f=='&mut '+root[1] for _,f in fs) and len(fs)==1]
            if hold and r.random()<.5: t=r.choice(hold); pre=[f'let mut {n} = {t}({F[t][0][0]}: &mut {root[0]})']; base=(n,t,True)
            elif r.random()<.4: pre=[f'let {n} = &{root[0]}']; base=(n,'&'+root[1],False)
            else: pre=[f'let mut {n} = &mut {root[0]}']; base=(n,'&mut '+root[1],True)
        P=s.places(*base[:2],0,base[2]); T=s.through(P)+s.through(P)
        c=[]
        for e,t,m in P+T*2:
            if t=='str': c+=[f'{v} = &{e}']
            if t=='[str]': c+=[f'{v} = &{e}[0]']
            if t in PEEK:
                i=IDS[t][2:]; c+=[f'{v} = peek{i}(&{e})']+([f'{v} = peekm{i}(&mut {e})'] if m else [])
            if t.startswith('&mut ') and t[5:] in PEEK:
                i=IDS[t[5:]][2:]; c+=[f'{v} = peek{i}({e})',f'{v} = peekm{i}({e})',f'put{i}(&mut o1, {e})',f'{v} = peek{i}({e})']
        for _ in range(4):
            b=pre+[r.choice(c)] if c else []
            if b and ok(['if c == 1 {']+b+['}'] if wrap or r.random()<.2 else b): break
        else: return
        read=['print(o1[o1.len() - 1])'] if b[-1].startswith('put') else [f'print({v})']
        c=[(e,t) for e,t,m in s.places(*root[:2],0,root[2])+s.through(s.places(*root[:2],0,root[2])) if m and t in('str','[str]')]
        for _ in range(5):
            e,t=r.choice(c); q=[f'{e} = {s.text()}'] if t=='str' else [r.choice([f'{e} = []',f'{e}.push({s.text()})',f'{e}[0] = {s.text()}'])]
            k=r.random()
            if k<.3: q=[r.choice(['if c == 1 {','for z in 0..2 {']),f'let mut {v}: &str = "in"']+q+[f'{v} = "z"',f'print({v})','}']
            elif k<.4: q=['for z in 0..2 {']+q+[r.choice(['if c == 1 { break }','if c == 1 { continue }','']),f'{v} = "z"','}']
            elif k<.5: q=q+[f'if c == 9 {{ {v} = "z" }}']
            if ok([x for x in q if x]+read): break
    def stmt(s,scope,d=0):
        r=s.r; k=r.random(); P=[p for v,t,m in scope for p in s.places(v,t,0,m)]
        vs=[v for v,t,m in scope if re.fullmatch(r'v\d',v)]
        if k<.3:
            x=s.value(scope,'&str'); return [f'{r.choice(vs)} = {x}'],[]
        if k<.5:
            c=[(e,t) for e,t,m in P if m and t in('str','[str]')]
            if not c: return None
            e,t=r.choice(c)
            if t=='str': return [f'{e} = {s.text()}'],[]
            return [r.choice([f'{e} = [{s.text()}]',f'{e}.push({s.text()})',f'{e}[0] = {s.text()}'])],[]
        if k<.56:
            c=[(e,t) for e,t,m in P if m and t in('[&str]','&str') and not re.fullmatch(r'v\d',e)]
            if not c: return None
            e,t=r.choice(c); x=s.value(scope,'&str')
            return [f'{e} = {x}' if t=='&str' else r.choice([f'{e}.push({x})',f'{e}[0] = {x}'])],[]
        if k<.78:
            c=[f for f in s.fns if f[2] is None]
            if not c: return None
            f=r.choice(c); a=[s.value(scope,t,1,True) for t in f[1]]
            return ([f'{f[0]}({", ".join(a)})'],[]) if all(a) else None
        if k<.9:
            t=r.choice(['&mut str','&mut [str]']+['&mut '+x for x in s.use]*2+['&'+x for x in s.use]+s.use*2+[f[2] for f in s.fns if f[2] and f[2]!='&str']*2); x=s.value(scope,t)
            if not x: return None
            u=s.new('u'); return [f'let mut {u} = {x}'],[(u,t,True)]
        if d<2:
            body=[]; inner=list(scope)
            if r.random()<.4:
                # the same name again, for another variable
                n,t,_=r.choice([x for x in scope if re.fullmatch(r'v\d',x[0])]*2+[x for x in scope if re.fullmatch(r'u\d+',x[0])])
                x=s.value(scope,t)
                if x: body.append(f'let mut {n}: {t} = {x}')
            for _ in range(r.randint(1,3)):
                q=s.stmt(inner,d+1)
                if q: body+=q[0]; inner+=q[1]
            if body: return [r.choice(['if c == 1 {','for z in 0..2 {','while c > 9 {'])]+body+['}'],[]
        return None
def fmt(name,ps,frm,ret,rfrom,body):
    a=', '.join(f'{p}: {t}'+(f' from {frm[p]}' if frm.get(p) else '') for p,t in ps)
    return f'fn {name}({a})'+(f' -> {ret}'+(f' from {rfrom}' if rfrom else '') if ret else '')+' {\n'+'\n'.join(body)+'\n}\n'
IDS={t:f'id{i}' for i,t in enumerate(list(F)+['[&mut str]','&mut str','str','[str]'])}
HEAD=''.join(f'struct {n} {{ '+', '.join(f'{f}: {t}' for f,t in fs)+' }\n' for n,fs in F.items())
HEAD+=''.join(f'fn {i}(x: &mut {t}) -> &mut {t} {{ return x }}\n' for t,i in IDS.items())
PEEK={'str':'x','[str]':'&x[0]','A':'&*x.r','L':'&x.xs[0]','P':'&x.x[0]','Bag':'&x.items[0]','W':'&x.a.items[0]','D':'&x.p.x[0]','B':'&x.xs[0]','U':'&*x.inn.r','M':'&*x.ls[0]','I':'&x.g.items[0]'}
for t,b in PEEK.items():
    i=IDS[t][2:]
    HEAD+=f'fn peek{i}(x: &{t}) -> &str {{ return {b} }}\nfn peekm{i}(x: &mut {t}) -> &str {{ return {b} }}\nfn put{i}(out: &mut [&str] from x, x: &{t}) {{ out.push({b}) }}\n'
def check(path,src):
    open(path,'w').write(src)
    p=subprocess.run([K,'check',path],capture_output=True,text=True,timeout=20)
    # A refusal is exit code 1. Anything else means the compiler itself broke.
    if p.returncode not in(0,1) or 'panicked at' in p.stderr: raise Crash(p.returncode,p.stderr)
    return p.returncode,p.stderr
class Crash(Exception): pass
def one(seed):
    if time.time()-T0>LIMIT: return None
    try: return build(seed)
    except Crash as e: return seed,'CRASH',f'{OUT}/{seed}.kr exit {e.args[0]} '+' '.join(e.args[1].split())
def build(seed):
    g=G(seed); r=g.r; path=f'{OUT}/{seed}.kr'; done=HEAD; stats=0
    for i in range(r.randint(1,4)):
        name=f'f{i}'; k=r.choice([1,1,2,2,3]); pts=(['&mut '+t for t in g.use]*3+['&'+t for t in g.use]+g.use)*2+['&mut [&str]','&mut [&str]','&mut str','&str','&mut [str]']
        ps=[(f'p{j}',r.choice(pts)) for j in range(k)]; ret=r.choice([None,None,None,'&str','&str','&str','&mut str','&mut [str]']+['&mut '+t for t in g.use]+g.use)
        frm={}; rf=''; body=[]; scope=[('v0','&str',True),('v1','&str',True)]+[(p,t,True) for p,t in ps]
        pre=['let c = 1','let mut v0: &str = "k"','let mut v1: &str = "k"']
        def text(b,end): return fmt(name,ps,frm,ret,rf,pre+b+['print(v0, v1)']+end)
        def attempt(b,end):
            nonlocal rf
            for _ in range(5):
                rc,err=check(path,done+text(b,end)+'fn main() { }\n')
                if rc==0: return True
                m=re.search(r'has to say so: `(\w+): .*? from ([^`]+)`',err)
                if m and frm.get(m[1])!=m[2]: frm[m[1]]=m[2]; continue
                m=re.search(r'write `-> .*? from ([^`]+)`',err)
                if m and rf!=m[1]: rf=m[1]; continue
                return False
            return False
        end=[]
        if ret:
            ok=False
            for _ in range(8):
                x=g.value(scope,ret)
                if x and attempt([],[f'return {x}']): end=[f'return {x}']; ok=True; break
            if not ok: continue
        for _ in range(r.randint(1,7)):
            q=g.stmt(scope)
            if not q: continue
            old=(dict(frm),rf)
            if attempt(body+q[0],end): body+=q[0]; scope+=q[1]
            else: frm.clear(); frm.update(old[0]); rf=old[1]
        def keep(q):
            nonlocal body,rf
            old=(dict(frm),rf)
            if attempt(body+q,end): body=body+q; return True
            frm.clear(); frm.update(old[0]); rf=old[1]; return False
        for _ in range(r.randint(0,2)): g.attack(scope,keep)
        if ret and r.random()<.5:
            for _ in range(4):
                x=g.value(scope,ret); old=(dict(frm),rf)
                if x and attempt(body,[f'return {x}']): end=[f'return {x}']; break
                frm.clear(); frm.update(old[0]); rf=old[1]
        if not attempt(body,end): continue
        done+=text(body,end); g.fns.append((name,[t for _,t in ps],ret,0))
    own=[('s1','str'),('s2','str'),('l1','[str]'),('l2','[str]'),('b1','Bag'),('b2','Bag'),('o1','[&str]'),('o2','[&str]')]
    init={'str':g.text,'[str]':lambda:f'[{g.text()}, {g.text()}]','Bag':lambda:f'Bag(items: [{g.text()}], refs: ["k"])','[&str]':lambda:'["k"]'}
    main=['let c = 1']+[f'let mut {n}: {t} = {init[t]()}' for n,t in own]+[f'let mut v{i}: &str = "k"' for i in range(3)]
    scope=[(n,t,True) for n,t in own]+[(f'v{i}','&str',True) for i in range(3)]; body=[]
    tail=['print(v0, v1, v2)']
    def whole(b): return done+'fn main() {\n'+'\n'.join(main+b+tail)+'\n}\n'
    if check(path,whole([]))[0]: return seed,'GEN',check(path,whole([]))[1][:300]
    for t in g.use+g.use[:1]:
        for _ in range(6):
            x=g.value(scope,t,1); u=g.new('u')
            if x and '(' in x and check(path,whole(body+[f'let mut {u} = {x}']))[0]==0: body.append(f'let mut {u} = {x}'); scope.append((u,t,True)); break
    def keep(q):
        nonlocal body
        if check(path,whole(body+q))[0]: return False
        body=body+q; return True
    for _ in range(r.randint(8,16)):
        if r.random()<.5: g.attack(scope,keep); continue
        q=g.stmt(scope)
        if q and keep(q[0]): scope+=q[1]
    # finally read as much as possible of what is left
    for n,t in own:
        x={'Bag':f'{n}.refs','[&str]':n}.get(t)
        if x and check(path,whole(body+[f'for z in &{x} {{ print(z) }}']))[0]==0: body.append(f'for z in &{x} {{ print(z) }}')
    src=whole(body); rc,err=check(path,src)
    if rc: return seed,'GEN2',err[:300]
    open(path,'w').write(ends(src)); c=subprocess.run([K,'emit-c',path],capture_output=True,text=True)
    if c.returncode: return seed,'EMIT FAIL',(c.stderr or c.stdout)[:200]
    open(path+'.c','w').write(c.stdout)
    q=subprocess.run(['clang',*QUIET,'-std=c11','-fwrapv','-O1','-fsanitize=address,undefined',path+'.c','-o',path[:-3],'-lm'],capture_output=True,text=True)
    if q.returncode: return seed,'C ERROR',q.stderr[:300]
    try: x=subprocess.run([path[:-3]],capture_output=True,text=True,timeout=10)
    except subprocess.TimeoutExpired: return seed,'SLOW',''
    os.remove(path[:-3]); os.remove(path+'.c')
    m=re.search(r'AddressSanitizer: (\S+)|runtime error: (.*)',x.stderr)
    if m: return seed,'MEMORY BUG',m[0]
    if x.returncode: return seed,'panic' if 'kraken panic' in x.stderr else 'EXIT',f'{x.returncode} '+x.stderr[:80]
    if lost(x): return seed,'EXIT',lost(x)
    return seed,'ok',len(body)+done.count('\n')
with ThreadPoolExecutor(JOBS) as ex: rs=[x for x in ex.map(one,range(SEED,SEED+N)) if x]
from collections import Counter
print(len(rs),'programs',dict(Counter(x[1] for x in rs)),'average lines',sum(x[2] for x in rs if x[1]=='ok')//max(1,sum(x[1]=='ok' for x in rs)))
seen=Counter()
for x in rs:
    if x[1] not in('ok','panic'):
        seen[x[1]]+=1
        if seen[x[1]]<=8: print(x[0],x[1],str(x[2])[:260])
