//! Each message that names the way to detach names one that works where it is
//! shown: `^d` in the file list asks for a second press (#2866), and a key typed
//! into a pane is the program's.

use super::clicks::drawn;
use super::detach_waits::{asked, ctrl, flash};
use super::projects_open::with_three;
use super::unseen_ends::unseen_tab;
use super::*;
use crate::pane::jar::remote::FarTab;
use crate::state::sessions::{SavedProgramState, SavedRemote};

/// Its jar is this spyc's own: a detach only frees the terminal.
fn own_jar(app: &mut App, dir: &std::path::Path) {
    app.state.session_name = Some("ANISE".into());
    app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
        "ANISE",
        dir.join("ANISE.sock"),
    ));
}

/// Whether a detach was asked of the loop, in either kind of spyc.
fn detaches(app: &App) -> bool {
    asked(app) || app.runtime.detach_pending
}

/// A key, routed by what the loop saw last.
fn types(app: &mut App, key: KeyEvent) {
    app.snapshot_pane_routing();
    app.handle_input(crossterm::event::Event::Key(key)).unwrap();
}

/// The row that holds `text`, drawn 80 columns wide.
fn row_with(app: &mut App, text: &str) -> String {
    app.view.term_size = (80, 24);
    let buf = drawn(app);
    let rows: Vec<String> = (0..24)
        .map(|y| (0..80).map(|x| buf[(x, y)].symbol()).collect())
        .collect();
    let row = rows.iter().find(|row| row.contains(text));
    row.unwrap_or_else(|| panic!("no row says {text:?}: {rows:#?}"))
        .trim_end()
        .to_owned()
}

/// The active tab's program may run on `buildbox`, and nothing links to it.
fn unlinked_tab(app: &mut App, dir: &std::path::Path) {
    unseen_tab(app, dir);
    let tabs = app.runtime.project_mut().pane_tabs.as_mut().expect("a tab");
    let info = tabs.active_info_mut();
    let saved = SavedRemote {
        host: "buildbox".into(),
        instance: "i".into(),
        socket: "/run/0123456789abcdef.sock".into(),
    };
    let (cwd, ran) = (std::path::Path::new("/srv"), SavedProgramState::Running);
    info.far = Some(FarTab::from_saved(&info.id, &saved, cwd, ran));
}

/// `Q`'s message and `:q`'s question: `^d` twice, and after either it takes two.
#[test]
fn a_quit_says_to_press_ctrl_d_twice() {
    with_three(|t| {
        let app = &mut t.app;
        app.open_tab_outside_a_jar("sh", &t.x_home);
        own_jar(app, &t.home);
        app.set_pane_focus(false);
        types(app, key('Q'));
        insta::assert_snapshot!(
            row_with(app, "press again to quit"),
            @"1 running process; ^d twice detaches and keeps all running — press again to quit"
        );
        types(app, ctrl('d'));
        assert!(!detaches(app), "premise: one asks");
        types(app, ctrl('d'));
        assert!(detaches(app), "{:?}", flash(app));

        app.quit_command();
        let Mode::Prompting(prompt) = &app.state.mode else {
            panic!("no question: {:?}", flash(app));
        };
        let asks = "^d twice detaches and keeps all running";
        assert!(prompt.prefix.contains(asks), "{}", prompt.prefix);
    });
}

/// `:detach project` with one project open.
#[test]
fn a_refused_detach_of_the_only_project_says_to_press_ctrl_d_twice() {
    super::clicks::listing(|app, _| {
        app.detach_project("");
        assert_eq!(
            flash(app),
            "detach project: it's the only one open (^d twice detaches spyc)"
        );
    });
}

/// A key typed into a tab whose program has no link. The pane has the keyboard,
/// so `^d` would be typed into it too: the keys named are the pane's.
#[test]
fn a_key_a_tab_cant_send_names_the_panes_way_to_detach() {
    with_three(|t| {
        let app = &mut t.app;
        unlinked_tab(app, &t.x_home);
        own_jar(app, &t.home);
        app.set_pane_focus(true);
        types(app, key('k'));
        let said = flash(app);
        assert_eq!(
            said,
            "not sent: no link to buildbox; ^a Space d, then `spyc attach`"
        );
        assert!(said.chars().count() <= 80, "wider than 80 columns: {said}");
        types(app, ctrl('d'));
        types(app, ctrl('d'));
        assert!(!detaches(app), "premise: `^d` is typed into the pane");
        for key in [ctrl('a'), key(' '), key('d')] {
            types(app, key);
        }
        assert!(detaches(app), "{:?}", flash(app));
    });
}

/// `:detach tab` of that tab names `:detach`, which needs no second press.
#[test]
fn a_tab_that_cant_move_names_the_command_that_detaches() {
    with_three(|t| {
        let app = &mut t.app;
        unlinked_tab(app, &t.x_home);
        own_jar(app, &t.home);
        assert_eq!(app.tab_to_move(""), None);
        let said = flash(app);
        assert!(
            said.contains("it has no link to buildbox; :detach, then spyc attach, takes it back"),
            "{said}"
        );
        app.dispatch_command("detach");
        assert!(detaches(app), "{:?}", flash(app));
    });
}
