# spyc Architecture

This document captures the **stable architectural decisions** behind
spyc: the choices that should not drift without deliberate revisit.
For a per-module file index, see `AGENTS.md`. For forward plans, see
`ROADMAP.md`.

- [Terminal](docs/architecture/terminal.md): spyc's own terminal and input.
- [Panes](docs/architecture/panes.md): a hosted program's PTY and engine.
- [The jar](docs/architecture/jar.md): the `spyc-jar` process.
- [Jarred tabs](docs/architecture/jarred-tabs.md): spyc's side of a jar.
- [What a jar promises](docs/JAR_PROTOCOL.md), in brief, with its [requirements](docs/architecture/jars/requirements.md), [lifetime](docs/architecture/jars/lifetime.md), [who may connect](docs/architecture/jars/security.md), [version 1's format](docs/architecture/jars/wire-v1.md) and [decisions](docs/architecture/jars/decisions.md).
- [Tab states](docs/architecture/tab-states.md): a tab's states and what `^a R`, `^a x`, `:q`, `^d` and a crash do in each.
- [Sessions](docs/architecture/sessions.md): save, restore, prune, process identity, and jars no spyc owns.
- [Handover](docs/architecture/handover.md): `^d`, `:upgrade`, `:detach`, `:attach`, `spyc attach`, and a crash.
- [MCP](docs/architecture/mcp.md): spyc's MCP server and its proxy.
- [Agent integration](docs/architecture/agent-integration.md): the hosted agents: status, homes, telemetry and wiring.
- [Frame](docs/architecture/frame.md): the file view, the pager and git.
- [State](docs/architecture/state.md): what spyc keeps on disk.
- [Remote hosts](docs/architecture/remote.md): spyc's ssh connection to a host, its store and its tabs there.
- [Archives](docs/architecture/archive.md): archive mounts.
- [Build](docs/architecture/build.md): the build and its vendored archive.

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
  walk on Linux. Those watches come out of a budget all the user's programs
  share, so a listing takes at most 16,384 of them or an eighth of the budget;
  a larger tree is watched at its top alone (`app/watch/budget.rs`). There
  the cached git status can be out of date with nothing to say so, so entering
  a folder and an agent that stops working walk it again
  (`AppState::walk_unheard`). In a tree of any size nothing is heard beside the
  listing, so a step out of it (`AppState::install_folder`) and `^L` walk too. One
  walk at a time for each column.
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

- **Large files** (`app/pager_handler/loading.rs`) — a file over 256 KB is
  read into its view a piece at a time, over the same wake. A file's view can
  sit in any slot or in the pager's history, several at once, so each view
  names its load (`PagerView::loading`) and the drain finds it there. Every
  piece costs the loop its own lines, never the file's length. `load_whole`
  runs the same two halves on one thread, for a small file and for a reload,
  so there is one reading of a file.

- **Closed views** (`app/pager_history.rs`) hold 128 MB together, over every
  project, counted from their allocations (`PagerView::held`). A step before
  `recv` counts what came or grew, so no place that closes a view has to. Past
  the limit a file's view keeps its row, its place and the file's size and time,
  and is read again when shown. The text is dropped on a thread of its own.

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

A git view goes further: the loop lays out none of its rows. Its worker
sends them plain, then their colours a piece at a time. That can only be
done over rows already shown because where a row starts and ends depends
on the text and the width alone (`ui/diff_render/split.rs`'s `row_ends`),
never on a colour's edges: a piece takes the same rows with its colours
as without, so one that lands moves no scroll, selection or search.
`app/git_view_session/colouring.rs` has the worker.

Future work (background directory loading, etc.) will follow the
same pattern: spawn a worker, push a typed message into a channel,
drop stale messages by generation. See `ROADMAP.md`'s "Background
directory loading" entry.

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

## Repaint strategy: event-driven, dirty-frame

Goal: 0 draws-per-second at idle. Implementation:

- A `needs_draw` flag with reason codes (`pane=1`, `event=2`,
  `other=3`) — set by handlers that change visible state, cleared
  after the frame.
- A frame that only shows a program's output waits until 8 ms after the
  last, on a deadline of the loop's scheduler (`src/app/run/pace.rs`). A key,
  a click and a paste draw at once, and so does output within 250 ms of an
  input a program took, as it may be its echo.
- `needs_full_repaint` for teardown transitions (pager close, overlay
  close) where partial damage can leave artifacts.
- Per-frame: DEC 2026 synchronized output (`\x1b[?2026h…l`) wraps
  every render so terminals that support it (iTerm2, kitty, WezTerm,
  Alacritty current) draw atomically — no flicker.

- Caching: `build_rows()` and the page settle keyed by a
  `list_generation` counter that increments on any listing /
  cursor / pick / mask change.

The activity overlay (`A` toggle) reports dps and bytes/sec for
ongoing tuning.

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
`docs/architecture/frame.md → "Mouse routing"` or `RELEASE_ENGINEERING.md §13.8`, must name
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
