//! An answer is for what the user was asked about (#2702): not for another file that
//! came to its path since, and not for a question that took the place of the one up. Each
//! goes by the keys and the loop's drain.

use super::asks::{answer, asked, question, read, said, seen, write};
use super::*;
use crate::app::archive_ops::ArchiveOutcome;

/// The ways something else comes to the path of a file.
#[derive(Clone, Copy, Debug)]
enum Since {
    Folder,
    File,
}

impl Since {
    /// Something else is at `at` now. The old file is kept, so that no disk gives its
    /// number again.
    fn comes_to(self, at: &Path) {
        std::fs::rename(at, at.with_extension("was")).unwrap();
        match self {
            Self::Folder => write(&at.join("in/it.txt"), "theirs"),
            Self::File => write(at, "theirs"),
        }
    }

    fn is_whole(self, at: &Path) -> bool {
        match self {
            Self::Folder => at.join("in/it.txt").exists(),
            Self::File => at.is_file() && read(at) == "theirs",
        }
    }
}

const SINCE: [Since; 2] = [Since::Folder, Since::File];

/// `y.txt` in `here`, the cursor on it.
fn on_y(on: &mut Loop) -> PathBuf {
    let y = on.here.join("y.txt");
    write(&y, "mine");
    on.app.state.refresh_listing();
    on.on(&y);
    y
}

#[test]
fn a_move_is_of_what_its_prompt_was_opened_on() {
    for since in SINCE {
        with_loop(|on| {
            let y = on_y(on);
            on.keys("M");
            since.comes_to(&y);
            on.keys("../other\n");
            let said = said(on);
            assert!(since.is_whole(&y), "{since:?}: it went: {said:?}");
            assert!(!on.other().join("y.txt").exists(), "{since:?}: {said:?}");
            for word in ["nothing moved", "y.txt", "asked about"] {
                assert!(said.contains(word), "{since:?}, {word}: {said:?}");
            }
        });
    }
}

/// One that stayed as it was goes, though it was written to and read again meanwhile.
#[test]
fn a_file_written_in_place_is_still_the_one_asked_about() {
    with_loop(|on| {
        let y = on_y(on);
        on.keys("M");
        write(&y, "mine, and longer");
        on.app.state.refresh_listing();
        on.keys("../other\n");
        said(on);
        assert_eq!(read(on.other().join("y.txt")), "mine, and longer");
        assert!(!y.exists());
    });
}

/// The question names what would be replaced, and a yes was for that by the file it was
/// asked of.
#[test]
fn a_yes_to_replace_is_for_the_file_that_was_to_do_it() {
    for way in ["c", "M"] {
        for since in SINCE {
            with_loop(|on| {
                let y = on_y(on);
                let there = on.other().join("y.txt");
                write(&there, "old");
                on.keys(&format!("{way}../other\n"));
                assert!(asked(on).is_some(), "premise: {way} asks");
                since.comes_to(&y);
                answer(on, KeyCode::Char('y'));
                let said = said(on);
                assert_eq!(read(&there), "old", "{way}, {since:?}: {said:?}");
                assert!(since.is_whole(&y), "{way}, {since:?}: {said:?}");
                assert!(said.contains("asked about"), "{way}, {since:?}: {said:?}");
            });
        }
    }
}

/// With `[delete] confirm = false` nothing asks: the first `d` is what the user saw. The
/// list was read again before the second.
#[test]
fn a_dd_removes_nothing_that_came_between_its_two_keys() {
    for since in SINCE {
        with_loop(|on| {
            on.app.state.active_project_mut().config.delete.confirm = false;
            let y = on_y(on);
            on.keys("d");
            since.comes_to(&y);
            on.app.state.refresh_listing();
            on.on(&y);
            let d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty());
            let effects = on.app.handle_input(Event::Key(d)).unwrap();
            let removes = |effect: &Effect| matches!(effect, Effect::Graveyard(_));
            assert!(!effects.iter().any(removes), "{since:?}: {effects:?}");
            assert!(
                on.said().contains("nothing removed"),
                "{since:?}: {:?}",
                on.said()
            );
        });
    }
}

/// The row of a file that git knows and that is gone: a yes to it isn't one to what came
/// back at its path.
#[test]
fn a_yes_to_the_row_of_a_gone_file_removes_nothing_that_came() {
    for since in SINCE {
        with_loop(|on| {
            let y = on_y(on);
            let kept = y.with_extension("kept");
            std::fs::rename(&y, &kept).unwrap();
            on.app.state.cur_mut().pending_ghosts.insert("y.txt".into());
            on.app.state.refresh_listing();
            on.on(&y);
            let at = on.app.state.cur().cursor.index;
            assert!(on.app.state.cur().rows[at].deleted, "premise");
            on.keys("R");
            assert!(question(on).is_some_and(|asks| asks.starts_with("remove ")));
            std::fs::rename(&kept, &y).unwrap();
            since.comes_to(&y);
            answer(on, KeyCode::Char('y'));
            crate::patience::until("the removal's end", Duration::from_millis(2), || {
                on.pass();
                !on.said().starts_with("removing ")
            });
            let said = on.said().to_owned();
            assert!(since.is_whole(&y), "{since:?}: it went: {said:?}");
            assert!(said.contains("NOT removed"), "{since:?}: {said:?}");
        });
    }
}

/// macOS moves the time a file was made back with the time it is given.
#[test]
fn a_file_given_an_older_time_is_still_the_one_asked_about() {
    with_loop(|on| {
        let y = on_y(on);
        on.keys("M");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let file = std::fs::File::options().write(true).open(&y).unwrap();
        file.set_modified(old).unwrap();
        on.keys("../other\n");
        let said = said(on);
        assert!(!y.exists(), "{said:?}");
        assert_eq!(read(on.other().join("y.txt")), "mine");
    });
}

/// Its prompt is of what the list showed as it opened, though the list was read again since.
#[test]
fn a_move_is_not_of_what_the_list_shows_by_its_answer() {
    for since in SINCE {
        with_loop(|on| {
            let y = on_y(on);
            on.keys("M");
            since.comes_to(&y);
            on.app.state.refresh_listing();
            on.keys("../other\n");
            let said = said(on);
            assert!(since.is_whole(&y), "{since:?}: it went: {said:?}");
            assert!(said.contains("asked about"), "{since:?}: {said:?}");
        });
    }
}

/// A refusal reads the list again, so the same keys are then for what is there now.
#[test]
fn a_second_try_takes_what_is_there_now() {
    for since in SINCE {
        with_loop(|on| {
            let y = on_y(on);
            on.keys("M");
            since.comes_to(&y);
            on.keys("../other\n");
            assert!(said(on).contains("nothing moved"), "{since:?}: premise");
            on.app.state.flash = None;
            on.on(&y);
            on.keys("M../other\n");
            let said = said(on);
            assert!(!y.exists(), "{since:?}: {said:?}");
            assert!(since.is_whole(&on.other().join("y.txt")), "{since:?}");
        });
    }
}

/// What leaves a file or a folder the one it was, whatever else it does to it.
#[test]
fn one_that_only_changed_is_still_the_one_asked_about() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    type Change = fn(&Path);
    let changes: [(&str, Change); 5] = [
        ("chmod", |at| {
            std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
        }),
        ("a second name", |at| {
            std::fs::hard_link(at, at.with_extension("too")).unwrap();
        }),
        ("away and back", |at| {
            let away = at.with_extension("away");
            std::fs::rename(at, &away).unwrap();
            std::fs::rename(away, at).unwrap();
        }),
        ("a folder's files", |at| {
            std::fs::remove_file(at.with_file_name("d/one")).unwrap();
            write(&at.with_file_name("d/two"), "2");
        }),
        ("where a link leads", |at| {
            let to = at.with_file_name("to");
            std::fs::remove_file(&to).unwrap();
            std::fs::create_dir(to).unwrap();
        }),
    ];
    for (what, change) in changes {
        with_loop(|on| {
            let y = on_y(on);
            write(&on.here.join("d/one"), "1");
            write(&on.here.join("to"), "to");
            symlink("to", on.here.join("link")).unwrap();
            on.app.state.refresh_listing();
            let of = match what {
                "a folder's files" => on.here.join("d"),
                "where a link leads" => on.here.join("link"),
                _ => y.clone(),
            };
            on.on(&of);
            on.keys("M");
            change(&y);
            on.keys("../other\n");
            let said = said(on);
            assert!(std::fs::symlink_metadata(&of).is_err(), "{what}: {said:?}");
            let there = on.other().join(of.file_name().unwrap());
            assert!(std::fs::symlink_metadata(there).is_ok(), "{what}: {said:?}");
        });
    }
}

/// Several, each to a name of its own: one that isn't what it was keeps all where they are.
#[test]
fn a_move_of_several_to_new_names_is_of_what_was_asked_about() {
    for since in SINCE {
        with_loop(|on| {
            let y = on_y(on);
            let z = on.here.join("z.txt");
            for pick in [&y, &z] {
                on.app.state.cur_mut().picks.insert(pick);
            }
            on.keys("M");
            since.comes_to(&y);
            on.keys("../other/%.bak\n");
            let said = said(on);
            assert!(since.is_whole(&y) && z.exists(), "{since:?}: {said:?}");
            assert!(said.contains("nothing moved"), "{since:?}: {said:?}");
        });
    }
}

/// A pick stays when its file goes from the list. Nothing was there as the prompt opened.
#[test]
fn a_pick_whose_file_was_gone_takes_nothing_that_comes() {
    for since in SINCE {
        with_loop(|on| {
            let y = on_y(on);
            on.app.state.cur_mut().picks.insert(&y);
            let kept = y.with_extension("kept");
            std::fs::rename(&y, &kept).unwrap();
            on.app.state.refresh_listing();
            assert!(on.app.state.cur().picks.contains(&y), "premise");
            on.keys("M");
            std::fs::rename(&kept, &y).unwrap();
            since.comes_to(&y);
            on.keys("../other\n");
            let said = said(on);
            assert!(since.is_whole(&y), "{since:?}: it went: {said:?}");
            assert!(
                said.contains("has appeared there since you were asked"),
                "{said:?}"
            );
        });
    }
}

/// A list that isn't read yet, as after a restore, or was cut short says nothing of a pick it
/// doesn't hold: that isn't refused for being there.
#[test]
fn a_list_that_is_not_whole_does_not_say_that_a_pick_is_gone() {
    type Cut = fn(&mut crate::app::state::Commander);
    let cuts: [(Cut, bool); 3] = [
        (|_| {}, true),
        (|col| col.unread = true, false),
        (|col| col.listing.truncated = true, false),
    ];
    for (cut, says) in cuts {
        with_loop(|on| {
            let y = on_y(on);
            let col = on.app.state.cur_mut();
            col.listing.entries.retain(|entry| entry.path != y);
            cut(col);
            let seen = on.app.state.seen_at(std::iter::once(y.as_path()));
            assert_eq!(seen.contains_key(&y), says);
        });
    }
}

fn an_archive_asks(on: &mut Loop, name: &str) {
    on.app.file_archive_outcome(ArchiveOutcome::NeedsConfirm {
        path: on.here.join(name),
        question: format!("{name} unpacks to 9 GB. Read it?"),
        then: None,
    });
    on.pass();
}

/// `R` pressed while a large archive is read: that question stays, and is the one a `y` or
/// an `n` answers. The archive's comes after it, once a frame shows it.
#[test]
fn an_archives_question_waits_for_the_one_that_is_up() {
    with_loop(|on| {
        let y = on_y(on);
        on.keys("R");
        let removal = question(on);
        assert!(removal.as_ref().is_some_and(|q| q.starts_with("remove ")));
        for name in ["one.zip", "two.zip", "one.zip"] {
            an_archive_asks(on, name);
        }
        assert_eq!(question(on), removal, "another took its place");
        assert_eq!(on.asked_to_delete(), Some(&[y][..]));
        on.keys("n");
        for name in ["one.zip", "two.zip"] {
            // As the loop does: what a pass raised is answered once it is drawn.
            let before = on.app.question_up();
            on.pass();
            on.app.hold_raised_question(before.as_ref());
            let asks = question(on).unwrap_or_default();
            assert!(asks.starts_with(name), "{name}: {asks:?}");
            on.keys("\n");
            assert_eq!(question(on), Some(asks), "answered before it was drawn");
            seen(on);
            on.app.runtime.inputs_handled += 1;
            on.keys("n");
        }
        on.pass();
        assert_eq!(question(on), None, "an archive asks once");
    });
}

/// Nor does it end what is being typed at a prompt.
#[test]
fn an_archives_question_waits_for_the_line_being_typed() {
    with_loop(|on| {
        on.keys(":cd su");
        an_archive_asks(on, "one.zip");
        on.keys("b\n");
        super::jumps::land_all(on);
        assert_eq!(on.dir(), on.sub);
        on.pass();
        assert!(question(on).is_some_and(|asks| asks.starts_with("one.zip")));
    });
}

/// It is of the project it was asked in, and comes up there.
#[test]
fn an_archives_question_that_waits_is_asked_in_its_own_project() {
    with_loop(|on| {
        let (first, other) = (on.app.state.active, on.other());
        on.keys("R");
        an_archive_asks(on, "one.zip");
        on.keys("n");
        let id = on.app.add_test_project(&other);
        on.app.switch_project(id);
        on.pass();
        assert_eq!(question(on), None, "asked in another project");
        on.app.switch_project(first);
        on.pass();
        assert!(question(on).is_some_and(|asks| asks.starts_with("one.zip")));
    });
}

/// `Enter` is a yes here, and what is typed in the pane may hold one. It waits, says so, and
/// comes once the list has the keys.
#[test]
fn an_archives_question_waits_for_the_keys_to_leave_the_pane() {
    use crate::app::state::Focus;
    with_loop(|on| {
        let here = on.here.clone();
        assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
        on.app.state.active_project_mut().focus = Focus::Pane;
        on.app.snapshot_pane_routing();
        an_archive_asks(on, "one.zip");
        assert_eq!(question(on), None, "it asked over the pane");
        assert!(
            on.said().starts_with("one.zip waits to ask"),
            "{:?}",
            on.said()
        );
        on.app.state.flash = None;
        let notice = on.app.mount_notice().unwrap_or_default();
        assert!(notice.starts_with("one.zip waits to ask"), "{notice:?}");
        on.app.state.active_project_mut().focus = Focus::FileList;
        on.pass();
        assert!(question(on).is_some_and(|asks| asks.starts_with("one.zip")));
    });
}

/// Two may wait, and what each says of its size doesn't tell which it is.
#[test]
fn an_archives_question_names_the_archive() {
    with_loop(|on| {
        on.app.file_archive_outcome(ArchiveOutcome::NeedsConfirm {
            path: on.here.join("one.zip"),
            question: "extracting 3.1 GB \u{2014} mount anyway?".to_owned(),
            then: None,
        });
        on.pass();
        let asks = question(on).unwrap_or_default();
        assert_eq!(
            asks,
            "one.zip: extracting 3.1 GB \u{2014} mount anyway? [Y/n] "
        );
    });
}

/// One that asks again while its question is up is answered with it.
#[test]
fn an_archive_whose_question_is_up_asks_no_second_time() {
    with_loop(|on| {
        for _ in 0..2 {
            an_archive_asks(on, "one.zip");
        }
        assert!(question(on).is_some_and(|asks| asks.starts_with("one.zip")));
        seen(on);
        on.app.runtime.inputs_handled += 1;
        on.keys("n");
        on.pass();
        assert_eq!(question(on), None);
    });
}

/// One that still waits as its project closes asks nowhere, and says that it wasn't opened.
#[test]
fn an_archives_question_ends_with_its_project() {
    with_loop(|on| {
        let (first, other) = (on.app.state.active, on.other());
        on.keys("R");
        an_archive_asks(on, "one.zip");
        on.keys("n");
        let id = on.app.add_test_project(&other);
        on.app.switch_project(id);
        on.app.close_project_now(first);
        on.pass();
        assert_eq!(question(on), None);
        let said = on.said();
        assert!(said.contains("one.zip wasn't opened"), "{said:?}");
    });
}

/// The header and the status bar name the new folder: what was marked there is over other
/// text now.
#[test]
fn text_marked_in_the_header_is_let_go_as_a_folder_opens() {
    with_loop(|on| {
        on.keys("\n");
        on.app.view.chrome_selection = Some(crate::app::mouse::ChromeSelection {
            y: 0,
            anchor_col: 2,
            focus_col: 8,
            whole_row: false,
        });
        on.land();
        assert_eq!(on.dir(), on.sub, "premise");
        assert!(on.app.view.chrome_selection.is_none());
    });
}
