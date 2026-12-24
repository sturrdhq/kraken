# Random recursive types with a Python model of every value. Usage: recfuzz.py <out programs.txt> <seed> <count>
import random,sys
out,seed,n=sys.argv[1],int(sys.argv[2]),int(sys.argv[3])
STR=['a','bb','ccc-long-text-here-to-allocate']
class G:
    def __init__(s,sd):
        s.r=r=random.Random(sd); s.k=0
        while True:
            s.T={}
            nt=r.randint(1,4); s.names=[('E' if r.random()<.45 else 'S')+str(i) for i in range(nt)]
            for t in s.names:
                if t[0]=='S': s.T[t]=[s.fty() for _ in range(r.randint(1,4))]
                else: s.T[t]=[[s.fty(True) for _ in range(r.choice([0,1,1,2,3]))] for _ in range(r.randint(2,4))]
            if s.ok(): break
    def fty(s,en=False):
        r=s.r; x=r.random(); q=r.choice(s.names)
        if x<.13:return ('int',)
        if x<.27:return ('str',)
        if x<.48:return ('opt',('n',q))
        if x<.60:return ('list',('n',q))
        if x<.67:return ('map',('n',q))
        if x<.73:return ('arr',('opt',('n',q)))
        if x<.77:return ('list',('opt',('n',q)))
        if x<.80:return ('opt',('list',('n',q)))
        if x<.83:return ('map',('list',('n',q)))
        if x<.85:return ('opt',('arr',('n',q)))
        if x<.88:return ('arr',('n',q))
        if x<.91:return ('opt',('str',))
        return ('n',q)
    # inline size must be finite: names reached with no box; enum payloads in the same inline group are boxed
    def inl(s,t,o):
        if t[0]=='n':o.add(t[1])
        elif t[0]=='arr' or t[0]=='opt':s.inl(t[1],o)
    def ok(s):
        dep={}
        for t,d in s.T.items():
            o=set(); [s.inl(f,o) for f in (d if t[0]=='S' else [x for v in d for x in v])]; dep[t]=o
        reach={t:set(dep[t]) for t in dep}
        for _ in dep:
            for t in dep:
                for u in list(reach[t]): reach[t]|=reach[u]
        cyc={t for t in dep if t in reach[t]}
        def hard(t,o):   # what is stored directly after boxing
            if t[0]=='n':o.add(t[1])
            elif t[0]=='arr':hard(t[1],o)
            elif t[0]=='opt':
                q=set(); s.inl(t[1],q)
                if not q&cyc:hard(t[1],o)
        hd={}
        for t,d in s.T.items():
            o=set()
            for f in (d if t[0]=='S' else [x for v in d for x in v]):
                q=set(); hard(f,q)
                if t[0]=='E': q={u for u in q if not(t in cyc and t in reach[u] and u in reach[t])}
                o|=q
            hd[t]=o
        for _ in hd:
            for t in hd:
                for u in list(hd[t]): hd[t]|=hd[u]
        if any(t in hd[t] for t in hd):return False
        s.md={}
        for _ in range(12):
            for t,d in s.T.items():
                c=[s.dm(f) for f in d] if t[0]=='S' else None
                v=1+max(c+[0]) if t[0]=='S' else 1+min(max([s.dm(f) for f in v]+[0]) for v in d)
                if v<s.md.get(t,99):s.md[t]=v
        return all(s.md.get(t,99)<99 for t in s.T) and bool(cyc or any(1 for t in s.T))
    def dm(s,t):
        if t[0]=='n':return s.md.get(t[1],99)
        if t[0]=='arr':return s.dm(t[1])
        return 0
    def ts(s,t):
        k=t[0]
        return {'int':lambda:'int','str':lambda:'str','n':lambda:t[1],'opt':lambda:s.ts(t[1])+'?','list':lambda:f'[{s.ts(t[1])}]','map':lambda:f'[str: {s.ts(t[1])}]','arr':lambda:f'[{s.ts(t[1])}; 2]'}[k]()
    def val(s,t,d):
        r=s.r;k=t[0]
        if k=='int':return r.randint(0,2)
        if k=='str':return r.choice(STR)
        if k=='opt':return None if d<=s.dm(t[1]) or r.random()<.3 else ('some',s.val(t[1],d-1))
        if k=='list':return [] if d<=s.dm(t[1]) else [s.val(t[1],d-1) for _ in range(r.randint(0,2))]
        if k=='map':return {} if d<=s.dm(t[1]) else {x:s.val(t[1],d-1) for x in r.sample(['k1','k2','k3'],r.randint(0,2))}
        if k=='arr':return (s.val(t[1],d),s.val(t[1],d))
        q=t[1]; D=s.T[q]
        if q[0]=='S':return [q]+[s.val(f,d-1) for f in D]
        c=[i for i,v in enumerate(D) if max([s.dm(f) for f in v]+[0])<=max(d-1,0)] or [min(range(len(D)),key=lambda i:max([s.dm(f) for f in D[i]]+[0]))]
        i=r.choice(c); return [q,i]+[s.val(f,d-1) for f in D[i]]
    def lit(s,t,v):
        k=t[0]
        if k=='int':return str(v)
        if k=='str':return f'str("{v}")'
        if k=='opt':return 'none' if v is None else s.lit(t[1],v[1])
        if k=='list' or k=='arr':return '['+', '.join(s.lit(t[1],x) for x in v)+']'
        if k=='map':return '['+', '.join(f'str("{a}"): {s.lit(t[1],x)}' for a,x in v.items())+']' if v else '[:]'
        q=t[1]
        if q[0]=='S':return f'{q}('+', '.join(f'f{i}: {s.lit(f,x)}' for i,(f,x) in enumerate(zip(s.T[q],v[1:])))+')'
        fs=s.T[q][v[1]]; return f'{q}.V{v[1]}'+('('+', '.join(s.lit(f,x) for f,x in zip(fs,v[2:]))+')' if fs else '')
    def new(s): s.k+=1; return f'x{s.k}'
    def program(s):
        r=s.r;o=[];w=[]
        for t,d in s.T.items():
            if t[0]=='S':o.append(f'struct {t} {{ '+', '.join(f'f{i}: {s.ts(f)}' for i,f in enumerate(d))+' }')
            else:o+= [f'enum {t} {{']+[f'    V{i}'+('('+', '.join(s.ts(f) for f in v)+')' if v else '') for i,v in enumerate(d)]+['}']
        q=r.choice(s.names)
        for q2 in s.names:
            T=('n',q2); o.append(f'fn mk{q2}(ok: bool) -> {q2} fails &str {{ if !ok {{ fail "no" }}; return {s.lit(T,s.val(T,2))} }}')
            o.append(f'fn id{q2}(x: {q2}) -> {q2} {{ return x }}')
            o.append(f'fn eat{q2}(x: {q2}) {{}}')
        # a value with one part made by a call that fails
        v=s.val(('n',q),4); L=s.lit(('n',q),v); 
        for q2 in s.names:
            pos=[i for i in range(len(L)) if L.startswith(q2+('(' if q2[0]=='S' else '.'),i)]
            if pos:
                i=r.choice(pos); j=i+len(q2)
                if q2[0]=='E':
                    j+=1
                    while j<len(L) and (L[j].isalnum()):j+=1
                if j<len(L) and L[j]=='(':
                    dep=0
                    while True:
                        dep+=(L[j]=='(')-(L[j]==')'); j+=1
                        if dep==0:break
                o.append(f'fn go{q2}(ok: bool) -> {q} fails &str {{ let r = {L[:i]}try mk{q2}(ok){L[j:]}; return r }}')
                w+=[f'if true {{ let g = go{q2}(false) else e {{ print(e); return }}; eat{q}(g) }}']; break
        main=[];exp=[]
        for _ in range(2):
            q=r.choice(s.names);T=('n',q); v=s.val(T,r.randint(2,5)); x=s.new(); main.append(f'let mut {x} = {s.lit(T,v)}')
            keep=s.new(); main.append(f'let mut {keep}: [{q}] = []'); kp=[]
            def chk(): main.append(f'print({x} == {s.lit(T,v)})'); exp.append('true')
            for _ in range(r.randint(4,9)):
                c=r.random()
                if c<.12:
                    u=s.val(T,3); main.append(f'print({x} == {s.lit(T,u)})'); exp.append('true' if u==v else 'false')
                elif c<.2: main.append(f'{x} = id{q}({x})'); chk()
                elif c<.28: main.append(f'{keep}.push({x}.copy())'); kp.append(eval(repr(v)))
                elif c<.33: v=s.val(T,4); main.append(f'{x} = {s.lit(T,v)}'); chk()
                elif c<.38 and kp:
                    y=s.new(); u=kp.pop(); main.append(f'if true {{ let {y} = {keep}.pop() else {{ return }}; print({y} == {x}) }}'); exp.append('true' if u==v else 'false')
                elif c<.42: main.append(f'if true {{ let {s.new()} = {x}.copy() }}')
                elif q[0]=='S':
                    i=r.randrange(len(s.T[q])); f=s.T[q][i]; p=f'{x}.f{i}'; cur=v[1+i]; k=f[0]
                    if k=='opt' and r.random()<.6:
                        if cur is not None and r.random()<.5 and f[1][0]=='n' and f[1][1][0]=='S':
                            q2=f[1][1]; j=r.randrange(len(s.T[q2])); nv=s.val(s.T[q2][j],2); y=s.new()
                            main.append(f'if true {{ let {y} = &mut {p} else {{ return }}; {y}.f{j} = {s.lit(s.T[q2][j],nv)} }}'); cur[1][1+j]=nv
                        elif cur is not None and r.random()<.5:
                            y=s.new(); main.append(f'if true {{ let {y} = {p}.take() else {{ return }}; print({y} == {s.lit(f[1],cur[1])}) }}'); exp.append('true'); v[1+i]=None
                        else: y=s.new(); main.append(f'let {y} = {p}.take()'); main.append(f'print({y}.is_some())'); exp.append('true' if cur is not None else 'false'); v[1+i]=None
                    elif k=='list' and r.random()<.7:
                        if cur and r.random()<.5: main.append(f'{p}.pop()'); cur.pop()
                        elif cur and r.random()<.5: nv=s.val(f[1],2); main.append(f'{p}[0] = {s.lit(f[1],nv)}'); cur[0]=nv
                        else: nv=s.val(f[1],3); main.append(f'{p}.push({s.lit(f[1],nv)})'); cur.append(nv)
                    elif k=='map' and r.random()<.7:
                        a=r.choice(['k1','k2','k3'])
                        if r.random()<.4: main.append(f'{p}.remove("{a}")'); cur.pop(a,None)
                        else: nv=s.val(f[1],3); main.append(f'{p}[str("{a}")] = {s.lit(f[1],nv)}'); cur[a]=nv
                    elif k=='arr' and r.random()<.7:
                        a=r.randint(0,1); nv=s.val(f[1],3); main.append(f'{p}[{a}] = {s.lit(f[1],nv)}'); l=list(cur); l[a]=nv; v[1+i]=tuple(l)
                    else: nv=s.val(f,3); main.append(f'{p} = {s.lit(f,nv)}'); v[1+i]=nv
                    chk()
                else:
                    vi=v[1]; fs=s.T[q][vi]
                    if not fs: continue
                    j=r.randrange(len(fs)); b=['_']*len(fs); y=s.new(); b[j]=y; els='_ {}' if len(s.T[q])>1 else ''
                    if r.random()<.55:
                        nv=s.val(fs[j],3)
                        if fs[j]==('int',): continue
                        main.append(f'when &mut {x} {{ V{vi}({", ".join(b)}) {{ *{y} = {s.lit(fs[j],nv)} }} {els} }}'); v[2+j]=nv; chk()
                    else:
                        z=s.new(); main.append(f'let {z} = {x}.copy()')
                        cmp=fs[j][0]!='opt' or fs[j][1][0]!='n' or True
                        main.append(f'when {z} {{ V{vi}({", ".join(b)}) {{ let {y}b: {s.ts(fs[j])} = {s.lit(fs[j],v[2+j])}; print({y} == {y}b) }} {els} }}'); exp.append('true')
            if r.random()<.5: main.append(f'eat{q}({x})')
        if w: main+=w; exp.append('no')
        return '\n'.join(o+['fn main() {']+['    '+l for l in main]+['}']+['//> '+e for e in exp])
with open(out,'w') as f:
    for i in range(n): f.write(f'=== r{seed+i}\n{G(seed+i).program()}\n\n')
