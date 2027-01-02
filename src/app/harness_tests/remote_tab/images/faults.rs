//! What an image pasted at an agent on a host must not do (#2182): answer what
//! the agent asks, land in another tab, stay there, fill the host, or put a path
//! or a host's name in the event log.

use super::super::pressed::events;
use super::*;
use crate::pane::{AgentActivity, ReportedStatus};

/// An image small enough to go at once.
fn small() -> crate::clipboard::ClipboardImage {
    (bytes(9_000), (30, 100))
}

/// Send an image till it is there, spyc not having seen that yet.
fn there_unseen(scene: &Scene, app: &mut App) {
    with_image(Some(small()), || {
        ctrl_v(app);
        landed(app);
        round(app);
        landed(app);
    });
    assert_eq!(images_there(scene).len(), 1, "premise: it came");
}

/// Go round until no image is there.
fn none_stays(scene: &Scene, app: &mut App) {
    eventually("the image to go", || {
        round(app);
        images_there(scene).is_empty()
    });
}

/// A path pasted while the agent asks something could answer it: one that comes
/// then isn't pasted and goes, none is sent from then on, and spyc says why. Once
/// the question is over the next goes as ever.
#[test]
fn a_path_never_answers_what_the_agent_asks() {
    let Some(scene) = Scene::new("ri-asks") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent_drawing(scene, &mut app, 1, ("codex", "\\033[?2004hready"));
        there_unseen(scene, &mut app);
        let now = app.view.started_at;
        let mut report = ReportedStatus::new(AgentActivity::Blocked, now, now);
        report.blocked_on = Some("Bash".into());
        tabs(&mut app).active_info_mut().reported = Some(report);
        says(&mut app, "is asking something");
        none_stays(scene, &mut app);

        app.state.flash = None;
        with_image(Some(small()), || {
            ctrl_v(&mut app);
            says(&mut app, "is asking something");
        });
        assert_eq!(images_there(scene), [] as [PathBuf; 0]);
        assert_eq!(read(&got), "", "the question was answered");

        tabs(&mut app).active_info_mut().reported = None;
        with_image(Some(small()), || {
            ctrl_v(&mut app);
            given(&mut app, &got);
        });
        scene.close(&mut app);
    });
}

/// The same of a question no hook tells of, which its screen shows: Codex's, to
/// which `y` and `p` are answers.
#[test]
fn a_path_never_answers_a_question_on_the_screen() {
    let Some(scene) = Scene::new("ri-screen") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        // The lines of it that the rule needs, as the pane is low.
        let fixture = include_str!("../../../../../tests/fixtures/codex-approval-exec.txt");
        let needed = |line: &&str| {
            let parts = ["Would you like", "1. Yes", "3. No", "Press enter"];
            parts.iter().any(|part| line.contains(part))
        };
        let asks: Vec<_> = fixture.lines().filter(needed).collect();
        assert_eq!(asks.len(), 4, "premise: {asks:?}");
        let drawn = format!("\\033[?2004hready{}", asks.join("\\r\\n"));
        let got = agent_drawing(scene, &mut app, 1, ("codex", &drawn));
        shows(&mut app, "esc to cancel");
        with_image(Some(small()), || {
            ctrl_v(&mut app);
            says(&mut app, "is asking something");
        });
        had_nothing(&mut app, &got);
        scene.close(&mut app);
    });
}

/// Claude's own question takes its box's place, and no rule tells of it.
#[test]
fn a_path_never_answers_where_claudes_box_isnt_shown() {
    let Some(scene) = Scene::new("ri-box") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let drawn = "\\033[?2004hready\\r\\nProceed?\\r\\n ❯ 1. Yes\\r\\n   2. No";
        let got = agent_drawing(scene, &mut app, 1, ("claude", drawn));
        shows(&mut app, "2. No");
        with_image(Some(small()), || {
            ctrl_v(&mut app);
            says(&mut app, "box isn't on the screen");
        });
        had_nothing(&mut app, &got);
        scene.close(&mut app);
    });
}

/// To a program that takes no marked paste a path is so many keys: `p` allows a
/// command for good in Codex.
#[test]
fn a_path_is_never_typed_as_keys() {
    let Some(scene) = Scene::new("ri-marks") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent_drawing(scene, &mut app, 1, ("claude", &claude_box()));
        with_image(Some(small()), || {
            ctrl_v(&mut app);
            says(&mut app, "can't take a paste");
        });
        none_stays(scene, &mut app);
        had_nothing(&mut app, &got);
        scene.close(&mut app);
    });
}

/// Put `body`, a shell's, on the far side's `PATH` in place of the system's `name`.
fn put_far(scene: &Scene, name: &str, body: &str) -> PathBuf {
    let program = scene.ssh.far_bin().join(name);
    crate::fork_lock::write_program(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
    program
}

/// What the event log has of images, a line each.
fn noted(app: &mut App) -> Vec<String> {
    let all = events(app);
    let of_images = |line: &&str| line.contains("image");
    all.lines().filter(of_images).map(String::from).collect()
}

/// However an image fares, the user is told of the host and why, and the event
/// log is told neither the host's name nor a path, nor what the host said. No
/// word of the host's own reaches the terminal as it came.
#[test]
fn the_event_log_has_no_path_and_no_host() {
    let Some(scene) = Scene::new("ri-log") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        with_image(Some(small()), || {
            ctrl_v(&mut app);
            given(&mut app, &got);
            for (does, told) in [
                (
                    "echo \"head: /srv/me/i.png: No space left on device\" >&2; exit 1",
                    "No space left on device",
                ),
                // Not beside one that reads the same: the log has the two as one.
                ("exec yes /etc/passwd >&2", "no answer spyc can use"),
                (
                    "printf '/etc/passwd \\033]0;owned\\007\\033[2J' >&2; exit 1",
                    "/etc/passwd",
                ),
            ] {
                let head = put_far(scene, "head", does);
                ctrl_v(&mut app);
                says(&mut app, told);
                let said = app.flash_text().unwrap().to_string();
                assert!(said.contains("ri-log"), "{said}");
                assert!(!said.chars().any(char::is_control), "{said:?}");
                std::fs::remove_file(head).unwrap();
            }
            let images = images_there(scene);
            assert_eq!(images.len(), 1, "a part of one stayed: {images:?}");
        });
        with_image(Some((vec![0; (20 << 20) + 1], (9000, 9000))), || {
            ctrl_v(&mut app);
            says(&mut app, "20M");
        });
        with_image(Some(small()), || {
            let images = images_there(scene);
            // The tab's directory there, a link to another.
            let dir = images[0].parent().unwrap();
            let other = scene.dir.path().join("other");
            std::fs::rename(dir, &other).unwrap();
            std::os::unix::fs::symlink(&other, dir).unwrap();
            ctrl_v(&mut app);
            says(&mut app, "is a link");
            assert_eq!(std::fs::read_dir(&other).unwrap().count(), 1);
            std::fs::remove_file(dir).unwrap();

            // One given up, and one the message went without.
            let held = held_half_way(scene);
            for (key, told) in [
                (KeyCode::Esc, "cancelled"),
                (KeyCode::Enter, "without the image"),
            ] {
                half_way(scene, &mut app, &held);
                ctrl_v(&mut app);
                says(&mut app, "still sending an image");
                press(&mut app, key, KeyModifiers::NONE);
                says(&mut app, told);
                landed(&mut app);
                none_stays(scene, &mut app);
            }
            held.go();
            held.remove();
        });
        let noted = noted(&mut app);
        assert!(noted.len() >= 10, "{noted:#?}");
        let private = |line: &&String| line.contains("ri-log") || line.contains('/');
        let told: Vec<_> = noted.iter().filter(private).collect();
        assert!(told.is_empty(), "{told:#?}");
        scene.close(&mut app);
    });
}

/// A tab keeps its last images there and no more, so a long conversation doesn't
/// fill the host's memory.
#[test]
fn the_oldest_images_make_room() {
    let Some(scene) = Scene::new("ri-many") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        let mut paths: Vec<PathBuf> = Vec::new();
        with_image(Some(small()), || {
            for nth in 1..=22 {
                ctrl_v(&mut app);
                eventually("the agent to have the next path", || {
                    round(&mut app);
                    read(&got).matches("\u{1b}[201~").count() == nth
                });
                let all = read(&got);
                let last = all.rsplit("\u{1b}[200~").next().unwrap();
                paths.push(last.strip_suffix("\u{1b}[201~").unwrap().into());
                assert!(paths[nth - 1].exists(), "the one just pasted went");
            }
        });
        let there: Vec<_> = paths.iter().filter(|path| path.exists()).collect();
        assert_eq!(there, paths[2..].iter().collect::<Vec<_>>());
        scene.close(&mut app);
    });
}

/// `^a x` with a part of it there: nothing stays, and the tab beside it is given
/// nothing.
#[test]
fn a_tab_that_closes_half_way_leaves_nothing() {
    let Some(scene) = Scene::new("ri-closes") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = agent(scene, &mut app, 1);
        agent(scene, &mut app, 2);
        let held = held_half_way(scene);
        with_image(Some((bytes(3_000_000), (2000, 1000))), || {
            half_way(scene, &mut app, &held);
            app.close_active_tab_now();
            app.see_closes_out("test");
            held.go();
            held.remove();
            none_stays(scene, &mut app);
        });
        had_nothing(&mut app, &first);
        scene.close(&mut app);
    });
}

/// Another project in front by the time it comes: the path is still its own
/// tab's.
#[test]
fn a_project_switched_to_meanwhile_isnt_given_the_path() {
    let Some(scene) = Scene::new("ri-switch") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        let one = app.state.active;
        there_unseen(scene, &mut app);
        let two = scene.dir.path().join("two");
        std::fs::create_dir_all(&two).unwrap();
        let two = app.add_test_project(&two);
        app.switch_project(two);
        given(&mut app, &got);
        assert_eq!(app.state.active, two, "premise: the other is in front");
        app.switch_project(one);
        scene.close(&mut app);
    });
}

/// A quit with a part of it there doesn't wait for the rest, and leaves nothing.
#[test]
fn a_quit_half_way_leaves_nothing() {
    let Some(scene) = Scene::new("ri-quit") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        agent(scene, &mut app, 1);
        let held = held_half_way(scene);
        with_image(Some((bytes(3_000_000), (2000, 1000))), || {
            half_way(scene, &mut app, &held);
            let there = kept_there(scene).expect("premise: a directory there");
            app.run_teardown();
            crate::remote::ssh::hosts().end(scene.name);
            eventually("nothing to be left there", || !there.exists());
        });
        held.remove();
        scene.all_ended();
    });
}

/// What is typed while an image is on its way reaches the agent at once and
/// whole, so the path comes after it.
#[test]
fn keys_typed_meanwhile_come_first_and_whole() {
    let Some(scene) = Scene::new("ri-typed") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        with_image(Some(small()), || {
            ctrl_v(&mut app);
            press(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
            landed(&mut app);
            round(&mut app);
            press(&mut app, KeyCode::Char('b'), KeyModifiers::NONE);
            eventually("the agent to have them and the path", || {
                round(&mut app);
                read(&got).ends_with('~')
            });
        });
        let all = read(&got);
        assert!(all.starts_with("ab\u{1b}[200~/"), "{all:?}");
        scene.close(&mut app);
    });
}
