//! Whether another spyc runs a tab, as marks and sessions made by hand say.

use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;

use super::super::place::{HOLD, Place};
use super::{JarProcess, Start, Starter, path_in, run_by_no_other};
use crate::fork_lock::Fork as _;
use crate::pane::earlier::Forget;
use crate::state::sessions::{Manifest, parse_manifest};

/// A program of another spyc's, ended with the test.
struct Runs(std::process::Child);

impl Runs {
    fn new() -> Self {
        let sleeps = std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .fork_spawn();
        Self(sleeps.unwrap())
    }

    fn process(&self) -> JarProcess {
        crate::pane::jar::process_of(self.0.id()).unwrap()
    }

    fn ends(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        self.ends();
    }
}

/// A restart of the tab `b`, which was `a` before, in a state directory of its own.
struct Restart {
    place: Place,
    forget: Forget,
    dir: tempfile::TempDir,
}

impl Restart {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let place = Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.path().join("jars")],
            tokens: dir.path().join("jar-tokens"),
            hold: HOLD,
            repaint_hold: HOLD,
        };
        place.prepare().unwrap();
        let forget = Forget::default();
        forget.of_tab("new");
        forget.restarts("b");
        forget.replacing(["a".to_string(), "b".to_string()]);
        Self { place, forget, dir }
    }

    /// A start of `tab`, `replaces` its ids before, in a jar no spyc asked unless
    /// it runs `program`.
    fn start(&self, tab: &str, replaces: &[&str], program: Option<JarProcess>) -> Start {
        let replaces = replaces.iter().map(ToString::to_string).collect();
        Start {
            program,
            unasked: program.is_none(),
            ..Start::unasked_at(&self.place.socket(tab), tab, replaces)
        }
    }

    /// The mark of `start`, by a spyc that has gone.
    fn marked(&self, start: Start) {
        let mut said = Starter::this(start);
        said.pid = u32::MAX / 2;
        self.writes(&said);
    }

    fn writes(&self, said: &Starter) {
        let socket = said.start.socket.as_deref().unwrap();
        let path = path_in(&self.place.tokens, socket).unwrap();
        crate::state::private::write(&path, &serde_json::to_vec(said).unwrap()).unwrap();
    }

    /// A session whose spyc has gone names the tab `tab`, in `state`.
    fn saved(&self, tab: &str, state: &str, program: Option<JarProcess>) {
        let sessions = self.dir.path().join("sessions");
        crate::state::private::make_dir(&sessions).unwrap();
        let mut said = serde_json::json!({
            "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w", "active_tab": 0,
            "pane_height_pct": 45, "pane_focused": true, "pid": u32::MAX / 2,
            "tabs": [{
                "command": "cat", "label": "cat", "cwd": "/w", "pane_id": tab,
                "program_state": state, "jar_socket": self.place.socket(tab),
            }],
        });
        if let Some(program) = program {
            said["tabs"][0]["jar_program"] = serde_json::to_value(program).unwrap();
        }
        let path = sessions.join("7.json");
        crate::state::private::write(&path, said.to_string().as_bytes()).unwrap();
    }

    /// That session, as `changed` has it.
    fn resaved(&self, changed: impl FnOnce(&mut Manifest)) {
        let path = self.dir.path().join("sessions/7.json");
        let text = std::fs::read_to_string(&path).unwrap();
        let said = serde_json::from_str(&text).unwrap();
        let mut session = parse_manifest(said).expect("a session");
        changed(&mut session);
        let text = serde_json::to_vec(&session).unwrap();
        crate::state::private::write(&path, &text).unwrap();
    }

    /// What the look refuses the restart with.
    fn says(&self) -> Option<String> {
        let looked = run_by_no_other(Some(&self.place), &self.forget, HOLD);
        looked.err().map(|refused| refused.to_string())
    }

    /// The pid the look refuses for, 0 for one it can't name; `None` where the
    /// restart goes ahead.
    fn refused(&self) -> Option<u32> {
        let looked = run_by_no_other(Some(&self.place), &self.forget, HOLD);
        let refused = looked.err()?;
        Some(refused.program.map_or(0, |program| program.pid))
    }
}

/// A mark by the tab's own id, by one it had, and through another mark that ties
/// the two: each names the program, until it ends.
#[test]
fn a_program_another_spycs_mark_names_refuses_the_restart_until_it_ends() {
    for (tab, replaces) in [("b", &[][..]), ("c", &["b"]), ("c", &["a"])] {
        let restart = Restart::new();
        assert_eq!(restart.refused(), None, "premise: nothing says it runs");
        let mut runs = Runs::new();
        restart.marked(restart.start(tab, replaces, Some(runs.process())));
        assert_eq!(restart.refused(), Some(runs.0.id()), "{tab} {replaces:?}");
        runs.ends();
        assert_eq!(restart.refused(), None, "{tab} {replaces:?}, ended");
    }
}

/// The other spyc's save names only the id its own `^a R` gave, which a mark that
/// runs nothing ties to this tab.
#[test]
fn a_session_that_names_the_tab_by_an_id_a_mark_ties_to_it_refuses_the_restart() {
    let restart = Restart::new();
    let mut runs = Runs::new();
    restart.saved("c", "running", Some(runs.process()));
    assert_eq!(restart.refused(), None, "premise: another tab, untied");
    restart.marked(restart.start("c", &["b"], None));
    assert_eq!(restart.refused(), Some(runs.0.id()));
    runs.ends();
    assert_eq!(restart.refused(), None, "ended");
}

/// A save since may have cleared the ids before: the one restarted is looked for
/// all the same.
#[test]
fn the_id_restarted_is_looked_for_once_a_save_has_listed_the_tab() {
    let restart = Restart::new();
    let runs = Runs::new();
    restart.saved("b", "running", Some(runs.process()));
    restart.forget.listed();
    assert_eq!(restart.refused(), Some(runs.0.id()));
}

/// This spyc's own mark, a tab another left ended, another's restart that began
/// nothing and another tab refuse nothing.
#[test]
fn what_runs_nothing_elsewhere_refuses_nothing() {
    let restart = Restart::new();
    let runs = Runs::new();
    let asked = Start {
        unasked: false,
        ..restart.start("b", &["a"], None)
    };
    restart.writes(&Starter::this(asked));
    restart.marked(restart.start("c", &["b"], None));
    restart.marked(restart.start("z", &["y"], Some(runs.process())));
    restart.saved("b", "ended", None);
    assert_eq!(restart.refused(), None);
}

/// A start whose jar another spyc asked, its program not named yet, may run while
/// that jar does. With its spyc and its jar gone, nothing is left of it.
#[test]
fn a_start_elsewhere_that_names_no_program_refuses_the_restart_while_its_jar_runs() {
    let restart = Restart::new();
    let mut jar = Runs::new();
    restart.marked(Start {
        unasked: false,
        jar: Some(jar.process()),
        ..restart.start("b", &[], None)
    });
    assert_eq!(restart.refused(), Some(0));
    jar.ends();
    assert_eq!(restart.refused(), None, "its jar has gone");
}

/// A start that goes ahead has every id the tab was given elsewhere, for its mark.
#[test]
fn a_start_that_goes_ahead_has_the_ids_another_spyc_gave_the_tab() {
    let restart = Restart::new();
    restart.marked(restart.start("c", &["b"], None));
    assert_eq!(restart.refused(), None);
    assert!(restart.forget.replaced().contains(&"c".to_string()));
}

/// A session's file or a mark that names the tab and doesn't read may say that it
/// runs. One of another tab's says nothing of this one.
#[test]
fn a_record_of_the_tab_that_cant_be_read_refuses_the_restart() {
    let write = |path: &std::path::Path, text: &str| {
        crate::state::private::write(path, text.as_bytes()).unwrap();
    };
    for (tab, refused) in [("a", Some(0)), ("z", None)] {
        let restart = Restart::new();
        let sessions = restart.dir.path().join("sessions");
        crate::state::private::make_dir(&sessions).unwrap();
        let spoilt = format!(r#"{{"id": 9, "tabs": [{{"pane_id": "{tab}", "#);
        write(&sessions.join("9.json"), &spoilt);
        assert_eq!(restart.refused(), refused, "a session of {tab}");

        let restart = Restart::new();
        let mark = path_in(&restart.place.tokens, &restart.place.socket(tab)).unwrap();
        write(&mark, "{");
        assert_eq!(restart.refused(), refused, "a mark of {tab}");
    }
}

/// A spyc that has gone had this one's pid: its session is no less another's.
#[test]
fn a_session_of_an_earlier_process_with_this_pid_refuses_the_restart() {
    let restart = Restart::new();
    let runs = Runs::new();
    restart.saved("a", "running", Some(runs.process()));
    let saved_by = |exact: crate::proc_group::Exact| {
        restart.resaved(|session| {
            session.pid = Some(std::process::id());
            session.process_exact = exact.into();
        });
    };
    saved_by(crate::proc_group::own_exact());
    assert_eq!(restart.refused(), None, "premise: this spyc's own");
    saved_by(crate::pane::jar::process_of(runs.0.id()).unwrap().exact);
    assert_eq!(restart.refused(), Some(runs.0.id()));
}

/// A jar killed as a spyc that has gone asked it for the program: what that began,
/// nothing can find. The tab says so, and that it can be closed, until the jar's
/// socket has gone.
#[test]
fn a_jar_killed_as_it_was_asked_refuses_the_restart_while_its_socket_is_there() {
    let restart = Restart::new();
    let mark = restart.start("b", &[], None);
    let socket = mark.socket.clone().unwrap();
    super::super::test_dir::dead_socket(&socket);
    std::fs::write(spyc_jar::lock::path(&socket), "").unwrap();
    restart.marked(Start {
        unasked: false,
        jar: Some(super::super::test_dir::gone_jar()),
        ..mark
    });
    let said = restart.says().expect("its program may run");
    assert!(said.contains("which may still run"), "{said}");
    assert!(said.ends_with("^a x closes the tab"), "{said}");
    std::fs::remove_file(&socket).unwrap();
    assert_eq!(restart.says(), None, "nothing is left of it");
}

/// Each refusal says that the tab can't restart, why, and what to do, each once and
/// on one line.
#[test]
fn each_refusal_says_why_and_what_to_do() {
    use super::elsewhere::Untold;
    let runs = crate::pane::jar::process_of(std::process::id());
    let at = || Untold::Record("/s/9.json".into());
    for (program, has_a_spyc, untold, what_to_do) in [
        (runs, true, None, "End it there, then ^a R starts it here"),
        (runs, false, None, "End it, then ^a R starts it again"),
        (
            None,
            true,
            None,
            "Close the tab there, then ^a R starts it here",
        ),
        (None, false, None, "^a R tries again, ^a x closes the tab"),
        (None, false, Some(Untold::Jar(Some(7))), "^a R tries again"),
        (None, false, Some(Untold::Jar(None)), "^a R tries again"),
        (
            None,
            false,
            Some(at()),
            "Move it away, then ^a R starts the tab",
        ),
    ] {
        let said = super::RunElsewhere {
            program,
            has_a_spyc,
            untold,
        };
        let said = said.to_string();
        assert!(said.starts_with("can't restart: "), "{said}");
        assert!(said.ends_with(what_to_do), "{said}");
        assert!(!said.contains('\n') && !said.contains("  "), "{said}");
    }
}

/// A spyc that runs may run a tab whose program its save doesn't name, but not one
/// it has left unopened.
#[test]
fn a_tab_a_running_spyc_left_unopened_refuses_nothing() {
    let restart = Restart::new();
    let spyc = Runs::new();
    restart.saved("b", "running", None);
    let process = spyc.process();
    for (unopened, refused) in [(false, Some(0)), (true, None)] {
        restart.resaved(|session| {
            session.pid = Some(process.pid);
            session.process_started = Some(process.started);
            session.process_exact = process.exact.into();
            session.projects[0].tabs[0].unopened = unopened;
        });
        assert_eq!(restart.refused(), refused, "unopened: {unopened}");
    }
}
