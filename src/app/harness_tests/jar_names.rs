//! Every jar here is named for the tab its program was told of: a jar that is
//! slow, or hasn't been told its tab, is known for that program's by its name
//! alone (`mcp::pane_spyc`), and a report beside one that isn't goes nowhere.

use std::path::Path;

use super::jar_start::{built_jar, end, eventually, jar_app, land, short_dir, tabs, type_into};
use super::*;
use crate::pane::jar::place::short_name;
use crate::pane::tabs::StartEnv;

/// The tab and the jar the active tab's shell was told of, once it has said
/// them in `dir/told`: the jar is named for that tab. The tab.
fn named_for_its_tab(app: &mut App, dir: &Path, road: &str) -> String {
    if tabs(app).active().starting() {
        land(app);
    }
    let told = dir.join("told");
    let _ = std::fs::remove_file(&told);
    let asks = format!(
        "echo \"$SPYC_PANE_ID $SPYC_JAR_SOCKET .\" > '{}'\r",
        told.display()
    );
    type_into(app, asks.as_bytes());
    let mut said = String::new();
    eventually(&format!("{road}: the shell to say its tab"), || {
        app.drain_pane_output();
        said = std::fs::read_to_string(&told).unwrap_or_default();
        said.ends_with(".\n")
    });
    let mut words = said.split_whitespace();
    let (tab, jar) = (words.next().unwrap(), words.next().unwrap());
    let name = Path::new(jar).file_stem().and_then(|name| name.to_str());
    assert_eq!(name, Some(&*short_name(tab)), "{road}: {said}");
    tab.to_string()
}

#[test]
fn every_local_jar_is_named_for_the_tab_its_program_was_told_of() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let dir = dir.path();
        let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("sh", dir));
        let first = named_for_its_tab(&mut app, dir, "a new tab");

        app.demote_pane_to_task();
        app.promote_task_to_pane(None);
        let again = named_for_its_tab(&mut app, dir, "a task and back");
        assert_eq!(again, first, "the program is told once");

        app.restart_active_tab_now();
        let restarted = named_for_its_tab(&mut app, dir, "^a R");
        assert_ne!(restarted, first, "premise: a restart is another start");

        app.fork_active_tab();
        let forked = named_for_its_tab(&mut app, dir, "^a F");
        assert_ne!(forked, restarted, "premise: a fork is a tab of its own");

        // As `spyc -r` and `:attach tab` open a tab whose id a live one has.
        let gone = dir.join("spyc/jars/0123456789abcdef.sock");
        let saved = crate::state::sessions::SavedTab {
            program_state: crate::state::sessions::SavedProgramState::Ended,
            ..crate::state::sessions::elsewhere::tab("sh", dir, &forked, &gone)
        };
        assert!(app.open_restored_pane_tab("sh", dir, None, &saved, StartEnv::Project));
        let renamed = named_for_its_tab(&mut app, dir, "a restore under a new id");
        assert_ne!(renamed, forked, "premise: the id was taken");

        while app.runtime.project().pane_tabs.is_some() {
            end(&mut app);
            app.close_active_tab_now();
        }
        app.see_closes_out("test");
    });
}
