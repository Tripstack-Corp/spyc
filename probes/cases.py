"""The checker's cases, each on a real spyc (`drive.py`).

    python3 cases.py BIN [CASE...]
"""

import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from drive import Spyc  # noqa: E402

HELD = "[input held]"
SLOW = "sleep {}\n"
# Asks something in its startup files, as an updater does.
ASKS = "print -n 'Update now? [y/N] '\nread -k 1 a\nprint \"\\nanswer=$a\" | tee -a answer\n"
# An agent's own first question, then its input, noted a read a line.
AGENT = """#!/usr/bin/python3 -I
import os, sys, termios, time, tty
time.sleep(0.8)
tty.setraw(0)
sys.stdout.write("\\x1b[?2004h\\x1b[>1uDo you trust this folder? Enter: yes, Esc: no\\r\\n")
sys.stdout.flush()
with open("agent-read", "w") as out:
    while True:
        got = os.read(0, 4096)
        if not got:
            break
        out.write(repr(got) + "\\n")
        out.flush()
"""


def read(s, name):
    try:
        with open(s.path(name)) as f:
            return f.read()
    except FileNotFoundError:
        return None


def run(name, bin_dir, body, **how):
    print(f"== {name}")
    s = Spyc(bin_dir, name.replace(" ", "-"), **how)
    try:
        s.ready()
        body(s)
    finally:
        s.end()


def held_for(s, secs=15):
    """How long the tab goes on saying that it holds input, from now."""
    start = time.monotonic()
    seen = False
    while time.monotonic() - start < secs:
        s.pump(0.02)
        if s.sees(HELD):
            seen = True
        elif seen or time.monotonic() - start > 2:
            break
    return (seen, round(time.monotonic() - start, 2))


def first_command(s):
    """A tab opened and typed into at once: when its command has run."""
    s.open()
    t = time.monotonic()
    s.keys("touch one\r")
    took = s.until(lambda: s.there("one"), "the command to run")
    print(f"  ran after {took and round(took, 2)} s; since opened {round(time.monotonic() - t, 2)}")
    print(s.bottom(12))


def in_steps(s):
    """A key every 60 ms from the moment the tab is opened."""
    s.open()
    for c in "echo abcdefghijklmnopqrstuvwxyz0123456789 > steps":
        s.keys(c)
        s.pump(0.06)
    s.keys("\r")
    took = s.until(lambda: s.there("steps"), "the command to run")
    print(f"  ran {took and round(took, 2)} s after its Enter: {read(s, 'steps')!r}")
    print(s.bottom(8))


def paste_lines(s):
    s.open()
    s.keys("\x1b[200~touch p1\ntouch p2\x1b[201~")
    print("  held:", held_for(s))
    s.pump(1.0)
    print("  ran by themselves:", [f for f in ("p1", "p2") if s.there(f)])
    s.keys("\r")
    s.pump(1.5)
    print("  after Enter:", [f for f in ("p1", "p2") if s.there(f)])
    print(s.bottom(10))


def key_then_paste(s):
    """One key typed early, then lines pasted 1.5 s after the tab opened."""
    s.open()
    s.keys(" ")
    s.pump(1.5)
    s.keys("\x1b[200~touch p1\ntouch p2\x1b[201~")
    print("  held:", held_for(s))
    s.pump(4.0)
    print("  ran by themselves:", [f for f in ("p1", "p2") if s.there(f)])
    print(s.bottom(10))


def shifted(s):
    """Shift+Backspace, as somebody fixing a capital does, amid a command."""
    s.open()
    s.keys("touch X\x1b[127;2ux\r")
    print("  held:", held_for(s))
    took = s.until(lambda: s.there("x"), "the command to run", 5)
    print("  ran:", took is not None, os.listdir(s.work))
    print(s.bottom(10))


def long_line(s):
    """One line of 3000 bytes pasted, then Enter."""
    s.open()
    s.keys("\x1b[200~echo " + "x" * 3000 + " > long\x1b[201~\r")
    took = s.until(lambda: s.there("long") and read(s, "long"), "the command to run", 8)
    got = read(s, "long") or ""
    print(f"  ran: {took is not None}, wrote {len(got)} bytes")
    print(s.bottom(10))


def question(s):
    """`ls` and Enter typed at a shell whose startup files ask something."""
    s.open()
    s.keys("yes_i_typed\r")
    s.pump(5.0)
    print("  the question had:", repr(read(s, "answer")))
    print(s.bottom(10))


def agent(s):
    s.open("./claude")
    s.keys("fix it\r")
    s.until(lambda: read(s, "agent-read"), "the agent to read", 14)
    s.pump(1.0)
    print("  the agent read, a line a read:\n   ", (read(s, "agent-read") or "").replace("\n", "\n    "))
    print(s.bottom(8))


def interrupt(s):
    """`^c` typed early at a slow shell, then a command."""
    s.open()
    s.keys("wrong\x03touch after\r")
    took = s.until(lambda: s.there("after"), "the command to run", 8)
    s.pump(0.5)
    print("  ran:", took is not None, "; the startup file finished:", s.there("rc-done"))
    print(s.bottom(10))


def leaves(s):
    """`^d` soon after a tab was opened and typed into."""
    for wait in (0.3, 0.8, 1.3, 2.0, 3.0):
        s.open()
        s.keys("true\r")
        s.pump(wait)
        s.keys("\x01k\x04")
        s.pump(0.4)
        text = s.text()
        asks = "hasn't read all" in text or "may lose" in text
        print(f"  ^d {wait} s after: asks about input {asks}")
        print(s.bottom(4))
        s.keys("\x1b")
        s.pump(1.0)
        if os.waitpid(s.pid, os.WNOHANG)[0]:
            print("  spyc left; its last words:", s.data[-300:])
            s.start(["-r"])
            s.ready()


BASH = "/bin/bash"
CASES = {
    "zsh": (first_command, {}),
    "zsh-steps": (in_steps, {}),
    "zsh-slow-1.5": (first_command, {"rc": SLOW.format(1.5)}),
    "zsh-slow-3": (first_command, {"rc": SLOW.format(3)}),
    "zsh-slow-3-steps": (in_steps, {"rc": SLOW.format(3)}),
    "zsh-paste": (paste_lines, {}),
    "zsh-slow-3-paste": (paste_lines, {"rc": SLOW.format(3)}),
    "zsh-slow-3-key-paste": (key_then_paste, {"rc": SLOW.format(3)}),
    "zsh-shift-backspace": (shifted, {}),
    "zsh-long-line": (long_line, {}),
    "zsh-slow-3-long-line": (long_line, {"rc": SLOW.format(3)}),
    "zsh-asks": (question, {"rc": ASKS}),
    "zsh-interrupt": (interrupt, {"rc": SLOW.format(3) + "touch rc-done\n"}),
    "zsh-leaves": (leaves, {}),
    "bash": (first_command, {"shell": BASH}),
    "bash-steps": (in_steps, {"shell": BASH}),
    "bash-paste": (paste_lines, {"shell": BASH}),
    "bash-key-paste": (key_then_paste, {"shell": BASH}),
    "bash-shift-backspace": (shifted, {"shell": BASH}),
    "bash-long-line": (long_line, {"shell": BASH}),
    "bash-slow-3": (first_command, {"shell": BASH, "rc": SLOW.format(3)}),
    "agent": (agent, {"more": {"claude": AGENT}}),
}

if __name__ == "__main__":
    for case in sys.argv[2:] or CASES:
        body, how = CASES[case]
        run(case, sys.argv[1], body, **how)
