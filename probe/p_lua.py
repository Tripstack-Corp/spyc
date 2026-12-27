from chk import *
init='''spyc.notify("TOPLEVEL")
spyc.map("<F5>", function() spyc.navigate(spyc.cwd().."/sub") spyc.action("down") end)
spyc.command("hi", function() spyc.notify("HI-CMD") end)
spyc.command("version", function() spyc.notify("REPLACED") end)
spyc.on("dir_changed", function(ev) spyc.cmd("setenv SEEN="..ev.cwd) end)
'''
busy='local t=os.clock() while os.clock()-t < %s do end '
scripts={'mark':'spyc.action("set_mark")','cmdmark':'spyc.cmd("mark a")','slow':busy%'0.7'+'spyc.action("toggle_pick")','slownav':busy%'0.7'+'spyc.navigate(spyc.cwd().."/sub")',
 'slowmsg':busy%'0.7'+'spyc.notify("LATE")','long':busy%'4'+'spyc.action("toggle_pick") spyc.notify("LONGDONE")','read':'local t=spyc.read("/etc/hostname") spyc.notify("READ:"..#t)',
 'badre':'spyc.search_content("(")','none':'spyc.notify("N="..#spyc.search_content("zzzqqq"))','rel':'spyc.notify("REL="..#spyc.read("aaa.txt"))','ctx':'local c=spyc.context() local k={} for n in pairs(c) do k[#k+1]=n end table.sort(k) spyc.notify(table.concat(k," "))',
 'fail':'spyc.action("toggle_pick") error("boom")','after':'spyc.navigate(spyc.cwd().."/sub") spyc.action("toggle_pick")'}
keys=dict(zip('1234567890','')) 
binds=[('A','mark'),('C','cmdmark'),('S','slow'),('N','slownav'),('X','slowmsg'),('L','long'),('R','read'),('B','badre'),('Z','none'),('V','rel'),('K','ctx'),('F','fail'),('Q','after')]
w=W('lua',rc='keymap=['+','.join(f'"map {k} lua {n}"' for k,n in binds)+']\n',proj='keymap=["map E lua read"]\n',init=init,scripts=scripts)
last=lambda: [l for l in w.t().split('\n') if l.strip()][-1][:110]
ok('a request outside a function is dropped','TOPLEVEL' not in w.t()); 
w.cmd('lua status'); ok(':lua status counts',re.search(r'1 map\(s\), 2 command',w.t()),last())
w.cmd('hi',0.8); ok('spyc.command adds one','HI-CMD' in w.t(),last())
w.cmd('version',0.8); ok('a built-in keeps its name','REPLACED' not in w.t(),last())
w.key(':'); w.key('h\t\t'); w.show('Tab after :h'); w.key('\x1b'); w.key('\x1b')
for k,n,pat in (('A','set_mark by action','unknown action'),('C','mark by cmd','unknown|not a command'),('R','read any path','READ:'),('B','bad regex raises','regex|error'),('Z','nothing found is empty','N=0'),('V','relative read','REL='),('K','context fields','cursor_file cwd filter git_branch picks project_home session_name version')):
    w.key(k,0.8); ok(n,re.search(pat,w.t()),last())
w.key('E',0.8); ok('a repo rc can not run lua','READ:' not in last(),last())
w.key('F',0.8); ok('a failed script does nothing','boom' in w.t() and '1 pick' not in w.t(),last())
# picks land on the entry the cursor was on at the start
w.m(0,w.find('aaa')); w.s.w('S'); time.sleep(0.25); w.key('j'); w.key('j',1.2); w.show('slow pick: cursor moved twice meanwhile')
w.key('\x14'); w.key('\x14')
# runaway
w.m(0,w.find('aaa')); w.s.w('L'); r=w.s.wait('keep waiting',4); ok('keep waiting? after about a second',r is not None and 0.7<r<2.5,r)
w.key('x',1); ok('any other key stops it','keep waiting' not in w.t(),last()); time.sleep(4); ok('a stopped script does nothing','LONGDONE' not in w.t(),last())
w.s.w('L'); w.s.wait('keep waiting',4); w.key('y'); ok('y lets it go on',w.s.wait('LONGDONE',12) is not None or w.s.wait('keep waiting',1) is not None,last()); 
for _ in range(6):
    if w.s.wait('LONGDONE',1.2) is not None: break
    if 'keep waiting' in w.t(): w.key('y')
ok('and it finishes','LONGDONE' in w.t(),last())
# event during a script is skipped
w.cmd('setenv SEEN=none'); w.s.w('X'); time.sleep(0.2); w.key('u',1.5); w.cmd('!echo S=$SEEN',1.2); print('SEEN after a folder change during a script:',re.findall(r'S=\S+',w.t())); ok('an event during a script is skipped','S=none' in w.t()); w.key('q')
w.key('\r',1); 
# saving init.lua runs it again
p=w.r+'/c/spyc/init.lua'; open(p,'a').write('spyc.map("<F6>", function() end)\n'); time.sleep(3); w.s.settle(0.5,5); w.cmd('lua status'); ok('saving init.lua runs it again',re.search(r'2 map',w.t()),last())
w.cmd('lua off'); w.key('R'); ok(':lua off',re.search('disabled',w.t()),last()); w.cmd('lua on',1); w.cmd('lua status'); ok(':lua on runs init.lua',re.search(r'2 map',w.t()),last())
w.cmd('lua on',0.6); print('lua on while on:',last())
w.end()
# another column, another project
os.makedirs('/tmp/chk/other',exist_ok=True); open('/tmp/chk/other/zz.txt','w').write('z')
w=W('lua2',rc='keymap=['+','.join(f'"map {k} lua {n}"' for k,n in binds)+']\n',scripts=scripts)
w.cmd('cd '+w.p); w.key('\x13n',1); w.show('two columns')
w.key('\x01a'); w.s.w('N'); time.sleep(0.2); w.key('\x01b',1.5); w.show('slow navigate, gone to column b meanwhile'); 
w.key('\x01a'); w.m(0,w.find('aaa')); w.s.w('S'); time.sleep(0.2); w.key('\x01b',1.5); w.show('slow pick in a, gone to b')
w.key(' n',0.8); w.key('/tmp/chk/other\r',2); w.show('second project'); w.key('S'); time.sleep(0.2); w.key('\x1b'); w.s.w(' 1'); time.sleep(1.6); w.show('gone to another project while the script ran')
ok('gone to another project: dropped and said','dropped' in w.t()); w.end(); only()
