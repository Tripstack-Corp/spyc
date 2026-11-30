//! What version the spyc installed where this one runs from is, for
//! `:upgrade` (H4, #1439): an install is another file, which needn't be a
//! newer spyc. Its version is learned by running it (`--version`) on a
//! worker, once per file, never on the loop. An install older than this
//! spyc, or one whose version can't be learned, is moved to only once the
//! user says `y` here, or has said so to `spyc attach`. One that doesn't say
//! its version within the bound is neither: that `:upgrade` is refused saying
//! so, and nothing is kept of it, so the next one asks again.
//!
//! The same worker asks it which session versions it reads (`spyc
//! --session-versions`, a hidden flag, H6 #1449): `^d`, `:upgrade` and
//! `:detach project` give the session to the spyc installed only once it has
//! said it reads this one's `MANIFEST_VERSION`, before anything is saved for
//! it or let go. One that didn't answer within the bound is refused that
//! once, saying so; nothing is kept of it, so the next try asks again, and
//! the bound is never taken for an answer.

use std::time::Duration;

use super::BinaryStamp;
use crate::app::landing::{Landing, spawn_worker};
use crate::app::{App, Mode, Prompt, PromptKind, Wake};
use crate::build_order::{self, Unanswered};
use crate::state::sessions::MANIFEST_VERSION;

/// A file's version as its run said it, or why it said none.
type Said = Result<String, Unanswered>;

/// What a run of the installed spyc said of itself.
#[derive(Debug, Clone)]
struct Learned {
    version: Said,
    /// The session versions it reads.
    reads: Result<Vec<u32>, Unanswered>,
}

impl Learned {
    /// Whether either answer was late: nothing is known of what it would
    /// have said, so the answer serves only the action that waited on it.
    const fn late(&self) -> bool {
        matches!(self.version, Err(Unanswered::Late(_)))
            || matches!(self.reads, Err(Unanswered::Late(_)))
    }
}

/// What waits on the installed spyc's answer, to go on once it lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum Then {
    Upgrade,
    Detach,
    /// The project asked about, by its id: never the one in view later.
    DetachProject(crate::project_id::ProjectId),
    /// The tab asked about, by its pane id, in the project it was in.
    DetachTab {
        project: crate::project_id::ProjectId,
        pane: String,
    },
}

/// Whether the spyc installed takes this session.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) enum Taker {
    /// It is being asked; what asked goes on once it answers.
    Learning,
    Takes,
    /// It can't, or couldn't be asked: why, and what to do.
    Refuses(String),
}

/// What this spyc knows of the installed spyc.
#[derive(Default)]
pub(in crate::app) struct InstalledVersion {
    /// Each worker's answer.
    landed: Landing<(BinaryStamp, Learned)>,
    /// The newest answer, and the file it is for: never a late one.
    known: Option<(BinaryStamp, Learned)>,
    /// A late answer, for the one action that waited on it to say so;
    /// never kept past it.
    late: Option<(BinaryStamp, Learned)>,
    /// The file a worker is asking now.
    asking: Option<BinaryStamp>,
    /// What waits on that answer.
    then: Vec<Then>,
    /// The user agreed to move to an older install, or one of no known
    /// version: the next `:upgrade` goes ahead without asking.
    pub(super) agreed: bool,
}

/// How the install stands to this spyc, for `:upgrade`.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// Newer, or the same version: as an install always was.
    NotOlder,
    /// Older, at this version.
    Older(String),
    /// Its version can't be learned, and why.
    Untold(String),
    /// It didn't say within the bound: what it would have said is unknown.
    Late(Duration),
}

/// What the spyc installed means for `:upgrade`.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ForUpgrade {
    /// It is being asked; `:upgrade` goes on once it answers.
    Learning,
    /// It can't take the session: why, and what to do.
    Refuses(String),
    /// It takes the session; how its version stands to this spyc's.
    Stands(Standing),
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

/// The session versions `said` lists, one number to a word.
fn session_versions(said: &str) -> Result<Vec<u32>, Unanswered> {
    let reads: Vec<u32> = said
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .unwrap_or_default();
    if reads.is_empty() {
        Err(Unanswered::Failed(format!(
            "it names no session versions: {:?}",
            said.trim()
        )))
    } else {
        Ok(reads)
    }
}

/// Run the spyc at `path` for what it says of itself. Blocks: a worker's.
fn learn(path: &std::path::Path) -> Learned {
    Learned {
        version: build_order::version_of_binary(path, build_order::VERSION_WAIT),
        reads: build_order::ask_binary(path, "--session-versions", build_order::VERSION_WAIT)
            .and_then(|said| session_versions(&said)),
    }
}

/// Why the spyc installed at `at`, which `reads`, can't be given this
/// session, saying what to do (`again`: the command to try once it can);
/// `None` when it can.
fn refusal(
    at: &std::path::Path,
    reads: &Result<Vec<u32>, Unanswered>,
    again: &str,
) -> Option<String> {
    let at = at.display();
    match reads {
        Ok(reads) if reads.contains(&MANIFEST_VERSION) => None,
        Ok(reads) => {
            let reads: Vec<String> = reads.iter().map(ToString::to_string).collect();
            Some(format!(
                "the spyc installed at {at} reads sessions of version {}, not this one's \
                 {MANIFEST_VERSION}, so it would come up without them; install a spyc at \
                 least as new as this one, then {again}",
                reads.join(", ")
            ))
        }
        Err(Unanswered::Late(wait)) => Some(format!(
            "the spyc installed at {at} didn't say within {} s which sessions it reads; \
             {again} to ask it again",
            wait.as_secs()
        )),
        Err(Unanswered::Failed(why)) => Some(format!(
            "the spyc installed at {at} can't say which sessions it reads ({why}), so it is \
             older than this session; install a spyc at least as new as this one, then {again}"
        )),
    }
}

impl App {
    /// What the spyc installed as `now` said, or a worker started to ask it,
    /// `then` to go on once it answers.
    fn learned(&mut self, now: &BinaryStamp, then: Then) -> Option<Learned> {
        if let Some((stamp, learned)) = &self.runtime.installed.known
            && stamp == now
        {
            return Some(learned.clone());
        }
        // Every action waiting when a late answer lands reads it; it is
        // dropped at the end of that pass.
        if let Some((stamp, learned)) = &self.runtime.installed.late
            && stamp == now
        {
            return Some(learned.clone());
        }
        if !self.runtime.installed.then.contains(&then) {
            self.runtime.installed.then.push(then);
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
            // The status bar shows spyc working while what asked waits.
            let cooking = self.runtime.cooking.start();
            spawn_worker(
                sender,
                move || {
                    let _cooking = cooking;
                    (stamp, learn(&path))
                },
                move |why| {
                    let learned = Learned {
                        version: Err(Unanswered::Failed(why.clone())),
                        reads: Err(Unanswered::Failed(why)),
                    };
                    (stopped, learned)
                },
            );
        }
        None
    }

    /// Test-only: whether a worker is asking the installed spyc now.
    #[cfg(test)]
    pub(in crate::app) const fn installed_asking(&self) -> bool {
        self.runtime.installed.asking.is_some()
    }

    /// Test-only: as if the spyc installed had said it is this build and
    /// reads its sessions, for a test whose installed spyc is the test
    /// binary, which can't say.
    #[cfg(test)]
    pub(in crate::app) fn installed_reads_this(&mut self) {
        let now = BinaryStamp::installed().expect("the test binary is there");
        let learned = Learned {
            version: Ok(build_order::this_version().to_owned()),
            reads: Ok(crate::state::sessions::READS.to_vec()),
        };
        self.runtime.installed.known = Some((now, learned));
    }

    /// What `spyc attach`, the spyc installed, said of itself with
    /// `spyc/upgrade`, kept as what the spyc installed now answered: the
    /// upgrade that follows needn't run it again, a run that could be late
    /// after "upgrading" was answered.
    pub(in crate::app) fn installed_said(&mut self, version: String, reads: Vec<u32>) {
        if let Some(now) = BinaryStamp::installed() {
            let learned = Learned {
                version: Ok(version),
                reads: Ok(reads),
            };
            self.runtime.installed.known = Some((now, learned));
        }
    }

    /// `spyc/upgrade` from a `spyc attach` that said what it is: its word kept
    /// as the install's answer, then the upgrade answered as any is.
    pub(in crate::app) fn accept_upgrade_from(
        &mut self,
        cmd: crate::mcp_cmd::McpCommand,
    ) -> crate::mcp_cmd::McpResponse {
        let crate::mcp_cmd::McpCommand::UpgradeFrom {
            version,
            reads,
            older,
        } = cmd
        else {
            return crate::mcp_cmd::McpResponse::Error {
                message: "not an upgrade".into(),
            };
        };
        self.installed_said(version, reads);
        self.accept_upgrade(older)
    }

    /// What the install `now` means for `:upgrade`: known, or learned on a
    /// worker, whose landing asks for `:upgrade` again. One answer serves
    /// both questions, so a late one is said once.
    pub(super) fn installed_for_upgrade(&mut self, now: &BinaryStamp) -> ForUpgrade {
        let Some(learned) = self.learned(now, Then::Upgrade) else {
            return ForUpgrade::Learning;
        };
        refusal(now.path(), &learned.reads, "`:upgrade` again").map_or_else(
            || ForUpgrade::Stands(standing(&learned.version)),
            ForUpgrade::Refuses,
        )
    }

    /// Whether the spyc installed as `now` takes this session, `then` going
    /// on once it has said: `again` is what the user tries once it can.
    pub(in crate::app) fn installed_takes_the_session(
        &mut self,
        now: &BinaryStamp,
        then: Then,
        again: &str,
    ) -> Taker {
        match self.learned(now, then) {
            None => Taker::Learning,
            Some(learned) => {
                refusal(now.path(), &learned.reads, again).map_or(Taker::Takes, Taker::Refuses)
            }
        }
    }

    /// Whether the spyc installed, which a moved session's jar runs, reads
    /// this session (H6): asked before anything is saved or let go, `then`
    /// going on once it has said, and `what` waits named in `:events`
    /// meanwhile; flashed, for `label`, when it can't.
    pub(in crate::app) fn installed_takes_this(
        &mut self,
        label: &str,
        what: &str,
        then: Then,
        again: &str,
    ) -> bool {
        let Some(at) = BinaryStamp::installed() else {
            return true;
        };
        match self.installed_takes_the_session(&at, then, again) {
            Taker::Takes => true,
            Taker::Learning => {
                self.state.note_event(&format!(
                    "{what}: asking the installed spyc which sessions it reads"
                ));
                false
            }
            Taker::Refuses(why) => {
                self.state
                    .flash_error(format!("can't detach {label}: {why}"));
                false
            }
        }
    }

    /// What the installed spyc said, and what waited on it, which goes on
    /// now. Whether there is anything to draw.
    pub(crate) fn apply_installed_versions(&mut self) -> bool {
        let ours = &mut self.runtime.installed;
        let mut answered = false;
        for (stamp, learned) in ours.landed.drain() {
            if ours.asking.as_ref() == Some(&stamp) {
                ours.asking = None;
                answered = true;
            }
            if learned.late() {
                ours.late = Some((stamp, learned));
            } else {
                ours.known = Some((stamp, learned));
            }
        }
        if !answered {
            self.runtime.installed.late = None;
            return false;
        }
        for then in std::mem::take(&mut self.runtime.installed.then) {
            match then {
                Then::Upgrade => self.upgrade(),
                Then::Detach => self.prepare_handover(),
                Then::DetachProject(id) => {
                    if self.state.has_project(id) {
                        self.detach_project_id(id);
                    } else {
                        self.state.flash_error(
                            "detach project: the project asked about closed before the installed spyc answered; nothing moved",
                        );
                    }
                }
                Then::DetachTab { project, pane } => {
                    let landed = self.land_in(project, |app| app.detach_tab_pane(&pane));
                    if landed.is_none() {
                        self.state.flash_error(
                            "detach tab: its project closed before the installed spyc answered; nothing moved",
                        );
                    }
                }
            }
        }
        // A late answer serves only what waited on it, run just above: never
        // a later action, whatever these did.
        self.runtime.installed.late = None;
        true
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
            Standing::NotOlder | Standing::Late(_) => return,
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

    /// What `spyc attach` said of the install is what an `:upgrade` then
    /// reads: no run of the installed spyc, nothing to be late.
    #[test]
    fn what_spyc_attach_said_serves_the_upgrade_without_a_run() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let now = BinaryStamp::installed().expect("the test binary is there");
            let reads = crate::state::sessions::READS.to_vec();
            app.installed_said(build_order::this_version().to_owned(), reads);
            assert_eq!(
                app.installed_for_upgrade(&now),
                ForUpgrade::Stands(Standing::NotOlder)
            );
            assert!(
                app.runtime.installed.asking.is_none(),
                "the installed spyc was run"
            );
            app.installed_said(build_order::this_version().to_owned(), vec![1, 2]);
            assert!(matches!(
                app.installed_for_upgrade(&now),
                ForUpgrade::Refuses(_)
            ));
        });
    }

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

    /// The installed spyc takes a session only once it has said it reads
    /// this one's version; one late to say is asked again, never taken for
    /// one that can't read it.
    #[test]
    fn a_session_goes_only_to_a_spyc_that_says_it_reads_it() {
        let at = std::path::Path::new("/bin/spyc");
        let this = session_versions(&format!("1 2 {MANIFEST_VERSION}\n"));
        assert_eq!(refusal(at, &this, "^d again"), None);
        let older = session_versions("1 2\n");
        assert!(
            refusal(at, &older, "^d again").is_some_and(|why| why.contains("version 1, 2")
                && why.contains("install")
                && why.ends_with("^d again"))
        );
        let unsaid = session_versions("error: unexpected argument\n");
        assert!(refusal(at, &unsaid, "^d again").is_some_and(|why| why.contains("can't say")));
        let late = Err(Unanswered::Late(std::time::Duration::from_secs(30)));
        let why = refusal(at, &late, "^d again").unwrap();
        assert!(
            why.contains("didn't say within 30 s") && !why.contains("install a"),
            "{why}"
        );
    }
}
