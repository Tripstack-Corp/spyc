//! A pane's jar, asked for: [`Spec`], which a start's worker builds with
//! [`spec_for`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{JarProcess, NoJarToTake, Place, Watch, held};
use crate::pane::earlier::Earlier;

/// The jar for the tab `tab`, for a worker: the store's check of the first
/// jar may still be running. In `place`, or this user's when `None`, and an
/// error when there's no jar to start ([`NoUsableJar`](super::NoUsableJar))
/// or nowhere to put one. `restoring` is the saved tab a restore opens,
/// whose jar, still running, is taken back.
pub fn spec_for(
    place: Option<Place>,
    tab: &str,
    restoring: Option<&crate::state::sessions::SavedTab>,
) -> anyhow::Result<Spec> {
    let place = match place {
        Some(place) => place,
        None => Place::for_this_user()?,
    };
    Ok(spec_in(place, tab, restoring))
}

fn spec_in(place: Place, tab: &str, restoring: Option<&crate::state::sessions::SavedTab>) -> Spec {
    let spec = Spec {
        place,
        name: tab.to_string(),
        adopt: None,
        adopt_process: None,
        retake: false,
        only_back: false,
        after_quit: None,
        replay_from: None,
        exit_linger: None,
        watch: None,
        info: Vec::new(),
    };
    match restoring {
        Some(saved) => spec.restoring(saved),
        None => spec,
    }
}

/// Why a take-back found no jar where `spec` names one: [`NoJarToTake`], read
/// on the start's worker from what its record names.
pub(super) fn no_jar_to_take(spec: &Spec) -> anyhow::Error {
    match spec.adopt.as_deref() {
        Some(socket) => NoJarToTake::found(socket, spec.adopt_process).into(),
        None => anyhow::anyhow!("a take-back named no jar to take"),
    }
}

/// The jar a restored tab takes back: at the socket `saved` names, or else
/// at `own`, its own name's, and the process it names. A save taken mid-start
/// names the jar that start replaced, so the start's own, at the tab's name's
/// socket, is taken back first while it runs (#1869).
pub fn jar_of(
    saved: &crate::state::sessions::SavedTab,
    own: PathBuf,
) -> (PathBuf, Option<JarProcess>) {
    if caught_starting(saved, &own) {
        return (own, None);
    }
    match &saved.jar_socket {
        Some(socket) => (socket.clone(), saved.jar_process),
        None => (own, None),
    }
}

/// A pane's jar, asked for: where, and the tab's id, which names its socket.
/// A tab's jar that still runs when the tab starts again is waited for, as a
/// restart's ends a moment after its program; one that goes on running (its
/// spyc crashed) keeps the tab from opening, so its program never runs twice.
pub struct Spec {
    pub place: Place,
    pub name: String,
    /// A restored tab's: the socket its jar was at, whose jar, still running,
    /// it takes back rather than start its program again.
    pub adopt: Option<PathBuf>,
    /// That jar as a process, when the record names it.
    pub adopt_process: Option<JarProcess>,
    /// A live tab's whose jar ended its lease: its jar is taken back, or the
    /// tab ends, its program never started afresh.
    pub retake: bool,
    /// A restored tab whose program a restore never starts again: with its jar
    /// gone, the start fails. It waits for its jar as any restored tab does.
    pub only_back: bool,
    /// A session's restore: a jar it finds whose program a signal such as a
    /// quit's ended goes, and the tab starts again (#2480) where
    /// [`AfterQuit::starts_again`] says so, once what the program its save names
    /// left has ended too. Any other take-back, such as an orphan's (#2131),
    /// shows how its program ended.
    pub after_quit: Option<AfterQuit>,
    /// A lapsed capture's or task's: the jar offset its host had read to,
    /// from which the replay starts rather than at the jar's oldest byte, so
    /// what it already shows isn't shown twice.
    pub replay_from: Option<u64>,
    /// How long the jar keeps its program's output and exit for an owner
    /// that isn't there (`spyc_jar::cli::Start::exit_linger`).
    pub exit_linger: Option<Duration>,
    /// The starting tab's stand-in: a jar taken back is waited for only
    /// while the tab wants it, and says on its screen what it waits for.
    pub watch: Option<Watch>,
    /// What the jar holds, as [`Signals::tell`](super::Signals::tell) would
    /// tell it, said in its start: the jar knows it before its program can
    /// run, so a spyc that ends before telling it leaves it named (#2230).
    pub info: spyc_jar::cli::Info,
}

/// What a session's restore goes by where the jar it finds has only its program's
/// end.
#[derive(Debug, Clone, Copy)]
pub struct AfterQuit {
    /// The tab's program, as its save says.
    pub saved: Earlier,
    /// The tab is a shell's or an agent's, which starts again after a signal
    /// that no quit sent too (#2788).
    pub untold_too: bool,
}

impl AfterQuit {
    /// Whether the tab starts again after a signal such as a quit's: a command
    /// only where the save says that it was told to end.
    pub const fn starts_again(self) -> bool {
        self.untold_too || self.saved.told()
    }
}

/// Whether `saved` was taken as its tab's jar started, and the jar at `own`,
/// the socket of the tab's own name, may still hold the program: such a save
/// names the jar that start replaced, or none (#1869).
pub fn caught_starting(saved: &crate::state::sessions::SavedTab, own: &Path) -> bool {
    use crate::state::sessions::SavedProgramState as State;
    matches!(saved.program_state, State::Starting | State::StartingTold)
        && held(Some(own), None).is_some()
}

impl Spec {
    /// This spec for a restored tab, whose jar is [`jar_of`] `saved`'s.
    #[must_use]
    pub fn restoring(mut self, saved: &crate::state::sessions::SavedTab) -> Self {
        let (socket, process) = jar_of(saved, self.place.socket(&self.name));
        self.adopt = Some(socket);
        self.adopt_process = process;
        self
    }

    /// This spec for a live tab whose jar at `socket` ended its lease, or a
    /// detached one whose jar couldn't be reached; `process`, that jar.
    #[must_use]
    pub fn retaking(mut self, socket: PathBuf, process: Option<JarProcess>) -> Self {
        self.adopt = Some(socket);
        self.adopt_process = process;
        self.retake = true;
        self
    }

    /// This spec for a session's restore, `saved` what its save says, or for any
    /// other start.
    #[must_use]
    pub const fn after_a_quit(mut self, saved: Option<AfterQuit>) -> Self {
        self.after_quit = saved;
        self
    }

    /// This spec for a lapsed capture or task whose host had read its jar's
    /// output up to `offset`.
    #[must_use]
    pub const fn replaying_from(mut self, offset: Option<u64>) -> Self {
        self.replay_from = offset;
        self
    }

    /// This spec for the tab whose stand-in `watch` watches.
    #[must_use]
    pub fn watched(mut self, watch: Option<Watch>) -> Self {
        self.watch = watch;
        self
    }
}
