//! The saved tabs a restore doesn't start again by their plan: one spyc can't
//! rebuild (`ResumeAction::Refuse`), and one whose start would send its agent
//! a prompt it had already (#2478,
//! [`crate::agent::resume::sends_its_prompt_again`]). While the jar of either
//! may still hold its program, the tab is taken back from it and nothing is
//! ever started in its place (#2479, `Record::TakingBack`). With that jar
//! gone, the first stays saved, unopened, and the second opens on a stand-in
//! that says why: `^a R` is the person's word to start it.
//!
//! A session handed over (`^d`, `:upgrade`, `:detach`, `:attach`:
//! `Manifest::handed_over`) starts nothing in the place of a program that has
//! ended, before its save or since: that tab comes back ended (SPYC-TRAP
//! `handover-starts-no-ended-tab`). After a quit or a crash a tab whose save says
//! that its program had ended stays ended, whatever it ran. One saved as it ran
//! starts again when it is a shell's or an agent's. A command may be a deploy, so
//! one is left ended once its program has ([`BackFrom::leaves_ended`], #2788),
//! but where the save says that a quit told it to end.
//!
//! A copy of a session (`CopyOf`) holds its own tabs, and takes no jar of the
//! original's.

use super::super::state::restore::DeferredTab;
use super::super::{App, Pane, PaneTabs, TabEntry, TabInfo};
use super::shell_tab::{CopyOf, runs_a_command};
use crate::agent::{RestorePlan, ResumeAction};
use crate::pane::earlier::Earlier;
use crate::pane::jar;
use crate::pane::jar::remote::Why;
use crate::proc_group::table::Whereabouts;
use crate::state::sessions::{Manifest, SavedProgramState as State, SavedTab};

/// What saved tabs come back from.
#[derive(Clone, Copy)]
pub(super) enum BackFrom<'a> {
    /// A session whose spyc quit or crashed, or a closed project.
    Save,
    /// [`Self::Save`], of a session saved before this machine last started.
    SaveOfEarlierBoot,
    /// A session one spyc handed to another.
    Handover,
    /// A session another spyc has, or one saved elsewhere.
    Copy(&'a CopyOf),
}

impl<'a> BackFrom<'a> {
    /// What `manifest`'s tabs come back from, `copy_of` when it is a copy.
    /// `handed` is the save this spyc was started to take: a handover's too
    /// when its spyc went without one, its terminal closed (`spyc attach`).
    pub(super) fn of(
        manifest: &Manifest,
        copy_of: Option<&'a CopyOf>,
        handed: Option<u64>,
    ) -> Self {
        match copy_of {
            Some(copy) => Self::Copy(copy),
            None if manifest.handed_over() => Self::Handover,
            None if matches!(handed, Some(id) if id == manifest.id) => Self::Handover,
            None if manifest.whereabouts() == Some(Whereabouts::EarlierBoot) => {
                Self::SaveOfEarlierBoot
            }
            None => Self::Save,
        }
    }

    pub(super) const fn copy(self) -> Option<&'a CopyOf> {
        match self {
            Self::Copy(copy) => Some(copy),
            Self::Save | Self::SaveOfEarlierBoot | Self::Handover => None,
        }
    }

    /// Whether `tab` comes back from it ended.
    pub(super) fn brings_back_ended(self, tab: &SavedTab) -> bool {
        matches!(self, Self::Handover) && has_ended(tab)
    }

    /// Whether `tab` isn't started again once its program has ended (#2788). A
    /// quit, or a project's closing, ends one to start it again, and its save then
    /// says that it was told to. One saved as ended had ended before that. Of those
    /// saved as they ran, a command is left ended, and a shell and an agent start.
    pub(super) fn leaves_ended(self, tab: &SavedTab) -> bool {
        matches!(self, Self::Save | Self::SaveOfEarlierBoot)
            && match tab.program_state {
                State::Running => LEAVES_WHAT_RAN && runs_a_command(tab),
                // One whose start ran nothing is saved so too, and starts.
                State::Ended => LEAVES_WHAT_HAD_ENDED && tab.says_it_ran(),
                _ => false,
            }
    }

    /// Whether `tab` had ended by its save, and nothing starts it but `^a R`: its
    /// record stays as it is, its conversation another spyc's by now or not.
    pub(super) fn keeps_ended(self, tab: &SavedTab) -> bool {
        self.brings_back_ended(tab) || (tab.program_state == State::Ended && self.leaves_ended(tab))
    }

    /// Whether the plan of `tab`, left if ended, is only to take back the program
    /// its save names: a start would look for that, and run the command again
    /// if it ended meanwhile.
    pub(super) fn starts_nothing(self, tab: &SavedTab) -> bool {
        self.leaves_ended(tab)
            && tab.copy_of.is_none()
            && tab.jar_program.is_some()
            && tab.jar_socket.is_some()
    }

    /// Why the start of `tab`, on another host, runs.
    pub(super) fn why_there(self, tab: &SavedTab) -> Why {
        if matches!(self, Self::Handover) {
            Why::TakenOver
        } else if self.leaves_ended(tab) {
            Why::LeftEnded
        } else {
            Why::Restored
        }
    }

    /// What `tab`, left ended, says, and whether the record its jar left is in it.
    fn says_it_ended(self, tab: &SavedTab) -> (String, bool) {
        if !matches!(self, Self::Handover) && tab.program_state == State::Ended {
            return (format!("{HAD_ENDED}{RUNS_AGAIN}"), false);
        }
        let restarted = match self {
            Self::Handover | Self::Copy(_) => return (ENDED.into(), false),
            Self::Save => "",
            Self::SaveOfEarlierBoot => RESTARTED_SINCE,
        };
        // A jar that went after its program ended may have left how.
        let record = tab.jar_socket.as_deref().and_then(jar::note_of_record);
        let has_record = record.is_some();
        let (kept, record) = record.map_or((NOT_KEPT, String::new()), |r| (NOT_SHOWN, r));
        let says = format!("{ENDED_AWAY}{kept}{restarted}{record}{RUNS_AGAIN}");
        (says, has_record)
    }
}

/// Whether a command saved as it ran, no quit having told it to end, is left
/// ended whatever ended it since: a crash or a restart of the machine too.
const LEAVES_WHAT_RAN: bool = true;

/// Whether a tab saved as ended, its save naming what ran, is left so, after a
/// quit as after a crash: a command's, a shell's or an agent's.
const LEAVES_WHAT_HAD_ENDED: bool = true;

/// Whether `tab` was saved with a program and no start of it under way: one
/// that ran, or was told to end, by a start that failed or a refused `^a R`.
const fn had_a_program(tab: &SavedTab) -> bool {
    matches!(tab.program_state, State::Running | State::ToldToEnd)
}

/// Whether the program of `tab` has ended: its save saw it end, or it has
/// ended since, and its jar has gone.
fn has_ended(tab: &SavedTab) -> bool {
    tab.program_state == State::Ended
        || (had_a_program(tab)
            && crate::pane::jar::held(tab.jar_socket.as_deref(), tab.jar_process).is_none()
            && Earlier::of_saved(tab).shown_ended().is_ok())
}

/// How a restore brings a saved tab back.
pub(super) enum ComesBack {
    /// Started by its plan, or taken back from its jar.
    ByItsPlan,
    /// Taken back from its jar, never started.
    FromItsJar,
    /// Left unstarted, so its prompt isn't sent again.
    Unstarted,
    /// Its program had ended by its save or before it was handed over, or is a
    /// command that ended with no spyc there: left ended.
    Ended,
    /// Kept saved, unopened, for this reason.
    Unopened(String),
}

/// What a tab left unstarted for its prompt says.
const UNSTARTED: &str = "spyc: this tab's agent wasn't started: spyc doesn't know \
                         its\nconversation, and starting it may send its prompt again.\n\n^a R \
                         starts it anyway.\n";

/// What a tab says whose command spyc can't tell gives a prompt or not
/// ([`crate::agent::resume::prompt_is_unknown`]).
const UNTOLD: &str = "spyc: this tab's agent wasn't started: spyc can't read its whole\ncommand, \
                      which may send a prompt again.\n\n^a R starts it anyway.\n";

/// What a tab says whose resume spyc can't tell in its command
/// ([`crate::agent::resume::resume_is_unclear`]).
const UNREAD: &str = "spyc: this tab's agent wasn't started. spyc can't tell the resume flag\n\
                      in its command from another option's value, or where a $(…) in it ends,\n\
                      so it left the command as it was.\n\n\
                      ^a R starts it as saved, which sends any prompt again.\n";

/// What a tab says whose conversation is known, and whose prompt spyc can't
/// leave out of its command.
const UNPARTED: &str = "spyc: this tab's agent wasn't started: its command may send a\nprompt \
                        again.\n\n^a R starts it anyway.\n";

/// What a tab says that came back from a handover ended.
const ENDED: &str = "spyc: this tab's program has ended. Its output wasn't kept.\n\n^a R starts \
                     it again.\n";

/// What a tab says whose command ended with no spyc there: what of it wasn't
/// kept, [`RESTARTED_SINCE`] too where that is known, the record its jar left if
/// any, then [`RUNS_AGAIN`].
const ENDED_AWAY: &str = "spyc: this tab's program ended while spyc was away. ";
const NOT_KEPT: &str = "Its output and exit status weren't kept.\n";
/// [`NOT_KEPT`], where the jar's record says how it ended.
const NOT_SHOWN: &str = "Its output wasn't kept.\n";
/// What a tab says whose save has its program ended, here or on another host.
pub(in crate::app) const HAD_ENDED: &str = "spyc: this tab's program had ended. Its output and \
                                            exit status weren't\nkept.\n";
const RESTARTED_SINCE: &str = "The machine has restarted since, so it may not have finished.\n";
pub(in crate::app) const RUNS_AGAIN: &str =
    "\n^a R runs it again; :start-held runs all such tabs of this project.\n";

impl App {
    /// How `tab` comes back, `plan` its agent's, from what `from` says.
    pub(super) fn comes_back(
        &self,
        tab: &SavedTab,
        plan: &RestorePlan,
        from: BackFrom<'_>,
    ) -> ComesBack {
        let restores = from.copy().is_none() && tab.copy_of.is_none();
        if let ResumeAction::Refuse { reason } = &plan.resume {
            return if restores && self.in_its_jar(tab) {
                ComesBack::FromItsJar
            } else {
                ComesBack::Unopened(reason.clone())
            };
        }
        if !restores {
            ComesBack::ByItsPlan
        } else if !crate::agent::resume::sends_its_prompt_again(tab, plan) {
            self.comes_back_unprompted(tab, from)
        } else if self.in_its_jar(tab) || self.ran_on_without_its_jar(tab) {
            ComesBack::FromItsJar
        } else if Earlier::of_saved(tab).shown_ended().is_ok() {
            ComesBack::Unstarted
        } else {
            // Its start refuses too, while the program may still run, and
            // keeps what the record knows of it, so `^a R` does as well.
            ComesBack::ByItsPlan
        }
    }

    /// [`Self::comes_back`], for a `tab` whose start sends no prompt again.
    fn comes_back_unprompted(&self, tab: &SavedTab, from: BackFrom<'_>) -> ComesBack {
        // SPYC-TRAP(handover-starts-no-ended-tab): a program that runs is only
        // ever taken back, since it may end before its jar is asked.
        if from.brings_back_ended(tab) {
            ComesBack::Ended
        } else if matches!(from, BackFrom::Handover)
            && had_a_program(tab)
            && (self.in_its_jar(tab) || self.ran_on_without_its_jar(tab))
        {
            ComesBack::FromItsJar
        } else if from.leaves_ended(tab) {
            self.left_if_ended(tab)
        } else {
            ComesBack::ByItsPlan
        }
    }

    /// How `tab` comes back, which isn't started again: taken back while its
    /// jar is there, else ended once its program has. Its jar is looked for before
    /// its program, which may end between the two.
    fn left_if_ended(&self, tab: &SavedTab) -> ComesBack {
        if self.in_its_jar(tab) {
            ComesBack::FromItsJar
        } else if has_ended(tab) {
            ComesBack::Ended
        } else {
            // Its program outlived its jar, and may end before a start looks for it:
            // that starts nothing either (`BackFrom::starts_nothing`). Where nothing
            // names the program, its start refuses.
            ComesBack::ByItsPlan
        }
    }

    /// Whether `plans` leave every one of `tabs` unopened, and why the first.
    pub(super) fn all_unopened(
        &self,
        tabs: &[SavedTab],
        plans: &[RestorePlan],
        from: BackFrom<'_>,
    ) -> Option<String> {
        let mut first = None;
        for (tab, plan) in tabs.iter().zip(plans) {
            let ComesBack::Unopened(reason) = self.comes_back(tab, plan, from) else {
                return None;
            };
            first.get_or_insert(reason);
        }
        first
    }

    /// A tab left unstarted, by a copy (#1848) or for its prompt
    /// ([`Self::comes_back`]): its stand-in says `why` and what `^a R` does, and the tab
    /// ends `not started`. It keeps `command`, `tab`'s saved one or, held by
    /// a copy for its prompt, its fresh start, and its codex home and agent
    /// hint, which a restart starts as they are, and a copy's `host`, so a
    /// save records it held. Its Claude home is set by
    /// [`Self::restore_tab`], as every restored tab's is.
    pub(super) fn open_unstarted_tab(
        &mut self,
        tab: &SavedTab,
        command: &str,
        cwd: &std::path::Path,
        host: Option<&str>,
        why: &str,
    ) -> bool {
        let size = self.stand_in_size();
        let stand_in = crate::pane::jar::ended(why, crate::pane::jar::Lost::Unstarted, size);
        let opened = self.open_on_stand_in(tab, (command, cwd), host, (stand_in, size));
        // SPYC-TRAP(jar-never-twice): the original's program, which only a
        // copy made without a claim names, is what a start here looks for.
        if opened
            && host.is_some()
            && let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && let Some(entry) = tabs.tabs_mut().last_mut()
        {
            entry.pane.host.keep_earlier(Earlier::of_saved(tab));
        }
        opened
    }

    /// A stand-in runs nothing, so no strip shows under it.
    fn stand_in_size(&self) -> (u16, u16) {
        self.tab_start_size(crate::state::sessions::AgentKind::Other, false)
    }

    /// `tab` opened on `stand_in`, of that size, a restart of it running
    /// `command` in `cwd`.
    fn open_on_stand_in(
        &mut self,
        tab: &SavedTab,
        (command, cwd): (&str, &std::path::Path),
        host: Option<&str>,
        (stand_in, size): (crate::pane::jar::Jarred, (u16, u16)),
    ) -> bool {
        let pane = match Pane::standing_in(stand_in, false, size, self.make_pane_wake()) {
            // Known to have run nothing from the start: a save taken before
            // the loop reads its end would say its program may still run.
            Ok(mut pane) => {
                pane.try_harvest_exit_status();
                pane
            }
            Err(e) => {
                self.state
                    .flash_error(format!("couldn't start the tab: {e:#}"));
                return false;
            }
        };
        let mut info = TabInfo::new(command, cwd);
        info.copy_of = host.map(str::to_owned);
        info.built_by_spyc = tab.built_by_spyc;
        info.agent_hint = tab.agent_hint;
        info.codex_home.clone_from(&tab.codex_home);
        let entry = TabEntry::new(pane, info);
        match self.runtime.project_mut().pane_tabs.as_mut() {
            Some(tabs) => tabs.push(entry),
            None => self.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry)),
        }
        true
    }

    /// `tab` on a stand-in that says why it wasn't started. It keeps its
    /// saved command and the conversation its record names, though spyc found
    /// none by that name.
    pub(super) fn open_unstarted_for_its_prompt(
        &mut self,
        tab: &SavedTab,
        plan: &RestorePlan,
        cwd: &std::path::Path,
    ) -> bool {
        let why = if crate::agent::resume::resume_is_unclear(tab) {
            UNREAD
        } else if crate::agent::resume::resumes_its_own(tab, plan) {
            UNPARTED
        } else if crate::agent::resume::prompt_is_unknown(tab) {
            UNTOLD
        } else if crate::agent::behind_a_shell::cant_tell_what_it_starts(&tab.command) {
            crate::pane::jar::remote::PROGRAM_NOT_TOLD
        } else {
            UNSTARTED
        };
        let opened = self.open_unstarted_tab(tab, &tab.command, cwd, None, why);
        if opened && let Some(info) = self.keeps_its_record(tab) {
            info.held_for_its_prompt = true;
        }
        opened
    }

    /// `tab` on a stand-in that says its program had ended, as
    /// [`Self::open_unstarted_for_its_prompt`] opens one: `^a R` starts it
    /// again, an agent in the conversation its record names.
    pub(super) fn open_ended(
        &mut self,
        tab: &SavedTab,
        cwd: &std::path::Path,
        from: BackFrom<'_>,
    ) -> bool {
        let size = self.stand_in_size();
        let (says, has_record) = from.says_it_ended(tab);
        let stand_in = crate::pane::jar::ended_unknown(&says, size);
        let opened = self.open_on_stand_in(tab, (&tab.command, cwd), None, (stand_in, size));
        if opened && let Some(info) = self.keeps_its_record(tab) {
            info.came_back_ended = true;
        }
        if opened
            && has_record
            && let Some(socket) = &tab.jar_socket
        {
            jar::note_was_shown(socket);
        }
        if opened
            && let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && let Some(entry) = tabs.tabs_mut().last_mut()
        {
            entry.pane.host.had_run(tab.jar_process, tab.jar_program);
        }
        opened
    }

    /// The tab just opened for `tab`, given its id and conversation.
    fn keeps_its_record(&mut self, tab: &SavedTab) -> Option<&mut TabInfo> {
        // Its own id, as any restored tab's: a part restore takes the tabs it
        // has out of the session's record by it (`Self::leave_the_rest_of`).
        let id = Some(tab.pane_id.as_str())
            .filter(|id| !id.is_empty() && !self.runtime.pane_id_taken(id));
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let info = &mut tabs?.tabs_mut().last_mut()?.info;
        if let Some(id) = id {
            id.clone_into(&mut info.id);
        }
        info.live_session_id.clone_from(&tab.agent_session_id);
        Some(info)
    }

    /// Take `tab` back from its jar, starting nothing if that has gone.
    pub(super) fn take_back_restored_tab(
        &mut self,
        command: &str,
        cwd: &std::path::Path,
        tab: &SavedTab,
    ) -> bool {
        self.open_restored_pane_tab_as(
            command,
            cwd,
            super::codex_home_of(tab),
            tab,
            crate::pane::tabs::StartEnv::Project,
            true,
        )
    }

    /// Bring back the tab `kept`, unopened in the project in view, whose jar
    /// `socket` is, as the user asked for that jar (`app::orphan_jars`).
    pub(in crate::app) fn restore_kept_tab(
        &mut self,
        kept: DeferredTab,
        socket: std::path::PathBuf,
    ) {
        let tab = SavedTab {
            jar_socket: Some(socket),
            ..kept.tab
        };
        let anchor = self.state.active_project().anchor().to_path_buf();
        let cwd = if tab.cwd.is_dir() { &tab.cwd } else { &anchor };
        let own_home = self.own_claude_home();
        let plan = crate::agent::resume::reconstruct_saved_tab(&tab, cwd, own_home.as_deref());
        let from = BackFrom::Save;
        self.restore_tab(kept.saved_index, &tab, plan, &anchor, from, &mut Vec::new());
    }

    /// How many open tabs a restore left unstarted for their prompts.
    pub(in crate::app) fn unstarted_for_their_prompts(&self) -> usize {
        self.runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|entry| entry.info.held_for_its_prompt)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork as _;
    use std::os::unix::process::CommandExt as _;

    /// A tab handed over whose program outlived its jar and may end at any
    /// moment is only ever taken back: told to end or not, nothing starts in
    /// its place. After a quit its start looks for the program first; after a
    /// crash that start only takes back too, as the program may end before the look.
    #[test]
    fn a_handed_tab_whose_program_may_yet_end_is_only_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        // In a group of its own, as a jar's program is.
        let mut cat = std::process::Command::new("cat")
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .fork_spawn()
            .unwrap();
        let runs = crate::pane::jar::process_of(cat.id()).expect("premise: it runs");
        let app = App::test_app(dir.path().to_path_buf());
        for state in [State::Running, State::ToldToEnd] {
            let mut tab: SavedTab = serde_json::from_value(serde_json::json!({
                "command": "cat", "label": "cat", "cwd": dir.path(), "pane_id": "p",
            }))
            .unwrap();
            tab.jar_socket = Some(dir.path().join("gone.sock"));
            tab.jar_program = Some(runs);
            tab.program_state = state;
            let plan = crate::agent::resume::reconstruct_saved_tab(&tab, dir.path(), None);
            let back = |from| app.comes_back(&tab, &plan, from);
            assert!(
                matches!(back(BackFrom::Handover), ComesBack::FromItsJar),
                "{state:?}"
            );
            assert!(
                matches!(back(BackFrom::Save), ComesBack::ByItsPlan),
                "{state:?}"
            );
            let only_back = BackFrom::Save.starts_nothing(&tab);
            assert_eq!(only_back, state == State::Running, "{state:?}");
        }
        cat.kill().unwrap();
        cat.wait().unwrap();
    }

    /// A tab back ended marks its jar's record as shown only once it shows it: a
    /// handover's says nothing of the record, which a later look keeps for that.
    #[test]
    fn only_a_tab_that_shows_its_jars_record_marks_it_shown() {
        for (from, shows) in [(BackFrom::Save, true), (BackFrom::Handover, false)] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("j.sock");
            let record = spyc_jar::record::path(&socket);
            std::fs::write(&record, "the jar's last words\n").unwrap();
            let mut tab: SavedTab = serde_json::from_value(serde_json::json!({
                "command": "cat", "label": "cat", "cwd": dir.path(), "pane_id": "p",
            }))
            .unwrap();
            tab.jar_socket = Some(socket);
            let (says, has_record) = from.says_it_ended(&tab);
            assert_eq!(says.contains("the jar's last words"), shows, "{says}");
            assert_eq!(has_record, shows, "{says}");
            let mut app = App::test_app(dir.path().to_path_buf());
            assert!(app.open_ended(&tab, dir.path(), from), "{says}");
            let mut mark = record.into_os_string();
            mark.push(".shown");
            assert_eq!(std::path::Path::new(&mark).exists(), shows, "{says}");
        }
    }
}
