# Architecture: Tab states

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): the states a tab can be in, what each move does to it and how it is saved and comes back.

No field names a tab's state. It follows from the pane (`src/pane/`), the facts
kept of its jar (`src/pane/jar/facts.rs`), the program it had
(`src/pane/earlier.rs`) and the tab's own `TabInfo`. This page is the map. The
reasons are on [Jarred tabs](jarred-tabs.md), [Sessions](sessions.md) and
[Handover](handover.md), under the `SPYC-TRAP` names given here.

Find the state in the first table and its number in the next two. All three
are about a tab in a jar on this machine.
[The two other kinds](#a-tab-outside-a-jar-and-a-tab-on-another-host) come last.

## The states

| # | State | The tab shows | What makes it so |
|---|---|---|---|
| 1 | Kept, unopened | no tab; session info (`Space s`) names it | `SavedTab::unopened`, held as a `DeferredTab` |
| 2 | Not started | `not started` and why | a stand-in ended as `Lost::Unstarted`: held for its prompt (`held_for_its_prompt`), held by a copy of its session (`copy_of`), restored beside a survivor that has ended since (`free_to_start`), or its start ran nothing |
| 3 | Starting | "Starting this tab's jar…", and `[input held]` once something is typed | `Pane::starting`, no jar named |
| 4 | Running | its agent's dot | a jar that answers, no exit |
| 5 | Not answering | `[not answering]` | 4, and `PtyHost::jar_silent` |
| 6 | Stopped by `^z` | 💤 | 4, and `TabInfo::suspended` |
| 7 | Being taken back | "Taking this tab's program back from its jar…" | `Pane::starting` with its jar named: a restore, or `retake_tab` after a lapsed lease |
| 8 | Restarting | "Ending this tab's program in its jar, then starting it again…" | `Pane::starting` with the old jar named; "told" once the kill has gone |
| 9 | Ended, seen | `exited N`, `ended by signal N` | `Earlier::Ended`, with the exit |
| 10 | Ended, its exit not known | `exit unknown` | `Earlier::Ended`: the jar couldn't learn the exit, or the tab came back ended: from a handover, as its save has it, or, a command's, from a crash (`came_back_ended`) |
| 11 | Refused, its program named | the label of its jar (13 or 14) and the `kill` that ends what runs | `JarFacts::looks_for` or `Forget::left_to_end` names the program |
| 12 | Refused, nothing named | the label of its jar and that it can't be restarted | `Earlier::Unknown`, or a restart in the place of 3 |
| 13 | Detached | `detached` and why | `Lost::Held`: the jar runs, and this spyc isn't its owner; or a restore found the program running without its jar, and becomes 2 once that has ended |
| 14 | Lost | `jar lost`, `jar unreachable` | `Lost::Gone`: the jar ended, the program's end unseen. `Lost::Unreached`: nothing shows whether the jar ended |
| 15 | Closing | no tab | `Closes` counts it until its program has ended |
| 16 | Handed over | spyc is leaving | `HandoverState::held`, then `released` |

"Told" means that spyc sent the program a kill and hasn't seen it end. In 11 to
14 nothing of the tab runs in this spyc: its screen is a stand-in, and what is
typed goes nowhere. How an ended tab ended (2, 9, 10, 13 and 14) is
`TabInfo::ended`, set by `mark_exited` from the exit: its mark and words are drawn
from that, and its label is its name alone. No session saves it.

## What a key or command does

`:q` asks when a tab counts as running, and `Q` and `ZZ` always want a second
press. "Silent" means that no question comes first.

| # | `^a R` | `^a x` | `:q` | `^d` in a plain spyc, `:upgrade` |
|---|---|---|---|---|
| 1 | no tab to act on | no tab to act on | carried in the save | carried in the save |
| 2 | starts it; one a copy held starts its saved command as it is. Asks first when that may send a prompt again | closes, silent | silent | goes |
| 3 | asks, ends what the start began and starts nothing: the tab is then 12 | asks, then ends what the start began | asks, waits for the start and ends it | waits for the start, then goes as the tab then is, unless the user did something meanwhile; an upgrade in place goes |
| 4 | asks, ends the program in its jar, then starts it | asks, ends it | asks, ends it | lets it go, running |
| 5 | as 4, waiting on the jar; refuses where the jar doesn't answer | as 4 | as 4; names it when its end wasn't seen | as 4, waiting for the jar to take what was sent |
| 6 | as 4: the new program runs | as 4 | as 4 | lets it go, still stopped |
| 7 | asks, ends the program in its jar, then starts it | asks, ends the program in its jar | asks, waits, ends it | `^d` waits as in 3; an upgrade in place waits only while the spyc that gave the session runs, else it asks about input held for the tab |
| 8 | asks; never starts a second program beside the first restart's | asks, starts nothing and, once told, says so and names the jar | asks, waits, ends it | `^d` waits as in 3, an upgrade in place as in 7 |
| 9 | starts it, silent | closes, silent | silent | goes |
| 10 | as 9 | as 9 | as 9 | goes |
| 11 | looks again: refuses while the program runs, else starts it. A program that a failed start told to end is ended first in that start's jar, while the jar is there | closes, silent; the program runs on | silent; the program runs on | goes |
| 12 | never starts it | closes; `^a c` opens a new tab in its place | silent | goes |
| 13 | asks, ends the program in its jar, then starts it. Refuses where another spyc owns the jar, or this one has no token for it or can't reach it. One that couldn't be reached before and now can is taken back, its program untouched | closes, silent; the program runs on | silent; the program runs on | goes |
| 14 | as 11 when its program is named, else as 12 | closes, silent; what still runs is left | silent; what still runs is left | goes; a paste held for its program is asked about, or refused for, each time. `:detach project` and `:attach` say once that it is lost, then go |
| 15 | no tab to act on | no tab to act on | waits, and names one whose end wasn't seen | the same |
| 16 | dropped | dropped | refused until the handover is over | already under way |

- **In a session's own jar `^d` ends nothing and asks nothing**, whatever its
  tabs are at: it only frees the terminal. An `:upgrade` there is "in place":
  the same process runs the new binary.
- **A tab whose Claude hasn't taken its `/resume` yet** holds up `^d`,
  `:upgrade`, `:detach project` and `:detach tab` until spyc has typed it and
  checked it, some 8 s at most after Claude's start
  (`TabEntry::awaits_its_conversation`). The next spyc would find it saved in a
  conversation it was never given. A tab still starting is waited for until
  12 s after its restore, so one whose jar never starts holds nothing up for
  good. A Claude made a task in that time is typed nothing until it is a tab
  again, which may be never, so it holds up no handover: spyc says on the
  terminal and in the event log which `/resume` to type
  (`session_restore/resumes.rs`).
- **Input a program hasn't read** makes `^d` and `:upgrade` ask first
  (`App::unread_input`), what spyc holds for a tab in 3, 7 or 8 included.
- **A `^d` or `:upgrade` that waits** (`app/detach/start_wait.rs`) gives up
  after 60 s, or at `Esc` or `^c`. A closed tab's start is waited for too.
- **`:detach project`, `:detach tab` and `:attach`** let a tab go as `^d`
  does, and refuse for the same states. Where `^d` waits, `:attach` waits up to
  10 s and the other two refuse.
- **`spyc attach`** joins the spyc that runs in the session's own jar, which
  changes no tab's state. With `-d`, a plain spyc in another terminal hands its
  session over as `^d` does, and refuses what `^d` would ask about or wait
  for, a `^d` that waits there included (`App::accept_detach`). A plain spyc whose terminal has gone left a save, and
  its tabs come back from it as after a handover.

## How each is saved and comes back

The save says what a tab's program was at in `SavedTab::program_state`, from
`Pane::program_state`. A crash leaves the last save, and it is read with the
marks of the starts made since (`state::sessions::started_since`, SPYC-TRAP
`restart-read-with-marks`). After a crash the programs run on in their jars.
A closed project opened again (`Space j`) comes back as after a quit. A tab
that was starting as the project closed is then what its start began
(`ClosedStart`), and the project isn't opened before that is known.

**A quit says what it ended** (#2788). A quit, and a project's closing, save each
program they told to end as `told_to_end` (`App::save_what_a_quit_told`,
`App::say_what_closing_tells`), and nothing else shows that the end was theirs. A
jar that says that signal 9 or 15 ended a command is taken to speak of a quit only
then. Else the tab shows that signal (9). A bare shell and an agent start again
whoever sent it (`jar::AfterQuit`).

**A command saved `running` isn't run again** (#2788), so where the table says
"starts", it comes back ended (10), and is only ever taken back while its jar is
there (`BackFrom::leaves_ended`). A bare shell and an agent start
(`shell_tab::runs_a_command`).

**A tab saved `ended` stays ended** (#2788), whatever it ran: its program had ended
while its spyc looked on, before any quit. An agent keeps its conversation, and `^a R`
resumes it. The save can't tell a program that the machine's own shutdown ended just
before spyc, where spyc saved in between: that tab stays ended too. A save of 2.4.1 has
no state, and its shells and agents start. One of 3.0 has `ended`, and is read as 3.1's.

**"Nothing says it ran" isn't "it ended"** (#2788). `ended` is also what a tab is
saved as whose start ran nothing. A save names the jar or the program of an ended
tab only where one ran (`SavedTab::says_it_ran`), and one saved `ended` with
neither is started by the next `spyc -r`. So is one so quick that spyc never read
which process it was.

| # | Saved as | `spyc -r` after a quit or a crash | After a handover |
|---|---|---|---|
| 1 | `unopened` | tried again | tried again |
| 2 | `ended`; a copy's with `copy_of`; as 11 for one put beside a survivor | held again; one that ran nothing starts | held again; one that ran nothing comes back ended (10) |
| 3 | `starting`. A quit then saves what the start began: `told_to_end` with its program, or `ended`, naming nothing. Where it began nothing after a program that spyc had told to end and that has gone, that one stays named, `told_to_end` | after a quit, starts. After a crash, [as its mark says](#a-tab-saved-as-it-started) | as its mark says |
| 4 | `running`, with its jar and program; `told_to_end` once a quit has told it | taken back while the jar is there. It starts again when the jar and the program have gone, or when a signal such as a quit sends ended the program: a command's only where it is saved `told_to_end` | taken back while the jar is there, else ended (10) |
| 5 | as 4 | as 4, once the jar answers | as 4 |
| 6 | as 4; the save doesn't say that it is stopped | as 4, and shown stopped: its jar knows | as 4, and shown stopped |
| 7 | as 4, or `told_to_end` once told, by a quit or a closing too. A `spyc -r` that starts it once its program has ended saves `starting` | as 4 | as 4; one saved `starting` starts once its program has ended |
| 8 | `starting`, or `starting_told` once told, with the old program until the new start begins | the old program is taken back while its jar is there, and the tab starts once it has ended. From the new start's mark on, as 3 | the same: the user asked for this start |
| 9 | `ended`, naming the jar or the program that ran | **stays ended** (10) | **stays ended** (10) |
| 10 | as 9 | as 9 | stays ended |
| 11 | `running`, or `told_to_end` once told, with the program | `detached` while the program runs, else starts | refused while it runs, else ended (10) |
| 12 | `running`, `told_to_end` or `starting`, naming no program | refused again | refused again |
| 13 | `running` with its jar | taken back if the jar lets it be, else as it was | the same, and never started |
| 14 | `running`, with its program when it is known | as 11, or as 12 with none named; taken back if an unreachable jar is there again | as 11 or 12 |
| 15 | not saved | no tab; `spyc --jars` lists a jar that was left | the same |
| 16 | the handover's save, which names no spyc | the handover is finished: the last column | the last column |

A handover starts nothing in the place of a program that has ended (SPYC-TRAP
`handover-starts-no-ended-tab`). `App::comes_back` picks between the two
columns by `Manifest::handed_over`. `:upgrade`, `:detach` and `:attach` are
handovers as `^d` is.

### A tab saved as it started

The save names no program, so the mark that the start wrote decides:

| The mark says | The tab |
|---|---|
| the program | is taken back while it runs. Once it has ended the tab starts, or after a handover, or when it runs a command, comes back ended |
| that the start got no further, and the spyc that wrote it has gone | starts |
| that no spyc asked the jar for a program, and the jar has gone | starts; after a handover, comes back ended |
| that a jar was asked, and it names no program | is taken back while a jar is there, else refused (12) |

With no mark and no jar the tab is refused too: a start that still waited for
a slow `spyc-jar` had written none. An upgrade in place keeps its process, so
the spyc that wrote a mark hasn't gone, and a start that got no further is
refused. A start that began nothing is read as `ended` and naming nothing, so the
tab starts, a command's too. So is a `^a R` cut short by a crash between the end
of the old program and the start of the new one, where one spyc made both the
save and the mark: that restart ended the program, and was to start it again.

## The moves

| What happens | From, to | Where |
|---|---|---|
| `^a c`, a startup tab | none to 3 | `spawn_tab_for`, `launch_tab_pane` |
| the start lands | 3, 7 or 8 to 4; a take-back to 9 or 13 too | `land_pane_start` |
| the start fails | 3, 7 or 8 to 2, 11, 12, 13 or 14 | `failed_start` |
| `^a R` | 2 to 14, to 8 or 3 | `restart_tab_now`; `restart_claude_tab` for `:hooks on!` |
| the restart's kill | 8 to told | `end_held` |
| the program ends | 4, 5 or 6 to 9 or 10 | `try_harvest_exit_status`; its label, `mark_exited`. A task's end is seen the same, where the tab it was had read it (`PtyHost::drain`) |
| the jar goes, no exit seen | 4, 5 or 6 to 14 | `src/pane/jar/link.rs` |
| `^z` | 4 to 6 and back | `toggle_pane_suspend`, then `Effect::SignalPane`, which puts the mark back when the signal fails. One that went with its lease is mended as the tab lands, and spyc says so: the mark is then as the program is (`App::settle_stopped_programs`) |
| the jar ends the lease | 4, 5 or 6 to 7 | `retake_lapsed_tabs`; on another host, any end of the connection, `retake_lost_tabs` |
| a message of a kind spyc doesn't know | 4 to 13 | SPYC-TRAP `jar-client-rule` |
| `^a x` | 2 to 14, to 15 | `drop_active_tab`; a start no tab waits for, `end_unwanted_start`. With the lease over and not yet seen, the program is ended in its jar all the same, or named with it (`PtyHost::let_go_by`) |
| `:q` | any, to gone | `end_session`, `end_starts_in_flight`, `see_closes_out` |
| `^d` | any, to 16 | `prepare_handover`, `apply_handover_starts`, `hand_over` |
| `:upgrade` in place | any, to 16 | `upgrade`, `hand_over` |
| a restore | saved, to 1, 2, 3, 7, 10, 11, 12 or 13 | `comes_back`, `launch_tab_pane` |

## What is so by choice

- **A tab in 12 is never started by `^a R`**, even when its program has in
  fact ended. Nothing names that program, so nothing can show that it ended
  (SPYC-TRAP `jar-never-twice`).
- **A tab that had ended stays ended, after a quit as after a handover.** The user
  saw it end, and `^a R` or `:start-held` starts it. A shell or an agent that ended
  with no spyc there starts again after a quit or a crash, as it does no finished work
  a second time, and a command doesn't (#2788).
- **Keys typed into 3, 7 and 8 are held for the tab's program**, and go to it
  once it is there, in order and once (`pane::send`). In 7 they were typed for
  a program that runs. In 3 and 8 they wait on after the tab lands, until the
  program says how it wants its input, a `/resume` spyc still has to type has
  gone, or the wait ends (`pane::early`). Lines pasted at a shell or an agent
  never go by that end, only marked or by `^a >` (`pane::held_paste`), and a due
  `/resume` goes before all of it. `^c` there drops what was typed
  before it and goes on to the program. A start that starts nothing, `^a x`,
  `^a R` and a program that ends without them drop them, and spyc says how
  many (`pane_starts::typed`). When the link to a remote tab drops first, they count as input
  that didn't get there. No save carries them.
- **The other states without a program hold nothing.** What is typed at 2 or
  11 to 14 was typed at what spyc says there, not at a program to come.
- **The save doesn't say that a program is stopped.** The jar is told before
  the signal goes, and a spyc that takes the tab back asks the jar, then the
  program itself (`App::settle_stopped_programs`).

## What can't be

| Never | Because |
|---|---|
| a second program beside one of the tab's that runs | `start_program` is the one place that starts one, and looks first (SPYC-TRAP `jar-never-twice`). `^a R` on a tab of which nothing runs here looks for one that another spyc runs too (SPYC-TRAP `restart-looks-elsewhere`) |
| two spycs that own one jar | a jar has one owner (SPYC-TRAP `one-restore-adopts`) |
| a jar taken from the spyc that is starting it | a take-back waits while a start holds the jar's start lock, and a start refused as its jar has an owner leaves that jar alone (SPYC-TRAP `jar-taken-first`) |
| a copy of a session that takes the original's jar | `comes_back` takes none back for a copy |
| a start that runs on after its tab closed | `end_unwanted_start` ends it as it lands, `end_closed_tabs_starts` before a handover |
| `/resume` typed into a conversation taken back | `resumes::settle` drops it for a program that another spyc left. One this spyc had and took back still gets its own. One that its record shows in another conversation, with nothing in it yet, is named with its `/resume` (`resumes::taken_back_outside`) |
| a tab stopped while it starts | `toggle_pane_suspend` refuses with no process to stop |
| a shell tab in 6 | `^z` in a shell tab goes to the shell |
| an ended tab shown stopped | `mark_exited` clears the mark once the end is seen. 13 and 14 keep it, as the program may still be there |
| an end on a running tab | `TabInfo::ended` is cleared as a start lands (`settle_landed_tab`) |
| told, with the exit seen | `Pane::earlier` asks for the exit first |
| `:q` in the middle of a handover | `quit_now` refuses while `HandoverState::held` |
| `written_before` or `fresh` in a new save | `Pane::program_state` gives neither: they are for reading a save |

## A tab outside a jar, and a tab on another host

**A tab outside a jar** is one only a spyc before 3.1 ran, with
`[pane] jars = false`: its program was that spyc's own child, and a quit ended
it. This spyc has none (#1612), and meets what one left in a saved session.

- A program that outlived that spyc is looked for by its pid before the tab
  starts again, in a jar.
- The code still tells such a tab from one in a jar, and refuses for it rather
  than guess: `^d` and `:upgrade` while it runs, or while its terminal has
  closed and its program's end wasn't seen (`TabEnd::Unseen`,
  `Pane::outlived_its_terminal`), when `^a x`, `:pane-to-task`, `Space x` and
  `:q` ask first.

**A tab on another host** (`TabInfo::far`) has its jar there, and is a remote
tab whatever its pane shows (SPYC-TRAP `remote-never-local`).

- `^a R`, `^a x` and `:q` ask in every state where its program may still run
  on that host, 11 to 14 included (`asked_to_restart_far`, `asked_to_end_far`,
  `may_run_unseen_on`).
- Its connection's end, whatever ended it, takes it from 4, 5 or 6 to 7, and it stays
  there until its host answers, `[host away]` on its label while the host can't be
  reached and `[disconnected]` once the user cut it off (`retake_lost_tabs`, `Why::Back`). From 7 it goes to 4, to 13 when
  another has its program, or to 10 when it has ended. Nothing is started.
- A tab that waits for its host holds up no handover (`waits_for_its_host`), and no
  quit (`close_far_tabs`): the next spyc asks the host for it.
- The save names the host and no jar, process or program of this machine.
  `restore_far_tab` brings it back from what the host says. A command saved
  `running` that the host says has ended isn't started there, nor is any tab saved
  `ended` (`Why::LeftEnded`).
- [Remote hosts](remote.md) has the rest.
