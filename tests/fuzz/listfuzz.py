"""Random calls of the methods that change a list, `replace`, `map.next_key`, and loops whose items are kept. The items have
random types, and some close by themselves. A model in Python says what each program has to print. The programs run with
memory checks, and nothing may be left in memory at the end.
Usage: listfuzz.py <kraken> <out> <seed> <count>, with 12 functions for each of `count`."""
import concurrent.futures as cf,os,random,subprocess,sys
from ask import ask,run, QUIET
from jobs import JOBS
K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True); N=12
TRACK=os.path.join(os.path.dirname(os.path.abspath(__file__)),'tools','track.h')
FLAGS=['clang','-std=c11','-fwrapv',*QUIET,'-include','stdlib.h','-include',TRACK,'-O1','-fsanitize=address,undefined','-fno-sanitize-recover=all']

class Types:
    """Random types, with functions that show and change a value. A value in Python is a number, a text, None, or a list that
    starts with what it is: ['list',..], ['arr',..], ['rec',..], ['log', number, text], ['case', name, value]."""
    def __init__(t,r):
        t.r=r; t.defs=[]; t.fns={}; t.kinds={}; t.recs=[]
        for i in range(r.randint(2,4)):
            n=f'R{i}'; c=r.random()
            if c<.35: t.kinds[n]=('log',); t.defs.append(f'struct {n} {{ n: int, s: str\n    auto fn close(self) {{ print("close", self.n, self.s) }} }}')
            elif c<.7:
                fs=[(f'f{j}',t.ty(1)) for j in range(r.randint(1,3))]; t.kinds[n]=('rec',fs); t.defs.append(f'struct {n} {{ '+', '.join(f'{f}: {t.name(u)}' for f,u in fs)+' }')
            elif c<.9:
                cs=[(f'C{j}',t.ty(1) if r.random()<.8 else None) for j in range(r.randint(2,3))]; t.kinds[n]=('enum',cs)
                t.defs.append(f'enum {n} {{ '+', '.join(f'{c}(x: {t.name(u)})' if u else c for c,u in cs)+' }')
            else: t.kinds[n]=('node',); t.defs.append(f'struct {n} {{ s: str, next: {n}?, kids: [{n}] }}')
            t.recs.append(n)
    def ty(t,d=0):
        c=t.r.random()
        if c<.18: return 'int'
        if c<.45: return 'str'
        if c<.72 and t.recs: return t.r.choice(t.recs)
        if d>2: return 'str'
        u=t.ty(d+1); return ('list',u) if c<.84 or c<.94 and u[0]=='opt' else ('opt',u) if c<.94 else ('arr',u)
    def name(t,u):
        if isinstance(u,str): return u
        x=t.name(u[1]); return f'[{x}]' if u[0]=='list' else f'({x})?' if u[0]=='opt' else f'[{x}; 2]'
    def ref(t,u,mut=''): return f'&{mut}({t.name(u)})' if u[0]=='opt' else f'&{mut}{t.name(u)}'
    def given(t,u,y):
        """`y` as a pointer. Numbers, and arrays and optionals of numbers, are copied by a loop, a `when` or an `else` over a `&`."""
        while u[0] in('opt','arr'): u=u[1]
        return '&'+y if u=='int' else y
    def closes(t,u):
        """True if a value of this type can have something to close."""
        if not isinstance(u,str): return t.closes(u[1])
        k=t.kinds.get(u); return bool(k) and (k[0]=='log' or k[0] in('rec','enum') and any(v and t.closes(v) for _,v in k[1]))
    def value(t,u,d=0):
        """A random value: the Kraken text, and what it is in Python."""
        r=t.r
        if u=='int': n=r.randint(-9,99); return str(n),n
        if u=='str': s=r.choice(['','a','bc','some longer text for the heap'])+str(r.randint(0,99)); return r.choice([f'str("{s}")',f'f"{s}"']),s
        if u[0]=='list': xs=[t.value(u[1],d+1) for _ in range(r.randint(0,2))]; return f'[{", ".join(x for x,_ in xs)}]',['list']+[v for _,v in xs]
        if u[0]=='arr': xs=[t.value(u[1],d+1) for _ in range(2)]; return f'[{", ".join(x for x,_ in xs)}]',['arr']+[v for _,v in xs]
        if u[0]=='opt':
            if r.random()<.3: return 'none',None
            return t.value(u[1],d+1)
        k=t.kinds[u]
        if k[0]=='log': n=r.randint(0,999); s=f'L{n}'; return f'{u}(n: {n}, s: str("{s}"))',['log',n,s]
        if k[0]=='rec': xs=[(f,t.value(v,d+1)) for f,v in k[1]]; return f'{u}('+', '.join(f'{f}: {x[0]}' for f,x in xs)+')',['rec']+[x[1] for _,x in xs]
        if k[0]=='enum':
            c,v=r.choice(k[1])
            if v is None: return f'{u}.{c}',['case',c,None]
            x=t.value(v,d+1); return f'{u}.{c}({x[0]})',['case',c,x[1]]
        s=f'n{r.randint(0,99)}'; nx=t.value(u,d+1) if d<3 and r.random()<.4 else ('none',None); ks=[t.value(u,d+2) for _ in range(r.randint(0,2))] if d<2 else []
        return f'{u}(s: str("{s}"), next: {nx[0]}, kids: [{", ".join(x for x,_ in ks)}])',['node',s,nx[1],['list']+[v for _,v in ks]]
    def fn(t,what,u):
        """The name of the function that shows (`sh`) or changes (`mu`) a value of type `u`. It is written when it is first used."""
        key=(what,u)
        if key in t.fns: return t.fns[key][0]
        n=f'{what}{len(t.fns)}'; t.fns[key]=[n,'']; T=t.name(u); sub=lambda v: t.fn(what,v); k=t.kinds.get(u) if isinstance(u,str) else None
        if what=='sh':
            if u=='int': b='return f"{*x}"'
            elif u=='str': b='return f"<{x}>"'
            elif u[0] in('list','arr'): b=f'let mut o = str("[")\nfor y in x {{ o.push_str(&{sub(u[1])}({t.given(u[1],"y")}))\no.push_str(",") }}\no.push_str("]")\nreturn o'
            elif u[0]=='opt': b=f'if x.is_none() {{ return str("none") }}\nlet y = *x else {{ return str("") }}\nreturn {sub(u[1])}({t.given(u[1],"y")})'
            elif k[0]=='log': b='return f"L({x.n} {x.s})"'
            elif k[0]=='rec': b='return "('+' '.join(f'{{{sub(v)}(&x.{f})}}' for f,v in k[1])+')"'; b=b.replace('return "','return f"')
            elif k[0]=='enum': b='when x { '+'\n'.join(f'{c}(y) {{ return f"{c} {{{sub(v)}({t.given(v,"y")})}}" }}' if v else f'{c} {{ return str("{c}") }}' for c,v in k[1])+' }'
            else: b=f'let mut o = f"{{x.s}}/"\nif !x.next.is_none() {{ let y = x.next else {{ return o }}\no.push_str(&{n}(y)) }}\nfor y in &x.kids {{ o.push_str(&{n}(y)) }}\no.push_str(";")\nreturn o'
            t.fns[key][1]=f'fn {n}(x: {t.ref(u)}) -> str {{ {b} }}'
        else:
            if u=='int': b='*x += 1'
            elif u=='str': b='x.push_str("!")'
            elif u[0]=='list': b=f'x.reverse()\nfor y in &mut *x {{ {sub(u[1])}(y) }}'
            elif u[0]=='arr': b=f'x.swap(0, 1)\n{sub(u[1])}(&mut x[0])'
            elif u[0]=='opt': b='let old = replace(x, none)'
            elif k[0]=='log': b='x.n += 1\nx.s.push_str("+")'
            elif k[0]=='rec': b='\n'.join(f'{sub(v)}(&mut x.{f})' for f,v in k[1])
            elif k[0]=='enum': b='when x { '+'\n'.join(f'{c}(y) {{ {sub(v)}(y) }}' if v else f'{c} {{ }}' for c,v in k[1])+' }'
            else: b='x.s.push_str("!")\nx.kids.reverse()\nlet next = x.next.take()\nlet kids = replace(&mut x.kids, [])\nx.kids.append(kids)\nx.next = next'
            t.fns[key][1]=f'fn {n}(x: {t.ref(u,"mut ")}) {{ {b} }}'
        return n
    def shown(t,u,v):
        if u=='int': return str(v)
        if u=='str': return f'<{v}>'
        if u[0] in('list','arr'): return '['+''.join(t.shown(u[1],x)+',' for x in v[1:])+']'
        if u[0]=='opt': return 'none' if v is None else t.shown(u[1],v)
        k=t.kinds[u]
        if k[0]=='log': return f'L({v[1]} {v[2]})'
        if k[0]=='rec': return '('+' '.join(t.shown(w,x) for (_,w),x in zip(k[1],v[1:]))+')'
        if k[0]=='enum': w=dict(k[1])[v[1]]; return f'{v[1]} {t.shown(w,v[2])}' if w else v[1]
        return f'{v[1]}/'+(t.shown(u,v[2]) if v[2] else '')+''.join(t.shown(u,x) for x in v[3][1:])+';'
    def changed(t,u,v,out):
        """What the `mu` function makes of `v`. Adds what that prints to `out`."""
        if u=='int': return v+1
        if u=='str': return v+'!'
        if u[0]=='list': return ['list']+[t.changed(u[1],x,out) for x in reversed(v[1:])]
        if u[0]=='arr': return ['arr',t.changed(u[1],v[2],out),v[1]]
        if u[0]=='opt': t.close(u,v,out); return None
        k=t.kinds[u]
        if k[0]=='log': return ['log',v[1]+1,v[2]+'+']
        if k[0]=='rec': return ['rec']+[t.changed(w,x,out) for (_,w),x in zip(k[1],v[1:])]
        if k[0]=='enum': w=dict(k[1])[v[1]]; return ['case',v[1],t.changed(w,v[2],out) if w else None]
        return ['node',v[1]+'!',v[2],['list']+v[3][:0:-1]]
    def close(t,u,v,out):
        """The value goes away. What closes prints a line: first a value and then its fields, in the order they are written."""
        if v is None or not t.closes(u): return
        if not isinstance(u,str):
            for x in ([v] if u[0]=='opt' else v[1:]): t.close(u[1],x,out)
            return
        k=t.kinds[u]
        if k[0]=='log': out.append(f'close {v[1]} {v[2]}')
        elif k[0]=='rec':
            for (_,w),x in zip(k[1],v[1:]): t.close(w,x,out)
        elif dict(k[1])[v[1]]: t.close(dict(k[1])[v[1]],v[2],out)

def case(t,i):
    """A function that changes a list, and what it prints."""
    r=t.r; u=r.choice([n for n in t.recs if t.closes(n)] or [t.ty()]) if r.random()<.3 else t.ty(); T=t.name(u); L=('list',u); sh=t.fn('sh',L); one=t.fn('sh',u); so=t.fn('sh',('opt',u)); mu=t.fn('mu',u); out=[]; tail=[]
    def lit(lo=0,hi=5): xs=[t.value(u,1) for _ in range(r.randint(lo,hi))]; return f'[{", ".join(x for x,_ in xs)}]',[v for _,v in xs]
    def gone(vs):
        for v in vs: t.close(u,v,out)
    x0,xs=lit(); form=r.choice(['var','var','field','nested','map','arr','ptr','param','param']); extra=''; after=[]
    # `before` and `behind` are other lists next to the one that changes, and they stay as they are.
    a0,av=lit(0,2); b0,bv=lit(0,2)
    if form in('var','param'): pre=[f'let mut xs: [{T}] = {x0}']; at='xs'; rest=[('xs',lambda: xs)]
    elif form in('field','ptr'):
        extra=f'struct H{i} {{ a: [{T}], xs: [{T}], b: [{T}] }}\n'; pre=[f'let mut h = H{i}(a: {a0}, xs: {x0}, b: {b0})']; at='h.xs'; rest=[('h.a',lambda: av),('h.xs',lambda: xs),('h.b',lambda: bv)]
        if form=='ptr': pre.append('let p = &mut h.xs'); at='p'
    elif form=='nested': pre=[f'let mut h: [[{T}]] = [{a0}, {x0}, {b0}]']; at='h[1]'; rest=[('h[0]',lambda: av),('h[1]',lambda: xs),('h[2]',lambda: bv)]
    elif form=='arr': pre=[f'let mut h: [[{T}]; 2] = [{x0}, {b0}]']; at='h[0]'; rest=[('h[0]',lambda: xs),('h[1]',lambda: bv)]
    else: pre=[f'let mut h: [str: [{T}]] = [:]',f'h[str("k")] = {x0}']; at='h["k"]'; rest=[('h["k"]',lambda: xs)]
    to='&'+at if form not in('ptr','param') else at; mut='&mut '+at if form not in('ptr','param') else '&mut *'+at; body=[]; k=0; param=form=='param'
    def pos(n):
        """A position from 0 to n, written in some way."""
        nonlocal k
        c=r.random(); m=len(xs)
        if n==m and c<.3: return f'{at}.len()'
        if n==m-1 and c<.3: return f'{at}.len() - 1'
        if c<.6: k+=1; body.append(f'let i{k} = {n}'); return f'i{k}'
        return str(n)
    def bad(): nonlocal k; k+=1; n=r.choice([-1,-7,len(xs),len(xs)+3,2**40]); body.append(f'let i{k}: int = {n}'); return f'i{k}'
    for step in range(r.randint(3,9)):
        op=r.choice(['push','pop','insert','insert','remove','remove','append','append','truncate','clear','reverse','swap','set','replace','replace','all','each','kept','kept','trade','none'])
        x,v=t.value(u,1); n=len(xs); k+=1; g=f'g{k}'
        if op=='push': body.append(f'{at}.push({x})'); xs.append(v)
        elif op=='insert': j=r.randint(0,n); body.append(f'{at}.insert({pos(j)}, {x})'); xs.insert(j,v)
        elif op in('pop','remove','none'):
            if op=='none': j=n; call=f'{at}.remove({bad()})'
            elif op=='pop': j=n-1; call=f'{at}.pop()'
            else: j=r.randrange(n) if n else 0; call=f'{at}.remove({pos(j)})'
            got=xs.pop(j) if 0<=j<n else None
            if r.random()<.3: body.append(call)
            else: body+=[f'if yes() {{ let {g} = {call}',f'print({so}(&{g})) }}']; out.append(t.shown(('opt',u),got))
            gone([got] if got is not None else [])
        elif op=='append':
            y,ys=lit(0,9 if r.random()<.2 else 3); c=r.random()
            if c<.4: body.append(f'{at}.append({y})')
            elif c<.7: body+=[f'let {g}: [{T}] = {y}',f'{at}.append({g})']
            elif c<.85 and not t.closes(u): body.append(f'{at}.append({at if form not in("ptr","param") else "(*"+at+")"}.copy())'); ys=list(xs)
            else: body+=[f'let mut {g}: [{T}] = {y}',f'{at}.append(replace(&mut {g}, []))',f'print({g}.len())']; out.append('0')
            xs+=ys
        elif op=='truncate': j=r.randint(0,n+2); body.append(f'{at}.truncate({pos(j)})'); old=xs[j:]; del xs[j:]; gone(old)
        elif op=='clear':
            if r.random()<.6: continue
            body.append(f'{at}.clear()'); old=xs[:]; xs.clear(); gone(old)
        elif op=='reverse': body.append(f'{at}.reverse()'); xs.reverse()
        elif op=='swap' and n: a,b=r.randrange(n),r.randrange(n); body.append(f'{at}.swap({pos(a)}, {pos(b)})'); xs[a],xs[b]=xs[b],xs[a]
        elif op=='set' and n: j=r.randrange(n); body.append(f'{at}[{pos(j)}] = {x}'); old=xs[j]; xs[j]=v; gone([old])
        elif op=='replace' and n:
            j=r.randrange(n); call=f'replace(&mut {at}[{pos(j)}], {x})'; old=xs[j]; xs[j]=v
            if r.random()<.25: body.append(call)
            else: body+=[f'if yes() {{ let {g} = {call}',f'print({one}(&{g})) }}']; out.append(t.shown(u,old))
            gone([old])
        elif op=='all':
            y,ys=lit(); body+=[f'if yes() {{ let {g} = replace({mut}, {y})',f'print({sh}(&{g})) }}']; out.append(t.shown(L,['list']+xs)); old=xs[:]; xs[:]=ys; gone(old)
        elif op=='each': body.append(f'for x in {mut} {{ {mu}(x) }}'); xs[:]=[t.changed(u,w,out) for w in xs]
        elif op=='kept':
            # Some items are kept, and then changed in another order.
            m=r.randint(1,3); c=r.randrange(3); body+=['if yes() {',f'let mut {g}: [{t.ref(u,"mut ")}] = []',f'let mut c{k} = 0',f'for x in {mut} {{ c{k} += 1',f'if c{k} % {m} == 0 {{ {g}.push(x) }} }}']; w=[j for j in range(n) if (j+1)%m==0]
            if c==0: body.append(f'for x in &mut {g} {{ {mu}(&mut **x) }}')
            elif c==1: body.append(f'while true {{ let x = {g}.pop() else {{ break }}\n{mu}(x) }}'); w.reverse()
            else: body+=[f'{g}.reverse()',f'{g}.truncate(2)',f'for x in &mut {g} {{ {mu}(&mut **x) }}']; w=w[::-1][:2]
            body.append('}')
            for j in w: xs[j]=t.changed(u,xs[j],out)
        elif op=='trade' and n>1:
            # Two items change places through two pointers from one loop.
            a,b=sorted(r.sample(range(n),2)); body+=['if yes() {',f'let mut {g}: [{t.ref(u,"mut ")}] = []',f'for x in {mut} {{ {g}.push(x) }}',f'let b = {g}.remove({b}) else {{ return }}',f'let a = {g}.remove({a}) else {{ return }}',f'let o = replace(a, {x})','let q = replace(b, o)','let z = replace(a, q)',f'print({one}(&z)) }}']
            out.append(t.shown(u,v)); xs[a],xs[b]=xs[b],xs[a]; gone([v])
        if r.random()<.5: body.append(f'print({at}.len(), {sh}({to}))'); out.append(f'{len(xs)} {t.shown(L,["list"]+xs)}')
    end=[]
    for e,vs in rest: end.append(f'print({sh}(&{e}))'); out.append(t.shown(L,['list']+vs()))
    for _,vs in rest: gone(vs())
    if r.random()<.25:
        # The keys of a map, one by one. Their order isn't known, so only their number and sum count.
        ks=sorted({r.randint(0,999) for _ in range(r.randint(0,40))}); end=['let mut m: [int: str] = [:]']+[f'm[{q}] = str("v{q}")' for q in ks]+[f'if m.len() > 3 {{ m.remove({ks[1]}) }}' if len(ks)>3 else '','let mut spot: usize = 0','let mut c = 0','let mut sum = 0','while true { let q = m.next_key(&mut spot) else { break }','c += 1','sum += *q }','print(c, sum)']+end
        if len(ks)>3: del ks[1]
        out.insert(len(out)-sum(1 for _ in rest)-count(t,u,rest),f'{len(ks)} {sum(ks)}')
    if param:
        return extra+f'fn in{i}(xs: &mut [{T}]) {{\n'+'\n'.join(body)+f'\n}}\nfn go{i}() {{\n'+'\n'.join(pre+[f'in{i}(&mut xs)']+end)+'\n}\n',out
    return extra+f'fn go{i}() {{\n'+'\n'.join(pre+body+end)+'\n}\n',out

def count(t,u,rest):
    """How many lines the lists in `rest` print when they go away."""
    o=[]
    for _,vs in rest:
        for v in vs(): t.close(u,v,o)
    return len(o)

STOPS=['xs.insert(at + 1, 7)','let low = 0 - at\nxs.insert(low, 7)','xs.swap(0, at)','xs.swap(at, 0)','let o = replace(&mut xs[at], 7)','xs[at] = 7']
def stop(r):
    """A program that has to stop because of a position that isn't in the list."""
    n=r.randint(1,9); return f'fn main() {{\nlet mut xs: [int] = [{", ".join("5"*n)}]\nlet at: int = {n}\nprint(xs.len())\n{r.choice(STOPS)}\nprint("went on")\n}}\n',str(n)

def one(seed):
    r=random.Random(seed); t=Types(r); cases=[case(t,i) for i in range(N)]; b=f'{D}{seed}'; want=[x for i,(_,o) in enumerate(cases) for x in [f'@{i}']+o]
    src='fn yes() -> bool { return 1 > 0 }\n'+'\n'.join(t.defs+[x[1] for x in t.fns.values()])+'\n'+''.join(c for c,_ in cases)+'fn main() {\n'+''.join(f'print("@{i}")\ngo{i}()\n' for i in range(N))+'}\n'
    for name,text,lines,stops in((b,src,want,False),(b+'_stop',*(lambda s: (s[0],[s[1]],True))(stop(r)))):
        open(name+'.kr','w').write(text); q,wrong=ask(K,'emit-c',name+'.kr')
        if wrong: return seed,wrong
        if q.returncode: return seed,f'REFUSED {name}.kr '+q.stderr[:300]
        open(name+'.c','w').write(q.stdout); c=subprocess.run(FLAGS+[name+'.c','-o',name,'-lm'],capture_output=True,text=True)
        if c.returncode: return seed,f'CLANG {name}.c '+c.stderr[:300]
        g,wrong=run(name)
        if wrong: return seed,wrong
        got=g.stdout.split('\n')[:-1]
        if 'Sanitizer' in g.stderr or 'runtime error' in g.stderr or not stops and (g.returncode or g.stderr): return seed,f'MEMORY OR STOP {name}.kr ended with {g.returncode}: '+g.stderr[:300]
        if stops and (g.returncode==0 or 'index out of bounds' not in g.stderr): return seed,f'DID NOT STOP {name}.kr '+g.stderr[:200]
        if got!=lines:
            j=next((j for j,(x,y) in enumerate(zip(got,lines)) if x!=y),min(len(got),len(lines))); at=[x for x in lines[:j+1] if x[0]=='@'][-1:]
            return seed,f'WRONG OUTPUT {name}.kr in {at} line {j}: got {got[j:j+1]}, not {lines[j:j+1]}'
        for e in('.kr','.c',''): os.remove(name+e)
    return seed,''
bad=0
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,wrong in ex.map(one,range(SEED,SEED+COUNT)):
        bad+=bool(wrong)
        if wrong: print(sd,wrong)
print(f'{(COUNT-bad)*N} of {COUNT*N} functions right; {bad} programs with a problem')
