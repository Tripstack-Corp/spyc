from chk import *
w=W('proj',args=['--no-lua']); d=w.r+'/c/spyc/projects'; ls=lambda: sorted(os.listdir(d)) if os.path.isdir(d) else []
bar=lambda: [l for l in w.t().split('\n') if 'main' in l or 'proj' in l or 'Work' in l][:2]
w.cmd('project name'); print('name alone:',[l for l in w.t().split('\n') if l.strip()][-1][:100])
w.cmd('project name General Work',1); ok('name with a space',ls()==['General Work.toml'],ls()); ok('shows at once','General Work' in w.t(),bar()); print(open(d+'/General Work.toml').read())
w.cmd('project name a/b',0.6); ok('a / is refused',ls()==['General Work.toml'],[l for l in w.t().split('\n') if l.strip()][-1][:100])
w.cmd('project name .x',0.6); ok('a leading . is refused',ls()==['General Work.toml'],[l for l in w.t().split('\n') if l.strip()][-1][:100])
open(d+'/taken.toml','w').write('home = "/usr"\n'); time.sleep(1); w.cmd('project name taken',0.6); ok('a taken name is refused','General Work.toml' in ls(),[l for l in w.t().split('\n') if l.strip()][-1][:100])
w.cmd('project config',1.5); ok(':project config opens the editor','ED OPEN' in w.t()); w.key('\x01k'); w.show('editor open')
w.end()
w=W('proj2',tabs=['bash'],args=['--no-lua']); d=w.r+'/c/spyc/projects'
w.key('\x01k'); w.cmd('project config',1.5); w.show('config with a pane: agents stay in view'); ok('makes <name>.toml with home',ls()==['proj.toml'],ls())
w.key('\x01j'); w.key('\x01k',0.6); w.show('^a k from the editor');
w.end()
# an editor open, a project with no file: named; with a file: refused
w=W('proj3',tabs=['bash'],args=['--no-lua']); d=w.r+'/c/spyc/projects'
w.key('\x13n',1); w.key('\x01a'); w.m(0,w.find('aaa')); w.key('V',1.2); w.key('\x01b',0.6); w.show('V in a, keyboard in b')
w.cmd('project name fresh',1); ok('no file and an editor open: named',ls()==['fresh.toml'],(ls(),[l for l in w.t().split('\n') if l.strip()][-1][:100]))
w.cmd('project name again',1); ok('a file and an editor open: refused',ls()==['fresh.toml'],[l for l in w.t().split('\n') if l.strip()][-1][:100])
w.cmd('project config',1); ok(':project config with an editor open: refused','editor is open' in w.t(),[l for l in w.t().split('\n') if l.strip()][-1][:100]); w.end()
only()
