"""Drives a real spyc on a terminal of its own, for the checker of held keys.

    python3 drive.py BIN CASE...

BIN is a directory with `spyc` and `spyc-jar`. Every directory a case uses is
its own, under /private/tmp/q31-x-check-held-keys. Each spyc is ended by its
own pid, and each jar ends with its program once the lifeline a case holds goes.
"""

import fcntl
import os
import pty
import re
import select
import shutil
import signal
import socket
import struct

import termios
import time

ROOT = "/private/tmp/q31-x-check-held-keys"
ROWS, COLS = 40, 130
ANSWERS = [
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[0c", b"\x1b[?62;22c"),
]


def screen(data):
    """What a terminal sent `data` shows, for the sequences spyc draws with."""
    text = data.decode("utf-8", "replace")
    cells = [[" "] * COLS for _ in range(ROWS)]
    r = c = i = 0
    while i < len(text):
        ch = text[i]
        i += 1
        if ch == "\x1b":
            if i >= len(text):
                break
            k = text[i]
            i += 1
            if k == "[":
                m = re.compile(r"([^@-~]*)([@-~])").match(text, i)
                if not m:
                    break
                i = m.end()
                nums = [int(n) if n.isdigit() else 0 for n in m[1].split(";")] + [0]
                if m[2] == "H":
                    r, c = max(nums[0], 1) - 1, max(nums[1], 1) - 1
                elif m[2] == "G":
                    c = max(nums[0], 1) - 1
                elif m[2] == "d":
                    r = max(nums[0], 1) - 1
                elif m[2] == "C":
                    c += max(nums[0], 1)
                elif m[2] == "K" and r < ROWS:
                    for x in range(min(c, COLS), COLS):
                        cells[r][x] = " "
                elif m[2] == "J" or (m[2] == "h" and m[1] == "?1049"):
                    cells = [[" "] * COLS for _ in range(ROWS)]
            elif k in "]_P":
                m = re.compile(r"\x07|\x1b\\").search(text, i)
                if not m:
                    break
                i = m.end()
        elif ch == "\r":
            c = 0
        elif ch == "\n":
            r += 1
        elif ch >= " ":
            if r < ROWS and c < COLS:
                cells[r][c] = ch
            c += 1
    return "\n".join("".join(row).rstrip() for row in cells)


class Spyc:
    def __init__(self, bin_dir, name, shell="/bin/zsh", rc="", more=None):
        self.root = os.path.join(ROOT, name)
        shutil.rmtree(self.root, ignore_errors=True)
        for d in ["h", "h/.config", "s", "r", "t", "cl", "w"]:
            os.makedirs(os.path.join(self.root, d), mode=0o700)
        self.work = os.path.join(self.root, "w")
        for f in [".zshrc", ".bashrc"]:
            with open(os.path.join(self.root, "h", f), "w") as out:
                out.write("PS1='READY> '\n" + rc)
        for f, body in (more or {}).items():
            path = os.path.join(self.work, f)
            with open(path, "w") as out:
                out.write(body)
            os.chmod(path, 0o755)
        self.env = {
            "HOME": f"{self.root}/h",
            "XDG_STATE_HOME": f"{self.root}/s",
            "XDG_CONFIG_HOME": f"{self.root}/h/.config",
            "XDG_RUNTIME_DIR": f"{self.root}/r",
            "TMPDIR": f"{self.root}/t",
            "CLAUDE_CONFIG_DIR": f"{self.root}/cl",
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "SHELL": shell,
            "TERM": "xterm-256color",
            "LANG": "en_CA.UTF-8",
        }
        fifo = f"{self.root}/t/spyc-test-lifeline-{os.getpid()}"
        os.mkfifo(fifo)
        self.lifeline = os.open(fifo, os.O_RDWR)
        self.env["SPYC_JAR_TEST_LIFELINE"] = fifo
        self.bin = os.path.join(bin_dir, "spyc")
        self.data = b""
        self.start([])

    def start(self, args):
        self.answered = 0
        self.data = b""
        pid, fd = pty.fork()
        if pid == 0:
            os.chdir(self.work)
            os.execve(self.bin, [self.bin, *args], self.env)
        self.pid, self.fd = pid, fd
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))

    def pump(self, secs):
        end = time.monotonic() + secs
        while True:
            left = end - time.monotonic()
            if left <= 0:
                return
            if not select.select([self.fd], [], [], min(left, 0.02))[0]:
                continue
            try:
                got = os.read(self.fd, 65536)
            except OSError:
                time.sleep(0.02)
                continue
            self.data += got
            for ask, answer in ANSWERS:
                for _ in range(got.count(ask)):
                    os.write(self.fd, answer)

    def until(self, done, what, secs=25):
        start = time.monotonic()
        while not done():
            if time.monotonic() - start > secs:
                print(f"  NOT SEEN in {secs} s: {what}")
                return None
            self.pump(0.02)
        return time.monotonic() - start

    def text(self):
        return screen(self.data)

    def sees(self, what):
        return what in self.text()

    def keys(self, data):
        if isinstance(data, str):
            data = data.encode()
        while data:
            data = data[os.write(self.fd, data[:512]) :]
            if data:
                self.pump(0.005)

    def path(self, name):
        return os.path.join(self.work, name)

    def there(self, name):
        return os.path.exists(self.path(name))

    def ready(self):
        self.until(lambda: self.data.count(b"\x1b[?2026l") > 0 or len(self.data) > 2000, "spyc's screen")
        self.pump(1.0)

    def open(self, command=""):
        """`^a c`, the command given: a tab, typed at from here on."""
        self.keys("\x01c")
        self.pump(0.3)
        self.keys("\x15" + command + "\r")

    def bottom(self, lines=22):
        shown = self.text().split("\n")[-lines:]
        return "\n".join("    | " + line for line in shown if line.strip())

    def end(self):
        """End spyc, this one's child, and let go of what its jars live by."""
        try:
            os.kill(self.pid, signal.SIGKILL)
            os.waitpid(self.pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
        os.close(self.fd)
        os.close(self.lifeline)
        jars = f"{self.root}/r/spyc/jars"
        for _ in range(100):
            left = [f for f in os.listdir(jars) if self.answers(f"{jars}/{f}")]
            if not left:
                return
            time.sleep(0.05)
        print("  STILL RUNS:", left)

    @staticmethod
    def answers(path):
        if not path.endswith(".sock"):
            return False
        with socket.socket(socket.AF_UNIX) as s:
            try:
                s.connect(path)
            except OSError:
                return False
        return True
