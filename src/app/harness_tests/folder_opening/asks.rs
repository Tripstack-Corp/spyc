//! The question before a copy or a move replaces a file (#2771): one for the whole of it,
//! before anything is written. Each goes by the keys, a real worker and the loop's drain.

use super::super::archive::mount_inline;
use super::*;
use crate::app::file_ops::FileOutcome;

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
        // The first is the line editor's.
        on.press(KeyCode::Esc);
        assert_eq!(question(on).as_deref(), Some(":"));
        on.press(KeyCode::Esc);
        on.app.state.flash = None;
        assert_asks(asked(on).as_deref(), &["2 files there"]);
    });
}

/// The count runs on a worker, and shows once it is slow. `Esc` or `^c` ends it at once,
/// though the disk doesn't answer, and what it finds later changes nothing.
#[test]
fn a_slow_count_shows_and_is_stopped() {
    for ctrl in [false, true] {
        with_loop(|on| {
            let to = two_of_one_name(on);
            on.keys("t");
            let before = all_in(&to);
            let slow = ReadWatch::holding(&on.here.join("notes"));
            let reads = crate::reads_here::reads_of(|| on.keys("c../to\n"));
            assert_eq!(reads, 0, "it was counted on the loop");
            slow.until_held();
            assert!(!drawn(&mut on.app).contains("counting"), "at once");
            on.app.view.cooking_frame = Some(0);
            assert!(drawn(&mut on.app).contains("counting (Esc stops it)"));
            on.app.view.cooking_frame = None;

            if ctrl {
                on.ctrl('c');
            } else {
                on.press(KeyCode::Esc);
            }
            assert_eq!(on.said(), "stopped: nothing copied");
            assert_eq!(on.app.files_cut_short(), None, "it cooks no more");
            let picks: Vec<_> = on.app.state.cur().picks.iter().cloned().collect();
            assert_eq!(picks, [on.here.join("notes")]);

            slow.let_go();
            let results = &mut on.app.runtime.file_results;
            crate::patience::until("the worker's end", Duration::from_millis(1), || {
                results.any(|(_, outcome)| matches!(outcome, FileOutcome::NotBegun))
            });
            on.pass();
            assert_eq!(question(on), None);
            assert_eq!(all_in(&to), before);
        });
    }
}

/// `Esc` typed in the pane or at a prompt is theirs, and the count goes on.
#[test]
fn an_esc_that_is_a_prompts_stops_no_count() {
    with_loop(|on| {
        two_of_one_name(on);
        let slow = ReadWatch::holding(&on.here.join("notes"));
        on.keys("c../to\n");
        slow.until_held();
        on.keys(":");
        on.press(KeyCode::Esc);
        on.press(KeyCode::Esc);
        assert_eq!(question(on), None);
        slow.let_go();
        assert_asks(asked(on).as_deref(), &["2 files there"]);
    });
}

/// A question that waits as its project closes is said, and nothing is copied.
#[test]
fn a_question_of_a_project_that_closes_is_a_no() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        let before = all_in(&to);
        let home = on.app.state.active;
        let elsewhere = on.app.add_test_project(&on.other());
        on.keys("c../to\n");
        on.app.switch_project(elsewhere);
        on.app.state.flash = None;
        assert_eq!(asked(on), None);
        on.app.remove_test_project(home);
        on.app.state.flash = None;
        let said = said(on);
        assert!(said.contains("wasn't begun"), "{said:?}");
        assert_eq!(all_in(&to), before);
    });
}

/// Two copies that would each replace files ask one after the other.
#[test]
fn each_copy_has_a_question_of_its_own() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        write(&to.join("z.txt"), "old z");
        on.keys("c../to\n");
        let z = on.here.join("z.txt");
        on.on(&z);
        // The first may ask between the keys, which would then answer it.
        let copy = crate::app::file_ops::FileOp::Copy {
            paths: vec![z],
            dest: to.clone(),
        };
        on.run(vec![Effect::FileOp(copy)]);
        let mut asks = Vec::new();
        for _ in 0..2 {
            asks.extend(asked(on));
            answer(on, KeyCode::Char('y'));
            on.app.state.flash = None;
        }
        assert_eq!(asks.len(), 2, "{asks:?}");
        for what in ["2 files there", "z.txt there"] {
            assert!(asks.iter().any(|asks| asks.contains(what)), "{asks:?}");
        }
        crate::patience::until("both", Duration::from_millis(2), || {
            on.pass();
            read(to.join("z.txt")) == "text\n" && read(to.join("notes/a.txt")) == "new a"
        });
    });
}

/// The file at a member's place in the archive is another by the time of the yes.
#[test]
fn a_yes_for_a_member_isnt_one_for_another_since() {
    with_loop(|on| {
        let zip = open_zip(on);
        let here = on.here.clone();
        on.app.state.chdir(&here).unwrap();
        write(&here.join("README.md"), "mine\n");
        on.app.state.refresh_listing();
        on.on(&here.join("README.md"));
        on.keys("cpkg.zip\n");
        asked(on);
        let mount = on.app.state.mounts.get_mut(&zip).unwrap();
        mount.journal.replace("README.md".to_owned());
        let staged = mount.staging_root.join("README.md");
        write(&staged, "theirs\n");
        answer(on, KeyCode::Char('y'));
        assert_asks(asked(on).as_deref(), &["README.md there would be replaced"]);
        assert_eq!(read(&staged), "theirs\n");
    });
}

/// spyc ends as it counts: that is a no, though the count ends first.
#[test]
fn a_count_under_way_as_spyc_ends_copies_nothing() {
    with_loop(|on| {
        let to = on.other();
        write(&on.here.join("notes/a.txt"), "new");
        std::fs::create_dir(to.join("notes")).unwrap();
        on.app.state.refresh_listing();
        let notes = on.here.join("notes");
        on.on(&notes);
        let slow = ReadWatch::holding(&notes);
        on.keys("c../other\n");
        slow.until_held();
        on.app.end_loop(&Ok(()));
        slow.let_go();
        let results = &mut on.app.runtime.file_results;
        crate::patience::until("the worker's end", Duration::from_millis(1), || {
            results.any(|(_, outcome)| matches!(outcome, FileOutcome::NotBegun))
        });
        assert!(!to.join("notes/a.txt").exists());
    });
}
