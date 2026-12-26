"""Random generic programs at the edge of what the compiler accepts. Every container and function has a
type parameter T. One random statement is added at a time, and kept only if the program is still accepted.
Then, for each program:
- it runs under AddressSanitizer;
- with T as int, str and &str it has to print the same thing (text is always a digit);
- a copy with the types written out by hand, without generics, has to be accepted and print the same.
Usage: genfuzz.py <kraken> <out> <seed> <count> [seconds]"""
import sys,os,re,random,subprocess,time
from concurrent.futures import ThreadPoolExecutor
from ask import QUIET,ends,lost
print('',end='')
K,OUT,SEED,N=sys.argv[1],sys.argv[2],int(sys.argv[3]),int(sys.argv[4]); LIMIT=float(sys.argv[5]) if len(sys.argv)>5 else 50
os.makedirs(OUT,exist_ok=True); T0=time.time()
F={'Bag':[('items','[T]'),('refs','[&T]')],'A':[('r','&mut T')],'L':[('xs','&mut [T]')],
 'P':[('o','&mut [&T]'),('r','&mut T'),('x','&mut [T]')],'W':[('a','&mut Bag'),('b','&mut Bag')],
 'D':[('p','&mut P'),('n','int')],'B':[('best','&T'),('xs','&mut [T]')],'M':[('ls','[&mut T]'),('t','&T')],
 'I':[('q','&A'),('g','&Bag')],'O':[('w','(&mut T)?'),('k','&T')],'U':[('inn','A'),('s','T')],
 'C':[('v','T?'),('w','(&T)?')],'E':[('s','Slot'),('c','&mut C')]}
NAMES='|'.join(list(F)+['Slot'])
def ty(t): return re.sub(rf'\b({NAMES})\b',r'\1[T]',t)
LONG='0'*40
def render(src,X,hand=False):
    """The program with T as X. The part after //main is ordinary code."""
    def val(m):
        d,t=m[1],m[2]
        if X=='int': return d
        if X=='str': return f'str("{d}")'
        if X=='&str': return f'&{t}' if t else f'"{d}"'
        if X=='&mut str': return f'&mut {t}' if t else 'str("bad")'
    lib,main=src.split('//main\n')
    if hand:
        lib=re.sub(r'(?<=\w)\[T\]','',lib); main=re.sub(r'(?<=\w)\[T\]','',main); lib=re.sub(r'\bT\b',X,lib)
    main=re.sub(r'\bT\b',X,main)
    if X=='&mut str' or X=='&str': main=main.replace(X+'?',f'({X})?'); lib=lib.replace(X+'?',f'({X})?')
    return lib+re.sub(r'VAL<(\d+),(\w*)>',val,main)
class G:
    def __init__(s,seed):
        s.r=random.Random(seed); s.n=0; s.fns=[]; s.main=False; s.digit={}
        s.plain=s.r.random()<.35; s.use=s.r.sample([t for t in F if not s.plain or t not in('C','E')],s.r.choice([1,2,2,3]))
        for t in list(s.use):
            for _,f in F[t]:
                f=f.replace('&mut ','').replace('&','')
                if f in F and f not in s.use: s.use.append(f)
    def new(s,p): s.n+=1; return f'{p}{s.n}'
    def text(s):
        if not s.main: return 'nv.copy()'
        t=s.r.choice(['','t1','t2'])
        return f'VAL<{s.digit.get(t) or s.r.randint(1,9)*1111},{t}>'
    def places(s,e,ty,d=0,mut=True):
        """Every place reachable from e, with its type and whether it can change."""
        out=[(e,ty,mut)]
        if d>5: return out
        if ty.startswith('&mut '): out+=s.places(f'(*{e})',ty[5:],d+1,mut)
        elif ty.startswith('&') and ty[1:]!='T': out+=s.places(f'(*{e})',ty[1:],d+1,False)
        elif ty in F:
            for f,t in F[ty]: out+=s.places(f'{e}.{f}',t,d+1,mut)
        elif ty=='[&mut T]': out+=s.places(f'{e}[0]','&mut T',d+1,mut)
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
            t2=ty if ty.startswith('&mut ') else '&mut '+ty[1:]
            q=[e for e,t,m in P if t==t2 and (m or not ty.startswith('&mut '))]
            if q and r.random()<.5: return r.choice(q)
        if ty=='&T':
            for e,t,m in P:
                if t=='T': c+=[f'&{e}']*3
                elif t=='[T]': c+=[f'&{e}[0]']*3
                elif t=='[&T]': c+=[f'{e}[0]']*2
                elif t=='&T': c+=[e]
                elif t=='T?' and not s.main: c+=[f'({e} else nv)']*3
                elif t=='(&T)?' and not s.main: c+=[f'({e} else nv)']*3
                elif t=='Slot': c+=[f'(slot_get(&{e}) else {"nv" if not s.main else "&s1"})',f'({e}.get() else {"nv" if not s.main else "&s1"})']
        elif ty.startswith('&mut '):
            c+=[f'&mut {e}' for e,t,m in P if t==ty[5:] and m]*2+[e for e,t,m in P if t==ty and re.fullmatch(r'\w+',e)]
        elif ty.startswith('&'): c+=[f'&{e}' for e,t,m in P if t==ty[1:]]+[e for e,t,m in P if t==ty]
        elif ty in F and depth<2:
            if r.random()<.6:
                a=[(f,s.value(scope,t,depth+1)) for f,t in F[ty]]
                if all(x for _,x in a): c.append(f'{ty}{r.choice(["","[T]"])}('+', '.join(f'{f}: {x}' for f,x in a)+')')
            c+=[e for e,t,m in P if t==ty and re.fullmatch(r'\w+',e)]
        elif ty=='[&mut T]':
            a=s.value(scope,'&mut T',depth+1)
            if a: c.append(f'[{a}]')
        elif ty in('(&mut T)?','(&T)?'): c.append(s.value(scope,ty[1:-2],depth+1) or 'none')
        elif ty=='T?': c+=['none',s.text(),s.text()]
        elif ty=='Slot': c+=['Slot.Empty',f'Slot.Full({s.text()})',f'Slot[T].Full({s.text()})']
        elif ty=='int': c.append('1')
        elif ty=='T': c.append(s.text())
        if depth<2:
            for name,ps,ret,_ in s.fns:
                if ret==ty and r.random()<.7:
                    a=[s.value(scope,t,depth+1,True) for t in ps]
                    if all(a): c+=[f'{name}{r.choice(["","","[T]"])}({", ".join(a+(["nv" if not s.main else "&s1"]))})']*(3+len(c))
        return r.choice(c) if c else None
    def attack(s,scope,ok):
        """Borrow from one variable, change what it leads to, then read the borrow. ok(lines) keeps lines that are accepted."""
        r=s.r; roots=[x for x in scope if not re.fullmatch(r'v\d',x[0]) and any(t in('T','[T]','T?','Slot') and m for _,t,m in s.places(*x[:2],0,x[2]))]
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
            if t=='T': c+=[f'{v} = &{e}']
            if t=='T?': c+=[f'{v} = ({e} else {"nv" if not s.main else "&s1"})']*2
            if t=='Slot': c+=[f'{v} = (slot_get(&{e}) else {"nv" if not s.main else "&s1"})']*2
            if t=='[T]': c+=[f'{v} = &{e}[0]']+([] if s.plain else [f'for q in &{e} {{ {v} = q }}',f'for q in {e} {{ {v} = q }}'])
            if t in PEEK:
                i=IDS[t][2:]; c+=[f'{v} = peek{i}(&{e})']+([f'{v} = peekm{i}(&mut {e})'] if m else [])
            if t.startswith('&mut ') and t[5:] in PEEK:
                i=IDS[t[5:]][2:]; c+=[f'{v} = peek{i}({e})',f'{v} = peekm{i}({e})',f'put{i}(&mut o1, {e})',f'{v} = peek{i}({e})']
        for _ in range(4):
            b=pre+[r.choice(c)] if c else []
            if b and ok(['if c == 1 {']+b+['}'] if wrap or r.random()<.2 else b): break
        else: return
        read=['print(o1[o1.len() - 1])'] if b[-1].startswith('put') else [f'print({v})']
        c=[(e,t) for e,t,m in s.places(*root[:2],0,root[2])+s.through(s.places(*root[:2],0,root[2])) if m and t in('T','[T]','T?','Slot')]
        for _ in range(5):
            e,t=r.choice(c); q=[f'{e} = {s.text()}'] if t=='T' else [r.choice([f'{e} = none',f'{e} = {s.text()}'])] if t=='T?' else [r.choice([f'{e} = Slot.Empty',f'{e}.set({s.text()})'])] if t=='Slot' else [r.choice([f'{e} = []',f'{e}.push({s.text()})',f'{e}[0] = {s.text()}'])]
            k=r.random()
            if k<.3: q=[r.choice(['if c == 1 {','for z in 0..2 {']),f'let mut {v}: &T = {"nv" if not s.main else "&s1"}']+q+[f'{v} = {"nv" if not s.main else "&s1"}',f'print({v})','}']
            elif k<.4: q=['for z in 0..2 {']+q+[r.choice(['if c == 1 { break }','if c == 1 { continue }','']),f'{v} = {"nv" if not s.main else "&s1"}','}']
            elif k<.5: q=q+[f'if c == 9 {{ {v} = {"nv" if not s.main else "&s1"} }}']
            if ok([x for x in q if x]+read): break
    def stmt(s,scope,d=0):
        r=s.r; k=r.random(); P=[p for v,t,m in scope for p in s.places(v,t,0,m)]
        vs=[v for v,t,m in scope if re.fullmatch(r'v\d',v)]
        if k<.3:
            x=s.value(scope,'&T')
            q=[e for e,t,m in P if t=='Slot']
            if q and r.random()<.3:
                e=r.choice(q); return [f'when {r.choice(["&","&mut ",""])}{e} {{',f'Full(q) {{ {r.choice([r.choice(vs)+" = q",f"*q = {s.text()}","print(q)"])} }}','Empty { }','}'],[]
            q=[] if s.plain else [e for e,t,m in P if t in('[T]','&[T]','&mut [T]')]
            if q and r.random()<.3:
                e=r.choice(q); return [f'for q in {r.choice(["&",""])}{e} {{ {r.choice([r.choice(vs)+" = q","print(q)",f"{e}.push({s.text()})"])} }}'],[]
            return [f'{r.choice(vs)} = {x}'],[]
        if k<.5:
            c=[(e,t) for e,t,m in P if m and t in('T','[T]','T?','Slot')]
            if not c: return None
            e,t=r.choice(c)
            if t=='T?': return [r.choice([f'{e} = {s.text()}',f'{e} = none',f'let mut {s.new("k")} = {e}.take()'])],[]
            if t=='Slot': return [r.choice([f'{e}.set({s.text()})',f'{e} = Slot.Empty',f'{e} = Slot.Full({s.text()})'])],[]
            if t=='T': return [f'{e} = {s.text()}'],[]
            return [r.choice([f'{e} = [{s.text()}]',f'{e}.push({s.text()})',f'{e}[0] = {s.text()}'])],[]
        if k<.56:
            c=[(e,t) for e,t,m in P if m and t in('[&T]','&T','(&T)?') and not re.fullmatch(r'v\d',e)]
            if not c: return None
            e,t=r.choice(c); x=s.value(scope,'&T')
            return [f'{e} = {x}' if t!='[&T]' else r.choice([f'{e}.push({x})',f'{e}[0] = {x}'])],[]
        if k<.78:
            c=[f for f in s.fns if f[2] is None]
            if not c: return None
            f=r.choice(c); a=[s.value(scope,t,1,True) for t in f[1]]
            return ([f'{f[0]}{r.choice(["","","[T]"])}({", ".join(a+(["nv" if not s.main else "&s1"]))})'],[]) if all(a) else None
        if k<.9:
            t=r.choice(['&mut T','&mut [T]','T','[T]']+([] if s.plain else ['T?'])+['&mut '+x for x in s.use]*2+['&'+x for x in s.use]+s.use*2+[f[2] for f in s.fns if f[2] and f[2]!='&T']*2); x=s.value(scope,t)
            if not x: return None
            u=s.new('u'); return [f'let mut {u}{r.choice(["",": "+ty(t)]) if t in F else ": "+ty(t)} = {x}'],[(u,t,True)]
        if d<2:
            body=[]; inner=list(scope)
            if r.random()<.4:
                # the same name again, for another variable
                n,t,_=r.choice([x for x in scope if re.fullmatch(r'v\d',x[0])]*2+[x for x in scope if re.fullmatch(r'u\d+',x[0])])
                x=s.value(scope,t)
                if x: body.append(f'let mut {n}: {ty(t)} = {x}')
            for _ in range(r.randint(1,3)):
                q=s.stmt(inner,d+1)
                if q: body+=q[0]; inner+=q[1]
            if body: return [r.choice(['if c == 1 {','for z in 0..2 {','while c > 9 {'])]+body+['}'],[]
        return None
def uses(fns):
    """Uses the version of every function for T, without running it: `anyN` gives a value of any type."""
    out=[]; body=[]; seen={}
    for f in fns:
        args=[]
        for t in f[1]+['&T']:
            t=ty(t)
            if t not in seen:
                seen[t]=f'any{len(seen)}'; out.append(f'fn {seen[t]}() -> {t} {{ return {seen[t]}() }}')
            args.append(seen[t]+'()')
        body.append(f'{f[0]}({", ".join(args)})')
    return '\n'.join(out)+'\nfn uses() {\nif 1 == 2 {\n'+'\n'.join(body)+'\n}\n}\n'
def fmt(name,ps,frm,ret,rfrom,body):
    a=', '.join(f'{p}: {ty(t)}'+(f' from {frm[p]}' if frm.get(p) else '') for p,t in ps+[('nv','&T')])
    return f'fn {name}[T]({a})'+(f' -> {ty(ret)}'+(f' from {rfrom}' if rfrom else '') if ret else '')+' {\n'+'\n'.join(body)+'\n}\n'
IDS={t:f'id{i}' for i,t in enumerate(list(F)+['[&mut T]','&mut T','T','[T]'])}
HEAD=''.join(f'struct {n}[T] {{ '+', '.join(f'{f}: {ty(t)}' for f,t in fs)+' }\n' for n,fs in F.items())
HEAD+='''enum Slot[T] {
Full(T)
Empty
fn get(&self) -> &T? {
when self {
Full(v) { return v }
Empty { return none }
}
}
fn set(&mut self from v, v: T) {
when self {
Full(old) { *old = v }
Empty { *self = Slot.Full(v) }
}
}
}
fn slot_get[T](s: &Slot[T]) -> &T? {
when s {
Full(v) { return v }
Empty { return none }
}
}
'''
HEAD+=''.join(f'fn {i}[T](x: &mut {ty(t)}) -> &mut {ty(t)} {{ return x }}\n' for t,i in IDS.items())
PEEK={'T':'x','[T]':'&x[0]','A':'&*x.r','L':'&x.xs[0]','P':'&x.x[0]','Bag':'&x.items[0]','W':'&x.a.items[0]','D':'&x.p.x[0]','B':'&x.xs[0]','U':'&*x.inn.r','M':'&*x.ls[0]','I':'&x.g.items[0]'}
for t,b in PEEK.items():
    i=IDS[t][2:]
    HEAD+=f'fn peek{i}[T](x: &{ty(t)}) -> &T {{ return {b} }}\nfn peekm{i}[T](x: &mut {ty(t)}) -> &T {{ return {b} }}\nfn put{i}[T](out: &mut [&T] from x, x: &{ty(t)}) {{ out.push({b}) }}\n'
class Crash(Exception): pass
def checked(path):
    """`kraken check`. It accepts (0) or refuses (1). Anything else is a bug in the compiler."""
    try: p=subprocess.run([K,'check',path],capture_output=True,text=True,timeout=20)
    except subprocess.TimeoutExpired: raise Crash('no answer from check in 20 seconds','')
    if p.returncode not in(0,1) or 'panicked at' in p.stderr: raise Crash(f'exit {p.returncode}',p.stderr)
    return p
def check(path,src,X,hand=False):
    open(path,'w').write(render(src,X,hand)); p=checked(path); return p.returncode,p.stderr
def one(seed):
    try: return program(seed)
    except Crash as e: return seed,'CRASH',f'{OUT}/{seed}*.kr {e.args[0]} '+' '.join(e.args[1].split())
def program(seed):
    if time.time()-T0>LIMIT: return None
    g=G(seed); r=g.r; X=r.choice(['str','&str','&str','&str','int','&mut str']); path=f'{OUT}/{seed}.kr'; done=HEAD; stats=0
    for i in range(r.randint(1,4)):
        name=f'f{i}'; k=r.choice([1,1,2,2,3]); pts=(['&mut '+t for t in g.use]*3+['&'+t for t in g.use]+g.use)*2+['&mut [&T]','&mut [&T]','&mut T','&T','&mut [T]','T','&[T]']+([] if g.plain else ['&Slot','&mut Slot','&mut C'])
        ps=[(f'p{j}',r.choice(pts)) for j in range(k)]; ret=r.choice([None,None,None,'&T','&T','&T','&mut T','&mut [T]']+([] if g.plain else ['T?'])+['&mut '+t for t in g.use]+g.use)
        frm={}; rf=''; body=[]; scope=[('v0','&T',True),('v1','&T',True)]+[(p,t,True) for p,t in ps]
        pre=['let c = 1','let mut v0: &T = nv','let mut v1: &T = nv']
        def text(b,end): return fmt(name,ps,frm,ret,rf,pre+b+['print(v0, v1)']+end)
        def attempt(b,end):
            nonlocal rf
            for _ in range(5):
                rc,err=check(path,done+text(b,end)+'//main\n'+uses(g.fns+[(name,[t for _,t in ps],ret,0)])+'fn main() { uses() }\n',X)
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
    g.main=True; g.digit={'t1':1111,'t2':2222}
    own=[('s1','T'),('s2','T'),('l1','[T]'),('l2','[T]'),('b1','Bag'),('b2','Bag'),('o1','[&T]'),('o2','[&T]'),('e1','Slot'),('c1','C')]
    if g.plain: own=own[:-2]
    if X=='&mut str': own=[x for x in own if x[0] not in('l2','b2')]
    fresh=[]
    def new():
        fresh.append(f'x{len(fresh)}'); d=r.randint(1,9)*1111
        return f'VAL<{d},{fresh[-1]}>',f'let mut {fresh[-1]} = str("{d}")'
    pre=[]
    def val():
        if X!='&mut str': return g.text()
        a,b=new(); pre.append(b); return a
    init={'T':val,'[T]':lambda:f'[{val()}, {val()}]','Bag':lambda:f'Bag[T](items: [{val()}], refs: [&s1])','[&T]':lambda:'[&s1]','Slot':lambda:f'Slot.Full({val()})','C':lambda:f'C[T](v: {val()}, w: none)'}
    decl=[f'let mut {n}: {ty(t)} = {init[t]()}' for n,t in own]
    main=['let c = 1','let mut t1 = str("1111")','let mut t2 = str("2222")']+pre+decl+[f'let mut v{i}: &T = &s1' for i in range(3)]
    scope=[(n,t,True) for n,t in own]+[(f'v{i}','&T',True) for i in range(3)]; body=[]
    tail=['print(v0, v1, v2)']
    def whole(b): return done+'//main\n'+uses(g.fns)+'fn main() {\nuses()\n'+'\n'.join(main+b+tail)+'\n}\n'
    if check(path,whole([]),X)[0]: return seed,'GEN',check(path,whole([]),X)[1][:300]
    for t in g.use+g.use[:1]:
        for _ in range(6):
            x=g.value(scope,t,1); u=g.new('u')
            if x and '(' in x and check(path,whole(body+[f'let mut {u} = {x}']),X)[0]==0: body.append(f'let mut {u} = {x}'); scope.append((u,t,True)); break
    def keep(q):
        nonlocal body
        if check(path,whole(body+q),X)[0]: return False
        body=body+q; return True
    for _ in range(r.randint(8,16)):
        if r.random()<.5: g.attack(scope,keep); continue
        if r.random()<.2:
            t=r.choice(['t1','t2']); d=r.randint(1,9)*1111
            if keep([f'{t} = str("{d}")']): g.digit[t]=d
            continue
        q=g.stmt(scope)
        if q and keep(q[0]): scope+=q[1]
    # finally read as much as possible of what is left
    for n,t in own:
        x={'Bag':f'{n}.refs','[&T]':n}.get(t)
        if x and check(path,whole(body+[f'for z in &{x} {{ print(z) }}']),X)[0]==0: body.append(f'for z in &{x} {{ print(z) }}')
    src=whole(body); rc,err=check(path,src,X)
    if rc: return seed,'GEN2',err[:300]
    kind,out=run(path,True)
    if kind not in('ok','panic'): return seed,kind,out
    n=len(body)+done.count('\n'); note=X
    for Y in ('int','str','&str'):
        if Y==X: continue
        other=f'{path[:-3]}_{Y.strip("&")}{"v" if "&" in Y else ""}.kr'
        if check(other,src,Y)[0]==0:
            k2,o2=run(other,False)
            if (k2,o2)!=(kind,out): return seed,'DIFFERENT OUTPUT',f'{X}: {out!r} {Y}: {o2!r}'
            note+='='+Y
        os.remove(other)
    for Y in ('str','&str'):
        if Y=='&str':
            # here a loop, `when` or `else` copies the `&str` when the types are written out: that difference is agreed
            own='fn f0'+src.split('fn f0',1)[-1]
            if 'fn f0' not in src or re.search(r'for q in|when | else |[Ss]lot|\bE\b',own): continue
        if check(path,src,Y)[0]: continue
        # with the types written out, a `from` can be impossible, and then it has to go
        hand=f'{path[:-3]}_hand.kr'; text=render(src if Y=='str' else re.sub(r'enum Slot\[T\] \{.*?(?=fn id0)','',re.sub(r'struct E\[T\].*\n|fn \w+\[T\]\(.*Slot\[T\].*\n|fn \w+\[T\]\(.*\bE\[T\].*\n','',src),flags=re.S),Y,True)
        for _ in range(30):
            open(hand,'w').write(text); p=checked(hand)
            m=re.search(r"cannot hold a borrow from `([^`]+)`.*?\n *--> \S+:(\d+):(\d+)",p.stderr) or re.search(r"is not `&mut`, so it cannot use `from`(\b)?.*?\n *--> \S+:(\d+):(\d+)",p.stderr)
            if not m: break
            L=text.split('\n'); i,j=int(m[2])-1,int(m[3])-1; l=L[i]
            if m[1]: w=m[1]; left,right=l[:j],l[j+len(w):]
            else: w=re.match(r'[\w.]+(, [\w.]+(?!\w*:))*',l[j:])[0]; left,right=l[:j],l[j+len(w):]
            if left.endswith('from ') and re.match(r', [\w.]+(?![\w.]*:)',right): right=right[2:]
            elif left.endswith('from '): left=left[:-6]
            else: left=left[:-2]
            L[i]=left+right; text='\n'.join(L)
        if p.returncode: return seed,'HAND REFUSED',f'{Y}: '+p.stderr[:250]
        check(path,src,Y); a,b=run(path,False),run(hand,False)
        if a!=b: return seed,'HAND DIFFERS',f'{Y}: {a} {b}'
        os.remove(hand); note+=' hand'+Y
    check(path,src,X)
    return seed,kind,n,note
def run(path,asan):
    t=open(path).read(); open(path,'w').write(ends(t)); c=subprocess.run([K,'emit-c',path],capture_output=True,text=True); open(path,'w').write(t)
    if c.returncode: return 'EMIT FAIL',(c.stderr or c.stdout)[:200]
    open(path+'.c','w').write(c.stdout); exe=path[:-3]
    q=subprocess.run(['clang',*QUIET,'-std=c11','-fwrapv']+(['-O1','-fsanitize=address,undefined'] if asan else ['-O0'])+[path+'.c','-o',exe,'-lm'],capture_output=True,text=True)
    if q.returncode: return 'C ERROR',q.stderr[:300]
    try: x=subprocess.run([exe],capture_output=True,text=True,timeout=10)
    except subprocess.TimeoutExpired: return 'SLOW',''
    os.remove(exe); os.remove(path+'.c')
    m=re.search(r'AddressSanitizer: (\S+)|runtime error: (.*)',x.stderr)
    if m: return 'MEMORY BUG',m[0]
    if x.returncode and 'kraken panic' not in x.stderr: return 'EXIT',f'{x.returncode} '+x.stderr[:200]
    if lost(x): return 'EXIT',lost(x)
    return ('panic' if x.returncode else 'ok'),x.stdout
with ThreadPoolExecutor(int(os.environ.get("THREADS","4"))) as ex: rs=[x for x in ex.map(one,range(SEED,SEED+N)) if x]
from collections import Counter
print(Counter(w for x in rs if len(x)>3 for w in x[3].split()))
print(len(rs),'programs',dict(Counter(x[1] for x in rs)),'average lines',sum(x[2] for x in rs if x[1]=='ok')//max(1,sum(x[1]=='ok' for x in rs)))
seen=Counter()
for x in rs:
    if x[1] not in('ok','panic'):
        seen[x[1]]+=1
        if seen[x[1]]<=8: print(x[0],x[1],str(x[2])[:260])
sys.exit(1 if seen else 0)
