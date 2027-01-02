//! spyc upgrades the jars it owns to the build it starts jars from, so agents
//! started on one install run on under the next with nothing restarted
//! (`JAR_PROTOCOL.md` R33: same PID, program and connections). Once startup has
//! settled and the jar store has this build's entry, the loop looks at one tab
//! at a time, on a worker: a jar on this build already is left alone, any other
//! is asked to upgrade, and its `upgraded` answer must name this build.
//!
//! Never the jar of a background task or a `!` command, which is short-lived and
//! keeps the build it started with (#2068). Never a jar mid-turn (its tab working, waiting on the user or on its
//! background work), one still starting, one on a newer version than this
//! spyc's (#1439), or one another spyc owns (only a tab this spyc holds is
//! looked at). One look at a time, though not one upgrade: a
//! jar that hasn't answered and ran its old build when its wait ended may still
//! take its upgrade, however many others have been asked since. A busy refusal
//! (no safe point in time) is asked again after a growing pause, a bounded
//! number of times, then left for the next start, the user told what each try
//! was answered. A rejected or failed upgrade stops upgrades for the session:
//! each jar runs on the build it has.
//!
//! A clock bounds the wait for an answer and concludes nothing (#1962). What a
//! jar that gave none runs by then, as the kernel says ([`image`]), decides
//! what comes next. On its old build, it never took the upgrade: it says
//! nothing of the new binary, and the others are asked. On the new one, or
//! when that can't be told, the binary may hang every jar that takes it: no
//! other is asked until this one answers. A jar whose connection is lost before
//! it answers is looked at the same way, and can't answer any more: unless it
//! runs its old build still, upgrades stop for the session (#2483). The worker
//! waits on for a late answer, which lands as any other does.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::pane::jar::image::{self, Image, Runs};
use crate::pane::jar::store::Binary;
use crate::pane::jar::{JarProcess, Signals, UPGRADE_WAIT, UpgradeAnswer};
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
    /// Tabs whose jar hasn't answered, and what it ran when the wait ended.
    silent: HashMap<String, Runs>,
    /// Why upgrades stopped this session.
    stopped: Option<String>,
    /// That a jar on a newer build stays on it has been said.
    newer_said: bool,
    /// That starts wait for a slow `spyc-jar` has been said
    /// (`pane_starts::store_wait`).
    pub(super) store_wait_said: bool,
    /// The store's fallback to the `spyc-jar` beside spyc has been said.
    store_said: bool,
}

impl JarUpgrades {
    /// Whether another jar may be looked at: upgrades haven't stopped, no look
    /// is under way, and no jar that may run the new build has yet to answer.
    fn may_look(&self) -> bool {
        self.stopped.is_none()
            && self.in_flight.is_none()
            && self.silent.values().all(|runs| *runs == Runs::Old)
    }
}

/// What one tab's look came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Looked {
    /// Its jar runs this build already.
    Current,
    /// Its jar runs this build now.
    Upgraded(String),
    /// Its jar runs a newer version than this build, and isn't asked (#1439).
    Newer { jar: String, build: String },
    /// Its jar's answer short of that, or the tab's end.
    Short(UpgradeAnswer),
    /// Its jar hasn't answered in time, and runs this.
    Silent(Runs),
    /// Its jar's connection was lost before an answer, and its process runs
    /// this.
    Lost(Runs),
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
/// `spyc-jar` beside spyc or any other path, so an upgrade reads no file system
/// but the store's (a hung mount elsewhere can't hold it).
fn upgrade_target(binary: Option<Binary>) -> Option<PathBuf> {
    match binary? {
        Binary::Entry(entry) => Some(entry),
        Binary::Beside(..) | Binary::None(_) | Binary::Short(_) => None,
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
        if !self.runtime.jar_upgrades.may_look() || !self.settled_for_upgrades() {
            return;
        }
        let Some(entry) = upgrade_target(crate::pane::jar::store::ready()) else {
            return;
        };
        self.look_at_next_jar(entry, UPGRADE_WAIT, now, ctx);
    }

    /// Look at the next tab's jar on a worker, and ask it to upgrade to
    /// `entry` when it runs another build, its answer waited for `wait` at
    /// most. Whether there was one to look at. A jar that doesn't answer in
    /// time lands twice: as silent, then with its answer, however late.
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
        let Some((id, label, signals, socket, jar)) = self.next_jar_to_look_at(now, ctx) else {
            return false;
        };
        let build = entry
            .parent()
            .and_then(std::path::Path::file_name)
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.runtime.jar_upgrades.in_flight = Some(id.clone());
        let results = || {
            self.runtime
                .jar_upgrade_results
                .sender_waking(self.loop_waker(Wake::PaneStart))
        };
        let (silent, tab) = (results(), (id.clone(), label.clone()));
        let waited = move |looked| {
            let _ = silent.send((tab.0, tab.1, looked));
        };
        let tab = (id.clone(), label.clone());
        spawn_worker(
            results(),
            move || {
                let looked = look(&signals, &socket, jar, &entry, &build, wait, waited);
                (id, label, looked)
            },
            |why| (tab.0, tab.1, Looked::Short(UpgradeAnswer::Refused(why))),
        );
        true
    }

    /// Say, once a session, that jars start from the `spyc-jar` beside spyc
    /// because the store's copy couldn't be used, and why: the user hears it,
    /// not only `:stderr`. It waits while an error shows. Whether it said it now.
    fn say_store_fallback(&mut self, binary: Option<&Binary>) -> bool {
        let Some(Binary::Beside(at, why)) = binary else {
            return false;
        };
        if self.state.error_shows()
            || std::mem::replace(&mut self.runtime.jar_upgrades.store_said, true)
        {
            return false;
        }
        self.state.flash_info(format!(
            "jars will start from {}: spyc's stored copy can't be used ({why})",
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
    ) -> Option<(String, String, Signals, PathBuf, Option<JarProcess>)> {
        let entries: Vec<_> = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            // One on another host has no socket here, and its jar takes no build
            // from here.
            .filter(|e| {
                !e.pane.is_closed()
                    && e.pane.host.jar_signals().is_some()
                    && e.pane.jar_socket().is_some()
            })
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
            entry.pane.host.jar_facts().process,
        ))
    }

    /// What the looks found. Whether there is anything to draw.
    pub(crate) fn apply_jar_upgrades(&mut self) -> bool {
        let landed = self.runtime.jar_upgrade_results.drain();
        let mut drawn = false;
        for (id, shown, looked) in landed {
            let ups = &mut self.runtime.jar_upgrades;
            // A late answer lands while another tab's look may be under way.
            if ups.in_flight.as_ref() == Some(&id) {
                ups.in_flight = None;
            }
            let origin = self.tab_origin(&id);
            drawn |= self.noting_from(Some(origin), |app| app.land_jar_upgrade(id, &shown, looked));
        }
        drawn
    }

    fn land_jar_upgrade(&mut self, id: String, shown: &str, looked: Looked) -> bool {
        let ups = &mut self.runtime.jar_upgrades;
        let late = ups.silent.remove(&id).is_some();
        match looked {
            Looked::Current | Looked::Short(UpgradeAnswer::Ended) | Looked::Lost(Runs::Old) => {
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
            Looked::Newer { jar, build } => {
                ups.busy.remove(&id);
                ups.settled.insert(id);
                if std::mem::replace(&mut ups.newer_said, true) {
                    return false;
                }
                self.state
                    .flash_info(format!("{shown}: its jar runs {jar}, newer than {build}"));
                true
            }
            Looked::Short(UpgradeAnswer::Busy(why)) if late => {
                self.state
                    .flash_info(format!("{shown}: its jar stays on its build: {why}"));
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
                // The reason first: a status line may show no more (#2564).
                self.state.flash_info(format!(
                    "{shown}'s jar not upgraded: {}; busy {} times",
                    counted(&tries),
                    tries.len()
                ));
                true
            }
            // The wait has ended, not the jar: its answer lands when it comes.
            Looked::Silent(runs) => {
                ups.busy.remove(&id);
                ups.settled.insert(id.clone());
                ups.silent.insert(id, runs);
                self.say_silent(shown, runs);
                true
            }
            Looked::Lost(Runs::New | Runs::Unknown) => {
                self.stop_jar_upgrades(shown, "its connection was lost before it answered");
                true
            }
            Looked::Short(UpgradeAnswer::Refused(why)) => {
                self.stop_jar_upgrades(shown, &why);
                true
            }
            // `look` gives the rest a result of its own each.
            Looked::Short(answer) => {
                self.stop_jar_upgrades(shown, &format!("{answer:?}"));
                true
            }
        }
    }

    /// Say that a tab's jar hasn't answered in time, and what that means for
    /// the others.
    fn say_silent(&mut self, shown: &str, runs: Runs) {
        match runs {
            Runs::Old => self.state.flash_info(format!(
                "{shown}: its jar hasn't answered an upgrade in {} s and still runs its old build",
                UPGRADE_WAIT.as_secs()
            )),
            Runs::New => self.state.flash_error(format!(
                "{shown}: its jar runs the new build but isn't answering; the other jars wait for it"
            )),
            Runs::Unknown => self.state.flash_error(format!(
                "{shown}: its jar isn't answering; the other jars wait for it"
            )),
        }
    }

    /// Ask no jar again this session, and say why.
    fn stop_jar_upgrades(&mut self, shown: &str, why: &str) {
        self.runtime.jar_upgrades.stopped = Some(why.to_string());
        self.state
            .flash_error(format!("jar upgrade stopped at {shown}: {why}"));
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

/// Whether `named`, the build the jar at `socket` says it runs, is a copy it
/// made of `entry` beside its socket, as a jar started outside any store does
/// (#2069): the same bytes, in a file only this user can have put there. The
/// name is the jar's word, so one that is more than a file's name is none.
pub(super) fn own_copy(named: &str, socket: &Path, entry: &Path) -> bool {
    let mut parts = Path::new(named).components();
    let plain = matches!((parts.next(), parts.next()), (Some(Component::Normal(one)), None) if one == named);
    let (true, Some(sockets)) = (plain, socket.parent()) else {
        return false;
    };
    let copies = sockets.join(spyc_jar::store::COPIES);
    let copy = copies.join(named).join(spyc_jar::store::ENTRY_FILE);
    crate::state::private::jar_path(entry)
        .is_ok_and(|entry| spyc_jar::store::still_a_copy_of(&copy, &entry, &copies))
}

/// That the jar `says` a newer version than `build`'s, the store entry's: a
/// running tab is never moved to an older build on its own (#1439). A jar
/// outside a store has no version in its build's name, and says it first in its
/// `jar` field. One that says neither, a stopped one, is known by the entry its
/// process `runs`; one no version is found for is upgraded as any other.
fn newer(
    says: &[(String, String)],
    runs: impl FnOnce() -> Option<String>,
    build: &str,
) -> Option<Looked> {
    use crate::version_order::{of_build, older};
    let field = |name: &str| {
        says.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    let ours = of_build(build)?;
    let named = field("build").and_then(of_build);
    let jar = named
        .or_else(|| field("jar")?.split(' ').next()?.parse().ok())
        .or_else(|| of_build(&runs()?))?;
    older(&ours, &jar).then(|| Looked::Newer {
        jar: spyc_jar::clean::shown_name(&jar.to_string()),
        build: ours.to_string(),
    })
}

/// On the worker: what the jar at `socket` runs; when not `build`, nor its own
/// copy of it ([`own_copy`]), nor a newer version ([`newer`]), its upgrade to
/// `entry`, confirmed by the build its `upgraded` frame names. An answer that
/// hasn't come after `wait` is told to `waited`, with what the jar's process,
/// `jar`, runs then, and waited for on.
fn look(
    signals: &Signals,
    socket: &std::path::Path,
    jar: Option<JarProcess>,
    entry: &std::path::Path,
    build: &str,
    wait: Duration,
    waited: impl FnOnce(Looked),
) -> Looked {
    let says = crate::pane::jar::place::describe(socket).unwrap_or_default();
    let ours = |named: &str| named == build || own_copy(named, socket, entry);
    if says.iter().any(|(k, v)| k == "build" && ours(v)) {
        return Looked::Current;
    }
    if let Some(newer) = newer(&says, || image::entry_of(jar), build) {
        return newer;
    }
    let before = Image::of_jar(jar);
    // The jar's `upgraded` frame names the build it resumed as, the same name
    // its description gives: no second, clocked look.
    let read = |answer| match answer {
        UpgradeAnswer::Upgraded(now) if ours(&now) => Looked::Upgraded(build.to_string()),
        UpgradeAnswer::Upgraded(now) => Looked::Short(UpgradeAnswer::Refused(format!(
            "it resumed as {}, not {build}",
            if now.is_empty() {
                "nothing it would name"
            } else {
                &now
            }
        ))),
        UpgradeAnswer::NoAnswer => Looked::Silent(image::runs(before, entry)),
        UpgradeAnswer::Lost => Looked::Lost(image::runs(before, entry)),
        other => Looked::Short(other),
    };
    let looked = read(signals.upgrade(entry, wait));
    if !matches!(looked, Looked::Silent(_)) {
        return looked;
    }
    waited(looked);
    read(signals.late_upgrade_answer())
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

    /// An upgrade the jar confirms (its `upgraded` frame names the build it
    /// resumed as) is an upgrade, however slow the jar is to describe itself
    /// after: the fake jar never answers a lookup.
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
                    None,
                    std::path::Path::new("/store/2.5.0-test-0123456789ab/spyc-jar"),
                    &build,
                    UPGRADE_WAIT,
                    |_| {},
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

    /// #1439: a jar's version is its entry's, or, outside a store, the one its
    /// `jar` field starts with. Only a newer one is left alone: not the same
    /// version from other sources, nor a jar or an entry that names none.
    #[test]
    fn only_a_jar_that_says_a_newer_version_is_left_on_it() {
        let ours = "3.0.0-rc.2-0123456789ab";
        let left = |build: &str, jar: &str, entry: &str| {
            let says =
                [("build", build), ("jar", jar)].map(|(k, v)| (k.to_string(), v.to_string()));
            newer(&says, || None, entry).is_some()
        };
        assert!(left("3.0.0-aaaaaaaaaaaa", "3.0.0 /s/spyc-jar", ours));
        assert!(left("", "3.0.0 /usr/bin/spyc-jar", ours));
        assert!(left("spyc-jar.1.a", "3.0.0 /r/spyc-jar", ours));
        assert!(!left(
            "3.0.0-rc.2-aaaaaaaaaaaa",
            "3.0.0-rc.2 /s/spyc-jar",
            ours
        ));
        assert!(!left(
            "3.0.0-rc.1-aaaaaaaaaaaa",
            "3.0.0-rc.1 /s/spyc-jar",
            ours
        ));
        assert!(!left("", "", ours));
        assert!(!left(
            "3.0.0-aaaaaaaaaaaa",
            "3.0.0 /s/spyc-jar",
            "new-build"
        ));
    }

    /// #2069: only a copy beside the jar's socket with the entry's bytes is the
    /// entry, and a name that leads anywhere else is no copy's, whatever is
    /// there.
    #[test]
    fn a_jars_own_copy_is_one_with_the_entrys_bytes_beside_its_socket() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let binary = |dir: &Path, bytes: &str, open: u32| {
            std::fs::create_dir_all(dir).unwrap();
            mode(dir, 0o700);
            let file = dir.join(spyc_jar::store::ENTRY_FILE);
            std::fs::write(&file, bytes).unwrap();
            mode(&file, open);
            file
        };
        let entry = binary(&tmp.path().join("store/new-build"), "new", 0o700);
        let sockets = tmp.path().join("jars");
        let copies = sockets.join(spyc_jar::store::COPIES);
        binary(&copies.join("spyc-jar.1.a"), "new", 0o555);
        binary(&copies.join("spyc-jar.1.b"), "old", 0o555);
        binary(&sockets.join("elsewhere"), "new", 0o555);
        mode(&copies, 0o700);
        let copy = |named: &str| own_copy(named, &sockets.join("tab.sock"), &entry);
        assert!(copy("spyc-jar.1.a"), "a copy of the entry");
        assert!(!copy("spyc-jar.1.b"), "other bytes");
        let whole = sockets.join("elsewhere");
        for named in [
            "",
            ".",
            "..",
            "spyc-jar.1.a/",
            "./spyc-jar.1.a",
            "../elsewhere",
            "spyc-jar.1.a/../../elsewhere",
            whole.to_str().unwrap(),
            "spyc-jar.1.c",
        ] {
            assert!(!copy(named), "{named:?}");
        }
    }

    /// The state root swapped for a link to another folder after spyc's start
    /// checked and held it, that folder holding a file in the store entry's
    /// place, as another user who can write above the root can: the path an
    /// upgrade names to the jar leads to the checked entry, never to theirs.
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
                look(
                    &signals,
                    &socket,
                    None,
                    &named,
                    "next",
                    UPGRADE_WAIT,
                    |_| {},
                )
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

    /// An upgrade names an entry of the store, never the `spyc-jar` beside
    /// spyc, and nothing when the store has no answer yet.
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
                "app/jar_upgrades.rs: let looked = look(&signals, &socket, jar, &entry, &build, wait, waited);",
                "app/jar_upgrades.rs: let looked = read(signals.upgrade(entry, wait));",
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

    /// A request built inside a call or an `if let` is found; a pattern isn't.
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

    /// The store's fallback to the `spyc-jar` beside spyc is said to the user,
    /// once, with its reason.
    #[test]
    fn the_stores_fallback_is_said_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let beside = Binary::Beside(
            PathBuf::from("/opt/spyc/spyc-jar"),
            "/x build-info failed: exit status: 126".into(),
        );
        assert!(!app.say_store_fallback(None));
        assert!(app.say_store_fallback(Some(&beside)));
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("/opt/spyc/spyc-jar") && said.contains("build-info failed"),
            "{said}"
        );
        assert!(!app.say_store_fallback(Some(&beside)), "said once");
    }

    /// A put's error and the store's notice in one pass of the loop: the error is
    /// what the frame shows, and the notice comes once a key took the error away.
    #[test]
    fn the_stores_fallback_takes_no_errors_place() {
        use crate::app::inventory_ops::InventoryOutcome;
        let root = tempfile::tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let mut app = App::test_app(root.path().to_path_buf());
            let beside = Binary::Beside(PathBuf::from("/opt/spyc/spyc-jar"), "no room".into());
            app.file_inventory_outcome(InventoryOutcome::Put {
                count: 0,
                put: Vec::new(),
                failed: 1,
                err: Some("File too large".into()),
                in_the_way: None,
                lost: 0,
                refused: None,
                archive: None,
                dest_dir: root.path().to_path_buf(),
            });
            assert!(app.apply_inventory_outcomes());
            app.say_store_fallback(Some(&beside));
            let shown = last_row(&mut app);
            assert!(shown.contains("File too large"), "{shown}");
            let key = crossterm::event::KeyCode::Char('j');
            app.handle_key(key.into()).unwrap();
            app.say_store_fallback(Some(&beside));
            let shown = last_row(&mut app);
            assert!(shown.contains("jars will start from"), "{shown}");
        });
    }

    /// What the bottom row of a frame drawn now says.
    fn last_row(app: &mut App) -> String {
        let backend = ratatui::backend::TestBackend::new(100, 12);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        (0..100).map(|x| buf[(x, 11)].symbol()).collect()
    }

    /// A rejected or failed upgrade stops upgrades for this session only, and a
    /// jar busy past its last pause is left for the next start. Nothing of
    /// either is saved: the next spyc asks every jar again.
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

    /// #1962: a jar that gave no answer in time and runs its old build says
    /// nothing of the others: upgrades go on with the next tab, the silent one
    /// is left for the next spyc, and the user hears which it was.
    #[test]
    fn a_silent_jar_on_its_old_build_stops_no_other_tabs_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let silent = Looked::Silent(Runs::Old);
        assert!(app.land_jar_upgrade("a".into(), "tab-a", silent), "said");
        let ups = &app.runtime.jar_upgrades;
        assert!(ups.may_look(), "upgrades stopped: {:?}", ups.stopped);
        assert_eq!(
            choose(&[tab("a"), tab("b")], ups, Instant::now()),
            (Some("b"), None),
            "the next tab's jar is asked, and the silent one isn't again"
        );
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("tab-a")
                && said.contains("hasn't answered")
                && said.contains("still runs its old build"),
            "{said}"
        );
    }

    /// Land `looked` for tab `id` as the loop does, and give what was said.
    fn landed(app: &mut App, id: &str, looked: Looked) -> String {
        let tab = (id.to_string(), format!("tab-{id}"), looked);
        app.runtime.jar_upgrade_results.land(tab);
        app.apply_jar_upgrades();
        app.flash_text().unwrap_or_default().to_string()
    }

    /// #1962: a silent jar that runs the new build, or can't be told not to,
    /// holds the others back until it answers, and the user hears both.
    #[test]
    fn a_silent_jar_that_may_run_the_new_build_holds_the_others_until_it_answers() {
        let busy = || Looked::Short(UpgradeAnswer::Busy("no safe point".into()));
        for (runs, says) in [
            (Runs::New, "its jar runs the new build but isn't answering"),
            (Runs::Unknown, "its jar isn't answering"),
        ] {
            for (answer, then) in [
                (Looked::Upgraded("next".into()), "its jar runs next now"),
                (busy(), "its jar stays on its build: no safe point"),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let mut app = App::test_app(dir.path().to_path_buf());
                let said = landed(&mut app, "a", Looked::Silent(runs));
                assert!(
                    said.contains("tab-a")
                        && said.contains(says)
                        && said.contains("the other jars wait"),
                    "{said}"
                );
                assert!(!app.runtime.jar_upgrades.may_look(), "{runs:?}: held");
                app.state.note_flash_drawn();
                let said = landed(&mut app, "a", answer);
                assert!(said.contains("tab-a") && said.contains(then), "{said}");
                assert!(app.runtime.jar_upgrades.may_look(), "{runs:?}: let go");
            }
        }
    }

    /// A late answer lands on its own tab: another tab's look goes on, a
    /// refusal is said and stops upgrades as one in time does, and a busy one
    /// isn't asked again.
    #[test]
    fn a_late_answer_is_said_and_leaves_another_tabs_look_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        landed(&mut app, "a", Looked::Silent(Runs::Old));
        app.runtime.jar_upgrades.in_flight = Some("b".into());
        let refused = Looked::Short(UpgradeAnswer::Refused("not this one".into()));
        let said = landed(&mut app, "a", refused);
        let ups = &app.runtime.jar_upgrades;
        assert_eq!(ups.in_flight.as_deref(), Some("b"), "b's look goes on");
        assert!(
            said.contains("tab-a") && said.contains("not this one"),
            "{said}"
        );
        assert!(ups.stopped.is_some());

        let mut app = App::test_app(dir.path().to_path_buf());
        landed(&mut app, "a", Looked::Silent(Runs::Old));
        let busy = Looked::Short(UpgradeAnswer::Busy("no safe point".into()));
        let said = landed(&mut app, "a", busy);
        assert!(said.contains("no safe point"), "{said}");
        let ups = &app.runtime.jar_upgrades;
        assert!(ups.busy.is_empty() && ups.settled.contains("a"));
    }

    /// #2483: a jar lost before it answered stops upgrades unless it runs its
    /// old build still; a tab that ended says nothing of the binary.
    #[test]
    fn a_jar_lost_before_it_answered_stops_upgrades_unless_it_runs_its_old_build() {
        for (looked, goes_on) in [
            (Looked::Lost(Runs::Unknown), false),
            (Looked::Lost(Runs::New), false),
            (Looked::Lost(Runs::Old), true),
            (Looked::Short(UpgradeAnswer::Ended), true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = App::test_app(dir.path().to_path_buf());
            let said = landed(&mut app, "a", looked.clone());
            assert_eq!(app.runtime.jar_upgrades.may_look(), goes_on, "{looked:?}");
            let stopped = said.contains("jar upgrade stopped at tab-a");
            assert_eq!(stopped, !goes_on, "{looked:?}: {said}");
        }
    }

    /// #2345: a jar busy past its last try is said to have stayed on its build,
    /// with what each try was answered, a reason given more than once counted,
    /// and upgrades go on.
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
            said.contains("tab-a's jar not upgraded") && said.contains("busy 4 times"),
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
        // #2564: what an 80-column status line shows of it tells the reason.
        let shown: String = said.chars().take(80).collect();
        assert!(
            shown.contains("tab-a") && shown.contains("ended by signal 9"),
            "{shown}"
        );
    }

    /// #2564: a refusal, late or not, says nothing of a build the other jars
    /// run on: some may have upgraded meanwhile.
    #[test]
    fn a_refusal_after_another_jar_upgraded_says_nothing_of_the_others_builds() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        landed(&mut app, "a", Looked::Silent(Runs::Old));
        landed(&mut app, "b", Looked::Upgraded("next".into()));
        let refused = Looked::Short(UpgradeAnswer::Refused("not this one".into()));
        let said = landed(&mut app, "a", refused);
        assert_eq!(said, "jar upgrade stopped at tab-a: not this one");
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
