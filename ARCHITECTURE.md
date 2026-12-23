# spyc Architecture

This document captures the **stable architectural decisions** behind
spyc: the choices that should not drift without deliberate revisit.
For a per-module file index, see `AGENTS.md`. For forward plans, see
`ROADMAP.md`.

## Concurrency model: sync-only, `std::thread` + `mpsc`

**spyc does not use an async runtime.** No `tokio`, no `async-std`,
no `futures` crate. Concurrency is `std::thread::spawn` + `std::sync::mpsc`.

Why:
- The TUI is fundamentally a single event-driven loop with a few
  long-lived I/O sources (file watcher, pane PTY readers, MCP socket
  listener, optional shell-capture readers). Each is naturally a
  thread that pushes into a channel. There is no fan-out workload
  that would benefit from a task scheduler.
- An async runtime would force every blocking-stdlib call site
  (file reads, `proc_pidinfo` via the safe `libproc` crate)
  to be re-plumbed or wrapped with `spawn_blocking` indirection —
  pure cost, zero benefit at our scale.
- Build times and binary size matter for a CLI. tokio is large.
- Cancellation we need (background directory loads, etc.) is well
  served by a generation counter on the receiver side; we drop
  stale messages instead of cancelling workers.

Where threads exist today:
- File watcher (`notify`) — pushes change events into the main loop. A
  dedicated watch-control worker (`app/watch.rs`) owns the
  `RecommendedWatcher` and applies (un)watch commands off the loop, because
  notify's recursive `watch()` does a blocking per-subdir `inotify_add_watch`
  walk on Linux.
- Per-pane PTY reader threads — push bytes from the master into a
  per-pane channel.
- MCP socket listener — accepts stdio-proxy connections.
- `!` shell-capture reader thread — feeds bytes into the pager
  while the captured child runs.
- Git worker — a long-lived thread (spawned in `app/bootstrap.rs`)
  that runs gix status/branch work off the loop and pushes
  `GitWorkerResult` messages back.
- Agent-status worker — a short-lived thread per refresh
  (`app/agent_status.rs`) that resolves the pane agent's short-id
  off the loop and wakes it on completion.
- **One-shot workers** — a file, graveyard, archive or inventory op, an
  image render, a clipboard read or write, a worktree job: each runs on a
  detached thread and sends its result on a `Landing` (`app/landing.rs`),
  a channel whose receiver stays on `Runtime`, which then wakes the loop
  with a payloadless `Message::Wake`. `drain_landed_work` drains every
  landing each pre-recv scan. Nothing is shared but the channel, so there
  is no lock to poison and concurrent workers each land their own result.
- `F`-finder walker — a gitignore-aware streaming directory walk
  (`fs/finder.rs`) feeding the fuzzy filename picker.
- **Pager-stream workers** (`app/pager_stream.rs`) — the unified seam
  for "read/parse off the UI thread, stream styled lines into a pager."
  A worker resolves / reads / renders and pushes payloads through a
  `fs::WakingSender` (waking the loop with a payloadless
  `Message::Wake(Wake::PagerStream)`); the main loop's `drain_pager_stream`
  id-gates the live pager via its `stream_id` and applies the result
  through the object-safe `PagerStream` trait (`DrainOutcome`). Stale
  output self-discards on the id mismatch — the generation-counter
  cancellation pattern above, specialized for pagers.

**Off-thread read/parse is the default architecture** for any feature
that fills a pager from disk or compute — it does not block the
keypress path. A 4 MB agent-transcript tail-read + JSON parse, a
streaming ripgrep search, and a gix diff/show/blame model all ride this
one `pager_stream` seam — the bespoke `grep_session` / `git_view_session`
skeletons collapsed onto `GrepStream` / `GitViewStream`, sharing the
single `stream_id` / `Message::PagerStreamOutput`. Adding a new such
feature = a `produce` closure (the worker body) + a small `PagerStream`
impl (the apply step); the channel, wake, id-gating, and mounting are
shared.

Future work (background directory loading, etc.) will follow the
same pattern: spawn a worker, push a typed message into a channel,
drop stale messages by generation. See `ROADMAP.md`'s "Background
directory loading" entry.

## Files handed to an external viewer live in a private scratch dir

<!-- SPYC-TRAP: viewer-temp-symlink -->
`image_ops::viewer_scratch_path` is the only way spyc builds a path for a
file it hands to the OS image viewer (`o` on a diagram or an agent image).
It creates ONE per-process directory via `tempfile` — random name, `O_EXCL`,
mode 0700 — and returns paths inside it. Never join `env::temp_dir()`
directly and never use a predictable file name there.

`fs::write` follows symlinks. Both call sites previously wrote to a fully
predictable path (`spyc-agent-image-1.png`, `spyc-mermaid-<hash-of-source>.png`)
directly under `env::temp_dir()`. On macOS `$TMPDIR` is per-user and mode 700,
so nothing could be planted; on Linux it is the shared world-writable `/tmp`,
where any local user can pre-create that exact name as a symlink to a file of
the user's and turn the keypress into an arbitrary-file overwrite. The sticky
bit does not help — it prevents deleting or renaming *other people's* files,
not creating a name that does not exist yet. The 0700 directory also stops the
images (often screenshots) being world-readable while they sit there.

The directory deliberately outlives the process: the external viewer opens the
file after spyc has moved on. That is what lets the file *name* stay stable per
content, so re-opening the same diagram reuses its file rather than littering.

## Watcher event filtering (read-only access events)

<!-- SPYC-TRAP: fs-watch-readonly-access -->
The watch worker's notify callback drops read-only access events —
`Access(Open(_))`, `Access(Read)`, `Access(Close(Read))` — before they
reach the loop (`app/watch.rs`, `is_readonly_access`). Load-bearing on
Linux: notify's inotify mask includes `IN_OPEN` / `IN_CLOSE_NOWRITE`, so
every file *open* fires an event. spyc's own git-status + gitignore-excludes
machinery opens every `.gitignore` in the tree to build the ignore stack;
under the recursive listing watch those opens fire `Access(Open)` events,
which drive a refresh that opens them again — a self-sustaining storm
(~21 k events/s in a small repo, enough to starve the input path). macOS
FSEvents never reports opens, so it's invisible in local dev — the reason
this went unnoticed until a WSL user hit it. `Access(Close(Write))` (a real
write completion) and every Create / Modify / Remove event still pass
through. Removing the filter silently reintroduces the storm on Linux/WSL.

## Scrape fallback: the scan ignores a live report

<!-- SPYC-TRAP: scrape-scan-ignores-live-report -->
`settle_scrape_quiet` (`app/agent_status.rs`) must not skip a dirty tab's
screen scan on the grounds that `info.reported` is `Some`. It reads like a
free optimization — a live report outranks a non-blocked scrape result in
`effective_activity`, so why pay for the screen read — and it is not, because
Codex, Claude and agy all retain semantic reports (`working`, `waiting`,
`done`) through output until expiry or a newer report, while Codex's and agy's
tool-approval prompts arrive during a live `working` report with no dedicated
hook event (`Codex`'s `PermissionRequest` also fires before automatic review).
Both rely on `codex_approval::overrides_report` to let a visible `Blocked`
scrape result temporarily override a live non-blocked report without discarding
it.

The `scrape_dirty` flag is only re-set by fresh output, which is what makes
skipping the scan behind a live report permanent rather than merely late: an
agent whose *last* output is the approval prompt it is now blocked on never
emits again, so the scan never runs. That is exactly agy's tool-approval prompt
(`PreInvocation` → `working`, draw the prompt, go silent), and the scrape is
agy's only source of `Blocked` for tool permissions. Skipping the scan while
`info.reported` is `Some` leaves the tier dead for the case it exists to serve,
and the symptom is a dot that stays on `working` until TTL expiry instead of
going red.

`scrape_step` takes `has_rules` rather than a report precisely so the pure
decision cannot express the skip. Non-blocked scrape guesses behind a live
report are still discarded so they cannot resurface stale after expiry. A tab
without detection rules returns `Skip` before any screen read.

Codex's `PermissionRequest` precedes both automatic review and a human
approval dialogue, and supplies no call id, while agy emits no hook event for
tool-execution approval. A verified command, file-edit, MCP-tool or network
approval form in Codex, or tool-permission prompt in agy, temporarily overrides
a non-blocked report. The report remains stored and resumes when the dialogue
disappears. Native question blocks and explicit agent blocks retain semantic
precedence. `codex_approval::overrides_report` is shared by activity settling
and both status diagnostics, so the dot and its explanation agree. Codex's
rules require known phrases and a complete default footer at the viewport
bottom, including native word wrapping; agy's rule scans the bottom 30
non-empty lines for its permission header and confirmation prompt. Missing
required text and other approval forms produce no guess. Codex's scan deadline
starts with the first pending repaint rather than moving with every output
event; continuous modal redraws therefore cannot postpone the scan
indefinitely. Other agents retain the trailing quiet-window debounce.

Codex's complete default async-question editor or collapsed positive question
summary supplies the same temporary attention, through `codex_questions`.
Its posting tool returns immediately, so neither that completion nor Enter alone
establishes an answer. The current native view is the signal: answering, skipping,
queuing, follow-up input or native resolution can clear it. A semantic block keeps
precedence, but the visible wait stays cached behind it because a later working or
done report need not repaint the child. Clearing the view retires only this fallback;
the latest live report resumes, and expiry still applies. Unknown/customized or
clipped footers produce no guess. No question content or answer ids are retained,
and no new hook, subscription or idle timer is introduced.

## Claude's page watch is told apart by its description

<!-- SPYC-TRAP: claude-page-watch -->
Claude Code's `Stop` payload lists in-flight work in `background_tasks`, and
spyc's reporter turns a `Stop` with any of it into `waiting`. Once a session
publishes or watches an artifact, Claude keeps a page watch open for the rest of
its life, and `Stop` lists it as an ordinary `monitor`. Claude's own task events
mark it `ambient` and its idle state skips it, but `Stop` drops the flag
(anthropics/claude-code#98816). Its presence on the page is a second such
`monitor`. So `status_hook::input` leaves out a `monitor` described as
`live updates for artifact …` (Claude Code's one template for every watch) or
`presence on artifact …`, and any entry marked `ambient`, which is the upstream
fix that issue asks for.

Load-bearing because the wording is Claude Code's, not a contract, and the
failure is silent. If it changes, every turn after a publish reads `waiting ·
1 background task` for up to an hour, and the tab never goes `done` or pings,
while the agent truthfully says nothing is running. Before treating such a
report as real background work, check the description Claude now gives its
watches. The id's prefix (`s`, a WebSocket monitor) can't stand in: a `Monitor`
the model starts on a WebSocket shares it, and that is work the turn waits on.

## agy's `working` gives way after 15 seconds of quiet

agy ends a turn only through its `Stop` hook. When that never arrives (agy
before 1.1.10, or a dropped hook) a `working` report would pulse until its
five-minute TTL. So agy's profile has a quiet window
(`AgentProfile::working_quiet_window`, 15 s): its `working` report gives way to
output timing once the pane has been silent that long. No other agent has one;
Codex's and Claude's `working` holds through silent tool waits.

The window rests on a measurement. While a turn is live, agy redraws its
spinner about every 100 ms, through thinking, tool calls and a command it has
moved to the background; `agy_live_output_gaps_while_working` found no gap over
a quarter of a second (HARNESS.md has the numbers). A visible approval prompt
can stand for minutes with no output, so it pauses the window, and the grace
restarts when the prompt is answered (`ReportedStatus::quiet_since`). Re-run the
probe before shortening the window.
## Update model: Elm-architecture (MVU)

spyc follows the Elm/Model-View-Update pattern. The structural migration
**and** the last-mile purity pass have landed (decision logs in
`docs/archive/REFACTOR_PLAN.md` / `docs/archive/MVU_PLAN.md`). The shape today:

- **Three-type state split.** `App` owns three disjoint fields
  (`src/app/mod.rs`): `state: AppState` (the **Model** — pure domain:
  listing, cursor, picks, marks, filter, mode, config, `focus`, git display
  state; holds no OS handles), `runtime: Runtime` (OS handles + channels +
  worker endpoints + the `PtyHost` registry — never seen by domain logic),
  and `view: ViewState` (render ephemerals + caches: pager group, overlay
  metadata, dirty flags, theme, cached rows / grid keys).
- **Single message channel.** One `mpsc::Receiver<Message>` feeds the loop.
  A parkable crossterm reader, the `notify` watcher, the per-pane parser
  workers, capture / task readers, the MCP forwarder, the git worker, and
  finder / grep all push `Message` variants into the same receiver. `App::run`
  is **event-driven**: it blocks on `recv` / `recv_timeout` (0 wakes at idle
  when no deadline is armed) — there is no `event::poll`, no adaptive
  busy-poll. Timers are `Message::Tick(Deadline)`s armed against a scheduler.
- **Update.** All input funnels through a single `App::update(msg)` entry
  (`src/app/update.rs`). The pure-domain transitions it dispatches to —
  `AppState::apply` and the siblings `dispatch_command` / `dispatch_prompt` —
  take the Model, do no terminal access, are unit-testable without a TUI, and
  return effects as data.
- **Effects.** Side effects are a `#[non_exhaustive] enum Effect`
  (`src/app/effect.rs`) — `ForegroundExec`, `CopyToClipboard`, `SignalGroup`,
  `SendToPane`, `SetTerminalTitle`, `ReadPaneText`, `ChangeDir`. `run_effects`
  is the **sole** executor; handlers return `Vec<Effect>` and never touch the
  OS directly. This makes "forgot to clear `pending_X`" and inline-IO bug
  classes structurally hard.
- **View.** Rendering lives in `src/app/render/`. The draw pass is
  **mutation-free** (`&self`): any pre-frame state settling happens in
  `prepare_frame` *before* the draw, and the output is pinned by a ratatui
  `TestBackend` + `insta` snapshot net. It reads the Model / ViewState and the
  live terminal grids through a shared `&runtime` borrow.

The last-mile purity pass is **done**: the single `App::update` entry above
(the former `ApplyResult` / `CommandResult` / `PromptResult` split collapsed into
one `Update`), the mutation-free render behind snapshots, the `:command` surface
compile-checked via `COMMAND_TABLE` handler fn-pointers, and a one-way
`app → agent` dependency. See `docs/archive/MVU_PLAN.md` for the decision logs.

## Codex telemetry is consumer-owned and bounded

`agent::codex_records::metrics` projects numeric usage and bounded mode/tool
metadata through the shared rollout identity rule. It does not retain transcript
content. `agent::codex_metrics` owns the pure reducer and the read-only collector;
the native agent HUD is its application consumer. The library's narrow collector
export lets the standalone acceptance example drive the same code.

The caller supplies the pane's captured home, pinned thread, exact rollout and
agent generation. Results match that whole binding; a closed or rebound pane
cannot accept an old snapshot. The reader checks the header and home, holds only
complete bounded records, caps initial/backlog reads, and clears state across
truncation, replacement and gaps. Cumulative token families replace samples on
their own clocks; they are never summed. Context percentage stays unknown and
unsupported limit windows remain explicit.

Collection starts only for an explicit consumer. Runtime owners hold the worker
subscription, offsets and watcher; dropping the subscription cancels it. A
bounded signal and one-slot snapshot mailbox coalesce bursts, waking a consumer
only for changed metrics/source state. Blocking receives have no idle timeout.
macOS watches exactly the file and parent through kernel vnode descriptors, so
replacement can re-arm before the first read of the new inode. Linux watches the
parent non-recursively and filters read/open events. There is no sessions-tree
scan, account access or idle polling.

## Repaint strategy: event-driven, dirty-frame

Goal: 0 draws-per-second at idle. Implementation:

- A `needs_draw` flag with reason codes (`pane=1`, `event=2`,
  `other=3`) — set by handlers that change visible state, cleared
  after the frame.
- `needs_full_repaint` for teardown transitions (pager close, overlay
  close) where partial damage can leave artifacts.
- Per-frame: DEC 2026 synchronized output (`\x1b[?2026h…l`) wraps
  every render so terminals that support it (iTerm2, kitty, WezTerm,
  Alacritty current) draw atomically — no flicker.
- Inbound, the pane honours a child's own DEC 2026: while its update is
  open the engine presents the last frame it finished and the parser
  worker publishes nothing, so a redraw that erases a line before
  rewriting it (brew's download list) never paints half-done. An update
  left open past a second is ended, Ghostty's own bound. Detail in the
  `pane::engine_ghostty` module doc.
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
- Caching: `build_rows()` and the page settle keyed by a
  `list_generation` counter that increments on any listing /
  cursor / pick / mask change.
- Pages are counted from the top (#679): the first starts at row 0
  and each starts where the one before it ends. A page holds as many
  columns as fit and a column is as wide as its longest name, so pages
  differ in length, and `ui::list_view::Pages` finds their starts by
  walking from the top, once per listing and list size and only as far
  as asked. A row's page therefore never depends on how the cursor got
  there, and PageDown / PageUp step through the same pages. Snapping
  `view_top` to a multiple of the current page's length instead
  alternated between two starts whenever neighbouring pages differed,
  and could settle on one that didn't hold the cursor.

The activity overlay (`A` toggle) reports dps and bytes/sec for
ongoing tuning.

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
was sent. A write straight to standard output from the loop waits on such a
terminal again, and can land between a frame's bytes: code that must write or
read the terminal itself (a probe, a foreground program, the way out) first
waits for the writer (`term_out::drain`).

<!-- SPYC-TRAP: restore-write-never-waits -->
The SIGTERM/SIGHUP teardown (`signal_terminate`, `src/terminal.rs`) writes its
restore through a descriptor of its own on the terminal, opened non-blocking
(`RESTORE_OUT`), never standard output. A terminal that has stopped reading
takes what fits, and the handler goes on to its `_exit`. Written to standard
output, the handler waited in the write with the process's end pending, so a
takeover's SIGTERM never ended a `spyc attach` whose SSH client had stalled
(#2189). The descriptor is opened again by the terminal's path rather than
flagged in place: standard output's description is the login shell's too,
and a shell handed a non-blocking terminal fails its reads.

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
`detect_image_picker`) runs **at startup, before the input reader spawns,
and on each attach, with the reader parked**, so nothing races it. Fixed 1.58.8.

<!-- SPYC-TRAP: probe-reader-ends-with-probe -->
**No reader outlives its probe.** The image probe
(`src/terminal/image_probe.rs`) reads the terminal's replies on the calling
thread, a byte at a time, and stops at the reply to DA1 (`ESC[c`), which it
sends last: a terminal answers in order, so nothing it will answer comes after
that. A 2 s timer (`BACKSTOP`) ends it for a terminal that answers nothing or
answers late, and a reply that comes after goes to the input reader. It replaced
`ratatui-image`'s `Picker::from_query_stdio`, which reads on a thread of its
own and gives up on a timer, leaving that thread blocked on stdin. In the jar
spike's stage 2b, a spyc started with no terminal attached lost the first keys
of the terminal that attached later to that thread. A probe that reads past
its last reply, or on a thread that outlives it, takes keys from spyc's input
reader without any error.

<!-- SPYC-TRAP: probe-owes-its-strings -->
**A late reply is due only while the probe is owed one (#2208).** A DCS or
APC answer that reaches the input reader comes through crossterm as keys
(`ESC P` is Alt+Shift+P), so `terminal::reply_strings` drops each string
whole. To drop one split anywhere it must hold a lone `Esc` and a string's
start until the rest comes, which a user would feel on every `Esc`: `Esc`
then `j` leaving spyc in one write that a program reads as Alt+j, `Esc` then
vi's `P` waiting 250 ms. So it holds them only while a reply is due: the
probe stopped at its backstop, before DA1, with `Probed::owed` of its string
questions unanswered, until the reader has dropped that many or
`LATE_WAIT` has passed. The rest of the time it holds nothing a hand types,
and drops a string only when its start came in the same read as a reply's
opening (`1$r`, `0$r`, `1+r`, `0+r`, `>|` after `ESC P`; `G` after
`ESC _`). `image_probe::strings_asked` must count every string question
`query` sends, or a late split answer to the one left out is typed as keys
with no error.

<!-- SPYC-TRAP: late-reply-held-by-grammar -->
**While a reply is due, no clock decides a held byte is a key (#2310).** A
busy Mac read a late reply's parts ~450 ms apart, past the 50 ms a lone
`Esc` was held and the 250 ms a string's body was, and typed the rest into
spyc as `P`, `1`, `+`, `r`: bindings. A clock can't tell a reply's late part
from no reply, so while one is due `ReplyStrings::hold_for` is `None` and
what is held waits for what comes next: the string's end (or a CSI answer's
`t` or `c`, when its `Esc` came alone) drops it, and a key that can't
continue it lets it go. `LATE_WAIT` bounds the wait; it decides nothing,
since a held string that opened as a reply's (`ESC P 1+r`, `ESC _ G`) is
dropped whichever way it is let go. What a user sees: an `Esc` typed while a
reply is due waits for the next key, or for the wait's end, before it goes.
Keys after it that read as the start of a reply still owed (`[` then `t`
or `c`, or `_` then `G`) are taken for that reply and dropped, and so are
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
them. The answer is read once, at startup, and `spyc attach` asks nothing:
a terminal that attaches later keeps the depth the first one gave. The spyc
a `^d` or `:detach project` starts in a session's own jar has no terminal
to ask, so the spyc handing over passes its depth on as `COLORTERM=truecolor`
in that jar's environment (`ui::color_depth::handed_on_env`); without it,
an SSH login's session draws 256 from its first `^d` on.

Distinct from that: `setup_terminal` / `resume_tui` emit a one-shot
`Clear(ClearType::All)` (`\x1b[2J`) right after `EnterAlternateScreen`.
This is a plain erase-display *write* with no cursor read, so it's safe
over SSH — don't confuse it with the banned `Terminal::clear()`. It
exists for terminals with `altscreen off` (macOS's bundled GNU screen
4.00.03): there `?1049h` is ignored, spyc stays on the main buffer, and
ratatui never paints cells for regions it keeps blank, so pre-launch
shell content bleeds through below the list until the buffer is wiped.

## Mermaid / image rendering

The pager renders ` ```mermaid ` blocks as real images, all pure-Rust
(no Node/Chromium/C deps): `mermaid-rs-renderer` (mermaid → SVG) →
`resvg` (SVG → raster) → `ratatui-image` (terminal graphics:
Kitty/iTerm2/Sixel/halfblocks). The render is far too heavy for the
loop (parse → layout → SVG → raster → font load), so it runs on a
detached worker like the graveyard ops (`src/app/mermaid_ops.rs`):
`Effect::RenderMermaid` → worker → `runtime.image_results` →
`Message::Wake(Wake::Image)` → `apply_image_outcomes` (pre-recv drain)
installs a `ViewState.image_view: Option<ImageView>` overlay or opens
the PNG in the OS viewer. Two modes: `Open` (`o`, temp PNG +
`open::that_detached` — any local terminal) and `View` (`i`, a
terminal-sized `Protocol` for a full-screen in-spyc overlay — graphics
terminals only; the `Picker` is detected at startup and on attach; `None`
disables the in-terminal path). The overlay is modal with its own
verbs (save / copy-image / copy-source / light-dark / base64); image
copy uses `arboard` (spyc's text clipboard stays shell-based).

Graphics gotchas, each of which cost real debugging time:

<!-- SPYC-TRAP: iterm-osc1337 -->
- **iTerm2 (3.5+) answers the Kitty graphics probe**, so
  the image probe detects it as Kitty — but only iTerm2's
  *native* OSC 1337 actually paints. `detect_image_picker` forces the
  Iterm2 protocol when `TERM_PROGRAM`/`LC_TERMINAL` says iTerm. Detect
  at startup, before the input reader spawns, and on attach with it parked
  (the cursor-read SSH rule).
- **DEC 2026 synchronized update swallows inline-image escapes** —
  iTerm2 drops OSC 1337 emitted inside `\x1b[?2026h…l`. The per-frame
  sync wrap (above) is therefore skipped while `image_view.is_some()`.
- **`ratatui-image` renders nothing if the protocol is larger than the
  draw area** (silent), and **`Resize::Fit` only downscales** — so the
  vector SVG is rasterized at the terminal's pixel size and centred,
  rather than fitting a small natural raster into a large area.
- **Footer-only overlay verbs must not `needs_full_repaint`** — a full
  repaint clears the screen and re-blits the image (a visible flash);
  the input-arm diff draw updates just the footer cells and leaves the
  image untouched. Only verbs that change/remove the image repaint.

### Agent image gallery

`AgentProfile::transcript_images` selects the resolver and reader format. The
gallery snapshots the pane's home/session query and resolves its path on the
image worker. A tab id and request epoch reject results from a closed or reopened
popup. It indexes metadata there, then reads and decodes one selected
attachment on that same worker pipeline. Claude entries locate a physical line
and image block. Codex entries retain their source rollout, byte offset and a
record hash, plus an API-image fallback when a local attachment has a durable
inline twin. The hash rejects a rewritten source record. A fork's entries keep
parent-file provenance and stop at each inherited branch offset.

`src/state/codex_images/` bounds the whole index by bytes and row count, in addition
to the shared per-record cap. Local files must be regular and fit the encoded
byte budget; the display worker separately limits raster allocation and dimensions.
Clipboard capture carries the tab id and draft epoch alongside the forwarded
paste key. Accepted Enter advances that epoch, and late results for submitted or
closed tabs are discarded. Pending image bytes remain in memory only.

## Native agent HUD

The optional strip is a visible consumer of `codex_metrics` for a Codex tab,
`claude_metrics` for a Claude Code tab and `agy_metrics` for an agy tab, not an
activity authority. Claude's and agy's readers fill one set of types,
`agent::metrics`, whose token counts are disjoint; Codex's overlap, so it keeps
its own.
`AppState.pane.agent_hud` holds one bounded snapshot keyed by its feed, stable
pane id, session (Codex's pinned thread, or the session Claude Code's hooks
reported), the agent's home and a monotonic worker generation. The feed is part
of the key because a tab that changes agents keeps its pane id, and one id and
home could name either agent's files. `Runtime.agent_hud` owns the cancellable
startup worker and the exact-file subscription. `Effect::AgentHud` starts/stops it only through the
executor; `Wake::AgentHud` lands its coalesced outcome in the pre-receive drain.
Both the current visible target and full generation binding reject stale work.
Changing tabs, hiding the pane, closing it or disabling the strip clears the
Model and cancels the Runtime consumer.

Startup walks at most 65,536 directory entries through three date levels, with
bounded iterator depth and no followed directory symlinks. It requires a unique
filename match under the captured home; the metric reader verifies containment
and the header. A Claude Code transcript has no header and lives under the
directory its session started in, which the pane's cwd may have left: the lookup
reads `<home>/projects` once, within the same entry budget, and asks each project
for the exact `<session>.jsonl`, refusing a name found twice. The reader then
checks containment and every record's session. Claude Code's home comes from
spyc's environment, read once at startup, because the Model reads no environment.
No missing-source polling is armed. The existing bounded reader
handles complete records, partial writes, file replacement and truncation. HUD
state is memory-only and diagnostics expose its metric projection.

A Claude Code session's subagents (#919) write to their own files, never the
transcript: `<session>/subagents/agent-<id>.meta.json` (type, the `Agent` call,
`finished`) and `agent-<id>.jsonl`. So a Claude tab's consumer is two
subscriptions whose latest each make one update (`collector::ClaudeFeeds`). The
subagents' one is `tail::watch::Subscription::start_set`: its source names,
after each read, the paths to watch, which appear one inside another as the
first subagent starts (the session's directory, `subagents/`, each running
subagent's two files), and the worker arms each once it exists and reads again
when it arms one. On macOS that is one kqueue with a descriptor per path,
because a directory's vnode changes when an entry comes or goes and not when a
file in it grows; elsewhere a directory's watch covers its files. A metadata
file is read once per change for three keys and never its `description`; a
subagent's records are followed while it runs and for a minute after, for the
tool it runs now.

`frame_layout` carves the strip after the vertical split and before prompt
wrapping. Its child rectangle is shared by PTY resize, draw, mouse routing,
scrollback and held-grid selection. A geometry change cancels a held pane drag
without forwarding its remaining events. Fullscreen images disable the strip.
`ui::agent_hud` budgets grapheme widths and escapes control characters in labels.
Drawing reads cached facts and timestamps. Metric landings compare the same
visible projection the renderer uses, so hidden fields cause no repaint. One
finite freshness edge can mark stale data; no recurring elapsed-time timer is
added. Semantic dots, hook trust and child input retain their existing paths.

## Vertical (left/right) split

`^s |` (aliased `^a |`) opens a second column on the right hosting a
**live-reloading preview** of the cursor file, and closes it again; `^s f` flips
its height. Splitting the two keys apart is deliberate: height is a layout
preference (`[layout] vsplit_mode`, full-height by default), not a step on the
way to closing, so repeating the open key is a plain show/hide. The split's
*shape* is pure Model
(`AppState.vsplit: Option<VSplit { width_pct, mode: TopOnly | FullHeight,
focus: Side }>`); the preview's *content* is a `ViewState.right_pager:
Option<PagerView>` slot (`Mount::RightPane`), parallel to the top/scrollback
pagers; the reload's *worker* lives in `Runtime`. The three-disjoint-state
split holds — nothing about the split leaks an OS handle into the Model.

**Geometry is a pure post-pass.** `compute_layout` builds the single-column
frame unchanged; when a split is open, `carve_vsplit` (unit-tested, no TUI)
splits it into `left | vdivider | right`. *TopOnly* carves only the file-list
region (the PTY pane stays full-width below both columns); *FullHeight* runs the
divider the whole height and clamps the left chrome — including the pane — to the
left width, so the pane sits under the left column only. Both modes narrow
`top_unit` to the left column, which scopes the `V`/`;cmd` editor overlay to its
column for free. Zoom takes precedence: the carve is skipped while
`pane.zoom != None`. `vsplit_column_widths` (clamped to `[20,80]`, floored at a
20-col minimum, `None` when too narrow) is the single source of truth for both
the carve geometry and the markdown wrap width, so they can't drift.

**Focus is two axes, no `Focus` explosion.** `Focus::FileList` still means "the
commander region owns input"; the left/right axis rides `VSplit.focus: Side`.
`route_input` gains one bit — `right_column_focused` — that sends non-meta keys
to `right_pager` while meta chords (`^a …`) still escape to the resolver. The two
columns are addressed `a` (left) / `b` (right): **letters for file panes, numbers
for PTY tabs.**

**Live reload is off-thread** (`app/preview_ops.rs`), the graveyard/mermaid
pattern. The fs-event ingest matches the previewed file (`config::is_preview_path`,
exempt from the gitignore drop) and `kick_preview_reload` spawns a detached worker
that re-runs the pure `pager_handler::build_pager_view` (markdown render + syntect
— far too heavy for the loop) → `runtime.preview_results` → `Message::Wake(Wake::PreviewReload)`
→ `apply_preview_reloads` (pre-recv drain) installs the rebuilt view, preserving
scroll. The watch worker (`watch.rs`) adds the preview's *parent* dir
non-recursively — a file-level watch follows the old inode through an editor's
atomic rename and goes deaf — skipped when that parent already lies under the
recursive listing watch. A terminal resize re-kicks to re-wrap at the new width;
an in-flight guard plus a `preview_dirty` flag collapse a save/resize burst to a
single trailing re-render. A deleted preview file flashes in the footer and keeps
the last-good render.

Stage 1 shipped the preview-on-the-right; Stage 2 — a second *full
file-commander* on the right — has since landed: a second cwd + per-column git
(each `Commander` owns its `GitState`/`GitCache`), per-column tools
(grep/find/MCP-search/harpoon follow the focused column's worktree via
`tool_root`/`harpoon_root`), focus-aware MCP context, and **dual fs-watch** —
the watch worker (`watch.rs`) re-points a second recursive-tree + non-recursive
gitdir watch onto column `b`, and the fs-event predicates (`config::
is_listing_path` / `is_gitdir_status_path`) accept either column, so `b`'s
markers refresh on edits, not just the 1 Hz poll. Session restore reopens both
columns: the saved split persists `b`'s cwd (`SavedVsplit::right_cwd`) and `-r`
reopens the second commander there.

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
  does nothing while it believes raw mode is on, so it is turned off first),
  the mode set as `resume_tui` sends it, and a full repaint
  (`terminal::continued`). Continued in the background, spyc waits for the
  `fg`, which continues it again.
- Pane subprocesses run under their own slave PTY (allocated via
  `portable_pty`). The pane is a VT-emulated rectangle inside
  spyc's TUI; the child has a real tty, ours is unaffected.
- **A tab's close and its program's end are two events (#2311).** The
  reader's EOF is the close. On macOS it comes during the session leader's
  exit, before that exit can be waited for, and a program that lets go of its
  terminal ends whenever it does, so the look the loop takes at the close can
  find no status, and the tab says `[exited ?]`. `src/pane/end_wake.rs` then
  waits for the program's end on a thread of its own, reaping nothing
  (`waitid` with `WNOWAIT`), and wakes the loop. The pane takes the status at
  each drain until it has it, and `mark_exited` gives it to the tab's mark. A
  jarred tab's exit comes from its jar instead.
- **Child input never waits for the child on the UI thread.** `PtyHost`
  queues keys, wheel commands and complete pastes to its private input worker.
  Ordinary input is bounded to 512 waiting batches and 8 MiB including the
  batch being written. A single larger paste is rejected with a size-limit
  error; queue pressure has a separate retryable error. File piping (`^a P`)
  above that limit asks for explicit confirmation of the payload size. A
  confirmed large pipe requires an empty queue and moves its existing allocation
  to the worker as one exclusive batch, preserving its bracketed-paste envelope.
  No other input is accepted until that batch finishes. A jarred tab's writer
  sends input to the jar as frames of at most 1 MiB, and waits while its
  connection holds more than 8 MiB unwritten, so the bound covers the link to
  the jar; input the jar refuses is flashed in the same words. Acceptance means queued,
  not consumed by the child; prompt tracking and attention settlement commit
  only after acceptance. A rejected batch sends no prefix. The worker preserves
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
input with `SIGTTOU` ignored around the call and put back as it was), as a
job-control shell's child does, and spyc's `tcsetpgrp` after the start stays
as the parent's half of the same hand-over. A child whose `exec` then fails
has taken the terminal all the same, so spyc takes it back before it
redraws: else its next read is stopped (`SIGTTIN`) under a job-control
shell, or refused. A `SIGCONT` after spyc's
hand-over would not close the race: the shell can look before the hand-over
and stop itself after the `SIGCONT`. A step before `exec` makes the start a
fork, never a `posix_spawn`, so on macOS libnotify's setup is settled first
(#1610).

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
`SIGSTOP` is someone's deliberate stop and is left alone. spyc hears only of
its own child's stops: a member of the child's group that stops itself after
the `SIGCONT` (GNU `less` behind `git` or a pipeline tidies its screen first)
stays stopped, and an editor that stops itself with `SIGSTOP` (helix) is left
alone like any other (#2173, #2174). A pane's `^z` is
different: there the stopped program keeps its tab (💤) and `^z` continues
it, and `$`'s subshell puts its own jobs aside itself.

<!-- SPYC-TRAP: ghostty-terminal-send -->
`GhosttyEngine` carries a raw `GhosttyTerminal` from `spyc-vt-sys`, which the C
API makes neither `Send` nor `Sync`. `unsafe impl Send` is what lets `Pane`
keep its shape: the engine lives in an `Arc<Mutex<PaneEngine>>`, the parser
worker thread writes bytes into it, and the render pass locks it to read.

**Why this is sound, and what would break it.** The library never asks for
thread *affinity* — it asks for *serialization*, repeatedly and in writing:
`ghostty_terminal_compression_step` is documented as "not thread-safe with
other operations on the same terminal. The caller must serialize it with
writes, rendering, searches, and other terminal access." Serialized access from
several threads is exactly `Send` without `Sync`, and the mutex is what
provides it. The terminal is never shared unlocked and never reached from two
threads at once.

It would stop being sound if the library grew thread-local state, or if any
code path reached the terminal outside the mutex. The second is the one to
watch, because it is an ordinary-looking mistake: every read goes through
`Pane::with_screen` / `with_screen_mut`, and a new accessor that captures the
raw handle instead would compile.

**Why not an actor.** The alternative was to confine the terminal to the worker
thread and hand the renderer a copy. It was rejected on measurement, not taste.
The render path now reads through `ghostty_render_state_*`, whose two-phase
`begin_update` / `end_update` split exists (in its own documentation) for
"callers that synchronize access to the terminal state (e.g. with a lock shared
with an IO thread)": only `begin_update` touches the terminal, so the lock
window is one call rather than a whole frame walk. With the window that small
an actor buys nothing measurable and costs a message protocol and a copy — and
it would not even remove the `unsafe`, because the main thread still calls
`begin_update` on the terminal, so the handle still crosses threads either way.

<!-- SPYC-TRAP: pty-open-cloexec -->
A PTY spyc opens for a program of its own (an overlay, or a tab or capture
without a jar) is close-on-exec from its open: `pty_host::native::open` opens
the master with `O_CLOEXEC` (macOS's `posix_openpt` passes it to its
`open("/dev/ptmx")`) and the slave by name with `O_CLOEXEC`. spyc starts
processes from many threads; a PTY marked close-on-exec only after it was
opened, as portable-pty's `openpty` does, can be inherited by a process
another thread starts in between, which then holds the slave open, so the
program's output doesn't end until that process does (#1844). portable-pty
can't start a program on a pair it didn't open, so `native::spawn` does what
its `spawn_command` did, in one `unsafe` `pre_exec` of async-signal-safe
calls: a session of its own with the PTY as its controlling terminal, six
signals back at their defaults, an empty mask, and no descriptor above 2.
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

Agent panes capture only `HOME`, `CODEX_HOME` and `CLAUDE_CONFIG_DIR` immediately
before the original `exec`, after that single rc pass. Explicit per-pane home overrides are reapplied
at the same point so restore, restart and fork retain their recorded identity.
`pane::launch_env` bounds reads to 64 KiB and owns a 0600 record inside a 0700
private directory for the pane's lifetime; dropping the directory also prevents
a late-starting shell from recreating a closed pane's record. The Codex discovery
worker reads this metadata and scopes claims by home plus stable pane id. Missing
metadata stays unbound. New saves record unresolved homes explicitly and refuse
those tabs on restore; legacy saves without home fields retain their old launch
behaviour. No second interactive shell or environment dump is introduced.

A Claude tab's home is decided later and per tab (#917): its status hook runs in
claude's own environment, so the `CLAUDE_CONFIG_DIR` it reports wins, a wrapper
that sets one without `exec`-ing included; the launch record only covers the
time before the first report, and spyc's own home covers a tab that names
neither. Reading the agent process's environment from the OS is not needed and
would miss a wrapper. The record is read only where session files are read
anyway (`agent::claude_home::Lookup`), never on the draw path, so the HUD binds
the reported home or spyc's own.

<!-- SPYC-TRAP: signal-teardown-precomputed -->
`signal_terminate` (SIGTERM / SIGHUP) restores the terminal from a string built
in `setup_terminal` — `RESTORE_SEQ` — and from a `termios` captured there before
`enable_raw_mode`. Neither may be produced inside the handler.

A signal handler may only call async-signal-safe functions. Building the restore
string runs crossterm's formatting (allocates) and reads `$TMUX` via `getenv`
(not on POSIX's safe list); `disable_raw_mode` takes a lock inside crossterm,
and `exit` runs atexit handlers and flushes stdio. Any of those in a handler is
a latent deadlock or corruption that shows up only when a signal lands at the
wrong instant — the hardest possible thing to reproduce. So the handler is
exactly `write` + `tcsetattr` + `_exit`, and everything it needs is computed
before the signal can arrive.

Load-bearing because the failure is *someone else's* terminal, after spyc is
gone: without the restore, `pkill spyc` or a closed terminal leaves the shell on
the alt screen, in raw mode, and — since `[mouse] capture` defaults on — with
`?1000h` armed, so every pointer move emits escape garbage for the rest of the
session. The plan that introduced default-on capture listed this teardown as
its prerequisite; the default shipped first, which is how the gap reached users.

## The vendored archive defines no C library function

<!-- SPYC-TRAP: vendored-libc-symbols -->
None of spyc's `memset`, `memcpy`, `memmove`, `memcmp` and `strlen` comes from
the vendored libghostty-vt archive, on any shipped target. A global that a
loaded archive member defines takes part in the final link, and Apple's `ld`
binds an undefined symbol to it before libSystem, weak or not; a static musl
link takes it over musl's. So any C library function left global in the archive
replaces the platform's for all of spyc. Where each one comes from instead, in
the release builds of `cd413b07`:

| target | `memset` | `memcpy` | `memmove` | `memcmp` | `strlen` | checked by |
|---|---|---|---|---|---|---|
| macOS, arm64 | libSystem | libSystem | libSystem | libSystem | libSystem | `nm -m`: each is `(undefined) external ... (from libSystem)` |
| `x86_64-unknown-linux-musl` | musl | `compiler_rt` | `compiler_rt` | musl | musl | each function's bytes in spyc compared with the objects the linker had |
| `aarch64-unknown-linux-musl` | musl | `compiler_rt` | `compiler_rt` | musl | musl | the same |
| `x86_64-unknown-linux-gnu` | glibc | glibc | glibc | glibc | glibc | `nm -D`: each is an import, `memset@GLIBC_2.2.5` |

No release ships `x86_64-unknown-linux-gnu`; it is what `cargo install` builds
on glibc Linux, and what CI tests. That binary also defines `ceilf`, `floorf`,
`fma`, `fmaf`, `fmodf` and `roundf` as weak globals. They are Rust's own
`compiler_builtins`, the same size as the copies in the toolchain's rlib, not the
archive's.

On the musl targets, "musl" and "`compiler_rt`" are Zig's: `release.yml` links
them with `cargo zigbuild` and Zig 0.14.0, which adds its own musl `libc.a`
and `compiler_rt`. That `libc.a` has no `memcpy` or `memmove` (`llvm-ar x` reports
`'memcpy.o' was not found`), so those two come from `compiler_rt`.
On `aarch64-unknown-linux-musl`, ghostty's own `memset` is also in the binary,
as a local symbol only ghostty's code calls. #1148 has the byte comparison.

**Changing the Zig version in `release.yml` changes which routines the musl
binaries use, so benchmark before bumping it.** Zig 0.17.1's
`lib/zig/c/string.zig` takes all five from `compiler_rt` for musl (lines 9 to
13 and 31):

```zig
        // memcpy implemented in compiler_rt
        // memmove implemented in compiler_rt
        // memset implemented in compiler_rt
        // memcmp implemented in compiler_rt
        // strlen is in compiler_rt
```

The archive has had two sources of them, and keeping both out depends on the
ghostty pin and on the vendoring recipe:

- **Zig's `compiler_rt.o`**, which defines the string, maths and
  stack-protector functions. ghostty's own `libsystem_override.sh` localizes
  them, but only when the build host is Darwin, and spyc builds its archives on
  Linux. ghostty does not support cross-compiling to Darwin: "We don't support
  cross-compiling to Darwin" (`src/build/SharedDeps.zig`, line 182, at ghostty
  `f08437b7956abdefa0d6e0431c495303a7009069`). `scripts/unexport-libc.py` makes
  the ones in `vendor/LIBC_SYMBOLS` local with LLVM 20's `llvm-objcopy` during
  vendoring instead.
- **ghostty's own `memset`** (`quirks_memset.zig`), exported weak beside
  compiler_rt's. Zig 0.16 and later write a weak `@export` to Mach-O as an
  ordinary symbol (an LLVM alias the Mach-O writer emits without its weak flag,
  llvm/llvm-project#229283), so up to libghostty-vt 1.0.0 the archive defined
  `memset` twice, `ld` warned of a duplicate, and spyc ran compiler_rt's
  byte-at-a-time copy. ghostty stopped exporting it on Darwin in `9899c07`,
  first in `vt-1.0.1`; it still does on `aarch64-unknown-linux-musl`, where the
  recipe localizes it like compiler_rt's (`unexport-libc.py --listed-only`).

A pin before `9899c07`, a ghostty that exports another C library function, or
a recipe that skips the localization brings one back.
`scripts/check-libsystem-binding.sh` checks a macOS binary against
`vendor/LIBC_SYMBOLS`: `tests/libsystem_binding.rs` runs it on the test build,
and the release workflow on the macOS tarball before
upload. `scripts/check-linux-libc-binding.sh` checks a glibc Linux binary the
same way, allowing only `compiler_builtins`' own copies, and
`tests/libc_binding.rs` runs it on CI's test build. Neither check can apply to a
static musl binary, which defines every C library function itself. `scripts/test_vendored_archives.py` checks the committed archives, and
the vendored-archives job the ones it rebuilds. The evidence, with the commands that reproduce it, is in
[`spikes/zig-macho-weak-export/`](spikes/zig-macho-weak-export/README.md).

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
on macOS (`docs/drafts/PANE_JAR_SPIKE.md`): with a loop closing socketpairs in
the background, every upgrade failed in 10 runs of 10 without it and none in 10
with it. `tests/jar_process.rs`'s
`an_upgrade_survives_unix_sockets_closing_elsewhere` runs that loop, and is
the test to run on a Mac before touching the handover.

## spyc upgrades its jars one at a time, between turns

A jar replaces its binary only when spyc asks (R33), and spyc asks only for its
own build: the store entry it starts jars from (`app::jar_upgrades`). An
upgrade has no rollback, so spyc takes one tab at a time, the first proving the
step before any other is touched, and never one whose agent is mid-turn
(working, blocked or waiting) or whose jar is still starting. Each look asks
the jar what it runs first, and confirms after an upgrade that it runs this
build. A busy refusal (no safe point in time) is asked again after 10 s, 30 s
and 90 s, then left for the next start; a rejected or failed upgrade stops
upgrades for the session, since the next would meet the same binary. spyc
waits for an answer past `spyc_jar::limits::UPGRADE_AT_MOST`, the sum of the
jar's deadlines on the way to one, by 10 s for the steps that have none (the
binary's copy, the `exec`, the new image's resume): `UPGRADE_WAIT`, asserted
when it compiles. A requester that gives up sooner reports a failed upgrade
that then succeeds. The
connection's own threads keep pinging and taking output while it waits.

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

<!-- SPYC-TRAP: jar-gone-on-evidence -->
spyc reads the lock before it connects (`place::socket_state`), and only a
free lock makes a socket gone: the sweep removes it with its token and lock
file, and a tab's new jar may take its place. The sessions directory is swept
the same way. A held lock is a live jar, however busy. With no lock file to read, a jar that accepts a non-blocking
connection at once is live, and anything else is unknown, which is never
removed, since a token deleted by mistake can't be undone. The connect never
blocks: on Linux a blocking connect to a full backlog waits for ever.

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
is judged by the same rule (#2225): a spyc of this host, by its own word
(`owner_spyc`), whose pid no process here has is gone, whatever instance
the word names, so a restore takes
the jar back once the jar reads that spyc's close, never leaving it to a
copy. The pid a jar gives with no word may be another host's, over an ssh
forward, and is never judged gone. Nor, where no process here has it, does it
say another spyc has the jar: a spyc that dies before its jar has read its
word leaves one like it. So the judge of a saved session counts that jar as
one that hasn't answered (`Owned::Unanswered`) and asks it again. If the
asking ends with no more said, the jar is left alone, neither taken nor its
program started.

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
socket replaces it. The ten seconds decide only when an unnamed socket goes,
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

That is bounded by the prune (`prune_old`), which ranks every session file
by its write time alone, never by what it holds
(`session-prune-by-last-save`): a save prunes on the loop thread, which
reads no file to rank it. A file the parse refuses goes after
`MAX_SESSIONS` later saves, as any file does. One dated ahead of the clock
outlives newer saves until the clock passes its date or later saves outrank
it (#2116), and every sweep meanwhile keeps every gone jar: that fails safe,
only gone jars' files pile up. With no save at all, nothing prunes a bad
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

<!-- SPYC-TRAP: jar-lock-outlives-its-connections -->
A connection that ends is judged by `place::state_after_end`, not by one
reading of the lock. An ending process's descriptors close in the kernel's
order, and macOS closes them from the highest down: a jar's connections,
accepted late, close before the lock it took first. A spyc that reads the lock
as its connection ends can find a dead jar's lock still held (a probe: 3 of
1,000 rounds, 0 with the descriptors' order swapped) and leave the tab
`[detached]` with no jar behind it (#1366). So a held lock is read again
until it is free or the jar describes itself, which only a live jar can. The
wait outlasts the longest a live jar answers nothing (`ENDED_LOCK_WAIT`), and
a lock still held then is `Live`, as it says.

A session's token is forgotten by whichever spyc sees its jar end (the 3.0
review, E7): the session's own spyc as it quits for good or lets its session
go, `spyc shutdown` once the session has ended, `spyc attach` when the session
has ended on evidence, and the sweep above. A token kept for a gone session is
what a socket planted under its name would collect. "Ended" is decided on
evidence only, as the trap above says (`session::gone_on_evidence`): the jar's
lock free, or the jar holding only its spyc's exit, or, with nothing left of
the jar (a jar ends by removing its socket and lock, and a logout or reboot may
empty the runtime directory), the spyc the session's newest saved file names,
gone by its start time; `spyc attach` also checks the spyc it attached to, by
its pid and start time. A socket file a cleaner removed, its lock held, is a
running session. A session no file speaks for keeps its token.

## A control request carries the session's token

Every process of the user reaches spyc's MCP socket, a hosted agent's shell
included, and three of its methods act on the whole session: `spyc/shutdown`
ends spyc and every tab, `spyc/release` lets the session go, and
`spyc/upgrade` hands spyc over to a newer install. Each carries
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
every tab in a jar), so `spyc attach` says a refusal and attaches at once
(H7). Its wait for the new spyc's socket then only bounds the wait.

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
reports it.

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

## A jar's start is marked before the jar runs

<!-- SPYC-TRAP: jar-start-marked-first -->
From the moment a jar binds its socket until the spyc starting it connects,
the jar has no owner, and a new jar describes itself just as one whose owner
went does ("none for 0 s"): version 1's description can't tell them apart.
Another spyc's look for jars no spyc owns (S2c) ran into that window and
offered the starting spyc's new tab as an orphan, where `d` then `Y` would
end it (#1781). So `jar::spawn` writes a mark beside the jar's token
(`jar::start_mark`), the starting spyc's pid and start, before it starts the
jar. A start that fails or panics removes it; one that succeeds keeps it until
a save of that spyc's session lists the jar (#1793), and a spyc that takes a
jar back marks it the same way: a take-back counts as a change its next
autosave writes, though nothing the session lists changed, and a take that
fails removes its mark. The look skips a jar
whose mark names a spyc that still runs, judged as a saved session's spyc is
(`sessions::another_spyc_runs`, `proc_group::saved_exactly`), so a dead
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
discard, an ending, the sweep of its stale socket), or when a spyc takes the
jar back, whose mark takes its place. A start that fails or panics between
starting its jar and making its pane tells that jar to end and forgets it,
token and mark (`jar::start_mark::Unfinished`, #2050): this spyc's own mark
names no other spyc, so the look would offer the jar it had just ended. A jar
the start took back is not its own, and is left running with its token, for
a spyc to offer or take back.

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
or never coming.

## An agent's MCP follows its pane's jar

<!-- SPYC-TRAP: mcp-follows-jar -->
An agent reaches spyc's tools through its MCP proxy, `spyc --mcp`, which
connects to the socket of the spyc that launched the agent (`SPYC_MCP_SOCK`,
named by that spyc's pid). The agent outlives that spyc: its tab runs in a jar,
and after a crash and `spyc -r`, the handover `^d` makes or an upgrade, another
spyc owns the jar. So every spyc records its MCP socket in each pane jar it
owns, as `owner_mcp` (R30a), and the jar forgets it when that spyc goes. A proxy
whose spyc has gone asks its jar, by `SPYC_JAR_SOCKET`, where its owner is now,
connects there, and replays the `initialize` and `initialized` it began with
(`src/mcp/follow.rs`). A request made while no spyc owns the jar waits for one
within its own wait, then gets an error, and the proxy stays for the next. A
request sent to the spyc that went is never sent again, to that spyc or to the
one that takes the pane back (`src/mcp/proxy.rs`, #1989): the spyc that went
may have read it and run it, and a call sent twice runs twice, a second
worktree or a second scope claim. The agent hears that the call's outcome is
unknown and to check before trying it again, as it does for a call whose wait
runs out; only `initialize` goes again, as the follow replays it to every
spyc anyway. Never "try again" for a call that may have run. One lost
request is known not to have run (#2107): the spyc a pane left by `:detach
project` or `:detach tab`, or that let its jar go for `^d`, `:upgrade` or
another spyc's `:attach` (#2155), answers that pane's next request "not run"
(`src/mcp/moved.rs`) before it closes, never a request it ran and never a
notification, and the proxy sends exactly that request on, once, to the spyc
it follows to, so the agent reads that spyc's answer and no error. It answers
so from the moment the move starts, while the moved session's jar starts and
before it lets the pane's jar go, so no call reaches it as the pane's own
then; when that jar doesn't start, it answers the pane again (#2037). The jar can
still name the spyc the pane left as the proxy follows, while that spyc lets
the jar go, so that spyc answers an `initialize` naming the pane "not run"
too, rather than binding it by its cwd, and the proxy asks the jar again until
a spyc takes the replay, within the request's wait; when the wait runs out,
the agent reads "not run", and the request has run nowhere. With no answered
`initialize` to replay, as for a proxy that starts while its pane moves, the
agent's own `initialize` is what the follow sends to bind, so a spyc that
refuses it is passed by the same way, each try after a new look at the jar.
An `initialize` whose wait ran out is replayed as an answered one is, since
its spyc may answer it late and bind the session (#2235).
The agent's cancel is read as it comes, while the proxy follows, so a request
the agent cancels then, a held one or one that waits for a spyc to take the
pane (#2132), is never sent on, nor answered. A request the
spyc it went on to answers "not run" too goes no further: that answer is the
agent's. Any other error is the agent's answer as it came. The answer's code,
`-31001`, is outside the range JSON-RPC reserves (`-32768` to `-32000`),
which no JSON-RPC or MCP specification assigns: MCP takes codes from that
range for itself (`-32002` was its "resource not found") and leaves
`-32000` to `-32019` to each server with its own meaning, so another
server's error could carry any of them. The proxy holds a request only on
that code with `"spyc/notRun": true` in the error's `data`, so another
server's error with the same number is the agent's answer at once. The
status hooks and the statusline forward (`spyc --statusline`) ask the jar
first too. A proxy that ended with its first spyc left
the agent without spyc's tools for the rest of its session, and nothing said
so: the agent's own tool calls just failed.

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

<!-- SPYC-TRAP: takeover-signals-the-client-now -->
`spyc attach` takes a session over from the terminal attached to it by
sending that terminal's client SIGTERM (`src/pane/jar/attach.rs`). The pid is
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

<!-- SPYC-TRAP: handover-ready-before-release -->
`^d` in a plain spyc and `:upgrade` (`src/app/detach.rs`) do the same before
they let a jar go: the session is saved as no running spyc's, synced to disk
and with each tab's last status report, and for `^d` the session's own jar is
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
session from (`--handed-over-by`, `TOOK_OVER_FROM` in `pane::jar::take`) for
its whole life: a jar whose owner has that pid is waited for, on the jar's
word, rather than named as another spyc's. Once that spyc has gone, this
matters only if its pid comes back as another spyc's that owns a jar, and
then the tab waits instead of saying who owns it. The spyc a `:detach` leaves
runs on, and owns a moved jar again only through an `:attach`, which has the
moved spyc let its jars go first.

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
for nothing. Every start in a sessions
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
them. A `^d` trying another name writes that name's log from what the session
holds, which the spyc in its jar reads back; when the try fails, what it noted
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
and no clock gives that connection up; a clock only paces the tries. The spyc a `^d` starts restores the save that `^d` made, by its id
(`--handed-over-session`), not the newest under the name, which the other
`^d` saved under too. Nothing reports a wrong answer here: each spyc
believes it has detached.

Both orders are checked by crashing spyc, not by reading the code: a debug
build ends itself with `SIGKILL` at a named point after each write and each
jar let go in these handovers when `SPYC_HANDOVER_FAULT` names it
(`src/handover_fault.rs`, which lists the points). `tests/handover_faults.rs`
crashes spyc at every point and finds each program still in its jar, none
started twice, and the session back on the same jars by `spyc -r`, or by the
spyc in the session's own jar. A guard keeps a new write or release from going
in without a point.

## A pane in a jar

<!-- SPYC-TRAP: jar-or-nothing -->
With `[pane] jars` on, a pane tab's program runs in a `spyc-jar`
(`src/pane/jar/`), whose socket stands in for the PTY master and the child:
`PtyHost` drives it through `portable-pty`'s traits, as it drives a local
program. So do a task's and a `!` capture's; an overlay runs on a PTY of
spyc's own. Jars are on by default, and `[pane] jars = false` is spyc without them:
every program on a PTY of spyc's, ending with it. Every build reads the
setting alike: nothing decides what a build does by its version
(`src/version_guard.rs`).

- **A program runs in its jar or not at all** (the owner's decision of
  2026-11-15). A jar that can't be started, ends before it answers (one that
  doesn't speak spyc's wire version exits with 75 first), doesn't answer
  while it holds the program, or would sit in a directory others can reach
  fails the tab, which says which and ends `[not started]`. Running the program another way made a tab that looked
  like any other and died with spyc, and kept two ways of hosting a pane
  alive. `jar::spawn` returns a jar or an error, and
  `with_jars_on_no_path_launches_the_program_outside_its_jar` holds
  `PtyHost::spawn` to one launch on a PTY of spyc's own, a start with no jar
  asked for, and `no_start_with_a_record_reaches_a_pty_around_its_jar` holds
  `src/app` to those starts: an overlay, and a tab or capture with jars off.
- **No usable jar is the user's call** (the owner's decision of 2026-11-16,
  `src/app/jarless.rs`). A `spyc-jar` missing from beside spyc, one that
  can't run, one of another build, or one that doesn't speak spyc's wire
  version fails the tab with `jar::NoUsableJar`: it ends `[not started]`,
  saying to check spyc's installation, and spyc offers once a session, in a
  pop-up, to run tabs without jars. Taken, each such tab starts again on a
  PTY of spyc's, and so does every tab after until spyc quits; declined,
  they stay `[not started]`. A restored tab whose jar may still run is never
  started that way, since its program would run twice. Unit tests start
  with jars off (`jar::BY_DEFAULT`), so none starts a jar in the
  user's own runtime directory.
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
- **A `!` capture runs in a jar too** (S2c, `src/app/capture_starts.rs`),
  started off the loop as a tab's is: the capture opens on a stand-in host
  that prints nothing, and the jar's host takes its place when it lands, in
  the capture or in the task it was sent to meanwhile (each keeps the
  start's id until then); one closed meanwhile ends the host that lands. Its
  jar keeps the program's output and exit until an owner collects them (the
  start's exit linger, `spyc_jar::cli::UNTIL_READ`): with spyc there, the
  jar ends as spyc acknowledges the exit, which it does as it reads it;
  after a crash, the jar waits for a spyc to read it. No usable jar fails
  the capture with why, and offers to run without jars.
- **`spyc -r` takes captures and tasks back** (S2c,
  `src/app/jarred_tasks.rs`). A save records each capture or background
  task whose program runs in a jar and hasn't ended (the manifest's
  `tasks`), and counts it as something to restore. A quit saves before it
  ends them, so that a crash part-way finds them listed, then takes each one
  it ended out of the file (`sessions::forget_tasks`); one whose program may
  run on stays. A restore of a session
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
  doesn't hold it (#2037). The look asks each such spyc on its MCP socket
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
  the session's taker, whose restore takes the jar back (#2325). A restore
  that keeps such a tab saves the session at once, through the autosave's
  own save and in the same loop step, before it sets the flash that says it
  kept the jar, and so before that spyc draws it or answers any look's
  `spyc/holds` (#2340). Until then only the crashed spyc's record names
  the jar, so a look elsewhere offers it if it answers: the window left runs
  from the restore's ask that found the jar silent to that save. For a
  take-over, and a restore that asks on the loop, that is the hop of the
  asks' result to the loop (none when the restore asks on the loop) and the
  restore's work before its save, and no debounce or clock widens it. A
  `spyc -r` pick acts on what the jars said when its picker opened, so for
  a pick the window starts at the picker's ask and runs as long as the
  picker stays open (#2380). So `d`'s `Y` asks again before it ends
  anything: it reads the saved sessions again and asks each running spyc
  whose session lists the jar, as the look does, and leaves running a jar
  one of them holds, by its answer or its silence, saying which, the
  jars asked side by side. A `Y` answered before the pick, or between the
  pick and its save, still ends the jar: a listing in an open picker is not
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
  take-over and any restore that acts on an earlier ask make it too. A restore that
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
  `[detached]` and stays in the file, so a record names every tab whose jar
  may still run (the refuter's round 9). A take-over waits for its jars in
  the picker, its one row, as a pick does: a modal pager, so no tab is
  opened meanwhile that the restore, which replaces the project's tabs,
  would end. Closing it drops the take-over and says so; the record is this
  spyc's already, so `spyc -r` restores it once this spyc has quit. The
  restore's message names only what was found: a running pid, a session jar
  running its spyc, or a jar another process owns.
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
  another spyc or with no token here, leaves the tab `[detached]` with
  nothing started in its place. Any other start but a restart's is refused at once
  when the tab's jar says its program runs. When the jar says its program
  has ended, or doesn't answer, the start waits up to 20 seconds for it to
  go, and otherwise the tab doesn't open.

<!-- SPYC-TRAP: jar-never-twice -->
- **Every start whose record names a jar asks that jar first** (review 3.0,
  C1 and C2). The invariant above was once kept call site by call site, and
  the sites without the check (a restore with jars off, `^a R` on a detached
  tab, a restored tab whose id a live tab held) each ran a program twice. Now
  a tab's start carries the jar its record names (a restored tab's saved one,
  the one a restart replaces) to `jar::held`, which asks the jar's lock, and
  `PtyHost::spawn` asks it again before any program reaches a PTY of spyc's.
  The lock is asked before the socket file: a cleaner can delete a live
  jar's socket, which the jar binds again, and a held lock still says it runs.
  A held jar is taken back, or, for a restart, has its program ended through
  it and is seen to go before anything starts; with jars off, a restored tab
  whose jar runs is left `[detached]`, its screen saying why and what to do.
  A retake waits on the jar, never on one welcome's clock: it closes the
  tab's old connection first, asks again while the jar is silent, and waits
  for the jar to say a connection of this spyc's has gone (P1). Only a jar
  another spyc owns, or one this spyc has no token for, leaves the tab
  detached, and `^a R` there is refused, naming the owner, whom it asks the
  jar for at that moment. Guarded by
  `with_jars_on_no_path_launches_the_program_outside_its_jar` and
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
  `a_program_whose_first_thread_has_ended_runs_while_another_does`. Such a tab is left `[detached]`, and `^a R` on it tries the
  take-back again once the jar answers.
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
  A tab's saved jar and program change in one step (#1869): each saved tab
  says what its save knew of its program (`SavedTab::program_state`): it
  runs, was told to end, ended, or a start in its place was in flight, the jar
  fields then naming what that start replaced. A restore of a save taken
  mid-start takes the start's own jar back first, and nothing else names what
  it may have started, so it starts nothing (`Earlier::of_saved`). Only a
  file written before the field, which leaves it out, restores a tab naming
  nothing as one that had no program.
  A start names only what it starts (#1792, the owner's option 1, after
  refuter round 4b's second round found a failed or detached start naming
  the program it replaced): once `start_program` has found the tab's program
  ended, it makes the tab forget it, then spawns (`earlier::Forget`, which the
  tab's stand-in and a save read), and only the start's welcome (`jar::connect`) or its
  spawn's pid names one, guarded by
  `only_a_welcome_or_a_spawns_pid_names_a_tabs_program`. A failed start, a
  start left `[detached]` and a crash mid-start each leave the tab
  `Unknown`, keeping the jar the start asked for, and a restart of it
  refuses, naming that jar and `^a x`. Only the spawn's own error, the OS
  having made no process (a failed spawn reaps the child it forked), says
  nothing ran, and that tab reads `None` (the owner's (B)):
  `Forget::nothing_ran`, written once, at that error.
  A start refused beside the tab's program, or what it left, started nothing,
  so its stand-in looks on for that program (`JarFacts::looks_for`, #1910),
  and a save names it: the tab starts once that has gone, judged by pid and
  exact start as any start judges it, never by a clock. Only a look that has
  just found something of the program running sets it, since then no start has
  gone ahead in the tab's place since; it is kept apart from the program the
  tab runs, which a welcome or a spawn's pid alone names. A tab `spyc -r`
  leaves beside its saved program looks on the same way, naming no pid; one
  whose save was taken mid-start doesn't, as that start replaced the program
  the save names; nor does one left to a jar that runs, which may run a
  program started since the save. Guarded by
  `a_restart_refused_beside_a_survivor_starts_once_it_has_gone`,
  `a_tab_restored_beside_a_survivor_starts_once_it_has_gone`,
  `a_tab_restored_from_a_mid_start_save_beside_a_survivor_never_restarts` and
  `a_tab_left_to_its_running_jar_never_restarts_by_its_saves_program`.
  A start that failed before it looked (its jar had no place, its worker
  panicked) saw nothing end and started nothing, so its stand-in keeps what
  the start had to look for (`PtyHost::keep_earlier`, #2494): the program,
  which the next start and a save then name, or, where nothing named one, that
  nothing does, so the next start refuses as this one would have. A start that
  saw the program end, or found nothing of it left, with no kill of its own
  sent, and then failed leaves nothing (`Forget::saw_its_end`). One that
  failed once its kill had gone, as a live tab's `^a R` whose new jar can't start does, leaves the tab
  told to end, its end unseen, even where it saw that end (`failed_start` makes
  its error `ToldToEnd`): with the old jar gone, that tab can't be restarted.
  A start whose jar ran as the start asked it leaves no name, for the reason
  above. Guarded by
  `a_restart_after_a_restore_that_failed_first_looks_for_the_program` and the
  tests beside it.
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
  `[detached]`, naming the kind, its program running on, and `^a R` ends the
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
  before anything starts. A restart that refuses drops the connection as a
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
  `[jar lost]`, and a second restart refuses while what the program left
  outlives the jar, as any lost jar's does (#1582), or, knowing no program,
  refuses outright. Guarded by
  `a_restart_after_a_kill_whose_end_wasnt_seen_starts_no_second_copy`.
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
  A restored tab left `[detached]` keeps that program as it lands, so once
  its jar dies, `^a R` and `:hooks on!` look at the jar as it is, not at
  the label, and refuse while what the program left outlives it (D8).
  Guarded by `r_hooks_and_x_on_a_detached_tab_whose_jar_died_act_on_the_jar_not_its_label`.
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
  A refusal names less than it counts (#2048). It counts every process
  under the program's session and group ids that started no earlier than
  the program, but names one, with the `kill` that ends it, only while the
  program itself runs at its pid as saved, judged by its start
  (`proc_group::Left::tied`): no group or session id can be another's while
  its leader holds the pid. Once the program has gone, a later process that
  took its pid as its group's leader, left a member and ended reads just as
  the program's own leftover would, so a restart refuses beside either and
  names no pid. A screen is written once, so it names no pid at all: a
  restored `[detached]` tab says its program outlived its jar, and only
  while what runs is tied to it; untied, it says what runs can't be tied
  to the program. Guarded by
  `what_runs_is_named_only_while_the_program_itself_runs_as_saved`,
  `a_later_group_on_a_gone_programs_pid_is_refused_beside_and_never_named`,
  `a_restored_tabs_screen_offers_no_kill_once_its_program_has_ended` and
  `a_restore_after_the_program_has_gone_never_says_it_ran_on`.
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
  holds included (`Shared::drop_input`). Both happen under the state's
  lock, in the step the lease goes in, so the next owner finds the queue
  empty (#2458); and each message only an owner may send looks at the lease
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
  close-on-exec from the first. Known gaps: an upgrade's first validation
  runs its validator while the acceptor runs, and the validator, gone once
  it answers, can hold a connection taken in that moment until then.
  `a_program_never_starts_while_its_jar_takes_a_connection` holds it.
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
  its `replay`; the jar takes one past its newest byte as that byte. A tab
  taken back replays from its snapshot, and acknowledges what comes.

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
  `SIGSTOP` can't be ignored. A tab without a jar keeps a gap (#1612
  removes it): spyc's own PTY start resets `SIGHUP`, `SIGINT`, `SIGQUIT`,
  `SIGTERM`, `SIGCHLD` and `SIGALRM` and empties the mask, so `nohup`
  isn't its case, but every jarless program runs with `SIGTTOU` ignored,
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
  the program's session that holds the slave (`life::deliver_to_leftovers`,
  read from `/proc`). `a_program_that_leaves_a_process_on_its_terminal_is_reported_ended`.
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
  runs. What keeps a timeout is a deadline it can name: an owner's lease, a
  lookup's question, the reaper's linger, and the acceptor's look at
  its socket's path, once a minute (a cleaner of `$TMPDIR` works in days,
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
  `spyc-jar build-info` to check it is this build's, given a minute: macOS
  scans a new executable's first run behind every other new one, which under
  load takes seconds, and a slow answer is not a broken install. Never the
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
- **A replayed query goes unanswered** (R15a). Until the replayed tail has
  been handed to the pane, and half a second after, the terminal's answers
  are dropped: they'd answer what the program asked before the crash.

## A jarred tab starts off the loop

<!-- SPYC-TRAP: jar-off-the-loop -->
Starting a tab's jar, or taking a restored tab's back, waits on the jar: the
store's check of this session's first jar (up to 60 s a `build-info` run, and
it may run two), a new binary's first run, the 30 s a jar holds its program,
an upgrade it's parked in (up to 15 s).
None of that may freeze the loop (finding 5), so `app::pane_starts` opens the
tab at once on a stand-in pane that says it's starting, launches the real pane
on a worker, and puts it in the stand-in's place when it lands. Only that
worker makes a jar's `Spec`, which is what makes a launch wait on a jar, and
`only_a_worker_asks_for_a_tabs_jar` holds every module outside `src/pane` to
that.

- **What's typed into a starting tab is dropped.** No program runs to read
  it, and keys held back would reach a program that has since drawn a prompt
  they weren't typed for.
- **A tab that never started says why.** Its stand-in ends `[not started]`
  with the error on its screen, and `^a R` starts it again, unless the tab had
  a program whose end wasn't seen (`jar-never-twice`).
- **A tab closed or restarted while it starts takes nothing.** A landing is
  matched to its tab by id, and `^a R` gives the tab a new one, so the pane
  that lands for a tab no longer there is ended at once, its program with it.
- **A restore's `/resume` waits for the pane.** Whether the program was taken
  back is known only when the pane lands: one taken back, or left to another
  spyc, gets none; one started afresh gets it once its banner settles.
- **A tab whose jar ended its lease is taken back** (S2b, decision G). A spyc
  stopped past the jar's deadline finds its connection ended with the jar
  still holding the program; the tab stays `[detached]` on a stand-in while
  the same worker takes the jar back, and the pane starts from the jar's
  snapshot and replay, losing nothing the ring held. Only a tab whose own
  link lapsed is retaken (`Pane::lease_lapsed`): one detached because another
  spyc owns its jar has no link, so it never loops. A retake never starts the
  program afresh: a jar gone by then ends the tab `[jar lost]`, and the lapsed
  pane's link is severed before it's ended, so ending it signals nothing.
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
  shell read the first.
- **A wake made before the loop runs reaches it once it does.** `[pane] tabs`
  open before `run()` installs the loop's channel, so a wake made then reads
  `Runtime::loop_wake`, which `run()` fills, rather than doing nothing for
  good.

## A jarred program's signals go through its jar

<!-- SPYC-TRAP: jar-signals-through-the-jar -->
The pid a jar reports is its program's when the jar says so, and only the jar
knows when that stops being true: after the exit is recorded the kernel may
give it to anyone. So `PtyHost` sends every signal for a jarred program, the
shutdown's `TERM` and `KILL`, a drop's `KILL` (none in a panic: below),
`^z`'s `STOP` and `CONT`, and
a task's and a `!` capture's (`:pause`, `:resume`, `^C`, `^\`, and the
`CONT` that `:fg` and `:task-to-pane` give a paused task), as a frame to its
jar, and never to the pid (finding 10, the 3.0 review's E3). Nothing in
`src/app` signals a number: it asks the host (`PtyHost::signal`,
`PtyHost::signal_foreground`). The jar delivers an interrupt to its PTY's
foreground group, as a terminal's `^C` would, and a kill to that group and its
program's: a capture's `zsh -i -c` runs its command as a job of its own, which
a byte would not interrupt in raw mode and its shell's hangup need not end.
The jar reads the group from the PTY it holds, so it is always one of the
program's session. A host whose jar has gone signals nothing. The pid stays
for reading what the process is doing. A signal sent to
it directly passes every test where the pid is still the program's, and kills
a bystander the day it isn't: `pane::jar::tests::every_signal_goes_through_the_jar`
gives the jar a bystander's pid to report, and
`app::harness_tests::jar_signals` does the same for each task and capture
key, beside a guard that lists the only places spyc signals a process by its
number.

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
it started the jar, also forgets the jar, its token and its start's mark
(`jar::start_mark::Unfinished`, #2050): its own spyc's look would otherwise
offer it as a jar no spyc owns once the jar had let its owner go. That start had
run, so its tab names no program (#1792): `^a R` refuses on it, saying so,
and `^a x` closes it.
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
(`ReaderHandle::let_go`) rather than wait on it until a `SIGHUP`. `tests/handover_faults/terminal_close.rs` closes
a plain spyc's terminal while its session's leader holds the `SIGHUP` back.

<!-- SPYC-TRAP: lost-terminal-writes-nowhere -->
A lost terminal is a normal end over SSH (#2243), so spyc ends it quietly:
exit status 1, every jar kept, no crash report. A closed terminal fails every
write with `EIO`, and Rust's `eprintln!` and `println!` panic on a failed
write: ratatui's `Terminal` drop prints "Failed to show the cursor", and
`finish` printed its own lines, so spyc panicked after the loop, and the
panic hook's crash report printed too, a panic inside the hook, which aborts
(134 and a core on Linux). So once the loop ends on `TerminalLost`,
`stderr_capture::without_terminal` points fd 1 at `/dev/null` and fd 2 at
the run's log (`/dev/null` with none) before anything else prints, and
`crash_report::report` drops its writes' errors. A print added to that end
before the redirect brings the abort back.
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
`a_restart_that_panics_on_its_worker_leaves_no_second_copy`, `tui.start`);
`a_quit_ends_every_tabs_program` is the control, with
`tests/handover_faults/quit_tasks.rs` for the tasks and the capture.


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

The callback fires inside `ghostty_terminal_vt_write`, on the parser worker,
with the engine lock held, so it only buffers (64 KiB at most). The worker takes
the buffer, releases the lock, and queues it on the pty's input writer as a
second producer beside the keyboard. That queue never blocks and shares input's
8 MiB limit, so a child that never reads its input can't stall the worker.
Replies go out even while a synchronized update holds the output: a child may
wait on one before it closes the update.

## Programs reporting their own status

A program can say what it is doing with OSC 7501 (Superlogical's Program Status
Protocol: `idle`, `working`, `done`, `blocked`, `error`, `clear`), and Claude
Code, Codex and agy do ([#927](https://github.com/Tripstack-Corp/spyc/issues/927)).
The pinned libghostty-vt parses it and hands each report to a callback
(`GHOSTTY_TERMINAL_OPT_PROGRAM_STATUS`), so spyc scans no bytes of its own: a
scanner ahead of the engine would have to track every string state the engine
already tracks, and a report inside a DCS or split across reads is exactly where
two parsers disagree. While the callback is set the engine also answers the
`OSC 7501 ; ?` support query, and the reply allowlist lets that answer through.
The shell's prompt starts (OSC 133) come the same way, through
`GHOSTTY_TERMINAL_OPT_SEMANTIC_PROMPT`.

Both callbacks only buffer, into the same sink as the replies (256 events, the
oldest dropped), keeping a report's id, state, kind and app and never its title
or message: untrusted text nothing shows. The loop takes the events when it
drains the pane, and each tab keeps them as records by the rules the header
gives (`pane::tabs::program_status`): a report replaces its record, a `clear`
takes the nested ones with it, a prompt start ends `working`, `blocked` and
`idle`, and `done` and `error` stay until the user's settling keystroke. The most
urgent record ranks below a live `report_status` and above the screen scrape
(`App::effective_activity`); a tab running no agent spyc knows shows it alone.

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
off now, drop the question and the wait. A confirmed file-pipe waits in the
same queue, and a tab taken back again hands what it held, through its
stand-in, to the next pane.

Key repeats and releases (flag 2) take three steps. spyc pushes
disambiguation on the host terminal, and the loop-bottom reconcile
`settle_key_event_types` adds repeats and releases to that entry
(`CSI = 3 ; 1 u`) only while the active tab or an open top overlay holds a
program that pushed flag 2, whatever has focus, so the host sends spyc no
releases otherwise. A release reaching the
loop skips `handle_key` and the redraw: `handle_key_release` sends it where its
press would have gone (the pane in front, never spyc's own prefix, `^z`, a
stopped tab or the last key of a chord that focused the pane) as its own
`PaneInput::KeyRelease`, which nothing that reads typed keys mistakes for one.
`Pane::send_key` drops a release that isn't kitty-encoded: legacy keys have no
release, and sending one would type the key again.

## Git: 100% in-process gix

Production git is entirely in-process via `gix` (gitoxide) — status,
diff/show/blame models, worktrees, discovery. **No `git` subprocess
in production code**, and that's enforced: the
`no_subprocess_git_in_production` guard test in `src/git/mod.rs`
asserts zero `git`-binary spawns outside test fixtures. `src/git/` is
the single boundary owning every git operation (pure infra: paths in,
owned `Send` data out — no `App`, no ratatui); heavier model builds
run off-thread via the `pager_stream` seam.

**Hot-path rule:** the 1 Hz git mtime poll reads the cached
`current_gitdir` — no gix repo open on the poll. gix opens only on
chdir into a new repo and on HEAD change.

> Before reworking this refresh/cache machinery, read
> `docs/archive/VSCODE_GIT_STUDY.md` — a comparative study of VSCode's git
> extension (no freshness cache, purely event-driven, re-walk-and-replace
> + a changed-file cap). It's left as a *consideration* that strengthens
> the deferred git-status-owner-thread consolidation, not a committed
> plan.

## Git marker poll: one key function

<!-- SPYC-TRAP: git-poll-key-single-source -->
`git::status::poll_key` is the *only* place the 1 Hz marker poll's
freshness key is computed — `index`'s mtime plus the latest of
`head_ref_mtime` (the HEAD file **and** the resolved branch ref, since a
commit moves only the ref) and the shared `config` (which decides what
`status` reports — `core.bare = true` makes a dirty tree read clean —
while moving neither).

Both ends of the cache must use it: `refresh_git_state_for` compares the
live key against `git_poll_cache`, and the status walk that fills the
cache (`repo_status_stable`, off-thread) stamps its result with the key
it measured *before* walking. Two key functions that differ by any input
never compare equal, so the poll's short-circuit never fires and spyc
dispatches a full repo status walk **every second, forever** — silent
except for the CPU, since the markers it produces are correct.

That is not hypothetical: the config fold once lived only on the poll
side, so any repo whose `.git/config` was newer than its branch ref
(one `.git/config` write — spyc's own merge-driver install among them —
poisons every worktree sharing it) re-walked at 1 Hz for the life of the
session. A `:why-git` dump showed it as `generation: 3879` on the
affected column against `7` on a healthy one.

`:why-git`'s `on-disk` line calls the same fn, so the dump can't drift
from the mechanism it exists to explain.

## State persistence (XDG)

All persistent state lives under XDG paths (`$XDG_STATE_HOME` or
`~/.local/state/spyc/`):

- `inventory/` — file-backed yank cache; one `<uuid>.json`
  (metadata) + `<uuid>.dat` (content) pair per entry.
- `graveyard/` — soft-delete cache; `<uuid>.json` +
  `<uuid>.tar.zst` pairs, FIFO-pruned at 500 MB.
- `harpoon/` — per-project pinned lists (`<basename>.<hash>.toml`).
- `marks.toml` — vi-style `m{a-z}` marks.
- `history` / `pane_history` — plain-text prompt history files
  (one entry per line).
- `frecency.json` — directory frecency scores for the `J` jump.
- `pager_positions.json` — persisted pager scroll offsets (LRU).
- `sessions/<epoch-ms>.json` — recovery manifests, written at quit and by the
  debounced autosave: one per spyc process, holding every open project's
  columns (column `a`'s directory included), split, pane and tabs, plus the
  writer's pid and start time (#99). A file without a `version` is a version 1
  session and reads as a manifest with one project. Every path is written as
  its text, with U+FFFD for a byte that isn't UTF-8, and a path that isn't
  UTF-8 also as its exact bytes in `<field>_bytes` beside it, which a reader
  takes over the text and a 3.0 spyc ignores (#1720): no path fails a save.
  Every save syncs the new file before it is renamed over the last and the
  directory after (`private::write_synced`, #2101), so a power cut leaves the
  last save or this one, never an empty file. The autosave does so on a worker
  ("Session saves reach the disk in order"). The other files here are renamed
  into place unsynced.
- `mcp-<pid>.sock` — PID-scoped MCP socket.
- `.spyc-context-<pid>-<project>.json` — the MCP context, one per open
  project (#99): that project's focused column's state and its root,
  which the read tools validate a `root` argument against. It lives here,
  not in the working directory, so its path never moves with the root
  (#523).
- `mcp-<pid>.root` — the root sidecar: the directories that spyc is
  rooted at, one per line and one per open project (each project's
  `start_dir`, which `spyc -r` moves). It is stdio discovery's only
  record of where a spyc is rooted, and it is owner-private, so nothing
  an attacker can plant in a cloned repo takes part. Written at socket
  start, rewritten when a root moves, removed on cleanup; a crashed
  spyc's is swept at the next start.
- `jar-tokens/`, `jar-token-owners/` — each jar's token, and the process
  table of the spyc that wrote it.
- `jar-bin/` — the store of jar binaries.
- `session-names/` — the name a session goes by since its `:name`.
- `boot/` — the first boot time read in each boot, which starts count from.
- `edits/` — editors' private copies of archive members.
- `events/`, `stderr/`, `crash/` — the event logs, each run's own stderr,
  and the crash reports.
- `spyc-debug-<ts>.log` — `spyc_debug!` output, readable by its owner
  alone; spyc prints its path at startup.

Configuration lives at `~/.spycrc.toml` (user), `<cwd>/.spycrc.toml`
(the repo's, wins) and `$XDG_CONFIG_HOME/spyc/projects/<label>.toml`
(the user's for one project, matched by its `home` key, wins over
both; `config::project_file`). All are watched for live reload.
`spyc --print-config` prints a fully-commented default template,
and never writes a file: a `>` onto an existing config would empty it.

The repo's file is **untrusted** (spyc is routinely pointed at
hostile content): its cosmetic/behavioural settings and plain
rebindings are honoured, but *executing* keymap bindings (`unix`
shell commands, `jump`), `[prompts]` and the `[clipboard] command` a
yank runs are dropped — those take effect only from the user's own
files, which live in directories no repo writes to — and a scan
pattern's `url` is kept only when it opens an http(s) page.
Started in `$HOME`, the project file is the user file, read once and
trusted. `[pane]` startup tabs spawn their commands at launch
with no keypress, so a project file's list is held apart
(`pane.project_tabs`) and opens only after the user approves that exact
list (`state::tab_consent`, `app::startup_tabs`); an edited list asks
again. A malformed project list is a warning, not an error, because an
error would skip the rest of the project file. A project file that can't
load is skipped whole, with a warning: it merges into a copy of the config,
kept only if all of it loads, so it can't take the user file with it or leave
half of itself behind. `^R` reload re-reads each
open project's file from its **start directory**, never the browsed one, so
browsing into a hostile tree can't load its rc.

Startup runs a health check that validates inventory / marks /
sessions / graveyard, cleans up orphaned files, and warns on
corrupt JSON.

## Startup-tab consent binds to content

<!-- SPYC-TRAP: startup-tab-consent-content -->
A project `.spycrc.toml`'s startup tabs run only once the user approves
them, and `state::tab_consent` records that approval against the list
itself, not against the project. It stores each tab's `command` and `cwd`,
in order (`Identity`, built by `identity`), and `consent_for` answers
`Allowed` only while the declared list still equals the recorded one. So a
`git pull` that edits the rc raises the prompt again instead of running
the new commands under an old yes, the way `direnv` re-blocks an edited
`.envrc`. `label` is left out on purpose: it changes only what the tab bar
shows.

Load-bearing because the failure is silent. Suppose a `PaneTabConfig`
field is added that changes what runs (an env map, a shell override,
arguments split out of `command`) without also being added to `Identity`.
An approval of one list then covers every list that differs only in that
field. Nothing crashes, and no test fails unless one pins the new field;
`any_change_to_what_runs_asks_again` is the test to extend.

## MCP server

`src/mcp/` runs a JSON-RPC server on a PID-scoped Unix domain
socket so multiple spyc instances coexist. Two transports share
the same dispatch:

- **`spyc --mcp`** (stdio) — what Claude Code spawns. Proxies to
  the live spyc instance via the socket. An agent spyc launched falls back
  to read-only tools in place once its spyc is gone; any other agent gets a
  server with no tools (`mcp::route`).
- **In-process socket listener** — the running spyc accepts
  connections from the stdio proxy.

The agents' MCP `spyc` entry lives in each agent's own user configuration
(see "Agent wiring in user scope" below) and names **no instance**, just
`spyc --mcp`. An agent pane's env carries its spyc's `SPYC_MCP_SOCK` and its
own `SPYC_PANE_ID`, and the proxy connects to that socket, so an agent always
reaches the spyc that launched it, and every spyc on the machine keeps its own
agents (see "The agents' MCP entry names no instance" below). A shell pane
carries both too, so an agent typed into the shell inherits them. An agent
started outside spyc has no pane env and gets a server with no tools and no
instructions: the entry starts in every session of that agent, and a spyc
rooted at `$HOME` would otherwise answer every one. Project-scoped discovery
serves only an agent whose spyc restarted under it and a session codex's
shared daemon started. A report reaching a shell tab that isn't running an
agent is recorded but moves no dot.

**A shell tab's agent is the one in its foreground.** A moment after a shell
tab's output, `shell_agents` looks at the pty's foreground process group: at
most once a second while output streams, and never while the tab is idle. It
lists the group's members (`proc_group`: `libproc` on macOS, `/proc` on Linux)
and matches each one's argv[0], kernel name, or interpreted script against the
agents' binaries; the earliest-started match wins, and printed text plays no
part. `TabInfo::running` records what it found and `TabInfo::agent()` follows
it, so the dot, reports, `^a v` and `^a F` follow the live agent. When the
agent exits, everything the tab learned about it (reports, scrape, session ids,
codex home) is dropped. `^Z` leaves it `backgrounded`, the tab reading as its
shell until `fg`; it is never `suspended`, which would swallow the keys the
shell needs. Restore and restart still bring back the launch command
(`TabInfo::launched_agent()`), so such a tab is saved as its shell, and lookups
that match a session by start time use `agent_epoch_secs()`, the agent's start
rather than the tab's spawn.

Enterprise policies are honoured: a `managed-mcp.json` has exclusive control
of claude's MCP servers, and `managed-settings.json`'s
`deniedMcpServers`/`allowedMcpServers` can forbid spyc's entry.

**Two execution lanes** keep the event loop responsive. *Read* tools
(`get_spyc_context`, `search_*`, `list_worktrees`, `git_status`/`git_log`,
`claim_worktree`/`release_worktree`) run **on the socket thread** off a snapshot
of the context file + the pure `git::`/`fs::` facades — no `App` access, so the
loop never stalls. *Light writable* tools (`navigate_to`, `pick_files`, …) send
an `McpCommand` and run on the **main thread**, replying synchronously. *Heavy
writable* worktree mutations (`create`/`remove`/`clean_worktree`) take a third
path (`src/app/worktree_ops.rs`): validate on the loop, run the gix/graveyard IO
on a **detached worker**, then a tiny main-thread reconcile refreshes the
listing + writes the context before replying — so a multi-worktree archive can't
block render/input. Worktree removal is **safe-by-default** (untracked +
uncommitted content goes to the graveyard; a branch is deleted only if merged),
and a worktree can be **leased** (`claim_worktree` writes git's native lock) so a
second agent's cleanup refuses it.

**A connection is attributed to the pane that opened it, and to that pane's
project (#99).** An agent pane's env carries `SPYC_PANE_ID`; its `spyc --mcp`
proxy reads it once and adds it to the `initialize` it forwards, under
`params._meta["spyc/paneId"]`, beside its cwd under `spyc/cwd`. The connection
thread asks the loop to bind it (`McpCommand::Bind`): to the live tab carrying
that id, in whichever project holds it; else to the open project whose root
holds the cwd; else to the active project. It binds once, for the connection's
lifetime, and never from a tool argument, since a per-call id is one an agent
can forget to send.

A bound connection's reads answer from its project's context file, so
`search_root`, the set a `root` argument is checked against, and every read tool
follow the agent's project rather than the one the user is looking at. Its
driving tools (`navigate_to`, `pick_files`, `set_filter`, `open_worktree`, the
worktree jobs) act on that project too: the loop serves each request inside
`App::in_project` (`app/mcp_routing.rs`), which points every handle at the
caller's project and leaves the user's process cwd, frecency, harpoon menu and
flash alone. Work an off-thread worker does for a project lands there the same
way: the worker's result is tagged at the spawn with the project that asked,
and the drain applies one for another open project through `App::land_in`,
which runs it in that project and shows the user any flash it raises, named
for that project (the user started the work, so its end is news). A result
that would act on the view in front of the user instead (a pipe into the
active pane, an image for the full-screen overlay, a Lua script's requests) is
dropped, and the flash says so. A git view still being built is held on its
project's `ProjectRuntime` instead, and mounts in that project's pager when it
is next in view; a project's pager streams are held there too, so a `:grep` or
transcript left running fills its pager on the user's return. What spyc does
for its tabs in the background (draining output, marking exits, resizing,
sending a restored tab's `/resume`, settling agent status and notifying,
pinning codex sessions, shutting down at quit) it does for every project's
tabs (`Runtime::every_tab_set`), and a resize lays out every project's
overlay and width-baked pagers too. Only the project in view asks for a
redraw, and only its active tab can be the focused one. Neither the watcher
nor the git poll looks at a project out of view, so a switch
(`App::switch_project`) re-reads (on a worker) and re-walks every column of
the arriving project and reloads its preview, and writes the departing
project's context file if it is behind; `Space n` opens a project
(`App::open_project`), whose column the switch to it reads, `Space x` closes
one (`App::close_project`: the user is moved out first, then `drop_project`
shuts its tabs down off the loop thread, drops their scope claims and answers
their parked waits, and removes its context file and its root from the
sidecar, keeping it first as a save writes it in
`AppState::closed_projects`, which the manifest saves), `Space j` lists them
in a numbered picker (`App::open_project_switcher`) with the projects closed
lately under them, read on a worker from this spyc's closed projects and the
saved sessions of spycs that have quit (`recently_closed`), and reopens one
as `-r` opens a project out of view (`App::reopen_project`), and the leader's
other project keys move between them. A project's home is its own, and so
is its start dir, the root an agent's cwd binds by: no two open projects
share either (`AppState::home_taken`, `move_start_dir`). Once a project
closes, the archive work it started still lands on the process's mount table
(a write's re-read included), named for it, and enters nowhere; an agent whose
tab closed with it is told so rather than reading from the process cwd, and a
connection bound to no tab binds again, as does one not bound yet, on a call
that reads a context file, once the launch project, whose file the server
starts with, has closed. A config reload (`^R`, or an edit an
open project's rc fires) reloads every open project from its own rc, the one
in view last, and the watcher watches every project's rc; a `spyc.map` key
binds in every project's keymap. `get_spyc_context` adds `project` (its id,
label, home, and whether
the user is in it) and `pane`, that tab's live cwd, worktree root and branch,
beside the fields that describe the user's view. `report_status`,
`register_scope` and `wait_for_scope_clear` act for that tab alone, never the
focused one: naming another tab, by `pane_id` or `pane`, is refused before the
call reaches the loop (`protocol::call_target`), and a bound report's hook-only
`session_id` and `hook_event` are dropped, since the status hook reports over a
one-shot that never initializes (#916). A connection bound to no tab keeps the
target it names, and a report naming a pane finds it in whichever project holds
it.
An `initialize` naming neither a pane nor a cwd (an older proxy) and a
connection that never initializes (the status hook) are served exactly as
before. A proxy or status hook that codex's shared
daemon spawned (`codex app-server … --managed-daemon` among its ancestors,
`proc_group::has_ancestor`) inherited its `SPYC_PANE_ID` from whichever codex
started that daemon, so it names that tab, not its own session's: the reporter
stays silent, and the proxy connects unattributed. The proxy's inherited
`SPYC_MCP_SOCK` and `SPYC_CONTEXT` belong to that tab's spyc too, which may be
another instance, so it ignores them and discovers its spyc from its cwd, the
session's directory, where the daemon starts it. It is attribution, not authorization —
SECURITY.md says why.

**A restored tab keeps its pane id.** An agent can outlive the spyc that
launched it: Claude Code can host a session in its own background process, so
after `spyc -r` the tab shows the same conversation while the agent, its MCP
proxy and its hooks keep the env they started with. The session records each
tab's id (`SavedTab::pane_id`) and restore gives it back, unless a live tab
already holds it, so that env still names the tab. Its `SPYC_MCP_SOCK` is dead
by then. The proxy already falls back to project-scoped discovery, and the
status-hook reporter does the same, but only with a pane id to report for:
without one, discovery would deliver the report to whichever tab is focused.

<!-- SPYC-TRAP: mcp-socket-gone-on-evidence -->
**A refused connect never removes a spyc's MCP socket** (#2052). Discovery,
for the proxy and the status-hook reporter, connects to each candidate
`mcp-<pid>.sock`, and a refusal proves nothing: macOS refuses a connect past
a full listen queue, so a busy spyc refuses while it runs. A socket is removed
only when the pid in its name names no process (`sysinfo::pid_alive`): every
spyc binds the socket named by its own pid, so with no process of that pid its
spyc has gone. A reused pid reads alive and keeps a gone spyc's socket, which
is safe: discovery skips a socket that refuses, and the sweep at the next start
takes it once that pid ends. A live spyc's socket removed is lost for good:
every agent, hook and `spyc attach` loses that spyc until it binds again.

## The proxy outwaits every reply

<!-- SPYC-TRAP: proxy-outwaits-server-replies -->
When the stdio proxy gives up waiting for an answer, it tells the agent the
call's outcome is unknown, and drops the reply should it come later. A call
the server would still have answered then reads to the agent as a failure,
which it has to check before trying again. So each call's budget on the
server and the proxy's wait for it come from one place, `src/mcp/deadline.rs`.
The server answers within `reply_budget`, either with its result or with its
own timed-out error:

- 5 s for a loop command;
- 15 s for the read tools that walk the filesystem or git;
- 60 s for a worktree mutation;
- the requested wait plus 2 s for `wait_for_scope_clear`.

The proxy waits that budget plus a margin, and never less than
`PROXY_IO_TIMEOUT` (20 s). A proxy runs as long as its agent, so after an
upgrade or a handover it waits on a later spyc: the server publishes its
budgets in its answer to `initialize`, and the proxy waits on those of the
spyc it is connected to, its own table filling only what they leave out.
"What a running proxy relies on from a later spyc" below has the rule.

While the proxy waited a flat 20 s, nothing reported the gap. A real scope
wait, or a slow worktree removal, simply cut the agent off, which defeated the
one tool meant for queueing merges. A budget set anywhere but `reply_budget`
brings the gap back. `the_proxy_outwaits_every_tools_reply_budget` checks
every tool in the list.

## What a running proxy relies on from a later spyc

An agent's MCP proxy, `spyc --mcp`, runs as long as its agent, through every
upgrade and handover, so a later spyc serves a proxy an earlier spyc started.
Each item below is what a 3.0.0 proxy does, and so what every later spyc keeps
for as long as a 3.0.0 proxy may run (#1440):

- **The lookup at the jar.** A proxy whose spyc has gone asks the jar that
  `SPYC_JAR_SOCKET` names where its owner is, by a lookup, and connects to the
  Unix socket the jar's `describe` names as `owner_mcp` (R30a;
  `tests/jar_process/describe.rs` pins the key and its value). A later spyc
  records its MCP socket in each pane jar it owns, and serves a proxy there
  with Content-Length framing.
- **The `initialize` replay.** On that connection the proxy replays the
  `initialize` it began with and `notifications/initialized`, with the
  pane's id under `params._meta` as `spyc/paneId` and its directory as
  `spyc/cwd`. `initialize` asks for the protocol version the first answer to
  it negotiated, whatever the agent first asked for: 2024-11-05, for a 3.0.0
  proxy. A spyc asked for 2024-11-05 answers 2024-11-05 and binds the
  connection to the pane the id names; it may negotiate newer versions with
  clients that ask for them. The proxy keeps the answer from the agent.
- **The budgets.** The answer to `initialize` carries the spyc's reply budgets
  in its `_meta`, MCP's place for an extension, under
  `io.github.tripstack-corp.spyc/replyBudgetsMs`: an object from a tool's
  name to the most milliseconds the spyc takes to answer a `tools/call` of
  it, with its result or an error, and `default` for a tool the proxy doesn't
  know and for any request but a `tools/call`. The proxy waits a request's
  entry plus 5 s, and never less than 20 s.
  It falls back to its own table for a tool whose entry it can't use (anything
  but a whole number above zero) and for a tool it knows that the object
  doesn't name; a tool it doesn't know gets `default`, or, when that is
  missing or unusable, 5 s. Any other request gets `default`, or, when that
  is missing or unusable, 20 s. A tool whose budget depends on its arguments
  (`wait_for_scope_clear`) has no entry, and the proxy reckons it from the
  call; a later spyc that changes such a budget gives the tool an entry at its
  longest. A proxy that waits out the budget of a request the agent hasn't
  cancelled answers the agent with an error saying its outcome is unknown,
  sends it nowhere again, and goes on to the requests after it: a wait that
  runs out never says the spyc has gone, as a spyc stopped by `^z` or
  starved comes back (#2076).
- **Staying in step.** The proxy passes each message on as it comes, both
  ways, while a call waits too. What the agent sends goes to the spyc: a
  request, a notification such as a cancel (`notifications/cancelled`), or
  its answer to a request of the spyc's, a message with an `id` and no
  `method`, which waits for no reply: the spyc answers it nothing, as
  JSON-RPC answers only requests (#2128). What the spyc sends goes to the
  agent: a message with a `method`, a notification or a request of its own,
  as it is, and each reply. A reply answers the agent's request with its id,
  or, with no id or a null one, the oldest request still waiting whose id is
  null or that wasn't JSON, never one with an id: a spyc from before #2128
  answers the agent's null-id response with a null-id error, which so
  answers no call with an id. A reply to no waiting request is dropped. A
  request with a null id, or a line that isn't JSON, gets exactly one
  reply, with a null id: when its wait has run out, the
  proxy drops the next null-id reply in its place, so a late one never
  answers a later request. A request's wait starts once the requests
  before it are answered, as the spyc answers them in turn, and nothing else
  that passes lengthens it. A request the agent cancels gets no answer from
  the proxy, and its reply is dropped, but it stays before the requests after
  it until that reply comes or its own wait runs out, whichever is first: a
  spyc that reads nothing while a call runs (3.0.0 is one) reaches the cancel
  and the next request only when the cancelled call ends. So the spyc
  need not answer a cancelled request, and a request waits at most its own
  wait plus, for each request before it, what was left of a cancelled one's
  wait or the time the spyc took over any other. After an Esc during a
  `wait_for_scope_clear`, the next request may wait about 600 s: a 3.0 spyc
  doesn't read its socket during a call, so it sees that request only when
  the cancelled call ends. That follows from the 3.0 server, not from a
  choice of the proxy. A follow starts each waiting request's wait again, so
  that bound runs from the follow. The proxy writes to the
  spyc on a thread of its own, so a write that waits on a spyc busy with a
  call holds up nothing else, and it takes the spyc for gone only when the
  spyc's side of the connection ends or breaks. So a later spyc may ask the
  agent something in the middle of a call, and wait for the answer before it
  replies; that wait counts within the budget it publishes for the call,
  since the proxy lengthens no wait for it.

The tests that pin these are `initialize_asked_for_2024_11_05_answers_it_with_the_reply_budgets`,
`a_follow_asks_for_the_version_the_session_negotiated`,
`after_a_follow_a_call_outlasting_the_old_budget_is_answered_within_the_new_one`,
`a_later_spycs_unasked_messages_reach_the_agent_and_each_request_its_own_reply`,
`an_agents_cancel_reaches_the_spyc_mid_call`,
`a_spycs_request_mid_call_reaches_the_agent_and_its_answer_the_spyc`,
`traffic_during_a_call_doesnt_extend_its_wait`,
`a_backlog_of_the_spycs_messages_doesnt_extend_a_wait`,
`a_backlog_doesnt_lengthen_a_cancelled_requests_hold`,
`a_call_after_a_cancelled_one_is_answered_once_this_builds_server_reaches_it`,
`a_cancelled_calls_wait_running_out_starts_the_next_ones_and_ends_nothing`,
`a_cancelled_calls_reply_after_the_next_answer_is_dropped`,
`a_large_request_mid_call_waits_on_the_server_and_every_request_is_answered` and those in
`src/mcp/deadline.rs`.

## What a pane's program keeps from the spyc that started it

A pane's program, and whatever it starts, keeps the environment it started
with through every upgrade, handover and project move, so a later spyc serves
programs an earlier spyc started (#1449). spyc puts three names in that
environment, and each keeps its name and its meaning for as long as a program
a 3.0.0 spyc started may run:

- **`SSH_AUTH_SOCK`** (`src/pane/launch.rs`): the tab's own link,
  `<runtime>/spyc/ssh-agents/<pane id>` (`pane::ssh_agent`), or, where that
  path is too long for a socket's (104 bytes on macOS, 108 on Linux, the
  NUL among them), `<runtime>/spyc/ssh-agents/<16 hex digits>`, named as
  the tab's jar's socket is. A later spyc keeps each tab's link at that
  path and points it at the agent of the terminal it has now; a link that
  moved would leave a running program's `git push` with no agent. A link
  too long for a socket's path never reached an agent, so its shorter name
  moves no working link. The link goes when its tab closes, and once a
  spyc's start settles when its tab's jar is gone and the link is older
  than a jar takes to start. A link is made anew each time a tab is given
  it, so a restarted or restored tab's is as young as its start.
- **`SPYC_PANE_ID`** (`src/app/pane_tabs.rs`): the tab's id, which a
  restore, a handover, an upgrade and a project's move keep. A later spyc
  binds a connection whose `initialize` names it to that tab, and counts a
  status report naming it as that tab's.
- **`SPYC_MCP_SOCK`** (`src/app/pane_tabs.rs`): the MCP socket of the spyc
  that started the tab, `mcp-<pid>.sock` in spyc's state directory. It goes
  with that spyc; a proxy holding it then follows the tab's jar (SPYC-TRAP
  `mcp-follows-jar`), as "What a running proxy relies on from a later spyc"
  says.

The jar sets a fourth, `SPYC_JAR_SOCKET`; `docs/JAR_PROTOCOL.md` holds it.

## The agents' MCP entry names no instance

<!-- SPYC-TRAP: mcp-entry-names-no-socket -->
The `spyc` entry spyc writes into an agent's MCP config must never set
`SPYC_MCP_SOCK`, or any other per-instance value, in its `env`. One file per
directory serves every spyc there. It used to pin the writer's socket, and
claude and agy give an entry's `env` precedence over their own environment, so
whichever spyc wrote last received every agent launched in that directory —
including agents the other spyc launched, whose `SPYC_PANE_ID` then matched no
tab there and left them unattributed (#22). Nothing reported it: the agent's
tools worked, against the wrong instance, and a startup-only takeover prompt
couldn't see a directory that had no config yet.

The pane's env already names the right socket, so the entry only has to let it
through. Claude and agy pass their environment to an MCP server as it is;
codex clears it to a fixed allow-list, so its entry lists both names in
`env_vars`. An org-deployed `managed-mcp.json` has always had this shape
(`command` + `--mcp`, no `env`), which is why the bug never appeared under
one. `two_spycs_in_one_directory_each_keep_their_own_agents`
(`src/mcp/tests/coexistence.rs`) holds it, against a model of each agent's env
handling as probed on 2026-09-30.

## Agent wiring in user scope

`src/wiring/` installs an agent's `spyc` MCP entry and its status hooks once,
into that agent's own user configuration (#619); nothing is written into the
directories agents run in. The first time spyc launches an agent it asks, once
for that agent, whether to wire it (`app::wiring::offer_wiring`), and records
the answer in `state::wiring_consent`; `:hooks on|off|ask <agent>` and
`spyc --install-agents` / `--remove-agents` change it later. The install runs
on a worker, because claude's MCP entry goes through its CLI, and wakes the
loop with `Wake::Wiring`. Agents that read their hooks only at startup (codex,
agy) are flagged for a restart when an install changes their hooks. At startup
spyc refreshes every wired agent's files, so a moved or renamed spyc command is
caught up. Nothing is removed at exit: the wiring serves every spyc and every
later session. The files:

| Agent | Hooks | MCP entry |
|---|---|---|
| claude | `settings.json` in `$CLAUDE_CONFIG_DIR`, else `~/.claude` | `.claude.json` beside it, through `claude mcp add-json -s user` |
| codex | `hooks.json` in `$CODEX_HOME`, else `~/.codex` | `[mcp_servers.spyc]` in `config.toml` beside it |
| agy | `~/.gemini/config/hooks.json`, set `spyc-status` | `~/.gemini/config/mcp_config.json` |

These files hold the user's own settings, so spyc owns only content it can
recognize: a hook whose command runs `--report-status`, agy's `spyc-status`
set, and an MCP server named `spyc` whose command runs spyc. An MCP server named
`spyc` that runs anything else is someone else's, and spyc neither replaces nor
removes it. An install that would change nothing writes nothing, a file that
won't parse is refused untouched, and removal never deletes a file. Claude's
`.claude.json` is claude's own state file, rewritten constantly, so spyc reads it
but leaves the edit to `claude mcp`. An organization's `managed-mcp.json` takes
exclusive control of claude's MCP servers: spyc then reports the entry as
provided, or forbidden, and installs only the hooks.

codex's hooks go into `hooks.json` rather than `config.toml`, because codex
rewrites `config.toml` itself (project trust, and the `[hooks.state]` records of
which hooks the user trusted) and spyc's edits there should be as few as
possible. codex records that trust against a hook's file, event and indices,
and runs every layer's hooks without merging duplicates. So spyc rewrites its
own handler where it stands, appends one that's missing, and refuses a removal
that would shift one of the user's handlers (`no_codex_hook_ever_moves`). The
MCP entry is spliced into `config.toml` with `toml_edit`, so comments and layout
survive, and only the keys spyc needs change; `[pane] codex_mcp = false`, read
from `$HOME`'s rc alone because the entry it governs is global, keeps the entry
out. A codex pane whose shell sets its own `CODEX_HOME` reads its hooks there,
so once codex reports that home, spyc wires it too.

spyc writes nothing into a project. Versions before 2.2 wrote each agent's
wiring into every directory it ran in, and 2.2 took those copies back out; one
that predates a user's first 2.2 launch is theirs to delete (`INSTALL.md`).

Claude Code hands its plan's rate-limit windows and the context window to one
place only: the `statusLine` command's input. So claude's wiring also wraps that
command (`wiring::statusline`). The wrapper runs `spyc --statusline`, which
forwards a bounded projection (`agent::claude_statusline`: the window size,
Claude Code's own share of it, and the five-hour and seven-day percentages with
their reset times) to its pane's spyc, then runs the user's command on the same
input, so the line they see is unchanged. The user's command lives inside the
wrapper, quoted, rather than in a file of spyc's: removal restores it byte for
byte. A `settings.json` synced to a machine without spyc still runs it through
the wrapper's `command -v` guard, and one with a spyc that predates
`--statusline` runs it through the `||` fallback: that spyc fails before reading
its input, and a current one exits 0 once it has run the command, so the
command never runs twice. The forward is an internal JSON-RPC
method, `spyc/statusline`, never an MCP tool, and the server re-checks the
projection's bounds, trusting the wire no further.

<!-- SPYC-TRAP: statusline-wrapper-format -->
`wiring::statusline::unwrap` must keep recognizing every format `wrap` ever
wrote. A wrapper it can't recognize reads as the user's own command, so the
next install wraps it again, and the startup refresh adds a layer on every
launch, each one forwarding and then running the next. Change the format only
alongside a match arm for the old one, and keep `--statusline -- COMMAND`
working: a wrapper written by one spyc may be run by another; `a_wrapped_command_comes_back_exactly`
and `settings_gain_the_wrapper_once_and_lose_it_exactly` hold the current one.

<!-- SPYC-TRAP: user-config-write-through-symlink -->
A user-configuration file is written through a symlink and keeps its mode
(`wiring::file::write`). Dotfiles managers keep files like `settings.json` as
links into their repository, and spyc's usual `fs::write_atomic` renames a new
file over the path, which would replace the link with a plain file and quietly
cut the user's configuration off from that repository. It would also reset the
file to the temp file's mode. `a_linked_settings_file_stays_a_link` and
`an_edited_file_keeps_its_mode_and_a_new_one_is_readable` hold both.

## Mouse routing

`src/app/mouse/`. The layer is split pure/impure on the `route.rs` / `focus.rs`
template, which is what makes the interesting half testable without a terminal.

**`mouse/route.rs` — the pure half.** A `Copy` `MouseSnapshot` plus a pure
`route_mouse` → `MouseSink`, and `region_at` hit-testing the pointer against
`compute_layout`'s `FrameLayout`. It resolves against **the pointer, never
keyboard focus** — that single choice is what makes the wheel scroll the thing
you are looking at rather than the thing that happens to be focused.

**`selection.rs` — four drag-select clusters** (pager text, chrome, pane text,
list rows), each a `begin` + `extend` + `finish` triple. The press *claims* the
drag; an unclaimed press leaves child-forwarding untouched, which is why an
ordinary drag inside a mouse-aware child still reaches the child. Ctrl+left press
claims the pane for spyc even when the child requested mouse reporting, and so
does a plain press over an agent whose profile leaves its drags to spyc
(`spyc_selects_drags`, #1098); that press is kept, and a release where it began
forwards press and release to the child as the click it was.
[Selection caveats](docs/config/mouse.md#selecting-text) define Ctrl+click behaviour.

Pane selection owns a bounded `pane::snapshot::ScreenSnapshot` captured under the
parser lock at press. The draw and clipboard extraction use that same immutable
grid throughout the gesture; the parser worker keeps consuming live output. The
host terminal cursor is suppressed during the drag; the widget's main-screen block
comes from the held grid. Render reuses its pane rect to validate the snapshot and
only compares copied bytes with the live grid after release.
Release resumes the live grid and copies from the held grid. A released highlight
is compared with the live text under the draw's parser lock, so output racing
release cannot put it over different text. The snapshot preserves the engine's
soft-wrap boundaries, Unicode cells and empty-cell copy policy. Capture is capped
at 262,144 cells and 16 MiB of text. Keys, paste, wheel and other button gestures
retire the held selection; frame preparation also retires it when its tab id or
the terminal's size changes or mouse capture is disabled. Within one terminal
size the pane's geometry can't change under a live drag: `frame_layout` returns
the layout captured at the press (`held_drag_layout`) until the release, so a HUD
strip, a flash or a tab bar waits and the pty isn't resized mid-selection. A drag
with no mouse event for `HELD_DRAG_LIMIT` (30 s) is dropped by
`settle_held_drag`, since a release lost to a focus change never arrives.

**`scroll.rs` — wheel for children that ignore mouse reports.** A tick becomes
the agent's own verified scroll keybinding, and a sustained streak escalates to
page keys. The agent is the rate limiter, not spyc. Also drives codex's `^T`
overlay.

**`forward.rs`** forwards to a mouse-aware child, pairing press and release to
the *same* child, and owns `mouse_report`'s translation into the pane's
coordinate space.

**`tab_hit.rs`** is the divider tab bar's geometry. `tab_widths` is the **single
source of truth** for per-tab widths, consumed by both `render/chrome.rs` and
the hit-test. Derive them in two places and a click lands on the neighbouring
tab — but only after whichever tab drifted, so it reads as "clicks are off by
one sometimes" rather than as a width bug.

**`ui::status_segments`** is the status bar's. The pass that lays the bar out
(`StatusBar::build`) marks each segment's columns, and within the `projects`
segment each label's and the collapsed count's; the renderer records them with
the drawn row (`view.status_row`, beside `chrome_rows`), and the hit-test reads
that record. Recorded rather than recomputed because the bar's inputs (the
agent's status, the stderr count, the menu lesson) would each have to be
gathered a second time and kept in step. A label is found by its index in
switcher order, never by its text: two projects can share a name.

**`mod.rs`** holds the selection/streak data types and `handle_mouse`, the one
dispatch entry. Every button rides the same pure fn via a `Gesture`:

- **left** — focus the region, clicking *through* to a mouse-aware child. Reuses
  `set_pane_focus` / `vsplit_focus`, so zoom-refusal and split-column restore
  come free rather than being reimplemented for the mouse.
- **middle** — `Effect::PasteFromClipboard`. The read runs on a worker because
  `xclip -o` blocks until the selection owner transfers, and a wedged one on the
  loop thread is a total freeze. `apply_clipboard_pastes` then routes it through
  `handle_paste`, so bracketed-paste gating is inherited and focus is read at
  *landing* time, not at click time.
- **right** — the menu of the object under the pointer (`menus.rs`); where there
  is none, the leader's which-key popup, without the keyboard path's debounce.

Middle and right are never forwarded to a child.

## Archive mounts

`src/archive/` is the pure core; `src/app/archive*.rs` is the app glue. A mount
is an **index, not a directory**: entering a multi-gigabyte zip writes zero
bytes, and a member is materialized only when something reads it.

The mount table is the process's, shared by every project (#99). A worker's
outcome lands in the project that started it, as other background work does
(see "MCP server"). An archive op that outcome starts runs for that project
too. Anything guarding the table (eviction, `:archive unmount`) counts every
open project's columns.

<!-- SPYC-TRAP: mount-path-canonical -->
**A mount path has one form**, `paths::canonical_mount_path`'s: the deepest
existing directory canonicalized, the archive file and what follows it
normalized lexically. `Mounts` compares paths literally, and a listing row's
path is already in that form, because `chdir` canonicalizes. So the key is
formed in it (`request_mount_then`), and so is the path a `chdir` looks a
mount up by (`chdir_side`). An archive mounted under another spelling, a
symlinked directory or a `..`, failed silently: the climb out lost the
cursor, the row lost its `~`, and `Enter` mounted the archive a second time
with a clean journal while the first held the user's changes out of sight.

**Containment is decided against the filesystem, never against the name.**
Names are only half the problem — `index` normalization makes a zip-slip *name*
structurally impossible by rejecting unsafe names on the way in, but a member is
also free to be a symlink, and a link relocates where a *later* member lands. No
per-name check can see that composition. So:

- **Extraction never traverses a symlink.** `contained_dest` walks the
  destination one component at a time and refuses if any existing component is a
  link. Each look and each write goes through `state::private`, from the handle
  of the state root spyc's start checked, a folder at a time, so a link swapped in
  for the root since then sends no member elsewhere.
- **A link target is judged the same way, and never folded on paper.**
  Cancelling `..` against the preceding component is a paper operation and is
  wrong the moment that component is itself a link: `d/link1/../x` reads as
  `d/x` lexically while `open()` follows `link1` first and climbs out of the
  mount. `link_target_contained` follows link components and applies `..` to the
  real directory reached.
- **A `..` behind a component that doesn't exist yet is refused outright**, since
  a later member could create it as a link. That is what makes the verdict
  independent of member order — the property the whole design rests on.

**Staging carries spyc's permissions, the index carries the archive's.** A
staged copy is owner-rw so spyc can read and rewrite its own cache; the mode a
repack writes back comes from the index, never off disk.

**A staged copy is reached through the held state root, never by its path**
(`state::private`). The staging tree is under the state directory, and a link
swapped in for the root after spyc's start must lead nowhere: the repack, the
check of a late edit and the clean-up of an addition look, read, move and
remove through the held handle; the pager reads a member at
`state::private::member_path`, which on Linux names it through
`/proc/<pid>/fd/<fd>`; and an editor is handed a copy in a new private
folder under the state root, `edits/<pid>-<unique>`, named as the pager names
a member (`App::editor_target`). spyc holds that folder open
(`state::private::HeldFolder`) and reads a save back only through its handle,
and only a plain file of the user's with one link, at most 256 MiB (it is
read whole on the loop's thread): a folder swapped in for it, or a link or a
FIFO planted as the copy, is never read. A save is put back through the held
root at the next check for changes when its bytes differ from the staged
copy's (`App::put_back_edits`). On macOS, which has no `/proc`, the
pager, `$PAGER`, a jar's upgrade and a program run from the store get the
path where the held root is now (`F_GETPATH`), once no folder above it is
one another user could change (`state::private::run::loose_folder`).

**Seekable vs streamed.** A zip or plain tar is indexed only and materialized
per entry. A compressed tar cannot be listed without decompressing it, so it
extracts as it streams under `[archive] extract_budget_mb` — the budget counts
bytes that *arrive*, not bytes a header declares. What a mount records as
spyc's own, each staged copy's size and modification time, is read on the
worker as its read finishes, so the event loop never stats every member.

**A mount's staging tree is watched** (`app/archive/edits.rs`), so a check for
changes stats only the members the watch named, not every member spyc
recorded, which for a compressed tar is all of them. The worker starts the
watch before it records the tree, so an edit after the record is one the
watch names. A mount whose watch can't start, as when inotify runs out of
watches, or that drops events or fails, is checked by statting every recorded
member again, as before. A copy spyc never recorded is not an edit, so the
watch seeing spyc extract a member changes nothing.

**One read of an archive at a time** (`app/archive/reads.rs`). Every read of an
archive stages into the same tree, so a second read of a compressed tar would
land after the first and rewrite every member, an edit saved in between
included, while the edit still read as pending. A request for an archive whose
read is running, from any column or project, or while a write is re-read,
joins that read instead and is served once it lands; a read that ends without
a mount lets its joiners go. **A write in flight owns its archive**
(`app/archive/writes.rs`): it lands by clearing the journal and re-reading
from an emptied tree, so a second write, a delete, rename or put into that
archive, a discard, an unmount and a mount of an archive inside it are refused
until it has landed, and an archive with one mounted inside it is not written.
An edit saved to an extracted copy can't be refused, so one saved after the
write was planned is held aside by the re-read, on its worker just before it
empties the tree, and put back, pending, once the archive is mounted again. **A read-only mount refuses an edit when it
is made**, with its capability's reason: at the key through
`AppState::mount_refusal`, which the entry menu filters on, and at the effect
screen, which every change the journal records passes through. An edit saved
to an extracted copy outside spyc can't be refused, so it stays pending and
`:archive write` refuses it. **A
clean-up takes only the tree it was handed**: it runs on its own thread, so
the unmount or eviction that asks for it first moves the tree aside, and a
read of the same archive starting at once gets a fresh tree at its path.

**The write-back** (`write`) plans repack steps, writes a temp file beside the
original, carries untouched members across without recompressing, **verifies by
reading the result back**, then renames atomically — so a failed write leaves
the original byte-identical. The verification re-read of a compressed tar is
bounded by the same extract budget the mount used.

## Documentation contract

Each doc has one job, and a change lands in the doc whose job it is, in the
same commit as the change, not as a follow-up:

| Doc | Holds | Changes when |
|---|---|---|
| **This file** | design decisions, and the rationale behind each `SPYC-TRAP` anchor | a decision changes, not on every feature |
| a module's `//!` doc | what the module is for and how it works | the module does |
| `AGENTS.md` | the rules and a one-line-per-module map, in every agent's context | a module or a rule is added |
| `CONTRIBUTING.md`, `BUILD.md` | procedures and the long form of each rule: PR workflow, merging, git traps, build output | a procedure does |
| `FEATURES.md` → `docs/features/` | what spyc does: an overview, then a page per area | user-visible behaviour does |
| `CONFIGURATION.md` → `docs/config/` | `.spycrc.toml` and Lua: an overview, then a page per large section | a config key or the DSL does |
| `docs/KEYBINDINGS.md`, `src/ui/help.rs` | every key, and the in-app `?` | a binding does |
| `DESIGN.md` | the UI language and the binding taxonomy | the UI language does |
| `docs/AGENT_ORCHESTRATION.md`, `docs/HARNESS.md` | how agent status, notifications and the scope registry work; each agent's quirks | that machinery, or an agent, does |
| `ROADMAP.md` | forward strategy: thesis, non-goals, decisions | strategy does |
| GitHub Issues | the live per-item backlog, labelled `area:*` / `type:*` on the roadmap board | always; `docs/archive/BACKLOG_DRAFT_NOTES.md` is the archived predecessor |
| `CHANGELOG.md` | release notes, generated by git-cliff from PR titles; 1.x in `docs/changelog/1.x.md` | a release is cut (`make release-prep`) |
| `README.md`, `INSTALL.md` | the landing page and installing | positioning or installation does |

**Altitude.** A user page (`docs/features/`, `docs/config/`) says what a user
sees and does: the keys, the behaviour, and the limits they will hit. How it
works (library and function names, why one mechanism won, the incident behind
it) belongs in the module's `//!` doc or in this file, where the people
changing it look, and the user page links there when the reason helps. A hub
(`FEATURES.md`, `CONFIGURATION.md`) keeps a summary and a link per page, and
`AGENTS.md` keeps one line per module: none of the three takes its pages'
detail back.

**What's checked.** Links and their anchors resolve
(`every_relative_markdown_link_resolves`), each page is linked from its hub
(`every_feature_and_config_page_is_linked_from_its_hub`), every `:` command is
named on a user page (`every_command_is_documented_for_users`), every default
key binding is in `docs/KEYBINDINGS.md` and the `?` overlay
(`every_default_binding_is_in_the_keymap_reference`,
`every_default_binding_is_in_the_help_overlay`), every module
opens with a `//!` doc (`every_module_opens_with_a_module_doc`), every keymap
example parses (`every_shipped_keymap_example_parses`), and `AGENTS.md` and the
two hubs stay under their caps (`agents_md_stays_slim`,
`hub_pages_stay_overviews`). A prose reference to a section,
`ARCHITECTURE.md → "Mouse routing"` or `RELEASE_ENGINEERING.md §13.8`, must name
a heading, a bold rule or a numbered item that exists
(`every_section_reference_resolves`), so write a section's name in quotes.

### Load-bearing trap anchors

A handful of invariants fail *silently* when a later edit undoes them —
the session crashes only over SSH, or queries quietly return wrong rows.
Those get a **trap anchor**: a terse, grep-unique `SPYC-TRAP(<slug>)`
comment at each code site, dereferencing to the full rationale here,
keyed by `<slug>`. This file is the rationale store; the marker is an
invisible, render-agnostic HTML comment placed at the head of the
section:

```
<!-- SPYC-TRAP: <slug> -->
```

The **slug is the join key**, deliberately not the heading text — so the
section can be reworded without dangling the references. A guard test
(`app::mod_tests::guard_tests::traps_resolve_against_architecture_anchors`,
in `make check`) pins both ends: every `SPYC-TRAP(<slug>)` in `src/` and `crates/spyc-jar/src`
resolves to a marker here, and every marker has a code referrer. This is
a sparse discoverability signal for agents and humans — **not** a
comment-style change; ordinary "why" comments stay inline. See AGENTS.md
→ "Load-bearing trap anchors" for the authoring protocol.

<!-- SPYC-TRAP: pty-input-never-waits -->
### Child input must not wait on the UI thread

A child that stops reading can fill its PTY. Blocking writes or a writer
whose destructor sends EOF must belong to the private `pty-input` worker,
including for captured commands. The UI enqueues complete batches with
`try_send`, never waits for capacity and never joins the writer on tab close.
A confirmed large file pipe changes only admission of that one allocation;
it cannot change the execution thread. A real raw-mode non-reading child
regression reaches the pane executor and `PtyHost::write_all`, with an owned-child
watchdog so a regression fails within a deadline. Rejected input must flash its
cause, preserve attention and leave prompt replay unchanged.


<!-- SPYC-TRAP: partial-restore-keeps-saved-tabs -->
### Partial restore must keep unopened tabs in the next save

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

The same rule applies one level up, to whole projects. A restore opens every
project in the file, so it adopts the file only when every one of them opened
and no other live spyc is writing it. A project whose directories have gone, or
whose home or start directory another project already has, stays shut, and the
restore is then a copy: this process
keeps its own id and file, and the manifest stays as it was, so nothing a
restore didn't open is ever overwritten. A copy of a running session also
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
took the session. A claim stays while its spyc lives, so a restore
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
that spyc's restore, and a jar still starting says nothing. It ends as a
`spyc -r` begun after that restore would. A tab without a jar goes by that
restore's rules too: a program without one starts again beside the first.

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
`[jar lost]` tab's restart (nothing of a running program counted, so the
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
forward without being judged, as a `[jar lost]` tab's), or with ticks but no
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
### A restore never resumes into a conversation another spyc runs

A copy leaves its file's pid behind, so the file reads as not running while the
copy runs its conversations, and restoring it again would resume them a second
time: two processes in one conversation, which splits it without a word.
`restore_session` therefore reads every manifest whose spyc is running
(`Held::by_running`), and `restore_plans` starts fresh any tab whose plan would
resume into something one of them holds, in whichever file the tab was saved:

- its saved conversation: by uuid anywhere, or by claude's name for it within
  the directory the name is claude's in, since a name is unique only there;
- with no conversation saved, its agent's newest in the directory it spawns
  in, where a running spyc has that agent with the same codex home: codex's
  `resume --last` and zot's `--continue` pick that one.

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
a copy now keeps unopened whatever a restore of the file would. A fresh start
drops any resume an older save kept in the command (`fresh_command`). A held
tab leaves its tab id and scope claims with the holder, as a running copy's
tabs do. A record its spyc couldn't open is saved `unopened` and holds nothing.

A holder's tab names its conversation once spyc has pinned it: codex's and
agy's to the id in their resume command, claude's to the id it typed, a new
codex's once its rollout is matched. Until then, and for zot, which saves no
id, the holder is known only by its directory, which holds only a tab saved
with no conversation. An agent started inside a shell tab is saved as the
shell and holds nothing. A file is only as fresh as its last autosave, a
couple of seconds behind, so two restores at the same moment can still miss
each other.


<!-- SPYC-TRAP: session-saves-in-order -->
### Session saves reach the disk in order

A save syncs, and a sync takes as long as the disk does: a few milliseconds
on a server's disk, more on macOS, where it is `F_FULLFSYNC`. So the debounced
autosave writes on a worker (`src/app/session/autosave_worker.rs`) and the loop
goes on reading keys (#2101). A quit's save, a `^d`'s, a handover's and any
other a step needs before it goes on still write in place.

The worker and the loop then write one file. An autosave landing over a later
save would put back what that save dropped: a session given to another spyc
would name this one again, or a quit would keep a tab closed before it. No
error shows. So one autosave is in flight at a time, and `build_manifest`, which
every save of this session is made from, first waits for it to land
(`App::finish_autosave`). No clock ends that wait: it is the disk's, as the save
in place that follows is. A quit waits before it looks for the session's file,
since the autosave may be making it. A save of another session's file (a moved
project's) needs no wait: no autosave writes it.

<!-- SPYC-TRAP: session-prune-by-last-save -->
### Session pruning ranks by last save, not by id

Each session lives in `<id>.json`, where the id is the session's creation time
in epoch millis, and `save_session` prunes the directory back to
`MAX_SESSIONS`. A restore that adopts the file keeps the id so later saves
overwrite one file (a copy keeps its own; see the partial-restore trap). The
filename therefore says nothing about recency: a session restored every day has
the lowest name in the directory while being the one saved most recently.
Ranking the prune by name deleted that file in the same call that wrote it,
whenever the directory already held `MAX_SESSIONS` newer-named files. Nothing
reported it, and the quit summary still said "session saved". `prune_sparing`
ranks by file write time instead, and never selects the file the current save
just wrote, whatever its timestamp says.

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
back on `-r`.


<!-- SPYC-TRAP: codex-hook-ownership-is-a-command -->
### Codex hook pruning requires a reporter invocation

A flag mentioned in an unrelated hook grants no permission to remove that
handler. The user-scope `hooks.json` install and removal, with its
positional-trust check, use a conservative command matcher: a direct `spyc`
invocation
(or the caller's resolved reporter executable), a known wire status, and the
exact generated or bare legacy command shape. Quoted flags, other programs,
wrappers, extra shell actions and unknown statuses remain user content. The
matcher does not execute a command or inspect hook trust. Existing generated
reporter commands retain their bytes; changing cleanup recognition must not
force a new native hook trust decision.
