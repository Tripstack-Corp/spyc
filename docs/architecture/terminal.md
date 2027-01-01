# Architecture: Terminal

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): spyc's own terminal and input.

## Repaint strategy: event-driven, dirty-frame

- A frame is drawn when a step of the loop marks it, and a step marks it when
  something drawn may have changed. An input marks it unless a program took
  it (`run/input.rs`): the program's echo marks the frame that shows it, so a
  typed key costs one frame. A key that also ends a flash, a selection, a
  prompt or a chord, or that answers an agent (Enter, `Esc`, `^C`), marks its
  own as well. An arrow the wheel's throttle drops, a change of the window's
  focus and an agent's reads over MCP (`McpCommand::only_reads`) mark none.
  What a new kind of input or read changes on the screen must be in those
  checks: a frame too many costs time, one too few leaves the screen stale.
  Output in a tab behind the one in view marks a frame as its `+` comes up or
  as the program reports on itself; its dot marks its own.
- Per-frame: colour-depth downgrade. The theme is 24-bit `Color::Rgb`;
  terminals that can't parse `\x1b[38;2…m` (old GNU screen) drop all
  colour. `ui::color_depth::downgrade_buffer` rewrites the finished
  frame buffer's RGB cells to nearest-256 when the resolved
  `ColorDepth` isn't `TrueColor`. Resolution is CLI `--color` >
  `[layout] color_depth` > auto, where auto forces 256 inside GNU
  screen (`$STY` set, not tmux — screen inherits a `$COLORTERM`
  truecolor claim it can't honour) else keys off `$COLORTERM`, and with
  no claim there takes the terminal's own answer (below, #2185). On the
  buffer, not the theme, so it catches syntect / diffs / ANSI
  passthrough too; a no-op at `TrueColor`.
- Per-frame: emoji width pinning. When a VS16 emoji's cell (`🌶️`,
  `❤️`) changes, ratatui's diff also rewrites the column it covers,
  and the crossterm backend sends that write with no cursor move. A
  terminal that draws the emoji two wide (Ghostty) is already past
  that column, so the rest of the run lands one column right and its
  last glyph survives the next frame's clear. That was a stray `)`
  after the `gV` version flash replaced the `g-` chord hint.
  `ui::emoji_diff::pin_emoji_widths` marks each such cell
  `ForcedWidth`, so the diff skips the covered column as it does for
  CJK, and the next write starts with a cursor move. It runs on the
  buffer because the emoji arrives from flashes, file names and agent
  output alike. Its tests replay ratatui's real diff and backend bytes
  through libghostty-vt and compare the screen to the buffer.

## A terminal that stops reading

<!-- SPYC-TRAP: terminal-writes-through-term-out -->
spyc's loop never writes to its terminal itself (#2188). Every write while the
TUI is up, each frame, mode, title, OSC 9 and OSC 52, goes through
`src/term_out.rs`: a `flush` hands the bytes to one writer thread and returns.
A terminal that stops reading (an SSH client stopped, a laptop asleep, or
spyc's own jar holding back while its client is a window behind) holds the
writer alone, and the loop goes on answering every agent's MCP call. While the
writer has bytes the loop draws no frame; the writer wakes it once the terminal
has taken them all, and it draws the screen as it is then. Frames coalesce and
none is dropped or reordered, so ratatui's last frame stays what the terminal
was sent. A frame is handed over in one flush, from the synchronized update's
begin to its end: `term_out::frame` holds the flushes ratatui makes on the way.
A write straight to standard output from the loop waits on such a
terminal again, and can land between a frame's bytes: code that must write the
terminal itself (the probe at a start, a foreground program) first waits for the
writer (`term_out::drain`). The way out waits for it too, never without end.

**A terminal that attaches and doesn't read is looked at later (#2212).**
`drain` has no limit, so nothing on an attach's way calls it
(`src/app/proc/attached.rs`). While the writer still has bytes, the new
terminal isn't set up: spyc goes on as with none attached, with what it knew of
the last one, and the writer wakes it. Once the writer has none, the modes and the
questions go through it, and the wait for answers is the probe's `BACKSTOP`. That
wait running out says "not looked at yet", never "this terminal has no images"
(`terminal::Look::Unanswered`): spyc draws with what every terminal has, and
asks again once the terminal is seen to read. Two things show that: the writer
has written questions that it still held as the wait ran out, or one of the
strings the terminal answers with came late to the input reader. The
questions, set-up and a frame can all fit in the buffers on the way, so a
write that returned shows nothing. crossterm keeps a late CSI
answer to itself, so a terminal that answers no question with a string is
looked at again only at its next attach. A repeat may hold the loop for the wait
too, so there are two at most for an attach.

A repeat asks for a status report (`CSI 5 n`) first. A terminal answers in
order, so a DA1 reply before that report's is the earlier probe's, and ends
nothing; without it the probe would stop there, and the answers to its own
questions would reach the input reader. The keyboard flag may be on by
then, so `terminal::typed_early` reads a key's `CSI u` form too.

`^d` in spyc's own jar writes the terminal's reset and waits for the writer, for
the probe's wait at most: past it the client is ended all the same, and puts its
terminal back itself. A terminal whose look is put off is sent no reset, which
would take the shell's own keyboard flags and title.

A quit, and a handover by `^d` or `:upgrade`, waits as long
(`terminal::restore_screen`, #2860). A terminal that hasn't read by then is put back as
one its session was taken from is (`terminal::taken::put_back`): what it holds is
dropped, the restore string waits there for it to read again, and what spyc still
has to say goes to the run's log, as a print would wait for the terminal too. The
tabs end or are handed on without it. macOS keeps the ended process until the
terminal has read that string. An `:upgrade` in place is refused at such a terminal,
before anything is saved or let go (`App::terminal_unread`): the new image writes to
the same terminal before its loop runs, and would answer no agent until it reads.
One that stops between that look and the loop's end is put back in the same way,
and the new image starts on it.

<!-- SPYC-TRAP: restore-write-never-waits -->
The SIGTERM/SIGHUP teardown (`src/terminal/signal_end.rs`) writes its restore
through a descriptor of its own on the terminal, opened non-blocking
(`RESTORE_OUT`), never standard output. Written to standard output, the handler
waited in the write with the process's end pending, so a takeover's SIGTERM
never ended a `spyc attach` whose SSH client had stalled (#2189). The
descriptor is opened again by the terminal's path rather than flagged in place:
standard output's description is the login shell's too, and a shell handed a
non-blocking terminal fails its reads.

A write that never waits may be refused, or cut short, and tried once it left
the shell with the mouse, the other screen and raw mode. Linux refuses it while
another write to the terminal is under way, room or none, so a signal that came
as the writer thread sent a frame lost the whole restore. So the handler goes on:

- It takes the terminal's last word (`spyc_jar::last_word`). The writer says that
  it begins, then looks whether it is over; the handler says that it is over, then
  looks whether the writer has begun. One of the two sees the other, so nothing
  the writer sends comes after the restore. `spyc attach`'s output relay writes
  through the same, and what sets raw mode does as it does: spyc continued after a
  stop sets it again, while its signal may be another thread's.
- It waits for what was begun, a millisecond at a time, and after about a fifth of
  a second has it end at the next 4 KiB: an image over a slow link would take the
  whole second. The restore begins with a string's end (`ESC \`), for a title or
  an image cut there.
- It writes on from where the last write ended until the terminal has it all.

An `alarm` ends spyc after a second, the terminal's settings put back whatever its
screen took: a clock bounds the wait and never says that the terminal was given
back. The writer and the relay keep both signals off their threads, since the
handler would wait there for the thread it stopped.

## No live cursor reads (the SSH rule)

<!-- SPYC-TRAP: cursor-read-ssh -->
Nothing on a live, post-startup code path may read the cursor position
(`ESC[6n` / `get_cursor_position()`). The reply can exceed crossterm's
~2 s timeout over SSH, *and* the unparked input-reader thread races to
read the same bytes off stdin — either way the read fails and tears the
whole session down. This bit us through ratatui 0.30's `Terminal::clear()`
(closing a pager / any `needs_full_repaint` over SSH crashed the session,
#444); `force_full_repaint` (`src/terminal.rs`) is the cursor-read-free
replacement — `Terminal::resize()` to the current size has the same
clear-and-full-repaint effect but takes the no-cursor-read branch. Any
detection that *does* need a probe (the graphics-protocol query feeding
`terminal::ask_at_start`) runs **at startup, before the input reader spawns,
and on each attach (again, for a terminal that hadn't answered in time), with
the reader parked**, so nothing races it. Fixed 1.58.8.

<!-- SPYC-TRAP: probe-reader-ends-with-probe -->
**No reader outlives its probe.** The image probe
(`src/terminal/image_probe.rs`) reads the terminal's replies on the calling
thread, a byte at a time, and stops at the reply to DA1 (`ESC[c`), which it
sends last: a terminal answers in order, so nothing it will answer comes after
that. A 2 s timer (`BACKSTOP`) ends it for a terminal that answers nothing or
answers late, and a reply that comes after goes to the input reader. On an attach
its questions go through the writer, so its write waits for no terminal and the
timer bounds all of it (#2212). It is
the only thing spyc asks its terminal, the kitty keyboard flags (`CSI ? u`)
included. crossterm's own check for those waits on DA1 with no bound once the
flags have come, so a terminal that answers them and never DA1 got no first
frame (#2254): never call it. It replaced
`ratatui-image`'s `Picker::from_query_stdio`, which reads on a thread of its
own and gives up on a timer, leaving that thread blocked on stdin. In the jar
spike's stage 2b, a spyc started with no terminal attached lost the first keys
of the terminal that attached later to that thread. What was typed before the
last reply comes back from the probe (`terminal::typed_early`), and an attach
passes it to the loop (#2617). There it answers no question that was up before
that terminal attached, or that comes up by itself, until the terminal has shown
it; a question those keys raise themselves takes the rest of them
(`app::unseen_ends`). At a start it is dropped, typed blind. A probe that reads
past its last reply, or on a thread that outlives it, takes keys from spyc's
input reader without any error.

<!-- SPYC-TRAP: probe-owes-its-strings -->
**A late reply is due only while the probe is owed one (#2208).** A DCS or
APC answer that reaches the input reader comes through crossterm as keys
(`ESC P` is Alt+Shift+P), so `terminal::reply_strings` drops each string
whole. To drop one split anywhere it must hold a lone `Esc` and a string's
start until the rest comes, which a user would feel on every `Esc`: `Esc`
then `j` leaving spyc in one write that a program reads as Alt+j, `Esc` then
vi's `P` waiting 250 ms. So it holds them only while a string is due: the
probe stopped at its backstop, before DA1, and is owed answers to its string
questions (`Probed::owed`), until the reader has dropped that many, or DA1's
answer, which comes last, or `LATE_WAIT` has passed. The rest of the time it
holds nothing a hand types (but see the next trap),
and drops a string only when its start came in the same read as a reply's
opening (`1$r`, `0$r`, `1+r`, `0+r`, `>|` after `ESC P`; `G` after
`ESC _`). `image_probe::strings_asked` must count every string question
`query` sends, or a late split answer to the one left out is typed as keys
with no error.

<!-- SPYC-TRAP: esc-not-held-for-da1 -->
**A lone `Esc` isn't held for DA1's answer alone (#1863).** The keyboard's
answer, the cell size's and DA1's are CSI sequences: read whole, crossterm
keeps them to itself, and only one whose `Esc` was read apart types anything
(`?0u`, `?62;22c`). So with every string in, nothing tells spyc that DA1's
answer has come, and some terminals never give it. Held for it as for a
string, each `Esc` a user typed waited until `LATE_WAIT`, 10 s after the
probe, on any terminal that answered over 2 s late: it neither stopped an
agent nor left insert mode. So the `Esc` goes at once, and only the rest of a
split answer, which comes in one read, is dropped: what is left of it is an
`Esc`. The exception is a probe that got every string it asked for and not
DA1's answer (`Da1::Next`). Nothing else can come first there, so an `Esc`
is held for the rest, for `DA1_WAIT` (1 s) at most, and once one has been
held in vain no other is held after it.

Nor is a lone `Esc` held for a string asked for through a tmux
(`Owed::doubtful`). spyc turns `allow-passthrough` on for its own pane, at a
start and in `spyc attach` (`named::have_tmux_pass_on`), so a tmux on the
same machine passes the questions on. It can't turn it on in a tmux it
doesn't run beside, as over SSH: that one drops every question, off being its
default, and any tmux drops one now and then, with no word of it either way.
Held for such a string, `Esc` would wait the 10 s on each attach from there.
tmux hands the start of a late string on as one key, Alt+`_`, so holding that
and the string's body is enough. Since the string may never come, a clock does
let go of them: `TMUX_WAIT` (1 s) after the last key, or at once for a key
that isn't the `G` of kitty's answer, the one string asked for there. So an
Alt+`_` typed by hand within the 10 s goes 1 s late at most.

Hold `Esc` for longer, or in the other cases, and it goes dead after an
attach with no error.

<!-- SPYC-TRAP: late-reply-held-by-grammar -->
**While a string is due, no clock decides a held byte is a key (#2310)**, but
in a tmux, where the string may never come (the trap above). A
busy Mac read a late reply's parts ~450 ms apart, past the 50 ms a lone
`Esc` was held and the 250 ms a string's body was, and typed the rest into
spyc as `P`, `1`, `+`, `r`: bindings. A clock can't tell a reply's late part
from no reply, so while a string is due `ReplyStrings::hold_for` is `None` and
what is held waits for what comes next: the string's end (or a CSI answer's,
`t`, or `u` or `c` after a `?`, when its `Esc` came alone) drops it, and a key that can't
continue it lets it go. `LATE_WAIT` bounds the wait; it decides nothing,
since a held string that opened as a reply's (`ESC P 1+r`, `ESC _ G`) is
dropped whichever way it is let go. What a user sees: an `Esc` typed while a
reply is due waits for the next key, or for the wait's end, before it goes.
Keys after it that read as the start of a reply still owed (`[` then `t`,
`[?` then `u` or `c`, or `_` then `G`) are taken for that reply and dropped, and so are
characters typed into a reply that never ends. A reply is due late only
when the terminal's DA1 answer missed its 2 s, at startup or a reattach,
and for at most `LATE_WAIT`.
Put a timer back on a due hold and a loaded machine types replies as keys
with no error.

<!-- SPYC-TRAP: truecolor-asked-before-da1 -->
**Truecolor is asked, never guessed (#2185).** OpenSSH forwards `TERM` and
not `COLORTERM`, so a spyc started over SSH, from spyc's own pane or from any
truecolor terminal, found no claim and drew in 256 colours. With `--color
auto`, no `COLORTERM` claim and no multiplexer, the startup probe asks two
things before its DA1: XTGETTCAP for the terminfo capabilities `RGB` and
`Tc`, and a DECRQSS round trip (set a 24-bit foreground, ask for the pen with
`ESC P $ q m ESC \`, reset it). Either is enough: a `1+r` answer naming `RGB`
or `Tc`, or a pen that comes back holding the colour (`38:2::1:2:3` from
Ghostty, xterm, iTerm2, VTE and spyc's pane, `38:2:1:2:3` from kitty,
`38;2;1;2;3` from Contour). Each covers terminals the other misses: WezTerm
answers only XTGETTCAP, and spyc's pane only DECRQSS, since its XTGETTCAP
answers would come from Ghostty's terminfo, not spyc's. No answer by the DA1
reply or the backstop is 256, never a guess from a timer.
`pane::engine_ghostty::replies::answered` must keep admitting `ESC P 1 $ r`,
or a spyc in an SSH login from a pane draws 256 again with no error. Three
more things fail silently: the questions asked after DA1 (their answers reach
the input reader with no reply due, which drops one only when it comes whole
with its opening, `terminal::reply_strings`), asked through tmux's
passthrough (the terminal
outside tmux answers for a tmux that may not draw 24-bit), and asked inside
GNU screen, which passes a DCS's text to its terminal as it stands and renders
no 24-bit SGR; `$STY`, `$TMUX` or a `TERM` of `screen…` or `tmux…` skips
them. Each terminal that attaches to a session is asked again, and the depth
resolved for it (#2234). The spyc a `^d` or `:detach project` starts in a
session's own jar has no terminal to ask, so the spyc handing over passes its
depth on as `COLORTERM=truecolor` in that jar's environment
(`ui::color_depth::handed_on_env`), which stands for a terminal whose
`spyc attach` doesn't say what it is.

**A terminal that attaches is named by its own `spyc attach` (#1864).** The
environment of a session's spyc is that of the terminal the session started
in, so what it says of tmux, iTerm2's images and `COLORTERM` is wrong for the
next one, and the queries alone can't tell: a terminal such as Alacritty
claims `COLORTERM` and answers neither colour question, and iTerm2 answers for
kitty images it paints badly. So `spyc attach` writes the few variables that
name a terminal (`terminal::named`) to `session-terminals/<ADDRESS>` in
spyc's state just before it attaches, under its pid, and spyc takes them on
the attach (`terminal_file`), before it asks that terminal anything. It takes
them only when that pid is the `owner_pid` the jar describes: what an earlier
client left is never the terminal attached now. An older `spyc attach` leaves
none, and spyc goes by its own environment then. The same file carries the line
a nameless `spyc attach` has for its person, which sessions are open in another
terminal: spyc's screen hides what `spyc attach` prints, so spyc flashes it,
once, as that terminal attaches. A client its jar dropped for silence writes the
file again before it attaches again, with how much of what was typed was lost with
the last connection, and only once the jar says that no other terminal attached
meanwhile: that one's own words stand in it by then. It never sends that on: the jar drops what it holds unread as its
owner leaves, so the program would read the rest behind a hole. An older spyc passes
the line over. It isn't sent to the jar: a
pair a spyc reads back from a jar's description is part of version 1's frozen
text (`docs/architecture/jars/wire-v1.md`), and the jar needs none of this.
Everything that asks what the terminal is asks `terminal::named`, never the environment: a
`$TMUX` read elsewhere wraps for the first terminal's tmux with no error. A
program spyc runs on the terminal gets its `COLORTERM`; a tab draws in spyc's
own pane, and keeps the one spyc gives it.

Distinct from that: `setup_terminal` / `resume_tui` emit a one-shot
`Clear(ClearType::All)` (`\x1b[2J`) right after `EnterAlternateScreen`.
This is a plain erase-display *write* with no cursor read, so it's safe
over SSH — don't confuse it with the banned `Terminal::clear()`. It
exists for terminals with `altscreen off` (macOS's bundled GNU screen
4.00.03): there `?1049h` is ignored, spyc stays on the main buffer, and
ratatui never paints cells for regions it keeps blank, so pre-launch
shell content bleeds through below the list until the buffer is wiped.

## Process & TTY ownership

- The TUI runs in raw mode + alt screen. `setup_terminal`
  (`src/terminal.rs`) enables raw mode, alt screen, bracketed paste,
  DEC 1007 alternate scroll, and hides the mouse pointer.
- For child processes that need the real tty (`$EDITOR`,
  interactive `$SHELL`, etc.), `suspend_tui` clears the alt screen
  and disables raw mode, then re-`enable`s after the child returns
  via `resume_tui`. Critically, `suspend_tui` does **not**
  `LeaveAlternateScreen` — that would flash main-buffer content;
  the child's own `smcup` reuses our blanked alt buffer.
- **A stop from outside hands the terminal to the shell.** After
  `kill -STOP`, the shell puts the terminal in its own line mode and draws
  over spyc's screen; its `fg` continues spyc. A thread counts each
  `SIGCONT` (`App::watch_continues`), and the loop's top
  (`settle_continued`) takes the terminal back once spyc's process group
  holds its foreground: raw mode set again (crossterm's `enable_raw_mode`
  does nothing while it believes raw mode is on, so spyc sets it itself, and
  not by turning it off first: in line mode the terminal drops what is typed
  past the 4095 bytes a line holds, #2620), the mode set as `resume_tui` sends it, and a full repaint
  (`terminal::continued`). Continued in the background, spyc waits for the
  `fg`, which continues it again.
- Pane subprocesses run under their own slave PTY (allocated via
  `portable_pty`). The pane is a VT-emulated rectangle inside
  spyc's TUI; the child has a real tty, ours is unaffected.

<!-- SPYC-TRAP: foreground-child-takes-terminal -->
**A foreground child takes the terminal itself, before its program runs.**
`run_child_in_foreground` (`src/app/proc.rs`) starts `$`'s shell, the
editor and every other foreground child in a process group of its own, and
that group must hold the terminal before the program's first instruction: an
interactive shell (dash, bash) looks as it starts whether its group holds its
terminal and, if not, stops itself with `SIGTTIN`. spyc's `tcsetpgrp` after
the start loses that race now and then under load, and nothing continues the
stopped shell: keys echo, nothing runs, and spyc waits on the child for ever
(#2136). So the child takes the terminal in a step of its own before `exec`
(`take_terminal_in_child`: `setpgid(0, 0)`, then `tcsetpgrp` on its standard
input with `SIGTTOU` ignored around the call), as a
job-control shell's child does, and spyc's `tcsetpgrp` after the start stays
as the parent's half of the same hand-over. A child whose `exec` then fails
has taken the terminal all the same, so spyc takes it back before it
redraws: else its next read is stopped (`SIGTTIN`) under a job-control
shell, or refused. A `SIGCONT` after spyc's
hand-over would not close the race: the shell can look before the hand-over
and stop itself after the `SIGCONT`. A step before `exec` makes the start a
fork, never a `posix_spawn`, so on macOS libnotify's setup is settled first
(#1610).
Once the child holds the terminal, the same step leaves `SIGTTOU` at its
default for the program (#1718). spyc ignores it for its own sake
(`install_signal_handlers`): the `tcsetpgrp` that takes the terminal back from
a child comes from outside the foreground group, and succeeds only with
`SIGTTOU` ignored or blocked. An ignored signal stays ignored across `exec`, so
a program would inherit it ignored. An interactive shell, `$`'s, sets the signal
for its own jobs, so `stty tostop` works there either way. It matters to a
program that starts background process groups and leaves the signal as it found
it, as bash does in a `set -m` script: `stty tostop` wouldn't stop them, and
they could change the terminal's modes under the program in front. A jarred
program gets its default from its jar (`jar-program-ttou-default`), which has no
part in a foreground child's start: the child's step before `exec` is the one
place for it. Guarded by
`a_foreground_command_from_a_spyc_ignoring_sigttou_has_it_at_default`.
A child that can't take the terminal, since spyc's standard input isn't one
(`spyc < /dev/null`), keeps `SIGTTOU` as spyc has it: at its default the signal
would stop a program that sets the terminal's modes by `/dev/tty`, and spyc
would wait on it for good
(`a_command_sets_the_terminals_modes_though_spycs_input_is_no_terminal`). Any
other signal spyc inherited ignored and sets no handler for (`SIGTSTP`, say)
still reaches a foreground child ignored; `SIGHUP` under `nohup` doesn't, since
spyc handles it.

<!-- SPYC-TRAP: foreground-child-fds -->
**On macOS a foreground child is handed its standard input, output and error
alone.** macOS has no `pipe2` and no `accept4`: std marks a new pipe or socket
close-on-exec a moment after making it, and a process another thread forks in
that moment keeps it. The editor, or a job left running from `$`, can live for
hours. Holding the pipe on which std waits for the `exec` of a tab without a
jar, it would keep that tab from starting for as long; holding a connection,
it would keep the other side from seeing it close. So the child marks every descriptor above 2
close-on-exec before its program runs (`src/pane/pty_host/own_fds.rs`). It marks
and doesn't close them, since one is the pipe on which std reports a program
that isn't there. It lists the ones it has (`proc_pidinfo`): going through
every number took 20 ms with a limit of 92,160 open files, and that limit can
be a million. A jar and a program on a PTY of spyc's were safe already: a jar
starts with `POSIX_SPAWN_CLOEXEC_DEFAULT` (`jar-program-fds`), and the other
marks everything above 2 the same way. A clipboard command that stays running is not: it
keeps what it was forked with (`src/clipboard.rs`). `pbcopy` ends once it has
the text, so this takes a command of the user's own (`SPYC_CLIPBOARD`). A lock around every start would hold each
one up behind the slowest (macOS checks a new program for seconds before its
first run) and wouldn't cover a connection being accepted. The tests do take
one (`src/fork_lock.rs`), since they start jars with std's `Command`.

<!-- SPYC-TRAP: foreground-child-stop-continued -->
**A foreground child stopped from its terminal is continued at once.** spyc
has no list of stopped programs for its screen and no way back to one, so
`run_child_in_foreground` waits with `WUNTRACED`
(`wait_continuing_terminal_stops`, `src/app/proc.rs`) and, when the child
stops on `SIGTSTP` (`^Z`, or vim's own `^Z`, which signals its group),
`SIGTTIN` or `SIGTTOU`, gives its group the terminal and sends the group
`SIGCONT`, as a shell's `fg` does. A plain `wait` never returns for a
stopped child: the child holds the terminal, spyc waits, and nothing on the
screen answers until something outside continues or kills it (#2146). A
`SIGSTOP` is continued too while the child's group holds the terminal: helix
sends its group one on `^Z` (#2174), and a deliberate one from outside would
leave spyc waiting all the same. The kernel tells spyc only of its own child's
stops, and a member of the child's group may stop itself after the `SIGCONT`
(GNU `less` behind `git` or a pipeline puts its screen away first, #2173). So
once the child has stopped, and never before, spyc also looks at the group,
every 50 ms for 5 s. When the last look finds nothing stopped, spyc waits on the
child alone again and wakes for nothing until it stops or ends (#2609); while
the group still holds a stopped program, spyc looks at it every 5 s. A `^Z`
reaches the whole group, so the child's own stop starts the looks again. A pane's `^z` is
different: there the stopped program keeps its tab (💤) and `^z` continues
it, and `$`'s subshell puts its own jobs aside itself.

<!-- SPYC-TRAP: signal-teardown-precomputed -->
`signal_terminate` (SIGTERM / SIGHUP, `src/terminal/signal_end.rs`) restores the
terminal from a string built in `setup_terminal` — `RESTORE_SEQ` — and from a
`termios` captured there before `enable_raw_mode`. Neither may be produced inside the handler.

A signal handler may only call async-signal-safe functions. Building the restore
string runs crossterm's formatting (allocates) and reads `$TMUX` via `getenv`
(not on POSIX's safe list); `disable_raw_mode` takes a lock inside crossterm,
and `exit` runs atexit handlers and flushes stdio. Any of those in a handler is
a latent deadlock or corruption that shows up only when a signal lands at the
wrong instant — the hardest possible thing to reproduce. So the handler is
`write`, `poll` of nothing between two, `tcsetattr`, the folder of each `c` or `p`
still running removed (`unlink`, `rmdir`, and its mark written again with `open`,
`write` and `close` when it can't go, for a later copy to find), then `_exit`, and
everything it needs is computed before the signal can arrive: a copy puts its
folder's paths in a fixed array of atomic pointers before it makes the folder, and
takes them out once the folder has gone (`fs/ops/apart.rs`). The handler sets a
flag, after which no copy makes a folder, and tries each folder there until it is gone, waiting for one that is
being made. Three things make that safe. A copy keeps SIGTERM and SIGHUP off its
own thread while it makes the folder, or the handler could wait there for the
thread it stopped. The handler keeps both off its own from its start, and one
that comes to another thread meanwhile returns there: the first alone ends spyc.
And what the handler may be reading is never freed once the flag is set. A
restore from the graveyard has a whole tree in its folder, which a handler can't
list: the restore's own thread sees the flag at its next read and removes the
tree itself, and keeps both signals off itself for as long as it has the folder.
The handler doesn't wait there for that. Removing a tree takes memory, and the
thread that the signal stopped may have the lock for it, or any other: that was
the whole second gone and the folder left, in 13 of 255 loaded runs. It returns,
that thread goes on, the loop as far as its next message
(`terminal::stop_if_ending`), and the last restore to go ends spyc. All of that
waits on a disk, as giving the terminal back waits on the terminal (above), and
one `alarm` ends spyc after a second of both: the folder may stay then, as a
killed spyc's does. A program that spyc starts is a copy of it until its `exec`,
and a signal to that one ends it alone.

Load-bearing because the failure is *someone else's* terminal, after spyc is
gone: without the restore, `pkill spyc` or a closed terminal leaves the shell on
the alt screen, in raw mode, and — since `[mouse] capture` defaults on — with
`?1000h` armed, so every pointer move emits escape garbage for the rest of the
session. The plan that introduced default-on capture listed this teardown as
its prerequisite; the default shipped first, which is how the gap reached users.

## A panic is a crash, not a quit

<!-- SPYC-TRAP: lost-terminal-writes-nowhere -->
A lost terminal is a normal end over SSH (#2243), so spyc ends it quietly:
exit status 1, every jar kept, no crash report. A closed terminal fails every
write with `EIO`, and Rust's `eprintln!` and `println!` panic on a failed
write: ratatui's `Terminal` drop prints "Failed to show the cursor", and
`finish` printed its own lines, so spyc panicked after the loop, and the
panic hook's crash report printed too, a panic inside the hook, which aborts
(134 and a core on Linux). So once the loop ends on `TerminalLost`,
`terminal::restore_screen` puts the screen back with fd 2 still at the run's
log, since another thread may print meanwhile (#2268), then
`stderr_capture::without_terminal` points fd 1 at `/dev/null`, and fd 2 there
too with no log, before anything else prints, and `crash_report::report` drops
its writes' errors. A print added to that end before the redirect brings the
abort back. A terminal can close just after a quit or a `^d` has restored it
too: what those say goes through `stderr_capture::say`, which drops the error
(#2529).

## spyc's stderr follows the screen

<!-- SPYC-TRAP: stderr-follows-the-screen -->
While the TUI owns the terminal, fd 2 points at a per-run log
(`$XDG_STATE_HOME/spyc/stderr/<pid>.log`, `src/stderr_capture.rs`) instead of
the tty. Before, anything writing stderr drew straight over the frame: a
library's warning, a helper spawned with an inherited stderr, and macOS's
libmalloc, which prints `MallocStackLogging: can't turn off malloc stack
logging because it was not enabled.` from inside `fork()` in a pane's child,
before the `pre_exec` of spyc's own PTY start has pointed the child's stdio at its pty. No
spyc code runs early enough in the child to catch that one; the parent's fd 2,
which the child inherits, is the only place it can be caught.

- **A file, not a pipe.** A write to a file never blocks, however far behind
  the reader is; with a pipe, a stalled reader would block every stderr write
  in the process once the buffer filled, the UI thread's included. What a
  hard crash prints on its way down (a Zig panic in libghostty-vt, malloc
  corruption, a stack overflow) is on disk afterwards, where a pipe's buffer
  dies with the process. And a child that outlives spyc never writes into a
  closed pipe and takes a `SIGPIPE`.
- **Followed by a descriptor watch.** FSEvents reports nothing for appends
  through a descriptor held open (it fires on the close), so the follower
  (`src/app/stderr_log.rs`) rides `agent::tail::watch`: kqueue `EVFILT_VNODE`
  on macOS, inotify elsewhere. Readings land in the Model through
  `Wake::Stderr`; nothing polls.
- **Every hand-over moves fd 2 with the screen.** `suspend_tui`,
  `restore_terminal` and `restore_on_panic` give the original stderr back, and
  `resume_tui` takes it again. Miss one and the failure is silent: an
  editor's or a subshell's errors, or the UI thread's panic message, go to a
  log nobody is looking at.
- **Bounded.** The file is emptied past 4 MiB once read, and the Model keeps
  the last 2,000 lines. At a clean quit an empty log is deleted and a written
  one kept, its path printed. Another run's log goes once that run has ended:
  straight away when empty, after a week when not.
