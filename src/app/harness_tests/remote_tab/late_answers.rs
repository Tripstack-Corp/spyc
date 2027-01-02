//! An answer that comes once the user has disconnected its host opens nothing: the
//! connection is still to end then, so the host's answer arrives whole.

use image::ImageFormat;

use super::column::{Column, with_column};
use super::files::{prints, tab_in};
use super::pictures::{in_srv, picture};
use super::*;
use crate::app::effect::{PaneTextKind, PaneTextSink};
use crate::remote::ssh::hosts;

/// The user disconnects the host, whose connection is there for a while yet.
fn disconnects(on: &Column) {
    hosts().cut_off(on.scene.name);
    assert!(hosts().connected(on.scene.name).is_some(), "premise: up");
}

/// Press `keys`, and do `then` once the host has begun `program`. Then its answer comes
/// whole and lands.
fn meanwhile(on: &mut Column, keys: &str, program: &str, then: impl FnOnce(&mut Column)) {
    on.frame();
    on.app.state.flash = None;
    let held = on.scene.ssh.hold_far_back(program);
    on.keys(keys);
    held.wait_began(|| on.scene.ssh.said());
    then(on);
    held.go();
    held.remove();
    let next = on.app.land_open_folders();
    assert!(next.is_empty(), "{keys:?} leads on: {next:?}");
}

/// Nothing opened, and the user is told why.
fn nothing_opened(on: &Column) {
    let said = on.said();
    assert!(on.app.view.project().pager.is_none(), "it opened: {said}");
    assert!(on.app.view.image_view.is_none(), "it shows: {said}");
    assert_eq!(on.title(), on.named("srv"), "{said}");
    let words = format!("{0} is disconnected; :remote connect {0}", on.scene.name);
    assert!(said.contains(&words), "{said}");
}

/// Press `keys` on `name`, and disconnect the host once `program`, which its answer
/// needs there, has begun. Then let the answer come, whole unless it `fails`.
fn disconnected_as_it_answers(on: &mut Column, (name, keys): (&str, &str), program: &str) {
    for fails in [false, true] {
        on.far();
        on.on(name);
        on.app.state.flash = None;
        let ssh = &on.scene.ssh;
        let held = if fails {
            ssh.hold_far(program, "")
        } else {
            ssh.hold_far_back(program)
        };
        on.keys(keys);
        held.wait_began(|| on.scene.ssh.said());
        hosts().cut_off(on.scene.name);
        held.go();
        held.remove();
        eventually("the look to end", || on.app.runtime.cooking.count() == 0);
        assert!(hosts().connected(on.scene.name).is_some(), "premise: up");
        on.app.land_open_folders();
        on.app.drain_pager_stream();
        let (said, of) = (on.said(), format!("{keys:?} on {name}, fails: {fails}"));
        assert!(on.app.view.project().pager.is_none(), "{of} opened: {said}");
        assert_eq!(on.title(), on.named("srv"), "{of} moved: {said}");
        let words = format!("{0} is disconnected; :remote connect {0}", on.scene.name);
        assert!(said.contains(&words), "{of}: {said}");
    }
}

#[test]
fn a_late_long_list_or_type_opens_nothing() {
    with_column("la-told", |on| {
        disconnected_as_it_answers(on, ("a.rs", "L"), "id");
        disconnected_as_it_answers(on, ("a.rs", ":filetype\n"), "id");
    });
}

#[test]
fn a_late_tree_of_sizes_opens_nothing() {
    with_column("la-tree", |on| {
        disconnected_as_it_answers(on, ("sub/", "L"), "id");
    });
}

#[test]
fn a_late_folder_or_file_opens_nothing() {
    with_column("la-enter", |on| {
        disconnected_as_it_answers(on, ("sub/", "\n"), "id");
        disconnected_as_it_answers(on, ("a.rs", "\n"), "head");
    });
}

/// `J` names the host, so its file is looked for by another way than `Enter`'s, and a
/// folder is asked for twice: what is there, then its list.
#[test]
fn a_late_file_or_folder_at_j_opens_nothing() {
    with_column("la-jump", |on| {
        on.far();
        for (name, program) in [("a.rs", "head"), ("sub", "id")] {
            let to = format!("J{}:{}\n", on.scene.name, on.srv.join(name).display());
            meanwhile(on, &to, program, |on| disconnects(on));
            nothing_opened(on);
            on.far();
        }
    });
}

#[test]
fn a_late_picture_opens_nothing() {
    in_srv("la-picture", |on| {
        std::fs::write(on.srv.join("p.png"), picture(50, ImageFormat::Png)).unwrap();
        on.far();
        on.on("p.png");
        meanwhile(on, "\n", "head", |on| disconnects(on));
        nothing_opened(on);
    });
}

#[test]
fn a_late_file_at_gf_opens_nothing() {
    let Some(scene) = Scene::new("la-gf") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("a.rs"), "there\n").unwrap();
        prints(&mut app, "a.rs:1");
        app.clear_pager();
        app.state.flash = None;
        app.set_pane_focus(true);
        let held = scene.ssh.hold_far_back("head");
        let sink = PaneTextSink::GotoFile { open_at_line: true };
        app.execute_pane_text(PaneTextKind::Pickable(200), sink);
        held.wait_began(|| scene.ssh.said());
        hosts().cut_off("la-gf");
        held.go();
        held.remove();
        app.land_open_folders();
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(app.view.project().pager.is_none(), "it opened: {said}");
        assert!(
            said.contains("la-gf is disconnected; :remote connect la-gf"),
            "{said}"
        );
        hosts().ask_for("la-gf");
        scene.close(&mut app);
    });
}

/// The user has asked for the host again before its answer is in.
#[test]
fn an_answer_after_a_reconnect_opens() {
    with_column("la-again", |on| {
        let reconnects = |on: &mut Column| {
            disconnects(on);
            let then = on.app.dispatch_command("remote connect la-again");
            on.run(then);
        };
        on.far();
        on.on("a.rs");
        meanwhile(on, "L", "id", reconnects);
        assert!(on.app.view.project().pager.is_some(), "{}", on.said());
        on.app.clear_pager();
        // A connect runs `id` there too, and would be taken for the next look.
        eventually("the host to be connected again", || {
            on.app.apply_remote_outcomes();
            on.app.runtime.project().remote_connecting.is_empty()
        });
        on.on("sub/");
        meanwhile(on, "\n", "id", reconnects);
        assert_eq!(on.title(), on.named("srv/sub"), "{}", on.said());
    });
}

/// Another host's disconnect refuses nothing here, and a host's own refuses in every
/// project.
#[test]
fn a_disconnect_is_of_one_host_and_of_every_project() {
    with_column("la-projects", |on| {
        on.far();
        on.on("sub/");
        meanwhile(on, "\n", "id", |_| hosts().cut_off("la-projects-other"));
        assert_eq!(on.title(), on.named("srv/sub"), "{}", on.said());

        on.far();
        on.on("sub/");
        let one = on.app.state.active;
        let two = on.scene.dir.path().join("two");
        std::fs::create_dir_all(&two).unwrap();
        let two = on.app.add_test_project(&two);
        meanwhile(on, "\n", "id", |on| {
            on.app.switch_project(two);
            disconnects(on);
        });
        on.app.switch_project(one);
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
    });
}

/// A folder here by the name typed opens, whatever became of the host.
#[test]
fn a_folder_here_by_that_name_opens() {
    with_column("la-here", |on| {
        on.far();
        on.go(&format!(":cd :{}\n", on.here.display()));
        disconnects(on);
        let here = on.here.join("la-here:srv");
        std::fs::create_dir(&here).unwrap();
        on.go(":cd la-here:srv\n");
        assert_eq!(on.app.state.cur().listing.dir, here, "{}", on.said());
        assert!(hosts().is_cut_off("la-here"), "it asked for the host");
    });
}

/// `F`'s list is open already as the names come, so they show; nothing opens by them.
#[test]
fn a_name_found_late_leads_nowhere() {
    with_column("la-find", |on| {
        on.far();
        let held = on.scene.ssh.hold_far_back("id");
        on.keys("F");
        held.wait_began(|| on.scene.ssh.said());
        hosts().cut_off("la-find");
        held.go();
        held.remove();
        eventually("the end of the look there", || {
            on.app.drain_find_picker();
            let picker = on.app.runtime.find_picker.as_ref();
            picker.is_none_or(|picker| picker.walk_complete)
        });
        on.go("inner\n");
        let said = on.said();
        assert!(on.app.view.project().pager.is_none(), "it opened: {said}");
        assert_eq!(on.title(), on.named("srv"), "{said}");
        assert!(
            said.contains("la-find is disconnected; :remote connect la-find"),
            "{said}"
        );
    });
}
