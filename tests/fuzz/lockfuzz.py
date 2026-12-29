"""Pointer variables that get a new value while something still uses the old one. A loop, a call, a new struct or a variable keeps a
pointer that was made through `r`. Then `r` points somewhere else, but maybe not in every branch or in every round, and after
that something changes the data. What the compiler accepts runs with memory checks.
Usage: lockfuzz.py <kraken> <out> <seed> <count> [-v], with 80 functions for each of `count`."""
import eightways
HEAD='''struct B { xs: [str], m: [int: str], t: str, n: int
fn wipe(&mut self) -> int { self.xs = [long(31), long(32), long(33)]
self.m = [0: long(34), 1: long(35)]
self.t = long(36)
return 0 }
fn grow(&mut self) -> int { for i in 0..9 { self.xs.push(long(i)) }
return 0 }
fn read(&self, n: int, m: int) -> int { s(&self.t)
return 0 }
fn put(&mut self, n: int, m: int) -> int { self.t = long(37)
return 0 }
fn text(&self) -> &str { return &self.t } }
struct Q { a: &str, n: int, m: int }
struct W { r: &mut B, n: int }
struct L { l: &[str], n: int }
enum E { Yes(int), No }
fn long(n: int) -> str { return f"text number {n} that is long enough for the heap" }
fn b_of(n: int) -> B { return B(xs: [long(n), long(n + 1), long(n + 2)], m: [0: long(n + 3), 1: long(n + 4)], t: long(n + 5), n: 0) }
fn s(x: &str) { if x.len() > 0 { print(x[0..1], x.len()) } }
fn all(l: &[str]) { for x in l { s(x) } }
fn on(way: int, i: int) -> bool { return (way >> i) & 1 == 1 }
fn o_of(way: int, i: int) -> int? { if on(way, i) { return 1 }
return none }
fn e_of(way: int, i: int) -> E { return on(way, i) ? E.Yes(1) : E.No }
fn see(a: &str, n: int, m: int) -> int { s(a)
return 0 }
fn list(a: &[str], n: int, m: int) -> int { all(a)
return 0 }
fn change(b: &mut B, n: int, m: int) -> int { b.wipe()
return 0 }
fn wipe(b: &mut B) -> int { return b.wipe() }
'''
class Case:
    def __init__(g,r): g.r=r; g.ptrs=['r']; g.n=0; g.loop=0
    def new(g,x): g.n+=1; return f'{x}{g.n}'
    def on(g): return f'on(way, {g.r.randrange(3)})'
    def target(g):
        """What a pointer variable can get: another struct, or the same one again."""
        r=g.r; return r.choice(['&mut *a','&mut *b','&mut *b','&mut *c',*[x for p in g.ptrs for x in(f'&mut *{p}',p)]])
    def turn(g): return f'{g.r.choice(g.ptrs)} = {g.target()}'
    def change(g):
        r=g.r; p=r.choice(g.ptrs*3+['a','b','c']); return r.choice([f'{p}.wipe()',f'{p}.wipe()',f'{p}.grow()',f'{p}.t = long(40)',f'{p}.xs = [long(41)]',f'{p}.xs.push(long(42))',f'{p}.m[7] = long(43)',f'wipe({p})',f'{p}.xs.clear()',f'*{p} = b_of(50)'])
    def look(g): p=g.r.choice(g.ptrs+['b']); return g.r.choice([f's(&{p}.t)',f'all(&{p}.xs)'])
    def leave(g): return g.r.choice((['break','continue'] if g.loop else [])+['return'])
    def some(g,d):
        """One or two statements for the inside of a branch."""
        r=g.r; q=[g.turn() if r.random()<.75 else g.stmt(d-1)]
        if r.random()<.25: q.append(g.change())
        if r.random()<.15: q.append(g.leave())
        return '; '.join(q)
    def before_value(g,x):
        """`x` in front of a value in the same block: a `return` at its end would leave first, and then nothing would use the value."""
        head,_,last=x.rpartition('; ')
        return f'{head}; if {g.on()} {{ {last} }}' if head and last in('return','break','continue') else x
    def maybe(g,d):
        """`r` gets a new value on some of the paths."""
        r=g.r; k=r.randrange(10); x=g.some(d)
        if k<3: return f'if {g.on()} {{ {x} }}'
        if k<5: return f'if {g.on()} {{ {x} }} else {{ {g.some(d) if r.random()<.6 else g.look()} }}'
        if k==5: return f'when e_of(way, {r.randrange(3)}) {{\nYes(_) {{ {x} }}\nNo {{ {g.look()} }}\n}}'
        if k==6: v=g.new('i'); g.loop+=1; x=g.some(d); g.loop-=1; return f'let mut {v} = 0\nwhile {v} < 2 && {g.on()} {{ {v} += 1; {x} }}'
        if k==7: return f'let {g.new("y")} = {g.on()} {r.choice(["&&","||"])} {{ {g.before_value(x)}; true }}'
        if k==8: return f'let {g.new("y")} = o_of(way, {r.randrange(3)}) else ({{ {g.before_value(x)}; 0 }})'
        v=g.new('i'); g.loop+=1; x=g.some(d); g.loop-=1; return f'for {v} in 0..way {{ {x} }}'
    def stmt(g,d):
        r=g.r; k=r.random()
        if d<1: return r.choice([g.turn,g.change,g.look])()
        return g.maybe(d) if k<.45 else g.turn() if k<.6 else g.change() if k<.85 else g.look()
    def body(g,d):
        """The part that runs while something is kept: mostly `r` changes in a branch, and then the data changes."""
        r=g.r; q=[g.maybe(d) if r.random()<.75 else g.stmt(d)]+[g.stmt(d) for _ in range(r.choice([0,0,1]))]
        if r.random()<.85: q.append(g.change())
        return q
    def value(g,d): return '{ '+'\n'.join(g.body(d))+'\n0 }' if g.r.random()<.8 else '0'
    def hold(g,d):
        """A statement that keeps a pointer that was made through `r`, while its other parts run."""
        r=g.r; p=r.choice(g.ptrs); k=r.randrange(15); two=lambda:r.choice([(g.value(d),'0'),('0',g.value(d)),(g.value(d),g.value(d))])
        if k<4:
            v=g.new('x'); over,use=r.choice([(f'{v} in &{p}.xs',f's({v})'),(f'{v} in &mut {p}.xs',f'*{v} = long(44)'),(f'{v}, {v}v in &{p}.m',f's({v}v)'),(f'{v}, {v}v in &mut {p}.m',f's({v}v)')])
            g.loop+=1; b=g.body(d); g.loop-=1
            if r.random()<.7: b.insert(r.choice([0,0,len(b)]),use)
            return f'for {over} {{\n'+'\n'.join(b)+'\n}'
        if k<9:
            x,y=two(); return r.choice([f'see(&{p}.t, {x}, {y})',f'list(&{p}.xs, {x}, {y})',f'see({p}.text(), {x}, {y})',f'see(&{p}.xs[1], {x}, {y})',f'change({p}, {x}, {y})',f'change(&mut *{p}, {x}, {y})',f'{p}.read({x}, {y})',f'{p}.put({x}, {y})'])
        v=g.new('v')
        if k<12:
            x,y=two(); return r.choice([f'let {v} = Q(a: &{p}.t, n: {x}, m: {y})\ns({v}.a)',f'let {v} = L(l: &{p}.xs, n: {x})\nall({v}.l)',f'let {v} = W(r: {p}, n: {x})\n{v}.r.wipe()',f'print(&{p}.t, {x}, {y})',f'let {v} = [&{p}.t, {{ let _ = {x}; &zero }}]\ns({v}[0])'])
        if k==12: return f'{p}.{r.choice(["xs[%s]","m[%s]"])%g.value(d)} = long(45)'
        x,use=r.choice([(f'&{p}.t',f's({v})'),(f'&{p}.xs',f'all({v})'),(f'&mut *{p}',f'{v}.wipe()'),(f'&mut {p}.t',f'*{v} = long(46)')]); return f'let {v} = {x}\n'+'\n'.join(g.body(d))+f'\n{use}'
    def make_fn(g,i):
        r=g.r; b=['let zero = long(8)','let mut r = &mut *a']
        if r.random()<.4: b.append(f'let mut q = {r.choice(["&mut *b","&mut *c","&mut *r"])}'); g.ptrs.append('q')
        if r.random()<.25: b.append(g.maybe(1))
        b+=[g.hold(r.choice([1,1,2])) for _ in range(r.choice([1,1,1,2]))]; end=[f's(&{x}.t)' for x in g.ptrs+['a','b','c'] if r.random()<.3]
        return f'fn in{i}(a: &mut B, b: &mut B, c: &mut B, way: int) {{\n'+'\n'.join(b+end)+f'\n}}\nfn go{i}(way: int) {{\nlet mut a = b_of(10)\nlet mut b = b_of(20)\nlet mut c = b_of(30)\nin{i}(&mut a, &mut b, &mut c, way)\nall(&a.xs)\nall(&b.xs)\ns(&c.t)\n}}\n'
if __name__=='__main__': eightways.test(HEAD,lambda r,i:(i,Case(r).make_fn(i))[1])
