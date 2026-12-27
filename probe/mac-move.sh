#!/bin/zsh
# mac-move.sh FOLDER [SPYC]: whether `c` and `M` between two disks keep everything, on macOS.
#
# Makes three small disk images in a new folder under FOLDER (APFS that ignores case, APFS that
# doesn't, FAT32), attaches them there, has the real spyc (SPYC, else the one on PATH) copy and
# move a tree between them and compares names, bytes, modes, times and extended attributes.
# No root. It detaches what it attached and removes only what it made. The last line is PASS
# or FAIL. FOLDER's path is best short: spyc's sockets are under it.
#
# What spyc is known not to carry, a folder's own mode, times and extended attributes and what
# FAT can't hold, is printed as "known" and fails nothing, unless STRICT=1.
emulate -R zsh
setopt no_unset pipe_fail

(( $# == 1 || $# == 2 )) || { print -u2 "usage: mac-move.sh FOLDER [SPYC]"; exit 2 }
command -v hdiutil > /dev/null || { print "hdiutil isn't here: this is for macOS"; print FAIL; exit 1 }
spyc=${2:-$(command -v spyc)}
[[ -n $spyc && -x $spyc ]] || { print "no spyc to run: $spyc"; print FAIL; exit 1 }
spyc=${spyc:A}
mkdir -p -- "$1" || { print FAIL; exit 1 }
here=$(mktemp -d "${1:A}/mm.XXXXXX") || { print FAIL; exit 1 }

typeset -a attached
verdict=FAIL
finish() {
  trap - EXIT INT TERM HUP
  local at stays=0
  for at in $attached; do
    hdiutil detach -quiet "$at" || { sleep 2; hdiutil detach -quiet "$at" } ||
      hdiutil detach -quiet -force "$at" || { print "still attached: $at"; stays=1 }
  done
  # Never into a disk that is still there.
  if (( stays )); then
    verdict=FAIL
    print "kept: $here"
  else
    chmod -R u+rwx "$here" 2> /dev/null
    rm -rf -- "$here"
  fi
  print $verdict
  [[ $verdict == PASS ]]
  exit $?
}
trap finish EXIT
trap 'exit 1' INT TERM HUP

disk() {
  local name=$1 fs=$2 size=$3
  hdiutil create -quiet -size $size -fs "$fs" -volname "mm$name" "$here/$name.dmg" ||
    { print "no image: $name"; return 1 }
  mkdir "$here/$name" || return 1
  hdiutil attach -quiet -nobrowse -mountpoint "$here/$name" "$here/$name.dmg" ||
    { print "not attached: $name"; return 1 }
  attached+=("$here/$name")
}
disk i APFS 60m || exit 1
disk s "Case-sensitive APFS" 60m || exit 1
disk f "MS-DOS FAT32" 60m || exit 1

print "spyc: $("$spyc" --version)"
cat > "$here/drive.py" <<'PY'
import fcntl, hashlib, os, pty, re, select, signal, struct, subprocess, sys, termios, time

HERE, SPYC = sys.argv[1], sys.argv[2]
STRICT = os.environ.get("STRICT") == "1"
ESC = bytes([27])
ANSWERS = [(ESC + b"[?u", ESC + b"[?0u"), (ESC + b"[16t", ESC + b"[6;16;8t"), (ESC + b"[c", ESC + b"[?62;22c"),
           (ESC + b"[5n", ESC + b"[0n"), (ESC + b"[6n", ESC + b"[1;1R")]
XATTR = "/usr/bin/xattr"
# The system puts these on by itself.
ITS_OWN = {"com.apple.provenance", "com.apple.lastuseddate#PS"}
OLD = 1_000_000_000_123_456_789
wrong = 0


def bad(said):
    global wrong
    wrong += 1
    print("WRONG", said, flush=True)


def spyc(cwd, keys, done, limit=90):
    """Run spyc in cwd, type keys, wait for done() and quit. What it drew, and whether done came."""
    # Short: a socket's path is at most 104 bytes.
    base = os.path.join(HERE, "h%d" % spyc.runs)
    spyc.runs += 1
    dirs = {name: os.path.join(base, name) for name in "hscrt"}
    os.mkdir(base, 0o700)
    for path in dirs.values():
        os.mkdir(path, 0o700)
    env = {"HOME": dirs["h"], "XDG_STATE_HOME": dirs["s"], "XDG_CONFIG_HOME": dirs["c"],
           "XDG_RUNTIME_DIR": dirs["r"], "TMPDIR": dirs["t"], "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
           "SHELL": "/bin/sh", "TERM": "xterm-256color", "LANG": "en_CA.UTF-8"}
    pid, fd = pty.fork()
    if pid == 0:
        try:
            os.chdir(cwd)
            os.execve(SPYC, [SPYC], env)
        finally:
            os._exit(127)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 200, 0, 0))
    seen = {"drawn": b"", "ended": False}

    def pump(seconds, until=None):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if select.select([fd], [], [], 0.05)[0]:
                try:
                    some = os.read(fd, 65536)
                except OSError:
                    some = b""
                if not some:
                    time.sleep(0.05)
                seen["drawn"] += some
                for asks, answer in ANSWERS:
                    for _ in range(some.count(asks)):
                        os.write(fd, answer)
            if until and until():
                return True
        return False

    def gone():
        if not seen["ended"]:
            seen["ended"] = os.waitpid(pid, os.WNOHANG)[0] == pid
        return seen["ended"]

    came = False
    try:
        # The first screen is drawn, and nothing more comes for a while.
        pump(20, lambda: b"tree" in seen["drawn"] or gone())
        pump(1.5)
        for key in keys:
            os.write(fd, key.encode())
            pump(0.03)
        came = pump(limit, lambda: done() or gone()) and not gone()
        pump(1)
        os.write(fd, ESC)
        pump(0.5)
        os.write(fd, b":q\r")
        if not pump(10, gone):
            os.write(fd, b"y")
            pump(5, gone)
    except OSError as e:
        bad("spyc went away: %s" % e)
    if not gone():
        # Ours, not waited for yet, so its number is still its own.
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        bad("spyc didn't quit")
    os.close(fd)
    return re.sub(ESC + rb"\[[0-9;?]*[A-Za-z]", b" ", seen["drawn"]), came


spyc.runs = 0


def xattrs(path):
    def said(*args):
        return subprocess.run([XATTR, "-s", *args, path], capture_output=True, text=True).stdout
    names = [name for name in said().splitlines() if name not in ITS_OWN]
    return {name: "".join(said("-p", "-x", name).split()) for name in names}


def snapshot(root):
    """Everything in root by its path: kind, what it holds, mode, time, attributes, flags."""
    all_of_it = {}
    for folder, folders, files in os.walk(root):
        for name in [""] * (folder == root) + folders + files:
            # Where a disk without them keeps a file's attributes.
            if name.startswith("._"):
                continue
            path = os.path.join(folder, name) if name else root
            there = os.lstat(path)
            if os.path.islink(path):
                kind, holds = "link", os.readlink(path)
            elif os.path.isdir(path):
                kind, holds = "folder", ""
            else:
                with open(path, "rb") as f:
                    kind, holds = "file", hashlib.sha256(f.read()).hexdigest()
            all_of_it[os.path.relpath(path, root)] = {
                "kind": kind, "holds": holds, "mode": oct(there.st_mode & 0o7777), "time": there.st_mtime_ns,
                "xattrs": xattrs(path), "flags": getattr(there, "st_flags", 0) & 0xFF9F}
    return all_of_it


def compare(how, was, now, fat):
    if sorted(was) != sorted(now):
        bad("%s: names: missing %s, new %s" % (how, sorted(set(was) - set(now)), sorted(set(now) - set(was))))
    known = {}
    for at in sorted(set(was) & set(now)):
        for what in ("kind", "holds", "mode", "time", "xattrs", "flags"):
            one, other = was[at][what], now[at][what]
            # FAT has two-second times.
            if one == other or (what == "time" and fat and abs(one - other) <= 2_000_000_000):
                continue
            carried = what in ("kind", "holds") or (was[at]["kind"] == "file" and not fat)
            if carried or STRICT:
                bad("%s: %s of %s: %s, now %s" % (how, what, at, one, other))
            else:
                known.setdefault("%s of a %s" % (what, was[at]["kind"]), []).append(at)
    for what, at in known.items():
        print("known: %s: %s isn't carried: %s" % (how, what, ", ".join(at)), flush=True)


def plant(root, links):
    """The tree, with what a move could lose."""
    os.makedirs(os.path.join(root, "sub/deep/empty"))
    os.mkdir(os.path.join(root, "closed"))
    for at, holds in [("a.txt", b"a\n"), ("no text 1", b""), ("no text 2", b""), ("sub/no text", b""),
                      ("run.sh", b"#!/bin/sh\n"), ("private", b"secret"), ("readonly", b"r"),
                      ("sub/big", os.urandom(6_000_000)), ("sub/deep/caf" + chr(233), b"nfc"), ("closed/in", b"in")]:
        with open(os.path.join(root, at), "wb") as f:
            f.write(holds)
    if links:
        os.symlink("a.txt", os.path.join(root, "link"))
        os.symlink("nowhere at all", os.path.join(root, "dangling"))
        os.symlink("sub", os.path.join(root, "to-folder"))
        os.link(os.path.join(root, "a.txt"), os.path.join(root, "twin"))
    for at in ("a.txt", "sub"):
        subprocess.run([XATTR, "-w", "org.spyc.probe", "kept", os.path.join(root, at)], check=True)
    for at, mode in [("run.sh", 0o755), ("private", 0o600), ("readonly", 0o444), ("closed", 0o700)]:
        os.chmod(os.path.join(root, at), mode)
    for folder, folders, files in os.walk(root, topdown=False):
        for name in folders + files:
            path = os.path.join(folder, name)
            if not os.path.islink(path):
                os.utime(path, ns=(OLD, OLD))
    os.utime(root, ns=(OLD, OLD))


def settled(at):
    """Whether what is at `at` has stopped changing and spyc has no folder of its own there."""
    seen = {"was": None, "since": 0.0}

    def look():
        if not os.path.exists(at):
            return False
        now, spycs = [], False
        for folder, folders, files in os.walk(os.path.dirname(at)):
            spycs |= any(name.startswith(".spyc-copy-") for name in folders)
            now += [os.path.join(folder, name) for name in folders + files]
        if now != seen["was"] or spycs:
            seen["was"], seen["since"] = now, time.monotonic()
            return False
        return time.monotonic() - seen["since"] > 2
    return look


def step(key, source, dest, fat):
    """`key` on source, the only thing in its folder, to the folder dest."""
    how = "%s %s to %s" % (key, os.path.relpath(source, HERE), os.path.relpath(dest, HERE))
    os.makedirs(dest)
    was, end = snapshot(source), os.path.join(dest, os.path.basename(source))
    done = (lambda: not os.path.exists(source)) if key == "M" else settled(end)
    drawn, came = spyc(os.path.dirname(source), [key, *dest, "\r"], done)
    if not came:
        bad("%s: it didn't end; the last it drew: %r" % (how, drawn[-900:]))
    if os.path.exists(end):
        compare(how, was, snapshot(end), fat)
    else:
        bad("%s: nothing is there" % how)
    if key == "c" and snapshot(source) != was:
        bad("%s: the source changed" % how)
    left = [name for _, folders, _ in os.walk(dest) for name in folders if name.startswith(".spyc-copy-")]
    if left:
        bad("%s: left %s" % (how, left))
    print("done:", how, flush=True)
    return end


def there_and_back(key, one, other, fat):
    first = os.path.join(HERE, one, "%s%s1" % (key, other), "tree")
    os.makedirs(os.path.dirname(first))
    plant(first, links=not fat)
    far = step(key, first, os.path.join(HERE, other, "%s%s2" % (key, one)), fat)
    if os.path.exists(far):
        step(key, far, os.path.join(HERE, one, "%s%s3" % (key, other)), fat)


def two_that_are_one():
    """`Case` and `case` go to a disk where they are one name: neither may be lost."""
    folder = os.path.join(HERE, "s", "clash")
    source, dest = os.path.join(folder, "tree"), os.path.join(HERE, "i", "clash")
    os.makedirs(source)
    os.makedirs(dest)
    for name in ("Case", "case"):
        with open(os.path.join(source, name), "w") as f:
            f.write("this is " + name)
    spyc(folder, ["M", *dest, "\r"], settled(os.path.join(dest, "tree")))
    held = set()
    for top in (source, os.path.join(dest, "tree")):
        for name in os.listdir(top) if os.path.isdir(top) else []:
            with open(os.path.join(top, name)) as f:
                held.add(f.read())
    if held != {"this is Case", "this is case"}:
        bad("M of Case and case to a disk that ignores case: left with %s" % sorted(held))
    print("done: M of two names that are one there", flush=True)


for key in ("c", "M"):
    there_and_back(key, "i", "s", fat=False)
    there_and_back(key, "i", "f", fat=True)
two_that_are_one()
print("%d wrong" % wrong, flush=True)
sys.exit(1 if wrong else 0)
PY
/usr/bin/python3 "$here/drive.py" "$here" "$spyc" && verdict=PASS
exit
