# The jar: requirements

Part of [the jar's overview](../../JAR_PROTOCOL.md): the principles, the use
cases, a verdict for each requirement and what a jar never does. A decision
named here by its letter is in [decisions.md](decisions.md).

A `spyc-jar` runs one pane's program, owns its PTY, and outlives spyc. A jar
started today may still be running under a spyc released a year from now, so
what it freezes has to be right from the first release. This document maps
everything a jar could be asked to do and proposes, item by item, whether
version 1 does it, leaves room for it, or never does it.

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
    `not started`, and spyc offers, once a session, to run tabs without
    jars; it never starts a program another way unasked (decision 6 of
    [`JAR_PRODUCTION_PLAN.md`](../../archive/JAR_PRODUCTION_PLAN.md), which this
    line contradicted until 2026-11-24);
  - **the new verbs** (`spyc attach`, `:detach`, sharing) cost nothing until
    someone uses them.
- **Mechanism in the jar, policy in spyc.** The jar does what it's told: how
  big the ring is, what to do when it fills, how long it lingers alone. spyc
  decides all of them.
- **The jar doesn't interpret terminal content,** with one exception: it
  follows the codes that turn the kitty keyboard flags on and off, to remember
  which program did (`crates/spyc-jar/src/jar/kitty.rs`). It keeps no screen,
  doesn't know what an agent is and stores spyc's engine snapshot as opaque
  bytes. Everything that changes often stays in spyc.
- **The jar keeps the program alive, not its tools.** spyc's MCP server, the
  socket the status hooks report to, and the scope registry all live in spyc.
  While no spyc is the owner, an agent in a jar keeps running but has no spyc
  tools and reports no status. So **spyc outlives its terminal** (decision B,
  decided): it runs on in a jar of its own, the session's, from the first
  detach ([how](lifetime.md#how-spyc-outlives-its-terminal)). A pane's jar is
  without an owner only between one spyc going and the next one taking it back,
  after a crash or for the moment of a handover. The session's own jar has none
  while no terminal is attached.
- **One program per jar.** A jar is born with its program and ends with it.
  Restarting a program, or running several, is spyc's business.
- **A jar is local and same-user, forever.** It holds a PTY, and writing to a
  PTY is running commands as its user, so it is the last thing that should
  face another user or a network. Sharing with anyone else goes through a
  separate gateway that is a client of the jars ([Sharing](security.md#sharing)). A jar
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
| U12 | **Tasks and captures** survive too: a pane demoted to a task (`demote_pane_to_task`), a `!` capture still running | Everything `PtyHost` backs today runs in a jar ([below](lifetime.md#tasks-and-captures)). |
| U13 | **Move a project between spycs:** detach one project from a spyc and attach it to another, in another terminal or over SSH | Every jar of the project changes owner, and its agents' MCP connections follow to the new spyc ([below](lifetime.md#projects)). |
| U14 | **Fork a project:** a copy of its working set, each agent's conversation forked, perhaps into a new worktree | Nothing new: forking spawns new jars ([below](lifetime.md#projects)). |
| U15 | **Share with another person,** another user on this machine or someone elsewhere: read-only by default, write only on an explicit, warned, expiring grant | Nothing: the gateway does it, as an ordinary client of the jars ([Sharing](security.md#sharing)). |
| U16 | **spyc in a browser,** from a laptop or a phone | Nothing beyond shape 2: the browser is one more attach client, through the gateway ([Sharing](security.md#sharing)). |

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
| R12b | **`block`** ([below](lifetime.md#when-the-ring-fills-with-no-owner)) for a jar that keeps its exit until read, a `!` capture's; `spill` | `block` v1, `spill` later | Decision B moved both to later: with no long ownerless stretches, they only matter if a crashed spyc isn't relaunched. The owner brought `block` back for captures on 2026-11-17, its mode following the exit linger: the start and the upgrade blob already carry it, so neither format changed, and it outlasts a `^Z`, which rewrites a capture's `is` to `task`. | U2, U12 |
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
| R17e | **A snapshot every five seconds while output flows,** as well as after a second of quiet | v1 | Decided by the owner after stage 4. Through a long stream the snapshot under a gap (R12c) would otherwise predate the stream, losing its start and any mode it changed. Each costs the pane's lock about 6 ms; the spike showed none during a 14-second stream without it, and one every five seconds with it. **A jar on another host** is sent one no sooner, and only once as much has been printed since the last as that one held, or 2 MiB if it held more, since each crosses the link whole, ahead of what is typed (the owner, 2026-12-29, #2834). A take-back replays what the jar's log holds after its last snapshot. It parses all of that at the size the tab has then, so more of the scrollback than before can be laid out for another size when that changed. Such a jar is started with `--ring` 6 MiB, so that it still keeps 4 MiB printed with no owner. One whose description says less, and a pane that changed size since, keep the five seconds. **None is sent that the link to its host hasn't shown it carries within 4 s**, 2/5 of the jar's 10 s owner deadline, which no byte changes: every tab on a host shares one ssh connection, and a larger one made each lose its lease, again after each take-back (the lead, 2026-12-30, #2834). The measure is the time from a snapshot's queuing to the pong of a ping sent just behind it, not how fast the outbox empties: ssh and the kernel take far more than a second's bytes off the socket. It counts the round trip and what waits either way, so it reads long, never short. The time between the pongs of a ping ahead and one behind read none at all on a slow link whose pongs waited behind output, and a 28 KB snapshot shown that fast let a 2 MB one go. One lost on the way counts as the whole deadline. **After one lost, or one that took longer than 4 s, one goes again whatever the measure says,** 10 minutes later, then after 40, 160 and at most every 360 while each is given up again (#2860): with a full scrollback in every tab there, nothing smaller ever comes to show that the link is fast again. On a link still too slow it can drop the tabs there once more, so the waits grow. One as large that arrives within 4 s ends that. A link that nothing has measured is tried in the same way, 10 minutes after the first one passed over, as tabs that print a lot from their start never have a small one. Before any, a take-back's fetch of the jar's snapshots stands in, and with neither 256 KiB goes. One at a time crosses on a host, and another tab's waits for it. One passed over as too large is due again as one sent is, so the jar's log, at most its `--ring`, is what a take-back replays: on a slow link that takes as long as it crosses. Past the ring, a take-back has the old snapshot, a cut and the last 6 MiB. | U2 |
| R18 | A small key/value store the owner writes: pane id, title, agent kind, session id, project, and whether it's a pane, a task or a capture | v1 | After a crash, a spyc learns what a jar is from the jar, even when the session manifest is stale. Stage 6 found it needed for a jar no session describes. Built before the freeze: spyc writes `is`, `label`, `agent`, `project` and `project_home` (and, since S2c, `command` and `pane_id`) as it opens a tab, and `suspended` as `^z` stops one, the jar keeps them when its owner goes, and after a `kill -9` of spyc, `spyc --jars` names an orphaned tab `zsh (other in work)` rather than by its launch command. | U2, U10, U12 |
| R19 | Keep all of it in memory, never on disk, except in `spill` mode. An upgrade's blob travels through the holder and a pipe, so it never touches a file | v1 | [Where the jar keeps its state](lifetime.md#where-the-jar-keeps-its-state). Until the review (decision K) the blob went through an unlinked file, sealed with AES-256-GCM because macOS has no `memfd`, so only ciphertext could reach a disk. The holder already lives across the `exec`, so it takes the blob and writes it into a pipe the new image reads: nothing touches a file on either platform, and no key or cipher is left in what freezes. | all |

### Connections

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R20 | Roles in the `hello`: **owner**, **keyboard**, **reader** ([below](security.md#who-may-connect)) | the field, the owner and a read-only reader v1; the keyboard later | The role field has to exist from the first byte. A reader that only watches and describes is v1 because `spyc --jars` and an upgrade request already use it (decision D). | U5, U6, U7 |
| R21 | The owner's lease ends when its connection drops **or** it misses a liveness deadline | v1 | A dead process closes its socket, but a hung or `SIGSTOP`ped spyc doesn't, and neither does a forwarded socket whose far end vanished. An owner that shuts its side of the connection, or closes it, has let go of its lease once the jar has read every whole frame it sent before then. An owner's connection is an ordered stream. Every whole frame the owner sent before it shut its side or closed is acted on as the owner's, in order, before that close takes effect; a partial frame at the end is dropped. A jar that can't write to an owner's connection stops writing to it; that ends neither the lease nor the reading of what the owner sends. An owner that sends nothing and doesn't close loses its lease at the deadline, though a copy of its socket lives on elsewhere (#1602). Input goes with its owner. When an owner's lease ends, the jar gives the program what it will take of that owner's input without waiting, in the order sent, and drops the rest; none of it reaches the program later, except that a jar may close a bracketed paste whose start the program was given and whose end it wasn't, the rest dropped here or never sent, by writing what is missing of its end (`ESC [ 201 ~`) before any later input. | U2, U4 |
| R22 | Cut before version 1 shipped: the owner handing its lease to a named successor with a new token (`release`). No spyc sent it; a jar changes owner with the token it has (U13). Its kind, 14, is reserved and never reused. | cut | — | U1 |
| R23 | Taking over: a connection asks for the owner's lease; the current owner is told and drops to reader | later | Decision D. | U5 |
| R24 | The keyboard lease: taken by the first input frame when free, kept while input keeps coming, freed after an idle gap the owner sets | later | Decision D. | U7 |
| R25 | A label on every connection | later | Decision D. | U7 |
| R26 | The connecting peer is the same user (`SO_PEERCRED` / `getpeereid`) **and presents the jar's token** for every role but a lookup ([threat model](security.md#threat-model)) | v1 | Same-uid alone lets any agent type into any other agent, or watch it. The spike had built neither: any process of the user could read any jar's screen, or ask it to `exec` a binary of its choosing. Built before the freeze: spyc makes 32 random bytes per jar, hands them over on the jar's standard input, and keeps them `0600` in its state directory; a jar with no token refuses to run. The `hello` carries the token length-prefixed. Its peer check came last: a jar refuses a peer of another user before reading its `hello`, by `SO_PEERCRED` on Linux and `getpeereid` on macOS (through `nix`, since rustix has it on Linux only), and on any other platform it accepts nobody. | all |
| R27 | Ping and pong, which carry the liveness deadline | v1 | R21 needs a heartbeat, and the same frames keep an idle forwarded connection alive ([Keep-alive](lifetime.md#keep-alive)). | U2, U4 |

### Events

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R28 | Tell every connection that has asked for a `replay` when the program exits or a gap opens in what it is sent, and the program's own connection when an owner comes or goes | v1 | Readers have nothing else to go on. Version 1 tells no other connection of a change of owner, and none of a stored snapshot. | U5, U6, U7 |
| R29 | Carry an agent's status (working, blocked, done) to readers | later | Hooks and MCP reach the owner's spyc. A status channel the owner writes and the jar only relays would fix that. | U5, U6 |

### Discovery and lifetime

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R30 | **An instance id** for every spyc, naming its MCP socket (`spyc/<instance>/mcp.sock`). **A jar id** for every jar, naming its socket in one directory per user (`spyc/jars/<jar-id>.sock`), not under the instance that spawned it. Both under `$XDG_RUNTIME_DIR` (`$TMPDIR` on macOS), `0700`, within the 104-byte path limit. | v1 | Built otherwise for the MCP socket: it is still named by pid (`mcp-<pid>.sock`, in the state directory), and an agent's proxy follows its jar to the new one (R30a). The jar's socket is as given here. A jar can change owner, even to another spyc instance when its project moves (U13), so its name can't belong to the instance that spawned it. | U1, U2, U13 |
| R30a | **The jar records its owner's MCP socket,** and a pane's MCP proxy asks its own jar where to reconnect | v1 | The jar is the one rendezvous that outlives every spyc. A proxy that finds its owner through its jar follows an upgrade, a crash and a project move alike, without being told the new path. It asks as a **lookup**, which needs no token ([threat model](security.md#threat-model)). Built in stage 6 for the MCP proxy and the status hooks: after a project moved, and after a `kill -9` of spyc and `spyc -r`, a Claude tab's spyc tools answered from the new spyc without the agent restarting. | U1, U2, U13 |
| R31 | A jar describes itself: id, instance, created time, jar version, child PID, overflow mode, linger policy | v1 | `spyc --jars` lists them, and a spyc after a crash finds them. Built in stage 4 as `key`, `value` pairs, so a newer jar adds keys an older spyc can still show; its instance and start time survive an upgrade. | U2, U10 |
| R32 | A stale socket (its jar gone) is recognized and removed, and a live jar whose socket has gone makes it again | v1 | A crash of the jar itself mustn't leave a path that looks alive. macOS removes what's left untouched in `$TMPDIR` for days, and nothing touches a listening socket's file. Built before the freeze: a jar checks that its path is there, and binds a new socket at it, in a `0700` directory, when it isn't; since #1425 once a minute, and every 2 s while it can't put its socket or lock file back (R32b). | U2 |
| R32b | **A lock that tells busy from gone:** a jar holds an `fcntl` lock on `<socket>.lock` for its whole life, and a client reads it without connecting: held, the jar runs; free, it is gone; no file, nothing can be told | v1 | macOS refuses a connection to a full backlog as it does one to a socket nothing listens on, so a jar that wasn't accepting (parked for an upgrade, stopped, starved) looked gone, and spyc deleted its socket and its token, which can't be undone. Built: the lock is taken before the socket is bound and crosses every upgrade's `exec` (old image, part 9); nothing a jar starts holds it; a deleted lock file is made again on the socket's check, once a minute, locked before it has its name, so it is never there unlocked; and that check sets the socket's and the lock file's times to now, so a cleaner of `$TMPDIR` never finds them old. A check that can't put the socket or the lock file back (a logout took its directory) is followed by another in 2 s until it can. A jar held after a failed resume checks its files the same way. | U2 |
| R32a | **A linger policy per pane:** how long the jar keeps its program running with no owner: until an owner returns, for a set time, or not at all | v1 | With decision B, a pane's jar with no owner means a crash. Each pane says whether its program should wait for a new spyc or end with the old one. Built in stage 4: at the end of its linger the program gets `SIGHUP`, as from a closed terminal, then `SIGKILL` two seconds later. A jar with a finite linger gives its first owner ten seconds to connect. | U2 |

### The jar itself

| | Requirement | Verdict | Why | For |
|---|---|---|---|---|
| R33 | **Upgrade in place:** the jar asks the new binary to validate a versioned handover blob, and only if it accepts does the jar `exec` it, keeping its PID, child, PTY and connections. The blob, the listener, the PTY master and every connection cross as descriptors over a socketpair that becomes the new image's standard input, while the new binary, started as a **holder**, keeps copies of every socket until the new image has its own | v1, and only v1 | The escape hatch for every change this document gets wrong. A validation that fails leaves the old jar running. Stage 3 built it (`docs/archive/PANE_JAR_SPIKE.md` → "Stage 3: the jar upgrades itself"). The holder came before the freeze: on macOS an upgrade under load cut every connection, because the kernel flushes a unix socket whose every reference is in flight ("Before the freeze" there). The validator's and the holder's command lines are part of what freezes, since an old jar runs the new binary's. Since the review the holder also carries the blob, through a pipe, and a validator reads it from a socket, so one that refuses without reading can't raise `SIGPIPE` in the jar. It can't arrive later: a jar that doesn't know the request can never be upgraded, so the first released jar has to carry it. | all |
| R33a | **An upgrade that can't hurt the program:** the jar runs only a file in its store, copying in anything else once, the validator proves it read the blob, and the new image is told the image it replaced | v1, and only v1 | Decision L. Whatever the old image does during an upgrade is fixed for every upgrade from it, so each of these is in the first released jar or never. | all |
| R34 | A `hello` that lists capabilities, and messages flagged critical or ancillary ([below](wire-v1.md#how-the-protocol-grows)) | v1 | How every later requirement arrives without a new version. Stage 3 found the first `hello` already reads the fields it knows and ignores what follows, so capabilities can follow them; that rule is part of what freezes. Since R26 the token comes first, length-prefixed, and capabilities after it. Since the review a `welcome`'s first field, `refused`'s reason and the start's `--wire` are in what freezes too ([Meeting another version](wire-v1.md#meeting-another-version)). At the freeze the `hello`'s version became the highest its client speaks, and the `welcome`'s the one the connection speaks, so a later spyc meets an older jar without a refusal. | all |

### Never in the jar

Interpreting terminal output, but for the codes that turn the kitty keyboard
flags on and off, so that a spyc that takes the pane back knows which program
turned them on. Answering terminal queries. Knowing about agents, hooks or MCP.
Drawing anything. Reading a config file. Listening on the network (SSH does
that). Accepting a connection from another user. Typing anything a client didn't
send, keep-alive bytes included, but for the end of a bracketed paste whose
owner went in the middle of it (#1843). Logging output by default.
