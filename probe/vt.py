"""A small terminal for driving spyc: a screen kept as cells (character and SGR), and Spyc, which runs one in a pty.
Only what spyc's own drawing uses (ratatui: cursor moves, SGR, erases, plain text) plus common extras."""
import os, pty, select, time, fcntl, termios, struct, re, threading, signal, unicodedata, codecs, json

def width(ch):
    if ord(ch) < 0x300: return 1
    if unicodedata.combining(ch) or ord(ch) in (0x200b, 0x200d, 0xfe0f): return 0
    return 2 if unicodedata.east_asian_width(ch) in 'WF' else 1

class Screen:
    def __init__(s, rows, cols):
        s.rows, s.cols = rows, cols; s.clear_all(); s.r = s.c = 0; s.sgr = ''; s.st = 'g'; s.buf = ''; s.dec = codecs.getincrementaldecoder('utf-8')('replace')
        s.modes = set(); s.title = ''; s.unknown = {}
    def clear_all(s): s.g = [[(' ', '')] * s.cols for _ in range(s.rows)]
    def resize(s, rows, cols):
        old = s.g; s.rows, s.cols = rows, cols; s.clear_all()
        for r in range(min(rows, len(old))):
            for c in range(min(cols, len(old[r]))): s.g[r][c] = old[r][c]
        s.r = min(s.r, rows - 1); s.c = min(s.c, cols - 1)
    def feed(s, data):
        for ch in s.dec.decode(data):
            if s.st == 'g':
                if ch == '\x1b': s.st = 'e'
                elif ch == '\r': s.c = 0
                elif ch == '\n':
                    if s.r == s.rows - 1: s.g.pop(0); s.g.append([(' ', '')] * s.cols)
                    else: s.r += 1
                elif ch == '\b': s.c = max(0, s.c - 1)
                elif ch < ' ' or ch == '\x7f': pass
                else:
                    w = width(ch)
                    if w == 0: continue
                    if s.c + w > s.cols:
                        s.c = 0
                        if s.r < s.rows - 1: s.r += 1
                    s.g[s.r][s.c] = (ch, s.sgr)
                    if w == 2 and s.c + 1 < s.cols: s.g[s.r][s.c + 1] = ('', s.sgr)
                    s.c += w
            elif s.st == 'e':
                if ch == '[': s.st = 'c'; s.buf = ''
                elif ch in ']P_^X': s.st = 's'; s.buf = ch
                elif ch in '()#%': s.st = 'e1'
                else: s.st = 'g'
            elif s.st == 'e1': s.st = 'g'
            elif s.st == 'c':
                if '@' <= ch <= '~': s.st = 'g'; s.csi(ch, s.buf)
                else: s.buf += ch
            elif s.st == 's':
                if ch == '\x07': s.osc(s.buf); s.st = 'g'
                elif ch == '\x1b': s.st = 'se'
                elif len(s.buf) < 5000: s.buf += ch
            elif s.st == 'se': s.osc(s.buf); s.st = 'g'
    def osc(s, b):
        if b[:3] in (']0;', ']2;'): s.title = b[3:]
    def csi(s, f, p):
        if p and p[:1] in '?><=':
            if p[0] == '?' and f in 'hl':
                for m in p[1:].split(';'): (s.modes.add if f == 'h' else s.modes.discard)(m)
                if '1049' in p: s.clear_all()
            return
        n = [int(x) if x.isdigit() else 0 for x in p.split(';')] if p else []
        a = lambda i, d=1: n[i] if len(n) > i and n[i] else d
        if f in 'Hf': s.r = min(a(0), s.rows) - 1; s.c = min(a(1), s.cols) - 1
        elif f == 'A': s.r = max(0, s.r - a(0))
        elif f == 'B': s.r = min(s.rows - 1, s.r + a(0))
        elif f == 'C': s.c = min(s.cols - 1, s.c + a(0))
        elif f == 'D': s.c = max(0, s.c - a(0))
        elif f == 'G': s.c = min(a(0), s.cols) - 1
        elif f == 'd': s.r = min(a(0), s.rows) - 1
        elif f == 'm': s.sgr = '' if p in ('', '0') else p[2:] if p.startswith('0;') else (s.sgr + ';' + p)[-120:]
        elif f == 'J':
            if a(0, 0) == 2: s.clear_all()
            elif a(0, 0) == 0:
                s.g[s.r][s.c:] = [(' ', '')] * (s.cols - s.c)
                for r in range(s.r + 1, s.rows): s.g[r] = [(' ', '')] * s.cols
        elif f == 'K':
            k = a(0, 0); lo, hi = (s.c, s.cols) if k == 0 else (0, s.c + 1) if k == 1 else (0, s.cols)
            for c in range(lo, min(hi, s.cols)): s.g[s.r][c] = (' ', '')
        elif f == 'X':
            for c in range(s.c, min(s.c + a(0), s.cols)): s.g[s.r][c] = (' ', '')
        else: s.unknown[f] = s.unknown.get(f, 0) + 1
    def text(s): return '\n'.join(''.join(c for c, _ in row).rstrip() for row in s.g)

class Spyc:
    """spyc in a pty of its own. env is the whole environment."""
    def __init__(s, argv, env, cwd, rows=40, cols=120, raw=None):
        s.scr = Screen(rows, cols); s.lock = threading.Lock(); s.out = open(raw, 'ab', buffering=0) if raw else None; s.nbytes = 0; s.status = None; s.last = time.monotonic(); s.tap = None; s.queries = 0; s.gone = False
        s.pid, s.fd = pty.fork()
        if s.pid == 0:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0)); os.chdir(cwd); os.execve(argv[0], argv, env)
        threading.Thread(target=s.read, daemon=True).start()
    def read(s):
        P = [(b'\x1b[c', b'\x1b[?62;22c'), (b'\x1b[0c', b'\x1b[?62;22c'), (b'\x1b[>c', b'\x1b[>1;10;0c'), (b'\x1b[5n', b'\x1b[0n'), (b'\x1b[?u', b'\x1b[?0u'), (b'\x1b]10;?', b'\x1b]10;rgb:ffff/ffff/ffff\x1b\\'), (b'\x1b]11;?', b'\x1b]11;rgb:0000/0000/0000\x1b\\')]
        while True:
            try:
                while not select.select([s.fd], [], [], 0.1)[0]:
                    if s.gone: return
                if s.gone: return
                d = os.read(s.fd, 65536)
            except (OSError, ValueError): break
            if not d: break
            t = time.monotonic()
            with s.lock: s.scr.feed(d); s.nbytes += len(d); s.last = t
            if s.tap: s.tap(t, d)
            if s.out: s.out.write(d)
            for q, a in P:
                for _ in range(d.count(q)): s.w(a); s.queries += 1
            for _ in range(d.count(b'\x1b[6n')): s.w(b'\x1b[%d;%dR' % (s.scr.r + 1, s.scr.c + 1))
    def w(s, b):
        if isinstance(b, str): b = b.encode()
        try:
            while b: n = os.write(s.fd, b[:1000]); b = b[n:]
        except OSError: pass
        return time.monotonic()
    def text(s):
        with s.lock: return s.scr.text()
    def cells(s):
        with s.lock: return [list(r) for r in s.scr.g]
    def wait(s, pat, t=10, gone=False):
        """Seconds until pat (a regex, or a function of the text) shows, or None."""
        t0 = time.monotonic(); f = pat if callable(pat) else (lambda x: re.search(pat, x))
        while True:
            if bool(f(s.text())) != gone: return time.monotonic() - t0
            if time.monotonic() - t0 > t or (s.ended() and time.monotonic() - t0 > 1): return None
            time.sleep(0.01)
    def settle(s, quiet=0.3, t=5):
        t0 = time.monotonic()
        while time.monotonic() - t0 < t and time.monotonic() - max(s.last, t0) < quiet: time.sleep(0.02)
    def resize(s, rows, cols):
        with s.lock: s.scr.resize(rows, cols)
        fcntl.ioctl(s.fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    def ended(s):
        if s.status is None:
            try: p, st = os.waitpid(s.pid, os.WNOHANG)
            except ChildProcessError: p, st = s.pid, -1
            if p: s.status = st
        return s.status is not None
    def wait_end(s, t=20):
        t0 = time.monotonic()
        while time.monotonic() - t0 < t:
            if s.ended(): return time.monotonic() - t0
            time.sleep(0.02)
    def hangup(s):
        """The window closed: the terminal's side of the pty goes, as an emulator's does."""
        s.gone = True; time.sleep(0.3); os.close(s.fd)
    def kill9(s):
        if not s.ended(): os.kill(s.pid, signal.SIGKILL); s.wait_end()
