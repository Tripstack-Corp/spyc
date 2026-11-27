//! The manifest's pins (#1449; the 3.0 review's "Pinning"). A manifest is a
//! file read by builds that can't be replaced (3.0.0, after the tag), so its
//! readers are pinned, not its bytes: a list of the fields each struct of it
//! holds, so a new one forces a decision on `MANIFEST_VERSION`, and a
//! manifest with every field set, which every later build reads with the same
//! meaning. `unknown_values_tests.rs` pins the third: every enum degrades.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{MANIFEST_VERSION, load_manifests_in};

/// Every struct a `Manifest` holds, and its named fields.
///
/// A field an older spyc doesn't know it ignores, and its next save drops it
/// (#1438). So before a field joins this list: if an older spyc that drops it
/// would start a program again, or lose a session, bump `MANIFEST_VERSION`,
/// and every older spyc skips the file instead, as `jar_socket` and `tasks`
/// did (H1). A field after 3.0.0 also joins [`SINCE_3_0`].
const FIELDS: &[(&str, &[&str])] = &[
    (
        "Manifest",
        &[
            "version",
            "id",
            "epoch_secs",
            "saved_at",
            "name",
            "pid",
            "process_started",
            "active_project",
            "projects",
            "scope_claims",
            "closed_projects",
            "tasks",
        ],
    ),
    (
        "SavedProject",
        &[
            "id",
            "home",
            "label",
            "start_dir",
            "left_cwd",
            "vsplit",
            "left_column",
            "pane_height_pct",
            "pane_focused",
            "tabs",
            "active_tab",
            "agent_hud",
            "env",
        ],
    ),
    (
        "SavedTab",
        &[
            "command",
            "label",
            "cwd",
            "agent_kind",
            "agent_session_id",
            "agent_session_name",
            "codex_home",
            "codex_home_unresolved",
            "claude_home",
            "claim_owner",
            "pane_id",
            "agent_hint",
            "unopened",
            "jar_socket",
            "jar_process",
            "jar_program",
            "live",
        ],
    ),
    ("SavedLive", &["status", "note", "blocked_on", "left_ms"]),
    ("JarProcess", &["pid", "started"]),
    (
        "SavedVsplit",
        &[
            "width_pct",
            "full_height",
            "focus_right",
            "preview_path",
            "right_cwd",
            "right_column",
        ],
    ),
    ("SavedColumn", &["cursor", "picks", "filter"]),
    (
        "ScopeClaim",
        &[
            "id",
            "owner",
            "owner_label",
            "paths",
            "intent",
            "pr",
            "note",
            "claimed_at_secs",
        ],
    ),
    ("ClosedProject", &["closed_secs", "project"]),
    ("SavedTask", &["title", "cmd_display", "jar_socket"]),
    ("ProjectId", &[]),
];

/// Fields added since 3.0.0, which its fixture can't hold: `(struct, field)`.
const SINCE_3_0: &[(&str, &str)] = &[];

/// A manifest as 3.0 writes it, every field set: what a later build must read
/// with the same meaning. Frozen at the 3.0.0 tag (docs/RELEASE_ENGINEERING.md).
const FIXTURE: &str = include_str!("fixtures/manifest-3.0.json");

/// Where in [`FIXTURE`] one of each struct is.
const IN_FIXTURE: &[(&str, &str)] = &[
    ("Manifest", ""),
    ("SavedProject", "/projects/0"),
    ("SavedTab", "/projects/0/tabs/0"),
    ("SavedLive", "/projects/0/tabs/0/live"),
    ("JarProcess", "/projects/0/tabs/0/jar_process"),
    ("SavedVsplit", "/projects/0/vsplit"),
    ("SavedColumn", "/projects/0/left_column"),
    ("ScopeClaim", "/scope_claims/0"),
    ("ClosedProject", "/closed_projects/0"),
    ("SavedTask", "/tasks/0"),
];

fn listed() -> BTreeMap<String, Vec<String>> {
    FIELDS
        .iter()
        .map(|(name, fields)| {
            let fields = fields.iter().map(|f| (*f).to_owned()).collect();
            ((*name).to_owned(), fields)
        })
        .collect()
}

/// A field added, removed or renamed in any struct a manifest holds fails
/// here, and the list's comment says what to decide.
#[test]
fn every_field_a_manifest_holds_is_listed() {
    let (_, found) = super::unknown_values_tests::reachable();
    assert!(
        found
            .get("SavedTab")
            .is_some_and(|f| f.contains(&"jar_socket".to_owned())),
        "premise: the walk reads SavedTab's fields: {found:?}"
    );
    assert_eq!(
        found,
        listed(),
        "the fields a manifest holds changed: decide on MANIFEST_VERSION as FIELDS says, then list them"
    );
}

/// The fixture sets every field 3.0 writes, so reading it reads them all.
#[test]
fn the_3_0_fixture_sets_every_field() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for (name, at) in IN_FIXTURE {
        let object = fixture.pointer(at).and_then(Value::as_object);
        let mut keys: Vec<&str> = object
            .unwrap_or_else(|| panic!("no {name} at {at:?}"))
            .keys()
            .map(String::as_str)
            .collect();
        let mut fields: Vec<&str> = FIELDS
            .iter()
            .find(|(n, _)| n == name)
            .map_or_else(Vec::new, |(_, f)| f.to_vec())
            .into_iter()
            .filter(|f| !SINCE_3_0.contains(&(name, f)))
            .collect();
        keys.sort_unstable();
        fields.sort_unstable();
        assert_eq!(keys, fields, "{name} at {at:?}");
    }
    let listed: Vec<&str> = FIELDS.iter().map(|(n, _)| *n).collect();
    for name in listed.iter().filter(|n| **n != "ProjectId") {
        assert!(
            IN_FIXTURE.iter().any(|(n, _)| n == name),
            "{name} is in no place of the fixture"
        );
    }
}

/// Every value the 3.0 fixture holds, by its JSON pointer.
fn leaves(value: &Value, at: &str, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(map) => map
            .iter()
            .for_each(|(k, v)| leaves(v, &format!("{at}/{k}"), out)),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .for_each(|(i, v)| leaves(v, &format!("{at}/{i}"), out)),
        leaf => {
            out.insert(at.to_owned(), leaf.clone());
        }
    }
}

/// A 3.0 manifest reads, as `spyc -r` and a handover's restore read it, with
/// the same meaning: every value it holds comes back unchanged (each tab's
/// and task's jar socket, which a restore takes back rather than start the
/// program afresh, among them), and it is saved again as this version.
#[test]
fn the_3_0_fixture_reads_with_the_same_meaning() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("1764200000000.json"), FIXTURE).unwrap();
    let read = load_manifests_in(dir.path());
    assert_eq!(read.len(), 1, "a 3.0 session didn't load");
    let m = &read[0];
    assert_eq!(m.version, MANIFEST_VERSION);
    let tab = &m.projects[0].tabs[0];
    assert_eq!(
        tab.jar_socket.as_deref(),
        Some(std::path::Path::new(
            "/run/user/1000/spyc/jars/0192f0e4-0000-7000-8000-0000000000aa.sock"
        )),
        "the tab's jar, which a restore takes back"
    );
    assert_eq!(
        m.tasks[0].jar_socket,
        std::path::Path::new("/run/user/1000/spyc/jars/0192f0e4-0000-7000-8000-0000000000bb.sock"),
        "the task's jar, which a restore takes back"
    );
    let (mut was, mut is) = (BTreeMap::new(), BTreeMap::new());
    leaves(&serde_json::from_str(FIXTURE).unwrap(), "", &mut was);
    leaves(&serde_json::to_value(m).unwrap(), "", &mut is);
    let lost: Vec<_> = was
        .iter()
        .filter(|(at, value)| *at != "/version" && is.get(*at) != Some(value))
        .map(|(at, value)| format!("{at}: {value} read as {:?}", is.get(at)))
        .collect();
    assert!(lost.is_empty(), "a 3.0 manifest lost meaning: {lost:#?}");
}
