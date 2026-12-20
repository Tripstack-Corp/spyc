//! A tab whose program runs on another host (#2182, ruling 63), as its
//! session saves it: the host's name, the far jar's instance and its socket
//! there, under `remote`. A tab without them is a local one, so every file
//! saved before them loads as it did.

use serde_json::{Value, json};

use super::{Manifest, load_manifests_in};

/// A session with one remote tab and one local tab, as a build that has the
/// fields writes it. Pinned: a later build must read it to the same tabs.
const WITH_A_REMOTE_TAB: &str = r#"{
  "version": 3,
  "id": 1700000000000,
  "epoch_secs": 1700000000,
  "saved_at": "2023-11-14T22:13:20Z",
  "name": "CUMIN_REMOTE",
  "projects": [
    {
      "id": "0190f3a0-0000-7000-8000-000000000001",
      "label": "app",
      "start_dir": "/w/app",
      "pane_height_pct": 40,
      "tabs": [
        {
          "command": "claude",
          "label": "claude@buildbox",
          "cwd": "/w/app",
          "agent_kind": "claude",
          "program_state": "running",
          "remote": {
            "host": "buildbox",
            "instance": "5d41402abc4b2a76",
            "socket": "/run/user/1000/spyc/jars/9e107d9d372bb682.sock"
          }
        },
        {
          "command": "zsh",
          "label": "zsh",
          "cwd": "/w/app",
          "jar_socket": "/run/user/501/spyc/jars/e4d909c290d0fb1c.sock"
        }
      ],
      "active_tab": 0
    }
  ]
}"#;

/// The sessions `spyc -r` finds in a directory holding `text` alone.
fn loaded(text: &str) -> Vec<Manifest> {
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("1700000000000.json"), text).expect("written");
    load_manifests_in(dir.path())
}

/// The one session `text` holds, as this build saves it again.
fn saved_again(text: &str) -> Value {
    let mut found = loaded(text);
    assert_eq!(found.len(), 1, "the session was lost: {text}");
    serde_json::to_value(found.remove(0)).expect("a manifest serializes")
}

/// The tab `at` of the first project of a saved session.
fn tab(saved: &Value, at: usize) -> &Value {
    &saved["projects"][0]["tabs"][at]
}

/// A remote tab keeps its host, its jar's instance and its socket there
/// through a load and a save, and the save names no local jar for it.
#[test]
fn a_remote_tab_saves_back_its_host_instance_and_socket() {
    let saved = saved_again(WITH_A_REMOTE_TAB);
    let pinned: Value = serde_json::from_str(WITH_A_REMOTE_TAB).expect("the fixture is JSON");
    assert_eq!(
        tab(&saved, 0)["remote"],
        tab(&pinned, 0)["remote"],
        "the remote tab's record: {}",
        tab(&saved, 0)
    );
    for local_only in ["jar_socket", "jar_process", "jar_program"] {
        assert!(
            tab(&saved, 0).get(local_only).is_none(),
            "a remote tab saved {local_only}: {}",
            tab(&saved, 0)
        );
    }
}

/// The local tab beside it stays local: no `remote` is written for it.
#[test]
fn a_local_tab_beside_a_remote_one_writes_no_remote() {
    let saved = saved_again(WITH_A_REMOTE_TAB);
    assert!(
        tab(&saved, 1).get("remote").is_none(),
        "the local tab: {}",
        tab(&saved, 1)
    );
    assert_eq!(
        tab(&saved, 1)["jar_socket"],
        json!("/run/user/501/spyc/jars/e4d909c290d0fb1c.sock")
    );
}

/// A session saved before the fields loads unchanged: each tab is local.
#[test]
fn a_session_saved_before_the_fields_loads_every_tab_as_local() {
    let mut old: Value = serde_json::from_str(WITH_A_REMOTE_TAB).expect("the fixture is JSON");
    old["projects"][0]["tabs"][0]
        .as_object_mut()
        .expect("a tab")
        .remove("remote");
    let saved = saved_again(&old.to_string());
    for at in 0..2 {
        assert!(
            tab(&saved, at).get("remote").is_none(),
            "{}",
            tab(&saved, at)
        );
    }
}

/// A `remote` that isn't whole (a key missing, a value of another type)
/// keeps the session, and the tab stays a remote one: read as local, its
/// restore would start the program here.
#[test]
fn a_remote_record_that_is_not_whole_keeps_the_session_and_stays_remote() {
    for broken in [
        json!({"host": "buildbox"}),
        json!({"host": 7, "instance": "5d41402abc4b2a76", "socket": "/s"}),
        json!("buildbox"),
        json!([]),
    ] {
        let mut file: Value = serde_json::from_str(WITH_A_REMOTE_TAB).expect("the fixture is JSON");
        file["projects"][0]["tabs"][0]["remote"] = broken.clone();
        let saved = saved_again(&file.to_string());
        assert!(
            tab(&saved, 0).get("remote").is_some_and(Value::is_object),
            "a remote record {broken} read as a local tab: {}",
            tab(&saved, 0)
        );
    }
}

/// `null` is no record at all: a local tab, as absent.
#[test]
fn a_null_remote_is_a_local_tab() {
    let mut file: Value = serde_json::from_str(WITH_A_REMOTE_TAB).expect("the fixture is JSON");
    file["projects"][0]["tabs"][0]["remote"] = Value::Null;
    let saved = saved_again(&file.to_string());
    assert!(tab(&saved, 0).get("remote").is_none(), "{}", tab(&saved, 0));
}

/// #2182: a remote tab's record names no process of this machine, even when
/// the file gives one: nothing judges a pid of another host here, so no
/// survivor of it is offered for a kill and no take-back asks for it. A
/// local tab's are read as saved.
#[test]
fn a_remote_tabs_save_names_no_process_here_even_when_the_file_gives_one() {
    let process = serde_json::json!({"pid": 4242, "started": 1_700_000_000});
    let tab = |remote: serde_json::Value| -> super::SavedTab {
        serde_json::from_value(serde_json::json!({
            "command": "claude", "label": "claude", "cwd": "/w",
            "jar_process": process, "jar_program": process,
            "remote": remote,
        }))
        .unwrap()
    };
    let far = tab(
        serde_json::json!({"host": "buildbox", "instance": "00000000000000ee", "socket": "/far/a.sock"}),
    );
    assert!(far.jar_process.is_some(), "premise: the file gives a pid");
    assert_eq!(
        far.jar_process_here(),
        None,
        "a far jar's pid read as this machine's"
    );
    assert_eq!(
        far.jar_program_here(),
        None,
        "a far program's pid read as this machine's"
    );
    let here = tab(serde_json::Value::Null);
    assert!(here.jar_process_here().is_some() && here.jar_program_here().is_some());
}
