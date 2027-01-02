# The jar: version 1, byte for byte

Part of [the jar's overview](../../JAR_PROTOCOL.md): what version 1 freezes,
how two versions meet, how a jar upgrades itself, every kind of message, a
jar's record and its time limits and how the protocol grows.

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
  | 0 | unspecified: a cause no other reason names. Version 1 gives it to a reader or the program when the jar has as many connections as a handover carries, one place kept for the owner; to a first owner when the jar couldn't start its program's process, and the jar then ends; and to a `detach` the jar had no thread for. A later release may give it to a reader, the program or a `detach` for other causes, but to an owner only where its program's start made no process, as spyc reads it from a first owner as nothing having run |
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
  exits with 75 before anything starts, and spyc fails the tab, which says so:
  it never runs the program another way. A jar speaks every version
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
  holds it. A kill is refused all the same once an owner has hung up on the
  program (from 3.1; a 3.0 jar sends it on). The program's `exited` is sent once
  it is reaped and its terminal has nothing left to read, without waiting for
  end-of-file. A signal's number, in `exited`, in a description's `exit` (`signal N`) and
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
  `LISTEN_PID`, `LISTEN_FDNAMES`, `INVOCATION_ID` and `CLAUDECODE` never reach
  the program, by this flag or from the jar's own environment. Without the
  flag the fields after the arguments are read past, as before.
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
gone), which fails the start, `not started`, and `^a R` tries again.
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
