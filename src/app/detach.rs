//! `^d` and `:detach`: the terminal goes, and spyc stays. spyc in its own jar
//! (`pane::jar::session`) writes its terminal's reset and has the jar end the
//! client (`settle_detach`). A plain spyc hands itself over first. It saves the
//! session as no running spyc's, synced (`prepare_handover`), and starts the
//! session's own jar, with a spyc running there at once told this spyc's pid,
//! on a worker so the loop runs on (`apply_handover_starts` takes its answer).
//! Meanwhile keys are dropped and nothing saves the session again
//! (`session_out_of_hand`), so the session the new spyc restores is the one
//! saved. When either fails it stays, and says why. Only then does it leave the
//! loop, end each jar's connection as a crash would, and end, naming the
//! session `spyc attach` takes (`hand_over`, from `lib.rs`). Letting the jars
//! go (`release_jars`, for `^d`, `:upgrade` and another spyc's `:attach`) first
//! marks every tab's pane moved (`mcp::panes_moved`): an agent's call from then
//! until spyc exits is answered "not run", never as a call of a project that
//! has closed, and its proxy follows the jar to the spyc that takes it (#2155).
//! The spyc the jar starts restores the save this one made, by its id, and
//! takes each jar back once this spyc has let it go (`restore_own_session`,
//! `pane::jar::take`): until then it waits on each jar, never taking one for
//! another spyc's.
//!
//! `:upgrade` is the same handover to a newly installed spyc. In a plain spyc
//! it is `^d`'s, whose jar runs the binary now installed. In spyc's own jar
//! it is made in place: the session saved and its jars left running, spyc
//! `exec`s the new binary, which keeps the pid the jar knows its program by,
//! and the terminal stays attached while the new spyc restores the session.
//!
//! `:name NEW` renames the session (`name_session`). In its own jar the
//! socket, its address, stays; the name is kept under spyc's state by that
//! address (`pane::jar::session::write_name`), where `spyc attach` and a spyc
//! restarted in that jar read it. A name another running session goes by, or
//! has for its address, is refused, so `spyc attach NAME` means one.

mod adopted_name;
mod argv;
mod taken;
mod unjarred;
mod unread;
mod unwritten;
pub(super) use argv::handover_argv;
pub use argv::taken_argv;
use argv::{HANDED_OVER_BY, HANDED_OVER_SESSION};
pub(super) use unjarred::{Unjarred, not_in_its_conversation};
#[cfg(test)]
pub(super) use unread::READ_WAIT;
pub(super) use unread::{never_went, unread_tab};
pub use unwritten::Leaving;

use anyhow::Context;

use super::App;
use super::landing::Progress;

mod start_notes;
use super::proc::ForegroundExec;
use crate::Tui;
use crate::handover_fault::{self, Point};
use crate::pane::jar::session::Program;
use crate::ui::color_depth::handed_on_env;
use start_notes::HandoverNotes;

/// A handover, left for `lib.rs` once the loop ends: the session is saved
/// and, for `^d`, its jar runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handover {
    /// The session's name: its jar's.
    pub name: String,
    /// An upgrade in spyc's own jar: `exec` the new binary there.
    pub in_place: bool,
    /// The spyc it becomes: the binary installed.
    pub exe: std::path::PathBuf,
    /// The session saved as released, which letting the jars go needs.
    pub saved: SavedReleased,
    /// Who took the session from another terminal (`spyc attach -d`).
    pub taken: Option<taken::Taken>,
}

/// Proof that the session was saved as no running spyc's, synced: only
/// [`App::save_released`] makes one, and [`App::release_jars`] takes one, so
/// no jar is let go before that save (SPYC-TRAP
/// `handover-ready-before-release`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedReleased {
    /// The saved session's id.
    id: u64,
}

impl SavedReleased {
    /// The saved session's id.
    pub const fn id(&self) -> u64 {
        self.id
    }
}

/// `^d`'s session jar, started off the loop: its name, the binary its spyc
/// runs, the save it restores, and how its start went.
pub(super) struct HandoverStart {
    name: String,
    exe: std::path::PathBuf,
    saved: SavedReleased,
    started: Result<(), Refused>,
}

/// Why `^d`'s session jar didn't start.
pub(super) enum Refused {
    /// Another session's jar is bound at the name (`session::NameTaken`):
    /// the session takes another and starts again.
    NameTaken,
    /// Anything else: spyc stays, its tabs with it.
    Failed(String),
}

/// How many names `^d` starts its session's jar under in turn, each after
/// the first taken because another session's jar was bound at the one
/// before: more than one only when sessions start at the same moment.
const NAME_TRIES: u8 = 8;

mod upgrade;
mod upgrade_answer;
mod upgrade_ask;
pub use upgrade::BinaryStamp;
pub(super) use upgrade::cmd_upgrade;
#[cfg(test)]
use upgrade::upgrade_args;
use upgrade::{next_image, say_it_upgrades};
pub(super) use upgrade_answer::AnswersDue;
pub(super) use upgrade_ask::UpgradeAsk;

impl App {
    /// Quit, or with `detach`, detach: the keys and commands that leave spyc.
    pub(super) fn leave(&mut self, detach: bool) {
        if detach {
            self.detach();
        } else {
            self.request_quit();
        }
    }

    /// The id of the save a `^d` or a `:detach` handed this spyc, its own
    /// jar's ([`HANDED_OVER_SESSION`]).
    pub const fn set_handed_save(&mut self, id: Option<u64>) {
        self.runtime.handed_save = id;
    }

    /// `^d` / `:detach`.
    pub(super) fn detach(&mut self) {
        if self.runtime.own_jar.is_some() {
            self.runtime.detach_pending = true;
            return;
        }
        if self.handover_refusal().is_some() || !self.asks_about_unwritten(Leaving::Detach) {
            self.detach_answered();
        }
    }

    /// `^d` in a plain spyc, with nothing left to ask: ask the loop for the
    /// handover, or say why there can be none.
    fn detach_answered(&mut self) {
        if let Some(why) = self.handover_refusal() {
            self.state.flash_error(why);
            return;
        }
        self.agree_to_drop();
        self.runtime.handover_state.asked = true;
    }

    /// Why `^d` in a plain spyc would be refused, when it would.
    pub(super) fn handover_refusal(&mut self) -> Option<String> {
        let unjarred = self
            .unjarred()
            .map(|what| what.said(" and would end with spyc", "; try again in a moment"));
        if let Some(why) = unjarred.or_else(|| self.not_in_its_conversation()) {
            return Some(format!("can't detach: {why}"));
        }
        self.state
            .session_name
            .is_none()
            .then(|| "can't detach: the session has no name".to_string())
    }

    /// Whether `^d` would detach and keep everything running: what a quit
    /// warning may promise (#1846). In spyc's own jar it only frees the
    /// terminal. A plain spyc's handover keeps every program, but ends a copy or
    /// other work on files, and drops unwritten archive changes: `release_jars` cleans every mount's
    /// staging, and a saved session carries no mount. Each jar drops input its
    /// program hasn't read.
    pub(super) fn detach_keeps_everything(&mut self) -> bool {
        self.runtime.own_jar.is_some()
            || (self.handover_refusal().is_none()
                && self.dirty_mounts().is_empty()
                && self.runtime.archive_held.is_empty()
                && self.files_cut_short().is_none()
                && self.unread_input().is_none())
    }

    /// `^d`'s handover in a plain spyc, in the loop: save the session as no
    /// running spyc's and start its own jar on a worker
    /// ([`Self::apply_handover_starts`] takes it from there). The loop runs on
    /// while a slow `spyc-jar` starts (SPYC-TRAP `jar-off-the-loop`), keys
    /// dropped ([`Self::input_held_for_handover`]). When the save fails spyc
    /// stays, its tabs its own, and says why.
    pub(super) fn prepare_handover(&mut self) {
        let _step = crate::handover_fault::step();
        let Some(mut name) = self.state.session_name.clone() else {
            return self.not_taken("its session has no name");
        };
        if self.runtime.handover_state.held() {
            self.state
                .flash_info(format!("detach: {name}'s jar is starting"));
            return self.not_taken("it is detaching already");
        }
        self.runtime
            .handover_state
            .first_name
            .get_or_insert_with(|| name.clone());
        // Bound by another session's jar already: never saved under it, where
        // that session's spyc could take this save for its own.
        if self.name_bound_elsewhere(&name) {
            name = self.take_unbound_name(&name);
        }
        let ready = crate::paths::installed_spyc().and_then(|exe| {
            let cwd = std::env::current_dir().context("spyc's directory")?;
            Ok((exe, cwd))
        });
        let (exe, cwd) = match ready {
            Ok(ready) => ready,
            Err(e) => return self.handover_stays(&e),
        };
        // SPYC-TRAP(handover-ready-before-release): saved, synced, and its jar
        // running before any jar is let go; a failure of either stays here.
        let saved = match self.save_released(Point::DetachSaved) {
            Ok(saved) => saved,
            Err(e) => {
                let e = anyhow::Error::new(e).context(format!("{name} wasn't saved"));
                return self.handover_stays(&e);
            }
        };
        // Noted before the jar starts, its spyc writing to the same log: the
        // log tells the handover in the order it happens. A start that fails
        // is noted after it, as spyc stays.
        self.state.note_event(&format!(
            "detach: starting {name}'s own jar for spyc to move into, its tabs running on"
        ));
        self.hand_name_over(&name);
        let size = crossterm::terminal::size().map_or((24, 80), |(cols, rows)| (rows, cols));
        let results = self
            .runtime
            .handover_starts
            .sender_waking(self.loop_waker(super::Wake::PaneStart));
        let waits = self
            .runtime
            .handover_starts
            .sender_waking(self.loop_waker(super::Wake::PaneStart));
        let (named, at, kept) = (name.clone(), exe.clone(), saved.clone());
        let (place, depth) = (self.runtime.jar_place.clone(), self.view.color_depth);
        self.runtime.handover_state.stop = std::sync::Arc::default();
        self.runtime.handover_state.slow = false;
        let notes = HandoverNotes {
            waits,
            stop: std::sync::Arc::clone(&self.runtime.handover_state.stop),
        };
        super::landing::spawn_worker(
            results,
            move || {
                let _step = crate::handover_fault::step();
                crate::pause::at("detach.jar-starting");
                let started = crate::pane::jar::session::start_noting(
                    place,
                    &named,
                    Program(handover_argv(&at, kept.id()), handed_on_env(depth)),
                    &cwd,
                    size,
                    notes,
                )
                .map(drop)
                .map_err(|e| {
                    if e.is::<crate::pane::jar::session::NameTaken>() {
                        Refused::NameTaken
                    } else {
                        Refused::Failed(format!("{e:#}"))
                    }
                });
                if started.is_ok() {
                    handover_fault::reached(Point::DetachJarStarted);
                }
                Progress::Done(HandoverStart {
                    name: named,
                    exe: at,
                    saved: kept,
                    started,
                })
            },
            move |why| {
                Progress::Done(HandoverStart {
                    name,
                    exe,
                    saved,
                    started: Err(Refused::Failed(why)),
                })
            },
        );
        self.runtime.handover_state.starting = true;
        let starting = self.state.session_name.clone().unwrap_or_default();
        let renamed = self
            .handover_renamed()
            .map_or_else(String::new, |(renamed, _)| renamed);
        self.state
            .flash_progress(format!("detach: {renamed}starting {starting}'s own jar"));
    }

    /// The rename `^d` made, as its progress says it, with the name it took
    /// instead: each progress flash says it, a flash of its own being gone at
    /// once.
    fn handover_renamed(&self) -> Option<(String, String)> {
        let first = self.runtime.handover_state.first_name.as_deref()?;
        let name = self.state.session_name.as_deref()?;
        (first != name).then(|| (format!("{first} is another session's; "), name.to_string()))
    }

    /// `^d`'s session jar has started, its spyc running and waiting for this
    /// one's jars, or failed to: leave the loop for [`Self::hand_over`], which
    /// lets them go; or stay, owning everything, and say why. Whether there is
    /// anything to draw.
    pub(crate) fn apply_handover_starts(&mut self) -> bool {
        let landed = self.runtime.handover_starts.drain();
        let drawn = !landed.is_empty();
        for landed in landed {
            let HandoverStart {
                name,
                exe,
                saved,
                started,
            } = match landed {
                Progress::Done(start) => start,
                Progress::Waiting => {
                    self.note_handover_waiting();
                    continue;
                }
                Progress::Slow(secs) => {
                    self.note_handover_slow(secs);
                    continue;
                }
            };
            self.runtime.handover_state.starting = false;
            self.runtime.handover_state.spent_ctrl_d |=
                std::mem::take(&mut self.runtime.handover_state.slow);
            self.state.clear_progress_flash();
            match started {
                Ok(()) => {}
                // A session goes by a name once its jar is bound there
                // (#1742): another's was, so this one takes another.
                Err(Refused::NameTaken)
                    if self.runtime.handover_state.names_taken + 1 < NAME_TRIES =>
                {
                    self.runtime.handover_state.names_taken += 1;
                    self.runtime
                        .handover_state
                        .first_name
                        .get_or_insert_with(|| name.clone());
                    self.back_event_log();
                    self.take_unbound_name(&name);
                    self.prepare_handover();
                    continue;
                }
                Err(why) => {
                    let why = match why {
                        Refused::NameTaken => format!("{name} already runs in a jar of its own"),
                        Refused::Failed(why) => why,
                    };
                    self.handover_stays(&anyhow::anyhow!("{why}"));
                    continue;
                }
            }
            self.runtime.handover_state.names_taken = 0;
            self.runtime.handover_state.first_name = None;
            self.runtime.released = true;
            let taken = self.taken_to(&name);
            self.runtime.handover_state.handover = Some(Handover {
                name,
                in_place: false,
                exe,
                saved,
                taken,
            });
            self.state.should_quit = true;
        }
        drawn
    }

    /// An MCP call refused while a `^d`'s or a `:detach`'s session jar
    /// starts: one that changes what the session keeps, which the spyc there
    /// restores as saved, or ends it. The agent asks again once that jar
    /// runs.
    pub(super) fn mcp_refused_mid_handover(
        &self,
        command: &crate::mcp_cmd::McpCommand,
    ) -> Option<crate::mcp_cmd::McpResponse> {
        (self.runtime.handover_state.held() && command.changes_the_session()).then(|| {
            crate::mcp_cmd::McpResponse::Error {
                message: MID_HANDOVER.into(),
            }
        })
    }

    /// Once `spyc/release` has answered, and its socket thread says it wrote
    /// the answer: forget the session jar's token, then send each jar its
    /// queue and let it go, the session saved before the answer. With no such
    /// word, keep everything ([`Self::keep_released`]): a clock bounds the
    /// wait, and at its end cancels only a write that hasn't begun, but never
    /// says the answer went (#1947). Whether spyc goes on to quit; `true` with
    /// no release.
    pub(super) fn let_released_jars_go(&mut self) -> bool {
        let _step = crate::handover_fault::step();
        let Some((saved, answer)) = self.runtime.release_on_quit.take() else {
            return true;
        };
        let cap = crate::mcp::release_answer_wait();
        if let Err(why) = answer.written_within(cap, &mut std::io::stderr()) {
            self.keep_released(&why);
            return false;
        }
        drop(answer);
        // For a terminal attached here, which sees only that spyc ended (#2192).
        self.exit_summary = Some(format!(
            "session {} moved into another spyc",
            self.state.session_display()
        ));
        // Its own jar ends as this spyc quits: the token opens nothing any
        // more. The spyc that takes the session takes its tabs' jars only.
        if let Some(jar) = &self.runtime.own_jar {
            jar.forget_token();
        }
        handover_fault::reached(Point::ReleaseTokenForgotten);
        self.release_jars(saved, Point::ReleaseReleased);
        crate::pause::at("release.let-go");
        true
    }

    /// `spyc/release` answered, with no word that the answer was written
    /// (#1943): keep the session, its write cancelled or failed, the asking
    /// connection closed. It is saved as this spyc's again, its token kept,
    /// every jar still its own and sent nothing, and the loop runs on, so a
    /// later quit or save is this spyc's own.
    fn keep_released(&mut self, why: &str) {
        let _step = crate::handover_fault::step();
        self.runtime.released = false;
        self.state.should_quit = false;
        // An `:upgrade` in place the same quit was for: the next quit is one.
        self.runtime.handover_state.handover = None;
        crate::mcp::leaving_for_upgrade(false);
        self.autosave_now();
        handover_fault::reached(Point::ReleaseKept);
        let unsaved = self.say_unsaved().map_or_default(|why| format!("; {why}"));
        self.say_release_unconfirmed(why, &unsaved);
    }

    /// Say that `spyc/release`'s handover wasn't confirmed, and why, with
    /// `more` after it: on standard error, in the event log and as a flash.
    pub(super) fn say_release_unconfirmed(&mut self, why: &str, more: &str) {
        let said = format!(
            "attach: the handover to the spyc that asked wasn't confirmed ({why}): \
             spyc keeps its tabs{more}"
        );
        eprintln!("spyc: {said}");
        self.state.note_event(&said);
        self.state.flash_error(said);
    }

    /// A `^d` that stays, for `e`: the session goes by the name it had
    /// before the handover took others, saved again as this spyc's (a try may
    /// have saved it as no running spyc's), and says why.
    fn handover_stays(&mut self, e: &anyhow::Error) {
        self.withdraw_agreement();
        self.runtime.handover_state.names_taken = 0;
        self.back_event_log();
        if let Some(first) = self.runtime.handover_state.first_name.take() {
            self.state.session_name = Some(first);
        }
        self.keep_session();
        let unsaved = self.say_unsaved().map_or_default(|why| format!("; {why}"));
        let said = format!("{}{unsaved}", refused_detach(e));
        self.not_taken(&said);
        self.state.flash_error(said);
    }

    /// The session saved again as this spyc's, after a handover that stayed.
    fn keep_session(&mut self) {
        let _step = crate::handover_fault::step();
        self.autosave_now();
        handover_fault::reached(Point::DetachKept);
    }

    /// `:upgrade`, with the loop: only to a binary installed since spyc
    /// started, in place in spyc's own jar, else by `^d`'s handover. Either
    /// is refused for what it would end. To an older one it goes only once the
    /// user agreed (`upgrade_ask`), and either drops an archive's unwritten
    /// changes and what a program hasn't read, so it asks about those next.
    pub(super) fn upgrade(&mut self) {
        let answered = std::mem::take(&mut self.runtime.handover_state.drop_unwritten);
        let (newer, now) = self.newer_install();
        if !newer {
            let at = now.map_or_else(String::new, |n| format!(" at {}", n.path.display()));
            self.state
                .flash_error(format!("upgrade: no newer spyc is installed{at}"));
            return;
        }
        let in_place = self.runtime.own_jar.is_some();
        if in_place && let Some(why) = self.would_end_in_place() {
            self.state.flash_error(format!("can't upgrade: {why}"));
            return;
        }
        if let Some(why) = self.upgrade_too_soon() {
            self.state.flash_error(format!("upgrade: {why}"));
            return;
        }
        // One refused anyway asks nothing.
        if in_place || self.handover_refusal().is_none() {
            if now.as_ref().is_some_and(|at| !self.may_go_to(at)) {
                return;
            }
            if !answered && self.asks_about_unwritten(Leaving::Upgrade) {
                // Its yes comes back here, the installed spyc looked at.
                self.runtime.handover_state.upgrade_ask.agree_to(now);
                return;
            }
        }
        if let Some(at) = &now {
            self.state.note_event(&format!(
                "upgrading to the spyc installed at {}",
                at.path.display()
            ));
        }
        match (&self.runtime.own_jar, self.state.session_name.clone(), now) {
            (Some(_), Some(name), Some(at)) => {
                // SPYC-TRAP(handover-ready-before-release): saved, synced,
                // before any jar is let go; a failed save stays here.
                let saved = match self.save_released(Point::UpgradeSaved) {
                    Ok(saved) => saved,
                    Err(e) => {
                        self.state.flash_error(format!(
                            "can't upgrade: {name} wasn't saved ({e:#}); spyc stays, its tabs with it"
                        ));
                        return;
                    }
                };
                // Before the loop leaves: from here `spyc/behind` gets no
                // answer, so `spyc attach` waits for the new image (#1991).
                crate::mcp::leaving_for_upgrade(true);
                self.agree_to_drop();
                self.runtime.released = true;
                self.runtime.handover_state.handover = Some(Handover {
                    name,
                    in_place: true,
                    exe: at.path,
                    saved,
                    taken: None,
                });
                self.state.should_quit = true;
            }
            _ if in_place => self.detach(),
            _ => self.detach_answered(),
        }
    }

    /// The handover the loop ended for, if it did.
    pub const fn take_handover(&mut self) -> Option<Handover> {
        self.runtime.handover_state.handover.take()
    }

    /// Hand the session over, once the loop has ended and the terminal is
    /// restored: the session is saved and, for `^d`, its jar runs
    /// (`prepare_handover`), its spyc waiting for this one to let each jar go.
    /// Leave every jar running and end, the terminal freed as any detach frees
    /// it; or in spyc's own jar `exec` the new binary, which keeps this pid and
    /// so the jar, and restores the session. Says what runs on when the `exec`
    /// fails.
    pub fn hand_over(&mut self, handover: &Handover) -> anyhow::Result<()> {
        use std::io::Write as _;
        use std::os::unix::process::CommandExt;
        let Handover {
            name,
            in_place,
            exe,
            saved,
            taken: _,
        } = handover;
        let released = if *in_place {
            Point::UpgradeReleased
        } else {
            Point::DetachReleased
        };
        let leaving = if *in_place {
            self.flush_events();
            "upgrade"
        } else {
            // The spyc in the session's jar writes the log from here.
            self.close_event_log();
            "detach"
        };
        self.release_jars(saved.clone(), released);
        // Every thread but this one ends with the `exec` or the exit below.
        self.end_closed_starts(leaving);
        self.see_closes_out(leaving);
        self.end_remote_hosts();
        self.close_event_log();
        if *in_place {
            say_it_upgrades(exe);
            // Between spycs: this image's MCP socket gone, the next's not yet bound.
            crate::pause::at("upgrade.exec");
            let err = next_image(exe).exec();
            return Err(err).with_context(|| {
                format!(
                    "run {}; {name}'s tabs run on in their jars: `spyc -r` takes them back",
                    exe.display()
                )
            });
        }
        crate::pause::at("detach.says");
        // A terminal closed since has nowhere to show it: `println!` panics.
        let _ = writeln!(
            std::io::stdout(),
            "[detached from {name}: `spyc attach {name}` brings it back]"
        );
        Ok(())
    }

    /// Save the session as no running spyc's, synced, each tab with the
    /// status its agent last reported: the next spyc restores it, and a session
    /// whose spyc runs is restored as a copy. `saved` is the handover's
    /// fault point just after it (`handover_fault`).
    pub(super) fn save_released(&mut self, saved: Point) -> std::io::Result<SavedReleased> {
        let _step = crate::handover_fault::step();
        let mut manifest = self.build_manifest();
        manifest.pid = None;
        manifest.process_started = None;
        manifest.process_exact = crate::state::sessions::ProcessExact::default();
        self.carry_live(&mut manifest);
        crate::state::sessions::save_session_durably(&manifest)?;
        handover_fault::reached(saved);
        Ok(SavedReleased { id: manifest.id })
    }

    /// Leave every jar running for the next spyc, what spyc queued for it
    /// sent and its connection then ended, and clear what this spyc kept for
    /// itself. Only for a session `_saved` as released. `released` is the handover's fault
    /// point after each jar let go (`handover_fault`).
    pub(super) fn release_jars(&mut self, _saved: SavedReleased, released: Point) {
        let _step = crate::handover_fault::step();
        if self.leave_far_starts() {
            handover_fault::reached(released);
        }
        // Each tab's agent is answered "not run" from here until spyc exits,
        // so its proxy follows the jar to the spyc that takes it (#2155).
        let panes: Vec<String> = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter().map(|e| e.info.id.clone()))
            .collect();
        crate::mcp::panes_moved(panes);
        if handover_fault::probe("unmarked-write") {
            // The run-time check's own probe (#1423): a write with no point
            // after it, which must end a debug build here.
            let _ = crate::state::sessions::save_session_durably(&self.build_manifest());
        }
        self.wait_for_reads(&mut std::io::stderr());
        self.say_resumes_left();
        // One jar at a time, its queue sent and its connection ended before
        // the next's, under one deadline: each `released` point has let one
        // more jar go. A capture's jar goes with the others, and the session's
        // spyc takes it back as a background task (#1424).
        let until = std::time::Instant::now() + crate::pane::jar::WRITE_STALL;
        for (what, host) in self.jar_hosts() {
            super::run::send_its_queue(&what, host, until, &mut std::io::stderr());
            host.sever_jar();
            handover_fault::reached(released);
        }
        crate::pause::at("release.severed");
        for path in self.view.context_paths() {
            crate::context::remove_context_file(path);
        }
        self.clean_all_staging();
        self.runtime.capture_spill_dir.take();
    }

    /// `:upgrade`, and in spyc's own jar a `^d`: it writes the terminal's
    /// reset, then has the jar end the client, which the jar does once the
    /// reset has reached it. Whether there is anything to draw.
    pub(super) fn settle_detach(&mut self, terminal: &mut Tui) -> bool {
        let upgrade =
            self.runtime.upgrade_pending && self.upgrade_answers_written(std::time::Instant::now());
        if upgrade {
            self.runtime.upgrade_pending = false;
            self.upgrade();
        }
        let handover = std::mem::take(&mut self.runtime.handover_state.asked);
        if handover {
            self.prepare_handover();
        }
        let settled = upgrade || handover;
        if !std::mem::take(&mut self.runtime.detach_pending) {
            return settled;
        }
        let Some(jar) = &self.runtime.own_jar else {
            return settled;
        };
        let reset = crate::terminal::detach_reset(terminal);
        if !jar.detach_client() {
            self.state.flash_error("detach: spyc's jar didn't answer");
        } else if let Err(e) = reset {
            self.state
                .flash_error(format!("detach: the terminal's reset: {e:#}"));
        }
        true
    }

    /// Whether another session's jar is bound at `name`, or may be, in the
    /// sessions directory: a session goes by a name once its jar is bound
    /// there (#1742).
    pub(super) fn name_bound_elsewhere(&self, name: &str) -> bool {
        let own = self
            .runtime
            .own_jar
            .as_ref()
            .map(|j| j.address().to_string());
        self.runtime
            .sessions_dir
            .as_deref()
            .is_some_and(|s| crate::pane::jar::attach::named_elsewhere(s, name, own.as_deref()))
    }

    /// Have the session go by a name no other session's jar is bound at, in
    /// place of `taken`, which one is, and say so: two sessions never go by
    /// one name (#1742, #1743). The name it takes.
    pub(super) fn take_unbound_name(&mut self, taken: &str) -> String {
        let saved = crate::state::sessions::names_saved(self.state.session_id);
        // A `^d`'s try writes the session's history to the name's log, which
        // must be no other session's. One another session binds in a race
        // still gets it: only a starter that skips the start lock can.
        let logs = crate::state::state_root().map(|root| root.join("events"));
        let logged = |n: &str| {
            logs.as_deref()
                .and_then(|dir| crate::state::event_log::file_for(dir, n))
                .is_some_and(|log| log.symlink_metadata().is_ok())
        };
        let hold = super::bootstrap::draw_name(|n| {
            n != taken && !saved.contains(n) && !logged(n) && !self.name_bound_elsewhere(n)
        });
        let name = hold.name().to_string();
        self.runtime.handover_state.name_hold = Some(hold);
        // A `^d` trying names tells the log itself.
        if self.runtime.handover_state.first_name.is_none() {
            self.leave_event_log(taken);
        }
        let said = format!("{taken} is another session's; this one goes by {name}");
        self.state.flash_info(said);
        self.state.session_name = Some(name.clone());
        name
    }

    /// Whether a saved session no spyc runs goes by `name`, this one's own
    /// save aside: `spyc -r` restores it under that name (#1743).
    fn name_saved_elsewhere(&self, name: &str) -> bool {
        let sessions = self
            .runtime
            .sessions_dir
            .clone()
            .unwrap_or_else(crate::pane::jar::place::this_users_sessions);
        let own = self
            .runtime
            .own_jar
            .as_ref()
            .map(|j| j.socket().to_path_buf());
        crate::state::sessions::load_manifests().iter().any(|m| {
            m.name == name
                && Some(m.id) != self.state.session_id
                && !m.running_in(&sessions, own.as_deref())
        })
    }

    /// Have the session go by `name`, already normalized. A name its jar's
    /// socket couldn't be bound at is refused here, as it's given: a session
    /// renamed in its own jar keeps its address, but its name is the address
    /// of the next jar it starts, after `spyc -r`.
    pub(super) fn name_session(&mut self, name: String) {
        if self.state.session_name.as_ref() == Some(&name) {
            self.state.flash_info(format!("session name: {name}"));
            return;
        }
        let own = self
            .runtime
            .own_jar
            .as_ref()
            .map(|j| j.address().to_string());
        if let Some(sessions) = &self.runtime.sessions_dir
            && let Err(e) = crate::pane::jar::session::socket_in(sessions, &name)
        {
            self.state.flash_error(format!("name: {e:#}"));
            return;
        }
        if let Some(sessions) = &self.runtime.sessions_dir
            && crate::pane::jar::attach::named_elsewhere(sessions, &name, own.as_deref())
        {
            self.state.flash_error(format!(
                "name: another session goes by {name}; `spyc attach {name}` reaches it"
            ));
            return;
        }
        if self.name_saved_elsewhere(&name) {
            self.state.flash_error(format!(
                "name: a saved session goes by {name}; `spyc -r` restores it under that name"
            ));
            return;
        }
        if let Some(jar) = self.runtime.own_jar.as_mut()
            && let Err(e) = jar.rename(&name)
        {
            self.state.flash_error(format!("name: {e:#}"));
            return;
        }
        self.state.flash_info(format!("session name: {name}"));
        self.join_event_log();
        self.state.session_name = Some(name);
        self.state.keeps_session = true;
    }

    /// spyc in its own jar, at the loop's start: hear the jar, and restore the
    /// session of its name.
    pub(super) fn start_own_jar(&mut self, terminal: &mut Tui, foreground_exec: &ForegroundExec) {
        self.watch_own_jar();
        self.restore_own_session(terminal, foreground_exec);
    }

    /// spyc in its own jar, at its start: the session the jar holds comes
    /// back, saved by the spyc that handed it over under the name it goes by
    /// or, renamed since that save, its address; its tabs taken back from
    /// their jars. A session whose spyc still runs isn't taken.
    fn restore_own_session(&mut self, terminal: &mut Tui, foreground_exec: &ForegroundExec) {
        let effects = self.restore_own_session_here();
        self.run_effects(effects, terminal, foreground_exec);
    }

    /// [`Self::restore_own_session`]'s restore, its effects not yet run.
    pub(super) fn restore_own_session_here(&mut self) -> Vec<super::Effect> {
        let Some((name, address, socket)) = self.runtime.own_jar.as_ref().map(|j| {
            (
                j.name().to_string(),
                j.address().to_string(),
                j.socket().to_path_buf(),
            )
        }) else {
            return Vec::new();
        };
        // Its own jar's lock says nothing of the spyc that saved the session
        // (#1352): it is passed over.
        let sessions = crate::pane::jar::place::this_users_sessions();
        let manifests = crate::state::sessions::load_manifests();
        let Some(manifest) = own_session_save(
            manifests.clone(),
            (&name, &address),
            self.runtime.handed_save,
            |m| m.saved_elsewhere() || m.running_in(&sessions, Some(&socket)),
        ) else {
            // No one is here to ask about a session saved elsewhere (#1848).
            let handed = self.runtime.handed_save;
            if handed.is_some_and(|id| manifests.iter().any(|m| m.id == id && m.running())) {
                self.state
                    .flash_error(format!("{name} wasn't restored: another spyc has it open"));
            } else if let Some(saved) = manifests
                .iter()
                .filter(|m| (m.name == name || m.name == address) && m.saved_elsewhere())
                .max_by_key(|m| m.epoch_secs)
                .and_then(crate::state::sessions::Manifest::saved_where)
            {
                self.state.flash_error(format!(
                    "{name} wasn't restored: it was {saved}, and a session jar has no one to ask. \
                     `spyc -r` offers it"
                ));
            }
            return Vec::new();
        };
        let effects = self.restore_session(&manifest);
        // Saved before a rename, the session came back under its address.
        self.state.session_name = Some(name);
        effects
    }

    /// What another spyc asks of this session's on its MCP socket through the
    /// loop: `spyc/holds`, whether a control request may be acted on,
    /// `spyc/unwritten` and `spyc/upgrade`.
    /// The socket thread answers `spyc/behind` itself (`mcp::publish_behind`).
    pub(super) fn answer_attach(
        &mut self,
        cmd: crate::mcp_cmd::McpCommand,
    ) -> crate::mcp_cmd::McpResponse {
        use crate::mcp_cmd::{McpCommand, McpResponse};
        match cmd {
            McpCommand::Authorize {
                method,
                token,
                refused,
            } => self.authorize_control(&method, token.as_deref(), refused.as_deref()),
            McpCommand::HoldsJars { sockets } => McpResponse::Ok {
                message: serde_json::json!({ "holds": self.holds_jars(&sockets) }).to_string(),
            },
            McpCommand::UnwrittenArchives => McpResponse::Ok {
                message: serde_json::json!({ "archives": self.unwritten_named() }).to_string(),
            },
            McpCommand::Upgrade { ask } => self.accept_upgrade(ask),
            McpCommand::Detach { ask } => self.accept_detach(ask),
            _ => McpResponse::Error {
                message: "no spyc asks another for this".into(),
            },
        }
    }

    /// A control request (`method`, carrying `token`) is acted on only in a
    /// spyc that runs in a session jar of its own, and only with that
    /// session's token (#1406): any process of the user reaches the socket, and
    /// one request would otherwise end spyc and every tab. The token is checked
    /// by the jar itself, which holds the only copy that counts (the socket
    /// thread asks it, `session::admits`), never by the token file another
    /// process may have written. With the jar's `refused`, this says so. No
    /// prompt: a detached spyc has no one to ask. A refusal is flashed and
    /// logged, so the session shows who was turned away.
    fn authorize_control(
        &mut self,
        method: &str,
        token: Option<&str>,
        refused: Option<&str>,
    ) -> crate::mcp_cmd::McpResponse {
        use crate::mcp_cmd::McpResponse;
        let why = match (&self.runtime.own_jar, refused) {
            (_, Some(why)) => why,
            (None, None) => "this spyc runs in no session jar of its own",
            (Some(_), None) if token.is_none() => "it carries no token",
            (Some(jar), None) => {
                return McpResponse::Ok {
                    message: serde_json::json!({ "socket": jar.socket() }).to_string(),
                };
            }
        };
        let said = format!("refused {method} on spyc's MCP socket: {why}");
        self.state.note_event(&said);
        self.state.flash_error(said.clone());
        McpResponse::Error { message: said }
    }
}

/// What a quit, `spyc shutdown` or an MCP call that changes the session is
/// told while the jar a `^d` or a `:detach` hands a session to starts.
pub(super) const MID_HANDOVER: &str = "a session is moving into its own jar: ask again once it has";

/// The save a spyc in its own jar, named `name` at `address`, restores: the
/// one `handed` names, from the `^d` or `:detach` that started it, else the
/// newest one going by either; and only one no running spyc saved. Two `^d`
/// under one name at once each saved under it, and only the id tells them
/// apart.
fn own_session_save(
    manifests: Vec<crate::state::sessions::Manifest>,
    (name, address): (&str, &str),
    handed: Option<u64>,
    running: impl Fn(&crate::state::sessions::Manifest) -> bool,
) -> Option<crate::state::sessions::Manifest> {
    manifests
        .into_iter()
        .filter(|m| handed.map_or(m.name == name || m.name == address, |id| m.id == id))
        .filter(|m| !running(m))
        .max_by_key(|m| m.epoch_secs)
}

/// What a `^d` that stays says.
fn refused_detach(e: &anyhow::Error) -> String {
    format!("can't detach: {e:#}; spyc stays, its tabs with it")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2217: a `spyc/release` whose answer wasn't confirmed, taken in the same
    /// quit as an `:upgrade` in place, keeps the session and drops the upgrade
    /// too: a later quit ends spyc rather than run the new one.
    #[test]
    fn a_release_kept_in_an_upgrades_quit_leaves_the_next_quit_a_quit() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_id = Some(2217);
            app.state.session_name = Some("KEPT".into());
            app.runtime.handover_state.handover = Some(Handover {
                name: "KEPT".into(),
                in_place: true,
                exe: std::path::PathBuf::from("/nowhere/spyc"),
                saved: SavedReleased { id: 2217 },
                taken: None,
            });
            let (say, answer) = crate::mcp_cmd::ReleaseAnswer::new(None);
            let told = app.release_session(answer);
            assert!(
                matches!(told, crate::mcp_cmd::McpResponse::Ok { .. }),
                "premise: the release was taken: {told:?}"
            );
            say.say(Err("its write failed: Broken pipe".into()));
            assert!(!app.let_released_jars_go(), "premise: spyc stays");
            assert!(
                app.take_handover().is_none(),
                "the next quit would run the new spyc"
            );
        });
    }

    /// #2217: a command another spyc doesn't ask is refused, not a crash of the
    /// session's spyc.
    #[test]
    fn a_command_no_other_spyc_asks_is_refused() {
        let mut app = App::test_app(std::env::temp_dir());
        let told = app.answer_attach(crate::mcp_cmd::McpCommand::ClearPicks);
        assert!(
            matches!(told, crate::mcp_cmd::McpResponse::Error { .. }),
            "{told:?}"
        );
    }

    /// What `Q` and `:q` warn of, each asked afresh: `Q`'s flash and
    /// `:q`'s prompt.
    fn quit_warnings(app: &mut App) -> (String, String) {
        app.state.quit_pending = None;
        app.request_quit();
        let flash = app.flash_text().unwrap_or_default().to_string();
        app.quit_command();
        let prompt = match &app.state.mode {
            crate::app::Mode::Prompting(p) => p.prefix.clone(),
            crate::app::Mode::Normal => String::new(),
        };
        app.state.mode = crate::app::Mode::Normal;
        (flash, prompt)
    }

    /// #1846: a quit warning for a process quitting would end names `^d`,
    /// which keeps it running, in `Q`'s flash and `:q`'s prompt; while a
    /// tab outside a jar would end with `^d` too, it doesn't.
    #[test]
    fn a_quit_warning_names_ctrl_d_only_where_it_keeps_everything_running() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let mut app = App::test_app(dir.clone());
            app.state.session_name = Some("ANISE".into());
            assert!(app.open_pane_tab_in("sh", &dir));
            let (flash, prompt) = quit_warnings(&mut app);
            assert!(
                flash.contains("press again") && !flash.contains("^d"),
                "{flash}"
            );
            assert!(
                prompt.contains("quit anyway") && !prompt.contains("^d"),
                "{prompt}"
            );
            // In a jar of its own, `^d` frees the terminal and spyc runs on.
            app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
                "ANISE",
                dir.join("ANISE.sock"),
            ));
            let (flash, prompt) = quit_warnings(&mut app);
            assert!(
                flash.contains("^d detaches") && flash.contains("press again"),
                "{flash}"
            );
            assert!(
                prompt.contains("^d detaches") && prompt.contains("quit anyway"),
                "{prompt}"
            );
        });
    }

    /// The start of `^d`'s session jar under `name`, landed as refused
    /// because another session's jar is bound there.
    fn refused_at(app: &App, name: &str) {
        app.runtime
            .handover_starts
            .land(Progress::Done(HandoverStart {
                name: name.into(),
                exe: std::path::PathBuf::from("/nowhere/spyc"),
                saved: SavedReleased { id: 1 },
                started: Err(Refused::NameTaken),
            }));
    }

    /// A place for jars in `dir` with no jar binary: each start `^d` asks
    /// for fails, and never in this user's own sessions directory.
    fn no_jars_in(app: &mut App, dir: &std::path::Path) {
        app.runtime.jar_place = Some(crate::pane::jar::Place {
            binary: dir.join("no-spyc-jar"),
            dirs: vec![dir.join("run")],
            tokens: dir.join("tokens"),
            hold: std::time::Duration::from_secs(1),
            repaint_hold: std::time::Duration::from_secs(1),
        });
    }

    /// #1742: a `^d` whose session jar hasn't answered says so on the status
    /// line, and how to stop waiting; `^d` before then stops nothing, `^d`
    /// after it stops the wait, and the `^d` stays, saying it stopped.
    #[test]
    fn a_detach_whose_jar_hasnt_answered_says_so_and_ctrl_d_stops_it() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::sync::atomic::Ordering;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_name = Some("SLOW_NAME".into());
            app.runtime.handover_state.starting = true;
            let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
            assert!(app.input_held_for_handover(Some(&ctrl_d)));
            assert!(
                !app.runtime.handover_state.stop.load(Ordering::SeqCst),
                "a ^d before the jar was slow stopped the wait"
            );
            app.runtime.handover_starts.land(Progress::Slow(10));
            app.apply_handover_starts();
            let shown = app.flash_text().unwrap_or_default().to_string();
            assert!(
                shown.contains("SLOW_NAME's jar hasn't answered after 10 s")
                    && shown.contains("^d again stops waiting"),
                "the status line didn't say the jar hasn't answered: {shown:?}"
            );
            assert!(app.input_held_for_handover(Some(&ctrl_d)));
            assert!(
                app.runtime.handover_state.stop.load(Ordering::SeqCst),
                "^d again didn't stop the wait"
            );
            app.runtime
                .handover_starts
                .land(Progress::Done(HandoverStart {
                    name: "SLOW_NAME".into(),
                    exe: std::path::PathBuf::from("/nowhere/spyc"),
                    saved: SavedReleased { id: 1 },
                    started: Err(Refused::Failed(
                        "stopped waiting for SLOW_NAME's jar, and ended it (pid 1)".into(),
                    )),
                }));
            app.apply_handover_starts();
            let shown = app.flash_text().unwrap_or_default().to_string();
            assert!(
                shown.contains("stopped waiting for SLOW_NAME's jar"),
                "the ^d didn't say it stopped waiting: {shown:?}"
            );
            assert!(!app.state.should_quit, "a stopped ^d ended spyc");
            // #2176: one more, pressed for the wait that has just ended.
            assert!(app.input_held_for_handover(Some(&ctrl_d)));
            assert!(!app.input_held_for_handover(Some(&ctrl_d)));
        });
    }

    /// #1742, the owner's ask: a `^d` whose start waits for another session's
    /// jar to start (the start lock held) says so on the status line while it
    /// waits, not only once the wait gives up; and a rename the `^d` made, as
    /// the start's own flash did.
    #[test]
    fn a_detach_waiting_for_another_sessions_start_says_so() {
        let wait = "waiting for another session's jar to start";
        let shown = waited_flash(None);
        assert!(
            shown.contains(wait),
            "the status line didn't name the wait: {shown:?}"
        );
        let shown = waited_flash(Some("FIRST_NAME"));
        assert!(
            shown.contains(&format!(
                "FIRST_NAME is another session's; {wait} WAITING_NAME's"
            )),
            "the wait covers the rename: {shown:?}"
        );
    }

    /// What the status line shows once a `^d` under `WAITING_NAME`, taken in
    /// place of `first` when given, waits for the start lock another start
    /// holds, or once its start lands if it never says it waits.
    fn waited_flash(first: Option<&str>) -> String {
        let tmp = tempfile::Builder::new()
            .prefix("dw")
            .tempdir_in("/tmp")
            .unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            no_jars_in(&mut app, tmp.path());
            let sessions = app
                .runtime
                .jar_place
                .as_ref()
                .unwrap()
                .prepare_sessions()
                .unwrap();
            let held = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(sessions.join("starting.lock"))
                .unwrap();
            rustix::fs::flock(&held, rustix::fs::FlockOperation::LockExclusive).unwrap();
            app.state.session_name = Some("WAITING_NAME".into());
            app.runtime.handover_state.first_name = first.map(String::from);
            app.prepare_handover();
            assert!(
                app.runtime.handover_state.starting,
                "no start asked: {:?}",
                app.flash_text()
            );
            let mut patience = crate::patience::Patience::new("the ^d to say it waits, or land");
            while app.runtime.handover_state.starting {
                app.apply_handover_starts();
                if app.flash_text().unwrap_or_default().contains("waiting for") {
                    break;
                }
                patience.tick(String::new);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let shown = app.flash_text().unwrap_or_default().to_string();
            drop(held);
            while app.runtime.handover_state.starting {
                app.apply_handover_starts();
                patience.tick(String::new);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            shown
        })
    }

    /// Wait for the start a `^d`'s new name asked for to land, and drop it:
    /// these tests land each start's answer themselves.
    fn drop_started(app: &mut App) {
        let mut patience = crate::patience::Patience::new("the handover's start to land");
        while app.runtime.handover_starts.drain().is_empty() {
            patience.tick(String::new);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// #1742, the owner's direction: a bind decides a name. A `^d` whose
    /// session jar's bind was refused, another session's jar bound at its
    /// name first (as two `^d` at once meet it), takes another name and
    /// starts again rather than staying; and after [`NAME_TRIES`] names
    /// refused so, it stays with its tabs and says why.
    #[test]
    fn a_detach_whose_bind_was_refused_takes_another_name_and_starts_again() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            no_jars_in(&mut app, tmp.path());
            app.state.session_name = Some("SAME_NAME".into());
            app.runtime.handover_state.starting = true;
            refused_at(&app, "SAME_NAME");
            app.apply_handover_starts();
            drop_started(&mut app);
            let name = app.state.session_name.clone().unwrap_or_default();
            assert_ne!(name, "SAME_NAME", "the refused name kept");
            assert_eq!(
                app.runtime.handover_state.names_taken, 1,
                "no new start asked"
            );
            assert!(!app.state.should_quit, "left before a jar of its own ran");
            // The last of NAME_TRIES names, NAME_TRIES - 1 of them taken in
            // place of a refused one, is the last start.
            app.runtime.handover_state.names_taken = NAME_TRIES - 2;
            app.runtime.handover_state.starting = true;
            refused_at(&app, &name);
            app.apply_handover_starts();
            drop_started(&mut app);
            assert_eq!(
                app.runtime.handover_state.names_taken,
                NAME_TRIES - 1,
                "the name before the last refused"
            );
            let name = app.state.session_name.clone().unwrap_or_default();
            app.runtime.handover_state.starting = true;
            refused_at(&app, &name);
            app.apply_handover_starts();
            let flash = app.flash_text().unwrap_or_default().to_string();
            assert!(flash.contains("can't detach"), "{flash}");
            assert_eq!(app.runtime.handover_state.names_taken, 0);
            assert!(!app.state.should_quit, "a refused detach ended spyc");
            assert_eq!(
                app.state.session_name.as_deref(),
                Some("SAME_NAME"),
                "a spyc that never detached keeps a name it took trying to"
            );
        });
    }

    /// #1742: a rename on a refused bind is seen, not covered at once by the
    /// start that follows it.
    #[test]
    fn a_detachs_rename_is_seen() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            no_jars_in(&mut app, tmp.path());
            app.state.session_name = Some("SAME_NAME".into());
            app.runtime.handover_state.starting = true;
            refused_at(&app, "SAME_NAME");
            app.apply_handover_starts();
            let name = app.state.session_name.clone().unwrap_or_default();
            let flash = app.flash_text().unwrap_or_default().to_string();
            assert!(
                flash.contains("SAME_NAME") && flash.contains(&name),
                "the rename isn't shown: {flash:?}"
            );
        });
    }

    /// #2100: a `^d` that stays saves the session again as this spyc's. When
    /// that save fails, here a folder standing where the session's file goes,
    /// the `^d` says so with the cause, and the loop saves the session once it
    /// can, though nothing changes: until then the file is no running spyc's.
    #[test]
    fn a_detach_that_stays_and_cant_be_saved_says_so_and_is_saved_later() {
        stays_unsaved(Refused::Failed("no jar".into()));
    }

    /// #2100: the same when the save that fails is the one under another name,
    /// the first name refused once the session was saved under it.
    #[test]
    fn a_detach_whose_save_under_another_name_fails_is_saved_later() {
        stays_unsaved(Refused::NameTaken);
    }

    /// A `^d` whose session jar's start is `refused`, no save going through
    /// until it has stayed.
    fn stays_unsaved(refused: Refused) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_id = Some(77);
            app.state.session_name = Some("SAME_NAME".into());
            app.open_pane_tab("cat");
            no_jars_in(&mut app, tmp.path());
            app.autosave_now();
            // Its clock starts before any time spyc reads below.
            let mut ctx = crate::app::RunCtx::for_test();
            let file = crate::state::sessions::sessions_dir()
                .unwrap()
                .join("77.json");
            std::fs::remove_file(&file).expect("premise: the session is saved");
            std::fs::create_dir(&file).unwrap();
            app.runtime
                .handover_starts
                .land(Progress::Done(HandoverStart {
                    name: "SAME_NAME".into(),
                    exe: std::path::PathBuf::from("/nowhere/spyc"),
                    saved: SavedReleased { id: 77 },
                    started: Err(refused),
                }));
            app.runtime.handover_state.starting = true;
            app.apply_handover_starts();
            assert!(!app.runtime.handover_state.starting, "a start was asked");
            let flash = app.flash_text().unwrap_or_default().to_string();
            assert!(
                flash.contains("can't detach")
                    && flash.contains("Is a directory")
                    && flash.contains("tries again"),
                "the unsaved session isn't said: {flash:?}"
            );
            std::fs::remove_dir(&file).unwrap();
            app.settle_autosave(ctx.last_refresh, &mut ctx);
            assert_eq!(app.flash_text(), Some(flash.as_str()), "said twice");
            let at = ctx.scheduler.next().expect("nothing wakes the loop again");
            app.settle_autosave(at, &mut ctx);
            app.finish_autosave();
            let saved = crate::state::sessions::load_manifests();
            let [saved] = saved.as_slice() else {
                panic!("{saved:?}");
            };
            assert_eq!(saved.pid, Some(std::process::id()));
            assert_eq!(saved.name, "SAME_NAME", "saved under a name it only tried");
        });
    }

    /// #1742: the spyc a `^d` starts restores the save its `^d` made, named by
    /// its id, never a newer one going by the same name that another spyc's
    /// `^d` made at the same moment.
    #[test]
    fn a_handed_over_session_is_the_save_its_detach_made() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let base = app.build_manifest();
            let save = |id: u64, epoch_secs: u64| crate::state::sessions::Manifest {
                id,
                epoch_secs,
                name: "SAME_NAME".into(),
                pid: None,
                process_started: None,
                ..base.clone()
            };
            let picked = own_session_save(
                vec![save(1, 100), save(2, 200)],
                ("SAME_NAME", "SAME_NAME"),
                Some(1),
                |_| false,
            );
            assert_eq!(
                picked.map(|m| m.id),
                Some(1),
                "another detach's save restored"
            );
        });
    }

    /// #1743's done-when: a name a session takes is none a saved session goes
    /// by either, at a rename as at a launch.
    #[test]
    fn a_name_taken_is_none_a_saved_session_goes_by() {
        let tmp = tempfile::tempdir().unwrap();
        let sockets = tempfile::Builder::new()
            .prefix("sv")
            .tempdir_in("/tmp")
            .unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.sessions_dir = Some(sockets.path().to_path_buf());
            let mut other = app.build_manifest();
            other.id += 1;
            other.name = "SAVED_NAME".into();
            other.pid = None;
            crate::state::sessions::save_session(&other).unwrap();
            let forced = |names: &[&str]| {
                crate::state::session_names::FORCED.with(|f| {
                    f.borrow_mut()
                        .extend(names.iter().map(|n| (*n).to_string()));
                });
            };
            forced(&["SAVED_NAME", "GINGER_MACE"]);
            let renamed = app.take_unbound_name("SAME_NAME");
            // The app holds the name it took.
            forced(&["SAVED_NAME", "GINGER_MACE", "GINGER_CLOVE"]);
            let launched = crate::app::bootstrap::launch_name(sockets.path());
            crate::state::session_names::FORCED.with(|f| f.borrow_mut().clear());
            assert_eq!(
                renamed, "GINGER_MACE",
                "a rename took a saved session's name"
            );
            assert_eq!(
                launched.name(),
                "GINGER_CLOVE",
                "a launch took a saved session's name, or a running spyc's"
            );
        });
    }

    /// #1742: a `^d`'s rename passes over a name an ended session left a log
    /// under, which its try would write the session's history into beside that
    /// session's.
    #[test]
    fn a_name_taken_is_none_a_log_is_kept_under() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.sessions_dir = Some(tmp.path().join("sessions"));
            let events = crate::state::state_root().unwrap().join("events");
            std::fs::create_dir_all(&events).unwrap();
            std::fs::write(events.join("LOGGED_NAME.log"), "an ended session's line\n").unwrap();
            crate::state::session_names::FORCED.with(|f| {
                f.borrow_mut()
                    .extend(["LOGGED_NAME", "GINGER_MACE"].map(String::from));
            });
            let renamed = app.take_unbound_name("SAME_NAME");
            crate::state::session_names::FORCED.with(|f| f.borrow_mut().clear());
            assert_eq!(
                renamed, "GINGER_MACE",
                "a rename took a name a log is kept under"
            );
        });
    }

    #[test]
    fn a_new_file_at_the_path_is_an_install_and_the_same_one_isnt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spyc");
        std::fs::write(&path, "one").unwrap();
        let then = BinaryStamp::of(&path).unwrap();
        assert!(!then.replaced_by(&BinaryStamp::of(&path).unwrap()));
        let next = dir.path().join("spyc.new");
        std::fs::write(&next, "two").unwrap();
        std::fs::rename(&next, &path).unwrap();
        assert!(then.replaced_by(&BinaryStamp::of(&path).unwrap()));
    }

    /// A link into a versioned folder moved to the next version's file. A spyc
    /// that runs from the link's path finds a new install there; one that runs
    /// from the old version's file finds none, the install having left that
    /// file as it was.
    #[test]
    fn a_link_moved_to_the_next_version_is_an_install_only_at_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("2.4.0/spyc");
        let new = dir.path().join("3.0.0/spyc");
        for (path, text) in [(&old, "2.4.0"), (&new, "3.0.0")] {
            std::fs::create_dir(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let link = dir.path().join("spyc");
        std::os::unix::fs::symlink(&old, &link).unwrap();
        let at_link = BinaryStamp::of(&link).unwrap();
        let at_old = BinaryStamp::of(&old).unwrap();
        let moved = dir.path().join("spyc.new");
        std::os::unix::fs::symlink(&new, &moved).unwrap();
        std::fs::rename(&moved, &link).unwrap();
        assert!(at_link.replaced_by(&BinaryStamp::of(&link).unwrap()));
        assert!(!at_old.replaced_by(&BinaryStamp::of(&old).unwrap()));
    }

    /// #1424: a `!` capture running outside a jar would end with spyc, as a
    /// tab would: `^d` is refused while one runs.
    #[test]
    fn detach_is_refused_while_a_capture_runs_outside_a_jar() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let mut app = App::test_app(dir);
            app.state.session_name = Some("ANISE".into());
            app.start_capture("exec cat", "cat", "cat");
            let capture = app.runtime.pending_capture.as_ref().expect("a capture");
            assert!(!capture.host.jarred(), "premise: no jar");
            app.detach();
            let asked = app.runtime.handover_state.asked;
            let flash = app.flash_text().unwrap_or_default();
            assert!(!asked, "a handover was asked with a capture outside a jar");
            assert!(flash.contains("outside a jar"), "{flash}");
        });
    }

    #[test]
    fn detach_is_refused_while_a_tab_runs_outside_a_jar() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let mut app = App::test_app(dir.clone());
            assert!(app.open_pane_tab_in("sh", &dir));
            app.detach();
            assert_eq!(app.take_handover(), None);
            assert!(!app.state.should_quit, "a refused detach doesn't quit");
            let flash = app.flash_text().unwrap_or_default();
            assert!(flash.contains("outside a jar"), "{flash}");
        });
    }

    /// `^d` asks the loop for the handover, which saves the session and
    /// starts its jar before it leaves: the key alone neither quits nor hands
    /// anything over.
    #[test]
    fn an_upgrade_in_place_drops_the_pid_it_was_handed_over_by() {
        let args = [
            "-r",
            HANDED_OVER_BY,
            "4242",
            "--color",
            "never",
            HANDED_OVER_SESSION,
            "7",
        ]
        .map(std::ffi::OsString::from);
        assert_eq!(
            upgrade_args(args.into_iter()),
            ["-r", "--color", "never"].map(std::ffi::OsString::from)
        );
        let joined = [
            format!("{HANDED_OVER_BY}=4242"),
            "-r".into(),
            format!("{HANDED_OVER_SESSION}=7"),
        ]
        .map(std::ffi::OsString::from);
        assert_eq!(
            upgrade_args(joined.into_iter()),
            ["-r"].map(std::ffi::OsString::from)
        );
    }

    /// The spyc a `^d` starts in the session's jar is handed a debug build's
    /// knobs first, which `knobs::take` reads only there, then this spyc's pid
    /// and the id of the save it restores (#1742).
    #[test]
    fn a_detachs_spyc_is_handed_its_knobs_then_the_save_it_restores() {
        let mut want = vec!["/bin/spyc".to_string()];
        want.extend(spyc_jar::knobs::spyc_args());
        want.extend([
            HANDED_OVER_BY.to_string(),
            std::process::id().to_string(),
            HANDED_OVER_SESSION.to_string(),
            "7".to_string(),
        ]);
        assert_eq!(
            handover_argv(std::path::Path::new("/bin/spyc"), 7),
            want,
            "the spyc a ^d starts isn't told its knobs, this spyc's pid and the save it restores, in that order"
        );
    }

    /// While `^d`'s session jar starts, its spyc restores the session as
    /// saved, as no running spyc's: nothing writes it back as this spyc's,
    /// and `spyc shutdown` and another spyc's `:attach` (`spyc/release`)
    /// are refused rather than ending or giving away the tabs mid-handover.
    #[test]
    fn nothing_saves_or_ends_the_session_while_its_jar_starts() {
        use crate::mcp_cmd::{McpCommand, McpResponse};
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_name = Some("ANISE".into());
            let mut released = app.build_manifest();
            released.pid = None;
            released.process_started = None;
            crate::state::sessions::save_session(&released).unwrap();
            app.runtime.handover_state.starting = true;

            app.save_session();
            assert!(!app.autosave_now(), "an autosave wrote the session");
            let pids: Vec<_> = crate::state::sessions::load_manifests()
                .into_iter()
                .map(|m| m.pid)
                .collect();
            assert_eq!(pids, [None], "the session was saved as this spyc's");

            let shut = app.execute_mcp_command(McpCommand::Shutdown {
                drop: Vec::new(),
                unanswered: None,
            });
            assert!(matches!(shut, McpResponse::Error { .. }), "{shut:?}");
            assert!(!app.state.should_quit, "spyc shutdown ended the session");
            let given = app.execute_mcp_command(McpCommand::Release {
                answer: crate::mcp_cmd::ReleaseAnswer::written(),
            });
            assert!(matches!(given, McpResponse::Error { .. }), "{given:?}");
            assert!(!app.runtime.released, "the session was given away");
        });
    }

    #[test]
    fn no_quit_ends_spyc_while_its_session_jar_starts() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.handover_state.starting = true;
            // A double quit, as a Lua `spyc.action("quit", 2)` sends it.
            app.request_quit();
            app.request_quit();
            assert!(!app.state.should_quit, "a double quit ended spyc");
            app.quit_command();
            assert!(!app.state.should_quit, "`:q` ended spyc");
        });
    }

    /// Each MCP call that changes what the session keeps, made while its jar
    /// starts: the spyc in the jar restores the session as saved, so the call
    /// is refused for the agent to make again there, and changes nothing.
    #[test]
    fn mcp_calls_that_change_the_session_are_refused_while_its_jar_starts() {
        use crate::mcp_cmd::{McpCommand, McpResponse};
        use crate::state::scope_registry::{ScopeClaim, ScopeIntent};
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.scope_registry.push(ScopeClaim {
                id: 1,
                owner: "owner".into(),
                owner_label: "claude".into(),
                paths: vec!["src/a.rs".into()],
                intent: ScopeIntent::Merging,
                pr: None,
                note: None,
                claimed_at_secs: 0,
            });
            let dir = app.state.cur().listing.dir.clone();
            app.runtime.handover_state.starting = true;
            let elsewhere = tmp.path().join("sub").display().to_string();
            let changing = vec![
                McpCommand::NavigateTo {
                    path: elsewhere.clone(),
                },
                McpCommand::SetFilter {
                    pattern: Some("x".into()),
                },
                McpCommand::PickFiles {
                    patterns: vec!["*".into()],
                },
                McpCommand::ClearPicks,
                McpCommand::OpenWorktree {
                    path: elsewhere.clone(),
                },
                McpCommand::CreateWorktree {
                    branch: "b".into(),
                    base: None,
                    open: true,
                    pane_id: None,
                    cwd: None,
                },
                McpCommand::RemoveWorktree {
                    path: elsewhere.clone(),
                },
                McpCommand::CleanWorktree { path: elsewhere },
                McpCommand::RegisterScope {
                    pane_id: None,
                    pane: None,
                    paths: vec!["src/b.rs".into()],
                    intent: "editing".into(),
                    pr: None,
                    note: None,
                },
                McpCommand::ReleaseScope { id: 1 },
            ];
            for command in changing {
                let asked = format!("{command:?}");
                match app.execute_mcp_command(command) {
                    McpResponse::Error { message } if message.contains("own jar") => {}
                    other => panic!("{asked} was answered as ever: {other:?}"),
                }
            }
            assert_eq!(app.state.scope_registry.len(), 1, "a scope claim changed");
            assert_eq!(app.state.cur().listing.dir, dir, "a column moved");
            assert!(app.state.cur().temp_filter.is_none(), "a filter was set");
            assert!(
                app.state.active_project().right.is_none(),
                "a worktree opened"
            );
            let read = app.execute_mcp_command(McpCommand::ListScopes);
            assert!(
                matches!(read, McpResponse::Ok { .. }),
                "a read was refused: {read:?}"
            );
        });
    }

    #[test]
    fn with_everything_in_jars_detach_asks_the_loop_for_a_handover() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_name = Some("ANISE".into());
            app.detach();
            assert!(app.runtime.handover_state.asked);
            assert!(!app.state.should_quit);
            assert_eq!(app.take_handover(), None);
        });
    }

    /// #1742: a `^d` that takes another name, its own another session's too,
    /// and stays keeps each line once, and where a session goes by its name:
    /// the name it tried had a log of what this session holds while the try
    /// lasted, gone once it is no session's; what was noted meanwhile is in the
    /// log of the name it goes by again, beside what the other session wrote
    /// there.
    #[test]
    fn a_detach_that_renames_and_stays_keeps_each_line_once_where_it_belongs() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            no_jars_in(&mut app, tmp.path());
            app.start_event_log();
            let events = crate::state::state_root().unwrap().join("events");
            let log = |name: &str| {
                std::fs::read_to_string(events.join(format!("{name}.log"))).unwrap_or_default()
            };
            app.state.session_name = Some("SHARED".into());
            app.state.note_event("this session's first line");
            app.flush_events();
            let other = log("SHARED")
                .lines()
                .find(|l| l.contains("this session's first line"))
                .expect("the first line written")
                .replace("this session's first line", "the other session's line");
            crate::state::event_log::append(&events, &events.join("SHARED.log"), &[other]).unwrap();
            app.runtime.handover_state.starting = true;
            refused_at(&app, "SHARED");
            app.apply_handover_starts();
            let tried = app.state.session_name.clone().unwrap_or_default();
            app.flush_events();
            assert!(
                log(&tried).contains("this session's first line"),
                "the spyc in {tried}'s jar would read none of this session's lines: {:?}",
                log(&tried)
            );
            let mut patience = crate::patience::Patience::new("the start to land");
            while !app.apply_handover_starts() {
                patience.tick(String::new);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            app.flush_events();
            app.apply_earlier_events();
            assert_eq!(app.state.session_name.as_deref(), Some("SHARED"));
            let held = |what: &str| {
                app.state
                    .events
                    .iter()
                    .filter(|e| e.text.contains(what))
                    .count()
            };
            for what in [
                "this session's first line",
                &format!("goes by {tried}"),
                "can't detach",
            ] {
                assert_eq!(held(what), 1, "{what:?} held {} times", held(what));
            }
            assert_eq!(
                held("the other session's line"),
                0,
                "another session's line held"
            );
            let shared = log("SHARED");
            for what in [
                "the other session's line",
                &format!("goes by {tried}"),
                &format!("starting {tried}'s own jar"),
                "can't detach",
            ] {
                assert!(
                    shared.contains(what),
                    "{what:?} isn't in SHARED.log: {shared:?}"
                );
            }
            assert_eq!(
                shared.matches("this session's first line").count(),
                1,
                "{shared:?}"
            );
            assert!(
                !events.join(format!("{tried}.log")).exists(),
                "a log for {tried}, which no session goes by: {:?}",
                log(&tried)
            );
        });
    }

    /// `:name` with the name the session goes by already is no rename, and
    /// isn't refused for a saved session going by it too.
    #[test]
    fn a_name_the_session_goes_by_is_no_rename_to_refuse() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.sessions_dir = Some(tmp.path().join("sessions"));
            app.state.session_name = Some("SAME_NAME".into());
            let mut older = app.build_manifest();
            older.id += 1;
            older.pid = None;
            crate::state::sessions::save_session(&older).unwrap();
            app.name_session("SAME_NAME".into());
            let flash = app.flash_text().unwrap_or_default().to_string();
            assert!(
                !flash.contains("saved session"),
                "the name it goes by refused: {flash}"
            );
            assert_eq!(app.state.session_name.as_deref(), Some("SAME_NAME"));
        });
    }

    /// #1743's done-when: `:name` refuses a name a saved session no spyc
    /// runs goes by, which `spyc -r` restores under it, and says so.
    #[test]
    fn a_name_a_saved_session_goes_by_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.sessions_dir = Some(tmp.path().join("sessions"));
            app.state.session_name = Some("ANISE".into());
            let mut other = app.build_manifest();
            other.id += 1;
            other.name = "SAVED_NAME".into();
            other.pid = None;
            crate::state::sessions::save_session(&other).unwrap();
            app.name_session("SAVED_NAME".into());
            assert_eq!(
                app.state.session_name.as_deref(),
                Some("ANISE"),
                "renamed to a saved session's name"
            );
            let flash = app.flash_text().unwrap_or_default();
            assert!(flash.contains("a saved session"), "{flash}");
        });
    }

    /// #1379: a name the session's socket couldn't be bound at is refused when
    /// it's given, as `:name` and a click on the session's name give it, and
    /// the session keeps the name it had: `^d` would otherwise start its jar at
    /// a path no socket can have.
    #[test]
    fn a_name_whose_session_socket_would_not_fit_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.sessions_dir = Some(tmp.path().join("sessions"));
            app.state.session_name = Some("ANISE".into());
            // Longer than any `sun_path` holds, wherever the sessions are.
            app.name_session("A".repeat(120));
            assert_eq!(
                app.state.session_name.as_deref(),
                Some("ANISE"),
                "renamed to a name no socket can be bound at"
            );
            let flash = app.flash_text().unwrap_or_default();
            assert!(flash.contains("too long"), "{flash}");
            app.name_session("GENERAL_WORK".into());
            assert_eq!(app.state.session_name.as_deref(), Some("GENERAL_WORK"));
        });
    }

    /// A place for jars in `dir` whose jar stops at its `lock-taken` pause
    /// point, its lock taken and its socket unbound, which nothing here lets
    /// it pass: it never answers. Its pid goes to `dir/jar-pid`. The
    /// sessions' directory.
    fn held_jars_in(app: &mut App, dir: &std::path::Path) -> std::path::PathBuf {
        use crate::fork_lock::Fork as _;
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.join("lock-taken"))
                .fork_status()
                .unwrap()
                .success()
        );
        let held = dir.join("held-jar");
        crate::fork_lock::write_program(
            &held,
            format!(
                "#!/bin/sh\necho $$ > '{d}/jar-pid'\nSPYC_JAR_PAUSE=lock-taken SPYC_JAR_PAUSE_DIR='{d}' exec '{jar}' \"$@\"\n",
                d = dir.display(),
                jar = crate::pane::jar::test_dir::built_jar().display()
            ),
        )
        .unwrap();
        let place = crate::pane::jar::Place {
            binary: held,
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: std::time::Duration::from_secs(1),
            repaint_hold: std::time::Duration::from_secs(1),
        };
        let sessions = place.prepare_sessions().unwrap();
        app.runtime.jar_place = Some(place);
        sessions
    }

    /// Land `^d`'s start until it ends, or until `slow` and it has said
    /// its jar hasn't answered.
    fn land_starts(app: &mut App, slow: bool) {
        let mut patience = crate::patience::Patience::new("the ^d's start to land");
        while app.runtime.handover_state.starting && !(slow && app.runtime.handover_state.slow) {
            app.apply_handover_starts();
            patience.tick(String::new);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// `^d` pressed while `^d`'s start runs.
    fn ctrl_d_again(app: &mut App) {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(app.input_held_for_handover(Some(&ctrl_d)));
    }

    /// At `^d`, the session's name holds a crash's leftovers, a socket nothing
    /// listens at, with a lock file nothing holds or with none. `^d` starts its
    /// jar there, never refusing as can't tell; held at `lock-taken`, that jar
    /// then hasn't answered, and `^d` again stops it.
    fn detach_at_a_dead_socket(lock_file: bool) {
        let tmp = tempfile::Builder::new()
            .prefix("dd")
            .tempdir_in("/tmp")
            .unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let socket = held_jars_in(&mut app, tmp.path()).join("CRASH_NAME.sock");
            crate::pane::jar::test_dir::dead_socket(&socket);
            if lock_file {
                std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
            }
            app.state.session_name = Some("CRASH_NAME".into());
            app.prepare_handover();
            assert!(
                app.runtime.handover_state.starting,
                "no start: {:?}",
                app.flash_text()
            );
            land_starts(&mut app, true);
            let started = app.runtime.handover_state.starting;
            let shown = app.flash_text().unwrap_or_default().to_string();
            if started {
                ctrl_d_again(&mut app);
                land_starts(&mut app, false);
            }
            assert!(
                started && shown.contains("CRASH_NAME's jar hasn't answered"),
                "a ^d at a dead socket (its lock file there: {lock_file}) didn't start its jar: {shown:?}"
            );
        });
    }

    #[test]
    fn a_detach_at_a_dead_socket_with_no_lock_file_starts_its_jar() {
        detach_at_a_dead_socket(false);
    }

    #[test]
    fn a_detach_at_a_dead_socket_whose_lock_is_free_starts_its_jar() {
        detach_at_a_dead_socket(true);
    }

    /// A `^d` that can't tell who holds its session's name stays under that
    /// name and says so, naming the socket; it takes no other name, which only
    /// another session's jar there does. Here a socket with no lock file beside
    /// it, something listening there, turns a connection away with `EACCES`.
    #[test]
    fn a_detach_that_cant_tell_who_holds_its_name_stays_under_it() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::Builder::new()
            .prefix("dc")
            .tempdir_in("/tmp")
            .unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let socket = held_jars_in(&mut app, tmp.path()).join("UNSURE_NAME.sock");
            let _listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
            app.state.session_name = Some("UNSURE_NAME".into());
            app.prepare_handover();
            land_starts(&mut app, true);
            if app.runtime.handover_state.starting {
                ctrl_d_again(&mut app);
                land_starts(&mut app, false);
            }
            let shown = app.flash_text().unwrap_or_default().to_string();
            assert!(
                shown.contains("can't tell who holds UNSURE_NAME")
                    && shown.contains(&socket.display().to_string()),
                "a ^d that couldn't tell who holds its name didn't say so, naming the socket: {shown:?}"
            );
            assert_eq!(
                app.state.session_name.as_deref(),
                Some("UNSURE_NAME"),
                "a ^d that couldn't tell who holds its name took another"
            );
            assert!(!app.state.should_quit, "a ^d that couldn't tell left");
        });
    }

    /// At `^d`, with its start's own worker and notes, the jar never answers;
    /// the status line says so and how to stop; `^d` again stops the wait, the
    /// worker ends that jar by its pid, and the `^d` stays, saying so. The stop
    /// an earlier `^d` left set stops nothing.
    #[test]
    fn a_detach_whose_jar_never_answers_is_stopped_by_ctrl_d_again() {
        let tmp = tempfile::Builder::new()
            .prefix("dw")
            .tempdir_in("/tmp")
            .unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            held_jars_in(&mut app, tmp.path());
            app.state.session_name = Some("SLOW_NAME".into());
            app.runtime.handover_state.stop =
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            app.prepare_handover();
            assert!(
                app.runtime.handover_state.starting,
                "no start: {:?}",
                app.flash_text()
            );
            land_starts(&mut app, true);
            let shown = app.flash_text().unwrap_or_default().to_string();
            assert!(
                app.runtime.handover_state.starting && app.runtime.handover_state.slow,
                "the start ended before it said its jar hadn't answered: {shown:?}"
            );
            assert!(shown.contains("^d again stops waiting"), "{shown:?}");
            let jar: u32 = std::fs::read_to_string(tmp.path().join("jar-pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            ctrl_d_again(&mut app);
            land_starts(&mut app, false);
            let shown = app.flash_text().unwrap_or_default().to_string();
            assert!(
                shown.contains("stopped waiting for SLOW_NAME's jar")
                    && shown.contains(&format!("pid {jar}")),
                "the ^d didn't say it stopped, and which jar: {shown:?}"
            );
            assert!(
                !crate::proc_group::alive(jar),
                "the ^d's jar {jar} runs on after the stop"
            );
            assert!(!app.state.should_quit, "a stopped ^d left");
            assert_eq!(app.state.session_name.as_deref(), Some("SLOW_NAME"));
        });
    }
}
