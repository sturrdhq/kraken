"""Random functions that move values out of `&mut` parameters, or give a pointer into them. The caller changes the data while
it still uses the result. What the compiler accepts runs with memory checks.
Usage: takefuzz2.py <kraken> <out> <seed> <count>, with 40 functions and 200 callers for each of `count`."""
import sys,random,subprocess,os,re,concurrent.futures as cf
from ask import QUIET,ask,lost,run
from jobs import JOBS
K,D,SEED,N=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
HEAD='''struct Pair { view: &str, owned: str }

struct Out { pair: Pair, view: &str }

struct Node { view: &str, owned: str, kids: [Node] }

struct Scope { up: (&mut Scope)?, text: str, view: &str }

enum Slot { Empty, Full(pair: Pair), Text(text: &str, own: str) }

struct Two[K, V] { keys: [K], values: [V], text: str }

struct With[K] { key: K, why: &str }

struct Big { pairs: [Pair], text: str, view: &str, maybe: Pair?, words: [str], views: [&str], slot: Slot, node: Node, scope: Scope }

struct One { one: Pair?, text: str }

struct Hold[T] { it: T, r: &mut T, list: [T], name: str }

struct Far { r: &mut [Pair], w: &mut [&str], own: str, pairs: [Pair] }

fn s_text(x: &str) { if x.len() > 0 { print(x[0..1]) } print(x) }

fn s_pair(p: &Pair) {
    s_text(p.view)
    s_text(&p.owned)
}

fn s_out(p: &Out) {
    s_pair(&p.pair)
    s_text(p.view)
}

fn s_node(p: &Node) {
    s_text(p.view)
    s_text(&p.owned)
    for k in &p.kids { s_node(k) }
}

fn s_scope(p: &Scope) {
    s_text(p.view)
    s_text(&p.text)
    let u = p.up else { return }
    s_text(&u.text)
    s_text(u.view)
}

fn s_slot(p: &Slot) {
    when p {
        Empty { print("empty") }
        Full(pair) { s_pair(pair) }
        Text(text, own) {
            s_text(text)
            s_text(own)
        }
    }
}

fn s_views(p: &[&str]) { for x in p { s_text(x) } }

fn s_words(p: &[str]) { for x in p { s_text(x) } }

fn s_pairs(p: &[Pair]) { for x in p { s_pair(x) } }

fn s_two(p: &Two[&str, str]) {
    s_views(&p.keys)
    s_words(&p.values)
    s_text(&p.text)
}

fn s_with(p: &With[&str]) {
    s_text(p.key)
    s_text(p.why)
}

fn s_big(b: &Big) {
    s_pairs(&b.pairs)
    s_text(&b.text)
    s_text(b.view)
    let m = b.maybe else { return }
    s_pair(m)
    s_words(&b.words)
    s_views(&b.views)
    s_slot(&b.slot)
    s_node(&b.node)
}

fn s_far(b: &Far) {
    s_pairs(b.r)
    s_views(b.w)
    s_text(&b.own)
    s_pairs(&b.pairs)
}

fn pr(v: &str) -> Pair { return Pair(view: v, owned: str("an owned text on the heap")) }

fn nd(v: &str) -> Node { return Node(view: v, owned: str("the owned text of a node"), kids: []) }

fn tree(v: &str) -> Node { return Node(view: v, owned: str("the owned text of a tree"), kids: [nd(v), nd(v), nd(v), nd(v)]) }

fn two(v: &str) -> Two[&str, str] { return Two[&str, str](keys: [v, v, v, v], values: [str("value one on the heap"), str("value two on the heap"), str("value three on the heap")], text: str("the text of a two")) }

fn big(v: &str) -> Big {
    return Big(pairs: [pr(v), pr(v), pr(v), pr(v), pr(v)], text: str("the text of the big one"), view: v, maybe: pr(v), words: [str("word one on the heap"), str("word two on the heap"), str("word three on the heap")], views: [v, v, v, v], slot: Slot.Full(pr(v)), node: tree(v), scope: Scope(up: none, text: str("the text of a scope"), view: v))
}

fn s_one(p: &One) {
    s_text(&p.text)
    let m = p.one else { return }
    s_pair(m)
}

fn one(v: &str) -> One { return One(one: pr(v), text: str("the text of a one")) }

fn same(v: &str) -> &str { return v }

fn both_pair(v: &str) -> Pair { return Pair(view: v, owned: str("made by a function")) }

'''
# type -> (views of its own data, views behind a `&`, pairs that can be moved out, other things)
SHOW={'Pair':'s_pair','Out':'s_out','Node':'s_node','Scope':'s_scope','Slot':'s_slot','[Pair]':'s_pairs','[&str]':'s_views','&str':'s_text','Big':'s_big','Two[&str, str]':'s_two','With[&str]':'s_with','Far':'s_far','One':'s_one'}
MAKE={'Pair':'pr({t})','Node':'tree({t})','Slot':'Slot.Full(pr({t}))','[Pair]':'[pr({t}), pr({t}), pr({t}), pr({t})]','[&str]':'[{t}, {t}, {t}, {t}]','Big':'big({t})','Two[&str, str]':'two({t})','One':'one({t})'}
PARTS={ # path expressions, with p for the parameter
 'Big':dict(own=['&p.text','&p.words[0]','&p.pairs[0].owned','&p.node.owned','&p.node.kids[0].owned','&p.scope.text'],far=['p.view','p.pairs[0].view','p.views[0]','p.node.view','p.scope.view'],
   pair=['p.pairs.pop()','p.maybe.take()'],node=['p.node.kids.pop()'],view=['p.views.pop()'],scope=['&mut p.scope'],fields=['text','words','pairs','node','view','views','scope','maybe','node.owned','scope.text'],
   change=['p.text = str("changed to another text")','p.words = []','p.words.pop()','p.pairs.pop()','p.pairs = []','p.view = "new"','p.maybe = none','p.node = nd("n")','p.node.kids.pop()','p.scope.text = str("changed scope text")','p.pairs.push(pr("x"))','p.views.pop()','p.slot = Slot.Empty']),
 '[Pair]':dict(own=['&p[0].owned'],far=['p[0].view'],pair=['p.pop()'],change=['p.pop()','p = []','p.push(pr("pushed"))']),
 'Node':dict(own=['&p.owned','&p.kids[0].owned'],far=['p.view','p.kids[0].view'],node=['p.kids.pop()'],fields=['owned','view','kids'],change=['p.owned = str("changed node text")','p.kids.pop()','p.kids = []','p = nd("new")']),
 'Two[&str, str]':dict(own=['&p.text','&p.values[0]'],far=['p.keys[0]'],view=['p.keys.pop()'],fields=['text','values','keys'],change=['p.text = str("changed two text")','p.values.pop()','p.values = []','p.keys.pop()','p = two("new")']),
 'One':dict(own=['&p.text'],far=[],pair=['p.one.take()'],fields=['one','text'],change=['p.text = str("changed one text")','p.one = none','p = one("new")']),
 'Slot':dict(own=[],far=[],change=['p = Slot.Empty','p = Slot.Full(pr("new"))']),
 '[&str]':dict(own=[],far=['p[0]'],view=['p.pop()'],change=['p.pop()','p = []','p.push("new")']),
 'Far':dict(own=['&p.own','&p.r[0].owned','&p.pairs[0].owned'],far=['p.r[0].view','p.w[0]','p.pairs[0].view'],pair=['p.r.pop()','p.pairs.pop()'],view=['p.w.pop()'],fields=['own','r','w','pairs'],change=['p.own = str("changed far text")','p.r.pop()','p.w.pop()','p.pairs.pop()','p.pairs = []']),
}
RET=['Pair','Pair','Pair?','Out','Node','Node?','Slot','[Pair]','[&str]','&str','Two[&str, str]','With[&str]','Scope','void','void']
class F:
    def __init__(s,r,i):
        s.r,s.i,s.n,s.used=r,i,0,[]; s.a=r.choice(['Big','Big','[Pair]','Node','Two[&str, str]','Slot','Far','Far','One']); s.b=r.choice([None,'One','Big','[Pair]','[&str]','Node','Far','Two[&str, str]'])
        s.ret=r.choice(RET); s.params={'a':s.a}
        if s.b: s.params['b']=s.b
        s.by={x:r.random()<.88 for x in s.params}  # `&mut` or `&`
    def fresh(s): s.n+=1; return f'v{s.n}'
    def view(s,vs):
        r=s.r; k=r.random()
        if vs and k<.35: return r.choice(vs)
        if k<.42: return r.choice(['t','"a literal"'])
        p=r.choice(list(s.params)); d=PARTS[s.params[p]]; c=d['own'] if r.random()<.55 and d['own'] else d['far']
        if not c: return 't'
        x=r.choice(c); m=re.match(r'&?p\.(\w+)',x); s.used.append(p+'.'+m[1] if m and (x[0]=='&' or r.random()<.7) else p)
        return x.replace('p.',p+'.',1).replace('p[',p+'[',1)
    def got(s,kind):
        ps=[(p,x) for p in s.params for x in PARTS[s.params[p]].get(kind,[]) if s.by[p]]
        if not ps: return None
        p,x=s.r.choice(ps); m=re.search(r'p\.(?!pop|take)(\w+)',x); s.used.append(p+'.'+m[1] if m and s.r.random()<.8 else p); return x.replace('p.',p+'.',1).replace('&mut p','&mut '+p,1)
    def pair(s,vs,st):
        r=s.r; g=s.got('pair') if r.random()<.45 else None
        if g:
            v=s.fresh(); st.append(f'let mut {v} = {g} else {{ {s.bail()} }}')
            if r.random()<.3: st.append(f'{v}.view = {s.view(vs)}')
            return v
        return f'{r.choice(["pr","both_pair"])}({s.view(vs)})' if r.random()<.5 else f'Pair(view: {s.view(vs)}, owned: str("made in a function"))'
    def node(s,vs,st):
        g=s.got('node') if s.r.random()<.45 else None
        if g:
            v=s.fresh(); st.append(f'let {v} = {g} else {{ {s.bail()} }}'); return v
        return f'Node(view: {s.view(vs)}, owned: str("a new node"), kids: [])'
    def bail(s): return 'return '+s.lit if s.ret!='void' else 'return'
    def value(s,ty,vs,st):
        r=s.r
        if ty=='&str': return s.view(vs)
        if ty in('Pair','Pair?'): return s.pair(vs,st)
        if ty=='Out': return f'Out(pair: {s.pair(vs,st)}, view: {s.view(vs)})'
        if ty in('Node','Node?'): return s.node(vs,st)
        if ty=='Slot': return f'Slot.Full({s.pair(vs,st)})' if r.random()<.6 else f'Slot.Text({s.view(vs)}, str("slot text"))'
        if ty=='[Pair]': return f'[{s.pair(vs,st)}, {s.pair(vs,st)}]'
        if ty=='[&str]': return f'[{s.view(vs)}, {s.view(vs)}]'
        if ty=='Two[&str, str]': return f'Two[&str, str](keys: [{s.view(vs)}], values: [str("a value")], text: str("text of two"))'
        if ty=='With[&str]': return f'With[&str](key: {s.view(vs)}, why: {s.view(vs)})'
        if ty=='Scope':
            g=s.got('scope') if r.random()<.6 else None
            return f'Scope(up: {g or "none"}, text: str("inner scope"), view: {s.view(vs)})'
    def store(s,vs,st):
        r=s.r; ps=[p for p in s.params if s.by[p]]
        if not ps: return
        p=r.choice(ps); t=s.params[p]
        c={'Big':lambda:r.choice([f'{p}.pairs.push({s.pair(vs,st)})',f'{p}.view = {s.view(vs)}',f'{p}.views.push({s.view(vs)})',f'{p}.maybe = {s.pair(vs,st)}',f'{p}.node.kids.push({s.node(vs,st)})',f'{p}.slot = {s.value("Slot",vs,st)}']),
         '[Pair]':lambda:f'{p}.push({s.pair(vs,st)})','Node':lambda:r.choice([f'{p}.kids.push({s.node(vs,st)})',f'{p}.view = {s.view(vs)}']),
         'Two[&str, str]':lambda:f'{p}.keys.push({s.view(vs)})','One':lambda:f'{p}.one = {s.pair(vs,st)}','Slot':lambda:f'*{p} = {s.value("Slot",vs,st)}','[&str]':lambda:f'{p}.push({s.view(vs)})',
         'Far':lambda:r.choice([f'{p}.r.push({s.pair(vs,st)})',f'{p}.w.push({s.view(vs)})',f'{p}.pairs.push({s.pair(vs,st)})'])}[t]()
        st.append(c)
    def source(s,skip=None):
        r=s.r; out=[]
        if r.random()<.2: return ' from '+', '.join([p for p in [*s.params,'t'] if p!=skip]+[x for x in dict.fromkeys(s.used) if '.' in x and x.split('.')[0]!=skip])
        if r.random()<.6: out=[x for x in dict.fromkeys(s.used+(['t'] if r.random()<.5 else [])) if x.split('.')[0]!=skip]; return ' from '+', '.join(out) if out else ''
        for p in [*s.params,'t']:
            if p==skip or r.random()<.25: continue
            f=PARTS[s.params[p]].get('fields') if p!='t' else None
            if f and r.random()<.45: out+=[f'{p}.{x}' for x in r.sample(f,min(len(f),r.randint(1,3)))]
            else: out.append(p)
        return ' from '+', '.join(out) if out else ''
    def code(s):
        r=s.r; s.lit={'Pair':'pr("x")','Pair?':'none','Out':'Out(pair: pr("x"), view: "y")','Node':'nd("x")','Node?':'none','Slot':'Slot.Empty','[Pair]':'[]','[&str]':'[]','&str':'"z"','Two[&str, str]':'two("x")','With[&str]':'With[&str](key: "x", why: "y")','Scope':'Scope(up: none, text: str("s"), view: "v")','void':''}[s.ret]
        st=[]; vs=[]
        for _ in range(r.randint(0,3)):
            if r.random()<.45: v=s.fresh(); st.append(f'let {v} = {s.view(vs)}'); vs.append(v)
            else: s.store(vs,st)
        if s.ret!='void': e=s.value(s.ret,vs,st); st.append(f'return {e}')
        elif not st: s.store(vs,st)
        sig=[]
        for p,t in s.params.items():
            fr=s.source(p) if s.by[p] and r.random()<.75 else ''
            sig.append(f'{p}: &{"mut " if s.by[p] else ""}{t}{fr}')
        fr=s.source() if s.ret!='void' and r.random()<.5 else ''
        s.sig=[re.sub(r' from .*','',x) for x in sig]
        head=lambda n:f'fn {n}({", ".join(sig)}, t: &str)'+(f' -> {s.ret}{fr}' if s.ret!='void' else '')+' {\n'
        s.wrap=r.random()<.3
        if not s.wrap: return head(f'f{s.i}')+''.join('    '+x+'\n' for x in st)+'}\n'
        inner=head(f'h{s.i}')+''.join('    '+x+'\n' for x in st)+'}\n\n'; sig=[]
        for p,t in s.params.items():
            f2=s.source(p) if s.by[p] and r.random()<.75 else ''
            sig.append(f'{p}: &{"mut " if s.by[p] else ""}{t}{f2}')
        fr=s.source() if s.ret!='void' and r.random()<.5 else ''
        s.sig=[re.sub(r' from .*','',x) for x in sig]
        call=f'h{s.i}({", ".join(s.params)}, {s.view([])})'; body=[('return ' if s.ret!='void' else '')+call]
        if s.ret!='void' and r.random()<.4: body=[f'let v = {call}',*(['let mut x9 = 0','x9 += 1'] if r.random()<.3 else []),'return v']
        return inner+head(f'f{s.i}')+''.join('    '+x+'\n' for x in body)+'}\n'
    def caller(s,k):
        r=s.r; b=['let mut t = str("a text that the caller owns")','let mut other = str("another text that the caller owns")']
        for p,t in s.params.items():
            src='&'+r.choice(['t','other'])
            if t=='Far': b+=[f'let mut {p}r = {MAKE["[Pair]"].format(t=src)}',f'let mut {p}w: [&str] = {MAKE["[&str]"].format(t=src)}',f'let mut {p} = Far(r: &mut {p}r, w: &mut {p}w, own: str("the own text of far"), pairs: {MAKE["[Pair]"].format(t=src)})']
            else: b.append(f'let mut {p}: {t} = {MAKE[t].format(t=src)}')
        args=[]; back={}
        for p,t in s.params.items():
            m='mut ' if s.by[p] else ''; k2=r.random()
            if t=='Far' or k2<.45: args.append(f'&{m}{p}'); continue
            if k2<.6: b.append(f'let {p}p = &mut {p}'); args.append(f'{p}p'); continue
            if k2<.66: args.append(f'&{m}{MAKE[t].format(t="&"+r.choice(["t","other"]))}'); continue
            mk=lambda:MAKE[t].format(t='&'+r.choice(['t','other']))
            b.append(f'let mut {p}h = Hold[{t}](it: {mk()}, r: &mut {p}, list: [{mk()}, {mk()}], name: str("the holder"))')
            form,place=r.choice([(f'&{m}{p}h.it',f'{p}h.it'),(f'&{m}{p}h.list[0]',f'{p}h.list[0]'),(f'{p}h.r',f'*{p}h.r')])
            args.append(form); back[p]=(place,t)
        args=', '.join(args+['&t']); fn=f'f{s.i}'
        if r.random()<.35:
            b.append(f'let g: fn({", ".join(x.split(": ",1)[1] for x in s.sig)}, &str)'+(f' -> {s.ret}' if s.ret!='void' else '')+f' = {fn}'); fn='g'
        call=f'{fn}({args})'
        if s.ret=='void': b.append(call)
        elif s.ret.endswith('?'): b.append(f'let r = {call} else {{ return }}')
        else: b.append(f'let r = {call}')
        for _ in range(r.randint(1,2)):
            if r.random()<.12: b.append(r.choice(['t = str("changed text of the caller")','other = str("changed other text of the caller")'])); continue
            p=r.choice(list(s.params)); t=s.params[p]
            if p in back and r.random()<.7: b.append(f'{back[p][0]} = '+MAKE[t].format(t='"new"') if r.random()<.6 else r.choice([f'{p}h.list = []',f'{p}h.list.pop()',f'{p}h.name = str("changed holder")',f'{p} = '+MAKE[t].format(t='"new"')])); continue
            if t!='Far' and r.random()<.55: b.append(f'{p} = '+MAKE[t].format(t='"new"')); continue
            b.append(re.sub(r'\bp\b',p,r.choice(PARTS[t]['change']),count=1))
        use=[f'{SHOW[t]}(&{p})' for p,t in s.params.items()]
        r.shuffle(use); use=use[:r.randint(0,len(use))]
        if s.ret!='void': use.insert(r.randint(0,len(use)),f'{SHOW[s.ret.rstrip("?")]}({"" if s.ret=="&str" else "&"}r)')
        if not use: use=[f'{SHOW[t]}(&{p})' for p,t in s.params.items()]
        return f'fn c{s.i}_{k}() {{\n'+''.join('    '+x+'\n' for x in b+use)+'}\n'
GEN=['fn g{i}[K, V](a: &mut Two[K, V], f: fn(&V) -> K) -> {R}{F} {{{B}}}','fn g{i}[K, V](a: &mut Two[K, V], f: fn(&K) -> K) -> {R}{F} {{{B}}}','fn g{i}[T, U](a: &mut [T], f: fn(&T) -> U) -> {R}{F} {{{B}}}','fn g{i}[T, U](a: &mut T, f: fn(&mut T) -> U) -> U {{ return f(a) }}','fn g{i}[T](a: &mut T from b, b: &mut T, f: fn(a: &mut T from b, b: &mut T)) {{ f(a, b) }}','fn g{i}[T, U](a: &mut [U] from b, b: &mut [T], f: fn(&T) -> U) {{ a.push(f(&b[0])) }}','fn g{i}[T](a: &mut [T] from b, b: &mut [T], f: fn(&T) -> T) {{ {C} }}']
HELP='''fn own_pair(p: &Pair) -> Pair { return Pair(view: &p.owned, owned: str("made from its text")) }

fn far_pair(p: &Pair) -> Pair { return Pair(view: p.view, owned: str("made from its view")) }

fn own_view(p: &Pair) -> &str { return &p.owned }

fn far_view(p: &Pair) -> &str { return p.view }

fn text_view(p: &str) -> &str { return p }

fn view_view(p: &&str) -> &str { return *p }

fn pop_pair(p: &mut [Pair]) -> Pair { return p.pop() else pr("none") }

fn top_pair(p: &mut [Pair]) -> [Pair] { return [pop_pair(p)] }

fn node_pair(p: &mut Node) -> Pair { return Pair(view: &p.owned, owned: str("from a node")) }

fn node_kid(p: &mut Node) -> Node { return p.kids.pop() else nd("none") }

fn node_view(p: &mut Node) -> &str { return &p.owned }

fn give_kid(a: &mut Node from b, b: &mut Node) { a.kids.push(node_kid(b)) }

fn give_view(a: &mut Node from b, b: &mut Node) { a.view = b.view }

fn point_at(a: &mut Node from b, b: &mut Node) { a.view = &b.owned }

fn give_pair(a: &mut [Pair] from b, b: &mut [Pair]) { a.push(pop_pair(b)) }

'''
class G:
    def __init__(s,r,i):
        s.r,s.i=r,i; k=s.k=r.randrange(len(GEN)); F=r.choice(['',' from a']) if k<3 else ''
        if k<2:
            R=r.choice(['K','K','[K]','With[K]','V','K?','Two[K, V]']); x='f(&a.values[0])' if k==0 else r.choice(['f(&a.keys[0])','a.keys[0]'])
            e={'K':x,'[K]':f'[{x}]','With[K]':f'With[K](key: {x}, why: {r.choice(["&a.text",chr(34)+"w"+chr(34)])})','V':'a.values.pop() else panic_v(&a.values)','K?':'a.keys.pop()','Two[K, V]':f'Two[K, V](keys: [{x}], values: [], text: str("new"))'}[R]
            if R=='V': R='V?'; e='a.values.pop()'
            if R!='K' and F and r.random()<.5: F=r.choice([' from a.keys',' from a.values',' from a.text',' from a.keys, a.text'])
            if 'a.keys[0]' in x and x[0]=='a': x='K'; e='a.keys.pop()'; R='K?'
            s.R=R; s.code_=GEN[k].format(i=i,R=R,F=F,B=f' return {e} ')
        elif k==2:
            R=s.R=r.choice(['U','[U]','T?','[T]']); e={'U':'f(&a[0])','[U]':'[f(&a[0])]','T?':'a.pop()','[T]':None}[R]
            B=f' return {e} ' if e else ' let x = a.pop() else { return [] } return [x] '
            if not e: B='\n    let x = a.pop() else { return [] }\n    return [x]\n'
            s.code_=GEN[k].format(i=i,R=R,F=F,B=B)
        else: s.R=None; s.code_=GEN[k].format(i=i,R='',F='',B='',C=r.choice(['a.push(f(&b[0]))','let x = b.pop() else { return } a.push(x)']) if k!=6 else 'a.push(f(&b[0]))')
    def code(s): return s.code_+'\n'
    def caller(s,k):
        r=s.r; b=['let mut t = str("a text that the caller owns")','let mut other = str("another text that the caller owns")']; n=f'g{s.i}'; src='&'+r.choice(['t','other'])
        def fnv(b,ty,f):
            if r.random()<.2: b.append(f'let gg: {ty} = {n}'); return 'gg'
            return n
        if s.k<2:
            K,V=r.choice([('&str','str'),('Pair','Pair'),('&str','Pair'),('Pair','str')]); mk={'&str':'"k"' if r.random()<.3 else src,'Pair':f'pr({src})','str':'str("a value on the heap")'}
            if V=='str' and K=='Pair': f='pr' if s.k==0 else r.choice(['own_pair','far_pair'])
            elif s.k==0: f={('&str','str'):'text_view',('Pair','Pair'):r.choice(['own_pair','far_pair']),('&str','Pair'):r.choice(['own_view','far_view'])}[K,V]
            else: f='view_view' if K=='&str' else r.choice(['own_pair','far_pair'])
            b.append(f'let mut a = Two[{K}, {V}](keys: [{mk[K]}, {mk[K]}, {mk[K]}], values: [{mk[V]}, {mk[V]}, {mk[V]}], text: str("text of two on the heap"))')
            R=s.R.replace('Two[K, V]','TWO').replace('K',K).replace('V',V); g=fnv(b,f'fn(&mut Two[{K}, {V}], fn(&{V if s.k==0 else K}) -> {K}) -> {R.replace("TWO",f"Two[{K}, {V}]")}',f)
            b.append(f'let r = {g}(&mut a, {f})'+(' else { return }' if R[-1]=='?' else ''))
            for _ in range(r.randint(1,2)): b.append(r.choice([f'a = Two[{K}, {V}](keys: [], values: [], text: str("new"))','a.keys.pop()','a.values.pop()','a.values = []','a.keys = []','a.text = str("another text")']))
            R=R.rstrip('?'); show={'TWO':None,'With['+K+']':None,'str':'s_text(&r)','&str':'s_text(r)','Pair':'s_pair(&r)','[&str]':'s_views(&r)','[Pair]':'s_pairs(&r)'}[R]
            ks='s_text' if K=='&str' else 's_pair'; b.append(show or (f'for x in &r.keys {{ {ks}({"x" if K=="&str" else "x"}) }}' if R=='TWO' else f'{ks}({"" if K=="&str" else "&"}r.key)\n    s_text(r.why)'))
        elif s.k in(2,5,6):
            f=r.choice(['own_pair','far_pair'] if s.k==6 or r.random()<.6 else ['own_view','far_view']); U='Pair' if 'pair' in f else '&str'
            b.append(f'let mut a = {MAKE["[Pair]"].format(t=src)}')
            if s.k==2:
                R=s.R.replace('U',U).replace('T','Pair'); g=fnv(b,f'fn(&mut [Pair], fn(&Pair) -> {U}) -> {R}',f)
                b.append(f'let r = {g}(&mut a, {f})'+(' else { return }' if R[-1]=='?' else '')); b.append(r.choice(['a = []','a.pop()','a = [pr("n")]']))
                b.append({'Pair':'s_pair(&r)','&str':'s_text(r)','[Pair]':'s_pairs(&r)','[&str]':'s_views(&r)'}[R.rstrip('?')])
            else:
                b.append(f'let mut c: [{U if s.k==5 else "Pair"}] = []'); b.append(f'{n}(&mut c, &mut a, {f})'); b.append(r.choice(['a = []','a.pop()','a = [pr("n")]'])); b.append('s_pairs(&c)' if s.k==6 or U=='Pair' else 's_views(&c)')
        elif s.k==3:
            f=r.choice(['pop_pair','top_pair','node_pair','node_kid','node_view']); T='[Pair]' if f in('pop_pair','top_pair') else 'Node'
            b.append(f'let mut a = {MAKE[T].format(t=src)}'); b.append(f'let r = {n}(&mut a, {f})'); b.append(f'a = {MAKE[T].format(t=chr(34)+"new"+chr(34))}')
            b.append({'pop_pair':'s_pair(&r)','top_pair':'s_pairs(&r)','node_pair':'s_pair(&r)','node_kid':'s_node(&r)','node_view':'s_text(r)'}[f])
        else:
            f=r.choice(['give_kid','give_view','point_at','give_pair']); T='[Pair]' if f=='give_pair' else 'Node'
            b+=[f'let mut a = {MAKE[T].format(t=src)}',f'let mut c = {MAKE[T].format(t=src)}',f'{n}(&mut a, &mut c, {f})',f'c = {MAKE[T].format(t=chr(34)+"new"+chr(34))}',f'{SHOW[T]}(&a)']
        if r.random()<.15: b.insert(-1,'t = str("changed text of the caller")')
        return f'fn c{s.i}_{k}() {{\n'+''.join('    '+x+'\n' for x in b)+'}\n'
def check(p,src):
    open(p,'w').write(src); return ask(K,'check',p)
NF,NC=40,5
def batch(seed):
    r=random.Random(seed); msgs={}; items={}
    for i in range(NF):
        f=(G if r.random()<.35 else F)(r,i); items[f'f{i}']=f.code()
        for k in range(NC): items[f'c{i}_{k}']=f.caller(k)
    p=f'{D}b{seed}'; bad_f=set()
    for _ in range(12):
        src=HEAD+HELP; at=[]; line=src.count('\n')+1
        for n,c in items.items():
            src+=c+'\n'; at.append((line,n)); line+=c.count('\n')+1
        names=[n for n in items if n[0]=='c']
        src+='fn main() {\n'+''.join(f'    print("## {c}")\n    {c}()\n' for c in names)+'    print("end")\n}\n'
        q,wrong=check(p+'.kr',src)
        if wrong: return seed,(0,0,0,0),wrong,msgs
        if q.returncode==0: break
        drop=set(); last=''
        for l in q.stderr.split('\n'):
            if l.startswith('error: '): last=re.sub(r'`[^`]*`','_',l)
            m=re.search(r'--> .*?:(\d+):\d+$',l)
            if m and last:
                n=[n for ln,n in at if ln<=int(m[1])]
                if n: drop.add(n[-1]); x=n[-1][0].upper()+' '+last; msgs[x]=msgs.get(x,0)+1
                last=''
        if not drop: return seed,(0,0,0,0),'CAN NOT PLACE '+q.stderr[:300],msgs
        bad_f|={n for n in drop if n[0]=='f'}
        items={n:c for n,c in items.items() if n not in drop and 'f'+n[1:].split('_')[0] not in bad_f}
    else: return seed,(0,0,0,0),'NO END',msgs
    st=(NF,NF-len(bad_f),(NF-len(bad_f))*NC,len(names))
    if not names: return seed,st,'',msgs
    q,wrong=ask(K,'emit-c',p+'.kr')
    if wrong: return seed,st,wrong,msgs
    if q.returncode: return seed,st,'EMIT '+q.stderr[:500],msgs
    open(p+'.c','w').write(q.stdout)
    c=subprocess.run(['clang','-std=c11','-fwrapv',*QUIET,'-O0','-fsanitize=address,undefined','-fno-sanitize-recover=all',p+'.c','-o',p,'-lm'],capture_output=True,text=True)
    if c.returncode: return seed,st,'CLANG '+c.stderr[:500],msgs
    q,wrong=run(p)
    if wrong: return seed,st,wrong,msgs
    if q.returncode and 'kraken panic' in q.stderr and 'ERROR' not in q.stderr: msgs['stopped with a normal panic']=1
    elif q.returncode:
        at=[l for l in q.stdout.split('\n') if l.startswith('## ')]
        return seed,st,f'RUN {q.returncode} in {at[-1] if at else "?"} '+' '.join(l for l in q.stderr.split('\n') if 'ERROR' in l or 'panic' in l or 'runtime error' in l)[:300],msgs
    if lost(q): return seed,st,'RUN '+lost(q),msgs
    for e in('','.c','.kr'): os.remove(p+e)
    return seed,st,'',msgs
tot=[0]*4; allm={}; bads=[]
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,st,b,m in ex.map(batch,range(SEED,SEED+N)):
        tot=[x+y for x,y in zip(tot,st)]
        for x,y in m.items(): allm[x]=allm.get(x,0)+y
        if b: bads.append((sd,b))
for sd,b in bads[:8]: print(sd,b)
if '-v' in sys.argv:
    for x,y in sorted(allm.items(),key=lambda t:-t[1])[:26]: print(y,x[:175])
print('%d of %d functions accepted, and %d of their %d callers;'%(tot[1],tot[0],tot[3],tot[2]),len(bads),'programs with a problem')
