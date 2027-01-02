//! The **Runtime** half of the MVU split: every OS handle the loop owns —
//! channels, worker endpoints, pty hosts, threads.
//!
//! Extracted from `app/mod.rs`, which sat at 96.5% of its anti-monolith ceiling
//! with over half the file being field docs on this struct and `ViewState`. The
//! docs travelled with the fields; that proximity is the point of them.
//!
//! Fields are `pub(super)`, which from here is exactly the reachability they
//! had as private items of `app`: the whole `app` subtree, which is what the
//! handler, effect and loop-step modules read them through.

use super::landing::Landing;
use super::{
    AgentStatusCache, BackgroundTasks, Effect, FindPicker, Message, PendingCapture, archive_ops,
    file_ops, git_view_session, graveyard_ops, image_ops, inventory_ops, lua, lua_events,
    pager_stream, preview_ops, worktree_ops,
};
use crate::pane::{Pane, PaneTabs};

/// The per-project half of `Runtime` (#99, `docs/archive/PROJECTS_PLAN.md`
/// §1c): the bottom pane tabs, the two overlay-subprocess slots, a git view
/// still being built and the pager streams, which belong to one project's
/// columns and pagers. The active project's is reached through
/// [`Runtime::project`] / [`Runtime::project_mut`].
#[derive(Default)]
pub(super) struct ProjectRuntime {
    /// Bottom pane tabs (each owns a `PtyHost`).
    pub(super) pane_tabs: Option<PaneTabs>,
    /// Its agents started fresh, their conversations never learned.
    pub(super) fresh_starts: super::session_restore::unlearned::FreshStarts,
    /// `:pane-info`'s reads in this project.
    pub(super) pane_info: super::activity_diagnostics::pane_info::Flight,
    /// Where this project's `:remote connect` lands (`Effect::RemoteConnect`).
    pub(super) remote_results: Landing<super::remote_host::RemoteLanded>,
    /// The hosts this project is connecting now, by name: one connect a
    /// host at a time, each told from the next by what its worker knows it by.
    pub(super) remote_connecting: std::collections::HashMap<String, std::sync::Arc<()>>,
    /// Top-area overlay subprocess (`V`/`D`/`;`) — a `PtyHost`. The LEFT
    /// column's (or single / no-split / full-frame `;cmd`) editor / `$PAGER`.
    pub(super) top_overlay: Option<Pane>,
    /// The RIGHT column's editor / huge-file `$PAGER` overlay PTY in a vertical
    /// split — its own slot so a `V`/`D` in `b` coexists with one in `a` rather
    /// than evicting it (the dual-overlay twin of [`Self::top_overlay`]). Only
    /// ever holds an auto-dismiss editor/pager (never a `;cmd`), so it has no
    /// await-dismiss state. `None` outside a split or when `b` has no overlay.
    pub(super) top_overlay_right: Option<Pane>,
    /// What `top_overlay` and `top_overlay_right` show, for a refusal to name:
    /// a file's name, or a `;cmd`'s command.
    pub(super) overlay_shows: (String, String),
    /// A git view whose model is being built off-thread, before any pager is
    /// mounted. `drain_pending_git_view` mounts the overlay only when a
    /// non-empty model arrives (an empty result just flashes "no changes"), so
    /// `gd` over a clean path doesn't pop an overlay up and tear it back down.
    /// The drain reads the active project's only, so a view opened here mounts
    /// in this project's pager when it is next in view.
    pub(super) pending_git_view: Option<git_view_session::PendingGitView>,
    /// The overlay pager stream (grep / git view), drained into this project's
    /// `pager` by `drain_pager_stream`, id-gated against its `stream_id`. The
    /// drain reads the active project's only, so a stream left running here
    /// waits in its channel until this project is next in view.
    pub(super) pager_stream: Option<Box<dyn pager_stream::PagerStream>>,
    /// The large files being read for this project's pagers
    /// (`pager_handler::loading`), drained as `pager_stream` is.
    pub(super) file_loads: Vec<super::pager_handler::FileLoad>,
    /// Where a markdown page of this project laid out for another width lands
    /// (`settle_outlines`).
    pub(super) laid_out: Landing<super::pager_handler::LaidOut>,
    /// The lower-pane stream (agent transcript), drained into this project's
    /// `scroll_pager`. Kept in its own slot so starting a grep or git view
    /// does not kill a transcript still loading. Stashed / restored alongside
    /// the scroll pager by `stash/restore_scrollback_pager_to_active_tab`.
    pub(super) scroll_stream: Option<Box<dyn pager_stream::PagerStream>>,
    /// In-flight streams parked while their scrollback pager is stashed on a
    /// tab of this project that is not the active one, keyed by the pager's
    /// `stream_id`. Kept here rather than on the `pane::TabEntry` because
    /// `PagerStream` is an `app` type and the dependency runs `app → pane`
    /// only. Re-installed into `scroll_stream` by
    /// `restore_active_tab_scrollback_pager`.
    pub(super) stashed_pager_streams:
        std::collections::HashMap<u32, Box<dyn pager_stream::PagerStream>>,
    /// The columns a worker is looking for the folder of
    /// (`App::settle_gone_columns`).
    pub(super) gone_looks: Vec<(super::state::Side, std::path::PathBuf)>,
    /// The columns whose folder a worker is reading again (`App::reread`).
    pub(super) relists: Vec<super::navigate::Relist>,
    /// The agents that wait for a folder to open.
    pub(super) folder_answers: Vec<super::navigate::FolderAnswer>,
}

/// A parked `wait_for_scope_clear` MCP call: the caller's resolved owner key +
/// queried paths, the deadline it times out at, and the one-shot reply sender
/// the loop fires once its scope clears / the deadline passes. Held in
/// `Runtime` (an OS handle + a clock instant, not domain state).
pub(super) struct PendingScopeWait {
    pub(super) owner: String,
    pub(super) paths: Vec<String>,
    pub(super) deadline: std::time::Instant,
    pub(super) reply: std::sync::mpsc::Sender<crate::mcp_cmd::McpResponse>,
    /// Its number, when its connection may end it (`McpCommand::WaitEnded`).
    pub(super) call: Option<u64>,
}

/// The requests of which only the newest counts, each numbered as it is made.
#[derive(Default)]
pub(super) struct Latest {
    /// The newest `J` default request; an answer to any other is stale.
    pub(super) jump_default: u64,
    /// Held while the newest `J` default is wanted of another host: letting it
    /// go ends the look there.
    pub(super) jump_wanted: Option<std::sync::Arc<()>>,
    /// The switcher opened last; rows read for any other are stale.
    pub(super) closed_rows: u64,
}

/// One `^d`'s handover, from its ask to the handover once its session jar
/// is bound: what it carries across the names it tries and the starts it
/// waits on; whether a `:detach`'s session jar starts; which archives'
/// unwritten changes may go with this spyc, however it ends, and which claims
/// do; and the closes spyc waits for before it goes.
#[derive(Default)]
pub(super) struct HandoverState {
    /// `^d` in a plain spyc, for the loop to save the session and start its
    /// jar before it hands over (`App::prepare_handover`).
    pub(super) asked: bool,
    /// The user let the `:upgrade` now pending drop an archive's unwritten
    /// changes (`detach::Leaving`).
    pub(super) drop_unwritten: bool,
    /// What the question about leaving that is up, or the last one, was asked
    /// over (`App::settle_leave_question`).
    pub(super) asked_over: Option<super::detach::AskedOver>,
    /// The archives whose unwritten changes the person was asked about and
    /// let go, by a quit or `spyc shutdown` too.
    pub(super) unwritten: super::archive::Unwritten,
    /// The claims of the restores here, which go as this spyc quits.
    pub(super) kept_claims: Vec<crate::state::sessions::claim::Kept>,
    /// `^d`'s session jar is starting on a worker (`App::prepare_handover`).
    pub(super) starting: bool,
    /// A `:detach project` or `:detach tab`'s session jar is starting on a
    /// worker (`App::start_moved_session`): input and what changes the
    /// session are held as while `starting`, and `^d` stops a wait said to be
    /// slow (#2037).
    pub(super) moving: bool,
    /// How many names this `^d` found another session's jar bound at.
    pub(super) names_taken: u8,
    /// Set when the user stops waiting for the start's jar, which it then
    /// ends; a new one for each start.
    pub(super) stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Whether the start said its jar hasn't answered, so `^d` again stops
    /// waiting.
    pub(super) slow: bool,
    /// A wait said to be slow, which `^d` stops, has landed, and no input has
    /// come since: the next `^d` was pressed for that wait, and detaches
    /// nothing (#2176).
    pub(super) spent_ctrl_d: bool,
    /// The name the session went by before this `^d` took another, which
    /// it goes by again when the `^d` stays.
    pub(super) first_name: Option<String>,
    /// This spyc's hold on the name its session goes by, handover or not, so
    /// no launch draws it (`App::settle_name_hold`).
    pub(super) name_hold: Option<crate::state::name_hold::NameHold>,
    /// A handover, for `lib.rs` once the loop ends.
    pub(super) handover: Option<super::detach::Handover>,
    /// Who asked for this handover from another terminal (`spyc attach -d`).
    pub(super) taker: Option<crate::mcp::Taker>,
    /// What was typed at this terminal for that session wasn't kept: a prompt
    /// left open, or input dropped as its jar started.
    pub(super) typed: bool,
    /// The `^d`, `:upgrade` or other spyc's request that waits for a start
    /// under way.
    pub(super) start_wait: super::detach::StartWait,
    /// What the user did since, and the `^d` or `:upgrade` its end began.
    pub(super) at_work: super::detach::AtWork,
    /// The second `^d` the first asked for.
    pub(super) ask: super::detach::DetachAsk,
    /// The `^d` that waits for a program to read its input.
    pub(super) read_wait: super::detach::ReadWait,
    /// `:upgrade`'s look at the installed spyc.
    pub(super) upgrade_ask: super::detach::UpgradeAsk,
    /// The `spyc/upgrade`s accepted, their answers still to be written.
    pub(super) upgrade_answers: super::detach::AnswersDue,
    /// How many `^c` had come as spyc began to leave, from where one leaves what
    /// runs on another host (`App::ctrl_c_leaves_far`).
    pub(super) leaves_at: Option<u32>,
    /// A test's `^c`, beside the process's.
    #[cfg(test)]
    pub(super) interrupts: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// A test's bound on the wait for programs on other hosts at a quit.
    #[cfg(test)]
    pub(super) far_wait: Option<std::time::Duration>,
    /// How long a quit has waited for other hosts alone (`App::waited_far`).
    pub(super) far_waited: std::cell::Cell<std::time::Duration>,
    /// The closed tabs' and captures' programs still ending, which a handover
    /// and a quit wait for (`App::see_closes_out`).
    pub(super) closes: crate::pane::Closes,
    /// The starts on other hosts, among `Runtime::pane_starts`.
    pub(super) far_starts: super::pane_starts::FarStarts,
}

impl HandoverState {
    /// Whether a session jar `^d` or a `:detach` hands a session to is
    /// starting, so input and whatever changes the session wait for it.
    pub(super) const fn held(&self) -> bool {
        self.starting || self.moving
    }
}

/// How many times spyc has been continued (`SIGCONT`), counted by its signal
/// thread, and how many the loop has taken the terminal back for.
#[derive(Default)]
pub(super) struct Continues {
    pub(super) count: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub(super) seen: u64,
}

/// The reads of the columns' folders: whether the watcher-driven one runs, and
/// whether another was asked for meanwhile ([`Runtime::listing_refresh`]).
#[derive(Default)]
pub(super) struct ListingRefresh {
    pub(super) inflight: bool,
    pub(super) dirty: bool,
    /// The column and the folder in it that the read in flight is of.
    pub(super) of: Option<(
        super::state::ProjectId,
        super::state::Side,
        std::path::PathBuf,
    )>,
    /// The listings the watch worker said it watches; none from the moment it is
    /// asked for others until it says so of them.
    pub(super) listening: Vec<std::path::PathBuf>,
    /// How many times the watch worker was asked for others: the last's number.
    pub(super) watch_asked: u64,
    /// The folder reads that haven't landed, over every project
    /// (`App::let_out`), oldest first.
    pub(super) out: Vec<super::navigate::ReadOut>,
    /// How many `FileOp::PageFile`s are out, for a test that waits for them.
    #[cfg(test)]
    pub(super) paging: usize,
}

/// The two channels to the background git worker; neither end in the test
/// harness, which has none.
#[derive(Default)]
pub(super) struct GitWorker {
    /// Git worker → main thread results, generation-gated, applied via
    /// `apply_git_worker_result`. The forwarder thread takes this once in
    /// `run()` and bridges it onto the unified `Message` channel.
    pub(super) results: Option<std::sync::mpsc::Receiver<super::state::GitWorkerResult>>,
    /// Main thread → git worker requests. The Model records desired
    /// requests in `state.git_cache.pending_git_requests` (it owns no channel); the
    /// run loop drains that outbox through this sender via
    /// `flush_git_requests`, and a look at a repository's files sends the look
    /// at its exclude files on.
    pub(super) requests: Option<std::sync::mpsc::Sender<super::state::GitWorkerRequest>>,
}

impl GitWorker {
    /// Around the loop's ends of a running worker's channels.
    pub(super) const fn wired(
        results: std::sync::mpsc::Receiver<super::state::GitWorkerResult>,
        requests: std::sync::mpsc::Sender<super::state::GitWorkerRequest>,
    ) -> Self {
        Self {
            results: Some(results),
            requests: Some(requests),
        }
    }
}

/// The channel agents' MCP requests reach the loop by.
pub(super) struct McpRequests {
    /// `run()` `.take()`s it into the forwarder thread, which re-sends each as
    /// `Message::Mcp`.
    pub(super) arriving: Option<std::sync::mpsc::Receiver<crate::mcp_cmd::McpRequest>>,
    /// Where a remote tab's agent sends what it asks (`mcp::far`); `None` when
    /// this spyc serves no agent.
    pub(super) far_tools: Option<std::sync::mpsc::Sender<crate::mcp_cmd::McpRequest>>,
}

impl McpRequests {
    /// What arrives by `arriving`, no remote tab's agent served.
    const fn arriving_by(
        arriving: Option<std::sync::mpsc::Receiver<crate::mcp_cmd::McpRequest>>,
    ) -> Self {
        Self {
            arriving,
            far_tools: None,
        }
    }
}

/// The off-thread reloads of the vertical-split preview (`preview_ops`).
#[derive(Default)]
pub(super) struct PreviewReloads {
    /// Where the worker of `kick_preview_reload` lands its outcome, waking the
    /// loop with `Message::Wake(Wake::PreviewReload)`; `apply_preview_reloads`
    /// drains it each pre-recv scan.
    pub(super) landed: Landing<preview_ops::PreviewOutcome>,
    /// The in-flight guard, cleared by that drain, that collapses a burst of
    /// saves to one trailing re-render.
    pub(super) reloading: bool,
}

/// The **Runtime** cluster — IO handles (channels, worker endpoints, pty hosts,
/// threads) held disjointly from the domain Model (`App.state`) and the
/// render/derived `ViewState`.
pub(super) struct Runtime {
    pub(super) git_worker: GitWorker,
    pub(super) mcp: McpRequests,
    /// Clone of the unified-channel sender; pane wake closures clone it to push
    /// `Wake::Pane`. `None` before `run()` / in the test harness.
    pub(super) pane_wake_tx: Option<std::sync::mpsc::Sender<Message>>,
    /// spyc's link to its own jar, when it runs in one.
    pub(super) own_jar: Option<crate::pane::jar::session::OwnJar>,
    /// Where sessions' own jars are, for `:name` to refuse a name another
    /// session goes by. `None` in the test harness.
    pub(super) sessions_dir: Option<std::path::PathBuf>,
    /// The own jar's attach the loop has set the terminal up for.
    pub(super) attach: super::own_screen::Attach,
    /// The times spyc has been continued (`SIGCONT`).
    pub(super) continues: Continues,
    /// The SSH agent this spyc's tabs reach, and where their links to it are.
    pub(super) ssh: TabAgent,
    /// The session's event log has a terminal attached that hasn't left.
    pub(super) terminal_noted: bool,
    /// A `^d` in spyc's own jar, for the loop to carry out with the terminal.
    pub(super) detach_pending: bool,
    /// How many input events the input reader has sent the loop
    /// (`proc::spawn_input_reader`), and how many the loop has taken: a
    /// prompt drawn after the reader had sent N takes only input N+1 on
    /// (`orphan_jars`).
    pub(super) inputs_read: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub(super) inputs_handled: u64,
    /// `^d`'s handover ([`HandoverState`]).
    pub(super) handover_state: HandoverState,
    /// Where that worker's start lands.
    pub(super) handover_starts: Landing<super::landing::Progress<super::detach::HandoverStart>>,
    /// The id of the save the `^d` or `:detach` that started this spyc made.
    pub(super) handed_save: Option<u64>,
    /// `:upgrade`, for the loop to look for the new binary.
    pub(super) upgrade_pending: bool,
    /// The binary spyc started from, to tell a new install (`:upgrade`).
    pub(super) started_from: Option<super::detach::BinaryStamp>,
    /// The same sender, for a wake made before `run()` installed it: a
    /// startup tab's pane, and its jar's start, wake the loop once it runs.
    pub(super) loop_wake: std::sync::Arc<std::sync::OnceLock<std::sync::mpsc::Sender<Message>>>,
    /// Monotonic `SinkId` allocator (never reused).
    pub(super) next_sink_id: u64,
    /// The debounced autosave: what was last saved, and the next save.
    pub(super) autosave: super::session::Autosave,
    /// The autosave in flight, on its worker (`session::autosave_worker`).
    pub(super) autosaves: Landing<super::session::Autosaved>,
    /// The list of visited folders, on its way to the disk.
    pub(super) visits: super::navigate::VisitWrites,
    /// A deferred terminal scrollback snapshot: when to take it, and which tab
    /// asked for it. `Some` only between `open_pane_scroll_pager` arming the
    /// settle and `settle_pane_scroll` taking the shot, so idle stays 0 dps.
    ///
    /// The tab index is part of it because the settle window is real time the
    /// user can act in — switching tabs mid-window must abandon the snapshot
    /// rather than mount a different pane's history.
    pub(super) pane_scroll_settle: Option<(std::time::Instant, usize)>,
    /// `wait_for_scope_clear`: parked MCP waiters, each holding the one-shot
    /// reply sender the loop fires (from `settle_scope_waiters`) once its scope
    /// clears or its deadline passes. In `Runtime` — it owns OS handles (the
    /// reply channel) + a clock instant, never the pure Model.
    pub(super) scope_waiters: Vec<PendingScopeWait>,
    /// How many workers the user may be waiting on are cooking
    /// ([`super::cooking`]); each holds a guard while it runs.
    pub(super) cooking: super::cooking::Cooking,
    /// Every open project's runtime, keyed by id — an id-addressed side
    /// table (unlike `AppState::projects`, which is ordered for the
    /// switcher). The active one is reached through
    /// [`Self::project`] / [`Self::project_mut`]; a tab's owner through
    /// [`Self::project_of_pane`] / [`Self::tab_of_pane`].
    pub(super) projects: std::collections::HashMap<super::state::ProjectId, ProjectRuntime>,
    /// Which of `projects` the active-project accessors resolve to. Tracks
    /// `AppState::active`.
    pub(super) active: super::state::ProjectId,
    /// The embedded Lua engine worker — lazy-spawned on first use
    /// (`ensure_lua_worker`), `None` until then / when disabled (`--no-lua`,
    /// `:lua off`) / in the test harness. Owns the interpreter thread; the
    /// non-`Send` `mlua::Lua` lives entirely inside it and never moves to the
    /// main thread.
    pub(super) lua: Option<crate::lua::LuaWorker>,
    /// `init.lua`'s `spyc.map` / `spyc.command` / `spyc.on` registrations,
    /// keyed by trigger → worker-side `fn_id`. Rebuilt from scratch on every
    /// `init.lua` (re)load; empty until then.
    pub(super) lua_registry: lua::LuaRegistry,
    /// The in-flight Lua job (name + watchdog window start), for the runaway
    /// "keep waiting? [y/N]" prompt. `Some` only while a job runs; cleared when
    /// its outcome drains. The `Instant` it carries is an OS-ish clock value,
    /// correctly in `Runtime` (never the pure Model).
    pub(super) lua_inflight: Option<lua::LuaInflight>,
    /// The project the jobs now in the Lua worker were started in, for
    /// `handle_lua_done` to apply a finished script's requests only there.
    /// Set by a submit with nothing in flight (`submit_lua_job`): a key or an
    /// event is refused while a script runs, and an `init.lua` reload queued
    /// behind one must not claim the running script's requests. Unlike
    /// `lua_inflight`, it outlives the first outcome of an event's run of
    /// handlers.
    pub(super) lua_origin: super::state::ProjectId,
    /// Bookkeeping for `spyc.on` event dispatch (the Tier-C seam). Tracks the
    /// last-fired baselines so `settle_lua_events` fires only on a genuine
    /// change, plus the re-entrancy guard that stops a Lua event handler whose
    /// own request re-triggers the same event from looping. Rebuilt from
    /// scratch on `:lua off` (the registries go too).
    pub(super) lua_events: lua_events::LuaEventState,
    /// The one visible strip subscription; dropping it cancels its workers.
    pub(super) agent_hud: Option<super::agent_hud::collector::Collector>,
    /// In-flight foreground `!` capture (owns a `PtyHost`).
    pub(super) pending_capture: Option<PendingCapture>,
    /// Backgrounded `!` tasks (each owns a `PtyHost`).
    pub(super) background_tasks: BackgroundTasks,
    /// Active F-finder (holds the walker thread's receiver).
    pub(super) find_picker: Option<FindPicker>,
    /// Monotonic pager-stream id (stale-stream guard), shared across all
    /// stream kinds and every project.
    pub(super) next_stream_id: u32,
    /// Off-render-thread agent-status resolve: its landing, and whether one is
    /// in flight, which the drain clears (see `active_agent_status` /
    /// `apply_landed_agent_status`).
    pub(super) agent_status_pending: Landing<AgentStatusCache>,
    pub(super) agent_status_refreshing: bool,
    /// Option B (`codex_pin`): the off-thread home-scoped scan's landing. A
    /// worker lands a rollout snapshot here and wakes the loop with
    /// `Message::Wake(Wake::CodexSession)`; `apply_codex_session_pins` assigns
    /// session uuids to unpinned codex tabs.
    pub(super) codex_pin_pending: Landing<super::codex_pin::Look>,
    pub(super) codexes: super::codex_pin::Codexes,
    /// The graveyard's work off the loop: where it lands, and the counts out.
    pub(super) graveyard: graveyard_ops::GraveyardWork,
    /// Where each `-r` picker session's worker lands what its jars said
    /// (`App::judge_sessions`), before waking the loop with
    /// `Wake::SessionsJudged`; `apply_sessions_judged` drains it every
    /// pre-recv scan.
    pub(super) sessions_judged: super::session_picker::Judging,
    /// What waits for a disk that may not answer.
    pub(super) disks: Disks,
    /// The handover lock of the session a `:detach` moves out, by its saved
    /// id, held until its jars are let go (`state::handover_lock`).
    pub(super) handover_lock: Option<(u64, std::fs::File)>,
    /// What agent-wiring workers did, and the offers to wire that wait.
    pub(super) wiring: super::wiring::WiringWork,
    /// Where the agent skill's worker (`App::start_skill_work`) lands what it
    /// did, before waking the loop with `Wake::Skill`; `apply_skill_outcomes`
    /// drains it every pre-recv scan.
    pub(super) skill_work: Landing<super::skill::SkillOutcome>,
    /// Where every off-thread image render lands — a mermaid diagram
    /// (`Effect::RenderMermaid`) and an image file (`Effect::OpenImage`) share
    /// it. The worker lands an `ImageOutcome` here and wakes with
    /// `Message::Wake(Wake::Image)`; `apply_image_outcomes` drains it each pre-recv scan
    /// and installs or flashes the result. Same shape as `graveyard.results`.
    /// Each outcome is tagged with the project that started it
    /// (`App::spawn_image_work`).
    pub(super) image_results: Landing<(super::state::ProjectId, image_ops::ImageOutcome)>,
    /// Where the watch worker lands what it says of the listings it watches,
    /// waking the loop with `Wake::WatchedFlat`; `apply_watch_notes` drains it.
    pub(super) watch_notes: Landing<super::watch::WatchNote>,
    /// Where a look at a repository's files lands when it found something new
    /// (`app::git_look`), waking the loop with `Wake::GitLook`;
    /// `apply_git_looks` drains it.
    pub(super) git_looks: Landing<super::state::GitLook>,
    /// The moves of the process cwd that a disk holds.
    pub(super) cwd_moves: super::process_cwd::Moves,
    /// Recaps of tabs seen again after finishing out of view (`Effect::AwayRecap`),
    /// woken by `Message::Wake(Wake::AwayRecap)` and drained by `apply_away_recaps`.
    pub(super) away_recaps: super::away_recap::AwayRecaps,
    /// What the agent board, the remote hosts and `W l` have learnt off the loop.
    pub(super) pickers: Pickers,
    /// What each scope claim covers and where each open column is
    /// (`app::claimed_files`), woken by `Wake::ClaimLooks` and drained by
    /// `apply_claim_looks`.
    pub(super) claim_looks: Landing<super::claimed_files::Looked>,
    /// Where off-thread archive ops (`Effect::Archive`) land: mount,
    /// materialize, clean. Same shape as `graveyard.results` — the worker lands
    /// and wakes with `Message::Wake(Wake::Archive)`, `apply_archive_outcomes` drains.
    /// Each outcome is tagged with the project that started it
    /// (`App::spawn_archive_op`).
    pub(super) archive_results: Landing<(super::state::ProjectId, archive_ops::ArchiveOutcome)>,
    /// What each archive worker has of the loop's: the flag that cancels a read,
    /// and where a worker notes what it extracts.
    pub(super) archive_shared: super::archive::Shared,
    /// An effect parked across the mount-size prompt, with the archive it's
    /// waiting for: a `ChangeDir` into a not-yet-mounted archive whose size asked
    /// a question first. A `PromptKind` is plain data and an `Effect` is not, so
    /// the in-flight half waits here — beside `archive_shared`, the other piece of
    /// in-flight mount state.
    pub(super) archive_mount_then: Option<(std::path::PathBuf, Box<Effect>)>,
    /// The archives that are to ask before they open, oldest first, while another
    /// question or a prompt is up (`App::offer_waiting_mount`).
    pub(super) archive_asks: Vec<super::archive::WaitsToAsk>,
    /// Archive reads in flight, by the path each reads, with the requests that
    /// joined each (`App::join_read`): one read of an archive at a time.
    pub(super) archive_reads:
        std::collections::HashMap<std::path::PathBuf, Vec<super::archive::Joined>>,
    /// Archives being written (`App::start_write`): a write in flight owns its
    /// archive.
    pub(super) archive_writes:
        std::collections::HashMap<std::path::PathBuf, crate::archive::journal::StagedStats>,
    /// The archives being read again after their write, with the edits it didn't
    /// carry held aside until each is mounted again
    /// (`App::restore_late_edits`). One whose re-read failed stays.
    pub(super) archive_held:
        std::collections::HashMap<std::path::PathBuf, std::sync::Arc<super::archive::ReadBack>>,
    /// Each mount's watch on its staging folder, by archive
    /// (`App::note_staging_edits`). A mount without one is checked for
    /// edits by statting every member it recorded.
    pub(super) staging_watches:
        std::collections::HashMap<std::path::PathBuf, super::archive::StagingWatch>,
    /// Members' staged copies handed to an editor as private copies
    /// (`App::editor_target`), put back by `App::put_back_edits`.
    pub(super) editor_copies: Vec<super::archive::EditorCopy>,
    /// Where off-thread file operations land, each tagged with the project
    /// that started it (`App::spawn_file_op`).
    pub(super) file_results: Landing<(super::state::ProjectId, file_ops::FileOutcome)>,
    /// What is pasted by way of a worker.
    pub(super) pastes: Pastes,
    /// Where `J`'s off-thread default lands (`spawn_jump_default`).
    /// Drained by `apply_jump_defaults`, which keeps only the answer to
    /// `latest.jump_default`.
    pub(super) jump_default_results: Landing<super::jump_default::JumpDefaultAnswer>,
    /// Where a jarred tab's pane lands once a worker launched it
    /// (`start_jarred_pane`); `apply_pane_starts` puts it in its tab.
    pub(super) pane_starts: Landing<super::pane_starts::PaneStart>,
    /// A restarted tab, and what its last program was found to have left running
    /// (`App::look_for_what_it_left`), said by `apply_pane_starts`.
    pub(super) left_running: Landing<Option<(String, String)>>,
    /// Where a capture's host lands once a worker started its jar
    /// (`capture_host`); `apply_capture_starts` puts it in its capture or
    /// task.
    pub(super) capture_starts: Landing<super::capture_starts::CaptureStart>,
    /// The capture jar starts' ids, and the `^C`s kept for them.
    pub(super) capture_start_ids: super::capture_starts::StartIds,
    /// The look for jars no spyc owns, and what it found (`app::orphan_jars`).
    pub(super) orphan_jars: super::orphan_jars::OrphanJars,
    /// Where that look's finds land.
    pub(super) orphan_results: Landing<Vec<crate::pane::jar::orphans::Orphan>>,
    /// Why each jar a discard of jars no spyc owns couldn't end didn't.
    pub(super) orphan_discards: Landing<Vec<super::orphan_jars::NotEnded>>,
    /// This session's upgrades of its jars (`app::jar_upgrades`).
    pub(super) jar_upgrades: super::jar_upgrades::JarUpgrades,
    /// What each look at a tab's jar came to: the tab's id and label too.
    pub(super) jar_upgrade_results: Landing<(String, String, super::jar_upgrades::Looked)>,
    /// A detached project's session jar, started or not (`project_move`).
    pub(super) moved_starts: Landing<super::landing::Progress<super::project_move::MovedStart>>,
    /// Those starts still waited for, each with its stop.
    pub(super) moved_waits: Vec<super::project_move::MovedWait>,
    /// Another session's spyc, asked to let its session go (`:attach project`).
    pub(super) attach_releases: super::project_move::Releases,
    /// This spyc let its session go to another (`spyc/release`): it saves
    /// nothing more and signals no tab on its way out.
    pub(super) released: bool,
    /// The released session's save, once `spyc/release` has answered: its
    /// jars are sent their queues and let go as this spyc quits, once the
    /// socket thread says it wrote the answer, and kept without that word.
    pub(super) release_on_quit:
        Option<(super::detach::SavedReleased, crate::mcp_cmd::ReleaseAnswer)>,
    /// The place every tab's jar starts in: this user's when `None`, a
    /// test's own otherwise.
    pub(super) jar_place: Option<crate::pane::jar::Place>,
    /// The newest of each kind of request only the newest of which counts.
    pub(super) latest: Latest,
    /// The watcher's events a worker judges by the exclude files, and those
    /// it kept. Drained by `drop_gitignored_fs_events`.
    pub(super) ignored_events: super::sources::IgnoredEvents,
    /// The looks for agents in shell tabs that a worker is taking. Drained by
    /// `settle_shell_agents`.
    pub(super) shell_looks: super::shell_agents::Looks,
    pub(super) closed: super::recently_closed::Closed,
    /// The make menu's Makefile reads.
    pub(super) makefile_reads: super::make_menu::MakefileReads,
    pub(super) copies: super::clipboard::CopyWork,
    /// The watcher-driven listing refresh (`FileOp::RefreshListing`) reads the
    /// dir off-thread; `inflight` keeps a single read in flight at a time, and
    /// `dirty` records a refresh requested while one was running so the result
    /// handler can re-spawn for the latest state. See `App::spawn_listing_refresh`.
    pub(super) listing_refresh: ListingRefresh,
    /// Where off-thread inventory operations land, tagged with the project
    /// that started them.
    pub(super) inventory_results:
        Landing<(super::state::ProjectId, inventory_ops::InventoryOutcome)>,
    /// Where off-thread MCP worktree create/remove/clean ops land. The
    /// worker lands a `WorktreeOutcome` (result + the MCP reply channel) here
    /// and wakes with `Message::Wake(Wake::WorktreeJob)`; `apply_worktree_outcomes`
    /// drains it each pre-recv scan, re-applies refresh+context, then replies.
    pub(super) worktree_results: Landing<worktree_ops::WorktreeOutcome>,
    pub(super) preview: PreviewReloads,
    /// Where a long search in a table lands (`pager_handler::table`).
    pub(super) table_finds: Landing<super::pager_handler::TableFound>,
    /// Terminal graphics-protocol capability (Kitty/iTerm2/Sixel/halfblocks +
    /// font cell size), detected at startup before the input reader spawns,
    /// and on each attach with it parked: the probe reads stdin (the #444 rule).
    /// `None` ⇒ detection failed / no graphics; the mermaid `View` mode then
    /// reports "no image protocol". Cloned into the render worker by `run_effects`.
    pub(super) picker: Option<ratatui_image::picker::Picker>,
    /// The terminal took the kitty keyboard flag at startup, so `Shift-Esc`
    /// reaches spyc apart from `Esc` (`esc_guard`).
    pub(super) shift_esc: bool,
    /// Where a confirmed quit writes the browsed directory (`--cwd-file`,
    /// `App::write_cwd_file`).
    pub(super) cwd_file: Option<std::path::PathBuf>,
    /// This run's stderr log, and the worker following it.
    pub(super) stderr_log: super::stderr_log::StderrLog,
    /// The writer of the session's event log, once `run` started it.
    pub(super) event_writer: Option<super::events::EventWriter>,
    /// The session's lines from before this spyc, read back by the writer.
    pub(super) events_earlier: Landing<crate::state::event_log::Earlier>,
}

/// The SSH agent a spyc's tabs reach through links of their own
/// (`pane::ssh_agent`).
#[derive(Default)]
pub(super) struct TabAgent {
    /// The agent the links point at: this spyc's terminal's.
    pub(super) agent: Option<std::path::PathBuf>,
    /// The directory the links are in (`pane::ssh_agent::links_dir`).
    pub(super) links: Option<std::path::PathBuf>,
    /// When the running tabs' links were last made (`app::ssh_links`).
    pub(super) freshened: Option<super::ssh_links::Freshened>,
}

impl TabAgent {
    /// This spyc's, from its environment. Not a unit test's: its tabs would
    /// link into this user's own runtime directory.
    fn here() -> Self {
        if cfg!(test) {
            Self::default()
        } else {
            Self {
                agent: crate::pane::ssh_agent::from_env().and_then(Result::ok),
                links: crate::pane::ssh_agent::links_dir(),
                freshened: None,
            }
        }
    }
}

/// Where what is read or sent for a paste lands.
#[derive(Default)]
pub(super) struct Pastes {
    /// The middle click's clipboard read (`Effect::PasteFromClipboard`), landed
    /// with `Wake::ClipboardPaste`; `apply_clipboard_pastes` drains it. A middle
    /// click is cheap to repeat, so reads can overlap, and each lands its own
    /// result.
    pub(super) clipboard: Landing<std::io::Result<String>>,
    /// What came of each image pasted at an agent on another host
    /// (`app::far_images`), landed with `Wake::Remote`; `apply_far_images`
    /// drains it.
    pub(super) far_images: Landing<super::far_images::ImageLanded>,
}

/// What three pickers have learnt off the loop.
#[derive(Default)]
pub(super) struct Pickers {
    /// What the agent board looks up off the loop, and the boards on disk.
    pub(super) boards: super::agent_board::Boards,
    /// What the remote hosts' picker knows (`Space h`).
    pub(super) hosts: super::remote_hosts::Known,
    /// `W l`'s worktrees, read and dated off the loop (`worktree_list`).
    pub(super) worktree_rows: super::worktree_picker::RowReads,
}

/// What waits for a disk that may not answer (#2675).
#[derive(Default)]
pub(super) struct Disks {
    /// The restore that waits for one, and where the looks at a session's
    /// folders land before waking the loop with `Wake::SessionsJudged`;
    /// `apply_places_looked` drains them every pre-recv scan.
    pub(super) restores: super::session_restore::waiting::Restores,
    /// The start that went on without its folder's config, and where that
    /// lands before waking the loop with `Wake::Launch`; `apply_launch_read`
    /// drains it every pre-recv scan.
    pub(super) launch: super::bootstrap::launch::Launch,
    /// The repositories a `:why-git` still reads.
    pub(super) git_reports: super::commands::GitReports,
}

impl Runtime {
    /// Build a fresh `Runtime` around `active`'s (empty) `ProjectRuntime`.
    /// `git_worker` / `mcp_cmd_rx` are the one real
    /// difference between the production and test-harness callers (the
    /// harness drives neither the git worker nor the MCP socket), so they
    /// stay parameters rather than being hardcoded here.
    pub(super) fn new(
        git_worker: GitWorker,
        mcp_cmd_rx: Option<std::sync::mpsc::Receiver<crate::mcp_cmd::McpRequest>>,
        active: super::state::ProjectId,
    ) -> Self {
        Self {
            git_worker,
            mcp: McpRequests::arriving_by(mcp_cmd_rx),
            pane_wake_tx: None,
            own_jar: None,
            sessions_dir: None,
            attach: super::own_screen::Attach::default(),
            continues: Continues::default(),
            ssh: TabAgent::here(),
            terminal_noted: false,
            detach_pending: false,
            inputs_read: std::sync::Arc::default(),
            inputs_handled: 0,
            handover_state: HandoverState::default(),
            handed_save: None,
            handover_starts: Landing::default(),
            upgrade_pending: false,
            started_from: None,
            loop_wake: std::sync::Arc::default(),
            next_sink_id: 0,
            autosave: super::session::Autosave::default(),
            autosaves: Landing::default(),
            visits: super::navigate::VisitWrites::default(),
            pane_scroll_settle: None,
            scope_waiters: Vec::new(),
            cooking: super::cooking::Cooking::default(),
            projects: std::collections::HashMap::from([(active, ProjectRuntime::default())]),
            active,
            lua: None,
            lua_registry: lua::LuaRegistry::default(),
            lua_inflight: None,
            lua_origin: active,
            lua_events: lua_events::LuaEventState::default(),
            agent_hud: None,
            pending_capture: None,
            background_tasks: BackgroundTasks::new(),
            find_picker: None,
            next_stream_id: 0,
            agent_status_pending: Landing::default(),
            agent_status_refreshing: false,
            codex_pin_pending: Landing::default(),
            codexes: super::codex_pin::Codexes::default(),
            graveyard: graveyard_ops::GraveyardWork::default(),
            wiring: super::wiring::WiringWork::default(),
            skill_work: Landing::default(),
            sessions_judged: super::session_picker::Judging::default(),
            disks: Disks::default(),
            handover_lock: None,
            image_results: Landing::default(),
            watch_notes: Landing::default(),
            git_looks: Landing::default(),
            cwd_moves: super::process_cwd::Moves::default(),
            away_recaps: super::away_recap::AwayRecaps::default(),
            pickers: Pickers::default(),
            claim_looks: Landing::default(),
            archive_results: Landing::default(),
            archive_shared: super::archive::Shared::default(),
            archive_mount_then: None,
            archive_asks: Vec::new(),
            archive_reads: std::collections::HashMap::new(),
            archive_writes: std::collections::HashMap::new(),
            archive_held: std::collections::HashMap::new(),
            staging_watches: std::collections::HashMap::new(),
            editor_copies: Vec::new(),
            file_results: Landing::default(),
            pastes: Pastes::default(),
            jump_default_results: Landing::default(),
            pane_starts: Landing::default(),
            left_running: Landing::default(),
            capture_starts: Landing::default(),
            capture_start_ids: super::capture_starts::StartIds::default(),
            orphan_jars: super::orphan_jars::OrphanJars::default(),
            orphan_results: Landing::default(),
            orphan_discards: Landing::default(),
            jar_upgrades: super::jar_upgrades::JarUpgrades::default(),
            jar_upgrade_results: Landing::default(),
            moved_starts: Landing::default(),
            moved_waits: Vec::new(),
            attach_releases: super::project_move::Releases::default(),
            released: false,
            release_on_quit: None,
            jar_place: None,
            latest: Latest::default(),
            ignored_events: super::sources::IgnoredEvents::default(),
            shell_looks: super::shell_agents::Looks::default(),
            closed: super::recently_closed::Closed::default(),
            makefile_reads: super::make_menu::MakefileReads::default(),
            copies: super::clipboard::CopyWork::default(),
            listing_refresh: ListingRefresh::default(),
            inventory_results: Landing::default(),
            worktree_results: Landing::default(),
            preview: PreviewReloads::default(),
            table_finds: Landing::default(),
            picker: None,
            shift_esc: false,
            cwd_file: None,
            stderr_log: super::stderr_log::StderrLog::default(),
            event_writer: None,
            events_earlier: Landing::default(),
        }
    }

    /// A runtime for project `id`, opened beside the others: no tabs, no
    /// overlays, no pager streams yet.
    pub(super) fn insert_project(&mut self, id: super::state::ProjectId) {
        self.projects.insert(id, ProjectRuntime::default());
    }

    /// Project `id`'s runtime, taken out as the project closes: its tabs,
    /// overlays and pager streams, for the close to shut down.
    pub(super) fn remove_project(&mut self, id: super::state::ProjectId) -> Option<ProjectRuntime> {
        self.projects.remove(&id)
    }

    /// The active project's runtime (pane tabs, overlay slots). `active` always
    /// names a live entry (#99).
    pub(super) fn project(&self) -> &ProjectRuntime {
        self.projects
            .get(&self.active)
            .expect("active always names a live project")
    }

    /// Mutable [`Self::project`].
    pub(super) fn project_mut(&mut self) -> &mut ProjectRuntime {
        self.projects
            .get_mut(&self.active)
            .expect("active always names a live project")
    }

    /// `pane` is a tab's, whose earlier ids are `ids` (#2541): a stand-in too,
    /// even one that refused the start. What changed is saved without delay.
    pub(super) fn started(&mut self, pane: &Pane, ids: Vec<String>) {
        pane.host.forget.replacing(ids);
        self.autosave.start_landed = true;
    }

    /// What project `id`'s editor shows, or any program open in its top pane
    /// or column `b`, not yet ended: a name, empty where none was given.
    pub(super) fn shown_in_front(&self, id: super::state::ProjectId) -> Option<&str> {
        let project = self.projects.get(&id)?;
        let runs = |pane: &Option<Pane>| pane.as_ref().is_some_and(|p| !p.is_closed());
        if runs(&project.top_overlay) {
            return Some(&project.overlay_shows.0);
        }
        runs(&project.top_overlay_right).then_some(&project.overlay_shows.1)
    }

    /// Every open project's tab set, by project. What spyc does for its tabs
    /// in the background (draining output, marking exits, resizing, shutting
    /// down) it does for every project's, not only the one in view.
    pub(super) fn every_tab_set(
        &self,
    ) -> impl Iterator<Item = (super::state::ProjectId, &PaneTabs)> {
        self.projects
            .iter()
            .filter_map(|(id, project)| Some((*id, project.pane_tabs.as_ref()?)))
    }

    /// Mutable [`Self::every_tab_set`].
    pub(super) fn every_tab_set_mut(
        &mut self,
    ) -> impl Iterator<Item = (super::state::ProjectId, &mut PaneTabs)> {
        self.projects
            .iter_mut()
            .filter_map(|(id, project)| Some((*id, project.pane_tabs.as_mut()?)))
    }

    /// Whether a project has a `:remote connect` of `host` under way.
    pub(super) fn connects_to(&self, host: &str) -> bool {
        (self.projects.values()).any(|project| project.remote_connecting.contains_key(host))
    }

    /// Every open project's runtime, by project.
    pub(super) fn every_project_mut(
        &mut self,
    ) -> impl Iterator<Item = (super::state::ProjectId, &mut ProjectRuntime)> {
        self.projects.iter_mut().map(|(id, p)| (*id, p))
    }

    /// The projects with an agent that waits for a folder.
    pub(super) fn answers_wait_in(&self) -> Vec<super::state::ProjectId> {
        let waiting = self.projects.iter();
        waiting
            .filter(|(_, project)| !project.folder_answers.is_empty())
            .map(|(id, _)| *id)
            .collect()
    }

    /// The project holding the live tab `pane_id`, whichever one that is.
    pub(super) fn project_of_pane(&self, pane_id: &str) -> Option<super::state::ProjectId> {
        self.projects.iter().find_map(|(id, project)| {
            let tabs = project.pane_tabs.as_ref()?;
            tabs.tabs()
                .iter()
                .any(|t| t.info.id == pane_id)
                .then_some(*id)
        })
    }

    /// Where the tab `pane_id` is: its project, and its index there.
    pub(super) fn place_of_pane(&self, pane_id: &str) -> Option<(super::state::ProjectId, usize)> {
        let (number, _) = self.tab_of_pane(pane_id)?;
        Some((self.project_of_pane(pane_id)?, number - 1))
    }

    /// The tab `pane_id` in whichever project holds it, with its 1-based
    /// number there.
    pub(super) fn tab_of_pane(&self, pane_id: &str) -> Option<(usize, &crate::pane::TabEntry)> {
        self.projects.values().find_map(|project| {
            let tabs = project.pane_tabs.as_ref()?;
            let (index, tab) = tabs
                .tabs()
                .iter()
                .enumerate()
                .find(|(_, t)| t.info.id == pane_id)?;
            Some((index + 1, tab))
        })
    }
}
