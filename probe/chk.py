import os,sys,time,re,shutil,subprocess
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import vt
BIN='/home/rev/work/bin/spyc'; F=os.path.join(os.path.dirname(os.path.abspath(__file__)),'fakes')
RES=[]
def ok(name,cond,note=''):
    RES.append((name,bool(cond))); print(('PASS ' if cond else 'FAIL ')+name+((' -- '+str(note)) if note!='' else ''),flush=True)
class W:
    def __init__(w,name,rc='',proj='',init=None,scripts={},tabs=None,args=(),files=None,extra={}):
        w.r='/tmp/chk/'+name; shutil.rmtree(w.r,ignore_errors=True)
        for n in ('h','s','c/spyc/lua','run','w'): os.makedirs(w.r+'/'+n,mode=0o700)
        w.p=w.r+'/w/proj'; os.makedirs(w.p+'/sub/deep'); w.clip=w.r+'/clip'; w.mlog=w.r+'/mlog'; open(w.mlog,'w').close()
        for n in files or ('aaa.txt','bbb.txt','ccc.txt','ddd.txt'): open(w.p+'/'+n,'w').write(''.join(f'{n} line {i}\n' for i in range(1,200)))
        open(w.p+'/Makefile','w').write('all:\n\ttrue\n'); open(w.p+'/sub/inner.txt','w').write('x\n')
        if proj: open(w.p+'/.spycrc.toml','w').write(proj)
        g=lambda *a: subprocess.run(['git','-c','user.name=t','-c','user.email=t@t',*a],cwd=w.p,check=True,capture_output=True)
        g('init','-q','-b','main'); g('add','-A'); g('commit','-qm','first')
        open(w.r+'/clipcmd','w').write('#!/bin/sh\ncat > '+w.clip+'.n; mv '+w.clip+'.n '+w.clip+'\n'); os.chmod(w.r+'/clipcmd',0o755)
        pane='' if tabs is None else '[pane]\ntabs = ['+', '.join('"'+t+'"' for t in tabs)+']\n'
        open(w.r+'/h/.spycrc.toml','w').write(rc+'\n[clipboard]\ncommand = "'+w.r+'/clipcmd"\n'+pane)
        open(w.r+'/h/.bashrc','w').write('PS1="$ "\n')
        if init is not None: open(w.r+'/c/spyc/init.lua','w').write(init)
        for k,v in scripts.items(): open(w.r+'/c/spyc/lua/'+k+'.lua','w').write(v)
        w.env=dict(HOME=w.r+'/h',XDG_STATE_HOME=w.r+'/s',XDG_CONFIG_HOME=w.r+'/c',XDG_RUNTIME_DIR=w.r+'/run',TMPDIR=w.r+'/run',PATH=F+':/usr/bin:/bin',SHELL='/bin/bash',TERM='xterm-256color',COLORTERM='truecolor',LANG='C.UTF-8',EDITOR=F+'/ed',EDGATE=w.r+'/edgate',MLOG=w.mlog,BGATE=w.r+'/bgate',**extra)
        w.raw=w.r+'/raw'; w.s=vt.Spyc([BIN,*args],w.env,w.p,rows=36,cols=120,raw=w.raw)
        w.s.wait(r'aaa|sub',20); w.s.settle(0.6,8)
    def t(w): return w.s.text()
    def key(w,k,q=0.35): w.s.w(k); time.sleep(0.05); w.s.settle(q,5)
    def cmd(w,c,q=0.5): w.key(':'); w.key(c+'\r',q)
    def find(w,pat,nth=0):
        c=w.s.cells(); n=0
        for r,row in enumerate(c):
            line=''; idx=[]
            for i,(ch,_) in enumerate(row):
                line+=ch; idx+= [i]*len(ch)
            for m in re.finditer(pat,line):
                if n==nth: return r+1,idx[m.start()]+1
                n+=1
        return None
    def m(w,b,at,up=True,q=0.35):
        r,c=at; w.s.w(f'\x1b[<{b};{c};{r}M'+(f'\x1b[<{b};{c};{r}m' if up else '')); time.sleep(0.05); w.s.settle(q,5)
    def drag(w,a,b,mod=0):
        w.s.w(f'\x1b[<{mod};{a[1]};{a[0]}M'); time.sleep(0.1)
        w.s.w(f'\x1b[<{32+mod};{b[1]};{b[0]}M'); time.sleep(0.1)
        w.s.w(f'\x1b[<{mod};{b[1]};{b[0]}m'); w.s.settle(0.4,5)
    def wheel(w,d,at,n=1):
        for _ in range(n): w.s.w(f'\x1b[<{64 if d<0 else 65};{at[1]};{at[0]}M'); time.sleep(0.06)
        w.s.settle(0.4,5)
    def clipped(w,t=3):
        e=time.time()+t
        while time.time()<e:
            if os.path.exists(w.clip): x=open(w.clip).read(); os.unlink(w.clip); return x
            time.sleep(0.02)
        return None
    def rawtail(w,a): return open(w.raw,'rb').read()[a:]
    def rawlen(w): return os.path.getsize(w.raw)
    def show(w,what): print('--- '+what); print('\n'.join('| '+l for l in w.t().split('\n') if l.strip() and l.strip() not in ('~','│')),flush=True)
    def end(w):
        open(w.r+'/edgate','w').close()
        if not w.s.ended(): w.s.kill9()
        left=[]
        for p in os.listdir('/proc'):
            if p.isdigit() and int(p)!=os.getpid():
                try: e=open(f'/proc/{p}/environ','rb').read()
                except OSError: continue
                if (w.r+'/run').encode() in e: left.append(int(p))
        for p in left:
            try: os.kill(p,9)
            except OSError: pass
def only():
    print('== %d checks, %d failed'%(len(RES),sum(not c for _,c in RES))); print('failed:',[n for n,c in RES if not c])
