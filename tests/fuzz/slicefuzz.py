"""Random programs with parts of lists: `xs[a..b]`, `xs.slice(a, b)`, `&xs`, parts of parts, and parts of fixed arrays. A part is
kept in a variable, a struct, a list or a `T?`, passed on, returned, compared, copied and looped over, and the list changes when no
part of it is needed any more. Some lists have pointers as items, and these are taken out of a part. A model in Python says what
each program has to print. It runs twice: with memory checks, and as fast code, because C may only assume that a list doesn't change
through a part if that is true.
Most functions have a twin that uses a part after its list has changed, moved or ended, or that makes a part while a `&mut` to an
item is in use. The compiler has to refuse every twin.
Usage: slicefuzz.py <kraken> <out> <seed> <count>, with 14 functions for each of `count`."""
import concurrent.futures as cf,os,random,re,subprocess,sys
from ask import ask,run, QUIET
from jobs import JOBS
K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True); N=14
TRACK=os.path.join(os.path.dirname(os.path.abspath(__file__)),'tools','track.h')
CC=['clang','-std=c11','-fwrapv',*QUIET]; WAYS=[('',['-include','stdlib.h','-include',TRACK,'-O1','-fsanitize=address,undefined','-fno-sanitize-recover=all']),('_fast',['-O3'])]
TOP='''struct Item { n: int, s: str, xs: [int] }
struct Eq { n: int, t: str
    fn equals(&self, o: &Eq) -> bool { return self.n == o.n } }
enum Kind { Num(n: int), Empty, Text(s: str) }
struct Ref { a: &[int], n: int }
struct Log { n: int
    auto fn close(self) { print("close", self.n) } }
fn yes() -> bool { return 1 > 0 }
fn part[T](v: &[T], a: usize, b: usize) -> &[T] { return v[a..b] }
fn pick[T](v: &[T], w: &[T], first: bool) -> &[T] from v, w { return first ? v : w }
fn left[T](v: &[T], w: &[T]) -> &[T] from v { print(w.len()); return v }
fn some[T](v: &[T], n: usize) -> &[T] from v fails str { if v.len() < n { fail str("short") }; return v[..n] }
fn keep[T](out: &mut [&[T]] from v, v: &[T]) { out.push(v) }
fn logs(n: int, m: int) -> [Log] { let mut o: [Log] = []; for i in 0..m { o.push(Log(n: n + i)) }; return o }
fn nth_list(v: &[&[int]], i: usize) -> &[int] { return v[i] }
fn nth_text(v: &[&str], i: usize) -> &str { return v[i] }
fn nth_item(v: &[&Item], i: usize) -> &Item { return v[i] }
fn nth_ref(v: &[Ref], i: usize) -> &[int] { return v[i].a }
fn total(v: &[Log]) -> int { let mut t = 0; for x in v { t += x.n }; return t }
fn sum(v: &[int]) -> int { let mut t = 0; for i in 0..v.len() { t += v[i] }; return t }
'''
TYPES=['int','int','int','u8','bool','float','char','str','str','[int]','[str]','Item','Eq','Kind','int?']
TEXTS=['','a','bc','a longer text that needs the heap ','é']

def value(r,u,d=0):
    """A random value: the Kraken text, and what it is in Python. A struct or an enum is a tuple that starts with its name."""
    if u=='int': n=r.choice([0,1,2,r.randint(-9,99)]); return str(n),n
    if u=='u8': n=r.choice([0,1,255]); return f'{n}u8',n
    if u=='bool': b=r.random()<.5; return str(b).lower(),b
    if u=='float': n=r.randint(-4,4)+.5; return str(n),n
    if u=='char': c=r.choice('abé'); return f"'{c}'",('char',c)
    if u=='str': s=r.choice(TEXTS)+r.choice(['','1','2']); return f'str("{s}")',s
    if u[0]=='[': xs=[value(r,u[1:-1],d+1) for _ in range(r.randint(0,2))]; return f'[{", ".join(x for x,_ in xs)}]',[v for _,v in xs]
    if u=='int?': return ('none',None) if r.random()<.4 else value(r,'int')
    if u=='Item': xs=[value(r,t) for t in('int','str','[int]')]; return f'Item(n: {xs[0][0]}, s: {xs[1][0]}, xs: {xs[2][0]})',('Item',('n',xs[0][1]),('s',xs[1][1]),('xs',xs[2][1]))
    if u=='Eq': n=r.randint(0,2); s=r.choice('xyz'); return f'Eq(n: {n}, t: str("{s}"))',('Eq',('n',n),('t',s))
    c=r.choice(['Num','Empty','Text']); x,v=value(r,'int' if c=='Num' else 'str'); return (f'Kind.{c}',('Kind',c)) if c=='Empty' else (f'Kind.{c}({x})',('Kind',c,v))
def shown(v,top=False):
    """What `print` writes. A text on its own has no quotes."""
    if v is None: return 'none'
    if isinstance(v,bool): return str(v).lower()
    if isinstance(v,(int,float)): return str(v)
    if isinstance(v,str): return v if top else f'"{v}"'
    if isinstance(v,list): return '['+', '.join(map(shown,v))+']'
    if v[0]=='char': return v[1] if top else f"'{v[1]}'"
    if v[0]=='Kind': return v[1]+(f'({shown(v[2])})' if len(v)>2 else '')
    return v[0]+'('+', '.join(f'{f}: {shown(x)}' for f,x in v[1:])+')'
def same(a,b):
    """`==`. Two `Eq` are equal if their numbers are."""
    if isinstance(a,list): return len(a)==len(b) and all(map(same,a,b))
    return a[1]==b[1] if isinstance(a,tuple) and a[0]=='Eq' else a==b

class List:
    """A list or a fixed array that can change. `at` is how the program writes it, and `ptr` says that it is behind a `&mut`."""
    def __init__(l,at,u,xs,fixed=False,ptr=False): l.at,l.u,l.xs,l.fixed,l.ptr=at,u,xs,fixed,ptr
class View:
    """A part of a list, or something that has one. `roots`: the lists that it leads to, and `gone` is what happened to one of them."""
    def __init__(v,at,u,xs,roots,use=None): v.at,v.u,v.xs,v.roots,v.gone,v.use=at,u,xs,roots,False,use or f'print({at})'
class Case:
    """A function, what it prints, and its twin."""
    def __init__(c,r,i):
        c.r=r; c.i=i; c.k=0; c.body=[]; c.out=[]; c.twin=None; c.lists=[]; c.views=[]; c.defs=''; u=r.choice(TYPES)
        ps=[]; pre=[]; args=[]; end=''
        for j in range(r.randint(1,3)):
            t=u if r.random()<.7 else r.choice(TYPES); n=r.randint(0,6); xs=[value(r,t) for _ in range(n)]; lit=f'[{", ".join(x for x,_ in xs)}]'; vs=[v for _,v in xs]; form=r.choice(['var','var','arr','arr','field','field2','map','nested','param','param','arrparam','boxed']); x=f'x{j}'; T=f'({t})' if t[-1]=='?' else t; T=t
            if form=='var': c.body.append(f'let mut {x}: [{T}] = {lit}'); c.lists.append(List(x,t,vs))
            elif form=='arr': c.body.append(f'let mut {x}: [{T}; {n}] = {lit}'); c.lists.append(List(x,t,vs,True))
            elif form in('field','field2'):   # two fields next to each other: a part of one doesn't keep the other from changing
                y=[value(r,t) for _ in range(3)]; c.defs+=f'struct H{i}_{j} {{ a: [{T}], n: int, b: [{T}; 3] }}\n'; c.body.append(f'let mut {x} = H{i}_{j}(a: {lit}, n: 1, b: [{", ".join(q for q,_ in y)}])')
                c.lists+=[List(x+'.a',t,vs),List(x+'.b',t,[v for _,v in y],True)]
            elif form=='map': c.body+=[f'let mut {x}: [str: [{T}]] = [:]',f'{x}[str("k")] = {lit}']; c.lists.append(List(x+'["k"]',t,vs))
            elif form=='nested': c.body.append(f'let mut {x}: [[{T}]] = [[], {lit}, []]'); c.lists.append(List(x+'[1]',t,vs))
            elif form=='boxed': c.body+=[f'let mut {x}o: [{T}] = {lit}',f'let {x} = &mut {x}o']; c.lists.append(List(x,t,vs,ptr=True))
            else: a=form=='arrparam'; ps.append(f'{x}: &mut [{T}{f"; {n}" if a else ""}]'); pre.append(f'let mut {x}: [{T}{f"; {n}" if a else ""}] = {lit}'); args.append('&mut '+x); end+=f'\nprint({x})'; c.lists.append(List(x,t,vs,a,True)); c.last=getattr(c,'last',[])+[c.lists[-1]]
        for _ in range(r.randint(4,12)): c.step()
        for v in c.views:
            if not v.gone and r.random()<.7: c.show(v)
        for l in c.lists:
            if not l.ptr: c.say(f'print({l.at})',shown(l.xs))
        c.text=c.defs+f'fn go{i}({", ".join(ps)}) {{\n'+'\n'.join(c.body)+'\n}\n'+f'fn all{i}() {{\n'+'\n'.join(pre+[f'go{i}({", ".join(args)})'])+end+'\n}\n'
        c.out+=[shown(l.xs) for l in getattr(c,'last',[])]
        if c.twin: c.twin=c.defs.replace(f'H{i}_',f'T{i}_')+f'fn twin{i}({", ".join(ps)}) {{\n'+'\n'.join(c.twin).replace(f'H{i}_',f'T{i}_')+'\n}\n'
    def name(c,x='v'): c.k+=1; return f'{x}{c.k}'
    def say(c,line,*out): c.body.append(line); c.out+=out
    def num(c,n,size,at,T=None):
        """The number `n`, written in some way. `size` is the length of the list at `at`. `T`: both ends of a range need the same type."""
        q=c.r.random(); T=T or c.r.choice(['int','usize'])
        if q<.15 and size-n in(0,1,2) and T=='usize': return f'{at}.len()'+(f' - {size-n}' if size>n else '')
        if q<.35: x=c.name('i'); c.body.append(f'let {x}: {T} = {n}'); return x
        return str(n)
    def ends(c,at,xs):
        n=len(xs); T=c.r.choice(['int','usize']); a=c.r.randint(0,n); b=c.r.randint(a,n); a=0 if c.r.random()<.3 else a; b=n if c.r.random()<.3 else b; ta='' if a==0 and c.r.random()<.7 else c.num(a,n,at,T); tb='' if b==n and c.r.random()<.7 else c.num(b,n,at,T); return a,b,ta,tb
    def source(c,u=None,part=False):
        """A list or a part: how to write it, its type, its items, and the lists it leads to. `part`: it has to be a `&[T]`. With '&',
        it can also be a pointer to a fixed array, in a place that says that it wants a `&[T]`."""
        q=[x for x in c.lists+[v for v in c.views if not v.gone and v.u]*2 if u in(None,x.u)]
        if not q: return None
        x=c.r.choice(q)
        if isinstance(x,View): return x.at,x.u,x.xs,x.roots
        return (x.at if not part else x.at+'[..]' if x.ptr or part!='&' or c.r.random()<.5 else '&'+x.at),x.u,x.xs,{x}
    def view(c,u=None):
        """A new part. It may need statements before it."""
        r=c.r; s=c.source(u)
        if not s: return None
        at,u,xs,roots=s; q=r.random(); a,b,ta,tb=c.ends(at,xs)
        if q<.55: return f'{at}[{ta}..{tb}]',u,xs[a:b],roots
        whole=c.source(u,q<.65 and '&' or True)
        if q<.65: return whole
        if q<.75: at,u,xs,roots=whole; a,b,ta,tb=c.ends(at.lstrip('&'),xs); return f'part({at}, {a}, {b})',u,xs[a:b],roots
        w=c.source(u,True)
        if q<.8: f=r.choice(['true','false']); return f'pick({whole[0]}, {w[0]}, {f})',u,(whole if f=='true' else w)[2],whole[3]|w[3]
        if q<.85: c.out.append(str(len(w[2]))); return f'left({whole[0]}, {w[0]})',u,whole[2],whole[3]
        if q<.9: return f'(yes() ? {whole[0]} : {w[0]})',u,whole[2],whole[3]|w[3]
        z=c.name('z'); b=r.randint(0,len(whole[2])); return f'if yes() {{ let {z} = {whole[0]}\n{z}[..{b}] }} else {{ {w[0]} }}',u,whole[2][:b],whole[3]|w[3]
    def step(c):
        r=c.r; before=len(c.out); op=r.choice(['view']*5+['maybe','fails','held','listed','opted','item','renew','renew']+['show']*2+['index','get','has','same','same','copy','loop','loop','join']+['change']*6)
        if op=='view' or op!='change' and not [v for v in c.views if not v.gone]:
            at,u,xs,roots=c.view(); v=c.name(); c.body.append(f'let mut {v}: &[{u}] = {at}'); c.views.append(View(v,u,xs,roots)); return
        if op=='change': return c.change()
        if op=='renew':   # a variable gets another part, maybe only in one branch
            v=r.choice([v for v in c.views if v.at[0]=='v' and v.u and '.' not in v.at and '[' not in v.at] or [None]); s=v and c.view(v.u)
            if not s or v.gone and r.random()<.5: del c.out[before:]; return   # a call in there would have printed something
            if v.gone or r.random()<.5: c.body.append(f'{v.at} = {s[0]}'); v.roots=s[3]; v.gone=False
            else: c.body.append(f'if yes() {{ {v.at} = {s[0]} }}'); v.roots=v.roots|s[3]
            v.xs=s[2]; return
        at,u,xs,roots=c.source(part=op in('fails','held','listed','opted','join') or op=='index' and r.random()<.5); n=len(xs); x=c.name()
        if op=='maybe':
            a,b=r.randint(0,n+1),r.randint(0,n+1); q=xs[a:b] if a<=b<=n else None
            if q is None or r.random()<.3: c.say(f'print({at}.slice({c.num(a,n,at)}, {b}))',shown(q))
            else: c.body.append(f'let mut {x}: &[{u}] = {at}.slice({c.num(a,n,at)}, {b}) else {{ return }}'); c.views.append(View(x,u,q,roots))
        elif op=='fails':
            m=r.randint(0,n+1); w=c.source(u,True); c.body.append(f'let mut {x}: &[{u}] = some({at}, {m}) else {w[0]}'); c.views.append(View(x,u,xs[:m] if m<=n else w[2],roots|w[3]))
        elif op=='held': c.defs+=f'struct S{c.i}_{c.k} {{ part: &[{u}], n: int }}\n'; c.body.append(f'let {x} = S{c.i}_{c.k}(part: {at}, n: 1)'); c.views.append(View(x+'.part',u,xs,roots))
        elif op=='listed':
            w=c.source(u,True); c.body.append(f'let mut {x} = [{at}, {w[0]}]'); a=[xs,w[2]]; roots=roots|w[3]
            if r.random()<.6: z=c.source(u,True); c.body.append(r.choice([f'{x}.push({z[0]})',f'keep(&mut {x}, {z[0]})'])); a.append(z[2]); roots=roots|z[3]
            j=r.randrange(len(a)); c.say(f'print({x}, {x}.len())',f'{shown(a)} {len(a)}'); c.views+=[View(f'{x}[{j}]',u,a[j],roots),View(x+'[1..]',None,a[1:],roots)]
        elif op=='opted': c.body+=[f'let {x}o: &[{u}]? = {at}',f'let mut {x}: &[{u}] = {x}o else {{ return }}']; c.views.append(View(x,u,xs,roots))
        elif op=='item' and n: j=r.randrange(n); c.body.append(f'let {x} = &{at}[{c.num(j,n,at)}]'); c.views.append(View('*'+x,None,xs[j],roots))
        elif op=='show': c.show(r.choice([v for v in c.views if not v.gone]))
        elif op=='index' and n: j=r.randrange(n); c.say(f'print({at}[{c.num(j,n,at)}], {at}.len(), {at}.is_empty())',f'{shown(xs[j],True)} {n} false')
        elif op=='get': j=r.randint(0,n+1); c.say(f'print([1].len(), {at}.get({c.num(j,n,at)}).is_none())',f'1 {str(j>=n).lower()}')
        elif op=='has':
            t,v=value(r,u); c.body.append(f'let {x}: {u} = {t}'); c.say(f'print({at}.contains({x if u in("int","u8","bool","float","char","int?") else "&"+x}))',str(any(same(v,y) for y in xs)).lower())
        elif op=='same':
            a,b=c.view(u),c.view(u); e=same(a[2],b[2]); no=r.random()<.3
            if '\n' in a[0]+b[0] or '?' in a[0]+b[0] or '&' in a[0]+b[0]: x,y=c.name(),c.name(); c.body+=[f'let {x}: &[{u}] = {a[0]}',f'let {y}: &[{u}] = {b[0]}']; a,b=[x],[y]
            c.say(f'print({a[0]} {"!=" if no else "=="} {b[0]})',str(e!=no).lower())
        elif op=='copy':
            if at[0]=='x' and '.' not in at and '[' not in at and [l for l in c.lists if l.at==at and l.ptr]: at+='[..]'
            v=c.view(u) if r.random()<.5 else None
            if v and re.fullmatch(r'[\w.\[\]" -]*',v[0]): at,u,xs,roots=v
            else: del c.out[before:]
            c.body.append(f'let mut {x}: [{u}] = {at}[..].copy()'); c.lists.append(List(x,u,list(xs)))
        elif op=='loop':
            v=c.view(u)
            if '\n' in v[0] or '?' in v[0]: del c.out[before:]; return
            j=r.randint(0,3); how=r.choice(['','','break','continue']); c.body+=[f'let mut {x} = 0',f'for y in {v[0]} {{',f'{x} += 1']+[f'if {x} == {j} {{ {how} }}']*(how in('break','continue'))+['print(y)','}']
            for m,y in enumerate(v[2]):
                if how=='break' and m+1==j: break
                if how=='continue' and m+1==j: continue
                c.out.append(shown(y,True))
        elif op=='join' and u=='str': c.say(f'print({at}.join("-"))','-'.join(xs))
        elif op=='join' and u=='int': c.say(f'print(sum({at}))',str(sum(xs)))
    def show(c,v): c.say(v.use,shown(v.xs,True) if v.at[0]=='*' else shown(v.xs))
    def change(c):
        """Change a list. No part of it can be used after that, and the twin does it."""
        r=c.r; l=r.choice(c.lists); n=len(l.xs); x,v=value(r,l.u); at=l.at; star='*'+at if l.ptr else at.replace('["k"]','[str("k")]'); j=r.randrange(n) if n else 0; ops=['all','each']+['set','swap']*bool(n)+['push','push','pop','reverse','insert','clear','truncate','append','mine']*(not l.fixed); op=r.choice(ops)
        if op=='all':
            if l.fixed: ys=[value(r,l.u) for _ in range(n)]
            else: ys=[value(r,l.u) for _ in range(r.randint(0,4))]
            c.body.append(f'{star} = [{", ".join(y for y,_ in ys)}]'); l.xs=[y for _,y in ys]
        elif op=='each':
            if l.u!='int': return
            c.body.append(f'for y in &mut {star} {{ *y += 1 }}'); l.xs=[y+1 for y in l.xs]
        elif op=='set': c.body.append(f'{at}[{c.num(j,n,at)}] = {x}'); l.xs=l.xs[:]; l.xs[j]=v
        elif op=='swap': i=r.randrange(n); c.body.append(f'{at}.swap({i}, {j})'); l.xs=l.xs[:]; l.xs[i],l.xs[j]=l.xs[j],l.xs[i]
        elif op=='reverse': c.body.append(f'{at}.reverse()'); l.xs=l.xs[::-1]
        elif op=='push': c.body.append(f'{at}.push({x})'); l.xs=l.xs+[v]
        elif op=='pop': c.body.append(f'{at}.pop()'); l.xs=l.xs[:-1]
        elif op=='insert': j=r.randint(0,n); c.body.append(f'{at}.insert({c.num(j,n,at)}, {x})'); l.xs=l.xs[:j]+[v]+l.xs[j:]
        elif op=='clear': c.body.append(f'{at}.clear()'); l.xs=[]
        elif op=='truncate': j=r.randint(0,n); c.body.append(f'{at}.truncate({j})'); l.xs=l.xs[:j]
        elif op=='append':
            s=c.source(l.u)
            if l in s[3] and s[0]!=l.at: return   # `xs.append(v.copy())` is refused if `v` is a part of `xs`
            c.body.append(f'{at}.append({s[0]}[..].copy())'); l.xs=l.xs+s[2]
        else:   # the new list is made from a part of the old one
            a,b,ta,tb=c.ends(at,l.xs); c.body.append(f'{star} = {at}[{ta}..{tb}].copy()'); l.xs=l.xs[a:b]
        for v in c.views:
            if l in v.roots: v.gone=True
        q=[v for v in c.views if v.gone and l in v.roots]
        if q and (not c.twin or r.random()<.3): c.twin=c.body+[r.choice(q).use]
        elif not c.twin and r.random()<.3: c.end()
    def end(c):
        """A twin where the list of a part moves or ends before the part is used, or where an item is changed while a part is made."""
        r=c.r; k=[l for l in c.lists if l.xs]
        if k and r.random()<.35: l=r.choice(k); x,_=value(r,l.u); c.twin=c.body+[f'let changed = &mut {l.at}[0]',f'print({l.at}[{r.choice(["..","0..","..1"])}].len())',f'*changed = {x}']; return
        q=[v for v in c.views if not v.gone and v.u and re.fullmatch(r'v\d+',v.at)]; l=[l for l in c.lists if re.fullmatch(r'\w+',l.at) and not l.ptr]
        if not q or not l: return
        v=r.choice(q); t=[x for x in l if x in v.roots and not (x.fixed and x.u in('int','u8','bool','float','char','int?'))]   # such an array is copied
        if t and r.random()<.5: c.twin=c.body+[f'let away = {t[0].at}',v.use]
        elif [1 for x in c.body if x.startswith(f'let mut {v.at}:')]: x,_=value(r,v.u); c.twin=c.body+[f'{{ let short: [{v.u}] = [{x}]',f'{v.at} = short[..] }}',v.use]

def pointers(r,i):
    """A list whose items are pointers. What comes out of a part of it can stay longer than the list, and keeps the data that it
    points at locked. The twin changes that data too early."""
    kind=r.choice(['list','text','item','ref']); u={'list':'[int]','text':'str','item':'Item','ref':'[int]'}[kind]; P={'list':'&[int]','text':'&str','item':'&Item','ref':'&[int]'}[kind]; I='Ref' if kind=='ref' else P
    m=r.randint(1,3); data=[value(r,u) for _ in range(m)]; b=[f'let mut d{k}: {u} = {x}' for k,(x,_) in enumerate(data)]; b.append(f'let other: {u} = {value(r,u)[0]}'); has=[r.randrange(m) for _ in range(r.randint(1,4))]
    lit='['+', '.join(f'Ref(a: &d{k}, n: 1)' if kind=='ref' else f'&d{k}' for k in has)+']'; x=r.randrange(len(has)); y=r.randint(x+1,len(has)); j=r.randrange(y-x); d=has[x+j]; dot='.a' if kind=='ref' else ''; fixed=r.random()<.3
    way=r.choice(['index','index','loop','call','copy','last','slice']); part=f'ps[{x}..{y}]'; get=[f'let mut ps: [{I}{f"; {len(has)}" if fixed else ""}] = {lit}']
    if r.random()<.6: get.append(f'let v = {part}'); part=r.choice(['v','v','v[..]','v[0..]'])
    if way=='index': get.append(f'p = {part}[{j}]{dot}')
    if way=='call': get.append(f'p = nth_{kind}({part}, {j})')
    if way=='copy': get+=[f'let c = {part}[..].copy()',f'p = c[{j}]{dot}']
    if way=='last': d=has[y-1]; get.append(f'for z in {part} {{ p = z{dot} }}')
    if way=='slice': get+=[f'let c = {part}.slice({j}, {j+1}) else {{ return }}',f'p = c[0]{dot}']
    if way=='loop': get.append(f'for z in {part} {{ kept.push(z{dot}) }}')
    if not fixed and r.random()<.5: get.append(r.choice(['ps.clear()','ps = []','ps.pop()']))
    b+=[f'let mut p: {P} = &other',f'let mut kept: [{P}] = []']+(['{',*get,'}'] if r.random()<.5 else get); p=f'kept[{j}]' if way=='loop' else 'p'; new,after=value(r,u); change=f'd{d} = {new}'
    text='\n'.join(b+[f'print({p})',change,f'print(d{d})']); early=r.choice([change,f'let away = d{d}']); twin='\n'.join(b+[early,f'print({p})'])
    return f'fn all{i}() {{\n{text}\n}}\n',[shown(data[d][1],True),shown(after,True)],f'fn twin{i}() {{\n{twin}\n}}\n'

def temps(r,i):
    """Parts of a new list whose items close. They close at the end of the statement, in order, or after the loop."""
    b=[]; out=[]; shut=lambda n,m: out.extend(f'close {n+j}' for j in range(m))
    for _ in range(r.randint(2,5)):
        n=r.randint(1,90); m=r.randint(1,4); x=r.randint(0,m); y=r.randint(x,m); ty='' if y==m and r.random()<.5 else y; at=f'logs({n}, {m})[{x}..{ty}]'; t=sum(range(n+x,n+y)); k=r.choice(['print','loop','break','slice','block','if','let','twice'])
        if k=='print': b.append(f'print(total({at}))'); out.append(str(t)); shut(n,m)
        if k=='let': b+=[f'let t{len(b)} = total({at}) + 1',f'print(t{len(b)})']; shut(n,m); out.append(str(t+1))
        if k=='twice': b.append(f'print(total({at}), {at}.len(), "end")'); out.append(f'{t} {y-x} end'); out+=[f'close {n+j}' for _ in (0,1) for j in range(m)]
        if k=='loop': b.append(f'for x in {at} {{ print("in", x.n) }}'); out+=[f'in {z}' for z in range(n+x,n+y)]; shut(n,m)
        if k=='break': b.append(f'for x in {at} {{ print("in", x.n)\nbreak }}'); out+=[f'in {n+x}']*(y>x); shut(n,m)
        if k=='slice': z=r.randint(0,m+2); b.append(f'print(logs({n}, {m}).slice({x}, {z}).is_none())'); out.append(str(not x<=z<=m).lower()); shut(n,m)
        if k=='block': b.append(f'{{ let ds = logs({n}, {m})\nlet p = ds[{x}..{ty}]\nlet q = p[..]\nprint(p.len(), total(q)) }}'); out.append(f'{y-x} {t}'); shut(n,m)
        if k=='if': b.append(f'if {at}.len() == {y-x} {{ print("yes") }}'); shut(n,m); out.append('yes')
    return f'fn all{i}() {{\n'+'\n'.join(b)+'\n}\n',out

def kernel(r,i):
    """A loop that changes a list and also reads parts of it."""
    n=r.randint(3,9); xs=[r.randint(-9,9) for _ in range(n)]; form=r.choice(['list','array','field','local']); at={'list':'xs','array':'xs','field':'self.xs','local':'xs'}[form]; start=xs[:]
    c=[r.randint(1,3) for _ in range(3)]
    spots=[('i',lambda i:i),(f'{n-1} - i',lambda i:n-1-i),(f'(i * {c[0]} + {c[1]}) % {n}',lambda i:(i*c[0]+c[1])%n),('0',lambda i:0),(f'{n-1}',lambda i:n-1)]; lines=[]; acts=[]; names=[]
    for k in range(r.randint(2,5)):
        s,f=r.choice(spots); q=r.random(); g=r.choice(names) if names and r.random()<.8 else None
        if q<.5 or not names:
            how=r.choice(['from','upto','one','whole','sub','sum']); v=f'v{k}'; names.append(v)
            e={'from':f'{at}[{s}..][0]','upto':f'{at}[..{s} + 1][{s}]','one':f'{at}[{s}..{s} + 1][0]','whole':f'{at}[..][{s}]','sub':f'{at}[{s}..][..1][0]','sum':f'sum({at}[{s}..])'}[how]
            if r.random()<.5: lines+=[f'let p{k} = {e[:e.rindex("[")]}' if how!='sum' else f'let p{k} = {at}[{s}..]',f'let {v} = p{k}'+(e[e.rindex('['):] if how!='sum' else '[..].len() as int + sum(p%d)'%k)]; extra=how=='sum'
            else: lines.append(f'let {v} = {e}'); extra=False
            acts.append(lambda i,E,f=f,v=v,how=how,extra=extra: E.__setitem__(v,sum(xs[f(i):])+(n-f(i) if extra else 0) if how=='sum' else xs[f(i)]))
        elif q<.8: k2=r.choice([2,3,-1]); lines.append(f'{at}[{s}] = ({at}[{s}] * {k2} + {g or 7}) % 1009'); acts.append(lambda i,E,f=f,g=g,k2=k2: xs.__setitem__(f(i),rem(xs[f(i)]*k2+(E[g] if g else 7),1009)))
        elif q<.9: lines.append(f'{at}[{s}] += {g or 1}'); acts.append(lambda i,E,f=f,g=g: xs.__setitem__(f(i),xs[f(i)]+(E[g] if g else 1)))
        else: lines.append(f't = (t * 3 + {g or 1}) % 10007'); acts.append(lambda i,E,g=g: E.__setitem__('t',rem(E['t']*3+(E[g] if g else 1),10007)))
    lines.append(f't = (t * 5 + {names[-1]}) % 10007'); last=names[-1]; acts.append(lambda i,E: E.__setitem__('t',rem(E['t']*5+E[last],10007)))
    body='let mut t = 0\n'+f'for i in 0..{r.choice([str(n),at+".len()"])} {{\n'+'\n'.join(lines)+'\n}\n'; E={'t':0}
    for j in range(n):
        for a in acts: a(j,E)
    lit='['+', '.join(map(str,start))+']'; T=f'[int; {n}]' if form=='array' or r.random()<.5 and form in('field','local') else '[int]'
    if form=='field': text=f'struct K{i} {{ xs: {T}\nfn turn(&mut self) -> int {{\n{body}return t\n}} }}\nfn all{i}() {{ let mut k = K{i}(xs: {lit})\nlet t = k.turn()\nprint(t, k.xs) }}\n'
    elif form=='local': text=f'fn all{i}() {{ let mut xs: {T} = {lit}\n{body}print(t, xs) }}\n'
    else: text=f'fn turn{i}(xs: &mut {T}) -> int {{\n{body}return t\n}}\nfn all{i}() {{ let mut xs: {T} = {lit}\nlet t = turn{i}(&mut xs)\nprint(t, xs) }}\n'
    return text,[f"{E['t']} {shown(xs)}"]
def rem(a,b): return a%b if a>=0 else -(-a%b)   # `%` in Kraken has the sign of its left side

def stop(r):
    """A program that has to stop, because the list has no such part."""
    n=r.randint(0,6); a,b=r.choice([(r.randint(0,n),n+r.randint(1,3)),(n+1,n+2),(r.randint(1,n+1),0),(-1,n),(0,-1),(0,2**40),(n+1,None),(-2,None)]); lit='['+', '.join('5'*n)+']'
    pre=r.choice([f'let xs: [int] = {lit}',f'let xs: [int; {n}] = {lit}',f'let ys: [int] = {lit}\nlet xs = ys[..]',f'let ys: [int] = [1, {", ".join("5"*n+"1")}]\nlet xs = ys[1..{n+1}]'])
    if a==0 and b in(None,n): b=n+1
    use=r.choice([f'let v = xs[a..{"" if b is None else "b"}]\nprint(v.len())',f'print(xs[a..{"" if b is None else "b"}].len())',f'for x in xs[a..{"" if b is None else "b"}] {{ print(x) }}'])
    is_inside=0<=a<=n and (b is None or 0<=b<=n); end,dots=n if b is None else b,'..'
    if b is not None and r.random()<.4: b=end=b-1; dots='..='; is_inside=is_inside and b>=0; use=use.replace('..b]','..=b]')
    why=f'list part starts at {a}, but ends at {end}' if is_inside else f'list part out of bounds: {a}{dots}{end}, len {n}'
    return f'fn main() {{\n{pre}\nlet a: int = {a}\nlet b: int = {b or 0}\nprint(xs.len())\n{use}\nprint("went on")\n}}\n',str(n),why

def built(b,name,text,flags):
    """Compile a program and run it. Gives the result and what is wrong."""
    open(name+'.kr','w').write(text); q,wrong=ask(K,'emit-c',name+'.kr')
    if wrong or q.returncode: return None,wrong or f'REFUSED {name}.kr '+q.stderr[:400]
    open(name+'.c','w').write(q.stdout); exe=b+flags[0]; c=subprocess.run(CC+flags[1]+[name+'.c','-o',exe,'-lm'],capture_output=True,text=True)
    return (None,f'CLANG {name}.c '+c.stderr[:300]) if c.returncode else run(exe)
def one(seed):
    r=random.Random(seed); b=f'{D}{seed}'; cases=[]; twins=[]
    for i in range(N):
        if i<N-6: c=Case(r,i); cases.append((c.text,c.out)); twins+=[c.twin]*bool(c.twin)
        elif i<N-4: text,out,twin=pointers(r,i); cases.append((text,out)); twins.append(twin)
        else: cases.append((kernel if i<N-1 else temps)(r,i))
    want=[x for i,(_,o) in enumerate(cases) for x in [f'@{i}']+o]; text=TOP+''.join(t for t,_ in cases)+'fn main() {\n'+''.join(f'print("@{i}")\nall{i}()\n' for i in range(N))+'}\n'
    for flags in WAYS:
        g,wrong=built(b,b,text,flags)
        if wrong: return seed,0,wrong
        if g.returncode or g.stderr: return seed,0,f'MEMORY OR STOP {b}.kr {flags[0]} ended with {g.returncode}: '+g.stderr[:400]
        got=g.stdout.split('\n')[:-1]
        if got!=want:
            j=next((j for j,(x,y) in enumerate(zip(got,want)) if x!=y),min(len(got),len(want))); at=[x for x in want[:j+1] if x[0:1]=='@'][-1:]
            return seed,0,f'WRONG OUTPUT {b}.kr {flags[0]} in {at} line {j}: got {got[j:j+1]}, not {want[j:j+1]}'
    text,first,why=stop(r); s=b+'_stop'; g,wrong=built(s,s,text,WAYS[0])
    if wrong: return seed,0,wrong
    if g.returncode==0 or why not in g.stderr or g.stdout!=first+'\n': return seed,0,f'DID NOT STOP RIGHT {s}.kr: {why!r} is not in {g.stderr[:200]!r}'
    # Every twin needs an error of its own.
    t=b+'_twins'; at=[]; text=TOP
    for x in twins: a=text.count('\n')+1; text+=x; at.append((a,text.count('\n')))
    open(t+'.kr','w').write(text+'fn main() { }\n'); q,wrong=ask(K,'check',t+'.kr')
    if wrong: return seed,0,wrong
    errors=[(m[1],int(m[2])) for m in re.finditer(r'^error: (.*)\n *--> .*?:(\d+):\d+',q.stderr,re.M)]
    odd=[e for e,_ in errors if not re.search(r'borrow|moved',e)]
    if odd: return seed,0,f'ANOTHER ERROR {t}.kr {odd[0]}'
    for a,z in at:
        if not any(a<=l<=z for _,l in errors): return seed,0,f'ACCEPTED TWIN {t}.kr:{a}-{z} uses a part of a list that has changed'
    for e in('.kr','.c','','_fast','_stop.kr','_stop.c','_stop','_twins.kr'): os.path.exists(b+e) and os.remove(b+e)
    return seed,len(twins),''
bad=refused=0
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,n,wrong in ex.map(one,range(SEED,SEED+COUNT)):
        bad+=bool(wrong); refused+=n
        if wrong: print(sd,wrong)
print(f'{(COUNT-bad)*N} of {COUNT*N} functions right; {refused} twins refused; {bad} programs with a problem')
