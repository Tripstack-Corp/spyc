//! A tab whose terminal closed with its program's end unseen, its mark `?`:
//! the program may have let go of its terminal and run on, and closing the
//! tab ends it (#1936). So each road that closes the tab asks first, naming
//! the program and saying it is ended, and no key typed before the question
//! was drawn answers it. One whose end was seen closes with no question.

use super::projects_close::leader_from_pane;
use super::projects_open::with_three;
use super::*;
use crate::pane::tabs::TabInfo;

/// The label the active tab has.
fn label(app: &App) -> String {
    app.active_tab_info()
        .map_or_else(String::new, TabInfo::shown_with_end)
}

/// Drain the tab as the loop does until its label ends with `mark`.
fn until_marked(app: &mut App, mark: &str) {
    let mut patience = crate::patience::Patience::new(format!("the tab to read {mark}"));
    while !label(app).ends_with(mark) {
        patience.tick(|| label(app));
        app.drain_pane_output();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// A tab named `vite` whose program let go of its terminal and runs on: its
/// pid, once the tab reads `may still run`.
pub(super) fn unseen_tab(app: &mut App, dir: &std::path::Path) -> u32 {
    crate::shell::with_test_shell(crate::test_programs::LETS_GO_SHELL, || {
        app.open_tab_outside_a_jar(&crate::test_programs::drops_its_terminal(dir, false), dir);
    });
    let tabs = app.runtime.project_mut().pane_tabs.as_mut().expect("a tab");
    tabs.active_info_mut().relabel("vite");
    let pid = tabs.active().process_id().expect("its program's pid");
    until_marked(app, "vite (may still run)");
    let mut patience = crate::patience::Patience::new("the program to say it let go");
    while !std::fs::read_to_string(dir.join("let-go")).is_ok_and(|s| s.ends_with('\n')) {
        patience.tick(String::new);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    pid
}

/// What the question up now says.
fn question(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(p) => Some(p.prefix.clone()),
        Mode::Normal => None,
    }
}

/// `c`, read by the input reader earlier, taken by the loop now.
fn taken(app: &mut App, c: char) {
    app.runtime.inputs_handled += 1;
    app.handle_key(key(c)).unwrap();
}

/// A key read by the input reader now.
fn read_one(app: &App) {
    (app.runtime.inputs_read).fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// What is up now drawn, as the loop draws a frame.
fn drawn(app: &mut App) {
    let sent = (app.runtime.inputs_read).load(std::sync::atomic::Ordering::SeqCst);
    app.note_frame_drawn(sent);
}

/// Wait until `pid` has ended.
fn ends(pid: u32) {
    let mut patience = crate::patience::Patience::new(format!("pid {pid} to end"));
    while crate::sysinfo::pid_alive(pid) {
        patience.tick(String::new);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `close`, a road that closes a tab, on one whose program let go of its
/// terminal: it asks, naming the program and saying it is ended; a `y` typed
/// ahead of the question answers nothing; `n` keeps the tab and the program;
/// and `y` is taken, after which `then` sees it done.
fn asks_first(close: impl Fn(&mut App), then: impl Fn(&mut App)) {
    with_three(|t| {
        let app = &mut t.app;
        let pid = unseen_tab(app, &t.x_home);

        close(app);
        let Some(asked) = question(app) else {
            panic!("it asked nothing, and says {:?}", app.flash_text());
        };
        assert!(
            asked.contains("'vite'")
                && (asked.contains("if it still runs") || asked.contains("may still run")),
            "the question names no program that may run: {asked}"
        );
        assert!(asked.contains("ends it"), "nor says it is ended: {asked}");
        assert!(
            !asked.contains("(may still run)"),
            "it names the mark: {asked}"
        );

        read_one(app);
        taken(app, 'y');
        assert!(
            question(app).is_some(),
            "a key taken before it was drawn answered it"
        );
        read_one(app);
        drawn(app);
        taken(app, 'y');
        assert!(
            question(app).is_some(),
            "a key read before it was drawn answered it"
        );
        assert!(crate::sysinfo::pid_alive(pid), "its program was ended");

        read_one(app);
        taken(app, 'n');
        assert!(question(app).is_none(), "`n` left the question up");
        assert!(label(app).starts_with("vite"), "`n` closed the tab");
        assert!(crate::sysinfo::pid_alive(pid), "`n` ended its program");

        close(app);
        assert!(question(app).is_some(), "it asks each time");
        drawn(app);
        read_one(app);
        taken(app, 'y');
        assert!(question(app).is_none(), "`y` left the question up");
        then(app);
        ends(pid);
    });
}

/// `close` on a tab whose program let go of its terminal and has since been
/// seen to end asks nothing, and `done` holds at once.
fn asks_nothing_once_ended(close: impl Fn(&mut App), done: impl Fn(&App) -> bool) {
    with_three(|t| {
        let app = &mut t.app;
        let pid = unseen_tab(app, &t.x_home);
        let program = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw);
        rustix::process::kill_process(program.unwrap(), rustix::process::Signal::HUP).unwrap();
        until_marked(app, "vite (exited 0)");

        close(app);
        assert_eq!(question(app), None, "it asked about a program that ended");
        assert!(done(app), "it did nothing: {:?}", app.flash_text());
    });
}

fn prefixed(c: char) -> impl Fn(&mut App) {
    move |app| {
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        app.handle_key(key(c)).unwrap();
    }
}

fn command(line: &'static str) -> impl Fn(&mut App) {
    move |app| {
        app.dispatch_command(line);
    }
}

fn space_x(app: &mut App) {
    leader_from_pane(app, 'x');
}

fn no_tab(app: &App) -> bool {
    app.runtime.project().pane_tabs.is_none()
}

fn tab_gone(app: &mut App) {
    assert!(no_tab(app), "`y` left the tab open");
}

fn one_project(app: &App) -> bool {
    app.state.open_projects().count() == 1
}

#[test]
fn closing_a_tab_asks_about_a_program_that_may_still_run() {
    asks_first(prefixed('x'), tab_gone);
}

#[test]
fn ctrl_a_shift_k_asks_about_a_program_that_may_still_run() {
    asks_first(prefixed('K'), tab_gone);
}

/// `:pane-to-task` closes a tab whose terminal has closed.
#[test]
fn pane_to_task_asks_about_a_program_that_may_still_run() {
    asks_first(command("pane-to-task"), tab_gone);
}

#[test]
fn closing_a_project_asks_about_a_program_that_may_still_run() {
    asks_first(space_x, |app| assert!(one_project(app), "`y` kept it"));
}

#[test]
fn a_quit_asks_about_a_program_that_may_still_run() {
    asks_first(command("q"), |app| {
        assert!(app.state.should_quit, "`y` didn't quit");
        app.run_teardown();
    });
}

/// `Q`'s first press names it, as it counts what still runs. A plain spyc's
/// `^d` would end it, so the press doesn't offer that; in spyc's own jar `^d`
/// ends nothing, and it does.
#[test]
fn the_first_press_of_a_quit_names_a_program_that_may_still_run() {
    with_three(|t| {
        let app = &mut t.app;
        // Without a name `^d` is refused whatever runs.
        app.state.session_name = Some("ANISE".into());
        unseen_tab(app, &t.x_home);
        app.make_active(t.y);
        app.request_quit();
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            said.contains("'vite' may still run") && said.contains("press again to quit"),
            "{said}"
        );
        assert!(
            !said.contains("keeps all running"),
            "`^d` keeps no program outside a jar: {said}"
        );

        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            t.home.join("ANISE.sock"),
        ));
        app.state.quit_pending = None;
        app.request_quit();
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains("'vite' may still run")
                && said.contains("^d twice detaches and keeps all running"),
            "{said}"
        );
    });
}

/// With another tab's program running too, `:q` counts that one and names
/// this one. `spyc shutdown`, which finds tabs by their jars, is told of both, as
/// neither has one (#2785).
#[test]
fn a_quit_names_a_program_that_may_still_run_beside_one_that_does() {
    with_three(|t| {
        let app = &mut t.app;
        unseen_tab(app, &t.x_home);
        app.open_tab_outside_a_jar("sh", &t.x_home);
        let told = super::file_work::told_unfinished(app).to_string();
        for what in ["'vite' may still run, and this ends it", "the tab sh is"] {
            assert!(told.contains(what), "no {what:?}: {told}");
        }
        app.dispatch_command("q");
        let asked = question(app).unwrap_or_default();
        assert!(
            asked.contains("1 running process; 'vite' may still run, and this ends it"),
            "{asked}"
        );
    });
}

/// Of several, the first is named and the rest counted, in every project.
#[test]
fn a_quit_counts_the_programs_that_may_still_run() {
    with_three(|t| {
        let app = &mut t.app;
        unseen_tab(app, &t.x_home);
        app.make_active(t.y);
        unseen_tab(app, &t.y_home);
        app.dispatch_command("q");
        let asked = question(app).unwrap_or_default();
        assert!(
            asked.contains("'vite' and 1 more may still run, and this ends them"),
            "{asked}"
        );
    });
}

/// `handover`, asked of the session with such a tab: refused, saying which
/// tab and what to do, its program running on. `said` is what it answers.
fn refused(handover: impl Fn(&mut App) -> String) {
    with_three(|t| {
        let app = &mut t.app;
        app.state.session_name = Some("ANISE".into());
        let pid = unseen_tab(app, &t.x_home);
        let said = handover(app);
        assert!(
            said.contains("close the tab vite first, as it may still run and would end"),
            "{said}"
        );
        assert!(!app.runtime.handover_state.asked, "it went on: {said}");
        assert!(!app.state.should_quit, "spyc quits: {said}");
        assert_eq!(app.state.open_projects().count(), 2, "{said}");
        assert!(crate::sysinfo::pid_alive(pid), "its program was ended");
    });
}

fn release(app: &mut App) -> String {
    match app.release_session(crate::mcp_cmd::ReleaseAnswer::written()) {
        crate::mcp_cmd::McpResponse::Error { message } => message,
        released @ crate::mcp_cmd::McpResponse::Ok { .. } => format!("released: {released:?}"),
    }
}

/// `^d`, `:detach project` and another spyc's `:attach project`.
#[test]
fn a_detach_is_refused_for_a_program_that_may_still_run() {
    let flashed = |app: &App| app.flash_text().unwrap_or_default().to_owned();
    refused(|app| {
        app.detach();
        flashed(app)
    });
    refused(|app| {
        app.detach_project("xproj");
        flashed(app)
    });
    refused(release);
}

/// `:detach project` of one out of view is refused for that project's tab.
#[test]
fn a_detach_by_name_looks_at_the_project_named() {
    with_three(|t| {
        let app = &mut t.app;
        let pid = unseen_tab(app, &t.x_home);
        app.switch_project(t.y);
        app.detach_project("xproj");
        assert_eq!(
            app.flash_text(),
            Some("can't detach xproj: close the tab vite first, as it may still run and would end")
        );
        assert_eq!(app.state.open_projects().count(), 2, "it went");
        assert!(crate::sysinfo::pid_alive(pid), "its program was ended");
    });
}

/// A jar keeps its program through a handover, its terminal closed or not: a
/// jarred tab whose output has ended, its exit not yet read, holds up none.
#[test]
fn a_jarred_tab_with_its_exit_unread_holds_up_no_detach() {
    use super::jar_start::{built_jar, jar_app, live_tab, short_dir, tabs};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let host = &mut tabs(&mut app).active_mut().host;
        assert!(host.jarred() && host.exit_status.is_none(), "premise");
        host.closed = true;
        assert_eq!(app.unjarred(), None);
        assert_eq!(app.ends_in_place(), None);
        // So that the close below ends the program.
        tabs(&mut app).active_mut().host.closed = false;
        app.close_active_tab_now();
    });
}

/// A tab in a project out of view is said with its project's name, or, when
/// that is long, as another project's, so what to do still fits the line.
#[test]
fn a_refusal_names_the_project_of_a_tab_out_of_view() {
    with_three(|t| {
        let app = &mut t.app;
        app.state.session_name = Some("ANISE".into());
        unseen_tab(app, &t.x_home);
        app.switch_project(t.y);
        let mut says = |whose: &str| {
            app.detach();
            assert_eq!(
                app.flash_text(),
                Some(
                    format!(
                        "can't detach: close {whose} tab vite first, as it may still run \
                         and would end with spyc"
                    )
                    .as_str()
                )
            );
            let long = std::path::PathBuf::from("/").join("x".repeat(31));
            let mut open = app.state.open_projects_mut();
            open.find(|p| p.id == t.x).expect("xproj").home = Some(long);
        };
        says("xproj's");
        says("another project's");
    });
}

#[test]
fn a_detach_with_a_program_seen_to_end_is_not_refused() {
    let named = |app: &mut App| app.state.session_name = Some("ANISE".into());
    asks_nothing_once_ended(
        |app| {
            named(app);
            app.detach();
        },
        |app| app.runtime.handover_state.asked,
    );
    asks_nothing_once_ended(
        |app| {
            named(app);
            release(app);
        },
        |app| app.state.should_quit,
    );
}

#[test]
fn a_tab_whose_program_was_seen_to_end_closes_with_no_question() {
    asks_nothing_once_ended(prefixed('x'), no_tab);
    asks_nothing_once_ended(command("pane-to-task"), no_tab);
}

#[test]
fn a_project_whose_program_was_seen_to_end_closes_with_no_question() {
    asks_nothing_once_ended(space_x, one_project);
}

#[test]
fn a_quit_with_a_program_seen_to_end_asks_nothing() {
    asks_nothing_once_ended(command("q"), |app| app.state.should_quit);
}
