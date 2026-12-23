//! Upgrades of real jars, the first asked giving no answer (#1962). One stopped
//! (`SIGSTOP`) runs its old build: the other tabs' jars are asked in turn, and
//! its own answer, a refusal too, is said once it is continued. One whose new
//! binary hangs, or ends, after the `exec` (#2483) is the only one it happens
//! to: no other is asked, unless the hung one answers after all.

use super::super::jar_upgrades::{JarUpgrades, Looked};
use super::super::run::RunCtx;
use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, shows, tabs};
use super::*;
use crate::pane::jar::image::Runs;
use crate::pane::jar::{UPGRADE_WAIT, UpgradeAnswer};
use crate::test_programs::held_until;
use rustix::process::{Pid, Signal, kill_process};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the stopped jar's answer is waited for: it can't come.
pub(super) const SHORT: Duration = Duration::from_secs(1);
/// Past every pause before a busy jar may be asked again.
const PAST_ANY_PAUSE: Duration = Duration::from_mins(10);

/// An entry `name` of the jar store at `root`, its file made by `fill`.
fn entry_of(root: &Path, name: &str, fill: impl FnOnce(&Path)) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(root.join(spyc_jar::store::MARKER), "").unwrap();
    let file = dir.join(spyc_jar::store::ENTRY_FILE);
    fill(&file);
    for path in [root, &dir, &file] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    file
}

/// An entry `name` of the jar store at `root`, holding this build's jar: a
/// jar names the entry it runs from as its build.
pub(super) fn entry(root: &Path, name: &str) -> PathBuf {
    entry_of(root, name, |file| {
        crate::fork_lock::copy_program(built_jar(), file).unwrap();
    })
}

/// The new build's entry in `dir`'s store, a stand-in: asked to do `step`, it
/// does `instead`; then, unless that ended it, and for every other step, it is
/// this build's jar, run from an entry of the same name.
fn stand_in(dir: &Path, step: &str, instead: &str) -> PathBuf {
    let real = entry(&dir.join("real"), "new-build");
    entry_of(&dir.join("store"), "new-build", |file| {
        let body = format!(
            "#!/bin/sh\ncase \"$1\" in {step}) {instead};; esac\nexec '{}' \"$@\"\n",
            real.display()
        );
        crate::fork_lock::write_file(file, body).unwrap();
    })
}

/// What the jar at `socket` says of itself under `key`, if it answers.
pub(super) fn says(socket: &Path, key: &str) -> Option<String> {
    let fields = spyc_jar::client::describe(socket).ok()?;
    fields.into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// A jar stopped until this drops, so its directory's sweep can end it.
pub(super) struct Stopped(pub(super) Pid);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = kill_process(self.0, Signal::CONT);
    }
}

/// The jar at `socket`, by the pid it names.
pub(super) fn jar_at(socket: &Path) -> Pid {
    says(socket, "pid")
        .and_then(|p| p.parse().ok())
        .and_then(Pid::from_raw)
        .expect("the jar names its pid")
}

/// A jar process that answers nothing, ended when this drops: its directory's
/// sweep can't ask it to end.
struct Hung(Pid);

impl Drop for Hung {
    fn drop(&mut self) {
        let _ = kill_process(self.0, Signal::KILL);
    }
}

/// Open a jarred tab whose program has said it runs, and give the tab's id
/// and its jar's socket.
pub(super) fn open(app: &mut App, dir: &Path) -> (String, PathBuf) {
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
pub(super) fn next_look(app: &mut App, entry: &Path, wait: Duration) -> Option<(String, Looked)> {
    begin(app, entry, wait).then(|| lands(app))
}

/// Begin a look at the next jar, if one may be looked at.
fn begin(app: &mut App, entry: &Path, wait: Duration) -> bool {
    let mut ctx = RunCtx::for_test();
    let now = ctx.last_refresh + PAST_ANY_PAUSE;
    app.look_at_next_jar(entry.to_path_buf(), wait, now, &mut ctx)
}

/// Land the next result of a look, one that landed behind it left for later.
fn lands(app: &mut App) -> (String, Looked) {
    let results = &mut app.runtime.jar_upgrade_results;
    eventually("a look to land", || !results.is_empty());
    let mut landed = results.drain().into_iter();
    let (id, label, looked) = landed.next().expect("the look's result");
    results.land((id.clone(), label, looked.clone()));
    app.apply_jar_upgrades();
    landed.for_each(|later| app.runtime.jar_upgrade_results.land(later));
    (id, looked)
}

/// Upgrade tab `id`'s jar, the next to be looked at, to the entry `new`.
pub(super) fn upgrades(app: &mut App, new: &Path, id: &str) {
    let mut patience = crate::patience::Patience::new("the other tab's jar to upgrade");
    loop {
        let (tab, looked) = next_look(app, new, UPGRADE_WAIT)
            .expect("no other jar was asked once one didn't answer");
        assert_eq!(tab, id, "the silent jar isn't asked again by this spyc");
        match looked {
            Looked::Upgraded(build) => {
                let entry = new.parent().unwrap().file_name().unwrap();
                assert_eq!(build, entry.to_string_lossy());
                return;
            }
            // A loaded machine's answer: asked again, as the loop would.
            Looked::Short(UpgradeAnswer::Busy(why)) => patience.tick(|| why.clone()),
            other => panic!("the other tab's jar: {other:?}"),
        }
    }
}

pub(super) fn flashed(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_string()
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
        let jar = jar_at(&a_socket);
        kill_process(jar, Signal::STOP).unwrap();
        let stopped = Stopped(jar);

        let silent = Looked::Silent(Runs::Old);
        assert_eq!(
            next_look(&mut app, &new, SHORT),
            Some((a.clone(), silent)),
            "premise: the stopped jar is asked first, and doesn't answer"
        );
        upgrades(&mut app, &new, &b);
        assert_eq!(says(&b_socket, "build").as_deref(), Some("new-build"));
        assert_eq!(
            next_look(&mut app, &new, UPGRADE_WAIT),
            None,
            "all are done"
        );

        drop(stopped);
        let upgraded = Looked::Upgraded("new-build".into());
        assert_eq!(lands(&mut app), (a.clone(), upgraded), "its late answer");
        assert!(flashed(&app).contains("its jar runs new-build now"));
        assert_eq!(says(&a_socket, "build").as_deref(), Some("new-build"));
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

/// A refusal that comes once the wait has ended is said, and stops upgrades as
/// one in time does: the next jar would meet the same binary.
#[test]
fn a_refusal_after_the_wait_is_said() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let old = entry(&dir.path().join("store"), "old-build");
        let new = stand_in(dir.path(), "validate-handover", "exit 1");
        let mut app = jar_app(dir.path(), old, crate::pane::jar::place::HOLD);
        let (a, a_socket) = open(&mut app, dir.path());
        open(&mut app, dir.path());
        let jar = jar_at(&a_socket);
        kill_process(jar, Signal::STOP).unwrap();
        let stopped = Stopped(jar);
        assert_eq!(
            next_look(&mut app, &new, SHORT),
            Some((a.clone(), Looked::Silent(Runs::Old))),
            "premise: the stopped jar doesn't answer in time"
        );
        drop(stopped);
        let (id, looked) = lands(&mut app);
        assert!(
            id == a && matches!(looked, Looked::Short(UpgradeAnswer::Refused(_))),
            "{looked:?}"
        );
        let said = flashed(&app);
        assert!(said.contains("jar upgrade stopped"), "{said}");
        assert!(!begin(&mut app, &new, UPGRADE_WAIT), "no other is asked");
    });
}

/// #1962's refuter: a new binary that passes its check and hangs once it is
/// the jar's image takes one tab. No other jar is asked while that one says
/// nothing; once it answers, the rest are.
#[test]
fn a_new_binary_that_hangs_after_the_exec_holds_the_other_jars_back_until_it_answers() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (hung, go) = (dir.path().join("hung"), dir.path().join("go"));
        let old = entry(&dir.path().join("store"), "old-build");
        let new = stand_in(
            dir.path(),
            "resume-handover",
            &format!(": > '{}'; {}", hung.display(), held_until(&go)),
        );
        let mut app = jar_app(dir.path(), old, crate::pane::jar::place::HOLD);
        let (a, a_socket) = open(&mut app, dir.path());
        let (b, b_socket) = open(&mut app, dir.path());
        let program = says(&a_socket, "program_pid");
        let _hung = Hung(jar_at(&a_socket));

        assert!(begin(&mut app, &new, UPGRADE_WAIT));
        eventually("tab a's jar to hang as the new binary", || hung.exists());
        let signals = tabs(&mut app).tabs()[0].pane.host.jar_signals();
        signals.expect("a jarred tab").time_out_upgrade();
        // The stand-in is a script: its image is the shell's, neither file.
        assert_eq!(lands(&mut app), (a.clone(), Looked::Silent(Runs::Unknown)));
        assert!(
            !begin(&mut app, &new, UPGRADE_WAIT),
            "another jar was asked to run the binary the first hangs in"
        );
        let said = flashed(&app);
        assert!(said.contains("no other jar is asked"), "{said}");
        assert_eq!(says(&b_socket, "build").as_deref(), Some("old-build"));

        std::fs::write(&go, "").unwrap();
        let upgraded = Looked::Upgraded("new-build".into());
        assert_eq!(lands(&mut app), (a, upgraded), "it answers after all");
        assert_eq!(
            says(&a_socket, "program_pid"),
            program,
            "its program ran on"
        );
        upgrades(&mut app, &new, &b);
    });
}

/// #2483: a new binary that ends once it is the jar's image takes one tab's
/// program, not every idle tab's.
#[test]
fn a_new_binary_that_ends_after_the_exec_is_asked_of_no_other_jar() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let old = entry(&dir.path().join("store"), "old-build");
        let new = stand_in(dir.path(), "resume-handover", "exit 9");
        let mut app = jar_app(dir.path(), old, crate::pane::jar::place::HOLD);
        let (a, _) = open(&mut app, dir.path());
        let (_, b_socket) = open(&mut app, dir.path());
        assert_eq!(
            next_look(&mut app, &new, UPGRADE_WAIT),
            Some((a, Looked::Lost(Runs::Unknown)))
        );
        assert!(
            !begin(&mut app, &new, UPGRADE_WAIT),
            "another jar was asked to run the binary that ended the first"
        );
        let said = flashed(&app);
        assert!(said.contains("jar upgrade stopped"), "{said}");
        assert_eq!(says(&b_socket, "build").as_deref(), Some("old-build"));
    });
}

/// A tab closed while its jar hangs in the new binary, then a quit (#2468):
/// the quit ends, and the kill is there for the jar to read once it goes on.
#[test]
fn a_tab_closed_as_its_jar_hangs_mid_upgrade_ends_once_the_jar_goes_on() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (hung, go) = (dir.path().join("hung"), dir.path().join("go"));
        let old = entry(&dir.path().join("store"), "old-build");
        let new = stand_in(
            dir.path(),
            "resume-handover",
            &format!(": > '{}'; {}", hung.display(), held_until(&go)),
        );
        let mut app = jar_app(dir.path(), old, crate::pane::jar::place::HOLD);
        let (_, socket) = open(&mut app, dir.path());
        let program: i32 = says(&socket, "program_pid").unwrap().parse().unwrap();
        let _hung = Hung(jar_at(&socket));
        assert!(begin(&mut app, &new, UPGRADE_WAIT));
        eventually("the jar to hang as the new binary", || hung.exists());
        app.drop_active_tab();
        app.run_teardown();
        assert!(
            crate::running::runs(program),
            "premise: the jar still hangs"
        );
        std::fs::write(&go, "").unwrap();
        eventually("the program to end once its jar goes on", || {
            !crate::running::runs(program)
        });
    });
}
