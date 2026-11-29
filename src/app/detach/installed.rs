//! What version the spyc installed where this one runs from is, for
//! `:upgrade` (H4, #1439): an install is another file, which needn't be a
//! newer spyc. Its version is learned by running it (`--version`) on a
//! worker, once per file, never on the loop. An install older than this
//! spyc, or one whose version can't be learned, is moved to only once the
//! user says `y` here, or has said so to `spyc attach`. One that doesn't say
//! within the bound is neither: that `:upgrade` is refused saying so, and
//! nothing is kept of it, so the next one asks again.

use std::time::Duration;

use super::BinaryStamp;
use crate::app::landing::{Landing, spawn_worker};
use crate::app::{App, Mode, Prompt, PromptKind, Wake};
use crate::build_order::{self, Unanswered};

/// A file's version as its run said it, or why it said none.
type Said = Result<String, Unanswered>;

/// What this spyc knows of the installed spyc's version.
#[derive(Default)]
pub(in crate::app) struct InstalledVersion {
    /// Each worker's answer.
    landed: Landing<(BinaryStamp, Said)>,
    /// The newest answer, and the file it is for: never a late one.
    known: Option<(BinaryStamp, Said)>,
    /// A late answer, for the `:upgrade` that waited on it to say so; held
    /// only while that runs, in the pass that landed it.
    late: Option<(BinaryStamp, Said)>,
    /// The file a worker is asking now.
    asking: Option<BinaryStamp>,
    /// The user agreed to move to an older install, or one of no known
    /// version: the next `:upgrade` goes ahead without asking.
    pub(super) agreed: bool,
}

/// How the install stands to this spyc, for `:upgrade`.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// Its version is being learned; `:upgrade` goes on once it lands.
    Learning,
    /// Newer, or the same version: as an install always was.
    NotOlder,
    /// Older, at this version.
    Older(String),
    /// Its version can't be learned, and why.
    Untold(String),
    /// It didn't say within the bound: what it would have said is unknown.
    Late(Duration),
}

/// How a file that said `said` stands to this spyc.
fn standing(said: &Said) -> Standing {
    match said {
        Ok(version) if build_order::older_than_this(version) => Standing::Older(version.clone()),
        Ok(_) => Standing::NotOlder,
        Err(Unanswered::Late(wait)) => Standing::Late(*wait),
        Err(Unanswered::Failed(why)) => Standing::Untold(why.clone()),
    }
}

impl App {
    /// How the install `now` stands to this spyc: known, or learned on a
    /// worker, whose landing asks for `:upgrade` again.
    pub(super) fn install_standing(&mut self, now: &BinaryStamp) -> Standing {
        if let Some((stamp, said)) = &self.runtime.installed.known
            && stamp == now
        {
            return standing(said);
        }
        if let Some((stamp, said)) = self.runtime.installed.late.take()
            && &stamp == now
        {
            return standing(&said);
        }
        if self.runtime.installed.asking.as_ref() != Some(now) {
            self.runtime.installed.asking = Some(now.clone());
            let sender = self
                .runtime
                .installed
                .landed
                .sender_waking(self.loop_waker(Wake::PaneStart));
            let (stamp, path) = (now.clone(), now.path().to_path_buf());
            let stopped = now.clone();
            spawn_worker(
                sender,
                move || {
                    let said = build_order::version_of_binary(&path, build_order::VERSION_WAIT);
                    (stamp, said)
                },
                move |why| (stopped, Err(Unanswered::Failed(why))),
            );
        }
        Standing::Learning
    }

    /// The installed versions learned, and the `:upgrade` that waited on
    /// them run now. Whether there is anything to draw.
    pub(crate) fn apply_installed_versions(&mut self) -> bool {
        let ours = &mut self.runtime.installed;
        let mut waited = false;
        for (stamp, said) in ours.landed.drain() {
            if ours.asking.as_ref() == Some(&stamp) {
                ours.asking = None;
                waited = true;
            }
            if matches!(said, Err(Unanswered::Late(_))) {
                ours.late = Some((stamp, said));
            } else {
                ours.known = Some((stamp, said));
            }
        }
        if waited {
            self.upgrade();
        }
        // A late answer serves only the `:upgrade` that waited on it, run
        // just above; one that stopped before asking leaves nothing behind.
        self.runtime.installed.late = None;
        waited
    }

    /// Ask before `:upgrade` moves to an install at `at` that isn't newer:
    /// `n` by default.
    pub(super) fn ask_upgrade_to(&mut self, at: &std::path::Path, standing: &Standing) {
        let this = build_order::this_version();
        let what = match standing {
            Standing::Older(version) => format!(
                "the spyc installed at {} is older ({version}) than this one ({this})",
                at.display()
            ),
            Standing::Untold(why) => format!(
                "the spyc installed at {} says no version ({why})",
                at.display()
            ),
            Standing::Learning | Standing::NotOlder | Standing::Late(_) => return,
        };
        self.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::UpgradeToOlder,
            format!("upgrade: {what}; switch to it? [y/N] "),
        ));
    }

    /// The answer to [`Self::ask_upgrade_to`]: `y` upgrades, anything else
    /// stays.
    pub(in crate::app) fn handle_upgrade_to_older_key(
        &mut self,
        key: crossterm::event::KeyEvent,
    ) -> Vec<crate::app::Effect> {
        use crossterm::event::KeyCode;
        self.state.mode = Mode::Normal;
        if matches!(key.code, KeyCode::Char('y' | 'Y')) {
            self.runtime.installed.agreed = true;
            self.runtime.upgrade_pending = true;
        } else {
            self.state.flash_info(format!(
                "upgrade: staying on spyc {}",
                build_order::this_version()
            ));
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_is_older_only_by_its_version() {
        assert_eq!(
            standing(&Ok("0.0.1".into())),
            Standing::Older("0.0.1".into())
        );
        assert_eq!(standing(&Ok("999.0.0".into())), Standing::NotOlder);
        assert_eq!(
            standing(&Ok(build_order::this_version().into())),
            Standing::NotOlder,
            "another build of this version is as an install always was"
        );
        assert_eq!(
            standing(&Err(Unanswered::Failed("why".into()))),
            Standing::Untold("why".into())
        );
        let wait = std::time::Duration::from_secs(30);
        assert_eq!(standing(&Err(Unanswered::Late(wait))), Standing::Late(wait));
    }
}
