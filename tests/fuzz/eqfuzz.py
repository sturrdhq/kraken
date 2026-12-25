"""Random types with their own `equals`, inside structs, enums, lists, maps, arrays and optionals. What `==` gives is compared
with a model in Python. Usage: eqfuzz.py <kraken> <out> <seed> <count>, with 12 pairs of values for each of `count`."""
import random,subprocess,sys,os,concurrent.futures as cf
K,D,SEED,N=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
def gen_program(r):
    decls=[]; names=[]   # (name, fields, equals field or None, recursive?)
    def ty(d,rec=None):
        c=r.randrange(9 if d<3 else 3)
        if rec and r.random()<.35: return r.choice([('opt',rec),('list',rec),('map',rec)])
        if c==0: return ('int',)
        if c==1: return ('str',)
        if c in(2,3,4): return ('named',r.choice(names)) if names else ('int',)
        if c==5: return ('list',ty(d+1))
        if c==6: return ('map',ty(d+1))
        if c==7:
            t=ty(d+1); return t if t[0]=='opt' else ('opt',t)
        return ('arr',ty(d+1))
    info={}
    for i in range(r.randint(2,5)):
        n=f'T{i}'; rec=('named',n) if r.random()<.5 else None
        gen=r.random()<.3
        fs=[(f'f{j}',ty(0,rec)) for j in range(r.randint(1,3))]
        if gen and not rec: fs[0]=('f0',('list',('int',))); 
        kind='struct' if r.random()<.65 else 'enum'
        eq=r.randrange(len(fs)) if r.random()<.6 else None
        if kind=='enum' and eq is not None:
            if fs[eq][1][0] not in('int','str','list','map') or r.random()<.4: eq='tag'
        info[n]=(kind,fs,eq); names.append(n)
    return info
def show(t):
    k=t[0]
    if k in('int','str'): return k
    if k=='named': return t[1]
    s=show(t[1])
    if k=='list': return f'[{s}]'
    if k=='map': return f'[int: {s}]'
    if k=='opt': return f'({s})?' if s.endswith('?') else s+'?'
    return f'[{s}; 2]'
def val(r,info,t,d,small):
    k=t[0]
    if k=='int': return r.randrange(small)
    if k=='str': return 's'+str(r.randrange(small))
    if k=='named':
        kind,fs,eq=info[t[1]]
        if kind=='struct': return ['S',t[1]]+[val(r,info,f,d+1,small) for _,f in fs]
        if r.random()<.25 : return ['E',t[1]]
        return ['V',t[1]]+[val(r,info,f,d+1,small) for _,f in fs]
    if k=='list': return ['L']+[val(r,info,t[1],d+1,small) for _ in range(0 if d>5 else r.randrange(3))]
    if k=='map': return ['M']+[(i,val(r,info,t[1],d+1,small)) for i in range(0 if d>5 else r.randrange(3))]
    if k=='opt': return ['N'] if d>5 or r.random()<.35 else ['O',val(r,info,t[1],d+1,small)]
    return ['A',val(r,info,t[1],d+1,small),val(r,info,t[1],d+1,small)]
def near(r,info,t,v,d=0):
    # A copy with a few changes, so that equal values are common.
    if r.random()<.12: return val(r,info,t,d,3)
    if not isinstance(v,list): return v
    k=v[0]
    if k in'SV':
        fs=info[v[1]][1]; return v[:2]+[near(r,info,f,x,d+1) for (_,f),x in zip(fs,v[2:])]
    if k=='L': return ['L']+[near(r,info,t[1],x,d+1) for x in v[1:]]
    if k=='M': return ['M']+[(i,near(r,info,t[1],x,d+1)) for i,x in v[1:]]
    if k=='O': return ['O',near(r,info,t[1],v[1],d+1)]
    if k=='A': return ['A']+[near(r,info,t[1],x,d+1) for x in v[1:]]
    return v
def lit(info,t,v,top=False):
    k=t[0]
    if k=='int': return str(v)
    if k=='str': return f'str("{v}")'
    if v[0]=='S': return v[1]+'('+', '.join(f'{n}: {lit(info,f,x)}' for (n,f),x in zip(info[v[1]][1],v[2:]))+')'
    if v[0]=='E': return v[1]+'.Empty'
    if v[0]=='V': return v[1]+'.Full('+', '.join(f'{n}: {lit(info,f,x)}' for (n,f),x in zip(info[v[1]][1],v[2:]))+')'
    if v[0]=='N': return 'none'
    if v[0]=='O': return lit(info,t[1],v[1])
    if v[0]=='M': return '['+(', '.join(f'{i}: {lit(info,t[1],x)}' for i,x in v[1:]) or ':')+']'
    return '['+', '.join(lit(info,t[1],x) for x in v[1:])+']'
def eq(info,t,a,b):
    k=t[0]
    if k in('int','str'): return a==b
    if k=='named':
        kind,fs,e=info[t[1]]
        if e=='tag': return (a[0]=='E')==(b[0]=='E')
        if a[0]!=b[0]: return False
        if a[0]=='E': return True
        ps=list(zip(fs,a[2:],b[2:]))
        if e is not None: ps=[ps[e]]
        return all(eq(info,f,x,y) for (_,f),x,y in ps)
    if a[0]!=b[0] or len(a)!=len(b): return False
    if a[0]=='M': return all(eq(info,t[1],x[1],y[1]) for x,y in zip(a[1:],b[1:]))
    return all(eq(info,t[1],x,y) for x,y in zip(a[1:],b[1:]))
def source(info,cases):
    o=[]
    for n,(kind,fs,e) in info.items():
        o.append(f'{kind} {n} {{')
        if kind=='struct':
            o+=[f'    {a}: {show(t)}' for a,t in fs]
            if e is not None: o+=['',f'    fn equals(&self, other: &{n}) -> bool {{ return self.f{e} == other.f{e} }}']
        else:
            o+=['    Empty','    Full('+', '.join(f'{a}: {show(t)}' for a,t in fs)+')']
            if e is not None:
                o+=['',f'    fn equals(&self, other: &{n}) -> bool {{']
                if e=='tag': o+=['        return self.is_empty() == other.is_empty()','    }','','    fn is_empty(&self) -> bool {','        return when self {','            Empty { true }','            _ { false }','        }','    }']
                else:
                    star='*' if fs[e][1][0] in('list','map') else ''; p=', '.join('a' if i==e else '_' for i in range(len(fs))); q=p.replace('a','b')
                    o+=['        when self {','            Empty {','                when other {','                    Empty { return true }','                    _ { return false }','                }','            }',f'            Full({p}) {{','                when other {','                    Empty { return false }',f'                    Full({q}) {{ return {star}a == {star}b }}','                }','            }','        }','    }']
        o+=['}','']
    o+=['fn same[T](a: &T, b: &T) -> bool { return *a == *b }','']
    for i,(t,a,b) in enumerate(cases):
        ty=show(t); o+=[f'fn a{i}() -> {ty} {{ return {lit(info,t,a)} }}',f'fn b{i}() -> {ty} {{ return {lit(info,t,b)} }}','']
        o+=[f'fn c{i}() {{',f'    let a = a{i}()',f'    let b = b{i}()',f'    let l = [a{i}()]',f'    let m = [b{i}()]',f'    print(a == b, b != a, a{i}() == b{i}(), a == b{i}(), a{i}() == b, same(&a, &b), l == m, l[0] != m[0], a == a)','}','']
    o+=['fn main() {']+[f'    c{i}()' for i in range(len(cases))]+['}']
    return '\n'.join(o)+'\n'
def batch(seed):
    r=random.Random(seed); info=gen_program(r); cases=[]
    for _ in range(12):
        t=('named',r.choice(list(info)))
        if r.random()<.3 and t[0]!='opt': t=(r.choice(['list','opt','map','arr']),t)
        a=val(r,info,t,0,3); b=near(r,info,t,a) if r.random()<.8 else val(r,info,t,0,3); cases.append((t,a,b))
    src=source(info,cases)
    want='\n'.join(' '.join(str(x).lower() for x in(e,not e,e,e,e,e,e,not e,True)) for e in(eq(info,*c) for c in cases))
    p=D+f'{seed}'; open(p+'.kr','w').write(src)
    q=subprocess.run([K,'emit-c',p+'.kr'],capture_output=True,text=True)
    if q.returncode: return seed,0,0,'REFUSED '+q.stderr[:300]
    open(p+'.c','w').write(q.stdout)
    c=subprocess.run(['clang','-std=c11','-fwrapv','-w','-O0','-fsanitize=address,undefined','-fno-sanitize-recover=all',p+'.c','-o',p,'-lm'],capture_output=True,text=True)
    if c.returncode: return seed,0,0,'CLANG '+c.stderr[:500]
    q=subprocess.run([p],capture_output=True,text=True,errors='replace',timeout=60)
    if q.returncode: return seed,0,0,f'RUN {q.returncode} '+q.stderr[:500]
    if q.stdout.strip()!=want: return seed,0,0,'WRONG ANSWER\n'+'\n'.join(f'{i}: {x} | {y}' for i,(x,y) in enumerate(zip(q.stdout.strip().split('\n'),want.split('\n'))) if x!=y)
    for e in('','.c','.kr'): os.remove(p+e)
    return seed,len(cases),sum(eq(info,*c) for c in cases),''
n=e=0; bads=[]
with cf.ThreadPoolExecutor(4) as ex:
    for sd,k,q,b in ex.map(batch,range(SEED,SEED+N)):
        n+=k; e+=q
        if b: bads.append((sd,b))
for sd,b in bads[:5]: print(sd,b)
print(n,'of',N*12,'comparisons right,',e,'of them equal;',len(bads),'programs with a problem')
