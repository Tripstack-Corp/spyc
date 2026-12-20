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
//!
//! A remote tab's jar (#2182) is upgraded to the entry spyc put in its host's
//! store when it connected, named as a path there, and only while that
//! host's connection stands. A refusal from one stops that host's upgrades
//! alone: the session's other jars, local or on other hosts, go on.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::pane::jar::store::Binary;
use crate::pane::jar::{Signals, UPGRADE_WAIT, UpgradeAnswer, UpgradeTarget};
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
    /// The remote host of the tab being looked at, while one is (#2182).
    hosts: HashMap<String, String>,
    /// Why upgrades stopped on a remote host this session, by its name.
    stopped_hosts: HashMap<String, String>,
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
    /// The remote host its jar runs on (#2182); `None` for a local one.
    host: Option<&'a str>,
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
        if ups.settled.contains(tab.id) || tab.mid_turn || tab.starting || host_stopped(tab, ups) {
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

/// What an upgrade may name: an entry of this session's store, never the
/// `spyc-jar` beside spyc or any other path, so an upgrade reads no file
/// system but the store's (the owner's ruling on a hung mount).
fn upgrade_target(binary: Option<Binary>) -> Option<PathBuf> {
    match binary? {
        Binary::Entry(entry) => Some(entry),
        Binary::Beside(..) | Binary::None(_) => None,
    }
}

/// Whether `tab`'s jar runs on a remote host whose upgrades stopped (#2182).
fn host_stopped(tab: &Candidate, ups: &JarUpgrades) -> bool {
    tab.host.is_some_and(|h| ups.stopped_hosts.contains_key(h))
}

/// The tab whose jar is looked at next: its id, its label, its jar's signals
/// and socket, and, for a remote tab's (#2182), its host and that host's
/// `spyc-jar`.
type LookAt = (String, String, Signals, PathBuf, Option<(String, String)>);

/// A remote tab's jar's upgrade target (#2182): its host's name and the
/// `spyc-jar` spyc put in that host's store, while the host's connection
/// stands. `None` for a local jar, or a host spyc has no connection to now.
fn far_entry(jar: Option<&crate::pane::jar::remote::RemoteJar>) -> Option<(String, String)> {
    let jar = jar?;
    let place = crate::pane::jar::remote::host(&jar.host)?.place()?;
    Some((jar.host.clone(), place.binary))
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
        let Some(entry) = upgrade_target(crate::pane::jar::store::ready()) else {
            return;
        };
        let Some((id, label, signals, socket, far)) = self.next_jar_to_look_at(now, ctx) else {
            return;
        };
        let entry = match far {
            Some((host, binary)) => {
                self.runtime.jar_upgrades.hosts.insert(id.clone(), host);
                UpgradeTarget::There(binary)
            }
            None => UpgradeTarget::Here(entry),
        };
        let build = entry.build();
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
    fn next_jar_to_look_at(&self, now: Instant, ctx: &mut RunCtx) -> Option<LookAt> {
        // A remote tab's jar is looked at only while its host's connection
        // stands, which names the entry spyc put in that host's store.
        let entries: Vec<_> = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .filter(|e| !e.pane.is_closed() && e.pane.host.jar_signals().is_some())
            .map(|e| (e, far_entry(e.pane.host.remote_jar())))
            .filter(|(e, far)| e.pane.host.remote_jar().is_none() || far.is_some())
            .collect();
        let tabs: Vec<Candidate> = entries
            .iter()
            .map(|(e, _)| Candidate {
                id: &e.info.id,
                mid_turn: matches!(
                    e.info.activity,
                    AgentActivity::Working | AgentActivity::Blocked | AgentActivity::Waiting
                ),
                starting: e.pane.starting(),
                host: e.pane.host.remote_jar().map(|r| r.host.as_str()),
            })
            .collect();
        let (chosen, retry) = choose(&tabs, &self.runtime.jar_upgrades, now);
        if let Some(at) = retry {
            ctx.scheduler.arm(Deadline::JarUpgradeRetry, at);
        }
        let (entry, far) = entries
            .iter()
            .find(|(e, _)| Some(e.info.id.as_str()) == chosen)?;
        Some((
            entry.info.id.clone(),
            entry.info.shown_label(),
            entry.pane.host.jar_signals()?,
            entry.pane.jar_socket()?.to_path_buf(),
            far.clone(),
        ))
    }

    /// What the looks found. Whether there is anything to draw.
    pub(crate) fn apply_jar_upgrades(&mut self) -> bool {
        let landed = self.runtime.jar_upgrade_results.drain();
        let mut drawn = false;
        for (id, shown, looked) in landed {
            self.runtime.jar_upgrades.in_flight = None;
            let origin = (!id.is_empty()).then(|| self.tab_origin(&id));
            drawn |= self.noting_from(origin, |app| app.land_jar_upgrade(id, &shown, looked));
        }
        drawn
    }

    fn land_jar_upgrade(&mut self, id: String, shown: &str, looked: Looked) -> bool {
        let ups = &mut self.runtime.jar_upgrades;
        let host = ups.hosts.remove(&id);
        match looked {
            Looked::Current | Looked::Short(UpgradeAnswer::Lost) => {
                ups.busy.remove(&id);
                ups.settled.insert(id);
                false
            }
            Looked::Upgraded(build) => {
                ups.busy.remove(&id);
                ups.settled.insert(id);
                self.state
                    .flash_info(format!("{shown}: its jar runs {build} now"));
                true
            }
            Looked::Short(UpgradeAnswer::Busy(why)) => {
                let tries = ups.busy.get(&id).map_or(0, |(n, _)| *n);
                if let Some(pause) = BUSY_RETRY.get(tries) {
                    ups.busy.insert(id, (tries + 1, Instant::now() + *pause));
                } else {
                    crate::spyc_debug!("jar upgrade: {shown} stayed busy ({why}); next start");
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
                // A remote host's refusal stops that host's upgrades alone.
                if let Some(host) = host {
                    ups.settled.insert(id);
                    ups.stopped_hosts.insert(host.clone(), why.clone());
                    self.state.flash_error(format!(
                        "jar upgrade stopped on {host}: {shown}'s jar: {why}; the other jars run \
                         on their build"
                    ));
                    return true;
                }
                ups.stopped = Some(why.clone());
                self.state.flash_error(format!(
                    "jar upgrade stopped: {shown}'s jar: {why}; the other jars run on their build"
                ));
                true
            }
        }
    }
}

/// On the worker: what the jar at `socket` runs; when not `build`, its
/// upgrade to `entry`, confirmed by the build its `upgraded` frame names.
fn look(signals: &Signals, socket: &std::path::Path, entry: &UpgradeTarget, build: &str) -> Looked {
    let runs = |socket: &std::path::Path| {
        crate::pane::jar::place::describe(socket)
            .ok()
            .and_then(|fields| fields.into_iter().find(|(k, _)| k == "build"))
            .map(|(_, v)| v)
    };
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

    fn tab(id: &str) -> Candidate<'_> {
        Candidate {
            id,
            mid_turn: false,
            starting: false,
            host: None,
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
                    &UpgradeTarget::Here("/store/2.5.0-test-0123456789ab/spyc-jar".into()),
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

    /// The state root swapped for a link to another folder after spyc's start
    /// checked and held it, that folder holding a file in the store entry's
    /// place, as another user who can write above the root can: the path an
    /// upgrade names to the jar leads to the checked entry, never to theirs
    /// (refuter round 3, finding 1).
    #[cfg(target_os = "linux")]
    #[test]
    fn an_upgrade_names_the_checked_entry_after_a_root_swap() {
        use spyc_jar::proto::Msg;
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let mine = tmp.path().join("mine");
        let entry = std::path::Path::new("jar-bin/2.5.0-test-0123456789ab/spyc-jar");
        for (top, text) in [(&root, "checked"), (&mine, "planted")] {
            std::fs::create_dir_all(top.join(entry).parent().unwrap()).unwrap();
            std::fs::write(top.join(entry), text).unwrap();
            std::fs::set_permissions(top.join(entry), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        for dir in [
            root.clone(),
            root.join("jar-bin"),
            root.join("jar-bin/2.5.0-test-0123456789ab"),
        ] {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        crate::state::private::settle_root_at(&root).expect("this user's own state directory");
        std::fs::rename(&root, tmp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&mine, &root).unwrap();
        let (mut jar, host) = crate::pane::jar::fake::host_in_fake_jar(std::process::id());
        let signals = host.jar_signals().expect("a jarred host");
        let socket = host.jar_socket().expect("its socket").to_path_buf();
        let named = root.join(entry);
        let looking = std::thread::spawn(move || {
            crate::state::with_state_root(&root, || {
                look(&signals, &socket, &UpgradeTarget::Here(named), "next")
            })
        });
        let binary = loop {
            if let Msg::Upgrade { binary } = jar.next() {
                break binary;
            }
        };
        jar.send(&Msg::Upgraded {
            build: "next".into(),
        });
        looking.join().expect("the look ends");
        assert_eq!(
            std::fs::read_to_string(&binary).ok().as_deref(),
            Some("checked"),
            "the jar was told to run {binary}, through the link swapped in for the state root"
        );
        drop(host);
    }

    /// The owner's ruling on a hung mount, part (a): an upgrade names an
    /// entry of the store, never the `spyc-jar` beside spyc, and nothing when
    /// the store has no answer yet.
    #[test]
    fn an_upgrade_names_only_an_entry_of_the_store() {
        let entry = PathBuf::from("/state/jar-store/2.5.0-test-0123456789ab/spyc-jar");
        assert_eq!(
            upgrade_target(Some(Binary::Entry(entry.clone()))),
            Some(entry)
        );
        let beside = Binary::Beside(PathBuf::from("/opt/spyc/spyc-jar"), "noexec".into());
        assert_eq!(upgrade_target(Some(beside)), None, "never beside spyc");
        assert_eq!(upgrade_target(Some(Binary::None("missing".into()))), None);
        assert_eq!(upgrade_target(None), None, "not before the store answers");
    }

    /// Part (a) for every request spyc sends: `Msg::Upgrade` is built in
    /// `Signals::upgrade` alone, called by `look` alone, whose one caller
    /// passes `upgrade_target`'s entry. Fails closed: each is found once.
    #[test]
    fn every_upgrade_spyc_asks_for_names_upgrade_targets_entry() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut dirs = vec![src.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !name.contains("tests") {
                        dirs.push(path);
                    }
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") || name.ends_with("tests.rs") {
                    continue;
                }
                let file = path.strip_prefix(&src).unwrap().display().to_string();
                let text = std::fs::read_to_string(&path).unwrap();
                for line in crate::guard_support::production_half(&text).lines() {
                    let t = line.trim();
                    if t.starts_with("//") {
                        continue;
                    }
                    let built = builds_an_upgrade(t);
                    let asked = t.contains(".upgrade(") && !t.contains(".upgrade()");
                    let looked = t.contains("look(&signals");
                    let chosen = t.contains("= upgrade_target(");
                    if built || asked || looked || chosen {
                        found.push(format!("{file}: {t}"));
                    }
                }
            }
        }
        found.sort();
        assert_eq!(
            found,
            [
                "app/jar_upgrades.rs: let Some(entry) = upgrade_target(crate::pane::jar::store::ready()) else {",
                "app/jar_upgrades.rs: match signals.upgrade(entry, UPGRADE_WAIT) {",
                "app/jar_upgrades.rs: move || (id, label, look(&signals, &socket, &entry, &build)),",
                "pane/jar/mod.rs: let ask = Msg::Upgrade {",
            ],
            "an upgrade spyc asks for names upgrade_target's entry"
        );
    }

    /// Whether `line` builds an `upgrade` request: any `Msg::Upgrade {` but
    /// a pattern's, which follows a `let`, matches `{ .. }`, or opens a
    /// match arm. A request built inside a call or an `if let` counts.
    fn builds_an_upgrade(line: &str) -> bool {
        const AT: &str = "Msg::Upgrade {";
        line.match_indices(AT).any(|(i, _)| {
            let before = line[..i].trim_end();
            let after = line[i + AT.len()..].trim_start();
            let arm = (before.is_empty() || before.ends_with('|')) && line.contains("=>");
            !(before.ends_with("let") || after.starts_with("..") || arm)
        })
    }

    /// Refuter round 3: a request built inside a call or an `if let` is
    /// found; a pattern isn't.
    #[test]
    fn a_request_built_anywhere_is_found_and_a_pattern_isnt() {
        for built in [
            "if let Err(e) = link.out.send(&Msg::Upgrade { binary: beside }) {",
            "let ask = Msg::Upgrade {",
            "send(Msg::Upgrade { binary })",
        ] {
            assert!(builds_an_upgrade(built), "{built}");
        }
        for pattern in [
            "if let Msg::Upgrade { binary } = msg {",
            "Msg::Upgrade { binary } => begin(binary),",
            "if let Msg::Upgrade { .. } = jar.next() {",
            "matches!(m, Msg::Upgrade { .. })",
            "| Msg::Upgrade { .. } => {}",
        ] {
            assert!(!builds_an_upgrade(pattern), "{pattern}");
        }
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

    /// S14 of the upgrade analysis: a rejected or failed upgrade stops
    /// upgrades for this session only, and a jar busy past its last pause is
    /// left for the next start. Nothing of either is saved: the next spyc
    /// asks every jar again.
    #[test]
    fn a_refused_upgrade_stops_this_session_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let refused = Looked::Short(UpgradeAnswer::Refused("rejected".into()));
        assert!(app.land_jar_upgrade("a".into(), "a", refused));
        assert!(app.runtime.jar_upgrades.stopped.is_some(), "stopped");
        for _ in 0..=BUSY_RETRY.len() {
            let busy = Looked::Short(UpgradeAnswer::Busy("busy".into()));
            app.land_jar_upgrade("b".into(), "b", busy);
        }
        let ups = &app.runtime.jar_upgrades;
        assert!(
            ups.settled.contains("b") && !ups.busy.contains_key("b"),
            "left for the next start"
        );
        let next = App::test_app(dir.path().to_path_buf());
        let ups = &next.runtime.jar_upgrades;
        assert!(
            ups.stopped.is_none() && ups.settled.is_empty(),
            "the next spyc asks again"
        );
    }

    /// #1780: a jar whose check of the new binary ran past its limit
    /// answers busy, and spyc holds it against neither the binary nor the
    /// jar: upgrades go on, the tab is asked again at its pause, and the
    /// upgrade that then goes through lands.
    #[test]
    fn a_check_past_its_limit_leaves_the_jar_to_be_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let late = UpgradeAnswer::refused(
            spyc_jar::proto::reason::UPGRADE_BUSY,
            "upgrade refused: the check didn't finish in time; the jar runs on, and the upgrade can be tried again".into(),
        )
        .expect("an upgrade's answer");
        app.land_jar_upgrade("a".into(), "a", Looked::Short(late));
        let ups = &app.runtime.jar_upgrades;
        assert!(ups.stopped.is_none(), "upgrades go on: {:?}", ups.stopped);
        assert!(!ups.settled.contains("a"), "the tab isn't given up on");
        let (_, again) = ups.busy["a"];
        assert_eq!(
            choose(&[tab("a")], ups, again),
            (Some("a"), None),
            "asked again at its pause"
        );
        assert!(app.land_jar_upgrade("a".into(), "a", Looked::Upgraded("next".into())));
        let ups = &app.runtime.jar_upgrades;
        assert!(ups.settled.contains("a") && ups.stopped.is_none());
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("its jar runs next now"), "{said}");
    }

    /// #2182: a remote host's refusal stops that host's upgrades and no
    /// other's: a local jar and a jar on another host are still looked at,
    /// and the session's upgrades go on.
    #[test]
    fn a_remote_refusal_stops_only_its_hosts_upgrades() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        app.runtime
            .jar_upgrades
            .hosts
            .insert("far".into(), "buildbox".into());
        let refused = Looked::Short(UpgradeAnswer::Refused("permission denied".into()));
        assert!(app.land_jar_upgrade("far".into(), "far", refused));
        let ups = &app.runtime.jar_upgrades;
        assert!(ups.stopped.is_none(), "the session's upgrades stopped");
        assert!(
            ups.stopped_hosts.contains_key("buildbox"),
            "buildbox's went on"
        );
        let on = |id, host| Candidate {
            host: Some(host),
            ..tab(id)
        };
        let tabs = [
            on("again", "buildbox"),
            tab("local"),
            on("other", "otherbox"),
        ];
        let stopped = tabs.each_ref().map(|t| super::host_stopped(t, ups));
        assert_eq!(
            stopped,
            [true, false, false],
            "which tabs' upgrades stopped"
        );
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("buildbox"), "{said}");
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
