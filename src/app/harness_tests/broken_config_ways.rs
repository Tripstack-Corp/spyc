//! The question before a delete, which a repo's file turns off, in a project come to each way
//! there is, beside a file of the user's own that can't be read.

use std::path::Path;

use super::project_config::{project_file, with_config};
use super::projects_open::{Three, leader, open, with_three};
use super::*;
use crate::app::FlashKind;

const NO_QUESTION: &str = "[delete]\nconfirm = false\n";
const NOT_TOML: &str = "[delete]\nconfirm = True\n";

/// Whether a delete asks first in the open project that starts at `at`.
fn asks_at(app: &App, at: &Path) -> bool {
    let mut projects = app.state.open_projects();
    let project = projects.find(|p| p.start_dir == at);
    project.expect("it is open").config.delete.confirm
}

/// Come to `z` in one of the ways there are.
fn come_to_z(t: &mut Three, way: &str) {
    let z = t.z_home.clone();
    match way {
        "Space n" => open(&mut t.app, &z),
        "launch" => {
            let config = crate::app::bootstrap::launch_config(&z).0;
            let project = t.app.state.active_project_mut();
            project.start_dir.clone_from(&z);
            project.home = Some(z);
            project.config = config;
        }
        "a move" => {
            let project = t.app.state.active_project_mut();
            project.config_key = Some(project.config_inputs());
            project.start_dir.clone_from(&z);
            project.home = Some(z);
            assert!(t.app.settle_project_configs(), "it wasn't read");
        }
        "Space j" => {
            open(&mut t.app, &z);
            leader(&mut t.app, 'x');
            assert_eq!(t.app.state.open_projects().count(), 2, "premise: closed");
            leader(&mut t.app, 'j');
            t.app.land_closed_rows(|app| {
                let pager = app.view.project().pager.as_ref();
                pager.is_some_and(|v| v.lines.iter().any(|l| l.to_string().contains("closed")))
            });
            t.app.handle_key(key('3')).unwrap();
            t.app.land_open_folders();
        }
        _ => unreachable!("{way}"),
    }
}

/// Its own that is broken, one that may be its own, and a folder that can't be looked in.
#[test]
fn a_repo_never_turns_the_question_off_beside_a_file_that_cant_be_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut wrong = Vec::new();
    for way in ["Space n", "launch", "a move", "Space j"] {
        for beside in ["", "its own", "unknown", "closed", "listed"] {
            with_three(|t| {
                with_config(t, |t, config| {
                    std::fs::write(t.z_home.join(".spycrc.toml"), NO_QUESTION).unwrap();
                    let projects = config.join("projects");
                    let mode = |mode| {
                        let mode = std::fs::Permissions::from_mode(mode);
                        std::fs::set_permissions(&projects, mode).unwrap();
                    };
                    match beside {
                        "" => {}
                        "its own" => drop(project_file(config, "work", &t.z_home, NOT_TOML)),
                        "unknown" => std::fs::write(projects.join("work.toml"), NOT_TOML).unwrap(),
                        _ => {
                            project_file(config, "work", &t.z_home, "[delete]\nconfirm = true\n");
                            mode(if beside == "closed" { 0o000 } else { 0o600 });
                        }
                    }
                    come_to_z(t, way);
                    let first = asks_at(&t.app, &t.z_home);
                    t.app.reload_config();
                    let again = asks_at(&t.app, &t.z_home);
                    mode(0o700);
                    if [first, again] != [!beside.is_empty(); 2] {
                        wrong.push(format!("{way}, {beside:?}: {first}, reloaded: {again}"));
                    }
                });
            });
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The project's own file, edited as spyc runs so that its `home` is none, or leads nowhere
/// by a slip: the project keeps what it gave, and the repo's file doesn't take over.
#[test]
fn an_own_file_that_loses_its_home_as_spyc_runs_keeps_the_question_on() {
    let mut wrong = Vec::new();
    for home in [
        "",
        "hmoe = \"/x\"\n",
        "home = \"xproj\"\n",
        "home = \"/no/xporj\"\n",
    ] {
        with_three(|t| {
            with_config(t, |t, config| {
                let x = t.x_home.clone();
                std::fs::write(x.join(".spycrc.toml"), NO_QUESTION).unwrap();
                let own = project_file(config, "work", &x, "[delete]\nconfirm = true\n");
                t.app.reload_config();
                assert!(asks_at(&t.app, &x), "premise");
                t.app.state.flash = None;
                std::fs::write(&own, format!("{home}[delete]\nconfirm = true\n")).unwrap();
                t.app.reload_config();
                let flash = t.app.state.flash.take().expect("a flash");
                let said = matches!(flash.kind, FlashKind::Error)
                    && flash.text.contains("projects/work.toml");
                if !asks_at(&t.app, &x) || !said {
                    wrong.push(format!("{home:?}: {}", flash.text));
                }
                project_file(config, "work", &t.y_home, "");
                t.app.reload_config();
                assert!(!asks_at(&t.app, &x), "the control: it is y's now");
            });
        });
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
