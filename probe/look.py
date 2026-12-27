from chk import *
w=W('look',tabs=['bash','mouser'],args=['--no-lua']); w.show('start'); print(sorted(w.s.scr.modes)); w.key('\x01k'); w.show('after ^a k')
w.m(2,w.find('bbb')); w.show('right-click on bbb.txt'); w.key('\x1b'); w.end()
