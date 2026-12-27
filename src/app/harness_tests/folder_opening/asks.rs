//! The question before a copy or a move replaces a file (#2771): one for the whole of it,
//! before anything is written. Each goes by the keys, a real worker and the loop's drain.

use super::super::archive::mount_inline;
use super::*;

/// The files and links under `at`, each with what it holds and its inode, sorted.
fn all_in(at: &Path) -> Vec<(PathBuf, String, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let (mut found, mut folders) = (Vec::new(), vec![at.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let at = entry.unwrap().path();
            let there = std::fs::symlink_metadata(&at).unwrap();
            if there.is_dir() {
                folders.push(at.clone());
            }
            let text = if there.is_file() {
                std::fs::read_to_string(&at).unwrap()
            } else {
                String::new()
            };
            found.push((at, text, there.ino()));
        }
    }
    found.sort();
    found
}

fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

fn read(at: impl AsRef<Path>) -> String {
    std::fs::read_to_string(at).unwrap()
}

/// `here/notes`, and `to/notes` beside `here` that has two of its three files and one of
/// its own. The column shows `here`, the cursor on `notes`. What is at `to`.
fn two_of_one_name(on: &mut Loop) -> PathBuf {
    let to = on.here.parent().unwrap().join("to");
    for (at, text) in [("a.txt", "a"), ("deep/b.txt", "b"), ("c.txt", "c")] {
        write(&on.here.join("notes").join(at), &format!("new {text}"));
    }
    for (at, text) in [("a.txt", "a"), ("deep/b.txt", "b"), ("mine.txt", "mine")] {
        write(&to.join("notes").join(at), &format!("old {text}"));
    }
    on.app.state.refresh_listing();
    let notes = on.here.join("notes");
    on.on(&notes);
    to
}

fn question(on: &Loop) -> Option<String> {
    match &on.app.state.mode {
        Mode::Prompting(prompt) => Some(prompt.prefix.clone()),
        Mode::Normal => None,
    }
}

/// Take what lands until the copy asks or says that it is done or failed. What it asked.
fn asked(on: &mut Loop) -> Option<String> {
    crate::patience::until("a question or an end", Duration::from_millis(2), || {
        on.pass();
        question(on).is_some() || !on.said().is_empty()
    });
    question(on)
}

/// A frame shows what is up, and the user presses `code`.
fn answer(on: &mut Loop, code: KeyCode) {
    on.app.note_frame_drawn(on.app.runtime.inputs_handled);
    on.app.runtime.inputs_handled += 1;
    on.press(code);
}

/// Take what lands until something is said of it.
fn said(on: &mut Loop) -> String {
    crate::patience::until("its word", Duration::from_millis(2), || {
        on.pass();
        !on.said().is_empty()
    });
    on.said().to_owned()
}

/// Whether `asks` is a yes-or-no question that has each of `words`.
fn assert_asks(asks: Option<&str>, words: &[&str]) {
    let asks = asks.unwrap_or_else(|| panic!("it didn't ask: {words:?}"));
    assert!(asks.ends_with("[y/N] "), "{asks:?}");
    for word in words {
        assert!(asks.contains(word), "{word:?}: {asks:?}");
    }
}

#[test]
fn a_folder_onto_one_of_its_name_asks_once_and_says_how_many() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        let before = all_in(&to);
        on.keys("c../to\n");
        let asks = asked(on);
        assert_eq!(all_in(&to), before, "something was written before it asked");
        assert_asks(
            asks.as_deref(),
            &["copy to ", "to/notes?", "2 files there would be replaced"],
        );
        answer(on, KeyCode::Char('y'));
        assert!(said(on).contains("copied 1 item"), "{:?}", on.said());
        assert_eq!(question(on), None, "it asked again");
        for (at, text) in [
            ("a.txt", "new a"),
            ("deep/b.txt", "new b"),
            ("c.txt", "new c"),
            ("mine.txt", "old mine"),
        ] {
            assert_eq!(read(to.join("notes").join(at)), text);
        }
    });
}

#[test]
fn any_answer_but_y_changes_nothing() {
    for code in [
        KeyCode::Char('n'),
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Char('q'),
    ] {
        for way in ["c", "M"] {
            with_loop(|on| {
                let to = two_of_one_name(on);
                write(&to.join("z.txt"), "old z");
                let z = on.here.join("z.txt");
                on.on(&z);
                on.keys("t");
                let before = (all_in(&to), all_in(&on.here));
                on.keys(&format!("{way}../to\n"));
                assert_asks(asked(on).as_deref(), &["z.txt there would be replaced"]);
                answer(on, code);
                assert!(!on.said().is_empty(), "{way} {code:?}: nothing is said");
                assert_eq!((all_in(&to), all_in(&on.here)), before, "{way} {code:?}");
                let picks: Vec<_> = on.app.state.cur().picks.iter().cloned().collect();
                assert_eq!(picks, [z], "{way} {code:?}: its picks");
            });
        }
    }
}

#[test]
fn nothing_to_replace_is_joined_with_no_question() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        for at in ["a.txt", "deep/b.txt"] {
            std::fs::remove_file(to.join("notes").join(at)).unwrap();
        }
        on.keys("c../to\n");
        assert_eq!(asked(on), None);
        assert!(on.said().contains("copied 1 item"), "{:?}", on.said());
        assert_eq!(read(to.join("notes/deep/b.txt")), "new b");
        assert_eq!(read(to.join("notes/mine.txt")), "old mine");
    });
}

#[test]
fn several_in_one_copy_are_one_question_with_the_total() {
    for way in ["../to", "../to/%", "../to/%.bak"] {
        with_loop(|on| {
            let to = two_of_one_name(on);
            write(&on.here.join("other/d.txt"), "new d");
            // `%.bak` goes into a folder that has that name.
            for at in match way {
                "../to/%.bak" => [
                    "notes.bak/notes/a.txt",
                    "notes.bak/notes/c.txt",
                    "other.bak/other/d.txt",
                ],
                _ => ["notes/a.txt", "notes/c.txt", "other/d.txt"],
            } {
                write(&to.join(at), "old");
            }
            if way == "../to/%" {
                // As above: into the folder of its name.
                for name in ["notes", "other"] {
                    std::fs::rename(to.join(name), to.join("was")).unwrap();
                    std::fs::create_dir(to.join(name)).unwrap();
                    std::fs::rename(to.join("was"), to.join(name).join(name)).unwrap();
                }
            }
            on.app.state.refresh_listing();
            for name in ["notes", "other"] {
                let at = on.here.join(name);
                on.on(&at);
                on.keys("t");
            }
            on.keys(&format!("c{way}\n"));
            let asks = asked(on);
            let n = if way == "../to/%.bak" { 3 } else { 4 };
            assert_asks(
                asks.as_deref(),
                &[&format!("{n} files"), "would be replaced"],
            );
            answer(on, KeyCode::Char('y'));
            assert!(said(on).contains("copied 2 item"), "{way}: {:?}", on.said());
            assert_eq!(question(on), None, "{way}: it asked again");
            let old = all_in(&to).into_iter().filter(|(_, text, _)| text == "old");
            assert_eq!(old.count(), 0, "{way}");
        });
    }
}

#[test]
fn one_file_is_named_for_a_copy_and_for_a_move() {
    for (way, verb) in [("c", "copy to "), ("M", "move to ")] {
        with_loop(|on| {
            let to = on.other();
            write(&to.join("z.txt"), "old z");
            let z = on.here.join("z.txt");
            on.on(&z);
            on.keys(&format!("{way}../other\n"));
            assert_asks(
                asked(on).as_deref(),
                &[verb, "other? z.txt there would be replaced"],
            );
            assert_eq!(read(to.join("z.txt")), "old z");
            answer(on, KeyCode::Char('y'));
            said(on);
            assert_eq!(read(to.join("z.txt")), "text\n", "{way}");
            assert_eq!(z.exists(), way == "c", "{way}");
        });
    }
}

/// A rename puts a file in the place of the link itself, so that is named too.
#[test]
fn a_move_over_a_link_asks() {
    with_loop(|on| {
        let link = on.other().join("z.txt");
        std::os::unix::fs::symlink("o.txt", &link).unwrap();
        let z = on.here.join("z.txt");
        on.on(&z);
        on.keys("M../other\n");
        assert_asks(asked(on).as_deref(), &["z.txt there would be replaced"]);
        answer(on, KeyCode::Char('n'));
        assert!(link.is_symlink() && z.exists());
    });
}

/// `y` typed right after the copy, before a frame has shown what it asks.
#[test]
fn what_is_typed_before_the_question_is_drawn_is_no_answer() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        let before = all_in(&to);
        on.keys("c../to\n");
        asked(on);
        on.keys("y");
        assert!(question(on).is_some(), "it went: {:?}", on.said());
        assert_eq!(all_in(&to), before);
        answer(on, KeyCode::Char('y'));
        said(on);
        assert_eq!(read(to.join("notes/a.txt")), "new a");
    });
}

/// A file that comes while the question is up, and one that changes: neither was asked
/// about. They stay, the rest is replaced, and both are named.
#[test]
fn a_yes_is_for_what_was_there_as_it_asked() {
    for way in ["c", "M"] {
        with_loop(|on| {
            let to = on.other();
            for name in ["a.txt", "b.txt", "z.txt"] {
                write(&on.here.join(name), &format!("new {name}"));
            }
            for name in ["a.txt", "z.txt"] {
                write(&to.join(name), "old");
            }
            on.app.state.refresh_listing();
            for name in ["a.txt", "b.txt", "z.txt"] {
                let at = on.here.join(name);
                on.on(&at);
                on.keys("t");
            }
            on.keys(&format!("{way}../other\n"));
            assert_asks(asked(on).as_deref(), &["2 files there would be replaced"]);
            write(&to.join("b.txt"), "theirs");
            write(&to.join("z.txt"), "changed since");
            answer(on, KeyCode::Char('y'));
            let said = said(on);
            for word in ["2 not ", "b.txt", "z.txt"] {
                assert!(said.contains(word), "{way}, {word}: {said:?}");
            }
            assert_eq!(read(to.join("a.txt")), "new a.txt", "{way}");
            assert_eq!(read(to.join("b.txt")), "theirs", "{way}");
            assert_eq!(read(to.join("z.txt")), "changed since", "{way}");
            assert_eq!(read(on.here.join("b.txt")), "new b.txt", "{way}");
            assert_eq!(on.app.state.cur().picks.len(), 2, "{way}: {said:?}");
        });
    }
}

/// A `pkg.zip` in the project's folder with `src/main.rs` and others, open.
fn open_zip(on: &mut Loop) -> PathBuf {
    let root = on.here.parent().unwrap().to_path_buf();
    let zip = on.here.join("pkg.zip");
    super::super::archive::build_zip(&zip);
    mount_inline(&mut on.app, &zip, &root.join("state/staging"));
    zip
}

#[test]
fn a_folder_out_of_an_archive_asks_too() {
    with_loop(|on| {
        let to = on.other();
        write(&to.join("src/main.rs"), "old");
        write(&to.join("src/deep/mod.rs"), "old");
        let before = all_in(&to);
        let zip = open_zip(on);
        on.app.state.focus_on_path(&zip.join("src"));
        let to_type = format!("c{}\n", to.display());
        on.keys(&to_type);
        let asks = asked(on);
        assert_eq!(all_in(&to), before, "something was written before it asked");
        assert_asks(asks.as_deref(), &["other/src? 2 files there would be"]);
        answer(on, KeyCode::Char('n'));
        assert_eq!(all_in(&to), before);
        on.keys(&to_type);
        asked(on);
        answer(on, KeyCode::Char('y'));
        said(on);
        assert_eq!(read(to.join("src/main.rs")), "fn main() {}\n");
    });
}

#[test]
fn a_file_brought_in_over_a_member_asks_and_a_no_leaves_no_change() {
    with_loop(|on| {
        let zip = open_zip(on);
        let here = on.here.clone();
        on.app.state.chdir(&here).unwrap();
        write(&here.join("README.md"), "mine\n");
        on.app.state.refresh_listing();
        on.on(&here.join("README.md"));
        let pending = |on: &Loop| {
            on.app
                .state
                .mounts
                .get(&zip)
                .unwrap()
                .journal
                .is_replaced("README.md")
        };
        on.keys("cpkg.zip\n");
        let asks = asked(on);
        assert!(!pending(on), "it is replaced before it asked");
        assert_asks(
            asks.as_deref(),
            &["copy to ", "pkg.zip? README.md there would be replaced"],
        );
        answer(on, KeyCode::Esc);
        assert!(!pending(on));
        on.keys("cpkg.zip\n");
        asked(on);
        answer(on, KeyCode::Char('y'));
        said(on);
        assert!(pending(on), "{:?}", on.said());
    });
}

/// The user went on to another project: its question waits for them to come back.
#[test]
fn a_question_waits_for_its_project_to_be_in_view() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        let home = on.app.state.active;
        let elsewhere = on.app.add_test_project(&on.other());
        on.keys("c../to\n");
        on.app.switch_project(elsewhere);
        on.app.state.flash = None;
        assert_eq!(asked(on), None, "it asked in another project");
        on.app.switch_project(home);
        on.app.state.flash = None;
        assert_asks(asked(on).as_deref(), &["2 files there"]);
        answer(on, KeyCode::Char('y'));
        said(on);
        assert_eq!(read(to.join("notes/a.txt")), "new a");
    });
}

/// A prompt the user opened meanwhile stays theirs, and the question comes after it.
#[test]
fn a_question_waits_for_the_prompt_that_is_open() {
    with_loop(|on| {
        two_of_one_name(on);
        on.keys("c../to\n:");
        crate::patience::until("the count", Duration::from_millis(2), || {
            on.app
                .runtime
                .file_results
                .any(|(_, outcome)| !outcome.changes_nothing())
        });
        on.pass();
        assert_eq!(question(on).as_deref(), Some(":"));
        on.press(KeyCode::Esc);
        on.app.state.flash = None;
        assert_asks(asked(on).as_deref(), &["2 files there"]);
    });
}
