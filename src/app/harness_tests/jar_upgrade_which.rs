//! Which jars spyc upgrades, with real ones: a jar that runs a copy of the
//! entry it was asked to take runs this build (#2069), one on a newer build is
//! never moved to an older one (#1439), and a background task's or a `!`
//! capture's is never asked (#2068).

use super::super::jar_upgrades::{JarUpgrades, Looked};
use super::jar_start::{built_jar, jar_app, short_dir};
use super::jar_upgrade_silent::{
    SHORT, Stopped, entry, flashed, jar_at, next_look, open, says, upgrades,
};
use crate::pane::jar::UPGRADE_WAIT;

/// #2069: a jar started from outside any store takes an upgrade by copying the
/// entry beside its socket, and names the copy. That is the build it was asked
/// to take: the next tab's jar is asked too, and the next spyc finds both on
/// this build.
#[test]
fn a_jar_that_resumed_as_its_own_copy_of_the_entry_counts_as_upgraded() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let new = entry(&dir.path().join("store"), "new-build");
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (a, a_socket) = open(&mut app, dir.path());
        let (b, _) = open(&mut app, dir.path());
        assert_eq!(
            says(&a_socket, "build").as_deref(),
            Some(""),
            "premise: the jar runs from outside a store"
        );
        let program = says(&a_socket, "program_pid");

        upgrades(&mut app, &new, &a);
        let copy = says(&a_socket, "build").unwrap_or_default();
        assert!(
            copy.starts_with("spyc-jar."),
            "premise: it runs a copy of its own: {copy:?}"
        );
        assert_eq!(
            says(&a_socket, "program_pid"),
            program,
            "its program ran on"
        );
        let said = flashed(&app);
        assert!(said.contains("its jar runs new-build now"), "{said}");
        upgrades(&mut app, &new, &b);

        app.runtime.jar_upgrades = JarUpgrades::default();
        for id in [a, b] {
            assert_eq!(
                next_look(&mut app, &new, UPGRADE_WAIT),
                Some((id, Looked::Current)),
                "the next spyc finds it on this build"
            );
        }
    });
}

/// #1439: a running tab is never moved back to an older build on its own. A
/// jar on a newer build than this spyc's store has is left on it, and that is
/// said; one on the same version, built from other sources, is still upgraded.
#[test]
fn a_jar_on_a_newer_build_is_never_upgraded_to_an_older_entry() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let store = dir.path().join("store");
        let newer = entry(&store, "99.0.0-aaaaaaaaaaaa");
        let older = entry(&store, "98.0.0-bbbbbbbbbbbb");
        let same = entry(&store, "99.0.0-cccccccccccc");
        let mut app = jar_app(dir.path(), newer, crate::pane::jar::place::HOLD);
        let (id, socket) = open(&mut app, dir.path());
        let runs = || says(&socket, "build");
        assert_eq!(
            runs().as_deref(),
            Some("99.0.0-aaaaaaaaaaaa"),
            "premise: the jar names its entry"
        );

        next_look(&mut app, &older, UPGRADE_WAIT).expect("a tab to look at");
        assert_eq!(
            runs().as_deref(),
            Some("99.0.0-aaaaaaaaaaaa"),
            "moved to an older build"
        );
        let said = flashed(&app);
        assert!(said.contains("99.0.0") && said.contains("98.0.0"), "{said}");
        assert_eq!(
            next_look(&mut app, &older, UPGRADE_WAIT),
            None,
            "asked once a session"
        );

        app.runtime.jar_upgrades = JarUpgrades::default();
        upgrades(&mut app, &same, &id);
        assert_eq!(runs().as_deref(), Some("99.0.0-cccccccccccc"));
    });
}

/// #1439: a jar that can't say which build it runs, a stopped one, is known by
/// the store entry its process runs. One on a newer build is asked nothing, so
/// it doesn't take an older one once it is continued.
#[test]
fn a_stopped_jar_on_a_newer_build_is_not_asked_to_take_an_older_one() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let store = dir.path().join("store");
        let newer = entry(&store, "99.0.0-aaaaaaaaaaaa");
        let older = entry(&store, "98.0.0-bbbbbbbbbbbb");
        let mut app = jar_app(dir.path(), newer, crate::pane::jar::place::HOLD);
        let (id, socket) = open(&mut app, dir.path());
        let jar = jar_at(&socket);
        rustix::process::kill_process(jar, rustix::process::Signal::STOP).unwrap();
        let stopped = Stopped(jar);
        let (asked, looked) = next_look(&mut app, &older, SHORT).expect("a tab to look at");
        assert_eq!(asked, id);
        assert!(
            !matches!(looked, Looked::Silent(_)),
            "asked to take an older build: {looked:?}"
        );
        assert!(flashed(&app).contains("99.0.0"), "{}", flashed(&app));
        drop(stopped);
        assert_eq!(
            says(&socket, "build").as_deref(),
            Some("99.0.0-aaaaaaaaaaaa")
        );
    });
}

/// #2068: only tabs' jars are upgraded. A background task's and a `!`
/// capture's, which are short-lived, keep the build they started with.
#[test]
fn a_tasks_and_a_captures_jar_keep_the_build_they_started_with() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let store = dir.path().join("store");
        let (old, new) = (entry(&store, "old-build"), entry(&store, "new-build"));
        let mut app = jar_app(dir.path(), old, crate::pane::jar::place::HOLD);
        let (tab, tab_socket) = open(&mut app, dir.path());
        app.start_landed_capture("cat", "cat", "cat");
        app.background_capture();
        app.start_landed_capture("cat", "cat", "cat");
        let task = &app.runtime.background_tasks.tasks[0].host;
        let capture = &app.runtime.pending_capture.as_ref().unwrap().host;
        let others = [("task", task), ("capture", capture)].map(|(what, host)| {
            let socket = host.jar_socket().expect("premise: it runs in a jar");
            (what, socket.to_path_buf())
        });
        let builds = || others.each_ref().map(|(what, s)| (*what, says(s, "build")));
        let old = Some("old-build".to_string());
        let kept = [("task", old.clone()), ("capture", old)];
        assert_eq!(builds(), kept, "premise: they run the old build");

        upgrades(&mut app, &new, &tab);
        assert_eq!(
            next_look(&mut app, &new, UPGRADE_WAIT),
            None,
            "a jar that isn't a tab's was looked at"
        );
        assert_eq!(says(&tab_socket, "build").as_deref(), Some("new-build"));
        assert_eq!(builds(), kept);
    });
}
