from chk import *
OSC=lambda b: re.findall(rb'\x1b\]9;([^\x07\x1b]*)',b)
bel=lambda b: len(re.findall(rb'\x07',re.sub(rb'\x1b\][^\x07\x1b]*(\x07|\x1b\\\\)',b'',b)))
off='[notify]\ndesktop = false\nbell = false\nvisual = false\n'
w=W('ntest',rc=off,args=['--no-lua']); a=w.rawlen(); w.cmd('notify test',1.5); b=w.rawtail(a); ok(':notify test fires all channels though off',OSC(b) and bel(b)>0,(OSC(b),bel(b))); w.end()
for sup in ('false','true'):
    for where in ('pane','list'):
        w=W('sup'+sup+where,rc='[notify]\ndesktop_via = "osc9"\nsuppress_focused_tab = '+sup+'\n',tabs=['blocker'],args=['--no-lua'])
        w.key('w\r',0.6); w.key('auto\r',0.6)
        if where=='list': w.key('\x01k')
        a=w.rawlen(); time.sleep(13); b=w.rawtail(a); print('suppress_focused_tab',sup,'keyboard in the',where,'->',OSC(b),'tab in view:', 'blocker' in w.t())
        if sup=='true' and where=='list': ok('suppress_focused_tab says nothing of the tab IN VIEW with the keyboard in the list',not OSC(b),OSC(b)); w.show('that screen')
        if sup=='true' and where=='pane': ok('suppress_focused_tab quiets the tab that has the keyboard',not OSC(b),OSC(b))
        w.end()
only()
