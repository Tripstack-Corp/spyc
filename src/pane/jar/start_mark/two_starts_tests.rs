//! Two starts of one tab, the tab closed and opened again as the first went on:
//! each order of what they do to the one mark, taken by hand.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::place::{HOLD, Place, connect_owner, connect_owner_at_most};
use super::super::test_dir::{TestDir, gone_jar};
use super::super::tokens;
use super::waiting::{Waiting, mark_waiting};
use super::{Marked, Start, Starter, asking, mark_start, mark_taken, path_in};
use crate::pane::earlier::{Earlier, Forget};
use crate::state::sessions::{JarProcess, SavedProgramState, SavedTab};

const REPAINT_HOLD: Duration = Duration::from_secs(2);
/// How long a start that looks before its turn is given to have looked.
const LOOKS: Duration = Duration::from_millis(300);
/// How long the next jar, which says nothing here, is waited for if asked.
const ANSWERS: Duration = Duration::from_millis(200);

/// The tab, and where its starts' jars and marks go.
struct Tab {
    place: Place,
    socket: PathBuf,
    dir: TestDir,
}

impl Tab {
    /// Its last jar has gone, and that jar's token is still kept.
    fn new() -> Self {
        let dir = TestDir::new("two");
        let place = Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.path().join("jars")],
            tokens: dir.path().join("jar-tokens"),
            hold: HOLD,
            repaint_hold: REPAINT_HOLD,
        };
        place.prepare().unwrap();
        let socket = place.socket("tab");
        tokens::save(&place, &socket, b"last").unwrap();
        Self { place, socket, dir }
    }

    /// A start of it that waits for `spyc-jar`, marked if it could be.
    fn waits(&self) -> Option<Waiting> {
        let forget = Forget::default();
        forget.of_tab("tab");
        mark_waiting(Some(&self.place), &forget, None)
    }

    /// The next start goes to its jar: its token kept, then its mark.
    fn goes_to_its_jar(&self) -> Marked {
        tokens::save(&self.place, &self.socket, b"next").unwrap();
        mark_start(&self.place, &self.socket, "tab", vec!["next".into()]).unwrap()
    }

    fn asked(&self) {
        asking_as(&self.place, &self.socket, b"next").unwrap();
    }

    fn path(&self) -> PathBuf {
        path_in(&self.place.tokens, &self.socket).unwrap()
    }

    fn says(&self) -> Option<Start> {
        super::read(&self.path()).map(|said| said.start)
    }

    /// The tab as the next spyc reads it, last saved as `tab`.
    fn read_by_the_next_spyc(&self, tab: serde_json::Value) -> SavedTab {
        let sessions = self.dir.path().join("sessions");
        crate::state::private::make_dir(&sessions).unwrap();
        let saved = serde_json::json!({
            "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w",
            "tabs": [as_saved(tab)], "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
        });
        std::fs::write(sessions.join("7.json"), saved.to_string()).unwrap();
        let mut read = crate::state::sessions::load_manifests_in(&sessions);
        assert_eq!(read.len(), 1, "premise: the session is read");
        read.remove(0).projects.remove(0).tabs.remove(0)
    }
}

fn asking_as(place: &Place, socket: &Path, token: &[u8]) -> anyhow::Result<()> {
    asking(&place.tokens, socket, token)
}

fn as_saved(tab: serde_json::Value) -> serde_json::Value {
    let mut saved = serde_json::json!({
        "command": "cat", "label": "cat", "cwd": "/w", "pane_id": "tab",
    });
    (saved.as_object_mut().unwrap()).extend(tab.as_object().unwrap().clone());
    saved
}

fn session(tab: serde_json::Value) -> crate::state::sessions::Manifest {
    crate::state::sessions::parse_manifest(serde_json::json!({
        "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w", "tabs": [as_saved(tab)],
        "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
    }))
    .expect("a session")
}

/// This test's own process: one that runs.
fn runs() -> JarProcess {
    crate::pane::jar::process_of(std::process::id()).expect("its start reads")
}

/// The first gives up before the next has gone to its jar: the next waits on,
/// marked, as a crash would else leave its tab refused.
#[test]
fn a_start_that_gives_up_leaves_the_one_that_waits_after_it_marked() {
    let tab = Tab::new();
    let first = tab.waits().expect("a mark");
    let next = tab.waits();
    drop(first);
    let said = tab.says().expect("the next one waits, with no mark");
    assert!(said.got_no_further(), "{said:?}");
    drop(next);
    assert_eq!(tab.says(), None, "the next gave up too");
}

/// The first gives up once the next has marked its jar's start, before that jar
/// runs, as it runs, and once it has been asked.
#[test]
fn a_start_that_gives_up_leaves_the_next_ones_mark() {
    for next_got_to in ["its mark", "its jar", "its hello"] {
        let tab = Tab::new();
        let first = tab.waits().expect("a mark");
        let mut next = tab.goes_to_its_jar();
        if next_got_to != "its mark" {
            next.jar_started(Some(runs()));
        }
        if next_got_to == "its hello" {
            tab.asked();
        }
        let said = tab.says().expect("the next one's mark");
        drop(first);
        assert_eq!(tab.says(), Some(said), "the next at {next_got_to}");
    }
}

/// spyc crashes just after the next start's jar is asked, the first having given
/// up before. That jar may run the program: the next spyc reads the tab as one
/// whose start may have run something, never as its last save has it, by which it
/// would start the program again.
#[test]
fn a_crash_as_the_next_jar_is_asked_has_the_tab_read_by_that_start() {
    let tab = Tab::new();
    let first = tab.waits().expect("a mark");
    let mut next = tab.goes_to_its_jar();
    next.jar_started(Some(runs()));
    drop(first);
    tab.asked();
    // What a crash leaves.
    next.keep();
    let last = serde_json::to_value(gone_jar()).unwrap();
    let read = tab.read_by_the_next_spyc(serde_json::json!({
        "jar_socket": tab.socket, "jar_process": last, "jar_program": last,
        "program_state": "told_to_end",
    }));
    assert_eq!(read.jar_process, Some(runs()), "{:?}", read.program_state);
    let starts = Earlier::of_saved(&read).shown_ended().is_ok();
    assert!(!starts, "it would start the program again: {read:?}");
}

/// A start looks at the mark there and writes its own in one step: another's
/// mark, written between the two, is of a jar that may run the program.
#[test]
fn a_waiting_start_writes_over_no_mark_made_as_it_looks() {
    let tab = Tab::new();
    let held = super::changing();
    std::thread::scope(|s| {
        let waits = s.spawn(|| tab.waits().is_some());
        std::thread::sleep(LOOKS);
        let start = Start {
            program: Some(runs()),
            unasked: false,
            ..Start::unasked_at(&tab.socket, "tab", Vec::new())
        };
        let said = serde_json::to_vec(&Starter::this(start)).unwrap();
        crate::state::private::write(&tab.path(), &said).unwrap();
        drop(held);
        assert!(!waits.join().unwrap(), "it wrote over the mark");
    });
    let said = tab.says().expect("the mark");
    assert_eq!(said.program, Some(runs()), "{said:?}");
}

/// The first was taking the tab's last jar back, and fails or lands late, that
/// jar gone and the next start marked: the next one's mark stays, whatever the
/// last jar's said.
#[test]
fn a_late_take_back_leaves_the_next_starts_mark() {
    for last_was_marked in [false, true] {
        for lands in [false, true] {
            let tab = Tab::new();
            if last_was_marked {
                mark_start(&tab.place, &tab.socket, "tab", vec!["last".into()])
                    .unwrap()
                    .keep();
            }
            let mut first = mark_taken(&tab.place, &tab.socket, b"last");
            let next = tab.goes_to_its_jar();
            let said = tab.says().expect("the next one's mark");
            if lands {
                first.runs(Some(gone_jar()));
                first.keep();
            } else {
                drop(first);
            }
            let case = format!("the last jar marked: {last_was_marked}, taken: {lands}");
            assert_eq!(tab.says(), Some(said), "{case}");
            drop(next);
            assert_eq!(tab.says(), None, "{case}: the next one's own to take away");
        }
    }
}

/// The last jar welcomed the first, and has gone before the first marks it as taken
/// back: the mark there by then is the next start's.
#[test]
fn a_take_back_marks_nothing_once_the_next_start_has() {
    for lands in [false, true] {
        let tab = Tab::new();
        let next = tab.goes_to_its_jar();
        let said = tab.says().expect("the next one's mark");
        let mut first = mark_taken(&tab.place, &tab.socket, b"last");
        assert_eq!(tab.says().as_ref(), Some(&said), "as it is marked");
        if lands {
            first.runs(Some(gone_jar()));
            first.keep();
        } else {
            drop(first);
        }
        assert_eq!(tab.says(), Some(said), "taken: {lands}");
        drop(next);
        assert_eq!(tab.says(), None, "the next one's own to take away");
    }
}

/// An owner of the tab's last jar, that jar gone since its token was read, asks
/// nothing of the next one, and its start's mark goes on saying that none has.
#[test]
fn an_owner_of_the_last_jar_leaves_the_next_ones_mark() {
    for road in ["connect_owner", "connect_owner_at_most"] {
        let tab = Tab::new();
        tab.goes_to_its_jar().keep();
        let next = std::os::unix::net::UnixListener::bind(&tab.socket).unwrap();
        let (tokens, wait) = (&tab.place.tokens, ANSWERS);
        let asked = if road == "connect_owner" {
            connect_owner(tokens, &tab.socket, wait, b"last")
        } else {
            connect_owner_at_most(tokens, &tab.socket, wait, b"last")
        };
        assert!(asked.is_err(), "{road}");
        assert!(tab.says().is_some_and(|said| said.unasked), "{road}");
        next.set_nonblocking(true).unwrap();
        assert!(next.accept().is_err(), "{road}: the next jar was asked");
    }
}

/// A save made before the next start, landing as that start goes on or once it is
/// done, says nothing of it, and leaves its mark until one names what it runs.
#[test]
fn a_save_from_before_a_start_leaves_its_mark() {
    let tab = Tab::new();
    let last = serde_json::to_value(gone_jar()).unwrap();
    let before = session(serde_json::json!({
        "jar_socket": tab.socket, "jar_process": last, "jar_program": last,
        "program_state": "told_to_end",
    }));
    let save = |save| drop(super::taken_by_a_save(&tab.place.tokens, save));
    let mut next = tab.goes_to_its_jar();
    save(&before);
    assert!(tab.says().is_some(), "taken as the start went to its jar");
    next.jar_started(Some(runs()));
    tab.asked();
    save(&before);
    assert!(tab.says().is_some(), "taken as its jar was asked");
    let mut program = super::tests::sleeping();
    let runs_as = crate::pane::jar::process_of(program.id());
    assert!(runs_as.is_some(), "premise: its start is read");
    next.runs(runs_as);
    next.keep();
    save(&before);
    assert!(tab.says().is_some(), "taken once its program ran");
    let (jar, ran) = (serde_json::to_value(runs()), serde_json::to_value(runs_as));
    let named = session(serde_json::json!({
        "jar_socket": tab.socket, "jar_process": jar.unwrap(), "jar_program": ran.unwrap(),
        "program_state": "running",
    }));
    assert_eq!(
        named.projects[0].tabs[0].program_state,
        SavedProgramState::Running
    );
    save(&named);
    let _ = program.kill();
    let _ = program.wait();
    assert_eq!(tab.says(), None, "a save that names what runs left it");
}
