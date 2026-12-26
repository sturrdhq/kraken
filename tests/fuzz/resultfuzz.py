"""Do loops and list literals give the right result? Random functions with loops over lists of numbers, texts of bytes, structs, rows
and arrays, with loops in loops, and with lists that are written out (`[1, a, { a += 1; a }]`). Python works out what each one prints
and returns, and if it panics, with which index. Half of the programs run as a debug build, and half as a release build. This finds
mistakes in how the compiler rewrites loops and builds lists, where nothing goes wrong with the memory.
Usage: resultfuzz.py <kraken> <out> <seed> <count> [-v], with 30 functions for each of `count`."""
import collections,concurrent.futures as cf,os,random,re,subprocess,sys
from ask import ask,run
from jobs import JOBS
HEAD='''struct P { a: int, b: int, ok: bool }
struct H { l: [int], n: int, k: int }
fn total(l: &[int]) -> int { let mut t = 0
for x in l { t = (t + x) % 1009 }
return t }
fn put(l: &mut [int], i: int, v: int) { l[i] = v }
fn grow(l: &mut [int], v: int) { l.push(v) }
fn up(x: &mut int, v: int) { *x = (*x + v) % 1009 }
fn next(x: &mut int, v: int) -> int { *x = (*x + v) % 1009
return *x }
fn show(l: &[P]) { for w in l { print(w.a, w.b, w.ok) } }
'''
class Panic(Exception): pass
class Skip(Exception): """The function runs too long, or its numbers get too big."""
class Leave(Exception): pass
class Break(Leave): pass
class Next(Leave): pass
class Return(Leave): """`return a`"""
class Out(Return): """`return b`"""
KR={'int':'int','u8':'u8','float':'float','bool':'bool','P':'P','row':'[int]'}
def num(x):
    if abs(x)>1<<60: raise Skip
    return x
def real(x):
    if x and not 1e-3<abs(x)<1e9 or str(x)=='-0.0': raise Skip
    return x
def rem(x,y):
    if y==0: raise Panic('remainder by zero')
    return x-y*div(x,y)
def div(x,y):
    if y==0: raise Panic('division by zero')
    return abs(x)//abs(y)*(1 if (x<0)==(y<0) else -1)
def at(l,i):
    if not 0<=i<len(l): raise Panic(f'index {i%2**64}, len {len(l)}')
    return i
def shown(x):
    if x is None: return 'none'
    if isinstance(x,bool): return 'true' if x else 'false'
    if isinstance(x,float): return str(int(x)) if x==int(x) else repr(x)
    return '['+', '.join(map(shown,x))+']' if isinstance(x,list) else str(x)
class List:
    """`how`: `ref` and `mut` are pointers, and `own` is a list in a variable or a field. An array has a `size`. `ready` works out
    an index that is part of the place, and gives a function for the rest: a write looks at the list after its new value is there."""
    def __init__(l,text,item,how,get,size=None,ready=None): l.text,l.item,l.how,l.get,l.size=text,item,how,get,size; l.ready=ready or (lambda E:lambda:get(E))
    def lend(l,mut): return l.text if l.how!='own' else ('&mut ' if mut else '&')+l.text
class Case:
    """Every expression is its text and a function that works it out from the variables, and a statement is its lines and a function
    that does the same."""
    def __init__(g,r):
        g.r=r; g.k=0; g.ints=['a','b','c']; g.fixed=['n']; g.bools=['p','q']; g.floats=['x']; g.idx=[]; g.shut=set(); g.still=set(); g.loops=0; g.left=5; var=lambda n: lambda E:E[n]
        kinds=[('xs','int','ref'),('ys','int','mut'),('ls','int','own'),('zs','u8','mut'),('fs','float','mut'),('bs','bool','own'),('ws','P','mut'),('rows','row','mut')]
        g.lists=[List(n,t,h if h=='ref' or r.random()<.75 else r.choice(['mut','own']),var(n)) for n,t,h in kinds if n in('xs','ys') or r.random()<.45]
        if r.random()<.35: g.lists.append(List('h.l','int','own',lambda E:E['h'][0]))
        for n,t in('as_','int'),('at_','float'),('ab_','bool'):
            if r.random()<(.3 if t=='int' else .12): g.lists.append(List(n,t,r.choice(['own','own','mut']),var(n),r.choice([0,1,2,3,4,5,8,9])))
        g.params=list(g.lists)
    def new(g,x): g.k+=1; return f'{x}{g.k}'
    def open(g,item,write=False,grow=False): return [l for l in g.lists if l.item==item and l.text not in g.shut and not(write and (l.how=='ref' or l.text in g.still)) and not(grow and l.size is not None)]
    def length(g,l): return f'{l.text}.len() as int',lambda E:len(l.get(E))
    # Numbers and conditions
    def int_(g,d=0):
        r=g.r; k=r.random()
        if k<.25 or d>2: n=r.choice(g.ints+g.fixed); return n,lambda E:E[n]
        if k<.38: v=r.randint(-3,9); return str(v),lambda E:v
        if k<.48 and g.idx: return r.choice(g.idx)
        if k<.68 and (q:=g.open('int')): l=r.choice(q); return g.item(l)
        if k<.72 and (q:=g.open('u8')): t,f=g.item(r.choice(q)); return f'({t} as int)',f
        if k<.77 and (q:=g.open('P')): t,f=g.item(r.choice(q)); j=r.choice([0,1]); return f'{t}.{"ab"[j]}',lambda E:f(E)[j]
        if k<.79: t,f=g.length(r.choice([l for l in g.lists if l.text not in g.shut] or [List('[1]','int','own',lambda E:[1])])); return f'({t})',f
        if k<.805 and (q:=g.open('int',grow=True)): l=r.choice(q); return f'total({l.lend(0)})',lambda E:total(l.get(E))
        if k<.82 and d<2:
            n=r.choice([1,2,3,3,4]); (t,f),(u,h)=g.lit('int',n,False),g.int_(2)
            return (f'{t}[({u}).abs() % {n}]',lambda E:(lambda x:x[rem(abs(h(E)),n)])(f(E))) if r.random()<.6 else (f'total(&{t})',lambda E:total(f(E)))
        if k<.845 and (q:=g.open('row')): return g.item(g.row(r.choice(q)))
        (t,f),(u,h)=g.int_(d+1),g.int_(d+1)
        if k<.86: m=r.choice(['min','max']); return f'({t}).{m}({u})',lambda E,m=min if m=='min' else max:m(f(E),h(E))
        if k<.89: c,w=g.bool_(d+1); return f'({c} ? {t} : {u})',lambda E:f(E) if w(E) else h(E)
        if k<.92: v=r.choice([2,3,7]); o=r.choice('/%'); return f'({t} {o} {v})',lambda E:(div if o=='/' else rem)(f(E),v)
        o=r.choice('++-*'); go={'+':lambda x,y:x+y,'-':lambda x,y:x-y,'*':lambda x,y:x*y}[o]
        return f'(({t} {o} {u}) % 1009)',lambda E:rem(num(go(f(E),h(E))),1009)
    def where(g,l):
        """An index for the list `l`. It is often in the list."""
        r=g.r; k=r.random(); n,m=g.length(l)
        if g.idx and k<.62: return r.choice(g.idx[-2:])
        if g.idx and k<.72: (t,f),v=r.choice(g.idx),r.choice([1,1,2]); o=r.choice('+-'); return f'{t} {o} {v}',lambda E:f(E)+(v if o=='+' else -v)
        if g.idx and k<.78: t,f=r.choice(g.idx); return f'{n} - 1 - {t}',lambda E:m(E)-1-f(E)
        if k<.86 or not g.idx and k<.97: v=r.choice([0,0,1,2]); return str(v),lambda E:v
        t,f=g.int_(2); return f'({t}).abs() % ({n})',lambda E:rem(abs(f(E)),m(E))
    def row(g,l):
        t,f=g.where(l); pick=lambda x,i:x[at(x,i)]
        return List(f'{l.text}[{t}]','int','own',lambda E:pick(l.get(E),f(E)),ready=lambda E:(lambda i:lambda:pick(l.get(E),i))(f(E)))
    def item(g,l): t,f=g.where(l); return f'{l.text}[{t}]',lambda E:(lambda x:x[at(x,f(E))])(l.get(E))
    def float_(g,d=0):
        r=g.r; k=r.random()
        if k<.35: n=r.choice(g.floats); return n,lambda E:E[n]
        if k<.65 and (q:=g.open('float')): return g.item(r.choice(q))
        if k<.75 or d>1: v=r.randint(-4,9)+.5; return str(v),lambda E:v
        (t,f),(u,h)=g.float_(d+1),g.float_(d+1); o=r.choice('+-m*')
        if o=='m': return f'({t}).max({u})',lambda E:max(f(E),h(E))
        if o=='*': return f'({t} * 0.5)',lambda E:real(f(E)*.5)
        return f'({t} {o} {u})',lambda E:real(f(E)+h(E) if o=='+' else f(E)-h(E))
    def bool_(g,d=0):
        r=g.r; k=r.random()
        if k<.15: n=r.choice(g.bools); return n,lambda E:E[n]
        if k<.25 and (q:=g.open('bool')): return g.item(r.choice(q))
        if k<.35 and (q:=g.open('P')): t,f=g.item(r.choice(q)); return f'{t}.ok',lambda E:f(E)[2]
        if k<.45 and d<2: (t,f),(u,h)=g.bool_(d+1),g.bool_(d+1); o=r.choice(['&&','||']); return f'({t} {o} {u})',(lambda E:f(E) and h(E)) if o=='&&' else lambda E:f(E) or h(E)
        if k<.5 and d<2: t,f=g.bool_(d+1); return f'!({t})',lambda E:not f(E)
        a=g.float_ if k<.6 else g.int_; (t,f),(u,h)=a(1),a(1); o=r.choice(['<','>','<=','>=','==','!=']); cmp={'<':lambda x,y:x<y,'>':lambda x,y:x>y,'<=':lambda x,y:x<=y,'>=':lambda x,y:x>=y,'==':lambda x,y:x==y,'!=':lambda x,y:x!=y}[o]
        return f'{t} {o} {u}',lambda E:cmp(f(E),h(E))
    # Lists that are written out
    def lit(g,item,n=None,steps=True):
        """A new list. All items are plain values, or some of them are worked out. With `steps`, an item can also change a variable
        or leave the loop, before the next item is worked out. The items often use the same variable, so their order matters."""
        r=g.r; same=r.choice(g.ints); pick=lambda: same if r.random()<.75 else r.choice(g.ints); n=r.choice([0,1,1,2,2,3,3,4,5,8,17]) if n is None else n; plain=r.random()<.35
        def one(d):
            k=r.random()
            if plain or k<.45:
                v={'int':lambda:r.choice([r.randint(-9,40),r.randint(-9,40),0,-1]),'u8':lambda:r.randint(0,255),'float':lambda:r.randint(-9,40)+.5,'bool':lambda:r.random()<.5,'int?':lambda:r.choice([None,r.randint(-9,40)])}.get(item)
                if v: v=v(); return shown(v),lambda E:v
            if item=='P': (t,f),(u,h),(w,o)=one_('int'),one_('int'),one_('bool'); return f'P(a: {t}, b: {u}, ok: {w})',lambda E:[f(E),h(E),o(E)]
            if item=='row': return g.lit('int',None,steps)
            return one_('int' if item=='int?' else item)
        def one_(T):
            k=r.random() if steps else 1; make={'int':g.int_,'float':g.float_,'bool':g.bool_,'u8':g.byte}[T]; t,f=make() if T=='u8' else make(1)
            if k<.25:
                x=pick(); v=r.randint(1,9); step=lambda E:E.__setitem__(x,rem(num(E[x]+v),1009))
                if T=='int' and r.random()<.5: return f'next(&mut {x}, {v})',lambda E:(step(E),E[x])[1]
                if T=='int' and r.random()<.5: return f'{{ {x} = ({x} + {v}) % 1009; {x} }}',lambda E:(step(E),E[x])[1]
                return f'{{ {x} = ({x} + {v}) % 1009; {t} }}',lambda E:(step(E),f(E))[1]
            if k<.45 and T=='int': x=pick(); return x,lambda E:E[x]
            if k<.5 and g.loops:
                c,w=g.bool_(1); y,x=r.choice([('break',Break),('continue',Next),('return b',Out)])
                def go(E):
                    if w(E): raise x
                    return f(E)
                return f'if {c} {{ {y} }} else {{ {t} }}',go
            return t,f
        q=[one(0) for _ in range(n)]; return '['+', '.join(t for t,_ in q)+']',lambda E:[f(E) for _,f in q]
    def fresh(g):
        """A list in a new variable, or a new list in an old one."""
        r=g.r; k=r.random()
        if k<.45 and (q:=[l for t in('int','int','u8','float','bool','P','row') for l in g.open(t,True)]):
            l=r.choice(q); t,f=g.lit(l.item,l.size); return [f'{"*" if l.how=="mut" else ""}{l.text} = {t}'],lambda E:(lambda v:l.get(E).__setitem__(slice(None),v))(f(E))
        if k<.55:
            n=g.new('o'); t,f=g.lit('int?'); x=r.choice(g.ints); i=r.choice([0,0,1,2]); some=t!='[]' and r.random()<.7; u,h=g.int_(1)
            def go(E):
                E[n]=v=f(E); E['out'].append(shown(v))
                if some and i<len(v): E[x]=num(E[x]+(h(E) if v[i] is None else v[i]))
            return [f'let {n}: [int?] = {t}',f'print({n})',*([f'if {i} < {n}.len() as int {{ {x} += ({n}[{i}] else {u}) }}'] if some else [])],go
        if k<.62:   # texts with characters that mean something in C
            n=g.new('s'); q=[''.join(r.choices(['??=','??/','??(','??!','?','"','\\','%d','//','/*',"'",'a','b ','1'],k=r.randint(1,5))) for _ in range(r.choice([1,2,3]))]; i=r.randrange(len(q)); w=['"'+x.replace('\\','\\\\').replace('"','\\"')+'"' for x in q]
            return [f'let {n} = [{", ".join(w)}]',f'print({n}, {n}[{i}].len(), {w[-1]})',f'print({n}[{i}])'],lambda E:E['out'].extend([f'[{", ".join(w)}] {len(q[i])} {q[-1]}',q[i]])
        T=r.choice(['int','int','int','u8','float','bool','P','row']); size=r.choice([None,None,0,1,2,3,4,7]) if T!='row' else None; t,f=g.lit(T,size); n=g.new('l'); kind=KR[T]
        kind=f': [{kind}]' if size is None else f': [{kind}; {size}]'
        if size is None and T in('int','float','bool','P') and t!='[]' and r.random()<.5: kind=''
        g.lists.append(List(n,T,'own',lambda E:E[n],size)); return [f'let mut {n}{kind} = {t}'],lambda E:E.__setitem__(n,f(E))
    # Statements
    def body(g,d,n=None,first=()):
        """Statements in braces. The variables that they make end there."""
        old=[list(x) for x in(g.ints,g.floats,g.lists,g.idx,g.fixed)]; q=[*first,*(g.stmt(d) for _ in range(n or g.r.choice([1,1,2,2,3])))]; g.ints,g.floats,g.lists,g.idx,g.fixed=old
        def go(E):
            for _,f in q: f(E)
        return ['    '+l for ls,_ in q for l in ls],go
    def set_(g,n,make):
        t,f=make(); return [f'{n} = {t}'],lambda E:E.__setitem__(n,f(E))
    def write(g,l):
        """An item of the list `l` gets a new value."""
        r=g.r; w,at_=g.where(l); T=l.item
        if T=='P':
            j=r.choice([0,1,2]); t,f=g.bool_() if j==2 else g.int_()
            def go(E): i=at_(E); v=f(E); x=l.get(E); x[at(x,i)][j]=v
            return [f'{l.text}[{w}].{["a","b","ok"][j]} = {t}'],go
        if T=='row': return g.with_row(l) if r.random()<.6 else g.write(g.row(l))
        t,f={'int':g.int_,'float':g.float_,'bool':g.bool_}.get(T,g.byte)()
        if T=='int' and r.random()<.3:
            def go(E): x=l.get(E); i=at(x,at_(E)); x[i]=num(x[i]+f(E))   # it looks at the item first
            return [f'{l.text}[{w}] += {t}'],go
        def go(E): y=l.ready(E); i=at_(E); v=f(E); x=y(); x[at(x,i)]=v
        return [f'{l.text}[{w}] = {t}'],go
    def byte(g): t,f=g.int_(1); return f'(({t}) % 50 + 50) as u8',lambda E:rem(f(E),50)+50
    def with_row(g,l=None,d=1):
        """A pointer to a row, or to a struct in a list, and statements that use it."""
        r=g.r; q=g.open('row',True)+g.open('P',True); l=l or (r.choice(q) if q else None)
        if not l: return g.stmt(0)
        w,at_=g.where(l); n=g.new('r'); g.shut.add(l.text); old=list(g.lists)
        if l.item=='row': g.lists.append(List(n,'int','mut',lambda E:E[n])); b,run_=g.body(d,first=[g.loop(1)] if g.left>0 and r.random()<.6 else ())
        else: b,run_=g.body(d,first=[g.fields(n)])
        g.shut.discard(l.text); g.lists=old
        def go(E): x=l.get(E); E[n]=x[at(x,at_(E))]; run_(E)
        return ['{',f'    let {n} = &mut {l.text}[{w}]',*b,'}'],go
    def fields(g,n):
        """Sometimes change a field of the struct that `n` points at."""
        r=g.r; j=r.choice([0,1]); c,w=r.choice([(f'{n}.ok',lambda E:E[n][2]),(f'{n}.{"ab"[1-j]} > {(v:=r.randint(0,20))}',lambda E:E[n][1-j]>v)]); t,f=g.int_(1); o=r.choice(['','+'])
        def go(E):
            if w(E): x=f(E); E[n][j]=num(E[n][j]+x) if o else x
        return [f'if {c} {{ {n}.{"ab"[j]} {o}= {t} }}'],go
    def stmt(g,d):
        r=g.r; k=r.random()
        if k<.10: return g.set_(r.choice(g.ints),g.int_)
        if k<.14: return g.fresh()
        if k<.20: return g.set_(r.choice(g.bools),r.choice([g.bool_,lambda:('true',lambda E:True),lambda:('false',lambda E:False)]))
        if k<.27:
            n=r.choice(g.ints); t,f=g.int_(1); o=r.choice('++-')
            def go(E): v=f(E); E[n]=num(E[n]+v if o=='+' else E[n]-v)
            return [f'{n} {o}= {t}'],go
        if k<.31:   # the smallest or the largest one so far
            n=r.choice(g.ints); t,f=g.int_(1); m=r.choice(['min','max']); small=m=='min'
            def go(E): v=f(E); E[n]=min(E[n],v) if small else max(E[n],v)
            return [f'{n} = {n}.{m}({t})'] if r.random()<.6 else [f'if ({t}) {"<" if small else ">"} {n} {{ {n} = {t} }}'],go
        if k<.33: return g.set_(r.choice(g.floats),g.float_)
        if k<.47: l=r.choice([l for t in('int','int','u8','float','bool','P','row') for l in g.open(t,True)] or [None]); return g.write(l) if l else g.set_('a',g.int_)
        if k<.51:
            n=g.new('t'); t,f=g.int_(); g.ints.append(n); return [f'let mut {n}: int = {t}'],lambda E:E.__setitem__(n,f(E))
        if k<.55: return g.grow()
        if k<.58: return g.calls()
        if k<.60: t,f=g.int_(1); return [f'print("{g.new("s")}", {t})'.replace('"s','"')],(lambda s:lambda E:E['out'].append(f'{s} {shown(f(E))}'))(g.k)
        if k<.63 and g.loops:
            c,w=g.bool_(); t,x=r.choice([('break',Break),('continue',Next),('break',Break),('continue',Next),('return a',Return)])
            def go(E):
                if w(E): raise x
            return [f'if {c} {{ {t} }}'],go
        if d>0:
            if k<.80:
                c,w=g.bool_(); b,f=g.body(d-1); e,h=g.body(d-1,1) if r.random()<.35 else ([],None)
                def go(E):
                    if w(E): f(E)
                    elif h: h(E)
                return [f'if {c} {{',*b,*(['} else {',*e] if h else []),'}'],go
            if k<.85: return g.with_row(None,d-1)
            if g.left>0: return g.loop(d-1)
        return g.set_(r.choice(g.ints),g.int_)
    def grow(g):
        """The list gets longer or shorter, or it is another list. Its items can be in a new place then."""
        r=g.r; q=g.open('int',True,True)
        if not q: return g.set_('b',g.int_)
        l=r.choice(q); k=r.random(); t,f=g.int_(1)
        if k<.4:
            def go(E):
                x=l.get(E); v=f(E); x.append(v)
                if len(x)>60: raise Skip
            return [f'{l.text}.push({t})'],go
        if k<.6:
            n=r.choice(g.ints)
            def go(E): x=l.get(E); E[n]=x.pop() if x else f(E)
            return [f'{n} = {l.text}.pop() else {t}'],go
        if k<.7: v=r.randint(1,6); return [f'{l.text}.truncate({v})'],lambda E:l.get(E).__delitem__(slice(v,None))
        if k<.8:
            (w,i),(u,j)=g.where(l),g.where(l)
            def go(E): x=l.get(E); p,q=i(E),j(E); at(x,p); at(x,q); x[p],x[q]=x[q],x[p]
            return [f'{l.text}.swap({w}, {u})'],go
        return g.fresh()
    def calls(g):
        r=g.r; t,f=g.int_(1); q=g.open('int',True,True)
        if not q or r.random()<.4:
            n=r.choice(g.ints)
            def go(E): v=f(E); E[n]=rem(num(E[n]+v),1009)
            return [f'up(&mut {n}, {t})'],go
        l=r.choice(q)
        if r.random()<.5:
            w,i=g.where(l)
            def go(E): x=l.get(E); j=i(E); v=f(E); x[at(x,j)]=v
            return [f'put({l.lend(1)}, {w}, {t})'],go
        def go(E):
            v=f(E); l.get(E).append(v)
            if len(l.get(E))>60: raise Skip
        return [f'grow({l.lend(1)}, {t})'],go
    def loop(g,d):
        if (k:=g.r.random())<.38: return g.known(d)
        if k<.55: return g.nested(d)
        if k<.6: return g.over(d)
        r=g.r; g.left-=1; k=r.random(); v=g.new('i'); old=g.shut,g.still; g.loops+=1
        try:
            l=r.choice([l for l in g.lists if l.text not in g.shut and l.item!='row'] or [None])
            if k<.28 and l and l.item in('int','P'):   # over the items
                mut=l.how!='ref' and l.text not in g.still and (l.how=='mut' or r.random()<.7)
                if l.how=='mut' and not mut: l=None
                else:
                    if mut: g.shut=g.shut|{l.text}
                    else: g.still=g.still|{l.text}
                    first=[]; x=v if l.item=='P' or not mut else f'*{v}'
                    if l.item=='P': first=[g.fields(v)] if mut else [([f'a += {v}.b'],lambda E:E.__setitem__('a',num(E['a']+E[v][1])))]
                    elif mut:
                        t,f=g.int_(1); m=r.randint(0,30)
                        def change(E):
                            x,i=E[v]
                            if x[i]>m: x[i]=f(E)
                        first=[([f'if {x} > {m} {{ {x} = {t} }}'],change)]
                    else: n=r.choice(g.ints); first=[([f'{n} = ({n} + {v}) % 1009'],lambda E:E.__setitem__(n,rem(num(E[n]+E[v]),1009)))]
                    b,f_=g.body(d,first=first,n=r.choice([1,1,2]))
                    def go(E):
                        for i,y in enumerate(list(l.get(E))): E[v]=[l.get(E),i] if mut and l.item=='int' else y; g.round(E,f_)
                    return [f'for {v} in {l.lend(mut) if l.how=="own" else l.text} {{',*b,'}'],g.whole(go)
            n,m=g.length(l) if l else ('5',lambda E:5); low=r.choice([0,0,0,1,1,2]); k=r.random(); top=n,m
            if g.idx and r.random()<.3: low,first=g.bound()   # it starts where the loop around it is
            else: first=lambda E:low
            if g.idx and k>.8: top=g.bound()
            if k<.2: x=r.randint(1,8); top=str(x),lambda E:x
            elif k<.3: x=r.choice(['a','n']); top=f'{x}.min(9)',lambda E:min(E[x],9)
            elif k<.4: top=f'{n} - 1',lambda E:m(E)-1
            if r.random()<.75:
                bare=top[0]==n and l and isinstance(low,int) and r.random()<.4   # the loop variable is a `usize`
                g.idx=g.idx+[(f'({v} as int)' if bare else v,lambda E:E[v])]; b,f_=g.body(d); g.idx=g.idx[:-1]
                def go(E):
                    for i in range(first(E),top[1](E)): E[v]=i; g.round(E,f_)
                return [f'for {v} in {low}..{f"{l.text}.len()" if bare else top[0]} {{',*b,'}'],g.whole(go)
            g.fixed=g.fixed+[v]; g.idx=g.idx+[(v,lambda E:E[v])]; b,f_=g.body(d); g.idx=g.idx[:-1]; g.fixed=g.fixed[:-1]; early=r.random()<.5
            c,w=g.bool_(1) if r.random()<.25 else ('',lambda E:True)
            step=[f'    {v} += 1']
            def go(E):
                E[v]=first(E)-early
                while E[v]<top[1](E) and w(E):
                    if early: E[v]+=1
                    g.round(E,f_)
                    if not early: E[v]+=1
            return [f'let mut {v}: int = {low}{" - 1" if early else ""}',f'while {v} < {top[0]}{" && ("+c+")" if c else ""} {{',*(step if early else []),*b,*([] if early else step),'}'],g.whole(go,not early)
        finally: g.shut,g.still=old; g.loops-=1
    def bound(g): t,f=g.r.choice(g.idx); k=g.r.choice([0,0,1,1,2]); return (f'{t} + {k}',lambda E:f(E)+k) if k else (t,f)
    def over(g,d):
        """A loop over a list that is written out right there."""
        r=g.r; g.left-=1; v=g.new('i'); t,f=g.lit('int'); lend=r.choice(['','&']); g.loops+=1; n=r.choice(g.ints); g.fixed=g.fixed+[v]
        b,run_=g.body(d,first=[([f'{n} = ({n} * 2 + {v}) % 1009'],lambda E:E.__setitem__(n,rem(num(E[n]*2+E[v]),1009)))],n=1); g.fixed=g.fixed[:-1]; g.loops-=1
        def go(E):
            for x in f(E): E[v]=x; g.round(E,run_)
        def all_(E):   # `break` in the list itself is for the loop around this one
            y=f(E); g.whole(lambda E:[(E.__setitem__(v,x),g.round(E,run_)) for x in y])(E)
        return [f'for {v} in {lend}{t} {{' if t!='[]' else f'for {v} in {lend}[1] {{',*b,'}'],all_ if t!='[]' else g.whole(lambda E:(E.__setitem__(v,1),g.round(E,run_)))
    def nested(g,d):
        """Loops in loops, as people write them: over every row, over half of a square, or with a sum that is stored after the inner one."""
        r=g.r; g.left-=1; g.loops+=1; i,j,m,s_=g.new('i'),g.new('j'),g.new('m'),g.new('s'); rows=g.open('row',True); q=g.open('int',True); old=list(g.ints),g.shut
        grid=r.choice(rows) if rows and (not q or r.random()<.5) else None; used=[] if grid or not q else [r.choice(q) for _ in range(r.choice([1,1,2]))]
        half=r.choice([0,0,1,1,2,3,4,5]); I=lambda E:E[i]; J=lambda E:E[j]
        ends={0:('0',lambda E:0,m,lambda E:E[m]),1:('0',lambda E:0,i,I),2:(i,I,m,lambda E:E[m]),3:(f'{i} + 1',lambda E:E[i]+1,m,lambda E:E[m]),4:('0',lambda E:0,f'{m} - 1 - {i}',lambda E:E[m]-1-E[i]),5:('0',lambda E:0,f'{i} + 1',lambda E:E[i]+1)}
        lo,lo_,hi,hi_=ends[half]
        if grid and half in(0,1): hi,hi_=f'{grid.text}[{i}].len() as int',lambda E:len((lambda x:x[at(x,E[i])])(grid.get(E)))
        near=r.random()<.45   # the inner loop starts at 1, so that `j - 1` is there
        if near and lo=='0': lo,lo_='1',lambda E:1
        top=r.choice([1,1,1,0]) if near else 0   # the outer loop too
        def cell():
            """Something in the list or the row, near `i` and `j`."""
            a,b=r.choice([0,0,0,-1] if top else [0]),r.choice([0,0,0,-1] if near else [0])
            t=lambda n,k:f'{n} - 1' if k else n
            if grid:
                x,w=t(i,a),t(j,b); turn=r.random()<.1; x,w=(w,x) if turn else (x,w)
                def find(E): u=E[i]+a; k=E[j]+b; u,k=(k,u) if turn else (u,k); y=grid.get(E); y=y[at(y,u)]; return y,at(y,k)
                return f'{grid.text}[{x}][{w}]',find
            if not used: return None
            l=r.choice(used); k=r.random(); w,f=(t(j,b),lambda E:E[j]+b) if k<.6 else (t(i,a),lambda E:E[i]+a) if k<.9 or half not in(1,5) or near else (f'{i} - {j}',lambda E:E[i]-E[j])
            def find(E): y=l.get(E); return y,at(y,f(E))
            return f'{l.text}[{w}]',find
        def read(c): return c[0],lambda E:(lambda y,k:y[k])(*c[1](E))
        def val(z=0):
            k=r.random(); c=cell()
            if c and k<.6: t,f=read(c)
            elif k<.75: x=r.choice([i,j]); t,f=x,lambda E:E[x]
            elif k<.9: x=r.choice(old[0]+[s_]); t,f=x,lambda E:E[x]
            else: x=r.randint(-3,30); t,f=str(x),lambda E:x
            if z or r.random()<.5: return t,f
            (u,h),o=val(1),r.choice('+-+'); return f'({t} {o} {u})',lambda E:num(f(E)+h(E) if o=='+' else f(E)-h(E))
        def test(): (t,f),(u,h)=val(1),val(1); o=r.random()<.5; return f'{t} {"<" if o else ">"} {u}',lambda E:f(E)<h(E) if o else f(E)>h(E)
        def put(c,t,f):
            def go(E): v=f(E); y,k=c[1](E); y[k]=v
            return [f'{c[0]} = {t}'],go
        def step():
            k=r.random(); c=cell(); t,f=val()
            if k<.25 or not c:
                o=r.choice(['+','+','min','max'])
                return [f'{s_} = ({s_} + {t}) % 1009' if o=='+' else f'{s_} = {s_}.{o}({t})'],lambda E:E.__setitem__(s_,rem(num(E[s_]+f(E)),1009) if o=='+' else (min if o=='min' else max)(E[s_],f(E)))
            if k<.4: return put(c,f'({t}) % 1009',lambda E:rem(num(f(E)),1009))
            if k<.5: u,h=read(c); return put(c,f'({u} + {t}) % 1009',lambda E:rem(num(h(E)+f(E)),1009))
            if k<.75:   # the best one so far
                (u,h),o=read(c),r.choice(['min','max']); less=o=='min'; pick=min if less else max
                if r.random()<.4: return put(c,f'{u}.{o}({t})',lambda E:pick(h(E),f(E)))
                go=put(c,t,f); return g.when((f'{t} {"<" if less else ">"} {u}',lambda E:f(E)<h(E) if less else f(E)>h(E)),go)
            if k<.85 and used and near:   # two that are in the wrong order change places
                l=r.choice(used); a,b=f'{l.text}[{j} - 1]',f'{l.text}[{j}]'; x=g.new('t'); o=r.random()<.5
                def go(E):
                    y=l.get(E); p,k=at(y,E[j]-1),at(y,E[j])
                    if (y[p]>y[k])==o and y[p]!=y[k]: y[p],y[k]=y[k],y[p]
                return [f'if {a} {">" if o else "<"} {b} {{',*([f'    {l.text}.swap({j} - 1, {j})'] if r.random()<.5 else [f'    let {x} = {a}',f'    {a} = {b}',f'    {b} = {x}']),'}'],go
            if k<.92: return g.when(test(),put(c,t,f))
            x=r.choice([Break,Next]); c=test()
            def go(E):
                if c[1](E): raise x
            return [f'if {c[0]} {{ {"break" if x is Break else "continue"} }}'],go
        inner=[step() for _ in range(r.choice([1,1,2,2,3]))]; after=[]; k=r.random(); tail=used and r.choice(used)
        if tail and k<.5:
            def store(E): y=tail.get(E); y[at(y,E[i])]=E[s_]
            after=[([f'{tail.text}[{i}] = {s_}'],store)]
        elif k<.8: x=r.choice(old[0]); after=[([f'{x} = ({x} + {s_}) % 1009'],lambda E:E.__setitem__(x,rem(num(E[x]+E[s_]),1009)))]
        else: x=r.choice(old[0]); after=[([f'{x} = {x}.max({s_})'],lambda E:E.__setitem__(x,max(E[x],E[s_])))]
        if r.random()<.25 and d>0: g.ints=g.ints+[s_]; g.idx=g.idx+[(i,I)]; ls=list(g.lists); after.append(g.stmt(0)); g.idx=g.idx[:-1]; g.ints,g.lists=old[0],ls
        zero=r.choice([0,0,0,-1,99]); outer=r.random()<.8; g.loops-=1; slow=r.random()<.25
        size=[g.length(l) for l in(used or ([grid] if grid else []))] or [('4',lambda E:4)]
        def rows_(E):
            for x in range(top,E[m]):
                E[i]=x; g.round(E,row_)
        def row_(E):
            if outer: E[s_]=zero
            cells(E)
            for _,f in after: f(E)
        def inner_(E):
            for x in range(lo_(E),hi_(E)): E[j]=x; g.round(E,lambda E:[f(E) for _,f in inner])
        def slowly(E):
            E[j]=lo_(E)
            while E[j]<hi_(E): g.round(E,lambda E:[f(E) for _,f in inner]); E[j]+=1
        cells=g.whole(slowly,True) if slow else g.whole(inner_); every=g.whole(rows_)
        def go(E): E[m]=min(f(E) for _,f in size); E[s_]=zero; every(E)
        text=lambda q,n:[' '*n+x for ls,_ in q for x in ls]
        length=f'({size[0][0]})'+''.join(f'.min({t})' for t,_ in size[1:])
        return ['{',f'    let {m} = {length}',*([] if outer else [f'    let mut {s_} = {zero}']),f'    for {i} in {top}..{m} {{',*([f'        let mut {s_} = {zero}'] if outer else []),
            *([f'        let mut {j}: int = {lo}',f'        while {j} < {hi} {{'] if slow else [f'        for {j} in {lo}..{hi} {{']),*text(inner,12),*([f'            {j} += 1'] if slow else []),'        }',*text(after,8),'    }','}'],go
    # Loops as people write them. The compiler has a faster way to run each of these.
    def near(g,v,l,q=(0,0,0,0,-1,-1,1,'+','-')):
        """The item at `v`, or one close to it. `n` can be 0, so `v - n` can be `v`."""
        k=g.r.choice(q); at_=f'{v} {k} n' if k in('+','-') else v if k==0 else f'{v} {"-" if k<0 else "+"} 1'
        i={'+':lambda E:E[v]+E['n'],'-':lambda E:E[v]-E['n']}.get(k,lambda E:E[v]+k); return f'{l.text}[{at_}]',lambda E:(lambda x:x[at(x,i(E))])(l.get(E))
    def plain(g,v,l=None):
        """A number from an item near `v`, and maybe a small sum."""
        r=g.r; k=r.random(); q=g.open('int')
        if (l or q) and k<.6: t,f=g.near(v,l or r.choice(q))
        elif k<.65 and (u:=g.open('u8')): t,f=g.near(v,r.choice(u)); t+=' as int'
        elif k<.7 and (u:=g.open('P')): t,f=g.near(v,r.choice(u)); j=r.choice([0,1]); t+='.'+'ab'[j]; f=(lambda f:lambda E:f(E)[j])(f)
        elif k<.9: n=r.choice(g.ints+[v]); t,f=n,lambda E:E[n]
        else: y=r.randint(-3,30); t,f=str(y),lambda E:y
        if r.random()<.5: c=r.randint(1,5); o=r.choice('+-'); return f'({t} {o} {c})',lambda E:num(f(E)+(c if o=='+' else -c))
        return f'({t})',f
    def test(g,v,a=None): (t,f),(u,h)=a or g.plain(v),g.plain(v); up=g.r.random()<.5; return f'{t} {"<" if up else ">"} {u}',lambda E:f(E)<h(E) if up else f(E)>h(E)
    def when(g,c,s):
        (t,w),(ls,f)=c,s
        def go(E):
            if w(E): f(E)
        return [f'if {t} {{',*('    '+l for l in ls),'}'],go
    def store(g,l,v,a):
        t,f=a
        def go(E): y=f(E); x=l.get(E); x[at(x,E[v])]=y
        return [f'{l.text}[{v}] = {t}'],go
    def known(g,d):
        r=g.r; v=g.new('i'); q=g.open('int',True); w=g.open('P',True); k=r.random(); old=list(g.ints); shut=g.shut; b=[]; items=False; low=r.choice([0,0,1,1,1,2,'n','c']); first=(lambda E:E[low]) if isinstance(low,str) else lambda E:low; g.loops+=1; g.left-=1; l=r.choice(q) if q else None; have=l
        if k<.35 and l:   # the smallest of a few, and one of them is from the round before
            t=g.new('t'); b=[(lambda a:([f'let mut {t} = {a[0]}'],lambda E:E.__setitem__(t,a[1](E))))(g.plain(v))]; small=r.random()<.6; q=[x for x in g.open('int') if x is not l]; same=r.random()
            for y in [l,None] if r.random()<.6 and q else [r.choice([l,None]) for _ in range(r.choice([2,2,3]))]:
                u,f=g.plain(v,y or (r.choice(q) if q else None)); m=r.random() if same<.4 else 1; o='<' if small else '>'; y=g.new('m')
                ls=[f'{t} = {t}.{"min" if small else "max"}({u})'] if m<.25 else [f'if {u} {o} {t} {{ {t} = {u} }}'] if m<.5 else [f'let {y} = {u}',f'if {y} {o} {t} {{ {t} = {y} }}']
                b.append((ls,(lambda f:lambda E:E.__setitem__(t,(min if small else max)(E[t],f(E))))(f)))
            g.ints=g.ints+[t]; b.append(g.store(l,v,(t,lambda E:E[t])))
        elif k<.65 and l:   # an item is set, and then sometimes set again
            b=[g.store(l,v,g.plain(v)),g.when(g.test(v),g.store(l,v,g.plain(v)))]
            if r.random()<.6: b.insert(r.choice([0,1,1,2]),g.set_(r.choice(g.ints),lambda:g.near(v,l,['+','+','-',0,1,-1])))
        elif k<.85 and w:   # a struct in a list
            have=w=r.choice(w); n=g.new('w'); g.shut=g.shut|{w.text}; items=r.random()<.5
            def take(E): x=w.get(E); E[n]=x[at(x,E[v])]
            b=[([f'let {n} = &mut {w.text}[{v}]'],take)]
            for _ in range(r.choice([1,2,3])):
                i,j=r.choice([0,1]),r.choice([0,1]); a=(f'{n}.{"ab"[i]}',(lambda i:lambda E:E[n][i])(i)); u,f=g.plain(v) if r.random()<.6 and not items else a
                if u==a[0] and r.random()<.7: c=r.randint(-9,9); u,f=f'({u} + {c})',(lambda f,c:lambda E:num(f(E)+c))(f,c)
                s=(lambda j,f:([f'{n}.{"ab"[j]} = {u}'],lambda E:E[n].__setitem__(j,f(E))))(j,f); c=r.randint(-3,30); z=r.choice(['b','c'])
                test=g.test(v,a) if not items else r.choice([(f'{n}.ok',lambda E:E[n][2]),(f'{a[0]} > {c}',(lambda a,c:lambda E:a(E)>c)(a[1],c)),(f'{a[0]} < {z}',(lambda a,z:lambda E:a(E)<E[z])(a[1],z))])
                b.append(g.when(test,s) if r.random()<.75 else s)
            if r.random()<.5: b.append(g.set_(r.choice(old),lambda:a))
            g.shut=shut
            if not items and r.random()<.4: (y,get),part=g.near(v,w),r.choice([0,1]); b.append(g.set_(r.choice(old),lambda:(f'{y}.{"ab"[part]}',lambda E:get(E)[part])))
        else:
            for _ in range(r.choice([1,2,3])):
                s=g.set_(r.choice(g.ints),lambda:g.plain(v)) if r.random()<.6 else g.set_(r.choice(g.bools),lambda:g.test(v)); b.append(g.when(g.test(v),s) if r.random()<.7 else s)
        if have is not w and r.random()<.25: g.idx=g.idx+[(v,lambda E:E[v])]; ls=list(g.lists); b.insert(r.randint(len(b)//2,len(b)),g.stmt(0)); g.idx=g.idx[:-1]; g.lists=ls
        g.ints=old; g.shut=shut; g.loops-=1; l=have or r.choice([l for l in g.lists if l.text not in g.shut] or [None]); top,last=g.length(l) if l else ('4',lambda E:4)
        if r.random()<.2: top,last=top+' - 1',lambda E,last=last:last(E)-1
        elif r.random()<.15: x=r.randint(2,9); top,last=str(x),lambda E:x
        if have is w and w and items:   # `for w in ws`
            def each(E):
                for x in w.get(E): E[n]=x; g.round(E,lambda E:[f(E) for _,f in b[1:]])
            return [f'for {n} in {w.lend(1) if w.how=="own" else w.text} {{',*('    '+y for ls,_ in b[1:] for y in ls),'}'],g.whole(each)
        def go(E):
            for i in range(first(E),last(E)):
                E[v]=i; g.round(E,lambda E:[f(E) for _,f in b])
        return [f'for {v} in {low}..{top} {{',*('    '+y for ls,_ in b for y in ls),'}'],g.whole(go)
    def round(g,E,f):
        E['steps']+=1
        if E['steps']>3000: raise Skip
        try: f(E)
        except Next:
            if E['late']: raise Skip   # `continue` before the step of a `while` never ends
    def whole(g,go,late=False):
        def all_(E):
            old=E['late']; E['late']=late
            try: go(E)
            except Break: pass
            finally: E['late']=old
        return all_
    def make(g,i):
        """The function, the one that calls it, what they print, and the panic at the end."""
        r=g.r; main=[]
        for _ in range(r.choice([1,1,2,2,3])): main+=[*([g.fresh()] if r.random()<.35 else []),g.loop(2),*([g.stmt(1)] if r.random()<.4 else [])]
        wide=r.choice([None,None,2,3,4]); num_=lambda a=-5,b=40:r.randint(a,b); size=lambda:r.choice([0,1,2,3,4,5,6,7,8,8,9,9,10,12]); E=dict(a=num_(-9,9),b=7,c=num_(0,5),n=r.choice([0,0,0,1,1,2,num_(0,9)]),p=r.random()<.5,q=r.random()<.5,x=1.5,h=[[num_() for _ in range(size())],3,4],out=[],steps=0,late=False); top=E['a'],E['n']
        value={'int':num_,'u8':lambda:num_(0,99),'float':lambda:num_()+.5,'bool':lambda:r.random()<.5,'P':lambda:[num_(),num_(),r.random()<.5],'row':lambda:[num_() for _ in range(size() if wide is None else wide)]}
        lit=lambda t,v:f'P(a: {v[0]}, b: {v[1]}, ok: {shown(v[2])})' if t=='P' else '['+', '.join(map(str,v))+']' if t=='row' else shown(v) if t=='bool' else str(v)
        params=[]; args=[]; inside=[]; outside=[]; after=[]; say=[]; h=any(l.text=='h.l' for l in g.params); lists=[l for l in g.params if '.' not in l.text]
        for l in lists:
            kind=f'[{KR[l.item]}]' if l.size is None else f'[{KR[l.item]}; {l.size}]'
            n=l.text; E[n]=[value[l.item]() for _ in range(size() if l.size is None else l.size)]; text=f'let mut {n}: {kind} = [{", ".join(lit(l.item,v) for v in E[n])}]'
            if l.how=='own': inside.append(text); (say if r.random()<.8 else []).append(l)
            else: outside.append(text); params.append(f'{n}: &{"mut " if l.how=="mut" else ""}{kind}'); args.append(f'&{"mut " if l.how=="mut" else ""}{n}'); after.append(l)
        if h: params.append('h: &mut H'); args.append('&mut h'); outside.append(f'let mut h = H(l: {lit("row",E["h"][0])}, n: 3, k: 4)'); after.append(next(l for l in g.params if l.text=='h.l'))
        prints=lambda l,own:f'show({"&" if own else ""}{l.text})' if l.item=='P' else f'print({l.text})'
        tell=r.random()<.8; end=['print(a, b, c, p, q, x)'] if tell else []; text=f'fn f{i}({", ".join(params+["a0: int","n: int"])}) -> int {{\n'+''.join(f'    {y}\n' for y in ['let mut a = a0','let mut b = 7',f'let mut c = {E["c"]}',f'let mut p = {shown(E["p"])}',f'let mut q = {shown(E["q"])}','let mut x = 1.5',*inside,*(z for y,_ in main for z in y),*end,*(prints(l,True) for l in say),'return a + b'])+'}\n'
        text+=f'fn go{i}() {{\n'+''.join(f'    {y}\n' for y in [*outside,f'print(f{i}({", ".join([*args,str(top[0]),str(top[1])])}))',*(prints(l,True) for l in after)])+'}\n'
        def said(l): E['out']+=[f'{shown(v[0])} {shown(v[1])} {shown(v[2])}' for v in l.get(E)] if l.item=='P' else [shown(l.get(E))]
        end=''
        try:
            try:
                for _,f in main: f(E)
                if tell: E['out'].append(' '.join(shown(E[v]) for v in 'abcpqx'))
                for l in say: said(l)
                v=E['a']+E['b']
            except Out: v=E['b']
            except Return: v=E['a']
            E['out'].append(shown(v))
            for l in after: said(l)
        except Panic as e: end=str(e)
        return i,text,'\n'.join(E['out']),end
def total(l):
    t=0
    for x in l: t=rem(num(t+x),1009)
    return t
def write(cases,f):
    """Gives the first line of each function."""
    o=[HEAD]; lines=HEAD.count('\n')+1; at_=[]
    for c in cases: at_.append((lines,c)); o.append(c[1]); lines+=c[1].count('\n')
    at_.append((lines,None))
    open(f,'w').write(''.join(o)+'fn main() {\n'+''.join(f'    print("@{c[0]}")\n    go{c[0]}()\n' for c in cases)+'}\n'); return at_
def one(seed):
    r=random.Random(seed); cases=[]; why=collections.Counter(); b=f'{D}{seed}'; bads=[]; panics=0; i=0
    while len(cases)<30:
        i+=1
        try: c=Case(random.Random(r.random())).make(i)
        except (Skip,RecursionError): why['(runs too long, or the numbers get too big)']+=1; continue
        if c[3]:   # a panic ends the program, so only the last function can have one
            if panics or r.random()<.5: continue
            panics=1
        cases.append(c)
    cases.sort(key=lambda c:bool(c[3])); tried=len(cases)
    while True:
        at_=write(cases,b+'.kr'); q,wrong=ask(K,'check',b+'.kr')
        if wrong: return seed,tried,0,[wrong],why
        if q.returncode==0: break
        drop=set()
        for m,l in re.findall(r'^error: (.*)\n\s+--> .*?:(\d+):\d+',q.stderr,flags=re.M):
            x=next((c for a,c in reversed(at_) if a<=int(l)),None)
            if not x: return seed,tried,0,[f'REFUSED OUTSIDE THE FUNCTIONS {b}.kr:{l} {m}'],why
            if x[0] not in drop: why[re.sub(r'`[^`]*`','_',m)[:110]]+=1
            drop.add(x[0])
        if not drop: return seed,tried,0,['CAN NOT PLACE '+q.stderr[:300]],why
        cases=[c for c in cases if c[0] not in drop]
    kind='--release' if seed%2 else '--debug'
    try: c=subprocess.run([K,'build',b+'.kr','-o',b,kind],capture_output=True,text=True,timeout=300)
    except subprocess.TimeoutExpired: return seed,tried,0,[f'BUILD did not end: {b}.kr'],why
    if c.returncode or not os.path.exists(b): return seed,tried,0,[f'BUILD {kind} ended with {c.returncode}, for {b}.kr {c.stderr[:300]}'],why
    x,wrong=run(b)
    if wrong: return seed,tried,0,[wrong],why
    parts=re.split(r'^@(\d+)\n',x.stdout,flags=re.M); got=dict(zip(map(int,parts[1::2]),parts[2::2])); end=cases[-1][3] if cases else ''
    for c in cases:
        if c[0] not in got: bads.append(f'STOPPED before function {c[0]}: {b}.kr {x.stderr[:200]}'); break
        if got[c[0]].rstrip('\n')!=c[2]:
            u,w=got[c[0]].rstrip('\n').split('\n'),c[2].split('\n'); j=next((j for j,(y,z) in enumerate(zip(u,w)) if y!=z),min(len(u),len(w))); f=f'{b}_bad{c[0]}.kr'; write([c],f)
            bads.append(f'RESULT {kind} line {j+1} is `{"".join(u[j:j+1])[:80]}`, and it should be `{"".join(w[j:j+1])[:80]}`: {f}')
    if bool(x.returncode)!=bool(end) or end and end not in x.stderr: bads.append(f'END {kind} it ended with {x.returncode} `{x.stderr.strip()[:120]}`, and it should be `{end or 0}`: {b}.kr')
    for e in('.kr','')[any(b+'.kr' in y for y in bads):]:
        if os.path.exists(b+e): os.remove(b+e)
    why['(a panic at the end)']+=bool(end); return seed,tried,len(cases),bads,why

if __name__=='__main__':
    K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
    ran=tried=bad=0; why=collections.Counter()
    with cf.ThreadPoolExecutor(JOBS) as ex:
        for sd,t,n,bads,w in ex.map(one,range(SEED,SEED+COUNT)):
            tried+=t; ran+=n; bad+=bool(bads); why+=w
            for x in bads: print(sd,x)
    if '-v' in sys.argv:
        for m,n in why.most_common(40): print(n,m)
    print(f'{ran} of {tried} functions accepted; {bad} programs with a problem')
