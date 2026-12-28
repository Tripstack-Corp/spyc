//! #2728: the agent strip's mode where a config file of the user's own has a
//! mistake in it, and in a project closed and opened again. What a broken file
//! says is no edit: what `:agent hud` said holds over it.

use std::path::Path;

use super::project_config::{project_file, with_config};
use super::projects_open::{Three, leader, open, with_three};
use super::*;
use crate::app::FlashKind;
use crate::config::AgentHudMode;

const OFF: Option<AgentHudMode> = Some(AgentHudMode::Off);
const COMPACT: Option<AgentHudMode> = Some(AgentHudMode::Compact);
const FULL: Option<AgentHudMode> = Some(AgentHudMode::Full);

/// The mode asked for in each open project, in switcher order.
pub(super) fn modes(app: &App) -> Vec<Option<AgentHudMode>> {
    let projects = app.state.open_projects();
    projects
        .map(|p| p.pane.agent_hud.mode(p.config.pane.agent_hud))
        .collect()
}

/// `~/.spycrc.toml` written and read, as a live reload reads it.
fn home_says(t: &mut Three, text: &str) {
    std::fs::write(t.home.join(".spycrc.toml"), text).unwrap();
    t.app.reload_config();
}

pub(super) fn hud(mode: &str) -> String {
    format!("[pane]\nagent_hud = \"{mode}\"\n")
}

/// The problem the reload flashed.
fn problem(app: &mut App) -> String {
    let flash = app.state.flash.take().expect("a flash");
    assert!(matches!(flash.kind, FlashKind::Error), "{}", flash.text);
    flash.text
}

/// A project's own file that stops being TOML keeps the config it gave, its
/// name and its mode among it, and says what is wrong; so does one that is
/// TOML again with a mode there is none of. The next whole one counts.
#[test]
fn a_projects_own_broken_file_keeps_the_config_it_gave() {
    with_three(|t| {
        with_config(t, |t, config| {
            let home = t.x_home.clone();
            let own = |body: &str| project_file(config, "work", &home, body);
            let kept = |app: &App, when: &str| {
                assert_eq!(modes(app)[0], OFF, "{when}");
                let project = app.state.active_project();
                assert_eq!(project.config.pager.tab_width, 3, "{when}");
                assert_eq!(project.label(), "work", "{when}");
            };
            own(&format!("{}[pager]\ntab_width = 3\n", hud("off")));
            t.app.reload_config();
            kept(&t.app, "premise");
            for (body, when) in [
                ("[pane\nagent_hud = \"off\"\n", "not TOML"),
                ("[pane]\nagent_hud = \"of\"\n", "no mode there is"),
            ] {
                own(body);
                t.app.reload_config();
                kept(&t.app, when);
                let said = problem(&mut t.app);
                assert!(said.contains("projects/work.toml"), "{when}: {said}");
            }
            own(&hud("compact"));
            t.app.reload_config();
            assert_eq!(modes(&t.app)[0], COMPACT, "whole again");
        });
    });
}

/// The controls: a project's file that has gone counts at once, and so does
/// another whole one that names the project while the first is broken.
#[test]
fn a_projects_own_file_that_goes_or_gives_way_counts() {
    with_three(|t| {
        with_config(t, |t, config| {
            let path = project_file(config, "work", &t.x_home, &hud("off"));
            t.app.reload_config();
            assert_eq!(modes(&t.app)[0], OFF, "premise");
            std::fs::write(&path, "[pane\n").unwrap();
            let other = project_file(config, "play", &t.x_home, &hud("compact"));
            t.app.reload_config();
            assert_eq!(modes(&t.app)[0], COMPACT);
            assert_eq!(t.app.state.active_project().label(), "play");
            std::fs::remove_file(other).unwrap();
            std::fs::remove_file(path).unwrap();
            t.app.reload_config();
            assert_eq!(modes(&t.app)[0], None);
        });
    });
}

/// A project opened while the home file is broken takes what `:agent hud` said,
/// and keeps it once the file is whole again, as the others do. An edit of the
/// mode is still the newer word, for all of them.
#[test]
fn a_project_opened_beside_a_broken_home_file_keeps_what_was_said() {
    for broken in ["[pane\n", "[pane]\nagent_hud = \"compcat\"\n"] {
        with_three(|t| {
            home_says(t, &hud("compact"));
            t.app.dispatch_command("agent hud off");
            home_says(t, broken);
            let z = t.z_home.clone();
            open(&mut t.app, &z);
            assert_eq!(modes(&t.app), [OFF; 3], "premise: {broken}");
            home_says(t, &hud("compact"));
            assert_eq!(modes(&t.app), [OFF; 3], "whole again, nothing edited");
            home_says(t, &hud("full"));
            assert_eq!(modes(&t.app), [FULL; 3], "edited");
        });
    }
}

/// With nothing said, it goes by the mode the home file had when it was last
/// whole, as the projects beside it do.
#[test]
fn a_project_opened_beside_a_broken_home_file_goes_by_its_last_mode() {
    with_three(|t| {
        home_says(t, &hud("off"));
        home_says(t, "[pane\n");
        let z = t.z_home.clone();
        open(&mut t.app, &z);
        assert_eq!(modes(&t.app), [OFF; 3]);
    });
}

/// spyc started on a broken home file: `:agent hud` holds once it is whole,
/// since what it says then was never seen to change.
#[test]
fn what_was_said_holds_once_a_file_broken_at_launch_is_whole() {
    with_three(|t| {
        std::fs::write(t.home.join(".spycrc.toml"), "[pane\n").unwrap();
        let launched = |at: &Path| crate::app::bootstrap::launch_config(at).0;
        let configs = [launched(&t.x_home), launched(&t.y_home)];
        for (project, config) in t.app.state.projects.iter_mut().zip(configs) {
            project.config = config;
        }
        t.app.dispatch_command("agent hud off");
        home_says(t, &hud("compact"));
        assert_eq!(modes(&t.app), [OFF; 2]);
        home_says(t, &hud("full"));
        assert_eq!(modes(&t.app), [FULL; 2], "edited since");
    });
}

/// `:agent hud` said while a file is broken is newer than any edit of the mode
/// from before it: mending the file brings none back, whichever file it is. An
/// edit after that counts.
#[test]
fn what_was_said_over_a_broken_file_holds_once_it_is_mended() {
    with_three(|t| {
        home_says(t, &hud("compact"));
        home_says(t, "[pane]\nagent_hud = \"of\"\n");
        assert_eq!(modes(&t.app), [COMPACT; 2], "premise");
        t.app.dispatch_command("agent hud full");
        home_says(t, &hud("off"));
        assert_eq!(modes(&t.app), [FULL; 2], "the home file mended");
        home_says(t, &hud("compact"));
        assert_eq!(modes(&t.app), [COMPACT; 2], "edited since");
    });
    with_three(|t| {
        with_config(t, |t, config| {
            let path = project_file(config, "why", &t.y_home, "");
            home_says(t, &hud("compact"));
            std::fs::write(&path, "[pane\n").unwrap();
            home_says(t, &hud("off"));
            assert_eq!(modes(&t.app), [OFF, COMPACT], "premise");
            t.app.dispatch_command("agent hud full");
            project_file(config, "why", &t.y_home, "");
            t.app.reload_config();
            assert_eq!(modes(&t.app), [FULL; 2], "the project's own mended");
            assert_eq!(t.app.state.agent_hud_said, FULL, "for the next to open");
        });
    });
}

/// `y` closed, `meanwhile` done, and `y` opened again from `Space j`: the
/// modes then.
fn reopened_after(t: &mut Three, meanwhile: impl FnOnce(&mut Three)) -> Vec<Option<AgentHudMode>> {
    leader(&mut t.app, '2');
    leader(&mut t.app, 'x');
    assert_eq!(t.app.state.open_projects().count(), 1, "premise: closed");
    meanwhile(t);
    leader(&mut t.app, 'j');
    t.app.land_closed_rows(|app| {
        let pager = app.view.project().pager.as_ref();
        pager.is_some_and(|v| {
            v.lines
                .iter()
                .any(|line| line.to_string().contains("closed"))
        })
    });
    t.app.handle_key(key('2')).unwrap();
    t.app.land_open_folders();
    let modes = modes(&t.app);
    assert_eq!(modes.len(), 2, "premise: {:?}", t.app.flash_text());
    modes
}

/// A project closed after `:agent hud off` and opened again after the home file
/// was edited goes by the file, as the ones that stayed open do.
#[test]
fn a_reopened_project_goes_by_the_file_edited_since() {
    with_three(|t| {
        home_says(t, &hud("compact"));
        t.app.dispatch_command("agent hud off");
        let edited = |t: &mut Three| home_says(t, &hud("full"));
        assert_eq!(reopened_after(t, edited), [FULL; 2]);
    });
}

/// The controls: with no edit of the mode it keeps what was said, and so does
/// one whose own file names a mode, which the home file's edit isn't about.
#[test]
fn a_reopened_project_keeps_what_was_said_with_no_edit_of_its_file() {
    with_three(|t| {
        home_says(t, &hud("compact"));
        t.app.dispatch_command("agent hud off");
        let same = |t: &mut Three| home_says(t, &hud("compact"));
        assert_eq!(reopened_after(t, same), [OFF; 2]);
    });
    with_three(|t| {
        with_config(t, |t, config| {
            project_file(config, "why", &t.y_home, &hud("compact"));
            home_says(t, &hud("compact"));
            t.app.dispatch_command("agent hud off");
            let edited = |t: &mut Three| home_says(t, &hud("full"));
            assert_eq!(reopened_after(t, edited), [FULL, OFF]);
        });
    });
}

/// Its own file, broken as the home file is edited, can't say whether it names
/// a mode: what was said is kept, as an open project keeps it.
#[test]
fn a_closed_project_keeps_what_was_said_while_its_file_is_broken() {
    with_three(|t| {
        with_config(t, |t, config| {
            let path = project_file(config, "why", &t.y_home, &hud("compact"));
            home_says(t, &hud("compact"));
            t.app.dispatch_command("agent hud off");
            let edited = |t: &mut Three| {
                std::fs::write(&path, "[pane\n").unwrap();
                home_says(t, &hud("full"));
                project_file(config, "why", &t.y_home, &hud("compact"));
            };
            assert_eq!(reopened_after(t, edited), [FULL, OFF]);
        });
    });
}

/// `off` is said over x's own broken file, then the home file is edited: the
/// edit is the newer word for x as for y, though x takes it only once its own
/// file is mended. One x's own file names a mode against isn't about x.
#[test]
fn an_edit_after_what_was_said_over_a_broken_file_counts_there_too() {
    for (own, then) in [(String::new(), FULL), (hud("compact"), OFF)] {
        with_three(|t| {
            with_config(t, |t, config| {
                let x = t.x_home.clone();
                project_file(config, "ex", &x, &own);
                home_says(t, &hud("compact"));
                project_file(config, "ex", &x, "[pane\n");
                t.app.reload_config();
                t.app.dispatch_command("agent hud off");
                home_says(t, &hud("full"));
                assert_eq!(modes(&t.app), [OFF, FULL], "x can't say yet");
                project_file(config, "ex", &x, &own);
                t.app.reload_config();
                assert_eq!(modes(&t.app), [then, FULL], "{own:?}");
            });
        });
    }
}

/// The same of a project that had no file of its own until a broken one: the home file's
/// edit waits, the reload says which file is broken, and the mended one's own mode, if it
/// names one, is the newer word.
#[test]
fn an_edit_waits_for_a_file_of_its_own_that_was_broken_from_the_first() {
    for (own, then) in [(String::new(), COMPACT), (hud("off"), OFF)] {
        with_three(|t| {
            with_config(t, |t, config| {
                let y = t.y_home.clone();
                home_says(t, "[pane]\n");
                t.app.dispatch_command("agent hud full");
                project_file(config, "why", &y, "[pane\n");
                t.app.state.flash = None;
                home_says(t, &hud("compact"));
                assert_eq!(modes(&t.app), [COMPACT, FULL], "y can't say yet");
                let said = problem(&mut t.app);
                assert!(said.contains("projects/why.toml"), "{said}");
                project_file(config, "why", &y, &own);
                t.app.reload_config();
                assert_eq!(modes(&t.app), [COMPACT, then], "{own:?}");
            });
        });
    }
}

/// Said again after that edit, it is the newest word once more. So it is in a
/// project that is the only one open, and for the next one to open.
#[test]
fn what_is_said_after_the_edit_holds_once_the_file_is_mended() {
    with_three(|t| {
        with_config(t, |t, config| {
            leader(&mut t.app, '2');
            leader(&mut t.app, 'x');
            assert_eq!(t.app.state.open_projects().count(), 1, "premise: closed");
            let x = t.x_home.clone();
            project_file(config, "ex", &x, "");
            home_says(t, &hud("compact"));
            project_file(config, "ex", &x, "[pane\n");
            t.app.dispatch_command("agent hud off");
            home_says(t, &hud("full"));
            assert_eq!(t.app.state.agent_hud_said, None, "for the next to open");
            t.app.dispatch_command("agent hud off");
            project_file(config, "ex", &x, "");
            t.app.reload_config();
            assert_eq!(modes(&t.app), [OFF]);
        });
    });
}

/// `:agent hud` said once a project was opened beside a broken home file holds
/// in it as in the others, whatever mode the mended file names.
#[test]
fn what_is_said_after_opening_beside_a_broken_home_file_holds() {
    with_three(|t| {
        home_says(t, &hud("compact"));
        home_says(t, "[pane\n");
        let z = t.z_home.clone();
        open(&mut t.app, &z);
        t.app.dispatch_command("agent hud full");
        home_says(t, &hud("off"));
        assert_eq!(modes(&t.app), [FULL; 3], "mended");
        home_says(t, &hud("compact"));
        assert_eq!(modes(&t.app), [COMPACT; 3], "edited since");
    });
}

/// The same of a spyc started on a project's own broken file: what is said
/// holds over the mode that file turns out to name, and an edit of the home
/// file after it is newer.
#[test]
fn what_was_said_over_a_file_of_its_own_broken_at_launch() {
    for (edit, own, then) in [
        (None, hud("full"), OFF),
        (Some("full"), String::new(), FULL),
    ] {
        with_three(|t| {
            with_config(t, |t, config| {
                let x = t.x_home.clone();
                std::fs::write(t.home.join(".spycrc.toml"), hud("compact")).unwrap();
                project_file(config, "ex", &x, "[pane]\nagent_hud = 3\n");
                t.app.state.projects[0].config = crate::app::bootstrap::launch_config(&x).0;
                assert_eq!(modes(&t.app)[0], COMPACT, "premise");
                t.app.dispatch_command("agent hud off");
                if let Some(mode) = edit {
                    home_says(t, &hud(mode));
                }
                project_file(config, "ex", &x, &own);
                t.app.reload_config();
                assert_eq!(modes(&t.app)[0], then, "{edit:?}");
            });
        });
    }
}

/// spyc started in a project whose own file isn't TOML has its defaults and says so. That
/// file is the one that `:project config` opens.
#[test]
fn a_launch_on_a_projects_own_file_that_isnt_toml_says_so() {
    with_three(|t| {
        with_config(t, |t, config| {
            let x = t.x_home.clone();
            std::fs::write(x.join(".spycrc.toml"), "[delete]\nconfirm = false\n").unwrap();
            project_file(config, "work", &x, "[delete]\nconfirm = True\n");
            let (cfg, said) = crate::app::bootstrap::launch_config(&x);
            let said = said.expect("a note");
            let starts = "config error: projects/work.toml: ";
            assert!(said.starts_with(starts), "{said}");
            assert!(cfg.delete.confirm);
            assert!(cfg.sources.is_empty(), "{:?}", cfg.sources);
            crate::shell::with_editor("cat", || {
                t.app.edit_project_config(&x, "xproj", None);
            });
            assert!(t.app.runtime.project().top_overlay.is_some(), "no editor");
            let files = std::fs::read_dir(config.join("projects")).unwrap().count();
            assert_eq!(files, 1, "another file was made");
        });
    });
}

/// spyc runs in a project whose repo turns the question before a delete off, and the user
/// makes a file of their own for it to turn it on again, with a mistake. The repo's no
/// longer counts, as it wouldn't at a launch.
#[test]
fn a_file_of_its_own_made_broken_as_spyc_runs_ends_what_the_repo_turned_off() {
    with_three(|t| {
        with_config(t, |t, config| {
            let x = t.x_home.clone();
            std::fs::write(x.join(".spycrc.toml"), "[delete]\nconfirm = false\n").unwrap();
            t.app.reload_config();
            let asks = |app: &App| app.state.active_project().config.delete.confirm;
            assert!(!asks(&t.app), "premise");
            project_file(config, "work", &x, "[delete]\nconfirm = True\n");
            t.app.reload_config();
            let said = problem(&mut t.app);
            assert!(asks(&t.app), "the repo's holds; said: {said}");
        });
    });
}

const NO_QUESTION: &str = "[delete]\nconfirm = false\n";
const NOT_TOML: &str = "[delete]\nconfirm = True\n";

/// Whether a delete asks first in each open project, in switcher order.
fn asks(app: &App) -> Vec<bool> {
    let projects = app.state.open_projects();
    projects.map(|p| p.config.delete.confirm).collect()
}

/// Whether a delete asks first in `x` before and after the user's `~/.spycrc.toml`, the
/// repo's file and the user's own for it change, each from its first text to its second.
fn asks_as_files_change(home: [&str; 2], repo: [&str; 2], own: [Option<&str>; 2]) -> [bool; 2] {
    let mut said = [false; 2];
    with_three(|t| {
        with_config(t, |t, config| {
            for nth in 0..2 {
                let x = t.x_home.clone();
                std::fs::write(x.join(".spycrc.toml"), repo[nth]).unwrap();
                if let Some(own) = own[nth] {
                    project_file(config, "work", &x, own);
                }
                home_says(t, home[nth]);
                said[nth] = asks(&t.app)[0];
            }
        });
    });
    said
}

/// What a repo turned off is on again once a file of the user's own can't be loaded, and so
/// is what the user turned off once the file that did it can't.
#[test]
fn a_file_of_the_users_that_breaks_turns_the_question_on_again() {
    let (no, bad) = (NO_QUESTION, NOT_TOML);
    let no_mode = "[pane]\nagent_hud = \"of\"\n[delete]\nconfirm = true\n";
    let cases = [
        ("the home file", ["", bad], [no, no], [None, None]),
        ("and the repo's gone", ["", bad], [no, ""], [None, None]),
        ("its own", ["", ""], ["", ""], [Some(no), Some(bad)]),
        (
            "no mode there is",
            ["", ""],
            [no, no],
            [None, Some(no_mode)],
        ),
        ("both", [no, bad], ["", ""], [None, Some(bad)]),
        ("the repo's off too", [no, bad], [no, no], [None, None]),
        ("a mode", ["", ""], ["", ""], [Some(no), Some(no_mode)]),
    ];
    let mut wrong = Vec::new();
    for (why, home, repo, own) in cases {
        let said = asks_as_files_change(home, repo, own);
        if said != [false, true] {
            wrong.push((why, said));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The controls: one who turned it off in a file that still reads isn't asked, nor is one
/// whose home file alone is broken where no repo turned it off.
#[test]
fn what_the_user_turned_off_stays_off_beside_a_broken_file() {
    let (no, bad) = (NO_QUESTION, NOT_TOML);
    let cases = [
        ("the home file", [no, no], ["", ""], [None, Some(bad)]),
        ("and the repo's", [no, no], [no, no], [None, Some(bad)]),
        ("its own", ["", bad], ["", ""], [Some(no), Some(no)]),
        ("its own and the repo's", ["", bad], [no, no], [Some(no); 2]),
        ("the broken one", [no, bad], ["", ""], [None, None]),
    ];
    for (why, home, repo, own) in cases {
        assert_eq!(asks_as_files_change(home, repo, own), [false; 2], "{why}");
    }
}

/// The file that turned it off names another project as it breaks. The settings it gave are
/// kept, but not that one.
#[test]
fn a_file_that_breaks_and_names_another_project_turns_nothing_off() {
    with_three(|t| {
        with_config(t, |t, config| {
            project_file(config, "work", &t.x_home, NO_QUESTION);
            t.app.reload_config();
            assert_eq!(asks(&t.app), [false, true], "premise");
            project_file(config, "work", &t.z_home, NOT_TOML);
            t.app.reload_config();
            assert_eq!(asks(&t.app), [true, true]);
            assert_eq!(t.app.state.active_project().label(), "work");
        });
    });
}

/// Out of view too. The line says so in 80 columns, and the mended file counts.
#[test]
fn a_project_out_of_view_asks_again_until_its_file_is_mended() {
    with_three(|t| {
        with_config(t, |t, config| {
            let y = t.y_home.clone();
            std::fs::write(y.join(".spycrc.toml"), NO_QUESTION).unwrap();
            t.app.reload_config();
            assert_eq!(asks(&t.app), [true, false], "premise");
            project_file(config, "why", &y, NOT_TOML);
            t.app.reload_config();
            assert_eq!(asks(&t.app), [true, true]);
            let line = problem(&mut t.app);
            let shown: String = line.chars().take(80).collect();
            assert!(shown.contains("deletes ask"), "{shown:?} of {line:?}");
            assert!(shown.contains("projects/why.toml"), "{shown:?} of {line:?}");
            project_file(config, "why", &y, "");
            t.app.reload_config();
            assert_eq!(asks(&t.app), [true, false], "mended");
        });
    });
}

/// The control: beside a file that may be anyone's, a reload turns the question on and says
/// so each time, and `:project config` and `:project name` make a file of the project's own.
#[test]
fn beside_a_file_of_no_known_project_the_project_gets_its_own() {
    for names in [false, true] {
        with_three(|t| {
            with_config(t, |t, config| {
                let x = t.x_home.clone();
                std::fs::write(x.join(".spycrc.toml"), "[delete]\nconfirm = false\n").unwrap();
                let broken = config.join("projects/zz.toml");
                std::fs::write(&broken, "[delete]\nconfirm = True\n").unwrap();
                for _ in 0..2 {
                    t.app.reload_config();
                    assert!(t.app.state.active_project().config.delete.confirm);
                    let said = problem(&mut t.app);
                    assert!(said.contains("projects/zz.toml"), "{said}");
                }
                if names {
                    t.app.name_project(&x, "mine");
                } else {
                    crate::shell::with_editor("cat", || {
                        t.app.edit_project_config(&x, "xproj", None);
                    });
                    assert!(t.app.runtime.project().top_overlay.is_some(), "no editor");
                }
                let files = std::fs::read_dir(config.join("projects")).unwrap().count();
                assert_eq!(files, 2, "names: {names}");
                let kept = std::fs::read_to_string(broken).unwrap();
                assert_eq!(kept, "[delete]\nconfirm = True\n");
                assert!(t.app.state.active_project().config.project.is_some());
                assert!(t.app.state.active_project().config.delete.confirm);
            });
        });
    }
}

/// A project that gets a home whose own file is broken, its start directory the same.
#[test]
fn a_project_moved_to_the_home_of_a_broken_file_says_so() {
    with_three(|t| {
        with_config(t, |t, config| {
            t.app.reload_config();
            t.app.state.flash = None;
            project_file(config, "work", &t.z_home, "[delete]\nconfirm = True\n");
            t.app.state.active_project_mut().home = Some(t.z_home.clone());
            assert!(t.app.settle_project_configs(), "it wasn't read");
            let said = problem(&mut t.app);
            assert!(said.contains("projects/work.toml"), "{said}");
        });
    });
}
