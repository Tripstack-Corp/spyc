//! The mark of a restart that began nothing, taken by hand: that it links the
//! tab's ids, and when it goes.

use std::path::PathBuf;

use super::super::place::{HOLD, Place};
use super::super::test_dir::gone_jar;
use super::super::tokens;
use super::{Marked, Start, Starter, asking, beside, mark_start, mark_waiting, path_in};
use crate::pane::earlier::Forget;
use crate::state::sessions::{Manifest, SavedTab};

/// The tab `new`, which was `old` before `^a R`, and the sessions beside it.
struct Tab {
    place: Place,
    socket: PathBuf,
    forget: Forget,
    dir: tempfile::TempDir,
}

/// The session spyc has, and two others.
const OWN: u64 = 7;
const OTHER: u64 = 8;
const THIRD: u64 = 9;

fn session(id: u64, tab: &str) -> Manifest {
    crate::state::sessions::parse_manifest(serde_json::json!({
        "id": id, "epoch_secs": 100, "saved_at": "then", "cwd": "/w", "active_tab": 0,
        "pane_height_pct": 45, "pane_focused": true,
        "tabs": [{
            "command": "cat", "label": "cat", "cwd": "/w", "pane_id": tab,
            "program_state": "ended",
        }],
    }))
    .expect("a session")
}

impl Tab {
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
        forget.replacing(["old".to_string()]);
        let socket = place.socket("new");
        Self {
            place,
            socket,
            forget,
            dir,
        }
    }

    /// Session `id`'s file names the tab as `tab`.
    fn saved(&self, id: u64, tab: &str) {
        let sessions = self.dir.path().join("sessions");
        crate::state::private::make_dir(&sessions).unwrap();
        let said = serde_json::to_vec(&session(id, tab)).unwrap();
        crate::state::private::write(&sessions.join(format!("{id}.json")), &said).unwrap();
    }

    fn marked(&self) -> Marked {
        tokens::save(&self.place, &self.socket, b"t").unwrap();
        mark_start(&self.place, &self.socket, "new", self.forget.replaced()).unwrap()
    }

    fn path(&self) -> PathBuf {
        path_in(&self.place.tokens, &self.socket).unwrap()
    }

    fn says(&self) -> Option<Start> {
        super::read(&self.path()).map(|said| said.start)
    }

    /// The tab of session `id` as a restore reads it.
    fn read(&self, id: u64) -> SavedTab {
        let read = crate::state::sessions::load_manifests_in(&self.dir.path().join("sessions"));
        let mut session = read.into_iter().find(|m| m.id == id).expect("the session");
        session.projects.remove(0).tabs.remove(0)
    }

    /// spyc saves its session, its tab by the id `tab`.
    fn spyc_saves(&self, tab: &str) {
        self.saved(OWN, tab);
        super::taken_by_a_save(&self.place.tokens, &session(OWN, tab));
    }
}

/// How a restart fails, and its doing so.
type Fails = (&'static str, fn(&Tab));

/// Each way a restart fails with nothing begun.
const FAILS: [Fails; 4] = [
    ("as it waits for spyc-jar", |tab| {
        drop(mark_waiting(Some(&tab.place), &tab.forget, None).expect("a mark"));
    }),
    ("with no jar started", |tab| drop(tab.marked())),
    ("its jar gone unasked", |tab| {
        let mut marked = tab.marked();
        marked.jar_started(Some(gone_jar()));
        marked.jar_ended(&tab.forget, false);
    }),
    ("its jar asked, and refusing", |tab| {
        let mut marked = tab.marked();
        marked.jar_started(Some(gone_jar()));
        asking(&tab.place.tokens, &tab.socket, b"t").unwrap();
        marked.jar_ended(&tab.forget, true);
    }),
];

/// The session that names the tab by the id before is read with the new one,
/// though the spyc whose restart failed runs yet: another that restores that
/// session then starts the tab in the one jar both ids have.
#[test]
fn a_restart_that_began_nothing_links_the_tabs_two_ids() {
    for (how, fails) in FAILS {
        let tab = Tab::new();
        tab.saved(OTHER, "old");
        fails(&tab);
        tab.spyc_saves("new");
        let said = tab.says().unwrap_or_else(|| panic!("{how}: no mark"));
        assert!(said.got_no_further(), "{how}: {said:?}");
        assert_eq!(tab.read(OTHER).pane_id, "new", "{how}");
        assert_eq!(tab.read(OWN).pane_id, "new", "{how}");
        let known = super::replaced_before(Some(&tab.place), "new");
        assert_eq!(known, ["old"], "{how}: the next start says it too");
        // Once the other session has the new id, or has gone.
        tab.saved(OTHER, "new");
        tab.spyc_saves("new");
        assert_eq!(tab.says(), None, "{how}: the mark stays with no use");
    }
}

/// Where no session's file names the tab by the id before, the failed restart
/// leaves no mark, as ever.
#[test]
fn a_restart_that_began_nothing_leaves_no_mark_with_nothing_to_link() {
    for (how, fails) in FAILS {
        let tab = Tab::new();
        tab.saved(OWN, "new");
        fails(&tab);
        assert_eq!(tab.says(), None, "{how}");
    }
}

/// The restarted tab is closed: its link goes with a save once no file has
/// either id, a gone spyc's too, and not that of another spyc that runs.
#[test]
fn a_closed_tabs_link_goes_once_no_session_names_it() {
    let gone = Starter {
        pid: u32::MAX / 2,
        ..Starter::this(Start::default())
    };
    let parent = crate::pane::jar::process_of(std::os::unix::process::parent_id());
    let parent = parent.expect("premise: this test's parent's start is read");
    let runs = Starter {
        pid: parent.pid,
        started: Some(parent.started),
        exact: parent.exact,
        ..Starter::this(Start::default())
    };
    for (whose, by, goes) in [
        ("this spyc's", None, true),
        ("a gone spyc's", Some(gone), true),
        ("a running spyc's", Some(runs), false),
    ] {
        let tab = Tab::new();
        tab.saved(OTHER, "old");
        drop(tab.marked());
        if let Some(mut by) = by {
            by.start = tab.says().expect("premise: linked");
            super::written().remove(&tab.path());
            let said = serde_json::to_vec(&by).unwrap();
            crate::state::private::write(&tab.path(), &said).unwrap();
        }
        for id in ["old", "new"] {
            tab.saved(OTHER, id);
            tab.spyc_saves("another");
            assert!(tab.says().is_some(), "{whose}: a session names {id}");
        }
        tab.saved(OTHER, "another");
        tab.spyc_saves("another");
        assert_eq!(tab.says().is_none(), goes, "{whose}");
    }
}

/// A start of the tab still waiting is no restart that failed: a save older
/// than the tab leaves its mark.
#[test]
fn a_waiting_restarts_mark_isnt_taken_for_a_link_to_nothing() {
    let tab = Tab::new();
    tab.saved(OWN, "another");
    let waiting = mark_waiting(Some(&tab.place), &tab.forget, None).expect("a mark");
    tab.spyc_saves("another");
    assert!(tab.says().is_some(), "a save took it");
    drop(waiting);
    assert_eq!(tab.says(), None);
    let read = beside(&tab.dir.path().join("sessions"));
    assert_eq!((read.starts, read.unbegun), (Vec::new(), Vec::new()));
}

/// The restarted tab's program ended and its tab is closed: the mark links the ids
/// for as long as one session names the tab by each, and one a gone spyc left goes
/// once none names it by either.
#[test]
fn a_closed_tabs_mark_links_two_other_sessions_once_its_program_has_ended() {
    for failed in [false, true] {
        let tab = Tab::new();
        tab.saved(OTHER, "old");
        tab.saved(THIRD, "new");
        let mut marked = tab.marked();
        marked.jar_started(Some(gone_jar()));
        marked.runs(Some(gone_jar()));
        marked.keep();
        if failed {
            super::say_told(&tab.place.tokens, &tab.socket);
        }
        tokens::forget(&tab.place, &tab.socket);
        assert!(tab.says().is_some(), "premise: an id it had is named");
        for _ in 0..2 {
            tab.spyc_saves("another");
            assert!(tab.says().is_some(), "two sessions name it, told: {failed}");
        }
        assert_eq!(tab.read(OTHER).pane_id, "new");
        tab.saved(THIRD, "another");
        tab.spyc_saves("another");
        assert_eq!(tab.says(), None, "it links nothing, told: {failed}");
    }
    let tab = Tab::new();
    tab.saved(OTHER, "old");
    let mut marked = tab.marked();
    marked.jar_started(Some(gone_jar()));
    marked.runs(Some(gone_jar()));
    marked.keep();
    tokens::forget(&tab.place, &tab.socket);
    let mut by = super::read(&tab.path()).expect("premise: it is linked");
    by.pid = u32::MAX / 2;
    super::written().remove(&tab.path());
    let said = serde_json::to_vec(&by).unwrap();
    crate::state::private::write(&tab.path(), &said).unwrap();
    tab.spyc_saves("another");
    assert!(tab.says().is_some(), "a session names it");
    tab.saved(OTHER, "another");
    tab.spyc_saves("another");
    assert_eq!(tab.says(), None, "a gone spyc's stays for ever");
}
