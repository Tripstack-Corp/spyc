//! `App::new` — the constructor/bootstrap: reads config + args, builds the
//! initial Model / `Runtime` / `ViewState`, wires the resolver and session
//! restore, and arms MCP.

pub(in crate::app) mod launch;

use std::path::PathBuf;

use crate::config::Config;
use crate::keymap::{Resolver, UserKeymap};
use crate::spyc_debug;
use crate::state::name_hold::NameHold;
use crate::state::{Harpoon, History, Inventory, Marks};
use crate::ui::theme::Theme;

use super::config::ConfigReads;
use super::runtime::GitWorker;
use super::{App, FlashMessage, Mode, Runtime, ViewState, state, user_host_string};

impl App {
    /// Install the terminal graphics-protocol `Picker` detected in
    /// `setup_terminal` (real binary only). Called once before `run()`; tests
    /// leave it `None`. See `Runtime::picker`.
    pub fn set_picker(&mut self, picker: Option<ratatui_image::picker::Picker>) {
        self.runtime.picker = picker;
    }

    /// spyc runs in its own jar: the session takes the name the jar's session
    /// goes by, which `spyc attach` finds it by. The colour depth is resolved
    /// for each terminal that attaches, by `cli_color` as it was at start.
    pub fn set_own_jar(
        &mut self,
        jar: Option<crate::pane::jar::session::OwnJar>,
        cli_color: crate::config::ColorMode,
    ) {
        self.view.cli_color = cli_color;
        if let Some(jar) = &jar {
            self.state.session_name = Some(jar.name().to_string());
            // Another spyc's session, or a name the user started the jar by.
            self.state.keeps_session = true;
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
        let mut app = Self::start_app(launch_dir(), resume, restores_own, cli_color, colour);
        app.note_started_from();
        // Offer to refresh the Claude skill when spyc's embedded copy has moved
        // past what's installed. Only ever for an already-installed skill (see
        // `skill::startup_offer`), and never over the resume picker — that one
        // owns the screen, and the offer is not urgent.
        if !resume && !restores_own {
            app.maybe_offer_skill_update();
        }
        app
    }

    /// [`Self::new`] in the directory `cwd`, with what to say of it, but for
    /// what is the process's own.
    pub(super) fn start_app(
        (cwd, start_error): (PathBuf, Option<String>),
        resume: bool,
        restores_own: bool,
        cli_color: crate::config::ColorMode,
        colour: &crate::ui::color_depth::Hints,
    ) -> Self {
        // On a disk that doesn't answer, the defaults, and `late` brings the rest.
        let (read, late) = launch::begin(&cwd);
        let (config, load_note) = (read.config, read.note);
        let user_keymap = UserKeymap::from_bindings(config.bindings.clone());
        let theme = Theme::default().with_overrides(&config.colors);
        // Resolve the render colour depth: `--color` (cli_color) > `[layout]
        // color_depth` > auto (`ui::color_depth::resolve`). When it isn't
        // TrueColor the per-frame render quantizes RGB → 256-colour for
        // truecolor-blind terminals. `$NO_COLOR` counts while neither names one.
        let colours = colour.colours(cli_color, config.layout.color_depth);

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

        // Seed the left column's harpoon from `PROJECT_HOME` (if any). When
        // `PROJECT_HOME` is unset and we're not in a repo, harpoon stays `None`
        // and all H-prefix bindings flash a hint. `reconcile_harpoon` re-keys it
        // to the worktree root once the first chdir resolves the repo root, and
        // swaps it whenever a column's `harpoon_root` shifts.
        let harpoon = project_home.as_ref().map(|p| Harpoon::load(p));

        // Run health check before loading state — cleans up orphaned
        // files so Inventory::load() et al. see a consistent directory.
        let health_warnings = check_health();

        // Reap staging trees from spyc runs that died without cleaning up. Cheap
        // (one `read_dir` plus a liveness check per entry) and the only thing that
        // stops a `SIGKILL`ed session's extracted bytes from living forever.
        super::archive::sweep_orphan_staging();

        let left = first_column(harpoon, &cwd, &config);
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
            git_looks: state::GitLooks::default(),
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
            // Stable per-process session file id: assigned once here so the
            // debounced autosave and the quit-time save overwrite one `<id>.json`
            // (no per-save file churn that would evict other projects' sessions).
            session_id: Some(crate::state::sessions::new_id()),
            keeps_session: false,
            frecency: crate::state::Frecency::load(),
            learned: crate::state::Learned::load(),
            hints_off: false,
            agent_hud_said: None,
            pending_delete_preview: None,
            removals_asked: 0,
            graveyard: Vec::new(),
            scope_registry: Vec::new(),
            claim_ids_given: 0,
            codex_recovery: std::collections::HashMap::new(),
            board_posts: crate::agent::board_posts::Posts::default(),
            put_waits: None,
            pending_new_tab_cmd: None,
            last_captured_cmd: None,
            pending_projects: None,
            pending_sessions: None,
            session_verdicts: Vec::new(),
            session_pick: None,
            taking_over: None,
            startup_commands: Vec::new(),
            folders: state::folder::Folders::default(),
            last_search: None,
            quit_pending: None,
            history: History::load(),
            pane_history: History::load_file("pane_history"),
            pane_cwd_history: History::load_file("pane_cwd_history"),
            jump_history: History::load_file("jump_history"),
            project_history: History::load_file("project_history"),
            command_history: History::load_file("command_history"),
            stderr: state::StderrLog::default(),
            events: state::EventLog::starting(
                &super::events::started_note(),
                start_error.as_deref(),
            ),
            flash: start_error.map(FlashMessage::error),
            user_host: user_host_string(),
            should_quit: false,
        };
        let start_dir = app_state.active_project().start_dir.clone();
        let context_path = crate::context::process_context_path(&start_dir, active);
        sweep_orphan_artifacts();
        // Command channel for writable MCP actions (Claude → main loop).
        let (mcp_cmd_tx, mcp_cmd_rx) = std::sync::mpsc::channel();
        // Start the MCP Unix socket server so `spyc --mcp` (spawned by
        // Claude Code) can proxy to us for full read/write MCP access.
        let mcp_running =
            crate::mcp::start_socket_server(context_path.clone(), &start_dir, mcp_cmd_tx.clone())
                .inspect_err(|e| spyc_debug!("MCP socket server failed to start: {e}"))
                .is_ok();
        let git_worker = start_git_worker();
        app_state.git_worker_available = true;
        let mut app = Self {
            state: app_state,
            // Write context once on startup so claude sees initial state
            // (context_dirty: true).
            view: ViewState::new(theme, context_path, true, mcp_running, colours, active),
            exit_summary: None,
            runtime: Runtime::new(git_worker, Some(mcp_cmd_rx), active),
        };
        app.runtime.mcp.far_tools = mcp_running.then_some(mcp_cmd_tx);
        app.view.config_reads = read.reads;
        if let Some(real) = read.real {
            app.state.note_real_dir(&start_dir, real);
        }
        app.view.local_tz = jiff::tz::TimeZone::system();
        app.state.rebuild_rows();
        let opens_tabs = !(resume || restores_own);
        let has_config = late.is_none();
        if let Some(late) = late {
            app.wait_for_launch_read(&start_dir, late, (cli_color, colour.clone()), opens_tabs);
        } else {
            app.look_at_first_repo();
        }
        app.flash_launch_config(load_note);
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
        // before a pane's jar needs it. Once a process, so no test's.
        #[cfg(not(test))]
        let _ = crate::pane::jar::place::start_store();

        // Startup pane tabs (`[pane] tabs` / `[[pane.tab]]`): the declared
        // fleet at launch, or the consent prompt a project-local list needs
        // first (`startup_tabs`). Precedence: restore > an approved project
        // list > the user's list > single-tab-on-demand.
        // A start still without its config opens them once it has it.
        if has_config || !opens_tabs {
            app.start_startup_tabs(!opens_tabs);
        }
        app.runtime.sessions_dir = Some(sessions_dir);
        app.runtime.handover_state.name_hold = Some(name_hold);

        if resume {
            app.show_session_picker();
        }
        app
    }

    /// Look up the repository of the launch folder, whose disk answers, before
    /// the first paint, and have the worker walk it. The column's own read of
    /// the folder looks it up on a disk that doesn't answer.
    fn look_at_first_repo(&mut self) {
        // Resolve + cache the repo root at startup so the first git read
        // (and the FSEvent exclude filter) have it before the user navigates.
        let initial_cwd = self.state.col(state::Side::Left).listing.dir.clone();
        self.state.update_repo_root(state::Side::Left, &initial_cwd);
        // Re-key the harpoon seeded from PROJECT_HOME, which differs from the
        // worktree root when launched in a subdir of the repo, so the first
        // `Ha` lands in the right per-worktree list.
        self.reconcile_harpoon();
        // Now that the worker is wired and the repo root is cached,
        // kick off the first git read in the background. The branch
        // string is computed sync via gix (compute_git_info_fast ->
        // discovery::head_branch) so it's available on the first paint;
        // only the per-file markers and dirty flag wait for the worker.
        self.state.col_mut(state::Side::Left).git.info =
            self.state.compute_git_info_fast(state::Side::Left);
        self.state.queue_status_walk(state::Side::Left);
        // The bootstrap cache-miss queued a request into the Model's
        // outbox (git_worker_available is now true); flush it onto the
        // worker channel so the first per-file markers land as early as
        // they did when the send was inline.
        self.flush_git_requests();
    }

    /// Say how the launch's config loaded, or its non-fatal problems (e.g. a
    /// bad scan-pattern regex), so a silently dropped setting doesn't just look
    /// broken.
    fn flash_launch_config(&mut self, load_note: Option<String>) {
        if let Some(msg) = load_note {
            self.state.flash_info(msg);
        }
        if let Some(problems) = self.state.active_project().config.problems(false) {
            self.state.flash_error(problems);
        }
    }

    /// Flash a warning if this spyc was itself launched from inside another
    /// spyc's `$` subshell (`SPYC_SUBSHELL`, set by `subshell_banner`'s
    /// caller in `proc.rs`) — the nested-launch confusion #686 exists to
    /// prevent. Overrides every flash set earlier in `new`: getting back to
    /// the outer spyc matters more than a stale config note.
    fn flash_if_already_in_subshell(&mut self) {
        if crate::envset::var("SPYC_SUBSHELL").is_some() {
            self.state
                .flash_error("spyc: you're already inside a spyc $ subshell; exit or ^D goes back");
        }
    }
}

/// Reap orphaned artifacts left by instances that exited WITHOUT running
/// teardown (SIGKILL / crash / `kill -9`): stale `.spyc-context-<pid>.json`
/// files and dead-PID `spyc` MCP entries in `.mcp.json` / `.codex/config.toml`.
/// Both reap only entries whose owning PID is *definitely* dead (never a live
/// owner's, never a git-tracked config, preserving any non-spyc config), so
/// this is safe to run before spyc writes its own. Clean exits still
/// self-clean via `run_teardown`; this stops orphans piling up. `launch::begin`
/// sweeps the launch folder.
fn sweep_orphan_artifacts() {
    let our_pid = std::process::id();
    let swept = crate::state::state_root().map_or(0, |dir| {
        crate::context::sweep_orphan_context_files(&dir, our_pid)
            + crate::mcp::sweep_orphan_root_markers(&dir, our_pid)
    });
    if swept > 0 {
        spyc_debug!("startup: reaped {swept} orphaned spyc artifact(s)");
    }
}

/// Clean up the state directory's orphaned files: what it couldn't put right,
/// to warn of.
fn check_health() -> Vec<String> {
    let Some(sd) = crate::state::health::state_dir() else {
        return Vec::new();
    };
    let report = crate::state::health::check(&sd);
    if report.cleaned > 0 {
        spyc_debug!("health check: cleaned {} orphaned file(s)", report.cleaned);
    }
    report.warnings
}

/// The column a launch opens, at `cwd` and not yet read: the worker is asked for
/// its git status later in `App::new`, so that a large repository doesn't hold
/// up the first paint, and `App::open_at_launch` has a worker list it.
///
/// Its harpoon is keyed by the column's `harpoon_root` (worktree root, else
/// PROJECT_HOME). It is seeded from PROJECT_HOME; `reconcile_harpoon` re-keys it
/// once the first chdir resolves `current_repo_root`.
fn first_column(
    harpoon: Option<Harpoon>,
    cwd: &std::path::Path,
    config: &Config,
) -> state::Commander {
    state::Commander {
        harpoon_filter_set: harpoon
            .as_ref()
            .map_or_default(|h| h.ancestor_set().clone()),
        harpoon,
        ..state::Commander::unread_at(cwd, config)
    }
}

/// The directory spyc starts in: its own, or `$HOME` when that can't be read,
/// with what to say of it.
fn launch_dir() -> (PathBuf, Option<String>) {
    if let Ok(dir) = crate::paths::start_dir() {
        return (dir, None);
    }
    let home = std::env::var("HOME").map_or_else(|_| PathBuf::from("/tmp"), PathBuf::from);
    let _ = std::env::set_current_dir(&home);
    let said = "cwd not accessible, started in $HOME".to_string();
    (home, Some(said))
}

/// [`launch_config`], and what the loop is to know of the files it read, as
/// they were before that: an edit under the read is still one to read.
pub(super) fn read_at_launch(cwd: &std::path::Path) -> launch::LaunchRead {
    let real = crate::fs::real_path(cwd).ok();
    let reads = ConfigReads::at_launch(cwd);
    let (config, note) = launch_config(cwd);
    launch::LaunchRead {
        reads,
        config,
        note,
        real,
    }
}

/// The launch project's config, read at `cwd` as for any project, with the
/// user's own file for it, and the note a launch flashes about it.
pub(super) fn launch_config(cwd: &std::path::Path) -> (Config, Option<String>) {
    let files = crate::config::project_file::scan();
    match Config::load_for_project(cwd, cwd, &files) {
        Ok(c) => {
            let note = (!c.sources.is_empty()).then(|| {
                format!(
                    "loaded {}",
                    crate::words::counted(c.sources.len(), "config file")
                )
            });
            (c, note)
        }
        Err(e) => (
            Config::stand_in(cwd, &files),
            Some(format!("config error: {e}")),
        ),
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

/// Background git-status worker, with a thread for each repository
/// (`git_state::walks`). Owns the in-process gix
/// status read (status::repo_status) on cache miss so the chdir
/// UI returns immediately. Lives for the lifetime of the
/// process; the OS reaps the thread on exit. Both channel ends
/// live on the Runtime (`runtime.git_worker.requests` sender,
/// `runtime.git_worker.results` receiver); the Model holds no channel —
/// it records desired requests in `state.git_cache.pending_git_requests`,
/// which the run loop flushes to the worker via `flush_git_requests`.
/// See `state::GitWorkerRequest` / `state::GitWorkerResult`.
fn start_git_worker() -> GitWorker {
    let (git_req_tx, git_req_rx) = std::sync::mpsc::channel::<state::GitWorkerRequest>();
    let (git_res_tx, git_res_rx) = std::sync::mpsc::channel::<state::GitWorkerResult>();
    std::thread::spawn(move || {
        let answer = super::git_state::answer;
        super::git_state::walks::answer_each(&git_req_rx, &git_res_tx, answer);
    });
    GitWorker::wired(git_res_rx, git_req_tx)
}

/// The name a spyc starts with, before any jar of its own names it: none a
/// running session in `sessions` goes by or is addressed at, as `:name`
/// refuses one (#1732), nor one a saved session goes by, which `spyc -r
/// NAME` restores (#1743), nor one another running spyc holds, whose event
/// log this one would write to (#2158). A spyc going by another's name would
/// take `:attach project NAME` of that session for its own. Its look reads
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
