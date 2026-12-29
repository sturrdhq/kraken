"""Does a value come back out of a loop? Random functions with loops in loops, two or three of them, over ranges, lists, rows,
texts and maps, and with `while`. Their variables live outside of all loops, and each one is only read and written in a few places: in the innermost loop, right
before it, right after it, or in one arm of an `if`. So often the only one that needs a value again is the next round of an outer loop.
Some of the loops are closures: a function calls one for each row or number, and it writes to the variables outside. Others only read them,
and have loops and variables of their own: they are kept, given to a function, or run in a task. Python runs the same function. Half of
the programs run as a debug build, and half as a release build.
Usage: nestfuzz.py <kraken> <out> <seed> <count> [-v], with 30 functions for each of `count`."""
import collections,concurrent.futures as cf,os,random,re,shutil,subprocess,sys,types
from ask import ask,run
from jobs import JOBS
HEAD='''struct State { n: int, ok: bool }
fn each(rows: &[[int]], f: &mut fn(&[int])) { for row in rows { f(row) } }
fn times(n: int, f: &mut fn(int)) { for i in 0..n { f(i) } }
fn sum_of(n: int, f: &fn(int) -> int) -> int { let mut sum = 0
for i in 0..n { sum = (sum * 3 + f(i)) % 100003 }
return sum }
'''
def each(rows,f):
    for row in rows: f(row)
def times(n,f):
    for i in range(n): f(i)
def sum_of(n,f):
    t=0
    for i in range(n): t=rem(t*3+f(i),100003)
    return t
def rem(x,y): return abs(x)%y*(1 if x>=0 else -1)
def shown(x):
    if isinstance(x,bool): return 'true' if x else 'false'
    if isinstance(x,float): return str(int(x)) if x==int(x) else repr(x)
    return '['+', '.join(map(shown,x))+']' if isinstance(x,list) else str(x)
class Case:
    """A part of a function is its lines in Kraken and in Python. Python has the same names."""
    def __init__(g,r):
        g.r=r; g.k=0; g.first=[]; g.pyfirst=[]; g.items=[]; g.used=set(); g.vars=[]
        g.closures=r.random()<.5; g.alone=False; g.inside=[]; g.alive=[]; g.seen=[]; g.kept=[]; g.quiet=False; g.own=[]; g.reads=False
    def new(g,x): g.k+=1; return f'{x}{g.k}'
    def let(g,x,ty,kr,py=None): n=g.new(x); g.first.append(f'let mut {n}: {ty} = {kr}'); g.pyfirst.append(f'{n} = {py or kr}'); return n
    def add(g,kr,py=None):
        """Adds something to the number that the function returns."""
        return [f's = (s * 3 + {kr}) % 100003'],[f's = rem(s * 3 + {py or kr}, 100003)']
    def x(g):
        """A small number that is another one in nearly every round."""
        r=g.r
        if g.quiet and g.own and r.random()<.4: return g.number(r.choice(g.own))
        if g.kept and r.random()<.12: f=r.choice(g.kept); a,b=r.choice(g.items) if g.items else ('2','2'); return f'{f}({a})',f'{f}({b})'
        if g.seen and r.random()<.2: return r.choice(g.seen)
        if g.items and r.random()<.85: return r.choice(g.items[-2:])
        v=str(r.randint(1,9)); return v,v
    # Each kind of variable: how it starts, and pairs of a step (that reads it and writes it) and a use.
    def var(g,kinds=None):
        r=g.r; kind=r.choice(kinds or ['count','count','before','before','mix','max','u8','float','bool','flip','char','text','maybe','field','flag','i32'])
        if kind=='field' or kind=='flag': n=g.new('st'); g.first.append(f'let mut {n} = State(n: 0, ok: false)'); g.pyfirst.append(f'{n} = State(n=0, ok=False)'); return kind,n
        ty,kr,py={'count':('int','0',0),'before':('int',*[str(r.randint(0,5))]*2),'mix':('int','1','1'),'max':('int','-5','-5'),'u8':('u8','3','3'),'float':('float','0.5','0.5'),'bool':('bool','false','False'),
            'flip':('bool','true','True'),'char':('char',"'a'","'a'"),'text':('&str','"none"','"none"'),'maybe':('int?','none','None'),'i32':('i32','0','0')}[kind]
        return kind,g.let('v',ty,kr,str(py))
    def step(g,v):
        kind,n=v; (x,px),r=g.x(),g.r; k=r.randint(2,4); same=lambda y:([y],[y])
        if kind in('count','i32'): return same(f'{n} += 1')
        if kind=='before': return [f'{n} = {x}'],[f'{n} = {px}']
        if kind=='mix': return [f'{n} = ({n} * {k} + {x}) % 1009'],[f'{n} = rem({n} * {k} + {px}, 1009)']
        if kind=='max': return [f'if {x} > {n} {{ {n} = {x} }}'],[f'if {px} > {n}: {n} = {px}']
        if kind=='u8': return same(f'{n} = ({n} * 2 + {k}) % 100')
        if kind=='float': return same(f'{n} = {n} + {k*.25}')
        if kind=='bool': return [f'{n} = {x} > {k*3}'],[f'{n} = {px} > {k*3}']
        if kind=='flip': return [f'{n} = !{n}'],[f'{n} = not {n}']
        if kind=='char': return [f"{n} = {x} > {k*3} ? 'b' : 'c'"],[f"{n} = 'b' if {px} > {k*3} else 'c'"]
        if kind=='text': return [f'{n} = {x} > {k*3} ? "large" : "no"'],[f'{n} = "large" if {px} > {k*3} else "no"']
        if kind=='maybe': return [f'{n} = {x}'],[f'{n} = {px}']
        if kind=='field': return [f'{n}.n = ({n}.n + {x}) % 1009'],[f'{n}.n = rem({n}.n + {px}, 1009)']
        return [f'{n}.ok = !{n}.ok'],[f'{n}.ok = not {n}.ok']
    def number(g,v):
        kind,n=v
        return {'u8':(f'({n} as int)',n),'i32':(f'({n} as int)',n),'float':(f'(({n} * 4.0) as int)',f'int({n} * 4.0)'),'char':(f"({n} == 'b' ? 5 : 2)",f"(5 if {n} == 'b' else 2)"),
            'text':(f'({n}.len() as int)',f'len({n})'),'maybe':(f'({n} else -1)',f'(-1 if {n} is None else {n})'),'field':(f'{n}.n',)*2,'flag':(f'({n}.ok ? 4 : 1)',f'(4 if {n}.ok else 1)'),
            'bool':(f'({n} ? 3 : 1)',f'(3 if {n} else 1)'),'flip':(f'({n} ? 3 : 1)',f'(3 if {n} else 1)')}.get(kind,(n,n))
    def test(g,vs):
        """A condition, often with one of these variables."""
        r=g.r; k=r.randint(2,4)
        if not vs or r.random()<.25: x,px=g.x(); return f'{x} > {k*3}',f'{px} > {k*3}'
        v=r.choice(vs); kind,n=v
        if kind in('bool','flip'): return n,n
        if kind=='flag': return f'{n}.ok',f'{n}.ok'
        if kind=='text': return (f'{n} == "large"',)*2
        x,px=g.number(v); return (f'{x} % {k} == 0',f'rem({px}, {k}) == 0') if r.random()<.6 else (f'{x} > {k}',f'{px} > {k}')
    def use(g,v):
        r=g.r; x,px=g.number(v)
        if r.random()<.35: return g.when(g.test([v]),g.add(*g.x()))
        if r.random()<.15 and 'marks' in g.used: k=r.randint(0,3); return [f'marks[{k}] = (marks[{k}] + {x}) % 1009'],[f'marks[{k}] = rem(marks[{k}] + {px}, 1009)']
        return g.add(x,px)
    def when(g,c,a,b=None):
        kr=[f'if {c[0]} {{',*('    '+y for y in a[0])]; py=[f'if {c[1]}:',*('    '+y for y in a[1])]
        if b: kr+=['} else {',*('    '+y for y in b[0])]; py+=['else:',*('    '+y for y in b[1])]
        return kr+['}'],py
    def both(g,v,vs):
        """Reads and writes one variable, in any order, and sometimes in only one arm."""
        r=g.r; parts=[g.step(v),g.use(v)]; r.shuffle(parts)
        if r.random()<.2: parts=[r.choice(parts)]
        if r.random()<.35 and len(parts)>1: i=r.randrange(2); parts[i]=g.when(g.test(vs),parts[i],g.step(r.choice(vs)) if r.random()<.3 else None)
        one=[y for p in parts for y in p[0]],[y for p in parts for y in p[1]]
        return g.when(g.test(vs),one,g.use(r.choice(vs)) if r.random()<.35 else None) if r.random()<.3 else one
    def block(g,vs,innermost=False):
        """What happens at one place, with the variables that this place has."""
        r=g.r; out=[]; vs=list(vs)
        if g.quiet:
            for v in vs: a=g.step(v); out.append(g.when(g.test(g.own),a) if r.random()<.5 else a)
            vs=g.own
        else:
            for v in vs: out.append(g.both(v,vs))
        if not g.quiet and (not out or r.random()<.2): out.append(g.add(*g.x()))
        r.shuffle(out)
        if r.random()<(.3 if innermost else .06):
            leave='return' if 'closure' in g.inside else 'return s'
            if g.inside[-1]=='loop': leave=r.choices(['break','continue',leave],[5,5,1])[0]
            out.insert(r.randint(0,len(out)),g.when(g.test(vs),([leave],[leave])))
        return [y for p in out for y in p[0]],[y for p in out for y in p[1]]
    # Loops: the lines before it, the line with `for` or `while`, the first lines of a round, and what a round has as a number.
    def closure(g,left):
        """A closure that a function calls again and again, and that can write to the variables outside."""
        r=g.r; f=g.new('f'); far=['nonlocal @@'+''.join(', '+n for n in g.alive)]
        if g.alone or r.random()<.35: i=g.new('i'); k=r.randint(1,4); return [],[],f'times({k}, |{i}| {{',f'def {f}({i}):',[],far,(i,i),None,['})'],[f'times({k}, {f})']
        g.used.add('rows'); x=g.new('row'); return [],[],f'each(rows, |{x}| {{',f'def {f}({x}):',[],far,(f'({x}.len() as int)',f'len({x})'),(x,x),['})'],[f'each(rows, {f})']
    def reader(g):
        """A closure with loops and variables of its own. It gets a number, and it can read a few variables from outside, as they are now."""
        r=g.r; c=Case(r); c.k=g.k+100; p=c.new('p'); c.items=[(p,p)]; how=r.choice(['keep','keep','give','give','task']); c.alone=how!='give'; c.reads=True
        far=[v for v in dict.fromkeys(g.vars) if v[0] in('count','before','mix','max','u8','i32','float','bool','char')]; far=r.sample(far,min(len(far),r.choice([0,1,2]))); c.seen=[g.number(v) for v in far]
        kr,py=c.nests(1); g.k=c.k; g.used|=c.used; z=g.new('z'); own=lambda ls:[re.sub(r'\bs\b',z,y) for y in ls]
        kr=own(['let mut s = 0',*c.first,*kr,'return s']); py=own(['s = 0',*c.names(c.pyfirst+py),'return s']); f=g.new('f')
        head=f'def {f}({", ".join([p]+[f"{v[1]}={v[1]}" for v in far])}):'; body=['    '+y for y in kr]; pybody=[head,*('    '+y for y in py)]
        if how=='keep': g.kept.append(f); a,b=g.add(f'{f}(3)'); return [f'let {f} = |{p}: int| {{',*body,'}',*a],pybody+b
        if how=='give': n=r.randint(1,3); t=g.new('t'); a,b=g.add(t); return [f'let {t} = sum_of({n}, |{p}| {{',*body,'})',*a],pybody+[f'{t} = sum_of({n}, {f})']+b
        n=r.randint(0,9); t=g.new('t'); a,b=g.add(f'{t}.wait()',f'{f}({n})'); return [f'let {t} = sync.spawn(|| {{',f'    let {p} = {n}',*body,'})',*a],pybody+b
    def names(g,py):
        """Python wants to know which variables of the function around it a closure writes to."""
        return [y.replace('@@',', '.join(['s',*dict.fromkeys(x.split(' = ')[0] for x in g.pyfirst)])) for y in py]
    def loop(g,left,row):
        r=g.r; pick=lambda *l:r.choice(l); k=r.randint(1,5)
        if g.quiet and not g.inside: return g.closure(left)
        if g.closures and not g.quiet and r.random()<(.45 if left>1 else .08): return g.closure(left)
        return *g.plain(left,row),['}'],[]
    def plain(g,left,row):
        r=g.r; pick=lambda *l:r.choice(l); k=r.randint(1,5); kind=r.choice(['range','list','list','while','scan','rows','items','len','text','split','map'] if not row else ['row']*5+['list','range'])
        # The compiler moves many innermost loops over a list into a function of their own.
        if left==1 and not row and r.random()<.6: kind=r.choice(['list','list','list','items','len'])
        if left>1 and kind in('list','scan') and r.random()<.4: kind='range'
        if g.quiet and not row: kind=r.choice(['list','items','len'])   # The others read a variable from outside.
        if g.alone and kind in('list','scan','rows','len'): kind='items'   # It can't take a borrow along.
        if kind=='row': x=g.new('x'); return [],[],f'for {x} in {row[0]} {{',f'for {x} in {row[1]}:',[],[],(x,x),None
        if kind=='rows' and left>1:
            g.used.add('rows'); x=g.new('row')
            if r.random()<.6: return [],[],f'for {x} in rows {{',f'for {x} in rows:',[],[],(f'({x}.len() as int)',f'len({x})'),(x,x)
            i=g.new('i'); return [],[],f'for {i} in 0..rows.len() {{',f'for {i} in range(len(rows)):',[],[],(f'({i} as int)',i),(f'&rows[{i}]',f'rows[{i}]')
        if kind=='range': i=g.new('i'); a=pick(0,0,1); n=pick('n',str(k)); return [],[],f'for {i} in {a}..{n} {{',f'for {i} in range({a}, {n}):',[],[],(i,i),None
        if kind=='text': c=g.new('c'); t=''.join(r.choice('abé') for _ in range(k-1)); return [],[],f'for {c} in "{t}" {{',f'for {c} in "{t}":',[],[],(f"({c} == 'a' ? 9 : 2)",f"(9 if {c} == 'a' else 2)"),None
        if kind=='split': x=g.new('t'); t=','.join('abcdefgh'[:r.randint(0,8)] for _ in range(k)); return [],[],f'for {x} in "{t}".split(",") {{',f'for {x} in "{t}".split(","):',[],[],(f'({x}.len() as int)',f'len({x})'),None
        if kind=='map':   # The order is random, so only the key of a single entry counts.
            x=g.new('x'); m={r.randint(0,20):r.randint(0,20) for _ in range(k)}; return [],[],f'for {x}, _ in &{str(m).replace("{","[").replace("}","]")} {{',f'for {x} in {m}:',[],[],(x,x) if len(m)==1 else ('7','7'),None
        l,item=r.choice([('ys','int'),('ys','int'),('xs','int'),('xs','int'),('own','int'),('five','int'),('small','u8'),('halves','float')][2*g.reads:]); g.used.add(l); x=g.new('x'); lent=('&' if l in('own','five') else '')+l
        num=lambda x:{'int':(x,x),'u8':(f'({x} as int)',x),'float':(f'(({x} * 2.0) as int)',f'int({x} * 2.0)')}[item]
        if kind=='len': i=g.new('i'); return [],[],f'for {i} in 0..{l}.len() {{',f'for {i} in range(len({l})):',[],[],num(f'{l}[{i}]'),None
        if kind=='while':   # It starts again each time.
            i=g.new('i'); return [f'let mut {i} = 0'],[f'{i} = 0'],f'while {i} < {k} {{',f'while {i} < {k}:',[f'{i} += 1'],[f'{i} += 1'],(i,i),None
        if kind=='scan':   # It goes on where it has stopped before.
            i=g.let('at','usize','0'); return [],[],f'while {i} < {l}.len() {{',f'while {i} < len({l}):',[f'let {x} = {l}[{i}]',f'{i} += 1'],[f'{x} = {l}[{i}]',f'{i} += 1'],num(x),None
        if kind=='items': v=[r.randint(-3,20) for _ in range(k)]; return [],[],f'for {x} in &{v} {{',f'for {x} in {v}:',[],[],(x,x),None
        if l=='ys': return [],[],f'for {x} in ys {{',f'for {x} in ys:',[],[],(f'*{x}',x),None
        return [],[],f'for {x} in {lent} {{',f'for {x} in {l}:',[],[],num(x),None
    def nest(g,left,sites,row=None):
        """`sites` are the variables for each place, by how many loops are inside of it, and whether it is before or after them."""
        r=g.r; before,pybefore,head,pyhead,start,pystart,item,row,end,pyend=g.loop(left,row); g.items.append(item); g.inside.append('closure' if pyend else 'loop')
        if left==1: a,py=g.block(sites[0,0],True)
        else:
            own=[]
            if r.random()<.25:   # A variable that starts again in each round of this loop
                n=g.new('w'); own=[('mix',n)]; g.own+=own; g.alive.append(n); start=start+[f'let mut {n} = {r.randint(0,3)}']; pystart=pystart+[start[-1].replace('let mut ','')]
                for p in (0,0),(left-1,1): sites[p]=sites[p]+own
            a,py=g.block(sites[left-1,0]) if sites[left-1,0] or not g.quiet and r.random()<.3 else ([],[])
            b,pb=g.nest(left-1,sites,row); a,py=a+b,py+pb
            if sites[left-1,1] or not g.quiet and r.random()<.2: b,pb=g.block(sites[left-1,1]); a,py=a+b,py+pb
            if own: g.alive.pop(); g.own.pop(); sites[0,0]=[v for v in sites[0,0] if v not in own]; sites[left-1,1]=[v for v in sites[left-1,1] if v not in own]
        g.items.pop(); g.inside.pop()
        return [*before,head,*('    '+y for y in start+a),*end],[*pybefore,pyhead,*('    '+y for y in pystart+py),*pyend]
    def writer(g):
        """A closure that only writes to variables outside, and never reads one. They are read after the call."""
        r=g.r; vs=[g.var(['before','before','bool','char','text','maybe']) for _ in range(r.choice([1,1,2,3]))]; depth=r.choice([2,2,2,3]); sites=collections.defaultdict(list); sites[0,0]=list(vs)
        if r.random()<.3: sites[depth-1,0].append(r.choice(vs))
        g.quiet=True; items,g.items=g.items,[]; kr,py=g.nest(depth,sites); g.quiet=False; g.items=items; g.vars+=vs
        for v in vs: a,b=g.use(v); kr=kr+a; py=py+b
        if r.random()<.6: return kr,py
        i=g.new('i'); k=r.randint(2,4); return [f'for {i} in 0..{k} {{',*('    '+y for y in kr),'}'],[f'for {i} in range({k}):',*('    '+y for y in py)]
    def nests(g,count):
        """Loops in loops, and what is left in their variables after them."""
        r=g.r; kr=[]; py=[]
        for _ in range(count):
            if g.closures and not g.alone and not g.seen and r.random()<.35: a,b=g.reader(); kr+=a; py+=b
            if g.closures and not g.alone and r.random()<.5: a,b=g.writer(); kr+=a; py+=b
            depth=r.choice([2,2,2,3]); sites=collections.defaultdict(list); places=[(0,0)]*6+[(d,k) for d in range(1,depth) for k in (0,1)]
            for v in [g.var() for _ in range(r.choice([1,1,2,2,3,4]))]+([r.choice(g.vars)] if g.vars and r.random()<.5 else []):
                for p in {r.choice(places) for _ in range(r.choice([1,1,1,2]))}: sites[p].append(v)
                g.vars.append(v)
            a,b=g.nest(depth,sites); kr+=a; py+=b
        for v in dict.fromkeys(g.vars):
            if r.random()<.2: x,px=g.number(v); a,b=g.add(x,px); kr+=a; py+=b
        return kr,py
    def make(g,i):
        """The function, the one that calls it, and what they print."""
        r=g.r; g.used|={'marks'} if r.random()<.3 else set(); kr,py=g.nests(r.choice([1,1,1,1,2])); py=g.names(py)
        size=lambda:r.choice([0,1,2,3,3,4,5,6]); num=lambda:r.randint(-4,20)
        data=dict(xs=('&[int]',[num() for _ in range(size())]),ys=('&mut [int]',[num() for _ in range(size())]),small=('&[u8]',[r.randint(0,30) for _ in range(size())]),halves=('&[float]',[num()+.5 for _ in range(size())]),
            rows=('&[[int]]',[[num() for _ in range(size())] for _ in range(size())]),marks=('&mut [int]',[0]*4))
        given=[l for l in data if l in g.used]; first=[]; pyfirst=[]
        for l,ty,v in ('own','[int]',[num() for _ in range(size())]),('five','[int; 5]',[num() for _ in range(5)]):
            if l in g.used: first.append(f'let {l}: {ty} = {v}'); pyfirst.append(f'{l} = {v}')
        n=r.randint(0,5); params=', '.join([f'{l}: {data[l][0]}' for l in given]+['n: int']); lent=', '.join([('&mut ' if 'mut' in data[l][0] else '&')+l for l in given]+[str(n)])
        text=f'fn f{i}({params}) -> int {{\n'+''.join(f'    {y}\n' for y in ['let mut s = 0',*first,*g.first,*kr,'return s'])+'}\n'
        lets=[f'let {"mut " if "mut" in data[l][0] else ""}{l}: {data[l][0].replace("&mut ","").lstrip("&")} = {data[l][1]}' for l in given]
        text+=f'fn go{i}() {{\n'+''.join(f'    {y}\n' for y in [*lets,f'print(f{i}({lent}))',*(['print(marks)'] if 'marks' in g.used else [])])+'}\n'
        code=f'def f({", ".join([*given,"n"])}):\n'+''.join(f'    {y}\n' for y in ['s = 0',*pyfirst,*g.pyfirst,*py,'return s'])
        E=dict(rem=rem,State=types.SimpleNamespace,each=each,times=times,sum_of=sum_of); exec(code,E); marks=[0]*4; out=shown(E['f'](*[marks if l=='marks' else data[l][1] for l in given],n))
        return i,text,out+('\n'+shown(marks) if 'marks' in g.used else ''),code
def write(cases,f):
    """Gives the first line of each function."""
    head='import "std/sync"\n'*any('sync.' in c[1] for c in cases)+HEAD; o=[head]; lines=head.count('\n')+1; at=[]
    for c in cases: at.append((lines,c)); o.append(c[1]); lines+=c[1].count('\n')
    with open(f,'w') as file: file.write(''.join(o)+'fn main() {\n'+''.join(f'    print("@{c[0]}")\n    go{c[0]}()\n' for c in cases)+'}\n')
    return at
def one(seed):
    r=random.Random(seed); why=collections.Counter(); b=f'{D}{seed}'; bads=[]; cases=[Case(random.Random(r.random())).make(i) for i in range(30)]; tried=len(cases)
    while True:
        at=write(cases,b+'.kr'); q,wrong=ask(K,'check',b+'.kr')
        if wrong: return seed,tried,0,[wrong],why
        if q.returncode==0: break
        drop=set()
        for m,l in re.findall(r'^error: (.*)\n\s+--> .*?:(\d+):\d+',q.stderr,flags=re.M):
            x=next((c for a,c in reversed(at) if a<=int(l)),None)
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
    parts=re.split(r'^@(\d+)\n',x.stdout,flags=re.M); got=dict(zip(map(int,parts[1::2]),parts[2::2]))
    for c in cases:
        have=got.get(c[0],'nothing').rstrip('\n')
        if have!=c[2]: f=f'{b}_bad{c[0]}.kr'; write([c],f); bads.append(f'RESULT {kind} it printed `{have[:60]}`, and it should be `{c[2][:60]}`: {f}'.replace('\n',' '))
    if x.returncode: bads.append(f'END {kind} it ended with {x.returncode} `{x.stderr.strip()[:160]}`: {b}.kr')
    shutil.rmtree(b+'.dSYM',ignore_errors=True)
    for e in('.kr','')[any(b+'.kr' in y for y in bads):]:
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
