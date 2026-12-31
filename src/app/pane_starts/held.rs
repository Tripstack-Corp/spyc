//! A restart of a tab whose jar may still hold its program: what `^a R` and
//! `:hooks on!` ask, or refuse, before the start ends that program there. A jar
//! holds no program once the tab has seen its program exit, though its files
//! and process are there until it has ended (#2177).

use std::path::{Path, PathBuf};

use crate::app::pane_tabs::TabSlot;
use crate::pane::earlier::{Earlier, Forget};
use crate::pane::{Pane, jar};

use super::super::{App, Mode, Prompt, PromptKind};
use super::{ASK_OWNER, LastJar, Record, unended_refusal, unseen_refusal};

/// A restart of a tab whose jar may still hold its program: `^a R` asks before
/// it ends that program, and refuses, naming the other spyc, where another spyc
/// owns the jar. A restart nobody confirmed (`:hooks on!`) never ends a program
/// a detached tab's jar holds.
impl App {
    /// Whether the active project's tab at `idx` has seen its program exit.
    /// Its jar then holds none, whatever `jar::held` says: a jar sends the
    /// exit before it takes its socket and lock file away and ends, so for
    /// that while it reads as one that runs, or that can't be reached
    /// (#2177). A connection lost is no exit.
    fn saw_its_program_exit(&self, idx: usize) -> bool {
        matches!(self.earlier_of(idx), Earlier::Ended)
    }

    /// The jar the active project's tab at `idx` names, when it may still
    /// hold that tab's program: as `jar::held` says, or while the tab's own
    /// connection to it stands, whatever its files say (#1825). `None` once
    /// the tab has seen the program exit.
    pub(in crate::app) fn held_jar_of(
        &self,
        idx: usize,
    ) -> Option<(PathBuf, Option<jar::JarProcess>)> {
        if self.saw_its_program_exit(idx) {
            return None;
        }
        let entry = self.runtime.project().pane_tabs.as_ref()?.tabs().get(idx)?;
        let (socket, process) = last_jar(&entry.pane)?;
        (jar::held(Some(socket), process).is_some() || entry.pane.host.own_link().is_some())
            .then(|| (socket.to_path_buf(), process))
    }

    /// The jar of the active project's tab at `idx` when it has gone and
    /// nothing saw the tab's program end, and what the tab knew of that
    /// program: a start in its place looks first for what the program left
    /// (#1582, #1792).
    pub(in crate::app) fn lost_jar_of(&self, idx: usize) -> Option<(PathBuf, jar::JarFacts)> {
        let entry = self.runtime.project().pane_tabs.as_ref()?.tabs().get(idx)?;
        let facts = entry.pane.host.jar_facts();
        let socket = entry.pane.jar_socket()?;
        let unseen = facts.told_to_end
            || entry.pane.detached()
            || entry.pane.exit_status().is_none_or(|s| {
                [jar::Lost::Held, jar::Lost::Gone, jar::Lost::Unreached]
                    .iter()
                    .any(|l| s.signal() == Some(l.label()))
            });
        (unseen && jar::held(Some(socket), facts.process).is_none())
            .then(|| (socket.to_path_buf(), facts))
    }

    /// The connection of the active project's tab whose program runs in the
    /// jar at `socket`, for the restart that replaces that tab to end the
    /// program over.
    pub(super) fn own_link_to(&self, socket: &Path) -> Option<jar::OwnLink> {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()?
            .tabs()
            .iter()
            .filter(|entry| entry.pane.jar_socket() == Some(socket))
            .find_map(|entry| entry.pane.host.own_link())
    }

    /// The program the active project's tab at `idx` had, as a start in its
    /// place looks for it (`crate::pane::earlier`).
    pub(in crate::app) fn earlier_of(&self, idx: usize) -> Earlier {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs().get(idx))
            .map_or(Earlier::None, |entry| entry.pane.earlier())
    }

    /// The program a start in `slot` looks for first: the replaced tab's, or
    /// the one a restored tab's save names.
    pub(in crate::app) fn earlier_in(&self, slot: TabSlot, record: Record) -> Earlier {
        match slot {
            TabSlot::Replace(idx) => self.earlier_of(idx),
            TabSlot::Append => (record.restoring()).map_or(Earlier::None, Earlier::of_saved),
        }
    }

    /// A start of the tab `tab` in `slot`, and the ids of the tab it
    /// replaces there, or that a restored one had before, which its mark says
    /// (#2541).
    pub(in crate::app) fn forget_in(&self, slot: TabSlot, tab: &str) -> (Forget, Vec<String>) {
        let forget = Forget::default();
        forget.of_tab(tab);
        let replaced = match slot {
            TabSlot::Replace(idx) => {
                forget.restarts();
                self.ids_of(idx)
            }
            TabSlot::Append => self.replaced_before(tab),
        };
        forget.replacing(replaced.iter().cloned());
        (forget, replaced)
    }

    /// The ids a session on disk may name the active project's tab at `idx`
    /// by: its own, and those it had before its restarts (#2541).
    fn ids_of(&self, idx: usize) -> Vec<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        tabs.and_then(|tabs| tabs.tabs().get(idx))
            .map_or_else(Vec::new, |entry| {
                let mut ids = entry.pane.host.forget.replaced();
                jar::start_mark::also(&mut ids, self.replaced_before(&entry.info.id));
                jar::start_mark::also(&mut ids, [entry.info.id.clone()]);
                ids
            })
    }

    /// The ids the tab `tab` had before, as its last start's mark says.
    fn replaced_before(&self, tab: &str) -> Vec<String> {
        jar::start_mark::replaced_before(self.runtime.jar_place.as_ref(), tab)
    }

    /// What the active project's tab whose jar is at `socket` knows of it.
    pub(super) fn facts_of(&self, socket: &Path) -> Option<jar::JarFacts> {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()?
            .tabs()
            .iter()
            .find(|entry| last_jar(&entry.pane).is_some_and(|(at, _)| at == socket))
            .map(|entry| entry.pane.host.jar_facts())
    }

    /// `^a R` on the active tab whose jar may still hold its program, with
    /// no program running here: refused where another spyc owns the jar,
    /// else asked. Whether it was either; a live tab is left to the usual
    /// confirm, and one that saw its program exit starts again.
    pub(in crate::app) fn asked_to_restart_beside_its_jar(&mut self) -> bool {
        // SPYC-TRAP(remote-never-local): what this machine shows of a jar says
        // nothing of one on another host.
        if let Some(asked) = self.asked_to_restart_far() {
            return asked;
        }
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return false;
        };
        self.let_a_going_jar_go(tabs.active_index());
        if let Some(why) = self.left_by_a_lost_jar(tabs.active_index()) {
            self.state.flash_error(why);
            return true;
        }
        let pane = tabs.active();
        let live = !pane.is_closed() && pane.exit_status().is_none() && !pane.detached();
        let ended = self.saw_its_program_exit(tabs.active_index());
        let process = pane.host.jar_facts().process;
        let told = pane.host.jar_facts().told_to_end;
        if live || ended || jar::held(pane.jar_socket(), process).is_none() {
            return false;
        }
        let socket = pane.jar_socket().map(Path::to_path_buf);
        if let Some(why) = socket
            .as_deref()
            .and_then(|s| self.restart_refused(s, process, told))
        {
            self.state.flash_error(why);
            return true;
        }
        if pane.host.jar_facts().unreached {
            // Its jar answers again; the restore's take-back is tried again,
            // its program untouched.
            let tab = tabs.active_info().id.clone();
            self.retake_tab(self.state.active, &tab);
            return true;
        }
        if !matches!(self.state.mode, Mode::Normal) {
            self.state.flash_info(format!(
                "restart: its {}; ^a R again once nothing else is asked",
                held_program(told)
            ));
            return true;
        }
        let label = self.active_tab_label();
        self.ask_of_active_tab(Prompt::simple(
            PromptKind::RestartPane,
            format!(
                "restart '{label}'? Its {}: y ends it there, then starts it again [y/N] ",
                held_program(told)
            ),
        ));
        true
    }

    /// Where nothing of the active project's tab at `idx` runs here and its
    /// jar is on its way out, let it go first, within [`ASK_OWNER`]: a restart
    /// then says what the jar left, not that it can't be reached.
    fn let_a_going_jar_go(&self, idx: usize) {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(pane) = tabs.and_then(|t| t.tabs().get(idx)).map(|e| &e.pane) else {
            return;
        };
        let away = pane.is_closed() || pane.exit_status().is_some() || pane.detached();
        if let Some(socket) = pane.jar_socket().filter(|_| away) {
            jar::wait_to_go(socket, pane.host.jar_facts().process, ASK_OWNER);
        }
    }

    /// Why a restart of the active project's tab at `idx` must start nothing
    /// (#1582): its jar was lost, and its program, which ignored the hangup,
    /// or a process of the program's session or group, still runs. A restart
    /// refuses, naming them, rather than end them: with its jar gone spyc no
    /// longer holds them, and a process that chose to outlive the hangup may
    /// be work the user wants kept; the user ends it, or keeps it and closes
    /// the tab. The program's pid, once a later process's, is never named,
    /// nor is anything once the program has gone (`proc_group::Left::tied`,
    /// #2048): a later group of the same boot that reused its pid is counted,
    /// so a restart then refuses with nothing of the program left, naming no
    /// pid.
    fn left_by_a_lost_jar(&self, idx: usize) -> Option<String> {
        let entry = self.runtime.project().pane_tabs.as_ref()?.tabs().get(idx)?;
        let facts = entry.pane.host.jar_facts();
        let label = entry
            .pane
            .exit_status()
            .and_then(portable_pty::ExitStatus::signal);
        let unreached = label == Some(jar::Lost::Unreached.label());
        let away = entry.pane.detached() || unreached || label == Some(jar::Lost::Gone.label());
        let socket = entry.pane.jar_socket();
        if !away || jar::held(socket, facts.process).is_some() {
            return None;
        }
        let jar = match LastJar::at(socket, facts.process) {
            // A take-back that found no jar keeps no record of it, and its
            // label says what it found.
            LastJar::Unnamed if unreached => LastJar::Unreached(None),
            jar => jar,
        };
        // A tab restored beside a program only its save names gives that one's
        // pid here, where its start has just been read, and never on its
        // screen, written once (#2071).
        if let (None, Some(program)) = (facts.looks_for(), facts.unended()) {
            return Some(unended_refusal(program, facts.told_to_end, jar));
        }
        unseen_refusal(facts.looks_for(), facts.told_to_end, jar)
    }

    /// Why `^a R` can't end the program the jar at `socket` holds, if it
    /// can't: nothing can tell whether the jar runs, this spyc has no token
    /// for it, or another spyc owns it, as the jar says within [`ASK_OWNER`].
    /// A jar that doesn't answer in time is asked again by the restart's
    /// worker, which refuses the same way. With `told`, a kill went to the
    /// program, and nothing here says it runs on (#1792).
    fn restart_refused(
        &self,
        socket: &Path,
        process: Option<jar::JarProcess>,
        told: bool,
    ) -> Option<String> {
        if let Some(jar) = jar::unreached(socket, process) {
            return Some(format!(
                "restart: nothing was started; this tab's jar still runs (pid {}) but can't be \
                 reached at {}. ^a R tries again once it can be reached",
                jar.pid,
                socket.display()
            ));
        }
        if jar::place::socket_state(socket) == jar::place::SocketState::Unknown {
            return Some(format!(
                "restart: nothing was started; spyc can't tell whether this tab's jar at {} still runs",
                socket.display()
            ));
        }
        if !jar::token_known(self.runtime.jar_place.as_ref(), socket) {
            return Some(
                "restart: nothing was started; this spyc has no token for this tab's jar, so \
                 can't end its program there"
                    .into(),
            );
        }
        let jar::OtherSpyc(owner) = jar::owned_elsewhere_now(socket, ASK_OWNER)?;
        let pid = owner.map_or_else(String::new, |p| format!(" (pid {p})"));
        let runs = if told {
            ""
        } else {
            ", where its program runs on"
        };
        Some(format!(
            "restart: nothing was started; another spyc{pid} owns this tab's jar{runs}"
        ))
    }

    /// Whether the program of the active project's tab at `idx`, of which
    /// nothing runs here, may still run: its jar may hold it, or was lost with
    /// the program left. `^a R` asks about such a tab, or refuses it. A jar on
    /// its way out counts, since this waits for none.
    pub(in crate::app) fn may_run_without_spyc(&self, idx: usize) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(pane) = tabs.and_then(|t| t.tabs().get(idx)).map(|e| &e.pane) else {
            return false;
        };
        self.left_by_a_lost_jar(idx).is_some()
            || (pane.detached() || pane.is_closed())
                && !self.saw_its_program_exit(idx)
                && jar::held(pane.jar_socket(), pane.host.jar_facts().process).is_some()
    }

    /// Whether a restart of the tab at `idx` is refused, saying why, as spyc
    /// can't keep what the start in its place needs: the program that its jar
    /// holds, here or on its host, would end for nothing. The start's worker asks
    /// again before it ends one here, but a tab handed to a start is no longer
    /// as it was.
    pub(in crate::app) fn has_no_room_to_restart(&mut self, idx: usize) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(entry) = tabs.and_then(|tabs| tabs.tabs().get(idx)) else {
            return false;
        };
        let pane = &entry.pane;
        let (runs, room) = if let Some(far) = &entry.info.far {
            if pane.host.saw_program_end() || !far.jar().may_run() {
                return false;
            }
            let room = jar::remote::mark::takes_a_far_start(far.place.as_ref());
            (pane.jarred(), room)
        } else {
            if self.held_jar_of(idx).is_none() {
                return false;
            }
            let told = pane.host.jar_facts().told_to_end;
            (!told, jar::takes_a_start(self.runtime.jar_place.as_ref()))
        };
        let Err(e) = room else {
            return false;
        };
        let what = if runs {
            "the program runs on"
        } else {
            "nothing was ended or started"
        };
        self.state.flash_error(format!("restart: {what}: {e:#}"));
        true
    }

    /// Whether a restart nobody confirmed leaves the tab at `idx` alone: its
    /// jar may still hold its program, and nothing of it runs here.
    pub(in crate::app) fn refuses_restart_beside_its_jar(&mut self, idx: usize) -> bool {
        self.let_a_going_jar_go(idx);
        if let Some(why) = self.left_by_a_lost_jar(idx) {
            self.state.flash_error(why);
            return true;
        }
        let Some(entry) = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs().get(idx))
        else {
            return false;
        };
        let away = entry.pane.detached() || entry.pane.is_closed();
        if !away
            || self.saw_its_program_exit(idx)
            || jar::held(entry.pane.jar_socket(), entry.pane.host.jar_facts().process).is_none()
        {
            return false;
        }
        let held = if entry.pane.host.jar_facts().told_to_end {
            held_program(true)
        } else {
            "program still runs in its jar without this spyc"
        };
        self.state.flash_info(format!(
            "restart: this tab's {held}; ^a R ends it there first"
        ));
        true
    }
}

/// A restart of a tab whose start is under way, the program before it ended or
/// none: a restore that waits for its last jar to go (#2680), or an earlier `^a R`
/// (#2639). The start in flight knows that end, so it is left to go on: one in
/// its place would know only that a start was in flight, and refuse for good.
impl App {
    /// Whether the active project's tab at `idx` is one.
    fn follows_an_end(&self, idx: usize) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        (tabs.and_then(|tabs| tabs.tabs().get(idx)))
            .is_some_and(|e| e.pane.starting() && e.pane.host.forget.replaces_an_end())
    }

    /// `^a R` on the tab at `idx` when it is one: said, and kept for a start
    /// that ends having begun nothing ([`Self::restart_as_asked`]). Whether it
    /// was.
    pub(in crate::app) fn leaves_a_restart_to_its_start(&mut self, idx: usize) -> bool {
        if !self.follows_an_end(idx) {
            return false;
        }
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(entry) = tabs.and_then(|tabs| tabs.tabs().get(idx)) else {
            return false;
        };
        let start = &entry.pane.host.forget;
        start.ask_restart();
        // A start that hangs is never replaced, so each says what ends it.
        let said = if start.follows_nothing() {
            "this tab is starting already; ^a x closes it"
        } else if start.follows_what_was_left() {
            "this tab's program has ended, but what it left still runs; ^a R starts the tab once \
             that has gone, ^a x closes it"
        } else if start.is_a_restores() {
            "this tab's program has ended; the tab starts again once its last jar has gone, ^a x \
             closes it"
        } else {
            "this tab's program has ended; the tab starts again by itself, ^a x closes it"
        };
        self.state.flash_info(format!("restart: {said}"));
        true
    }

    /// `:hooks on!` on the tab at `idx` when it is one: it runs nothing to
    /// restart. Whether it was.
    pub(in crate::app) fn leaves_the_hooks_to_its_start(&mut self, idx: usize) -> bool {
        if !self.follows_an_end(idx) {
            return false;
        }
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let start = (tabs.and_then(|tabs| tabs.tabs().get(idx))).map(|e| &e.pane.host.forget);
        let begun = start.is_some_and(|start| start.still_goes_by().is_none());
        // One already begun may have read its settings before the hooks.
        self.state.flash_info(if begun {
            "restart: this tab is starting again already; it picks the hooks up on its next turn"
        } else if start.is_some_and(Forget::follows_nothing) {
            "restart: this tab is starting already; it reads the hooks as it does"
        } else {
            "restart: this tab's program has ended; it reads the hooks when it starts again"
        });
        true
    }

    /// Make the restart `^a R` asked of the active project's tab `tab` while a
    /// start was in flight, which has landed with nothing begun: once the tab
    /// shows that its program has ended.
    pub(super) fn restart_as_asked(&mut self, tab: &str) {
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let ended = tabs.and_then(|tabs| {
            let idx = tabs.tabs().iter().position(|e| e.info.id == tab)?;
            let pane = &mut tabs.tabs_mut()[idx].pane;
            pane.try_harvest_exit_status();
            let over = pane.exit_status().is_some() && pane.earlier().shown_ended().is_ok();
            over.then_some(idx)
        });
        if let Some(idx) = ended {
            self.restart_tab_now(idx);
        }
    }
}

impl App {
    /// Whether the jar at `held`, holding `record`'s tab, is ended before the
    /// tab's start: one a restart replaces, or a restored tab's whose start
    /// failed and told it to end (#2050). A tab a restore only takes back
    /// (`Record::TakingBack`) starts nothing, so its program is taken back though
    /// it was told to end.
    pub(super) fn ends_its_jar_first(&self, record: Record, held: Option<&Path>) -> bool {
        let place = self.runtime.jar_place.as_ref();
        matches!(record, Record::Replacing(..))
            || matches!(record, Record::Restoring(_))
                && held.is_some_and(|s| jar::start_mark::told_to_end(place, s))
    }

    /// Whether `pane` was left detached at the jar at `socket`, the one its
    /// record names, for want of a token here. At any other jar, one started
    /// since, the record says nothing of the program.
    pub(super) fn tokenless_at_its_own(&self, pane: Option<&Pane>, socket: Option<&Path>) -> bool {
        pane.filter(|pane| pane.detached())
            .and_then(Pane::jar_socket)
            .filter(|at| Some(*at) == socket)
            .is_some_and(|s| !jar::token_known(self.runtime.jar_place.as_ref(), s))
    }
}

/// The jar `pane`'s tab names: its own, or the one its last start left as it
/// failed, told to end and perhaps not gone yet, with its program (#2788).
fn last_jar(pane: &Pane) -> Option<(&Path, Option<jar::JarProcess>)> {
    let own = pane.jar_socket();
    own.map(|at| (at, pane.host.jar_facts().process))
        .or_else(|| pane.host.forget.left_jar())
}

/// `pane`, a tab left detached with no program named, in place of
/// `stand_in`: what its start started, nothing named. Its own jar, out of
/// reach (#2553) or `tokenless`, ran what its save names, `kept`.
pub(super) fn left_detached(
    mut pane: Pane,
    stand_in: &Pane,
    kept: Earlier,
    tokenless: bool,
) -> Pane {
    pane.host.forget = stand_in.host.forget.clone();
    pane.host
        .set_told_to_end(stand_in.host.jar_facts().told_to_end);
    if (pane.host.jar_facts().unreached || tokenless) && matches!(kept, Earlier::Ran { .. }) {
        pane.host.keep_earlier(kept);
    }
    pane
}

/// The jar `look` finds holding `record`'s tab, and whether it is the one its
/// save names ([`held_by_its_saves_jar`]). Two looks at a jar that ends as they
/// are taken: one the save names that ran before the first and has gone by the
/// second is the one the first found, never a stranger's, so it looks again.
pub(super) fn looked<'a>(
    record: Record,
    own: &Path,
    look: impl Fn() -> Option<&'a Path>,
) -> (Option<&'a Path>, bool) {
    let its_saves = || held_by_its_saves_jar(record, own);
    let ran = its_saves();
    let held = look();
    #[cfg(test)]
    if let Some(run) = BETWEEN_LOOKS.take() {
        run();
    }
    let still = its_saves();
    if ran && !still {
        return (look(), its_saves());
    }
    (held, still)
}

#[cfg(test)]
thread_local! {
    /// What a test runs once between the two looks of [`looked`].
    pub(in crate::app) static BETWEEN_LOOKS: std::cell::RefCell<Option<super::super::pane_tabs::Between>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether the jar found holding `record`'s tab, to restore, is the very
/// process its save names, and no start of the tab's own jar, at `own`, came
/// after that save: a jar runs one program in its life, so what the save names
/// is all it ran (#2553).
fn held_by_its_saves_jar(record: Record, own: &Path) -> bool {
    record.restoring().is_some_and(|saved| {
        let since = saved.jar_socket.as_deref() != Some(own) && jar::caught_starting(saved, own);
        let its_own = |jar| jar::runs(jar) || ending_at(record.socket(), jar);
        !since && saved.jar_process.is_some_and(its_own)
    })
}

/// Whether `jar` is ending and hasn't let go of its lock at `socket` yet: macOS
/// finds no such process for about a millisecond before its lock is free.
fn ending_at(socket: Option<&Path>, jar: jar::JarProcess) -> bool {
    use crate::proc_group::{Start, start_of};
    use spyc_jar::lock::{Holder, holder};
    start_of(jar.pid) == Start::Gone
        && socket.is_some_and(|socket| holder(socket) == Holder::Held(jar.pid))
}

/// What a restart says of the program a tab's jar may still hold: once a
/// kill went to it, never that it still runs (#1792).
const fn held_program(told: bool) -> &'static str {
    if told {
        "program was told to end in its jar, and its end wasn't seen"
    } else {
        "program still runs in its jar"
    }
}
