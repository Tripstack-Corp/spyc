//! `gf`, `gF`, `J` and `^a u` in a tab on another host act on that host's
//! files (#2182). The host here is this machine, so a file read there is told
//! from one read here by its name in the pager, or by a `head` of the host's
//! own that says other words.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::app::effect::{PaneInput, PaneTextKind, PaneTextSink};
use crate::app::file_ops::FileOutcome;
use crate::config::remote_map::PathMap;

/// `:tab @<host>` running [`Scene::noting`] in `~/<folder>`, which is made.
/// The folder, as the program's own process knows it.
pub(super) fn tab_in(scene: &Scene, app: &mut App, folder: &str) -> PathBuf {
    let dir = scene.ssh.remote_dir().join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let command = format!("tab @{} cd {folder}; {}", scene.name, scene.noting());
    app.dispatch_command(&command);
    land(app);
    scene.start(1);
    dir.canonicalize().unwrap()
}

/// Have the tab's program print `line`. Its last word shows, wrapped itself
/// where the folder it names has a long path, as macOS's temporary one has.
pub(super) fn prints(app: &mut App, line: &str) {
    type_into(app, format!("{line}\r").as_bytes());
    let word = line.split_whitespace().next_back().unwrap();
    let screen = |app: &mut App| {
        tabs(app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents)
    };
    let mut patience = crate::patience::Patience::new(format!("the screen to show {word:?}"));
    while !screen(app).replace('\n', "").contains(word) {
        app.drain_pane_output();
        patience.tick(|| format!("it shows {:?}", screen(app)));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Forget what the last look left: its pager and what was said.
fn fresh(app: &mut App) {
    app.clear_pager();
    app.state.flash = None;
    app.set_pane_focus(true);
}

pub(super) fn gf(app: &mut App, open_at_line: bool) {
    fresh(app);
    app.execute_pane_text(
        PaneTextKind::Pickable(200),
        PaneTextSink::GotoFile { open_at_line },
    );
    app.land_open_folders();
}

/// `^a u`, then the uppercase label of `path`.
pub(super) fn picked(app: &mut App, path: &str) {
    fresh(app);
    app.jump_to_pane_path(path);
    app.land_open_folders();
}

/// `J`, then `target` and `Enter`.
pub(super) fn jump(app: &mut App, target: &str) {
    fresh(app);
    app.set_pane_focus(false);
    for effect in app.jump_to(target) {
        let Effect::FileOp(op) = effect else {
            panic!("J asked for something else: {effect:?}");
        };
        app.spawn_file_op(op);
    }
    app.land_open_folders();
}

fn said(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_string()
}

/// The pager's title, its first line shown and its text.
pub(super) fn paged(app: &App) -> (String, usize, String) {
    let pager = app.view.project().pager.as_ref();
    let pager = pager.unwrap_or_else(|| panic!("no pager opened: {}", said(app)));
    (pager.title.clone(), pager.scroll, pager.save_content())
}

pub(super) fn assert_nothing_opened(app: &App, why: &str) {
    assert!(app.view.project().pager.is_none(), "a pager opened");
    assert!(said(app).contains(why), "{why:?} isn't in {:?}", said(app));
}

/// Put `script` on the host's `PATH` as its `head`.
fn far_head(scene: &Scene, script: &str) {
    let at = scene.ssh.far_bin().join("head");
    crate::fork_lock::write_program(at, format!("#!/bin/sh\n{script}\n")).unwrap();
}

/// Each key that acts on a path reads the host's file, a relative one in the
/// folder the program is in there, and shows it by the host's name. Nothing
/// edits it.
#[test]
fn the_keys_that_act_on_a_path_read_the_hosts_file() {
    let Some(scene) = Scene::new("rf-show") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("a.rs"), "one\ntwo\nthree\nfour\n").unwrap();
        let shown = format!("rf-show:{}/a.rs", src.display());
        prints(&mut app, "a.rs:3");
        // As a command and a shell's prompt after it do.
        prints(&mut app, "2>/dev/null >/dev/null /dev/null");
        prints(&mut app, &format!("me@box {}/ %", src.display()));
        for open_at_line in [false, true] {
            gf(&mut app, open_at_line);
            let (title, scroll, text) = paged(&app);
            assert_eq!((title.as_str(), scroll), (shown.as_str(), 2));
            assert_eq!(text, "one\ntwo\nthree\nfour\n");
        }
        for k in ['v', 'p'] {
            let effects = app.handle_key(key(k)).unwrap();
            assert!(effects.is_empty(), "{k} ran {effects:?}");
            let pager = app.view.project().pager.as_ref().expect("still open");
            let why = pager.flash.clone().unwrap_or_default();
            assert!(why.contains("on rf-show"), "{k} said {why:?}");
        }

        far_head(scene, "echo the host said this");
        gf(&mut app, true);
        assert_eq!(paged(&app).2, "the host said this\n", "read on this side");
        std::fs::remove_file(scene.ssh.far_bin().join("head")).unwrap();

        picked(&mut app, "a.rs");
        assert_eq!(paged(&app).0, shown);
        for target in ["rf-show:~/src/a.rs:2", "rf-show:a.rs:2"] {
            jump(&mut app, target);
            let (title, scroll, _) = paged(&app);
            assert!(title.ends_with("/src/a.rs"), "{title}");
            assert!(title.starts_with("rf-show:/"), "{title}");
            assert_eq!(scroll, 1);
        }
        picked(&mut app, "gone/b.rs");
        let gone = format!("rf-show:{}/gone/b.rs isn't there", src.display());
        assert_nothing_opened(&app, &gone);
        assert!(app.state.pane_focused(), "the pane lost the keys");
        scene.close(&mut app);
    });
}

/// The `J` prompt offers the host's path by the host's name.
#[test]
fn j_offers_the_hosts_path_by_its_host() {
    let Some(scene) = Scene::new("rf-offer") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("a.rs"), "one\n").unwrap();
        prints(&mut app, "a.rs:3");
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Jump, "jump to: "));
        app.execute_pane_text(PaneTextKind::Pickable(200), PaneTextSink::JumpDefault);
        let offered = |app: &App| match &app.state.mode {
            Mode::Prompting(prompt) => prompt.suggestion.clone(),
            Mode::Normal => None,
        };
        eventually("J's offer", || {
            app.apply_jump_defaults();
            offered(&app).is_some()
        });
        let offer = format!("rf-offer:{}/a.rs:3", src.display());
        assert_eq!(offered(&app).as_deref(), Some(offer.as_str()));
        app.state.mode = Mode::Normal;
        app.apply_jump_defaults();
        let wanted = app.runtime.latest.jump_wanted.is_some();
        assert!(!wanted, "a look goes on for a prompt that closed");
        jump(&mut app, &offer);
        assert_eq!(paged(&app).2, "one\n");
        scene.close(&mut app);
    });
}

/// What isn't a plain file is said and never read, no name is a shell's to
/// read, and a host that lies or never ends is stopped.
#[test]
fn a_hostile_host_gets_no_more_than_a_plain_answer() {
    let Some(scene) = Scene::new("rf-odd") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        for name in [
            "a b.rs",
            "it's.rs",
            "$(touch ran).rs",
            "`touch ran`;touch ran.rs",
            "-n.rs",
            "a\\nb\".rs",
        ] {
            std::fs::write(src.join(name), name).unwrap();
            picked(&mut app, name);
            let (title, _, text) = paged(&app);
            assert_eq!(title, format!("rf-odd:{}/{name}", src.display()));
            assert_eq!(text.trim_end(), name);
        }
        assert!(!src.join("ran").exists(), "a shell there read a name");
        assert!(!scene.ssh.remote_dir().join("ran").exists());

        std::fs::create_dir(src.join("folder")).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(src.join("pipe"))
            .fork_status()
            .unwrap();
        assert!(made.success(), "premise: a pipe");
        std::os::unix::fs::symlink("nowhere", src.join("broken")).unwrap();
        std::os::unix::fs::symlink("a b.rs", src.join("link")).unwrap();
        for (path, why) in [
            ("./folder", "is a folder"),
            ("./pipe", "is a device, a pipe or a socket"),
            ("/dev/zero", "is a device, a pipe or a socket"),
            ("./broken", "is a link that leads nowhere"),
            ("a\u{1b}[2Jb.rs", "holds characters that don't show"),
            ("a\u{202e}b.rs", "holds characters that don't show"),
        ] {
            picked(&mut app, path);
            assert_nothing_opened(&app, why);
            let said = said(&app);
            assert!(!said.contains(['\u{1b}', '\u{202e}']), "{said:?}");
        }
        picked(&mut app, "./link");
        assert_eq!(paged(&app).2.trim_end(), "a b.rs", "a link is followed");

        let big = std::fs::File::create(src.join("big.log")).unwrap();
        std::io::Write::write_all(&mut &big, &b"a line\n".repeat(1_000_000)).unwrap();
        big.set_len(5 << 30).unwrap();
        picked(&mut app, "big.log");
        let (title, _, text) = paged(&app);
        assert!(title.contains("the first 5 MB"), "{title}");
        assert!(text.len() < 6 << 20, "{} bytes came", text.len());

        far_head(
            scene,
            "exec yes yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy",
        );
        picked(&mut app, "a b.rs");
        assert_nothing_opened(&app, "rf-odd sent more than was asked for");
        far_head(scene, "echo no such luck >&2; exit 1");
        picked(&mut app, "a b.rs");
        assert_nothing_opened(&app, "no such luck");
        scene.close(&mut app);
    });
}

/// A read that waits names its host, and `Esc` ends it, its `ssh` too, though
/// the host never answers. With the link lost, the keys say so.
#[test]
fn esc_ends_a_read_and_a_lost_link_is_said() {
    let Some(scene) = Scene::new("rf-esc") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("a.rs"), "one\n").unwrap();
        let held = scene.ssh.hold_far("head", "");
        fresh(&mut app);
        app.jump_to_pane_path("a.rs");
        assert!(
            app.state.cur().opening.is_some(),
            "nothing opens: {}",
            said(&app)
        );
        held.wait_began(|| scene.ssh.said());
        if let Some(opening) = app.state.cur_mut().opening.as_mut() {
            opening.shown = true;
        }
        let notice = app.folder_notice().expect("the prompt row says so");
        assert_eq!(notice, "opening (Esc gives up): a.rs on rf-esc");
        let esc = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.held_for_folder(&esc));
        assert_eq!(said(&app), "gave up opening a.rs on rf-esc");
        assert!(app.state.pane_focused(), "the pane lost the keys");
        // Why it ended, since its time limit would end it too.
        let mut ended = Vec::new();
        eventually("the read's ssh to end, the host still silent", || {
            ended = app.runtime.file_results.drain();
            !ended.is_empty()
        });
        let why = ended.iter().find_map(|(_, outcome)| match outcome {
            FileOutcome::FolderOpened { read, .. } => read.as_ref().err().cloned(),
            _ => None,
        });
        assert_eq!(why.as_deref(), Some("given up"));
        app.runtime.file_results.put_back(ended);
        app.apply_file_outcomes();
        assert!(app.view.project().pager.is_none());
        held.go();
        held.remove();

        scene.unreachable();
        picked(&mut app, "a.rs");
        assert_nothing_opened(&app, "no link to rf-esc now");
        scene.note_way(None, &[]);
        eventually("the tab to come back", || {
            stall::turn(&mut app);
            crate::remote::ssh::hosts().connected("rf-esc").is_some()
                && !tabs(&mut app).active().starting()
        });
        picked(&mut app, "a.rs");
        assert_eq!(paged(&app).2, "one\n");
        scene.close(&mut app);
    });
}

/// Put the focused column in `dir`.
fn lists(app: &mut App, dir: &std::path::Path) {
    app.state.cur_mut().listing = crate::fs::listing::Listing::read(dir).unwrap();
    app.state.rebuild_rows();
    app.state.flash = None;
    app.set_pane_focus(false);
}

/// With a `map`, the file here opens for the host's path, and one that is only
/// there still comes from there; `^a s` types the host's path for the file
/// here, and refuses one the map doesn't hold.
#[test]
fn a_map_opens_the_file_here_and_types_the_path_there() {
    let Some(scene) = Scene::new("rf-map") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        let root = scene.dir.path().canonicalize().unwrap();
        let (here, outside) = (root.join("here"), root.join("outside"));
        std::fs::create_dir(&here).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(src.join("a.rs"), "there\n").unwrap();
        std::fs::write(src.join("b.rs"), "only there\n").unwrap();
        std::fs::write(here.join("a.rs"), "here\nhere\n").unwrap();
        std::fs::write(outside.join("c.rs"), "").unwrap();
        let map = PathMap::new(vec![(src.display().to_string(), here.clone())]);
        (app.state.active_project_mut().config.remote.maps).insert("rf-map".into(), map);

        prints(&mut app, "a.rs:2");
        gf(&mut app, true);
        let pager = app.view.project().pager.as_ref();
        let pager = pager.unwrap_or_else(|| panic!("no pager: {}", said(&app)));
        assert_eq!(pager.source_path.as_deref(), Some(&*here.join("a.rs")));
        assert_eq!(pager.scroll, 1);
        picked(&mut app, "b.rs");
        assert_eq!(paged(&app).2, "only there\n");
        prints(&mut app, "b.rs:1");
        prints(&mut app, &format!("me@box {}/.. %", src.display()));
        gf(&mut app, true);
        assert_eq!(paged(&app).2, "only there\n", "an older file hid it");

        lists(&mut app, &here);
        let effects = app.send_selection_to_pane();
        let [
            Effect::SendToPane {
                input: PaneInput::Paths(paths),
                ..
            },
        ] = effects.as_slice()
        else {
            panic!("nothing typed: {effects:?}, {}", said(&app));
        };
        assert_eq!(paths[0].path, src.join("a.rs"));
        (app.state.active_project_mut().config.prompts).insert("look".into(), "see %".into());
        let effects = app.send_prompt("look");
        let [
            Effect::SendToPane {
                input: PaneInput::Prompt(text),
                ..
            },
        ] = effects.as_slice()
        else {
            panic!("no prompt typed: {effects:?}, {}", said(&app));
        };
        let there = format!("see {}/a.rs", src.display());
        assert_eq!(text.render(None), there);

        lists(&mut app, &outside);
        let effects = app.send_selection_to_pane();
        assert!(effects.is_empty(), "typed: {effects:?}");
        assert!(said(&app).contains("rf-map"), "{}", said(&app));
        scene.close(&mut app);
    });
}

/// Give the host's login shell a start-up file that runs `line`, and notes in
/// `~/started` that it did; empty, take it away.
fn start_up_file(scene: &Scene, line: &str) {
    let at = scene.ssh.remote_dir().join("start-up");
    if line.is_empty() {
        std::fs::remove_file(at).unwrap();
    } else {
        std::fs::write(at, format!(": > \"$HOME/started\"\n{line}\n")).unwrap();
    }
}

/// Presses a key that acts on a path.
type Press<'a> = &'a dyn Fn(&mut App);

/// A start-up file there that reads a line or two of its input takes none of
/// the paths asked about, and one that reads it all has nothing opened, for
/// each key: no file is ever shown under another's name.
#[test]
fn a_start_up_file_that_reads_its_input_never_has_one_file_shown_as_another() {
    let Some(scene) = Scene::with_a_start_up_file("rf-reads") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        for name in ["a", "b"] {
            std::fs::write(src.join(format!("{name}.rs")), format!("I am {name}\n")).unwrap();
        }
        prints(&mut app, "b.rs:1");
        prints(&mut app, "a.rs:1");
        let keys: [(&str, Press<'_>); 3] = [
            ("gf", &|app| gf(app, true)),
            ("^a u", &|app| picked(app, "a.rs")),
            ("J", &|app| jump(app, "rf-reads:~/src/a.rs")),
        ];
        let mut wrong = Vec::new();
        for (line, opens) in [
            ("read x", true),
            ("read x; read y", true),
            ("cat > /dev/null", false),
        ] {
            start_up_file(scene, line);
            for (key, press) in keys {
                press(&mut app);
                let started = std::fs::remove_file(scene.ssh.remote_dir().join("started"));
                assert!(started.is_ok(), "premise: {line:?} ran for {key}");
                let shown = app.view.project().pager.is_some().then(|| paged(&app));
                let right = match &shown {
                    Some((title, _, text)) => {
                        opens && title.ends_with("/src/a.rs") && text == "I am a\n"
                    }
                    None => !opens && said(&app).contains("start-up file"),
                };
                if !right {
                    wrong.push(format!("{line:?}, {key}: {shown:?}, {:?}", said(&app)));
                }
            }
        }
        start_up_file(scene, "");
        scene.close(&mut app);
        assert!(wrong.is_empty(), "{wrong:#?}");
    });
}

/// `gf` opens an older file when the newest can't be read there, and says so;
/// a folder it passes by, as in a shell's prompt, it doesn't mention.
#[test]
fn gf_says_which_newer_file_it_couldnt_read() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let Some(scene) = Scene::new("rf-newer") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("old.rs"), "old\n").unwrap();
        prints(&mut app, "old.rs:1");
        prints(&mut app, &format!("me@box {}/ %", src.display()));
        gf(&mut app, true);
        let quiet = |app: &App| {
            let pager = app.view.project().pager.as_ref();
            pager.and_then(|p| p.flash.clone()).unwrap_or_default()
        };
        assert_eq!(paged(&app).2, "old\n");
        assert_eq!(quiet(&app), "", "nothing newer was a file");

        std::fs::write(src.join("new.rs"), "new\n").unwrap();
        let shut = std::fs::Permissions::from_mode(0o0);
        std::fs::set_permissions(src.join("new.rs"), shut).unwrap();
        prints(&mut app, "new.rs:1");
        prints(&mut app, &format!("you@box {}/ %", src.display()));
        for open_at_line in [false, true] {
            gf(&mut app, open_at_line);
            assert_eq!(paged(&app).2, "old\n");
            let newer = format!("rf-newer:{}/new.rs", src.display());
            let why = quiet(&app);
            assert!(
                why.contains(&newer) && why.contains("can't be read"),
                "{why:?}"
            );
        }

        // The older one opened is this machine's, by the host's `map`.
        let here = scene.dir.path().canonicalize().unwrap().join("here");
        std::fs::create_dir(&here).unwrap();
        std::fs::write(here.join("old.rs"), "here\n").unwrap();
        let map = PathMap::new(vec![(src.display().to_string(), here)]);
        (app.state.active_project_mut().config.remote.maps).insert("rf-newer".into(), map);
        for list in ["elsewhere", "in its folder"] {
            gf(&mut app, true);
            assert_eq!(paged(&app).2, "here\n");
            let why = quiet(&app);
            assert!(
                why.contains("new.rs") && why.contains("can't be read"),
                "the list {list}: {why:?}"
            );
        }
        scene.close(&mut app);
    });
}

/// Once the program has ended no relative path can be placed, so `gf` opens an
/// older whole one, and says which newer path it passed by.
#[test]
fn gf_says_which_newer_path_it_couldnt_place() {
    let Some(scene) = Scene::new("rf-place") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("old.rs"), "old\n").unwrap();
        std::fs::write(src.join("new.rs"), "new\n").unwrap();
        prints(&mut app, "older/still.rs:1");
        prints(&mut app, &format!("{}/old.rs:1", src.display()));
        let quiet = |app: &App| {
            let pager = app.view.project().pager.as_ref();
            pager.and_then(|p| p.flash.clone()).unwrap_or_default()
        };
        gf(&mut app, true);
        assert_eq!(paged(&app).2, "old\n");
        assert_eq!(quiet(&app), "", "nothing newer was printed");

        prints(&mut app, "new.rs:1");
        gf(&mut app, true);
        assert_eq!(paged(&app).2, "new\n", "premise: the newest");
        app.set_pane_focus(true);
        type_into(&mut app, b"\x04");
        scene.all_ended();
        gf(&mut app, true);
        assert_eq!(paged(&app).2, "old\n");
        let why = quiet(&app);
        assert!(
            why.contains("new.rs") && why.contains("which folder"),
            "{why:?}"
        );

        // The older whole one is no file, so nothing opens.
        std::fs::remove_file(src.join("old.rs")).unwrap();
        for old in ["gone", "a folder"] {
            gf(&mut app, true);
            assert_nothing_opened(&app, "which folder");
            assert!(said(&app).contains("new.rs"), "{old}: {}", said(&app));
            if old == "gone" {
                std::fs::create_dir(src.join("old.rs")).unwrap();
            }
        }
        scene.close(&mut app);
    });
}

/// A large file shows as soon as it has come: not one line has its colours by
/// then, nor is its other side made. They come behind, as for a file here.
#[test]
fn a_large_file_shows_before_it_is_laid_out() {
    // Each is just over what is read behind.
    const TIMES: usize = 14_000;
    let Some(scene) = Scene::new("rf-large") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        let mut early = Vec::new();
        for (name, text) in [
            ("a.rs", "fn a() -> u8 { 1 }\n".repeat(TIMES)),
            ("a.md", "# A\n\nSome *words*.\n\n".repeat(TIMES)),
        ] {
            std::fs::write(src.join(name), &text).unwrap();
            picked(&mut app, name);
            let coloured = |app: &App| {
                let pager = app.view.project().pager.as_ref().expect("it opened");
                let lines = pager.lines.iter().chain(pager.alt_lines.iter().flatten());
                lines.filter(|line| line.spans.len() > 1).count()
            };
            assert!(paged(&app).2 == text, "{name}: not its text");
            early.push((name, coloured(&app)));
            eventually("it to be laid out", || {
                app.drain_file_loads();
                let pager = app.view.project().pager.as_ref().expect("it stays open");
                pager.loading.is_none()
            });
            assert!(coloured(&app) >= TIMES, "{name} has its colours");
            let pager = app.view.project().pager.as_ref().unwrap();
            assert_eq!(pager.markdown_rendered, name == "a.md");
        }
        assert_eq!(early, [("a.rs", 0), ("a.md", 0)], "lines laid out first");
        scene.close(&mut app);
    });
}

/// `gf` past a path that can't be shown, and so isn't asked for, says so as
/// `^a u` on it does: beside the older one it opens, or alone.
#[test]
fn gf_says_which_newer_path_it_wouldnt_ask_for() {
    let Some(scene) = Scene::new("rf-unshown") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("old.rs"), "old\n").unwrap();
        std::fs::write(src.join("new.rs"), "new\n").unwrap();
        prints(&mut app, "caf\u{fffd}.rs:1");
        gf(&mut app, true);
        assert_nothing_opened(&app, "holds characters that don't show");
        picked(&mut app, "caf\u{fffd}.rs");
        assert_nothing_opened(&app, "holds characters that don't show");

        let quiet = |app: &App| {
            let pager = app.view.project().pager.as_ref();
            pager.and_then(|p| p.flash.clone()).unwrap_or_default()
        };
        prints(&mut app, "old.rs:1");
        gf(&mut app, true);
        assert_eq!(paged(&app).2, "old\n");
        assert_eq!(quiet(&app), "", "nothing newer was printed");

        prints(&mut app, "caf\u{fffd}.rs:2");
        for open_at_line in [false, true] {
            gf(&mut app, open_at_line);
            assert_eq!(paged(&app).2, "old\n");
            let why = quiet(&app);
            assert!(
                why.contains("an older path") && why.contains("characters that don't show"),
                "{why:?}"
            );
        }
        prints(&mut app, "new.rs:1");
        gf(&mut app, true);
        assert_eq!(paged(&app).2, "new\n");
        assert_eq!(quiet(&app), "", "the newest opened");
        scene.close(&mut app);
    });
}

/// Of a file that can't be read and a path that isn't asked for, both newer
/// than the one that opens, `gf` names the newer.
#[test]
fn gf_says_the_newer_of_two_paths_it_passed_by() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let Some(scene) = Scene::new("rf-two") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        for name in ["old.rs", "shut.rs"] {
            std::fs::write(src.join(name), "old\n").unwrap();
        }
        let shut = std::fs::Permissions::from_mode(0o0);
        std::fs::set_permissions(src.join("shut.rs"), shut).unwrap();
        prints(&mut app, "old.rs:1");
        for (newer, said) in [
            ("caf\u{fffd}.rs:1", "characters that don't show"),
            ("shut.rs:1", "can't be read"),
        ] {
            prints(&mut app, newer);
            gf(&mut app, true);
            let pager = app.view.project().pager.as_ref().expect("old.rs opens");
            let why = pager.flash.clone().unwrap_or_default();
            assert!(why.contains(said), "{newer}: {why:?}");
        }
        app.clear_pager();
        scene.close(&mut app);
    });
}

/// The same with a folder printed after both, which is neither.
#[test]
fn a_folder_printed_last_hides_neither_path_gf_passed_by() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let Some(scene) = Scene::new("rf-after") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        for name in ["old.rs", "shut.rs"] {
            std::fs::write(src.join(name), "old\n").unwrap();
        }
        let shut = std::fs::Permissions::from_mode(0o0);
        std::fs::set_permissions(src.join("shut.rs"), shut).unwrap();
        prints(&mut app, "old.rs:1");
        prints(&mut app, "shut.rs:1");
        prints(&mut app, "caf\u{fffd}.rs:1");
        prints(&mut app, &format!("me@box {}/ %", src.display()));
        gf(&mut app, true);
        let pager = app.view.project().pager.as_ref().expect("old.rs opens");
        let why = pager.flash.clone().unwrap_or_default();
        assert!(why.contains("characters that don't show"), "{why:?}");
        scene.close(&mut app);
    });
}

/// A file of a production host's says so in its title, at any width; one of another
/// host's doesn't.
#[test]
fn a_production_hosts_file_says_so_in_its_title() {
    let Some(scene) = Scene::new("rf-prod") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        std::fs::write(src.join("a.rs"), "one\n").unwrap();
        // The pane's divider names the host too, so only the pager's title counts.
        let title = |app: &mut App, width: u16| {
            let buf = super::super::projects_attention::draw(app, width);
            let row = |y| {
                let cells = (0..width).map(|x| buf[(x, y)].symbol());
                cells.collect::<String>()
            };
            let rows: Vec<String> = (0..buf.area.height).map(row).collect();
            let titled = rows.iter().find(|row| row.contains("rf-prod:/"));
            let titled = titled.unwrap_or_else(|| panic!("no title: {rows:#?}"));
            titled.clone()
        };
        jump(&mut app, "rf-prod:a.rs");
        assert!(!title(&mut app, 160).contains(crate::ui::theme::PROD));
        let remote = &mut app.state.active_project_mut().config.remote;
        remote.production.insert("rf-prod".into());
        jump(&mut app, "rf-prod:a.rs");
        for width in [160, 80] {
            let title = title(&mut app, width);
            assert!(title.contains(crate::ui::theme::PROD), "{title:?}");
        }
        scene.close(&mut app);
    });
}
