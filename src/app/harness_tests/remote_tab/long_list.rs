//! `L` and the file type in a folder of a host (#2182): what they show is what
//! the same key shows of the same files here, by the host's name, and nothing
//! there changes. The host is this machine, so the two can be compared whole.

use crossterm::event::KeyCode;

use super::column::{Column, with_column};
use super::files::paged;
use super::*;

/// The pager's title and text once what fills it has ended.
fn filled(on: &mut Column) -> (String, String) {
    let mut patience = crate::patience::Patience::new("the tree of sizes to be whole");
    loop {
        on.app.drain_pager_stream();
        let pager = on.app.view.project().pager.as_ref();
        let pager = pager.unwrap_or_else(|| panic!("no pager: {}", on.said()));
        if !pager.streaming {
            let (title, _, text) = paged(&on.app);
            return (title, text);
        }
        patience.tick(|| on.scene.ssh.said());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The lines `L` shows here for `names` of the host's folder.
fn here(on: &Column, names: &[&str]) -> Vec<String> {
    let paths: Vec<PathBuf> = names.iter().map(|name| on.srv.join(name)).collect();
    let paths: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    crate::fs::long_listing::format_long_listing(&paths)
}

fn on_host(on: &Column) -> (String, bool) {
    let pager = on.app.view.project().pager.as_ref().expect("a pager");
    let far = pager.far.as_ref().expect("its host is known");
    (far.host.clone(), far.production)
}

/// A file, a link and, with every row filtered out, the whole folder: the table
/// is the one `L` shows for them here.
#[test]
fn l_there_shows_the_table_it_shows_here() {
    with_column("fl-table", |on| {
        // A first look at where a link leads sets when it was last read, which the
        // table shows; on Linux a later look leaves that as it is.
        here(on, &["link"]);
        on.far();
        for (name, keys) in [("a.rs", "L"), ("link", "L"), ("b.txt", ":longlist\n")] {
            on.on(name);
            on.go(keys);
            let (title, _, text) = paged(&on.app);
            assert_eq!(title, format!("long listing: {}", on.named("srv")));
            assert_eq!(text.lines().collect::<Vec<_>>(), here(on, &[name]));
            assert_eq!(on_host(on), ("fl-table".into(), false));
            on.app.clear_pager();
        }
        on.go("=*.none\n");
        assert_eq!(on.rows(), [] as [String; 0]);
        on.go("L");
        let names = ["sub", "a.rs", "b.txt", "link"];
        let mut wanted = here(on, &names);
        let (_, _, text) = paged(&on.app);
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        assert_eq!(lines[0], wanted[0], "the header leads");
        lines.sort();
        wanted.sort();
        assert_eq!(lines, wanted);
    });
}

/// `L` on a folder there: the tree of sizes that a folder here has, open and
/// closed by the same keys.
#[test]
fn l_on_a_folder_there_shows_its_tree_of_sizes() {
    with_column("fl-tree", |on| {
        std::fs::create_dir_all(on.srv.join("sub/deep/er")).unwrap();
        std::fs::write(on.srv.join("sub/deep/er/big"), vec![1; 70_000]).unwrap();
        // No two are as large: which of those shows is up to the order of the walk.
        for n in 0..30 {
            let of_its_size = vec![1; 4096 * (30 - n)];
            std::fs::write(on.srv.join(format!("sub/deep/n{n:02}")), of_its_size).unwrap();
        }
        on.app.open_disk_tree(on.srv.join("sub"));
        let label = crate::paths::display_tilde(&on.srv.join("sub"));
        // The folder's own row has when it was last read, which a count changes.
        let but_its_row = |text: &str| {
            let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
            let row = lines.remove(1);
            assert!(row.starts_with("sub/") && row.contains("drwx"), "{text}");
            lines
        };
        let (local_title, local) = filled(on);
        on.app.clear_pager();

        on.far();
        on.on("sub/");
        on.go("L");
        let (title, text) = filled(on);
        assert_eq!(title, local_title.replace(&label, &on.named("srv/sub")));
        let local = local.replace(&label, &on.named("srv/sub"));
        assert_eq!(but_its_row(&text), but_its_row(&local));
        assert_eq!(on_host(on), ("fl-tree".into(), false));
        assert!(!text.contains("big") && text.contains("more"), "{text}");
        on.keys("zR");
        assert!(filled(on).1.contains("big"), "zR opens every level");
        on.keys("zM");
        let closed = filled(on).1;
        assert!(!closed.contains("n00") && closed.contains("deep/"));
    });
}

/// A tree that isn't of all there is says so, in its title and under the folder's
/// row. Fold keys pressed while the host counts change nothing, and sizes that
/// can't be are no tree.
#[test]
fn a_tree_cut_short_says_so_and_one_that_cannot_be_is_none() {
    use crate::fs::disk_tree::{Part, PartKind, Usage};
    use crate::remote::far_tell::{Cut, Sizes};
    const fn used(apparent: u64, files: u64) -> Usage {
        Usage {
            apparent,
            disk: apparent,
            files,
        }
    }
    const DIR: PartKind = PartKind::Dir {
        own: used(0, 0),
        more: 0,
    };
    let part = |parent, name: &str, total, kind| Part {
        parent,
        name: name.into(),
        total,
        kind,
    };
    let sizes = move |file: u64| Sizes {
        row: Err("not read".into()),
        cut: Cut::Time,
        unreadable: 0,
        whole: false,
        parts: vec![
            part(0, "", used(9, 1), DIR),
            part(0, "one", used(9, 1), DIR),
            part(1, "two", used(9, 1), DIR),
            part(2, "three", used(file, 1), PartKind::File),
        ],
    };
    with_column("fl-cut", |on| {
        on.far();
        let path = on.srv.join("sub");
        let (go, goes) = std::sync::mpsc::channel::<()>();
        on.app
            .fill_far_tree("fl-cut".into(), &path, move |_, _, _, hear| {
                hear(5);
                let _ = goes.recv();
                Ok(sizes(9))
            });
        eventually("the count so far to show", || {
            on.app.drain_pager_stream();
            let pager = on.app.view.project().pager.as_ref();
            pager.is_some_and(|pager| pager.title.contains("5 files"))
        });
        on.keys("zrza");
        go.send(()).unwrap();
        let (title, text) = filled(on);
        assert!(title.contains("(cut short)"), "{title}");
        assert!(text.contains("Cut short after 60 s"), "{text}");
        assert!(text.contains("only what they add up to"), "{text}");
        assert!(text.contains("two/"), "two levels show: {text}");
        assert!(!text.contains("three"), "and no more: {text}");
        on.app.clear_pager();

        on.app
            .fill_far_tree("fl-cut".into(), &path, move |_, _, _, _| Ok(sizes(10)));
        eventually("the lie to be refused", || {
            on.app.drain_pager_stream();
            on.said().contains("sizes that can't be")
        });
        assert!(on.app.view.project().pager.is_none());
    });
}

/// The file type of one is said by its whole name there, that of several is
/// listed, as here.
#[test]
fn the_file_type_there_is_the_one_told_here() {
    with_column("fl-type", |on| {
        std::fs::write(on.srv.join("p"), b"\x89PNG\r\n\x1a\n\0\0").unwrap();
        on.far();
        let told = |on: &Column, name: &str| crate::fs::ops::file_type_label(&on.srv.join(name));
        for name in ["a.rs", "p", "link", "sub/"] {
            on.on(name);
            on.go(":filetype\n");
            let name = name.trim_end_matches('/');
            let named = on.named(&format!("srv/{name}"));
            assert_eq!(on.said(), format!("{named}: {}", told(on, name)));
            assert!(on.app.view.project().pager.is_none());
        }
    });
}

/// `Esc` ends the wait for either, and what it began on the host; a link that
/// is gone is said, and none is made for a key.
#[test]
fn a_slow_or_lost_host_gives_no_listing() {
    with_column("fl-slow", |on| {
        on.far();
        for name in ["a.rs", "sub/"] {
            let held = on.scene.ssh.hold_far("id", "");
            on.on(name);
            on.app.state.flash = None;
            on.keys("L");
            held.wait_began(|| on.scene.ssh.said());
            if name == "sub/" {
                let pager = on.app.view.project().pager.as_ref();
                let title = pager.expect("the tree's pager waits").title.clone();
                assert!(title.contains(&on.named("srv/sub")), "{title}");
                assert!(title.contains("scanning"), "{title}");
            }
            on.press(KeyCode::Esc);
            assert!(on.app.view.project().pager.is_none(), "{name}");
            on.app.drain_pager_stream();
            // Nothing lets the host go on: the wait here has to end by itself.
            eventually("the wait for the host to end", || {
                on.app.runtime.cooking.count() == 0
            });
            assert!(on.app.view.project().pager.is_none(), "{name}");
            held.go();
            held.remove();
            on.app.land_open_folders();
            assert_eq!(on.title(), on.named("srv"));
        }

        crate::remote::ssh::hosts().end(on.scene.name);
        for (name, keys) in [("a.rs", "L"), ("sub/", "L"), ("a.rs", ":filetype\n")] {
            on.on(name);
            on.go(keys);
            eventually("the key to say why", || {
                on.app.drain_pager_stream();
                on.said().contains(":remote connect fl-slow")
            });
            assert!(on.app.view.project().pager.is_none(), "{name} {keys}");
        }
        assert!(crate::remote::ssh::hosts().connected("fl-slow").is_none());
    });
}

/// `Esc` on a tree that the host still counts lets go of what the count is held by,
/// which ends its `ssh` (`remote::files`).
#[test]
fn esc_gives_up_the_count_of_a_tree() {
    with_column("fl-esc", |on| {
        on.far();
        let (gone, is_gone) = std::sync::mpsc::channel();
        on.app.fill_far_tree(
            "fl-esc".into(),
            &on.srv.join("sub"),
            move |_, _, still, _| {
                while still.strong_count() > 0 {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let _ = gone.send(());
                anyhow::bail!("cancelled")
            },
        );
        assert!(is_gone.try_recv().is_err(), "premise: it is wanted");
        on.press(KeyCode::Esc);
        assert!(on.app.view.project().pager.is_none());
        on.app.drain_pager_stream();
        eventually("the count to be given up", || is_gone.try_recv().is_ok());
    });
}

/// Once nobody wants an answer, what the program there prints fails to be written.
/// That is what ends spyc's own there (`remote::far_tell`).
#[test]
fn what_runs_there_hears_that_nobody_waits() {
    use crate::remote::far_tell::{Question, What, ask_by};
    with_column("fl-ends", |on| {
        on.far();
        let (link, _) = crate::remote::ssh::hosts()
            .connected("fl-ends")
            .expect("connected");
        let dir = on.scene.dir.path().join("told");
        std::fs::create_dir(&dir).unwrap();
        let script = crate::test_programs::prints_until_unread(&dir);
        let question = Question {
            what: What::Sizes,
            folder: on.srv.clone(),
            names: vec!["sub".into()],
        };
        let wanted = std::sync::Arc::new(());
        let still = std::sync::Arc::downgrade(&wanted);
        std::thread::scope(|s| {
            let asked = s.spawn(|| {
                ask_by(
                    &link,
                    &script,
                    "m",
                    "fl-ends",
                    &question,
                    &still,
                    &mut |_| (),
                )
            });
            eventually("the program there to print", || dir.join("began").exists());
            assert!(!dir.join("unread").exists(), "premise: it is read");
            drop(wanted);
            assert!(asked.join().unwrap().is_err());
            eventually("what it prints to fail", || dir.join("unread").exists());
        });
    });
}

/// A name, and what a link leads to, are the host's to choose: each stays on its
/// row and none does anything to the terminal. A gone file is said to be.
#[test]
fn a_hostile_name_does_nothing_in_a_listing() {
    with_column("fl-names", |on| {
        let odd = "a\u{1b}[2J\nb";
        std::fs::write(on.srv.join(odd), "").unwrap();
        std::fs::create_dir(on.srv.join("d\u{1b}]0;x\u{7}")).unwrap();
        std::fs::write(on.srv.join("d\u{1b}]0;x\u{7}").join(odd), "x").unwrap();
        std::os::unix::fs::symlink("to\u{1b}[2J\nthere", on.srv.join("odd-link")).unwrap();
        on.far();
        std::fs::remove_file(on.srv.join("b.txt")).unwrap();
        for at in 0..on.rows().len() {
            for keys in ["L", ":filetype\n"] {
                on.app.clear_pager();
                on.app.state.cur_mut().cursor.index = at;
                on.go(keys);
                let shown = if on.app.view.project().pager.is_some() {
                    let (title, text) = filled(on);
                    let lines = text.lines().count();
                    let table = title.starts_with("long listing");
                    assert!(!table || lines <= 2, "a name took a row: {text}");
                    title + &text.replace('\n', "")
                } else {
                    on.said()
                };
                assert!(!shown.is_empty(), "{keys:?} showed nothing");
                assert!(!shown.contains(|c: char| c.is_control()), "{shown:?}");
                if on.under() == "b.txt" {
                    assert!(shown.contains("No such file"), "{shown}");
                }
            }
        }
    });
}

/// In the views nothing opens or edits a file, and a production host is marked.
#[test]
fn the_views_only_read_and_mark_a_production_host() {
    with_column("fl-keys", |on| {
        on.far();
        let remote = &mut on.app.state.active_project_mut().config.remote;
        remote.production.insert("fl-keys".into());
        let was = std::fs::read_dir(&on.srv).unwrap().count();
        for name in ["a.rs", "sub/"] {
            on.on(name);
            on.go("L");
            filled(on);
            assert_eq!(on_host(on), ("fl-keys".into(), true));
            for key in ['v', 'p'] {
                let effects = on.app.handle_key(super::super::key(key)).unwrap();
                assert!(effects.is_empty(), "{name} {key}: {effects:?}");
                let pager = on.app.view.project().pager.as_ref().expect("still open");
                let said = pager.flash.clone().unwrap_or_default();
                assert!(said.contains("on fl-keys"), "{key} said {said:?}");
                assert!(!said.contains("`s`"), "`s` is refused here: {said}");
            }
            for key in ["R", "dd", "x", "D", "M"] {
                on.keys(key);
            }
            assert!(matches!(on.app.state.mode, Mode::Normal), "{name} asks");
            on.app.clear_pager();
            on.keys("\u{1b}");
        }
        assert_eq!(std::fs::read_dir(&on.srv).unwrap().count(), was);
    });
}

/// Every key, alone and with Ctrl, in a view of a host's: none asks for a program, a
/// file or a change, here or there. `s` is refused with the list on the host.
#[test]
fn no_key_in_the_views_reaches_a_file() {
    use crate::remote::far_tell::{Cut, Sizes};
    use crossterm::event::{KeyEvent, KeyModifiers};
    with_column("fl-every", |on| {
        on.far();
        let sub = on.srv.join("sub");
        let was = std::fs::read_dir(&on.here).unwrap().count();
        let mut tree = crate::fs::disk_tree::DiskTree::new(sub.clone(), String::new());
        tree.unreadable = 1;
        let parts = tree.parts(1).0;
        let mut asked: Vec<String> = Vec::new();
        let keys = (' '..='~').map(KeyCode::Char);
        for code in keys.chain([KeyCode::Enter, KeyCode::Tab, KeyCode::Delete]) {
            for held in [KeyModifiers::NONE, KeyModifiers::CONTROL] {
                on.app.clear_pager();
                let sizes = Sizes {
                    row: Err("not read".into()),
                    cut: Cut::No,
                    unreadable: 1,
                    whole: true,
                    parts: parts.clone(),
                };
                let ask = move |_: &str,
                                _: &Path,
                                _: &std::sync::Weak<()>,
                                _: &mut dyn FnMut(u64)| Ok(sizes);
                on.app.fill_far_tree("fl-every".into(), &sub, ask);
                filled(on);
                for effect in on.app.handle_key(KeyEvent::new(code, held)).unwrap() {
                    match effect {
                        Effect::CopyToClipboard { .. }
                        | Effect::CopyToPagerClipboard { .. }
                        | Effect::SaveLearned(_) => {}
                        Effect::SavePagerOutput { .. } => {
                            on.run(vec![effect]);
                            let pager = on.app.view.project().pager.as_ref();
                            let said = pager.and_then(|pager| pager.flash.clone());
                            let said = said.unwrap_or_default();
                            assert!(said.contains("can't save"), "{said:?}");
                        }
                        other => asked.push(format!("{held:?} {code:?}: {other:?}")),
                    }
                }
            }
        }
        assert!(asked.is_empty(), "{asked:#?}");
        assert_eq!(std::fs::read_dir(&on.here).unwrap().count(), was);
    });
}

/// An answer that comes late opens nothing over another project, once its list is
/// closed, after `Esc` or once its host is disconnected.
#[test]
fn a_late_listing_opens_over_nothing() {
    with_column("fl-late", |on| {
        on.far();
        let held = on.scene.ssh.hold_far_back("id");
        on.on("a.rs");
        on.keys("L");
        held.wait_began(|| on.scene.ssh.said());
        on.keys("L");
        on.press(KeyCode::Esc);
        on.keys("j");
        held.go();
        held.remove();
        eventually("the look to end", || on.app.runtime.cooking.count() == 0);
        on.app.land_open_folders();
        assert!(on.app.view.project().pager.is_none());
        assert_eq!(on.title(), on.named("srv"));

        let two = on.scene.dir.path().join("two");
        std::fs::create_dir_all(&two).unwrap();
        let one = on.app.state.active;
        let two = on.app.add_test_project(&two);
        for (name, waits) in [("a.rs", None), ("sub/", Some("tree"))] {
            on.app.switch_project(one);
            on.on(name);
            let held = on.scene.ssh.hold_far_back("id");
            on.keys("L");
            held.wait_began(|| on.scene.ssh.said());
            on.app.switch_project(two);
            held.go();
            held.remove();
            eventually("the look to end", || on.app.runtime.cooking.count() == 0);
            on.app.land_open_folders();
            on.app.drain_pager_stream();
            assert!(on.app.view.project().pager.is_none(), "{name} opened");
            on.app.switch_project(one);
            let title = on.app.view.project().pager.as_ref();
            let title = title.map(|pager| pager.title.clone());
            assert_eq!(title.is_some(), waits.is_some(), "{title:?}");
            if waits.is_some() {
                assert!(
                    filled(on).1.contains("inner.txt"),
                    "it is there on the way back"
                );
                on.app.clear_pager();
            }
        }

        // Keys typed at the list wait for the answer, so neither is typed here.
        for (closes, says) in [(true, ""), (false, "disconnected")] {
            let here = on.here.clone();
            on.app.open_second_commander_at(&here);
            on.app.vsplit_focus(crate::app::state::Side::Right);
            on.far();
            on.on("a.rs");
            let held = on.scene.ssh.hold_far_back("id");
            on.keys("L");
            held.wait_began(|| on.scene.ssh.said());
            if closes {
                let close = crate::keymap::Action::CloseSecondCommander;
                on.app.apply(&close).unwrap();
            } else {
                let then = on.app.dispatch_command("remote disconnect fl-late");
                on.run(then);
            }
            held.go();
            held.remove();
            eventually("the look to end", || on.app.runtime.cooking.count() == 0);
            on.app.land_open_folders();
            assert!(on.app.view.project().pager.is_none(), "{says:?}");
            assert!(on.said().contains(says), "{says:?}: {}", on.said());
        }
    });
}
