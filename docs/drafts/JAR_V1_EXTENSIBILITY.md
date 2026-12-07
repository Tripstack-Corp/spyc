# Version 1's extensibility, checked against clause 1

A check of the jar's wire protocol, version 1, before the owner rules on its
frozen text: how seven futures arrive with no version change, whether the
growth rules hold in the jar and in every 3.0 client, and what the frozen
text assumes of one host. No feature is built. Every claim cites a
`file:line` on `main` at `2f799544e`, or a test in this branch's test commit.
For the single frozen-text PR, collected by the lead session.

**State of part B.** The tests are written and committed, and **none has been
run**: the owner gave the machine to a merge train, and part B waits for it,
then runs on Linux too, against `main` once slice U has landed (its connection
caps and its half-close rule change what the tests meet). So every test below
is in state (c), not yet run, and no sentence proposed here rests on one.
Where a proposal could only be confirmed by a test, it says **pending B**.

**Round 2, after the owner's first rulings.** #1788 (F10, the held lookup)
and #1789 (F11, the lease counting only known kinds, with P10) are 3.0.x,
clause 1; #1790 (F1, spyc's owner link) is 3.0.1; F12 is #1779; F14 waits for
a remote design. This round, by reading `main` at `2f799544e` and with no
build: P2 drafted as the client rule the owner expects ("The client rule,
client by client" has each 3.0 client against it, and F15 and F16 are what
it found); P1's old and new text, and whether version 1's start can grow
(F18: it can't); kind 120 laid out under P8, and the compatibility test's
unknown kinds moved into 240 to 254; and new B tests, every one in state (c):
the tab's end state after F1, an upgrade target for another machine or
without its execute bits (F17), and the held jar's lookup.

**Round 3, after the second rulings.** F15 is #1796, F16 #1797 and F18
#1798, all 3.0.x, clause 1. P1 is approved with the input growing at its
end, which is #1798's code change, so P1's text describes the rule as it
will be once #1798 lands. P2 is approved with two edits: after such a close a
client doesn't connect again until told to, a retry before any `welcome` is
outside the rule, and a connection carried across an upgrade keeps what its
`welcome` granted and no more, which reading confirms (under P2). F17 is
accepted as frozen text (P13). P8 stands as written, with no carve-out;
kind 120's move into 240 to 254 is pending its own `fix(jar)` by another
agent. Answered by reading this round: the compatibility fixture fails on a
jar that sends an unnamed critical kind, but at its setup and with no
assertion on kinds, so a new test asserts it (part B); a jar finishes an
upgrade after its requester closes (under P2); spyc's program-role link meets
the rule at start and not while it watches (F19); and `spyc-jar` prints an
error from before its `welcome` (the client rule's attach table).

**Round 4, after the third rulings.** P1 is approved, its first passage now
saying that input not ending in a NUL still fails the start and that the
input is at most 1 MiB; #1798 must be in rc.1's jar. P2 is approved with the
carried-connection sentence in the owner's words and its last part
reworded: no reconnecting on its own or on a timer, only when a person asks
or a request needs the connection. P13 (F17) is approved as corrected. A
design ruling: the client rule is built once, in the client code every
caller uses, with a guard that no caller handles an unknown critical kind
itself; F15 (#1796) and F16 (#1797) need it before rc.1, and #1790 (F1) and
F19, now #1801, are 3.0.1 unless the shared code gives them for free
(another agent builds it; what it may give for free is under P2). The
compatibility fixture's second direction now asserts: a tap fails the test
with the kind's number and flag (part B).

**Rounds 5 and 6, on the fixture.** The direct tests keep their owner-pid
checks and are `main`'s again; the tapped tests sit beside them. The tap
survives the jar's socket upkeep (part B's note); it gives the jar's socket
a second name by a hard link, or swaps the two names in one step where a
hard link doesn't connect, and prints which. The tapped attach test puts
its tap in only after the session's spyc has linked to its jar as its
program, since the jar knows its program by pid. P1, P2 and P13 are
approved as sent, for the lead session to fold in. P14 drafts the
`SECURITY.md` sentence on interposing on a jar's socket.

**Round 7.** The attach test's premise asks for positive evidence: a line
of the session spyc's debug log that starts "own jar: linked as the program
of" and names its jar's socket. That line comes with `fix/jar-client-rule`
(another agent's branch, `src/pane/jar/session.rs:180-183` there), so
**this test needs `fix/jar-client-rule` merged first, and the test-only PR
goes up after it.** P14 is approved as worded; P15 puts the same statement
in `JAR_PROTOCOL.md`'s threat model, and the two change together, in the
single frozen-text PR.

**After round 7: tests moved off this branch.** Six B tests are on
`fix/jar-client-rule`, as its reds: the owner link's, the attach client's, the
lookup's and the MCP proxy's lookup's meeting an unknown critical kind
(`growth_tests.rs`, `tests/jar_growth.rs`); the tab's end state
(`src/app/harness_tests/jar_later_kind.rs`, the whole file); and the tapped
attach test, with its premise `own_jar_link`, since the line it reads comes
with that branch. B's held-lookup test (`tests/jar_process/contain.rs:356`) is
dropped: U's `a_held_jars_lookup_keeps_the_frame_rule` replaces it. The
compatibility test's unknown kinds are 59 and 60 again, by the owner's ruling:
a test of a released binary standing in for a later kind uses a number from
that kind's range that no release assigns, never one from 240 to 254, which
tests of this build use. The fakes in B's files end with their tests.

## Findings, in short

| # | Finding | Where | Evidence |
|---|---|---|---|
| F1 | The frame rule says what a jar does with a kind it doesn't know, and nothing of a client. 3.0's clients skip an unknown ancillary kind and fail on an unknown critical one, each differently; the owner link marks its tab `detached` and stops reading, but nothing closes its connection, whose writer goes on pinging | `JAR_PROTOCOL.md:658-662`, `client.rs:210-214`, `link.rs:329-346`, `client.rs:344-371` | code read; pending B. **#1790**, 3.0.1. In the app the tab doesn't stay that way: the next pre-`recv` step takes it back, severing that connection first, and the new one meets the kind again, a loop with no bound (`pre_recv.rs:211`, `pane_starts.rs:350-414`, `src/pane/jar/mod.rs:587-588`) |
| F2 | "Anything else is refused with reason 4" is untrue of a kind the jar doesn't know (skipped or `unsupported` in every role), and a jar's own kind sent by an owner is refused with 8, by any other role with 4 | `JAR_PROTOCOL.md:920-923`, `conn.rs:164-195`, `conn.rs:320-325`, `conn.rs:426-431` | code read |
| F3 | "Starter and jar are always one build, so the input changes with it" blocks a jar started by another build (future 2), and contradicts "a jar speaks every version from 1 to its own" | `JAR_PROTOCOL.md:656-657`, `:790-791`, `:998-999`, `cli.rs:109-118`, `cli.rs:236-255`, `cli.rs:341-372` | code read |
| F4 | The text calls every description value "for people to read", but 3.0 clients act on the values of eight keys | `JAR_PROTOCOL.md:998-1001` and the sites under P6 | code read |
| F5 | A jar's own describe keys and its owner's pairs share one list, read by first match: a later jar key with a name a 3.0 spyc sets collides | `describe.rs:101-102`, crate `attach.rs:205-208` | code read |
| F6 | A role the jar doesn't know is refused with reason 8, in the live jar and in a held one; the text doesn't say so, and future 7 depends on it | `proto.rs:605-607`, `accept.rs:212-220`, `held.rs:343-349` | code read; pending B |
| F7 | A capability can only add: a jar that ignores it grants what it grants without it. So a restriction (future 7) can never be a capability; the text doesn't say so | `JAR_PROTOCOL.md:663-666`, `:1092-1093` | code read |
| F8 | Kind numbers are split by direction only in a code comment, both sides decode every kind they know, and tests use numbers a later version would assign (59, 60, 120) | `proto.rs:283`, `proto.rs:499-572`, `tests/jar_compat.rs:61-62`, `proto.rs:315` | code read. Round 2: 59 and 60 moved to 240 and 241 in this branch's test commit, and back to 59 and 60 after round 7 by the owner's ruling (a test of a released binary uses a number from the later kind's own range); 120 is in a shipped jar's code, laid out under P8 |
| F9 | `exited` carries the jar host's own signal number, which another OS numbers differently; `signal` alone travels by protocol number | `proto.rs:151-152`, `proto.rs:190-195`, `describe.rs:92-94` | code read |
| F10 | A held jar's lookup closes on an ancillary kind it doesn't know, and on a critical one without `unsupported`, against the frame rule; its carried connections follow the rule | `held.rs:381-391`, `held.rs:195-203` | code read; test written, not run (state (c), predicted red). **#1788**, 3.0.x, clause 1 |
| F11 | A frame the jar skips or answers `unsupported` doesn't count as hearing from its owner: the lease's clock moves only on a known frame | `conn.rs:164-178`, `JAR_PROTOCOL.md:1015` | code read. **#1789**, 3.0.x, clause 1, with P10 |
| F12 | The owner link matches a refusal's text, against "acts on the reason, never the text" (#1773 and #1779, open, remove it). A refusal names no request, so a later reason during an upgrade leaves the upgrade waiting its whole wait | `link.rs:167-171`, `link.rs:219`, `src/pane/jar/mod.rs:480-509` | code read. **#1779** |
| F13 | A frame must arrive whole by a deadline (a `hello` 5 s from accept, a reader's frame 5 s, an owner's within its lease): a large snapshot over a slow forwarded link costs the owner its lease | `jar/mod.rs:423`, `accept.rs:216`, `conn.rs:159-163` | code read |
| F14 | spyc's own client code assumes one host where the frozen text doesn't: the jar's process taken from the socket's peer, a takeover's signal to `owner_pid`, a lock read beside the socket's path | `take.rs:239-244`, `src/pane/jar/attach.rs:4-11` and `:495`, `client.rs:396-402` | code read. Waits for a remote design (the owner's ruling) |
| F15 | The attach client, meeting a critical kind it doesn't know once welcomed, closes its connection, so the lease goes, and doesn't attach again, but says only `[the connection closed]`: the kind goes with the dropped error. Before its `welcome` it does say it, as the command's error | crate `attach.rs:250`, `:181-182`, `:443`, `:95`; `:152`, `proto.rs:276` | code read; no test holds "says which kind". **#1796**, 3.0.x, clause 1. Ruled: it names the kind it met; its lookup's ask again before a `welcome` stays (P2). Round 4: through the shared client code, before rc.1, with no lines at its own sites |
| F16 | The MCP proxy's lookup, meeting one, drops its connection and asks again every 250 ms until its wait ends, then logs that the jar "names no spyc that answers": the kind is never said, and the log names another cause | `client.rs:413-423`, `src/pane/jar/mod.rs:472-478`, `src/mcp/follow.rs:96-110` | code read; no test holds "says which kind". **#1797**, 3.0.x, clause 1. Ruled: it names the kind, stops asking again after such a close and logs the real cause. Round 4: through the shared client code, before rc.1; an agent's request counts as asking only when the proxy needs the jar to serve it, one attempt per such request, no timer, the kind logged once |
| F17 | An upgrade to a binary outside the store that lacks its execute bits isn't refused: the jar's copy of it is made `0555` and runs. Only a store entry, which runs as it is, is refused for its bits (reason 6). A question for the owner, not a defect | `store.rs:92-117`, `store.rs:199`, `validation.rs:30-40`, `validation.rs:178-186` | code read; tests written, not run. Round 3: accepted, to be said in the frozen text (P13); round 4: P13 approved as corrected |
| F18 | Version 1's start can't grow on `main`: a field after the last argument, bytes without a NUL, or a flag version 1 doesn't name, each fails the start before the jar binds its socket | `cli.rs:349-381`, `cli.rs:233-256`, `cli.rs:121-127` | code read. **#1798**, 3.0.x, clause 1: a jar ignores NUL-ended fields after the last argument, and an unknown flag still fails. Feeds P1 |
| F19 | spyc's program-role link to its own session jar, meeting a critical kind it doesn't know while it watches, stops reading and says nothing, but its connection stays open: the watcher's sending half stays in `OwnJar`, so nothing reads the jar and `attached` keeps its last value. Met while it links, at start, the connection is dropped, the kind said only in the debug log, and spyc runs on as if it had no jar | `src/pane/jar/session.rs:149-181` (`:157`, `:174`), `:240-252`, `:257-287`, `src/lib.rs:430`, `src/app/proc.rs:463`, `client.rs:245-248`, `:373-375` | code read, round 3; no test. **#1801**, 3.0.1 by the rule; lands with the shared client code if that gives it for free (P2) |

Where a path has no directory: `proto.rs`, `client.rs`, `cli.rs`, `held.rs`,
`validation.rs`, `state.rs`, `store.rs` and the crate's `attach.rs` are in
`crates/spyc-jar/src/`; `conn.rs`, `accept.rs`, `describe.rs` and `jar/mod.rs` in
`crates/spyc-jar/src/jar/`; `link.rs` and `take.rs` in `src/pane/jar/`;
`pre_recv.rs` and `pane_starts.rs` in `src/app/`. `upgrade.rs`, `handover.rs` and `resume.rs` are in
`crates/spyc-jar/src/` too.
`JAR_PROTOCOL.md` is `docs/JAR_PROTOCOL.md`.

## A. Seven futures

| Future | How it arrives in version 1 | Growth rule | A never-upgraded 3.0 jar | 3.0 owner link | 3.0 attach client | 3.0 MCP proxy | Frozen sentence that blocks it |
|---|---|---|---|---|---|---|---|
| 1. Listening sockets, on request and on change | a describe key `listening` for the request; a new jar kind sent on change to a connection whose `hello` listed the capability | describe keys are pairs; capabilities in the `hello`; a new kind | answers no `listening` key; ignores the capability; a client's new request kind, sent critical, gets `unsupported` on a kept connection, and the client may ask for an upgrade | never lists the capability, so is never sent the new kind; an unknown key is ignored | the same | the same; its lookup returns the unknown key with the rest | none |
| 2. Started over SSH by another build, OS and arch | `ssh host spyc-jar --wire 1`, the start on standard input through SSH; the host's own binary | the start's `--wire N`; nothing else | runs if it speaks `N`, else exits 75; reads version 1's input and flags as its own build laid them out | unchanged | unchanged | unchanged | "Starter and jar are always one build, so the input changes with it" (656-657), and "Not frozen: the start's flags after `--wire`" (998-999) |
| 3. Upgrading a jar on a remote host | the binary copied to the host over SSH first, then an `upgrade` naming its path there | R33, unchanged | as today: copies the named file into its store, validates, holds, `exec`s; a binary for another arch is refused (reason 6) | as today | does no upgrade | does no upgrade | none |
| 4. An owner through a forwarded socket, with latency and drops | `ssh -L local.sock:jar.sock` (or the attach client run on the host through SSH); every byte relayed | ping and pong; the owner's deadline | sees the SSH server's process as its peer, the user's own; keeps the lease while pings arrive, ends it after its deadline without one (`owner_left` `silent`) | takes a lost lease for a detached tab and takes it back | attaches again after `silent` | not involved: its lookup is on the host | none |
| 5. The program tells the attached client a fact | (a) in-band: an OSC sequence in the output, which the jar relays unread; (b) by message: a new program kind, relayed to an owner whose `hello` asked | (a) nothing; (b) a new kind and a capability | (a) relays it; (b) a critical program kind gets `unsupported` on a kept connection, an ancillary one is skipped, so the program falls back to (a) | (a) its engine ignores an OSC it doesn't know; (b) never asked, never sent | (a) writes it to the terminal, which ignores what it doesn't know; (b) never sent | not involved | none (F2's sentence mispredicts (b)'s fallback) |
| 6. A byte stream from client to host | not through the jar | none | n/a | n/a | n/a | n/a | n/a: SSH gives it |
| 7. A role that holds less than the owner | a new role number in the `hello`, its credential in the token field, provisioned by a new owner kind, on a jar upgraded to know it | a new role; a new kind; R33 | refuses the unknown role with reason 8 and the owner's new kind with `unsupported`: fails closed, and the owner upgrades the jar first or uses a gateway | unaffected | unaffected | unaffected (already a lookup, the least role) | none; 566-572 already says so, and F6 and F7 should be written down |

### 1. A jar reports its program's listening sockets

On request it needs no new kind: `describe` answers pairs, "so a newer jar adds
keys an older spyc can still show" (`JAR_PROTOCOL.md:207`), and the decoder
reads every pair whatever its key (`proto.rs:631-639`). A later jar adds a key,
say `listening`, with a value spyc parses (and so a value that freezes once
read: F4). On change it needs a push: a new jar-to-client kind, sent only to a
connection whose `hello` listed the capability for it (`JAR_PROTOCOL.md:663-666`:
"capabilities, which version 1 ignores"). Sent ancillary, a client that didn't
ask would skip it anyway (`client.rs:212`); sent only on request, it never
reaches a 3.0 client. A new kind's payload should be laid out to grow (fixed
fields first, everything after length-prefixed), since a payload that runs to
the frame's end can't (`JAR_PROTOCOL.md:914-919`).

A 3.0 jar answers no such key and ignores the capability. A later spyc that
wants the push asks for it with a new client kind sent critical; the 3.0 jar
answers `unsupported` and keeps the connection (`conn.rs:167-170`), and the
spyc may then ask the jar to upgrade (R33). Nothing frozen blocks it. Two
costs, neither in the text: "on change" has no portable kernel event, so the
jar would poll, against "0 wakes at idle"; and on one host spyc can read the
program's sockets itself (it knows `program_pid`), so the jar earns this only
for a remote owner (future 2), where a host-side helper run over SSH is the
alternative.

### 2. A jar started over SSH by a spyc of another build, OS and arch

The first word works across builds: `--wire N` is read before anything else,
and a jar that doesn't speak `N` exits 75 (`cli.rs:109-118`), which SSH passes
back as the remote command's status. What follows doesn't. The flags after it
are parsed by one table with no version in it, and an unknown flag is an error
(`cli.rs:236-255`); the input is parsed strictly, an argument count that
doesn't match being refused (`cli.rs:341-372`), so neither can grow within a
version. That would be fine if a change to either moved the version, but the
text says the opposite: "Starter and jar are always one build, so the input
changes with it" (`JAR_PROTOCOL.md:656-657`), and "Not frozen: the start's
flags after `--wire`" (`:998-999`). Over SSH the starter is the local spyc and
the jar is the host's binary, another build by design: it can't be the
starter's store copy (decision L), which may not even run there. The same
sentence already contradicts `:790-791`, "A jar speaks every version from 1 to
its own", which a later build keeps only by reading version 1's input and
flags as version 1 laid them out.

OS and arch need nothing else of the wire: integers are big-endian, the start
is decimal text, and signals travel by protocol number (`proto.rs:151-152`).
The exception is `exited`, whose code is the jar host's signal number when a
signal ended the program (`proto.rs:190-195`, `describe.rs:92-94`): `SIGUSR1`
is 30 on macOS and 10 on Linux, where 10 is macOS's `SIGBUS`. A later jar can
append a portable number to `exited`, a fixed payload (`JAR_PROTOCOL.md:914-916`);
a client of a 3.0 jar on another OS has to know the host's numbering (F9).

**Blocks it:** lines 656-657 and 998-999. Proposed text: P1.

### 3. Upgrading a jar on a remote host

R33 is host-local by nature, and nothing in it needs to change. `upgrade`
names a path on the jar's host; the jar copies anything not already in its
store, validates it, holds and `exec`s that one file (`JAR_PROTOCOL.md:696-707`,
`:825-833`). So a remote upgrade is: copy the new binary to the host over SSH
(into the host's store, or anywhere absolute), then send `upgrade` naming it,
through the forwarded socket. A binary built for another arch can't run there,
and the jar refuses it as the binary's fault (reason 6), never as busy
(reason 5), on both systems: `ENOEXEC` on Linux, and macOS's `EBADARCH` and its
neighbours (`validation.rs:30-54`). That matters remotely, where a requester
that read busy would ask again for ever.

The binary can't travel in a frame: `upgrade`'s payload is the path and runs to
the frame's end (`JAR_PROTOCOL.md:917-919`), a frame is at most 16 MiB
(`:658-659`) and a binary up to 256 MiB (`:702-703`). SSH's copy is the
transport, which keeps "Never in the jar: listening on the network"
(`:220-226`). Old jar and clients: as today. **Blocks it:** nothing.

### 4. An owner connected through a forwarded socket, with latency and drops

Designed for: R8 relays every byte because "a forwarded socket can't carry a
file descriptor" (`JAR_PROTOCOL.md:136`), R21 ends a lease on silence as well as
on a closed socket, since "a forwarded socket whose far end vanished" doesn't
close (`:186`), and R27's pings keep an idle forward open (`:192`, `:502`). The
jar's peer is the SSH server's forwarding process, running as the user, so the
same-user check passes (`accept.rs:204`).

What latency and drops meet:

- **Frames must arrive whole by a deadline.** A `hello` within 5 s of accept
  (`accept.rs:216` with `jar/mod.rs:423`), a reader's or lookup's frame within
  5 s of its start, an owner's within its lease deadline, 10 s by default
  (`conn.rs:159-163`). A multi-MiB `store_snapshot` over a slow link misses it,
  and the owner loses the lease as `silent`. Policy in spyc can avoid it (a
  snapshot cap, a longer `--deadline-ms` for a remote jar); slice U's queued
  snapshot byte cap bears on it. Not frozen (F13).
- **Throughput is the window over the round trip.** A live owner a window
  behind stalls the program (R11); the default window is 1 MiB (`cli.rs:223`),
  so 100 ms of round trip caps output near 10 MiB/s. Policy.
- **A drop is silence.** The jar ends the lease at its deadline and records
  `owner_left` `silent`; the attach client asks why and attaches again (crate
  `attach.rs:429-444`); spyc's owner link takes the jar back.
- **`owner_pid` names the forwarding process** on the jar's host, not the client
  (`describe.rs:68-75` reads the socket's peer). `spyc attach`'s takeover sends
  `SIGTERM` to `owner_pid` (`src/pane/jar/attach.rs:4-11`): over a forward that
  ends someone's SSH connection, every forward on it included. And spyc takes
  the owner connection's peer for the jar's process (`take.rs:239-244`): over a
  forward that is the local `ssh`. Both are spyc's to fix, not the text's (F14).

The relay test (`the_owner_flow_survives_a_relay_that_rechunks_and_delays`)
covers the framing half: every write cut into random pieces, each delayed.
**Blocks it:** nothing.

### 5. The program in a session jar tells the attached client a fact

Two routes, and only one needs anything of the jar.

**In-band, an escape in the output.** The jar never parses output (principle,
`JAR_PROTOCOL.md:72-74`) and relays it as bytes, so an OSC sequence of spyc's
own reaches every client as is, with no protocol change. spyc's engine parses
it (as spyc already routes OSC 52 and 9 by the `terminal` key, crate
`attach.rs:203-208`); the 3.0 attach client writes it to a real terminal, which
ignores an OSC it doesn't know; a replay repeats it, so a fact sent this way
must be idempotent (R15a's lesson for queries applies). This works on every
3.0 jar and client today.

**By message.** The program's connection may send `describe`, `ping` and
`detach` (`JAR_PROTOCOL.md:920-923`, `conn.rs:186`). A new program kind, critical,
gets `unsupported` from a 3.0 jar on a kept connection (`conn.rs:167-170`, before
the role check at `:184`), so the program learns at once that the jar can't
relay it and falls back to the escape. A later jar relays it as a new jar kind
to an owner whose `hello` asked; 3.0 clients never ask, so never see it. The
text's "Anything else is refused with reason 4" (`JAR_PROTOCOL.md:923`)
mispredicts this fallback (F2). Whichever route, the fact comes from whatever
runs in the pane, an agent open to prompt injection among them, so a client
asks before it forwards a port. **Blocks it:** nothing; F2's sentence should
be fixed.

### 6. A byte stream from client to host through the jar

Not through the jar. A jar relays one program's terminal (R8), writing to a PTY
is running commands as its user (`JAR_PROTOCOL.md:85-88`), and a second stream
sharing its ordered frames would queue behind 16 MiB snapshots and hold the
terminal behind a bulk copy. "Never in the jar: listening on the network (SSH
does that)" (`:223-224`). SSH gives every shape needed: TCP forwards (`-L`,
`-R`, `-D`), Unix socket forwards (`-L local.sock:remote.sock`), stdio
forwarding (`-W`), a command's own channel (`ssh host cmd`), forwards added to a
live connection through its control master (`ssh -O forward -L
8080:localhost:8080 host`), and SFTP for files. Future 5's fact plus
`ssh -O forward` is the whole "port to forward" feature, with SSH
authenticating it. **Blocks it:** n/a.

### 7. A role that holds less than the owner

The text already rules out the shortcut: a version-1 jar has one token for the
owner and every reader, a reader holding it may upgrade, "so no party meant to
hold less than the owner is ever given a version-1 jar's token"
(`JAR_PROTOCOL.md:566-572`). The way in is a new role number: the `hello`'s role
byte (`:663-666`) with the new party's own credential in the token field,
provisioned by a new owner kind. Two properties of version 1 make that safe,
and neither is written down:

- **A 3.0 jar refuses a role it doesn't know** with reason 8: the decoder fails
  on it (`proto.rs:607`), `serve` refuses an undecodable `hello`
  (`accept.rs:212-220`), and a held jar does the same (`held.rs:343-349`). It
  fails closed: the party is refused, never let in as a reader (F6).
- **A capability can't restrict.** A 3.0 jar ignores capabilities
  (`proto.rs:609-613`), so "a reader, but read-only" as a capability would get
  a full reader, upgrade included (F7).

The owner's provisioning kind, sent critical, gets `unsupported` from a 3.0
jar; the owner then upgrades the jar or sends the party through a gateway
(`JAR_PROTOCOL.md:566-572`, and "Sharing"). Reason 8 doesn't tell "a role I
don't know" from "no `hello` first"; a client that cares asks a lookup for
`build` first. Over SSH the boundary is who may attach: SSH authenticates the
user, who is then the owner's equal (`:473-476`); a lesser party is someone
else and goes through the gateway. 3.0 clients are unaffected; the MCP proxy
is a lookup already, the least role. **Blocks it:** nothing.

## B. The growth rules, tested

Every test is in state (c), not yet run. Each names the mutation that should
turn it red, for the refuter's mutation check; none has been seen red. The
states the owner's ruling allows are (a) fails on `main`: a finding; (b)
passes, and the named mutation makes it fail; (c) not yet run. The last column
is a prediction from reading the code, not a result.

| Test | Path | Role | State | Mutation that should turn it red | Code read predicts |
|---|---|---|---|---|---|
| a `hello` with capability bytes is welcomed | `tests/jar_growth.rs` `a_hello_with_capabilities_is_welcomed_in_every_role` | jar: owner, reader, lookup | (c) | `Cursor::hello` refusing bytes after the token | green (`proto.rs:609-613`) |
| the same, and the next three, for the program's role | `tests/jar_growth.rs` `a_program_meets_the_growth_rules` (with `program_role_helper`) | jar: program | (c) | any of the three below | green |
| every fixed payload a client sends, grown at its end | `tests/jar_growth.rs` `every_fixed_payload_a_client_sends_is_read_as_before_when_grown` | jar: owner (`replay`, `resize`, `ping`, `ack`, `describe`, `fetch_snapshot`, `signal`, `ack_exit`), lookup (`describe`), reader (`replay`) | (c) | `proto::decode` refusing a fixed payload with bytes left after its last field | green (`Cursor` never checks the rest, `proto.rs:576-601`) |
| an unknown optional kind, client to jar | `tests/jar_growth.rs` `an_unknown_ancillary_kind_is_skipped_in_every_role` | jar: owner, reader, lookup | (c) | `decode` reading every unknown kind as critical | green (`conn.rs:166`) |
| an unknown critical kind: `unsupported`, connection kept | `tests/jar_growth.rs` `an_unknown_critical_kind_is_answered_unsupported_and_the_connection_kept` | jar: owner, reader, lookup | (c) | `run_conn` ending the connection on `UnknownCritical` | green (`conn.rs:167-170`) |
| a role the jar doesn't know is refused with reason 8 | `tests/jar_growth.rs` `a_role_the_jar_does_not_know_is_refused` | jar | (c) | `Role::from_wire` reading 5 as a reader | green (`accept.rs:212-220`) |
| the whole owner flow, an upgrade included, through a relay that re-chunks and delays (seeded; the seed printed; `SPYC_RELAY_SEED` repeats it) | `tests/jar_growth.rs` `the_owner_flow_survives_a_relay_that_rechunks_and_delays` | jar, and the crate's `Client` under every client | (c) | `read_msg_max` reading a frame's body with one `read` | green |
| unknown optional kinds, jar to client, around a grown `welcome`; every fixed payload the client reads, grown | `src/pane/jar/growth_tests.rs` `the_owner_link_reads_a_later_jars_grown_and_unknown_frames` | owner link | (c) | `Client::recv` taking a skipped frame for the end | green (`client.rs:212`, `link.rs:328`) |
| the same | `tests/jar_growth.rs` `the_attach_client_reads_a_later_jars_grown_and_unknown_frames` | attach client | (c) | the same | green (crate `attach.rs:249`) |
| the same, and an unknown describe key | `tests/jar_growth.rs` `a_lookup_reads_a_later_jars_description_whole`; `src/pane/jar/growth_tests.rs` `the_mcp_proxy_finds_its_spyc_through_a_later_jar` | MCP proxy (`client::describe`, and spyc's `owner_mcp` over it) | (c) | `Client::recv` as above, or `owner_mcp` refusing an unknown key | green (`client.rs:413-423`, `src/pane/jar/mod.rs:470-476`) |
| an unknown critical kind, jar to client: what the client then does | `src/pane/jar/growth_tests.rs` `the_owner_link_meeting_an_unknown_critical_kind_carries_on_or_lets_go` (moved to `fix/jar-client-rule`, one of its reds) | owner link | (c) | n/a: it holds the client to the rule proposed in P2 | **red**: the reader ends (`link.rs:329-346`) and the tab reads `detached`, but the outbox's writer pings on (`client.rs:344-371`, every 2 s, `src/pane/jar/mod.rs:642`), so the jar keeps a lease nothing reads; with no app around the host, nothing severs it, and the test ends at its hang guard. In the app it loops instead: the next row |
| the same | `tests/jar_growth.rs` `the_attach_client_meeting_an_unknown_critical_kind_carries_on_or_lets_go` (moved to `fix/jar-client-rule`, one of its reds) | attach client | (c) | n/a | green: it closes its outbox and ends, `[the connection closed]` (crate `attach.rs:181-188`, `:443`) |
| the same | `tests/jar_growth.rs` `a_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on`; `src/pane/jar/growth_tests.rs` `the_mcp_proxys_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on` (both moved to `fix/jar-client-rule`, among its reds) | MCP proxy | (c) | n/a | green: the lookup errs, `owner_mcp` is `None`, and the proxy asks again until its wait ends (`src/mcp/follow.rs:94-112`) |
| an unknown refusal reason | `src/pane/jar/growth_tests.rs` `the_owner_link_says_a_refusal_with_an_unknown_reason_and_carries_on` | owner link | (c) | `UpgradeAnswer::refused` mapping an unknown reason to a known answer | green: said as a note, and the link carries on (`link.rs:321-327`, `:167-178`) |
| the same | `tests/jar_growth.rs` `the_attach_client_refused_with_an_unknown_reason_ends` | attach client | (c) | its reconnect taking an unknown reason for 2 | green (crate `attach.rs:457-463`) |
| the same | `tests/jar_growth.rs` `a_lookup_refused_with_an_unknown_reason_is_an_error` | MCP proxy | (c) | `Refusal` rewriting the reason | green (`client.rs:111`) |
| round 2: the tab's end state once its owner link meets an unknown critical kind: its connection closed by spyc, the jar ownerless, one owner connection only (no retake) over 150 rounds of the loop's pre-`recv` steps, and the kind said; owner connections and retakes counted and reported | `src/app/harness_tests/jar_later_kind.rs` `a_tab_that_meets_a_critical_kind_it_does_not_know_lets_go_and_settles` (this build's jar behind a relay that adds kind 250, critical, after each owner's `welcome`; moved, with its file, to `fix/jar-client-rule`, one of its reds) | owner link, in the app | (c) | once #1790 is fixed: the owner link ending as `Lost::Held` (`detached`) on an unknown critical kind again | **red**, a loop: the tab reads `detached` (`link.rs:329-346`), so `retake_lapsed_tabs` takes it back at the next pre-`recv` step (`pre_recv.rs:211`, `pane_starts.rs:350-414`), severing the old connection first (`pane_starts.rs:383`, `src/pane/jar/mod.rs:587-588`), and the new connection meets the kind again; nothing names it |
| round 2: an upgrade target for another machine (an ELF header for the other arch) is rejected, 6, never busy, 5 | `tests/jar_process/answers.rs` `an_upgrade_to_a_program_for_another_machine_is_rejected` | jar | (c) | `the_binarys_fault` no longer counting `ENOEXEC` (`validation.rs:38`) where the kernel refuses the file; where the file runs anyway, a validator's non-zero exit read as busy (`validation.rs:78`, `rejected`). Run after round 7 on Linux in the podman VM, which runs a foreign ELF through a binfmt handler: the file starts and dies by `SIGSEGV`, so the `ENOEXEC` mutant survives and the busy one turns it red | green: `ENOEXEC` is the binary's fault (`validation.rs:38`, `:178-186`) |
| round 2: a file that is no program (text without `#!`, mode 0644; zeros, mode 0755) is rejected, 6 | `tests/jar_process/answers.rs` `an_upgrade_to_a_file_that_is_no_program_is_rejected` | jar | (c) | the same two | green: the copy is made `0555` (`store.rs:199`) and can't run, or runs through a shell that fails or proves nothing (`validation.rs:62-65`) |
| round 2: a store entry without its execute bits is rejected, 6 | `tests/jar_process/answers.rs` `an_upgrade_to_a_store_entry_without_its_execute_bits_is_rejected` | jar, run from a store of its own | (c) | `the_binarys_fault` no longer counting `PermissionDenied` (`validation.rs:37`) | green: an entry of the jar's store runs as it is (`store.rs:96-103`), and its start is refused with `EACCES` |
| round 2: a jar's binary outside the store without its execute bits is never busy | `tests/jar_process/answers.rs` `an_upgrade_to_a_jar_without_its_execute_bits_is_never_busy` | jar | (c) | the copy left `0600` (`store.rs:199`) with `the_binarys_fault` no longer counting `PermissionDenied` | green, as an upgrade: the copy is made `0555` and runs (F17) |
| round 2: a held jar's lookup skips an unknown ancillary kind and answers an unknown critical one `unsupported`, then answers its question | `tests/jar_process/contain.rs` `a_held_jars_lookup_skips_or_answers_a_kind_it_does_not_know` (dropped after round 7: U's `a_held_jars_lookup_keeps_the_frame_rule` replaces it) | held jar: lookup | (c) | once #1788 is fixed: the held lookup returning on `Ok(None)` again | **red**: the held lookup returns on either (`held.rs:381-391`), and the test fails "the held jar closed the lookup instead" |
| round 4, reshaped in rounds 5 and 6: beside rule 2's three direct tests, unchanged from `main` (their owner-pid checks included), three tapped tests run the same flows and fail at once, naming the kind, its flags and the connection's role, when a released spyc, its MCP proxy or its `spyc attach` is sent a kind version 1 doesn't name, critical; their setup (this build against its own jar, before a tap can go in) fails the same way through one lookup | `tests/jar_compat/released_spyc.rs`, additions only: `Tap` and `relay` (`Tap::over` gives the jar's socket a second name, `tap-jar`, by a hard link once a connection reaches the jar by it, else by `swap`, rustix's `RenameFlags::EXCHANGE`, printing which, then the path is the tap's; `Tap::at` serves the proxy's `SPYC_JAR_SOCKET`); `no_unnamed_kind`, asked at every look of `watched` and `Proxy::reply_watched` and at each test's end; `probe` in `this_spyc_with_a_probed_jarred_tab`; `owned_through` for the owner checks; in the attach test, the premise `own_jar_link` before the tap goes in (the session's spyc linked to its jar as its program: `SPYC_DEBUG` reaches it through `Spyc::start_with_env`, and its debug log has a line starting "own jar: linked as the program of" that names the session jar's socket, a line `fix/jar-client-rule` adds, so this test goes up after that branch merges) | `a_released_spyc_taking_back_a_tab_is_sent_no_kind_version_1_does_not_name` (owner), `a_released_mcp_proxy_following_its_jar_is_sent_no_kind_version_1_does_not_name` (lookups), `a_released_spyc_attach_is_sent_no_kind_version_1_does_not_name` (owner; moved after round 7, with `own_jar_link` and `Spyc::start_with_env`, to `fix/jar-client-rule`, one of its reds) | (c) | the greeting (`accept.rs:310-321`) adding a critical frame of kind 251 after each `welcome` once the jar has recorded an `owner_left`: each tapped test fails at its next look with "kind 251, flags 0x80, on a connection of role N". The same greeting unconditioned fails the tapped tests' setup `probe` naming kind 251 (the direct tests then time out at their setup, as on `main`). The differ greeting sent critical (`proto.rs:451-457` without `DIFFER`) doesn't reach this fixture: its jar is the one this build's spyc starts, built without `differ` | green: no released jar-to-client kind is outside 64 to 77, and the default build adds none |
| round 3: no frame the jar sends carries a kind version 1 doesn't name with `0x80` set, to an owner, a reader and lookups whose `hello`s list no capability, over replay, input, a resize, a snapshot, a ping, descriptions, an upgrade (the owner and reader then carried, a lookup after it), a signal and the exit | `tests/jar_growth.rs` `a_jar_sends_no_unnamed_critical_kind_to_a_connection_that_asked_for_none` (each connection through a tap that notes every frame's kind and flags; premise: `upgraded`, 74, seen) | jar: owner, reader, lookup, before and after an upgrade | (c) | the greeting (`accept.rs:310-321`) adding a critical frame of kind 251 after each `welcome`; for the carried half, the new image sending one after `upgraded` (`jar/mod.rs:663`). Either fails the owner's next read inside `client_until`, before the last assertion | green: version 1's jar-to-client kinds are 64 to 77; only the differ build adds one, 120, sent ancillary (`proto.rs:451-457`), and only at accept; a carried connection hears `upgraded` and is then served (`jar/mod.rs:654-664`) |

Notes on B:

- **Roles and directions.** "Every role" on the jar covers owner, reader,
  lookup and program. The program's role runs this test binary as the jar's
  program (`program_role_helper`), since the jar knows its program by the
  kernel's pid (`accept.rs:235-243`). Jar-to-client covers the three clients
  the brief names. A fourth 3.0 client is untested: spyc's program-role link
  to its own session jar (`src/pane/jar/session.rs:257-279`), which reads
  through the same `Client::recv` and ignores what it doesn't match; round 3
  read it against the client rule (F19).
- **Not covered:** a released 3.0 jar (these drive this build;
  `tests/jar_compat.rs` drives released ones, and round 2 moved its unknown
  kinds from 59 and 60 to 240 and 241, where P8 keeps numbers no release
  takes, put back to 59 and 60 after round 7 by the owner's ruling); "says which kind" for the attach client and the proxy (F15, F16),
  which round 1's tests don't assert; spyc's program-role link to its own
  session jar (read in round 3, F19; no test). A binary for another machine was
  already tested on `main` as a PowerPC Mach-O header
  (`tests/jar_process/answers.rs:357-380`), which this branch neither ran nor
  changed.
- **The compatibility fixture's second direction** (round 3: would it fail
  if a jar sent an unnamed critical kind to a connection that didn't ask?).
  By reading, it fails, but not by an assertion about kinds, and not in the
  direction it is for. Take the round-3 test's mutation, the greeting adding a
  critical kind after each `welcome`. Every test in
  `tests/jar_compat/released_spyc.rs` starts with `this_spyc_with_a_jarred_tab`
  (`:370-380`): this build's spyc against this build's jar, whatever
  `SPYC_OLD_BIN` says. Its owner link meets the kind before any output, since
  the greeting comes before the replay it asks for, and goes `detached` (F1).
  So `:375`, `first.eventually("the tab's output shows", …)`, ends at its hang
  guard, with spyc's standard error and last screen in the message. The kind is
  named nowhere: the link doesn't say it (F1), and nothing asserts on kinds.
  Past the setup, if it were reached, `described` (`:348-354`) would read
  `None` (every lookup meets the kind after its `welcome`, `client.rs:418`), so
  `restore_into`'s wait (`:389-395`) and the asserts at `:470-474` and
  `:640-644` would fail. `serves` (`:415-443`) reads only the `welcome` and
  would pass. And a critical kind sent anywhere but the greeting goes unseen:
  none of the three tests upgrades, so a carried connection is never met.
  So no assertion there catches it as such, and the round-3 row above is the
  smallest test that does: a tap on each connection and one assertion on
  kind and flag, over the whole flow, the carried connections included. It
  drives this build's jar; the released-jar direction
  (`a_later_spyc_drives_a_released_jar`) has its own unknown kinds and is
  not the question.
- **Round 4: the fixture asserts; round 5: beside the direct tests.** The
  owner ruled that the second direction must fail naming the kind, not time
  out, and then that the direct tests keep their owner-pid checks: they are
  `main`'s again, and `git diff 3133294d6^..HEAD -- tests/jar_compat/released_spyc.rs`
  is additions only. The tapped tests are new, beside them. What a tapped
  test gives up: through a tap the jar names the test as its owner (P11), so
  the take-back and attach tests check an owner connection through the tap
  where the direct ones compare the released spyc's pid; the proxy test
  gives up nothing, as a lookup has no owner and the pids it compares are
  the spycs' own. The direct test at `jar_growth.rs:1302` stays too.
- **The jar's upkeep and the tap** (round 5, read). Every socket check, a
  minute apart (`SOCKET_CHECK`, `crates/spyc-jar/src/jar/mod.rs:790-793`), the
  acceptor (`:716-737`), or a held jar's keeper (`held.rs:229-238`), calls
  `check_address` (`jar/mod.rs:875-887`). `keep_socket` (`:836-867`): a path
  with anything at it is left be, whatever it names (`:839-841`, "one whose
  path holds something else leaves it be", `:830`); only a missing path is
  bound again, and the new listener then replaces the old one (`:727-734`),
  which drops it. The jar never checks that its path still names its own
  socket, so a socket moved or renamed is neither noticed nor re-created;
  it serves on through its listener at whatever name that file has.
  `lock::keep` remakes only a missing lock file (`lock.rs:104-106`), and
  `freshen` sets the times of whatever is at the two paths (`:173-186`): the
  tap's socket, then. At its end the jar removes whatever is at its path
  (`end.rs:75-82`), the tap's file. So the tap survives the upkeep, with one
  window: round 4 moved the jar's socket by `rename`, leaving the path empty
  until the tap's `rename` filled it. A check in that instant would bind a
  new socket, drop the listener `tap-jar` names, and then lose its new file
  to the tap's `rename`: a jar reachable by no path. Round 5 closes it: a
  hard link gives the jar's socket its second name first, then the tap's
  socket is renamed over the path, which never stands empty. Round 6 adds
  the fallback for a hard link that doesn't connect: the two names swapped
  in one step by rustix's safe `renameat_with` with `RenameFlags::EXCHANGE`
  (rustix 1.1.6 in `Cargo.lock`: `src/fs/at.rs:298-308`, `cfg(any(apple,
  linux_kernel, …))`; the flag is `RENAME_EXCHANGE` on Linux,
  `src/backend/linux_raw/fs/types.rs:312-313` and
  `src/backend/libc/fs/types.rs:508-509`, and `RENAME_SWAP` on Apple,
  `src/backend/libc/fs/types.rs:546-547`), so no `unsafe`. The choice is
  first-try-then-fallback: `second_name` links and connects through the new
  name, and on either failing removes it and says why; `Tap::over` prints
  "tap at …: put in by a hard link, then a rename" or "… by a swap of the
  two names, as …", on standard error (shown with `--nocapture`, or with a
  failure).
- **What a tap can't carry** (round 6, read). The jar knows its program by
  the pid that connected (`crates/spyc-jar/src/jar/accept.rs:235-243`), so a
  program's connection through a tap is refused. In the take-back and proxy
  tests nothing connects as a program: the tabs' program (`sh -c … exec
  cat`) never connects to its jar. Nothing else there leans on a peer pid
  through the tap but two things: the jar's `owner_pid` (`describe.rs:67-73`,
  the tap's process, read by `owned_through`), and spyc taking a jar's
  process from the socket's peer when it has none saved (`take.rs:239-244`),
  which a restore has when the save recorded it
  (`src/state/sessions/mod.rs:129`, `Spec::restoring`,
  `src/pane/jar/mod.rs:313-317`); nothing these tests do signals that
  process. In the attach test the session's spyc is its jar's program, and
  links once, at its start (`src/lib.rs:429-434`, `session.rs:240-287`), so
  the tap goes in after that, as a premise: `SPYC_DEBUG` is on from the first
  spyc, inherited by the session's (debug logging starts before the link,
  `src/lib.rs:504` against `:532`), and since round 7 the premise wants the
  line `fix/jar-client-rule` adds once the link is up, "own jar: linked as
  the program of" and the jar's socket (`OwnJar::watch`, `session.rs:180-183`
  on that branch). It is written when spyc starts hearing its jar, before it
  takes any tab back (`start_own_jar`, `src/app/detach.rs:620-625` there),
  so a session spyc that owns the tab's jar has written it or never will;
  the debug log is a plain file, written unbuffered (`src/debug_log.rs:75-79`).
  The line names the session jar, whose program the session's spyc is, not
  the tab's jar, whose program is the tab's `cat`; the test compares it
  with the session jar's socket by path, or by name in directories that
  resolve alike. A failed link's "own jar: … won't take this spyc"
  (`session.rs:248`) is quoted in the failure when there is one. The first
  spyc's own log is moved aside before the `^d`, so any log left is the
  session spyc's.

- **Where pending work changes an answer.** #1773 and #1779 (a client shows a
  refusal's text, bounded, never matches it) change what the owner link's
  note says, not whether it carries on; the refusal test checks only that the
  text appears. Slice U's queued changes: the connection caps, with the
  owner's slot kept, bear on the tests that open several connections to one
  jar; its snapshot byte cap on the relay test's 32 KiB snapshot, which should
  stay under any cap; and #1602's rule, a peer's half-close counted as the
  owner gone, bears on the relay, whose pump half-closes only when its source
  ends, and on the owner link's red cases, which a half-close by spyc would
  turn green at the host; the app's loop would remain, since a retake follows
  any `detached`. #1785 (kitty flags on take-back) touches none of these. B is to
  run against `main` after U lands, on macOS and Linux.
- **Gate shapes.** No test reads the clock (`deadline_guard`); every wait is
  `Patience`'s, and the app test's settling window is a count of rounds. The
  files are formatted; none has been compiled. Lines outside new files:
  `#[cfg(test)] mod growth_tests;` in `src/pane/jar/mod.rs`, in the paths
  of the coordinator's scope 16, and the round-2 tests in
  `tests/jar_process/answers.rs`, appended. `mod jar_later_kind;` went with
  its file to `fix/jar-client-rule`; `contain.rs` and the two constants in
  `tests/jar_compat.rs` are `main`'s again.

## The client rule, client by client

P2's client half against the two 3.0 clients the brief sorts to clause 1, by
reading `main`, for every frame each one reads. The rule's parts: **(R1)** skip
a kind it doesn't know that isn't critical; **(R2)** on a critical kind it
doesn't know, close, so a lease goes, say which kind, and after such a close
don't connect again on its own or on a timer, only when a person asks or a
request it can't serve otherwise needs the connection, a retry before any
`welcome` being outside the rule (round 4's wording); **(R3)** read a fixed payload grown at its end
as before.
Every frame goes through `Client::recv`, which skips what the decoder skips
(`client.rs:212`) and returns the decoder's error for a critical kind it
doesn't know (`client.rs:213`, `proto.rs:570`).

**The attach client** (`spyc-jar attach`, crate `attach.rs`):

| Where it reads | Case | What the code does | Where | Meets the rule |
|---|---|---|---|---|
| the first connection's `welcome` | (a) unknown critical | `recv` errs, so `connect` errs, and `relay` returns the error: the command ends with it, and the error names the kind; the connection is dropped, and the jar lets go of the lease it granted at the `hello` | `attach.rs:152`, `client.rs:109`, `proto.rs:276`, `cli.rs:90-96`, `accept.rs:273-275`, `conn.rs:442-458` | R2: yes. Round 3 read the printing: the binary's `main` returns the `anyhow::Result` (`src/bin/spyc-jar.rs:5-7`, through `cli.rs:50-53`, `:90-96`); `attach::run` gives the terminal back before the `?` (crate `attach.rs:92-94`); the standard library then prints `Error: ` and the error's chain to standard error, "unknown critical frame kind N" in it, and exits 1. That last step is the standard library's, not this repository's |
| | (b) unknown ancillary | skipped; the `welcome` still read | `client.rs:212` | R1: yes |
| | (c) grown `welcome` | its six fields read, the rest never looked at | `proto.rs:520-527`, `:576-601` | R3: yes |
| | `refused`, a reason it doesn't know | ends, "refused: TEXT"; the reason isn't acted on | `client.rs:111`, `:27-31` | n/a |
| the output relay, once welcomed | (a) unknown critical | `recv` errs: `Ended::Lost`; the relay closes its outbox (what is queued is written, then both directions shut), asks the jar why the connection ended, finds `owner_left` `closed` or none, and ends `[the connection closed]`; it attaches again only for `silent` | `attach.rs:250`, `:181-182`, `client.rs:328-332`, `:362-370`, `attach.rs:434-443`, `:95`, `conn.rs:455-456`, `accept.rs:274` | R2: closes and lets the lease go, yes; doesn't attach again, yes; says which kind, **no** (F15): the error is dropped at `:250` |
| | (b) unknown ancillary | skipped inside `recv` | `client.rs:212` | R1: yes |
| | known kinds it has no use for (`resized`, `gap`, `pong`, `foreground`, `upgraded`, `unsupported`, `refused`, `description`) | passed over | `attach.rs:249` | n/a |
| | (c) grown `exited` | read as before: acknowledged, and it ends "the program exited" | `proto.rs:547-550`, `attach.rs:244-246` | R3: yes |
| | (c) `output` | not a fixed payload: its bytes run to the frame's end, so bytes added would be shown as output. It can't grow; only a new kind can | `proto.rs:528-531` | n/a |
| the reconnect's `welcome`, after `silent` | (a) unknown critical | `connect` errs with no `Refusal` in it, so it ends `[the connection closed]`; the connection is dropped | `attach.rs:452-462` | R2: closes, yes; says which kind, **no** (F15) |
| | (b), (c) | as the first `welcome` | `client.rs:212`, `proto.rs:520-527` | R1, R3: yes |
| the lookup it asks why (`described`, over `client::describe`) | (a) unknown critical | the lookup errs and is dropped; asked again while the jar's lock is held, for at most 20 s, then it ends `[the connection closed]` | `attach.rs:311-323`, `:49`, `:443`, `client.rs:413-423` | R2: closes, yes; says which kind, **no** (F15). It asks again on any error while the lock is held, the kind met after a `welcome` included: by round 3's ruling, the ask before a `welcome` stays (a parked jar answers nothing, review finding B11) and the one after such a close goes (#1796) |
| | (b) unknown ancillary | skipped | `client.rs:212` | R1: yes |
| | (c) grown `welcome`; a `description` grown by a pair it doesn't know, or an `owner_left` word it doesn't know | the `welcome` as above; pairs read to the end and a key it doesn't know passed over; a word it doesn't know reads as none, and it ends | `proto.rs:631-639`, `attach.rs:434-443`, `state.rs:227-231` | R3: yes |

**The MCP proxy** (`src/mcp/follow.rs` over `owner_mcp`, `place::describe` and
`client::describe`; a lookup, so it holds no lease):

| Where it reads | Case | What the code does | Where | Meets the rule |
|---|---|---|---|---|
| the `welcome` | (a) unknown critical | `connect` errs; `describe` returns the error; `owner_mcp` makes it `None`; `follow` asks again every 250 ms until its wait ends, then logs "the pane's jar names no spyc that answers" and returns `None`; each lookup's connection is dropped | `client.rs:414`, `:109`, `src/pane/jar/place.rs:328-330`, `src/pane/jar/mod.rs:472-474`, `src/mcp/follow.rs:96-110`, `:21` | R2: closes, yes (no lease); asks again, bounded by its wait: **no**, by round 3's ruling; says which kind, **no**, and the log names another cause (F16, #1797) |
| | (b) unknown ancillary | skipped | `client.rs:212` | R1: yes |
| | (c) grown `welcome` | read as before | `proto.rs:520-527` | R3: yes |
| | `refused`, any reason | an error, so `None`, and asked again | `client.rs:111`, `src/pane/jar/mod.rs:474` | n/a |
| after its `describe` | (a) unknown critical | `recv` errs: as for the `welcome` | `client.rs:418` | as above (F16) |
| | (b) unknown ancillary | skipped; a known frame other than `description` is passed over too, for up to 2 s | `client.rs:212`, `:416-421` | R1: yes |
| | (c) a `description` grown by a pair it doesn't know | pairs read to the end; `owner_mcp` found by its key | `proto.rs:631-639`, `src/pane/jar/mod.rs:475-477` | R3: yes |
| | a `description` with bytes after its last pair that aren't a whole pair | malformed: an error, `None`, asked again | `proto.rs:641-645` | n/a: a `description` grows by whole pairs only |

**spyc's program-role link** (`src/pane/jar/session.rs`; holds no lease;
linked once, at start, `src/lib.rs:430`, and watched from `src/app/proc.rs:463`):

| Where it reads | Case | What the code does | Where | Meets the rule |
|---|---|---|---|---|
| `link`: the `welcome`, then the answer to its `describe` | (a) unknown critical | `recv` errs and `link` returns the error; `link_own` logs it with `spyc_debug!`, the kind in its text, and returns `None`; the client is dropped, so the connection closes, and spyc runs on as if it had no jar, never linking again | `session.rs:257-265`, `:240-252` | R2: closes, yes; doesn't connect again, yes; says which kind, only in the debug log |
| | (b) unknown ancillary | skipped | `client.rs:212`, `session.rs:272` | R1: yes |
| | (c) grown `welcome`; a `description` grown by a pair | read as before; `owner` found by its key | `proto.rs:520-527`, `:631-639`, `session.rs:268-269` | R3: yes |
| `watch`, once linked | (a) unknown critical | `Err(_) => return`: the watcher ends and says nothing. Its receiving half drops, but the sending half stays in `OwnJar.tx` (`:157`), a stream on the same socket (`client.rs:245-248`, `:373-375`; no `Drop` shuts it), so the connection stays open with nothing reading it, and `attached` keeps its last value | `session.rs:149-181` | R2: **no** (F19): doesn't close, doesn't say |
| | (b) unknown ancillary | skipped, and `Ok(_) => {}` passes over the rest | `client.rs:212`, `session.rs:173` | R1: yes |
| | (c) `attached`, `detached` grown | neither has a field (`proto.rs:391-392`); bytes after are never read | `proto.rs:556-557`, `:576-601` | R3: yes |

**What the tables find.** All three clients skip and read grown payloads as
the rule asks. The attach client and the proxy close; neither says which
kind it met once welcomed: F15 (#1796) and F16 (#1797). Rounds 3 and 4
ruled on connecting again: after such a close a client doesn't connect again
on its own or on a timer, only when a person asks or a request needs the
connection, and a retry before any `welcome` is outside the rule. So the
attach client's lookup keeps its ask before a `welcome` and drops the one
after such a close (#1796), and the proxy makes one attempt for each agent
request that needs the jar, with no timer, logging the kind once (#1797).
Each can tell the case apart: the error carries `ReadError::UnknownCritical`
(`client.rs:213`, `proto.rs:276`). spyc's program-role link closes and
doesn't relink at start, but while it watches it neither closes nor says
(F19, #1801). Round 4 puts all of it in the shared client code (under P2).
None of this changes the rule or the wire.

## C. Same-host assumptions in the frozen text

Each with whether a remote design (SSH as the transport, the jar on the far
host) must change it or works around it on the host.

1. **Starter and jar are one build** (`JAR_PROTOCOL.md:656-657`). **Changes.** A
   remote jar is started by another build; version 1's input and flags must
   freeze with the version: P1.
2. **The start reaches the jar on standard input, from the starter**
   (`:650-656`; threat model, `:592-594`). Works around host-side: SSH carries
   standard input to the remote command, and the token in it never reaches the
   host's `ps`.
3. **Tokens live in the starter's state directory** (`:595-601`). Works around
   host-side: where spyc keeps tokens isn't frozen (`:1000`); a remote jar's
   token stays with the spyc that made it, or is copied over SSH.
4. **Upgrade by path** (`:696-707`; parts 1, 3 and 8 at `:825-868`): the binary,
   `PREVIOUS` and the store are paths on the jar's host. Works around
   host-side: the binary is copied there over SSH, then named; one for another
   arch is refused as rejected, not busy (`validation.rs:30-54`).
5. **The upgrade's handover is local**: `SCM_RIGHTS`, the holder, the pipe
   (`:730-749`). Unaffected: an upgrade runs wholly on the jar's host.
6. **Pids.** The `welcome`'s program pid (`:956`); describe's `pid`, `program_pid`
   and `owner_pid` (`:975-982`); `foreground`'s group (`:965`); `kitty_owner`
   (`:990-996`); the holder's pid (`:745-748`); the program known by the kernel's
   pid as it connects (`:924-925`). Works around host-side: each means
   something only on the jar's host, and a client on another host never
   signals or compares one locally. The program's own connection is always
   local, and signals already go through the jar by protocol number (`:945`),
   the remote-safe shape. `owner_pid` over a forward names the forwarding
   process (P11); spyc's code that signals or identifies by these needs care
   (F14).
7. **Peer credentials** (R26, `:191`; `:615-617`). Works around host-side,
   unchanged: over a forward the peer is the SSH server's process, running as
   the user, so the check holds, and SSH has authenticated whoever is at the
   far end: "Someone who connects over SSH as you is you" (`:475`).
8. **The lock beside the socket tells busy from gone** (R32b, `:209`). Works
   around host-side: a client on another host can't read the host's `fcntl`
   lock (`client.rs:396-402` reads it at the local path, where a forwarded
   socket has none, so it retries to its wait); it asks over SSH, or a
   host-side helper does.
9. **Socket paths under the runtime directory, within 104 bytes** (R30,
   `:205`). Works around host-side: the far end of a forward is the host's
   path, the near end the client's own.
10. **`owner_mcp` is a path the owner's spyc listens on** (R30a, `:206`), read by
    an agent's proxy on the jar's host. Works around host-side: a remote owner
    forwards its MCP socket to the host (`ssh -R host.sock:mcp.sock`) and sets
    `owner_mcp` to the host's end; the value is a string the owner sets.
11. **`SPYC_JAR_SOCKET` in the program's environment** (`:693-695`). Unaffected:
    the program and its proxy are on the jar's host.
12. **Signal numbers in `exited`** (`:962`) are the host's. Changes the reading,
    not the bytes: a later jar may append a portable number to `exited`, a
    fixed payload (`:914-916`); a client of a 3.0 jar on another OS reads the
    host's numbering (P12).
13. **Time limits** (`:1003-1025`): spyc's waits outlast `PARKED_AT_MOST` by 3 s
    (20 s against 17 s). Works around host-side: a remote client adds the
    round trip to its own waits; the jar's limits don't move.

### Proposed note: kind numbers

To add after the kind table (after `JAR_PROTOCOL.md:969`), as part of what
freezes:

> **Kind numbers.** Kinds 1 to 63 go from a client to a jar, and 64 to 127
> from a jar to a client. Both sides decode every kind they know, so a number
> is never given to a kind of the other direction. 128 to 191 are kept for
> kinds either side may send, and 192 to 239 for later. 240 to 254 are never
> given to a released kind: tests, and a jar built to differ, use them for
> kinds no release knows. 0 and 255 are never given. A kind keeps its number,
> its direction and its flag for good, and a number a release stops using is
> never given again. Of the flags only `0x80` means anything: a sender sets
> the others to 0 and a reader ignores them.

What it implies outside the frozen text: the jar built to differ's kind moves
from 120 (`proto.rs:315`) into 240 to 254 (decided in round 3; pending its own
`fix(jar)`, by another agent). `tests/jar_compat.rs` keeps 59 and 60, by the
owner's ruling after round 7: a test of a released binary standing in for a
later kind uses a number from that kind's range that no release assigns. This
branch's tests of this build use 250 and 251. The decoder already ignores every flag bit but
`0x80` (`proto.rs:570`).

## Proposed changes to `docs/JAR_PROTOCOL.md`

Line numbers are `main`'s at `2f799544e`. Each says what supports it. None
rests on a test (all of B is unrun); **pending B** marks those a test is meant
to confirm before the ruling.

**P1, lines 656-657, 998-1000 and 1239 (F3, F18, #1798).** Code read:
`cli.rs:104-130`, `:233-256`, `:341-404`, `:410-422`. Approved in round 3,
with the input growing at its end; approved in round 4 with two additions
to the first passage, both read on `main`: input that doesn't end in a NUL
fails (`cli.rs:349-352`), and the input's limit, `START_MAX`, `1 << 20` bytes
(`:274`), 1 MiB in the frozen text's units, past which `read_start` refuses to
run, "more than 1048576 bytes on stdin; refusing to run" (`:410-421`). **#1798
must be in rc.1's jar** (the owner's ruling). **This text describes the rule as it will
be once #1798 lands:** on `main` a field after the last argument still fails
the start (below), and #1798 is the code change that makes the jar ignore it.

Lines 656-657, old, exactly:

> none of it on the command line, which `ps` shows. Starter and jar are
> always one build, so the input changes with it.

New:

> none of it on the command line, which `ps` shows. A jar reads version 1's
> flags and input as version 1 lays them out, whichever build started it. A
> flag version 1 doesn't name fails the start before the jar binds its
> socket. The input is at most 1 MiB: a jar given more refuses to run. It
> grows at its end, as a payload does: a version-1 jar ignores NUL-ended
> fields after the last argument, so a later build may add optional ones
> there, and input that doesn't end in a NUL still fails the start. A field
> the jar must understand, or a new flag, names a later version, and a
> starter whose jar exits with 75 may start it again with version 1's.

Lines 998-1000, old, exactly:

> **Not frozen:** the start's flags after `--wire`, which belong to the version
> it names (and the token of 16 bytes or more on standard input, which then
> closes); where spyc keeps tokens; and the wording of a description's values

New (P6 also changes the rest of this sentence):

> **Not frozen:** which of its version's flags a start passes after `--wire`,
> and their values (the token, 16 bytes or more, is on standard input, which
> then closes); the optional fields a later build appends after the last
> argument, which a version-1 jar ignores; where spyc keeps tokens; and the
> wording of a description's values

Line 1239, in decision M's record, which says the same as 998 and would then
contradict it. Unchanged from round 2: it speaks of flags only, and the
input's growth is said at 656 and 998.

> Old: The start's flags after `--wire` aren't frozen, and an upgrade
>
> New: Which of its flags a start passes isn't frozen, and an upgrade

**Can version 1's start grow? Not on `main` (F18); at its end once #1798
lands.** Read in `cli.rs` on `main`:

- **It neither ignores nor waits on more input; it refuses it.** The jar reads
  its whole standard input to its end, at most 1 MiB, before it parses any of
  it (`read_start`, `cli.rs:410-422`, `START_MAX` at `:274`): it waits only for
  the starter to close it, which the text already asks for ("which then
  closes", line 999). `Start::parse` then splits it at each NUL, and the last
  piece must be empty (`:349-352`); the first eight pieces are the head and
  the rest the arguments, whose number must equal the count field
  (`:353-378`). So a field added after the last argument, NUL-ended, reads as
  one argument more than the count: refused, "N arguments, not the M its count
  says" (`:376-378`). Bytes added without a NUL: refused, "its last field has
  no NUL" (`:350-352`). A field added inside the head shifts every field after
  it and can't be told apart.
- **The flags are the same.** One table, no version in it, and anything else
  is refused, "unknown argument" (`cli.rs:233-256`).
- **Either fails the start before it binds its socket or starts the program:**
  the flags are parsed and the input read before `start_jar` runs
  (`cli.rs:121-127`), and the failure is an error, not status 75, which only
  the `--wire` check gives (`:106-119`).

**What #1798 changes:** the first bullet's count check. The jar takes the
count's arguments and ignores whole NUL-ended fields after them. The rest
stays: the last piece must still be empty, so bytes without a NUL still fail;
the whole input stays within 1 MiB; a field can't go inside the head; and the
flags stay strict. A jar without #1798 refuses an appended field, and a
starter can't tell the two apart before it starts one, so #1798 must be in
rc.1's jar, as the owner ruled in round 4, for "may add optional ones" to
hold of every version-1 jar.

So once #1798 lands, a later starter adds an optional start field at the
input's end. A field the jar must understand, or a new flag, takes one of:

1. **A new `--wire` version** with its own layout. A 3.0 jar exits 75 before it
   reads anything (`cli.rs:106-119`, `JAR_PROTOCOL.md:646-650`), and the starter
   starts it again with version 1's flags and input, as the new P1 sentence
   says. Over SSH, 75 comes back as the remote command's status. A later jar
   speaks version 1 beside its own (line 790-791), so it reads either.
2. **A frame after the `hello`,** for what can wait until the first owner
   connects (with a hold, decision M, the program itself waits for that
   owner): a new owner kind sent critical, which a 3.0 jar answers
   `unsupported` (P2), so the starter learns at once and goes without.

**P2, lines 660-662 (F1, F2, F15, F16, F19): the frame rule, with the
client's half.** Approved in round 3 with two edits, and in round 4 with
the carried-connection sentence in the owner's words and the last part
reworded, all made below. Code
read for the jar's side (`conn.rs:164-177`, ahead of the role check at
`:184`), for a carried connection (below), and for each client in "The
client rule, client by client". **Pending B** for the jar in every role
(`an_unknown_ancillary_kind_is_skipped_in_every_role`,
`an_unknown_critical_kind_is_answered_unsupported_and_the_connection_kept`,
`a_program_meets_the_growth_rules`), for what it sends
(`a_jar_sends_no_unnamed_critical_kind_to_a_connection_that_asked_for_none`),
and for each client (the round-1 client tests and
`a_tab_that_meets_a_critical_kind_it_does_not_know_lets_go_and_settles`, both on
`fix/jar-client-rule` as its reds).

> Old: Flag `0x80` marks a frame critical: a jar that doesn't know a critical
> kind answers `unsupported` and keeps the connection, and one it doesn't know
> that isn't critical it skips.
>
> New: Flag `0x80` marks a frame critical: a jar that doesn't know a critical
> kind answers `unsupported` and keeps the connection, and one it doesn't know
> that isn't critical it skips, whatever the connection's role. A jar sends a
> critical kind version 1 doesn't name only to a connection whose `hello`
> listed the capability that brings it. A connection carried across an
> upgrade is treated as one whose hello listed no capabilities: version 1
> records none. A client skips a kind it doesn't know that isn't critical. A
> client that meets a critical kind it doesn't know closes its connection, so
> an owner's lease goes with it, and says which kind it met; it doesn't
> answer `unsupported`, which only a jar sends. After such a close it doesn't
> connect again on its own or on a timer, only when a person asks it to or
> when a request it can't serve otherwise needs the connection. A retry
> before any `welcome` is not covered.

The carried-connection sentence is the owner's, word for word. The rest of
the frozen text writes `hello` as code; if the owner wants it so here, the
words don't change.

**The carried connection, checked by reading.** The sentence holds of the
code:

- **No capabilities are kept, even live.** `Cursor::hello` reads the bytes
  after the token and drops them (`proto.rs:609-613`): `Msg::Hello` holds only
  `version`, `role` and `token` (`proto.rs:614-618`), and no other code in the
  crate names a capability.
- **What crosses an upgrade** for each connection is its `ConnState`: id,
  role, the writer's place in the log, and whether `exited` and which
  `foreground` were sent (`state.rs:234-244`), written into the blob by
  `put_conns` (`handover.rs:162-178`). Nothing a `hello` listed is in it.
- **What the new image sends it.** It registers each carried connection with
  those fields (`jar/mod.rs:588-597`), sends it `upgraded`, kind 74, a version-1
  kind, and serves it (`jar/mod.rs:654-664`). The greeting, where a jar built
  to differ adds kind 120 (ancillary), runs only when a connection is
  accepted (`accept.rs:310-321`), never for a carried one. A held jar's carried
  connections hear only version-1 kinds (`held.rs:183-212`).
- **A note, not a defect.** A carried connection's negotiated version isn't
  in `ConnState` either: harmless while every client speaks 1, and version 2's
  handover will need it.

Why closing, by role, and where closing loses something:

- **Why not skip it.** A kind is critical because "a reader that doesn't know
  one can't safely carry on without it" (`proto.rs:317-318`). There is no
  frame to tell the jar: `unsupported` is a jar's kind, which an owner that
  sends it is refused for with reason 8 (`conn.rs:426-431`) and any other role
  with 4 (`conn.rs:320-325`). So "says" means to the client's own user: the
  tab, the terminal, the log.
- **Owner** (spyc's owner link; the attach client). A connection is an
  ordered stream: every whole frame the owner sent before it shut its side or
  closed is acted on, a partial last frame is dropped, and the lease goes when
  the jar's reader reaches the end of what the owner sent. Beyond that,
  closing ends the lease and nothing else: the jar records `owner_left` `closed`, tells the program
  `detached`, and keeps the program running and its output for the next
  owner's replay (`conn.rs:442-467`); an `exited` not yet acknowledged goes to
  the next owner (`accept.rs:276`). **Where it loses something:** a jar
  started with `--linger-ownerless-ms` ends its program that long after its
  owner goes, at once for 0 (`cli.rs:244-250`), so there closing ends the
  program. spyc passes no such flag (nothing in `src/` names it), and a
  starter that passes one chose that ending, so the rule can stand, though the
  text may want to say so beside the flag.
- **An upgrade whose requester closes is finished** (round 3, read; it
  doesn't change the rule). The upgrade runs on a thread of its own that
  never looks at its requester again (`upgrade.rs:116-144`, `:148-184`). An
  owner gone before the park has been removed when its reader saw the close
  (`conn.rs:448`), so the park doesn't wait on it (`upgrade.rs:705-740`) and
  it isn't carried (`:358`, `:400-418`); the jar goes on ownerless. One whose
  reader had already parked is carried, and the new image's reader finds it
  closed. Either way the answer is lost: a refusal written to a closed
  connection (`:176-182`), or an `upgraded` to one. The only owner that stops
  an upgrade is one still connected that doesn't take its last frames in
  time: busy, 5 (`:409-411`). So a client closing on an unknown kind costs
  itself the answer, never the upgrade.
- **"Not on its own or on a timer."** Without it, spyc's tab loops: it reads
  `detached`, is taken back at the next pre-`recv` step, and meets the kind
  again (F1's round-2 reading). With the jar-side sentence a jar that keeps
  the text never sends a 3.0 client such a kind, so the rule governs a faulty
  jar, or a capability misread, where settling and saying is safest. What
  may connect again: a person asking (a key, a command, `spyc -r`), or a
  request the client can't serve otherwise. For the MCP proxy (#1797) an
  agent's request counts only when the proxy needs the jar to serve it: one
  attempt per such request, no timer, the kind logged once. So the attach
  client's `described`, which asks again every `RECONNECT_RETRY` for up to
  20 s (crate `attach.rs:311-323`), may not after such a close. **A retry
  before any `welcome`** met no such kind and is outside the rule: that same
  ask while a parked jar answers nothing (review finding B11) stays.
- **Reader:** holds nothing, loses nothing.
- **Lookup** (the MCP proxy's): holds nothing; its question goes unanswered.
  Ruled in round 3 (#1797): the proxy stops asking again after such a close
  and logs the real cause; in round 4: one attempt for each agent request
  that needs the jar, no timer, the kind logged once. Today it asks every
  250 ms until its wait ends, then logs that the jar "names no spyc that
  answers" (`src/mcp/follow.rs:96-110`).
- **Program** (spyc's link to its own session jar): holds nothing; closing
  loses `attached` and `detached` for the rest of the run, since spyc links
  once, at start (`src/lib.rs:430`). Today it closes when it meets the kind
  while linking, and not while it watches (F19, #1801).

What this asks of code, not of the text. **Ruled in round 4:** the client
rule is built once, in the client code every caller uses (the owner link,
the session link, the attach client and the MCP proxy, all over
`spyc_jar::client`'s `Client`), with a guard that no caller handles an unknown
critical kind itself. F15 (#1796) and F16 (#1797) need it before rc.1,
clause 1; #1796 adds no lines at the attach client's own sites. #1790 (F1)
and F19 (#1801) are 3.0.1 by the rule, but land with it if the shared code
gives them for free. Another agent builds it. From reading, for that agent:

- **The one place.** Every read goes through `Client::recv` (`client.rs:210-213`),
  under `connect`'s `welcome` (`:109`), `describe` (`:413-423`) and the split
  halves (`:245-248`, `:255`). It meets the kind as `ReadError::UnknownCritical`
  (`proto.rs:570`), the only place that knows it.
- **What may come free.** A `shutdown(Both)` there, as `drop_connection` does
  (`client.rs:239-241`), closes the socket for every descriptor on it. That
  would end the owner link's pinging writer (F1's lease, `client.rs:344-371`)
  and the program link's kept sender (F19, `session.rs:157`) with no change at
  their sites.
- **What isn't free.** Two callers decide to connect again: the app's
  `retake_lapsed_tabs` after a `detached` tab (F1's loop, `pre_recv.rs:211`)
  and the proxy's `follow` loop (`src/mcp/follow.rs:96-110`), as does the
  attach client's `described` (`attach.rs:311-323`). Each needs to learn from
  the shared code that the close was this one, in a form the guard allows,
  since each now treats it as any other loss. Saying the kind once is the
  shared code's; where it says it (a tab's status, a terminal, a log) differs
  by caller.

**P3, lines 665-666 (F6, F7).** Code read: `proto.rs:607-613`, `accept.rs:212-220`,
`held.rs:343-349`; **pending B** (`a_role_the_jar_does_not_know_is_refused`).

> Old: the token, then capabilities, which version 1 ignores.
>
> New: the token, then capabilities, which version 1 ignores, so a capability
> can only add to what a connection may do, never take from it. A role the
> jar doesn't know is refused with reason 8, never taken for one it knows.

**P4, line 923 (F2).** Code read: `conn.rs:164-195`, `:320-325`, `:426-431`.

> Old: Anything else is refused with reason 4.
>
> New: Any other kind version 1 names is refused with reason 4, or with
> reason 8 when an owner sends a kind only a jar sends. A kind version 1
> doesn't name is skipped, or answered `unsupported`, by its flag, from every
> role.

(Or align the code so a reader's jar-only kind gets 8 as well. Clients never
send one, so either is safe; the text should say what ships.)

**P5, lines 690-692, a lookup (F10, #1788).** Code read: the live jar holds to
it (`conn.rs:164-177`); a held jar doesn't (`held.rs:381-391`). **Pending B and
#1788:** U's `a_held_jars_lookup_keeps_the_frame_rule` holds the held jar
to it, replacing B's `a_held_jars_lookup_skips_or_answers_a_kind_it_does_not_know`
(`contain.rs:356`, dropped), and this sentence describes the held jar only
once #1788 lands.

> Old: A lookup: no token, one question, `describe` or `ping`, answered and
> then closed, and closed unasked after 5 seconds.
>
> New: A lookup: no token, one question, `describe` or `ping`, answered and
> then closed, and closed unasked after 5 seconds. A frame it sends that the
> jar skips or answers `unsupported` is not its question.

With the held lookup fixed to match: `Ok(None)` reads the next frame, and
`UnknownCritical` answers `unsupported` and reads the next, as `carried` does
(`held.rs:195-203`).

**P6, lines 1000-1001 (F4).** Code read: the sites listed after it.

> Old: and the wording of a description's values and of a refusal's text,
> which are for people to read.
>
> New: the wording of a refusal's text, and of a description's values but
> those a client acts on: `owner` (`connected`, or beginning `none`),
> `owner_left` (`detached`, `silent` or `closed`), `pid`, `program_pid` and
> `owner_pid` (decimal; `owner_pid` empty for none), `build`, whether `exit`
> is there, and each pair an owner set, given back as it was set.

The sites: `owner` at `src/pane/jar/session.rs:269`, `take.rs:118`, `take.rs:455`,
`src/pane/jar/orphans.rs:65` and `src/pane/jar/attach.rs:423`; `owner_left` at
`state.rs:217-231`, crate `attach.rs:434-444` and `src/pane/jar/session.rs:109`;
`build` at `src/pane/jar/store.rs:363` and `src/app/jar_upgrades.rs:258`;
`owner_pid` at `src/pane/jar/shutdown.rs:140`; `program_pid` at
`src/pane/jar/attach.rs:132`; `exit` at `src/pane/jar/attach.rs:334`,
`src/pane/jar/session.rs:317` and `src/pane/jar/ending.rs:102`; `owner_mcp` at
`src/pane/jar/mod.rs:474`.

**P7, after line 985 (F5).** Code read: `describe.rs:101-102`.

> New: A later jar gives a key of its own a name no 3.0 spyc sets (`is`,
> `command`, `pane_id`, `label`, `agent`, `project`, `project_home`,
> `owner_mcp`, `terminal`), and a client reads the first pair of a key: the
> jar's own pairs come before its owner's.

**P8, after line 969: the kind-number note above (F8).** Code read.

**Kind 120, which the note's jar-to-client range holds.** `DIFFER` is defined
at `proto.rs:314-315`: the kind of the note only a jar built to differ sends
(`--features differ`, CI's alone: `Makefile:134-138` builds it from the tree
being tested). Its other uses: `proto.rs:394`, encoding `Msg::Differ`;
`proto.rs:451-457`, the encoder's flag choice (`kind == UPGRADED || kind ==
DIFFER` is sent ancillary); `proto.rs:568-569`, decoding it; and the greeting
that sends it, `accept.rs:308-321`. The variant, its encoding, its decoding
and the greeting are compiled into the differ build alone (`proto.rs:249`,
`:393`, `:568`, `accept.rs:316`), but the constant and the flag choice are in
every build: **a shipped jar contains it**, though none sends 120, and one
that meets 120 reads it as a kind it doesn't know (ancillary, so skipped). It
isn't test-only, so this branch leaves it. **Decided in round 3: the note
stands as written, with no carve-out,** and 120 moves into 240 to 254
(`proto.rs:315`, and the comment at `:283`) as its own `fix(jar)`, by another
agent. **The move is pending that fix:** until it lands, a jar built to differ
sends a kind the note's jar-to-client range would one day give to a released
kind. The move changes the wire of no shipped jar (none sends or decodes 120),
and the differ build is made from the tree under test each run
(`Makefile:136`, `:148`), so no fixture holds the old number. The compatibility test's unknown kinds stay 59 and 60
(`tests/jar_compat.rs`, `UNKNOWN_CRITICAL` and `UNKNOWN_ANCILLARY`): round 2
moved them to 240 and 241, and the owner's ruling after round 7 put them back,
as a test of a released binary standing in for a later kind uses a number
from that kind's range that no release assigns. Every jar it drives, released
or this build, knows neither number.

**P9, lines 1092-1102, "How the protocol grows" (F7).** Code read.

> New, three bullets after the first:
>
> - **A restriction is a new role or a new kind, never a capability,** since
>   a jar that ignores a capability grants what it grants without it.
> - **A new kind is laid out to grow:** its fixed fields first, and anything
>   after them length-prefixed, since a payload whose last field runs to the
>   frame's end can't grow.
> - **Remote use rides SSH:** a jar on another host is started, reached and
>   upgraded through SSH (its command, a forwarded socket, a copied binary),
>   so version 1 needs no transport of its own.

**P10, line 1015, `OWNER_DEADLINE` (F11, #1789).** Code read: `conn.rs:164-178`.
The owner ruled the fix in, 3.0.x, so the new text describes the code once
#1789 lands.
Proposed with a code fix rather than as a description of today's code: set
`last_heard` ahead of the match on the frame, so any whole frame is hearing
from the owner.

> Old: How long a jar goes without hearing from its owner before it ends the
> owner's lease
>
> New: How long a jar goes without a whole frame from its owner, of any kind,
> before it ends the owner's lease

If the code stays, the text should say "a frame of a kind the jar knows"
instead: a later owner whose only traffic a 3.0 jar doesn't know loses its
lease at the deadline.

**P11, line 982, `owner_pid` (C6, F14).** Code read: `describe.rs:68-75`.

> Old: `owner_pid` (the owner's process, when there is one)
>
> New: `owner_pid` (the process at the owner's end of the socket, when there
> is one: over a forwarded socket, the forwarding process on the jar's host)

**P12, line 962, `exited` (F9).** Code read: `proto.rs:190-195`.

> Old: code (i32), whether a signal ended it (u8)
>
> New: code (i32), whether a signal ended it (u8); a signal's number is the
> jar host's own

**P13, lines 825-831, part 1 of "The old image" (F17).** Accepted in round 3
as frozen text; approved in round 4 as corrected below. Code read: `store.rs:92-117`, `:199`; `upgrade.rs:158-160`,
`:247-252`, `:280`, `:297`, `:338-343`; `validation.rs:30-40`, `:69-85`,
`:178-186`. **Pending B** (the round-2 rows on execute bits).

The owner's sentence: "a named file outside the store is copied, made
executable and run only if its validator accepts the handover". **Checked,
and not quite so:** the copy is run before anything accepts it, as its own
validator, twice: `validate` spawns `BINARY validate-handover`
(`validation.rs:78-85`), first while the program is served
(`upgrade.rs:247-252`), then parked (`:280`). What waits on the validator's
acceptance is running it as the jar: the holder (`:297`) and the `exec`
(`:338-343`) both come after the parked validation's `?` at `:280`. The rest
holds: a file outside the store is copied whole and made `0555` whatever its
own bits (`store.rs:104-116`, `:199`), and a store entry runs as it is
(`:96-103`), so one without its execute bits can't start and is rejected,
reason 6 (`validation.rs:37`, `:178-186`). So the sentence below names both
runs. Its place is part 1, which already says "made `0555`" but not what
follows from it; lines 696-702 need nothing, as they already say `BINARY` is
a store entry or the jar's own copy.

> Old:
>
> 1. **One file, in the store.** A binary `upgrade` names that is already an
>    entry of the jar's own store is used as it is. Anything else is copied in
>    once (into the store, or beside the socket for a jar with none; part 8),
>    under a unique private name, and written whole: to a temporary name there,
>    synced, made `0555`, then renamed into place. The jar
>    then validates, holds and `exec`s that one file and never looks the
>    named path up again.
>
> New:
>
> 1. **One file, in the store.** A binary `upgrade` names that is already an
>    entry of the jar's own store is used as it is, so one without its execute
>    bits is rejected (reason 6). Anything else is copied in once (into the
>    store, or beside the socket for a jar with none; part 8), under a unique
>    private name, and written whole: to a temporary name there, synced, made
>    `0555`, then renamed into place, whatever the named file's execute bits.
>    So a named file outside the store is copied, made executable, run as its
>    own validator, and run as the jar only if that validator accepts the
>    handover. The jar then validates, holds and `exec`s that one file and
>    never looks the named path up again.

**P14, `SECURITY.md` lines 157-163, "Where jars listen, and who may connect"
(E4; round 6; approved as worded in round 7; changes with P15).** E4 is the 3.0 review's finding that `SECURITY.md` didn't
describe 3.0 (`docs/drafts/review-3.0/E-security.md:165-173`,
`SYNTHESIS.md:95`); #1420 cleared it (`REMEDIATION.md:44`), and its text is
`SECURITY.md`'s "Jars and sessions" (`:141-225`). Code read for the claim:

- **The client checks no identity of the jar.** `Client::reach` connects by
  path and sends its `hello`, the token in it, before it has read a byte
  (`crates/spyc-jar/src/client.rs:118-139`), and takes any `welcome` that
  comes back (`:108-113`, `:79-86`). No peer check is made on the client's
  side: `peer_pid` (`:145-147`) is read only to learn a jar's pid
  (`take.rs:239-244`).
- **What a client does check is the path.** spyc's `place::connect` and
  `describe` first call `trusted_now` / `trusted` (`src/pane/jar/place.rs:291-311`,
  `:326-330`): both directories this user's, not links and closed to others
  (`:200-216`, `:224-230`), and the socket a socket of this user's
  (`:247-262`). The jar's own `keep_socket` makes the same directory check
  before it binds again (`crates/spyc-jar/src/jar/mod.rs:842-857`), but that
  guards the jar's rebinding, not a client. A process running as the user
  passes every one of these, as does the socket it binds.
- **The jar's side** refuses another user's connection
  (`crates/spyc-jar/src/jar/accept.rs:158`), and a relay of the same user
  passes that too.

> Old (lines 161-163):
>
>   spyc owns, an agent's MCP connection following its tab's jar, and the
>   directory of links each tab's `SSH_AUTH_SOCK` names. A jar whose socket a
>   cleaner deleted listens again only in such a directory.
>
> New:
>
>   spyc owns, an agent's MCP connection following its tab's jar, and the
>   directory of links each tab's `SSH_AUTH_SOCK` names. A jar whose socket a
>   cleaner deleted listens again only in such a directory.
> - Nothing in version 1 proves to a client that it reached a jar: a process
>   running as you can put its own socket at a jar's path, pass each
>   connection on to the jar and read every frame, the token in each
>   `hello` included.

**P15, after line 613, "Threat model" (E4, with P14; round 7).** P14's
statement in the frozen text, so `SECURITY.md` and the protocol say the
same thing. **P14 and P15 change together:** both go in the single
frozen-text PR, and neither lands without the other. Code read: as for P14
(`client.rs:118-139`, `:108-113`; `place.rs:291-311`, `:326-330`;
`accept.rs:158`). Its place is after "What it doesn't cover", which already
puts a same-user process that sets out to do harm outside the token's reach
(lines 607-613); the new paragraph says what such a process can do to a
client, which nothing there names. Lines 611-613, old, exactly:

> an agent runs in a sandbox (Claude Code's, Codex's seatbelt profile), denying
> it the runtime directory is the stronger mitigation, and the spyc skill can say
> so.

New:

> an agent runs in a sandbox (Claude Code's, Codex's seatbelt profile), denying
> it the runtime directory is the stronger mitigation, and the spyc skill can say
> so.
>
> **Nothing in version 1 proves to a client that it reached a jar.** A process
> of the same user can bind its own socket at a jar's path, pass each
> connection on to the jar and read every frame either way, the token in each
> `hello` included.

Round 8: trimmed to say what P14 says and no more, which the owner approved
for folding with P14. Two sentences from round 7 are held for the owner's
ruling on the whole frozen-text PR, not folded: "A client finds a jar by its
socket's path, and sends its `hello` and any token in it before it reads
anything back." and "The `0700` directories keep other users from that path,
and nothing else does."

## Code findings, described and not made

- **The owner link keeps a connection it stopped reading, and its tab loops**
  (F1, **#1790**, 3.0.1): end the connection when the reader meets such a
  kind, end the tab with a status that names it and isn't `detached` (P2's
  note).
- **The held lookup** (F10, **#1788**, 3.0.x, clause 1): mirror `carried`.
- **The owner's lease and unknown frames** (F11, **#1789**, 3.0.x, clause 1):
  count any whole frame, with P10.
- **The owner link matches refusal text** (F12): **#1779**.
- **Same-host assumptions in spyc** (F14): `take.rs:239-244` and the takeover in
  `src/pane/jar/attach.rs` identify processes by the socket's peer. Waits for a
  remote design, as the owner ruled.
- **The client rule, once, in the shared client code** (round 4's design
  ruling; another agent builds it): every caller over `spyc_jar::client`'s
  `Client`, with a guard that no caller handles an unknown critical kind
  itself. What may come free and what may not is under P2.
- **The attach client doesn't say which kind** (F15, **#1796**, 3.0.x, clause
  1, before rc.1): through the shared code, no lines at its own sites; its
  `described` (`attach.rs:311-323`) stops asking again on such a kind met
  after a `welcome` and keeps its asks before one.
- **The proxy doesn't say which kind, and asks again** (F16, **#1797**, 3.0.x,
  clause 1, before rc.1): through the shared code; one attempt for each agent
  request that needs the jar, no timer, the kind logged once, not "names no
  spyc that answers" (`src/mcp/follow.rs:96-110`; `owner_mcp` at
  `src/pane/jar/mod.rs:472-478` drops the error today).
- **Version 1's start grows at its end** (F18, **#1798**, 3.0.x, clause 1):
  `Start::parse` ignores whole NUL-ended fields after the count's arguments
  (`cli.rs:376-378`); the flags stay strict. P1's text assumes it.
- **spyc's program link while it watches** (F19, **#1801**, 3.0.1): on such
  a kind, end the connection and say it (`src/pane/jar/session.rs:174`); free
  with the shared code if it shuts the socket.
- **Version 1's start grows at its end** must be in rc.1's jar (#1798, round
  4).
- **Kind 120** (P8): moves into 240 to 254, a one-line `fix(jar)` by another
  agent; pending.
- **A binary without its execute bits** (F17): no code change; accepted as
  frozen text, P13.

## What wasn't run, and what isn't sure

- **None of part B has run, on macOS or Linux**, and no test has been
  compiled; each is in state (c). The "code read predicts" column is a
  prediction, and nothing above treats it as a result. Round 2 corrected
  round 1's reading of the owner link: the app does drop the outbox of a tab
  that reads `detached`, by taking the tab back (`pane_starts.rs:383`), so the
  lasting failure is the loop, which the round-2 app test counts; the host-level
  test still predicts the lease kept with no app around it.
- **Round 2's open questions, settled by reading in round 3:** what
  `spyc-jar` prints for an error before its `welcome` (the error, by the
  standard library's printing of a `main` that returns an `Err`: the attach
  table); whether a jar finishes an upgrade whose requester closed (yes, under
  P2); how spyc's program-role link meets the rule (F19). None changes the
  client rule.
- **Not settled by reading:** the exact words the standard library prints
  (`Error: ` and the error's `Debug` form) are its own, outside this
  repository, and no test captures `spyc-jar attach`'s standard error on that
  path; whether the program-role connection F19 leaves open costs the jar
  anything, since frames for it queue unread (its outbox's bound wasn't read);
  whether a retake's `take` meets the relay's
  kind itself (then it is asked again inside one retake, `take.rs:281-300`)
  or hands the link a connection that meets it (then the tab is taken back
  again): the app test counts owner connections, which grow either way; and
  whether the store-entry test's jar, run from a copy, takes a first-run scan
  long enough on macOS to matter (it waits through `Jar::until_bound`).
- **Round 4's fixture change, by reading only:**
  - A second name for a listening socket by `hard_link` reaches the same
    socket, as `link(2)` allows any file but a directory on macOS and Linux,
    but no test here has done it; the swap is the fallback, also unrun.
  - The attach premise rests on `SPYC_DEBUG` reaching the session's spyc
    through the session jar's environment, which nothing here clears (read,
    not traced through `^d`'s start of the session), and on the line
    `fix/jar-client-rule` adds: on a build without it the premise fails
    every time, which is why the test-only PR follows that branch. A spyc
    that finds no session socket in its environment (`own_session`) now
    fails the premise too, as it never writes the line. Version 1's
    `describe` names no program connection (`describe.rs:20-102`), so nothing
    on the wire can.
  - The setup's `probe` depends on the session naming the tab's jar before
    its output shows. The debounced autosave after any change suggests it
    does (`src/app/pre_recv.rs:337-342`), but that wasn't followed through.
  - Through a tap the jar names the test as its owner (P11), so the tapped
    tests' `owned_through` reads an open owner connection through the tap
    instead of a pid; the direct tests keep the pid checks (round 5).
  - spyc takes a jar's process from the socket's peer when it has no saved
    one (`take.rs:239-244`). Through a tap that is the test. Whether these
    restored tabs carry a saved process wasn't read; nothing they do signals
    a jar's process or a named owner, but a test through a tap must keep that
    in mind (F14).
- **Linux** is listed not run: no container was used.
- **Not verified by running:** that `spyc-jar attach` prints `[the program
  exited]` to its terminal, as `tests/jar_attach.rs` implies, and that
  `PtyHost::foreground_pgrp` reads a jarred host's last `foreground`.
- **The repository's rules want a refuter on any jar PR before it opens.**
  None was run; the brief didn't ask for one. The test commit is meant to go
  up alone later, with a refuter doing the mutation check.
