# Architecture: Jarred tabs

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): spyc's side of a jar.

This page is for changing how spyc uses its jars. What a jar is and promises
any client is in [the jar's overview](../JAR_PROTOCOL.md) and the pages it links
to.

## spyc upgrades its jars one at a time, between turns

A jar replaces its binary only when spyc asks (R33), and spyc asks only for its
own build: the store entry it starts jars from (`app::jar_upgrades`). An
upgrade has no rollback, so spyc takes one tab at a time, and never one whose
agent is mid-turn (working, blocked or waiting) or whose jar is still starting.
Nor one whose jar runs a newer version than that entry (`crate::version_order`,
semver's order over the version the jar's build name or `jar` field gives, or
for one that can't answer the store entry its process runs): the
owner ruled that a running tab is never moved back on its own, and that
`:upgrade` and `spyc attach` ask before an older install, no by default
(#1439). The same version from other sources is still an upgrade.
Only tabs' jars are asked: the jar of a background task or a `!` command is
short-lived and keeps the build it started with (#2068).
No other jar is asked while one that may run the new binary hasn't answered.
Each look asks the jar what it runs first, and confirms after an upgrade that it
runs this build: the entry by name, or a copy with its bytes beside the jar's
socket, which is what a jar started outside any store makes of it (#2069). A busy refusal (no safe point in time) is asked again after
10 s, 30 s and 90 s, then left for the next start, and the user is told what
each try was answered. A rejected or failed upgrade stops upgrades for the
session, since the next would meet the same binary.

No answer in time is no answer (#1962): a clock bounds the wait, and what that
jar's process runs by then decides what comes next (`pane::jar::image`: the
running file's device and inode, before the upgrade was asked and after). On
its old build, as a stopped jar is, it hasn't taken the upgrade and says nothing
of the new binary: the rest are asked in turn. It may still take the upgrade
later, with another jar's under way, and spyc doesn't look at its image again:
a binary that hangs then takes that tab beside the one asked meanwhile. On the
new build, or when it can't be told (the tab doesn't know its jar's process, the
image can't be read, or it is a copy the jar made for a store of its own), the
binary may hang every jar that takes it: no other is asked until this one
answers, and the user is told so. A connection lost with no answer is looked at
the same way (#2483), but no answer can follow it: unless the jar's process runs
the old build still, upgrades stop for the session. A tab that ended, its
program's exit reported or the tab closed, says nothing of the binary. An answer
that comes late, a refusal too, is waited for with no clock and lands as one in
time does, except that a busy jar isn't asked again until the next start.

spyc's wait for an answer goes past `spyc_jar::limits::UPGRADE_AT_MOST`, the sum
of the jar's deadlines on the way to one, by 10 s for the steps that have none
(the binary's copy, the `exec`, the new image's resume): `UPGRADE_WAIT`,
asserted when it compiles. A requester that gives up sooner reports a failed
upgrade that then succeeds. The connection's own threads keep pinging and taking
output while it waits.

## A jar holds a lock for its life, across every upgrade

<!-- SPYC-TRAP: jar-gone-on-evidence -->
spyc reads the lock before it connects (`place::socket_state`), and only a
free lock makes a socket gone: the sweep removes it with its token and lock
file, and a tab's new jar may take its place. The sessions directory is swept
the same way. A held lock is a live jar, however busy. With no lock file to read, a jar that accepts a non-blocking
connection at once is live, and anything else is unknown, which is never
removed, since a token deleted by mistake can't be undone. The connect never
blocks: on Linux a blocking connect to a full backlog waits for ever.

<!-- SPYC-TRAP: jar-lock-outlives-its-connections -->
A connection that ends is judged by `place::state_after_end`, not by one
reading of the lock. An ending process's descriptors close in the kernel's
order, and macOS closes them from the highest down: a jar's connections,
accepted late, close before the lock it took first. A spyc that reads the lock
as its connection ends can find a dead jar's lock still held (a probe: 3 of
1,000 rounds, 0 with the descriptors' order swapped) and leave the tab
`detached` with no jar behind it (#1366). So a held lock is read again
until it is free or the jar describes itself, which only a live jar can. The
wait outlasts the longest a live jar answers nothing (`ENDED_LOCK_WAIT`), and
a lock still held then is `Live`, as it says.

## spyc outwaits a busy jar

<!-- SPYC-TRAP: jar-outwait -->
A jar parked for an upgrade reads and answers nothing for up to 15 s
(`spyc_jar::limits::PARKED_AT_MOST`, the sum of the upgrade's own step
deadlines). The new image's read of the blob, after the `exec`, has no
deadline: it lasts while the holder's end of the pipe is open (#1921), so a
holder that stays alive and sends nothing parks the jar as long. spyc's owner connection gave up on a socket that took no bytes
for 10 s, so typing into a tab while its jar upgraded cut the connection and
lost the lease, though the jar was only busy. A number raised past 15 s would
go stale the first time an upgrade step grew, so the rule is checked instead.
`src/pane/jar/mod.rs` asserts at compile time that every wait whose end gives
up on a jar, ending a connection, leaving a tab detached or failing a start
(`ADOPT_WAIT`, `END_HELD_WAIT`, `LINK_WAIT`, `TAKEOVER_WAIT`, `WRITE_STALL`),
outlasts `PARKED_AT_MOST`, and
that spyc pings inside the jar's `OWNER_DEADLINE`.
`every_wait_on_a_jar_outlasts_it_or_says_why_not` makes every time constant in
`src/pane/jar`, the app's jar modules and the jar client spyc calls, each by its
file and name, one of those or name why it may be shorter: a restart's wait for
the last jar to end and shutdown's wait for an exit report end in nothing that
can't be undone, and quitting must not hang on a jar. The jar's own timers
are held to the same account:
`every_timer_in_the_jar_is_classified_by_what_running_out_costs` puts every
time constant in `spyc-jar` in a kind by what running out costs (the program
served or parked before an upgrade's `exec`, after it, a peer's deadline, a
start, an ending, a poll), and a parked one must be part of `PARKED_AT_MOST`.
A running jar keeps its compiled-in timers for weeks, so each is sized for
its kind before it ships.

## A pane in a jar

<!-- SPYC-TRAP: jar-or-nothing -->
A pane tab's program runs in a `spyc-jar`
(`src/pane/jar/`), whose socket stands in for the PTY master and the child:
`PtyHost` drives it through `portable-pty`'s traits, as it drives a local
program. So do a task's and a `!` capture's; an overlay runs on a PTY of
spyc's own. `[pane] jars = false`, which turned jars off in 3.0, is read only
to say that it does nothing (#1612). Every build does the same: nothing
decides what a build does by its version (`src/version_guard.rs`).

- **A program runs in its jar or not at all** (the owner's decision of
  2026-11-15). A jar that can't be started, ends before it answers (one that
  doesn't speak spyc's wire version exits with 75 first), doesn't answer
  while it holds the program, or would sit in a directory others can reach
  fails the tab, which says which and ends `not started`. Running the program another way made a tab that looked
  like any other and died with spyc, and kept two ways of hosting a pane
  alive. `jar::spawn` returns a jar or an error, and
  `no_start_that_asks_for_a_jar_launches_the_program_outside_it` holds
  `PtyHost::spawn` to one launch on a PTY of spyc's own, a start with no jar
  asked for, and `no_start_with_a_record_reaches_a_pty_around_its_jar` holds
  `src/app` to one such start, an overlay's, beside `crate::perf`'s scenarios,
  which no user runs.
- **A tab with no jar to run in says why and what to do** (#1612). A
  `spyc-jar` missing from beside spyc, one that can't run, one of another
  build, or one that doesn't speak spyc's wire version fails the tab with
  `jar::NoUsableJar`: it ends `not started`, saying to check spyc's
  installation. A runtime directory that can't be made, or isn't this user's
  alone, fails it with what to set instead (`Place::prepare`). A restart makes
  that directory where it is missing, and puts a file in the tokens' folder and
  takes it away, before it ends the program it replaces (`jar::takes_a_start`; for a
  tab on another host `remote::mark::takes_a_far_start`): on the loop, so a refused
  tab stays as it was, and again on the start's worker. `access` would say yes for a
  full disk or a link in the folder's place, and no for a folder that a start sets
  right. A runtime directory that is there and won't do is refused on the worker
  alone (`jar::takes_a_socket`), and the tab says so. For a tab on another host the
  loop looks at that too: the start takes the tab's connection, which ends the
  program there before the worker could look.
  `^a R` starts the tab once that is mended: a store that found no usable `spyc-jar` looks again
  for the next start (`store::start`). No unit test starts a jar in the user's
  own runtime directory (`pane_starts::this_users`).
- **What a spyc before 3.1 left outside a jar is still looked for.** A session
  it saved with jars off names such a tab's program and no jar, and a restart it
  made there left a mark with no token. A restore looks for that program as for
  any other, never starts a second one beside it, and starts the tab in a jar
  once it has ended. Tests make such a tab with `App::open_tab_outside_a_jar`.
- **A jar knows what it holds** (R18, `src/app/jar_info.rs`). spyc tells
  each tab's jar `is`, `pane_id`, `label`, `agent`, `project` and
  `project_home` on the loop's pass before it waits, only what changed since
  that connection last told it, so a rename reaches the jar however made. A
  tab demoted to a task keeps its jar, its connection moving with its
  `PtyHost`, and the jar hears `is` = `task`; promoted back, `pane`. A
  running `!` capture's jar hears `capture`; its start says `is`, `command`
  and `label` already (#2230), since the capture's program runs from that
  start's welcome, on a worker, and a spyc that ended before the start
  landed would leave the jar told nothing, named by a directory. The jar
  keeps them when its owner goes: after a crash, `spyc --jars`
  (`jar::listing`, which only reads) names an orphaned tab by them.
- **A jar is told that its program is stopped** (`suspended`, R18), since the
  saved session, written later or not at all, can't say so of a program that
  outlives it. `jar::Signals::send` tells it `yes` before the `STOP` and
  nothing after the `CONT`, whoever sends them (`^z`, `:pause`, `:fg`). A take-back
  asks for the word on the thread that asks who turned the kitty flags on, so
  a busy jar holds up no tab, and `App::settle_stopped_programs` marks the
  tab or task. A jar that doesn't answer in time is asked again over its owner's
  own connection, which it answers when it can (`kitty_owner::Described`,
  #2711). Until its word comes a task taken back may be paused and not say so:
  `:task-to-pane` tells it to go on at once, and one that `:fg` brought to the
  front is told so when the word comes. A jar's `yes` is checked against the program's process group,
  given 500 ms to stop: a spyc killed between the word and the signal, a
  connection that ended there, somebody else's `CONT` or an older spyc's, which
  clears no word, leaves a program that runs. With nothing to check by the word
  stands. The other order would show a stopped one as running, which takes two
  `^z`, and would let typed keys go to it.
- **A `!` capture runs in a jar too** (S2c, `src/app/capture_starts.rs`),
  started off the loop as a tab's is: the capture opens on a stand-in host
  that prints nothing, and the jar's host takes its place when it lands, in
  the capture or in the task it was sent to meanwhile (each keeps the
  start's id until then); one closed meanwhile ends the host that lands, and
  one cancelled (`^C`, `^\`) is closed so (`capture_starts/cancel.rs`,
  #2579). While its jar is being taken back, its program runs already: the
  signal is kept, and sent as the host lands. Its jar keeps the program's
  output and exit until an owner collects them (the start's exit linger,
  `spyc_jar::cli::UNTIL_READ`): with spyc there, the jar ends as spyc
  acknowledges the exit, which it does as it reads it; after a crash, the
  jar waits for a spyc to read it. No usable jar fails the capture with
  why and what to do.

- **Nothing spyc sends waits on the jar** (finding 4). Frames queue for one
  writer thread per connection, which pings whenever it's idle, so a jar that
  stops reading holds up neither the event loop nor the parser.
- **A socket's directory is this user's** (finding 14): under
  `$XDG_RUNTIME_DIR`, else `$TMPDIR`, else `/tmp/spyc-<uid>`, and both spyc and
  the jar check it is a directory, not a link, owned by this user and closed to
  others before trusting a socket there. spyc checks it on every path, not
  only when it starts a jar (the 3.0 review, E2, where another user's
  `/tmp/spyc-<uid>` got the token and the keys `spyc attach` sent): one check
  in `jar::place` (`trusted_dir`, `trusted`), and the only connect, lookup
  and attach to a jar's socket wrap it, which
  `every_jar_socket_is_reached_through_the_ownership_check` keeps true. spyc
  checks the runtime directory's `spyc` too, and that the socket itself is a
  socket of this user's. A jar rebinds a deleted socket only in a directory
  that passes its own start's check. A program finds its jar by
  `SPYC_JAR_SOCKET`, never by working the path out again.
- **A tab's program never runs twice** (finding 7). A jar's socket is named
  after its tab, and a saved session records it. A restore that finds the
  tab's jar running takes it back: the pane starts from the jar's newest
  snapshot this build can use (the binary form when this build made it,
  else the portable one, and past a gap the newest anyway), and the jar
  replays what the program printed since. A jar that won't take it, owned by
  another spyc or with no token here, leaves the tab `detached` with
  nothing started in its place. Any other start but a restart's is refused at once
  when the tab's jar says its program runs. When the jar says its program
  has ended, or doesn't answer, the start waits up to 20 seconds for it to
  go, and otherwise the tab doesn't open.

<!-- SPYC-TRAP: jar-never-twice -->
- **Every start whose record names a jar asks that jar first** (review 3.0,
  C1 and C2). The invariant above was once kept call site by call site, and
  the sites without the check (`^a R` on a detached tab, a restored tab whose
  id a live tab held) each ran a program twice. Now a tab's start carries the
  jar its record names (a restored tab's saved one, the one a restart replaces)
  to `jar::held`, which asks the jar's lock.
  The lock is asked before the socket file: a cleaner can delete a live
  jar's socket, which the jar binds again, and a held lock still says it runs.
  A held jar is taken back, or, for a restart, has its program ended through
  it and is seen to go before anything starts.
  A retake waits on the jar, never on one welcome's clock: it closes the
  tab's old connection first, asks again while the jar is silent, and waits
  for the jar to say a connection of this spyc's has gone (P1). Only a jar
  another spyc owns, or one this spyc has no token for, leaves the tab
  detached, and `^a R` there is refused, naming the owner, whom it asks the
  jar for at that moment. Guarded by
  `no_start_that_asks_for_a_jar_launches_the_program_outside_it` and
  `no_start_with_a_record_reaches_a_pty_around_its_jar`.
  The jar's files aren't the only evidence (refuter round 4, R4-1): a logout
  and a login between two of a jar's checks take its socket and lock file
  with the runtime directory, the jar still running. So a saved tab records
  its jar's pid and start time (`SavedTab::jar_process`, an optional field an
  older spyc ignores, so no `MANIFEST_VERSION` bump: such a spyc behaves as
  it did before), and `jar::held` holds a record whose files are gone while
  that process runs, as `proc_group::saved` judges it, the one judge #1352's
  spycs share: another user's process (`kill(pid, 0)` answers `EPERM`) or
  one whose start this user can't read is no jar of theirs. Whether a pid
  runs at all is asked in one place, `running.rs`, by spyc and its tests: a
  zombie, which `kill(pid, 0)` still finds and which nothing reaps in a
  container with no init, has ended there (#1968). Guarded by
  `one_place_says_whether_a_process_runs`.
  <!-- SPYC-TRAP: first-thread-gone-is-not-ended -->
  Linux shows a program whose first thread has called `pthread_exit` as `Z`
  too, for as long as its other threads run. Taken for ended, `^a R` could
  start a second copy beside it, so a `Z` counts as ended only when the same
  `stat` line counts no other thread. Guarded by
  `a_program_whose_first_thread_has_ended_runs_while_another_does`.
  Such a tab is left `detached`, and `^a R` on it tries the
  take-back again once the jar answers.
  <!-- SPYC-TRAP: another-users-program-runs -->
  A jar or a spyc is never another user's process, but a tab's program can be:
  one whose command is `sudo …` is root's from its first moment. `EPERM` says
  only that a process is there, so for a program its start decides whose the pid
  is now (`proc_group::saved_program`, `jar::program_runs`), and one that can't
  be read may be the program's. Taken for ended, `^a R` and `spyc -r` started a
  second beside it. Linux shows the start in `/proc`, unless `hidepid` hides
  it. On macOS `libproc` refuses it and `sysctl` tells it
  (`proc_group/others_start.rs`), so a pid that a system process took since
  holds no tab. Its terminal is read there too: unread, each key typed at a
  `sudo` tab would be asked about at `^d` and refuse `:detach`. A group whose
  every process is another user's refuses a signal too, and is there. Guarded by
  `a_tab_whose_program_runs_as_another_user_is_not_started_twice` and
  `a_tab_whose_programs_pid_another_users_process_took_starts`.
  <!-- SPYC-TRAP: spyc-ends-with-its-first-thread -->
  A spyc is judged the other way: its first thread runs its loop and ends only
  with the process, so for a pid saved or named as a spyc's, a `Z` first
  thread alone says it has gone (`running::spyc_has_ended`, through
  `proc_group::saved_spyc` and `start_of_spyc`). A killed spyc one of whose saves
  is in a sync the disk holds up stays `Z` with two threads until the sync
  returns, its connections open. Counted as running, its session was restored
  as a copy, and its agents started beside the ones its jars still ran. That
  save can't land later: a killed thread goes no further than the call it is
  in, and a rename already begun holds the directory's lock, so the next
  spyc's save comes after it. Guarded by
  `a_session_whose_killed_spyc_cant_end_yet_is_restored_whole`, and by
  `every_judge_of_a_saved_pid_says_whose_it_is`, where a new caller says
  whether its pid is a spyc's.
  What a start read of the jar before decides nothing at the spawn itself
  (#1792, refuter round 4): a jar can go between a restart's read and its
  start, leaving a program that ignored the hangup running. So one function,
  `pane::earlier::start_program`, starts every tab's program, on a PTY of
  spyc's or in a jar, and its first statement asks whether the program the
  tab had before (`Earlier`) has ended as it is at that moment: its exit seen,
  or its process, by pid and start time, and its group gone. A program spyc
  can't name, its end unseen, starts nothing. Guarded by
  `one_function_starts_a_tabs_program_and_checks_first`, which lists the
  other primitives that start a program (the session's own jar, `exec`) and
  why each starts no tab's.
  An exit seen settles it for a restart's first look too (#2177). A jar sends
  the exit before it takes its socket and lock file away and ends, and for
  that while `jar::held` still says it may hold a program. So a tab that has
  seen its program exit names no jar to end first (`App::held_jar_of`): the
  restart asks nothing, refuses nothing and doesn't wait on that jar, as once
  the jar has gone. A lost connection is no exit. Guarded by
  `a_restart_right_after_its_programs_exit_is_not_refused_as_its_jar_ends`
  and `a_restart_right_after_its_programs_exit_asks_nothing_as_its_jar_ends`.
  A tab's saved jar and program change in one step (#1869): each saved tab
  says what its save knew of its program (`SavedTab::program_state`): it
  runs, was told to end, ended, or a start in its place was in flight, the jar
  fields then naming what that start replaced. A restore of a save taken
  mid-start takes the start's own jar back first. Such a save names the tab's
  program only while the start had begun nothing in its place
  (`Forget::still_goes_by`, #2585, #2594): what the start began after the save,
  its mark says, which such a save therefore never removes
  (`restart-read-with-marks`). So a restore looks for the program named, and
  where none is, nothing can tell what the start began, and it starts nothing
  (`Earlier::of_saved`). A 3.0.0 spyc refuses both. An older save of a tab a
  later session started again, whose own program has ended, is read with the
  program the later save names while that runs and the later spyc doesn't, since
  that save took the start's mark (`started_since::follow_each_other`, #2571).
  A later save that has the tab as a background task names no program, so it
  leaves the mark (`restarts-mark-outlives-its-save`).
  A tab `^a R` gave a new id is linked to its old one by its mark alone, which a
  save leaves while another session's file names that one
  (`restarts-mark-outlives-its-save`, #2540). Only a
  file written before the field, which leaves it out, restores a tab naming
  nothing as one that had no program.
  A start names only what it starts (#1792, the owner's option 1, after
  refuter round 4b's second round found a failed or detached start naming
  the program it replaced): once `start_program` has found the tab's program
  ended, it makes the tab forget it, then spawns (`earlier::Forget`, which the
  tab's stand-in and a save read), and only the start's welcome (`jar::connect`) or its
  spawn's pid names one, guarded by
  `only_a_welcome_or_a_spawns_pid_names_a_tabs_program`. A failed start, a
  start left `detached` and a crash mid-start each leave the tab
  `Unknown`, keeping the jar the start asked for, and a restart of it
  refuses, naming that jar and `^a x`. The spawn's own error, the OS
  having made no process (a failed spawn reaps the child it forked), says
  nothing ran, and that tab reads `None` (the owner's (B)). So does the end of
  a jar no owner had asked for its program, by its start's mark
  (`jar-asked-on-disk-first`), once `jar::spawn` has reaped it (#2532), and of
  one that refused its first owner with reason 0, which a jar gives an owner
  only where its program's start made no process, as in a directory that has
  gone (`a_jar_refuses_an_owner_unspecified_only_where_its_program_didnt_start`).
  So does the exit status of one that ended as its own start failed, as with no
  thread for it, whatever was read of its refusal (#2698,
  `a_jar_ends_with_a_failure_only_where_its_program_didnt_start`). A jar with
  no thread for the start's connection closes it and runs on, and is asked
  again.
  Nothing else calls `Forget::nothing_ran`.
  A start refused beside the tab's program, or what it left, started nothing,
  so its stand-in looks on for that program (`JarFacts::looks_for`, #1910),
  and a save names it: the tab starts once that has gone, judged by pid and
  exact start as any start judges it, never by a clock. Only a look that has
  just found something of the program running sets it, since then no start has
  gone ahead in the tab's place since; it is kept apart from the program the
  tab runs, which a welcome or a spawn's pid alone names. A tab `spyc -r`
  leaves beside its saved program looks on the same way, its screen naming no
  pid; one whose save names no program doesn't; nor does one left to a jar that runs, which may run a
  program started since the save; nor one whose restart never saw its program
  end, whose jar ran on without this spyc (#2025, `restart-refuses-before-kill`).
  Nothing may refuse a start before that look (#1851). A start refused first,
  as by a socket directory whose path is too long, once left a tab that read as
  one that never ran a program: it was saved as ended, and the next start ran a
  second copy beside the first. So the start's worker looks before it asks for
  a place, a binary, a socket or an environment, `jar::spawn` looks again
  where a jar it was to take back has gone, and each says it found the
  program ended (`Watch::found_ended`). A start that stops without having said
  so, a panic of its worker's included, leaves a tab whose program's end
  wasn't seen, never saved as ended. Guarded by
  `a_start_refused_for_its_long_directory_never_runs_a_second_copy` and
  `a_start_that_stops_before_its_look_never_reads_as_ended`; the kept program by
  `a_restart_refused_beside_a_survivor_starts_once_it_has_gone`,
  `a_tab_restored_beside_a_survivor_starts_once_it_has_gone`,
  `a_tab_restored_from_a_mid_start_save_beside_a_survivor_never_restarts` and
  `a_restore_of_such_a_save_starts_nothing_beside_the_program_it_names`.
  A start that failed before it looked (its worker panicked) saw nothing end
  and started nothing, so its stand-in keeps what the start had to look for (`PtyHost::keep_earlier`, #2494): the program,
  which the next start and a save then name, or, where nothing named one, that
  nothing does, so the next start refuses as this one would have. A start that
  saw the program end, or found nothing of it left, its own kill sent or not,
  and then failed leaves nothing (`Forget::saw_its_end`), as a live tab's
  `^a R` whose new jar can't start does (#2532). So does one whose program's
  exit came over the tab's own connection as the start stood, no kill sent,
  though it failed before it looked (`taking::SeesItsExit`): that connection goes with the start,
  and nothing says it again. The loss of that connection says nothing of the
  program. A jar still there after its program's exit was seen holds none, so
  the stand-in doesn't name it (`Watch::saw_exit`): named, it would read as one
  lost with its program once it had gone. One that failed once its kill
  had gone, before it saw that end, leaves the tab told to end. A start whose
  jar ran as the start asked it leaves no name, for the reason above, unless it
  failed once that jar's welcome had named its program: its stand-in looks on
  for that one, told to end (`Forget::left_to_end`), and names that jar where it
  has the socket of the jar asked first, as a restored tab's does. A restore
  whose jar has gone by the time its start looks goes by the program its save
  names only where that jar was the process the save names
  (`held::held_by_its_saves_jar`, #2553): a jar runs one program in its life. That
  takes two looks, at the jar's lock and at the process, so a jar that goes
  between them is looked for once more (`held::looked`), never taken for
  another's. Guarded by
  `a_tab_restored_as_its_jar_goes_between_two_looks_starts_again`. A
  jar at the same socket that is another process may have run a later program,
  so then nothing starts and the tab can't be restarted. A restore's
  start that waits for its jar, its program ended, is never replaced (#2680), nor
  is `^a R`'s once the program before it has ended, or where the tab had run none
  (`Forget::replaces_an_end`, #2639): a second start would know only that a start
  was in flight, and refuse. One that hangs is closed with `^a x`, as `^a R` then
  says. `^a R`
  leaves it to go on (`leaves_a_restart_to_its_start`) and is made after it only
  where it began nothing, as one that only takes a tab back
  (`Forget::owes_a_restart`); a save made meanwhile still names the program that
  ended. A tab left
  `detached` because its save's own jar was ending, or out of reach, keeps
  that program too, and `^a R` starts it once the jar has gone; one whose jar
  another spyc owns keeps none, as that spyc may have started it again. Guarded by
  `a_tab_restored_as_its_jar_ends_starts_once_that_has_gone`,
  `a_restart_as_a_tab_waits_for_its_jar_starts_it_once_that_has_gone`,
  `a_save_made_as_a_tab_waits_for_its_jar_starts_it_again`,
  `a_restart_after_a_restore_that_failed_first_looks_for_the_program`,
  `a_restore_whose_jar_went_running_a_newer_program_starts_no_copy` and the
  tests beside them.
<!-- SPYC-TRAP: jar-client-rule -->
- **A client that meets a critical kind it doesn't know closes its connection,
  and connects again only when asked** (#1790, #1796, #1797, #1801). A version-1
  client can't tell what such a frame orders, so it doesn't carry on as if it
  could; and each caller once met one its own way: a tab taken back met it,
  was retaken and met it again, every `LET_GO_POLL` (#1790); the attach
  client said only that the connection closed (#1796); the MCP proxy asked
  its jar every 250 ms and logged the wrong cause (#1797). Now `Client::recv`
  hands the kind to `client/rule.rs`, which closes the connection, every half
  and clone of it, so an owner's lease goes as at any close (the jar acts on
  every whole frame sent before it, and the lease goes when its reader
  reaches the end of what was sent) and an outbox's pings stop, and returns
  an `UnknownKind` that names it. The fact lives on what held the
  connection, never in a record of the process's, so a new jar is a new
  fact. The tab's link keeps it (`Link::met`), and `lease_lapsed` is false
  while it does, so nothing takes the tab back on its own: it stays
  `detached`, naming the kind, its program running on, and `^a R` ends the
  program in its jar through the never-twice check (`jar::held`, then
  `end_held`) in one try: a jar that sends the kind again during that end
  leaves the restart refused, naming it, with nothing started (`end_met`).
  A take-back that meets one stops there, on its owner's connection
  (`Try::Met`) or on a lookup of who owns the jar (`Holder::Met`). The MCP
  proxy (`PaneJar`) asks its jar again only for a request it can't serve
  without it, once, and logs the kind once a session; the attach client, one
  connection's life, ends saying it, and `spyc attach`'s takeover ends at
  the first lookup that meets one, its error naming it. spyc's link to its
  own session jar ends saying it on standard error, and wakes the loop with
  no terminal attached. A tab's start that meets one looking at its last jar
  refuses, naming it (`Said::Met`), and the owner link's look at its jar once
  its connection ended takes one for the answer of a jar that runs
  (`state_after_end`). A retry before any welcome isn't covered. Guarded by
  `every_client_meets_an_unknown_critical_kind_through_the_one_rule`.
<!-- SPYC-TRAP: restart-refuses-before-kill -->
- **A restart that refuses sends the program nothing** (#1792). `^a R` on a
  live jarred tab once killed the program over the tab's own connection
  before `jar::end_held` decided whether to go ahead. A jar that was stopped
  (its socket and lock file gone, as a logout leaves them) got the kill
  queued, the restart refused, saying nothing was started, and the jar
  carried the kill out once it ran again. Now the restart sends no signal of
  its own: the tab's connection is handed to the start (`jar::OwnLink`), the
  replaced pane signals nothing through it, and `end_held` kills over it
  only past every check that can refuse, then sees the exit and the jar go
  before anything starts. A shell that is itself in front is hung up on there
  first, and killed if it hasn't ended a quarter of a second later (#2650).
  Once spyc has its exit no kill goes. One already on its way when the shell
  ended reaches nobody either (SPYC-TRAP `jar-hangup-leaves-the-rest`). A restart that refuses drops the connection as a
  crash would, and the jar holds the program. Guarded by
  `a_restart_that_refuses_sends_its_program_nothing`.
  A jar stopped with its socket in place passed every check, took the kill
  queued, and was refused on a timer. So the jar must first answer a ping
  over that connection (`link::RESTART_PING`); one that doesn't is refused
  with nothing sent. Once the kill has gone, no timer refuses: the restart
  waits for the exit and for the jar to go, saying so, and ends only when
  the tab closes (its close says the kill was sent and the end wasn't seen,
  naming the jar) or the connection is lost first (`jar::ToldToEnd`, nothing
  started). That holds on the token path too: the restart pings while it
  waits, so the jar keeps its connection past the jar's deadline, and a
  connection that closes is looked at again only once the jar has taken
  its socket away, as one ending does (#1695); a jar killed leaves its
  socket. Guarded by `a_restart_whose_jar_doesnt_answer_sends_its_program_nothing`,
  `a_restart_whose_jar_doesnt_answer_its_own_connection_sends_nothing`,
  `a_restart_that_has_sent_its_kill_waits_for_its_program_to_end`,
  `a_restart_closed_once_its_kill_is_sent_says_so_and_names_its_jar`,
  `a_token_restart_whose_jar_dies_holding_its_kill_starts_nothing` and
  `a_restart_waiting_on_its_programs_end_keeps_its_connection`.
  A tab left so keeps what it knew of its program through the restart's
  stand-in (`PaneTabs::replace_at`), so once its jar has gone it reads
  `jar lost`, and a second restart refuses while what the program left
  outlives the jar, as any lost jar's does (#1582), or, knowing no program,
  refuses outright. Guarded by
  `a_restart_after_a_kill_whose_end_wasnt_seen_starts_no_second_copy`.
  A restart that fails before it saw that program end started nothing, so
  its worker says which program that was (`Watch::end_unseen`), and the
  stand-in keeps it apart from what a start looks for (`JarFacts::unended`,
  #2025): once the jar has gone, the tab and `^a R` name what still runs of
  it, with its `kill`. That name starts nothing, and no save says it: the jar
  ran on without this spyc, so another spyc may have taken the tab back and
  started the program again there, which this one can't see. So the tab can't
  be restarted once that program has gone either. One whose end was seen isn't
  kept, nor is one in a jar another spyc owns, whose program is that spyc's.
  Guarded by
  `a_restart_refused_by_a_silent_jar_never_starts_beside_another_spycs_copy`,
  `an_unacted_restart_kill_then_a_dead_jar_names_the_program_that_runs`,
  `a_refused_tab_whose_jar_then_dies_names_the_program_that_outlived_it` and
  `a_restart_refused_for_another_spycs_jar_never_offers_to_kill_its_program`.
  It also keeps that the kill went (`JarFacts::told_to_end`), so what `^a R`
  asks and `:hooks on!` says of it while its jar may still be there names
  the kill and the unseen end, never that the program runs. Guarded by
  `once_its_kill_went_neither_r_nor_hooks_says_its_program_still_runs`.
  A second restart of such a tab carries the kill into its stand-in's
  `Watch` (`Watch::told_to_end`), so whatever refuses it, `end_held` says
  the kill went and the end wasn't seen (D6). Guarded by
  `a_second_restart_once_a_kill_went_never_says_its_program_still_runs`.
  A jar gone once the kill has gone, the exit unseen, is `jar::GoneUnseen`,
  never the way clear: a jar that panics takes its socket and lock file
  with it, and the program may outlive it. The start looks for what the
  program left (#1582) and refuses while anything runs, or, knowing no
  program, refuses outright; a restored tab's stand-in carries its saved
  program for this. Guarded by
  `a_token_restart_whose_jar_dies_with_its_files_after_the_kill_starts_no_second_copy`.
  A restored tab left `detached` keeps that program as it lands, so once
  its jar dies, `^a R` and `:hooks on!` look at the jar as it is, not at
  the label, and refuse while what the program left outlives it (D8).
  Guarded by `r_hooks_and_x_on_a_detached_tab_whose_jar_died_act_on_the_jar_not_its_label`.
  One left so beside a program that outlived its jar has a thread wait for the end
  of all that runs of it (`ExitWatch::on_all_of`), and reads `not started` then
  (#2815). It starts by `^a R` alone, which looks for that program once more, and a
  save of it is what it was. Where the kernel can't watch, it stays `detached`.
  Every start in the place of a program whose end wasn't seen looks for
  what it left as it starts, on the start's worker, whatever reached it
  (`^a R`'s `y`, `:hooks on!`, the token path or the tab's own
  connection); a question asked before decides nothing. `end_held` says a
  jar gone before any kill went, with no exit seen over the tab's
  connection, is `jar::GoneFirst`, and a restart of a tab whose jar has
  already gone carries what the tab knew of its program
  (`App::lost_jar_of`, `Record::Lost`). Either way the start refuses while
  anything the program left runs (#1582), or, knowing no program, refuses
  outright. Guarded by
  `a_restart_confirmed_once_its_jar_died_starts_no_second_copy`,
  `a_told_tabs_restart_confirmed_once_its_jar_is_seen_gone_starts_no_second_copy`,
  `a_restart_whose_jar_panics_before_its_kill_starts_no_second_copy`,
  `a_restart_whose_jar_is_killed_before_its_kill_starts_no_second_copy` and
  `a_hooks_restart_whose_jar_panics_before_its_kill_starts_no_second_copy`.
  <!-- SPYC-TRAP: nothing-left-takes-two-looks -->
  One list of the processes under a program's ids can't say that none runs: one
  that forks as it is looked at, and exits before it is read, reads as ended, and
  its child is in no list made before the fork (#2659). So a look that finds
  nothing is followed by another, until one lists no process the look before it
  hadn't (`proc_group/looks.rs`): each of those had ended by then, and what
  has ended forks no more. A process that went before its session could be read
  counts as listed too. No wait and no number of looks concludes it: after 64 that
  each list another, the start is refused, as it is when the processes can't be
  listed or read at all, with no file left to open: what a look didn't see isn't
  known to have gone. The refusal then says that spyc couldn't tell, never that
  something runs, and that `^a R` looks again (`proc_group::Untied::Unsure`).
  A signal 0 to the group wouldn't do
  alone, as it answers for a zombie and says nothing of the session's other
  groups; on Linux, whose `/proc` is listed a part at a time, one that finds the
  group while the look listed none of it asks for another look.
  A refusal names less than it counts (#2048). It counts every process
  under the program's session and group ids that started no earlier than
  the program, but names one, with the `kill` that ends it, only while the
  program itself runs at its pid as saved, judged by its start
  (`proc_group::Left::tied`): no group or session id can be another's while
  its leader holds the pid. Once the program has gone, a later process that
  took its pid as its group's leader, left a member and ended reads just as
  the program's own leftover would, so a restart refuses beside either and
  names no pid. A screen is written once, so it names no pid at all: a
  restored `detached` tab says its program was still running, and only
  while what runs is tied to it; untied, it says spyc can't tell which
  process runs. `^a R` on it reads the program's start again as it refuses,
  so it does name that program, by the pid and start its save recorded, with
  its `kill` (#2071). Guarded by
  `a_restored_tab_beside_its_running_program_names_it_at_a_restart_by_its_saved_start`,
  `what_runs_is_named_only_while_the_program_itself_runs_as_saved`,
  `a_later_group_on_a_gone_programs_pid_is_refused_beside_and_never_named`,
  `a_restored_tabs_screen_offers_no_kill_once_its_program_has_ended` and
  `a_restore_after_the_program_has_gone_never_says_it_ran_on`.
  A connection that ends with its jar's socket and lock file gone says as
  little: the connection learned the jar's process as it was made
  (`Link::jar`), and while that runs the lease has lapsed and the tab is
  taken back (#2060). An ending jar's process goes a moment after its files,
  so it is looked at until it has gone, for a second at most
  (`link::runs_on`); one that goes later is found gone by the take-back.
  Guarded by `a_lease_that_lapses_after_its_socket_and_lock_file_went_is_a_lapse`
  and `a_jar_that_ends_with_its_files_gone_reads_jar_lost`.
  A tab says that its jar has gone only by a fact (#2061;
  `jar::shown_ended`): the process its record names doesn't run, or, for a
  record that names none, its lock file is there and free. A record that
  names no process, its jar's socket and lock file gone, has neither, and a
  logout's cleanup leaves a jar that runs on so. A restore of such a tab
  goes by the program its save names. While that, or anything it left,
  runs, the tab is left `detached` and nothing starts. With nothing of it
  left, the tab starts its program again, unless the save was written while
  a start was in flight, or names no program though one ran: nothing can
  then say what may still run, so nothing starts and the tab reads
  `jar unreachable`, as a capture's or task's does. So does a lapsed tab
  whose take-back finds no such jar, whatever it knew of its program. What
  any of them says of the jar is that it can't be found or reached
  (`LastJar`), never that it has gone. A tab that never had a jar is
  refused with no word of one in the refusal's text, though its label still
  reads `jar lost`. A program of its own whose start can't be read is its
  child still, never taken as ended (#2080). Guarded by
  `a_restored_tab_whose_record_names_no_jar_process_never_says_its_running_jar_has_gone`,
  `a_lapsed_tab_that_names_no_jar_process_never_says_its_running_jar_has_gone`,
  `a_restart_beside_a_running_program_whose_jar_cant_be_found_never_calls_that_jar_lost`,
  `a_restored_tab_with_a_fact_that_its_jar_ended_says_it_has_gone`,
  `a_restart_whose_jar_only_its_connection_named_says_that_jar_was_lost` and
  `a_program_whose_start_cant_be_read_hasnt_ended_until_its_exit_is_seen`.
<!-- SPYC-TRAP: jar-unreached-exit -->
- **A tab hears the end of a jar it can't reach from the kernel** (#1800). A
  take-back that finds a jar's process running and its socket and lock file
  gone leaves the tab `detached`, saying the jar runs. Most often that jar
  was ending, and its process went a moment later, but the tab has no
  connection to end and no file to read, so nothing looked again and it said
  so for good. So the tab that lands so watches the process
  (`jar::ExitWatch`): one thread per such tab, blocked on a pidfd or a
  kqueue's `NOTE_EXIT`, that ends with the tab. Its wake has
  `retake_lapsed_tabs` take the tab back once more, which finds the jar gone
  and says `jar lost`. The handle is taken before the process is judged by
  pid and start, so an end between the two is heard and a reused pid reads as
  the end. A kernel that won't watch it leaves `^a R` to find it. Guarded by
  `an_unreached_tab_is_looked_at_again_when_its_jars_process_ends`.

- **A replayed query goes unanswered** (R15a). Until the replayed tail has
  been handed to the pane, and half a second after, the terminal's answers
  are dropped: they'd answer what the program asked before the crash.

## A jarred tab starts off the loop

<!-- SPYC-TRAP: jar-off-the-loop -->
Starting a tab's jar, or taking a restored tab's back, waits on the jar: the
store's check of this session's first jar (a `build-info` run, for as long as
it takes: spyc never calls a slow binary broken, #1926), a new binary's first run, the 30 s a jar holds its program,
an upgrade it's parked in (up to 15 s).
None of that may freeze the loop (finding 5), so `app::pane_starts` opens the
tab at once on a stand-in pane that says it's starting, launches the real pane
on a worker, and puts it in the stand-in's place when it lands. Only that
worker makes a jar's `Spec`, which is what makes a launch wait on a jar, and
`only_a_worker_asks_for_a_tabs_jar` holds every module outside `src/pane` to
that.

- **What's typed into a starting tab is held for its program**, and goes to
  the pane that lands for that very start or to nobody
  ([Tab states](tab-states.md#what-is-so-by-choice)).
- **A tab that never started says why.** Its stand-in ends `not started`
  with the error on its screen, and `^a R` starts it again, unless the tab had
  a program whose end wasn't seen (`jar-never-twice`).
- **A tab closed or restarted while it starts takes nothing.** A landing is
  matched to its tab by id, and `^a R` gives the tab a new one, so the pane
  that lands for a tab no longer there is ended at once, its program with it.
- **A restore's `/resume` waits for the pane.** Whether the program was taken
  back is known only when the pane lands: one another spyc left gets none; one
  started afresh, or one this spyc had and took back, gets it once its banner
  settles. An `:upgrade` in place waits for that too, from when the tab's earlier
  program is known to have ended, its jar still going
  (`Watch::waits_for_its_jar`, #2763). A Claude not known yet to start again is
  named instead, with the `/resume` to type if it does. The `/resume` is in the
  memory of the spyc that is to type it, so a spyc killed first leaves a Claude in
  no conversation, which the next takes back. It reads what Claude's own record
  says, and names the `/resume` to type where that is another conversation with
  nothing in it yet (`resumes::taken_back_outside`). It doesn't type it: a line may
  wait in the prompt, or the user may have cleared it. A Claude with no record yet
  isn't named.
- **A tab whose jar ended its lease is taken back** (S2b, decision G). A spyc
  stopped past the jar's deadline finds its connection ended with the jar
  still holding the program; the tab stays `detached` on a stand-in while
  the same worker takes the jar back, and the pane starts from the jar's
  snapshot and replay, losing nothing the ring held. Only a tab whose own
  link lapsed is retaken (`Pane::lease_lapsed`): one detached because another
  spyc owns its jar has no link, so it never loops. A retake never starts the
  program afresh: a jar gone by then ends the tab `jar lost`, or
  `jar unreachable` where nothing shows it ended (#2061), and the lapsed
  pane's link is severed before it's ended, so ending it signals nothing.
- **Input goes again only if its jar surely never took it** (`jar/link/input.rs`).
  What is typed as a lease lapses goes to the pane that takes the jar back
  (#2535): an `Input` frame that never went whole, since a jar acts on whole
  frames alone, and one the jar refused. A frame that went whole and has no
  answer may have been read by the program, and no jar says how much input it
  took, so it is never sent again and the tab says how much may be missing
  (#2608). The frame goes in one write with the pings around it, so a spyc
  stopped just after sending it has asked for the answer, which it reads when
  it runs on.
- **A gap makes the program repaint** (R12c, finding 9; `jar::repaint`).
  When the pane's stream jumps past bytes the jar dropped, the reader thread
  gives the program its size a row off, holds it 100 ms from the jar's
  `Resized` frame saying the PTY took that size, then gives the pane's size
  back, as the pane has it then. Timed from spyc's send, the hold let a
  jar whose owner's frames queued behind a stall read both sizes together
  (#1497). A `Resized` from before the size went out (a replayed one)
  doesn't count, and another gap while it is awaited, which may have
  dropped it, starts the hold too. Sent back to back, the two
  sizes reached a Node program on macOS as one unchanged size, in 40 of 40
  trials, and nothing was redrawn; held, it saw the size a row off in 40 of
  40, idle, busy or printing. The hold isn't cut short when output arrives:
  bytes written before the program handled the signal reach the jar after
  the resize, and ending the hold on them sent the second size before a
  shell read the first. A take-back doesn't send the pane's unchanged size as
  it finishes, though a new tab's start does: on a loaded machine it came after
  the size a row off and undid it, so the program saw one unchanged size and
  drew nothing (#2899). An ncurses program (`htop`) started with `LINES` and
  `COLUMNS` takes its size from them before its terminal's, so it sees no
  resize and repaints for none. No tab's program is given them
  (`spyc_jar::program_env`, #1849), but one an rc started before that keeps
  them, whichever spyc takes its jar back, until `^a R` starts it again.
- **A wake made before the loop runs reaches it once it does.** `[pane] tabs`
  open before `run()` installs the loop's channel, so a wake made then reads
  `Runtime::loop_wake`, which `run()` fills, rather than doing nothing for
  good.

## A jarred program's signals go through its jar

<!-- SPYC-TRAP: jar-signals-through-the-jar -->
The pid a jar reports is its program's when the jar says so, and only the jar
knows when that stops being true: after the exit is recorded the kernel may
give it to anyone. So `PtyHost` sends every signal for a jarred program, the
shutdown's `TERM` or `HUP` and its `KILL`, a drop's `KILL` (none in a panic: below),
`^z`'s `STOP` and `CONT`, and
a task's and a `!` capture's (`:pause`, `:resume`, `^C`, `^\`, and the
`CONT` that `:fg` and `:task-to-pane` give a paused task), as a frame to its
jar, and never to the pid (finding 10, the 3.0 review's E3). Nothing in
`src/app` signals a number: it asks the host (`PtyHost::signal`,
`PtyHost::signal_foreground`). The jar delivers an interrupt to its PTY's
foreground group, as a terminal's `^C` would, and a kill to that group and its
program's: a capture's `zsh -i -c` runs its command as a job of its own, which
a byte would not interrupt in raw mode and its shell's hangup need not end.
A stop goes to the program's group and, once that has stopped, to the
foreground one. A continue goes to the two in the other order (#2789): a shell
that still runs when its job stops acts on it, and goes on to `b` in `a && b`.
The jar reads the group from the PTY it holds, and signals it only while it is
one of that terminal's session. Linux names the group in front even once it has
gone, and its number may be a stranger's by then. The group's leader is asked for
its session, or a member where the leader has gone, as in a pipeline
(`spyc_jar::groups`, which spyc's own PTYs and a held jar go by too, and which
says what small window is left). A host whose jar has gone signals nothing. The pid stays
for reading what the process is doing. A signal sent to
it directly passes every test where the pid is still the program's, and kills
a bystander the day it isn't: `pane::jar::tests::every_signal_goes_through_the_jar`
gives the jar a bystander's pid to report, and
`app::harness_tests::jar_signals` does the same for each task and capture
key, beside a guard that lists the only places spyc signals a process by its
number.

## A snapshot is stored at the jar's offset

<!-- SPYC-TRAP: jar-snapshot-offset -->
A pane counts the bytes it parses; its jar numbers the bytes it logged. The two
part at a gap, where the jar dropped bytes the pane never saw, and at the one
`CAN` the pane is handed after a gap, which ends whatever escape sequence the
gap cut and which the jar never sent. A snapshot stored at the pane's count
after a gap sits below the jar's offset by the gap's size less one (the
`CAN`), and the next replay from it applies bytes the snapshot already holds:
an inline agent's output twice in the scrollback (finding 8). `pane::jar::offsets` maps each
count to the jar's offset of the last byte it reflects.
