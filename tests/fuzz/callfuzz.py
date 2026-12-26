"""Does every call run as often as it is written, and in the right order? Each function has one random statement with calls in its
targets, indexes, arguments and conditions, and in blocks inside those. Every call prints its number. This file works out on its own
which numbers should come, from left to right, and leaves out the parts that don't run. A struct that closes itself has to close once,
before the statement after it runs.
Usage: callfuzz.py <kraken> <out> <seed> <count> [-v], with 100 functions for each of `count`."""
import collections,concurrent.futures as cf,os,random,re,subprocess,sys
from ask import ask,run, QUIET
from jobs import JOBS
HEAD='''struct In { t: str, n: int, o: int?, l: [int], a: [int; 2] }
enum E { One(int), Two(str, int), Non }
struct N { k: int
auto fn close(self) { print(f"~{self.k};") } }
struct W { grid: [[int]], texts: [str], ins: [In], arrs: [[int; 2]], opts: [int?], maps: [[int: int]], es: [E], fs: [fn(k: int, v: int) -> int], x: int, s: str
fn all(&mut self, k: int) -> &mut W { hit(k)
return self }
fn row(&mut self, k: int) -> &mut [int] { hit(k)
return &mut self.grid[0] }
fn map(&mut self, k: int) -> &mut [int: int] { hit(k)
return &mut self.maps[0] }
fn add(&mut self, k: int, a: int, b: int) -> int { hit(k)
self.x += a
return b }
fn read(&self, k: int, a: int) -> int { hit(k)
return self.x + a } }
fn hit(k: int) { print(f"#{k};") }
fn n(k: int, v: int) -> int { hit(k)
return v }
fn y(k: int, v: bool) -> bool { hit(k)
return v }
fn o(k: int, v: int) -> int? { hit(k)
if v < 0 { return none }
return v }
fn g(k: int, v: int) -> int fails str { hit(k)
if v < 0 { fail str("no") }
return v }
fn t(k: int) -> str { hit(k)
return f"text {k}" }
fn e(k: int, w: int) -> E { hit(k)
if w == 0 { return E.One(1) }
if w == 1 { return E.Two(str("two"), 2) }
return E.Non }
fn mk(k: int) -> N { hit(k)
return N(k: k) }
fn look(k: int, a: &N, b: int) -> int { hit(k)
return b }
fn eat(k: int, a: N, b: int) -> int { hit(k)
return b }
fn two(k: int, a: int, b: int) -> int { hit(k)
return a + b }
fn text(k: int, a: &str, b: int) -> int { hit(k)
return b }
fn set(k: int, a: &mut int, b: int) -> int { hit(k)
*a = b
return b }
fn inn(k: int) -> In { hit(k)
return In(t: f"in {k}", n: 1, o: 1, l: [1, 2], a: [3, 4]) }
fn mkw() -> W { return W(grid: [[1, 2], [3, 4]], texts: [str("abc"), str("def")], ins: [In(t: str("a"), n: 1, o: 5, l: [1, 2], a: [3, 4]), In(t: str("b"), n: 2, o: none, l: [1, 2], a: [3, 4])], arrs: [[1, 2], [3, 4]], opts: [5, none], maps: [[0: 1, 1: 2], [0: 3, 1: 4]], es: [E.One(1), E.Non], fs: [n, n], x: 1, s: str("s")) }
'''
class Leave(Exception): pass
class Case:
    """An expression is its text, and a function that runs it here: it adds the numbers that the program should print to `g.said`, and
    gives the value if that decides what runs next. `idx` is 0 or 1, `cond` a bool. The value of a `num` isn't known here."""
    def __init__(g,r): g.r=r; g.k=0; g.ws=[]; g.loop=0; g.said=[]; g.i=0
    def id(g): g.k+=1; return g.k
    def new(g,x): g.i+=1; return x+str(g.i)
    def call(g,text,*args,value=None):
        """`@` in the text is the number of this call, and each `$` one of the arguments. Those run first."""
        k=g.id(); s=text.replace('@',str(k))
        for a in args: s=s.replace('$',a[0],1)
        def go(): v=[a[1]() for a in args]; g.said.append(k); return value(*v) if callable(value) else value
        return s,go
    def join(g,text,*args,value=None):
        """The same for something that isn't a call."""
        for a in args: text=text.replace('$',a[0],1)
        def go(): v=[a[1]() for a in args]; return value(*v) if callable(value) else value
        return text,go
    def body(g,make,d,n=None):
        """`{ .. }` with a value at its end."""
        b=[g.stmt(d-1) for _ in range(g.r.choice([0,1,1,2]) if n is None else n)]; x=make(d-1)
        def go():
            for s in b: s[1]()
            return x[1]()
        return '{ '+'; '.join([s[0] for s in b]+[x[0]])+' }',go
    def branch(g,make,d):
        """A value where not everything runs."""
        r=g.r; w=r.randrange(7)
        if w<2:
            c,a,b=g.cond(d-1),g.body(make,d),g.body(make,d); return f'if {c[0]} {a[0]} else {b[0]}',lambda:(a if c[1]() else b)[1]()
        if w==2: c,a,b=g.cond(d-1),make(d-1),make(d-1); return f'({c[0]} ? {a[0]} : {b[0]})',lambda:(a if c[1]() else b)[1]()
        if w==3: return g.body(make,d,r.choice([1,1,2]))
        x=[g.body(make,d) for _ in range(3)]
        if w==4:
            i=g.idx(d-1); s=r.random()<.5; return f'when {i[0]} {{ 0 {x[0][0]} '+(f'1 {x[1][0]} ' if s else '')+f'_ {x[2][0]} }}',lambda:x[0 if i[1]()==0 else 1 if s else 2][1]()
        if w==5:
            v=r.randrange(3); q=g.call(f'e(@, {v})',value=v); a,b,c=g.new('a'),g.new('b'),g.new('c')
        else: j=g.idx(d-1); q=g.join('&'+'$.es[$]',g.base(d-1),j,value=lambda _,i:2*i); a,b,c=g.new('a'),g.new('b'),g.new('c')
        return f'when {q[0]} {{ One({a}) {x[0][0]} Two({b}, {c}) {x[1][0]} Non {x[2][0]} }}',lambda:x[q[1]()][1]()
    def base(g,d):
        """A place of type W. Each one is a new variable, so that nothing is in the way of anything else."""
        w=g.new('w'); g.ws.append(w); x=(w,lambda:None)
        for _ in range(g.r.choice([0,1,1,2])): x=g.call('$.all(@)',x)
        if x[0]==w and d>0 and g.r.random()<.2: s=g.stmt(d-1); return f'({{ {s[0]}; &mut {w} }})',s[1]
        return x
    def idx(g,d):
        r=g.r; v=r.randrange(2)
        if d<1 or r.random()<.55: return (str(v),lambda:v) if r.random()<.15 else g.call(f'n(@, {v})',value=v)
        return r.choice([lambda:g.branch(g.idx,d),lambda:g.branch(g.idx,d),lambda:g.other(g.call(f'o(@, {(o:=r.choice([-1,v]))})',value=o),g.idx,d),lambda:g.other(g.call(f'g(@, {(o:=r.choice([-1,v]))})',value=o),g.idx,d),
            lambda:g.tries(),lambda:g.join('$.fs[$]($, $)',g.base(d-1),g.idx(d-1),*g.late(v),value=lambda *_:v)])()
    def late(g,v):
        """The two arguments of a function that is called through a list: its number is said when it runs, after its arguments."""
        k=g.id(); return (str(k),lambda:None),(str(v),lambda:g.said.append(k))
    def tries(g):
        v=g.r.choice([-1,0,1,0,1]); x=g.call(f'try g(@, {v})',value=v)
        def go():
            if x[1]()<0: raise Leave('return')
            return v
        return f'({x[0]})',go
    def other(g,x,make,d):
        """`x else y`. The value of `x` is below 0 if there is none."""
        r=g.r; y=make(d-1) if r.random()<.5 else g.body(make,d)
        def go(): v=x[1](); return y[1]() if v is not None and v<0 else v
        return f'({x[0]} else {f"({y[0]})" if y[0][0]=="{" else y[0]})',go
    def cond(g,d):
        r=g.r; v=r.random()<.5
        if d<1 or r.random()<.45: return g.call(f'y(@, {str(v).lower()})',value=v)
        def both(): a,b=g.cond(d-1),g.cond(d-1); return f'({a[0]} && {b[0]})',lambda:a[1]() and b[1]()
        def one(): a,b=g.cond(d-1),g.cond(d-1); return f'({a[0]} || {b[0]})',lambda:a[1]() or b[1]()
        return r.choice([both,both,one,one,lambda:g.join('!$',g.cond(d-1),value=lambda x:not x),lambda:g.join('$ == $',g.idx(d-1),g.idx(d-1),value=lambda a,b:a==b),lambda:g.branch(g.cond,d),lambda:g.join('$.opts[$].is_some()',g.base(d-1),g.idx(d-1),value=lambda _,i:i==0),lambda:g.join('($.contains($) || true)',g.items(d-1),g.num(d-1),value=True)])()
    def num(g,d):
        r=g.r
        if d<1: return g.idx(0)
        return r.choice([lambda:g.idx(d),lambda:g.idx(d),lambda:g.spot(d),lambda:g.spot(d),lambda:g.branch(g.num,d),lambda:g.call('two(@, $, $)',g.num(d-1),g.num(d-1)),lambda:g.call('text(@, $, $)',g.view(d-1),g.num(d-1)),
            lambda:g.call('look(@, &$, $)',g.made(),g.num(d-1)),lambda:g.call('eat(@, $, $)',g.made(),g.num(d-1)),lambda:g.join('($ + $)',g.num(d-1),g.num(d-1)),lambda:g.call('$.add(@, $, $)',g.base(d-1),g.num(d-1),g.num(d-1)),
            lambda:g.call('$.read(@, $)',g.base(d-1),g.num(d-1)),lambda:g.call('set(@, &mut $, $)',g.spot(d-1),g.num(d-1)),lambda:g.join('replace(&mut $, $)',g.spot(d-1),g.num(d-1)),lambda:g.join('($.len() as int)',g.items(d-1)),
            lambda:g.other(g.join('$.opts[$]',g.base(d-1),g.idx(d-1),value=lambda _,i:-i),g.num,d),lambda:g.other(g.join('$.ins[$].o',g.base(d-1),g.idx(d-1),value=lambda _,i:-i),g.num,d),lambda:g.join('$[$]',g.table(d-1),g.idx(d-1)),
            *[lambda:g.other(g.join('$.remove($)',g.table(d-1),g.idx(d-1)),g.num,d),lambda:g.other(g.join('$.pop()',g.items(d-1)),g.num,d),lambda:g.other(g.join('$.remove($)',g.items(d-1),g.idx(d-1)),g.num,d)]*(not g.loop)])()   # the next round may find nothing there
    def maybe(g,d):
        """A number for an `int?`, often `(x else y) + z`: here `x` is an `int?` too, but the sum is an `int`."""
        if d<1 or g.r.random()<.4: return g.num(d)
        x=g.r.choice([lambda:g.join('$.opts[$]',g.base(d-1),g.idx(d-1),value=lambda _,i:-i),lambda:g.join('$.ins[$].o',g.base(d-1),g.idx(d-1),value=lambda _,i:-i)])()
        return g.join('($ + $)',g.other(x,g.num,d),g.num(d-1))
    def made(g): return g.call('mk(@)')
    def items(g,d,way=3):
        """A list of ints."""
        return g.r.choice([lambda:g.join('$.grid[$]',g.base(d),g.idx(d)),lambda:g.join('$.ins[$].l',g.base(d),g.idx(d)),lambda:g.call('$.row(@)',g.base(d))][:way])()
    def table(g,d): return g.r.choice([lambda:g.join('$.maps[$]',g.base(d),g.idx(d)),lambda:g.call('$.map(@)',g.base(d))])()
    def spot(g,d):
        """A place of type int."""
        return g.r.choice([lambda:g.join('$[$]',g.items(d),g.idx(d)),lambda:g.join('$[$]',g.items(d),g.idx(d)),lambda:g.join('$.x',g.base(d)),lambda:g.join('$.ins[$].n',g.base(d),g.idx(d)),lambda:g.join('$.arrs[$][$]',g.base(d),g.idx(d),g.idx(d)),lambda:g.join('$.ins[$].a[$]',g.base(d),g.idx(d),g.idx(d))])()
    def word(g,d):
        """A place of type str."""
        return g.r.choice([lambda:g.join('$.texts[$]',g.base(d),g.idx(d)),lambda:g.join('$.ins[$].t',g.base(d),g.idx(d)),lambda:g.join('$.s',g.base(d))])()
    def text(g,d):
        r=g.r
        if d<1 or r.random()<.3: return g.call('t(@)')
        def f():
            for _ in range(20):
                a,b=g.num(d-1),g.num(d-1)
                if '"' not in a[0]+b[0]: return g.join('f"$ and $"',(f'{{({a[0]})}}',a[1]),(f'{{({b[0]})}}',b[1]))
            return g.call('t(@)')
        return r.choice([f,f,lambda:g.join('$.copy()',g.word(d-1)),lambda:g.branch(g.text,d),lambda:g.join('replace(&mut $, $)',g.word(d-1),g.text(d-1))])()
    def view(g,d): return g.r.choice([lambda:g.join('&$',g.word(d)),lambda:g.join('&$',g.call('t(@)')),lambda:g.join('$[0..1]',g.word(d)),lambda:g.join('&($)',g.text(d))])()
    def stmt(g,d):
        """A statement for the middle of another one."""
        r=g.r; k=r.random()
        if k<.25 or d<1: return g.call('hit(@)')
        if k<.35:
            c=g.cond(d-1); how=r.choice(['break','continue']) if g.loop and r.random()<.7 else 'return'
            def go():
                if c[1](): raise Leave(how)
            return f'if {c[0]} {{ {how} }}',go
        return g.big(d)
    def big(g,d):
        r=g.r; let=lambda make: (lambda x:(f'let {g.new("k")} = {x[0]}',x[1]))(make(d))
        def loop():
            g.loop+=1; w=r.randrange(4); b=[g.stmt(d-1) for _ in range(r.choice([1,1,2]))]; v=g.new('i')
            if w==0: x=g.items(d-1,2); head=f'for {v} in &{x[0]} '; rounds=lambda:(x[1](),2)[1]
            elif w==1: x=g.idx(d-1); head=f'for {v} in {x[0]}..2 '; rounds=lambda:2-x[1]()
            elif w==2: x=g.join('$.ins',g.base(d-1)); head=f'for {v} in &mut {x[0]} '; rounds=lambda:(x[1](),2)[1]
            else: c=g.cond(d-1)
            g.loop-=1; text='{ '+'; '.join(([f'{v} += 1'] if w==3 else [])+[s[0] for s in b])+' }'
            def once():
                try:
                    for s in b: s[1]()
                except Leave as x:
                    if str(x)=='return': raise
                    return str(x)=='break'
            def go():
                if w<3:
                    for _ in range(rounds()):
                        if once(): return
                else:
                    for _ in range(2):
                        if not c[1]() or once(): return
            return (head if w<3 else f'let mut {v} = 0\nwhile {v} < 2 && {c[0]} ')+text,go
        def cases():
            x=g.branch(lambda d:g.stmt(d),d); return x if x[0][0]!='(' else g.call('hit(@)')
        q=[lambda:g.join(f'$ {r.choice(["=","=","=","+=","-="])} $',g.spot(d),g.num(d))]*6+[lambda:g.join('$ = $',g.word(d),g.text(d))]*3+[lambda:g.join(f'$[$] {r.choice(["=","="])} $',g.table(d),g.idx(d),g.num(d))]*2+[
            lambda:g.join('$[$] += $',g.table(d),g.idx(d),g.num(d)),lambda:g.join('$.push($)',g.items(d),g.num(d)),lambda:g.join('$.insert($, $)',g.items(d),g.idx(d),g.num(d)),lambda:g.join('$.swap($, $)',g.items(d),g.idx(d),g.idx(d)),
            lambda:g.join('$.ins[$] = $',g.base(d),g.idx(d),g.call('inn(@)')),lambda:g.join('$.ins[$].l = [$, $]',g.base(d),g.idx(d),g.num(d),g.num(d)),lambda:g.join('$.opts[$] = $',g.base(d),g.idx(d),g.maybe(d)),lambda:g.join('$.ins[$].o = none',g.base(d),g.idx(d)),
            lambda:g.join('$.push_str($)',g.word(d),g.view(d)),lambda:g.join('$.grid[$] = [$]',g.base(d),g.idx(d),g.num(d)),lambda:g.join('print($, $)',g.num(d),g.view(d)),lambda:g.join('print($)',g.num(d)),lambda:let(g.num),lambda:let(g.num),lambda:let(g.text),lambda:let(g.cond),
            lambda:(lambda x:(f'let {g.new("k")} = &{x[0]}',x[1]))(g.spot(d)),lambda:(lambda x,v:(f'let {v} = &mut {x[0]}\n*{v} = 1',x[1]))(g.spot(d),g.new('k')),lambda:g.join('two($, $, $)',*g.args(d)),g.made,
            lambda:(lambda x,b:(f'let {g.new("k")} = {x[0]} else {{ {b[0]}; return }}',lambda:g.out(x,b)))(g.join('$.opts[$]',g.base(d),g.idx(d),value=lambda _,i:-i),g.stmt(d-1)),lambda:g.fields(d),lambda:g.fields(d),
            lambda:g.join('$.append([$, $])',g.items(d),g.num(d),g.num(d)),lambda:g.join('$.truncate($)',g.items(d),g.idx(d)),lambda:g.join('$.reverse()',g.items(d)),lambda:g.join('$.es[$] = E.Two($, $)',g.base(d),g.idx(d),g.text(d),g.num(d)),
            lambda:g.join(f'let {g.new("k")} = [$, $, $]',g.num(d),g.num(d),g.num(d)),lambda:g.join(f'let {g.new("k")} = [$: $, $: $]',*[g.num(d) for _ in range(4)]),lambda:g.join(f'let {g.new("k")} = $.ins[$].copy()',g.base(d),g.idx(d)),
            lambda:g.join('$.maps[$] = [$: $]',g.base(d),g.idx(d),g.num(d),g.num(d)),lambda:g.join('set($, &mut $, $)',*g.args(d,g.spot))]
        return r.choice(q+[loop]*4*(d>1)+[cases]*3*(d>0))()
    def fields(g,d):
        """A new struct. Its fields run in the order that they are written in."""
        l=[('t: $',[g.text(d)]),('n: $',[g.num(d-1)]),('o: $',[g.maybe(d-1)]),('l: [$, $]',[g.num(d-1),g.num(d-1)]),('a: [$, $]',[g.num(d-1),g.num(d-1)])]; g.r.shuffle(l)
        return g.join(f'let {g.new("k")} = In({", ".join(x for x,_ in l)})',*[y for _,x in l for y in x])
    def args(g,d,first=None): k=g.id(); return (str(k),lambda:None),(first or g.num)(d),(lambda x:(x[0],lambda:(x[1](),g.said.append(k))))(g.num(d))
    def out(g,x,b):
        if x[1]()<0: b[1](); raise Leave('return')
    def make(g,i):
        """The function, and the numbers that it has to print. A 0 comes after the statement."""
        s=g.big(g.r.choice([1,1,2,2,3]))
        try: s[1](); g.said.append(0)
        except Leave: pass
        return f'fn go{i}() fails str {{\n'+''.join(f'let mut {w} = mkw()\n' for w in g.ws)+s[0]+f'\nhit(0)\n}}\nfn run{i}() {{ go{i}() else e {{ return }} }}\n',g.said
def one(seed):
    """Gives how many functions were tried, how many were accepted, what is wrong, and the reasons for the refusals."""
    r=random.Random(seed); cases=[(i,*Case(r).make(i)) for i in range(100)]; tried=len(cases); b=f'{D}{seed}'; why=collections.Counter(); bads=[]
    def write(cases,f):
        src=HEAD; at=[]
        for x in cases: at.append((src.count('\n')+1,x)); src+=x[1]
        at.append((src.count('\n')+1,None)); open(f,'w').write(src+'fn main() {\n'+''.join(f'print("@{x[0]}")\nrun{x[0]}()\n' for x in cases)+'}\n'); return at
    while True:
        at=write(cases,b+'.kr'); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong:
            stops=set()
            for c in cases:   # Which functions is it? The first one is kept as a file, and the test goes on without them.
                f=f'{b}_stops{c[0]}.kr'; write([c],f); w=ask(K,'emit-c',f)[1]
                if w and not stops: bads.append(w)
                else: os.remove(f)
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
    open(b+'.c','w').write(q.stdout); c=subprocess.run(['clang','-std=c11','-fwrapv',*QUIET,'-O0',b+'.c','-o',b,'-lm'],capture_output=True,text=True)
    if c.returncode: return seed,0,0,bads+['CLANG '+c.stderr[:400]],why
    x,wrong=run(b)
    if wrong: return seed,0,0,bads+[wrong],why
    parts=re.split(r'^@(\d+)$',x.stdout,flags=re.M); got=dict(zip(map(int,parts[1::2]),parts[2::2]))
    if x.returncode and len(got)==len(cases): bads.append(f'EXIT {x.returncode} after the last function: {b}.kr {x.stderr[:200]}')
    for i,text,want in cases:
        if i not in got: bads.append(f'STOPPED after {len(got)} functions: {b}.kr {x.stderr[:200]}'); break
        all_=re.findall(r'([#~])(\d+);',got[i]); said=[int(k) for h,k in all_ if h=='#']; shut=[int(k) for h,k in all_ if h=='~']; made=[int(k) for k in re.findall(r'\bmk\((\d+)\)',text)]
        late='~' in ''.join(h for h,_ in all_[all_.index(('#','0')):]) if ('#','0') in all_ else False; problem=''
        if said!=want: j=next((j for j,(p,q) in enumerate(zip(said,want)) if p!=q),min(len(said),len(want))); problem=f'CALLS after {want[:j][-3:]} the program runs {said[j:j+3]}, and it should run {want[j:j+3]}'
        elif sorted(shut)!=sorted(k for k in said if k in made): problem=f'CLOSES {sorted(shut)}, and it made {sorted(k for k in said if k in made)}'
        elif late: problem='CLOSES a value after the next statement began'
        if problem: f=f'{b}_bad{i}.kr'; write([(i,text,want)],f); bads.append(f'{problem}: {f}')
    for e in('.kr','.c','')[any(b+'.kr' in y for y in bads):]:   # keep the program if a message is about all of it
        if os.path.exists(b+e): os.remove(b+e)
    return seed,tried,len(cases),bads,why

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
