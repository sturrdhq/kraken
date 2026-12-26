"""Random types with their own `equals`, inside structs, enums, lists, maps, arrays and optionals, and numbers of every size,
floats (also NaN and -0.0), `bool`, `char` and `&str`. What `==` gives is compared with a model in Python: for whole values, for
parts of lists and of fixed arrays, and for copies, which must also stay the same when the other list changes. The programs run
with memory checks. Usage: eqfuzz.py <kraken> <out> <seed> <count>, with 12 pairs of values for each of `count`."""
import random,subprocess,sys,os,concurrent.futures as cf
from ask import ask,run, QUIET
from jobs import JOBS
TRACK=os.path.join(os.path.dirname(os.path.abspath(__file__)),'tools','track.h'); NAN=float('nan')
# Values that differ in a single byte, or that are equal with different bytes.
PLAIN={'u8':[0,1,255],'i8':[0,-1,-128],'i16':[0,256,-1],'u32':[0,1<<24,1],'u64':[0,1<<56,(1<<64)-1],'i128':[0,1<<64,-(1<<127),1],'u128':[0,1<<120,(1<<128)-1],
       'float':[0.0,-0.0,NAN,1.5,-1.5],'f32':[0.0,-0.0,NAN,1.5],'bool':[True,False],'char':['a','b','\u00e9','\U0001f600'],'&str':['','v0','v1']}
K,D,SEED,N=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
def gen_program(r):
    decls=[]; names=[]   # (name, fields, equals field or None, recursive?)
    def ty(d,rec=None):
        c=r.randrange(9 if d<3 else 3)
        if r.random()<.3: return (r.choice(list(PLAIN)),)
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
            if fs[eq][1][0] not in('int','str','list','map',*PLAIN) or r.random()<.4: eq='tag'
        info[n]=(kind,fs,eq); names.append(n)
    return info
def show(t):
    k=t[0]
    if k in('int','str',*PLAIN): return k
    if k=='named': return t[1]
    s=show(t[1])
    if k=='list': return f'[{s}]'
    if k=='map': return f'[int: {s}]'
    if k=='opt': return f'({s})?' if s.endswith('?') else s+'?'
    return f'[{s}; 2]'
def val(r,info,t,d,small):
    k=t[0]
    if k=='int': return r.randrange(small)
    if k in PLAIN: return r.choice(PLAIN[k][:max(2,small)] if r.random()<.6 else PLAIN[k])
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
    if t[0] in('float','f32') and v==0 and r.random()<.5: return -v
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
    if k in('float','f32'): return f'{k}.nan' if v!=v else str(v)+'f32'*(k=='f32')
    if k=='bool': return str(v).lower()
    if k=='char': return f"'{v}'"
    if k=='&str': return f'"{v}"'
    if k in PLAIN: return f'{v}{k}'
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
    if k in('int','str',*PLAIN): return a==b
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
    o+=['fn same[T](a: &T, b: &T) -> bool { return *a == *b }','fn part[T](a: &[T], b: &[T]) -> bool { return a == b }','']
    for i,(t,a,b) in enumerate(cases):
        ty=show(t); o+=[f'fn a{i}() -> {ty} {{ return {lit(info,t,a)} }}',f'fn b{i}() -> {ty} {{ return {lit(info,t,b)} }}','']
        A,B=f'a{i}()',f'b{i}()'
        o+=[f'fn c{i}() {{',f'    let a = {A}',f'    let b = {B}',f'    let l = [{A}]',f'    let m = [{B}]',f'    print(a == b, b != a, {A} == {B}, a == {B}, {A} == b, same(&a, &b), l == m, l[0] != m[0], a == a)']
        # Parts of a list and of a fixed array, also two that overlap, and empty ones.
        o+=[f'    let mut xs = [{A}, {B}, {A}]',f'    let ys: [{ty}; 3] = [{B}, {A}, {B}]',f'    let all: &[{ty}] = &ys']
        o+=['    print(xs[..2] == ys[1..], xs[..2] == ys[..2], part(&xs, &ys), part(&ys, all), xs[..1] == xs[2..], xs[..2] == xs[1..], xs[0..0] == ys[3..3], xs[1..] != all[..1])']
        # Copies. A change of one list must not change the other.
        o+=['    let mut zs = xs.copy()','    let tail = xs[1..].copy()','    let of_fixed = all.copy()','    print(zs == xs, tail[..] == xs[1..], of_fixed[..] == all, tail[..] == all[..2])']
        o+=[f'    zs[0] = {B}',f'    zs.push({A})',f'    xs[2] = {B}','    xs.reverse()',f'    print(zs[0] == b, zs[1..3] == all[1..], zs[2] == a, xs[..] == all, xs[2] == a, tail[1] == a)']
        # Here `xs` is [b, b, a] and `ys` is [b, a, b].
        o+=[f'    print(xs.index_of(&a), ys.index_of(&a), all[1..].index_of(&b), xs[..2].index_of({A}), xs[..0].index_of(&b), xs.contains(&a), ys.contains(&b), all[1..2].contains(&b))']
        o+=[f'    xs.extend(all)','    xs.extend(ys[1..])',f'    let mut es: [{ty}] = []','    let nothing = es.copy()','    es.extend(&nothing)','    es.extend(&ys)','    let once = es.copy()','    es.extend(&once)','    print(xs.len(), xs[3..6] == all, xs[6..] == ys[1..], xs[2] == a, es[..3] == es[3..], es[3..] == all)','}','']
    o+=['fn main() {']+[f'    c{i}()' for i in range(len(cases))]+['}']
    return '\n'.join(o)+'\n'
def batch(seed):
    r=random.Random(seed); info=gen_program(r); cases=[]
    for _ in range(12):
        t=('named',r.choice(list(info))) if r.random()<.65 else (r.choice(['float','float','f32',*PLAIN]),)   # lists of numbers are compared in one go
        if r.random()<.3 and t[0]!='opt': t=(r.choice(['list','opt','map','arr']),t)
        a=val(r,info,t,0,3); b=near(r,info,t,a) if r.random()<.8 else val(r,info,t,0,3); cases.append((t,a,b))
    src=source(info,cases)
    def wanted(t,a,b):
        e,s,z=eq(info,t,a,b),eq(info,t,a,a),eq(info,t,b,b)   # NaN is not equal to itself
        first=lambda *l: next((i for i,x in enumerate(l) if x),'none')
        at=(first(e,e,s),first(e,s,e),first(e,z),first(e,e),'none',e or s,e or z,e)
        return [(e,not e,e,e,e,e,e,not e,s),(s and z,e,e,s and z,s,e,True,True),(s and z,)*4,(z,e,s,e and z,s,s),at,(8,z and s,s and z,s,s and z,s and z)]
    lines=[l for c in cases for l in wanted(*c)]; want='\n'.join(' '.join(str(x).lower() for x in l) for l in lines)
    p=D+f'{seed}'; open(p+'.kr','w').write(src)
    q,wrong=ask(K,'emit-c',p+'.kr')
    if wrong: return seed,0,0,wrong
    if q.returncode: return seed,0,0,'REFUSED '+q.stderr[:300]
    open(p+'.c','w').write(q.stdout)
    c=subprocess.run(['clang','-std=c11','-fwrapv',*QUIET,r.choice(['-O0','-O1']),'-include','stdlib.h','-include','stdio.h','-include',TRACK,'-fsanitize=address,undefined','-fno-sanitize-recover=all',p+'.c','-o',p,'-lm'],capture_output=True,text=True)
    if c.returncode: return seed,0,0,'CLANG '+c.stderr[:500]
    q,wrong=run(p)
    if wrong: return seed,0,0,wrong
    if q.returncode: return seed,0,0,f'RUN {q.returncode} '+q.stderr[:500]
    if 'LEAKED' in q.stderr: return seed,0,0,'LEAK '+q.stderr[:300]
    if q.stdout.strip()!=want: return seed,0,0,'WRONG ANSWER\n'+'\n'.join(f'line {i%6} of c{i//6}: {x} | {y}' for i,(x,y) in enumerate(zip(q.stdout.strip().split('\n'),want.split('\n'))) if x!=y)
    for e in('','.c','.kr'): os.remove(p+e)
    return seed,len(cases),sum(eq(info,*c) for c in cases),''
n=e=0; bads=[]
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,k,q,b in ex.map(batch,range(SEED,SEED+N)):
        n+=k; e+=q
        if b: bads.append((sd,b))
for sd,b in bads[:5]: print(sd,b)
print(n,'of',N*12,'comparisons right,',e,'of them equal;',len(bads),'programs with a problem')
