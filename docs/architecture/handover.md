# Architecture: Handover

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): `^d`, `:upgrade`, `:detach`, `:attach`, `spyc attach`, and a crash.

## A control request carries the session's token

Every process of the user reaches spyc's MCP socket, a hosted agent's shell
included, and three of its methods act on the whole session: `spyc/shutdown`
ends spyc and every tab, `spyc/release` lets the session go, and
`spyc/upgrade` hands spyc over to a newer install. Each, and the
`spyc/unwritten` that `spyc shutdown` asks before its question, carries
`params.token`, and the socket thread asks the loop (`McpCommand::Authorize`)
before it acts: a spyc in no session jar of its own takes none, and the loop
names its session jar, which the socket thread then asks, as a reader with
that token, whether the token is its own (`session::admits`). The jar holds
the only copy that counts and compares it as it compares any `hello`'s;
spyc never compares with the token file, which any process of the user's
can rewrite (the 3.0 review, E1, and its refuter). The callers, `spyc shutdown`,
`spyc attach` and `:attach project`, read that token where `spyc attach`
does. There is no prompt in the TUI: a detached spyc has no one to ask. A
refusal is answered with why, and flashed and logged in the session. All
three are requests: `spyc/upgrade` is answered before anything starts, once
spyc has checked what `:upgrade` needs (a newer install, a named session,
nothing running outside a jar, nothing still being taken back from the spyc
the session came from, no archive with unwritten changes and no work on the
user's files, which `:upgrade` typed in spyc asks about), so `spyc attach` says a refusal and
attaches at once (H7). Its wait for the new spyc's socket then only bounds the
wait. The upgrade ends the socket thread that writes that answer, so the loop
begins it only on the thread's word that the write has ended (#2697,
`src/app/detach/upgrade_answer.rs`): written, or failed because whoever asked
has gone. After 15 s with no word it goes ahead, and `:events` says that the
answer may not have arrived. `spyc/shutdown` reaches the loop only once it was
answered, for the same reason. `spyc/detach`, below, waits for no write: an
asker whose connection ends first looks at the session itself. What runs outside a jar would end: an upgrade in place `exec`s the new
binary, and every such terminal is close-on-exec. So `:upgrade` refuses for it
in spyc's own jar as in a plain spyc, before anything is saved or let go
(`App::ends_in_place`). Only a spyc before 3.1 has a tab there, with
`[pane] jars = false` (#1612), and it is that spyc that refuses, whichever is
installed: `tests/jar_compat/jars_off_before.rs` holds a 3.0 one to it.

## A session another terminal has stays there, or is asked for

`spyc attach` finds a session whose spyc ran straight in its terminal by its
save and its tabs' jars. Its terminal has gone when its spyc's process has and
a jar says its program runs with no owner: the kernel's hangup ended that spyc.
`spyc attach` then starts the session's jar itself, as `^d` would have
(`attach/plain.rs`), the name's lock leaving one of two attaches the owner.
No silence counts as gone: a hung SSH link, a sleeping computer and a user who
types nothing look the same from here. So with the terminal there only
`spyc attach -d` takes the session, by a request to its spyc
(`mcp::let_go`), which hands over as `^d` does and refuses what `^d` would
ask about or wait for. The request is acted on or withdrawn, never both: an asker told
that the loop didn't answer has it withdrawn, so no spyc detaches later, once
its editor is closed. A spyc in no session jar has no jar to check a token, so
it makes one of its own, compares with its copy in memory and refuses the four
requests above as before.

A session in a jar of its own follows the same rule (`attach/takeover.rs`), as
`screen -r` does: a client its jar names keeps it, and `-d` takes it over. The
jar is asked before anything is waited for, since the wait could end with
nothing attached, and again after each wait, as a terminal may attach during
one; the tabs' SSH agent moves only after the last look, so a refused attach
takes nothing from the terminal it leaves. A client the jar dropped for silence
(`owner_left` is `silent`) has the session still: one stopped, or asleep,
attaches again by itself. A client whose process has ended has not, and the
jar lets it go in a moment. One just detached is named until it has been sent
the last frame, so a client seen once is looked at once more before the
refusal. The jar itself refuses a second owner, so of two attaches at once the
later is told by it. An older spyc in the new terminal still takes a session
with no flag: only the jar could stop it, and its protocol has no word for that.

What `-d` would end is told to who asks, since they can't see the terminal it
leaves: an archive's unwritten changes, a copy still running, input a program
hasn't read (`App::keeps_its_terminal`).

The terminal it leaves may be the one that hangs, so nothing waits for it to
read (`terminal::taken`): after a second the writer thread's queue is dropped,
and what the terminal holds is flushed until the write in hand ends. On Linux
that write holds every other off, and only a change of the terminal's modes
wakes it.

## A handover starts nothing for a tab whose program has ended

<!-- SPYC-TRAP: handover-starts-no-ended-tab -->
A saved tab whose program had ended has nothing to look for, so a start of
it runs at once. In a handover it runs a finished `make deploy` a second time, with no word, as
3.0.0 and 3.0.1 did. The two are told apart by what those already write: a
handover's save (`App::save_released`, `App::session_of`) names no pid, since
it is no running spyc's, and a quit's, a crash's or a periodic one names its
spyc's (`Manifest::handed_over`). A spyc started to take a save by its id finishes a
handover too, whosever pid is in it: `spyc attach` starts it for a session
whose spyc went with its terminal. So an `:upgrade` from 3.0.0 or 3.0.1 starts
nothing either. The new spyc's first save has its own pid: a crash before it
leaves the handover for `spyc -r` to finish by this rule, and one after it is a
crash like any other. After a quit or a crash a tab saved `ended` stays so too, its save
naming what ran. One saved `running` comes back ended when it ran a command, and a shell
and an agent start ([Tab states](tab-states.md#how-each-is-saved-and-comes-back)).

In a handover (`session_restore/unsent.rs`) a tab saved `ended`, or saved
`running` or `told_to_end` with its jar and its program gone since, comes back on a stand-in,
`exit unknown`. One whose jar is there is only ever taken back
(`Record::TakingBack`), since its program may end before the jar is asked: a
restore after a quit starts again what the quit's signal ended (`quit_ended.rs`),
and no quit sent this one. A jar that still holds an ended program tells its exit and
shows its last screen; the save has neither, so a tab saved ended shows none. A
tab caught as it started, a `^a R` still ending the program before it included,
comes back as after a quit: the person asked for that start. One only being
taken back from its jar, its lease lapsed or an earlier handover not yet done
with it, is no start (`Taking::only_takes_back`): it is saved `running`, or
`told_to_end`, or `ended` where the save it comes from has it so. A restore after a quit
or a crash still under way is one, since it starts what has ended, but for a tab that
stays ended. One saved
`told_to_end` has no start under way: its start failed, or its `^a R` was
refused, and said so.

## spyc knows its own jar by where it is

<!-- SPYC-TRAP: own-jar-by-place -->
spyc can run as the program of its session's own jar, which lets it outlive
the terminal it started in (`src/pane/jar/session.rs`). That jar is a jar
like a pane's, and `SPYC_JAR_SOCKET` names it, but every pane's program has a
`SPYC_JAR_SOCKET` too, naming its own jar. A pane tab whose command is `spyc`
makes that spyc the pane jar's program, so the jar's pid check alone would
accept it. spyc therefore counts a jar as its own only when the socket is in
the sessions directory, `<runtime>/spyc/sessions/<ADDRESS>.sock`, and the
jar accepts it as its program. The address is the name the session started
as and never changes, since the jar holds its socket's path for its life;
`:name` keeps the name the session goes by under spyc's state,
`session-names/<ADDRESS>`, not beside the socket, where macOS's `$TMPDIR`
cleanup removes it after three days unread (#1572). `spyc attach` matches
it as well as the address, and a spyc restarted in the jar reads it back. Getting this wrong fails silently: a spyc in a
pane would set the pane's terminal up again whenever its spyc attached to that
pane, and take the pane jar's name for its session's.

<!-- SPYC-TRAP: own-jar-at-given-path -->
The comparison above resolves both paths, so that a link anywhere in them
counts alike; the connection does not. spyc links to its own jar at the path
in `SPYC_JAR_SOCKET`, the one the jar was bound at, because a resolved path
can be longer than a socket's path may be: `/tmp` is `/private/tmp` on
macOS, and a runtime directory reached through a link can resolve anywhere.
Connecting at the resolved path once failed for every such session (D1 of
the 3.0 review): the spyc in the session's jar ran as another session, owned
none of its tabs and offered them as jars no spyc owns. The same limit is why
a session name whose socket couldn't be bound is refused when it is given
(`session::socket_in`), and why `session::start` checks it before it starts
anything.

<!-- SPYC-TRAP: own-jar-by-parent -->
A spyc that can't reach its own jar as it starts must not run as a plain
one: it would start the session's tabs beside those the session already has
(#1923). The jar's files can't say whether the jar runs. A cleaner of the
temporary folder may take its socket, its lock file, or the sessions
directory itself, and the jar puts them back only at its next look, up to a
minute later (#2513); a stopped jar whose backlog is full refuses connections
on macOS (#1982). What no cleaner takes is spyc's parent. A jar starts its
program itself, an `:upgrade` in place keeps the parent, and a jar that ends
leaves its child to another process. So spyc waits while its parent is a jar,
known by the name it runs under (`spyc-jar`), or while the jar's lock is held
(`session/own_link.rs`). A parent whose command line can't be read, with no
lock file to ask, is waited for too. The wait has no limit: past 20 s spyc says
on its terminal what it waits for, and `^C` ends it with nothing started.

Its own jar may also answer and not take it (`own_link/wont_take.rs`): the jar
has as many connections as an upgrade carries, it only holds its program after
a failed upgrade, it sends a critical kind this spyc doesn't know, or another
session's jar is bound at the name, the files of this one's gone. That spyc is
no plain one either. It says why and ends, having started nothing. Its jar ends
with it, its tabs run on in theirs, and `spyc -r` brings the saved session
back. It ends rather than waits because `spyc attach` doesn't attach to a
session whose spyc isn't up, so nobody could stop the wait. A refusal is asked
about once more first, since a jar refuses one connection whose hello came
late. The jar knows its program by its pid, so a missing or wrong token file,
or an owner already attached, never has it refuse its spyc. A spyc started by
hand under a session's spyc inherits that session's `SPYC_JAR_SOCKET` and is
refused as well; its parent is a shell, and it runs as a plain spyc.

<!-- SPYC-TRAP: takeover-signals-the-client-now -->
`spyc attach -d` takes a session over from the terminal attached to it by
sending that terminal's client SIGTERM (`src/pane/jar/attach/takeover.rs`). The pid is
the one the session's jar names as its owner, and it is read after any
question `spyc attach` asks, not when it lists the sessions: a question can
wait for minutes, the client it listed can leave meanwhile, and its pid can
then be any process of the user's (D3 of the 3.0 review). A pid names the
jar's client only while the jar names it, so the jar is asked on each side of
reading the pid's start time, and the start time is read again just before
the signal; a process gone by then is not signalled. A client the jar still
names `TERM_GRACE` after its SIGTERM is sent SIGKILL by the same check: the
session is taken back from a client that doesn't let go (#2189).

<!-- SPYC-TRAP: move-saved-before-release -->
`:detach project` (`src/app/project_move.rs`) saves the project it moves as a
session of its own, synced to disk, before it ends its connection to any of
the project's jars; `:detach tab` does the same for its one tab, and
`:attach` saves the session taking them before it removes the file that held
them. The jars run on either way, but only that file says where
they are and whose they are now: the spike let them go first, so a spyc that
died between the two left every jar running for no spyc to find (finding 6). A
save that fails stops the move with nothing let go. `spyc/release` saves the
session it gives up the same way before it answers, and lets no jar go until
its socket thread says it wrote the answer (#1943): without that word (the
write failed, or hadn't begun within the asker's own wait) it keeps the
session, saved as its own again, its token kept and every jar still its own,
so a later quit or save is its own and hands nothing over. The end of that
wait cancels the write only if it hasn't begun, under the lock the socket
thread begins it with, so one of the two wins (#1947): a cancel closes the
asking connection and the write never starts, and a write that has begun
decides. No clock of the loop's bounds it: the socket's 20 s write timeout
bounds each write call that makes no progress, not the whole write. Had the
wait's end kept a session whose answer had gone, both spycs would hold it, and
the giver's next quit would end programs the asker then starts again. A write
that fails, part of the answer sent or none, closes the connection too, so the
asker takes nothing from part of an answer. A panic in the socket thread while
it writes is caught and judged by the bytes that went: the answer was written
if its last byte was, and otherwise the write failed, so a panic after the
whole answer went never leaves the loop without its word and keeping a session
the asker took. A release the socket thread has already given up on when the loop takes
it (it stopped waiting for the loop) is refused before anything is saved.

The session closes in the terminal that has it, so `:attach project` and
`:attach tab` ask the user before they ask its spyc
(`src/app/project_move/take_ask.rs`). The worker looks, by `spyc attach`'s rule
(`src/pane/jar/attach/takeover.rs`): a client that detached, closed its
connection or whose process has ended frees the session, one the jar dropped
for silence has it still, and a jar that doesn't say frees nothing. The look is
the last thing before `spyc/release`, under the session's handover lock, and is
made again after a `y`: that yes holds for the spyc, the terminal and the
numbers of projects and tabs the question showed, or for that same spyc once no
terminal has it and it holds as many projects. A terminal that attaches between the look and the request isn't
seen, as the request doesn't say what was; it is told where its session went.

<!-- SPYC-TRAP: handover-ready-before-release -->
`^d` in a plain spyc and `:upgrade` (`src/app/detach.rs`) do the same before
they let a jar go: the session is saved as no running spyc's, synced to disk
and with each tab's last status report and Claude's vim mode (`SavedTab::live`
and `SavedTab::vim`), and for `^d` the session's own jar is
started, on a worker so the loop runs on while a slow `spyc-jar` starts
(`jar-off-the-loop`). Meanwhile keys and what a Lua script asks for are dropped, nothing saves the session as
this spyc's again (the autosave, an `:attach` landing), and a quit, `spyc
shutdown`, MCP `release` and each MCP call that changes what the session keeps
(`McpCommand::changes_the_session`) are refused: the spyc in the jar restores
the session as saved, and a quit would end the tabs' programs under it; only
then does spyc leave the loop, end its connection to every jar, and end (or
`exec` the new binary). When the save or the jar's start fails, spyc stays in
its loop with its tabs, saves the session as its own again, and says why. The
spyc in the session's jar runs at once, so it meets jars this spyc still
holds: it is started with `--handed-over-by PID` and takes each jar back once
the jar says that spyc has let it go (`pane::jar::take`, `Holder::Predecessor`),
the rule a retake follows for this spyc's own old connection. It waits on the
jar's word, never on a clock: if the old spyc dies first, the jar drops it at
its owner deadline. `:detach project` and `:detach tab` start the moved
session's spyc with the same command line (#2133): the spyc a tab leaves runs
on, but it has ended its connection to each moved jar before that spyc
starts, so the jar lets it go as it would a `^d`'s. Started without the pid,
the moved spyc read a jar that still named the spyc the tab left as another
spyc's, and left the tab detached for good. The handover used to let the
jars go before the jar had started, or whether or not the save had worked
(D2, D6 and P3-9 of the 3.0 review): a session whose jar couldn't start left every tab with no owner,
quitting with a message that its tabs ran on in their jars, and one whose
save failed came back empty beside jars no spyc owned. `release_jars` takes a
`SavedReleased`, which only a successful `save_released` makes, so letting
the jars go before that save doesn't compile. `:detach project` and `:detach
tab` (`src/app/project_move.rs`) keep the same order (#2037): the moved
session saved, its own jar started with its spyc told `--handed-over-by PID`,
keys and the rest held meanwhile as for `^d`, and only once that jar runs is
each moved jar let go and this session saved without what moved. A jar that
doesn't start lets nothing go, and the moved session's file is removed, so
`spyc -r` offers no copy of it beside the spyc that kept its jars
(`move.kept`). They used to let the jars go first and start the jar after:
in between, nothing on disk told the moved session from a crash's, and a
`spyc -r` then took it whole, the moved jars with it, as its jar's spyc came
up to take them too.

Three edges of that window are decisions, not defects (#1395). The session's
jar counts as started once it has bound its socket, not once the spyc in it
runs: a spyc there that dies at once still gets every jar let go, and each
comes back through the next spyc's offer of jars no spyc owns, its program
untouched. Waiting for that spyc's word would need a reply the session jar
doesn't carry. A `report_status` that lands while the jar starts reaches this
spyc after the save the jar's spyc restores, so that spyc shows the status
saved at `^d` until the agent reports again; refusing the report would lose
it as surely. And the spyc in the jar keeps the pid of the spyc it took the
session from (`--handed-over-by`, `TOOK_OVER_FROM` in `take/givers.rs`) for
its whole life: a jar whose owner has that pid is waited for, on the jar's
word, rather than named as another spyc's. Once that spyc has gone, this
matters only if its pid comes back as another spyc's that owns a jar, and
then the tab waits instead of saying who owns it. The spyc a `:detach` leaves
runs on, and owns a moved jar again only through an `:attach`, which has the
moved spyc let its jars go first. An `:upgrade` in the session's own jar drops
the pid: the binary installed may be an older build, and is run with none of
these flags. So it waits (`app/detach/start_wait.rs`), and `spyc/upgrade` is
refused after a moment, while a tab or task is still being taken back from its
jar and a spyc the session came from runs (`App::upgrade_too_soon`),
or the new image would read a jar that spyc still names as another's and leave
the tab detached (#2153). Once that spyc has gone the new image knows it for
gone, so a jar that never answers holds no upgrade up. Until then closing the tab
ends the wait, and the refusal says so (#2680).

A `^d` or a `:detach` met while a program has a long paste to read waits for it in the loop,
before `prepare_handover` (`app/detach/read_wait.rs`): nothing is saved or
started yet, so `^c` ends the wait with nothing to take back. The wait in
`release_jars` comes after that save and can't be stopped. It stays for what is
sent later, and for every other handover: an `:upgrade` and a `spyc attach -d`.

<!-- SPYC-TRAP: session-bound-by-its-own-jar -->
A session goes by a name once its own jar is bound at `sessions/<NAME>.sock`
(#1742), so `session::start` counts a start as its own only when the jar
holding the name's lock is, by pid and start, the one this start spawned
(`F_GETLK` names the holder), and the jar it reaches there is, by the
kernel's peer pid, that one. Whose jar holds a name is told from facts, never
from a clock (the owner's ruling): the start's own jar exited means it didn't
start, said with how it exited; a live holder that isn't its jar means taken;
a holder that can't be read means it can't tell, and refuses without taking
another name. A jar that never answers is waited for with no time limit:
after a few seconds `^d` says so, and `^d` again ends the start's own jar by
its pid. Read from a clock instead, a slow welcome, or a jar that bound and
died before its welcome, was called another session's, and `^d` renamed away
for nothing. For a `^d` that waited for a tab or for a paste to be read (`app/detach/at_work.rs`), input
read while that jar starts is kept and ends the start the same way. Its jar
running, the worker asks the loop before it lets go of it
(`StartNotes::keeps`), and the loop looks for input and leaves in one step: no
later look could end a jar whose spyc had begun to take tabs. Ended then, the
start returns once the spyc in that jar has gone, so the save this one makes
next is the last. Every start in a sessions
directory holds `starting.lock`, a `flock`, from its look at the
name until then. Two `^d` under one name at once each found the name free,
each saved its token over the other's, and each took the jar that bound first
for its own: one spyc let its tabs go into a session that wasn't its own. A
start whose jar isn't the one bound is `NameTaken`: it ends its jar, and while
the token file still holds the token it saved, puts back what the file held
before, which a starter that skipped the lock may have kept for the jar bound
there. `^d` then takes another name and starts again, going back to its first
name once eight have been refused. A session that leaves a name another goes by
leaves that name's event log too: its lines stay where both sessions wrote
them. A name a launch or a rename draws is none another running spyc goes by:
each holds its name by a shared `flock` (`state::name_hold`), which a draw
must first have alone and the kernel lets go when the spyc dies. So two plain
spycs go by one name only by `:name`, which refuses just one a session jar or
a saved session has. A session that takes another by `:name` therefore
carries its log whole only when alone in it: no line there was another's when
it took the name, and the file is as long as this spyc left it. Otherwise the
file stays, and the session's own lines go to the new name's (#2158). The
lines a `:name` finds are another's. Those a session finds as it comes back,
by a restore or in its own jar, are its own from before, unless a running spyc
shares the hold it takes then (`NameHold::shared`): no line says who wrote it,
so what was there stays with that spyc. A `^d` lets its name go before it
starts the session's jar, whose spyc would else take the one it came from, on
its way out, for another; the save and then the jar's socket keep a launch
from drawing the name meanwhile. A `^d`
trying another name writes that name's log from the session's own lines,
which the spyc in its jar reads back; when the try fails, what it noted
meanwhile goes to the log it had, and the tried name's log goes. Read back
from a shared log, the session's own lines came twice, and its try's lines
stayed in a log no session went by. Who holds a name's lock is asked as a
reader would ask (`F_RDLCK`), so a process only reading it (`lock::state`,
as every spyc's launch reads every session's) is never taken for a jar.
spyc's own check before a start removes nothing at the name, whether the
name's lock is free or its lock file is missing (a crash's, whose lock file a
cleaner of `$TMPDIR` took, or a jar's from before the lock). A socket there
that refuses a connection (`ECONNREFUSED`) is a dead jar's: the start goes
on, and its jar removes the socket once it holds the name's lock, only a
socket, never through a link, in its own private directory, and without
opening the lock file again, since closing any descriptor of it lets go of
an `fcntl` lock. Only the lock's holder removes, so another spyc's check
never removes a socket a jar has bound, nor anything a link at the name
leads to. With the lock free, spyc's check doesn't connect: a jar ending
lets go of its lock a moment before its socket closes, so a dead jar's
socket may still answer then, and a start right after it was refused as
taken. Anything else at the name (a link, a file that isn't a socket, a
directory open to others, with no lock file any answer but a refusal) can't
be told, and the refusal names the path. macOS refuses a full backlog too, so there a jar from before the
lock that isn't accepting reads as dead; every jar since R32b has its lock
file, kept fresh while it lives. Once its own jar holds the name's lock, a
start connects to the socket at the name without waiting, and tries again
until the connection is made, its jar ends or the person stops the start
(`^d`): a listener whose backlog is full, bound there by another after the
start began, takes a blocking connect on Linux for ever. No count of tries
and no clock gives that connection up; a clock only paces the tries. The spyc a
`^d` or a `:detach` starts restores the save that handover made, by its id
(`--handed-over-session`), not the newest under the name, which another
`^d`, or a spyc that crashed, saved under too (#2159). Nothing reports a wrong
answer here: each spyc believes it has detached.

Both orders are checked by crashing spyc, not by reading the code: a debug
build ends itself with `SIGKILL` at a named point after each write and each
jar let go in these handovers when `SPYC_HANDOVER_FAULT` names it
(`src/handover_fault.rs`, which lists the points). `tests/handover_faults.rs`
crashes spyc at every point and finds each program still in its jar, none
started twice, and the session back on the same jars by `spyc -r`, or by the
spyc in the session's own jar. A guard keeps a new write or release from going
in without a point.

## A panic is a crash, not a quit

<!-- SPYC-TRAP: panic-severs-jars -->
The owner's rule (#1875): a panic is a crash, not a quit, and it leaves the
tabs' jars running. A jar's program outlives spyc, and a crash is when that
matters most. Only a panic that ends spyc is a crash.
spyc's release build unwinds on a panic rather than aborting (a pane parser's
panic is caught and its parser rebuilt), so a panic on the UI thread drops the
whole `App`, and with it every `PtyHost`. A host's drop asks its jar to kill
the program; done as a panic unwinds, that would end every tab's program,
where a `kill -9` of spyc leaves them all for `spyc -r`. A quit relies on no
drop: `run_teardown` ends each tab's, task's and capture's program itself
(`run::end_at_quit`, a terminate, a moment's grace, then a kill), one still
starting once its start lands (`pane_starts::in_flight`,
`capture_starts::at_quit`), and only then closes the jars' connections, after
which a drop's Kill would reach no jar. The loop alone takes a task's and a
capture's output, so once it has stopped, a host being ended has its reader
read on and drop the rest (`pty_host/ending.rs`). Held at a full channel, a
jar's reader would never come to the exit behind that output, and the jar,
which keeps an exit until it is acknowledged, would stay. Without a jar, macOS
holds even a killed program in its exit until its terminal's output is read,
and the quit's wait for it wouldn't return. A task without a jar that the kill
still hasn't ended after two seconds is left to its host's drop; a tab's is
waited for. So a jarred host dropped while a panic that ends spyc unwinds ends
its jar's connection as a crash would (`PtyHost::sever_jar`) and tells it
nothing. The sever is what keeps the program: a Kill queued before it goes with
the connection (`pty_host`'s
`a_kill_queued_before_a_crash_goes_with_the_connection`). A host
without a jar is still killed: its program can't outlive spyc's PTY. Setting
`panic = "abort"` would leave the jars too, but loses the parser's recovery.
A panic spyc outlives is no crash. A tab's start, or a `^a R`, that panics
on its worker is caught there (`app::landing::spawn_worker`), and spyc runs
on; severed, its program would run on in a jar no spyc knows. So the drop
keys on the thread, not on `std::thread::panicking()` alone: the UI thread is
marked as it installs the panic hook (`terminal::this_thread_runs_the_tui`),
and a host dropped by any other thread's panic, caught or not, has its jar
kill the program, as on a start that failed any other way. Such a start, if
it started the jar, also says in its mark that the jar was told to end
(`jar::start_mark::Unfinished`, #2050): its own spyc's look would otherwise
offer it as a jar no spyc owns once the jar had let its owner go. That start had
run, and its jar's welcome named its program (#1792): `^a R` on its tab
starts nothing beside that program, and starts the tab once it has ended. A `!` capture's start holds the same guard until its
host is ready to land (#2137).
A take-back's panic is the exception (#2134). The program was running before
the start, so it isn't the start's to end: until the pane is made
(`PtyHost::finish_start`), the drop severs the jar as a crash would, the jar
and its token stay, the tab reads `detached` and says its program still
runs, and the next `spyc -r` takes it back. Once the pane is made, the program is the tab's again and a
panic spyc outlives ends it, so a close cut short by one leaves nothing.
The input reader's panic doesn't unwind the loop: its thread's death ends
the loop with a `ReaderPanicked` error, and `App::end_loop` then severs every
tab's, task's and capture's jar where a quit runs `run_teardown`.
A closed terminal is a crash too (the owner's ruling on #2075), however spyc
sees it first. `SIGHUP` restores the terminal and `_exit`s, leaving every jar;
a failed read of the terminal, or a frame it refused, ends the loop with a
`TerminalLost` error (`app::proc::ending`), and `end_loop` severs every jar as
for the reader's panic, whichever comes first. A closed terminal reads as an
end of file, on Linux as on macOS (Linux's hung-up terminal returns 0 from a
read and `EIO` from a write), and crossterm 0.29 reads again for ever rather
than report it, as it does a failed read, so the reader never stops: spyc
learns of the close from a refused frame, and lets the reader go unjoined
(`ReaderHandle::let_go`) rather than wait on it until a `SIGHUP`. An idle
spyc draws no frame, so a watch of its own sees the close
(`terminal::close_watch`, #2242): a thread waits on standard input, the
terminal, reading nothing, on macOS in a kqueue, edge-triggered, and on
Linux in a `poll` that asks for no events, so only a hangup wakes it. At the
close it sends the loop a failed read's error, flag and wake, so the loop ends on
`TerminalLost` as the reader would have ended it. `tests/handover_faults/terminal_close.rs` closes
a plain spyc's terminal while its session's leader holds the `SIGHUP` back,
idle as well as drawing, and with tabs in jars checks an idle close keeps
every one running for `spyc -r`.

A tab, task or capture still starting then, or being taken back, is on a
stand-in with no jar to sever, and dropping the stand-in reads as its tab's
close: the start gives up and ends the jar it started. So
`App::leave_starts_in_flight` first marks each such start left
(`jar::Watch::leave`), and its worker stops at its next look, a `^a R`'s
last one just before its kill. It then severs what had landed undrained, and
keeps the landing from being dropped, so nothing that lands later is ended
(#2556). The process's exit ends the workers, as a `kill -9` would. The UI
thread's panic does the same as the `App` drops. The event log then counts
those starts apart from the tabs that run on.
`tests/handover_faults/close_while_starting.rs` holds a restore, a first
start, a `^a R` and a capture at each step as spyc goes.

A saved session names no capture, so `spyc -r` takes back
the tabs and tasks, and the capture's jar is among the jars no spyc owns that
the next spyc offers back. In a session's own jar (`spyc attach`) the
owner's ruling for 3.0: the session's jar ends with its spyc's panic, and
nothing starts spyc again, but its tabs' jars run on, and the attach client,
the terminal given back, says `spyc -r` when the session's saved tabs still
run (`pane::jar::attach`'s `ended_hint`). `tests/handover_faults/panics.rs` panics each: the UI
thread (`a_panic_is_a_crash_not_a_quit_and_leaves_every_jar_running`,
`SPYC_PANIC_AT=tui.command`), the input reader with tabs, a task and a
capture (`an_input_reader_panic_is_a_crash_not_a_quit`,
`an_input_reader_panic_leaves_a_tasks_jar_running`,
`an_input_reader_panic_leaves_a_captures_jar_running`, `tui.input`), the UI
thread of the spyc in a session's own jar
(`a_panic_in_the_sessions_own_jar_is_a_crash_not_a_quit`,
`a_panic_in_an_attached_session_gives_the_terminal_back_and_names_spyc_r`,
`a_panic_in_an_attached_session_restarts_nothing`), and a tab's start
and a restart on their worker
(`a_start_that_panics_on_its_worker_leaves_no_program_running`,
`a_restart_that_panics_on_its_worker_leaves_no_second_copy`, `tui.start`),
a tab's take-back (`a_take_back_that_panics_at_its_start_leaves_its_program_running`)
and a capture's start (`a_capture_start_that_panics_leaves_no_program`,
`tui.capture-start`);
`a_quit_ends_every_tabs_program` is the control, with
`tests/handover_faults/quit_tasks.rs` for the tasks and the capture.
