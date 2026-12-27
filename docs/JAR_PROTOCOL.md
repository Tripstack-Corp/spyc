# The jar: its requirements and version 1

**Status:** version 1 is **frozen**, again on 2026-11-24 (decision N), and the
first release that ships jars fixes it for good. It froze once after the spike
built every v1 verdict below. It reopened on 2026-11-12 for three changes an
external review found it needed (decision K), and froze again with them made
and tested. It reopened on 2026-11-15 for the upgrade step (decision L), and
froze again once the conditions in
[`JAR_PRODUCTION_PLAN.md`](archive/JAR_PRODUCTION_PLAN.md) → "Refreezing" held. No
byte of any frame and nothing in the blob's layout changed in that last
reopening; [Version 1 on the wire](#version-1-on-the-wire) is the format, byte
for byte.
**Tracks:** [#1099](https://github.com/Tripstack-Corp/spyc/issues/1099).
**Tested by:** [`PANE_JAR_SPIKE.md`](archive/PANE_JAR_SPIKE.md), which builds a minimal
jar, measures it, and reports which of these requirements survive.

A `spyc-jar` runs one pane's program, owns its PTY, and outlives spyc. A jar
started today may still be running under a spyc released a year from now, so
what it freezes has to be right from the first release. This document maps
everything a jar could be asked to do and proposes, item by item, whether
version 1 does it, leaves room for it, or never does it.

**What actually has to freeze is small, if R33 works.** A jar that can replace
its own binary without its program noticing only needs to freeze two things
for good: the `hello` that opens every connection, and the blob one jar hands
the next across that `exec`. Everything else can arrive as a capability. That
is why the spike proved R33 early (stage 3). With it working, the verdicts once
marked **v1 or later** became **later** (decision D).

The path to the freeze runs in stages, each ending in a stop for the owner:

0. **This document and the spike brief,** revised (this revision).
1. **The MCP groundwork** on `main`: an instance id, a stable socket path, a
   proxy that reconnects. Needed whatever the jar becomes.
2. **A minimal jar** on a throwaway branch, measured, ending in a go or no-go.
   - **2b. spyc outlives its terminal:** a headless handover against spyc in
     its own jar, measured on the same harness, ending in a recommendation.
3. **R33:** the jar upgrades itself, and an old jar runs under a new spyc.
4. **Overflow and lifetime:** the modes, the linger policy, the redraw after a
   gap.
5. **Roles,** if the owner keeps them in v1.
6. **Projects move between spycs:** a project's jars change owner together and
   its agents' MCP connections follow.

The protocol spec, with exact byte fixtures, was written from what the
stages measured, once they had all reported:
[Version 1 on the wire](#version-1-on-the-wire).

---

## Principles

- **A plain `spyc` stays plain** (decided by the owner). Someone who only
  wants a file commander types `spyc` and gets exactly what they get today,
  until they use a feature that needs more. All of the jar machinery is
  hidden from them:
  - **launching** brings no new prompt, no daemon and no measurable startup
    cost;
  - **jars exist only when there is a program to hold:** a session with no
    pane tabs has no jars, sockets or background processes;
  - **quitting** leaves no process, socket or file behind;
  - **if the jar machinery fails,** the tab says why and ends
    `[not started]`, and spyc offers, once a session, to run tabs without
    jars; it never starts a program another way unasked (decision 6 of
    [`JAR_PRODUCTION_PLAN.md`](archive/JAR_PRODUCTION_PLAN.md), which this
    line contradicted until 2026-11-24);
  - **the new verbs** (`spyc attach`, `:detach`, sharing) cost nothing until
    someone uses them.
- **Mechanism in the jar, policy in spyc.** The jar does what it's told: how
  big the ring is, what to do when it fills, how long it lingers alone. spyc
  decides all of them.
- **The jar never understands terminal content.** It doesn't parse VT, doesn't
  know what an agent is, and stores spyc's engine snapshot as opaque bytes.
  Everything that changes often stays in spyc.
- **The jar keeps the program alive, not its tools.** spyc's MCP server, the
  socket the status hooks report to, and the scope registry all live in spyc.
  While no spyc is the owner, an agent in a jar keeps running but has no spyc
  tools and reports no status. So **spyc outlives its terminal** (decision B,
  decided): detaching never leaves a jar without an owner, and a jar is
  ownerless only between a spyc dying and the next one arriving. How spyc
  outlives its terminal is open between two shapes
  ([below](#how-spyc-outlives-its-terminal)).
- **One program per jar.** A jar is born with its program and ends with it.
  Restarting a program, or running several, is spyc's business.
- **A jar is local and same-user, forever.** It holds a PTY, and writing to a
  PTY is running commands as its user, so it is the last thing that should
  face another user or a network. Sharing with anyone else goes through a
  separate gateway that is a client of the jars ([Sharing](#sharing)). A jar
  on another host (#2182) is still that host's user's and local to it: spyc
  reaches it over an ssh forward, and starts one there only from that
  host's store of jar binaries, each entry checked to hold the bytes of one
  of spyc's own builds; never a `spyc-jar` by name from the host's path.
  How the bytes reach the store is not frozen.
- **The jar ships inside spyc, not as a tool of its own** (decision C). Its
  protocol is private: versioned, with no stability promise to anything but
  spyc.

## Use cases

| | Use case | What it asks of the jar |
|---|---|---|
| U1 | **Upgrade spyc** while agents work | Outlive spyc; hand the owner's lease to the new spyc; replay what arrived in the gap, across an engine pin bump if the upgrade carries one. |
| U2 | **spyc crashes, or hangs,** and is launched again | Outlive spyc; notice the owner is gone even when its socket stays open; tell the new spyc what each jar is. |
| U3 | **Detach and attach** (3.0) | Nothing from a pane jar: a spyc stays the owner throughout (decision B). In the outer-jar shape, spyc's own jar carries the detach. |
| U4 | **Attach over SSH** | Work over a forwarded unix socket, so every byte is relayed (no fd passing) and a dead peer is noticed without the kernel's help. |
| U5 | **A second window** on the same agent | More than one connection; one owner, the rest watching. |
| U6 | **Watching from a phone** | A read-only connection that can never type. |
| U7 | **Pairing:** two people at two spycs take turns typing | A keyboard that moves between writers, and never splits a key. |
| U8 | **Recording and replay** | Output with timestamps, numbered so nothing is missed or doubled. |
| U9 | **The away recap** from what the program did while you were gone | Timestamps and byte counts, readable after the fact. |
| U10 | **A jar started with no spyc at all,** say an agent run from a script, attached to later | A jar can't assume a spyc spawned it or is listening (decision C). |
| U11 | **spyc on a newer engine** than the one that took the snapshot | The snapshot says what format it's in, and a portable form is always kept beside it (decision I). |
| U12 | **Tasks and captures** survive too: a pane demoted to a task (`demote_pane_to_task`), a `!` capture still running | Everything `PtyHost` backs today runs in a jar ([below](#tasks-and-captures)). |
| U13 | **Move a project between spycs:** detach one project from a spyc and attach it to another, in another terminal or over SSH | Every jar of the project changes owner, and its agents' MCP connections follow to the new spyc ([below](#projects)). |
| U14 | **Fork a project:** a copy of its working set, each agent's conversation forked, perhaps into a new worktree | Nothing new: forking spawns new jars ([below](#projects)). |
| U15 | **Share with another person,** another user on this machine or someone elsewhere: read-only by default, write only on an explicit, warned, expiring grant | Nothing: the gateway does it, as an ordinary client of the jars ([Sharing](#sharing)). |
| U16 | **spyc in a browser,** from a laptop or a phone | Nothing beyond shape 2: the browser is one more attach client, through the gateway ([Sharing](#sharing)). |

## Requirements

**v1** means the first release. **Later** means a new capability, added
without a new version, or by a jar upgrading itself (R33). **Never** means it
stays out of the jar for good.

### The program

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R1 | Spawn with argv, environment, working directory and starting size, in a new session with the PTY as controlling terminal | v1 | The minimum. Spawn options travel as an extensible map. | all |
| R2 | Report the exit: code or signal, and keep it until a client acknowledges it | v1 | A program that exits while nobody is connected must still be reported. The hold counts from the later of the exit and the owner's going, so a program that ends long after spyc crashed keeps its exit. An acknowledgement is taken from the connection that holds the lease, or, while none holds it, from the owner's connection the exit was sent to as it held the lease (a client that acknowledges and closes can lose its lease on the jar's next write before the jar reads the acknowledgement); the jar decides under one lock, and a new owner taking the lease clears whom the exit went to, so an earlier owner's acknowledgement is refused after. A known limit: an upgrade that lands between a client's acknowledgement and the jar's reading of it, its lease already gone, carries no owner's connection, and the exit then lingers its exit linger. | U2, U3, U10 |
| R3 | Deliver a signal to the program or its process group: `SIGINT`, `SIGSTOP`, `SIGCONT`, `SIGKILL` | v1 | `^z` sends `SIGSTOP` today, and closing a pane kills its group. | all |
| R4 | Answer "which process group is in the foreground" (`tcgetpgrp`). The terminal's settings (echo, canonical mode) are not answered in version 1 | v1 | spyc reads `tcgetpgrp` on the PTY master today (`PtyHost::foreground_pgrp`), and only the master's holder can. | U1, U2 |
| R5 | Restart a program that exits | never | Policy. spyc spawns a new jar. | — |
| R6 | Several programs in one jar | never | A jar's life and its program's are the same thing. | — |

### The PTY

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R7 | Set the size in rows and columns **and pixels** | v1 | Kitty graphics and sixel need the cell size. spyc passes zero pixels for a tab, and the attach client too, but for a width of 1 just before a 0, to say that a window changed and came back (`attach-window-back`), but a field added later would break the freeze. | all |
| R8 | Relay every byte over the connection | v1, mandatory | A forwarded socket can't carry a file descriptor, so relaying is the one path that works everywhere. | all |
| R8a | Hand the PTY master's file descriptor to a local owner | never | Relaying costs about 10 µs a hop at the median and under 80 µs at p99 for two hops (`PANE_JAR_SPIKE.md`, stage 0b), against 16 ms for a frame. Not worth a second path. | U1 |

### The event log

The ring holds **events**, not just bytes: output chunks and resizes, each at
the byte offset where it happened. Bytes alone can't rebuild a screen, because
a resize changes how every byte after it lays out, and a resize never shows up
in the output.

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R9 | Number every output chunk by its **absolute byte offset since spawn** (64 bits) | v1 | Snapshots, gaps, readers catching up and recordings all count from it. | all |
| R9a | Record every resize in the log at the offset where it took effect | v1 | Replaying the tail at the wrong size draws the wrong screen. | U1, U2, U3 |
| R10 | Stamp every event with a monotonic time | later | Gives readers without hooks a working dot, the away recap, replay timing. Moved to later by decision B: an owner is there to keep its own times. | U6, U8, U9 |
| R11 | **While an owner is connected**, it acknowledges what it has parsed ("through offset N"), and the jar stops reading the PTY when the owner falls a window behind | v1 | A slow owner must slow the program, as `PtyHost`'s bounded channel (`READER_CHANNEL_CAP`) does today. Dropping bytes under a live owner would corrupt a plain `cat` of a big file. A jar refuses to start with a window that, with one read of the PTY, doesn't fit its ring. | all |
| R12 | **While no owner is connected**, drop the oldest events when the ring fills (`drop`) | v1 | A crash window must never stall an agent. | U2 |
| R12b | **`block`** ([below](#when-the-ring-fills-with-no-owner)) for a jar that keeps its exit until read, a `!` capture's; `spill` | `block` v1, `spill` later | Decision B moved both to later: with no long ownerless stretches, they only matter if a crashed spyc isn't relaunched. The owner brought `block` back for captures on 2026-11-17, its mode following the exit linger: the start and the upgrade blob already carry it, so neither format changed, and it outlasts a `^Z`, which rewrites a capture's `is` to `task`. | U2, U12 |
| R12a | Mark a gap with the offsets it spans | v1 | A spyc that finds a gap forces a redraw rather than trusting a broken replay. A reader that falls behind the ring is sent the same `gap`, never a jump in the offsets. | U2, U3 |
| R12c | **Across a gap,** spyc starts from the newest snapshot under it, applies the bytes after the gap, then makes the program repaint | v1 | Stage 4 (Q7): a repaint redraws the screen but sets no mode again. From an empty engine a full-screen Claude came back without the alternate screen, mouse reporting or bracketed paste; from the snapshot every mode matched a run that lost nothing, and the history before the gap stayed. Decided v1 by the owner. | U2 |
| R13 | Ring, spill and snapshot sizes set per jar, with a report of what each holds | v1 | Many jars run at once; memory has to be visible and bounded. | all |

### Input and the program's questions

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R14 | Take input as frames of whole keys, written whole and in order. A frame never splits an escape sequence, except where a sender cuts input too long for one of its frames: a long bracketed paste goes as several, cut at any byte, its end marker included, and sent in order with no other input between them. The sender chooses the length; spyc's is 1 MiB. | v1 | With more than one writer, a split arrow key becomes garbage. Holds even with no keyboard lease. | U7 |
| R15 | Replies to the program's terminal queries are their own frame type, sent only by the owner, never held up by the keyboard lease | v1 | Programs ask the terminal for the cursor position (DSR), its identity (DA1), colours (OSC 10/11) and keyboard modes; spyc's engine answers (`ReplyWriter`). One answer per question, from the owner, even while someone else types. | U5, U7 |
| R15a | **A replayed tail never answers anything.** spyc parses replayed events with replies suppressed, and answers only queries that arrive live. | v1 | Replaying a tail makes the engine see old questions again. Answering them now would feed the program stale replies it reads as keystrokes. | U1, U2 |
| R15b | **Queries asked while no owner is connected go unanswered,** and the jar never answers on spyc's behalf, since it would have to parse to do so | v1 | What a program does with an unanswered query (time out, wait, misbehave) is measured in stage 2, not assumed. | U2, U3 |
| R16 | Refuse input from a connection that doesn't hold the keyboard, with a reason; never queue it | later | Only matters once there can be two writers (decision D). | U7 |

### Stored state

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R17 | A snapshot slot holding opaque bytes, a **format tag**, the offset it was taken at, and the **rows and columns at capture** | v1 | A snapshot has to say what it is and what size it describes before anything can load it. | U1, U2, U11 |
| R17a | Two formats: libghostty's **binary snapshot**, valid only for the same build and pin, and its **VT formatter emit**, portable across versions | v1 | The engine spike settled that snapshots are "transport-only — same binary, same pin — and never at-rest persistence across an upgrade". At 1.0.0 both are exact over the engine spike's 26-case corpus: 100% of rows, cell text, attributes and scrollback (`docs/archive/VT_ENGINE_SPIKE.md` → "Rehydration: both mechanisms are now exact"). The formatter's one-row offset and 99.9% scrollback belonged to the earlier `1f5bb576` pin. An exact portable form is what makes an upgrade across a pin bump lossless. The corpus didn't exercise everything: R17c lists what the raw emit misses. | U1, U11 |
| R17b | **Every snapshot stores both forms,** in every jar with an engine behind it: the binary one taken under the pane's parser lock, the portable one made from it in a scratch engine, off the lock. A restoring spyc loads the binary one when its build decodes it, else the portable one | v1 | Decision I. A crash followed by a build change otherwise leaves a pane empty, and the user did nothing wrong. Off the lock, the portable form costs the pane's own thread about 40 ms at a full scrollback, and the lock is held only for the binary encode, about 6 ms. | U1, U2, U11 |
| R17c | The portable form is the formatter's emit **plus what its extras don't carry:** the primary screen and its history under a full-screen program (the formatter writes only the screen showing), soft wraps (an unwrapped emit, so the restoring engine wraps again), the saved cursor (DECSC), a cursor shape other than the default, and the title. It is checked against the binary form as a control, case by case | v1 | Measured on the spike (`docs/archive/PANE_JAR_SPIKE.md` → "Decision I: what a portable snapshot costs and loses"): with these, 24 of 26 cases come back exact. The two that don't are kitty keyboard flags below the top of their stack and DECSCA protection, and spyc reads neither. | U1, U11 |
| R17d | Panes **take turns snapshotting:** a few at a time, not every pane at once | v1 | Thirty full panes snapshotting together held each pane's lock for 46 to 62 ms against 6 ms alone, enough to drop a frame. The spike lets two run at once. | all |
| R17e | **A snapshot every five seconds while output flows,** as well as after a second of quiet | v1 | Decided by the owner after stage 4. Through a long stream the snapshot under a gap (R12c) would otherwise predate the stream, losing its start and any mode it changed. Each costs the pane's lock about 6 ms; the spike showed none during a 14-second stream without it, and one every five seconds with it. | U2 |
| R18 | A small key/value store the owner writes: pane id, title, agent kind, session id, project, and whether it's a pane, a task or a capture | v1 | After a crash, a spyc learns what a jar is from the jar, even when the session manifest is stale. Stage 6 found it needed for a jar no session describes. Built before the freeze: spyc writes `is`, `label`, `agent`, `project` and `project_home` (and, since S2c, `command` and `pane_id`) as it opens a tab, and `suspended` as `^z` stops one, the jar keeps them when its owner goes, and after a `kill -9` of spyc, `spyc --jars` names an orphaned tab `zsh (other in work)` rather than by its launch command. | U2, U10, U12 |
| R19 | Keep all of it in memory, never on disk, except in `spill` mode. An upgrade's blob travels through the holder and a pipe, so it never touches a file | v1 | [Where the jar keeps its state](#where-the-jar-keeps-its-state). Until the review (decision K) the blob went through an unlinked file, sealed with AES-256-GCM because macOS has no `memfd`, so only ciphertext could reach a disk. The holder already lives across the `exec`, so it takes the blob and writes it into a pipe the new image reads: nothing touches a file on either platform, and no key or cipher is left in what freezes. | all |

### Connections

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R20 | Roles in the `hello`: **owner**, **keyboard**, **reader** ([below](#who-may-connect)) | the field, the owner and a read-only reader v1; the keyboard later | The role field has to exist from the first byte. A reader that only watches and describes is v1 because `spyc --jars` and an upgrade request already use it (decision D). | U5, U6, U7 |
| R21 | The owner's lease ends when its connection drops **or** it misses a liveness deadline | v1 | A dead process closes its socket, but a hung or `SIGSTOP`ped spyc doesn't, and neither does a forwarded socket whose far end vanished. An owner that shuts its side of the connection, or closes it, has let go of its lease once the jar has read every whole frame it sent before then. An owner's connection is an ordered stream. Every whole frame the owner sent before it shut its side or closed is acted on as the owner's, in order, before that close takes effect; a partial frame at the end is dropped. A jar that can't write to an owner's connection stops writing to it; that ends neither the lease nor the reading of what the owner sends. An owner that sends nothing and doesn't close loses its lease at the deadline, though a copy of its socket lives on elsewhere (#1602). Input goes with its owner. When an owner's lease ends, the jar gives the program what it will take of that owner's input without waiting, in the order sent, and drops the rest; none of it reaches the program later, except that a jar may close a bracketed paste whose start the program was given and whose end it wasn't, the rest dropped here or never sent, by writing what is missing of its end (`ESC [ 201 ~`) before any later input. | U2, U4 |
| R22 | Cut before version 1 shipped: the owner handing its lease to a named successor with a new token (`release`). No spyc sent it; a jar changes owner with the token it has (U13). Its kind, 14, is reserved and never reused. | cut | — | U1 |
| R23 | Taking over: a connection asks for the owner's lease; the current owner is told and drops to reader | later | Decision D. | U5 |
| R24 | The keyboard lease: taken by the first input frame when free, kept while input keeps coming, freed after an idle gap the owner sets | later | Decision D. | U7 |
| R25 | A label on every connection | later | Decision D. | U7 |
| R26 | The connecting peer is the same user (`SO_PEERCRED` / `getpeereid`) **and presents the jar's token** for every role but a lookup ([threat model](#threat-model)) | v1 | Same-uid alone lets any agent type into any other agent, or watch it. The spike had built neither: any process of the user could read any jar's screen, or ask it to `exec` a binary of its choosing. Built before the freeze: spyc makes 32 random bytes per jar, hands them over on the jar's standard input, and keeps them `0600` in its state directory; a jar with no token refuses to run. The `hello` carries the token length-prefixed. Its peer check came last: a jar refuses a peer of another user before reading its `hello`, by `SO_PEERCRED` on Linux and `getpeereid` on macOS (through `nix`, since rustix has it on Linux only), and on any other platform it accepts nobody. | all |
| R27 | Ping and pong, which carry the liveness deadline | v1 | R21 needs a heartbeat, and the same frames keep an idle forwarded connection alive ([Keep-alive](#keep-alive)). | U2, U4 |

### Events

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R28 | Tell every connection that has asked for a `replay` when the program exits or a gap opens in what it is sent, and the program's own connection when an owner comes or goes | v1 | Readers have nothing else to go on. Version 1 tells no other connection of a change of owner, and none of a stored snapshot. | U5, U6, U7 |
| R29 | Carry an agent's status (working, blocked, done) to readers | later | Hooks and MCP reach the owner's spyc. A status channel the owner writes and the jar only relays would fix that. | U5, U6 |

### Discovery and lifetime

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R30 | **An instance id** for every spyc, naming its MCP socket (`spyc/<instance>/mcp.sock`). **A jar id** for every jar, naming its socket in one directory per user (`spyc/jars/<jar-id>.sock`), not under the instance that spawned it. Both under `$XDG_RUNTIME_DIR` (`$TMPDIR` on macOS), `0700`, within the 104-byte path limit. | v1 | Built otherwise for the MCP socket: it is still named by pid (`mcp-<pid>.sock`, in the state directory), and an agent's proxy follows its jar to the new one (R30a). The jar's socket is as given here. A jar can change owner, even to another spyc instance when its project moves (U13), so its name can't belong to the instance that spawned it. | U1, U2, U13 |
| R30a | **The jar records its owner's MCP socket,** and a pane's MCP proxy asks its own jar where to reconnect | v1 | The jar is the one rendezvous that outlives every spyc. A proxy that finds its owner through its jar follows an upgrade, a crash and a project move alike, without being told the new path. It asks as a **lookup**, which needs no token ([threat model](#threat-model)). Built in stage 6 for the MCP proxy and the status hooks: after a project moved, and after a `kill -9` of spyc and `spyc -r`, a Claude tab's spyc tools answered from the new spyc without the agent restarting. | U1, U2, U13 |
| R31 | A jar describes itself: id, instance, created time, jar version, child PID, overflow mode, linger policy | v1 | `spyc --jars` lists them, and a spyc after a crash finds them. Built in stage 4 as `key`, `value` pairs, so a newer jar adds keys an older spyc can still show; its instance and start time survive an upgrade. | U2, U10 |
| R32 | A stale socket (its jar gone) is recognized and removed, and a live jar whose socket has gone makes it again | v1 | A crash of the jar itself mustn't leave a path that looks alive. macOS removes what's left untouched in `$TMPDIR` for days, and nothing touches a listening socket's file. Built before the freeze: a jar checks that its path is there, and binds a new socket at it, in a `0700` directory, when it isn't; since #1425 once a minute, and every 2 s while it can't put its socket or lock file back (R32b). | U2 |
| R32b | **A lock that tells busy from gone:** a jar holds an `fcntl` lock on `<socket>.lock` for its whole life, and a client reads it without connecting: held, the jar runs; free, it is gone; no file, nothing can be told | v1 | macOS refuses a connection to a full backlog as it does one to a socket nothing listens on, so a jar that wasn't accepting (parked for an upgrade, stopped, starved) looked gone, and spyc deleted its socket and its token, which can't be undone. Built: the lock is taken before the socket is bound and crosses every upgrade's `exec` (old image, part 9); nothing a jar starts holds it; a deleted lock file is made again on the socket's check, once a minute, locked before it has its name, so it is never there unlocked; and that check sets the socket's and the lock file's times to now, so a cleaner of `$TMPDIR` never finds them old. A check that can't put the socket or the lock file back (a logout took its directory) is followed by another in 2 s until it can. A jar held after a failed resume checks its files the same way. | U2 |
| R32a | **A linger policy per pane:** how long the jar keeps its program running with no owner: until an owner returns, for a set time, or not at all | v1 | With decision B, no owner means a crash. Each pane says whether its program should wait for a new spyc or end with the old one. Built in stage 4: at the end of its linger the program gets `SIGHUP`, as from a closed terminal, then `SIGKILL` two seconds later. A jar with a finite linger gives its first owner ten seconds to connect. | U2 |

### The jar itself

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R33 | **Upgrade in place:** the jar asks the new binary to validate a versioned handover blob, and only if it accepts does the jar `exec` it, keeping its PID, child, PTY and connections. The blob, the listener, the PTY master and every connection cross as descriptors over a socketpair that becomes the new image's standard input, while the new binary, started as a **holder**, keeps copies of every socket until the new image has its own | v1, and only v1 | The escape hatch for every change this document gets wrong. A validation that fails leaves the old jar running. Stage 3 built it (`docs/archive/PANE_JAR_SPIKE.md` → "Stage 3: the jar upgrades itself"). The holder came before the freeze: on macOS an upgrade under load cut every connection, because the kernel flushes a unix socket whose every reference is in flight ("Before the freeze" there). The validator's and the holder's command lines are part of what freezes, since an old jar runs the new binary's. Since the review the holder also carries the blob, through a pipe, and a validator reads it from a socket, so one that refuses without reading can't raise `SIGPIPE` in the jar. It can't arrive later: a jar that doesn't know the request can never be upgraded, so the first released jar has to carry it. | all |
| R33a | **An upgrade that can't hurt the program:** the jar runs only a file in its store, copying in anything else once, the validator proves it read the blob, and the new image is told the image it replaced | v1, and only v1 | Decision L. Whatever the old image does during an upgrade is fixed for every upgrade from it, so each of these is in the first released jar or never. | all |
| R34 | A `hello` that lists capabilities, and messages flagged critical or ancillary ([below](#how-the-protocol-grows)) | v1 | How every later requirement arrives without a new version. Stage 3 found the first `hello` already reads the fields it knows and ignores what follows, so capabilities can follow them; that rule is part of what freezes. Since R26 the token comes first, length-prefixed, and capabilities after it. Since the review a `welcome`'s first field, `refused`'s reason and the start's `--wire` are in what freezes too ([Meeting another version](#meeting-another-version)). At the freeze the `hello`'s version became the highest its client speaks, and the `welcome`'s the one the connection speaks, so a later spyc meets an older jar without a refusal. | all |

### Never in the jar

Parsing terminal output. Answering terminal queries. Knowing about agents,
hooks or MCP. Drawing anything. Reading a config file. Listening on the
network (SSH does that). Accepting a connection from another user. Sending
a program anything a client didn't send it, keep-alive bytes included. Logging
output by default.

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

## Sharing

Everything that reaches beyond one user on one machine goes through a
**gateway**: a separate process that is an ordinary client of the jars (of
spyc's own jar in shape 2, or of a single pane's jar) and terminates the other
side's authentication. A gateway that crashes or is compromised can do no
more than its grants allow, and it can't take the jars down with it.

**Grants.**

- **Read-only by default.** Watching an agent, or the whole spyc, is the common
  case (U6, U15).
- **Write takes an explicit confirmation that says what it means,** in words
  like: "They can type into this pane: run shell commands as you, and approve
  this agent's tool calls." It is never a default, never inherited, and never
  implied by read access.
- **Every write grant expires** and can be revoked at once. Every grant, and
  every write made under one, is logged.
- **A grant names its scope:** one pane, one project, or the whole spyc.

**Transports.**

- **A terminal user elsewhere: SSH,** as the decision log already records
  ("Remote support, when it comes, rides SSH rather than a custom protocol, so
  SSH authenticates the client"). Someone who connects over SSH as you is you;
  someone given a grant connects as themselves, through the gateway.
- **A browser: WebSocket over TLS,** carrying the jar protocol's own frames
  (decision F). It adds a transport, not a protocol.
- **gRPC was considered and set aside.** Browsers can't speak it without a
  grpc-web proxy; in Rust it means `tonic` on `tokio`, an async runtime the
  house style rules out; and it is a large, fast-moving stack under a protocol
  meant to change rarely.

**The web viewer comes almost free with shape 2.** In shape 2 spyc's whole UI is
the output of its own jar, so a browser is one more attach client rendering a
terminal stream, with no web UI to write. It can use the engine spyc already
uses: [ghostty-web](https://github.com/coder/ghostty-web) compiles Ghostty's VT
parser to WASM (MIT, about 400 KB, a drop-in for xterm.js), and Restty and
Vercel's wterm use libghostty-vt the same way. A read-only view on a phone is
the cheapest first version. Open, and on the browser's side, not the jar's:
inline images (kitty graphics), the clipboard through OSC 52, and latency over
a real network.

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

## Fuzzing

Agents are already a same-user adversary, through prompt injection, and a
gateway brings untrusted input closer still. Every parser is fuzzed before the
protocol freezes:

- **The frame parser,** on the jar's side and on spyc's.
- **The `hello`** and capability negotiation.
- **The handover blob a new jar binary validates before the jar `exec`s it**
  (R33). The most dangerous parser in the design: a malformed blob that gets
  through takes over a live PTY.
- **The gateway's grant and authentication handling,** once it exists.
- **Sequences across the roles,** as property tests: no sequence lets a reader
  type, takes a lease without the token, splits a key frame, or answers a
  replayed query. The jar's three are in `tests/jar_process.rs`
  (`mod sequences`): random messages from a reader never reach the program;
  no `hello` with another token is welcomed, but a lookup's, and nothing a
  lookup sends stops the token taking the lease; and replays from anywhere,
  to owners old and new and to readers, never write to the program. Whether
  spyc answers what it replays, and whether it splits a key frame, are
  spyc's half, with its jar client.

At the freeze the frame and blob targets ran three minutes each over the
final parsers, 14.1 million and 18.3 million inputs, with no crash, and again
after the review reopened version 1: 16.2 million and 21.1 million. The
gateway's targets wait for the gateway.

The protocol lives in its own crate under `#![forbid(unsafe_code)]`, its fuzz
targets run in CI alongside spyc's existing ones, and spyc being public makes
OSS-Fuzz an option later.

## Who may connect

Three roles, named in the `hello`. Whether more than the owner is built in v1
is decision D; the field is v1 either way.

| Role | May | Lasts |
|---|---|---|
| **Owner** (at most one) | Set the size, store the snapshot and the key/value store, choose the overflow mode and linger policy, answer the program's terminal queries, close the pane. The agent's MCP connection and hooks reach the owner's spyc. | Until its connection drops or it misses the liveness deadline. |
| **Keyboard** (at most one at a time) | Type. | From its first frame until an idle gap. |
| **Reader** (as many as an upgrade carries) | Watch: the snapshot and the events after it, then the live stream. | As long as its connection. |
| **Lookup** (a few at once) | Ask the jar to describe itself, or ping. Needs no token. | One question. At most sixteen connections that have shown no token are open at once, the oldest closed to admit another, and none crosses an upgrade. |

**A version-1 jar has one token for its owner and every reader,** and a reader
holding it may ask for an upgrade, which runs a binary the reader names with
the jar's whole state on its standard input. So no party meant to hold less
than the owner is ever given a version-1 jar's token: not a watcher that can
never type (U6), not a read-only share (U15), not any later role. Such a party
goes through a gateway that holds the token itself, or waits for a jar
upgraded to a version that knows its role.

In Rust terms the owner is ownership: it moves on an upgrade and drops on a
crash. The keyboard is a non-lexical borrow, a `&mut` that ends at its last
use. On spyc's side the roles are typestate (`Jar<Reader>`, `Jar<Writer>`), and
the jar enforces the same rules itself.

The owner's jobs don't move with the keyboard. Every resize sends `SIGWINCH`,
and Claude Code repaints in full on each, so the size stays with the owner.
Exactly one spyc answers queries (R15). A reader that falls behind is sent a
`gap` (R12a) and never slows the program.

## Threat model

**Agents run as the same user as spyc and its jars.** Same-uid checks and a
`0700` directory keep out other users, and nothing else. Without more, any
agent could connect to any jar and type into another agent, including at its
approval prompt. No MCP tool can type into a pane today, so jars would open a
new path.

**The proposed mitigation is a token per jar.** spyc creates a random token
when it spawns the jar and hands it over on the jar's standard input, never in argv
or the environment, which other processes of the same user can read. The jar
refuses the owner and keyboard roles without it. spyc keeps the tokens in
memory and writes them, `0600`, into its state directory (`jar-tokens/`, not
the runtime directory beside the sockets), so a spyc after a crash can reclaim
its jars. Readers need the token too, because another agent's screen can hold
secrets. A project move keeps each jar's token: the spyc it left and the one
it goes to read it from the one `jar-tokens/` directory, as any process of
the same user can. A jar's token is the one its start gave it, for its life.

**What it covers:** an agent that finds a socket and connects to it, whether by
accident, curiosity, or a prompt injection that asks it to.

**What it doesn't cover:** a process of the same user that reads the token
file, attaches a debugger to spyc, or edits the user's shell startup files. A
same-uid process that sets out to do harm can already do all of that, so the
token raises the bar for injection without pretending to be a boundary. Where
an agent runs in a sandbox (Claude Code's, Codex's seatbelt profile), denying
it the runtime directory is the stronger mitigation, and the spyc skill can say
so.

**Nothing in version 1 proves to a client that it reached a jar.** A process
of the same user can bind its own socket at a jar's path, pass each
connection on to the jar and read every frame either way, the token in each
`hello` included.

**Other users are outside the jar's model.** The jar refuses any peer that
isn't its own user (R26), whatever token it holds. Another person reaches a
jar only through a gateway grant ([Sharing](#sharing)).

**What the MCP proxy presents: nothing (decision J).** R30a has a pane's
proxy, which runs inside the agent's own process tree, ask its jar where its
owner is. Anything the proxy holds, the agent can read, so the question
should need nothing that could also type or watch. The lookup role answers
it without a token: it may ask the jar to describe itself and ping, and every
other request is refused. What a jar describes is what any process of the
user can find already: the owner's MCP socket, which lives in the same
directory as every other spyc's, the program's command line, which `ps`
shows, and the labels spyc wrote. The token is never among it.

## Version 1 on the wire

Frozen on 2026-11-12, reopened the same day for three changes an external
review found it needed ("The review" in the spike's report), and frozen again
with them made and tested. Reopened on 2026-11-15 for the upgrade step
(decision L): its command lines and `describe` gain what
[Upgrading: where each check runs](#upgrading-where-each-check-runs) lists,
and every frame's bytes and the blob's layout stay as below. The spike's
`spyc-jar` speaks it (`spike/jar-stage-2` at `670f5b04`, a branch that never
merges), and its `tests/wire_v1.rs` pins every frame and the blob below byte
for byte. The production crate starts from these fixtures and that test.

### What freezes for good

A spyc of any later release reaches a version-1 jar through these, and asks it
to upgrade to whatever came after (R33). Nothing else has to stay.

- **The start's first word:** every command line that starts a jar names
  `--wire N`, the version its starter speaks. A jar that doesn't speak `N`, or
  is given none, exits with status 75 before it binds its socket, reads its
  token or starts the program, whatever else the line says. The flags after it
  are that version's, and so is its standard input. In version 1 that is
  the token, which neither begins nor ends with ASCII white space, the
  socket, an absolute path, the program's directory (empty for the jar's own),
  rows, columns, the hold and the exit linger in milliseconds (each empty
  for none; an exit linger of 2^64 - 1 keeps a capture's exit until an
  owner collects it), the number of the program's arguments and the
  arguments, each ended by a NUL, numbers in decimal (`spyc_jar::cli::Start`);
  none of it on the command line, which `ps` shows. The socket and the
  directory are bytes and need not be UTF-8; the arguments must be UTF-8, or
  the jar refuses to start; the environment's names and values are bytes;
  pairs that aren't UTF-8 are not taken, none of them, and the start goes on.
  A jar reads version 1's
  flags and input as version 1 lays them out, whichever build started it.
  Version 1's flags are `--wire N`, `--ring BYTES`, `--window BYTES`,
  `--deadline-ms MS`, `--linger-ownerless-ms MS`, `--linger-ms MS`, `--env`,
  `--detach`, and `--ready`, which a detached start gives the jar it starts.
  A flag version 1 doesn't name fails the start before the jar binds its
  socket. Version 1's flags grew before it was tagged (`--env`, `--detach`,
  `--ready`) and gain none after it. The input grows at its end, as payloads
  do: a later starter may add fields after the arguments, each ended by a
  NUL, and a version-1 jar reads past them, so a starter and its jar need
  not be one build. A start cut short, a start with no program, bytes after
  the arguments with no closing NUL, and input over 1 MiB are refused. The
  first uses of that growth are `--env`'s fields, the program's environment,
  and the pairs a start tells the jar (#2182, #2230), both below. A field
  the jar must understand, or a new flag, names a later version, and a
  starter whose jar exits with 75 may start it again with version 1's.
  Three rules keep the protocol able to grow: a restriction on what a
  connection may do comes as a new role or kind, never as a capability,
  since a jar refuses a role or kind it doesn't know but would go on
  without a capability it doesn't know; a new kind is laid out so it can
  grow at its end; and use from another host rides SSH, so the jar has no
  transport of its own to grow.
- **The frame:** `len` (u32), `kind` (u8), `flags` (u8), the payload. `len`
  counts `kind`, `flags` and the payload, and is at most 16 MiB. Integers are
  big-endian and text is UTF-8. A path a client sends (`upgrade`'s binary) is
  text, so a binary to upgrade to must be at a path that is UTF-8. A
  description gives the jar's paths as text, each byte that isn't UTF-8
  replaced. Flag `0x80` marks a frame critical: a jar that
  doesn't know a critical kind answers `unsupported` and keeps the
  connection, and one it doesn't know that isn't critical it skips, whatever
  the connection's role. A jar sends a critical kind version 1 doesn't name
  only to a connection whose `hello` listed the capability that brings it. A
  connection carried across an upgrade is treated as one whose hello listed
  no capabilities: version 1 records none. A client skips a kind it doesn't
  know that isn't critical. A client that meets a critical kind it doesn't
  know closes its connection, so an owner's lease goes as at any close, and
  says which kind it met; it doesn't answer `unsupported`, which only a jar
  sends. After such a close it doesn't connect again on its own or on a
  timer, only when a person asks it to or when a request it can't serve
  otherwise needs the connection. A retry before any `welcome` is not
  covered.
- **The `hello`,** first on every connection and at most 64 KiB: `version`
  (u16), `role` (u8: owner 1, reader 2, lookup 3, program 4), the token's
  length (u16), the token, then capabilities, which version 1 ignores.
  `version` is the highest the client speaks. A client sends a frame whole
  once it has begun it. A jar may close a connection whose `hello` isn't whole
  within 5 seconds of the jar taking it, with reason 8 or with none, and one
  whose later frame isn't whole within 5 seconds of its start, or, from the
  owner, within the owner's deadline.
- **The `welcome`'s first field,** the version the connection speaks: the
  lower of the `hello`'s and the jar's. Version 0 is refused.
- **`refused`:** a reason (u16), then text for people. A client acts on the
  reason, never the text, and reads a reason it doesn't know as 0.

  | Reason | Meaning |
  |---|---|
  | 0 | unspecified: a cause no other reason names. Version 1 gives it to a reader or the program when the jar has as many connections as a handover carries, one place kept for the owner; to a first owner when the jar couldn't start its program's process, and the jar then ends; and to a `detach` the jar had no thread for. A later release may give it for other causes |
  | 1 | wrong token |
  | 2 | the jar has an owner |
  | 3 | no version this jar speaks |
  | 4 | not for this connection's role |
  | 5 | an upgrade can't start or finish now (one is under way, or a step an earlier one gave up on still runs; the program hasn't started, its start holding it for a first owner; the jar has more connections than a handover carries; no safe point was reached, the program hasn't read the input it was sent, or an owner couldn't take its last frames in time; the check didn't finish in time, or the holder didn't answer in time; or the machine couldn't copy or start it now: no thread, process, descriptor, room or memory, a copy a file system that hangs holds past its time, a validator or a holder ended by a signal other than a crash's, a holder that exits 71, a wait for the validator that the system fails, an `exec` the system refuses for now); worth asking again |
  | 6 | the new binary is missing or rejected the handover, its validator's crash (`SIGSEGV`, `SIGBUS`, `SIGILL`, `SIGABRT`, `SIGFPE`, `SIGSYS` or `SIGTRAP`) among them; the jar runs on |
  | 7 | the upgrade failed: after the new binary accepted, its holder's crash among them, or by a fault of the jar's own (written to its record). The jar runs on, or, when the new image took over and couldn't resume, holds its program and serves nothing else |
  | 8 | invalid: no `hello` first, or a second one from the owner; a value out of range; a `set_info` of a pair only the jar sets; or a kind a client doesn't send. A `signal` whose number isn't 1 to 6 is never refused with 8: while the program runs it is dropped, with no answer, and once the program has ended it is refused with 9. It is also the answer to more than the jar keeps: a snapshot too big to hand back, or a snapshot or a `set_info` pair that would take all it holds of them past its limit. After the `hello`, to an `input` or a `reply`, an empty one included, it means one thing: the jar already holds more input than its limit that the program hasn't taken. None of that frame is taken, and the client may send it again |
  | 9 | a signal for a program that has ended, with nothing left on its terminal, or whose number isn't 1 to 6 |

- **`unsupported`** (the kind, u8), the answer to a critical kind a jar
  doesn't know.
- **`upgrade`, `upgraded`,** an upgrade's request and its answer, besides
  `refused`. The owner may ask, and so may a reader holding the token.
- **A lookup:** no token, one question, `describe` or `ping`, answered and
  then closed. Its `hello` is whole within 5 seconds of connecting and its
  question within 5 seconds of its `welcome`, or it is closed unasked;
  nothing it sends extends either; a jar's own pause for an upgrade may
  lengthen either. A frame it sends that the jar skips or answers
  `unsupported` is not its question. Its `description` carries
  at least `pid` (the jar's) and `program_pid`, so a jar whose token is lost
  can still be found and ended.
- **`SPYC_JAR_SOCKET`:** a jar puts its socket's path in its program's
  environment, so the program, and whatever it starts, finds the jar without
  working the path out again. The path is the one the jar was bound at, and
  the jar listens there for its life, through every upgrade: a program keeps
  the environment it started with, so the name and its meaning are fixed for
  as long as a program a version-1 jar started may run.
- **The upgrade's command lines,** since a version-1 jar runs a later
  binary's. A jar makes no judgment of newer or older: it upgrades to the
  binary an `upgrade` names whenever that binary's validator accepts the
  handover, and whether to ask is the asker's decision. `BINARY` is a file in
  the jar's store: the binary `upgrade` named
  when that is already a store entry, or the jar's own copy of it (decision
  L), never a path the jar looks up again. `BINARY` and `PREVIOUS` are paths
  and need not be UTF-8, and for a jar with no store `BINARY` is its copy in
  its copies directory. The jar starts the validator and the holder with
  `BINARY` as their `argv[0]`, and `exec`s `resume-handover` with its own
  `argv[0]`, the name its starter gave it, so `ps` shows the jar by that name
  across the upgrade. A named
  file outside the jar's store that isn't a regular file of at most 256 MiB,
  the jar's user's own and writable by no one else, a link to it followed, is
  refused (reason 6), opened without blocking and never read; an entry of the
  store is held to part 1's rule; a copy that fails for want of a descriptor, room or memory, as a
  validator, a holder or the handover's pipe and socketpair the machine can't
  give it now, makes the upgrade busy (reason 5);
  and a copy made for an upgrade that doesn't happen is removed, but for a
  busy one's, which is kept for the next request (part 1):
  - `BINARY validate-handover`: the blob on standard input, a socket, until
    its end. It accepts the blob by printing a **proof line** as the first
    line of its standard output, its three fields within the first 4,096
    bytes, and exiting 0, within 30 seconds the first time (the program is
    still served) and 5 seconds the second (parked): `spyc-jar-handover-ok`, a space,
    the blob's instance as 16 lowercase hex digits (read from the head of the
    blob), a space, and the number of bytes the decoder consumed, in decimal.
    A blob with bytes after its end is refused, so that number is the blob's
    length and is always defined, and only a decoder that reached the end can
    give it with the instance. Later validators may append
    fields, each after a space and in ASCII; a version-1 jar matches the prefix and the
    first two fields and ignores the rest. Anything printed before the proof
    line, or a proof whose fields aren't within the first 4,096 bytes, is a
    refusal (reason 6). The line may run on past 4,096 bytes with fields a
    later validator adds, but the jar reads only its first 4,096 bytes, so a
    validator that waits for a much longer line to be taken runs out of time
    (reason 5). Exiting 0 without the line, or with
    values that aren't the blob's, is a refusal (reason 6), as is a non-zero
    exit, and a crash: an end by `SIGSEGV`, `SIGBUS`, `SIGILL`, `SIGABRT`,
    `SIGFPE`, `SIGSYS` or `SIGTRAP`. Running out of time is not, a proof line
    not there by the deadline included: the upgrade is busy (reason 5), since a
    loaded machine defers an upgrade and never fails a good binary. Nor is an
    end by any other signal, named or not: the jar ends the validator only once
    the answer is decided, so such a signal before then is the machine's (an
    out-of-memory killer's), and the upgrade is busy (reason 5), as it is when
    the system fails the jar's wait for the validator's end. Whatever the answer, the
    validator's process group is ended with it.
    **What the proof covers:** it refuses a binary that isn't a jar, and one
    that stops parsing partway. It doesn't refuse a jar that validates and
    then can't resume, nor stop a file replaced between validation and the
    `exec`; running only a file in the store prevents the second, and the new
    image's recovery contains the first
    ([below](#upgrading-where-each-check-runs)).
  - `BINARY hold-handover`: on standard input, one byte, `h`, carrying as
    `SCM_RIGHTS` the write end of a pipe, the listener and every connection;
    then the blob's length (u64) and the blob. It answers `k` once it has
    both, writes the length and the blob into the pipe, and holds the sockets
    until the new image kills it, or until its parent (the jar's process, the same across
    the `exec`) has gone; no clock ends the hold. It learns that its parent
    has gone from the kernel's report of that process's exit, not by asking
    for its parent, and a new image that neither takes its descriptors nor
    kills it leaves it holding them until that process goes. The jar gives it 5 seconds to
    take the blob and answer, as one deadline, and a holder that runs out
    of it is ended with its process group and makes the upgrade busy
    (reason 5). A holder that goes before it answers fails the upgrade
    (reason 7), a crash by one of the signals above among them, unless it exits
    71 or any other signal, named or not, ends it: the machine couldn't give it
    what it needs now (a thread, a descriptor or memory for its watch on the
    jar's process, or memory when an out-of-memory killer ends it), and the
    upgrade is busy (reason 5). No other exit
    of `spyc-jar` gives 71; an unknown subcommand exits 75, which fails it.
  - `BINARY resume-handover PREVIOUS`, by `exec`: `PREVIOUS` is the absolute
    path of the image that `exec`ed it, a store entry (decision L), which the
    new image may `exec` back to if it can't resume. On standard input, one
    message of 12 bytes, `SPYCJARF` and the holder's pid (u32), carrying the
    pipe's read end, the listener, the PTY master, and every connection in the
    blob's order. It reads the blob from the pipe for as long as the holder's
    end of it is open, then sends the holder `SIGKILL` and reaps it. While the
    pipe brings nothing, it sends the holder `SIGCONT` after each second
    without a byte, so a holder that was stopped goes on. That second paces
    the signal; it never ends the read. A holder that stays alive and sends
    nothing is ended by the person: its end of the pipe closes, which ends the
    read. A blob that didn't come whole leaves the jar held, as any resume
    that fails does ("Contain, as built"): each connection that crossed hears
    reason 7 and why, then has `ping` and `describe` answered and everything
    else refused the same way; a lookup is answered, its description saying
    `held`; any other new connection is refused with reason 7. The program
    runs on, its terminal drained, until it ends or no connection that
    crossed is left, when the jar ends it as a closed terminal would and
    goes. A version-1 jar always passes `PREVIOUS`; an image that can't
    switch back ignores it.
- **The handover blob, version 1,** which every later binary accepts. A blob
  with bytes after its end is refused, so the blob changes only by its
  version, and a binary takes every version a released jar writes. In order:
  - `SPYCJARH` and the version (u16, 1);
  - the configuration: the socket's path, the program's arguments (a count,
    then each), its directory (a flag, then the path), rows and columns, the
    ring's size, the flow-control window, the owner's deadline and the linger
    after an exit (in milliseconds), the linger with no owner (an option), the
    instance, the created time, the program's pid;
  - the log: the next sequence number, its head and base, then its events (a
    count; each a sequence number, then `0`, an offset and bytes for output,
    or `1`, an offset, rows and columns for a resize);
  - the state: the owner (an option), what it acknowledged, the snapshots (a
    count, each as in `store_snapshot` but for its bytes, which a u32 length
    precedes here where the frame runs them to its end), the exit (a flag, then the code and
    whether a signal ended it), whether the exit was collected, whether the
    PTY reached its end, rows and columns, the next connection id, how long
    the jar has had no owner (an option, in milliseconds), the foreground
    group, whether it ever had an owner, the token, and the owner's key/value
    pairs (a count, then pairs);
  - the connections (a count, at most 200): each one's id, role, cursor (a
    flag, then a sequence number and an offset), whether it was told of the
    exit, and the foreground group it was last told.

  Lengths and counts are u32, and an option or a flag is a byte, `0` or `1`,
  with an option's value after a `1`. The socket's path and the program's
  directory are bytes, as the start gave them, and need not be UTF-8: every
  decoder takes any bytes there. The program's arguments and the owner's
  pairs are UTF-8 text.

### Meeting another version

Each direction has one rule:

- **A later spyc, a version-1 jar.** Its `hello` names its own version; the
  welcome answers 1, and the connection speaks version 1. When it needs what
  version 1 lacks, it asks the jar to upgrade.
- **A spyc, a `spyc-jar` beside it of another release** (a package upgraded
  while spyc runs). spyc starts every jar from its own store copy, made and
  checked when spyc starts (decision L), so this arises only where the store
  can't be used. The start names `--wire N`; a jar that doesn't speak it
  exits with 75 before anything starts, and spyc fails the tab and offers,
  once a session, to run tabs without jars: it never runs the program another
  way unasked (decision 6 of the production plan). A jar speaks every version
  from 1 to its own unless a release says it stopped.
- **An older spyc, a newer jar** (a downgrade). The jar welcomes the older
  version if it still speaks it, and otherwise refuses with reason 3; spyc
  then marks the tab detached and starts nothing. A jar can't be upgraded back
  down when the newer jar writes a blob version the older binary doesn't
  read: the older binary's validator refuses it (reason 6), and the jar runs
  on. Otherwise the older binary accepts it and the upgrade completes.
- **Across an upgrade,** every connection keeps the version it was welcomed
  at: the new image speaks each the version it was welcomed with.

CI holds both directions to these rules with a jar built to differ: this
source with `--features differ`, which speaks wire version 2, writes a
version-2 handover blob (version 1 with a mark after it) and reads both, and
sends after each welcome an ancillary frame version 1 doesn't know.
`tests/jar_differ.rs` upgrades a version-1 jar into it, the program and the
version-1 connection running on, the frame skipped, and a newer `hello`
welcomed at 2; and it has the jar built to differ refuse a downgrade (reason
6) and run on. `make test` builds it apart (`make test-jar-differ`), so the
feature never reaches a build's own jar.

### Upgrading: where each check runs

A released jar can't be fixed, so whatever its image does **during** an
upgrade is fixed for every upgrade from it, whether or not it is on the wire.
Each part of the upgrade is placed by where its code runs (decision L):

| Where it runs | Ships | Parts |
|---|---|---|
| **The old image,** the jar being upgraded | In the first release that ships a jar; it can't be added later | 1–9 below |
| **The new image,** the binary named in `upgrade` | With whichever release is first an upgrade's target; doesn't gate the first release | preventing, containing, then recovering |
| **spyc** | Whenever | the store's contents and when spyc asks for an upgrade |

**The old image,** in the first release:

1. **One file, in the store.** A binary `upgrade` names that is already an
   entry of the jar's own store (`<store>/<entry>/spyc-jar`) is used as it
   is, so one without its execute bits is rejected (reason 6). It is refused
   (reason 6), never copied, when its folder or its file is a link or isn't
   this user's, or when others can write the file. Any other file is copied
   in once (into the
   store, or into the copies directory for a jar with none; part 8), under a
   unique private name, and written whole: to a temporary name there,
   synced, made `0555`, then renamed into place, whatever the named file's
   execute bits. So a named file outside the store is copied, made
   executable, run as its own validator, and run as the jar only if that
   validator accepts the handover. A copy an upgrade made and answered busy
   with is kept, and the next request naming the same path runs it when it
   is still that file's copy: an entry of the store, or of the copies
   directory, that is this user's and `0700`, its file one nobody can write,
   holding the same bytes as the named file now. Any other request, or any
   other answer, removes it. The jar then validates, holds and `exec`s that
   one file and never looks the named path up again. A relative path is refused (reason 8). The jar
   hashes nothing: spyc names the entries it writes, and S3 always names
   one, so a jar copies only when someone names a path by hand.
2. **A proof line.** The validator must print it; exiting 0 without it is a
   refusal ([the command lines](#what-freezes-for-good)).
3. **The previous image.** `resume-handover` is given the path of the image
   that `exec`ed it: the file it ran from, a store entry for any jar spyc
   started from the store.
4. **One deadline for the validator.** The first 4,096 bytes of its standard
   error are read, under the same deadline as its exit; one that waits for
   much more to be taken runs out of time. A validator that runs out of time is killed
   with its whole process group, not only the direct child. Each timer is
   sized by what its expiry costs: the first validation, while the program
   is served, has 30 seconds; the parked one has 5. The new binary's copy
   and the validator's first start have 30 seconds of their own, before the
   first validation's; the parked validator's start, and the holder's, are
   inside their deadlines. One a file system that hangs holds makes the
   upgrade busy (reason 5), and while it still runs, every request is busy
   and starts nothing. Running out of time makes the
   upgrade busy (reason 5), never rejected.
5. **One deadline for the flush.** A connection's last frames before the
   handover get one deadline for the whole flush, not one for each write.
   The owner's go first. An owner that can't take them in time keeps them
   and its connection, and the upgrade is busy (reason 5): its lease is in
   the blob, so it can't stay behind. A reader that can't is closed and
   stays behind.
6. **A `build`.** `describe` names the store entry a jar runs from: its
   directory's name, which for an entry spyc wrote is the jar's version and
   the first 12 hex digits of the SHA-256 spyc computed, so two builds at one
   commit differ. `commit` beside it gives
   the git commit, for people to read.
7. **Validating twice.** First while nothing is parked, on a blob taken then:
   that pays a new binary's first-run cost (about 260 ms on macOS for a new
   file) and refuses a binary that isn't a jar, with the program still being
   served. Then again on the real blob, while parked. Validating only a blob
   taken before parking isn't enough: snapshots, acknowledgements and the
   token change between the two, not only the log, so "the same binary
   validated the same bytes" would stop being true.
8. **The store's layout.** A jar's store is the directory two levels above
   the file it runs from (`<store>/<entry>/spyc-jar`), and only when that
   directory holds the marker file `.spyc-jar-store` and is the user's,
   `0700` and not a link. A jar that isn't running from a store (tests,
   `cargo run`, a state directory that can't execute) has none: it keeps its
   copies, written the same way, in its copies directory, `jar-bin`, a
   `0700` directory beside its socket. A copies directory of this user's
   that others could reach is closed again (`0700`); one that isn't this
   user's, or is a link, refuses the upgrade (reason 6), naming the
   directory.
9. **The lock crosses the `exec`.** The descriptor of the jar's lock (R32b)
   is close-on-exec until the upgrade's `exec`, which it crosses, so the
   lock is held at every moment of the handover and the new image holds it
   without knowing which descriptor it is. It is an `fcntl` lock, which
   belongs to the process: the program, a validator and a holder never hold
   it, whatever they inherit. A new image never opens the lock file while
   it holds the lock, since closing any descriptor of the file would let go
   of it; it makes the file again only once the file is gone.

**The new image,** in this order: **prevent** (the store and the proof line,
above), **contain** (`catch_unwind` around decoding and starting, a held mode
that keeps the PTY and its connections when the jar can't resume, and ending
the holder at once rather than leaving it to wait), then **recover** (the
switch back to `PREVIOUS`). Only the switch back's argument ships now (part
3). Nothing here salvages a jar part by part, as vtmux's resume does.

**Contain, as built.** A new image ends the holder as soon as it has its
descriptors and the blob, or knows the blob won't come. One that fails
anywhere after the `exec`, by an error or a panic, holds what crossed:
receiving its descriptors, reading the handover's head (then it can't know
the holder, which goes once the jar does), reading the blob, decoding it or
starting from it. Whatever descriptors came are held:

- The PTY's master stays open and is drained, so the program runs on and
  never blocks on a full terminal. What it prints is dropped.
- Each connection that crossed gets `refused` with reason 7 and a `why`,
  which is the requester's answer in place of `upgraded`. After that it has
  `ping` and `describe` answered, and anything else refused with reason 7.
- A new connection may look the jar up. Its `describe` has a `held` field
  saying why, beside `id`, `jar`, `build`, `commit`, `pid`, `program_pid`
  (the leader of the PTY's session, the program), `record` (the path of the
  jar's record) and `drained`. A client takes the program's pid from
  `program_pid` (`0` when the jar can't tell), not from the lookup's `welcome`,
  whose pid, head and base are 0 as built.
  Any other role is refused with reason 7, since nothing can attach.
- The jar ends with its program. Once no connection that crossed is left,
  it ends the program as a closed terminal would (`SIGHUP`, then `SIGKILL`
  after 2 seconds), removes its socket and goes.

No frame or blob changes for any of it.

The store, the jar's copy and what each of them closes are in
`docs/archive/JAR_PRODUCTION_PLAN.md` → "The jar binary store".

### The rest of version 1

Every other kind changes by capability, or after an upgrade. The version moves
only for a change no capability can express.

- **A payload grows only at its end.** A fixed payload is read field by field
  and whatever follows its last field is ignored: a later jar's `welcome` can
  list its capabilities there, and a version-1 jar's lists none. A payload
  whose last field runs to the end of the frame (`input`, `reply`,
  `set_info`, `upgrade`, `output`, `refused`, `upgraded`, a snapshot) can't
  grow, so a change to one is a new kind.
- **Who may send what.** A lookup: `describe` or `ping`, once. The program:
  `describe`, `ping` and `detach`. A reader: those but `detach`, and `replay`,
  `fetch_snapshot` and `upgrade`. The owner: everything but `detach`. Anything
  else is refused with reason 4.
- **The program** is the jar's own child, known by the pid the kernel records
  as it connects, and needs no token. It hears `attached` when an owner
  connects (at once, if one is there when it connects) and `detached` when the
  owner goes. Its `detach` ends the owner's connection once everything the
  program printed before has gone out on it, so its last words (its terminal
  restored) reach the client.
- **What a jar refuses at once** rather than store and fail on later: a
  snapshot past what the program printed,
  and a signal once the program has ended, unless a process it left still
  holds its terminal: on Linux such a process keeps the terminal open, and
  the signal goes to every process group of the program's session that
  holds it. The program's `exited` is sent once it is reaped and its
  terminal has nothing left to read, without waiting for end-of-file. A
  signal's number, in `exited`, in a description's `exit` (`signal N`) and
  in the record, is the jar host's own: one signal can have another number
  on another system.

| Kind | Name | Payload |
|---|---|---|
| 1 | `hello` | version (u16), role (u8), the token's length (u16), the token, capabilities |
| 2 | `input` | bytes for the program |
| 3 | `resize` | rows, columns, pixel width, pixel height (u16 each) |
| 4 | `ack` | offset (u64) |
| 5 | `replay` | from (u64); a connection gets no `output`, `resized`, `gap`, `foreground` or `exited` before its first |
| 6 | `signal` | i32: 1 interrupt, 2 terminate, 3 kill, 4 stop, 5 continue, 6 hang up (any other: reasons 8 and 9) |
| 7 | `store_snapshot` | format (u16: 1 binary, 2 VT), offset (u64), rows and columns (u16), the snapshot |
| 8 | `fetch_snapshot` | none |
| 9 | `ping` | n (u64) |
| 10 | `ack_exit` | none |
| 11 | `reply` | bytes answering the program's query (R15) |
| 12 | `upgrade` | the new binary's path |
| 13 | `describe` | none |
| 14 | reserved | was `release`, cut before version 1 shipped; never given to another kind, and read as a kind version 1 doesn't know |
| 15 | `set_info` | the key's length (u32), the key, the value (R18) |
| 16 | `detach` | none; from the program only |
| 64 | `welcome` | version (u16), the program's pid (u32), head and base (u64), rows and columns (u16) |
| 65 | `output` | offset (u64), bytes |
| 66 | `resized` | offset (u64), rows and columns (u16) |
| 67 | `gap` | from and to (u64) |
| 68 | `snapshot` | `0`, or `1` and a snapshot as in `store_snapshot`: every one held, then `0` |
| 69 | `pong` | n (u64) |
| 70 | `exited` | code (i32), whether a signal ended it (u8) |
| 71 | `refused` | the reason (u16), then why, as text |
| 72 | `unsupported` | the kind (u8) |
| 73 | `foreground` | the foreground process group (u32) |
| 74 | `upgraded` | the new build, as text; the one kind that isn't critical |
| 75 | `description` | pairs, each a length (u32) and text: the key, then the value |
| 76 | `attached` | none; to the program |
| 77 | `detached` | none; to the program |

Kinds 240 to 254 are never given to a released kind: they are for kinds a
test build of a jar names, such as the note a jar built to differ sends
(254).

A version-1 jar describes itself with `id`, `instance`, `created`, `jar`,
`build` (the name of the store entry it runs from, which for an entry spyc
wrote is `<version>-<hash>`, `<hash>` the first 12 digits of its SHA-256 in
lowercase hex; decision L), `commit` (the git commit
it was built from, when its binary knows it), `pid`, `program`, `program_pid`
(`0` while a jar whose start has a hold waits for its first owner;
decision M),
`cwd`, `size`, `overflow`, `linger`, `record` (the path of the jar's log
of how it failed, `<socket>.log`: why it ended, if not well, a panic in
any of its threads, which ends it with code 101, and how its program ended,
its exit code or the signal that ended it and whether that dumped core; a
jar that ends well removes it; its lines are in "A jar's record" below),
`exit_linger` (how long an ended program's output and exit wait for an
owner: `<N> ms`, or `until read` for a capture's), `owner`,
`owner_pid` (the process at the owner's end of the socket, when there is one;
over a forwarded socket, the forwarding process), `log`, `snapshots`, and
`exit` once its program has ended, then every pair its owner set (spyc's `is`,
`command`, `pane_id`, `label`, `agent`, `project`, `project_home`,
`owner_mcp` and `owner_spyc`, and `terminal`, which an attach client sets as
it connects and which stays after it goes: `ssh` when `SSH_CONNECTION` is in
the client's environment, else `local`). A jar of #2182's build or later also gives,
after `size`, where its program is now and what runs in front of it:
`program_cwd`, `foreground_pid` (the process group in front),
`foreground_command` and `foreground_cwd` (that group's leader's command line
and directory), each empty when unknown, as it is everywhere but Linux and
macOS.
`owner_spyc` is which spyc owns the jar in that spyc's own word,
`PID#INSTANCE@HOST`: over an ssh forward the jar's peer is sshd, so
`owner_pid` names no spyc, and a spyc goes by `owner_spyc` when the owner
gave one and the jar gives #2182's keys (an older jar keeps the word after
its owner goes). Two spycs with one pid on one host are two owners by their
instance (owner ruling 77); a word from a spyc before that ruling,
`PID@HOST`, is known by its pid and host. The jar forgets
`owner_mcp` and `owner_spyc` when its owner goes. What each gives a process without the token, and what spyc does
with it, is in `SECURITY.md`, "What a jar tells anyone who asks". Among them the
jar sets `owner_left` as its owner leaves, before it closes the connection:
`detached` when the program asked (`detach`), `silent` past the deadline
(R21), else `closed`. An owner that connects clears it, so a client that sees
its connection close can ask why. The jar also keeps `kitty_owner`: the
process group that was in front when the kitty keyboard flags in force went
on, read from the program's output as libghostty-vt reads it (a stack per
screen, pushed, popped and set), absent when none are on. A spyc taking the
pane back reads it rather than take the group in front for their owner
(review G8h). It crosses an upgrade as every pair does, and a new image keeps
it until the program next changes its flags.

The keys spyc reads from a description freeze with the grammar of their
values (review H9): `instance` (the jar's own, 16 lowercase hex digits:
a spyc that runs in its own jar takes it as its own instance, the one its
`owner_spyc` names it by, in `src/pane/jar/take.rs`, `in_own_jar`), `owner`
(`connected`, `none`, or `none for N s`), `owner_pid` and `program_pid` (a pid in decimal; `owner_pid` empty with no
owner), `pid` (the jar's own, in decimal), `created` (when the jar started,
in whole seconds since the epoch, in decimal), `exit` (the code in
decimal, or `signal N`),
`build` (one store entry's name, or empty), `owner_left` (`closed`,
`detached` or `silent`), `cwd` (the program's directory as started),
`linger` (`until an owner returns`, or `N ms`), `record` (the path of the
jar's record, `<socket>.log`), `log` (always there; its value is for people
to read, and spyc shows it as it is), `kitty_owner` (a process group in
decimal, absent when no kitty keyboard flags are on), whether
`program_cwd`, `foreground_pid`, `foreground_command` and `foreground_cwd`
are there (a jar that gives all four forgets `owner_spyc` with its owner,
so spyc takes it at its word), and the pairs spyc sets and reads back as
set: `is`, `label`, `command`, `agent`, `project`, `project_home`,
`pane_id`, `terminal`, `owner_mcp` and `owner_spyc` (`PID#INSTANCE@HOST`:
the owner's pid in decimal, its instance as 16 lowercase hex digits, its
host last; or
`PID@HOST` from a spyc before owner ruling 77), the last two gone with their
owner. `tests/jar_process/describe.rs` pins them.

**Not frozen:** which of its version's flags a start passes after `--wire`,
and their values (the token, 16 bytes or more, is on standard input, which
then closes); the optional fields a later build appends after the last
argument, which a version-1 jar ignores; where spyc keeps tokens; and the
wording of a description's other values, `program` among them (the
program's arguments joined by spaces, which spyc shows and decides nothing
by: owner ruling 77), and of a refusal's text, which are for people to read.

Version 1's start flags from #2182, for a jar started on another host through
`ssh host spyc-jar …`:

- `--env`: the program's environment follows the start's arguments, as a
  count, NUL-ended, then that many `KEY=VALUE` fields, each NUL-ended, set on
  the program over the jar's own (sshd's, through ssh). `SPYC_JAR_SOCKET` is
  the jar's to set, and `COLUMNS`, `LINES`, `NOTIFY_SOCKET`, `LISTEN_FDS`,
  `LISTEN_PID`, `LISTEN_FDNAMES` and `INVOCATION_ID` never reach the program,
  by this flag or from the jar's own environment. Without the flag the fields after the arguments are read
  past, as before.
- `--detach`: the jar starts in a session of its own and the command exits
  once the jar holds its lock and listens, having printed one line,
  `ready PID INSTANCE` (the jar's pid, and its instance as `describe` gives
  it) or `failed WHY`. It exits 0 when ready, else 1. It prints nothing
  while the jar waits for its lock, which a reader stopped in its look at it
  holds for as long as it is stopped: how long to wait is the starter's to
  say.

After the arguments, or the environment with `--env`, a start may say what
the jar holds (#2230): a count, NUL-ended, then that many keys and values,
each NUL-ended, set as an owner's `set_info` would set them, before any owner
comes. A `!` capture's start says `is`, `command` and `label`, so a spyc that
ends before its loop tells the jar still leaves the jar named. A start that
carries none, or pairs that don't read, holds nothing told; a jar of an
older build reads past them.

`spyc-jar probe SOCKET` prints `held` while a jar holds the socket's lock
(R32b), `free` when its lock file is there and no jar holds it, as after a jar
was killed, and `none` where there is no lock to read, which concludes
nothing: no jar ran, one ended, well or not, and removed it, or a cleaner took
a live jar's, which puts it back (R32b). It
asks the lock, never a clock or the socket, so a busy jar reads as one.

### A jar's record

A jar writes why it failed, and how its program ended, to its record,
`<socket>.log` beside its socket, private to its user (`spyc_jar::record`).
Each line is:

```text
<secs> spyc-jar <version> pid <pid> <kind>: <text>
```

`<secs>` is the time in seconds since the epoch, `<version>` the jar's,
`<pid>` the jar process's, and `<kind>` one of:

| Kind | What its line says |
|---|---|
| `failure` | Why the jar failed: it ended other than well (`ended with code N: why`), one of its threads panicked, it didn't start, an upgrade's new image holds its program, or it couldn't learn how its program ended (`its program, pid N, couldn't be reaped: e`). |
| `program-end` | How its program ended: `its program, pid N, exited with code C`, `was ended by signal S` (with `, dumping core` when it did), or `ended with status 0x…` for a status that is neither. |
| `note` | Something happened and the jar ran on, such as an upgrade it refused. A reader may show it as context, never as why a jar ended or failed, and decides nothing from it. |

A note of several lines, a panic's message, takes a line each, every one with
the header. A line's text holds at most 4 KiB; a longer one is cut at a
character's edge and ends in `…`. A line a writer cut short (a jar killed
mid-write, a full disk) is ended before the next line is added, so it never
runs into the next one. The text is for people: a reader decides by the kind,
never the wording, and cleans the text before showing it, as it does a
refusal's.

A reader takes the whole record so. The jar failed when any line is a failure,
and the last failure's text says why. Else, when any line is a program-end, the
jar went after its program ended, as the last one says. Else the record decides
nothing, and the reader shows its last line that isn't blank, if it has one. A
line a reader doesn't know, a kind a later jar adds, a header with no kind, or
a line with no header, decides nothing: it stays in the file, and is shown only
in that last case. A jar that ends well removes its record, and past 64 KiB a
record drops its older half, whole lines at a time. For example, a panicked
jar's record, then a held jar's:

```text
1796530349 spyc-jar <x.y.z> pid 8358 failure: thread jar-input panicked at crates/spyc-jar/src/threads.rs:130:5:
1796530349 spyc-jar <x.y.z> pid 8358 failure: a panic in jar-input, as SPYC_JAR_PANIC asks
1796530349 spyc-jar <x.y.z> pid 8358 failure: ended with code 101: thread jar-input panicked
1796530349 spyc-jar <x.y.z> pid 8357 failure: the upgrade's new image holds its program: a decoding fault, as asked
1796530349 spyc-jar <x.y.z> pid 8357 program-end: its program, pid 8360, exited with code 0
```

None of this is in "What freezes for good": a later jar may add a kind,
which an earlier spyc shows and decides nothing from. A spyc reads the
records of every jar it can upgrade.

### A jar's time limits

A jar is gone when its lock says so (R32b, `spyc-jar probe`); no wait decides
it. A client that gives up waiting on a jar sooner than the jar can be silent
still costs something: it ends a connection, leaves a tab detached, or fails a
start. So a version-1 jar publishes the limits a client may rely on, in
`spyc_jar::limits`, and spyc asserts its own waits against them when it
compiles:

| Limit | Value | What it bounds |
|---|---|---|
| `PARKED_AT_MOST` | 15 s | The longest a jar reads nothing and answers nothing, parked for an upgrade: reaching the park (3 s), the flush (1 s), the parked validation (5 s, its output included), the second for that output again (a margin: the jar reads it inside the 5 s), and the holder's answer (5 s). It is their sum in `upgrade.rs`, so a longer step moves it. Frames queue meanwhile and are read after. The `exec` itself is the system's and no clock of the jar's bounds it. After it, the new image reads the blob for as long as the holder's end of the pipe is open, which no clock of the jar's bounds either, then ends the holder with `SIGKILL`, so a holder that ignores `SIGTERM` can't hold it (review finding A6). The exception: a holder that stays alive and sends nothing parks the jar for as long as it does. A stopped one is sent `SIGCONT` and goes on; one the person ends leaves the program held. |
| `UPGRADE_AT_MOST` | 76 s | The longest a jar's own clocks let it take to answer an upgrade it refuses, and to reach the `exec` of one it carries out: the new binary's copy and first start (30 s), the first validation (30 s) and its output (1 s), while the program is still served, then `PARKED_AT_MOST` (15 s). It doesn't bound what has no clock of the jar's: the `exec` itself, which is the system's; the new image's take-over until it sends `upgraded`, which is the new binary's code (its read of the blob lasts while the holder's end of the pipe is open); and the jar's own work between steps (encoding the blob, starting threads), which takes no wait. A requester waits past it, with a margin for those: spyc waits 10 s more (`UPGRADE_WAIT`), and `spyc-jar upgrade` as long. |
| `OWNER_DEADLINE` | 10 s | How long a jar goes without hearing from its owner before it ends the owner's lease, unless `--deadline-ms` says otherwise. An owner pings more often. |
| The start's hold | as the start says | How long a jar holds its program for a first owner (decision M), and then ends, having started nothing. A starter waits for its answer while the jar runs. |

Every time constant in the jar is classified by what running out costs, and
every step that parks the jar is part of `PARKED_AT_MOST`, which a test of
spyc's checks. spyc's waits that end a connection, leave a tab detached or fail a start
outlast `PARKED_AT_MOST`: the owner connection's write stall (20 s), an
adoption's wait for its welcome (20 s), and a restart's wait on a last jar
that doesn't answer or hasn't gone (20 s, a minute more when its socket has
gone), which fails the start, `[not started]`, and `^a R` tries again.
It pings every 2 s, inside `OWNER_DEADLINE`. Shutdown's shorter wait ends in
nothing that can't be undone: it waits 2 s for an exit report, then leaves the
jar to end its program alone.

### Fixtures

One frame of each kind, as the spike's test pins them:

```text
hello (owner)    000000170180000101001030313233343536373839616263646566
hello (lookup)   0000000701800001030000
input            0000000502806c730d
resize           0000000a03800028007800000000
ack              0000000a04800000000000001000
replay           0000000a05800000000000000000
signal           00000006068000000001
store_snapshot   00000012078000020000000000000006000200036869
fetch_snapshot   000000020880
ping             0000000a09800000000000000007
ack_exit         000000020a80
reply            000000060b801b5b306e
upgrade          000000080c802f62696e2f6a
describe         000000020d80
set_info         0000000c0f8000000002697370616e65
welcome          0000001c40800001000010e1000000000000007d0000000000000064001e0064
output           0000000c418000000000000000646869
resized          0000000e42800000000000000066001e0064
gap              00000012438000000000000000000000000000000064
snapshot (none)  00000003448000
snapshot (some)  0000001344800100020000000000000006000200036869
pong             0000000a45800000000000000007
exited           0000000746800000000f01
refused          00000006478000016e6f
unsupported      00000003488063
foreground       00000006498000001092
upgraded         000000044a006232
description      000000104b800000000269730000000470616e65
hello (program)  0000000701800001040000
detach           000000021080
attached         000000024c80
detached         000000024d80
```

The sample blob (`handover::sample_blob`): a program `/bin/sh -c 'echo hi'` with
an owner and a reader connected, four events in its log, both snapshot forms,
and an exit not yet collected:

```text
535059434a41524800010000001a2f746d702f737079632f6a6172732f73616d
706c652e736f636b00000003000000072f62696e2f7368000000022d63000000
076563686f20686901000000042f746d70002800780000000000400000000000
00001000000000000000002710000000000000ea600100000000000493e01234
56789abcdef0000000006aee4480000010e10000000000000007000000000000
007d000000000000006400000004000000000000000300000000000000006400
00000668656c6c6f20000000000000000401000000000000006a001e00640000
00000000000500000000000000006a00000007776f726c640d0a000000000000
00060000000000000000710000000c1b5b316d626f6c641b5b306d0100000000
00000002000000000000006e000000020001000000000000006a001e00640000
00030102030002000000000000006a001e0064000000091b5b4868656c6c6f20
0100000000000001001e00640000000000000004000000109201000000103031
323334353637383961626364656600000001000000096f776e65725f6d637000
0000122f746d702f737079632f6d63702e736f636b0000000200000000000000
0201010000000000000007000000000000007d00000010920000000000000003
02000000000000
```

## How the protocol grows

- **Capabilities in the `hello`.** Each side lists what it supports. The version
  number moves only for a change no capability can express.
- **Critical and ancillary messages.** Every message carries a flag, as PNG
  chunk names do. A jar that doesn't know an ancillary message ignores it. One
  that doesn't know a critical message answers "unsupported" and keeps the
  connection open.
- **Messages are length-prefixed,** so an unknown one can always be skipped.
- **Every released jar stays a test fixture.** CI runs each against the current
  spyc, and a fuzzer runs over the parser.
- **R33 is the fallback.** When a change can't be additive, the jar upgrades
  itself.

## Decisions for the owner

Open unless marked decided:

- **A. Decided: the decision log replaces the daemonized monolith** with a
  jar per pane (2026-11-12). `ROADMAP.md` → "The 3.0 horizon: Slow Cooker
  (durable sessions)" described one headless spyc and "One attached client at
  a time", and `docs/COMPETITIVE_REVIEW.md` kept "resilient autosave, not a
  daemon" as spyc's answer to herdr. Both now describe the jar: one owner per
  pane with read-only readers, remote over SSH, and spyc still one process.
- **B. Decided: spyc outlives its terminal.** Detaching never leaves a pane
  jar without an owner, so MCP, the hooks' target and the scope registry stay
  up while you're away, and a jar is ownerless only after a crash. Moved to
  later as a result: R10 (timestamps, the recap from the jar) and R12b
  (`block` and `spill`); R32a's linger now covers crash windows only. The
  shape is decided too, after stage 2b: **shape 2, spyc in its own jar,
  entered lazily** ([How spyc outlives its terminal](#how-spyc-outlives-its-terminal)).
  A separate MCP daemon was considered and rejected: the
  MCP tools are a view onto the Model, and splitting the Model in two would
  need a protocol between the halves.
- **C. Decided: no standalone tool.** dtach, abduco, shpool and zmx already
  keep a shell alive; this jar earns its place through spyc (snapshots, the
  owner role, MCP routing, project moves). It is built in spyc's repository as
  its own crate and binary and shipped with spyc. Its protocol stays private,
  so U10 (jars started with no spyc) is out of scope. The crate boundary keeps
  publishing it possible later.
- **D. Decided: the owner and a read-only reader in v1; the rest later.** A
  reader watches and describes; `spyc --jars` and an upgrade request already
  use one. The keyboard lease, taking over, labels and refusing input (R16,
  R23 to R25) are later, since a jar gains them by upgrading itself (R33), so
  the spike's stage 5 isn't built.
- **E. Decided: no `unsafe` in the jar.** The review asked whether `fork`, `setsid` and a
  controlling terminal need it. **Stage 3 built the jar with none**, and
  without `portable-pty`: rustix opens the PTY, and the program starts through
  `spyc-jar pty-child`, which calls `setsid` and `ioctl_tiocsctty` and then
  `exec`s it, all safe calls. An upgrade's descriptors arrive as `SCM_RIGHTS`,
  which hands them over as owned descriptors; adopting inherited descriptor
  numbers instead would need `unsafe`. That is also why an upgrade's sockets
  are kept alive across the `exec` by a holder process (R33) rather than by
  inheriting them: inherited copies would then have to be closed by number.
  **Decided: no `unsafe` in the jar.** It depends on `anyhow`, `rustix`,
  `nix` (a peer's user, R26, among others), `unicode-width` and `signal-hook`,
  and on macOS `sysinfo`; `aes-gcm` went with R19's seal
  when the holder took the blob (decision K). Decision L's store adds
  none: spyc hashes and names the entries, and the jar never hashes.

- **F. WebSocket for the browser, next to SSH.** The decision log says remote
  support rides SSH rather than a custom protocol. A WebSocket transport for
  the browser adds a transport rather than a protocol, but it is still a
  change to that entry.

- **G. Decided: a spyc that loses its lease takes it back** when the jar is
  free, and marks the pane detached when another spyc holds it. The same
  reconnect serves a dropped connection (stage 2 found a resumed spyc showing
  a stale pane instead). Built before the freeze: a spyc stopped past the
  deadline takes its jar back on `SIGCONT` and replays what the program
  printed meanwhile; when another owner took the jar, its tab reads
  `[detached]`, and closing that tab leaves the program running.
- **H. Decided: a jar refuses to start when it can't leave its session**
  (`setsid` failing, as for a process group leader), rather than run in an
  indeterminate state that would die with its terminal.
- **I. Decided: every pane keeps both snapshot forms** (R17b to R17d). Stage 2
  found that a crash followed by a build change leaves a pane empty when the
  jar holds only a binary snapshot. A policy by kind of jar (binary only for
  agents, portable too for shells) was weighed and rejected: a tab's kind
  isn't fixed, since an agent can be started from a shell, and the owner wants
  no case where the way someone launched an agent costs them their history.
  The measurement made one rule affordable: the portable form costs the
  pane's own thread about 40 ms at a full scrollback, off the parser's lock,
  and is smaller than the binary form for real output (2.2 MB against 4.2 MB
  for an inline agent). spyc's outer jar is the exception: it holds no engine
  and stores no snapshot, and spyc repaints on attach.

- **J. Decided: a lookup needs no token.** R30a's proxy asks as a lookup,
  which may only describe and ping ([threat model](#threat-model)). The
  alternative, a second credential that opens only the lookup, gives the
  agent something to hold and leak for no gain: what it would protect is
  already readable. Since the review a lookup asks one thing and is closed,
  so tokenless connections can't pile up or hold an upgrade off.
- **K. Decided: version 1 reopens for the review** (2026-11-12). An external
  review found three things the frozen surface needed: a rule for each
  direction of version skew, with `welcome`, `unsupported`, a lookup's
  `describe` and the start's `--wire` frozen too; a reason on `refused`; and
  the blob carried by the holder through a pipe, not sealed in a file (the
  owner adopted this one). The attach and detach events for the program came
  with them, since the signal and size change they replace failed on macOS.
  Its other findings belong to production (`JAR_PRODUCTION_PLAN.md`
  is revised for them). Version 1 froze again with the changes, on the
  owner's word, the same day.
- **L. Decided: version 1 reopens for the upgrade step** (2026-11-15). A
  review of vtmux's live upgrade, which `exec`s a new image under running
  panes as R33 does, led to probes of the production jar on macOS. Two
  measured cases end the program the upgrade exists to keep: `fake`, a
  binary that validates and holds but can't resume, and `swap`, a file
  replaced at the named path while the holder starts. Each time the jar was
  lost, its program got `SIGHUP`, and the reader saw nothing for 30 seconds,
  then end-of-file. A third probe found the validator's exit status proves
  nothing: `/usr/bin/true` passes it, and is stopped only because it never
  answers the holder's handshake. And on macOS a jar can't name its own image
  once an install replaces it: `current_exe()` and the kernel's
  `proc_pidpath` both give the path, and the path holds the new file, so a
  first upgrade has nothing to switch back to. The decision has three parts:
  - **Sort by where the code runs, not by wire or not wire** (the table in
    [Upgrading: where each check runs](#upgrading-where-each-check-runs)).
    Nine parts run in the old image and so ship in the first release,
    the store's layout and how the jar writes a copy among them.
  - **spyc keeps a store of jar binaries** by content hash, under its state
    directory, and starts every jar from it (`docs/archive/JAR_PRODUCTION_PLAN.md` →
    "The jar binary store"). A jar's store is the directory two levels above
    the entry it runs from, when a marker file there says so, so neither the
    start's flags nor the blob need to carry it. The jar never hashes: spyc
    names the entries, and a jar given any other path copies it in under a
    unique private name.
  - **Not refrozen in the same change.** Version 1 freezes again once the
    store's design has merged, `fake` and `swap` pass, and the jar built to
    differ passes in both directions (`docs/archive/JAR_PRODUCTION_PLAN.md` →
    "Refreezing").

  No frame's bytes change and the blob keeps its layout: the parts change the
  upgrade's command lines, `describe`'s pairs, and what the old image does.
- **M. Decided: a pane's jar starts its program when its first owner
  connects.** Answering a program's start-up probes from the first replay
  was weighed and rejected: if spyc dies between starting a jar and
  attaching, the next spyc's first replay is stale, and a reply to a probe
  that has already timed out reaches the program as typed input. Claude Code
  and agy probe once, with about two seconds to answer (read from their
  binaries, not measured in a pane), so a probe asked before any owner was
  there loses them for good. So the start's hold (a flag,
  `--start-on-owner MS`, until the start moved to standard input) holds
  the program until the first owner's `hello` is accepted, and a jar whose
  first owner doesn't arrive within `MS` milliseconds exits without having
  started anything. The wait is its own setting, not the owner's liveness
  deadline, so a short deadline doesn't shorten it. The program starts
  before that owner's `welcome` is sent, so the `welcome` always carries a
  real pid; until then `describe` gives `program_pid` as `0`. It is a flag,
  not the default: spyc's outer jar has to start its program with nobody
  attached. Which of its flags a start passes isn't frozen, and an upgrade
  isn't accepted before the program has started (reason 5), so the blob
  always has a program to describe.
- **N. Decided: version 1 freezes again** (2026-11-24). The conditions in
  `docs/archive/JAR_PRODUCTION_PLAN.md` → "Refreezing" all hold on `main`:
  - the store's design has merged (`src/pane/jar/store.rs`);
  - `fake` and `swap` pass, the program surviving each
    (`tests/jar_process/upgrade.rs`);
  - the jar built to differ passes in both directions: a version 1 jar
    upgrades into it, and it refuses a downgrade with its program running
    on (`tests/jar_differ.rs`, run by `make test`).

  `tests/wire_v1.rs` still pins every frame and the sample blob byte for
  byte, unchanged since the codec merged. What the first released jar does
  in an upgrade's old image is fixed for every jar it starts. From here a
  change arrives as [How the protocol grows](#how-the-protocol-grows) says:
  a capability, an ancillary message, or, for what neither can carry, a new
  version that a version 1 jar upgrades into.

Smaller ones: the keyboard's idle gap (about a second is proposed); `spill`
stays opt-in; R29, status for readers.

## Open questions for the review

- Is there a use case missing from the table, and what does it need from the
  jar?
- Which v1 requirement could be dropped without a breaking change later, and
  which **later** one couldn't be added as a capability?
- Does anything here assume Linux or macOS in a way that breaks on the other?

## Sources

- [coder/ghostty-web](https://github.com/coder/ghostty-web), and its
  [0.4.0 README](https://cdn.jsdelivr.net/npm/ghostty-web@0.4.0/README.md)
- [Restty](https://gh.r-mj.com/wiedymi/restty)
- [Vercel's wterm](https://p.codekk.com/detail/typescript/vercel-labs/wterm)
- [dtach](https://dtach.sourceforge.net/), the stand-in for stage 0b
