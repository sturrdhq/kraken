import sys,os,re,subprocess,concurrent.futures as cf
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
from jobs import JOBS
from ask import QUIET
K,src,out=map(os.path.abspath,sys.argv[1:4]); os.makedirs(out,exist_ok=True)
CL='/usr/bin/clang'; TR=os.path.dirname(os.path.abspath(__file__))+'/track.h'
progs=[]; cur=None
for l in open(src):
    if l.startswith('=== '): cur=[l[4:].strip(),[],[]]; progs.append(cur)
    elif l.startswith('//> '): cur[2].append(l[4:].rstrip('\n'))
    elif cur: cur[1].append(l)
KW=r'(let|print|return|for|if|when|while|arena|fail|break|continue)\b'
def fix(t):
    if '//raw' in t: return t
    def r(m):
        w=re.search(r'(\w+)$',m[1]); 
        if w and w[1] in('else','return','in','fail','arena','let','if','when','while','for'): return m[0]
        return m[1]+'; '
    return re.sub(r'(\w+|[)\]}"?])[ ]+(?='+KW+')',r,t)
def go(p):
    name,body,exp=p; f=f'{out}/{name}.kr'; open(f,'w').write(fix(''.join(body)))
    try:
        c=subprocess.run([K,'check',f],capture_output=True,text=True,timeout=10)
        if c.returncode: 
            t=c.stderr+c.stdout; m=re.findall(r'error: .*|panicked.*|-->.*',t); 
            return name,('REJECTED' if name[:2]!='x_' or 'expected newline' in t or 'panicked' in t or c.returncode!=1 else 'ok'),re.sub(r'--> .*/','--> ',' | '.join(m[:2]))
        e=subprocess.run([K,'emit-c',f],capture_output=True,text=True,timeout=10)
        if e.returncode: return name,'EMIT FAIL',(e.stderr or e.stdout)[:300]
        open(f'{out}/{name}.c','w').write(e.stdout)
        b=f'{out}/{name}.bin'
        cc=subprocess.run([CL,'-std=c11','-include',TR,'-Wno-macro-redefined','-Wno-unused-function','-Wno-parentheses-equality','-fwrapv','-Wall','-Wextra','-O1','-g','-fsanitize=address,undefined,float-cast-overflow','-fno-sanitize-recover=undefined,float-cast-overflow','-o',b,f'{out}/{name}.c','-lm'],capture_output=True,text=True,timeout=60)
        if cc.returncode: return name,'C ERROR',' | '.join(re.findall(r'error: .*',cc.stderr)[:2])
        w=re.findall(r'warning: .*',cc.stderr)
        r=subprocess.run([b],capture_output=True,text=True,errors='replace',timeout=5,cwd=out,env={**os.environ,'ASAN_OPTIONS':'detect_leaks=0:symbolize=0','UBSAN_OPTIONS':'print_stacktrace=0:symbolize=0'})
        got=r.stdout.rstrip('\n').split('\n') if r.stdout.strip('\n') else []
        res=[]
        m=re.search(r'ERROR: AddressSanitizer: ([^\n]*?)( on | \(|$)',r.stderr); 
        if m: res.append('ASAN '+m[1])
        m=re.search(r'runtime error: (.*)',r.stderr)
        if m: res.append('UBSAN '+m[1])
        m=re.search(r'LEAKED (\d+ blocks)',r.stderr)
        if m: res.append('LEAK '+m[1])
        if 'kraken panic' in r.stderr: res.append(re.search('kraken panic.*',r.stderr)[0])
        o3=f'{out}/{name}.o3'
        c3=subprocess.run([CL,'-std=c11','-fwrapv','-O3',*QUIET,'-o',o3,f'{out}/{name}.c','-lm'],capture_output=True,text=True,timeout=60)
        r3=subprocess.run([o3],capture_output=True,text=True,errors='replace',timeout=5,cwd=out)
        if r3.stdout!=r.stdout and not res: res.append(f'O3 DIFFERS {r3.stdout[:80]!r} vs {r.stdout[:80]!r}')
        if name[:2]=='x_': res.insert(0,'ACCEPTED')
        elif exp and exp!=got: res.append(f'OUTPUT want {exp} got {got}')
        elif not got and not r.returncode and not res: res.append('NO OUTPUT')
        if w: res.append('warn '+w[0])
        if r.returncode and not res: res.append(f'exit {r.returncode} '+r.stderr[:200])
        return name,'BAD' if res else 'ok','; '.join(res)
    except subprocess.TimeoutExpired as x: return name,'TIMEOUT',str(x.cmd[0:2])
with cf.ThreadPoolExecutor(JOBS) as ex:
    rs=list(ex.map(go,progs))
for n,s,d in rs:
    if s!='ok': print(f'{s:9} {n}: {d}')
print(len(rs),'programs;',sum(s=='ok' for _,s,_ in rs),'ok;',sum(s=='ok' and n[:2]!='x_' for n,s,_ in rs),'ran')
