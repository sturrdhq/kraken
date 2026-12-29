# Generates random Kraken functions, keeps the ones the checker accepts, runs them together under ASan.
import random,subprocess,sys,os,re,concurrent.futures as cf
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
from jobs import JOBS
from ask import QUIET,lost
K,out,seed,n=sys.argv[1],sys.argv[2],int(sys.argv[3]),int(sys.argv[4]); os.makedirs(out,exist_ok=True)
PRE='''struct U {
    name: str
    tags: [str]
    nick: str?
    n: int
}
struct V {
    s: &str
    n: int
}
struct N {
    v: int
    s: &str
    next: N?
}
enum E {
    A(s: str)
    B(t: [str], n: int)
    C
}
fn eat(s: str) -> int { return s.len() as int }
fn eatu(u: U) -> int { return u.n + u.tags.len() as int }
fn eatl(l: [str]) -> int { return l.len() as int }
fn echo(s: str) -> str { return s }
fn mkl(a: str, b: str) -> [str] { return [a, b] }
fn view(s: &str) -> &str { return s }
fn firstn(l: &[str]) -> &str { return l.get(0) else "none" }
fn addc(l: &mut [str], s: &str) { l.push(s.copy()) }
fn setv(v: &mut V from s, s: &str) { v.s = s }
fn addv(l: &mut [&str] from s, s: &str) { l.push(s) }
fn wipe(l: &mut [str]) { l.pop(); }
fn bump(u: &mut U) { u.n += 1; u.name = str("bumped-name") }
fn mka(s: &str, n: int) -> str { let a = s.copy(); let mut k = 0; if true { let mut l: [str] = []; l.push(a.copy()); l.push(str("in")); k = l.len() as int }; return n > k ? a : (n > 0 ? a.trim() : "afn").copy() }
fn mkal(s: &str, n: int) -> [str] { let mut o: [str] = []; for i in 0..n { o.push(mka(s, i)) }; return o }
fn two(a: str, n: int) -> int { return n + a.len() as int }
fn mku(n: int) -> U { return U(name: str("tmp-name"), tags: [str("tmp-tag")], nick: n > 2 ? str("tmp-nick") : none, n: n) }
fn may(n: int) -> str? fails &str {
    if n % 3 == 0 { fail "bad-number" }
    if n % 3 == 1 { return none }
    return str("maybe-value")
}
fn mke(n: int) -> E {
    if n % 3 == 0 { return E.A(str("enum-a")) }
    if n % 3 == 1 { return E.B([str("enum-b")], n) }
    return E.C
}
'''
def cp(x): return f'({x}).copy()' if x[0]=='&' else f'{x}.copy()'   # `&a.copy()` is a pointer to the copy
class G:
    def __init__(s,r): s.r=r; s.c=0; s.sc=[[]]; s.loop=0; s.arena=0
    def new(s,t,mut=True): s.c+=1; v=f'v{s.c}'; s.sc[-1].append((v,t,mut)); return v
    def pick(s,t,mut=False):
        c=[v for q in s.sc for v,ty,m in q if ty==t and (m or not mut)]
        return s.r.choice(c) if c else None
    def tv(s,d):
        r=s.r; c=f'{s.ex("int",2)} > {r.randint(0,6)}'; m=lambda: r.choice([f'echo({s.ex("str",2)}).trim()',f'view(&echo({s.ex("str",2)}))',f'&mku({r.randint(0,4)}).name',f'firstn(&mkl({s.ex("str",2)}, {s.ex("str",2)}))',f'(mku({r.randint(0,4)}).nick else {s.ex("sv",2)})'])
        a=m(); b=r.choice([m(),s.ex('sv',2),f'({s.ex("int",2)} > 3 ? {m()} : {s.ex("sv",2)})'])
        if r.random()<.5:a,b=b,a
        return r.choice([f'({c} ? {a} : {b})',f'({c} ? {a} : {b})',f'(mku({r.randint(0,4)}).nick else {b})'])
    def ex(s,t,d=0):
        r=s.r; R=r.random
        def lit(): return f'"{r.choice(["alpha","beta","gamma-long-text"])}"'
        v=s.pick(t)
        if t=='int':
            o=[str(r.randint(0,9))]+([v]*3 if v else [])
            for ty,f in(('str','{}.len() as int'),('L','{}.len() as int'),('U','{}.n'),('V','{}.n')):
                w=s.pick(ty); 
                if w:o.append('('+f.format(w)+')')
            I=lambda:r.randint(0,4)
            o+=[f'(mkl({s.ex("str",2)}, {s.ex("str",2)})[1].len() as int)',f'(view(&echo({s.ex("str",2)})).len() as int)',f'(firstn(&mku({I()}).tags).len() as int)',f'(mku({I()}).name.trim().len() as int)',f'eatu(mku({I()}))',f'(mku({I()}).nick.is_some() ? 1 : 2)']
            if d<2:
                T=s.tv(d); o+=[f'({T}.len() as int)',f'(view({T}).len() as int)',f'({T} == {s.ex("sv",2)} ? 1 : 2)']*2
            w=s.pick('str',True)
            if w and d<2:o+=[f'two({w}, if {s.ex("int",2)} > 3 {{ {w} = str("re-set"); 1 }} else {{ {w} = {s.ex("str",2)}; 2 }})']*2
            if s.loop and d==0:o+=[f'two({s.ex("str",2)}, if {s.ex("int",2)} > 6 {{ {r.choice(["break","continue"])} }} else {{ 3 }})']
            if d<2: o+= [f'({s.ex("int",d+1)} + {s.ex("int",d+1)})',f'eat({s.ex("str",d+1)})']
            return r.choice(o)
        if t=='sv':
            o=[lit()]+([v]*3 if v else [])
            for ty,fs in(('str',['&{}','{}.trim()','view(&{})','{}[0..1]']),('L',['firstn(&{})']),('U',['&{}.name','firstn(&{}.tags)']),('V',['{}.s'])):
                w=s.pick(ty)
                if w:o.append(r.choice(fs).format(w))
            if d<2:o.append(f'(1 > {r.randint(0,2)} ? {s.ex("sv",d+1)} : {s.ex("sv",d+1)})')
            return r.choice(o)
        if t=='str':
            w=s.pick('sv')
            o=[f'str({lit()})']+([v]*4 if v else [])+([f'{v}.copy()',f'echo({v})',f'{v}.copy()'] if v else [])+([f'{w}.copy()',f'{w}.copy()'] if w else [])
            if d<2:o+=[f'{cp(s.tv(d))}']
            if s.arena:o+=[f'mka({s.ex("sv",2)}, {r.randint(0,4)})']
            l=s.pick('L',True)
            if l:o+=[f'({l}.pop() else str("popped"))']
            if d<2:o+=[f'(1 > {r.randint(0,2)} ? {s.ex("str",d+1)} : {s.ex("str",d+1)})',f'if {s.ex("int",2)} > 3 {{ {s.ex("str",d+1)} }} else {{ {s.ex("str",d+1)} }}']
            return r.choice(o)
        if t=='L':
            o=[f'[{s.ex("str",2)}]',f'[{s.ex("str",2)}, {s.ex("str",2)}]',f'mkl({s.ex("str",2)}, {s.ex("str",2)})']+([v]*3+[f'{v}.copy()',f'{v}.copy()'] if v else [])
            return r.choice(o)
        if t=='LV': return r.choice([f'[{s.ex("sv",2)}]']+([v] if v else [])+([f'{s.pick("str")}.lines()'] if s.pick('str') else []))
        if t=='U': return r.choice([f'U(name: {s.ex("str",2)}, tags: {s.ex("L",2)}, nick: {r.choice(["none",s.ex("str",2)])}, n: {s.ex("int",2)})']+([v,v,f'{v}.copy()',f'{v}.copy()'] if v else []))
        if t=='V': return r.choice([f'V(s: {s.ex("sv",1)}, n: {s.ex("int",2)})']+([v] if v else []))
        if t=='E': return r.choice([f'E.A({s.ex("str",2)})',f'E.B({s.ex("L",2)}, {s.ex("int",2)})','E.C',f'mke({s.ex("int",2)})']+([v,v,f'{v}.copy()'] if v else []))
        if t=='N': return f'N(v: {s.ex("int",2)}, s: {s.ex("sv",1)}, next: {r.choice(["none",v or "none"])})'
    def show(s):
        ps=[]
        for t,f in(('sv','{}'),('str','&{}'),('int','{}'),('V','{}.s'),('L','{}.len()'),('U','&{}.name'),('LV','{}[0]'),('N','{}.s')):
            v=s.pick(t)
            if v and s.r.random()<.5: ps.append(f.format(v)) if t!='LV' else 0
        return f'print({", ".join(ps) or "0"})'
    def block(s,ind,n):
        s.sc.append([]); o=[]
        for _ in range(n): o+=s.stmt(ind)
        if s.r.random()<.5:o.append('    '*ind+s.show())
        s.sc.pop(); return o
    def stmt(s,ind):
        r=s.r; p='    '*ind; T=['int','sv','str','str','L','LV','U','V','E']+(['N'] if s.arena else [])
        k=r.random(); sub=lambda:s.block(ind+1,r.randint(1,3))
        if k<.3:
            t=r.choice(T); e=s.ex(t); ann={'int':'int','sv':'&str','str':'str','L':'[str]','LV':'[&str]','U':'U','V':'V','E':'E'}.get(t)
            m=r.random()<.7 or t=='N'; v=s.new(t,m); return [f'{p}let {"mut " if m else ""}{v}{": "+ann if ann and r.random()<.7 else ""} = {e}']
        if k<.42:
            t=r.choice(T); v=s.pick(t,True)
            return [f'{p}{v} = {s.ex(t)}'] if v else []
        if k<.6:
            o=[]; l=s.pick('L',True); u=s.pick('U',True); w=s.pick('V',True); lv=s.pick('LV',True); n=s.pick('N',True)
            if s.arena:
                q=s.pick('str',True)
                if q:o+=[f'{q} = mka({s.ex("sv",2)}, {r.randint(0,4)})']*2
                if l:o+=[f'{l}.push(mka({s.ex("sv",2)}, {r.randint(0,4)}))',f'{l} = mkal({s.ex("sv",2)}, {r.randint(0,4)})']*2
            if l:o+=[f'{l}.push({s.ex("str",1)})',f'{l}.push({cp(s.ex("sv",2))})',f'{l}.pop()',f'wipe(&mut {l})',f'addc(&mut {l}, {s.ex("sv",1)})',f'if {l}.len() > 0 {{ {l}[0] = {s.ex("str",1)} }}']
            if u:o+=[f'{u}.name = {s.ex("str",1)}',f'{u}.tags = {s.ex("L",1)}',f'{u}.nick = {s.ex("str",1)}',f'bump(&mut {u})',f'{u}.tags.push({s.ex("str",1)})',f'addc(&mut {u}.tags, {s.ex("sv",1)})',f'{u}.nick.take()']
            if w:o+=[f'{w}.s = {s.ex("sv",1)}',f'setv(&mut {w}, {s.ex("sv",1)})']
            if lv:o+=[f'{lv}.push({s.ex("sv",1)})',f'addv(&mut {lv}, {s.ex("sv",1)})',f'{lv}.pop()']
            if n:o+=[f'{n}.s = {s.ex("sv",1)}',f'{n}.next = {r.choice(["none",s.pick("N")])}',f'{n}.next.take()']
            return [p+r.choice(o)] if o else []
        if k<.68: return [f'{p}if {s.ex("int")} > {r.randint(0,6)} {{']+sub()+([f'{p}}} else {{']+sub() if r.random()<.5 else [])+[p+'}']
        if k<.76:
            s.loop+=1; i=f'i{s.c}'; s.c+=1; b=sub(); 
            if r.random()<.4:b.insert(r.randint(0,len(b)) if all('{' not in x and '}' not in x for x in b) else 0,f'{p}    if {i} == 1 {{ {r.choice(["break","continue"])} }}')
            s.loop-=1; return [f'{p}for {i} in 0..3 {{']+b+[p+'}']
        if k<.81:
            l=s.pick('L'); tl=r.random()<.4
            if not l and not tl:return []
            s.sc.append([]); x=s.new('sv',False); b=sub(); s.sc.pop(); return [f'{p}for {x} in '+(r.choice([f'mkl({s.ex("str",2)}, {s.ex("str",2)})',f'mku({r.randint(0,4)}).tags',f'&mku(1).tags',f'echo({s.ex("str",2)}).lines()']) if tl else '&'+l)+' {']+b+[p+'}']
        if k<.87:
            s.arena+=1; b=sub(); s.arena-=1; return [f'{p}if true {{']+b+[p+'}']
        if k<.94:
            e=s.pick('E')
            if r.random()<.4 or not e: e=f'mke({s.ex("int",2)})'; own=True
            else: own=r.random()<.5
            o=[f'{p}when {"" if own else "&"}{e} {{']
            s.sc.append([]); x=s.new('str' if own else 'sv',False); o+=[f'{p}    A({x}) {{']+[('    '+z) for z in sub()]+[f'{p}    }}']; s.sc.pop()
            s.sc.append([]); x=s.new('L' if own else 'LR',False); y=s.new('int',False); o+=[f'{p}    B({x}, {y}) {{']+[('    '+z) for z in sub()]+[f'{p}    }}']; s.sc.pop()
            return o+[f'{p}    C {{ }}',p+'}']
        if k<.97:
            u=s.pick('U'); 
            if not u:return []
            m='&mut ' if r.random()<.3 else ''
            v=s.new('MS' if m else 'sv',False); return [f'{p}let {v} = {m}{u}.nick else {{ {"continue" if s.loop else "return"} }}']
        fb=s.ex("str",2); a=s.c; s.c+=1; v=s.new('str')
        return [f'{p}let o{a} = may({a}) else err {{',f'{p}    print(err)',f'{p}    {"continue" if s.loop else "return"}',f'{p}}}',f'{p}let mut {v} = o{a} else {fb}']
def gen(sd):
    r=random.Random(sd); g=G(r); b=[]
    for _ in range(r.randint(5,14)): b+=g.stmt(1)
    b.append('    '+g.show()); return 'fn NAME() {\n'+'\n'.join(b)+'\n}\n'
def chk(sd):
    f=f'{out}/c{sd}.kr'; body=gen(sd); open(f,'w').write(PRE+body.replace('NAME','t')+'fn main() { t() }\n')
    try:c=subprocess.run([K,'check',f],capture_output=True,text=True,timeout=2)
    except subprocess.TimeoutExpired:return sd,None,'SLOW over 2s'
    os.remove(f)
    if c.returncode==0:return sd,body,''
    if c.returncode not in(0,1) or 'panicked' in c.stderr or 'error: ' not in c.stderr:return sd,None,f'CRASH exit {c.returncode} '+c.stderr[:300]
    return sd,None,re.sub(r'`[^`]*`','`_`',(re.search('error: .*',c.stderr+c.stdout) or [''])[0])
def run(b):
    name,fs=b; f=f'{out}/{name}.kr'
    open(f,'w').write(PRE+''.join(x.replace('NAME',f't{sd}') for sd,x in fs)+'fn main() {\n'+''.join(f'    print("#{sd}"); t{sd}()\n' for sd,_ in fs)+'    print("end")\n}\n')
    e=subprocess.run([K,'emit-c',f],capture_output=True,text=True)
    if e.returncode:return name,'EMIT '+(e.stderr+e.stdout)[:300]
    open(f'{out}/{name}.c','w').write(e.stdout); rs=[]
    for tag,fl in(('asan',['-O1','-g','-fsanitize=address,undefined','-fno-sanitize-recover=undefined']),('o3',['-O3'])):
        c=subprocess.run(['/usr/bin/clang','-std=c11','-fwrapv',*QUIET,*(['-include',os.path.dirname(os.path.abspath(__file__))+'/track.h'] if tag=='asan' else []),*fl,'-o',f'{out}/{name}.{tag}',f'{out}/{name}.c'],capture_output=True,text=True)
        if c.returncode:return name,'CERR '+' | '.join(re.findall('error: .*',c.stderr)[:3])
        try:rs.append(subprocess.run([f'{out}/{name}.{tag}'],capture_output=True,text=True,errors='replace',timeout=15))
        except subprocess.TimeoutExpired:return name,'TIMEOUT '+tag
    a,o=rs; last=(re.findall(r'^#(\d+)$',a.stdout,re.M) or ['?'])[-1]
    if a.returncode: return name,f't{last} exit {a.returncode} '+(re.search('ERROR: .*?(?= on )|runtime error.*|kraken panic.*',a.stderr) or [a.stderr[:200]])[0]
    if 'LEAKED' in a.stderr: return name,a.stderr.strip()[:80]
    if lost(a): return name,lost(a)
    if a.stdout!=o.stdout:return name,'O3 DIFFERS'
    return name,''
from collections import Counter
with cf.ThreadPoolExecutor(JOBS) as ex:
    rs=list(ex.map(chk,range(seed,seed+n)))
    ok=[(s,b) for s,b,_ in rs if b]; print(f'{len(ok)} of {n} accepted')
    for s,_,e in rs:
        if e.startswith('CRASH'): print(s,e)
    for m,c in Counter(e for _,b,e in rs if not b).most_common(12): print(f'  {c:5} {m}')
    for x in ex.map(run,[(f'b{seed}_{i}',ok[i:i+6]) for i in range(0,len(ok),6)]):
        if x[1]:print(*x)
