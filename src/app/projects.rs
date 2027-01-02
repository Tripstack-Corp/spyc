//! Opening a project, closing one, reopening one closed lately, and moving
//! between the open ones (#99): what the leader's project keys do — `Space
//! n`, `Space x`, `Space j`, `Space Space`, `Space 1-9`, and `Space ]` /
//! `Space [` — and how the dumps that cover every project head and name them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::state::folder::{NewProject, ProjectFound};
use super::state::{self, ProjectId, SwitcherRow};
use super::view_state::ProjectView;
use super::{App, Mode, Pane, PaneTabs, Prompt, PromptKind, UserKeymap};
use crate::keymap::ProjectAction;
use crate::mcp_cmd::McpResponse;
use crate::state::sessions::{ClosedProject, Held, SavedProject};
use crate::ui::pager::list_keys::ListKeys;
use crate::ui::{pager, project_chips};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

impl App {
    /// The project actions that need more than the model.
    pub(super) fn project_action(&mut self, action: ProjectAction) {
        match action {
            ProjectAction::Close => self.close_project(),
            ProjectAction::List => self.open_project_switcher(),
            ProjectAction::Attention => self.go_to_attention(),
            ProjectAction::Board => self.open_agent_board(),
            ProjectAction::Hosts => self.open_remote_hosts(),
            other => self.move_between_projects(other),
        }
    }

    /// Go to another open project. With one project open these do nothing,
    /// and say nothing, so a user who never opens a second sees no change.
    fn move_between_projects(&mut self, action: ProjectAction) {
        let ids: Vec<ProjectId> = self.state.open_projects().map(|p| p.id).collect();
        if ids.len() < 2 {
            return;
        }
        let here = ids
            .iter()
            .position(|id| *id == self.state.active)
            .unwrap_or(0);
        let to = match action {
            ProjectAction::Last => self
                .state
                .last_project
                .filter(|id| self.state.has_project(*id)),
            ProjectAction::Next => Some(ids[(here + 1) % ids.len()]),
            ProjectAction::Prev => Some(ids[(here + ids.len() - 1) % ids.len()]),
            ProjectAction::ByIndex(n) => {
                let to = usize::from(n).checked_sub(1).and_then(|i| ids.get(i));
                if to.is_none() {
                    self.state.flash_error(format!(
                        "no project {n} ({} {})",
                        crate::words::there(ids.len()),
                        ids.len()
                    ));
                }
                to.copied()
            }
            ProjectAction::JumpHome
            | ProjectAction::SetHomeHere
            | ProjectAction::Open
            | ProjectAction::Close
            | ProjectAction::List
            | ProjectAction::Attention
            | ProjectAction::Board
            | ProjectAction::Hosts => None,
        };
        if let Some(id) = to {
            self.switch_project(id);
        }
    }

    /// Each open project in switcher order, headed for a dump that covers them
    /// all (`project web`, the one in view marked), with its tabs if it has
    /// any. A dump draws the headings only while several are open.
    pub(super) fn tabs_by_project(&self) -> Vec<(String, Option<&PaneTabs>)> {
        let tabs: HashMap<ProjectId, &PaneTabs> = self.runtime.every_tab_set().collect();
        self.state
            .open_projects()
            .map(|p| {
                let mark = if p.id == self.state.active {
                    " (in view)"
                } else {
                    ""
                };
                (
                    format!("project {}{mark}", p.label()),
                    tabs.get(&p.id).copied(),
                )
            })
            .collect()
    }

    /// ` in web` for a dump line about something in project `id`, while
    /// several projects are open, and ` in web (closed)` once it has closed;
    /// nothing with one open.
    pub(super) fn in_project_note(&self, id: ProjectId) -> String {
        match self.state.label_of(id) {
            Some(label) if !self.state.has_project(id) => format!(" in {label} (closed)"),
            Some(label) if self.state.open_projects().nth(1).is_some() => format!(" in {label}"),
            _ => String::new(),
        }
    }

    /// `Space j`: list the open projects in switcher order, to go to one, and
    /// under them the projects closed lately, to reopen one. The closed rows
    /// are read on a worker and follow the open ones once they land
    /// (`spawn_closed_rows`), so the switcher opens at once and its numbers
    /// and highlight don't move. The one in view is highlighted. `j`/`k` and
    /// Enter, or `1`-`9`, pick (`switch_to_pending_project`).
    pub(super) fn open_project_switcher(&mut self) {
        self.clear_pending_pickers();
        let rows: Vec<SwitcherRow> = self
            .state
            .open_projects()
            .map(|p| SwitcherRow::Open(p.id))
            .collect();
        let active = self.state.active;
        let start = rows
            .iter()
            .position(|row| matches!(row, SwitcherRow::Open(id) if *id == active))
            .unwrap_or(0);
        let lines = self.switcher_lines(&rows);
        self.state.pending_projects = Some(rows);
        let mut view = pager::PagerView::new_styled("projects", lines);
        view.list_keys = Some(ListKeys::PROJECTS);
        view.picker_cursor = Some(start);
        view.picker = Some(pager::PickerKind::Projects);
        view.no_history = true;
        view.show_line_numbers = false;
        view.wrap = false;
        self.set_pager(view);
        self.spawn_closed_rows();
    }

    /// Add `closed` to the open switcher, after the projects already listed,
    /// and draw every row again, padded to the widest label of them all. The
    /// switcher is the pager in view, or the one the help covers, which
    /// `q` brings back; rows read for a switcher any other pager has covered
    /// land nowhere ([`Self::picker_in_view`]). Returns whether the pager in
    /// view changed.
    pub(super) fn show_closed_rows(&mut self, closed: Vec<ClosedProject>) -> bool {
        let in_view = self.picker_in_view(pager::PickerKind::Projects);
        let shown = self.view.project().pager.as_ref();
        let under_help = shown
            .and_then(|help| help.covered.as_ref())
            .is_some_and(|view| view.picker == Some(pager::PickerKind::Projects));
        if !in_view && !under_help {
            return false;
        }
        let Some(mut rows) = self.state.pending_projects.take() else {
            return false;
        };
        rows.extend(closed.into_iter().map(|c| SwitcherRow::Closed(Box::new(c))));
        let lines = self.switcher_lines(&rows);
        self.state.pending_projects = Some(rows);
        let shown = self.view.project_mut().pager.as_mut();
        let switcher = if in_view {
            shown
        } else {
            shown.and_then(|help| help.covered.as_deref_mut())
        };
        if let Some(view) = switcher {
            view.lines = lines.into();
            view.list_keys = Some(ListKeys::PROJECTS_AND_CLOSED);
        }
        in_view
    }

    /// The switcher's lines for `rows` ([`project_row`]). An open project has
    /// its agents' glyph as its chip in the status bar has it, how many tabs
    /// it has and its home, the one in view marked; a closed one is dimmed,
    /// with the tabs it saved and how long ago it closed.
    fn switcher_lines(&self, rows: &[SwitcherRow]) -> Vec<Line<'static>> {
        let tabs: HashMap<ProjectId, usize> = self
            .runtime
            .every_tab_set()
            .map(|(id, tabs)| (id, tabs.tabs().len()))
            .collect();
        let attention = self.project_attention();
        let pulse = self.spicy_pulse_color(self.view.agent_anim_frame);
        let several = self.state.open_projects().nth(1).is_some();
        let now = crate::sysinfo::epoch_secs();
        let texts: Vec<RowText> = rows
            .iter()
            .map(|row| match row {
                SwitcherRow::Open(id) => {
                    self.state
                        .project(*id)
                        .map_or_else(RowText::default, |p| RowText {
                            label: p.label(),
                            home: p.anchor().to_path_buf(),
                            tabs: tabs.get(id).copied().unwrap_or(0),
                            marker: if *id == self.state.active {
                                "← current"
                            } else {
                                ""
                            }
                            .to_owned(),
                            glyph: several.then(|| {
                                project_chips::cell(
                                    attention.get(id).copied(),
                                    pulse,
                                    &self.view.theme,
                                )
                            }),
                            dim: false,
                        })
                }
                SwitcherRow::Closed(closed) => RowText {
                    label: super::session_restore::saved_label(&closed.project),
                    home: closed.project.anchor().to_path_buf(),
                    tabs: closed.project.tabs.len(),
                    marker: self.closed_marker(closed, now),
                    glyph: several.then(|| Span::raw(" ")),
                    dim: true,
                },
            })
            .collect();
        let label_w = texts
            .iter()
            .map(|text| crate::ui::display_width(&text.label))
            .max()
            .unwrap_or(0);
        texts
            .into_iter()
            .enumerate()
            .map(|(i, text)| project_row(i, text, label_w))
            .collect()
    }

    /// `K` / `J` in the switcher: move the open project on `row` up or down
    /// one slot, as `:order` would. Returns the row it moved to and the
    /// switcher's lines drawn again; `None`, moving nothing, for a closed
    /// project's row or a move past the first or last open project.
    pub(super) fn move_switcher_row(
        &mut self,
        row: usize,
        up: bool,
    ) -> Option<(usize, Vec<Line<'static>>)> {
        let id = match self.state.pending_projects.as_ref()?.get(row)? {
            SwitcherRow::Open(id) => *id,
            SwitcherRow::Closed(_) => return None,
        };
        let slot = self.state.open_projects().position(|p| p.id == id)?;
        let to = if up { slot.checked_sub(1)? } else { slot + 1 };
        if to >= self.state.open_projects().count() {
            return None;
        }
        self.state.move_project(id, to);
        let closed = self
            .state
            .pending_projects
            .take()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| matches!(row, SwitcherRow::Closed(_)));
        let rows: Vec<SwitcherRow> = self
            .state
            .open_projects()
            .map(|p| SwitcherRow::Open(p.id))
            .chain(closed)
            .collect();
        let lines = self.switcher_lines(&rows);
        self.state.pending_projects = Some(rows);
        Some((to, lines))
    }

    /// Go to the switcher's row `idx`, or reopen the closed project it lists,
    /// and close the switcher, the pager of the project being left. Past the
    /// end of the list nothing happens, and the switcher stays open.
    pub(super) fn switch_to_pending_project(&mut self, idx: usize) {
        let Some(row) = self
            .state
            .pending_projects
            .as_ref()
            .and_then(|rows| rows.get(idx))
            .cloned()
        else {
            return;
        };
        self.clear_pager();
        self.state.pending_projects = None;
        self.view.needs_full_repaint = true;
        match row {
            SwitcherRow::Open(id) if self.state.has_project(id) => self.switch_project(id),
            SwitcherRow::Open(_) => {}
            SwitcherRow::Closed(closed) => self.ask_to_reopen(closed.project),
        }
    }

    /// Have a worker look for the directories of `saved`, a project closed
    /// lately, to reopen it once they have answered.
    fn ask_to_reopen(&mut self, saved: SavedProject) {
        let label = super::session_restore::saved_label(&saved);
        let anchor = saved.anchor().to_path_buf();
        let err_prefix = format!("project {label} not reopened");
        self.ask_for_project(anchor, Some(Box::new(saved)), err_prefix);
    }

    /// Reopen `saved`, a project closed lately, beside the open ones and go to
    /// it, as `-r` opens a project out of view: its column `a`, its tabs and
    /// its split as it saved them, and its context file written. A tab that
    /// would resume into a conversation an agent is in starts fresh
    /// ([`Self::held_conversations`]). A project open again meanwhile, `open`,
    /// is gone to instead, and the flash says so. It is the later restore a tab's jar was kept for (#2339),
    /// so that jar is taken back.
    fn reopen_project(&mut self, saved: &SavedProject, open: Option<ProjectId>, new: NewProject) {
        let label = super::session_restore::saved_label(saved);
        if let Some(id) = open {
            self.state.forget_closed(saved.anchor());
            self.switch_project(id);
            self.state.flash_info(format!("project {label} is open"));
            return;
        }
        // Nothing says yet whether a tab caught starting ran a program.
        let saved = &match self.as_its_starts_left_it(saved.clone()) {
            Ok(saved) => saved,
            Err(tab) => {
                self.state.flash_error(format!(
                    "project {label}: tab {tab} is still ending; try again in a moment"
                ));
                return;
            }
        };
        let held = self.held_conversations();
        let jars: Vec<&Path> = (saved.tabs.iter())
            .filter_map(|t| t.jar_socket.as_deref())
            .collect();
        self.no_longer_kept(&jars);
        let opened = self.restore_read(new, saved, &held);
        self.switch_project(opened.id);
        self.record_open_roots();
        self.state.forget_closed(saved.anchor());
        let mut parts = vec![format!(
            "reopened project {label} ({})",
            tab_count(
                self.runtime
                    .project()
                    .pane_tabs
                    .as_ref()
                    .map_or(0, |t| t.tabs().len())
            )
        )];
        if !opened.held.is_empty() {
            parts.push(format!(
                "{} {} open",
                crate::words::counted(opened.held.len(), "tab"),
                crate::words::plural(
                    opened.held.len(),
                    "starts fresh: another agent has its conversation",
                    "start fresh: another agent has their conversations"
                )
            ));
        }
        parts.extend(self.fresh_starts());
        let unopened = self.state.active_project().deferred_tabs.len();
        if unopened > 0 {
            parts.push(format!(
                "{} not opened, kept saved (session info says why)",
                crate::words::counted(unopened, "tab")
            ));
        }
        parts.extend(opened.problem);
        let text = parts.join("; ");
        if parts.len() > 1 {
            self.state.flash_error(text);
        } else {
            self.state.flash_info(text);
        }
    }

    /// What a reopened project's tabs mustn't resume into: the conversations
    /// every other running spyc's agents are in (`Held::by_running`), and
    /// those this spyc's own live tabs are in, each by the conversation it is
    /// pinned to and by its directory, for a zot whose command names its session.
    fn held_conversations(&self) -> Held {
        let mut held = Held::by_running(&crate::state::sessions::load_manifests());
        let live = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|tab| !tab.pane.is_closed() && tab.pane.exit_status().is_none());
        for tab in live {
            held.add_running(
                tab.info.agent().kind(),
                tab.info.pinned_session_id(),
                &tab.info.cwd,
                tab.info.codex_home.as_deref(),
            );
        }
        held
    }

    /// `Space n`'s prompt submitted: open `typed` as a project, read as `J`
    /// and Tab completion read a path: `~` and `$VAR` expanded, and a
    /// relative one against the focused column.
    pub(super) fn open_project_typed(&mut self, typed: &str) {
        let typed = typed.trim();
        if typed.is_empty() {
            return;
        }
        const WHAT: &str = "have a project's home";
        // A name with no colon is one in the list, which may be a host's.
        let of_the_list = !typed.starts_with(':');
        let Some(typed) = self.typed_to_make(typed, WHAT) else {
            return;
        };
        let path = crate::paths::expand(&typed);
        if of_the_list
            && path.is_relative()
            && let Some(why) = self.state.refused_there(WHAT)
        {
            self.state.flash_error(why);
            return;
        }
        let path = if path.is_absolute() {
            path
        } else {
            self.state.cur_real_dir().join(path)
        };
        self.ask_for_project(path, None, "project".into());
    }

    /// Go to the project a read found: one already open there, a closed one
    /// reopened, or a new one.
    pub(super) fn open_found(&mut self, found: ProjectFound) {
        let ProjectFound {
            open,
            closed,
            new,
            saved,
            places,
        } = found;
        // It may have closed since, or another opened there.
        let (anchor, start) = saved.as_deref().map_or_else(
            || (new.anchor.as_path(), new.dir.as_path()),
            |saved| (saved.anchor(), saved.start_dir.as_path()),
        );
        let is_there = |p: &&state::Project| p.anchor() == anchor || p.start_dir == start;
        let open = open
            .filter(|id| self.state.has_project(*id))
            .or_else(|| self.state.open_projects().find(is_there).map(|p| p.id));
        match saved {
            Some(saved) => {
                self.by_places(places, |app| app.reopen_project(&saved, open, new));
            }
            None => self.open_project(open, &closed, new),
        }
    }

    /// Open `new` as a project and go to it, starting its startup tabs as a
    /// launch there would. A directory an open project is anchored at, or
    /// started in, is that project's, so it is gone to instead: one directory is
    /// one project's. `closed` are the closed projects' anchors that name it.
    fn open_project(&mut self, open: Option<ProjectId>, closed: &[PathBuf], new: NewProject) {
        if let Some(id) = open {
            if id == self.state.active {
                let label = self.state.label_of(id).unwrap_or_default();
                self.state.flash_info(format!("already in project {label}"));
            }
            self.switch_project(id);
            return;
        }
        let (id, problem) = self.add_project(new);
        self.state
            .closed_projects
            .retain(|at| !closed.iter().any(|dir| dir == at.project.anchor()));
        self.switch_project(id);
        self.write_context();
        let label = self.state.label_of(id).unwrap_or_default();
        self.state.flash_info(format!("opened project {label}"));
        self.start_startup_tabs(false);
        if let Some(problem) = problem {
            self.state.flash_error(problem);
        }
    }

    /// The open project `saved` can't open beside: the one anchored where it
    /// is, or started where it started, compared canonical ([`opened_in`]), by
    /// what the restore under way knows of the disks.
    pub(super) fn project_at_saved(&self, saved: &SavedProject) -> Option<ProjectId> {
        let places = &self.runtime.disks.restores.places;
        let anchor = places.canonical(saved.anchor());
        let start = places.canonical(&saved.start_dir);
        let is_there = |p: &&state::Project| {
            self.state.real_dir(p.anchor()) == anchor || self.state.real_dir(&p.start_dir) == start
        };
        self.state.open_projects().find(is_there).map(|p| p.id)
    }

    /// Every open project's anchor and start dir, canonical, for [`opened_in`] off the
    /// loop thread.
    pub(super) fn open_dirs(&self) -> Vec<(PathBuf, PathBuf)> {
        self.state
            .open_projects()
            .map(|p| self.state.real_dirs(p))
            .collect()
    }

    /// A new project homed and started at `new.dir`, out of view, and what was
    /// wrong with its config, if anything:
    /// - its keymap that config's bindings and `init.lua`'s maps;
    /// - column `a` at its directory, unread, since the switch to it reads it on
    ///   a worker, with its repo root, harpoon and branch known now, so the
    ///   switch's git walk has a root to walk.
    pub(super) fn add_project(&mut self, new: NewProject) -> (ProjectId, Option<String>) {
        let NewProject {
            dir,
            anchor,
            mut config,
            problem,
            files,
            repo,
        } = new;
        self.view.config_reads.note_opened(&dir, files);
        for open in self.state.open_projects() {
            config.pane.agent_hud_as_beside(&open.config.pane);
        }
        let problem = problem.or_else(|| config.problems(self.told_of_jars()));
        let mut user_keymap = UserKeymap::from_bindings(config.bindings.clone());
        self.install_lua_maps(&mut user_keymap);
        let left = state::Commander::unread_at(&dir, &config);
        let homes = &self.state.active_project().pane.agent_hud;
        let pane =
            super::bootstrap::initial_pane(homes.claude_home.clone(), homes.agy_home.clone());
        let mut project = state::Project::new(
            Some(dir.clone()),
            left,
            dir.clone(),
            config,
            user_keymap,
            pane,
        );
        project.pane.agent_hud.choice = self.state.agent_hud_said;
        project.config_key = Some((dir.clone(), anchor));
        let id = project.id;
        self.state.insert_project(project);
        self.runtime.insert_project(id);
        let context = crate::context::process_context_path(&dir, id);
        self.view
            .insert_project(id, ProjectView::new(context, true));
        self.in_project(id, |app| {
            app.state.enter_read_repo(state::Side::Left, repo);
            app.reconcile_harpoon();
        });
        (id, problem)
    }

    /// `Space x`: close the project in view. The only project open isn't
    /// closed from the leader, since `:q` closes it, nor one from inside the
    /// editor the close would end, as pane commands aren't. One with a tab or
    /// an editor whose child still runs asks first, since closing ends them, and
    /// so does one with a tab whose program may (`unseen_ends`).
    pub(super) fn close_project(&mut self) {
        if self.state.open_projects().nth(1).is_none() {
            self.state.flash_error("the last project closes with :q");
            return;
        }
        if matches!(self.state.active_project().focus, state::Focus::Overlay) {
            self.state
                .flash_info("quit the editor first: closing the project ends it");
            return;
        }
        let id = self.state.active;
        let running = self.running_children();
        let unseen = self.unseen_in_view();
        if running == 0 && unseen.is_none() {
            self.close_project_now(id);
            return;
        }
        let label = self.state.label_of(id).unwrap_or_default();
        let count = match running {
            0 => String::new(),
            n => format!(" ({n} running)"),
        };
        let kind = PromptKind::CloseProject(id);
        let mut asks = format!("close project '{label}'{count}?");
        if let Some(held) = self.held_in_view() {
            asks = format!("{asks} {held}");
        }
        self.read_added_hosts();
        if let Some(ends) = self.production_in_view() {
            asks = format!("{asks} It {ends}.");
        }
        self.state.mode = Mode::Prompting(match unseen {
            None => Prompt::simple(kind, format!("{asks} [y/N] ")),
            Some(unseen) => {
                Prompt::simple(kind, format!("{asks} {unseen} [y/N] ")).answered_once_drawn()
            }
        });
    }

    /// Close project `id`, one of several open: from the project in view the
    /// user goes to the one they were in last, else a neighbour, first.
    pub(super) fn close_project_now(&mut self, id: ProjectId) {
        if id == self.state.active {
            let Some(to) = self.landing_after(id) else {
                return;
            };
            self.switch_project(to);
        }
        let label = self.state.label_of(id).unwrap_or_default();
        self.drop_project(id);
        self.state.flash_info(format!("closed project {label}"));
    }

    /// Drop project `id`, out of view, as closing it does:
    /// - its tabs' and editors' children are shut down off the loop thread,
    ///   as `^a x` shuts a tab's down, and its pager streams end;
    /// - its tabs' SSH-agent links are removed, as a closed tab's is;
    /// - its tabs' scope claims go, and a wait one of them parked is answered;
    /// - its context file is removed, and discovery's record of the roots
    ///   rewritten without it;
    /// - it leaves all three maps, its label kept for the work it left
    ///   running, and `Space Space` no longer goes to it;
    /// - it is kept as a save writes it, taken before its tabs shut down, for
    ///   `Space j` to reopen ([`Self::closed_snapshot`]).
    pub(super) fn drop_project(&mut self, id: ProjectId) {
        let mut snapshot = self.closed_snapshot(id);
        self.note_closed_starts(id);
        self.say_what_closing_tells(id, &mut snapshot.project);
        let ids: Vec<String> = self
            .runtime
            .every_tab_set()
            .filter(|(p, _)| *p == id)
            .flat_map(|(_, tabs)| tabs.tabs().iter().map(|e| e.info.id.clone()))
            .collect();
        self.forget_project(id, "the project this agent belongs to has closed");
        for pane_id in ids {
            self.remove_tab_link(&pane_id);
        }
        self.state.remember_closed(snapshot);
    }

    /// Drop project `id`, out of view, as [`Self::drop_project`] does but for
    /// keeping it to reopen. A wait one of its tabs' claims parked is answered
    /// with `why`.
    pub(super) fn forget_project(&mut self, id: ProjectId, why: &str) {
        assert_ne!(
            id, self.state.active,
            "a project is dropped once the user is out of it"
        );
        let mut owners = HashSet::new();
        let mut held = Vec::new();
        for (_, tabs) in (self.runtime.every_tab_set()).filter(|(project, _)| *project == id) {
            let tabs = tabs.tabs().iter();
            held.extend(tabs.map(|t| (t.info.id.clone(), t.pane.held_bytes())));
        }
        // Said while the tabs are there to be named.
        self.say_never_read(held);
        let closes = self.closes().clone();
        if let Some(mut project) = self.runtime.remove_project(id) {
            for answer in std::mem::take(&mut project.folder_answers) {
                answer.end();
            }
            if let Some(tabs) = project.pane_tabs.as_mut() {
                owners.extend(tabs.tabs().iter().map(|t| t.info.claim_owner.clone()));
                while tabs.remove_at(0, &closes) {}
            }
            for overlay in [project.top_overlay, project.top_overlay_right]
                .into_iter()
                .flatten()
            {
                let what = "a closed project's overlay".to_string();
                overlay.shutdown_detached(Duration::from_millis(250), what, &closes);
            }
        }
        self.drop_claims_of(&owners, why);
        if let Some(view) = self.view.remove_project(id) {
            crate::context::remove_context_file(&view.context_path);
        }
        self.state.remove_project(id);
        if self.state.last_project == Some(id) {
            self.state.last_project = None;
        }
        self.record_open_roots();
    }

    /// Drop the scope claims `owners` hold, and answer with `why` a wait one
    /// of them parked.
    pub(super) fn drop_claims_of(&mut self, owners: &HashSet<String>, why: &str) {
        self.state
            .scope_registry
            .retain(|c| !owners.contains(&c.owner));
        let (closed, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.runtime.scope_waiters)
            .into_iter()
            .partition(|w| owners.contains(&w.owner));
        self.runtime.scope_waiters = waiting;
        for wait in closed {
            let _ = wait.reply.send(McpResponse::Error {
                message: why.into(),
            });
        }
    }

    /// Where the user lands as project `id`, the one in view, closes: the
    /// project they were in last, else the next one, else the one before.
    pub(super) fn landing_after(&self, id: ProjectId) -> Option<ProjectId> {
        let ids: Vec<ProjectId> = self.state.open_projects().map(|p| p.id).collect();
        let here = ids.iter().position(|p| *p == id)?;
        self.state
            .last_project
            .filter(|last| *last != id && self.state.has_project(*last))
            .or_else(|| ids.get(here + 1).copied())
            .or_else(|| here.checked_sub(1).map(|i| ids[i]))
    }

    /// How many of the project in view's tabs and editors still have a child
    /// running, as `^a x` judges one: what closing the project ends.
    fn running_children(&self) -> usize {
        let project = self.runtime.project();
        let live = |pane: &Pane| !pane.is_closed() && pane.exit_status().is_none();
        let tabs = project
            .pane_tabs
            .iter()
            .flat_map(PaneTabs::tabs)
            .filter(|tab| live(&tab.pane))
            .count();
        let overlays = [&project.top_overlay, &project.top_overlay_right]
            .into_iter()
            .flatten()
            .filter(|pane| live(pane))
            .count();
        tabs + overlays
    }
}

/// `saved`'s anchor and start dir, each canonical where it still resolves.
pub(super) fn saved_dirs(saved: &SavedProject) -> (PathBuf, PathBuf) {
    let canonical = |dir: PathBuf| crate::fs::real_path(&dir).unwrap_or(dir);
    let (anchor, start) = named_dirs(saved);
    (canonical(anchor), canonical(start))
}

/// `saved`'s anchor and start dir as it names them.
pub(super) fn named_dirs(saved: &SavedProject) -> (PathBuf, PathBuf) {
    (saved.anchor().to_path_buf(), saved.start_dir.clone())
}

/// `:order N` moves the project in view to slot `N` of the open projects,
/// the one order `Space 1`-`9`, `Space j`, the status bar and a saved
/// session follow. Bare, it shows that order.
pub(super) fn cmd_order(app: &mut App, args: &str) -> Vec<super::Effect> {
    let open = app.state.open_projects().count();
    if open < 2 {
        app.state.flash_error("order: only one project is open");
        return Vec::new();
    }
    if args.is_empty() {
        let order: Vec<String> = app
            .state
            .open_projects()
            .enumerate()
            .map(|(i, p)| format!("{} {}", i + 1, p.label()))
            .collect();
        app.state.flash_info(format!("order: {}", order.join("  ")));
        return Vec::new();
    }
    match args.parse::<usize>() {
        Ok(n) if (1..=open).contains(&n) => {
            let id = app.state.active;
            app.state.move_project(id, n - 1);
            let label = app.state.active_project().label();
            app.state
                .flash_info(format!("order: {label} is project {n}"));
        }
        _ => app
            .state
            .flash_error(format!("usage: :order N, a slot from 1–{open}")),
    }
    Vec::new()
}

/// Whether one of `open`, the open projects' anchors and start dirs
/// ([`App::open_dirs`]), has the project with these, canonical, open: one anchored where it is, or
/// started where it started. A home is one project's, and a start dir is one
/// project's (`AppState::home_taken`, `move_start_dir`); one anchored at
/// another's start dir, which `:project` allows, still opens.
pub(super) fn opened_in(open: &[(PathBuf, PathBuf)], (anchor, start): &(PathBuf, PathBuf)) -> bool {
    open.iter()
        .any(|(open_anchor, open_start)| open_anchor == anchor || open_start == start)
}

/// What one switcher row shows besides its number.
#[derive(Default)]
struct RowText {
    label: String,
    home: PathBuf,
    tabs: usize,
    /// `← current` on the project in view, how long ago a closed one closed.
    marker: String,
    /// The project's agents' glyph (a blank for one with nothing to say)
    /// while several projects are open, and none with one.
    glyph: Option<Span<'static>>,
    /// A closed project's row is dimmed.
    dim: bool,
}

/// One switcher row: `[n] ■ label  k tabs  ← current  home`, the label
/// padded to `label_w` columns, the widest of the list's. The home comes
/// last, since it is the one column of no fixed width: a long one is cut at
/// the pager's edge rather than pushing the marker off it. It is
/// tilde-collapsed, as every displayed path is.
fn project_row(i: usize, text: RowText, label_w: usize) -> Line<'static> {
    let pad = " ".repeat(label_w.saturating_sub(crate::ui::display_width(&text.label)));
    let mut spans = vec![Span::raw(format!("  [{}] ", i + 1))];
    spans.extend(text.glyph);
    spans.push(Span::raw(format!(
        " {}{pad}  {:<8} {:<11} {}",
        text.label,
        tab_count(text.tabs),
        text.marker,
        crate::paths::display_tilde(&text.home),
    )));
    if text.dim {
        for span in &mut spans {
            span.style = span.style.add_modifier(Modifier::DIM);
        }
    }
    Line::from(spans)
}

/// `1 tab`, `3 tabs`.
fn tab_count(tabs: usize) -> String {
    if tabs == 1 {
        "1 tab".to_owned()
    } else {
        format!("{tabs} tabs")
    }
}
