//! S3: spyc upgrades the jars it owns to the build it starts jars from, so
//! agents started on one install run on under the next with nothing restarted
//! (R33: same PID, program and connections). Once startup has settled and the
//! jar store has this build's entry, the loop looks at one tab at a time, on a
//! worker: a jar on this build already is left alone, any other is asked to
//! upgrade, and its `upgraded` answer must name this build.
//!
//! Never a jar mid-turn (its tab working, waiting on the user or on its
//! background work), one still starting, or one another spyc owns (only a tab
//! this spyc holds is looked at); never two at once. A busy refusal (no safe
//! point in time) is asked again after a growing pause, a bounded number of
//! times, then left for the next start. A rejected or failed upgrade stops
//! upgrades for the session: the rest run on their build, as before.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::pane::jar::store::Binary;
use crate::pane::jar::{Signals, UPGRADE_WAIT, UpgradeAnswer};
use crate::pane::tabs::AgentActivity;

use super::landing::spawn_worker;
use super::run::RunCtx;
use super::scheduler::Deadline;
use super::{App, Wake};

/// How long a busy jar is left before it is asked again: one pause a try.
const BUSY_RETRY: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(90),
];

/// Where this session's upgrades of its jars are.
#[derive(Default)]
pub(super) struct JarUpgrades {
    /// The tab whose jar is being looked at or upgraded, while one is.
    in_flight: Option<String>,
    /// Tabs whose jar runs this build, or was given up on this session.
    settled: HashSet<String>,
    /// Busy refusals so far, and when to ask again, by tab.
    busy: HashMap<String, (usize, Instant)>,
    /// Why upgrades stopped this session.
    stopped: Option<String>,
    /// The store's fallback to the `spyc-jar` beside spyc has been said.
    store_said: bool,
}

/// What one tab's look came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Looked {
    /// Its jar runs this build already.
    Current,
    /// Its jar runs this build now.
    Upgraded(String),
    /// Its jar runs a newer build, at this version, which it is left on (H4).
    Newer(String),
    /// Its jar's answer, or none, short of that.
    Short(UpgradeAnswer),
}

/// One tab, as the choice of which jar to look at next sees it.
#[derive(Debug, Clone, Copy)]
struct Candidate<'a> {
    id: &'a str,
    /// Its agent is mid-turn: working, or waiting on the user or on work.
    mid_turn: bool,
    /// Its jar is still starting or being taken back.
    starting: bool,
}

/// The tab to look at next, and when the soonest busy jar may be asked again
/// if none is ready before.
fn choose<'a>(
    tabs: &[Candidate<'a>],
    ups: &JarUpgrades,
    now: Instant,
) -> (Option<&'a str>, Option<Instant>) {
    let mut soonest: Option<Instant> = None;
    for tab in tabs {
        if ups.settled.contains(tab.id) || tab.mid_turn || tab.starting {
            continue;
        }
        if let Some((_, at)) = ups.busy.get(tab.id)
            && *at > now
        {
            soonest = Some(soonest.map_or(*at, |s| s.min(*at)));
            continue;
        }
        return (Some(tab.id), None);
    }
    (None, soonest)
}

impl App {
    /// Look at the next tab's jar, when startup has settled, nothing is in
    /// flight, and the store has this build. Arms the busy retry's deadline
    /// when only busy jars are left.
    pub(super) fn settle_jar_upgrades(&mut self, now: Instant, ctx: &mut RunCtx) {
        ctx.scheduler.disarm(Deadline::JarUpgradeRetry);
        if self.say_store_fallback(crate::pane::jar::store::ready().as_ref()) {
            ctx.draw.mark(3);
        }
        let ups = &self.runtime.jar_upgrades;
        if ups.stopped.is_some() || ups.in_flight.is_some() || !self.startup_settled_for_jars() {
            return;
        }
        let Some(Binary::Entry(entry)) = crate::pane::jar::store::ready() else {
            return;
        };
        let Some((id, label, signals, socket)) = self.next_jar_to_look_at(now, ctx) else {
            return;
        };
        let build = entry
            .parent()
            .and_then(std::path::Path::file_name)
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.runtime.jar_upgrades.in_flight = Some(id.clone());
        let results = self
            .runtime
            .jar_upgrade_results
            .sender_waking(self.loop_waker(Wake::PaneStart));
        spawn_worker(
            results,
            move || (id, label, look(&signals, &socket, &entry, &build)),
            |why| {
                (
                    String::new(),
                    String::new(),
                    Looked::Short(UpgradeAnswer::Refused(why)),
                )
            },
        );
    }

    /// Say, once a session, that jars start from the `spyc-jar` beside spyc
    /// because the store's copy couldn't be used, and why (C11): the user
    /// hears it, not only `:stderr`. Whether it said it now.
    fn say_store_fallback(&mut self, binary: Option<&Binary>) -> bool {
        let Some(Binary::Beside(at, why)) = binary else {
            return false;
        };
        if std::mem::replace(&mut self.runtime.jar_upgrades.store_said, true) {
            return false;
        }
        self.state.flash_info(format!(
            "jars start from {} this session: the store's copy couldn't be used ({why})",
            at.display()
        ));
        true
    }

    /// The next tab to look at, with what the worker needs; arms the busy
    /// retry when only busy jars wait.
    fn next_jar_to_look_at(
        &self,
        now: Instant,
        ctx: &mut RunCtx,
    ) -> Option<(String, String, Signals, PathBuf)> {
        let entries: Vec<_> = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .filter(|e| !e.pane.is_closed() && e.pane.host.jar_signals().is_some())
            .collect();
        let tabs: Vec<Candidate> = entries
            .iter()
            .map(|e| Candidate {
                id: &e.info.id,
                mid_turn: matches!(
                    e.info.activity,
                    AgentActivity::Working | AgentActivity::Blocked | AgentActivity::Waiting
                ),
                starting: e.pane.starting(),
            })
            .collect();
        let (chosen, retry) = choose(&tabs, &self.runtime.jar_upgrades, now);
        if let Some(at) = retry {
            ctx.scheduler.arm(Deadline::JarUpgradeRetry, at);
        }
        let entry = entries
            .iter()
            .find(|e| Some(e.info.id.as_str()) == chosen)?;
        Some((
            entry.info.id.clone(),
            entry.info.label.clone(),
            entry.pane.host.jar_signals()?,
            entry.pane.jar_socket()?.to_path_buf(),
        ))
    }

    /// What the looks found. Whether there is anything to draw.
    pub(crate) fn apply_jar_upgrades(&mut self) -> bool {
        let landed = self.runtime.jar_upgrade_results.drain();
        let mut drawn = false;
        for (id, label, looked) in landed {
            self.runtime.jar_upgrades.in_flight = None;
            let origin = (!id.is_empty()).then(|| self.tab_origin(&id));
            drawn |= self.noting_from(origin, |app| app.land_jar_upgrade(id, &label, looked));
        }
        drawn
    }

    fn land_jar_upgrade(&mut self, id: String, label: &str, looked: Looked) -> bool {
        let ups = &mut self.runtime.jar_upgrades;
        match looked {
            Looked::Current | Looked::Short(UpgradeAnswer::Lost) => {
                ups.busy.remove(&id);
                ups.settled.insert(id);
                false
            }
            Looked::Newer(version) => {
                ups.busy.remove(&id);
                ups.settled.insert(id);
                self.state.note_event(&format!(
                    "jar upgrade: {label}'s jar runs a newer spyc-jar ({version}); left on it"
                ));
                false
            }
            Looked::Upgraded(build) => {
                ups.busy.remove(&id);
                ups.settled.insert(id);
                self.state
                    .flash_info(format!("{label}: its jar runs {build} now"));
                true
            }
            Looked::Short(UpgradeAnswer::Busy(why)) => {
                let tries = ups.busy.get(&id).map_or(0, |(n, _)| *n);
                if let Some(pause) = BUSY_RETRY.get(tries) {
                    ups.busy.insert(id, (tries + 1, Instant::now() + *pause));
                } else {
                    crate::spyc_debug!("jar upgrade: {label} stayed busy ({why}); next start");
                    ups.busy.remove(&id);
                    ups.settled.insert(id);
                }
                false
            }
            Looked::Short(answer) => {
                let why = match answer {
                    UpgradeAnswer::Refused(why) => why,
                    UpgradeAnswer::NoAnswer => {
                        format!("no answer within {} s", UPGRADE_WAIT.as_secs())
                    }
                    other => format!("{other:?}"),
                };
                ups.stopped = Some(why.clone());
                self.state.flash_error(format!(
                    "jar upgrade stopped: {label}'s jar: {why}; the other jars run on their build"
                ));
                true
            }
        }
    }
}

/// On the worker: what the jar at `socket` runs; when not `build`, its
/// upgrade to `entry`, confirmed by the build its `upgraded` frame names. A
/// jar on a newer version than this spyc's, its `jar` field says, is never
/// moved to this older build (H4); one of the same version and another build
/// is.
fn look(
    signals: &Signals,
    socket: &std::path::Path,
    entry: &std::path::Path,
    build: &str,
) -> Looked {
    let said = |socket: &std::path::Path, key: &str| {
        crate::pane::jar::place::describe(socket)
            .ok()
            .and_then(|fields| fields.into_iter().find(|(k, _)| k == key))
            .map(|(_, v)| v)
    };
    let runs = |socket: &std::path::Path| said(socket, "build");
    if let Some(jar) = said(socket, "jar")
        && crate::build_order::newer_than_this(&jar)
    {
        let version = crate::build_order::version_in(&jar).map_or(jar, |v| v.to_string());
        return Looked::Newer(version);
    }
    if runs(socket).as_deref() == Some(build) {
        return Looked::Current;
    }
    // C9: the jar's `upgraded` frame names the build it resumed as, the
    // same name its description gives: no second, clocked look.
    match signals.upgrade(entry, UPGRADE_WAIT) {
        UpgradeAnswer::Upgraded(now) if now == build => Looked::Upgraded(now),
        UpgradeAnswer::Upgraded(now) => Looked::Short(UpgradeAnswer::Refused(format!(
            "it resumed as {}, not {build}",
            if now.is_empty() {
                "nothing it would name"
            } else {
                &now
            }
        ))),
        other => Looked::Short(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in at `socket` that describes itself, to every lookup, as a
    /// jar on `version`'s build. It names no pid, so nothing sweeps one.
    fn describing(socket: &std::path::Path, version: &str) -> std::os::unix::net::UnixListener {
        use spyc_jar::proto::{self, Msg};
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let accepting = listener.try_clone().unwrap();
        let fields = vec![
            ("jar".to_owned(), format!("{version} /stand-in/spyc-jar")),
            ("build".to_owned(), format!("{version}-feedface")),
        ];
        std::thread::spawn(move || {
            for conn in accepting.incoming() {
                let Ok(mut conn) = conn else { return };
                let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
                    continue;
                };
                let welcome = Msg::Welcome {
                    version: proto::VERSION,
                    child_pid: 0,
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                };
                if proto::write_msg(&mut conn, &welcome).is_err() {
                    continue;
                }
                if matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe))) {
                    let _ = proto::write_msg(
                        &mut conn,
                        &Msg::Description {
                            fields: fields.clone(),
                        },
                    );
                }
            }
        });
        listener
    }

    /// A jar on a newer build than this spyc's is never moved to this one's
    /// older build: it isn't asked, and what was looked at says so.
    #[test]
    fn a_jar_on_a_newer_build_is_never_upgraded_to_this_older_one() {
        use spyc_jar::proto::Msg;
        const MARK: &[u8] = b"spyc-test-mark";
        let (jar, mut host) = crate::pane::jar::fake::host_in_fake_jar(std::process::id());
        let dir = crate::pane::jar::test_dir::TestDir::new("ju");
        // A directory of jars as `place::trusted` wants it: private, in a
        // private directory.
        let private = |d: &std::path::Path| {
            std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
        };
        private(dir.path());
        let jars = dir.path().join("jars");
        std::fs::create_dir(&jars).unwrap();
        private(&jars);
        let socket = jars.join("newer.sock");
        let _newer = describing(&socket, "999.0.0");
        let described = crate::pane::jar::place::describe(&socket).map_err(|e| format!("{e:#}"));
        assert!(
            described.is_ok(),
            "premise: the stand-in describes itself: {described:?}"
        );
        let signals = host.jar_signals().expect("a jarred host");
        let (tx, looked) = std::sync::mpsc::channel();
        let entry = dir.path().join("this-build/spyc-jar");
        std::thread::spawn(move || {
            let _ = tx.send(look(&signals, &socket, &entry, "this-build"));
        });
        match looked.recv_timeout(crate::pane::jar::fake::WAIT) {
            Ok(looked) => {
                assert!(!matches!(looked, Looked::Upgraded(_)), "{looked:?}");
                assert_eq!(looked, Looked::Newer("999.0.0".into()));
                host.write_all(MARK).unwrap();
                assert_eq!(
                    jar.next(),
                    Msg::Input {
                        bytes: MARK.to_vec()
                    },
                    "the jar was asked something before the mark"
                );
            }
            Err(
                std::sync::mpsc::RecvTimeoutError::Timeout
                | std::sync::mpsc::RecvTimeoutError::Disconnected,
            ) => panic!(
                "the newer jar was asked to move to this older build: {:?}",
                jar.next()
            ),
        }
    }

    fn tab(id: &str) -> Candidate<'_> {
        Candidate {
            id,
            mid_turn: false,
            starting: false,
        }
    }

    #[test]
    fn a_tab_mid_turn_or_starting_waits_and_the_next_idle_one_goes() {
        let now = Instant::now();
        let ups = JarUpgrades::default();
        let tabs = [
            Candidate {
                mid_turn: true,
                ..tab("working")
            },
            Candidate {
                starting: true,
                ..tab("starting")
            },
            tab("idle"),
        ];
        assert_eq!(choose(&tabs, &ups, now), (Some("idle"), None));
        assert_eq!(choose(&tabs[..2], &ups, now), (None, None));
    }

    #[test]
    fn a_settled_tab_is_never_looked_at_again() {
        let mut ups = JarUpgrades::default();
        ups.settled.insert("a".into());
        let tabs = [tab("a"), tab("b")];
        assert_eq!(choose(&tabs, &ups, Instant::now()), (Some("b"), None));
        ups.settled.insert("b".into());
        assert_eq!(choose(&tabs, &ups, Instant::now()), (None, None));
    }

    /// C9: an upgrade the jar confirms (its `upgraded` frame names the build
    /// it resumed as) is an upgrade, however slow the jar is to describe
    /// itself after: the fake jar never answers a lookup.
    #[test]
    fn an_upgrade_the_jar_confirms_is_one_however_slow_its_description() {
        use spyc_jar::proto::Msg;
        let (mut jar, host) = crate::pane::jar::fake::host_in_fake_jar(std::process::id());
        let signals = host.jar_signals().expect("a jarred host");
        let socket = host.jar_socket().expect("its socket").to_path_buf();
        let build = "2.5.0-test-0123456789ab".to_string();
        let looking = {
            let build = build.clone();
            std::thread::spawn(move || {
                look(
                    &signals,
                    &socket,
                    std::path::Path::new("/store/2.5.0-test-0123456789ab/spyc-jar"),
                    &build,
                )
            })
        };
        loop {
            if let Msg::Upgrade { .. } = jar.next() {
                break;
            }
        }
        jar.send(&Msg::Upgraded {
            build: build.clone(),
        });
        let looked = looking.join().expect("the look ends");
        assert_eq!(looked, Looked::Upgraded(build));
        drop(host);
    }

    /// C11: the store's fallback to the `spyc-jar` beside spyc is said to
    /// the user, once, with its reason.
    #[test]
    fn the_stores_fallback_is_said_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let beside = Binary::Beside(
            PathBuf::from("/opt/spyc/spyc-jar"),
            "/x build-info didn't answer within 60 s; it may be slow to start under load, not broken"
                .into(),
        );
        assert!(!app.say_store_fallback(None));
        assert!(app.say_store_fallback(Some(&beside)));
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("/opt/spyc/spyc-jar") && said.contains("may be slow"),
            "{said}"
        );
        assert!(!app.say_store_fallback(Some(&beside)), "said once");
    }

    #[test]
    fn a_busy_jar_waits_out_its_pause_and_says_when() {
        let now = Instant::now();
        let mut ups = JarUpgrades::default();
        ups.busy
            .insert("a".into(), (1, now + Duration::from_secs(10)));
        ups.busy
            .insert("b".into(), (1, now + Duration::from_secs(5)));
        let tabs = [tab("a"), tab("b")];
        assert_eq!(
            choose(&tabs, &ups, now),
            (None, Some(now + Duration::from_secs(5)))
        );
        assert_eq!(
            choose(&tabs, &ups, now + Duration::from_secs(6)),
            (Some("b"), None)
        );
    }
}
