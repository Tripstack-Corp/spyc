//! Upgrades of real jars, one of them stopped (`SIGSTOP`) and so answering
//! nothing (#1962): the wait for it ends, the other tabs' jars are upgraded in
//! turn, and the stopped one, continued, takes the upgrade it was asked for.

use super::super::jar_upgrades::{JarUpgrades, Looked};
use super::super::run::RunCtx;
use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, shows, tabs};
use super::*;
use crate::pane::jar::{UPGRADE_WAIT, UpgradeAnswer};
use rustix::process::{Pid, Signal, kill_process};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the stopped jar's answer is waited for: it can't come.
const SHORT: Duration = Duration::from_secs(1);
/// Past every pause before a busy jar may be asked again.
const PAST_ANY_PAUSE: Duration = Duration::from_mins(10);

/// An entry `name` of the jar store at `root`, holding this build's jar: a
/// jar names the entry it runs from as its build.
fn entry(root: &Path, name: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(root.join(spyc_jar::store::MARKER), "").unwrap();
    let file = dir.join(spyc_jar::store::ENTRY_FILE);
    crate::fork_lock::copy_program(built_jar(), &file).unwrap();
    for path in [root, &dir, &file] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    file
}

/// What the jar at `socket` says of itself under `key`, if it answers.
fn says(socket: &Path, key: &str) -> Option<String> {
    let fields = spyc_jar::client::describe(socket).ok()?;
    fields.into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// A jar stopped until this drops, so its directory's sweep can end it.
struct Stopped(Pid);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = kill_process(self.0, Signal::CONT);
    }
}

/// Open a jarred tab whose program has said it runs, and give the tab's id
/// and its jar's socket.
fn open(app: &mut App, dir: &Path) -> (String, PathBuf) {
    assert!(app.open_pane_tab_in("sh -c 'echo ready; exec cat'", dir));
    land(app);
    shows(app, "ready");
    let tab = tabs(app).active_entry_mut();
    let socket = tab.pane.jar_socket().expect("a jarred tab").to_path_buf();
    (tab.info.id.clone(), socket)
}

/// Look at the next jar, as the loop does, a busy one's pause taken as past,
/// and land what came of it: the tab's id and the look, or nothing when no
/// jar is left to look at.
fn next_look(app: &mut App, entry: &Path, wait: Duration) -> Option<(String, Looked)> {
    let mut ctx = RunCtx::for_test();
    let now = ctx.last_refresh + PAST_ANY_PAUSE;
    if !app.look_at_next_jar(entry.to_path_buf(), wait, now, &mut ctx) {
        return None;
    }
    let results = &mut app.runtime.jar_upgrade_results;
    results.wait_for_one();
    let (id, label, looked) = results.drain().pop().expect("the look's result");
    results.land((id.clone(), label, looked.clone()));
    app.apply_jar_upgrades();
    Some((id, looked))
}

/// #1962: tab a's jar is stopped, so its answer doesn't come within the wait.
/// Tab b's jar is asked next all the same, and upgraded. Continued, a's jar
/// takes the upgrade it was asked for, its program untouched, and the next
/// spyc finds it on the new build.
#[test]
fn a_stopped_jar_stops_no_other_jars_upgrade_and_takes_its_own_once_continued() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let store = dir.path().join("store");
        let (old, new) = (entry(&store, "old-build"), entry(&store, "new-build"));
        let mut app = jar_app(dir.path(), old, crate::pane::jar::place::HOLD);
        let (a, a_socket) = open(&mut app, dir.path());
        let (b, b_socket) = open(&mut app, dir.path());
        assert_eq!(
            says(&a_socket, "build").as_deref(),
            Some("old-build"),
            "premise: the jars run the old build"
        );
        let program = says(&a_socket, "program_pid");
        assert!(program.is_some(), "premise: the jar names its program");
        let jar = says(&a_socket, "pid")
            .and_then(|p| p.parse().ok())
            .and_then(Pid::from_raw)
            .expect("the jar names its pid");
        kill_process(jar, Signal::STOP).unwrap();
        let stopped = Stopped(jar);

        let silent = Looked::Short(UpgradeAnswer::NoAnswer);
        assert_eq!(
            next_look(&mut app, &new, SHORT),
            Some((a.clone(), silent)),
            "premise: the stopped jar is asked first, and doesn't answer"
        );
        let mut patience = crate::patience::Patience::new("tab b's jar to upgrade");
        loop {
            let (id, looked) = next_look(&mut app, &new, UPGRADE_WAIT)
                .expect("no other jar was asked once one didn't answer");
            assert_eq!(id, b, "the silent jar isn't asked again by this spyc");
            match looked {
                Looked::Upgraded(build) => {
                    assert_eq!(build, "new-build");
                    break;
                }
                // A loaded machine's answer: asked again, as the loop would.
                Looked::Short(UpgradeAnswer::Busy(why)) => patience.tick(|| why.clone()),
                other => panic!("tab b's jar: {other:?}"),
            }
        }
        assert_eq!(says(&b_socket, "build").as_deref(), Some("new-build"));
        assert_eq!(
            next_look(&mut app, &new, UPGRADE_WAIT),
            None,
            "all are done"
        );

        drop(stopped);
        eventually("the continued jar to take its upgrade", || {
            says(&a_socket, "build").as_deref() == Some("new-build")
        });
        assert_eq!(
            says(&a_socket, "program_pid"),
            program,
            "its program ran on"
        );
        // What the next spyc starts with: nothing settled, nothing stopped.
        app.runtime.jar_upgrades = JarUpgrades::default();
        assert_eq!(
            next_look(&mut app, &new, UPGRADE_WAIT),
            Some((a, Looked::Current)),
            "the next spyc finds it upgraded"
        );
    });
}
