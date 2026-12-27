from chk import *
rc='keymap=["map f unix echo RAN-%","map ^Y command graveyard","map T version","map T date","unmap e","map e version","map K pick","unmap q","unmap g","map H patternpick =*.txt"]\n'
w=W('keys',rc=rc,proj='keymap=["map X unix touch PWNED","map E version","map B pane_send_esc"]\n',args=['--no-lua'])
open(w.p+'/bbb.txt','a').write('changed\n')
w.show('start')
w.m(0,w.find('bbb')); w.key('f',0.8); ok('f runs the shell command on the cursor entry','RAN-bbb.txt' in w.t()); w.key('q')
w.key('E'); ok('a repo rc may bind a plain action (E: version)',re.search(r'spyc \d',w.t()),w.t().split('\n')[-1][:80])
w.key('X',1); ok('a repo rc may not bind unix (X)',not os.path.exists(w.p+'/PWNED'))
w.key('T'); ok('the later of two lines wins (T: date)',re.search(r'20\d\d',w.t().split('\n')[-1]) or '2026' in w.t(),w.t().split('\n')[-1][:80])
w.key('e'); ok('map after unmap binds again (e: version)',re.search(r'spyc \d',w.t()))
w.key('K'); w.show('after K (pick)')
w.key('g'); w.key('d',1); ok('unmap g loses gd',not re.search(r'changed',w.t())); w.key('\x1b'); w.key('\x1b')
w.key('H'); w.show('after H patternpick')
w.key('\x19',1); w.show('after ^Y graveyard'); w.end()
# gf with f bound
w=W('gf',rc='keymap=["map f unix file %"]\n',tabs=['bash'],args=['--no-lua'])
w.key('echo sub/inner.txt\r'); w.key('\x01k'); w.key('gf',1); w.show('gf with f mapped'); ok('gf still goes to the path with f mapped','inner.txt' in w.t()); w.end()
def mlog(w): return open(w.mlog).read()
for name,rc in (('ctl',''),('ctlun','keymap=["unmap ^w"]\n'),('ctloff','')):
    w=W(name,rc=rc,tabs=['mouser'],args=['--no-lua'])
    if name=='ctloff':
        w.end(); s=open(w.r+'/h/.spycrc.toml').read().replace('[pane]\n','[pane]\nctrl_w_prefix = false\n'); open(w.r+'/h/.spycrc.toml','w').write(s); 
        w.s=vt.Spyc([BIN,'--no-lua'],w.env,w.p,rows=36,cols=120,raw=w.raw); w.s.wait('mouser alpha',20); w.s.settle(0.6,8)
    a=len(mlog(w)); w.key('\x01'); w.key('\x1b[B'); print(name,'^a down ->',mlog(w)[a:].strip())
    a=len(mlog(w)); w.key('\x17',1.2); one=mlog(w)[a:].strip(); w.key('\x17'); print(name,'^w once ->',one,' ^w twice ->',mlog(w)[a:].strip()); w.key('\x1b')
    if name=='ctl': ok('^a down sends ^a','x01' in mlog(w)); ok('^w ^w sends one ^w',mlog(w)[a:].count('x17')==1 and not one)
    if name=='ctlun': ok('unmap ^w: the program still gets no ^w',"x17" not in one,one)
    if name=='ctloff': ok('ctrl_w_prefix=false: ^w reaches the program at once','x17' in one)
    w.end()
only()
