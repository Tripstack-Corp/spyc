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

## Findings, in short

| # | Finding | Where | Evidence |
|---|---|---|---|
| F1 | The frame rule says what a jar does with a kind it doesn't know, and nothing of a client. 3.0's clients skip an unknown ancillary kind and fail on an unknown critical one, each differently; the owner link marks its tab `detached` and stops reading, but nothing closes its connection, whose writer goes on pinging | `JAR_PROTOCOL.md:658-662`, `client.rs:210-214`, `link.rs:329-346`, `client.rs:344-371` | code read; pending B |
| F2 | "Anything else is refused with reason 4" is untrue of a kind the jar doesn't know (skipped or `unsupported` in every role), and a jar's own kind sent by an owner is refused with 8, by any other role with 4 | `JAR_PROTOCOL.md:920-923`, `conn.rs:164-195`, `conn.rs:320-325`, `conn.rs:426-431` | code read |
| F3 | "Starter and jar are always one build, so the input changes with it" blocks a jar started by another build (future 2), and contradicts "a jar speaks every version from 1 to its own" | `JAR_PROTOCOL.md:656-657`, `:790-791`, `:998-999`, `cli.rs:109-118`, `cli.rs:236-255`, `cli.rs:341-372` | code read |
| F4 | The text calls every description value "for people to read", but 3.0 clients act on the values of eight keys | `JAR_PROTOCOL.md:998-1001` and the sites under P6 | code read |
| F5 | A jar's own describe keys and its owner's pairs share one list, read by first match: a later jar key with a name a 3.0 spyc sets collides | `describe.rs:101-102`, crate `attach.rs:205-208` | code read |
| F6 | A role the jar doesn't know is refused with reason 8, in the live jar and in a held one; the text doesn't say so, and future 7 depends on it | `proto.rs:605-607`, `accept.rs:212-220`, `held.rs:343-349` | code read; pending B |
| F7 | A capability can only add: a jar that ignores it grants what it grants without it. So a restriction (future 7) can never be a capability; the text doesn't say so | `JAR_PROTOCOL.md:663-666`, `:1092-1093` | code read |
| F8 | Kind numbers are split by direction only in a code comment, both sides decode every kind they know, and tests use numbers a later version would assign (59, 60, 120) | `proto.rs:283`, `proto.rs:499-572`, `tests/jar_compat.rs:61-62`, `proto.rs:315` | code read |
| F9 | `exited` carries the jar host's own signal number, which another OS numbers differently; `signal` alone travels by protocol number | `proto.rs:151-152`, `proto.rs:190-195`, `describe.rs:92-94` | code read |
| F10 | A held jar's lookup closes on an ancillary kind it doesn't know, and on a critical one without `unsupported`, against the frame rule; its carried connections follow the rule | `held.rs:381-391`, `held.rs:195-203` | code read; no test |
| F11 | A frame the jar skips or answers `unsupported` doesn't count as hearing from its owner: the lease's clock moves only on a known frame | `conn.rs:164-178`, `JAR_PROTOCOL.md:1015` | code read |
| F12 | The owner link matches a refusal's text, against "acts on the reason, never the text" (#1773 and #1779, open, remove it). A refusal names no request, so a later reason during an upgrade leaves the upgrade waiting its whole wait | `link.rs:167-171`, `link.rs:219`, `src/pane/jar/mod.rs:480-509` | code read |
| F13 | A frame must arrive whole by a deadline (a `hello` 5 s from accept, a reader's frame 5 s, an owner's within its lease): a large snapshot over a slow forwarded link costs the owner its lease | `jar/mod.rs:423`, `accept.rs:216`, `conn.rs:159-163` | code read |
| F14 | spyc's own client code assumes one host where the frozen text doesn't: the jar's process taken from the socket's peer, a takeover's signal to `owner_pid`, a lock read beside the socket's path | `take.rs:239-244`, `src/pane/jar/attach.rs:4-11` and `:495`, `client.rs:396-402` | code read |

Where a path has no directory: `proto.rs`, `client.rs`, `cli.rs`, `held.rs`,
`validation.rs`, `state.rs` and the crate's `attach.rs` are in
`crates/spyc-jar/src/`; `conn.rs`, `accept.rs`, `describe.rs` and `jar/mod.rs` in
`crates/spyc-jar/src/jar/`; `link.rs` and `take.rs` in `src/pane/jar/`.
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
| an unknown critical kind, jar to client: what the client then does | `src/pane/jar/growth_tests.rs` `the_owner_link_meeting_an_unknown_critical_kind_carries_on_or_lets_go` | owner link | (c) | n/a: it holds the client to the rule proposed in P2 | **red**: the reader ends (`link.rs:329-346`) and the tab reads `detached`, but the outbox's writer pings on (`client.rs:344-371`, every 2 s, `src/pane/jar/mod.rs:642`), so the jar keeps a lease nothing reads, and a take-back is refused as owned (`take.rs:231`); the test would end at its hang guard |
| the same | `tests/jar_growth.rs` `the_attach_client_meeting_an_unknown_critical_kind_carries_on_or_lets_go` | attach client | (c) | n/a | green: it closes its outbox and ends, `[the connection closed]` (crate `attach.rs:181-188`, `:443`) |
| the same | `tests/jar_growth.rs` `a_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on`; `src/pane/jar/growth_tests.rs` `the_mcp_proxys_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on` | MCP proxy | (c) | n/a | green: the lookup errs, `owner_mcp` is `None`, and the proxy asks again until its wait ends (`src/mcp/follow.rs:94-112`) |
| an unknown refusal reason | `src/pane/jar/growth_tests.rs` `the_owner_link_says_a_refusal_with_an_unknown_reason_and_carries_on` | owner link | (c) | `UpgradeAnswer::refused` mapping an unknown reason to a known answer | green: said as a note, and the link carries on (`link.rs:321-327`, `:167-178`) |
| the same | `tests/jar_growth.rs` `the_attach_client_refused_with_an_unknown_reason_ends` | attach client | (c) | its reconnect taking an unknown reason for 2 | green (crate `attach.rs:457-463`) |
| the same | `tests/jar_growth.rs` `a_lookup_refused_with_an_unknown_reason_is_an_error` | MCP proxy | (c) | `Refusal` rewriting the reason | green (`client.rs:111`) |

Notes on B:

- **Roles and directions.** "Every role" on the jar covers owner, reader,
  lookup and program. The program's role runs this test binary as the jar's
  program (`program_role_helper`), since the jar knows its program by the
  kernel's pid (`accept.rs:235-243`). Jar-to-client covers the three clients
  the brief names. A fourth 3.0 client is untested: spyc's program-role link
  to its own session jar (`src/pane/jar/session.rs:257-279`), which reads
  through the same `Client::recv` and ignores what it doesn't match.
- **Not covered:** a held jar's lookup (F10; held mode needs a failed resume,
  which `tests/jar_process/contain.rs` reaches with fault points, not tried
  here); a released 3.0 jar (these drive this build; `tests/jar_compat.rs`
  drives released ones, and its unknown kinds 59 and 60 sit where P8 would
  move them).
- **Where pending work changes an answer.** #1773 and #1779 (a client shows a
  refusal's text, bounded, never matches it) change what the owner link's
  note says, not whether it carries on; the refusal test checks only that the
  text appears. Slice U's queued changes: the connection caps, with the
  owner's slot kept, bear on the tests that open several connections to one
  jar; its snapshot byte cap on the relay test's 32 KiB snapshot, which should
  stay under any cap; and #1602's rule, a peer's half-close counted as the
  owner gone, bears on the relay, whose pump half-closes only when its source
  ends, and on the owner link's red case, which a half-close by spyc would
  turn green. #1785 (kitty flags on take-back) touches none of these. B is to
  run against `main` after U lands, on macOS and Linux.
- **Gate shapes.** No test reads the clock (`deadline_guard`); every wait is
  `Patience`'s. The files are formatted; none has been compiled. The one line
  outside a new file is `#[cfg(test)] mod growth_tests;` in
  `src/pane/jar/mod.rs`, which slice U's scope also lists.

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
from 120 (`proto.rs:315`) into 240 to 254, as do `tests/jar_compat.rs`'s 59 and
60 (`:61-62`), which a later version would otherwise assign; this branch's
tests already use 250 and 251. The decoder already ignores every flag bit but
`0x80` (`proto.rs:570`).

## Proposed changes to `docs/JAR_PROTOCOL.md`

Line numbers are `main`'s at `2f799544e`. Each says what supports it. None
rests on a test (all of B is unrun); **pending B** marks those a test is meant
to confirm before the ruling.

**P1, lines 656-657 (F3).** Code read: `cli.rs:109-118`, `:236-255`, `:341-372`.

> Old: Starter and jar are always one build, so the input changes with it.
>
> New: A jar reads the input and the flags of the version its `--wire` names
> as that version lays them out, whichever build started it, so a starter of
> another build, beside a newer install or on another host over SSH, starts
> it alike. A change to either is a new version, which a jar speaks beside
> the versions before it.

And lines 998-999:

> Old: **Not frozen:** the start's flags after `--wire`, which belong to the
> version it names (and the token of 16 bytes or more on standard input,
> which then closes);
>
> New: **Not frozen:** which of its version's flags a start passes after
> `--wire`, each keeping the meaning its version gave it (the token, of 16
> bytes or more, is on standard input, which then closes);

**P2, lines 660-662 (F1, F2).** Code read for the jar's side (`conn.rs:164-177`,
ahead of the role check at `:184`); **pending B** for every role and for each
client.

> Old: Flag `0x80` marks a frame critical: a jar that doesn't know a critical
> kind answers `unsupported` and keeps the connection, and one it doesn't know
> that isn't critical it skips.
>
> New: Flag `0x80` marks a frame critical: a jar that doesn't know a critical
> kind answers `unsupported` and keeps the connection, and one it doesn't know
> that isn't critical it skips, whatever the connection's role. A client skips
> a kind it doesn't know that isn't critical. A jar sends a client a critical
> kind version 1 doesn't name only when the client's `hello` listed the
> capability that brings it; a client that meets one anyway ends its
> connection. It never answers with `unsupported`, which a jar refuses, and
> never keeps a connection it has stopped reading.

What this asks of code, not of the text: the owner link, when its reader
ends, ends its connection (for instance an `abort` of `link.out` beside
`set_exit` in `link.rs:329-346`) rather than leave the outbox pinging; the
attach client and the proxy's lookup let go already.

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

**P5, lines 690-692, a lookup (F10).** Code read: the live jar holds to it
(`conn.rs:164-177`); a held jar doesn't (`held.rs:381-391`).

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

**P10, line 1015, `OWNER_DEADLINE` (F11).** Code read: `conn.rs:164-178`.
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

## Code findings, described and not made

- **The owner link keeps a connection it stopped reading** (F1): end it when
  its reader ends (P2's note). spyc can be replaced, so this sorts to 3.0.1
  under clause 1 unless the owner rules otherwise; the text rule it serves is
  clause 1's.
- **The held lookup** (F10): mirror `carried`. Clause 1: a held jar can't be
  upgraded, and a 3.0 binary is held whenever it is an upgrade's target and
  can't resume.
- **The owner's lease and unknown frames** (F11): count any whole frame.
  Clause 1, the jar's own behaviour.
- **The owner link matches refusal text** (F12): removed by #1773 and #1779.
- **Same-host assumptions in spyc** (F14): `take.rs:239-244` and the takeover in
  `src/pane/jar/attach.rs` identify processes by the socket's peer. No remote
  design exists yet, so these wait for one.

## What wasn't run, and what isn't sure

- **None of part B has run, on macOS or Linux**, and no test has been
  compiled; each is in state (c). The "code read predicts" column is a
  prediction, and nothing above treats it as a result. The owner link's red
  case in particular is predicted from `client.rs:344-371` and
  `link.rs:329-346`: something that drops the link's outbox when a tab reads
  `detached` would make it green, and the test is what will tell.
- **Linux** is listed not run: no container was used.
- **Not verified by running:** that `spyc-jar attach` prints `[the program
  exited]` to its terminal, as `tests/jar_attach.rs` implies, and that
  `PtyHost::foreground_pgrp` reads a jarred host's last `foreground`.
- **The repository's rules want a refuter on any jar PR before it opens.**
  None was run; the brief didn't ask for one. The test commit is meant to go
  up alone later, with a refuter doing the mutation check.
