# Random loops with moves and new values. A separate flow analysis decides which programs must be accepted.
# Usage: loopfuzz.py <out> <seed> <count>
import random,sys
out,seed,n=sys.argv[1],int(sys.argv[2]),int(sys.argv[3])
PRE='''struct Node { v: int, s: str, next: Node? }
enum M { Text(str), Two(M, M), Empty }
fn mk0(i: int) -> str { return "text-text-text-{i}".copy() }
fn mk1(i: int) -> Node { return Node(v: i, s: str("node-text-node-x"), next: Node(v: i + 1, s: str("n"), next: none)) }
fn mk2(i: int) -> M { return M.Two(M.Text(str("payload-text-payl")), M.Empty) }
fn mk3(i: int) -> [str] { return [str("list-text-list-tt"), str("b")] }
fn eat0(x: str) {}
fn eat1(x: Node) {}
fn eat2(x: M) {}
fn eat3(x: [str]) {}
fn id0(x: str) -> str { return x }
fn id1(x: Node) -> Node { return Node(v: x.v, s: str("w"), next: x) }
fn id2(x: M) -> M { return M.Two(x, M.Empty) }
fn id3(x: [str]) -> [str] { return x }
fn use0(x: &str) -> int { return x.len() as int }
fn use1(x: &Node) -> int { return x.v }
fn use2(x: &M) -> int { when x { Text(s) { return s.len() as int } Two(a, b) { return use2(a) + use2(b) } Empty { return 1 } } }
fn use3(x: &[str]) -> int { return x.len() as int }
fn may(i: int) -> int fails &str { if i > 40 { fail "big" }; return i }
'''
TY=['str','Node','M','[str]']
class G:
    def __init__(s,sd):
        s.r=random.Random(sd); s.vs=[(f'v{i}',s.r.randrange(4)) for i in range(s.r.randint(1,3))]; s.k=0
    def new(s,p='t'): s.k+=1; return f'{p}{s.k}'
    # trees: ('mv',v)('re',v)('id',v)('use',v)('if',a,b)('loop',kind,body)('brk')('cont')('ret')('try')('when',arms)
    def blk(s,d,lp):
        r=s.r;o=[]
        for _ in range(r.randint(1,4)):
            v=r.choice(s.vs); c=r.random()
            if c<.17:o.append(('mv',v,r.randrange(5)))
            elif c<.38:o.append(('re',v))
            elif c<.48:o.append(('id',v))
            elif c<.58:o.append(('use',v))
            elif c<.62:o.append(('try',))
            elif c<.80 and d:
                o.append(('if',s.blk(d-1,lp),s.blk(d-1,lp) if r.random()<.6 else []))
                # Nothing after this can run. The compiler still checks such code, and flow() doesn't, so write none.
                if s.leaves(o): break
            elif c<.93 and d:o.append(('loop',r.choice(['while','for','forl','wmv' if r.random()<.3 else 'while']),s.blk(d-1,True),v))
            elif c<.97 and lp:o.append((r.choice(['brk','cont']),)); break
            elif c>.985:o.append(('ret',)); break
        return o
    # Whether a block always ends in break, continue or return.
    def leaves(s,b): return bool(b) and (b[-1][0] in('brk','cont','ret') or b[-1][0]=='if' and s.leaves(b[-1][1]) and s.leaves(b[-1][2]))
    # state: frozenset of maybe-moved names, or None when unreachable. Returns the state and records errors.
    def flow(s,b,st,lp):
        for x in b:
            if st is None:return None
            k=x[0]
            if k in('mv','use'):
                if x[1][0] in st:s.bad=True
                if k=='mv':st=st|{x[1][0]}
            elif k=='id':
                if x[1][0] in st:s.bad=True
                st=st-{x[1][0]}
            elif k=='re':st=st-{x[1][0]}
            elif k=='if':st=s.join(s.flow(x[1],st,lp),s.flow(x[2],st,lp))
            elif k=='brk':lp['b']=s.join(lp['b'],st);return None
            elif k=='cont':lp['c']=s.join(lp['c'],st);return None
            elif k=='ret':return None
            elif k=='loop':
                h=st
                while True:
                    c=h
                    if x[1]=='wmv':
                        if x[3][0] in c:s.bad=True
                        c=c|{x[3][0]}
                    l={'b':None,'c':None}; e=s.flow(x[2],c,l); e=s.join(e,l['c']); nh=s.join(h,e)
                    if nh==h:break
                    h=nh
                st=s.join(c,l['b'])
        return st
    def join(s,a,b): return b if a is None else a if b is None else a|b
    def txt(s,b,ind):
        p='    '*ind;o=[]
        for x in b:
            k=x[0]
            if k=='brk':o.append(p+'break');continue
            if k=='cont':o.append(p+'continue');continue
            if k=='ret':o.append(p+'return 0');continue
            if k=='try':o.append(p+'n += try may(n)');continue
            if k=='if':
                o+=[p+f'if n % {s.r.randint(2,4)} == {s.r.randint(0,1)} {{']+s.txt(x[1],ind+1)+([p+'} else {']+s.txt(x[2],ind+1) if x[2] else [])+[p+'}'];continue
            if k=='loop':
                i=s.new('i')
                if x[1]=='while':o+=[p+f'let mut {i} = 0',p+f'while {i} < {s.r.randint(1,3)} {{',p+f'    {i} += 1',p+f'    n += 1']+s.txt(x[2],ind+1)+[p+'}']
                elif x[1]=='wmv':
                    o+=[p+f'let mut {i} = 0',p+f'while tk{x[3][1]}({x[3][0]}) && {i} < 3 {{',p+f'    {i} += 1',p+f'    n += 1']+s.txt(x[2],ind+1)+[p+'}']
                else:o+=[p+f'for {i} in '+('0..3' if x[1]=='for' else 'mk3(1)')+' {',p+'    n += 1']+s.txt(x[2],ind+1)+[p+'}']
                continue
            v,t=x[1]
            if k=='mv':
                y=s.new(); o.append(p+[f'eat{t}({v})',f'let {y} = {v}',f'k{t}.push({v})',f'let {y} = [{v}]',f'eat{t}(id{t}({v}))'][x[2]])
            elif k=='re':o.append(p+f'{v} = mk{t}(n)')
            elif k=='id':o.append(p+f'{v} = id{t}({v})')
            else:o.append(p+f'n += use{t}(&{v})')
        return o
with open(out,'w') as f:
    for sd in range(seed,seed+n):
        g=G(sd); b=g.blk(3,False); g.bad=False; g.flow(b,frozenset(),None)
        l=['fn go() -> int fails &str {','    let mut n = 0']+[f'    let mut {v}: {TY[t]} = mk{t}(0)' for v,t in g.vs]+[f'    let mut k{t}: [{TY[t]}] = []' for t in sorted({t for _,t in g.vs})]
        l+=g.txt(b,1)+['    return n','}','fn main() { print(go() else -1) }']
        f.write(f'=== {"x_" if g.bad else ""}l{sd}\n{PRE}'+''.join(f'fn tk{t}(x: {TY[t]}) -> bool {{ return true }}\n' for t in range(4))+'\n'.join(l)+'\n\n')
