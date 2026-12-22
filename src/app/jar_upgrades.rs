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
//! times, then left for the next start, the user told what each try was
//! answered. A jar that gives no answer in time is left for the next start
//! too, the user told, and the others are still asked: a clock bounds the
//! wait for it, and concludes nothing about the binary (#1962). A rejected or
//! failed upgrade stops upgrades for the session: the rest run on their build,
//! as before.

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
    /// What each busy refusal so far said, and when to ask again, by tab.
    busy: HashMap<String, (Vec<String>, Instant)>,
    /// Why upgrades stopped this session.
    stopped: Option<String>,
    /// The store's fallback to the `spyc-jar` beside spyc has been said.
    store_said: bool,
}

impl JarUpgrades {
    /// Whether another jar may be looked at: upgrades haven't stopped, and no
    /// look is under way.
    const fn may_look(&self) -> bool {
        self.stopped.is_none() && self.in_flight.is_none()
    }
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

/// What an upgrade may name: an entry of this session's store, never the
/// `spyc-jar` beside spyc or any other path, so an upgrade reads no file
/// system but the store's (the owner's ruling on a hung mount).
fn upgrade_target(binary: Option<Binary>) -> Option<PathBuf> {
    match binary? {
        Binary::Entry(entry) => Some(entry),
        Binary::Beside(..) | Binary::None(_) => None,
    }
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
        if !self.runtime.jar_upgrades.may_look() || !self.startup_settled_for_jars() {
            return;
        }
        let Some(entry) = upgrade_target(crate::pane::jar::store::ready()) else {
            return;
        };
        self.look_at_next_jar(entry, UPGRADE_WAIT, now, ctx);
    }

    /// Look at the next tab's jar on a worker, and ask it to upgrade to
    /// `entry` when it runs another build, its answer waited for `wait` at
    /// most. Whether there was one to look at.
    pub(super) fn look_at_next_jar(
        &mut self,
        entry: PathBuf,
        wait: Duration,
        now: Instant,
        ctx: &mut RunCtx,
    ) -> bool {
        if !self.runtime.jar_upgrades.may_look() {
            return false;
        }
        let Some((id, label, signals, socket)) = self.next_jar_to_look_at(now, ctx) else {
            return false;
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
            move || (id, label, look(&signals, &socket, &entry, &build, wait)),
            |why| {
                (
                    String::new(),
                    String::new(),
                    Looked::Short(UpgradeAnswer::Refused(why)),
                )
            },
        );
        true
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
            entry.info.shown_label(),
            entry.pane.host.jar_signals()?,
            entry.pane.jar_socket()?.to_path_buf(),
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
                let mut tries = ups.busy.remove(&id).map_or_else(Vec::new, |(t, _)| t);
                let pause = BUSY_RETRY.get(tries.len());
                tries.push(why);
                if let Some(pause) = pause {
                    ups.busy.insert(id, (tries, Instant::now() + *pause));
                    return false;
                }
                ups.settled.insert(id);
                self.state.flash_info(format!(
                    "{shown}: its jar stays on its build, busy {} times when asked to upgrade: {}; the next spyc asks it again",
                    tries.len(),
                    counted(&tries)
                ));
                true
            }
            // The wait has ended, not the jar: an answer that comes later
            // still reaches its tab's connection.
            Looked::Short(UpgradeAnswer::NoAnswer) => {
                ups.busy.remove(&id);
                ups.settled.insert(id);
                self.state.flash_info(format!(
                    "{shown}: its jar hasn't answered an upgrade in {} s; the next spyc asks it again",
                    UPGRADE_WAIT.as_secs()
                ));
                true
            }
            Looked::Short(answer) => {
                let why = match answer {
                    UpgradeAnswer::Refused(why) => why,
                    other => format!("{other:?}"),
                };
                ups.stopped = Some(why.clone());
                self.state.flash_error(format!(
                    "jar upgrade stopped: {shown}'s jar: {why}; the other jars run on their build"
                ));
                true
            }
        }
    }
}

/// What a busy jar's tries were answered, for the user to read: each text
/// once, in the order first heard, with how often when more than once. Texts
/// are told apart only to be shown; nothing is decided from what one says.
fn counted(tries: &[String]) -> String {
    let mut heard: Vec<(&str, usize)> = Vec::new();
    for text in tries {
        match heard.iter_mut().find(|(t, _)| t == text) {
            Some((_, n)) => *n += 1,
            None => heard.push((text, 1)),
        }
    }
    let shown: Vec<String> = heard
        .into_iter()
        .map(|(text, n)| match n {
            1 => text.to_string(),
            n => format!("{text} ({n} times)"),
        })
        .collect();
    shown.join("; ")
}

/// On the worker: what the jar at `socket` runs; when not `build`, its
/// upgrade to `entry`, confirmed by the build its `upgraded` frame names, its
/// answer waited for `wait` at most.
fn look(
    signals: &Signals,
    socket: &std::path::Path,
    entry: &std::path::Path,
    build: &str,
    wait: Duration,
) -> Looked {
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
    match signals.upgrade(entry, wait) {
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
        let (tabs, now) = ([tab("a"), tab("b")], Instant::now());
        assert_eq!(choose(&tabs, &ups, now), (Some("b"), None));
        ups.settled.insert("b".into());
        assert_eq!(choose(&tabs, &ups, now), (None, None));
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
                    UPGRADE_WAIT,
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
                look(&signals, &socket, &named, "next", UPGRADE_WAIT)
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
    /// (`look_at_next_jar`) has one of its own, which passes
    /// `upgrade_target`'s entry. Fails closed: each is found once.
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
                    let handed = t.contains(".look_at_next_jar(");
                    if built || asked || looked || chosen || handed {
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
                "app/jar_upgrades.rs: match signals.upgrade(entry, wait) {",
                "app/jar_upgrades.rs: move || (id, label, look(&signals, &socket, &entry, &build, wait)),",
                "app/jar_upgrades.rs: self.look_at_next_jar(entry, UPGRADE_WAIT, now, ctx);",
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

    /// #1962: a jar that gave no answer in time says nothing of the others:
    /// upgrades go on with the next tab, the silent one is left for the next
    /// spyc, and the user hears which it was.
    #[test]
    fn a_jar_that_doesnt_answer_stops_no_other_tabs_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let silent = Looked::Short(UpgradeAnswer::NoAnswer);
        assert!(app.land_jar_upgrade("a".into(), "tab-a", silent), "said");
        let ups = &app.runtime.jar_upgrades;
        assert!(ups.stopped.is_none(), "upgrades stopped: {:?}", ups.stopped);
        assert_eq!(
            choose(&[tab("a"), tab("b")], ups, Instant::now()),
            (Some("b"), None),
            "the next tab's jar is asked, and the silent one isn't again"
        );
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("tab-a") && said.contains("answer") && said.contains("next spyc"),
            "{said}"
        );
    }

    /// #2345, owner ruling 76.6: a jar busy past its last try is said to have
    /// stayed on its build, with what each try was answered, a reason given
    /// more than once counted, and upgrades go on.
    #[test]
    fn a_jar_busy_past_its_last_try_says_what_each_try_met() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let ended = "/x/spyc-jar was ended by signal 9 as it checked the handover";
        let holder = "/x/spyc-jar couldn't hold the handover now";
        for (at, why) in [ended, holder, ended, ended].into_iter().enumerate() {
            let busy = Looked::Short(UpgradeAnswer::Busy(why.into()));
            let drawn = app.land_jar_upgrade("a".into(), "tab-a", busy);
            assert_eq!(drawn, at == BUSY_RETRY.len(), "try {at}: said at the last");
        }
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("tab-a") && said.contains("busy 4 times") && said.contains("next spyc"),
            "{said}"
        );
        assert!(said.contains(&format!("{ended} (3 times)")), "{said}");
        assert!(
            said.contains(holder) && !said.contains(&format!("{holder} (")),
            "{said}"
        );
        assert_eq!(said.matches(ended).count(), 1, "said once: {said}");
        let ups = &app.runtime.jar_upgrades;
        assert!(ups.stopped.is_none() && ups.settled.contains("a"));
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

    #[test]
    fn a_busy_jar_waits_out_its_pause_and_says_when() {
        let now = Instant::now();
        let mut ups = JarUpgrades::default();
        ups.busy
            .insert("a".into(), (vec![], now + Duration::from_secs(10)));
        ups.busy
            .insert("b".into(), (vec![], now + Duration::from_secs(5)));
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
