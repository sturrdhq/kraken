"""Random values that hold several pointers, made in place or by calls, and given to functions that store one of them behind
another. The data changes afterwards. What the compiler accepts runs with memory checks.
Usage: mixfuzz.py <kraken> <out> <seed> <count> [-v], with 80 functions for each of `count`."""
import collections,concurrent.futures as cf,os,random,re,subprocess,sys
from ask import QUIET,ask,lost,run
from jobs import JOBS
K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True); N=80
HEAD='''struct W { list: [&str], text: str }
struct H { list: [&str], more: [&str], text: str, own: str, w: W, u: W, r: &mut str, v: &str, n: int }
struct F { list: &mut [&str], item: &str }
struct C { list: &mut [&str], item: &str
    auto fn close(self) { self.list.push(self.item) } }
struct D { a: &mut W, b: &str, n: int }
struct T { a: &mut W, b: &mut W }
struct G { f: &mut F, item: &str }
struct B { box: &mut H, name: &str }
struct M { list: &mut [&str], text: &mut str }
struct MC { list: &mut [&str], text: &mut str
    auto fn close(self) { self.list.push(&*self.text) } }
struct L { list: &mut [&str] }
struct X { text: &mut str }
struct P { l: L, x: X }
struct V { n: &mut int, item: &str }
struct S { n: int, r: &mut str }
struct S2 { s: &mut S, n: int }
struct FV { list: &mut [&str], v: V }
struct FR { list: &mut [&str], v: &mut V }
struct FL { list: &mut [&str], vs: [V] }
enum E { Mut(l: &mut [&str]), View(s: &str), Both(f: F) }
fn f_a(h: &mut H) -> F { return F(list: &mut h.list, item: &h.text) }
fn f_b(h: &mut H) -> F { return F(list: &mut h.w.list, item: h.text[0..4]) }
fn f_c(h: &mut H) -> F { return F(list: &mut h.list, item: &*h.r) }
fn f_d(h: &mut H) -> F { return F(list: &mut h.list, item: h.v) }
fn f_e(h: &mut H, t: &str) -> F { return F(list: &mut h.more, item: t) }
fn f_g(w: &mut W) -> F { return F(list: &mut w.list, item: &w.text) }
fn f_p(h: &mut H) -> F from h.list, h.text { return F(list: &mut h.list, item: &h.text) }
fn fs_a(h: &mut H) -> [F] { return [F(list: &mut h.list, item: &h.text), F(list: &mut h.more, item: &h.own)] }
fn fo_a(h: &mut H) -> F? { return F(list: &mut h.list, item: &h.own) }
fn d_a(h: &mut H) -> D { return D(a: &mut h.w, b: &h.own, n: 1) }
fn d_b(w: &mut W) -> D { return D(a: w, b: "lit", n: 1) }
fn d_c(w: &mut W, t: &str) -> D { return D(a: w, b: t, n: 1) }
fn t_a(h: &mut H) -> T { return T(a: &mut h.w, b: &mut h.u) }
fn t_b(a: &mut W, b: &mut W) -> T { return T(a: a, b: b) }
fn b_a(h: &mut H) -> B { return B(box: h, name: "n") }
fn e_a(h: &mut H) -> [E] { return [E.View(&h.text), E.Mut(&mut h.list)] }
fn m_a(h: &mut H) -> M { return M(list: &mut h.list, text: &mut h.text) }
fn m_b(w: &mut W) -> M { return M(list: &mut w.list, text: &mut w.text) }
fn m_c(h: &mut H) -> M { return M(list: &mut h.more, text: &mut *h.r) }
fn v_a(h: &mut H) -> V { return V(n: &mut h.n, item: &*h.r) }
fn v_b(h: &mut H) -> V { return V(n: &mut h.n, item: &h.text) }
fn v_c(h: &mut H) -> V { return V(n: &mut h.n, item: h.v) }
fn v_s(s: &mut S) -> V { return V(n: &mut s.n, item: &*s.r) }
fn v_s2(s: &mut S2) -> V { return V(n: &mut s.n, item: &*s.s.r) }
fn whole(h: &mut H) -> &mut H { return h }
fn wof(h: &mut H) -> &mut W { return &mut h.w }
fn lof(h: &mut H) -> &mut [&str] { return &mut h.list }
fn ws_a(h: &mut H) -> [&mut W] { return [&mut h.w, &mut h.u] }
fn idf(f: F) -> F { return f }
fn mix_v(f: F) { f.list.push(f.item) }
fn mix_r(f: &mut F) { f.list.push(f.item) }
fn mix_o(f: F?) { let g = f else { return }
g.list.push(g.item) }
fn mix_l(fs: &mut [F]) { let f = fs.pop() else { return }
f.list.push(f.item) }
fn mix_m(m: &[int: F]) { print(m.len()) }
fn mix_g(g: G) { g.f.list.push(g.item) }
fn mix_g2(g: G) { g.f.list.push(g.f.item) }
fn mix_d(d: D) { d.a.list.push(d.b) }
fn mix_x(m: M) { m.list.push(&*m.text) }
fn mix_xr(m: &mut M) { m.text.push_str("!")
m.list.push("lit") }
fn mix_p(p: P) { p.l.list.push(&*p.x.text) }
fn mix_fv(f: &mut FV) { f.list.push(f.v.item)
*f.v.n += 1 }
fn mix_fr(f: &mut FR) { f.list.push(f.v.item) }
fn mix_frs(fs: &mut [FR]) { let f = fs.pop() else { return }
f.list.push(f.v.item) }
fn mix_frm(fs: &mut [int: FR]) { let f = fs.remove(0) else { return }
f.list.push(f.v.item) }
fn mix_fro(f: FR?) { let g = f else { return }
g.list.push(g.v.item) }
fn mix_gs(gs: &mut [G]) { let g = gs.pop() else { return }
g.f.list.push(g.item) }
fn mix_gm(gs: &mut [int: G]) { let g = gs.remove(0) else { return }
g.f.list.push(g.f.item) }
fn mix_go(g: G?) { let h = g else { return }
h.f.list.push(h.item) }
fn mix_fl(f: &mut FL) { let v = f.vs.pop() else { return }
f.list.push(v.item) }
fn mix_dr(d: &mut D) { d.a.list.push(d.b)
d.n += 1 }
fn mix_e(es: &mut [E]) { let a = es.pop() else { return }
let b = es.pop() else { return }
when a { Mut(l) { when b { View(s) { l.push(s) }
_ { } } }
_ { } } }
fn swap_in(f: &mut F from t, t: &str) { f.item = t }
fn put(l: &mut [&str] from t, t: &str) { l.push(t) }
fn use_b(b: &mut B) { b.box.list.push(b.name) }
fn keep(out: &mut [F] from f, f: F) { out.push(f) }
fn s(x: &str) { if x.len() > 0 { print(x[0..1]) } print(x) }
fn all(l: &[&str]) { for x in l { s(x) } }
fn long(n: int) -> str { return f"text number {n} that is long enough for the heap" }
fn w_of(n: int) -> W { return W(list: [], text: long(n)) }
fn show(h: &H) { all(&h.list)
all(&h.more)
all(&h.w.list)
all(&h.u.list)
s(h.r)
s(h.v) }
'''
def func(r,i):
    par=r.random()<.35
    L=['let mut base = long(1)','let mut s1 = long(2)','let mut s2 = long(3)','let mut out: [&str] = []']
    mk=lambda n,t:f'H(list: [], more: [], text: long({n}), own: long({n+1}), w: w_of({n+2}), u: w_of({n+3}), r: &mut {t}, v: &base, n: 0)'
    if par: pre=f'fn f{i}(h: &mut H, base: &str, out: &mut [&str] from h, base) {{\n'; L=['let mut loc = long(4)']; hs=['h']
    else: L+=[f'let mut h = {mk(10,"s1")}','let mut loc = long(4)']; hs=['h']
    form=r.choice(['h','h','h','xs','p','whole','item','item'])
    if par and form in ('xs','item'): form='p'
    ref=('h' if par else '&mut h'); at='h'
    if form=='xs': L[-2]=f'let mut xs = [{mk(10,"s1")}]'; at='xs[0]'; ref='&mut xs[0]'
    if form=='item':
        at,make=r.choice([('xs[0]',[f'let mut xs = [{mk(10,"s1")}]']),('xs[0]',[f'let mut xs: [H; 1] = [{mk(10,"s1")}]']),('xs[0]',['let mut xs: [int: H] = [:]',f'xs[0] = {mk(10,"s1")}'])])
        L[-2:-1]=make; ref='&mut xs[0]'
    body=[]
    if form=='item': body.append(f'let p = {r.choice(["&mut xs[0]"]*3+["whole(&mut xs[0])"])}'); at='p'; ref='&mut *p'
    if form=='p': body.append(f'let p = {"&mut *h" if par else "&mut h"}'); at='p'; ref='&mut *p'
    if form=='whole': body.append(f'let p = whole({ref})'); at='p'; ref='&mut *p'
    n=[0]; vals=[]
    def nm(): n[0]+=1; return f'v{n[0]}'
    def txt(): return r.choice([f'&{at}.text',f'{at}.own[0..4]',f'&{at}.w.text',f'&*{at}.r',f'{at}.v','&loc','"lit"','base[0..3]' if par else '&base'])
    def lst(): return r.choice([f'&mut {at}.list',f'&mut {at}.more',f'&mut {at}.w.list','&mut *out' if par else '&mut out',f'lof({ref})'])
    def wv(): return r.choice([f'&mut {at}.w',f'&mut {at}.u',f'wof({ref})'])
    def f(): return r.choice([f'f_a({ref})',f'f_b({ref})',f'f_c({ref})',f'f_d({ref})',f'f_e({ref}, {txt()})',f'f_g({wv()})',f'f_p({ref})']+[f'F(list: {lst()}, item: {txt()})']*6+([f'idf({f()})'] if r.random()<.5 else []))
    def d(): return r.choice([f'd_a({ref})',f'd_b({wv()})',f'd_c({wv()}, {txt()})',f'D(a: {wv()}, b: {txt()}, n: 0)'])
    def own(): return r.choice([f'&mut {at}.text',f'&mut {at}.own',f'&mut {at}.w.text',f'&mut *{at}.r','&mut loc'])
    def m(): return r.choice([f'm_a({ref})',f'm_b({wv()})',f'm_c({ref})']+[f'M(list: {lst()}, text: {own()})']*5)
    def vw(): return r.choice([f'v_a({ref})',f'v_b({ref})',f'v_c({ref})']*2+[f'V(n: &mut {at}.n, item: {txt()})']*3+['v_s(&mut sm)','v_s(&mut *sm2.s)','v_s2(&mut sm2)','V(n: &mut sm.n, item: &*sm.r)']*2)
    def far(): return lst() if r.random()<.4 else '&mut *out' if par else '&mut out'   # a list that lives longer than the values
    c=r.randrange(38); v=nm()
    if c==0: body.append(f'mix_v({f()})')
    elif c in(1,2): body+= [f'let mut {v} = {f()}',f'mix_r(&mut {v})',f's({v}.item)']
    elif c==3: body.append(f'mix_o({r.choice([f(),f"fo_a({ref})"])})')
    elif c in(4,5): body+=[f'let mut {v} = {r.choice([f"[{f()}]",f"[{f()}]",f"fs_a({ref})"])}',f'mix_l(&mut {v})']
    elif c==6: body+=[f'let mut {v}: [F] = []',f'{v}.push({f()})',f'mix_l(&mut {v})']
    elif c==7: body+=[f'let mut {v}: [F] = []',f'keep(&mut {v}, {f()})',f'mix_l(&mut {v})']
    elif c==8: body+=[f'let mut {v} = {f()}',f'{r.choice(["mix_g","mix_g2"])}(G(f: &mut {v}, item: {txt()}))']
    elif c==9: body.append(f'mix_d({d()})')
    elif c in(10,11): body+=[f'let mut {v} = {d()}',f'mix_dr(&mut {v})',f'mix_dr(&mut {v})']
    elif c==12: body+=[f'let {v} = {r.choice([f"t_a({ref})",f"t_b({wv()}, {wv()})",f"T(a: {wv()}, b: {wv()})"])}',f'let mut e = F(list: &mut {v}.a.list, item: &{v}.b.text)','mix_r(&mut e)']
    elif c==13: body+=[f'let mut {v} = {r.choice([f"e_a({ref})",f"[E.View({txt()}), E.Mut({lst()})]"])}',f'mix_e(&mut {v})']
    elif c==14: body+=[f'let mut {v} = {f()}',f'swap_in(&mut {v}, {txt()})',f'mix_r(&mut {v})']
    elif c==15: body+=[f'let mut {v} = {f()}',f'{v}.item = {txt()}',f'mix_r(&mut {v})']
    elif c==16: body+=[f'let mut {v} = {r.choice([f"b_a({ref})",f"B(box: {ref}, name: {txt()})"])}',f'use_b(&mut {v})',f'use_b(&mut {v})']
    elif c==17: body.append(f'let {v} = C(list: {lst()}, item: {txt()})')
    elif c==18: body+=[f'let mut {v} = ws_a({ref})',f'let a = {v}.pop() else {{ return }}',f'let b = {v}.pop() else {{ return }}',r.choice(['mix_v(F(list: &mut a.list, item: &b.text))','mix_d(D(a: a, b: &b.text, n: 0))','let mut e = D(a: a, b: "x", n: 0)\n        mix_dr(&mut e)'])]
    elif c==19: body+=[f'let l = {lst()}',f'let t = {txt()}',f'mix_v(F(list: l, item: t))']
    elif c==20: body.append(f'put({lst()}, {txt()})')
    elif c==21: body+=[f'let mut {v} = 0 > 1 ? {f()} : {f()}',f'mix_r(&mut {v})']
    elif c==22: body+=[f'for i in 0..2 {{ let mut {v} = {f()}',f'mix_r(&mut {v}) }}']
    elif c==23: body+=[f'let mut {v} = {f()}',f'if {v}.item.len() > 2 {{ {v}.item = {txt()} }}',f'mix_r(&mut {v})']
    elif c in(24,25): body.append(f'mix_x({m()})')
    elif c==26: body+=[f'let mut {v} = {m()}',f'mix_xr(&mut {v})',f'mix_x({v})']
    elif c==27: body.append(f'let {v} = MC(list: {lst()}, text: {own()})')
    elif c==28: body.append(f'mix_p(P(l: L(list: {lst()}), x: X(text: {own()})))')
    elif c in(29,30): body+=[f'let mut {v} = FV(list: {far()}, v: {vw()})',f'mix_fv(&mut {v})']
    elif c==31: body+=[f'let mut w = {vw()}',f'let mut {v} = FR(list: {far()}, v: &mut w)',f'mix_fr(&mut {v})']
    elif c==32: body+=[f'let mut {v} = FL(list: {far()}, vs: [{vw()}])',f'mix_fl(&mut {v})']
    elif c==33: body+=[f'let w = {vw()}','out.push(w.item)']
    elif c>33:   # a struct that was in a variable first, or that got its pointer from one, goes into a list, a map or a `T?`
        g=r.random()<.4; t='G' if g else 'FR'; to='mix_g' if g else 'mix_fr'; w='&mut w'; body.append(f'let mut w = {f() if g else vw()}')
        if r.random()<.4: body.append('let q = &mut w'); w='q'
        x=f'G(f: {w}, item: {txt()})' if g else f'FR(list: {far()}, v: {w})'
        if r.random()<.7: body.append(f'let x = {x}'); x=r.choice(['x','x','x','{ x }'])
        how=r.choice(['push','push','insert','append','=','set','map','map','opt','opt='])
        if how in('push','insert','append','=','set'):
            put={'push':f'.push({x})','insert':f'.insert(0, {x})','append':f'.append([{x}])','=':f' = [{x}]','set':f'[0] = {x}'}[how]
            body+=[f'let mut {v}: [{t}] = []']+([f'let mut w0 = {f() if g else vw()}',f'{v}.push('+(f'G(f: &mut w0, item: {txt()})' if g else f'FR(list: {far()}, v: &mut w0)')+')'] if how=='set' else [])+[f'{v}{put}',f'{to}s(&mut {v})']
        elif how=='map': body+=[f'let mut {v}: [int: {t}] = [:]',f'{v}[0] = {x}',f'{to}m(&mut {v})']
        elif how=='opt': body+=[f'let {v}: {t}? = {x}',f'{to}o({v})']
        else: body+=[f'let mut {v}: {t}? = none',f'{v} = {x}',f'{to}o({v})']
    hh='xs[0]' if form in ('xs','item') else 'h'
    ch=[f'{hh}.text = long(30)',f'{hh}.own = long(31)',f'{hh}.w.text = long(32)',f'{hh}.u.text = long(33)',f'*{hh}.r = long(36)',f'{hh}.text.push_str(&long(37))\n    {hh}.text.push_str(&long(38))']
    ch=r.sample(ch,r.randint(1,3))
    if not par and r.random()<.3: ch.append('base = long(34)')
    if r.random()<.5: ch.append('loc = long(35)')
    shows=[f'show({"h" if par else "&"+hh})',f'all({"out" if par else "&out"})']; r.shuffle(shows); shows=shows[:r.choice([1,2,2])]
    if any('sm' in x for x in body):   # a small struct with a `&mut` in it
        two=any('sm2' in x for x in body); L+=['let mut far = long(7)','let mut sm = S(n: 0, r: &mut far)']+['let mut sm2 = S2(s: &mut sm, n: 0)']*two
        ch.append(('*sm2.s' if two else '*sm')+'.r = long(39)')
    code='\n    '.join(L+['if true {']+['    '+x for x in body]+['}']+ch+shows)
    if par: return pre+'    '+code+'\n}\n'+f'fn go{i}() {{\n    let base = long(1)\n    let mut s1 = long(2)\n    let mut h = {mk(10,"s1")}\n    let mut out: [&str] = []\n    f{i}(&mut h, &base, &mut out)\n    h.text = long(40)\n    all(&out)\n    show(&h)\n}}\n'
    return f'fn go{i}() {{\n    {code}\n}}\n'
def main(ids): return 'fn main() {\n'+''.join(f'    print("@{i}")\n    go{i}()\n' for i in ids)+'    print("end")\n}\n'
def one(seed):
    """Gives the functions that were accepted and ran, what is wrong, and the reasons for the refusals."""
    r=random.Random(seed); fs=[func(r,i) for i in range(N)]; b=f'{D}{seed}'; keep=list(range(N)); why=collections.Counter(); bads=[]
    def write():
        src=HEAD; at=[]
        for i in keep: at.append((src.count('\n')+1,i)); src+=fs[i]
        open(b+'.kr','w').write(src+main(keep)); return at
    while True:
        at=write(); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong: return seed,0,[wrong],why
        if q.returncode==0: break
        drop=set()
        for m,l in re.findall(r'^error: (.*)\n\s+--> .*?:(\d+):\d+',q.stderr,flags=re.M):
            i=next((i for a,i in reversed(at) if a<=int(l)),None)
            if i is None: return seed,0,['REFUSED IN THE FIXED PART: '+m],why
            if i not in drop: why[re.sub(r'`[^`]*`','_',m)[:120]]+=1
            drop.add(i)
        if not drop: return seed,0,['CAN NOT PLACE '+q.stderr[:300]],why
        keep=[i for i in keep if i not in drop]
    while keep and len(bads)<8:
        open(b+'.c','w').write(q.stdout)
        c=subprocess.run(['clang','-std=c11','-fwrapv',*QUIET,'-O1','-fsanitize=address,undefined','-fno-sanitize-recover=all',b+'.c','-o',b,'-lm'],capture_output=True,text=True)
        if c.returncode: return seed,0,['CLANG '+c.stderr[:400]],why
        g,wrong=run(b)
        if wrong: return seed,0,[wrong],why
        if lost(g): return seed,0,bads+[f'RUN {b}.kr '+lost(g)],why
        if g.returncode==0: break
        at=re.findall(r'^@(\d+)$',g.stdout,flags=re.M)
        if not at: return seed,0,bads+[f'RUN ended with {g.returncode} before the first function: {b}.kr {g.stderr[:200]}'],why
        k=int(at[-1]); f=f'{b}_bad{k}.kr'; open(f,'w').write(HEAD+fs[k]+main([k]))
        bads.append(f'MEMORY {f} '+' '.join(re.findall(r'(?:ERROR: |runtime error: |kraken panic: ).*',g.stderr))[:160])
        keep=[i for i in keep if i!=k]; write(); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong or q.returncode: return seed,0,bads+[wrong or 'EMIT '+q.stderr[:300]],why
    for e in('.kr','.c',''):
        if os.path.exists(b+e): os.remove(b+e)
    return seed,len(keep),bads,why
ran=bad=0; why=collections.Counter()
with cf.ThreadPoolExecutor(JOBS) as ex:
    for sd,n,bads,w in ex.map(one,range(SEED,SEED+COUNT)):
        ran+=n; bad+=bool(bads); why+=w
        for x in bads[:3]: print(sd,x)
if '-v' in sys.argv:
    for m,n in why.most_common(20): print(n,m)
print(f'{ran} of {COUNT*N} functions accepted; {bad} programs with a problem')
