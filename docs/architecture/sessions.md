# Architecture: Sessions

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): save, restore, prune, process identity, and jars no spyc owns.

## A jar holds a lock for its life, across every upgrade

<!-- SPYC-TRAP: session-gone-only-here -->
A saved session names the process table its spyc ran in (`proc_group::table`,
#1848): on Linux the boot and the pid namespace, with the machine id; on macOS
the boot session and the APFS volume group's UUID. A home shared with another
machine, or with a container on the same kernel, holds sessions whose pids
name nothing here, and a pid judged gone here deleted that machine's live
session token. So only this table says a spyc is gone (`Manifest::running_in`):
a session saved here is judged by its pid, one from an earlier boot of this
machine is gone, and one from another table counts as running. Such a
session is never pruned and its token and name are never swept. `-r` asks
about it: a copy leaves it alone and starts no tab whose command spyc didn't
build itself, which may still run there, but the person's shell (the owner's
rulings of 2026-12-14): a tab is saved with `SavedTab::built_by_spyc` only
when spyc built its command, and a copy compares a command, trimmed of spaces,
only with `$SHELL` as spyc's own environment has it on this machine, or its
bare name, never with a project's `:setenv`, and parses no arguments. What a
copy starts by itself runs from this machine's environment, never from the
`PATH` a project saved with `:setenv -p` where it ran
(`session_restore::shell_tab::started_here`): the shell starts as the
`$SHELL` path, a built tab's program word is looked up on spyc's own `PATH`
and the tab is held when it isn't there, and the tab records what it started,
so a save and `^a R` run the same. One rule covers the environment (the
owner's ruling of 2026-12-15): what a copy starts by itself, and its restarts
(`^a R`, `:hooks on!`, `^a F`), get this machine's environment and none of the
variables the project saved where it ran. The copy's project starts with
none of them (`restore_project_settings`), so whatever reads the project's
environment reads this machine's, and the copy saves this machine's for the
project: a later restore of the copy's own record brings none of the other
machine's back, with no new saved field. Such a tab runs through this
machine's `$SHELL` (`shell_tab::wrapper`), which is also its `SHELL`
(`shell_tab::start_env`); the shell that wraps a tab's command
(`shell::pane_invocation`) is otherwise the starting project's own, read
from the variables its start is given. A tab keeps how it started
(`TabInfo::start_env`, never saved), and its restarts and forks start the
same way. A held tab alone keeps every variable the project saved
(`StartEnv::Saved`), and only `^a R` starts it, as saved, its `$SHELL`
among them: `^a F` on it refuses, and `:hooks on!` skips it. Each tab it
leaves unstarted is saved with the host (`SavedTab::copy_of`), and every later
restore of that record, by any path, leaves it unstarted too: the copy's own
record is this table's, so nothing else would hold it. Taking it over, on the person's word
that it no longer runs there, makes its record and its jar tokens this
table's before restoring it as it was. The take is one step only one spyc
wins (`sessions::claim`): a `link(2)` to a name the record's generation
gives, exclusive on a local filesystem and on NFS, so two spycs at the
question, or one asked before another took the session, can't both take it.
A generation's claims are numbered slots, its holder the highest, every
slot read; a take links the slot one past the holder, never a free one
below it. A taker that stops before it writes the record leaves its claim,
and one whose spyc this table judges gone is claimed past, never removed.
A holder another table made can't be judged: the question shows it, by
host and when, and `t` passes only the holder the person was shown
(`claim::Shown`), as it was read, so a claim made since asks again, and
with no person asked it is refused. Only a failed take giving its claim up
leaves a free slot below the holder, and it counts for nothing. A container with
no machine id reads
its own earlier boot as another table, and that choice is how it gets its
session back. A jar token records the table of the spyc that wrote it
(`jar-token-owners/`), and one another table keeps is never replaced or
forgotten unless the person took its session over. An older spyc's record
says nothing of where it ran and is judged by its pid as before, so a home
shared with a machine still on an older build isn't protected. A jar's owner
is judged by the same rule (#2225): a spyc of this table, by its own word
(`owner_spyc`), whose pid no process here has is gone, whatever instance
the word names, so a restore takes
the jar back once the jar reads that spyc's close, never leaving it to a
copy. The word names a host, and two machines, or a machine and its
container, can have one name, so the host says nothing of the table (#2410).
The jar does: it runs here when the process the kernel names at its end of
the connection has the pid the jar gives as its own, and its owner does when
the pid the kernel gave the jar for that connection is the one in the
owner's word. Over an ssh forward, either way, the forwarding process stands
at one of those ends. An owner of whose table nothing says so is another
spyc, and its tab is left detached. The pid a jar gives with no word may be
another host's, over an ssh forward, and is never judged gone. Nor, where no
process here has it, does it say another spyc has the jar: a spyc that dies
before its jar has read its word leaves one like it. So the judge of a saved
session counts that jar as one that hasn't answered (`Owned::Unanswered`) and
asks it again. If the asking ends with no more said, the jar is left alone,
neither taken nor its program started.

<!-- SPYC-TRAP: jar-sweep-keeps-the-fact -->
Any spyc's first jar start sweeps the jar place: the restoring spyc's own,
before any of its take-backs reads a lock, another session's, or the new
image an `:upgrade` `exec`s. A sweep that took a killed jar's socket and
free lock file would leave a later take-back nothing to tell that jar from
one a logout's cleanup left running (`jar unreachable`), and a fact the
sweeping spyc kept in memory would reach no other process and no `exec`. So
a sweep leaves a gone jar whose socket a saved session names, a tab's, a
closed project's tab's or a task's (`place::saved_sockets`): its free lock
stays on the disk, where any spyc's take-back reads that the jar ended (`jar
lost`), whichever spyc swept and however long after. What is kept is bounded
by the saved sessions (`MAX_SESSIONS`, and those running spycs saved): once
no saved session names a socket, because its session was saved again
without it or is gone, the next sweep takes it, and a jar started at that
socket replaces it. A start's mark that names a program which runs yet keeps
its jar's socket too, with the token and the mark
(`start_mark::names_what_runs`): once its tab is closed and its spyc has gone,
nothing else names that program. The first sweep after its end takes them. The ten seconds decide only when an unnamed socket goes,
never what a take-back says (#1934).

What the sweep can't be sure no saved session names, it keeps
(`state::sessions::jar_sockets_named_in`). It lists and reads the sessions
through `state::private`, as `load_manifests_in` reads them for a restore,
and passes over what a restore passes over: a link, a FIFO, a directory or
another user's file, which `state::private` opens none of, names nothing a
restore takes back, and is never opened, so a FIFO is never waited on. Each
file it reads, it parses as the restore does (`parse_manifest`), and it
names the sockets a restore takes back from it (`Manifest::jar_sockets`):
its projects' tabs', its closed projects' tabs' and its tasks', and nothing
else, so a project's saved variable named `jar_socket_bytes` is a variable.
A file the parse refuses keeps every gone jar: one it can't read, or finds
empty, cut short or not a session, one of a version this spyc doesn't read,
a newer spyc's among them, or one whose socket field holds no path the parse
reads (a `jar_socket` that isn't text, `jar_socket_bytes` that aren't
bytes 0 to 255). So does a sessions directory it can't list. A
`jar_socket_bytes` of `null` reads as none, as the restore reads it. A
session a spyc saved before #1821 names a socket whose path isn't UTF-8 by
its text alone, U+FFFD for each byte that isn't, so a gone jar whose socket
path reads as a named text is kept too.

That is bounded by the prune (`prune_old`), which ranks a file the parse
refuses by its write time alone, as any session that holds something
(`session-prune-by-last-save`): it goes after `MAX_SESSIONS` later saves of
such sessions, and one dated well ahead of the
clock before them (#2116); every sweep meanwhile keeps every gone jar: that
fails safe, only gone jars' files pile up. With no save at all, nothing prunes a bad
file, and every sweep keeps every gone jar until a spyc saves again. A save
renames a new file into place, and `:attach project` saves its own file
before it removes the other's while its first jar start sweeps on a worker,
so the read lists the directory, reads each file, and lists it again, until
a listing matches the one before it with every file read; a file gone
before its read is another pass, what every pass read counts, and a listing
that never settles in eight passes is unsure. A listing knows a file by its
name, inode, size, and write and change times to the nanosecond, so a file
saved in its place lists as changed even at the inode it had; the times are
compared for equality, never for how old they are. A socket compares by its
directory resolved, so a session that spelled its `TMPDIR` through a link
names the same socket.

The kept fact covers the spycs that share a state directory
(`XDG_STATE_HOME`, else `HOME`): a sweep reads that directory's sessions
alone, while the sockets are in the runtime directory (`XDG_RUNTIME_DIR`,
else `TMPDIR`). Two spycs of one user that share a
runtime directory but not a state directory don't read each other's
sessions: one's sweep can take a gone jar only the other's session names,
and that session's restore reads it `jar unreachable`, not `jar lost`.

A session's token is forgotten by whichever spyc sees its jar end (the 3.0
review, E7): the session's own spyc as it quits for good or lets its session
go, `spyc shutdown` once the session it asked has ended, `spyc attach` when the
session has ended on evidence (each that session's token only, never a later
one's at its name, #2491), and the sweep above. A token kept for a gone session is
what a socket planted under its name would collect. "Ended" is decided on
evidence only, as the trap above says (`session::gone_on_evidence`): the jar's
lock free, or the jar holding only its spyc's exit, or, with nothing left of
the jar (a jar ends by removing its socket and lock, and a logout or reboot may
empty the runtime directory), the spyc the session's newest saved file names,
gone by its start time; `spyc attach` also checks the spyc it attached to, by
its pid and start time. A socket file a cleaner removed, its lock held, is a
running session. A session no file speaks for keeps its token.

A session jar's token is on disk before its jar runs, so a start that fails
puts back what the token file held before it, whichever step failed
(`session::TokenGiveBack`, #2151). A panic doesn't: the jar may be running, and
only that token reaches it.

A session jar whose spyc has ended keeps the exit for an owner, and with it the
session's name (`attach::named_elsewhere` counts it). A quit from an attached
terminal has that owner; `spyc shutdown` of a detached session collects the
exit itself, so the jar ends and the name is free (#2195). So does a restore
of the session saved under that name (`shutdown::free_ended`): straight after a
crash it would otherwise come back under another name, told that its own was
another session's (#2542).

## A jar's start is marked before the jar runs

<!-- SPYC-TRAP: jar-start-marked-first -->
From the moment a jar binds its socket until the spyc starting it connects,
the jar has no owner, and a new jar describes itself just as one whose owner
went does ("none for 0 s"): version 1's description can't tell them apart.
Another spyc's look for jars no spyc owns (S2c) ran into that window and
offered the starting spyc's new tab as an orphan, where `d` then `Y` would
end it (#1781). So `jar::spawn` writes a mark beside the jar's token
(`jar::start_mark`), the starting spyc's pid and start, before it starts the
jar. A start whose mark can't be written doesn't go ahead, and says why: a save
made as it starts may still name the program before it, which has ended, so
after a crash `spyc -r` would start a second copy beside what it began
(`a_start_that_cant_be_marked_begins_nothing`). A start that fails or panics
before its jar is asked for its program removes it, unless it is a restart's that
links the tab's ids (`restarts-mark-outlives-its-save`, below); one that succeeds keeps it until
a save of that spyc's session lists the jar (#1793), and a spyc that takes a
jar back marks it the same way: a take-back counts as a change its next
autosave writes, though nothing the session lists changed, and a take that
fails removes its mark. The look skips a jar
whose mark names a spyc that still runs, judged as a saved session's spyc is
(`sessions::another_spyc_runs`, `proc_group::saved_spyc`), so a dead
spyc's mark names nobody and its jar is offered as before. A jar a running
spyc's saved session lists is that spyc's, though it stopped past its lease
and the jar says it has no owner: the look names it as held by that spyc, not
answering, and offers neither to restore nor to discard it. Between them the
mark and the session cover a jar from before it runs for as long as its spyc
runs, as long as that spyc's saves succeed: a save held back (a session
handed on) or one that fails leaves the mark, which hides the jar rather
than naming it. The session covers it only while its spyc, asked
(`spyc/holds`), says it holds every jar its saves list: a tab whose start
hasn't landed names its jar only as the jar that start asked for
(`session::listed_jar`, which the save and the answer both read), and an
answer that read only a tab's running jar let the look offer it once a save
had taken its mark (#2387,
`a_look_after_a_held_starts_save_lists_its_jar_leaves_the_jar`). Written after the jar starts, or removed before a save lists
the jar, the mark would leave a window open again:
`a_look_while_a_start_is_held_past_its_jars_spawn_leaves_the_jar` holds a
start in that window (the `jar-spawned` pause point, `src/pause.rs`) while
another spyc looks.
A mark a crashed spyc leaves goes with the jar's token (`tokens::forget`: a
discard, an ending, the sweep of its stale socket once the program the mark
names has ended), or when a spyc takes the jar back, whose mark takes its place.
A start that fails or panics once its jar has welcomed it, before its pane is
made, tells that jar to end (`jar::start_mark::Unfinished`, #2050): over its own
connection, or over another, made with the jar's token, where its own is what
failed. That one is tried for as long as a jar may be silent (`jar::LeftJar`).
One that fails before the welcome kills its jar itself. A program told to end
may still run: the kill waits in a jar that stands still, and goes unread
if that jar lets its silent owner go first. So the mark says that the start
failed and the jar was told (`told`), on disk before the kill is queued, and
stays with the jar's token. Both go with the first save made once the jar is
known gone, reaped by the spyc that started it or its lock free, and once
nothing of the program the mark names runs; at once where that holds as the
start fails; or with another spyc's sweep of the jar's socket, once that
program has ended. A save that names the program doesn't take them while it
runs: its tab may be closed next, and the mark is then the last word of it. The
token goes first, as the mark is what names the program. A closed tab's go the
same way, and a capture's. Another spyc's jar is judged by its lock alone, so
where that spyc died, a jar that ended cleanly, taking its lock file with it,
leaves the mark and the token of a tab closed since.
No look offers such a jar, though the spyc that wrote its mark has died, and
`spyc --jars` lists it. `spyc -r` of a session with its tab takes the jar by
its token, tells it again, and starts the tab once it has seen that end
(`jar::end_held`, as a restart does); an end it doesn't see starts nothing,
and the tab says that its program was told to end. A tab whose start would send
its agent a prompt again, or whose start spyc can't rebuild, is never started by
`spyc -r` (`Record::TakingBack`): its program is taken back where it still runs
in such a jar, and told nothing more. A 3.0.0 spyc reads past
`told` and takes the jar for any other, to offer or take back. A jar the start
took back is not its own, and is left running with its token, for a spyc to
offer or take back.

<!-- SPYC-TRAP: restart-read-with-marks -->
`^a R` (as `:hooks on!`'s restart) gives a tab a new id and a new jar, so until
the next save the session on disk names the program the restart ended. A spyc
that crashed then left a restarted program running that no session named:
`spyc -r` found the old one ended and started another copy (#2541), leaving the
restarted one in a jar no tab showed (#2493). Saving sooner only shortens that.
So the mark, on disk before the new jar runs, also says what the start is: the
tab's id, the ids it had since a save last listed it, the jar's socket, and, as
each becomes known, the jar's process and the program's. Every read of the
saved sessions (`load_manifests_in`) goes through
`state::sessions::started_since`, which names each tab restarted since its save
as that restart left it. A tab saved while its first start was still going
names no program, and is read with the one its mark names, so it can be started
again once that has ended (#2539). A restored tab keeps its id, so the mark of
the start a restore makes replaces none: it is followed once the program the
save names has ended, as that start found first, and names a jar and a program
that the save doesn't. The marks are read before the sessions,
since a mark goes only once a save says as much as it does: never at a save
made while its tab was still starting, which says nothing of what that start
began. So a start that fails once its jar was asked for its program leaves its
mark too, for the next save to take, unless the jar or its exit says that it
started none. A mark whose start
began nothing (no process named, its jar never asked, and no jar at its socket)
is passed over where the save names a program, which decides. A save made as
that start stood names none, and there the mark says what the save can't: a
start is marked once the program its tab had is found ended, before it waits for
a slow `spyc-jar` (`waiting-start-marked`, below), so with no jar
begun, nothing of the tab runs, and `spyc -r` starts it (#2563,
`Start::got_no_further`). That holds only once the spyc that made the mark has
gone, which is judged only in the process table the mark names or an earlier
boot of that machine; a mark of 3.0 names none, and its tab stays refused. A
start that comes after replaces such a mark or doesn't go ahead. A restart's mark is
passed over while the program the save names runs too: a restart ends that one
first, so the save is the later of the two. Where that program has ended and the
restart began nothing, the tab is read as one whose start ran nothing, and
`spyc -r` starts a command too (#2788, `started_since::restart_began_nothing`):
`^a R` ended the program, to start it again. Only the mark of the spyc that made
the save says so, since another's may be older than the save. One whose jar was asked, the
mark's later writes having failed, names no program, and the tab stays refused. A mark is no saved-session field: a spyc that
knows only the pid and start in it reads those. A spyc before
3.1 marked a restart outside a jar the same way, by its tab's id, and such a mark is
still read: closed before a save listed it, it goes with the first save made once
its program has ended. The sweep of gone jars spares
the jars both the save and the marks name. The mark of another spyc that runs is
never a save's to take, whatever tab the save lists: only that spyc's own save
says what its start began (#2743). A failed start's mark stays, with the jar's
token, until its jar and its program are known gone. Once the machine has started
again both are, though the jar's lock went with the runtime folder, so any
spyc's save takes them where no session's file names the tab (#2639), unless the
jar, its lock or the program is seen to run: a cloned machine that shares this
home has this one's id, so its marks read as an earlier boot's.

<!-- SPYC-TRAP: restarts-mark-outlives-its-save -->
Two sessions can name one tab: a restore of part of a session keeps a tab whose
jar was silent saved in its own too. Another spyc then takes the tab from one of
them and restarts it, and its save names the new id alone. Once that save had
taken the restart's mark, nothing linked the other file's tab to the program that
ran, and restored later it started a second one (#2540). So a save leaves the
mark of a tab that had other ids before while another session's file names one of
those (`OtherSaves`), and spyc goes on holding them for the tab's next
restart, whose mark then says them too. It holds them whether or not a mark says
them, and a restored tab's stand-in reads them from the mark. The files are read once a save, as text: one
that can't be read or parsed counts as naming the tab. The mark goes with the first
save made once no other file does, or once no tab of the session has its id, unless
one other file names the tab by that id and one by an id before, as each would start
the tab though it is closed here. One that a gone spyc left of a tab closed since goes
with any spyc's save once no file has any of its ids.
It outlives its jar's token, once the program has ended, and a tab made a task:
each session would else start the tab again, one by the old id and one by the new.

`^a R` gives the tab its new id however the start ends. One that began nothing
left no mark, so nothing said that the two files named one tab: restored one
after the other, each file's spyc killed, both started it (#2878). So the mark of
such a start stays too, as of one that got no further, while a session's file
names the tab by an id it had before (`start_mark/unbegun.rs`). One that no
thread could be had for is marked so as it fails. Every read of the saved
sessions gives the tab there its new id (`started_since::follow_ids`), whether
or not the spyc that made the mark still runs, so that two `spyc -r` that
restore the two sessions at once go to one jar. A tab whose program may run
keeps the id it was saved by, as a restart is marked only once that program has
ended. The mark says nothing of a program: what the save says of
the last one still decides whether the tab starts. The mark of a tab closed since
goes with the first save made once no file has any of its ids.

<!-- SPYC-TRAP: restart-looks-elsewhere -->
Two spycs can each have such a tab open. Where nothing of it runs in the first, what
that spyc knows says only what it ran itself, so `^a R` there started a second program
beside the other spyc's. Before such a start is marked, its worker reads the marks
and the sessions for every id the tab had, those a mark ties to it included, and asks
the jars nothing else tells of what they run (`start_mark/elsewhere.rs`). A program of
another spyc's start that runs refuses the restart, and so does a start that names no
program but may have begun one. A start that only waits for its jar reads as a restart that began nothing does,
and refuses nothing. One whose spyc and jar have both gone refuses nothing either. A
start that goes ahead has every one of those ids in its mark, so the other spyc's
next restart finds it in turn. The refused tab takes back the id it had
before `^a R`, as nothing would link a new one to the program that runs, and the next
restore of the session would start the tab beside it. Until the look is done and the
mark written, a save names the tab by that earlier id too (`Forget::saved_id`): with
the new one on disk, the other spyc's next save would take its own mark, the one link
between the two.

What can't be asked says nothing. A jar whose lock is held and that gives no answer in
time, and a mark or a session's file that names the tab and doesn't parse, refuse the
restart and say what to do. A jar that no spyc has runs its program all the same.

A task's record doesn't say which tab it was either. Its jar does (`pane_id`), so a
spyc that takes a task back asks it, and the tab made of that task again has the id it
had (`tasks/was_tab.rs`). With a new one, the next `^a R` ended the program under an id
that nothing linked to another file's.

A task's record names a jar and no program. So a save also leaves the mark of a tab,
or of the task it was made, while another file names it by the id it has, unless it is
a failed start's or of one that began nothing: with that jar dead and its program
running on, nothing else keeps an older save of the tab from starting a second one
(#2571). It goes once the tab's own save says that the program of that start ended:
read into the older save, it would start a tab that one has as ended, or keep one
from ever starting whose program ended before spyc could read which it was.
No saved session has a field for a link, so a spyc that takes the mark at its
own save, as every one before this did, loses it as before.

<!-- SPYC-TRAP: waiting-start-marked -->
The first jar of a session waits for the store to run `spyc-jar` once, however
long that takes. A tab saved meanwhile names no program, and with no mark yet
`spyc -r` refused it for good, though nothing had begun (#2563). So a start is
marked before it waits (`start_mark::mark_waiting`), once the program its tab
had is found ended, as one that got no further; `mark_start` writes the same
again as it goes to its jar. That is said in the mark and never in the save. A
save outlives what it says: a restore of part of a session leaves its record,
its own save takes the marks, and a record that still said "nothing had begun"
would have the next `spyc -r` start the tab a second time. With the mark gone
nothing says so, and the tab is refused. The marks go so with the save of any
spyc of 3.0 or since, whichever makes the restore between.

What `spyc -r` does with a tab saved as it started, naming no program:

| The start's mark | The tab |
|---|---|
| says it got no further, and its spyc has gone | starts, once |
| the same, its spyc replaced in its process by an `:upgrade` | comes back ended, as a handover starts no tab: `^a R` starts it |
| the same, its spyc not known to have gone (it was another machine's, say) | refused |
| names a jar that was never asked, and has gone | starts, once |
| says its jar was asked, and names no program | taken back from that jar, or refused |
| names the program | taken back, or started once that has ended |
| none: a save took it, or it couldn't be written (a full disk) | refused |
| can't be read | refused |

An `:upgrade` ends the wait before its new image starts, and an open tab's start
then leaves its mark there as it fails (`start_mark::Waiting`). A quit takes it, its
save saying that the tab ended.

A save written before the tab was opened can land after that mark, and leaves
it: only a start that went to its jar is over once its token has gone. A mark
already there is an earlier start's, and stays until `mark_start` replaces it,
unless it says nothing of a start, as that of a jar asked or taken back, is
that of a start of the same spyc that only waits too, or is
that of a start that got no further in a spyc that has gone. Left there as
`spyc -r` makes that start again, it would have a second `spyc -r`, of what the
first left of the session, start the tab too.

<!-- SPYC-TRAP: start-keeps-to-its-mark -->
A tab closed and opened again as it starts has two starts at once, whose marks go
to one path and name one spyc. The first, giving up, took the mark there away,
though the next one had written it since. The next one's jar was then asked with
no mark on disk: a crash there left a program running that nothing named, and the
tab was read by its last save, whose program had ended, so `spyc -r` could start
it a second time. Where spyc ran on, the next start found no mark that said its jar
was never asked, took it that a program might run and left the tab refused. So
spyc keeps, in memory, which of its starts wrote each mark last
(`start_mark/ours.rs`), and a start, or a take-back, adds to and takes away that one
only, its look and its write in one step under one lock. A take-back that comes
later still, once the next start keeps its own token, writes no mark. A save says
nothing of a start under way in its spyc, nor of one whose program it doesn't
name while it names another, so it leaves both marks. Two spycs that start one tab
have no such memory in common: a waiting start looks whether the mark names its
own spyc before it takes it away, in two steps. Guarded by the tests in
`start_mark/two_starts_tests.rs`.

<!-- SPYC-TRAP: jar-asked-on-disk-first -->
A crash between a restart's jar starting and its answer left that jar with no
program: it holds it for its first owner, and goes with nothing run, after its
wait or, still in the crashed spyc's session, with that spyc's terminal. The
mark named a jar and no program, so `spyc -r` read the tab as one whose program
nothing can look for, and refused it for good. The mark now says `unasked`
until an owner's hello is about to go: `place::connect_owner`,
`place::connect_owner_asking` and `place::connect_owner_at_most`, the only
roads to one (a start, a take-back, a restart's end, a discard, the end of what
a closed tab or a quit leaves starting, a `spyc shutdown` collecting its
session's exit), first write the mark without it, and
send no hello when they can't. Written after the hello, a crash between the two
would leave a program running that the mark says never started, and `spyc -r`
would start a second. A spyc from before the mark said so asks without clearing it, so the
mark isn't believed alone (`Start::ran_nothing`): the jar must also have gone
as one does that ends itself, its socket and its record gone. One killed with
its program running leaves its socket, one that failed its record, and the tab
stays refused. Nothing is synced: a power cut that could undo the write ends
the program too. An owner asks only the jar whose token it has. The end of a tab's
last jar read the token at each try, so where that jar had just gone it asked the
tab's next one, whose program then ran for a start that might give it up; and where
the record named no process of the last jar, it took the next for it and ended that
program. So that end goes by the token kept as its record was made
(`LeftJar::new`), a take-back looks again whether its tab is open once it has read
one, and `asking` refuses where a mark goes with another start's token.

A quit saves the session, then ends what it saved. A start still under way then
is waited for, and what it had begun by its end is saved after it
(`App::save_what_a_quit_ended`): the program its jar ran, or that it ran
nothing, so the tab starts again. Without that, such a tab would be
refused for good (#2594). The programs that ran are saved as told to end once the
quit has told them (`App::save_what_a_quit_told`), since nothing else shows that
a signal was the quit's (#2788). A spyc killed between the two saves leaves them
`running`.

A start that lands, or fails, is saved without the autosave's debounce, once no start is
under way, so a burst of them makes one save, on the autosave's worker. That
keeps the time a mark is needed short; the mark is what closes the gap.

<!-- SPYC-TRAP: jar-refused-start-writes-no-token -->
A running jar can be reached only with its token, and the token of the jar a
start starts takes that one's place in `jar-tokens/`. `spyc -r` of a save
that named neither the jar's process nor its program, the jar's files gone
for a moment, wrote its token over the running jar's, was refused, and
deleted it (#2512): the jar put its files back, the program ran on, and spyc
could neither take the tab back nor end it. So everything that refuses a
start is asked before its token is written (`ending::clear_for_start`, with
the same look at the tab's earlier program that `start_program` takes as it
starts), and a crash midway loses nothing either. The token is still in place
before the jar runs, since a spyc that crashes from then on leaves a jar only
that token reaches. One start of a socket's jar goes at a time, under a lock
beside the socket (`jar::start_token::Starting`), from that look to its jar's
welcome or its failure: of two spycs that start one tab at once, the second
then finds the first's jar and writes nothing, so the winner's token stays. A
start that meets that lock looks at the tab's earlier program before it waits: a tab restored from a save written in the middle of
that other start is refused as one whose program may still run, since a start
that only gave up waiting would leave `^a R` to start a second copy
(`a_restart_of_a_tab_restored_from_a_save_before_its_welcome_refuses`).
A start whose jar doesn't come up puts back the token and the owner record it
found, unless another start's token is there by then
(`a_start_that_fails_leaves_the_token_another_start_kept_since`). A spyc from
before the lock takes none, so beside one the jars' own lock decides. When the
older spyc wins, that last rule keeps its token. When it loses, it still
deletes the winner's token, as it did before the lock, and the winner's tab
can't be taken back. Guarded by
`a_refused_start_leaves_a_running_jars_token_and_the_tab_is_taken_back`,
`of_two_starts_at_once_the_one_that_wins_has_its_token_kept`,
`a_start_under_way_beside_another_never_keeps_its_token_in_place_of_the_winners`,
`a_start_whose_jar_never_runs_gives_back_the_token_it_found`,
`a_start_that_cant_keep_its_token_changes_nothing` and
`a_starts_token_is_in_place_before_its_jar_runs`.

<!-- SPYC-TRAP: jar-taken-first -->
A take-back heeds that lock too. Once a start's jar is up, its token and its mark are
on disk and it has no owner, so a second `spyc -r` of a session that names the tab
could take the jar before the spyc that started it said hello. The jar then started
the program for the second. The first was refused, killed the jar for it and gave back
the token the second's jar went by. The program ended with the jar and the tab was
`jar lost` in both, or the program ignored the hangup and ran on where no spyc could
reach it (#2435). So a take-back reads the jar's token, then asks whether a start
holds the lock (`start_token::under_way`), and while one does it leaves the jar
alone, says so in its tab and looks again. The start that is welcomed has the program,
and the other tab is `detached` and names that spyc. The start that fails, or whose
tab closes, takes its jar with it, and the other tab starts nothing and says that
nothing can tell what ran. The start whose spyc dies lets the lock go, and the other
takes the jar. The token is read first as a start takes the lock before it writes its
token: with the lock free after the read, that token is no unfinished start's.

An older spyc doesn't look at the lock. A start that its jar refuses, as it has an
owner, therefore leaves the jar with its token and its mark (`jar::taken_first`), and
its tab is restored as one open in another spyc is. Guarded by the tests in
`tests/handover_faults/taken_as_it_starts.rs`, which hold the first at `jar-spawned`.

<!-- SPYC-TRAP: jar-look-reads-sessions-last -->
The look asks each jar first, reads its mark next, and reads the running
spycs' saved sessions last, once every jar has answered. A spyc drops a mark
only after a save lists the jar, and a jar that says it has no owner belongs
to a spyc stopped past its lease, which saves nothing more: so a jar found
ownerless and then unmarked is in its running spyc's session by the time the
sessions are read. Read in another order, a save made between two reads
would leave the jar neither marked nor listed, offered as no spyc's:
`a_look_held_between_its_reads_while_a_start_saves_and_stops_leaves_the_jar`
holds a look between its reads (`orphans-between-reads`) while the spyc
starting a jar saves it and stops.

## A pane in a jar

- **`spyc -r` takes captures and tasks back** (S2c,
  `src/app/jarred_tasks.rs`). A save records each capture or background
  task whose program runs in a jar and hasn't ended (the manifest's
  `tasks`), and counts it as something to restore. A quit saves before it
  ends them, so that a crash part-way finds them listed, then takes each one
  it ended out of the file (`sessions::forget_tasks`); one whose program may
  run on stays. The file itself goes only where this spyc made it and those
  tasks are all it ever had to restore (`AppState::keeps_session`, #2501). A restore of a session
  no other spyc runs reopens each as a background task, its jar taken back
  on a worker as a retake (`Spec::retaking`), so a jar that's gone ends the
  task saying so and nothing starts afresh; the output replays from the
  oldest byte the jar holds.
- **Jars no spyc owns are offered back** (S2c, `src/app/orphan_jars.rs`,
  `jar::orphans`). Once startup has settled (no `-r` picker, nor its
  question whether to take over a session saved elsewhere, #2215; no
  `spyc -c` queued) and none of this spyc's jars is still starting or
  being taken back, a worker looks once for live jars with no owner whose
  token this spyc keeps: a crash's that no `spyc -r` took back. A pop-up names them;
  `r` takes each pane back as a tab in the open project its `project_home`
  names (else the one in view), and each task or capture as a background
  task, through the same adoption a restore uses; `d` ends each, a hangup
  then a kill, its exit collected so the jar ends; `Esc` leaves them
  running. A jar whose token isn't here is another spyc's, and is never
  offered, nor is one a running spyc is still starting (#1781, see "A jar's
  start is marked before the jar runs"). Nor is a jar a saved session still
  holds (#1965): one a session saved as no running spyc's names, which a
  handover (`^d`, `:upgrade`, `:detach`, `:attach`) lets go before the spyc
  that takes the session takes it back, and one a running spyc's session
  names, which the look names as that spyc's (#1793) unless that spyc says it
  doesn't hold it (#2037). One in a session saved on another machine is left
  to that machine and named by it: its pid says nothing here, so no spyc is
  asked (#2497). One it offers that a saved session lists is named
  with that session. The look asks each such spyc on its MCP socket
  (`spyc/holds`), and the spyc answers from its tabs, capture and tasks, a
  tab detached from the jar, which runs on for another spyc, holding nothing.
  Only that answer gives the jar up, as when the spyc that took it from the
  session has ended: an error, a spyc that predates the question, or no
  answer within the wait (one stopped past its lease) keeps it held. The
  wait bounds the ask and decides nothing. The look reads the
  jars before the sessions, and a handover saves the session it gives before
  it lets any jar go, so a jar seen with no owner mid-handover is named by a
  session the look then reads; no clock decides it. Then it asks each jar
  again, and one a spyc has taken since (a taker that has saved the session
  as its own) is owned, not offered. The pop-up says the programs still run
  only when no jar it names says its program has ended, and names each such
  one as ended (#2050). A jar a restore left alone because it didn't answer,
  kept saved for a later restore as the restore says, is held by the spyc
  that restored (#2239): kept in its runtime, never offered by its look and
  answered as held to `spyc/holds`. The restore keeps the jar's tab saved,
  unopened, as it keeps a tab it can't open (`DeferredTab`), so that
  spyc's saves list the jar with no new saved field: the look of a spyc
  started meanwhile finds it named by a running spyc's session and asks that
  spyc, as for any such jar (#2326), and a handover's save gives the tab to
  the session's taker, whose restore takes the jar back (#2325). A task's
  record, and a closed project with such a tab, go into those saves the same
  way (#2339); that spyc names such a task in session info only, and it leaves
  the restored session's record only as a restore takes it back. The jars of
  a session a spyc took over (`t`) are its own from the take-over's save, not
  from the restore that makes them tabs: it answers that it holds them while
  it checks them (#2238), and after a take-over dropped then, whose session
  `spyc -r` restores later, it neither offers them nor gives them up (#2228).
  A spyc refused that take-over leaves them out of its own look but doesn't
  say it holds them. `d` asks each offered jar again, off the loop, before its
  question goes up, which counts programs as they are then and leaves out a
  jar a spyc has taken (#2149); `r` asks the same before it takes any back,
  then reads the start marks and the saved sessions again as the look does,
  and leaves a jar another spyc is taking or has saved, or a handover gives.
  A tab whose jar went since starts nothing: nobody saw its program end, and
  that may have outlived the jar (#2497). One this spyc kept saved, unopened,
  is restored as a saved tab is instead (#2479). A restore
  that keeps such a tab saves the session at once, through the autosave's
  own save and in the same loop step, before it sets the flash that says it
  kept the jar, and so before that spyc draws it or answers any look's
  `spyc/holds` (#2340). Until then only the crashed spyc's record names
  the jar, so a restore puts this spyc's start mark beside each jar of the
  session before it asks them (#2360, `start_mark::mark_asked`), what a mark
  already there says of the jar's start kept in it: a look elsewhere leaves
  the jar. The save that lists the jar takes the mark; one of a jar the
  restore neither took nor kept, or of a pick dropped, is put back as it was;
  and a killed spyc's names no running spyc, so it hides nothing. A
  `spyc -r` picker asks with no marks, as an open list of sessions is no
  claim, so a pick asks again, marks first, whatever the picker heard.
  `d`'s `Y` asks again too before it ends
  anything: it reads the saved sessions again and asks each running spyc
  whose session lists the jar, as the look does, and leaves running a jar
  one of them holds, by its answer or its silence, or whose mark names a
  spyc that runs, saying which, the
  jars asked side by side. A `Y` answered before the pick still ends the
  jar: a listing in an open picker is not
  a claim (owner ruling 92). The pick then finds the jar gone, by the
  evidence a judge takes (`socket_state`: a free lock, or no socket and no
  lock held), whether it answered the picker with no owner or naming a
  spyc that has gone (#2225), or didn't answer, or held the session back
  as another spyc's, so the pick asked again and acts on that second
  answer: the picker's first finding is kept for this look
  (`Judged::asked`). A verdict given without asking the jars, as the
  session's spyc runs, looks which are still there by the same evidence,
  since that spyc keeps the tab of a program that has ended and its saves go
  on naming the jar. So the pick neither keeps the
  jar nor says it did: it says the program ended, not by this spyc, and
  restores the tab as one whose jar has gone. A jar with no owner also ends once its program
  does, leaving the same evidence, and keeps the program's exit a while
  first. So the pick can't tell which ended it, nor whether that was before
  the jar was asked, and its words, which name no time, are true of each.
  A jar already gone when the picker judged its row ended before, and the pick says nothing of it, whatever the row said. That check sits in the restore (`ended_since_asked`), so a
  take-over and any restore that acts on an earlier ask make it too. Of the
  tabs whose jars have gone, a restore starts a shell or an agent again and
  brings a command's back ended, and it never names as ended a jar that a
  running spyc has by then, since that spyc may be starting there again. A save that fails is no save: the flash then says the jar is
  kept, not kept saved, with the cause, and the autosave tries again (#2100).
  A restore that
  keeps no jar leaves its save to the autosave, unless it claimed the session
  and left a project of it: that one saves at once too, before its claim goes
  (`one-restore-adopts`, #1882). Once that spyc has gone, a later `spyc -r` of
  either record takes the jar back.
- **A session a handover gives is its taker's at once** (#2037). `^d` and
  `:upgrade` start, or keep, the session jar going by the session's name
  before they let any jar go, and its lock is held while its spyc runs. So
  a session saved as no running spyc's, whose session jar holds its lock and
  still runs its program, is that jar's spyc's (`Manifest::taken`): the
  `-r` picker marks it `running` and a restore of it is a copy, taking no
  jar and leaving the file to its spyc. The lock alone doesn't say so: a
  session jar lingers once its spyc has died, holding its exit and its lock
  (`exit_linger`), as when an `:attach project` giver dies having saved its
  session. A jar holding its program's exit, or naming a program no process
  runs as (read by its pid and start, a zombie gone), runs no spyc, and
  `spyc -r` takes that session whole; no clock decides it. `:detach
  project` and `:detach tab` start the moved session's jar before they let
  any jar go too, so their session is its jar's spyc's from then on. Before
  that jar runs, the session is taken on one of two facts. A `:detach` holds
  the moved session's handover lock (`state::handover_lock::hold`, a
  `flock` beside its file) from before it saves it until it lets its jars
  go, since its own file names those jars meanwhile. The spyc that asks for
  an `:attach` holds the lock of the session it asks for, from before it asks
  until it has taken the jars, saved them as its own and removed that
  session's file (`handover_lock::Taking`, #2102): the giver runs until it
  has answered, and once it has let its jars go and quit nothing else tells
  that session from a crash's. A second `:attach` of the session meanwhile
  is refused. And a live process
  other than this spyc owns a jar it names (`pane::jar::owned`) that no
  running spyc's saved session names: the giver of `^d` or `:attach`,
  until it lets go. A jar a running spyc's session names is that spyc's, as
  when `spyc -r` of a dead giver's file took it: it doesn't hold the moved
  session, and a restore of that session leaves it out, so no program
  starts twice. A giver that dies lets go of the lock and leaves its jars
  with no owner, and `spyc -r` takes the session whole. Its own jar's
  spyc, by the session's name, takes it whoever holds the jars meanwhile.
  And a restore leaves out what a running spyc owns and its saved session
  names (`Judged::held`, `Manifest::without_jars`):
  a giver that dies after the moved session's jar runs and before it saves
  its session without what moved leaves a file naming jars that jar's spyc
  takes, and `spyc -r` of that file restores the rest, never a second copy
  of the moved project or tab. No clock decides either.
  Every jar is asked off spyc's loop (`Manifest::judge`, one worker per
  session in the `-r` picker, `session_picker.rs`, whose pick the take-over
  of a session saved on another machine restores through too): a jar that
  is stopped or slow holds its describe for seconds, and would hold every
  frame. The
  row says `checking` until its answers land, and a pick made meanwhile
  waits for them. A jar whose socket may be live and that doesn't answer in
  time (`pane::jar::Owned::Unanswered`) says nothing: the restore leaves
  it out, never taking it as no one's or starting it again, and the row
  says `no answer`. Nor does a session jar holding its lock that doesn't
  answer (`SpycNamed::Unanswered`) say its spyc runs: whether that spyc is
  taking the session isn't known, so the restore leaves every jar the
  session names out with it, never a copy that starts them fresh (#2225).
  The picker's worker asks again while any jar doesn't answer
  (`Manifest::judge_asking_again`), for `ASK_AGAIN_FOR`, past the longest
  a live jar is silent: under load a jar misses one describe's wait and
  answers the next. That clock bounds the asking and concludes nothing,
  and bounds all of it: another check starts only when one as long as the
  last would end in time, and a session jar is asked once per check
  however many of its files are there (#2245). Only a jar that may answer
  later is waited for (`pane::jar::may_answer_later`): its lock is held,
  or a connection to it isn't refused at once. A socket that refuses with
  no lock held has no slow answer to wait for, so the picker doesn't wait
  on it; refusal still isn't evidence that the jar is gone
  (`jar-gone-on-evidence`), so it stays unanswered.
  A dead jar whose lock file a cleaner removed answers no differently, so the restore doesn't adopt the file either: like a
  project it couldn't open, the tab stays saved there for a later `-r`
  (the refuter's round 6). A jar any other live process owns that no
  running spyc's saved session names isn't left out, by any restore (a
  take-over's, and every later `spyc -r` of that record): its tab comes back
  `detached` and stays in the file, so a record names every tab whose jar
  may still run (the refuter's round 9). A take-over waits for its jars in
  the picker, its one row, as a pick does: a modal pager, so no tab is
  opened meanwhile that the restore, which replaces the project's tabs,
  would end. Closing it drops the take-over and says so; the record is this
  spyc's already, so `spyc -r` restores it once this spyc has quit. The
  restore's message names only what was found: a running pid, a session jar
  running its spyc, or a jar another process owns.
  It never names as ended a jar that a running spyc has by then, though that
  jar's socket has gone: that spyc may be starting its program there again.

<!-- SPYC-TRAP: partial-restore-keeps-saved-tabs -->
## Partial restore must keep unopened tabs in the next save

A session restore refuses unsupported agent commands per tab. The valid tabs
can resume, but autosave and quit overwrite the same session file. Saving only
the live panes would silently erase the refused records. The pure Model keeps
those records verbatim and the shared snapshot builder merges them back into
the saved list, mapping the selected live tab past inserted records. Spawn
failures receive the same protection. Session info lists the unopened tabs and
their reasons; none of their commands are executed. A wholly refused tab set
leaves the current session and its identity intact. The records belong to the
project they were restored into (`Project::deferred_tabs`), so a save with
several projects open merges each project's own back into its own tabs.

A refusal is about starting the tab again. While the jar its record names may
still hold its program, the restore takes the tab back from it instead
(`Record::TakingBack`), and a jar gone by then starts nothing
(`Spec::only_back`). So a codex saved before its home was known comes back after
a crash, and its home is read from the running process
(`LaunchEnvironment::of_program`), never from spyc's own environment. A tab
whose start would send its agent a prompt again is brought back the same way;
with its jar gone it opens unstarted, for `^a R` to start. A jar the user takes
back from the offer of jars no spyc owns comes back as the kept tab that names
it, so no save names one jar twice.

The same rule applies one level up, to whole projects. A restore opens every
project in the file, so it adopts the file only when every one of them opened
and no other live spyc is writing it. A project whose directories have gone, or
whose home or start directory another project already has, stays shut, and the
restore is then a copy: this process
keeps its own id and file, and the manifest keeps whatever the restore didn't
open, without the tabs it took (SPYC-TRAP
`part-restored-tabs-leave-the-record`). A copy of a running session also
starts its agents fresh and takes none of that spyc's tab ids or scope claims,
which still belong to its live agents. It starts the person's shell, but holds
every other tab that isn't an agent's
(`session_restore::shell_tab::CopyOf::holds`, #1997): a program that spyc still
runs would otherwise run twice. It also holds an agent's tab whose command gives
the agent a prompt or runs it once, or may do so, since the original has sent
that prompt already. A copy of a session saved on another machine
also holds an agent whose command spyc didn't build (#1848). "Running" means
the recorded pid is alive with the recorded start time: a crashed spyc's pid
soon belongs to another process, and a pid alone would mark its manifest
running forever.

<!-- SPYC-TRAP: one-restore-adopts -->
Two `spyc -r` that read one session whose spyc has gone would each take it as
their own: both adopt its file and start every tab's program, and nothing says
so (#1882). So a restore that would take a session saved here as its own first
claims the record's generation, as a take-over does (`state::sessions::claim`:
one `link(2)` wins), and the winner reads the record again
(`session_restore::take::claimed`): one saved since is another spyc's while that
spyc runs, or can't be told to have gone. One saved since by a spyc that has
gone, as a quit saves it, is restored instead of the record read: its own jars
asked, and claimed in its turn. What the picker read, and what its jars said,
are then of an older session, whose tabs may be fewer; which jars its picker
found there is kept, to name the programs ended since (#2380). The loser restores a copy
(`Taken::Claimed`), which starts no tab's own program, and names the spyc that
took the session. A claim that can't be written makes a copy too
(`Taken::Unclaimed`, #2476), with nobody known to have the session: its
programs may run in jars no spyc owns, so each tab of that copy keeps what the
record says of its program, and neither the copy's own start of it nor `^a R`
starts one beside a program that still runs, or may (`CopyOf::holds_beside_the_original`,
`beside_its_original`, SPYC-TRAP `jar-never-twice`). Those refuse for the copy
before a start of its own would, since that one's refusal names a `kill`, and
the program is the original's. For the same reason the copy's look for jars no
spyc owns leaves out every jar the original's record names
(`orphan_jars/originals.rs`). So does the look of a copy whose claim another
spyc won: until that spyc's save, no record names a running spyc to ask. A spyc that has the copy from its own record
(`^d`, `:upgrade`, a crash) finds the original among the saved sessions by the
program a held tab of the copy names. A claim stays while its spyc lives, so a restore
that read the record before that spyc's first save of it is refused too; a
restore that stops before it acts gives its claim up, and a claim whose spyc
has gone is passed. A spyc's own claim never refuses it. A restore that leaves
something of the session, a project whose directory has gone or a jar that
doesn't answer, adopts nothing, and a later `spyc -r` may take the rest while
it runs, so it gives its claim up too, but only once its own session is saved
(`save_and_settle_claim`): that record tells a restore which read the session
earlier what this one has. While it can't be saved, the claim stays. The
winner of a claim reads every saved session once it has won
(`less_what_others_have`) and leaves each jar that a running spyc's names to
it, not even starting an agent afresh: what the jars said may be older than
that spyc's restore, and a jar still starting says nothing. A tab goes by its id
there too, as a spyc whose jars are in another folder has the tab's jar at
another path (#2571). It ends as a
`spyc -r` begun after that restore would. A tab that spyc only keeps for a later
restore is marked unopened there; a task it keeps has no mark (#2339), so a task
is left to it only when its jar said a live spyc owns it. That is safe where a
tab's wouldn't be: a restore never starts a task again, and a jar with an owner
refuses a second, the task then `detached`. A pick asks the jars again when a
running spyc's session names a task of the one picked, as its picker's answers
may be older than that spyc's take. A tab that a
spyc before 3.1 runs without a jar goes by that restore's rules too: its program
starts again beside the first.

<!-- SPYC-TRAP: claim-goes-last -->
Each `spyc -r` leaves its claim in `sessions/claims/`, and a spyc removes those
of its own restores as the last step of its quit (`claim::Kept::let_go`,
#2477). A claim removed too soon would let a spyc that read the record before it
take the session again, and start every program twice. By then it can't: this
spyc's programs have ended, and the record has been saved since, so a take that
wins reads the record again and finds another save than the one it read. It
would pass the claim a moment later anyway, its spyc gone. Where one of those
doesn't hold the claim stays: the record is still the one claimed, or is gone;
it was saved on another table, or doesn't say where; another spyc has claimed
past it; or its spyc crashed, or let the session go by `^d` or `:upgrade`, and
its programs may run on. Those files are small, and nothing removes them.

<!-- SPYC-TRAP: part-restored-tabs-leave-the-record -->
A jar tells a later restore of the record whose a tab is only while the tab
stays in it. `^a R` starts a tab in a new jar, so a record that went on naming
the old one, gone, had its program started again beside the restarted one
(#2481). So a restore that leaves something of the session takes what it did
restore out of the record (`leave_the_rest_of`): each tab and task with a jar
that it has now, a tab it holds for its prompt too, and those a running spyc's
session names, as a restore that adopts the file drops them. It writes the
record second, its own session saved first, and before it gives its claim up. Killed between the two, both records
name the tabs, and the next restore goes by the jars. The record keeps the id,
time and spyc it was saved by, so it still reads as the session that spyc left,
and a restore that read it before finds other tabs in it once it has claimed
it, and restores it as it is now. A record changed meanwhile isn't written: it
is compared with the file as it was once claimed, not as the marks say, which
this restore's own starts change.

A tab saved as its first start waited for `spyc-jar` names no jar, and the start
a restore makes of it says nothing on disk until it has looked. Left in the
record, a second `spyc -r` made just then started its program too, or, once the
first one's mark was there, opened a tab it could only close (#2743). So a tab
with no jar goes by its id. One with no id
stays in the record, and a later restore starts it again beside the first. Where the record can't be written, or was saved
again meanwhile, it may still name what this restore took, so the claim stays:
while this spyc runs, a restore of that session is a copy. That starts only what
does nothing twice: a shell, and an agent afresh whose command gives it no prompt
and names no session (`CopyOf::holds`). A save made since the record was read is told from it by its closed
projects too: two saves in one second carry the same time, and the first one's
closed project was written over the second one's (#2744).

<!-- SPYC-TRAP: marks-into-the-record-first -->
What the marks say of a record's tabs goes with this spyc's own save, which
takes the mark of each tab it lists, one it keeps for a later restore too. The
record then named the program a restarted tab had before, which had ended, and
the next restore started another beside the one that ran. So before its own save
the restore has the record name each start that a mark says may have run a
program and it doesn't name, a closed project's too (`names_what_runs`). That is
true whatever is started next: the program, or the jar that was asked for one
and hadn't answered. A mark that says a start began nothing is untrue as soon as
this restore starts the tab, so that stays in the mark, and the tab stays as it
was saved.
A write that fails is made again once this spyc's own save is, with the claim
still held; where both fail, that save most often fails too and the marks stay.

<!-- SPYC-TRAP: start-counts-from-a-kept-boot -->
That start time is compared with one saved hours or a reboot earlier, so it
must read the same for as long as its process runs (#1697). macOS keeps the
time a process forked. Linux gives only clock ticks after boot, and its boot
time (`/proc/stat`'s `btime`) is the wall clock less the time since boot,
so a step of the clock, forward or back (NTP correcting a VM its host
paused, a clock set by hand), moved every start counted from it. A suspend
moves neither, as both clocks count it. A step alone reached
`Manifest::running` and the session prune's `another_spyc_runs` (a live
spyc's session read as not running: a restore could resume its
conversations a second time, a prune remove its file), `left_of` for a
`jar lost` tab's restart (nothing of a running program counted, so the
restart started beside it), `spyc attach` once its terminal detaches (the
session's spyc read as gone, and its token forgotten while it ran), and
`take_over`'s check of the client it signals (a step between its reads left
the old client unsignalled). `jar::held` and `jar::unreached` ask the jar's
lock and socket first and judge its saved process only once those files
are gone, so there a step mattered only together with a logout or a cleaner.

So `src/proc_group/boot.rs` keeps the first `btime` read in a boot in
`<state>/boot/<boot_id>`, made exclusively (the first spyc wins, no file is
replaced), and every start counts from it: `start_of`, `left_of`'s boot
check and a group's members (`sysinfo`'s own start time, counted from
`btime` as it reads now, is read nowhere). A saved start still means seconds
since the epoch, so no saved file changed form. Making a boot's file removes
only boot files untouched for 90 days, so another machine's on a shared
home stays, and each spyc touches its boot's file as it first reads it. The
one way back to a moved start: a boot's file that goes mid-boot anyway (a
cleaner, or a peer's sweep on a shared home when no spyc has started in
that boot for 90 days) is made again by the next spyc from `btime` as it
reads then, while spycs already running hold the old start, so after a step
the two disagree. Where the start can't be kept or read, every Linux start reads
as unreadable, said once on `:stderr`, and nothing falls back to `btime`
read now: a gone process still reads as gone (its `/proc` entry is read
first), a live one of the user's is held, `left_of` counts a process whose
start can't be read, and a session saved without its spyc's start is
running while that pid is a live process of the user's, whatever its session
jar's lock says (#2079): a free lock tells only that its jar has gone.

Seconds can't tell a process from a later one that took its pid within
`START_SLACK_SECS`, so a record also carries the process's exact start
(#1708, `src/proc_group/exact.rs`): on Linux the boot's id and the
`starttime` ticks, on macOS the stored start in microseconds, neither of
which a clock step moves. They are flat optional fields beside the seconds,
which are still always written (`boot_id`, `start_ticks`, `start_us` on a
jar record; `process_boot_id`, `process_start_ticks`, `process_start_us`
on a manifest), so 3.0 ignores them and `MANIFEST_VERSION` stays 3. Where
the record and the read both carry them, `proc_group::judge_exactly`
decides by them: a boot that differs is a process gone, an exact start
equal is the one saved, any other is gone, with no slack. `left_of` takes
a program of another boot to have left nothing, needs no boot time read for
one of this boot, and orders a survivor by ticks. `take_over` signals only
a client whose exact start reads as the jar named it. A jar's record gains
the fields when a restore takes the jar back and judges it the one saved.

What remains. A record without the exact fields (written by 3.0, or carried
forward without being judged, as a `jar lost` tab's), or with ticks but no
boot id, or with a field of the wrong shape or 0 (read as none, so a
session is never lost to one), is judged by its seconds within the slack,
for good: a pid reused within it reads as the
saved process, and a start an older build saved before a step mismatches
until that boot ends. macOS has no boot id here (`kern.bootsessionuuid`
needs an `unsafe` sysctl), so `left_of`'s boot check there still reads
`kern.boottime`, which a step moves: for a program already gone, a step
forward past its start reads as a boot after it, and the look counts
nothing it left; a program that still runs as saved passes it. macOS's
stored start is the wall clock at the fork, so a step back between a
program's fork and a survivor's can misorder them past the slack.

<!-- SPYC-TRAP: restore-skips-held-conversations -->
## A restore never resumes into a conversation another spyc runs

A copy leaves its file's pid behind, so the file reads as not running while the
copy runs its conversations, and restoring it again would resume them a second
time: two processes in one conversation, which splits it without a word.
`restore_session` therefore reads every manifest whose spyc is running
(`Held::by_running`), and `restore_plans` starts fresh any tab whose plan would
resume into something one of them holds, in whichever file the tab was saved:

- its saved conversation: by uuid anywhere, or by claude's name for it within
  the directory the name is claude's in, since a name is unique only there;
- with no conversation saved, a session only its command names (`zot -s NAME`),
  where a running spyc has zot in the directory the tab spawns in, since that
  zot's session isn't known.

A tab that comes back ended (`BackFrom::keeps_ended`) resumes nothing, so it isn't
started fresh: it keeps its conversation, though another spyc runs it by then. `^a R` and
`:start-held` resume it there, and look again as they do: where another spyc has it, the tab
starts fresh and says so (`plans::splits_anothers`).

A codex or zot tab whose conversation spyc never learned resumes nothing, held
or not (`ResumeAction::Unlearned`, #2680). `codex resume --last` and `zot
--continue` go on in the last conversation written in the directory, which any
other tab, another spyc or a terminal beside it may have written, and nothing
spyc can look at rules that out. So neither is ever built by spyc, by any way
in: each profile's `reconstruct_restore` is the one place that says so. The tab
keeps its record, like any that isn't held, and a program of it that still runs
is taken back first. One line counts all the tabs of a restore, with any that
start later because their jars were still on their way out.

A codex's conversation is learned from its command, its hooks or, failing both,
the times of its file (`app::codex_pin`). Times show that a conversation was
begun or gone on in, not by whom, so spyc remembers every codex it has had in a
tab, closed ones too, and gives a conversation to a tab only when no other of
them could have written it. How the tab was opened makes no difference, since
`/resume` in any goes back to an older one. A closed tab's conversation is
another's to go on in once its program was seen to end. When spyc can't tell it
gives none, and the tab stays one that may have begun the next. The files' times
are gone through in order, so a scan that comes late, or finds the files in
another order, names no other tab. What was worked out is taken back when a hook
or a command names the conversation as another tab's; without either, nothing
later shows it wrong and it stands.

Another spyc's codex may write in the same directory, and `:detach` makes that
case itself: the tab left behind goes on beside the one that moved (#2753). So a
scan also reads the other sessions' files, after the conversations, and takes
each codex tab they name by its program and that program's start. A conversation
one of them is in is no tab's here. For a tab taken back from its jar, the rest
of what such a codex could have written is in doubt too, all but the one begun
within two seconds of the tab's own program. A tab opened here isn't held back
so: two spycs side by side in one directory each keep what they learned before.
A codex that has ended counts if its session was saved since the first codex
here started, since what it wrote as it ended is newer than that tab. A tab that
comes back by `:attach` is the codex that left, told by its program. The files
say all of this already: no field was added.

Until 3.1 a fresh tab took the first unclaimed conversation begun
after it, so one gone back to an old conversation was saved with the next tab's.

A tab whose jar runs isn't started at all, so none of this holds it back
(#2482): after a crash its agent is still in its own conversation, saved or
not, and a fresh start gave up the record of its jar and left it running with
no owner. Such a tab keeps its record, by `jar::held` as every start asks it
(SPYC-TRAP `jar-never-twice`), and its start takes the jar back. Its command is
the fresh one, so should the jar go first, it still resumes nothing held. A
copy of a running session leaves that spyc's jars alone, as ever.

The check reads the plan the agent rebuilds (`reconstruct_saved_tab`), not the
id alone, so a tab its plan wouldn't resume (a non-claude wrapper, a claude
with nothing written yet) isn't counted. A tab its plan refuses stays refused,
its record whole, even when it would start fresh: a copy of a running session
once relaunched a codex's saved command verbatim, initial prompt included, so
a copy now keeps unopened whatever a restore of the file would. The copy's
record of any of the original's tabs, that one too, is made in one place
(`plans::copys_tab`) and names no jar and no tab id: kept whole, it had the copy
take the original's running codex once it read its own record. A fresh start
drops any resume an older save kept in the command (`fresh_command`). A held
tab leaves its tab id and scope claims with the holder, as a running copy's
tabs do. A record its spyc couldn't open is saved `unopened` and holds nothing.

A holder's tab names its conversation once spyc has pinned it: codex's and
agy's to the id in their resume command, claude's to the id it typed, a new
codex's once its rollout is matched. Until then, and for zot, which saves no
id, the holder is known only by its directory, which holds only a zot tab whose
command names its session. An agent started inside a shell tab is saved as the
shell and holds nothing. A file is only as fresh as its last autosave, a
couple of seconds behind, so two restores at the same moment can still miss
each other.

<!-- SPYC-TRAP: session-saves-in-order -->
## Session saves reach the disk in order

A save syncs, and a sync takes as long as the disk does: a few milliseconds
on a server's disk, more on macOS, where it is `F_FULLFSYNC`. So the debounced
autosave writes on a worker (`src/app/session/autosave_worker.rs`) and the loop
goes on reading keys (#2101). A quit's save, a `^d`'s, a handover's and any
other a step needs before it goes on is waited for where it is made.

The worker and the loop then write one file. An autosave landing over a later
save would put back what that save dropped: a session given to another spyc
would name this one again, or a quit would keep a tab closed before it. No
error shows. So one autosave is in flight at a time, and `build_manifest`, which
every save of this session is made from, first waits for it to land
(`App::finish_autosave`). No clock ends that wait: it is the disk's, as the
wait for the save that follows is. A quit waits before it looks for the
session's file, since the autosave may be making it. A save of another
session's file (a moved project's) needs no wait: no autosave writes it.

As the terminal closes, spyc waits five seconds at most, for the autosave in flight
and then for a save of what changed since that one began or within its debounce, or
of the same again where that one failed (`App::finish_saving_within`, #2534). What that save says is taken before spyc lets
any jar go. An autosave given up may still land, so nothing is written after one.
`SIGHUP` ends spyc at once and saves nothing.

<!-- SPYC-TRAP: first-thread-syncs-no-save -->
## No save syncs on spyc's first thread

A thread in a sync can't be ended until the disk is done, whatever kills its
process. A spyc is judged by its first thread
(`spyc-ends-with-its-first-thread` in [Jarred tabs](jarred-tabs.md)), so one
killed while that thread synced a quit's save or a `^d`'s, or whose terminal
closed then, read as running for as long as the disk took. `spyc -r` meanwhile
restored a copy, and its agents started beside the ones the jars still ran
(#2549). So a save the first thread asks for is made on a thread of its own,
and the first thread waits for that one (`sessions::save_aside`): the caller
goes on only once the save is on disk or has failed, as before, and a kill ends
the wait at once. A save another thread asks for, the autosave's worker or a
handover's, is made there. Guarded by
`a_save_the_first_thread_waits_for_is_synced_on_another` and, with the real
binaries, `tests/handover_faults/held_sync.rs`.

<!-- SPYC-TRAP: session-prune-by-last-save -->
## Session pruning ranks by last save, not by id

Each session lives in `<id>.json`, and `save_session` prunes the directory back
to `MAX_SESSIONS`. A new session's id is a random number (`sessions::new_id`):
2.x and early 3.0 builds took the clock's milliseconds, and two spycs started in
one millisecond then saved over each other's file (#2488). Their files keep
their ids. A restore that adopts the file keeps the id so later saves overwrite
one file (a copy keeps its own; see the partial-restore trap). The filename
therefore says nothing about recency: among the older ids, a session restored
every day has the lowest name in the directory while being the one saved most
recently. Ranking the prune by name deleted that file in the same call that
wrote it, whenever the directory already held `MAX_SESSIONS` newer-named files.
Nothing reported it, and the quit summary still said "session saved".
`prune_sparing` ranks by file write time instead, and never selects the file the
current save just wrote, whatever its timestamp says. A file dated more than an
hour ahead of the clock, from a machine whose clock ran ahead or a copy, goes
before the others: ranked by its date it would hold a place for good, ahead of
real saves (#2116).

Only a session that holds something counts towards `MAX_SESSIONS` (#2619,
`state/sessions/prune.rs`). A background task gives a session its file, and
once it has ended by itself the quit saves that file with nothing in it: twenty
of those pushed out twenty the user wanted. So the empty ones go first, however
new, and cost no other its place. Empty means no more than a launch leaves: no
tab, task, split, claim, pick, filter, variable or second project, a home and a
project name as they started, and a session name spyc drew. Which directory a
column was in doesn't count, as spyc makes no file for it either. A session with
nothing but tasks doesn't count while its spyc runs, since they may end and
leave it empty; left by a crash, it ranks with the others. A file this build
doesn't read whole, down to a field a later spyc added, is never taken for
empty: what it holds can't be seen. One gone since the prune listed it, as
another spyc's prune removed it, counts for nothing: taken for a session, it cost
the oldest kept one its place.

A restore that brings back part of a session marks its file
as just written before it saves the copy, so that save can't take the rest
(#2540).

Nor does it select a file whose spyc still runs (`another_spyc_runs`, on the
file's `pid` and `process_started` read on their own, so a form this build
can't read whole is spared too). The autosave writes only on a change, so a
detached session left idle is the least recently written file, and any
other spyc's save deleted it while its spyc ran: `:attach tab` then said the
session hadn't saved yet, a crash left `spyc -r` nothing to restore, and
`Held::by_running` couldn't see its conversations. While more than
`MAX_SESSIONS` spycs run, the directory holds one file for each.

The quit save skips a session with nothing to restore — no tabs, split or scope
claims — unless a file already exists under its id. Each file holds one of the
`MAX_SESSIONS` slots, so an empty quit would push out a real session. An
existing file is still overwritten, so tabs closed before quitting don't come
back on `-r`. One this spyc made for a task and never had more in
(`AppState::keeps_session`, and the file itself says so) is removed once its
tasks are over, whether the quit ended them (#2501) or they had ended before it
(#2619).
