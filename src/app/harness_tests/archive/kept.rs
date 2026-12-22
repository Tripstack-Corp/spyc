//! An archive's unwritten changes when spyc ends and nobody was asked about
//! them: they are kept, never deleted with the other extracted files (#2464).

use super::*;
use crate::handover_fault::Point;

const CHANGED: &str = "# changed by an agent\n";

/// A named session's app with `pkg.zip` mounted, extracted where spyc extracts
/// under its state root, its `README.md` read. `check` gets the extracted
/// copy, for an agent to change, and the folder spyc extracts under.
fn with_extracted(check: impl FnOnce(&mut App, &Path, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let archives = dir.join("state/archives");
        let mut app = App::test_app(dir.clone());
        app.state.session_name = Some("ANISE".into());
        let staging = archives.join(format!("{}-0123456789abcdef", std::process::id()));
        mount_inline(&mut app, &archive, &staging);
        app.apply(&Action::Down(1)).unwrap();
        let fx = app.apply(&Action::Take).unwrap();
        settle(&mut app, fx);
        let mount = app.state.mounts.get(&archive).expect("mounted");
        let copy = mount.staging_path(mount.index.get("README.md").unwrap());
        assert!(copy.exists(), "premise: the member was extracted");
        check(&mut app, &copy, &archives);
    });
}

/// How many files under `dir` hold the change.
fn copies_changed(dir: &Path) -> usize {
    let mut found = 0;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            found += copies_changed(&entry.path());
        } else if std::fs::read_to_string(entry.path()).is_ok_and(|t| t == CHANGED) {
            found += 1;
        }
    }
    found
}

/// The list of changes in the one folder of kept changes, which has the
/// changed copy too.
fn kept_with(archives: &Path) -> String {
    let kept: Vec<PathBuf> = std::fs::read_dir(archives)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let [folder] = &kept[..] else {
        panic!("more than the kept folder is left: {kept:?}");
    };
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("unwritten-"),
        "a start's sweep would delete {folder:?}"
    );
    assert_eq!(copies_changed(&folder.join("files")), 1, "{folder:?}");
    std::fs::read_to_string(folder.join("changes.txt")).unwrap()
}

/// What a handover does once the session's new jar runs.
fn let_the_jars_go(app: &mut App) {
    let saved = app
        .save_released(Point::DetachSaved)
        .expect("the session saved as released");
    app.release_jars(saved, Point::DetachReleased);
}

/// Nothing was unwritten at the `^d`, so it asked nothing; an agent saves a
/// member while the session's jar starts, before the extracted files go.
#[test]
fn a_change_saved_after_a_detach_was_let_through_is_kept() {
    with_extracted(|app, copy, archives| {
        app.detach();
        assert!(app.runtime.handover_state.asked, "premise: it goes ahead");
        std::fs::write(copy, CHANGED).unwrap();
        let_the_jars_go(app);
        assert_eq!(copies_changed(archives), 1, "the change was dropped");
        let list = kept_with(archives);
        assert!(list.contains("/pkg.zip\n"), "{list}");
        assert!(list.contains("changed README.md\n"), "{list}");
    });
}

#[test]
fn a_change_saved_after_a_quit_was_let_through_is_kept() {
    with_extracted(|app, copy, archives| {
        app.quit_command();
        assert!(app.state.should_quit, "premise: it quits at once");
        std::fs::write(copy, CHANGED).unwrap();
        app.run_teardown();
        assert_eq!(copies_changed(archives), 1, "the change was dropped");
    });
}

/// The changes a yes let go are dropped, with every other extracted file.
#[test]
fn the_changes_a_yes_let_go_are_dropped() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let yes = || Event::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.detach();
        app.handle_input(yes()).unwrap();
        assert!(app.runtime.handover_state.asked, "premise: a yes detaches");
        let_the_jars_go(app);
        assert_eq!(copies_changed(archives), 0);
        assert_eq!(std::fs::read_dir(archives).unwrap().count(), 0);
    });
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.quit_command();
        app.handle_input(yes()).unwrap();
        assert!(app.state.should_quit, "premise: a yes quits");
        app.run_teardown();
        assert_eq!(copies_changed(archives), 0);
        assert_eq!(std::fs::read_dir(archives).unwrap().count(), 0);
    });
}

/// A lost terminal can be asked nothing, and its spyc leaves the extracted
/// files; the next spyc's start keeps the changes among them.
#[test]
fn a_change_unwritten_when_the_terminal_is_lost_outlives_the_next_start() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.end_loop(&Err(crate::app::proc::lost_on_write(anyhow::anyhow!(
            "gone"
        ))));
        // That spyc has gone: its files are now a dead process's.
        let own = std::process::id().to_string();
        for entry in std::fs::read_dir(archives).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(rest) = name.strip_prefix(&own) {
                std::fs::rename(entry.path(), archives.join(format!("4194304{rest}"))).unwrap();
            }
        }
        crate::app::archive::sweep_orphan_staging();
        assert_eq!(copies_changed(archives), 1, "the next start deleted it");
        assert!(kept_with(archives).contains("changed README.md\n"));
        app.state.flash_info("1 tab restored");
        app.say_kept_archives();
        let said = &app.state.flash.as_ref().expect("a flash").text;
        assert!(said.starts_with("unwritten changes to pkg.zip"), "{said}");
        assert!(said.contains("1 tab restored"), "{said}");
    });
}

/// `spyc shutdown` ends the session with the archives its user let go; one it
/// didn't name, as when it was changed after the question, is kept.
#[test]
fn a_shutdown_drops_only_the_archives_it_names() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    for (named, left) in [(true, 0), (false, 1)] {
        with_extracted(|app, copy, archives| {
            std::fs::write(copy, CHANGED).unwrap();
            let asked = app.execute_mcp_command(McpCommand::UnwrittenArchives);
            let McpResponse::Ok { message } = asked else {
                panic!("{asked:?}");
            };
            let answer: serde_json::Value = serde_json::from_str(&message).unwrap();
            let archive = answer["archives"][0].as_str().expect("named").to_string();
            assert!(archive.ends_with("/pkg.zip"), "{answer}");
            let drop = if named { vec![archive] } else { Vec::new() };
            app.execute_mcp_command(McpCommand::Shutdown { drop });
            assert!(app.state.should_quit);
            app.run_teardown();
            assert_eq!(copies_changed(archives), left, "named: {named}");
        });
    }
}
