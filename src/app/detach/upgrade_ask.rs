//! The question before an older install (#1439, the owner's ruling). `:upgrade`
//! asks the installed spyc its version on a worker (`spyc --version`), with no
//! clock on the answer: an older one is moved to only after a `y`
//! (`PromptKind::OlderUpgrade`), and one that can't run at all is refused with
//! why, the session staying where it is. The question comes up whenever the
//! look ends, under what is typed to an agent too, so only a key read after it
//! was drawn answers it (#2580). The same version, a newer one, or one
//! that can't be read goes on as asked. What was looked at or agreed to is a
//! file as it was then ([`BinaryStamp`]): one installed since is looked at anew.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::Context as _;
use crossterm::event::{KeyCode, KeyEvent};

use super::super::landing::{Landing, spawn_worker};
use super::super::{App, Effect, Mode, Prompt, PromptKind, Wake};
use super::BinaryStamp;
use crate::version_order::{self, Version};

/// The most of `spyc --version`'s answer read.
const ANSWER_MAX: u64 = 1024;

/// Where `:upgrade`'s look at the installed spyc is.
#[derive(Default)]
pub(in crate::app) struct UpgradeAsk {
    /// Where a worker's look lands, drained by `apply_upgrade_looks`.
    looks: Landing<Installed>,
    /// The file whose version a worker asks.
    looking: Option<BinaryStamp>,
    /// An older one, and its version, for the user to say.
    older: Option<(BinaryStamp, Version)>,
    /// The file to go to with no more asked.
    agreed: Option<BinaryStamp>,
}

/// What a look at an installed spyc found: its version, `None` for one that
/// can't be read, or why it can't run.
type Installed = (BinaryStamp, Result<Option<Version>, String>);

impl UpgradeAsk {
    /// Go to `file` with no more asked, or, for `None`, to nothing not
    /// looked at anew: a typed `:upgrade` starts over.
    pub(super) fn agree_to(&mut self, file: Option<BinaryStamp>) {
        self.agreed = file;
    }
}

impl App {
    /// Whether `:upgrade` may go to `now`, the installed spyc: only once it
    /// was looked at, and agreed to when older. Starts the look when not.
    pub(super) fn may_go_to(&mut self, now: &BinaryStamp) -> bool {
        let ask = &mut self.runtime.handover_state.upgrade_ask;
        if ask.agreed.take().as_ref() == Some(now) {
            return true;
        }
        let at = now.path.display();
        if ask.looking.as_ref() == Some(now) {
            self.state.flash_info(format!(
                "upgrade: the spyc installed at {at} hasn't said its version yet; spyc waits for it"
            ));
            return false;
        }
        ask.older = None;
        ask.looking = Some(now.clone());
        self.state
            .flash_info(format!("upgrade: looking at the spyc installed at {at}"));
        let results = self
            .runtime
            .handover_state
            .upgrade_ask
            .looks
            .sender_waking(self.loop_waker(Wake::PaneStart));
        let (stamp, stopped) = (now.clone(), now.clone());
        spawn_worker(
            results,
            move || {
                let found = version_of(&stamp.path).map_err(|e| format!("{e:#}"));
                (stamp, found)
            },
            |why| (stopped, Err(why)),
        );
        false
    }

    /// `spyc attach` asked its user already: go to the file installed now.
    pub(in crate::app) fn agree_to_installed(&mut self) {
        (self.runtime.handover_state.upgrade_ask).agree_to(BinaryStamp::installed());
    }

    /// A look that found the installed spyc older, for a test of the questions.
    #[cfg(test)]
    pub(in crate::app) fn found_older_install(&mut self) {
        let installed = BinaryStamp::installed().expect("the test's binary");
        let version = "0.1.0".parse().expect("a version");
        self.runtime.handover_state.upgrade_ask.older = Some((installed, version));
    }

    /// What the looks at the installed spyc found. Whether there is anything to
    /// draw.
    pub(in crate::app) fn apply_upgrade_looks(&mut self) -> bool {
        let mut drawn = false;
        for (stamp, found) in self.runtime.handover_state.upgrade_ask.looks.drain() {
            // One the file was replaced under, and looked at again, says nothing.
            if self.runtime.handover_state.upgrade_ask.looking.as_ref() != Some(&stamp) {
                continue;
            }
            self.runtime.handover_state.upgrade_ask.looking = None;
            drawn = true;
            match found {
                Err(why) => {
                    let said = format!("can't upgrade: {why}; spyc stays, its tabs with it");
                    self.state.note_event(&said);
                    self.state.flash_error(said);
                }
                Ok(Some(version)) if is_older(&version) => {
                    self.runtime.handover_state.upgrade_ask.older = Some((stamp, version));
                }
                Ok(_) => self.go_to(stamp),
            }
        }
        drawn
    }

    /// Ask before an older spyc, when nothing else is being asked. Whether it
    /// asked.
    pub(in crate::app) fn offer_older_upgrade(&mut self) -> bool {
        let Some((stamp, version)) = &self.runtime.handover_state.upgrade_ask.older else {
            return false;
        };
        if !matches!(self.state.mode, Mode::Normal) {
            return false;
        }
        let ours = version_order::ours().map_or_else(String::new, |v| format!(" ({v})"));
        let question = Prompt::simple(
            PromptKind::OlderUpgrade,
            format!(
                "The spyc installed at {} is {}, older than this one{ours}. Move this session \
                 to the older one? Its tabs' programs run on.",
                spyc_jar::clean::shown_path(
                    &stamp.path.display().to_string(),
                    spyc_jar::client::SHOWN_AT_MOST
                ),
                spyc_jar::clean::shown_name(&version.to_string()),
            ),
        );
        self.state.mode = Mode::Prompting(question.answered_once_drawn());
        true
    }

    /// The answer: only `y` moves the session to the older spyc; any other key
    /// stays.
    pub(in crate::app) fn handle_older_upgrade_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        self.state.mode = Mode::Normal;
        let asked = self.runtime.handover_state.upgrade_ask.older.take();
        match (key.code, asked) {
            (KeyCode::Char('y' | 'Y'), Some((stamp, _))) => self.go_to(stamp),
            _ => self
                .state
                .flash_info("upgrade: spyc stays, not moved to the older one"),
        }
        Vec::new()
    }

    /// Have the loop upgrade to the file `stamp`, if it is still the one there.
    fn go_to(&mut self, stamp: BinaryStamp) {
        self.runtime.handover_state.upgrade_ask.agreed = Some(stamp);
        self.runtime.upgrade_pending = true;
    }
}

/// Whether `version` is older than this spyc.
fn is_older(version: &Version) -> bool {
    version_order::ours().is_some_and(|ours| version_order::older(version, &ours))
}

/// The version the spyc at `path` says it is, waited for as long as it runs;
/// an error when it can't run.
fn version_of(path: &Path) -> anyhow::Result<Option<Version>> {
    let (mut said, theirs) = crate::child_io::output().context("a file for its version")?;
    let mut asks = Command::new(path);
    asks.arg("--version")
        .stdin(Stdio::null())
        .stdout(theirs)
        .stderr(Stdio::null());
    let mut child = crate::child_io::retry_text_busy(|| crate::fork_lock::forking(|| asks.spawn()))
        .with_context(|| format!("run {}", path.display()))?;
    let status = child.wait().context("wait for its version")?;
    anyhow::ensure!(
        status.success(),
        "{} --version failed: {status}",
        path.display()
    );
    let said = crate::child_io::written(&mut said, ANSWER_MAX).context("read its version")?;
    Ok(version_order::printed(&String::from_utf8_lossy(&said)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    /// The installed spyc's stand-in at `dir/spyc`, a shell script.
    fn installs(dir: &Path, body: &str) -> BinaryStamp {
        use std::os::unix::fs::PermissionsExt;
        let next = dir.join("next");
        crate::fork_lock::write_file(&next, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&next, dir.join("spyc")).unwrap();
        BinaryStamp::of(&dir.join("spyc")).unwrap()
    }

    /// `:upgrade` to `now`, looked at and landed. Whether it goes on.
    fn asked(app: &mut App, now: &BinaryStamp) -> bool {
        assert!(!app.may_go_to(now), "gone to before a look");
        app.runtime.handover_state.upgrade_ask.looks.wait_for_one();
        assert!(app.apply_upgrade_looks());
        std::mem::take(&mut app.runtime.upgrade_pending) && app.may_go_to(now)
    }

    fn says(version: &str) -> String {
        format!("echo 'spyc {version} (0123abc)'")
    }

    #[test]
    fn only_an_older_install_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let ours = version_order::ours().unwrap().to_string();
        let mut app = App::test_app(dir.path().to_path_buf());
        for body in [says(&ours), says("99.0.0"), "echo built by hand".into()] {
            let now = installs(dir.path(), &body);
            assert!(asked(&mut app, &now), "{body} wasn't gone to");
            assert!(!app.offer_older_upgrade(), "{body} was asked about");
        }
        let older = installs(dir.path(), &says("0.1.0"));
        assert!(!asked(&mut app, &older), "gone to with nothing asked");
        assert!(app.offer_older_upgrade());
        let Mode::Prompting(p) = &app.state.mode else {
            panic!("no question");
        };
        assert!(p.prefix.contains("0.1.0, older than"), "{}", p.prefix);
    }

    /// Enter, `Esc` and any other key but `y` stay; a `y` goes to the file
    /// asked about, and to no other put there since.
    #[test]
    fn the_default_answer_stays_and_a_yes_is_for_that_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let older = installs(dir.path(), &says("0.1.0"));
        for key in [
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Char('n'),
            KeyCode::Char(' '),
        ] {
            asked(&mut app, &older);
            assert!(app.offer_older_upgrade());
            app.handle_older_upgrade_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert!(!app.runtime.upgrade_pending, "{key:?} moved the session");
            assert!(!app.offer_older_upgrade(), "asked again");
        }
        let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
        for replaced in [false, true] {
            asked(&mut app, &older);
            assert!(app.offer_older_upgrade());
            app.handle_older_upgrade_key(yes);
            assert!(std::mem::take(&mut app.runtime.upgrade_pending));
            let now = if replaced {
                installs(dir.path(), &says("0.0.9"))
            } else {
                older.clone()
            };
            assert_eq!(app.may_go_to(&now), !replaced);
        }
    }

    /// The `y` given at `spyc attach` is an answer for the spyc installed
    /// then: the session goes to it with nothing asked again.
    #[test]
    fn a_yes_at_spyc_attach_isnt_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(dir.path(), || {
            let mut app = App::test_app(dir.path().to_path_buf());
            app.state.session_name = Some("ANISE".into());
            let old = dir.path().join("old");
            std::fs::write(&old, "").unwrap();
            app.runtime.started_from = BinaryStamp::of(&old);
            let answer = app.accept_upgrade();
            assert!(
                matches!(answer, crate::mcp_cmd::McpResponse::Ok { .. }),
                "premise: {answer:?}"
            );
            let now = BinaryStamp::installed().unwrap();
            assert!(app.may_go_to(&now), "asked again in the session");
        });
    }

    /// One that can't run is refused, saying why; one slow to say its version
    /// is waited for, not refused.
    #[test]
    fn an_install_that_cant_run_is_refused_and_a_slow_one_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let broken = installs(dir.path(), "exit 3");
        assert!(!asked(&mut app, &broken));
        let flash = app.state.flash.as_ref().unwrap().text.clone();
        assert!(flash.contains("--version failed"), "{flash}");

        let go = dir.path().join("go");
        let slow = installs(
            dir.path(),
            &format!(
                "{}; {}",
                crate::test_programs::held_until(&go),
                says("99.0.0")
            ),
        );
        assert!(!app.may_go_to(&slow));
        assert!(
            !app.may_go_to(&slow),
            "a second :upgrade starts no second look"
        );
        assert!(!app.apply_upgrade_looks(), "concluded before it answered");
        std::fs::write(&go, "").unwrap();
        app.runtime.handover_state.upgrade_ask.looks.wait_for_one();
        assert!(app.apply_upgrade_looks());
        assert!(app.runtime.upgrade_pending);
        assert!(app.may_go_to(&slow));
    }
}
