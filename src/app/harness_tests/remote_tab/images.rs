//! A paste key with an image on the clipboard, at an agent in a tab on another
//! host (#2182): the image goes to the host, and the agent is given its path
//! there in place of the key.

use std::os::unix::fs::PermissionsExt as _;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::super::clicks::drawn;
use super::stall::turn;
use super::*;
use crate::clipboard::with_image;

mod faults;

/// What the terminal sends for `^v`.
const CTRL_V: &str = "\u{16}";

/// `len` bytes with no pattern, so a piece lost or moved shows. They are no
/// picture: nothing on the way looks into them.
fn bytes(len: usize) -> Vec<u8> {
    let mut x = 0x2545_f491_u32;
    let next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x >> 8) as u8
    };
    std::iter::repeat_with(next).take(len).collect()
}

/// The host's stand-in for Claude Code, in a tab of its own: it asks for paste
/// marks, draws its input box and keeps what it is sent. The file it keeps that in.
fn agent(scene: &Scene, app: &mut App, nth: usize) -> PathBuf {
    let drawn = format!("\\033[?2004h{}", claude_box());
    agent_drawing(scene, app, nth, ("claude", &drawn))
}

/// Claude's box with nothing in it, under a `ready`, in `printf`'s words.
fn claude_box() -> String {
    let rule = "─".repeat(40);
    format!("ready\\r\\n{rule}\\r\\n❯ \\r\\n{rule}")
}

/// A stand-in for the agent `name`, which draws `drawn`, in `printf`'s words and
/// `ready` in it: the file it keeps what it is sent in.
fn agent_drawing(scene: &Scene, app: &mut App, nth: usize, (name, drawn): (&str, &str)) -> PathBuf {
    let dir = scene.dir.path().join(format!("agent{nth}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (program, got) = (dir.join(name), dir.join("got"));
    let body = format!(
        "#!/bin/sh\nstty raw -echo\necho \"$$ $HOME $PWD\" >> '{}'\n\
         printf '{drawn}'\nexec cat > '{}'\n",
        scene.noted().display(),
        got.display()
    );
    crate::fork_lock::write_program(&program, body).unwrap();
    app.dispatch_command(&format!("tab @{} {}", scene.name, program.display()));
    lands_jarred(app);
    scene.start(nth);
    shows(app, "ready");
    app.set_pane_focus(true);
    got
}

/// Do what `effects` ask, as the executor does.
fn run(app: &mut App, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::SendToPane {
                target,
                input,
                on_ok,
                err_prefix,
            } => app.execute_pane_input(target, input, on_ok, err_prefix),
            Effect::Remote(work) => app.spawn_remote(work),
            other => panic!("it asked for something else: {other:?}"),
        }
    }
}

/// Once round the loop.
fn round(app: &mut App) {
    turn(app);
    let (_, effects) = app.apply_far_images();
    run(app, effects);
}

fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    let effects = app.handle_key(KeyEvent::new(code, modifiers)).unwrap();
    run(app, effects);
}

fn ctrl_v(app: &mut App) {
    press(app, KeyCode::Char('v'), KeyModifiers::CONTROL);
}

fn read(got: &Path) -> String {
    String::from_utf8(std::fs::read(got).unwrap_or_default()).expect("text")
}

/// Go round until spyc says `words`.
fn says(app: &mut App, words: &str) {
    let mut patience = crate::patience::Patience::new(format!("spyc to say {words:?}"));
    while !app.flash_text().is_some_and(|said| said.contains(words)) {
        patience.tick(|| format!("it says {:?}", app.flash_text()));
        round(app);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Go round until the agent has something: the path it was given, marked as a
/// paste, and nothing else.
fn given(app: &mut App, got: &Path) -> PathBuf {
    eventually("the agent to be given something", || {
        round(app);
        let got = read(got);
        got.ends_with(CTRL_V) || got.ends_with("\u{1b}[201~")
    });
    let all = read(got);
    let path = (all.strip_prefix("\u{1b}[200~"))
        .and_then(|rest| rest.strip_suffix("\u{1b}[201~"))
        .unwrap_or_else(|| panic!("not one path, pasted: {all:?}"));
    assert!(path.starts_with('/') && !path.contains(['\u{1b}', '\u{16}', ' ']));
    path.into()
}

/// The agent has had nothing: a key typed now is the first it gets.
fn had_nothing(app: &mut App, got: &Path) {
    press(app, KeyCode::Char('k'), KeyModifiers::NONE);
    eventually("the agent to have a key", || {
        round(app);
        !read(got).is_empty()
    });
    assert_eq!(read(got), "k");
}

fn mode(path: &Path) -> u32 {
    path.metadata().unwrap().permissions().mode() & 0o777
}

/// The directory there that goes with the host's connection.
fn kept_there(scene: &Scene) -> Option<PathBuf> {
    let dir = crate::remote::ssh::hosts().tools_dir_now(scene.name)?;
    Some(dir.into())
}

/// The images there now, whole or in part.
fn images_there(scene: &Scene) -> Vec<PathBuf> {
    let files = |dir: PathBuf| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.path()).collect()
    };
    let dirs = kept_there(scene).into_iter().flat_map(files);
    dirs.filter(|dir| dir.is_dir()).flat_map(files).collect()
}

/// Whether `text` is drawn.
fn on_screen(app: &mut App, text: &str) -> bool {
    let buf = drawn(app);
    let cells = buf.content.iter().map(ratatui::buffer::Cell::symbol);
    cells.collect::<String>().contains(text)
}

/// The image reaches the host whole, in a directory of the tab's that nobody
/// else there can enter, and the agent has its path there and never the key.
/// It goes as the tab closes, and another tab's stays.
#[test]
fn a_pasted_image_goes_to_the_host_and_its_path_to_the_agent() {
    let Some(scene) = Scene::new("ri-goes") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let image = bytes(300_000);
        let mut paths = Vec::new();
        for nth in [1, 2] {
            let got = agent(scene, &mut app, nth);
            with_image(Some((image.clone(), (640, 480))), || {
                ctrl_v(&mut app);
                paths.push(given(&mut app, &got));
            });
            says(&mut app, "its path pasted");
        }
        for path in &paths {
            assert_eq!(path.extension().unwrap(), "png");
            assert!(std::fs::read(path).unwrap() == image, "not whole");
            assert_eq!(mode(path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
            let name = path.file_stem().unwrap().to_str().unwrap();
            assert!(name.len() >= 32, "a name to be guessed: {name}");
        }
        let dirs: Vec<_> = paths.iter().map(|p| p.parent().unwrap()).collect();
        assert_ne!(dirs[0], dirs[1], "two tabs share a directory");

        // The second is active, and closes.
        app.close_active_tab_now();
        app.see_closes_out("test");
        eventually("the closed tab's images to go", || !dirs[1].exists());
        assert!(paths[0].exists(), "another tab's image went too");
        crate::remote::ssh::hosts().end(scene.name);
        eventually("the images to go with the link", || !dirs[0].exists());
        scene.note_way(None, &[]);
        app.close_active_tab_now();
        app.see_closes_out("test");
        scene.all_ended();
    });
}

/// With no image to send the key is the agent's, as it always was: its host may
/// have a clipboard of its own.
#[test]
fn a_paste_key_with_no_image_on_the_clipboard_goes_to_the_agent() {
    let Some(scene) = Scene::new("ri-none") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        with_image(None, || {
            ctrl_v(&mut app);
            eventually("the agent to have the key", || {
                round(&mut app);
                !read(&got).is_empty()
            });
        });
        assert_eq!(read(&got), CTRL_V);
        assert_eq!(images_there(scene), [] as [PathBuf; 0]);
        scene.close(&mut app);
    });
}

/// `head`, by which the host takes an image in, held with a part of it taken.
fn held_half_way(scene: &Scene) -> ssh_host::Held {
    scene.ssh.hold_far("head", "/usr/bin/head -c 100000")
}

/// Send an image that stops half way, and wait till a part of it is there.
fn half_way(scene: &Scene, app: &mut App, held: &ssh_host::Held) {
    ctrl_v(app);
    let part = || {
        let files = images_there(scene);
        files
            .iter()
            .any(|f| f.metadata().is_ok_and(|m| m.len() > 0))
    };
    let mut patience = crate::patience::Patience::new("a part of the image to be there");
    while !part() {
        patience.tick(|| format!("spyc says {:?}", app.flash_text()));
        round(app);
        std::thread::sleep(Duration::from_millis(20));
    }
    held.wait_began(|| scene.ssh.said());
}

/// The link goes with a part of the image there: nothing of it stays, the agent
/// is given neither a path nor the key, and spyc says so.
#[test]
fn a_link_that_drops_half_way_leaves_nothing_and_says_so() {
    let Some(scene) = Scene::new("ri-drop") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        let held = held_half_way(scene);
        with_image(Some((bytes(3_000_000), (2000, 1000))), || {
            half_way(scene, &mut app, &held);
            let there = kept_there(scene).expect("premise: a directory there");
            scene.ssh.drop_link();
            says(&mut app, "wasn't sent");
            eventually("nothing to be left there", || !there.exists());
        });
        held.remove();
        eventually("the tab to be back", || {
            round(&mut app);
            crate::remote::ssh::hosts().connected(scene.name).is_some()
                && tabs(&mut app).active().jarred()
        });
        had_nothing(&mut app, &got);
        scene.close(&mut app);
    });
}

/// An image that comes whole once the user has disconnected the host goes with the
/// connection, so the agent isn't given its path.
#[test]
fn an_image_that_comes_after_a_disconnect_isnt_pasted() {
    let Some(scene) = Scene::new("ri-cut") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let hosts = crate::remote::ssh::hosts();
        let got = agent(scene, &mut app, 1);
        let held = scene.ssh.hold_far_back("head");
        with_image(Some((bytes(30_000), (200, 100))), || {
            ctrl_v(&mut app);
            eventually("the image to be on its way", || {
                round(&mut app);
                app.image_notice().is_some()
            });
            held.wait_began(|| scene.ssh.said());
            hosts.cut_off("ri-cut");
            held.go();
            held.remove();
            eventually("the image to have come", || {
                round(&mut app);
                app.image_notice().is_none()
            });
        });
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("you disconnected it"), "{said}");
        hosts.ask_for("ri-cut");
        had_nothing(&mut app, &got);
        scene.close(&mut app);
    });
}

/// While it is on its way spyc says its size, its host and that `Esc` gives it
/// up. That `Esc` isn't the agent's, nothing of the image stays, and the next
/// one goes as ever.
#[test]
fn esc_gives_an_image_up() {
    let Some(scene) = Scene::new("ri-esc") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        let held = held_half_way(scene);
        let image = bytes(3 << 20);
        with_image(Some((image.clone(), (2000, 1000))), || {
            half_way(scene, &mut app, &held);
            let notice = "sending an image (3.0M; Esc cancels it) to ri-esc";
            assert!(on_screen(&mut app, notice), "it isn't said");
            ctrl_v(&mut app);
            says(&mut app, "still sending an image");
            press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
            says(&mut app, "cancelled");
            assert!(!on_screen(&mut app, notice), "it is still said");
            held.go();
            held.remove();
            eventually("nothing to be left there", || {
                images_there(scene).is_empty()
            });
            assert_eq!(read(&got), "");
            ctrl_v(&mut app);
            let path = given(&mut app, &got);
            assert!(std::fs::read(path).unwrap() == image, "not whole");
        });
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        eventually("the agent to have its Esc", || {
            round(&mut app);
            read(&got).ends_with("~\u{1b}")
        });
        scene.close(&mut app);
    });
}

/// The message goes without an image that is still on its way: a path that came
/// after it would be the next message's.
#[test]
fn enter_goes_without_an_image_still_on_its_way() {
    let Some(scene) = Scene::new("ri-enter") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        let held = held_half_way(scene);
        with_image(Some((bytes(3_000_000), (2000, 1000))), || {
            half_way(scene, &mut app, &held);
            press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            says(&mut app, "without the image");
            held.go();
            held.remove();
            eventually("nothing to be left there", || {
                round(&mut app);
                images_there(scene).is_empty()
            });
        });
        press(&mut app, KeyCode::Char('k'), KeyModifiers::NONE);
        eventually("the agent to have both keys", || {
            round(&mut app);
            read(&got).ends_with('k')
        });
        assert_eq!(read(&got), "\rk");
        scene.close(&mut app);
    });
}

/// `^a R` while it is on its way: the next program isn't given what was pasted
/// into the last.
#[test]
fn a_restarted_tab_isnt_given_the_last_programs_image() {
    let Some(scene) = Scene::new("ri-again") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        let held = held_half_way(scene);
        with_image(Some((bytes(3_000_000), (2000, 1000))), || {
            half_way(scene, &mut app, &held);
            assert!(restart(&mut app));
            lands_jarred(&mut app);
            scene.start(2);
            shows(&mut app, "ready");
            held.go();
            held.remove();
            eventually("nothing to be left there", || {
                round(&mut app);
                images_there(scene).is_empty()
            });
        });
        had_nothing(&mut app, &got);
        scene.close(&mut app);
    });
}

/// Wait till a worker has landed what it did, with none of it looked at yet.
fn landed(app: &mut App) {
    eventually("a worker to land", || {
        !app.runtime.pastes.far_images.is_empty()
    });
}

/// `Esc` gives it up from the first, before the clipboard has been read, and
/// that `Esc` isn't the agent's either.
#[test]
fn esc_gives_an_image_up_before_it_is_read() {
    let Some(scene) = Scene::new("ri-unread") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        with_image(Some((bytes(9_000), (30, 100))), || {
            ctrl_v(&mut app);
            press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
            says(&mut app, "cancelled");
            landed(&mut app);
        });
        round(&mut app);
        let far = tabs(&mut app).active_info().far.clone();
        assert_eq!(far.unwrap().image_on_its_way(), None, "it is sent");
        had_nothing(&mut app, &got);
        assert_eq!(images_there(scene), [] as [PathBuf; 0]);
        scene.close(&mut app);
    });
}

/// One given up when it has just come, which spyc hasn't seen yet, goes too.
#[test]
fn an_image_given_up_as_it_comes_doesnt_stay() {
    let Some(scene) = Scene::new("ri-late") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        with_image(Some((bytes(9_000), (30, 100))), || {
            ctrl_v(&mut app);
            landed(&mut app);
            round(&mut app);
            landed(&mut app);
        });
        assert_eq!(images_there(scene).len(), 1, "premise: it came");
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        eventually("the image to go", || {
            round(&mut app);
            images_there(scene).is_empty()
        });
        had_nothing(&mut app, &got);
        scene.close(&mut app);
    });
}

/// What was pasted into the last program neither goes to the next nor ends what
/// is pasted into that.
#[test]
fn a_restarted_tabs_own_image_is_the_one_it_gets() {
    let Some(scene) = Scene::new("ri-next") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        with_image(Some((bytes(9_000), (30, 100))), || {
            ctrl_v(&mut app);
            landed(&mut app);
        });
        assert!(restart(&mut app));
        lands_jarred(&mut app);
        scene.start(2);
        shows(&mut app, "ready");
        let image = bytes(300_000);
        with_image(Some((image.clone(), (640, 480))), || {
            ctrl_v(&mut app);
            let path = given(&mut app, &got);
            assert!(std::fs::read(path).unwrap() == image, "the last one's");
        });
        assert_eq!(images_there(scene).len(), 1);
        scene.close(&mut app);
    });
}

/// A path goes to the tab its image was pasted into, whichever is in front.
#[test]
fn the_path_goes_to_its_own_tab() {
    let Some(scene) = Scene::new("ri-own-tab") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = agent(scene, &mut app, 1);
        with_image(Some((bytes(9_000), (30, 100))), || {
            ctrl_v(&mut app);
            let second = agent(scene, &mut app, 2);
            given(&mut app, &first);
            had_nothing(&mut app, &second);
        });
        app.close_active_tab_now();
        scene.close(&mut app);
    });
}

/// An image over the limit is refused with the limit, and one that the host
/// didn't take whole says why. The agent has neither key nor path.
#[test]
fn an_image_that_cant_go_says_why() {
    let Some(scene) = Scene::with_a_start_up_file("ri-cant") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let got = agent(scene, &mut app, 1);
        with_image(Some((vec![0; (20 << 20) + 1], (9000, 9000))), || {
            ctrl_v(&mut app);
            says(&mut app, "20M");
        });
        with_image(Some((bytes(9_000), (30, 100))), || {
            // One that goes, so the connection's directory there is made.
            ctrl_v(&mut app);
            given(&mut app, &got);
            let start_up = scene.ssh.remote_dir().join("start-up");
            std::fs::write(&start_up, "cat > /dev/null").unwrap();
            ctrl_v(&mut app);
            says(&mut app, "reads spyc's input");
            std::fs::remove_file(&start_up).unwrap();
            scene.ssh.put_far("wc", "7");
            ctrl_v(&mut app);
            says(&mut app, "only part of it arrived");
            std::fs::remove_file(scene.ssh.far_bin().join("wc")).unwrap();
        });
        assert_eq!(images_there(scene).len(), 1, "only the one that went");
        let had = read(&got);
        press(&mut app, KeyCode::Char('k'), KeyModifiers::NONE);
        eventually("the agent to have a key", || {
            round(&mut app);
            read(&got) != had
        });
        assert_eq!(read(&got), had + "k");
        scene.close(&mut app);
    });
}
