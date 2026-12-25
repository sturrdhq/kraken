"""Fields that are moved out of a struct, together with pointers into that struct. Random functions move fields, set them again, move
the rest, and keep pointers to other fields in variables, lists and structs. They do this in branches and loops, in arguments, and
before they leave early. What the compiler accepts runs with memory checks, and everything that was made has to be freed.
Usage: partfuzz.py <kraken> <out> <seed> <count> [-v], with 80 functions for each of `count`."""
import eightways
HEAD='''struct In { t: str, l: [str] }
struct U { a: str, b: [str], i: In, o: str?, p: &str, v: [&str] }
struct C { s: str, i: In
auto fn close(self) { s(&self.s)
s(&self.i.t) } }
struct B { x: U, y: In, c: C, m: [int: str], e: E }
struct M { r: &mut In, w: str, i: In }
struct K { p: &str, own: str
auto fn close(self) { s(self.p) } }
struct W { k: K, w: str, i: In }
struct H { p: &str, ps: [&str] }
struct G[T] { one: T, two: T }
enum E { Text(t: str), Rest(i: In), Non }
fn long(n: int) -> str { return f"text number {n} that is long enough for the heap" }
fn s(x: &str) { if x.len() > 0 { print(x[0..1], x.len()) } }
fn all(l: &[&str]) { for x in l { s(x) } }
fn on(way: int, i: int) -> bool { return (way >> i) & 1 == 1 }
fn i_of(n: int) -> In { return In(t: long(n), l: [long(n + 1), long(n + 2)]) }
fn u_of(n: int, p: &str) -> U { return U(a: long(n), b: [long(n + 1), long(n + 2)], i: i_of(n + 3), o: long(n + 4), p: p, v: [p]) }
fn c_of(n: int) -> C { return C(s: long(n), i: i_of(n + 1)) }
fn b_of(n: int, p: &str) -> B { return B(x: u_of(n, p), y: i_of(n + 5), c: c_of(n + 6), m: [0: long(n + 7)], e: E.Text(long(n + 8))) }
fn o_of(way: int, i: int) -> str? { if on(way, i) { return long(60) }
return none }
fn may(bad: bool) -> str fails str { if bad { fail str("no") }
return long(61) }
fn id[T](v: T) -> T { return v }
fn eat[T](v: T) -> int { return 1 }
fn both(a: str, b: str) -> str { return f"{a} {b}" }
fn keep(p: &str, a: str) -> &str from p { return p }
fn look(p: &str, i: In) -> int { s(p)
return i.l.len() as int }
fn part(i: In) -> str { return i.t }
fn rest(u: U) -> In { let a = u.a
if a.len() > 100 { return In(t: a, l: u.b) }
return u.i }
fn inner(i: &mut In) -> &mut str { return &mut i.t }
'''
# The fields of each type that owns something. A `C` keeps all of its fields.
PARTS={'B':[('x','U'),('y','In'),('c','C'),('m','map'),('e','E')],'U':[('a','str'),('b','[str]'),('i','In'),('o','str?'),('p','&str'),('v','[&str]')],
    'In':[('t','str'),('l','[str]')],'M':[('r','&mut In'),('w','str'),('i','In')],'W':[('k','K'),('w','str'),('i','In')],'G':[('one','In'),('two','In')]}
class Case:
    """`g.gone` has the places that were moved away, and `g.held` those with a pointer to them. Both are only a guess, to get more
    functions that the compiler accepts."""
    def __init__(g,r): g.r=r; g.i=0; g.vars=[]; g.gone=set(); g.held=set(); g.loop=0; g.careful=r.random()<.9; g.h=False; g.ptrs=[]
    def new(g,x): g.i+=1; return f'{x}{g.i}'
    def cond(g): return f'on(way, {g.r.randrange(3)})'
    def long(g): return f'long({g.r.randrange(10,30)})'
    def places(g,t,whole=True):
        """Every place of type `t`. With `whole`, only where nothing is moved away."""
        o=[]
        def go(p,u):
            if (t is None or u==t) and not (g.careful and any(p==x or p.startswith(x+'.') or whole and x.startswith(p+'.') for x in g.gone)): o.append((p,u))
            for f,w in PARTS.get(u,()): go(f'{p}.{f}',w)
        for v,u in g.vars: go(v,u)
        return o
    def free(g,p): return not g.careful or not any(p==x or p.startswith(x+'.') or x.startswith(p+'.') for x in g.held) or g.r.random()<.1
    def make(g,t):
        r=g.r
        return {'str':lambda:g.long(),'[str]':lambda:f'[{g.long()}, {g.long()}]','In':lambda:f'i_of({r.randrange(10,30)})','U':lambda:f'u_of({r.randrange(10,30)}, {r.choice(["&zero","&zero",g.view(0)])})','str?':lambda:r.choice(['none',f'o_of(way, {r.randrange(3)})']),
            'C':lambda:f'c_of({r.randrange(10,30)})','map':lambda:f'[0: {g.long()}]','E':lambda:r.choice(['E.Non',f'E.Text({g.long()})',f'E.Rest(i_of(5))']),'&str':lambda:g.view(0),'[&str]':lambda:r.choice(['[]',f'[{g.view(0)}]']),
            'B':lambda:f'b_of({r.randrange(10,30)}, &zero)','M':lambda:f'M(r: &mut far, w: {g.long()}, i: i_of(7))','G':lambda:'G(one: i_of(3), two: i_of(4))',
            'K':lambda:f'K(p: {g.view(0)}, own: {g.long()})','W':lambda:f'W(k: K(p: {g.view(0)}, own: {g.long()}), w: {g.long()}, i: i_of(6))'}[t]()
    def val(g,t,d=2):
        """An expression of type `t` that often moves a field."""
        r=g.r; q=[p for p,_ in g.places(t) if g.free(p)]; k=r.random()
        if q and k<.62:
            p=r.choice(q)
            if t not in('&str',): g.gone.add(p)
            return p
        if d<1 or k<.72: return g.make(t)
        if k<.76 and t=='str': return f'part({g.val("In",d-1)})'
        if k<.80 and t in('str','[str]','In'): return {'str':f'i_of(8).t','[str]':'u_of(9, &zero).b','In':r.choice(['u_of(9, &zero).i',f'rest({g.val("U",d-1)})'])}[t]
        if k<.84: return f'id({g.val(t,d-1)})'
        if k<.90: c=g.cond(); a,b=g.either(lambda:g.val(t,d-1),lambda:g.val(t,d-1)); return f'(if {c} {{ {a} }} else {{ {b} }})'
        if k<.94 and t=='str': return f'both({g.val(t,d-1)}, {g.val(t,d-1)})'
        if k<.97 and t=='str': q=[p for p,_ in g.places(t) if g.free(p)]; return f'replace(&mut {r.choice(q)}, {g.val(t,d-1)})' if q else g.make(t)
        vs,ps=list(g.vars),list(g.ptrs); x=g.stmt(d-1); x=f'({{ {x}\n{g.val(t,d-1)} }})'; g.vars,g.ptrs=vs,ps; return x
    def either(g,*makes):
        """Parts of which only one runs."""
        old=set(g.gone); held=set(g.held); vs=list(g.vars); ps=list(g.ptrs); o=[]; after=set(); lots=set()
        for m in makes: g.gone=set(old); g.held=set(held); g.vars=list(vs); g.ptrs=list(ps); o.append(m()); after|=g.gone; lots|=g.held
        g.gone=after; g.held=lots; g.vars=vs; g.ptrs=ps; return o
    def view(g,d=1):
        """A `&str` into a field."""
        r=g.r; q=[(p,t) for t in('str','str','[str]') for p,_ in g.places(t)]; k=r.random()
        if g.ptrs and k<.1: return r.choice(g.ptrs)
        if not q or k<.12: return r.choice(['&zero','"lit"'])
        p,t=r.choice(q); g.held.add(p); x=f'&{p}' if t=='str' and r.random()<.7 else f'{p}[0..4]' if t=='str' else f'&{p}[0]'
        return f'keep({x}, {g.val("str",0)})' if d and r.random()<.1 else x
    def body(g,d,n=None):
        """A block with statements. What is made in it ends there."""
        vs,ps=list(g.vars),list(g.ptrs); o='\n'.join(g.stmt(d-1) for _ in range(n or g.r.choice([1,1,2,3]))); g.vars,g.ptrs=vs,ps; return o
    def stmt(g,d=2):
        r=g.r; k=r.random(); t=r.choice(['str','str','str','[str]','In','In','U','str?','C','map','E','&str','[&str]','K'])
        if k<.24:
            x=g.val(t); v=g.new('v')
            if t in('In','U'): g.vars.append((v,t))
            return f'let mut {v} = {x}' if t not in('str?','[&str]','&str') else f'let mut {v}: {t} = {x}'
        if k<.46:   # a field gets a new value
            q=[(p,u) for p,u in g.places(None,False) if '.' in p and u!='&mut In']; lost=[(p,u) for p,u in q if p in g.gone] or [(x,next(u for p,u in g.every() if p==x)) for x in sorted(g.gone) if any(p==x for p,_ in g.every())]
            if lost and r.random()<.7: q=lost
            q=[x for x in q if g.free(x[0])]
            if not q: return 's(&zero)'
            p,u=r.choice(q); x=g.val(u); g.gone={y for y in g.gone if y!=p and not y.startswith(p+'.')}; return f'{p} = {x}'
        if k<.54: return f'let n{g.new("")} = eat({g.val(t)})'
        if k<.58: return f's({g.view()})'
        if k<.66:
            v=g.new('p'); x=g.view(); g.ptrs.append(v); return f'let mut {v} = {x}'
        if k<.72 and g.h: return r.choice([lambda:f'h.p = {g.view()}',lambda:f'h.ps.push({g.view()})'])()
        if k<.75: return f'let n{g.new("")} = look({g.view()}, {g.val("In")})'
        if k<.77: x=g.view(); return f'let k{g.new("")} = K(p: {x}, own: {g.val("str",1)})'
        if d>0:
            if k<.85:
                c=g.cond(); way=r.random()
                if way<.25: x=g.body(d,1); q=set(g.gone); return f'if {c} {{ {x}\n{r.choice(["return","break","continue"]) if g.loop else "return"} }}'
                a,b=g.either(lambda:g.body(d),lambda:g.body(d) if way<.6 else ''); return f'if {c} {{ {a} }}'+(f' else {{ {b} }}' if b else '')
            if k<.90:
                g.loop+=1; old=set(g.gone); x=g.body(d,r.choice([2,3])); g.loop-=1; v=g.new('i'); back=[]
                for p in sorted(g.gone-old):   # it has to be there again in the next round
                    u=next((u for q,u in g.every() if q==p),None)
                    if u and u!='&mut In' and r.random()<.95: back.append(f'{p} = {g.make(u)}'); g.gone.discard(p)
                return f'for {v} in 0..2 {{ {x}'+''.join('\n'+y for y in back)+' }'
            if k<.93:
                q=[p for p,_ in g.places('[str]') if g.free(p)]
                if q:
                    p=r.choice(q); v=g.new('x'); g.loop+=1; g.held.add(p); x=g.body(d,1); g.loop-=1
                    return f'for {v} in {r.choice(["","&"])}{p} {{ s({v})\n{x} }}'
            if k<.96:
                x=g.val('str?'); x='o_of(way, 1)' if 'none' in x else x; v=g.new('v'); old=set(g.gone); y=g.stmt(0); g.gone=old; return f'let mut {v} = {x} else {{ {y}\nreturn }}'
            if k<.98:
                x=g.val('E'); a,b=g.new('a'),g.new('b')
                def rest(): g.vars.append((b,'In')); return g.body(d,1)
                l=g.either(lambda:g.body(d,1),rest,lambda:g.body(d,1)); return f'when {x} {{ Text({a}) {{ {l[0]} }}\nRest({b}) {{ {l[1]} }}\nNon {{ {l[2]} }} }}'
        q=[p for p,_ in g.places('In')]
        if not q: return 's(&zero)'
        p=r.choice(q); return r.choice([f'inner(&mut {p}).push_str("x")',f'{p}.l.push({g.val("str",1)})',f'let n{g.new("")} = eat({p}.copy())'])
    def every(g):
        o=[]
        def go(p,u):
            o.append((p,u))
            for f,w in PARTS.get(u,()): go(f'{p}.{f}',w)
        for v,u in g.vars: go(v,u)
        return o
    def make_fn(g,i):
        r=g.r; g.h=r.random()<.6; pre=['let zero = long(8)','let mut far = i_of(50)','let mut near = long(51)']; param=r.random()<.3; own=[]; more=[]
        for v,t in r.sample([('b','B'),('u','U'),('m','M'),('g','G'),('c','B'),('w','W'),('w1','W')],r.choice([1,1,2])):
            own.append((v,g.make(t))); more.append((v,t))
            if not param: g.vars.append((v,t))   # the next one can point into it
        g.vars=more; lets=[f'let mut {v} = {x}' for v,x in own]; late=r.random()<.3
        if g.h: pre.insert(len(pre) if late else 1,'let mut h = H(p: &zero, ps: [])')
        b=[g.stmt() for _ in range(r.choice([2,3,4,5]))]; end=[]
        for v in g.ptrs:
            if r.random()<.5: end.append(f's({v})')
        for p,_ in r.sample(q,min(len(q),2)) if (q:=g.places('str')) else (): end.append(f's(&{p})')
        lost=[p for p,_ in g.places('str',False)]; back=[f'{p} = long(9)' for p in r.sample(lost,min(2,len(lost)))] if r.random()<.5 else []
        use=['s(h.p)','all(&h.ps)']*(g.h and r.random()<.8); tail=r.choice([back+use,use+back,end+back+use,back+end,use+end+back])
        if (q:=[p for p,_ in g.places('W')]) and r.random()<.6:   # a part that closes points at `near`, which changes. Is the part still there?
            p=r.choice(q); x=f'let n{g.new("")} = eat({p}.k)'; tail+=[f'{p}.k = K(p: &near, own: {g.long()})',x if r.random()<.5 else f'if {g.cond()} {{ {x} }}',f'near = {g.long()}']
        if not param: return f'fn go{i}(way: int) {{\n'+'\n'.join(pre+lets+b+tail)+'\n}\n'
        ps=', '.join(f'{v}: {t+"[In]"*(t=="G")}' for v,t in g.vars[:len(own)])   # the function owns them
        again=[f'let mut {v} = {v}0' for v,_ in own]
        return f'fn in{i}({ps.replace(": ","0: ")}, zero0: &str, way: int) {{\nlet zero = long(8)\n'+'\n'.join(pre[1:]+again+b+tail)+f'\n}}\nfn go{i}(way: int) {{\nlet zero = long(8)\nlet mut far = i_of(50)\nin{i}('+', '.join(x for _,x in own)+', &zero, way)\n}\n'

eightways.test(HEAD,lambda r,i:(i,Case(r).make_fn(i))[1])
