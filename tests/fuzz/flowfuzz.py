"""Random functions move borrows between parameters of many types. `from` lists are filled in from the compiler's own
messages. main calls the function, ends the life of ONE input, and then reads everything else. If the compiler accepts
that, it must run clean under AddressSanitizer. usage: flowfuzz.py <kraken> <out> <seed> <count>"""
import sys,os,re,random,subprocess,concurrent.futures as cf
from collections import Counter
from ask import QUIET,ends,lost
from jobs import JOBS
K,OUT=map(os.path.abspath,sys.argv[1:3]); SEED,N=int(sys.argv[3]),int(sys.argv[4]); os.makedirs(OUT,exist_ok=True)
TR=os.path.join(os.path.dirname(os.path.abspath(__file__)),'tools','track.h')
def txt(s): return f'str("{s}-long-enough-to-live-on-the-heap")'
# For a value that stays where it is: `&e` or `&*e`. Without that, S gives a `&str` and T a `str`.
W='when %s { S(q) { q } T(q) { q } Z { "z" } }'
# base: (type, constructor(own,tag), has a view, reads, writes through a &mut, prints)
B={
'LS':('[str]',lambda o,g:f'[{txt(g)}, {txt(g+"2")}]',0,['&{p}[0]','&{p}[{p}.len() - 1]'],['{p}.push({x}.copy())'],['print({p}[0])']),
'LV':('[&str]',lambda o,g:f'[&{o}]',1,['{p}[0]','{p}[{p}.len() - 1]'],['{p}.push({x})','{p}[0] = {x}','put({p}, {x})'],['for q in &{p} { print(q) }']),
'N':('N',lambda o,g:f'N(t: {txt(g)}, v: &{o})',1,['&{p}.t','{p}.v','{p}.gett()','{p}.getv()'],['{p}.v = {x}','{p}.t = {x}.copy()','{p}.setv({x})'],['print({p}.t, {p}.v)']),
'E':('E',lambda o,g:f'E.S(&{o})' if len(g)%2 else f'E.T({txt(g)})',1,[W.replace('%s','{p}').replace('{ S','{{ S').replace('{ q }','{{ q }}').replace('{ "z" }','{{ "z" }}').replace('}} }','}} }}'),'{p}.text()'],['*{p} = E.S({x})','{p}.set({x})'],['print({p}.text())']),
'MS':('[str: str]',lambda o,g:f'[str("k"): {txt(g)}]',0,['&{p}["k"]'],['{p}[str("k")] = {x}.copy()'],['print({p}["k"])']),
'MV':('[str: &str]',lambda o,g:f'[str("k"): &{o}]',1,['{p}["k"]'],['{p}[str("k")] = {x}','{p}[str("j")] = {x}'],['print({p}["k"])','if {p}.contains("j") { print({p}["j"]) }']),
'H':('H',lambda o,g:f'H(o: &{o}, p: {txt(g)})',1,['{p}.o else "none"','{p}.p else "none"'],['{p}.o = {x}'],['print({p}.o else "none", {p}.p else "none")']),
'TR':('Tree',lambda o,g:f'Tree(t: {txt(g)}, v: &{o}, kids: [Tree(t: {txt(g+"k")}, v: &{o}, kids: [], next: none)], next: Tree(t: {txt(g+"n")}, v: &{o}, kids: [], next: none))',1,['&{p}.t','{p}.v','&{p}.kids[0].t','{p}.kids[0].v','{p}.lastv()','{p}.lastt()'],['{p}.v = {x}','{p}.kids[0].v = {x}','{p}.setlast({x})'],['print({p}.t, {p}.v, {p}.kids[0].v, {p}.lastv(), {p}.lastt())']),
'LN':('[N]',lambda o,g:f'[N(t: {txt(g)}, v: &{o})]',1,['&{p}[0].t','{p}[0].v','{p}[0].getv()'],['{p}[0].v = {x}','{p}[0].setv({x})','{p}.push(N(t: str("n"), v: {x}))'],['for q in &{p} { print(q.t, q.v) }']),
'A2':('[&str; 2]',lambda o,g:f'[&{o}, &{o}]',1,['{p}[1]'],['{p}[1] = {x}'],['print({p}[0], {p}[1])']),
'CX':('C',None,1,['{p}.src','{p}.out[0]'],['{p}.out.push({x})','{p}.src = {x}','{p}.add({x})','{p}.keep()'],[]),
'S':('str',None,0,['{p}'],[],[]),
}
PRE='''fn id(s: &str) -> &str { return s }
fn first(a: &str, b: &str) -> &str from a { return a }
fn may(s: &str) -> &str? { return s }
fn thr(s: &str) -> &str fails &str { return s }
fn bad(s: &str) -> &str fails &str { fail s }
fn put(o: &mut [&str] from s, s: &str) { o.push(s) }
'''
TY={'N':('struct N {','t: str\nv: &str','fn gett(&self) -> &str from self.t { return &self.t }\nfn getv(&self) -> &str from self.v { return self.v }\nfn setv(&mut self from s, s: &str) { self.v = s }'),
'E':('enum E {','S(&str)\nT(str)\nZ','fn text(&self) -> &str { return when self { S(q) { q } T(q) { q } Z { "z" } } }\nfn set(&mut self from s, s: &str) { *self = E.S(s) }'),
'H':('struct H {','o: &str?\np: str?',''),
'TR':('struct Tree {','t: str\nv: &str\nkids: [Tree]\nnext: Tree?','fn lastv(&self) -> &str { let n = self.next else { return self.v }\nreturn n.lastv() }\nfn lastt(&self) -> &str { let n = self.next else { return &self.t }\nreturn n.lastt() }\nfn setlast(&mut self from s, s: &str) { let n = &mut self.next else { self.v = s\nreturn }\nn.setlast(s) }'),
'CX':('struct C {','src: &str\nout: &mut [&str]','fn add(&mut self from s, s: &str) { self.out.push(s) }\nfn keep(&mut self) { self.out.push(self.src) }')}
# Changing an input's own text in place, and then reading that input too: it must not point into itself.
INNER={'N':['{o}.t = str("new")'],'H':['{o}.p = str("new")'],'LN':['{o}[0].t = str("new")'],'TR':['{o}.t = str("new")','{o}.kids[0].t = str("new")','{o}.next = none'],'E':[]}
del INNER['E']
class P:
    def __init__(s,sd):
        r=s.r=random.Random(sd); s.ps=[]
        for i in range(r.randint(2,4)):
            b=r.choice([k for k in B if k!='S']+['S','CX','LV','N']); m=r.choice(['&','&mut ','&mut ','&mut ','']) if b!='S' else '&'
            if b=='CX' and m=='&': m='&mut '
            s.ps.append((f'p{i}',b,m))
        s.meth=s.ps[0][1] in TY and r.random()<.6
        s.ret=r.choice([None,None,'&str','&str','&str?','N','E','[&str]','fail','both'])
        if s.meth: s.ps[0]=('self',)+s.ps[0][1:]
        s.k=0; s.body=[]
        for _ in range(r.randint(2,5)): s.body+=s.group()
        s.retx=None
        if s.ret: g=s.read(); s.body+=g[0]; s.retx=g[1]
        s.frm={p[0]:[] for p in s.ps}; s.rf=[r.choice(s.ps)[0]] if s.ret and r.random()<.5 else []; s.ef=[]
        s.kill=r.randrange(len(s.ps)); s.how=r.choice(['own','own','obj','scope','inner','inner','inner'])
        if s.how=='inner':
            q=[i for i,(n,b,m) in enumerate(s.ps) if b in INNER and m!='']
            if q: s.kill=r.choice(q)
            else: s.how='own'
    def fresh(s): s.k+=1; return f'x{s.k}'
    def rtxt(s): return {'&str':'return "r"','&str?':'return none','N':'return N(t: str("r"), v: "r")','E':'return E.Z','[&str]':'return []','fail':'return 1','both':'return "r"',None:'return'}[s.ret]
    def read(s):
        r=s.r; n,b,m=r.choice(s.ps); x=s.fresh(); e=r.choice(B[b][3]); L=[f'let mut {x}: &str = {e.format(p=("&*" if m else "&")+n if e[:4]=="when" else n)}']
        for _ in range(r.choice([0,0,1,1,2])):
            y=s.fresh(); k=r.randrange(9)
            if k==0: L.append(f'let mut {y}: &str = id({x})')
            elif k==1: L.append(f'let mut {y}: &str = first({x}, "lit")')
            elif k==2: L.append(f'let mut {y}: &str = may({x}) else "none"')
            elif k==3: L.append(f'let mut {y}: &str = thr({x}) else "none"')
            elif k==4: L+= [f'let {y}l: [&str] = [{x}]',f'let mut {y}: &str = {y}l[0]']
            elif k==5: L+= [f'let {y}e = E.S({x})',f'let mut {y}: &str = '+f'when {y}e {{ S(q) {{ q }} T(_) {{ "t" }} Z {{ "z" }} }}']
            elif k==6: L.append(f'let mut {y}: &str = {x}.trim()')
            elif k==7: L+= [f'let mut {y}: &str = "start"',f'if c == 1 {{ {y} = {x} }}']
            elif k==8: L+= [f'let mut {y}m: [str: &str] = ["a": {x}]',f'let mut {y}: &str = {y}m["a"]']
            x=y
        return L,x
    def group(s):
        r=s.r; outs=[p for p in s.ps if p[2]=='&mut ' or p[1]=='CX']; L=[]
        for _ in range(r.randint(1,2)):
            g,x=s.read(); L+=g
            if outs:
                n,b,m=r.choice(outs); w=r.choice(B[b][4]).format(p=n,x=x)
                if r.random()<.15: L.append(f'let {x}g: &str = bad({x}) else e {{ {r.choice(B[b][4]).format(p=n,x="e")}; {s.rtxt()} }}')
                else: L.append(w)
        k=r.random()
        if k<.12:
            a=s.fresh(); n=r.randint(1,7); vs=[f'{a}v{i}' for i in range(n)]; g,x=s.read(); w=r.choice(B[r.choice(outs)[1]][4]) if 0 else None
            D=[f'let mut {v}: &str = "start"' for v in vs]; mv=[f'{vs[i]} = {vs[i+1]}' for i in range(n-1)]+[f'{vs[-1]} = {x}']
            E=[]
            if outs: o=r.choice(outs); E=[r.choice(B[o[1]][4]).format(p=o[0],x=vs[0])]
            if r.random()<.4 and n>1: return D[:1]+['for i in 0..3 {']+D[1:]+['for j in 0..9 {']+g+mv+['}']+L+['}']+E
            return D+['for i in 0..9 {']+g+mv+(L if r.random()<.5 else [])+['}']+E
        if k<.3: return ['for i in 0..2 {']+L+['}']
        if k<.4: return ['if c == 1 {']+L+['}']
        return L
    def fn(s):
        ps=[]
        for i,(n,b,m) in enumerate(s.ps):
            f=' from '+', '.join(s.frm[n]) if s.frm[n] else ''
            ps.append((m+'self' if n=='self' else f'{n}: {m}{B[b][0]}')+f)
        rt={None:'','fail':' -> int fails &str','both':' -> &str fails &str'}.get(s.ret,f' -> {s.ret}')
        if s.ret in('fail',) and s.ef: rt+=' from '+', '.join(s.ef)
        elif s.ret=='both': rt=' -> &str'+(' from '+', '.join(s.rf) if s.rf else '')+' fails &str'+(' from '+', '.join(s.ef) if s.ef else '')
        elif s.ret and s.rf and s.ret!='fail': rt+=' from '+', '.join(s.rf)
        x=s.retx; e={None:[],'&str':[f'return {x}'],'&str?':[f'return {x}'],'N':[f'return N(t: str("r"), v: {x})'],'E':[f'return E.S({x})'],'[&str]':[f'return [{x}]'],'fail':[f'if c == 1 {{ fail {x} }}','return 1'],'both':[f'if c == 1 {{ fail {x} }}',f'return {x}']}[s.ret]
        return [f'fn f({", ".join(ps+["c: int"])}){rt} {{']+s.body+e+['}']
    def types(s):
        L=[]
        for k,(h,f,m) in TY.items():
            L+=[h]+f.split('\n')+(m.split('\n') if m else [])
            if s.meth and s.ps[0][1]==k: s.at=len(L); L+=s.fn()
            L.append('}')
        if not s.meth: s.at=len(L); L+=s.fn()
        return L+PRE.rstrip().split('\n')
    def mk(s,i,o,tag):
        n,b,m=s.ps[i]
        return None if b=='S' else f'C(src: &{o}, out: &mut cl{i})' if b=='CX' else B[b][1](o,tag)
    def decl(s,i):
        n,b,m=s.ps[i]; L=[f'let mut own{i} = {txt("own%d"%i)}']
        if b=='CX': L+= [f'let mut ow{i} = {txt("ow%d"%i)}',f'let mut cl{i}: [&str] = [&ow{i}]']
        if b!='S': L.append(f'let mut obj{i}: {B[b][0]} = {s.mk(i,f"own{i}","obj%d"%i+"x"*(s.r2>>i&1))}')
        return L
    def main(s,c):
        s.r2=s.r3; k=s.kill; L=['fn main() {','let mut z = '+txt('zzz')]; scope=s.how=='scope'
        for i in range(len(s.ps)):
            if not(scope and i==k): L+=s.decl(i)
        if scope: L+=['{']+s.decl(k)
        a=[f'{m}obj{i}' if b!='S' else f'&own{i}' for i,(n,b,m) in enumerate(s.ps)]
        call=f'obj0.f({", ".join(a[1:]+[str(c)])})' if s.meth else f'f({", ".join(a+[str(c)])})'
        R=[]
        if s.ret is None: L.append(call)
        elif s.ret in('fail','both'): L+= [f'let mut r: &str = "none"',f'let r1 = {call} else e {{ r = e; {"0" if s.ret=="fail" else chr(34)*2} }}'] if 0 else [f'let r = {call} else e {{ KILL; READ; print(e); return }}']; R=['print(r)']
        else: L.append(f'let r = {call}'); R={'&str':['print(r)'],'&str?':['print(r else "none")'],'N':['print(r.t, r.v)'],'E':['print(r.text())'],'[&str]':['for q in &r { print(q) }']}[s.ret]
        n,b,m=s.ps[k]; kill=[]
        if scope: L.append('}'); R=[]
        elif b=='CX' and s.how=='obj': kill=[f'ow{k} = str("new")']
        elif s.how=='inner': kill=[x.format(o=f'obj{k}') for x in INNER[b]]
        elif s.how=='own' or b=='S' or m=='': kill=[f'own{k} = str("new")']
        else: kill=[f'obj{k} = {s.mk(k,"z","new")}']
        rd=[]
        for i,(n,b,m) in enumerate(s.ps):
            if i==k and s.how!='inner': continue
            if b=='CX': rd.append(f'for q in &cl{i} {{ print(q) }}')
            elif b!='S' and m!='': rd+=[t.format(p=f'obj{i}') if '{ print' not in t else t.replace('{p}',f'obj{i}') for t in B[b][5]]
            rd.append(f'print(own{i})')
        if scope: L=[x.replace('KILL; READ','') for x in L]
        L=[x.replace('KILL','; '.join(kill)).replace('READ','; '.join(rd)) for x in L]
        return L+kill+rd+R+['}']
def check(lines,f):
    open(f,'w').write('\n'.join(lines)+'\n'); c=subprocess.run([K,'check',f],capture_output=True,text=True,timeout=20)
    if c.returncode not in(0,1) or 'panicked' in c.stderr: return 'CRASH '+c.stderr[:300]
    # each message with its help, because that says what to write in the signature
    es=[]
    for e in re.split(r'(?m)^error: ',c.stderr)[1:]:
        m,l=re.match(r'(.*)\n\s*--> [^\n]*?:(\d+):\d+',e).groups(); h=re.search(r'(?m)^ *= help: (.*)',e); es.append((m+(' | '+h[1] if h else ''),int(l)))
    return es if es or not c.returncode else 'CRASH refused without an error '+c.stderr[:200]
def names(t): return [x.strip() for x in t.split(' from ')[-1].split(' fails ')[0].split(',')]
def one(sd):
    s=P(sd); s.r3=s.r.randrange(16); s.r2=s.r3; f=f'{OUT}/{sd}.kr'; why=[]
    for _ in range(60):
        T=s.types(); es=check(T+['fn main() {}'],f)
        if isinstance(es,str): return sd,es
        if not es: break
        n0=len(s.fn()); done=False
        for m,l in es:
            q=re.search(r'stores a borrow from `(.*?)` in `(\w+)`.*update the parameter to `(.*)`',m)
            if q: s.frm[q[2]]=names(q[3]); done=True; break
            q=re.search(r'can (return|fail with) a borrow from .*update the signature to `(.*)`',m)
            if q: 
                if q[1]=='return': s.rf=names(q[2])
                else: s.ef=names(q[2])
                done=True; break
            if 'cannot hold a borrow from' in m or 'keeps its own borrows' in m: s.rf=[]; s.ef=[]; done=True; break
        if done: continue
        j=es[0][1]-1-s.at-1
        if 0<=j<len(s.body):
            why.append(es[0][0]); t=s.body[j]
            if t.endswith('{') or t=='}': return sd,'odd '+es[0][0]
            s.body[j]=('let mut '+re.match(r'let (?:mut )?(\w+): &str',t)[1]+': &str = "gone"') if re.match(r'let (?:mut )?(\w+): &str',t) and '"gone"' not in t else 'print(0)'
            if s.body[j]==t: return sd,'stuck '+es[0][0]
        elif j==len(s.body) or j==len(s.body)+1: return sd,'return '+re.sub('`[^`]*`','`_`',es[0][0])
        else: return sd,'elsewhere '+es[0][0]+' :: '+T[es[0][1]-1][:120]
    else: return sd,'not finished'
    res='refused'
    for c in(1,0):
        L=T+s.main(c); es=check(L,f)
        if isinstance(es,str): return sd,es
        if es:
            bad=[e for e in es if not re.search('while it is|more than once in the same call|shorter|outlives|may store|into `.*` itself|too many variables',e[0])]
            if bad: return sd,'main: '+bad[0][0]+' :: '+L[bad[0][1]-1][:100]
            continue
        t=open(f).read(); open(f,'w').write(ends(t)); e=subprocess.run([K,'emit-c',f],capture_output=True,text=True); open(f,'w').write(t)
        if e.returncode: return sd,'CRASH emit-c '+e.stderr[-300:]
        b=f'{OUT}/{sd}'; open(b+'.c','w').write(e.stdout)
        cc=subprocess.run(['/usr/bin/clang','-std=c11','-include',TR,*QUIET,'-fwrapv','-O0','-fsanitize=address,undefined','-o',b,b+'.c','-lm'],capture_output=True,text=True)
        if cc.returncode: return sd,'C ERROR '+cc.stderr[:300]
        x=subprocess.run([b],capture_output=True,text=True,timeout=10,errors='replace',env={**os.environ,'ASAN_OPTIONS':'detect_leaks=0:symbolize=0'}); os.remove(b); os.remove(b+'.c')
        if 'Sanitizer' in x.stderr or 'runtime error' in x.stderr or 'LEAKED' in x.stderr: return sd,'MEMORY BUG '+(re.search('Sanitizer: [^\n]*|runtime error[^\n]*|LEAKED[^\n]*',x.stderr)[0])[:120]
        if lost(x): return sd,lost(x)
        res='ran clean' if not x.returncode else 'panic '+x.stderr[:80]
        if res!='ran clean': return sd,res
    if res in('refused','ran clean'): os.remove(f)
    return sd,res
def safe(sd):
    try: return one(sd)
    except Exception as e: return sd,f'TOOL {type(e).__name__} {e}'
if __name__=='__main__':
    with cf.ThreadPoolExecutor(JOBS) as ex: rs=list(ex.map(safe,range(SEED,SEED+N)))
    c=Counter(x for _,x in rs); print(sum(v for k,v in c.items() if k=='ran clean'),'ran clean,',c['refused'],'refused,',len(rs),'in all')
    seen=Counter()
    for sd,x in rs:
        if x in('ran clean','refused'): continue
        k=re.sub(r'\d+','#',x[:40]); seen[k]+=1
        if seen[k]<=2 or 'BUG' in x: print(sd,x[:260])
    print({k:v for k,v in seen.items()})
