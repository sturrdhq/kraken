"""Random functions with loops over maps, text and types with a `next`. Every one that the compiler accepts runs with
memory checks. Usage: iterfuzz.py <kraken> <out> <seed> <count>, with 40 functions for each of `count`."""
import random,subprocess,sys,os,re,concurrent.futures as cf
from ask import QUIET,ask,lost,run
from jobs import JOBS
K,D,SEED,N=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
HEAD='''struct Words {
    text: &str
    pos: usize

    fn next(&mut self) -> &str? from self.text {
        if self.pos + 5 > self.text.len() { return none }
        self.pos += 5
        return self.text[self.pos - 5..self.pos]
    }
}

struct Lines {
    buf: str
    n: int

    fn next(&mut self) -> &str? {
        if self.n > 2 { return none }
        self.n += 1
        self.buf = f"{self.buf} and one more line {self.n}"
        return &self.buf
    }
}

struct Closer {
    out: &mut [&str]
    text: &str
    n: int

    auto fn close(self) { self.out.push(self.text) }

    fn next(&mut self) -> &str? from self.text {
        if self.n > 2 { return none }
        self.n += 1
        return self.text
    }
}

fn same(a: &str) -> &str { return a }

fn both(a: &str, b: &mut [&str] from a) { b.push(a) }

fn edit(a: &str, b: &mut str) { *b = f"{a} edited to a longer text" }

fn show(xs: &[&str]) { for x in xs { print(x) } }

'''
class G:
    def __init__(s,r): s.r=r; s.n=0
    def view(s,vs):
        o=['"literal"','&t1','&t2','last']+[v for v in vs]*3
        e=s.r.choice(o)
        k=s.r.random()
        if k<.1: return f'same({e})'
        if k<.15 and e in vs: return f'{e}[0..{e}.len() / 2]'   # the text can be empty
        return e
    def name(s,p): s.n+=1; return f'{p}{s.n}'
    def block(s,d,vs,lists,strs,loop):
        out=[]; vs=list(vs)
        for _ in range(s.r.randint(1,3 if d else 5)):
            out+=s.stmt(d,vs,lists,strs,loop)
        return out
    def stmt(s,d,vs,lists,strs,loop):
        r=s.r; k=r.random(); I='    '
        if k<.42 and d<3:
            c=r.randrange(15); a,b=s.name('k'),s.name('v')
            nl,ns,nv=list(lists),list(strs),list(vs)
            if c==0: h=f'for {a} in {r.choice(["m","&m"])}'; nv.append(a)
            elif c==1: h=f'for {a}, {b} in {r.choice(["ml","&ml"])}'; nv+=[a,b]
            elif c==2: h=f'for {a}, {b} in &mut ml'; nv.append(a); ns.append('*'+b)
            elif c==3: h=f'for {a}, {b} in &mut mv'; nv.append(a); nl.append(b)
            elif c==4: h=f'for {a}, {b} in {r.choice(["mt","&mt"])}'; nv+=[a,b]
            elif c==5: h=f'for {a}, {b} in &mut mt'; nv.append(a); ns.append('V'+b)
            elif c==6: h=f'for {a} in Words(text: {s.view(vs)}, pos: 0)'; nv.append(a)
            elif c==7: h=f'for {a} in &mut words'; nv.append(a)
            elif c==8: h=f'for {a} in {r.choice(["words","rw"])}'; nv.append(a)
            elif c==9: h=f'for {a} in &mut lines'; nv.append(a)
            elif c==10: h=f'for {a} in Lines(buf: str("start of the text"), n: 0)'; nv.append(a)
            elif c==11: h=f'for {a} in {s.view(vs)}'
            elif c==12: h=f'for {a}, {b} in {r.choice(["mv","&mv"])}'; nv.append(a)
            elif c==13: h=f'for {a} in {r.choice(["all","&all"])}'; nv.append(a)
            else: h=f'for {a} in Closer(out: &mut {r.choice(["all","other"])}, text: {s.view(vs)}, n: 0)'; nv.append(a)
            return [h+' {']+[I+l for l in s.block(d+1,nv,nl,ns,True)]+['}']
        if k<.50: return [f'last = {s.view(vs)}']
        if k<.60: return [f'{r.choice(lists)}.push({s.view(vs)})']
        if k<.66:
            t=r.choice(strs)
            return [f'*{t[1:]} = {s.view(vs)}'] if t[0]=='V' else [f'{t} = f"changed to something longer {{{r.randint(0,9)}}}"']
        if k<.70: return [r.choice([f'm[f"another long key {{{r.randint(0,9)}}}"] = {r.randint(0,9)}','m.remove("the first long key")','ml.remove("the first long key")',f'ml[f"new long key {{{r.randint(0,9)}}}"] = str("new long value text")','mv.remove("the first long key")',f'mt[{s.view(vs)}] = {s.view(vs)}',f'mt.remove({s.view(vs)})'])]
        if k<.75: return [f'both({s.view(vs)}, {r.choice([x if x!="all" and x!="other" else "&mut "+x for x in lists])})']
        if k<.79:
            t=[x for x in strs if x[0]!='V']; t=r.choice(t); t=t[1:] if t[0]=='*' else '&mut '+t
            return [f'edit({s.view(vs)}, {t})']
        if k<.85: return ['print(last)']
        if k<.88: return ['show(&all)']
        if k<.91 and loop: return ['if last.len() > 6 { '+r.choice(['break','continue'])+' }']
        if k<.93: return ['if last.len() > 9 { return }']
        if k<.95: return [f'let {s.name("moved")} = {r.choice(["m","ml","mv","mt","all","words","lines","t1","t2"])}']
        if vs: return [f'print({r.choice(vs)})']
        return ['print(last)']
    def fn(s,name):
        b=['let mut t1 = f"first text {1} on the heap"','let mut t2 = f"second text {2} on the heap"',
        'let mut m = [f"the first long key": 1, f"the second long key {2}": 2]','let mut ml = [str("the first long key"): str("the first long value")]',
        'let mut mv: [str: [&str]] = [:]','mv[str("the first long key")] = []','let mut mt: [&str: &str] = ["the key": "the value"]',
        'let mut last: &str = ""','let mut all: [&str] = []','let mut other: [&str] = []','let mut words = Words(text: '+s.r.choice(['&t1','&t2','"some words in here"'])+', pos: 0)','let mut lines = Lines(buf: str("start"), n: 0)']
        if s.r.random()<.4: b.append('let rw = &mut words')
        body=s.block(0,[],['all','other'],['t1','t2'],False)
        tail=['print(last)','show(&all)','for k, v in &mt { print(k, v) }','for _, v in &mv { show(v) }','show(&other)']
        s.r.shuffle(tail)
        return f'fn {name}() {{\n'+''.join('    '+l+'\n' for l in b+body+tail)+'}\n'
def batch(seed):
    r=random.Random(seed); ok=[]; msgs={}
    for i in range(40):
        f=G(r).fn(f't{i}'); p=f'{D}{seed}_{i}.kr'; open(p,'w').write(HEAD+f+'\nfn main() { t%d() }\n'%i)
        q,wrong=ask(K,'check',p)
        if wrong: return seed,0,wrong,msgs
        if q.returncode==0: ok.append((i,f))
        else:
            for l in q.stderr.split('\n'):
                if l.startswith('error: '): l=re.sub(r'`[^`]*`','_',l); msgs[l]=msgs.get(l,0)+1
        os.remove(p)
    if not ok: return seed,0,'',msgs
    p=f'{D}b{seed}'; open(p+'.kr','w').write(HEAD+'\n'.join(f for _,f in ok)+'\nfn main() {\n'+''.join(f'    t{i}()\n' for i,_ in ok)+'    print("end")\n}\n')
    q,wrong=ask(K,'emit-c',p+'.kr')
    if wrong: return seed,len(ok),wrong,msgs
    if q.returncode: return seed,len(ok),'EMIT '+q.stderr[:500],msgs
    open(p+'.c','w').write(q.stdout)
    c=subprocess.run(['clang','-std=c11','-fwrapv',*QUIET,'-O0','-fsanitize=address,undefined','-fno-sanitize-recover=all',p+'.c','-o',p,'-lm'],capture_output=True,text=True)
    if c.returncode: return seed,len(ok),'CLANG '+c.stderr[:500],msgs
    q,wrong=run(p)
    if wrong: return seed,len(ok),wrong,msgs
    bad=''
    if q.returncode or lost(q): bad=f'RUN {q.returncode} '+(lost(q) or q.stderr[:700])
    else:
        for e in('','.c','.kr'): os.remove(p+e)
    return seed,len(ok),bad,msgs
acc=0; allm={}; bads=[]
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,k,b,m in ex.map(batch,range(SEED,SEED+N)):
        acc+=k
        for x,y in m.items(): allm[x]=allm.get(x,0)+y
        if b: bads.append((sd,b))
for sd,b in bads[:5]: print(sd,b)
if '-v' in sys.argv:
    for x,y in sorted(allm.items(),key=lambda t:-t[1])[:22]: print(y,x[:170])
print(acc,'of',N*40,'functions accepted;',len(bads),'programs with a problem')
