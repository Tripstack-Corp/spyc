//! `App::new` — the constructor/bootstrap: reads config + args, builds the
//! initial `Listing` / `Runtime` / `ViewState`, wires the resolver and session
//! restore, and arms MCP. Moved verbatim from `app/mod.rs` (800-LoC campaign).

use std::path::PathBuf;

use crate::config::Config;
use crate::fs::Listing;
use crate::keymap::{Resolver, UserKeymap};
use crate::spyc_debug;
use crate::state::name_hold::NameHold;
use crate::state::{Cursor, Harpoon, History, Inventory, Marks, Picks};
use crate::ui::theme::Theme;

use super::{App, FlashMessage, Mode, Runtime, View, ViewState, state, user_host_string};

impl App {
    /// Install the terminal graphics-protocol `Picker` detected in
    /// `setup_terminal` (real binary only). Called once before `run()`; tests
    /// leave it `None`. See `Runtime::picker`.
    pub fn set_picker(&mut self, picker: Option<ratatui_image::picker::Picker>) {
        self.runtime.picker = picker;
    }

    /// spyc runs in its own jar (S4): the session takes the name the jar's
    /// session goes by, which `spyc attach` finds it by. The colour depth is
    /// resolved for each terminal that attaches, by `cli_color` as it was at
    /// start.
    pub fn set_own_jar(
        &mut self,
        jar: Option<crate::pane::jar::session::OwnJar>,
        cli_color: crate::config::ColorMode,
    ) {
        self.view.cli_color = cli_color;
        if let Some(jar) = &jar {
            self.state.session_name = Some(jar.name().to_string());
        }
        self.runtime.own_jar = jar;
        // The agent of the terminal that attached, which `spyc attach` named.
        self.follow_attached_agent();
    }

    /// A spyc, its session picked with `-r` when `resume`. One that
    /// `restores_own` (in its session's own jar) restores that session itself,
    /// so it opens neither the startup tabs nor the picker.
    pub fn new(
        resume: bool,
        restores_own: bool,
        cli_color: crate::config::ColorMode,
        colour: &crate::ui::color_depth::Hints,
    ) -> Self {
        let (cwd, start_error) = if let Ok(d) = std::env::current_dir() {
            (d, None)
        } else {
            // cwd not accessible — fall back to $HOME.
            let home = std::env::var("HOME").map_or_else(|_| PathBuf::from("/tmp"), PathBuf::from);
            let _ = std::env::set_current_dir(&home);
            (
                home,
                Some("cwd not accessible, started in $HOME".to_string()),
            )
        };
        let (listing, start_error) = match Listing::read(&cwd) {
            Ok(l) => (l, start_error),
            Err(e) => {
                // Join with a separator when a cwd-fallback note is already
                // present, else the two messages run together ("…$HOMEfailed…").
                let combined = match start_error {
                    Some(prev) => format!("{prev}; {e}"),
                    None => format!("{e}"),
                };
                (Listing::empty(cwd.clone()), Some(combined))
            }
        };
        // Defer the initial git-status read to the background worker
        // (kicked off after AppState is built, below). Previously
        // these two `git status` spawns blocked the first paint by
        // 200-500 ms on a ~110k-file repo. Cache-miss handling in
        // the chdir / event-loop path will populate `git_info` and
        // `git_files` once the worker reports back.
        let git_files: std::collections::HashMap<String, crate::ui::list_view::GitFileStatus> =
            std::collections::HashMap::new();
        let (config, load_note) = launch_config(&cwd);
        let user_keymap = UserKeymap::from_bindings(config.bindings.clone());
        let theme = Theme::default().with_overrides(&config.colors);
        // Resolve the render colour depth: `--color` (cli_color) > `[layout]
        // color_depth` > auto (`ui::color_depth::resolve`). When it isn't
        // TrueColor the per-frame render quantizes RGB → 256-colour for
        // truecolor-blind terminals.
        let color_depth = colour.resolve(cli_color, config.layout.color_depth);

        // Always anchor PROJECT_HOME on the launch dir. Gating this on
        // `cwd.join(".git").exists()` would leave `project_home` None
        // when spyc launches one level above the actual repo (e.g. from
        // `~/src/workspace` containing a Java monorepo at
        // `~/src/workspace/inner-repo`), starving downstream code
        // (session save, harpoon, MCP context) of any project anchor.
        // Honouring the launch dir gives every spyc invocation a project
        // anchor; users who want a different anchor can override with
        // `:project <path>` or `gP`. Cleared with `:project clear`.
        let project_home = Some(cwd.clone());
        let sessions_dir = crate::pane::jar::place::this_users_sessions();
        let name_hold = launch_name(&sessions_dir);
        // Stable per-process session file id: assigned once here so the P3-2
        // debounced autosave and the quit-time save overwrite one `<id>.json`
        // (no per-save file churn that would evict other projects' sessions).
        let session_id = Some(crate::state::sessions::new_id());

        // Seed the left column's harpoon from `PROJECT_HOME` (if any). When
        // `PROJECT_HOME` is unset and we're not in a repo, harpoon stays `None`
        // and all H-prefix bindings flash a hint. `reconcile_harpoon` re-keys it
        // to the worktree root once the first chdir resolves the repo root, and
        // swaps it whenever a column's `harpoon_root` shifts.
        let harpoon = project_home.as_ref().map(|p| Harpoon::load(p));

        // Run health check before loading state — cleans up orphaned
        // files so Inventory::load() et al. see a consistent directory.
        let health_warnings = if let Some(sd) = crate::state::health::state_dir() {
            let report = crate::state::health::check(&sd);
            if report.cleaned > 0 {
                spyc_debug!("health check: cleaned {} orphaned file(s)", report.cleaned);
            }
            report.warnings
        } else {
            Vec::new()
        };

        // Reap staging trees from spyc runs that died without cleaning up. Cheap
        // (one `read_dir` plus a liveness check per entry) and the only thing that
        // stops a `SIGKILL`ed session's extracted bytes from living forever.
        super::archive::sweep_orphan_staging();

        let left = state::Commander {
            listing,
            picks: Picks::new(),
            masks: state::Commander::masks_for(&config),
            temp_filter: None,
            sort_order: crate::fs::listing::SortMode::Name,
            sort_reversed: false,
            view: View::Dir,
            cursor: Cursor::new(),
            rows: Vec::new(),
            grid_dims: crate::ui::list_view::GridDims::new(1, 1),
            page: crate::ui::list_view::PageSpan::default(),
            list_generation: 0,
            // Per-column git: the startup branch string + (empty) markers,
            // and empty cache/worker plumbing until the first chdir +
            // `refresh_git_state` populate it. See [`state::GitCache`].
            git: state::GitState {
                info: None,
                files: git_files,
            },
            git_cache: state::GitCache::default(),
            // Per-column harpoon, keyed by the column's `harpoon_root`
            // (worktree root, else PROJECT_HOME). Seeded from PROJECT_HOME
            // here; `reconcile_harpoon` re-keys it to the repo/worktree root
            // once the first chdir resolves `current_repo_root`.
            harpoon_filter_set: harpoon
                .as_ref()
                .map_or_default(|h| h.ancestor_set().clone()),
            harpoon,
            pending_ghosts: std::collections::HashSet::new(),
            restored_cursor: None,
        };
        let mut project = state::Project::new(
            project_home,
            left,
            cwd.clone(),
            config,
            user_keymap,
            initial_pane(startup_claude_home(), startup_agy_home()),
        );
        project.config_key = Some((cwd.clone(), cwd));
        let active = project.id;
        let mut app_state = state::AppState {
            projects: vec![project],
            closed_labels: std::collections::HashMap::new(),
            closed_projects: Vec::new(),
            active,
            in_background: false,
            last_project: None,
            git_worker_available: false,
            watch_reach: state::WatchReach::default(),
            inventory: Inventory::load(),
            marks: Marks::load(),
            mounts: state::Mounts::default(),
            resolver: Resolver::new(),
            // No runtime `:mouse` toggle yet — follow the config.
            mouse_capture_override: None,
            status_flags_override: None,
            mode: Mode::Normal,
            session_name: Some(name_hold.name().to_string()),
            session_id,
            frecency: crate::state::Frecency::load(),
            learned: crate::state::Learned::load(),
            pending_delete_preview: None,
            graveyard: Vec::new(),
            scope_registry: Vec::new(),
            codex_recovery: std::collections::HashMap::new(),
            pending_new_tab_cmd: None,
            last_captured_cmd: None,
            pending_worktrees: None,
            pending_projects: None,
            pending_sessions: None,
            session_verdicts: Vec::new(),
            session_pick: None,
            taking_over: None,
            startup_commands: Vec::new(),
            last_search: None,
            quit_pending: None,
            history: History::load(),
            pane_history: History::load_file("pane_history"),
            pane_cwd_history: History::load_file("pane_cwd_history"),
            jump_history: History::load_file("jump_history"),
            project_history: History::load_file("project_history"),
            command_history: History::load_file("command_history"),
            flash: start_error.map(FlashMessage::error),
            stderr: state::StderrLog::default(),
            events: state::EventLog::starting(&super::events::started_note()),
            user_host: user_host_string(),
            should_quit: false,
        };
        let start_dir = app_state.active_project().start_dir.clone();
        let context_path = crate::context::process_context_path(&start_dir, active);
        sweep_orphan_artifacts(&start_dir);
        // Command channel for writable MCP actions (Claude → main loop).
        let (mcp_cmd_tx, mcp_cmd_rx) = std::sync::mpsc::channel();
        // Start the MCP Unix socket server so `spyc --mcp` (spawned by
        // Claude Code) can proxy to us for full read/write MCP access.
        let mcp_running =
            crate::mcp::start_socket_server(context_path.clone(), &start_dir, mcp_cmd_tx)
                .map_or_else(
                    |e| {
                        spyc_debug!("MCP socket server failed to start: {e}");
                        false
                    },
                    |()| true,
                );
        // Background git-status worker. Owns the in-process gix
        // status read (status::repo_status) on cache miss so the chdir
        // UI returns immediately. Lives for the lifetime of the
        // process; the OS reaps the thread on exit. Both channel ends
        // live on the Runtime (`runtime.git_worker_tx` sender,
        // `runtime.git_result_rx` receiver); the Model holds no channel —
        // it records desired requests in `state.git_cache.pending_git_requests`,
        // which the run loop flushes to the worker via `flush_git_requests`.
        // See `state::GitWorkerRequest` / `state::GitWorkerResult`.
        let (git_req_tx, git_req_rx) = std::sync::mpsc::channel::<state::GitWorkerRequest>();
        let (git_res_tx, git_res_rx) = std::sync::mpsc::channel::<state::GitWorkerResult>();
        std::thread::spawn(move || {
            while let Ok(req) = git_req_rx.recv() {
                // Walk status with the stat-before-AND-after consistency guard
                // (`repo_status_stable`): the cache-key mtimes are re-checked
                // across the walk so the entries are never paired with a mtime
                // they don't correspond to. The "newer key, older status"
                // combination — a stale snapshot stamped with the current index
                // mtime — would make the 1 Hz poll short-circuit forever, hiding
                // committed/staged changes until an unrelated later write moved
                // the mtime (the stale-marker bug this guards against).
                let (entries, index_mtime, head_mtime) =
                    crate::git::status::repo_status_stable(&req.repo_root);
                let _ = git_res_tx.send(state::GitWorkerResult {
                    generation: req.generation,
                    repo_root: req.repo_root,
                    // Echo the requesting column so the result routes back to it.
                    project: req.project,
                    side: req.side,
                    entries,
                    index_mtime,
                    head_mtime,
                });
            }
        });
        // The worker thread is up.
        app_state.git_worker_available = true;
        let mut app = Self {
            state: app_state,
            // Write context once on startup so claude sees initial state
            // (context_dirty: true).
            view: ViewState::new(theme, context_path, true, mcp_running, color_depth, active),
            exit_summary: None,
            runtime: Runtime::new(Some(git_res_rx), Some(git_req_tx), Some(mcp_cmd_rx), active),
        };
        app.view.local_tz = jiff::tz::TimeZone::system();
        app.state.rebuild_rows();
        // Resolve + cache the repo root at startup so the first git read
        // (and the FSEvent exclude filter) have it before the user navigates.
        let initial_cwd = app.state.col(state::Side::Left).listing.dir.clone();
        app.state.update_repo_root(state::Side::Left, &initial_cwd);
        // Re-key the seeded harpoon to the resolved worktree root (the seed
        // above used PROJECT_HOME, which differs when launched in a subdir of
        // the repo) so the first `Ha` lands in the right per-worktree list.
        app.reconcile_harpoon();
        // Now that the worker is wired and the repo root is cached,
        // kick off the first git read in the background. The branch
        // string is computed sync via gix (compute_git_info_fast ->
        // discovery::head_branch) so it's available on the first paint;
        // only the per-file markers and dirty flag wait for the worker.
        app.state.col_mut(state::Side::Left).git.info =
            app.state.compute_git_info_fast(state::Side::Left);
        let _ = app
            .state
            .git_file_statuses_cached(state::Side::Left, &initial_cwd, false);
        // The bootstrap cache-miss queued a request into the Model's
        // outbox (git_worker_available is now true); flush it onto the
        // worker channel so the first per-file markers land as early as
        // they did when the send was inline.
        app.flush_git_requests();
        if let Some(msg) = load_note {
            app.state.flash_info(msg);
        }
        // Surface non-fatal config problems (e.g. a bad scan-pattern
        // regex) so a silently-dropped setting doesn't just look broken.
        // Takes precedence over the benign "loaded N config file(s)" note.
        if !app.state.active_project().config.warnings.is_empty() {
            app.state.flash_error(format!(
                "config: {}",
                app.state.active_project().config.warnings.join("; ")
            ));
        }
        // Surface any health check warnings so the user knows state
        // was repaired. Overrides the config load note if both exist.
        if !health_warnings.is_empty() {
            app.state.flash_error(health_warnings.join("; "));
        }
        app.flash_if_already_in_subshell();
        // The graveyard cap cascade is deliberately NOT here: it is an
        // `Effect::Graveyard` kicked from `App::run`, so its disk IO stays off
        // the startup path. See that call site.

        // The jar binary store copies and checks its entry off the loop,
        // before a pane's jar needs it.
        if app.state.active_project().config.pane.jars {
            let _ = crate::pane::jar::place::start_store();
        }

        // Startup pane tabs (`[pane] tabs` / `[[pane.tab]]`): the declared
        // fleet at launch, or the consent prompt a project-local list needs
        // first (`startup_tabs`). Precedence: restore > an approved project
        // list > the user's list > single-tab-on-demand.
        app.start_startup_tabs(resume || restores_own);
        app.note_started_from();
        app.runtime.sessions_dir = Some(sessions_dir);
        app.runtime.handover_state.name_hold = Some(name_hold);

        if resume {
            app.show_session_picker();
        }
        // Offer to refresh the Claude skill when spyc's embedded copy has moved
        // past what's installed. Only ever for an already-installed skill (see
        // `skill::startup_offer`), and never over the resume picker — that one
        // owns the screen, and the offer is not urgent.
        if !resume && !restores_own {
            app.maybe_offer_skill_update();
        }
        app
    }

    /// Flash a warning if this spyc was itself launched from inside another
    /// spyc's `$` subshell (`SPYC_SUBSHELL`, set by `subshell_banner`'s
    /// caller in `proc.rs`) — the nested-launch confusion #686 exists to
    /// prevent. Overrides every flash set earlier in `new`: getting back to
    /// the outer spyc matters more than a stale config note.
    fn flash_if_already_in_subshell(&mut self) {
        if crate::envset::var("SPYC_SUBSHELL").is_some() {
            self.state.flash_error(
                "spyc: you're already inside a spyc $ subshell — exit or ^D to get back",
            );
        }
    }
}

/// Reap orphaned artifacts left by instances that exited WITHOUT running
/// teardown (SIGKILL / crash / `kill -9`): stale `.spyc-context-<pid>.json`
/// files and dead-PID `spyc` MCP entries in `.mcp.json` / `.codex/config.toml`.
/// Both reap only entries whose owning PID is *definitely* dead (never a live
/// owner's, never a git-tracked config, preserving any non-spyc config), so
/// this is safe to run before spyc writes its own. Clean exits still
/// self-clean via `run_teardown`; this stops orphans piling up.
fn sweep_orphan_artifacts(start_dir: &std::path::Path) {
    let our_pid = std::process::id();
    // The launch dir is swept for the in-tree markers spyc wrote before
    // #523 moved the context into the state dir.
    let state_swept = crate::state::state_root().map_or(0, |dir| {
        crate::context::sweep_orphan_context_files(&dir, our_pid)
            + crate::mcp::sweep_orphan_root_markers(&dir, our_pid)
    });
    let swept = crate::context::sweep_orphan_context_files(start_dir, our_pid) + state_swept;
    if swept > 0 {
        spyc_debug!("startup: reaped {swept} orphaned spyc artifact(s)");
    }
}

/// The launch project's config, read at `cwd` as for any project, with the
/// user's own file for it, and the note a launch flashes about it.
fn launch_config(cwd: &std::path::Path) -> (Config, Option<String>) {
    let files = crate::config::project_file::scan();
    match Config::load_for_project(cwd, cwd, &files) {
        Ok(c) => {
            let note = (!c.sources.is_empty())
                .then(|| format!("loaded {} config file(s)", c.sources.len()));
            (c, note)
        }
        Err(e) => (Config::default(), Some(format!("config error: {e}"))),
    }
}

/// spyc's own Claude Code home: its `CLAUDE_CONFIG_DIR`, else `~/.claude`.
fn startup_claude_home() -> Option<std::path::PathBuf> {
    crate::agent::claude_metrics::home(
        std::env::var_os("CLAUDE_CONFIG_DIR"),
        std::env::var_os("HOME"),
    )
}

fn startup_agy_home() -> Option<std::path::PathBuf> {
    crate::agent::agy_metrics::home(std::env::var_os("HOME"))
}

/// spyc (top) = 30%, pane (bottom) = 70%. Resize with `^W +/-`. The homes are
/// spyc's own, read once at startup; a project opened later shares them.
pub(super) fn initial_pane(
    claude_home: Option<std::path::PathBuf>,
    agy_home: Option<std::path::PathBuf>,
) -> state::PaneLayout {
    state::PaneLayout {
        pane_height_pct: 70,
        agent_hud: state::agent_hud::AgentHudState::new(claude_home, agy_home),
        ..Default::default()
    }
}

/// The name a spyc starts with, before any jar of its own names it: none a
/// running session in `sessions` goes by or is addressed at, as `:name`
/// refuses one (#1732), nor one a saved session goes by, which `spyc -r
/// NAME` restores (#1743), nor one another running spyc holds, whose event
/// log this one would write to (#2158). A spyc that went by another's name
/// took `:attach project NAME` of that session for its own. Its look reads
/// each session's lock, never its jar.
pub(super) fn launch_name(sessions: &std::path::Path) -> NameHold {
    let saved = crate::state::sessions::names_saved(None);
    draw_name(|name| {
        !saved.contains(name) && !crate::pane::jar::attach::named_elsewhere(sessions, name, None)
    })
}

/// A drawn name that is `free` and that no running spyc goes by, held for
/// this one; the clock's seconds are added when none of 64 draws is.
pub(super) fn draw_name(free: impl Fn(&str) -> bool) -> NameHold {
    use crate::state::session_names::generate;
    (0..64)
        .map(|_| generate())
        .filter(|name| free(name))
        .find_map(NameHold::drawn)
        .unwrap_or_else(|| {
            let mut n = crate::sysinfo::epoch_secs();
            loop {
                if let Some(hold) = NameHold::drawn(format!("{}_{n}", generate())) {
                    break hold;
                }
                n += 1;
            }
        })
}
