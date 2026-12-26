//! The 3.0 session manifest fixture (#2078): sessions 3.0's own binary
//! saved, pinned in `tests/fixtures/` (`session-3.0.md` says how they were
//! made). This build reads each as 3.0 meant it; what this build writes of
//! one, a 3.0 spyc reads as it read its own; and each field the manifest's
//! types write is in the fixture or listed as added since 3.0, so a later
//! field is added on purpose.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::cross_version_tests::{Walk, Walked, walk};
use super::frozen_v3 as v3;
use super::*;

/// The session of the spyc that made the fixture, as it last saved it.
const SAVED: &str = include_str!("../../../tests/fixtures/session-3.0-saved.json");
/// The session `:detach project` moved one of its projects into, as that
/// spyc wrote it for the spyc that takes it.
const MOVED: &str = include_str!("../../../tests/fixtures/session-3.0-moved.json");
/// The session of the spyc that restored the first once it had crashed, one
/// of its jars silent, so kept for a later restore.
const KEPT: &str = include_str!("../../../tests/fixtures/session-3.0-kept.json");
/// The session of a spyc that restored a copy of the first, its record made
/// to read as saved on another machine.
const COPY: &str = include_str!("../../../tests/fixtures/session-3.0-copy.json");

const FILES: [(&str, &str); 4] = [
    ("saved", SAVED),
    ("moved", MOVED),
    ("kept", KEPT),
    ("copy", COPY),
];

fn json(text: &str) -> Value {
    serde_json::from_str(text).expect("a fixture file is JSON")
}

/// A fixture file as `spyc -r` reads it, from a sessions directory
/// holding it alone.
fn read(name: &str, text: &str) -> Manifest {
    let dir = tempfile::tempdir().expect("a directory");
    let id = json(text)["id"].as_u64().expect("a manifest's id");
    std::fs::write(dir.path().join(session_file_name(id)), text).expect("write the session");
    let mut found = load_manifests_in(dir.path());
    assert_eq!(
        found.len(),
        1,
        "this build doesn't read 3.0's {name} session"
    );
    found.remove(0)
}

/// Where two JSON values differ, as pointers into them.
fn differences(at: &str, ours: &Value, theirs: &Value, out: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(mine), Value::Object(other)) => {
            let keys: BTreeSet<&String> = mine.keys().chain(other.keys()).collect();
            for key in keys {
                let (left, right) = (
                    mine.get(key).unwrap_or(&Value::Null),
                    other.get(key).unwrap_or(&Value::Null),
                );
                differences(&format!("{at}/{key}"), left, right, out);
            }
        }
        (Value::Array(mine), Value::Array(other)) if mine.len() == other.len() => {
            for (index, (left, right)) in mine.iter().zip(other).enumerate() {
                differences(&format!("{at}/{index}"), left, right, out);
            }
        }
        _ if ours == theirs => {}
        _ => out.push(format!("{at}: {ours} against {theirs}")),
    }
}

fn differ(ours: &Value, theirs: &Value) -> Vec<String> {
    let mut out = Vec::new();
    differences("", ours, theirs, &mut out);
    out
}

/// The frozen shapes are 3.0's: they read each fixture file and write it
/// back field for field, so none of 3.0's fields is missing from them.
#[test]
fn the_frozen_shapes_write_back_every_field_3_0_saved() {
    for (name, text) in FILES {
        let file = json(text);
        let frozen: v3::Manifest =
            serde_json::from_value(file.clone()).expect("the frozen shapes read 3.0's file");
        let back = serde_json::to_value(&frozen).expect("JSON");
        let diff = differ(&file, &back);
        assert!(
            diff.is_empty(),
            "the frozen shapes don't write back 3.0's {name} session:\n{}",
            diff.join("\n")
        );
    }
}

/// What this build saves of a 3.0 session, a 3.0 spyc reads as it read
/// the file 3.0 saved: field for field, the same.
#[test]
fn a_3_0_spyc_reads_this_builds_save_of_a_3_0_session_as_its_own() {
    for (name, text) in FILES {
        let m = read(name, text);
        let dir = tempfile::tempdir().expect("a directory");
        save_in(dir.path(), &m, |path, bytes| std::fs::write(path, bytes))
            .expect("this build saves the 3.0 session");
        let written = std::fs::read_to_string(dir.path().join(session_file_name(m.id)))
            .expect("the file this build saved");
        let by_3_0: v3::Manifest =
            serde_json::from_str(&written).expect("a 3.0 spyc reads this build's save");
        let as_saved: v3::Manifest = serde_json::from_str(text).expect("3.0's own file");
        let diff = differ(
            &serde_json::to_value(&as_saved).expect("JSON"),
            &serde_json::to_value(&by_3_0).expect("JSON"),
        );
        assert!(
            diff.is_empty(),
            "a 3.0 spyc reads this build's save of the {name} session otherwise than 3.0's \
             own:\n{}",
            diff.join("\n")
        );
    }
}

/// #2563: a tab this build saves as one whose start had begun nothing reads to
/// a 3.0 spyc as any it saved as its start was in flight, with no program named,
/// which it refuses to start, and whose start's mark it follows and keeps. A
/// 3.0 file, which says nothing of it, never reads so here.
#[test]
fn a_3_0_spyc_reads_a_start_not_begun_as_one_in_flight() {
    let mut m = read("saved", SAVED);
    assert!(!m.says_not_begun(), "3.0's own file says so");
    let tab = &mut m.projects[0].tabs[0];
    tab.program_state = SavedProgramState::Starting;
    tab.jar_program = None;
    let by_3_0 = |m: &Manifest| {
        let written = serde_json::to_string(m).expect("JSON");
        serde_json::from_str::<v3::Manifest>(&written).expect("a 3.0 spyc reads it")
    };
    let in_flight = by_3_0(&m);
    m.projects[0].tabs[0].not_begun = true;
    assert!(m.says_not_begun(), "premise");
    let not_begun = by_3_0(&m);
    let json = |m: &v3::Manifest| serde_json::to_value(m).expect("JSON");
    assert_eq!(
        differ(&json(&in_flight), &json(&not_begun)),
        Vec::<String>::new()
    );
    let tab = &json(&not_begun)["projects"][0]["tabs"][0];
    assert_eq!(
        (&tab["program_state"], &tab["jar_program"]),
        (&Value::from("starting"), &Value::Null)
    );
}

/// The fixture's root, where the run that made it kept everything.
const ROOT: &str = "/tmp/spyc-3.0-fixture";

/// A path under the fixture's root, of exactly these bytes.
fn at(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(
        &[ROOT.as_bytes(), bytes].concat(),
    ))
}

/// The directory whose name isn't UTF-8 (Latin-1 `café`) that the saving spyc
/// ran in.
fn alpha() -> PathBuf {
    at(b"/caf\xe9-alpha")
}

fn tabs_of(p: &SavedProject) -> Vec<&SavedTab> {
    p.tabs.iter().collect()
}

/// Each tab of the session's projects, open and closed.
fn every_tab(m: &Manifest) -> Vec<&SavedTab> {
    (m.projects.iter())
        .chain(m.closed_projects.iter().map(|c| &c.project))
        .flat_map(tabs_of)
        .collect()
}

fn project<'a>(m: &'a Manifest, label: &str) -> &'a SavedProject {
    (m.projects.iter())
        .find(|p| p.label == label)
        .unwrap_or_else(|| {
            panic!(
                "no project {label} in {:?}",
                m.projects.iter().map(|p| &p.label).collect::<Vec<_>>()
            )
        })
}

/// What a restore of `tab` starts, and how it resumes, with no Claude
/// home of spyc's own.
fn plan(tab: &SavedTab) -> crate::agent::RestorePlan {
    crate::agent::resume::reconstruct_saved_tab(tab, &tab.cwd, None)
}

/// A jarred tab as 3.0 saved it: its jar's socket, the jar and its program
/// as processes, each with its exact start, and the program saved running,
/// so a restore takes the jar back or looks for what the program left.
fn jarred_as_saved(tab: &SavedTab) {
    let socket = tab
        .jar_socket
        .as_deref()
        .expect("a jarred tab names its jar");
    assert!(
        socket.starts_with(at(b"/r/spyc/jars")) && socket.extension().is_some_and(|x| x == "sock"),
        "{}: its jar's socket {socket:?}",
        tab.label
    );
    for (what, process) in [("jar", tab.jar_process), ("program", tab.jar_program)] {
        let process = process.unwrap_or_else(|| panic!("{}: no {what} process", tab.label));
        assert!(
            process.pid > 0
                && process.started > 0
                && process.exact.boot_id.is_some()
                && process.exact.start_ticks.is_some(),
            "{}: its {what} as a process: {process:?}",
            tab.label
        );
    }
    assert_eq!(
        tab.program_state,
        SavedProgramState::Running,
        "{}",
        tab.label
    );
    assert!(
        !tab.claim_owner.is_empty() && !tab.pane_id.is_empty(),
        "{}",
        tab.label
    );
}

/// #2078 (a): the session the spyc that made the fixture saved, as this
/// build reads it, means what it meant to 3.0: where its spyc ran, each
/// project's columns and split, each tab's agent and how a restore starts it,
/// its closed project, its task and its claim.
#[test]
fn the_3_0_session_means_what_3_0_saved() {
    let m = read("saved", SAVED);
    assert_eq!(
        (m.version, m.name.as_str()),
        (MANIFEST_VERSION, "FIXTURE_SESSION")
    );
    assert!(m.pid.is_some() && m.process_started.is_some());
    assert!(m.process_exact.boot_id.is_some() && m.process_exact.start_ticks.is_some());
    // Saved on a process table that isn't this one: held, never taken for gone.
    assert_eq!(
        m.saved_where().as_deref(),
        Some("saved on fixture-host, another machine")
    );
    let labels: Vec<&str> = m.projects.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["caf\u{fffd}-alpha", "beta"]);
    assert_eq!(
        m.active().map(|p| p.label.as_str()),
        Some("caf\u{fffd}-alpha")
    );

    // Column a, its split's column b, and their paths, byte for byte.
    let a = project(&m, "caf\u{fffd}-alpha");
    assert_eq!(a.start_dir, alpha());
    assert_eq!(a.home.as_deref(), Some(alpha().as_path()));
    assert_eq!(a.anchor(), alpha());
    assert_eq!(a.left_cwd.as_deref(), Some(alpha().as_path()));
    let left = a.left_column.as_ref().expect("column a's state");
    assert_eq!(left.cursor.as_deref(), Some(Path::new("notes.txt")));
    assert_eq!(left.picks, [alpha().join("notes.txt")]);
    assert_eq!(left.filter.as_deref(), Some("*.txt"));
    let split = a.vsplit.as_ref().expect("alpha's split");
    assert!(split.focus_right && !split.full_height && split.preview_path.is_none());
    assert_eq!(split.right_cwd.as_deref(), Some(alpha().as_path()));
    let right = split.right_column.as_ref().expect("column b's state");
    assert_eq!(right.picks, [alpha().join("alpha-files.txt")]);
    assert_eq!(a.agent_hud, Some(crate::config::AgentHudMode::Full));
    assert_eq!(a.env.get("FIXTURE_ENV").map(String::as_str), Some("one"));
    let b = project(&m, "beta");
    let preview = b.vsplit.as_ref().expect("beta's split");
    assert!(preview.full_height && preview.right_cwd.is_none());
    assert_eq!(preview.preview_path, Some(at(b"/beta/beta-files.txt")));

    // Each agent's tab, and how a restore starts it.
    let kinds: Vec<AgentKind> = a.tabs.iter().map(SavedTab::effective_kind).collect();
    use AgentKind::{Agy, Claude, Codex, Other, Zot};
    assert_eq!(kinds, [Other, Claude, Codex, Agy, Zot, Claude]);
    for tab in every_tab(&m) {
        jarred_as_saved(tab);
    }
    let owners: BTreeSet<&str> = every_tab(&m)
        .iter()
        .map(|t| t.claim_owner.as_str())
        .collect();
    assert_eq!(
        owners.len(),
        every_tab(&m).len(),
        "each tab's claim owner is its own"
    );
    let shell = &a.tabs[0];
    assert_eq!(
        (shell.label.as_str(), shell.cwd.as_path()),
        ("shell", alpha().as_path())
    );
    assert_eq!(plan(shell).command, "sh");
    let agy = &a.tabs[3];
    assert_eq!(agy.agent_hint, Some(Agy));
    let p = plan(agy);
    assert_eq!(p.command, "fixture-agy", "a wrapper restarts as written");
    assert!(matches!(p.resume, crate::agent::ResumeAction::None));
    let codex = &a.tabs[2];
    assert_eq!(codex.codex_home, Some(at(b"/cx")));
    assert!(!codex.codex_home_unresolved);
    assert!(!matches!(
        plan(codex).resume,
        crate::agent::ResumeAction::Refuse { .. }
    ));
    for claude in [&a.tabs[1], &a.tabs[5]] {
        let sid = claude
            .agent_session_id
            .as_deref()
            .expect("claude's conversation");
        assert!(is_uuid(sid), "{sid}");
        assert_eq!(claude.agent_session_name.as_deref(), Some("fixture-chat"));
        assert_eq!(claude.claude_home, Some(at(b"/cc")));
    }
    assert!(
        a.tabs[5].built_by_spyc && every_tab(&m).iter().filter(|t| t.built_by_spyc).count() == 1
    );
    assert!(
        every_tab(&m)
            .iter()
            .all(|t| t.copy_of.is_none() && !t.unopened && t.live.is_none())
    );

    // Closed, its tab kept; the task's jar; and every jar a restore asks.
    let [gamma] = m.closed_projects.as_slice() else {
        panic!("one closed project: {:?}", m.closed_projects.len())
    };
    assert_eq!(gamma.project.label, "gamma");
    assert!(gamma.closed_secs > 0 && gamma.closed_secs <= m.epoch_secs);
    assert_eq!(
        gamma
            .project
            .tabs
            .iter()
            .map(|t| t.command.as_str())
            .collect::<Vec<_>>(),
        ["sh"]
    );
    assert_eq!(m.tasks.len(), 2, "a background task and a capture");
    for task in &m.tasks {
        assert!(
            task.title.starts_with("! ") && task.title.ends_with(&task.cmd_display),
            "{task:?}"
        );
        assert!(task.jar_socket.starts_with(at(b"/r/spyc/jars")), "{task:?}");
    }
    assert_eq!(m.jar_sockets().count(), every_tab(&m).len() + m.tasks.len());
}

/// #2078 (a): a 3.0 claude tab whose transcript is where its saved Claude
/// home says resumes that conversation on restore, by typing `/resume`; one
/// whose transcript isn't there starts fresh.
#[test]
fn a_3_0_claude_tab_resumes_its_conversation_where_its_home_has_it() {
    let m = read("saved", SAVED);
    let claude = &project(&m, "caf\u{fffd}-alpha").tabs[1];
    let sid = claude
        .agent_session_id
        .clone()
        .expect("claude's conversation");
    assert!(
        matches!(plan(claude).resume, crate::agent::ResumeAction::None),
        "premise: no transcript at the fixture's own home"
    );
    let home = tempfile::tempdir().expect("a Claude home");
    let projects = home.path().join("projects").join(project_slug(&claude.cwd));
    std::fs::create_dir_all(&projects).expect("its projects directory");
    std::fs::write(projects.join(format!("{sid}.jsonl")), "{}\n").expect("its transcript");
    let moved = SavedTab {
        claude_home: Some(home.path().to_path_buf()),
        ..claude.clone()
    };
    match plan(&moved).resume {
        crate::agent::ResumeAction::ClaudeStdin { session_id } => assert_eq!(session_id, sid),
        _ => panic!("a 3.0 claude tab with its transcript doesn't resume it"),
    }
    assert_eq!(plan(&moved).command, "claude");
}

/// #2078 (a): the session `:detach project` wrote for the project it moved,
/// as this build reads it: saved as no running spyc's, on its way to the
/// spyc in its own jar, its agents' last reports carried with their tabs.
#[test]
fn the_3_0_moved_session_carries_its_agents_reports() {
    let m = read("moved", MOVED);
    assert!(
        m.pid.is_none() && m.process_started.is_none(),
        "a handover's save names no spyc"
    );
    assert!(m.process_table.boot.is_some(), "it says where it was saved");
    assert_ne!(
        m.name, "FIXTURE_SESSION",
        "a session of its own, by a name of its own"
    );
    let [delta] = m.projects.as_slice() else {
        panic!("one project: {:?}", m.projects.len())
    };
    assert_eq!(
        (delta.label.as_str(), delta.start_dir.as_path()),
        ("delta", at(b"/delta").as_path())
    );
    assert!(m.closed_projects.is_empty() && m.tasks.is_empty());
    for tab in &delta.tabs {
        jarred_as_saved(tab);
    }
    let lives: Vec<&SavedLive> = delta.tabs.iter().filter_map(|t| t.live.as_ref()).collect();
    assert!(
        delta
            .tabs
            .iter()
            .all(|t| t.live.is_some() == (t.effective_kind() == AgentKind::Claude)),
        "each agent's tab, and only those, carries its last report"
    );
    for live in &lives {
        assert_eq!(live.status, "blocked");
        assert!(
            live.left_ms > 0 && live.left_ms <= crate::mcp_cmd::MAX_WAITING_TTL_MS,
            "{live:?}"
        );
    }
    assert!(
        lives
            .iter()
            .any(|l| l.blocked_on.as_deref() == Some("Bash")),
        "{lives:?}"
    );
    assert!(
        lives
            .iter()
            .any(|l| l.note.as_deref() == Some("fixture note")),
        "{lives:?}"
    );
    // The claim its agent made moved with it, still bound to that agent's tab.
    let [claim] = m.scope_claims.as_slice() else {
        panic!("one scope claim: {:?}", m.scope_claims)
    };
    assert!(
        delta.tabs.iter().any(|t| t.claim_owner == claim.owner),
        "{claim:?}"
    );
    assert_eq!(
        claim.intent,
        crate::state::scope_registry::ScopeIntent::Editing
    );
    assert_eq!(claim.paths, ["docs/*.md"]);
    assert_eq!(
        (claim.pr.as_deref(), claim.note.as_deref()),
        (Some("#2078"), Some("fixture claim"))
    );
    assert!(!claim.owner_label.is_empty() && claim.claimed_at_secs <= m.epoch_secs);
}

/// #2078 (a): the session of the spyc that restored the crashed one, one of
/// its jars silent: the tab whose jar didn't answer is kept saved, unopened,
/// naming that jar, which a later restore asks again and never starts
/// afresh.
#[test]
fn the_3_0_kept_tab_is_asked_again_and_not_started() {
    let saved = read("saved", SAVED);
    let m = read("kept", KEPT);
    let kept: Vec<&SavedTab> = every_tab(&m).into_iter().filter(|t| t.unopened).collect();
    let [kept] = kept.as_slice() else {
        panic!("one tab kept unopened: {}", kept.len())
    };
    let shell = &project(&saved, "caf\u{fffd}-alpha").tabs[0];
    assert_eq!(
        kept.jar_socket, shell.jar_socket,
        "the jar that didn't answer"
    );
    assert_eq!(
        (
            kept.label.as_str(),
            kept.claim_owner.as_str(),
            kept.pane_id.as_str()
        ),
        (
            shell.label.as_str(),
            shell.claim_owner.as_str(),
            shell.pane_id.as_str()
        ),
        "the record kept whole"
    );
    let socket = kept.jar_socket.clone().expect("its jar");
    assert!(
        m.jar_sockets().any(|s| s == socket),
        "a later restore asks its jar"
    );
    let gone: std::collections::HashSet<PathBuf> = std::iter::once(socket).collect();
    let without = m.without_jars(&gone);
    assert!(
        every_tab(&without).iter().all(|t| !t.unopened),
        "once another spyc has its jar, the kept tab goes with it"
    );
    assert!(
        m.pid.is_some() && m.pid != saved.pid,
        "the restoring spyc's own session"
    );
}

/// A machine as 3.0 names it in `process_place`, each synthetic: Linux's
/// `/etc/machine-id` (32 hex digits) and macOS's `kern.bootuuid`.
const LINUX_PLACE: &str = "0123456789abcdef0123456789abcdef";
const MAC_PLACE: &str = "01234567-89AB-CDEF-0123-456789ABCDEF";

/// The saved session's file as 3.0 writes it on a machine that names
/// itself: `process_place` as text beside the record's other `process_*`
/// keys, and `pid_ns` as `process_pid_ns`, the machine's own namespace on
/// Linux and absent on macOS. The run that made the fixture was in a
/// container with no machine id and a pid namespace of its own, so these two
/// keys are the only values set by hand.
fn saved_on_a_machine(place: &str, pid_ns: Option<u64>) -> Value {
    let mut file = json(SAVED);
    let record = file.as_object_mut().expect("a manifest is an object");
    record.insert("process_place".to_owned(), Value::from(place));
    record.remove("process_pid_ns");
    if let Some(ns) = pid_ns {
        record.insert("process_pid_ns".to_owned(), Value::from(ns));
    }
    file
}

/// #2078 (a): 3.0 writes `process_place` on every machine that names itself,
/// and it alone tells a session saved before a reboot from another
/// machine's. Set on the saved session as 3.0 writes it on Linux and on
/// macOS, the record this build reads, judged as a restore judges it, is
/// that machine's earlier boot from a later boot of the same machine, so its
/// spyc is gone, and elsewhere from a machine of another place, so it is
/// held. The frozen 3.0 shapes read the key and write it back, and this
/// build's save of the session keeps it for a 3.0 spyc.
#[test]
fn a_3_0_session_saved_before_a_reboot_is_this_machines() {
    use crate::proc_group::table::{INITIAL_PID_NS, Table, Whereabouts, judge};
    for (place, pid_ns) in [(LINUX_PLACE, Some(INITIAL_PID_NS)), (MAC_PLACE, None)] {
        let file = saved_on_a_machine(place, pid_ns);
        let m = read("saved", &file.to_string());
        let boot = m.process_table.boot.expect("the record's boot");
        let a_later_boot_of = |place: &str| Table {
            boot: Some(uuid::Uuid::from_u128(boot.as_u128() ^ 1)),
            pid_ns,
            place: Some(place.to_owned()),
            host: Some("fixture-host".to_owned()),
        };
        assert_eq!(
            judge(&m.process_table, &a_later_boot_of(place)),
            Whereabouts::EarlierBoot,
            "{place}: a 3.0 session saved before a reboot reads as another machine's"
        );
        assert_eq!(
            judge(&m.process_table, &a_later_boot_of("another-machine")),
            Whereabouts::Elsewhere,
            "{place}: a 3.0 session another machine saved reads as this one's"
        );
        let mut without = file.clone();
        without
            .as_object_mut()
            .expect("a manifest is an object")
            .remove("process_place");
        let without = read("saved", &without.to_string());
        assert_eq!(
            judge(&without.process_table, &a_later_boot_of(place)),
            Whereabouts::Elsewhere,
            "premise: without its place the record is another machine's"
        );

        let frozen: v3::Manifest =
            serde_json::from_value(file.clone()).expect("the frozen shapes read 3.0's file");
        assert_eq!(frozen.process_place.as_deref(), Some(place));
        let diff = differ(&file, &serde_json::to_value(&frozen).expect("JSON"));
        assert!(
            diff.is_empty(),
            "the frozen shapes don't write back 3.0's process_place:\n{}",
            diff.join("\n")
        );

        let dir = tempfile::tempdir().expect("a directory");
        save_in(dir.path(), &m, |path, bytes| std::fs::write(path, bytes))
            .expect("this build saves the 3.0 session");
        let written = std::fs::read_to_string(dir.path().join(session_file_name(m.id)))
            .expect("the file this build saved");
        let by_3_0: v3::Manifest =
            serde_json::from_str(&written).expect("a 3.0 spyc reads this build's save");
        assert_eq!(
            by_3_0.process_place.as_deref(),
            Some(place),
            "a 3.0 spyc doesn't find the place in this build's save"
        );
    }
}

/// A process record as 3.0 writes it on macOS: its exact start is the stored
/// one, in microseconds, in place of Linux's boot and ticks. Made here from
/// its start in seconds, so each record's is its own.
fn as_macos_writes_it(record: &mut serde_json::Map<String, Value>, prefix: &str) -> u64 {
    for linux in ["boot_id", "start_ticks"] {
        assert!(
            record.remove(&format!("{prefix}{linux}")).is_some(),
            "premise: the fixture's {prefix}{linux}: {record:?}"
        );
    }
    let secs = record[&format!("{prefix}started")]
        .as_u64()
        .expect("premise: a start in seconds");
    let us = secs * 1_000_000 + 123_456;
    record.insert(format!("{prefix}start_us"), Value::from(us));
    us
}

/// #2078 (a): the saved session as 3.0 writes it on macOS, whose exact starts
/// the Linux run couldn't make. This build reads each, its own spyc's, each
/// jar's and each program's, and tells that process by it from one that
/// started a microsecond later; the frozen 3.0 shapes write each back; and
/// this build's save keeps each for a 3.0 spyc.
#[test]
fn a_3_0_session_saved_on_macos_keeps_each_exact_start() {
    use crate::proc_group::{Exact, exact_same};
    let mac = |us| Exact {
        start_us: Some(us),
        ..Exact::NONE
    };
    let told_apart = |what: &str, saved: Exact, us: u64| {
        assert_eq!(saved, mac(us), "{what}: its exact start");
        assert_eq!(exact_same(saved, mac(us)), Some(true), "{what}");
        assert_eq!(exact_same(saved, mac(us + 1)), Some(false), "{what}");
    };
    let mut file = saved_on_a_machine(MAC_PLACE, None);
    let spyc = as_macos_writes_it(file.as_object_mut().expect("an object"), "process_");
    let mut processes = Vec::new();
    for project in file["projects"].as_array_mut().expect("projects") {
        for tab in project["tabs"].as_array_mut().expect("tabs") {
            for key in ["jar_process", "jar_program"] {
                if let Some(record) = tab.get_mut(key).and_then(Value::as_object_mut) {
                    processes.push(as_macos_writes_it(record, ""));
                }
            }
        }
    }
    assert!(
        processes.len() >= 10,
        "premise: jarred tabs: {}",
        processes.len()
    );

    let m = read("saved", &file.to_string());
    told_apart("the saving spyc", m.process_exact.into(), spyc);
    let read_back: Vec<JarProcess> = (m.projects.iter())
        .flat_map(tabs_of)
        .flat_map(|t| [t.jar_process, t.jar_program])
        .flatten()
        .collect();
    assert_eq!(read_back.len(), processes.len(), "a process was dropped");
    for (process, us) in read_back.iter().zip(processes) {
        told_apart(&format!("pid {}", process.pid), process.exact, us);
    }

    let frozen: v3::Manifest =
        serde_json::from_value(file.clone()).expect("the frozen shapes read 3.0's file");
    let frozen = serde_json::to_value(&frozen).expect("JSON");
    let diff = differ(&file, &frozen);
    assert!(
        diff.is_empty(),
        "the frozen shapes don't write back 3.0's macOS session:\n{}",
        diff.join("\n")
    );

    let dir = tempfile::tempdir().expect("a directory");
    save_in(dir.path(), &m, |path, bytes| std::fs::write(path, bytes))
        .expect("this build saves the 3.0 session");
    let written = std::fs::read_to_string(dir.path().join(session_file_name(m.id)))
        .expect("the file this build saved");
    let by_3_0: v3::Manifest =
        serde_json::from_str(&written).expect("a 3.0 spyc reads this build's save");
    let diff = differ(&frozen, &serde_json::to_value(&by_3_0).expect("JSON"));
    assert!(
        diff.is_empty(),
        "a 3.0 spyc reads this build's save otherwise than 3.0's own:\n{}",
        diff.join("\n")
    );
}

/// Fields of the manifest's types added since 3.0, as `Type.field`, each with
/// what this build reads in its place from a 3.0 file, which lacks it.
const ADDED_SINCE_3_0: &[(&str, &str)] = &[(
    "SavedTab.not_begun",
    "false, nothing known of the start: a tab saved as it started is refused, as 3.0 refuses it",
)];

/// Fields 3.0 writes that the run which made the fixture could not, each
/// with why, and the test that holds it where one does. The others' shapes
/// are pinned by the frozen types alone.
const NOT_IN_THE_FIXTURE: &[(&str, &str)] = &[
    (
        "Exact.start_us",
        "a jar's or its program's start in microseconds, read on macOS alone; \
         the fixture was made on Linux, which saves the boot and the ticks. \
         a_3_0_session_saved_on_macos_keeps_each_exact_start sets it on the \
         saved session as 3.0 writes it, and holds its meaning and its frozen \
         shape",
    ),
    (
        "ProcessExact.start_us",
        "the saving spyc's start in microseconds, read on macOS alone, held by \
         the same test",
    ),
    (
        "Table.place",
        "the machine id (/etc/machine-id), which the container that made the \
         fixture has none of. a_3_0_session_saved_before_a_reboot_is_this_machines \
         sets it on the saved session as 3.0 writes it, and holds its meaning and \
         its frozen shape",
    ),
    (
        "SavedTab.codex_home_unresolved",
        "set for a codex tab whose launch named neither CODEX_HOME nor HOME, so \
         spyc never learned its home; the fixture's codex learned its own",
    ),
];

/// A walked field's own key in a saved file: its `rename`, else its name.
/// `None` for a struct flattened into its owner's object, whose fields are
/// keys of that object.
fn key_of(w: &Walked) -> Option<String> {
    if w.serde.contains("flatten") && !w.serde.contains("saved_path") {
        return None;
    }
    let renamed = w
        .serde
        .split("rename = \"")
        .nth(1)
        .and_then(|r| r.split('"').next());
    Some(renamed.map_or_else(|| w.name.clone(), str::to_string))
}

/// Whether a walked field holds a path through `saved_path`, which writes its
/// bytes beside its text as `<key>_bytes` when the text can't hold them.
fn keeps_bytes(w: &Walked) -> bool {
    w.serde.contains("flatten") && w.serde.contains("saved_path")
}

/// What the fixture holds of each struct a manifest holds: the keys of
/// every object of it, and the structs met as a value at all.
#[derive(Default)]
struct Seen {
    keys: BTreeMap<String, BTreeSet<String>>,
    values: BTreeSet<String>,
}

/// Record `v` as a value of struct `ty`, and each value it holds of
/// another struct the walk found.
fn seen_in(walk: &Walk, ty: &str, v: &Value, seen: &mut Seen) {
    if v.is_null() {
        return;
    }
    seen.values.insert(ty.to_string());
    let Some(object) = v.as_object() else {
        return;
    };
    seen.keys
        .entry(ty.to_string())
        .or_default()
        .extend(object.keys().cloned());
    for w in walk.fields.iter().filter(|w| w.owner == ty) {
        for inner in w.holds.iter().filter(|h| walk.structs.contains(*h)) {
            match key_of(w) {
                None => seen_in(walk, inner, v, seen),
                Some(key) => match object.get(&key) {
                    Some(Value::Array(items)) => {
                        for item in items {
                            seen_in(walk, inner, item, seen);
                        }
                    }
                    Some(x) => seen_in(walk, inner, x, seen),
                    None => {}
                },
            }
        }
    }
}

/// The keys an object of struct `ty` may hold: its fields' keys, the
/// bytes beside a path's, and those of a struct flattened into it.
fn known_keys(walk: &Walk, ty: &str) -> BTreeSet<String> {
    let mut known = BTreeSet::new();
    for w in walk.fields.iter().filter(|w| w.owner == ty) {
        match key_of(w) {
            None => {
                for inner in w.holds.iter().filter(|h| walk.structs.contains(*h)) {
                    known.extend(known_keys(walk, inner));
                }
            }
            Some(key) => {
                if keeps_bytes(w) {
                    known.insert(format!("{key}_bytes"));
                }
                known.insert(key);
            }
        }
    }
    known
}

/// Each field of a struct the walk found, as `Type.field`, and of them those
/// the fixture holds no value of.
fn fields_and_missing(walk: &Walk, seen: &Seen) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut fields = BTreeSet::new();
    let mut missing = BTreeSet::new();
    for w in walk
        .fields
        .iter()
        .filter(|w| walk.structs.contains(&w.owner))
    {
        let Some(key) = key_of(w) else {
            continue;
        };
        let place = format!("{}.{}", w.owner, w.name);
        // A tuple struct's field is its whole value.
        let found = if key.parse::<usize>().is_ok() {
            seen.values.contains(&w.owner)
        } else {
            seen.keys.get(&w.owner).is_some_and(|k| k.contains(&key))
        };
        if !found {
            missing.insert(place.clone());
        }
        fields.insert(place);
    }
    (fields, missing)
}

/// The keys the fixture holds that no field of this build reads, as
/// `Type.key`. A struct flattened into another shares its object, whose keys
/// are checked as its owner's.
fn unknown_keys(walk: &Walk, seen: &Seen) -> Vec<String> {
    let flattened: BTreeSet<&String> = (walk.fields.iter())
        .filter(|w| key_of(w).is_none())
        .flat_map(|w| w.holds.iter().filter(|h| walk.structs.contains(*h)))
        .collect();
    let mut unknown = Vec::new();
    for (ty, keys) in seen.keys.iter().filter(|(ty, _)| !flattened.contains(ty)) {
        let known = known_keys(walk, ty);
        unknown.extend(keys.difference(&known).map(|k| format!("{ty}.{k}")));
    }
    unknown
}

/// #2078: each field the manifest's types write, found by the walk from
/// `Manifest`, is in the 3.0 fixture, or listed in [`ADDED_SINCE_3_0`] (or
/// [`NOT_IN_THE_FIXTURE`], a 3.0 field its run couldn't make), so a field a
/// later spyc adds fails this until it is listed on purpose. And each key the
/// fixture holds is one a field of this build reads, so a field renamed or
/// dropped since 3.0 fails it too. Fails closed: it must find the manifest's
/// types in the fixture, and each list names only fields that exist and that
/// the fixture lacks.
#[test]
fn every_field_the_manifest_writes_is_in_the_3_0_fixture_or_added_since() {
    let walk = walk(&["Manifest"]);
    let mut seen = Seen::default();
    for (_, text) in FILES {
        seen_in(&walk, "Manifest", &json(text), &mut seen);
    }
    let (fields, missing) = fields_and_missing(&walk, &seen);
    assert!(
        seen.keys.len() >= 10 && fields.len() >= 70,
        "premise: the fixture's objects are read as the manifest's types: {:?}, of {} fields",
        seen.keys.keys().collect::<Vec<_>>(),
        fields.len()
    );
    let listed: BTreeSet<String> = (ADDED_SINCE_3_0.iter().chain(NOT_IN_THE_FIXTURE))
        .map(|(f, _)| (*f).to_string())
        .collect();
    let unlisted: Vec<&String> = missing.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "fields the manifest writes that the 3.0 fixture lacks: list each in ADDED_SINCE_3_0 \
         with what a 3.0 file without it reads as: {unlisted:?}"
    );
    let stale: Vec<&String> = listed.difference(&missing).collect();
    assert!(
        stale.is_empty(),
        "listed as missing from the fixture, but no such field, or the fixture has it: {stale:?}"
    );
    let unknown = unknown_keys(&walk, &seen);
    assert!(
        unknown.is_empty(),
        "keys 3.0 wrote that no field of this build reads, so a 3.0 session loses them: {unknown:?}"
    );
}

/// #2078 (a): the session of a spyc that restored a copy of one saved on
/// another machine: the tabs spyc didn't build wait, unstarted, for the host
/// the record names, and the one spyc built starts afresh.
#[test]
fn a_3_0_copys_tabs_wait_for_the_machine_they_were_saved_on() {
    let saved = read("saved", SAVED);
    let m = read("copy", COPY);
    assert!(
        m.pid.is_some() && m.pid != saved.pid,
        "the copying spyc's own session"
    );
    assert_ne!(m.id, saved.id, "a copy has a file of its own");
    let held: Vec<&SavedTab> = every_tab(&m)
        .into_iter()
        .filter(|t| t.copy_of.is_some())
        .collect();
    assert!(
        !held.is_empty(),
        "the copy holds no tab for the host it was saved on"
    );
    for tab in &held {
        assert_eq!(
            tab.copy_of.as_deref(),
            Some("fixture-host"),
            "{}",
            tab.label
        );
        assert!(!tab.built_by_spyc, "{}", tab.label);
    }
    let built: Vec<&SavedTab> = every_tab(&m)
        .into_iter()
        .filter(|t| t.built_by_spyc)
        .collect();
    assert!(
        !built.is_empty() && built.iter().all(|t| t.copy_of.is_none()),
        "the tab spyc built starts in a copy"
    );
}
