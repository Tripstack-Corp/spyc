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
| F8 | Kind numbers are split by direction only in a code comment, both sides decode every kind they know, and tests use numbers a later version would assign (59, 60, 120) | `proto.rs:283`, `proto.rs:499-572`, `tests/jar_compat.rs:61-62`, `proto.rs:315` | code read. Round 2: 59 and 60 moved to 240 and 241 in this branch's test commit; 120 is in a shipped jar's code, laid out under P8 |
| F9 | `exited` carries the jar host's own signal number, which another OS numbers differently; `signal` alone travels by protocol number | `proto.rs:151-152`, `proto.rs:190-195`, `describe.rs:92-94` | code read |
| F10 | A held jar's lookup closes on an ancillary kind it doesn't know, and on a critical one without `unsupported`, against the frame rule; its carried connections follow the rule | `held.rs:381-391`, `held.rs:195-203` | code read; test written, not run (state (c), predicted red). **#1788**, 3.0.x, clause 1 |
| F11 | A frame the jar skips or answers `unsupported` doesn't count as hearing from its owner: the lease's clock moves only on a known frame | `conn.rs:164-178`, `JAR_PROTOCOL.md:1015` | code read. **#1789**, 3.0.x, clause 1, with P10 |
| F12 | The owner link matches a refusal's text, against "acts on the reason, never the text" (#1773 and #1779, open, remove it). A refusal names no request, so a later reason during an upgrade leaves the upgrade waiting its whole wait | `link.rs:167-171`, `link.rs:219`, `src/pane/jar/mod.rs:480-509` | code read. **#1779** |
| F13 | A frame must arrive whole by a deadline (a `hello` 5 s from accept, a reader's frame 5 s, an owner's within its lease): a large snapshot over a slow forwarded link costs the owner its lease | `jar/mod.rs:423`, `accept.rs:216`, `conn.rs:159-163` | code read |
| F14 | spyc's own client code assumes one host where the frozen text doesn't: the jar's process taken from the socket's peer, a takeover's signal to `owner_pid`, a lock read beside the socket's path | `take.rs:239-244`, `src/pane/jar/attach.rs:4-11` and `:495`, `client.rs:396-402` | code read. Waits for a remote design (the owner's ruling) |
| F15 | The attach client, meeting a critical kind it doesn't know once welcomed, closes its connection, so the lease goes, and doesn't attach again, but says only `[the connection closed]`: the kind goes with the dropped error. Before its `welcome` it does say it, as the command's error | crate `attach.rs:250`, `:181-182`, `:443`, `:95`; `:152`, `proto.rs:276` | code read; no test holds "says which kind". Clause 1, as the brief sorts the attach client |
| F16 | The MCP proxy's lookup, meeting one, drops its connection and asks again every 250 ms until its wait ends, then logs that the jar "names no spyc that answers": the kind is never said, and the log names another cause | `client.rs:413-423`, `src/pane/jar/mod.rs:472-478`, `src/mcp/follow.rs:96-110` | code read; no test holds "says which kind". Clause 1, as the brief sorts the proxy |
| F17 | An upgrade to a binary outside the store that lacks its execute bits isn't refused: the jar's copy of it is made `0555` and runs. Only a store entry, which runs as it is, is refused for its bits (reason 6). A question for the owner, not a defect | `store.rs:92-117`, `store.rs:199`, `validation.rs:30-40`, `validation.rs:178-186` | code read; tests written, not run |
| F18 | Version 1's start can't grow: a field after the last argument, bytes without a NUL, or a flag version 1 doesn't name, each fails the start before the jar binds its socket | `cli.rs:349-381`, `cli.rs:233-256`, `cli.rs:121-127` | code read. Feeds P1 |

Where a path has no directory: `proto.rs`, `client.rs`, `cli.rs`, `held.rs`,
`validation.rs`, `state.rs`, `store.rs` and the crate's `attach.rs` are in
`crates/spyc-jar/src/`; `conn.rs`, `accept.rs`, `describe.rs` and `jar/mod.rs` in
`crates/spyc-jar/src/jar/`; `link.rs` and `take.rs` in `src/pane/jar/`;
`pre_recv.rs` and `pane_starts.rs` in `src/app/`.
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
| an unknown critical kind, jar to client: what the client then does | `src/pane/jar/growth_tests.rs` `the_owner_link_meeting_an_unknown_critical_kind_carries_on_or_lets_go` | owner link | (c) | n/a: it holds the client to the rule proposed in P2 | **red**: the reader ends (`link.rs:329-346`) and the tab reads `detached`, but the outbox's writer pings on (`client.rs:344-371`, every 2 s, `src/pane/jar/mod.rs:642`), so the jar keeps a lease nothing reads; with no app around the host, nothing severs it, and the test ends at its hang guard. In the app it loops instead: the next row |
| the same | `tests/jar_growth.rs` `the_attach_client_meeting_an_unknown_critical_kind_carries_on_or_lets_go` | attach client | (c) | n/a | green: it closes its outbox and ends, `[the connection closed]` (crate `attach.rs:181-188`, `:443`) |
| the same | `tests/jar_growth.rs` `a_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on`; `src/pane/jar/growth_tests.rs` `the_mcp_proxys_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on` | MCP proxy | (c) | n/a | green: the lookup errs, `owner_mcp` is `None`, and the proxy asks again until its wait ends (`src/mcp/follow.rs:94-112`) |
| an unknown refusal reason | `src/pane/jar/growth_tests.rs` `the_owner_link_says_a_refusal_with_an_unknown_reason_and_carries_on` | owner link | (c) | `UpgradeAnswer::refused` mapping an unknown reason to a known answer | green: said as a note, and the link carries on (`link.rs:321-327`, `:167-178`) |
| the same | `tests/jar_growth.rs` `the_attach_client_refused_with_an_unknown_reason_ends` | attach client | (c) | its reconnect taking an unknown reason for 2 | green (crate `attach.rs:457-463`) |
| the same | `tests/jar_growth.rs` `a_lookup_refused_with_an_unknown_reason_is_an_error` | MCP proxy | (c) | `Refusal` rewriting the reason | green (`client.rs:111`) |
| round 2: the tab's end state once its owner link meets an unknown critical kind: its connection closed by spyc, the jar ownerless, one owner connection only (no retake) over 150 rounds of the loop's pre-`recv` steps, and the kind said; owner connections and retakes counted and reported | `src/app/harness_tests/jar_later_kind.rs` `a_tab_that_meets_a_critical_kind_it_does_not_know_lets_go_and_settles` (this build's jar behind a relay that adds kind 250, critical, after each owner's `welcome`) | owner link, in the app | (c) | once #1790 is fixed: the owner link ending as `Lost::Held` (`detached`) on an unknown critical kind again | **red**, a loop: the tab reads `detached` (`link.rs:329-346`), so `retake_lapsed_tabs` takes it back at the next pre-`recv` step (`pre_recv.rs:211`, `pane_starts.rs:350-414`), severing the old connection first (`pane_starts.rs:383`, `src/pane/jar/mod.rs:587-588`), and the new connection meets the kind again; nothing names it |
| round 2: an upgrade target for another machine (an ELF header for the other arch) is rejected, 6, never busy, 5 | `tests/jar_process/answers.rs` `an_upgrade_to_a_program_for_another_machine_is_rejected` | jar | (c) | `the_binarys_fault` no longer counting `ENOEXEC` (`validation.rs:38`); where the platform hands the file to `/bin/sh`, a validator's non-zero exit read as busy | green: `ENOEXEC` is the binary's fault (`validation.rs:38`, `:178-186`) |
| round 2: a file that is no program (text without `#!`, mode 0644; zeros, mode 0755) is rejected, 6 | `tests/jar_process/answers.rs` `an_upgrade_to_a_file_that_is_no_program_is_rejected` | jar | (c) | the same two | green: the copy is made `0555` (`store.rs:199`) and can't run, or runs through a shell that fails or proves nothing (`validation.rs:62-65`) |
| round 2: a store entry without its execute bits is rejected, 6 | `tests/jar_process/answers.rs` `an_upgrade_to_a_store_entry_without_its_execute_bits_is_rejected` | jar, run from a store of its own | (c) | `the_binarys_fault` no longer counting `PermissionDenied` (`validation.rs:37`) | green: an entry of the jar's store runs as it is (`store.rs:96-103`), and its start is refused with `EACCES` |
| round 2: a jar's binary outside the store without its execute bits is never busy | `tests/jar_process/answers.rs` `an_upgrade_to_a_jar_without_its_execute_bits_is_never_busy` | jar | (c) | the copy left `0600` (`store.rs:199`) with `the_binarys_fault` no longer counting `PermissionDenied` | green, as an upgrade: the copy is made `0555` and runs (F17) |
| round 2: a held jar's lookup skips an unknown ancillary kind and answers an unknown critical one `unsupported`, then answers its question | `tests/jar_process/contain.rs` `a_held_jars_lookup_skips_or_answers_a_kind_it_does_not_know` | held jar: lookup | (c) | once #1788 is fixed: the held lookup returning on `Ok(None)` again | **red**: the held lookup returns on either (`held.rs:381-391`), and the test fails "the held jar closed the lookup instead" |

Notes on B:

- **Roles and directions.** "Every role" on the jar covers owner, reader,
  lookup and program. The program's role runs this test binary as the jar's
  program (`program_role_helper`), since the jar knows its program by the
  kernel's pid (`accept.rs:235-243`). Jar-to-client covers the three clients
  the brief names. A fourth 3.0 client is untested: spyc's program-role link
  to its own session jar (`src/pane/jar/session.rs:257-279`), which reads
  through the same `Client::recv` and ignores what it doesn't match.
- **Not covered:** a released 3.0 jar (these drive this build;
  `tests/jar_compat.rs` drives released ones, and round 2 moved its unknown
  kinds from 59 and 60 to 240 and 241, where P8 keeps numbers no release
  takes); "says which kind" for the attach client and the proxy (F15, F16),
  which round 1's tests don't assert; spyc's program-role link to its own
  session jar against P2's client rule. A binary for another machine was
  already tested on `main` as a PowerPC Mach-O header
  (`tests/jar_process/answers.rs:357-380`), which this branch neither ran nor
  changed.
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
  `#[cfg(test)] mod growth_tests;` in `src/pane/jar/mod.rs` and
  `mod jar_later_kind;` in `src/app/harness_tests/mod.rs`, both in the paths
  of the coordinator's scope 16; the round-2 tests in
  `tests/jar_process/answers.rs` and `contain.rs`, appended; and the two
  constants in `tests/jar_compat.rs`.

## The client rule, client by client

P2's client half against the two 3.0 clients the brief sorts to clause 1, by
reading `main`, for every frame each one reads. The rule's parts: **(R1)** skip
a kind it doesn't know that isn't critical; **(R2)** on a critical kind it
doesn't know, close, so a lease goes, say which kind, and don't connect again
on its own to meet it; **(R3)** read a fixed payload grown at its end as before.
Every frame goes through `Client::recv`, which skips what the decoder skips
(`client.rs:212`) and returns the decoder's error for a critical kind it
doesn't know (`client.rs:213`, `proto.rs:570`).

**The attach client** (`spyc-jar attach`, crate `attach.rs`):

| Where it reads | Case | What the code does | Where | Meets the rule |
|---|---|---|---|---|
| the first connection's `welcome` | (a) unknown critical | `recv` errs, so `connect` errs, and `relay` returns the error: the command ends with it, and the error names the kind; the connection is dropped, and the jar lets go of the lease it granted at the `hello` | `attach.rs:152`, `client.rs:109`, `proto.rs:276`, `cli.rs:90-96`, `accept.rs:273-275`, `conn.rs:442-458` | R2: yes (the printing is assumed, see "not settled") |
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
| the lookup it asks why (`described`, over `client::describe`) | (a) unknown critical | the lookup errs and is dropped; asked again while the jar's lock is held, for at most 20 s, then it ends `[the connection closed]` | `attach.rs:311-323`, `:49`, `:443`, `client.rs:413-423` | R2: closes, yes; asks again within its own bound, which "on its own" allows only if read as the client's question; says which kind, **no** (F15) |
| | (b) unknown ancillary | skipped | `client.rs:212` | R1: yes |
| | (c) grown `welcome`; a `description` grown by a pair it doesn't know, or an `owner_left` word it doesn't know | the `welcome` as above; pairs read to the end and a key it doesn't know passed over; a word it doesn't know reads as none, and it ends | `proto.rs:631-639`, `attach.rs:434-443`, `state.rs:227-231` | R3: yes |

**The MCP proxy** (`src/mcp/follow.rs` over `owner_mcp`, `place::describe` and
`client::describe`; a lookup, so it holds no lease):

| Where it reads | Case | What the code does | Where | Meets the rule |
|---|---|---|---|---|
| the `welcome` | (a) unknown critical | `connect` errs; `describe` returns the error; `owner_mcp` makes it `None`; `follow` asks again every 250 ms until its wait ends, then logs "the pane's jar names no spyc that answers" and returns `None`; each lookup's connection is dropped | `client.rs:414`, `:109`, `src/pane/jar/place.rs:328-330`, `src/pane/jar/mod.rs:472-474`, `src/mcp/follow.rs:96-110`, `:21` | R2: closes, yes (no lease); asks again, bounded by its wait; says which kind, **no**, and the log names another cause (F16) |
| | (b) unknown ancillary | skipped | `client.rs:212` | R1: yes |
| | (c) grown `welcome` | read as before | `proto.rs:520-527` | R3: yes |
| | `refused`, any reason | an error, so `None`, and asked again | `client.rs:111`, `src/pane/jar/mod.rs:474` | n/a |
| after its `describe` | (a) unknown critical | `recv` errs: as for the `welcome` | `client.rs:418` | as above (F16) |
| | (b) unknown ancillary | skipped; a known frame other than `description` is passed over too, for up to 2 s | `client.rs:212`, `:416-421` | R1: yes |
| | (c) a `description` grown by a pair it doesn't know | pairs read to the end; `owner_mcp` found by its key | `proto.rs:631-639`, `src/pane/jar/mod.rs:475-477` | R3: yes |
| | a `description` with bytes after its last pair that aren't a whole pair | malformed: an error, `None`, asked again | `proto.rs:641-645` | n/a: a `description` grows by whole pairs only |

**What the tables find.** Both clients skip, close and read grown payloads as
the rule asks, and neither keeps a connection it stopped reading. Neither says
which kind it met once welcomed: F15 (the attach client) and F16 (the proxy),
each clause 1 as the brief sorts it. Both fixes are a line or two of saying
what the code already holds, and neither changes the wire. One note on
"doesn't connect again on its own": the attach client's lookup and the proxy
each ask again within a bound of their own (20 s; the proxy's wait), each ask
meeting the kind once more. If the owner reads the rule as forbidding that,
it is a third finding; this draft reads those asks as the client's own
questions, bounded, and so allowed.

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

**P1, lines 656-657 and 998-999 (F3, F18).** Code read: `cli.rs:104-130`,
`:233-256`, `:341-404`, `:410-422`. The owner sees the old and the new text
before it goes in.

Lines 656-657, old, exactly:

> none of it on the command line, which `ps` shows. Starter and jar are
> always one build, so the input changes with it.

New:

> none of it on the command line, which `ps` shows. A jar reads version 1's
> flags and input as version 1 lays them out, whichever build started it, and
> fails a start with a flag or a field version 1 doesn't name before it binds
> its socket, so neither grows within the version. A start that needs more
> names a later version, and a starter whose jar exits with 75 may start it
> again with version 1's.

Lines 998-1000, old, exactly:

> **Not frozen:** the start's flags after `--wire`, which belong to the version
> it names (and the token of 16 bytes or more on standard input, which then
> closes); where spyc keeps tokens; and the wording of a description's values

New (P6 also changes the rest of this sentence):

> **Not frozen:** which of its version's flags a start passes after `--wire`,
> and their values (the token, 16 bytes or more, is on standard input, which
> then closes); where spyc keeps tokens; and the wording of a description's values

And line 1239, in decision M's record, which says the same as 998 and would
then contradict it:

> Old: The start's flags after `--wire` aren't frozen, and an upgrade
>
> New: Which of its flags a start passes isn't frozen, and an upgrade

**Can version 1's start grow? No (F18).** Read in `cli.rs` on `main`:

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

So a later starter that needs a new start field can't add it to version 1. Its
alternatives:

1. **A new `--wire` version** with its own layout. A 3.0 jar exits 75 before it
   reads anything (`cli.rs:106-119`, `JAR_PROTOCOL.md:646-650`), and the starter
   starts it again with version 1's flags and input, as the new P1 sentence
   says. Over SSH, 75 comes back as the remote command's status. A later jar
   speaks version 1 beside its own (line 790-791), so it reads either.
2. **A frame after the `hello`,** for what can wait until the first owner
   connects (with a hold, decision M, the program itself waits for that
   owner): a new owner kind sent critical, which a 3.0 jar answers
   `unsupported` (P2), so the starter learns at once and goes without.

What it can't be is a field appended to version 1's input, or a flag added to
version 1's set: both fail the start on every 3.0 jar.

**P2, lines 660-662 (F1, F2, F15, F16): the frame rule, with the client's
half.** Code read for the jar's side (`conn.rs:164-177`, ahead of the role check
at `:184`), and for each client in "The client rule, client by client" below.
**Pending B** for the jar in every role
(`an_unknown_ancillary_kind_is_skipped_in_every_role`,
`an_unknown_critical_kind_is_answered_unsupported_and_the_connection_kept`,
`a_program_meets_the_growth_rules`) and for each client (the round-1 client
tests and `a_tab_that_meets_a_critical_kind_it_does_not_know_lets_go_and_settles`).

> Old: Flag `0x80` marks a frame critical: a jar that doesn't know a critical
> kind answers `unsupported` and keeps the connection, and one it doesn't know
> that isn't critical it skips.
>
> New: Flag `0x80` marks a frame critical: a jar that doesn't know a critical
> kind answers `unsupported` and keeps the connection, and one it doesn't know
> that isn't critical it skips, whatever the connection's role. A jar sends a
> critical kind version 1 doesn't name only to a connection whose `hello`
> listed the capability that brings it. A client skips a kind it doesn't know
> that isn't critical. A client that meets a critical kind it doesn't know
> closes its connection, so an owner's lease goes with it, and says which kind
> it met; it doesn't answer `unsupported`, which only a jar sends, and doesn't
> connect again on its own to meet the same kind.

Why closing, by role, and where closing loses something:

- **Why not skip it.** A kind is critical because "a reader that doesn't know
  one can't safely carry on without it" (`proto.rs:317-318`). There is no
  frame to tell the jar: `unsupported` is a jar's kind, which an owner that
  sends it is refused for with reason 8 (`conn.rs:426-431`) and any other role
  with 4 (`conn.rs:320-325`). So "says" means to the client's own user: the
  tab, the terminal, the log.
- **Owner** (spyc's owner link; the attach client). Closing ends the lease and
  nothing else: the jar records `owner_left` `closed`, tells the program
  `detached`, and keeps the program running and its output for the next
  owner's replay (`conn.rs:442-467`); an `exited` not yet acknowledged goes to
  the next owner (`accept.rs:276`). **Where it loses something:** a jar
  started with `--linger-ownerless-ms` ends its program that long after its
  owner goes, at once for 0 (`cli.rs:244-250`), so there closing ends the
  program. spyc passes no such flag (nothing in `src/` names it), and a
  starter that passes one chose that ending, so the rule can stand, though the
  text may want to say so beside the flag. An upgrade the owner asked for
  answers on that connection; whether the jar goes on with it after its
  requester closes wasn't read this round.
- **"Doesn't connect again on its own."** Without it, spyc's tab loops: it
  reads `detached`, is taken back at the next pre-`recv` step, and meets the
  kind again (F1's round-2 reading). With P2's second sentence a jar that
  keeps the text never sends a 3.0 client such a kind, so the rule governs a
  faulty jar, or a capability misread, where settling and saying is safest.
- **Reader:** holds nothing, loses nothing.
- **Lookup** (the MCP proxy's): holds nothing; its question goes unanswered,
  and the proxy asks again within its own wait (`src/mcp/follow.rs:96-110`).
  Each ask meets the kind again, bounded by that wait, which the rule's "on its
  own" allows: the proxy asks for a request the agent made.
- **Program** (spyc's link to its own session jar,
  `src/pane/jar/session.rs:257-279`): closing loses `attached` and `detached`
  until it connects again. Not read further this round.

What this asks of code, not of the text: the owner link, when its reader meets
such a kind, ends its connection (an `abort` of `link.out` beside `set_exit` in
`link.rs:329-346`), ends the tab with a status that names the kind and isn't
`detached`, so `retake_lapsed_tabs` leaves it (#1790); the attach client keeps
the error it drops at `attach.rs:250` to say it (F15); the proxy says it in its
log (F16).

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
#1788:** `a_held_jars_lookup_skips_or_answers_a_kind_it_does_not_know` is
predicted red on `main`, and this sentence describes the held jar only once
#1788 lands.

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
isn't test-only, so this branch leaves it. Two ways:

1. **Move it into 240 to 254** (`proto.rs:315`, and the comment at `:283`).
   A change to the jar crate, so a jar PR with its refuter, but no change on
   the wire of any shipped jar: none sends or decodes 120. The differ build is
   made from the tree under test each run (`Makefile:136`, `:148`), so no
   fixture holds the old number, and no 3.0 release is tagged yet.
2. **Keep 120 and carve it out** in the note ("64 to 127 from a jar to a
   client, but 120, which only a jar built to differ sends"). No code change,
   but frozen text then names a CI-only build and keeps a hole in a
   direction's range for good.

Recommended: 1, before rc.1, as its own `fix(jar)` commit beside the
frozen-text PR, so the note holds without an exception. (It stays free after
the tag too, since no release decodes 120, but the note should not name a
number it doesn't keep.) What this branch did change, test-only: the
compatibility test's unknown kinds, 59 and 60, which version 1's own
client-to-jar range would one day assign, are 240 and 241
(`tests/jar_compat.rs`, `UNKNOWN_CRITICAL` and `UNKNOWN_ANCILLARY`); its
callers use the constants (`tests/jar_compat.rs:177-185` on `main`), and every jar it
drives, released or this build, knows neither number.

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
- **The attach client and the proxy don't say which kind** (F15, F16): keep the
  error the attach client drops at `attach.rs:250` and print it with its end;
  have the proxy log the lookup's error rather than "names no spyc that
  answers". Clause 1 as the brief sorts both; no issue yet.
- **Kind 120** (P8): move it into 240 to 254, a one-line `fix(jar)` before rc.1.
- **A binary without its execute bits** (F17): no change proposed; the owner
  says whether the jar should honour the bits of a file it copies.

## What wasn't run, and what isn't sure

- **None of part B has run, on macOS or Linux**, and no test has been
  compiled; each is in state (c). The "code read predicts" column is a
  prediction, and nothing above treats it as a result. Round 2 corrected
  round 1's reading of the owner link: the app does drop the outbox of a tab
  that reads `detached`, by taking the tab back (`pane_starts.rs:383`), so the
  lasting failure is the loop, which the round-2 app test counts; the host-level
  test still predicts the lease kept with no app around it.
- **Round 2, not settled by reading:** what the `spyc-jar` binary prints for an
  error `relay` returns before its `welcome` (F15 assumes the error's text,
  "unknown critical frame kind N", reaches the terminal, as a `main` returning
  an `anyhow::Result` prints it; the binary's `main` wasn't read); whether a
  jar finishes an upgrade whose requester closed; how spyc's program-role link
  to its session jar meets P2; whether a retake's `take` meets the relay's
  kind itself (then it is asked again inside one retake, `take.rs:281-300`)
  or hands the link a connection that meets it (then the tab is taken back
  again): the app test counts owner connections, which grow either way; and
  whether the store-entry test's jar, run from a copy, takes a first-run scan
  long enough on macOS to matter (it waits through `Jar::until_bound`).
- **Linux** is listed not run: no container was used.
- **Not verified by running:** that `spyc-jar attach` prints `[the program
  exited]` to its terminal, as `tests/jar_attach.rs` implies, and that
  `PtyHost::foreground_pgrp` reads a jarred host's last `foreground`.
- **The repository's rules want a refuter on any jar PR before it opens.**
  None was run; the brief didn't ask for one. The test commit is meant to go
  up alone later, with a refuter doing the mutation check.
