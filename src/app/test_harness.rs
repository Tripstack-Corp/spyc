//! Shared test harness: `App::test_app` / `seed_rows` / `flash_text`, used by
//! unit tests across the app child modules.

use super::harness_tests::stuck_start;
use super::*;

impl App {
    /// Test-only `App` constructor for workflow-harness tests. Builds a
    /// deterministic `App` with **no** terminal, **no** MCP socket server,
    /// **no** git-status worker thread, and **no** real-env cwd — unlike
    /// `App::new`. Drive it with `apply(&Action)` / `handle_key(KeyEvent)` and
    /// assert on `self.state.*`, `self.runtime.project().pane_tabs`,
    /// `self.view.project().pager`, etc.
    ///
    /// Wrap callers in `crate::state::with_state_root(tmp, || …)` so the
    /// history / pager-position / inventory state dir is an isolated temp.
    pub(crate) fn test_app(cwd: std::path::PathBuf) -> Self {
        // The test slot is taken here, on the test's own thread, so a wait
        // for another run's slot comes before any of the test's guarded
        // waits: a pane start that took it first would spend the wait inside
        // one, and fail the test after its bound (#1911).
        crate::test_jars::take_slot();
        // On the test's own thread too: a start on a worker's would fail there,
        // and the test wait for it.
        crate::fork_lock::no_agents::in_place();
        // No MCP server / git worker is spawned. The harness never drives
        // `run()`'s drain loop, and `apply` / `handle_key` don't read these
        // receivers, so both `mcp.arriving` and `git_worker.results` are `None`
        // (`run()` is the only `.take()` site).
        let context_path = crate::context::context_path(&cwd);
        let state = state::AppState::test_default(cwd);
        let active = state.active;
        let mut app = Self {
            state,
            view: ViewState::sized(
                Theme::default(),
                context_path,
                false,
                false,
                crate::ui::color_depth::Colours {
                    depth: crate::ui::color_depth::ColorDepth::TrueColor,
                    none: false,
                },
                active,
                // Asked of a terminal a test run hasn't got, crossterm starts
                // `tput` twice for it.
                (80, 24),
            ),
            exit_summary: None,
            // `next_stream_id` starts at 1 here (0 in `App::new`) — a
            // pre-existing distinction from before this constructor existed;
            // preserved via the functional-update override rather than
            // guessed away.
            runtime: Runtime {
                next_stream_id: 1,
                ..Runtime::new(super::runtime::GitWorker::default(), None, active)
            },
        };
        app.state.rebuild_rows();
        app
    }

    /// [`Self::test_app`], its tabs in stand-in jars in `jars`, which ends what
    /// they leave running ([`crate::pane::jar::stand_in_tests`]).
    pub(crate) fn test_app_in_jars(
        cwd: std::path::PathBuf,
        jars: &crate::pane::jar::test_dir::TestDir,
    ) -> Self {
        let mut app = Self::test_app(cwd);
        app.take_stand_in_jars(jars);
        app
    }

    /// Start what this app starts from now on in stand-in jars in `jars`, as
    /// [`Self::test_app_in_jars`]'s does.
    pub(crate) fn take_stand_in_jars(&mut self, jars: &crate::pane::jar::test_dir::TestDir) {
        self.runtime.jar_place = Some(crate::pane::jar::stand_in_tests::place(jars));
    }

    /// A tab running `cmd` in `cwd` on a PTY of this app's own, as a spyc
    /// before 3.1 ran one with `[pane] jars = false`: a save of its may still
    /// name what such a tab left, and nothing but a test opens one.
    pub(crate) fn open_tab_outside_a_jar(&mut self, cmd: &str, cwd: &std::path::Path) {
        use crate::pane::tabs::{TabEntry, TabInfo};
        let context = self.view.project().context_path.clone();
        let wake = self.make_pane_wake();
        let pane = crate::pane::Pane::spawn(cmd, 24, 80, cwd, &context, wake).expect("the tab");
        self.state.active_project_mut().focus = state::Focus::Pane;
        let entry = TabEntry::new(pane, TabInfo::new(cmd, cwd));
        self.put_in_slot(entry, super::pane_tabs::TabSlot::Append);
    }

    /// A `!` capture of `cat` on a PTY of this app's own, as
    /// [`Self::open_tab_outside_a_jar`]'s tab is.
    pub(crate) fn capture_outside_a_jar(&mut self) {
        // With no place for a jar, the capture's own start starts nothing.
        let place = self.runtime.jar_place.take();
        self.start_capture("exec cat", "cat", "cat");
        self.runtime.jar_place = place;
        let capture = self.runtime.pending_capture.as_mut().expect("a capture");
        capture.jar_start = None;
        let host = super::capture_starts::outside_a_jar("exec cat");
        let stand_in = std::mem::replace(&mut capture.host, host);
        self.end_capture(stand_in);
    }

    /// [`Self::open_landed_tab_in`] where `^a c` would open it.
    pub(crate) fn open_landed_tab(&mut self, cmd: &str) -> bool {
        self.open_landed_tab_in(cmd, &self.state.default_pane_cwd())
    }

    /// [`Self::open_landed_tab_in`], a codex tab's with its launch home.
    pub(crate) fn open_landed_tab_in_home(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        home: Option<&std::path::Path>,
    ) -> bool {
        let opened = self.open_pane_tab_in_home(cmd, cwd, home);
        self.land_opened(opened)
    }

    /// [`Self::open_pane_tab_in`], its pane landed.
    pub(crate) fn open_landed_tab_in(&mut self, cmd: &str, cwd: &std::path::Path) -> bool {
        let opened = self.open_pane_tab_in(cmd, cwd);
        self.land_opened(opened)
    }

    /// Whether the tab opened, landed: one whose start its jar refused didn't.
    fn land_opened(&mut self, opened: bool) -> bool {
        if !opened {
            return false;
        }
        self.land_started_pane();
        let tabs = self.runtime.project().pane_tabs.as_ref();
        tabs.is_some_and(|tabs| tabs.active().host.jarred())
    }

    /// Land a tab's pane as the loop's drain does, once its start is done.
    pub(crate) fn land_started_pane(&mut self) {
        let mut patience = crate::patience::Patience::new("the tab's pane to land");
        while !self
            .runtime
            .pane_starts
            .wait(std::time::Duration::from_millis(50))
        {
            patience.tick(|| format!("no pane has landed{}", stuck_start::pane_start_dump(self)));
        }
        assert!(self.apply_pane_starts());
    }

    /// Land every tab still starting: what a restore, a restart or an agent
    /// opened with a hint starts.
    pub(crate) fn land_starting_tabs(&mut self) {
        while self
            .runtime
            .every_tab_set()
            .any(|(_, set)| set.tabs().iter().any(|tab| tab.pane.starting()))
        {
            self.land_started_pane();
        }
    }

    /// [`Self::start_capture`], its host landed.
    pub(crate) fn start_landed_capture(&mut self, expanded: &str, title: &str, display: &str) {
        self.start_capture(expanded, title, display);
        self.land_started_capture();
    }

    /// Land a `!` capture's host as the loop's drain does, once its start is
    /// done.
    pub(crate) fn land_started_capture(&mut self) {
        let mut patience = crate::patience::Patience::new("the capture's host to land");
        while !self
            .runtime
            .capture_starts
            .wait(std::time::Duration::from_millis(50))
        {
            patience.tick(|| "no host has landed".to_string());
        }
        assert!(self.apply_capture_starts());
    }

    /// Land a `!` capture still starting as its test ends: left to itself, it
    /// makes its jar's directory again once the test's has gone.
    pub(crate) fn land_unlanded_capture(&mut self) {
        let starting = (self.runtime.pending_capture.as_ref())
            .is_some_and(|capture| capture.jar_start.is_some());
        if starting {
            self.land_started_capture();
        }
    }

    /// Seed the listing with fake file rows (no real fs), mirroring the
    /// `state_with_rows` pattern, as a list drawn anew; clamps the cursor into
    /// range.
    pub(crate) fn seed_rows(&mut self, names: &[&str]) {
        let dir = self.state.active_project().left.listing.dir.clone();
        let p = self.state.active_project_mut();
        p.left.rows = names
            .iter()
            .map(|n| RowData {
                path: dir.join(n),
                display: (*n).to_string(),
                kind: EntryKind::File,
                deleted: false,
                away: false,
                entry_id: None,
            })
            .collect();
        p.left.list_generation = p.left.list_generation.wrapping_add(1);
        let len = p.left.rows.len();
        p.left.cursor.clamp(len);
    }

    /// Wait for the git view a key or command started to land, as the loop's
    /// drain lands it: its pager's title and text once mounted. `None` when
    /// none was started, or it landed as a flash instead of a pager.
    pub(crate) fn land_git_view(&mut self) -> Option<(String, String)> {
        self.runtime.project().pending_git_view.as_ref()?;
        let mut patience = crate::patience::Patience::new("the git view");
        while !self.drain_pending_git_view() {
            patience.tick(|| "not landed".to_string());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let pager = self.view.project().pager.as_ref()?;
        let text = pager
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        Some((pager.title.clone(), text))
    }

    /// Open `dir` as a project, its read made here and now: for a test about
    /// what follows.
    pub(crate) fn open_project_now(&mut self, dir: &std::path::Path) {
        use state::folder::{NewProject, ProjectFound};
        let places = crate::config::ConfigPlaces::here();
        self.open_found(ProjectFound {
            open: None,
            closed: Vec::new(),
            new: NewProject::read(dir, dir, &places),
            saved: None,
            places: super::session_restore::places::Places::default(),
        });
    }

    /// Read the folders `effects` open here and now, and land each as the
    /// worker's result is landed: for a test about what follows, not about
    /// the wait. Returns the other effects.
    pub(crate) fn open_folders(&mut self, effects: Vec<Effect>) -> Vec<Effect> {
        let mut rest = Vec::new();
        for effect in effects {
            let Effect::FileOp(op @ file_ops::FileOp::OpenFolder(_)) = effect else {
                rest.push(effect);
                continue;
            };
            let file_ops::FileOutcome::FolderOpened { number, read } = file_ops::run_file_op(op)
            else {
                panic!("a folder read lands as one");
            };
            let then = self.land_folder(number, read);
            rest.extend(self.open_folders(then));
        }
        rest
    }

    /// Wait for the folders being opened to land, as the loop's drain lands
    /// them, answer the agents that waited and return what is to follow.
    pub(crate) fn land_open_folders(&mut self) -> Vec<Effect> {
        let mut follows = Vec::new();
        loop {
            self.settle_gone_columns();
            let looking = |p: &runtime::ProjectRuntime| !p.gone_looks.is_empty();
            let mut views = self.view.projects.values();
            let beside = views.any(|v| v.beside.is_some() || v.turning.is_some());
            if !beside
                && !self.state.a_folder_is_opening()
                && !self.runtime.projects.values().any(looking)
            {
                self.settle_folder_answers();
                return follows;
            }
            let results = &mut self.runtime.file_results;
            crate::patience::until(
                "a folder to land",
                std::time::Duration::from_millis(1),
                || !results.is_empty(),
            );
            for effect in self.apply_file_outcomes().1 {
                // A path that led to a file: what reads it is next.
                match effect {
                    Effect::FileOp(op @ file_ops::FileOp::OpenFolder(_)) => self.spawn_file_op(op),
                    effect => follows.push(effect),
                }
            }
        }
    }

    /// Wait for the members a landed extraction pages to be read and shown, as
    /// the loop's drain lands them. Returns what is to follow.
    pub(crate) fn land_paged_files(&mut self) -> Vec<Effect> {
        let mut follows = Vec::new();
        while self.runtime.listing_refresh.paging > 0 {
            let results = &mut self.runtime.file_results;
            crate::patience::until("a page", std::time::Duration::from_millis(1), || {
                !results.is_empty()
            });
            follows.extend(self.apply_file_outcomes().1);
        }
        follows
    }

    /// `^s n` with home at `dir`, once column `b` has opened.
    pub(crate) fn open_second_commander_at(&mut self, dir: &std::path::Path) {
        self.open_second_commander_at_after(dir, |_| {});
    }

    /// [`Self::open_second_commander_at`], with `frame` run before the folder
    /// lands, as the loop draws one.
    pub(crate) fn open_second_commander_at_after(
        &mut self,
        dir: &std::path::Path,
        frame: impl FnOnce(&mut Self),
    ) {
        let mut open = navigate::OpenB::new(dir.to_path_buf(), "open");
        open.want.on_ok = Some(navigate::USERS_B.into());
        self.open_b(open);
        frame(self);
        self.land_open_folders();
    }

    /// An agent's `open_worktree` of `dir`, once it is answered.
    pub(crate) fn open_second_commander_at_background(
        &mut self,
        dir: &std::path::Path,
    ) -> anyhow::Result<()> {
        let path = dir.display().to_string();
        match self.answer_to(crate::mcp_cmd::McpCommand::OpenWorktree { path }) {
            crate::mcp_cmd::McpResponse::Error { message } => anyhow::bail!(message),
            crate::mcp_cmd::McpResponse::Ok { .. } => Ok(()),
        }
    }

    /// What an agent is answered in the project in view, once the folder it
    /// asks for has opened or failed to.
    pub(crate) fn answer_to(
        &mut self,
        command: crate::mcp_cmd::McpCommand,
    ) -> crate::mcp_cmd::McpResponse {
        let (reply, answer) = std::sync::mpsc::channel();
        self.serve_mcp(command, reply);
        self.land_open_folders();
        self.settle_folder_answers();
        answer.try_recv().expect("an answer")
    }

    /// Flash message text, if any — compact assertion helper.
    pub(crate) fn flash_text(&self) -> Option<&str> {
        self.state.flash.as_ref().map(|f| f.text.as_str())
    }

    /// Run `f` inside project `id`, as an MCP call from its agent runs, then
    /// put the active project back: how a test sets up and inspects a project
    /// the keyboard isn't in (#99).
    pub(crate) fn as_project<R>(
        &mut self,
        id: state::ProjectId,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.in_project(id, f)
    }

    /// Make project `id` the one the user sees and drives, as a switch does.
    /// Unlike [`Self::as_project`] it stays, and nothing is hidden from the
    /// user: no `in_background`, and the flash is theirs.
    pub(crate) fn make_active(&mut self, id: state::ProjectId) {
        assert!(
            self.state.has_project(id),
            "make_active is handed an open project"
        );
        self.state.active = id;
        self.runtime.active = id;
        self.view.active = id;
    }

    /// File an archive worker's outcome as the `Effect::Archive` worker does,
    /// tagged with the active project, for the drain (`apply_archive_outcomes`)
    /// to apply. Tests run the op inline (`run_archive_op`) and hand its
    /// outcome here.
    pub(crate) fn file_archive_outcome(&self, outcome: super::archive_ops::ArchiveOutcome) {
        let origin = self.state.active;
        self.runtime.archive_results.land((origin, outcome));
    }

    /// File a graveyard worker's outcome as `spawn_graveyard_op` does, tagged
    /// with the active project, for the drain (`apply_graveyard_outcomes`) to
    /// apply. Tests run the op inline
    /// (`run_graveyard_op`), on the thread that holds their state root, and
    /// hand its outcome here.
    pub(crate) fn file_graveyard_outcome(&self, outcome: super::graveyard_ops::GraveyardOutcome) {
        let origin = self.state.active;
        self.runtime.graveyard.results.land((origin, outcome));
    }

    /// File an inventory worker's outcome as `spawn_inventory_op` does, tagged
    /// with the active project, for the drain (`apply_inventory_outcomes`) to
    /// apply. Tests run the op inline
    /// (`run_inventory_op`) and hand its outcome here.
    pub(crate) fn file_inventory_outcome(&self, outcome: super::inventory_ops::InventoryOutcome) {
        let origin = self.state.active;
        self.runtime.inventory_results.land((origin, outcome));
    }

    /// File an image worker's outcome as `spawn_image_work` does, tagged with
    /// the active project, for the drain (`apply_image_outcomes`) to apply.
    /// Tests run the worker inline and hand its outcome here.
    pub(crate) fn file_image_outcome(&self, outcome: super::image_ops::ImageOutcome) {
        let origin = self.state.active;
        self.runtime.image_results.land((origin, outcome));
    }

    /// Wire the background git worker as `App::new` does once its thread
    /// spawns, so a cache miss enqueues a walk instead of running it inline.
    pub(crate) fn wire_git_worker(&mut self) {
        self.state.git_worker_available = true;
    }

    /// Look at git as the loop does on something that has just happened, and
    /// land what is found. Whether a column's git changed.
    pub(crate) fn look_at_git(&mut self) -> bool {
        self.state.refresh_git_state() | self.land_git_looks()
    }

    /// Make, on this thread, the looks the Model asked for, and land what they
    /// find; the looks at the exclude files they pass on join their column's
    /// requests. Whether a column's git changed.
    pub(crate) fn land_git_looks(&mut self) -> bool {
        let (mut found, mut passed_on) = (Vec::new(), Vec::new());
        for look in self.state.git_looks.take() {
            look.make(|look| found.push(look), |request| passed_on.push(request));
        }
        for request in passed_on {
            let cache = &mut self.state.col_mut(request.side).git_cache;
            cache.pending_git_requests.push(request);
        }
        let mut changed = false;
        for look in &found {
            changed |= self.state.apply_git_look(look);
        }
        changed
    }

    /// Ready project `id` for MCP: `home` is its home, its column lists `home`
    /// for real, and its context file is written.
    pub(crate) fn ready_test_project(&mut self, id: state::ProjectId, home: &std::path::Path) {
        self.as_project(id, |app| {
            let listing = crate::fs::listing::Listing::read(home).expect("home lists");
            let project = app.state.active_project_mut();
            project.home = Some(home.to_path_buf());
            project.left.listing = listing;
            app.state.rebuild_rows();
            app.write_context();
        });
    }

    /// A second project homed at `home`, beside the active one, readied by
    /// [`Self::ready_test_project`], with its context file where production
    /// keeps one (`process_context_path`). The active project stays active.
    pub(crate) fn add_test_project(&mut self, home: &std::path::Path) -> state::ProjectId {
        let project = state::AppState::test_default(home.to_path_buf())
            .projects
            .remove(0);
        let id = project.id;
        if let Ok(real) = std::fs::canonicalize(home) {
            self.state.note_real_dir(home, real);
        }
        self.state.projects.push(project);
        self.runtime
            .projects
            .insert(id, super::runtime::ProjectRuntime::default());
        self.view.projects.insert(
            id,
            super::view_state::ProjectView::new(
                crate::context::process_context_path(home, id),
                false,
            ),
        );
        self.ready_test_project(id, home);
        id
    }

    /// Close project `id` as `Space x` does once the user is out of it
    /// (`drop_project`). It must not be the active project; tests switch away
    /// first, as closing does.
    pub(crate) fn remove_test_project(&mut self, id: state::ProjectId) {
        self.drop_project(id);
    }

    /// Wait, at most five seconds, for `done`, landing the switcher's closed
    /// rows, read off the loop thread, as the loop does.
    pub(crate) fn land_closed_rows(&mut self, done: impl Fn(&Self) -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done(self) {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            self.apply_closed_rows();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }

    /// Wait, at most five seconds, for `W l`'s worktrees, read off the loop
    /// thread, to land as the loop lands them, and draw their list as if its
    /// wait for the times were over. Whether they did.
    pub(crate) fn land_worktree_rows(&mut self) -> bool {
        let landed = self
            .runtime
            .pickers
            .worktree_rows
            .results
            .wait(std::time::Duration::from_secs(5));
        self.apply_worktree_rows();
        self.end_worktrees_wait();
        landed
    }

    /// The open split as a save has it, its column's picks sorted in.
    pub(crate) fn saved_vsplit(&self) -> Option<crate::state::sessions::SavedVsplit> {
        let (mut split, picks) = self.draft_vsplit()?;
        if let (Some(column), Some(picks)) = (split.right_column.as_mut(), picks) {
            column.picks = picks.sorted();
        }
        Some(split)
    }

    /// Open a `cat` tab in project `id`, as that project's keyboard would, and
    /// return the tab's pane id.
    pub(crate) fn open_tab_in_project(
        &mut self,
        id: state::ProjectId,
        cwd: &std::path::Path,
    ) -> String {
        self.as_project(id, |app| {
            assert!(app.open_landed_tab_in("cat", cwd), "the tab opens");
            let tabs = app.runtime.project().pane_tabs.as_ref().expect("a tab");
            tabs.tabs().last().expect("a tab").info.id.clone()
        })
    }
}

/// How long the loop would wait for a timer armed for `at`.
pub(super) fn wait_for(at: std::time::Instant) -> std::time::Duration {
    at.saturating_duration_since(std::time::Instant::now())
}
