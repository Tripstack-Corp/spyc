//! The `-r` picker's rows: a saved session as one line. Every part of a row
//! came off disk, so each is cleaned and cut by the one cleaner, and one
//! hostile session's row can't push the others out of view (#1868).
//!
//! A row's status comes from asking the session's jars, which a jar that
//! doesn't answer holds for the describe's wait: so each session is asked on
//! a worker of its own, the row says `checking` until its answers land, and
//! a pick made meanwhile waits for them, the picker drawn throughout (#2037).
//! A jar that doesn't answer is asked again for as long as a live jar can be
//! silent (#2225), the row still `checking`. A pick of a row whose answers
//! held the session back, a spyc taking it or owning a jar of it, asks its
//! jars again before it restores anything: that spyc may have died since the
//! picker opened (#2225). So does a pick of a session with a task a running
//! spyc's session names: that spyc may have taken it since (#2339). A record
//! saved again since the picker read it, by a spyc that has gone, is read and
//! its jars asked afresh (#1882).
//!
//! A restore keeps a jar that didn't answer, so what the picker heard as it
//! opened isn't enough for one: a jar silent then may answer by the pick, and
//! another spyc's look offer it. The pick asks again, this spyc's mark beside
//! each jar first, which every look and discard leaves alone (#2360).

use super::landing::spawn_worker;
use super::{App, Effect, Wake};
use crate::pane::jar::start_mark::{AskedMarks, mark_asked};
use crate::state::sessions::{AgentKind, Around, Judged, Manifest, SavedProject};

/// The most columns of a `-r` picker row's session name, project path, tab
/// labels and conversations, and of a several-project row's list: one hostile
/// saved session's row stays one line on a wide terminal and leaves the
/// others in view (#1868).
const ROW_NAME_COLS: usize = 40;
const ROW_PATH_COLS: usize = 50;
const ROW_LIST_COLS: usize = 30;
const ROW_PROJECTS_COLS: usize = 110;

/// One `-r` picker row. With one project it reads as a session always has: the
/// project's path, its tab labels and its agents' conversations. With several,
/// the projects take the path's place. `status_column` makes room for the
/// `status` ([`row_status`]) when any row carries one.
pub(super) fn picker_row(
    index: usize,
    manifest: &Manifest,
    status: &str,
    status_column: bool,
) -> String {
    let age = crate::state::sessions::format_relative_time(manifest.epoch_secs);
    // A session's name and what it holds came off disk: each part cleaned
    // and cut by the one cleaner (#1868).
    let name = if manifest.name.is_empty() {
        "(unnamed)".to_owned()
    } else {
        spyc_jar::clean::shown(&manifest.name, ROW_NAME_COLS)
    };
    let status = if status_column {
        format!("{status:<9}")
    } else {
        String::new()
    };
    let place = match manifest.projects.as_slice() {
        [project] => project_row(project),
        projects => spyc_jar::clean::shown(
            &crate::state::sessions::project_list_label(projects),
            ROW_PROJECTS_COLS,
        ),
    };
    let row = format!("  [{}]  {name:<22} {status}{age:<14} {place}", index + 1);
    match manifest.saved_where() {
        Some(saved) => format!("{row} — {saved}; spyc can't see whether it still runs there"),
        None => row,
    }
}

/// A one-project row's place: the project's path, its tab labels, and the
/// conversations its agents were in.
fn project_row(project: &SavedProject) -> String {
    use crate::state::sessions;
    let tab_count = project.tabs.len();
    let names: Vec<&str> = project.tabs.iter().map(|t| t.label.as_str()).collect();
    // Show agent session info (claude/codex) for tabs that have it.
    // Picker tooltips group by kind so a session with mixed
    // claude+codex panes is legible at a glance.
    let agent_info: Vec<String> = project
        .tabs
        .iter()
        .filter_map(|t| {
            let sid = t.agent_session_id.as_deref()?;
            let short_id = sessions::short_id(sid);
            let kind = t.effective_kind();
            if kind == AgentKind::Other {
                return None;
            }
            Some(
                crate::agent::profile_for(kind)
                    .picker_label(&short_id, t.agent_session_name.as_deref()),
            )
        })
        .collect();
    let tab_info = if tab_count == 0 {
        String::new()
    } else {
        format!(
            "  [{}]",
            spyc_jar::clean::shown(&names.join(", "), ROW_LIST_COLS)
        )
    };
    let agent_suffix = if agent_info.is_empty() {
        String::new()
    } else {
        format!(
            "  {}",
            spyc_jar::clean::shown(&agent_info.join(", "), ROW_LIST_COLS)
        )
    };
    let path = spyc_jar::clean::shown_path(&project.anchor().display().to_string(), ROW_PATH_COLS);
    format!("{path}{tab_info}{agent_suffix}")
}

/// What a `-r` picker row says of its session: `checking` until its jars
/// have answered, `running` when another spyc has it, `no answer` when a
/// jar of it didn't answer in time, else nothing.
pub(super) fn row_status(judged: Option<&Judged>) -> &'static str {
    match judged {
        None => "checking",
        Some(j) if j.taken.is_some() => "running",
        Some(j) if !j.unanswered.is_empty() => "no answer",
        Some(_) => "",
    }
}

/// Whether `judged` holds its session back from a restore that takes its
/// jars: another spyc has it, or owns a jar of it. A pick acts on that only
/// once its jars were asked after the pick (#2225).
fn holds_back(judged: &Judged) -> bool {
    judged.taken.is_some() || !judged.held.is_empty() || !judged.on_its_way.is_empty()
}

/// The `-r` picker's lines: `[n] new session`, then a row per session.
pub(super) fn picker_lines(manifests: &[Manifest], judged: &[Option<Judged>]) -> Vec<String> {
    // A session saved elsewhere is marked as that, never as running (#1848).
    let statuses: Vec<&str> = manifests
        .iter()
        .enumerate()
        .map(|(i, m)| {
            if m.saved_elsewhere() {
                ""
            } else {
                row_status(judged.get(i).and_then(Option::as_ref))
            }
        })
        .collect();
    let status_column = statuses.iter().any(|s| !s.is_empty());
    let mut lines = vec!["  [n]  new session".to_string()];
    lines.extend(
        manifests
            .iter()
            .zip(&statuses)
            .enumerate()
            .map(|(i, (manifest, status))| picker_row(i, manifest, status, status_column)),
    );
    lines
}

/// Where the `-r` picker's workers land what each session's jars said,
/// each tagged with its asking and the session's row.
#[derive(Default)]
pub(super) struct Judging {
    landed: super::landing::Landing<Said>,
    /// Askings so far.
    asked: u64,
    /// Each row's last asking, in the picker shown: what an older one lands
    /// is dropped.
    rows: Vec<RowAsked>,
    /// A test's fault: each worker begun from now on stops as a panic stops
    /// it.
    #[cfg(test)]
    pub(super) workers_stop: bool,
}

/// What one asking of the jars of the session on row `row` heard.
struct Said {
    asking: u64,
    row: usize,
    judged: Judged,
    marks: AskedMarks,
}

/// A row's last asking.
#[derive(Default)]
struct RowAsked {
    /// Its number, by [`Judging::asked`].
    asking: u64,
    /// For a pick: the marks go beside the jars first.
    marking: bool,
    /// Those marks, once it has landed.
    marks: AskedMarks,
}

impl Judging {
    /// Begin an asking of `row`, for a pick when `marking`: its number.
    fn begin(&mut self, row: usize, marking: bool) -> u64 {
        self.asked += 1;
        if self.rows.len() <= row {
            self.rows.resize_with(row + 1, RowAsked::default);
        }
        self.rows[row] = RowAsked {
            asking: self.asked,
            marking,
            marks: AskedMarks::default(),
        };
        self.asked
    }

    /// Whether `row` was last asked for a pick.
    fn asked_for_a_pick(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| r.marking)
    }

    /// The marks `row`'s last asking made, the picker's others undone.
    fn picked(&mut self, row: usize) -> AskedMarks {
        let picked = self.rows.get_mut(row).map(|r| std::mem::take(&mut r.marks));
        self.rows.clear();
        picked.unwrap_or_default()
    }
}

impl App {
    /// Ask the jars of each session in `manifests` on a worker of its own;
    /// what each says lands on `runtime.sessions_judged`, tagged with its
    /// asking and the session's row. A session whose answer needs no jar asked
    /// is judged here. What is judged at once, row by row.
    pub(super) fn judge_sessions(&mut self, manifests: &[Manifest]) -> Vec<Option<Judged>> {
        self.judge_rows(manifests, manifests, false)
    }

    /// [`Self::judge_sessions`] for the rows `manifests`, among `all` the
    /// saved sessions, for a pick when `marking`.
    fn judge_rows(
        &mut self,
        manifests: &[Manifest],
        all: &[Manifest],
        marking: bool,
    ) -> Vec<Option<Judged>> {
        // A test holds the picker here, its sessions read (#1882).
        crate::pause::at("restore.asking");
        self.runtime.sessions_judged.rows.clear();
        let sessions = crate::pane::jar::place::this_users_sessions();
        let own = crate::pane::jar::session::own_session();
        // Read here: a test's state root is its own thread's.
        let saved = crate::state::sessions::sessions_dir();
        let all = std::sync::Arc::new(all.to_vec());
        let mut judged = Vec::with_capacity(manifests.len());
        for (row, manifest) in manifests.iter().enumerate() {
            let asking = self.runtime.sessions_judged.begin(row, marking);
            if let Some(now) = manifest.judged_without_asking(&sessions, own.as_deref()) {
                judged.push(Some(now));
                continue;
            }
            judged.push(None);
            let place = (sessions.clone(), own.clone(), saved.clone());
            self.ask_off_loop(
                (asking, row, marking),
                manifest,
                place,
                Some(std::sync::Arc::clone(&all)),
            );
        }
        judged
    }

    /// Ask `manifest`'s jars on a worker, `place` saying where its session
    /// jars, this spyc's own and the saved sessions are, among `all` the
    /// saved sessions, read on the worker when not given; what they say lands
    /// tagged with the asking and its row. When `marking`, this spyc's marks go
    /// beside the jars first.
    fn ask_off_loop(
        &self,
        (asking, row, marking): (u64, usize, bool),
        manifest: &Manifest,
        (sessions, own, saved): (
            std::path::PathBuf,
            Option<std::path::PathBuf>,
            Option<std::path::PathBuf>,
        ),
        all: Option<std::sync::Arc<Vec<Manifest>>>,
    ) {
        let results = self
            .runtime
            .sessions_judged
            .landed
            .sender_waking(self.loop_waker(Wake::SessionsJudged));
        let (manifest, stopped) = (manifest.clone(), manifest.clone());
        #[cfg(test)]
        let stops = self.runtime.sessions_judged.workers_stop;
        // Here: a test's state root is its own thread's.
        let tokens = marking
            .then(|| crate::pane::jar::place::tokens_of(self.runtime.jar_place.as_ref()))
            .flatten();
        let said = move |judged, marks| Said {
            asking,
            row,
            judged,
            marks,
        };
        spawn_worker(
            results,
            move || {
                #[cfg(test)]
                assert!(!stops, "a test's fault: the worker stops");
                let marks = tokens.map_or_else(AskedMarks::default, |dir| {
                    mark_asked(&dir, manifest.jar_sockets())
                });
                let all = all.unwrap_or_else(|| {
                    let read = saved
                        .as_deref()
                        .map(crate::state::sessions::load_manifests_in);
                    read.unwrap_or_default().into()
                });
                let around = Around {
                    sessions: &sessions,
                    own: own.as_deref(),
                    saved: saved.as_deref(),
                    all: &all,
                };
                said(manifest.judge_asking_again(around), marks)
            },
            // A worker that stopped asked nothing.
            move |_| said(Judged::none_asked(&stopped), AskedMarks::default()),
        );
    }

    /// Judge `manifest`, the current picker's row `row`, again for its pick: what it is
    /// now when no jar needs asking, else `None` and its jars asked off the
    /// loop, the row `checking` until they answer.
    fn ask_again(&mut self, row: usize, manifest: &Manifest) -> Option<Judged> {
        let sessions = crate::pane::jar::place::this_users_sessions();
        let own = crate::pane::jar::session::own_session();
        let asking = self.runtime.sessions_judged.begin(row, true);
        let now = manifest.judged_without_asking(&sessions, own.as_deref());
        if let Some(slot) = self.state.session_verdicts.get_mut(row) {
            slot.clone_from(&now);
        }
        if now.is_some() {
            return now;
        }
        self.redraw_session_picker();
        let saved = crate::state::sessions::sessions_dir();
        self.ask_off_loop((asking, row, true), manifest, (sessions, own, saved), None);
        None
    }

    /// Take in what the current picker's sessions' jars said: each row
    /// redrawn, and a pick that waited on its row made. Whether the frame
    /// changed, and the pick's effects.
    pub(crate) fn apply_sessions_judged(&mut self) -> (bool, Vec<Effect>) {
        let landed = self.runtime.sessions_judged.landed.drain();
        let mut changed = false;
        for said in landed {
            if self.state.pending_sessions.is_none() {
                continue;
            }
            let row = self.runtime.sessions_judged.rows.get_mut(said.row);
            let Some(row) = row.filter(|row| row.asking == said.asking) else {
                continue;
            };
            if let Some(slot) = self.state.session_verdicts.get_mut(said.row) {
                *slot = Some(said.judged);
                row.marks = said.marks;
                changed = true;
            }
        }
        if !changed {
            return (false, Vec::new());
        }
        self.redraw_session_picker();
        let effects = match self.state.session_pick.as_ref().map(|(row, _)| *row) {
            Some(row)
                if self
                    .state
                    .session_verdicts
                    .get(row)
                    .is_some_and(Option::is_some) =>
            {
                self.pick_session(row).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        (true, effects)
    }

    /// Draw the `-r` picker's rows again, as its sessions' jars have said.
    fn redraw_session_picker(&mut self) {
        let Some(manifests) = &self.state.pending_sessions else {
            return;
        };
        let lines = picker_lines(manifests, &self.state.session_verdicts);
        let picker = self
            .view
            .project_mut()
            .pager
            .as_mut()
            .filter(|v| v.picker == Some(crate::ui::pager::PickerKind::Sessions));
        if let Some(view) = picker {
            view.lines = crate::ui::pager::PagerView::new_plain("", lines).lines;
            self.view.needs_full_repaint = true;
        }
    }

    /// Wait up to `timeout` for a session's jars' answers to land, leaving
    /// them for [`Self::apply_sessions_judged`].
    #[cfg(test)]
    pub(super) fn wait_for_judged_sessions(&mut self, timeout: std::time::Duration) -> bool {
        self.runtime.sessions_judged.landed.wait(timeout)
    }

    /// Restore the session on the picker's row `row` once its jars have
    /// answered; until then the pick waits, said in a flash, and the picker
    /// stays. Answers given before the pick are asked for again, this spyc's
    /// marks beside the jars, when they held the session back (#2225), are of a
    /// session with a task a running spyc's names (#2339), or lack one that
    /// the restore would keep a jar for (#2360). The restore looks again at the
    /// jars they found there too, to name the program of one gone by the pick
    /// as ended (#2380). `None` when there is no such row.
    pub(super) fn pick_session(&mut self, row: usize) -> Option<Vec<Effect>> {
        let session = self.state.pending_sessions.as_ref()?.get(row)?.clone();
        let mut asked_first = match self.state.session_pick.take() {
            Some((picked, first)) if picked == row => first,
            _ => None,
        };
        let mut verdict = self.state.session_verdicts.get(row).cloned().flatten();
        let ask_first = |now: &Judged| {
            holds_back(now) || !now.unanswered.is_empty() || Self::another_names_a_task_of(&session)
        };
        // One saved elsewhere is a question first, and asked once it is this
        // spyc's.
        if session.saved_where().is_none()
            && !self.runtime.sessions_judged.asked_for_a_pick(row)
            && verdict.as_ref().is_none_or(ask_first)
        {
            if let Some(first) = &verdict {
                let found = asked_first.get_or_insert_default();
                found.extend(first.asked(&session));
            }
            verdict = self.ask_again(row, &session);
        }
        let Some(judged) = verdict else {
            self.state.session_pick = Some((row, asked_first));
            let name = spyc_jar::clean::shown(&session.name, ROW_NAME_COLS);
            self.state
                .flash_info(format!("checking {name}'s jars before restoring it…"));
            return Some(Vec::new());
        };
        let marks = self.runtime.sessions_judged.picked(row);
        self.state.pending_sessions = None;
        self.state.session_pick = None;
        self.state.session_verdicts.clear();
        self.state.taking_over = None;
        self.clear_pager();
        self.view.needs_full_repaint = true;
        // One saved on another process table comes back on a person's
        // answer (#1848).
        if session.saved_where().is_some() {
            return Some(self.restore_or_ask(session));
        }
        self.restoring_the_jars_of(&session);
        let found = asked_first.unwrap_or_default();
        Some(self.restore_session_judged(&session, &judged, &found, marks))
    }

    /// Restore `manifest`, a session a person took over from another process
    /// table (#1848), as a pick restores one: its jars asked off spyc's loop,
    /// the restore made once they answer, said in a flash meanwhile. It
    /// waits in the picker, its one row, as a pick does: a modal pager, so no
    /// tab is opened meanwhile that its restore would end.
    pub(super) fn restore_taken_over(&mut self, manifest: Manifest) -> Vec<Effect> {
        let name = spyc_jar::clean::shown(&manifest.name, ROW_NAME_COLS);
        self.show_the_one_to_restore(&format!("taking over {name}"), manifest);
        self.state.taking_over = Some(name);
        self.pick_session(0).unwrap_or_default()
    }

    /// Restore `manifest`, the record a spyc that has gone saved last, after
    /// the one a restore read (#1882), as a pick restores one: its own jars
    /// asked, off spyc's loop, whatever the older record's said, and claimed
    /// as any restore claims one. It waits as a take-over does
    /// ([`Self::restore_taken_over`]). `found`, the jars the picker found
    /// there, is kept for the look at which have gone since (#2380).
    pub(super) fn restore_saved_since(
        &mut self,
        manifest: Manifest,
        found: std::collections::HashSet<std::path::PathBuf>,
    ) -> Vec<Effect> {
        let name = spyc_jar::clean::shown(&manifest.name, ROW_NAME_COLS);
        self.show_the_one_to_restore(&format!("{name} was saved again since"), manifest);
        self.state.session_pick = Some((0, Some(found)));
        self.pick_session(0).unwrap_or_default()
    }

    /// Show `manifest` as the picker's one row, its jars asked, under a
    /// title that says `what` and that its restore waits on them.
    fn show_the_one_to_restore(&mut self, what: &str, manifest: Manifest) {
        let all = crate::state::sessions::load_manifests();
        let judged = self.judge_rows(std::slice::from_ref(&manifest), &all, true);
        let title = format!("{what}: checking its jars, then restoring it — q drops it");
        self.open_session_picker(&title, vec![manifest], judged);
    }

    /// Show `manifests` as the `-r` picker's rows, as `judged` so far, its
    /// cursor on the first.
    pub(super) fn open_session_picker(
        &mut self,
        title: &str,
        manifests: Vec<Manifest>,
        judged: Vec<Option<Judged>>,
    ) {
        let lines = picker_lines(&manifests, &judged);
        self.state.pending_sessions = Some(manifests);
        self.state.session_verdicts = judged;
        self.state.session_pick = None;
        let mut view = crate::ui::pager::PagerView::new_plain(title, lines);
        view.picker_cursor = Some(Self::SESSION_PICKER_HEADER_ROWS);
        view.picker = Some(crate::ui::pager::PickerKind::Sessions);
        self.set_pager(view);
    }

    /// Forget the `-r` picker's rows. A take-over waiting in it is dropped,
    /// and a flash says so: its record is this spyc's already, so `spyc -r`
    /// restores it once this spyc has quit. Whether one was.
    pub(crate) fn drop_pending_sessions(&mut self) -> bool {
        self.state.pending_sessions = None;
        self.state.session_pick = None;
        self.runtime.sessions_judged.rows.clear();
        let Some(name) = self.state.taking_over.take() else {
            return false;
        };
        self.state.flash_info(format!(
            "the take-over of {name} was dropped: `spyc -r` restores it once this spyc has quit"
        ));
        true
    }
}
