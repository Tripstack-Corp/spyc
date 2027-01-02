//! Jars no spyc owns, offered back at a spyc's start. Once startup has settled
//! (no `-r` picker, nor its question whether to take a session over, #2215) and
//! every restored tab, capture and task has taken its jar back, a worker looks,
//! once, for live jars with no owner whose token this spyc keeps
//! (`jar::orphans`): what a crash left that no `spyc -r` took back.
//! A look that lands while a jar of this spyc's is starting is made again
//! once none is (#2236): the look may have read that jar before its start
//! took it.
//! spyc names them in a pop-up (`PromptKind::OrphanJars`) and offers to
//! restore them, each pane as a tab in the project it was in and each task or
//! capture as a background task, or to discard them (`d`), ending their
//! programs, which it asks about again (`PromptKind::OrphanJarsDiscard`): only
//! `Y`, shift-y, there ends them. Not now leaves them running, for `spyc
//! --jars` to list. A jar whose program has ended is named as ended
//! (#2131): restored, its tab takes the jar back as any other, so it shows
//! the program's last screen and its exit, which the tab's link collects as
//! a live tab's, and the jar ends; the question whether to end them counts
//! only programs still running, and with none running asks whether to
//! discard their jars. A jar a running spyc's saved session lists is that
//! spyc's (#1793) unless that spyc, asked, answers that it doesn't hold it
//! (#2037), as when the spyc that took it from that session has ended:
//! kept, it is named as held by that spyc and is neither restored nor
//! discarded here; given up, it is offered as any other. A spyc that answers
//! nothing, stopped past its lease, keeps it. One in a session saved on another
//! machine is left to that machine, and named by it (#2497).
//!
//! `Y` asks again before it ends anything (#2380). A `spyc -r` pick acts on
//! what its session's jars said when its picker opened, so it may keep a jar
//! that didn't answer then and that this spyc's look found with no owner
//! since, and its save lists that jar. The discard reads the saved sessions
//! again and asks each running spyc whose session lists the jar, as the look
//! does: a jar one of them holds, by its answer or its silence, is left
//! running, and the discard says which spyc holds it, naming the jar as the
//! offer did. The jars are asked side by side. A `Y` while the picker is
//! still open, before its pick, ends the jar: no spyc holds it then, as a
//! listing is not a claim. The pick then finds it gone
//! (`session_restore/flash.rs`) and says its program ended, not by that spyc,
//! never that it kept the jar.
//!
//! The look removes, first, the SSH-agent links of tabs whose jars are gone
//! (`pane::ssh_agent`), as a crash or a quit leaves them.
//!
//! A jar a restore here left alone because it didn't answer, which the
//! restore said it kept saved for a later restore of its session, is that
//! later restore's (#2239): `spyc -r` (a pick, or `t`'s take-over of a
//! session saved elsewhere) and a session jar's own restore keep it so. This
//! spyc holds it, as it holds a tab's jar: its look never offers it, to
//! restore or to discard, even once it answers again, and it answers
//! another spyc's look that it holds it. The restore keeps the jar's tab
//! saved, unopened, as it keeps a tab it can't open, and a task, or a closed
//! project with such a tab, saved too (#2339), and saves the session
//! at once, before it says it kept the jar (#2340), so this spyc's saves
//! list the jar: the look of a spyc started while this one runs finds it
//! listed by a running spyc's session, asks, and leaves it to this spyc
//! (#2326), and a handover (`^d`, `:upgrade`) gives it with the session to
//! the spyc that takes it, whose restore takes the jar back with the tab
//! (#2325). No saved field is new. The jar runs on, `spyc --jars` lists it,
//! and a later `spyc -r` of its session takes it back.
//!
//! The jars of a session this spyc took over (`t`, #1848) are its own from
//! the save that names it in the session's record until the restore has them
//! as tabs (#2238), and stay so when the take-over is dropped while it checks
//! them (#2228), as the drop says `spyc -r` restores that session once this
//! spyc has quit: it never offers them, and answers another spyc's look that
//! it holds them. A spyc refused such a session, another having taken it,
//! doesn't offer its jars either, but doesn't say it holds them: until the
//! winner's save, the record names no spyc to ask. Nor does a copy of a
//! session whose claim another spyc won, or could not be made (#2476):
//! `originals` says how.
//!
//! A jar a handover gives is never offered (#1965): one a session saved as no
//! running spyc's names, handed to the spyc that takes that session
//! (`:detach`, `^d`, `:upgrade`, `:attach`). It says it has no owner for a
//! while, as a handover lets it go before its taker takes it back. The look
//! reads the jars before the sessions: a handover saves the session it gives
//! before it lets any jar go. Then it asks each jar it found again, and one a
//! spyc has taken since, as a taker takes a session's, isn't offered either.
//!
//! The pop-ups come up while the user may be typing into what they take for
//! their session, so typing must not answer them. A pop-up takes only input the
//! reader sent after the frame that first drew it was written
//! (`note_frame_drawn`, against the counts `run` and `proc` keep), and ending
//! programs takes a lowercase `d` followed by a capital `Y`, which no word
//! typed at either case gives.
//!
//! What this spyc has is left out when the offer goes up, not only when the
//! look lands (#2229): a prompt can hold the offer back while a tab takes a
//! jar. And `d` asks each offered jar again, on a worker, before its question
//! goes up (#2149): it counts a program that has ended since as ended, and
//! leaves out a jar a spyc has taken. `r` asks so too, before it takes any back
//! (#2497), and leaves each that the look would leave by now: one another spyc
//! is taking or has saved, which it names, or one a handover gives. Until those
//! answers land the offer stays up and takes only `Esc`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent};

use crate::pane::jar::orphans::{Lister, Orphan};
use crate::state::sessions::{Manifest, SavedTask};

use super::landing::{Landing, spawn_worker};
use super::state::restore::DeferredTab;
use super::{App, Effect, Mode, OrphanDiscard, Prompt, PromptKind, Wake};

mod kept;
mod originals;
mod record;

use originals::{all_with_sessions, named_by_session, of_originals, of_sessions, with_session};
use record::saved_tab;

/// Where this session's look for jars no spyc owns is.
#[derive(Default)]
pub(super) struct OrphanJars {
    /// The look has started; it's made once a session.
    looked: bool,
    /// What it found that this spyc doesn't hold, waiting on the answer.
    found: Vec<Orphan>,
    /// What it found that a running spyc holds, by its answer or its
    /// silence: named, and left to that spyc.
    held: Vec<Orphan>,
    /// How many inputs the reader had sent when the pop-up up now was first
    /// drawn; `None` until it has been.
    pub(super) shown_after: Option<u64>,
    /// The jars a restore here left alone, as they didn't answer, kept saved
    /// for a later restore of their session (#2239).
    kept: Vec<PathBuf>,
    /// The tasks whose jars are `kept`: this spyc's saves name each, as they
    /// name a kept tab, so a handover carries it (#2339).
    kept_tasks: Vec<SavedTask>,
    /// The jars `Y` last asked to end, each with the name the offer gave
    /// it, for what the discard says of one it couldn't end.
    discarding: Vec<(PathBuf, String)>,
    /// The jars of a session this spyc took over and hasn't restored, its
    /// record this spyc's already (#2228, #2238).
    claimed: Vec<PathBuf>,
    /// The jars of a session another spyc took over, this one refused it, or
    /// has a copy of (`originals`): never said to be held here (#2238).
    refused: Vec<PathBuf>,
    /// What was chosen at the offer, whose jars are being asked again before
    /// it is done (#2149, #2497).
    asking: Option<Chosen>,
    /// What the offered jars say, asked again.
    pub(super) asks: Landing<Vec<Orphan>>,
}

/// What the offer was answered with.
#[derive(Clone, Copy)]
enum Chosen {
    Restore,
    Discard,
}

/// Why a jar a discard was asked to end wasn't ended.
pub(super) enum NotEnded {
    /// It is held since the look offered it (#2380): the jar as the offer
    /// named it, by whom, and whether that spyc answered that it does.
    Held {
        name: String,
        by: Lister,
        answered: bool,
    },
    /// The discard failed, said with the jar's name.
    Failed(String),
}

impl App {
    /// Start the look for jars no spyc owns, once startup has settled and no
    /// jar of this spyc's is still being started or taken back. Whether it
    /// started.
    pub(super) fn settle_orphan_jars(&mut self) -> bool {
        if self.runtime.orphan_jars.looked || !self.startup_settled_for_jars() {
            return false;
        }
        self.runtime.orphan_jars.looked = true;
        let place = self.runtime.jar_place.clone();
        let links = self.runtime.ssh.links.clone();
        let mut left = self.jars_left_to_a_restore();
        let programs = self.programs_of_originals();
        let sessions = crate::state::sessions::sessions_dir();
        let results = self
            .runtime
            .orphan_results
            .sender_waking(self.loop_waker(Wake::PaneStart));
        spawn_worker(
            results,
            crate::state::on_this_root(move || {
                if let Some(links) = &links {
                    remove_gone_links(links, place.as_ref());
                }
                let found = crate::pane::jar::orphans::find(place);
                let saved = sessions
                    .as_deref()
                    .map_or_default(crate::state::sessions::load_manifests_in);
                left.extend(of_originals(&saved, &programs));
                let still = crate::pane::jar::orphans::still_ownerless;
                named_by_session(offered(found, &saved, &left, still), &saved)
            }),
            |_| Vec::new(),
        );
        true
    }

    /// Whether startup has settled: no session waits to be restored, or on the
    /// question whether to take it over, no startup command or Lua startup is
    /// pending, and no jar of this spyc's is still being started or taken back.
    fn startup_settled_for_jars(&self) -> bool {
        self.startup_is_done() && !self.jar_start_pending()
    }

    /// Whether the jars of this machine may be asked to take this build: startup
    /// has settled but for tabs on other hosts, whose jars take none from here and
    /// may wait for their host as long as they are open (#2874).
    pub(super) fn settled_for_upgrades(&self) -> bool {
        self.startup_is_done() && !self.any_jar_start_pending(|tab| tab.info.far.is_none())
    }

    const fn startup_is_done(&self) -> bool {
        self.state.pending_sessions.is_none()
            && !self.asking_to_take_over()
            && self.state.startup_commands.is_empty()
            && self.runtime.lua_events.loads_pending == 0
    }

    /// Whether `-r` asks whether to take over a session saved elsewhere: the
    /// jars of that session have no owner until the take-over takes them,
    /// and are not offered meanwhile (#2215).
    const fn asking_to_take_over(&self) -> bool {
        matches!(
            &self.state.mode,
            Mode::Prompting(p) if matches!(p.kind, PromptKind::RestoreElsewhere(..))
        )
    }

    /// Whether a tab, capture or task of this spyc's is still starting or
    /// taking back its jar, which the look would take for an orphan.
    pub(super) fn jar_start_pending(&self) -> bool {
        self.any_jar_start_pending(|_| true)
    }

    /// [`Self::jar_start_pending`], of the tabs that `counts` alone.
    fn any_jar_start_pending(&self, counts: impl Fn(&crate::pane::TabEntry) -> bool) -> bool {
        self.runtime
            .every_tab_set()
            .any(|(_, tabs)| tabs.tabs().iter().any(|e| e.pane.starting() && counts(e)))
            || self
                .runtime
                .pending_capture
                .as_ref()
                .is_some_and(|c| c.jar_start.is_some())
            || self
                .runtime
                .background_tasks
                .tasks
                .iter()
                .any(|t| t.jar_start.is_some())
    }

    /// What the look found, less the jars this spyc holds; offered. Whether
    /// any landed.
    pub(crate) fn apply_orphan_jars(&mut self) -> bool {
        let said = self.apply_orphan_discards() | self.apply_orphans_asked_again();
        let landed = self.runtime.orphan_results.drain();
        if landed.is_empty() {
            return said;
        }
        // A jar this spyc is starting runs with no owner until its start
        // takes it, and the loop doesn't know its socket until the start
        // lands: a look that read it then would offer it (#2236). That look is
        // made again once no start is under way.
        if self.jar_start_pending() {
            self.runtime.orphan_jars.looked = false;
            crate::spyc_debug!(
                "orphan jars: the look is made again: a jar of this spyc's is starting"
            );
            return said;
        }
        let (held, found): (Vec<Orphan>, Vec<Orphan>) = landed
            .into_iter()
            .flatten()
            .partition(|o| o.held_by.is_some());
        self.runtime.orphan_jars.found = found;
        self.runtime.orphan_jars.held = held;
        self.leave_out_jars_not_to_offer();
        let offered = self.runtime.orphan_jars.found.len();
        let named = offered > 0 || !self.runtime.orphan_jars.held.is_empty();
        // The look's end: `tests/handover_faults/detach_window.rs` reads this line.
        crate::spyc_debug!("orphan jars: the look offers {offered}");
        if !self.offer_orphan_jars() {
            self.say_held_jars();
        }
        named || said
    }

    /// Drop from what the look found the jars this spyc holds now and those
    /// left to a restore.
    fn leave_out_jars_not_to_offer(&mut self) {
        let mut not_offered = self.held_jar_sockets();
        not_offered.extend(self.jars_left_to_a_restore());
        let offer = |o: &Orphan| !not_offered.iter().any(|s| same_jar(s, &o.socket));
        self.runtime.orphan_jars.found.retain(offer);
        self.runtime.orphan_jars.held.retain(offer);
    }

    /// Name the jars a running spyc holds, when there is no offer to name
    /// them in: each is that spyc's, left to it.
    fn say_held_jars(&mut self) {
        let held = std::mem::take(&mut self.runtime.orphan_jars.held);
        if !held.is_empty() {
            self.state
                .flash_info(format!("jars: {}", left_to_holders(held)));
        }
    }

    /// A save of this spyc's session listed the tabs and tasks in `manifest`:
    /// the marks of their starts go (#1793), and with them the ids those tabs
    /// had before (#2541), but where another session's file names a tab so
    /// (#2540).
    pub(super) fn listed_in_a_save(&self, manifest: &crate::state::sessions::Manifest) {
        let place = self.runtime.jar_place.as_ref();
        let others = crate::pane::jar::start_mark::listed_in_a_save(place, manifest);
        let saved: std::collections::HashSet<&str> = (manifest.projects.iter())
            .flat_map(|p| p.tabs.iter().map(|t| t.pane_id.as_str()))
            .collect();
        for (_, tabs) in self.runtime.every_tab_set() {
            for entry in tabs.tabs() {
                let forget = &entry.pane.host.forget;
                let named = |o: &crate::state::sessions::OtherSaves| o.name(&forget.replaced());
                if saved.contains(entry.info.id.as_str()) && !others.as_ref().is_none_or(named) {
                    forget.listed();
                }
            }
        }
    }

    /// Ask what to do with the jars found, when nothing else is being asked,
    /// less any this spyc has taken since the look (#2229). Whether it asked.
    pub(super) fn offer_orphan_jars(&mut self) -> bool {
        if self.runtime.orphan_jars.found.is_empty() || !matches!(self.state.mode, Mode::Normal) {
            return false;
        }
        self.leave_out_jars_not_to_offer();
        let OrphanJars { found, held, .. } = &self.runtime.orphan_jars;
        if found.is_empty() {
            return false;
        }
        let text = offer_text(found, held);
        self.ask_about_orphans(PromptKind::OrphanJars, text);
        true
    }

    /// Put up one of the two pop-ups, to be answered once it has been drawn.
    fn ask_about_orphans(&mut self, kind: PromptKind, text: String) {
        self.runtime.orphan_jars.shown_after = None;
        self.state.mode = Mode::Prompting(Prompt::simple(kind, text));
    }

    /// Whether the input the loop is taking was sent after the pop-up up
    /// now was first drawn.
    fn typed_after_the_ask(&self) -> bool {
        self.runtime
            .orphan_jars
            .shown_after
            .is_some_and(|sent| self.runtime.inputs_handled > sent)
    }

    /// The answer: `r` restores them and `d` (lowercase: caps lock gives `D`)
    /// asks whether to end their programs, each once every jar has been asked
    /// again ([`Self::apply_orphans_asked_again`]), `Esc` leaves them as they are,
    /// and any other key asks again. A key typed before the pop-up appeared
    /// answers nothing, nor does one but `Esc` while the jars are asked.
    pub(in crate::app) fn handle_orphan_jars_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if !self.typed_after_the_ask() {
            // `Spyc::answer` in tests/jar_adopt.rs counts this exact line.
            crate::spyc_debug!("orphan jars: key dropped: read before the pop-up was drawn");
            return Vec::new();
        }
        if self.runtime.orphan_jars.asking.is_some() && key.code != KeyCode::Esc {
            return Vec::new();
        }
        match key.code {
            KeyCode::Char('r' | 'R') => {
                self.runtime.orphan_jars.asking = Some(Chosen::Restore);
                return vec![Effect::AskOrphanJarsAgain];
            }
            KeyCode::Char('d') => {
                self.runtime.orphan_jars.asking = Some(Chosen::Discard);
                return vec![Effect::AskOrphanJarsAgain];
            }
            KeyCode::Esc => {
                self.state.mode = Mode::Normal;
                self.runtime.orphan_jars.asking = None;
                let left = if self.runtime.orphan_jars.found.iter().any(|o| o.ended) {
                    "jars: left as they are (spyc --jars lists them)"
                } else {
                    "jars: left running (spyc --jars lists them)"
                };
                self.runtime.orphan_jars.found.clear();
                self.runtime.orphan_jars.held.clear();
                self.state.flash_info(left);
            }
            _ => {}
        }
        Vec::new()
    }

    /// Ask each offered jar again, on a worker, as the executor runs it: what
    /// `d`'s question counts (#2149), and what `r` takes back (#2497), for
    /// which the marks and the saved sessions are read again too: `Y` reads
    /// them for `d`, just before it ends a jar.
    pub(super) fn ask_orphans_again(&self) {
        let found = self.runtime.orphan_jars.found.clone();
        let restores = matches!(self.runtime.orphan_jars.asking, Some(Chosen::Restore));
        let place = self.runtime.jar_place.clone();
        let as_offered = found.clone();
        let results = self
            .runtime
            .orphan_jars
            .asks
            .sender_waking(self.loop_waker(Wake::PaneStart));
        spawn_worker(
            results,
            crate::state::on_this_root(move || {
                use crate::pane::jar::orphans::{asked_again, held_since};
                let found: Vec<Orphan> = found.into_iter().filter_map(asked_again).collect();
                if !restores {
                    return found;
                }
                let found = held_since(place.as_ref(), found);
                let saved = crate::state::sessions::load_manifests();
                // Asked for its owner above: one that is only silent stays.
                offered(found, &saved, &[], |_| true)
            }),
            |_| as_offered,
        );
    }

    /// The offered jars, asked again since `r` or `d`: those no spyc has
    /// taken, this one included, are taken back, or the question goes up over
    /// what they say now. With none left the offer closes, saying so. An `Esc`
    /// meanwhile left them as they are. Whether the frame changed.
    fn apply_orphans_asked_again(&mut self) -> bool {
        let Some(found) = self.runtime.orphan_jars.asks.latest() else {
            return false;
        };
        let offered = matches!(
            &self.state.mode,
            Mode::Prompting(p) if matches!(p.kind, PromptKind::OrphanJars)
        );
        let Some(chosen) = self.runtime.orphan_jars.asking.take().filter(|_| offered) else {
            return false;
        };
        let (since, found): (Vec<Orphan>, Vec<Orphan>) =
            found.into_iter().partition(|o| o.held_by.is_some());
        self.runtime.orphan_jars.found = found;
        self.leave_out_jars_not_to_offer();
        let found = std::mem::take(&mut self.runtime.orphan_jars.found);
        let restores = matches!(chosen, Chosen::Restore);
        if restores || found.is_empty() {
            self.state.mode = Mode::Normal;
            self.runtime.orphan_jars.held.clear();
        }
        if found.is_empty() {
            let what = if restores { "take back" } else { "discard" };
            let why = if since.is_empty() {
                "a spyc has taken each since".to_string()
            } else {
                left_to_holders(since)
            };
            self.state
                .flash_info(format!("jars: none left to {what}: {why}"));
            return true;
        }
        if restores {
            let mut said = format!(
                "jars: taking back {} no spyc owned{}",
                found.len(),
                of_sessions(&found, ", of")
            );
            if !since.is_empty() {
                said = format!("{said}; {}", left_to_holders(since));
            }
            self.restore_orphans(found);
            self.state.flash_info(said);
            return true;
        }
        self.runtime.orphan_jars.found = found;
        let (asks, text) = discard_text(&self.runtime.orphan_jars.found);
        self.ask_about_orphans(PromptKind::OrphanJarsDiscard { asks }, text);
        true
    }

    /// The answer to whether to end them: `Y`, shift-y, ends their programs,
    /// and any other key goes back to the offer. A key typed before it appeared
    /// answers nothing.
    pub(in crate::app) fn handle_orphan_jars_discard_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if !self.typed_after_the_ask() {
            // `Spyc::answer` in tests/jar_adopt.rs counts this exact line.
            crate::spyc_debug!("orphan jars: key dropped: read before the pop-up was drawn");
            return Vec::new();
        }
        if key.code != KeyCode::Char('Y') {
            self.state.mode = Mode::Normal;
            self.offer_orphan_jars();
            return Vec::new();
        }
        self.state.mode = Mode::Normal;
        let found = std::mem::take(&mut self.runtime.orphan_jars.found);
        self.runtime.orphan_jars.held.clear();
        self.state.flash_info(discard_flash(&found));
        self.runtime.orphan_jars.discarding = (found.iter())
            .map(|o| (o.socket.clone(), named(o)))
            .collect();
        // Ending them is the executor's.
        vec![Effect::DiscardOrphanJars {
            sockets: found.into_iter().map(|o| o.socket).collect(),
        }]
    }

    /// End the jars no spyc owns at `sockets`, and their programs, on a
    /// worker, as the executor runs it; each that couldn't be ended is said
    /// when the worker lands, never dropped, by the name the offer gave it.
    /// Each is asked again first, and one a spyc holds since the look offered
    /// it is left to that spyc, and said (#2380). The jars are asked and ended
    /// side by side, so a silent holder's wait is paid once, not once a jar.
    pub(super) fn discard_orphans(&self, sockets: Vec<PathBuf>) {
        let place = self.runtime.jar_place.clone();
        let offered = &self.runtime.orphan_jars.discarding;
        let jars: Vec<(PathBuf, String)> = sockets
            .into_iter()
            .map(|socket| {
                let name = (offered.iter())
                    .find(|(s, _)| *s == socket)
                    .map_or_else(|| jar_name(&socket), |(_, name)| name.clone());
                (socket, name)
            })
            .collect();
        let results = self
            .runtime
            .orphan_discards
            .sender_waking(self.loop_waker(Wake::PaneStart));
        spawn_worker(
            results,
            move || end_side_by_side(place, jars),
            |panic| vec![NotEnded::Failed(format!("the discard stopped: {panic}"))],
        );
    }

    /// Say each discard that failed, once its worker lands: the jars a
    /// running spyc holds, by that spyc, in one clause each, then each
    /// failure. Whether any.
    pub(crate) fn apply_orphan_discards(&mut self) -> bool {
        let landed = self.runtime.orphan_discards.drain();
        let landed: Vec<NotEnded> = landed.into_iter().flatten().collect();
        if landed.is_empty() {
            return false;
        }
        self.state.flash_error(not_ended_text(landed));
        true
    }

    /// Take back each of `found`: a pane as a tab in the open project it was
    /// in (else this one), a task or capture as a background task.
    fn restore_orphans(&mut self, found: Vec<Orphan>) {
        let (panes, tasks): (Vec<Orphan>, Vec<Orphan>) = found
            .into_iter()
            .partition(|o| o.is != "task" && o.is != "capture");
        let tasks: Vec<SavedTask> = tasks
            .into_iter()
            .map(|o| SavedTask {
                title: o.label,
                cmd_display: o.command,
                jar_socket: o.socket,
            })
            .collect();
        self.restore_tasks(&tasks);
        for orphan in panes {
            let project = self
                .state
                .open_projects()
                .find(|p| p.anchor().display().to_string() == orphan.project_home)
                .map_or(self.state.active, |p| p.id);
            if let Some((project, kept)) = self.take_deferred_naming(&orphan.socket) {
                self.land_in(project, |app| app.restore_kept_tab(kept, orphan.socket));
                continue;
            }
            let mut saved = saved_tab(orphan);
            // As a session's restore does (`open_restored_pane_tab`): a tab
            // here can have its id, one refused beside this very jar.
            if self.runtime.pane_id_taken(&saved.pane_id) {
                saved.pane_id = uuid::Uuid::now_v7().to_string();
            }
            self.land_in(project, |app| {
                app.spawn_tab_for(
                    &saved.command,
                    &saved.cwd,
                    super::pane_tabs::TabSlot::Append,
                    None,
                    super::pane_starts::Record::Orphan(&saved),
                    None,
                    crate::pane::tabs::StartEnv::Project,
                )
            });
        }
    }
}

impl App {
    /// The tab an open project keeps saved, unopened, whose jar is at
    /// `socket`, no longer kept so, and that project: the tab the jar comes
    /// back as, so no save names the jar twice (#2479).
    fn take_deferred_naming(
        &mut self,
        socket: &Path,
    ) -> Option<(super::state::ProjectId, DeferredTab)> {
        let names = |d: &DeferredTab| {
            (d.tab.jar_socket.as_deref()).is_some_and(|jar| same_jar(jar, socket))
        };
        self.state.open_projects_mut().find_map(|project| {
            let at = project.deferred_tabs.iter().position(names)?;
            Some((project.id, project.deferred_tabs.remove(at)))
        })
    }
}

/// Remove the SSH-agent links in `links` whose tabs are gone
/// (`pane::ssh_agent::remove_gone`): each whose jar, in `place` (this
/// user's when `None`), is gone on its lock's evidence, the link older than
/// a jar takes to start, so a tab another spyc is starting keeps its own:
/// `ssh_agent::point` makes a tab's link anew each time it is given, so a
/// restarted or restored tab's link is as young as its start.
fn remove_gone_links(links: &Path, place: Option<&crate::pane::jar::Place>) {
    use crate::pane::jar::place::{SocketState, socket_state, this_users_sockets};
    let sockets = place.map_or_else(this_users_sockets, |p| p.sockets().to_path_buf());
    let removed =
        crate::pane::ssh_agent::remove_gone(links, crate::pane::jar::place::HOLD, |jar| {
            matches!(
                socket_state(&sockets.join(format!("{jar}.sock"))),
                SocketState::Stale | SocketState::Missing
            )
        });
    for link in removed {
        crate::spyc_debug!("ssh agent: removed {}, its tab gone", link.display());
    }
}

/// Of `found`, read with no owner before the sessions `saved` were, the
/// jars to offer or name: none `left` to a restore, as one this spyc kept
/// for a later one (#2239); each `find` found held by a running spyc, to be named as that
/// spyc's; and of the rest none a handover gives (`held_by_sessions`), and
/// only those `ownerless` says still have no owner, asked after that read.
fn offered(
    found: Vec<Orphan>,
    saved: &[Manifest],
    left: &[PathBuf],
    ownerless: impl Fn(&Path) -> bool,
) -> Vec<Orphan> {
    let held = held_by_sessions(saved);
    found
        .into_iter()
        .filter(|o| !left.iter().any(|l| same_jar(l, &o.socket)))
        .filter(|o| o.held_by.is_some() || (!held.contains(&o.socket) && ownerless(&o.socket)))
        .collect()
}

/// `names` in one line: the first [`NAMED_AT_MOST`] of them, and how many
/// more, so a flash naming several jars stays on a 120-column row.
pub(super) fn some_of(names: &[String]) -> String {
    match names.len().checked_sub(NAMED_AT_MOST) {
        None | Some(0) => names.join(", "),
        Some(more) => format!("{} and {more} more", names[..NAMED_AT_MOST].join(", ")),
    }
}

/// How many jars a flash names before it counts the rest.
const NAMED_AT_MOST: usize = 2;

/// The jars a session in `saved` saved as no running spyc's names, which a
/// handover gives to the spyc that takes it. A jar named only by a session
/// whose spyc has gone is a crash's; one a running spyc's session names is
/// found held by that spyc (`Orphan::held_by`).
fn held_by_sessions(saved: &[Manifest]) -> HashSet<PathBuf> {
    saved
        .iter()
        .filter(|manifest| manifest.pid.is_none())
        .flat_map(|manifest| {
            let tabs = (manifest.projects.iter())
                .flat_map(|p| &p.tabs)
                .filter_map(|t| t.jar_socket.clone());
            tabs.chain(manifest.tasks.iter().map(|t| t.jar_socket.clone()))
        })
        .collect()
}

/// Whether `a` and `b` name one jar: by its name, which is the jar's in any
/// spelling of its directory, or as one file.
fn same_jar(a: &Path, b: &Path) -> bool {
    a.file_name().is_some_and(|n| Some(n) == b.file_name())
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// The offer of `found`, naming those `held` by a running spyc: it says
/// their programs still run only when none of them has ended (#2050), and
/// offers to end them only while one runs (#2131).
fn offer_text(found: &[Orphan], held: &[Orphan]) -> String {
    let names: Vec<String> = found.iter().map(described).collect();
    let held: Vec<String> = held.iter().map(described).collect();
    let left = if held.is_empty() {
        String::new()
    } else {
        format!(" Left to their spyc: {}.", held.join(", "))
    };
    let (running, ending) = if found.iter().all(|o| o.ended) {
        ("", "")
    } else if found.iter().any(|o| o.ended) {
        ("", ", ending any program still running")
    } else if found.len() == 1 {
        (", its program still running", ", ending its program")
    } else {
        (", their programs still running", ", ending their programs")
    };
    let them = crate::words::plural(found.len(), "it", "them");
    format!(
        "{} left by another spyc{running}: {}. Restore {them} here, or discard \
         {them}{ending}?{left}",
        crate::words::counted(found.len(), "jar"),
        names.join(", ")
    )
}

/// The question whether to discard `found`, and what it asks, for its title:
/// it counts only the programs still running, which a discard ends, and
/// names apart the jars whose programs have ended, which hold nothing to end
/// (#2131).
fn discard_text(found: &[Orphan]) -> (OrphanDiscard, String) {
    let (ended, running): (Vec<&Orphan>, Vec<&Orphan>) = found.iter().partition(|o| o.ended);
    if running.is_empty() {
        return match ended.as_slice() {
            [one] => (
                OrphanDiscard::Jar,
                format!(
                    "Discard the jar of an ended program: {}? Its output and exit status are \
                     lost. Y (shift-y) discards it; any other key doesn't.",
                    with_session(one)
                ),
            ),
            many => (
                OrphanDiscard::Jars,
                format!(
                    "Discard the jars of {} ended programs: {}? Their output and exit \
                     statuses are lost. Y (shift-y) discards them; any other key doesn't.",
                    many.len(),
                    all_with_sessions(many)
                ),
            ),
        };
    }
    let ended = match ended.as_slice() {
        [] => String::new(),
        [one] => format!(
            " The jar whose program has ended goes too: {}.",
            with_session(one)
        ),
        many => format!(
            " The {} jars whose programs have ended go too: {}.",
            many.len(),
            all_with_sessions(many)
        ),
    };
    (
        OrphanDiscard::Programs,
        format!(
            "End {} left by another spyc: {}? Unfinished work is lost.{ended} Y (shift-y) \
             ends {}; any other key doesn't.",
            crate::words::counted(running.len(), "program"),
            all_with_sessions(&running),
            crate::words::plural(running.len(), "it", "them")
        ),
    )
}

/// What `Y` says it does with `found`: it counts what the question counted,
/// the programs it ends, and the jars whose programs had ended apart.
fn discard_flash(found: &[Orphan]) -> String {
    let ended = found.iter().filter(|o| o.ended).count();
    let running = found.len() - ended;
    let jars = match ended {
        1 => "the jar".to_string(),
        n => format!("the {n} jars"),
    };
    let whose = if ended == 1 {
        "whose program had ended"
    } else {
        "whose programs had ended"
    };
    let ending = crate::words::counted(running, "program");
    match (running, ended) {
        (0, _) => format!("jars: discarding {jars} no spyc owned {whose}"),
        (_, 0) => format!("jars: ending {ending} no spyc owned"),
        (_, _) => {
            format!("jars: ending {ending} no spyc owned, and discarding {jars} {whose}")
        }
    }
}

/// An orphan as the pop-up names it: one whose program has ended says so,
/// and one a running spyc holds, by that spyc.
fn described(o: &Orphan) -> String {
    let what = with_session(o);
    let what = if o.ended {
        format!("{what}, its program ended")
    } else {
        what
    };
    match &o.held_by {
        Some(by) => format!("{what}, {}", holder(by, o.holder_answered)),
        None => what,
    }
}

/// The jars `held`, by what holds each, and left to it.
fn left_to_holders(held: Vec<Orphan>) -> String {
    let mut by_holder: BTreeMap<(Lister, bool), Vec<String>> = BTreeMap::new();
    for mut o in held {
        let Some(by) = o.held_by.take() else { continue };
        let names = by_holder.entry((by, o.holder_answered)).or_default();
        names.push(named(&o));
    }
    let said: Vec<String> = by_holder
        .into_iter()
        .map(|((by, answered), names)| {
            format!(
                "{}, left to it: {}",
                holder(&by, answered),
                names.join(", ")
            )
        })
        .collect();
    said.join("; ")
}

/// What holds a jar, as the look names it: a running spyc, not answering
/// unless it answered that it holds the jar (#2037), or a session saved on
/// another machine, by where (#2497).
fn holder(by: &Lister, answered: bool) -> String {
    match (by, answered) {
        (Lister::Here(pid), true) => format!("held by spyc {pid}"),
        (Lister::Here(pid), false) => format!("held by spyc {pid}, not answering"),
        (Lister::Elsewhere(saved), _) => format!("in a session {saved}"),
    }
}

/// An orphan by what it was told, else by where its program started,
/// marked when that has gone, else by its jar's name, each field cleaned
/// (#1868). Never by the program it runs, which for a tab is spyc's launch
/// wrapper.
fn named(o: &Orphan) -> String {
    let told = [
        crate::pane::tabs::shown_label(&crate::pane::tabs::restored_label(&o.label, &o.command)),
        super::capture_starts::at_quit::shown(&o.command),
    ]
    .into_iter()
    .find(|text| !text.is_empty());
    let started_in = || {
        let cwd = spyc_jar::clean::shown_path(&o.cwd, spyc_jar::clean::NAME_AT_MOST);
        match (cwd.is_empty(), o.cwd_gone) {
            (true, _) => None,
            (false, true) => Some(format!("{cwd} (gone)")),
            (false, false) => Some(cwd),
        }
    };
    let name = told.or_else(started_in).unwrap_or_else(|| {
        o.socket.file_stem().map_or_else(String::new, |stem| {
            spyc_jar::clean::shown_path(&stem.to_string_lossy(), spyc_jar::clean::NAME_AT_MOST)
        })
    });
    match (o.is.as_str(), o.project.is_empty()) {
        ("task" | "capture", _) => format!("{name} ({})", spyc_jar::clean::shown_name(&o.is)),
        (_, true) => name,
        (_, false) => format!("{name} (in {})", spyc_jar::clean::shown_name(&o.project)),
    }
}

/// What a failed discard of the jar at `socket` says: its cause, and what the
/// jar's socket shows now, the only evidence of whether it still runs; a
/// connect that failed or a wait that ran out shows neither.
fn failed_discard(socket: &Path, e: &anyhow::Error) -> String {
    use crate::pane::jar::place::{SocketState, socket_state};
    let now = match socket_state(socket) {
        SocketState::Live => "it still runs",
        SocketState::Stale | SocketState::Missing => "its jar has gone",
        SocketState::Unknown => "can't tell whether it still runs",
    };
    format!("{e:#}; {now}")
}

/// End each of `jars`, a socket and the name the offer gave it, as
/// [`not_ended`] does, each on a worker of its own, so a silent holder's wait
/// is paid once, not once a jar. Why each not ended wasn't, in `jars`' order.
/// Each worker starts through `spawn_worker`, as the one running this did: a
/// discard forgets a jar's token, and a handover may start while it waits on
/// a jar.
fn end_side_by_side(
    place: Option<crate::pane::jar::Place>,
    jars: Vec<(PathBuf, String)>,
) -> Vec<NotEnded> {
    let (tx, rx) = std::sync::mpsc::channel();
    for (i, (socket, name)) in jars.into_iter().enumerate() {
        let place = place.clone();
        let stopped = name.clone();
        spawn_worker(
            crate::fs::WakingSender::new(tx.clone(), std::sync::Arc::new(|| {})),
            move || (i, not_ended(place, &socket, &name)),
            move |_| {
                let why = format!("{stopped}: the discard stopped");
                (i, Some(NotEnded::Failed(why)))
            },
        );
    }
    drop(tx);
    // Every worker lands once, then drops its sender, which ends the receive.
    let mut ends: Vec<(usize, Option<NotEnded>)> = rx.iter().collect();
    ends.sort_by_key(|(i, _)| *i);
    ends.into_iter().filter_map(|(_, end)| end).collect()
}

/// End the jar at `socket`, which the offer named `name`, unless a running
/// spyc whose saved session lists it holds it now (#2380). Why not, if it
/// wasn't ended.
fn not_ended(
    place: Option<crate::pane::jar::Place>,
    socket: &Path,
    name: &str,
) -> Option<NotEnded> {
    if let Some((by, answered)) = crate::pane::jar::orphans::held_now(place.as_ref(), socket) {
        return Some(NotEnded::Held {
            name: name.to_owned(),
            by,
            answered,
        });
    }
    crate::pane::jar::orphans::discard(place, socket)
        .err()
        .map(|e| NotEnded::Failed(format!("{name}: {}", failed_discard(socket, &e))))
}

/// What a discard says of the jars it didn't end (`landed`): those a running
/// spyc holds, named as the offer named them, in one clause for each spyc,
/// then each failure.
fn not_ended_text(landed: Vec<NotEnded>) -> String {
    let count = landed.len();
    let mut held: BTreeMap<(Lister, bool), Vec<String>> = BTreeMap::new();
    let mut failed = Vec::new();
    for not in landed {
        match not {
            NotEnded::Held { name, by, answered } => {
                held.entry((by, answered)).or_default().push(name);
            }
            NotEnded::Failed(why) => failed.push(why),
        }
    }
    let said: Vec<String> = (held.into_iter())
        .map(|((by, answered), names)| {
            format!(
                "{} left running, {}",
                some_of(&names),
                holder(&by, answered)
            )
        })
        .chain(failed)
        .collect();
    format!("jars: {count} not ended as asked: {}", said.join("; "))
}

/// A jar the offer didn't name, by its socket's name.
fn jar_name(socket: &Path) -> String {
    socket.file_stem().map_or_else(String::new, |stem| {
        spyc_jar::clean::shown_path(&stem.to_string_lossy(), spyc_jar::clean::NAME_AT_MOST)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::sessions::SavedTab;

    /// A session naming a tab's jar at `tab` and a task's at `task`, saved
    /// by the spyc `pid`, or as no running spyc's for `None`.
    fn saved_by(pid: Option<u32>, tab: &str, task: &str) -> Manifest {
        let tab: SavedTab = serde_json::from_value(serde_json::json!({
            "command": "cat", "label": "cat", "cwd": "/", "jar_socket": tab
        }))
        .unwrap();
        let mut manifest = Manifest::one_project(1, 0, "SAGE", "/", vec![tab]);
        manifest.pid = pid;
        manifest.tasks = vec![SavedTask {
            title: "make".into(),
            cmd_display: "make".into(),
            jar_socket: PathBuf::from(task),
        }];
        manifest
    }

    /// The jars the look found at `sockets`, each with no owner.
    fn found_at(sockets: &[&str]) -> Vec<Orphan> {
        sockets
            .iter()
            .map(|s| Orphan {
                socket: PathBuf::from(s),
                ..orphan("", "", "", "")
            })
            .collect()
    }

    /// #1965: a session saved as no running spyc's is being handed to the
    /// spyc that takes it: its tabs' and tasks' jars are that spyc's, though
    /// each says it has no owner until then.
    #[test]
    fn a_handed_over_sessions_jars_are_held() {
        let saved = [saved_by(None, "/j/tab.sock", "/j/task.sock")];
        let held = held_by_sessions(&saved);
        assert!(held.contains(Path::new("/j/tab.sock")), "{held:?}");
        assert!(held.contains(Path::new("/j/task.sock")), "{held:?}");
        let found = found_at(&["/j/tab.sock", "/j/task.sock"]);
        assert!(
            offered(found, &saved, &[], |_| true).is_empty(),
            "still with no owner"
        );
    }

    /// #2037: a session saved by a spyc, running or gone, holds a jar only
    /// while a spyc owns it, as asked after the sessions are read: one its
    /// taker took meanwhile isn't offered, and one no spyc owns, as when the
    /// spyc that took it from the session's own ended, is.
    #[test]
    fn a_spycs_sessions_jars_are_offered_only_while_no_spyc_owns_them() {
        let saved = [saved_by(Some(4242), "/j/tab.sock", "/j/task.sock")];
        assert!(held_by_sessions(&saved).is_empty());
        let found = || found_at(&["/j/tab.sock", "/j/task.sock"]);
        assert!(
            offered(found(), &saved, &[], |_| false).is_empty(),
            "taken since"
        );
        assert_eq!(offered(found(), &saved, &[], |_| true), found(), "no owner");
        let one = offered(found(), &saved, &[], |s| s == Path::new("/j/task.sock"));
        assert_eq!(one, found_at(&["/j/task.sock"]));
    }

    /// #2239: a jar a restore here kept for a later restore of its session
    /// is never offered, though it says it has no owner and no session holds
    /// it, nor named as a running spyc's, by its socket's name in any
    /// spelling of its directory; a jar beside it is offered as before.
    #[test]
    fn a_jar_kept_for_a_later_restore_is_never_offered() {
        let kept = [PathBuf::from("/run/j/kept.sock")];
        let mut held = found_at(&["/j/kept.sock"]);
        held[0].held_by = Some(Lister::Here(4242));
        assert!(
            offered(held, &[], &kept, |_| true).is_empty(),
            "named as a running spyc's"
        );
        let found = found_at(&["/j/kept.sock", "/j/other.sock"]);
        assert_eq!(
            offered(found, &[], &kept, |_| true),
            found_at(&["/j/other.sock"])
        );
    }

    /// #1720: a jar's `describe` gives its program's directory as text, any
    /// byte that isn't UTF-8 replaced, so the tab restored around an orphan
    /// in such a directory can't open there: it opens in the project's home,
    /// as for a directory that has gone. The program runs on where it was.
    #[test]
    fn an_orphan_whose_directory_isnt_utf8_opens_in_its_project() {
        let home = tempfile::tempdir().expect("a project home");
        let orphan = Orphan {
            socket: PathBuf::from("/tmp/j.sock"),
            is: "pane".into(),
            label: "sh".into(),
            command: "sh".into(),
            program: "/bin/sh".into(),
            agent: String::new(),
            project: String::new(),
            project_home: home.path().display().to_string(),
            pane_id: String::new(),
            cwd: String::from_utf8_lossy(b"/home/u/caf\xe9").into_owned(),
            cwd_gone: true,
            ended: false,
            held_by: None,
            holder_answered: false,
            session: String::new(),
        };
        assert_eq!(saved_tab(orphan).cwd, home.path());
    }

    /// An orphan told `label`, `command` and `project`, its program started by
    /// spyc's launch wrapper in `cwd`.
    fn orphan(label: &str, command: &str, project: &str, cwd: &str) -> Orphan {
        Orphan {
            socket: PathBuf::from("/tmp/0123abcd.sock"),
            is: String::new(),
            label: label.into(),
            command: command.into(),
            program: "/bin/sh -c command printf %s x > /tmp/spyc-launch-0123".into(),
            agent: String::new(),
            project: project.into(),
            project_home: String::new(),
            pane_id: String::new(),
            cwd: cwd.into(),
            cwd_gone: false,
            ended: false,
            held_by: None,
            holder_answered: false,
            session: String::new(),
        }
    }

    /// #2050: the offer says the programs of the jars it names still run
    /// only when none has ended, and names one that has as ended.
    #[test]
    fn an_offer_says_programs_still_run_only_when_none_has_ended() {
        let running = orphan("build", "make", "", "");
        let ended = Orphan {
            ended: true,
            ..orphan("test", "make test", "", "")
        };
        let all_run = offer_text(std::slice::from_ref(&running), &[]);
        assert!(all_run.contains("its program still running"), "{all_run}");
        let one_ended = offer_text(&[running, ended], &[]);
        assert!(!one_ended.contains("still running:"), "{one_ended}");
        assert!(!one_ended.contains("ending their programs"), "{one_ended}");
        assert!(one_ended.contains("test, its program ended"), "{one_ended}");
        assert!(
            one_ended.starts_with("2 jars left by another spyc: "),
            "{one_ended}"
        );
    }

    /// #2131: an offer whose jars' programs have all ended offers to end
    /// none of them.
    #[test]
    fn an_offer_of_programs_that_have_ended_offers_to_end_none() {
        let ended = Orphan {
            ended: true,
            ..orphan("test", "make test", "", "")
        };
        let offer = offer_text(std::slice::from_ref(&ended), &[]);
        assert!(!offer.contains("ending"), "{offer}");
        assert!(offer.contains("test, its program ended"), "{offer}");
    }

    /// #2131: an offer of a jar whose program has ended beside one whose
    /// program still runs says that discarding them ends that program.
    #[test]
    fn an_offer_of_a_mix_says_discarding_ends_the_program_still_running() {
        let ended = Orphan {
            ended: true,
            ..orphan("test", "make test", "", "")
        };
        let offer = offer_text(&[orphan("build", "make", "", ""), ended], &[]);
        assert!(
            offer.contains("Restore them here, or discard them, ending any program still running?"),
            "{offer}"
        );
    }

    /// #2037: a held jar is named by the spyc that holds it, as not answering
    /// only when that spyc said nothing of it.
    #[test]
    fn a_held_jar_is_named_not_answering_only_when_its_spyc_said_nothing() {
        let held = |answered| Orphan {
            held_by: Some(Lister::Here(42)),
            holder_answered: answered,
            ..orphan("build", "make", "", "")
        };
        assert_eq!(described(&held(true)), "build, held by spyc 42");
        assert_eq!(
            described(&held(false)),
            "build, held by spyc 42, not answering"
        );
    }

    /// The pop-up names each jar no spyc owns by what it was told, its label
    /// else its command, on one line: a control character, a newline among
    /// them, is escaped.
    #[test]
    fn an_orphan_is_named_on_one_line_by_what_it_was_told() {
        assert_eq!(
            described(&orphan("", "make\ttest\r\n", "", "")),
            "make\\ttest"
        );
        assert_eq!(described(&orphan("build", "make", "", "")), "build");
        assert_eq!(
            described(&orphan("! KEY=hunter2 make", "", "", "")),
            "! KEY=… make"
        );
        assert_eq!(
            described(&orphan("", "KEY=hunter2 make", "", "")),
            "KEY=… make"
        );
        assert_eq!(
            described(&orphan("build", "make", "alpha", "")),
            "build (in alpha)"
        );
    }

    /// #1875: a jar never told what it holds (a start that ended before it
    /// was) is named by where its program started, else by its jar, never by
    /// the program it runs: spyc's launch wrapper, which no user wrote.
    #[test]
    fn an_orphan_never_told_is_named_by_where_it_ran_never_its_wrapper() {
        assert_eq!(
            described(&orphan("", "", "", "/home/u/alpha")),
            "/home/u/alpha"
        );
        assert_eq!(described(&orphan("", "", "", "")), "0123abcd");
    }

    /// #1875: a jar named by where its program started, a directory that has
    /// since gone, says so, rather than show it as if it were there.
    #[test]
    fn an_orphan_named_by_a_directory_that_has_gone_says_so() {
        let gone = Orphan {
            cwd_gone: true,
            ..orphan("", "", "", "/home/u/alpha")
        };
        assert_eq!(described(&gone), "/home/u/alpha (gone)");
        assert_eq!(
            described(&orphan("", "", "", "/home/u/alpha")),
            "/home/u/alpha"
        );
        assert_eq!(
            described(&Orphan {
                cwd_gone: true,
                ..orphan("build", "", "", "/home/u/alpha")
            }),
            "build",
            "only a name taken from the directory says it has gone"
        );
    }

    /// #1875: a name fits the pop-up's line, however long the command: cut,
    /// with what was cut counted, as a question shows any name.
    #[test]
    fn an_orphans_long_name_is_cut_to_a_line() {
        let shown = described(&orphan("", &"x".repeat(5000), "", ""));
        assert!(
            shown.chars().count() <= 60,
            "{} chars",
            shown.chars().count()
        );
        assert!(shown.contains("more"), "the cut isn't counted: {shown}");
    }

    /// #1875: a label or project no spyc wrote shows as text that does
    /// nothing: no escape sequence, no bidi override, no zero-width character
    /// reaches the pop-up as itself.
    #[test]
    fn an_orphans_hostile_label_and_project_show_as_text() {
        let unseen = |c: char| {
            c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        };
        let hostile = "\u{1b}]0;pwn\u{7}\u{1b}[2J\u{202e}evil\u{200b}tab";
        let shown = described(&orphan(hostile, "sh", "\u{202e}alpha\u{200b}", ""));
        assert!(!shown.chars().any(unseen), "{shown:?}");
        assert!(
            shown.contains("evil") && shown.contains("alpha"),
            "{shown:?}"
        );
    }

    /// A jar held by the silent spyc `pid`, named `name`.
    fn held(name: &str, pid: u32) -> NotEnded {
        NotEnded::Held {
            name: name.into(),
            by: Lister::Here(pid),
            answered: false,
        }
    }

    /// #2380: a discard that leaves two jars to a silent spyc names them as the
    /// offer did, never by their sockets' paths, and says so on one 120-column
    /// row, holder and all.
    #[test]
    fn a_refusal_names_the_jars_as_the_offer_did_on_one_row() {
        let pid = u32::MAX;
        let said = not_ended_text(vec![
            held("sh (in alpha)", pid),
            held("claude (in beta)", pid),
        ]);
        assert!(
            said.chars().count() <= 120,
            "{} chars: {said}",
            said.chars().count()
        );
        assert!(
            said.contains("sh (in alpha)")
                && said.contains("claude (in beta)")
                && said.contains(&format!("held by spyc {pid}, not answering")),
            "{said}"
        );
        assert!(!said.contains('/'), "a jar is named by a path: {said}");
    }

    /// Past two jars a refusal counts the rest rather than run off its row.
    #[test]
    fn a_refusal_of_many_jars_counts_those_it_doesnt_name() {
        let names = [
            "sh (in alpha)",
            "sh (in beta)",
            "sh (in gamma)",
            "sh (in delta)",
        ];
        let said = not_ended_text(names.iter().map(|n| held(n, 4_000_000_000)).collect());
        assert!(
            said.chars().count() <= 120,
            "{} chars: {said}",
            said.chars().count()
        );
        assert!(
            said.contains("jars: 4 not ended") && said.contains("and 2 more"),
            "{said}"
        );
    }
}
