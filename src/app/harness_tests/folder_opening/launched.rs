//! A start in a folder whose disk doesn't answer (#2675). `App::start_app` is
//! the start but for what is the process's own. The watch holds each look for
//! the folder, so one made on the loop's thread panics.

use super::*;
use crate::app::{Mode, Prompt, PromptKind};
use crate::config::ColorMode;
use crate::ui::color_depth::Hints;

fn start_in(on: &mut Loop, dir: &Path) {
    let colour = Hints::default();
    let config = dir.parent().unwrap().join("no-config");
    on.app = crate::config::with_home_root(&config, || {
        crate::state::with_config_root(&config, || {
            App::start_app(
                (dir.to_path_buf(), None),
                false,
                false,
                ColorMode::default(),
                &colour,
            )
        })
    });
    on.app.open_at_launch();
}

fn frame(on: &mut Loop) -> String {
    let backend = ratatui::backend::TestBackend::new(100, 32);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| on.app.render(f)).unwrap();
    let cells = &terminal.backend().buffer().content;
    cells.iter().map(ratatui::buffer::Cell::symbol).collect()
}

fn asks_for_tabs(on: &Loop) -> bool {
    matches!(
        &on.app.state.mode,
        Mode::Prompting(Prompt {
            kind: PromptKind::ProjectTabsConsent { .. },
            ..
        })
    )
}

/// The screen is drawn with the folder it waits for named, and `Esc` gives the
/// folder up. Once the disk answers, the project's own config is in force, and
/// its startup tabs are asked about once.
#[test]
fn a_start_on_a_dead_disk_draws_and_takes_its_config_once_it_answers() {
    with_loop(|on| {
        let dead = on.sub.clone();
        let rc = "[[pane.tab]]\ncommand = \"cat\"\n";
        std::fs::write(dead.join(".spycrc.toml"), rc).unwrap();
        let slow = ReadWatch::holding_looks(&dead);
        start_in(on, &dead);
        // The notice comes 50 ms after the ask, as for any folder.
        let opening = on.app.state.cur().opening.as_ref();
        let asked = opening.expect("premise: it opens the folder").asked;
        (on.app).settle_folder_notice(asked + Duration::from_millis(50), &mut on.ctx);
        let shown = frame(on);
        assert!(shown.contains("opening"), "it says nothing: {shown}");
        assert!(shown.contains("here/sub"), "it doesn't say what: {shown}");
        on.press(KeyCode::Esc);
        assert!(on.app.state.cur().opening.is_none(), "it is given up");
        assert!(!asks_for_tabs(on), "asked before the config was read");

        slow.let_go();
        crate::patience::until("the config", Duration::from_millis(5), || {
            on.pass();
            asks_for_tabs(on)
        });
        let config = &on.app.state.active_project().config;
        assert!(config.sources.contains(&dead.join(".spycrc.toml")));
        on.keys("n");
        on.pass();
        assert!(!asks_for_tabs(on), "asked again");
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// A disk that answers: the start has its config from the first frame.
#[test]
fn a_start_on_a_healthy_disk_has_its_config_at_once() {
    with_loop(|on| {
        let dir = on.sub.clone();
        let rc = "[[pane.tab]]\ncommand = \"cat\"\n";
        std::fs::write(dir.join(".spycrc.toml"), rc).unwrap();
        start_in(on, &dir);
        assert!(asks_for_tabs(on));
        on.keys("n");
        on.pass();
        assert!(!asks_for_tabs(on), "asked again");
    });
}

/// Pass until `done`, the disk having answered.
fn until(on: &mut Loop, what: &str, done: impl Fn(&Loop) -> bool) {
    crate::patience::until(what, Duration::from_millis(5), || {
        on.pass();
        on.app.settle_project_configs();
        done(on)
    });
}

/// `Esc` gives up the folder of a start in a repository. Once its disk answers
/// the list fills, in that repository: its branch and marks, and the harpoon
/// list of its root.
#[test]
fn a_start_given_up_is_in_its_repository_once_the_disk_answers() {
    with_loop(|on| {
        let (root, dead) = (on.here.clone(), on.sub.clone());
        std::fs::create_dir(root.join(".git")).unwrap();
        let slow = ReadWatch::holding_looks(&dead);
        start_in(on, &dead);
        on.press(KeyCode::Esc);
        assert!(on.app.state.cur().unread, "premise: it is given up");
        slow.let_go();
        until(on, "the list", |on| !on.app.state.cur().unread);
        let col = on.app.state.cur();
        assert_eq!(col.git_cache.current_repo_root, Some(root.clone()));
        assert_eq!(col.harpoon.as_ref().map(|h| &h.project), Some(&root));
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// A start whose folder doesn't answer, its project given another home and the
/// config reloaded meanwhile: neither reads the dead folder's config on the
/// loop, and it comes in once the disk answers.
#[test]
fn a_new_home_or_a_reload_reads_no_config_of_a_dead_start() {
    with_loop(|on| {
        let (dead, other) = (on.sub.clone(), on.other());
        let rc = dead.join(".spycrc.toml");
        std::fs::write(&rc, "[pager]\ntab_width = 3\n").unwrap();
        let has_it = |on: &Loop| {
            let sources = &on.app.state.active_project().config.sources;
            sources.contains(&rc)
        };
        let slow = ReadWatch::holding_looks(&dead);
        start_in(on, &dead);
        on.app.state.set_project_home(other);
        on.app.settle_project_configs();
        assert!(!has_it(on), "a new home read it on the loop");
        on.app.reload_config();
        assert!(!has_it(on), "a reload read it on the loop");
        slow.let_go();
        until(on, "its config", has_it);
    });
}

/// The project of a start whose folder doesn't answer is closed: what the disk
/// says later opens and asks nothing in the project that is left.
#[test]
fn a_start_closed_before_its_disk_answers_opens_no_tabs_elsewhere() {
    with_loop(|on| {
        let (dead, other) = (on.sub.clone(), on.other());
        std::fs::write(
            dead.join(".spycrc.toml"),
            "[[pane.tab]]\ncommand = \"cat\"\n",
        )
        .unwrap();
        let slow = ReadWatch::holding_looks(&dead);
        start_in(on, &dead);
        let start = on.app.state.active;
        let left = on.app.add_test_project(&other);
        on.app.switch_project(left);
        on.app.remove_test_project(start);
        slow.let_go();
        crate::patience::until("the answer", Duration::from_millis(5), || {
            on.pass();
            slow.reads() > 0 && !crate::fs::read_watch::holds(1)
        });
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(5));
            on.pass();
        }
        assert!(!asks_for_tabs(on));
        assert!(on.app.runtime.project().pane_tabs.is_none());
        let sources = &on.app.state.active_project().config.sources;
        assert!(!sources.contains(&dead.join(".spycrc.toml")));
    });
}
