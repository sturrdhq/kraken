"""The order of things inside one statement. Arguments, indexes and targets are blocks (`if`, `when`, `{ }`) that change pointers and
data, some parts only run sometimes (`&&`, `||`, `else`, `? :`), and values that close themselves are made in the middle and close
when the statement ends. What the compiler accepts runs with memory checks, and everything that was made has to be freed.
Usage: orderfuzz.py <kraken> <out> <seed> <count> [-v], with 80 functions for each of `count`."""
import collections,concurrent.futures as cf,os,random,re,subprocess,sys
from ask import ask,run
HERE=os.path.dirname(os.path.abspath(__file__))
HEAD='''struct B { xs: [str], rows: [[str]], m: [int: str], t: str, n: int
fn add(&mut self, s: str) -> int { self.xs.push(s)
return 0 }
fn wipe(&mut self, s: str) -> int { self.xs = [s, long(31)]
self.t = long(32)
self.rows = [[long(33)]]
self.m = [0: long(34)]
return 0 }
fn at(&self, i: int) -> &str { return &self.xs[i] }
fn list(&mut self) -> &mut [str] { return &mut self.xs }
fn size(&self) -> int { return 0 } }
struct H { p: &str, ps: [&str]
fn keep(&mut self from p, p: &str) -> int { self.p = p
self.ps.push(p)
return 0 } }
struct V { v: &str
auto fn close(self) { s(self.v) } }
struct M { b: &mut B
auto fn close(self) { self.b.wipe(long(40)) } }
struct K { h: &mut H, v: &str
auto fn close(self) { self.h.keep(self.v) } }
enum C { One(&str), Two(&str, int), Non }
struct T { v: &str, n: int, w: &str }
fn long(n: int) -> str { return f"text number {n} that is long enough for the heap" }
fn b_of(n: int) -> B { return B(xs: [long(n), long(n + 1)], rows: [[long(n + 2)], [long(n + 3)]], m: [0: long(n + 4)], t: long(n + 5), n: 0) }
fn s(x: &str) { if x.len() > 0 { print(x[0..1]) } print(x) }
fn all(l: &[&str]) { for x in l { s(x) } }
fn num(v: &V) -> int { s(v.v)
return 0 }
fn numm(m: &M) -> int { s(&m.b.t)
return 0 }
fn numk(k: &K) -> int { s(k.v)
return 0 }
fn word(v: &V) -> str { return long(42) }
fn made(v: &V) -> [str] { return [long(43), long(44)] }
fn text(h: &mut H from p, p: &str) -> str { h.keep(p)
return long(45) }
fn fresh(h: &mut H from p, p: &str) -> [str] { h.keep(p)
return [long(46), long(47)] }
fn pick(a: &str, b: &str) -> &str from a, b { return yes() ? a : b }
fn texts(a: &[str]) { for x in a { s(x) } }
fn three(a: &str, n: int, m: int) -> &str from a { return a }
fn opt(x: &str, y: bool) -> &str? { if y { return x }
return none }
fn same(b: &mut B) -> &mut B { return b }
fn yes() -> bool { return 1 > 0 }
fn on(way: int, i: int) -> bool { let half = i > 1 ? way / 4 : i > 0 ? way / 2 : way
return half % 2 == 1 }
'''
class Case:
    """One function. An expression has a type: `text` is a str, `view` a &str, `list` a [str], `num` an int, `flag` a bool, and `to`
    a &mut B. Every number is 0, so that it can be an index."""
    def __init__(g,r):
        g.r=r; g.n=0; g.loop=0; g.quiet=False; g.views=[]; g.ptr=r.random()<.35; g.param=r.random()<.25
        g.vars=[v for v,p in(('p',.5),('r',.45),('h',.8),('w',.2)) if r.random()<p]
        if 'h' in g.vars and not g.param and r.random()<.35: g.vars.append('q')   # a `&mut H` that leads to `h` or to `h2`
    def new(g,x): g.n+=1; return x+str(g.n)
    def pl(g):
        """Something of type B."""
        q=['b']*5+['c']*2+['r']*4*('r' in g.vars)
        return g.r.choice(q)
    def to(g,d):
        r=g.r; v=r.choice(['b','b','c']); a=f'&mut {"*" if g.param else ""}{v}'
        if 'r' in g.vars and r.random()<.35: a=r.choice(['r','&mut *r'])
        if d<1 or r.random()<.5: return a
        return r.choice([lambda:f'same({g.to(d-1)})',lambda:g.block('to',d),lambda:g.block('to',d),lambda:f'{g.flag(d-1)} ? {g.to(0)} : {g.to(d-1)}'])()
    def deep(g,d): return d>0 and g.r.random()<.62
    def view(g,d):
        r=g.r; q=[lambda:f'&{g.pl()}.xs[{g.num(d-1)}]']*4+[lambda:f'&{g.pl()}.t']*2+[lambda:f'{g.pl()}.at({g.num(d-1)})',lambda:f'&{g.pl()}.rows[{g.num(d-1)}][{g.num(d-1)}]',lambda:f'&{g.pl()}.m[0]',lambda:'&zero']
        q+=[lambda:'p']*2*('p' in g.vars)+[lambda:f'{g.hp()}.p']*('h' in g.vars)+[lambda:r.choice(g.views)]*2*bool(g.views)+[lambda:f'&w[{g.num(d-1)}]']*3*('w' in g.vars)
        if g.deep(d): q=[lambda:g.block('view',d)]*3+[lambda:f'pick({g.view(d-1)}, {g.view(d-1)})',lambda:f'three({g.view(0)}, {g.num(d-1)}, {g.num(d-1)})',lambda:f'(opt({g.view(d-1)}, {g.flag(d-1)}) else {g.view(d-1)})',lambda:f'({g.flag(d-1)} ? {g.view(d-1)} : {g.view(d-1)})']
        return r.choice(q)()
    def text(g,d):
        q=[lambda:f'long({g.r.randrange(9)})']
        if g.deep(d): q=[lambda:g.block('text',d)]*3+[lambda:f'word(&V(v: {g.view(d-1)}))']*2+[lambda:f'({g.view(d-1)}).copy()',lambda:f'replace(&mut {g.pl()}.t, {g.text(d-1)})',lambda:f'({g.pl()}.xs.remove({g.num(d-1)}) else {g.text(d-1)})',lambda:g.joined(d),lambda:f'({g.flag(d-1)} ? {g.text(d-1)} : {g.text(d-1)})']+[lambda:f'text({g.h(d-1)}, {g.view(d-1)})']*3*('h' in g.vars)
        return g.r.choice(q)()
    def joined(g,d):
        for _ in range(20):
            x=g.num(d-1)
            if '"' not in x: return f'f"{{{g.pl()}.t}} {{{x}}}"'
        return 'long(1)'
    def then(g,make,use):
        """A new variable that is used right away."""
        k=g.new('k'); return f'let {k} = {make}\n{use.replace("K",k)}'
    def h(g,d=0):
        """A `&mut H`."""
        if 'q' not in g.vars: return 'h' if g.param else '&mut h'
        return g.r.choice(['&mut h','&mut h2','q','&mut *q']) if d<1 or g.r.random()<.6 else g.block('h',d)
    def hp(g): return g.r.choice(['h','h2','q','q']) if 'q' in g.vars else 'h'
    def aim(g,d,only=None):
        """A pointer variable gets another value."""
        v=only or g.r.choice([v for v in 'pprrqqww' if v in g.vars]); return f'{v} = '+{'p':g.view,'r':g.to,'q':g.h,'w':g.items}[v](d)
    def items(g,d):
        """A `&[str]`."""
        return f'&{g.pl()}.xs' if d<1 or g.r.random()<.6 else g.r.choice([lambda:g.block('items',d),lambda:f'({g.flag(d-1)} ? {g.items(0)} : {g.items(d-1)})',lambda:f'&{g.pl()}.rows[{g.num(d-1)}]'])()
    def change(g,v): return f'{v}.'+g.r.choice(['wipe(long(5))','xs = [long(6)]','xs.push(long(7))','t = long(8)'])
    def sometimes(g,d):
        """A pointer changes in a part that may not run. Then what it could lead to changes, and the pointer is used."""
        r=g.r; v=r.choice([v for v in 'prqw' if v in g.vars]); a=lambda: g.aim(r.choice([0,0,d]),v); k=g.new('k'); f=lambda: g.flag(0); o=r.choice('bc'); star='*' if g.param else ''
        first={'p':f'p = {r.choice([f"&{o}.xs[0]",f"&{o}.t"])}','w':f'w = &{o}.xs','r':f'r = &mut {star}{o}','q':f'q.p = &{o}.t'}[v]
        x=r.choice([lambda:f'{{ {a()}; {f()} }}',lambda:f'if {f()} {{ {a()}; {f()} }} else {{ {a()}; {f()} }}'])()
        st=r.choice([f'let {k} = {f()} && {x}',f'let {k} = {f()} || {x}',f'let {k} = opt({g.view(0)}, {f()}) else if {f()} {{ {a()}; "none" }} else {{ {a()}; "nothing" }}',f'let {k} = {f()} && {f()} && {x}',f'if {f()} && {x} {{ }}'])
        return '\n'.join([first]*(r.random()<.8)+[st,g.change(o),{'p':'s(p)','r':'s(&r.t)','w':'texts(w)','q':'s(q.p)'}[v]])
    def moves(g,d):
        """The pointer in the target changes while the value is made. Then the data changes, and both places are used."""
        r=g.r; o=r.choice('bc'); g.quiet=r.random()<.8
        if 'w' in g.vars and r.random()<('q' not in g.vars or .4):
            k=g.new('k'); a,z=r.sample('bc',2); go=r.choice([f'w = &{z}.xs',g.aim(d,'w')]); i=r.choice([f'{{ {go}; 0 }}',f'if {g.flag(0)} {{ {go}; 0 }} else {{ 0 }}'])
            st=r.choice([f'let {k} = &w[{i}]',f'let {k} = pick(&w[{i}], &w[0])',f'let {k} = pick(&w[0], &w[{i}])',f'let {k}: &str = {g.flag(0)} ? &w[{i}] : &zero'])
            return '\n'.join([f'w = &{a}.xs',st,g.change(z),f's({k})'])
        view=r.choice([f'&{o}.xs[0]',f'&{o}.t']); go=r.choice(['q = &mut h2','q = &mut h',g.aim(d,'q')])
        val=r.choice([f'{{ {go}; {view} }}',f'if {g.flag(0)} {{ {go}; {view} }} else {{ {g.view(0)} }}',f'if {g.flag(0)} {{ {g.view(0)} }} else {{ {go}; {view} }}',f'pick({view}, {{ {go}; {g.view(0)} }})',f'three({view}, {{ {go}; 0 }}, {g.num(0)})'])
        st=r.choice([f'q.p = {val}',f'q.ps.push({val})',f'q.keep({val})',f'numk(&K(h: &mut *q, v: {val}))',f'let {g.new("k")} = text(&mut *q, {val})'])
        return '\n'.join([st,g.change(o),r.choice(['s(h.p)\nall(&h.ps)','s(h2.p)\nall(&h2.ps)','s(h2.p)\nall(&h2.ps)','s(h.p)\nall(&h.ps)\ns(h2.p)\nall(&h2.ps)'])])
    def holds(g,d):
        """A pointer that is made first. Then blocks run, and one of them changes the data. The pointer is used after that."""
        r=g.r; o=r.choice('bbcr') if 'r' in g.vars else r.choice('bbc'); view=r.choice([f'&{o}.xs[0]',f'&{o}.t',f'{o}.at(0)',f'&{o}.rows[0][0]'])
        hit=r.choice([f'{o}.wipe(long(5))',f'{{ {o}.xs = [long(6)]; {o}.t = long(7); 0 }}',f'numm(&M(b: &mut {"*" if g.param or o=="r" else ""}{o}))'])
        def some(x): return r.choice([lambda:x,lambda:f'if {g.flag(0)} {{ 0 }} else {{ {x} }}',lambda:f'if {g.flag(0)} {{ {x} }} else {{ {g.small(0)}; 0 }}',lambda:f'({g.flag(0)} ? 0 : {x})',lambda:f'{{ {g.small(0)}; {x} }}',
            lambda:f'when C.Two(&zero, 0) {{ One(x) {{ 0 }} Two(x, y) {{ {x} }} Non {{ 0 }} }}'])()
        a,b=r.choice([(some(hit),g.num(0)),(g.block('num',max(d,1)),some(hit)),('{ 0 }',some(hit)),(f'if {g.flag(0)} {{ 0 }} else {{ 0 }}',some(hit))]); k=g.new('k')
        return r.choice([f's(three({view}, {a}, {b}))',f'print({view}, {a}, {b})',f'let {k} = T(v: {view}, n: {a} + {b}, w: "x")\ns({k}.v)',f'let {k} = [{view}, word(&V(v: "x")).len() == 0 ? "y" : "z", if {b} == 0 {{ "a" }} else {{ "b" }}]\nall(&{k})'])
    def list(g,d):
        q=[lambda:f'[{g.text(d-1)}, {g.text(0)}]']
        if g.deep(d): q=[lambda:g.block('list',d)]*3+[lambda:f'made(&V(v: {g.view(d-1)}))']*2+[lambda:f'{g.pl()}.xs.copy()',lambda:f'replace(&mut {g.pl()}.xs, {g.list(d-1)})',lambda:f'[{g.text(d-1)}, {g.text(d-1)}]']+[lambda:f'fresh({g.h(d-1)}, {g.view(d-1)})']*3*('h' in g.vars)
        return g.r.choice(q)()
    def num(g,d):
        q=[lambda:'0']*3+[lambda:f'{g.pl()}.n']
        if g.deep(d): q=[lambda:g.block('num',d)]*3+[lambda:f'num(&V(v: {g.view(d-1)}))']*2+[lambda:f'{g.pl()}.add({g.text(d-1)})',lambda:f'{g.pl()}.wipe({g.text(d-1)})',lambda:f'numm(&M(b: {g.to(d-1)}))',lambda:f'({g.num(d-1)} + {g.num(d-1)})',lambda:f'({g.flag(d-1)} ? {g.num(d-1)} : {g.num(d-1)})',lambda:f'{g.pl()}.size()']+[lambda:f'{g.hp()}.keep({g.view(d-1)})',lambda:f'{g.hp()}.keep({g.view(d-1)})',lambda:f'numk(&K(h: {g.h(d-1)}, v: {g.view(d-1)}))']*('h' in g.vars)
        return g.r.choice(q)()
    def flag(g,d):
        q=[lambda:f'on(way, {g.r.randrange(3)})',lambda:f'!on(way, {g.r.randrange(3)})']
        if g.deep(d): q=[lambda:f'({g.flag(d-1)} && {g.flag(d-1)})',lambda:f'({g.flag(d-1)} || {g.flag(d-1)})',lambda:g.block('flag',d),lambda:f'{g.num(d-1)} == 0',lambda:f'{g.view(d-1)} == {g.view(d-1)}']
        return g.r.choice(q)()
    def block(g,t,d):
        r=g.r; val=getattr(g,t); c=r.random()
        def body(names=(),n=None):
            old=len(g.views); g.views+=names; b=[g.small(d-1) for _ in range(r.choice([0,1,1,2]) if n is None else n)]; x=val(d-1); del g.views[old:]
            if r.random()<.04: x=g.leave()
            return '{ '+'; '.join(b+[x])+' }'
        if c<.6: return f'if {g.flag(d-1)} {body()} else {body()}'
        if c<.8: return body(n=r.choice([1,1,2]))
        x,y,z=g.new('x'),g.new('y'),g.new('z'); w=r.choice([f'C.One({g.view(d-1)})',f'C.Two({g.view(d-1)}, {g.num(d-1)})'])
        return f'when {w} {{ One({x}) {body((x,))} Two({y}, {z}) {body((y,))} Non {body()} }}'
    def leave(g): return g.r.choice(['break','continue']) if g.loop and g.r.random()<.6 else 'return'
    def small(g,d):
        """A statement in a block."""
        q=[lambda:f'{g.pl()}.xs.push({g.text(d)})',lambda:f'{g.pl()}.xs = {g.list(d)}',lambda:f'{g.pl()}.t = {g.text(d)}',lambda:f'{g.pl()}.wipe({g.text(d)})',lambda:f'{g.pl()}.xs[{g.num(d)}] = {g.text(d)}']
        if not g.param: q.append(lambda:f'{g.r.choice("bc")} = b_of({g.r.randrange(9)})')
        if set(g.vars)&set('prqw'): q+=[lambda:g.aim(d)]*6
        if 'h' in g.vars: q+=[lambda:f'{g.hp()}.p = {g.view(d)}',lambda:f'{g.hp()}.ps.push({g.view(d)})',lambda:f'{g.hp()}.keep({g.view(d)})']
        return g.r.choice(q)()
    def big(g,d):
        """The statement that everything is about."""
        r=g.r; b=g.pl
        q=[lambda:f'{b()}.xs = {g.list(d)}',lambda:f'{b()}.xs.push({g.text(d)})',lambda:f'{b()}.xs[{g.num(d)}] = {g.text(d)}',lambda:f'{b()}.t = {g.text(d)}']*2
        q+=[lambda:f'{b()}.xs.insert({g.num(d)}, {g.text(d)})',lambda:f'{b()}.xs.append({g.list(d)})',lambda:f'{b()}.list()[{g.num(d)}] = {g.text(d)}',lambda:f'{b()}.list().push({g.text(d)})',lambda:f'{b()}.rows[{g.num(d)}][{g.num(d)}] = {g.text(d)}',
            lambda:f'{b()}.rows[{g.num(d)}] = {g.list(d)}',lambda:f'{b()}.rows[{g.num(d)}].push({g.text(d)})',lambda:f'{b()}.m[{g.num(d)}] = {g.text(d)}',lambda:f'{b()}.m.remove({g.num(d)})',lambda:f'{b()}.xs.remove({g.num(d)})',lambda:f'{b()}.xs.truncate({g.num(d)} + 1)',lambda:f'{b()}.xs.swap({g.num(d)}, {g.num(d)})',
            lambda:f'{b()}.add({g.text(d)})',lambda:f'{b()}.wipe({g.text(d)})',lambda:f'{b()}.n += {g.num(d)}',lambda:f'print({g.view(d)}, {g.view(d)})',lambda:f'replace(&mut {b()}.t, {g.text(d)})',lambda:f's({g.view(d)})',lambda:f'same({g.to(d)}).xs = {g.list(d)}',lambda:f'same({g.to(d)}).xs.push({g.text(d)})',lambda:f'same({g.to(d)}).t = {g.text(d)}',
            lambda:f'let {g.new("k")} = {g.flag(d)}',lambda:f'let {g.new("k")} = [{g.view(d)}, {g.view(d)}]',lambda:f'numm(&M(b: {g.to(d)}))',lambda:f'if {g.flag(d)} {{ {g.small(1)} }}',lambda:f'let {g.new("k")} = {g.joined(d)}']
        # A pointer that is made first, and then other parts of the statement run.
        q+=[lambda:f's(three({g.view(0)}, {g.num(d)}, {g.num(d)}))',lambda:f'print({g.view(0)}, {g.num(d)}, {g.view(d)})',lambda:g.then(f'T(v: {g.view(0)}, n: {g.num(d)}, w: {g.view(d)})','s(K.v)'),lambda:g.then(f'[{g.view(0)}, {g.view(d)}, {g.view(d)}]','all(&K)'),
            lambda:g.then(f'C.Two({g.view(0)}, {g.num(d)})','when K { One(x) { } Two(x, y) { s(x) } Non { } }'),lambda:f'print({g.view(0)} == {g.view(d)})']*2+[lambda:g.holds(d-1)]*7
        q.append(lambda:f'{"*" if g.param else ""}{r.choice("bc")} = B(xs: {g.list(d)}, rows: [{g.list(0)}], m: [{g.num(d)}: {g.text(d)}], t: {g.text(d)}, n: {g.num(d)})')
        if 'h' in g.vars: q+=[lambda:f'{g.hp()}.p = {g.view(d)}',lambda:f'{g.hp()}.keep({g.view(d)})',lambda:f'{g.hp()}.ps.push({g.view(d)})',lambda:f'numk(&K(h: {g.h(d)}, v: {g.view(d)}))']*(4 if 'q' in g.vars else 1)
        if set(g.vars)&set('prqw'): q+=[lambda:g.aim(d)]*2+[lambda:g.sometimes(d-1)]*3+[lambda:g.moves(d-1)]*5*('q' in g.vars or 'w' in g.vars)
        def loop():
            g.loop+=1; k=g.new('i'); x=g.new('x'); w=r.randrange(3)
            if w==0: b_=f'for {k} in 0..2 {{ {g.big(d-1)}\n{g.small(1)} }}'
            elif w==1: g.views.append(x); b_=f'for {x} in &{b()}.xs {{ {g.big(d-1)} }}'; g.views.pop()
            else: b_=f'let mut {k} = 0\nwhile {k} < 2 && {g.flag(d)} {{ {k} += 1\n{g.big(d-1)} }}'
            g.loop-=1; return b_
        if d>1: q+=[loop]*3
        return r.choice(q)()
    def make(g,i):
        r=g.r; star='*' if g.param else ''; pre=[] if g.param else ['let mut b = b_of(10)','let mut c = b_of(20)']; b=[]
        if 'h' in g.vars and not g.param: pre.insert(0 if r.random()<.08 else 2,'let mut h = H(p: &zero, ps: [])'+'\nlet mut h2 = H(p: &zero, ps: [])'*('q' in g.vars))
        if 'p' in g.vars: b.append(f'let mut p: &str = {r.choice(["&zero","&b.xs[0]","&b.t","&c.xs[0]"])}')
        if 'r' in g.vars: b.append(f'let mut r = &mut {star}{r.choice("bc")}')
        if 'q' in g.vars: b.append('let mut q = &mut h')
        if 'w' in g.vars: b.append(f'let mut w: &[str] = &{r.choice("bc")}.xs')
        if r.random()<.3: b.append(g.small(1))
        b.append(g.big(r.choice([1,2,2,3])))
        if r.random()<.25: b.append(g.big(1))
        for v,u in('p','s(p)'),('r','s(&r.t)\nfor x in &r.xs { s(x) }'),('w','texts(w)'),('q','s(q.p)'):
            if v in g.vars and not g.quiet and r.random()<.6: b.append(u)
        end=[f'{v}.wipe(long(9))' for v in 'bc' if r.random()<.5]
        if 'h' in g.vars and not g.quiet and r.random()<.75: (end if r.random()<.5 else b).append('s(h.p)\nall(&h.ps)'+'\ns(h2.p)\nall(&h2.ps)'*('q' in g.vars))
        if 'p' in g.vars and r.random()<.2: end.append('s(p)')
        if not g.param: return f'fn go{i}(way: int) {{\nlet zero = long(8)\n'+'\n'.join(pre+b+end+['s(&b.t)','s(&c.t)'])+'\n}\n'
        ps='b: &mut B, c: &mut B'+(', h: &mut H from b, c, zero' if 'h' in g.vars else '')+', zero: &str, way: int'
        code=f'fn in{i}({ps}) {{\n'+'\n'.join(b+end).replace('&zero','zero')+'\n}\n'
        hs=['let mut h = H(p: &zero, ps: [])']*('h' in g.vars); a='&mut b, &mut c'+', &mut h'*('h' in g.vars)+', &zero, way'; use=['s(h.p)','all(&h.ps)']*('h' in g.vars)
        return code+f'fn go{i}(way: int) {{\nlet zero = long(8)\nlet mut b = b_of(10)\nlet mut c = b_of(20)\n'+'\n'.join(hs+[f'in{i}({a})']+use+['b.wipe(long(9))','s(&b.t)'])+'\n}\n'
def main(ids): return 'fn main() {\n'+''.join(f'print("@{i}")\nfor way in 0..8 {{ go{i}(way) }}\n' for i in ids)+'}\n'

def one(seed):
    """Gives how many functions were tried, how many were accepted, what is wrong, and the reasons for the refusals."""
    r=random.Random(seed); cases=[(i,Case(r).make(i)) for i in range(80)]; tried=len(cases); b=f'{D}{seed}'; why=collections.Counter(); bads=[]
    def write(cases,f):
        src=HEAD; at=[]
        for x in cases: at.append((src.count('\n')+1,x)); src+=x[1]
        at.append((src.count('\n')+1,None)); open(f,'w').write(src+main([c[0] for c in cases])); return at
    def test(cases,b):
        """Runs these functions. Gives what went wrong and the last function that ran."""
        write(cases,b+'.kr'); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong or q.returncode: return wrong or 'EMIT '+q.stderr[:300],None
        open(b+'.c','w').write(q.stdout)
        c=subprocess.run(['clang','-std=c11','-fwrapv','-w','-O1','-include','stdlib.h','-include','stdio.h','-include',os.path.join(HERE,'tools','track.h'),'-fsanitize=address,undefined','-fno-sanitize-recover=all',b+'.c','-o',b,'-lm'],capture_output=True,text=True)
        if c.returncode: return 'CLANG '+c.stderr[:400],None
        x,wrong=run(b)
        if wrong: return wrong,None
        k=re.findall(r'^@(\d+)$',x.stdout,flags=re.M)
        if x.returncode: return ' '.join(re.findall(r'(?:ERROR: |runtime error: |kraken panic: |panic: ).*',x.stderr))[:160] or f'EXIT {x.returncode} {x.stderr[:160]}',int(k[-1]) if k else None
        return ('LEAK' if 'LEAKED' in x.stderr else ''),None
    while True:
        at=write(cases,b+'.kr'); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong:
            stops=set()
            for c in cases:   # Which functions is it? The first one is kept as a file, and the test goes on without them.
                one_=f'{b}_stops{c[0]}.kr'; write([c],one_); w=ask(K,'emit-c',one_)[1]
                if w and not stops: bads.append(w)
                else: os.remove(one_)
                if w: stops.add(c[0])
            if not stops: return seed,0,0,bads+[wrong],why
            cases=[c for c in cases if c[0] not in stops]; continue
        if q.returncode==0: break
        drop=set()
        for m,l in re.findall(r'^error: (.*)\n\s+--> .*?:(\d+):\d+',q.stderr,flags=re.M):
            if int(l)<at[0][0]: return seed,0,0,[f'REFUSED IN THE FIXED PART {b}.kr:{l} {m}'],why
            x=next(x for a,x in reversed(at) if a<=int(l))
            if x is None: return seed,0,0,[f'REFUSED IN MAIN {b}.kr:{l} {m}'],why
            if x[0] not in drop: why[re.sub(r'`[^`]*`','_',m)[:110]]+=1
            drop.add(x[0])
        if not drop: return seed,0,0,['CAN NOT PLACE '+q.stderr[:300]],why
        cases=[c for c in cases if c[0] not in drop]
    good=len(cases)
    while cases and len(bads)<8:
        w,k=test(cases,b)
        if not w: break
        if k is None and w!='LEAK': return seed,tried,good,bads+[f'{w} before the first function: {b}.kr'],why
        if k is None:   # a leak: which half has it?
            q=cases
            while len(q)>1:
                half=q[:len(q)//2]; q=half if test(half,b+'_h')[0]=='LEAK' else q[len(q)//2:]
            k=q[0][0]
        c=next(c for c in cases if c[0]==k); cases=[c for c in cases if c[0]!=k]
        if re.match('kraken panic: .*(index out of bounds|key not found)',w): continue   # a list or a map without the item
        f=f'{b}_bad{k}.kr'; write([c],f); bads.append(f'{"LEAK" if w=="LEAK" else "MEMORY" if "ERROR" in w else "STOPPED"} {f} {w}')
    for e in('.kr','.c','','_h','_h.kr','_h.c'):
        if os.path.exists(b+e): os.remove(b+e)
    return seed,tried,good,bads,why

K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
ran=tried=bad=0; why=collections.Counter()
with cf.ThreadPoolExecutor(4) as ex:
    for sd,t,n,bads,w in ex.map(one,range(SEED,SEED+COUNT)):
        tried+=t; ran+=n; bad+=bool(bads); why+=w
        for x in bads: print(sd,x)
if '-v' in sys.argv:
    for m,n in why.most_common(40): print(n,m)
print(f'{ran} of {tried} functions accepted; {bad} programs with a problem')
