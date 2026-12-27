# The jar: decisions and history

Part of [the jar's overview](../../JAR_PROTOCOL.md): how version 1 came to be
frozen, the stages it was built in and the decisions A to N, each cited
elsewhere by its letter.

## Status and history

**Status:** version 1 is **frozen**, again on 2026-11-24 (decision N), and the
first release that ships jars fixes it for good. It froze once after the spike
built every v1 verdict below. It reopened on 2026-11-12 for three changes an
external review found it needed (decision K), and froze again with them made
and tested. It reopened on 2026-11-15 for the upgrade step (decision L), and
froze again once the conditions in
[`JAR_PRODUCTION_PLAN.md`](../../archive/JAR_PRODUCTION_PLAN.md) → "Refreezing" held. No
byte of any frame and nothing in the blob's layout changed in that last
reopening; [Version 1 on the wire](wire-v1.md#version-1-on-the-wire) is the format, byte
for byte.
**Tracks:** [#1099](https://github.com/Tripstack-Corp/spyc/issues/1099).
**Tested by:** [`PANE_JAR_SPIKE.md`](../../archive/PANE_JAR_SPIKE.md), which builds a minimal
jar, measures it, and reports which of these requirements survive.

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
[Version 1 on the wire](wire-v1.md#version-1-on-the-wire).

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
  entered lazily** ([How spyc outlives its terminal](lifetime.md#how-spyc-outlives-its-terminal)).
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
  which may only describe and ping ([threat model](security.md#threat-model)). The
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
    [Upgrading: where each check runs](wire-v1.md#upgrading-where-each-check-runs)).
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
  change arrives as [How the protocol grows](wire-v1.md#how-the-protocol-grows) says:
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
