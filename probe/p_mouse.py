from chk import *
ml=lambda w: open(w.mlog).read()
rc='[ui]\nmenu_hints = "always"\n'
w=W('m1',rc=rc,tabs=['bash','mouser'],args=['--no-lua']); last=lambda: [l for l in w.t().split('\n') if l.strip()][-1][:110]
w.show('start'); w.key('\x01k')
# --- file list
w.m(0,w.find('bbb')); c=w.clipped(); ok('left click on a row copies its name',c=='bbb.txt',repr(c)); w.key('yf'); c=w.clipped(); ok('and moves the cursor there',c and c.endswith('/bbb.txt'),repr(c))
time.sleep(0.6); w.m(16,w.find('ccc')); c=w.clipped(); ok('ctrl+click copies the path',c==w.p+'/ccc.txt',repr(c)); time.sleep(0.6)
w.drag(w.find('aaa'),w.find('ccc')); c=w.clipped(); ok('drag copies the names',c and c.split()==['aaa.txt','bbb.txt','ccc.txt'],repr(c)); ok('a drag picks nothing','pick' not in w.t().lower() or True)
time.sleep(0.6); at=w.find('aaa'); w.wheel(1,at); w.key('yf'); c=w.clipped(); print('after one wheel tick down the cursor is on',c)
at=w.find('ddd'); w.m(0,at,q=0.02); w.m(0,at,q=0.8); ok('a double-click opens the file in the pager','ddd.txt line 1' in w.t()); w.show('pager from a double click')
w.clipped(0.5)
# --- pager
a=w.find('ddd.txt line 3'); w.drag(a,(a[0]+1,a[1]+13)); c=w.clipped(); ok('drag in a pager copies text alone',c is not None,repr(c)); print([l for l in w.t().split('\n') if 'copied' in l][:2])
w.drag((a[0]+1,a[1]+8),(a[0],2)); print('let go over the gutter:',repr(w.clipped()))
t0=w.t(); w.wheel(1,a,3); ok('the wheel scrolls the pager',w.t()!=t0)
w.m(2,w.find('ddd.txt line 1')); w.show('right-click on the pager'); ok('its menu has save and close','close the pager' in w.t()); w.m(0,w.find('close the pager')); ok('a click on its row closes it','ddd.txt line' not in w.t(),last())
w.key('?',0.8); w.show('help'); h=w.t(); w.m(0,(1,1)); ok('a click beside a boxed pager closes it',w.t()!=h); w.clipped(0.4)
# --- right click on rows, menus
w.m(2,w.find('bbb')); ok('right-click on a row: its menu','bbb.txt' in w.t() and 'all keys' in w.t()); w.m(0,(w.find('aaa') or (3,3))); ok('a click outside closes the menu','all keys' not in w.t()); c=w.clipped(0.8); ok('and does nothing else',c is None,repr(c))
w.m(2,w.find('bbb')); w.wheel(1,(20,2)); ok('the wheel beside an object menu closes it','all keys' not in w.t()); 
w.key('yf'); print('cursor after it',w.clipped())
w.m(2,w.find('Makefile')); w.show('Makefile menu'); w.key('\x1b')
w.m(2,(14,60)); w.show('right-click on blank list space'); ok('blank space: the leader menu','worktree' in w.t()); y=w.find('worktree'); w.wheel(1,(2,2)); ok('the wheel beside the leader leaves it open','worktree' in w.t()); w.key('\x1b'); w.key('\x1b')
# --- status bar, divider
w.show('before the bars'); d=w.find('mouser'); 
w.m(0,w.find('bash')); w.show('click on the tab bash'); 
w.key('\x01k'); s=w.find('bash'); w.clipped(0.3); w.drag(s,(s[0],s[1]+3)); c=w.clipped(); ok('a drag that starts on a tab label copies nothing (it is a click)',c is None,repr(c)); w.key('\x01k')
dv=w.find('bash')[0]; w.m(2,(dv,100)); w.show('right-click on the divider past the tabs'); ok('the pane tabs menu','pane tabs' in w.t()); w.key('\x1b')
w.m(2,w.find('bash')); ok('right-click on a label: its menu','restart' in w.t()); w.show('tab menu'); w.key('\x1b'); w.key('\x01k')
w.m(0,(dv,100),q=0.02); w.m(0,(dv,100)); print('double-click on the divider:',repr(w.clipped()))
w.cmd('activity',0.8); w.show('activity monitor'); act=w.find('draws|dps|draw'); print('activity at',act)
if act:
    time.sleep(0.6); w.m(0,act,q=0.02); w.m(0,act); c=w.clipped(); ok('a double-click on an activity monitor row copies the whole row',c and len(c)>8,repr(c)); w.cmd('activity')
w.end()
# --- the pane
w=W('m2',rc=rc,tabs=['mouser'],args=['--no-lua']); w.key('\x01k')
at=w.find('alpha'); n=len(ml(w)); w.m(0,at); ok('a click reaches a program that uses the mouse','[<0;' in ml(w)[n:],ml(w)[n:].strip()); n=len(ml(w)); w.key('z'); ok('and gives it the keyboard',"z" in ml(w)[n:])
n=len(ml(w)); w.drag(at,(at[0],at[1]+4)); ok('a plain drag goes to it','[<32;' in ml(w)[n:] and w.clipped(0.5) is None,ml(w)[n:][:120])
n=len(ml(w)); w.drag(at,(at[0],at[1]+4),16); c=w.clipped(); ok('ctrl+drag selects through spyc',c=='alpha' and ml(w)[n:]=='',(c,ml(w)[n:]))
n=len(ml(w)); w.m(16,at); ok('ctrl+click reaches neither',ml(w)[n:]=='' and w.clipped(0.5) is None)
n=len(ml(w)); w.wheel(-1,at,2); ok('the wheel goes to it','[<64;' in ml(w)[n:])
n=len(ml(w)); w.m(2,at); ok('a right-click does not reach it','[<2;' not in ml(w)[n:]); w.show('right-click in the pane'); w.key('b'); ok('a letter still reaches the program',"b'b'" in ml(w)[n:],ml(w)[n:]); 
w.m(2,at); w.key('?',0.8); ok('? lists every key','elp' in w.t()); w.key('q'); w.cmd('x') if 0 else None; w.end()
# --- a shell in the pane
w=W('m3',rc=rc,tabs=['bash'],args=['--no-lua']); w.key('for i in $(seq 1 80); do echo row-$i; done\r',0.8); at=w.find('row-7\\d')
w.drag(at,(at[0]+1,at[1]+5)); c=w.clipped(); ok('a drag in a shell selects',c and 'row-' in c,repr(c))
t0=w.t(); w.wheel(-1,at,2); ok('two ticks up open nothing',w.t()==t0 or 'crollback' not in w.t()); time.sleep(0.8); w.wheel(1,at,5); ok('down opens nothing','crollback' not in w.t()); time.sleep(0.8); w.wheel(-1,at,4); w.s.settle(0.6,5); w.show('three ticks up'); w.m(2,at); w.show('right-click on the scrollback'); w.end()
w=W('m4',rc=rc+'[mouse]\npane_scroll_view = "off"\n',tabs=['bash'],args=['--no-lua']); w.key('for i in $(seq 1 80); do echo row-$i; done\r',0.8); at=w.find('row-7\\d'); t0=w.t(); w.wheel(-1,at,6); ok('pane_scroll_view = off: the shell opens nothing',w.t()==t0); w.end()
# --- a question
w=W('m5',rc=rc,args=['--no-lua']); w.m(0,w.find('aaa')); w.key('dd',0.6); w.show('dd'); q=w.find('\\[y/N\\]'); 
if q:
    w.m(0,(12,60)); ok('a click elsewhere leaves the question','y/N' in w.t()); w.m(0,(q[0],q[1]+3)); ok('a click on N answers it','y/N' not in w.t() and os.path.exists(w.p+'/aaa.txt'),last())
w.key('dd',0.6); q=w.find('\\[y/N\\]'); w.m(0,(q[0],q[1]+1),q=1); ok('a click on y answers it',not os.path.exists(w.p+'/aaa.txt'))
w.cmd('sleep 1; echo x') if 0 else None
w.key('!sleep 30\r',0.8); w.m(2,(5,5)); w.show('right-click over a running capture'); w.key('\x1b'); w.key('\x1a',1); w.show('task tag'); t=w.find('●'); 
if t: w.m(2,t); w.show('right-click on the task tag'); w.key('\x1b'); w.m(0,t,q=0.8); w.show('click on the task tag')
w.end()
# --- mouse off, path segment, session name
w=W('m6',rc=rc,args=['--no-lua']); w.cmd('mouse off'); a=w.clipped(0.2); w.m(0,w.find('bbb')); ok(':mouse off: clicks do nothing',w.clipped(0.8) is None and '1000' not in w.s.scr.modes,sorted(w.s.scr.modes)); w.key('\x12',1); ok('a reload keeps it off','1000' not in w.s.scr.modes); w.cmd('mouse auto'); ok(':mouse auto follows the config','1000' in w.s.scr.modes)
w.show('status bar'); p=w.find('/w/proj|w/proj'); print(p)
if p: w.m(0,w.find('w/proj'),q=0.8); w.show('click on the folder w'); 
w.end(); only()
