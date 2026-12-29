//! Guard: a test's tabs and captures run in a jar.
//!
//! Tabs outside a jar are going (#1612), and a test of one shows nothing of
//! what a user's tab does. So a start outside a jar asks [`check`], which
//! fails the test it is on unless [`LIST`] names it. `App::test_app_in_jars`
//! opens a test's tabs in stand-in jars.
//!
//! A test is known by its thread's name. With `--test-threads=1` it runs on the
//! main thread, which names no test, so there nothing is refused.

use super::*;

/// The tests that still start a program outside a jar, one a line, under a
/// `#` heading for each reason. It may only shrink: move a test onto a stand-in
/// jar and take its line out, never add one.
const LIST: &str = "
# About a program outside a jar, or one left running beside it: they go with it.
app::harness_tests::command_settings::a_capture_that_holds_up_a_handover_is_named_by_its_program
app::harness_tests::no_threads::what_a_key_starts_fails_and_says_so
app::harness_tests::sessions_elsewhere::left_for_later::a_part_restore_without_jars_takes_its_tabs_out_of_the_record_too
";

/// How many tests [`LIST`] names. Lower it with the list, never raise it.
const STILL_OUTSIDE: usize = 3;

/// The tests [`LIST`] names, in its order.
fn listed() -> impl Iterator<Item = &'static str> {
    LIST.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// `pane` is a tab's, just started: [`check`], if its program runs outside a
/// jar. One still starting has none yet, and one that ended or was refused has
/// none to run.
pub(in crate::app) fn check_tab(pane: &crate::pane::Pane) {
    if pane.process_id().is_some() && pane.jar_socket().is_none() {
        check();
    }
}

/// This thread starts a program outside a jar: fail the test it is on, unless
/// it is listed. A thread that names no test fails, but for the main one, which
/// says it checks nothing, past the test's captured output.
pub(in crate::app) fn check() {
    use std::io::Write as _;
    static SAID: std::sync::Once = std::sync::Once::new();
    let thread = std::thread::current();
    let test = thread.name().unwrap_or("(unnamed)");
    if test == "main" {
        SAID.call_once(|| {
            let _ = writeln!(
                std::io::stderr(),
                "jarless_guard: the main thread names no test, so no start outside a jar is refused"
            );
        });
        return;
    }
    assert!(
        test.contains("::"),
        "the thread {test} names no test and starts a program outside a jar: start it on the \
         test's own"
    );
    assert!(
        listed().any(|name| name == test),
        "{test} starts a program outside a jar, which is going (#1612): make its app with \
         `App::test_app_in_jars` and open its tabs with `open_landed_tab_in`"
    );
}

/// Starts something, with a folder for stand-in jars.
type Start = fn(&mut App, &crate::pane::jar::test_dir::TestDir);

/// `start` with an app in `dir` whose tabs would run outside a jar, on a thread
/// named as the test `name`'s: what its panic said, if it did.
fn refused(name: &str, start: Start) -> Option<String> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let tmp = crate::pane::jar::test_dir::TestDir::new("jg");
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            crate::state::with_state_root(&dir, || {
                let mut app = App::test_app(dir.clone());
                app.state.active_project_mut().config.pane.jars = false;
                start(&mut app, &tmp);
            });
        })
        .unwrap()
        .join()
        .err()
        .map(|said| *said.downcast::<String>().expect("a formatted panic"))
}

/// Every road to a program outside a jar, each taken by an unlisted test:
/// refused, naming the test and what to do instead.
#[test]
fn an_unlisted_test_starts_nothing_outside_a_jar() {
    const NAME: &str = "app::a_module::a_test_nobody_listed";
    let roads: [(&str, Start); 3] = [
        ("a tab", |app, _| {
            app.open_pane_tab("cat");
        }),
        ("a restart", |app, tmp| {
            app.take_stand_in_jars(tmp);
            assert!(app.open_landed_tab("cat"));
            app.state.active_project_mut().config.pane.jars = false;
            app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
                .unwrap();
            app.handle_key(key('R')).unwrap();
            app.handle_key(key('y')).unwrap();
        }),
        ("a capture", |app, _| {
            app.start_capture("true", "true", "true");
        }),
    ];
    for (road, start) in roads {
        let said = refused(NAME, start).unwrap_or_else(|| panic!("{road} was let start"));
        assert!(
            said.contains(NAME) && said.contains("test_app_in_jars"),
            "{road}: {said}"
        );
    }
}

/// A thread a test spawned has no test's name for the list to hold, so what it
/// starts outside a jar is refused too.
#[test]
fn a_thread_that_names_no_test_starts_nothing_outside_a_jar() {
    let said = refused("a-thread-of-a-tests", |app, _| {
        app.open_pane_tab("cat");
    });
    let said = said.expect("a tab was let start");
    assert!(said.contains("names no test"), "{said}");
}

/// A tab whose start its jar refused runs nothing, so a test that opened it is
/// told it didn't open, as outside a jar.
#[test]
fn a_tab_whose_start_was_refused_is_not_said_to_have_opened() {
    let tmp = crate::pane::jar::test_dir::TestDir::new("jg");
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        assert!(app.open_landed_tab_in("cat", tmp.path()), "premise");
        assert!(!app.open_landed_tab_in("cat", &tmp.path().join("gone")));
    });
}

/// The list names each test once, and only tests there are: a line left behind
/// by a rename would free its name for another. That a listed test still starts
/// something outside a jar isn't checked here.
#[test]
fn the_list_of_tests_outside_a_jar_only_shrinks() {
    let names: Vec<_> = listed().collect();
    assert_eq!(
        names.len(),
        STILL_OUTSIDE,
        "lower STILL_OUTSIDE with the list; never raise it"
    );
    let distinct: std::collections::BTreeSet<_> = names.iter().collect();
    assert_eq!(distinct.len(), names.len(), "each test is listed once");
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in names {
        let (module, test) = name.rsplit_once("::").expect("a test's full name");
        // The nearest file up the path: a module may be written inside one.
        let mut parts: Vec<_> = module.split("::").collect();
        let text = loop {
            let at = src.join(parts.join("/"));
            let files = [at.with_extension("rs"), at.join("mod.rs")];
            if let Some(file) = files.iter().find(|f| f.is_file()) {
                break std::fs::read_to_string(file).unwrap();
            }
            assert!(parts.pop().is_some(), "no file holds {name}");
        };
        assert!(
            text.contains(&format!("fn {test}(")),
            "{name} is listed and isn't there: a test renamed takes its line along, one gone \
             takes it out"
        );
    }
}
