//! The agents on a remote host (#2182), wired there: spyc's MCP entry and
//! status hooks in the far user's own agent configuration, naming the far
//! store's `spyc`. As locally, one `[Y/n]`, asked once per host the first
//! time an agent starts there; `y` runs the far `spyc --install-agents=all`
//! through the host's master, which writes by content, through symlinks,
//! deletes no file and writes nothing into a project, as it does here; `n`
//! is remembered, and nothing is written there.

use super::message::Wake;
use super::wiring::Landed;
use super::{App, Mode, Prompt, PromptKind};
use crate::pane::jar::mcp_back;
use crate::state::sessions::AgentKind;
use crate::state::wiring_consent;

/// What a remote wiring worker found: the far spyc's last words, or why it
/// didn't run.
pub(super) struct RemoteWired {
    host: String,
    said: Result<String, String>,
}

impl App {
    /// After an agent starts in a tab on `host`: ask, once per host, whether
    /// to wire every agent there.
    pub(super) fn offer_remote_wiring(&mut self, host: &str) {
        if !self.view.mcp_running || wiring_consent::remote_answer(host).is_some() {
            return;
        }
        self.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::HookConsent {
                agent: AgentKind::Claude,
                host: Some(host.to_string()),
            },
            format!(
                "Show the live status of the agents on {host} on their tabs, and give them spyc's tools? spyc's own build on {host} adds its hooks and its MCP entry to each agent's settings there, once, for every project."
            ),
        ));
    }

    /// The answer for `host`, remembered; `y` wires its agents on a worker.
    pub(super) fn answer_remote_wiring(&mut self, host: &str, yes: bool) {
        wiring_consent::set_remote(host, Some(yes));
        if yes {
            self.start_remote_wiring(host);
        } else {
            self.state.flash_info(format!(
                "the agents on {host} aren't wired: nothing was written there"
            ));
        }
    }

    /// Run the far spyc on `host` to wire its agents. Without a loop to wake
    /// (the test harness), it runs in place.
    fn start_remote_wiring(&self, host: &str) {
        let wake = self.runtime.pane_wake_tx.clone().filter(|_| !cfg!(test));
        let in_place = wake.is_none();
        let results = self.runtime.wiring_results.sender(wake, Wake::Wiring);
        let host = host.to_string();
        let work = move || {
            let said = match crate::pane::jar::remote::host(&host).and_then(|h| h.place()) {
                Some(at) => at
                    .far
                    .wire(&mcp_back::far_spyc(&at.binary))
                    .map_err(|e| format!("{e:#}")),
                None => Err(format!("spyc has no connection to {host} now")),
            };
            let _ = results.send(Landed::Remote(RemoteWired { host, said }));
        };
        if in_place {
            work();
        } else {
            std::thread::spawn(work);
        }
    }

    /// Say how a host's wiring went.
    pub(super) fn apply_remote_wired(&mut self, wired: RemoteWired) {
        let host = wired.host;
        match wired.said {
            Ok(said) => {
                let last = said
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("done");
                self.state
                    .flash_info(format!("the agents on {host} are wired: {}", last.trim()));
            }
            Err(why) => self
                .state
                .flash_error(format!("the agents on {host} aren't wired: {why}")),
        }
    }
}

/// A remote host's wiring: asked once per host, `n` remembered with nothing
/// written there, `y` running the far spyc through the host's connection.
#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex, PoisonError};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, Mode, Prompt, PromptKind};
    use crate::pane::jar::place::RemotePlace;
    use crate::pane::jar::remote::{self, Far, Host, Probe, Ready};
    use crate::state::wiring_consent;

    /// A host that records what spyc runs there.
    #[derive(Debug, Default)]
    struct Recording {
        wired: Mutex<Vec<String>>,
    }

    impl Far for Recording {
        fn start(&self, _binary: &str, _sha256: &str, _input: &[u8]) -> anyhow::Result<Ready> {
            anyhow::bail!("no jar starts here")
        }

        fn forward(&self, _local: &Path, _socket: &str) -> anyhow::Result<()> {
            anyhow::bail!("no forward here")
        }

        fn probe(&self, _binary: &str, _sha256: &str, _socket: &str) -> anyhow::Result<Probe> {
            anyhow::bail!("no probe here")
        }

        fn wire(&self, spyc: &str) -> anyhow::Result<String> {
            self.wired
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(spyc.to_string());
            Ok("claude: hooks added; MCP added\n".into())
        }
    }

    /// A host whose connection stands at `.0`.
    struct Standing(RemotePlace);

    impl Host for Standing {
        fn place(&self) -> Option<RemotePlace> {
            Some(self.0.clone())
        }

        fn reconnect(&self) -> anyhow::Result<RemotePlace> {
            Ok(self.0.clone())
        }
    }

    /// `host` connected, recording what runs there, in an app with a throwaway
    /// state directory.
    fn with_host(host: &str, body: impl FnOnce(&mut App, &Recording)) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let far = Arc::new(Recording::default());
        let at = RemotePlace {
            host: host.into(),
            far: far.clone(),
            binary: "/far/state/spyc/jar-bin/x-1/spyc-jar".into(),
            jar_sha256: "0".repeat(64),
            sockets: "/far/run/spyc/jars".into(),
            forwards: root.join("remote"),
            mcp: None,
        };
        let _standing = remote::set_host(host, Arc::new(Standing(at)));
        crate::state::with_state_root(&root.join("state"), || {
            let mut app = App::test_app(root.clone());
            app.view.mcp_running = true;
            body(&mut app, &far);
        });
    }

    fn asking_for(app: &App) -> Option<String> {
        match &app.state.mode {
            Mode::Prompting(Prompt {
                kind: PromptKind::HookConsent { host, .. },
                ..
            }) => host.clone(),
            _ => None,
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn wired(far: &Recording) -> Vec<String> {
        far.wired
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `n` is remembered for the host and writes nothing there: the far spyc
    /// never runs, and the host isn't asked again.
    #[test]
    fn a_declined_host_is_never_written_to_or_asked_again() {
        with_host("declinebox", |app, far| {
            app.offer_remote_wiring("declinebox");
            assert_eq!(asking_for(app).as_deref(), Some("declinebox"));
            app.handle_hook_consent_key(key('n'));
            assert!(!app.apply_wiring_outcomes(), "a worker ran");
            assert_eq!(wired(far), Vec::<String>::new(), "the far spyc ran");
            assert_eq!(wiring_consent::remote_answer("declinebox"), Some(false));
            app.offer_remote_wiring("declinebox");
            assert_eq!(asking_for(app), None, "asked again");
        });
    }

    /// `y` runs the far store's `spyc`, beside its `spyc-jar`, to wire the
    /// agents there, says so, and leaves the local agents' answers alone.
    #[test]
    fn a_host_said_yes_to_is_wired_by_its_far_spyc() {
        with_host("yesbox", |app, far| {
            app.offer_remote_wiring("yesbox");
            app.handle_hook_consent_key(key('y'));
            assert!(app.apply_wiring_outcomes(), "nothing landed");
            assert_eq!(wired(far), ["/far/state/spyc/jar-bin/x-1/spyc"]);
            assert_eq!(wiring_consent::remote_answer("yesbox"), Some(true));
            assert_eq!(
                wiring_consent::answer(crate::state::sessions::AgentKind::Claude),
                None,
                "a host's answer took the local agent's"
            );
        });
    }
}
