//! A saved session whose paths aren't UTF-8 (#1720, boundary 9). The owner's
//! ruling: each path's string field is always written, its exact bytes go in
//! an optional field beside it, and a tab that can't be saved never costs the
//! session. Across versions both ways, against 3.0's shapes (`frozen_v3.rs`).

use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use super::frozen_v3 as v3;
use super::*;

/// A path of `bytes`, as they are.
fn raw(bytes: &[u8]) -> PathBuf {
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

/// `name` under a directory whose name isn't UTF-8 (Latin-1 `café`).
fn not_utf8(name: &str) -> PathBuf {
    raw(&[b"/caf\xe9/".as_slice(), name.as_bytes()].concat())
}

/// `name` under a directory whose name is UTF-8.
fn utf8(name: &str) -> PathBuf {
    PathBuf::from(format!("/caf\u{e9}/{name}"))
}

fn tab(cwd: PathBuf) -> SavedTab {
    let mut tab: SavedTab = serde_json::from_value(serde_json::json!({
        "command": "sh", "label": "sh", "cwd": "/tmp"
    }))
    .expect("a tab");
    tab.cwd = cwd;
    tab
}

/// A manifest holding a path made by `at` in every place a manifest saves
/// one, and a plain tab beside the one whose paths those are.
fn manifest_with(at: impl Fn(&str) -> PathBuf) -> Manifest {
    let mut odd = tab(at("cwd"));
    odd.jar_socket = Some(at("j.sock"));
    odd.codex_home = Some(at("codex"));
    odd.claude_home = Some(at("claude"));
    let mut m = Manifest::one_project(1, 2, "N", at("start"), vec![tab("/plain".into()), odd]);
    let p = &mut m.projects[0];
    p.home = Some(at("home"));
    p.left_cwd = Some(at("left"));
    p.left_column = Some(SavedColumn {
        cursor: Some(at("cursor")),
        picks: vec![at("pick"), PathBuf::from("/plain/pick")],
        filter: None,
    });
    p.vsplit = Some(SavedVsplit {
        width_pct: 50,
        full_height: true,
        focus_right: false,
        preview_path: Some(at("preview")),
        right_cwd: Some(at("right")),
        right_column: Some(SavedColumn {
            cursor: Some(at("rcursor")),
            picks: vec![at("rpick")],
            ..SavedColumn::default()
        }),
    });
    m.tasks = vec![SavedTask {
        title: "t".into(),
        cmd_display: "c".into(),
        jar_socket: at("task.sock"),
    }];
    let closed = m.projects[0].clone();
    m.closed_projects = vec![ClosedProject {
        closed_secs: 3,
        project: closed,
    }];
    m
}

/// Every path a manifest saves, in one order.
fn paths(m: &Manifest) -> Vec<PathBuf> {
    let column = |c: &Option<SavedColumn>| {
        c.iter()
            .flat_map(|c| c.cursor.iter().chain(&c.picks).cloned())
            .collect::<Vec<_>>()
    };
    let project = |p: &SavedProject| {
        let mut out = vec![p.start_dir.clone()];
        out.extend(p.home.clone());
        out.extend(p.left_cwd.clone());
        out.extend(column(&p.left_column));
        if let Some(v) = &p.vsplit {
            out.extend(v.preview_path.clone());
            out.extend(v.right_cwd.clone());
            out.extend(column(&v.right_column));
        }
        for t in &p.tabs {
            out.push(t.cwd.clone());
            out.extend(t.jar_socket.clone());
            out.extend(t.codex_home.clone());
            out.extend(t.claude_home.clone());
        }
        out
    };
    let mut out: Vec<PathBuf> = m.projects.iter().flat_map(project).collect();
    out.extend(m.closed_projects.iter().flat_map(|c| project(&c.project)));
    out.extend(m.tasks.iter().map(|t| t.jar_socket.clone()));
    out
}

/// [`paths`], of a manifest as 3.0 reads it.
fn v3_paths(m: &v3::Manifest) -> Vec<PathBuf> {
    let column = |c: &Option<v3::SavedColumn>| {
        c.iter()
            .flat_map(|c| c.cursor.iter().map(PathBuf::from).chain(c.picks.clone()))
            .collect::<Vec<_>>()
    };
    let project = |p: &v3::SavedProject| {
        let mut out = vec![p.start_dir.clone()];
        out.extend(p.home.clone());
        out.extend(p.left_cwd.clone());
        out.extend(column(&p.left_column));
        if let Some(v) = &p.vsplit {
            out.extend(v.preview_path.clone());
            out.extend(v.right_cwd.clone());
            out.extend(column(&v.right_column));
        }
        for t in &p.tabs {
            out.push(t.cwd.clone());
            out.extend(t.jar_socket.clone());
            out.extend(t.codex_home.clone());
            out.extend(t.claude_home.clone());
        }
        out
    };
    let mut out: Vec<PathBuf> = m.projects.iter().flat_map(project).collect();
    out.extend(m.closed_projects.iter().flat_map(|c| project(&c.project)));
    out.extend(m.tasks.iter().map(|t| t.jar_socket.clone()));
    out
}

/// Save `m` as spyc does, and read back every session in the directory.
fn saved_and_loaded(m: &Manifest) -> (String, Vec<Manifest>) {
    let dir = tempfile::tempdir().expect("a directory");
    save_in(dir.path(), m, |path, bytes| std::fs::write(path, bytes))
        .expect("a session whose paths aren't UTF-8 saves");
    let text = std::fs::read_to_string(dir.path().join(session_file_name(m.id))).expect("its file");
    (text, load_manifests_in(dir.path()))
}

/// Every path in the manifest, saved and read back, is the same bytes.
#[test]
fn a_session_whose_paths_arent_utf8_restores_them_byte_for_byte() {
    let m = manifest_with(not_utf8);
    assert_eq!(paths(&m).len(), 31, "premise: every place a path is saved");
    let (_, loaded) = saved_and_loaded(&m);
    assert_eq!(loaded.len(), 1, "the session is read");
    assert_eq!(paths(&loaded[0]), paths(&m));
}

/// A tab whose directory isn't UTF-8 costs neither the session nor the tabs
/// beside it.
#[test]
fn a_tab_that_cant_be_saved_as_text_never_costs_the_session() {
    let m = Manifest::one_project(
        1,
        2,
        "N",
        "/plain",
        vec![
            tab("/plain/a".into()),
            tab(not_utf8("b")),
            tab("/plain/c".into()),
        ],
    );
    let (_, loaded) = saved_and_loaded(&m);
    let tabs: Vec<PathBuf> = loaded
        .iter()
        .flat_map(|m| m.projects[0].tabs.iter().map(|t| t.cwd.clone()))
        .collect();
    assert_eq!(
        tabs,
        [
            PathBuf::from("/plain/a"),
            not_utf8("b"),
            PathBuf::from("/plain/c")
        ]
    );
}

/// What this spyc writes, 3.0 reads: every path's string field is there,
/// a path that isn't UTF-8 as its text with U+FFFD for each byte that isn't,
/// and a path that is, as it was. Only a path that isn't UTF-8 has its bytes
/// written beside it.
#[test]
fn a_3_0_spyc_reads_what_this_one_saves() {
    let m = manifest_with(not_utf8);
    let (text, _) = saved_and_loaded(&m);
    let read: v3::Manifest = serde_json::from_str(&text).expect("3.0 reads it");
    let lossy: Vec<PathBuf> = paths(&m)
        .iter()
        .map(|p| PathBuf::from(p.to_string_lossy().into_owned()))
        .collect();
    assert_eq!(v3_paths(&read), lossy);
    assert_eq!(read.projects[0].tabs[0].cwd, PathBuf::from("/plain"));
    let json: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let tabs = &json["projects"][0]["tabs"];
    assert_eq!(tabs[1]["cwd"], "/caf\u{fffd}/cwd");
    assert_eq!(
        tabs[1]["cwd_bytes"],
        serde_json::json!(not_utf8("cwd").as_os_str().as_bytes())
    );
    assert!(
        tabs[0].get("cwd_bytes").is_none(),
        "a UTF-8 path has no bytes: {}",
        tabs[0]
    );

    // Every path UTF-8: what 3.0 wrote, byte for byte.
    let (text, _) = saved_and_loaded(&manifest_with(utf8));
    assert!(!text.contains("_bytes"), "{text}");
}

/// What 3.0 saved, this spyc reads: every path as it was.
#[test]
fn this_spyc_reads_what_a_3_0_spyc_saved() {
    let m = manifest_with(utf8);
    let json = serde_json::to_value(&m).expect("JSON");
    let by_3_0: v3::Manifest = serde_json::from_value(json).expect("3.0's shape");
    let written = serde_json::to_value(&by_3_0).expect("as 3.0 writes it");
    let read = parse_manifest(written).expect("this spyc reads 3.0's file");
    assert_eq!(paths(&read), paths(&m));
}

/// Every path a saved session writes goes through `saved_path`: a field
/// that holds a path, in a type spyc saves, has its bytes beside its text.
/// Fails closed: it must find each kind of field.
#[test]
fn every_saved_path_keeps_its_bytes() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/state/sessions");
    let mut found = 0;
    let mut bare = Vec::new();
    for file in ["mod.rs", "manifest.rs"] {
        let text = std::fs::read_to_string(root.join(file)).expect("a session source");
        let production = crate::guard_support::production_half(&text);
        let mut saved = false;
        let mut attrs = String::new();
        for line in production.lines().map(str::trim) {
            if line.starts_with("#[derive(") {
                saved = line.contains("Serialize");
            }
            if line.starts_with("#[") {
                attrs.push_str(line);
                continue;
            }
            if line.starts_with("///") || line.starts_with("//") {
                continue;
            }
            let field = line.starts_with("pub ") && !line.contains('(') && line.ends_with(',');
            let path = ["PathBuf", "OsString", "Path>", "cursor:"]
                .iter()
                .any(|t| line.contains(t));
            if saved && field && path {
                found += 1;
                if !(attrs.contains("flatten") && attrs.contains("saved_path::")) {
                    bare.push(format!("{file}: {line}"));
                }
            }
            attrs.clear();
        }
    }
    assert!(
        found >= 12,
        "the guard found only {found} saved path fields: it checks nothing"
    );
    assert!(
        bare.is_empty(),
        "a saved path without its bytes:\n{}",
        bare.join("\n")
    );
}
