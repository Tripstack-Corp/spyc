//! The loop's message vocabulary: [`Message`], the single stream `App::run`
//! consumes, and [`Wake`], the kinds of "something finished off-thread".
//!
//! Extracted from `mod.rs` (the anti-monolith ceiling) as one cohesive unit of
//! type definitions. Nothing here has behaviour — the coalesce that routes these
//! lives in `sources.rs` and the dispatch in `run.rs`.

use crossterm::event::Event;

use super::pane_wake::SinkId;
use super::scheduler::Deadline;
use super::state;

/// Unified message stream consumed by `App::run`. The loop is **fully
/// event-driven**: every source wakes this one channel and `run()` blocks on
/// `recv()` with no poll floor. The parkable crossterm reader feeds `Input`
/// (and `Wake::ReaderExited` on death); the notify watcher closure feeds
/// `FsEvent`; the git forwarder feeds `GitResult`; pane parser workers feed
/// `Wake::Pane`; capture and task reader threads feed `Wake::Sink`; the MCP
/// forwarder feeds `Mcp`; the finder feeds `Wake::Find`; and pager-stream
/// workers (grep / git-view / transcript) feed `Wake::PagerStream`. The only
/// timed wakes are armed `Tick` deadlines (git poll, activity rollover,
/// capture-timer, …) — and they only SHORTEN the wait; nothing armed means an
/// unbounded block until a real message.
pub enum Message {
    /// A crossterm input event. Every `Key` event is forwarded, a release
    /// included (`run.rs` hands it only to a program that asked for one); a
    /// buttonless mouse `Moved` is dropped.
    Input(Event),
    /// A filesystem change from the notify watcher closure. Carries a bare
    /// `notify::Event` — the closure drops `Err` at the boundary, so the drain
    /// sees only events. The recv arm only *buffers* it into `fs_pending`; the
    /// pre-recv drain stamps the debounce against `now_pre` (see
    /// `ingest_fs_event`).
    FsEvent(notify::Event),
    /// A git-worker result, routed via the forwarder thread onto the unified
    /// channel. The recv arm only *buffers* it into `git_pending`; the pre-recv
    /// drain applies it (generation-gated) via `ingest_git_result`.
    GitResult(state::GitWorkerResult),
    /// A writable MCP request forwarded from the socket server. Unlike the wake
    /// variants, this carries a payload (the command + its one-shot reply
    /// Sender). Buffered into `mcp_pending` by the recv pre-step + the coalesce
    /// drain; executed + replied at the pre-recv MCP drain
    /// (`execute_mcp_command` writes the context file synchronously, then
    /// `reply.send` — preserving single-connection read-after-write). MUST NOT
    /// be dropped in coalesce (the reply Sender would strand the client). Never
    /// surfaced as `Input`. Boxed: a request is several times the size of every
    /// other message, and each one would pay for it.
    Mcp(Box<crate::mcp_cmd::McpRequest>),
    /// A timer/deadline elapsed. Derived by the loop's own `Scheduler`, NOT a
    /// thread. The loop never actually sends itself a `Tick` — `recv_timeout`
    /// returning `Err(Timeout)` IS the tick handler (it re-evaluates every
    /// timer predicate against the fresh `now`). Only a test builds one, to see
    /// the coalesce drop it.
    #[allow(dead_code)]
    Tick(Deadline),
    /// Something off-thread finished, or a source has more to give. Carries no
    /// payload the loop needs — the outcome rides a `runtime.*` slot (or the
    /// producer's own channel) and the pre-recv drains pick it up — so the
    /// coalesce ALWAYS collapses one of these to a synthesized `Timeout`, in a
    /// single arm that covers every [`Wake`] kind.
    ///
    /// That single arm is the point. These used to be seventeen bare `Message`
    /// variants, and three separate matches each had to list all of them: the
    /// burst drain, the recv pre-step, and the dispatch's unreachable arm. Two
    /// were exhaustive and one had a catch-all, so a variant added to the first
    /// two and missed in the third fell through and panicked the loop — which
    /// shipped four times (#514's file/inventory ops, the Lua worker, then the
    /// clipboard pair in #402, where every text yank crashed spyc outright).
    /// Grouping them here means a new wake cannot be misrouted: there is one
    /// place to add it, and no list to forget.
    Wake(Wake),
}

/// The kinds of [`Message::Wake`] — "something happened off-thread; re-scan".
///
/// Every one is payloadless as far as the loop is concerned (the two that carry
/// a `SinkId` carry it as a trace label only, never to target the drain), which
/// is why one match arm can handle them all. **Adding a variant here needs no
/// change to the event loop**: `coalesce_pending`, `coalesce_recv` and
/// `dispatch_effective` each match `Message::Wake(..)` once, so a new kind is
/// collapsed correctly the moment it exists.
#[derive(Clone, Copy, Debug)]
pub enum Wake {
    /// The bounded HUD startup slot or exact-rollout subscription has changed.
    AgentHud,
    /// A pane PTY output WAKEUP — never carries bytes. A lost-wakeup-safe edge
    /// from a parser worker's 0→1 `wake_pending` CAS (the worker bumps
    /// `parser_gen` first). The loop treats it purely as "wake and re-scan": it
    /// re-enters the pre-recv pane scan, which clears each `wake_pending` and
    /// re-reads `parser_gen` via `drain_output`. The `tab` labels which pane
    /// woke us (the scan re-drains all panes, so a stale id self-discards).
    /// Buffered + collapsed in the coalesce pre-step, NEVER surfaced as
    /// `Input`.
    Pane {
        /// A trace label, read through the `{w:?}` wake log in `coalesce_recv`.
        /// The dead-code lint doesn't credit a derived `Debug`, hence the allow —
        /// this is deliberately never used to *target* a drain (they re-scan).
        #[allow(dead_code)]
        tab: SinkId,
    },
    /// A foreground `!` capture or a background task produced output or hit EOF
    /// — the same lost-wakeup-safe edge as `Wake::Pane`, fired by the shared
    /// `PtyHost` reader thread (captures/tasks have no parser worker; the main
    /// loop drains them). Carries no bytes and no exit status: the woken
    /// pre-recv drain re-scans the capture + all running tasks and observes
    /// `newly_closed`, harvesting exit inline (the reader can't call
    /// `child.wait()` — `portable_pty` needs `&mut self`). `sink` is a trace
    /// label only (the drain re-scans all, so a stale id after a
    /// `:fg`/`^Z`/demote/promote self-discards). Buffered/collapsed; never
    /// surfaced as `Input`.
    Sink {
        /// A trace label, same contract as [`Wake::Pane`]'s `tab`.
        #[allow(dead_code)]
        sink: SinkId,
    },
    /// The F-finder walker produced a candidate batch or completed. Payloadless
    /// wake — the candidates ride `FindPicker.walk_rx`, re-drained by
    /// `drain_walk` (a wake after the picker closed no-ops at the
    /// `if let Some(picker)` guard). Collapsed in the coalesce pre-step; never
    /// surfaced as `Input`.
    Find,
    /// A pager-stream worker (the unified `pager_stream` abstraction — grep /
    /// git-view / transcript collapse onto it) produced a batch / its one-shot
    /// model. Payloadless wake — the payload rides the boxed stream's `rx`,
    /// re-drained by `drain_pager_stream` (id-gated against the live pager's
    /// `stream_id`, so a wake for a replaced/closed stream self-discards).
    /// Collapsed in the coalesce pre-step; never surfaced as `Input`.
    PagerStream,
    /// The input reader thread exited (fatal read/poll error or clean stop), or
    /// on macOS and Linux the terminal closed while the reader is held in
    /// crossterm's reads (#2242). Payloadless death-wake, sent AFTER
    /// `reader_done.store` (store-then-send → the loop-top Acquire-load sees
    /// the error). With no poll floor, this is what kicks a blocking `recv()`;
    /// the loop-top `reader_done` check then exits. Collapses to a Timeout like
    /// the other wakes; never surfaced as `Input`.
    ReaderExited,
    /// An off-thread `active_agent_status` resolve landed a result in
    /// `agent_status_pending`. Like the git/MCP forwarders, the worker must
    /// WAKE the loop — the event-driven loop blocks on a bare `recv()` at idle,
    /// so a landed result would otherwise sit unread (and unrendered) until an
    /// unrelated event. Payloadless: collapses to a Timeout like the other
    /// re-scan wakes (drop-safe in coalesce). The redraw + apply both happen in
    /// the pre-recv scan: `apply_landed_agent_status` drains it into the cache
    /// and `kick_agent_status_refresh` re-arms — NOT in the draw
    /// (`active_agent_status` is a pure `&self` cache read since #346). Driven
    /// by the scan, not by this message surviving coalesce.
    AgentStatus,
    /// An off-thread graveyard op (archive / restore / purge-all,
    /// `Effect::Graveyard`) finished and landed its outcome on
    /// `runtime.graveyard.results`. Payloadless wake — the outcome rides the
    /// landing, drained unconditionally by `apply_graveyard_outcomes` in the
    /// pre-recv scan. Collapses to a Timeout like the other re-scan wakes
    /// (drop-safe in coalesce); the redraw is driven by the drain, not by this
    /// message surviving. Same shape as `AgentStatus`.
    Graveyard,
    /// An off-thread image render (`Effect::RenderMermaid` / `Effect::OpenImage`)
    /// finished and landed its outcome on `runtime.image_results`. Payloadless
    /// wake — `apply_image_outcomes` drains it in the pre-recv scan. Same
    /// shape as `Graveyard`. One message for every producer: what the render
    /// *was* rides `ImageOrigin` on the outcome, not the wake.
    Image,
    /// A tab's away recap (`Effect::AwayRecap`) landed on `runtime.away_recaps`.
    /// Payloadless, same shape as `Image`; `apply_away_recaps` drains it in the
    /// pre-recv scan.
    AwayRecap,
    /// An agent's branch and worktree, for its row on the agent board, landed
    /// on `runtime.pickers.boards.places`. Payloadless, same shape as `AwayRecap`;
    /// `settle_agent_board` drains it before every wait.
    BoardPlaces,
    /// The boards' thread read or wrote one, and said so on
    /// `runtime.pickers.boards.files`. Payloadless, same shape as `BoardPlaces`;
    /// `settle_boards` drains it before every wait.
    BoardFiles,
    /// What a scope claim covers, or where a column's directory is, landed on
    /// `runtime.claim_looks`. Payloadless, same shape as `Image`;
    /// `apply_claim_looks` drains it in the pre-recv scan.
    ClaimLooks,
    /// The watch worker landed a note on `runtime.watch_notes`: it watches the
    /// listings asked for, one is too large to watch whole, or how far down it
    /// hears changed. Payloadless,
    /// same shape as `Image`; `apply_watch_notes` drains it in the pre-recv scan.
    WatchedFlat,
    /// A look at a repository's files found something new and landed it on
    /// `runtime.git_looks` — same shape as `Image`; `apply_git_looks` drains it
    /// in the pre-recv scan.
    GitLook,
    /// A move of the process cwd that the loop had stopped waiting for ended:
    /// `settle_process_cwd` looks where the process is now.
    ProcessCwd,
    /// An off-thread archive op (`Effect::Archive`) finished and landed its
    /// outcome on `runtime.archive_results` — a mount, a materialized member,
    /// or a staging cleanup. Payloadless wake of the same shape as
    /// `Graveyard`; `apply_archive_outcomes` drains it in the pre-recv
    /// scan. A mount's staging watch wakes with it too, for
    /// `settle_archive_edits` to take what the watch saw.
    Archive,
    /// An off-thread file op (`Effect::FileOp`) finished and landed its outcome on
    /// `runtime.file_results`.
    FileOp,
    /// A middle-click clipboard read (`Effect::PasteFromClipboard`) finished and
    /// landed its result on `runtime.pastes.clipboard`. Payloadless
    /// wake of the same shape as `Graveyard`; `apply_clipboard_pastes`
    /// drains it in the pre-recv scan and feeds the text to `handle_paste`.
    ClipboardPaste,
    /// An off-thread clipboard *write* finished and landed its outcome on
    /// `runtime.copies.said`, or `:copy-answer`'s read landed the answer on
    /// `runtime.copies.answers`. Payloadless, same shape as
    /// `ClipboardPaste`; `apply_clipboard_writes` drains both in the
    /// pre-recv scan, copies the answer and flashes how a write went.
    ClipboardCopy,
    /// An agent-wiring worker (`App::start_wiring`) installed or removed an
    /// agent's user-scope wiring and landed its outcome on
    /// `runtime.wiring`. Payloadless; `apply_wiring_outcomes` drains
    /// it in the pre-recv scan and flashes what happened.
    Wiring,
    /// The agent skill's worker (`App::start_skill_work`) wrote or removed its
    /// files and landed what it did on `runtime.skill_work`. Payloadless;
    /// `apply_skill_outcomes` drains it in the pre-recv scan.
    Skill,
    /// `J`'s off-thread default (`spawn_jump_default`) found its path, or
    /// didn't, and landed the answer on `runtime.jump_default_results`.
    /// Payloadless, same shape as `ClipboardPaste`; `apply_jump_defaults`
    /// drains it in the pre-recv scan.
    JumpDefault,
    /// A jarred tab's pane, launched on a worker (`start_jarred_pane`),
    /// landed on `runtime.pane_starts`, or a capture's host on
    /// `runtime.capture_starts`. Payloadless, same shape as `JumpDefault`;
    /// `apply_pane_starts` and `apply_capture_starts` drain it in the
    /// pre-recv scan.
    PaneStart,
    /// The debounced autosave reached the disk, or failed to
    /// (`App::start_autosave`), and landed on `runtime.autosaves`.
    /// Payloadless, same shape as `JumpDefault`; `apply_autosaves` drains it
    /// in the pre-recv scan.
    Autosave,
    /// The list of visited folders was written (`App::settle_visits`), or
    /// couldn't be, and landed on `runtime.visits`. Payloadless, same shape as
    /// `JumpDefault`; `settle_visits` drains it in the pre-recv scan.
    Visits,
    /// A `-r` picker session's jars answered (`App::judge_sessions`), and
    /// what they said landed on `runtime.sessions_judged`, or a folder of the
    /// session being restored did, on `runtime.disks.restores`. Payloadless, same
    /// shape as `JumpDefault`; `apply_sessions_judged` and
    /// `apply_places_looked` drain them in the pre-recv scan.
    SessionsJudged,
    /// The config of a start on a disk that didn't answer landed on
    /// `runtime.disks.launch`. Payloadless, same shape as `JumpDefault`;
    /// `apply_launch_read` drains it in the pre-recv scan.
    Launch,
    /// The switcher's closed rows (`spawn_closed_rows`) were read and landed
    /// on `runtime.closed.rows`. Payloadless, same shape as
    /// `JumpDefault`; `apply_closed_rows` drains it in the pre-recv scan.
    ClosedRows,
    /// A worker judged a batch of the watcher's events by the exclude files
    /// (`sources/ignored.rs`), and what it kept landed on
    /// `runtime.ignored_events`. Payloadless, same shape as `JumpDefault`;
    /// `drop_gitignored_fs_events` drains it in the pre-recv scan.
    IgnoredEvents,
    /// A worker looked at the shell tabs whose looks were due
    /// (`App::settle_shell_agents`), and what it saw landed on
    /// `runtime.shell_looks`. Payloadless, same shape as `JumpDefault`; that
    /// settle drains it.
    ShellAgents,
    /// A terminal attached to spyc's own jar, or left it. Payloadless:
    /// `settle_own_jar` reads which at the loop's top.
    OwnJar,
    /// spyc was continued after a stop from outside it (`kill -STOP`, then
    /// `fg`). Payloadless: `settle_continued` reads the count at the loop's
    /// top.
    Continued,
    /// The terminal has taken everything spyc wrote to it, with a frame or
    /// its look waiting for it (#2188, `crate::term_out`), or it answered a
    /// look late (#2212). Payloadless: `settle_terminal` draws or looks at
    /// the loop's top.
    Terminal,
    /// `W l`'s worktrees were read and dated (`worktree_list`) and landed on
    /// `runtime.pickers.worktree_rows.results`. Payloadless, same shape as
    /// `ClosedRows`; `apply_worktree_rows` drains it in the pre-recv scan.
    WorktreeRows,
    /// A make menu's Makefile was read (`Effect::ReadMakefile`) and landed on
    /// `runtime.makefile_reads`. Payloadless, same shape as `ClosedRows`;
    /// `apply_makefile_reads` drains it in the pre-recv scan.
    Makefile,
    /// A `:pane-info` read (`Effect::ReadPaneInfo`) landed on its project's
    /// `pane_info` flight. Payloadless, same shape as `Makefile`;
    /// `apply_pane_info_reads` drains it in the pre-recv scan.
    PaneInfo,
    /// A remote host's connect or disconnect (`Effect::Remote`) landed on
    /// the asking project's `remote_results` or on `runtime.pickers.hosts.ended`;
    /// `apply_remote_outcomes` and `apply_remote_ends` drain them. Or a step of
    /// an image pasted there did, on `runtime.pastes.far_images` (`apply_far_images`).
    Remote,
    /// An off-thread inventory op (`Effect::Inventory`) finished.
    Inventory,
    /// An off-thread MCP worktree op (create/remove/clean) finished and landed
    /// its outcome on `runtime.worktree_results`. Payloadless wake —
    /// `apply_worktree_outcomes` drains it in the pre-recv scan, re-applies the
    /// listing/context update, then answers the MCP client. Same shape as
    /// `Image`.
    WorktreeJob,
    /// A Lua script finished on the worker thread (`runtime.lua`). Payloadless
    /// wake — `handle_lua_done` drains the worker's outcome buffer in the
    /// pre-recv scan and translates the requests into effects/actions. Same
    /// shape as `WorktreeJob`, except the outcomes ride the worker's own
    /// channel (`LuaWorker::drain_outcomes`), not a `runtime.*_results` landing.
    Lua,
    /// An off-thread vertical-split preview reload (`kick_preview_reload`)
    /// finished and landed its outcome on `runtime.preview.landed`.
    /// Payloadless wake — `apply_preview_reloads` drains it in the
    /// pre-recv scan. Same shape as `Image`.
    PreviewReload,
    /// The stderr log's follower read what was appended to it and published a
    /// reading on its mailbox. Payloadless; `apply_stderr` takes the reading in
    /// the pre-recv scan.
    Stderr,
    /// Option B (`codex_pin`): an off-thread home-scoped scan landed a
    /// rollout snapshot in `codex_pin_pending`. Payloadless wake — the snapshot
    /// rides the landing, drained by `apply_codex_session_pins` in the pre-recv
    /// scan. Collapses to a Timeout like the other re-scan wakes.
    CodexSession,
    /// Where a tab's program is was looked up, and rides the tab's own channel.
    /// Payloadless; `settle_tab_folder` takes it before every wait.
    TabFolder,
}
