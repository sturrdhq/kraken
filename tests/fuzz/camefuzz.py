"""Values whose parts come from different calls, and meet in branches, loops and lists. They are replaced through pointers and by
other functions, and then given to a function that stores one of their pointers behind another. The data changes afterwards. What
the compiler accepts runs with memory checks. This tests what the compiler remembers about the type a pointer came in.
Usage: camefuzz.py <kraken> <out> <seed> <count> [-v], with 60 functions for each of `count`."""
import collections,concurrent.futures as cf,os,random,re,subprocess,sys
from ask import QUIET,ask,lost,run
from jobs import JOBS
LEAF={'L':'&mut [&str]','T':'&str','X':'&mut str','N':'&mut int','W':'&mut W','S':'&mut S'}
HEAD='''struct S { n: int, m: int }
struct W { l0: [&str], t0: str, n0: int }
struct H { l0: [&str], l1: [&str], l2: [&str], t0: str, t1: str, t2: str, n0: int, n1: int, n2: int, w0: W, w1: W, s0: S, s1: S }
fn id[T](x: T) -> T { return x }
fn long(n: int) -> str { return f"text number {n} that is long enough for the heap" }
fn w_of(n: int) -> W { return W(l0: [], t0: long(n), n0: 0) }
fn h_of(n: int) -> H { return H(l0: [], l1: [], l2: [], t0: long(n), t1: long(n), t2: long(n), n0: 0, n1: 0, n2: 0, w0: w_of(n), w1: w_of(n), s0: S(n: 0, m: 0), s1: S(n: 0, m: 0)) }
fn s(x: &str) { if x.len() > 0 { print(x[0..1]) } print(x) }
fn all(l: &[&str]) { for x in l { s(x) } }
fn show(h: &H) { all(&h.l0)
all(&h.l1)
all(&h.l2)
all(&h.w0.l0)
all(&h.w1.l0) }
fn change(h: &mut H) { h.t0 = long(20)
h.t1 = long(21)
h.t2 = long(22)
h.w0.t0 = long(23)
h.w1.t0 = long(24) }
fn yes() -> bool { return 1 > 0 }
fn no() -> bool { return 0 > 1 }
'''
class Prog:
    """Its types: P0, P1.. and Q have pointers in them. An E has one of these, and an O can have each of them. KE and KO are an E or an
    O next to a list that is somewhere else. Its helpers: `mk` makes a value from an H, `set` puts one in an E or O, and `st` stores."""
    def __init__(g,r):
        g.r=r; g.units=[]; g.n=0; g.types={}   # a type: ('s', [(field, type)]) or ('e', [(case, type)]); a helper: (name, text, type)
        for i in range(r.randint(2,4)):
            # The first one never has a list. The second one always has a list, and a text that could be stored there.
            ls=['T',r.choice('NNNS')]+[r.choice('TNXN')]*r.randint(0,1) if i==0 else ['T','L']+[r.choice('LTNX')]*r.randint(0,1) if i==1 else ['T',r.choice('LLNXW')]
            r.shuffle(ls); g.types[f'P{i}']=('s',[('abcd'[j],t) for j,t in enumerate(ls)])
        if r.random()<.6: g.types['Q']=('s',[('p','P0'),('z',r.choice('TN'))])
        ps=list(g.types); r.shuffle(ps); own=ps[:]
        g.types['E']=('e',[(f'C{i}',t) for i,t in enumerate(ps)]); g.types['O']=('s',[('uvwxy'[i],('q',t)) for i,t in enumerate(ps)])
        for k,t in(('KE','E'),('KO','O')): g.types[k]=('s',[('far','L'),('e',r.choice([t,('q',t),('o',t)]))])
        for t in own: g.makers(t); g.stores(t)
        for t in('E','O','KE','KO'):
            for _ in range(3): g.stores(t)
        for t in 'EO':
            for f,u in g.types[t][1]:
                x=f'{r.choice(g.having("mk",u if t=="E" else u[1]))[0]}(h)'; n=f'set_{f}_{t}'
                g.units.append((n,f'fn {n}(x: &mut {t} from h, h: &mut H) {{ '+(f'*x = E.{f}({x})' if t=='E' else f'x.{f} = {x}')+' }\n',t))
    def new(g,p='v'): g.n+=1; return f'{p}{g.n}'
    def having(g,start,t): return [u for u in g.units if u[0].startswith(start) and u[2]==t]
    def name(g,t): return LEAF.get(t,t) if isinstance(t,str) else f'({g.name(t[1])})?' if t[0]=='q' else f'[{g.name(t[1])}]'
    def heads(g): return ''.join(f'{"struct" if k=="s" else "enum"} {n} {{ '+', '.join(f'{f}: {g.name(t)}' if k=='s' else f'{f}(x: {g.name(t)})' for f,t in fs)+' }\n' for n,(k,fs) in g.types.items())
    def place(g,t,used):
        """A pointer of type `t` to a part of `h` that isn't in use yet."""
        free=lambda names: [x for x in names if not any(x.startswith(u) or u.startswith(x) for u in used)]
        if t=='T': q=[x for x in('t0','t1','t2','w0.t0','w1.t0') if x not in used]; x=g.r.choice(q); used.add(x); return f'&h.{x}'
        q=free({'L':('l0','l1','l2','w0.l0','w1.l0'),'X':('t0','t1','t2','w0.t0','w1.t0'),'N':('n0','n1','n2','s0.n','s1.m'),'W':('w0','w1'),'S':('s0','s1')}[t])
        x=g.r.choice(q); used.add(x); return f'&mut h.{x}'
    def makers(g,t):
        """Functions that make a `t`. Some say which parts of `h` it borrows."""
        for j in range(3):
            used=set(); make=lambda t: g.place(t,used) if t in LEAF else f'{t}('+', '.join(f'{f}: {make(u)}' for f,u in g.types[t][1])+')'; x=make(t)
            at=sorted(set(re.findall(r'&(?:mut )?(h\.[a-z0-9.]+)',x))); src=' from '+', '.join(at) if g.r.random()<.7 else ''
            g.units.append((f'mk{j}_{t}',f'fn mk{j}_{t}(h: &mut H) -> {t}{src} {{ return {x} }}\n',t))
    def ways(g,t,want):
        """Every way to a pointer `want` in a value: a list of steps."""
        if t in LEAF: return [[('leaf',t)]] if t==want or t=='W' and want in 'LT' else []
        if t[0] in 'qo': return [[(t[0],)]+w for w in g.ways(t[1],want)]
        k,fs=g.types[t]; return [[('f' if k=='s' else 'case',f)]+w for f,u in fs for w in g.ways(u,want)]
    def stores(g,t):
        """A function that takes a `t` apart, and stores a text from it in a list from it."""
        r=g.r; ls=g.ways(t,'L'); ts=g.ways(t,'T'); xs=[w for w in g.ways(t,'X') if w[-1][1]=='X']
        if not ls: return
        l=r.choice(ls); w=r.choice(xs if xs and r.random()<.1 else ts); val=r.random()<.8; out=['let mut x = v'] if val else []; end=''; held={():'x' if val else 'v'}
        for way in(l,w):
            for i,step in enumerate(way):
                key=tuple(way[:i+1]); e=held[key[:-1]]; x=g.new('x')
                if key in held: continue
                if step[0]=='f': x=f'{e}.{step[1]}'
                elif step[0]=='leaf': x=e
                elif step[0]=='case': out.append(f'when &mut {e} {{ {step[1]}({x}) {{'); end=' }\n_ { } }'+end; x=f'(*{x})'
                else: out.append(f'let mut {x} = {e}.{"take" if step[0]=="q" else "pop"}() else {{ return }}')
                held[key]=x
        a,b=held[tuple(l)],held[tuple(w)]; b={'T':b,'X':f'&*{b}','W':f'&{b}.t0'}[w[-1][1]]
        out.append(f'{a}{".l0" if l[-1][1]=="W" else ""}.push({b})'); n=g.new('st'); T=g.name(t)
        g.units.append((n,f'fn {n}(v: {T if val else "&mut "+T}) {{ '+'\n'.join(out)+end+' }\n',(t,'val' if val else 'mut')))
    def case(g,i):
        """A function that makes a value in some way, gives it to a function that stores, and then changes the data. Also says which
        helpers it uses."""
        r=g.r; g.n=0; uses=set(); t=r.choice('EEO'); parts=g.types[t][1]; form=r.choice(['h','p','list','map','param'])
        pre={'list':['let mut xs = [h_of(1)]'],'map':['let mut xs: [int: H] = [:]','xs[0] = h_of(1)'],'param':[]}.get(form,['let mut h = h_of(1)']); whole={'list':'xs[0]','map':'xs[0]'}.get(form,'h')
        body=[f'let p = &mut {whole}'] if form in('p','list','map') else []; ref='&mut h' if form=='h' else '&mut *h' if form=='param' else '&mut *p'
        def part(u,h): x=r.choice(g.having('mk',u))[0]; uses.add(x); return f'{x}({h})' if r.random()<.9 else f'id({x}({h}))'
        safe=[x for x in parts if not g.ways(x[1],'L')]; risky=[x for x in parts if x not in safe]
        def value(first=False,h=ref):
            f,u=r.choice((safe if first else risky) if r.random()<.7 else parts)
            return f'E.{f}({part(u,h)})' if t=='E' else 'O('+', '.join(f'{n}: {part(u[1],h) if n==f else "none"}' for n,_ in parts)+')'
        def put():
            """Another value in `a`, or in one part of it."""
            c=r.random(); w=g.new('w'); h=ref if r.random()<.3 else '&mut g'   # what is still in `a` may use `h`, so most of these take another H
            if c<.12: x=r.choice(g.having('set',t))[0]; uses.add(x); return f'{x}(&mut a, {h})'
            if c<.2: return f'let {w} = &mut a\n*{w} = {value(h=h)}'
            if c<.28: return f'replace(&mut a, {value(h=h)})'
            if c<.33: return f'let {w} = &mut a\nlet {w}o = replace({w}, {value(h=h)})'
            if t=='O' and c<.5: f,u=r.choice(parts); return f'let {w} = replace(&mut a.{f}, {part(u[1],h)})'
            if t=='O' and c<.7: f,u=r.choice(parts); return f'a.{f} = {part(u[1],ref)}'
            return f'let mut {w} = [{value()}]\na = {w}.pop() else {{ return }}' if c>.92 else f'a = {value()}'
        body.append(f'let mut a: {t} = '+(f'{r.choice(["yes","no"])}() ? {value(True)} : {value()}' if r.random()<.35 else value(True))); v='a'
        for _ in range(r.choice([0,1,1,2])):
            c=r.randrange(8); q=r.choice(['yes()','yes()','no()'])
            if c==0: body.append(put())
            elif c==1: body.append(f'if {q} {{ {put()} }}')
            elif c==2: body.append(f'if {q} {{ {put()} }} else {{ {put()} }}')
            elif c==3: body.append(f'for i in 0..3 {{ if i == {r.randrange(3)} {{ {put()} }} }}')
            elif c==4: body.append(f'a = {q} ? {value()} : {value()}')
            elif c==5: body.append(f'for i in 0..3 {{ if i == 1 {{ {put()}\nbreak }}\n{put()} }}')
            elif c==6: n=g.new('n'); body+=[f'let mut {n} = 0',f'while {n} < 2 {{ {n} += 1\n{put()} }}']
            else: n=g.new('o'); body.append(f'let mut {n} = replace(&mut a, {value(h=r.choice([ref,"&mut g","&mut g"]))})'); v=r.choice(['a',n])
        # The value moves through something else.
        c=r.randrange(12); b=g.new('b')
        move={0:[f'let mut l = [{v}]',f'let mut {b} = l.pop() else {{ return }}'],1:[f'let mut l: {t}? = {v}',f'let mut {b} = l.take() else {{ return }}'],2:[f'let mut l: [int: {t}] = [:]',f'l[0] = {v}',f'let mut {b} = l.remove(0) else {{ return }}'],
            3:[f'let mut {b} = id({v})'],4:[f'let mut l: [{t}] = []',f'l.insert(0, {v})',f'let mut {b} = l.remove(0) else {{ return }}'],5:[f'let mut l: [{t}] = []',f'l.append([{v}])','l.reverse()',f'let mut {b} = l.pop() else {{ return }}'],
            6:[f'let mut l = [{v}]','l.clear()',f'l.push({value(h=r.choice([ref,"&mut g"]))})',f'let mut {b} = l.pop() else {{ return }}']}.get(c)
        if move: body+=move; v=b
        k='K'+t; far=[u for u in g.units if u[2] in((k,'val'),(k,'mut'))]; near=[u for u in g.units if u[2] in((t,'val'),(t,'mut'))]
        if far and (not near or r.random()<.5): u=g.types[k][1][1][1]; body.append(f'let mut k = {k}(far: &mut out, e: {f"[{v}]" if u[0]=="o" else v})'); v='k'; st=r.choice(far)
        elif near: st=r.choice(near)
        else: return None
        uses.add(st[0]); body.append(f'{st[0]}({v if st[2][1]=="val" else "&mut "+v})')
        ch=[f'change({"h" if form=="param" else "&mut "+whole})'] if r.random()<.5 else [f'{whole}.{x} = long(9)' for x in('t0','t1','t2','w0.t0','w1.t0')]
        code='\n'.join(pre+['let mut g = h_of(3)','let mut out: [&str] = []','if yes() {']+body+['}']+ch+['change(&mut g)','show(&g)',f'show({"h" if form=="param" else "&"+whole})'])
        if form!='param': return str(i),f'fn go{i}() {{\n{code}\n}}\n',uses
        return str(i),f'fn in{i}(h: &mut H) {{\n{code}\n}}\nfn go{i}() {{\nlet mut h = h_of(1)\nin{i}(&mut h)\nchange(&mut h)\nshow(&h)\n}}\n',uses
def main(ids): return 'fn main() {\n'+''.join(f'print("@{i}")\ngo{i}()\n' for i in ids)+'print("end")\n}\n'

def one(seed):
    """Gives how many functions could be tried, how many were accepted, what is wrong, and the reasons for the refusals."""
    g=Prog(random.Random(seed)); cases=[c for c in(g.case(i) for i in range(60)) if c]; units=g.units; b=f'{D}{seed}'; why=collections.Counter(); bads=[]; tried=len(cases); head=HEAD+g.heads()
    def write(units,cases,f):
        src=head; at=[]
        for kind,xs in(('helper',units),('case',cases)):
            for x in xs: at.append((src.count('\n')+1,kind,x[0])); src+=x[1]
        at.append((src.count('\n')+1,'main','')); open(f,'w').write(src+main([c[0] for c in cases])); return at
    # The compiler can refuse a helper, for example when a function would store something in its own parameter. Those go first.
    while True:
        at=write(units,cases,b+'.kr'); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong: return seed,0,0,[wrong],why
        if q.returncode==0: break
        drop=set()
        for m,l in re.findall(r'^error: (.*)\n\s+--> .*?:(\d+):\d+',q.stderr,flags=re.M):
            x=next(((k,n) for a,k,n in reversed(at) if a<=int(l)),('fixed',''))
            if x[0] in('fixed','main'): return seed,0,0,[f'REFUSED IN THE FIXED PART {b}.kr:{l} {m}'],why
            if x not in drop: why[x[0]+': '+re.sub(r'`[^`]*`','_',m)[:120]]+=1
            drop.add(x)
        if not drop: return seed,0,0,['CAN NOT PLACE '+q.stderr[:300]],why
        gone={n for k,n in drop if k=='helper'}; gone|={u[0] for u in units if any(n+'(h)' in u[1] for n in gone)}
        units=[u for u in units if u[0] not in gone]; n=len(cases); cases=[c for c in cases if not c[2]&gone]; tried-=n-len(cases); cases=[c for c in cases if('case',c[0]) not in drop]
    while cases and len(bads)<6:
        open(b+'.c','w').write(q.stdout); c=subprocess.run(['clang','-std=c11','-fwrapv',*QUIET,'-O1','-fsanitize=address,undefined','-fno-sanitize-recover=all',b+'.c','-o',b,'-lm'],capture_output=True,text=True)
        if c.returncode: return seed,0,0,['CLANG '+c.stderr[:400]],why
        x,wrong=run(b)
        if wrong: return seed,0,0,[wrong],why
        if lost(x): return seed,0,0,bads+[f'RUN {b}.kr '+lost(x)],why
        if x.returncode==0: break
        at=re.findall(r'^@(\d+)$',x.stdout,flags=re.M)
        if not at: return seed,0,0,bads+[f'RUN ended with {x.returncode} before the first function: {b}.kr {x.stderr[:200]}'],why
        k=at[-1]; c=next(c for c in cases if c[0]==k); f=f'{b}_bad{k}.kr'; write([u for u in units if u[0] in c[2] or u[0][:2]=='mk'],[c],f)
        bads.append(f'MEMORY {f} '+' '.join(re.findall(r'(?:ERROR: |runtime error: |kraken panic: ).*',x.stderr))[:120])
        cases=[c for c in cases if c[0]!=k]; write(units,cases,b+'.kr'); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong or q.returncode: return seed,0,0,bads+[wrong or 'EMIT '+q.stderr[:300]],why
    for e in('.kr','.c',''):
        if os.path.exists(b+e): os.remove(b+e)
    return seed,tried,len(cases),bads,why

K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
ran=tried=bad=0; why=collections.Counter()
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,t,n,bads,w in ex.map(one,range(SEED,SEED+COUNT)):
        tried+=t; ran+=n; bad+=bool(bads); why+=w
        for x in bads[:3]: print(sd,x)
if '-v' in sys.argv:
    for m,n in why.most_common(30): print(n,m)
print(f'{ran} of {tried} functions accepted; {bad} programs with a problem')
