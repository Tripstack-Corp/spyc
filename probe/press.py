"""press.py BIN PART...: the real spyc in a pty, copies out of archives and moves between disks.
Everything it makes is in folders of its own under /home/rev/work/pr, /tmp and /dev/shm, and gone after."""
import gzip, hashlib, io, os, random, shutil, signal, stat, subprocess, sys, tarfile, tempfile, time, zipfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import vt

BIN = os.path.abspath(sys.argv[1])
DISK = "/home/rev/work/pr"
os.makedirs(DISK, exist_ok=True)
fails = []

def say(*a): print(*a, flush=True)
def check(ok, what, more=""):
    say("ok   " if ok else "FAULT", what, "" if ok else more)
    if not ok: fails.append(what)

class Place:
    """Folders of one try: p (where spyc starts), out, and spyc's own."""
    def __init__(s, state_on="/tmp", out_on="/tmp"):
        s.tops = {on: tempfile.mkdtemp(prefix="pr", dir=on) for on in {DISK, "/tmp", "/dev/shm"}}
        s.d = {k: f"{s.tops['/tmp']}/{k}" for k in "hcr"}; s.d["s"] = f"{s.tops[state_on]}/s"; s.p = f"{s.tops[DISK]}/p"; s.out = f"{s.tops[out_on]}/out"
        for x in list(s.d.values()) + [s.p, s.out]: os.mkdir(x, 0o700)
        s.env = {"HOME": s.d["h"], "XDG_STATE_HOME": s.d["s"], "XDG_CONFIG_HOME": s.d["c"], "XDG_RUNTIME_DIR": s.d["r"], "TMPDIR": s.d["r"], "PATH": "/usr/bin:/bin", "SHELL": "/bin/sh", "TERM": "xterm-256color", "LANG": "C.UTF-8"}
        s.x = None
    def start(s, cwd=None, args=()):
        s.x = vt.Spyc([BIN, *args], s.env, cwd or s.p, 40, 160); assert s.x.wait(lambda t: t.strip() != "", 30) is not None; s.x.settle(0.5, 10); return s.x
    def keys(s, k, pause=0.02):
        for ch in k: s.x.w(ch); time.sleep(pause)
    def go(s, name):
        """The cursor on name."""
        s.keys("/" + name + "\r"); s.x.settle(0.2, 3)
    def last(s): return next((l.strip() for l in reversed(s.x.text().split("\n")) if l.strip()), "")
    def quit(s):
        if not s.x.ended():
            s.x.w("\x1b"); time.sleep(0.2); s.x.w(":q\r")
            if s.x.wait_end(4) is None: s.x.w("y")
            if s.x.wait_end(8) is None: s.x.kill9(); say("     (it had to be killed)")
        try: os.close(s.x.fd)
        except OSError: pass
    def __enter__(s): return s
    def __exit__(s, *a):
        if s.x: s.quit()
        for t in s.tops.values(): subprocess.run(["chmod", "-R", "u+rwx", t]); shutil.rmtree(t, ignore_errors=True)

def tree(root):
    out = {}
    for d, ds, fs in os.walk(root):
        for n in ds + fs:
            p = os.path.join(d, n); r = os.path.relpath(p, root)
            if os.path.islink(p): out[r] = "->" + os.readlink(p)
            elif os.path.isdir(p): out[r] = "/"
            else:
                try: out[r] = hashlib.file_digest(open(p, "rb"), "md5").hexdigest()
                except OSError as e: out[r] = str(e)
    return out

MEMBERS = {"in/a.txt": b"a", "in/deep/b.txt": b"b" * 5000, "in/deep/none/": None, "in/deep/big": bytes(random.Random(1).randbytes(700_000)), "in/two words": b"", "in/link": "a.txt", "inside.txt": b"no", "top.txt": b"top"}
def fill_tar(f, mode, members=MEMBERS):
    with tarfile.open(fileobj=f, mode=mode) as t:
        for n, b in members.items():
            i = tarfile.TarInfo(n.rstrip("/")); i.mtime = 10**9
            if b is None: i.type = tarfile.DIRTYPE; i.mode = 0o755; t.addfile(i)
            elif isinstance(b, str): i.type = tarfile.SYMTYPE; i.linkname = b; t.addfile(i)
            else: i.size = len(b); i.mode = 0o644; t.addfile(i, io.BytesIO(b))
def make(path, members=MEMBERS):
    if path.endswith(".zip"):
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
            for n, b in members.items():
                i = zipfile.ZipInfo(n); i.compress_type = zipfile.ZIP_DEFLATED
                if b is None: i.external_attr = 0o40755 << 16; z.writestr(i, b"")
                elif isinstance(b, str): i.create_system = 3; i.external_attr = 0o120777 << 16; z.writestr(i, b)
                else: i.create_system = 3; i.external_attr = 0o100644 << 16; z.writestr(i, b)
    elif path.endswith(".zst"):
        # No zstd here: a frame of raw blocks, each with its length and whether it is the last.
        f = io.BytesIO(); fill_tar(f, "w", members); raw = f.getvalue(); size = 1 << 17
        with open(path, "wb") as f:
            f.write(bytes([0x28, 0xB5, 0x2F, 0xFD, 0, 0x38]))
            for at in range(0, len(raw), size): some = raw[at:at + size]; f.write((len(some) << 3 | (at + size >= len(raw))).to_bytes(3, "little") + some)
    else:
        with open(path, "wb") as f: fill_tar(f, "w:gz" if path.endswith("gz") else "w", members)
def wanted(under, members=MEMBERS):
    out = {}
    for n, b in members.items():
        if not n.startswith(under + "/"): continue
        at = n.rstrip("/"); parts = at.split("/")
        for k in range(1, len(parts)): out["/".join(parts[:k])] = "/"
        out[at] = "/" if b is None else "->" + b if isinstance(b, str) else hashlib.md5(b).hexdigest()
    return out
def settled(root, quiet=0.8, t=60):
    was, since, t0 = None, time.monotonic(), time.monotonic()
    while time.monotonic() - t0 < t:
        try: now = [(d, sorted(f)) for d, _, f in os.walk(root)]
        except OSError: now = None
        if now != was: was, since = now, time.monotonic()
        elif time.monotonic() - since > quiet: return
        time.sleep(0.05)

KINDS = ["pkg.zip", "pkg.tar", "pkg.tar.gz", "pkg.tar.zst"]

def matrix():
    for kind in KINDS:
        for how in ("plain", "read-only", "nested"):
            with Place() as pl:
                a = f"{pl.p}/{kind}"; make(a)
                if how == "nested":
                    inner = open(a, "rb").read(); os.remove(a); make(f"{pl.p}/outer.zip", {"sub/" + kind: inner})
                if how == "read-only": os.chmod(a, 0o444); os.chmod(pl.p, 0o555)
                pl.start()
                pl.go("outer" if how == "nested" else "pkg"); pl.keys("\r"); pl.x.settle(0.5, 10)
                if how == "nested":
                    pl.go("sub"); pl.keys("\r"); pl.x.settle(0.4, 5); pl.go("pkg"); pl.keys("\r"); pl.x.settle(0.5, 10)
                pl.go("in"); pl.keys("c" + pl.out + "\r"); pl.x.settle(0.6, 10); settled(pl.out)
                got = tree(pl.out); check(got == wanted("in"), f"c of a folder, {kind}, {how}", f"{pl.last()} {sorted(set(got.items()) ^ set(wanted('in').items()))}")
                # Yank a file and put it down outside.
                pl.go("top"); pl.keys("yy"); pl.x.settle(0.6, 5); said = pl.last(); os.mkdir(pl.out + "/put"); pl.keys("J"); pl.x.settle(0.3, 3); pl.keys(pl.out + "/put\r"); pl.x.settle(0.6, 5); pl.keys("p"); pl.x.settle(0.6, 5); settled(pl.out + "/put")
                got = tree(pl.out + "/put"); check(got == {"top.txt": hashlib.md5(b"top").hexdigest()}, f"yy and p, {kind}, {how}", f"{said} | {pl.last()} {got}")

def fill(on, leave):
    """A file that leaves `leave` bytes on the disk `on`."""
    v = os.statvfs(on); n = v.f_bavail * v.f_frsize - leave; path = f"{on}/pr-fill"
    with open(path, "wb") as f: os.posix_fallocate(f.fileno(), 0, n)
    return path

def full():
    """Where the copy goes is full, and where spyc makes the files."""
    for which in ("out", "state"):
        # One that is unpacked as it opens has its files already.
        for kind in KINDS if which == "out" else KINDS[:2]:
            with Place(state_on="/dev/shm" if which == "state" else "/tmp", out_on="/dev/shm" if which == "out" else "/tmp") as pl:
                make(f"{pl.p}/{kind}"); pl.start(); pl.go("pkg"); pl.keys("\r"); pl.x.settle(0.8, 10); pl.go("in")
                f = fill("/dev/shm", 300_000)
                try:
                    pl.keys("c" + pl.out + "\r"); pl.x.settle(0.8, 15); settled(pl.out); said = pl.last()
                    got, want = tree(pl.out), wanted("in"); whole = all(want.get(k) == v for k, v in got.items())
                    check(whole and got != want and "copied 1" not in said, f"c with a full disk ({which}), {kind}: nothing in part, and it says so", f"{said} {got}")
                    say("     ", said)
                finally: os.remove(f)
                pl.keys("c" + pl.out + "\r"); pl.x.settle(0.8, 15); settled(pl.out)
                got = tree(pl.out); again = got == wanted("in") or "File exists" in pl.last() and all(wanted("in")[k] == v for k, v in got.items())
                check(again, f"... and again with room it is all there, or it says that the link is", f"{pl.last()} {got}"); say("     ", pl.last())
    # R with a graveyard that has no room.
    for size in (50_000, 3_000_000):
        with Place(state_on="/dev/shm") as pl:
            body = random.Random(2).randbytes(size); open(f"{pl.p}/mine", "wb").write(body); pl.start()
            f = fill("/dev/shm", 20_000)
            try:
                pl.go("mine"); pl.keys("Ry"); pl.x.settle(0.8, 10); time.sleep(1); said = pl.last()
                there = os.path.exists(f"{pl.p}/mine")
                check(there, f"R of {size} bytes with no room for it in the graveyard keeps the file", said)
                say("     ", said)
            finally: os.remove(f)

BIG = {f"in/d{d}/f{n}": random.Random(d * 100 + n).randbytes(200_000) for d in range(20) for n in range(20)}
class Hold:
    """The next copy or move of spyc stops at a pause point (a debug build's)."""
    def __init__(s, pl, point): s.at = pl.tops["/tmp"] + "/pause"; s.point = point; s.fifo = None; os.mkdir(s.at); pl.env["SPYC_PAUSE"] = point; pl.env["SPYC_PAUSE_DIR"] = s.at
    def arm(s): os.mkfifo(f"{s.at}/{s.point}")
    def wait(s):
        t0 = time.monotonic()
        while s.fifo is None and time.monotonic() - t0 < 15:
            try: s.fifo = os.open(f"{s.at}/{s.point}", os.O_WRONLY | os.O_NONBLOCK)
            except OSError: time.sleep(0.02)
        if s.fifo is None: check(False, f"spyc stops at {s.point}")
    def free(s):
        if s.fifo is not None:
            try: os.write(s.fifo, b"x")
            except OSError: pass
            os.close(s.fifo); s.fifo = None

def meanwhile():
    """The archive goes, or is another, in the middle of the copy."""
    for kind in KINDS:
        for how in ("deleted", "replaced", "written over", "cut", "deleted, held after one", "written over, held after one"):
            with Place() as pl:
                how, _, hold = how.partition(", "); a = f"{pl.p}/{kind}"; make(a, BIG)
                point = {"held after one": "copy.made"}.get(hold); h = Hold(pl, point) if point else None
                pl.start(); pl.go("pkg"); pl.keys("\r"); pl.x.settle(1, 30); pl.go("in"); pl.keys("c" + pl.out)
                if h: h.arm()
                pl.x.w("\r")
                if h: h.wait()
                else: time.sleep(random.random() * 0.4)
                if how == "deleted": os.remove(a)
                elif how == "replaced": make(a + ".new.zip" if kind.endswith("zip") else pl.p + "/new" + kind[3:], MEMBERS); os.rename(a + ".new.zip" if kind.endswith("zip") else pl.p + "/new" + kind[3:], a)
                elif how == "written over":
                    with open(a, "r+b") as f: f.seek(1000); f.write(b"\0" * 3_000_000)
                else: os.truncate(a, 5_000_000)
                if h: h.free()
                pl.x.settle(1.5, 40); settled(pl.out, 1.5); said = pl.last(); got, want = tree(pl.out), wanted("in", BIG)
                wrong = {k for k, v in got.items() if want.get(k) != v}; whole = got == want
                check(not wrong and (whole or "copied 1" not in said), f"c with the archive {how} meanwhile {hold}, {kind}: no wrong bytes, and not called copied", f"{said} wrong {sorted(wrong)[:5]} {len(got)} of {len(want)}")
                say("     ", len(got), "of", len(want), said)

def ends():
    """spyc ends in the middle."""
    for kind in ("pkg.zip", "pkg.tar.gz"):
        for how in (":q", "TERM", "HUP", "KILL"):
            for n in range(4):
                with Place() as pl:
                    make(f"{pl.p}/{kind}", BIG); pl.start(); pl.go("pkg"); pl.keys("\r"); pl.x.settle(1, 30); pl.go("in")
                    pl.keys("c" + pl.out); pl.x.w("\r"); time.sleep(random.random() * 0.8); asked = ""
                    if how == ":q":
                        pl.x.w(":q\r"); time.sleep(0.4)
                        if not pl.x.ended(): asked = pl.last(); pl.x.w("y"); pl.x.wait_end(10)
                    else: os.kill(pl.x.pid, getattr(signal, "SIG" + how)); pl.x.wait_end(10)
                    ended = pl.x.ended()
                    got, want = tree(pl.out), wanted("in", BIG); spycs = [k for k in got if ".spyc-copy-" in k]
                    wrong = [k for k, v in got.items() if want.get(k) != v and k not in spycs]
                    check(ended and not wrong and (how == "KILL" or not spycs), f"{how} in the middle of c, {kind}, {n}", f"ended {ended} wrong {wrong[:4]} left {spycs[:3]}")
                    arch = pl.d["s"] + "/spyc/archives"; left = os.listdir(arch) if os.path.isdir(arch) else []
                    say("     ", len(got), "of", len(want), "asked:", asked[:110], "| staging left:", left)
                    if how == ":q": check(not left, f"... and nothing of spyc's is left, {how}", left)
                    else:
                        pl.start(); time.sleep(2); left = os.listdir(arch) if os.path.isdir(arch) else []
                        check(not left, "... and the next start clears it", left)

def moves():
    """M to another disk, ended in the middle: each file is whole at one end."""
    for how in ("done", ":q", "TERM", "HUP", "KILL"):
        for n in range(1):
            with Place() as pl:
                src = pl.p + "/tree"
                for k, b in BIG.items(): os.makedirs(os.path.dirname(f"{src}/{k}"), exist_ok=True); open(f"{src}/{k}", "wb").write(b)
                want = tree(src); pl.start(); pl.go("tree"); pl.keys("M" + pl.out); pl.x.w("\r")
                if how == "done":
                    t0 = time.monotonic()
                    while os.path.exists(src) and time.monotonic() - t0 < 60: time.sleep(0.05)
                else:
                    time.sleep(0.05 + random.random() * 0.5)
                    if how == ":q": pl.x.w(":q\r"); time.sleep(0.3); pl.x.ended() or pl.x.w("y"); pl.x.wait_end(10)
                    else: os.kill(pl.x.pid, getattr(signal, "SIG" + how)); pl.x.wait_end(10)
                here, there = tree(src) if os.path.exists(src) else {}, tree(pl.out + "/tree") if os.path.exists(pl.out + "/tree") else {}
                lost = [k for k, v in want.items() if here.get(k) != v and there.get(k) != v]; cut = [k for k, v in there.items() if want.get(k) != v and ".spyc-copy-" not in k]
                check(not lost and not cut and (how != "done" or not here), f"M to another disk, {how}, {n}", f"lost {lost[:4]} cut {cut[:4]}"); say("     ", len(here), "here,", len(there), "there,", len(want), "in all")
    # Held where it matters, and as the source goes.
    for how in (":q", "TERM", "HUP", "KILL"):
        for point, after in (("copy.made", None), ("move.arrived", None), *(("move.arrived", ms) for ms in (0, 1, 2, 4, 8))):
            with Place() as pl:
                src = pl.p + "/tree"
                for k, b in BIG.items(): os.makedirs(os.path.dirname(f"{src}/{k}"), exist_ok=True); open(f"{src}/{k}", "wb").write(b[:3000])
                h = Hold(pl, point); want = tree(src); pl.start(); pl.go("tree"); pl.keys("M" + pl.out); h.arm(); pl.x.w("\r"); h.wait()
                if how == ":q": pl.x.w(":q\r"); time.sleep(0.4)
                if after is not None: h.free(); time.sleep(after / 1000)
                if how == ":q": pl.x.ended() or pl.x.w("y"); pl.x.wait_end(10)
                else: os.kill(pl.x.pid, getattr(signal, "SIG" + how)); pl.x.wait_end(10)
                h.free(); time.sleep(0.2)
                here, there = tree(src) if os.path.exists(src) else {}, tree(pl.out + "/tree") if os.path.exists(pl.out + "/tree") else {}
                lost = [k for k, v in want.items() if here.get(k) != v and there.get(k) != v]; cut = [k for k, v in there.items() if want.get(k) != v and ".spyc-copy-" not in k]
                check(pl.x.ended() and not lost and not cut, f"M to another disk held at {point}, {how}, freed {after}", f"lost {lost[:4]} cut {cut[:4]}"); say("     ", len(here), "here,", len(there), "there,", len(want), "in all")
    # Something writes to the tree all the while.
    import threading
    for n in range(12):
        with Place() as pl:
            src = pl.p + "/tree"
            for k, b in BIG.items(): os.makedirs(os.path.dirname(f"{src}/{k}"), exist_ok=True); open(f"{src}/{k}", "wb").write(b[:20_000])
            made, stop = {}, threading.Event()
            def write():
                i = 0
                while not stop.is_set():
                    i += 1; d = f"in/d{i % 20}"
                    for k, b in ((f"{d}/new{i}", b"new %d" % i), (f"{d}/f{i % 20}", (b"edit %d" % i).ljust(20_000))):
                        try:
                            fd = os.open(f"{src}/{k}", os.O_WRONLY | os.O_TRUNC | (os.O_CREAT if "new" in k else 0)); os.write(fd, b); os.close(fd); made[k] = hashlib.md5(b).hexdigest()
                        except FileNotFoundError: pass
                    time.sleep(0.0005)
            pl.start(); pl.go("tree"); pl.keys("M" + pl.out); t = threading.Thread(target=write); t.start(); time.sleep(0.05); pl.x.w("\r"); pl.x.settle(1.0, 40); settled(pl.out, 1); stop.set(); t.join()
            here, there = tree(src) if os.path.exists(src) else {}, tree(pl.out + "/tree") if os.path.exists(pl.out + "/tree") else {}
            lost = [k for k, v in made.items() if here.get(k) != v and there.get(k) != v]
            check(not lost, f"M to another disk with a program writing there, {n}", f"{len(lost)} of {len(made)} lost, as {lost[:3]}"); say("     ", len(here), "here,", len(there), "there |", pl.last()[:150])

def odd():
    """Sizes above 4 GB, holes, what isn't a file, what can't be read, and attributes."""
    for what in ("holes", "fifo", "socket", "unreadable", "5 GB"):
        with Place(out_on="/tmp") as pl:
            src = pl.p + "/tree"; os.makedirs(src + "/s"); open(src + "/s/keep", "w").write("keep")
            if what == "holes":
                with open(src + "/sparse", "wb") as f: f.seek(80_000_000); f.write(b"end")
            if what == "5 GB":
                if os.statvfs("/tmp").f_bavail * os.statvfs("/tmp").f_frsize < 6 << 30: say("no room for 5 GB"); continue
                with open(src + "/large", "wb") as f: f.seek(5 << 30); f.write(b"end")
            if what == "fifo": os.mkfifo(src + "/fifo")
            if what == "socket":
                import socket; k = socket.socket(socket.AF_UNIX); k.bind(src + "/sock")
            if what == "unreadable": open(src + "/no", "w").write("no"); os.chmod(src + "/no", 0)
            size = {f: os.path.getsize(f"{src}/{f}") for f in ("sparse", "large") if os.path.exists(f"{src}/{f}")}
            pl.start(); pl.go("tree"); pl.keys("M" + pl.out + "\r"); t0 = time.monotonic()
            while time.monotonic() - t0 < (150 if what == "5 GB" else 12) and os.path.exists(src): time.sleep(0.1)
            said = pl.last(); gone = not os.path.exists(src)
            if size: check(gone and all(os.path.getsize(f"{pl.out}/tree/{f}") == n and open(f"{pl.out}/tree/{f}", "rb").read()[-3:] == b"end" for f, n in size.items()), f"M with {what}", said)
            else: check(not gone and os.path.exists(src + "/s/keep"), f"M with a {what}: the source stays", said)
            say("     ", said)
            if what == "fifo":
                # The copy waits for what opens the FIFO: a quit asks.
                pl.x.w(":q\r"); time.sleep(1)
                if not pl.x.ended(): say("      :q asks:", pl.last()[:120]); pl.x.w("y"); pl.x.wait_end(10)
                check(pl.x.ended() and os.path.exists(src + "/s/keep"), "a quit after it, once answered, ends spyc", pl.last())
    with Place() as pl:
        src = pl.p + "/tree"; os.makedirs(src + "/closed"); open(src + "/closed/f", "w").write("x"); os.chmod(src + "/closed", 0o700); os.chmod(src + "/closed/f", 0o640); os.utime(src + "/closed/f", (10**9, 10**9))
        try: os.setxattr(src + "/closed/f", "user.mine", b"1"); had = True
        except OSError as e: had = False; say("no attributes on this disk:", e)
        pl.start(); pl.go("tree"); pl.keys("M" + pl.out + "\r"); t0 = time.monotonic()
        while os.path.exists(src) and time.monotonic() - t0 < 10: time.sleep(0.1)
        f = pl.out + "/tree/closed/f"; st = os.stat(f)
        say("ATTRIBUTES after M to another disk: file mode %o, folder mode %o (was 700), time kept %s, attributes %s" % (st.st_mode & 0o777, os.stat(pl.out + "/tree/closed").st_mode & 0o777, int(st.st_mtime) == 10**9, os.listxattr(f) if had else "-"))

def graves():
    """R on what holds spyc's graveyard."""
    with Place() as pl:
        local = pl.p + "/local"; os.makedirs(local + "/state", 0o700); open(local + "/mine", "w").write("mine"); pl.env["XDG_STATE_HOME"] = local + "/state"; pl.start(); pl.go("local"); pl.keys("R"); pl.x.settle(0.6, 5); pl.keys("y"); pl.x.settle(1, 8); time.sleep(0.5); said = pl.last()
        check(os.path.exists(local + "/mine"), "R on a folder that holds spyc's own graveyard keeps it, or can be undone", said)
        if not os.path.exists(local + "/mine"): pl.keys(":undo\r"); pl.x.settle(1, 5); say("      :undo says", pl.last(), "| there:", os.path.exists(local + "/mine"))
        else: say("     ", said)
        pl.quit(); yard = local + "/state/spyc/graveyard"
        open(local + "/victim", "w").write("victim"); pl.start(cwd=local); pl.go("victim"); pl.keys("R"); pl.x.settle(0.6, 5); pl.keys("y"); pl.x.settle(1, 6); had = sorted(os.listdir(yard)); say("      in the graveyard:", had); pl.quit()
        pl.start(cwd=local + "/state/spyc"); pl.go("graveyard"); pl.keys("R"); pl.x.settle(0.6, 5); pl.keys("y"); pl.x.settle(1, 6); said = pl.last()
        check(had and os.path.isdir(yard) and set(had) <= set(os.listdir(yard)), "R on the graveyard itself keeps what is in it", said); say("     ", said)

def damaged():
    """:archive write on a tar with a damaged header in the middle."""
    with Place() as pl:
        a = pl.p + "/pkg.tar"; make(a); raw = bytearray(open(a, "rb").read()); at = raw.index(b"in/two words"); raw[at + 148:at + 156] = b"notasum\0"; open(a, "wb").write(raw)
        pl.start(); pl.go("pkg"); pl.keys("\r"); pl.x.settle(0.6, 5); say("      on opening:", pl.last()); pl.go("in"); pl.keys("\r"); pl.x.settle(0.4, 4); pl.go("a.txt"); pl.keys("R"); pl.x.settle(0.4, 3); pl.keys("y"); pl.x.settle(0.4, 3); say("      R:", pl.last()); pl.keys("\x1b:archive write\r"); pl.x.settle(1.2, 8); say("      write:", pl.last())
        check(b"no" in open(a, "rb").read() and b"inside.txt" in open(a, "rb").read(), "a damaged tar written back keeps what is past the damage", pl.last())

def mounts():
    """Run under `unshare -rm`: the same folder by two mounts, a full small disk, and one that ignores case."""
    def mount(*a): return subprocess.run(["mount", *a], capture_output=True, text=True)
    with Place() as pl:
        a, b = pl.p, pl.tops["/tmp"] + "/bind"; os.mkdir(b); r = mount("--bind", a, b); assert r.returncode == 0, r.stderr
        try:
            src = a + "/tree"
            def plant():
                shutil.rmtree(src, ignore_errors=True); os.makedirs(src + "/sub")
                for f in ("f", "sub/g"): open(f"{src}/{f}", "w").write(f)
            for key, dest, good in (("c", b, False), ("M", b, False), ("c", b + "/tree/sub", False), ("M", b + "/tree/sub", False), ("c", b + "/beside", True), ("M", b + "/beside", True)):
                plant(); shutil.rmtree(a + "/beside", ignore_errors=True)
                if good: os.mkdir(a + "/beside")
                was = tree(src); pl.start(); pl.go("tree"); pl.keys(key + dest + "\r"); pl.x.settle(0.6, 6); said = pl.last(); pl.quit()
                now = tree(src) if os.path.exists(src) else {}; there = tree(a + "/beside/tree") if good and os.path.exists(a + "/beside/tree") else {}
                check((there == was and (now == was or key == "M")) if good else now == was, f"{key} by a bind mount to {dest[len(b):] or 'its own folder'}", f"{said} here {now} there {there}"); say("     ", said)
        finally: subprocess.run(["umount", b])
    # A disk that is full in the middle of a move there.
    with Place() as pl:
        m = pl.tops["/tmp"] + "/small"; os.mkdir(m); r = mount("-t", "tmpfs", "-o", "size=3m", "x", m); assert r.returncode == 0, r.stderr
        try:
            src = pl.p + "/tree"
            for k, b in list(BIG.items())[:40]: os.makedirs(os.path.dirname(f"{src}/{k}"), exist_ok=True); open(f"{src}/{k}", "wb").write(b)
            was = tree(src); pl.start(); pl.go("tree"); pl.keys("M" + m + "\r"); pl.x.settle(1, 10); said = pl.last(); there = tree(m + "/tree")
            check(tree(src) == was and all(was.get(k) == v for k, v in there.items()), "M to a disk that fills up", said); say("     ", said); pl.quit()
        finally: subprocess.run(["umount", m])
    with Place() as pl:
        m = pl.tops["/tmp"] + "/fold"; os.mkdir(m); r = mount("-t", "tmpfs", "-o", "casefold", "x", m)
        if r.returncode: say("no disk here ignores case:", r.stderr.strip()); return
        try:
            d = m + "/d"; os.mkdir(d); r = subprocess.run(["chattr", "+F", d], capture_output=True, text=True); say("chattr", r.returncode, r.stderr)
            open(d + "/Name", "w").write("one"); same = os.path.exists(d + "/name"); say("ignores case:", same)
            for key in "Mc":
                two = f"{pl.p}/{key}"; to = f"{m}/{key}"; os.mkdir(two); os.mkdir(to); subprocess.run(["chattr", "+F", to])
                for f in ("Case", "case"): open(f"{two}/{f}", "w").write(f)
                pl.start(cwd=two); pl.x.w("\x14"); pl.x.settle(0.4, 3); pl.keys(key + to + "\r"); pl.x.settle(1, 6); said = pl.last(); pl.quit()
                held = [f"{f} {open(f'{at}/{f}').read()}" for at in (two, to) for f in sorted(os.listdir(at))]
                check({h.split()[1] for h in held} == {"Case", "case"} and "2 item" not in said, f"{key} of Case and case to a disk where they are one name", f"{said} {held}"); say("     ", said, held)
            both = {"in/Case": b"Case", "in/case": b"case", "in/z": b"z"}
            for where in ("goes", "is unpacked"):
                for kind in ("folder", "pkg.zip", "pkg.tar", "pkg.tar.gz"):
                    with Place() as on:
                        to = tempfile.mkdtemp(dir=m)
                        subprocess.run(["chattr", "+F", to])
                        if where == "is unpacked": on.env["XDG_STATE_HOME"] = to; to = on.out
                        if kind == "folder":
                            os.mkdir(on.p + "/in"); [open(f"{on.p}/{n}", "wb").write(b) for n, b in both.items()]; on.start()
                        else: make(f"{on.p}/{kind}", both); on.start(); on.go("pkg"); on.keys("\r"); on.x.settle(0.6, 8)
                        on.go("in"); on.keys("c" + to + "\r"); on.x.settle(1, 8); settled(to); said = on.last(); got = {f: open(f"{to}/in/{f}").read() for f in (os.listdir(to + "/in") if os.path.isdir(to + "/in") else [])}
                        check({"Case", "case"} <= set(got.values()) or "copied 1" not in said, f"c of a folder with Case and case, {kind}, where it {where} ignores case", f"{said} {got}"); say("     ", said, got)
            for key in "cM":
                pl.start(cwd=d); pl.go("Name"); pl.keys(key + d + "/name\r"); pl.x.settle(0.6, 5); said = pl.last(); pl.quit(); check(any(open(d + "/" + f).read() == "one" for f in os.listdir(d)), f"{key} of a file to its name in another case", said); say("     ", said, os.listdir(d))
        finally: subprocess.run(["umount", m])

for part in sys.argv[2:] or ["matrix", "full", "meanwhile", "ends", "moves", "odd", "graves", "damaged"]:
    say("##", part)
    try: globals()[part]()
    except Exception as e:
        import traceback; traceback.print_exc(); fails.append(part + ": " + repr(e))
say(f"## {len(fails)} faults"); [say("  ", f) for f in fails]
