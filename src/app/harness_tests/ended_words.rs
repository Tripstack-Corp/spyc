//! #2855: a tab whose program ended keeps its name, and each list that shows
//! the tab's state says how it ended in words of their own. The mark and the
//! words on the divider are `render/divider_tests.rs`'s.

use super::jar_start::{short_dir, tabs};
use super::projects_order::command;
use super::tab_order::named_tabs;
use super::*;
use crate::pane::pty_host::ProgramEnd;
use crate::pane::tabs::TabEnd;

/// What the pager holds, a line each.
fn paged(app: &App) -> String {
    let pager = app.view.project().pager.as_ref().expect("a pager");
    let lines = pager.lines.iter().map(ToString::to_string);
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn what_lists_an_ended_tab_says_how_it_ended() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = named_tabs(&tmp, &["aa", "bb"], 120);
        tabs(&mut app).active_info_mut().ended = Some(TabEnd::Seen(ProgramEnd::Signal(9)));

        command(&mut app, "tab-order");
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert_eq!(said, "tab-order: 1 aa  2 bb (ended by signal 9)");

        command(&mut app, "why-status");
        let said = paged(&app);
        assert!(said.contains("ended by signal 9 (process-exit)"), "{said}");
        assert!(
            said.contains("\"bb\"  ended=ended by signal 9  dot="),
            "{said}"
        );
        app.clear_pager();

        command(&mut app, "pane-info");
        let said = paged(&app);
        assert!(said.contains("[2] \"bb\", ended by signal 9"), "{said}");
        app.clear_pager();

        app.set_pane_focus(true);
        app.open_tab_menu();
        let title = (app.view.chord_hint.as_ref()).map(|hint| hint.title.clone());
        let title = title.expect("the tab's menu");
        assert!(title.starts_with("bb · ended by signal 9"), "{title}");
    });
}

/// A session saves the name alone. That the program ended is its program's
/// state there, which the mark changes nothing of.
#[test]
fn a_session_saves_an_ended_tab_by_its_name_alone() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = named_tabs(&tmp, &["aa"], 80);
        let before = app.build_manifest();
        tabs(&mut app).active_info_mut().ended = Some(TabEnd::Seen(ProgramEnd::Code(0)));
        let after = app.build_manifest();
        let tab = |saved: &crate::state::sessions::Manifest| {
            let tab = &saved.projects[0].tabs[0];
            (tab.label.clone(), format!("{:?}", tab.program_state))
        };
        assert_eq!(tab(&after).0, "aa");
        assert_eq!(tab(&after), tab(&before));
    });
}
