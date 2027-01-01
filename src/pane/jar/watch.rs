//! A starting tab's stand-in, as the worker starting it sees it ([`Watch`]):
//! whether the tab still wants what's being started, what the start has done
//! and found so far, which the stand-in reads if the start fails, and lines
//! for the tab's screen.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use super::steps::Steps;

/// What a starting tab's stand-in and the worker starting it share.
#[derive(Debug, Default)]
pub(super) struct Starting {
    /// The jar whose program the restart has sent a kill.
    told_to_end: std::sync::OnceLock<PathBuf>,
    /// A restore's save says a kill went to the program, its end unseen.
    told_before: std::sync::atomic::AtomicBool,
    /// The program the restart was to end first and never saw end (#2025).
    unended: std::sync::OnceLock<super::JarProcess>,
    /// The start found the tab's earlier program ended (#1851).
    looked: std::sync::atomic::AtomicBool,
    /// The program has ended, and the start waits for its jar to go
    /// ([`Watch::waits_for_its_jar`]).
    jar_goes: std::sync::atomic::AtomicBool,
    /// The program's exit was seen ([`Watch::saw_exit`]).
    exited: std::sync::atomic::AtomicBool,
    /// spyc is ending as a crash does ([`Watch::leave`]).
    left: std::sync::atomic::AtomicBool,
    /// Whether the program wants pastes marked, as the pane this start
    /// replaces knew.
    pastes_marked: std::sync::OnceLock<bool>,
    /// The size a program taken back keeps, when it has it.
    may_keep: std::sync::OnceLock<(u16, u16)>,
    /// What the start is doing. The worker holds these alone, so that a step
    /// under way keeps no closed tab's start going.
    steps: Arc<Steps>,
}

impl Drop for Starting {
    /// The tab no longer wants its start: one that waits for its host ends now.
    fn drop(&mut self) {
        crate::remote::ssh::hosts().look_again();
    }
}

/// A starting tab's stand-in, as the worker starting it sees it: whether the
/// tab still wants what's being started, and lines to add to its screen.
#[derive(Clone, Debug)]
pub struct Watch {
    pub(super) notes: mpsc::Sender<Vec<u8>>,
    pub(super) tab: std::sync::Weak<Starting>,
}

impl Watch {
    /// Whether the tab's stand-in is still there: a tab closed or restarted
    /// meanwhile wants nothing. Asked of a start spyc has left
    /// ([`Self::leave`]), it never returns: only a start's worker asks.
    pub fn wanted(&self) -> bool {
        let Some(tab) = self.tab.upgrade() else {
            return false;
        };
        // SPYC-TRAP(panic-severs-jars): "no" would have the start end the jar
        // it started, "yes" would have a restart send its kill.
        while tab.left.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::park();
        }
        true
    }

    /// Whether the tab's stand-in is still there, asked without waiting.
    pub fn tab_stands(&self) -> bool {
        self.tab.strong_count() > 0
    }

    /// Give up a jar's message this thread is partway through once the tab is
    /// no longer wanted, until what this returns drops: a jar that stopped in
    /// one would hold a closed tab's start, and the quit that waits for it, for
    /// up to an hour (#2588).
    pub(super) fn reads_while_wanted(&self) -> spyc_jar::client::rest::Asking {
        let watch = self.clone();
        spyc_jar::client::rest::while_wanted(move || watch.wanted())
    }

    /// Have this thread wait for no `ssh` once the tab has closed, until what
    /// this returns drops (`remote::given_up`). It asks without waiting: what a
    /// start that spyc left holds here is every tab's of that host.
    pub(super) fn waits_while_open(&self) -> spyc_jar::client::rest::Asking {
        let watch = self.clone();
        spyc_jar::client::rest::while_wanted(move || watch.tab_stands())
    }

    /// Leave the start where it stands, as a crash of spyc does (#2556): its
    /// worker stops at its next look, and the stand-in's drop is no close of
    /// its tab. For a spyc about to exit, whose exit ends the worker.
    pub fn leave(&self) {
        if let Some(tab) = self.tab.upgrade() {
            tab.left.store(true, std::sync::atomic::Ordering::Release);
            std::mem::forget(tab);
        }
    }

    /// Keep whether the program wants pastes marked, when the pane this start
    /// replaces knew: the jar may no longer hold where it said so (#2607).
    pub fn knew_pastes_marked(&self, marked: Option<bool>) {
        if let (Some(tab), Some(marked)) = (self.tab.upgrade(), marked) {
            let _ = tab.pastes_marked.set(marked);
        }
    }

    /// What [`Self::knew_pastes_marked`] kept.
    pub fn pastes_marked(&self) -> Option<bool> {
        self.tab.upgrade()?.pastes_marked.get().copied()
    }

    /// A program taken back that has this size, not its tab's, keeps it until
    /// the tab knows what it runs: a shell's agent under its strip.
    pub fn may_keep(&self, size: (u16, u16)) {
        if let Some(tab) = self.tab.upgrade() {
            let _ = tab.may_keep.set(size);
        }
    }

    /// Whether a program of `size` was to keep it ([`Self::may_keep`]).
    pub fn keeps(&self, size: (u16, u16)) -> bool {
        (self.tab.upgrade()).is_some_and(|tab| tab.may_keep.get() == Some(&size))
    }

    /// The size a program at `had` whose tab has `size` is taken back at.
    pub(super) fn taken_back_at(&self, had: (u16, u16), size: (u16, u16)) -> (u16, u16) {
        if self.keeps(had) { had } else { size }
    }

    /// This watch, adding nothing to the stand-in's screen.
    #[must_use]
    pub fn unsaid(self) -> Self {
        Self {
            notes: mpsc::channel().0,
            tab: self.tab,
        }
    }

    /// Whether `other` watches the same start: a stand-in's `Starting` is
    /// its start's identity, in memory only, so a landing lands only on the
    /// stand-in of the start that launched it (#1792).
    pub fn same_start(&self, other: &Self) -> bool {
        std::sync::Weak::ptr_eq(&self.tab, &other.tab)
    }

    /// The program in the jar at `socket` has been sent a kill: by this
    /// restart, or by one before it whose end wasn't seen (#1792).
    pub fn told_to_end(&self, socket: &std::path::Path) {
        if let Some(tab) = self.tab.upgrade() {
            let _ = tab.told_to_end.set(socket.to_path_buf());
        }
    }

    /// The jar whose program the restart has sent a kill, once it has.
    pub fn told_to_end_at(&self) -> Option<PathBuf> {
        self.tab
            .upgrade()
            .and_then(|tab| tab.told_to_end.get().cloned())
    }

    /// The restart stopped at `program`, which it was to end first: its end
    /// wasn't seen, so nothing was started (#2025).
    pub fn end_unseen(&self, program: super::JarProcess) {
        if let Some(tab) = self.tab.upgrade() {
            let _ = tab.unended.set(program);
        }
    }

    /// The program the restart was to end first and never saw end.
    pub fn unended(&self) -> Option<super::JarProcess> {
        self.tab
            .upgrade()
            .and_then(|tab| tab.unended.get().copied())
    }

    /// The start found that the program its tab had has ended, or that it had
    /// none: whatever stops the start from here, that stays so (#1851).
    pub fn found_ended(&self) {
        if let Some(tab) = self.tab.upgrade() {
            tab.looked.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// The exit of the program its tab had was seen, so that program's jar,
    /// which may linger, holds none (#2532).
    pub fn saw_exit(&self) {
        self.found_ended();
        if let Some(tab) = self.tab.upgrade() {
            tab.exited.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// Whether it was.
    pub fn has_seen_exit(&self) -> bool {
        self.tab
            .upgrade()
            .is_some_and(|tab| tab.exited.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Whether the start found that.
    pub fn has_found_ended(&self) -> bool {
        self.tab
            .upgrade()
            .is_some_and(|tab| tab.looked.load(std::sync::atomic::Ordering::Acquire))
    }

    /// The program this start was to take back has ended, and the start goes
    /// ahead once its jar has gone. What that program left may still run, so
    /// this doesn't say [`Self::found_ended`].
    pub fn waits_for_its_jar(&self) {
        if let Some(tab) = self.tab.upgrade() {
            tab.jar_goes
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// Whether it waits so, or has.
    pub fn has_waited_for_its_jar(&self) -> bool {
        self.tab
            .upgrade()
            .is_some_and(|tab| tab.jar_goes.load(std::sync::atomic::Ordering::Acquire))
    }

    /// The restored tab's save says a kill went to its program, its end
    /// unseen (#1792).
    pub fn told_before(&self) {
        if let Some(tab) = self.tab.upgrade() {
            tab.told_before
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// Whether a kill went to the tab's program, its end unseen, as the
    /// restart or the restored tab's save says: what the start says of the
    /// program never says it still runs.
    pub fn told(&self) -> bool {
        self.told_to_end_at().is_some()
            || self
                .tab
                .upgrade()
                .is_some_and(|tab| tab.told_before.load(std::sync::atomic::Ordering::Acquire))
    }

    /// What the start is doing, for its tab to show; once the tab has closed,
    /// steps that nobody reads.
    pub fn steps(&self) -> Arc<Steps> {
        (self.tab.upgrade()).map_or_else(Arc::default, |tab| Arc::clone(&tab.steps))
    }

    /// Add `line` to the stand-in's screen.
    pub fn say(&self, line: &str) {
        let line_there = super::as_screen(&format!("\n{line}")).into_bytes();
        if self.notes.send(line_there).is_ok() {
            self.steps().say(line);
        }
    }
}
