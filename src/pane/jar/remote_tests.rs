//! What a remote tab keeps of its jar: what a save, a restart and a close
//! read, whatever the tab's pane shows. No host is reached here; the app's
//! `harness_tests::remote_tab` drives a real one.

use std::path::{Path, PathBuf};

use super::*;
use crate::pane::jar::test_dir::TestDir;
use crate::state::sessions::{SavedProgramState, SavedRemote};

const SOCKET: &str = "/run/user/1000/spyc/jars/9e107d9d372bb682.sock";

fn place(dir: &Path) -> Place {
    Place {
        binary: "/nonexistent".into(),
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
        tokens: dir.join("tokens"),
        hold: crate::pane::jar::place::HOLD,
        repaint_hold: crate::pane::jar::place::HOLD,
    }
}

/// After a drop the tab names the way back that has the program itself: a copy
/// of its session would start another.
#[test]
fn a_dropped_links_words_lead_to_the_program_itself() {
    let said = back::dropped("build");
    assert!(said.contains("by itself once build answers"), "{said}");
    assert!(!said.contains("spyc -r"), "{said}");
}

/// A command that the host ended may do another time, as a lost connection may.
#[test]
fn a_command_the_host_ended_is_tried_again() {
    let step = "looking";
    let said = String::new();
    assert!(back::passing(&Failure::Ended { step, said }));
    assert!(!back::passing(&Failure::Other("no".into())));
}

impl FarTab {
    /// Where this spyc's connection reaches its jar.
    pub fn listens(&self) -> PathBuf {
        let place = self.this_place().unwrap();
        forwards::listens(&place, &self.host, &self.jar().socket)
    }

    /// The token its jar takes an owner by.
    pub fn token(&self) -> Vec<u8> {
        let place = self.this_place().unwrap();
        let forward = forwards::token_of(&place, &self.host, &self.jar().socket);
        tokens::load(&place, &forward).unwrap()
    }
}

/// A tab on `buildbox` whose last start named the jar at [`SOCKET`].
fn named() -> FarTab {
    let saved = SavedRemote {
        host: "buildbox".into(),
        instance: "5d41402abc4b2a76".into(),
        socket: SOCKET.into(),
    };
    FarTab::from_saved(
        "tab",
        &saved,
        Path::new("~/src"),
        SavedProgramState::Running,
    )
}

/// A tab starts in the far home unless it names a directory there, one under
/// the home or an absolute one; nothing is read as this machine's.
#[test]
fn a_remote_tab_starts_in_the_far_home_or_a_directory_named_there() {
    let dir = |cwd: Option<&str>, home: &str| {
        FarTab::new("tab", "buildbox", cwd)
            .far_dir(home)
            .map_err(|e| e.to_string())
    };
    for (cwd, there) in [
        (None, "/home/far"),
        (Some(""), "/home/far"),
        (Some("~"), "/home/far"),
        (Some("~/src/app"), "/home/far/src/app"),
        (Some("/srv/app"), "/srv/app"),
    ] {
        assert_eq!(dir(cwd, "/home/far"), Ok(PathBuf::from(there)), "{cwd:?}");
    }
    for cwd in ["src/app", "~other/src", "./src"] {
        let said = dir(Some(cwd), "/home/far").expect_err(cwd);
        assert!(said.contains(cwd) && said.contains("buildbox"), "{said}");
    }
    assert!(dir(None, "").is_err(), "a host that gives no home");
    assert_eq!(dir(Some("/srv"), ""), Ok(PathBuf::from("/srv")));
}

/// A save names the tab's host whatever its jar did, and the jar only while
/// its program may run there.
#[test]
fn a_remote_tab_saves_its_host_always_and_its_jar_while_it_may_run() {
    let tab = named();
    let saved = tab.saved();
    assert_eq!(
        (saved.host.as_str(), saved.socket.as_str()),
        ("buildbox", SOCKET)
    );
    let dir = TestDir::new("rts");
    tab.forget_far_jar(&place(dir.path()));
    let gone = tab.saved();
    assert_eq!(gone.host, "buildbox", "the host went with the jar");
    assert_eq!((gone.socket.as_str(), gone.instance.as_str()), ("", ""));
    assert!(saved.is_whole() && gone.is_whole());
}

/// A save of a tab whose program was seen to end names the jar that ran it, gone
/// or not. Where that was never heard, the save goes on saying that it runs.
#[test]
fn a_remote_tab_seen_to_end_saves_that_it_ran() {
    let tab = named();
    let dir = TestDir::new("rte");
    tab.forget_far_jar(&place(dir.path()));
    let (state, ended) = tab.saved_ended();
    assert_eq!(state, SavedProgramState::Ended);
    assert_eq!(ended.socket, SOCKET);
    assert_eq!(ended.instance, named().saved().instance);
    assert!(ended.is_whole() && !ended.instance.is_empty(), "{ended:?}");
    let (state, unheard) = FarTab::new("tab", "buildbox", None).saved_ended();
    assert_eq!(state, SavedProgramState::Running);
    assert_eq!(
        (unheard.socket.as_str(), unheard.instance.as_str()),
        ("", "")
    );
}

/// What a tab may run on its host is ended by one pane of it: the next, once
/// it has passed it on, else its close.
#[test]
fn what_a_remote_tab_runs_is_ended_once() {
    let tab = named();
    let next = tab.pass_on();
    assert!(
        tab.asks().is_err(),
        "a pane whose place was taken starts nothing"
    );
    assert!(tab.close().is_none(), "another pane ends it");
    assert!(next.asks().is_ok(), "the next pane goes on");
    let left = next.close().expect("the next pane's to end");
    assert_eq!(left.saved().socket, SOCKET);
    assert!(next.asks().is_err(), "a closed tab starts nothing");
    assert!(next.close().is_none(), "and is ended once");
    let never = FarTab::new("tab", "buildbox", None);
    assert!(never.close().is_none(), "a tab that started nothing");
}

/// A tab whose program proves to be another spyc's ends nothing of it as it
/// closes, however that spyc's link is by then; a restart the user asks for is its
/// own again.
#[test]
fn a_tab_ends_no_program_another_spyc_has() {
    let tab = named();
    assert!(tab.ends_its_own(), "premise");
    tab.is_anothers();
    assert!(!tab.ends_its_own());
    assert!(tab.close().is_none(), "its close ends that program");
    assert!(tab.pass_on().ends_its_own(), "the restarted one");
}

/// A start is kept on disk before it is sent, so a spyc that dies before its
/// next save still asks after that jar and not the one before.
#[test]
fn a_remote_start_is_kept_before_a_save_names_it() {
    let dir = TestDir::new("rtk");
    let place = place(dir.path());
    let later = SOCKET.replace("9e10", "aaaa");
    let keep = |id: &str, host: &str| {
        let mark = mark::Mark::of_start(&FarTab::new(id, host, None), &later, "cat");
        mark::keep(&place, &mark).unwrap();
    };
    keep("tab", "buildbox");
    let tab = named();
    tab.read_mark(&place);
    assert_eq!(tab.jar().socket, later);
    tab.forget_far_jar(&place);
    assert_eq!(
        mark::of(&place, "tab", "buildbox"),
        None,
        "a gone jar's mark"
    );
    // Another tab's, and another host's, aren't this one's.
    keep("other", "buildbox");
    keep("tab", "elsewhere");
    let tab = named();
    tab.read_mark(&place);
    assert_eq!(tab.jar().socket, SOCKET);
}

/// Nothing of this machine's environment goes to another host but what the
/// terminal is, and the far socket of the tab's own tools with the tab's id.
#[test]
fn a_remote_program_gets_no_variable_of_this_machines() {
    let names = |tools| -> Vec<String> {
        far_env(tools, "tab")
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(names(None), ["TERM", "COLORTERM"]);
    let with_tools = ["TERM", "COLORTERM", "SPYC_MCP_SOCK", "SPYC_PANE_ID"];
    assert_eq!(names(Some("/run/user/1/spyc/m1/2")), with_tools);
}

/// A start's name says which boot of which machine it was sent to and which tab
/// it is of, so a program there knows its own tab's jar, and a save that saw its
/// program end names none to ask after.
#[test]
fn a_remote_starts_name_says_where_it_was_sent() {
    let name = new_name("9e107d", "tab").expect("a name");
    assert_eq!(name.len(), 16, "{name}");
    assert!(name.starts_with("9e107d"), "{name}");
    assert_ne!(name, new_name("9e107d", "tab").expect("another"));
    assert!(far_name::named_for(&name, "tab"), "{name}");
    assert!(!far_name::named_for(&name, "another"), "{name}");
    let saved = named().saved();
    let ended = FarTab::from_saved("tab", &saved, Path::new("~"), SavedProgramState::Ended);
    assert!(!ended.jar().may_run());
    let started = FarTab::from_saved("tab", &saved, Path::new("~"), SavedProgramState::Starting);
    assert!(started.jar().may_run());
}
