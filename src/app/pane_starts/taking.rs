//! What a tab's start does for its jar, as its worker carries it out: start
//! one, end the program in the one a restart replaces, or take one back; and
//! what that says of the jar asked first.

use std::path::{Path, PathBuf};

use super::still_there::jar_there;
use crate::pane::Pane;
use crate::pane::earlier::Earlier;
use crate::pane::jar;
use crate::state::sessions::SavedTab;

/// What a worker does for a tab's jar.
pub(super) enum Taking {
    /// Start one, or take a restored tab's back, once the program a restart
    /// replaces has ended in its jar at `replacing`.
    Start {
        restoring: Option<Box<SavedTab>>,
        /// `restoring`'s program is taken back or nothing is started
        /// (`Record::TakingBack`).
        back_only: bool,
        /// Set when `restoring` is a session's (`Record::Restoring`), whose
        /// quit may have ended its program: that program, as its save says.
        after_quit: Option<Earlier>,
        replacing: Option<PathBuf>,
        /// The process of the jar at `replacing`, when known.
        replacing_process: Option<jar::JarProcess>,
        /// The replaced tab's own connection to the jar at `replacing`.
        own: Option<jar::OwnLink>,
        /// The jar of the tab a restart replaces, gone, and what the tab
        /// knew of its program (`Record::Lost`).
        lost: Option<Box<(PathBuf, jar::JarFacts)>>,
    },
    /// End the program in the jar at this socket, then start the tab's on a
    /// PTY of spyc's: a restart with jars off.
    Native(PathBuf, Option<jar::JarProcess>, Option<jar::OwnLink>),
    /// Take back the jar at this socket, which ended the tab's lease or
    /// couldn't be reached; and whether its program wants pastes marked, when
    /// the tab knew.
    Retake(PathBuf, Option<jar::JarProcess>, Option<bool>),
}

impl Taking {
    /// The jar this start asks first.
    pub(super) fn socket(&self) -> Option<&Path> {
        match self {
            Self::Start {
                restoring,
                replacing,
                ..
            } => replacing
                .as_deref()
                .or_else(|| restoring.as_ref()?.jar_socket.as_deref()),
            Self::Native(socket, ..) | Self::Retake(socket, ..) => Some(socket),
        }
    }

    /// Whether this takes a program back, or starts nothing.
    pub(super) const fn only_takes_back(&self) -> bool {
        match self {
            Self::Start { back_only, .. } => *back_only,
            Self::Native(..) => false,
            Self::Retake(..) => true,
        }
    }

    /// The saved tab this start restores, no restart's.
    pub(super) fn restored(&self) -> Option<&SavedTab> {
        match self {
            Self::Start {
                restoring,
                replacing: None,
                ..
            } => restoring.as_deref(),
            _ => None,
        }
    }

    /// The replaced tab's own connection to the jar this start ends first.
    pub(super) const fn own(&self) -> Option<&jar::OwnLink> {
        match self {
            Self::Start { own, .. } | Self::Native(_, _, own) => own.as_ref(),
            Self::Retake(..) => None,
        }
    }

    /// Hand that connection to this start (`jar::OwnLink::hand_over`), whose
    /// `stand_in` knows whether the program is another spyc's.
    pub(super) fn hand_over(&mut self, stand_in: &mut Pane) {
        #[cfg(test)]
        if matches!(self, Self::Native(..)) {
            crate::app::harness_tests::jarless_guard::check();
        }
        let restores = matches!(
            self,
            Self::Start {
                restoring: Some(_),
                replacing: None,
                ..
            }
        );
        if !restores {
            stand_in.is_for_a_start();
        }
        if let Self::Start { own: Some(own), .. } | Self::Native(_, _, Some(own)) = self {
            own.hand_over();
        }
    }

    /// That jar as a process, when known.
    pub(super) fn process(&self) -> Option<jar::JarProcess> {
        match self {
            Self::Start {
                restoring,
                replacing,
                replacing_process,
                ..
            } => match replacing {
                Some(_) => *replacing_process,
                None => restoring.as_ref()?.jar_process,
            },
            Self::Native(_, process, _) | Self::Retake(_, process, _) => *process,
        }
    }

    /// The jar a refusal tells of, as a process: [`Self::process`], or the
    /// one a restart replaces that has gone, since a process that runs no
    /// more is the fact that its jar ended (#2061). For what a tab says only:
    /// a start that goes ahead has a jar of its own, which that never names.
    pub(super) fn last_process(&self) -> Option<jar::JarProcess> {
        let gone = match self {
            Self::Start {
                restoring: None,
                replacing: None,
                replacing_process,
                lost,
                ..
            } => replacing_process.or_else(|| lost.as_ref().and_then(|l| l.1.process)),
            _ => None,
        };
        self.process()
            .or(gone)
            .or_else(|| self.own().and_then(jar::OwnLink::jar_process))
    }

    /// The program this start looks for: a restored tab's, as its save names
    /// it, else what the tab named before the start replaced it, read, never
    /// written (`earlier`, or `replaced`, what it knew of its jar).
    pub(super) fn program(
        &self,
        earlier: Earlier,
        replaced: Option<jar::JarFacts>,
    ) -> Option<jar::JarProcess> {
        match (self, earlier) {
            (
                Self::Start {
                    restoring: Some(saved),
                    replacing: None,
                    ..
                },
                _,
            ) => saved.jar_program,
            (_, Earlier::Ran { program, .. }) => Some(program),
            _ => replaced.and_then(|f| f.looks_for()),
        }
    }

    /// Whether this takes a jar back rather than start a program: a retake,
    /// or a restored tab whose saved jar is still there, or whose own is,
    /// `tab`'s in `place` (this user's when `None`), for a save taken as that
    /// jar started (#2586).
    pub(super) fn takes_back(&self, tab: &str, place: Option<&jar::Place>) -> bool {
        match self {
            Self::Start {
                restoring: Some(saved),
                replacing: None,
                ..
            } => jar_there(saved, tab, place),
            Self::Start { .. } | Self::Native(..) => false,
            Self::Retake(..) => true,
        }
    }

    /// What the tab's stand-in says meanwhile.
    pub(super) const fn note(&self) -> &'static str {
        match self {
            Self::Start {
                replacing: Some(_), ..
            }
            | Self::Native(..) => "Ending this tab's program in its jar, then starting it again…",
            Self::Start {
                restoring: Some(_), ..
            }
            | Self::Retake(..) => "Taking this tab's program back from its jar…",
            Self::Start { .. } => "Starting this tab's jar…",
        }
    }
}

/// Dropped as a start ends, however it does. The exit of the program it was to
/// end first, once it has come over the tab's own connection, says that the
/// program ended, though the start failed before it looked (#2532): that
/// connection goes with the start, and nothing says it again. Once a kill has
/// gone, the tab says that instead (#1792).
pub(super) struct SeesItsExit<'a>(pub(super) &'a Taking, pub(super) &'a jar::Watch);

impl Drop for SeesItsExit<'_> {
    fn drop(&mut self) {
        let Self(taking, watch) = self;
        let Some(own) = taking.own().filter(|_| watch.told_to_end_at().is_none()) else {
            return;
        };
        // A jar that has gone may have sent it only just now.
        let wait = match jar::held(taking.socket(), taking.process()) {
            Some(_) => std::time::Duration::ZERO,
            None => LAST_WORDS,
        };
        if own.saw_exit(wait) {
            watch.saw_exit();
        }
    }
}

/// How long a gone jar's exit is waited for: a bound only, since its
/// connection, closed with it, ends the wait.
const LAST_WORDS: std::time::Duration = std::time::Duration::from_secs(2);

/// What the start `watch` watches takes over from the tab it replaces, which
/// knew `replaced` of its jar at `socket` and `earlier` of its program: a
/// kill an earlier restart sent, its end unseen, which is this start's to say
/// (#1792), the program that restart never saw end (#2025), and that the tab
/// had none that may run.
pub(super) fn carry_over(
    watch: &jar::Watch,
    replaced: Option<jar::JarFacts>,
    socket: Option<&Path>,
    earlier: Earlier,
) {
    if let Some(socket) = socket.filter(|_| replaced.is_some_and(|f| f.told_to_end)) {
        watch.told_to_end(socket);
    }
    if let Some(program) = replaced.and_then(|f| f.unended()) {
        watch.end_unseen(program);
    }
    match earlier {
        Earlier::Ended => watch.saw_exit(),
        Earlier::None => watch.found_ended(),
        Earlier::Ran { .. } | Earlier::Unknown { .. } | Earlier::Starting { .. } => {}
    }
}
