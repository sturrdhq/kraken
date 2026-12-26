"""For random tests with 80 functions in a program. It leaves out the functions that the compiler refuses. The others run with
memory checks, each in eight ways: `go<i>(way)`, with `way` from 0 to 7. If one goes wrong, it is kept in a file of its own.
A function that stops at an index out of bounds or at a missing key is fine."""
import collections,concurrent.futures as cf,os,random,re,subprocess,sys
from ask import QUIET,ask,lost,run
from jobs import JOBS
HERE=os.path.dirname(os.path.abspath(__file__))
def main(ids): return 'fn main() {\n'+''.join(f'print("@{i}")\nfor way in 0..8 {{ go{i}(way) }}\n' for i in ids)+'print("end")\n}\n'

def one(K,D,HEAD,make,seed):
    """Gives how many functions were tried, how many were accepted, what is wrong, and the reasons for the refusals."""
    r=random.Random(seed); cases=[(i,make(r,i)) for i in range(80)]; tried=len(cases); b=f'{D}{seed}'; why=collections.Counter(); bads=[]
    def write(cases,f):
        src=HEAD; at=[]
        for x in cases: at.append((src.count('\n')+1,x)); src+=x[1]
        at.append((src.count('\n')+1,None)); open(f,'w').write(src+main([c[0] for c in cases])); return at
    def test(cases,b):
        """Runs these functions. Gives what went wrong and the last function that ran."""
        write(cases,b+'.kr'); q,wrong=ask(K,'emit-c',b+'.kr')
        if wrong or q.returncode: return wrong or 'EMIT '+q.stderr[:300],None
        open(b+'.c','w').write(q.stdout)
        c=subprocess.run(['clang','-std=c11','-fwrapv',*QUIET,'-O1','-include','stdlib.h','-include','stdio.h','-include',os.path.join(HERE,'tools','track.h'),'-fsanitize=address,undefined','-fno-sanitize-recover=all',b+'.c','-o',b,'-lm'],capture_output=True,text=True)
        if c.returncode: return 'CLANG '+c.stderr[:400],None
        x,wrong=run(b)
        if wrong: return wrong,None
        k=re.findall(r'^@(\d+)$',x.stdout,flags=re.M)
        if x.returncode: return ' '.join(re.findall(r'(?:ERROR: |runtime error: |kraken panic: |panic: ).*',x.stderr))[:160] or f'EXIT {x.returncode} {x.stderr[:160]}',int(k[-1]) if k else None
        return lost(x) or ('LEAK' if 'LEAKED' in x.stderr else ''),None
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

def test(HEAD,make):
    """The whole test, with the arguments from the command line: <kraken> <out> <seed> <count> [-v]. `make(r, i)` gives function i."""
    K,D,SEED,COUNT=sys.argv[1],sys.argv[2]+'/',int(sys.argv[3]),int(sys.argv[4]); os.makedirs(D,exist_ok=True)
    ran=tried=bad=0; why=collections.Counter()
    with cf.ThreadPoolExecutor(JOBS) as ex:
        for sd,t,n,bads,w in ex.map(lambda sd:one(K,D,HEAD,make,sd),range(SEED,SEED+COUNT)):
            tried+=t; ran+=n; bad+=bool(bads); why+=w
            for x in bads: print(sd,x)
    if '-v' in sys.argv:
        for m,n in why.most_common(40): print(n,m)
    print(f'{ran} of {tried} functions accepted; {bad} programs with a problem')
