//! `:yank-lines N` (#39): the newest lines of the pane, on the clipboard.

use super::*;

/// An `App` whose pane, `rows` high, has printed `1` to `40` a line each, and
/// whose clipboard is the file returned.
fn counted(root: &std::path::Path, rows: u16) -> (App, std::path::PathBuf) {
    let mut app = App::test_app(root.to_path_buf());
    let (clipboard, script) = (root.join("clipboard"), root.join("clip.sh"));
    let at = clipboard.display();
    std::fs::write(&script, format!("cat > {at}.part\nmv {at}.part {at}\n")).unwrap();
    app.state.active_project_mut().config.clipboard.command =
        Some(format!("/bin/sh {}", script.display()));
    let wake = app.make_pane_wake();
    let pane = crate::pane::Pane::spawn(
        "/bin/sh -c 'seq 1 40; exec tail -f /dev/null'",
        rows,
        80,
        root,
        &app.view.project().context_path,
        wake,
    )
    .unwrap();
    let info = crate::pane::tabs::TabInfo::new("sh", root.to_path_buf());
    app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(
        crate::pane::tabs::TabEntry::new(pane, info),
    ));
    let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
    crate::patience::until(
        "the pane to show 40",
        std::time::Duration::from_millis(10),
        || {
            tabs.active_mut().drain_output();
            let shown = tabs.active().visible_lines();
            shown.iter().any(|row| row.trim_end() == "40")
        },
    );
    app.state.active_project_mut().focus = state::Focus::FileList;
    (app, clipboard)
}

/// Run `:command` from the prompt, and what it reads from the pane.
fn run(app: &mut App, command: &str) {
    app.handle_key(key(':')).unwrap();
    for c in command.chars() {
        app.handle_key(key(c)).unwrap();
    }
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    for effect in app.handle_key(enter).unwrap() {
        if let Effect::ReadPaneText { kind, then } = effect {
            app.execute_pane_text(kind, then);
        }
    }
}

/// `first` to `40`, a line each.
fn counting_from(first: usize) -> String {
    let lines: Vec<String> = (first..=40).map(|n| n.to_string()).collect();
    lines.join("\n")
}

/// The newest N lines with text at the end: blank rows under a short output
/// aren't lines of it, and lines that have scrolled off count. More than there
/// are gives what there is.
#[test]
fn yank_lines_copies_the_newest_lines() {
    for (rows, command, first) in [
        (60, "yank-lines 3", 38),
        (10, "yank-lines 3", 38),
        (10, "yank-lines 25", 16),
        (10, "yank-lines 500", 1),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let (mut app, clipboard) = counted(tmp.path(), rows);
            run(&mut app, command);
            let tick = std::time::Duration::from_millis(10);
            crate::patience::until("the copy to end", tick, || {
                app.apply_clipboard_writes();
                app.flash_text() != Some("copying to the clipboard…")
            });
            let flash = app.flash_text().unwrap_or_default();
            let want = format!("yanked {} lines from the tab", 41 - first);
            assert_eq!(flash, want, "`:{command}` in {rows} rows");
            crate::patience::until(
                "the clipboard's command to end",
                std::time::Duration::from_millis(10),
                || clipboard.exists(),
            );
            let copied = std::fs::read_to_string(&clipboard).unwrap();
            assert_eq!(copied, counting_from(first), "`:{command}` in {rows} rows");
        });
    }
}

/// Without a count of lines there is nothing to copy, and the flash says what
/// it wants. With no pane it says so.
#[test]
fn yank_lines_wants_a_number_and_a_pane() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        for command in ["yank-lines", "yank-lines 0", "yank-lines ten"] {
            run(&mut app, command);
            let flash = app.flash_text().unwrap_or_default();
            assert!(flash.contains("how many lines"), "`:{command}`: {flash}");
        }
        run(&mut app, "yank-lines 5");
        assert_eq!(
            app.flash_text().unwrap_or_default(),
            "no tab is open (^a c opens one)"
        );
    });
}
