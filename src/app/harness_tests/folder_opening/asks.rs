//! The question before a copy or a move replaces a file (#2771): one for the whole of it,
//! before anything is written. Each goes by the keys, a real worker and the loop's drain.

use super::super::archive::mount_inline;
use super::*;
use crate::app::Deadline;
use crate::app::file_ops::FileOutcome;
use std::sync::atomic::Ordering;

mod elsewhere;
mod once_read;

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

pub(super) fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

pub(super) fn read(at: impl AsRef<Path>) -> String {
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

pub(super) fn question(on: &Loop) -> Option<String> {
    match &on.app.state.mode {
        Mode::Prompting(prompt) => Some(prompt.prefix.clone()),
        Mode::Normal => None,
    }
}

/// Take what lands until the copy asks or says that it is done or failed. What it asked.
pub(super) fn asked(on: &mut Loop) -> Option<String> {
    crate::patience::until("a question or an end", Duration::from_millis(2), || {
        on.pass();
        question(on).is_some() || !on.said().is_empty()
    });
    question(on)
}

/// A frame shows what is up.
pub(super) fn seen(on: &mut Loop) {
    on.app.note_frame_drawn(on.app.runtime.inputs_handled);
}

/// When the loop is to wake for the question, which leaves keys out until then.
fn wait_due(on: &mut Loop) -> Option<std::time::Instant> {
    let (app, ctx) = (&mut on.app, &mut on.ctx);
    // The reader has sent what the loop has taken, and no more.
    let read = app.runtime.inputs_handled;
    app.runtime.inputs_read.store(read, Ordering::Release);
    // As the loop does before it waits, at a time when no wait of the question's is over.
    let early = ctx.last_refresh;
    app.settle_question_waits(early, ctx);
    ctx.scheduler.at(Deadline::QuestionWait)
}

/// The next time at which the question takes keys it left out until then has come.
/// Whether there was one.
fn a_wait_ends(on: &mut Loop) -> bool {
    let Some(due) = wait_due(on) else {
        return false;
    };
    let (app, ctx) = (&mut on.app, &mut on.ctx);
    app.settle_question_waits(due, ctx);
    let still = ctx.scheduler.at(Deadline::QuestionWait);
    assert_ne!(still, Some(due), "it waits for a time that has come");
    true
}

/// A frame shows what is up, and the user presses `code` when they have read it.
pub(super) fn answer(on: &mut Loop, code: KeyCode) {
    seen(on);
    while a_wait_ends(on) {}
    on.press(code);
}

/// Take the end of the copy's count, or of the copy, which is there: no later pass is
/// needed for what it leads to.
fn counted(on: &mut Loop) {
    let results = &mut on.app.runtime.file_results;
    crate::patience::until("the count's end", Duration::from_millis(1), || {
        results.any(|(_, outcome)| !outcome.changes_nothing())
    });
    on.pass();
}

/// Take what lands until something is said of it.
pub(super) fn said(on: &mut Loop) -> String {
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

/// A `^d` that answers no goes on to ask for a second (#2866). Once a second
/// would only ask again, nothing on the screen says it detaches.
#[test]
fn a_ctrl_d_that_answers_no_asks_and_its_word_lapses() {
    with_loop(|on| {
        on.app.state.session_name = Some("ANISE".into());
        let to = two_of_one_name(on);
        write(&to.join("z.txt"), "old z");
        let z = on.here.join("z.txt");
        on.on(&z);
        on.keys("c../to\n");
        assert_asks(asked(on).as_deref(), &["z.txt there would be replaced"]);
        seen(on);
        while a_wait_ends(on) {}
        on.ctrl('d');
        assert_eq!(question(on), None, "premise: ^d is a no");
        assert!(on.said().contains("^d again to detach"), "{:?}", on.said());
        // As the loop does before it waits, then once the ask's time has come.
        let early = on.ctx.last_refresh;
        on.app.settle_waiting_detach(early, &mut on.ctx);
        let lapses = on.ctx.scheduler.at(Deadline::DetachAsk).expect("it lapses");
        on.app.settle_waiting_detach(lapses, &mut on.ctx);
        assert!(!on.said().contains("again to detach"), "{:?}", on.said());
    });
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

/// Wait for the worker's end, whatever it is. Whether it is of a copy that wasn't begun.
fn ends_not_begun(on: &mut Loop) -> bool {
    let results = &mut on.app.runtime.file_results;
    let not_begun = |outcome: &FileOutcome| matches!(outcome, FileOutcome::NotBegun);
    crate::patience::until("the worker's end", Duration::from_millis(1), || {
        results.any(|(_, outcome)| not_begun(outcome) || !outcome.changes_nothing())
    });
    results.any(|(_, outcome)| not_begun(outcome))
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
            assert_eq!(on.app.work_cut_short(), None, "it cooks no more");
            let picks: Vec<_> = on.app.state.cur().picks.iter().cloned().collect();
            assert_eq!(picks, [on.here.join("notes")]);

            slow.let_go();
            assert!(ends_not_begun(on), "it went on");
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
            // Not `asked`: the end of the first copy may be said before the second asks.
            crate::patience::until("a question", Duration::from_millis(2), || {
                on.pass();
                question(on).is_some()
            });
            asks.extend(question(on));
            answer(on, KeyCode::Char('y'));
        }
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

/// A chord half typed as the copy begins, as it counts, or once it has: it is dropped with
/// its popup and its timer, and the question comes up at once.
#[test]
fn a_half_typed_chord_never_holds_the_question_back() {
    for picked in [false, true] {
        for when in ["before", "during", "after"] {
            for chord in ["y", "d", "3", " "] {
                with_loop(|on| {
                    let to = two_of_one_name(on);
                    if picked {
                        on.keys("t");
                    }
                    let notes = on.here.join("notes");
                    let slow = ReadWatch::holding(&notes);
                    if when == "before" {
                        on.keys(chord);
                        let paths = vec![notes];
                        on.run(vec![Effect::FileOp(crate::app::file_ops::FileOp::Copy {
                            paths,
                            dest: to,
                        })]);
                    } else {
                        on.keys("c../to\n");
                    }
                    slow.until_held();
                    if when == "during" {
                        on.keys(chord);
                    }
                    slow.let_go();
                    let results = &mut on.app.runtime.file_results;
                    crate::patience::until("the count's end", Duration::from_millis(1), || {
                        results.any(|(_, outcome)| matches!(outcome, FileOutcome::Asks(_)))
                    });
                    if when == "after" {
                        on.keys(chord);
                    }
                    if let Some(due) = on.app.view.chord_hint_due {
                        on.app.settle_chord_hint(due, &mut on.ctx);
                        assert!(on.app.view.chord_hint.is_some(), "premise: its popup");
                    }
                    on.pass();
                    let how = format!("{chord:?} {when}, picked: {picked}");
                    assert!(question(on).is_some(), "{how}: no question");
                    let view = &on.app.view;
                    assert!(view.chord_hint.is_none() && view.chord_hint_due.is_none());
                    assert_eq!(on.app.state.resolver.pending_display(), None, "{how}");
                });
            }
        }
    }
}

/// `yy` with the question between its keys, before a frame shows it or just after. The
/// second `y` was meant for the yank, and the one the user types next is their answer.
#[test]
fn the_second_key_of_a_chord_dropped_for_the_question_is_no_answer() {
    for picked in [false, true] {
        for shown in [false, true] {
            for code in [KeyCode::Char('y'), KeyCode::Char('j'), KeyCode::Enter] {
                with_loop(|on| {
                    let to = two_of_one_name(on);
                    if picked {
                        on.keys("t");
                    }
                    let before = all_in(&to);
                    let slow = ReadWatch::holding(&on.here.join("notes"));
                    on.keys("c../to\n");
                    slow.until_held();
                    on.keys("y");
                    slow.let_go();
                    counted(on);
                    if shown {
                        seen(on);
                    }
                    on.press(code);
                    let how = format!("{code:?}, shown: {shown}, picked: {picked}");
                    assert!(question(on).is_some(), "{how}: it was answered");
                    assert_eq!(all_in(&to), before, "{how}");
                    answer(on, KeyCode::Char('y'));
                    assert_eq!(question(on), None, "{how}");
                    said(on);
                    assert_eq!(read(to.join("notes/a.txt")), "new a", "{how}");
                });
            }
        }
    }
}

/// The user goes on in the list while the copy counts, and the question's first frame comes
/// just before their `yy`. No chord was half typed then. The first `y` was the list's.
#[test]
fn a_key_that_comes_with_the_questions_first_frame_is_no_answer() {
    for ahead in ["", "j", "jk"] {
        with_loop(|on| {
            let to = two_of_one_name(on);
            let before = all_in(&to);
            let slow = ReadWatch::holding(&on.here.join("notes"));
            on.keys("c../to\n");
            slow.until_held();
            on.keys(ahead);
            slow.let_go();
            counted(on);
            seen(on);
            on.keys("yy");
            assert!(question(on).is_some(), "{ahead:?}: it was answered");
            assert_eq!(all_in(&to), before, "{ahead:?}");
            answer(on, KeyCode::Char('y'));
            assert_eq!(question(on), None);
        });
    }
}

/// Someone who goes on in the list, a key each 130 ms, and doesn't look down says nothing by
/// it. Once their hands are still the loop wakes once, and their next `y` is a yes.
#[test]
fn one_who_types_on_in_the_list_answers_nothing() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        let before = all_in(&to);
        on.keys("c../to\n");
        counted(on);
        seen(on);
        for key in "jkyyjyGl".chars() {
            on.press(KeyCode::Char(key));
            assert!(question(on).is_some(), "{key:?} answered it");
            assert_eq!(all_in(&to), before, "{key:?}");
            let due = wait_due(on);
            let due = due.unwrap_or_else(|| panic!("{key:?}: nothing wakes the loop"));
            let soon = due.checked_sub(Duration::from_millis(370)).unwrap();
            on.app.settle_question_waits(soon, &mut on.ctx);
        }
        assert!(a_wait_ends(on));
        assert_eq!(on.ctx.scheduler.at(Deadline::QuestionWait), None);
        assert!(!a_wait_ends(on), "it woke the loop again");
        on.keys("y");
        said(on);
        assert_eq!(read(to.join("notes/a.txt")), "new a");
    });
}

/// A no loses nothing, so it is taken at once: before a frame shows the question and after.
#[test]
fn a_no_is_taken_at_once() {
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    for key in [plain(KeyCode::Char('n')), plain(KeyCode::Esc), ctrl_c] {
        for shown in [false, true] {
            with_loop(|on| {
                let to = two_of_one_name(on);
                let before = all_in(&to);
                on.keys("c../to\n");
                counted(on);
                if shown {
                    seen(on);
                    on.keys("y");
                }
                on.send(Event::Key(key));
                assert_eq!(question(on), None, "{key:?}, shown: {shown}");
                assert_eq!(on.said(), "nothing copied");
                assert_eq!(all_in(&to), before);
            });
        }
    }
}

/// A click on the drawn `y` waits as the key does, but is no key that begins the wait anew.
#[test]
fn a_click_on_y_waits_too() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let _lock = crate::mouse_test_lock();
    with_loop(|on| {
        crate::set_mouse_capture_for_test(true);
        let to = two_of_one_name(on);
        let before = all_in(&to);
        on.keys("c../to\n");
        counted(on);
        drawn(&mut on.app);
        seen(on);
        let choices = on.app.view.confirm_choices.borrow().clone();
        let at = choices.iter().find(|c| c.key == KeyCode::Char('y'));
        let (column, row) = at.map(|c| (c.x, c.y)).expect("premise: a drawn y");
        let click = |on: &mut Loop| {
            on.send(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }));
        };
        let first = wait_due(on);
        assert!(first.is_some(), "it waits for nothing");
        click(on);
        assert!(question(on).is_some(), "the click answered it");
        assert_eq!(all_in(&to), before);
        assert_eq!(wait_due(on), first);
        while a_wait_ends(on) {}
        click(on);
        assert_eq!(question(on), None, "the click answered nothing");
        said(on);
        assert_eq!(read(to.join("notes/a.txt")), "new a");
        crate::set_mouse_capture_for_test(false);
    });
}

/// `y` held down, its repeats going on long after the half second in which no key answers.
/// The question comes up in the middle of a chord or between two.
#[test]
fn a_key_held_down_never_answers() {
    for ahead in ["y", "yy"] {
        with_loop(|on| {
            let to = two_of_one_name(on);
            let before = all_in(&to);
            let slow = ReadWatch::holding(&on.here.join("notes"));
            on.keys("c../to\n");
            slow.until_held();
            on.keys(ahead);
            slow.let_go();
            counted(on);
            seen(on);
            for n in 0..4 {
                on.keys("yyyyy");
                assert!(question(on).is_some(), "{ahead}, {n}: it was answered");
                // The first repeat comes 660 ms after the key, more than the half second.
                wait_due(on);
                let last = on.app.view.last_keys.last.unwrap().at;
                let late = last + Duration::from_millis(660);
                on.app.settle_question_waits(late, &mut on.ctx);
            }
            while a_wait_ends(on) {}
            let repeat = crossterm::event::KeyEventKind::Repeat;
            let none = KeyModifiers::NONE;
            on.send(Event::Key(KeyEvent::new_with_kind(
                KeyCode::Char('y'),
                none,
                repeat,
            )));
            assert!(question(on).is_some(), "the terminal calls it a repeat");
            assert_eq!(all_in(&to), before);
            answer(on, KeyCode::Char('y'));
            assert_eq!(question(on), None);
        });
    }
}

/// A paste that has a `y` in it, in the middle of a chord and with the question up.
#[test]
fn a_paste_is_no_answer() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        let before = all_in(&to);
        let slow = ReadWatch::holding(&on.here.join("notes"));
        on.keys("c../to\n");
        slow.until_held();
        on.keys("y");
        on.send(Event::Paste("y\ny".into()));
        slow.let_go();
        counted(on);
        for shown in [false, true] {
            if shown {
                seen(on);
            }
            on.send(Event::Paste("y\ny".into()));
            assert!(question(on).is_some(), "shown: {shown}: it was answered");
        }
        while a_wait_ends(on) {}
        on.send(Event::Paste("y".into()));
        assert!(question(on).is_some());
        assert_eq!(all_in(&to), before);
        answer(on, KeyCode::Char('y'));
        assert_eq!(question(on), None);
    });
}

/// `^a` typed in the pane: the pane keeps the screen, chord or not.
#[test]
fn a_question_waits_for_the_keys_to_leave_the_pane() {
    with_loop(|on| {
        two_of_one_name(on);
        let here = on.here.clone();
        assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
        on.app.state.active_project_mut().focus = crate::app::state::Focus::FileList;
        on.keys("c../to\n");
        on.app.state.active_project_mut().focus = crate::app::state::Focus::Pane;
        on.app.snapshot_pane_routing();
        on.ctrl('a');
        assert!(on.app.state.resolver.is_pending(), "premise: a chord");
        counted(on);
        assert_eq!(question(on), None, "it asked over the pane");
        assert!(on.app.state.resolver.is_pending(), "its chord was dropped");
        on.app.state.resolver.cancel();
        on.app.state.active_project_mut().focus = crate::app::state::Focus::FileList;
        on.pass();
        assert!(question(on).is_some());
    });
}

/// The place in the question is where the copy goes, with no `..` in it. The one after a
/// link is the folder above where the link leads.
#[test]
fn the_question_names_the_place_without_dots() {
    with_loop(|on| {
        let other = on.other();
        write(&other.join("z.txt"), "old z");
        write(&other.join("deep/x.txt"), "x");
        std::os::unix::fs::symlink(other.join("deep"), on.here.join("link")).unwrap();
        on.app.state.refresh_listing();
        for to in ["../other", "link/..", "./sub/../../other/."] {
            let z = on.here.join("z.txt");
            on.on(&z);
            on.keys(&format!("c{to}\n"));
            let asks = asked(on);
            assert_asks(asks.as_deref(), &["other? z.txt there would be replaced"]);
            assert!(!asks.unwrap().contains(".."), "{to}");
            answer(on, KeyCode::Char('n'));
            on.app.state.flash = None;
        }
    });
}

/// `M` of an open archive over a file: only the move closes it, and a no leaves it open.
#[test]
fn an_archive_is_closed_only_by_its_move() {
    for there in [true, false] {
        with_loop(|on| {
            let zip = open_zip(on);
            let here = on.here.clone();
            on.app.state.chdir(&here).unwrap();
            let at = on.other().join("pkg.zip");
            on.on(&zip);
            let open = |on: &Loop| on.app.state.mounts.get(&zip).is_some();
            if there {
                write(&at, "old");
                on.keys("M../other\n");
                assert_asks(asked(on).as_deref(), &["pkg.zip there would be replaced"]);
                assert!(open(on), "closed before it asked");
                answer(on, KeyCode::Char('n'));
                assert!(open(on), "a no closed it");
                assert_eq!(read(&at), "old");
                on.app.state.flash = None;
            }
            on.keys("M../other\n");
            assert_eq!(asked(on).is_some(), there, "{:?}", on.said());
            if there {
                answer(on, KeyCode::Char('y'));
                said(on);
            }
            assert!(!open(on), "it is still open");
            assert!(!zip.exists(), "{:?}", on.said());
            assert!(std::fs::metadata(&at).unwrap().len() > 3);
        });
    }
}

/// The user goes to another project before an open archive's move has counted: it is
/// moved, and closed, in its own.
#[test]
fn an_archives_move_goes_on_in_its_own_project() {
    with_loop(|on| {
        let zip = open_zip(on);
        let here = on.here.clone();
        on.app.state.chdir(&here).unwrap();
        let elsewhere = on.app.add_test_project(&on.other());
        on.on(&zip);
        on.keys("M../other\n");
        on.app.switch_project(elsewhere);
        crate::patience::until("the move", Duration::from_millis(2), || {
            on.pass();
            on.said().contains("moved 1 item")
        });
        assert!(!zip.exists() && on.other().join("pkg.zip").exists());
        assert!(on.app.state.mounts.get(&zip).is_none(), "still open");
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
        assert!(ends_not_begun(on), "it went on");
        assert!(!to.join("notes/a.txt").exists());
    });
}

/// Below the size floor the frame is one line of notice, with no question in it. The first
/// frame that shows the question is the one after the window has grown back.
#[test]
fn a_question_no_frame_had_room_for_waits_as_it_first_shows() {
    with_loop(|on| {
        let to = two_of_one_name(on);
        let before = all_in(&to);
        on.keys("c../to\n");
        on.send(Event::Resize(9, 2));
        assert!(on.app.frame_too_small(), "premise: no room for a question");
        counted(on);
        assert!(question(on).is_some(), "premise: it is up");
        seen(on);
        while a_wait_ends(on) {}
        on.send(Event::Resize(100, 32));
        seen(on);
        on.keys("y");
        assert!(question(on).is_some(), "it was answered as it first showed");
        assert_eq!(all_in(&to), before);
        answer(on, KeyCode::Char('y'));
        assert_eq!(question(on), None);
    });
}

/// The user goes to the pane as the question comes up, and answers the pane's program there
/// a while later.
#[test]
fn a_y_for_the_pane_the_user_went_to_is_no_answer() {
    with_loop(|on| {
        two_of_one_name(on);
        let here = on.here.clone();
        assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
        on.app.state.active_project_mut().focus = crate::app::state::Focus::FileList;
        on.app.snapshot_pane_routing();
        on.keys("c../to\n");
        counted(on);
        seen(on);
        on.ctrl('a');
        on.keys("j");
        let went = question(on).is_none();
        while a_wait_ends(on) {}
        on.keys("y");
        assert!(
            went || question(on).is_some(),
            "a `y` typed after `^a j` answered it"
        );
    });
}

/// What the screen says, wherever its rows wrapped.
fn in_one_line(screen: &str) -> String {
    screen.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A paste is no answer, and what it held isn't drawn as one: the question says that it was
/// dropped, which doesn't hide the word that a `y` after it was left out.
#[test]
fn a_paste_leaves_the_question_up_and_is_said_to_be_dropped() {
    with_loop(|on| {
        two_of_one_name(on);
        on.keys("c../to\n");
        counted(on);
        seen(on);
        on.send(Event::Paste("yolk of an egg".into()));
        let pasted = drawn(&mut on.app);
        on.keys("y");
        let left_out = drawn(&mut on.app);
        assert!(
            question(on).is_some()
                && in_one_line(&pasted).contains("not pasted: one key answers this")
                && !pasted.contains("yolk")
                && in_one_line(&left_out).contains("pause,"),
            "pasted:\n{pasted}\nthen a `y` too soon:\n{left_out}"
        );
    });
}
