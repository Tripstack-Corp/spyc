# Architecture: Panes

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): a hosted program's PTY and engine.

## Repaint strategy: event-driven, dirty-frame

- Inbound, the pane honours a child's own DEC 2026: while its update is
  open the engine presents the last frame it finished and the parser
  worker publishes nothing, so a redraw that erases a line before
  rewriting it (brew's download list) never paints half-done. An update
  left open past a second is ended, Ghostty's own bound. Detail in the
  `pane::engine_ghostty` module doc.

## Process & TTY ownership

- **A tab's close and its program's end are two events (#2311).** The
  reader's EOF is the close. On macOS it comes during the session leader's
  exit, before that exit can be waited for, and a program that lets go of its
  terminal ends whenever it does, so the look the loop takes at the close can
  find no status, and the tab says `may still run`. `src/pane/end_wake.rs` then
  waits for the program's end on a thread of its own, reaping nothing
  (`waitid` with `WNOWAIT`, through spyc-jar's `child_end`, which takes no
  stop for an end), and wakes the loop. The pane takes the status at
  each drain until it has it, and `mark_exited` gives it to the tab's mark. A
  jarred tab's exit comes from its jar instead.
- **A closed terminal isn't an ended program (#1936).** A host with no jar
  whose terminal has closed still ends its program, as a jar would: a hangup
  to its group, two seconds to end, then a kill. A tab's close leaves that to
  the host's drop, which hands the program to a thread (`reap::end_beside`),
  and a quit, whose threads die with it, waits for it itself on the quit's own
  grace (`pty_host/ending.rs`). A host's program keeps its pid until the host
  takes its exit, so each looks for the exit first and signals only a program
  still running (`outlived_its_terminal`): once it is taken, the pid may be
  another process's. On macOS, once anything in the program's session has
  opened `/dev/tty` (bash does as it starts), a program that lets go of its
  terminal doesn't close it: the reader's EOF comes only as the session's
  leader ends. Such a tab reads as running, and its close ends it as any
  other's.
  The same look has `^a x`, `Space x` and `:q` ask before they end a program
  whose terminal has closed (`app/unseen_ends.rs`), and a plain spyc's
  `^d`, `:upgrade` anywhere, `:detach project` and `spyc/release` refuse for
  its tab (`app/detach/unjarred.rs`).
- **A handover waits for what is starting (#2414).** `^d`, `:upgrade`,
  `spyc/release` and `spyc/upgrade` wait for a tab, capture or task whose jar
  is still starting, the loop running on, then go on as if just asked
  (in spyc's own jar `:upgrade` waits only for one still being taken back)
  (`app/detach/start_wait.rs`), so every check is made as things then stand.
  Nothing is saved or let go before that. The clock ends the wait and decides
  nothing else: spyc stays. It goes on only for a user who did nothing
  meanwhile (`app/detach/at_work.rs`): handed over half-way through a message,
  its first half was lost and the rest, its Enter with it, ran in the shell
  spyc left. `spyc/detach` waits for nothing. It and `spyc/upgrade` are refused
  while the user's own `^d` or `:upgrade` waits or has just begun
  (`App::leaves_already`): a key here would call off both, and whoever asked
  had been told yes. A `/resume` still to be typed refuses at once. So a key, paste or click taken since keeps spyc, and one read and
  not yet taken holds the `^d` back a pass. An editor open above the pane or in
  column `b` refuses at once, waited for or not. `:detach project` refuses for one, as it says.
- **A close is waited for before spyc goes (#2468, #2492).** A closed tab's
  program, and a killed capture's, is ended on a thread, and a thread dies with
  its process: spyc quitting, or handing over (`^d`, `:upgrade`), inside a
  close's grace would never send the kill, and the program would run on with no
  tab. `pane::closes` counts the closes under way, and `App::see_closes_out`
  waits for them once every open tab is ended or let go. That wait has no clock
  of its own: it ends with the closes, and each of their waits has its own
  limit. The start of a tab or capture closed while it started is waited for in
  the loop, as an open tab's is (`App::closed_start`): past it, with the
  terminal given back, `^c` would stop nothing. A handover still ends what such
  a start began should one be left (`App::end_closed_starts`). A program whose end wasn't seen,
  because its jar doesn't answer, is named on the terminal and in the event
  log; the kill waits in the jar's socket for it to run again, unless that
  socket was full: then the program runs on.
- **Child input never waits for the child on the UI thread.** `PtyHost`
  queues keys, wheel commands and complete pastes to its private input worker.
  Ordinary input is bounded to 8 MiB including the batch being written. Past 512
  waiting batches, keys, pastes and mouse reports are put together as they are
  queued, so a paste that comes as keys isn't cut by their number (#2645). `Esc`,
  Enter and the interrupt keys keep a write of their own, and 131,072 batches are
  the most that wait. A single larger paste is rejected with a size-limit
  error; queue pressure has a separate error, and what it refuses is refused
  whole. A key that finds the queue full stops the typing: nothing typed or pasted
  after it is taken, though there is room again, until `^c`, so the program never
  reads a text with a hole in it (`Pane::send_key`). File piping (`^a P`)
  above that limit asks for explicit confirmation of the payload size. A
  confirmed large pipe requires an empty queue and moves its existing allocation
  to the worker as one exclusive batch, preserving its bracketed-paste envelope.
  No other input is accepted until that batch finishes. A jarred tab's writer
  sends input to the jar as frames of at most 1 MiB, and waits while its
  connection holds more than 8 MiB unwritten, so the bound covers the link to
  the jar. The jar answers each frame before the next goes, and what is queued
  meanwhile goes together in that next frame, up to 64 KiB, so typing doesn't
  fall behind a jar that answers slowly (#2349); a query's reply, a confirmed
  pipe, and `Esc`, Enter and the interrupt keys, which a program reads
  differently beside others, go on their own. Input the jar refuses is flashed
  in the same words. Acceptance means queued, not consumed by the child; prompt
  tracking and attention settlement commit only after acceptance. A rejected batch sends no prefix. The worker preserves
  FIFO order and owns both the OS writer and its destructor (which may write
  EOF). Host close never joins it. Process-group teardown normally releases the
  blocked write, but a background job in another group can retain the slave and
  leave the detached writer blocked until that job closes it.
- `!` captured commands also use a slave PTY now (since v1.12.0),
  so programs that open `/dev/tty` for prompts (sudo, ssh, gpg)
  flow through the master into the pager instead of bleeding onto
  spyc's screen. Typed keys are forwarded to the child via the
  master writer while the capture is live.
- **Background tasks** (since v1.20.0) reuse the captured-shell
  plumbing exactly: `^Z` from a streaming `!` pager moves the
  `(child, writer, output_rx, buffer)` tuple from `App.pending_capture`
  into a `BackgroundTasks` collection on `App`. The reader thread
  spawned by `spawn_capture` is unchanged — it keeps draining into
  the per-task buffer regardless of whether the pager is attached.
  No new threads. `:fg` reverses the move; the task viewer (`gB` /
  `[t]t`) reads the buffer non-destructively for live peek. Buffer
  is head-truncated at 1 MB (the tail of a `cargo build` is what
  the user wants).

<!-- SPYC-TRAP: ghostty-terminal-send -->
`GhosttyEngine` carries a raw `GhosttyTerminal` from `spyc-vt-sys`, which the C
API makes neither `Send` nor `Sync`. `unsafe impl Send` is what lets `Pane`
keep its shape: the engine lives in an `Arc<Mutex<PaneEngine>>`, the parser
worker thread writes bytes into it, and the main thread locks it to read.

**Why this is sound, and what would break it.** The library never asks for
thread *affinity* — it asks for *serialization*, repeatedly and in writing:
`ghostty_terminal_compression_step` is documented as "not thread-safe with
other operations on the same terminal. The caller must serialize it with
writes, rendering, searches, and other terminal access." Serialized access from
several threads is exactly `Send` without `Sync`, and the mutex is what
provides it. The terminal is never shared unlocked and never reached from two
threads at once.

The render state is apart from the terminal. `ghostty_render_state_begin_update`
reads the terminal, and the calls after it read only the render state's own
memory, so a draw (`Pane::with_frame`) lets the engine go after the first and
reads the rest while the worker parses. The render state has a mutex of its own,
taken after the engine's and never by the worker's parsing. The marks of what
changed are the terminal's and each update clears them, so a terminal has one
render state: a second would each miss what the other took. An engine given
another terminal, from a jar's snapshot, gets a new one.

It would stop being sound if the library grew thread-local state, or if any
code path reached the terminal outside the mutex. The second is the one to
watch, because it is an ordinary-looking mistake: every read goes through
`Pane::with_frame`, `with_screen` or `with_screen_mut`, and a new accessor that
captures the raw handle instead would compile.

**Why not an actor.** The alternative was to confine the terminal to the worker
thread and hand the renderer a copy. It was rejected on measurement, not taste.
The render path reads through `ghostty_render_state_*`, whose two-phase
`begin_update` / `end_update` split exists (in its own documentation) for
"callers that synchronize access to the terminal state (e.g. with a lock shared
with an IO thread)": only `begin_update` touches the terminal, so the lock
window is one call rather than a whole frame walk. With the window that small
an actor buys nothing measurable and costs a message protocol and a copy — and
it would not even remove the `unsafe`, because the main thread still calls
`begin_update` on the terminal, so the handle still crosses threads either way.

<!-- SPYC-TRAP: pty-open-cloexec -->
A PTY spyc opens for a program of its own (an overlay's) is close-on-exec from its open: `pty_host::native::open` opens
the master with `O_CLOEXEC` (macOS's `posix_openpt` passes it to its
`open("/dev/ptmx")`) and the slave by name with `O_CLOEXEC`. spyc starts
processes from many threads; a PTY marked close-on-exec only after it was
opened, as portable-pty's `openpty` does, can be inherited by a process
another thread starts in between, which then holds the slave open, so the
program's output doesn't end until that process does (#1844). portable-pty
can't start a program on a pair it didn't open, so `native::spawn` does what
its `spawn_command` did, in one `unsafe` `pre_exec` of async-signal-safe
calls: a session of its own with the PTY as its controlling terminal, six
signals back at their defaults, an empty mask, and every descriptor above 2
marked close-on-exec. They are marked and not closed because std's own pipe is
one of them: a failed `exec` sends its reason through it, and with the pipe
closed the start reads as a success whose program died (#1889).
`pty_host::stray_tests` starts PTYs beside a thread starting processes. With no
`SHELL` in spyc's environment, a start reads the user's shell from the password
database through `uzers` (`getpwuid_r`), never through portable-pty's
`CommandBuilder`: that calls `getpwuid`, whose one buffer all threads share, and
on musl two starts at once crashed spyc (#1325).

<!-- SPYC-TRAP: pane-shell-rc-double-source -->
An interactive pane spawns as `$SHELL -i -c 'exec <command>'`
(`shell::pane_invocation`): `-i` so the wrapper loads the user's rc-file PATH
and aliases before resolving the command, `exec` so no job-control wrapper
survives to fight `^z` (see "Pane I/O" in AGENTS.md). When `<command>` is
*itself* a shell that sources an interactive startup file, `-i` is dropped and
only the target does an interactive rc pass.

Load-bearing because `exec` **preserves the pid** while resetting every shell
variable. Two rc passes therefore run under one pid with a fresh variable
space each time, which silently breaks any rc machinery that keys temp state
on pid plus a per-process counter. p10k's gitstatus is the live casualty: its
lock/fifo prefix is `$sysparams[pid].$EPOCHSECONDS.$((++_GITSTATUS_START_COUNTER))`,
so both passes compute the *same* path; the first pass's orphaned daemon then
hits its stale-client watchdog (`flock && sleep 5 && [[ -e lock ]]`), deletes
what is now the *second* instance's live lock, and the second client's
success-path `zf_rm` fails — surfacing as "gitstatus failed to initialize"
in a pane that works fine outside spyc. Restoring `-i` for a shell command
reintroduces it. The symptom is always third-party (spyc logs nothing), so
"pane-only rc weirdness + pid-keyed temp files" is the signature.

`exec` goes after the assignments a command opens with (`FOO=1 exec claude`),
and never before one: the shell would look for a program named `FOO=1` and the
tab would end at once with 127. It goes only before one program with its
arguments and redirections (`assignments::is_one_program`). In `exec a && b` the
shell is gone before `b` (#2843), and `exec` can't run a command of the shell's
own: macOS's `/usr/bin/cd` changes no directory but its own. Any other line runs
as it was typed, under the same `-i`, and so does one that can't be told: an open
quote, or a `case`, a comment or a here-document in `$(…)`. A missing `exec`
costs what the list below says. A wrong one costs a command that never runs.
A tab of such a line differs:

- *Its process.* The shell stays as the parent of what it runs. zsh alone starts
  the last command of a line in its own place, so in `cd api && claude` that has
  the tab's pid, `^z` and exit code, as with `exec`. bash stays for every line in
  a tab, since `launch_env::prepare` puts commands before it.
- *A shell that comes last*, `cd api && zsh`, would be a second rc pass under
  zsh's pid, so a line that names such a shell gets a last command after it that
  hands on the exit code (`shell::never_in_place`). A line that says `exec zsh`
  itself still has both passes under one pid.
- *`^z`*, where the shell stays: it has job control, and what it runs is a group
  of its own. If it sees that group stop, it takes the terminal back and goes on
  to what comes next, or ends. So both have to stop, the shell first.
- *`^c`* goes to what runs. zsh then gives up the line. bash goes on to `b` in
  `a; b`, and not in `a && b`. `dash` ends with `a`, as bash 5 does by the
  name `sh`. bash 3.2, macOS's `sh`, would go on, and is given a `DEBUG` trap that ends
  the line after an exit code of 130. So a program that ends with 130 by itself ends
  such a line there too.
- *The end of the tab.* An interactive shell ignores `SIGTERM`, and one that saw
  `a` end would start `b`. `sh` and `dash`, which get no `-i`, are given `set -m` and
  a trap for `SIGTERM` before such a line (`shell::JOB_CONTROL`), so they do as the
  others. It isn't `-m` at their start, which bash 3.2, macOS's `sh`, forgets before
  it runs the line. Without job control the `SIGTERM` ended the shell at once, and the hangup
  of its terminal cut `a` short or left it running. So where another group is in front, spyc sends a stop
  and then a `SIGTERM`, which the jar passes on to that group while the shell is
  stopped (`pty_host::Asks`, `spyc_jar`'s `life::deliver`): `a` can clean up. A
  stopped shell doesn't end, so the whole grace runs out and the kill ends both.
  A `^c` that leaves the wait for another host sends that kill at once, and a jar
  whose owner goes before it sends it ends both itself, with two seconds for `a`.
  The stop and the `SIGTERM` go to the jar in one write, since a stop alone is
  `^z`'s to it, and it answers an upgrade busy until such a shell has ended.
  A jar from before 3.1 passes nothing on, and there `a` is only killed. A job in
  the background isn't reached and runs on.
- *The exit code*, where the shell stays: a program a signal ended reads as
  128 and the signal's number, 143 for `SIGTERM`, not as the signal.
- *Its name* is the line's first word, `cd` or `make`, or the first setting
  without its value, `FOO=…`. What spyc knows of a tab by its command it knows by
  that word: `cd api && claude` is no agent's tab, and `cd api && zsh` no shell's,
  whose `^z` would be forwarded.

On another host a line runs by `/bin/sh -c`, which has no job control: what it runs
is in the shell's own group, one `SIGTERM` ends them all, and `b` never starts. A
line that turns job control on (`set -m; a; b`) ends there as one does here.

A wrapper with no job control (`set +m`) is no better. It shares a group with
what it runs, so one `SIGSTOP` stops both, but when both are woken it is told of
the stop, takes it for an end and goes on to `b`, or ends and takes `a` with it.
A `SIGTERM` ends `a` and has it start `b` in a tab that is closing. Without `-i`
it would have none of the user's aliases, functions or rc-file `PATH`.

An alias or a function that is the whole line isn't found, since `exec` looks for
a program: the tab says so and ends with 127. spyc can't tell one from a program
that only the rc file's `PATH` has.

## Grapheme clustering (DEC mode 2027)

Pane terminals run mode 2027 **on**, which is not libghostty's default, so a
cluster costs the columns `ui::display_width` budgets for it rather than one wide
cell per codepoint.

The choice is forced. spyc is both a terminal emulator and a client of the host,
so the engine's model has to match the host's — but ratatui is the only writer to
the host, and its `Buffer` stores one grapheme per cell and skips continuations
using `unicode-width` on that grapheme, the same rules `display_width` applies to
the chrome. Emitting a four-column flag through that path would mean
hand-splitting clusters in the render pass, so the alternative (summing
`ghostty_unicode_codepoint_width` to match the engine) could only move the
disagreement to the ratatui boundary. The engine was the one component modelling
the mode disabled ([#484](https://github.com/Tripstack-Corp/spyc/issues/484)).

The cost is real: that commitment was previously exercised only by the chrome,
whose sole cluster is the status-bar chilli, and now covers pane content, where
agents print emoji constantly. A host that does not cluster now disagrees over
far more cells. Accepted because the alternative is unavailable, not because the
risk is imaginary.

Set via `OPT_MODE_DEFAULT`, not `OPT_MODE`: it sets the current value *and* the
one RIS restores, so a child running `reset` keeps clustering.

A child that asks with `CSI ? 2027 $ p` is told the mode is set (see "Answering
the child's queries" below), though the common producers emit and assume rather
than ask, which is what made the bug visible. It is a capability beyond the
seam's contract (vt100, the engine before 2.2, laid the flag out as two narrow
cells, the ZWJ family across six columns and the VS16 heart in one), so its test
is scoped to the ghostty engine rather than the `E: Engine` conformance suite.

## Answering the child's queries

The pane answers a child's terminal queries, but only with answers that are true
of spyc's pane ([#486](https://github.com/Tripstack-Corp/spyc/issues/486)).
libghostty-vt answers once a `write_pty` callback is installed. spyc installs
one in `pane::engine_ghostty::replies` and passes what the engine produces
through an allowlist:

| Answered | Why it's true |
|---|---|
| DECRQM mode reports | the engine's own modes, so 2026 and 2027 report what spyc does |
| DSR operating status, cursor position | engine state |
| DA1 `?62;22c`, DA2 `>1;10;0c` | Ghostty's own answers less clipboard access (52) |
| XTVERSION `spyc <version>` | not `ghostty` or `kitty`, the names children key image support on |
| DECRQSS | engine state |
| kitty keyboard flags `CSI ? flags u` | spyc encodes keys by them for the program that pushed them (below) |
| program status support (`OSC 7501 ; ?`) | spyc keeps the reports it names (below) |

Left unanswered: XTGETTCAP (answered from Ghostty's terminfo, which advertises OSC 52 clipboard
spyc lacks), colour reports (Ghostty's palette, not the host's), size reports
(the engine's cell pixel size is a placeholder), the title report (an injection
path), and DA3, which Ghostty doesn't answer either. Kitty graphics and the
glyph protocol are switched off in the engine, so it doesn't answer their queries
at all. Left on, the engine replies `OK` to a graphics query, and image tools
then send pictures spyc never draws.

An allowlist rather than a denylist, so an answer a pin bump teaches the engine
stays unsent until someone judges it.

<!-- SPYC-TRAP: cursor-report-no-key -->
A cursor in column 3 or 5 of the first line is reported with a zero ahead of the
line's number, `ESC [ 01 ; 5 R`. busybox's `ash`, Alpine's shell, asks where the
cursor is at each prompt, and its prompts `$` and `~ $` put it in those columns. It
read the plain report, `ESC [ 1 ; 5 R`, as the start of a key: what came within 50 ms
behind it, up to ten characters, was dropped, and what was left of the line ran. The
number is the same with its zero. Every other place is reported as asked, since some
programs look for the plain form: Ink takes `ESC [ 01 ; 5 R` for typed text.

The callback fires inside `ghostty_terminal_vt_write`, on the parser worker,
with the engine lock held, so it only buffers (64 KiB at most). The worker takes
the buffer, releases the lock, and queues it on the pty's input writer as a
second producer beside the keyboard. That queue never blocks and shares input's
8 MiB limit, so a child that never reads its input can't stall the worker.
Replies go out even while a synchronized update holds the output: a child may
wait on one before it closes the update.

## A program's modes are read without the engine's lock

The parser worker holds the engine's lock for as long as it parses, and a wake
looks at every tab of every project, so one busy tab would hold up the loop.
What a program asked of its terminal (its kitty keyboard flags, application
cursor keys, bracketed paste, the alternate screen, mouse reports) and whether
it has a report to take are therefore also kept in one atomic word,
`pane::modes`, that a key, a paste, a click and a wake read instead. The engine
publishes that word itself, as the last step of each change and so with its
lock still held. A frame takes the lock to read the screen, so a key typed at
output the user has seen is encoded by the modes set before that output. One
word, not one atomic a mode, so no reader sees half of a change.

## Keys for a program that asks for the kitty keyboard protocol

<!-- SPYC-TRAP: kitty-keys-follow-the-owner -->
A program that pushes kitty keyboard flags (`CSI > flags u`) gets its keys
encoded by them ([#1176](https://github.com/Tripstack-Corp/spyc/issues/1176)):
`Pane::send_key` hands the key to libghostty-vt's own encoder
(`pane::engine_ghostty::keys`), which reads the flags and every key mode from
the terminal. Everyone else gets `pane::input::encode_key`, the legacy encoder,
unchanged. spyc hears keys as crossterm events, a character plus modifiers, so
the mapping names the physical key only where the character does on a US
layout, and leaves a shifted symbol as its own codepoint rather than guess its
base key on a layout spyc can't see.

Flags outlive a program that crashes or is stopped without popping them, and
a shell handed kitty-encoded keys can't read its own Enter: the classic stuck
protocol. So the flags belong to the process group in the foreground when
they appear (noted at the drain after the push), and only that group gets
kitty keys. While another group has the terminal (a `^z`'d editor, its shell
back in front) keys go the legacy way and the flags stay for the owner's
return; once no process is left in the owner's group, the flags are popped.
`pane::kitty_route` is that decision, pure and tested.

A tab taken back from its jar learns the owner from the jar's description,
asked on a thread of its own so a jar parked in an upgrade never holds the
tab's return. Until the answer lands, `pane::send` holds what the program is
sent, keys, pastes and mouse reports in the order they came, and the loop goes
on drawing; the asking thread wakes the loop when it is done, and the pane
then sends what it held, each key encoded by the owner named. No answer within
the jar's describe bound falls back to the group in front, and the event log
says so. Input is held only while the flags are on or the replay runs: once
the pane has replayed to where the jar was, flags that were off there, or are
off now, drop the question and the wait. A paste waits for that replay
whatever the flags say, and what is sent after it waits behind it: only then
does the pane know whether the program asked for pastes to be marked, and a
shell sent a paste without its marks runs its lines (#2607). The jar may no
longer hold where the program asked, so the pane starts from what the one it
replaces knew. A confirmed file-pipe waits in the
same queue, and a tab taken back again hands what it held, through its
stand-in, to the next pane.

A shell that has never asked for marks may be about to: one still reading its
startup file hasn't yet, and the terminal keeps what it is sent, so lines pasted
then ran one by one (#2635). `pane::held_paste` holds a paste with a line end in
it from a program that runs what it reads (a shell with no command of its own,
`ssh`, an agent), and all that is sent after it, until the program asks for
marks. A program's silence never says that it won't ask, so nothing is concluded
from a wait: the lines stay until the user sends or drops them. That is no
question, which would take a key meant for the shell as its answer: the divider
says what waits, and only spyc's own prefix (`^a >`, `^a Del`) or a click on it
settles it (`app::held_lines`). Lines that wait go in only while the marks are
on, and only once the tab's own shell has asked more often than lines were typed
ahead at it: a shell asks once for each line it reads, and turns the marks off
again for the command that line runs, which would get the lines.

A shell that has asked before is sent a new paste by its mode of the moment, on
or off, since it turns marks off for a program it runs. An editor's asking says
nothing of the shell it was run from, though, and macOS's bash never asks. So
`pane::who_asked` keeps the process groups seen in front, each above the one
that ran it, and puts an asking down to the one in front as the output that asks
was read. The marks are on for that group alone: a lost `ssh` or a killed editor
leaves them on for a shell that would run marked lines too. A group that runs
under one that asked is let in with it; once a group is back in front, what was
above it is forgotten, its asking too, and so is a group that has gone. The
group is read as output comes, never on a timer. In a tab on another host the
group goes by its number there and is never looked up here, so one that is no
longer in front counts as gone, its asking with it. A shell's line typed before it
ever asked counts against its asking, so that a job behind a bash that never
asks doesn't answer for it. An asking seen only once it is over counts only in
the tab of a shell that asks at each prompt (a zsh or fish that the tab names),
since the program that asked may be over before its output is read, and its
shell or the next of its line in front. There it lets in what its group runs, or
a group first seen that way, but not a group seen before, until something is
sent to that group with the marks on: a wrong hold costs a chord, a wrong send
runs commands.

On macOS one shell is known by what it is: the system's own bash, which `/bin/sh`
runs as well, never asks. So marks that are on aren't its, and a zsh that ran it, or
gave way to it by `exec`, doesn't speak for it. As lines are pasted, `pane::silent_shell`
reads which file the leader of the group in front runs, and holds them if that is
`/bin/bash`, given no script or command. It asks the system which group that is, by the
tab's own program, as a jar names another only once something is printed or sent: a bash that
starts, or a `cat` run from it, is in front unsaid, and the group last named may have gone. A leader that never started a program is a copy
that the bash made to run a part of a line, such as `(read x)`, and reads its paste. A
program in its `$(…)` or its startup files is in the bash's own group. While marks that
were asked for there are on, the rest of the rules decide, as they do where nothing can be
read. With none on, or those of a group that has gone, the lines are held, as the program may help to
make the prompt (`PS1='$(git …)'`) and the bash reads next. Lines that wait are looked at
again only when another group is in front or marks are asked for. A jar on another host
says neither the file nor the group's members, so nothing is concluded there.

A paste can also wait for the jar's replay, and another program is in front by
the time it goes. So it keeps who it was pasted at, by process group and the
start of its leader, and goes without marks only to that one, if it is still in
front and would get a new paste at once. In every other case its lines wait as a
shell's do, also when nobody can say who was in front: the first program named
after it may be newer. Until the jar has named one, that is whoever was in front
as the pane before let go. Lines pasted at a shell wait while something it ran is
in front, marks or not.

What the pane knows of that, and that the user let the pastes in, is handed on
with the held input when its tab is taken back; another spyc that takes the jar
knows what the jar's snapshot and replay show and who is in front. Any other
program (`cat`, or one `pane::runs_input` doesn't know) gets its paste at once.
A tab made of a task holds nothing either.

A line longer than a terminal takes while its program reads by the line (1024
bytes on macOS, 4096 on Linux) would be cut, its Enter lost: so a long paste at a
shell still in its startup files waits too, till the shell has its terminal raw
(`pane::long_line`). The terminal is asked as output comes and as something is
sent, never for a frame and never on a timer.

A tab that is starting holds what is typed in that queue too, as events and
not bytes: the program's modes, which decide the bytes, are known only once it
runs, and a tab lands before its program has set any. So the landed pane keeps
it, each event behind what came before it, until the program asks for kitty
keys, marked pastes or application cursor keys: a paste of lines waits for the
marks, and a key only the kitty flags can tell apart (Shift+Enter) for those.
Sent sooner, it would meet a terminal the program hasn't set up, which turns an
Enter into a newline. Many programs never ask, so the wait ends by itself, after
1 s, or 10 s for an agent, such a paste and such a key; what is held then goes
by the modes in force, as if typed at that moment (`pane::early`). Not lines
pasted at a program that runs what it reads: those wait on, as above, and wake
the loop no more. A full input queue is tried again after 20 ms, then ever less
often, down to every 5 s.

Key repeats and releases (flag 2) take three steps. spyc pushes
disambiguation on the host terminal, and the loop-bottom reconcile
`settle_key_event_types` adds repeats and releases to that entry
(`CSI = 3 ; 1 u`) only while the active tab or an open top overlay holds a
program that pushed flag 2, whatever has focus, or while spyc asks whether to
connect an agent and while the answer's key is held, so the host sends spyc
no releases otherwise. A release reaching the
loop skips `handle_key` and the redraw: `handle_key_release` sends it where its
press would have gone (the pane in front, never spyc's own prefix, `^z`, a
stopped tab or the last key of a chord that focused the pane) as its own
`PaneInput::KeyRelease`, which nothing that reads typed keys mistakes for one.
`Pane::send_key` drops a release that isn't kitty-encoded: legacy keys have no
release, and sending one would type the key again.

<!-- SPYC-TRAP: pty-input-never-waits -->
## Child input must not wait on the UI thread

A child that stops reading can fill its PTY. Blocking writes or a writer
whose destructor sends EOF must belong to the private `pty-input` worker,
including for captured commands. The UI enqueues complete batches with
`try_send`, never waits for capacity and never joins the writer on tab close.
A confirmed large file pipe changes only admission of that one allocation;
it cannot change the execution thread. A real raw-mode non-reading child
regression reaches the pane executor and `PtyHost::write_all`, with an owned-child
watchdog so a regression fails within a deadline. Rejected input must flash its
cause, preserve attention and leave prompt replay unchanged.
