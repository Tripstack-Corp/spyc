//! A tab's terminal history keeps at most 10,000 lines. `^a v` says so at its
//! top once that is what it shows, as a transcript does (#2683).

use super::transcript_mermaid::{press, screen};
use super::*;

/// `^a v` on a tab `cols` wide whose program printed `1` to `last`, a line each.
fn history_of(last: usize, cols: u16, body: impl FnOnce(&mut App)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.view.term_size = (cols, 24);
        let program = format!("/bin/sh -c 'seq 1 {last}; exec tail -f /dev/null'");
        let wake = app.make_pane_wake();
        let context = app.view.project().context_path.clone();
        let pane =
            crate::pane::Pane::spawn(&program, 10, cols, tmp.path(), &context, wake).unwrap();
        let info = crate::pane::tabs::TabInfo::new("sh", tmp.path().to_path_buf());
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(
            crate::pane::tabs::TabEntry::new(pane, info),
        ));
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        crate::patience::until(
            "the last line",
            std::time::Duration::from_millis(10),
            || {
                tabs.active_mut().drain_output();
                let shown = tabs.active().visible_lines();
                shown.iter().any(|row| row.trim_end() == last.to_string())
            },
        );
        app.open_pane_scroll_pager();
        app.runtime.pane_scroll_settle = None;
        app.mount_terminal_scrollback();
        body(&mut app);
    });
}

fn first_line(app: &App) -> String {
    let view = app.view.project().scroll_pager.as_ref();
    view.expect("the history is open").lines[0].to_string()
}

/// Lines go some hundreds at a time, so a history that has lost some may hold
/// fewer than 10,000, and a wide pane keeps fewer: it says so then too.
#[test]
fn a_full_history_says_at_the_top_that_older_lines_are_gone() {
    for (last, cols) in [(10_050, 90), (10_300, 90), (12_345, 90), (7_000, 200)] {
        history_of(last, cols, |app| {
            screen(app);
            press(app, KeyCode::Char('g'));
            let shown = screen(app);
            let said = shown.lines().find(|row| row.contains("any older"));
            let said = said.unwrap_or_else(|| panic!("of {last} at {cols}: {shown}"));
            insta::allow_duplicates! {
                insta::assert_snapshot!(
                    said.trim(),
                    @"[… the terminal keeps at most 10,000 lines: any older ones are gone …]"
                );
            }

            // It is no line of the program's: a copy leaves it out.
            let effects = press(app, KeyCode::Char('y'));
            let copied = effects.iter().find_map(|effect| match effect {
                Effect::CopyToPagerClipboard { text, .. } => Some(text.as_str()),
                _ => None,
            });
            let copied = copied.expect("a copy");
            assert!(copied.contains(&format!("\n{last}")), "the program's lines");
            assert!(!copied.contains("any older ones"), "and no other");
        });
    }
}

#[test]
fn a_history_with_all_its_lines_says_nothing() {
    for last in [200, 9_900] {
        history_of(last, 90, |app| assert_eq!(first_line(app), "1", "{last}"));
    }
}
