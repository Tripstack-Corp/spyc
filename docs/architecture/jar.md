# Architecture: The jar

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): the `spyc-jar` process.

This page is for changing the jar: why its code is as it is. What a jar is and
promises is in [the jar's overview](../JAR_PROTOCOL.md) and the pages it links
to, among them [version 1's format](jars/wire-v1.md).

## A jar's upgrade keeps its sockets in a holder

<!-- SPYC-TRAP: jar-upgrade-holder -->
When a jar replaces its binary (R33), its listener and every connection reach
the new image as `SCM_RIGHTS` on a socketpair. From the `exec` until the new
image receives them, nothing holds them but that message, and macOS flushes a
unix socket whose every reference is in flight whenever its collector runs.
Any unix socket closing anywhere on the machine runs it, and both ends then
read end-of-file: the program lives on, its owner and readers are cut off. So
the upgrade first starts `spyc-jar hold-handover`, which takes copies of the
same sockets and keeps them until the new image has its own and ends it.
It ends on that event, or on the jar's process going, never on a clock: a
holder that let go after 30 s lost every connection when a loaded new image
was slower than that, and one that let go after ten minutes did the same to
a new image stopped that long, leaving a jar whose lock and socket file
said it lived and whose sockets were gone (#2077). Nothing the holder can
see tells a late new image from one that never comes, and one that never
comes is the jar's process itself: the holder goes when it does, and a new
image that hangs, neither taking its descriptors nor ending the holder,
keeps it for as long as that process lives.

The holder learns of that end as it happens, not by asking for its parent
on a clock, which noticed late and woke it ten times a second for nothing.
It watches the jar's process through the kernel: a kqueue's `EVFILT_PROC`
with `NOTE_EXIT` on macOS, a pidfd that polls readable at the exit on Linux
(5.3 and later), both safe calls with no `unsafe` of ours (nix's
`Kqueue::kevent`, rustix's `pidfd_open`). Each names the process, not its
image, so the jar's own `exec` doesn't set it off, and each is the
holder's alone. The other way, a pipe whose write end only the jar's
process holds, kept across its `exec` so the holder reads end-of-file once
that process goes, was not taken: that end would have to stay open, and
not close at an `exec`, in a jar that starts a program, validators and
later holders, each of which would keep it open unless every start closed
it; and it is the old jar that would make the pipe, which no version-1 jar
does. The watch is set before the holder takes anything, and one that
can't set it goes before it answers: busy for want of a descriptor or
memory (`HOLDER_BUSY`), failed otherwise (a kernel without pidfds, or a
sandbox that refuses them, among
them), with the jar running on as it was. The holder
runs in a process group of its own, and one
that doesn't take the blob and answer within 5 s, with the jar parked, is
ended with everything it started, which would otherwise keep the sockets
in flight, and the upgrade is busy. A holder that goes before it answers
fails the upgrade (reason 7), a crash among them (an end by `SIGSEGV`,
`SIGBUS`, `SIGILL`, `SIGABRT`, `SIGFPE`, `SIGSYS` or `SIGTRAP`), unless it
exits 71 (`HOLDER_BUSY`: the machine couldn't give it a thread or its
watch) or any other signal, named or not, ends it, as an out-of-memory
killer's does (#2070): then the upgrade is busy (reason 5), and spyc asks
again later.

Removing the holder passes on Linux and on a quiet Mac. The spike measured it
on macOS (`docs/archive/PANE_JAR_SPIKE.md`): with a loop closing socketpairs in
the background, every upgrade failed in 10 runs of 10 without it and none in 10
with it. `tests/jar_process.rs`'s
`an_upgrade_survives_unix_sockets_closing_elsewhere` runs that loop, and is
the test to run on a Mac before touching the handover.

## A jar holds a lock for its life, across every upgrade

<!-- SPYC-TRAP: jar-lock-crosses-exec -->
A connection refused at a jar's socket used to mean the jar was gone. On
macOS it also means the jar's backlog is full, as it is when the jar isn't
accepting (parked for an upgrade, stopped, starved) and connections queue,
and spyc then deleted the socket and its token, which can't be undone. So a
jar holds an `fcntl` lock on `<socket>.lock` for its whole life (R32b),
taken before its socket is bound, and spyc reads the lock instead.

The lock is the process's, not a descriptor's. The jar's descriptor is
close-on-exec until the upgrade's `exec`, which it crosses, so the new image
holds the lock with no moment free and without knowing which descriptor it
is. A child never holds an `fcntl` lock, whatever it inherits. A `flock`
lock crosses an `exec` too, but a validator or holder started after an
upgrade would inherit it and keep it once the jar was gone. Both kinds were
measured on macOS and Linux: over twenty `exec`s the lock was never free, an
`fcntl` lock was free at once when the jar was killed, and a `flock` lock
stayed held by the inheriting child.

The price is that closing **any** descriptor of the file lets go of the
process's lock on it. A jar never opens its lock file while it holds the
lock: `lock::state` is for clients only, and the jar makes the file again
only once a cleaner has deleted it. `tests/jar_process/lock.rs` watches the
lock across three upgrades, a parked validation included.

## A jar's upgrade runs one file, and proves it took the blob

<!-- SPYC-TRAP: jar-upgrade-one-file -->
A jar's upgrade validates a binary, starts it to hold the sockets, then
`exec`s it, and each step used to look the named path up again: a file
replaced there between the steps ran unvalidated, and its failure lost the
jar and sent its program `SIGHUP` (decision L's `swap`). So the jar resolves
the path once, before anything parks (`crate::store`): an entry of its store
is used as it is, and anything else is copied in whole (into the store, or
`jar-bin/` beside its socket) under a name of its own, and every step runs
that one file. Nothing the jar does writes an entry twice.

The validator's exit status proves nothing, since `/usr/bin/true` passes it,
so it must print a proof line naming the blob's instance and length.
Its exit and its output share one deadline, and it runs in a process group
of its own, which is ended with it. Each deadline is sized by what running
out costs: the first validation, with the program still served, has a 30 s
backstop; the parked one has 5 s, its binary's first run already paid. Only
what the binary did rejects it (reason 6). A crash of the validator (an
end by `SIGSEGV`, `SIGBUS`, `SIGILL`, `SIGABRT`, `SIGFPE`, `SIGSYS` or
`SIGTRAP`) is the binary's doing and rejects it, as a holder's crash fails
the upgrade (reason 7). Running out of time
makes the upgrade busy (reason 5), as do any other signal, named or not,
that ends the validator or the holder and an `exec` the machine refuses for
now (`ENOMEM`, `EAGAIN`; #2070), so a loaded machine defers an upgrade and
never fails a good binary. A binary whose interpreter can't be run (`ELIBBAD`) is its own
fault: at its validator's start it rejects the upgrade (reason 6), as a
binary that is missing or can't be run does there, and only at its `exec`
does it fail the upgrade (reason 7; #2070). The `swap`, `fake` and validator tests in
`tests/jar_process/upgrade.rs` and the timer tests in
`tests/jar_process/timers.rs` each fail with their part undone.

It validates twice. First on a blob taken while nothing is parked, so a new
binary's first run (about 263 ms on macOS for a new file) and the refusal of
one that isn't a jar both happen with the program still served and every
deadline still kept; only then do the threads park, and the real blob is
validated again. An upgrade under way is one flag, which refuses a second;
parking is another, set only after the first validation, since every thread
parks the moment it sees it. The connections' last frames before the
handover get one deadline between them, not one per write, so a reader
taking a byte at a time can't keep the jar parked. The owner's go first,
and an owner that can't take them in time (a spyc starved by load) keeps
them, the rest of a frame already begun put back ahead of its outbox, and
its connection: the upgrade is busy instead. Closing it would leave its
lease in the blob with no connection to hold it, which the new binary
rightly refuses. A reader that can't is closed and stays behind.

## A new image that can't resume holds the program

<!-- SPYC-TRAP: jar-resume-contained -->
The proof line refuses a binary that isn't a jar, or one that stops
parsing partway, but not one that validates and then can't resume. By the
time that shows, the old image is gone, and a new image that just exited
would close the PTY's master and send the program `SIGHUP`. So
`resume::resume` keeps every descriptor that came whatever fails after
(review finding A5: a failure receiving them, or reading the handover's
head, once ended the image), ends the holder as soon as it has its
descriptors and the blob, or knows the blob won't come, and decodes and sets the jar up
under `catch_unwind`, on copies of what crossed. `jar::prepare` does
everything in a jar's start that can fail and starts no thread, so a
failure or a panic there leaves the originals whole. The new image then
holds them (`held.rs`) instead of exiting. It keeps the PTY drained, so the
program never blocks on a full terminal. It tells every connection that
crossed why, with reason 7, and answers `Ping` and `Describe` on them and
on new lookups. It ends with the program, or ends the program (`SIGHUP`,
then `SIGKILL`) once no connection that crossed is left, since nothing can
attach to it. `SPYC_JAR_RESUME_FAULT` makes a debug build's resume fail at
each step after its descriptors arrive, and the tests in
`tests/jar_process/contain.rs` fail with any part of this undone but
`Describe` on a connection that crossed. A resume that fails before its
descriptors arrive exits, and the program goes with it.

## A program's detach waits for its last words

<!-- SPYC-TRAP: detach-after-last-words -->
A program that sends `detach` (spyc in its own jar, after writing its
terminal's reset) has its owner's connection ended only once everything it
printed before asking has gone out on it (`detach_owner`,
`crates/spyc-jar/src/jar/conn.rs`). The PTY pump says when that is: it answers
the ask when it finds the PTY empty between reads, so nothing read is still
outside the log. Two waits on a clock came before this, and both lost the
program's last bytes. One gave up on a PTY that couldn't drain, because the
pump stops reading while a live owner is a window behind. The other took the
log's head while the pump had read the last bytes and not yet logged them. A
reset cut short leaves the user's terminal in spyc's modes, and nothing
reports it. An owner that takes nothing more, its connection still open, can't
be sent those words, so it is detached once its writer has stopped (#2090); one
that has closed is left for its reader to end, at the end of what it sent.

## A jar's token arrives on its standard input

<!-- SPYC-TRAP: jar-token-stdin -->
A jar's token (R26) is what lets a client own it or watch it, so it travels
only where no other process can read it: its starter writes it to the jar's
standard input, which then closes. Every user can read a process's arguments,
any process of the same user its environment, and a jar's program inherits the
jar's environment, so a token in either would reach every agent a jar hosts.
A jar started without one, or with one shorter than 16 bytes, refuses to run
rather than run open. The rest of the start follows the token there
(`spyc_jar::cli::Start`): the socket, the program, its directory, size and
hold. Not on the command line, which `ps` shows for the jar's whole life: a
tab's command can carry a prompt, and spyc's wrapper around it names files
gone once spyc is. What `ps` shows is `spyc-jar` and the program's name, or
a session jar's name (the jar's `argv[0]`, which an upgrade keeps), then
`--wire`, or after an upgrade `resume-handover` and the replaced image's path.

The standard input is a file, never a pipe (`crate::child_io`): nameless and
`0600` from the moment it is made, written whole before the jar starts.
The jar reads its start to its end, which a pipe reaches only once every copy
of its writer is closed, and Rust on macOS marks a pipe close-on-exec a moment
after making it, so a child another thread spawned in that moment kept a
writer, and the jar never started. A file spyc opens is close-on-exec from
the first, and ends where its bytes do. The bytes the jar reads are the same.
Every child whose input or output a reader waits on the end of gets a file
the same way (`claude mcp`, a store jar's `build-info`); `no_reader_waits_for_the_end_of_a_pipe_another_spawn_can_hold`
guards it and names the exceptions.

## A jar's threads never wait on a peer under a lock

<!-- SPYC-TRAP: jar-one-writer -->
A jar outlives every spyc, so no client may be able to stop it: not one that
has stopped reading, nor a program that has. Only a connection's writer
thread writes to its socket, with a write timeout, and anything else to be
sent waits in the connection's outbox. A client that leaves waits for its
outbox to be written, up to its write stall, and logs what wasn't sent
(`Outbox::close_and_wait`); spyc does so for each jar at a quit, `^d`,
`:upgrade` and a release to another spyc. Three writes are bounded otherwise: a
lookup's answer and a refusal, under the write timeout the jar sets as it
accepts, and an upgrade's flush, its writers parked, under `FLUSH_DEADLINE`.
A socket is shut down through the
connection's one handle, with no lock. The program's input goes to the PTY
from a thread of its own, polling, so a program that reads nothing holds up
nobody. The review that found this (finding 4) wedged the spike's jar three
ways: a silent owner kept its lease while its program printed, a reader that
stopped reading froze a release, and a paste into a program that read nothing
blocked its owner's connection. Each is a test in `tests/jar_process.rs`:
`a_silent_owner_loses_the_lease_while_its_program_prints`,
`a_stalled_reader_does_not_freeze_a_release` and
`a_paste_the_program_never_reads_does_not_block_its_owner`.

<!-- SPYC-TRAP: jar-no-sigpipe -->
A failed upgrade `exec` leaves the jar's `SIGPIPE` at its default for the
rest of its life: std's `exec` sets it so for the image it starts, and the
jar can't set it back without `unsafe`. So no write of the jar's may raise
it. On Linux std's `write` to a socket carries `MSG_NOSIGNAL`, and the
jar's own `sendmsg` calls carry it as `jar::NO_SIGNAL`. On macOS std sets
`SO_NOSIGPIPE` on every socket it makes but a socketpair (an accepted
connection inherits it from the listener), and the jar's socketpairs come
from `jar::pair`, which sets it. The jar writes to no pipe. Review finding
A1 killed a Linux jar this way, with an upgrade whose holder had gone before
the jar's handshake with it. In `tests/jar_process/sigpipe.rs`,
`a_holder_gone_before_its_handshake_does_not_end_a_jar_whose_exec_failed`
(Linux) and `a_validator_gone_mid_blob_does_not_end_a_jar_whose_exec_failed`
(macOS) hold it, and `every_send_the_jar_makes_answers_a_gone_peer_with_epipe`
keeps the sites to those.

<!-- SPYC-TRAP: jar-program-hears-each-owner-once -->
A program in its own jar (spyc in its session's) hears `attached` once for
each owner and `detached` once as it goes, in the order the owners changed:
on `attached` spyc probes the terminal and repaints, on `detached` it stops
drawing. So who is told is settled under the jar's state lock, in the same
hold that changes the owner, and the frames are queued there for the writers
(`Conn::queue`, which takes no lock of the state's). Decided once the lock
was let go, an owner and the program connecting together each told the program, so it
heard `attached` twice, and an owner's going could be told after the next
owner's coming. `a_program_hears_one_attached_per_owner_however_the_connections_race`
in `tests/jar_process.rs` caught the first under load.

<!-- SPYC-TRAP: jar-frame-whole -->
A client's wait bounds only the start of a frame (`Client::recv`). Once a
frame's first byte is in, the rest is read under an hour's timeout, since
`read_exact` that times out partway through a frame has used up what it read,
and the next read takes the frame's body for a length ("frame of 524386304
bytes is over the limit"). The reader thread waited an hour, so this never
showed until the repaint after a gap waited 100 ms. A socket also takes no
zero timeout, and macOS refuses a new one on a socket its peer has closed, so
the longer timeout is best effort: the rest of the frame is already buffered
or never coming. Only a client that lets go of the connection when a frame is
cut short bounds its rest too (`Client::rest_by`): the end of a program still
being taken back, which a quit waits for (`jar/end_left.rs`). A tab's start
gives the rest of a frame up too, and the connection with it, once its tab has
closed (`client/rest.rs`): a jar that stopped partway through one held the
quit that waits for the start.

## A full jar drops only what its owner has read

<!-- SPYC-TRAP: jar-drops-only-the-read-part -->
The jar of a `!` command holds its program, with no owner there, once 4 MB
wait to be read. What waits is counted from the byte the last owner
acknowledged. The log is a list of events, and output read in small pieces
joins the event before it, up to 8 KiB, so that byte can be inside an event:
the owner acknowledged the event as it was then. Dropping that event whole to
make room took its unread end too, up to 8 KiB, and the next owner resumed past
a hole that nothing on the screen showed.

So before it adds output the jar drops, of that event, only the part the owner
has read. The log then starts at the acknowledged byte, which may be inside a
character or an escape sequence. The owner that acknowledged it has the first
half, and the next owner asks from there. The log starts no later than it did
when whole events went, so every other reader, and a snapshot older than the
log, finds no more missing than before. An upgrade carries such a log as it
carries any other: its first event starts at its base. At most one event is
moved for a read, and only when the owner has acknowledged more since the last
time.

## A pane in a jar

<!-- SPYC-TRAP: jar-end-holds-its-address -->
- **An ending jar holds its address until it has gone** (slice B, found
  through a flake in `a_tab_whose_jar_still_runs_never_starts_its_program_twice`).
  A jar's socket check binds its socket again, and makes its lock file again,
  when a cleaner has removed them. Run while the jar ends, after its socket
  went and before its lock file did, it left a socket with no lock file and
  nothing listening. No spyc can tell that from a running jar's, so the tab's
  restart was refused, and a sweep, which removes only sockets whose lock is
  free, never cleared it. So every end of a jar (`jar/end.rs`) and every
  socket check take one lock, the jar's address, and the end holds it from
  its socket's going to the process's exit. A held jar (`held.rs`) runs
  socket checks too, and ends through the same `jar::leave`. A debug build's
  `SPYC_JAR_END_GAP` holds an end in that gap until a socket check has run,
  or one waits for the address, one already waiting included (#1946);
  `an_ending_jar_leaves_no_socket_for_its_tab_to_be_refused_on` uses it.
<!-- SPYC-TRAP: jar-signal-before-group -->
- **A signal for the program reaches it in its first instant** (issue
  #1343). The program starts as `spyc-jar pty-child`, which makes itself
  the leader of a new session and process group before it `exec`s the
  program, so for a moment after the jar knows its pid the program's group
  doesn't exist, and a signal sent to it there was lost. Every signal the
  jar sends its program's group goes through one function
  (`jar/life.rs`, `signal_group`), which sends it to the pid when the
  group isn't there yet: the jar's own child, unreaped, so never a
  stranger's. `every_signal_for_the_programs_group_reaches_its_first_instant`
  keeps other sends out, and a debug build's pause point `program-start`
  lets `a_signal_sent_before_the_program_has_its_own_group_reaches_it` send
  one there.
<!-- SPYC-TRAP: jar-pid-held-until-exit-kept -->
- **A jar holds its program's pid until it has kept the exit** (issue
  #2083). Once a process is reaped its pid, and the group of that number,
  can be anyone's, and a jar takes "no exit kept" as proof that the pid is
  its program's. Were the program reaped and the exit kept only after its line
  is in the record, a signal sent in between, up to a `SIGKILL`, could reach
  another of the user's processes. So the waiter
  (`jar/life.rs`, `wait_child`) reads how the program ended with
  `child_end::wait`, which leaves a zombie that holds the pid and takes no
  stop for an end, writes the record, and then keeps
  the exit and reaps under one hold of the state's lock. Every signal goes
  under that lock after a look at the exit: `signal_group` takes the lock's
  guard, so a send without it doesn't compile. The record is written before
  the lock is taken: whoever sees the exit finds its line, and no file is
  written under the lock. The waiter holds no other lock when it takes the
  state's. An upgrade finds the waiter parked, the zombie left to the new
  image, or done, the exit kept and the program reaped: never in between.
  `a_programs_pid_stays_held_until_its_exit_is_kept` stops a jar at its
  debug pause point `program-noted`, and
  `a_program_that_ended_as_its_linger_ran_out_is_sent_no_hangup` and
  `a_program_that_ended_in_its_grace_is_sent_no_kill` stop one at
  `end-begins` and `end-kills`.
<!-- SPYC-TRAP: jar-lock-remade-locked -->
- **A jar's lock file made again is locked before it has its name** (review
  finding A10). A cleaner of `$TMPDIR` may delete a jar's lock file, and
  the jar's socket check makes it again (`lock::keep`). Made at its path
  and then locked, it was there unlocked for a moment, and a client reading
  it then found the jar gone, the reading that once led spyc to delete a
  live jar's socket and token. So `lock::remake` makes and locks the file
  under a name of its own and links it into place: the lock belongs to the
  file, not its name, and a client meanwhile finds no file, which says
  nothing. A debug build's pause point `lock-remade` lets
  `a_lock_file_made_again_is_never_seen_unlocked` read it there.
<!-- SPYC-TRAP: jar-files-stay-fresh -->
- **A jar keeps its files from looking old** (round 2 of slice J's
  refuter, R2-1). A jar's socket and lock file are never written once made,
  and a cleaner removes files untouched for days: macOS's `dirhelper`
  empties `$TMPDIR` of files older than three days, at boot and daily, and
  `systemd-tmpfiles` does so in `/tmp` after ten. It took both at once, and
  until the jar's next socket check (once a minute since #1425) a spyc that
  looked found no socket and no lock, read the jar as gone, and started the
  tab's program again beside it. So each socket check sets both files'
  access and change times to now (`lock::freshen`); making them again stays
  the check's answer to anything else that deletes them.
  `a_jar_keeps_its_files_from_looking_old_to_a_cleaner` back-dates both
  between the pause points `socket-check` and `socket-checked`.
<!-- SPYC-TRAP: jar-address-back-soon -->
- **A jar that can't put its files back looks again soon** (issue #1425,
  round 3 of slice J's refuter, R3-1). On Linux without lingering, logind
  removes `/run/user/UID` at the user's last logout, and a jar that runs on
  (`KillUserProcesses=no`, as Debian, Ubuntu and Fedora ship) can't make it
  again under the root-owned `/run/user`. The next login brings it back
  empty, and a `spyc -r` before the jar's next socket check found no socket
  and no lock and started the tab's program again: once a minute, that was a
  minute after each login. So a check that can't put both files back is
  followed by another in 2 s (`SOCKET_RETRY`, `jar::next_socket_check`),
  and once they are back the jar goes back to the minute, so a jar with its
  files in place still wakes once a minute.
  `a_jar_whose_directory_comes_back_listens_there_again_at_a_short_check`
  puts every check after the first an hour away (a debug build's
  `SPYC_JAR_SOCKET_FIRST_CHECK_MS` and `SPYC_JAR_SOCKET_CHECK_MS`), so only
  a short check can bring the socket back.
<!-- SPYC-TRAP: jar-accepts-with-room -->
- **A jar accepts only with a descriptor to spare** (issue #1338, slice T's
  diagnosis). At its descriptors' limit, macOS's `accept` takes the queued
  connection and closes it, so a jar full of connections turned the next
  client away with end-of-file, a token holder among them; Linux leaves the
  connection queued. The jar holds one descriptor in reserve (`/dev/null`,
  `jar::Room`), gives it up just before each `accept`, and opens it again
  after; with none to give up it takes nothing, and the connection waits in
  the queue on both platforms until one frees. The held mode accepts the
  same way. `a_connection_the_jar_has_no_room_for_waits_its_turn` holds a
  full jar at its debug pause point `accept-full`.
<!-- SPYC-TRAP: jar-holder-killed -->
- **A new image kills its holder** (review finding A6). Between the `exec`
  and serving, the new image reads the blob from the holder and then reaps
  it. It sent `SIGTERM` and waited in a blocking `waitpid`, so a holder
  that ignored the signal held it as long as the holder held on (600 s
  then, and for good since #2077), and a stopped one for good, the
  program's PTY undrained throughout. The holder holds nothing the new image needs once it has its descriptors, so
  `resume::end_holder` sends `SIGKILL`, which ends a stopped process too.
  The blob is read for as long as the holder's end of the pipe is open
  (#1921): a holder silent for `BLOB_NUDGE` (1 s) is sent `SIGCONT`, so a
  stopped one goes on, and one that dies closes its end, after which the new
  image holds the program. A debug build's
  `SPYC_JAR_HOLDER_FAULT=stop` stops a holder for
  `a_new_image_resumes_past_a_stopped_holder`.
<!-- SPYC-TRAP: jar-upgrade-claim-released -->
- **An upgrade gives its claim back on every way out** (#1721). A jar runs
  one upgrade at a time, claimed as it is asked for, and answers any other
  request "already under way" (reason 5) while the claim is held. The claim
  was cleared by hand on each way out, and two were missed in turn (no
  thread for the upgrade, B1; a validator or holder that left the process
  group the jar killed, so its wait never ended). A released jar can't be
  replaced while its program runs, so a claim left set stopped its every
  later upgrade for good. `upgrade::Claim` is taken with the request and
  given back in its `Drop`, which unparks the jar too: a refusal and a
  thread the OS refused both pass it, as a panic that unwound would (the
  panic hook ends the jar first, `jar-panic-ends-the-jar`). The waits it would
  outlive are bounded: `upgrade::end_group` kills a validator's or
  holder's pid as well as its group and reaps it off the upgrade's thread;
  a validation's output is read from socketpairs the jar shuts down when it
  ends, so a child of the validator that keeps them open costs no thread
  past it; and the binary's copy, the validator's start and the holder's
  start, which a file system that hangs could hold for good, run on threads
  the upgrade waits for under a deadline (`threads::within`, `FIRST_START`
  for the copy and the first start), what they make once given up on undone
  as it comes.
<!-- SPYC-TRAP: jar-owner-gone-before-its-end -->
- **An owner's lease goes before its client sees its connection end**
  (issue #1474, slice T's trace of a loaded flake). The jar ended an owner's
  connection, then let its lease go, so a client that had seen the end could
  still find the owner there: a successor connecting at once after a
  release (R22, cut before version 1 shipped) met "the jar already has an
  owner", and a lookup after a program's detach read the owner
  `connected`, which spyc takes for an owner present. Every end of an owner's connection the jar makes (its
  reader's, a detach's, a writer that couldn't start)
  now lets the lease go first (`conn::release`), then ends the connection;
  and an owner's connection whose lease has gone acts on nothing, since
  another thread may let it go just before ending it: its input, signals and
  resizes reach the program only while it holds the lease, looked at under
  the state's lock held through the act (`queue_input`, `life::deliver_for`). An exception is
  an outbox past its cap, closed by a caller that may hold the state's
  lock: its reader lets the lease go as it sees the end. The other is an
  ack of the exit (#1602): a lease let go another way, by a detach, before
  its reader reads the ack, so the owner's connection the exit was sent to
  (`State::exit_sent_to`, recorded under the state's lock as its writer
  takes the exit to write, before a byte of it goes, and only while that
  connection holds the lease) acks it while no other owner has taken the
  lease, decided under one look at the lock; an owner's connection whose
  lease has gone is sent no exit, which the next owner is sent (#1939). A
  debug build's pause point `owner-closed` holds the reader just after the
  end, for
  `a_successor_is_welcomed_once_the_released_owners_connection_ends` and
  `a_detached_owner_is_gone_once_its_connection_ends`.
<!-- SPYC-TRAP: owner-read-to-its-end -->
- **An owner's last frames are its own** (#1602, #1827, the owner's rulings
  of 2026-12-06). An owner's connection is an ordered stream: every whole
  frame the owner sent before it shut its side or closed is acted on as the
  owner's, in order, before that close takes effect, and a partial frame at
  the end is dropped. Only the connection's reader ends it, and an owner's
  lease with it, at the end of what the owner sent (an end of file, or on
  Linux a reset after the frames when the owner closed with the jar's output
  unread), or at the deadline. A jar that can't write to an owner's
  connection stops writing to it, and that ends neither the lease nor the
  reading: a failed write stops the writer, and a full outbox closes the
  connection (`Conn::close`), which drops what waits in it and shuts only
  its writing half, so the owner sees the end. The jar never shuts the
  reading half of a connection holding the lease: on macOS that discards
  what the owner sent and the jar hasn't read. A connection a detach has
  let go is shut both ways, so the jar reads no more of it, but only once
  its reader has read what waits unread (`Conn::close_once_read`): until
  then only its writing half is shut, so an ack of the exit the owner sent
  ahead of the close is still taken (#2082). When the lease goes, the
  program is handed what it takes at once of the input that owner sent, and
  what it isn't taking goes with the owner, the chunk the input's writer
  holds included (`Shared::drop_input`), but for the end of a bracketed
  paste the program is left in, which the jar writes itself (#1843). Both happen under the state's
  lock, in the step the lease goes in, so the next owner finds the queue
  empty (#2458). No frame says how much waits, so a spyc that lets its jars
  go on purpose counts what it gave each jar. No more than a terminal holds
  never waits in a jar. Past that, the jar holds none once 20 looks in a
  row, 5 ms apart, find the program's terminal empty and the jar's
  `jar-input` thread asleep, not having run since the look before: that
  thread fills the terminal as soon as its program has emptied it, and
  nothing else has it run. The terminal alone doesn't say so, since the looks
  may all fall between a read and the write after it, and on macOS, where a
  terminal holds 1022 bytes, a program that reads a little at a time has it
  full at every look. spyc reads the thread by its name, from `/proc` or
  `libproc`, so a jar must keep that name. Until then spyc asks or refuses
  first, and it gives a program that is reading time to finish: at most 40 s,
  and 2 s in which neither its terminal's count changes nor that thread runs
  (`app::detach::unread`, `pane::unread`, #2613). A slow reader can go those
  2 s with neither, since on Linux the count stays full and the thread runs
  only once in about 13 KB read: it is then left, and named on the terminal,
  though it reads on. A jar that is
  stopped or waits for a processor, and a jar or a terminal that can't be
  read, count as holding some. And each message only an owner may send looks at the lease
  again under the lock it acts under, so one the jar read before the lease
  went changes nothing after it (`conn::held_by`, #2085). A connection
  whose writer has stopped queues nothing more (`Conn::queue`). The writer
  once let the lease go and closed the connection itself, on a failed write
  or a hangup it saw after a write that landed, and frames its reader still
  held (a quitting spyc's snapshot) were refused; a full outbox shut the
  connection both ways, and on macOS discarded the frames the jar hadn't
  read (#1827).
<!-- SPYC-TRAP: jar-start-told-never-concluded -->
- **A program slow to start is reported, never taken for failed** (issue
  #1473). The jar starts its program through its own helper,
  `spyc-jar pty-child`, which leads a session of its own before anything
  else; on macOS a new executable's first run can wait on the system's check
  of it, for seconds or minutes, and the tab sat blank with no word. Once
  the program is started, a thread of the jar's (`life::watch_start`) waits
  10 s (`START_NOTICE_AFTER`), once, on no descriptor; if the program's pid
  still leads no session, the jar writes a line to the PTY's slave, in the
  words spyc uses for a program it starts itself (`pty::start_notice`), and
  every owner reads it in the log. It decides under the state's lock, the
  one the PTY pump logs under: no line once the program's exit is recorded
  (its pid may be another's) or once anything has been read from the PTY
  since the start. Nothing ends the program, its jar or its tab on that
  clock, and the jar waits on. A debug build's
  `SPYC_JAR_START_NOTICE_MS` brings the line sooner for
  `a_program_whose_start_stalls_has_its_tab_told_and_is_waited_for`.
<!-- SPYC-TRAP: jar-program-fds -->
- **A jar starts its program only while it makes no descriptor** (#1614).
  On macOS std makes a socket close-on-exec a moment after making it, so a
  program started in that moment holds the socket for its life: a
  connection whose client never sees it close, or the jar's listening
  socket, which would go on taking connections at a dead jar's path. A jar
  held for its first owner starts the program in the owner's connection
  thread while the acceptor runs, so the acceptor's accept, the socket
  check's bind of the socket and the program's start each hold
  `Shared::fds`, on every system. It's the last lock taken: the acceptor
  holds the listener's lock as it takes it, the socket check the jar's
  address (`end::ADDRESS`) and the owner's hello the state's, and nothing
  is taken or waited on while it's held, so no two of them wait on each
  other through it. spyc starts a jar itself with `posix_spawn` and
  `POSIX_SPAWN_CLOEXEC_DEFAULT` on macOS (`spyc_jar::spawn`), which hands
  it nothing else of spyc's; on Linux, with std's `Command`, its sockets
  close-on-exec from the first, and what isn't close-on-exec the jar closes
  itself (`jar-clean-slate`). Known gaps: an upgrade's first validation
  runs its validator while the acceptor runs, and the validator, gone once
  it answers, can hold a connection taken in that moment until then.
  `a_program_never_starts_while_its_jar_takes_a_connection` holds it.
<!-- SPYC-TRAP: jar-clean-slate -->
- **A jar starts from a clean slate** (issue #1845). A jar outlives its
  starter by days, so what it inherits lasts as long: a descriptor that
  isn't close-on-exec (one the terminal or a service manager left spyc, a
  file a Lua script holds open) kept a file system mounted or a pipe open,
  in the jar and in its program; an ignored `SIGTERM`, as under `nohup`,
  left a jar only `SIGKILL` ended; and a umask of 0277 made files the jar
  couldn't open again. `clean_slate.rs` lets go of all three without
  `unsafe`. The descriptors are closed by number, with nix's safe `close`,
  as the first thing a fresh start does: there is one thread, nothing is
  open but the starter's, and only those the system lists are closed, so a
  high descriptor limit costs nothing. A new image never does it: it is
  handed the jar's lock across the `exec`, and by number that is one more
  descriptor it doesn't know. The umask (077) and the four ending signals
  are set by every image, so an upgrade mends a jar whose old image didn't.
  The program gets its starter's umask back, through `pty-child --umask`;
  an upgrade is refused until the program has started, so the umask never
  has to cross one.
<!-- SPYC-TRAP: jar-no-core -->
- **A jar leaves no core file, and its program keeps its own limit** (issue
  #1855). `clean_slate::settle` sets the jar's soft `RLIMIT_CORE` to 0, before
  the jar reads its token and again in every new image. Only the soft limit
  moves: a process can't raise its hard one again, and the program needs its
  starter's back. It gets it from `pty-child --core`, a process of its own by
  then, so nothing runs between a `fork` and an `exec`. An upgrade's validator
  and holder are handed the jar's state and keep its 0. The jar isn't marked
  not dumpable (`PR_SET_DUMPABLE`): Linux then gives root alone its
  `/proc/<pid>/exe`, `fd` and `cwd`, and spyc reads `exe` to tell whether a
  jar took an upgrade (`pane/jar/image.rs`). What that leaves out, and why
  spyc's own limit stays, is in
  [jars/security.md](jars/security.md#core-dumps).
<!-- SPYC-TRAP: new-owner-caught-up -->
- **A client that asks for output from the newest byte says it is caught up**
  (issue #2521). While an owner is connected, a jar reads its program's
  terminal only until that owner is a window behind (R11), counted from what
  was last acknowledged. A new owner inherits that count, and a `replay`
  doesn't move it. One that replays from the newest byte is sent nothing, so
  it would acknowledge nothing: where the program had printed past the window
  since the last owner, the jar never read again. `spyc attach` stayed blank,
  a discard said the program didn't end, and a restart waited on its exit for
  good. So each such client sends an `ack` of where it asked from right after
  its `replay`; the jar takes one past its newest byte as that byte. A tab taken
  back does too: where its snapshot, or what it had read, ends at the newest
  byte, nothing comes for it to acknowledge.

<!-- SPYC-TRAP: attach-window-back -->
- **A window that changed size and came back is told of by its pixels**
  (issue #1885). A terminal drops or reflows what it shows at each change of
  its window. The attach client looks at the size every 250 ms, so a split
  opened and closed between two looks read as no change, and the session's
  spyc, told nothing, left the terminal badly drawn until `^L`. The client now
  counts a `SIGWINCH` as a change too, and the program must hear of it, though
  the kernel signals nothing for a size that is the same in every field and
  version 1 has no message for it. So the client sends the same rows and
  columns twice, with a pixel width of 1 and then of 0, and spyc draws the
  whole screen again, or twice when it takes the two apart. The 0 leaves the
  terminal with no size in pixels, as it was: spyc reads a width of 1 and a
  height of 0 as none, but ranger's image previews and ueberzug take it for a
  size and draw no image. The two go in one write, so a client that dies sends
  both or neither, unless its connection ends with that write cut in half. The
  width of 1 then stays until the next client attaches, whose first size says
  0. A size a row off and back would tell spyc too, but each program in a pane
  would be told two sizes (`pane-size-once`). The pair is sent at the first
  look that finds no change since the last, so a window held moving is drawn
  whole for it only once it rests. Any version-1 jar passes it on. A spyc of
  3.0.0 wakes for it and draws only what it changed, as that version does for
  any resize.

<!-- SPYC-TRAP: jar-wake-takes-the-lock -->
- **A jar's wake takes its waiters' lock** (review finding B9). Each of a
  jar's waiting threads looks at what it waits for under a condition's lock
  and then waits on it. A change made outside that lock (a `replay`'s
  cursor, the end of the PTY, an upgrade beginning or failing) and notified
  without it can fall between the look and the wait, and wake nobody until
  the waiter's tick, or, for a wait with no tick, for good. So every notify
  goes through `Shared::wake` and its kin, which take the lock first, or
  are handed the guard of one already held; the feeder and the PTY pump look
  at `upgrading` under the lock they wait on.
  `every_wake_in_the_jar_takes_its_waiters_lock` keeps a bare notify out.
<!-- SPYC-TRAP: jar-program-ttou-default -->
- **A jarred program starts with every signal at its default and its
  signal mask empty** (review finding B6, issue #1696). spyc ignores
  `SIGTTOU` (`src/terminal.rs`), a spyc under `nohup` ignores `SIGHUP`,
  and an ignored signal stays ignored across `exec`, as a blocked one stays
  blocked: a jarred shell's `stty tostop` did nothing, and closing a tab
  couldn't hang its program up, which then lasted until the `SIGKILL`.
  `spyc-jar pty-child` `exec`s the program at the defaults without
  `unsafe`, which the jar forbids: on macOS through `posix_spawn` with
  `POSIX_SPAWN_SETEXEC`, setting every signal's default and an empty mask,
  and running a file `exec` refuses through `/bin/sh`, as `execvp` does;
  on Linux each signal `/proc/self/status` lists as ignored gets a
  `signal-hook` handler, which `exec` resets, and `pthread_sigmask`
  empties the mask, which std's `exec` leaves as it was. That leaves, on
  Linux, what `signal-hook` refuses (`SIGILL`, `SIGFPE`, `SIGSEGV`,
  which a fault still meets at their defaults) and the C library's own
  signals (32 and 33 under glibc, 32 to 34 under musl); `SIGKILL` and
  `SIGSTOP` can't be ignored. An overlay's program keeps a gap: spyc's own PTY start resets `SIGHUP`, `SIGINT`, `SIGQUIT`,
  `SIGTERM`, `SIGCHLD` and `SIGALRM` and empties the mask, so `nohup`
  isn't its case, but every such program runs with `SIGTTOU` ignored,
  which spyc ignores itself, as in 2.4.0, and with any other signal spyc
  inherited ignored outside those six. The jar itself works in
  `/`, keeping its starter's directory for the program alone, so a volume
  open in a column when a tab started can be ejected while its jar runs.
  `tests/jar_process/program_start.rs` covers both.
<!-- SPYC-TRAP: jar-panic-ends-the-jar -->
- **A jar whose thread panics ends, and says why** (issue #1427, review
  finding B2). spyc starts a jar with its standard error on `/dev/null`,
  and the jar outlives spyc, so a jar keeps its own record:
  `<socket>.log`, `0600` in its private directory, capped at 64 KiB
  (its older half dropped when full), never the program's output (`record.rs`).
  It holds why a jar ended other than well, a start that failed, a held
  new image's cause, and any panic. A thread that panicked used to end
  alone, leaving a jar that answered pings with its PTY undrained or its
  input unwritten; once the jar has launched its threads, a panic hook
  writes the panic and ends the jar with code 101 (`end::on_panic`). A jar
  that ends well removes its log. `describe`'s `record` names it. The
  exception is an upgrade's own threads (S16, #1721, the owner's ruling):
  `threads::start_contained` marks each with a thread-local flag the hook
  reads, and for those the hook writes the panic down and lets it unwind.
  The upgrade catches it: its claim is given back and its validator and
  holder ended as they drop (`upgrade::Group`), the requester is refused
  (reason 7, wherever the panic was), and the jar runs on, its program
  never touched. A validator or holder is a `Group` from its spawn on. A
  step run by `threads::within` that panics is reported to its waiter at
  once, so it doesn't linger; one given up on that panics later is written
  down, and stops counting as lingering however it and its clean-up end.
<!-- SPYC-TRAP: jar-exit-without-eof -->
- **A program's exit doesn't wait for end-of-file** (review finding B5).
  On Linux, a process the program started in a group of its own (`set -m;
  server &`, or a shell's `disown`) keeps the PTY's slave open after the
  program exits, and nothing revokes the terminal as macOS does, so a jar
  that sent `exited` only at end-of-file never sent it, refused every later
  signal, and a capture's jar, kept until its exit was read, never ended.
  The PTY pump now ends the output once the exit is recorded and nothing is
  left to read, and a signal after the exit goes to every process group of
  the program's session that holds the slave (`life::deliver_for`,
  read from `/proc`). `a_program_that_leaves_a_process_on_its_terminal_is_reported_ended`.
<!-- SPYC-TRAP: jar-hangup-leaves-the-rest -->
- **A kill behind a hangup ends nothing the program left, and one behind a
  terminate none of its jobs.** The exception to the rule above. A close hangs up
  on a shell and kills it if no exit has come a quarter of a second later (#2650).
  A shell that takes just over that has ended by the time the kill reaches its jar, and on Linux the kill went to all
  that held the terminal: what the user had disowned or begun with `nohup`, for
  a shell hung up on has seen to its other jobs. So the jar remembers how its
  program was last asked to end (`Shared::asked`). A kill that comes once the program
  has ended is refused behind a hangup, as one with nothing left to reach is. Behind
  a terminate, what a program that is no shell at its prompt is asked with, it goes to
  the program's own group alone: a program that ends in time leaves its jobs running,
  so one that ends just late does too. That holds over any connection: a close whose
  own has failed ends the program over another, and a kill there names nobody. It
  holds for as long as one end may be tried (`limits::ASK_HOLDS`), and until an owner
  types: a program that outlived the ask, and ended by itself since, has what it left
  killed as one that nobody asked does. Another ask is let through to what is left,
  since the user's yes to ending a jar that no tab has comes as a hangup. No frame says more than it
  did, and the handover's blob, whose bytes are version 1's, doesn't carry it: a jar
  that is upgraded between the two forgets it. A 3.0 jar still ends what is left.
  `a_kill_behind_a_hangup_ends_nothing_that_the_program_left`,
  `a_kill_behind_a_terminate_ends_nothing_that_the_program_left`,
  `an_end_over_another_connection_ends_nothing_that_the_program_left`,
  `a_hangup_of_a_later_owner_reaches_what_the_program_left`,
  `a_kill_long_after_the_ask_ends_what_the_program_left` and
  `a_kill_of_a_later_owner_ends_what_the_program_left`.
<!-- SPYC-TRAP: jar-idle-sleeps -->
- **An idle jar sleeps** (issue #1425, review finding B4). Every thread of
  a jar waited on a timer (100 ms, 50 ms, 200 ms, 500 ms) rather than on
  what it waited for, so a jar whose program did nothing woke 50 to 70
  times a second for its whole life, and ten idle tabs some 600: jars
  outlive spyc. Now each waits on its thing: the PTY pump, the acceptor,
  each connection's reader and the input's writer in `poll` on their
  descriptor and a bell (`jar::Bell`, a pipe): the park's, readable while
  an upgrade has every thread park, and the pump's own, rung for the
  program's exit and for a detach waiting on its answer. Condition waits
  have no timeout, every change they wait for wakes them (the B9 rule, SPYC-TRAP
  `jar-wake-takes-the-lock`). The waiter blocks in `waitid` without
  reaping, counted as parked meanwhile, and reaps only when no upgrade
  runs, as it keeps the exit (SPYC-TRAP `jar-pid-held-until-exit-kept`).
  macOS's `waitid`, asked for an end alone, answers at once for a
  program that has only stopped, as `^z` stops a tab's: the waiter asked
  again at once, and the jar used most of a core until the program went on.
  Every such wait, spyc's own among them, now asks `child_end.rs`, which
  takes no stop for an end and looks again each 100 ms while the system
  answers for one. What keeps a timeout is a deadline it can name: an
  owner's lease, a lookup's question, the reaper's linger, and the
  acceptor's look at its socket's path, once a minute (a cleaner of `$TMPDIR` works in days,
  and the check keeps the jar's files fresh for it, SPYC-TRAP
  `jar-files-stay-fresh`, and in 2 s while it can't put them back, SPYC-TRAP
  `jar-address-back-soon`; a debug build's `SPYC_JAR_SOCKET_CHECK_MS`
  brings it sooner for a test).
  `tests/jar_process/idle.rs` reads each thread's system call from
  `/proc` on Linux.
- **Every jar starts from spyc's store of jar binaries** (decision L,
  `src/pane/jar/store.rs`): `<state>/jar-bin/<version>-<hash>/spyc-jar`,
  `<hash>` the first 12 hex digits of its SHA-256, copied
  whole from the `spyc-jar` beside spyc on a worker at start and run once as
  `spyc-jar build-info` to check it is this build's, with no clock on the
  answer (#1926): macOS scans a new executable's first run behind every other
  new one, which under load takes seconds, and a slow answer is not a broken
  install. The loop says once, after a minute, that starts wait for it, a
  second `^d` stops a `^d` that waits on it, and a quit or an `:upgrade` in
  place ends it (`store::give_up`). Never the
  binary beside spyc, which an install may replace while spyc runs, and which
  a jar would otherwise run by name. A store that can't hold a copy that runs (a
  `noexec` state directory) leaves jars to start beside spyc, when that one
  runs as this build; a `spyc-jar` missing, unable to run or of another
  build is no usable jar. Its
  sweep removes only an entry no live jar reports, not spyc's own, a day
  untouched, and nothing while any live jar won't say what it runs. It
  sweeps the copies an upgrade made in `jar-bin/` beside the pane jars'
  sockets and the sessions' alike, and removes only a copy it can lock
  alone: a jar holds a shared lock on a copy from its making (under a hidden
  name, renamed once locked) until its upgrade ends, and on the copy it
  keeps after a busy upgrade for as long as it keeps it (the owner's ruling
  on refuter round 3's sweep). A copy goes unlocked only on a file system
  that refuses a directory's lock, where the sweep can't lock it either;
  any other failure to lock fails the copy.
- **A pane's jar starts its program when spyc connects** (decision M, the
  start's `hold`): the jar opens the PTY and holds the program until its
  first owner's `hello` is accepted, then starts it before that owner's
  `welcome`, so a program's start-up probes (Claude Code's and agy's give
  about two seconds) are always answered by an owner that is there. A jar
  whose spyc died before connecting ends after 30 s having started nothing.
  spyc tries to reach its jar, and waits for its welcome, while the jar's
  process runs and the tab wants it (#1924), so spyc never gives up on a jar
  that may still start the program.
  Until the program starts, `describe` gives `program_pid` 0 and an upgrade
  is refused as busy.
