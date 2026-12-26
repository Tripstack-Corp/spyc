# The jar: lifetime

Part of [the jar's overview](../../JAR_PROTOCOL.md): what a jar keeps and
where, what it does with no owner, how spyc outlives its terminal, how a
terminal, a tab or a project leaves one spyc for another and what keeps an
idle connection open.

## Where the jar keeps its state

In its own memory, and nowhere else unless a pane asked for `spill`.

- **Disk can't outlive what it describes.** If the jar dies, the PTY closes and
  the program gets `SIGHUP`, so there is no live screen left to restore. A
  reboot kills the program too, and that case belongs to `spyc -r` and the
  agent's own resume.
- **An agent's durable record is already on disk, and it isn't the screen.**
  Claude's transcript, Codex's rollout and agy's session files are what `^a v`
  reads. The terminal is the disposable view of them.
- **Agent output carries secrets.** Keys, tokens and `.env` contents scroll
  past. Memory behind a `0700` directory exposes far less than a file left
  behind.

The sizes are bounded: at spyc's full 10,000-row scrollback, a pane's two
snapshots come to about 1.4 MB for plain text, 4.5 MB for a coloured shell
and 6.4 MB for an inline agent, and
while an owner is connected the ring only holds what the owner hasn't
acknowledged yet (R11).

## When the ring fills with no owner

With an owner connected, the ring never overflows: the owner's acknowledgements
pace the program (R11). The modes below apply only while no owner is
connected, which with decision B means after a crash, until a new spyc
arrives. A jar's mode follows its start: one that keeps its exit until read,
a `!` capture's, gets `block`, and any other `drop` (R12b). `spill` is later.

| Mode | When the ring is full | When an owner returns | For |
|---|---|---|---|
| **`drop`** (the default) | The program runs on at full speed. The jar discards the oldest events and marks the gap. | spyc starts from the newest snapshot under the gap, applies the bytes after it, and makes the program repaint by changing the PTY's size by a row and, 100 ms after the jar's `resized` frame says the PTY took it, back (R12c; sent back to back, a program can read the two as one unchanged size). The repaint redraws the screen; the modes come back from the snapshot. A `SIGWINCH` with no size change repaints nothing: neither Claude Code nor spyc redrew on one (stage 0b). A full-screen program such as Claude Code redraws itself on a real change. | Agents, and anything whose durable record isn't the screen. |
| **`block`** | The jar stops reading the PTY; the program waits on its next write. Nothing is lost. | Everything replays; no redraw needed. | Panes where every byte matters more than progress while you're away. |
| **`spill`** | The ring overflows into a file in the jar's `0700` directory, removed when the jar ends. | Everything replays from the ring and the file. | A log you want in full, knowing the file holds whatever the program printed. |

The jar never pauses a program by itself. It can't tell a program is "about to"
fill the ring without understanding its output, and `SIGSTOP` would freeze an
agent's API stream along with its output. `block` gets the same effect from
terminal flow control, and only when the pane asked for it.

Because a spyc stays the owner through a detach, the ring needs to cover a
crash window, seconds to minutes, not hours.

## Tasks and captures

`PtyHost` backs three things today: pane tabs, background tasks, and `!`
captures (`spawn_capture`), and `demote_pane_to_task` moves a pane's host into
a task. The proposal is that all three run in jars, so there is one way to
host a program:

- **A pane** gets `drop` and lingers until an owner returns. So that one no
  spyc takes back doesn't run on unseen, a spyc's start notes the live jars
  with no owner, by label and project (built before the freeze).
- **A task** keeps the jar it had as a pane when demoted; the owner rewrites its
  key/value entry from pane to task. Its mode and linger stay as they were.
- **A capture** lives until its output is read, then ends (decided by the
  owner, 2026-11-16, replacing a minute's linger). With its owner there, the
  jar ends once spyc has acknowledged its last byte and its exit (`ack`,
  `ack_exit`). With none, it keeps its output until a spyc reads it: a
  restored session reopens an unread capture, and a spyc's start offers to
  restore or discard any that nothing comes back for. Its output is the
  point, so it gets `block` (R12b): with no spyc there, a capture that fills
  its ring waits to print more until one comes back. Sent to the background
  with `^Z`, it keeps `block`, as it keeps its exit linger.
- **spyc's outer jar** lingers until a terminal attaches again.

Decided by the owner after stage 4. Lingering matters only after a crash (or
a detach, for the outer jar), since quitting closes a spyc's jars. A pane that
waits for an owner however long can be forgotten, so a spyc that starts and
finds jars no spyc owns says how many, and offers to restore or discard them;
`spyc --jars` lists them.

## How spyc outlives its terminal

Decision B says spyc outlives its terminal; it leaves open how. Stage 2b of the
spike compares two shapes on the same harness and recommends one.

**Shape 1: a headless handover.** Detaching hands ownership of every pane jar
to a spyc started with no terminal, and attaching hands it back: the
same path as an upgrade. It needs a way for `App::run` to run without raw mode,
an input thread or drawing, and every attach rebuilds the Model from the
manifest, so anything the manifest doesn't carry resets daily.

**Shape 2: spyc in its own jar.** spyc's TUI runs as the program of an outer
jar. Detaching and attaching are a client disconnecting and reconnecting, as
with tmux or dtach. The Model never moves, MCP connections never drop, and an
SSH connection that dies kills only its relay. Panes are jars, and spyc is a
jar of jars. **Decided after stage 2b: this shape, entered lazily.** A bare
launch stays a plain spyc in its terminal; the first detach hands spyc over,
once, to a spyc running in an outer jar, through the manifest and the
pane-jar adoption stage 2 proved (`docs/archive/PANE_JAR_SPIKE.md` → "Stage 2b: how spyc
outlives its terminal" has the measurements).

What shape 2 has to get right:

1. **Upgrades still hand over the Model.** An outer jar ends when its program
   does, so spyc upgrades by `exec`ing its new binary inside its own jar: same
   PID, same PTY, the attached client untouched. The Model is rebuilt from the
   manifest and spyc reconnects to its pane jars. The manifest audit still
   matters, once per upgrade rather than once per attach.
2. **Telling spyc it was attached needs an explicit event.** dtach's `-r`
   redraw methods (`none`, `ctrl_l`, `winch`) looked like the minimum, but
   stage 0b measured otherwise: reattached at the same size, spyc redrew
   nothing on `SIGWINCH`, and at any size it set none of its modes again and
   sent no queries. Only a new terminal needs probing, and only spyc knows
   what to set, so the attach event tells spyc to set its modes, probe the
   terminal and repaint in full.
3. **spyc's own terminal queries while nobody is attached.** Nothing answers
   them. spyc has history here: a cursor-position query over SSH crashed it,
   which is why it never calls ratatui's `Terminal::clear()`. Shape 2 needs an
   audit that spyc never blocks waiting on a terminal's reply, and that no
   query's reader outlives its timeout. Stage 2b found one that does: the
   image-protocol probe at launch gives up after its timeout, but its thread
   stays blocked on standard input and takes the first keys a later terminal
   sends. Probes belong to the attach (point 2), each with a reader that ends
   when its probe does.
4. **The real terminal is restored on detach.** The attach client can't parse,
   so it can't know which modes spyc set. On detach it sends a fixed reset:
   leave the alternate screen, end mouse reporting and bracketed paste, pop the
   kitty keyboard flags (a stack spyc has leaked before, #696 and #710). spyc
   writes its own reset first and then sends `detach`, and the jar ends the
   client only once everything spyc printed before asking has gone out to it,
   however slowly the client reads. On
   attach spyc sets its modes again, on a terminal that may be a different
   emulator, with a different colour depth, image protocol and keyboard
   protocol.
5. **The outer jar's token matters more than any pane's.** Attaching means
   control of spyc, and through it every shell and agent, so `spyc attach`
   presents the token, and a reader of the outer jar sees every pane.
6. **Two relays per keystroke.** Each local hop should cost microseconds, but
   latency is measured end to end through both.

What shape 2 asks of the protocol, as stage 2b built it:

- **An owner with no engine,** which stores no snapshot and relies on its
  program repainting on attach. The attach client is one, and spyc repainted
  every time.
- **Raw input from a single writer:** a relay can't split bytes into whole keys
  (R14) or tell a terminal's replies from keystrokes (R15) without parsing, so a
  single writer may send unframed bytes. The attach client sends what it reads,
  as it reads it.
- **An attach event the jar's own program can see** (point 2), and a way for
  it to detach. Until the review the spike's jar sent `SIGUSR1` and the
  client changed the size by a row and back, so the resize woke spyc's loop;
  on macOS a Node program never saw the size change at all. Since the review
  the program connects to its jar as role `program`, known by its pid, and
  hears `attached` and `detached`. Its `detach` ends the owner's connection
  once spyc's last bytes, its terminal restored, have gone out, so `^d` and
  `:detach` work from inside spyc and the fixed reset is only the fallback.

## Detaching, attaching and quitting

Decided by the owner: two ways to leave spyc, and verbs to take part of it
elsewhere and pick it back up.

| Key or command | What it does |
|---|---|
| `^d`, `:detach` | **Detach.** spyc leaves the terminal. Every jar keeps running, and spyc stays their owner (decision B). |
| `:detach project [name]` | Detach one project: the one in view, or the one named. Its jars keep running, ready to be attached elsewhere (U13). |
| `:detach tab [n]` | Detach one tab: the active one, or tab `n`. |
| `:attach` | List what is detached (whole spycs, projects and tabs) and pick one to attach. |
| `:attach project NAME`, `:attach tab NAME` | Attach a detached session's projects, or its tabs into the project in view, so this spyc owns them. |
| `spyc attach [name]`, from a shell | Reattach a terminal to a detached spyc. |
| `Q`, `ZZ`, `:q` | **Quit.** End this spyc's jars, and spyc with them. Asks first while an agent or task is running, as quitting does today. Jars owned by another spyc are untouched. |

`^d` quit before 3.0, alongside `Q`, `ZZ` and `:q`; detaching took it over,
and the other three stay a full quit. `^d` detaches whatever runs, nothing
included.

**`^D` detaches too.** `^d` and `^D` are the same byte (`0x04`) unless the
terminal reports Shift with a control key, as Ghostty, Kitty and WezTerm do
through the kitty keyboard protocol, so neither can mean quit. `Q`, `ZZ` and
`:q` quit on every terminal.

**A detached project or tab still has an owner.** With decision B nothing is
left ownerless except by a crash, so detaching a project or a tab hands its
jars to a spyc started for it: in shape 2 a spyc in its own outer jar, in
shape 1 a headless one. `:attach` takes them from that spyc, which ends once
it owns nothing. Which spyc that is gets decided with the shape (stage 2b);
moving a project is stage 6.

## Projects

spyc holds several projects, each with its own columns, tabs and agents. Two
things a user may want of one:

**Moving a project between spycs (U13).** Detach a project from one spyc and
attach it to another, in another terminal or on another machine over SSH. For
the jars it is many changes of owner, one per pane jar of the project: the
sending spyc lets each lease go and the receiving one takes it, with the
token the jar already has. With them goes the
project's part of the manifest, which manifest v2 already keeps per project. Three things follow:

- **A jar's name can't belong to the spyc that spawned it** (R30): it moves.
- **Its agents' MCP connections have to follow.** An agent's proxy learned its
  spyc's socket from its environment at spawn, and nothing can change that
  afterwards. A proxy that asks its own jar where its owner is now (R30a)
  follows a move with no new mechanism, and the same lookup serves an upgrade
  and a crash.
- **The project's scope claims and its attention roll-up move with it.** The
  claims do since before the freeze: they travel in the move file, keeping
  their ids unless the receiving spyc already uses one. So does each tab's
  live status, which the agent won't send again: a Claude blocked on a prompt
  reports nothing until it's answered. Without it the receiving spyc said
  nothing needed you. A shell tab's running agent goes too, since a shell tab
  learns it from output, and a blocked agent prints none.
- **Stage 6 settled how a move survives a receiving spyc that dies partway.**
  The handover is per jar, and the project is never described nowhere. A move
  file keeps the project and its jars' tokens until the receiving spyc's own
  session is saved. Whenever that spyc dies, either the move file or its
  session says where the jars belong.

**Forking a project (U14).** A copy of the project's working set (columns,
picks, inventory, tabs), with each agent tab's conversation forked as `^a F`
forks one today (`--fork-session` for Claude, `codex fork` for Codex), perhaps
into a new worktree to try a second approach side by side. A running process
can't be copied, so a fork spawns new jars and asks nothing new of them. It is
spyc's business entirely, which keeps the jar from learning what a project is.

## Keep-alive

An idle network connection can be dropped by a NAT, a firewall or a proxy that
sees no traffic. Each link keeps itself alive with its own mechanism, and none
of them puts a byte in the terminal stream:

| Link | Keep-alive |
|---|---|
| A client and a jar, locally or over a forwarded socket | R27's ping and pong. They are protocol frames, so they never reach the program or the screen. |
| A laptop and the host running `spyc attach`, over SSH | SSH's own: `ServerAliveInterval` on the client, or `ClientAliveInterval` on the server. These are SSH messages, invisible to the terminal, and this is the link most likely to die idle. The attach docs recommend `ServerAliveInterval 30`. |
| A browser and the gateway | WebSocket's ping and pong control frames (RFC 6455). |

**Why no keep-alive byte in the terminal stream:**

- **Towards the program there is no safe byte.** NUL is a keystroke,
  `Ctrl+@` (`Ctrl+Space` on most keyboards): readline and emacs bind it to set
  the mark, and an agent would read a keypress.
- **Towards the terminal NUL is only nearly safe.** ECMA-48 calls it time-fill
  that a terminal *may* ignore, and most do. A relay that doesn't parse can't
  tell where escape sequences begin and end, so a byte it injects can land
  inside one and corrupt it.

**The one in-band fallback is spyc's, not the jar's.** If a path ever needed
traffic in the terminal stream itself, spyc knows where its own frames start
and end, and at an idle frame boundary could send an empty synchronized update,
`ESC[?2026h` then `ESC[?2026l`. A terminal that supports mode 2026 draws an
empty frame, and one that doesn't ignores an unknown private mode. It isn't
built unless a real path needs it.
